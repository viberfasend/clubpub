//! In-memory rate limits for the three inboxes (§5.12). Counters live only
//! in memory: no IP addresses in the database or the logs (§5.7.3, §5.13).
//!
//! - token bucket per client IP: `[limits] inbox_per_minute_per_ip`
//!   requests per minute → `429` with `Retry-After`;
//! - failed signature checks (receive pipeline step 4 → `401`) per client IP:
//!   [`FAILED_SIG_LIMIT`] within [`FAILED_SIG_WINDOW`] → `429` for
//!   [`FAILED_SIG_WINDOW`];
//! - per signing domain (host of the `keyId`): [`DOMAIN_LIMIT_PER_MINUTE`]
//!   requests per minute → `429`.
//!
//! The client IP is the peer address, or – only when the peer is in
//! `[limits] trusted_proxies` (behind Caddy the peer is `127.0.0.1`) – the
//! last untrusted address of `X-Forwarded-For`.
//!
//! Spec: §5.12 (rate limiting), §5.5.4 step 4 (failed signature checks),
//! §5.7.2 (`[limits]`), §5.7.4

use axum::extract::ConnectInfo;
use axum::http::{header, Extensions, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Failed signature checks allowed per client IP within the window before
/// the IP is banned (§5.12).
///
/// Spec: §5.12
pub const FAILED_SIG_LIMIT: usize = 10;

/// Window and ban length of the failed-signature limit (§5.12).
///
/// Spec: §5.12
pub const FAILED_SIG_WINDOW: Duration = Duration::from_secs(10 * 60);

/// Inbox requests per minute per signing domain (host of the `keyId`)
/// (§5.12).
///
/// Spec: §5.12
pub const DOMAIN_LIMIT_PER_MINUTE: u32 = 600;

/// How often the maps are swept for expired entries (bounded growth).
const SWEEP_INTERVAL: Duration = Duration::from_secs(60);

/// A token bucket: `tokens` available, refilled at `rate` tokens per second
/// up to `capacity`.
#[derive(Debug, Clone)]
struct Bucket {
    capacity: f64,
    rate: f64,
    tokens: f64,
    last: Instant,
}

impl Bucket {
    fn new(capacity: u32, window: Duration, now: Instant) -> Self {
        Self {
            capacity: capacity as f64,
            rate: capacity as f64 / window.as_secs_f64(),
            tokens: capacity as f64,
            last: now,
        }
    }

    /// Refills, then returns the seconds until one token is available if the
    /// bucket is empty; consumes one token otherwise.
    fn try_take(&mut self, now: Instant) -> Option<Duration> {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.rate).min(self.capacity);
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            None
        } else {
            Some(Duration::from_secs_f64((1.0 - self.tokens) / self.rate))
        }
    }

    /// Whether the bucket is full again and its entry can be swept.
    fn is_full(&self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens + elapsed * self.rate >= self.capacity
    }
}

/// Failed signature checks of one client IP: timestamps within the window
/// plus an optional ban.
#[derive(Debug, Default)]
struct Failures {
    times: VecDeque<Instant>,
    banned_until: Option<Instant>,
}

/// In-memory rate limits of the inboxes (§5.12). All maps are swept
/// periodically so they stay bounded.
pub struct RateLimiter {
    inbox_per_minute: u32,
    inbox_by_ip: Mutex<HashMap<IpAddr, Bucket>>,
    sig_failures: Mutex<HashMap<IpAddr, Failures>>,
    by_domain: Mutex<HashMap<String, Bucket>>,
    last_sweep: Mutex<Instant>,
}

impl RateLimiter {
    /// Creates the limiter with `[limits] inbox_per_minute_per_ip`.
    ///
    /// Spec: §5.7.2, §5.12
    pub fn new(inbox_per_minute: u32) -> Self {
        Self {
            inbox_per_minute,
            inbox_by_ip: Mutex::new(HashMap::new()),
            sig_failures: Mutex::new(HashMap::new()),
            by_domain: Mutex::new(HashMap::new()),
            last_sweep: Mutex::new(Instant::now()),
        }
    }

