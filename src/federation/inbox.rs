//! Inboxes: club inbox, shared inbox and relay inbox.
//!
//! Every `POST` runs the receive pipeline of spec §5.5.4 in order:
//! 1. domain block on the `keyId` host → `403`, body not read;
//! 2. body > 200 KiB → `413` (the library's own limit would answer `500`);
//!    not JSON / missing `id`, `type`, `actor` → `400`; `actor` host
//!    blocked → `403`; `id` host ≠ `actor` host → `400`;
//! 3. unknown actor deleting/updating itself → `202`, no fetch [Conv: Mastodon];
//! 4. signature pre-checks (algorithm, signed header list, `keyId` host =
//!    `actor` host, `Date`/`(created)` ±1 h, `(expires)`, `Digest` SHA-256)
//!    [Conv: draft-cavage-http-signatures-12] → any failure `401` (AC-09);
//! 5. actor fetch (library, cached in `remote_actor`): network error or
//!    remote 5xx → `503`, 404/410 → `401` (410 → `202`, step 6);
//! 6. on signature mismatch one forced refetch (`dereference_forced`, at
//!    most once per 5 min per actor), then verify again;
//! 7. duplicate `id` in `received_activity` → `202`;
//! 8. insert `received_activity` + `inbox_queue` in one transaction → `202`.
//!
//! The club inbox applies the §5.2 status table first (suspended `403`,
//! deleted `410`, unknown/pending/rejected `404`). Every inbox POST first
//! runs the §5.12 rate limits (per-IP token bucket, failed-signature ban,
//! per-signing-domain bucket → `429`).
//!
//! Spec: §5.2 URL scheme, §5.5.4 Receive pipeline, §5.12 (200 KiB limit, rate
//! limiting), §5.8 AC-09/AC-14

use crate::db::blocks::domain_blocked;
use crate::db::queue::store_received;
use crate::error::{Error, Result};
use crate::federation::actors::{club_access, ClubAccess};
use crate::federation::remote_actor::{
    find_remote_actor, now_rfc3339, touch_remote_actor, RemoteActor,
};
use crate::federation::signatures::{
    precheck_signature, signature_header_value, url_host, verify_signature, SignatureError,
};
use crate::federation::FedData;
use activitypub_federation::fetch::object_id::ObjectId;
use activitypub_federation::traits::Actor;
use axum::body::Body;
use axum::extract::Path;
use axum::http::{Request, StatusCode};
use axum::response::{IntoResponse, Response};
use url::Url;

/// Maximum inbox body size: 200 KiB (spec §5.12); larger → `413`.
///
/// Spec: §5.12 (receive limits), §5.5.4 step 2
pub const MAX_INBOX_BODY: usize = 200 * 1024;

/// Minimum age of the cached actor before a forced refetch on signature
/// mismatch (spec §5.5.4 step 4: at most once per 5 minutes per actor).
///
/// Spec: §5.5.4 step 4
const REFETCH_MIN_AGE_SECS: i64 = 5 * 60;

/// `POST /v/{slug}/inbox` – inbox of a club [Spec 5.2]. The §5.12 rate
/// limits apply first, then the §5.2 status table.
///
/// Spec: §5.2 URL scheme, §5.5.4 Receive pipeline, §5.12
pub async fn actor_inbox(
    Path(slug): Path<String>,
    data: FedData,
    req: Request<Body>,
) -> Result<Response> {
    let client_ip = inbox_client_ip(&data, &req);
    if let Some(response) = data.rate_limiter.check_inbox(client_ip, req.headers()) {
        return Ok(response);
    }
    // POST is an AS2 request: `accept: None` selects the AS2 branch of the
    // status table (suspended → 403 JSON, deleted → 410 Tombstone).
    match club_access(&data, &slug, None, false).await? {
        ClubAccess::Active(actor) => receive_pipeline(&data, req, Some(actor.id), client_ip).await,
        ClubAccess::Denied(response) => Ok(response),
    }
}

/// `POST /inbox` – shared inbox [Spec 7.1.3] (`target_actor_id` NULL).
///
/// Spec: §5.2 URL scheme, §5.5.4 Receive pipeline, §5.12
pub async fn shared_inbox(data: FedData, req: Request<Body>) -> Result<Response> {
    let client_ip = inbox_client_ip(&data, &req);
    if let Some(response) = data.rate_limiter.check_inbox(client_ip, req.headers()) {
        return Ok(response);
    }
    receive_pipeline(&data, req, None, client_ip).await
}

