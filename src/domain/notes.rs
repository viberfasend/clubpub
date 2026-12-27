//! Announcement lifecycle: `create_note`, `update_note`, `delete_note`; the
//! `_tx` variants run inside a caller's transaction (§5.15.5).
//! `Create{Note}`/`Update{Note}`/`Delete{Note}` go to the **club followers
//! only** (§5.6) – the relay only announces events. A reply to an inbox item
//! ([`reply_to_inbox_item`]) is a note too; its activities also go to the
//! author of the answered post.
//!
//! Spec: §5.11.3 (announcement rows), §5.10.5 `NoteInput`, §5.4.4, §5.5.2, §5.6

use crate::db::models::{Actor, InboxItem, Note, RemoteActor};
use crate::db::notes::{find_note_by_uuid, list_due_federation_notes};
use crate::domain::error::{DomainError, DomainResult};
use crate::domain::events::{add_seconds, coalesce_secs, new_uuid, next_update_slot, next_updated};
use crate::domain::remote_actor::{find_by_id, handle};
use crate::domain::text::validate_note_content;
use crate::federation::activities::{address_reply_author, enqueue_activity_with_extra_tx};
use crate::federation::objects::note_object;
use crate::federation::remote_actor::RemoteActor as CachedActor;
use crate::federation::FedData;
use activitypub_federation::fetch::object_id::ObjectId;
use chrono::Utc;
use sqlx::{SqliteConnection, SqliteExecutor};
use url::Url;

/// RFC 3339 UTC now (storage convention §5.3).
fn now_str() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Creates an announcement for `club` (only active clubs, §5.11.3) and
/// federates `Create{Note}` (id `{note id}#create`, §5.4.5) to the club
/// followers. `content` is plain text, 1–500 characters (§5.10.5
/// `NoteInput`, §5.11.4).
///
/// Spec: §5.11.3 (create announcement), §5.10.5 NoteInput, §5.6
pub async fn create_note(data: &FedData, club: &Actor, content: &str) -> DomainResult<Note> {
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(DomainError::internal)?;
    let note = create_note_tx(&mut tx, data, club, content).await?;
    tx.commit().await.map_err(DomainError::internal)?;
    Ok(note)
}

/// [`create_note`] on a caller-supplied write transaction: note and delivery
/// jobs commit or roll back together. On an error the caller must roll back.
///
/// Spec: §5.15.5 (transactional publication), §5.11.3 (create announcement)
pub async fn create_note_tx(
    conn: &mut SqliteConnection,
    data: &FedData,
    club: &Actor,
    content: &str,
) -> DomainResult<Note> {
    insert_note_tx(conn, data, club, content, None).await
}

/// Answers an inbox item of `club` with a public note: `inReplyTo` = the
/// item's `object_id`, `Mention` of the author, delivered to the club
/// followers and the author. `ReplyNotAllowed` for a private item, for an
/// `object_id` on another host than its author, and when the author's inbox
/// is unknown. The caller has checked that the item belongs to `club`.
///
/// Spec: §5.5.2 (replying to an item), §5.4.4, §5.6, §5.8 AC-40
pub async fn reply_to_inbox_item(
    data: &FedData,
    club: &Actor,
    item: &InboxItem,
    content: &str,
) -> DomainResult<Note> {
    if club.status != "active" {
        return Err(DomainError::Forbidden);
    }
    // Before a possible fetch of the author.
    validate_note_content(content)?;
    if item.private || !same_http_host(&item.object_id, &item.remote_actor_id) {
        return Err(DomainError::ReplyNotAllowed);
    }
    let author = load_author(data, &item.remote_actor_id).await?;
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(DomainError::internal)?;
    let note = insert_note_tx(&mut tx, data, club, content, Some((item, &author))).await?;
    tx.commit().await.map_err(DomainError::internal)?;
    Ok(note)
}

