//! Entry point of the ClubPub binary: parses the command line (§5.7.1) and
//! dispatches to `clubpub::cli::run`.
//!
//! Usage: `clubpub [serve] [CONFIG]`, `clubpub healthcheck|backup|admin|club|domain-block …`
//! Spec: §5.7.1 Operations

use clap::Parser;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    clubpub::cli::run(clubpub::cli::Cli::parse()).await
}
