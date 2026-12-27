//! Admin endpoints under `/api/v1/admin/*` (§5.10.3, issue #30): stats,
//! clubs, approve/reject of registrations (§5.11.1, #26), domain blocks,
//! hosts, the audit log and the pending mails (`GET /admin/mail`). The
//! endpoints whose features do not exist yet – reports/resolve (#29) –
//! are not routed (§5.10.3).
//!
//! The [`AdminSession`] guard implements AC-23: without a session →
//! `401 unauthenticated`, a club session → `403 forbidden` on every admin
//! route. Admins have no actor; `/api/v1/me/…` keeps rejecting their
//! sessions (§5.10.3). State-changing requests pass the CSRF check and all
//! responses carry `Cache-Control: no-store` (both applied by the
//! `/api/v1` layers, §5.10.2). Every admin action goes through the domain
//! functions of `domain::moderation` and writes one `audit_log` entry
//! (§5.11.5, AC-28).
//!
//! Spec: §5.10.2, §5.10.3, §5.10.5, §5.10.6, §5.11.5, §5.8 AC-23, AC-28

use crate::api::auth::Session;
use crate::api::me::{club_own, ClubOwn};
use crate::api::public::{Address, Location};
use crate::api::{parse_json, parse_paging, ApiError, ApiResult, Page};
use crate::db::accounts::find_account_by_id;
use crate::db::audit;
use crate::db::blocks::{self, DomainBlockRow};
use crate::db::hosts::HostHealth;
use crate::db::models::{Account, Actor, PendingMail};
use crate::domain::error::DomainError;
use crate::domain::moderation::{self, ModerationActor};
use crate::federation::FedData;
use axum::body::Body;
use axum::extract::{FromRequestParts, Path, Query};
use axum::http::request;
use axum::http::{header, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};

/// The admin session (§5.10.3, AC-23): a session whose account has
/// `is_admin`. Delegates the cookie, expiry and idle checks to [`Session`]
/// (§5.11.2: admins 2 h idle, 12 h absolute): no session → `401
/// unauthenticated`, a club session → `403 forbidden`.
///
/// Spec: §5.10.3, §5.11.2, §5.8 AC-23
pub struct AdminSession {
    pub account: Account,
}

#[async_trait::async_trait]
impl<S> FromRequestParts<S> for AdminSession
where
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let session = Session::from_request_parts(parts, _state).await?;
        if !session.account.is_admin {
            return Err(ApiError::Forbidden);
        }
        Ok(AdminSession {
            account: session.account,
        })
    }
}

/// Maps a domain error to the §5.10.6 API error.
///
/// Spec: §5.10.6
fn map_domain(err: DomainError) -> ApiError {
    match err {
        DomainError::Validation { field, code } => ApiError::validation(field, code),
        DomainError::InvalidState => ApiError::InvalidState,
        DomainError::ReplyNotAllowed => ApiError::ReplyNotAllowed,
        DomainError::NotFound => ApiError::NotFound,
        DomainError::Gone => ApiError::Gone,
        DomainError::Forbidden => ApiError::Forbidden,
        DomainError::Internal(_) => ApiError::Internal,
    }
}

/// Parses `{id}` = `actor.id` (§5.10.3); non-numeric → `400
/// invalid_parameter`.
///
/// Spec: §5.10.3
fn parse_id(id: &str) -> ApiResult<i64> {
    id.parse::<i64>()
        .map_err(|_| ApiError::invalid_parameter("id", "must be an integer"))
}

/// Loads a club (kind `group`) by `actor.id` regardless of status (§5.10.3:
/// the admin sees every status); unknown id → `404`.
///
/// Spec: §5.10.3
async fn club_by_id(data: &FedData, id: i64) -> ApiResult<Actor> {
    sqlx::query_as::<_, Actor>("SELECT * FROM actor WHERE id = ? AND kind = 'group'")
        .bind(id)
        .fetch_optional(&data.db)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::NotFound)
}