/// Whether both URIs are http(s) URLs on the same host.
///
/// Spec: §5.5.2 (replying to an item)
fn same_http_host(a: &str, b: &str) -> bool {
    let host = |uri: &str| {
        Url::parse(uri)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .and_then(|u| u.host_str().map(str::to_owned))
    };
    host(a).is_some_and(|h| Some(h) == host(b))
}

/// The cached author, fetched again if the cache row was purged (§5.13.2).
///
/// Spec: §5.5.2 (replying to an item)
async fn load_author(data: &FedData, id: &str) -> DomainResult<RemoteActor> {
    if let Some(row) = find_by_id(data, id).await? {
        return Ok(row);
    }
    let object_id = ObjectId::<CachedActor>::parse(id).map_err(|_| DomainError::ReplyNotAllowed)?;
    if let Err(err) = object_id.dereference(data).await {
        tracing::info!(%err, "author of an inbox item cannot be fetched");
        return Err(DomainError::ReplyNotAllowed);
    }
    find_by_id(data, id)
        .await?
        .ok_or(DomainError::ReplyNotAllowed)
}

/// Inserts a note, as a reply when `reply_to` is given, and enqueues its
/// `Create{Note}` in the same transaction.
///
/// Spec: §5.11.3 (create announcement, reply to an inbox item), §5.6
async fn insert_note_tx(
    conn: &mut SqliteConnection,
    data: &FedData,
    club: &Actor,
    content: &str,
    reply_to: Option<(&InboxItem, &RemoteActor)>,
) -> DomainResult<Note> {
    if club.status != "active" {
        return Err(DomainError::Forbidden);
    }
    validate_note_content(content)?;
    let uuid = new_uuid();
    let note = sqlx::query_as::<_, Note>(
        "INSERT INTO note (uuid, actor_id, content, in_reply_to, reply_to_actor_id, reply_to_handle)
         VALUES (?, ?, ?, ?, ?, ?) RETURNING *",
    )
    .bind(&uuid)
    .bind(club.id)
    .bind(content)
    .bind(reply_to.map(|(item, _)| item.object_id.as_str()))
    .bind(reply_to.map(|(_, author)| author.id.as_str()))
    .bind(reply_to.and_then(|(_, author)| handle(author)))
    .fetch_one(&mut *conn)
    .await
    .map_err(DomainError::internal)?;

    let note_ap_id = note_ap_id(data, &note.uuid);
    let object = object_value(data, club, &note)?;
    let create = crate::federation::activities::create_activity(club, &note_ap_id, &object);
    enqueue_note_activity_tx(conn, club, &note, create).await?;
    Ok(note)
}

/// Enqueues an activity about `note` for the club followers and, if the note
/// is a reply, for the author of the answered post.
///
/// Spec: §5.6 Delivery (recipients)
async fn enqueue_note_activity_tx(
    conn: &mut SqliteConnection,
    club: &Actor,
    note: &Note,
    activity: serde_json::Value,
) -> DomainResult<()> {
    let activity = address_reply_author(activity, note);
    let mut extra = Vec::new();
    if let Some(author) = &note.reply_to_actor_id {
        extra.extend(
            crate::db::queue::find_actor_inbox(&mut *conn, author)
                .await
                .map_err(DomainError::internal)?,
        );
    }
    enqueue_activity_with_extra_tx(conn, club, &activity, &[club.id], extra)
        .await
        .map_err(DomainError::internal)?;
    Ok(())
}

/// Edits an announcement (`None` or the stored text changes nothing): new
/// `content`, strictly newer `updated`, `sequence + 1` and `federate_after =
/// now + coalesce`; [`process_due_note_updates`] then sends one `Update{Note}`.
/// Errors as for events: suspended club → `forbidden`, deleted → `gone`,
/// missing or another club's → `not_found`.
///
/// Spec: §5.11.3 (edit announcement), §5.10.5 NoteInput
pub async fn update_note(
    data: &FedData,
    club: &Actor,
    uuid: &str,
    content: Option<&str>,
) -> DomainResult<Note> {
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(DomainError::internal)?;
    let note = update_note_tx(&mut tx, data, club, uuid, content).await?;
    tx.commit().await.map_err(DomainError::internal)?;
    Ok(note)
}

