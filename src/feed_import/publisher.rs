//! Transactional publication of one feed item (`FeedPublisher`, §5.15.5).
//! One function serves the worker (via the import service) and the API: it
//! runs on the caller's write transaction, validates the stored draft with
//! the domain rules, creates or updates the event/note through the
//! transactional domain functions and finishes with `mark_item_published`.
//! On `stale_draft` the caller rolls everything back. Nothing here commits.
//!
//! Spec: §5.15.5 Transactional publication and lifecycle, §5.11.3

use crate::db::feed_import::{
    get_item, mark_item_failed, mark_item_ignored, mark_item_published, FeedItem,
};
use crate::db::models::Actor;
use crate::domain::error::DomainError;
use crate::domain::events::{
    cancel_event_tx, create_event_tx, update_event_tx, validate_create_event, EventInput,
};
use crate::domain::notes::{create_note_tx, update_note_tx};
use crate::domain::text::validate_note_content;
use crate::federation::FedData;
use crate::feed_import::model::FieldIssue;
use crate::feed_import::service::StoredDraft;
use crate::feed_import::{EventDraft, ItemKind, SourceStatus};
use sqlx::SqliteConnection;

/// Who asked for the publication.
///
/// Spec: §5.15.4 (automatic gate), §5.15.6 (owner decision)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishMode {
    /// From a poll: the caller checked the §5.15.4 gate; a cancelled or
    /// postponed item never creates a new object.
    Automatic,
    /// The owner's explicit decision (API).
    Manual,
}

/// What a publication did.
///
/// Spec: §5.15.5, §5.15.6 (`201` create, `200` update)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishOutcome {
    Created {
        object_type: &'static str,
        object_uuid: String,
    },
    Updated {
        object_type: &'static str,
        object_uuid: String,
    },
    /// Validation failed: no object was written, the item was marked
    /// `failed` with the validation errors.
    FailedValidation,
    /// The published object was deleted in ClubPub: the item was set to
    /// `ignored` with reason `object_deleted` and is never created again.
    IgnoredObjectDeleted,
    /// Refused (e.g. kind change): nothing was written beyond the item state.
    Refused,
}

/// Why a publication failed; the caller rolls its transaction back.
///
/// Spec: §5.15.5, §5.10.6
#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    #[error("not_found")]
    NotFound,
    #[error("invalid_state")]
    InvalidState,
    #[error("stale_draft")]
    StaleDraft,
    #[error("domain: {0}")]
    Domain(DomainError),
    #[error("internal: {0}")]
    Internal(String),
}

fn internal(err: impl std::fmt::Display) -> PublishError {
    PublishError::Internal(err.to_string())
}

fn parse_item_kind(value: &str) -> Option<ItemKind> {
    match value {
        "event" => Some(ItemKind::Event),
        "note" => Some(ItemKind::Note),
        _ => None,
    }
}

/// Marks the item `failed` with one validation issue and reports
/// [`PublishOutcome::FailedValidation`] (§5.15.5: invalid drafts write no
/// event or note).
async fn fail_validation(
    conn: &mut SqliteConnection,
    club: &Actor,
    item: &FeedItem,
    field: &str,
    code: &str,
) -> Result<PublishOutcome, PublishError> {
    let issues = vec![FieldIssue::new(field, code)];
    let json = serde_json::to_string(&issues).map_err(internal)?;
    mark_item_failed(conn, club.id, &item.id, &json)
        .await
        .map_err(internal)?;
    Ok(PublishOutcome::FailedValidation)
}

/// Handles a domain error of the create/update/cancel call: in manual mode
/// it propagates to the API; in automatic mode a validation or state error
/// marks the item `failed` (it goes to review instead of breaking the
/// source), a deleted object marks it `ignored`/`object_deleted`.
async fn handle_domain_error(
    conn: &mut SqliteConnection,
    club: &Actor,
    item: &FeedItem,
    err: DomainError,
    mode: PublishMode,
) -> Result<PublishOutcome, PublishError> {
    match (mode, err) {
        (PublishMode::Manual, err) => Err(PublishError::Domain(err)),
        (PublishMode::Automatic, DomainError::Validation { field, code }) => {
            fail_validation(conn, club, item, field, code).await
        }
        (PublishMode::Automatic, DomainError::InvalidState) => {
            fail_validation(conn, club, item, "object", "invalid_state").await
        }
        (PublishMode::Automatic, DomainError::Gone) => {
            mark_item_ignored(conn, club.id, &item.id, "object_deleted")
                .await
                .map_err(internal)?;
            Ok(PublishOutcome::IgnoredObjectDeleted)
        }
        (PublishMode::Automatic, err) => Err(PublishError::Domain(err)),
    }
}

