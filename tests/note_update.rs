//! Editing announcements with `Update{Note}` and the transactional domain
//! functions.
//!
//! Spec: §5.11.3, §5.15.5, §5.10.5 `NoteInput`

mod common;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use clubpub::db::models::{Actor, Note};
use clubpub::domain::error::DomainError;
use clubpub::domain::events::{create_event_tx, process_due_federation, EventInput};
use clubpub::domain::notes::{create_note, create_note_tx, delete_note, update_note};
use std::sync::atomic::Ordering;

/// An active club with one follower of its own and one relay follower, and no
/// coalescing delay.
async fn setup(app: &common::TestApp) -> Actor {
    app.state
        .federation_coalesce_secs
        .store(0, Ordering::Relaxed);
    let club_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let relay = clubpub::db::actors::find_actor_by_slug(&app.state.db, "relay")
        .await
        .unwrap()
        .unwrap();
    for (actor_id, host) in [(club_id, "club.example"), (relay.id, "relay.example")] {
        clubpub::db::queue::upsert_follower(
            &app.state.db,
            actor_id,
            &format!("https://{host}/users/a"),
            Some(&format!("https://{host}/inbox")),
            None,
            &format!("https://{host}/follows/1"),
        )
        .await
        .unwrap();
    }
    clubpub::db::actors::find_actor_by_id(&app.state.db, club_id)
        .await
        .unwrap()
        .unwrap()
}

async fn count(app: &common::TestApp, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}

/// `(activity_id, inbox_url, payload)` of all `Update` jobs, oldest first.
async fn updates(app: &common::TestApp) -> Vec<(String, String, String)> {
    sqlx::query_as(
        "SELECT activity_id, inbox_url, payload FROM delivery_job
         WHERE activity_id LIKE '%#update-%' ORDER BY id",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap()
}

async fn due(app: &common::TestApp) {
    process_due_federation(&app.federation.to_request_data())
        .await
        .unwrap();
}

/// Spec: §5.15.5 – state change and delivery jobs commit or roll back together.
#[tokio::test]
async fn transactional_create_rolls_back_and_commits_as_one() {
    let app = common::app().await;
    let club = setup(&app).await;
    let data = app.federation.to_request_data();
    let input = EventInput {
        name: Some("Sommerfest".to_owned()),
        start_local: Some("2099-06-12T15:00".to_owned()),
        ..Default::default()
    };
    for commit in [false, true] {
        let mut tx = clubpub::db::begin_write(&app.state.db).await.unwrap();
        create_event_tx(&mut tx, &data, &club, &input)
            .await
            .unwrap();
        create_note_tx(&mut tx, &data, &club, "Hallo")
            .await
            .unwrap();
        if commit {
            tx.commit().await.unwrap();
        } else {
            tx.rollback().await.unwrap();
        }
        let n = i64::from(commit);
        assert_eq!(count(&app, "SELECT COUNT(*) FROM event").await, n);
        assert_eq!(count(&app, "SELECT COUNT(*) FROM note").await, n);
        // Create{Event}, relay Announce and Create{Note}.
        assert_eq!(
            count(&app, "SELECT COUNT(*) FROM delivery_job").await,
            3 * n
        );
    }
}

/// Spec: §5.11.3 (edit announcement), §5.6 (club followers only)
#[tokio::test]
async fn note_edits_coalesce_to_one_update_for_club_followers() {
    let app = common::app().await;
    let club = setup(&app).await;
    let data = app.federation.to_request_data();
    let note = create_note(&data, &club, "eins").await.unwrap();

    let same = update_note(&data, &club, &note.uuid, Some("eins"))
        .await
        .unwrap();
    assert_eq!((same.sequence, same.updated), (0, None));
    let first = update_note(&data, &club, &note.uuid, Some("zwei"))
        .await
        .unwrap();
    let second = update_note(&data, &club, &note.uuid, Some("drei"))
        .await
        .unwrap();
    assert_eq!((first.sequence, second.sequence), (1, 2));
    assert!(second.updated > first.updated, "strictly increasing");

    due(&app).await;
    due(&app).await;
    let sent = updates(&app).await;
    assert_eq!(sent.len(), 1, "one Update, none to the relay follower");
    let (activity_id, inbox, payload) = &sent[0];
    assert!(activity_id.ends_with(&format!("/n/{}#update-2", note.uuid)));
    assert_eq!(inbox, "https://club.example/inbox");
    let activity: serde_json::Value = serde_json::from_str(payload).unwrap();
    assert_eq!(activity["type"], "Update");
    assert_eq!(activity["object"]["type"], "Note");
    assert_eq!(activity["object"]["updated"], second.updated.unwrap());
    assert!(activity["object"]["content"]
        .as_str()
        .unwrap()
        .contains("drei"));
}

/// Spec: §5.11.3 (at most 10 updates per hour, then the next free slot)
#[tokio::test]
async fn note_updates_are_capped_per_hour() {
    let app = common::app().await;
    let club = setup(&app).await;
    let data = app.federation.to_request_data();
    let note = create_note(&data, &club, "0").await.unwrap();
    for i in 1..=11 {
        update_note(&data, &club, &note.uuid, Some(&i.to_string()))
            .await
            .unwrap();
        due(&app).await;
    }
    assert_eq!(updates(&app).await.len(), 10);
    let stored: Note = sqlx::query_as("SELECT * FROM note WHERE uuid = ?")
        .bind(&note.uuid)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let slot = stored.federate_after.expect("moved to the next free slot");
    let in_half_an_hour = (chrono::Utc::now() + chrono::Duration::minutes(30))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    assert!(slot > in_half_an_hour, "{slot}");
}

/// Spec: §5.11.3 – deleting cancels the pending `Update{Note}`.
#[tokio::test]
async fn deleting_a_note_cancels_the_pending_update() {
    let app = common::app().await;
    let club = setup(&app).await;
    let data = app.federation.to_request_data();
    let note = create_note(&data, &club, "eins").await.unwrap();
    update_note(&data, &club, &note.uuid, Some("zwei"))
        .await
        .unwrap();
    delete_note(&data, &club, &note.uuid).await.unwrap();
    due(&app).await;
    assert!(updates(&app).await.is_empty());
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM note WHERE federate_after IS NOT NULL"
        )
        .await,
        0
    );
    let err = update_note(&data, &club, &note.uuid, Some("drei"))
        .await
        .unwrap_err();
    assert!(matches!(err, DomainError::Gone), "{err}");
}

