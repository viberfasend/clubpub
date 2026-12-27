//! JSON API under `/api/v1` (ADR 0009, ADR 0015): the contract between the
//! headless backend and any web UI.
//!
//! - OpenAPI 3.1 document generated from the handlers with `utoipa` 5 +
//!   `utoipa-axum` 0.1, served at `GET /api/v1/openapi.json` (AC-17). The
//!   router and the document are built from the same `routes!` registry, so
//!   they cannot drift.
//! - Errors are JSON `{"error", "message", "fields"}` with exactly the codes
//!   of §5.10.6.
//! - Request bodies max 64 KiB (§5.12); unknown body fields → `400
//!   unknown_field` (§5.10.1); lists use `page`/`per_page` (default 20, max
//!   100) → `{"items", "page", "per_page", "total"}`.
//!
//! Spec: §5.10.1, §5.10.6, §5.12, ADR 0015

pub mod admin;
pub mod auth;
pub mod feeds;
pub mod legal;
pub mod me;
pub mod public;

use axum::body::Body;
use axum::extract::DefaultBodyLimit;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json, Router};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Arc;
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::federation::FedData;

/// Maximum API request body: 64 KiB (§5.12; the reverse proxy caps all
/// bodies at 1 MB).
///
/// Spec: §5.12
pub const MAX_API_BODY: usize = 64 * 1024;

/// Base of the OpenAPI document: info and schemas. The paths are added only by
/// `utoipa_axum::routes!` in [`api_registry`]; do not list them here.
///
/// Spec: §5.10.1, ADR 0015
#[derive(OpenApi)]
#[openapi(
    info(title = "ClubPub", version = env!("CARGO_PKG_VERSION"), description = "ActivityPub platform for clubs (spec §5.10)"),
    components(schemas(public::InstancePublic, public::FeedsPublic, legal::LegalPublic, public::CategoryPublic, public::ClubPublic, public::EventPublic, public::NotePublic, public::ClubRef, public::Address, public::Location, public::EventLocation, me::ClubOwn, me::EventOwn, me::NoteOwn, me::NoteInput, me::InboxItemJson, me::InboxAuthor, me::InReplyTo, me::InboxItemPatch, me::PasswordChange, me::EmailChange, auth::Me, auth::MeClub, auth::LoginInput, auth::PasswordForgotInput, auth::PasswordResetInput, auth::VerifyEmailInput, admin::AdminStats, admin::AdminClub, admin::DomainBlockView, admin::HostHealthView, admin::AuditEntry, admin::PendingMailView, feeds::FeedSourceJson, feeds::FeedItemJson, feeds::FieldIssueJson, feeds::LastErrorJson, Page::<serde_json::Value>))
)]
pub struct ApiDoc;

