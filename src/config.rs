//! Configuration from a TOML file.
//!
//! Spec: §5.7 Operations, §5.7.2 Configuration

use crate::locale::Locale;
use serde::Deserialize;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

/// File name of the SQLite database in the data directory.
pub const DATABASE_FILE: &str = "clubpub.sqlite";

/// Instance configuration.
///
/// Spec: §5.7.2 Configuration
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Public host name without scheme and port, e.g. `vereine.example`.
    pub domain: String,
    /// Address the HTTP server listens on.
    pub listen: SocketAddr,
    /// Data directory holding the SQLite file.
    pub data_dir: PathBuf,
    /// Email address of the instance admin.
    pub admin_email: String,
    /// Development mode: allows federation over `http` and with `localhost`.
    #[serde(default)]
    pub debug: bool,
    /// Optional `[instance]` section (defaults per spec §5.7.2).
    #[serde(default)]
    pub instance: InstanceConfig,
    /// Optional `[web]` section: URLs of the web UI (ADR 0009).
    #[serde(default)]
    pub web: WebConfig,
    /// Optional SMTP access.
    #[serde(default)]
    pub smtp: Option<SmtpConfig>,
    /// Optional `[limits]` section (defaults per spec §5.7.2).
    #[serde(default)]
    pub limits: LimitsConfig,
    /// Optional `[backup]` section (defaults per spec §5.7.2).
    #[serde(default)]
    pub backup: BackupConfig,
    /// Optional `[legal]` section: operator data and the terms of use
    /// (§5.13; `terms_path` required unless `debug = true`).
    #[serde(default)]
    pub legal: Option<LegalConfig>,
    /// Optional `[feeds]` section: inbound feed import, disabled by default
    /// (§5.15.7).
    #[serde(default)]
    pub feeds: FeedsConfig,
}

/// `[feeds]` section: limits of the inbound RSS/Atom import.
///
/// Spec: §5.7.2 Configuration, §5.15.7
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FeedsConfig {
    /// Whether the feature is available.
    pub enabled: bool,
    /// Instance default polling interval (300..=86400).
    pub poll_interval_seconds: u32,
    /// Sources a club may configure.
    pub max_sources_per_club: u32,
    /// Items returned by a preview at most (1..=25).
    pub max_preview_items: u32,
    /// Feed response size cap in bytes (64 KiB..=1 MiB).
    pub max_response_bytes: u64,
    /// Items processed per poll at most (1..=100).
    pub max_items_per_poll: u32,
    /// `[feeds.ai]`: not implemented (legal gate, §5.15.8). The section is
    /// only read so that `enabled = true` can be refused.
    pub ai: Option<toml::Table>,
}

impl Default for FeedsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            poll_interval_seconds: 900,
            max_sources_per_club: 3,
            max_preview_items: 25,
            max_response_bytes: 1_048_576,
            max_items_per_poll: 100,
            ai: None,
        }
    }
}

impl FeedsConfig {
    /// Spec: §5.15.7 (configuration validation), §5.15.8
    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            (300..=86_400).contains(&self.poll_interval_seconds),
            "[feeds].poll_interval_seconds must be 300..=86400 (5 minutes to 24 hours), got {}",
            self.poll_interval_seconds
        );
        anyhow::ensure!(
            (1..=25).contains(&self.max_preview_items),
            "[feeds].max_preview_items must be 1..=25, got {}",
            self.max_preview_items
        );
        anyhow::ensure!(
            (65_536..=1_048_576).contains(&self.max_response_bytes),
            "[feeds].max_response_bytes must be 65536..=1048576, got {}",
            self.max_response_bytes
        );
        anyhow::ensure!(
            (1..=100).contains(&self.max_items_per_poll),
            "[feeds].max_items_per_poll must be 1..=100, got {}",
            self.max_items_per_poll
        );
        if let Some(enabled) = self.ai.as_ref().and_then(|ai| ai.get("enabled")) {
            anyhow::ensure!(
                enabled.as_bool() == Some(false),
                "[feeds.ai] enabled = true is not supported: AI classification is not \
                 implemented and waits for the legal review (§5.15.8)"
            );
        }
        Ok(())
    }
}

/// `[instance]` section: metadata of the instance. The defaults are neutral
/// (§5.14, ADR 0017): language `en`, timezone `UTC`, no region, country,
/// bounding box or postal-code rule – an instance sets them in its
/// configuration (e.g. the Saarland pilot values commented in
/// `config.example.toml`).
///
/// Spec: §5.7.2 Configuration, §5.14
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct InstanceConfig {
    /// Instance name (also the relay actor's `name`, §5.4.2).
    pub name: String,
    /// Instance description (shown by the UI, NodeInfo metadata).
    pub description: String,
    /// Locale of server-generated text: `en` or `de` (§5.14); an unknown
    /// value is a configuration error.
    pub language: Locale,
    /// Default time zone of the instance (IANA; stored as
    /// `instance.default_timezone`, §5.3).
    pub timezone: String,
    /// Whether registration is open (NodeInfo `openRegistrations`, §5.2).
    pub registration_open: bool,
    /// Optional region for `addressRegion` (§5.4.3, §5.4.1
    /// `location.address`).
    pub region: Option<String>,
    /// Optional country for `addressCountry`, ISO 3166-1 alpha-2 (§5.4.3,
    /// §5.4.1 `location.address`).
    pub country: Option<String>,
    /// Optional bounding box `[min_lon, min_lat, max_lon, max_lat]` of the
    /// region; coordinates are checked against it only when set (§5.11.6).
    pub bbox: Option<[f64; 4]>,
    /// Optional regex a postal code must match (§5.11.6, §5.14); without
    /// it any 1–16 characters are accepted.
    pub postal_code_pattern: Option<String>,
}

impl Default for InstanceConfig {
    fn default() -> Self {
        Self {
            name: "ClubPub".to_owned(),
            description: String::new(),
            language: Locale::En,
            timezone: "UTC".to_owned(),
            registration_open: true,
            region: None,
            country: None,
            bbox: None,
            postal_code_pattern: None,
        }
    }
}

