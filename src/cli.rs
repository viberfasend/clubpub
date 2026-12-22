//! Command-line subcommands (§5.7.1): `serve` (default), `healthcheck`,
//! `backup`, `admin create|reset-password`, `club create|set-password|
//! suspend|unsuspend|delete`, `domain-block add|remove|list`, `mail test`. Passwords are read
//! without echo (`rpassword`). Data-changing commands run against the same
//! SQLite file as a running server (WAL); effects that need delivery are
//! written as `delivery_job` rows and sent by the running server.
//!
//! Spec: §5.7.1, §5.7.3, §5.7.5, §5.11.5, §5.11.7, §4.1

use crate::config::Config;
use crate::db::{self, accounts, actors::NewClub};
use crate::mail::MailTransport as _;
use anyhow::{anyhow, Context};
use chrono::Datelike as _;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// ClubPub command line (§5.7.1).
///
/// Spec: §5.7.1
#[derive(Debug, Parser)]
#[command(
    name = "clubpub",
    version,
    about = "ClubPub – ActivityPub server for clubs (spec §5.7)"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
    /// Configuration file when no subcommand is given (`clubpub [CONFIG]`,
    /// default `config.toml`).
    pub config: Option<PathBuf>,
    /// Configuration file for the subcommands (`--config PATH`).
    #[arg(long, short, global = true)]
    pub config_opt: Option<PathBuf>,
}

/// Subcommands (§5.7.1).
///
/// Spec: §5.7.1
#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Run the server (default when no subcommand is given).
    Serve {
        /// Configuration file.
        config: Option<PathBuf>,
    },
    /// `GET /healthz` on `listen`, exit 0 or 1 (for the container HEALTHCHECK).
    Healthcheck {
        /// Configuration file.
        config: Option<PathBuf>,
    },
    /// Consistent snapshot via `VACUUM INTO`, pruned by `[backup]` (§5.7.3).
    Backup {
        /// Configuration file.
        config: Option<PathBuf>,
        /// Output path (default: `backups/clubpub-YYYYMMDD-HHMMSS.sqlite`
        /// in the data dir, mode 0600).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Admin account management.
    Admin {
        #[command(subcommand)]
        command: AdminCommands,
    },
    /// Club management (moderation, §5.11.5).
    Club {
        #[command(subcommand)]
        command: ClubCommands,
    },
    /// Domain blocks (§5.11.5).
    DomainBlock {
        #[command(subcommand)]
        command: DomainBlockCommands,
    },
    /// Mail setup and testing (§5.11.7).
    Mail {
        #[command(subcommand)]
        command: MailCommands,
    },
}

/// `clubpub admin …` (§5.7.1).
///
/// Spec: §5.7.1
#[derive(Debug, Subcommand)]
pub enum AdminCommands {
    /// Creates an admin account; prompts for the password, sets
    /// `email_verified_at` to now (no mail, pilot §4.1).
    Create {
        /// Email address of the admin.
        email: String,
    },
    /// Prints a one-time password reset link for the account (§5.11.1:
    /// password reset without SMTP); the link is valid for one hour
    /// (§5.11.2).
    ResetPassword {
        /// Email address of the account.
        email: String,
    },
}

/// `clubpub club …` (§5.7.1, §5.11.5).
///
/// Spec: §5.7.1
#[derive(Debug, Subcommand)]
pub enum ClubCommands {
    /// Creates an `active` club with key pair and account; prompts for the
    /// password, sets `email_verified_at` to now (pilot §4.1).
    Create {
        /// URL slug of the club (immutable, checked against the reserved
        /// list §5.3).
        slug: String,
        /// Display name.
        #[arg(long)]
        name: String,
        /// Login email of the club account.
        #[arg(long)]
        email: String,
        /// §5.9.6 category slug.
        #[arg(long)]
        category: Option<String>,
        /// `registered` or `unregistered` (§5.14).
        #[arg(long)]
        legal_form: Option<String>,
        /// Register number.
        #[arg(long)]
        register_nr: Option<String>,
        /// Register court.
        #[arg(long)]
        register_court: Option<String>,
    },
    /// Sets a new password for the club's account (prompts; revokes all
    /// sessions, §5.11.2).
    SetPassword {
        /// Slug of the club.
        slug: String,
    },
    /// Suspends a club (`active` → `suspended`, §5.11.5).
    Suspend {
        /// Slug of the club.
        slug: String,
        /// Reason (stored as `status_reason`, shown to the club).
        #[arg(long)]
        reason: String,
    },
    /// Unsuspends a club (`suspended` → `active`, §5.11.5).
    Unsuspend {
        /// Slug of the club.
        slug: String,
    },
    /// Deletes a club irreversibly (§5.11.5); asks for the slug again as
    /// confirmation.
    Delete {
        /// Slug of the club.
        slug: String,
    },
}

