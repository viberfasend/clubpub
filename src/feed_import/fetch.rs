//! SSRF-safe conditional feed fetcher (F-11). Network only: no feed parsing
//! and no feed table writes. Every request – including a redirect target –
//! is validated against the URL rules, the domain block list and the §5.12
//! address checks before it is sent. Feed URLs, response bodies and feed
//! text are never logged; errors carry a code only.
//!
//! Spec: §5.15.4 Polling (request headers, conditional GET, redirects,
//! retries), §5.15.7 (configuration, security), §5.12 (SSRF)

use crate::config::Config;
use crate::db::blocks::domain_blocked;
use sqlx::SqlitePool;
use std::time::Duration;
use url::Url;

/// Cap for a honoured `Retry-After` (§5.15.4: up to 24 h).
///
/// Spec: §5.15.4
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// Redirect statuses that are followed by hand (§5.15.4: at most one).
///
/// Spec: §5.15.4
const REDIRECT_STATUSES: [u16; 5] = [301, 302, 303, 307, 308];

/// The result of one conditional feed request.
///
/// Spec: §5.15.4 (conditional GET)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchOutcome {
    /// `304 Not Modified`: the stored validators are still valid.
    NotModified,
    /// `200` with the bounded body and the response's cache validators.
    Fetched {
        body: Vec<u8>,
        etag: Option<String>,
        last_modified: Option<String>,
    },
}

/// Why a feed request failed. The message never contains a URL, a response
/// body or feed text (§5.15.7: logs store `url_hash` and codes only).
///
/// Spec: §5.15.4, §5.15.6 (error codes)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchError {
    /// `invalid_feed_url`, `feed_fetch_failed`, `feed_too_large` or
    /// `feed_parse_failed` (refused media type).
    pub code: &'static str,
    /// Whether a later poll may retry (network errors, timeouts, 408, 425,
    /// 429, 5xx); everything else is permanent.
    pub retryable: bool,
    /// Honoured `Retry-After`, already capped at 24 h.
    pub retry_after: Option<Duration>,
}

impl FetchError {
    fn permanent(code: &'static str) -> Self {
        FetchError {
            code,
            retryable: false,
            retry_after: None,
        }
    }

    fn retryable(code: &'static str, retry_after: Option<Duration>) -> Self {
        FetchError {
            code,
            retryable: true,
            retry_after: retry_after.map(|d| d.min(MAX_RETRY_AFTER)),
        }
    }
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Codes only: never a URL or body (§5.15.7).
        write!(f, "{}", self.code)
    }
}

impl std::error::Error for FetchError {}

