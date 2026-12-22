//! Club endpoints under `/api/v1/me/*` (§5.10.3): profile `GET`/`PATCH`,
//! events `GET`/`POST`/`PATCH`/`DELETE`/`cancel`, announcements, password
//! change and the data export. They call the domain functions of P2/P3 – the
//! API does not duplicate their logic. Objects of other clubs answer `404`;
//! a suspended club is read-only (`403 club_suspended` on writes,
//! §5.10.3/§5.11.5); pending/rejected clubs cannot create (`403 forbidden`).
//!
//! Spec: §5.10.1, §5.10.3, §5.10.5, §5.10.6, §5.11.2, §5.11.3, §5.13.2

use crate::api::auth::{club_of_session, Session};
use crate::api::public::{
    club_public, event_public, note_public, Address, ClubRef, EventLocation, Location,
};
use crate::api::{parse_json, parse_paging, ApiError, ApiResult, Page};
use crate::db::accounts::{
    find_account_by_email, hash_password, set_password_in_tx, validate_password, verify_password,
};
use crate::db::actors::count_followers;
use crate::db::events::find_event_by_uuid;
use crate::db::models::{Actor, Event, Note};
use crate::domain::club::{update_club_profile, AddressPatch, ClubPatch, LocationPatch};
use crate::domain::error::DomainError;
use crate::domain::events::{cancel_event, create_event, delete_event, update_event, EventInput};
use crate::domain::notes::{create_note, delete_note, reply_to_inbox_item, update_note};
use crate::federation::FedData;
use axum::body::Body;
use axum::extract::{Path, Query};
use axum::http::{header, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Minimum interval between two data exports of one account: 1 h
/// (§5.10.3: at most once per hour).
///
/// Spec: §5.10.3, §5.13.2
const EXPORT_INTERVAL: Duration = Duration::from_secs(3600);

/// Maps a domain error to the §5.10.6 API error; `Forbidden` becomes
/// `club_suspended` when the own club is suspended (§5.10.3, §5.11.5).
///
/// Spec: §5.10.6, §5.11.3, §5.11.5
fn map_domain(err: DomainError, club: &Actor) -> ApiError {
    match err {
        DomainError::Validation { field, code } => ApiError::ValidationFailed({
            let mut fields = BTreeMap::new();
            fields.insert(field.to_owned(), code.to_owned());
            fields
        }),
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

/// `ClubOwn` (§5.10.5) = `ClubPublic` plus `summary` (plain-text source),
/// `status`, `status_reason?`, `discoverable`, `approved_at?`.
///
/// Spec: §5.10.5
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ClubOwn {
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
}

/// Builds `ClubOwn` from the row (§5.10.5).
///
/// Spec: §5.10.5
pub async fn club_own(data: &FedData, club: &Actor) -> ApiResult<ClubOwn> {
    let followers = count_followers(&data.db, club.id)
        .await
        .map_err(|_| ApiError::Internal)?;
    let now = crate::feeds::rfc3339_now()
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let upcoming_map = crate::db::feeds::count_upcoming_events_by_club(&data.db, &now)
        .await
        .map_err(|_| ApiError::Internal)?
        .into_iter()
        .collect::<std::collections::HashMap<i64, i64>>();
    let upcoming = *upcoming_map.get(&club.id).unwrap_or(&0);
    let public = club_public(club, &data.config, followers, upcoming);
    Ok(ClubOwn {
        slug: public.slug,
        handle: public.handle,
        name: public.name,
        ap_id: public.ap_id,
        url: public.url,
        summary: club.summary.clone(),
        summary_html: public.summary_html,
        category: public.category,
        legal_form: public.legal_form,
        register_nr: public.register_nr,
        register_court: public.register_court,
        website: public.website,
        address: public.address,
        location: public.location,
        follower_count: public.follower_count,
        upcoming_event_count: public.upcoming_event_count,
        status: club.status.clone(),
        status_reason: club.status_reason.clone(),
        discoverable: club.discoverable,
        approved_at: club.approved_at.clone(),
        created_at: public.created_at,
    })
}

/// `EventOwn` (§5.10.5) = `EventPublic` plus `description` (plain text),
/// `sequence`, `deleted?`.
///
/// Spec: §5.10.5
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct EventOwn {
    pub uuid: String,
    pub ap_id: String,
    pub url: String,
    pub club: ClubRef,
    pub name: String,
    pub description: String,
    pub description_html: String,
    pub category: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category_own: Option<String>,
    pub all_day: bool,
    pub start: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    pub start_local: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_local: Option<String>,
    pub timezone: String,
    pub status: String,
    pub location: EventLocation,
    pub published: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
    pub sequence: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted: Option<String>,
    pub likes_count: i64,
    pub announces_count: i64,
}

/// Builds `EventOwn` from the row (§5.10.5).
///
/// Spec: §5.10.5
pub fn event_own(event: &Event, club: &Actor, data: &FedData) -> ApiResult<EventOwn> {
    let public = event_public(event, club, &data.config)?;
    Ok(EventOwn {
        uuid: public.uuid,
        ap_id: public.ap_id,
        url: public.url,
        club: public.club,
        name: public.name,
        description: event.content.clone(),
        description_html: public.description_html,
        category: public.category,
        category_own: public.category_own,
        all_day: public.all_day,
        start: public.start,
        end: public.end,
        start_local: public.start_local,
        end_local: public.end_local,
        timezone: public.timezone,
        status: public.status,
        location: public.location,
        published: public.published,
        updated: public.updated,
        sequence: event.sequence,
        deleted: event.deleted.clone(),
        likes_count: public.likes_count,
        announces_count: public.announces_count,
    })
}

/// `NoteOwn` (§5.10.5) = `NotePublic` plus `content` (plain text).
///
/// Spec: §5.10.5
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct NoteOwn {
    pub uuid: String,
    pub ap_id: String,
    pub url: String,
    pub club: ClubRef,
    pub content: String,
    pub content_html: String,
    pub published: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
    pub sequence: i64,
    pub likes_count: i64,
    pub announces_count: i64,
    /// The remote object this note answers; only for replies to inbox items.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to_id: Option<String>,
}

/// Builds `NoteOwn` (§5.10.5).
///
/// Spec: §5.10.5
pub fn note_own(note: &Note, club: &Actor, data: &FedData) -> NoteOwn {
    let public = note_public(note, club, &data.config);
    NoteOwn {
        uuid: public.uuid,
        ap_id: public.ap_id,
        url: public.url,
        club: public.club,
        content: note.content.clone(),
        content_html: public.content_html,
        published: public.published,
        updated: public.updated,
        sequence: note.sequence,
        likes_count: public.likes_count,
        announces_count: public.announces_count,
        in_reply_to_id: public.in_reply_to_id,
    }
}

/// Loads the own club of the session; admins get `403` on club endpoints
/// (handled by [`club_of_session`]).
///
/// Spec: §5.10.3
async fn own_club(data: &FedData, session: &Session) -> ApiResult<Actor> {
    club_of_session(data, session).await
}

/// `GET /api/v1/me/club` – the own club profile (§5.10.3).
///
/// Spec: §5.10.3, §5.10.5
#[utoipa::path(
    get,
    path = "/api/v1/me/club",
    responses((status = 200, body = ClubOwn), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "admin or no club", body = serde_json::Value))
)]
pub async fn me_club(session: Session, data: FedData) -> ApiResult<Json<ClubOwn>> {
    let club = own_club(&data, &session).await?;
    Ok(Json(club_own(&data, &club).await?))
}

