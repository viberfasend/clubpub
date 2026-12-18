//! Self-registration and approval (§5.11.1, issue #26): `register` creates a
//! `pending` club (invisible everywhere, AC-19) with its account and a
//! `verify_email` token, and queues M-01; verification sets
//! `email_verified_at` and notifies the admin (M-02); approve makes the club
//! `active` (M-03), reject sets `rejected` (M-04). Every mail is queued in
//! the same transaction as the change that triggers it (ADR 0019).
//!
//! Spec: §5.11.1, §5.11.2, §5.10.5, §5.11.7, §5.8 AC-19

use crate::db::models::{Account, Actor};
use crate::domain::category::Category;
use crate::domain::club::MAX_CLUB_NAME;
use crate::domain::error::{DomainError, DomainResult};
use crate::federation::FedData;

/// Maximum number of verified pending clubs (§5.11.1): further
/// registrations get `429 pending_limit_reached`.
///
/// Spec: §5.11.1
pub const MAX_VERIFIED_PENDING: i64 = 50;

/// Registration input (§5.10.5 `POST /auth/register`), already parsed by the
/// API layer.
///
/// Spec: §5.10.5, §5.11.1
#[derive(Debug, Clone)]
pub struct RegistrationInput {
    pub name: String,
    pub slug: String,
    pub legal_form: String,
    pub register_nr: Option<String>,
    pub register_court: Option<String>,
    pub category: String,
    pub street: String,
    pub postal_code: String,
    pub locality: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub website: Option<String>,
    pub email: String,
    pub password: String,
    pub declaration_accepted: bool,
    pub declaration_version: String,
    pub terms_version: String,
}

/// The outcome of a registration attempt (§5.10.5): always `201` with
/// `{status: "pending"}` – also when the email is already registered (then
/// nothing is stored and M-12 goes to that address) or the honeypot is
/// filled (nothing stored, no mail).
///
/// Spec: §5.10.5, §5.11.1
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistrationOutcome {
    /// Club, account, token and M-01 were created.
    Created,
    /// The email is already registered: nothing stored, M-12 queued.
    EmailAlreadyRegistered,
}

/// RFC 3339 UTC now (storage convention §5.3).
fn now_str() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Validates a slug (§5.3): 3–40 characters of `[a-z0-9-]`, starting with a
/// letter, no trailing or double hyphen; not reserved. The caller checks
/// whether the slug is already taken (`slug_taken`).
///
/// Spec: §5.3 Slugs, §5.10.6 `slug_reserved`/`invalid_format`
pub fn validate_slug(data: &FedData, slug: &str) -> DomainResult<()> {
    let len = slug.chars().count();
    if !(3..=40).contains(&len)
        || !slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        || !slug.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        || slug.ends_with('-')
        || slug.contains("--")
    {
        return Err(DomainError::validation("slug", "invalid_format"));
    }
    if data.config.reserved_slugs().iter().any(|r| r == slug) {
        return Err(DomainError::validation("slug", "slug_reserved"));
    }
    Ok(())
}

