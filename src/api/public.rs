//! Public API endpoints (§5.10.3): `GET /api/v1/instance`, `/categories`,
//! `/clubs`, `/clubs/{slug}`, `/clubs/{slug}/events`, `/clubs/{slug}/notes`,
//! `/events`, `/events/{uuid}`, `/notes/{uuid}`. Only active clubs are
//! visible (§5.9.2); the selection reuses the feeds code of §5.9.1.
//!
//! Spec: §5.10.1, §5.10.3, §5.10.5, §5.9.1, §5.9.2

use crate::api::{parse_paging, ApiError, ApiResult, Page};
use crate::db::actors::{count_followers, find_active_actor_by_slug, find_actor_by_id};
use crate::db::events::find_event_by_uuid;
use crate::db::feeds::{count_upcoming_events_by_club, list_feed_events, list_feed_notes};
use crate::db::models::{Actor, Event, Note};
use crate::db::notes::find_note_by_uuid;
use crate::domain::category::Category;
use crate::domain::dates::{effective_address, effective_coordinates, parse_timezone, parse_utc};
use crate::domain::text::plain_text_to_html;
use crate::federation::FedData;
use crate::feeds::{
    club_map, effective_category_slug, filter_events_by_place, parse_feed_query, parse_query_pairs,
    place_matches, FeedDefaults,
};
use axum::extract::{Path, Query};
use axum::Json;
use serde::Serialize;
use sha2::{Digest, Sha256};

/// `GET /api/v1/instance` – instance metadata (§5.10.3): name,
/// description, domain, region, `bbox`, `registration_open`, legal data
/// from `[legal]` (added in phase C), `smtp_enabled`, and the self-declaration
/// (`{version, text}`, §5.11.1).
///
/// Spec: §5.10.3, §5.10.5, §5.11.1, §5.14
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct InstancePublic {
    pub name: String,
    pub description: String,
    pub domain: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<[f64; 4]>,
    pub registration_open: bool,
    pub language: String,
    pub timezone: String,
    pub smtp_enabled: bool,
    pub feeds: FeedsPublic,
    pub declaration: Declaration,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legal: Option<serde_json::Value>,
}

/// The `feeds` part of `GET /api/v1/instance` (§5.10.3, §5.15.6): whether
/// the deterministic import is available and how many sources a club may
/// configure. The `ai` part follows with §5.15.8 (Q-12 review open).
///
/// Spec: §5.10.3, §5.15.6, §5.15.7
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct FeedsPublic {
    pub enabled: bool,
    pub max_sources_per_club: u32,
}

/// Self-declaration `{version, text}` (§5.11.1); version = first 12 hex
/// digits of the SHA-256 of the text.
///
/// Spec: §5.11.1, §5.13
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Declaration {
    pub version: String,
    pub text: String,
}

/// The built-in self-declaration of the instance locale with its version
/// (SHA-256, first 12 hex digits), §5.11.1.
///
/// Spec: §5.11.1, §5.13
pub fn builtin_declaration(locale: crate::locale::Locale) -> Declaration {
    let text = locale.declaration();
    let hash = Sha256::digest(text.as_bytes());
    let version = hash[..6].iter().map(|b| format!("{b:02x}")).collect();
    Declaration {
        version,
        text: text.to_owned(),
    }
}

/// `GET /api/v1/instance`.
///
/// Spec: §5.10.3, §5.10.5
#[utoipa::path(
    get,
    path = "/api/v1/instance",
    responses((status = 200, body = InstancePublic))
)]
pub async fn instance(data: FedData) -> ApiResult<Json<InstancePublic>> {
    let config = &data.config;
    Ok(Json(InstancePublic {
        name: config.instance.name.clone(),
        description: config.instance.description.clone(),
        domain: config.domain.clone(),
        region: config.instance.region.clone(),
        bbox: config.instance.bbox,
        registration_open: config.instance.registration_open,
        language: config.locale().tag().to_owned(),
        timezone: config.instance.timezone.clone(),
        smtp_enabled: config.smtp.is_some(),
        feeds: FeedsPublic {
            enabled: config.feeds.enabled,
            max_sources_per_club: config.feeds.max_sources_per_club,
        },
        declaration: crate::api::legal::declaration(config),
        legal: crate::api::legal::legal_public(config),
    }))
}

