//! Tests for the draft import and the transactional publisher (F-11, slice
//! B): creation exactly once, rollback, no-op repeats, updates, clearing,
//! kind changes, deleted objects, the automatic blockers, cross-source
//! identity and club isolation.
//!
//! Spec: §5.15.3, §5.15.4, §5.15.5; AC-33/34/35 are enabled in later slices.

mod common;

use chrono::Utc;
use clubpub::db::feed_import::{
    activate_source, get_item, get_source, insert_source, update_item, FeedSource, ItemReview,
    SourceConfig, Upsert,
};
use clubpub::db::models::Actor;
use clubpub::federation::FedData;
use clubpub::feed_import::{
    import_item, publish_item, EventDraft, IdentityKind, ImportMode, NormalizedItem, NoteDraft,
    PublishError, PublishMode, PublishOutcome, StoredDraft,
};
use sqlx::SqlitePool;

const EVENT_MAPPING: &str = r#"{"version":1,"event":{"start":[{"field":"published"}]}}"#;
const EVENT_LOCATION_MAPPING: &str =
    r#"{"version":1,"event":{"start":[{"field":"published"}],"location_name":[{"field":"text"}]}}"#;
const MINIMAL_MAPPING: &str = r#"{"version":1}"#;

/// An RFC 3339 timestamp `days` from now (feed times must be resolvable).
fn in_days(days: i64) -> String {
    (Utc::now() + chrono::Duration::days(days))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// A normalized item with a strong `id:` identity.
fn item(
    guid: &str,
    title: &str,
    text: &str,
    published: Option<String>,
    base_hash: &str,
) -> NormalizedItem {
    NormalizedItem {
        external_id: guid.to_owned(),
        identity_key: format!("id:{guid}"),
        identity_kind: IdentityKind::Id,
        identity_strong: true,
        original_link: None,
        link: None,
        title: title.to_owned(),
        text: text.to_owned(),
        text_overflow: false,
        published,
        updated: None,
        categories: Vec::new(),
        extensions: Vec::new(),
        base_hash: base_hash.to_owned(),
        issues: Vec::new(),
    }
}

struct Ctx {
    app: common::TestApp,
    data: FedData,
    club: Actor,
}

async fn setup(slug: &str) -> Ctx {
    let app = common::app().await;
    let club_id = app.insert_club(slug, "TV Musterdorf", "active").await;
    let data = app.federation.to_request_data();
    let club = clubpub::db::actors::find_actor_by_id(&app.state.db, club_id)
        .await
        .expect("club")
        .expect("club row");
    Ctx { app, data, club }
}

fn config<'a>(
    default_kind: &'a str,
    publish_policy: &'a str,
    mapping_json: &'a str,
) -> SourceConfig<'a> {
    SourceConfig {
        url: "https://example.org/feed",
        default_kind,
        publish_policy,
        mapping_json,
        mapping_version: 1,
        poll_interval_seconds: 900,
        ai_assistance: false,
        ai_notice_version: None,
        terms_version: "t1",
    }
}

/// A source of the club; `automatic` sources are activated (a poll may
/// publish only from an active source, §5.15.4).
async fn make_source(
    ctx: &Ctx,
    default_kind: &str,
    publish_policy: &str,
    mapping: &str,
) -> FeedSource {
    let db = &ctx.app.state.db;
    let src = insert_source(
        db,
        ctx.club.id,
        &config(default_kind, publish_policy, mapping),
        10,
    )
    .await
    .expect("insert source")
    .expect("source");
    if publish_policy == "automatic" {
        let mut conn = db.acquire().await.expect("conn");
        activate_source(&mut conn, ctx.club.id, &src.id, "2026-01-01T00:00:00Z")
            .await
            .expect("activate");
    }
    get_source(db, ctx.club.id, &src.id)
        .await
        .expect("source")
        .expect("source row")
}

async fn count(db: &SqlitePool, table: &str) -> i64 {
    let sql = format!("SELECT COUNT(*) FROM {table}");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(db)
        .await
        .expect("count")
}

fn created_id(upsert: &Upsert) -> String {
    match upsert {
        Upsert::Created(id) => id.clone(),
        other => panic!("expected Created, got {other:?}"),
    }
}

