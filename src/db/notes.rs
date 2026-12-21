//! Queries for the `note` table (announcements).
//!
//! Spec: §5.3 `note`, §5.4.4 Announcement, §5.4.5 (outbox pages)

use crate::db::models::Note;
use sqlx::{SqliteExecutor, SqlitePool};

/// Finds a note by uuid regardless of status (including deleted).
///
/// Spec: §5.2 (`GET /n/{uuid}` status table), §5.3 `note`
pub async fn find_note_by_uuid(
    executor: impl SqliteExecutor<'_>,
    uuid: &str,
) -> Result<Option<Note>, sqlx::Error> {
    sqlx::query_as::<_, Note>("SELECT * FROM note WHERE uuid = ?")
        .bind(uuid)
        .fetch_optional(executor)
        .await
}

/// Counts the outbox entries of a club that are notes: public (club active),
/// not deleted (§5.4.5 `totalItems` of the mixed outbox).
///
/// Spec: §5.4.5 Outbox (totalItems)
pub async fn count_outbox_notes(pool: &SqlitePool, actor_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM note n JOIN actor a ON a.id = n.actor_id
         WHERE n.actor_id = ? AND n.deleted IS NULL AND a.status = 'active'",
    )
    .bind(actor_id)
    .fetch_one(pool)
    .await
}

/// Lists the outbox entries of a club that are notes: not deleted, club
/// active, newest `published` first (§5.4.5), at most `limit`, skipping
/// `offset`.
///
/// Spec: §5.4.5 Outbox pages (at most 20, newest first)
pub async fn list_outbox_notes(
    pool: &SqlitePool,
    actor_id: i64,
    limit: i64,
    offset: i64,
) -> Result<Vec<Note>, sqlx::Error> {
    sqlx::query_as::<_, Note>(
        "SELECT n.* FROM note n JOIN actor a ON a.id = n.actor_id
         WHERE n.actor_id = ? AND n.deleted IS NULL AND a.status = 'active'
         ORDER BY n.published DESC, n.uuid DESC
         LIMIT ? OFFSET ?",
    )
    .bind(actor_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

/// Lists due notes for federation coalescing: `federate_after <= now`, not
/// deleted, club active (§5.11.3), oldest first.
///
/// Spec: §5.11.3 (one Update per due announcement), §5.6
pub async fn list_due_federation_notes(
    pool: &SqlitePool,
    now: &str,
    limit: i64,
) -> Result<Vec<Note>, sqlx::Error> {
    sqlx::query_as::<_, Note>(
        "SELECT n.* FROM note n JOIN actor a ON a.id = n.actor_id
         WHERE n.federate_after IS NOT NULL AND n.federate_after <= ?
           AND n.deleted IS NULL AND a.status = 'active'
         ORDER BY n.federate_after ASC, n.uuid ASC
         LIMIT ?",
    )
    .bind(now)
    .bind(limit)
    .fetch_all(pool)
    .await
}