/// `GET /api/v1/categories` – one `CategoryPublic` per §5.9.6 row, label in
/// the instance language (§5.14).
///
/// Spec: §5.10.3, §5.9.6
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct CategoryPublic {
    pub slug: &'static str,
    pub label: String,
    pub mobilizon_id: &'static str,
}

/// `GET /api/v1/categories`.
///
/// Spec: §5.10.3, §5.9.6
#[utoipa::path(
    get,
    path = "/api/v1/categories",
    responses((status = 200, body = Vec<CategoryPublic>))
)]
pub async fn categories(data: FedData) -> ApiResult<Json<Vec<CategoryPublic>>> {
    let locale = data.config.locale();
    Ok(Json(
        Category::ALL
            .iter()
            .map(|cat| CategoryPublic {
                slug: cat.slug(),
                label: cat.label(locale).to_owned(),
                mobilizon_id: cat.mobilizon_id(),
            })
            .collect(),
    ))
}

/// `Address` payload (§5.10.5).
///
/// Spec: §5.10.5
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Address {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub street: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub postal_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locality: Option<String>,
}

/// `Location` payload (§5.10.5): `lat` and `lon`, both or none (§5.11.6).
///
/// Spec: §5.10.5, §5.11.6
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Location {
    pub lat: f64,
    pub lon: f64,
}

/// `ClubRef` (§5.10.5): `slug`, `name`, `url` (web UI), `handle`
/// (`@slug@domain`).
///
/// Spec: §5.10.5
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ClubRef {
    pub slug: String,
    pub name: String,
    pub url: String,
    pub handle: String,
}

impl ClubRef {
    fn of(actor: &Actor, config: &crate::config::Config) -> Self {
        Self {
            slug: actor.slug.clone(),
            name: actor.name.clone(),
            url: config.web_club_url(&actor.slug),
            handle: format!("@{}@{}", actor.slug, config.domain),
        }
    }
}

/// `ClubPublic` (§5.10.5).
///
/// Spec: §5.10.3, §5.10.5
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ClubPublic {
    pub slug: String,
    pub handle: String,
    pub name: String,
    pub ap_id: String,
    pub url: String,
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
    pub created_at: String,
}

/// Builds `ClubPublic` from the row (§5.10.5); `follower_count` and
/// `upcoming_event_count` come from the maps of the caller.
///
/// Spec: §5.10.5
pub fn club_public(
    actor: &Actor,
    config: &crate::config::Config,
    follower_count: i64,
    upcoming_event_count: i64,
) -> ClubPublic {
    let category = Category::from_slug_or_default(actor.category.as_deref());
    ClubPublic {
        slug: actor.slug.clone(),
        handle: format!("@{}@{}", actor.slug, config.domain),
        name: actor.name.clone(),
        ap_id: actor.ap_id.clone(),
        url: config.web_club_url(&actor.slug),
        summary_html: plain_text_to_html(&actor.summary),
        category: category.slug().to_owned(),
        legal_form: actor.legal_form.clone(),
        register_nr: actor.register_nr.clone(),
        register_court: actor.register_court.clone(),
        website: actor.website.clone(),
        address: Address {
            street: actor.street.clone(),
            postal_code: actor.postal_code.clone(),
            locality: actor.locality.clone(),
        },
        location: match (actor.lat, actor.lon) {
            (Some(lat), Some(lon)) => Some(Location { lat, lon }),
            _ => None,
        },
        follower_count,
        upcoming_event_count,
        created_at: actor.created_at.clone(),
    }
}

/// Lists the active clubs ordered by `slug` (§5.9.2: only active clubs are
/// visible in API lists).
///
/// Spec: §5.9.2, §5.10.3
async fn list_active_clubs(data: &FedData) -> ApiResult<Vec<Actor>> {
    sqlx::query_as::<_, Actor>(
        "SELECT * FROM actor WHERE kind = 'group' AND status = 'active' ORDER BY slug ASC",
    )
    .fetch_all(&data.db)
    .await
    .map_err(|_| ApiError::Internal)
}

