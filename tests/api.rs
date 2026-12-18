//! Integration tests for the public API endpoints of spec §5.10.3
//! (`/api/v1/instance`, `/categories`, `/clubs…`, `/events…`, `/notes…`),
//! the §5.10.6 error JSON and the §5.10.1 paging.

mod common;

use axum::http::StatusCode;
use common::DOMAIN;

/// `GET /api/v1/instance` – metadata incl. language, declaration from the
/// locale, `registration_open` from `[instance]` (§5.10.5).
///
/// Spec: §5.10.3, §5.10.5, §4.1
#[tokio::test]
async fn instance_endpoint() {
    let app = common::app().await;
    let response = app.get("/api/v1/instance").await;
    assert_eq!(response.status(), StatusCode::OK);
    let doc = common::body_json(response).await;
    assert_eq!(doc["name"], "Vereine im Saarland"); // explicit test config
    assert_eq!(doc["domain"], DOMAIN);
    assert_eq!(doc["language"], "de");
    assert_eq!(doc["timezone"], "Europe/Berlin");
    assert_eq!(doc["region"], "Saarland");
    assert_eq!(doc["bbox"][0], 6.35);
    assert_eq!(
        doc["registration_open"], true,
        "registration is built (#26); the value follows [instance] (§5.10.5)"
    );
    assert_eq!(doc["smtp_enabled"], false);
    assert!(doc["declaration"]["version"].as_str().unwrap().len() == 12);
    assert!(doc["declaration"]["text"]
        .as_str()
        .unwrap()
        .contains("Verein"));
}

/// Neutral config: language en, no region/bbox, UTC.
///
/// Spec: §5.14, §5.10.3
#[tokio::test]
async fn instance_endpoint_neutral_config() {
    let dir = tempfile::tempdir().unwrap();
    let app = common::app_with_config(common::neutral_config(dir.path())).await;
    let doc = common::body_json(app.get("/api/v1/instance").await).await;
    assert_eq!(doc["name"], "ClubPub");
    assert_eq!(doc["language"], "en");
    assert_eq!(doc["timezone"], "UTC");
    assert!(doc.get("region").is_none());
    assert!(doc.get("bbox").is_none());
    assert!(doc["declaration"]["text"]
        .as_str()
        .unwrap()
        .contains("club"));
}

/// `GET /api/v1/categories` – the §5.9.6 rows with labels in the instance
/// language.
///
/// Spec: §5.10.3, §5.9.6
#[tokio::test]
async fn categories_endpoint_labels_in_instance_language() {
    let app = common::app().await;
    let doc = common::body_json(app.get("/api/v1/categories").await).await;
    let cats = doc.as_array().unwrap();
    assert_eq!(cats.len(), 13);
    let sports = cats.iter().find(|c| c["slug"] == "sports").unwrap();
    assert_eq!(sports["label"], "Sport", "de label (test config)");
    assert_eq!(sports["mobilizon_id"], "SPORTS");

    let dir = tempfile::tempdir().unwrap();
    let app = common::app_with_config(common::neutral_config(dir.path())).await;
    let doc = common::body_json(app.get("/api/v1/categories").await).await;
    let sports = doc
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["slug"] == "sports")
        .unwrap();
    assert_eq!(sports["label"], "Sports", "en label (neutral config)");
}

/// `GET /api/v1/clubs` and `/clubs/{slug}` – only active clubs, paging,
/// filters; `ClubPublic` payload.
///
/// Spec: §5.10.3, §5.10.5, §5.9.1, §5.9.2
#[tokio::test]
async fn clubs_endpoints() {
    let app = common::app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    app.insert_club("chor", "Chor Example", "active").await;
    app.insert_club("pending-club", "Pending", "pending").await;

    // List: only active clubs, paged.
    let doc = common::body_json(app.get("/api/v1/clubs?per_page=1&page=2").await).await;
    assert_eq!(doc["total"], 2);
    assert_eq!(doc["page"], 2);
    assert_eq!(doc["per_page"], 1);
    assert_eq!(doc["items"].as_array().unwrap().len(), 1);
    assert_eq!(doc["items"][0]["slug"], "tv-musterdorf", "ordered by slug");

    // q search on the name (Unicode lower-casing in code, §5.10.1).
    let doc = common::body_json(app.get("/api/v1/clubs?q=CHOR").await).await;
    assert_eq!(doc["total"], 1);
    assert_eq!(doc["items"][0]["slug"], "chor");
    // q too short → 400 invalid_parameter.
    let response = app.get("/api/v1/clubs?q=x").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let err = common::body_json(response).await;
    assert_eq!(err["error"], "invalid_parameter");
    assert_eq!(err["fields"]["q"], "invalid_format");

    // Detail.
    let doc = common::body_json(app.get("/api/v1/clubs/tv-musterdorf").await).await;
    assert_eq!(doc["slug"], "tv-musterdorf");
    assert_eq!(doc["handle"], "@tv-musterdorf@vereine.example");
    assert_eq!(doc["ap_id"], format!("https://{DOMAIN}/v/tv-musterdorf"));
    assert_eq!(doc["url"], format!("https://{DOMAIN}/verein/tv-musterdorf"));
    assert_eq!(doc["category"], "sports");
    assert_eq!(doc["location"]["lat"], 49.23);
    assert_eq!(doc["follower_count"], 0);
    // Pending and unknown clubs are invisible (§5.9.2).
    assert_eq!(
        app.get("/api/v1/clubs/pending-club").await.status(),
        StatusCode::NOT_FOUND
    );
    let response = app.get("/api/v1/clubs/nope").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let err = common::body_json(response).await;
    assert_eq!(err["error"], "not_found");
}