/// `[web]` section: URLs of the web UI (ADR 0009). The paths are templates
/// with `{slug}`, `{uuid}`, `{token}` and `{id}` (= `actor.id`).
///
/// Spec: §5.7.2 Configuration
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WebConfig {
    /// Base URL of the web UI; empty = derived from `domain`. Must equal
    /// `{base_url}` exactly: `scheme://domain` only, no path, no trailing
    /// slash, no port (§5.3, §5.7.2).
    pub base_url: String,
    /// Club page template.
    pub club: String,
    /// Event page template.
    pub event: String,
    /// Announcement page template.
    pub note: String,
    /// Email verification page template.
    pub verify_email: String,
    /// Password reset page template.
    pub reset_password: String,
    /// Login page.
    pub login: String,
    /// "Forgot password" page.
    pub forgot_password: String,
    /// Admin club detail page template (`{id}` = `actor.id`).
    pub admin_club: String,
    /// Admin reports page.
    pub admin_reports: String,
    /// F-11 feed source health/setup page template (`{id}` = source id).
    pub feed_source: String,
    /// F-11 review queue page.
    pub feed_review: String,
}

/// Neutral default `[web]` paths (English, §5.14): an instance points them
/// at its own UI, e.g. the German pilot sets `club = "/verein/{slug}"`.
///
/// Spec: §5.7.2, §5.14
impl Default for WebConfig {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            club: "/clubs/{slug}".to_owned(),
            event: "/events/{uuid}".to_owned(),
            note: "/notes/{uuid}".to_owned(),
            verify_email: "/verify-email?token={token}".to_owned(),
            reset_password: "/reset-password?token={token}".to_owned(),
            login: "/login".to_owned(),
            forgot_password: "/forgot-password".to_owned(),
            admin_club: "/admin/clubs/{id}".to_owned(),
            admin_reports: "/admin/reports".to_owned(),
            feed_source: "/club/feeds/{id}".to_owned(),
            feed_review: "/club/feed-items".to_owned(),
        }
    }
}

/// `[limits]` section: inbound limits and delivery concurrency. The
/// `trusted_proxies` entries must be IP addresses (the reverse proxy's
/// addresses); an entry that does not parse fails configuration loading.
///
/// Spec: §5.7.2 Configuration, §5.12
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LimitsConfig {
    /// Global concurrency of the delivery worker (§5.6).
    pub delivery_concurrency: usize,
    /// Per-host concurrency of the delivery worker (§5.6).
    pub delivery_per_host: usize,
    /// Inbox requests per minute per client IP (§5.12) → `429`.
    pub inbox_per_minute_per_ip: u32,
    /// Peers whose `X-Forwarded-For` header is honoured (§5.12, §5.7.4
    /// Caddy). IP addresses only, validated by the `IpAddr` deserializer.
    pub trusted_proxies: Vec<IpAddr>,
}

impl Default for LimitsConfig {
    fn default() -> Self {
        Self {
            delivery_concurrency: 16,
            delivery_per_host: 2,
            inbox_per_minute_per_ip: 60,
            trusted_proxies: vec![
                IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
                IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
            ],
        }
    }
}

/// `[backup]` section: where `clubpub backup` writes its snapshots and how
/// long they are kept (§5.7.3, §5.7.5 – backups contain private keys).
///
/// Spec: §5.7.2 Configuration
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BackupConfig {
    /// Backup directory, relative to `data_dir` (created with mode 0700).
    pub dir: PathBuf,
    /// Newest backup per calendar day is kept this many days.
    pub keep_daily: u32,
    /// Newest backup per ISO week is kept this many weeks.
    pub keep_weekly: u32,
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            dir: PathBuf::from("backups"),
            keep_daily: 14,
            keep_weekly: 8,
        }
    }
}

/// `[legal]` section: operator data for the imprint and the terms of use
/// (§5.13). `terms_path` is required unless `debug = true`; both paths are
/// relative to `data_dir` unless absolute. Versions are the first 12 hex
/// digits of the SHA-256 of the file.
///
/// Spec: §5.7.2 Configuration, §5.13
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LegalConfig {
    /// Operator name (imprint, §5.13).
    pub operator_name: String,
    /// Operator address (imprint).
    pub operator_address: String,
    /// Operator email (imprint, complaints).
    pub operator_email: String,
    /// Representative of the operator (for associations).
    pub operator_representative: String,
    /// Terms of use (Markdown, instance language, §5.13); required unless
    /// `debug = true`. Served at `GET /api/v1/terms`.
    pub terms_path: Option<PathBuf>,
    /// Optional self-declaration text (§5.11.1); the built-in locale text is
    /// used when absent.
    pub declaration_path: Option<PathBuf>,
}

/// TLS mode of the SMTP connection (§5.11.7, §5.7.2 `[smtp]`).
///
/// Spec: §5.7.2, §5.11.7
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SmtpSecurity {
    /// STARTTLS, required (no plain-text fallback), usually on the
    /// submission port 587 – the usual choice for a mail provider.
    Starttls,
    /// Implicit TLS from the first byte (SMTPS, port 465).
    Tls,
    /// No TLS – only for a local relay on localhost or a private network.
    None,
}

/// SMTP access for outgoing email.
///
/// Spec: §5.7 Operations (optional), §5.11.7
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SmtpConfig {
    pub host: String,
    /// Port of the SMTP server: 587 (STARTTLS, default), 465 (implicit TLS)
    /// or 25 (no TLS, local relay only).
    #[serde(default = "default_smtp_port")]
    pub port: u16,
    /// TLS mode: `starttls`, `tls` or `none` (§5.7.2). Unset: derived from
    /// the port, see [`SmtpConfig::security`].
    #[serde(default, rename = "security")]
    pub security_mode: Option<SmtpSecurity>,
    /// Username for SMTP AUTH; empty together with `password` disables
    /// authentication (local relay without AUTH, §5.7.2).
    #[serde(default)]
    pub username: String,
    /// Password for SMTP AUTH; empty together with `username` disables
    /// authentication.
    #[serde(default)]
    pub password: String,
    /// Sender address, e.g. `ClubPub <noreply@vereine.example>`.
    pub from: String,
}

