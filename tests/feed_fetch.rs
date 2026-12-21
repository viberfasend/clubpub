//! Tests for the SSRF-safe conditional feed fetcher (F-11, slice A):
//! a local HTTP server in debug mode for the fetch behaviour, and unit
//! tests for the non-debug URL rules.
//!
//! Spec: §5.15.4, §5.15.7, §5.12; AC-36 is enabled in slice D.

mod common;

use axum::body::Body;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use clubpub::feed_import::{fetch_feed, validate_feed_url, FetchError, FetchOutcome};
use sqlx::SqlitePool;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const RSS: &str = "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>t</title>\
     <item><guid>1</guid><title>i</title></item></channel></rss>";

/// One request the test server received.
#[derive(Debug, Clone)]
struct Recorded {
    uri: String,
    headers: HeaderMap,
}

/// The shared request log of a test server.
type Log = Arc<Mutex<Vec<Recorded>>>;

/// A test instance: database, debug config and the shared delivery client.
struct Harness {
    pool: SqlitePool,
    config: clubpub::Config,
    client: reqwest::Client,
    log: Log,
    _dir: tempfile::TempDir,
}

impl Harness {
    async fn new(max_response_bytes: u64) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let pool = clubpub::db::connect(&dir.path().join("test.sqlite"))
            .await
            .expect("connect");
        clubpub::db::migrate(&pool).await.expect("migrate");
        let mut config = common::debug_config(dir.path());
        config.feeds.enabled = true;
        config.feeds.max_response_bytes = max_response_bytes;
        Harness {
            pool,
            config,
            client: clubpub::delivery::worker::delivery_client(true),
            log: Arc::new(Mutex::new(Vec::new())),
            _dir: dir,
        }
    }

    fn requests(&self) -> Vec<Recorded> {
        self.log.lock().expect("lock").clone()
    }

    async fn fetch(
        &self,
        url: &str,
        etag: Option<&str>,
        last_modified: Option<&str>,
    ) -> Result<FetchOutcome, FetchError> {
        fetch_feed(
            &self.client,
            &self.pool,
            &self.config,
            url,
            etag,
            last_modified,
        )
        .await
    }
}

fn record(log: &Log, uri: &str, headers: &HeaderMap) {
    log.lock().expect("lock").push(Recorded {
        uri: uri.to_owned(),
        headers: headers.clone(),
    });
}

/// Binds an ephemeral port on 127.0.0.1; returns the listener and the base
/// URL the tests fetch from.
async fn bind() -> (tokio::net::TcpListener, String) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    (listener, format!("http://127.0.0.1:{port}"))
}

/// Serves a router on a bound listener.
fn serve(listener: tokio::net::TcpListener, router: Router) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        axum::serve(listener, router).await.ok();
    })
}

/// Starts a raw TCP server that answers every request with the given raw
/// HTTP response (full control over Content-Length and connection close).
async fn serve_raw(response: &'static str) -> (String, tokio::task::JoinHandle<()>) {
    let (listener, base) = bind().await;
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let _ = socket.read(&mut buf).await;
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (base, handle)
}

