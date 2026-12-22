//! Feed source and review endpoints under `/api/v1/me/feed-*` (§5.15.6).
//! Style follows the notes handlers of `api::me`: session, own club,
//! `parse_json`, `Page`, `parse_paging`; CSRF is handled by the router layer.
//! With `[feeds] enabled = false` every route answers `404 not_found` and the
//! OpenAPI document omits them. Another club's id answers `404`; a suspended
//! club gets `403 club_suspended` on every write. `etag`, `last_modified`,
//! `url_hash` and internal errors are never returned.
//!
//! Spec: §5.15.6 Club API, §5.10.1–§5.10.3, §5.10.6

use crate::api::auth::{club_of_session, Session};
use crate::api::{parse_json, parse_paging, ApiError, ApiResult, Page};
use crate::db::feed_import::{
    self, count_items, count_sources, get_item, get_source, insert_source, list_items,
    list_sources, FeedItem, FeedSource, ItemReview, SourceConfig, Upsert,
};
use crate::db::models::Actor;
use crate::domain::error::DomainError;
use crate::domain::events::validate_create_event;
use crate::domain::text::{plain_text_to_html, validate_note_content};
use crate::federation::FedData;
use crate::feed_import::{
    fetch_feed, import_item, parse_feed, publish_item, EventDraft, FeedLimits, FetchOutcome,
    FieldIssue, ImportError, ImportMode, ItemKind, Mapping, NoteDraft, PublishError, PublishMode,
    PublishOutcome, StoredDraft,
};
use axum::body::Body;
use axum::extract::{Path, Query};
use axum::http::{Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Minimum interval between two previews of one source (§5.15.6).
///
/// Spec: §5.15.6
const PREVIEW_INTERVAL: Duration = Duration::from_secs(10);

/// `404 not_found` on every feed route while `[feeds] enabled = false`.
///
/// Spec: §5.15.6, §5.15.7
fn feeds_enabled(data: &FedData) -> ApiResult<()> {
    if data.config.feeds.enabled {
        Ok(())
    } else {
        Err(ApiError::NotFound)
    }
}

/// The own club of the session (§5.10.3).
async fn own_club(data: &FedData, session: &Session) -> ApiResult<Actor> {
    club_of_session(data, session).await
}

/// Writes need an `active` club: suspended → `403 club_suspended`, other
/// non-active states → `403 forbidden` (§5.10.3, §5.11.5).
///
/// Spec: §5.15.6, §5.10.3
fn require_write_club(club: &Actor) -> ApiResult<()> {
    match club.status.as_str() {
        "active" => Ok(()),
        "suspended" => Err(ApiError::ClubSuspended),
        _ => Err(ApiError::Forbidden),
    }
}

/// Maps a domain error to the §5.10.6 API error, as in `api::me`.
///
/// Spec: §5.10.6
fn map_domain(err: DomainError, club: &Actor) -> ApiError {
    match err {
        DomainError::Validation { field, code } => {
            let mut fields = BTreeMap::new();
            fields.insert(field.to_owned(), code.to_owned());
            ApiError::ValidationFailed(fields)
        }
        DomainError::InvalidState => ApiError::InvalidState,
        DomainError::ReplyNotAllowed => ApiError::ReplyNotAllowed,
        DomainError::NotFound => ApiError::NotFound,
        DomainError::Gone => ApiError::Gone,
        DomainError::Forbidden => {
            if club.status == "suspended" {
                ApiError::ClubSuspended
            } else {
                ApiError::Forbidden
            }
        }
        DomainError::Internal(_) => ApiError::Internal,
    }
}

/// The raw query string for [`parse_paging`], as in `api::me`.
fn raw_query(query: &[(String, String)]) -> Option<String> {
    let raw = query
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    (!raw.is_empty()).then_some(raw)
}

/// RFC 3339 UTC now (storage convention §5.3).
fn now_str() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// A `{field, code}` issue in API responses (§5.15.6 `validation_errors`).
///
/// Spec: §5.15.6
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct FieldIssueJson {
    pub field: String,
    pub code: String,
}

impl From<FieldIssue> for FieldIssueJson {
    fn from(issue: FieldIssue) -> Self {
        FieldIssueJson {
            field: issue.field,
            code: issue.code,
        }
    }
}

/// The `last_error` object of a source (§5.15.6 `FeedSource`).
///
/// Spec: §5.15.6
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct LastErrorJson {
    pub code: String,
    pub at: String,
}

/// `FeedSource` (§5.15.6). Never contains `etag`, `last_modified`,
/// `url_hash` or internal errors.
///
/// Spec: §5.15.6
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct FeedSourceJson {
    pub id: String,
    pub url: String,
    pub status: String,
    pub default_kind: String,
    pub publish_policy: String,
    pub mapping: serde_json::Value,
    pub poll_interval_seconds: i64,
    pub ai_assistance: bool,
    pub terms_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_polled_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_success_at: Option<String>,
    pub consecutive_failures: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<LastErrorJson>,
    pub pending_count: i64,
    pub approved_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// Builds the API view of a source (§5.15.6). Also used by the data export
/// (§5.13.2: the same JSON, without cache validators).
///
/// Spec: §5.15.6, §5.13.2
pub(crate) async fn source_json(data: &FedData, source: &FeedSource) -> ApiResult<FeedSourceJson> {
    let pending_count = count_items(&data.db, source.actor_id, Some(&source.id), Some("pending"))
        .await
        .map_err(|_| ApiError::Internal)?;
    let approved_count = count_items(
        &data.db,
        source.actor_id,
        Some(&source.id),
        Some("approved"),
    )
    .await
    .map_err(|_| ApiError::Internal)?;
    let mapping: serde_json::Value =
        serde_json::from_str(&source.mapping_json).map_err(|_| ApiError::Internal)?;
    let last_error = match (&source.last_error_code, &source.last_error_at) {
        (Some(code), Some(at)) => Some(LastErrorJson {
            code: code.clone(),
            at: at.clone(),
        }),
        _ => None,
    };
    Ok(FeedSourceJson {
        id: source.id.clone(),
        url: source.url.clone(),
        status: source.status.clone(),
        default_kind: source.default_kind.clone(),
        publish_policy: source.publish_policy.clone(),
        mapping,
        poll_interval_seconds: source.poll_interval_seconds,
        ai_assistance: source.ai_assistance,
        terms_version: source.terms_version.clone(),
        last_polled_at: source.last_polled_at.clone(),
        last_success_at: source.last_success_at.clone(),
        consecutive_failures: source.consecutive_failures,
        last_error,
        pending_count,
        approved_count,
        created_at: source.created_at.clone(),
        updated_at: source.updated_at.clone(),
    })
}

/// `FeedItem` (§5.15.6). `event`/`note` are the stored drafts.
///
/// Spec: §5.15.6
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct FeedItemJson {
    pub id: String,
    pub source_id: String,
    pub external_id: String,
    pub identity_strong: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    pub title: String,
    pub content: String,
    pub content_html: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_published_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_updated_at: Option<String>,
    pub categories: Vec<String>,
    pub content_hash: String,
    pub suggested_kind: String,
    pub classification_source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewed_kind: Option<String>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<serde_json::Value>,
    pub validation_errors: Vec<FieldIssueJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_uuid: Option<String>,
    pub first_seen_at: String,
    pub last_seen_at: String,
}

/// Builds the API view of an item (§5.15.6). An unreadable stored value is
/// an error, never a panic. Also used by the data export (§5.13.2).
///
/// Spec: §5.15.6, §5.15.5, §5.13.2
pub(crate) fn item_json(item: &FeedItem) -> ApiResult<FeedItemJson> {
    let draft = StoredDraft::from_json(&item.payload_json).map_err(|_| ApiError::Internal)?;
    let validation: Vec<FieldIssue> =
        serde_json::from_str(&item.validation_json).map_err(|_| ApiError::Internal)?;
    let categories: Vec<String> =
        serde_json::from_str(&item.categories_json).map_err(|_| ApiError::Internal)?;
    Ok(FeedItemJson {
        id: item.id.clone(),
        source_id: item.source_id.clone(),
        external_id: item.external_id.clone(),
        identity_strong: item.identity_strong,
        source_url: item.source_url.clone(),
        title: item.title.clone(),
        content: item.content_text.clone(),
        content_html: plain_text_to_html(&item.content_text),
        source_published_at: item.source_published_at.clone(),
        source_updated_at: item.source_updated_at.clone(),
        categories,
        content_hash: item.content_hash.clone(),
        suggested_kind: item.suggested_kind.clone(),
        classification_source: item.classification_source.clone(),
        reviewed_kind: item.reviewed_kind.clone(),
        status: item.status.clone(),
        event: draft
            .event
            .map(|e| serde_json::to_value(e).map_err(|_| ApiError::Internal))
            .transpose()?,
        note: draft
            .note
            .map(|n| serde_json::to_value(n).map_err(|_| ApiError::Internal))
            .transpose()?,
        validation_errors: validation.into_iter().map(FieldIssueJson::from).collect(),
        object_type: item.object_type.clone(),
        object_uuid: item.object_uuid.clone(),
        first_seen_at: item.first_seen_at.clone(),
        last_seen_at: item.last_seen_at.clone(),
    })
}

/// `FeedSourceInput` (§5.15.6) for `POST /me/feed-sources`.
///
/// Spec: §5.15.6
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FeedSourceInputJson {
    url: String,
    default_kind: String,
    publish_policy: String,
    mapping: serde_json::Value,
    poll_interval_seconds: Option<u32>,
    #[serde(default)]
    ai_assistance: bool,
    ai_notice_version: Option<String>,
    terms_version: Option<String>,
}

/// The merge-patch body of `PATCH /me/feed-sources/{id}` (§5.10.1).
///
/// Spec: §5.15.6, §5.10.1
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FeedSourcePatchJson {
    url: Option<String>,
    default_kind: Option<String>,
    publish_policy: Option<String>,
    mapping: Option<serde_json::Value>,
    poll_interval_seconds: Option<u32>,
    ai_assistance: Option<bool>,
    ai_notice_version: Option<String>,
    terms_version: Option<String>,
}

/// The validated parts of a source configuration.
struct ValidatedSource {
    mapping_json: String,
    mapping_version: i64,
}

/// Validates the owner-supplied source fields (§5.15.6 `FeedSourceInput`):
/// URL rules, kind/policy choices, the versioned mapping, the poll interval
/// (300–86400 s, instance default), the AI refusal and the terms version as
/// registration does (`outdated`, §5.11.1). Returns all field errors at once.
///
/// Spec: §5.15.6, §5.15.7, §5.10.6
#[allow(clippy::too_many_arguments)]
fn validate_source_fields(
    data: &FedData,
    url: &str,
    default_kind: &str,
    publish_policy: &str,
    mapping: &serde_json::Value,
    poll_interval_seconds: u32,
    ai_assistance: bool,
    terms_version: Option<&str>,
) -> Result<ValidatedSource, BTreeMap<String, String>> {
    let mut fields = BTreeMap::new();
    if crate::feed_import::validate_feed_url(url, data.config.debug).is_err() {
        fields.insert("url".to_owned(), "invalid_feed_url".to_owned());
    }
    if !matches!(default_kind, "event" | "note" | "review") {
        fields.insert("default_kind".to_owned(), "invalid_choice".to_owned());
    }
    if !matches!(publish_policy, "review" | "automatic") {
        fields.insert("publish_policy".to_owned(), "invalid_choice".to_owned());
    }
    let mut validated = None;
    match Mapping::from_json(&mapping.to_string()) {
        Ok(mapping) => {
            validated = serde_json::to_string(&mapping)
                .ok()
                .map(|json| ValidatedSource {
                    mapping_json: json,
                    mapping_version: i64::from(crate::feed_import::MAPPING_VERSION),
                });
        }
        Err(_) => {
            fields.insert("mapping".to_owned(), "invalid_mapping".to_owned());
        }
    }
    if !(300..=86_400).contains(&poll_interval_seconds) {
        fields.insert(
            "poll_interval_seconds".to_owned(),
            "invalid_choice".to_owned(),
        );
    }
    if ai_assistance {
        // §5.15.8: no AI provider exists until the Q-12 review is complete.
        fields.insert("ai_assistance".to_owned(), "ai_not_enabled".to_owned());
    }
    // Stale terms, as registration checks them (§5.11.1, §5.13).
    if let Ok(Some((version, _))) = crate::api::legal::load_terms(&data.config) {
        if terms_version != Some(version.as_str()) {
            fields.insert("terms_version".to_owned(), "outdated".to_owned());
        }
    }
    if fields.is_empty() {
        validated.ok_or(fields)
    } else {
        Err(fields)
    }
}

/// `GET /api/v1/me/feed-sources` – paged list of the own club's sources.
///
/// Spec: §5.15.6, §5.10.1
#[utoipa::path(
    get,
    path = "/api/v1/me/feed-sources",
    responses((status = 200, body = Page<FeedSourceJson>), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 404, description = "feeds disabled", body = serde_json::Value))
)]
pub async fn list_feed_sources(
    session: Session,
    data: FedData,
    Query(query): Query<Vec<(String, String)>>,
) -> ApiResult<Json<Page<FeedSourceJson>>> {
    feeds_enabled(&data)?;
    let club = own_club(&data, &session).await?;
    let (page, per_page) = parse_paging(raw_query(&query).as_deref())?;
    let sources = list_sources(
        &data.db,
        club.id,
        i64::from(per_page),
        i64::from((page - 1) * per_page),
    )
    .await
    .map_err(|_| ApiError::Internal)?;
    let total = count_sources(&data.db, club.id)
        .await
        .map_err(|_| ApiError::Internal)?;
    let mut items = Vec::with_capacity(sources.len());
    for source in &sources {
        items.push(source_json(&data, source).await?);
    }
    Ok(Json(Page {
        items,
        page,
        per_page,
        total: total as u64,
    }))
}