/// The `address` object of a `ClubPatch` (JSON Merge Patch, §5.10.5).
///
/// Spec: §5.10.5
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AddressJson {
    street: Option<String>,
    postal_code: Option<String>,
    locality: Option<String>,
}

/// The `location` object of a `ClubPatch` (§5.10.5); `null` clears.
///
/// Spec: §5.10.5, §5.11.6
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LocationJson {
    lat: Option<f64>,
    lon: Option<f64>,
}

/// `PATCH /api/v1/me/club` body (JSON Merge Patch, §5.10.5 `ClubPatch`);
/// `slug` is immutable → `400 unknown_field`. Text fields are raw JSON
/// values so that `null` can clear them (RFC 7386 → `Some("")`, §5.10.5).
///
/// Spec: §5.10.5
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClubPatchJson {
    name: Option<serde_json::Value>,
    summary: Option<serde_json::Value>,
    category: Option<serde_json::Value>,
    legal_form: Option<serde_json::Value>,
    register_nr: Option<serde_json::Value>,
    register_court: Option<serde_json::Value>,
    website: Option<serde_json::Value>,
    address: Option<AddressJson>,
    location: Option<LocationJson>,
    discoverable: Option<bool>,
}

/// JSON Merge Patch: `null` clears a text field (`Some("")`, §5.10.5), a
/// string sets it; anything else is a type error.
///
/// Spec: §5.10.5
fn text_field(value: Option<serde_json::Value>) -> ApiResult<Option<String>> {
    value
        .map(|v| match v {
            serde_json::Value::Null => Ok(String::new()),
            serde_json::Value::String(s) => Ok(s),
            _ => Err(ApiError::MalformedJson),
        })
        .transpose()
}

/// `PATCH /api/v1/me/club` – applies the patch via the domain function
/// (§5.10.5; `Update{Group}` when a Group field changed).
///
/// Spec: §5.10.3, §5.10.5, §5.11.3
#[utoipa::path(
    patch,
    path = "/api/v1/me/club",
    request_body = serde_json::Value,
    responses((status = 200, body = ClubOwn), (status = 400, description = "unknown field", body = serde_json::Value), (status = 422, description = "validation", body = serde_json::Value))
)]
pub async fn patch_club(
    session: Session,
    data: FedData,
    req: Request<Body>,
) -> ApiResult<Json<ClubOwn>> {
    let club = own_club(&data, &session).await?;
    let value: serde_json::Value = parse_json(req).await?;
    if value.get("slug").is_some() {
        // `slug` is immutable (§5.10.5).
        return Err(ApiError::UnknownField("slug".to_owned()));
    }
    let json: ClubPatchJson = serde_json::from_value(value).map_err(|err| {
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
    })?;
    let patch = ClubPatch {
        name: text_field(json.name)?,
        summary: text_field(json.summary)?,
        category: text_field(json.category)?,
        legal_form: text_field(json.legal_form)?,
        register_nr: text_field(json.register_nr)?,
        register_court: text_field(json.register_court)?,
        website: text_field(json.website)?,
        address: json.address.map(|a| AddressPatch {
            street: a.street,
            postal_code: a.postal_code,
            locality: a.locality,
        }),
        location: json.location.map(|l| LocationPatch {
            lat: l.lat,
            lon: l.lon,
        }),
        discoverable: json.discoverable,
    };
    let updated = update_club_profile(&data, &club, &patch)
        .await
        .map_err(|err| map_domain(err, &club))?;
    Ok(Json(club_own(&data, &updated).await?))
}

/// Known fields of `EventInput` (§5.10.5). Used to reject unknown fields
/// with `400 unknown_field` (§5.10.1).
const EVENT_INPUT_FIELDS: &[&str] = &[
    "name",
    "description",
    "category",
    "all_day",
    "start_local",
    "end_local",
    "timezone",
    "location_name",
    "address",
    "location",
    "status",
];

/// Known sub-fields of the `address` object (§5.10.5).
const EVENT_ADDRESS_FIELDS: &[&str] = &["street", "postal_code", "locality"];

/// Known sub-fields of the `location` object (§5.10.5, §5.11.6).
const EVENT_LOCATION_FIELDS: &[&str] = &["lat", "lon"];