/// `GET /api/v1/events`, `/events/{uuid}`, `/clubs/{slug}/events`, notes –
/// selection, payloads, 404/410.
///
/// Spec: §5.10.3, §5.9.1, §5.9.2
#[tokio::test]
async fn events_and_notes_endpoints() {
    let app = common::app().await;
    let club = app
        .insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    app.insert_event(
        club,
        "6f1d2c3e-0000-4000-8000-000000000001",
        "Kinderturnen",
        "2027-01-15T16:00:00Z",
    )
    .await;
    sqlx::query("INSERT INTO note (uuid, actor_id, content) VALUES ('8a2b3c4d-0000-4000-8000-000000000002', ?, 'Hallo & <b>Welt</b>')")
        .bind(club)
        .execute(&app.state.db)
        .await
        .unwrap();

    // Global event list: default window today..+90d (§5.9.1) covers the
    // 2027-01 event; an explicit far window excludes it.
    let doc = common::body_json(app.get("/api/v1/events").await).await;
    assert_eq!(doc["total"], 1, "default window today..+90d");
    let doc = common::body_json(
        app.get("/api/v1/events?from=2028-01-01&to=2028-02-01")
            .await,
    )
    .await;
    assert_eq!(doc["total"], 0, "explicit window excludes the event");
    let doc = common::body_json(
        app.get("/api/v1/events?from=2027-01-01&to=2027-02-01&q=kinder")
            .await,
    )
    .await;
    assert_eq!(doc["total"], 1);
    let event = &doc["items"][0];
    assert_eq!(event["uuid"], "6f1d2c3e-0000-4000-8000-000000000001");
    assert_eq!(event["name"], "Kinderturnen");
    assert_eq!(event["club"]["slug"], "tv-musterdorf");
    assert_eq!(event["category"], "sports", "effective category (club's)");
    assert_eq!(event["start"], "2027-01-15T16:00:00Z");
    assert_eq!(
        event["start_local"], "2027-01-15T17:00",
        "Europe/Berlin (test config)"
    );
    assert_eq!(event["timezone"], "Europe/Berlin");
    assert_eq!(event["status"], "scheduled");
    assert_eq!(event["location"]["address_source"], "event");
    assert_eq!(event["location"]["coordinates_source"], "event");
    assert_eq!(
        event["ap_id"],
        format!("https://{DOMAIN}/e/6f1d2c3e-0000-4000-8000-000000000001")
    );

    // Detail and club list.
    let response = app
        .get("/api/v1/events/6f1d2c3e-0000-4000-8000-000000000001")
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        app.get("/api/v1/events/nope").await.status(),
        StatusCode::NOT_FOUND
    );
    let doc = common::body_json(
        app.get("/api/v1/clubs/tv-musterdorf/events?from=2027-01-01&to=2027-02-01")
            .await,
    )
    .await;
    assert_eq!(doc["total"], 1);

    // Notes: list per club and detail; HTML is generated from plain text.
    let doc = common::body_json(app.get("/api/v1/clubs/tv-musterdorf/notes").await).await;
    assert_eq!(doc["total"], 1);
    assert_eq!(
        doc["items"][0]["content_html"], "<p>Hallo &amp; &lt;b&gt;Welt&lt;/b&gt;</p>",
        "escaped (§5.11.4)"
    );
    let response = app
        .get("/api/v1/notes/8a2b3c4d-0000-4000-8000-000000000002")
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        app.get("/api/v1/notes/nope").await.status(),
        StatusCode::NOT_FOUND
    );

    // Deleted note → 410 gone (§5.10.3).
    sqlx::query("UPDATE note SET deleted = '2027-01-01T00:00:00Z' WHERE uuid = '8a2b3c4d-0000-4000-8000-000000000002'")
        .execute(&app.state.db)
        .await
        .unwrap();
    let response = app
        .get("/api/v1/notes/8a2b3c4d-0000-4000-8000-000000000002")
        .await;
    assert_eq!(response.status(), StatusCode::GONE);
    let err = common::body_json(response).await;
    assert_eq!(err["error"], "gone");
}

// Note: the 64 KiB body limit (413) and the 400 malformed_json /
// unknown_field mapping need a routed POST endpoint; they are tested with
// `POST /api/v1/auth/login` in phase B (tests/api.rs is extended there).

/// `GET /api/v1/terms` serves `{version, text}` from `[legal] terms_path`
/// (version = first 12 hex digits of the SHA-256, §5.13); `/api/v1/instance`
/// carries the operator data. `404` when no terms are configured.
///
/// Spec: §5.10.3, §5.13
#[tokio::test]
async fn terms_endpoint_and_instance_legal_data() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = common::base_config(dir.path());
    config.legal = Some(clubpub::config::LegalConfig {
        operator_name: "Musterverein e.V.".to_owned(),
        operator_address: "Musterstr. 1, 66111 Saarbrücken".to_owned(),
        operator_email: "admin@vereine.example".to_owned(),
        operator_representative: String::new(),
        terms_path: Some("terms.md".into()),
        declaration_path: None,
    });
    std::fs::write(dir.path().join("terms.md"), "# Nutzungsregeln\nDemo\n").unwrap();
    let app = common::app_with_config(config).await;

    let r = app.get("/api/v1/terms").await;
    assert_eq!(r.status(), StatusCode::OK);
    let doc = common::body_json(r).await;
    assert_eq!(doc["text"], "# Nutzungsregeln\nDemo\n");
    assert_eq!(doc["version"].as_str().unwrap().len(), 12);

    let inst = common::body_json(app.get("/api/v1/instance").await).await;
    assert_eq!(inst["legal"]["operator_name"], "Musterverein e.V.");
    assert_eq!(inst["legal"]["terms_version"], doc["version"]);
    // No declaration_path → built-in locale text.
    assert!(inst["declaration"]["text"]
        .as_str()
        .unwrap()
        .contains("Verein"));
}

