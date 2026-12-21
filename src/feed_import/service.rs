//! Import of one normalized feed item into the persistent drafts
//! (`feed_item`), with the automatic-publication gate of §5.15.4. Everything
//! runs in one write transaction: the source and club are reloaded, the item is
//! classified with the owner's current decision, upserted by identity and –
//! from a poll only – published through the publisher in the same transaction,
//! so a crash can never leave an item that is silently skipped later.
//!
//! Spec: §5.15.3 Setup, classification and review, §5.15.4 Polling,
//! identity and changes, §5.15.5 Transactional publication

use crate::db::feed_import::{
    find_item_by_identity, get_item, get_source, upsert_item, FeedSource, ItemDraft, Upsert,
};
use crate::domain::dates::parse_timezone;
use crate::federation::FedData;
use crate::feed_import::classify::{
    classify, AutoBlocker, ClassificationSource, ClassifyContext, DefaultKind, ItemKind,
};
use crate::feed_import::mapping::Mapping;
use crate::feed_import::model::{FieldIssue, NormalizedItem};
use crate::feed_import::publisher::{publish_item, PublishError, PublishMode, PublishOutcome};
use crate::feed_import::{EventDraft, NoteDraft, SourceStatus};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

/// The type kept in `feed_item.payload_json`: the normalized drafts and
/// what publication needs from the classification (§5.15.3). An unreadable
/// stored value is an error, never a panic.
///
/// Spec: §5.15.3, §5.15.5
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct StoredDraft {
    pub event: Option<EventDraft>,
    pub note: Option<NoteDraft>,
    pub source_status: Option<SourceStatus>,
    pub warnings: Vec<FieldIssue>,
}

impl StoredDraft {
    /// Reads a stored payload; an unreadable value is an error.
    ///
    /// Spec: §5.15.5 (a stored value that cannot be read is an error)
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}

/// Why an import runs: a preview never publishes, a poll may.
///
/// Spec: §5.15.3 (preview), §5.15.4 (polling)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    /// Preview (§5.15.3): upserts drafts, never publishes, never activates.
    Preview,
    /// A poll (§5.15.4): may publish automatically through the gate below.
    Poll,
}

/// Why an import stopped without writing anything.
///
/// Spec: §5.15.5 (validate the current source revision and club state)
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("source gone")]
    SourceGone,
    #[error("source reconfigured since the fetch")]
    ConfigChanged,
    #[error("club not active")]
    ClubUnavailable,
    #[error("invalid mapping")]
    InvalidMapping,
    #[error("publish: {0}")]
    Publish(#[from] PublishError),
    #[error("internal: {0}")]
    Internal(String),
}

fn internal(err: impl std::fmt::Display) -> ImportError {
    ImportError::Internal(err.to_string())
}

/// The result of importing one item.
///
/// Spec: §5.15.4, §5.15.5
#[derive(Debug)]
pub struct ImportOutcome {
    pub upsert: Upsert,
    /// Set when the automatic gate passed and the publisher ran.
    pub publish: Option<PublishOutcome>,
}

fn parse_item_kind(value: &str) -> Option<ItemKind> {
    match value {
        "event" => Some(ItemKind::Event),
        "note" => Some(ItemKind::Note),
        _ => None,
    }
}

fn kind_str(kind: Option<ItemKind>) -> &'static str {
    match kind {
        Some(ItemKind::Event) => "event",
        Some(ItemKind::Note) => "note",
        None => "unknown",
    }
}

fn source_str(source: ClassificationSource) -> &'static str {
    match source {
        ClassificationSource::Manual => "manual",
        ClassificationSource::Rule => "rule",
        ClassificationSource::Structured => "structured",
        ClassificationSource::Default => "default",
        ClassificationSource::Ai => "ai",
        ClassificationSource::Unknown => "unknown",
    }
}

fn default_kind(value: &str) -> DefaultKind {
    match value {
        "event" => DefaultKind::Event,
        "note" => DefaultKind::Note,
        _ => DefaultKind::Review,
    }
}

/// Imports one normalized item into the drafts of `source` (as loaded before
/// the fetch) in one write transaction (§5.15.5). The source and club are
/// reloaded first: a deleted source, a configuration that changed since the
/// fetch or a club that is not `active` stops the import without writing.
/// The existing item of this identity passes its `reviewed_kind` to the
/// classification as the owner's current manual decision. From a poll, the
/// automatic-publication gate of §5.15.4 runs in the same transaction.
///
/// Spec: §5.15.3, §5.15.4, §5.15.5
pub async fn import_item(
    data: &FedData,
    source: &FeedSource,
    item: &NormalizedItem,
    now: DateTime<Utc>,
    mode: ImportMode,
) -> Result<ImportOutcome, ImportError> {
    let now_str = now.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let mut tx = crate::db::begin_write(&data.db).await.map_err(internal)?;
    let result = import_item_tx(&mut tx, data, source, item, now, &now_str, mode).await;
    match result {
        Ok(outcome) => {
            tx.commit().await.map_err(internal)?;
            Ok(outcome)
        }
        Err(err) => {
            tx.rollback().await.map_err(internal)?;
            Err(err)
        }
    }
}