/// Event and note are created exactly once; a repeated run is a no-op.
#[tokio::test]
async fn event_and_note_are_created_exactly_once() {
    let ctx = setup("tv-musterdorf").await;
    let db = &ctx.app.state.db;
    // A follower, so publication writes delivery jobs (§5.6).
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, shared_inbox, follow_activity_id)
         VALUES (?, 'https://remote.example/users/alice', 'https://remote.example/inbox', NULL, 'f1')",
    )
    .bind(ctx.club.id)
    .execute(db)
    .await
    .expect("follower");

    let src = make_source(&ctx, "event", "automatic", EVENT_MAPPING).await;
    let it = item(
        "e1",
        "Sommerfest",
        "Kaffee und Kuchen",
        Some(in_days(30)),
        "h1",
    );
    let out = import_item(&ctx.data, &src, &it, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    let item_id = created_id(&out.upsert);
    let Some(PublishOutcome::Created {
        object_type: "event",
        object_uuid,
    }) = out.publish
    else {
        panic!("expected automatic creation, got {:?}", out.publish);
    };
    let events: Vec<clubpub::db::models::Event> = sqlx::query_as("SELECT * FROM event")
        .fetch_all(db)
        .await
        .expect("events");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].uuid, object_uuid);
    assert_eq!(events[0].name, "Sommerfest");
    let jobs_after_create = count(db, "delivery_job").await;
    assert!(jobs_after_create >= 1, "Create Event delivery job");
    let stored = get_item(db, ctx.club.id, &item_id)
        .await
        .expect("item")
        .expect("row");
    assert_eq!(stored.status, "published");
    assert_eq!(stored.object_uuid.as_deref(), Some(object_uuid.as_str()));

    // A repeated run is a no-op: same identity and content hash.
    let out = import_item(&ctx.data, &src, &it, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    assert_eq!(out.upsert, Upsert::Unchanged(item_id.clone()));
    assert!(out.publish.is_none(), "no second publication");
    assert_eq!(count(db, "event").await, 1);
    assert_eq!(count(db, "delivery_job").await, jobs_after_create);
    let events: Vec<clubpub::db::models::Event> = sqlx::query_as("SELECT * FROM event")
        .fetch_all(db)
        .await
        .expect("events");
    assert_eq!(events[0].sequence, 0, "no update on a no-op");

    // A note source publishes a note exactly once, too.
    let notes_src = make_source(&ctx, "note", "automatic", MINIMAL_MAPPING).await;
    let note_item = item("n1", "Neuigkeit", "Der Verein lebt", None, "h1");
    let out = import_item(
        &ctx.data,
        &notes_src,
        &note_item,
        Utc::now(),
        ImportMode::Poll,
    )
    .await
    .expect("import");
    assert!(matches!(
        out.publish,
        Some(PublishOutcome::Created {
            object_type: "note",
            ..
        })
    ));
    assert_eq!(count(db, "note").await, 1);
    let out = import_item(
        &ctx.data,
        &notes_src,
        &note_item,
        Utc::now(),
        ImportMode::Poll,
    )
    .await
    .expect("import");
    assert!(out.publish.is_none());
    assert_eq!(count(db, "note").await, 1);
}