fn default_smtp_port() -> u16 {
    587
}

/// Whether `host` names a local relay for `[smtp] security = "none"`
/// (§5.7.2): a loopback, private (RFC 1918), link-local or unique local
/// (`fc00::/7`) IP address, `localhost`, or a single-label name without a
/// dot (a Compose service or `/etc/hosts` entry, never a public DNS name).
/// Host names are not resolved: names with a dot are refused, so
/// `10.example.org` cannot pass as `10.0.0.0/8`.
///
/// Spec: §5.7.2 `[smtp]`
fn is_local_relay_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        };
    }
    host.eq_ignore_ascii_case("localhost") || (!host.is_empty() && !host.contains('.'))
}

/// SMTPS port (RFC 8314): implicit TLS from the first byte (§5.7.2).
pub const SMTP_IMPLICIT_TLS_PORT: u16 = 465;

impl SmtpConfig {
    /// The effective TLS mode: `[smtp] security` if set, otherwise implicit
    /// TLS on port 465 and STARTTLS on every other port, as before the key
    /// existed.
    ///
    /// Spec: §5.7.2 `[smtp]`
    pub fn security(&self) -> SmtpSecurity {
        self.security_mode
            .unwrap_or(if self.port == SMTP_IMPLICIT_TLS_PORT {
                SmtpSecurity::Tls
            } else {
                SmtpSecurity::Starttls
            })
    }

    /// Whether SMTP AUTH is configured (both username and password set).
    ///
    /// Spec: §5.7.2 `[smtp]`
    pub fn auth_enabled(&self) -> bool {
        !self.username.is_empty()
    }
}

impl Config {
    /// Reads and validates the configuration from a file.
    pub fn load(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        Self::parse(&text)
    }

    /// Parses and validates the configuration from TOML text.
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        let config: Config = toml::from_str(text)?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> anyhow::Result<()> {
        let valid_domain = !self.domain.is_empty()
            && self
                .domain
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-');
        anyhow::ensure!(
            valid_domain,
            "domain must be a plain lowercase host name without scheme and port: {:?}",
            self.domain
        );
        // §5.7.2, §5.3: [web].base_url must equal `{base_url}` exactly
        // (scheme://domain, no path, no trailing slash, no port).
        if !self.web.base_url.is_empty() {
            anyhow::ensure!(
                self.web.base_url == self.base_url(),
                "[web].base_url must equal {{base_url}} ({}) exactly – no path, no \
                 trailing slash, no port, no other scheme or host; got {:?}",
                self.base_url(),
                self.web.base_url
            );
        }
        // §5.7.2, §5.14: the instance time zone must be a valid IANA name.
        anyhow::ensure!(
            self.instance.timezone.parse::<chrono_tz::Tz>().is_ok(),
            "[instance].timezone must be an IANA time zone name: {:?}",
            self.instance.timezone
        );
        // §5.7.2, §5.13: `[legal] terms_path` is required unless debug = true.
        if let Some(legal) = &self.legal {
            if !self.debug {
                anyhow::ensure!(
                    legal.terms_path.is_some(),
                    "[legal].terms_path is required unless debug = true (§5.13)"
                );
            }
        }
        // §5.7.2, §5.14: country is ISO 3166-1 alpha-2 when set.
        if let Some(country) = &self.instance.country {
            anyhow::ensure!(
                country.len() == 2 && country.chars().all(|c| c.is_ascii_uppercase()),
                "[instance].country must be an ISO 3166-1 alpha-2 code (two upper-case \
                 letters): {country:?}"
            );
        }
        // §5.7.2, §5.11.6, §5.14: bbox = [min_lon, min_lat, max_lon,
        // max_lat], four finite numbers with min < max, lon in
        // −180..=180, lat in −90..=90 – only checked when set (optional).
        if let Some([min_lon, min_lat, max_lon, max_lat]) = self.instance.bbox {
            anyhow::ensure!(
                [min_lon, min_lat, max_lon, max_lat]
                    .iter()
                    .all(|v| v.is_finite()),
                "[instance].bbox must be finite: {:?}",
                self.instance.bbox
            );
            anyhow::ensure!(
                min_lon < max_lon && min_lat < max_lat,
                "[instance].bbox must be [min_lon, min_lat, max_lon, max_lat] with min < max: {:?}",
                self.instance.bbox
            );
            anyhow::ensure!(
                (-180.0..=180.0).contains(&min_lon) && (-180.0..=180.0).contains(&max_lon),
                "[instance].bbox longitude out of −180..=180: {:?}",
                self.instance.bbox
            );
            anyhow::ensure!(
                (-90.0..=90.0).contains(&min_lat) && (-90.0..=90.0).contains(&max_lat),
                "[instance].bbox latitude out of −90..=90: {:?}",
                self.instance.bbox
            );
        }
        // §5.7.2, §5.11.6, §5.14: the postal-code pattern must be a valid
        // regular expression when set.
        if let Some(pattern) = &self.instance.postal_code_pattern {
            anyhow::ensure!(
                regex::Regex::new(pattern).is_ok(),
                "[instance].postal_code_pattern must be a valid regular expression: {pattern:?}"
            );
        }
        // §5.7.2, §5.11.7: [smtp] username and password are either both set
        // (SMTP AUTH) or both empty (no auth, local relay).
        if let Some(smtp) = &self.smtp {
            anyhow::ensure!(
                smtp.username.is_empty() == smtp.password.is_empty(),
                "[smtp] username and password must both be set (SMTP AUTH) or both empty (no authentication)"
            );
            anyhow::ensure!(!smtp.host.is_empty(), "[smtp] host must not be empty");
            anyhow::ensure!(!smtp.from.is_empty(), "[smtp] from must not be empty");
            // §5.7.2: security = "none" sends credentials and mail in plain
            // text, so it is refused unless the host is a local relay.
            anyhow::ensure!(
                smtp.security() != SmtpSecurity::None || is_local_relay_host(&smtp.host),
                "[smtp] security = \"none\" sends credentials and mail content unencrypted; \
                 use it only with a local relay (loopback or private IP address, \
                 `localhost`, or a single-label name such as a Compose service), got host {:?}",
                smtp.host
            );
        }
        self.feeds.validate()
    }

