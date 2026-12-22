//! Moderation effects (§5.11.5), driven by the CLI in the pilot (§4.1) and
//! by the admin API (§5.10.3, issue #30): suspend/unsuspend/delete of a
//! club, domain blocks. Every action writes an `audit_log` entry naming the
//! acting account (API) or `account_id` NULL with `detail = 'cli'` (CLI).
//! The mails of §5.11.7 (M-05 suspend, M-06 unsuspend, M-10 delete) are
//! queued in the same transaction as the status change, so the CLI and the
//! admin API send them alike (ADR 0019).
//!
//! - Suspend: `403` on the AS2 URLs/inbox (§5.2, done), hidden from API and
//!   feeds (selection filters on `active`), no new deliveries (the worker
//!   skips suspended actors), nothing federated; reversible.
//! - Delete: `Delete{Group}` (Tombstone) to club and relay followers as
//!   `delivery_job` rows, then events, notes, followers and inbox items of
//!   the club, its account and sessions are purged; the `actor` row stays with
//!   status `deleted` (slug reserved, `410`).
//! - Domain block: inbound `403` (verifier, done), no deliveries or fetches,
//!   pending jobs of the host become `failed`, its followers and inbox
//!   items are deleted. Blocking an already blocked domain →
//!   `InvalidState` (`409 invalid_state`, §5.10.5).
//!
//! Spec: §5.11.5, §5.2, §5.6, §5.10.5, §5.13.2

use crate::db::audit;
use crate::db::blocks::insert_domain_block;
use crate::db::models::Actor;
use crate::domain::error::{DomainError, DomainResult};
use crate::federation::activities::enqueue_activity_with_extra_tx;
use crate::federation::FedData;
use sqlx::SqlitePool;

/// The account that performed a moderation action (§5.11.5 audit log): its
/// id goes to `audit_log.account_id` and, for domain blocks, to
/// `domain_block.created_by` (shown as the account email in the API,
/// §5.10.5). `None` = the CLI (`account_id` NULL, `detail = 'cli'`).
///
/// Spec: §5.11.5, §5.10.5
#[derive(Debug, Clone, Copy)]
pub struct ModerationActor {
    pub account_id: i64,
}

/// `detail` of the audit entry: the channel of the action (§5.11.5).
///
/// Spec: §5.11.5
fn audit_detail(actor: Option<ModerationActor>) -> &'static str {
    match actor {
        Some(_) => "api",
        None => "cli",
    }
}

/// RFC 3339 UTC now (storage convention §5.3).
fn now_str() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Queues a moderation mail inside the given transaction – the mail is
/// never lost if the process dies between the status change and the send
/// (§5.11.7, ADR 0019): M-05 suspend and M-06 unsuspend (§5.11.7) with
/// `reason`, M-10 delete with the local date.
///
/// Spec: §5.11.7, ADR 0019
async fn queue_moderation_mail(
    data: &FedData,
    tx: &mut sqlx::SqliteTransaction<'_>,
    kind: crate::mail::MailId,
    to: &str,
    club: &str,
    reason: &str,
) -> DomainResult<()> {
    let date = data
        .config
        .locale()
        .mail_date(chrono::Utc::now(), &data.config.instance.timezone);
    let p = crate::mail::MailParams {
        club,
        reason,
        date: &date,
        ..crate::mail::params_of(data, |_| ())
    };
    let mail = crate::mail::render(data.config.locale(), kind, to, &p);
    if crate::mail::smtp_enabled(data) {
        crate::mail::insert_job(&mut **tx, &mail).await
    } else {
        crate::mail::insert_pending(&mut **tx, &mail).await
    }
    .map_err(DomainError::internal)?;
    Ok(())
}

/// Unix milliseconds (for the `Delete` activity id, §5.4.5).
fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Loads a club (kind `group`) by slug regardless of status.
///
/// Spec: §5.11.5
async fn club_by_slug(data: &FedData, slug: &str) -> DomainResult<Actor> {
    sqlx::query_as::<_, Actor>("SELECT * FROM actor WHERE slug = ? AND kind = 'group'")
        .bind(slug)
        .fetch_optional(&data.db)
        .await
        .map_err(DomainError::internal)?
        .ok_or(DomainError::NotFound)
}

