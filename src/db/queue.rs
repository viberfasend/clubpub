//! The receive pipeline's persistent tables: `received_activity` (duplicate
//! detection), `inbox_queue` (inbound worker, ADR 0010) and `delivery_job`
//! (delivery worker, ADR 0004), plus the `follower` upsert used by the
//! `Follow` handler.
//!
//! Spec: §5.3 (tables), §5.5.4 steps 7–8, §5.6 Delivery

use crate::db::models::{DeliveryJob, Follower, InboxQueueItem};
use sqlx::{SqliteExecutor, SqlitePool};

/// Stores a received activity in one transaction: if `activity_id` is
/// already in `received_activity` (duplicate, step 7) nothing is inserted
/// and `false` is returned; otherwise `received_activity` and `inbox_queue`
/// are inserted together and `true` is returned (step 8).
///
/// Spec: §5.5.4 steps 7–8, ADR 0010
pub async fn store_received(
    pool: &SqlitePool,
    activity_id: &str,
    activity_json: &str,
    target_actor_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    let mut tx = crate::db::begin_write(pool).await?;
    let exists = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM received_activity WHERE activity_id = ?",
    )
    .bind(activity_id)
    .fetch_one(&mut *tx)
    .await?;
    if exists > 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    sqlx::query("INSERT INTO received_activity (activity_id) VALUES (?)")
        .bind(activity_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO inbox_queue (activity_json, target_actor_id) VALUES (?, ?)")
        .bind(activity_json)
        .bind(target_actor_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

/// Lists due `inbox_queue` entries (`pending`, `next_attempt_at <= now`) in
/// arrival order, at most `limit`.
///
/// Spec: §5.5.4 step 8 (worker polls and processes in arrival order)
pub async fn list_due_inbox_items(
    pool: &SqlitePool,
    now: &str,
    limit: i64,
) -> Result<Vec<InboxQueueItem>, sqlx::Error> {
    sqlx::query_as::<_, InboxQueueItem>(
        "SELECT * FROM inbox_queue
         WHERE status = 'pending' AND next_attempt_at <= ?
         ORDER BY id LIMIT ?",
    )
    .bind(now)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Marks an `inbox_queue` entry `done`.
///
/// Spec: §5.5.4 step 8, ADR 0010
pub async fn mark_inbox_done(pool: &SqlitePool, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE inbox_queue SET status = 'done' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Marks an `inbox_queue` entry `failed` after the 5th attempt, or schedules
/// the next retry (`attempts = new_attempts`, `next_attempt_at = retry_at`).
/// Returns `true` if the entry is now `failed` (5 attempts, §5.5.4 step 8).
///
/// Spec: §5.5.4 step 8 (retries 1 min, 5 min, 15 min, 1 h, then failed)
pub async fn mark_inbox_retry(
    pool: &SqlitePool,
    id: i64,
    new_attempts: i64,
    retry_at: &str,
    error: &str,
) -> Result<bool, sqlx::Error> {
    if new_attempts >= 5 {
        sqlx::query(
            "UPDATE inbox_queue SET status = 'failed', attempts = ?, last_error = ? WHERE id = ?",
        )
        .bind(new_attempts)
        .bind(error)
        .bind(id)
        .execute(pool)
        .await?;
        return Ok(true);
    }
    sqlx::query(
        "UPDATE inbox_queue SET attempts = ?, next_attempt_at = ?, last_error = ? WHERE id = ?",
    )
    .bind(new_attempts)
    .bind(retry_at)
    .bind(error)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(false)
}

/// Creates a delivery job for one inbox (the worker sends exactly one
/// activity to exactly one inbox per job, ADR 0004).
///
/// Spec: §5.3 `delivery_job`, §5.6 Delivery
pub async fn enqueue_delivery_job(
    executor: impl SqliteExecutor<'_>,
    actor_id: i64,
    activity_id: &str,
    inbox_url: &str,
    payload: &str,
) -> Result<i64, sqlx::Error> {
    let host = url::Url::parse(inbox_url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_lowercase()));
    let id = sqlx::query_scalar::<_, i64>(
        "INSERT INTO delivery_job (actor_id, activity_id, inbox_url, host, payload)
         VALUES (?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(actor_id)
    .bind(activity_id)
    .bind(inbox_url)
    .bind(host)
    .bind(payload)
    .fetch_one(executor)
    .await?;
    Ok(id)
}

/// Lists due delivery jobs (`pending`, `next_attempt_at <= now`) in arrival
/// order, at most `limit`. Jobs of a degraded host (§5.6 host health) wait:
/// only when its `next_probe_at` is due, its oldest due job is listed as the
/// probe.
///
/// Spec: §5.6 Delivery (worker polls due jobs; host health)
pub async fn list_due_jobs(
    pool: &SqlitePool,
    now: &str,
    limit: i64,
) -> Result<Vec<DeliveryJob>, sqlx::Error> {
    // §5.11.5: a suspended club gets no new deliveries (its pending jobs wait;
    // unsuspend resumes them – no replay needed). Deleted clubs keep their
    // rows so the `Delete{Group}` jobs can still go out.
    sqlx::query_as::<_, DeliveryJob>(
        "SELECT j.* FROM delivery_job j JOIN actor a ON a.id = j.actor_id
         LEFT JOIN host_health h ON h.domain = j.host
         WHERE j.status = 'pending' AND j.next_attempt_at <= ?1 AND a.status != 'suspended'
           AND (h.domain IS NULL OR h.consecutive_failures < ?3
                OR (h.next_probe_at <= ?1 AND j.id = (
                      SELECT MIN(p.id) FROM delivery_job p JOIN actor pa ON pa.id = p.actor_id
                      WHERE p.host = j.host AND p.status = 'pending'
                        AND p.next_attempt_at <= ?1 AND pa.status != 'suspended')))
         ORDER BY j.id LIMIT ?2",
    )
    .bind(now)
    .bind(limit)
    .bind(crate::db::hosts::DEGRADED_AFTER)
    .fetch_all(pool)
    .await
}

/// Claims a delivery job for processing: `attempts + 1`,
/// `next_attempt_at = now + 2 min` (§5.6 claiming). Returns the new
/// `next_attempt_at`.
///
/// Spec: §5.6 Delivery (claiming)
pub async fn claim_job(
    pool: &SqlitePool,
    job: &DeliveryJob,
    claimed_until: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE delivery_job SET attempts = attempts + 1, next_attempt_at = ? WHERE id = ? AND status = 'pending'",
    )
    .bind(claimed_until)
    .bind(job.id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Marks a delivery job `done`.
///
/// Spec: §5.6 Delivery
pub async fn mark_job_done(pool: &SqlitePool, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE delivery_job SET status = 'done', last_error = NULL WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Marks a delivery job `failed` (permanent) or schedules a retry with
/// `next_attempt_at = retry_at`.
///
/// Spec: §5.6 Delivery (classification, retry schedule)
pub async fn mark_job_failed(pool: &SqlitePool, id: i64, error: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE delivery_job SET status = 'failed', last_error = ? WHERE id = ?")
        .bind(error)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Schedules the next delivery attempt (`next_attempt_at = retry_at`).
///
/// Spec: §5.6 Delivery (retry schedule)
pub async fn mark_job_retry(
    pool: &SqlitePool,
    id: i64,
    retry_at: &str,
    error: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE delivery_job SET next_attempt_at = ?, last_error = ? WHERE id = ? AND status = 'pending'",
    )
    .bind(retry_at)
    .bind(error)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Deletes old `done` (> 24 h) and `failed` (> 7 days) delivery jobs.
///
/// Spec: §5.6 Delivery (daily cleanup), §5.13
pub async fn cleanup_jobs(
    pool: &SqlitePool,
    done_before: &str,
    failed_before: &str,
) -> Result<u64, sqlx::Error> {
    let res = sqlx::query(
        "DELETE FROM delivery_job
         WHERE (status = 'done' AND created_at < ?)
            OR (status = 'failed' AND created_at < ?)",
    )
    .bind(done_before)
    .bind(failed_before)
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}

/// Deletes `received_activity` and `inbox_queue` rows older than 7 days.
///
/// Spec: §5.13 (retention 7 days)
pub async fn cleanup_inbox(pool: &SqlitePool, before: &str) -> Result<u64, sqlx::Error> {
    let a = sqlx::query("DELETE FROM received_activity WHERE received_at < ?")
        .bind(before)
        .execute(pool)
        .await?;
    let b = sqlx::query("DELETE FROM inbox_queue WHERE received_at < ? AND status != 'pending'")
        .bind(before)
        .execute(pool)
        .await?;
    Ok(a.rows_affected() + b.rows_affected())
}

/// Inserts or updates a follower (`unique (local_actor_id, remote_actor_id)`)
/// with the remote actor's inbox URLs [Spec 7.5].
///
/// Spec: §5.3 `follower`, §5.5.1 Follow
pub async fn upsert_follower(
    pool: &SqlitePool,
    local_actor_id: i64,
    remote_actor_id: &str,
    inbox: Option<&str>,
    shared_inbox: Option<&str>,
    follow_activity_id: &str,
) -> Result<Follower, sqlx::Error> {
    sqlx::query_as::<_, Follower>(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, shared_inbox, follow_activity_id)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (local_actor_id, remote_actor_id) DO UPDATE SET
            inbox = excluded.inbox,
            shared_inbox = excluded.shared_inbox,
            follow_activity_id = excluded.follow_activity_id
         RETURNING *",
    )
    .bind(local_actor_id)
    .bind(remote_actor_id)
    .bind(inbox)
    .bind(shared_inbox)
    .bind(follow_activity_id)
    .fetch_one(pool)
    .await
}

/// Deletes the follower row of `(local_actor_id, remote_actor_id)`
/// (`Undo{Follow}`) [Spec 7.5]. Returns whether a row was deleted.
///
/// Spec: §5.5.1 Undo{Follow}
pub async fn delete_follower(
    pool: &SqlitePool,
    local_actor_id: i64,
    remote_actor_id: &str,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query("DELETE FROM follower WHERE local_actor_id = ? AND remote_actor_id = ?")
        .bind(local_actor_id)
        .bind(remote_actor_id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Deletes the follower row by the original `Follow` activity id
/// (`Undo{Follow}` referencing the activity, not the embedded object).
///
/// Spec: §5.5.1 Undo{Follow}
pub async fn delete_follower_by_activity(
    pool: &SqlitePool,
    remote_actor_id: &str,
    follow_activity_id: &str,
) -> Result<bool, sqlx::Error> {
    let res =
        sqlx::query("DELETE FROM follower WHERE remote_actor_id = ? AND follow_activity_id = ?")
            .bind(remote_actor_id)
            .bind(follow_activity_id)
            .execute(pool)
            .await?;
    Ok(res.rows_affected() > 0)
}

/// Deletes the follower rows whose personal inbox is `inbox_url` (a `410`
/// from a personal inbox removes that actor's follows, §5.6).
///
/// Spec: §5.6 Delivery (classification: 410)
pub async fn delete_followers_by_inbox(
    pool: &SqlitePool,
    inbox_url: &str,
) -> Result<u64, sqlx::Error> {
    let res = sqlx::query("DELETE FROM follower WHERE inbox = ?")
        .bind(inbox_url)
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
}

/// A follower's delivery target: remote actor id plus personal and shared
/// inbox (from `remote_actor`, falling back to the `follower` columns).
///
/// Spec: §5.6 (targets bundled by sharedInbox), §5.3 `follower`/`remote_actor`
#[derive(Debug, Clone)]
pub struct FollowerInbox {
    pub remote_actor_id: String,
    pub inbox: String,
    pub shared_inbox: Option<String>,
}

/// Lists the followers of a local actor with their inbox URLs.
///
/// Spec: §5.6 Delivery (recipients)
pub async fn list_follower_inboxes(
    executor: impl SqliteExecutor<'_>,
    local_actor_id: i64,
) -> Result<Vec<FollowerInbox>, sqlx::Error> {
    sqlx::query_as::<
        _,
        (
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        ),
    >(
        "SELECT f.remote_actor_id,
                COALESCE(r.inbox, f.inbox) AS inbox,
                r.shared_inbox,
                f.inbox AS f_inbox,
                f.shared_inbox AS f_shared
         FROM follower f LEFT JOIN remote_actor r ON r.id = f.remote_actor_id
         WHERE f.local_actor_id = ?",
    )
    .bind(local_actor_id)
    .fetch_all(executor)
    .await
    .map(|rows| {
        rows.into_iter()
            .map(
                |(remote_actor_id, inbox, r_shared, f_inbox, f_shared)| FollowerInbox {
                    remote_actor_id,
                    inbox: inbox.unwrap_or_else(|| f_inbox.unwrap_or_default()),
                    shared_inbox: r_shared.or(f_shared),
                },
            )
            .filter(|f| !f.inbox.is_empty())
            .collect()
    })
}

/// The inbox of one cached remote actor, `None` if the actor is not cached.
///
/// Spec: §5.6 Delivery (the author of the post a reply answers)
pub async fn find_actor_inbox(
    executor: impl SqliteExecutor<'_>,
    remote_actor_id: &str,
) -> Result<Option<FollowerInbox>, sqlx::Error> {
    let row: Option<(String, String, Option<String>)> =
        sqlx::query_as("SELECT id, inbox, shared_inbox FROM remote_actor WHERE id = ?")
            .bind(remote_actor_id)
            .fetch_optional(executor)
            .await?;
    Ok(row.map(inbox_of_row))
}

/// The inboxes of all remote actors a club has replied to (notes that are
/// not deleted).
///
/// Spec: §5.6 Delivery (`Delete{Group}` recipients)
pub async fn list_replied_actor_inboxes(
    executor: impl SqliteExecutor<'_>,
    club_id: i64,
) -> Result<Vec<FollowerInbox>, sqlx::Error> {
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT DISTINCT r.id, r.inbox, r.shared_inbox
         FROM note n JOIN remote_actor r ON r.id = n.reply_to_actor_id
         WHERE n.actor_id = ? AND n.deleted IS NULL",
    )
    .bind(club_id)
    .fetch_all(executor)
    .await?;
    Ok(rows.into_iter().map(inbox_of_row).collect())
}

/// Row (`id`, `inbox`, `shared_inbox`) of `remote_actor` as a target.
fn inbox_of_row(row: (String, String, Option<String>)) -> FollowerInbox {
    let (remote_actor_id, inbox, shared_inbox) = row;
    FollowerInbox {
        remote_actor_id,
        inbox,
        shared_inbox,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The inbox request writes while the inbox and delivery workers commit
    /// on other connections (§5.5.4 step 8, §5.6). A deferred transaction
    /// that reads first and writes later gets `SQLITE_BUSY` at once in WAL
    /// mode when another connection committed in between – the busy timeout
    /// does not apply – and the inbox answered `500` (seen in AC-06). Every
    /// call must succeed under concurrent writes.
    ///
    /// Spec: §5.5.4 steps 7–8, §5.6 host health, §2.2 (SQLite in WAL mode)
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn inbox_writes_succeed_while_workers_commit() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("t.sqlite3"))
            .await
            .unwrap();
        crate::db::migrate(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO host_health (domain, consecutive_failures) VALUES ('a.example', 0)",
        )
        .execute(&pool)
        .await
        .unwrap();

        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut workers = Vec::new();
        for _ in 0..3 {
            let pool = pool.clone();
            let stop = stop.clone();
            workers.push(tokio::spawn(async move {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = sqlx::query(
                        "INSERT INTO inbox_queue (activity_json, target_actor_id) VALUES ('{}', NULL)",
                    )
                    .execute(&pool)
                    .await;
                    tokio::task::yield_now().await;
                }
            }));
        }
        let mut errors = Vec::new();
        for i in 0..300 {
            if let Err(err) =
                store_received(&pool, &format!("https://a.example/{i}"), "{}", None).await
            {
                errors.push(format!("store_received: {err}"));
            }
            if let Err(err) =
                crate::db::hosts::record_success(&pool, "a.example", "2026-12-16T00:00:00Z").await
            {
                errors.push(format!("record_success: {err}"));
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for worker in workers {
            worker.await.unwrap();
        }
        assert!(
            errors.is_empty(),
            "{} errors, first: {:?}",
            errors.len(),
            errors.first()
        );
    }
}