/// `GET /api/v1/terms` without `[legal]` → `404`.
///
/// Spec: §5.10.3, §5.13
#[tokio::test]
async fn terms_endpoint_404_without_legal_section() {
    let app = common::app().await;
    let r = app.get("/api/v1/terms").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// Admin endpoints (§5.10.3, issue #30)
// ---------------------------------------------------------------------------

/// The session cookie of a logged-in admin.
async fn admin_login(app: &common::TestApp, email: &str) -> String {
    let login = app.login(email, "s3cure!Enough#2027").await;
    common::TestApp::session_cookie(&login).expect("admin login sets the cookie")
}

/// `GET /api/v1/admin/stats` – pending clubs and failing hosts;
/// `open_reports` stays `0` until reports exist (#29).
///
/// Spec: §5.10.3, §5.10.5
#[tokio::test]
async fn admin_stats_counts_pending_clubs_and_failing_hosts() {
    let app = common::app().await;
    app.insert_club("tv-active", "TV Active", "active").await;
    app.insert_club("tv-pending", "TV Pending", "pending").await;
    app.insert_account(None, "admin@example.org", "s3cure!Enough#2027", true)
        .await;
    sqlx::query(
        "INSERT INTO host_health (domain, consecutive_failures, first_failure_at)
         VALUES ('mastodon.example', 3, '2026-12-15T00:00:00Z'),
                ('mobilizon.example', 0, NULL)",
    )
    .execute(&app.state.db)
    .await
    .unwrap();
    let cookie = admin_login(&app, "admin@example.org").await;

    let doc = common::body_json(app.authed_get("/api/v1/admin/stats", &cookie).await).await;
    assert_eq!(doc["pending_clubs"], 1);
    assert_eq!(doc["open_reports"], 0); // until the report table exists (#29)
    assert_eq!(doc["failing_hosts"], 1); // consecutive_failures > 0 only
}

/// `GET /api/v1/admin/clubs?status=` – the status filter (§5.10.3), newest
/// first, paging per §5.10.1; an unknown status → `400 invalid_parameter`.
///
/// Spec: §5.10.3, §5.10.1
#[tokio::test]
async fn admin_clubs_list_filters_status_and_is_sorted_newest_first() {
    let app = common::app().await;
    app.insert_club("tv-a", "TV A", "active").await;
    app.insert_club("tv-s", "TV S", "suspended").await;
    app.insert_account(None, "admin@example.org", "s3cure!Enough#2027", true)
        .await;
    let cookie = admin_login(&app, "admin@example.org").await;

    // All clubs, newest first (created_at desc, id desc).
    let doc = common::body_json(app.authed_get("/api/v1/admin/clubs", &cookie).await).await;
    assert_eq!(doc["total"], 2);
    let items = doc["items"].as_array().unwrap();
    assert!(items[0]["id"].as_i64().unwrap() > items[1]["id"].as_i64().unwrap());
    assert_eq!(items[0]["slug"], "tv-s");

    // The status filter.
    let doc = common::body_json(
        app.authed_get("/api/v1/admin/clubs?status=active", &cookie)
            .await,
    )
    .await;
    assert_eq!(doc["total"], 1);
    assert_eq!(doc["items"][0]["slug"], "tv-a");
    assert_eq!(doc["items"][0]["status"], "active");

    // Any other status value → 400 invalid_parameter (§5.10.6).
    let r = app
        .authed_get("/api/v1/admin/clubs?status=garbage", &cookie)
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(common::body_json(r).await["error"], "invalid_parameter");

    // Paging (§5.10.1).
    let doc = common::body_json(
        app.authed_get("/api/v1/admin/clubs?page=2&per_page=1", &cookie)
            .await,
    )
    .await;
    assert_eq!(doc["total"], 2);
    assert_eq!(doc["items"].as_array().unwrap().len(), 1);
}

/// `GET /api/v1/admin/clubs/{id}` – the club account and declaration data
/// plus the `flags` of §5.10.5; `{id}` = `actor.id`, unknown → `404`.
///
/// Spec: §5.10.3, §5.10.5, §5.11.1
#[tokio::test]
async fn admin_club_detail_shows_account_declaration_and_flags() {
    let app = common::app().await;
    let club = clubpub::db::actors::insert_club(
        &app.state.db,
        &app.state.config,
        &clubpub::db::actors::NewClub {
            slug: "tv-musterdorf",
            name: "TV Musterdorf 1890 e.V.",
            status: "active",
            summary: None,
            category: Some("sports"),
            legal_form: Some("registered"),
            register_nr: Some("VR 123"),
            register_court: Some("Amtsgericht Musterdorf"),
            website: None,
            // Flagged, not refused (§5.11.1): postal code outside the pilot
            // pattern ^[0-9]{5}$, coordinates outside the pilot bbox.
            street: None,
            postal_code: Some("AB123"),
            locality: None,
            lat: Some(52.0),
            lon: Some(13.0),
            keys: &common::test_keypair(),
        },
    )
    .await
    .unwrap();
    app.insert_account(
        Some(club.id),
        "vorstand@musterdorf.example",
        "s3cure!Enough#2027",
        false,
    )
    .await;
    app.insert_account(None, "admin@example.org", "s3cure!Enough#2027", true)
        .await;
    let cookie = admin_login(&app, "admin@example.org").await;

    let doc = common::body_json(
        app.authed_get(&format!("/api/v1/admin/clubs/{}", club.id), &cookie)
            .await,
    )
    .await;
    assert_eq!(doc["id"], club.id);
    assert_eq!(doc["email"], "vorstand@musterdorf.example");
    assert!(doc["email_verified_at"].is_string());
    // CLI-created pilot accounts have no declaration yet (§5.11.1).
    assert_eq!(doc["declaration_version"], "");
    assert_eq!(doc["terms_version"], "");
    assert_eq!(doc["register_nr"], "VR 123");
    let flags = doc["flags"].as_array().unwrap();
    assert!(flags.contains(&serde_json::json!("postal_code_outside_region")));
    assert!(flags.contains(&serde_json::json!("location_outside_region")));

    // Unknown id → 404 (§5.10.5).
    let r = app.authed_get("/api/v1/admin/clubs/999999", &cookie).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    // No flags when the address matches the configured region.
    let ok = app.insert_club("tv-ok", "TV OK", "active").await;
    let doc = common::body_json(
        app.authed_get(&format!("/api/v1/admin/clubs/{ok}"), &cookie)
            .await,
    )
    .await;
    assert_eq!(doc["flags"].as_array().unwrap().len(), 0);
}

/// `GET /api/v1/admin/hosts` – the `host_health` rows with `pending_jobs`
/// (§5.10.5), sorted by domain.
///
/// Spec: §5.10.3, §5.10.5
#[tokio::test]
async fn admin_hosts_list_shows_pending_jobs() {
    let app = common::app().await;
    app.insert_account(None, "admin@example.org", "s3cure!Enough#2027", true)
        .await;
    let club = app.insert_club("tv-m", "TV M", "active").await;
    sqlx::query(
        "INSERT INTO host_health (domain, consecutive_failures, first_failure_at)
         VALUES ('mastodon.example', 5, '2026-12-15T00:00:00Z')",
    )
    .execute(&app.state.db)
    .await
    .unwrap();
    for (host, status) in [
        ("mastodon.example", "pending"),
        ("mastodon.example", "done"),
    ] {
        sqlx::query(
            "INSERT INTO delivery_job (actor_id, activity_id, inbox_url, host, payload, status)
             VALUES (?, 'https://vereine.example/e/x#create', 'https://mastodon.example/inbox', ?, '{}', ?)",
        )
        .bind(club)
        .bind(host)
        .bind(status)
        .execute(&app.state.db)
        .await
        .unwrap();
    }
    let cookie = admin_login(&app, "admin@example.org").await;
    let doc = common::body_json(app.authed_get("/api/v1/admin/hosts", &cookie).await).await;
    assert_eq!(doc["total"], 1);
    let host = &doc["items"][0];
    assert_eq!(host["domain"], "mastodon.example");
    assert_eq!(host["consecutive_failures"], 5);
    assert_eq!(host["pending_jobs"], 1, "only pending jobs are counted");
}

/// A `legal_form`/`register_nr`/`register_court` change via
/// `PATCH /api/v1/me/club` writes an audit entry with the old and new
/// values, naming the club's account (§5.10.5, §5.11.5).
///
/// Spec: §5.10.5, §5.11.5
#[tokio::test]
async fn register_field_change_via_api_writes_audit_entry() {
    let app = common::app().await;
    let club = app
        .insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    let account = app
        .insert_account(
            Some(club),
            "vorstand@musterdorf.example",
            "s3cure!Enough#2027",
            false,
        )
        .await;
    let login = app
        .login("vorstand@musterdorf.example", "s3cure!Enough#2027")
        .await;
    let cookie = common::TestApp::session_cookie(&login).unwrap();

    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            "/api/v1/me/club",
            &cookie,
            serde_json::json!({"legal_form": "registered", "register_nr": "VR 123"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            "/api/v1/me/club",
            &cookie,
            serde_json::json!({"register_nr": "VR 456"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);

    let entries: Vec<(Option<i64>, String, Option<String>, String)> =
        sqlx::query_as("SELECT account_id, action, target, detail FROM audit_log ORDER BY id")
            .fetch_all(&app.state.db)
            .await
            .unwrap();
    assert_eq!(entries.len(), 2, "one entry per change");
    for (account_id, action, target, detail) in &entries {
        assert_eq!(*account_id, Some(account), "names the club's account");
        assert_eq!(action, "register change");
        assert_eq!(target.as_deref(), Some("tv-musterdorf"));
        assert!(!detail.contains("s3cure"), "no password in detail");
    }
    assert_eq!(
        entries[0].3,
        "legal_form: (none) -> registered; register_nr: (none) -> VR 123"
    );
    assert_eq!(entries[1].3, "register_nr: VR 123 -> VR 456");
}

/// Admin login and failed admin login write audit entries (§5.11.5); the
/// responses stay uniform for known and unknown emails (AC-20) and no
/// password ends up in the log.
///
/// Spec: §5.11.5, §5.10.5, §5.11.2
#[tokio::test]
async fn admin_login_and_failed_admin_login_write_audit_entries() {
    let app = common::app().await;
    let admin = app
        .insert_account(None, "admin@example.org", "s3cure!Enough#2027", true)
        .await;

    // Failed login on the admin account → entry, uniform 401.
    let r = app.login("admin@example.org", "wrong password").await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let (account_id, action, target, detail): (Option<i64>, String, Option<String>, String) =
        sqlx::query_as("SELECT account_id, action, target, detail FROM audit_log")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(account_id, None);
    assert_eq!(action, "failed admin login");
    assert_eq!(target.as_deref(), Some("admin@example.org"));
    assert_eq!(detail, "api");

    // Successful admin login → entry naming the account.
    let r = app.login("admin@example.org", "s3cure!Enough#2027").await;
    assert_eq!(r.status(), StatusCode::OK);
    let (account_id, action, target, detail): (Option<i64>, String, Option<String>, String) =
        sqlx::query_as(
            "SELECT account_id, action, target, detail FROM audit_log ORDER BY id DESC LIMIT 1",
        )
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(account_id, Some(admin));
    assert_eq!(action, "admin login");
    assert_eq!(target.as_deref(), Some("admin@example.org"));
    assert_eq!(detail, "api");

    // Club logins write no admin entries.
    let club = app.insert_club("tv-m", "TV M", "active").await;
    app.insert_account(Some(club), "club@example.org", "s3cure!Enough#2027", false)
        .await;
    let r = app.login("club@example.org", "wrong password").await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM audit_log")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(n, 2, "only the two admin entries exist");
}

// ---------------------------------------------------------------------------
// Registration (§5.11.1, #26)
// ---------------------------------------------------------------------------

/// The current self-declaration version (§5.10.5: the UI sends back what
/// `GET /api/v1/instance` shows).
async fn declaration_version_of(app: &common::TestApp) -> String {
    let doc = common::body_json(app.get("/api/v1/instance").await).await;
    doc["declaration"]["version"].as_str().unwrap().to_owned()
}

/// A valid registration payload (§5.10.5).
fn registration(slug: &str, email: &str, declaration_version: &str) -> serde_json::Value {
    serde_json::json!({
        "name": "TV Testdorf",
        "slug": slug,
        "legal_form": "registered",
        "register_nr": "1234",
        "register_court": "Saarbrücken",
        "category": "sports",
        "address": {"street": "Musterstraße 1", "postal_code": "66111", "locality": "Saarbrücken"},
        "email": email,
        "password": "s3cure!Enough#2027",
        "declaration_accepted": true,
        "declaration_version": declaration_version,
        "terms_version": "",
        "website_url": "",
    })
}

#[tokio::test]
async fn register_validates_fields_and_honeypot() {
    let app = common::app().await;
    let version = declaration_version_of(&app).await;

    // Honeypot filled → 201, but nothing stored and no mail (§5.10.5).
    let mut honeypot = registration("tv-honig", "honig@example.org", &version);
    honeypot["website_url"] = "https://spam.example".into();
    let response = app.post_json("/api/v1/auth/register", honeypot).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let stored: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM actor WHERE slug = 'tv-honig'")
        .fetch_optional(&app.state.db)
        .await
        .unwrap();
    assert!(stored.is_none(), "honeypot: nothing stored");
    assert!(app.pending_mails().await.is_empty(), "honeypot: no mail");

    // Field errors of §5.10.6, dotted for nested fields; outside-region
    // postal codes are flagged, not refused (§5.11.1).
    let mut bad = registration("TV", "vorstand@bad.example", &version);
    bad["slug"] = "TV".into();
    bad["legal_form"] = "ev".into();
    bad["category"] = "nope".into();
    bad["address"]["street"] = "".into();
    bad["website"] = "http://example.org".into();
    bad["location"] = serde_json::json!({"lat": 49.2});
    bad["declaration_accepted"] = false.into();
    bad["declaration_version"] = "stale".into();
    bad["password"] = "short".into();
    let response = app.post_json("/api/v1/auth/register", bad).await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = common::body_json(response).await;
    assert_eq!(body["error"], "validation_failed");
    for (field, code) in [
        ("slug", "invalid_format"),
        ("legal_form", "invalid_choice"),
        ("category", "invalid_choice"),
        ("address.street", "required"),
        ("website", "must_be_https"),
        ("location", "incomplete_location"),
        ("declaration_accepted", "must_be_true"),
        ("declaration_version", "outdated"),
        ("password", "password_too_short"),
    ] {
        assert_eq!(body["fields"][field], code, "field {field}");
    }

    // A slug that only differs in case is normalised, a reserved one is
    // refused (§5.3); an unknown field → 400 unknown_field (§5.10.1).
    let response = app
        .post_json(
            "/api/v1/auth/register",
            serde_json::json!({"website_url": "", "extra": true}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(common::body_json(response).await["error"], "unknown_field");
}

#[tokio::test]
async fn register_slug_rules() {
    let app = common::app().await;
    let version = declaration_version_of(&app).await;

    // Reserved slug (§5.3: `register` among the fixed list).
    let response = app
        .post_json(
            "/api/v1/auth/register",
            registration("register", "a@example.org", &version),
        )
        .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        common::body_json(response).await["fields"]["slug"],
        "slug_reserved"
    );

    // Uppercase is normalised to lowercase and stored.
    let response = app
        .post_json(
            "/api/v1/auth/register",
            registration("TV-Gross", "gross@example.org", &version),
        )
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let (slug,): (String,) = sqlx::query_as("SELECT slug FROM actor WHERE slug = 'tv-gross'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(slug, "tv-gross");
}

#[tokio::test]
async fn register_duplicate_email_sends_m12_and_stores_nothing() {
    let app = common::app().await;
    let version = declaration_version_of(&app).await;
    let club_id = app.insert_club("tv-da", "TV Da", "active").await;
    app.insert_account(
        Some(club_id),
        "vorstand@da.example",
        "s3cure!Enough#2027",
        false,
    )
    .await;

    // Same address (case-insensitive) → 201 like any registration, but
    // nothing is stored and M-12 goes to that address (§5.10.5, §5.11.7).
    let response = app
        .post_json(
            "/api/v1/auth/register",
            registration("tv-neu", "VORSTAND@da.example", &version),
        )
        .await;
    assert_eq!(
        response.status(),
        StatusCode::CREATED,
        "does not reveal the registration"
    );
    let stored: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM actor WHERE slug = 'tv-neu'")
        .fetch_optional(&app.state.db)
        .await
        .unwrap();
    assert!(stored.is_none());
    let rows = app.pending_mails().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, "m12");
    assert_eq!(rows[0].to_address, "vorstand@da.example");

    // At most one M-12 per address per 24 h (§5.11.7).
    let response = app
        .post_json(
            "/api/v1/auth/register",
            registration("tv-neu2", "vorstand@da.example", &version),
        )
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(app.pending_mails().await.len(), 1, "M-12 throttled");
}

#[tokio::test]
async fn register_closed_gives_403() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = common::base_config(dir.path());
    config.instance.registration_open = false;
    let app = common::app_with_config(config).await;
    let version = declaration_version_of(&app).await;
    let response = app
        .post_json(
            "/api/v1/auth/register",
            registration("tv-zu", "zu@example.org", &version),
        )
        .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        common::body_json(response).await["error"],
        "registration_closed"
    );
}

#[tokio::test]
async fn register_rate_limit_3_per_ip_per_hour() {
    let app = common::app().await;
    let version = declaration_version_of(&app).await;
    for i in 0..3 {
        let response = app
            .post_json(
                "/api/v1/auth/register",
                registration(&format!("tv-r{i}"), &format!("r{i}@example.org"), &version),
            )
            .await;
        assert_eq!(response.status(), StatusCode::CREATED);
    }
    let response = app
        .post_json(
            "/api/v1/auth/register",
            registration("tv-r4", "r4@example.org", &version),
        )
        .await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(
        response.headers().contains_key("retry-after"),
        "429 carries Retry-After (§5.10.6)"
    );
    let body = common::body_json(response).await;
    assert_eq!(body["error"], "rate_limited");
}

#[tokio::test]
async fn register_pending_limit_50_verified_pending_clubs() {
    let app = common::app().await;
    // 50 *verified* pending clubs, inserted directly (§5.11.1 step 2).
    let keys = common::test_keypair();
    for i in 0..50 {
        let slug = format!("voll-{i:03}");
        let club = clubpub::db::actors::NewClub {
            slug: &slug,
            name: "Voll example",
            status: "pending",
            summary: None,
            category: Some("other"),
            legal_form: None,
            register_nr: None,
            register_court: None,
            website: None,
            street: None,
            postal_code: None,
            locality: None,
            lat: None,
            lon: None,
            keys: &keys,
        };
        let actor_id = app.insert_club_full(&club).await;
        app.insert_account(
            Some(actor_id),
            &format!("voll{i}@example.org"),
            "s3cure!Enough#2027",
            false,
        )
        .await;
    }
    let version = declaration_version_of(&app).await;
    let response = app
        .post_json(
            "/api/v1/auth/register",
            registration("tv-51", "r51@example.org", &version),
        )
        .await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(response.headers().contains_key("retry-after"));
    let body = common::body_json(response).await;
    assert_eq!(body["error"], "pending_limit_reached");
}

#[tokio::test]
async fn register_requires_password_email_and_register_data() {
    let app = common::app().await;
    let version = declaration_version_of(&app).await;

    // Missing password, name and address; malformed email; `registered`
    // without register number and court → one 422 with every field code
    // (§5.11.1, §5.10.6). A missing password is `required`, never an empty
    // password (§5.11.2).
    let mut bad = registration("tv-leer", "kein-punkt@localhost", &version);
    let obj = bad.as_object_mut().unwrap();
    for field in [
        "password",
        "name",
        "address",
        "register_nr",
        "register_court",
    ] {
        obj.remove(field);
    }
    let response = app.post_json("/api/v1/auth/register", bad).await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = common::body_json(response).await;
    for (field, code) in [
        ("password", "required"),
        ("name", "required"),
        ("email", "invalid_format"),
        ("register_nr", "required"),
        ("register_court", "required"),
        ("address.street", "required"),
        ("address.postal_code", "required"),
        ("address.locality", "required"),
    ] {
        assert_eq!(body["fields"][field], code, "field {field}");
    }

    // Club name longer than 100 characters (§5.11.1).
    let mut long = registration("tv-lang", "lang@example.org", &version);
    long["name"] = "x".repeat(101).into();
    let response = app.post_json("/api/v1/auth/register", long).await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        common::body_json(response).await["fields"]["name"],
        "too_long"
    );

    let (actors,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM actor WHERE slug IN ('tv-leer', 'tv-lang')")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(actors, 0, "nothing stored on validation errors");
    assert!(app.pending_mails().await.is_empty(), "no mail");
}

/// The password blocklist covers the club name, slug and email (§5.11.2).
#[tokio::test]
async fn register_password_must_not_contain_slug() {
    let app = common::app().await;
    let version = declaration_version_of(&app).await;
    let mut input = registration("tv-blockiert", "b@example.org", &version);
    input["password"] = "Qz7-tv-blockiert-Xw".into();
    let response = app.post_json("/api/v1/auth/register", input).await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        common::body_json(response).await["fields"]["password"],
        "password_blocked"
    );
}

/// With terms configured, a stale `terms_version` is `outdated`; the
/// current one is accepted and stored with the account (§5.11.1, §5.13).
#[tokio::test]
async fn register_checks_terms_version_when_terms_are_configured() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = common::base_config(dir.path());
    config.legal = Some(clubpub::config::LegalConfig {
        operator_name: "Musterverein e.V.".to_owned(),
        operator_address: "Musterstr. 1, 66111 Saarbrücken".to_owned(),
        operator_email: "admin@vereine.example".to_owned(),
        operator_representative: String::new(),
        terms_path: Some("terms.md".into()),
        declaration_path: None,
    });
    std::fs::write(dir.path().join("terms.md"), "# Nutzungsregeln\nDemo\n").unwrap();
    let app = common::app_with_config(config).await;
    let instance = common::body_json(app.get("/api/v1/instance").await).await;
    let declaration_version = instance["declaration"]["version"].as_str().unwrap();
    let terms_version = instance["legal"]["terms_version"]
        .as_str()
        .unwrap()
        .to_owned();

    let stale = registration("tv-alt", "alt@example.org", declaration_version);
    let response = app.post_json("/api/v1/auth/register", stale).await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        common::body_json(response).await["fields"]["terms_version"],
        "outdated"
    );

    let mut current = registration("tv-neu", "neu@example.org", declaration_version);
    current["terms_version"] = terms_version.clone().into();
    let response = app.post_json("/api/v1/auth/register", current).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let (stored_terms, stored_declaration): (String, String) = sqlx::query_as(
        "SELECT terms_version, declaration_version FROM account WHERE email = 'neu@example.org'",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!(stored_terms, terms_version);
    assert_eq!(stored_declaration, declaration_version);
}

/// A slug in use by a club of any status is `slug_taken` (§5.3); nothing
/// is stored and no mail goes out.
#[tokio::test]
async fn register_slug_taken_by_existing_club() {
    let app = common::app().await;
    let version = declaration_version_of(&app).await;
    for (slug, status) in [("tv-aktiv", "active"), ("tv-geloescht", "deleted")] {
        app.insert_club(slug, "TV", status).await;
        let response = app
            .post_json(
                "/api/v1/auth/register",
                registration(slug, &format!("{slug}@example.org"), &version),
            )
            .await;
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{slug}"
        );
        assert_eq!(
            common::body_json(response).await["fields"]["slug"],
            "slug_taken",
            "{slug}"
        );
    }
    let (accounts,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM account")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(accounts, 0);
    assert!(app.pending_mails().await.is_empty());
}

/// `POST /api/v1/auth/register` from `peer`, optionally with an
/// `X-Forwarded-For` header (as the reverse proxy sends it).
async fn register_from(
    app: &common::TestApp,
    peer: &str,
    xff: Option<&str>,
    body: serde_json::Value,
) -> axum::http::Response<axum::body::Body> {
    let mut builder = axum::http::Request::post("/api/v1/auth/register")
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .header(axum::http::header::ORIGIN, app.state.config.web_base_url());
    if let Some(xff) = xff {
        builder = builder.header("x-forwarded-for", xff);
    }
    let mut req = builder
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    req.extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::new(
            peer.parse().unwrap(),
            8080,
        )));
    app.request(req).await
}