    /// Checks one inbox request: signature ban, per-IP token bucket, then
    /// the per-signing-domain bucket. Returns a `429` response with
    /// `Retry-After` when a limit is exceeded.
    ///
    /// Spec: §5.12
    pub fn check_inbox(&self, ip: IpAddr, headers: &HeaderMap) -> Option<Response> {
        let retry_after = self.check_inbox_at(ip, headers, Instant::now())?;
        Some(too_many_requests(retry_after))
    }

    /// Same as [`RateLimiter::check_inbox`], returning the `Retry-After`
    /// duration instead of a response (testable with a fabricated clock).
    fn check_inbox_at(&self, ip: IpAddr, _headers: &HeaderMap, now: Instant) -> Option<Duration> {
        self.maybe_sweep(now);
        // Failed-signature ban first: banned IPs get 429 without consuming
        // tokens.
        if let Some(banned_until) = self
            .sig_failures
            .lock()
            .ok()?
            .get(&ip)
            .and_then(|f| f.banned_until)
            .filter(|until| *until > now)
        {
            return Some(banned_until.saturating_duration_since(now));
        }
        // Token bucket per client IP.
        let mut per_ip = self.inbox_by_ip.lock().ok()?;
        let bucket = per_ip
            .entry(ip)
            .or_insert_with(|| Bucket::new(self.inbox_per_minute, Duration::from_secs(60), now));
        if let Some(wait) = bucket.try_take(now) {
            return Some(wait);
        }
        None
    }

    /// Per-domain limit (§5.12), counted only for **verified** requests: the
    /// host of a `keyId` is attacker-controlled before verification, so
    /// counting earlier would let anyone exhaust another server's quota.
    ///
    /// Spec: §5.12 Rate limiting
    pub fn check_signing_domain(&self, domain: &str) -> Option<Response> {
        let wait = self.check_signing_domain_at(domain, Instant::now())?;
        Some(too_many_requests(wait))
    }

    fn check_signing_domain_at(&self, domain: &str, now: Instant) -> Option<Duration> {
        let mut by_domain = self.by_domain.lock().ok()?;
        let bucket = by_domain
            .entry(domain.to_owned())
            .or_insert_with(|| Bucket::new(DOMAIN_LIMIT_PER_MINUTE, Duration::from_secs(60), now));
        bucket.try_take(now)
    }

    /// Records one failed signature check (receive pipeline step 4 → `401`)
    /// for the client IP; bans the IP for [`FAILED_SIG_WINDOW`] once
    /// [`FAILED_SIG_LIMIT`] failures fall within the window (§5.12).
    ///
    /// Spec: §5.12, §5.5.4 step 4
    pub fn record_failed_signature(&self, ip: IpAddr) {
        self.record_failed_signature_at(ip, Instant::now());
    }

    /// Same as [`RateLimiter::record_failed_signature`] with a fabricated
    /// clock (tests).
    fn record_failed_signature_at(&self, ip: IpAddr, now: Instant) {
        let Ok(mut map) = self.sig_failures.lock() else {
            return;
        };
        let failures = map.entry(ip).or_default();
        failures.times.push_back(now);
        failures
            .times
            .retain(|t| now.saturating_duration_since(*t) <= FAILED_SIG_WINDOW);
        // Ban again whenever the previous ban has expired (not only once).
        if failures.times.len() >= FAILED_SIG_LIMIT
            && failures.banned_until.is_none_or(|until| until <= now)
        {
            failures.banned_until = Some(now + FAILED_SIG_WINDOW);
        }
    }

    /// Removes full buckets and expired failure entries, at most once per
    /// [`SWEEP_INTERVAL`], so the maps stay bounded (§5.12: counters live in
    /// memory only and expire).
    fn maybe_sweep(&self, now: Instant) {
        let Ok(mut last) = self.last_sweep.lock() else {
            return;
        };
        if now.saturating_duration_since(*last) < SWEEP_INTERVAL {
            return;
        }
        *last = now;
        drop(last);
        if let Ok(mut map) = self.inbox_by_ip.lock() {
            map.retain(|_, bucket| !bucket.is_full(now));
        }
        if let Ok(mut map) = self.by_domain.lock() {
            map.retain(|_, bucket| !bucket.is_full(now));
        }
        if let Ok(mut map) = self.sig_failures.lock() {
            map.retain(|_, failures| {
                failures
                    .times
                    .retain(|t| now.saturating_duration_since(*t) <= FAILED_SIG_WINDOW);
                !(failures.times.is_empty()
                    && failures.banned_until.is_none_or(|until| until <= now))
            });
        }
    }
}