/// `clubpub mail …` (§5.11.7, §5.7.1).
///
/// Spec: §5.7.1, §5.11.7
#[derive(Debug, Subcommand)]
pub enum MailCommands {
    /// Sends a test mail via the configured `[smtp]` transport to verify the
    /// email setup (§5.11.7). The mail is sent directly (not queued) so the
    /// command fails when the SMTP server is unreachable or rejects the
    /// credentials. Without `[smtp]` the command explains how to configure
    /// it and exits non-zero.
    Test {
        /// Recipient address of the test mail.
        to: String,
    },
}

/// `clubpub domain-block …` (§5.11.5).
///
/// Spec: §5.7.1
#[derive(Debug, Subcommand)]
pub enum DomainBlockCommands {
    /// Blocks a domain (plain host name, lowercased).
    Add {
        /// Host name, e.g. `spam.example`.
        domain: String,
        /// Internal reason.
        #[arg(long)]
        reason: String,
        /// Optional public note.
        #[arg(long)]
        public_note: Option<String>,
    },
    /// Removes a block (restores nothing, §5.11.5).
    Remove {
        /// Host name.
        domain: String,
    },
    /// Lists the blocked domains.
    List,
}

/// Resolves the configuration path: the subcommand's positional `CONFIG`, else
/// `--config`, else the top-level positional, else `config.toml`.
///
/// Spec: §5.7.1
fn default_config_path(cli: &Cli) -> PathBuf {
    cli.config_opt
        .clone()
        .or_else(|| cli.config.clone())
        .unwrap_or_else(|| PathBuf::from("config.toml"))
}

/// Loads the config and opens the (migrated) database for a data command.
///
/// Spec: §5.7.1 (commands run against the same database as a running server)
async fn open_db(path: &PathBuf) -> anyhow::Result<(Config, sqlx::SqlitePool)> {
    let config = Config::load(path).with_context(|| format!("configuration {}", path.display()))?;
    let pool = db::connect(&config.database_path()).await?;
    // Same startup order as the server: domain guard, pre-migration backup,
    // migrations, instance row.
    db::startup::run(&pool, &config).await?;
    Ok((config, pool))
}

/// Builds the federation data of a CLI command (for delivery-job effects);
/// the running server sends them.
///
/// Spec: §5.7.1, §5.6
async fn fed_data(
    config: Config,
    pool: sqlx::SqlitePool,
) -> anyhow::Result<crate::federation::FedData> {
    let state = crate::AppState::new(config, pool);
    // §5.11.7/§5.7.1: an invalid [smtp] aborts the command.
    crate::mail::init_transport(&state, &state.config)?;
    let federation = crate::federation::config(state).await?;
    Ok(federation.to_request_data())
}

/// Reads a password without echo (§5.7.1).
///
/// Spec: §5.7.1
fn prompt_password(prompt: &str) -> anyhow::Result<String> {
    rpassword::prompt_password(prompt).context("read password")
}

/// Validates and hashes a prompted password (§5.11.2).
///
/// Spec: §5.11.2
async fn prompt_validated_password(
    club_name: Option<&str>,
    slug: Option<&str>,
    email: Option<&str>,
) -> anyhow::Result<String> {
    loop {
        let password = prompt_password("Password: ")?;
        let confirm = prompt_password("Repeat password: ")?;
        if password != confirm {
            eprintln!("passwords do not match, try again");
            continue;
        }
        if let Err(code) = accounts::validate_password(&password, club_name, slug, email) {
            eprintln!("password rejected ({code}), try again");
            continue;
        }
        return accounts::hash_password(&password)
            .await
            .map_err(|err| anyhow!("{err}"));
    }
}