/// `GET /api/v1/clubs?category=&place=&q=&page=&per_page=` – active clubs
/// (§5.10.3); filters per §5.9.1 (`category`, `place`), search `q` on name
/// and locality (§5.10.1), paging.
///
/// Spec: §5.10.1, §5.10.3, §5.9.1
#[utoipa::path(
    get,
    path = "/api/v1/clubs",
    params(("category" = Option<String>, Query, description = "§5.9.6 slugs, comma-separated"), ("place" = Option<String>, Query), ("q" = Option<String>, Query, description = "2–100 chars, name/locality"), ("page" = Option<u32>, Query), ("per_page" = Option<u32>, Query)),
    responses((status = 200, body = Page<ClubPublic>), (status = 400, description = "invalid parameter", body = serde_json::Value))
)]
pub async fn clubs(
    data: FedData,
    Query(uri_query): Query<Vec<(String, String)>>,
) -> ApiResult<Json<Page<ClubPublic>>> {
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
    let pairs = parse_query_pairs(raw);
    let (page, per_page) = parse_paging(raw)?;
    let category = get_param(&pairs, "category");
    let place = get_param(&pairs, "place");
    let q = get_param(&pairs, "q");
    if let Some(q) = &q {
        let len = q.chars().count();
        if !(2..=100).contains(&len) {
            return Err(ApiError::invalid_parameter("q", "invalid_format"));
        }
    }
    let cats = category
        .map(|c| {
            c.split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for cat in &cats {
        if Category::from_slug(cat).is_none() {
            return Err(ApiError::invalid_parameter("category", "invalid_choice"));
        }
    }
    if let Some(place) = &place {
        if place.chars().count() > 100 {
            return Err(ApiError::invalid_parameter("place", "too_long"));
        }
    }

    let mut clubs = list_active_clubs(&data).await?;
    if !cats.is_empty() {
        clubs.retain(|c| {
            cats.contains(
                &Category::from_slug_or_default(c.category.as_deref())
                    .slug()
                    .to_owned(),
            )
        });
    }
    if let Some(place) = &place {
        clubs.retain(|c| place_matches(place, c.locality.as_deref(), c.postal_code.as_deref()));
    }
    if let Some(q) = &q {
        let needle = q.to_lowercase();
        clubs.retain(|c| {
            c.name.to_lowercase().contains(&needle)
                || c.locality
                    .as_deref()
                    .is_some_and(|l| l.to_lowercase().contains(&needle))
        });
    }
    clubs.sort_by(|a, b| a.slug.cmp(&b.slug));

    let total = clubs.len() as u64;
    let now = crate::feeds::rfc3339_now()
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let upcoming = count_upcoming_events_by_club(&data.db, &now)
        .await
        .map_err(|_| ApiError::Internal)?
        .into_iter()
        .collect::<std::collections::HashMap<i64, i64>>();
    let start = ((page - 1) * per_page) as usize;
    let items = clubs
        .into_iter()
        .skip(start)
        .take(per_page as usize)
        .collect::<Vec<_>>();
    let mut items_out = Vec::new();
    for club in items {
        let followers = count_followers(&data.db, club.id)
            .await
            .map_err(|_| ApiError::Internal)?;
        items_out.push(club_public(
            &club,
            &data.config,
            followers,
            *upcoming.get(&club.id).unwrap_or(&0),
        ));
    }
    Ok(Json(Page {
        items: items_out,
        page,
        per_page,
        total,
    }))
}

/// `GET /api/v1/clubs/{slug}` – club profile with follower count and
/// handle; `404` for unknown or non-active clubs (§5.9.2).
///
/// Spec: §5.10.3, §5.9.2
#[utoipa::path(
    get,
    path = "/api/v1/clubs/{slug}",
    params(("slug" = String, Path)),
    responses((status = 200, body = ClubPublic), (status = 404, description = "not found", body = serde_json::Value))
)]
pub async fn club_detail(data: FedData, Path(slug): Path<String>) -> ApiResult<Json<ClubPublic>> {
    let club = find_active_actor_by_slug(&data.db, &slug)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::NotFound)?;
    let followers = count_followers(&data.db, club.id)
        .await
        .map_err(|_| ApiError::Internal)?;
    let now = crate::feeds::rfc3339_now()
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let upcoming = count_upcoming_events_by_club(&data.db, &now)
        .await
        .map_err(|_| ApiError::Internal)?
        .into_iter()
        .collect::<std::collections::HashMap<i64, i64>>();
    Ok(Json(club_public(
        &club,
        &data.config,
        followers,
        *upcoming.get(&club.id).unwrap_or(&0),
    )))
}