/// 200 with validators; the request carries the §5.15.4 headers, and a
/// repeated conditional request with the stored validators is answered 304.
#[tokio::test]
async fn fetches_200_with_validators_and_sends_conditional_headers() {
    let app = Harness::new(1024 * 1024).await;
    let log = Arc::clone(&app.log);
    let router = Router::new().route(
        "/feed",
        get(move |headers: HeaderMap| {
            let log = Arc::clone(&log);
            async move {
                record(&log, "/feed", &headers);
                if headers.get(header::IF_NONE_MATCH).is_some() {
                    return Response::builder()
                        .status(StatusCode::NOT_MODIFIED)
                        .body(Body::empty())
                        .unwrap();
                }
                Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "application/rss+xml")
                    .header(header::ETAG, "\"v1\"")
                    .header(header::LAST_MODIFIED, "Wed, 21 Dec 2026 10:00:00 GMT")
                    .body(Body::from(RSS))
                    .unwrap()
            }
        }),
    );
    let (listener, base) = bind().await;
    let _server = serve(listener, router);

    let outcome = app
        .fetch(&format!("{base}/feed"), None, None)
        .await
        .expect("fetch");
    let FetchOutcome::Fetched {
        body,
        etag,
        last_modified,
    } = outcome
    else {
        panic!("expected Fetched");
    };
    assert_eq!(body, RSS.as_bytes());
    assert_eq!(etag.as_deref(), Some("\"v1\""));
    assert_eq!(
        last_modified.as_deref(),
        Some("Wed, 21 Dec 2026 10:00:00 GMT")
    );

    let requests = app.requests();
    assert_eq!(requests.len(), 1);
    let headers = &requests[0].headers;
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        ua.starts_with("ClubPub/") && ua.contains("(+http://vereine.example)"),
        "user agent: {ua}"
    );
    assert_eq!(
        headers
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .unwrap_or(""),
        "application/rss+xml, application/atom+xml, application/xml, text/xml"
    );
    assert_eq!(
        headers
            .get(header::ACCEPT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .unwrap_or(""),
        "identity"
    );

    // Conditional repeat: the validators go out and a 304 maps to
    // NotModified.
    let outcome = app
        .fetch(
            &format!("{base}/feed"),
            Some("\"v1\""),
            Some("Wed, 21 Dec 2026 10:00:00 GMT"),
        )
        .await
        .expect("fetch");
    assert_eq!(outcome, FetchOutcome::NotModified);
    let requests = app.requests();
    assert_eq!(requests.len(), 2);
    let headers = &requests[1].headers;
    assert_eq!(
        headers
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .unwrap_or(""),
        "\"v1\""
    );
    assert_eq!(
        headers
            .get(header::IF_MODIFIED_SINCE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or(""),
        "Wed, 21 Dec 2026 10:00:00 GMT"
    );
}

/// One hand-followed redirect with a relative `Location`; the conditional
/// headers go out on both hops.
#[tokio::test]
async fn follows_one_redirect_with_relative_location() {
    let app = Harness::new(1024 * 1024).await;
    let log_old = Arc::clone(&app.log);
    let log_feed = Arc::clone(&app.log);
    let router = Router::new()
        .route(
            "/old",
            get(move |headers: HeaderMap| {
                let log = Arc::clone(&log_old);
                async move {
                    record(&log, "/old", &headers);
                    Response::builder()
                        .status(StatusCode::FOUND)
                        .header(header::LOCATION, "/feed")
                        .body(Body::empty())
                        .unwrap()
                }
            }),
        )
        .route(
            "/feed",
            get(move |headers: HeaderMap| {
                let log = Arc::clone(&log_feed);
                async move {
                    record(&log, "/feed", &headers);
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "application/rss+xml")
                        .body(Body::from(RSS))
                        .unwrap()
                }
            }),
        );
    let (listener, base) = bind().await;
    let _server = serve(listener, router);

    let outcome = app
        .fetch(&format!("{base}/old"), Some("\"v1\""), None)
        .await
        .expect("fetch");
    let FetchOutcome::Fetched { body, .. } = outcome else {
        panic!("expected Fetched");
    };
    assert_eq!(body, RSS.as_bytes());
    let requests = app.requests();
    assert_eq!(requests.len(), 2, "both hops were requested");
    assert_eq!(requests[0].uri, "/old");
    assert_eq!(requests[1].uri, "/feed");
    for request in &requests {
        assert_eq!(
            request
                .headers
                .get(header::IF_NONE_MATCH)
                .and_then(|v| v.to_str().ok())
                .unwrap_or(""),
            "\"v1\"",
            "conditional headers on both hops"
        );
    }
}

/// A second redirect is a permanent error.
#[tokio::test]
async fn second_redirect_is_a_permanent_error() {
    let app = Harness::new(1024 * 1024).await;
    let redirect = |target: &'static str| {
        get(move || async move {
            Response::builder()
                .status(StatusCode::MOVED_PERMANENTLY)
                .header(header::LOCATION, target)
                .body(Body::empty())
                .unwrap()
        })
    };
    let router = Router::new()
        .route("/r1", redirect("/r2"))
        .route("/r2", redirect("/feed"))
        .route(
            "/feed",
            get(|| async move { Response::new(Body::from(RSS)) }),
        );
    let (listener, base) = bind().await;
    let _server = serve(listener, router);

    let err = app
        .fetch(&format!("{base}/r1"), None, None)
        .await
        .expect_err("second redirect must fail");
    assert_eq!(err.code, "feed_fetch_failed");
    assert!(!err.retryable);
    assert_eq!(err.retry_after, None);
}

/// A body over the limit is refused early when `Content-Length` says so.
#[tokio::test]
async fn body_too_large_with_content_length() {
    let app = Harness::new(64).await;
    let raw = "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nContent-Length: 200000\r\nConnection: close\r\n\r\nshort";
    let (base, _server) = serve_raw(raw).await;
    let err = app
        .fetch(&format!("{base}/feed"), None, None)
        .await
        .expect_err("oversized body must fail");
    assert_eq!(err.code, "feed_too_large");
    assert!(!err.retryable);
}