    /// The locale of server-generated text (`[instance] language`,
    /// §5.14).
    ///
    /// Spec: §5.7.2, §5.14
    pub fn locale(&self) -> Locale {
        self.instance.language
    }

    /// The compiled `[instance] postal_code_pattern`, if set (validated at
    /// load; §5.11.6, §5.14).
    ///
    /// Spec: §5.7.2, §5.11.6
    pub fn postal_code_regex(&self) -> Option<regex::Regex> {
        self.instance
            .postal_code_pattern
            .as_deref()
            .and_then(|p| regex::Regex::new(p).ok())
    }

    /// Slugs reserved for the backend and the web UI (§5.3): the fixed
    /// English list plus the first path segment of every `[web]` template
    /// (e.g. `verein` for `club = "/verein/{slug}"`), so a club slug never
    /// collides with a route. Used by registration (P7).
    ///
    /// Spec: §5.3 Slugs, §5.7.2 `[web]`
    pub fn reserved_slugs(&self) -> Vec<String> {
        const FIXED: [&str; 20] = [
            "relay",
            "admin",
            "api",
            "inbox",
            "outbox",
            "static",
            "tiles",
            "healthz",
            "nodeinfo",
            "well-known",
            "map",
            "events",
            "clubs",
            "notes",
            "login",
            "logout",
            "register",
            "e",
            "n",
            "v",
        ];
        let mut slugs: Vec<String> = FIXED.iter().map(|s| s.to_string()).collect();
        for template in [
            &self.web.club,
            &self.web.event,
            &self.web.note,
            &self.web.verify_email,
            &self.web.reset_password,
            &self.web.login,
            &self.web.forgot_password,
            &self.web.admin_club,
            &self.web.admin_reports,
            &self.web.feed_source,
            &self.web.feed_review,
        ] {
            // First path segment of the template, without query string.
            if let Some(segment) = template
                .strip_prefix('/')
                .unwrap_or(template)
                .split(['/', '?'])
                .next()
                .filter(|s| !s.is_empty())
            {
                slugs.push(segment.to_owned());
            }
        }
        slugs.sort();
        slugs.dedup();
        slugs
    }

    /// Path of the SQLite database.
    pub fn database_path(&self) -> PathBuf {
        self.data_dir.join(DATABASE_FILE)
    }

    /// Backup directory (`[backup] dir`, relative to `data_dir`; §5.7.5:
    /// created with mode 0700, files 0600 – backups contain private keys).
    ///
    /// Spec: §5.7.2, §5.7.5
    pub fn backup_dir(&self) -> PathBuf {
        if self.backup.dir.is_absolute() {
            self.backup.dir.clone()
        } else {
            self.data_dir.join(&self.backup.dir)
        }
    }

    /// Absolute path of `[legal] terms_path` (relative to `data_dir`).
    ///
    /// Spec: §5.7.2, §5.13
    pub fn terms_path(&self) -> Option<PathBuf> {
        self.legal.as_ref().and_then(|legal| {
            legal.terms_path.as_ref().map(|p| {
                if p.is_absolute() {
                    p.clone()
                } else {
                    self.data_dir.join(p)
                }
            })
        })
    }

    /// Absolute path of `[legal] declaration_path` (relative to
    /// `data_dir`), when set.
    ///
    /// Spec: §5.7.2, §5.11.1
    pub fn declaration_path(&self) -> Option<PathBuf> {
        self.legal.as_ref().and_then(|legal| {
            legal.declaration_path.as_ref().map(|p| {
                if p.is_absolute() {
                    p.clone()
                } else {
                    self.data_dir.join(p)
                }
            })
        })
    }

    /// Base URL of the backend (`https://domain`, `http://domain` in debug
    /// mode); actor ids and WebFinger addresses are built from it.
    pub fn base_url(&self) -> String {
        let scheme = if self.debug { "http" } else { "https" };
        format!("{scheme}://{}", self.domain)
    }

    /// Effective `[web]` base URL of the web UI: the configured
    /// `[web].base_url`, or `https://{domain}` (`http` in debug mode).
    ///
    /// Spec: §5.7.2 Configuration, ADR 0009
    pub fn web_base_url(&self) -> String {
        if self.web.base_url.is_empty() {
            self.base_url()
        } else {
            self.web.base_url.clone()
        }
    }

    /// Web UI URL of a club: `[web].base_url` + `club` template with
    /// `{slug}` filled in.
    ///
    /// Spec: §5.7.2 Configuration (`[web]`), §5.4 (`url`), §5.2 (303)
    pub fn web_club_url(&self, slug: &str) -> String {
        self.web_url(&self.web.club, "slug", slug)
    }

    /// Web UI URL of an event (`event` template with `{uuid}`).
    ///
    /// Spec: §5.7.2 Configuration (`[web]`), §5.4 (`url`)
    pub fn web_event_url(&self, uuid: &str) -> String {
        self.web_url(&self.web.event, "uuid", uuid)
    }

    /// Web UI URL of an announcement (`note` template with `{uuid}`).
    ///
    /// Spec: §5.7.2 Configuration (`[web]`), §5.4 (`url`)
    pub fn web_note_url(&self, uuid: &str) -> String {
        self.web_url(&self.web.note, "uuid", uuid)
    }

    /// Web UI URL of the email verification page (`verify_email` template
    /// with `{token}`).
    ///
    /// Spec: §5.7.2 Configuration (`[web]`), §5.11.1
    pub fn web_verify_email_url(&self, token: &str) -> String {
        self.web_url(&self.web.verify_email, "token", token)
    }