/// `EventPublic` (§5.10.5), with `address_source`/`coordinates_source`
/// (§5.11.6).
///
/// Spec: §5.10.5
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct EventPublic {
    pub uuid: String,
    pub ap_id: String,
    pub url: String,
    pub club: ClubRef,
    pub name: String,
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
    pub likes_count: i64,
    pub announces_count: i64,
}

/// The `location` object of `EventPublic` with the club fallback applied
/// and the sources marked (§5.10.5, §5.11.6).
///
/// Spec: §5.10.5, §5.11.6
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct EventLocation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub address: Address,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    pub address_source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coordinates_source: Option<String>,
}

/// Builds `EventPublic` from the row with the club fallback (§5.9.2, §5.11.6).
///
/// Spec: §5.10.5, §5.11.6
pub fn event_public(
    event: &Event,
    club: &Actor,
    config: &crate::config::Config,
) -> ApiResult<EventPublic> {
    let tz = parse_timezone(&event.timezone).map_err(|_| ApiError::Internal)?;
    let start_utc = parse_utc(&event.start_time).map_err(|_| ApiError::Internal)?;
    let start_local = start_utc.with_timezone(&tz);
    let (start_local_s, end_local_s) = if event.all_day {
        let start_d = start_local.date_naive().format("%Y-%m-%d").to_string();
        let end_d = event
            .end_time
            .as_deref()
            .and_then(|end| parse_utc(end).ok())
            .and_then(|e| e.with_timezone(&tz).date_naive().pred_opt())
            .map(|d| d.format("%Y-%m-%d").to_string());
        (start_d, end_d)
    } else {
        (
            start_local.format("%Y-%m-%dT%H:%M").to_string(),
            event
                .end_time
                .as_deref()
                .map(|end| {
                    parse_utc(end)
                        .map(|e| e.with_timezone(&tz).format("%Y-%m-%dT%H:%M").to_string())
                })
                .transpose()
                .map_err(|_| ApiError::Internal)?,
        )
    };
    let (name, street, postal_code, locality) = effective_address(event, club);
    let has_own_address =
        event.street.is_some() || event.postal_code.is_some() || event.locality.is_some();
    let (lat, lon) = effective_coordinates(event, club);
    let has_own_coords = event.lat.is_some() && event.lon.is_some();
    let category = effective_category_slug(event, club);
    Ok(EventPublic {
        uuid: event.uuid.clone(),
        ap_id: format!("{}/e/{}", config.base_url(), event.uuid),
        url: config.web_event_url(&event.uuid),
        club: ClubRef::of(club, config),
        name: event.name.clone(),
        description_html: plain_text_to_html(&event.content),
        category: category.to_owned(),
        category_own: event.category.clone(),
        all_day: event.all_day,
        start: event.start_time.clone(),
        end: event.end_time.clone(),
        start_local: start_local_s,
        end_local: end_local_s,
        timezone: event.timezone.clone(),
        status: event.status.clone(),
        location: EventLocation {
            name: name.filter(|s| !s.is_empty()).map(|s| s.to_owned()),
            address: Address {
                street: street.map(|s| s.to_owned()),
                postal_code: postal_code.map(|s| s.to_owned()),
                locality: locality.map(|s| s.to_owned()),
            },
            location: match (lat, lon) {
                (Some(lat), Some(lon)) => Some(Location { lat, lon }),
                _ => None,
            },
            address_source: if has_own_address { "event" } else { "club" }.to_owned(),
            coordinates_source: if has_own_coords {
                Some("event".to_owned())
            } else if lat.is_some() && lon.is_some() {
                Some("club".to_owned())
            } else {
                None
            },
        },
        published: event.published.clone(),
        updated: event.updated.clone(),
        likes_count: event.likes_count,
        announces_count: event.announces_count,
    })
}