/// `POST /relay/inbox` – inbox of the relay actor [Conv: Mobilizon].
///
/// Spec: §5.2 URL scheme, §5.5 Follow to relay, §5.12
pub async fn relay_inbox(data: FedData, req: Request<Body>) -> Result<Response> {
    let client_ip = inbox_client_ip(&data, &req);
    if let Some(response) = data.rate_limiter.check_inbox(client_ip, req.headers()) {
        return Ok(response);
    }
    let relay = crate::db::actors::find_active_actor_by_slug(&data.db, "relay")
        .await?
        .ok_or(Error::NotFound)?;
    receive_pipeline(&data, req, Some(relay.id), client_ip).await
}

/// Client IP of an inbox request: peer address, or the last untrusted
/// `X-Forwarded-For` entry when the peer is a trusted proxy (§5.12).
///
/// Spec: §5.12, §5.7.2 (`[limits] trusted_proxies`)
fn inbox_client_ip(data: &FedData, req: &Request<Body>) -> std::net::IpAddr {
    crate::ratelimit::client_ip(
        req.headers(),
        req.extensions(),
        &data.config.limits.trusted_proxies,
    )
}

/// Runs the receive pipeline (§5.5.4 steps 1–8) for one inbox request.
/// `target_actor_id` is the club (club inbox), the relay (relay inbox) or
/// `None` (shared inbox); `client_ip` is the rate-limit identity of the
/// request (§5.12).
///
/// Spec: §5.5.4 Receive pipeline, §5.12
async fn receive_pipeline(
    data: &FedData,
    req: Request<Body>,
    target_actor_id: Option<i64>,
    client_ip: std::net::IpAddr,
) -> Result<Response> {
    let (parts, body) = req.into_parts();
    let headers = parts.headers.clone();
    let method = parts.method.clone();
    let uri = parts.uri.clone();

    // Step 1: host of the signature's keyId blocked → 403, body not read.
    if let Some(value) = signature_header_value(&headers) {
        if let Ok(params) = crate::federation::signatures::parse_signature_header(value) {
            if let Ok(key_url) = Url::parse(&params.key_id) {
                if let Some(host) = url_host(&key_url) {
                    if domain_blocked(&data.db, &host).await? {
                        return Ok((StatusCode::FORBIDDEN, "domain blocked").into_response());
                    }
                }
            }
        }
    }

    // Step 2: body limit, JSON shape, hosts.
    let body = match axum::body::to_bytes(body, MAX_INBOX_BODY).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return Ok((
                StatusCode::PAYLOAD_TOO_LARGE,
                "inbox body larger than 200 KiB",
            )
                .into_response())
        }
    };
    let value: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|err| Error::BadRequest(format!("body is not JSON: {err}")))?;
    let Some(object) = value.as_object() else {
        return Err(Error::BadRequest(
            "activity is not a JSON object".to_owned(),
        ));
    };
    let Some(id_str) = object.get("id").and_then(|v| v.as_str()) else {
        return Err(Error::BadRequest("missing id".to_owned()));
    };
    let Some(activity_type) = object.get("type").and_then(|v| v.as_str()) else {
        return Err(Error::BadRequest("missing type".to_owned()));
    };
    let actor_str = match object.get("actor") {
        Some(serde_json::Value::String(s)) => Some(s.as_str()),
        Some(serde_json::Value::Object(o)) => o.get("id").and_then(|v| v.as_str()),
        _ => None,
    }
    .ok_or_else(|| Error::BadRequest("missing actor".to_owned()))?;
    let id_url = Url::parse(id_str).map_err(|err| Error::BadRequest(format!("bad id: {err}")))?;
    let actor_url =
        Url::parse(actor_str).map_err(|err| Error::BadRequest(format!("bad actor: {err}")))?;
    let id_host =
        url_host(&id_url).ok_or_else(|| Error::BadRequest("id has no host".to_owned()))?;
    let actor_host =
        url_host(&actor_url).ok_or_else(|| Error::BadRequest("actor has no host".to_owned()))?;
    if id_host != actor_host {
        return Err(Error::BadRequest(
            "host of id differs from host of actor".to_owned(),
        ));
    }
    if domain_blocked(&data.db, &actor_host).await? {
        return Ok((StatusCode::FORBIDDEN, "domain blocked").into_response());
    }

    // Step 3: unknown actor deleting or updating itself → 202, no fetch.
    if matches!(activity_type, "Delete" | "Update") {
        let object_id = match object.get("object") {
            Some(serde_json::Value::String(s)) => Some(s.clone()),
            Some(serde_json::Value::Object(o)) => {
                o.get("id").and_then(|v| v.as_str()).map(|s| s.to_owned())
            }
            _ => None,
        };
        if object_id.as_deref() == Some(actor_str)
            && find_remote_actor(&data.db, actor_str).await?.is_none()
        {
            return Ok(StatusCode::ACCEPTED.into_response());
        }
    }

    // Step 4: signature pre-checks (no key needed) → 401 on any failure.
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|err| Error::Internal(anyhow::anyhow!("clock error: {err}")))?
        .as_secs();
    let params = match precheck_signature(&headers, &body, &actor_host, now_unix) {
        Ok(params) => params,
        Err(err) => {
            // §5.12: a failed signature check counts against the client IP.
            data.rate_limiter.record_failed_signature(client_ip);
            return Err(signature_error_response(&err));
        }
    };

    // Steps 4–6: fetch the actor (library, cached in remote_actor) and
    // verify the signature, with one forced refetch on mismatch.
    let remote = fetch_and_verify(
        data, &headers, &method, &uri, &params, &actor_url, client_ip,
    )
    .await?;
    touch_remote_actor(&data.db, &remote.row.id).await?;
    // §5.6 host health: a validly signed request shows the host is alive.
    crate::db::hosts::record_success(&data.db, &actor_host, &now_rfc3339()).await?;
    // §5.12: per-domain limit only after the signature is verified.
    if let Some(response) = data.rate_limiter.check_signing_domain(&actor_host) {
        return Ok(response);
    }

    // Steps 7–8: duplicates → 202; otherwise store in one transaction → 202.
    let activity_json = String::from_utf8(body.to_vec())
        .map_err(|err| Error::Internal(anyhow::anyhow!("body not utf-8: {err}")))?;
    store_received(&data.db, id_str, &activity_json, target_actor_id).await?;
    Ok(StatusCode::ACCEPTED.into_response())
}