    /// Web UI URL of the password reset page (`reset_password` template with
    /// `{token}`).
    ///
    /// Spec: §5.7.2 Configuration (`[web]`), §5.11.1
    pub fn web_reset_password_url(&self, token: &str) -> String {
        self.web_url(&self.web.reset_password, "token", token)
    }

    /// Web UI URL of the login page (`login` template).
    ///
    /// Spec: §5.7.2 Configuration (`[web]`), §5.11.2
    pub fn web_login_url(&self) -> String {
        self.web_path(&self.web.login)
    }

    /// Web UI URL of the "forgot password" page (`forgot_password` template).
    ///
    /// Spec: §5.7.2 Configuration (`[web]`), §5.11.2
    pub fn web_forgot_password_url(&self) -> String {
        self.web_path(&self.web.forgot_password)
    }

    /// Web UI URL of an admin club detail page (`admin_club` template with
    /// `{id}` = `actor.id`).
    ///
    /// Spec: §5.7.2 Configuration (`[web]`), §5.10.3
    pub fn web_admin_club_url(&self, id: i64) -> String {
        self.web_url(&self.web.admin_club, "id", &id.to_string())
    }

    /// Web UI URL of the admin reports page (`admin_reports` template).
    ///
    /// Spec: §5.7.2 Configuration (`[web]`), §5.10.3
    pub fn web_admin_reports_url(&self) -> String {
        self.web_path(&self.web.admin_reports)
    }

    /// Web UI URL of an F-11 feed source page (`feed_source` template with
    /// `{id}` = source id). The link contains no feed URL (§5.15.7).
    ///
    /// Spec: §5.7.2 Configuration (`[web]`), §5.11.7 (M-13, M-14)
    pub fn web_feed_source_url(&self, id: &str) -> String {
        self.web_url(&self.web.feed_source, "id", id)
    }

    /// Web UI URL of the F-11 review queue (`feed_review` template).
    ///
    /// Spec: §5.7.2 Configuration (`[web]`), §5.11.7 (M-15)
    pub fn web_feed_review_url(&self) -> String {
        self.web_path(&self.web.feed_review)
    }

    /// Fills `{key}` in a `[web]` path template and prepends the web UI base
    /// URL.
    fn web_url(&self, template: &str, key: &str, value: &str) -> String {
        format!(
            "{}{}",
            self.web_base_url(),
            template.replace(&format!("{{{key}}}"), value)
        )
    }