/// Parses the §5.9.1 parameters for `/api/v1/events` (except `limit`; plus
/// `q` and paging) with the endpoint default window today..today+90d.
///
/// Spec: §5.9.1, §5.10.3
fn api_events_query(
    data: &FedData,
    raw: Option<&str>,
) -> ApiResult<(crate::feeds::FeedQuery, Option<String>)> {
    let pairs = parse_query_pairs(raw);
    let (from_day, to_day) =
        crate::feeds::default_window(&data.config, 0, 90).map_err(|_| ApiError::Internal)?;
    let defaults = FeedDefaults {
        from: Some(from_day),
        to: Some(to_day),
        limit: 1000,
        max_limit: 1000,
    };
    let query = parse_feed_query(&pairs, &data.config, defaults).map_err(|msg| {
        if msg.starts_with("unknown category") || msg.starts_with("category") {
            ApiError::invalid_parameter("category", "invalid_choice")
        } else if msg.starts_with("from") || msg.starts_with("to") || msg.starts_with("window") {
            ApiError::invalid_parameter("from", "invalid_format")
        } else {
            ApiError::invalid_parameter("limit", "invalid_format")
        }
    })?;
    let q = get_param(&pairs, "q");
    if let Some(q) = &q {
        let len = q.chars().count();
        if !(2..=100).contains(&len) {
            return Err(ApiError::invalid_parameter("q", "invalid_format"));
        }
    }
    Ok((query, q))
}

/// `GET /api/v1/events` – §5.9.1 parameters except `limit`, plus `q`
/// (name, location name, locality, club name; §5.10.1) and paging.
///
/// Spec: §5.10.1, §5.10.3, §5.9.1
#[utoipa::path(
    get,
    path = "/api/v1/events",
    params(("category" = Option<String>, Query), ("place" = Option<String>, Query), ("from" = Option<String>, Query), ("to" = Option<String>, Query), ("q" = Option<String>, Query), ("page" = Option<u32>, Query), ("per_page" = Option<u32>, Query)),
    responses((status = 200, body = Page<EventPublic>), (status = 400, description = "invalid parameter", body = serde_json::Value))
)]
pub async fn events(
    data: FedData,
    Query(uri_query): Query<Vec<(String, String)>>,
) -> ApiResult<Json<Page<EventPublic>>> {
    let raw = build_raw_query(&uri_query);
    let (page, per_page) = parse_paging(raw.as_deref())?;
    let (query, q) = api_events_query(&data, raw.as_deref())?;
    let events = list_feed_events(
        &data.db,
        None,
        query.categories.as_deref(),
        query.from.as_deref(),
        query.to_end.as_deref(),
    )
    .await
    .map_err(|_| ApiError::Internal)?;
    let club_ids: Vec<i64> = events.iter().map(|e| e.actor_id).collect();
    let clubs = club_map(&data.db, &club_ids)
        .await
        .map_err(|_| ApiError::Internal)?;
    let events = filter_events_by_place(events, &clubs, &query.place);
    let mut events: Vec<Event> = events;
    if let Some(q) = &q {
        let needle = q.to_lowercase();
        events.retain(|e| {
            let club = clubs.get(&e.actor_id);
            e.name.to_lowercase().contains(&needle)
                || e.location_name
                    .as_deref()
                    .is_some_and(|l| l.to_lowercase().contains(&needle))
                || e.locality
                    .as_deref()
                    .is_some_and(|l| l.to_lowercase().contains(&needle))
                || club.is_some_and(|c| c.name.to_lowercase().contains(&needle))
        });
    }
    let total = events.len() as u64;
    let start = ((page - 1) * per_page) as usize;
    let mut items = Vec::new();
    for event in events.into_iter().skip(start).take(per_page as usize) {
        let Some(club) = clubs.get(&event.actor_id) else {
            continue;
        };
        items.push(event_public(&event, club, &data.config)?);
    }
    Ok(Json(Page {
        items,
        page,
        per_page,
        total,
    }))
}