/// The registration limit (3 per IP per hour, §5.11.2) counts the client
/// IP: behind a trusted proxy the `X-Forwarded-For` entry (§5.12), so
/// clients behind the same reverse proxy do not share one bucket; from an
/// untrusted peer the header is ignored.
#[tokio::test]
async fn register_rate_limit_uses_client_ip_behind_trusted_proxy() {
    let app = common::app().await;
    let version = declaration_version_of(&app).await;
    let mut n = 0;
    let mut next = || {
        n += 1;
        registration(
            &format!("tv-ip{n}"),
            &format!("ip{n}@example.org"),
            &version,
        )
    };

    // Client A behind the trusted proxy (127.0.0.1 by default).
    for _ in 0..3 {
        let r = register_from(&app, "127.0.0.1", Some("203.0.113.1"), next()).await;
        assert_eq!(r.status(), StatusCode::CREATED);
    }
    let r = register_from(&app, "127.0.0.1", Some("203.0.113.1"), next()).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS, "4th from A");
    // Client B behind the same proxy has its own bucket.
    let r = register_from(&app, "127.0.0.1", Some("203.0.113.2"), next()).await;
    assert_eq!(r.status(), StatusCode::CREATED, "B is not limited by A");

    // An untrusted peer cannot dodge the limit with a forged header.
    for i in 0..3 {
        let forged = format!("198.51.100.{i}");
        let r = register_from(&app, "192.0.2.9", Some(&forged), next()).await;
        assert_eq!(r.status(), StatusCode::CREATED);
    }
    let r = register_from(&app, "192.0.2.9", Some("198.51.100.99"), next()).await;
    assert_eq!(
        r.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "X-Forwarded-For ignored from an untrusted peer"
    );
}