/// Finishes a publication with `mark_item_published`; `false` means the
/// draft is stale and the caller must roll everything back (§5.15.5).
async fn finish_published(
    conn: &mut SqliteConnection,
    club: &Actor,
    item: &FeedItem,
    object_type: &'static str,
    object_uuid: &str,
) -> Result<PublishOutcome, PublishError> {
    let ok = mark_item_published(
        conn,
        club.id,
        &item.id,
        &item.content_hash,
        object_type,
        object_uuid,
    )
    .await
    .map_err(internal)?;
    if !ok {
        return Err(PublishError::StaleDraft);
    }
    Ok(if item.object_uuid.is_none() {
        PublishOutcome::Created {
            object_type,
            object_uuid: object_uuid.to_owned(),
        }
    } else {
        PublishOutcome::Updated {
            object_type,
            object_uuid: object_uuid.to_owned(),
        }
    })
}

/// The update input of an event draft (§5.15.5): a field that disappeared
/// from the feed is cleared (`Some("")`), not kept – `None` would mean
/// "unchanged" (§5.10.5). The end time is cleared the same way
/// (`update_event_tx` maps `Some("")` to no end). Coordinates cannot be
/// cleared through `EventInput` and keep their value.
fn update_input(draft: &EventDraft, status: Option<String>) -> EventInput {
    EventInput {
        name: Some(draft.name.clone().unwrap_or_default()),
        description: Some(draft.description.clone().unwrap_or_default()),
        category: Some(draft.category.clone().unwrap_or_default()),
        all_day: Some(draft.all_day),
        start_local: draft.start_local.clone(),
        end_local: Some(draft.end_local.clone().unwrap_or_default()),
        timezone: Some(draft.timezone.clone()),
        location_name: Some(draft.location_name.clone().unwrap_or_default()),
        street: Some(draft.street.clone().unwrap_or_default()),
        postal_code: Some(draft.postal_code.clone().unwrap_or_default()),
        locality: Some(draft.locality.clone().unwrap_or_default()),
        lat: Some(draft.lat),
        lon: Some(draft.lon),
        status,
    }
}

/// Publishes one item on the caller's write transaction (§5.15.5). The kind
/// is the owner's `reviewed_kind` or the suggested kind; a kind that differs
/// from the published `object_type` is refused with `invalid_state` (the
/// owner deletes the published object themselves), and a deleted object sets
/// the item `ignored` with reason `object_deleted` – it is never created
/// again. Validation runs first with `validate_create_event` /
/// `validate_note_content`; an invalid draft writes no object and marks the
/// item `failed`. Without `object_uuid` the transactional create runs, with
/// it the update – never a second object. Source status `cancelled` cancels
/// an existing event, `postponed` sets the status through `update_event_tx`.
///
/// Spec: §5.15.5, §5.15.4, §5.11.3
pub async fn publish_item(
    conn: &mut SqliteConnection,
    data: &FedData,
    club: &Actor,
    item_id: &str,
    mode: PublishMode,
) -> Result<PublishOutcome, PublishError> {
    let item = get_item(&mut *conn, club.id, item_id)
        .await
        .map_err(internal)?
        .ok_or(PublishError::NotFound)?;
    let draft = StoredDraft::from_json(&item.payload_json)
        .map_err(|_| PublishError::Internal("unreadable stored draft".to_owned()))?;
    let kind = item
        .reviewed_kind
        .as_deref()
        .and_then(parse_item_kind)
        .or_else(|| parse_item_kind(&item.suggested_kind));
    let Some(kind) = kind else {
        return fail_validation(conn, club, &item, "draft", "incomplete_draft").await;
    };
    let kind_str = match kind {
        ItemKind::Event => "event",
        ItemKind::Note => "note",
    };
    // A kind change needs an explicit owner decision (§5.15.5).
    if let Some(object_type) = &item.object_type {
        if object_type != kind_str {
            return Err(PublishError::InvalidState);
        }
    }
    // A deleted object is never recreated (§5.15.5).
    if let (Some(object_type), Some(uuid)) =
        (item.object_type.as_deref(), item.object_uuid.as_deref())
    {
        let deleted = match object_type {
            "event" => match crate::db::events::find_event_by_uuid(&mut *conn, uuid)
                .await
                .map_err(internal)?
            {
                Some(event) => event.deleted.is_some(),
                None => true,
            },
            "note" => match crate::db::notes::find_note_by_uuid(&mut *conn, uuid)
                .await
                .map_err(internal)?
            {
                Some(note) => note.deleted.is_some(),
                None => true,
            },
            _ => false,
        };
        if deleted {
            mark_item_ignored(conn, club.id, &item.id, "object_deleted")
                .await
                .map_err(internal)?;
            return Ok(PublishOutcome::IgnoredObjectDeleted);
        }
    }
    // Automatic mode never creates from a cancelled/postponed item (§5.15.4).
    if mode == PublishMode::Automatic
        && item.object_uuid.is_none()
        && matches!(
            draft.source_status,
            Some(SourceStatus::Cancelled | SourceStatus::Postponed)
        )
    {
        return Err(PublishError::InvalidState);
    }
    match kind {
        ItemKind::Event => publish_event(conn, data, club, &item, &draft, mode).await,
        ItemKind::Note => publish_note(conn, data, club, &item, &draft, mode).await,
    }
}

