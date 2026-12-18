//! Authentication endpoints (§5.10.3): `POST /api/v1/auth/register`,
//! `POST /api/v1/auth/login`, `POST /api/v1/auth/logout`,
//! `GET /api/v1/auth/me`. Sessions are server-side
//! rows; the cookie `__Host-session` carries a random 256-bit value, only its
//! SHA-256 is stored (§5.11.2, ADR 0011). Failed logins are counted per
//! normalised email (SHA-256 key) in memory: the 6th failure within 15 min
//! gives `429` for 15 min, for known and unknown emails alike (uniform
//! failures, dummy hash). Registration per §5.11.1: pending club + account +
//! verification mail (M-01), 3 per IP per hour (§5.11.2).
//!
//! Spec: §5.10.2, §5.10.3, §5.10.5, §5.11.1, §5.11.2, ADR 0011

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

/// Registrations allowed per IP per hour (§5.11.2); the next one within the
/// hour gets `429 rate_limited` with `Retry-After`.
///
/// Spec: §5.11.2
pub const REGISTRATIONS_LIMIT: usize = 3;

/// Window of the registration rate limit (§5.11.2): 1 h.
///
/// Spec: §5.11.2
pub const REGISTRATIONS_WINDOW: Duration = Duration::from_secs(3600);

/// At most 50 verified pending clubs (§5.11.1 step 2); further
/// registrations get `429 pending_limit_reached`.
///
/// Spec: §5.11.1
pub const PENDING_LIMIT: i64 = 50;

/// Sliding-window rate limit per address, keyed by the SHA-256 of the
/// lowercased address (no plain addresses in memory keys, §5.7.3): used
/// for password reset requests – 3 per address per hour (§5.11.2).
///
/// Spec: §5.11.2, §5.7.3
#[derive(Default)]
pub struct AddressRateLimit {
    hits: Mutex<HashMap<String, VecDeque<Instant>>>,
}

/// Most keys an [`AddressRateLimit`] holds. The keys are chosen by clients
/// (addresses, IPs), so without a cap the map is a memory-exhaustion
/// vector; when it is full after a sweep, new keys are refused (`429`)
/// rather than stored – failing closed.
///
/// Spec: §5.11.2, §5.12
pub const RATE_LIMIT_MAX_KEYS: usize = 100_000;

