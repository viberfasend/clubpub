//! Inbound feed import storage: `feed_source`, `feed_item` and the durable
//! `feed_poll_job` queue (ADR 0022).
//!
//! All timestamps passed in are UTC `YYYY-MM-DDTHH:MM:SSZ`, so that they
//! compare as text. JSON columns are opaque strings here. Every read and
//! write on behalf of a club is scoped by `actor_id`.
//!
//! Spec: §5.3 `feed_source`, `feed_item`, `feed_poll_job`, §5.15.3–§5.15.7

use sha2::{Digest, Sha256};
use sqlx::{SqliteConnection, SqliteExecutor, SqlitePool};

use crate::federation::FedData;
use crate::mail::MailId;

/// A `feed_source` row.
///
/// Spec: §5.3 `feed_source`
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FeedSource {
    pub id: String,
    pub actor_id: i64,
    pub url: String,
    pub url_hash: String,
    pub status: String,
    pub default_kind: String,
    pub publish_policy: String,
    pub mapping_json: String,
    pub mapping_version: i64,
    pub poll_interval_seconds: i64,
    pub ai_assistance: bool,
    pub ai_notice_version: Option<String>,
    pub terms_version: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub last_polled_at: Option<String>,
    pub last_success_at: Option<String>,
    pub next_poll_at: Option<String>,
    pub consecutive_failures: i64,
    pub last_error_code: Option<String>,
    pub last_error_at: Option<String>,
    pub failure_notified_at: Option<String>,
    pub review_notified_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// A `feed_item` row.
///
/// Spec: §5.3 `feed_item`
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FeedItem {
    pub id: String,
    pub source_id: String,
    pub actor_id: i64,
    pub external_id: String,
    pub identity_key: String,
    pub identity_strong: bool,
    pub source_url: Option<String>,
    pub title: String,
    pub content_text: String,
    pub content_hash: String,
    pub source_published_at: Option<String>,
    pub source_updated_at: Option<String>,
    pub categories_json: String,
    pub payload_json: String,
    pub suggested_kind: String,
    pub classification_source: String,
    pub ai_metadata_json: Option<String>,
    pub reviewed_kind: Option<String>,
    pub status: String,
    pub validation_json: String,
    pub object_type: Option<String>,
    pub object_uuid: Option<String>,
    pub ignore_reason: Option<String>,
    pub first_seen_at: String,
    pub last_seen_at: String,
    pub created_at: String,
    pub updated_at: String,
}

/// A `feed_poll_job` row.
///
/// Spec: §5.3 `feed_poll_job`
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FeedPollJob {
    pub id: i64,
    pub source_id: String,
    pub attempts: i64,
    pub next_attempt_at: String,
    pub claimed_until: Option<String>,
    pub status: String,
    pub last_error: Option<String>,
    pub created_at: String,
}

/// The owner-configurable values of a source.
///
/// Spec: §5.15.6 `FeedSourceInput`
#[derive(Debug, Clone)]
pub struct SourceConfig<'a> {
    pub url: &'a str,
    pub default_kind: &'a str,
    pub publish_policy: &'a str,
    pub mapping_json: &'a str,
    pub mapping_version: i64,
    pub poll_interval_seconds: i64,
    pub ai_assistance: bool,
    pub ai_notice_version: Option<&'a str>,
    pub terms_version: &'a str,
}

/// The normalized draft of one feed item, as produced by the adapter.
///
/// Spec: §5.15.2, §5.15.3
#[derive(Debug, Clone)]
pub struct ItemDraft<'a> {
    pub external_id: &'a str,
    pub identity_key: &'a str,
    pub identity_strong: bool,
    pub source_url: Option<&'a str>,
    pub title: &'a str,
    pub content_text: &'a str,
    pub content_hash: &'a str,
    pub source_published_at: Option<&'a str>,
    pub source_updated_at: Option<&'a str>,
    pub categories_json: &'a str,
    pub payload_json: &'a str,
    pub suggested_kind: &'a str,
    pub classification_source: &'a str,
    pub ai_metadata_json: Option<&'a str>,
    pub validation_json: &'a str,
}

/// Result of [`upsert_item`].
///
/// Spec: §5.15.4 (identity and changes)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Upsert {
    /// A new draft with this item id.
    Created(String),
    /// Same identity and content hash: `last_seen_at` moved and an undecided
    /// draft was reclassified.
    Unchanged(String),
    /// Same identity, new content hash. `previous_status` is the status
    /// before the change; `published` tells whether an object exists.
    Updated {
        id: String,
        previous_status: String,
        published: bool,
    },
    /// The strong identity belongs to another source of the club.
    Duplicate(String),
    /// The identity is an origin tombstone of a deleted source.
    Tombstoned(String),
    /// The source does not exist for this club or is deleted.
    SourceGone,
}

/// An owner or publisher decision on a draft.
///
/// Spec: §5.15.3, §5.15.6 `PATCH /api/v1/me/feed-items/{id}`
#[derive(Debug, Clone)]
pub struct ItemReview<'a> {
    /// The content hash the decision was made on (stale drafts are refused).
    pub content_hash: &'a str,
    pub reviewed_kind: Option<&'a str>,
    pub classification_source: &'a str,
    pub payload_json: &'a str,
    pub validation_json: &'a str,
    /// `pending`, `approved` or `ignored`.
    pub status: &'a str,
    pub ignore_reason: Option<&'a str>,
}

/// Rows removed by [`purge_expired`].
///
/// Spec: §5.15.7 (retention)
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Purged {
    pub items: u64,
    pub jobs: u64,
    pub mappings: u64,
    pub sources: u64,
}

