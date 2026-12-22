//! Outbox and collections of a club.
//!
//! Spec: §5.2 URL scheme

use crate::db::actors::count_followers;
use crate::db::models::Actor;
use crate::error::{Error, Result};
use crate::federation::actors::{club_access, ClubAccess};
use crate::federation::{json_response, FedData, ACTIVITY_JSON};
use activitypub_federation::kinds::collection::OrderedCollectionType;
use activitypub_federation::protocol::context::WithContext;
use axum::extract::Path;
use axum::response::Response;
use serde::Serialize;
use url::Url;

/// AS2 `OrderedCollection` with only `id` and `totalItems` – deliberately no
/// `orderedItems`/`first` (privacy) [Spec 5.3 permits omitting the items].
///
/// Spec: §5.2 (`/v/{slug}/followers`, `/v/{slug}/following`)
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CollectionInfo {
    #[serde(rename = "type")]
    kind: OrderedCollectionType,
    id: Url,
    total_items: i64,
}

/// Page size of the outbox pages (§5.4.5: at most 20 items).
///
/// Spec: §5.4.5
const PAGE_SIZE: i64 = 20;

/// AS2 `OrderedCollection` of the outbox (§5.4.5 example shape).
///
/// Spec: §5.4.5
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OutboxCollection {
    #[serde(rename = "type")]
    kind: &'static str,
    id: Url,
    total_items: i64,
    first: Url,
}

/// AS2 `OrderedCollectionPage` of the outbox (§5.4.5).
///
/// Spec: §5.4.5
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OutboxPage {
    #[serde(rename = "type")]
    kind: &'static str,
    id: Url,
    part_of: Url,
    ordered_items: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<Url>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prev: Option<Url>,
}

/// `GET /v/{slug}/outbox` – `OrderedCollection` with `totalItems` and `first`
/// [Spec 5.1]; `?page=N` – `OrderedCollectionPage` with at most 20
/// `Create{Event|Note}` activities with embedded objects, public and not
/// deleted, newest `published` first across both, `next`/`prev` when
/// present; an invalid page → `404` (§5.4.5). The §5.2 status table applies
/// (404/403/410 for non-active clubs).
///
/// Spec: §5.2 URL scheme + status table, §5.4.5 Outbox
pub async fn outbox(
    Path(slug): Path<String>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
    data: FedData,
) -> Result<Response> {
    use crate::db::outbox::{count_outbox_items, list_outbox_items, OutboxItem};
    use crate::federation::activities::{address_reply_author, create_activity};
    use crate::federation::objects::{event_object, note_object};
    use activitypub_federation::protocol::context::WithContext;

    let actor = match club_access(&data, &slug, None, false).await? {
        ClubAccess::Active(actor) => actor,
        ClubAccess::Denied(response) => return Ok(response),
    };
    let outbox_id = Url::parse(&format!("{}/outbox", actor.ap_id))
        .map_err(|err| Error::Internal(anyhow::anyhow!("invalid ap_id in database: {err}")))?;
    let total = count_outbox_items(&data.db, actor.id).await?;
    let Some(page_raw) = params.get("page") else {
        let first = Url::parse(&format!("{}/outbox?page=1", actor.ap_id))
            .map_err(|err| Error::Internal(anyhow::anyhow!("invalid ap_id in database: {err}")))?;
        let collection = OutboxCollection {
            kind: "OrderedCollection",
            id: outbox_id,
            total_items: total,
            first,
        };
        return json_response(
            &WithContext::new(
                collection,
                serde_json::json!("https://www.w3.org/ns/activitystreams"),
            ),
            crate::federation::ACTIVITY_JSON,
        );
    };
    let page: i64 = page_raw.parse().map_err(|_| Error::NotFound)?;
    let max_page = ((total + PAGE_SIZE - 1) / PAGE_SIZE).max(1);
    if page < 1 || page > max_page {
        return Err(Error::NotFound); // invalid page (§5.4.5)
    }
    let items = list_outbox_items(&data.db, actor.id, PAGE_SIZE, (page - 1) * PAGE_SIZE).await?;
    let mut ordered_items = Vec::with_capacity(items.len());
    for item in &items {
        ordered_items.push(match item {
            OutboxItem::Event(event) => {
                let ap_id = format!("{}/e/{}", data.config.base_url(), event.uuid);
                let object = event_object(event, &actor, &data.config)?;
                let value = serde_json::to_value(&object)
                    .map_err(|err| Error::Internal(anyhow::anyhow!("serialize event: {err}")))?;
                create_activity(&actor, &ap_id, &value)
            }
            OutboxItem::Note(note) => {
                let ap_id = format!("{}/n/{}", data.config.base_url(), note.uuid);
                let object = note_object(note, &actor, &data.config)?;
                let value = serde_json::to_value(&object)
                    .map_err(|err| Error::Internal(anyhow::anyhow!("serialize note: {err}")))?;
                address_reply_author(create_activity(&actor, &ap_id, &value), note)
            }
        });
    }
    let page_url = |n: i64| -> Result<Url> {
        Url::parse(&format!("{}/outbox?page={n}", actor.ap_id))
            .map_err(|err| Error::Internal(anyhow::anyhow!("invalid ap_id in database: {err}")))
    };
    let page_doc = OutboxPage {
        kind: "OrderedCollectionPage",
        id: page_url(page)?,
        part_of: outbox_id,
        ordered_items,
        next: (page < max_page).then(|| page_url(page + 1)).transpose()?,
        prev: (page > 1).then(|| page_url(page - 1)).transpose()?,
    };
    json_response(
        &WithContext::new(
            page_doc,
            serde_json::json!("https://www.w3.org/ns/activitystreams"),
        ),
        crate::federation::ACTIVITY_JSON,
    )
}