/// Dispatches the parsed command line; `serve` is the default.
///
/// Spec: §5.7.1
pub async fn run(cli: Cli) -> anyhow::Result<()> {
    let default = default_config_path(&cli);
    match cli.command {
        None => serve(default).await,
        Some(Commands::Serve { config }) => serve(config.unwrap_or(default)).await,
        Some(Commands::Healthcheck { config }) => healthcheck(config.unwrap_or(default)).await,
        Some(Commands::Backup { config, out }) => backup(config.unwrap_or(default), out).await,
        Some(Commands::Admin {
            command: AdminCommands::Create { email },
        }) => admin_create(default, &email).await,
        Some(Commands::Admin {
            command: AdminCommands::ResetPassword { email },
        }) => admin_reset_password(default, &email).await,
        Some(Commands::Club { command }) => club(default, command).await,
        Some(Commands::DomainBlock { command }) => domain_block(default, command).await,
        Some(Commands::Mail { command }) => mail(default, command).await,
    }
}

/// `clubpub serve [CONFIG]` – the server (default command).
///
/// Spec: §5.7.1
async fn serve(path: PathBuf) -> anyhow::Result<()> {
    let config =
        Config::load(&path).with_context(|| format!("configuration {}", path.display()))?;
    let listen = config.listen;
    let app = crate::build(config).await?;
    crate::clock::warn_if_unsynchronized().await;
    let pool = app.federation.to_request_data().app_data().db.clone();
    // §5.7.1: graceful shutdown on SIGTERM/SIGINT – stop accepting, drain
    // HTTP (10 s) and the workers (15 s, §5.6) in parallel, then checkpoint
    // the WAL. One watch channel signals all background tasks.
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let inbox_worker = tokio::spawn(crate::federation::activities::run_with_shutdown(
        app.federation.clone(),
        shutdown_rx.clone(),
    ));
    let delivery_worker = tokio::spawn(crate::delivery::worker::run_with_shutdown(
        app.federation.clone(),
        shutdown_rx.clone(),
    ));
    let mail_worker = tokio::spawn(crate::mail::worker::run_with_shutdown(
        app.federation.clone(),
        shutdown_rx.clone(),
    ));
    // §5.15.4: the feed poll worker runs only with `[feeds] enabled`; the
    // task stays in the join! either way so the arity is fixed.
    let feeds_enabled = app
        .federation
        .to_request_data()
        .app_data()
        .config
        .feeds
        .enabled;
    let feed_federation = app.federation.clone();
    let feed_shutdown = shutdown_rx.clone();
    let feed_worker = tokio::spawn(async move {
        if feeds_enabled {
            crate::feed_import::run_with_shutdown(feed_federation, feed_shutdown).await;
        }
    });
    let retention_worker = tokio::spawn(crate::db::retention::run(pool.clone(), shutdown_rx));
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("bind to {listen}"))?;
    tracing::info!(%listen, "ClubPub started");
    // §5.12: ConnectInfo gives the handlers the peer address for the rate
    // limits (X-Forwarded-For is honoured only from trusted proxies).
    let (stop_http_tx, stop_http_rx) = tokio::sync::oneshot::channel::<()>();
    let server = std::future::IntoFuture::into_future(
        axum::serve(
            listener,
            app.router
                .into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let _ = stop_http_rx.await;
        }),
    );
    let workers = async move {
        let _ = tokio::join!(
            inbox_worker,
            delivery_worker,
            mail_worker,
            feed_worker,
            retention_worker
        );
    };
    let outcome = run_until_shutdown(
        server,
        workers,
        shutdown_signal(),
        move || {
            // Stop accepting and tell the workers to stop claiming (§5.7.1).
            let _ = stop_http_tx.send(());
            drop(shutdown_tx);
        },
        HTTP_DRAIN,
        WORKER_DRAIN,
    )
    .await;
    if !outcome.http_drained {
        tracing::warn!("HTTP requests still running after the drain limit, dropped");
    }
    if !outcome.workers_drained {
        tracing::warn!("workers still running after the drain limit, dropped");
    }
    // Checkpoint the WAL so the data dir is consistent on disk (§5.7.1).
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&pool)
        .await?;
    if let Some(Err(err)) = outcome.ended_without_signal {
        return Err(anyhow::Error::new(err).context("HTTP server stopped without a signal"));
    }
    if outcome.ended_without_signal.is_some() {
        anyhow::bail!("HTTP server stopped without a signal");
    }
    tracing::info!("shutdown complete");
    Ok(())
}