/// `POST /api/v1/me/feed-sources` – creates a `pending` source; it does not
/// fetch (§5.15.3). More sources than `[feeds] max_sources_per_club` →
/// `409 invalid_state`.
///
/// Spec: §5.15.6, §5.15.3, §5.15.7
#[utoipa::path(
    post,
    path = "/api/v1/me/feed-sources",
    request_body = serde_json::Value,
    responses((status = 201, body = FeedSourceJson), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club_suspended", body = serde_json::Value), (status = 409, description = "invalid_state", body = serde_json::Value), (status = 422, description = "validation_failed", body = serde_json::Value))
)]
pub async fn create_feed_source(
    session: Session,
    data: FedData,
    req: Request<Body>,
) -> ApiResult<Response> {
    feeds_enabled(&data)?;
    let club = own_club(&data, &session).await?;
    require_write_club(&club)?;
    let input: FeedSourceInputJson = parse_json(req).await?;
    let poll_interval = input
        .poll_interval_seconds
        .unwrap_or(data.config.feeds.poll_interval_seconds);
    let validated = validate_source_fields(
        &data,
        &input.url,
        &input.default_kind,
        &input.publish_policy,
        &input.mapping,
        poll_interval,
        input.ai_assistance,
        input.terms_version.as_deref(),
    )
    .map_err(ApiError::ValidationFailed)?;
    let config = SourceConfig {
        url: &input.url,
        default_kind: &input.default_kind,
        publish_policy: &input.publish_policy,
        mapping_json: &validated.mapping_json,
        mapping_version: validated.mapping_version,
        poll_interval_seconds: i64::from(poll_interval),
        ai_assistance: input.ai_assistance,
        ai_notice_version: input.ai_notice_version.as_deref(),
        terms_version: input.terms_version.as_deref().unwrap_or(""),
    };
    let source = insert_source(
        &data.db,
        club.id,
        &config,
        i64::from(data.config.feeds.max_sources_per_club),
    )
    .await
    .map_err(|_| ApiError::Internal)?
    .ok_or(ApiError::InvalidState)?;
    crate::db::audit::log(
        &data.db,
        Some(session.account.id),
        "feed source create",
        Some(&source.id),
        "api",
    )
    .await
    .map_err(|_| ApiError::Internal)?;
    Ok((
        StatusCode::CREATED,
        Json(source_json(&data, &source).await?),
    )
        .into_response())
}

