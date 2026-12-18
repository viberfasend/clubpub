//! Authentication endpoints (§5.10.3): `POST /api/v1/auth/login`,
//! `POST /api/v1/auth/logout`, `GET /api/v1/auth/me`,
//! `POST /api/v1/auth/register` (§5.11.1), password reset and email
//! verification. Sessions are server-side
//! rows; the cookie `__Host-session` carries a random 256-bit value, only its
//! SHA-256 is stored (§5.11.2, ADR 0011). Failed logins are counted per
//! normalised email (SHA-256 key) in memory: the 6th failure within 15 min
//! gives `429` for 15 min, for known and unknown emails alike (uniform
//! failures, dummy hash).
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

/// Registrations allowed per IP within the window before `429`
/// (§5.11.2: 3 per IP per hour).
///
/// Spec: §5.11.2
pub const REGISTRATION_LIMIT: usize = 3;

/// Window of the registration rate limit (§5.11.2): 1 h.
///
/// Spec: §5.11.2
pub const REGISTRATION_WINDOW: Duration = Duration::from_secs(3600);

/// Sliding-window rate limit per client IP (§5.11.2): registrations – 3
/// per IP per hour. IPs are kept only in memory (§5.7.3).
///
/// Spec: §5.11.2, §5.7.3
#[derive(Default)]
pub struct IpRateLimit {
    hits: Mutex<HashMap<std::net::IpAddr, VecDeque<Instant>>>,
}