/// Loads an event with its club for the public detail routes: `404` for
/// unknown event or non-active club, `410 gone` for a deleted event
/// (§5.10.3).
///
/// Spec: §5.10.3, §5.9.2
async fn public_event(data: &FedData, uuid: &str) -> ApiResult<(Event, Actor)> {
    let event = find_event_by_uuid(&data.db, uuid)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::NotFound)?;
    let club = find_actor_by_id(&data.db, event.actor_id)
        .await
        .map_err(|_| ApiError::Internal)?
        .filter(|c| c.status == "active")
        .ok_or(ApiError::NotFound)?;
    if event.deleted.is_some() {
        return Err(ApiError::Gone);
    }
    Ok((event, club))
}

/// `GET /api/v1/events/{uuid}` – single event; deleted → `410`
/// (§5.10.3).
///
/// Spec: §5.10.3
#[utoipa::path(
    get,
    path = "/api/v1/events/{uuid}",
    params(("uuid" = String, Path)),
    responses((status = 200, body = EventPublic), (status = 404, description = "not found", body = serde_json::Value), (status = 410, description = "gone", body = serde_json::Value))
)]
pub async fn event_detail(data: FedData, Path(uuid): Path<String>) -> ApiResult<Json<EventPublic>> {
    let (event, club) = public_event(&data, &uuid).await?;
    Ok(Json(event_public(&event, &club, &data.config)?))
}

/// `GET /api/v1/clubs/{slug}/events` – upcoming events of the club
/// (§5.10.3), §5.9.1 parameters, paging.
///
/// Spec: §5.10.3, §5.9.1
#[utoipa::path(
    get,
    path = "/api/v1/clubs/{slug}/events",
    params(("slug" = String, Path), ("category" = Option<String>, Query), ("place" = Option<String>, Query), ("from" = Option<String>, Query), ("to" = Option<String>, Query), ("q" = Option<String>, Query), ("page" = Option<u32>, Query), ("per_page" = Option<u32>, Query)),
    responses((status = 200, body = Page<EventPublic>), (status = 404, description = "not found", body = serde_json::Value))
)]
pub async fn club_events(
    data: FedData,
    Path(slug): Path<String>,
    Query(uri_query): Query<Vec<(String, String)>>,
) -> ApiResult<Json<Page<EventPublic>>> {
    let club = find_active_actor_by_slug(&data.db, &slug)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::NotFound)?;
    let raw = build_raw_query(&uri_query);
    let (page, per_page) = parse_paging(raw.as_deref())?;
    let (query, q) = api_events_query(&data, raw.as_deref())?;
    let events = list_feed_events(
        &data.db,
        Some(club.id),
        query.categories.as_deref(),
        query.from.as_deref(),
        query.to_end.as_deref(),
    )
    .await
    .map_err(|_| ApiError::Internal)?;
    let events = filter_events_by_place(
        events,
        &club_map(&data.db, &[club.id])
            .await
            .map_err(|_| ApiError::Internal)?,
        &query.place,
    );
    let mut events: Vec<Event> = events;
    if let Some(q) = &q {
        let needle = q.to_lowercase();
        events.retain(|e| {
            e.name.to_lowercase().contains(&needle)
                || e.location_name
                    .as_deref()
                    .is_some_and(|l| l.to_lowercase().contains(&needle))
                || e.locality
                    .as_deref()
                    .is_some_and(|l| l.to_lowercase().contains(&needle))
        });
    }
    let total = events.len() as u64;
    let start = ((page - 1) * per_page) as usize;
    let mut items = Vec::new();
    for event in events.into_iter().skip(start).take(per_page as usize) {
        items.push(event_public(&event, &club, &data.config)?);
    }
    Ok(Json(Page {
        items,
        page,
        per_page,
        total,
    }))
}