/// The one registry of all `/api/v1` handlers: router and OpenAPI document are
/// both taken from it (ADR 0015: route and documentation cannot be added
/// separately).
///
/// Spec: §5.10.1
fn api_registry() -> OpenApiRouter {
    // One `routes!` call per handler: utoipa-axum 0.1 folds a multi-handler
    // `routes!` into a single MethodRouter, which panics on two same-method
    // handlers (axum "overlapping method route").
    OpenApiRouter::with_openapi(ApiDoc::openapi())
        .routes(routes![public::instance])
        .routes(routes![legal::terms])
        .routes(routes![public::categories])
        .routes(routes![public::clubs])
        .routes(routes![public::club_detail])
        .routes(routes![public::club_events])
        .routes(routes![public::club_notes])
        .routes(routes![public::events])
        .routes(routes![public::event_detail])
        .routes(routes![public::note_detail])
        .routes(routes![auth::login])
        .routes(routes![auth::logout])
        .routes(routes![auth::me])
        .routes(routes![auth::register])
        .routes(routes![auth::password_forgot])
        .routes(routes![auth::password_reset])
        .routes(routes![auth::verify_email])
        .routes(routes![admin::stats])
        .routes(routes![admin::clubs])
        .routes(routes![admin::club_detail])
        .routes(routes![admin::approve_club])
        .routes(routes![admin::reject_club])
        .routes(routes![admin::suspend_club])
        .routes(routes![admin::unsuspend_club])
        .routes(routes![admin::delete_club])
        .routes(routes![admin::domain_blocks])
        .routes(routes![admin::create_domain_block])
        .routes(routes![admin::delete_domain_block])
        .routes(routes![admin::hosts])
        .routes(routes![admin::audit_log])
        .routes(routes![admin::mail])
        .routes(routes![me::me_club])
        .routes(routes![me::patch_club])
        .routes(routes![me::me_events])
        .routes(routes![me::create_me_event])
        .routes(routes![me::me_event_detail])
        .routes(routes![me::patch_me_event])
        .routes(routes![me::delete_me_event])
        .routes(routes![me::cancel_me_event])
        .routes(routes![me::me_notes])
        .routes(routes![me::create_me_note])
        .routes(routes![me::patch_me_note])
        .routes(routes![me::delete_me_note])
        .routes(routes![me::me_inbox])
        .routes(routes![me::patch_me_inbox_item])
        .routes(routes![me::delete_me_inbox_item])
        .routes(routes![me::reply_me_inbox_item])
        .routes(routes![me::change_password])
        .routes(routes![me::change_email])
        .routes(routes![me::export])
        .routes(routes![feeds::list_feed_sources])
        .routes(routes![feeds::create_feed_source])
        .routes(routes![feeds::get_feed_source])
        .routes(routes![feeds::patch_feed_source])
        .routes(routes![feeds::delete_feed_source])
        .routes(routes![feeds::preview_feed_source])
        .routes(routes![feeds::activate_feed_source])
        .routes(routes![feeds::pause_feed_source])
        .routes(routes![feeds::poll_feed_source])
        .routes(routes![feeds::list_feed_items])
        .routes(routes![feeds::get_feed_item])
        .routes(routes![feeds::patch_feed_item])
        .routes(routes![feeds::publish_feed_item])
        .routes(routes![openapi_json])
}

/// Router and tagged OpenAPI document from [`api_registry`].
fn api_parts() -> (Router, utoipa::openapi::OpenApi) {
    let (router, mut api) = api_registry().split_for_parts();
    tag_operations(&mut api);
    (router, api)
}

/// The complete OpenAPI document, feed routes included, without a running
/// server, configuration or database. `examples/openapi.rs` prints it for the
/// project page. A server serves the same document at
/// `GET /api/v1/openapi.json`, minus the feed routes while feeds are disabled
/// (see [`openapi_json`]).
///
/// Spec: §5.10.1, §5.15.6
pub fn openapi_document() -> utoipa::openapi::OpenApi {
    api_parts().1
}

/// Builds the `/api/v1` router with its OpenAPI document. The 64 KiB body
/// limit of §5.12 applies to the API routes.
///
/// Spec: §5.10.1, §5.12
pub fn api_router() -> Router {
    let (router, api) = api_parts();
    router
        // The document served by [`openapi_json`].
        .layer(Extension(Arc::new(api)))
        .layer(DefaultBodyLimit::max(MAX_API_BODY))
        // §5.10.2: CSRF check on state-changing requests (AC-22).
        .layer(axum::middleware::from_fn(csrf_check))
        // §5.10.2: session-dependent responses are not cached (applied to
        // all of /api/v1; the public lists simply stay uncached too).
        .layer(axum::middleware::from_fn(no_store))
}

/// Tags every operation with its API area, derived from the path, so that
/// client generators can group them.
fn tag_operations(api: &mut utoipa::openapi::OpenApi) {
    for (path, item) in &mut api.paths.paths {
        let tag = match path.strip_prefix("/api/v1/").unwrap_or(path) {
            "openapi.json" => continue,
            "terms" => "legal",
            p if p.starts_with("auth/") => "auth",
            p if p.starts_with("admin/") => "admin",
            p if p.starts_with("me/feed-") => "feeds",
            p if p.starts_with("me/") => "me",
            _ => "public",
        };
        let operations = [
            &mut item.get,
            &mut item.post,
            &mut item.put,
            &mut item.patch,
            &mut item.delete,
        ];
        for operation in operations.into_iter().flatten() {
            operation.tags = Some(vec![tag.to_owned()]);
        }
    }
}