/// [`update_note`] on a caller-supplied write transaction. On an error the
/// caller must roll back.
///
/// Spec: §5.15.5 (transactional publication), §5.11.3 (edit announcement)
pub async fn update_note_tx(
    conn: &mut SqliteConnection,
    data: &FedData,
    club: &Actor,
    uuid: &str,
    content: Option<&str>,
) -> DomainResult<Note> {
    let note = load_live_note(&mut *conn, club, uuid).await?;
    let Some(content) = content else {
        return Ok(note);
    };
    validate_note_content(content)?;
    if content == note.content {
        return Ok(note);
    }
    let updated = next_updated(&note.updated);
    let federate_after = add_seconds(&now_str(), coalesce_secs(data));
    sqlx::query_as::<_, Note>(
        "UPDATE note SET content = ?, sequence = sequence + 1, updated = ?, federate_after = ?
         WHERE uuid = ? RETURNING *",
    )
    .bind(content)
    .bind(&updated)
    .bind(&federate_after)
    .bind(uuid)
    .fetch_one(&mut *conn)
    .await
    .map_err(DomainError::internal)
}

/// Sends one `Update{Note}` (id `{note id}#update-{sequence}`, full Note) per
/// due announcement to the club followers – never to the relay – and clears
/// `federate_after`. Each note is handled in one write transaction, so a
/// concurrent edit or delete cannot slip in between.
///
/// Spec: §5.11.3 (coalescing, at most 10 per hour), §5.6, §5.4.5
pub async fn process_due_note_updates(data: &FedData, now: &str) -> DomainResult<usize> {
    let due = list_due_federation_notes(&data.db, now, 100)
        .await
        .map_err(DomainError::internal)?;
    let mut sent = 0;
    for candidate in due {
        let mut tx = crate::db::begin_write(&data.db)
            .await
            .map_err(DomainError::internal)?;
        // Re-read under the write lock: deleted or edited again meanwhile?
        let note = find_note_by_uuid(&mut *tx, &candidate.uuid)
            .await
            .map_err(DomainError::internal)?;
        let Some(note) = note.filter(|n| {
            n.deleted.is_none() && n.federate_after.as_deref().is_some_and(|at| at <= now)
        }) else {
            continue;
        };
        let club = crate::db::actors::find_actor_by_id(&mut *tx, note.actor_id)
            .await
            .map_err(DomainError::internal)?;
        let Some(club) = club.filter(|c| c.status == "active") else {
            continue;
        };
        let note_ap_id = note_ap_id(data, &note.uuid);
        let next_slot = next_update_slot(&mut *tx, &note_ap_id).await?;
        if next_slot.is_none() {
            let object = object_value(data, &club, &note)?;
            let update = crate::federation::activities::update_activity(
                &club,
                &note_ap_id,
                note.sequence,
                &object,
            );
            enqueue_note_activity_tx(&mut tx, &club, &note, update).await?;
            sent += 1;
        }
        // Over the hourly cap: wait for the next free slot, else done.
        sqlx::query("UPDATE note SET federate_after = ? WHERE uuid = ?")
            .bind(&next_slot)
            .bind(&note.uuid)
            .execute(&mut *tx)
            .await
            .map_err(DomainError::internal)?;
        tx.commit().await.map_err(DomainError::internal)?;
    }
    Ok(sent)
}

/// The note's ActivityPub id (§5.2).
fn note_ap_id(data: &FedData, uuid: &str) -> String {
    format!("{}/n/{uuid}", data.config.base_url())
}

/// The full `Note` object as JSON (§5.4.4).
fn object_value(data: &FedData, club: &Actor, note: &Note) -> DomainResult<serde_json::Value> {
    let object = note_object(note, club, &data.config).map_err(DomainError::internal)?;
    serde_json::to_value(&object).map_err(DomainError::internal)
}