/// Without `Content-Length` the streamed body is cut at the limit.
#[tokio::test]
async fn body_too_large_without_content_length() {
    let app = Harness::new(64).await;
    let raw: &'static str = Box::leak(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nConnection: close\r\n\r\n{}",
            "x".repeat(1000)
        )
        .into_boxed_str(),
    );
    let (base, _server) = serve_raw(raw).await;
    let err = app
        .fetch(&format!("{base}/feed"), None, None)
        .await
        .expect_err("oversized stream must fail");
    assert_eq!(err.code, "feed_too_large");
    assert!(!err.retryable);
}

/// 404 is permanent; 429 is retryable and honours `Retry-After` (capped at
/// 24 h); 503 is retryable without a hint.
#[tokio::test]
async fn status_classification_and_retry_after() {
    let app = Harness::new(1024 * 1024).await;
    let router = Router::new()
        .route("/missing", get(|| async move { StatusCode::NOT_FOUND }))
        .route(
            "/limited",
            get(|| async move {
                Response::builder()
                    .status(StatusCode::TOO_MANY_REQUESTS)
                    .header(header::RETRY_AFTER, "120")
                    .body(Body::empty())
                    .unwrap()
            }),
        )
        .route(
            "/limited-long",
            get(|| async move {
                Response::builder()
                    .status(StatusCode::TOO_MANY_REQUESTS)
                    .header(header::RETRY_AFTER, "90000")
                    .body(Body::empty())
                    .unwrap()
            }),
        )
        .route(
            "/broken",
            get(|| async move { StatusCode::SERVICE_UNAVAILABLE }),
        );
    let (listener, base) = bind().await;
    let _server = serve(listener, router);

    let err = app
        .fetch(&format!("{base}/missing"), None, None)
        .await
        .expect_err("404 must fail");
    assert_eq!(err.code, "feed_fetch_failed");
    assert!(!err.retryable, "404 is permanent");

    let err = app
        .fetch(&format!("{base}/limited"), None, None)
        .await
        .expect_err("429 must fail");
    assert_eq!(err.code, "feed_fetch_failed");
    assert!(err.retryable);
    assert_eq!(err.retry_after, Some(std::time::Duration::from_secs(120)));

    let err = app
        .fetch(&format!("{base}/limited-long"), None, None)
        .await
        .expect_err("429 must fail");
    assert_eq!(
        err.retry_after,
        Some(std::time::Duration::from_secs(24 * 60 * 60)),
        "Retry-After is capped at 24 h"
    );

    let err = app
        .fetch(&format!("{base}/broken"), None, None)
        .await
        .expect_err("503 must fail");
    assert!(err.retryable);
    assert_eq!(err.retry_after, None);
}

/// A blocked domain is refused before any request is sent.
#[tokio::test]
async fn blocked_domain_is_refused_without_a_request() {
    let app = Harness::new(1024 * 1024).await;
    sqlx::query("INSERT INTO domain_block (domain, reason) VALUES ('127.0.0.1', 'test')")
        .execute(&app.pool)
        .await
        .expect("block");
    let log = Arc::clone(&app.log);
    let router = Router::new().route(
        "/feed",
        get(move |headers: HeaderMap| {
            let log = Arc::clone(&log);
            async move {
                record(&log, "/feed", &headers);
                Response::new(Body::from(RSS))
            }
        }),
    );
    let (listener, base) = bind().await;
    let _server = serve(listener, router);

    let err = app
        .fetch(&format!("{base}/feed"), None, None)
        .await
        .expect_err("blocked domain must fail");
    assert_eq!(err.code, "feed_fetch_failed");
    assert!(!err.retryable);
    assert!(app.requests().is_empty(), "no request may be sent");
}

