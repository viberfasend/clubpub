//! Router tests: health endpoint, WebFinger errors, headless-backend paths,
//! object and feed routes.

mod common;

use axum::http::StatusCode;

/// Spec: §5.2 `GET /healthz`
#[tokio::test]
async fn healthz_returns_ok() {
    let app = common::app().await;
    let response = app.get("/healthz").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(common::body_string(response).await, "ok");
}

/// Spec: §5.12 – every backend response carries `X-Content-Type-Options:
/// nosniff` and `Referrer-Policy: no-referrer` (also on error responses).
#[tokio::test]
async fn all_responses_carry_security_headers() {
    use axum::http::header;
    let app = common::app().await;
    for uri in [
        "/healthz",                                                    // 200
        "/.well-known/webfinger?resource=acct:nobody@vereine.example", // 404
        "/v/doesnotexist",                                             // 404
    ] {
        let response = app.get(uri).await;
        assert_eq!(
            response
                .headers()
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .unwrap(),
            "nosniff",
            "{uri}"
        );
        assert_eq!(
            response.headers().get(header::REFERRER_POLICY).unwrap(),
            "no-referrer",
            "{uri}"
        );
    }
}

/// Spec: §5.2 WebFinger [Conv] – missing parameter (RFC 7033 §4.2)
#[tokio::test]
async fn webfinger_without_resource_returns_400() {
    let app = common::app().await;
    let response = app.get("/.well-known/webfinger").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

/// Spec: §5.2 WebFinger [Conv] – not an `acct:` URI
#[tokio::test]
async fn webfinger_with_invalid_resource_returns_400() {
    let app = common::app().await;
    let response = app
        .get("/.well-known/webfinger?resource=https://vereine.example/v/x")
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

/// Spec: §5.2 WebFinger [Conv] – foreign domain
#[tokio::test]
async fn webfinger_for_foreign_domain_returns_404() {
    let app = common::app().await;
    let response = app
        .get("/.well-known/webfinger?resource=acct:tv-musterdorf@other.example")
        .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

/// Spec: §5.2 WebFinger [Conv] – unknown club
#[tokio::test]
async fn webfinger_for_unknown_club_returns_404() {
    let app = common::app().await;
    let response = app
        .get("/.well-known/webfinger?resource=acct:doesnotexist@vereine.example")
        .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

/// ADR 0009, §2.2 – the backend is headless and serves no HTML, static files
/// or tile file; those paths belong to the web UI deployment and answer 404
/// here.
#[tokio::test]
async fn html_and_static_paths_return_404() {
    let app = common::app().await;
    for uri in ["/", "/static/css/style.css", "/tiles/saarland.pmtiles"] {
        let response = app.get(uri).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
    }
}

/// Object, outbox and feed routes of an active club (§5.2 status table, §5.9).
/// Non-active clubs are covered in `tests/federation.rs`.
#[tokio::test]
async fn object_and_feed_routes_answer_per_status_table() {
    let app = common::app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;

    // Unknown uuid → 404; the outbox of the active club → 200.
    let response = app.get("/e/00000000-0000-0000-0000-000000000000").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = app.get("/n/00000000-0000-0000-0000-000000000000").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = app.get("/v/tv-musterdorf/outbox").await;
    assert_eq!(response.status(), StatusCode::OK);
    for uri in [
        "/map.geojson",
        "/events.ics",
        "/v/tv-musterdorf.ics",
        "/events.rss",
        "/v/tv-musterdorf.rss",
    ] {
        let response = app.get(uri).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
    }
}