/// Validates the registration input (§5.11.1, §5.10.5, §5.10.6). Returns the
/// normalised (lowercased) slug and email. Field errors carry the dotted
/// field name and the §5.10.6 code.
///
/// Spec: §5.11.1, §5.10.5, §5.10.6
pub fn validate_registration(
    data: &FedData,
    input: &RegistrationInput,
) -> DomainResult<(String, String)> {
    let slug = input.slug.to_lowercase();
    let email = input.email.to_lowercase();

    // Name: required, max 100 (§5.11.1).
    if input.name.trim().is_empty() {
        return Err(DomainError::validation("name", "required"));
    }
    if input.name.chars().count() > MAX_CLUB_NAME {
        return Err(DomainError::validation("name", "too_long"));
    }

    validate_slug(data, &slug)?;

    // Legal form: `registered`/`unregistered`; register number and court are
    // required for `registered` (§5.11.1).
    if !matches!(input.legal_form.as_str(), "registered" | "unregistered") {
        return Err(DomainError::validation("legal_form", "invalid_choice"));
    }
    if input.legal_form == "registered" {
        if input.register_nr.as_deref().unwrap_or("").trim().is_empty() {
            return Err(DomainError::validation("register_nr", "required"));
        }
        if input
            .register_court
            .as_deref()
            .unwrap_or("")
            .trim()
            .is_empty()
        {
            return Err(DomainError::validation("register_court", "required"));
        }
    }

    // Category: a §5.9.6 slug.
    if Category::from_slug(&input.category).is_none() {
        return Err(DomainError::validation("category", "invalid_choice"));
    }

    // Address: all three fields required (§5.10.5). A postal code that does
    // not match `[instance] postal_code_pattern` is only flagged for the
    // admin, not refused (§5.11.1) – see `registration_flags`.
    if input.street.trim().is_empty() {
        return Err(DomainError::validation("address.street", "required"));
    }
    if input.postal_code.trim().is_empty() {
        return Err(DomainError::validation("address.postal_code", "required"));
    }
    if input.postal_code.chars().count() > 16 {
        return Err(DomainError::validation("address.postal_code", "too_long"));
    }
    if input.locality.trim().is_empty() {
        return Err(DomainError::validation("address.locality", "required"));
    }

    // Location: both or none (`incomplete_location`); coordinates outside
    // `bbox` are only flagged, not refused (§5.11.1).
    match (input.lat, input.lon) {
        (None, None) | (Some(_), Some(_)) => {}
        _ => return Err(DomainError::validation("location", "incomplete_location")),
    }

    // Website: `https` only (§5.11.1).
    if let Some(website) = &input.website {
        if !website.trim().is_empty() {
            let url = url::Url::parse(website)
                .map_err(|_| DomainError::validation("website", "invalid_format"))?;
            if url.scheme() != "https" {
                return Err(DomainError::validation("website", "must_be_https"));
            }
        }
    }

    // Email: a simple format check (the verification mail proves it).
    if !email.contains('@') || email.starts_with('@') || email.ends_with('@') {
        return Err(DomainError::validation("email", "invalid_format"));
    }

    // Password policy (§5.11.2): blocklist plus club name, slug and email.
    if let Err(code) = crate::db::accounts::validate_password(
        &input.password,
        Some(&input.name),
        Some(&slug),
        Some(&email),
    ) {
        return Err(DomainError::validation("password", code));
    }

    // Self-declaration and terms: accepted, and the versions must match the
    // currently published texts (`outdated`, §5.10.6).
    if !input.declaration_accepted {
        return Err(DomainError::validation(
            "declaration_accepted",
            "must_be_true",
        ));
    }
    let declaration = crate::api::legal::declaration(&data.config);
    if input.declaration_version != declaration.version {
        return Err(DomainError::validation("declaration_version", "outdated"));
    }
    if let Some((terms_version, _)) =
        crate::api::legal::load_terms(&data.config).map_err(DomainError::internal)?
    {
        if input.terms_version != terms_version {
            return Err(DomainError::validation("terms_version", "outdated"));
        }
    }

    Ok((slug, email))
}

/// The §5.11.1 warning flags of a registration (not refused, only flagged
/// for the admin): `postal_code_outside_region` when the postal code does
/// not match `[instance] postal_code_pattern` (only when a pattern is set)
/// and `location_outside_region` when the coordinates lie outside
/// `[instance] bbox` (only when a bbox is set).
///
/// Spec: §5.11.1, §5.10.5 `AdminClub.flags`
pub fn flags_of(config: &crate::config::Config, club: &Actor) -> Vec<String> {
    let mut flags = Vec::new();
    if let Some(postal_code) = &club.postal_code {
        if let Some(re) = config.postal_code_regex() {
            if !re.is_match(postal_code) {
                flags.push("postal_code_outside_region".to_owned());
            }
        }
    }
    if let (Some(lat), Some(lon)) = (club.lat, club.lon) {
        if let Some([min_lon, min_lat, max_lon, max_lat]) = config.instance.bbox {
            if !(min_lon..=max_lon).contains(&lon) || !(min_lat..=max_lat).contains(&lat) {
                flags.push("location_outside_region".to_owned());
            }
        }
    }
    flags
}

/// Number of verified pending clubs (§5.11.1: at most 50).
///
/// Spec: §5.11.1
pub async fn count_verified_pending(data: &FedData) -> DomainResult<i64> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM actor a JOIN account acc ON acc.actor_id = a.id
         WHERE a.kind = 'group' AND a.status = 'pending' AND acc.email_verified_at IS NOT NULL",
    )
    .fetch_one(&data.db)
    .await
    .map_err(DomainError::internal)
}