/// `AdminStats` (§5.10.5).
///
/// Spec: §5.10.5
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct AdminStats {
    pub pending_clubs: i64,
    /// `0` until reports exist (§5.11.5, issue #29; the `report` table is
    /// created with the report form).
    pub open_reports: i64,
    /// `host_health` rows with `consecutive_failures > 0` (§5.10.5).
    pub failing_hosts: i64,
}

/// `GET /api/v1/admin/stats` – pending clubs, open reports, failing hosts
/// (§5.10.3, §5.10.5). `open_reports` is `0` until reports exist (#29).
///
/// Spec: §5.10.3, §5.10.5
#[utoipa::path(
    get,
    path = "/api/v1/admin/stats",
    responses((status = 200, body = AdminStats), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club session", body = serde_json::Value))
)]
pub async fn stats(_admin: AdminSession, data: FedData) -> ApiResult<Json<AdminStats>> {
    let pending_clubs = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM actor WHERE kind = 'group' AND status = 'pending'",
    )
    .fetch_one(&data.db)
    .await
    .map_err(|_| ApiError::Internal)?;
    let failing_hosts = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM host_health WHERE consecutive_failures > 0",
    )
    .fetch_one(&data.db)
    .await
    .map_err(|_| ApiError::Internal)?;
    Ok(Json(AdminStats {
        pending_clubs,
        open_reports: 0, // the report table follows with the report form (#29)
        failing_hosts,
    }))
}

/// `AdminClub` (§5.10.5) = `ClubOwn` plus `id`, account and declaration
/// fields and the `flags` of §5.11.1.
///
/// Spec: §5.10.5
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct AdminClub {
    pub id: i64,
    pub slug: String,
    pub handle: String,
    pub name: String,
    pub ap_id: String,
    pub url: String,
    pub summary: String,
    pub summary_html: String,
    pub category: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legal_form: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub register_nr: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub register_court: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
    pub address: Address,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    pub follower_count: i64,
    pub upcoming_event_count: i64,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_reason: Option<String>,
    pub discoverable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<String>,
    pub created_at: String,
    /// `null` for deleted clubs (their account is purged, §5.11.5).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email_verified_at: Option<String>,
    pub declaration: String,
    pub declaration_version: String,
    pub terms_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub declared_at: Option<String>,
    pub flags: Vec<String>,
}

/// The `flags` of [`AdminClub`] (§5.10.5): the warnings of §5.11.1 that were
/// not refused at registration, only flagged – postal code outside
/// `[instance] postal_code_pattern` and coordinates outside
/// `[instance] bbox` (both checked only when configured, §5.11.6, §5.14).
///
/// Spec: §5.10.5, §5.11.1, §5.11.6
pub(crate) fn club_flags(config: &crate::config::Config, club: &Actor) -> Vec<String> {
    let mut flags = Vec::new();
    if let Some(postal_code) = &club.postal_code {
        if let Some(re) = config.postal_code_regex() {
            if !re.is_match(postal_code) {
                flags.push("postal_code_outside_region".to_owned());
            }
        }
    }
    if let (Some(lat), Some(lon)) = (club.lat, club.lon) {
        if let Some([min_lon, min_lat, max_lon, max_lat]) = config.instance.bbox {
            if !(min_lon..=max_lon).contains(&lon) || !(min_lat..=max_lat).contains(&lat) {
                flags.push("location_outside_region".to_owned());
            }
        }
    }
    flags
}