/// Fetches the actor via the library (`dereference`, cached) and verifies the
/// signature; on mismatch one forced refetch at most once per 5 min per actor
/// (`dereference_forced`), then verify again.
///
/// Spec: §5.5.4 steps 4–6
async fn fetch_and_verify(
    data: &FedData,
    headers: &axum::http::HeaderMap,
    method: &axum::http::Method,
    uri: &axum::http::Uri,
    params: &crate::federation::signatures::SignatureParams,
    actor_url: &Url,
    client_ip: std::net::IpAddr,
) -> Result<RemoteActor> {
    // §5.12: a failed signature check (step 4 → 401) counts against the
    // client IP.
    let sig_failed = |data: &FedData| data.rate_limiter.record_failed_signature(client_ip);
    let object_id = ObjectId::<RemoteActor>::from(actor_url.clone());
    let remote = match object_id.dereference(data).await {
        Ok(remote) => remote,
        Err(err) => return Err(map_fetch_error(err)),
    };
    if verify_signature(headers, method, uri, params, remote.public_key_pem()).is_ok() {
        return Ok(remote);
    }
    // Signature mismatch: refetch once, rate-limited to once per 5 min.
    let fetched_at = chrono::DateTime::parse_from_rfc3339(&remote.row.fetched_at)
        .map(|d| d.with_timezone(&chrono::Utc))
        .ok();
    let stale =
        fetched_at.is_none_or(|f| (chrono::Utc::now() - f).num_seconds() > REFETCH_MIN_AGE_SECS);
    if !stale {
        sig_failed(data);
        return Err(Error::Unauthorized);
    }
    match object_id.dereference_forced(data).await {
        Ok(refetched) => {
            if verify_signature(headers, method, uri, params, refetched.public_key_pem()).is_ok() {
                Ok(refetched)
            } else {
                sig_failed(data);
                Err(Error::Unauthorized)
            }
        }
        Err(err) => Err(map_fetch_error(err)),
    }
}

/// Maps a fetch error to the pipeline's status code (spec §5.5.4 steps 5–6):
/// `410` → `202`, blocked/SSRF → `403`, network/timeout → `503`,
/// 404 and other fetch failures → `401`.
///
/// Spec: §5.5.4 steps 5–6
fn map_fetch_error(err: Error) -> Error {
    use activitypub_federation::error::Error as FedError;
    match &err {
        Error::Federation(FedError::ObjectDeleted(_)) => {
            // Step 6: the actor is gone; purge happens via Object::delete.
            Error::Accepted
        }
        Error::Federation(FedError::UrlVerificationError(_)) => Error::Forbidden,
        Error::Federation(FedError::Reqwest(_) | FedError::ReqwestMiddleware(_)) => {
            Error::Unavailable
        }
        Error::Federation(
            FedError::NotFound
            | FedError::FetchInvalidContentType(_)
            | FedError::ParseFetchedObject(..)
            | FedError::FetchWrongId(_),
        ) => Error::Unauthorized,
        _ => Error::Unavailable,
    }
}

/// `401` for every signature failure of spec §5.5.4 step 4 (AC-09).
///
/// Spec: §5.5.4 step 4
fn signature_error_response(err: &SignatureError) -> Error {
    tracing::debug!(%err, "inbox signature pre-check failed");
    Error::Unauthorized
}