async fn publish_event(
    conn: &mut SqliteConnection,
    data: &FedData,
    club: &Actor,
    item: &FeedItem,
    draft: &StoredDraft,
    mode: PublishMode,
) -> Result<PublishOutcome, PublishError> {
    let Some(event_draft) = &draft.event else {
        return fail_validation(conn, club, item, "draft", "incomplete_draft").await;
    };
    let create_input = EventInput::from(event_draft.clone());
    if let Err(err) = validate_create_event(&data.config, &create_input) {
        return match err {
            DomainError::Validation { field, code } => {
                fail_validation(conn, club, item, field, code).await
            }
            other => Err(PublishError::Domain(other)),
        };
    }
    match &item.object_uuid {
        None => match create_event_tx(conn, data, club, &create_input).await {
            Ok(event) => finish_published(conn, club, item, "event", &event.uuid).await,
            Err(err) => handle_domain_error(conn, club, item, err, mode).await,
        },
        Some(uuid) => {
            let result = match draft.source_status {
                Some(SourceStatus::Cancelled) => cancel_event_tx(conn, data, club, uuid).await,
                Some(SourceStatus::Postponed) => {
                    update_event_tx(
                        conn,
                        data,
                        club,
                        uuid,
                        &update_input(event_draft, Some("postponed".to_owned())),
                    )
                    .await
                }
                _ => {
                    update_event_tx(conn, data, club, uuid, &update_input(event_draft, None)).await
                }
            };
            match result {
                Ok(_) => finish_published(conn, club, item, "event", uuid).await,
                Err(err) => handle_domain_error(conn, club, item, err, mode).await,
            }
        }
    }
}

async fn publish_note(
    conn: &mut SqliteConnection,
    data: &FedData,
    club: &Actor,
    item: &FeedItem,
    draft: &StoredDraft,
    mode: PublishMode,
) -> Result<PublishOutcome, PublishError> {
    let Some(note_draft) = &draft.note else {
        return fail_validation(conn, club, item, "draft", "incomplete_draft").await;
    };
    let content = note_draft.content.clone();
    if let Err(err) = validate_note_content(&content) {
        return match err {
            DomainError::Validation { field, code } => {
                fail_validation(conn, club, item, field, code).await
            }
            other => Err(PublishError::Domain(other)),
        };
    }
    match &item.object_uuid {
        None => match create_note_tx(conn, data, club, &content).await {
            Ok(note) => finish_published(conn, club, item, "note", &note.uuid).await,
            Err(err) => handle_domain_error(conn, club, item, err, mode).await,
        },
        Some(uuid) => match update_note_tx(conn, data, club, uuid, Some(&content)).await {
            Ok(_) => finish_published(conn, club, item, "note", uuid).await,
            Err(err) => handle_domain_error(conn, club, item, err, mode).await,
        },
    }
}