/// Builds `AdminClub` from the row (§5.10.5): `ClubOwn` plus the account of
/// the club (email, verification, declaration) and the flags.
///
/// Spec: §5.10.5
async fn admin_club(data: &FedData, club: &Actor) -> ApiResult<AdminClub> {
    let ClubOwn {
        slug,
        handle,
        name,
        ap_id,
        url,
        summary,
        summary_html,
        category,
        legal_form,
        register_nr,
        register_court,
        website,
        address,
        location,
        follower_count,
        upcoming_event_count,
        status,
        status_reason,
        discoverable,
        approved_at,
        created_at,
    } = club_own(data, club).await?;
    let account: Option<Account> =
        sqlx::query_as::<_, Account>("SELECT * FROM account WHERE actor_id = ?")
            .bind(club.id)
            .fetch_optional(&data.db)
            .await
            .map_err(|_| ApiError::Internal)?;
    let (email, email_verified_at, declaration, declaration_version, terms_version, declared_at) =
        match &account {
            Some(account) => (
                Some(account.email.clone()),
                account.email_verified_at.clone(),
                account.declaration.clone(),
                account.declaration_version.clone(),
                account.terms_version.clone(),
                account.declared_at.clone(),
            ),
            None => (
                None,
                None,
                String::new(),
                String::new(),
                String::new(),
                None,
            ),
        };
    Ok(AdminClub {
        id: club.id,
        slug,
        handle,
        name,
        ap_id,
        url,
        summary,
        summary_html,
        category,
        legal_form,
        register_nr,
        register_court,
        website,
        address,
        location,
        follower_count,
        upcoming_event_count,
        status,
        status_reason,
        discoverable,
        approved_at,
        created_at,
        email,
        email_verified_at,
        declaration,
        declaration_version,
        terms_version,
        declared_at,
        flags: club_flags(&data.config, club),
    })
}

/// `GET /api/v1/admin/clubs?status=` – clubs by status (§5.10.3): `status`
/// one of `pending`, `active`, `suspended`, `rejected`, `deleted`, absent =
/// all; newest first (`created_at` desc, then `id` desc); paging per
/// §5.10.1.
///
/// Spec: §5.10.3, §5.10.1
#[utoipa::path(
    get,
    path = "/api/v1/admin/clubs",
    params(("status" = Option<String>, Query, description = "pending, active, suspended, rejected, deleted; absent = all"), ("page" = Option<u32>, Query), ("per_page" = Option<u32>, Query)),
    responses((status = 200, body = Page<AdminClub>), (status = 400, description = "invalid status", body = serde_json::Value), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club session", body = serde_json::Value))
)]
pub async fn clubs(
    _admin: AdminSession,
    data: FedData,
    Query(uri_query): Query<Vec<(String, String)>>,
) -> ApiResult<Json<Page<AdminClub>>> {
    let raw = query_string(&uri_query);
    let (page, per_page) = parse_paging(raw.as_deref())?;
    let status = uri_query
        .iter()
        .find(|(k, _)| k == "status")
        .map(|(_, v)| v.clone());
    if let Some(status) = &status {
        if !matches!(
            status.as_str(),
            "pending" | "active" | "suspended" | "rejected" | "deleted"
        ) {
            return Err(ApiError::invalid_parameter("status", "invalid_choice"));
        }
    }
    let (total, rows): (i64, Vec<Actor>) = match &status {
        Some(status) => {
            let total = sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM actor WHERE kind = 'group' AND status = ?",
            )
            .bind(status)
            .fetch_one(&data.db)
            .await
            .map_err(|_| ApiError::Internal)?;
            let rows = sqlx::query_as::<_, Actor>(
                "SELECT * FROM actor WHERE kind = 'group' AND status = ?
                 ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?",
            )
            .bind(status)
            .bind(per_page as i64)
            .bind(((page - 1) * per_page) as i64)
            .fetch_all(&data.db)
            .await
            .map_err(|_| ApiError::Internal)?;
            (total, rows)
        }
        None => {
            let total =
                sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM actor WHERE kind = 'group'")
                    .fetch_one(&data.db)
                    .await
                    .map_err(|_| ApiError::Internal)?;
            let rows = sqlx::query_as::<_, Actor>(
                "SELECT * FROM actor WHERE kind = 'group'
                 ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?",
            )
            .bind(per_page as i64)
            .bind(((page - 1) * per_page) as i64)
            .fetch_all(&data.db)
            .await
            .map_err(|_| ApiError::Internal)?;
            (total, rows)
        }
    };
    let mut items = Vec::with_capacity(rows.len());
    for club in &rows {
        items.push(admin_club(&data, club).await?);
    }
    Ok(Json(Page {
        items,
        page,
        per_page,
        total: total as u64,
    }))
}