/// A redirect to a blocked target is refused before the second request.
#[tokio::test]
async fn blocked_redirect_target_is_refused() {
    let app = Harness::new(1024 * 1024).await;
    sqlx::query("INSERT INTO domain_block (domain, reason) VALUES ('localhost', 'test')")
        .execute(&app.pool)
        .await
        .expect("block");
    let (listener, base) = bind().await;
    let port = base.rsplit(':').next().expect("port").to_owned();
    let log_old = Arc::clone(&app.log);
    let log_feed = Arc::clone(&app.log);
    let router = Router::new()
        .route(
            "/old",
            get(move |headers: HeaderMap| {
                let log = Arc::clone(&log_old);
                let port = port.clone();
                async move {
                    record(&log, "/old", &headers);
                    // The redirect target uses the blocked host name.
                    Response::builder()
                        .status(StatusCode::FOUND)
                        .header(header::LOCATION, format!("http://localhost:{port}/feed"))
                        .body(Body::empty())
                        .unwrap()
                }
            }),
        )
        .route(
            "/feed",
            get(move |headers: HeaderMap| {
                let log = Arc::clone(&log_feed);
                async move {
                    record(&log, "/feed", &headers);
                    Response::new(Body::from(RSS))
                }
            }),
        );
    let _server = serve(listener, router);

    let err = app
        .fetch(&format!("{base}/old"), None, None)
        .await
        .expect_err("blocked redirect target must fail");
    assert_eq!(err.code, "feed_fetch_failed");
    assert!(!err.retryable);
    let requests = app.requests();
    assert_eq!(requests.len(), 1, "only the first hop was requested");
    assert_eq!(requests[0].uri, "/old");
}

/// An explicit `text/html` media type and a `Content-Encoding` other than
/// identity are refused; a generic type is accepted and the body decides.
#[tokio::test]
async fn html_and_content_encoding_are_refused() {
    let app = Harness::new(1024 * 1024).await;
    let router = Router::new()
        .route(
            "/html",
            get(|| async move {
                Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                    .body(Body::from("<html></html>"))
                    .unwrap()
            }),
        )
        .route(
            "/gzip",
            get(|| async move {
                Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "application/rss+xml")
                    .header(header::CONTENT_ENCODING, "gzip")
                    .body(Body::from(RSS))
                    .unwrap()
            }),
        )
        .route(
            "/generic",
            get(|| async move {
                Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "application/octet-stream")
                    .body(Body::from(RSS))
                    .unwrap()
            }),
        );
    let (listener, base) = bind().await;
    let _server = serve(listener, router);

    let err = app
        .fetch(&format!("{base}/html"), None, None)
        .await
        .expect_err("text/html must be refused");
    assert_eq!(err.code, "feed_parse_failed");
    assert!(!err.retryable);

    let err = app
        .fetch(&format!("{base}/gzip"), None, None)
        .await
        .expect_err("content-encoding must be refused");
    assert_eq!(err.code, "feed_fetch_failed");
    assert!(!err.retryable);

    // A generic type is accepted; the bounded body decides (§5.15.2).
    let outcome = app
        .fetch(&format!("{base}/generic"), None, None)
        .await
        .expect("generic type is accepted");
    assert!(matches!(outcome, FetchOutcome::Fetched { .. }));
}

/// Non-debug URL rules (§5.15.6, §5.12): absolute https, no userinfo, no
/// port other than 443, a domain name as host.
#[test]
fn non_debug_url_rules() {
    for url in [
        "http://example.org/feed",
        "https://user@example.org/feed",
        "https://user:pass@example.org/feed",
        "https://example.org:8443/feed",
        "https://127.0.0.1/feed",
        "https://[::1]/feed",
        "https://localhost/feed",
        "https://sub.localhost/feed",
        "ftp://example.org/feed",
        "/relative/feed",
        "not a url",
    ] {
        let err = validate_feed_url(url, false).expect_err(url);
        assert_eq!(err.code, "invalid_feed_url", "{url}");
        assert!(!err.retryable, "{url}");
    }
    for url in [
        "https://example.org/feed",
        "https://example.org:443/feed",
        "https://sub.example.org/feed?x=1",
    ] {
        validate_feed_url(url, false).unwrap_or_else(|err| panic!("{url}: {err}"));
    }
}

/// Debug mode allows plain http, localhost/IP literals and other ports (as
/// elsewhere, §5.12); userinfo stays refused in both modes.
#[test]
fn debug_url_rules() {
    for url in [
        "http://127.0.0.1:8080/feed",
        "http://localhost:3000/feed",
        "http://[::1]:9000/feed",
        "https://example.org:8443/feed",
    ] {
        validate_feed_url(url, true).unwrap_or_else(|err| panic!("{url}: {err}"));
    }
    for url in [
        "http://user:pass@127.0.0.1:8080/feed",
        "ftp://127.0.0.1/feed",
        "/relative",
    ] {
        let err = validate_feed_url(url, true).expect_err(url);
        assert_eq!(err.code, "invalid_feed_url", "{url}");
    }
}