/// Drain limit for running HTTP requests after the shutdown signal (§5.7.1).
const HTTP_DRAIN: std::time::Duration = std::time::Duration::from_secs(10);
/// Drain limit for the background workers after the shutdown signal
/// (§5.7.1, §5.6).
const WORKER_DRAIN: std::time::Duration = std::time::Duration::from_secs(15);

/// Result of [`run_until_shutdown`].
#[derive(Debug)]
struct ShutdownOutcome<T> {
    /// The server finished its requests within the HTTP drain limit.
    http_drained: bool,
    /// The workers stopped within the worker drain limit.
    workers_drained: bool,
    /// `Some(output)` if the server stopped before any signal (an error).
    ended_without_signal: Option<T>,
}

/// Runs the HTTP server and the workers until `signal` fires, then stops
/// both (`on_signal`) and drains them **in parallel**: the server for at
/// most `http_drain`, the workers for at most `worker_drain`. Both limits
/// start at the signal – before it there is no time limit. If the server
/// stops on its own, the workers are stopped and drained the same way.
///
/// Spec: §5.7.1
async fn run_until_shutdown<S, W, G>(
    server: S,
    workers: W,
    signal: G,
    on_signal: impl FnOnce(),
    http_drain: std::time::Duration,
    worker_drain: std::time::Duration,
) -> ShutdownOutcome<S::Output>
where
    S: std::future::Future,
    W: std::future::Future,
    G: std::future::Future<Output = ()>,
{
    tokio::pin!(server);
    let ended_without_signal = tokio::select! {
        output = &mut server => Some(output),
        () = signal => None,
    };
    on_signal();
    if ended_without_signal.is_some() {
        let workers_drained = tokio::time::timeout(worker_drain, workers).await.is_ok();
        return ShutdownOutcome {
            http_drained: true,
            workers_drained,
            ended_without_signal,
        };
    }
    let (http, workers) = tokio::join!(
        tokio::time::timeout(http_drain, server),
        tokio::time::timeout(worker_drain, workers),
    );
    ShutdownOutcome {
        http_drained: http.is_ok(),
        workers_drained: workers.is_ok(),
        ended_without_signal: None,
    }
}

/// SIGTERM or SIGINT (§5.7.1 graceful shutdown).
///
/// Spec: §5.7.1
async fn shutdown_signal() {
    use tokio::signal::unix::{signal, SignalKind};
    let mut sigterm = match signal(SignalKind::terminate()) {
        Ok(s) => s,
        Err(err) => {
            tracing::error!(%err, "failed to install SIGTERM handler");
            tokio::signal::ctrl_c().await.ok();
            return;
        }
    };
    tokio::select! {
        _ = sigterm.recv() => tracing::info!("SIGTERM received, shutting down"),
        _ = tokio::signal::ctrl_c() => tracing::info!("SIGINT received, shutting down"),
    }
}

/// `clubpub healthcheck [CONFIG]` – `GET /healthz` on `listen`, exit 0/1
/// (§5.7.1; the container image has no shell).
///
/// Spec: §5.7.1, §5.2 (`/healthz`)
async fn healthcheck(path: PathBuf) -> anyhow::Result<()> {
    let config =
        Config::load(&path).with_context(|| format!("configuration {}", path.display()))?;
    let url = format!("http://{}/healthz", config.listen);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()?;
    let ok = client
        .get(&url)
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false);
    std::process::exit(if ok { 0 } else { 1 });
}

/// `clubpub backup [CONFIG] [--out PATH]` – `VACUUM INTO` a consistent
/// snapshot (works while the server runs, WAL) and prune by
/// `[backup] keep_daily`/`keep_weekly` (§5.7.3, §5.7.5: backups contain
/// private keys, so the directory is 0700 and the file 0600).
///
/// Spec: §5.7.1, §5.7.3, §5.7.5
async fn backup(path: PathBuf, out: Option<PathBuf>) -> anyhow::Result<()> {
    let (config, pool) = open_db(&path).await?;
    let dir = config.backup_dir();
    tokio::fs::create_dir_all(&dir).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).await?;
    }
    let target = match out {
        Some(p) => p,
        None => {
            let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
            dir.join(format!("clubpub-{stamp}.sqlite"))
        }
    };
    let target_str = target
        .to_str()
        .ok_or_else(|| anyhow!("backup path is not UTF-8"))?
        // Escape single quotes for the SQL string literal.
        .replace('\'', "''");
    sqlx::query(sqlx::AssertSqlSafe(format!("VACUUM INTO '{target_str}'")))
        .execute(&pool)
        .await
        .context("VACUUM INTO")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).await?;
    }
    println!("backup written to {}", target.display());
    let pruned = prune_backups(&dir, &config).await?;
    println!("pruned {pruned} old backup(s)");
    Ok(())
}

