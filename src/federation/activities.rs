//! Activities: processing incoming and creating outgoing activities.
//!
//! The inbound worker (spec §5.5.4 step 8, ADR 0010) polls `inbox_queue`
//! every 5 s, processes entries in arrival order and retries a failed entry
//! after 1 min, 5 min, 15 min and 1 h, then marks it `failed` (5 attempts).
//! Handlers are idempotent: processing survives a crash after the `202`.
//!
//! | Activity | Behaviour |
//! |---|---|
//! | `Follow` to an active club or the relay | upsert `follower`, enqueue `Accept{object: embedded Follow}` as a `delivery_job` to the follower's personal inbox [Spec 7.5]; for the relay additionally one backfill `Announce` per upcoming public event (§5.5.3) |
//! | `Undo{Follow}` | delete the follower [Spec 7.5] |
//! | `Create{Note}` matching the routing rules (§5.5.2) | one `inbox_item` per matching club; sanitized content; no match → discard |
//! | `Update{Note}` | replace the stored object of the items of the same (object id, actor); never a re-routing (§5.5.2) |
//! | `Delete` of a Note/Tombstone | delete the sender's items for that object id |
//! | `Like`, `Announce` of an own event or note | insert `object_reaction`, recount the counters |
//! | `Undo{Like}`, `Undo{Announce}` | delete the `object_reaction`, recount the counters |
//! | `Update` of an actor | update `remote_actor` if known |
//! | `Delete` of an actor by itself | delete its follower rows, inbox items, reactions and `remote_actor` row |
//! | anything else | discard (receipt was already acknowledged with 202) |
//!
//! Spec: §5.5.1 Incoming activities, §5.5.2 Inbox routing, §5.5.4 step 8, §5.4.5 Activity ids, ADR 0010

use crate::db::actors::{find_actor_by_ap_id, find_actor_by_slug};
use crate::db::models::Actor;
use crate::db::queue::{
    delete_follower, delete_follower_by_activity, enqueue_delivery_job, list_due_inbox_items,
    mark_inbox_done, mark_inbox_retry, upsert_follower,
};
use crate::error::{Error, Result};
use crate::federation::remote_actor::{
    find_remote_actor, now_rfc3339, update_remote_actor, RemoteActorJson,
};
use crate::federation::FedData;
use crate::state::AppState;
use activitypub_federation::config::FederationConfig;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// How many queue entries one worker run processes at most.
///
/// Spec: §5.5.4 step 8 (process in arrival order)
pub const BATCH_LIMIT: i64 = 100;

/// Runs forever: polls `inbox_queue` with the interval from
/// [`AppState::inbox_poll_ms`] and processes due entries in arrival order.
///
/// Spec: §5.5.4 step 8, ADR 0010
pub async fn run(federation: FederationConfig<AppState>) {
    let (_tx, rx) = tokio::sync::watch::channel(false);
    run_with_shutdown(federation, rx).await
}

/// Same as [`run`], but stops when `shutdown` becomes `true` (graceful
/// shutdown, §5.7.1: the worker stops claiming and exits after the current
/// pass).
///
/// Spec: §5.5.4 step 8, §5.7.1, ADR 0010
pub async fn run_with_shutdown(
    federation: FederationConfig<AppState>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        let ms = federation.inbox_poll_ms.load(Ordering::Relaxed);
        tokio::select! {
            _ = shutdown.changed() => break,
            _ = tokio::time::sleep(Duration::from_millis(ms)) => {
                let data = federation.to_request_data();
                match process_pending(&data).await {
                    Ok(0) => {}
                    Ok(n) => tracing::debug!(n, "inbox entries processed"),
                    Err(err) => tracing::warn!(%err, "inbound worker run failed"),
                }
            }
        }
    }
}

/// Processes all due `inbox_queue` entries (arrival order); a failed entry is
/// retried after 1 min, 5 min, 15 min, 1 h, then `failed` (5 attempts).
/// Returns the number of processed entries.
///
/// Spec: §5.5.4 step 8, ADR 0010
pub async fn process_pending(data: &FedData) -> Result<usize> {
    let now = now_rfc3339();
    let items = list_due_inbox_items(&data.db, &now, BATCH_LIMIT).await?;
    let mut processed = 0;
    for item in items {
        match handle_inbound(&item.activity_json, item.target_actor_id, data).await {
            Ok(()) => {
                mark_inbox_done(&data.db, item.id).await?;
                processed += 1;
            }
            Err(err) => {
                let failed_attempts = item.attempts + 1;
                let delay = inbox_retry_delay(failed_attempts);
                let retry_at = add_seconds(&now, delay.as_secs() as i64);
                let failed = mark_inbox_retry(
                    &data.db,
                    item.id,
                    failed_attempts,
                    &retry_at,
                    &err.to_string(),
                )
                .await?;
                if failed {
                    tracing::warn!(id = item.id, %err, "inbox entry failed permanently");
                }
                processed += 1;
            }
        }
    }
    Ok(processed)
}

