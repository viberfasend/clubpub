//! Mixed outbox of a club: `Create{Event}` and `Create{Note}` activities,
//! newest `published` first across both tables (§5.4.5).
//!
//! Spec: §5.3 `event`/`note`, §5.4.5 Outbox pages

use crate::db::events::find_event_by_uuid;
use crate::db::models::{Event, Note};
use crate::db::notes::find_note_by_uuid;
use sqlx::SqlitePool;

/// One outbox entry: an event or a note of the club.
///
/// Spec: §5.4.5 Outbox pages (`Create{Event|Note}`)
#[derive(Debug, Clone)]
pub enum OutboxItem {
    Event(Box<Event>),
    Note(Box<Note>),
}

impl OutboxItem {
    /// RFC 3339 `published` timestamp for the ordering (§5.4.5).
    pub fn published(&self) -> &str {
        match self {
            OutboxItem::Event(e) => &e.published,
            OutboxItem::Note(n) => &n.published,
        }
    }
}

/// Counts all outbox entries of a club: public (club active), not deleted,
/// events and notes (§5.4.5 `totalItems`).
///
/// Spec: §5.4.5 Outbox (totalItems)
pub async fn count_outbox_items(pool: &SqlitePool, actor_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT
           (SELECT COUNT(*) FROM event e JOIN actor a ON a.id = e.actor_id
             WHERE e.actor_id = ? AND e.deleted IS NULL AND a.status = 'active')
         + (SELECT COUNT(*) FROM note n JOIN actor a ON a.id = n.actor_id
             WHERE n.actor_id = ? AND n.deleted IS NULL AND a.status = 'active')",
    )
    .bind(actor_id)
    .bind(actor_id)
    .fetch_one(pool)
    .await
}

/// Lists one page of the outbox of a club: events and notes, public and not
/// deleted, newest `published` first across both, at most `limit`, skipping
/// `offset` (§5.4.5).
///
/// Spec: §5.4.5 Outbox pages (at most 20, newest first)
pub async fn list_outbox_items(
    pool: &SqlitePool,
    actor_id: i64,
    limit: i64,
    offset: i64,
) -> Result<Vec<OutboxItem>, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT kind, uuid FROM (
             SELECT 'event' AS kind, uuid, published FROM event e
             WHERE e.actor_id = ? AND e.deleted IS NULL
               AND EXISTS (SELECT 1 FROM actor a WHERE a.id = e.actor_id AND a.status = 'active')
             UNION ALL
             SELECT 'note' AS kind, uuid, published FROM note n
             WHERE n.actor_id = ? AND n.deleted IS NULL
               AND EXISTS (SELECT 1 FROM actor a WHERE a.id = n.actor_id AND a.status = 'active')
         ) ORDER BY published DESC, uuid DESC LIMIT ? OFFSET ?",
    )
    .bind(actor_id)
    .bind(actor_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for (kind, uuid) in rows {
        match kind.as_str() {
            "event" => {
                if let Some(event) = find_event_by_uuid(pool, &uuid).await? {
                    items.push(OutboxItem::Event(Box::new(event)));
                }
            }
            _ => {
                if let Some(note) = find_note_by_uuid(pool, &uuid).await? {
                    items.push(OutboxItem::Note(Box::new(note)));
                }
            }
        }
    }
    Ok(items)
}