/// Approve/reject outside the §5.11.1 state machine → `409 invalid_state`;
/// unknown id → `404`; the reason is required and at most 1000 characters
/// (§5.10.5); a club session gets `403` (AC-23). Errors change nothing.
#[tokio::test]
async fn admin_approve_and_reject_errors() {
    let app = common::app().await;
    let active = app.insert_club("tv-aktiv", "TV Aktiv", "active").await;
    let pending = app.insert_club("tv-wartet", "TV Wartet", "pending").await;
    app.insert_account(
        Some(active),
        "vorstand@aktiv.example",
        "s3cure!Enough#2027",
        false,
    )
    .await;
    app.insert_account(None, "admin@vereine.example", "s3cure!Enough#2027", true)
        .await;
    let admin = common::TestApp::session_cookie(
        &app.login("admin@vereine.example", "s3cure!Enough#2027")
            .await,
    )
    .expect("admin cookie");
    let club = common::TestApp::session_cookie(
        &app.login("vorstand@aktiv.example", "s3cure!Enough#2027")
            .await,
    )
    .expect("club cookie");
    let post = |path: String, cookie: String, body: serde_json::Value| {
        let app = &app;
        async move {
            app.authed_json(axum::http::Method::POST, &path, &cookie, body)
                .await
        }
    };
    let no_body = serde_json::Value::Null;
    let reason = serde_json::json!({"reason": "unvollständig"});

    // A club session is not an admin (AC-23).
    let r = post(
        format!("/api/v1/admin/clubs/{pending}/approve"),
        club.clone(),
        no_body.clone(),
    )
    .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(common::body_json(r).await["error"], "forbidden");

    // Unknown id → 404.
    for action in ["approve", "reject"] {
        let r = post(
            format!("/api/v1/admin/clubs/999999/{action}"),
            admin.clone(),
            reason.clone(),
        )
        .await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{action}");
    }

    // An active club is neither approved nor rejected again.
    for (action, body) in [("approve", no_body.clone()), ("reject", reason.clone())] {
        let r = post(
            format!("/api/v1/admin/clubs/{active}/{action}"),
            admin.clone(),
            body,
        )
        .await;
        assert_eq!(r.status(), StatusCode::CONFLICT, "{action} active");
        assert_eq!(common::body_json(r).await["error"], "invalid_state");
    }

    // Reason too long → 422; the club stays pending.
    let r = post(
        format!("/api/v1/admin/clubs/{pending}/reject"),
        admin.clone(),
        serde_json::json!({"reason": "x".repeat(1001)}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(common::body_json(r).await["fields"]["reason"], "too_long");

    // Reject, then approving the rejected club → 409.
    let r = post(
        format!("/api/v1/admin/clubs/{pending}/reject"),
        admin.clone(),
        reason.clone(),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    let body = common::body_json(r).await;
    assert_eq!(body["status"], "rejected");
    let r = post(
        format!("/api/v1/admin/clubs/{pending}/approve"),
        admin.clone(),
        no_body.clone(),
    )
    .await;
    assert_eq!(
        r.status(),
        StatusCode::CONFLICT,
        "rejected cannot be approved"
    );

    let statuses: Vec<(String, String)> =
        sqlx::query_as("SELECT slug, status FROM actor WHERE kind = 'group' ORDER BY slug")
            .fetch_all(&app.state.db)
            .await
            .unwrap();
    assert_eq!(
        statuses,
        vec![
            ("tv-aktiv".to_owned(), "active".to_owned()),
            ("tv-wartet".to_owned(), "rejected".to_owned()),
        ]
    );
    // Only the successful rejection is audited (one entry per action).
    let actions: Vec<(String,)> =
        sqlx::query_as("SELECT action FROM audit_log WHERE action IN ('approve', 'reject')")
            .fetch_all(&app.state.db)
            .await
            .unwrap();
    assert_eq!(actions, vec![("reject".to_owned(),)]);
}

/// Registration never reveals whether an email is registered (§5.11.2):
/// field validation runs before the email is looked up, so invalid input
/// gets the same `422` for a known and an unknown address, and a slug that
/// is taken gets `slug_taken` for both.
#[tokio::test]
async fn register_answers_do_not_depend_on_known_email() {
    let app = common::app().await;
    let version = declaration_version_of(&app).await;
    let club_id = app.insert_club("tv-da", "TV Da", "active").await;
    app.insert_account(
        Some(club_id),
        "known@da.example",
        "s3cure!Enough#2027",
        false,
    )
    .await;

    for (peer, email) in [
        ("192.0.2.1", "known@da.example"),
        ("192.0.2.2", "unknown@da.example"),
    ] {
        let mut body = registration("tv-neu", email, &version);
        body["category"] = serde_json::json!("no-such-category");
        let r = register_from(&app, peer, None, body).await;
        assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY, "{email}");
        let doc = common::body_json(r).await;
        assert_eq!(doc["fields"]["category"], "invalid_choice", "{email}");

        let r = register_from(&app, peer, None, registration("tv-da", email, &version)).await;
        assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY, "{email}");
        let doc = common::body_json(r).await;
        assert_eq!(doc["fields"]["slug"], "slug_taken", "{email}");
    }
    assert!(
        app.pending_mails().await.is_empty(),
        "no M-12 for refused input"
    );
}

/// Concurrent registrations of the same slug: exactly one wins, the others
/// get `slug_taken` – never a `500` from the unique index (§5.3).
#[tokio::test]
async fn register_concurrent_same_slug_one_wins() {
    let app = std::sync::Arc::new(common::app().await);
    let version = declaration_version_of(&app).await;
    let mut tasks = Vec::new();
    for i in 0..3 {
        let app = app.clone();
        let body = registration("tv-race", &format!("race{i}@example.org"), &version);
        tasks.push(tokio::spawn(async move {
            register_from(&app, &format!("192.0.2.{}", i + 1), None, body)
                .await
                .status()
        }));
    }
    let mut statuses = Vec::new();
    for t in tasks {
        statuses.push(t.await.unwrap());
    }
    assert_eq!(
        statuses
            .iter()
            .filter(|s| **s == StatusCode::CREATED)
            .count(),
        1,
        "{statuses:?}"
    );
    assert!(
        statuses
            .iter()
            .all(|s| *s == StatusCode::CREATED || *s == StatusCode::UNPROCESSABLE_ENTITY),
        "{statuses:?}"
    );
}

/// Sends a login from `peer`, optionally with `X-Forwarded-For`.
async fn login_from(
    app: &common::TestApp,
    peer: &str,
    xff: Option<&str>,
    email: &str,
    password: &str,
) -> axum::http::Response<axum::body::Body> {
    let mut builder = axum::http::Request::post("/api/v1/auth/login")
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .header(axum::http::header::ORIGIN, app.state.config.web_base_url());
    if let Some(xff) = xff {
        builder = builder.header("x-forwarded-for", xff);
    }
    let body = serde_json::json!({"email": email, "password": password});
    let mut req = builder
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    req.extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::new(
            peer.parse().unwrap(),
            8080,
        )));
    app.request(req).await
}