/// Loads one own source or answers `404` (§5.10.6: no information leak).
async fn own_source(data: &FedData, club: &Actor, id: &str) -> ApiResult<FeedSource> {
    get_source(&data.db, club.id, id)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::NotFound)
}

/// `GET /api/v1/me/feed-sources/{id}` – one source.
///
/// Spec: §5.15.6
#[utoipa::path(
    get,
    path = "/api/v1/me/feed-sources/{id}",
    params(("id" = String, Path)),
    responses((status = 200, body = FeedSourceJson), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 404, description = "not_found", body = serde_json::Value))
)]
pub async fn get_feed_source(
    session: Session,
    data: FedData,
    Path(id): Path<String>,
) -> ApiResult<Json<FeedSourceJson>> {
    feeds_enabled(&data)?;
    let club = own_club(&data, &session).await?;
    let source = own_source(&data, &club, &id).await?;
    Ok(Json(source_json(&data, &source).await?))
}

/// `PATCH /api/v1/me/feed-sources/{id}` – merges the patch over the stored
/// configuration and returns the source to `pending` (§5.15.6).
///
/// Spec: §5.15.6, §5.10.1
#[utoipa::path(
    patch,
    path = "/api/v1/me/feed-sources/{id}",
    params(("id" = String, Path)),
    request_body = serde_json::Value,
    responses((status = 200, body = FeedSourceJson), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club_suspended", body = serde_json::Value), (status = 404, description = "not_found", body = serde_json::Value), (status = 422, description = "validation_failed", body = serde_json::Value))
)]
pub async fn patch_feed_source(
    session: Session,
    data: FedData,
    Path(id): Path<String>,
    req: Request<Body>,
) -> ApiResult<Json<FeedSourceJson>> {
    feeds_enabled(&data)?;
    let club = own_club(&data, &session).await?;
    require_write_club(&club)?;
    let source = own_source(&data, &club, &id).await?;
    let patch: FeedSourcePatchJson = parse_json(req).await?;
    let url = patch.url.as_deref().unwrap_or(&source.url);
    let default_kind = patch
        .default_kind
        .as_deref()
        .unwrap_or(&source.default_kind);
    let publish_policy = patch
        .publish_policy
        .as_deref()
        .unwrap_or(&source.publish_policy);
    let mapping = match &patch.mapping {
        Some(mapping) => mapping.clone(),
        None => serde_json::from_str(&source.mapping_json).map_err(|_| ApiError::Internal)?,
    };
    let poll_interval = patch
        .poll_interval_seconds
        .unwrap_or(source.poll_interval_seconds as u32);
    let ai_assistance = patch.ai_assistance.unwrap_or(source.ai_assistance);
    let validated = validate_source_fields(
        &data,
        url,
        default_kind,
        publish_policy,
        &mapping,
        poll_interval,
        ai_assistance,
        patch.terms_version.as_deref(),
    )
    .map_err(ApiError::ValidationFailed)?;
    let terms_version = patch
        .terms_version
        .as_deref()
        .unwrap_or(&source.terms_version);
    let ai_notice_version = patch
        .ai_notice_version
        .as_deref()
        .or(source.ai_notice_version.as_deref());
    let config = SourceConfig {
        url,
        default_kind,
        publish_policy,
        mapping_json: &validated.mapping_json,
        mapping_version: validated.mapping_version,
        poll_interval_seconds: i64::from(poll_interval),
        ai_assistance,
        ai_notice_version,
        terms_version,
    };
    let updated = feed_import::update_source(&data.db, club.id, &id, &config)
        .await
        .map_err(|_| ApiError::Internal)?;
    if !updated {
        return Err(ApiError::NotFound);
    }
    crate::db::audit::log(
        &data.db,
        Some(session.account.id),
        "feed source change",
        Some(&id),
        "api",
    )
    .await
    .map_err(|_| ApiError::Internal)?;
    let source = own_source(&data, &club, &id).await?;
    Ok(Json(source_json(&data, &source).await?))
}

