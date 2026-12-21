//! Queries for the `event` table.
//!
//! Spec: §5.3 `event`, §5.9.2 (visibility window), §5.4.5 (outbox pages)

use crate::db::models::Event;
use sqlx::{SqliteExecutor, SqlitePool};

/// Finds an event by uuid regardless of status (including deleted).
///
/// Spec: §5.2 (`GET /e/{uuid}` status table), §5.3 `event`
pub async fn find_event_by_uuid(
    executor: impl SqliteExecutor<'_>,
    uuid: &str,
) -> Result<Option<Event>, sqlx::Error> {
    sqlx::query_as::<_, Event>("SELECT * FROM event WHERE uuid = ?")
        .bind(uuid)
        .fetch_optional(executor)
        .await
}

/// Counts the outbox entries of a club: public (club active), not deleted,
/// newest `published` first is applied by the list query.
///
/// Spec: §5.4.5 Outbox (totalItems)
pub async fn count_outbox_events(pool: &SqlitePool, actor_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM event e JOIN actor a ON a.id = e.actor_id
         WHERE e.actor_id = ? AND e.deleted IS NULL AND a.status = 'active'",
    )
    .bind(actor_id)
    .fetch_one(pool)
    .await
}

/// Lists the outbox entries of a club: not deleted, club active, newest
/// `published` first (§5.4.5), at most `limit`, skipping `offset`.
///
/// Spec: §5.4.5 Outbox pages (at most 20, newest first)
pub async fn list_outbox_events(
    pool: &SqlitePool,
    actor_id: i64,
    limit: i64,
    offset: i64,
) -> Result<Vec<Event>, sqlx::Error> {
    sqlx::query_as::<_, Event>(
        "SELECT e.* FROM event e JOIN actor a ON a.id = e.actor_id
         WHERE e.actor_id = ? AND e.deleted IS NULL AND a.status = 'active'
         ORDER BY e.published DESC, e.uuid DESC
         LIMIT ? OFFSET ?",
    )
    .bind(actor_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

/// Counts upcoming public events of active clubs (relay outbox `totalItems`,
/// §5.4.5): same filter as [`list_upcoming_public_events`].
///
/// Spec: §5.4.5, §5.5.3 Relay
pub async fn count_upcoming_public_events(
    pool: &SqlitePool,
    now: &str,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM event e JOIN actor a ON a.id = e.actor_id
         WHERE e.deleted IS NULL AND e.status != 'cancelled'
           AND a.status = 'active' AND a.kind = 'group'
           AND COALESCE(e.end_time, e.start_time) >= ?",
    )
    .bind(now)
    .fetch_one(pool)
    .await
}

/// Lists upcoming public events of active clubs (for the relay backfill,
/// §5.5.3): not deleted, not cancelled, still running or upcoming
/// (`COALESCE(end_time, start_time) >= now`, §5.9.2 window test), newest
/// start first, at most `limit`.
///
/// Spec: §5.5.3 Relay backfill, §5.9.2
pub async fn list_upcoming_public_events(
    pool: &SqlitePool,
    now: &str,
    limit: i64,
) -> Result<Vec<Event>, sqlx::Error> {
    sqlx::query_as::<_, Event>(
        "SELECT e.* FROM event e JOIN actor a ON a.id = e.actor_id
         WHERE e.deleted IS NULL AND e.status != 'cancelled'
           AND a.status = 'active' AND a.kind = 'group'
           AND COALESCE(e.end_time, e.start_time) >= ?
         ORDER BY e.start_time ASC, e.uuid ASC
         LIMIT ?",
    )
    .bind(now)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// One page of upcoming public events (relay outbox pages, §5.4.5): same filter
/// and order as [`list_upcoming_public_events`], at most `limit`, skipping
/// `offset`.
///
/// Spec: §5.4.5, §5.5.3 Relay
pub async fn list_upcoming_public_events_page(
    pool: &SqlitePool,
    now: &str,
    limit: i64,
    offset: i64,
) -> Result<Vec<Event>, sqlx::Error> {
    sqlx::query_as::<_, Event>(
        "SELECT e.* FROM event e JOIN actor a ON a.id = e.actor_id
         WHERE e.deleted IS NULL AND e.status != 'cancelled'
           AND a.status = 'active' AND a.kind = 'group'
           AND COALESCE(e.end_time, e.start_time) >= ?
         ORDER BY e.start_time ASC, e.uuid ASC
         LIMIT ? OFFSET ?",
    )
    .bind(now)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

/// Lists due events for federation coalescing: `federate_after <= now`, not
/// deleted, club active (§5.11.3), oldest first.
///
/// Spec: §5.11.3 (one Update per due event), §5.6
pub async fn list_due_federation_events(
    pool: &SqlitePool,
    now: &str,
    limit: i64,
) -> Result<Vec<Event>, sqlx::Error> {
    sqlx::query_as::<_, Event>(
        "SELECT e.* FROM event e JOIN actor a ON a.id = e.actor_id
         WHERE e.federate_after IS NOT NULL AND e.federate_after <= ?
           AND e.deleted IS NULL AND a.status = 'active'
         ORDER BY e.federate_after ASC, e.uuid ASC
         LIMIT ?",
    )
    .bind(now)
    .bind(limit)
    .fetch_all(pool)
    .await
}
