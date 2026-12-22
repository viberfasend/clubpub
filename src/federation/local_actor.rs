//! A local actor (club or relay) as the federation library's `Object`/`Actor`
//! types, so it can sign outgoing fetches (`signed_fetch_actor`) and send
//! activities (`SendActivityTask`).
//!
//! Spec: §5.5.4 (signed fetch), §5.6 (delivery), §5.3 Keys

use crate::db::actors::find_actor_by_ap_id;
use crate::db::models::Actor;
use crate::error::Error;
use crate::state::AppState;
use activitypub_federation::config::Data;
use activitypub_federation::traits::{Actor as ActorTrait, Object};
use async_trait::async_trait;
use url::Url;

/// A row of the `actor` table wrapped for the federation library, with the
/// URLs parsed once at construction (the library traits return `Url`, not
/// `Result`).
///
/// Spec: §5.3 `actor`, §5.4 Outgoing objects
#[derive(Debug, Clone)]
pub struct LocalActor {
    /// The database row.
    pub actor: Actor,
    id: Url,
    inbox: Url,
}

impl LocalActor {
    /// Wraps a database row; `ap_id` must be a valid absolute URL.
    ///
    /// Spec: §5.3 `actor.ap_id` (`{base_url}/v/{slug}` or `{base_url}/relay`)
    pub fn new(actor: Actor) -> Result<Self, Error> {
        let id = Url::parse(&actor.ap_id).map_err(|err| {
            Error::Internal(anyhow::anyhow!("invalid ap_id {}: {err}", actor.ap_id))
        })?;
        let inbox = Url::parse(&format!("{}/inbox", actor.ap_id)).map_err(|err| {
            Error::Internal(anyhow::anyhow!("invalid inbox of {}: {err}", actor.ap_id))
        })?;
        Ok(Self { actor, id, inbox })
    }
}

#[async_trait]
impl Object for LocalActor {
    type DataType = AppState;
    type Kind = serde_json::Value;
    type Error = Error;

    fn id(&self) -> &Url {
        &self.id
    }

    async fn read_from_id(object_id: Url, data: &Data<AppState>) -> Result<Option<Self>, Error> {
        let actor = find_actor_by_ap_id(&data.db, object_id.as_str()).await?;
        actor.map(LocalActor::new).transpose()
    }

    async fn into_json(self, data: &Data<AppState>) -> Result<serde_json::Value, Error> {
        let value: serde_json::Value = if self.actor.kind == "relay" {
            serde_json::to_value(crate::federation::actors::relay_from_actor(
                &self.actor,
                &data.config,
            )?)
            .map_err(|err| Error::Internal(err.into()))?
        } else {
            serde_json::to_value(crate::federation::actors::group_from_actor(
                &self.actor,
                &data.config,
            )?)
            .map_err(|err| Error::Internal(err.into()))?
        };
        Ok(value)
    }

    async fn verify(
        _json: &serde_json::Value,
        _expected_domain: &Url,
        _data: &Data<AppState>,
    ) -> Result<(), Error> {
        Ok(())
    }

    async fn from_json(_json: serde_json::Value, _data: &Data<AppState>) -> Result<Self, Error> {
        // Local actors are never received from a remote instance.
        Err(Error::BadRequest(
            "local actor cannot be received".to_owned(),
        ))
    }
}

impl ActorTrait for LocalActor {
    fn public_key_pem(&self) -> &str {
        &self.actor.public_key_pem
    }

    fn private_key_pem(&self) -> Option<String> {
        self.actor.private_key_pem.clone()
    }

    fn inbox(&self) -> Url {
        self.inbox.clone()
    }

    fn shared_inbox(&self) -> Option<Url> {
        None
    }
}
