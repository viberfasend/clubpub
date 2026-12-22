//! Router: all backend endpoints from spec §5.2 (headless, ADR 0009: no HTML
//! routes; every other path on the domain belongs to the web UI, §5.7.4).
//!
//! Spec: §5.2 URL scheme

use crate::error::Result;
use crate::federation::{self, FedData};
use crate::state::AppState;
use activitypub_federation::config::{FederationConfig, FederationMiddleware};
use axum::http::header;
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::TraceLayer;

/// Builds the router with all routes from spec §5.2.
///
/// Spec: §5.2 URL scheme
pub fn router(federation: FederationConfig<AppState>) -> Router {
    Router::new()
        // Operations
        .route("/healthz", get(healthz))
        // [Conv] discovery
        .route(
            "/.well-known/webfinger",
            get(federation::webfinger::webfinger),
        )
        .route(
            "/.well-known/nodeinfo",
            get(federation::nodeinfo::well_known),
        )
        .route("/nodeinfo/2.1", get(federation::nodeinfo::nodeinfo))
        // [Spec] actors, inbox, outbox, collections
        .route("/v/{slug}", get(federation::actors::club))
        .route("/v/{slug}/inbox", post(federation::inbox::actor_inbox))
        .route("/v/{slug}/outbox", get(federation::outbox::outbox))
        .route("/v/{slug}/followers", get(federation::outbox::followers))
        .route("/v/{slug}/following", get(federation::outbox::following))
        .route("/inbox", post(federation::inbox::shared_inbox))
        // [Conv] relay for Mobilizon
        .route("/relay", get(federation::actors::relay))
        .route("/relay/inbox", post(federation::inbox::relay_inbox))
        .route("/relay/outbox", get(federation::relay::relay_outbox))
        .route("/relay/followers", get(federation::relay::relay_followers))
        .route(
            "/relay/announces/{uuid}",
            get(federation::relay::relay_announce),
        )
        // Objects
        .route("/e/{uuid}", get(federation::objects::event))
        .route("/n/{uuid}", get(federation::objects::note))
        // Feeds and map
        .route("/events.ics", get(feeds_ical))
        .route("/events.rss", get(feeds_rss))
        .route("/map.geojson", get(crate::feeds::geojson::map_geojson))
        // JSON API (ADR 0009, ADR 0015): /api/v1 with its own OpenAPI doc
        // and the 64 KiB body limit (§5.12).
        .merge(crate::api::api_router())
        .layer(FederationMiddleware::new(federation))
        .layer(TraceLayer::new_for_http())
        // §5.12: security headers on every backend response. Added last, so
        // the layer is outermost and also covers error responses.
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            axum::http::HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            axum::http::HeaderValue::from_static("no-referrer"),
        ))
}

/// `GET /healthz` – `200 ok` if the database responds.
///
/// Spec: §5.2 URL scheme (`/healthz`)
pub async fn healthz(data: FedData) -> Result<&'static str> {
    crate::db::ping(&data.db).await?;
    Ok("ok")
}

/// `GET /events.ics` – global iCal feed (RFC 5545).
///
/// Spec: §5.2 URL scheme, §5.9.4, §4 F-05 (AC-08)
pub async fn feeds_ical(
    headers: axum::http::HeaderMap,
    uri: axum::http::Uri,
    data: FedData,
) -> Result<Response> {
    crate::feeds::ical::events_ical(headers, uri, &data).await
}

/// `GET /events.rss` – global RSS feed.
///
/// Spec: §5.2 URL scheme, §5.9.5, §4 F-05
pub async fn feeds_rss(
    headers: axum::http::HeaderMap,
    uri: axum::http::Uri,
    data: FedData,
) -> Result<Response> {
    crate::feeds::rss::events_rss(headers, uri, &data).await
}

/// `GET /v/{slug}.ics` – iCal feed of a club (RFC 5545).
/// Called from [`federation::actors::club`].
///
/// Spec: §5.2 URL scheme, §4 F-05 (AC-08)
pub async fn club_ical(
    slug: &str,
    headers: axum::http::HeaderMap,
    uri: axum::http::Uri,
    data: &FedData,
) -> Result<Response> {
    crate::feeds::ical::club_ical(slug, headers, uri, data).await
}

/// `GET /v/{slug}.rss` – RSS feed of a club.
/// Called from [`federation::actors::club`].
///
/// Spec: §5.2 URL scheme, §4 F-05
pub async fn club_rss(
    slug: &str,
    headers: axum::http::HeaderMap,
    uri: axum::http::Uri,
    data: &FedData,
) -> Result<Response> {
    crate::feeds::rss::club_rss(slug, headers, uri, data).await
}