/// CSRF protection for state-changing `/api/v1` requests (§5.10.2): every
/// non-GET request needs `Content-Type: application/json` (or
/// `application/merge-patch+json` for PATCH; parameters are ignored, body-less
/// requests send the header too) **and** either `Origin` equal to
/// `[web] base_url` or `Sec-Fetch-Site: same-origin`; otherwise `403
/// csrf_failed`. No CORS headers are sent. The `FederationMiddleware` of the
/// outer router provides the config extension.
///
/// Spec: §5.10.2, §5.8 AC-22
pub async fn csrf_check(
    req: axum::http::Request<Body>,
    next: axum::middleware::Next,
) -> Result<Response, ApiError> {
    if req.method() == axum::http::Method::GET {
        return Ok(next.run(req).await);
    }
    let content_type = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let media_type = content_type.split(';').next().unwrap_or("").trim();
    if media_type != "application/json" && media_type != "application/merge-patch+json" {
        return Err(ApiError::CsrfFailed);
    }
    let origin_ok = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(|origin| {
            let base = req
                .extensions()
                .get::<activitypub_federation::config::FederationConfig<crate::AppState>>()
                .map(|f| f.to_request_data().app_data().config.web_base_url());
            base.as_deref() == Some(origin)
        })
        .unwrap_or(false);
    let sec_fetch_ok = req
        .headers()
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        == Some("same-origin");
    if !origin_ok && !sec_fetch_ok {
        return Err(ApiError::CsrfFailed);
    }
    Ok(next.run(req).await)
}

/// `GET /api/v1/openapi.json` – the OpenAPI 3.1 document (AC-17). With
/// `[feeds] enabled = false` the feed routes of §5.15.6 are omitted (they
/// answer `404 not_found`, §5.15.6).
///
/// Spec: §5.10.1, §5.8 AC-17, §5.15.6
#[utoipa::path(
    get,
    path = "/api/v1/openapi.json",
    responses((status = 200, description = "OpenAPI 3.1 document", body = serde_json::Value))
)]
pub async fn openapi_json(
    data: FedData,
    Extension(doc): Extension<Arc<utoipa::openapi::OpenApi>>,
) -> Json<utoipa::openapi::OpenApi> {
    let mut doc = utoipa::openapi::OpenApi::clone(&doc);
    if !data.config.feeds.enabled {
        doc.paths.paths.retain(|path, _| {
            !path.starts_with("/api/v1/me/feed-sources")
                && !path.starts_with("/api/v1/me/feed-items")
        });
    }
    Json(doc)
}

