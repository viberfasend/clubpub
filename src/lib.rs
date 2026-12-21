//! ClubPub – an ActivityPub platform for clubs.
//!
//! Every club is a `Group` actor with its own inbox and outbox. The single
//! source of truth for behaviour is `docs/spec.md`; references such as
//! "Spec: §5.5" point there.
//!
//! Markers in the code: **[Spec]** = W3C ActivityPub/AS2,
//! **[Conv]** = Mastodon or Mobilizon convention (spec §0.1, ADR 0007).

pub mod api;
pub mod cli;
pub mod clock;
pub mod config;
pub mod db;
pub mod delivery;
pub mod domain;
pub mod error;
pub mod federation;
pub mod feed_import;
pub mod feeds;
pub mod locale;
pub mod mail;
pub mod ratelimit;
pub mod state;
pub mod web;

use activitypub_federation::config::FederationConfig;
use axum::Router;

pub use config::Config;
pub use error::{Error, Result};
pub use state::AppState;

/// A fully wired application: router plus federation configuration.
pub struct App {
    /// HTTP router including `FederationMiddleware`.
    pub router: Router,
    /// Federation configuration (domain, HTTP client, signatures).
    pub federation: FederationConfig<AppState>,
}

/// Builds the application: open the database, run the startup steps
/// (domain guard, pre-migration backup, migrations, instance row sync),
/// create the relay actor if missing, configure federation, create the
/// router.
///
/// Spec: §5.7 Operations, §5.7.1 Startup order, §5.3 Keys (relay row on first
/// start)
pub async fn build(config: Config) -> anyhow::Result<App> {
    let pool = db::connect(&config.database_path()).await?;
    // §5.7.1 startup order: domain guard, pre-migration backup, migrations,
    // instance row sync – then the relay actor.
    db::startup::run(&pool, &config).await?;
    db::actors::ensure_relay(&pool, &config).await?;
    let state = AppState::new(config, pool);
    // §5.11.7/§5.7.1: an invalid [smtp] aborts the startup.
    crate::mail::init_transport(&state, &state.config)?;
    let federation = federation::config(state).await?;
    let router = web::routes::router(federation.clone());
    Ok(App { router, federation })
}