    /// `[web]` path template without placeholders.
    fn web_path(&self, template: &str) -> String {
        format!("{}{template}", self.web_base_url())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = "domain = \"vereine.example\"\nlisten = \"127.0.0.1:8080\"\ndata_dir = \"d\"\nadmin_email = \"a@b\"\n";

    #[test]
    fn feeds_defaults_and_limits() {
        let feeds = Config::parse(MINIMAL).unwrap().feeds;
        assert!(!feeds.enabled);
        assert_eq!(feeds.poll_interval_seconds, 900);
        assert_eq!(feeds.max_sources_per_club, 3);
        assert_eq!(feeds.max_preview_items, 25);
        assert_eq!(feeds.max_response_bytes, 1_048_576);
        assert_eq!(feeds.max_items_per_poll, 100);

        let parse = |body: &str| Config::parse(&format!("{MINIMAL}[feeds]\n{body}\n"));
        for (key, min, max) in [
            ("poll_interval_seconds", 300, 86_400),
            ("max_preview_items", 1, 25),
            ("max_response_bytes", 65_536, 1_048_576),
            ("max_items_per_poll", 1, 100),
        ] {
            assert!(parse(&format!("{key} = {min}")).is_ok(), "{key}");
            assert!(parse(&format!("{key} = {max}")).is_ok(), "{key}");
            assert!(parse(&format!("{key} = {}", min - 1)).is_err(), "{key}");
            assert!(parse(&format!("{key} = {}", max + 1)).is_err(), "{key}");
        }
        assert!(parse("unknown = 1").is_err());
    }

    #[test]
    fn feeds_ai_cannot_be_enabled() {
        let parse = |ai: &str| Config::parse(&format!("{MINIMAL}[feeds.ai]\n{ai}\n"));
        assert!(parse("enabled = false\nmodel = \"m\"").is_ok());
        for ai in ["enabled = true", "enabled = \"true\""] {
            let err = parse(ai).unwrap_err().to_string();
            assert!(err.contains("[feeds.ai]"), "{err}");
        }
    }

    #[test]
    fn example_config_is_valid() {
        let config = Config::parse(include_str!("../config.example.toml")).unwrap();
        assert_eq!(config.domain, "vereine.example");
        assert!(!config.debug);
        assert!(config.smtp.is_none());
        assert_eq!(
            config.database_path(),
            PathBuf::from("./data/clubpub.sqlite")
        );
        // §5.7.2, §5.14: neutral [instance] and [web] defaults.
        assert_eq!(config.instance.name, "ClubPub");
        assert_eq!(config.instance.description, "");
        assert_eq!(config.instance.language, Locale::En);
        assert_eq!(config.instance.timezone, "UTC");
        assert!(config.instance.registration_open);
        assert_eq!(config.instance.region, None);
        assert_eq!(config.instance.country, None);
        assert_eq!(config.instance.bbox, None);
        assert_eq!(config.instance.postal_code_pattern, None);
        assert_eq!(config.locale(), Locale::En);
        assert_eq!(config.web.club, "/clubs/{slug}");
        assert_eq!(config.web.event, "/events/{uuid}");
        assert_eq!(config.web.note, "/notes/{uuid}");
        assert_eq!(config.web.verify_email, "/verify-email?token={token}");
        assert_eq!(config.web.reset_password, "/reset-password?token={token}");
        assert_eq!(config.web.login, "/login");
        assert_eq!(config.web.forgot_password, "/forgot-password");
        assert_eq!(config.web.admin_club, "/admin/clubs/{id}");
        assert_eq!(config.web.admin_reports, "/admin/reports");
        assert_eq!(config.web_base_url(), "https://vereine.example");
        // §5.7.2: [limits] defaults.
        assert_eq!(config.limits.delivery_concurrency, 16);
        assert_eq!(config.limits.delivery_per_host, 2);
        assert_eq!(config.limits.inbox_per_minute_per_ip, 60);
        assert_eq!(
            config.limits.trusted_proxies,
            vec![
                IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
                IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
            ]
        );
    }

    /// Spec: §5.7.2 – `[limits]` entries of `trusted_proxies` must be IP
    /// addresses; anything else is rejected when the configuration loads.
    #[test]
    fn limits_trusted_proxies_must_be_ip_addresses() {
        assert!(Config::parse(MINIMAL).is_ok(), "default proxies");
        let ok = format!(
            "{MINIMAL}[limits]\ntrusted_proxies = [\"10.0.0.1\", \"::1\"]\ninbox_per_minute_per_ip = 120\n"
        );
        let config = Config::parse(&ok).unwrap();
        assert_eq!(config.limits.inbox_per_minute_per_ip, 120);
        assert_eq!(
            config.limits.trusted_proxies,
            vec![
                IpAddr::V4("10.0.0.1".parse().unwrap()),
                IpAddr::V6("::1".parse().unwrap())
            ]
        );
        for bad in ["caddy.local", "127.0.0.1/8", ""] {
            let text = format!("{MINIMAL}[limits]\ntrusted_proxies = [\"{bad}\"]\n");
            assert!(
                Config::parse(&text).is_err(),
                "{bad:?} must be rejected as a trusted proxy"
            );
        }
    }

    #[test]
    fn domain_with_scheme_or_port_is_rejected() {
        for domain in [
            "https://vereine.example",
            "vereine.example:8080",
            "",
            "Vereine.example",
        ] {
            let text = format!(
                "domain = {domain:?}\nlisten = \"127.0.0.1:8080\"\ndata_dir = \"d\"\nadmin_email = \"a@b\"\n"
            );
            assert!(Config::parse(&text).is_err(), "{domain} should be invalid");
        }
    }

    /// Spec: §5.7.2, §5.3 – `[web].base_url` defaults to `{base_url}`
    /// (`https://{domain}`, `http` in debug) and must equal it **exactly**:
    /// no path, no trailing slash, no port, no other scheme or host.
    #[test]
    fn web_base_url_must_equal_base_url_exactly() {
        // No [web] section: default derived from domain.
        let config = Config::parse(MINIMAL).unwrap();
        assert_eq!(config.web_base_url(), "https://vereine.example");
        let debug = Config::parse(&format!("{MINIMAL}debug = true\n")).unwrap();
        assert_eq!(debug.web_base_url(), "http://vereine.example");

        // Exact match: accepted (https normally, http in debug).
        let text = format!("{MINIMAL}[web]\nbase_url = \"https://vereine.example\"\n");
        assert!(Config::parse(&text).is_ok(), "exact match");
        let text = format!("{MINIMAL}debug = true\n[web]\nbase_url = \"http://vereine.example\"\n");
        assert!(Config::parse(&text).is_ok(), "exact match in debug");

        for bad in [
            "https://vereine.example/",     // trailing slash
            "https://vereine.example/ui",   // path
            "http://vereine.example",       // other scheme (not debug)
            "https://vereine.example:8443", // port
            "https://ui.other.example",     // other host
            "not a url",
        ] {
            let text = format!("{MINIMAL}[web]\nbase_url = {bad:?}\n");
            assert!(Config::parse(&text).is_err(), "{bad} must be rejected");
        }
        // In debug, https is the wrong scheme.
        let text =
            format!("{MINIMAL}debug = true\n[web]\nbase_url = \"https://vereine.example\"\n");
        assert!(Config::parse(&text).is_err(), "https rejected in debug");
    }

    /// Spec: §5.7.2, §5.11.6, §5.14 – `[instance] bbox` is optional; when
    /// set it is [min_lon, min_lat, max_lon, max_lat], 4 finite numbers,
    /// min < max, lon −180..180, lat −90..90. `country` is ISO 3166-1
    /// alpha-2 when set; `language` must be a bundled locale; `timezone`
    /// must be an IANA name; `postal_code_pattern` must be a valid regex.
    #[test]
    fn instance_fields_are_validated() {
        // Neutral defaults: no bbox/region/country/pattern needed.
        assert!(Config::parse(MINIMAL).is_ok(), "neutral defaults");
        let ok = format!(
            "{MINIMAL}[instance]\nbbox = [6.0, 49.0, 8.0, 50.0]\nregion = \"Testregion\"\ncountry = \"DE\"\nlanguage = \"de\"\ntimezone = \"America/New_York\"\npostal_code_pattern = \"^[0-9]{{5}}$\"\n"
        );
        let config = Config::parse(&ok).unwrap();
        assert_eq!(config.locale(), Locale::De);
        assert_eq!(config.instance.bbox, Some([6.0, 49.0, 8.0, 50.0]));
        assert!(config.postal_code_regex().is_some());

        for bad in [
            "[8.0, 49.0, 6.0, 50.0]",     // min_lon > max_lon
            "[6.0, 50.0, 8.0, 49.0]",     // min_lat > max_lat
            "[200.0, 49.0, 201.0, 50.0]", // lon out of range
            "[6.0, -95.0, 8.0, 50.0]",    // lat out of range
            "[nan, 49.0, 8.0, 50.0]",     // not finite
            "[6.0, 49.0, 8.0]",           // only 3 numbers
        ] {
            let text = format!("{MINIMAL}[instance]\nbbox = {bad}\n");
            assert!(Config::parse(&text).is_err(), "{bad} must be rejected");
        }
        for (field, bad) in [
            ("country", "\"de\""),                // not alpha-2 upper
            ("country", "\"DEU\""),               // 3 letters
            ("language", "\"fr\""),               // unknown locale
            ("timezone", "\"Mars/Olympus\""),     // not IANA
            ("postal_code_pattern", "\"([0-9\""), // invalid regex
        ] {
            let text = format!("{MINIMAL}[instance]\n{field} = {bad}\n");
            assert!(
                Config::parse(&text).is_err(),
                "{field} = {bad} must be rejected"
            );
        }
    }

    /// Spec: §5.3 Slugs, §5.7.2 `[web]` – reserved slugs are the fixed
    /// English list of §5.3 plus the first path segment of every `[web]`
    /// template.
    #[test]
    fn reserved_slugs_cover_fixed_list_and_web_paths() {
        let config = Config::parse(MINIMAL).unwrap();
        let slugs = config.reserved_slugs();
        for fixed in [
            "relay",
            "admin",
            "api",
            "inbox",
            "outbox",
            "static",
            "tiles",
            "healthz",
            "nodeinfo",
            "well-known",
            "map",
            "events",
            "clubs",
            "notes",
            "login",
            "logout",
            "register",
            "e",
            "n",
            "v",
        ] {
            assert!(slugs.iter().any(|s| s == fixed), "{fixed} reserved");
        }
        // English defaults contribute their first segments.
        for seg in ["clubs", "events", "notes", "verify-email", "login", "club"] {
            assert!(slugs.iter().any(|s| s == seg), "{seg} reserved");
        }
        // German pilot templates contribute theirs.
        let text =
            format!("{MINIMAL}[web]\nclub = \"/verein/{{slug}}\"\nevent = \"/termin/{{uuid}}\"\n");
        let config = Config::parse(&text).unwrap();
        let slugs = config.reserved_slugs();
        assert!(slugs.iter().any(|s| s == "verein"));
        assert!(slugs.iter().any(|s| s == "termin"));
        // The feed page templates contribute theirs too (§5.3: every template).
        let text = format!(
            "{MINIMAL}[web]\nfeed_source = \"/quellen/{{id}}\"\nfeed_review = \"/eintraege\"\n"
        );
        let slugs = Config::parse(&text).unwrap().reserved_slugs();
        assert!(slugs.iter().any(|s| s == "quellen"));
        assert!(slugs.iter().any(|s| s == "eintraege"));
    }

    /// Spec: §5.7.2, §5.14 – path templates with `{slug}`, `{uuid}`,
    /// `{token}` and `{id}` are filled into the web UI URLs; the default
    /// `[web]` paths are English.
    #[test]
    fn web_url_templates_are_filled() {
        let config = Config::parse(MINIMAL).unwrap();
        assert_eq!(
            config.web_club_url("tv-musterdorf"),
            "https://vereine.example/clubs/tv-musterdorf"
        );
        assert_eq!(
            config.web_event_url("3f6c1a9e-6b0e-4d5e-9a3c-2b1f0c9d8e7a"),
            "https://vereine.example/events/3f6c1a9e-6b0e-4d5e-9a3c-2b1f0c9d8e7a"
        );
        assert_eq!(
            config.web_note_url("abc"),
            "https://vereine.example/notes/abc"
        );
        assert_eq!(
            config.web_verify_email_url("tok123"),
            "https://vereine.example/verify-email?token=tok123"
        );
        assert_eq!(
            config.web_reset_password_url("tok123"),
            "https://vereine.example/reset-password?token=tok123"
        );
        assert_eq!(config.web_login_url(), "https://vereine.example/login");
        assert_eq!(
            config.web_forgot_password_url(),
            "https://vereine.example/forgot-password"
        );
        assert_eq!(
            config.web_admin_club_url(42),
            "https://vereine.example/admin/clubs/42"
        );
        assert_eq!(
            config.web_admin_reports_url(),
            "https://vereine.example/admin/reports"
        );

        // Custom templates of another UI (e.g. the German pilot).
        let text = format!("{MINIMAL}[web]\nclub = \"/verein/{{slug}}\"\n");
        let config = Config::parse(&text).unwrap();
        assert_eq!(
            config.web_club_url("tv-musterdorf"),
            "https://vereine.example/verein/tv-musterdorf"
        );
    }
}

#[cfg(test)]
mod legal_tests {
    use super::*;

