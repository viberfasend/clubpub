//! Authentication endpoints (§5.10.3): `POST /api/v1/auth/login`,
//! `POST /api/v1/auth/logout`, `GET /api/v1/auth/me`. Sessions are server-side
//! rows; the cookie `__Host-session` carries a random 256-bit value, only its
//! SHA-256 is stored (§5.11.2, ADR 0011). Failed logins are counted per
//! normalised email (SHA-256 key) in memory: the 6th failure within 15 min
//! gives `429` for 15 min, for known and unknown emails alike (uniform
//! failures, dummy hash). Registration is not routed in the pilot (§4.1).
//!
//! Spec: §5.10.2, §5.10.3, §5.10.5, §5.11.2, §4.1, ADR 0011

use crate::api::{ApiError, ApiResult};
use crate::db::accounts::{
    self, create_session, delete_session, find_account_by_email, find_session, hex_sha256,
    touch_last_login, touch_session, verify_password,
};
use crate::db::actors::find_actor_by_id;
use crate::db::models::Account;
use crate::federation::FedData;
use axum::body::Body;
use axum::extract::FromRequestParts;
use axum::http::{header, HeaderMap, HeaderValue, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Name of the session cookie; the `__Host-` prefix forces `Secure`,
/// `Path=/` and no `Domain` (§5.11.2, AC-21).
///
/// Spec: §5.11.2
pub const SESSION_COOKIE: &str = "__Host-session";

/// Failed logins allowed per normalised email within the window before the
/// `429` lockout (§5.11.2, AC-20).
///
/// Spec: §5.11.2
pub const LOGIN_FAILURES_LIMIT: usize = 6;

/// Lockout window and length (§5.11.2): 15 min.
///
/// Spec: §5.11.2
pub const LOGIN_FAILURES_WINDOW: Duration = Duration::from_secs(15 * 60);

/// Password reset requests allowed per address per hour (§5.11.2); the
/// next one within the hour gets `429 rate_limited`.
///
/// Spec: §5.11.2
pub const RESET_REQUESTS_LIMIT: usize = 3;

/// Window of the reset request limit (§5.11.2): 1 h.
///
/// Spec: §5.11.2
pub const RESET_REQUESTS_WINDOW: Duration = Duration::from_secs(3600);

/// Sliding-window rate limit per address, keyed by the SHA-256 of the
/// lowercased address (no plain addresses in memory keys, §5.7.3): used
/// for password reset requests – 3 per address per hour (§5.11.2).
///
/// Spec: §5.11.2, §5.7.3
#[derive(Default)]
pub struct AddressRateLimit {
    hits: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl AddressRateLimit {
    /// Records one request for `key` and returns `Some(seconds to wait)`
    /// when the limit is reached → `429 rate_limited` with `Retry-After`
    /// (§5.10.6); the caller then does not act on the request.
    ///
    /// Spec: §5.11.2, §5.10.6
    pub fn record_and_check(&self, key: &str, limit: usize, window: Duration) -> Option<u64> {
        let now = Instant::now();
        let Ok(mut hits) = self.hits.lock() else {
            return None;
        };
        let times = hits.entry(key.to_owned()).or_default();
        times.push_back(now);
        times.retain(|t| now.saturating_duration_since(*t) <= window);
        if times.len() > limit {
            // Wait until the oldest counted request leaves the window.
            let first = *times.front()?;
            let remaining = window.saturating_sub(now.saturating_duration_since(first));
            return Some(remaining.as_secs().max(1));
        }
        None
    }
}

/// In-memory failed-login counters keyed by SHA-256 of the lowercased email
/// (no addresses in logs or the database, §5.7.3), plus a per-IP counter
/// (§5.11.2 "additionally per IP"). Expired entries are swept.
///
/// Spec: §5.11.2, §5.7.3
pub struct LoginLockout {
    by_email: Mutex<HashMap<String, VecDeque<Instant>>>,
    by_ip: Mutex<HashMap<std::net::IpAddr, VecDeque<Instant>>>,
    last_sweep: Mutex<Instant>,
}

impl Default for LoginLockout {
    fn default() -> Self {
        Self {
            by_email: Mutex::new(HashMap::new()),
            by_ip: Mutex::new(HashMap::new()),
            last_sweep: Mutex::new(Instant::now()),
        }
    }
}

impl LoginLockout {
    /// Creates the limiter.
    pub fn new() -> Self {
        Self::default()
    }

    /// Seconds until the lockout ends, when `key` is locked (failures >=
    /// limit within the window). Sweeps expired entries periodically.
    ///
    /// Spec: §5.11.2
    fn locked_for(
        map: &Mutex<HashMap<String, VecDeque<Instant>>>,
        key: &str,
        now: Instant,
    ) -> Option<Duration> {
        let mut map = map.lock().ok()?;
        let times = map.get_mut(key)?;
        times.retain(|t| now.saturating_duration_since(*t) <= LOGIN_FAILURES_WINDOW);
        if times.len() >= LOGIN_FAILURES_LIMIT {
            // Locked for the window from the first counted failure.
            let first = *times.front()?;
            let remaining =
                LOGIN_FAILURES_WINDOW.saturating_sub(now.saturating_duration_since(first));
            return Some(remaining.max(Duration::from_secs(1)));
        }
        None
    }

    /// Whether the email (hashed key) is locked; `Some(seconds)` when locked.
    ///
    /// Spec: §5.11.2
    pub fn email_locked(&self, email_key: &str) -> Option<Duration> {
        let now = Instant::now();
        self.maybe_sweep(now);
        Self::locked_for(&self.by_email, email_key, now)
    }

    /// Whether the client IP is locked (same limit/window, §5.11.2).
    ///
    /// Spec: §5.11.2
    pub fn ip_locked(&self, ip: std::net::IpAddr) -> Option<Duration> {
        let now = Instant::now();
        Self::locked_for_ip(&self.by_ip, ip, now)
    }

    fn locked_for_ip(
        map: &Mutex<HashMap<std::net::IpAddr, VecDeque<Instant>>>,
        ip: std::net::IpAddr,
        now: Instant,
    ) -> Option<Duration> {
        let mut map = map.lock().ok()?;
        let times = map.get_mut(&ip)?;
        times.retain(|t| now.saturating_duration_since(*t) <= LOGIN_FAILURES_WINDOW);
        if times.len() >= LOGIN_FAILURES_LIMIT {
            let first = *times.front()?;
            let remaining =
                LOGIN_FAILURES_WINDOW.saturating_sub(now.saturating_duration_since(first));
            return Some(remaining.max(Duration::from_secs(1)));
        }
        None
    }

    /// Records one failed login for the email key and the client IP.
    ///
    /// Spec: §5.11.2
    pub fn record_failure(&self, email_key: &str, ip: std::net::IpAddr) {
        let now = Instant::now();
        self.maybe_sweep(now);
        if let Ok(mut map) = self.by_email.lock() {
            map.entry(email_key.to_owned()).or_default().push_back(now);
        }
        if let Ok(mut map) = self.by_ip.lock() {
            map.entry(ip).or_default().push_back(now);
        }
    }

    /// Clears the counters of an email after a successful login (§5.11.2).
    ///
    /// Spec: §5.11.2
    pub fn reset(&self, email_key: &str) {
        if let Ok(mut map) = self.by_email.lock() {
            map.remove(email_key);
        }
    }

    fn maybe_sweep(&self, now: Instant) {
        let Ok(mut last) = self.last_sweep.lock() else {
            return;
        };
        if now.saturating_duration_since(*last) < LOGIN_FAILURES_WINDOW {
            return;
        }
        *last = now;
        drop(last);
        fn sweep<K: Eq + std::hash::Hash>(
            map: &Mutex<HashMap<K, VecDeque<Instant>>>,
            now: Instant,
        ) {
            if let Ok(mut map) = map.lock() {
                map.retain(|_, times| {
                    times.retain(|t| now.saturating_duration_since(*t) <= LOGIN_FAILURES_WINDOW);
                    !times.is_empty()
                });
            }
        }
        sweep(&self.by_email, now);
        sweep(&self.by_ip, now);
    }
}

/// `POST /api/v1/auth/login` body (§5.10.5). Unknown fields → `400
/// unknown_field` (deny_unknown_fields + the §5.10.1 mapping).
///
/// Spec: §5.10.5
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LoginInput {
    pub email: String,
    pub password: String,
}

/// `Me` payload (§5.10.5): account, role, club slug and status.
///
/// Spec: §5.10.5
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Me {
    pub email: String,
    pub email_verified: bool,
    pub is_admin: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub club: Option<MeClub>,
}

/// The club part of [`Me`].
///
/// Spec: §5.10.5
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct MeClub {
    pub slug: String,
    pub name: String,
    pub status: String,
}

/// Builds `Me` from the account and its actor row (if any).
///
/// Spec: §5.10.5
pub async fn me_of(data: &FedData, account: &Account) -> ApiResult<Me> {
    let club = match account.actor_id {
        Some(actor_id) => {
            let actor = find_actor_by_id(&data.db, actor_id)
                .await
                .map_err(|_| ApiError::Internal)?
                .ok_or(ApiError::Internal)?;
            Some(MeClub {
                slug: actor.slug,
                name: actor.name,
                status: actor.status,
            })
        }
        None => None,
    };
    Ok(Me {
        email: account.email.clone(),
        email_verified: account.email_verified_at.is_some(),
        is_admin: account.is_admin,
        club,
    })
}

/// `POST /api/v1/auth/login` – uniform failures for unknown email and wrong
/// password (dummy hash, §5.11.2); `403 email_not_verified` only after the
/// password is correct; lockout → `429 rate_limited` with `Retry-After`.
/// Sets the `__Host-session` cookie and answers `200 Me`. Admin logins write
/// `audit_log` entries: `admin login` on success, `failed admin login` on a
/// failed attempt on an admin account (§5.11.5).
///
/// Spec: §5.10.3, §5.10.5, §5.11.2, §5.11.5, §5.8 AC-20
#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    request_body = LoginInput,
    responses((status = 200, body = Me), (status = 401, description = "invalid credentials", body = serde_json::Value), (status = 403, description = "email not verified", body = serde_json::Value), (status = 429, description = "locked out", body = serde_json::Value))
)]
pub async fn login(
    data: FedData,
    peer: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>,
    req: Request<Body>,
) -> ApiResult<Response> {
    let input: LoginInput = crate::api::parse_json(req).await?;
    let email_key = hex_sha256(input.email.to_lowercase().as_bytes());
    // Client IP: the peer address (ConnectInfo), loopback without it (tests).
    let ip = peer
        .map(|p| p.0.ip())
        .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    if let Some(secs) = data.login_lockout.email_locked(&email_key) {
        return Err(ApiError::RateLimited(Some(secs.as_secs())));
    }
    if let Some(secs) = data.login_lockout.ip_locked(ip) {
        return Err(ApiError::RateLimited(Some(secs.as_secs())));
    }
    let account = find_account_by_email(&data.db, &input.email)
        .await
        .map_err(|_| ApiError::Internal)?;
    let (ok, account): (bool, Option<Account>) = match &account {
        Some(account) => (
            verify_password(&input.password, &account.pw_hash).await,
            Some(account.clone()),
        ),
        None => (
            verify_password(&input.password, accounts::dummy_hash()).await,
            None,
        ),
    };
    if !ok {
        // Failed login on an admin account → audit entry (§5.11.5); the
        // response stays uniform for known and unknown emails (AC-20),
        // and `detail` never contains the password.
        if let Some(account) = &account {
            if account.is_admin {
                crate::db::audit::log(
                    &data.db,
                    None,
                    "failed admin login",
                    Some(&input.email),
                    "api",
                )
                .await
                .map_err(|_| ApiError::Internal)?;
            }
        }
        data.login_lockout.record_failure(&email_key, ip);
        // The 6th failure within 15 min → 429 for the remaining window.
        if let Some(secs) = data.login_lockout.email_locked(&email_key) {
            return Err(ApiError::RateLimited(Some(secs.as_secs())));
        }
        return Err(ApiError::InvalidCredentials);
    }
    let Some(account) = account else {
        // Unknown email but the dummy hash matched (impossible in
        // practice); treat as invalid credentials without recording.
        return Err(ApiError::InvalidCredentials);
    };
    data.login_lockout.reset(&email_key);
    if account.email_verified_at.is_none() {
        // Checked only after the password is correct (§5.10.5).
        return Err(ApiError::EmailNotVerified);
    }
    let (value, _session) = create_session(&data.db, account.id, account.is_admin)
        .await
        .map_err(|_| ApiError::Internal)?;
    touch_last_login(&data.db, account.id)
        .await
        .map_err(|_| ApiError::Internal)?;
    if account.is_admin {
        // Admin login → audit entry (§5.11.5), naming the account.
        crate::db::audit::log(
            &data.db,
            Some(account.id),
            "admin login",
            Some(&account.email),
            "api",
        )
        .await
        .map_err(|_| ApiError::Internal)?;
    }
    let me = me_of(&data, &account).await?;
    let mut response = (StatusCode::OK, Json(me)).into_response();
    set_session_cookie(&mut response, &value);
    Ok(response)
}