/// `GET /v/{slug}/followers` – only `totalItems`, no list (privacy),
/// answered as `application/activity+json`. The §5.2 status table applies:
/// active `200`, unknown/pending/rejected `404`, suspended `403`, deleted
/// `410` with `Tombstone`.
///
/// Spec: §5.2 URL scheme + status table, §5.3 `follower`
pub async fn followers(Path(slug): Path<String>, data: FedData) -> Result<Response> {
    let actor = match club_access(&data, &slug, None, false).await? {
        ClubAccess::Active(actor) => actor,
        ClubAccess::Denied(response) => return Ok(response),
    };
    let total = count_followers(&data.db, actor.id).await?;
    collection_response(&actor, "/followers", total)
}

/// `GET /v/{slug}/following` – only `totalItems`; clubs follow nobody, so it
/// is always 0. The §5.2 status table applies as for `followers`.
///
/// Spec: §5.2 URL scheme + status table
pub async fn following(Path(slug): Path<String>, data: FedData) -> Result<Response> {
    let actor = match club_access(&data, &slug, None, false).await? {
        ClubAccess::Active(actor) => actor,
        ClubAccess::Denied(response) => return Ok(response),
    };
    collection_response(&actor, "/following", 0)
}

/// Builds the `OrderedCollection` response (`@context`, `type`, `id`,
/// `totalItems`) with `Content-Type: application/activity+json`.
///
/// Spec: §5.2 URL scheme
fn collection_response(actor: &Actor, suffix: &str, total_items: i64) -> Result<Response> {
    let id = Url::parse(&format!("{}{suffix}", actor.ap_id))
        .map_err(|err| Error::Internal(anyhow::anyhow!("invalid ap_id in database: {err}")))?;
    let collection = CollectionInfo {
        kind: OrderedCollectionType::OrderedCollection,
        id,
        total_items,
    };
    json_response(
        &WithContext::new(
            collection,
            serde_json::json!("https://www.w3.org/ns/activitystreams"),
        ),
        ACTIVITY_JSON,
    )
}