/// A rolled-back publication leaves no event, no note and no delivery job.
#[tokio::test]
async fn rollback_leaves_no_event_no_note_no_delivery_job() {
    let ctx = setup("tv-musterdorf").await;
    let db = &ctx.app.state.db;
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, shared_inbox, follow_activity_id)
         VALUES (?, 'https://remote.example/users/alice', 'https://remote.example/inbox', NULL, 'f1')",
    )
    .bind(ctx.club.id)
    .execute(db)
    .await
    .expect("follower");

    let src = make_source(&ctx, "event", "automatic", EVENT_MAPPING).await;
    let it = item(
        "e1",
        "Sommerfest",
        "Kaffee und Kuchen",
        Some(in_days(30)),
        "h1",
    );
    // Preview: the draft is stored, nothing is published (§5.15.3).
    let out = import_item(&ctx.data, &src, &it, Utc::now(), ImportMode::Preview)
        .await
        .expect("import");
    let item_id = created_id(&out.upsert);
    assert!(out.publish.is_none(), "a preview never publishes");

    let mut tx = clubpub::db::begin_write(db).await.expect("tx");
    let outcome = publish_item(&mut tx, &ctx.data, &ctx.club, &item_id, PublishMode::Manual)
        .await
        .expect("publish");
    assert!(matches!(outcome, PublishOutcome::Created { .. }));
    tx.rollback().await.expect("rollback");

    assert_eq!(count(db, "event").await, 0, "no event after rollback");
    assert_eq!(count(db, "note").await, 0, "no note after rollback");
    assert_eq!(
        count(db, "delivery_job").await,
        0,
        "no delivery job after rollback"
    );
    let stored = get_item(db, ctx.club.id, &item_id)
        .await
        .expect("item")
        .expect("row");
    assert_eq!(stored.status, "pending");
    assert!(stored.object_uuid.is_none());
}