/// Rebuilds the raw query string from parsed pairs (for `parse_paging`).
fn query_string(uri_query: &[(String, String)]) -> Option<String> {
    let raw = uri_query
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    if raw.is_empty() {
        None
    } else {
        Some(raw)
    }
}

/// `GET /api/v1/admin/clubs/{id}` – club detail, `{id}` = `actor.id`,
/// any status (§5.10.3); unknown id → `404`.
///
/// Spec: §5.10.3, §5.10.5
#[utoipa::path(
    get,
    path = "/api/v1/admin/clubs/{id}",
    params(("id" = String, Path, description = "actor.id")),
    responses((status = 200, body = AdminClub), (status = 404, description = "not found", body = serde_json::Value), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club session", body = serde_json::Value))
)]
pub async fn club_detail(
    _admin: AdminSession,
    data: FedData,
    Path(id): Path<String>,
) -> ApiResult<Json<AdminClub>> {
    let club = club_by_id(&data, parse_id(&id)?).await?;
    Ok(Json(admin_club(&data, &club).await?))
}

/// Body of `POST /api/v1/admin/clubs/{id}/suspend` (§5.10.5): `{reason}`,
/// required, max 1000.
///
/// Spec: §5.10.5
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReasonInput {
    reason: Option<String>,
}

/// Validates the `reason` of an admin action (§5.10.5): required, max 1000
/// characters → `422` with `fields.reason`.
///
/// Spec: §5.10.5, §5.10.6
fn validate_reason(reason: Option<String>) -> ApiResult<String> {
    let reason = reason
        .filter(|r| !r.trim().is_empty())
        .ok_or_else(|| ApiError::validation("reason", "required"))?;
    if reason.chars().count() > 1000 {
        return Err(ApiError::validation("reason", "too_long"));
    }
    Ok(reason)
}

/// The acting admin as a `ModerationActor` (§5.11.5: the audit entry names
/// the account).
///
/// Spec: §5.11.5
fn actor_of(admin: &AdminSession) -> Option<ModerationActor> {
    Some(ModerationActor {
        account_id: admin.account.id,
    })
}

/// `POST /api/v1/admin/clubs/{id}/approve` – no body (§5.10.5); via
/// `domain::moderation` (§5.11.1 step 3: `pending` → `active` with
/// `approved_at`, M-03 to the club, audit entry). `409 invalid_state`
/// outside the state machine, `404` unknown id.
///
/// Spec: §5.10.3, §5.10.5, §5.11.1, §5.11.7, §5.8 AC-19
#[utoipa::path(
    post,
    path = "/api/v1/admin/clubs/{id}/approve",
    params(("id" = String, Path, description = "actor.id")),
    responses((status = 200, body = AdminClub), (status = 404, description = "not found", body = serde_json::Value), (status = 409, description = "invalid state", body = serde_json::Value))
)]
pub async fn approve_club(
    admin: AdminSession,
    data: FedData,
    Path(id): Path<String>,
) -> ApiResult<Json<AdminClub>> {
    let club = club_by_id(&data, parse_id(&id)?).await?;
    let updated = moderation::approve_club(&data, &club.slug, actor_of(&admin))
        .await
        .map_err(map_domain)?;
    Ok(Json(admin_club(&data, &updated).await?))
}