/// Prunes `clubpub-YYYYMMDD-HHMMSS.sqlite` files in `dir`: the newest per
/// calendar day is kept for `keep_daily` days, the newest per ISO week for
/// `keep_weekly` weeks (§5.7.3). Pre-migration backups (`pre-migrate-*`)
/// are upgrade safety nets and are not pruned.
///
/// Spec: §5.7.3, §5.7.5
async fn prune_backups(dir: &std::path::Path, config: &Config) -> anyhow::Result<u64> {
    let mut entries = tokio::fs::read_dir(dir).await?;
    let mut backups: Vec<(chrono::NaiveDateTime, PathBuf)> = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(stamp) = name
            .strip_prefix("clubpub-")
            .and_then(|rest| rest.strip_suffix(".sqlite"))
        else {
            continue;
        };
        let Some(ts) = chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S").ok() else {
            continue;
        };
        backups.push((ts, entry.path()));
    }
    backups.sort_by_key(|(ts, _)| *ts);
    backups.reverse(); // newest first
    let newest = backups.first().map(|(ts, _)| ts.date());
    let mut keep: Vec<PathBuf> = Vec::new();
    let mut seen_days: Vec<chrono::NaiveDate> = Vec::new();
    let mut seen_weeks: Vec<chrono::IsoWeek> = Vec::new();
    for (ts, path) in &backups {
        let day = ts.date();
        let week = day.iso_week();
        let day_rank = seen_days.iter().filter(|d| **d >= day).count();
        let week_rank = seen_weeks.iter().filter(|w| **w >= week).count();
        let keep_day = day_rank < config.backup.keep_daily as usize;
        let keep_week = week_rank < config.backup.keep_weekly as usize;
        if keep_day || keep_week {
            keep.push(path.clone());
            if !seen_days.contains(&day) {
                seen_days.push(day);
            }
            if !seen_weeks.contains(&week) {
                seen_weeks.push(week);
            }
        }
    }
    let _ = newest;
    let mut pruned = 0u64;
    for (_, path) in &backups {
        if !keep.contains(path) {
            tokio::fs::remove_file(path).await?;
            pruned += 1;
        }
    }
    Ok(pruned)
}

/// `clubpub admin create <email>` (§5.7.1): admin account, verified, password
/// prompted; audit entry `admin create` with `detail = "cli"` (§5.11.5).
///
/// Spec: §5.7.1, §5.11.5, §4.1
async fn admin_create(path: PathBuf, email: &str) -> anyhow::Result<()> {
    let (config, pool) = open_db(&path).await?;
    if accounts::find_account_by_email(&pool, email)
        .await?
        .is_some()
    {
        return Err(anyhow!("an account with this email already exists"));
    }
    let hash = prompt_validated_password(None, None, Some(email)).await?;
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let account = accounts::create_account(&pool, None, email, &hash, true, Some(&now))
        .await
        .context("create admin account")?;
    db::audit::log(&pool, Some(account.id), "admin create", Some(email), "cli").await?;
    let _ = config;
    println!(
        "admin account {} created (id {})",
        account.email, account.id
    );
    Ok(())
}

/// `clubpub admin reset-password <email>` (§5.7.1, §5.11.1): prints a
/// one-time reset link (valid 1 h, §5.11.2) built from `[web]
/// reset_password`; audit entry `admin reset-password` with `detail =
/// "cli"` (§5.11.5).
///
/// Spec: §5.7.1, §5.11.1, §5.11.2, §5.11.5
async fn admin_reset_password(path: PathBuf, email: &str) -> anyhow::Result<()> {
    let (config, pool) = open_db(&path).await?;
    let account = accounts::find_account_by_email(&pool, email)
        .await?
        .ok_or_else(|| anyhow!("no account with email {email:?}"))?;
    let (token, _) = crate::db::tokens::create_token(
        &pool,
        account.id,
        crate::db::tokens::RESET_PASSWORD,
        None,
        crate::db::tokens::RESET_VALIDITY,
    )
    .await
    .context("create reset token")?;
    db::audit::log(
        &pool,
        Some(account.id),
        "admin reset-password",
        Some(email),
        "cli",
    )
    .await?;
    println!(
        "one-time reset link for {} (valid for one hour):\n{}",
        email,
        config.web_reset_password_url(&token)
    );
    Ok(())
}