/// `POST /api/v1/auth/logout` – deletes the session row, clears the cookie,
/// `204` (§5.10.5).
///
/// Spec: §5.10.3, §5.10.5, §5.11.2
#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    responses((status = 204, description = "logged out"), (status = 401, description = "no session", body = serde_json::Value))
)]
pub async fn logout(data: FedData, headers: HeaderMap) -> ApiResult<Response> {
    let Some(value) = session_cookie_value(&headers) else {
        return Err(ApiError::Unauthenticated);
    };
    let id_hash = hex_sha256(value.as_bytes());
    delete_session(&data.db, &id_hash)
        .await
        .map_err(|_| ApiError::Internal)?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    clear_session_cookie(&mut response);
    Ok(response)
}

/// `GET /api/v1/auth/me` – `200 Me` or `401 unauthenticated`
/// (§5.10.3, §5.10.5).
///
/// Spec: §5.10.3, §5.10.5
#[utoipa::path(
    get,
    path = "/api/v1/auth/me",
    responses((status = 200, body = Me), (status = 401, description = "unauthenticated", body = serde_json::Value))
)]
pub async fn me(session: Session, data: FedData) -> ApiResult<Json<Me>> {
    let account = find_account_by_id_pub(&data, session.account.id).await?;
    Ok(Json(me_of(&data, &account).await?))
}