/// `POST /api/v1/admin/clubs/{id}/reject` – `{reason}` required, max 1000
/// (§5.10.5); via `domain::moderation` (§5.11.1 step 4: `pending` →
/// `rejected`, M-04 with the reason, data purged, slug released after 30
/// days, audit entry).
///
/// Spec: §5.10.3, §5.10.5, §5.11.1, §5.11.7, §5.8 AC-19
#[utoipa::path(
    post,
    path = "/api/v1/admin/clubs/{id}/reject",
    params(("id" = String, Path, description = "actor.id")),
    request_body = serde_json::Value,
    responses((status = 200, body = AdminClub), (status = 404, description = "not found", body = serde_json::Value), (status = 409, description = "invalid state", body = serde_json::Value), (status = 422, description = "reason required/too long", body = serde_json::Value))
)]
pub async fn reject_club(
    admin: AdminSession,
    data: FedData,
    Path(id): Path<String>,
    req: Request<Body>,
) -> ApiResult<Json<AdminClub>> {
    let club = club_by_id(&data, parse_id(&id)?).await?;
    let input: ReasonInput = parse_json(req).await?;
    let reason = validate_reason(input.reason)?;
    moderation::reject_club(&data, &club.slug, &reason, actor_of(&admin))
        .await
        .map_err(map_domain)?;
    let updated = club_by_id(&data, club.id).await?;
    Ok(Json(admin_club(&data, &updated).await?))
}

/// `POST /api/v1/admin/clubs/{id}/suspend` – via `domain::moderation`
/// (§5.11.5: `active` → `suspended`, reason in `status_reason`, audit
/// entry). `409 invalid_state` outside the state machine, `404` unknown id.
///
/// Spec: §5.10.3, §5.10.5, §5.11.5
#[utoipa::path(
    post,
    path = "/api/v1/admin/clubs/{id}/suspend",
    params(("id" = String, Path, description = "actor.id")),
    request_body = serde_json::Value,
    responses((status = 200, body = AdminClub), (status = 404, description = "not found", body = serde_json::Value), (status = 409, description = "invalid state", body = serde_json::Value), (status = 422, description = "reason required/too long", body = serde_json::Value))
)]
pub async fn suspend_club(
    admin: AdminSession,
    data: FedData,
    Path(id): Path<String>,
    req: Request<Body>,
) -> ApiResult<Json<AdminClub>> {
    let club = club_by_id(&data, parse_id(&id)?).await?;
    let input: ReasonInput = parse_json(req).await?;
    let reason = validate_reason(input.reason)?;
    let updated = moderation::suspend_club(&data, &club.slug, &reason, actor_of(&admin))
        .await
        .map_err(map_domain)?;
    Ok(Json(admin_club(&data, &updated).await?))
}

/// `POST /api/v1/admin/clubs/{id}/unsuspend` – no body (§5.10.5); via
/// `domain::moderation` (`suspended` → `active`, audit entry).
///
/// Spec: §5.10.3, §5.10.5, §5.11.5
#[utoipa::path(
    post,
    path = "/api/v1/admin/clubs/{id}/unsuspend",
    params(("id" = String, Path, description = "actor.id")),
    responses((status = 200, body = AdminClub), (status = 404, description = "not found", body = serde_json::Value), (status = 409, description = "invalid state", body = serde_json::Value))
)]
pub async fn unsuspend_club(
    admin: AdminSession,
    data: FedData,
    Path(id): Path<String>,
) -> ApiResult<Json<AdminClub>> {
    let club = club_by_id(&data, parse_id(&id)?).await?;
    let updated = moderation::unsuspend_club(&data, &club.slug, actor_of(&admin))
        .await
        .map_err(map_domain)?;
    Ok(Json(admin_club(&data, &updated).await?))
}