/// JSON Merge Patch: `null` clears a text field (`Some("")`, §5.10.1), a
/// string sets it; anything else is a type error. `None` = absent = unchanged.
///
/// Spec: §5.10.1, §5.10.5
fn event_text_field(value: Option<&serde_json::Value>) -> ApiResult<Option<String>> {
    match value {
        None => Ok(None),
        Some(serde_json::Value::Null) => Ok(Some(String::new())),
        Some(serde_json::Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(ApiError::MalformedJson),
    }
}

/// JSON Merge Patch for a float field: `null` clears (`Some(None)`), a
/// number sets it (`Some(Some(x))`); anything else is a type error.
/// `None` = absent = unchanged.
///
/// Spec: §5.10.1
fn event_float_field(value: Option<&serde_json::Value>) -> ApiResult<Option<Option<f64>>> {
    match value {
        None => Ok(None),
        Some(serde_json::Value::Null) => Ok(Some(None)),
        Some(serde_json::Value::Number(n)) => n
            .as_f64()
            .map(|f| Some(Some(f)))
            .ok_or(ApiError::MalformedJson),
        Some(_) => Err(ApiError::MalformedJson),
    }
}

/// Parses an `EventInput` JSON body (§5.10.5) with JSON Merge Patch
/// semantics (RFC 7396, §5.10.1): absent field = unchanged, `null` = clear.
/// Unknown fields answer `400 unknown_field`.
///
/// Spec: §5.10.1, §5.10.5
fn parse_event_input(value: &serde_json::Value) -> ApiResult<EventInput> {
    let serde_json::Value::Object(map) = value else {
        return Err(ApiError::MalformedJson);
    };
    for key in map.keys() {
        if !EVENT_INPUT_FIELDS.contains(&key.as_str()) {
            return Err(ApiError::UnknownField(key.clone()));
        }
    }
    let get = |key: &str| map.get(key);

    // `all_day` is a plain bool (not clearable via null, it's required).
    let all_day = match get("all_day") {
        None => None,
        Some(serde_json::Value::Bool(b)) => Some(*b),
        Some(_) => return Err(ApiError::MalformedJson),
    };

    // `address`: absent = unchanged, `null` = clear all three fields,
    // object = merge patch on the sub-fields (§5.10.1 RFC 7396).
    let (street, postal_code, locality) = match get("address") {
        None => (None, None, None),
        Some(serde_json::Value::Null) => (
            Some(String::new()),
            Some(String::new()),
            Some(String::new()),
        ),
        Some(serde_json::Value::Object(addr_map)) => {
            for key in addr_map.keys() {
                if !EVENT_ADDRESS_FIELDS.contains(&key.as_str()) {
                    return Err(ApiError::UnknownField(key.clone()));
                }
            }
            (
                event_text_field(addr_map.get("street"))?,
                event_text_field(addr_map.get("postal_code"))?,
                event_text_field(addr_map.get("locality"))?,
            )
        }
        Some(_) => return Err(ApiError::MalformedJson),
    };

    // `location`: absent = unchanged, `null` = clear both coordinates,
    // object = merge patch on the sub-fields (§5.10.1 RFC 7396).
    let (lat, lon) = match get("location") {
        None => (None, None),
        Some(serde_json::Value::Null) => (Some(None), Some(None)),
        Some(serde_json::Value::Object(loc_map)) => {
            for key in loc_map.keys() {
                if !EVENT_LOCATION_FIELDS.contains(&key.as_str()) {
                    return Err(ApiError::UnknownField(key.clone()));
                }
            }
            (
                event_float_field(loc_map.get("lat"))?,
                event_float_field(loc_map.get("lon"))?,
            )
        }
        Some(_) => return Err(ApiError::MalformedJson),
    };

    Ok(EventInput {
        name: event_text_field(get("name"))?,
        description: event_text_field(get("description"))?,
        category: event_text_field(get("category"))?,
        all_day,
        start_local: event_text_field(get("start_local"))?,
        end_local: event_text_field(get("end_local"))?,
        timezone: event_text_field(get("timezone"))?,
        location_name: event_text_field(get("location_name"))?,
        street,
        postal_code,
        locality,
        lat,
        lon,
        status: event_text_field(get("status"))?,
    })
}

/// Loads an own live event: other clubs' or unknown objects → `404`,
/// deleted → `410` (§5.10.3).
///
/// Spec: §5.10.3, §5.11.3
async fn own_event(data: &FedData, club: &Actor, uuid: &str) -> ApiResult<Event> {
    let event = find_event_by_uuid(&data.db, uuid)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::NotFound)?;
    if event.actor_id != club.id {
        return Err(ApiError::NotFound);
    }
    if event.deleted.is_some() {
        return Err(ApiError::Gone);
    }
    Ok(event)
}

/// `GET /api/v1/me/events?when=upcoming|past|all` – own events, also past
/// ones (§5.10.3), newest `start` first, paging.
///
/// Spec: §5.10.3, §5.10.1
#[utoipa::path(
    get,
    path = "/api/v1/me/events",
    params(("when" = Option<String>, Query, description = "upcoming (default), past, all"), ("page" = Option<u32>, Query), ("per_page" = Option<u32>, Query)),
    responses((status = 200, body = Page<EventOwn>), (status = 401, description = "unauthenticated", body = serde_json::Value))
)]
pub async fn me_events(
    session: Session,
    data: FedData,
    Query(uri_query): Query<Vec<(String, String)>>,
) -> ApiResult<Json<Page<EventOwn>>> {
    let club = own_club(&data, &session).await?;
    let raw = uri_query
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let raw = if raw.is_empty() {
        None
    } else {
        Some(raw.as_str())
    };
    let (page, per_page) = parse_paging(raw)?;
    let when = uri_query
        .iter()
        .find(|(k, _)| k == "when")
        .map(|(_, v)| v.clone())
        .unwrap_or_else(|| "upcoming".to_owned());
    if !matches!(when.as_str(), "upcoming" | "past" | "all") {
        return Err(ApiError::invalid_parameter("when", "invalid_choice"));
    }
    let now = crate::feeds::rfc3339_now()
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let events: Vec<Event> = sqlx::query_as(
        "SELECT * FROM event WHERE actor_id = ?
         ORDER BY start_time DESC, uuid ASC",
    )
    .bind(club.id)
    .fetch_all(&data.db)
    .await
    .map_err(|_| ApiError::Internal)?;
    let events: Vec<Event> = events
        .into_iter()
        .filter(|e| {
            let end_or_start = e.end_time.as_deref().unwrap_or(&e.start_time);
            match when.as_str() {
                "past" => e.deleted.is_none() && end_or_start < now.as_str(),
                "all" => true,
                _ => e.deleted.is_none() && end_or_start >= now.as_str(),
            }
        })
        .collect();
    let total = events.len() as u64;
    let start = ((page - 1) * per_page) as usize;
    let items = events
        .into_iter()
        .skip(start)
        .take(per_page as usize)
        .map(|e| event_own(&e, &club, &data))
        .collect::<ApiResult<Vec<_>>>()?;
    Ok(Json(Page {
        items,
        page,
        per_page,
        total,
    }))
}