/// An update keeps the UUID and raises the sequence (§5.11.3).
#[tokio::test]
async fn update_keeps_the_uuid_and_raises_the_sequence() {
    let ctx = setup("tv-musterdorf").await;
    let db = &ctx.app.state.db;
    let src = make_source(&ctx, "event", "automatic", EVENT_MAPPING).await;
    let v1 = item(
        "e1",
        "Sommerfest",
        "Kaffee und Kuchen",
        Some(in_days(30)),
        "h1",
    );
    let out = import_item(&ctx.data, &src, &v1, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    let item_id = created_id(&out.upsert);
    let Some(PublishOutcome::Created { object_uuid, .. }) = out.publish else {
        panic!("expected creation");
    };

    let v2 = item(
        "e1",
        "Sommerfest",
        "Kaffee, Kuchen und Musik",
        Some(in_days(30)),
        "h2",
    );
    let out = import_item(&ctx.data, &src, &v2, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    assert!(matches!(
        out.upsert,
        Upsert::Updated {
            published: true,
            ref previous_status,
            ..
        } if previous_status == "published"
    ));
    let Some(PublishOutcome::Updated {
        object_type: "event",
        object_uuid: updated_uuid,
    }) = out.publish
    else {
        panic!("expected automatic update, got {:?}", out.publish);
    };
    assert_eq!(updated_uuid, object_uuid, "the UUID is kept");
    let events: Vec<clubpub::db::models::Event> = sqlx::query_as("SELECT * FROM event")
        .fetch_all(db)
        .await
        .expect("events");
    assert_eq!(events.len(), 1, "never a second object");
    assert_eq!(events[0].uuid, object_uuid);
    assert_eq!(events[0].sequence, 1, "sequence raised (§5.11.3)");
    assert_eq!(events[0].content, "Kaffee, Kuchen und Musik");
    let stored = get_item(db, ctx.club.id, &item_id)
        .await
        .expect("item")
        .expect("row");
    assert_eq!(stored.status, "published");
}

/// A field that disappeared from the feed is cleared, not kept (§5.15.5).
#[tokio::test]
async fn removed_fields_are_cleared_on_update() {
    let ctx = setup("tv-musterdorf").await;
    let db = &ctx.app.state.db;
    let src = make_source(&ctx, "event", "automatic", EVENT_LOCATION_MAPPING).await;
    let v1 = item("e1", "Sommerfest", "Bring cake", Some(in_days(30)), "h1");
    let out = import_item(&ctx.data, &src, &v1, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    let Some(PublishOutcome::Created { object_uuid, .. }) = out.publish else {
        panic!("expected creation");
    };
    let events: Vec<clubpub::db::models::Event> = sqlx::query_as("SELECT * FROM event")
        .fetch_all(db)
        .await
        .expect("events");
    assert_eq!(events[0].content, "Bring cake");
    assert_eq!(events[0].location_name.as_deref(), Some("Bring cake"));

    // The feed item loses its text: description and location_name go away.
    let v2 = item("e1", "Sommerfest", "", Some(in_days(30)), "h2");
    let out = import_item(&ctx.data, &src, &v2, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    assert!(
        matches!(out.publish, Some(PublishOutcome::Updated { .. })),
        "{:?}",
        out.publish
    );
    let events: Vec<clubpub::db::models::Event> = sqlx::query_as("SELECT * FROM event")
        .fetch_all(db)
        .await
        .expect("events");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].uuid, object_uuid);
    assert_eq!(events[0].content, "", "description cleared");
    assert_eq!(events[0].location_name, None, "location_name cleared");
    assert_eq!(events[0].sequence, 1);
}

/// A reviewed kind that differs from the published object type is refused
/// with `invalid_state` (§5.15.5).
#[tokio::test]
async fn kind_change_is_refused() {
    let ctx = setup("tv-musterdorf").await;
    let db = &ctx.app.state.db;
    let src = make_source(&ctx, "event", "automatic", EVENT_MAPPING).await;
    let v1 = item(
        "e1",
        "Sommerfest",
        "Kaffee und Kuchen",
        Some(in_days(30)),
        "h1",
    );
    let out = import_item(&ctx.data, &src, &v1, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    let item_id = created_id(&out.upsert);
    assert!(matches!(out.publish, Some(PublishOutcome::Created { .. })));

    // The owner decides the item is a note (manual review, §5.15.3).
    let stored = get_item(db, ctx.club.id, &item_id)
        .await
        .expect("item")
        .expect("row");
    let payload = StoredDraft {
        note: Some(NoteDraft {
            content: "Eine Neuigkeit".to_owned(),
        }),
        ..StoredDraft::default()
    };
    let payload_json = serde_json::to_string(&payload).expect("json");
    let review = ItemReview {
        content_hash: &stored.content_hash,
        reviewed_kind: Some("note"),
        classification_source: "manual",
        payload_json: &payload_json,
        validation_json: "[]",
        status: "approved",
        ignore_reason: None,
    };
    let mut conn = db.acquire().await.expect("conn");
    assert!(update_item(&mut conn, ctx.club.id, &item_id, &review)
        .await
        .expect("review"));
    drop(conn);

    let mut tx = clubpub::db::begin_write(db).await.expect("tx");
    let err = publish_item(&mut tx, &ctx.data, &ctx.club, &item_id, PublishMode::Manual)
        .await
        .expect_err("kind change must be refused");
    assert!(matches!(err, PublishError::InvalidState));
    tx.rollback().await.expect("rollback");
    assert_eq!(count(db, "note").await, 0, "no note created");
    assert_eq!(count(db, "event").await, 1, "the event is untouched");
}

/// A deleted object is never recreated, even while the feed lists the item
/// (§5.15.5).
#[tokio::test]
async fn deleted_object_is_not_recreated() {
    let ctx = setup("tv-musterdorf").await;
    let db = &ctx.app.state.db;
    let src = make_source(&ctx, "event", "automatic", EVENT_MAPPING).await;
    let v1 = item(
        "e1",
        "Sommerfest",
        "Kaffee und Kuchen",
        Some(in_days(30)),
        "h1",
    );
    let out = import_item(&ctx.data, &src, &v1, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    let item_id = created_id(&out.upsert);
    let Some(PublishOutcome::Created { object_uuid, .. }) = out.publish else {
        panic!("expected creation");
    };

    // The owner deletes the event in ClubPub.
    sqlx::query("UPDATE event SET deleted = ? WHERE uuid = ?")
        .bind(in_days(0))
        .bind(&object_uuid)
        .execute(db)
        .await
        .expect("delete");

    // The feed still lists the item, with a changed hash.
    let v2 = item("e1", "Sommerfest", "Neuer Text", Some(in_days(30)), "h2");
    let out = import_item(&ctx.data, &src, &v2, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    assert_eq!(out.publish, Some(PublishOutcome::IgnoredObjectDeleted));
    let stored = get_item(db, ctx.club.id, &item_id)
        .await
        .expect("item")
        .expect("row");
    assert_eq!(stored.status, "ignored");
    assert_eq!(stored.ignore_reason.as_deref(), Some("object_deleted"));
    assert_eq!(count(db, "event").await, 1, "no new event");

    // Further feed changes never recreate it either.
    let v3 = item("e1", "Sommerfest", "Noch ein Text", Some(in_days(30)), "h3");
    let out = import_item(&ctx.data, &src, &v3, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    assert!(out.publish.is_none(), "ignored items never publish again");
    assert_eq!(count(db, "event").await, 1);
    let stored = get_item(db, ctx.club.id, &item_id)
        .await
        .expect("item")
        .expect("row");
    assert_eq!(stored.status, "ignored");
}

/// Every automatic blocker keeps the item in review (§5.15.3, AC-35).
/// `AiContribution` is unreachable in this slice: no AI provider exists and
/// the import always passes `ai_contributed: false` (§5.15.8, AC-37 ignored).
#[tokio::test]
async fn automatic_blockers_keep_the_item_in_review() {
    let ctx = setup("tv-musterdorf").await;
    let db = &ctx.app.state.db;

    // UnknownKind: default_kind review, no rule matches.
    let src = make_source(&ctx, "review", "automatic", MINIMAL_MAPPING).await;
    let it = item("k1", "Irgendein Titel", "Text", Some(in_days(30)), "h1");
    let out = import_item(&ctx.data, &src, &it, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    assert!(out.publish.is_none());
    let id = created_id(&out.upsert);
    assert_eq!(
        get_item(db, ctx.club.id, &id)
            .await
            .expect("item")
            .expect("row")
            .status,
        "pending"
    );

    // WeakIdentity: no guid and no link.
    let src = make_source(&ctx, "note", "automatic", MINIMAL_MAPPING).await;
    let mut weak = item("w1", "Ohne Guid", "Text", None, "h1");
    weak.identity_key = "weak:abc".to_owned();
    weak.external_id = "weak:abc".to_owned();
    weak.identity_kind = IdentityKind::Weak;
    weak.identity_strong = false;
    let out = import_item(&ctx.data, &src, &weak, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    assert!(out.publish.is_none());
    let id = created_id(&out.upsert);
    assert_eq!(
        get_item(db, ctx.club.id, &id)
            .await
            .expect("item")
            .expect("row")
            .status,
        "pending"
    );

    // Invalid: the event starts in the past.
    let src = make_source(&ctx, "event", "automatic", EVENT_MAPPING).await;
    let past = item("p1", "Vergangenes Fest", "Text", Some(in_days(-30)), "h1");
    let out = import_item(&ctx.data, &src, &past, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    assert!(out.publish.is_none());
    let id = created_id(&out.upsert);
    let stored = get_item(db, ctx.club.id, &id)
        .await
        .expect("item")
        .expect("row");
    assert_eq!(stored.status, "pending");
    assert!(stored.validation_json.contains("start_in_past"));

    // Conflict: two start selectors yield different values.
    let conflict_mapping =
        r#"{"version":1,"event":{"start":[{"field":"published"},{"field":"updated"}]}}"#;
    let src = make_source(&ctx, "event", "automatic", conflict_mapping).await;
    let mut conflicting = item("c1", "Konflikt", "Text", Some(in_days(30)), "h1");
    conflicting.updated = Some(in_days(31));
    let out = import_item(&ctx.data, &src, &conflicting, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    assert!(out.publish.is_none());
    let id = created_id(&out.upsert);
    let stored = get_item(db, ctx.club.id, &id)
        .await
        .expect("item")
        .expect("row");
    assert_eq!(stored.status, "pending");
    assert!(stored.validation_json.contains("conflicting_values"));

    // StatusChange on create: a cancelled item never creates an event.
    let status_mapping = r#"{"version":1,"event":{"start":[{"field":"published"}],"status":{"from":[{"field":"text"}],"cancelled":["abgesagt"]}}}"#;
    let src = make_source(&ctx, "event", "automatic", status_mapping).await;
    let cancelled = item("s1", "Abgesagtes Fest", "Abgesagt", Some(in_days(30)), "h1");
    let out = import_item(&ctx.data, &src, &cancelled, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    assert!(out.publish.is_none(), "cancelled items never create");
    let id = created_id(&out.upsert);
    assert_eq!(
        get_item(db, ctx.club.id, &id)
            .await
            .expect("item")
            .expect("row")
            .status,
        "pending"
    );

    assert_eq!(count(db, "event").await, 0, "nothing was published");
    assert_eq!(count(db, "note").await, 0, "nothing was published");
}

/// The same strong identity in two sources publishes once (§5.15.4).
#[tokio::test]
async fn same_strong_identity_in_two_sources_publishes_once() {
    let ctx = setup("tv-musterdorf").await;
    let db = &ctx.app.state.db;
    let s1 = make_source(&ctx, "note", "automatic", MINIMAL_MAPPING).await;
    let s2 = make_source(&ctx, "note", "automatic", MINIMAL_MAPPING).await;
    let it = item("shared-1", "Neuigkeit", "Der Verein lebt", None, "h1");

    let out = import_item(&ctx.data, &s1, &it, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    let first_id = created_id(&out.upsert);
    assert!(matches!(out.publish, Some(PublishOutcome::Created { .. })));

    let out = import_item(&ctx.data, &s2, &it, Utc::now(), ImportMode::Poll)
        .await
        .expect("import");
    assert_eq!(out.upsert, Upsert::Duplicate(first_id));
    assert!(
        out.publish.is_none(),
        "no second object from the other source"
    );
    assert_eq!(count(db, "note").await, 1);
}

/// One club cannot reach another club's items (§5.10.6, §5.15.6).
#[tokio::test]
async fn one_club_cannot_reach_another_clubs_items() {
    let app = common::app().await;
    let db = &app.state.db;
    let a_id = app.insert_club("club-a", "Club A", "active").await;
    let b_id = app.insert_club("club-b", "Club B", "active").await;
    let data = app.federation.to_request_data();
    let club_a = clubpub::db::actors::find_actor_by_id(db, a_id)
        .await
        .expect("club")
        .expect("row");
    let club_b = clubpub::db::actors::find_actor_by_id(db, b_id)
        .await
        .expect("club")
        .expect("row");

    let src = insert_source(db, a_id, &config("event", "review", EVENT_MAPPING), 10)
        .await
        .expect("source")
        .expect("row");
    let it = item(
        "e1",
        "Sommerfest",
        "Kaffee und Kuchen",
        Some(in_days(30)),
        "h1",
    );
    let out = import_item(&data, &src, &it, Utc::now(), ImportMode::Preview)
        .await
        .expect("import");
    let item_id = created_id(&out.upsert);

    // Club B cannot read the item …
    assert!(get_item(db, b_id, &item_id).await.expect("item").is_none());
    // … and cannot publish it.
    let mut tx = clubpub::db::begin_write(db).await.expect("tx");
    let err = publish_item(&mut tx, &data, &club_b, &item_id, PublishMode::Manual)
        .await
        .expect_err("isolation");
    assert!(matches!(err, PublishError::NotFound));
    tx.rollback().await.expect("rollback");
    assert_eq!(count(db, "event").await, 0);

    // Club A can publish its own item.
    let mut tx = clubpub::db::begin_write(db).await.expect("tx");
    let outcome = publish_item(&mut tx, &data, &club_a, &item_id, PublishMode::Manual)
        .await
        .expect("publish");
    assert!(matches!(outcome, PublishOutcome::Created { .. }));
    tx.commit().await.expect("commit");
    assert_eq!(count(db, "event").await, 1);
}

/// The stored draft round-trips through `payload_json`; an unreadable value
/// is an error, never a panic (§5.15.5).
#[tokio::test]
async fn stored_draft_round_trip_and_unreadable_values() {
    let draft = StoredDraft {
        event: Some(EventDraft {
            name: Some("Sommerfest".to_owned()),
            category: Some("sports".to_owned()),
            ..EventDraft::default()
        }),
        note: None,
        source_status: None,
        warnings: Vec::new(),
    };
    let json = serde_json::to_string(&draft).expect("json");
    let read = StoredDraft::from_json(&json).expect("read");
    assert_eq!(read, draft);
    assert_eq!(
        read.event.and_then(|e| e.category).as_deref(),
        Some("sports"),
        "the owner's category survives storage"
    );
    assert!(StoredDraft::from_json("not json").is_err());
    assert!(StoredDraft::from_json(r#"{"unknown":1}"#).is_err());
}