/// `DELETE /api/v1/me/feed-sources/{id}` – deletes the source; published
/// objects are kept (§5.15.5).
///
/// Spec: §5.15.6, §5.15.5
#[utoipa::path(
    delete,
    path = "/api/v1/me/feed-sources/{id}",
    params(("id" = String, Path)),
    responses((status = 204, description = "deleted"), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club_suspended", body = serde_json::Value), (status = 404, description = "not_found", body = serde_json::Value))
)]
pub async fn delete_feed_source(
    session: Session,
    data: FedData,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    feeds_enabled(&data)?;
    let club = own_club(&data, &session).await?;
    require_write_club(&club)?;
    let deleted = feed_import::delete_source(&data.db, club.id, &id)
        .await
        .map_err(|_| ApiError::Internal)?;
    if !deleted {
        return Err(ApiError::NotFound);
    }
    crate::db::audit::log(
        &data.db,
        Some(session.account.id),
        "feed source delete",
        Some(&id),
        "api",
    )
    .await
    .map_err(|_| ApiError::Internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// The body of `POST .../preview` (§5.15.6).
///
/// Spec: §5.15.6
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewInput {
    limit: Option<u32>,
}

/// `POST /api/v1/me/feed-sources/{id}/preview` – fetches without conditional
/// headers, parses and imports the drafts; never publishes or activates
/// (§5.15.3). A fetch/parse failure answers `422 validation_failed` with
/// `fields.url` = the code and records the code on the source without
/// changing its status. At most one preview per source every 10 s (in
/// memory), else `429` with `Retry-After`.
///
/// Spec: §5.15.6, §5.15.3, §5.15.4
#[utoipa::path(
    post,
    path = "/api/v1/me/feed-sources/{id}/preview",
    params(("id" = String, Path)),
    request_body = serde_json::Value,
    responses((status = 200, body = Vec<FeedItemJson>), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club_suspended", body = serde_json::Value), (status = 404, description = "not_found", body = serde_json::Value), (status = 422, description = "validation_failed", body = serde_json::Value), (status = 429, description = "rate_limited", body = serde_json::Value))
)]
pub async fn preview_feed_source(
    session: Session,
    data: FedData,
    Path(id): Path<String>,
    req: Request<Body>,
) -> ApiResult<Json<Vec<FeedItemJson>>> {
    feeds_enabled(&data)?;
    let club = own_club(&data, &session).await?;
    require_write_club(&club)?;
    let source = own_source(&data, &club, &id).await?;
    {
        let mut times = data
            .feed_preview_times
            .lock()
            .map_err(|_| ApiError::Internal)?;
        if let Some(last) = times.get(&source.id) {
            let elapsed = last.elapsed();
            if elapsed < PREVIEW_INTERVAL {
                return Err(ApiError::RateLimited(Some(
                    (PREVIEW_INTERVAL - elapsed).as_secs(),
                )));
            }
        }
        times.insert(source.id.clone(), Instant::now());
    }
    let input: PreviewInput = parse_json(req).await?;
    let limit = input.limit.unwrap_or(10);
    if limit < 1 || limit > data.config.feeds.max_preview_items {
        return Err(ApiError::validation("limit", "invalid_choice"));
    }
    // Fetch without conditional headers (§5.15.6 preview).
    let body = match fetch_feed(
        &data.delivery_client,
        &data.db,
        &data.config,
        &source.url,
        None,
        None,
    )
    .await
    {
        Ok(FetchOutcome::Fetched { body, .. }) => body,
        Ok(FetchOutcome::NotModified) => {
            feed_import::record_source_error(&data.db, &source.id, &now_str(), "feed_fetch_failed")
                .await
                .map_err(|_| ApiError::Internal)?;
            return Err(ApiError::validation("url", "feed_fetch_failed"));
        }
        Err(err) => {
            feed_import::record_source_error(&data.db, &source.id, &now_str(), err.code)
                .await
                .map_err(|_| ApiError::Internal)?;
            return Err(ApiError::validation("url", err.code));
        }
    };
    let limits = FeedLimits {
        max_bytes: data.config.feeds.max_response_bytes as usize,
        max_items: limit as usize,
        ..FeedLimits::default()
    };
    let feed = match parse_feed(&body, &limits, &source.url) {
        Ok(feed) => feed,
        Err(err) => {
            feed_import::record_source_error(&data.db, &source.id, &now_str(), err.code())
                .await
                .map_err(|_| ApiError::Internal)?;
            return Err(ApiError::validation("url", err.code()));
        }
    };
    let now = chrono::Utc::now();
    let mut items = Vec::new();
    for item in feed.items.iter().take(limit as usize) {
        match import_item(&data, &source, item, now, ImportMode::Preview).await {
            Ok(outcome) => {
                let id = match &outcome.upsert {
                    Upsert::Created(id)
                    | Upsert::Unchanged(id)
                    | Upsert::Updated { id, .. }
                    | Upsert::Duplicate(id)
                    | Upsert::Tombstoned(id) => Some(id.clone()),
                    Upsert::SourceGone => None,
                };
                if let Some(id) = id {
                    // Only drafts of this source are returned (a strong
                    // identity may belong to another source, §5.15.4).
                    if let Some(stored) = get_item(&data.db, club.id, &id)
                        .await
                        .map_err(|_| ApiError::Internal)?
                    {
                        if stored.source_id == source.id {
                            items.push(item_json(&stored)?);
                        }
                    }
                }
            }
            Err(ImportError::Internal(_)) => return Err(ApiError::Internal),
            Err(_) => return Err(ApiError::InvalidState),
        }
    }
    Ok(Json(items))
}

/// The body of `POST .../activate` (§5.15.6).
///
/// Spec: §5.15.6
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivateInput {
    existing: String,
}

/// `POST /api/v1/me/feed-sources/{id}/activate` – applies the baseline
/// policy, then activates the source and enqueues its first poll in one
/// transaction (§5.15.3). `publish_approved` publishes the approved items one
/// by one first, so no huge transaction is held and a repeated call after a
/// crash is safe (published items are no longer `approved`). An `active`
/// source → `409 invalid_state`.
///
/// Spec: §5.15.6, §5.15.3, §5.15.5
#[utoipa::path(
    post,
    path = "/api/v1/me/feed-sources/{id}/activate",
    params(("id" = String, Path)),
    request_body = serde_json::Value,
    responses((status = 200, body = FeedSourceJson), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club_suspended", body = serde_json::Value), (status = 404, description = "not_found", body = serde_json::Value), (status = 409, description = "invalid_state", body = serde_json::Value), (status = 422, description = "validation_failed", body = serde_json::Value))
)]
pub async fn activate_feed_source(
    session: Session,
    data: FedData,
    Path(id): Path<String>,
    req: Request<Body>,
) -> ApiResult<Json<FeedSourceJson>> {
    feeds_enabled(&data)?;
    let club = own_club(&data, &session).await?;
    require_write_club(&club)?;
    let source = own_source(&data, &club, &id).await?;
    let input: ActivateInput = parse_json(req).await?;
    if !matches!(
        input.existing.as_str(),
        "skip" | "review" | "publish_approved"
    ) {
        return Err(ApiError::validation("existing", "invalid_choice"));
    }
    if !matches!(source.status.as_str(), "pending" | "paused" | "error") {
        return Err(ApiError::InvalidState);
    }
    if input.existing == "skip" {
        let mut tx = crate::db::begin_write(&data.db)
            .await
            .map_err(|_| ApiError::Internal)?;
        feed_import::ignore_baseline(&mut tx, club.id, &source.id)
            .await
            .map_err(|_| ApiError::Internal)?;
        tx.commit().await.map_err(|_| ApiError::Internal)?;
    } else if input.existing == "publish_approved" {
        // One item per transaction: a crash between items is safe, and a
        // repeated call only sees the still-approved ones.
        let mut offset = 0i64;
        loop {
            let page = list_items(
                &data.db,
                club.id,
                Some(&source.id),
                Some("approved"),
                100,
                offset,
            )
            .await
            .map_err(|_| ApiError::Internal)?;
            let len = page.len() as i64;
            for item in &page {
                let mut tx = crate::db::begin_write(&data.db)
                    .await
                    .map_err(|_| ApiError::Internal)?;
                match publish_item(&mut tx, &data, &club, &item.id, PublishMode::Manual).await {
                    Ok(_) => tx.commit().await.map_err(|_| ApiError::Internal)?,
                    Err(_) => tx.rollback().await.map_err(|_| ApiError::Internal)?,
                }
            }
            if len < 100 {
                break;
            }
            offset += len;
        }
    }
    // Activate and enqueue the first poll together, in one transaction.
    let next_poll_at = (chrono::Utc::now()
        + chrono::Duration::seconds(source.poll_interval_seconds))
    .format("%Y-%m-%dT%H:%M:%SZ")
    .to_string();
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(|_| ApiError::Internal)?;
    let activated = feed_import::activate_source(&mut tx, club.id, &source.id, &next_poll_at)
        .await
        .map_err(|_| ApiError::Internal)?;
    if !activated {
        tx.rollback().await.map_err(|_| ApiError::Internal)?;
        return Err(ApiError::NotFound);
    }
    feed_import::enqueue_poll_job(&mut *tx, &source.id, &next_poll_at)
        .await
        .map_err(|_| ApiError::Internal)?;
    tx.commit().await.map_err(|_| ApiError::Internal)?;
    crate::db::audit::log(
        &data.db,
        Some(session.account.id),
        "feed source activate",
        Some(&source.id),
        "api",
    )
    .await
    .map_err(|_| ApiError::Internal)?;
    let source = own_source(&data, &club, &id).await?;
    Ok(Json(source_json(&data, &source).await?))
}