/// Loads the note and checks the club/note state, as for events: suspended
/// club → `forbidden`; deleted → `gone`; missing or another club's →
/// `not_found` (§5.10.6).
///
/// Spec: §5.11.3, §5.11.5, §5.10.6
async fn load_live_note(
    executor: impl SqliteExecutor<'_>,
    club: &Actor,
    uuid: &str,
) -> DomainResult<Note> {
    if club.status == "suspended" {
        return Err(DomainError::Forbidden);
    }
    let note = find_note_by_uuid(executor, uuid)
        .await
        .map_err(DomainError::internal)?
        .ok_or(DomainError::NotFound)?;
    if note.deleted.is_some() {
        return Err(DomainError::Gone);
    }
    if note.actor_id != club.id {
        return Err(DomainError::NotFound); // other clubs' notes: 404 (§5.10.6)
    }
    Ok(note)
}

/// Deletes an announcement: `deleted = now`, content cleared, then `Delete`
/// with a `Tombstone` (`formerType: "Note"`, id `{note id}#delete`) is
/// federated to the club followers (§5.6). Afterwards `GET /n/{uuid}`
/// answers `410` (§5.2). A pending `Update{Note}` is cancelled.
///
/// Spec: §5.11.3 (delete announcement), §5.6, §5.2
pub async fn delete_note(data: &FedData, club: &Actor, uuid: &str) -> DomainResult<()> {
    let note = load_live_note(&data.db, club, uuid).await?;
    let now = now_str();
    // The author's id and handle are not needed after the Delete (§5.13.2).
    sqlx::query(
        "UPDATE note SET deleted = ?, content = '', updated = ?, federate_after = NULL,
                reply_to_actor_id = NULL, reply_to_handle = NULL
         WHERE uuid = ?",
    )
    .bind(&now)
    .bind(&now)
    .bind(uuid)
    .execute(&data.db)
    .await
    .map_err(DomainError::internal)?;

    let note_ap_id = note_ap_id(data, uuid);
    // Reactions live until the object is deleted (§5.13.2).
    crate::db::reactions::remove_by_object(&data.db, &note_ap_id)
        .await
        .map_err(DomainError::internal)?;
    let delete = crate::federation::activities::delete_note_activity(club, &note_ap_id, &now);
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(DomainError::internal)?;
    enqueue_note_activity_tx(&mut tx, club, &note, delete).await?;
    tx.commit().await.map_err(DomainError::internal)
}

/// The live (not deleted) notes of a club, newest first (`published` desc,
/// `uuid` asc).
///
/// Spec: §5.10.3 `GET /me/notes`
pub async fn list_notes_by_actor(data: &FedData, actor_id: i64) -> DomainResult<Vec<Note>> {
    sqlx::query_as::<_, Note>(
        "SELECT * FROM note WHERE actor_id = ? AND deleted IS NULL ORDER BY published DESC, uuid ASC",
    )
    .bind(actor_id)
    .fetch_all(&data.db)
    .await
    .map_err(DomainError::internal)
}

/// The live notes of a club for the data export, newest first (§5.13).
///
/// Spec: §5.10.3 `GET /me/export`, §5.13
pub async fn list_live_notes_by_actor(data: &FedData, actor_id: i64) -> DomainResult<Vec<Note>> {
    sqlx::query_as::<_, Note>(
        "SELECT * FROM note WHERE actor_id = ? AND deleted IS NULL ORDER BY published DESC",
    )
    .bind(actor_id)
    .fetch_all(&data.db)
    .await
    .map_err(DomainError::internal)
}

/// Whether a note of the club is live (known, not deleted) – for
/// `inReplyTo` of an inbox item (§5.10.5).
///
/// Spec: §5.10.5 Inbox item (`inReplyTo`)
pub async fn note_is_live(data: &FedData, uuid: &str, actor_id: i64) -> DomainResult<bool> {
    let live: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM note WHERE uuid = ? AND actor_id = ? AND deleted IS NULL",
    )
    .bind(uuid)
    .bind(actor_id)
    .fetch_optional(&data.db)
    .await
    .map_err(DomainError::internal)?;
    Ok(live.is_some())
}