/// SHA-256 (hex) of the full feed URL; the only URL-derived value that may
/// be logged (§5.15.7).
///
/// Spec: §5.15.7
pub fn url_hash(url: &str) -> String {
    Sha256::digest(url.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Inserts a `pending` source unless the club already has
/// `max_per_club` sources (deleted ones do not count); then `None`.
///
/// Spec: §5.15.3 (setup), §5.15.7 `max_sources_per_club`
pub async fn insert_source(
    pool: &SqlitePool,
    actor_id: i64,
    config: &SourceConfig<'_>,
    max_per_club: i64,
) -> Result<Option<FeedSource>, sqlx::Error> {
    let mut tx = crate::db::begin_write(pool).await?;
    if count_sources(&mut *tx, actor_id).await? >= max_per_club {
        tx.rollback().await?;
        return Ok(None);
    }
    let source = sqlx::query_as::<_, FeedSource>(
        "INSERT INTO feed_source
            (id, actor_id, url, url_hash, default_kind, publish_policy, mapping_json,
             mapping_version, poll_interval_seconds, ai_assistance, ai_notice_version,
             terms_version)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING *",
    )
    .bind(crate::domain::events::new_uuid())
    .bind(actor_id)
    .bind(config.url)
    .bind(url_hash(config.url))
    .bind(config.default_kind)
    .bind(config.publish_policy)
    .bind(config.mapping_json)
    .bind(config.mapping_version)
    .bind(config.poll_interval_seconds)
    .bind(config.ai_assistance)
    .bind(config.ai_notice_version)
    .bind(config.terms_version)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(source))
}

/// One source of a club; deleted sources are not returned.
///
/// Spec: §5.15.6 (club isolation)
pub async fn get_source(
    executor: impl SqliteExecutor<'_>,
    actor_id: i64,
    id: &str,
) -> Result<Option<FeedSource>, sqlx::Error> {
    sqlx::query_as::<_, FeedSource>(
        "SELECT * FROM feed_source WHERE id = ? AND actor_id = ? AND status != 'deleted'",
    )
    .bind(id)
    .bind(actor_id)
    .fetch_optional(executor)
    .await
}

/// One source by id, regardless of club; deleted sources are not returned.
/// Internal worker use – API handlers must use [`get_source`] with the club
/// scope (§5.10.6: no information leak).
///
/// Spec: §5.15.4 (the worker polls sources, not clubs)
pub async fn get_source_by_id(
    executor: impl SqliteExecutor<'_>,
    id: &str,
) -> Result<Option<FeedSource>, sqlx::Error> {
    sqlx::query_as::<_, FeedSource>(
        "SELECT * FROM feed_source WHERE id = ? AND status != 'deleted'",
    )
    .bind(id)
    .fetch_optional(executor)
    .await
}

/// Active sources without a pending poll job – the crash repair of §5.15.4
/// (a crash between activation and enqueue, or between finish and enqueue,
/// must not stop polling).
///
/// Spec: §5.15.4 (durable poll queue)
pub async fn list_active_sources_without_job(
    pool: &SqlitePool,
) -> Result<Vec<FeedSource>, sqlx::Error> {
    sqlx::query_as::<_, FeedSource>(
        "SELECT s.* FROM feed_source s WHERE s.status = 'active'
         AND NOT EXISTS (SELECT 1 FROM feed_poll_job j
                         WHERE j.source_id = s.id AND j.status = 'pending')",
    )
    .fetch_all(pool)
    .await
}

/// Sources of a club, oldest first, without deleted ones.
///
/// Spec: §5.15.6 `GET /api/v1/me/feed-sources`
pub async fn list_sources(
    pool: &SqlitePool,
    actor_id: i64,
    limit: i64,
    offset: i64,
) -> Result<Vec<FeedSource>, sqlx::Error> {
    sqlx::query_as::<_, FeedSource>(
        "SELECT * FROM feed_source WHERE actor_id = ? AND status != 'deleted'
         ORDER BY created_at, id LIMIT ? OFFSET ?",
    )
    .bind(actor_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

/// Number of sources of a club, without deleted ones.
///
/// Spec: §5.10.1 (paging `total`), §5.15.7
pub async fn count_sources(
    executor: impl SqliteExecutor<'_>,
    actor_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM feed_source WHERE actor_id = ? AND status != 'deleted'",
    )
    .bind(actor_id)
    .fetch_one(executor)
    .await
}

/// Reconfigures a source: it returns to `pending`, its cache validators,
/// failure state and pending poll job are dropped. `false` if the club has no
/// such source.
///
/// Spec: §5.15.6 (configuration changes return the source to `pending`)
pub async fn update_source(
    pool: &SqlitePool,
    actor_id: i64,
    id: &str,
    config: &SourceConfig<'_>,
) -> Result<bool, sqlx::Error> {
    let mut tx = crate::db::begin_write(pool).await?;
    let res = sqlx::query(
        "UPDATE feed_source SET url = ?, url_hash = ?, default_kind = ?, publish_policy = ?,
            mapping_json = ?, mapping_version = ?, poll_interval_seconds = ?,
            ai_assistance = ?, ai_notice_version = ?, terms_version = ?, status = 'pending',
            etag = NULL, last_modified = NULL, next_poll_at = NULL, consecutive_failures = 0,
            last_error_code = NULL, last_error_at = NULL, failure_notified_at = NULL,
            updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE id = ? AND actor_id = ? AND status != 'deleted'",
    )
    .bind(config.url)
    .bind(url_hash(config.url))
    .bind(config.default_kind)
    .bind(config.publish_policy)
    .bind(config.mapping_json)
    .bind(config.mapping_version)
    .bind(config.poll_interval_seconds)
    .bind(config.ai_assistance)
    .bind(config.ai_notice_version)
    .bind(config.terms_version)
    .bind(id)
    .bind(actor_id)
    .execute(&mut *tx)
    .await?;
    if res.rows_affected() == 1 {
        delete_pending_job(&mut tx, id).await?;
    }
    tx.commit().await?;
    Ok(res.rows_affected() == 1)
}

/// Makes a source `active` with its first poll time. `false` if the club has
/// no such source. The caller enqueues the job.
///
/// Spec: §5.15.3 (activation)
pub async fn activate_source(
    conn: &mut SqliteConnection,
    actor_id: i64,
    id: &str,
    next_poll_at: &str,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE feed_source SET status = 'active', next_poll_at = ?, consecutive_failures = 0,
            last_error_code = NULL, last_error_at = NULL, failure_notified_at = NULL,
            updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE id = ? AND actor_id = ? AND status != 'deleted'",
    )
    .bind(next_poll_at)
    .bind(id)
    .bind(actor_id)
    .execute(conn)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Pauses one `active` source of a club in one transaction: no next poll and
/// no pending job, claimed or not, so a poll in flight loses its claim.
/// `false` if the club has no such source or it is not `active`.
///
/// Spec: §5.15.5 (owner pauses a source), §5.15.6
pub async fn pause_source(pool: &SqlitePool, actor_id: i64, id: &str) -> Result<bool, sqlx::Error> {
    let mut tx = crate::db::begin_write(pool).await?;
    let res = sqlx::query(
        "UPDATE feed_source SET status = 'paused', next_poll_at = NULL,
            updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE id = ? AND actor_id = ? AND status = 'active'",
    )
    .bind(id)
    .bind(actor_id)
    .execute(&mut *tx)
    .await?;
    if res.rows_affected() == 1 {
        delete_pending_job(&mut tx, id).await?;
    }
    tx.commit().await?;
    Ok(res.rows_affected() == 1)
}

/// Renders a feed mail (M-13 to M-15) and queues it on the caller's
/// transaction: `mail_job` with SMTP, `pending_mail` without (§5.11.7). The
/// recipient is the club's account address; `{feed_name}` is the host name
/// of the feed URL only, never the full URL (§5.15.7).
///
/// Spec: §5.11.7 (M-13 to M-15), §5.15.7
#[allow(clippy::too_many_arguments)]
async fn queue_feed_mail(
    data: &FedData,
    conn: &mut SqliteConnection,
    actor_id: i64,
    kind: MailId,
    feed_name: &str,
    error_code: &str,
    count: usize,
    source_link: &str,
) -> Result<(), sqlx::Error> {
    let address = sqlx::query_scalar::<_, String>("SELECT email FROM account WHERE actor_id = ?")
        .bind(actor_id)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(address) = address else {
        return Ok(()); // no address, no mail
    };
    let review_link = data.config.web_feed_review_url();
    let p = crate::mail::MailParams {
        feed_name,
        error_code,
        count,
        feed_source_link: source_link,
        feed_review_link: &review_link,
        ..crate::mail::params_of(data, |_| ())
    };
    let mail = crate::mail::render(data.config.locale(), kind, &address, &p);
    if crate::mail::smtp_enabled(data) {
        crate::mail::insert_job(&mut *conn, &mail).await?;
    } else {
        crate::mail::insert_pending(&mut *conn, &mail).await?;
    }
    Ok(())
}

/// The host name of a feed URL (the `{feed_name}` of M-13/M-14; never the
/// full URL, §5.15.7).
fn feed_host(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_owned()))
        .unwrap_or_default()
}

/// Records a successful poll and clears the failure streak. `validators` is
/// `Some((etag, last_modified))` after a `200` and `None` after a `304`; a
/// `304` also moves `last_seen_at` of the items of the last fetched window,
/// so retention never purges items the feed still carries. Pass the same
/// `now` to [`upsert_item`] and to this function. When an M-13 marker was
/// set, the M-14 mail is queued in the same transaction that clears it
/// (§5.11.7).
///
/// Spec: §5.15.4 (conditional GET), §5.15.7 (retention), §5.11.7 (M-14)
pub async fn record_poll_success(
    data: &FedData,
    source_id: &str,
    now: &str,
    next_poll_at: &str,
    validators: Option<(Option<&str>, Option<&str>)>,
) -> Result<(), sqlx::Error> {
    let mut tx = crate::db::begin_write(&data.db).await?;
    // M-14: read the marker before the update below clears it.
    let notified = sqlx::query_scalar::<_, Option<String>>(
        "SELECT failure_notified_at FROM feed_source WHERE id = ? AND status != 'deleted'",
    )
    .bind(source_id)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
    if validators.is_none() {
        sqlx::query(
            "UPDATE feed_item SET last_seen_at = ?1 WHERE source_id = ?2 AND last_seen_at >=
                (SELECT last_success_at FROM feed_source WHERE id = ?2 AND status != 'deleted')",
        )
        .bind(now)
        .bind(source_id)
        .execute(&mut *tx)
        .await?;
    }
    let (etag, last_modified) = validators.unwrap_or_default();
    sqlx::query(
        "UPDATE feed_source SET
            etag = CASE WHEN ?1 THEN ?2 ELSE etag END,
            last_modified = CASE WHEN ?1 THEN ?3 ELSE last_modified END,
            last_polled_at = ?4, last_success_at = ?4,
            next_poll_at = CASE WHEN status = 'active' THEN ?5 END,
            consecutive_failures = 0, last_error_code = NULL, last_error_at = NULL,
            failure_notified_at = NULL
         WHERE id = ?6 AND status != 'deleted'",
    )
    .bind(validators.is_some())
    .bind(etag)
    .bind(last_modified)
    .bind(now)
    .bind(next_poll_at)
    .bind(source_id)
    .execute(&mut *tx)
    .await?;
    if notified.is_some() {
        if let Some(source) = get_source_by_id(&mut *tx, source_id).await? {
            let link = data.config.web_feed_source_url(&source.id);
            queue_feed_mail(
                data,
                &mut tx,
                source.actor_id,
                MailId::M14,
                &feed_host(&source.url),
                "",
                0,
                &link,
            )
            .await?;
        }
    }
    tx.commit().await
}