/// `POST /api/v1/me/feed-sources/{id}/pause` – stops polling an `active`
/// source until the owner activates it again. Any other source state →
/// `409 invalid_state`. Answers `200` with the source.
///
/// Spec: §5.15.6, §5.15.5
#[utoipa::path(
    post,
    path = "/api/v1/me/feed-sources/{id}/pause",
    params(("id" = String, Path)),
    responses((status = 200, body = FeedSourceJson), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club_suspended", body = serde_json::Value), (status = 404, description = "not_found", body = serde_json::Value), (status = 409, description = "invalid_state", body = serde_json::Value))
)]
pub async fn pause_feed_source(
    session: Session,
    data: FedData,
    Path(id): Path<String>,
) -> ApiResult<Json<FeedSourceJson>> {
    feeds_enabled(&data)?;
    let club = own_club(&data, &session).await?;
    require_write_club(&club)?;
    let source = own_source(&data, &club, &id).await?;
    let paused = feed_import::pause_source(&data.db, club.id, &source.id)
        .await
        .map_err(|_| ApiError::Internal)?;
    if !paused {
        return Err(ApiError::InvalidState);
    }
    crate::db::audit::log(
        &data.db,
        Some(session.account.id),
        "feed source pause",
        Some(&source.id),
        "api",
    )
    .await
    .map_err(|_| ApiError::Internal)?;
    let source = own_source(&data, &club, &id).await?;
    Ok(Json(source_json(&data, &source).await?))
}