/// `POST /api/v1/me/events` – creates an event (§5.10.3): `201` with
/// `EventOwn` and a `Location` header (§5.10.5).
///
/// Spec: §5.10.3, §5.10.5, §5.11.3
#[utoipa::path(
    post,
    path = "/api/v1/me/events",
    request_body = serde_json::Value,
    responses((status = 201, body = EventOwn), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "forbidden / club_suspended", body = serde_json::Value), (status = 422, description = "validation", body = serde_json::Value))
)]
pub async fn create_me_event(
    session: Session,
    data: FedData,
    req: Request<Body>,
) -> ApiResult<Response> {
    let club = own_club(&data, &session).await?;
    let value: serde_json::Value = parse_json(req).await?;
    let input = parse_event_input(&value)?;
    let event = create_event(&data, &club, &input)
        .await
        .map_err(|err| map_domain(err, &club))?;
    let body = event_own(&event, &club, &data)?;
    let mut response = (StatusCode::CREATED, Json(body)).into_response();
    let location = format!("/api/v1/me/events/{}", event.uuid);
    if let Ok(value) = axum::http::HeaderValue::from_str(&location) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    Ok(response)
}

/// `GET /api/v1/me/events/{uuid}` – own event; other clubs' → `404`,
/// deleted → `410` (§5.10.3).
///
/// Spec: §5.10.3
#[utoipa::path(
    get,
    path = "/api/v1/me/events/{uuid}",
    params(("uuid" = String, Path)),
    responses((status = 200, body = EventOwn), (status = 404, description = "not found", body = serde_json::Value), (status = 410, description = "gone", body = serde_json::Value))
)]
pub async fn me_event_detail(
    session: Session,
    data: FedData,
    Path(uuid): Path<String>,
) -> ApiResult<Json<EventOwn>> {
    let club = own_club(&data, &session).await?;
    let event = own_event(&data, &club, &uuid).await?;
    Ok(Json(event_own(&event, &club, &data)?))
}

/// `PATCH /api/v1/me/events/{uuid}` – merge of the changed fields
/// (§5.10.5; `409 invalid_state` on cancelled/deleted, §5.11.3).
///
/// Spec: §5.10.3, §5.10.5, §5.11.3
#[utoipa::path(
    patch,
    path = "/api/v1/me/events/{uuid}",
    params(("uuid" = String, Path)),
    request_body = serde_json::Value,
    responses((status = 200, body = EventOwn), (status = 404, description = "not found", body = serde_json::Value), (status = 409, description = "invalid state", body = serde_json::Value), (status = 422, description = "validation", body = serde_json::Value))
)]
pub async fn patch_me_event(
    session: Session,
    data: FedData,
    Path(uuid): Path<String>,
    req: Request<Body>,
) -> ApiResult<Json<EventOwn>> {
    let club = own_club(&data, &session).await?;
    let value: serde_json::Value = parse_json(req).await?;
    let input = parse_event_input(&value)?;
    let event = update_event(&data, &club, &uuid, &input)
        .await
        .map_err(|err| map_domain(err, &club))?;
    Ok(Json(event_own(&event, &club, &data)?))
}

