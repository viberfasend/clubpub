//! A remote actor: the `remote_actor` cache table wrapped as the federation
//! library's `Object`/`Actor`, so `ObjectId::dereference` reads the cache
//! first and only fetches over HTTP when the row is missing or stale
//! (`last_refreshed_at`, 24 h / 20 s in debug) – and `from_json` upserts the
//! row whenever the library fetches an actor (spec §5.5.4, §5.13).
//!
//! Spec: §5.3 `remote_actor`, §5.5.4 (key fetch, forced refetch), §5.13

use crate::db::models::RemoteActor as RemoteActorRow;
use crate::domain::remote_actor::{
    find_by_id, row_from_json, upsert, EndpointsJson, RemoteActorJson,
};
use crate::error::Error;
use crate::state::AppState;
use activitypub_federation::config::Data;
use activitypub_federation::protocol::public_key::PublicKey;
use activitypub_federation::traits::{Actor, Object};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use url::Url;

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

    /// Builds the row from fetched actor JSON (delegates to the domain
    /// layer, which also strips markup from the name, §5.11.4).
    ///
    /// Spec: §5.3 `remote_actor` (upsert on fetch), §5.11.4, §5.5.4
    pub fn from_json_value(json: &RemoteActorJson) -> RemoteActorRow {
        row_from_json(json)
    }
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
        let row = find_by_id(data, object_id.as_str()).await?;
        row.map(RemoteActor::new).transpose()
    }

    async fn delete(self, data: &Data<AppState>) -> Result<(), Error> {
        // Fetch returned 410/Tombstone: purge the sender's data
        // (spec §5.5.1 Delete, §5.5.4 coverage table).
        crate::domain::remote_actor::delete(data, &self.row.id).await?;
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
        let row = upsert(data, &json).await?;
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