/// Minimum interval between two manual polls of one source (§5.15.6).
///
/// Spec: §5.15.6
const MANUAL_POLL_INTERVAL: Duration = Duration::from_secs(60);

/// `POST /api/v1/me/feed-sources/{id}/poll` – pulls the pending poll job of
/// an `active` source forward to now, or creates one when none exists; a
/// claimed job is not disturbed (§5.15.6). Answers `202` with the source.
/// Any other source state → `409 invalid_state`; at most one manual poll per
/// source and minute (in memory), else `429` with `Retry-After`.
///
/// Spec: §5.15.6, §5.15.4
#[utoipa::path(
    post,
    path = "/api/v1/me/feed-sources/{id}/poll",
    params(("id" = String, Path)),
    responses((status = 202, body = FeedSourceJson), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club_suspended", body = serde_json::Value), (status = 404, description = "not_found", body = serde_json::Value), (status = 409, description = "invalid_state", body = serde_json::Value), (status = 429, description = "rate_limited", body = serde_json::Value))
)]
pub async fn poll_feed_source(
    session: Session,
    data: FedData,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    feeds_enabled(&data)?;
    let club = own_club(&data, &session).await?;
    require_write_club(&club)?;
    let source = own_source(&data, &club, &id).await?;
    if source.status != "active" {
        return Err(ApiError::InvalidState);
    }
    {
        let mut times = data
            .feed_manual_poll_times
            .lock()
            .map_err(|_| ApiError::Internal)?;
        if let Some(last) = times.get(&source.id) {
            let elapsed = last.elapsed();
            if elapsed < MANUAL_POLL_INTERVAL {
                return Err(ApiError::RateLimited(Some(
                    (MANUAL_POLL_INTERVAL - elapsed).as_secs(),
                )));
            }
        }
        times.insert(source.id.clone(), Instant::now());
    }
    let pulled = feed_import::pull_poll_job_forward(&data.db, &source.id, &now_str())
        .await
        .map_err(|_| ApiError::Internal)?;
    if !pulled {
        return Err(ApiError::NotFound);
    }
    let source = own_source(&data, &club, &id).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(source_json(&data, &source).await?),
    )
        .into_response())
}

