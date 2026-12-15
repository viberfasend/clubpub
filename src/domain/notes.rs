//! Announcement lifecycle: `create_note`, `delete_note` – domain functions
//! the API (slice P7) will call. There is no editing in the MVP: delete only
//! (§5.11.3). `Create{Note}`/`Delete{Note}` go to the **club followers only**
//! (§5.6) – the relay only announces events.
//!
//! Spec: §5.11.3 (announcement rows), §5.10.5 `NoteInput`, §5.4.4, §5.6

use crate::db::models::{Actor, Note};
use crate::db::notes::find_note_by_uuid;
use crate::domain::error::{DomainError, DomainResult};
use crate::domain::events::new_uuid;
use crate::domain::text::validate_note_content;
use crate::federation::objects::note_object;
use crate::federation::FedData;
use chrono::Utc;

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
    if club.status != "active" {
        return Err(DomainError::Forbidden);
    }
    validate_note_content(content)?;
    let uuid = new_uuid();
    let note = sqlx::query_as::<_, Note>(
        "INSERT INTO note (uuid, actor_id, content) VALUES (?, ?, ?) RETURNING *",
    )
    .bind(&uuid)
    .bind(club.id)
    .bind(content)
    .fetch_one(&data.db)
    .await
    .map_err(DomainError::internal)?;

    let note_ap_id = format!("{}/n/{}", data.config.base_url(), note.uuid);
    let object = note_object(&note, club, &data.config).map_err(DomainError::internal)?;
    let object_value =
        serde_json::to_value(&object).map_err(|err| DomainError::internal(err.to_string()))?;
    let create = crate::federation::activities::create_activity(club, &note_ap_id, &object_value);
    crate::federation::activities::enqueue_activity(data, club, &create, &[club.id])
        .await
        .map_err(DomainError::internal)?;
    Ok(note)
}

/// Deletes an announcement: `deleted = now`, content cleared, then `Delete`
/// with a `Tombstone` (`formerType: "Note"`, id `{note id}#delete`) is
/// federated to the club followers (§5.6). Afterwards `GET /n/{uuid}`
/// answers `410` (§5.2). No editing in the MVP (§5.11.3).
///
/// Spec: §5.11.3 (delete announcement), §5.6, §5.2
pub async fn delete_note(data: &FedData, club: &Actor, uuid: &str) -> DomainResult<()> {
    if club.status == "suspended" {
        return Err(DomainError::Forbidden);
    }
    let note = find_note_by_uuid(&data.db, uuid)
        .await
        .map_err(DomainError::internal)?
        .ok_or(DomainError::NotFound)?;
    if note.deleted.is_some() {
        return Err(DomainError::Gone);
    }
    if note.actor_id != club.id {
        return Err(DomainError::NotFound); // other clubs' notes: 404 (§5.10.6)
    }
    let now = now_str();
    sqlx::query("UPDATE note SET deleted = ?, content = '', updated = ? WHERE uuid = ?")
        .bind(&now)
        .bind(&now)
        .bind(uuid)
        .execute(&data.db)
        .await
        .map_err(DomainError::internal)?;

    let note_ap_id = format!("{}/n/{uuid}", data.config.base_url());
    // Reactions live until the object is deleted (§5.13.2).
    crate::db::reactions::remove_by_object(&data.db, &note_ap_id)
        .await
        .map_err(DomainError::internal)?;
    let delete = crate::federation::activities::delete_note_activity(club, &note_ap_id, &now);
    crate::federation::activities::enqueue_activity(data, club, &delete, &[club.id])
        .await
        .map_err(DomainError::internal)?;
    Ok(())
}