/// Finds the account of a session's account id.
///
/// Spec: §5.10.3
async fn find_account_by_id_pub(data: &FedData, id: i64) -> ApiResult<Account> {
    accounts::find_account_by_id(&data.db, id)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::Unauthenticated)
}

/// The authenticated session: cookie `__Host-session` → SHA-256 → `session`
/// row (absolute expiry checked in the DB function, idle window here), plus
/// the account. `401 unauthenticated` when absent/expired (AC-21).
///
/// Spec: §5.10.2, §5.11.2, ADR 0011
pub struct Session {
    pub account: Account,
    pub id_hash: String,
}

#[async_trait::async_trait]
impl<S> FromRequestParts<S> for Session
where
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let headers = &parts.headers;
        let Some(value) = session_cookie_value(headers) else {
            return Err(ApiError::Unauthenticated);
        };
        let id_hash = hex_sha256(value.as_bytes());
        // The pool comes from the federation extension (`FederationConfig`
        // is inserted by `FederationMiddleware`, axum/middleware.rs of the
        // library).
        let federation = parts
            .extensions
            .get::<activitypub_federation::config::FederationConfig<crate::AppState>>()
            .ok_or(ApiError::Internal)?;
        let data = federation.to_request_data();
        let session = find_session(&data.db, &value)
            .await
            .map_err(|_| ApiError::Internal)?
            .ok_or(ApiError::Unauthenticated)?;
        // Idle timeout (§5.11.2): 8 h normal, 2 h admin.
        let account = accounts::find_account_by_id(&data.db, session.account_id)
            .await
            .map_err(|_| ApiError::Internal)?
            .ok_or(ApiError::Unauthenticated)?;
        let idle = if account.is_admin {
            accounts::ADMIN_IDLE_TIMEOUT
        } else {
            accounts::IDLE_TIMEOUT
        };
        let last_seen = chrono::DateTime::parse_from_rfc3339(&session.last_seen_at)
            .map(|d| d.with_timezone(&chrono::Utc))
            .ok();
        if last_seen.is_none_or(|l| {
            chrono::Utc::now() - l > chrono::Duration::from_std(idle).unwrap_or_default()
        }) {
            let _ = delete_session(&data.db, &id_hash).await;
            return Err(ApiError::Unauthenticated);
        }
        let _ = touch_session(&data.db, &id_hash).await;
        Ok(Session { account, id_hash })
    }
}