/// Validates a feed URL (§5.15.6 `FeedSourceInput`, §5.12): an absolute
/// `https` URL without userinfo, without a port other than 443, whose host
/// is a domain name – not an IP literal and not `localhost`. With
/// `debug = true` plain `http`, IP literals/`localhost` and other ports are
/// allowed, as elsewhere (§5.12); userinfo is refused in both modes.
///
/// Spec: §5.15.6, §5.15.7, §5.12
pub fn validate_feed_url(url: &str, debug: bool) -> Result<Url, FetchError> {
    let invalid = || FetchError::permanent("invalid_feed_url");
    let parsed = Url::parse(url).map_err(|_| invalid())?;
    if !matches!(parsed.scheme(), "https" | "http") || parsed.host_str().is_none() {
        return Err(invalid());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(invalid());
    }
    if debug {
        return Ok(parsed);
    }
    if parsed.scheme() != "https" {
        return Err(invalid());
    }
    if parsed.port().is_some_and(|port| port != 443) {
        return Err(invalid());
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    // `Url::domain()` is `None` for IP literals; `localhost` is refused
    // explicitly (it resolves to loopback, §5.12).
    if parsed.domain().is_none() || host == "localhost" || host.ends_with(".localhost") {
        return Err(invalid());
    }
    Ok(parsed)
}

/// Runs the §5.12 target checks before one request: the domain block list
/// (in both modes) and the delivery-target address checks (scheme, port,
/// DNS resolution against the forbidden ranges; no-op in debug mode). The
/// connection itself is pinned by the client's `SafeResolver`.
///
/// Spec: §5.12, §5.15.7
async fn check_target(pool: &SqlitePool, url: &Url, debug: bool) -> Result<(), FetchError> {
    let refused = || FetchError::permanent("feed_fetch_failed");
    let host = url.host_str().unwrap_or_default();
    match domain_blocked(pool, host).await {
        Ok(true) => return Err(refused()),
        Ok(false) => {}
        Err(_) => return Err(refused()), // fail closed, no request sent
    }
    crate::federation::verifier::check_delivery_target(url, debug)
        .await
        .map_err(|_| refused())
}

/// Sends one conditional GET with the §5.15.4 headers.
async fn send(
    client: &reqwest::Client,
    config: &Config,
    url: &Url,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> Result<reqwest::Response, FetchError> {
    let mut request = client
        .get(url.clone())
        .header(
            reqwest::header::USER_AGENT,
            format!(
                "ClubPub/{} (+{})",
                env!("CARGO_PKG_VERSION"),
                config.base_url()
            ),
        )
        .header(
            reqwest::header::ACCEPT,
            "application/rss+xml, application/atom+xml, application/xml, text/xml",
        )
        .header(reqwest::header::ACCEPT_ENCODING, "identity");
    if let Some(etag) = etag {
        request = request.header(reqwest::header::IF_NONE_MATCH, etag);
    }
    if let Some(last_modified) = last_modified {
        request = request.header(reqwest::header::IF_MODIFIED_SINCE, last_modified);
    }
    request
        .send()
        .await
        .map_err(|_| FetchError::retryable("feed_fetch_failed", None))
}

/// Whether the response's media type may carry a feed (§5.15.4): common XML
/// feed types and a missing or generic type are accepted; an explicit
/// `text/html` or any other non-XML type is refused before the body is read.
fn media_type_allowed(content_type: Option<&str>) -> bool {
    let Some(content_type) = content_type else {
        return true; // missing: the bounded body decides (§5.15.2)
    };
    let media = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if media.is_empty() {
        return true;
    }
    match media.as_str() {
        // Generic types: the bounded body decides.
        "application/octet-stream" | "binary/octet-stream" | "text/plain" => true,
        "application/xml" | "text/xml" => true,
        _ => media.ends_with("+xml"),
    }
}

/// Reads the response of one hop into the outcome or the error (§5.15.4:
/// status classification, media type, `Content-Encoding`, streamed body cap).
async fn finish(response: reqwest::Response, config: &Config) -> Result<FetchOutcome, FetchError> {
    let status = response.status().as_u16();
    if status == 304 {
        return Ok(FetchOutcome::NotModified);
    }
    if (200..300).contains(&status) {
        // A content coding other than identity is refused (§5.15.4); the
        // client asks for identity only and does not decompress.
        let encoding = response
            .headers()
            .get(reqwest::header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("identity")
            .trim()
            .to_ascii_lowercase();
        if encoding != "identity" {
            return Err(FetchError::permanent("feed_fetch_failed"));
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok());
        if !media_type_allowed(content_type) {
            return Err(FetchError::permanent("feed_parse_failed"));
        }
        let max = config.feeds.max_response_bytes as usize;
        // Content-Length only refuses early; it is never trusted (§5.15.4).
        if response
            .content_length()
            .is_some_and(|length| length > max as u64)
        {
            return Err(FetchError::permanent("feed_too_large"));
        }
        let etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let last_modified = response
            .headers()
            .get(reqwest::header::LAST_MODIFIED)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let mut body = Vec::new();
        let mut response = response;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| FetchError::retryable("feed_fetch_failed", None))?
        {
            if body.len() + chunk.len() > max {
                return Err(FetchError::permanent("feed_too_large"));
            }
            body.extend_from_slice(&chunk);
        }
        return Ok(FetchOutcome::Fetched {
            body,
            etag,
            last_modified,
        });
    }
    // Retryable: 408, 425, 429 and 5xx, honouring Retry-After up to 24 h
    // (§5.15.4). `parse_retry_after` handles both the seconds and the
    // HTTP-date form.
    if matches!(status, 408 | 425 | 429) || status >= 500 {
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(crate::delivery::worker::parse_retry_after);
        return Err(FetchError::retryable("feed_fetch_failed", retry_after));
    }
    // Other 4xx and unfollowed 3xx are permanent (§5.15.4).
    Err(FetchError::permanent("feed_fetch_failed"))
}

/// Fetches a feed with conditional headers (§5.15.4, §5.15.7). Every hop –
/// the first request and at most one hand-followed redirect – is validated
/// with [`validate_feed_url`], the domain block list and the §5.12 address
/// checks before it is sent; conditional headers go out on both hops. A
/// second redirect is a permanent error. The body is streamed and cut at
/// `[feeds] max_response_bytes`. No feed table is written here.
///
/// Spec: §5.15.4, §5.15.7, §5.12
pub async fn fetch_feed(
    client: &reqwest::Client,
    pool: &SqlitePool,
    config: &Config,
    url: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> Result<FetchOutcome, FetchError> {
    let mut current = validate_feed_url(url, config.debug)?;
    let mut followed = false;
    loop {
        check_target(pool, &current, config.debug).await?;
        let response = send(client, config, &current, etag, last_modified).await?;
        let status = response.status().as_u16();
        if REDIRECT_STATUSES.contains(&status) {
            if followed {
                // A second redirect is a permanent error (§5.15.4).
                return Err(FetchError::permanent("feed_fetch_failed"));
            }
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| FetchError::permanent("feed_fetch_failed"))?;
            // Relative `Location` values resolve against the current URL.
            let target = current
                .join(location)
                .map_err(|_| FetchError::permanent("feed_fetch_failed"))?;
            current = validate_feed_url(target.as_str(), config.debug)?;
            followed = true;
            continue;
        }
        return finish(response, config).await;
    }
}