impl IpRateLimit {
    /// Records one request for `ip` and returns `Some(seconds to wait)`
    /// when the limit is reached → `429 rate_limited` with `Retry-After`
    /// (§5.10.6); the caller then does not act on the request.
    ///
    /// Spec: §5.11.2, §5.10.6
    pub fn record_and_check(
        &self,
        ip: std::net::IpAddr,
        limit: usize,
        window: Duration,
    ) -> Option<u64> {
        let now = Instant::now();
        let Ok(mut hits) = self.hits.lock() else {
            return None;
        };
        let times = hits.entry(ip).or_default();
        times.push_back(now);
        times.retain(|t| now.saturating_duration_since(*t) <= window);
        if times.len() > limit {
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
        let mut tx = data.db.begin().await.map_err(|_| ApiError::Internal)?;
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
    let mut tx = data.db.begin().await.map_err(|_| ApiError::Internal)?;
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
/// token sets `email_verified_at` (§5.11.1; the admin notification M-02
/// belongs to registration, #26); `204`.
///
/// Spec: §5.10.3, §5.10.5, §5.11.1, §5.11.7, §5.8 AC-31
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
        // §5.11.1 step 2 for registrations: sets `email_verified_at` and
        // notifies the admin (M-02) while the club is still pending
        // (domain::registration::confirm_registration, ADR 0019).
        crate::domain::registration::confirm_registration(&data, &account)
            .await
            .map_err(|err| match err {
                crate::domain::error::DomainError::NotFound => ApiError::InvalidToken,
                crate::domain::error::DomainError::Validation { field, code } => {
                    ApiError::validation(field, code)
                }
                crate::domain::error::DomainError::InvalidState => ApiError::InvalidState,
                crate::domain::error::DomainError::PendingLimitReached => {
                    ApiError::PendingLimitReached
                }
                _ => ApiError::Internal,
            })?;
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
    let mut tx = data.db.begin().await.map_err(|_| ApiError::Internal)?;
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

/// `POST /api/v1/auth/register` body (§5.10.5). Unknown fields → `400
/// unknown_field` (deny_unknown_fields + the §5.10.1 mapping).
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
    pub address: Option<RegisterAddress>,
    pub location: Option<RegisterLocation>,
    pub website: Option<String>,
    pub email: Option<String>,
    pub password: Option<String>,
    pub declaration_accepted: Option<bool>,
    pub declaration_version: Option<String>,
    pub terms_version: Option<String>,
    /// Honeypot (§5.11.1): must be empty; a filled honeypot answers `201`
    /// like a success but stores nothing and sends no mail.
    pub website_url: Option<String>,
}

/// `address` part of [`RegisterInput`] (§5.10.5): all three fields required.
///
/// Spec: §5.10.5
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegisterAddress {
    pub street: Option<String>,
    pub postal_code: Option<String>,
    pub locality: Option<String>,
}

/// `location` part of [`RegisterInput`] (§5.10.5): `lat` and `lon`, both or
/// none (§5.11.6).
///
/// Spec: §5.10.5, §5.11.6
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegisterLocation {
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

/// `POST /api/v1/auth/register` response (§5.10.5): always `201` with
/// `{status: "pending"}` – also when the email is already registered or the
/// honeypot is filled (then nothing is stored).
///
/// Spec: §5.10.5
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct RegisterResponse {
    pub status: &'static str,
}

/// Maps a registration domain error to the §5.10.6 API error.
///
/// Spec: §5.10.6
fn map_registration_error(err: crate::domain::error::DomainError) -> ApiError {
    use crate::domain::error::DomainError;
    match err {
        DomainError::Validation { field, code } => ApiError::validation(field, code),
        DomainError::InvalidState => ApiError::InvalidState,
        DomainError::NotFound => ApiError::NotFound,
        DomainError::Gone => ApiError::Gone,
        DomainError::Forbidden => ApiError::Forbidden,
        DomainError::PendingLimitReached => ApiError::PendingLimitReached,
        DomainError::Internal(_) => ApiError::Internal,
    }
}

/// `POST /api/v1/auth/register` – self-registration (§5.11.1, AC-19).
///
/// `registration_open = false` → `403 registration_closed`; 3 registrations
/// per IP per hour (§5.11.2) → `429 rate_limited`. A filled honeypot
/// (`website_url`) answers `201 {status: "pending"}` but stores nothing and
/// sends no mail. A known email answers the same `201`, stores nothing and
/// queues M-12 to that address (§5.10.5, §5.11.7). Otherwise the pending
/// club, its account, a `verify_email` token (24 h) and M-01 are created in
/// one transaction (ADR 0019); the club is invisible everywhere until
/// approved (AC-19).
///
/// Spec: §5.10.3, §5.10.5, §5.11.1, §5.11.2, §5.11.7, §5.8 AC-19
#[utoipa::path(
    post,
    path = "/api/v1/auth/register",
    request_body = RegisterInput,
    responses(
        (status = 201, body = RegisterResponse),
        (status = 403, description = "registration closed", body = serde_json::Value),
        (status = 422, description = "validation failed", body = serde_json::Value),
        (status = 429, description = "rate limit or pending limit", body = serde_json::Value)
    )
)]
pub async fn register(
    data: FedData,
    peer: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>,
    req: Request<Body>,
) -> ApiResult<Response> {
    // §5.11.1: `registration_open = false` disables register (`403`).
    if !data.config.instance.registration_open {
        return Err(ApiError::RegistrationClosed);
    }
    // §5.11.2: 3 registrations per IP per hour.
    let ip = peer
        .map(|p| p.0.ip())
        .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    if let Some(secs) =
        data.registration_limit
            .record_and_check(ip, REGISTRATION_LIMIT, REGISTRATION_WINDOW)
    {
        return Err(ApiError::RateLimited(Some(secs)));
    }

    let input: RegisterInput = crate::api::parse_json(req).await?;

    // Honeypot (§5.11.1): filled → `201` like a success, nothing stored, no
    // mail.
    if input.website_url.as_deref().is_some_and(|w| !w.is_empty()) {
        return Ok((
            StatusCode::CREATED,
            Json(RegisterResponse { status: "pending" }),
        )
            .into_response());
    }

    let required = |field: &'static str, value: Option<String>| -> ApiResult<String> {
        value
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| ApiError::validation(field, "required"))
    };
    let address = input
        .address
        .ok_or_else(|| ApiError::validation("address", "required"))?;
    let (lat, lon) = match &input.location {
        Some(loc) => (loc.lat, loc.lon),
        None => (None, None),
    };
    let registration = crate::domain::registration::RegistrationInput {
        name: required("name", input.name)?,
        slug: required("slug", input.slug)?,
        legal_form: required("legal_form", input.legal_form)?,
        register_nr: input.register_nr,
        register_court: input.register_court,
        category: required("category", input.category)?,
        street: required("address.street", address.street)?,
        postal_code: required("address.postal_code", address.postal_code)?,
        locality: required("address.locality", address.locality)?,
        lat,
        lon,
        website: input.website,
        email: required("email", input.email)?,
        password: required("password", input.password)?,
        declaration_accepted: input.declaration_accepted.unwrap_or(false),
        declaration_version: required("declaration_version", input.declaration_version)?,
        // `terms_version` is required as a field but may be empty when no
        // terms are configured (§5.13: GET /api/v1/terms answers 404 then).
        terms_version: input
            .terms_version
            .ok_or_else(|| ApiError::validation("terms_version", "required"))?,
    };

    crate::domain::registration::register(&data, &registration)
        .await
        .map_err(map_registration_error)?;

    Ok((
        StatusCode::CREATED,
        Json(RegisterResponse { status: "pending" }),
    )
        .into_response())
}