/// `NotePublic` (§5.10.5).
///
/// Spec: §5.10.5
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct NotePublic {
    pub uuid: String,
    pub ap_id: String,
    pub url: String,
    pub club: ClubRef,
    pub content_html: String,
    pub published: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
    pub likes_count: i64,
    pub announces_count: i64,
    /// The remote object this note answers; only for replies to inbox items.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to_id: Option<String>,
}

/// Builds `NotePublic` (§5.10.5).
///
/// Spec: §5.10.5
pub fn note_public(note: &Note, club: &Actor, config: &crate::config::Config) -> NotePublic {
    NotePublic {
        uuid: note.uuid.clone(),
        ap_id: format!("{}/n/{}", config.base_url(), note.uuid),
        url: config.web_note_url(&note.uuid),
        club: ClubRef::of(club, config),
        content_html: plain_text_to_html(&note.content),
        published: note.published.clone(),
        updated: note.updated.clone(),
        likes_count: note.likes_count,
        announces_count: note.announces_count,
        in_reply_to_id: note.in_reply_to.clone(),
    }
}

/// `GET /api/v1/clubs/{slug}/notes` – announcements of the club without its
/// replies to inbox items, newest first (§5.10.3), paging.
///
/// Spec: §5.10.3
#[utoipa::path(
    get,
    path = "/api/v1/clubs/{slug}/notes",
    params(("slug" = String, Path), ("page" = Option<u32>, Query), ("per_page" = Option<u32>, Query)),
    responses((status = 200, body = Page<NotePublic>), (status = 404, description = "not found", body = serde_json::Value))
)]
pub async fn club_notes(
    data: FedData,
    Path(slug): Path<String>,
    Query(uri_query): Query<Vec<(String, String)>>,
) -> ApiResult<Json<Page<NotePublic>>> {
    let club = find_active_actor_by_slug(&data.db, &slug)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::NotFound)?;
    let raw = build_raw_query(&uri_query);
    let (page, per_page) = parse_paging(raw.as_deref())?;
    let notes = list_feed_notes(&data.db, Some(club.id))
        .await
        .map_err(|_| ApiError::Internal)?;
    let total = notes.len() as u64;
    let start = ((page - 1) * per_page) as usize;
    let items = notes
        .into_iter()
        .skip(start)
        .take(per_page as usize)
        .map(|n| note_public(&n, &club, &data.config))
        .collect();
    Ok(Json(Page {
        items,
        page,
        per_page,
        total,
    }))
}

/// `GET /api/v1/notes/{uuid}` – single announcement; deleted → `410`.
///
/// Spec: §5.10.3
#[utoipa::path(
    get,
    path = "/api/v1/notes/{uuid}",
    params(("uuid" = String, Path)),
    responses((status = 200, body = NotePublic), (status = 404, description = "not found", body = serde_json::Value), (status = 410, description = "gone", body = serde_json::Value))
)]
pub async fn note_detail(data: FedData, Path(uuid): Path<String>) -> ApiResult<Json<NotePublic>> {
    let note = find_note_by_uuid(&data.db, &uuid)
        .await
        .map_err(|_| ApiError::Internal)?
        .ok_or(ApiError::NotFound)?;
    let club = find_actor_by_id(&data.db, note.actor_id)
        .await
        .map_err(|_| ApiError::Internal)?
        .filter(|c| c.status == "active")
        .ok_or(ApiError::NotFound)?;
    if note.deleted.is_some() {
        return Err(ApiError::Gone);
    }
    Ok(Json(note_public(&note, &club, &data.config)))
}

/// Rebuilds a raw query string from the decoded pairs (for the shared §5.9.1
/// parser; values are not re-encoded – the test/production values are simple).
fn build_raw_query(pairs: &[(String, String)]) -> Option<String> {
    if pairs.is_empty() {
        None
    } else {
        Some(
            pairs
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("&"),
        )
    }
}

/// First value of a query parameter.
fn get_param(pairs: &[(String, String)], key: &str) -> Option<String> {
    pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}
