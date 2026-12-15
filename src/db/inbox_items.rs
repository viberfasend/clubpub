//! Inbox items of a club (`inbox_item`): one row per (activity, club).
//!
//! The inbound worker inserts rows after routing a `Create{Note}` against all
//! active clubs (§5.5.2); the club reads, marks and deletes them through the
//! API (§5.10.3). Rows are removed by the club, by a remote `Delete` of the
//! Note, on the remote actor's self-`Delete`, on a domain block and on club
//! deletion (§5.13.2).
//!
//! Spec: §5.3 `inbox_item`, §5.5.1–§5.5.2, §5.10.3, §5.13.2

use crate::db::models::InboxItem;
use sqlx::SqlitePool;

/// Kind of an inbox item: `reply` (inReplyTo matches) or `mention`.
///
/// Spec: §5.3 `inbox_item.kind`, §5.5.2
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxItemKind {
    Mention,
    Reply,
}

impl InboxItemKind {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            InboxItemKind::Mention => "mention",
            InboxItemKind::Reply => "reply",
        }
    }
}

/// The values of a new inbox item (like [`insert_inbox_item`]'s row
/// columns), bundled to keep the signature small.
///
/// Spec: §5.3 `inbox_item`
pub struct NewInboxItem<'a> {
    /// The `Create{Note}` activity id.
    pub activity_id: &'a str,
    /// The remote Note's id.
    pub object_id: &'a str,
    /// The club the item belongs to.
    pub actor_id: i64,
    /// `mention` or `reply` (§5.5.2).
    pub kind: InboxItemKind,
    /// The sender (a `remote_actor` id).
    pub remote_actor_id: &'a str,
    /// The sanitized remote Note (§5.3 `object_json`).
    pub object_json: &'a str,
    /// Without `Public` in `to`/`cc` the item is private (§5.5.2).
    pub private: bool,
}

/// Inserts one inbox item; a repeated delivery of the same activity to the
/// same club is ignored (unique `(activity_id, actor_id)`, §5.3), so worker
/// replays after a crash stay idempotent (§5.5.4 step 8). Returns whether a
/// row was inserted.
///
/// Spec: §5.5.2 (one item per matching club), §5.5.4 step 8 (idempotent)
pub async fn insert_inbox_item(
    pool: &SqlitePool,
    item: &NewInboxItem<'_>,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "INSERT OR IGNORE INTO inbox_item
            (activity_id, object_id, actor_id, kind, remote_actor_id, object_json, private)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(item.activity_id)
    .bind(item.object_id)
    .bind(item.actor_id)
    .bind(item.kind.as_str())
    .bind(item.remote_actor_id)
    .bind(item.object_json)
    .bind(item.private)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Lists the inbox items of a club, newest first; `unread_only` filters
/// `read = 0` (`?unread=true`, §5.10.3). Paged like every list endpoint
/// (§5.10.1); `total` comes from [`count_inbox_items`].
///
/// Spec: §5.10.3 `GET /api/v1/me/inbox`, §5.10.1 (paging)
pub async fn list_inbox_items(
    pool: &SqlitePool,
    actor_id: i64,
    unread_only: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<InboxItem>, sqlx::Error> {
    sqlx::query_as::<_, InboxItem>(
        "SELECT * FROM inbox_item WHERE actor_id = ? AND (? OR read = 0)
         ORDER BY received_at DESC, id DESC LIMIT ? OFFSET ?",
    )
    .bind(actor_id)
    .bind(!unread_only)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

/// Number of inbox items of a club (all or only unread).
///
/// Spec: §5.10.1 (paging `total`)
pub async fn count_inbox_items(
    pool: &SqlitePool,
    actor_id: i64,
    unread_only: bool,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM inbox_item WHERE actor_id = ? AND (? OR read = 0)",
    )
    .bind(actor_id)
    .bind(!unread_only)
    .fetch_one(pool)
    .await
}

/// Finds one inbox item by id.
///
/// Spec: §5.10.3 `PATCH`/`DELETE /api/v1/me/inbox/{id}`
pub async fn find_inbox_item(pool: &SqlitePool, id: i64) -> Result<Option<InboxItem>, sqlx::Error> {
    sqlx::query_as::<_, InboxItem>("SELECT * FROM inbox_item WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Marks an inbox item read or unread.
///
/// Spec: §5.10.3 `PATCH /api/v1/me/inbox/{id}` `{read: bool}`
pub async fn set_inbox_item_read(
    pool: &SqlitePool,
    id: i64,
    read: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE inbox_item SET read = ? WHERE id = ?")
        .bind(read)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Deletes one inbox item (the club deleted it, §5.13.2).
///
/// Spec: §5.10.3 `DELETE /api/v1/me/inbox/{id}`, §5.13.2
pub async fn delete_inbox_item(pool: &SqlitePool, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM inbox_item WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Replaces the stored object of the items of `(remote_actor_id, object_id)`
/// (`Update{Note}`: same id and same actor only, never a re-routing,
/// §5.5.2). Returns the number of updated items.
///
/// Spec: §5.5.1 `Update{Note}`, §5.5.2 (decided with issue #28)
pub async fn update_inbox_item_object(
    pool: &SqlitePool,
    remote_actor_id: &str,
    object_id: &str,
    object_json: &str,
) -> Result<u64, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE inbox_item SET object_json = ? WHERE remote_actor_id = ? AND object_id = ?",
    )
    .bind(object_json)
    .bind(remote_actor_id)
    .bind(object_id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}

/// Deletes the items of `remote_actor_id` for the Note `object_id`
/// (`Delete` of a Note/Tombstone by its author, §5.5.1).
///
/// Spec: §5.5.1 `Delete` of a Note/Tombstone
pub async fn delete_by_object(
    pool: &SqlitePool,
    remote_actor_id: &str,
    object_id: &str,
) -> Result<u64, sqlx::Error> {
    let res = sqlx::query("DELETE FROM inbox_item WHERE remote_actor_id = ? AND object_id = ?")
        .bind(remote_actor_id)
        .bind(object_id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
}

/// Deletes all inbox items of a remote actor (its self-`Delete`, §5.5.1;
/// also part of the purge on a fetched `410`).
///
/// Spec: §5.5.1 `Delete` of an actor by itself, §5.13.2
pub async fn delete_by_actor(pool: &SqlitePool, remote_actor_id: &str) -> Result<u64, sqlx::Error> {
    let res = sqlx::query("DELETE FROM inbox_item WHERE remote_actor_id = ?")
        .bind(remote_actor_id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
}

/// Deletes all inbox items of a club (club deletion, §5.11.5: purged with
/// the club's other data; the `actor` row stays, so no cascade fires).
///
/// Spec: §5.11.5 Delete club, §5.13.2
pub async fn delete_for_club(pool: &SqlitePool, actor_id: i64) -> Result<u64, sqlx::Error> {
    let res = sqlx::query("DELETE FROM inbox_item WHERE actor_id = ?")
        .bind(actor_id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
}

/// Deletes the inbox items of remote actors on a blocked domain (or a
/// subdomain), matched on the actor URI (§5.11.5).
///
/// Spec: §5.11.5 Domain block, §5.13.2
pub async fn delete_of_host(pool: &SqlitePool, domain: &str) -> Result<u64, sqlx::Error> {
    let res = sqlx::query(
        "DELETE FROM inbox_item WHERE remote_actor_id LIKE ? OR remote_actor_id LIKE ?",
    )
    .bind(format!("%://{domain}/%"))
    .bind(format!("%://%.{domain}/%"))
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}