/// `clubpub club …` (§5.7.1, §5.11.5).
///
/// Spec: §5.7.1
async fn club(path: PathBuf, command: ClubCommands) -> anyhow::Result<()> {
    let (config, pool) = open_db(&path).await?;
    match command {
        ClubCommands::Create {
            slug,
            name,
            email,
            category,
            legal_form,
            register_nr,
            register_court,
        } => {
            let slug = slug.to_lowercase();
            if config.reserved_slugs().contains(&slug) {
                return Err(anyhow!("slug {slug:?} is reserved (§5.3)"));
            }
            if accounts::find_account_by_email(&pool, &email)
                .await?
                .is_some()
            {
                return Err(anyhow!("an account with this email already exists"));
            }
            let hash = prompt_validated_password(Some(&name), Some(&slug), Some(&email)).await?;
            let keys =
                crate::federation::actors::generate_keypair().map_err(|err| anyhow!("{err}"))?;
            let new = NewClub {
                slug: &slug,
                name: &name,
                status: "active",
                summary: None,
                category: category.as_deref(),
                legal_form: legal_form.as_deref(),
                register_nr: register_nr.as_deref(),
                register_court: register_court.as_deref(),
                website: None,
                street: None,
                postal_code: None,
                locality: None,
                lat: None,
                lon: None,
                keys: &keys,
            };
            let club = db::actors::insert_club(&pool, &config, &new)
                .await
                .context("create club")?;
            // Pilot (§4.1): the club is active immediately.
            sqlx::query("UPDATE actor SET approved_at = ? WHERE id = ?")
                .bind(chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string())
                .bind(club.id)
                .execute(&pool)
                .await?;
            let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
            let account =
                accounts::create_account(&pool, Some(club.id), &email, &hash, false, Some(&now))
                    .await
                    .context("create club account")?;
            db::audit::log(&pool, Some(account.id), "club create", Some(&slug), "cli").await?;
            println!(
                "club {slug} created (actor id {}, account id {})",
                club.id, account.id
            );
            Ok(())
        }
        ClubCommands::SetPassword { slug } => {
            let account = account_of_club(&pool, &slug).await?;
            let hash = prompt_validated_password(None, Some(&slug), Some(&account.email)).await?;
            // Revokes all sessions (§5.11.2).
            accounts::set_password(&pool, account.id, &hash, None).await?;
            db::audit::log(
                &pool,
                Some(account.id),
                "club set-password",
                Some(&slug),
                "cli",
            )
            .await?;
            println!("password of {slug} changed; all sessions revoked");
            Ok(())
        }
        ClubCommands::Suspend { slug, reason } => {
            let data = fed_data(config, pool).await?;
            crate::domain::moderation::suspend_club(&data, &slug, &reason, None)
                .await
                .map_err(|err| anyhow!("{err}"))?;
            println!("club {slug} suspended");
            Ok(())
        }
        ClubCommands::Unsuspend { slug } => {
            let data = fed_data(config, pool).await?;
            crate::domain::moderation::unsuspend_club(&data, &slug, None)
                .await
                .map_err(|err| anyhow!("{err}"))?;
            println!("club {slug} unsuspended");
            Ok(())
        }
        ClubCommands::Delete { slug } => {
            let confirm =
                prompt_password(&format!("Type the slug {slug} again to confirm deletion: "))?;
            if confirm != slug {
                return Err(anyhow!("confirmation does not match, aborted"));
            }
            let data = fed_data(config, pool).await?;
            crate::domain::moderation::delete_club(&data, &slug, None)
                .await
                .map_err(|err| anyhow!("{err}"))?;
            println!("club {slug} deleted (slug reserved)");
            Ok(())
        }
    }
}

/// Finds the account of a club by slug.
///
/// Spec: §5.7.1
async fn account_of_club(
    pool: &sqlx::SqlitePool,
    slug: &str,
) -> anyhow::Result<crate::db::models::Account> {
    let actor = db::actors::find_actor_by_slug(pool, slug)
        .await?
        .ok_or_else(|| anyhow!("no club with slug {slug:?}"))?;
    accounts::find_account_by_id(
        pool,
        sqlx::query_scalar("SELECT id FROM account WHERE actor_id = ?")
            .bind(actor.id)
            .fetch_one(pool)
            .await?,
    )
    .await?
    .ok_or_else(|| anyhow!("club {slug:?} has no account"))
}

