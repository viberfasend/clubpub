//! Relay endpoints: outbox, followers and the per-event `Announce`
//! (`/relay/announces/{uuid}`), plus the shape used by the backfill (§5.5.3).
//!
//! Spec: §5.2 URL scheme, §5.4.5 Outbox, §5.5.3 Relay [Conv: Mobilizon]

use crate::db::actors::{count_followers, find_actor_by_slug};
use crate::db::events::{
    count_upcoming_public_events, find_event_by_uuid, list_upcoming_public_events_page,
};
use crate::domain::remote_actor::now_rfc3339;
use crate::error::{Error, Result};
use crate::federation::activities::announce_activity;
use crate::federation::actors::{accepts_activity_json, forbidden_response};
use crate::federation::{json_response, FedData, ACTIVITY_JSON};
use activitypub_federation::protocol::context::WithContext;
use axum::extract::{Path, Query};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use std::collections::HashMap;

/// Page size of the outbox pages (§5.4.5: at most 20 items).
///
/// Spec: §5.4.5
const PAGE_SIZE: i64 = 20;

/// AS2 `OrderedCollection` of the relay outbox (§5.4.5 example shape).
///
/// Spec: §5.4.5
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OutboxCollection {
    #[serde(rename = "type")]
    kind: &'static str,
    id: String,
    total_items: i64,
    first: String,
}

/// AS2 `OrderedCollectionPage` of the relay outbox (§5.4.5).
///
/// Spec: §5.4.5
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OutboxPage {
    #[serde(rename = "type")]
    kind: &'static str,
    id: String,
    part_of: String,
    ordered_items: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prev: Option<String>,
}

/// AS2 `OrderedCollection` with only `id` and `totalItems` (privacy, like the
/// club followers collection).
///
/// Spec: §5.2, §5.4.5
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CollectionInfo {
    #[serde(rename = "type")]
    kind: &'static str,
    id: String,
    total_items: i64,
}

/// `GET /relay/outbox` – `OrderedCollection` with `totalItems` and `first`;
/// `?page=N` – `OrderedCollectionPage` with at most 20 relay `Announce`
/// activities of upcoming public events, `next`/`prev` when present, invalid
/// page → `404` (§5.4.5). Protocol route: always AS2 JSON.
///
/// Spec: §5.2 URL scheme, §5.4.5, §5.5.3
pub async fn relay_outbox(
    Query(params): Query<HashMap<String, String>>,
    data: FedData,
) -> Result<Response> {
    let relay = find_actor_by_slug(&data.db, "relay")
        .await?
        .ok_or(Error::NotFound)?;
    let base = data.config.base_url();
    let outbox_id = format!("{base}/relay/outbox");
    let now = now_rfc3339();
    let total = count_upcoming_public_events(&data.db, &now).await?;
    let Some(page_raw) = params.get("page") else {
        let collection = OutboxCollection {
            kind: "OrderedCollection",
            id: outbox_id.clone(),
            total_items: total,
            first: format!("{outbox_id}?page=1"),
        };
        return json_response(
            &WithContext::new(
                collection,
                serde_json::json!("https://www.w3.org/ns/activitystreams"),
            ),
            ACTIVITY_JSON,
        );
    };
    let page: i64 = page_raw.parse().map_err(|_| Error::NotFound)?;
    let max_page = ((total + PAGE_SIZE - 1) / PAGE_SIZE).max(1);
    if page < 1 || page > max_page {
        return Err(Error::NotFound); // invalid page (§5.4.5)
    }
    let events =
        list_upcoming_public_events_page(&data.db, &now, PAGE_SIZE, (page - 1) * PAGE_SIZE).await?;
    let mut ordered_items = Vec::with_capacity(events.len());
    for event in &events {
        let event_ap_id = format!("{base}/e/{}", event.uuid);
        ordered_items.push(announce_activity(&relay, &base, &event.uuid, &event_ap_id));
    }
    let page_doc = OutboxPage {
        kind: "OrderedCollectionPage",
        id: format!("{outbox_id}?page={page}"),
        part_of: outbox_id.clone(),
        ordered_items,
        next: (page < max_page).then(|| format!("{outbox_id}?page={}", page + 1)),
        prev: (page > 1).then(|| format!("{outbox_id}?page={}", page - 1)),
    };
    json_response(
        &WithContext::new(
            page_doc,
            serde_json::json!("https://www.w3.org/ns/activitystreams"),
        ),
        ACTIVITY_JSON,
    )
}