async fn import_item_tx(
    conn: &mut SqliteConnection,
    data: &FedData,
    source: &FeedSource,
    item: &NormalizedItem,
    now: DateTime<Utc>,
    now_str: &str,
    mode: ImportMode,
) -> Result<ImportOutcome, ImportError> {
    // Reload source and club; stop when either changed since the fetch.
    let current = get_source(&mut *conn, source.actor_id, &source.id)
        .await
        .map_err(internal)?
        .ok_or(ImportError::SourceGone)?;
    if current.url_hash != source.url_hash
        || current.mapping_version != source.mapping_version
        || current.default_kind != source.default_kind
        || current.publish_policy != source.publish_policy
        || current.status != source.status
    {
        return Err(ImportError::ConfigChanged);
    }
    let club = crate::db::actors::find_actor_by_id(&mut *conn, current.actor_id)
        .await
        .map_err(internal)?
        .ok_or(ImportError::SourceGone)?;
    if club.status != "active" {
        return Err(ImportError::ClubUnavailable);
    }
    let mapping =
        Mapping::from_json(&current.mapping_json).map_err(|_| ImportError::InvalidMapping)?;

    // The owner's current decision on this identity, if any (§5.15.3).
    let existing = find_item_by_identity(
        &mut *conn,
        &current.id,
        &item.identity_key,
        &item.external_id,
    )
    .await
    .map_err(internal)?;
    let manual_kind = existing
        .as_ref()
        .and_then(|e| e.reviewed_kind.as_deref())
        .and_then(parse_item_kind);

    let timezone = parse_timezone(&data.config.instance.timezone).map_err(internal)?;
    let postal_code_pattern = data.config.postal_code_regex();
    let ctx = ClassifyContext {
        now,
        timezone,
        default_kind: default_kind(&current.default_kind),
        manual_kind,
        // §5.15.8: no AI provider exists in this slice; AC-37 stays ignored.
        ai_contributed: false,
        bbox: data.config.instance.bbox,
        postal_code_pattern: postal_code_pattern.as_ref(),
    };
    let classification = classify(item, &mapping, &ctx);

    let payload = StoredDraft {
        event: classification.event.clone(),
        note: classification.note.clone(),
        source_status: classification.source_status,
        warnings: classification.warnings.clone(),
    };
    let categories_json = serde_json::to_string(&item.categories).map_err(internal)?;
    let payload_json = serde_json::to_string(&payload).map_err(internal)?;
    let validation_json =
        serde_json::to_string(&classification.validation_errors).map_err(internal)?;
    let draft = ItemDraft {
        external_id: &item.external_id,
        identity_key: &item.identity_key,
        identity_strong: item.identity_strong,
        source_url: item.link.as_deref().or(item.original_link.as_deref()),
        title: &item.title,
        content_text: &item.text,
        // The classification hash covers the mapped fields (§5.15.4), not
        // only the normalized base hash.
        content_hash: &classification.content_hash,
        source_published_at: item.published.as_deref(),
        source_updated_at: item.updated.as_deref(),
        categories_json: &categories_json,
        payload_json: &payload_json,
        suggested_kind: kind_str(classification.suggested_kind),
        classification_source: source_str(classification.classification_source),
        ai_metadata_json: None,
        validation_json: &validation_json,
    };
    let upsert = upsert_item(conn, club.id, &current.id, &draft, now_str)
        .await
        .map_err(internal)?;

    // Automatic publication (§5.15.4): only from a poll, only for an active
    // source with publish_policy "automatic", only when the stored item has
    // no reviewed_kind and no manual classification, and only when the
    // upsert created the item or updated a published one. Items that were
    // pending at activation never publish by themselves.
    let mut publish = None;
    if mode == ImportMode::Poll
        && current.status == "active"
        && current.publish_policy == "automatic"
    {
        let item_id = match &upsert {
            Upsert::Created(id) => Some(id.clone()),
            Upsert::Updated { id, .. } => Some(id.clone()),
            _ => None,
        };
        if let Some(item_id) = item_id {
            let stored = get_item(&mut *conn, club.id, &item_id)
                .await
                .map_err(internal)?
                .ok_or(ImportError::SourceGone)?;
            let status_change_only =
                classification.auto_blockers.as_slice() == [AutoBlocker::StatusChange];
            let gate = stored.reviewed_kind.is_none()
                && stored.classification_source != "manual"
                && match &upsert {
                    Upsert::Created(_) => classification.auto_eligible,
                    Upsert::Updated {
                        published: true,
                        previous_status,
                        ..
                    } if previous_status == "published" => {
                        classification.auto_eligible || status_change_only
                    }
                    _ => false,
                };
            if gate {
                match publish_item(conn, data, &club, &item_id, PublishMode::Automatic).await {
                    Ok(outcome) => publish = Some(outcome),
                    // A refused automatic publication (kind change, create
                    // from a status change) leaves the item in `pending`
                    // review – the upsert already moved it there.
                    Err(PublishError::InvalidState) => publish = Some(PublishOutcome::Refused),
                    Err(err) => return Err(ImportError::Publish(err)),
                }
            }
        }
    }
    Ok(ImportOutcome { upsert, publish })
}