/// Adds `Cache-Control: no-store` to API responses (§5.10.2: responses that
/// depend on the session must not be cached). Applied to the session
/// routes (`/api/v1/auth/*`, `/api/v1/me/*`) in phase B.
///
/// Spec: §5.10.2
pub async fn no_store(req: axum::http::Request<Body>, next: axum::middleware::Next) -> Response {
    let mut response = next.run(req).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Paged list response (§5.10.1): `{"items", "page", "per_page", "total"}`.
///
/// Spec: §5.10.1
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Page<T: utoipa::ToSchema> {
    pub items: Vec<T>,
    pub page: u32,
    pub per_page: u32,
    pub total: u64,
}

/// Parses the paging parameters `page` (from 1) and `per_page` (default 20,
/// max 100, §5.10.1); errors → `400 invalid_parameter`.
///
/// Spec: §5.10.1
pub fn parse_paging(query: Option<&str>) -> Result<(u32, u32), ApiError> {
    let mut page = 1u32;
    let mut per_page = 20u32;
    if let Some(query) = query {
        for (key, value) in crate::feeds::parse_query_pairs(Some(query)) {
            match key.as_str() {
                "page" => {
                    page = value
                        .parse::<u32>()
                        .ok()
                        .filter(|p| *p >= 1)
                        .ok_or_else(|| {
                            ApiError::invalid_parameter("page", "must be an integer ≥ 1")
                        })?
                }
                "per_page" => {
                    per_page = value
                        .parse::<u32>()
                        .ok()
                        .filter(|p| *p >= 1)
                        .ok_or_else(|| {
                            ApiError::invalid_parameter("per_page", "must be an integer ≥ 1")
                        })?
                        .min(100)
                }
                _ => {} // unknown parameters are ignored (§5.9.1)
            }
        }
    }
    Ok((page, per_page))
}

/// API error: JSON body `{"error", "message", "fields"}` with exactly the
/// codes of §5.10.6. `500 internal` carries no details.
///
/// Spec: §5.10.6
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("malformed_json")]
    MalformedJson,
    #[error("unknown_field: {0}")]
    UnknownField(String),
    #[error("invalid_parameter: {0}: {1}")]
    InvalidParameter(String, String),
    #[error("unauthenticated")]
    Unauthenticated,
    #[error("invalid_credentials")]
    InvalidCredentials,
    #[error("forbidden")]
    Forbidden,
    #[error("csrf_failed")]
    CsrfFailed,
    #[error("registration_closed")]
    RegistrationClosed,
    #[error("club_suspended")]
    ClubSuspended,
    #[error("email_not_verified")]
    EmailNotVerified,
    #[error("not_found")]
    NotFound,
    #[error("inbox_item_not_found")]
    InboxItemNotFound,
    #[error("invalid_state")]
    InvalidState,
    #[error("reply_not_allowed")]
    ReplyNotAllowed,
    #[error("gone")]
    Gone,
    #[error("payload_too_large")]
    PayloadTooLarge,
    #[error("validation_failed")]
    ValidationFailed(BTreeMap<String, String>),
    #[error("invalid_token")]
    InvalidToken,
    #[error("token_expired")]
    TokenExpired,
    #[error("rate_limited")]
    RateLimited(Option<u64>),
    #[error("pending_limit_reached")]
    PendingLimitReached,
    #[error("internal")]
    Internal,
}

impl ApiError {
    /// `400 invalid_parameter` for one parameter (§5.10.6).
    ///
    /// Spec: §5.10.6
    pub fn invalid_parameter(field: &str, code: &str) -> Self {
        ApiError::InvalidParameter(field.to_owned(), code.to_owned())
    }

    /// `422 validation_failed` with field codes (§5.10.6).
    ///
    /// Spec: §5.10.6
    pub fn validation(field: &str, code: &'static str) -> Self {
        let mut fields = BTreeMap::new();
        fields.insert(field.to_owned(), code.to_owned());
        ApiError::ValidationFailed(fields)
    }