/// Suspends a club (`active` → `suspended`, §5.11.5): status `suspended`
/// with reason; AS2 `403`, WebFinger `404`, hidden from API/feeds, no new
/// deliveries, nothing federated. M-05 (§5.11.7) goes to the club's
/// address in the same transaction as the status change (ADR 0019). Audit
/// entry names the acting account (`detail = "api"`) or the CLI
/// (`detail = "cli"`).
///
/// Spec: §5.11.5, §5.2, §5.10.5, §5.11.7
pub async fn suspend_club(
    data: &FedData,
    slug: &str,
    reason: &str,
    actor: Option<ModerationActor>,
) -> DomainResult<Actor> {
    let club = club_by_slug(data, slug).await?;
    if club.status != "active" {
        return Err(DomainError::InvalidState); // only active → suspended (§5.11.5)
    }
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(DomainError::internal)?;
    let updated = sqlx::query_as::<_, Actor>(
        "UPDATE actor SET status = 'suspended', status_reason = ?, updated_at = ?
         WHERE id = ? RETURNING *",
    )
    .bind(reason)
    .bind(now_str())
    .bind(club.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(DomainError::internal)?;
    // §5.15.5: suspending pauses the club's feed sources and drops their
    // pending poll jobs; unsuspending resumes nothing.
    crate::db::feed_import::pause_club_sources(&mut tx, club.id)
        .await
        .map_err(DomainError::internal)?;
    // M-05 to the club's address (§5.11.7), same transaction (ADR 0019).
    let account = sqlx::query_scalar::<_, String>("SELECT email FROM account WHERE actor_id = ?")
        .bind(club.id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    if let Some(address) = account {
        queue_moderation_mail(
            data,
            &mut tx,
            crate::mail::MailId::M05,
            &address,
            &club.name,
            reason,
        )
        .await?;
    }
    tx.commit().await.map_err(DomainError::internal)?;
    audit::log(
        &data.db,
        actor.map(|a| a.account_id),
        "suspend",
        Some(slug),
        audit_detail(actor),
    )
    .await
    .map_err(DomainError::internal)?;
    Ok(updated)
}

/// Unsuspends a club (`suspended` → `active`, reason cleared; §5.11.5:
/// unsuspend restores everything, no replay). M-06 (§5.11.7) goes to the
/// club's address in the same transaction. Audit entry.
///
/// Spec: §5.11.5, §5.10.5, §5.11.7
pub async fn unsuspend_club(
    data: &FedData,
    slug: &str,
    actor: Option<ModerationActor>,
) -> DomainResult<Actor> {
    let club = club_by_slug(data, slug).await?;
    if club.status != "suspended" {
        return Err(DomainError::InvalidState); // only suspended → active (§5.11.5)
    }
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(DomainError::internal)?;
    let updated = sqlx::query_as::<_, Actor>(
        "UPDATE actor SET status = 'active', status_reason = NULL, approved_at = COALESCE(approved_at, ?), updated_at = ?
         WHERE id = ? RETURNING *",
    )
    .bind(now_str())
    .bind(now_str())
    .bind(club.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(DomainError::internal)?;
    // M-06 to the club's address (§5.11.7), same transaction (ADR 0019).
    let account = sqlx::query_scalar::<_, String>("SELECT email FROM account WHERE actor_id = ?")
        .bind(club.id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    if let Some(address) = account {
        queue_moderation_mail(
            data,
            &mut tx,
            crate::mail::MailId::M06,
            &address,
            &club.name,
            "",
        )
        .await?;
    }
    tx.commit().await.map_err(DomainError::internal)?;
    audit::log(
        &data.db,
        actor.map(|a| a.account_id),
        "unsuspend",
        Some(slug),
        audit_detail(actor),
    )
    .await
    .map_err(DomainError::internal)?;
    Ok(updated)
}

/// Approves a pending registration (§5.11.1 step 3): `pending` → `active`
/// with `approved_at`; the club becomes discoverable everywhere. Nothing is
/// federated until the club publishes. M-03 (§5.11.7) goes to the club's
/// address in the same transaction as the status change (ADR 0019). Audit
/// entry names the acting account (`detail = "api"`) or the CLI
/// (`detail = "cli"`).
///
/// Spec: §5.11.1, §5.10.3, §5.11.7, §5.8 AC-19
pub async fn approve_club(
    data: &FedData,
    slug: &str,
    actor: Option<ModerationActor>,
) -> DomainResult<Actor> {
    let club = club_by_slug(data, slug).await?;
    if club.status != "pending" {
        return Err(DomainError::InvalidState); // only pending → active (§5.11.1)
    }
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(DomainError::internal)?;
    let updated = sqlx::query_as::<_, Actor>(
        "UPDATE actor SET status = 'active', approved_at = COALESCE(approved_at, ?), updated_at = ?
         WHERE id = ? AND status = 'pending' RETURNING *",
    )
    .bind(now_str())
    .bind(now_str())
    .bind(club.id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(DomainError::internal)?
    // A concurrent approve or reject won the race (the check above ran
    // outside the transaction): nothing changes, no second mail.
    .ok_or(DomainError::InvalidState)?;
    // M-03 to the club's address (§5.11.7), same transaction (ADR 0019).
    let account = sqlx::query_scalar::<_, String>("SELECT email FROM account WHERE actor_id = ?")
        .bind(club.id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    if let Some(address) = account {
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
        if crate::mail::smtp_enabled(data) {
            crate::mail::insert_job(&mut *tx, &mail).await
        } else {
            crate::mail::insert_pending(&mut *tx, &mail).await
        }
        .map_err(DomainError::internal)?;
    }
    tx.commit().await.map_err(DomainError::internal)?;
    audit::log(
        &data.db,
        actor.map(|a| a.account_id),
        "approve",
        Some(slug),
        audit_detail(actor),
    )
    .await
    .map_err(DomainError::internal)?;
    Ok(updated)
}

/// Rejects a pending registration (§5.11.1 step 4, reason required):
/// `pending` → `rejected` with the reason as `status_reason`; M-04
/// (§5.11.7) with the reason goes to the club's address in the same
/// transaction; the data (events, notes, followers, account, sessions) is
/// purged – nothing was ever federated, so no `Delete` is sent. The
/// `actor` row stays (slug reserved, §5.3) until the retention job releases
/// it 30 days after the rejection. Audit entry.
///
/// Spec: §5.11.1, §5.10.3, §5.11.7, §5.3 Slugs, §5.8 AC-19
pub async fn reject_club(
    data: &FedData,
    slug: &str,
    reason: &str,
    actor: Option<ModerationActor>,
) -> DomainResult<()> {
    let club = club_by_slug(data, slug).await?;
    if club.status != "pending" {
        return Err(DomainError::InvalidState); // only pending → rejected (§5.11.1)
    }
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(DomainError::internal)?;
    // The state change comes first and only from `pending` (the check above
    // ran outside the transaction): a concurrent approve or reject makes this
    // a no-op, so an approved club is never purged and no second M-04 goes
    // out. The personal data on the actor row (address, register data,
    // website, coordinates) is cleared now; the row itself only keeps the
    // slug reserved (§5.3) until the retention job removes it.
    let changed = sqlx::query(
        "UPDATE actor SET status = 'rejected', status_reason = ?, updated_at = ?,
             street = NULL, postal_code = NULL, locality = NULL, lat = NULL, lon = NULL,
             register_nr = NULL, register_court = NULL, website = NULL
         WHERE id = ? AND status = 'pending'",
    )
    .bind(reason)
    .bind(now_str())
    .bind(club.id)
    .execute(&mut *tx)
    .await
    .map_err(DomainError::internal)?
    .rows_affected();
    if changed == 0 {
        return Err(DomainError::InvalidState);
    }
    // M-04 with the reason (§5.11.7) before the account purge – the
    // address goes with the account (ADR 0019).
    let account = sqlx::query_scalar::<_, String>("SELECT email FROM account WHERE actor_id = ?")
        .bind(club.id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    if let Some(address) = &account {
        let p = crate::mail::MailParams {
            club: &club.name,
            reason,
            ..crate::mail::params_of(data, |_| ())
        };
        let mail = crate::mail::render(data.config.locale(), crate::mail::MailId::M04, address, &p);
        if crate::mail::smtp_enabled(data) {
            crate::mail::insert_job(&mut *tx, &mail).await
        } else {
            crate::mail::insert_pending(&mut *tx, &mail).await
        }
        .map_err(DomainError::internal)?;
    }
    // Sessions cascade from account.
    sqlx::query("DELETE FROM event WHERE actor_id = ?")
        .bind(club.id)
        .execute(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    sqlx::query("DELETE FROM note WHERE actor_id = ?")
        .bind(club.id)
        .execute(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    sqlx::query("DELETE FROM follower WHERE local_actor_id = ?")
        .bind(club.id)
        .execute(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    sqlx::query("DELETE FROM inbox_queue WHERE target_actor_id = ?")
        .bind(club.id)
        .execute(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    sqlx::query("DELETE FROM account WHERE actor_id = ?")
        .bind(club.id)
        .execute(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    tx.commit().await.map_err(DomainError::internal)?;
    // Reactions and inbox items of a pending club (none can exist, it was
    // never public) are cleaned anyway, like in `delete_club` (§5.13.2).
    crate::db::reactions::remove_for_club(&data.db, &data.config.base_url(), club.id)
        .await
        .map_err(DomainError::internal)?;
    crate::db::inbox_items::delete_for_club(&data.db, club.id)
        .await
        .map_err(DomainError::internal)?;
    audit::log(
        &data.db,
        actor.map(|a| a.account_id),
        "reject",
        Some(slug),
        audit_detail(actor),
    )
    .await
    .map_err(DomainError::internal)?;
    Ok(())
}

/// Deletes a club irreversibly (§5.11.5): `Delete{Group}` with a `Tombstone`
/// to the club's and the relay's followers (as `delivery_job` rows, signed
/// by the club), then events, notes, followers, inbox items, account and
/// sessions are purged; the `actor` row stays `deleted` (slug reserved,
/// `410`). Audit entry. The private key is removed by the delivery worker
/// once all `Delete{Group}` jobs of this activity are finished (§5.6).
///
/// Spec: §5.11.5, §5.6, §5.4.5, §5.10.5
pub async fn delete_club(
    data: &FedData,
    slug: &str,
    actor: Option<ModerationActor>,
) -> DomainResult<()> {
    let club = club_by_slug(data, slug).await?;
    if !matches!(club.status.as_str(), "pending" | "active" | "suspended") {
        return Err(DomainError::InvalidState); // deleted/rejected: no-op (§5.11.5)
    }
    // Delete{Group} with Tombstone (§5.4.5 activity id, §5.6 shapes).
    let delete_id = format!("{}#delete-{}", club.ap_id, unix_ms());
    let delete = serde_json::json!({
        "@context": ["https://www.w3.org/ns/activitystreams", "https://w3id.org/security/v1"],
        "id": delete_id,
        "type": "Delete",
        "actor": club.ap_id,
        "object": {
            "id": club.ap_id,
            "type": "Tombstone",
            "formerType": "Group",
        },
        "to": ["https://www.w3.org/ns/activitystreams#Public"],
        "cc": [format!("{}/followers", club.ap_id)],
    });
    let mut targets = vec![club.id];
    if let Some(relay) = crate::db::actors::find_actor_by_slug(&data.db, "relay")
        .await
        .map_err(DomainError::internal)?
    {
        targets.push(relay.id);
    }
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(DomainError::internal)?;
    // The servers of authors the club replied to hold copies too (§5.6).
    let replied = crate::db::queue::list_replied_actor_inboxes(&mut *tx, club.id)
        .await
        .map_err(DomainError::internal)?;
    enqueue_activity_with_extra_tx(&mut tx, &club, &delete, &targets, replied)
        .await
        .map_err(DomainError::internal)?;
    tx.commit().await.map_err(DomainError::internal)?;
    // Purge (§5.11.5). Reactions to the club's objects go first (§5.13.2).
    // The `actor` row stays (status `deleted`), so the club's inbox items are
    // deleted explicitly. The rest of the purge runs in one transaction
    // together with the M-10 mail (§5.11.7) to the last address – the
    // address is purged with the account, so the mail must be queued first.
    crate::db::reactions::remove_for_club(&data.db, &data.config.base_url(), club.id)
        .await
        .map_err(DomainError::internal)?;
    crate::db::inbox_items::delete_for_club(&data.db, club.id)
        .await
        .map_err(DomainError::internal)?;
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(DomainError::internal)?;
    let last_address =
        sqlx::query_scalar::<_, String>("SELECT email FROM account WHERE actor_id = ?")
            .bind(club.id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(DomainError::internal)?;
    if let Some(address) = &last_address {
        queue_moderation_mail(
            data,
            &mut tx,
            crate::mail::MailId::M10,
            address,
            &club.name,
            "",
        )
        .await?;
    }
    // Sessions cascade from account.
    sqlx::query("DELETE FROM event WHERE actor_id = ?")
        .bind(club.id)
        .execute(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    sqlx::query("DELETE FROM note WHERE actor_id = ?")
        .bind(club.id)
        .execute(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    sqlx::query("DELETE FROM follower WHERE local_actor_id = ?")
        .bind(club.id)
        .execute(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    sqlx::query("DELETE FROM inbox_queue WHERE target_actor_id = ?")
        .bind(club.id)
        .execute(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    // §5.15.5: club deletion purges every feed source, item, origin
    // tombstone and poll job of the club.
    crate::db::feed_import::purge_club(&mut tx, club.id)
        .await
        .map_err(DomainError::internal)?;
    sqlx::query("DELETE FROM account WHERE actor_id = ?")
        .bind(club.id)
        .execute(&mut *tx)
        .await
        .map_err(DomainError::internal)?;
    sqlx::query(
        "UPDATE actor SET status = 'deleted', status_reason = 'deleted', updated_at = ? WHERE id = ?",
    )
    .bind(now_str())
    .bind(club.id)
    .execute(&mut *tx)
    .await
    .map_err(DomainError::internal)?;
    tx.commit().await.map_err(DomainError::internal)?;
    audit::log(
        &data.db,
        actor.map(|a| a.account_id),
        "delete",
        Some(slug),
        audit_detail(actor),
    )
    .await
    .map_err(DomainError::internal)?;
    Ok(())
}

/// Normalizes a domain for a block: lowercase, no scheme, no path, no
/// port (§5.10.5: a plain host name).
///
/// Spec: §5.11.5
pub fn normalize_domain(domain: &str) -> DomainResult<String> {
    let host = if let Ok(url) = url::Url::parse(&format!("https://{domain}")) {
        url.host_str().map(|h| h.to_lowercase()).unwrap_or_default()
    } else {
        String::new()
    };
    if host.is_empty() || host != domain.to_lowercase() || domain.contains('/') {
        return Err(DomainError::validation("domain", "invalid_format"));
    }
    Ok(host)
}

/// Blocks a domain (§5.11.5): inbound from the domain and subdomains gets
/// `403` (verifier), no deliveries or fetches, pending jobs of the host
/// become `failed`, its followers and inbox items are deleted. An existing
/// block → `InvalidState` (`409`, §5.10.5). Audit entry;
/// `domain_block.created_by` stores the acting account id (API) or `'cli'`.
///
/// Spec: §5.11.5, §5.10.5, §5.12
pub async fn block_domain(
    data: &FedData,
    domain: &str,
    reason: &str,
    public_note: Option<&str>,
    actor: Option<ModerationActor>,
) -> DomainResult<()> {
    let domain = normalize_domain(domain)?;
    if crate::db::blocks::find_domain_block(&data.db, &domain)
        .await
        .map_err(DomainError::internal)?
        .is_some()
    {
        return Err(DomainError::InvalidState); // already blocked (§5.10.5)
    }
    let created_by = match actor {
        Some(a) => a.account_id.to_string(),
        None => "cli".to_owned(),
    };
    insert_domain_block(
        &data.db,
        &domain,
        Some(reason),
        public_note,
        Some(&created_by),
    )
    .await
    .map_err(DomainError::internal)?;
    fail_pending_jobs_for_host(&data.db, &domain)
        .await
        .map_err(DomainError::internal)?;
    delete_followers_of_host(&data.db, &domain)
        .await
        .map_err(DomainError::internal)?;
    delete_inbox_items_of_host(&data.db, &domain)
        .await
        .map_err(DomainError::internal)?;
    crate::db::inbox_items::delete_of_host(&data.db, &domain)
        .await
        .map_err(DomainError::internal)?;
    audit::log(
        &data.db,
        actor.map(|a| a.account_id),
        "block",
        Some(&domain),
        audit_detail(actor),
    )
    .await
    .map_err(DomainError::internal)?;
    Ok(())
}

/// Removes a domain block (§5.11.5: unblocking restores nothing). Audit
/// entry.
///
/// Spec: §5.11.5, §5.10.5
pub async fn unblock_domain(
    data: &FedData,
    domain: &str,
    actor: Option<ModerationActor>,
) -> DomainResult<()> {
    let domain = normalize_domain(domain)?;
    let result = sqlx::query("DELETE FROM domain_block WHERE domain = ?")
        .bind(&domain)
        .execute(&data.db)
        .await
        .map_err(DomainError::internal)?;
    if result.rows_affected() == 0 {
        return Err(DomainError::NotFound);
    }
    audit::log(
        &data.db,
        actor.map(|a| a.account_id),
        "unblock",
        Some(&domain),
        audit_detail(actor),
    )
    .await
    .map_err(DomainError::internal)?;
    Ok(())
}

/// Pending delivery jobs to the blocked host (or a subdomain) become
/// `failed` (§5.11.5).
///
/// Spec: §5.11.5, §5.6
async fn fail_pending_jobs_for_host(pool: &SqlitePool, domain: &str) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE delivery_job SET status = 'failed', last_error = 'domain blocked'
         WHERE status = 'pending' AND (host = ? OR host LIKE ?)",
    )
    .bind(domain)
    .bind(format!("%.{domain}"))
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Deletes the followers whose inbox lives on the blocked host or a
/// subdomain (§5.11.5).
///
/// Spec: §5.11.5
async fn delete_followers_of_host(pool: &SqlitePool, domain: &str) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        "DELETE FROM follower WHERE inbox LIKE ? OR inbox LIKE ? OR shared_inbox LIKE ? OR shared_inbox LIKE ?",
    )
    .bind(format!("%://{domain}/%"))
    .bind(format!("%://%.{domain}/%"))
    .bind(format!("%://{domain}/%"))
    .bind(format!("%://%.{domain}/%"))
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Deletes queued inbox items whose activity comes from the blocked host
/// (§5.11.5) – matched on the `actor` URI in the stored activity JSON.
///
/// Spec: §5.11.5
async fn delete_inbox_items_of_host(pool: &SqlitePool, domain: &str) -> Result<u64, sqlx::Error> {
    let result =
        sqlx::query("DELETE FROM inbox_queue WHERE activity_json LIKE ? OR activity_json LIKE ?")
            .bind(format!("%\"actor\":\"%://{domain}/%\"%"))
            .bind(format!("%\"actor\":\"%://%.{domain}/%\"%"))
            .execute(pool)
            .await?;
    Ok(result.rows_affected())
}