/// `DELETE /api/v1/me/events/{uuid}` – `204`; the `Delete` activity goes out
/// via the delivery worker (§5.11.3).
///
/// Spec: §5.10.3, §5.11.3
#[utoipa::path(
    delete,
    path = "/api/v1/me/events/{uuid}",
    params(("uuid" = String, Path)),
    responses((status = 204, description = "deleted"), (status = 404, description = "not found", body = serde_json::Value), (status = 410, description = "gone", body = serde_json::Value))
)]
pub async fn delete_me_event(
    session: Session,
    data: FedData,
    Path(uuid): Path<String>,
) -> ApiResult<StatusCode> {
    let club = own_club(&data, &session).await?;
    delete_event(&data, &club, &uuid)
        .await
        .map_err(|err| map_domain(err, &club))?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/me/events/{uuid}/cancel` – `200` with the cancelled
/// `EventOwn` (§5.10.3).
///
/// Spec: §5.10.3, §5.11.3
#[utoipa::path(
    post,
    path = "/api/v1/me/events/{uuid}/cancel",
    params(("uuid" = String, Path)),
    responses((status = 200, body = EventOwn), (status = 404, description = "not found", body = serde_json::Value), (status = 409, description = "invalid state", body = serde_json::Value))
)]
pub async fn cancel_me_event(
    session: Session,
    data: FedData,
    Path(uuid): Path<String>,
) -> ApiResult<Json<EventOwn>> {
    let club = own_club(&data, &session).await?;
    let event = cancel_event(&data, &club, &uuid)
        .await
        .map_err(|err| map_domain(err, &club))?;
    Ok(Json(event_own(&event, &club, &data)?))
}

/// `GET /api/v1/me/notes` – own announcements, newest `published` first,
/// deleted excluded, paging (§5.10.3).
///
/// Spec: §5.10.3, §5.10.1
#[utoipa::path(
    get,
    path = "/api/v1/me/notes",
    params(("page" = Option<u32>, Query), ("per_page" = Option<u32>, Query)),
    responses((status = 200, body = Page<NoteOwn>), (status = 401, description = "unauthenticated", body = serde_json::Value))
)]
pub async fn me_notes(
    session: Session,
    data: FedData,
    Query(uri_query): Query<Vec<(String, String)>>,
) -> ApiResult<Json<Page<NoteOwn>>> {
    let club = own_club(&data, &session).await?;
    let raw = uri_query
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let raw = if raw.is_empty() {
        None
    } else {
        Some(raw.as_str())
    };
    let (page, per_page) = parse_paging(raw)?;
    let notes: Vec<Note> = sqlx::query_as(
        "SELECT * FROM note WHERE actor_id = ? AND deleted IS NULL ORDER BY published DESC, uuid ASC",
    )
    .bind(club.id)
    .fetch_all(&data.db)
    .await
    .map_err(|_| ApiError::Internal)?;
    let total = notes.len() as u64;
    let start = ((page - 1) * per_page) as usize;
    let items = notes
        .into_iter()
        .skip(start)
        .take(per_page as usize)
        .map(|n| note_own(&n, &club, &data))
        .collect();
    Ok(Json(Page {
        items,
        page,
        per_page,
        total,
    }))
}

/// `NoteInput` (§5.10.5): `content`, 1–500 characters.
///
/// Spec: §5.10.5
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NoteInput {
    pub content: String,
}

/// `POST /api/v1/me/notes` – `201` with `NoteOwn` and a `Location` header.
///
/// Spec: §5.10.3, §5.10.5, §5.11.3
#[utoipa::path(
    post,
    path = "/api/v1/me/notes",
    request_body = NoteInput,
    responses((status = 201, body = NoteOwn), (status = 422, description = "validation", body = serde_json::Value))
)]
pub async fn create_me_note(
    session: Session,
    data: FedData,
    req: Request<Body>,
) -> ApiResult<Response> {
    let club = own_club(&data, &session).await?;
    let input: NoteInput = parse_json(req).await?;
    let note = create_note(&data, &club, &input.content)
        .await
        .map_err(|err| map_domain(err, &club))?;
    Ok(note_created(&note, &club, &data))
}

/// `201` with `NoteOwn` and the `Location` of the new note.
///
/// Spec: §5.10.5
fn note_created(note: &Note, club: &Actor, data: &FedData) -> Response {
    let mut response = (StatusCode::CREATED, Json(note_own(note, club, data))).into_response();
    let location = format!("/api/v1/me/notes/{}", note.uuid);
    if let Ok(value) = axum::http::HeaderValue::from_str(&location) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response
}

/// Body of `PATCH /api/v1/me/notes/{uuid}`: `NoteInput` with an optional
/// `content`.
///
/// Spec: §5.10.5
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NotePatch {
    pub content: Option<String>,
}

/// `PATCH /api/v1/me/notes/{uuid}` – `200` with `NoteOwn`; federates
/// `Update{Note}` after the coalescing delay (§5.11.3).
///
/// Spec: §5.10.3, §5.10.5, §5.11.3
#[utoipa::path(
    patch,
    path = "/api/v1/me/notes/{uuid}",
    params(("uuid" = String, Path)),
    request_body = NotePatch,
    responses((status = 200, body = NoteOwn), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "forbidden / club_suspended", body = serde_json::Value), (status = 404, description = "not found", body = serde_json::Value), (status = 410, description = "gone", body = serde_json::Value), (status = 422, description = "validation", body = serde_json::Value))
)]
pub async fn patch_me_note(
    session: Session,
    data: FedData,
    Path(uuid): Path<String>,
    req: Request<Body>,
) -> ApiResult<Json<NoteOwn>> {
    let club = own_club(&data, &session).await?;
    let input: NotePatch = parse_json(req).await?;
    let note = update_note(&data, &club, &uuid, input.content.as_deref())
        .await
        .map_err(|err| map_domain(err, &club))?;
    Ok(Json(note_own(&note, &club, &data)))
}

/// `DELETE /api/v1/me/notes/{uuid}` – `204` (§5.10.3).
///
/// Spec: §5.10.3, §5.11.3
#[utoipa::path(
    delete,
    path = "/api/v1/me/notes/{uuid}",
    params(("uuid" = String, Path)),
    responses((status = 204, description = "deleted"), (status = 404, description = "not found", body = serde_json::Value), (status = 410, description = "gone", body = serde_json::Value))
)]
pub async fn delete_me_note(
    session: Session,
    data: FedData,
    Path(uuid): Path<String>,
) -> ApiResult<StatusCode> {
    let club = own_club(&data, &session).await?;
    delete_note(&data, &club, &uuid)
        .await
        .map_err(|err| map_domain(err, &club))?;
    Ok(StatusCode::NO_CONTENT)
}

/// `InboxItemPatch` (§5.10.5): `{read: bool}`.
///
/// Spec: §5.10.5 Inbox item
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InboxItemPatch {
    pub read: bool,
}

/// The `author` of an inbox item (§5.10.5): from `remote_actor`, name as
/// plain text; `url` is omitted (the cache stores no remote `url`).
///
/// Spec: §5.10.5 Inbox item
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct InboxAuthor {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
}

/// `in_reply_to` of an inbox item (§5.10.5): the own event or note the
/// remote Note replied to, `{type, uuid, name?}`.
///
/// Spec: §5.10.5 Inbox item
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct InReplyTo {
    pub r#type: String,
    pub uuid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// `InboxItemJson` – the inbox item payload of §5.10.5.
///
/// Spec: §5.10.5 Inbox item
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct InboxItemJson {
    pub id: i64,
    pub kind: String,
    pub private: bool,
    pub read: bool,
    pub received_at: String,
    pub author: InboxAuthor,
    pub object_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_url: Option<String>,
    pub content_html: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<InReplyTo>,
}

/// Resolves the own object a remote Note replied to (§5.10.5
/// `in_reply_to?`): `{type, uuid, name?}`, only for live objects of the
/// item's club (the routing of §5.5.2 guarantees the club, the liveness
/// check protects against a re-purposed `inReplyTo` in an `Update`).
///
/// Spec: §5.10.5 Inbox item, §5.5.2
async fn resolve_in_reply_to(
    data: &FedData,
    club_id: i64,
    object: &serde_json::Value,
) -> ApiResult<Option<InReplyTo>> {
    let Some(uri) = object.get("inReplyTo").and_then(|v| v.as_str()) else {
        return Ok(None);
    };
    let base_url = data.config.base_url();
    match crate::db::reactions::OwnObject::parse(&base_url, uri) {
        Some(crate::db::reactions::OwnObject::Event(uuid)) => {
            let name: Option<String> = sqlx::query_scalar(
                "SELECT name FROM event WHERE uuid = ? AND actor_id = ? AND deleted IS NULL",
            )
            .bind(&uuid)
            .bind(club_id)
            .fetch_optional(&data.db)
            .await
            .map_err(|_| ApiError::Internal)?;
            Ok(name.map(|name| InReplyTo {
                r#type: "event".to_owned(),
                uuid,
                name: Some(name),
            }))
        }
        Some(crate::db::reactions::OwnObject::Note(uuid)) => {
            let live = sqlx::query_scalar::<_, i64>(
                "SELECT 1 FROM note WHERE uuid = ? AND actor_id = ? AND deleted IS NULL",
            )
            .bind(&uuid)
            .bind(club_id)
            .fetch_optional(&data.db)
            .await
            .map_err(|_| ApiError::Internal)?;
            Ok(live.map(|_| InReplyTo {
                r#type: "note".to_owned(),
                uuid,
                name: None,
            }))
        }
        None => Ok(None),
    }
}

/// Builds the §5.10.5 inbox item payload from the row.
///
/// Spec: §5.10.5 Inbox item
pub async fn inbox_item_json(
    data: &FedData,
    item: &crate::db::models::InboxItem,
) -> ApiResult<InboxItemJson> {
    let remote =
        crate::federation::remote_actor::find_remote_actor(&data.db, &item.remote_actor_id)
            .await
            .map_err(|_| ApiError::Internal)?;
    let author = match remote {
        Some(row) => {
            let name = row.name.clone();
            let handle = crate::federation::remote_actor::remote_handle(&row);
            InboxAuthor {
                id: row.id.clone(),
                name,
                handle,
            }
        }
        // The actor cache may have been purged (§5.13.2); the id remains.
        None => InboxAuthor {
            id: item.remote_actor_id.clone(),
            name: None,
            handle: None,
        },
    };
    let object: serde_json::Value =
        serde_json::from_str(&item.object_json).unwrap_or_else(|_| serde_json::json!({}));
    let content_html = object
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_owned();
    let object_url = object
        .get("url")
        .and_then(|v| v.as_str())
        .map(|s| s.to_owned());
    let in_reply_to = resolve_in_reply_to(data, item.actor_id, &object).await?;
    Ok(InboxItemJson {
        id: item.id,
        kind: item.kind.clone(),
        private: item.private,
        read: item.read,
        received_at: item.received_at.clone(),
        author,
        object_id: item.object_id.clone(),
        object_url,
        content_html,
        in_reply_to,
    })
}

/// `GET /api/v1/me/inbox?unread=true` – the own inbox items, newest first,
/// paging like every list endpoint (§5.10.1). A suspended club may read
/// (read-only, §5.10.3).
///
/// Spec: §5.10.3, §5.10.5 Inbox item, §5.10.1
#[utoipa::path(
    get,
    path = "/api/v1/me/inbox",
    params(("unread" = Option<String>, Query, description = "true = only unread"), ("page" = Option<u32>, Query), ("per_page" = Option<u32>, Query)),
    responses((status = 200, body = Page<InboxItemJson>), (status = 401, description = "unauthenticated", body = serde_json::Value))
)]
pub async fn me_inbox(
    session: Session,
    data: FedData,
    Query(uri_query): Query<Vec<(String, String)>>,
) -> ApiResult<Json<Page<InboxItemJson>>> {
    let club = own_club(&data, &session).await?;
    let raw = uri_query
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let raw = if raw.is_empty() {
        None
    } else {
        Some(raw.as_str())
    };
    let (page, per_page) = parse_paging(raw)?;
    let unread = match uri_query
        .iter()
        .find(|(k, _)| k == "unread")
        .map(|(_, v)| v.to_ascii_lowercase())
    {
        None => false,
        Some(v) if v == "true" => true,
        Some(v) if v == "false" => false,
        Some(_) => return Err(ApiError::invalid_parameter("unread", "invalid_choice")),
    };
    let total = crate::db::inbox_items::count_inbox_items(&data.db, club.id, unread)
        .await
        .map_err(|_| ApiError::Internal)?;
    let items = crate::db::inbox_items::list_inbox_items(
        &data.db,
        club.id,
        unread,
        per_page as i64,
        ((page - 1) * per_page) as i64,
    )
    .await
    .map_err(|_| ApiError::Internal)?;
    let mut payload = Vec::with_capacity(items.len());
    for item in &items {
        payload.push(inbox_item_json(&data, item).await?);
    }
    Ok(Json(Page {
        items: payload,
        page,
        per_page,
        total: total as u64,
    }))
}

/// Loads an own inbox item: another club's or unknown id → `404`, not
/// `403` (AC-23 isolation).
///
/// Spec: §5.10.3, §5.8 AC-23
async fn own_inbox_item(
    data: &FedData,
    club: &Actor,
    id: i64,
) -> ApiResult<crate::db::models::InboxItem> {
    let item = crate::db::inbox_items::find_inbox_item(&data.db, id)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::NotFound)?;
    if item.actor_id != club.id {
        return Err(ApiError::NotFound);
    }
    Ok(item)
}

/// `PATCH /api/v1/me/inbox/{id}` – mark read or unread. A suspended club is
/// read-only (`403 club_suspended`, §5.10.3).
///
/// Spec: §5.10.3, §5.10.5, §5.8 AC-23
#[utoipa::path(
    patch,
    path = "/api/v1/me/inbox/{id}",
    params(("id" = i64, Path)),
    request_body = InboxItemPatch,
    responses((status = 200, body = InboxItemJson), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club_suspended", body = serde_json::Value), (status = 404, description = "not found (also other clubs' items)", body = serde_json::Value))
)]
pub async fn patch_me_inbox_item(
    session: Session,
    data: FedData,
    Path(id): Path<i64>,
    req: Request<Body>,
) -> ApiResult<Json<InboxItemJson>> {
    let club = own_club(&data, &session).await?;
    if club.status == "suspended" {
        return Err(ApiError::ClubSuspended); // read-only (§5.10.3)
    }
    let input: InboxItemPatch = parse_json(req).await?;
    let item = own_inbox_item(&data, &club, id).await?;
    crate::db::inbox_items::set_inbox_item_read(&data.db, item.id, input.read)
        .await
        .map_err(|_| ApiError::Internal)?;
    let item = own_inbox_item(&data, &club, id).await?;
    Ok(Json(inbox_item_json(&data, &item).await?))
}

/// `DELETE /api/v1/me/inbox/{id}` – `204`; the item is gone for the club
/// (§5.13.2). A suspended club is read-only (`403 club_suspended`).
///
/// Spec: §5.10.3, §5.13.2, §5.8 AC-23
#[utoipa::path(
    delete,
    path = "/api/v1/me/inbox/{id}",
    params(("id" = i64, Path)),
    responses((status = 204, description = "deleted"), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "club_suspended", body = serde_json::Value), (status = 404, description = "not found (also other clubs' items)", body = serde_json::Value))
)]
pub async fn delete_me_inbox_item(
    session: Session,
    data: FedData,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let club = own_club(&data, &session).await?;
    if club.status == "suspended" {
        return Err(ApiError::ClubSuspended); // read-only (§5.10.3)
    }
    let item = own_inbox_item(&data, &club, id).await?;
    crate::db::inbox_items::delete_inbox_item(&data.db, item.id)
        .await
        .map_err(|_| ApiError::Internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/me/inbox/{id}/reply` – answers a public inbox item with a
/// federated note: `201` with `NoteOwn` and a `Location` header. A suspended
/// club is read-only (`403 club_suspended`).
///
/// Spec: §5.10.3, §5.10.5, §5.5.2 (replying to an item), §5.8 AC-40
#[utoipa::path(
    post,
    path = "/api/v1/me/inbox/{id}/reply",
    params(("id" = i64, Path)),
    request_body = NoteInput,
    responses((status = 201, body = NoteOwn), (status = 401, description = "unauthenticated", body = serde_json::Value), (status = 403, description = "forbidden / club_suspended", body = serde_json::Value), (status = 404, description = "inbox_item_not_found (also other clubs' items)", body = serde_json::Value), (status = 409, description = "reply_not_allowed (private item, or the author cannot be reached)", body = serde_json::Value), (status = 422, description = "validation", body = serde_json::Value))
)]
pub async fn reply_me_inbox_item(
    session: Session,
    data: FedData,
    Path(id): Path<i64>,
    req: Request<Body>,
) -> ApiResult<Response> {
    let club = own_club(&data, &session).await?;
    if club.status == "suspended" {
        return Err(ApiError::ClubSuspended); // read-only (§5.10.3)
    }
    let input: NoteInput = parse_json(req).await?;
    let item = own_inbox_item(&data, &club, id)
        .await
        .map_err(|err| match err {
            ApiError::NotFound => ApiError::InboxItemNotFound,
            other => other,
        })?;
    let note = reply_to_inbox_item(&data, &club, &item, &input.content)
        .await
        .map_err(|err| map_domain(err, &club))?;
    Ok(note_created(&note, &club, &data))
}