/// `GET /api/v1/me/feed-items` – paged drafts, newest source update first.
///
/// Spec: §5.15.6, §5.10.1
#[utoipa::path(
    get,
    path = "/api/v1/me/feed-items",
    responses((status = 200, body = Page<FeedItemJson>), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 404, description = "feeds disabled", body = serde_json::Value))
)]
pub async fn list_feed_items(
    session: Session,
    data: FedData,
    Query(query): Query<Vec<(String, String)>>,
) -> ApiResult<Json<Page<FeedItemJson>>> {
    feeds_enabled(&data)?;
    let club = own_club(&data, &session).await?;
    let (page, per_page) = parse_paging(raw_query(&query).as_deref())?;
    let mut source_id: Option<&str> = None;
    let mut status: Option<&str> = None;
    for (key, value) in &query {
        match key.as_str() {
            "source_id" => source_id = Some(value.as_str()),
            "status" => {
                if !matches!(
                    value.as_str(),
                    "pending" | "approved" | "ignored" | "published" | "failed"
                ) {
                    return Err(ApiError::invalid_parameter("status", "invalid_choice"));
                }
                status = Some(value.as_str());
            }
            _ => {}
        }
    }
    let rows = list_items(
        &data.db,
        club.id,
        source_id,
        status,
        i64::from(per_page),
        i64::from((page - 1) * per_page),
    )
    .await
    .map_err(|_| ApiError::Internal)?;
    let total = count_items(&data.db, club.id, source_id, status)
        .await
        .map_err(|_| ApiError::Internal)?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(item_json(row)?);
    }
    Ok(Json(Page {
        items,
        page,
        per_page,
        total: total as u64,
    }))
}

/// Loads one own item or answers `404`.
async fn own_item(data: &FedData, club: &Actor, id: &str) -> ApiResult<FeedItem> {
    get_item(&data.db, club.id, id)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::NotFound)
}

/// `GET /api/v1/me/feed-items/{id}` – one draft.
///
/// Spec: §5.15.6
#[utoipa::path(
    get,
    path = "/api/v1/me/feed-items/{id}",
    params(("id" = String, Path)),
    responses((status = 200, body = FeedItemJson), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 404, description = "not_found", body = serde_json::Value))
)]
pub async fn get_feed_item(
    session: Session,
    data: FedData,
    Path(id): Path<String>,
) -> ApiResult<Json<FeedItemJson>> {
    feeds_enabled(&data)?;
    let club = own_club(&data, &session).await?;
    let item = own_item(&data, &club, &id).await?;
    Ok(Json(item_json(&item)?))
}

/// The review body of `PATCH /api/v1/me/feed-items/{id}` (§5.15.6).
///
/// Spec: §5.15.6
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FeedItemPatchJson {
    reviewed_kind: Option<String>,
    event: Option<EventDraft>,
    note: Option<NoteDraft>,
    decision: String,
    content_hash: Option<String>,
}

/// Parses an `event`/`note` kind string.
fn parse_kind(value: Option<&str>) -> Option<ItemKind> {
    match value {
        Some("event") => Some(ItemKind::Event),
        Some("note") => Some(ItemKind::Note),
        _ => None,
    }
}

/// Validates the resulting draft for its kind (§5.15.5: the same validation
/// the publisher uses). Returns the field issues.
fn validate_draft(
    data: &FedData,
    kind: Option<ItemKind>,
    draft: &StoredDraft,
) -> ApiResult<Vec<FieldIssue>> {
    let issue = |field: &str, code: &str| vec![FieldIssue::new(field, code)];
    match kind {
        Some(ItemKind::Event) => match &draft.event {
            None => Ok(issue("draft", "incomplete_draft")),
            Some(event) => {
                let input = crate::domain::events::EventInput::from(event.clone());
                match validate_create_event(&data.config, &input) {
                    Ok(()) => Ok(Vec::new()),
                    Err(DomainError::Validation { field, code }) => Ok(issue(field, code)),
                    Err(_) => Err(ApiError::Internal),
                }
            }
        },
        Some(ItemKind::Note) => match &draft.note {
            None => Ok(issue("draft", "incomplete_draft")),
            Some(note) => match validate_note_content(&note.content) {
                Ok(()) => Ok(Vec::new()),
                Err(DomainError::Validation { field, code }) => Ok(issue(field, code)),
                Err(_) => Err(ApiError::Internal),
            },
        },
        None => Ok(issue("draft", "incomplete_draft")),
    }
}

