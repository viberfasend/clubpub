//! A remote actor: the `remote_actor` cache table wrapped as the federation
//! library's `Object`/`Actor`, so `ObjectId::dereference` reads the cache
//! first and only fetches over HTTP when the row is missing or stale
//! (`last_refreshed_at`, 24 h / 20 s in debug) – and `from_json` upserts the
//! row whenever the library fetches an actor (spec §5.5.4, §5.13).
//!
//! Spec: §5.3 `remote_actor`, §5.5.4 (key fetch, forced refetch), §5.13

use crate::db::models::RemoteActor as RemoteActorRow;
use crate::error::Error;
use crate::state::AppState;
use activitypub_federation::config::Data;
use activitypub_federation::protocol::public_key::PublicKey;
use activitypub_federation::traits::{Actor, Object};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::SqlitePool;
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

/// A cached remote actor (row of `remote_actor`) as the library's `Object`.
///
/// Spec: §5.3 `remote_actor`, §5.5.4
#[derive(Debug, Clone)]
pub struct RemoteActor {
    /// The database row.
    pub row: RemoteActorRow,
    /// Public key PEM (empty string if the actor JSON had none).
    public_key_pem: String,
    id: Url,
    inbox: Url,
    shared_inbox: Option<Url>,
}

impl RemoteActor {
    /// Wraps a database row; parses the URLs once (the `Actor` trait returns
    /// `Url`, not `Result`).
    ///
    /// Spec: §5.3 `remote_actor`
    pub fn new(row: RemoteActorRow) -> Result<Self, Error> {
        let id = Url::parse(&row.id).map_err(|err| {
            Error::Internal(anyhow::anyhow!("invalid remote actor id {}: {err}", row.id))
        })?;
        let inbox = Url::parse(&row.inbox).map_err(|err| {
            Error::Internal(anyhow::anyhow!("invalid inbox of {}: {err}", row.id))
        })?;
        let shared_inbox = match &row.shared_inbox {
            Some(s) => Some(Url::parse(s).map_err(|err| {
                Error::Internal(anyhow::anyhow!("invalid shared inbox of {}: {err}", row.id))
            })?),
            None => None,
        };
        Ok(Self {
            public_key_pem: row.public_key_pem.clone().unwrap_or_default(),
            row,
            id,
            inbox,
            shared_inbox,
        })
    }

    /// Builds the row from fetched actor JSON. The name is stored as plain
    /// text (markup stripped, §5.11.4) – remote display names may contain
    /// HTML, but they are shown as text.
    ///
    /// Spec: §5.3 `remote_actor` (upsert on fetch), §5.11.4, §5.5.4
    pub fn from_json_value(json: &RemoteActorJson) -> RemoteActorRow {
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
}

/// RFC 3339 UTC timestamp of now (storage convention, §5.3).
pub fn now_rfc3339() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

#[async_trait]
impl Object for RemoteActor {
    type DataType = AppState;
    type Kind = RemoteActorJson;
    type Error = Error;

    fn last_refreshed_at(&self) -> Option<DateTime<Utc>> {
        DateTime::parse_from_rfc3339(&self.row.fetched_at)
            .ok()
            .map(|d| d.with_timezone(&Utc))
    }

    async fn read_from_id(object_id: Url, data: &Data<AppState>) -> Result<Option<Self>, Error> {
        let row = find_remote_actor(&data.db, object_id.as_str()).await?;
        row.map(RemoteActor::new).transpose()
    }

    async fn delete(self, data: &Data<AppState>) -> Result<(), Error> {
        // Fetch returned 410/Tombstone: purge the sender's data
        // (spec §5.5.1 Delete, §5.5.4 coverage table).
        delete_remote_actor(&data.db, &self.row.id).await?;
        Ok(())
    }

    async fn into_json(self, _data: &Data<AppState>) -> Result<RemoteActorJson, Error> {
        Ok(RemoteActorJson {
            kind: self.row.kind.clone(),
            id: self.id.clone(),
            preferred_username: self.row.preferred_username.clone(),
            name: self.row.name.clone(),
            inbox: self.inbox.clone(),
            endpoints: self.shared_inbox.clone().map(|shared_inbox| EndpointsJson {
                shared_inbox: Some(shared_inbox),
            }),
            public_key: self.row.public_key_id.clone().map(|key_id| PublicKey {
                id: key_id,
                owner: self.id.clone(),
                public_key_pem: self.public_key_pem.clone(),
            }),
        })
    }