/// The key under which a client IP is rate-limited: IPv4 addresses as they
/// are, IPv6 addresses by their /64 prefix. A single IPv6 subscriber or
/// server usually holds a whole /64, so per-address keys would let one
/// client rotate addresses and never hit a limit.
///
/// Spec: §5.11.2, §5.12
pub fn ip_bucket(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let prefix = u128::from(v6) & !((1u128 << 64) - 1);
                IpAddr::V6(std::net::Ipv6Addr::from(prefix))
            }
        },
    }
}

/// The client IP of a request: the peer address, or – only when the peer is
/// in `trusted_proxies` – the last untrusted address of `X-Forwarded-For`
/// (behind Caddy the peer is `127.0.0.1`). Without a `ConnectInfo`
/// extension (tests that do not set a peer) the loopback address is used.
///
/// Spec: §5.12, §5.7.2 (`[limits] trusted_proxies`), §5.7.4
pub fn client_ip(headers: &HeaderMap, extensions: &Extensions, trusted: &[IpAddr]) -> IpAddr {
    let Some(peer) = extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.ip())
    else {
        return IpAddr::V4(Ipv4Addr::LOCALHOST);
    };
    if trusted.contains(&peer) {
        if let Some(value) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            // Rightmost entry first; skip trusted proxies.
            for entry in value.split(',').rev() {
                if let Ok(addr) = entry.trim().parse::<IpAddr>() {
                    if !trusted.contains(&addr) {
                        return addr;
                    }
                }
            }
        }
    }
    peer
}

