//! Acceptance criteria from spec §5.8 – one test per criterion.
//!
//! A test stays `#[ignore]` until its feature is built (CLAUDE.md: spec
//! first, then test, then code). Show open criteria with:
//!
//! ```text
//! cargo test --test acceptance -- --ignored
//! ```
//!
//! Where a criterion requires a foreign server (Mastodon, Mobilizon), the test
//! replaces it with a local fake server that accepts inbox requests or sends
//! signed activities.

mod common;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use std::collections::BTreeSet;

const ACTIVITY_JSON: &str = "application/activity+json";

/// AC-01, discovery part: a Mastodon account finds
/// `@tv-musterdorf@vereine.example` via WebFinger search and fetches the actor
/// as a `Group` per spec §5.4.
///
/// Spec: §5.8 AC-01, §5.2 (WebFinger [Conv], `/v/{slug}`), §5.4
#[tokio::test]
async fn ac01_mastodon_finds_club_via_webfinger_and_fetches_actor() {
    let app = common::app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;

    // Search: WebFinger resolves acct:tv-musterdorf@vereine.example [Conv].
    let response = app
        .get("/.well-known/webfinger?resource=acct:tv-musterdorf@vereine.example")
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let jrd = common::body_json(response).await;
    assert_eq!(jrd["subject"], "acct:tv-musterdorf@vereine.example");
    let self_link = jrd["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["rel"] == "self")
        .expect("self link");
    assert_eq!(self_link["type"], ACTIVITY_JSON);
    assert_eq!(self_link["href"], "https://vereine.example/v/tv-musterdorf");

    // Fetch the actor: Group per spec §5.4 [Spec].
    let response = app
        .request(
            Request::get("/v/tv-musterdorf")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let group = common::body_json(response).await;
    assert_eq!(group["type"], "Group");
    assert_eq!(group["id"], "https://vereine.example/v/tv-musterdorf");
    // §5.4.1: url (web UI), webfinger (FEP-2c59), published, follow flags.
    assert_eq!(group["url"], "https://vereine.example/verein/tv-musterdorf");
    assert_eq!(group["preferredUsername"], "tv-musterdorf");
    assert_eq!(group["webfinger"], "tv-musterdorf@vereine.example");
    assert!(group["published"].is_string(), "published = created_at");
    assert_eq!(group["manuallyApprovesFollowers"], false);
    assert_eq!(group["discoverable"], true);
    assert_eq!(group["indexable"], true);
    assert_eq!(group["openness"], "invite_only");
    assert_eq!(
        group["following"],
        "https://vereine.example/v/tv-musterdorf/following"
    );
    assert_eq!(
        group["endpoints"]["sharedInbox"],
        "https://vereine.example/inbox"
    );
    assert_eq!(
        group["publicKey"]["id"],
        "https://vereine.example/v/tv-musterdorf#main-key"
    );
    assert!(group["publicKey"]["publicKeyPem"].is_string());
}

/// AC-01, follow part: a signed `Follow` from a (fake) Mastodon account is
/// accepted (202), the follower is stored, and the fake server receives a
/// signed `Accept` whose `object` is the embedded `Follow` [Spec 7.5].
///
/// Spec: §5.8 AC-01, §5.5 Follow/Accept, §5.6 Delivery
#[tokio::test]
async fn ac01_mastodon_finds_club_via_search_and_can_follow() {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    // debug = true: the fake server on http://localhost is reachable and
    // the base URL is http://vereine.example.
    let app = common::debug_app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    // Short poll intervals for the two workers (via the test AppState).
    app.state.inbox_poll_ms.store(50, Ordering::Relaxed);
    app.state.delivery_poll_ms.store(50, Ordering::Relaxed);
    let inbox_worker = tokio::spawn(clubpub::federation::activities::run(app.federation.clone()));
    let delivery_worker = tokio::spawn(clubpub::delivery::worker::run(app.federation.clone()));

    let fake = common::fake::start().await;
    let follow = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/follows/1", fake.base_url),
        "type": "Follow",
        "actor": fake.actor_id,
        "object": "http://vereine.example/v/tv-musterdorf"
    })
    .to_string();
    let key_id = format!("{}#main-key", fake.actor_id);
    let response = app
        .request(common::fake::signed_post(
            "/v/tv-musterdorf/inbox",
            common::DOMAIN,
            follow.as_bytes(),
            &fake.keypair.private_key,
            &key_id,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);

    // The follower is stored once the inbound worker has run.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let count = clubpub::db::actors::count_followers(&app.state.db, club_id)
            .await
            .unwrap();
        if count == 1 {
            break;
        }
        assert!(Instant::now() < deadline, "follower not stored in time");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // The fake server receives the signed Accept with the embedded Follow.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if !fake.received.lock().expect("lock").is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no Accept delivered to the fake server"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let recorded = fake.received.lock().expect("lock").remove(0);
    assert_eq!(recorded.method, "POST");
    assert_eq!(recorded.uri, "/users/alice/inbox");
    let accept: serde_json::Value = serde_json::from_slice(&recorded.body).expect("accept json");
    assert_eq!(accept["type"], "Accept");
    assert_eq!(accept["actor"], "http://vereine.example/v/tv-musterdorf");
    assert!(accept["id"]
        .as_str()
        .expect("id")
        .starts_with("http://vereine.example/v/tv-musterdorf#accept-"));
    assert_eq!(accept["object"]["type"], "Follow");
    assert_eq!(
        accept["object"]["id"],
        format!("{}/follows/1", fake.base_url)
    );
    assert_eq!(accept["to"], serde_json::json!([fake.actor_id]));

    // The Accept is signed with the club's key and the signature verifies.
    let club = sqlx::query_as::<_, clubpub::db::models::Actor>(
        "SELECT * FROM actor WHERE slug = 'tv-musterdorf'",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    let signature_header = recorded
        .headers
        .get("signature")
        .expect("signature header")
        .to_str()
        .expect("str")
        .to_owned();
    let params =
        clubpub::federation::signatures::parse_signature_header(&signature_header).unwrap();
    assert_eq!(
        params.key_id,
        "http://vereine.example/v/tv-musterdorf#main-key"
    );
    clubpub::federation::signatures::verify_signature(
        &recorded.headers,
        &axum::http::Method::POST,
        &"/users/alice/inbox".parse().unwrap(),
        &params,
        &club.public_key_pem,
    )
    .expect("Accept signature must verify with the club public key");
    // Digest header matches the body.
    let digest = recorded
        .headers
        .get("digest")
        .expect("digest")
        .to_str()
        .expect("str");
    use base64::Engine;
    use sha2::Digest;
    assert_eq!(
        digest,
        format!(
            "SHA-256={}",
            base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(&recorded.body))
        )
    );

    inbox_worker.abort();
    delivery_worker.abort();
}

/// AC-02: A new event appears in the follower's Mastodon timeline within one
/// minute, with date and place in the text.
///
/// Spec: §5.8 AC-02, §5.4 Event, §5.6 Delivery
#[tokio::test]
async fn ac02_new_event_appears_within_one_minute_with_date_and_place() {
    use clubpub::domain::events::{create_event, EventInput};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    let app = common::debug_app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    // Short poll intervals for the workers (via the test AppState).
    app.state.inbox_poll_ms.store(50, Ordering::Relaxed);
    app.state.delivery_poll_ms.store(50, Ordering::Relaxed);
    app.state
        .federation_coalesce_secs
        .store(1, Ordering::Relaxed);
    let inbox_worker = tokio::spawn(clubpub::federation::activities::run(app.federation.clone()));
    let delivery_worker = tokio::spawn(clubpub::delivery::worker::run(app.federation.clone()));

    // A fake Mastodon account follows the club.
    let fake = common::fake::start().await;
    let follow = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/follows/1", fake.base_url),
        "type": "Follow",
        "actor": fake.actor_id,
        "object": "http://vereine.example/v/tv-musterdorf"
    })
    .to_string();
    let key_id = format!("{}#main-key", fake.actor_id);
    let response = app
        .request(common::fake::signed_post(
            "/v/tv-musterdorf/inbox",
            common::DOMAIN,
            follow.as_bytes(),
            &fake.keypair.private_key,
            &key_id,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let count = clubpub::db::actors::count_followers(&app.state.db, club_id)
            .await
            .unwrap();
        if count == 1 {
            break;
        }
        assert!(Instant::now() < deadline, "follower not stored in time");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Create an event via the domain function (the API will call this later).
    let data = app.federation.to_request_data();
    let club = clubpub::db::actors::find_actor_by_id(&app.state.db, club_id)
        .await
        .unwrap()
        .expect("club row");
    let event = create_event(
        &data,
        &club,
        &EventInput {
            name: Some("Kinderturnen".to_owned()),
            description: Some("Jeden Dienstag in der Turnhalle.".to_owned()),
            start_local: Some("2027-06-12T14:00".to_owned()),
            end_local: Some("2027-06-12T16:00".to_owned()),
            timezone: Some("Europe/Berlin".to_owned()),
            location_name: Some("Turnhalle Musterdorf".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("create_event");

    // The fake server receives Create{Event} within the test timeout.
    let deadline = Instant::now() + Duration::from_secs(30);
    let body = loop {
        let found = {
            let recorded = fake.received.lock().expect("lock");
            recorded
                .iter()
                .find(|r| {
                    serde_json::from_slice::<serde_json::Value>(&r.body)
                        .map(|v| v["type"] == "Create")
                        .unwrap_or(false)
                })
                .map(|r| r.body.clone())
        };
        if let Some(body) = found {
            break body;
        }
        assert!(Instant::now() < deadline, "no Create{{Event}} delivered");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let create: serde_json::Value = serde_json::from_slice(&body).expect("create json");
    let event_id = format!("http://vereine.example/e/{}", event.uuid);
    assert_eq!(create["id"], format!("{event_id}#create"), "§5.4.5 id");
    assert_eq!(create["type"], "Create");
    assert_eq!(create["actor"], "http://vereine.example/v/tv-musterdorf");
    assert_eq!(create["object"]["type"], "Event");
    assert_eq!(create["object"]["id"], event_id);
    assert_eq!(
        create["to"],
        serde_json::json!(["https://www.w3.org/ns/activitystreams#Public"])
    );
    assert_eq!(
        create["cc"],
        serde_json::json!(["http://vereine.example/v/tv-musterdorf/followers"])
    );
    // Date and place in the text (§5.4.3 date/place line).
    let summary = create["object"]["summary"].as_str().expect("summary");
    assert!(summary.contains("📅"), "date line in summary: {summary}");
    assert!(summary.contains("📍"), "place line in summary: {summary}");
    let content = create["object"]["content"].as_str().expect("content");
    assert!(content.contains("Jeden Dienstag"));

    inbox_worker.abort();
    delivery_worker.abort();
}

/// AC-03: A Mobilizon instance follows the relay and lists the event publicly.
///
/// Spec: §5.8 AC-03, §5.2 `/relay`, §5.5.3 Follow to relay + backfill [Conv]
#[tokio::test]
async fn ac03_mobilizon_instance_follows_relay_and_lists_event() {
    use clubpub::domain::events::{create_event, EventInput};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    let app = common::debug_app().await;
    let response = app
        .request(
            Request::get("/relay")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let relay = common::body_json(response).await;
    assert_eq!(relay["type"], "Application");

    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.state.inbox_poll_ms.store(50, Ordering::Relaxed);
    app.state.delivery_poll_ms.store(50, Ordering::Relaxed);
    app.state
        .federation_coalesce_secs
        .store(1, Ordering::Relaxed);
    let inbox_worker = tokio::spawn(clubpub::federation::activities::run(app.federation.clone()));
    let delivery_worker = tokio::spawn(clubpub::delivery::worker::run(app.federation.clone()));

    // An event exists *before* the relay follow: the backfill must list it.
    let data = app.federation.to_request_data();
    let club = clubpub::db::actors::find_actor_by_id(&app.state.db, club_id)
        .await
        .unwrap()
        .expect("club row");
    let backfilled = create_event(
        &data,
        &club,
        &EventInput {
            name: Some("Sommerfest".to_owned()),
            start_local: Some("2027-06-12T14:00".to_owned()),
            timezone: Some("Europe/Berlin".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("create_event");

    // A fake Mobilizon instance follows the relay.
    let fake = common::fake::start().await;
    let follow = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/follows/relay-1", fake.base_url),
        "type": "Follow",
        "actor": fake.actor_id,
        "object": "http://vereine.example/relay"
    })
    .to_string();
    let key_id = format!("{}#main-key", fake.actor_id);
    let response = app
        .request(common::fake::signed_post(
            "/relay/inbox",
            common::DOMAIN,
            follow.as_bytes(),
            &fake.keypair.private_key,
            &key_id,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);

    let relay_actor = clubpub::db::actors::find_actor_by_slug(&app.state.db, "relay")
        .await
        .unwrap()
        .expect("relay row");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let count = clubpub::db::actors::count_followers(&app.state.db, relay_actor.id)
            .await
            .unwrap();
        if count == 1 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "relay follower not stored in time"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Accept, then the backfill Announce of the upcoming event, by URI.
    let deadline = Instant::now() + Duration::from_secs(30);
    let event_id = format!("http://vereine.example/e/{}", backfilled.uuid);
    let announces = loop {
        let found: Vec<serde_json::Value> = {
            let recorded = fake.received.lock().expect("lock");
            recorded
                .iter()
                .filter_map(|r| serde_json::from_slice::<serde_json::Value>(&r.body).ok())
                .filter(|v| v["type"] == "Announce")
                .collect()
        };
        if !found.is_empty() {
            break found;
        }
        assert!(Instant::now() < deadline, "no backfill Announce delivered");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let announce = &announces[0];
    assert_eq!(
        announce["id"],
        format!("http://vereine.example/relay/announces/{}", backfilled.uuid)
    );
    assert_eq!(announce["actor"], "http://vereine.example/relay");
    assert_eq!(announce["object"], serde_json::json!(event_id), "by URI");
    assert_eq!(
        announce["to"],
        serde_json::json!(["https://www.w3.org/ns/activitystreams#Public"])
    );
    assert_eq!(
        announce["cc"],
        serde_json::json!(["http://vereine.example/relay/followers"])
    );
    // The Accept arrives too, before or after the Announce: the two are
    // separate deliveries, so wait for it as well.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let accepted = {
            let recorded = fake.received.lock().expect("lock");
            recorded
                .iter()
                .filter_map(|r| serde_json::from_slice::<serde_json::Value>(&r.body).ok())
                .any(|v| v["type"] == "Accept" && v["actor"] == "http://vereine.example/relay")
        };
        if accepted {
            break;
        }
        assert!(Instant::now() < deadline, "Accept for the relay Follow");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Publishing: a new public event after the follow → another Announce.
    let published = create_event(
        &data,
        &club,
        &EventInput {
            name: Some("Nikolauslauf".to_owned()),
            start_local: Some("2027-12-06T09:00".to_owned()),
            timezone: Some("Europe/Berlin".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("create_event");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let found = {
            let recorded = fake.received.lock().expect("lock");
            recorded
                .iter()
                .filter_map(|r| serde_json::from_slice::<serde_json::Value>(&r.body).ok())
                .any(|v| {
                    v["type"] == "Announce"
                        && v["id"]
                            == format!("http://vereine.example/relay/announces/{}", published.uuid)
                })
        };
        if found {
            break;
        }
        assert!(Instant::now() < deadline, "no Announce for the new event");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    inbox_worker.abort();
    delivery_worker.abort();
}

/// AC-04: A Mobilizon user follows a club and sees its events.
///
/// Spec: §5.8 AC-04, §5.4 Event (FEP-8a8e, Mobilizon fields), §5.5 Follow, §5.4.5 Outbox
#[tokio::test]
async fn ac04_mobilizon_user_follows_club_and_sees_events() {
    use clubpub::domain::events::{create_event, EventInput};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    let app = common::debug_app().await;
    let id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.state.inbox_poll_ms.store(50, Ordering::Relaxed);
    app.state.delivery_poll_ms.store(50, Ordering::Relaxed);
    app.state
        .federation_coalesce_secs
        .store(1, Ordering::Relaxed);
    let inbox_worker = tokio::spawn(clubpub::federation::activities::run(app.federation.clone()));
    let delivery_worker = tokio::spawn(clubpub::delivery::worker::run(app.federation.clone()));

    // A fake Mobilizon user follows the club.
    let fake = common::fake::start().await;
    let follow = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/follows/1", fake.base_url),
        "type": "Follow",
        "actor": fake.actor_id,
        "object": "http://vereine.example/v/tv-musterdorf"
    })
    .to_string();
    let key_id = format!("{}#main-key", fake.actor_id);
    let response = app
        .request(common::fake::signed_post(
            "/v/tv-musterdorf/inbox",
            common::DOMAIN,
            follow.as_bytes(),
            &fake.keypair.private_key,
            &key_id,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let count = clubpub::db::actors::count_followers(&app.state.db, id)
            .await
            .unwrap();
        if count == 1 {
            break;
        }
        assert!(Instant::now() < deadline, "follower not stored in time");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Create an event; the fake Mobilizon user receives Create{Event}.
    let data = app.federation.to_request_data();
    let club = clubpub::db::actors::find_actor_by_id(&app.state.db, id)
        .await
        .unwrap()
        .expect("club row");
    let event = create_event(
        &data,
        &club,
        &EventInput {
            name: Some("Kinderturnen".to_owned()),
            start_local: Some("2027-01-15T16:00".to_owned()),
            end_local: Some("2027-01-15T17:00".to_owned()),
            timezone: Some("Europe/Berlin".to_owned()),
            location_name: Some("Turnhalle Musterdorf".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("create_event");
    let uuid = event.uuid.clone();

    // Event retrievable as Event with Mobilizon fields.
    let response = app
        .request(
            Request::get(format!("/e/{uuid}"))
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let fetched = common::body_json(response).await;
    assert_eq!(fetched["type"], "Event");
    assert_eq!(fetched["joinMode"], "external");
    assert_eq!(fetched["location"]["type"], "Place");
    assert!(
        fetched.get("attachment").is_none(),
        "no Image attachments (§5.4)"
    );

    // The fake server received Create{Event} with the embedded object.
    let deadline = Instant::now() + Duration::from_secs(30);
    let event_id = format!("http://vereine.example/e/{uuid}");
    loop {
        let found = {
            let recorded = fake.received.lock().expect("lock");
            recorded
                .iter()
                .filter_map(|r| serde_json::from_slice::<serde_json::Value>(&r.body).ok())
                .any(|v| v["type"] == "Create" && v["id"] == format!("{event_id}#create"))
        };
        if found {
            break;
        }
        assert!(Instant::now() < deadline, "no Create{{Event}} delivered");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // The outbox first page contains the event (§5.4.5).
    let response = app
        .request(
            Request::get("/v/tv-musterdorf/outbox?page=1")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let page = common::body_json(response).await;
    assert_eq!(page["type"], "OrderedCollectionPage");
    assert_eq!(
        page["partOf"],
        "http://vereine.example/v/tv-musterdorf/outbox"
    );
    let items = page["orderedItems"].as_array().expect("orderedItems");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["type"], "Create");
    assert_eq!(items[0]["id"], format!("{event_id}#create"));
    assert_eq!(items[0]["object"]["type"], "Event");
    assert_eq!(items[0]["object"]["id"], event_id);
    assert_eq!(items[0]["object"]["name"], "Kinderturnen");

    // The collection document has totalItems and first.
    let response = app
        .request(
            Request::get("/v/tv-musterdorf/outbox")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let collection = common::body_json(response).await;
    assert_eq!(collection["type"], "OrderedCollection");
    assert_eq!(collection["totalItems"], 1);
    assert_eq!(
        collection["first"],
        "http://vereine.example/v/tv-musterdorf/outbox?page=1"
    );

    inbox_worker.abort();
    delivery_worker.abort();
}

/// AC-05: A reply from Mastodon lands in the club's inbox.
///
/// A signed `Create{Note}` with `inReplyTo` = an own event, sent to the
/// **shared** inbox → `202`; after the worker runs there is exactly one
/// `inbox_item` (`kind = reply`), visible via `GET /api/v1/me/inbox`
/// (checked below in the API part). Also covers: mention via `tag`,
/// addressed via `to`/`cc`, two clubs mentioned → two items, no match →
/// nothing, repeated delivery → still one item, private items,
/// `Update` by another actor → ignored, `Delete` → removed, and the
/// clarifications of §5.5.2 (tombstones are not live, suspended clubs get
/// no items).
///
/// Spec: §5.8 AC-05, §5.5.1–§5.5.2, §5.3 `inbox_item`, §5.10.5
#[tokio::test]
async fn ac05_reply_from_mastodon_lands_in_club_inbox() {
    let app = common::debug_app().await;
    let club_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let club2_id = app
        .insert_club("sv-musterdorf", "SV Musterdorf", "active")
        .await;
    let club_ap = "http://vereine.example/v/tv-musterdorf";
    let club2_ap = "http://vereine.example/v/sv-musterdorf";
    let event_uuid = "7a1b2c3d-0000-4000-8000-000000000005";
    app.insert_event(club_id, event_uuid, "Kinderturnen", "2027-01-15T16:00:00Z")
        .await;
    let event_id = format!("http://vereine.example/e/{event_uuid}");
    let fake = common::fake::start().await;
    let key_id = format!("{}#main-key", fake.actor_id);

    // Sends a signed activity to an inbox and runs the inbound worker once.
    let send = |path: &'static str, activity: serde_json::Value| {
        let app = &app;
        let fake = &fake;
        let key_id = key_id.clone();
        async move {
            let response = app
                .request(common::fake::signed_post(
                    path,
                    common::DOMAIN,
                    activity.to_string().as_bytes(),
                    &fake.keypair.private_key,
                    &key_id,
                ))
                .await;
            assert_eq!(response.status(), StatusCode::ACCEPTED, "{activity}");
            let data = app.federation.to_request_data();
            clubpub::federation::activities::process_pending(&data)
                .await
                .expect("process_pending");
        }
    };
    // A `Create{Note}` of a fake Mastodon account.
    let create = |n: u32, note: serde_json::Value| {
        serde_json::json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/statuses/{n}/activity", fake.base_url),
            "type": "Create",
            "actor": fake.actor_id,
            "object": note,
        })
    };
    let note = |n: u32, extra: serde_json::Value| {
        let mut note = serde_json::json!({
            "id": format!("{}/statuses/{n}", fake.base_url),
            "type": "Note",
            "content": format!("<p>Antwort {n}</p>"),
            "url": format!("{}/@alice/{n}", fake.base_url),
        });
        note.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        note
    };
    // The inbox items of a club straight from the database.
    let items = |club: i64| {
        let db = app.state.db.clone();
        async move {
            sqlx::query_as::<_, (i64, String, String, String, bool)>(
                "SELECT id, kind, object_id, object_json, private
                 FROM inbox_item WHERE actor_id = ? ORDER BY id",
            )
            .bind(club)
            .fetch_all(&db)
            .await
            .unwrap()
        }
    };
    let count = || async {
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM inbox_item")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
        n
    };

    // A reply via the shared inbox → exactly one item, kind = reply.
    send(
        "/inbox",
        create(
            1,
            note(
                1,
                serde_json::json!({
                    "inReplyTo": event_id,
                    "to": ["https://www.w3.org/ns/activitystreams#Public"],
                    "cc": [club_ap],
                }),
            ),
        ),
    )
    .await;
    assert_eq!(count().await, 1);
    let rows = items(club_id).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "reply", "kind (§5.5.2)");
    assert_eq!(rows[0].2, format!("{}/statuses/1", fake.base_url));
    assert!(!rows[0].4, "public reply");
    let object: serde_json::Value = serde_json::from_str(&rows[0].3).unwrap();
    assert_eq!(object["content"], "<p>Antwort 1</p>");
    assert_eq!(object["inReplyTo"], event_id);
    assert_eq!(object["url"], format!("{}/@alice/1", fake.base_url));
    assert!(items(club2_id).await.is_empty(), "routed to the owner only");

    // Repeated delivery of the same activity id → still one item
    // (duplicate at receipt §5.5.4 step 7, unique key §5.3).
    send(
        "/inbox",
        create(
            1,
            note(
                1,
                serde_json::json!({
                    "inReplyTo": event_id,
                    "to": ["https://www.w3.org/ns/activitystreams#Public"],
                }),
            ),
        ),
    )
    .await;
    // A replayed queue entry after a crash must not double the item either.
    let activity_json = {
        let payload = create(
            1,
            note(
                1,
                serde_json::json!({
                    "inReplyTo": event_id,
                    "to": ["https://www.w3.org/ns/activitystreams#Public"],
                }),
            ),
        );
        payload.to_string()
    };
    sqlx::query("INSERT INTO inbox_queue (activity_json, target_actor_id) VALUES (?, NULL)")
        .bind(&activity_json)
        .execute(&app.state.db)
        .await
        .unwrap();
    let data = app.federation.to_request_data();
    clubpub::federation::activities::process_pending(&data)
        .await
        .unwrap();
    assert_eq!(count().await, 1, "idempotent worker (§5.5.4 step 8)");

    // A mention via tag → kind = mention.
    send(
        "/v/tv-musterdorf/inbox",
        create(
            2,
            note(
                2,
                serde_json::json!({
                    "to": ["https://www.w3.org/ns/activitystreams#Public"],
                    "tag": [{ "type": "Mention", "href": club_ap }],
                }),
            ),
        ),
    )
    .await;
    let rows = items(club_id).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].1, "mention", "tag Mention routes (§5.5.2)");

    // Addressed via cc without Public → private item; as:Public counts too.
    send(
        "/inbox",
        create(3, note(3, serde_json::json!({ "cc": [club_ap] }))),
    )
    .await;
    let rows = items(club_id).await;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2].1, "mention");
    assert!(rows[2].4, "no Public in to/cc → private (§5.5.2)");
    send(
        "/inbox",
        create(
            4,
            note(4, serde_json::json!({ "to": ["as:Public", club_ap] })),
        ),
    )
    .await;
    let rows = items(club_id).await;
    assert_eq!(rows.len(), 4);
    assert!(!rows[3].4, "as:Public is Public [Conv]");

    // Two clubs mentioned → one item each (§5.5.4 routing note).
    send(
        "/inbox",
        create(
            5,
            note(
                5,
                serde_json::json!({
                    "to": ["https://www.w3.org/ns/activitystreams#Public"],
                    "tag": [
                        { "type": "Mention", "href": club_ap },
                        { "type": "Mention", "href": club2_ap }
                    ],
                }),
            ),
        ),
    )
    .await;
    assert_eq!(items(club_id).await.len(), 5);
    assert_eq!(items(club2_id).await.len(), 1, "one item per club");

    // A Note matching no club → discarded (202 above), nothing stored.
    send(
        "/inbox",
        create(
            6,
            note(6, serde_json::json!({ "to": ["https://other.example/x"] })),
        ),
    )
    .await;
    assert_eq!(count().await, 6);

    // A reply to a tombstoned event is not live → discarded.
    sqlx::query("UPDATE event SET deleted = '2026-12-15T00:00:00Z' WHERE uuid = ?")
        .bind(event_uuid)
        .execute(&app.state.db)
        .await
        .unwrap();
    send(
        "/inbox",
        create(7, note(7, serde_json::json!({ "inReplyTo": event_id }))),
    )
    .await;
    assert_eq!(count().await, 6, "tombstone is not live (§5.5.2)");
    sqlx::query("UPDATE event SET deleted = NULL WHERE uuid = ?")
        .bind(event_uuid)
        .execute(&app.state.db)
        .await
        .unwrap();

    // A suspended club receives no items (§5.5.2, decided with issue #28).
    let suspended_id = app
        .insert_club("tsv-musterdorf", "TSV Musterdorf", "suspended")
        .await;
    let suspended_ap = "http://vereine.example/v/tsv-musterdorf";
    send(
        "/inbox",
        create(
            8,
            note(
                8,
                serde_json::json!({
                    "to": ["https://www.w3.org/ns/activitystreams#Public"],
                    "tag": [{ "type": "Mention", "href": suspended_ap }],
                }),
            ),
        ),
    )
    .await;
    assert!(
        items(suspended_id).await.is_empty(),
        "suspended club gets no items"
    );
    assert_eq!(count().await, 6);

    // Update by the same actor replaces the stored content (§5.5.1).
    let updated = note(
        9,
        serde_json::json!({
            "id": format!("{}/statuses/2", fake.base_url),
            "content": "<p>Bearbeitet</p>",
        }),
    );
    let update = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/statuses/9/activity", fake.base_url),
        "type": "Update",
        "actor": fake.actor_id,
        "object": updated,
    });
    send("/inbox", update).await;
    let rows = items(club_id).await;
    let edited = rows.iter().find(|r| r.2.ends_with("/statuses/2")).unwrap();
    let object: serde_json::Value = serde_json::from_str(&edited.3).unwrap();
    assert_eq!(object["content"], "<p>Bearbeitet</p>", "Update{{Note}}");

    // An Update by another actor is ignored.
    let other = common::fake::start().await;
    let other_key_id = format!("{}#main-key", other.actor_id);
    let hijack = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/statuses/100/activity", other.base_url),
        "type": "Update",
        "actor": other.actor_id,
        "object": {
            "id": format!("{}/statuses/2", fake.base_url),
            "type": "Note",
            "content": "<p>Hijack</p>",
        },
    });
    let response = app
        .request(common::fake::signed_post(
            "/inbox",
            common::DOMAIN,
            hijack.to_string().as_bytes(),
            &other.keypair.private_key,
            &other_key_id,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let data = app.federation.to_request_data();
    clubpub::federation::activities::process_pending(&data)
        .await
        .unwrap();
    let rows = items(club_id).await;
    let edited = rows.iter().find(|r| r.2.ends_with("/statuses/2")).unwrap();
    let object: serde_json::Value = serde_json::from_str(&edited.3).unwrap();
    assert_eq!(
        object["content"], "<p>Bearbeitet</p>",
        "other actor ignored"
    );

    // Delete of the Note → the sender's items for it are removed (§5.5.1).
    let delete = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/statuses/2#delete", fake.base_url),
        "type": "Delete",
        "actor": fake.actor_id,
        "object": { "id": format!("{}/statuses/2", fake.base_url), "type": "Tombstone" },
    });
    send("/inbox", delete).await;
    let rows = items(club_id).await;
    assert!(
        !rows.iter().any(|r| r.2.ends_with("/statuses/2")),
        "Delete removes the item"
    );

    // The author's self-Delete purges its remaining items (§5.5.1).
    let self_delete = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/#delete", fake.base_url),
        "type": "Delete",
        "actor": fake.actor_id,
        "object": fake.actor_id,
    });
    send("/inbox", self_delete).await;
    assert_eq!(count().await, 0, "self-Delete purges the inbox items");

    // --- API part: the reply is visible via GET /api/v1/me/inbox ----------
    // (a fresh reply; the sender above deleted itself)
    app.insert_account(
        Some(club_id),
        "vorstand@musterdorf.example",
        "s3cure!Enough#2027",
        false,
    )
    .await;
    let login = app
        .login("vorstand@musterdorf.example", "s3cure!Enough#2027")
        .await;
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = common::TestApp::session_cookie(&login).expect("session cookie");
    send(
        "/inbox",
        create(
            20,
            note(
                20,
                serde_json::json!({
                    "inReplyTo": event_id,
                    "to": ["https://www.w3.org/ns/activitystreams#Public"],
                    "cc": [club_ap],
                }),
            ),
        ),
    )
    .await;
    let response = app.authed_get("/api/v1/me/inbox", &cookie).await;
    assert_eq!(response.status(), StatusCode::OK);
    let page = common::body_json(response).await;
    assert_eq!(page["total"], 1, "{page}");
    let item = &page["items"][0];
    assert_eq!(item["kind"], "reply");
    assert_eq!(item["private"], false);
    assert_eq!(item["read"], false);
    assert_eq!(item["author"]["id"], fake.actor_id);
    assert_eq!(item["author"]["name"], "Alice Test");
    assert_eq!(item["object_id"], format!("{}/statuses/20", fake.base_url));
    assert_eq!(item["object_url"], format!("{}/@alice/20", fake.base_url));
    assert_eq!(item["content_html"], "<p>Antwort 20</p>");
    assert_eq!(item["in_reply_to"]["type"], "event");
    assert_eq!(item["in_reply_to"]["uuid"], event_uuid);
    assert_eq!(item["in_reply_to"]["name"], "Kinderturnen");
}

/// AC-06: Updating and deleting an event reaches Mastodon and Mobilizon.
///
/// Spec: §5.8 AC-06, §5.6 Delivery (Update{Event}, Delete with Tombstone)
#[tokio::test]
async fn ac06_updating_and_deleting_an_event_is_delivered() {
    use clubpub::domain::events::{create_event, delete_event, update_event, EventInput};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    /// Waits until `fake` has received an activity of `kind` and returns its body.
    async fn wait_for(
        fake: &common::fake::FakeRemote,
        kind: &str,
        deadline: Instant,
    ) -> serde_json::Value {
        loop {
            let found = {
                let recorded = fake.received.lock().expect("lock");
                recorded
                    .iter()
                    .find(|r| {
                        serde_json::from_slice::<serde_json::Value>(&r.body)
                            .map(|v| v["type"] == kind)
                            .unwrap_or(false)
                    })
                    .map(|r| r.body.clone())
            };
            if let Some(body) = found {
                return serde_json::from_slice(&body).expect("activity json");
            }
            assert!(
                Instant::now() < deadline,
                "no {kind} delivered to {} in time",
                fake.base_url
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    let app = common::debug_app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.state.inbox_poll_ms.store(50, Ordering::Relaxed);
    app.state.delivery_poll_ms.store(50, Ordering::Relaxed);
    app.state
        .federation_coalesce_secs
        .store(1, Ordering::Relaxed);
    let inbox_worker = tokio::spawn(clubpub::federation::activities::run(app.federation.clone()));
    let delivery_worker = tokio::spawn(clubpub::delivery::worker::run(app.federation.clone()));

    // A fake Mastodon and a fake Mobilizon account follow the club.
    let mastodon = common::fake::start().await;
    let mobilizon = common::fake::start().await;
    for (n, fake) in [&mastodon, &mobilizon].iter().enumerate() {
        let follow = serde_json::json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/follows/{n}", fake.base_url),
            "type": "Follow",
            "actor": fake.actor_id,
            "object": "http://vereine.example/v/tv-musterdorf"
        })
        .to_string();
        let key_id = format!("{}#main-key", fake.actor_id);
        let response = app
            .request(common::fake::signed_post(
                "/v/tv-musterdorf/inbox",
                common::DOMAIN,
                follow.as_bytes(),
                &fake.keypair.private_key,
                &key_id,
            ))
            .await;
        assert_eq!(response.status(), StatusCode::ACCEPTED);
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let count = clubpub::db::actors::count_followers(&app.state.db, club_id)
            .await
            .unwrap();
        if count == 2 {
            break;
        }
        assert!(Instant::now() < deadline, "followers not stored in time");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let data = app.federation.to_request_data();
    let club = clubpub::db::actors::find_actor_by_id(&app.state.db, club_id)
        .await
        .unwrap()
        .expect("club row");
    let event = create_event(
        &data,
        &club,
        &EventInput {
            name: Some("Kinderturnen".to_owned()),
            start_local: Some("2027-06-12T14:00".to_owned()),
            end_local: Some("2027-06-12T16:00".to_owned()),
            timezone: Some("Europe/Berlin".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("create_event");
    let event_id = format!("http://vereine.example/e/{}", event.uuid);

    // Update: sequence + 1, coalesced Update{Event} with a new `updated`.
    let updated = update_event(
        &data,
        &club,
        &event.uuid,
        &EventInput {
            name: Some("Kinderturnen (neu)".to_owned()),
            description: Some("Verlegter Termin.".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("update_event");
    assert_eq!(updated.sequence, 1, "sequence incremented (§5.4.5)");
    let updated_at = updated.updated.clone().expect("updated set");

    let deadline = Instant::now() + Duration::from_secs(30);
    for fake in [&mastodon, &mobilizon] {
        let update = wait_for(fake, "Update", deadline).await;
        assert_eq!(update["id"], format!("{event_id}#update-1"), "§5.4.5 id");
        assert_eq!(update["type"], "Update");
        assert_eq!(update["object"]["type"], "Event");
        assert_eq!(update["object"]["id"], event_id);
        assert_eq!(
            update["object"]["updated"],
            serde_json::json!(updated_at),
            "strictly increasing updated (§5.4.3)"
        );
        assert_eq!(update["object"]["name"], "Kinderturnen (neu)");
    }

    // Delete: Delete with Tombstone to both followers.
    delete_event(&data, &club, &event.uuid)
        .await
        .expect("delete_event");
    let deadline = Instant::now() + Duration::from_secs(30);
    for fake in [&mastodon, &mobilizon] {
        let delete = wait_for(fake, "Delete", deadline).await;
        assert_eq!(delete["id"], format!("{event_id}#delete"), "§5.4.5 id");
        assert_eq!(delete["type"], "Delete");
        assert_eq!(delete["object"]["type"], "Tombstone");
        assert_eq!(delete["object"]["formerType"], "Event");
        assert_eq!(delete["object"]["id"], event_id);
        assert!(delete["object"]["deleted"].is_string());
    }

    inbox_worker.abort();
    delivery_worker.abort();
}

/// AC-07: The map shows all active clubs and upcoming events, filterable by
/// category and date.
///
/// Spec: §5.8 AC-07, §5.2 `/map.geojson`, §4 F-04
#[tokio::test]
async fn ac07_map_shows_active_clubs_and_upcoming_events_filterable() {
    let app = common::app().await;
    let active = app
        .insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    app.insert_club("waiting", "Not yet approved", "pending")
        .await;
    app.insert_club("suspended", "Suspended Club", "suspended")
        .await;
    // Event within the default 90-day window and one in the past.
    let soon = (chrono::Utc::now() + chrono::Duration::days(20))
        .format("%Y-%m-%dT10:00:00Z")
        .to_string();
    app.insert_event(active, "uuid-future", "Upcoming", &soon)
        .await;
    app.insert_event(active, "uuid-past", "Past", "2000-01-01T10:00:00Z")
        .await;

    let response = app.get("/map.geojson").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/geo+json; charset=utf-8"
    );
    let etag = response.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    let geojson = common::body_json(response).await;
    assert_eq!(geojson["type"], "FeatureCollection");
    let text = geojson.to_string();
    assert!(text.contains("TV Musterdorf"));
    assert!(text.contains("Upcoming"));
    assert!(!text.contains("Not yet approved"));
    assert!(!text.contains("Suspended Club"));
    assert!(!text.contains("Past"));

    // Filters (parameters per §5.9.1, decided Q-04): category, date, place.
    let response = app.get("/map.geojson?category=sports").await;
    assert_eq!(response.status(), StatusCode::OK);
    let response = app.get("/map.geojson?category=nope").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let from = (chrono::Utc::now() - chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();
    let to = (chrono::Utc::now() + chrono::Duration::days(10))
        .format("%Y-%m-%d")
        .to_string();
    let response = app.get(&format!("/map.geojson?from={from}&to={to}")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let geojson = common::body_json(response).await;
    assert!(
        !geojson.to_string().contains("Upcoming"),
        "outside the window"
    );
    let response = app.get("/map.geojson?place=nowhere").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        common::body_json(response).await["features"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // 304 on a matching If-None-Match.
    let response = app
        .request(
            Request::get("/map.geojson")
                .header(header::IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
}

/// AC-08: The iCal feed can be subscribed to in a calendar.
///
/// Spec: §5.8 AC-08, §5.2 Feeds, §4 F-05
#[tokio::test]
async fn ac08_ical_feed_can_be_subscribed() {
    use clubpub::domain::events::{
        cancel_event, create_event, delete_event, update_event, EventInput,
    };

    let app = common::app().await;
    let id = app
        .insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let data = app.federation.to_request_data();
    let club = clubpub::db::actors::find_actor_by_id(&app.state.db, id)
        .await
        .unwrap()
        .expect("club row");
    // Within the default iCal window (today - 30 d .. today + 365 d).
    let start_local = (chrono::Utc::now() + chrono::Duration::days(100))
        .with_timezone(&chrono_tz::Europe::Berlin)
        .format("%Y-%m-%dT14:00")
        .to_string();
    let event = create_event(
        &data,
        &club,
        &EventInput {
            name: Some("Kinderturnen".to_owned()),
            description: Some("Jeden Dienstag in der Turnhalle.".to_owned()),
            start_local: Some(start_local),
            timezone: Some("Europe/Berlin".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("create_event");
    let uuid = event.uuid.clone();

    let unfold = |ics: &str| icalendar::parser::unfold(ics);

    for uri in ["/events.ics", "/v/tv-musterdorf.ics"] {
        let response = app.get(uri).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        assert!(response.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/calendar"));
        let ics = common::body_string(response).await;
        // RFC 5545: CRLF line endings, required properties
        assert!(ics.starts_with("BEGIN:VCALENDAR\r\n"), "{uri}");
        assert!(ics.contains("VERSION:2.0\r\n"));
        assert!(ics.contains("PRODID:"));
        assert!(ics.contains("BEGIN:VEVENT\r\n"));
        assert!(ics.contains("UID:"));
        assert!(ics.contains("DTSTAMP:"));
        assert!(ics.contains("SUMMARY:Kinderturnen\r\n"));
        assert!(ics.trim_end().ends_with("END:VCALENDAR"));
        // Parses with a real iCal parser (test dev-dependency, ADR 0016).
        let unfolded = unfold(&ics);
        let cal = icalendar::parser::read_calendar(&unfolded).expect("parses as iCal");
        let vevents: Vec<_> = cal
            .components
            .iter()
            .filter(|c| c.name.as_str() == "VEVENT")
            .collect();
        assert_eq!(vevents.len(), 1, "{uri}");
        let uid = vevents[0]
            .properties
            .iter()
            .find(|p| p.name.as_str() == "UID")
            .expect("UID")
            .val
            .as_str()
            .to_owned();
        assert_eq!(
            uid,
            format!("{uuid}@vereine.example"),
            "immutable UID (§5.9.4)"
        );
    }

    // An edit keeps the UID but grows SEQUENCE.
    update_event(
        &data,
        &club,
        &uuid,
        &EventInput {
            name: Some("Kinderturnen (neu)".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("update_event");
    let response = app.get("/events.ics").await;
    let ics = common::body_string(response).await;
    let unfolded = unfold(&ics);
    let cal = icalendar::parser::read_calendar(&unfolded).expect("parses");
    let vevent = cal
        .components
        .iter()
        .find(|c| c.name.as_str() == "VEVENT")
        .unwrap();
    let get = |n: &str| {
        vevent
            .properties
            .iter()
            .find(|p| p.name.as_str() == n)
            .map(|p| p.val.as_str().to_owned())
    };
    assert_eq!(
        get("UID").as_deref(),
        Some(format!("{uuid}@vereine.example").as_str())
    );
    assert_eq!(
        get("SEQUENCE").as_deref(),
        Some("1"),
        "SEQUENCE grows on edit"
    );
    assert_eq!(get("SUMMARY").as_deref(), Some("Kinderturnen (neu)"));

    // Cancelling keeps the event with STATUS:CANCELLED (§5.9.4).
    cancel_event(&data, &club, &uuid)
        .await
        .expect("cancel_event");
    let response = app.get("/events.ics").await;
    let ics = common::body_string(response).await;
    assert!(
        ics.contains("STATUS:CANCELLED"),
        "cancelled stays with STATUS:CANCELLED"
    );

    // Deleting removes it from the feed.
    delete_event(&data, &club, &uuid)
        .await
        .expect("delete_event");
    let response = app.get("/events.ics").await;
    let ics = common::body_string(response).await;
    assert!(
        !ics.contains(&format!("UID:{uuid}@")),
        "deleted event disappears"
    );

    // A long German description folds at 75 octets on UTF-8 boundaries.
    let long_event = create_event(
        &data,
        &club,
        &EventInput {
            name: Some("Vereinsfest".to_owned()),
            description: Some("äöüß ".repeat(60)),
            start_local: Some(
                (chrono::Utc::now() + chrono::Duration::days(110))
                    .with_timezone(&chrono_tz::Europe::Berlin)
                    .format("%Y-%m-%dT14:00")
                    .to_string(),
            ),
            timezone: Some("Europe/Berlin".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("create_event");
    let response = app.get("/events.ics").await;
    let ics = common::body_string(response).await;
    for line in ics.split("\r\n") {
        assert!(line.len() <= 75, "folded at 75 octets: {}", line.len());
    }
    let unfolded = unfold(&ics);
    let cal = icalendar::parser::read_calendar(&unfolded).expect("parses after unfold");
    let vevent = cal
        .components
        .iter()
        .find(|c| {
            c.name.as_str() == "VEVENT"
                && c.properties.iter().any(|p| {
                    p.name.as_str() == "UID" && p.val.as_str().starts_with(&long_event.uuid)
                })
        })
        .expect("long event present");
    let desc = vevent
        .properties
        .iter()
        .find(|p| p.name.as_str() == "DESCRIPTION")
        .expect("DESCRIPTION")
        .val
        .as_str();
    assert!(desc.contains("äöüß"), "UTF-8 survived folding + unfold");
}

/// AC-09: Unsigned or incorrectly signed requests to the inbox are rejected
/// with 401; a correctly signed request from a (fake) Mastodon account is
/// accepted with 202.
///
/// Spec: §5.8 AC-09, §5.5.4 step 4 (HTTP Signatures, draft-cavage [Conv])
#[tokio::test]
async fn ac09_unsigned_or_badly_signed_inbox_requests_return_401() {
    // debug = true: the fake remote server on http://localhost is reachable.
    let app = common::debug_app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let follow = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": "https://mastodon.example/follows/1",
        "type": "Follow",
        "actor": "https://mastodon.example/users/alice",
        "object": "http://vereine.example/v/tv-musterdorf"
    })
    .to_string();

    // Unsigned, to club inbox, shared inbox and relay inbox
    for uri in ["/v/tv-musterdorf/inbox", "/inbox", "/relay/inbox"] {
        let response = app
            .request(
                Request::post(uri)
                    .header(header::CONTENT_TYPE, ACTIVITY_JSON)
                    .body(Body::from(follow.clone()))
                    .unwrap(),
            )
            .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");
    }

    // Badly signed: Signature header with an invalid signature (and a Date
    // outside the ±1 h window, and no Digest) → 401 at the pre-checks.
    let response = app
        .request(
            Request::post("/inbox")
                .header(header::CONTENT_TYPE, ACTIVITY_JSON)
                .header(header::DATE, "Sat, 12 Dec 2026 12:00:00 GMT")
                .header(
                    "signature",
                    r#"keyId="https://mastodon.example/users/alice#main-key",algorithm="rsa-sha256",headers="(request-target) host date digest",signature="AAAA""#,
                )
                .body(Body::from(follow))
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    // Correctly signed by the fake server's actor → 202, and the activity is
    // queued (§5.5.4 step 8).
    let fake = common::fake::start().await;
    let signed_follow = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/follows/1", fake.base_url),
        "type": "Follow",
        "actor": fake.actor_id,
        "object": "http://vereine.example/v/tv-musterdorf"
    })
    .to_string();
    let key_id = format!("{}#main-key", fake.actor_id);
    let response = app
        .request(common::fake::signed_post(
            "/v/tv-musterdorf/inbox",
            common::DOMAIN,
            signed_follow.as_bytes(),
            &fake.keypair.private_key,
            &key_id,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let (queue,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM inbox_queue")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(queue, 1);
}

/// AC-10: installation on a fresh server with binary, configuration file
/// and Caddy in under 15 minutes – `docs/install.md` is the guide; the
/// stopwatch run on a fresh server is manual, this test checks the
/// automatable prerequisites (guide exists, is linked from the README,
/// names the Caddyfile, healthz, admin/club creation, backup and restore).
///
/// Spec: §5.8 AC-10, §5.7.4, §5.7.5
#[tokio::test]
async fn ac10_installation_in_under_15_minutes() {
    let readme = include_str!("../README.md");
    assert!(
        readme.contains("docs/install.md"),
        "README links the install guide"
    );
    let install = include_str!("../docs/install.md");
    for needle in [
        "Caddyfile",
        "/healthz",
        "admin create",
        "club create",
        "backup",
        "Restore",
        "systemd",
        "ufw",
        "timedatectl",
    ] {
        assert!(install.contains(needle), "install.md must cover {needle:?}");
    }
}

/// AC-11: The relay is discoverable via NodeInfo (FEP-2677) and WebFinger; a relay Follow gets Accept and one Announce per upcoming event.
///
/// Spec: §5.8 AC-11, §5.2, §5.5.3
#[tokio::test]
async fn ac11_relay_is_discoverable_and_backfills_on_follow() {
    use clubpub::domain::events::{create_event, EventInput};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    let app = common::debug_app().await;

    // Discovery via NodeInfo: Content-Type application/json and the FEP-2677
    // Application link to /relay.
    let response = app.get("/.well-known/nodeinfo").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/json",
        "Mobilizon rejects other types"
    );
    let doc = common::body_json(response).await;
    let links = doc["links"].as_array().expect("links");
    let relay_link = links
        .iter()
        .find(|l| l["rel"] == "https://www.w3.org/ns/activitystreams#Application")
        .expect("FEP-2677 link");
    assert_eq!(relay_link["href"], "http://vereine.example/relay");

    // Discovery via WebFinger acct:relay@domain.
    let response = app
        .get("/.well-known/webfinger?resource=acct:relay@vereine.example")
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let jrd = common::body_json(response).await;
    assert_eq!(jrd["subject"], "acct:relay@vereine.example");
    let self_link = jrd["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["rel"] == "self")
        .expect("self link");
    assert_eq!(self_link["type"], ACTIVITY_JSON);
    assert_eq!(self_link["href"], "http://vereine.example/relay");

    // One upcoming public event exists before the follow.
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.state.inbox_poll_ms.store(50, Ordering::Relaxed);
    app.state.delivery_poll_ms.store(50, Ordering::Relaxed);
    app.state
        .federation_coalesce_secs
        .store(1, Ordering::Relaxed);
    let inbox_worker = tokio::spawn(clubpub::federation::activities::run(app.federation.clone()));
    let delivery_worker = tokio::spawn(clubpub::delivery::worker::run(app.federation.clone()));
    let data = app.federation.to_request_data();
    let club = clubpub::db::actors::find_actor_by_id(&app.state.db, club_id)
        .await
        .unwrap()
        .expect("club row");
    let event = create_event(
        &data,
        &club,
        &EventInput {
            name: Some("Sommerfest".to_owned()),
            start_local: Some("2027-06-12T14:00".to_owned()),
            timezone: Some("Europe/Berlin".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("create_event");

    // A relay Follow gets an Accept and one Announce (by URI) per upcoming
    // public event (§5.5.3 backfill).
    let fake = common::fake::start().await;
    let follow = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/follows/relay-1", fake.base_url),
        "type": "Follow",
        "actor": fake.actor_id,
        "object": "http://vereine.example/relay"
    })
    .to_string();
    let key_id = format!("{}#main-key", fake.actor_id);
    let response = app
        .request(common::fake::signed_post(
            "/relay/inbox",
            common::DOMAIN,
            follow.as_bytes(),
            &fake.keypair.private_key,
            &key_id,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);

    let deadline = Instant::now() + Duration::from_secs(30);
    let event_id = format!("http://vereine.example/e/{}", event.uuid);
    loop {
        let (accepts, announces): (Vec<_>, Vec<_>) = {
            let recorded = fake.received.lock().expect("lock");
            recorded
                .iter()
                .filter_map(|r| serde_json::from_slice::<serde_json::Value>(&r.body).ok())
                .partition(|v| v["type"] == "Accept")
        };
        let announces: Vec<_> = announces
            .into_iter()
            .filter(|v| v["type"] == "Announce")
            .collect();
        if !accepts.is_empty() && announces.iter().any(|a| a["object"] == event_id) {
            let announce = announces
                .iter()
                .find(|a| a["object"] == event_id)
                .expect("backfill announce");
            assert_eq!(
                announce["id"],
                format!("http://vereine.example/relay/announces/{}", event.uuid)
            );
            assert_eq!(announce["actor"], "http://vereine.example/relay");
            assert_eq!(
                announce["to"],
                serde_json::json!(["https://www.w3.org/ns/activitystreams#Public"])
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no Accept + backfill Announce in time (accepts: {}, announces: {})",
            accepts.len(),
            announces.len()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    inbox_worker.abort();
    delivery_worker.abort();
}

/// AC-12: Every outgoing Event passes the §5.4.3 validator (enums, name, endTime, Public in to, floats, summary).
/// Covers all four time cases, all three statuses, with and without own location.
///
/// Spec: §5.8 AC-12, §5.4.3
#[tokio::test]
async fn ac12_outgoing_event_matches_mobilizon_and_mastodon_rules() {
    use clubpub::federation::objects::{event_object, validate_event_object, PUBLIC};

    let dir = tempfile::tempdir().unwrap();
    let config = common::base_config(dir.path());
    let club = common::test_actor_row();

    // The four time cases of §5.4.3 (Europe/Berlin, UTC storage).
    let cases = [
        ("2027-06-12T12:00:00Z", Some("2027-06-12T16:00:00Z"), false), // same day with end
        ("2027-06-12T12:00:00Z", None, false),                         // no end
        ("2027-06-11T22:00:00Z", Some("2027-06-12T22:00:00Z"), true),  // all day
        ("2027-06-12T12:00:00Z", Some("2027-06-13T16:00:00Z"), false), // several days
    ];
    for (i, (start, end, all_day)) in cases.iter().enumerate() {
        for status in ["scheduled", "cancelled", "postponed"] {
            for own_location in [true, false] {
                let mut event = common::test_event_row(
                    &format!("uuid-{i}-{status}-{own_location}"),
                    start,
                    *end,
                    *all_day,
                );
                event.status = status.to_owned();
                if status == "postponed" {
                    event.previous_start_time = Some(start.to_string());
                }
                if !own_location {
                    event.location_name = None;
                    event.street = None;
                    event.postal_code = None;
                    event.locality = None;
                    event.lat = None;
                    event.lon = None;
                }
                let object = event_object(&event, &club, &config).expect("event_object");
                let value = serde_json::to_value(&object).expect("serialize");
                let errors = validate_event_object(&value);
                assert!(
                    errors.is_empty(),
                    "case {i} status {status} own_location {own_location}: {errors:?}"
                );
                assert_eq!(value["type"], "Event");
                assert_eq!(value["to"], serde_json::json!([PUBLIC]));
                assert_eq!(
                    value["attributedTo"],
                    "https://vereine.example/v/tv-musterdorf"
                );
                assert_eq!(
                    value["cc"],
                    serde_json::json!(["https://vereine.example/v/tv-musterdorf/followers"])
                );
            }
        }
    }

    // The §5.4.3 example values exactly.
    let event = common::test_event_row(
        "3f6c1a9e-6b0e-4d5e-9a3c-2b1f0c9d8e7a",
        "2027-06-12T12:00:00Z",
        Some("2027-06-12T16:00:00Z"),
        false,
    );
    let value = serde_json::to_value(event_object(&event, &club, &config).unwrap()).unwrap();
    assert_eq!(
        value["id"],
        "https://vereine.example/e/3f6c1a9e-6b0e-4d5e-9a3c-2b1f0c9d8e7a"
    );
    assert_eq!(
        value["url"],
        "https://vereine.example/termin/3f6c1a9e-6b0e-4d5e-9a3c-2b1f0c9d8e7a"
    );
    assert_eq!(value["uuid"], "3f6c1a9e-6b0e-4d5e-9a3c-2b1f0c9d8e7a");
    assert_eq!(value["name"], "Sommerfest 2027");
    assert_eq!(value["startTime"], "2027-06-12T14:00:00+02:00");
    assert_eq!(value["endTime"], "2027-06-12T18:00:00+02:00");
    assert_eq!(value["timezone"], "Europe/Berlin");
    assert_eq!(value["isAllDayEvent"], false);
    assert_eq!(value["status"], "CONFIRMED");
    assert_eq!(value["ical:status"], "CONFIRMED");
    assert_eq!(value["eventStatus"], "EventScheduled");
    assert_eq!(value["category"], "SPORTS");
    assert_eq!(value["inLanguage"], "de");
    assert_eq!(value["joinMode"], "external");
    assert_eq!(
        value["externalParticipationUrl"],
        "https://vereine.example/termin/3f6c1a9e-6b0e-4d5e-9a3c-2b1f0c9d8e7a"
    );
    assert_eq!(value["anonymousParticipationEnabled"], false);
    assert_eq!(value["repliesModerationOption"], "allow_all");
    assert_eq!(value["commentsEnabled"], true);
    assert_eq!(value["isOnline"], false);
    assert_eq!(value["draft"], false);
    assert_eq!(value["sensitive"], false);
    assert_eq!(value["mediaType"], "text/html");
    assert_eq!(value["tag"], serde_json::json!([]));
    assert_eq!(value["published"], "2027-05-01T10:00:00Z");
    assert_eq!(
        value["summary"],
        "<p>📅 Sa, 12.06.2027, 14:00–18:00 Uhr<br>📍 Turnhalle Musterdorf, Hauptstr. 1, 66123 Musterdorf</p>"
    );
    assert_eq!(
        value["content"],
        "<p>📅 Sa, 12.06.2027, 14:00–18:00 Uhr<br>📍 Turnhalle Musterdorf, Hauptstr. 1, 66123 Musterdorf</p><p>Kaffee, Kuchen, Kinderturnen.</p>"
    );
    assert_eq!(value["contentMap"]["de"], value["content"]);
    assert_eq!(value["location"]["type"], "Place");
    assert_eq!(value["location"]["name"], "Turnhalle Musterdorf");
    assert_eq!(value["location"]["latitude"], 49.23);
    assert_eq!(value["location"]["longitude"], 7.0);
    assert_eq!(
        value["location"]["address"],
        serde_json::json!({
            "type": "PostalAddress",
            "streetAddress": "Hauptstr. 1",
            "postalCode": "66123",
            "addressLocality": "Musterdorf",
            "addressRegion": "Saarland",
            "addressCountry": "DE"
        })
    );

    // No end → endTime 23:59:59 local; all-day → isAllDayEvent + both at 00:00/23:59:59.
    let event = common::test_event_row("u-noend", "2027-06-12T12:00:00Z", None, false);
    let value = serde_json::to_value(event_object(&event, &club, &config).unwrap()).unwrap();
    assert_eq!(value["endTime"], "2027-06-12T23:59:59+02:00");
    let event = common::test_event_row(
        "u-allday",
        "2027-06-11T22:00:00Z",
        Some("2027-06-12T22:00:00Z"),
        true,
    );
    let value = serde_json::to_value(event_object(&event, &club, &config).unwrap()).unwrap();
    assert_eq!(value["startTime"], "2027-06-12T00:00:00+02:00");
    assert_eq!(value["endTime"], "2027-06-12T23:59:59+02:00");
    assert_eq!(value["isAllDayEvent"], true);

    // Postponed: status TENTATIVE/EventPostponed + previousStartTime.
    let mut event = common::test_event_row("u-post", "2027-06-19T12:00:00Z", None, false);
    event.status = "postponed".to_owned();
    event.previous_start_time = Some("2027-06-12T12:00:00Z".to_owned());
    let value = serde_json::to_value(event_object(&event, &club, &config).unwrap()).unwrap();
    assert_eq!(value["status"], "TENTATIVE");
    assert_eq!(value["eventStatus"], "EventPostponed");
    assert_eq!(value["previousStartTime"], "2027-06-12T14:00:00+02:00");
    assert!(value["summary"]
        .as_str()
        .unwrap()
        .contains("⏳ Verschoben (bisher: Sa, 12.06.2027, 14:00 Uhr)"));

    // Club fallback: event without own location gets the club's address and
    // coordinates (but no location_name).
    let mut event = common::test_event_row("u-fallback", "2027-06-12T12:00:00Z", None, false);
    event.location_name = None;
    event.street = None;
    event.postal_code = None;
    event.locality = None;
    event.lat = None;
    event.lon = None;
    let value = serde_json::to_value(event_object(&event, &club, &config).unwrap()).unwrap();
    assert_eq!(value["location"]["name"], serde_json::Value::Null);
    assert_eq!(value["location"]["latitude"], 49.23);
    assert_eq!(value["location"]["address"]["streetAddress"], "Hauptstr. 1");
    assert!(validate_event_object(&value).is_empty());
}

/// AC-13: Deleting an event delivers Delete with Tombstone; GET /e/{uuid} answers 410.
///
/// Spec: §5.8 AC-13, §5.2, §5.6
#[tokio::test]
async fn ac13_deleted_event_is_tombstoned_and_answers_410() {
    use clubpub::domain::events::{create_event, delete_event, EventInput};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    let app = common::debug_app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.state.inbox_poll_ms.store(50, Ordering::Relaxed);
    app.state.delivery_poll_ms.store(50, Ordering::Relaxed);
    app.state
        .federation_coalesce_secs
        .store(1, Ordering::Relaxed);
    let inbox_worker = tokio::spawn(clubpub::federation::activities::run(app.federation.clone()));
    let delivery_worker = tokio::spawn(clubpub::delivery::worker::run(app.federation.clone()));

    let fake = common::fake::start().await;
    let follow = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/follows/1", fake.base_url),
        "type": "Follow",
        "actor": fake.actor_id,
        "object": "http://vereine.example/v/tv-musterdorf"
    })
    .to_string();
    let key_id = format!("{}#main-key", fake.actor_id);
    let response = app
        .request(common::fake::signed_post(
            "/v/tv-musterdorf/inbox",
            common::DOMAIN,
            follow.as_bytes(),
            &fake.keypair.private_key,
            &key_id,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let count = clubpub::db::actors::count_followers(&app.state.db, club_id)
            .await
            .unwrap();
        if count == 1 {
            break;
        }
        assert!(Instant::now() < deadline, "follower not stored in time");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let data = app.federation.to_request_data();
    let club = clubpub::db::actors::find_actor_by_id(&app.state.db, club_id)
        .await
        .unwrap()
        .expect("club row");
    let event = create_event(
        &data,
        &club,
        &EventInput {
            name: Some("Kinderturnen".to_owned()),
            start_local: Some("2027-06-12T14:00".to_owned()),
            timezone: Some("Europe/Berlin".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("create_event");
    delete_event(&data, &club, &event.uuid)
        .await
        .expect("delete_event");

    // The Delete with Tombstone is delivered to the follower (§5.6).
    let event_id = format!("http://vereine.example/e/{}", event.uuid);
    let deadline = Instant::now() + Duration::from_secs(30);
    let body = loop {
        let found = {
            let recorded = fake.received.lock().expect("lock");
            recorded
                .iter()
                .find(|r| {
                    serde_json::from_slice::<serde_json::Value>(&r.body)
                        .map(|v| v["type"] == "Delete")
                        .unwrap_or(false)
                })
                .map(|r| r.body.clone())
        };
        if let Some(body) = found {
            break body;
        }
        assert!(Instant::now() < deadline, "no Delete delivered");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let delete: serde_json::Value = serde_json::from_slice(&body).expect("delete json");
    assert_eq!(delete["id"], format!("{event_id}#delete"));
    assert_eq!(delete["object"]["type"], "Tombstone");
    assert_eq!(delete["object"]["formerType"], "Event");
    assert_eq!(delete["object"]["id"], event_id);

    // GET /e/{uuid} answers 410 with a Tombstone for AS2 clients (§5.2).
    let response = app
        .request(
            Request::get(format!("/e/{}", event.uuid))
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::GONE);
    let tombstone = common::body_json(response).await;
    assert_eq!(tombstone["type"], "Tombstone");
    assert_eq!(tombstone["formerType"], "Event");
    assert_eq!(tombstone["id"], event_id);
    assert!(tombstone["deleted"].is_string());

    inbox_worker.abort();
    delivery_worker.abort();
}

/// AC-14: Receive pipeline: 413, 401 on Date skew, 403 for blocked domains, duplicates once, unknown self-Delete 202.
///
/// Spec: §5.8 AC-14, §5.5.4
#[tokio::test]
async fn ac14_receive_pipeline_limits_and_duplicates() {
    use clubpub::db::blocks::insert_domain_block;

    let app = common::debug_app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let fake = common::fake::start().await;
    let club = "http://vereine.example/v/tv-musterdorf";
    let key_id = format!("{}#main-key", fake.actor_id);
    let follow = |n: u64| {
        serde_json::json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/follows/{n}", fake.base_url),
            "type": "Follow",
            "actor": fake.actor_id,
            "object": club,
        })
        .to_string()
    };

    // Correctly signed Follow → 202; the same id again → 202, stored once.
    for _ in 0..2 {
        let response = app
            .request(common::fake::signed_post(
                "/v/tv-musterdorf/inbox",
                common::DOMAIN,
                follow(1).as_bytes(),
                &fake.keypair.private_key,
                &key_id,
            ))
            .await;
        assert_eq!(response.status(), StatusCode::ACCEPTED);
    }
    let (received,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM received_activity")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let (queue,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM inbox_queue")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(received, 1, "duplicate id stored once (§5.5.4 step 7)");
    assert_eq!(queue, 1);

    // 413: body larger than 200 KiB (§5.12, §5.5.4 step 2).
    let big = "x".repeat(201 * 1024);
    let response = app
        .request(
            Request::post("/inbox")
                .header(header::CONTENT_TYPE, ACTIVITY_JSON)
                .body(Body::from(big))
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // 401 on Date skew: signed with a Date two hours in the past.
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 3600);
    let response = app
        .request(common::fake::signed_post_with_date(
            "/inbox",
            common::DOMAIN,
            follow(2).as_bytes(),
            &fake.keypair.private_key,
            &key_id,
            old,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    // Unknown self-Delete → 202 without a fetch (step 3, [Conv: Mastodon]).
    let bob = format!("{}/users/bob", fake.base_url);
    let delete = serde_json::json!({
        "id": format!("{}/activities/delete/1", fake.base_url),
        "type": "Delete",
        "actor": bob,
        "object": bob,
    })
    .to_string();
    let response = app
        .request(common::fake::signed_post(
            "/inbox",
            common::DOMAIN,
            delete.as_bytes(),
            &fake.keypair.private_key,
            &key_id,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let (remote,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM remote_actor WHERE id = ?")
        .bind(&bob)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(remote, 0, "no fetch for unknown self-Delete");

    // 403 for a blocked domain: keyId host `localhost` on the blocklist →
    // rejected in step 1, before the body is read.
    insert_domain_block(&app.state.db, "localhost", Some("spam"), None, None)
        .await
        .unwrap();
    let response = app
        .request(common::fake::signed_post(
            "/inbox",
            common::DOMAIN,
            follow(3).as_bytes(),
            &fake.keypair.private_key,
            &key_id,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

/// AC-15: Delivery retries 5xx per schedule, ends on 4xx, defers degraded hosts, releases on success.
///
/// A fake remote answers `POST /flaky` with 500 until switched to 202. After
/// 5 consecutive host failures the host is degraded: further jobs wait (no
/// request, no attempt used) until `next_probe_at`; then exactly one probe is
/// sent, and its success releases the waiting jobs within 10 minutes.
///
/// Spec: §5.8 AC-15, §5.6
#[tokio::test]
async fn ac15_delivery_retries_and_host_health() {
    use clubpub::db::hosts;
    use clubpub::db::models::DeliveryJob;
    use clubpub::db::queue::enqueue_delivery_job;

    let app = common::debug_app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let fake = common::fake::start().await;
    let payload = r#"{"type":"Create","actor":"http://vereine.example/v/tv-musterdorf"}"#;
    let db = &app.state.db;

    async fn run_once(app: &common::TestApp) {
        let data = app.federation.to_request_data();
        clubpub::delivery::worker::process_due_jobs(&data)
            .await
            .expect("process_due_jobs");
    }
    async fn jobs(db: &sqlx::SqlitePool) -> Vec<DeliveryJob> {
        sqlx::query_as::<_, DeliveryJob>("SELECT * FROM delivery_job ORDER BY id")
            .fetch_all(db)
            .await
            .unwrap()
    }
    async fn make_due(db: &sqlx::SqlitePool) {
        sqlx::query(
            "UPDATE delivery_job SET next_attempt_at = '2000-01-01T00:00:00Z' WHERE status = 'pending'",
        )
        .execute(db)
        .await
        .unwrap();
    }
    async fn enqueue(db: &sqlx::SqlitePool, club_id: i64, n: usize, inbox: &str, payload: &str) {
        enqueue_delivery_job(
            db,
            club_id,
            &format!("http://vereine.example/v/tv-musterdorf#ac15-{n}"),
            inbox,
            payload,
        )
        .await
        .unwrap();
    }
    let seconds_from_now = |ts: &str| {
        (chrono::DateTime::parse_from_rfc3339(ts)
            .unwrap()
            .with_timezone(&chrono::Utc)
            - chrono::Utc::now())
        .num_seconds()
    };

    // 5xx is retried per the schedule: attempt 2 after 1 min (±20 %).
    enqueue(db, club_id, 1, &fake.flaky_url, payload).await;
    run_once(&app).await;
    let j = &jobs(db).await[0];
    assert_eq!((j.status.as_str(), j.attempts), ("pending", 1));
    let wait = seconds_from_now(&j.next_attempt_at);
    assert!((45..=73).contains(&wait), "retry after ≈1 min: {wait}s");

    // 4xx (except 408, 425, 429) ends the job and does not count for the host.
    enqueue(
        db,
        club_id,
        2,
        &format!("{}/fail/404", fake.base_url),
        payload,
    )
    .await;
    run_once(&app).await;
    assert_eq!(jobs(db).await[1].status, "failed");
    let health = hosts::find(db, "localhost").await.unwrap().unwrap();
    assert_eq!(
        health.consecutive_failures, 1,
        "404 does not penalise the host"
    );

    // Four more host failures → 5 consecutive: the host is degraded and the
    // first probe is due after 1 h.
    for n in 3..=6 {
        enqueue(db, club_id, n, &fake.flaky_url, payload).await;
    }
    make_due(db).await;
    run_once(&app).await;
    let health = hosts::find(db, "localhost").await.unwrap().unwrap();
    assert!(health.consecutive_failures >= 5, "{health:?}");
    assert!(health.degraded());
    let probe_wait = seconds_from_now(health.next_probe_at.as_deref().unwrap());
    assert!((3590..=3600).contains(&probe_wait), "first probe after 1 h");

    // Further jobs for that host wait for the probe: no request, no attempt.
    enqueue(db, club_id, 7, &fake.flaky_url, payload).await;
    make_due(db).await;
    let sent_before = fake.received_count();
    let attempts_before: Vec<i64> = jobs(db).await.iter().map(|j| j.attempts).collect();
    run_once(&app).await;
    assert_eq!(
        fake.received_count(),
        sent_before,
        "degraded host gets no request"
    );
    let attempts_after: Vec<i64> = jobs(db).await.iter().map(|j| j.attempts).collect();
    assert_eq!(
        attempts_after, attempts_before,
        "waiting jobs use no attempts"
    );

    // The probe is due and the host is back: exactly one request (the oldest
    // due job), its success clears the host state and releases the others
    // within 10 minutes.
    sqlx::query("UPDATE host_health SET next_probe_at = '2000-01-01T00:00:00Z'")
        .execute(db)
        .await
        .unwrap();
    fake.set_flaky_status(202);
    run_once(&app).await;
    assert_eq!(fake.received_count(), sent_before + 1, "exactly one probe");
    let all = jobs(db).await;
    assert_eq!(all[0].status, "done", "the oldest due job is the probe");
    let health = hosts::find(db, "localhost").await.unwrap().unwrap();
    assert_eq!(health.consecutive_failures, 0);
    assert!(!health.degraded());
    assert!(health.next_probe_at.is_none() && health.last_success_at.is_some());
    for j in all.iter().filter(|j| j.status == "pending") {
        let wait = seconds_from_now(&j.next_attempt_at);
        assert!(
            (-1..=600).contains(&wait),
            "released within 10 min: {wait}s"
        );
    }

    // Once due, the released jobs are delivered.
    make_due(db).await;
    run_once(&app).await;
    let statuses: Vec<String> = jobs(db).await.into_iter().map(|j| j.status).collect();
    assert_eq!(
        statuses,
        ["done", "failed", "done", "done", "done", "done", "done"]
    );
}

/// AC-16: Like, Announce and Undo change counters exactly once per remote actor.
///
/// Spec: §5.8 AC-16, §5.5.1
#[tokio::test]
async fn ac16_likes_and_announces_are_counted_once() {
    let app = common::debug_app().await;
    let club_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let event_uuid = "7a1b2c3d-0000-4000-8000-000000000016";
    let note_uuid = "8a2b3c4d-0000-4000-8000-000000000016";
    app.insert_event(club_id, event_uuid, "Kinderturnen", "2027-01-15T16:00:00Z")
        .await;
    sqlx::query("INSERT INTO note (uuid, actor_id, content) VALUES (?, ?, 'Hallo!')")
        .bind(note_uuid)
        .bind(club_id)
        .execute(&app.state.db)
        .await
        .unwrap();
    let event_id = format!("http://vereine.example/e/{event_uuid}");
    let note_id = format!("http://vereine.example/n/{note_uuid}");
    let fake = common::fake::start().await;
    let key_id = format!("{}#main-key", fake.actor_id);

    // Sends a signed activity (to the club inbox or the shared inbox) and
    // lets the inbound worker process it.
    let send = |path: &'static str, activity: serde_json::Value| {
        let app = &app;
        let fake = &fake;
        let key_id = key_id.clone();
        async move {
            let response = app
                .request(common::fake::signed_post(
                    path,
                    common::DOMAIN,
                    activity.to_string().as_bytes(),
                    &fake.keypair.private_key,
                    &key_id,
                ))
                .await;
            assert_eq!(response.status(), StatusCode::ACCEPTED, "{activity}");
            let data = app.federation.to_request_data();
            clubpub::federation::activities::process_pending(&data)
                .await
                .expect("process_pending");
        }
    };
    let activity = |n: u32, kind: &str, object: serde_json::Value| {
        serde_json::json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/{n}", fake.base_url),
            "type": kind,
            "actor": fake.actor_id,
            "object": object,
        })
    };
    let counts = |table: &'static str, uuid: &'static str| {
        let db = app.state.db.clone();
        async move {
            let sql = match table {
                "event" => "SELECT likes_count, announces_count FROM event WHERE uuid = ?",
                _ => "SELECT likes_count, announces_count FROM note WHERE uuid = ?",
            };
            sqlx::query_as::<_, (i64, i64)>(sql)
                .bind(uuid)
                .fetch_one(&db)
                .await
                .unwrap()
        }
    };

    // Like → 1; a second Like by the same actor (new id) → still 1.
    send(
        "/v/tv-musterdorf/inbox",
        activity(1, "Like", event_id.clone().into()),
    )
    .await;
    assert_eq!(counts("event", event_uuid).await, (1, 0));
    send(
        "/v/tv-musterdorf/inbox",
        activity(2, "Like", event_id.clone().into()),
    )
    .await;
    assert_eq!(
        counts("event", event_uuid).await,
        (1, 0),
        "counted once per actor"
    );

    // Announce via the shared inbox, embedded object → announces 1.
    let embedded = serde_json::json!({"id": event_id, "type": "Event"});
    send("/inbox", activity(3, "Announce", embedded)).await;
    assert_eq!(counts("event", event_uuid).await, (1, 1));

    // Undo{Like} by id → 0; a repeated Undo changes nothing.
    let like_id = format!("{}/activities/1", fake.base_url);
    send(
        "/v/tv-musterdorf/inbox",
        activity(4, "Undo", like_id.clone().into()),
    )
    .await;
    assert_eq!(counts("event", event_uuid).await, (0, 1));
    send(
        "/v/tv-musterdorf/inbox",
        activity(5, "Undo", like_id.into()),
    )
    .await;
    assert_eq!(
        counts("event", event_uuid).await,
        (0, 1),
        "Undo counted once"
    );

    // Undo{Announce} with an embedded Announce of an unknown id → by
    // (object, actor, kind) → 0.
    let undone = serde_json::json!({
        "id": format!("{}/activities/unknown", fake.base_url),
        "type": "Announce",
        "actor": fake.actor_id,
        "object": event_id,
    });
    send("/inbox", activity(6, "Undo", undone)).await;
    assert_eq!(counts("event", event_uuid).await, (0, 0));

    // Reactions to remote or unknown objects are discarded.
    send(
        "/inbox",
        activity(7, "Like", "http://vereine.example/e/unknown".into()),
    )
    .await;
    send(
        "/inbox",
        activity(8, "Like", "https://other.example/e/x".into()),
    )
    .await;
    let (rows,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM object_reaction")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(rows, 0);

    // Notes count too; the actor's self-Delete removes its reactions.
    send(
        "/v/tv-musterdorf/inbox",
        activity(9, "Like", note_id.clone().into()),
    )
    .await;
    send(
        "/v/tv-musterdorf/inbox",
        activity(10, "Announce", note_id.into()),
    )
    .await;
    assert_eq!(counts("note", note_uuid).await, (1, 1));
    send(
        "/inbox",
        activity(11, "Delete", fake.actor_id.clone().into()),
    )
    .await;
    assert_eq!(
        counts("note", note_uuid).await,
        (0, 0),
        "self-Delete purges reactions"
    );
}

/// Every `/api/v1` path registered in the router, as an OpenAPI path template.
/// axum offers no route listing, so the paths are read from the router's
/// `Debug` output: a route cannot be added without showing up there. If a
/// future axum changes that output, this finds nothing and AC-17 fails.
fn routed_api_paths(router: &axum::Router) -> BTreeSet<String> {
    format!("{router:?}")
        .split('"')
        .filter(|part| part.starts_with("/api/v1/"))
        .map(|path| {
            path.split('/')
                .map(|segment| match segment.strip_prefix(':') {
                    Some(name) => format!("{{{name}}}"),
                    None => segment.to_owned(),
                })
                .collect::<Vec<_>>()
                .join("/")
        })
        .collect()
}

/// Collects the targets of all `$ref`s in `value`.
fn collect_refs<'a>(value: &'a serde_json::Value, refs: &mut BTreeSet<&'a str>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                match value.as_str() {
                    Some(target) if key == "$ref" => {
                        refs.insert(target);
                    }
                    _ => collect_refs(value, refs),
                }
            }
        }
        serde_json::Value::Array(items) => items.iter().for_each(|v| collect_refs(v, refs)),
        _ => {}
    }
}

/// AC-17: /api/v1/openapi.json is valid OpenAPI 3.1 and lists exactly the
/// implemented routes: the documented (method, path) pairs equal the routed
/// ones, which are derived from the router itself, not from a list here.
///
/// Spec: §5.8 AC-17, §5.10.1
#[tokio::test]
async fn ac17_openapi_document_lists_implemented_routes() {
    // With feeds enabled, so no route is omitted from the document (§5.15.6).
    let dir = tempfile::tempdir().unwrap();
    let mut config = common::base_config(dir.path());
    config.feeds.enabled = true;
    let app = common::app_with_config(config).await;
    let response = app.get("/api/v1/openapi.json").await;
    assert_eq!(response.status(), StatusCode::OK);
    let doc = common::body_json(response).await;
    assert_eq!(doc["openapi"], "3.1.0", "OpenAPI 3.1 (§5.10.1)");
    // The project page is generated from the same document (examples/openapi.rs).
    assert_eq!(
        serde_json::to_value(clubpub::api::openapi_document()).unwrap(),
        doc,
        "openapi_document() equals the served document"
    );

    let mut documented = BTreeSet::new();
    for (path, item) in doc["paths"].as_object().expect("paths object") {
        for method in ["get", "post", "put", "patch", "delete"] {
            if item.get(method).is_some() {
                documented.insert(format!("{} {path}", method.to_uppercase()));
            }
        }
    }

    // A routed path answers 405 for every method it does not serve. The
    // headers pass the CSRF check (§5.10.2), which runs before that.
    let paths = routed_api_paths(&app.router);
    assert!(
        paths.contains("/api/v1/openapi.json"),
        "route introspection works: {paths:?}"
    );
    let mut routed = BTreeSet::new();
    for path in &paths {
        for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
            let request = Request::builder()
                .method(method)
                .uri(path)
                .header(header::CONTENT_TYPE, "application/json")
                .header("sec-fetch-site", "same-origin")
                .body(Body::empty())
                .unwrap();
            if app.request(request).await.status() != StatusCode::METHOD_NOT_ALLOWED {
                routed.insert(format!("{method} {path}"));
            }
        }
    }
    let undocumented: Vec<_> = routed.difference(&documented).collect();
    assert!(
        undocumented.is_empty(),
        "routed but not documented: {undocumented:#?}"
    );
    let unrouted: Vec<_> = documented.difference(&routed).collect();
    assert!(
        unrouted.is_empty(),
        "documented but not routed: {unrouted:#?}"
    );

    let mut refs = BTreeSet::new();
    collect_refs(&doc, &mut refs);
    for target in refs {
        let pointer = target.strip_prefix('#').expect("local $ref");
        assert!(doc.pointer(pointer).is_some(), "dangling $ref {target}");
    }
}

/// AC-18: A browser request (no AS2 `Accept`) to `/v/{slug}` gets
/// `303 See Other` to the configured web UI club URL (`[web]`).
///
/// Spec: §5.8 AC-18, §5.2 content negotiation, ADR 0009
#[tokio::test]
async fn ac18_browser_requests_to_v_slug_are_redirected_to_web_ui() {
    let app = common::app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;

    // No Accept header (browser default).
    let response = app.get("/v/tv-musterdorf").await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION],
        "https://vereine.example/verein/tv-musterdorf"
    );

    // Explicit HTML Accept is a browser request too.
    let response = app
        .request(
            Request::get("/v/tv-musterdorf")
                .header(header::ACCEPT, "text/html")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION],
        "https://vereine.example/verein/tv-musterdorf"
    );
}

/// AC-18 for `/e/{uuid}` and `/n/{uuid}`: a browser request (no AS2 `Accept`)
/// gets `303 See Other` to the configured `[web]` event/note URLs.
///
/// Spec: §5.8 AC-18, §5.2 content negotiation, ADR 0009
#[tokio::test]
async fn ac18_browser_requests_to_e_and_n_are_redirected_to_web_ui() {
    let app = common::app().await;
    let club = app
        .insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.insert_event(
        club,
        "6f1d2c3e-0000-4000-8000-000000000001",
        "Kinderturnen",
        "2027-01-15T16:00:00Z",
    )
    .await;
    sqlx::query(
        "INSERT INTO note (uuid, actor_id, content) VALUES ('8a2b3c4d-0000-4000-8000-000000000002', ?, 'Hallo!')",
    )
    .bind(club)
    .execute(&app.state.db)
    .await
    .unwrap();

    // Browser default (no Accept header) → 303 to the [web] templates.
    let response = app.get("/e/6f1d2c3e-0000-4000-8000-000000000001").await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION],
        "https://vereine.example/termin/6f1d2c3e-0000-4000-8000-000000000001"
    );
    let response = app.get("/n/8a2b3c4d-0000-4000-8000-000000000002").await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION],
        "https://vereine.example/mitteilung/8a2b3c4d-0000-4000-8000-000000000002"
    );

    // Explicit HTML Accept is a browser request too.
    let response = app
        .request(
            Request::get("/e/6f1d2c3e-0000-4000-8000-000000000001")
                .header(header::ACCEPT, "text/html")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION],
        "https://vereine.example/termin/6f1d2c3e-0000-4000-8000-000000000001"
    );

    // AS2 Accept still serves the object, not the redirect (§5.2).
    let response = app
        .request(
            Request::get("/e/6f1d2c3e-0000-4000-8000-000000000001")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/activity+json"
    );
    let response = app
        .request(
            Request::get("/n/8a2b3c4d-0000-4000-8000-000000000002")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(common::body_json(response).await["type"], "Note");
}

/// AC-19: Registration creates an invisible pending club; verification notifies the admin; approval activates; rejection sets rejected.
///
/// Spec: §5.8 AC-19, §5.11.1
#[tokio::test]
async fn ac19_registration_and_approval_flow() {
    // Without [smtp] every mail is stored as a pending_mail row (§5.11.1).
    let app = common::app().await;

    // The UI sends the self-declaration version of GET /api/v1/instance
    // (§5.10.5); no terms are configured in the test config (§5.13).
    let instance = common::body_json(app.get("/api/v1/instance").await).await;
    let declaration_version = instance["declaration"]["version"]
        .as_str()
        .unwrap()
        .to_owned();

    // Registration (§5.11.1 step 1) → 201 {status: "pending"}.
    let response = app
        .post_json(
            "/api/v1/auth/register",
            serde_json::json!({
                "name": "TV Neuerdorf",
                "slug": "tv-neuerdorf",
                "legal_form": "registered",
                "register_nr": "1234",
                "register_court": "Saarbrücken",
                "category": "sports",
                "address": {"street": "Musterstraße 1", "postal_code": "66111", "locality": "Saarbrücken"},
                "email": "vorstand@neuerdorf.example",
                "password": "s3cure!Enough#2027",
                "declaration_accepted": true,
                "declaration_version": declaration_version,
                "terms_version": "",
                "website_url": "",
            }),
        )
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = common::body_json(response).await;
    assert_eq!(body["status"], "pending");

    // The pending club is invisible everywhere (AC-19): AS2, WebFinger,
    // API, feeds.
    let as2 = app
        .request(
            Request::get("/v/tv-neuerdorf")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(as2.status(), StatusCode::NOT_FOUND, "AS2: pending → 404");
    let webfinger = app
        .get("/.well-known/webfinger?resource=acct:tv-neuerdorf@vereine.example")
        .await;
    assert_eq!(webfinger.status(), StatusCode::NOT_FOUND);
    let api = app.get("/api/v1/clubs/tv-neuerdorf").await;
    assert_eq!(api.status(), StatusCode::NOT_FOUND);
    let list = common::body_json(app.get("/api/v1/clubs").await).await;
    assert_eq!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["slug"] == "tv-neuerdorf")
            .count(),
        0,
        "not in the clubs list"
    );

    // Login before verification → 403 email_not_verified (§5.10.5).
    let early = app
        .login("vorstand@neuerdorf.example", "s3cure!Enough#2027")
        .await;
    assert_eq!(early.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        common::body_json(early).await["error"],
        "email_not_verified"
    );

    // M-01 to the registration address (§5.11.7), link from [web].
    let rows = app.pending_mails().await;
    assert_eq!(rows.len(), 1, "exactly the M-01");
    assert_eq!(rows[0].kind, "m01");
    assert_eq!(rows[0].to_address, "vorstand@neuerdorf.example");
    let link = common::TestApp::first_link(&rows[0].body);
    assert!(
        link.starts_with("https://vereine.example/registrieren/bestaetigen?token="),
        "link from [web] verify_email: {link}"
    );

    // Verification (§5.11.1 step 2) → 204, then the admin is notified
    // (M-02) with the club data and the [web] admin_club link.
    let verify = app
        .post_json(
            "/api/v1/auth/verify-email",
            serde_json::json!({"token": common::TestApp::token_of(link)}),
        )
        .await;
    assert_eq!(verify.status(), StatusCode::NO_CONTENT);
    let rows = app.pending_mails().await;
    assert_eq!(rows.len(), 2, "M-02 to the admin");
    assert_eq!(rows[1].kind, "m02");
    assert_eq!(rows[1].to_address, "admin@vereine.example");
    assert_eq!(
        rows[1].subject,
        "Vereine im Saarland: Neue Registrierung – TV Neuerdorf"
    );
    assert!(rows[1]
        .body
        .contains("TV Neuerdorf (tv-neuerdorf), Saarbrücken"));
    assert!(rows[1]
        .body
        .contains("https://vereine.example/admin/vereine/"));

    // The verified pending club can log in and sees its status, but cannot
    // publish (§5.10.5: pending/rejected → 403 forbidden).
    let login = app
        .login("vorstand@neuerdorf.example", "s3cure!Enough#2027")
        .await;
    assert_eq!(login.status(), StatusCode::OK);
    let me = common::body_json(login).await;
    assert_eq!(me["club"]["status"], "pending");
    let login = app
        .login("vorstand@neuerdorf.example", "s3cure!Enough#2027")
        .await;
    let cookie_value = common::TestApp::session_cookie(&login).expect("session cookie");
    let create = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/events",
            &cookie_value,
            serde_json::json!({"name": "Probe", "start_local": "2027-06-01T19:00"}),
        )
        .await;
    assert_eq!(
        create.status(),
        StatusCode::FORBIDDEN,
        "pending club cannot create events"
    );

    // Approval (§5.11.1 step 3) by an admin via the API: pending → active.
    app.insert_account(None, "admin@vereine.example", "s3cure!Enough#2027", true)
        .await;
    let admin_cookie = common::TestApp::session_cookie(
        &app.login("admin@vereine.example", "s3cure!Enough#2027")
            .await,
    )
    .expect("admin cookie");
    let club_id: i64 = sqlx::query_scalar("SELECT id FROM actor WHERE slug = 'tv-neuerdorf'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let approve = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/admin/clubs/{club_id}/approve"),
            &admin_cookie,
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(approve.status(), StatusCode::OK);
    assert_eq!(common::body_json(approve).await["status"], "active");
    // Approve again → 409 invalid_state (§5.10.5).
    let again = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/admin/clubs/{club_id}/approve"),
            &admin_cookie,
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(again.status(), StatusCode::CONFLICT);

    // The club is now discoverable (AC-19): API and WebFinger.
    let api = app.get("/api/v1/clubs/tv-neuerdorf").await;
    assert_eq!(api.status(), StatusCode::OK);
    let webfinger = app
        .get("/.well-known/webfinger?resource=acct:tv-neuerdorf@vereine.example")
        .await;
    assert_eq!(webfinger.status(), StatusCode::OK);
    // M-03 to the club with the handle and the [web] links (§5.11.7).
    let rows = app.pending_mails().await;
    assert_eq!(rows.len(), 3, "M-03 for the approval");
    assert_eq!(rows[2].kind, "m03");
    assert_eq!(rows[2].to_address, "vorstand@neuerdorf.example");
    assert!(rows[2].body.contains("@tv-neuerdorf@vereine.example"));
    assert!(rows[2]
        .body
        .contains("https://vereine.example/verein/tv-neuerdorf"));
    assert!(rows[2].body.contains("https://vereine.example/anmelden"));

    // Second registration, rejected (§5.11.1 step 4): postal code outside
    // the region is flagged in M-02, not refused (§5.11.1).
    let instance = common::body_json(app.get("/api/v1/instance").await).await;
    let declaration_version = instance["declaration"]["version"]
        .as_str()
        .unwrap()
        .to_owned();
    let response = app
        .post_json(
            "/api/v1/auth/register",
            serde_json::json!({
                "name": "SV Plagwald",
                "slug": "sv-plagwald",
                "legal_form": "unregistered",
                "category": "sports",
                "address": {"street": "Waldweg 2", "postal_code": "1234", "locality": "Homburg"},
                "email": "vorstand@plagwald.example",
                "password": "s3cure!Enough#2027",
                "declaration_accepted": true,
                "declaration_version": declaration_version,
                "terms_version": "",
                "website_url": "",
            }),
        )
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let m01 = app
        .pending_mails()
        .await
        .into_iter()
        .find(|mail| mail.kind == "m01" && mail.to_address == "vorstand@plagwald.example")
        .expect("M-01 for the second registration");
    let verify = app
        .post_json(
            "/api/v1/auth/verify-email",
            serde_json::json!({"token": common::TestApp::token_of(common::TestApp::first_link(&m01.body))}),
        )
        .await;
    assert_eq!(verify.status(), StatusCode::NO_CONTENT);
    // M-02 lists the region warning (§5.10.5 flags, §5.11.7 {flags}).
    let m02 = app
        .pending_mails()
        .await
        .into_iter()
        .find(|mail| mail.kind == "m02" && mail.body.contains("sv-plagwald"))
        .expect("M-02 for the second registration");
    assert!(m02.body.contains("Postleitzahl außerhalb der Region"));

    // Rejection requires a reason (§5.10.5) and sets `rejected`.
    let club_id: i64 = sqlx::query_scalar("SELECT id FROM actor WHERE slug = 'sv-plagwald'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let no_reason = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/admin/clubs/{club_id}/reject"),
            &admin_cookie,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(no_reason.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        common::body_json(no_reason).await["fields"]["reason"],
        "required"
    );
    let reject = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/admin/clubs/{club_id}/reject"),
            &admin_cookie,
            serde_json::json!({"reason": "unvollständige Angaben"}),
        )
        .await;
    assert_eq!(reject.status(), StatusCode::OK);
    assert_eq!(common::body_json(reject).await["status"], "rejected");

    // M-04 with the reason (§5.11.7); the data is purged, the account is
    // gone – the club is invisible again.
    let rows = app.pending_mails().await;
    let m04 = rows
        .iter()
        .find(|mail| mail.kind == "m04")
        .expect("M-04 for the rejection");
    assert_eq!(m04.to_address, "vorstand@plagwald.example");
    assert!(m04.body.contains("unvollständige Angaben"));
    let api = app.get("/api/v1/clubs/sv-plagwald").await;
    assert_eq!(api.status(), StatusCode::NOT_FOUND);
    let account: Option<(i64,)> =
        sqlx::query_as("SELECT 1 FROM account WHERE email = 'vorstand@plagwald.example'")
            .fetch_optional(&app.state.db)
            .await
            .unwrap();
    assert!(account.is_none(), "the account is purged (§5.11.1 step 4)");

    // The slug stays reserved until 30 days after the rejection (§5.3) –
    // the third registration of the hour (3 per IP per hour, §5.11.2).
    let instance = common::body_json(app.get("/api/v1/instance").await).await;
    let declaration_version = instance["declaration"]["version"]
        .as_str()
        .unwrap()
        .to_owned();
    let response = app
        .post_json(
            "/api/v1/auth/register",
            serde_json::json!({
                "name": "SV Plagwald neu",
                "slug": "sv-plagwald",
                "legal_form": "unregistered",
                "category": "sports",
                "address": {"street": "Waldweg 2", "postal_code": "66423", "locality": "Homburg"},
                "email": "vorstand@plagwald2.example",
                "password": "s3cure!Enough#2027",
                "declaration_accepted": true,
                "declaration_version": declaration_version,
                "terms_version": "",
                "website_url": "",
            }),
        )
        .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = common::body_json(response).await;
    assert_eq!(body["error"], "validation_failed");
    assert_eq!(body["fields"]["slug"], "slug_taken");
}

/// AC-20: Argon2id PHC hashes (m=47104,t=1,p=1), password policy, uniform
/// login failures for known and unknown emails, 429 with `Retry-After`
/// from the 6th failure within 15 min.
///
/// Spec: §5.8 AC-20, §5.11.2
#[tokio::test]
async fn ac20_passwords_and_login_rate_limit() {
    let app = common::app().await;
    let actor_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    let password = "s3cure!Enough#2027";
    let account_id = app
        .insert_account(
            Some(actor_id),
            "Vorstand@Musterdorf.example",
            password,
            false,
        )
        .await;

    // The stored hash is an Argon2id PHC string with the §5.11.2 parameters.
    let (pw_hash,): (String,) = sqlx::query_as("SELECT pw_hash FROM account WHERE id = ?")
        .bind(account_id)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert!(
        pw_hash.starts_with("$argon2id$v=19$m=47104,t=1,p=1$"),
        "{pw_hash}"
    );

    // Password policy (§5.11.2): too short, too long, blocklist, personal.
    assert_eq!(
        clubpub::db::accounts::validate_password("short", None, None, None),
        Err("password_too_short")
    );
    // 14 characters: below the minimum of 15 (§5.11.2).
    assert_eq!(
        clubpub::db::accounts::validate_password("Gz7#kQ2!vRw9xP", None, None, None),
        Err("password_too_short")
    );
    assert_eq!(
        clubpub::db::accounts::validate_password(&"x".repeat(129), None, None, None),
        Err("password_too_long")
    );
    assert_eq!(
        clubpub::db::accounts::validate_password("password1234567", None, None, None),
        Err("password_blocked")
    );
    assert_eq!(
        clubpub::db::accounts::validate_password(
            "TV Musterdorf 2027!!",
            Some("TV Musterdorf"),
            Some("tv-musterdorf"),
            Some("vorstand@musterdorf.example")
        ),
        Err("password_blocked")
    );

    // Uniform 401 for a wrong password and for an unknown email.
    let wrong = app
        .login("vorstand@musterdorf.example", "wrong-password")
        .await;
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    let wrong_body = common::body_json(wrong).await;
    assert_eq!(wrong_body["error"], "invalid_credentials");
    let unknown = app
        .login("nobody@musterdorf.example", "wrong-password")
        .await;
    assert_eq!(unknown.status(), StatusCode::UNAUTHORIZED);
    let unknown_body = common::body_json(unknown).await;
    assert_eq!(
        unknown_body["error"], "invalid_credentials",
        "uniform failure (§5.11.2)"
    );

    // Failures 2–5 still 401, the 6th within 15 min → 429 with Retry-After.
    for _ in 0..4 {
        let response = app
            .login("vorstand@musterdorf.example", "wrong-password")
            .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    let locked = app
        .login("vorstand@musterdorf.example", "wrong-password")
        .await;
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
    let locked_body = common::body_json(locked).await;
    assert_eq!(locked_body["error"], "rate_limited");
    let locked = app
        .login("vorstand@musterdorf.example", "wrong-password")
        .await;
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(
        locked.headers().contains_key(header::RETRY_AFTER),
        "429 carries Retry-After (§5.10.6)"
    );

    // A fresh app (empty lockout) accepts the correct password.
    let app2 = common::app().await;
    let actor_id2 = app2
        .insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app2.insert_account(
        Some(actor_id2),
        "vorstand@musterdorf.example",
        password,
        false,
    )
    .await;
    let ok = app2.login("vorstand@musterdorf.example", password).await;
    assert_eq!(ok.status(), StatusCode::OK);
    let me = common::body_json(ok).await;
    assert_eq!(me["email"], "vorstand@musterdorf.example");
    assert_eq!(me["club"]["slug"], "tv-musterdorf");
}

/// AC-21: `__Host-session` cookie flags (`HttpOnly; Secure; SameSite=Lax;
/// Path=/`), a new session on every login, invalid after logout and after
/// the absolute expiry.
///
/// Spec: §5.8 AC-21, §5.11.2
#[tokio::test]
async fn ac21_session_cookie_lifecycle() {
    let app = common::app().await;
    let actor_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.insert_account(
        Some(actor_id),
        "vorstand@musterdorf.example",
        "s3cure!Enough#2027",
        false,
    )
    .await;

    // Login sets the cookie with the required flags.
    let response = app
        .login("vorstand@musterdorf.example", "s3cure!Enough#2027")
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let set_cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("Set-Cookie")
        .to_owned();
    assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
    assert!(set_cookie.contains("Secure"), "{set_cookie}");
    assert!(set_cookie.contains("SameSite=Lax"), "{set_cookie}");
    assert!(set_cookie.contains("Path=/"), "{set_cookie}");
    assert!(!set_cookie.contains("Domain="), "{set_cookie}");
    let first = common::TestApp::session_cookie(&response).expect("cookie value");

    // Only the SHA-256 of the cookie value is stored (§5.11.2).
    let stored = clubpub::db::accounts::hex_sha256(first.as_bytes());
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM session WHERE id_hash = ?")
        .bind(&stored)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(count, 1);
    let (no_plain,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM session WHERE id_hash = ?")
        .bind(&first)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(no_plain, 0);

    // The session authenticates `GET /api/v1/auth/me`.
    let me = app.me_with(&first).await;
    assert_eq!(me.status(), StatusCode::OK);
    let me = common::body_json(me).await;
    assert_eq!(me["club"]["slug"], "tv-musterdorf");

    // A second login creates a new session (different cookie value).
    let second_response = app
        .login("vorstand@musterdorf.example", "s3cure!Enough#2027")
        .await;
    let second = common::TestApp::session_cookie(&second_response).expect("cookie value");
    assert_ne!(first, second, "new session on every login (§5.11.2)");

    // Logout deletes the session; the old cookie is then invalid.
    let logout = app.logout(&first).await;
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);
    let after = app.me_with(&first).await;
    assert_eq!(after.status(), StatusCode::UNAUTHORIZED);

    // An absolutely expired session is invalid.
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM session WHERE id_hash = ?")
        .bind(clubpub::db::accounts::hex_sha256(second.as_bytes()))
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(count, 1);
    sqlx::query("UPDATE session SET expires_at = '2000-01-01T00:00:00Z' WHERE id_hash = ?")
        .bind(clubpub::db::accounts::hex_sha256(second.as_bytes()))
        .execute(&app.state.db)
        .await
        .unwrap();
    let expired = app.me_with(&second).await;
    assert_eq!(expired.status(), StatusCode::UNAUTHORIZED);
}

/// AC-22: non-JSON or foreign-Origin state-changing API requests get
/// `403 csrf_failed`; same-origin `Origin` or `Sec-Fetch-Site: same-origin`
/// pass; GET needs no headers.
///
/// Spec: §5.8 AC-22, §5.10.2
#[tokio::test]
async fn ac22_csrf_protection_on_state_changing_requests() {
    let app = common::app().await;
    let body = serde_json::json!({"email": "a@b.c", "password": "x"}).to_string();

    // No Origin and no Sec-Fetch-Site → 403 csrf_failed.
    let r = app
        .request(
            Request::post("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.clone()))
                .unwrap(),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(common::body_json(r).await["error"], "csrf_failed");

    // Foreign Origin → 403.
    let r = app
        .request(
            Request::post("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, "https://evil.example")
                .body(Body::from(body.clone()))
                .unwrap(),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    // Non-JSON content type even with the correct Origin → 403.
    let r = app
        .request(
            Request::post("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "text/plain")
                .header(header::ORIGIN, app.state.config.web_base_url())
                .body(Body::from(body.clone()))
                .unwrap(),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    // Correct Origin passes the CSRF check (401 invalid credentials here).
    let r = app
        .post_json(
            "/api/v1/auth/login",
            serde_json::json!({"email": "a@b.c", "password": "x"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

    // Sec-Fetch-Site: same-origin without Origin also passes.
    let r = app
        .request(
            Request::post("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .header("sec-fetch-site", "same-origin")
                .body(Body::from(body))
                .unwrap(),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

    // GET requests need no CSRF headers.
    let r = app.get("/api/v1/instance").await;
    assert_eq!(r.status(), StatusCode::OK);
}

/// AC-23: clubs cannot access other clubs' objects (`404`); admin on
/// club endpoints `403`; anonymous `401`; a suspended club is read-only
/// (`403 club_suspended` on writes).
///
/// Spec: §5.8 AC-23, §5.10.3, §5.11.5
#[tokio::test]
async fn ac23_clubs_are_isolated_and_roles_enforced() {
    let app = common::app().await;
    let club_a = app.insert_club("tv-a", "TV A", "active").await;
    let club_b = app.insert_club("tv-b", "TV B", "active").await;
    let club_c = app.insert_club("tv-c", "TV C", "suspended").await;
    app.insert_account(Some(club_a), "a@example.org", "s3cure!Enough#2027", false)
        .await;
    app.insert_account(Some(club_b), "b@example.org", "s3cure!Enough#2027", false)
        .await;
    app.insert_account(Some(club_c), "c@example.org", "s3cure!Enough#2027", false)
        .await;
    app.insert_account(None, "admin@example.org", "s3cure!Enough#2027", true)
        .await;
    app.insert_event(club_b, "uuid-b-1", "Fest B", "2027-06-12T15:00:00Z")
        .await;

    // Anonymous → 401.
    let r = app.get("/api/v1/me/club").await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(common::body_json(r).await["error"], "unauthenticated");

    // Login as club A.
    let login = app.login("a@example.org", "s3cure!Enough#2027").await;
    let cookie_a = common::TestApp::session_cookie(&login).unwrap();

    // Club B's event is invisible to club A: 404 on read, write, delete.
    let r = app
        .authed_get("/api/v1/me/events/uuid-b-1", &cookie_a)
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            "/api/v1/me/events/uuid-b-1",
            &cookie_a,
            serde_json::json!({"name": "Gehackt 2027!!"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = app
        .authed_json(
            axum::http::Method::DELETE,
            "/api/v1/me/events/uuid-b-1",
            &cookie_a,
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // And still there for club B.
    let login_b = app.login("b@example.org", "s3cure!Enough#2027").await;
    let cookie_b = common::TestApp::session_cookie(&login_b).unwrap();
    let r = app
        .authed_get("/api/v1/me/events/uuid-b-1", &cookie_b)
        .await;
    assert_eq!(r.status(), StatusCode::OK);

    // Admin account on club endpoints → 403 (admins have no actor, §5.10.3).
    let login_admin = app.login("admin@example.org", "s3cure!Enough#2027").await;
    let cookie_admin = common::TestApp::session_cookie(&login_admin).unwrap();
    let r = app.authed_get("/api/v1/me/club", &cookie_admin).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = app.authed_get("/api/v1/me/events", &cookie_admin).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = app.authed_get("/api/v1/me/notes", &cookie_admin).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = app.authed_get("/api/v1/me/export", &cookie_admin).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    // Suspended club: reads work, writes → 403 club_suspended.
    let login_c = app.login("c@example.org", "s3cure!Enough#2027").await;
    let cookie_c = common::TestApp::session_cookie(&login_c).unwrap();
    let r = app.authed_get("/api/v1/me/club", &cookie_c).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(common::body_json(r).await["status"], "suspended");
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/events",
            &cookie_c,
            serde_json::json!({"name": "Fest C 2027", "start_local": "2027-06-12T15:00"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(common::body_json(r).await["error"], "club_suspended");

    // Inbox items are isolated too (§5.10.3): club B's item id is a plain
    // 404 for club A – not a 403 that would confirm its existence.
    sqlx::query(
        "INSERT INTO inbox_item (activity_id, object_id, actor_id, kind, remote_actor_id, object_json)
         VALUES ('https://m/s/1/activity', 'https://m/s/1', ?, 'mention',
                 'https://mastodon.example/users/bob', '{\"id\":\"https://m/s/1\"}')",
    )
    .bind(club_b)
    .execute(&app.state.db)
    .await
    .unwrap();
    let (item_id,): (i64,) = sqlx::query_as("SELECT id FROM inbox_item WHERE actor_id = ?")
        .bind(club_b)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let uri = format!("/api/v1/me/inbox/{item_id}");
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &uri,
            &cookie_a,
            serde_json::json!({ "read": true }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = app
        .authed_json(
            axum::http::Method::DELETE,
            &uri,
            &cookie_a,
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Club B can mark and delete its own item; A's list stays empty.
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &uri,
            &cookie_b,
            serde_json::json!({ "read": true }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(common::body_json(r).await["read"], true);
    let r = app
        .authed_get("/api/v1/me/inbox?unread=true", &cookie_a)
        .await;
    assert_eq!(common::body_json(r).await["total"], 0);
    let r = app.authed_get("/api/v1/me/inbox", &cookie_b).await;
    assert_eq!(common::body_json(r).await["total"], 1);
    let r = app
        .authed_json(
            axum::http::Method::DELETE,
            &uri,
            &cookie_b,
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    // A suspended club may read its inbox but not change it (§5.10.3).
    sqlx::query(
        "INSERT INTO inbox_item (activity_id, object_id, actor_id, kind, remote_actor_id, object_json)
         VALUES ('https://m/s/2/activity', 'https://m/s/2', ?, 'mention',
                 'https://mastodon.example/users/bob', '{\"id\":\"https://m/s/2\"}')",
    )
    .bind(club_c)
    .execute(&app.state.db)
    .await
    .unwrap();
    let (item_id,): (i64,) = sqlx::query_as("SELECT id FROM inbox_item WHERE actor_id = ?")
        .bind(club_c)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let r = app.authed_get("/api/v1/me/inbox", &cookie_c).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(common::body_json(r).await["total"], 1);
    let uri = format!("/api/v1/me/inbox/{item_id}");
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &uri,
            &cookie_c,
            serde_json::json!({ "read": true }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(common::body_json(r).await["error"], "club_suspended");
}

/// `GET /api/v1/admin/mail` lists `pending_mail` paged, newest first, for
/// the admin only (§5.10.3, §5.10.5; issue #30).
///
/// Spec: §5.10.3, §5.10.5, §5.11.1, §5.11.7, §5.8 AC-23
#[tokio::test]
async fn admin_mail_lists_pending_mails_paged_newest_first() {
    let app = common::app().await;
    let club = app.insert_club("tv-a", "TV A", "active").await;
    app.insert_account(Some(club), "a@example.org", "s3cure!Enough#2027", false)
        .await;
    app.insert_account(None, "admin@example.org", "s3cure!Enough#2027", true)
        .await;

    // Two pending mails (no [smtp] in tests, §5.11.1).
    for (kind, to, subject) in [
        ("m01", "a@example.org", "Welcome"),
        ("m12", "b@example.org", "Verify"),
    ] {
        sqlx::query(
            "INSERT INTO pending_mail (kind, to_address, subject, body) VALUES (?, ?, ?, ?)",
        )
        .bind(kind)
        .bind(to)
        .bind(subject)
        .bind("body text")
        .execute(&app.state.db)
        .await
        .unwrap();
    }

    // Anonymous → 401, club session → 403 (AC-23 guard on every admin route).
    let r = app.get("/api/v1/admin/mail").await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(common::body_json(r).await["error"], "unauthenticated");
    let login_club = app.login("a@example.org", "s3cure!Enough#2027").await;
    let cookie_club = common::TestApp::session_cookie(&login_club).unwrap();
    let r = app.authed_get("/api/v1/admin/mail", &cookie_club).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    // Admin: paged list, newest first (§5.10.3).
    let login_admin = app.login("admin@example.org", "s3cure!Enough#2027").await;
    let cookie_admin = common::TestApp::session_cookie(&login_admin).unwrap();
    let r = app
        .authed_get("/api/v1/admin/mail?per_page=1&page=2", &cookie_admin)
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let page = common::body_json(r).await;
    assert_eq!(page["page"], 2);
    assert_eq!(page["per_page"], 1);
    assert_eq!(page["total"], 2);
    assert_eq!(page["items"].as_array().unwrap().len(), 1);

    let r = app.authed_get("/api/v1/admin/mail", &cookie_admin).await;
    assert_eq!(r.status(), StatusCode::OK);
    let page = common::body_json(r).await;
    assert_eq!(page["items"][0]["to_address"], "b@example.org");
    assert_eq!(page["items"][0]["subject"], "Verify");
    assert_eq!(page["items"][0]["body"], "body text");
    assert!(page["items"][0]["id"].is_i64());
    assert!(page["items"][0]["created_at"].is_string());
    assert_eq!(page["items"][1]["to_address"], "a@example.org");

    // Invalid paging → 400 invalid_parameter (§5.10.1).
    let r = app
        .authed_get("/api/v1/admin/mail?page=0", &cookie_admin)
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(common::body_json(r).await["error"], "invalid_parameter");
}

/// AC-24: create, edit, cancel, delete via the API produce the activities
/// of §5.11.3 (`delivery_job` rows for the followers) and the state/error
/// codes of §5.10.6.
///
/// Spec: §5.8 AC-24, §5.10.3, §5.10.6, §5.11.3
#[tokio::test]
async fn ac24_event_lifecycle_via_api_federates_correctly() {
    let app = common::app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.insert_account(
        Some(club_id),
        "vorstand@musterdorf.example",
        "s3cure!Enough#2027",
        false,
    )
    .await;
    // One follower, so the lifecycle activities land in `delivery_job`.
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, shared_inbox, follow_activity_id)
         VALUES (?, 'https://mastodon.example/users/alice', 'https://mastodon.example/users/alice/inbox', NULL, 'https://mastodon.example/follows/1')",
    )
    .bind(club_id)
    .execute(&app.state.db)
    .await
    .unwrap();

    let login = app
        .login("vorstand@musterdorf.example", "s3cure!Enough#2027")
        .await;
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = common::TestApp::session_cookie(&login).unwrap();

    async fn job_count(app: &common::TestApp, club_id: i64) -> i64 {
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM delivery_job WHERE actor_id = ?")
            .bind(club_id)
            .fetch_one(&app.state.db)
            .await
            .unwrap();
        n
    }

    // Create → 201 + Location; a Create{Event} delivery job exists.
    let create_body = serde_json::json!({
        "name": "Sommerfest 2027",
        "description": "Kaffee, Kuchen, Kinderturnen.",
        "start_local": "2027-06-12T15:00",
        "timezone": "Europe/Berlin",
        "location_name": "Festplatz Musterdorf"
    });
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/events",
            &cookie,
            create_body,
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let location = r
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap()
        .to_owned();
    let created = common::body_json(r).await;
    let uuid = created["uuid"].as_str().unwrap().to_owned();
    assert_eq!(location, format!("/api/v1/me/events/{uuid}"));
    assert_eq!(created["name"], "Sommerfest 2027");
    assert_eq!(created["sequence"], 0);
    assert_eq!(
        job_count(&app, club_id).await,
        1,
        "Create{{Event}} enqueued"
    );
    let (payload,): (String,) =
        sqlx::query_as("SELECT payload FROM delivery_job WHERE actor_id = ?")
            .bind(club_id)
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert!(payload.contains("\"Create\""), "{payload}");
    assert!(payload.contains(&uuid), "{payload}");

    // Validation error → 422 with field code.
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/events",
            &cookie,
            serde_json::json!({"name": "x", "start_local": "2027-06-12T15:00"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = common::body_json(r).await;
    assert_eq!(body["error"], "validation_failed");
    assert!(body["fields"]["name"].is_string(), "{body}");

    // Edit → 200, sequence 1, federate_after set (Update coalesced, §5.11.3).
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &format!("/api/v1/me/events/{uuid}"),
            &cookie,
            serde_json::json!({"name": "Sommerfest 2027 (verlegt)"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let body = common::body_json(r).await;
    assert_eq!(body["name"], "Sommerfest 2027 (verlegt)");
    assert_eq!(body["sequence"], 1);
    assert!(body["updated"].is_string());

    // Cancel → 200, status cancelled.
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/me/events/{uuid}/cancel"),
            &cookie,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(common::body_json(r).await["status"], "cancelled");

    // PATCH on a cancelled event → 409 invalid_state (§5.11.3).
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &format!("/api/v1/me/events/{uuid}"),
            &cookie,
            serde_json::json!({"name": "Nochmal anders 2027"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(common::body_json(r).await["error"], "invalid_state");

    // Delete → 204, then 410; a Delete job was enqueued.
    let r = app
        .authed_json(
            axum::http::Method::DELETE,
            &format!("/api/v1/me/events/{uuid}"),
            &cookie,
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = app
        .authed_get(&format!("/api/v1/me/events/{uuid}"), &cookie)
        .await;
    assert_eq!(r.status(), StatusCode::GONE);
    let (payload,): (String,) = sqlx::query_as(
        "SELECT payload FROM delivery_job WHERE actor_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(club_id)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert!(payload.contains("\"Delete\""), "{payload}");
    assert!(payload.contains("Tombstone"), "{payload}");

    // Announcement: create → 201, delete → 204.
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/notes",
            &cookie,
            serde_json::json!({"content": "Heute geöffnet von 18 bis 20 Uhr!"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let note = common::body_json(r).await;
    let note_uuid = note["uuid"].as_str().unwrap().to_owned();
    assert_eq!(note["content"], "Heute geöffnet von 18 bis 20 Uhr!");
    let r = app
        .authed_json(
            axum::http::Method::DELETE,
            &format!("/api/v1/me/notes/{note_uuid}"),
            &cookie,
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    // Profile PATCH: name change → 200; `slug` → 400 unknown_field.
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            "/api/v1/me/club",
            &cookie,
            serde_json::json!({"name": "TV Musterdorf 1890"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(common::body_json(r).await["name"], "TV Musterdorf 1890");
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            "/api/v1/me/club",
            &cookie,
            serde_json::json!({"slug": "tv-neu"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(common::body_json(r).await["error"], "unknown_field");

    // Password change revokes other sessions (AC-21 part): open a second
    // session, change the password, the old cookie is invalid.
    let login2 = app
        .login("vorstand@musterdorf.example", "s3cure!Enough#2027")
        .await;
    let cookie2 = common::TestApp::session_cookie(&login2).unwrap();
    let r = app
        .authed_json(
            axum::http::Method::PUT,
            "/api/v1/me/password",
            &cookie,
            serde_json::json!({"current": "s3cure!Enough#2027", "new": "neu3s!Passwort#2027"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = app.me_with(&cookie2).await;
    assert_eq!(
        r.status(),
        StatusCode::UNAUTHORIZED,
        "other sessions revoked"
    );
    // Wrong current password → 401.
    let r = app
        .authed_json(
            axum::http::Method::PUT,
            "/api/v1/me/password",
            &cookie,
            serde_json::json!({"current": "wrong-password", "new": "neu3s!Passwort#2027"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

/// Bug 1 (§5.10.1 JSON Merge Patch, RFC 7396): `PATCH /api/v1/me/events/{uuid}`
/// with `null` clears optional fields; an absent field stays unchanged.
///
/// Spec: §5.10.1, §5.10.5 EventInput
#[tokio::test]
async fn event_patch_null_clears_optional_fields() {
    let app = common::app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.insert_account(
        Some(club_id),
        "vorstand@musterdorf.example",
        "s3cure!Enough#2027",
        false,
    )
    .await;
    let login = app
        .login("vorstand@musterdorf.example", "s3cure!Enough#2027")
        .await;
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = common::TestApp::session_cookie(&login).unwrap();

    // Create an event with all optional fields set.
    let create_body = serde_json::json!({
        "name": "Sommerfest 2027",
        "description": "Kaffee und Kuchen.",
        "category": "sports",
        "start_local": "2027-06-12T15:00",
        "end_local": "2027-06-12T18:00",
        "timezone": "Europe/Berlin",
        "location_name": "Festplatz Musterdorf",
        "address": {"street": "Hauptstr. 1", "postal_code": "66123", "locality": "Musterdorf"},
        "location": {"lat": 49.23, "lon": 7.0}
    });
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/events",
            &cookie,
            create_body,
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let created = common::body_json(r).await;
    let uuid = created["uuid"].as_str().unwrap().to_owned();
    assert_eq!(created["end_local"].as_str(), Some("2027-06-12T18:00"));
    assert_eq!(created["location"]["name"], "Festplatz Musterdorf");
    assert_eq!(
        created["location"]["coordinates_source"].as_str(),
        Some("event")
    );

    // PATCH with null clears the optional fields (§5.10.1 RFC 7396).
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &format!("/api/v1/me/events/{uuid}"),
            &cookie,
            serde_json::json!({
                "end_local": null,
                "location_name": null,
                "address": null,
                "location": null,
                "category": null
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let body = common::body_json(r).await;
    assert!(body["end_local"].is_null(), "end_local cleared: {body}");
    assert!(
        body["location"]["name"].is_null(),
        "location_name cleared: {body}"
    );
    // The event's own coordinates are cleared; the club fallback shows
    // with `coordinates_source = "club"` (§5.11.6).
    assert_eq!(
        body["location"]["coordinates_source"].as_str(),
        Some("club"),
        "event coordinates cleared, club fallback: {body}"
    );
    assert_eq!(
        body["location"]["address_source"].as_str(),
        Some("club"),
        "event address cleared, club fallback: {body}"
    );

    // Absent fields stay unchanged: name is not in the PATCH body.
    assert_eq!(body["name"], "Sommerfest 2027");

    // PATCH with a sub-field update on address.
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &format!("/api/v1/me/events/{uuid}"),
            &cookie,
            serde_json::json!({
                "address": {"street": "Neue Str. 5"}
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let body = common::body_json(r).await;
    // street was cleared above (address: null), now set to a new value.
    assert_eq!(
        body["location"]["address"]["street"].as_str(),
        Some("Neue Str. 5"),
        "address street updated: {body}"
    );
}

/// AC-25: Scripts and handlers are removed from club, event, note and inbox
/// content; limits enforced.
///
/// Hostile remote HTML (`<script>`, `onclick`, `javascript:` links,
/// `<img onerror>`, `style`) is stored clean in `inbox_item`; local input
/// is plain text and comes back escaped; every limit of §5.11.4 answers
/// `422 validation_failed` with the §5.10.6 field code.
///
/// Spec: §5.8 AC-25, §5.11.4, §5.10.6, §5.4 (incoming whitelist)
#[tokio::test]
async fn ac25_content_is_sanitized_and_limited() {
    let app = common::debug_app().await;
    let club_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let club_ap = "http://vereine.example/v/tv-musterdorf";
    app.insert_account(
        Some(club_id),
        "vorstand@musterdorf.example",
        "s3cure!Enough#2027",
        false,
    )
    .await;
    let login = app
        .login("vorstand@musterdorf.example", "s3cure!Enough#2027")
        .await;
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = common::TestApp::session_cookie(&login).expect("session cookie");

    // --- Remote side: hostile HTML is stored sanitized (§5.11.4) ---------
    let fake = common::fake::start().await;
    let key_id = format!("{}#main-key", fake.actor_id);
    let hostile = "<p>Schönes <strong>Event</strong>!</p>\
                   <script>alert('xss')</script>\
                   <p onclick=\"evil()\" style=\"color:red\">handler</p>\
                   <a href=\"javascript:alert(1)\">bad link</a> \
                   <a href=\"https://good.example/x\">good link</a> \
                   <img src=x onerror=alert(2)> \
                   <style>body{}</style>";
    let create = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/statuses/1/activity", fake.base_url),
        "type": "Create",
        "actor": fake.actor_id,
        "to": ["https://www.w3.org/ns/activitystreams#Public"],
        "object": {
            "id": format!("{}/statuses/1", fake.base_url),
            "type": "Note",
            "content": hostile,
            "tag": [{ "type": "Mention", "href": club_ap }],
        },
    });
    let response = app
        .request(common::fake::signed_post(
            "/inbox",
            common::DOMAIN,
            create.to_string().as_bytes(),
            &fake.keypair.private_key,
            &key_id,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let data = app.federation.to_request_data();
    clubpub::federation::activities::process_pending(&data)
        .await
        .unwrap();
    let (object_json,): (String,) =
        sqlx::query_as("SELECT object_json FROM inbox_item WHERE actor_id = ?")
            .bind(club_id)
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    let object: serde_json::Value = serde_json::from_str(&object_json).unwrap();
    let html = object["content"].as_str().expect("content");
    for banned in [
        "<script",
        "alert('xss')",
        "onclick",
        "javascript:",
        "onerror",
        "<img",
        "<style",
        "style=",
    ] {
        assert!(!html.contains(banned), "{banned} survived in {html}");
    }
    assert!(
        html.contains("<p>Schönes <strong>Event</strong>!</p>"),
        "{html}"
    );
    assert!(
        html.contains("<a href=\"https://good.example/x\" rel=\"nofollow noopener noreferrer\">"),
        "{html}"
    );

    // --- Local side: plain text comes back escaped, never raw HTML ------
    let event = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/events",
            &cookie,
            serde_json::json!({
                "name": "Sommerfest 2027",
                "description": "<script>alert(1)</script><p onmouseover=\"x()\">Text",
                "start_local": "2027-06-12T14:00",
            }),
        )
        .await;
    assert_eq!(event.status(), StatusCode::CREATED);
    let event = common::body_json(event).await;
    let html = event["description_html"].as_str().expect("html");
    assert!(!html.contains("<script"), "{html}");
    assert!(html.contains("&lt;script&gt;"), "{html}");
    assert!(
        !html.contains("<p onmouseover"),
        "the <p> the club typed is text, not a tag: {html}"
    );

    let note = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/notes",
            &cookie,
            serde_json::json!({ "content": "<script>alert(2)</script> Hallo!" }),
        )
        .await;
    assert_eq!(note.status(), StatusCode::CREATED);
    let note = common::body_json(note).await;
    let html = note["content_html"].as_str().expect("html");
    assert!(!html.contains("<script"), "{html}");
    assert!(html.contains("&lt;script&gt;"), "{html}");

    let club = app
        .authed_json(
            axum::http::Method::PATCH,
            "/api/v1/me/club",
            &cookie,
            serde_json::json!({ "summary": "<script>alert(3)</script> Turnen" }),
        )
        .await;
    assert_eq!(club.status(), StatusCode::OK);
    let club = common::body_json(club).await;
    let html = club["summary_html"].as_str().expect("html");
    assert!(!html.contains("<script"), "{html}");
    assert!(html.contains("&lt;script&gt;"), "{html}");

    // --- Local side: every limit of §5.11.4 → 422 with the field code ----
    let mut field_codes: Vec<(axum::http::Method, &str, serde_json::Value, &str, &str)> = vec![
        // event name 3–200, no < >
        (
            axum::http::Method::POST,
            "/api/v1/me/events",
            serde_json::json!({ "name": "ab", "start_local": "2027-06-12T14:00" }),
            "name",
            "too_short",
        ),
        (
            axum::http::Method::POST,
            "/api/v1/me/events",
            serde_json::json!({ "name": "x".repeat(201), "start_local": "2027-06-12T14:00" }),
            "name",
            "too_long",
        ),
        (
            axum::http::Method::POST,
            "/api/v1/me/events",
            serde_json::json!({ "name": "a<b", "start_local": "2027-06-12T14:00" }),
            "name",
            "invalid_format",
        ),
        // event description 5000
        (
            axum::http::Method::POST,
            "/api/v1/me/events",
            serde_json::json!({ "name": "Sommerfest", "description": "x".repeat(5001),
                                 "start_local": "2027-06-12T14:00" }),
            "description",
            "too_long",
        ),
        // location name 150
        (
            axum::http::Method::POST,
            "/api/v1/me/events",
            serde_json::json!({ "name": "Sommerfest", "location_name": "x".repeat(151),
                                 "start_local": "2027-06-12T14:00" }),
            "location_name",
            "too_long",
        ),
        // announcement 1–500
        (
            axum::http::Method::POST,
            "/api/v1/me/notes",
            serde_json::json!({ "content": "" }),
            "content",
            "too_short",
        ),
        (
            axum::http::Method::POST,
            "/api/v1/me/notes",
            serde_json::json!({ "content": "x".repeat(501) }),
            "content",
            "too_long",
        ),
        // club summary 500
        (
            axum::http::Method::PATCH,
            "/api/v1/me/club",
            serde_json::json!({ "summary": "x".repeat(501) }),
            "summary",
            "too_long",
        ),
    ];
    // At the limits themselves everything is accepted (§5.11.4).
    let ok = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/events",
            &cookie,
            serde_json::json!({ "name": "x".repeat(200), "description": "y".repeat(5000),
                                 "location_name": "z".repeat(150),
                                 "start_local": "2027-06-12T14:00" }),
        )
        .await;
    assert_eq!(ok.status(), StatusCode::CREATED);
    let ok = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/notes",
            &cookie,
            serde_json::json!({ "content": "x".repeat(500) }),
        )
        .await;
    assert_eq!(ok.status(), StatusCode::CREATED);
    let ok = app
        .authed_json(
            axum::http::Method::PATCH,
            "/api/v1/me/club",
            &cookie,
            serde_json::json!({ "summary": "x".repeat(500) }),
        )
        .await;
    assert_eq!(ok.status(), StatusCode::OK);

    for (method, uri, body, field, code) in field_codes.drain(..) {
        let response = app.authed_json(method, uri, &cookie, body).await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY, "{uri}");
        let doc = common::body_json(response).await;
        assert_eq!(doc["error"], "validation_failed", "{uri}");
        assert_eq!(doc["fields"][field], code, "{uri}: {doc}");
    }

    // The remote actor's name is stored as plain text (§5.11.4): the fake
    // server's "Alice Test" arrives without markup, and a name with markup
    // is stripped on the federation path (unit-tested in domain::text).
    let (name,): (Option<String>,) = sqlx::query_as("SELECT name FROM remote_actor WHERE id = ?")
        .bind(&fake.actor_id)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(name.as_deref(), Some("Alice Test"));
    let response = app.authed_get("/api/v1/me/inbox", &cookie).await;
    let page = common::body_json(response).await;
    assert_eq!(page["items"][0]["author"]["name"], "Alice Test");
}

/// AC-26: a suspended club answers `403` (AS2) / is hidden from WebFinger,
/// API and feeds, gets no new deliveries and federates nothing; unsuspend
/// restores everything. Driven through the CLI domain functions (§4.1).
///
/// Spec: §5.8 AC-26, §5.11.5, §5.2
#[tokio::test]
async fn ac26_suspended_club_is_hidden_and_not_federated() {
    let app = common::app().await;
    let club_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.insert_event(club_id, "uuid-1", "Sommerfest 2027", "2027-06-12T15:00:00Z")
        .await;
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, follow_activity_id)
         VALUES (?, 'https://mastodon.example/users/alice', 'https://mastodon.example/users/alice/inbox', 'https://mastodon.example/follows/1')",
    )
    .bind(club_id)
    .execute(&app.state.db)
    .await
    .unwrap();
    // A pending delivery job exists (e.g. from an event create).
    sqlx::query(
        "INSERT INTO delivery_job (actor_id, activity_id, inbox_url, host, payload)
         VALUES (?, 'https://vereine.example/e/uuid-1#create', 'https://mastodon.example/users/alice/inbox', 'mastodon.example', '{}')",
    )
    .bind(club_id)
    .execute(&app.state.db)
    .await
    .unwrap();
    let data = app.federation.to_request_data();

    // Suspend (CLI path, §5.11.5).
    let suspended =
        clubpub::domain::moderation::suspend_club(&data, "tv-musterdorf", "court order", None)
            .await
            .unwrap();
    assert_eq!(suspended.status, "suspended");
    assert_eq!(suspended.status_reason.as_deref(), Some("court order"));

    // AS2 → 403 (no Tombstone, revision 3), browser → 303 unchanged.
    let r = app
        .request(
            Request::get("/v/tv-musterdorf")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // WebFinger → 404.
    let r = app
        .get("/.well-known/webfinger?resource=acct:tv-musterdorf@vereine.example")
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Hidden from the API list and the map.
    let doc = common::body_json(app.get("/api/v1/clubs").await).await;
    assert_eq!(doc["total"], 0);
    let map = common::body_json(app.get("/map.geojson").await).await;
    assert_eq!(map["features"].as_array().unwrap().len(), 0);
    // No new deliveries: the pending job is not due for the worker (§5.11.5).
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let due = clubpub::db::queue::list_due_jobs(&app.state.db, &now, 100)
        .await
        .unwrap();
    assert!(due.is_empty(), "suspended club gets no deliveries");

    // Unsuspend restores everything (no replay needed).
    let active = clubpub::domain::moderation::unsuspend_club(&data, "tv-musterdorf", None)
        .await
        .unwrap();
    assert_eq!(active.status, "active");
    assert!(active.status_reason.is_none());
    let r = app
        .request(
            Request::get("/v/tv-musterdorf")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let due = clubpub::db::queue::list_due_jobs(&app.state.db, &now, 100)
        .await
        .unwrap();
    assert_eq!(due.len(), 1, "pending job is due again after unsuspend");
}

/// AC-27: deleting a club sends `Delete{Group}` (Tombstone) to club and
/// relay followers, purges events/notes/followers/account/sessions, keeps
/// the slug reserved (`410`).
///
/// Spec: §5.8 AC-27, §5.11.5
#[tokio::test]
async fn ac27_deleted_club_sends_delete_group_and_reserves_slug() {
    let app = common::app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.insert_event(club_id, "uuid-1", "Sommerfest 2027", "2027-06-12T15:00:00Z")
        .await;
    app.insert_account(
        Some(club_id),
        "vorstand@musterdorf.example",
        "s3cure!Enough#2027",
        false,
    )
    .await;
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, follow_activity_id)
         VALUES (?, 'https://mastodon.example/users/alice', 'https://mastodon.example/users/alice/inbox', 'https://mastodon.example/follows/1')",
    )
    .bind(club_id)
    .execute(&app.state.db)
    .await
    .unwrap();
    let relay = clubpub::db::actors::find_actor_by_slug(&app.state.db, "relay")
        .await
        .unwrap()
        .unwrap();
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, follow_activity_id)
         VALUES (?, 'https://mobilizon.example/relay', 'https://mobilizon.example/relay/inbox', 'https://mobilizon.example/follows/1')",
    )
    .bind(relay.id)
    .execute(&app.state.db)
    .await
    .unwrap();
    let data = app.federation.to_request_data();

    clubpub::domain::moderation::delete_club(&data, "tv-musterdorf", None)
        .await
        .unwrap();

    // Actor row stays with status deleted (slug reserved).
    let actor = clubpub::db::actors::find_actor_by_slug(&app.state.db, "tv-musterdorf")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(actor.status, "deleted");
    // AS2 → 410 with Tombstone; WebFinger → 404.
    let r = app
        .request(
            Request::get("/v/tv-musterdorf")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status(), StatusCode::GONE);
    let body = common::body_json(r).await;
    assert_eq!(body["type"], "Tombstone");
    assert_eq!(body["formerType"], "Group");
    let r = app
        .get("/.well-known/webfinger?resource=acct:tv-musterdorf@vereine.example")
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    // Delete{Group} delivery jobs to the club follower and the relay follower.
    let jobs: Vec<(String, String)> = sqlx::query_as(
        "SELECT activity_id, payload FROM delivery_job WHERE actor_id = ? ORDER BY id",
    )
    .bind(club_id)
    .fetch_all(&app.state.db)
    .await
    .unwrap();
    assert_eq!(jobs.len(), 2, "club follower + relay follower");
    for (activity_id, payload) in &jobs {
        assert!(activity_id.contains("#delete-"), "{activity_id}");
        assert!(payload.contains("\"Delete\""), "{payload}");
        assert!(payload.contains("Tombstone"), "{payload}");
    }
    let inboxes: Vec<(String,)> =
        sqlx::query_as("SELECT inbox_url FROM delivery_job WHERE actor_id = ? ORDER BY id")
            .bind(club_id)
            .fetch_all(&app.state.db)
            .await
            .unwrap();
    assert!(inboxes.iter().any(|(i,)| i.contains("mastodon.example")));
    assert!(inboxes.iter().any(|(i,)| i.contains("mobilizon.example")));

    // Purged: the club's events, notes, followers, its account and sessions.
    let counts: Vec<(i64,)> = vec![
        sqlx::query_as("SELECT COUNT(*) FROM event WHERE actor_id = ?")
            .bind(club_id)
            .fetch_one(&app.state.db)
            .await
            .unwrap(),
        sqlx::query_as("SELECT COUNT(*) FROM note WHERE actor_id = ?")
            .bind(club_id)
            .fetch_one(&app.state.db)
            .await
            .unwrap(),
        sqlx::query_as("SELECT COUNT(*) FROM follower WHERE local_actor_id = ?")
            .bind(club_id)
            .fetch_one(&app.state.db)
            .await
            .unwrap(),
        sqlx::query_as("SELECT COUNT(*) FROM account WHERE actor_id = ?")
            .bind(club_id)
            .fetch_one(&app.state.db)
            .await
            .unwrap(),
        sqlx::query_as("SELECT COUNT(*) FROM session")
            .fetch_one(&app.state.db)
            .await
            .unwrap(),
    ];
    for (n,) in &counts {
        assert_eq!(*n, 0, "purged");
    }
}

/// Bug 2 (§5.6, §5.11.5): after a club is deleted, the private key is kept
/// until all `Delete{Group}` delivery jobs of that activity are finished,
/// then it is removed.
///
/// Spec: §5.6 Delivery, §5.11.5 Moderation
#[tokio::test]
async fn deleted_club_private_key_removed_after_delete_group_jobs_finished() {
    let app = common::app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    // One follower so the Delete{Group} jobs are created.
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, follow_activity_id)
         VALUES (?, 'https://mastodon.example/users/alice', 'https://mastodon.example/users/alice/inbox', 'https://mastodon.example/follows/1')",
    )
    .bind(club_id)
    .execute(&app.state.db)
    .await
    .unwrap();
    let data = app.federation.to_request_data();

    // The club has a private key before deletion.
    let actor_before = clubpub::db::actors::find_actor_by_slug(&app.state.db, "tv-musterdorf")
        .await
        .unwrap()
        .unwrap();
    assert!(
        actor_before.private_key_pem.is_some(),
        "private key present before deletion"
    );

    clubpub::domain::moderation::delete_club(&data, "tv-musterdorf", None)
        .await
        .unwrap();

    // After deletion the actor row stays with status `deleted` and the
    // private key is still present (the Delete{Group} jobs are pending).
    let actor_deleted = clubpub::db::actors::find_actor_by_slug(&app.state.db, "tv-musterdorf")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(actor_deleted.status, "deleted");
    assert!(
        actor_deleted.private_key_pem.is_some(),
        "private key kept while Delete{{Group}} jobs are pending (§5.6)"
    );

    // The Delete{Group} jobs exist and are pending.
    let jobs: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, activity_id, status FROM delivery_job WHERE actor_id = ? ORDER BY id",
    )
    .bind(club_id)
    .fetch_all(&app.state.db)
    .await
    .unwrap();
    assert!(!jobs.is_empty(), "Delete{{Group}} jobs created");
    let activity_id = jobs[0].1.clone();
    for (_, aid, status) in &jobs {
        assert_eq!(aid, &activity_id, "all jobs share the same activity_id");
        assert_eq!(status, "pending");
    }

    // While any job of the activity is still pending, the key is kept.
    let first_job = clubpub::db::models::DeliveryJob {
        id: jobs[0].0,
        actor_id: club_id,
        activity_id: Some(activity_id.clone()),
        inbox_url: String::new(),
        host: None,
        payload: String::new(),
        attempts: 0,
        next_attempt_at: String::new(),
        status: "pending".to_owned(),
        last_error: None,
        created_at: String::new(),
    };
    clubpub::delivery::worker::maybe_clear_private_key(&data, &first_job).await;
    let actor_still = clubpub::db::actors::find_actor_by_slug(&app.state.db, "tv-musterdorf")
        .await
        .unwrap()
        .unwrap();
    assert!(
        actor_still.private_key_pem.is_some(),
        "private key kept while jobs are pending"
    );

    // Mark all jobs of the activity as done (simulating finished deliveries).
    for (job_id, _, _) in &jobs {
        sqlx::query("UPDATE delivery_job SET status = 'done' WHERE id = ?")
            .bind(job_id)
            .execute(&app.state.db)
            .await
            .unwrap();
    }

    // Now the hook removes the private key.
    clubpub::delivery::worker::maybe_clear_private_key(&data, &first_job).await;
    let actor_final = clubpub::db::actors::find_actor_by_slug(&app.state.db, "tv-musterdorf")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(actor_final.status, "deleted");
    assert!(
        actor_final.private_key_pem.is_none(),
        "private key removed after all Delete{{Group}} jobs finished (§5.6)"
    );
}

/// AC-28: a domain block rejects inbound (`403`), fails pending deliveries
/// to the host, removes its followers and inbox items; the actions are in
/// the audit log with `detail = 'cli'`.
///
/// Spec: §5.8 AC-28, §5.11.5
#[tokio::test]
async fn ac28_domain_block_and_audit_log() {
    let app = common::debug_app().await;
    let club_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, follow_activity_id)
         VALUES (?, 'http://spam.example/users/bob', 'http://spam.example/users/bob/inbox', 'http://spam.example/follows/1')",
    )
    .bind(club_id)
    .execute(&app.state.db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO delivery_job (actor_id, activity_id, inbox_url, host, payload)
         VALUES (?, 'https://vereine.example/e/uuid-1#create', 'http://spam.example/users/bob/inbox', 'spam.example', '{}')",
    )
    .bind(club_id)
    .execute(&app.state.db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO inbox_queue (activity_json, target_actor_id) VALUES ('{\"id\":\"http://spam.example/activities/1\",\"type\":\"Follow\",\"actor\":\"http://spam.example/users/bob\"}', ?)",
    )
    .bind(club_id)
    .execute(&app.state.db)
    .await
    .unwrap();
    let data = app.federation.to_request_data();

    clubpub::domain::moderation::block_domain(
        &data,
        "Spam.Example",
        "spam",
        Some("public note"),
        None,
    )
    .await
    .unwrap();

    // Inbound from the domain (or a subdomain) → 403 at the pipeline pre-check.
    assert!(
        clubpub::db::blocks::domain_blocked(&app.state.db, "spam.example")
            .await
            .unwrap()
    );
    assert!(
        clubpub::db::blocks::domain_blocked(&app.state.db, "sub.spam.example")
            .await
            .unwrap()
    );
    let r = app
        .request(
            Request::post("/v/tv-musterdorf/inbox")
                .header(header::CONTENT_TYPE, ACTIVITY_JSON)
                .body(Body::from(
                    r#"{"id":"http://spam.example/activities/9","type":"Follow","actor":"http://spam.example/users/bob","object":"https://vereine.example/v/tv-musterdorf"}"#,
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "blocked domain → 403");

    // Pending delivery job to the host is failed; follower and inbox item gone.
    let (status,): (String,) =
        sqlx::query_as("SELECT status FROM delivery_job WHERE host = 'spam.example'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(status, "failed");
    let (followers,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM follower")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(followers, 0);
    let (items,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM inbox_queue")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(items, 0);

    // Audit log: the block with detail 'cli'.
    let entries: Vec<(String, Option<String>, String)> =
        sqlx::query_as("SELECT action, target, detail FROM audit_log ORDER BY id")
            .fetch_all(&app.state.db)
            .await
            .unwrap();
    assert!(entries
        .iter()
        .any(|(a, t, d)| a == "block" && t.as_deref() == Some("spam.example") && d == "cli"));

    // Unblock restores nothing but allows again.
    clubpub::domain::moderation::unblock_domain(&data, "spam.example", None)
        .await
        .unwrap();
    assert!(
        !clubpub::db::blocks::domain_blocked(&app.state.db, "spam.example")
            .await
            .unwrap()
    );
}

/// AC-23, admin part: without a session every admin route answers `401
/// unauthenticated`, with a club session `403 forbidden`; the admin session
/// passes the guard (write actions then fail on the state machine, not on
/// the role check).
///
/// Spec: §5.8 AC-23, §5.10.3, §5.11.5
#[tokio::test]
async fn ac23_admin_api_routes_enforce_roles() {
    let app = common::app().await;
    let club_suspended = app.insert_club("tv-s", "TV S", "suspended").await;
    let club_pending = app.insert_club("tv-p", "TV P", "pending").await;
    let club_rejected = app.insert_club("tv-r", "TV R", "rejected").await;
    app.insert_account(
        Some(club_suspended),
        "s@example.org",
        "s3cure!Enough#2027",
        false,
    )
    .await;
    app.insert_account(None, "admin@example.org", "s3cure!Enough#2027", true)
        .await;
    // An existing block, so the admin POST answers 409 (guard passed).
    let data = app.federation.to_request_data();
    clubpub::domain::moderation::block_domain(&data, "blocked.example", "spam", None, None)
        .await
        .unwrap();

    // (method, path, body) of every admin route (§5.10.3); the write routes
    // use targets whose state makes the action fail after the guard.
    let routes: Vec<(axum::http::Method, String, serde_json::Value)> = vec![
        (
            axum::http::Method::GET,
            "/api/v1/admin/stats".to_owned(),
            serde_json::Value::Null,
        ),
        (
            axum::http::Method::GET,
            "/api/v1/admin/clubs".to_owned(),
            serde_json::Value::Null,
        ),
        (
            axum::http::Method::GET,
            format!("/api/v1/admin/clubs/{club_suspended}"),
            serde_json::Value::Null,
        ),
        (
            axum::http::Method::POST,
            format!("/api/v1/admin/clubs/{club_suspended}/suspend"),
            serde_json::json!({"reason": "again"}),
        ),
        (
            axum::http::Method::POST,
            format!("/api/v1/admin/clubs/{club_pending}/unsuspend"),
            serde_json::json!({}),
        ),
        (
            axum::http::Method::DELETE,
            format!("/api/v1/admin/clubs/{club_rejected}"),
            serde_json::Value::Null,
        ),
        (
            axum::http::Method::GET,
            "/api/v1/admin/domain-blocks".to_owned(),
            serde_json::Value::Null,
        ),
        (
            axum::http::Method::POST,
            "/api/v1/admin/domain-blocks".to_owned(),
            serde_json::json!({"domain": "blocked.example", "reason": "spam"}),
        ),
        (
            axum::http::Method::DELETE,
            "/api/v1/admin/domain-blocks/unknown.example".to_owned(),
            serde_json::Value::Null,
        ),
        (
            axum::http::Method::GET,
            "/api/v1/admin/hosts".to_owned(),
            serde_json::Value::Null,
        ),
        (
            axum::http::Method::GET,
            "/api/v1/admin/audit-log".to_owned(),
            serde_json::Value::Null,
        ),
    ];
    let base = app.state.config.web_base_url();
    let build = |method: &axum::http::Method,
                 path: &str,
                 body: &serde_json::Value,
                 cookie: Option<&str>|
     -> Request<Body> {
        let mut builder = Request::builder()
            .method(method.clone())
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, base.clone());
        if let Some(cookie) = cookie {
            builder = builder.header(header::COOKIE, format!("__Host-session={cookie}"));
        }
        if body.is_null() {
            builder.body(Body::empty()).unwrap()
        } else {
            builder.body(Body::from(body.to_string())).unwrap()
        }
    };

    // Without a session → 401 unauthenticated (§5.10.3, AC-23).
    for (method, path, body) in &routes {
        let r = app.request(build(method, path, body, None)).await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{method} {path}");
        assert_eq!(common::body_json(r).await["error"], "unauthenticated");
    }

    // With a club session → 403 forbidden (§5.10.3, AC-23).
    let login = app.login("s@example.org", "s3cure!Enough#2027").await;
    let cookie_club = common::TestApp::session_cookie(&login).unwrap();
    for (method, path, body) in &routes {
        let r = app
            .request(build(method, path, body, Some(&cookie_club)))
            .await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{method} {path}");
        assert_eq!(common::body_json(r).await["error"], "forbidden");
    }

    // The admin session passes the guard on every route: reads answer 200,
    // writes fail on the state machine or the missing target, never on the
    // role check.
    let login = app.login("admin@example.org", "s3cure!Enough#2027").await;
    let cookie_admin = common::TestApp::session_cookie(&login).unwrap();
    for (method, path, body) in &routes {
        let r = app
            .request(build(method, path, body, Some(&cookie_admin)))
            .await;
        let status = r.status();
        assert!(
            status != StatusCode::UNAUTHORIZED && status != StatusCode::FORBIDDEN,
            "{method} {path} passed the admin guard"
        );
        if *method == axum::http::Method::GET {
            assert_eq!(status, StatusCode::OK, "{method} {path}");
        }
        let expected = match (method.as_str(), path.as_str()) {
            ("POST", p) if p.ends_with("/suspend") => StatusCode::CONFLICT,
            ("POST", p) if p.ends_with("/unsuspend") => StatusCode::CONFLICT,
            ("POST", "/api/v1/admin/domain-blocks") => StatusCode::CONFLICT,
            ("DELETE", p) if p.ends_with("/unknown.example") => StatusCode::NOT_FOUND,
            ("DELETE", _) => StatusCode::CONFLICT, // rejected club: no delete (§5.11.5)
            _ => StatusCode::OK,
        };
        assert_eq!(status, expected, "{method} {path}");
    }
}

/// AC-26 via the admin API: suspend/unsuspend through
/// `POST /api/v1/admin/clubs/{id}/suspend` and `/unsuspend` have the same
/// effects as the CLI (`domain::moderation`) and write one audit entry each
/// naming the admin (`detail = "api"`); transitions outside the state
/// machine → `409 invalid_state` (§5.11.5).
///
/// Spec: §5.8 AC-26, §5.10.3, §5.10.5, §5.11.5
#[tokio::test]
async fn ac26_suspend_via_admin_api_has_the_same_effects_as_the_cli() {
    let app = common::app().await;
    let club_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.insert_account(None, "admin@example.org", "s3cure!Enough#2027", true)
        .await;
    app.insert_event(club_id, "uuid-1", "Sommerfest 2027", "2027-06-12T15:00:00Z")
        .await;
    // A pending delivery job exists (like the CLI variant of AC-26): the
    // suspension stops it, the unsuspension releases it.
    sqlx::query(
        "INSERT INTO delivery_job (actor_id, activity_id, inbox_url, host, payload)
         VALUES (?, 'https://vereine.example/e/uuid-1#create', 'https://mastodon.example/users/alice/inbox', 'mastodon.example', '{}')",
    )
    .bind(club_id)
    .execute(&app.state.db)
    .await
    .unwrap();
    let login = app.login("admin@example.org", "s3cure!Enough#2027").await;
    let cookie = common::TestApp::session_cookie(&login).unwrap();
    let path_suspend = format!("/api/v1/admin/clubs/{club_id}/suspend");
    let path_unsuspend = format!("/api/v1/admin/clubs/{club_id}/unsuspend");

    // Validation (§5.10.5): reason required and max 1000.
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &path_suspend,
            &cookie,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = common::body_json(r).await;
    assert_eq!(body["error"], "validation_failed");
    assert_eq!(body["fields"]["reason"], "required");
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &path_suspend,
            &cookie,
            serde_json::json!({"reason": "x".repeat(1001)}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(common::body_json(r).await["fields"]["reason"], "too_long");
    // Unknown id → 404 (§5.10.5).
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/admin/clubs/999999/suspend",
            &cookie,
            serde_json::json!({"reason": "x"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // CSRF: a foreign origin is rejected before anything happens (§5.10.2).
    let r = app
        .request(
            Request::post(&path_suspend)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, "https://evil.example")
                .header(header::COOKIE, format!("__Host-session={cookie}"))
                .body(Body::from(r#"{"reason":"x"}"#))
                .unwrap(),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(common::body_json(r).await["error"], "csrf_failed");

    // Suspend via the API → 200 with the AdminClub.
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &path_suspend,
            &cookie,
            serde_json::json!({"reason": "court order"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let doc = common::body_json(r).await;
    assert_eq!(doc["id"], club_id);
    assert_eq!(doc["status"], "suspended");
    assert_eq!(doc["status_reason"], "court order");

    // Same effects as the CLI (AC-26): AS2 403, hidden from the API list,
    // no due deliveries.
    let r = app
        .request(
            Request::get("/v/tv-musterdorf")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let doc = common::body_json(app.get("/api/v1/clubs").await).await;
    assert_eq!(doc["total"], 0);
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let due = clubpub::db::queue::list_due_jobs(&app.state.db, &now, 100)
        .await
        .unwrap();
    assert!(due.is_empty(), "suspended club gets no deliveries");

    // Outside the state machine → 409 invalid_state (§5.11.5).
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &path_suspend,
            &cookie,
            serde_json::json!({"reason": "again"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(common::body_json(r).await["error"], "invalid_state");

    // One audit entry per action, naming the admin, detail "api" (§5.11.5).
    let r = app
        .authed_get("/api/v1/admin/audit-log?per_page=100", &cookie)
        .await;
    let doc = common::body_json(r).await;
    let entries = doc["items"].as_array().unwrap();
    let suspend_entry = entries
        .iter()
        .find(|e| e["action"] == "suspend")
        .expect("suspend audit entry");
    assert_eq!(suspend_entry["target"], "tv-musterdorf");
    assert_eq!(suspend_entry["detail"], "api");
    assert_eq!(suspend_entry["account_email"], "admin@example.org");

    // Unsuspend restores everything (no replay); audit entry.
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &path_unsuspend,
            &cookie,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let doc = common::body_json(r).await;
    assert_eq!(doc["status"], "active");
    assert!(doc.get("status_reason").is_none());
    let actor = clubpub::db::actors::find_actor_by_slug(&app.state.db, "tv-musterdorf")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(actor.status, "active");
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let due = clubpub::db::queue::list_due_jobs(&app.state.db, &now, 100)
        .await
        .unwrap();
    assert_eq!(due.len(), 1, "pending job is due again after unsuspend");
    let r = app
        .authed_get("/api/v1/admin/audit-log?per_page=100", &cookie)
        .await;
    let doc = common::body_json(r).await;
    assert!(doc["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["action"] == "unsuspend"
            && e["account_email"] == "admin@example.org"
            && e["target"] == "tv-musterdorf"
            && e["detail"] == "api"));
}

/// AC-27 via the admin API: `DELETE /api/v1/admin/clubs/{id}` sends
/// `Delete{Group}`, purges the club's data and keeps the slug reserved, like
/// the CLI, and writes the audit entry naming the admin.
///
/// Spec: §5.8 AC-27, §5.10.3, §5.10.5, §5.11.5
#[tokio::test]
async fn ac27_delete_via_admin_api_purges_and_reserves_slug() {
    let app = common::app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.insert_account(
        Some(club_id),
        "vorstand@musterdorf.example",
        "s3cure!Enough#2027",
        false,
    )
    .await;
    app.insert_account(None, "admin@example.org", "s3cure!Enough#2027", true)
        .await;
    app.insert_event(club_id, "uuid-1", "Sommerfest 2027", "2027-06-12T15:00:00Z")
        .await;
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, follow_activity_id)
         VALUES (?, 'https://mastodon.example/users/alice', 'https://mastodon.example/users/alice/inbox', 'https://mastodon.example/follows/1')",
    )
    .bind(club_id)
    .execute(&app.state.db)
    .await
    .unwrap();
    let login = app.login("admin@example.org", "s3cure!Enough#2027").await;
    let cookie = common::TestApp::session_cookie(&login).unwrap();

    let r = app
        .authed_json(
            axum::http::Method::DELETE,
            &format!("/api/v1/admin/clubs/{club_id}"),
            &cookie,
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    // Slug reserved (actor row stays, status deleted), AS2 410.
    let actor = clubpub::db::actors::find_actor_by_slug(&app.state.db, "tv-musterdorf")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(actor.status, "deleted");
    let r = app
        .request(
            Request::get("/v/tv-musterdorf")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status(), StatusCode::GONE);
    // Delete{Group} delivery job, purged account and events.
    let (jobs,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM delivery_job WHERE actor_id = ?")
        .bind(club_id)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert!(jobs > 0, "Delete{{Group}} is enqueued");
    for sql in [
        "SELECT COUNT(*) FROM event WHERE actor_id = ?",
        "SELECT COUNT(*) FROM note WHERE actor_id = ?",
        "SELECT COUNT(*) FROM follower WHERE local_actor_id = ?",
        "SELECT COUNT(*) FROM account WHERE actor_id = ?",
    ] {
        let (n,): (i64,) = sqlx::query_as(sql)
            .bind(club_id)
            .fetch_one(&app.state.db)
            .await
            .unwrap();
        assert_eq!(n, 0, "{sql} purged");
    }
    // Audit entry naming the admin (§5.11.5).
    let entries: Vec<(Option<i64>, String, Option<String>, String)> =
        sqlx::query_as("SELECT account_id, action, target, detail FROM audit_log")
            .fetch_all(&app.state.db)
            .await
            .unwrap();
    assert!(entries.iter().any(|(account_id, action, target, detail)| {
        account_id.is_some()
            && action == "delete"
            && target.as_deref() == Some("tv-musterdorf")
            && detail == "api"
    }));
    // Deleting a deleted club again → 409 (state machine, §5.11.5).
    let r = app
        .authed_json(
            axum::http::Method::DELETE,
            &format!("/api/v1/admin/clubs/{club_id}"),
            &cookie,
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
}

/// AC-28 via the admin API: domain blocks created and removed via
/// `POST`/`DELETE /api/v1/admin/domain-blocks` behave like the CLI, store
/// the admin as `created_by`, write one audit entry each and answer `409`
/// when the domain is already blocked.
///
/// Spec: §5.8 AC-28, §5.10.3, §5.10.5, §5.11.5
#[tokio::test]
async fn ac28_domain_blocks_via_admin_api_write_audit_entries() {
    let app = common::debug_app().await;
    let club_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.insert_account(None, "admin@example.org", "s3cure!Enough#2027", true)
        .await;
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, follow_activity_id)
         VALUES (?, 'http://spam.example/users/bob', 'http://spam.example/users/bob/inbox', 'http://spam.example/follows/1')",
    )
    .bind(club_id)
    .execute(&app.state.db)
    .await
    .unwrap();
    let login = app.login("admin@example.org", "s3cure!Enough#2027").await;
    let cookie = common::TestApp::session_cookie(&login).unwrap();

    // Validation (§5.10.5): domain must be a plain host name.
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/admin/domain-blocks",
            &cookie,
            serde_json::json!({"domain": "https://spam.example/x", "reason": "spam"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        common::body_json(r).await["fields"]["domain"],
        "invalid_format"
    );
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/admin/domain-blocks",
            &cookie,
            serde_json::json!({"domain": "spam.example"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(common::body_json(r).await["fields"]["reason"], "required");

    // Block via the API → 201; the stored domain is lowercased and
    // created_by is the admin (§5.10.5).
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/admin/domain-blocks",
            &cookie,
            serde_json::json!({"domain": "Spam.Example", "reason": "spam", "public_note": "public note"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(
        r.headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok()),
        Some("/api/v1/admin/domain-blocks/spam.example")
    );
    let doc = common::body_json(r).await;
    assert_eq!(doc["domain"], "spam.example");
    assert_eq!(doc["reason"], "spam");
    assert_eq!(doc["public_note"], "public note");
    assert_eq!(doc["created_by"], "admin@example.org");
    assert!(
        clubpub::db::blocks::domain_blocked(&app.state.db, "spam.example")
            .await
            .unwrap()
    );
    // The followers of the host are removed (same effect as the CLI, AC-28).
    let (followers,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM follower")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(followers, 0);

    // Already blocked → 409 invalid_state (§5.10.5).
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/admin/domain-blocks",
            &cookie,
            serde_json::json!({"domain": "spam.example", "reason": "again"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(common::body_json(r).await["error"], "invalid_state");

    // The list shows the block (§5.10.3).
    let r = app.authed_get("/api/v1/admin/domain-blocks", &cookie).await;
    let doc = common::body_json(r).await;
    assert_eq!(doc["total"], 1);
    assert_eq!(doc["items"][0]["domain"], "spam.example");
    assert_eq!(doc["items"][0]["created_by"], "admin@example.org");

    // Unblock via the API → 204; unknown → 404 (§5.10.5).
    let r = app
        .authed_json(
            axum::http::Method::DELETE,
            "/api/v1/admin/domain-blocks/spam.example",
            &cookie,
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = app
        .authed_json(
            axum::http::Method::DELETE,
            "/api/v1/admin/domain-blocks/spam.example",
            &cookie,
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    // Audit entries: block and unblock naming the admin, detail "api";
    // the audit-log endpoint lists them newest first with the account
    // email (§5.10.3, §5.11.5).
    let r = app.authed_get("/api/v1/admin/audit-log", &cookie).await;
    let doc = common::body_json(r).await;
    let entries = doc["items"].as_array().unwrap();
    let ids: Vec<i64> = entries.iter().map(|e| e["id"].as_i64().unwrap()).collect();
    assert!(
        ids.windows(2).all(|w| w[0] > w[1]),
        "audit log is newest first: {ids:?}"
    );
    assert!(entries.iter().any(|e| e["action"] == "unblock"
        && e["target"] == "spam.example"
        && e["detail"] == "api"
        && e["account_email"] == "admin@example.org"));
    assert!(entries.iter().any(|e| e["action"] == "block"
        && e["target"] == "spam.example"
        && e["detail"] == "api"
        && e["account_email"] == "admin@example.org"));
}

/// AC-29: Visitor reports are stored without IP; incoming Flag creates a federation report.
///
/// Spec: §5.8 AC-29, §5.11.5
#[tokio::test]
#[ignore = "spec §5.8 AC-29 – F-08 reports not built yet"]
async fn ac29_reports_from_visitors_and_flags() {
    todo!("write together with the feature (spec §5.11.5)");
}

/// AC-30: Starting with pending migrations writes a pre-migration backup
/// first; starting with a changed `domain` aborts and leaves the database
/// unchanged.
///
/// Spec: §5.8 AC-30, §5.7.1, §5.7.5, §5.3 Instance row
#[tokio::test]
async fn ac30_startup_backup_and_domain_guard() {
    // (c) A fresh database gets no pre-migration backup.
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().to_owned();
    let _app = common::app_with_config(common::base_config(&data_dir)).await;
    assert!(
        !data_dir.join("backups").exists(),
        "fresh database must not get a backup"
    );
    // The instance row was created and synced from [instance] (§5.3).
    let (domain, name, tz): (String, String, String) =
        sqlx::query_as("SELECT domain, name, default_timezone FROM instance WHERE id = 1")
            .fetch_one(&_app.state.db)
            .await
            .unwrap();
    assert_eq!(domain, "vereine.example");
    assert_eq!(name, "Vereine im Saarland");
    assert_eq!(tz, "Europe/Berlin");

    // (b) A database migrated only to the first migration gets a backup
    // before migration 2 runs.
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().to_owned();
    let db_path = data_dir.join("clubpub.sqlite");
    {
        let pool = clubpub::db::connect(&db_path).await.unwrap();
        let migrator = sqlx::migrate!("./migrations");
        migrator.run_to(20261212000000, &pool).await.unwrap();
        pool.close().await;
    }
    let app = common::app_with_config(common::base_config(&data_dir)).await;
    let backups: Vec<_> = std::fs::read_dir(data_dir.join("backups"))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(backups.len(), 1, "exactly one pre-migration backup");
    let file_name = backups[0].file_name().into_string().unwrap();
    let prefix = "pre-migrate-20261212000000-";
    assert!(file_name.starts_with(prefix), "{file_name}");
    assert!(file_name.ends_with(".sqlite"), "{file_name}");
    // {timestamp} = YYYYMMDD-HHMMSS UTC (§5.7.5).
    let timestamp = &file_name[prefix.len()..file_name.len() - ".sqlite".len()];
    assert_eq!(timestamp.len(), 15, "{timestamp}");
    assert_eq!(&timestamp[8..9], "-", "{timestamp}");
    assert!(
        timestamp
            .chars()
            .enumerate()
            .all(|(i, c)| c.is_ascii_digit() || (i == 8 && c == '-')),
        "{timestamp}"
    );
    // Backup files are secret: mode 0600 on Unix (§5.7.5).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(backups[0].path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "mode 0600, got {mode:o}");
        let dir_mode = std::fs::metadata(data_dir.join("backups"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(
            dir_mode & 0o777,
            0o700,
            "backups dir 0700, got {dir_mode:o}"
        );
    }
    // All migrations are applied now, the instance row exists.
    let versions: Vec<(i64,)> =
        sqlx::query_as("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&app.state.db)
            .await
            .unwrap();
    assert_eq!(versions.len(), 16); // migrations 1–16
    let (inst,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM instance WHERE id = 1")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(inst, 1);

    // (a) A changed domain aborts with an error naming both domains and
    // leaves the database file byte-identical.
    // Compare the main file and the WAL: in WAL mode a stray write would land
    // in `-wal`, not in the main file.
    let wal_path = data_dir.join("clubpub.sqlite-wal");
    let snapshot = || {
        (
            std::fs::read(&db_path).unwrap(),
            std::fs::read(&wal_path).unwrap_or_default(),
        )
    };
    let before = snapshot();
    let mut config = common::base_config(&data_dir);
    config.domain = "other.example".to_owned();
    let err = match clubpub::build(config).await {
        Ok(_) => panic!("domain change must abort"),
        Err(err) => err,
    };
    let message = format!("{err:#}");
    assert!(
        message.contains("vereine.example") && message.contains("other.example"),
        "error names both domains: {message}"
    );
    let after = snapshot();
    assert!(
        before == after,
        "database and WAL unchanged after aborted start"
    );
}

/// AC-31: Every mail trigger of §5.11.7 produces exactly one mail (or
/// `pending_mail` row without SMTP) to the right recipient with a working
/// link built from `[web]`, and no mail or API answer reveals whether an
/// address is registered.
///
/// Built with #27: M-05 (suspend), M-06 (unsuspend), M-07 (forgot), M-08
/// (password change and reset), M-09 (email changed), M-10 (delete) and the
/// M-01 + M-12 of the email change. **Triggers that #26 (registration)
/// must add here:** M-01 on registration, M-02 (verified registration),
/// M-03 (approved), M-04 (rejected), M-12 on registration with a taken
/// address. **Triggers that #29 (reports) must add:** M-11 (new reports,
/// at most one mail per hour). Their templates exist (locale tests cover
/// all twelve) – only the trigger flows are missing.
///
/// Spec: §5.8 AC-31, §5.11.1, §5.11.2, §5.11.7, §5.7.2 (`[web]` links)
#[tokio::test]
async fn ac31_mail_triggers_send_one_mail_each() {
    // Without [smtp] every mail is stored as a pending_mail row (§5.11.1).
    let app = common::app().await;
    let club_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.insert_account(
        Some(club_id),
        "vorstand@musterdorf.example",
        "s3cure!Enough#2027",
        false,
    )
    .await;
    let data = app.federation.to_request_data();

    // M-05 suspend (CLI path, §5.11.5): exactly one mail to the club
    // address, German text of the `de` locale (§5.11.7), signature.
    clubpub::domain::moderation::suspend_club(&data, "tv-musterdorf", "court order", None)
        .await
        .unwrap();
    let rows = app.pending_mails().await;
    assert_eq!(rows.len(), 1, "exactly one mail per trigger (M-05)");
    assert_eq!(rows[0].kind, "m05");
    assert_eq!(rows[0].to_address, "vorstand@musterdorf.example");
    assert_eq!(
        rows[0].subject,
        "Vereine im Saarland: Ihr Verein wurde gesperrt"
    );
    assert!(rows[0].body.contains("TV Musterdorf 1890 e.V."));
    assert!(rows[0].body.contains("court order"));
    assert!(rows[0].body.contains("admin@vereine.example"));
    assert!(
        rows[0]
            .body
            .ends_with("\n\n– Vereine im Saarland\nhttps://vereine.example"),
        "signature (§5.11.7)"
    );

    // M-06 unsuspend: one more mail, nothing else.
    clubpub::domain::moderation::unsuspend_club(&data, "tv-musterdorf", None)
        .await
        .unwrap();
    let rows = app.pending_mails().await;
    assert_eq!(rows.len(), 2, "one mail per trigger (M-06)");
    assert_eq!(rows[1].kind, "m06");
    assert_eq!(rows[1].to_address, "vorstand@musterdorf.example");
    assert_eq!(
        rows[1].subject,
        "Vereine im Saarland: Ihre Sperre wurde aufgehoben"
    );

    // M-10 delete: one mail to the *last* address (§5.11.7), queued before
    // the account is purged (ADR 0019).
    clubpub::domain::moderation::delete_club(&data, "tv-musterdorf", None)
        .await
        .unwrap();
    let rows = app.pending_mails().await;
    assert_eq!(rows.len(), 3, "one mail per trigger (M-10)");
    assert_eq!(rows[2].kind, "m10");
    assert_eq!(rows[2].to_address, "vorstand@musterdorf.example");
    assert_eq!(
        rows[2].subject,
        "Vereine im Saarland: Ihr Verein wurde gelöscht"
    );
    assert!(rows[2].body.contains("gelöscht"));

    // M-07 password reset request: identical `202` for a known and an
    // unknown address (§5.11.2: never reveal whether an email is
    // registered), but a mail only for the known one (§5.11.7).
    let app = common::app().await;
    let club_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.insert_account(
        Some(club_id),
        "vorstand@musterdorf.example",
        "s3cure!Enough#2027",
        false,
    )
    .await;
    let known = app
        .post_json(
            "/api/v1/auth/password/forgot",
            serde_json::json!({"email": "vorstand@musterdorf.example"}),
        )
        .await;
    assert_eq!(known.status(), StatusCode::ACCEPTED);
    let known_body = common::body_string(known).await;
    let unknown = app
        .post_json(
            "/api/v1/auth/password/forgot",
            serde_json::json!({"email": "nobody@nowhere.example"}),
        )
        .await;
    assert_eq!(unknown.status(), StatusCode::ACCEPTED);
    assert_eq!(
        common::body_string(unknown).await,
        known_body,
        "identical answer for known and unknown addresses (§5.11.2)"
    );
    let rows = app.pending_mails().await;
    assert_eq!(rows.len(), 1, "no mail for an unknown address (§5.11.7)");
    assert_eq!(rows[0].kind, "m07");
    assert_eq!(rows[0].to_address, "vorstand@musterdorf.example");
    assert_eq!(
        rows[0].subject,
        "Vereine im Saarland: Passwort zurücksetzen"
    );
    // The link in the body is built from [web] and works through the API.
    let link = common::TestApp::first_link(&rows[0].body);
    assert!(
        link.starts_with("https://vereine.example/passwort-zuruecksetzen?token="),
        "link from [web] reset_password: {link}"
    );
    let token = common::TestApp::token_of(link);

    // Follow the link: reset the password (§5.10.5).
    let reset = app
        .post_json(
            "/api/v1/auth/password/reset",
            serde_json::json!({"token": token, "password": "s3cure!Enough#2028"}),
        )
        .await;
    assert_eq!(reset.status(), StatusCode::NO_CONTENT);
    // M-08 for the reset, exactly one mail.
    let rows = app.pending_mails().await;
    assert_eq!(rows.len(), 2, "one mail for the reset (M-08)");
    assert_eq!(rows[1].kind, "m08");
    assert_eq!(rows[1].to_address, "vorstand@musterdorf.example");
    assert!(rows[1].body.contains("geändert"));
    // The token is single use (§5.11.2) and the old password no longer
    // works (all sessions revoked, §5.11.2).
    let again = app
        .post_json(
            "/api/v1/auth/password/reset",
            serde_json::json!({"token": token, "password": "s3cure!Enough#2029"}),
        )
        .await;
    assert_eq!(again.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let old_login = app
        .login("vorstand@musterdorf.example", "s3cure!Enough#2027")
        .await;
    assert_eq!(old_login.status(), StatusCode::UNAUTHORIZED);
    let new_login = app
        .login("vorstand@musterdorf.example", "s3cure!Enough#2028")
        .await;
    assert_eq!(new_login.status(), StatusCode::OK);
    let cookie = common::TestApp::session_cookie(&new_login).expect("session cookie");

    // M-08 on the API password change (PUT /me/password), exactly one mail.
    let change = app
        .authed_json(
            axum::http::Method::PUT,
            "/api/v1/me/password",
            &cookie,
            serde_json::json!({"current": "s3cure!Enough#2028", "new": "s3cure!Enough#2029"}),
        )
        .await;
    assert_eq!(change.status(), StatusCode::NO_CONTENT);
    let rows = app.pending_mails().await;
    assert_eq!(rows.len(), 3, "one mail for the change (M-08)");
    assert_eq!(rows[2].kind, "m08");
    assert!(rows[2].body.contains("geändert"));

    // M-01 email change: M-01 to the new address with a working link
    // (§5.10.5); the old address stays until verified.
    let change = app
        .authed_json(
            axum::http::Method::PUT,
            "/api/v1/me/email",
            &cookie,
            serde_json::json!({"email": "Neue@Musterdorf.example", "password": "s3cure!Enough#2029"}),
        )
        .await;
    assert_eq!(change.status(), StatusCode::ACCEPTED);
    let rows = app.pending_mails().await;
    assert_eq!(rows.len(), 4, "one mail for the email change (M-01)");
    assert_eq!(rows[3].kind, "m01");
    assert_eq!(rows[3].to_address, "neue@musterdorf.example", "lowercased");
    assert_eq!(
        rows[3].subject,
        "Vereine im Saarland: Bitte E-Mail-Adresse bestätigen"
    );
    let link = common::TestApp::first_link(&rows[3].body);
    assert!(
        link.starts_with("https://vereine.example/registrieren/bestaetigen?token="),
        "link from [web] verify_email: {link}"
    );
    let verify = app
        .post_json(
            "/api/v1/auth/verify-email",
            serde_json::json!({"token": common::TestApp::token_of(link)}),
        )
        .await;
    assert_eq!(verify.status(), StatusCode::NO_CONTENT);
    // The account now has the new address (the session survives), and M-09
    // went to the old one (§5.11.7).
    let me = app.me_with(&cookie).await;
    assert_eq!(me.status(), StatusCode::OK);
    let me = common::body_json(me).await;
    assert_eq!(me["email"], "neue@musterdorf.example");
    let rows = app.pending_mails().await;
    assert_eq!(rows.len(), 5, "one mail to the old address (M-09)");
    assert_eq!(rows[4].kind, "m09");
    assert_eq!(rows[4].to_address, "vorstand@musterdorf.example");
    assert!(rows[4].body.contains("neue@musterdorf.example"));

    // M-12: an email change to an already registered address sends M-12
    // to that address instead and nothing changes (§5.10.5, §5.11.7) –
    // at most one per address per 24 h.
    app.insert_account(None, "andere@example.de", "s3cure!Enough#2027", false)
        .await;
    let change = app
        .authed_json(
            axum::http::Method::PUT,
            "/api/v1/me/email",
            &cookie,
            serde_json::json!({"email": "andere@example.de", "password": "s3cure!Enough#2029"}),
        )
        .await;
    assert_eq!(change.status(), StatusCode::ACCEPTED);
    let rows = app.pending_mails().await;
    assert_eq!(rows.len(), 6, "one M-12 for the taken address");
    assert_eq!(rows[5].kind, "m12");
    assert_eq!(rows[5].to_address, "andere@example.de");
    let me = app.me_with(&cookie).await;
    assert_eq!(
        common::body_json(me).await["email"],
        "neue@musterdorf.example",
        "nothing changed (§5.10.5)"
    );
    // Second attempt within 24 h: throttled, no second M-12 (§5.11.7) –
    // checked against the database, so it survives a restart (ADR 0019).
    let data = app.federation.to_request_data();
    let p = clubpub::mail::params_of(&data, |p| {
        p.reset_link = "https://vereine.example/passwort-vergessen";
    });
    let m12 = clubpub::mail::render(
        data.config.locale(),
        clubpub::mail::MailId::M12,
        "andere@example.de",
        &p,
    );
    clubpub::mail::queue_m12(&data, &m12).await.unwrap();
    let rows = app.pending_mails().await;
    assert_eq!(rows.len(), 6, "M-12 throttled once per address per 24 h");

    // With a transport, mails are queued as mail_job and sent by the mail
    // worker (§5.11.7, ADR 0019); the recipient is right and the job is
    // `sent`.
    let app = common::app().await;
    let transport = app.use_test_mail_transport();
    let club_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.insert_account(
        Some(club_id),
        "vorstand@musterdorf.example",
        "s3cure!Enough#2027",
        false,
    )
    .await;
    let data = app.federation.to_request_data();
    clubpub::domain::moderation::suspend_club(&data, "tv-musterdorf", "court order", None)
        .await
        .unwrap();
    let jobs = app.mail_jobs().await;
    assert_eq!(jobs.len(), 1, "queued as mail_job with SMTP (§5.11.7)");
    assert_eq!(jobs[0].status, "pending");
    let sent = clubpub::mail::worker::process_due_jobs(&data)
        .await
        .unwrap();
    assert_eq!(sent, 1);
    let sent = transport.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "exactly one mail sent (M-05)");
    assert_eq!(sent[0].kind, clubpub::mail::MailId::M05);
    assert_eq!(sent[0].to, "vorstand@musterdorf.example");
    let jobs = app.mail_jobs().await;
    assert_eq!(jobs[0].status, "sent", "job marked sent (§5.11.7)");
}

/// Builds the RSS document the AC-32 feed server serves: one valid event
/// (category `Termine`, `kalender:startdate` in the future, newest) and
/// `note_count` older notes (category `News`). `prefix` keeps the strong
/// identities distinct per source (§5.15.4: unique per club).
fn ac32_feed_xml(prefix: &str, note_count: usize) -> String {
    let event_date = (chrono::Utc::now() + chrono::Duration::days(30))
        .format("%a, %d %b %Y %H:%M:%S +0000")
        .to_string();
    let note_date = (chrono::Utc::now() + chrono::Duration::days(10))
        .format("%a, %d %b %Y %H:%M:%S +0000")
        .to_string();
    let start = (chrono::Utc::now() + chrono::Duration::days(60))
        .format("%Y-%m-%dT14:00")
        .to_string();
    let mut items = format!(
        "<item><title>Sommerfest 2027</title><link>https://tv.example/termine/fest</link>\
         <guid isPermaLink=\"false\">{prefix}-fest-2027</guid><pubDate>{event_date}</pubDate>\
         <category>Termine</category><description>Kaffee und Kuchen</description>\
         <kalender:startdate>{start}</kalender:startdate>\
         <kalender:location>Turnhalle</kalender:location></item>"
    );
    for i in 1..=note_count {
        items.push_str(&format!(
            "<item><title>News {i}</title><link>https://tv.example/news/{i}</link>\
             <guid isPermaLink=\"false\">{prefix}-news-{i}</guid><pubDate>{note_date}</pubDate>\
             <category>News</category><description>Text {i}</description></item>"
        ));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
         <rss version=\"2.0\" xmlns:kalender=\"http://purl.org/rss/1.0/modules/event/\">\
         <channel><title>TV Musterdorf</title><link>https://tv.example/</link>\
         <description>News</description>{items}</channel></rss>"
    )
}

/// The mapping AC-32 uses: event start/location from the `kalender`
/// namespace, exact category rules.
fn ac32_mapping() -> serde_json::Value {
    serde_json::json!({
        "version": 1,
        "event": {
            "start": [{"namespace": "http://purl.org/rss/1.0/modules/event/", "name": "startdate"}],
            "location_name": [{"namespace": "http://purl.org/rss/1.0/modules/event/", "name": "location"}]
        },
        "categories": {"event": ["Termine"], "note": ["News"]}
    })
}

/// Starts a local feed server (debug mode allows `http://127.0.0.1`).
/// `/feed/{prefix}` serves a feed whose item identities carry the prefix.
async fn start_feed_server(note_count: usize) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let router = axum::Router::new().route(
        "/feed/:prefix",
        axum::routing::get(
            move |axum::extract::Path(prefix): axum::extract::Path<String>| {
                let xml = ac32_feed_xml(&prefix, note_count);
                async move {
                    axum::response::Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "application/rss+xml")
                        .body(Body::from(xml))
                        .unwrap()
                }
            },
        ),
    );
    let handle = tokio::spawn(async move {
        axum::serve(listener, router).await.ok();
    });
    (format!("http://127.0.0.1:{port}"), handle)
}

/// Clears the in-memory preview rate limit between previews of one source.
fn clear_preview_limits(app: &common::TestApp) {
    app.state.feed_preview_times.lock().unwrap().clear();
}

/// One preview request (the in-memory rate limit is cleared first).
async fn ac32_preview(
    app: &common::TestApp,
    cookie: &str,
    source: &str,
    body: serde_json::Value,
) -> axum::response::Response {
    clear_preview_limits(app);
    app.authed_json(
        axum::http::Method::POST,
        &format!("/api/v1/me/feed-sources/{source}/preview"),
        cookie,
        body,
    )
    .await
}

/// Logs in a fresh club account and returns (club id, session cookie).
async fn ac32_login(app: &common::TestApp, slug: &str, email: &str) -> (i64, String) {
    let club_id = app.insert_club(slug, "TV Musterdorf", "active").await;
    app.insert_account(Some(club_id), email, "s3cure!Enough#2027", false)
        .await;
    let login = app.login(email, "s3cure!Enough#2027").await;
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = common::TestApp::session_cookie(&login).expect("session cookie");
    (club_id, cookie)
}

/// AC-32: A club creates a pending source, previews at most 25 items,
/// classifies and corrects persistent drafts, then activates with each
/// baseline policy; another club gets 404, CSRF rules apply and OpenAPI
/// lists exactly the implemented routes.
///
/// Spec: §5.8 AC-32, §5.15.3, §5.15.6
#[tokio::test]
async fn ac32_feed_source_preview_review_and_activation_api() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = common::debug_config(dir.path());
    config.feeds.enabled = true;
    config.feeds.max_sources_per_club = 10;
    let app = common::app_with_config(config).await;
    let (feed_base, _server) = start_feed_server(29).await;
    let feed_url = format!("{feed_base}/feed/skip");
    let (_, cookie_a) = ac32_login(&app, "tv-musterdorf", "a@musterdorf.example").await;
    let (_, cookie_b) = ac32_login(&app, "club-b", "b@musterdorf.example").await;

    // --- feature disabled: every feed route answers 404 (CSRF-valid request)
    let disabled = common::debug_app().await;
    let (_, cookie_d) = ac32_login(&disabled, "tv-musterdorf", "a@musterdorf.example").await;
    let r = disabled
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/feed-sources",
            &cookie_d,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "feeds disabled → 404");
    let r = disabled.get("/api/v1/openapi.json").await;
    let doc = common::body_json(r).await;
    assert!(
        doc["paths"]
            .as_object()
            .unwrap()
            .keys()
            .all(|p| !p.contains("feed")),
        "disabled instance omits the feed routes from OpenAPI"
    );

    // --- CSRF: a state-changing request without Origin/Content-Type → 403
    let r = app
        .request(
            Request::post("/api/v1/me/feed-sources")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "CSRF rules apply");

    // --- instance reports the feeds capability (§5.10.3)
    let r = app.get("/api/v1/instance").await;
    let instance = common::body_json(r).await;
    assert_eq!(instance["feeds"]["enabled"], true);
    assert_eq!(instance["feeds"]["max_sources_per_club"], 10);

    // --- create: validation errors
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/feed-sources",
            &cookie_a,
            serde_json::json!({
                "url": "http://user:pass@example.org/feed",
                "default_kind": "review",
                "publish_policy": "review",
                "mapping": ac32_mapping(),
                "terms_version": "t1"
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = common::body_json(r).await;
    assert_eq!(body["fields"]["url"], "invalid_feed_url");
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/feed-sources",
            &cookie_a,
            serde_json::json!({
                "url": feed_url,
                "default_kind": "review",
                "publish_policy": "review",
                "mapping": ac32_mapping(),
                "ai_assistance": true,
                "terms_version": "t1"
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = common::body_json(r).await;
    assert_eq!(body["fields"]["ai_assistance"], "ai_not_enabled");

    // --- create a pending source; it does not fetch
    let create = |url: &str| {
        serde_json::json!({
            "url": url,
            "default_kind": "review",
            "publish_policy": "review",
            "mapping": ac32_mapping(),
            "poll_interval_seconds": 900,
            "terms_version": "t1"
        })
    };
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/feed-sources",
            &cookie_a,
            create(&feed_url),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let source = common::body_json(r).await;
    assert_eq!(source["status"], "pending");
    assert!(source.get("etag").is_none(), "no cache validators returned");
    assert!(source.get("url_hash").is_none(), "no url_hash returned");
    let source_skip = source["id"].as_str().unwrap().to_owned();

    // --- isolation: another club gets 404
    let r = app
        .authed_get(&format!("/api/v1/me/feed-sources/{source_skip}"), &cookie_b)
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &format!("/api/v1/me/feed-sources/{source_skip}"),
            &cookie_b,
            serde_json::json!({"poll_interval_seconds": 600}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    // --- preview: at most max_preview_items (25), limit bounds, rate limit
    let r = ac32_preview(
        &app,
        &cookie_a,
        &source_skip,
        serde_json::json!({"limit": 25}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    let items = common::body_json(r).await;
    assert_eq!(
        items.as_array().unwrap().len(),
        25,
        "previews at most max_preview_items"
    );
    let r = ac32_preview(
        &app,
        &cookie_a,
        &source_skip,
        serde_json::json!({"limit": 26}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    // rate limit: two previews within 10 s → 429 with Retry-After
    clear_preview_limits(&app);
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/me/feed-sources/{source_skip}/preview"),
            &cookie_a,
            serde_json::json!({"limit": 5}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/me/feed-sources/{source_skip}/preview"),
            &cookie_a,
            serde_json::json!({"limit": 5}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers().get(header::RETRY_AFTER).is_some());

    // --- drafts persist and are listed
    let r = app
        .authed_get("/api/v1/me/feed-items?per_page=100", &cookie_a)
        .await;
    let page = common::body_json(r).await;
    assert_eq!(page["total"], 25, "drafts persist (§5.15.3)");
    let r = app
        .authed_get(
            &format!("/api/v1/me/feed-items?source_id={source_skip}&status=pending&per_page=100"),
            &cookie_b,
        )
        .await;
    assert_eq!(common::body_json(r).await["total"], 0, "isolation on items");

    // --- activate with `skip`: the baseline is ignored
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/me/feed-sources/{source_skip}/activate"),
            &cookie_a,
            serde_json::json!({"existing": "skip"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(common::body_json(r).await["status"], "active");
    let r = app
        .authed_get(
            &format!("/api/v1/me/feed-items?source_id={source_skip}&status=ignored&per_page=100"),
            &cookie_a,
        )
        .await;
    assert_eq!(common::body_json(r).await["total"], 25, "baseline ignored");
    // activating an active source → 409
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/me/feed-sources/{source_skip}/activate"),
            &cookie_a,
            serde_json::json!({"existing": "review"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);

    // --- second source: activate with `review` leaves the drafts pending
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/feed-sources",
            &cookie_a,
            create(&format!("{feed_base}/feed/review")),
        )
        .await;
    let source_review = common::body_json(r).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = ac32_preview(
        &app,
        &cookie_a,
        &source_review,
        serde_json::json!({"limit": 5}),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/me/feed-sources/{source_review}/activate"),
            &cookie_a,
            serde_json::json!({"existing": "review"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = app
        .authed_get(
            &format!("/api/v1/me/feed-items?source_id={source_review}&status=pending&per_page=100"),
            &cookie_a,
        )
        .await;
    assert_eq!(
        common::body_json(r).await["total"],
        5,
        "review keeps pending"
    );

    // --- third source: correct a draft, approve, activate `publish_approved`
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/feed-sources",
            &cookie_a,
            create(&format!("{feed_base}/feed/pub")),
        )
        .await;
    let source_pub = common::body_json(r).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = ac32_preview(
        &app,
        &cookie_a,
        &source_pub,
        serde_json::json!({"limit": 5}),
    )
    .await;
    let items = common::body_json(r).await;
    let event_item = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["suggested_kind"] == "event")
        .expect("the event item")
        .clone();
    let item_id = event_item["id"].as_str().unwrap().to_owned();
    // stale content_hash → 422
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &format!("/api/v1/me/feed-items/{item_id}"),
            &cookie_a,
            serde_json::json!({"decision": "approved", "content_hash": "stale"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        common::body_json(r).await["fields"]["content_hash"],
        "stale_draft"
    );
    // the owner corrects the draft: classification_source becomes manual
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &format!("/api/v1/me/feed-items/{item_id}"),
            &cookie_a,
            serde_json::json!({
                "decision": "pending",
                "event": {
                    "name": "Sommerfest 2027",
                    "description": "Korrigiert",
                    "all_day": false,
                    "start_local": event_item["event"]["start_local"].as_str().unwrap(),
                    "timezone": "Europe/Berlin",
                    "location_name": "Festplatz"
                }
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let corrected = common::body_json(r).await;
    assert_eq!(corrected["classification_source"], "manual");
    assert_eq!(corrected["event"]["description"], "Korrigiert");
    // approve with the current hash
    let hash = corrected["content_hash"].as_str().unwrap().to_owned();
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &format!("/api/v1/me/feed-items/{item_id}"),
            &cookie_a,
            serde_json::json!({"decision": "approved", "content_hash": hash}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(common::body_json(r).await["status"], "approved");
    // activate with publish_approved publishes the approved item
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/me/feed-sources/{source_pub}/activate"),
            &cookie_a,
            serde_json::json!({"existing": "publish_approved"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let (events,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM event")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(events, 1, "publish_approved published the approved item");
    let r = app
        .authed_get(&format!("/api/v1/me/feed-items/{item_id}"), &cookie_a)
        .await;
    let published = common::body_json(r).await;
    assert_eq!(published["status"], "published");
    assert!(published["object_uuid"].is_string());

    // --- fourth source: manual publish endpoint (201 create, 409 repeat)
    let r = app
        .authed_json(
            axum::http::Method::POST,
            "/api/v1/me/feed-sources",
            &cookie_a,
            create(&format!("{feed_base}/feed/manual")),
        )
        .await;
    let source_manual = common::body_json(r).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = ac32_preview(
        &app,
        &cookie_a,
        &source_manual,
        serde_json::json!({"limit": 5}),
    )
    .await;
    let items = common::body_json(r).await;
    let event_item = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["suggested_kind"] == "event")
        .expect("the event item")
        .clone();
    let item_id = event_item["id"].as_str().unwrap().to_owned();
    // publish without approval → 409
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/me/feed-items/{item_id}/publish"),
            &cookie_a,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    // approving an incomplete draft → 422 with the field codes
    let note_item = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["suggested_kind"] == "note")
        .expect("a note item")
        .clone();
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &format!(
                "/api/v1/me/feed-items/{}",
                note_item["id"].as_str().unwrap()
            ),
            &cookie_a,
            serde_json::json!({"decision": "approved", "reviewed_kind": "event"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        common::body_json(r).await["fields"]["draft"],
        "incomplete_draft"
    );
    // approve the event item and publish it manually → 201, repeat → 409
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &format!("/api/v1/me/feed-items/{item_id}"),
            &cookie_a,
            serde_json::json!({"decision": "approved"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/me/feed-items/{item_id}/publish"),
            &cookie_a,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/me/feed-items/{item_id}/publish"),
            &cookie_a,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT, "already published");

    // --- source limit: more than max_sources_per_club → 409
    for i in 0..10 {
        let r = app
            .authed_json(
                axum::http::Method::POST,
                "/api/v1/me/feed-sources",
                &cookie_a,
                create(&format!("{feed_base}/feed/extra{i}")),
            )
            .await;
        if i < 6 {
            assert_eq!(r.status(), StatusCode::CREATED, "source {i}");
        } else {
            assert_eq!(r.status(), StatusCode::CONFLICT, "source limit");
            break;
        }
    }

    // --- OpenAPI lists exactly the implemented feed routes (enabled instance)
    let r = app.get("/api/v1/openapi.json").await;
    let doc = common::body_json(r).await;
    let paths = doc["paths"].as_object().unwrap();
    for path in [
        "/api/v1/me/feed-sources",
        "/api/v1/me/feed-sources/{id}",
        "/api/v1/me/feed-sources/{id}/preview",
        "/api/v1/me/feed-sources/{id}/activate",
        "/api/v1/me/feed-sources/{id}/poll",
        "/api/v1/me/feed-items",
        "/api/v1/me/feed-items/{id}",
        "/api/v1/me/feed-items/{id}/publish",
    ] {
        assert!(paths.contains_key(path), "OpenAPI lists {path}");
        for method in ["get", "post", "patch", "delete"] {
            if paths[path].get(method).is_some() {
                let r = app
                    .request(
                        Request::builder()
                            .method(
                                axum::http::Method::from_bytes(method.to_uppercase().as_bytes())
                                    .unwrap(),
                            )
                            .uri(path)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await;
                assert_ne!(
                    r.status(),
                    StatusCode::NOT_FOUND,
                    "{method} {path} is documented and routed"
                );
            }
        }
    }
}

/// Shared state of the mutable local feed server of AC-33/34/36.
#[derive(Clone, Default)]
struct MutableFeed {
    inner: std::sync::Arc<std::sync::Mutex<MutableFeedInner>>,
}

#[derive(Default)]
struct MutableFeedInner {
    body: String,
    content_type: Option<String>,
    etag: Option<String>,
    status: Option<StatusCode>,
    retry_after: Option<u64>,
    honor_validators: bool,
    delay: std::time::Duration,
    requests: usize,
    not_modified: usize,
    current: usize,
    max_concurrent: usize,
}

impl MutableFeed {
    fn set(&self, f: impl FnOnce(&mut MutableFeedInner)) {
        f(&mut self.inner.lock().unwrap());
    }

    /// (requests, 304 responses, max observed concurrency)
    fn snapshot(&self) -> (usize, usize, usize) {
        let inner = self.inner.lock().unwrap();
        (inner.requests, inner.not_modified, inner.max_concurrent)
    }
}

/// Starts a local feed server whose answer the test changes between polls
/// (debug mode allows `http://127.0.0.1`). `/feed` answers the configured
/// status and body; with `honor_validators` a matching `If-None-Match` gets
/// a `304`.
async fn start_mutable_feed_server() -> (String, MutableFeed, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let feed = MutableFeed::default();
    let state = feed.clone();
    let router = axum::Router::new().route(
        "/feed",
        axum::routing::get(move |headers: axum::http::HeaderMap| {
            let feed = state.clone();
            async move {
                let (status, retry_after, etag, honor, body, content_type, delay) = {
                    let mut inner = feed.inner.lock().unwrap();
                    inner.requests += 1;
                    inner.current += 1;
                    inner.max_concurrent = inner.max_concurrent.max(inner.current);
                    (
                        inner.status.unwrap_or(StatusCode::OK),
                        inner.retry_after,
                        inner.etag.clone(),
                        inner.honor_validators,
                        inner.body.clone(),
                        inner.content_type.clone(),
                        inner.delay,
                    )
                };
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                feed.inner.lock().unwrap().current -= 1;
                let not_modified = honor
                    && match (etag.as_deref(), headers.get(header::IF_NONE_MATCH)) {
                        (Some(etag), Some(value)) => value.to_str().ok() == Some(etag),
                        _ => false,
                    };
                if not_modified {
                    feed.inner.lock().unwrap().not_modified += 1;
                    return axum::response::IntoResponse::into_response(StatusCode::NOT_MODIFIED);
                }
                let mut builder = axum::response::Response::builder().status(status).header(
                    header::CONTENT_TYPE,
                    content_type.unwrap_or_else(|| "application/rss+xml".to_owned()),
                );
                if let Some(etag) = etag {
                    builder = builder.header(header::ETAG, etag);
                }
                if let Some(retry_after) = retry_after {
                    builder = builder.header(header::RETRY_AFTER, retry_after.to_string());
                }
                builder.body(Body::from(body)).unwrap()
            }
        }),
    );
    let handle = tokio::spawn(async move {
        axum::serve(listener, router).await.ok();
    });
    (format!("http://127.0.0.1:{port}"), feed, handle)
}

/// An active source of the club on `url` with one poll job due now.
async fn feed_source_due(
    app: &common::TestApp,
    club_id: i64,
    url: &str,
    policy: &str,
    mapping: &str,
) -> clubpub::db::feed_import::FeedSource {
    let db = &app.state.db;
    let src = clubpub::db::feed_import::insert_source(
        db,
        club_id,
        &clubpub::db::feed_import::SourceConfig {
            url,
            default_kind: "review",
            publish_policy: policy,
            mapping_json: mapping,
            mapping_version: 1,
            poll_interval_seconds: 900,
            ai_assistance: false,
            ai_notice_version: None,
            terms_version: "t1",
        },
        10,
    )
    .await
    .unwrap()
    .unwrap();
    let mut conn = db.acquire().await.unwrap();
    clubpub::db::feed_import::activate_source(&mut conn, club_id, &src.id, "2026-01-01T00:00:00Z")
        .await
        .unwrap();
    drop(conn);
    pull_feed_job(app, &src.id).await;
    clubpub::db::feed_import::get_source(db, club_id, &src.id)
        .await
        .unwrap()
        .unwrap()
}

/// Pulls the source's pending job forward to now (or creates one).
async fn pull_feed_job(app: &common::TestApp, source_id: &str) {
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    clubpub::db::feed_import::pull_poll_job_forward(&app.state.db, source_id, &now)
        .await
        .unwrap();
}

/// Pulls the source's job forward and runs one worker pass.
async fn run_feed_due(app: &common::TestApp, data: &clubpub::federation::FedData, source_id: &str) {
    pull_feed_job(app, source_id).await;
    clubpub::feed_import::process_due_polls(data).await.unwrap();
}

/// Rows of a table (test-only dynamic SQL).
async fn count_rows(db: &sqlx::SqlitePool, table: &str) -> i64 {
    let sql = format!("SELECT COUNT(*) FROM {table}");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(db)
        .await
        .unwrap()
}

/// The pending poll job of a source.
async fn pending_job(
    db: &sqlx::SqlitePool,
    source_id: &str,
) -> clubpub::db::feed_import::FeedPollJob {
    sqlx::query_as("SELECT * FROM feed_poll_job WHERE source_id = ? AND status = 'pending'")
        .bind(source_id)
        .fetch_one(db)
        .await
        .unwrap()
}

/// Seconds until an RFC 3339 UTC timestamp (storage convention §5.3).
fn seconds_until(ts: &str) -> i64 {
    let at = chrono::NaiveDateTime::parse_from_str(ts, "%Y-%m-%dT%H:%M:%SZ")
        .unwrap()
        .and_utc();
    (at - chrono::Utc::now()).num_seconds()
}

/// AC-33: Unattended polling is restart-safe, conditional and idempotent across sources.
///
/// Spec: §5.8 AC-33, §5.15.4–§5.15.5
#[tokio::test]
async fn ac33_unattended_feed_polling_is_durable_and_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = common::debug_config(dir.path());
    config.feeds.enabled = true;
    config.feeds.max_sources_per_club = 10;
    let app = common::app_with_config(config).await;
    let (base, feed, _server) = start_mutable_feed_server().await;
    let url = format!("{base}/feed");
    let initial = ac32_feed_xml("shared", 1);
    feed.set(|s| {
        s.body = initial.clone();
        s.etag = Some("\"v1\"".to_owned());
        s.honor_validators = true;
    });
    let data = app.federation.to_request_data();
    let (club_id, _cookie) = ac32_login(&app, "tv-musterdorf", "a@musterdorf.example").await;
    let db = &app.state.db;
    // A follower, so publication writes delivery jobs (§5.6).
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, shared_inbox, follow_activity_id)
         VALUES (?, 'https://remote.example/users/alice', 'https://remote.example/inbox', NULL, 'f1')",
    )
    .bind(club_id)
    .execute(db)
    .await
    .unwrap();
    let mapping = ac32_mapping().to_string();

    // Two automatic sources on the same feed URL: the strong identities
    // (guids) collide across the sources (§5.15.4).
    let src_a = feed_source_due(&app, club_id, &url, "automatic", &mapping).await;
    let src_b = feed_source_due(&app, club_id, &url, "automatic", &mapping).await;

    // --- the worker publishes without any session (unattended poll)
    let polled = clubpub::feed_import::process_due_polls(&data)
        .await
        .unwrap();
    assert!(polled >= 1, "the due jobs were claimed");
    assert_eq!(count_rows(db, "event").await, 1, "exactly one event");
    assert_eq!(count_rows(db, "note").await, 1, "exactly one note");
    assert_eq!(
        count_rows(db, "feed_item").await,
        2,
        "the second source writes no duplicate draft"
    );
    let jobs_after_create = count_rows(db, "delivery_job").await;
    assert!(jobs_after_create >= 1, "Create activities were federated");
    // The source that won the race owns the drafts; only its polls update them.
    let (winner,): (String,) = sqlx::query_as("SELECT source_id FROM feed_item LIMIT 1")
        .fetch_one(db)
        .await
        .unwrap();
    assert!(winner == src_a.id || winner == src_b.id);

    // --- a repeated poll is conditional and a no-op (304, idempotent)
    let (requests_before, not_modified_before, _) = feed.snapshot();
    run_feed_due(&app, &data, &winner).await;
    let (requests_after, not_modified_after, _) = feed.snapshot();
    assert_eq!(
        requests_after,
        requests_before + 1,
        "one conditional request"
    );
    assert_eq!(
        not_modified_after,
        not_modified_before + 1,
        "the stored validator produced a 304"
    );
    assert_eq!(count_rows(db, "event").await, 1);
    assert_eq!(count_rows(db, "note").await, 1);
    assert_eq!(
        count_rows(db, "delivery_job").await,
        jobs_after_create,
        "a 304 federates nothing"
    );
    let events: Vec<clubpub::db::models::Event> = sqlx::query_as("SELECT * FROM event")
        .fetch_all(db)
        .await
        .unwrap();
    assert_eq!(events[0].sequence, 0, "no update on a 304");

    // --- crash simulation: a claimed job whose worker dies; the next run
    // recovers the expired claim (§5.15.4)
    pull_feed_job(&app, &winner).await;
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let jobs = clubpub::db::feed_import::list_due_poll_jobs(db, &now, 10)
        .await
        .unwrap();
    let job = jobs
        .iter()
        .find(|j| j.source_id == winner)
        .expect("due job of the winning source");
    let claimed_until = (chrono::Utc::now()
        + chrono::Duration::from_std(clubpub::feed_import::CLAIM_WINDOW).unwrap())
    .format("%Y-%m-%dT%H:%M:%SZ")
    .to_string();
    let claimed = clubpub::db::feed_import::claim_poll_job(db, job.id, &now, &claimed_until)
        .await
        .unwrap()
        .expect("claim");
    assert_eq!(claimed.attempts, job.attempts + 1);
    // The worker crashes; the claim expires without finishing the job.
    sqlx::query("UPDATE feed_poll_job SET claimed_until = '2000-01-01T00:00:00Z' WHERE id = ?")
        .bind(job.id)
        .execute(db)
        .await
        .unwrap();
    clubpub::feed_import::process_due_polls(&data)
        .await
        .unwrap();
    let (status,): (String,) = sqlx::query_as("SELECT status FROM feed_poll_job WHERE id = ?")
        .bind(job.id)
        .fetch_one(db)
        .await
        .unwrap();
    assert_eq!(
        status, "done",
        "the expired claim was recovered and finished"
    );
    assert_eq!(
        count_rows(db, "event").await,
        1,
        "no duplicate after recovery"
    );
    assert_eq!(
        count_rows(db, "delivery_job").await,
        jobs_after_create,
        "the recovered poll federates nothing new"
    );

    // --- after a restart (a new app on the same database) a changed feed
    // updates the existing objects exactly once
    let mut config2 = common::debug_config(dir.path());
    config2.feeds.enabled = true;
    config2.feeds.max_sources_per_club = 10;
    let app2 = common::app_with_config(config2).await;
    let data2 = app2.federation.to_request_data();
    let db2 = &app2.state.db;
    feed.set(|s| {
        s.body = initial.replace("Kaffee und Kuchen", "Kaffee, Kuchen und Musik");
        s.etag = Some("\"v2\"".to_owned());
    });
    run_feed_due(&app2, &data2, &winner).await;
    let events: Vec<clubpub::db::models::Event> = sqlx::query_as("SELECT * FROM event")
        .fetch_all(db2)
        .await
        .unwrap();
    assert_eq!(events.len(), 1, "never a second object");
    assert_eq!(events[0].sequence, 1, "exactly one update (§5.11.3)");
    assert_eq!(events[0].content, "Kaffee, Kuchen und Musik");
    assert_eq!(count_rows(db2, "note").await, 1);
    assert!(
        events[0].federate_after.is_some(),
        "the update is queued for federation (coalesced, §5.11.3)"
    );
}

/// AC-34: Feed changes update explicitly; feed-window disappearance never deletes content.
///
/// Spec: §5.8 AC-34, §5.15.4–§5.15.5
#[tokio::test]
async fn ac34_feed_updates_and_disappearance_follow_explicit_lifecycle() {
    /// A feed with fixed identities; every input is chosen by the test so
    /// that two versions differ only where intended.
    fn feed_xml(
        event_date: &str,
        start: &str,
        note_text: &str,
        event_category: &str,
        with_note: bool,
        prefix: &str,
    ) -> String {
        let mut items = format!(
            "<item><title>Sommerfest 2027</title><link>https://tv.example/termine/fest</link>\
             <guid isPermaLink=\"false\">{prefix}-fest-2027</guid><pubDate>{event_date}</pubDate>\
             <category>{event_category}</category><description>Kaffee und Kuchen</description>\
             <kalender:startdate>{start}</kalender:startdate>\
             <kalender:location>Turnhalle</kalender:location></item>"
        );
        if with_note {
            items.push_str(&format!(
                "<item><title>News 1</title><link>https://tv.example/news/1</link>\
                 <guid isPermaLink=\"false\">{prefix}-news-1</guid><pubDate>{event_date}</pubDate>\
                 <category>News</category><description>{note_text}</description></item>"
            ));
        }
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
             <rss version=\"2.0\" xmlns:kalender=\"http://purl.org/rss/1.0/modules/event/\">\
             <channel><title>TV Musterdorf</title><link>https://tv.example/</link>\
             <description>News</description>{items}</channel></rss>"
        )
    }

    let dir = tempfile::tempdir().unwrap();
    let mut config = common::debug_config(dir.path());
    config.feeds.enabled = true;
    config.feeds.max_sources_per_club = 10;
    let app = common::app_with_config(config).await;
    let (base, feed, _server) = start_mutable_feed_server().await;
    let url = format!("{base}/feed");
    let data = app.federation.to_request_data();
    let (club_id, cookie) = ac32_login(&app, "tv-musterdorf", "a@musterdorf.example").await;
    let db = &app.state.db;
    // A follower, so publication writes delivery jobs (§5.6).
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, shared_inbox, follow_activity_id)
         VALUES (?, 'https://remote.example/users/alice', 'https://remote.example/inbox', NULL, 'f1')",
    )
    .bind(club_id)
    .execute(db)
    .await
    .unwrap();
    let mapping = ac32_mapping().to_string();

    let event_date = (chrono::Utc::now() + chrono::Duration::days(30))
        .format("%a, %d %b %Y %H:%M:%S +0000")
        .to_string();
    let start60 = (chrono::Utc::now() + chrono::Duration::days(60))
        .format("%Y-%m-%dT14:00")
        .to_string();
    let start70 = (chrono::Utc::now() + chrono::Duration::days(70))
        .format("%Y-%m-%dT14:00")
        .to_string();
    let v1 = feed_xml(&event_date, &start60, "Text 1", "Termine", true, "c34");
    let v2 = feed_xml(&event_date, &start70, "Text 2", "Termine", true, "c34");
    // v3: only the note disappeared from the feed window; the event item is
    // byte-identical to v2.
    let v3 = feed_xml(&event_date, &start70, "Text 2", "Termine", false, "c34");
    // v4: the event item changed its category to News (kind change).
    let v4 = feed_xml(&event_date, &start70, "Text 2", "News", true, "c34");

    let src = feed_source_due(&app, club_id, &url, "automatic", &mapping).await;
    feed.set(|s| {
        s.body = v1.clone();
        s.etag = Some("\"v1\"".to_owned());
    });

    // --- initial poll: one event and one note
    clubpub::feed_import::process_due_polls(&data)
        .await
        .unwrap();
    assert_eq!(count_rows(db, "event").await, 1);
    assert_eq!(count_rows(db, "note").await, 1);
    let events: Vec<clubpub::db::models::Event> = sqlx::query_as("SELECT * FROM event")
        .fetch_all(db)
        .await
        .unwrap();
    let notes: Vec<clubpub::db::models::Note> = sqlx::query_as("SELECT * FROM note")
        .fetch_all(db)
        .await
        .unwrap();
    let event_uuid = events[0].uuid.clone();
    let note_uuid = notes[0].uuid.clone();
    assert_eq!(events[0].sequence, 0);
    assert_eq!(notes[0].sequence, 0);
    let jobs_after_create = count_rows(db, "delivery_job").await;

    // --- a changed event and a changed note update in place, once
    feed.set(|s| {
        s.body = v2.clone();
        s.etag = Some("\"v2\"".to_owned());
    });
    run_feed_due(&app, &data, &src.id).await;
    let events: Vec<clubpub::db::models::Event> = sqlx::query_as("SELECT * FROM event")
        .fetch_all(db)
        .await
        .unwrap();
    let notes: Vec<clubpub::db::models::Note> = sqlx::query_as("SELECT * FROM note")
        .fetch_all(db)
        .await
        .unwrap();
    assert_eq!(events.len(), 1, "never a second event");
    assert_eq!(events[0].uuid, event_uuid, "the event UUID is kept");
    assert_eq!(events[0].sequence, 1, "one update federates once (§5.11.3)");
    assert_eq!(notes.len(), 1, "never a second note");
    assert_eq!(notes[0].uuid, note_uuid, "the note UUID is kept");
    assert_eq!(notes[0].sequence, 1);
    assert!(notes[0].content.contains("Text 2"));
    assert!(
        events[0].federate_after.is_some(),
        "the event update is queued for federation (coalesced, §5.11.3)"
    );
    assert!(
        notes[0].federate_after.is_some(),
        "the note update is queued for federation"
    );

    // --- a repeated poll with unchanged content is a no-op
    feed.set(|s| {
        s.body = v2.clone();
        s.honor_validators = false; // force a 200 with the same body
    });
    run_feed_due(&app, &data, &src.id).await;
    assert_eq!(
        count_rows(db, "delivery_job").await,
        jobs_after_create,
        "no second federation for unchanged content"
    );
    let events: Vec<clubpub::db::models::Event> = sqlx::query_as("SELECT * FROM event")
        .fetch_all(db)
        .await
        .unwrap();
    assert_eq!(events[0].sequence, 1, "no further update");

    // --- feed-window disappearance never deletes or cancels anything
    feed.set(|s| {
        s.body = v3.clone();
        s.etag = Some("\"v3\"".to_owned());
    });
    run_feed_due(&app, &data, &src.id).await;
    assert_eq!(
        count_rows(db, "note").await,
        1,
        "disappearance deletes nothing"
    );
    let notes: Vec<clubpub::db::models::Note> = sqlx::query_as("SELECT * FROM note")
        .fetch_all(db)
        .await
        .unwrap();
    assert_eq!(notes[0].uuid, note_uuid);
    assert_eq!(notes[0].sequence, 1, "the published note is untouched");
    let (status,): (String,) =
        sqlx::query_as("SELECT status FROM feed_item WHERE external_id = 'c34-news-1'")
            .fetch_one(db)
            .await
            .unwrap();
    assert_eq!(status, "published", "the disappeared item stays published");
    let events: Vec<clubpub::db::models::Event> = sqlx::query_as("SELECT * FROM event")
        .fetch_all(db)
        .await
        .unwrap();
    assert_eq!(events[0].sequence, 1, "the event is untouched too");

    // --- a kind change needs review: no second object, the published event
    // stays untouched, the item returns to pending
    feed.set(|s| {
        s.body = v4.clone();
        s.etag = Some("\"v4\"".to_owned());
    });
    run_feed_due(&app, &data, &src.id).await;
    assert_eq!(count_rows(db, "event").await, 1);
    assert_eq!(
        count_rows(db, "note").await,
        1,
        "a kind change never creates a second object"
    );
    let events: Vec<clubpub::db::models::Event> = sqlx::query_as("SELECT * FROM event")
        .fetch_all(db)
        .await
        .unwrap();
    assert_eq!(events[0].uuid, event_uuid);
    assert_eq!(events[0].sequence, 1, "the published event is untouched");
    let (status,): (String,) =
        sqlx::query_as("SELECT status FROM feed_item WHERE external_id = 'c34-fest-2027'")
            .fetch_one(db)
            .await
            .unwrap();
    assert_eq!(status, "pending", "a kind change goes back to review");

    // --- a review-policy source: an unapproved change leaves the published
    // version untouched
    let src_r = feed_source_due(&app, club_id, &url, "review", &mapping).await;
    let r1 = feed_xml(&event_date, &start60, "R Text", "Termine", false, "r");
    let r2 = feed_xml(&event_date, &start70, "R Text", "Termine", false, "r");
    feed.set(|s| {
        s.body = r1.clone();
        s.etag = Some("\"r1\"".to_owned());
    });
    run_feed_due(&app, &data, &src_r.id).await;
    assert_eq!(
        count_rows(db, "event").await,
        1,
        "a review source never auto-publishes"
    );
    let (item_id,): (String,) =
        sqlx::query_as("SELECT id FROM feed_item WHERE external_id = 'r-fest-2027'")
            .fetch_one(db)
            .await
            .unwrap();
    // Approve and publish through the API (the same publisher as the worker).
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &format!("/api/v1/me/feed-items/{item_id}"),
            &cookie,
            serde_json::json!({"decision": "approved"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/me/feed-items/{item_id}/publish"),
            &cookie,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(count_rows(db, "event").await, 2);
    let (r_uuid,): (String,) = sqlx::query_as("SELECT object_uuid FROM feed_item WHERE id = ?")
        .bind(&item_id)
        .fetch_one(db)
        .await
        .unwrap();

    // The feed changes; the item returns to review and the published event
    // keeps its old version until the owner decides.
    feed.set(|s| {
        s.body = r2.clone();
        s.etag = Some("\"r2\"".to_owned());
    });
    run_feed_due(&app, &data, &src_r.id).await;
    let (status,): (String,) = sqlx::query_as("SELECT status FROM feed_item WHERE id = ?")
        .bind(&item_id)
        .fetch_one(db)
        .await
        .unwrap();
    assert_eq!(status, "pending", "an unapproved change returns to review");
    let events: Vec<clubpub::db::models::Event> = sqlx::query_as("SELECT * FROM event")
        .fetch_all(db)
        .await
        .unwrap();
    let published = events
        .iter()
        .find(|e| e.uuid == r_uuid)
        .expect("the published event");
    assert_eq!(
        published.sequence, 0,
        "the published version is untouched by the unapproved change"
    );
}

/// AC-35: Mixed, conflicting, incomplete, overlong, past-event and
/// AI-assisted drafts never auto-publish; exact defaults/rules publish only
/// valid deterministic items, and manual approval/publish uses the same
/// validation and transaction as the worker.
///
/// Spec: §5.8 AC-35, §5.15.3
#[tokio::test]
async fn ac35_feed_classification_fails_closed_to_review() {
    use clubpub::feed_import::{
        classify, import_item, AutoBlocker, ClassifyContext, DefaultKind, IdentityKind, ImportMode,
        NormalizedItem, PublishOutcome,
    };

    let dir = tempfile::tempdir().unwrap();
    let mut config = common::base_config(dir.path());
    config.feeds.enabled = true;
    let app = common::app_with_config(config).await;
    let data = app.federation.to_request_data();
    let (club_id, cookie_a) = ac32_login(&app, "tv-musterdorf", "a@musterdorf.example").await;
    let db = &app.state.db;

    /// An automatic, active source with the given default kind and mapping.
    async fn automatic_source(
        app: &common::TestApp,
        club_id: i64,
        default_kind: &str,
        mapping: &str,
    ) -> clubpub::db::feed_import::FeedSource {
        let src = clubpub::db::feed_import::insert_source(
            &app.state.db,
            club_id,
            &clubpub::db::feed_import::SourceConfig {
                url: "https://example.org/feed",
                default_kind,
                publish_policy: "automatic",
                mapping_json: mapping,
                mapping_version: 1,
                poll_interval_seconds: 900,
                ai_assistance: false,
                ai_notice_version: None,
                terms_version: "t1",
            },
            10,
        )
        .await
        .unwrap()
        .unwrap();
        let mut conn = app.state.db.acquire().await.unwrap();
        clubpub::db::feed_import::activate_source(
            &mut conn,
            club_id,
            &src.id,
            "2026-01-01T00:00:00Z",
        )
        .await
        .unwrap();
        drop(conn);
        clubpub::db::feed_import::get_source(&app.state.db, club_id, &src.id)
            .await
            .unwrap()
            .unwrap()
    }

    fn item(guid: &str, title: &str, text: &str, published: Option<String>) -> NormalizedItem {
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
            base_hash: format!("hash-{guid}"),
            issues: Vec::new(),
        }
    }

    let future = || {
        (chrono::Utc::now() + chrono::Duration::days(30))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    };
    let event_mapping = r#"{"version":1,"event":{"start":[{"field":"published"}]}}"#;
    async fn count_events(app: &common::TestApp) -> i64 {
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM event")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
        n
    }

    // --- mixed: default_kind review, no rule matches → never auto-publishes
    let src = automatic_source(&app, club_id, "review", r#"{"version":1}"#).await;
    let out = import_item(
        &data,
        &src,
        &item("m1", "Gemischt", "Text", Some(future())),
        chrono::Utc::now(),
        ImportMode::Poll,
    )
    .await
    .unwrap();
    assert!(out.publish.is_none(), "mixed items never auto-publish");

    // --- conflicting: two start selectors yield different values
    let src = automatic_source(
        &app,
        club_id,
        "event",
        r#"{"version":1,"event":{"start":[{"field":"published"},{"field":"updated"}]}}"#,
    )
    .await;
    let mut conflicting = item("c1", "Konflikt", "Text", Some(future()));
    conflicting.updated = Some(
        (chrono::Utc::now() + chrono::Duration::days(31))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string(),
    );
    let out = import_item(
        &data,
        &src,
        &conflicting,
        chrono::Utc::now(),
        ImportMode::Poll,
    )
    .await
    .unwrap();
    assert!(
        out.publish.is_none(),
        "conflicting items never auto-publish"
    );

    // --- incomplete: an event without a start
    let src = automatic_source(&app, club_id, "event", r#"{"version":1}"#).await;
    let out = import_item(
        &data,
        &src,
        &item("i1", "Ohne Termin", "Text", None),
        chrono::Utc::now(),
        ImportMode::Poll,
    )
    .await
    .unwrap();
    assert!(out.publish.is_none(), "incomplete items never auto-publish");

    // --- overlong: a title over 200 characters
    let src = automatic_source(&app, club_id, "event", event_mapping).await;
    let out = import_item(
        &data,
        &src,
        &item("o1", &"x".repeat(201), "Text", Some(future())),
        chrono::Utc::now(),
        ImportMode::Poll,
    )
    .await
    .unwrap();
    assert!(out.publish.is_none(), "overlong items never auto-publish");

    // --- past event: the start lies in the past
    let past = (chrono::Utc::now() - chrono::Duration::days(30))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let out = import_item(
        &data,
        &src,
        &item("p1", "Vergangen", "Text", Some(past)),
        chrono::Utc::now(),
        ImportMode::Poll,
    )
    .await
    .unwrap();
    assert!(out.publish.is_none(), "past events never auto-publish");
    assert_eq!(count_events(&app).await, 0, "nothing was published");

    // --- AI-assisted: any AI contribution blocks automatic publication
    // (the provider itself is out of scope until Q-12; AC-37 stays ignored)
    let normalised = item("ai1", "KI Vorschlage", "Text", Some(future()));
    let mapping = clubpub::feed_import::Mapping::from_json(event_mapping).unwrap();
    let postal = data.config.postal_code_regex();
    let ctx = ClassifyContext {
        now: chrono::Utc::now(),
        timezone: clubpub::domain::dates::parse_timezone("Europe/Berlin").unwrap(),
        default_kind: DefaultKind::Event,
        manual_kind: None,
        ai_contributed: true,
        bbox: data.config.instance.bbox,
        postal_code_pattern: postal.as_ref(),
    };
    let classification = classify(&normalised, &mapping, &ctx);
    assert!(
        !classification.auto_eligible
            && classification
                .auto_blockers
                .contains(&AutoBlocker::AiContribution),
        "AI-assisted drafts never auto-publish"
    );

    // --- exact defaults publish only valid deterministic items
    let out = import_item(
        &data,
        &src,
        &item("v1", "Sommerfest", "Kaffee und Kuchen", Some(future())),
        chrono::Utc::now(),
        ImportMode::Poll,
    )
    .await
    .unwrap();
    assert!(
        matches!(out.publish, Some(PublishOutcome::Created { .. })),
        "a valid deterministic item publishes"
    );
    assert_eq!(count_events(&app).await, 1);

    // --- manual approval/publish uses the same validation as the worker
    let (_, cookie_b) = ac32_login(&app, "club-b", "b@musterdorf.example").await;
    let review_src = clubpub::db::feed_import::insert_source(
        db,
        club_id,
        &clubpub::db::feed_import::SourceConfig {
            url: "https://example.org/review",
            default_kind: "event",
            publish_policy: "review",
            mapping_json: event_mapping,
            mapping_version: 1,
            poll_interval_seconds: 900,
            ai_assistance: false,
            ai_notice_version: None,
            terms_version: "t1",
        },
        10,
    )
    .await
    .unwrap()
    .unwrap();
    // club B's session cannot reach club A's source (isolation)
    let r = app
        .authed_get(
            &format!("/api/v1/me/feed-sources/{}", review_src.id),
            &cookie_b,
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    // a preview import stores the draft without publishing
    let out = import_item(
        &data,
        &review_src,
        &item("r1", "Ohne Termin", "Text", None),
        chrono::Utc::now(),
        ImportMode::Preview,
    )
    .await
    .unwrap();
    let item_id = match out.upsert {
        clubpub::db::feed_import::Upsert::Created(id) => id,
        other => panic!("expected Created, got {other:?}"),
    };
    assert!(out.publish.is_none(), "a preview never publishes");
    // manual approval of the incomplete draft → 422 with the field codes,
    // the same validation the publisher applies
    let r = app
        .authed_json(
            axum::http::Method::PATCH,
            &format!("/api/v1/me/feed-items/{item_id}"),
            &cookie_a,
            serde_json::json!({"decision": "approved"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = common::body_json(r).await;
    assert_eq!(body["fields"]["start_local"], "required");
    let r = app
        .authed_get(&format!("/api/v1/me/feed-items/{item_id}"), &cookie_a)
        .await;
    assert_eq!(common::body_json(r).await["status"], "pending");
    // publish without approval → 409; nothing was written
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &format!("/api/v1/me/feed-items/{item_id}/publish"),
            &cookie_a,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(
        count_events(&app).await,
        1,
        "no event from the invalid draft"
    );
}

/// A log sink that keeps everything written to it (AC-36 log check).
#[derive(Clone, Default)]
struct LogBuffer {
    inner: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
}

impl LogBuffer {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.inner.lock().unwrap()).into_owned()
    }
}

struct LogGuard {
    inner: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
}

impl std::io::Write for LogGuard {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuffer {
    type Writer = LogGuard;

    fn make_writer(&'a self) -> Self::Writer {
        LogGuard {
            inner: self.inner.clone(),
        }
    }
}

/// AC-36: Feed HTTP and parser boundaries enforce SSRF, resource and active-content limits.
///
/// Spec: §5.8 AC-36, §5.15.2, §5.15.4, §5.15.7, §5.12
#[tokio::test]
async fn ac36_feed_fetch_and_parser_security_limits() {
    use clubpub::feed_import::{parse_feed, validate_feed_url, FeedLimits};

    // --- credentials, plain http, unusual ports and IP/loopback literals are
    // refused (non-debug validation; the worker runs it before every request,
    // including redirect targets)
    for url in [
        "https://user:secret@example.org/feed",
        "http://example.org/feed",
        "https://example.org:8443/feed",
        "https://127.0.0.1/feed",
        "https://[::1]/feed",
        "https://10.0.0.5/feed",
        "https://192.168.1.7/feed",
        "https://localhost/feed",
    ] {
        let err = validate_feed_url(url, false).expect_err(url);
        assert_eq!(err.code, "invalid_feed_url", "{url}");
        assert!(!err.retryable, "{url}");
    }

    let dir = tempfile::tempdir().unwrap();
    let mut config = common::debug_config(dir.path());
    config.feeds.enabled = true;
    config.feeds.max_sources_per_club = 10;
    config.feeds.max_response_bytes = 65_536; // the smallest allowed cap
    let app = common::app_with_config(config).await;
    let data = app.federation.to_request_data();
    let (club_id, _cookie) = ac32_login(&app, "tv-musterdorf", "a@musterdorf.example").await;
    let db = &app.state.db;
    let (base, feed, _server) = start_mutable_feed_server().await;
    let url = format!("{base}/feed");
    let mapping = ac32_mapping().to_string();

    // --- a blocked domain is refused before any request is sent (§5.12)
    sqlx::query("INSERT INTO domain_block (domain, reason) VALUES ('127.0.0.1', 'test')")
        .execute(db)
        .await
        .unwrap();
    feed.set(|s| s.body = ac32_feed_xml("blk", 0));
    let err =
        clubpub::feed_import::fetch_feed(&data.delivery_client, db, &data.config, &url, None, None)
            .await
            .expect_err("blocked domain");
    assert_eq!(err.code, "feed_fetch_failed");
    assert!(!err.retryable);
    assert_eq!(feed.snapshot().0, 0, "no request was sent");
    sqlx::query("DELETE FROM domain_block WHERE domain = '127.0.0.1'")
        .execute(db)
        .await
        .unwrap();

    // --- HTML instead of a feed is refused (media type and document sniffing)
    feed.set(|s| {
        s.body = "<html><body>no feed</body></html>".to_owned();
        s.content_type = Some("text/html".to_owned());
    });
    let err =
        clubpub::feed_import::fetch_feed(&data.delivery_client, db, &data.config, &url, None, None)
            .await
            .expect_err("text/html");
    assert_eq!(err.code, "feed_parse_failed");
    assert!(!err.retryable);
    let err = parse_feed(
        b"<html><body>no feed</body></html>",
        &FeedLimits::default(),
        &url,
    )
    .expect_err("HTML document");
    assert_eq!(err.code(), "feed_parse_failed");

    // --- oversized bodies are cut off while streaming (the cap is the
    // smallest allowed, the body clearly larger)
    feed.set(|s| {
        s.body = "x".repeat(100_000);
        s.content_type = None;
    });
    let err =
        clubpub::feed_import::fetch_feed(&data.delivery_client, db, &data.config, &url, None, None)
            .await
            .expect_err("oversized body");
    assert_eq!(err.code, "feed_too_large");
    assert!(!err.retryable);

    // --- parser limits: DOCTYPE/entities, deep nesting, item and text bounds
    let bomb = b"<?xml version=\"1.0\"?><!DOCTYPE rss [<!ENTITY a \"aaaaaaaaaa\">]>\
        <rss version=\"2.0\"><channel><title>&a;</title></channel></rss>";
    assert!(
        parse_feed(bomb, &FeedLimits::default(), &url).is_err(),
        "DOCTYPE and custom entities are refused"
    );
    let mut deep = String::from("<rss version=\"2.0\"><channel><title>t</title>");
    for _ in 0..200 {
        deep.push_str("<a>");
    }
    deep.push('x');
    for _ in 0..200 {
        deep.push_str("</a>");
    }
    deep.push_str("</channel></rss>");
    assert!(
        parse_feed(deep.as_bytes(), &FeedLimits::default(), &url).is_err(),
        "deep nesting is refused"
    );
    let mut limits = FeedLimits {
        max_items: 1,
        ..FeedLimits::default()
    };
    let parsed = parse_feed(ac32_feed_xml("many", 5).as_bytes(), &limits, &url).unwrap();
    assert!(
        parsed.items_truncated,
        "items beyond the limit are left out"
    );
    assert_eq!(parsed.items.len(), 1);
    limits = FeedLimits {
        max_text_bytes: 16,
        ..FeedLimits::default()
    };
    let parsed = parse_feed(ac32_feed_xml("txt", 1).as_bytes(), &limits, &url).unwrap();
    assert!(
        parsed
            .items
            .iter()
            .flat_map(|i| i.issues.iter())
            .any(|issue| issue.code == "too_long"),
        "oversized text is flagged"
    );

    // --- active HTML in feed text is stripped, never carried into a draft
    let active = ac32_feed_xml("html", 0).replace("Kaffee und Kuchen", "<script>alert(1)</script>");
    let parsed = parse_feed(active.as_bytes(), &FeedLimits::default(), &url).unwrap();
    let text = &parsed.items[0].text;
    for banned in ["<script", "alert", "onerror"] {
        assert!(!text.contains(banned), "active HTML is stripped: {banned}");
    }

    // --- retries/backoff follow §5.15.4: 1 min, 5 min, 15 min, ... by
    // attempt, or a longer Retry-After; permanent errors set the source to
    // `error` at once
    feed.set(|s| {
        s.body = ac32_feed_xml("bo", 0);
        s.status = Some(StatusCode::SERVICE_UNAVAILABLE);
        s.etag = None;
        s.honor_validators = false;
        s.delay = std::time::Duration::ZERO;
    });
    let src = feed_source_due(&app, club_id, &url, "automatic", &mapping).await;
    clubpub::feed_import::process_due_polls(&data)
        .await
        .unwrap();
    let source = clubpub::db::feed_import::get_source(db, club_id, &src.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        source.status, "active",
        "a retryable error keeps the source"
    );
    assert_eq!(source.consecutive_failures, 1);
    let job = pending_job(db, &src.id).await;
    assert_eq!(job.attempts, 1);
    assert!(
        (50..=70).contains(&seconds_until(&job.next_attempt_at)),
        "first retry after ~1 min, got {} s",
        seconds_until(&job.next_attempt_at)
    );

    run_feed_due(&app, &data, &src.id).await;
    let job = pending_job(db, &src.id).await;
    assert_eq!(job.attempts, 2);
    assert!(
        (290..=310).contains(&seconds_until(&job.next_attempt_at)),
        "second retry after ~5 min, got {} s",
        seconds_until(&job.next_attempt_at)
    );

    // A Retry-After longer than the schedule wins.
    feed.set(|s| {
        s.status = Some(StatusCode::TOO_MANY_REQUESTS);
        s.retry_after = Some(2000);
    });
    run_feed_due(&app, &data, &src.id).await;
    let job = pending_job(db, &src.id).await;
    assert_eq!(job.attempts, 3);
    assert!(
        (1990..=2010).contains(&seconds_until(&job.next_attempt_at)),
        "a longer Retry-After wins, got {} s",
        seconds_until(&job.next_attempt_at)
    );

    // A permanent error fails the job and sets the source to `error` at once.
    feed.set(|s| {
        s.status = Some(StatusCode::NOT_FOUND);
        s.retry_after = None;
    });
    run_feed_due(&app, &data, &src.id).await;
    let source = clubpub::db::feed_import::get_source(db, club_id, &src.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        source.status, "error",
        "a permanent error sets the source to error"
    );
    let (job_status,): (String,) = sqlx::query_as(
        "SELECT status FROM feed_poll_job WHERE source_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(&src.id)
    .fetch_one(db)
    .await
    .unwrap();
    assert_eq!(job_status, "failed");

    // A malformed feed is permanent, too.
    let src2 = feed_source_due(&app, club_id, &url, "automatic", &mapping).await;
    feed.set(|s| {
        s.status = None;
        s.body = "this is not xml".to_owned();
    });
    run_feed_due(&app, &data, &src2.id).await;
    let source2 = clubpub::db::feed_import::get_source(db, club_id, &src2.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(source2.status, "error", "a malformed feed is permanent");

    // --- concurrency: at most 1 fetch per host at once (§5.15.4)
    feed.set(|s| {
        s.body = ac32_feed_xml("cc", 0);
        s.delay = std::time::Duration::from_millis(300);
        s.max_concurrent = 0;
        s.current = 0;
    });
    for _ in 0..3 {
        feed_source_due(&app, club_id, &url, "automatic", &mapping).await;
    }
    clubpub::feed_import::process_due_polls(&data)
        .await
        .unwrap();
    let (_, _, max_concurrent) = feed.snapshot();
    assert_eq!(max_concurrent, 1, "at most one fetch per host at once");

    // --- logs never contain the feed URL, feed text or provider keys
    // (§5.15.7). The global subscriber captures the warn logs of the worker;
    // if another test already installed one, the capture stays empty.
    let buffer = LogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(buffer.clone())
        .finish();
    let _ = tracing::subscriber::set_global_default(subscriber);
    let secret_url = format!("{base}/feed?token=GEHEIM123");
    let src3 = feed_source_due(&app, club_id, &secret_url, "automatic", &mapping).await;
    feed.set(|s| {
        s.status = Some(StatusCode::NOT_FOUND);
        s.delay = std::time::Duration::ZERO;
    });
    run_feed_due(&app, &data, &src3.id).await;
    let logs = buffer.text();
    assert!(
        logs.contains("feed poll failed permanently"),
        "the capture works (no global subscriber was installed before)"
    );
    assert!(!logs.contains("GEHEIM123"), "no feed URL in logs: {logs}");
    assert!(!logs.contains(&secret_url), "no full feed URL in logs");
    assert!(!logs.contains("Kaffee und Kuchen"), "no feed text in logs");
}

/// AC-37: Optional AI suggestions require notice, minimization and fail-closed validation.
///
/// Spec: §5.8 AC-37, §5.15.8
#[tokio::test]
#[ignore = "spec §5.8 AC-37 – F-11 feed import and Q-12 AI review not built yet"]
async fn ac37_ai_feed_classification_is_optional_and_fail_closed() {
    todo!("write together with the feature after Q-12 (spec §5.15.8)");
}

/// Mails of one kind in `pending_mail` (the test app has no SMTP, so every
/// mail is stored as a pending row, §5.11.7).
async fn mail_count(db: &sqlx::SqlitePool, kind: &str) -> i64 {
    let sql = format!("SELECT COUNT(*) FROM pending_mail WHERE kind = '{kind}'");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(db)
        .await
        .unwrap()
}

/// AC-38: Feed suspension, deletion, retention, export and notifications preserve lifecycle rules.
///
/// Spec: §5.8 AC-38, §5.15.5, §5.15.7, §5.13.2
#[tokio::test]
async fn ac38_feed_lifecycle_retention_export_and_notifications() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = common::debug_config(dir.path());
    config.feeds.enabled = true;
    config.feeds.max_sources_per_club = 10;
    let app = common::app_with_config(config).await;
    let (base, feed, _server) = start_mutable_feed_server().await;
    let url = format!("{base}/feed");
    let data = app.federation.to_request_data();
    let (club_id, cookie) = ac32_login(&app, "tv-musterdorf", "a@musterdorf.example").await;
    let db = &app.state.db;
    let mapping = ac32_mapping().to_string();
    let body_a = ac32_feed_xml("ac38", 0);
    let body_b = ac32_feed_xml("ac38r", 0);

    // --- M-13: the third consecutive failure (or the source error), once
    // per incident; M-14 on the first success after it (§5.11.7)
    feed.set(|s| {
        s.body = body_a.clone();
        s.status = Some(StatusCode::SERVICE_UNAVAILABLE);
    });
    let src = feed_source_due(&app, club_id, &url, "automatic", &mapping).await;
    clubpub::feed_import::process_due_polls(&data)
        .await
        .unwrap(); // streak 1
    run_feed_due(&app, &data, &src.id).await; // streak 2
    assert_eq!(
        mail_count(db, "m13").await,
        0,
        "no M-13 before the third failure"
    );
    run_feed_due(&app, &data, &src.id).await; // streak 3 → M-13
    assert_eq!(mail_count(db, "m13").await, 1, "M-13 on the third failure");
    run_feed_due(&app, &data, &src.id).await; // streak 4
    assert_eq!(
        mail_count(db, "m13").await,
        1,
        "at most one M-13 per incident"
    );
    let source = clubpub::db::feed_import::get_source(db, club_id, &src.id)
        .await
        .unwrap()
        .unwrap();
    assert!(source.failure_notified_at.is_some(), "incident marker set");
    let (m13_body,): (String,) = sqlx::query_as("SELECT body FROM pending_mail WHERE kind = 'm13'")
        .fetch_one(db)
        .await
        .unwrap();
    assert!(
        m13_body.contains("127.0.0.1") && !m13_body.contains(&url),
        "feed_name is the host name only, never the full URL: {m13_body}"
    );

    // The feed recovers: the first success queues exactly one M-14 and
    // clears the marker in the same transaction.
    feed.set(|s| s.status = None);
    run_feed_due(&app, &data, &src.id).await;
    assert_eq!(mail_count(db, "m14").await, 1, "M-14 on the first success");
    let source = clubpub::db::feed_import::get_source(db, club_id, &src.id)
        .await
        .unwrap()
        .unwrap();
    assert!(source.failure_notified_at.is_none(), "marker cleared");
    assert_eq!(source.status, "active");
    assert_eq!(
        count_rows(db, "event").await,
        1,
        "the valid event published"
    );
    run_feed_due(&app, &data, &src.id).await;
    assert_eq!(mail_count(db, "m14").await, 1, "no second M-14");

    // --- M-15: one digest per club per 7 days while pending items exist
    let review_src = feed_source_due(&app, club_id, &url, "review", &mapping).await;
    feed.set(|s| s.body = body_b.clone());
    run_feed_due(&app, &data, &review_src.id).await;
    assert_eq!(
        count_rows(db, "event").await,
        1,
        "a review source never auto-publishes"
    );
    assert_eq!(mail_count(db, "m15").await, 1, "one digest per club");
    run_feed_due(&app, &data, &src.id).await;
    run_feed_due(&app, &data, &review_src.id).await;
    assert_eq!(mail_count(db, "m15").await, 1, "7-day throttle per club");

    // --- Export (§5.13.2): feed_sources and feed_items with the same JSON
    // as §5.15.6, without cache validators
    let r = app.authed_get("/api/v1/me/export", &cookie).await;
    assert_eq!(r.status(), StatusCode::OK);
    let export = common::body_json(r).await;
    let sources = export["feed_sources"].as_array().expect("feed_sources");
    assert!(!sources.is_empty(), "sources are exported");
    for key in ["id", "url", "status", "publish_policy"] {
        assert!(sources[0].get(key).is_some(), "export keeps {key}");
    }
    for hidden in ["etag", "last_modified", "url_hash"] {
        assert!(
            sources[0].get(hidden).is_none(),
            "no cache validator {hidden} in the export"
        );
    }
    let items = export["feed_items"].as_array().expect("feed_items");
    assert!(!items.is_empty(), "review drafts are exported");
    assert!(items[0].get("id").is_some() && items[0].get("status").is_some());

    // --- Retention (§5.13.2, §5.15.7) on a second club: an origin mapping
    // is removed only when its object tombstone was purged and the item was
    // not seen for 90 days; while the feed still lists the item the mapping
    // is kept.
    let (club_b, _cookie_b) = ac32_login(&app, "club-b", "b@musterdorf.example").await;
    let src_b = feed_source_due(&app, club_b, &url, "automatic", &mapping).await;
    feed.set(|s| s.body = ac32_feed_xml("ac38b", 0));
    run_feed_due(&app, &data, &src_b.id).await;
    assert_eq!(count_rows(db, "event").await, 2);
    let (item_b, uuid_b): (String, String) = sqlx::query_as(
        "SELECT id, object_uuid FROM feed_item WHERE source_id = ? AND object_uuid IS NOT NULL",
    )
    .bind(&src_b.id)
    .fetch_one(db)
    .await
    .unwrap();
    // Object tombstone older than 90 days and item not seen for 90 days:
    // both go in the daily retention run.
    let old = (chrono::Utc::now() - chrono::Duration::days(100))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    sqlx::query("UPDATE event SET deleted = ? WHERE uuid = ?")
        .bind(&old)
        .bind(&uuid_b)
        .execute(db)
        .await
        .unwrap();
    sqlx::query("UPDATE feed_item SET last_seen_at = ? WHERE id = ?")
        .bind(&old)
        .bind(&item_b)
        .execute(db)
        .await
        .unwrap();
    // A second published item whose object is gone but that the feed still
    // lists (last_seen within 90 days): the mapping is kept.
    let src_b2 = feed_source_due(&app, club_b, &url, "automatic", &mapping).await;
    feed.set(|s| s.body = ac32_feed_xml("ac38c", 0));
    run_feed_due(&app, &data, &src_b2.id).await;
    let (item_c, uuid_c): (String, String) = sqlx::query_as(
        "SELECT id, object_uuid FROM feed_item WHERE source_id = ? AND object_uuid IS NOT NULL",
    )
    .bind(&src_b2.id)
    .fetch_one(db)
    .await
    .unwrap();
    sqlx::query("DELETE FROM event WHERE uuid = ?")
        .bind(&uuid_c)
        .execute(db)
        .await
        .unwrap();
    clubpub::db::retention::cleanup(db).await.unwrap();
    assert!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM event WHERE uuid = ?")
            .bind(&uuid_b)
            .fetch_one(db)
            .await
            .unwrap()
            == 0,
        "the tombstone was purged"
    );
    assert!(
        clubpub::db::feed_import::get_item(db, club_b, &item_b)
            .await
            .unwrap()
            .is_none(),
        "the origin mapping of the purged object was removed"
    );
    assert!(
        clubpub::db::feed_import::get_item(db, club_b, &item_c)
            .await
            .unwrap()
            .is_some(),
        "the mapping is kept while the feed still lists the item"
    );

    // --- Suspension pauses without replay (§5.15.5)
    clubpub::domain::moderation::suspend_club(&data, "tv-musterdorf", "test", None)
        .await
        .unwrap();
    let source = clubpub::db::feed_import::get_source(db, club_id, &src.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(source.status, "paused", "suspending pauses the sources");
    let (jobs,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM feed_poll_job WHERE source_id = ? AND status = 'pending'",
    )
    .bind(&src.id)
    .fetch_one(db)
    .await
    .unwrap();
    assert_eq!(jobs, 0, "pending jobs are dropped");
    let queued = clubpub::db::feed_import::queue_review_digest(
        &data,
        club_id,
        &chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    )
    .await
    .unwrap();
    assert!(!queued, "no M-15 for a suspended club");
    clubpub::domain::moderation::unsuspend_club(&data, "tv-musterdorf", None)
        .await
        .unwrap();
    let source = clubpub::db::feed_import::get_source(db, club_id, &src.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(source.status, "paused", "unsuspending resumes nothing");

    // --- Source deletion preserves published objects and replay tombstones
    let r = app
        .authed_json(
            axum::http::Method::DELETE,
            &format!("/api/v1/me/feed-sources/{}", src.id),
            &cookie,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        count_rows(db, "event").await,
        1,
        "published objects are preserved"
    );
    let source = clubpub::db::feed_import::get_source_by_id(db, &src.id)
        .await
        .unwrap();
    assert!(
        source.is_none(),
        "a deleted source is not returned (its tombstone items keep the row)"
    );
    // Re-adding the same feed must not bring the deleted source's items back.
    let src2 = feed_source_due(&app, club_id, &url, "automatic", &mapping).await;
    feed.set(|s| s.body = body_a.clone());
    run_feed_due(&app, &data, &src2.id).await;
    assert_eq!(
        count_rows(db, "event").await,
        1,
        "the replay tombstone stops recreation"
    );

    // --- Club deletion purges feed data (§5.15.5)
    clubpub::domain::moderation::delete_club(&data, "tv-musterdorf", None)
        .await
        .unwrap();
    assert_eq!(
        count_rows(db, "feed_source").await,
        2,
        "only club B's two sources stay"
    );
    let (own,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM feed_source WHERE actor_id = ?")
        .bind(club_id)
        .fetch_one(db)
        .await
        .unwrap();
    assert_eq!(own, 0, "the deleted club's feed data is purged");
    let (own_items,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM feed_item WHERE actor_id = ?")
        .bind(club_id)
        .fetch_one(db)
        .await
        .unwrap();
    assert_eq!(own_items, 0, "the deleted club's items are purged");
}

/// Robustness (F-11): truncated, byte-flipped and hostile feeds go through
/// the whole import (fetch, parse, classify, import, publish gate) without a
/// panic and without publishing anything invalid (§5.15.2, §5.15.4).
///
/// Spec: §5.15.2, §5.15.4, §5.15.7
#[tokio::test]
async fn feed_robustness_truncated_and_byte_flipped_feeds() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = common::debug_config(dir.path());
    config.feeds.enabled = true;
    config.feeds.max_sources_per_club = 10;
    let app = common::app_with_config(config).await;
    let (base, feed, _server) = start_mutable_feed_server().await;
    let url = format!("{base}/feed");
    let data = app.federation.to_request_data();
    let (club_id, _cookie) = ac32_login(&app, "tv-musterdorf", "a@musterdorf.example").await;
    let db = &app.state.db;
    let mapping = ac32_mapping().to_string();

    // Control: one valid feed publishes exactly one event and one note.
    let src_ok = feed_source_due(&app, club_id, &url, "automatic", &mapping).await;
    feed.set(|s| s.body = ac32_feed_xml("rbOK", 1));
    run_feed_due(&app, &data, &src_ok.id).await;
    assert_eq!(count_rows(db, "event").await, 1);
    assert_eq!(count_rows(db, "note").await, 1);

    // Corrupted bodies, all with identities that were never published.
    let good = ac32_feed_xml("rbX", 1);
    let half = String::from_utf8_lossy(&good.as_bytes()[..good.len() / 2]).into_owned();
    let tail = String::from_utf8_lossy(&good.as_bytes()[..good.len() - 20]).into_owned();
    let past_pub = (chrono::Utc::now() - chrono::Duration::days(40))
        .format("%a, %d %b %Y %H:%M:%S +0000")
        .to_string();
    let past_event = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
         <rss version=\"2.0\" xmlns:kalender=\"http://purl.org/rss/1.0/modules/event/\">\
         <channel><title>t</title><item><title>Alt</title><guid isPermaLink=\"false\">rbX-past</guid>\
         <pubDate>{past_pub}</pubDate><category>Termine</category><description>x</description>\
         <kalender:startdate>2020-01-01T14:00</kalender:startdate></item></channel></rss>"
    );
    let corrupted: Vec<String> = vec![
        half,                                           // truncated mid-item
        tail,                                           // truncated at the end
        good.replacen("<item>", "<item", 1),            // byte-flipped structure
        good.replacen("</guid>", "</guid", 1),          // unterminated end tag
        good.replacen("<guid", "<guidX", 1),            // well-formed, but no strong identity
        "<html><body>no feed</body></html>".to_owned(), // HTML instead of a feed
        "<?xml version=\"1.0\"?><!DOCTYPE rss [<!ENTITY a \"aaaaaaaaaa\">]>\
         <rss version=\"2.0\"><channel><title>&a;</title></channel></rss>"
            .to_owned(), // entity bomb
        format!("<rss version=\"2.0\"><channel>{}", "<a>".repeat(500)), // deep nesting
        past_event,                                     // parses, but invalid (past event)
    ];

    for (index, body) in corrupted.into_iter().enumerate() {
        let src = feed_source_due(&app, club_id, &url, "automatic", &mapping).await;
        feed.set(|s| {
            s.body = body.clone();
            s.status = None;
        });
        // No panic: the whole import runs and the test continues.
        run_feed_due(&app, &data, &src.id).await;
        assert_eq!(
            count_rows(db, "event").await,
            1,
            "corrupted feed #{index} never publishes an event"
        );
        assert_eq!(
            count_rows(db, "note").await,
            1,
            "corrupted feed #{index} never publishes a note"
        );
    }
}

/// AC-39: A club pauses its own feed source and resumes it with `activate`.
///
/// Spec: §5.8 AC-39, §5.15.5, §5.15.6
#[tokio::test]
async fn ac39_club_pauses_and_resumes_a_feed_source() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = common::debug_config(dir.path());
    config.feeds.enabled = true;
    config.feeds.max_sources_per_club = 10;
    let app = common::app_with_config(config).await;
    let (base, feed, _server) = start_mutable_feed_server().await;
    let url = format!("{base}/feed");
    let data = app.federation.to_request_data();
    let (club_id, cookie) = ac32_login(&app, "tv-musterdorf", "a@musterdorf.example").await;
    let (_, cookie_b) = ac32_login(&app, "club-b", "b@musterdorf.example").await;
    let db = &app.state.db;
    let mapping = ac32_mapping().to_string();
    feed.set(|s| {
        s.body = ac32_feed_xml("ac39", 0);
        s.etag = Some("\"v1\"".to_owned());
        s.honor_validators = true;
    });
    let src = feed_source_due(&app, club_id, &url, "automatic", &mapping).await;
    clubpub::feed_import::process_due_polls(&data)
        .await
        .unwrap();
    assert_eq!(count_rows(db, "event").await, 1);
    let drafts = count_rows(db, "feed_item").await;

    let pause = format!("/api/v1/me/feed-sources/{}/pause", src.id);
    let activate = format!("/api/v1/me/feed-sources/{}/activate", src.id);
    let post = |path: String, cookie: String| {
        let app = &app;
        async move {
            app.authed_json(
                axum::http::Method::POST,
                &path,
                &cookie,
                serde_json::json!({}),
            )
            .await
        }
    };
    let load = || async {
        clubpub::db::feed_import::get_source(db, club_id, &src.id)
            .await
            .unwrap()
            .unwrap()
    };
    let pending_jobs = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM feed_poll_job WHERE source_id = ? AND status = 'pending'",
        )
        .bind(&src.id)
        .fetch_one(db)
        .await
        .unwrap()
    };

    // --- isolation and CSRF
    let r = post(pause.clone(), cookie_b.clone()).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "another club → 404");
    let r = app
        .request(Request::post(&pause).body(Body::empty()).unwrap())
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "CSRF rules apply");
    assert_eq!(load().await.status, "active");

    // --- pause while the worker is fetching a changed feed: the job is
    // claimed, and the poll writes and publishes nothing
    feed.set(|s| {
        s.body = ac32_feed_xml("ac39-new", 1);
        s.etag = Some("\"v2\"".to_owned());
        s.delay = std::time::Duration::from_millis(500);
    });
    pull_feed_job(&app, &src.id).await;
    let (requests, _, _) = feed.snapshot();
    let (polled, response) = tokio::join!(clubpub::feed_import::process_due_polls(&data), async {
        while feed.snapshot().0 == requests {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        post(pause.clone(), cookie.clone()).await
    });
    assert_eq!(polled.unwrap(), 1, "the job was in flight");
    assert_eq!(response.status(), StatusCode::OK);
    let body = common::body_json(response).await;
    assert_eq!(body["status"], "paused");
    assert_eq!(count_rows(db, "event").await, 1, "nothing published");
    assert_eq!(count_rows(db, "note").await, 0, "nothing published");
    assert_eq!(count_rows(db, "feed_item").await, drafts, "no new draft");
    assert_eq!(pending_jobs().await, 0);
    assert!(load().await.next_poll_at.is_none());

    // --- only an active source can be paused or polled manually
    let r = post(pause.clone(), cookie.clone()).await;
    assert_eq!(r.status(), StatusCode::CONFLICT, "already paused");
    let r = post(
        format!("/api/v1/me/feed-sources/{}/poll", src.id),
        cookie.clone(),
    )
    .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    for status in ["pending", "error"] {
        sqlx::query("UPDATE feed_source SET status = ? WHERE id = ?")
            .bind(status)
            .bind(&src.id)
            .execute(db)
            .await
            .unwrap();
        let r = post(pause.clone(), cookie.clone()).await;
        assert_eq!(r.status(), StatusCode::CONFLICT, "{status}");
        assert_eq!(load().await.status, status);
    }
    sqlx::query("UPDATE feed_source SET status = 'paused' WHERE id = ?")
        .bind(&src.id)
        .execute(db)
        .await
        .unwrap();

    // --- a paused source is not fetched
    let (requests, _, _) = feed.snapshot();
    feed.set(|s| s.delay = std::time::Duration::ZERO);
    clubpub::feed_import::process_due_polls(&data)
        .await
        .unwrap();
    assert_eq!(feed.snapshot().0, requests);

    // --- resume with activate; polling and publishing work again
    let r = app
        .authed_json(
            axum::http::Method::POST,
            &activate,
            &cookie,
            serde_json::json!({"existing": "review"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(pending_jobs().await, 1);
    run_feed_due(&app, &data, &src.id).await;
    assert_eq!(count_rows(db, "event").await, 2);

    // --- pause while a conditional request answers 304: recording the
    // success must not schedule a next poll
    feed.set(|s| s.delay = std::time::Duration::from_millis(500));
    pull_feed_job(&app, &src.id).await;
    let (requests, not_modified, _) = feed.snapshot();
    let (polled, response) = tokio::join!(clubpub::feed_import::process_due_polls(&data), async {
        while feed.snapshot().0 == requests {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        post(pause.clone(), cookie.clone()).await
    });
    assert_eq!(polled.unwrap(), 1);
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(feed.snapshot().1, not_modified + 1, "the poll got a 304");
    assert!(load().await.next_poll_at.is_none());
    assert_eq!(pending_jobs().await, 0);
    assert_eq!(count_rows(db, "event").await, 2, "published objects remain");

    // --- documented in OpenAPI
    let r = app.get("/api/v1/openapi.json").await;
    let doc = common::body_json(r).await;
    assert!(doc["paths"]["/api/v1/me/feed-sources/{id}/pause"]["post"].is_object());

    // --- a suspended club cannot write
    sqlx::query("UPDATE actor SET status = 'suspended' WHERE id = ?")
        .bind(club_id)
        .execute(db)
        .await
        .unwrap();
    let r = post(pause.clone(), cookie.clone()).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

/// AC-40: A club answers a public inbox item. The author, who does not follow
/// the club, receives `Create`, `Update` and `Delete` of the reply; the reply
/// is an own note but no public announcement; refused requests store and send
/// nothing.
///
/// Spec: §5.8 AC-40, §5.5.2 (replying to an item), §5.4.4, §5.6, §5.10.6
#[tokio::test]
async fn ac40_club_replies_to_an_inbox_item() {
    use axum::http::Method;
    use clubpub::db::inbox_items::{insert_inbox_item, InboxItemKind, NewInboxItem};
    use serde_json::json;

    let app = common::debug_app().await;
    let db = &app.state.db;
    app.state
        .federation_coalesce_secs
        .store(0, std::sync::atomic::Ordering::Relaxed);
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let other_id = app
        .insert_club("sv-musterdorf", "SV Musterdorf", "active")
        .await;
    let club_ap = "http://vereine.example/v/tv-musterdorf";
    let password = "s3cure!Enough#2027";
    let mut cookies = Vec::new();
    for (id, email) in [(club_id, "a@example.org"), (other_id, "b@example.org")] {
        app.insert_account(Some(id), email, password, false).await;
        let login = app.login(email, password).await;
        cookies.push(common::TestApp::session_cookie(&login).unwrap());
    }
    let fake = common::fake::start().await;
    let data = app.federation.to_request_data();
    let object_id = format!("{}/statuses/1", fake.base_url);

    // The public mention arrives through the receive pipeline, which also
    // caches its author.
    let mention = json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{object_id}/activity"),
        "type": "Create",
        "actor": fake.actor_id,
        "object": {
            "id": object_id,
            "type": "Note",
            "content": "<p>Wann ist Training?</p>",
            "to": ["https://www.w3.org/ns/activitystreams#Public"],
            "tag": [{ "type": "Mention", "href": club_ap }],
        },
    });
    let response = app
        .request(common::fake::signed_post(
            "/inbox",
            common::DOMAIN,
            mention.to_string().as_bytes(),
            &fake.keypair.private_key,
            &format!("{}#main-key", fake.actor_id),
        ))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    clubpub::federation::activities::process_pending(&data)
        .await
        .unwrap();
    let list = common::body_json(app.authed_get("/api/v1/me/inbox", &cookies[0]).await).await;
    let item = list["items"][0]["id"].as_i64().expect("inbox item");

    // Items that cannot be answered: private, object on a foreign host,
    // author neither cached nor retrievable.
    let insert = |n: u32, object: String, author: String, private: bool| async move {
        insert_inbox_item(
            db,
            &NewInboxItem {
                activity_id: &format!("https://remote.example/activities/{n}"),
                object_id: &object,
                actor_id: club_id,
                kind: InboxItemKind::Mention,
                remote_actor_id: &author,
                object_json: "{}",
                private,
            },
        )
        .await
        .unwrap();
        sqlx::query_scalar::<_, i64>("SELECT MAX(id) FROM inbox_item")
            .fetch_one(db)
            .await
            .unwrap()
    };
    let private = insert(2, object_id.clone(), fake.actor_id.clone(), true).await;
    let foreign_object = insert(
        3,
        "https://victim.example/statuses/9".to_owned(),
        fake.actor_id.clone(),
        false,
    )
    .await;
    let unreachable = insert(
        4,
        format!("{}/statuses/4", fake.base_url),
        format!("{}/users/nobody", fake.base_url),
        false,
    )
    .await;

    let uri = |id: i64| format!("/api/v1/me/inbox/{id}/reply");
    let reply = |id: i64, cookie: usize, body: serde_json::Value| {
        let (app, uri, cookie) = (&app, uri(id), cookies[cookie].clone());
        async move { app.authed_json(Method::POST, &uri, &cookie, body).await }
    };
    let ok_body = || json!({ "content": "Dienstags um 18 Uhr." });
    let long = "x".repeat(501);

    // --- refused requests
    let anonymous = app.post_json(&uri(item), ok_body()).await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    for (id, cookie, body, status, code) in [
        (999_999, 0, ok_body(), 404, "inbox_item_not_found"),
        (item, 1, ok_body(), 404, "inbox_item_not_found"),
        (private, 0, ok_body(), 409, "reply_not_allowed"),
        (foreign_object, 0, ok_body(), 409, "reply_not_allowed"),
        (unreachable, 0, ok_body(), 409, "reply_not_allowed"),
        (item, 0, json!({ "content": "" }), 422, "validation_failed"),
        (
            item,
            0,
            json!({ "content": long }),
            422,
            "validation_failed",
        ),
        (
            item,
            0,
            json!({ "content": "x", "to": "y" }),
            400,
            "unknown_field",
        ),
    ] {
        let response = reply(id, cookie, body).await;
        assert_eq!(response.status().as_u16(), status, "item {id}: {code}");
        assert_eq!(common::body_json(response).await["error"], code);
    }
    for (status, code) in [("suspended", "club_suspended"), ("pending", "forbidden")] {
        let set = "UPDATE actor SET status = ? WHERE id = ?";
        sqlx::query(set)
            .bind(status)
            .bind(club_id)
            .execute(db)
            .await
            .unwrap();
        let response = reply(item, 0, ok_body()).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{status}");
        assert_eq!(common::body_json(response).await["error"], code);
        sqlx::query(set)
            .bind("active")
            .bind(club_id)
            .execute(db)
            .await
            .unwrap();
    }
    assert_eq!(count_rows(db, "note").await, 0, "nothing stored");
    assert_eq!(count_rows(db, "delivery_job").await, 0, "nothing sent");

    // --- happy path; the author cache was purged meanwhile and is refetched
    sqlx::query("DELETE FROM remote_actor")
        .execute(db)
        .await
        .unwrap();
    let response = reply(item, 0, ok_body()).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let location = response.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_owned();
    let note = common::body_json(response).await;
    let uuid = note["uuid"].as_str().unwrap().to_owned();
    assert_eq!(location, format!("/api/v1/me/notes/{uuid}"));
    assert_eq!(note["in_reply_to_id"], object_id);
    assert_eq!(note["content"], "Dienstags um 18 Uhr.");

    // --- delivered to the author's server, signed
    let deliver = |n: usize| {
        let (app, fake, data) = (&app, &fake, &data);
        async move {
            clubpub::delivery::worker::process_due_jobs(data)
                .await
                .unwrap();
            for _ in 0..100 {
                if fake.received_count() >= n {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            let received = fake.received.lock().unwrap().clone();
            assert_eq!(received.len(), n, "one request per activity");
            let last = received.last().unwrap();
            assert_eq!(last.uri, "/inbox", "shared inbox");
            assert!(last.headers.contains_key("signature"));
            let _ = app;
            serde_json::from_slice::<serde_json::Value>(&last.body).unwrap()
        }
    };
    let create = deliver(1).await;
    assert_eq!(create["type"], "Create");
    assert_eq!(create["actor"], club_ap);
    let followers = format!("{club_ap}/followers");
    assert_eq!(create["cc"], json!([followers, fake.actor_id]));
    let object = &create["object"];
    assert_eq!(object["type"], "Note");
    assert_eq!(object["inReplyTo"], object_id);
    assert_eq!(object["cc"], json!([followers, fake.actor_id]));
    assert_eq!(
        object["tag"],
        json!([{ "type": "Mention", "href": fake.actor_id, "name": "@alice@localhost" }])
    );

    // --- an own note, in the outbox and at its AS2 id; not a public
    // announcement
    let own = common::body_json(app.authed_get("/api/v1/me/notes", &cookies[0]).await).await;
    assert_eq!(own["items"][0]["uuid"], uuid);
    assert_eq!(own["items"][0]["in_reply_to_id"], object_id);
    let outbox = common::body_json(app.get("/v/tv-musterdorf/outbox?page=1").await).await;
    assert_eq!(outbox["orderedItems"][0]["object"], *object);
    assert_eq!(outbox["orderedItems"][0]["cc"], create["cc"]);
    let single = common::body_json(app.get(&format!("/api/v1/notes/{uuid}")).await).await;
    assert_eq!(single["in_reply_to_id"], object_id);
    let public = common::body_json(app.get("/api/v1/clubs/tv-musterdorf/notes").await).await;
    assert_eq!(public["total"], 0);
    let rss = common::body_string(app.get("/v/tv-musterdorf.rss").await).await;
    assert!(!rss.contains("Dienstags"), "{rss}");

    // --- the retention job keeps the author while the reply is live
    sqlx::query("UPDATE remote_actor SET last_used_at = '2000-01-01T00:00:00Z'")
        .execute(db)
        .await
        .unwrap();
    clubpub::db::retention::cleanup(db).await.unwrap();
    assert_eq!(count_rows(db, "remote_actor").await, 1);

    // --- edit and delete reach the author too
    let note_uri = format!("/api/v1/me/notes/{uuid}");
    let edited = app
        .authed_json(
            Method::PATCH,
            &note_uri,
            &cookies[0],
            json!({ "content": "Mittwochs." }),
        )
        .await;
    assert_eq!(edited.status(), StatusCode::OK);
    clubpub::domain::events::process_due_federation(&data)
        .await
        .unwrap();
    let update = deliver(2).await;
    assert_eq!(update["type"], "Update");
    assert_eq!(update["object"]["inReplyTo"], object_id);
    assert_eq!(update["cc"], create["cc"]);
    let deleted = app
        .authed_json(Method::DELETE, &note_uri, &cookies[0], json!({}))
        .await;
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    let delete = deliver(3).await;
    assert_eq!(delete["type"], "Delete");
    assert_eq!(delete["cc"], create["cc"]);
    let personal: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM note WHERE reply_to_actor_id IS NOT NULL OR reply_to_handle IS NOT NULL",
    )
    .fetch_one(db)
    .await
    .unwrap();
    assert_eq!(personal, 0, "author data cleared with the reply (§5.13.2)");

    // --- a follower on the same server gets one delivery, not two; deleting
    // the club reaches the author
    clubpub::db::queue::upsert_follower(
        db,
        club_id,
        &fake.actor_id,
        Some(&fake.inbox_url),
        Some(&fake.shared_inbox_url),
        &format!("{}/follows/1", fake.base_url),
    )
    .await
    .unwrap();
    assert_eq!(
        reply(item, 0, ok_body()).await.status(),
        StatusCode::CREATED
    );
    deliver(4).await;
    sqlx::query("DELETE FROM follower")
        .execute(db)
        .await
        .unwrap();
    clubpub::domain::moderation::delete_club(&data, "tv-musterdorf", None)
        .await
        .unwrap();
    let group = deliver(5).await;
    assert_eq!(group["type"], "Delete");
    assert_eq!(group["object"]["formerType"], "Group");
}