/// Queues a mail inside the given transaction (§5.11.7, ADR 0019):
/// `mail_job` with `[smtp]`, `pending_mail` without.
///
/// Spec: §5.11.7, ADR 0019
pub(crate) async fn queue_mail_in_tx(
    data: &FedData,
    tx: &mut sqlx::SqliteTransaction<'_>,
    mail: &crate::mail::OutgoingMail,
) -> DomainResult<()> {
    let result = if crate::mail::smtp_enabled(data) {
        crate::mail::insert_job(&mut **tx, mail).await
    } else {
        crate::mail::insert_pending(&mut **tx, mail).await
    };
    result.map_err(DomainError::internal)
}

/// `register` (§5.11.1 step 1): validates the input, then creates the
/// `actor` (status `pending`, key pair generated) and the `account` (with
/// the verbatim self-declaration, its version, the terms version and
/// `declared_at`), a `verify_email` token (24 h, §5.11.2) and the M-01 mail
/// – all in one transaction (ADR 0019). Pending clubs are invisible
/// everywhere (AC-19).
///
/// When the email is already registered, nothing is stored and M-12 goes to
/// that address (at most one M-12 per address per 24 h, §5.11.7); the
/// response stays `201 {status: "pending"}` either way (§5.10.5).
///
/// Spec: §5.11.1, §5.11.2, §5.10.5, §5.11.7, §5.8 AC-19
pub async fn register(
    data: &FedData,
    input: &RegistrationInput,
) -> DomainResult<RegistrationOutcome> {
    let (slug, email) = validate_registration(data, input)?;

    // Email already registered: nothing stored, M-12 to that address
    // (§5.10.5, §5.11.7), throttled to one per address per 24 h.
    if crate::db::accounts::find_account_by_email(&data.db, &email)
        .await
        .map_err(DomainError::internal)?
        .is_some()
    {
        queue_m12_throttled(data, &email).await?;
        return Ok(RegistrationOutcome::EmailAlreadyRegistered);
    }

    // Slug taken by any actor row (pending/active/suspended/rejected;
    // deleted keeps its slug reserved forever, §5.3).
    if crate::db::actors::find_actor_by_slug(&data.db, &slug)
        .await
        .map_err(DomainError::internal)?
        .is_some()
    {
        return Err(DomainError::validation("slug", "slug_taken"));
    }

    // At most 50 verified pending clubs (§5.11.1).
    if count_verified_pending(data).await? >= MAX_VERIFIED_PENDING {
        return Err(DomainError::PendingLimitReached);
    }

    let declaration = crate::api::legal::declaration(&data.config);
    let terms_version = crate::api::legal::load_terms(&data.config)
        .map_err(DomainError::internal)?
        .map(|(v, _)| v)
        .unwrap_or_default();
    let pw_hash = crate::db::accounts::hash_password(&input.password)
        .await
        .map_err(DomainError::internal)?;
    let keys = crate::federation::actors::generate_keypair().map_err(DomainError::internal)?;
    let website = input
        .website
        .as_deref()
        .map(str::trim)
        .filter(|w| !w.is_empty());
    let ap_id = format!("{}/v/{}", data.config.base_url(), slug);

    let mut tx = data.db.begin().await.map_err(DomainError::internal)?;
    let actor: Actor = sqlx::query_as::<_, Actor>(
        "INSERT INTO actor
            (kind, slug, ap_id, name, summary, category, legal_form, register_nr, register_court, website, street, postal_code, locality, lat, lon, status, private_key_pem, public_key_pem)
         VALUES ('group', ?, ?, ?, '', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?)
         RETURNING *",
    )
    .bind(&slug)
    .bind(&ap_id)
    .bind(input.name.trim())
    .bind(&input.category)
    .bind(&input.legal_form)
    .bind(input.register_nr.as_deref())
    .bind(input.register_court.as_deref())
    .bind(website)
    .bind(input.street.trim())
    .bind(input.postal_code.trim())
    .bind(input.locality.trim())
    .bind(input.lat)
    .bind(input.lon)
    .bind(&keys.private_key)
    .bind(&keys.public_key)
    .fetch_one(&mut *tx)
    .await
    .map_err(DomainError::internal)?;

    let now = now_str();
    let account: Account = sqlx::query_as::<_, Account>(
        "INSERT INTO account (actor_id, email, pw_hash, is_admin, email_verified_at,
            declaration, declaration_version, terms_version, declared_at)
         VALUES (?, ?, ?, 0, NULL, ?, ?, ?, ?) RETURNING *",
    )
    .bind(actor.id)
    .bind(&email)
    .bind(&pw_hash)
    .bind(&declaration.text)
    .bind(&declaration.version)
    .bind(&terms_version)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await
    .map_err(DomainError::internal)?;

    let (token, _) = crate::db::tokens::create_token(
        &mut *tx,
        account.id,
        crate::db::tokens::VERIFY_EMAIL,
        None,
        crate::db::tokens::VERIFY_VALIDITY,
    )
    .await
    .map_err(DomainError::internal)?;

    // M-01 to the new address (§5.11.7), same transaction (ADR 0019).
    let link = data.config.web_verify_email_url(&token);
    let p = crate::mail::MailParams {
        link: &link,
        ..crate::mail::params_of(data, |_| ())
    };
    let mail = crate::mail::render(data.config.locale(), crate::mail::MailId::M01, &email, &p);
    queue_mail_in_tx(data, &mut tx, &mail).await?;

    tx.commit().await.map_err(DomainError::internal)?;
    Ok(RegistrationOutcome::Created)
}