/// Spec: §5.10.3, §5.10.5, §5.10.6 – `PATCH /api/v1/me/notes/{uuid}`.
#[tokio::test]
async fn patch_note_checks_session_csrf_owner_and_state() {
    let app = common::app().await;
    let club = setup(&app).await;
    let other = app.insert_club("sv-anders", "SV Anders", "active").await;
    let mut cookies = Vec::new();
    for (actor_id, email) in [
        (club.id, "a@musterdorf.example"),
        (other, "b@anders.example"),
    ] {
        app.insert_account(Some(actor_id), email, "s3cure!Enough#2027", false)
            .await;
        let login = app.login(email, "s3cure!Enough#2027").await;
        cookies.push(common::TestApp::session_cookie(&login).unwrap());
    }
    let data = app.federation.to_request_data();
    let note = create_note(&data, &club, "eins").await.unwrap();
    let uri = format!("/api/v1/me/notes/{}", note.uuid);
    let patch = |cookie: usize, body: serde_json::Value| {
        app.authed_json(Method::PATCH, &uri, &cookies[cookie], body)
    };
    let request = || Request::patch(uri.as_str()).header(header::CONTENT_TYPE, "application/json");

    let anonymous = request()
        .header(header::ORIGIN, app.state.config.web_base_url())
        .body(Body::from(r#"{"content":"x"}"#))
        .unwrap();
    assert_eq!(
        app.request(anonymous).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let cross_site = request()
        .header(header::ORIGIN, "https://evil.example")
        .header(header::COOKIE, format!("__Host-session={}", cookies[0]))
        .body(Body::from(r#"{"content":"x"}"#))
        .unwrap();
    assert_eq!(
        app.request(cross_site).await.status(),
        StatusCode::FORBIDDEN
    );
    let foreign = patch(1, serde_json::json!({"content": "x"})).await;
    assert_eq!(foreign.status(), StatusCode::NOT_FOUND);
    let empty = patch(0, serde_json::json!({"content": ""})).await;
    assert_eq!(empty.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let unchanged = patch(0, serde_json::json!({})).await;
    assert_eq!(unchanged.status(), StatusCode::OK);
    assert_eq!(common::body_json(unchanged).await["sequence"], 0);
    let edited = patch(0, serde_json::json!({"content": "zwei"})).await;
    assert_eq!(edited.status(), StatusCode::OK);
    let body = common::body_json(edited).await;
    assert_eq!(body["content"], "zwei");
    assert_eq!(body["sequence"], 1);
    assert!(body["updated"].is_string(), "{body}");

    delete_note(&data, &club, &note.uuid).await.unwrap();
    let gone = patch(0, serde_json::json!({"content": "drei"})).await;
    assert_eq!(gone.status(), StatusCode::GONE);
}