/// Records a failed poll and returns the length of the failure streak (`None`
/// for a missing or deleted source). With `to_error` an `active` source
/// becomes `error`. M-13 fires when the source enters `error` or on the
/// third consecutive failure, whichever comes first, at most once per
/// incident: the mail and the `failure_notified_at` marker are written in
/// one transaction (§5.11.7).
///
/// Spec: §5.15.4 (retries, source `error`), §5.11.7 (M-13)
pub async fn record_poll_failure(
    data: &FedData,
    source_id: &str,
    now: &str,
    error_code: &str,
    next_poll_at: Option<&str>,
    to_error: bool,
) -> Result<Option<i64>, sqlx::Error> {
    let mut tx = crate::db::begin_write(&data.db).await?;
    let row = sqlx::query_as::<_, (i64, String, Option<String>)>(
        "UPDATE feed_source SET last_polled_at = ?1, last_error_at = ?1, last_error_code = ?2,
            next_poll_at = CASE WHEN status = 'active' THEN ?3 END,
            consecutive_failures = consecutive_failures + 1,
            status = CASE WHEN ?4 AND status = 'active' THEN 'error' ELSE status END
         WHERE id = ?5 AND status != 'deleted'
         RETURNING consecutive_failures, status, failure_notified_at",
    )
    .bind(now)
    .bind(error_code)
    .bind(next_poll_at)
    .bind(to_error)
    .bind(source_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((streak, status, notified)) = row else {
        tx.rollback().await?;
        return Ok(None);
    };
    if notified.is_none() && ((to_error && status == "error") || streak >= 3) {
        if let Some(source) = get_source_by_id(&mut *tx, source_id).await? {
            let link = data.config.web_feed_source_url(&source.id);
            queue_feed_mail(
                data,
                &mut tx,
                source.actor_id,
                MailId::M13,
                &feed_host(&source.url),
                error_code,
                0,
                &link,
            )
            .await?;
            sqlx::query("UPDATE feed_source SET failure_notified_at = ? WHERE id = ?")
                .bind(now)
                .bind(source_id)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(Some(streak))
}

/// M-15: one digest per club per 7 days while pending items exist, also
/// with several sources (§5.11.7). Checked after successful polls; never
/// sent for suspended clubs. The mail and the `review_notified_at` markers
/// (all sources of the club) commit in one transaction. Returns whether a
/// mail was queued.
///
/// Spec: §5.11.7 (M-15), §5.15.7
pub async fn queue_review_digest(
    data: &FedData,
    actor_id: i64,
    now: &str,
) -> Result<bool, sqlx::Error> {
    let mut tx = crate::db::begin_write(&data.db).await?;
    let active = sqlx::query_scalar::<_, String>("SELECT status FROM actor WHERE id = ?")
        .bind(actor_id)
        .fetch_optional(&mut *tx)
        .await?
        .as_deref()
        == Some("active");
    let pending = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM feed_item WHERE actor_id = ? AND status = 'pending'",
    )
    .bind(actor_id)
    .fetch_one(&mut *tx)
    .await?;
    let recent = sqlx::query_scalar::<_, Option<String>>(
        "SELECT MAX(review_notified_at) FROM feed_source WHERE actor_id = ?1
         AND review_notified_at > strftime('%Y-%m-%dT%H:%M:%SZ', ?2, '-7 days')",
    )
    .bind(actor_id)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    if !active || pending == 0 || recent.is_some() {
        tx.rollback().await?;
        return Ok(false);
    }
    queue_feed_mail(
        data,
        &mut tx,
        actor_id,
        MailId::M15,
        "",
        "",
        pending as usize,
        "",
    )
    .await?;
    sqlx::query("UPDATE feed_source SET review_notified_at = ? WHERE actor_id = ?")
        .bind(now)
        .bind(actor_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

/// Records an error code on the source without changing its status or
/// failure streak (a failed preview, §5.15.6: the UI renders the code, the
/// review queue is kept).
///
/// Spec: §5.15.6 (preview failures)
pub async fn record_source_error(
    pool: &SqlitePool,
    source_id: &str,
    now: &str,
    code: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE feed_source SET last_error_code = ?, last_error_at = ?, updated_at = ?
         WHERE id = ? AND status != 'deleted'",
    )
    .bind(code)
    .bind(now)
    .bind(now)
    .bind(source_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Pauses every source of a club and drops their pending poll jobs; returns
/// the number of sources paused. Nothing resumes them automatically.
///
/// Spec: §5.15.5 (suspending a club pauses its sources)
pub async fn pause_club_sources(
    conn: &mut SqliteConnection,
    actor_id: i64,
) -> Result<u64, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE feed_source SET status = 'paused', next_poll_at = NULL,
            updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE actor_id = ? AND status IN ('pending', 'active', 'error')",
    )
    .bind(actor_id)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "DELETE FROM feed_poll_job WHERE status = 'pending'
            AND source_id IN (SELECT id FROM feed_source WHERE actor_id = ?)",
    )
    .bind(actor_id)
    .execute(conn)
    .await?;
    Ok(res.rows_affected())
}

/// Deletes a source. Items without a published object and all poll jobs are
/// removed; published items are reduced to origin tombstones, and then the
/// source row stays as `deleted` with its payload cleared. Published events
/// and notes are not touched. `false` if the club has no such source.
///
/// Spec: §5.15.5 (source deletion keeps minimal origin tombstones)
pub async fn delete_source(
    pool: &SqlitePool,
    actor_id: i64,
    id: &str,
) -> Result<bool, sqlx::Error> {
    let mut tx = crate::db::begin_write(pool).await?;
    if get_source(&mut *tx, actor_id, id).await?.is_none() {
        tx.rollback().await?;
        return Ok(false);
    }
    sqlx::query("DELETE FROM feed_poll_job WHERE source_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM feed_item WHERE source_id = ? AND object_uuid IS NULL")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let tombstones = sqlx::query(
        "UPDATE feed_item SET source_url = NULL, title = '', content_text = '',
            content_hash = '', source_published_at = NULL, source_updated_at = NULL,
            categories_json = '[]', payload_json = '{}', suggested_kind = 'unknown',
            classification_source = 'default', ai_metadata_json = NULL, reviewed_kind = NULL,
            status = 'ignored', validation_json = '[]', ignore_reason = 'source_deleted',
            updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE source_id = ?",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if tombstones == 0 {
        sqlx::query("DELETE FROM feed_source WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query(
            "UPDATE feed_source SET status = 'deleted', url = '', url_hash = '',
                mapping_json = '{}', ai_assistance = 0, ai_notice_version = NULL,
                terms_version = '', etag = NULL, last_modified = NULL, last_polled_at = NULL,
                last_success_at = NULL, next_poll_at = NULL, consecutive_failures = 0,
                last_error_code = NULL, last_error_at = NULL, failure_notified_at = NULL,
                review_notified_at = NULL,
                updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
             WHERE id = ?",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// Removes every source, item, origin tombstone and poll job of a club.
///
/// Spec: §5.15.5 (club deletion purges)
pub async fn purge_club(conn: &mut SqliteConnection, actor_id: i64) -> Result<(), sqlx::Error> {
    // Items and jobs cascade from their source.
    sqlx::query("DELETE FROM feed_source WHERE actor_id = ?")
        .bind(actor_id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Inserts or updates one draft by identity. `conn` must be a write
/// transaction ([`crate::db::begin_write`]).
///
/// An unchanged content hash keeps the draft, but a `pending` one the owner
/// has not decided on takes the new classification, so a reconfigured source
/// applies to items already seen. A changed content hash replaces the draft: `approved`, `published` and
/// `failed` return to `pending`, `ignored` stays. `reviewed_kind`, a `manual`
/// classification and the published object are kept. Tombstoned identities
/// are never written again.
///
/// Spec: §5.15.4 (identity and changes), §5.15.3
pub async fn upsert_item(
    conn: &mut SqliteConnection,
    actor_id: i64,
    source_id: &str,
    draft: &ItemDraft<'_>,
    now: &str,
) -> Result<Upsert, sqlx::Error> {
    if get_source(&mut *conn, actor_id, source_id).await?.is_none() {
        return Ok(Upsert::SourceGone);
    }
    // Weak keys include the source URL, so they also stop a re-added feed.
    let tombstone = sqlx::query_scalar::<_, String>(
        "SELECT i.id FROM feed_item i JOIN feed_source s ON s.id = i.source_id
         WHERE i.actor_id = ? AND i.identity_key = ? AND s.status = 'deleted' LIMIT 1",
    )
    .bind(actor_id)
    .bind(draft.identity_key)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = tombstone {
        return Ok(Upsert::Tombstoned(id));
    }
    let existing = sqlx::query_as::<_, FeedItem>(
        "SELECT * FROM feed_item WHERE source_id = ?1 AND (identity_key = ?2 OR external_id = ?3)
         ORDER BY identity_key = ?2 DESC LIMIT 1",
    )
    .bind(source_id)
    .bind(draft.identity_key)
    .bind(draft.external_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(item) = existing else {
        if draft.identity_strong {
            if let Some(other) =
                find_by_strong_identity(&mut *conn, actor_id, draft.identity_key).await?
            {
                // Still seen: it must not expire and come back as a new draft.
                sqlx::query("UPDATE feed_item SET last_seen_at = ? WHERE id = ?")
                    .bind(now)
                    .bind(&other.id)
                    .execute(conn)
                    .await?;
                return Ok(Upsert::Duplicate(other.id));
            }
        }
        let id = crate::domain::events::new_uuid();
        sqlx::query(
            "INSERT INTO feed_item
                (id, source_id, actor_id, external_id, identity_key, identity_strong,
                 source_url, title, content_text, content_hash, source_published_at,
                 source_updated_at, categories_json, payload_json, suggested_kind,
                 classification_source, ai_metadata_json, validation_json,
                 first_seen_at, last_seen_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                 ?16, ?17, ?18, ?19, ?19)",
        )
        .bind(&id)
        .bind(source_id)
        .bind(actor_id)
        .bind(draft.external_id)
        .bind(draft.identity_key)
        .bind(draft.identity_strong)
        .bind(draft.source_url)
        .bind(draft.title)
        .bind(draft.content_text)
        .bind(draft.content_hash)
        .bind(draft.source_published_at)
        .bind(draft.source_updated_at)
        .bind(draft.categories_json)
        .bind(draft.payload_json)
        .bind(draft.suggested_kind)
        .bind(draft.classification_source)
        .bind(draft.ai_metadata_json)
        .bind(draft.validation_json)
        .bind(now)
        .execute(conn)
        .await?;
        return Ok(Upsert::Created(id));
    };
    if item.content_hash == draft.content_hash {
        sqlx::query("UPDATE feed_item SET last_seen_at = ? WHERE id = ?")
            .bind(now)
            .bind(&item.id)
            .execute(&mut *conn)
            .await?;
        // The source's kind or rules may have changed since: refresh the
        // draft unless the owner has already decided on it.
        sqlx::query(
            "UPDATE feed_item SET payload_json = ?, suggested_kind = ?,
                classification_source = ?, ai_metadata_json = ?, validation_json = ?
             WHERE id = ? AND status = 'pending' AND reviewed_kind IS NULL
               AND classification_source != 'manual'",
        )
        .bind(draft.payload_json)
        .bind(draft.suggested_kind)
        .bind(draft.classification_source)
        .bind(draft.ai_metadata_json)
        .bind(draft.validation_json)
        .bind(&item.id)
        .execute(conn)
        .await?;
        return Ok(Upsert::Unchanged(item.id));
    }
    sqlx::query(
        "UPDATE feed_item SET source_url = ?, title = ?, content_text = ?, content_hash = ?,
            source_published_at = ?, source_updated_at = ?, categories_json = ?,
            payload_json = ?, suggested_kind = ?,
            classification_source = CASE classification_source
                WHEN 'manual' THEN 'manual' ELSE ? END,
            ai_metadata_json = ?, validation_json = ?,
            status = CASE status WHEN 'ignored' THEN 'ignored' ELSE 'pending' END,
            last_seen_at = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(draft.source_url)
    .bind(draft.title)
    .bind(draft.content_text)
    .bind(draft.content_hash)
    .bind(draft.source_published_at)
    .bind(draft.source_updated_at)
    .bind(draft.categories_json)
    .bind(draft.payload_json)
    .bind(draft.suggested_kind)
    .bind(draft.classification_source)
    .bind(draft.ai_metadata_json)
    .bind(draft.validation_json)
    .bind(now)
    .bind(now)
    .bind(&item.id)
    .execute(conn)
    .await?;
    Ok(Upsert::Updated {
        id: item.id,
        published: item.object_uuid.is_some(),
        previous_status: item.status,
    })
}

/// One item of a club; items of deleted sources are not returned.
///
/// Spec: §5.15.6 `GET /api/v1/me/feed-items/{id}`
pub async fn get_item(
    executor: impl SqliteExecutor<'_>,
    actor_id: i64,
    id: &str,
) -> Result<Option<FeedItem>, sqlx::Error> {
    sqlx::query_as::<_, FeedItem>(
        "SELECT i.* FROM feed_item i JOIN feed_source s ON s.id = i.source_id
         WHERE i.id = ? AND i.actor_id = ? AND s.status != 'deleted'",
    )
    .bind(id)
    .bind(actor_id)
    .fetch_optional(executor)
    .await
}

/// Items of a club, newest source update first, optionally filtered by source
/// and status.
///
/// Spec: §5.15.6 `GET /api/v1/me/feed-items`
pub async fn list_items(
    pool: &SqlitePool,
    actor_id: i64,
    source_id: Option<&str>,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<FeedItem>, sqlx::Error> {
    sqlx::query_as::<_, FeedItem>(
        "SELECT i.* FROM feed_item i JOIN feed_source s ON s.id = i.source_id
         WHERE i.actor_id = ?1 AND s.status != 'deleted'
           AND (?2 IS NULL OR i.source_id = ?2) AND (?3 IS NULL OR i.status = ?3)
         ORDER BY COALESCE(i.source_updated_at, i.source_published_at, i.first_seen_at) DESC,
            i.id DESC
         LIMIT ?4 OFFSET ?5",
    )
    .bind(actor_id)
    .bind(source_id)
    .bind(status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

/// Number of items matching the filters of [`list_items`].
///
/// Spec: §5.10.1 (paging `total`), §5.15.6 (pending/approved counts)
pub async fn count_items(
    pool: &SqlitePool,
    actor_id: i64,
    source_id: Option<&str>,
    status: Option<&str>,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM feed_item i JOIN feed_source s ON s.id = i.source_id
         WHERE i.actor_id = ?1 AND s.status != 'deleted'
           AND (?2 IS NULL OR i.source_id = ?2) AND (?3 IS NULL OR i.status = ?3)",
    )
    .bind(actor_id)
    .bind(source_id)
    .bind(status)
    .fetch_one(pool)
    .await
}

/// The item holding a strong identity in any source of the club, including
/// origin tombstones.
///
/// Spec: §5.15.4 (strong identity is unique per club)
pub async fn find_by_strong_identity(
    executor: impl SqliteExecutor<'_>,
    actor_id: i64,
    identity_key: &str,
) -> Result<Option<FeedItem>, sqlx::Error> {
    sqlx::query_as::<_, FeedItem>(
        "SELECT * FROM feed_item
         WHERE actor_id = ? AND identity_key = ? AND identity_strong = 1",
    )
    .bind(actor_id)
    .bind(identity_key)
    .fetch_optional(executor)
    .await
}

/// The existing item of one source with the given identity – the same lookup
/// [`upsert_item`] uses, so the import can pass its `reviewed_kind` to the
/// classification before upserting.
///
/// Spec: §5.15.3 (the owner's current manual decision), §5.15.4
pub async fn find_item_by_identity(
    executor: impl SqliteExecutor<'_>,
    source_id: &str,
    identity_key: &str,
    external_id: &str,
) -> Result<Option<FeedItem>, sqlx::Error> {
    sqlx::query_as::<_, FeedItem>(
        "SELECT * FROM feed_item WHERE source_id = ?1 AND (identity_key = ?2 OR external_id = ?3)
         ORDER BY identity_key = ?2 DESC LIMIT 1",
    )
    .bind(source_id)
    .bind(identity_key)
    .bind(external_id)
    .fetch_optional(executor)
    .await
}

/// Applies a review decision. `false` if the club has no such item, its
/// source is deleted or the content hash is stale.
///
/// Spec: §5.15.3, §5.15.6 (`stale_draft`)
pub async fn update_item(
    conn: &mut SqliteConnection,
    actor_id: i64,
    id: &str,
    review: &ItemReview<'_>,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE feed_item SET reviewed_kind = ?, classification_source = ?, payload_json = ?,
            validation_json = ?, status = ?, ignore_reason = ?,
            updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE id = ? AND actor_id = ? AND content_hash = ?
           AND source_id IN (SELECT id FROM feed_source WHERE status != 'deleted')",
    )
    .bind(review.reviewed_kind)
    .bind(review.classification_source)
    .bind(review.payload_json)
    .bind(review.validation_json)
    .bind(review.status)
    .bind(review.ignore_reason)
    .bind(id)
    .bind(actor_id)
    .bind(review.content_hash)
    .execute(conn)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Marks an item `published` with its object, inside the publication
/// transaction. `false` if the draft is stale, ignored, deleted, or already
/// bound to a different object (an item never gets a second one).
///
/// Spec: §5.15.5 (transactional publication)
pub async fn mark_item_published(
    conn: &mut SqliteConnection,
    actor_id: i64,
    id: &str,
    content_hash: &str,
    object_type: &str,
    object_uuid: &str,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE feed_item SET status = 'published', object_type = ?1, object_uuid = ?2,
            updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE id = ?3 AND actor_id = ?4 AND content_hash = ?5 AND status != 'ignored'
           AND (object_uuid IS NULL OR (object_uuid = ?2 AND object_type = ?1))
           AND source_id IN (SELECT id FROM feed_source WHERE status != 'deleted')",
    )
    .bind(object_type)
    .bind(object_uuid)
    .bind(id)
    .bind(actor_id)
    .bind(content_hash)
    .execute(conn)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Marks a not yet ignored item `failed` with its validation errors.
///
/// Spec: §5.3 `feed_item.status`, §5.15.5
pub async fn mark_item_failed(
    conn: &mut SqliteConnection,
    actor_id: i64,
    id: &str,
    validation_json: &str,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE feed_item SET status = 'failed', validation_json = ?,
            updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE id = ? AND actor_id = ? AND status != 'ignored'",
    )
    .bind(validation_json)
    .bind(id)
    .bind(actor_id)
    .execute(conn)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Marks an item `ignored` with a reason (e.g. `object_deleted`,
/// §5.15.5). `false` if the club has no such item.
///
/// Spec: §5.3 `feed_item.status`, §5.15.5
pub async fn mark_item_ignored(
    conn: &mut SqliteConnection,
    actor_id: i64,
    id: &str,
    reason: &str,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE feed_item SET status = 'ignored', ignore_reason = ?,
            updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE id = ? AND actor_id = ?",
    )
    .bind(reason)
    .bind(id)
    .bind(actor_id)
    .execute(conn)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Activation with `skip`: ignores every never published item of the source
/// (approved and failed ones too) with reason `baseline`.
///
/// Spec: §5.15.3 (activation `skip`)
pub async fn ignore_baseline(
    conn: &mut SqliteConnection,
    actor_id: i64,
    source_id: &str,
) -> Result<u64, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE feed_item SET status = 'ignored', ignore_reason = 'baseline',
            updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE source_id = ? AND actor_id = ? AND object_uuid IS NULL AND status != 'ignored'",
    )
    .bind(source_id)
    .bind(actor_id)
    .execute(conn)
    .await?;
    Ok(res.rows_affected())
}

/// Creates the pending poll job of a source unless one exists (then `false`,
/// leaving its schedule and backoff alone) or the source is gone.
///
/// Spec: §5.15.4 (durable poll queue)
pub async fn enqueue_poll_job(
    executor: impl SqliteExecutor<'_>,
    source_id: &str,
    due_at: &str,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "INSERT INTO feed_poll_job (source_id, next_attempt_at)
         SELECT id, ?1 FROM feed_source WHERE id = ?2 AND status != 'deleted'
         ON CONFLICT DO NOTHING",
    )
    .bind(due_at)
    .bind(source_id)
    .execute(executor)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Pulls the pending job of a source forward to `now`, or creates one when
/// none exists. A claimed job is not disturbed (§5.15.6 manual poll): the
/// update only touches unclaimed (or expired) jobs, and the insert conflicts
/// with any existing pending job. `false` when the source does not exist.
///
/// Spec: §5.15.6 (manual poll)
pub async fn pull_poll_job_forward(
    pool: &SqlitePool,
    source_id: &str,
    now: &str,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE feed_poll_job SET next_attempt_at = ?1
         WHERE source_id = ?2 AND status = 'pending'
           AND (claimed_until IS NULL OR claimed_until <= ?1)",
    )
    .bind(now)
    .bind(source_id)
    .execute(pool)
    .await?;
    if res.rows_affected() == 0 {
        enqueue_poll_job(pool, source_id, now).await?;
    }
    Ok(get_source_by_id(pool, source_id).await?.is_some())
}

/// Due, unclaimed jobs of `active` sources of `active` clubs, oldest first.
/// A claim that has expired (crash) counts as unclaimed.
///
/// Spec: §5.15.4 (no fetch while the club is suspended)
pub async fn list_due_poll_jobs(
    pool: &SqlitePool,
    now: &str,
    limit: i64,
) -> Result<Vec<FeedPollJob>, sqlx::Error> {
    sqlx::query_as::<_, FeedPollJob>(
        "SELECT j.* FROM feed_poll_job j
         JOIN feed_source s ON s.id = j.source_id JOIN actor a ON a.id = s.actor_id
         WHERE j.status = 'pending' AND j.next_attempt_at <= ?1
           AND (j.claimed_until IS NULL OR j.claimed_until <= ?1)
           AND s.status = 'active' AND a.status = 'active'
         ORDER BY j.next_attempt_at, j.id LIMIT ?2",
    )
    .bind(now)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Atomically claims a due job until `claimed_until` and counts the attempt.
/// `None` if it is no longer claimable. The claim time identifies the claim
/// in the `mark_poll_*` functions.
///
/// Spec: §5.15.4 (claiming, crash recovery)
pub async fn claim_poll_job(
    pool: &SqlitePool,
    id: i64,
    now: &str,
    claimed_until: &str,
) -> Result<Option<FeedPollJob>, sqlx::Error> {
    sqlx::query_as::<_, FeedPollJob>(
        "UPDATE feed_poll_job SET claimed_until = ?1, attempts = attempts + 1
         WHERE id = ?2 AND status = 'pending' AND next_attempt_at <= ?3
           AND (claimed_until IS NULL OR claimed_until <= ?3)
           AND source_id IN (SELECT s.id FROM feed_source s JOIN actor a ON a.id = s.actor_id
                             WHERE s.status = 'active' AND a.status = 'active')
         RETURNING *",
    )
    .bind(claimed_until)
    .bind(id)
    .bind(now)
    .fetch_optional(pool)
    .await
}

/// Finishes a claimed job. `false` if the claim was lost.
///
/// Spec: §5.15.4
pub async fn mark_poll_done(
    executor: impl SqliteExecutor<'_>,
    id: i64,
    claim: &str,
    now: &str,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE feed_poll_job SET status = 'done', next_attempt_at = ?, claimed_until = NULL,
            last_error = NULL
         WHERE id = ? AND status = 'pending' AND claimed_until = ?",
    )
    .bind(now)
    .bind(id)
    .bind(claim)
    .execute(executor)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Releases a claimed job for another attempt at `retry_at`. `false` if the
/// claim was lost. `error` must not contain URLs or response bodies.
///
/// Spec: §5.15.4 (backoff)
pub async fn mark_poll_retry(
    pool: &SqlitePool,
    id: i64,
    claim: &str,
    retry_at: &str,
    error: &str,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE feed_poll_job SET next_attempt_at = ?, claimed_until = NULL, last_error = ?
         WHERE id = ? AND status = 'pending' AND claimed_until = ?",
    )
    .bind(retry_at)
    .bind(error)
    .bind(id)
    .bind(claim)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Gives up a claimed job. `false` if the claim was lost. `error` must not
/// contain URLs or response bodies.
///
/// Spec: §5.15.4
pub async fn mark_poll_failed(
    pool: &SqlitePool,
    id: i64,
    claim: &str,
    now: &str,
    error: &str,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE feed_poll_job SET status = 'failed', next_attempt_at = ?, claimed_until = NULL,
            last_error = ?
         WHERE id = ? AND status = 'pending' AND claimed_until = ?",
    )
    .bind(now)
    .bind(error)
    .bind(id)
    .bind(claim)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Retention: items without a published object 90 days after `last_seen_at`,
/// done jobs after 24 h, failed jobs after 7 days. Origin mappings are
/// removed only when their object tombstone was purged (90 days, §5.13.2)
/// **and** the item was last seen more than 90 days ago – while the feed
/// still lists the item the mapping is kept, so the feed cannot bring back
/// an object that was deleted in ClubPub. A `deleted` source without items
/// is removed.
///
/// Spec: §5.15.7 (retention), §5.13.2
pub async fn purge_expired(pool: &SqlitePool, now: &str) -> Result<Purged, sqlx::Error> {
    let mut tx = crate::db::begin_write(pool).await?;
    let items = sqlx::query(
        "DELETE FROM feed_item WHERE object_uuid IS NULL
            AND last_seen_at < strftime('%Y-%m-%dT%H:%M:%SZ', ?, '-90 days')",
    )
    .bind(now)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let mappings = sqlx::query(
        "DELETE FROM feed_item WHERE object_uuid IS NOT NULL
            AND last_seen_at < strftime('%Y-%m-%dT%H:%M:%SZ', ?1, '-90 days')
            AND NOT EXISTS (SELECT 1 FROM event e WHERE e.uuid = feed_item.object_uuid)
            AND NOT EXISTS (SELECT 1 FROM note n WHERE n.uuid = feed_item.object_uuid)",
    )
    .bind(now)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let jobs = sqlx::query(
        "DELETE FROM feed_poll_job WHERE
            (status = 'done' AND next_attempt_at < strftime('%Y-%m-%dT%H:%M:%SZ', ?1, '-1 day'))
            OR (status = 'failed'
                AND next_attempt_at < strftime('%Y-%m-%dT%H:%M:%SZ', ?1, '-7 days'))",
    )
    .bind(now)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let sources = sqlx::query(
        "DELETE FROM feed_source WHERE status = 'deleted'
            AND NOT EXISTS (SELECT 1 FROM feed_item i WHERE i.source_id = feed_source.id)",
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(Purged {
        items,
        jobs,
        mappings,
        sources,
    })
}

async fn delete_pending_job(
    conn: &mut SqliteConnection,
    source_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM feed_poll_job WHERE source_id = ? AND status = 'pending'")
        .bind(source_id)
        .execute(conn)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: &str = "2026-01-01T00:00:00Z";
    const T1: &str = "2026-01-02T00:00:00Z";
    const T2: &str = "2026-01-03T00:00:00Z";

    async fn setup() -> (tempfile::TempDir, SqlitePool, i64, i64) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("test.sqlite"))
            .await
            .unwrap();
        crate::db::migrate(&pool).await.unwrap();
        let a = club(&pool, "a").await;
        let b = club(&pool, "b").await;
        (dir, pool, a, b)
    }

    async fn club(pool: &SqlitePool, slug: &str) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO actor (kind, slug, ap_id, name, status, private_key_pem, public_key_pem)
             VALUES ('group', ?1, 'https://vereine.example/v/' || ?1, 'x', 'active', 'k', 'K')
             RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    fn config(url: &str) -> SourceConfig<'_> {
        SourceConfig {
            url,
            default_kind: "note",
            publish_policy: "review",
            mapping_json: r#"{"version":1}"#,
            mapping_version: 1,
            poll_interval_seconds: 900,
            ai_assistance: false,
            ai_notice_version: None,
            terms_version: "t1",
        }
    }

    async fn source(pool: &SqlitePool, actor: i64) -> String {
        insert_source(pool, actor, &config("https://example.org/feed"), 10)
            .await
            .unwrap()
            .unwrap()
            .id
    }

    fn draft<'a>(key: &'a str, hash: &'a str) -> ItemDraft<'a> {
        ItemDraft {
            external_id: key,
            identity_key: key,
            identity_strong: !key.starts_with("weak:"),
            source_url: Some("https://example.org/1"),
            title: "Title",
            content_text: "Text",
            content_hash: hash,
            source_published_at: Some(T0),
            source_updated_at: None,
            categories_json: "[]",
            payload_json: "{}",
            suggested_kind: "note",
            classification_source: "default",
            ai_metadata_json: None,
            validation_json: "[]",
        }
    }

    async fn put(pool: &SqlitePool, actor: i64, src: &str, d: ItemDraft<'_>, now: &str) -> Upsert {
        let mut tx = crate::db::begin_write(pool).await.unwrap();
        let res = upsert_item(&mut tx, actor, src, &d, now).await.unwrap();
        tx.commit().await.unwrap();
        res
    }

    fn created(u: Upsert) -> String {
        match u {
            Upsert::Created(id) => id,
            other => panic!("expected Created, got {other:?}"),
        }
    }

    async fn publish(pool: &SqlitePool, actor: i64, id: &str, hash: &str, uuid: &str) -> bool {
        let mut conn = pool.acquire().await.unwrap();
        mark_item_published(&mut conn, actor, id, hash, "note", uuid)
            .await
            .unwrap()
    }

    async fn item(pool: &SqlitePool, actor: i64, id: &str) -> FeedItem {
        get_item(pool, actor, id).await.unwrap().unwrap()
    }

    /// A FedData for the poll functions that queue mails (M-13 to M-15 need
    /// the instance config and the mail transport flag, §5.11.7).
    async fn data(pool: &SqlitePool) -> FedData {
        let config = crate::config::Config {
            domain: "vereine.example".to_owned(),
            listen: "127.0.0.1:0".parse().unwrap(),
            data_dir: std::path::PathBuf::from("test"),
            admin_email: "admin@vereine.example".to_owned(),
            debug: true,
            instance: crate::config::InstanceConfig::default(),
            web: crate::config::WebConfig::default(),
            smtp: None,
            limits: Default::default(),
            backup: Default::default(),
            legal: None,
            feeds: Default::default(),
        };
        crate::db::actors::ensure_relay(pool, &config)
            .await
            .unwrap();
        let state = crate::state::AppState::new(config, pool.clone());
        crate::federation::config(state)
            .await
            .unwrap()
            .to_request_data()
    }

    #[tokio::test]
    async fn constraints_reject_bad_enums_and_foreign_club() {
        let (_d, pool, a, b) = setup().await;
        let src = source(&pool, a).await;
        let id = created(put(&pool, a, &src, draft("id:1", "h"), T0).await);
        for sql in [
            "UPDATE feed_source SET status = 'x'",
            "UPDATE feed_source SET default_kind = 'x'",
            "UPDATE feed_source SET publish_policy = 'x'",
            "UPDATE feed_source SET poll_interval_seconds = 299",
            "UPDATE feed_item SET suggested_kind = 'x'",
            "UPDATE feed_item SET classification_source = 'x'",
            "UPDATE feed_item SET reviewed_kind = 'x'",
            "UPDATE feed_item SET status = 'x'",
            "UPDATE feed_item SET status = 'published'",
            "UPDATE feed_item SET object_type = 'note'",
        ] {
            assert!(sqlx::query(sql).execute(&pool).await.is_err(), "{sql}");
        }
        let moved = sqlx::query("UPDATE feed_item SET actor_id = ? WHERE id = ?")
            .bind(b)
            .bind(&id)
            .execute(&pool)
            .await;
        assert!(moved.is_err());
    }

    /// Spec: §5.15.3 – a reconfigured source reclassifies undecided drafts.
    #[tokio::test]
    async fn unchanged_item_is_reclassified_until_the_owner_decides() {
        let (_d, pool, a, _) = setup().await;
        let src = source(&pool, a).await;
        let id = created(put(&pool, a, &src, draft("id:1", "h"), T0).await);
        let as_event = || ItemDraft {
            suggested_kind: "event",
            classification_source: "rule",
            payload_json: r#"{"event":{}}"#,
            ..draft("id:1", "h")
        };
        let res = put(&pool, a, &src, as_event(), T1).await;
        assert_eq!(res, Upsert::Unchanged(id.clone()));
        let row = item(&pool, a, &id).await;
        assert_eq!(row.suggested_kind, "event");
        assert_eq!(row.classification_source, "rule");
        assert_eq!(row.payload_json, r#"{"event":{}}"#);

        sqlx::query("UPDATE feed_item SET status = 'approved' WHERE id = ?")
            .bind(&id)
            .execute(&pool)
            .await
            .unwrap();
        put(&pool, a, &src, draft("id:1", "h"), T2).await;
        let row = item(&pool, a, &id).await;
        assert_eq!(row.suggested_kind, "event");
        assert_eq!(row.status, "approved");
    }

    #[tokio::test]
    async fn source_limit_update_and_isolation() {
        let (_d, pool, a, b) = setup().await;
        let first = insert_source(&pool, a, &config("https://example.org/a"), 1)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.status, "pending");
        assert_eq!(first.url_hash, url_hash("https://example.org/a"));
        assert!(insert_source(&pool, a, &config("https://example.org/b"), 1)
            .await
            .unwrap()
            .is_none());
        assert!(get_source(&pool, b, &first.id).await.unwrap().is_none());
        assert!(list_sources(&pool, b, 10, 0).await.unwrap().is_empty());
        assert!(!delete_source(&pool, b, &first.id).await.unwrap());
        let other = config("https://example.org/c");
        assert!(!update_source(&pool, b, &first.id, &other).await.unwrap());

        let mut conn = pool.acquire().await.unwrap();
        assert!(!activate_source(&mut conn, b, &first.id, T0).await.unwrap());
        assert!(activate_source(&mut conn, a, &first.id, T0).await.unwrap());
        drop(conn);
        assert!(enqueue_poll_job(&pool, &first.id, T0).await.unwrap());
        assert!(update_source(&pool, a, &first.id, &other).await.unwrap());
        let updated = get_source(&pool, a, &first.id).await.unwrap().unwrap();
        assert_eq!(updated.status, "pending");
        assert_eq!(updated.url, "https://example.org/c");
        // The pending job was dropped with the old configuration.
        assert!(enqueue_poll_job(&pool, &first.id, T0).await.unwrap());

        let id = created(put(&pool, a, &first.id, draft("id:1", "h"), T0).await);
        assert_eq!(
            put(&pool, b, &first.id, draft("id:2", "h"), T0).await,
            Upsert::SourceGone
        );
        assert!(get_item(&pool, b, &id).await.unwrap().is_none());
        assert_eq!(count_items(&pool, b, None, None).await.unwrap(), 0);
        assert!(!publish(&pool, b, &id, "h", "u1").await);
    }

    #[tokio::test]
    async fn strong_identity_is_per_club_weak_per_source() {
        let (_d, pool, a, b) = setup().await;
        let (one, two, foreign) = (
            source(&pool, a).await,
            source(&pool, a).await,
            source(&pool, b).await,
        );
        let id = created(put(&pool, a, &one, draft("id:1", "h"), T0).await);
        assert_eq!(
            put(&pool, a, &two, draft("id:1", "h2"), T1).await,
            Upsert::Duplicate(id.clone())
        );
        let original = item(&pool, a, &id).await;
        assert_eq!(
            (
                original.content_hash.as_str(),
                original.last_seen_at.as_str()
            ),
            ("h", T1)
        );
        created(put(&pool, b, &foreign, draft("id:1", "h"), T0).await);
        created(put(&pool, a, &one, draft("weak:x", "h"), T0).await);
        created(put(&pool, a, &two, draft("weak:x", "h"), T0).await);
        assert!(matches!(
            put(&pool, a, &one, draft("weak:x", "h"), T0).await,
            Upsert::Unchanged(_)
        ));
        let found = find_by_strong_identity(&pool, a, "id:1").await.unwrap();
        assert_eq!(found.unwrap().id, id);
        assert!(find_by_strong_identity(&pool, a, "weak:x")
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn upsert_resets_approval_and_keeps_published_object() {
        let (_d, pool, a, _) = setup().await;
        let src = source(&pool, a).await;
        let id = created(put(&pool, a, &src, draft("id:1", "h1"), T0).await);
        let review = ItemReview {
            content_hash: "h1",
            reviewed_kind: Some("event"),
            classification_source: "manual",
            payload_json: r#"{"a":1}"#,
            validation_json: "[]",
            status: "approved",
            ignore_reason: None,
        };
        let mut conn = pool.acquire().await.unwrap();
        assert!(update_item(&mut conn, a, &id, &review).await.unwrap());
        drop(conn);

        assert_eq!(
            put(&pool, a, &src, draft("id:1", "h1"), T1).await,
            Upsert::Unchanged(id.clone())
        );
        let same = item(&pool, a, &id).await;
        assert_eq!(
            (same.status.as_str(), same.last_seen_at.as_str()),
            ("approved", T1)
        );
        assert_eq!(same.payload_json, r#"{"a":1}"#);

        assert!(matches!(
            put(&pool, a, &src, draft("id:1", "h2"), T1).await,
            Upsert::Updated {
                published: false,
                ..
            }
        ));
        let changed = item(&pool, a, &id).await;
        assert_eq!(changed.status, "pending");
        assert_eq!(changed.reviewed_kind.as_deref(), Some("event"));
        assert_eq!(changed.classification_source, "manual");
        // The decision on the old content is stale.
        let mut conn = pool.acquire().await.unwrap();
        assert!(!update_item(&mut conn, a, &id, &review).await.unwrap());
        drop(conn);
        assert!(!publish(&pool, a, &id, "h1", "u1").await);
        assert!(publish(&pool, a, &id, "h2", "u1").await);
        assert!(!publish(&pool, a, &id, "h2", "u2").await);

        assert!(matches!(
            put(&pool, a, &src, draft("id:1", "h3"), T2).await,
            Upsert::Updated {
                published: true,
                ..
            }
        ));
        let update = item(&pool, a, &id).await;
        assert_eq!(update.status, "pending");
        assert_eq!(update.object_uuid.as_deref(), Some("u1"));
    }

    #[tokio::test]
    async fn baseline_and_list_order() {
        let (_d, pool, a, _) = setup().await;
        let src = source(&pool, a).await;
        let old = created(put(&pool, a, &src, draft("id:old", "h"), T0).await);
        let mut newer = draft("id:new", "h");
        newer.source_updated_at = Some(T2);
        let newer = created(put(&pool, a, &src, newer, T0).await);
        let ids: Vec<_> = list_items(&pool, a, Some(&src), None, 10, 0)
            .await
            .unwrap()
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(ids, [newer.clone(), old.clone()]);

        assert!(publish(&pool, a, &newer, "h", "u1").await);
        let mut conn = pool.acquire().await.unwrap();
        assert_eq!(ignore_baseline(&mut conn, a, &src).await.unwrap(), 1);
        drop(conn);
        assert_eq!(
            item(&pool, a, &old).await.ignore_reason.as_deref(),
            Some("baseline")
        );
        assert_eq!(
            count_items(&pool, a, None, Some("published"))
                .await
                .unwrap(),
            1
        );
        assert!(matches!(
            put(&pool, a, &src, draft("id:old", "h2"), T1).await,
            Upsert::Updated { .. }
        ));
        assert_eq!(item(&pool, a, &old).await.status, "ignored");
    }

    #[tokio::test]
    async fn deleted_source_tombstones_block_replay() {
        let (_d, pool, a, _) = setup().await;
        let src = source(&pool, a).await;
        let strong = created(put(&pool, a, &src, draft("id:1", "h"), T0).await);
        let weak = created(put(&pool, a, &src, draft("weak:x", "h"), T0).await);
        created(put(&pool, a, &src, draft("id:draft", "h"), T0).await);
        assert!(publish(&pool, a, &strong, "h", "u1").await);
        assert!(publish(&pool, a, &weak, "h", "u2").await);

        assert!(delete_source(&pool, a, &src).await.unwrap());
        assert!(get_source(&pool, a, &src).await.unwrap().is_none());
        assert!(get_item(&pool, a, &strong).await.unwrap().is_none());
        assert_eq!(count_items(&pool, a, None, None).await.unwrap(), 0);
        assert!(!enqueue_poll_job(&pool, &src, T0).await.unwrap());
        let rows: Vec<FeedItem> = sqlx::query_as("SELECT * FROM feed_item")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.title.is_empty()
            && r.content_text.is_empty()
            && r.payload_json == "{}"
            && r.source_url.is_none()
            && r.object_uuid.is_some()));
        let url: String = sqlx::query_scalar("SELECT url FROM feed_source")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(url, "");

        let again = source(&pool, a).await;
        for key in ["id:1", "weak:x"] {
            assert!(matches!(
                put(&pool, a, &again, draft(key, "new"), T1).await,
                Upsert::Tombstoned(_)
            ));
        }
        assert_eq!(count_items(&pool, a, None, None).await.unwrap(), 0);
        assert!(!publish(&pool, a, &strong, "", "u1").await);

        // Without published items nothing remains.
        assert!(delete_source(&pool, a, &again).await.unwrap());
        let sources: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM feed_source")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(sources, 1);
    }

    #[tokio::test]
    async fn claims_are_exclusive_and_recover_after_a_crash() {
        let (_d, pool, a, _) = setup().await;
        let src = source(&pool, a).await;
        assert!(enqueue_poll_job(&pool, &src, T0).await.unwrap());
        assert!(!enqueue_poll_job(&pool, &src, T1).await.unwrap());
        // Pending sources are not polled.
        assert!(list_due_poll_jobs(&pool, T1, 10).await.unwrap().is_empty());
        let mut conn = pool.acquire().await.unwrap();
        activate_source(&mut conn, a, &src, T0).await.unwrap();
        drop(conn);

        let job = list_due_poll_jobs(&pool, T0, 10).await.unwrap().remove(0);
        let first = claim_poll_job(&pool, job.id, T0, T1)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.attempts, 1);
        assert!(claim_poll_job(&pool, job.id, T0, T1)
            .await
            .unwrap()
            .is_none());
        assert!(list_due_poll_jobs(&pool, T0, 10).await.unwrap().is_empty());
        // The claim expired without a result.
        let second = claim_poll_job(&pool, job.id, T1, T2)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second.attempts, 2);
        assert!(!mark_poll_done(&pool, job.id, T1, T1).await.unwrap());
        assert!(mark_poll_retry(&pool, job.id, T2, T2, "timeout")
            .await
            .unwrap());
        assert!(claim_poll_job(&pool, job.id, T1, T2)
            .await
            .unwrap()
            .is_none());
        claim_poll_job(&pool, job.id, T2, "2026-01-04T00:00:00Z")
            .await
            .unwrap()
            .unwrap();
        assert!(mark_poll_done(&pool, job.id, "2026-01-04T00:00:00Z", T2)
            .await
            .unwrap());
        assert!(enqueue_poll_job(&pool, &src, T2).await.unwrap());

        sqlx::query("UPDATE actor SET status = 'suspended' WHERE id = ?")
            .bind(a)
            .execute(&pool)
            .await
            .unwrap();
        assert!(list_due_poll_jobs(&pool, T2, 10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn failed_jobs_and_source_health() {
        let (_d, pool, a, _) = setup().await;
        let src = source(&pool, a).await;
        let mut conn = pool.acquire().await.unwrap();
        activate_source(&mut conn, a, &src, T0).await.unwrap();
        drop(conn);
        enqueue_poll_job(&pool, &src, T0).await.unwrap();
        let job = list_due_poll_jobs(&pool, T0, 10).await.unwrap().remove(0);
        claim_poll_job(&pool, job.id, T0, T1)
            .await
            .unwrap()
            .unwrap();
        assert!(mark_poll_failed(&pool, job.id, T1, T0, "http_404")
            .await
            .unwrap());

        let data = data(&pool).await;
        let failed = record_poll_failure(&data, &src, T0, "http_404", None, false).await;
        assert_eq!(failed.unwrap(), Some(1));
        let failed = record_poll_failure(&data, &src, T0, "http_404", None, true).await;
        assert_eq!(failed.unwrap(), Some(2));
        let s = get_source(&pool, a, &src).await.unwrap().unwrap();
        assert_eq!(s.status, "error");
        record_poll_success(&data, &src, T1, T2, Some((Some("e"), None)))
            .await
            .unwrap();
        record_poll_success(&data, &src, T2, T2, None)
            .await
            .unwrap();
        let s = get_source(&pool, a, &src).await.unwrap().unwrap();
        assert_eq!((s.consecutive_failures, s.last_error_code), (0, None));
        assert_eq!(s.etag.as_deref(), Some("e"));
    }

    #[tokio::test]
    async fn pause_and_purge_club() {
        let (_d, pool, a, b) = setup().await;
        let (src, other) = (source(&pool, a).await, source(&pool, b).await);
        enqueue_poll_job(&pool, &src, T0).await.unwrap();
        let id = created(put(&pool, a, &src, draft("id:1", "h"), T0).await);
        assert!(publish(&pool, a, &id, "h", "u1").await);
        let mut conn = pool.acquire().await.unwrap();
        assert_eq!(pause_club_sources(&mut conn, a).await.unwrap(), 1);
        let status = |actor, id: String| {
            let pool = pool.clone();
            async move { get_source(&pool, actor, &id).await.unwrap().unwrap().status }
        };
        assert_eq!(status(a, src.clone()).await, "paused");
        assert_eq!(status(b, other.clone()).await, "pending");

        purge_club(&mut conn, a).await.unwrap();
        for table in ["feed_item", "feed_poll_job"] {
            let sql = format!("SELECT COUNT(*) FROM {table}");
            let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
                .fetch_one(&mut *conn)
                .await
                .unwrap();
            assert_eq!(n, 0, "{table}");
        }
        assert_eq!(count_sources(&mut *conn, b).await.unwrap(), 1);
    }

    #[tokio::test]
    async fn retention_keeps_origins_and_items_still_in_the_feed() {
        let (_d, pool, a, _) = setup().await;
        let src = source(&pool, a).await;
        let gone = created(put(&pool, a, &src, draft("id:gone", "h"), T0).await);
        let published = created(put(&pool, a, &src, draft("id:pub", "h"), T0).await);
        assert!(publish(&pool, a, &published, "h", "u1").await);
        // The object of `published` still exists, so its origin mapping stays.
        sqlx::query("INSERT INTO event (uuid, actor_id, name, start_time) VALUES ('u1', ?, 'x', '2026-02-01T10:00:00Z')")
            .bind(a)
            .execute(&pool)
            .await
            .unwrap();
        // An origin mapping whose object is gone and that was not seen for
        // 90 days is removed (§5.15.7).
        let orphan_old = created(put(&pool, a, &src, draft("id:orphan", "h"), T0).await);
        assert!(publish(&pool, a, &orphan_old, "h", "u2").await);
        // … but while the feed still lists the item the mapping is kept, so
        // a deleted object is not brought back.
        let orphan_recent = created(put(&pool, a, &src, draft("id:recent", "h"), T0).await);
        assert!(publish(&pool, a, &orphan_recent, "h", "u3").await);
        let present = created(put(&pool, a, &src, draft("id:here", "h"), T1).await);
        record_poll_success(&data(&pool).await, &src, T1, T2, Some((None, None)))
            .await
            .unwrap();
        // Only 304 answers for months: the last window stays alive.
        record_poll_success(&data(&pool).await, &src, "2026-06-01T00:00:00Z", T2, None)
            .await
            .unwrap();
        sqlx::query("UPDATE feed_item SET last_seen_at = '2026-05-30T00:00:00Z' WHERE id = ?")
            .bind(&orphan_recent)
            .execute(&pool)
            .await
            .unwrap();
        // A deleted source without items is removed (§5.15.7).
        let deleted_src = source(&pool, a).await;
        sqlx::query("UPDATE feed_source SET status = 'deleted' WHERE id = ?")
            .bind(&deleted_src)
            .execute(&pool)
            .await
            .unwrap();

        for (i, status) in ["done", "failed"].into_iter().enumerate() {
            sqlx::query(
                "INSERT INTO feed_poll_job (source_id, status, next_attempt_at)
                 VALUES (?, ?, ?), (?, ?, ?)",
            )
            .bind(&src)
            .bind(status)
            .bind(["2026-05-30T00:00:00Z", "2026-05-20T00:00:00Z"][i])
            .bind(&src)
            .bind(status)
            .bind("2026-05-31T12:00:00Z")
            .execute(&pool)
            .await
            .unwrap();
        }
        let purged = purge_expired(&pool, "2026-06-01T00:00:00Z").await.unwrap();
        assert_eq!(
            purged,
            Purged {
                items: 1,
                jobs: 2,
                mappings: 1,
                sources: 1
            }
        );
        assert!(get_item(&pool, a, &gone).await.unwrap().is_none());
        assert!(get_item(&pool, a, &published).await.unwrap().is_some());
        assert!(get_item(&pool, a, &present).await.unwrap().is_some());
        assert!(get_item(&pool, a, &orphan_old).await.unwrap().is_none());
        assert!(get_item(&pool, a, &orphan_recent).await.unwrap().is_some());
        assert!(get_source_by_id(&pool, &deleted_src)
            .await
            .unwrap()
            .is_none());
    }
}