    #[test]
    fn legal_terms_path_required_unless_debug() {
        let base = "domain = \"vereine.example\"\nlisten = \"127.0.0.1:8080\"\ndata_dir = \"d\"\nadmin_email = \"a@b\"\n";
        // [legal] without terms_path, debug = false → error (§5.13).
        let toml = format!("{base}\n[legal]\noperator_name = \"x\"\noperator_address = \"y\"\noperator_email = \"a@b\"\n");
        assert!(Config::parse(&toml).is_err());
        // debug = true → allowed.
        let toml = format!("{base}debug = true\n[legal]\noperator_name = \"x\"\noperator_address = \"y\"\noperator_email = \"a@b\"\n");
        assert!(Config::parse(&toml).is_ok());
        // terms_path set → ok.
        let toml = format!("{base}\n[legal]\noperator_name = \"x\"\noperator_address = \"y\"\noperator_email = \"a@b\"\nterms_path = \"terms.md\"\n");
        let config = Config::parse(&toml).unwrap();
        assert_eq!(config.terms_path(), Some(PathBuf::from("d/terms.md")));
    }
}

#[cfg(test)]
mod deploy_config_tests {
    use super::*;

    /// The production example in `deploy/` must parse and validate (§5.7.2).
    #[test]
    fn deploy_example_config_is_valid() {
        let config = Config::parse(include_str!("../deploy/config.example.toml")).unwrap();
        assert_eq!(config.domain, "vereine.example");
        assert!(!config.debug);
        assert!(config.legal.is_some());
        assert!(config.legal.as_ref().unwrap().terms_path.is_some());
        assert_eq!(config.backup.keep_daily, 14);
        assert_eq!(config.limits.inbox_per_minute_per_ip, 60);
    }
}

#[cfg(test)]
mod smtp_config_tests {
    use super::*;

    const BASE: &str = "domain = \"vereine.example\"\nlisten = \"127.0.0.1:8080\"\ndata_dir = \"d\"\nadmin_email = \"a@b\"\n";