/// The per-IP login lockout (§5.11.2) counts the client IP behind a trusted
/// proxy (§5.12): failures of one client must not lock out another client
/// behind the same reverse proxy.
#[tokio::test]
async fn login_ip_lockout_uses_client_ip_behind_trusted_proxy() {
    let app = common::app().await;
    let club_id = app.insert_club("tv-ok", "TV Ok", "active").await;
    app.insert_account(Some(club_id), "ok@example.org", "s3cure!Enough#2027", false)
        .await;
    // Client A fails with many different addresses → A's IP is locked.
    for i in 0..6 {
        let r = login_from(
            &app,
            "127.0.0.1",
            Some("203.0.113.1"),
            &format!("nobody{i}@example.org"),
            "wrong-password-123",
        )
        .await;
        assert_ne!(r.status(), StatusCode::OK);
    }
    let r = login_from(
        &app,
        "127.0.0.1",
        Some("203.0.113.1"),
        "ok@example.org",
        "s3cure!Enough#2027",
    )
    .await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS, "A is locked");
    // Client B behind the same proxy logs in normally.
    let r = login_from(
        &app,
        "127.0.0.1",
        Some("203.0.113.2"),
        "ok@example.org",
        "s3cure!Enough#2027",
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK, "B is not locked by A");
}