/// Delay before the next attempt after `failed_attempts` failed attempts:
/// 1 min, 5 min, 15 min, 1 h (then `failed` after the 5th attempt).
///
/// Spec: §5.5.4 step 8
pub fn inbox_retry_delay(failed_attempts: i64) -> Duration {
    match failed_attempts {
        1 => Duration::from_secs(60),
        2 => Duration::from_secs(5 * 60),
        3 => Duration::from_secs(15 * 60),
        _ => Duration::from_secs(60 * 60),
    }
}

/// Adds `secs` to an RFC 3339 timestamp (storage format, §5.3).
fn add_seconds(rfc3339: &str, secs: i64) -> String {
    let parsed = chrono::DateTime::parse_from_rfc3339(rfc3339)
        .map(|d| d.with_timezone(&chrono::Utc))
        .unwrap_or_else(|_| chrono::Utc::now());
    (parsed + chrono::Duration::seconds(secs))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// Processes one already verified, stored incoming activity (idempotent).
/// `target_actor_id` is the club inbox's actor, the relay, or `None` (shared
/// inbox); routing uses the activity's `object` (§5.5.2).
///
/// Spec: §5.5.1 Incoming activities, §5.5.4 step 8
pub async fn handle_inbound(
    activity_json: &str,
    _target_actor_id: Option<i64>,
    data: &FedData,
) -> Result<()> {
    let value: serde_json::Value = serde_json::from_str(activity_json)
        .map_err(|err| Error::BadRequest(format!("stored activity is not JSON: {err}")))?;
    let Some(activity_type) = value.get("type").and_then(|v| v.as_str()) else {
        return Ok(()); // discard
    };
    let actor = match value.get("actor") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Object(o)) => o
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| Error::BadRequest("actor without id".to_owned()))?
            .to_owned(),
        _ => return Ok(()),
    };
    let activity_id = value
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_owned();
    match activity_type {
        "Follow" => handle_follow(&value, &actor, &activity_id, data).await,
        "Undo" => handle_undo(&value, &actor, data).await,
        "Create" => handle_create(&value, &actor, &activity_id, data).await,
        "Like" | "Announce" => {
            handle_reaction(&value, activity_type, &actor, &activity_id, data).await
        }
        "Update" => handle_update(&value, &actor, data).await,
        "Delete" => handle_delete(&value, &actor, data).await,
        _ => Ok(()), // discard: receipt was already acknowledged with 202
    }
}

/// `Follow` of an active local actor (club or relay): upsert the `follower`
/// row with the remote actor's inboxes, then enqueue `Accept{object:
/// <embedded Follow>}` as a `delivery_job` to the follower's personal
/// inbox [Spec 7.5].
///
/// Spec: §5.5.1 Follow, §5.4.5 (Accept id `{actor id}#accept-{random}`), §5.6
async fn handle_follow(
    activity: &serde_json::Value,
    actor: &str,
    activity_id: &str,
    data: &FedData,
) -> Result<()> {
    let object = match activity.get("object") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Object(o)) => o
            .get("id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_owned())
            .ok_or_else(|| Error::BadRequest("Follow without object id".to_owned()))?,
        _ => return Ok(()), // not addressed to us
    };
    let Some(local) = find_actor_by_ap_id(&data.db, &object).await? else {
        return Ok(()); // object is not a local actor
    };
    if local.status != "active" {
        return Ok(()); // only active clubs/relay accept follows
    }
    let Some(remote) = find_remote_actor(&data.db, actor).await? else {
        return Err(Error::NotFound); // actor must be cached from the receive path
    };
    upsert_follower(
        &data.db,
        local.id,
        &remote.id,
        Some(&remote.inbox),
        remote.shared_inbox.as_deref(),
        activity_id,
    )
    .await?;
    // Idempotency: a crash between enqueue and "done" must not send a second
    // Accept for the same Follow. The Accept id is derived from the Follow
    // id, so the check is a lookup on the stored `activity_id` column – no
    // LIKE on the payload.
    let accept_id = accept_id(&local.ap_id, activity_id);
    let already_sent = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM delivery_job WHERE actor_id = ? AND inbox_url = ? AND activity_id = ?",
    )
    .bind(local.id)
    .bind(&remote.inbox)
    .bind(&accept_id)
    .fetch_one(&data.db)
    .await?;
    if already_sent == 0 {
        let accept = accept_follow(&local, activity);
        let payload = serde_json::to_string(&accept)
            .map_err(|err| Error::Internal(anyhow::anyhow!("serialize Accept: {err}")))?;
        enqueue_delivery_job(&data.db, local.id, &accept_id, &remote.inbox, &payload).await?;
    }
    // Relay backfill: right after the Accept, one `Announce` per upcoming
    // public event to the new follower's personal inbox (§5.5.3 [Conv:
    // Mobilizon]) – without it a new Mobilizon instance lists nothing until
    // the next event.
    if local.kind == "relay" {
        let now = now_rfc3339();
        let events = crate::db::events::list_upcoming_public_events(&data.db, &now, -1).await?;
        let base = data.config.base_url();
        for event in events {
            let event_ap_id = format!("{base}/e/{}", event.uuid);
            let announce = announce_activity(&local, &base, &event.uuid, &event_ap_id);
            let announce_id = format!("{base}/relay/announces/{}", event.uuid);
            let payload = serde_json::to_string(&announce)
                .map_err(|err| Error::Internal(anyhow::anyhow!("serialize Announce: {err}")))?;
            enqueue_delivery_job(&data.db, local.id, &announce_id, &remote.inbox, &payload).await?;
        }
    }
    Ok(())
}