/// `PATCH /api/v1/me/feed-items/{id}` – the owner's review (§5.15.6). The
/// owner's `event`/`note` replaces the draft and sets
/// `classification_source = manual`; `approved` requires a complete valid
/// draft, else `422` with the field codes. An optional `content_hash` that
/// no longer matches → `422` with `content_hash: stale_draft`.
///
/// Spec: §5.15.6, §5.15.3, §5.15.5
#[utoipa::path(
    patch,
    path = "/api/v1/me/feed-items/{id}",
    params(("id" = String, Path)),
    request_body = serde_json::Value,
    responses((status = 200, body = FeedItemJson), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club_suspended", body = serde_json::Value), (status = 404, description = "not_found", body = serde_json::Value), (status = 422, description = "validation_failed", body = serde_json::Value))
)]
pub async fn patch_feed_item(
    session: Session,
    data: FedData,
    Path(id): Path<String>,
    req: Request<Body>,
) -> ApiResult<Json<FeedItemJson>> {
    feeds_enabled(&data)?;
    let club = own_club(&data, &session).await?;
    require_write_club(&club)?;
    let item = own_item(&data, &club, &id).await?;
    let patch: FeedItemPatchJson = parse_json(req).await?;
    if let Some(hash) = &patch.content_hash {
        if *hash != item.content_hash {
            return Err(ApiError::validation("content_hash", "stale_draft"));
        }
    }
    if !matches!(patch.decision.as_str(), "pending" | "approved" | "ignored") {
        return Err(ApiError::validation("decision", "invalid_choice"));
    }
    if patch.event.is_some() && patch.note.is_some() {
        return Err(ApiError::validation("event", "conflicting_values"));
    }
    let mut draft = StoredDraft::from_json(&item.payload_json).map_err(|_| ApiError::Internal)?;
    let mut reviewed_kind = item.reviewed_kind.clone();
    let mut classification_source = item.classification_source.clone();
    if let Some(kind) = &patch.reviewed_kind {
        if !matches!(kind.as_str(), "event" | "note") {
            return Err(ApiError::validation("reviewed_kind", "invalid_choice"));
        }
        reviewed_kind = Some(kind.clone());
        classification_source = "manual".to_owned();
    }
    if let Some(event) = patch.event {
        draft.event = Some(event);
        draft.note = None;
        reviewed_kind = Some("event".to_owned());
        classification_source = "manual".to_owned();
    }
    if let Some(note) = patch.note {
        draft.note = Some(note);
        draft.event = None;
        reviewed_kind = Some("note".to_owned());
        classification_source = "manual".to_owned();
    }
    let kind =
        parse_kind(reviewed_kind.as_deref()).or_else(|| parse_kind(Some(&item.suggested_kind)));
    let issues = validate_draft(&data, kind, &draft)?;
    if patch.decision == "approved" && !issues.is_empty() {
        let mut fields = BTreeMap::new();
        for issue in &issues {
            fields.insert(issue.field.clone(), issue.code.clone());
        }
        return Err(ApiError::ValidationFailed(fields));
    }
    let payload_json = serde_json::to_string(&draft).map_err(|_| ApiError::Internal)?;
    let validation_json = serde_json::to_string(&issues).map_err(|_| ApiError::Internal)?;
    let review = ItemReview {
        content_hash: &item.content_hash,
        reviewed_kind: reviewed_kind.as_deref(),
        classification_source: &classification_source,
        payload_json: &payload_json,
        validation_json: &validation_json,
        status: &patch.decision,
        ignore_reason: (patch.decision == "ignored").then_some("owner"),
    };
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(|_| ApiError::Internal)?;
    let updated = feed_import::update_item(&mut tx, club.id, &item.id, &review)
        .await
        .map_err(|_| ApiError::Internal)?;
    if !updated {
        tx.rollback().await.map_err(|_| ApiError::Internal)?;
        return Err(ApiError::validation("content_hash", "stale_draft"));
    }
    tx.commit().await.map_err(|_| ApiError::Internal)?;
    let item = own_item(&data, &club, &id).await?;
    Ok(Json(item_json(&item)?))
}

/// `POST /api/v1/me/feed-items/{id}/publish` – publishes an `approved` item
/// through the same publisher and transaction as the worker (§5.15.5);
/// `201` for a new object, `200` for an update. Any other status →
/// `409 invalid_state`.
///
/// Spec: §5.15.6, §5.15.5
#[utoipa::path(
    post,
    path = "/api/v1/me/feed-items/{id}/publish",
    params(("id" = String, Path)),
    responses((status = 200, body = FeedItemJson), (status = 201, body = FeedItemJson), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club_suspended", body = serde_json::Value), (status = 404, description = "not_found", body = serde_json::Value), (status = 409, description = "invalid_state", body = serde_json::Value), (status = 422, description = "validation_failed", body = serde_json::Value))
)]
pub async fn publish_feed_item(
    session: Session,
    data: FedData,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    feeds_enabled(&data)?;
    let club = own_club(&data, &session).await?;
    require_write_club(&club)?;
    let item = own_item(&data, &club, &id).await?;
    if item.status != "approved" {
        return Err(ApiError::InvalidState);
    }
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(|_| ApiError::Internal)?;
    let outcome = publish_item(&mut tx, &data, &club, &item.id, PublishMode::Manual).await;
    match outcome {
        Ok(PublishOutcome::Created { .. }) => {
            tx.commit().await.map_err(|_| ApiError::Internal)?;
            let item = own_item(&data, &club, &id).await?;
            Ok((StatusCode::CREATED, Json(item_json(&item)?)).into_response())
        }
        Ok(PublishOutcome::Updated { .. }) => {
            tx.commit().await.map_err(|_| ApiError::Internal)?;
            let item = own_item(&data, &club, &id).await?;
            Ok((StatusCode::OK, Json(item_json(&item)?)).into_response())
        }
        Ok(PublishOutcome::FailedValidation) => {
            tx.commit().await.map_err(|_| ApiError::Internal)?;
            let item = own_item(&data, &club, &id).await?;
            let issues: Vec<FieldIssue> =
                serde_json::from_str(&item.validation_json).map_err(|_| ApiError::Internal)?;
            let mut fields = BTreeMap::new();
            for issue in &issues {
                fields.insert(issue.field.clone(), issue.code.clone());
            }
            Err(ApiError::ValidationFailed(fields))
        }
        Ok(PublishOutcome::IgnoredObjectDeleted) => {
            tx.commit().await.map_err(|_| ApiError::Internal)?;
            Err(ApiError::InvalidState)
        }
        Ok(PublishOutcome::Refused) => {
            tx.rollback().await.map_err(|_| ApiError::Internal)?;
            Err(ApiError::InvalidState)
        }
        Err(PublishError::NotFound) => {
            tx.rollback().await.map_err(|_| ApiError::Internal)?;
            Err(ApiError::NotFound)
        }
        Err(PublishError::InvalidState) => {
            tx.rollback().await.map_err(|_| ApiError::Internal)?;
            Err(ApiError::InvalidState)
        }
        Err(PublishError::StaleDraft) => {
            tx.rollback().await.map_err(|_| ApiError::Internal)?;
            Err(ApiError::validation("content_hash", "stale_draft"))
        }
        Err(PublishError::Domain(err)) => {
            tx.rollback().await.map_err(|_| ApiError::Internal)?;
            Err(map_domain(err, &club))
        }
        Err(PublishError::Internal(_)) => {
            tx.rollback().await.map_err(|_| ApiError::Internal)?;
            Err(ApiError::Internal)
        }
    }
}