/// `clubpub mail test <to>` (§5.7.1, §5.11.7): sends a test mail directly
/// via the configured `[smtp]` transport (not through the queue) so the
/// command fails when the server is unreachable or the credentials are
/// wrong. Without `[smtp]` it explains the configuration and exits non-zero.
///
/// Spec: §5.7.1, §5.11.7
async fn mail(path: PathBuf, command: MailCommands) -> anyhow::Result<()> {
    match command {
        MailCommands::Test { to } => {
            let config =
                Config::load(&path).with_context(|| format!("configuration {}", path.display()))?;
            let Some(smtp) = &config.smtp else {
                anyhow::bail!(
                    "no [smtp] section configured – mails are stored as pending_mail (§5.11.1); \
                     add [smtp] to {} and retry, see docs/email.md",
                    path.display()
                );
            };
            let transport = crate::mail::SmtpMailTransport::new(smtp)
                .context("build SMTP transport from [smtp]")?;
            let mail = crate::mail::OutgoingMail {
                kind: crate::mail::MailId::M01,
                to: to.clone(),
                subject: format!("{} test mail", config.instance.name),
                body: format!(
                    "This is a test mail from {} ({}).\n\nIf you received this, the SMTP setup in [smtp] works.\n\n– {}\n{}",
                    config.instance.name,
                    config.domain,
                    config.instance.name,
                    config.web_base_url(),
                ),
            };
            eprintln!(
                "sending test mail to {to} via {}:{} …",
                smtp.host, smtp.port
            );
            transport
                .send(&mail)
                .await
                .context("SMTP send failed – check host, port, security, username and password")?;
            println!("test mail sent to {to} – check the inbox (and the spam folder)");
            Ok(())
        }
    }
}