/// `PUT /api/v1/me/password` body (§5.10.5): `current`, `new`.
///
/// Spec: §5.10.5, §5.11.2
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PasswordChange {
    pub current: String,
    pub new: String,
}

/// `PUT /api/v1/me/password` – verifies the current password, applies the
/// password policy to the new one (§5.11.2) and revokes all other sessions;
/// M-08 (§5.11.7) is queued in the same transaction; `204`.
///
/// Spec: §5.10.3, §5.10.5, §5.11.2, §5.11.7
#[utoipa::path(
    put,
    path = "/api/v1/me/password",
    request_body = PasswordChange,
    responses((status = 204, description = "changed"), (status = 401, description = "wrong current password", body = serde_json::Value), (status = 422, description = "policy", body = serde_json::Value))
)]
pub async fn change_password(
    session: Session,
    data: FedData,
    req: Request<Body>,
) -> ApiResult<StatusCode> {
    let input: PasswordChange = parse_json(req).await?;
    let account = &session.account;
    if !verify_password(&input.current, &account.pw_hash).await {
        return Err(ApiError::InvalidCredentials);
    }
    let club = club_of_session(&data, &session).await.ok();
    let (club_name, slug, email) = match &club {
        Some(c) => (
            Some(c.name.as_str()),
            Some(c.slug.as_str()),
            Some(account.email.as_str()),
        ),
        None => (None, None, Some(account.email.as_str())),
    };
    if let Err(code) = validate_password(&input.new, club_name, slug, email) {
        return Err(ApiError::validation("new", code));
    }
    let hash = hash_password(&input.new)
        .await
        .map_err(|_| ApiError::Internal)?;
    // §5.11.7 (ADR 0019): the password change and the M-08 mail are written
    // in one transaction, so a crash can lose neither.
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(|_| ApiError::Internal)?;
    set_password_in_tx(&mut tx, account.id, &hash, Some(&session.id_hash))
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
    let queued = if crate::mail::smtp_enabled(&data) {
        crate::mail::insert_job(&mut *tx, &mail).await
    } else {
        crate::mail::insert_pending(&mut *tx, &mail).await
    };
    queued.map_err(|_| ApiError::Internal)?;
    tx.commit().await.map_err(|_| ApiError::Internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/me/email` body (§5.10.5).
///
/// Spec: §5.10.5
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EmailChange {
    pub email: String,
    pub password: String,
}

/// Validates an email address (§5.10.5: also the login): non-empty, one
/// `@` with a non-empty local and domain part, no whitespace, at most 254
/// characters; stored lowercased (§5.3).
///
/// Spec: §5.3 `account`, §5.10.5
pub(crate) fn validate_email(email: &str) -> Result<(), &'static str> {
    let email = email.trim();
    if email.is_empty() || email.chars().count() > 254 {
        return Err("invalid_format");
    }
    if email.chars().any(char::is_whitespace) {
        return Err("invalid_format");
    }
    let Some((local, domain)) = email.split_once('@') else {
        return Err("invalid_format");
    };
    if local.is_empty() || domain.is_empty() || !domain.contains('.') {
        return Err("invalid_format");
    }
    Ok(())
}

/// `PUT /api/v1/me/email` – `{email, password}` (§5.10.5): `202` always
/// after a correct password. A `change_email` token (24 h, §5.11.2) is
/// created and M-01 (§5.11.7) goes to the new address in the same
/// transaction; the old address stays until the new one is verified
/// (`POST /auth/verify-email`, then M-09). If the new address is already
/// registered, M-12 (§5.11.7, at most one per address per 24 h) goes to it
/// and nothing changes (§5.10.5).
///
/// Spec: §5.10.3, §5.10.5, §5.11.2, §5.11.7, §5.8 AC-31
#[utoipa::path(
    put,
    path = "/api/v1/me/email",
    request_body = EmailChange,
    responses(
        (status = 202, description = "M-01 queued to the new address (or M-12 if taken)"),
        (status = 401, description = "wrong password", body = serde_json::Value),
        (status = 422, description = "invalid email address", body = serde_json::Value)
    )
)]
pub async fn change_email(
    session: Session,
    data: FedData,
    req: Request<Body>,
) -> ApiResult<StatusCode> {
    let input: EmailChange = parse_json(req).await?;
    let account = &session.account;
    if !verify_password(&input.password, &account.pw_hash).await {
        return Err(ApiError::InvalidCredentials);
    }
    let new_email = input.email.trim().to_lowercase();
    if let Err(code) = validate_email(&new_email) {
        return Err(ApiError::validation("email", code));
    }
    if new_email == account.email {
        // Already the address of this account: nothing changes (§5.10.5).
        return Ok(StatusCode::ACCEPTED);
    }
    if let Some(taken) = find_account_by_email(&data.db, &new_email)
        .await
        .map_err(|_| ApiError::Internal)?
    {
        if taken.id != account.id {
            // §5.10.5: M-12 to the taken address instead, nothing changes.
            let reset_link = data.config.web_forgot_password_url();
            let p = crate::mail::MailParams {
                reset_link: &reset_link,
                ..crate::mail::params_of(&data, |_| ())
            };
            let mail = crate::mail::render(
                data.config.locale(),
                crate::mail::MailId::M12,
                &new_email,
                &p,
            );
            crate::mail::queue_m12(&data, &mail)
                .await
                .map_err(|_| ApiError::Internal)?;
            return Ok(StatusCode::ACCEPTED);
        }
        return Ok(StatusCode::ACCEPTED);
    }
    // M-01 with a change_email token to the new address (§5.10.5), in one
    // transaction with the token (ADR 0019).
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(|_| ApiError::Internal)?;
    let (token, _) = crate::db::tokens::create_token(
        &mut *tx,
        account.id,
        crate::db::tokens::CHANGE_EMAIL,
        Some(&new_email),
        crate::db::tokens::VERIFY_VALIDITY,
    )
    .await
    .map_err(|_| ApiError::Internal)?;
    let link = data.config.web_verify_email_url(&token);
    let p = crate::mail::MailParams {
        link: &link,
        ..crate::mail::params_of(&data, |_| ())
    };
    let mail = crate::mail::render(
        data.config.locale(),
        crate::mail::MailId::M01,
        &new_email,
        &p,
    );
    let queued = if crate::mail::smtp_enabled(&data) {
        crate::mail::insert_job(&mut *tx, &mail).await
    } else {
        crate::mail::insert_pending(&mut *tx, &mail).await
    };
    queued.map_err(|_| ApiError::Internal)?;
    tx.commit().await.map_err(|_| ApiError::Internal)?;
    Ok(StatusCode::ACCEPTED)
}

/// `GET /api/v1/me/export` – one JSON document with the account, the club
/// profile, all events and notes (plain-text source and generated HTML),
/// the follower count and the inbox items (§5.13.2); follower URIs are not
/// exported (third-party data). At most once per hour per account → else
/// `429`.
///
/// Spec: §5.10.3, §5.13.2
#[utoipa::path(
    get,
    path = "/api/v1/me/export",
    responses((status = 200, description = "export document", body = serde_json::Value), (status = 429, description = "at most once per hour", body = serde_json::Value))
)]
pub async fn export(session: Session, data: FedData) -> ApiResult<Json<serde_json::Value>> {
    {
        let mut times = data.export_times.lock().map_err(|_| ApiError::Internal)?;
        if let Some(last) = times.get(&session.account.id) {
            let elapsed = last.elapsed();
            if elapsed < EXPORT_INTERVAL {
                return Err(ApiError::RateLimited(Some(
                    (EXPORT_INTERVAL - elapsed).as_secs(),
                )));
            }
        }
        times.insert(session.account.id, Instant::now());
    }
    let club = own_club(&data, &session).await?;
    let account = &session.account;
    let club_json = club_own(&data, &club).await?;
    let events: Vec<Event> = sqlx::query_as(
        "SELECT * FROM event WHERE actor_id = ? AND deleted IS NULL ORDER BY start_time DESC",
    )
    .bind(club.id)
    .fetch_all(&data.db)
    .await
    .map_err(|_| ApiError::Internal)?;
    let notes: Vec<Note> = sqlx::query_as(
        "SELECT * FROM note WHERE actor_id = ? AND deleted IS NULL ORDER BY published DESC",
    )
    .bind(club.id)
    .fetch_all(&data.db)
    .await
    .map_err(|_| ApiError::Internal)?;
    let mut events_json = Vec::new();
    for e in &events {
        events_json.push(
            serde_json::to_value(event_own(e, &club, &data).map_err(|_| ApiError::Internal)?)
                .map_err(|_| ApiError::Internal)?,
        );
    }
    let mut notes_json = Vec::new();
    for n in &notes {
        notes_json
            .push(serde_json::to_value(note_own(n, &club, &data)).map_err(|_| ApiError::Internal)?);
    }
    let followers = count_followers(&data.db, club.id)
        .await
        .map_err(|_| ApiError::Internal)?;
    // Inbox items are part of the export (§5.13.2).
    let inbox_rows = crate::db::inbox_items::list_inbox_items(&data.db, club.id, false, -1, 0)
        .await
        .map_err(|_| ApiError::Internal)?;
    let mut inbox_items = Vec::with_capacity(inbox_rows.len());
    for item in &inbox_rows {
        inbox_items.push(
            serde_json::to_value(inbox_item_json(&data, item).await?)
                .map_err(|_| ApiError::Internal)?,
        );
    }
    // F-11 source configuration and review drafts are part of the export
    // (§5.13.2, §5.15.7): the same JSON as §5.15.6, without cache validators.
    let source_rows = crate::db::feed_import::list_sources(&data.db, club.id, -1, 0)
        .await
        .map_err(|_| ApiError::Internal)?;
    let mut feed_sources = Vec::with_capacity(source_rows.len());
    for source in &source_rows {
        feed_sources.push(
            serde_json::to_value(crate::api::feeds::source_json(&data, source).await?)
                .map_err(|_| ApiError::Internal)?,
        );
    }
    let item_rows = crate::db::feed_import::list_items(&data.db, club.id, None, None, -1, 0)
        .await
        .map_err(|_| ApiError::Internal)?;
    let mut feed_items = Vec::with_capacity(item_rows.len());
    for item in &item_rows {
        feed_items.push(
            serde_json::to_value(crate::api::feeds::item_json(item)?)
                .map_err(|_| ApiError::Internal)?,
        );
    }
    Ok(Json(serde_json::json!({
        "account": {
            "email": account.email,
            "email_verified_at": account.email_verified_at,
            "is_admin": account.is_admin,
            "declaration": account.declaration,
            "declaration_version": account.declaration_version,
            "terms_version": account.terms_version,
            "declared_at": account.declared_at,
            "created_at": account.created_at,
            "last_login_at": account.last_login_at,
        },
        "club": club_json,
        "events": events_json,
        "notes": notes_json,
        "inbox_items": inbox_items,
        "follower_count": followers,
        "feed_sources": feed_sources,
        "feed_items": feed_items,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_input_json_null_deserialization() {
        let json = serde_json::json!({
            "end_local": null,
            "location_name": null,
            "address": null,
            "location": null,
            "category": null
        });
        let domain = parse_event_input(&json).unwrap();
        assert_eq!(
            domain.end_local,
            Some(String::new()),
            "end_local should be Some(\"\")"
        );
        assert_eq!(
            domain.location_name,
            Some(String::new()),
            "location_name should be Some(\"\")"
        );
        assert_eq!(
            domain.street,
            Some(String::new()),
            "street should be Some(\"\")"
        );
        assert_eq!(domain.lat, Some(None), "lat should be Some(None)");
        assert_eq!(
            domain.category,
            Some(String::new()),
            "category should be Some(\"\")"
        );
    }
}