/// `GET /relay/followers` – `OrderedCollection` with only `id` and
/// `totalItems` (privacy, no list).
///
/// Spec: §5.2 URL scheme, §5.4.5, §5.5.3
pub async fn relay_followers(data: FedData) -> Result<Response> {
    let relay = find_actor_by_slug(&data.db, "relay")
        .await?
        .ok_or(Error::NotFound)?;
    let total = count_followers(&data.db, relay.id).await?;
    let collection = CollectionInfo {
        kind: "OrderedCollection",
        id: format!("{}/relay/followers", data.config.base_url()),
        total_items: total,
    };
    json_response(
        &WithContext::new(
            collection,
            serde_json::json!("https://www.w3.org/ns/activitystreams"),
        ),
        ACTIVITY_JSON,
    )
}

/// `GET /relay/announces/{uuid}` – the relay's `Announce` of the event, with
/// the event **by URI** (Mobilizon re-fetches it and checks `attributedTo`,
/// §5.5.3 [Conv]). Content negotiation per §5.2: AS2 → the Announce with
/// `Content-Type: application/activity+json`, browser → `303` to the web UI
/// event URL. Status table (§5.2): unknown event or pending/rejected club →
/// `404`; suspended club → AS2 `403`, browser `303`; deleted event or deleted
/// club → AS2 `410` with a `Tombstone` (`formerType: "Announce"`, `deleted`
/// when known), browser `303`.
///
/// Spec: §5.2 URL scheme + status table, §5.4.5 Activity ids, §5.5.3 Relay
pub async fn relay_announce(
    Path(uuid): Path<String>,
    headers: HeaderMap,
    data: FedData,
) -> Result<Response> {
    use crate::db::actors::find_actor_by_id;

    let as2 = accepts_activity_json(&headers);
    let Some(event) = find_event_by_uuid(&data.db, &uuid).await? else {
        return Err(Error::NotFound);
    };
    let Some(club) = find_actor_by_id(&data.db, event.actor_id).await? else {
        return Err(Error::NotFound);
    };
    let Some(relay) = find_actor_by_slug(&data.db, "relay").await? else {
        return Err(Error::NotFound);
    };
    let base = data.config.base_url();
    let web_redirect =
        || Ok(axum::response::Redirect::to(&data.config.web_event_url(&uuid)).into_response());
    match club.status.as_str() {
        "active" => {
            if event.deleted.is_some() {
                if as2 {
                    announce_tombstone_response(&data.config.base_url(), &event)
                } else {
                    web_redirect()
                }
            } else if as2 {
                let event_ap_id = format!("{base}/e/{uuid}");
                let announce = announce_activity(&relay, &base, &uuid, &event_ap_id);
                json_response(
                    &WithContext::new(
                        announce,
                        serde_json::json!("https://www.w3.org/ns/activitystreams"),
                    ),
                    ACTIVITY_JSON,
                )
            } else {
                web_redirect()
            }
        }
        "suspended" => {
            if as2 {
                forbidden_response(&club)
            } else {
                web_redirect()
            }
        }
        "deleted" => {
            if as2 {
                announce_tombstone_response(&base, &event)
            } else {
                web_redirect()
            }
        }
        // pending, rejected, unknown → 404 (§5.2).
        _ => Err(Error::NotFound),
    }
}

/// AS2 `Tombstone` for a deleted relay `Announce`, answered `410 Gone`
/// (§5.2 status table: a deleted event's relay `Announce` answers `410`).
///
/// Spec: §5.2 status table, §5.5.3
fn announce_tombstone_response(
    base_url: &str,
    event: &crate::db::models::Event,
) -> Result<Response> {
    use axum::http::StatusCode;

    #[derive(Serialize)]
    struct Tombstone {
        #[serde(rename = "type")]
        kind: &'static str,
        id: String,
        #[serde(rename = "formerType")]
        former_type: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        deleted: Option<String>,
    }
    let tombstone = Tombstone {
        kind: "Tombstone",
        id: format!("{base_url}/relay/announces/{}", event.uuid),
        former_type: "Announce",
        deleted: event.deleted.clone(),
    };
    let mut response = json_response(
        &WithContext::new(
            tombstone,
            serde_json::json!("https://www.w3.org/ns/activitystreams"),
        ),
        ACTIVITY_JSON,
    )?;
    *response.status_mut() = StatusCode::GONE;
    Ok(response)
}