    /// Spec: §5.7.2 `[smtp]` – defaults: port 587, security `starttls`.
    #[test]
    fn smtp_defaults() {
        let toml = format!(
            "{BASE}[smtp]\nhost = \"smtp.example.org\"\nusername = \"u\"\npassword = \"p\"\nfrom = \"ClubPub <noreply@vereine.example>\"\n"
        );
        let config = Config::parse(&toml).unwrap();
        let smtp = config.smtp.as_ref().unwrap();
        assert_eq!(smtp.port, 587);
        assert_eq!(smtp.security(), SmtpSecurity::Starttls);
        assert!(smtp.auth_enabled());
    }

    /// Spec: §5.7.2 `[smtp]` – without `security`, port 465 means implicit
    /// TLS (configurations that used 465 before the key keep working); an
    /// explicit `security` wins over the port.
    #[test]
    fn smtp_security_defaults_by_port() {
        let toml =
            format!("{BASE}[smtp]\nhost = \"smtp.example.org\"\nport = 465\nfrom = \"a@b\"\n");
        let config = Config::parse(&toml).unwrap();
        assert_eq!(config.smtp.as_ref().unwrap().security(), SmtpSecurity::Tls);
        let toml = format!(
            "{BASE}[smtp]\nhost = \"smtp.example.org\"\nport = 465\nsecurity = \"starttls\"\nfrom = \"a@b\"\n"
        );
        let config = Config::parse(&toml).unwrap();
        assert_eq!(
            config.smtp.as_ref().unwrap().security(),
            SmtpSecurity::Starttls
        );
    }

    /// Spec: §5.7.2 `[smtp]` – security modes `starttls`, `tls`, `none`.
    #[test]
    fn smtp_security_modes() {
        for (mode, expected) in [
            ("starttls", SmtpSecurity::Starttls),
            ("tls", SmtpSecurity::Tls),
            ("none", SmtpSecurity::None),
        ] {
            let toml = format!(
                "{BASE}[smtp]\nhost = \"127.0.0.1\"\nsecurity = \"{mode}\"\nfrom = \"a@b\"\n"
            );
            let config = Config::parse(&toml).unwrap();
            assert_eq!(config.smtp.as_ref().unwrap().security(), expected, "{mode}");
        }
        // Unknown mode is rejected.
        let toml = format!("{BASE}[smtp]\nhost = \"x\"\nsecurity = \"ssl\"\nfrom = \"a@b\"\n");
        assert!(Config::parse(&toml).is_err(), "unknown security mode");
    }

    /// Spec: §5.7.2 `[smtp]` – username and password are either both set
    /// (AUTH) or both empty (no auth).
    #[test]
    fn smtp_auth_username_and_password_both_or_neither() {
        // Both set → ok.
        let toml = format!(
            "{BASE}[smtp]\nhost = \"smtp.example.org\"\nusername = \"u\"\npassword = \"p\"\nfrom = \"a@b\"\n"
        );
        assert!(Config::parse(&toml).is_ok(), "both set");
        // Both empty → ok (local relay without AUTH).
        let toml = format!("{BASE}[smtp]\nhost = \"127.0.0.1\"\nfrom = \"a@b\"\n");
        let config = Config::parse(&toml).unwrap();
        assert!(!config.smtp.as_ref().unwrap().auth_enabled(), "both empty");
        // Only username → rejected.
        let toml = format!(
            "{BASE}[smtp]\nhost = \"smtp.example.org\"\nusername = \"u\"\nfrom = \"a@b\"\n"
        );
        assert!(Config::parse(&toml).is_err(), "only username");
        // Only password → rejected.
        let toml = format!(
            "{BASE}[smtp]\nhost = \"smtp.example.org\"\npassword = \"p\"\nfrom = \"a@b\"\n"
        );
        assert!(Config::parse(&toml).is_err(), "only password");
    }

    /// Spec: §5.7.2 `[smtp]` – `security = "none"` is only allowed for
    /// localhost or private-network relays.
    #[test]
    fn smtp_security_none_only_for_local_relays() {
        // Loopback, private addresses and single-label names are accepted.
        for host in [
            "127.0.0.1",
            "localhost",
            "::1",
            "[::1]",
            "10.0.0.1",
            "192.168.1.1",
            "172.16.0.1",
            "172.31.255.1",
            "fd00::25",
            "postfix",
        ] {
            let toml =
                format!("{BASE}[smtp]\nhost = \"{host}\"\nsecurity = \"none\"\nfrom = \"a@b\"\n");
            assert!(Config::parse(&toml).is_ok(), "{host} must be allowed");
        }
        // Public addresses and any dotted host name are rejected, including
        // names that only look like private addresses.
        for host in [
            "smtp.example.org",
            "mail.google.com",
            "8.8.8.8",
            "172.32.0.1",
            "10.example.org",
            "192.168.evil.example",
            "relay.internal",
            "mail.local",
            "2001:db8::1",
        ] {
            let toml =
                format!("{BASE}[smtp]\nhost = \"{host}\"\nsecurity = \"none\"\nfrom = \"a@b\"\n");
            assert!(Config::parse(&toml).is_err(), "{host} must be rejected");
        }
    }

    /// Spec: §5.7.2 `[smtp]` – host and from must not be empty.
    #[test]
    fn smtp_host_and_from_required() {
        let toml = format!("{BASE}[smtp]\nhost = \"\"\nfrom = \"a@b\"\n");
        assert!(Config::parse(&toml).is_err(), "empty host");
        let toml = format!("{BASE}[smtp]\nhost = \"smtp.example.org\"\nfrom = \"\"\n");
        assert!(Config::parse(&toml).is_err(), "empty from");
    }

    /// Spec: §5.7.2 `[smtp]` – custom port is honoured.
    #[test]
    fn smtp_custom_port() {
        let toml = format!("{BASE}[smtp]\nhost = \"smtp.example.org\"\nport = 465\nsecurity = \"tls\"\nfrom = \"a@b\"\n");
        let config = Config::parse(&toml).unwrap();
        let smtp = config.smtp.as_ref().unwrap();
        assert_eq!(smtp.port, 465);
        assert_eq!(smtp.security(), SmtpSecurity::Tls);
    }
}