/// `DELETE /api/v1/admin/clubs/{id}` – club deletion, no body (§5.10.3,
/// §5.10.5): `Delete{Group}`, purge, slug reserved (§5.11.5), audit entry.
///
/// Spec: §5.10.3, §5.10.5, §5.11.5
#[utoipa::path(
    delete,
    path = "/api/v1/admin/clubs/{id}",
    params(("id" = String, Path, description = "actor.id")),
    responses((status = 204, description = "deleted"), (status = 404, description = "not found", body = serde_json::Value), (status = 409, description = "invalid state", body = serde_json::Value))
)]
pub async fn delete_club(
    admin: AdminSession,
    data: FedData,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let club = club_by_id(&data, parse_id(&id)?).await?;
    moderation::delete_club(&data, &club.slug, actor_of(&admin))
        .await
        .map_err(map_domain)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DomainBlock` view (§5.10.5): `created_by` shows the email of the
/// creating account (the column stores the account id as text; CLI entries
/// show `cli`).
///
/// Spec: §5.10.5
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct DomainBlockView {
    pub domain: String,
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_note: Option<String>,
    pub created_at: String,
    pub created_by: Option<String>,
}

/// Builds the `DomainBlock` view (§5.10.5): `created_by` resolves a stored
/// account id to the account email (`null` when the account was deleted);
/// other values (`cli`) are shown as stored.
///
/// Spec: §5.10.5
async fn block_view(data: &FedData, row: DomainBlockRow) -> ApiResult<DomainBlockView> {
    let created_by = match row.created_by.as_deref() {
        Some("cli") => Some("cli".to_owned()),
        Some(stored) => match stored.parse::<i64>() {
            Ok(account_id) => find_account_by_id(&data.db, account_id)
                .await
                .map_err(|_| ApiError::Internal)?
                .map(|account| account.email),
            Err(_) => Some(stored.to_owned()),
        },
        None => None,
    };
    Ok(DomainBlockView {
        domain: row.domain,
        reason: row.reason,
        public_note: row.public_note,
        created_at: row.created_at,
        created_by,
    })
}

/// `GET /api/v1/admin/domain-blocks` – all blocked domains, sorted by
/// domain, paged (§5.10.3).
///
/// Spec: §5.10.3, §5.10.1
#[utoipa::path(
    get,
    path = "/api/v1/admin/domain-blocks",
    params(("page" = Option<u32>, Query), ("per_page" = Option<u32>, Query)),
    responses((status = 200, body = Page<DomainBlockView>), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club session", body = serde_json::Value))
)]
pub async fn domain_blocks(
    _admin: AdminSession,
    data: FedData,
    Query(uri_query): Query<Vec<(String, String)>>,
) -> ApiResult<Json<Page<DomainBlockView>>> {
    let (page, per_page) = parse_paging(query_string(&uri_query).as_deref())?;
    let rows = blocks::list(&data.db)
        .await
        .map_err(|_| ApiError::Internal)?;
    let total = rows.len() as u64;
    let mut items = Vec::new();
    for row in rows
        .into_iter()
        .skip(((page - 1) * per_page) as usize)
        .take(per_page as usize)
    {
        items.push(block_view(&data, row).await?);
    }
    Ok(Json(Page {
        items,
        page,
        per_page,
        total,
    }))
}

/// Body of `POST /api/v1/admin/domain-blocks` (§5.10.5): `domain` (plain
/// host name, lowercased, validated like the CLI), `reason` (required,
/// max 1000), `public_note?`.
///
/// Spec: §5.10.5
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DomainBlockInput {
    domain: Option<String>,
    reason: Option<String>,
    public_note: Option<String>,
}

/// `POST /api/v1/admin/domain-blocks` – blocks a domain via
/// `domain::moderation` (§5.11.5: inbound `403`, pending jobs failed,
/// followers and inbox items removed, audit entry); `created_by` = the
/// admin (§5.10.5). Already blocked → `409 invalid_state`.
///
/// Spec: §5.10.3, §5.10.5, §5.11.5
#[utoipa::path(
    post,
    path = "/api/v1/admin/domain-blocks",
    request_body = serde_json::Value,
    responses((status = 201, body = DomainBlockView), (status = 409, description = "already blocked", body = serde_json::Value), (status = 422, description = "validation", body = serde_json::Value))
)]
pub async fn create_domain_block(
    admin: AdminSession,
    data: FedData,
    req: Request<Body>,
) -> ApiResult<Response> {
    let input: DomainBlockInput = parse_json(req).await?;
    let domain = input
        .domain
        .filter(|d| !d.trim().is_empty())
        .ok_or_else(|| ApiError::validation("domain", "required"))?;
    let domain = moderation::normalize_domain(&domain).map_err(map_domain)?;
    let reason = validate_reason(input.reason)?;
    moderation::block_domain(
        &data,
        &domain,
        &reason,
        input.public_note.as_deref(),
        actor_of(&admin),
    )
    .await
    .map_err(map_domain)?;
    let row = blocks::find_domain_block(&data.db, &domain)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::Internal)?;
    let body = block_view(&data, row).await?;
    let mut response = (StatusCode::CREATED, Json(body)).into_response();
    let location = format!("/api/v1/admin/domain-blocks/{domain}");
    if let Ok(value) = axum::http::HeaderValue::from_str(&location) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    Ok(response)
}

/// `DELETE /api/v1/admin/domain-blocks/{domain}` – removes the block, no
/// body (§5.10.3, §5.11.5: unblocking restores nothing); audit entry;
/// unknown domain → `404`.
///
/// Spec: §5.10.3, §5.10.5, §5.11.5
#[utoipa::path(
    delete,
    path = "/api/v1/admin/domain-blocks/{domain}",
    params(("domain" = String, Path)),
    responses((status = 204, description = "unblocked"), (status = 404, description = "not found", body = serde_json::Value), (status = 422, description = "not a plain host name", body = serde_json::Value))
)]
pub async fn delete_domain_block(
    admin: AdminSession,
    data: FedData,
    Path(domain): Path<String>,
) -> ApiResult<StatusCode> {
    moderation::unblock_domain(&data, &domain, actor_of(&admin))
        .await
        .map_err(map_domain)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `HostHealth` view (§5.10.5): all `host_health` columns plus
/// `pending_jobs` (count of `delivery_job` rows with `status = 'pending'`
/// for the host).
///
/// Spec: §5.10.5
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct HostHealthView {
    pub domain: String,
    pub consecutive_failures: i64,
    pub probe_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_failure_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_success_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_probe_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable_since: Option<String>,
    pub pending_jobs: i64,
}

/// `GET /api/v1/admin/hosts` – `host_health` entries sorted by domain,
/// paged, with `pending_jobs` (§5.10.3, §5.10.5).
///
/// Spec: §5.10.3, §5.10.5
#[utoipa::path(
    get,
    path = "/api/v1/admin/hosts",
    params(("page" = Option<u32>, Query), ("per_page" = Option<u32>, Query)),
    responses((status = 200, body = Page<HostHealthView>), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club session", body = serde_json::Value))
)]
pub async fn hosts(
    _admin: AdminSession,
    data: FedData,
    Query(uri_query): Query<Vec<(String, String)>>,
) -> ApiResult<Json<Page<HostHealthView>>> {
    let (page, per_page) = parse_paging(query_string(&uri_query).as_deref())?;
    let rows: Vec<HostHealth> = sqlx::query_as("SELECT * FROM host_health ORDER BY domain")
        .fetch_all(&data.db)
        .await
        .map_err(|_| ApiError::Internal)?;
    let total = rows.len() as u64;
    let mut items = Vec::new();
    for host in rows
        .into_iter()
        .skip(((page - 1) * per_page) as usize)
        .take(per_page as usize)
    {
        let pending_jobs = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM delivery_job WHERE host = ? AND status = 'pending'",
        )
        .bind(&host.domain)
        .fetch_one(&data.db)
        .await
        .map_err(|_| ApiError::Internal)?;
        items.push(HostHealthView {
            domain: host.domain,
            consecutive_failures: host.consecutive_failures,
            probe_count: host.probe_count,
            first_failure_at: host.first_failure_at,
            last_success_at: host.last_success_at,
            next_probe_at: host.next_probe_at,
            unavailable_since: host.unavailable_since,
            pending_jobs,
        });
    }
    Ok(Json(Page {
        items,
        page,
        per_page,
        total,
    }))
}

/// `AuditEntry` view (§5.10.5): the entry with the account email resolved
/// (`null` when the account was deleted, §5.3).
///
/// Spec: §5.10.5, §5.3
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct AuditEntry {
    pub id: i64,
    pub at: String,
    pub account_email: Option<String>,
    pub action: String,
    pub target: Option<String>,
    pub detail: String,
}

/// `GET /api/v1/admin/audit-log` – read-only, newest first, paged
/// (§5.10.3).
///
/// Spec: §5.10.3, §5.10.5
#[utoipa::path(
    get,
    path = "/api/v1/admin/audit-log",
    params(("page" = Option<u32>, Query), ("per_page" = Option<u32>, Query)),
    responses((status = 200, body = Page<AuditEntry>), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club session", body = serde_json::Value))
)]
pub async fn audit_log(
    _admin: AdminSession,
    data: FedData,
    Query(uri_query): Query<Vec<(String, String)>>,
) -> ApiResult<Json<Page<AuditEntry>>> {
    let (page, per_page) = parse_paging(query_string(&uri_query).as_deref())?;
    let total = audit::count(&data.db)
        .await
        .map_err(|_| ApiError::Internal)?;
    let rows = audit::list_page(&data.db, per_page as i64, ((page - 1) * per_page) as i64)
        .await
        .map_err(|_| ApiError::Internal)?;
    let items = rows
        .into_iter()
        .map(|row| AuditEntry {
            id: row.id,
            at: row.at,
            account_email: row.account_email,
            action: row.action,
            target: row.target,
            detail: row.detail,
        })
        .collect();
    Ok(Json(Page {
        items,
        page,
        per_page,
        total: total as u64,
    }))
}

/// `PendingMail` view (§5.10.5): the `pending_mail` row without `kind`.
///
/// Spec: §5.10.5, §5.3
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct PendingMailView {
    pub id: i64,
    pub to_address: String,
    pub subject: String,
    pub body: String,
    pub created_at: String,
}

/// `GET /api/v1/admin/mail` – `pending_mail` (no SMTP or failed sends,
/// §5.11.7), newest first, paged (§5.10.3, issue #30).
///
/// Spec: §5.10.3, §5.10.5, §5.11.1, §5.11.7
#[utoipa::path(
    get,
    path = "/api/v1/admin/mail",
    params(("page" = Option<u32>, Query), ("per_page" = Option<u32>, Query)),
    responses((status = 200, body = Page<PendingMailView>), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club session", body = serde_json::Value))
)]
pub async fn mail(
    _admin: AdminSession,
    data: FedData,
    Query(uri_query): Query<Vec<(String, String)>>,
) -> ApiResult<Json<Page<PendingMailView>>> {
    let (page, per_page) = parse_paging(query_string(&uri_query).as_deref())?;
    let total = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM pending_mail")
        .fetch_one(&data.db)
        .await
        .map_err(|_| ApiError::Internal)?;
    let rows: Vec<PendingMail> = sqlx::query_as(
        "SELECT * FROM pending_mail ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?",
    )
    .bind(per_page as i64)
    .bind(((page - 1) * per_page) as i64)
    .fetch_all(&data.db)
    .await
    .map_err(|_| ApiError::Internal)?;
    let items = rows
        .into_iter()
        .map(|row| PendingMailView {
            id: row.id,
            to_address: row.to_address,
            subject: row.subject,
            body: row.body,
            created_at: row.created_at,
        })
        .collect();
    Ok(Json(Page {
        items,
        page,
        per_page,
        total: total as u64,
    }))
}
