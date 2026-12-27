//! Remote actor cache (the `remote_actor` table): find, upsert on fetch,
//! touch, delete. The federation layer's `Object`/`Actor` impls, the inbox
//! worker and the API call these instead of querying directly (issue #32,
//! ADR 0009).
//!
//! Spec: §5.3 `remote_actor`, §5.5.4, §5.13

use crate::db::models::RemoteActor as RemoteActorRow;
use crate::domain::error::{DomainError, DomainResult};
use crate::federation::FedData;
use activitypub_federation::protocol::public_key::PublicKey;
use chrono::Utc;
use url::Url;

/// Protocol JSON of a remote actor (Person, Application, Group, …) [Spec].
///
/// Spec: §5.4 (actor objects), §5.3 `remote_actor` columns
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteActorJson {
    #[serde(rename = "type")]
    pub kind: String,
    pub id: Url,
    #[serde(default)]
    pub preferred_username: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    pub inbox: Url,
    #[serde(default)]
    pub endpoints: Option<EndpointsJson>,
    #[serde(default)]
    pub public_key: Option<PublicKey>,
}

/// `endpoints` of an actor, only `sharedInbox` is used [Spec 7.1.3].
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointsJson {
    #[serde(default)]
    pub shared_inbox: Option<Url>,
}

/// RFC 3339 UTC timestamp of now (storage convention, §5.3).
pub fn now_rfc3339() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Builds the row from fetched actor JSON. The name is stored as plain
/// text (markup stripped, §5.11.4) – remote display names may contain
/// HTML, but they are shown as text.
///
/// Spec: §5.3 `remote_actor` (upsert on fetch), §5.11.4, §5.5.4
pub fn row_from_json(json: &RemoteActorJson) -> RemoteActorRow {
    let now = now_rfc3339();
    RemoteActorRow {
        id: json.id.to_string(),
        kind: json.kind.clone(),
        preferred_username: json.preferred_username.clone(),
        name: json
            .name
            .as_deref()
            .map(crate::domain::text::plain_text_from_remote)
            .filter(|n| !n.is_empty()),
        inbox: json.inbox.to_string(),
        shared_inbox: json
            .endpoints
            .as_ref()
            .and_then(|e| e.shared_inbox.as_ref())
            .map(|u| u.to_string()),
        public_key_id: json.public_key.as_ref().map(|k| k.id.clone()),
        public_key_pem: json.public_key.as_ref().map(|k| k.public_key_pem.clone()),
        fetched_at: now.clone(),
        last_used_at: now,
    }
}

/// Finds a remote actor by id (URI).
///
/// Spec: §5.3 `remote_actor`, §5.5.4 step 3 (unknown actor)
pub async fn find_by_id(data: &FedData, id: &str) -> DomainResult<Option<RemoteActorRow>> {
    sqlx::query_as::<_, RemoteActorRow>("SELECT * FROM remote_actor WHERE id = ?")
        .bind(id)
        .fetch_optional(&data.db)
        .await
        .map_err(DomainError::internal)
}

/// Inserts or updates the `remote_actor` row from fetched actor JSON
/// (`fetched_at` = now; `last_used_at` is kept on update).
///
/// Spec: §5.3 `remote_actor`, §5.5.4 (filled when the library fetches an actor)
pub async fn upsert(data: &FedData, json: &RemoteActorJson) -> DomainResult<RemoteActorRow> {
    let row = row_from_json(json);
    sqlx::query(
        "INSERT INTO remote_actor
            (id, kind, preferred_username, name, inbox, shared_inbox, public_key_id, public_key_pem, fetched_at, last_used_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (id) DO UPDATE SET
            kind = excluded.kind,
            preferred_username = excluded.preferred_username,
            name = excluded.name,
            inbox = excluded.inbox,
            shared_inbox = excluded.shared_inbox,
            public_key_id = excluded.public_key_id,
            public_key_pem = excluded.public_key_pem,
            fetched_at = excluded.fetched_at",
    )
    .bind(&row.id)
    .bind(&row.kind)
    .bind(&row.preferred_username)
    .bind(&row.name)
    .bind(&row.inbox)
    .bind(&row.shared_inbox)
    .bind(&row.public_key_id)
    .bind(&row.public_key_pem)
    .bind(&row.fetched_at)
    .bind(&row.last_used_at)
    .execute(&data.db)
    .await
    .map_err(DomainError::internal)?;
    find_by_id(data, &row.id)
        .await?
        .ok_or_else(|| DomainError::internal("remote_actor row missing after upsert"))
}

/// Sets `last_used_at` = now (the actor followed, wrote to an inbox, …).
///
/// Spec: §5.3 `remote_actor.last_used_at`, §5.13 (purge 30 days after)
pub async fn touch(data: &FedData, id: &str) -> DomainResult<()> {
    sqlx::query("UPDATE remote_actor SET last_used_at = ? WHERE id = ?")
        .bind(now_rfc3339())
        .bind(id)
        .execute(&data.db)
        .await
        .map_err(DomainError::internal)?;
    Ok(())
}

/// Deletes the `remote_actor` row, all follower rows, all inbox items and
/// all reactions of that actor (self-`Delete`, §5.5.1). Replies to the
/// actor stay, without its id and handle (§5.13.2).
///
/// Spec: §5.5.1 (Delete), §5.5.4 steps 3 and 6, §5.13.2
pub async fn delete(data: &FedData, id: &str) -> DomainResult<()> {
    sqlx::query("DELETE FROM follower WHERE remote_actor_id = ?")
        .bind(id)
        .execute(&data.db)
        .await
        .map_err(DomainError::internal)?;
    crate::db::inbox_items::delete_by_actor(&data.db, id)
        .await
        .map_err(DomainError::internal)?;
    crate::db::reactions::remove_by_actor(&data.db, id)
        .await
        .map_err(DomainError::internal)?;
    sqlx::query(
        "UPDATE note SET reply_to_actor_id = NULL, reply_to_handle = NULL
         WHERE reply_to_actor_id = ?",
    )
    .bind(id)
    .execute(&data.db)
    .await
    .map_err(DomainError::internal)?;
    sqlx::query("DELETE FROM remote_actor WHERE id = ?")
        .bind(id)
        .execute(&data.db)
        .await
        .map_err(DomainError::internal)?;
    Ok(())
}

/// Updates `remote_actor` from an `Update{actor}` activity if the actor is
/// known (spec §5.5.1). Only called by the inbound worker.
///
/// Spec: §5.5.1 (Update of an actor)
pub async fn update_if_known(data: &FedData, json: &RemoteActorJson) -> DomainResult<bool> {
    if find_by_id(data, json.id.as_str()).await?.is_none() {
        return Ok(false);
    }
    upsert(data, json).await?;
    Ok(true)
}

/// The `@user@host` handle of a remote actor, if its user name is known.
///
/// Spec: §5.10.5 Inbox item (`author.handle?`), §5.4.4 (`Mention` name)
pub fn handle(row: &RemoteActorRow) -> Option<String> {
    let username = row.preferred_username.as_deref()?;
    let host = Url::parse(&row.id).ok()?.host_str()?.to_owned();
    Some(format!("@{username}@{host}"))
}