    async fn verify(
        json: &RemoteActorJson,
        expected_domain: &Url,
        _data: &Data<AppState>,
    ) -> Result<(), Error> {
        // The fetched actor's id must be on the host it was fetched from.
        if json.id.domain() != expected_domain.domain() {
            return Err(Error::Federation(
                activitypub_federation::error::Error::UrlVerificationError(
                    "actor id domain differs from fetch url",
                ),
            ));
        }
        if json.inbox.domain() != json.id.domain() {
            return Err(Error::Federation(
                activitypub_federation::error::Error::UrlVerificationError(
                    "actor inbox domain differs from actor domain",
                ),
            ));
        }
        Ok(())
    }

    async fn from_json(json: RemoteActorJson, data: &Data<AppState>) -> Result<Self, Error> {
        let row = upsert_remote_actor(&data.db, &json).await?;
        RemoteActor::new(row)
    }
}

impl Actor for RemoteActor {
    fn id(&self) -> Url {
        self.id.clone()
    }

    fn public_key_pem(&self) -> &str {
        &self.public_key_pem
    }

    fn private_key_pem(&self) -> Option<String> {
        None
    }

    fn inbox(&self) -> Url {
        self.inbox.clone()
    }

    fn shared_inbox(&self) -> Option<Url> {
        self.shared_inbox.clone()
    }
}

/// Finds a remote actor by id (URI).
///
/// Spec: §5.3 `remote_actor`, §5.5.4 step 3 (unknown actor)
pub async fn find_remote_actor(
    pool: &SqlitePool,
    id: &str,
) -> Result<Option<RemoteActorRow>, sqlx::Error> {
    sqlx::query_as::<_, RemoteActorRow>("SELECT * FROM remote_actor WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// The `@user@host` handle of a remote actor, if its user name is known.
///
/// Spec: §5.10.5 Inbox item (`author.handle?`), §5.4.4 (`Mention` name)
pub fn remote_handle(row: &RemoteActorRow) -> Option<String> {
    let username = row.preferred_username.as_deref()?;
    let host = Url::parse(&row.id).ok()?.host_str()?.to_owned();
    Some(format!("@{username}@{host}"))
}

/// Inserts or updates the `remote_actor` row from fetched actor JSON
/// (`fetched_at` = now; `last_used_at` is kept on update).
///
/// Spec: §5.3 `remote_actor`, §5.5.4 (filled when the library fetches an actor)
pub async fn upsert_remote_actor(
    pool: &SqlitePool,
    json: &RemoteActorJson,
) -> Result<RemoteActorRow, sqlx::Error> {
    let row = RemoteActor::from_json_value(json);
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
    .execute(pool)
    .await?;
    find_remote_actor(pool, &row.id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

/// Sets `last_used_at` = now (the actor followed, wrote to an inbox, …).
///
/// Spec: §5.3 `remote_actor.last_used_at`, §5.13 (purge 30 days after)
pub async fn touch_remote_actor(pool: &SqlitePool, id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE remote_actor SET last_used_at = ? WHERE id = ?")
        .bind(now_rfc3339())
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Deletes the `remote_actor` row, all follower rows, all inbox items and
/// all reactions of that actor (self-`Delete`, §5.5.1; also called on a
/// fetched `410` via [`Object::delete`]). Replies to the actor stay, without
/// its id and handle (§5.13.2).
///
/// Spec: §5.5.1 (Delete), §5.5.4 steps 3 and 6, §5.13.2
pub async fn delete_remote_actor(pool: &SqlitePool, id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM follower WHERE remote_actor_id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    crate::db::inbox_items::delete_by_actor(pool, id).await?;
    crate::db::reactions::remove_by_actor(pool, id).await?;
    sqlx::query(
        "UPDATE note SET reply_to_actor_id = NULL, reply_to_handle = NULL
         WHERE reply_to_actor_id = ?",
    )
    .bind(id)
    .execute(pool)
    .await?;
    sqlx::query("DELETE FROM remote_actor WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Updates `remote_actor` from an `Update{actor}` activity if the actor is
/// known (spec §5.5.1). Only called by the inbound worker.
///
/// Spec: §5.5.1 (Update of an actor)
pub async fn update_remote_actor(
    pool: &SqlitePool,
    json: &RemoteActorJson,
) -> Result<bool, sqlx::Error> {
    let existing = find_remote_actor(pool, json.id.as_str()).await?;
    if existing.is_none() {
        return Ok(false);
    }
    upsert_remote_actor(pool, json).await?;
    Ok(true)
}
