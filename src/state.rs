//! Shared application state, available in every handler via
//! `activitypub_federation::config::Data`.

use crate::config::Config;
use sqlx::SqlitePool;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;

/// Default poll interval of the background workers: 5 s.
///
/// Spec: §5.5.4 step 8 (inbound worker polls every 5 s), §5.6 (delivery)
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(5);

/// Application state (cheap to clone).
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: SqlitePool,
    /// Poll interval of the inbound worker in milliseconds (default 5000).
    /// Shared via `Arc`, so tests can lower it on their copy of the state
    /// and the spawned workers see the change – not part of the user config.
    ///
    /// Spec: §5.5.4 step 8
    pub inbox_poll_ms: Arc<AtomicU64>,
    /// Poll interval of the delivery worker in milliseconds (default 5000).
    ///
    /// Spec: §5.6 Delivery
    pub delivery_poll_ms: Arc<AtomicU64>,
    /// Poll interval of the mail worker in milliseconds (default 5000).
    ///
    /// Spec: §5.11.7 Mails
    pub mail_poll_ms: Arc<AtomicU64>,
    /// Poll interval of the feed worker in milliseconds (default 5000);
    /// tests lower it on their copy of the state (§5.15.4).
    ///
    /// Spec: §5.15.4
    pub feed_poll_ms: Arc<AtomicU64>,
    /// Coalescing delay for `Update{Event}` in seconds (default 60,
    /// §5.11.3 `federate_after = now + 60 s`). Shared via `Arc`, so tests can
    /// lower it – not part of the user config.
    ///
    /// Spec: §5.11.3
    pub federation_coalesce_secs: Arc<AtomicU64>,
    /// HTTP client for deliveries (§5.6): connect 5 s, total 10 s, no
    /// redirects, DNS pinned to SSRF-checked addresses (§5.12). One per
    /// application, so its connection pool lives in the runtime that serves
    /// the application (not a process-wide static).
    pub delivery_client: reqwest::Client,
    /// In-memory rate limits of the inboxes (§5.12); no IPs in the
    /// database or logs (§5.7.3, §5.13).
    pub rate_limiter: Arc<crate::ratelimit::RateLimiter>,
    /// In-memory failed-login lockout per normalised email (SHA-256 key) and
    /// per IP (§5.11.2); no addresses in the database or logs (§5.7.3).
    pub login_lockout: Arc<crate::api::auth::LoginLockout>,
    /// Mail transport (§5.11.7, ADR 0019): `Some` when `[smtp]` is
    /// configured, set at startup (`mail::init_transport`); tests inject a
    /// recording implementation. Shared via `Arc<RwLock<…>>`, so a test can
    /// set it on its copy of the state after the app was built.
    pub mail_transport: Arc<std::sync::RwLock<Option<Arc<dyn crate::mail::MailTransport>>>>,
    /// In-memory rate limit of password reset requests: 3 per address per
    /// hour (§5.11.2), keyed by SHA-256 of the lowercased address (no
    /// addresses in memory keys beyond the hash, §5.7.3).
    pub reset_requests: Arc<crate::api::auth::AddressRateLimit>,
    /// In-memory rate limit of registrations: 3 per IP per hour (§5.11.2),
    /// keyed by the client IP (in memory only, §5.7.3).
    pub registration_attempts: Arc<crate::api::auth::AddressRateLimit>,
    /// Last data-export time per account (in memory; `GET /me/export` at
    /// most once per hour, §5.10.3/§5.13.2).
    pub export_times: Arc<std::sync::Mutex<std::collections::HashMap<i64, std::time::Instant>>>,
    /// Last feed preview time per source id (in memory; at most one preview
    /// per source every 10 s, §5.15.6).
    pub feed_preview_times:
        Arc<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>>,
    /// Last manual poll time per source id (in memory; at most one manual
    /// poll per source per minute, §5.15.6).
    pub feed_manual_poll_times:
        Arc<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>>,
}

impl AppState {
    pub fn new(config: Config, db: SqlitePool) -> Self {
        let default_ms = DEFAULT_POLL_INTERVAL.as_millis() as u64;
        // §5.12: the delivery client pins DNS to SSRF-checked addresses
        // unless `debug` is set.
        let delivery_client = crate::delivery::worker::delivery_client(config.debug);
        let inbox_per_minute = config.limits.inbox_per_minute_per_ip;
        Self {
            config: Arc::new(config),
            db,
            inbox_poll_ms: Arc::new(AtomicU64::new(default_ms)),
            delivery_poll_ms: Arc::new(AtomicU64::new(default_ms)),
            mail_poll_ms: Arc::new(AtomicU64::new(default_ms)),
            feed_poll_ms: Arc::new(AtomicU64::new(default_ms)),
            federation_coalesce_secs: Arc::new(AtomicU64::new(
                crate::domain::events::FEDERATE_AFTER_SECS,
            )),
            delivery_client,
            rate_limiter: Arc::new(crate::ratelimit::RateLimiter::new(inbox_per_minute)),
            login_lockout: Arc::new(crate::api::auth::LoginLockout::new()),
            mail_transport: Arc::new(std::sync::RwLock::new(None)),
            reset_requests: Arc::new(crate::api::auth::AddressRateLimit::default()),
            registration_attempts: Arc::new(crate::api::auth::AddressRateLimit::default()),
            export_times: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            feed_preview_times: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            feed_manual_poll_times: Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
        }
    }
}