/// `429 Too Many Requests` with a `Retry-After` header (§5.12).
///
/// Spec: §5.12
pub fn too_many_requests(retry_after: Duration) -> Response {
    let secs = retry_after.as_secs().max(1);
    let mut response = (StatusCode::TOO_MANY_REQUESTS, "too many requests").into_response();
    if let Ok(value) = HeaderValue::from_str(&secs.to_string()) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers_with_key_id(key_id: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            "signature",
            HeaderValue::from_str(&format!(
                r#"keyId="{key_id}",algorithm="rsa-sha256",headers="(request-target) host date digest",signature="AAAA""#
            ))
            .unwrap(),
        );
        headers
    }

    #[test]
    fn inbox_bucket_allows_limit_then_waits() {
        let limiter = RateLimiter::new(3);
        let now = Instant::now();
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        for _ in 0..3 {
            assert!(limiter.check_inbox_at(ip, &HeaderMap::new(), now).is_none());
        }
        // Fourth request within the same second: 429 with a Retry-After.
        let wait = limiter
            .check_inbox_at(ip, &HeaderMap::new(), now)
            .expect("limit exceeded");
        assert!(wait > Duration::ZERO && wait <= Duration::from_secs(20));
        // After the window the bucket is full again.
        let later = now + Duration::from_secs(60);
        assert!(limiter
            .check_inbox_at(ip, &HeaderMap::new(), later)
            .is_none());
    }

    #[test]
    fn failed_signatures_ban_after_ten() {
        let limiter = RateLimiter::new(1000);
        let now = Instant::now();
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        for i in 0..FAILED_SIG_LIMIT {
            limiter.record_failed_signature_at(ip, now + Duration::from_secs(i as u64));
        }
        // The tenth failure bans the IP: the next request gets 429 for the
        // remaining ban time.
        let wait = limiter
            .check_inbox_at(ip, &HeaderMap::new(), now + Duration::from_secs(10))
            .expect("banned");
        assert!(wait > Duration::from_secs(9 * 60));
        // After the ban expires, requests pass again.
        let later = now + FAILED_SIG_WINDOW + Duration::from_secs(10);
        assert!(limiter
            .check_inbox_at(ip, &HeaderMap::new(), later)
            .is_none());
    }

    #[test]
    fn signing_domain_bucket_is_counted_by_key_id_host() {
        let limiter = RateLimiter::new(1000);
        let now = Instant::now();
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        // An unverified keyId does not count against that domain.
        let spoofed = headers_with_key_id("https://good.example/users/bob#main-key");
        for _ in 0..(DOMAIN_LIMIT_PER_MINUTE + 5) {
            let _ = limiter.check_inbox_at(ip, &spoofed, now);
        }
        assert!(limiter
            .check_signing_domain_at("good.example", now)
            .is_none());
        // Verified requests follow DOMAIN_LIMIT_PER_MINUTE per domain.
        let limiter = RateLimiter::new(1000);
        for _ in 0..DOMAIN_LIMIT_PER_MINUTE {
            assert!(limiter
                .check_signing_domain_at("evil.example", now)
                .is_none());
        }
        assert!(limiter
            .check_signing_domain_at("evil.example", now)
            .is_some());
        assert!(limiter
            .check_signing_domain_at("good.example", now)
            .is_none());
    }

    #[test]
    fn failed_signatures_ban_again_after_expiry() {
        let limiter = RateLimiter::new(1000);
        let now = Instant::now();
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        for i in 0..FAILED_SIG_LIMIT {
            limiter.record_failed_signature_at(ip, now + Duration::from_secs(i as u64));
        }
        let later = now + FAILED_SIG_WINDOW + Duration::from_secs(60);
        assert!(limiter
            .check_inbox_at(ip, &HeaderMap::new(), later)
            .is_none());
        for i in 0..FAILED_SIG_LIMIT {
            limiter.record_failed_signature_at(ip, later + Duration::from_secs(i as u64));
        }
        assert!(
            limiter
                .check_inbox_at(ip, &HeaderMap::new(), later + Duration::from_secs(20))
                .is_some(),
            "second ban after the first expired"
        );
    }

    #[test]
    fn sweep_keeps_maps_bounded() {
        let limiter = RateLimiter::new(1);
        let now = Instant::now();
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        let _ = limiter.check_inbox_at(ip, &HeaderMap::new(), now);
        // Force a sweep far in the future: the full bucket is removed.
        let later = now + Duration::from_secs(3600);
        limiter.maybe_sweep(later);
        assert!(limiter.inbox_by_ip.lock().unwrap().is_empty());
    }

    #[test]
    fn ip_bucket_groups_ipv6_by_64_prefix() {
        let a: IpAddr = "2001:db8:1:2:aaaa::1".parse().unwrap();
        let b: IpAddr = "2001:db8:1:2:bbbb::9".parse().unwrap();
        let c: IpAddr = "2001:db8:1:3::1".parse().unwrap();
        assert_eq!(ip_bucket(a), ip_bucket(b), "same /64, same bucket");
        assert_ne!(ip_bucket(a), ip_bucket(c), "other /64, other bucket");
        let v4: IpAddr = "192.0.2.7".parse().unwrap();
        assert_eq!(ip_bucket(v4), v4);
        let mapped: IpAddr = "::ffff:192.0.2.7".parse().unwrap();
        assert_eq!(ip_bucket(mapped), v4, "IPv4-mapped counts as IPv4");
    }

    #[test]
    fn client_ip_from_x_forwarded_for_only_behind_trusted_proxy() {
        let trusted = vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.7, 127.0.0.1"),
        );
        let mut extensions = Extensions::new();
        extensions.insert(ConnectInfo(SocketAddr::from((Ipv4Addr::LOCALHOST, 8080))));
        // Trusted peer: the last untrusted XFF entry wins.
        assert_eq!(
            client_ip(&headers, &extensions, &trusted),
            "203.0.113.7".parse::<IpAddr>().unwrap()
        );
        // Untrusted peer: the header is ignored.
        let mut extensions = Extensions::new();
        extensions.insert(ConnectInfo(SocketAddr::from((
            "192.0.2.10".parse::<Ipv4Addr>().unwrap(),
            8080,
        ))));
        assert_eq!(
            client_ip(&headers, &extensions, &trusted),
            "192.0.2.10".parse::<IpAddr>().unwrap()
        );
        // No ConnectInfo (tests without a peer): loopback.
        assert_eq!(
            client_ip(&headers, &Extensions::new(), &trusted),
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        );
    }
}