/// Queues M-12 (§5.11.7) to an address that was used for a registration or
/// email change although it is already registered – at most one M-12 per
/// address per 24 h (the `mail_job(kind, to_address, created_at)` index,
/// §5.3).
///
/// Spec: §5.11.7, §5.3
pub async fn queue_m12_throttled(data: &FedData, email: &str) -> DomainResult<()> {
    let since = (chrono::Utc::now() - chrono::Duration::hours(24))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let recent_jobs = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM mail_job WHERE kind = 'm12' AND to_address = ? AND created_at > ?",
    )
    .bind(email)
    .bind(&since)
    .fetch_one(&data.db)
    .await
    .map_err(DomainError::internal)?;
    let recent_pending = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM pending_mail WHERE kind = 'm12' AND to_address = ? AND created_at > ?",
    )
    .bind(email)
    .bind(&since)
    .fetch_one(&data.db)
    .await
    .map_err(DomainError::internal)?;
    if recent_jobs + recent_pending > 0 {
        return Ok(());
    }
    let reset_link = data.config.web_forgot_password_url();
    let p = crate::mail::MailParams {
        reset_link: &reset_link,
        ..crate::mail::params_of(data, |_| ())
    };
    let mail = crate::mail::render(data.config.locale(), crate::mail::MailId::M12, email, &p);
    crate::mail::queue(data, &mail)
        .await
        .map_err(DomainError::internal)
}

/// Verification of a registration (§5.11.1 step 2): sets `email_verified_at`
/// and notifies `admin_email` with M-02 (club name, slug, locality, flags,
/// admin link) in the same transaction (ADR 0019) – only while the club is
/// still `pending`. Returns the club.
///
/// Spec: §5.11.1, §5.11.7, §5.8 AC-19
pub async fn confirm_registration(data: &FedData, account: &Account) -> DomainResult<Actor> {
    let actor_id = account.actor_id.ok_or(DomainError::NotFound)?;
    let club = crate::db::actors::find_actor_by_id(&data.db, actor_id)
        .await
        .map_err(DomainError::internal)?
        .ok_or(DomainError::NotFound)?;

    let mut tx = data.db.begin().await.map_err(DomainError::internal)?;
    let now = now_str();
    sqlx::query(
        "UPDATE account SET email_verified_at = COALESCE(email_verified_at, ?) WHERE id = ?",
    )
    .bind(&now)
    .bind(account.id)
    .execute(&mut *tx)
    .await
    .map_err(DomainError::internal)?;

    // M-02 to admin_email (§5.11.7), same transaction (ADR 0019). Only for a
    // club that is still pending – an email change must not notify.
    if club.status == "pending" {
        let flags = flags_of(&data.config, &club);
        let flag_refs: Vec<&str> = flags.iter().map(String::as_str).collect();
        let admin_link = data.config.web_admin_club_url(club.id);
        let locality = club.locality.clone().unwrap_or_default();
        let p = crate::mail::MailParams {
            club: &club.name,
            slug: &club.slug,
            locality: &locality,
            flags: &flag_refs,
            admin_link: &admin_link,
            ..crate::mail::params_of(data, |_| ())
        };
        let mail = crate::mail::render(
            data.config.locale(),
            crate::mail::MailId::M02,
            &data.config.admin_email,
            &p,
        );
        queue_mail_in_tx(data, &mut tx, &mail).await?;
    }
    tx.commit().await.map_err(DomainError::internal)?;
    Ok(club)
}