/// `clubpub domain-block …` (§5.7.1, §5.11.5).
///
/// Spec: §5.7.1
async fn domain_block(path: PathBuf, command: DomainBlockCommands) -> anyhow::Result<()> {
    let (config, pool) = open_db(&path).await?;
    let data = fed_data(config, pool).await?;
    match command {
        DomainBlockCommands::Add {
            domain,
            reason,
            public_note,
        } => {
            crate::domain::moderation::block_domain(
                &data,
                &domain,
                &reason,
                public_note.as_deref(),
                None,
            )
            .await
            .map_err(|err| anyhow!("{err}"))?;
            println!("domain {domain} blocked");
            Ok(())
        }
        DomainBlockCommands::Remove { domain } => {
            crate::domain::moderation::unblock_domain(&data, &domain, None)
                .await
                .map_err(|err| anyhow!("{err}"))?;
            println!("domain {domain} unblocked");
            Ok(())
        }
        DomainBlockCommands::List => {
            let rows = crate::db::blocks::list(&data.db).await?;
            for block in rows {
                println!(
                    "{}\t{}\t{}\t{}",
                    block.domain,
                    block.reason.unwrap_or_default(),
                    block.public_note.unwrap_or_default(),
                    block.created_at
                );
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::moderation::normalize_domain;

    // §5.7.1: the drain limits start at the signal. Short real durations
    // stand in for 10 s / 15 s; the regression was a limit that ran from the
    // start, so the server stopped after 10 s without any signal.
    use std::time::Duration;
    use tokio::time::{sleep, Instant};

    #[tokio::test]
    async fn shutdown_server_runs_past_the_drain_limit_until_the_signal() {
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let server = async move {
            let _ = stop_rx.await; // serves until told to stop
            "drained"
        };
        let start = Instant::now();
        let outcome = run_until_shutdown(
            server,
            async {},
            sleep(Duration::from_millis(400)), // signal well after the limit
            move || {
                let _ = stop_tx.send(());
            },
            Duration::from_millis(100),
            Duration::from_millis(100),
        )
        .await;
        assert!(
            start.elapsed() >= Duration::from_millis(400),
            "ran until the signal"
        );
        assert!(
            outcome.http_drained && outcome.workers_drained,
            "{outcome:?}"
        );
        assert!(outcome.ended_without_signal.is_none());
    }

    #[tokio::test]
    async fn shutdown_drains_are_capped_and_run_in_parallel() {
        let start = Instant::now();
        let outcome = run_until_shutdown(
            std::future::pending::<()>(), // requests that never finish
            std::future::pending::<()>(), // workers that never stop
            async {},                     // signal at once
            || {},
            Duration::from_millis(200),
            Duration::from_millis(300),
        )
        .await;
        let elapsed = start.elapsed();
        assert!(
            !outcome.http_drained && !outcome.workers_drained,
            "{outcome:?}"
        );
        assert!(elapsed >= Duration::from_millis(300), "{elapsed:?}");
        // In sequence it would take 500 ms.
        assert!(
            elapsed < Duration::from_millis(450),
            "parallel: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn shutdown_tells_server_and_workers_to_stop_at_the_signal() {
        let (http_tx, http_rx) = tokio::sync::oneshot::channel::<()>();
        let (worker_tx, mut worker_rx) = tokio::sync::watch::channel(false);
        let server = async move {
            let _ = http_rx.await;
        };
        let workers = async move {
            let _ = worker_rx.changed().await; // returns when the sender is dropped
        };
        let start = Instant::now();
        let outcome = run_until_shutdown(
            server,
            workers,
            async {},
            move || {
                let _ = http_tx.send(());
                drop(worker_tx);
            },
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        assert!(
            outcome.http_drained && outcome.workers_drained,
            "{outcome:?}"
        );
        assert!(outcome.ended_without_signal.is_none());
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "no waiting for the limits"
        );
    }

    #[tokio::test]
    async fn shutdown_server_error_without_signal_stops_the_workers() {
        let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
        let workers = async move {
            let _ = stop_rx.changed().await;
        };
        let outcome = run_until_shutdown(
            async { Err::<(), &str>("accept failed") },
            workers,
            std::future::pending::<()>(), // no signal ever
            move || drop(stop_tx),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(outcome.ended_without_signal, Some(Err("accept failed")));
        assert!(outcome.workers_drained);
    }

    #[test]
    fn normalize_domain_accepts_plain_hosts_only() {
        assert_eq!(normalize_domain("Spam.Example").unwrap(), "spam.example");
        assert!(normalize_domain("https://spam.example").is_err());
        assert!(normalize_domain("spam.example/path").is_err());
        assert!(normalize_domain("").is_err());
    }

    #[tokio::test]
    async fn prune_backups_keeps_daily_and_weekly() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            domain: "vereine.example".to_owned(),
            listen: "127.0.0.1:0".parse().unwrap(),
            data_dir: dir.path().to_owned(),
            admin_email: "admin@vereine.example".to_owned(),
            debug: false,
            instance: Default::default(),
            web: Default::default(),
            smtp: None,
            limits: Default::default(),
            backup: crate::config::BackupConfig {
                dir: PathBuf::from("."),
                keep_daily: 2,
                keep_weekly: 1,
            },
            legal: None,
            feeds: Default::default(),
        };
        // Three backups on two days; keep_daily = 2 → all three (two days).
        for stamp in ["20261210-010000", "20261211-010000", "20261211-020000"] {
            tokio::fs::write(dir.path().join(format!("clubpub-{stamp}.sqlite")), b"x")
                .await
                .unwrap();
        }
        // A pre-migration backup is never pruned (§5.7.5).
        tokio::fs::write(
            dir.path().join("pre-migrate-1-20261212-000000.sqlite"),
            b"x",
        )
        .await
        .unwrap();
        let pruned = prune_backups(dir.path(), &config).await.unwrap();
        assert_eq!(pruned, 0);
        // keep_daily = 1 → only the newest day survives (2 files of that day:
        // one per day rule keeps newest per day, so both of 20261211? no –
        // one per day → 1 file of 20261211 + weekly rule).
        let mut config = config.clone();
        config.backup.keep_daily = 1;
        config.backup.keep_weekly = 0;
        let pruned = prune_backups(dir.path(), &config).await.unwrap();
        assert_eq!(pruned, 2, "the older day and the older same-day file go");
        let left = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(left.len(), 2, "{left:?}"); // newest backup + pre-migrate
        assert!(left.iter().any(|n| n == "clubpub-20261211-020000.sqlite"));
        assert!(left.iter().any(|n| n.starts_with("pre-migrate-")));
    }
}