/// `Undo{Follow}`: delete the follower row – either the embedded `Follow`'s
/// `object` names the local actor, or the `object` is the original Follow
/// activity id (we stored it as `follow_activity_id`) [Spec 7.5].
///
/// Spec: §5.5.1 Undo{Follow}
async fn handle_undo(activity: &serde_json::Value, actor: &str, data: &FedData) -> Result<()> {
    match activity.get("object") {
        Some(serde_json::Value::String(undone_id)) => {
            // A bare id: a Follow or a reaction of this actor (§5.5.1).
            delete_follower_by_activity(&data.db, actor, undone_id).await?;
            crate::db::reactions::remove_by_activity(&data.db, actor, undone_id).await?;
        }
        Some(serde_json::Value::Object(undone))
            if matches!(
                undone.get("type").and_then(|v| v.as_str()),
                Some("Like" | "Announce")
            ) =>
        {
            undo_reaction(undone, actor, data).await?;
        }
        Some(serde_json::Value::Object(follow)) => {
            // Only `Undo{Follow}` removes a follower; e.g. `Undo{Block}` of a
            // club must not (§5.5.1).
            if follow.get("type").and_then(|v| v.as_str()) != Some("Follow") {
                return Ok(());
            }
            if let Some(local_ap) = follow.get("object").and_then(|v| v.as_str()) {
                if let Some(local) = find_actor_by_ap_id(&data.db, local_ap).await? {
                    delete_follower(&data.db, local.id, actor).await?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// `Create{Note}` (§5.5.1): route the Note against **all** active clubs per
/// §5.5.2, whichever inbox received it, and store one `inbox_item` per
/// matching club with sanitized content (§5.11.4). `kind` is `reply` if
/// `inReplyTo` is a live own event or note of the club, else `mention`;
/// without `Public` in `to`/`cc` (all three spellings [Conv: Mastodon]) the
/// item is `private`. Notes matching no club are discarded. Idempotent: the
/// unique `(activity_id, actor_id)` key absorbs repeated deliveries.
///
/// Spec: §5.5.1 Create{Note}, §5.5.2 Inbox routing, §5.5.4 step 8, AC-05
async fn handle_create(
    activity: &serde_json::Value,
    actor: &str,
    activity_id: &str,
    data: &FedData,
) -> Result<()> {
    use crate::db::inbox_items::{insert_inbox_item, InboxItemKind};

    let Some(note) = activity.get("object").and_then(|v| v.as_object()) else {
        return Ok(()); // no embedded object: nothing to route
    };
    if note.get("type").and_then(|v| v.as_str()) != Some("Note") {
        return Ok(()); // only Create{Note} is routed (§5.5.1)
    }
    let Some(object_id) = note
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    else {
        return Ok(());
    };
    if activity_id.is_empty() {
        return Ok(()); // the item could never be matched again
    }
    // The sender must be cached by the receive path (§5.5.4 step 5); like
    // `handle_follow`, a missing row is an inconsistency worth a retry.
    if find_remote_actor(&data.db, actor).await?.is_none() {
        return Err(Error::NotFound);
    }

    let reply_to = uri_candidates(note.get("inReplyTo"));
    let mentions = mention_hrefs(note);
    // Mastodon addresses `to`/`cc` on the Create activity and on the Note
    // object [Conv: Mastodon]; both are checked.
    let mut addressed = uri_candidates(activity.get("to"));
    addressed.extend(uri_candidates(activity.get("cc")));
    addressed.extend(uri_candidates(note.get("to")));
    addressed.extend(uri_candidates(note.get("cc")));
    let public = addressed.iter().any(|uri| is_public(uri));
    let object_json = remote_note_object_json(note, object_id, &reply_to)?;
    let base_url = data.config.base_url();

    let clubs = crate::db::actors::list_active_clubs(&data.db).await?;
    for club in clubs {
        let is_reply = reply_matches(&data.db, &base_url, &reply_to, club.id).await?;
        let is_mentioned = mentions.iter().any(|href| href == &club.ap_id);
        let is_addressed = addressed.iter().any(|uri| uri == &club.ap_id);
        if !is_reply && !is_mentioned && !is_addressed {
            continue; // does not belong to this club (§5.5.2)
        }
        let kind = if is_reply {
            InboxItemKind::Reply
        } else {
            InboxItemKind::Mention
        };
        insert_inbox_item(
            &data.db,
            &crate::db::inbox_items::NewInboxItem {
                activity_id,
                object_id,
                actor_id: club.id,
                kind,
                remote_actor_id: actor,
                object_json: &object_json,
                private: !public,
            },
        )
        .await?;
    }
    Ok(())
}

/// All URI candidates of an AS2 value: a bare string, an embedded object's
/// `id`, or an array mixing both (`to`, `cc`, `tag`, `inReplyTo` may all be
/// a string, an object or an array [Spec]).
fn uri_candidates(value: Option<&serde_json::Value>) -> Vec<String> {
    let mut out = Vec::new();
    let Some(value) = value else {
        return out;
    };
    match value {
        serde_json::Value::String(s) => out.push(s.clone()),
        serde_json::Value::Array(items) => {
            for item in items {
                match item {
                    serde_json::Value::String(s) => out.push(s.clone()),
                    serde_json::Value::Object(o) => {
                        if let Some(id) = o.get("id").and_then(|v| v.as_str()) {
                            out.push(id.to_owned());
                        }
                    }
                    _ => {}
                }
            }
        }
        serde_json::Value::Object(o) => {
            if let Some(id) = o.get("id").and_then(|v| v.as_str()) {
                out.push(id.to_owned());
            }
        }
        _ => {}
    }
    out
}

/// The `href`s of the `Mention` tags of a Note (§5.5.2) [Conv: Mastodon].
fn mention_hrefs(note: &serde_json::Map<String, serde_json::Value>) -> Vec<String> {
    let mut out = Vec::new();
    match note.get("tag") {
        Some(serde_json::Value::Object(tag)) => {
            if tag.get("type").and_then(|v| v.as_str()) == Some("Mention") {
                if let Some(href) = tag.get("href").and_then(|v| v.as_str()) {
                    out.push(href.to_owned());
                }
            }
        }
        Some(serde_json::Value::Array(tags)) => {
            for tag in tags {
                if tag.get("type").and_then(|v| v.as_str()) == Some("Mention") {
                    if let Some(href) = tag.get("href").and_then(|v| v.as_str()) {
                        out.push(href.to_owned());
                    }
                }
            }
        }
        _ => {}
    }
    out
}

/// Whether a URI is the public collection, in any of the three spellings
/// Mastodon and friends use [Conv: Mastodon].
///
/// Spec: §5.5.2 (Public in to/cc)
fn is_public(uri: &str) -> bool {
    matches!(
        uri,
        "https://www.w3.org/ns/activitystreams#Public" | "as:Public" | "Public"
    )
}

/// Whether one of the `inReplyTo` candidates is a **live** own event or
/// note of `club_id`: not deleted (a tombstone is not live) and, because
/// routing runs against active clubs only, of an active club (§5.5.2,
/// decided with issue #28).
async fn reply_matches(
    db: &sqlx::SqlitePool,
    base_url: &str,
    candidates: &[String],
    club_id: i64,
) -> Result<bool, sqlx::Error> {
    for uri in candidates {
        match crate::db::reactions::OwnObject::parse(base_url, uri) {
            Some(crate::db::reactions::OwnObject::Event(uuid)) => {
                let live = sqlx::query_scalar::<_, i64>(
                    "SELECT 1 FROM event WHERE uuid = ? AND actor_id = ? AND deleted IS NULL",
                )
                .bind(&uuid)
                .bind(club_id)
                .fetch_optional(db)
                .await?;
                if live.is_some() {
                    return Ok(true);
                }
            }
            Some(crate::db::reactions::OwnObject::Note(uuid)) => {
                let live = sqlx::query_scalar::<_, i64>(
                    "SELECT 1 FROM note WHERE uuid = ? AND actor_id = ? AND deleted IS NULL",
                )
                .bind(&uuid)
                .bind(club_id)
                .fetch_optional(db)
                .await?;
                if live.is_some() {
                    return Ok(true);
                }
            }
            None => {}
        }
    }
    Ok(false)
}

/// The stored `object_json` of an inbox item (§5.3): the remote Note reduced
/// to `id`, `url?` (only an absolute http(s) URI, §5.10.5), `content?`
/// (sanitized per §5.11.4, limited to 10 000 characters) and `inReplyTo?`.
fn remote_note_object_json(
    note: &serde_json::Map<String, serde_json::Value>,
    object_id: &str,
    reply_to: &[String],
) -> Result<String> {
    let url = match note.get("url") {
        Some(serde_json::Value::String(s)) => Some(s.as_str()),
        Some(serde_json::Value::Object(o)) => o.get("href").and_then(|v| v.as_str()),
        _ => None,
    }
    .filter(|u| {
        url::Url::parse(u)
            .map(|parsed| matches!(parsed.scheme(), "http" | "https"))
            .unwrap_or(false)
    });
    let content = note
        .get("content")
        .and_then(|v| v.as_str())
        .map(crate::domain::text::sanitize_remote_html)
        .filter(|c| !c.is_empty());
    let mut object = serde_json::json!({ "id": object_id });
    if let Some(url) = url {
        object["url"] = serde_json::Value::String(url.to_owned());
    }
    if let Some(content) = content {
        object["content"] = serde_json::Value::String(content);
    }
    if let Some(first) = reply_to.first() {
        object["inReplyTo"] = serde_json::Value::String(first.clone());
    }
    serde_json::to_string(&object)
        .map_err(|err| Error::Internal(anyhow::anyhow!("serialize object_json: {err}")))
}

/// `Like` or `Announce` of an own, not deleted event or note: insert one
/// `object_reaction` per (object, actor, kind) and recount the object's
/// counters; reactions to anything else are discarded. Clubs never
/// re-share (§5.5.1).
///
/// Spec: §5.5.1 (Like, Announce), §5.3 `object_reaction`, AC-16
async fn handle_reaction(
    activity: &serde_json::Value,
    activity_type: &str,
    actor: &str,
    activity_id: &str,
    data: &FedData,
) -> Result<()> {
    let Some(kind) = crate::db::reactions::ReactionKind::from_activity_type(activity_type) else {
        return Ok(());
    };
    let Some(object_uri) = object_id(activity) else {
        return Ok(());
    };
    if activity_id.is_empty() {
        return Ok(()); // an Undo could never match it
    }
    crate::db::reactions::add_reaction(
        &data.db,
        &data.config.base_url(),
        &object_uri,
        actor,
        kind,
        activity_id,
    )
    .await?;
    Ok(())
}

/// `Undo` of an embedded `Like`/`Announce`: by its id, or – if no reaction
/// has that id – by (object, actor, kind).
///
/// Spec: §5.5.1 (Undo{Like}, Undo{Announce}), AC-16
async fn undo_reaction(
    undone: &serde_json::Map<String, serde_json::Value>,
    actor: &str,
    data: &FedData,
) -> Result<()> {
    use crate::db::reactions::{remove_by_activity, remove_reaction, ReactionKind};
    // Only the actor's own reactions can be undone.
    let undone_actor = match undone.get("actor") {
        Some(serde_json::Value::String(s)) => Some(s.as_str()),
        Some(serde_json::Value::Object(o)) => o.get("id").and_then(|v| v.as_str()),
        _ => None,
    };
    if undone_actor.is_some_and(|a| a != actor) {
        return Ok(());
    }
    if let Some(id) = undone.get("id").and_then(|v| v.as_str()) {
        if remove_by_activity(&data.db, actor, id).await? > 0 {
            return Ok(());
        }
    }
    let kind = undone
        .get("type")
        .and_then(|v| v.as_str())
        .and_then(ReactionKind::from_activity_type);
    let object = object_id(&serde_json::Value::Object(undone.clone()));
    if let (Some(kind), Some(object)) = (kind, object) {
        remove_reaction(&data.db, actor, &object, kind).await?;
    }
    Ok(())
}

/// The `object` of an activity as an id: a string, or the `id` of an
/// embedded object.
fn object_id(activity: &serde_json::Value) -> Option<String> {
    match activity.get("object") {
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(serde_json::Value::Object(o)) => {
            o.get("id").and_then(|v| v.as_str()).map(|s| s.to_owned())
        }
        _ => None,
    }
}

/// `Update` of an actor: update `remote_actor` if known (embedded actor
/// JSON; a bare id carries nothing to update). `Update{Note}` replaces the
/// stored object of the items of the same (object id, actor) – same actor
/// only, and never a re-routing (§5.5.2).
///
/// Spec: §5.5.1 Update of an actor, §5.5.1 Update{Note}, §5.5.2
async fn handle_update(activity: &serde_json::Value, actor: &str, data: &FedData) -> Result<()> {
    let Some(object) = activity.get("object") else {
        return Ok(());
    };
    if let Ok(json) = serde_json::from_value::<RemoteActorJson>(object.clone()) {
        if json.id.as_str() == actor {
            update_remote_actor(&data.db, &json).await?;
        }
        return Ok(()); // an actor update, known or not (§5.5.1)
    }
    update_remote_note(object, actor, data).await
}

/// `Update{Note}`: replaces only the stored object (sanitized content) of
/// the items of `(object id, actor)`; an `Update` by any other actor is
/// ignored, and no new items are created.
///
/// Spec: §5.5.1 Update{Note}, §5.5.2 (decided with issue #28)
async fn update_remote_note(object: &serde_json::Value, actor: &str, data: &FedData) -> Result<()> {
    let Some(note) = object.as_object() else {
        return Ok(()); // a bare id carries nothing to update
    };
    if note.get("type").and_then(|v| v.as_str()) != Some("Note") {
        return Ok(());
    }
    let Some(object_id) = note
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    else {
        return Ok(());
    };
    let reply_to = uri_candidates(note.get("inReplyTo"));
    let object_json = remote_note_object_json(note, object_id, &reply_to)?;
    crate::db::inbox_items::update_inbox_item_object(&data.db, actor, object_id, &object_json)
        .await?;
    Ok(())
}

/// `Delete` of an actor by itself (`actor` = `object`): purge the sender's
/// follower rows, inbox items, reactions and `remote_actor` row (also done
/// by `Object::delete` on a fetched 410). A `Delete` of a Note/Tombstone
/// removes the sender's items for that object id.
///
/// Spec: §5.5.1 Delete (actor, Note/Tombstone), §5.5.4 step 6
async fn handle_delete(activity: &serde_json::Value, actor: &str, data: &FedData) -> Result<()> {
    match object_id(activity) {
        Some(object) if object == actor => {
            crate::federation::remote_actor::delete_remote_actor(&data.db, actor).await?;
        }
        Some(object) => {
            crate::db::inbox_items::delete_by_object(&data.db, actor, &object).await?;
        }
        None => {}
    }
    Ok(())
}

/// Creates `Accept{Follow}` answering a `Follow`, with the Follow embedded as
/// `object` and the id `{actor id}#accept-{hash of the Follow id}` (§5.4.5)
/// [Spec 7.5]. The id is deterministic per Follow, so the idempotency check
/// in `handle_follow` can look it up in `delivery_job.activity_id`.
///
/// Spec: §5.5 Follow → Accept, §5.4.5 Activity ids
pub fn accept_follow(local: &Actor, follow: &serde_json::Value) -> serde_json::Value {
    let follow_id = follow
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": accept_id(&local.ap_id, follow_id),
        "type": "Accept",
        "actor": local.ap_id,
        "object": follow,
        "to": [follow.get("actor").cloned().unwrap_or_default()],
    })
}

/// The `Accept` activity id: `{actor id}#accept-{first 16 hex of the
/// SHA-256 of the Follow activity id}` (§5.4.5) – unique per Follow.
///
/// Spec: §5.4.5 Activity ids
pub fn accept_id(actor_ap_id: &str, follow_activity_id: &str) -> String {
    let hash = crate::db::accounts::hex_sha256(follow_activity_id.as_bytes());
    format!("{actor_ap_id}#accept-{}", &hash[..16])
}

// ---------------------------------------------------------------------------
// Outgoing activity payloads and their delivery jobs (§5.6, §5.4.5, §5.5.3)
// ---------------------------------------------------------------------------

/// `Create{Event}`: id `{event id}#create`, actor = club, embedded full Event
/// object, `to: [Public]`, `cc: [club followers]` [Spec 7.1.1].
///
/// Spec: §5.6 Delivery (shapes), §5.4.5 Activity ids, §5.8 AC-02
pub fn create_activity(
    club: &Actor,
    event_ap_id: &str,
    object: &serde_json::Value,
) -> serde_json::Value {
    activity_json(
        format!("{event_ap_id}#create"),
        "Create",
        &club.ap_id,
        object.clone(),
        &club.ap_id,
    )
}

/// `Update{Event}`: id `{event id}#update-{sequence}`, actor = club, embedded
/// full Event object with a new `updated` [Spec 7.3].
///
/// Spec: §5.6 Delivery (shapes), §5.4.5 Activity ids, §5.8 AC-06
pub fn update_activity(
    club: &Actor,
    event_ap_id: &str,
    sequence: i64,
    object: &serde_json::Value,
) -> serde_json::Value {
    activity_json(
        format!("{event_ap_id}#update-{sequence}"),
        "Update",
        &club.ap_id,
        object.clone(),
        &club.ap_id,
    )
}

/// `Update{Group}` on a club profile change: id `{actor id}#update-{unix_ms}`
/// (milliseconds of the change, unique per change), actor = club, object =
/// the full Group as served by `/v/{slug}`, `to: [Public]`,
/// `cc: [club followers]` [Spec 7.3].
///
/// Spec: §5.4.5 Activity ids, §5.4.1 (profile changes), §5.6
pub fn update_group_activity(
    club: &Actor,
    unix_ms: u64,
    object: &serde_json::Value,
) -> serde_json::Value {
    activity_json(
        format!("{}#update-{unix_ms}", club.ap_id),
        "Update",
        &club.ap_id,
        object.clone(),
        &club.ap_id,
    )
}

/// `Delete` with a `Tombstone` object when an event is deleted [Spec 7.4]:
/// id `{event id}#delete`, object `{"type": "Tombstone", "id", "formerType":
/// "Event", "deleted"}`.
///
/// Spec: §5.6 Delivery (shapes), §5.4.5 Activity ids, §5.8 AC-13
pub fn delete_activity(club: &Actor, event_ap_id: &str, deleted: &str) -> serde_json::Value {
    delete_activity_typed(club, event_ap_id, deleted, "Event")
}

/// `Delete` with a `Tombstone` (`formerType: "Note"`) for a deleted
/// announcement, id `{note id}#delete` (§5.4.5).
///
/// Spec: §5.4.4, §5.4.5 Activity ids, §5.6 (Delete shape)
pub fn delete_note_activity(club: &Actor, note_ap_id: &str, deleted: &str) -> serde_json::Value {
    delete_activity_typed(club, note_ap_id, deleted, "Note")
}

/// Shared `Delete{Tombstone}` builder.
///
/// Spec: §5.6 (Delete with Tombstone), §5.4.5
fn delete_activity_typed(
    club: &Actor,
    object_id: &str,
    deleted: &str,
    former_type: &str,
) -> serde_json::Value {
    let tombstone = serde_json::json!({
        "type": "Tombstone",
        "id": object_id,
        "formerType": former_type,
        "deleted": deleted,
    });
    activity_json(
        format!("{object_id}#delete"),
        "Delete",
        &club.ap_id,
        tombstone,
        &club.ap_id,
    )
}

/// Adds the author of the answered post to the `cc` of an activity about a
/// reply; activities about other notes stay unchanged.
///
/// Spec: §5.4.4 (reply to an inbox item), §5.6 Delivery (recipients)
pub fn address_reply_author(
    mut activity: serde_json::Value,
    note: &crate::db::models::Note,
) -> serde_json::Value {
    if let (Some(author), Some(cc)) = (&note.reply_to_actor_id, activity["cc"].as_array_mut()) {
        cc.push(serde_json::Value::String(author.clone()));
    }
    activity
}

/// Relay `Announce{Event}` by URI: id `{base_url}/relay/announces/{uuid}`,
/// actor = relay, `object` = the event id (Mobilizon re-fetches it and checks
/// `attributedTo`), `to: [Public]`, `cc: [relay followers]` [Conv: Mobilizon].
///
/// Spec: §5.5.3 Relay, §5.4.5 Activity ids, §5.8 AC-03/AC-11
pub fn announce_activity(
    relay: &Actor,
    base_url: &str,
    event_uuid: &str,
    event_ap_id: &str,
) -> serde_json::Value {
    activity_json(
        format!("{base_url}/relay/announces/{event_uuid}"),
        "Announce",
        &relay.ap_id,
        serde_json::Value::String(event_ap_id.to_owned()),
        &relay.ap_id,
    )
}

/// Builds an activity JSON: `@context`, id, type, actor, object, `to: [Public]`,
/// `cc: [{actor}/followers]`.
///
/// Spec: §5.6 Delivery (shapes), §5.4.3 (Public in to)
fn activity_json(
    id: String,
    kind: &str,
    actor: &str,
    object: serde_json::Value,
    cc_actor: &str,
) -> serde_json::Value {
    serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": id,
        "type": kind,
        "actor": actor,
        "object": object,
        "to": [crate::federation::objects::PUBLIC],
        "cc": [format!("{cc_actor}/followers")],
    })
}

/// Enqueues one activity for the followers of all `target_actor_ids` (club
/// followers for Create; club and relay followers for Update/Delete; relay
/// followers for Announce): targets bundled by `sharedInbox` [Spec 7.1.3],
/// duplicates removed by URL across all targets, blocked domains skipped;
/// one `delivery_job` per inbox with `activity_id` and `host` filled, always
/// signed by `signing_actor` – which must be the activity's `actor`, or
/// receivers reject it. Returns the number of jobs.
///
/// Spec: §5.6 Delivery (recipients), ADR 0004
pub async fn enqueue_activity(
    data: &FedData,
    signing_actor: &Actor,
    activity: &serde_json::Value,
    target_actor_ids: &[i64],
) -> Result<usize> {
    let mut tx = crate::db::begin_write(&data.db).await?;
    let count = enqueue_activity_tx(&mut tx, signing_actor, activity, target_actor_ids).await?;
    tx.commit().await?;
    Ok(count)
}

/// [`enqueue_activity`] on a caller-supplied connection, so that the delivery
/// jobs commit or roll back together with the state change that caused them.
///
/// Spec: §5.15.5 (one transaction), §5.6 Delivery (recipients)
pub async fn enqueue_activity_tx(
    conn: &mut sqlx::SqliteConnection,
    signing_actor: &Actor,
    activity: &serde_json::Value,
    target_actor_ids: &[i64],
) -> Result<usize> {
    enqueue_activity_with_extra_tx(conn, signing_actor, activity, target_actor_ids, Vec::new())
        .await
}

/// [`enqueue_activity_tx`] with additional recipients who need not follow
/// anyone, e.g. the author of the post a reply answers. Bundling, duplicate
/// removal and domain blocks apply to them as well.
///
/// Spec: §5.6 Delivery (recipients), §5.5.2 (replying to an item)
pub async fn enqueue_activity_with_extra_tx(
    conn: &mut sqlx::SqliteConnection,
    signing_actor: &Actor,
    activity: &serde_json::Value,
    target_actor_ids: &[i64],
    extra: Vec<crate::db::queue::FollowerInbox>,
) -> Result<usize> {
    use crate::db::blocks::domain_blocked;
    use crate::db::queue::{enqueue_delivery_job, list_follower_inboxes};
    use std::collections::BTreeSet;

    let activity_id = activity["id"].as_str().unwrap_or_default().to_owned();
    let payload = serde_json::to_string(activity)
        .map_err(|err| Error::Internal(anyhow::anyhow!("serialize activity: {err}")))?;
    let mut followers = Vec::new();
    for target_actor_id in target_actor_ids {
        followers.extend(list_follower_inboxes(&mut *conn, *target_actor_id).await?);
    }
    followers.extend(extra);
    // Bundle by sharedInbox, else personal inbox; dedup by URL; skip blocked
    // and unavailable hosts (§5.6 host health).
    let mut targets: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for f in followers {
        let target = f.shared_inbox.clone().unwrap_or_else(|| f.inbox.clone());
        if let Ok(url) = url::Url::parse(&target) {
            if let Some(host) = url.host_str() {
                let host = host.to_lowercase();
                if domain_blocked(&mut *conn, &host).await?
                    || crate::db::hosts::host_unavailable(&mut *conn, &host).await?
                {
                    continue;
                }
            }
        }
        if seen.insert(target.clone()) {
            targets.push(target);
        }
    }
    let mut count = 0;
    for inbox in targets {
        enqueue_delivery_job(&mut *conn, signing_actor.id, &activity_id, &inbox, &payload).await?;
        count += 1;
    }
    Ok(count)
}

/// Finds the relay actor (for tests and the worker).
///
/// Spec: §5.4.2 Relay
pub async fn relay(data: &FedData) -> Result<Actor> {
    find_actor_by_slug(&data.db, "relay")
        .await?
        .ok_or(Error::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_delays_match_spec() {
        assert_eq!(inbox_retry_delay(1), Duration::from_secs(60));
        assert_eq!(inbox_retry_delay(2), Duration::from_secs(5 * 60));
        assert_eq!(inbox_retry_delay(3), Duration::from_secs(15 * 60));
        assert_eq!(inbox_retry_delay(4), Duration::from_secs(60 * 60));
        assert_eq!(inbox_retry_delay(5), Duration::from_secs(60 * 60));
    }

    #[test]
    fn accept_id_is_deterministic_per_follow() {
        let id = accept_id(
            "https://vereine.example/v/tv-musterdorf",
            "https://m/follows/1",
        );
        assert!(id.starts_with("https://vereine.example/v/tv-musterdorf#accept-"));
        assert_eq!(
            id,
            accept_id(
                "https://vereine.example/v/tv-musterdorf",
                "https://m/follows/1"
            )
        );
        assert_ne!(
            id,
            accept_id(
                "https://vereine.example/v/tv-musterdorf",
                "https://m/follows/2"
            )
        );
    }

    #[test]
    fn add_seconds_works() {
        assert_eq!(
            add_seconds("2026-12-14T10:00:00Z", 60),
            "2026-12-14T10:01:00Z"
        );
        assert_eq!(
            add_seconds("2026-12-14T23:59:30Z", 60),
            "2026-12-15T00:00:30Z"
        );
    }
}