/// Extracts the `__Host-session` cookie value from the headers.
///
/// Spec: §5.11.2
pub fn session_cookie_value(headers: &HeaderMap) -> Option<String> {
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
    for pair in cookie.split(';') {
        let pair = pair.trim();
        if let Some((name, value)) = pair.split_once('=') {
            if name == SESSION_COOKIE && !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

/// Sets the `__Host-session` cookie: `HttpOnly; Secure; SameSite=Lax;
/// Path=/` (AC-21; the `__Host-` prefix forces Secure/Path=/ and no Domain).
///
/// Spec: §5.11.2, §5.8 AC-21
pub fn set_session_cookie(response: &mut Response, value: &str) {
    let cookie = format!("{SESSION_COOKIE}={value}; HttpOnly; Secure; SameSite=Lax; Path=/");
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(header::SET_COOKIE, v);
    }
}

/// Clears the session cookie (logout).
///
/// Spec: §5.11.2
pub fn clear_session_cookie(response: &mut Response) {
    let cookie = format!("{SESSION_COOKIE}=; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=0");
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(header::SET_COOKIE, v);
    }
}

/// The club account of a session (actor row); `403 forbidden` for admins
/// on club endpoints is applied by the caller.
///
/// Spec: §5.10.3
pub async fn club_of_session(
    data: &FedData,
    session: &Session,
) -> ApiResult<crate::db::models::Actor> {
    if session.account.is_admin {
        return Err(ApiError::Forbidden);
    }
    let actor_id = session.account.actor_id.ok_or(ApiError::Forbidden)?;
    find_actor_by_id(&data.db, actor_id)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::NotFound)
}