/// Approve a registration (§5.11.1 step 3): `pending` → `active`,
/// `approved_at` set, M-03 to the club, audit entry. Nothing is federated
/// until the club publishes.
///
/// Spec: §5.11.1, §5.11.5, §5.11.7, §5.8 AC-19
pub async fn approve_club(
    data: &FedData,
    slug: &str,
    actor: Option<crate::domain::moderation::ModerationActor>,
) -> DomainResult<Actor> {
    let club = club_by_slug(data, slug).await?;
    if club.status != "pending" {
        return Err(DomainError::InvalidState);
    }
    let mut tx = data.db.begin().await.map_err(DomainError::internal)?;
    let now = now_str();
    let updated = sqlx::query_as::<_, Actor>(
        "UPDATE actor SET status = 'active', approved_at = ?, updated_at = ?
         WHERE id = ? RETURNING *",
    )
    .bind(&now)
    .bind(&now)
    .bind(club.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(DomainError::internal)?;

    // M-03 to the club's address (§5.11.7), same transaction (ADR 0019).
    let address = sqlx::query_scalar::<_, String>("SELECT email FROM account WHERE actor_id = ?")
        .bind(club.id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    if let Some(address) = address {
        let handle = format!("@{}@{}", club.slug, data.config.domain);
        let club_url = data.config.web_club_url(&club.slug);
        let login_link = data.config.web_login_url();
        let p = crate::mail::MailParams {
            club: &club.name,
            handle: &handle,
            club_url: &club_url,
            login_link: &login_link,
            ..crate::mail::params_of(data, |_| ())
        };
        let mail =
            crate::mail::render(data.config.locale(), crate::mail::MailId::M03, &address, &p);
        queue_mail_in_tx(data, &mut tx, &mail).await?;
    }
    tx.commit().await.map_err(DomainError::internal)?;
    crate::db::audit::log(
        &data.db,
        actor.map(|a| a.account_id),
        "approve",
        Some(slug),
        if actor.is_some() { "api" } else { "cli" },
    )
    .await
    .map_err(DomainError::internal)?;
    Ok(updated)
}

/// Reject a registration (§5.11.1 step 4): `pending` → `rejected` with the
/// reason, M-04 with the reason to the club, audit entry. Data is purged and
/// the slug released after 30 days (retention, §5.13). Nothing is federated.
///
/// Spec: §5.11.1, §5.11.5, §5.11.7, §5.8 AC-19
pub async fn reject_club(
    data: &FedData,
    slug: &str,
    reason: &str,
    actor: Option<crate::domain::moderation::ModerationActor>,
) -> DomainResult<Actor> {
    let club = club_by_slug(data, slug).await?;
    if club.status != "pending" {
        return Err(DomainError::InvalidState);
    }
    let mut tx = data.db.begin().await.map_err(DomainError::internal)?;
    let now = now_str();
    let updated = sqlx::query_as::<_, Actor>(
        "UPDATE actor SET status = 'rejected', status_reason = ?, updated_at = ?
         WHERE id = ? RETURNING *",
    )
    .bind(reason)
    .bind(&now)
    .bind(club.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(DomainError::internal)?;

    // M-04 with the reason to the club's address (§5.11.7), same transaction.
    let address = sqlx::query_scalar::<_, String>("SELECT email FROM account WHERE actor_id = ?")
        .bind(club.id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    if let Some(address) = address {
        let p = crate::mail::MailParams {
            club: &club.name,
            reason,
            ..crate::mail::params_of(data, |_| ())
        };
        let mail =
            crate::mail::render(data.config.locale(), crate::mail::MailId::M04, &address, &p);
        queue_mail_in_tx(data, &mut tx, &mail).await?;
    }
    tx.commit().await.map_err(DomainError::internal)?;
    crate::db::audit::log(
        &data.db,
        actor.map(|a| a.account_id),
        "reject",
        Some(slug),
        if actor.is_some() { "api" } else { "cli" },
    )
    .await
    .map_err(DomainError::internal)?;
    Ok(updated)
}

/// Loads a club (kind `group`) by slug regardless of status.
///
/// Spec: §5.11.1
async fn club_by_slug(data: &FedData, slug: &str) -> DomainResult<Actor> {
    sqlx::query_as::<_, Actor>("SELECT * FROM actor WHERE slug = ? AND kind = 'group'")
        .bind(slug)
        .fetch_optional(&data.db)
        .await
        .map_err(DomainError::internal)?
        .ok_or(DomainError::NotFound)
}