impl AddressRateLimit {
    /// Records one request for `key` and returns `Some(seconds to wait)`
    /// when the limit is reached → `429 rate_limited` with `Retry-After`
    /// (§5.10.6); the caller then does not act on the request.
    ///
    /// Spec: §5.11.2, §5.10.6
    pub fn record_and_check(&self, key: &str, limit: usize, window: Duration) -> Option<u64> {
        let now = Instant::now();
        let Ok(mut hits) = self.hits.lock() else {
            // A poisoned lock fails closed: no unlimited requests.
            return Some(window.as_secs().max(1));
        };
        if !hits.contains_key(key) && hits.len() >= RATE_LIMIT_MAX_KEYS {
            // Sweep keys whose whole window has passed, then refuse new
            // keys if the map is still full.
            hits.retain(|_, times| {
                times.retain(|t| now.saturating_duration_since(*t) <= window);
                !times.is_empty()
            });
            if hits.len() >= RATE_LIMIT_MAX_KEYS {
                return Some(window.as_secs().max(1));
            }
        }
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
        self.maybe_sweep(now);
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
pub async fn login(data: FedData, req: Request<Body>) -> ApiResult<Response> {
    // Client IP as for every other limit (§5.12): behind the reverse proxy
    // the peer is the proxy, so the last untrusted `X-Forwarded-For` entry
    // from a `[limits] trusted_proxies` peer is used. With the bare peer
    // address all clients would share one lockout bucket, and six failures
    // from anyone would lock everybody out.
    let ip = crate::ratelimit::client_ip(
        req.headers(),
        req.extensions(),
        &data.config.limits.trusted_proxies,
    );
    let ip = crate::ratelimit::ip_bucket(ip);
    let input: LoginInput = crate::api::parse_json(req).await?;
    let email_key = hex_sha256(input.email.trim().to_lowercase().as_bytes());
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
    // §5.11.2: re-hash on login when the Argon2 parameters changed. Best
    // effort – a failure here must not fail a correct login.
    if accounts::needs_rehash(&account.pw_hash) {
        if let Ok(new_hash) = accounts::hash_password(&input.password).await {
            if let Err(err) =
                accounts::upgrade_hash(&data.db, account.id, &account.pw_hash, &new_hash).await
            {
                tracing::warn!(%err, "password re-hash failed");
            }
        }
    }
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

/// `POST /api/v1/auth/password/forgot` body (§5.10.5).
///
/// Spec: §5.10.5
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PasswordForgotInput {
    pub email: String,
}

/// `POST /api/v1/auth/password/reset` body (§5.10.5).
///
/// Spec: §5.10.5
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PasswordResetInput {
    pub token: String,
    pub password: String,
}

/// `POST /api/v1/auth/verify-email` body (§5.10.5).
///
/// Spec: §5.10.5
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VerifyEmailInput {
    pub token: String,
}

/// Queues a mail inside the given transaction (§5.11.7, ADR 0019):
/// `mail_job` with `[smtp]`, `pending_mail` without.
///
/// Spec: §5.11.7, ADR 0019
async fn queue_mail_in_tx(
    data: &FedData,
    tx: &mut sqlx::SqliteTransaction<'_>,
    mail: &crate::mail::OutgoingMail,
) -> ApiResult<()> {
    let result = if crate::mail::smtp_enabled(data) {
        crate::mail::insert_job(&mut **tx, mail).await
    } else {
        crate::mail::insert_pending(&mut **tx, mail).await
    };
    result.map_err(|_| ApiError::Internal)
}

/// Whether a token row is past its expiry (§5.11.2).
fn token_is_expired(token: &crate::db::models::Token) -> bool {
    chrono::DateTime::parse_from_rfc3339(&token.expires_at)
        .map(|e| e.with_timezone(&chrono::Utc) <= chrono::Utc::now())
        .unwrap_or(true)
}

/// Classifies a looked-up token per §5.10.6: unknown, already used or the
/// wrong purpose → `invalid_token`; expired → `token_expired`.
///
/// Spec: §5.10.6, §5.11.2
fn token_error(token: Option<&crate::db::models::Token>, purpose: &str) -> Option<ApiError> {
    match token {
        None => Some(ApiError::InvalidToken),
        Some(t) if t.purpose != purpose => Some(ApiError::InvalidToken),
        Some(t) if t.used_at.is_some() => Some(ApiError::InvalidToken),
        Some(t) if token_is_expired(t) => Some(ApiError::TokenExpired),
        _ => None,
    }
}

/// The club name and slug of an account, for the password policy
/// (§5.11.2: blocklist plus club name, slug and email).
///
/// Spec: §5.11.2
async fn club_name_slug_of(
    data: &FedData,
    account: &Account,
) -> ApiResult<(Option<String>, Option<String>)> {
    match account.actor_id {
        Some(actor_id) => {
            let actor = find_actor_by_id(&data.db, actor_id)
                .await
                .map_err(|_| ApiError::Internal)?
                .ok_or(ApiError::InvalidToken)?;
            Ok((Some(actor.name), Some(actor.slug)))
        }
        None => Ok((None, None)),
    }
}

/// `POST /api/v1/auth/password/forgot` – always `202` (§5.10.5), for known
/// and unknown addresses alike (§5.11.2: never reveal whether an email is
/// registered); reset requests are limited to 3 per address per hour
/// (§5.11.2). For a known address a `reset_password` token (1 h, §5.11.2)
/// is created and M-07 (§5.11.7) is queued in the same transaction; for an
/// unknown address nothing is stored and no mail goes out (§5.11.7).
///
/// Spec: §5.10.3, §5.10.5, §5.11.2, §5.11.7, §5.8 AC-31
#[utoipa::path(
    post,
    path = "/api/v1/auth/password/forgot",
    request_body = PasswordForgotInput,
    responses(
        (status = 202, description = "always, known or unknown address"),
        (status = 429, description = "3 requests per address per hour", body = serde_json::Value)
    )
)]
pub async fn password_forgot(data: FedData, req: Request<Body>) -> ApiResult<StatusCode> {
    let input: PasswordForgotInput = crate::api::parse_json(req).await?;
    // §5.11.2: 3 per address per hour, keyed by the SHA-256 of the
    // lowercased address (no plain addresses in memory, §5.7.3).
    let key = hex_sha256(input.email.to_lowercase().as_bytes());
    if let Some(secs) =
        data.reset_requests
            .record_and_check(&key, RESET_REQUESTS_LIMIT, RESET_REQUESTS_WINDOW)
    {
        return Err(ApiError::RateLimited(Some(secs)));
    }
    if let Some(account) = find_account_by_email(&data.db, &input.email)
        .await
        .map_err(|_| ApiError::Internal)?
    {
        // M-07 only for a known address (§5.11.7); the response is the
        // same either way.
        let mut tx = crate::db::begin_write(&data.db)
            .await
            .map_err(|_| ApiError::Internal)?;
        let (token, _) = crate::db::tokens::create_token(
            &mut *tx,
            account.id,
            crate::db::tokens::RESET_PASSWORD,
            None,
            crate::db::tokens::RESET_VALIDITY,
        )
        .await
        .map_err(|_| ApiError::Internal)?;
        let link = data.config.web_reset_password_url(&token);
        let p = crate::mail::MailParams {
            link: &link,
            ..crate::mail::params_of(&data, |_| ())
        };
        let mail = crate::mail::render(
            data.config.locale(),
            crate::mail::MailId::M07,
            &account.email,
            &p,
        );
        queue_mail_in_tx(&data, &mut tx, &mail).await?;
        tx.commit().await.map_err(|_| ApiError::Internal)?;
    }
    Ok(StatusCode::ACCEPTED)
}

/// `POST /api/v1/auth/password/reset` – `{token, password}` (§5.10.5):
/// the token is single use and valid 1 h (§5.11.2); a valid reset sets the
/// new password (policy §5.11.2), revokes **all** sessions and queues M-08
/// (§5.11.7) in the same transaction; `204`.
///
/// Spec: §5.10.3, §5.10.5, §5.11.2, §5.11.7, §5.8 AC-31
#[utoipa::path(
    post,
    path = "/api/v1/auth/password/reset",
    request_body = PasswordResetInput,
    responses(
        (status = 204, description = "password set, all sessions revoked"),
        (status = 422, description = "invalid or expired token, password policy", body = serde_json::Value)
    )
)]
pub async fn password_reset(data: FedData, req: Request<Body>) -> ApiResult<StatusCode> {
    let input: PasswordResetInput = crate::api::parse_json(req).await?;
    let token = crate::db::tokens::find_token(&data.db, &input.token)
        .await
        .map_err(|_| ApiError::Internal)?;
    if let Some(err) = token_error(token.as_ref(), crate::db::tokens::RESET_PASSWORD) {
        return Err(err);
    }
    let Some(token) = token else {
        return Err(ApiError::InvalidToken); // unreachable: token_error checks
    };
    let account = accounts::find_account_by_id(&data.db, token.account_id)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::InvalidToken)?;
    // Password policy (§5.11.2) before the token is claimed, so a weak
    // password does not burn it.
    let (club_name, slug) = club_name_slug_of(&data, &account).await?;
    if let Err(code) = accounts::validate_password(
        &input.password,
        club_name.as_deref(),
        slug.as_deref(),
        Some(&account.email),
    ) {
        return Err(ApiError::validation("password", code));
    }
    let hash = accounts::hash_password(&input.password)
        .await
        .map_err(|_| ApiError::Internal)?;
    // Single-use claim (§5.11.2): loses the race only against a concurrent
    // request with the same token.
    if crate::db::tokens::claim_token(&data.db, &input.token)
        .await
        .map_err(|_| ApiError::Internal)?
        .is_none()
    {
        return Err(ApiError::InvalidToken);
    }
    // New password + M-08 (§5.11.7) in one transaction; all sessions are
    // revoked (§5.11.2).
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(|_| ApiError::Internal)?;
    accounts::set_password_in_tx(&mut tx, account.id, &hash, None)
        .await
        .map_err(|_| ApiError::Internal)?;
    let date = data
        .config
        .locale()
        .mail_date(chrono::Utc::now(), &data.config.instance.timezone);
    let reset_link = data.config.web_forgot_password_url();
    let p = crate::mail::MailParams {
        date: &date,
        reset_link: &reset_link,
        ..crate::mail::params_of(&data, |_| ())
    };
    let mail = crate::mail::render(
        data.config.locale(),
        crate::mail::MailId::M08,
        &account.email,
        &p,
    );
    queue_mail_in_tx(&data, &mut tx, &mail).await?;
    tx.commit().await.map_err(|_| ApiError::Internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/auth/verify-email` – `{token}` (§5.10.5): a
/// `change_email` token sets the new address (§5.10.5) and queues M-09
/// (§5.11.7) to the old one in the same transaction; a `verify_email`
/// token sets `email_verified_at` and notifies the admin (M-02, §5.11.1
/// step 2, with the §5.10.5 `flags`); `204`.
///
/// Spec: §5.10.3, §5.10.5, §5.11.1, §5.11.7, §5.8 AC-19, AC-31
#[utoipa::path(
    post,
    path = "/api/v1/auth/verify-email",
    request_body = VerifyEmailInput,
    responses(
        (status = 204, description = "verified"),
        (status = 422, description = "invalid or expired token", body = serde_json::Value),
        (status = 409, description = "new address taken meanwhile", body = serde_json::Value)
    )
)]
pub async fn verify_email(data: FedData, req: Request<Body>) -> ApiResult<StatusCode> {
    use crate::db::tokens::{CHANGE_EMAIL, VERIFY_EMAIL};
    let input: VerifyEmailInput = crate::api::parse_json(req).await?;
    let token = crate::db::tokens::find_token(&data.db, &input.token)
        .await
        .map_err(|_| ApiError::Internal)?;
    let purpose = token
        .as_ref()
        .map(|t| t.purpose.clone())
        .unwrap_or_default();
    if purpose != CHANGE_EMAIL && purpose != VERIFY_EMAIL {
        return Err(ApiError::InvalidToken); // unknown or wrong purpose (§5.10.6)
    }
    if let Some(err) = token_error(token.as_ref(), &purpose) {
        return Err(err);
    }
    let Some(token) = token else {
        return Err(ApiError::InvalidToken); // unreachable: token_error checks
    };
    let account = accounts::find_account_by_id(&data.db, token.account_id)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::InvalidToken)?;
    // Single-use claim (§5.11.2).
    if crate::db::tokens::claim_token(&data.db, &input.token)
        .await
        .map_err(|_| ApiError::Internal)?
        .is_none()
    {
        return Err(ApiError::InvalidToken);
    }
    if purpose == VERIFY_EMAIL {
        // §5.11.1 step 2: the registration counts as verified; the admin
        // is notified (M-02, §5.11.7) in the same transaction (ADR 0019) –
        // only for registrations, i.e. accounts with a club.
        let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let mut tx = crate::db::begin_write(&data.db)
            .await
            .map_err(|_| ApiError::Internal)?;
        sqlx::query(
            "UPDATE account SET email_verified_at = COALESCE(email_verified_at, ?) WHERE id = ?",
        )
        .bind(&now)
        .bind(account.id)
        .execute(&mut *tx)
        .await
        .map_err(|_| ApiError::Internal)?;
        if let Some(actor_id) = account.actor_id {
            let club = find_actor_by_id(&data.db, actor_id)
                .await
                .map_err(|_| ApiError::Internal)?;
            if let Some(club) = club {
                let flag_strings = crate::api::admin::club_flags(&data.config, &club);
                let flags: Vec<&str> = flag_strings.iter().map(String::as_str).collect();
                let locality = club.locality.clone().unwrap_or_default();
                let admin_link = data.config.web_admin_club_url(club.id);
                let p = crate::mail::MailParams {
                    club: &club.name,
                    slug: &club.slug,
                    locality: &locality,
                    flags: &flags,
                    admin_link: &admin_link,
                    ..crate::mail::params_of(&data, |_| ())
                };
                let mail = crate::mail::render(
                    data.config.locale(),
                    crate::mail::MailId::M02,
                    &data.config.admin_email,
                    &p,
                );
                queue_mail_in_tx(&data, &mut tx, &mail).await?;
            }
        }
        tx.commit().await.map_err(|_| ApiError::Internal)?;
        return Ok(StatusCode::NO_CONTENT);
    }
    // change_email (§5.10.5): set the new address, M-09 to the old one.
    let new_email = token.new_email.clone().ok_or(ApiError::InvalidToken)?;
    if let Some(taken) = accounts::find_account_by_email(&data.db, &new_email)
        .await
        .map_err(|_| ApiError::Internal)?
    {
        if taken.id != account.id {
            // Taken by another account between the change request and the
            // verification (§5.10.5): the change is refused.
            return Err(ApiError::InvalidState);
        }
    }
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(|_| ApiError::Internal)?;
    sqlx::query("UPDATE account SET email = ? WHERE id = ?")
        .bind(&new_email)
        .bind(account.id)
        .execute(&mut *tx)
        .await
        .map_err(|_| ApiError::Internal)?;
    let date = data
        .config
        .locale()
        .mail_date(chrono::Utc::now(), &data.config.instance.timezone);
    let p = crate::mail::MailParams {
        date: &date,
        new_email: new_email.as_str(),
        ..crate::mail::params_of(&data, |_| ())
    };
    let mail = crate::mail::render(
        data.config.locale(),
        crate::mail::MailId::M09,
        &account.email,
        &p,
    );
    queue_mail_in_tx(&data, &mut tx, &mail).await?;
    tx.commit().await.map_err(|_| ApiError::Internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `address` part of [`RegisterInput`] (§5.10.5: all three fields required).
///
/// Spec: §5.10.5, §5.11.1
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegisterAddressInput {
    pub street: Option<String>,
    pub postal_code: Option<String>,
    pub locality: Option<String>,
}

/// `location` part of [`RegisterInput`] (§5.10.5): `lat`/`lon`, both or
/// none (§5.11.6).
///
/// Spec: §5.10.5, §5.11.6
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegisterLocationInput {
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

/// `POST /api/v1/auth/register` body (§5.10.5). `website_url` is the
/// honeypot and must be empty; unknown fields → `400 unknown_field`.
///
/// Spec: §5.10.5, §5.11.1
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegisterInput {
    pub name: Option<String>,
    pub slug: Option<String>,
    pub legal_form: Option<String>,
    pub register_nr: Option<String>,
    pub register_court: Option<String>,
    pub category: Option<String>,
    pub address: Option<RegisterAddressInput>,
    pub location: Option<RegisterLocationInput>,
    pub website: Option<String>,
    pub email: Option<String>,
    pub password: Option<String>,
    pub declaration_accepted: Option<bool>,
    pub declaration_version: Option<String>,
    pub terms_version: Option<String>,
    pub website_url: Option<String>,
}

/// Response of `POST /api/v1/auth/register` (§5.10.5): always
/// `{status: "pending"}`.
///
/// Spec: §5.10.5
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct RegisterOutput {
    pub status: String,
}

/// Validates the slug of a registration (§5.3 Slugs): 3–40 characters of
/// `[a-z0-9-]`, starting with a letter, no trailing or double hyphen;
/// lowercased. Returns the §5.10.6 field code.
///
/// Spec: §5.3, §5.10.6
fn validate_slug_shape(config: &crate::config::Config, raw: &str) -> Result<String, &'static str> {
    let slug = raw.trim().to_lowercase();
    let len = slug.chars().count();
    if !(3..=40).contains(&len) {
        return Err("invalid_format");
    }
    let mut chars = slug.chars();
    let first = chars.next().unwrap_or_default();
    if !first.is_ascii_lowercase() {
        return Err("invalid_format");
    }
    for c in chars {
        if !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            return Err("invalid_format");
        }
    }
    if slug.starts_with('-') || slug.ends_with('-') || slug.contains("--") {
        return Err("invalid_format");
    }
    if config.reserved_slugs().contains(&slug) {
        return Err("slug_reserved");
    }
    Ok(slug)
}

/// Validates a registration (§5.11.1, §5.10.5) and returns the field codes
/// of §5.10.6 (dotted for nested fields, e.g. `address.postal_code`); an
/// empty map means valid. The postal code and the coordinates are **not**
/// refused when they lie outside the region – they are flagged for the
/// admin (§5.11.1 step 1, §5.10.5 `flags`).
///
/// Spec: §5.11.1, §5.10.5, §5.10.6
fn validate_registration(
    config: &crate::config::Config,
    input: &RegisterInput,
) -> std::collections::BTreeMap<String, String> {
    let mut fields = std::collections::BTreeMap::new();
    let name = input.name.as_deref().unwrap_or("").trim();
    if name.is_empty() {
        fields.insert("name".to_owned(), "required".to_owned());
    } else if name.chars().count() > crate::domain::club::MAX_CLUB_NAME {
        fields.insert("name".to_owned(), "too_long".to_owned());
    }
    let slug = input.slug.as_deref().unwrap_or("");
    let slug = match validate_slug_shape(config, slug) {
        Ok(slug) => slug,
        Err(code) => {
            fields.insert("slug".to_owned(), code.to_owned());
            String::new()
        }
    };
    let legal_form = input.legal_form.as_deref().unwrap_or("");
    if !matches!(legal_form, "registered" | "unregistered") {
        fields.insert("legal_form".to_owned(), "invalid_choice".to_owned());
    }
    if legal_form == "registered" {
        for (field, value) in [
            ("register_nr", input.register_nr.as_deref()),
            ("register_court", input.register_court.as_deref()),
        ] {
            if value.map(str::trim).unwrap_or("").is_empty() {
                fields.insert(field.to_owned(), "required".to_owned());
            }
        }
    }
    let category = input.category.as_deref().unwrap_or("");
    if crate::domain::category::Category::from_slug(category).is_none() {
        fields.insert("category".to_owned(), "invalid_choice".to_owned());
    }
    let address = input.address.as_ref();
    for field in ["street", "postal_code", "locality"] {
        let value = address
            .and_then(|a| match field {
                "street" => a.street.as_deref(),
                "postal_code" => a.postal_code.as_deref(),
                _ => a.locality.as_deref(),
            })
            .map(str::trim)
            .unwrap_or("");
        if value.is_empty() {
            fields.insert(format!("address.{field}"), "required".to_owned());
        }
    }
    if let Some(location) = &input.location {
        if location.lat.is_none() || location.lon.is_none() {
            fields.insert("location".to_owned(), "incomplete_location".to_owned());
        }
    }
    if let Some(website) = input.website.as_deref().filter(|w| !w.trim().is_empty()) {
        match url::Url::parse(website) {
            Ok(url) if url.scheme() == "https" => {}
            Ok(_) => {
                fields.insert("website".to_owned(), "must_be_https".to_owned());
            }
            Err(_) => {
                fields.insert("website".to_owned(), "invalid_format".to_owned());
            }
        }
    }
    let email = input.email.as_deref().unwrap_or("").trim().to_lowercase();
    // Same rules as an email change (§5.10.5): local and domain part, no
    // whitespace, at most 254 characters.
    if let Err(code) = crate::api::me::validate_email(&email) {
        fields.insert("email".to_owned(), code.to_owned());
    }
    // A missing password is `required`, not silently an empty one (§5.11.2).
    match input.password.as_deref() {
        None => {
            fields.insert("password".to_owned(), "required".to_owned());
        }
        Some(password) => {
            if let Err(code) = crate::db::accounts::validate_password(
                password,
                Some(name),
                Some(&slug),
                Some(&email),
            ) {
                fields.insert("password".to_owned(), code.to_owned());
            }
        }
    }
    if input.declaration_accepted != Some(true) {
        fields.insert("declaration_accepted".to_owned(), "must_be_true".to_owned());
    }
    // Stale texts (§5.10.6 `outdated`): the declaration version must match
    // the current one (§5.11.1); the terms version only when terms are
    // configured (§5.13).
    let declaration = crate::api::legal::declaration(config);
    if input.declaration_version.as_deref() != Some(declaration.version.as_str()) {
        fields.insert("declaration_version".to_owned(), "outdated".to_owned());
    }
    if let Ok(Some((terms_version, _))) = crate::api::legal::load_terms(config) {
        if input.terms_version.as_deref() != Some(terms_version.as_str()) {
            fields.insert("terms_version".to_owned(), "outdated".to_owned());
        }
    }
    fields
}

/// `POST /api/v1/auth/register` (§5.11.1, §5.10.5): creates the `pending`
/// club (invisible everywhere, AC-19) with its account and a verification
/// token (24 h, §5.11.2) and queues M-01 in the same transaction (ADR 0019).
/// `201 {status: "pending"}` – also when the email is already registered
/// (nothing stored, M-12 to that address, §5.11.7 throttle) or the honeypot
/// is filled (nothing stored, no mail). `403 registration_closed` when
/// registration is disabled; `429 rate_limited` from the 4th registration
/// per IP per hour (§5.11.2); `429 pending_limit_reached` at 50 verified
/// pending clubs (§5.11.1 step 2). Addresses outside the region are flagged
/// for the admin, not refused (§5.11.1, §5.10.5 `flags`).
///
/// Spec: §5.10.3, §5.10.5, §5.11.1, §5.11.2, §5.11.7, §5.8 AC-19
#[utoipa::path(
    post,
    path = "/api/v1/auth/register",
    request_body = RegisterInput,
    responses(
        (status = 201, description = "registered (pending)", body = RegisterOutput),
        (status = 403, description = "registration closed", body = serde_json::Value),
        (status = 422, description = "validation failed", body = serde_json::Value),
        (status = 429, description = "rate limited or pending limit reached", body = serde_json::Value)
    )
)]
pub async fn register(
    data: FedData,
    req: Request<Body>,
) -> ApiResult<(StatusCode, Json<RegisterOutput>)> {
    // `[instance] registration_open = false` disables register (§5.11.1).
    if !data.config.instance.registration_open {
        return Err(ApiError::RegistrationClosed);
    }
    // §5.11.2: 3 registrations per IP per hour, keyed by the IP (in memory
    // only, §5.7.3). Behind the reverse proxy the client IP is the last
    // untrusted `X-Forwarded-For` entry (§5.12, `[limits] trusted_proxies`);
    // otherwise every registration would share the proxy's address.
    let ip = crate::ratelimit::client_ip(
        req.headers(),
        req.extensions(),
        &data.config.limits.trusted_proxies,
    );
    if let Some(secs) = data.registration_attempts.record_and_check(
        &crate::ratelimit::ip_bucket(ip).to_string(),
        REGISTRATIONS_LIMIT,
        REGISTRATIONS_WINDOW,
    ) {
        return Err(ApiError::RateLimited(Some(secs)));
    }
    let input: RegisterInput = crate::api::parse_json(req).await?;
    // Honeypot (§5.10.5): filled → nothing stored, no mail, same answer.
    if input
        .website_url
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        return Ok((
            StatusCode::CREATED,
            Json(RegisterOutput {
                status: "pending".to_owned(),
            }),
        ));
    }
    // Validation (§5.10.6 field codes) before anything is read or stored.
    // It never depends on whether the email exists, so a `422` reveals
    // nothing about registered addresses (§5.11.2).
    let fields = validate_registration(&data.config, &input);
    if !fields.is_empty() {
        return Err(ApiError::ValidationFailed(fields));
    }
    let email = input.email.as_deref().unwrap_or("").trim().to_lowercase();
    let name = input.name.as_deref().unwrap_or("").trim().to_owned();
    let slug = validate_slug_shape(&data.config, input.slug.as_deref().unwrap_or(""))
        .map_err(|code| ApiError::validation("slug", code))?;
    let legal_form = input.legal_form.as_deref().unwrap_or("");
    let register_nr = input
        .register_nr
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let register_court = input
        .register_court
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let category = input.category.as_deref().unwrap_or("");
    let address = input.address.as_ref().expect("validated: address set");
    let street = address.street.as_deref().unwrap_or("").trim().to_owned();
    let postal_code = address
        .postal_code
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_owned();
    let locality = address.locality.as_deref().unwrap_or("").trim().to_owned();
    let (lat, lon) = match &input.location {
        Some(location) => {
            let lat = location.lat.expect("validated: location complete");
            let lon = location.lon.expect("validated: location complete");
            // §5.11.6: rounded to 6 decimals; the bbox check happens at the
            // admin view (flags), not here (§5.11.1: flagged, not refused).
            (
                Some((lat * 1e6).round() / 1e6),
                Some((lon * 1e6).round() / 1e6),
            )
        }
        None => (None, None),
    };
    let website = input
        .website
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    // Present after validation (`required` otherwise); no fallback value,
    // so no empty or fixed string can ever reach the hash.
    let Some(password) = input.password.as_deref() else {
        return Err(ApiError::validation("password", "required"));
    };
    // The declaration is stored verbatim with version and time (§5.11.1) –
    // the accepted text is the current one (validated above).
    let current_declaration = crate::api::legal::declaration(&data.config);
    let declaration = current_declaration.text;
    let declaration_version = input.declaration_version.clone().unwrap_or_default();
    let terms_version = input.terms_version.clone().unwrap_or_default();

    // Key pair for HTTP Signatures (§5.3, §5.5) [Conv] and the Argon2id
    // hash, both CPU-bound and off the async threads (§5.11.2). They run for
    // every valid request – also when the email turns out to be registered –
    // so the response time does not reveal registered addresses (§5.11.2).
    let (keys, hash) = tokio::join!(
        tokio::task::spawn_blocking(crate::federation::actors::generate_keypair),
        crate::db::accounts::hash_password(password),
    );
    let keys = keys
        .map_err(|_| ApiError::Internal)?
        .map_err(|_| ApiError::Internal)?;
    let hash = hash.map_err(|_| ApiError::Internal)?;
    let new_club = crate::db::actors::NewClub {
        slug: &slug,
        name: &name,
        status: "pending",
        summary: None,
        category: Some(category),
        legal_form: Some(legal_form),
        register_nr,
        register_court,
        website,
        street: Some(&street),
        postal_code: Some(&postal_code),
        locality: Some(&locality),
        lat,
        lon,
        keys: &keys,
    };
    // Every check that depends on stored data runs inside one write
    // transaction (`BEGIN IMMEDIATE` serialises writers), so two concurrent
    // registrations cannot both pass the slug, email or pending-limit check
    // (§5.3 unique slug, §5.11.1 step 2).
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(|_| ApiError::Internal)?;
    // Slug unique across every status (§5.3): pending and active are
    // obvious; a rejected slug is reserved until 30 days after rejection,
    // a deleted one never reused.
    let slug_taken: Option<i64> = sqlx::query_scalar("SELECT id FROM actor WHERE slug = ?")
        .bind(&slug)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| ApiError::Internal)?;
    if slug_taken.is_some() {
        return Err(ApiError::validation("slug", "slug_taken"));
    }
    // §5.11.1 step 2: at most 50 verified pending clubs.
    let pending_verified = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM actor
         JOIN account ON account.actor_id = actor.id
         WHERE actor.kind = 'group' AND actor.status = 'pending'
           AND account.email_verified_at IS NOT NULL",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| ApiError::Internal)?;
    if pending_verified >= PENDING_LIMIT {
        return Err(ApiError::PendingLimitReached);
    }
    // Already registered email (§5.10.5): nothing stored, M-12 to that
    // address (§5.11.7, at most one per 24 h), the same `201`. Checked last,
    // after every other outcome is decided, so no other answer depends on it.
    let email_known: Option<i64> = sqlx::query_scalar("SELECT id FROM account WHERE email = ?")
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| ApiError::Internal)?;
    if email_known.is_some() {
        let recent = crate::mail::m12_recent(&mut *tx, &email)
            .await
            .map_err(|_| ApiError::Internal)?;
        if !recent {
            let reset_link = data.config.web_forgot_password_url();
            let p = crate::mail::MailParams {
                reset_link: &reset_link,
                ..crate::mail::params_of(&data, |_| ())
            };
            let mail =
                crate::mail::render(data.config.locale(), crate::mail::MailId::M12, &email, &p);
            queue_mail_in_tx(&data, &mut tx, &mail).await?;
        }
        tx.commit().await.map_err(|_| ApiError::Internal)?;
        return Ok((
            StatusCode::CREATED,
            Json(RegisterOutput {
                status: "pending".to_owned(),
            }),
        ));
    }
    // Club + account + verification token + M-01 in the same transaction
    // (§5.11.1 step 1, ADR 0019).
    let club = crate::db::actors::insert_club(&mut *tx, &data.config, &new_club)
        .await
        .map_err(|_| ApiError::Internal)?;
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let account = sqlx::query_scalar::<_, i64>(
        "INSERT INTO account
            (actor_id, email, pw_hash, is_admin, declaration, declaration_version, terms_version, declared_at)
         VALUES (?, ?, ?, 0, ?, ?, ?, ?) RETURNING id",
    )
    .bind(club.id)
    .bind(&email)
    .bind(&hash)
    .bind(&declaration)
    .bind(&declaration_version)
    .bind(&terms_version)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| ApiError::Internal)?;
    let (token, _) = crate::db::tokens::create_token(
        &mut *tx,
        account,
        crate::db::tokens::VERIFY_EMAIL,
        None,
        crate::db::tokens::VERIFY_VALIDITY,
    )
    .await
    .map_err(|_| ApiError::Internal)?;
    let link = data.config.web_verify_email_url(&token);
    let p = crate::mail::MailParams {
        link: &link,
        ..crate::mail::params_of(&data, |_| ())
    };
    let mail = crate::mail::render(data.config.locale(), crate::mail::MailId::M01, &email, &p);
    queue_mail_in_tx(&data, &mut tx, &mail).await?;
    tx.commit().await.map_err(|_| ApiError::Internal)?;
    Ok((
        StatusCode::CREATED,
        Json(RegisterOutput {
            status: "pending".to_owned(),
        }),
    ))
}