    fn status(&self) -> StatusCode {
        match self {
            ApiError::MalformedJson
            | ApiError::UnknownField(_)
            | ApiError::InvalidParameter(..) => StatusCode::BAD_REQUEST,
            ApiError::Unauthenticated | ApiError::InvalidCredentials => StatusCode::UNAUTHORIZED,
            ApiError::Forbidden
            | ApiError::CsrfFailed
            | ApiError::RegistrationClosed
            | ApiError::ClubSuspended
            | ApiError::EmailNotVerified => StatusCode::FORBIDDEN,
            ApiError::NotFound | ApiError::InboxItemNotFound => StatusCode::NOT_FOUND,
            ApiError::InvalidState | ApiError::ReplyNotAllowed => StatusCode::CONFLICT,
            ApiError::Gone => StatusCode::GONE,
            ApiError::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            ApiError::ValidationFailed(_) | ApiError::InvalidToken | ApiError::TokenExpired => {
                StatusCode::UNPROCESSABLE_ENTITY
            }
            ApiError::RateLimited(_) | ApiError::PendingLimitReached => {
                StatusCode::TOO_MANY_REQUESTS
            }
            ApiError::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    fn code(&self) -> &'static str {
        match self {
            ApiError::MalformedJson => "malformed_json",
            ApiError::UnknownField(_) => "unknown_field",
            ApiError::InvalidParameter(..) => "invalid_parameter",
            ApiError::Unauthenticated => "unauthenticated",
            ApiError::InvalidCredentials => "invalid_credentials",
            ApiError::Forbidden => "forbidden",
            ApiError::CsrfFailed => "csrf_failed",
            ApiError::RegistrationClosed => "registration_closed",
            ApiError::ClubSuspended => "club_suspended",
            ApiError::EmailNotVerified => "email_not_verified",
            ApiError::NotFound => "not_found",
            ApiError::InboxItemNotFound => "inbox_item_not_found",
            ApiError::InvalidState => "invalid_state",
            ApiError::ReplyNotAllowed => "reply_not_allowed",
            ApiError::Gone => "gone",
            ApiError::PayloadTooLarge => "payload_too_large",
            ApiError::ValidationFailed(_) => "validation_failed",
            ApiError::InvalidToken => "invalid_token",
            ApiError::TokenExpired => "token_expired",
            ApiError::RateLimited(_) => "rate_limited",
            ApiError::PendingLimitReached => "pending_limit_reached",
            ApiError::Internal => "internal",
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.status();
        if status == StatusCode::INTERNAL_SERVER_ERROR {
            tracing::error!(error = %self, "internal API error");
        }
        let fields = match &self {
            ApiError::ValidationFailed(fields) => fields.clone(),
            ApiError::UnknownField(field) => {
                let mut fields = BTreeMap::new();
                fields.insert(field.clone(), "unknown_field".to_owned());
                fields
            }
            ApiError::InvalidParameter(field, code) => {
                let mut fields = BTreeMap::new();
                fields.insert(field.clone(), code.clone());
                fields
            }
            _ => BTreeMap::new(),
        };
        #[derive(Serialize)]
        struct Body {
            error: &'static str,
            message: String,
            #[serde(skip_serializing_if = "BTreeMap::is_empty")]
            fields: BTreeMap<String, String>,
        }
        let body = Body {
            error: self.code(),
            message: if status == StatusCode::INTERNAL_SERVER_ERROR {
                "internal error".to_owned() // no details (§5.10.6)
            } else {
                self.to_string()
            },
            fields,
        };
        let mut response = (status, Json(body)).into_response();
        if let ApiError::RateLimited(Some(secs)) = &self {
            if let Ok(value) = HeaderValue::from_str(&secs.to_string()) {
                response.headers_mut().insert(header::RETRY_AFTER, value);
            }
        } else if matches!(self, ApiError::PendingLimitReached) {
            // §5.10.6: a 429 carries Retry-After; the pending count only
            // sinks when the admin acts, so this is a re-check hint.
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("3600"));
        }
        response
    }
}

/// Maps the application error to the API error (`500 internal`, no
/// details, §5.10.6).
///
/// Spec: §5.10.6
impl From<crate::error::Error> for ApiError {
    fn from(err: crate::error::Error) -> Self {
        match err {
            crate::error::Error::NotFound => ApiError::NotFound,
            crate::error::Error::BadRequest(msg) => {
                ApiError::InvalidParameter("body".to_owned(), msg)
            }
            crate::error::Error::Unauthorized => ApiError::Unauthenticated,
            crate::error::Error::Forbidden => ApiError::Forbidden,
            _ => ApiError::Internal,
        }
    }
}

/// Convenience result type for API handlers.
///
/// Spec: §5.10.6
pub type ApiResult<T> = std::result::Result<T, ApiError>;

/// Reads a JSON request body within the API limit (the router already caps it
/// at 64 KiB, §5.12) and maps parse errors to `400 malformed_json` /
/// `400 unknown_field` (§5.10.1, §5.10.6).
///
/// Spec: §5.10.1, §5.10.6, §5.12
pub async fn parse_json<T: serde::de::DeserializeOwned>(
    req: axum::http::Request<Body>,
) -> ApiResult<T> {
    let bytes = axum::body::to_bytes(req.into_body(), MAX_API_BODY)
        .await
        .map_err(|_| ApiError::PayloadTooLarge)?;
    serde_json::from_slice(&bytes).map_err(|err| {
        if err.to_string().contains("unknown field") {
            let field = err
                .to_string()
                .rsplit("unknown field `")
                .next()
                .and_then(|rest| rest.split('`').next())
                .unwrap_or("body")
                .to_owned();
            ApiError::UnknownField(field)
        } else {
            ApiError::MalformedJson
        }
    })
}
