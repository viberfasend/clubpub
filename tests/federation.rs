//! Federation endpoints from spec §5.2: WebFinger [Conv], actor fetch with
//! content negotiation, followers/following collections, NodeInfo [Conv].

mod common;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use common::DOMAIN;

const ACTIVITY_JSON: &str = "application/activity+json";

// The relay actor (`kind = 'relay'`, slug `relay`) is created at startup by
// `db::actors::ensure_relay` (spec §5.3).

/// Spec: §5.2 WebFinger [Conv] – JRD (`application/jrd+json`) with `subject`
/// and a `self` link of type `application/activity+json` for an active club.
#[tokio::test]
async fn webfinger_returns_jrd_for_active_club() {
    let app = common::app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;

    let response = app
        .get("/.well-known/webfinger?resource=acct:tv-musterdorf@vereine.example")
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/jrd+json"
    );
    let jrd = common::body_json(response).await;
    assert_eq!(jrd["subject"], "acct:tv-musterdorf@vereine.example");
    let links = jrd["links"].as_array().expect("links array");
    let self_link = links
        .iter()
        .find(|l| l["rel"] == "self")
        .expect("self link");
    // The self link type is exactly application/activity+json (§5.2).
    assert_eq!(self_link["type"], ACTIVITY_JSON);
    assert_eq!(
        self_link["href"],
        format!("https://{DOMAIN}/v/tv-musterdorf")
    );
    // profile-page link points to the web UI club URL (§5.2, ADR 0009).
    let profile_link = links
        .iter()
        .find(|l| l["rel"] == "http://webfinger.net/rel/profile-page")
        .expect("profile-page link");
    assert_eq!(profile_link["type"], "text/html");
    assert_eq!(
        profile_link["href"],
        format!("https://{DOMAIN}/verein/tv-musterdorf")
    );
}

/// Spec: §5.2 WebFinger [Conv] – 404 for pending, suspended, rejected and
/// deleted clubs.
#[tokio::test]
async fn webfinger_returns_404_for_non_active_clubs() {
    let app = common::app().await;
    app.insert_club("pending-club", "Pending", "pending").await;
    app.insert_club("suspended-club", "Suspended", "suspended")
        .await;
    app.insert_club("rejected-club", "Rejected", "rejected")
        .await;
    app.insert_club("deleted-club", "Deleted", "deleted").await;

    for slug in [
        "pending-club",
        "suspended-club",
        "rejected-club",
        "deleted-club",
    ] {
        let response = app
            .get(&format!(
                "/.well-known/webfinger?resource=acct:{slug}@vereine.example"
            ))
            .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{slug}");
    }
}

/// Spec: §5.2 WebFinger [Conv] – the relay actor (slug `relay`) resolves with
/// `self` → ap_id and `profile-page` → `[web] base_url`.
#[tokio::test]
async fn webfinger_resolves_relay_actor() {
    let app = common::app().await;

    let response = app
        .get("/.well-known/webfinger?resource=acct:relay@vereine.example")
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let jrd = common::body_json(response).await;
    assert_eq!(jrd["subject"], "acct:relay@vereine.example");
    let links = jrd["links"].as_array().expect("links array");
    let self_link = links
        .iter()
        .find(|l| l["rel"] == "self")
        .expect("self link");
    assert_eq!(self_link["type"], ACTIVITY_JSON);
    assert_eq!(self_link["href"], format!("https://{DOMAIN}/relay"));
    let profile_link = links
        .iter()
        .find(|l| l["rel"] == "http://webfinger.net/rel/profile-page")
        .expect("profile-page link");
    assert_eq!(profile_link["type"], "text/html");
    // [web] base_url (a root URL serializes with a trailing slash).
    assert_eq!(profile_link["href"], format!("https://{DOMAIN}/"));
}

/// `GET /v/{slug}` with `Accept: application/activity+json` – the club as
/// AS2 `Group` per spec §5.4, `Content-Type: application/activity+json`
/// [Spec 3.2].
#[tokio::test]
async fn actor_fetch_returns_group_as2_for_activity_json_accept() {
    let app = common::app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;

    let response = app
        .request(
            axum::http::Request::get("/v/tv-musterdorf")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/activity+json"
    );
    let body = common::body_string(response).await;
    let group: serde_json::Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(
        group["@context"],
        serde_json::json!([
            "https://www.w3.org/ns/activitystreams",
            "https://w3id.org/security/v1",
            {
                "schema": "http://schema.org#",
                "PropertyValue": "schema:PropertyValue",
                "value": "schema:value",
                "toot": "http://joinmastodon.org/ns#",
                "discoverable": "toot:discoverable",
                "indexable": "toot:indexable",
                "manuallyApprovesFollowers": "as:manuallyApprovesFollowers",
                "mz": "https://mobilizon.org/ns#",
                "openness": "mz:openness",
                "sensitive": "as:sensitive",
                "webfinger": "https://purl.archive.org/socialweb/webfinger#webfinger"
            }
        ])
    );
    assert_eq!(group["type"], "Group");
    assert_eq!(group["id"], format!("https://{DOMAIN}/v/tv-musterdorf"));
    // §5.4: url is the web UI page ([web] club template), same host as id.
    assert_eq!(
        group["url"],
        format!("https://{DOMAIN}/verein/tv-musterdorf")
    );
    assert_eq!(group["preferredUsername"], "tv-musterdorf");
    // FEP-2c59
    assert_eq!(group["webfinger"], format!("tv-musterdorf@{DOMAIN}"));
    assert_eq!(group["name"], "TV Musterdorf 1890 e.V.");
    assert!(group["published"].is_string(), "published = created_at");
    assert_eq!(group["manuallyApprovesFollowers"], false);
    assert_eq!(group["discoverable"], true);
    assert_eq!(group["indexable"], true);
    assert_eq!(group["openness"], "invite_only");
    assert_eq!(
        group["inbox"],
        format!("https://{DOMAIN}/v/tv-musterdorf/inbox")
    );
    assert_eq!(
        group["outbox"],
        format!("https://{DOMAIN}/v/tv-musterdorf/outbox")
    );
    assert_eq!(
        group["followers"],
        format!("https://{DOMAIN}/v/tv-musterdorf/followers")
    );
    assert_eq!(
        group["following"],
        format!("https://{DOMAIN}/v/tv-musterdorf/following")
    );
    // The test club has no website/address/register: no attachment field.
    assert!(group.get("attachment").is_none(), "empty ones omitted");
    assert_eq!(
        group["endpoints"]["sharedInbox"],
        format!("https://{DOMAIN}/inbox")
    );
    assert_eq!(
        group["publicKey"]["id"],
        format!("https://{DOMAIN}/v/tv-musterdorf#main-key")
    );
    assert_eq!(
        group["publicKey"]["owner"],
        format!("https://{DOMAIN}/v/tv-musterdorf")
    );
    assert_eq!(group["publicKey"]["publicKeyPem"], "PUBLIC");
    // The test club has coordinates (49.23, 7.0) but no address: location as
    // Place, name = (empty) address line (§5.4.1 revision 3).
    assert_eq!(group["location"]["type"], "Place");
    assert_eq!(group["location"]["latitude"], 49.23);
    assert_eq!(group["location"]["longitude"], 7.0);
    assert!(
        group["location"].get("name").is_none(),
        "coordinates only: no empty Place name"
    );
    assert!(group["location"].get("address").is_none());
    // Coordinates are JSON floats: 7.0, never 7 (§5.4 [Conv: Mobilizon]).
    assert!(body.contains("\"longitude\":7.0"), "float, not int: {body}");
}

/// Spec: §5.4.1 – the Group `attachment` PropertyValues for website, address
/// and register, exactly like the spec example; values are escaped.
#[tokio::test]
async fn group_object_attachment_property_values() {
    let app = common::app().await;
    let keys = common::test_keypair();
    app.insert_club_full(&clubpub::db::actors::NewClub {
        slug: "tv-musterdorf",
        name: "TV Musterdorf 1890 e.V.",
        status: "active",
        // Plain-text source (§5.3); HTML is generated and escaped on output.
        summary: Some("Turnen & Handball <Kinder>"),
        category: Some("sports"),
        legal_form: Some("registered"),
        register_nr: Some("VR 1234"),
        register_court: Some("AG Saarbrücken"),
        website: Some("https://tv-musterdorf.example"),
        street: Some("Hauptstraße 5"),
        postal_code: Some("66123"),
        locality: Some("Musterdorf"),
        lat: Some(49.23),
        lon: Some(7.0),
        keys: &keys,
    })
    .await;

    let response = app
        .request(
            axum::http::Request::get("/v/tv-musterdorf")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let group = common::body_json(response).await;
    assert_eq!(
        group["attachment"],
        serde_json::json!([
            {
                "type": "PropertyValue",
                "name": "Webseite",
                "value": "<a href=\"https://tv-musterdorf.example\" rel=\"nofollow noopener noreferrer\">tv-musterdorf.example</a>"
            },
            { "type": "PropertyValue", "name": "Ort", "value": "Hauptstraße 5, 66123 Musterdorf" },
            { "type": "PropertyValue", "name": "Vereinsregister", "value": "VR 1234, AG Saarbrücken" }
        ])
    );
    assert_eq!(
        group["summary"],
        "<p>Turnen &amp; Handball &lt;Kinder&gt;</p>"
    );
    // §5.4.1 revision 3: location name = address line, address = PostalAddress
    // with region/country from [instance].
    assert_eq!(group["location"]["name"], "Hauptstraße 5, 66123 Musterdorf");
    assert_eq!(group["location"]["latitude"], 49.23);
    assert_eq!(group["location"]["longitude"], 7.0);
    assert_eq!(
        group["location"]["address"],
        serde_json::json!({
            "type": "PostalAddress",
            "streetAddress": "Hauptstraße 5",
            "postalCode": "66123",
            "addressLocality": "Musterdorf",
            "addressRegion": "Saarland",
            "addressCountry": "DE"
        })
    );
}

/// Spec: §5.4.1 revision 3 – `location` also for address-only clubs (no
/// coordinates): present with `name` = address line and `address`, but no
/// `latitude`/`longitude`.
#[tokio::test]
async fn group_location_for_address_only_club() {
    let app = common::app().await;
    let keys = common::test_keypair();
    app.insert_club_full(&clubpub::db::actors::NewClub {
        slug: "adress-club",
        name: "Adress-Verein",
        status: "active",
        summary: None,
        category: None,
        legal_form: None,
        register_nr: None,
        register_court: None,
        website: None,
        street: Some("Hauptstraße 5"),
        postal_code: Some("66123"),
        locality: Some("Musterdorf"),
        lat: None,
        lon: None,
        keys: &keys,
    })
    .await;

    let response = app
        .request(
            axum::http::Request::get("/v/adress-club")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let group = common::body_json(response).await;
    let location = &group["location"];
    assert_eq!(location["type"], "Place");
    assert_eq!(location["name"], "Hauptstraße 5, 66123 Musterdorf");
    assert!(location.get("latitude").is_none(), "no coords");
    assert!(location.get("longitude").is_none(), "no coords");
    assert_eq!(location["address"]["type"], "PostalAddress");
    assert_eq!(location["address"]["streetAddress"], "Hauptstraße 5");
    assert_eq!(location["address"]["addressRegion"], "Saarland");
    assert_eq!(location["address"]["addressCountry"], "DE");
}

/// Spec: §5.4.1 – attachment values are escaped (website link and text).
#[tokio::test]
async fn group_object_attachment_escapes_values() {
    let app = common::app().await;
    let keys = common::test_keypair();
    app.insert_club_full(&clubpub::db::actors::NewClub {
        slug: "evil-club",
        name: "Evil <script> Club",
        status: "active",
        summary: None,
        category: None,
        legal_form: None,
        register_nr: None,
        register_court: None,
        website: Some("https://evil.example/\"><script>alert(1)</script>"),
        street: Some("Hauptstraße <5> & Co."),
        postal_code: None,
        locality: None,
        lat: None,
        lon: None,
        keys: &keys,
    })
    .await;

    let response = app
        .request(
            axum::http::Request::get("/v/evil-club")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    let body = common::body_string(response).await;
    let group: serde_json::Value = serde_json::from_str(&body).expect("JSON");
    let website = &group["attachment"][0]["value"];
    let website = website.as_str().expect("string");
    assert!(website.contains("&quot;&gt;&lt;script&gt;"), "{website}");
    assert!(!website.contains("<script>"), "{website}");
    let address = group["attachment"][1]["value"].as_str().expect("string");
    assert_eq!(address, "Hauptstraße &lt;5&gt; &amp; Co.");
}

/// Spec: §5.2 content negotiation [Spec 3.2] – the AS2 `ld+json` profile in
/// the `Accept` header also yields AS2 JSON.
#[tokio::test]
async fn actor_fetch_returns_as2_for_ld_json_profile_accept() {
    let app = common::app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;

    let response = app
        .request(
            axum::http::Request::get("/v/tv-musterdorf")
                .header(
                    header::ACCEPT,
                    "application/ld+json; profile=\"https://www.w3.org/ns/activitystreams\"",
                )
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/activity+json"
    );
    let group = common::body_json(response).await;
    assert_eq!(group["type"], "Group");
}

/// Spec: §5.2 content negotiation [Spec 3.2], ADR 0009 – without an AS2
/// media type in `Accept` the backend answers `303 See Other` with
/// `Location` = the web UI club URL (`[web] base_url` + `club` template).
#[tokio::test]
async fn actor_fetch_redirects_browsers_to_web_ui() {
    let app = common::app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;

    for accept in [None, Some("text/html"), Some("application/json")] {
        let mut request = axum::http::Request::get("/v/tv-musterdorf")
            .body(axum::body::Body::empty())
            .unwrap();
        if let Some(accept) = accept {
            request
                .headers_mut()
                .insert(header::ACCEPT, accept.parse().unwrap());
        }
        let response = app.request(request).await;
        assert_eq!(
            response.status(),
            StatusCode::SEE_OTHER,
            "accept: {accept:?}"
        );
        assert_eq!(
            response.headers()[header::LOCATION],
            format!("https://{DOMAIN}/verein/tv-musterdorf")
        );
    }
}

/// Spec: §5.2 status table – unknown, pending and rejected clubs answer 404
/// for AS2 and browser requests alike.
#[tokio::test]
async fn actor_fetch_returns_404_for_unknown_pending_rejected() {
    let app = common::app().await;
    app.insert_club("pending-club", "Pending", "pending").await;
    app.insert_club("rejected-club", "Rejected", "rejected")
        .await;

    for slug in ["doesnotexist", "pending-club", "rejected-club"] {
        for accept in [None, Some(ACTIVITY_JSON)] {
            let mut request = axum::http::Request::get(format!("/v/{slug}"))
                .body(axum::body::Body::empty())
                .unwrap();
            if let Some(accept) = accept {
                request
                    .headers_mut()
                    .insert(header::ACCEPT, accept.parse().unwrap());
            }
            let response = app.request(request).await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{slug}");
        }
    }
}

/// Spec: §5.2 status table, revision 3 – a **suspended** club answers AS2
/// requests with `403` and a JSON error body, **no Tombstone** (a 410 would
/// make Mobilizon delete its copies; suspension is reversible, §5.11.5).
/// Browser requests still get `303` to the web UI.
#[tokio::test]
async fn actor_fetch_returns_403_for_suspended_club() {
    let app = common::app().await;
    app.insert_club("suspended-club", "Suspended", "suspended")
        .await;

    // AS2 request → 403 with JSON error, no Tombstone.
    let response = app
        .request(
            axum::http::Request::get("/v/suspended-club")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
    let body = common::body_json(response).await;
    assert_eq!(body["error"], "club_suspended");
    assert_ne!(body["type"], "Tombstone", "no Tombstone for suspended");

    // Browser request → 303 to the web UI.
    let response = app.get("/v/suspended-club").await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION],
        format!("https://{DOMAIN}/verein/suspended-club")
    );
}

/// Spec: §5.2 status table – a **deleted** club answers AS2 requests with
/// `410 Gone` and a `Tombstone` (`id`, `formerType: "Group"`), browser
/// requests with `303` to the web UI.
/// [Conv: Mobilizon re-fetches a deleted object and deletes its copy only
/// on 410/404]
#[tokio::test]
async fn actor_fetch_returns_410_tombstone_for_deleted_club() {
    let app = common::app().await;
    app.insert_club("deleted-club", "Deleted", "deleted").await;

    // AS2 request → 410 with Tombstone.
    let response = app
        .request(
            axum::http::Request::get("/v/deleted-club")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::GONE);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/activity+json"
    );
    let tombstone = common::body_json(response).await;
    assert_eq!(tombstone["type"], "Tombstone");
    assert_eq!(tombstone["id"], format!("https://{DOMAIN}/v/deleted-club"));
    assert_eq!(tombstone["formerType"], "Group");

    // Browser request → 303 to the web UI.
    let response = app.get("/v/deleted-club").await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION],
        format!("https://{DOMAIN}/verein/deleted-club")
    );
}

/// Spec: §5.2 – `GET /v/{slug}/followers` answers an `OrderedCollection` as
/// `application/activity+json` with `@context`, `type`, `id` and `totalItems`
/// only (no list, privacy); `totalItems` is the count from the `follower`
/// table.
#[tokio::test]
async fn followers_returns_ordered_collection_with_total_items_only() {
    let app = common::app().await;
    let actor_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, follow_activity_id)
         VALUES (?, 'https://mastodon.example/users/alice', 'https://mastodon.example/follows/1'),
                (?, 'https://mobilizon.example/groups/xy', 'https://mobilizon.example/follows/2')",
    )
    .bind(actor_id)
    .bind(actor_id)
    .execute(&app.state.db)
    .await
    .expect("insert followers");

    let response = app.get("/v/tv-musterdorf/followers").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/activity+json"
    );
    let collection = common::body_json(response).await;
    assert_eq!(collection["type"], "OrderedCollection");
    assert_eq!(
        collection["id"],
        format!("https://{DOMAIN}/v/tv-musterdorf/followers")
    );
    assert_eq!(collection["totalItems"], 2);
    assert!(
        collection.get("orderedItems").is_none(),
        "no list (privacy)"
    );
    assert!(collection.get("first").is_none(), "no list (privacy)");
}

/// Spec: §5.2 – `GET /v/{slug}/following`: clubs follow nobody, `totalItems`
/// is always 0.
#[tokio::test]
async fn following_returns_total_items_zero() {
    let app = common::app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;

    let response = app.get("/v/tv-musterdorf/following").await;
    assert_eq!(response.status(), StatusCode::OK);
    let collection = common::body_json(response).await;
    assert_eq!(collection["type"], "OrderedCollection");
    assert_eq!(
        collection["id"],
        format!("https://{DOMAIN}/v/tv-musterdorf/following")
    );
    assert_eq!(collection["totalItems"], 0);
    assert!(collection.get("orderedItems").is_none());
}

/// Spec: §5.2 status table for **all routes under `/v/{slug}`** (here the
/// protocol routes outbox, followers, following): active → `200`,
/// unknown/pending/rejected → `404`, suspended → `403`,
/// deleted → `410` with `Tombstone` (`formerType: "Group"`).
#[tokio::test]
async fn club_protocol_routes_follow_status_table() {
    let app = common::app().await;
    let states = [
        ("active-club", "active"),
        ("pending-club", "pending"),
        ("rejected-club", "rejected"),
        ("suspended-club", "suspended"),
        ("deleted-club", "deleted"),
    ];
    for (slug, status) in states {
        app.insert_club(slug, slug, status).await;
    }

    for (slug, status) in states {
        for route in ["/outbox", "/followers", "/following"] {
            let uri = format!("/v/{slug}{route}");
            let response = app.get(&uri).await;
            match status {
                "active" => {
                    assert_eq!(response.status(), StatusCode::OK, "{uri}");
                }
                "suspended" => assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri}"),
                "deleted" => {
                    assert_eq!(response.status(), StatusCode::GONE, "{uri}");
                    let tombstone = common::body_json(response).await;
                    assert_eq!(tombstone["type"], "Tombstone", "{uri}");
                    assert_eq!(tombstone["formerType"], "Group", "{uri}");
                }
                _ => assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}"),
            }
        }
    }

    // Unknown slug → 404 on every route.
    for route in ["/outbox", "/followers", "/following"] {
        let response = app.get(&format!("/v/doesnotexist{route}")).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{route}");
    }
}

/// Spec: §5.2 status table – feeds (`.ics`/`.rss`) answer `404` for every
/// non-active club before reaching the stub (`501` for an active club).
#[tokio::test]
async fn club_feeds_answer_404_for_non_active_clubs() {
    let app = common::app().await;
    let states = [
        ("active-club", "active"),
        ("pending-club", "pending"),
        ("rejected-club", "rejected"),
        ("suspended-club", "suspended"),
        ("deleted-club", "deleted"),
    ];
    for (slug, status) in states {
        app.insert_club(slug, slug, status).await;
    }

    for (slug, status) in states {
        for suffix in [".ics", ".rss"] {
            let uri = format!("/v/{slug}{suffix}");
            let response = app.get(&uri).await;
            if status == "active" {
                assert_eq!(response.status(), StatusCode::OK, "{uri}");
            } else {
                assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
            }
        }
    }
    let response = app.get("/v/doesnotexist.ics").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

/// Spec: §5.2 NodeInfo [Conv] – `/.well-known/nodeinfo` answers
/// `Content-Type: application/json` [Conv: Mobilizon rejects other types]
/// with two links: the 2.1 document and the FEP-2677 relay link.
#[tokio::test]
async fn nodeinfo_well_known_links_document_and_relay() {
    let app = common::app().await;
    let response = app.get("/.well-known/nodeinfo").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
    let doc = common::body_json(response).await;
    let links = doc["links"].as_array().expect("links array");
    assert_eq!(links.len(), 2);
    assert_eq!(
        links[0]["rel"],
        "http://nodeinfo.diaspora.software/ns/schema/2.1"
    );
    assert_eq!(links[0]["href"], format!("https://{DOMAIN}/nodeinfo/2.1"));
    // FEP-2677: the relay actor, so Mobilizon finds it.
    assert_eq!(
        links[1]["rel"],
        "https://www.w3.org/ns/activitystreams#Application"
    );
    assert_eq!(links[1]["href"], format!("https://{DOMAIN}/relay"));
}

/// Spec: §5.2 NodeInfo 2.1 [Conv] – software name `clubpub`, version of the
/// binary, protocol `activitypub`, `openRegistrations` = `[instance]
/// registration_open`, user count = active clubs.
#[tokio::test]
async fn nodeinfo_2_1_document_shape() {
    let app = common::app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.insert_club("pending-club", "Pending", "pending").await;

    let response = app.get("/nodeinfo/2.1").await;
    assert_eq!(response.status(), StatusCode::OK);
    let doc = common::body_json(response).await;
    assert_eq!(doc["version"], "2.1");
    assert_eq!(doc["software"]["name"], "clubpub");
    assert_eq!(doc["software"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(doc["protocols"], serde_json::json!(["activitypub"]));
    // `[instance] registration_open` (test config: true), §5.11.1.
    assert_eq!(doc["openRegistrations"], true);
    // Only the active club counts.
    assert_eq!(doc["usage"]["users"]["total"], 1);
}

/// Spec: §5.2, §5.11.1 – `openRegistrations` follows `[instance]
/// registration_open`, like `GET /api/v1/instance` and `auth/register`.
#[tokio::test]
async fn nodeinfo_open_registrations_follows_config() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut config = common::base_config(dir.path());
    config.instance.registration_open = false;
    let app = common::app_with_config(config).await;

    let response = app.get("/nodeinfo/2.1").await;
    assert_eq!(response.status(), StatusCode::OK);
    let doc = common::body_json(response).await;
    assert_eq!(doc["openRegistrations"], false);
}

/// Spec: §5.2, §5.4.2 – `GET /relay` with AS2 Accept serves the relay as
/// `Application` with `Content-Type: application/activity+json`.
#[tokio::test]
async fn relay_returns_application_as2() {
    let app = common::app().await;
    // The relay actor is created at startup (db::actors::ensure_relay).
    let response = app
        .request(
            axum::http::Request::get("/relay")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/activity+json"
    );
    let relay = common::body_json(response).await;
    assert_eq!(relay["type"], "Application");
    assert_eq!(relay["id"], format!("https://{DOMAIN}/relay"));
    assert_eq!(relay["preferredUsername"], "relay");
    assert_eq!(relay["manuallyApprovesFollowers"], false);
    assert_eq!(
        relay["endpoints"]["sharedInbox"],
        format!("https://{DOMAIN}/inbox")
    );
    assert!(relay["publicKey"]["publicKeyPem"].is_string());
}

/// Spec: §5.2, ADR 0009 – `GET /relay` with a browser Accept gets 303 to the
/// web UI base URL + `/`.
#[tokio::test]
async fn relay_redirects_browsers_to_web_ui_root() {
    let app = common::app().await;
    let response = app.get("/relay").await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION],
        format!("https://{DOMAIN}/")
    );
}

/// Spec: §5.4 – `location` as `Place` only if lat/lon exist.
#[tokio::test]
async fn actor_without_coordinates_has_no_location() {
    let app = common::app().await;
    let keys = common::test_keypair();
    app.insert_club_full(&clubpub::db::actors::NewClub {
        slug: "ohnehort",
        name: "Ohne Hort",
        status: "active",
        summary: None,
        category: None,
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
    })
    .await;

    let response = app
        .request(
            axum::http::Request::get("/v/ohnehort")
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let group = common::body_json(response).await;
    assert!(
        group.get("location").is_none(),
        "no location without lat/lon"
    );
}

/// Test infrastructure (spec §5.8: the fake replaces Mastodon/Mobilizon):
/// the fake remote server serves its `Person` actor as
/// `application/activity+json` and records a signed POST (draft-cavage
/// [Conv]) with all headers.
#[tokio::test]
async fn fake_remote_serves_actor_and_records_signed_post() {
    let fake = common::fake::start().await;

    // GET the actor.
    let client = reqwest::Client::new();
    let res = client
        .get(format!("{}/users/alice", fake.base_url))
        .header(header::ACCEPT, ACTIVITY_JSON)
        .send()
        .await
        .expect("fetch actor");
    assert_eq!(res.status(), reqwest::StatusCode::OK);
    assert_eq!(
        res.headers()[header::CONTENT_TYPE],
        "application/activity+json"
    );
    let actor: serde_json::Value = res.json().await.expect("actor json");
    assert_eq!(actor["type"], "Person");
    assert_eq!(actor["id"], fake.actor_id);
    assert_eq!(actor["inbox"], fake.inbox_url);
    assert_eq!(actor["endpoints"]["sharedInbox"], fake.shared_inbox_url);
    assert_eq!(actor["publicKey"]["publicKeyPem"], fake.keypair.public_key);

    // POST a signed activity to the shared inbox.
    let body = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/follows/1", fake.base_url),
        "type": "Follow",
        "actor": fake.actor_id,
        "object": "https://vereine.example/v/tv-musterdorf",
    })
    .to_string();
    let (host, path) = common::fake::split_url(&fake.shared_inbox_url);
    let key_id = format!("{}#main-key", fake.actor_id);
    let request = common::fake::signed_post(
        &path,
        &host,
        body.as_bytes(),
        &fake.keypair.private_key,
        &key_id,
    );
    let res = common::fake::send(request, &fake.base_url).await;
    assert_eq!(res.status(), reqwest::StatusCode::ACCEPTED);

    let received = fake.received.lock().expect("lock").clone();
    assert_eq!(received.len(), 1);
    let recorded = &received[0];
    assert_eq!(recorded.method, "POST");
    assert_eq!(recorded.uri, "/inbox");
    assert!(recorded
        .headers
        .get("signature")
        .expect("signature header")
        .to_str()
        .expect("str")
        .contains("rsa-sha256"));
    assert!(recorded
        .headers
        .get("digest")
        .expect("digest")
        .to_str()
        .expect("str")
        .starts_with("SHA-256="));
    let recorded_body: serde_json::Value =
        serde_json::from_slice(&recorded.body).expect("recorded json");
    assert_eq!(recorded_body["type"], "Follow");
}

/// Spec: §5.12, §5.5.4 step 1, §5.11.5 – the federation `UrlVerifier`
/// rejects blocked domains (exact host and subdomains) and allows others.
#[tokio::test]
async fn url_verifier_rejects_blocked_domains() {
    use activitypub_federation::config::UrlVerifier;
    use clubpub::db::blocks::insert_domain_block;
    use clubpub::federation::verifier::ClubUrlVerifier;
    use url::Url;

    let app = common::app().await;
    let verifier = ClubUrlVerifier::new(app.state.db.clone());
    let ok = Url::parse("https://mastodon.example/users/alice").unwrap();
    let other = Url::parse("https://mobilizon.example/relay").unwrap();
    assert!(verifier.verify(&ok).await.is_ok());
    assert!(verifier.verify(&other).await.is_ok());

    insert_domain_block(&app.state.db, "mastodon.example", Some("spam"), None, None)
        .await
        .unwrap();
    assert!(verifier.verify(&ok).await.is_err());
    let sub = Url::parse("https://a.b.mastodon.example/users/alice").unwrap();
    assert!(verifier.verify(&sub).await.is_err());
    assert!(verifier.verify(&other).await.is_ok());
}

// ---------------------------------------------------------------------------
// Receive pipeline (spec §5.5.4): signed requests accepted (202), unsigned or
// badly signed rejected (401), limits and status table enforced.
// Tests run with `debug = true`, so the fake remote server on `localhost`
// is reachable (§5.12) and the base URL is `http://vereine.example`.
// ---------------------------------------------------------------------------

const DEBUG_CLUB: &str = "http://vereine.example/v/tv-musterdorf";

fn follow_json(fake: &common::fake::FakeRemote, club: &str, n: u64) -> String {
    serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/activities/follow/{n}", fake.base_url),
        "type": "Follow",
        "actor": fake.actor_id,
        "object": club,
    })
    .to_string()
}

fn signed_follow(
    fake: &common::fake::FakeRemote,
    path: &str,
    body: &str,
) -> axum::http::Request<axum::body::Body> {
    let key_id = format!("{}#main-key", fake.actor_id);
    common::fake::signed_post(
        path,
        DOMAIN,
        body.as_bytes(),
        &fake.keypair.private_key,
        &key_id,
    )
}

/// Spec: §5.5.4 steps 4–8, §5.8 AC-01/AC-14 – a correctly signed Follow is
/// accepted with 202, stored once in `received_activity` + `inbox_queue`,
/// and the remote actor is cached in `remote_actor`; a duplicate id is
/// answered 202 but stored only once (step 7).
#[tokio::test]
async fn inbox_accepts_signed_follow_and_stores_it_once() {
    let app = common::debug_app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let fake = common::fake::start().await;
    let body = follow_json(&fake, DEBUG_CLUB, 1);

    for attempt in 1..=2 {
        let response = app
            .request(signed_follow(&fake, "/v/tv-musterdorf/inbox", &body))
            .await;
        assert_eq!(response.status(), StatusCode::ACCEPTED, "attempt {attempt}");
    }

    let (queue,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM inbox_queue")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(queue, 1, "duplicate stored only once");
    let (received,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM received_activity")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(received, 1);
    let (target,): (Option<i64>,) = sqlx::query_as("SELECT target_actor_id FROM inbox_queue")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert!(target.is_some(), "club inbox sets target_actor_id");
    // The library fetched the actor → remote_actor row exists.
    let (remote,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM remote_actor WHERE id = ?")
        .bind(&fake.actor_id)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(remote, 1);

    // Shared and relay inbox accept the same activity as well (202, queued
    // with NULL / relay target).
    let response = app
        .request(signed_follow(
            &fake,
            "/inbox",
            &follow_json(&fake, DEBUG_CLUB, 2),
        ))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let (target,): (Option<i64>,) = sqlx::query_as(
        "SELECT target_actor_id FROM inbox_queue WHERE activity_json LIKE '%follow/2%'",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!(target, None, "shared inbox: NULL target");
    let response = app
        .request(signed_follow(
            &fake,
            "/relay/inbox",
            &follow_json(&fake, "http://vereine.example/relay", 3),
        ))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
}

/// Spec: §5.5.4 steps 1–2, §5.12, §5.8 AC-09/AC-14 – body limit 413, id/actor
/// host mismatch 400, blocked domain 403 (keyId host), clock skew 401,
/// badly signed 401.
#[tokio::test]
async fn inbox_enforces_limits_blocks_skew_and_signature() {
    use clubpub::db::blocks::insert_domain_block;

    let app = common::debug_app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let fake = common::fake::start().await;

    // 413: body larger than 200 KiB (§5.12) – even before the signature.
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

    // 400: host of id ≠ host of actor.
    let body = serde_json::json!({
        "id": "https://other.example/follows/1",
        "type": "Follow",
        "actor": fake.actor_id,
        "object": DEBUG_CLUB,
    })
    .to_string();
    let response = app.request(signed_follow(&fake, "/inbox", &body)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // 400: missing type.
    let body = serde_json::json!({
        "id": format!("{}/activities/x", fake.base_url),
        "actor": fake.actor_id,
        "object": DEBUG_CLUB,
    })
    .to_string();
    let response = app.request(signed_follow(&fake, "/inbox", &body)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // 401: Date two hours in the past (§5.5.4 step 4, ±1 h window).
    let body = follow_json(&fake, DEBUG_CLUB, 10);
    let key_id = format!("{}#main-key", fake.actor_id);
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 3600);
    let response = app
        .request(common::fake::signed_post_with_date(
            "/inbox",
            DOMAIN,
            body.as_bytes(),
            &fake.keypair.private_key,
            &key_id,
            old,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    // 401: valid format but signed with the wrong key (signature mismatch,
    // actor cached → no forced refetch within 5 min → 401).
    let other_keys =
        activitypub_federation::http_signatures::generate_actor_keypair().expect("keypair");
    let body = follow_json(&fake, DEBUG_CLUB, 11);
    let response = app
        .request(common::fake::signed_post(
            "/inbox",
            DOMAIN,
            body.as_bytes(),
            &other_keys.private_key,
            &key_id,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    // 403: keyId host on the domain blocklist → rejected before body read.
    insert_domain_block(&app.state.db, "localhost", Some("spam"), None, None)
        .await
        .unwrap();
    let body = follow_json(&fake, DEBUG_CLUB, 12);
    let response = app.request(signed_follow(&fake, "/inbox", &body)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

/// Spec: §5.5.4 step 3 – an unknown actor deleting itself gets 202 without
/// any fetch (the fake server would answer 404; `remote_actor` stays empty).
#[tokio::test]
async fn inbox_unknown_self_delete_returns_202_without_fetch() {
    let app = common::debug_app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let fake = common::fake::start().await;

    let bob = format!("{}/users/bob", fake.base_url);
    let body = serde_json::json!({
        "id": format!("{}/activities/delete/1", fake.base_url),
        "type": "Delete",
        "actor": bob,
        "object": bob,
    })
    .to_string();
    let key_id = format!("{}#main-key", fake.actor_id);
    let response = app
        .request(common::fake::signed_post(
            "/inbox",
            DOMAIN,
            body.as_bytes(),
            &fake.keypair.private_key,
            &key_id,
        ))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let (remote,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM remote_actor")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(remote, 0, "no fetch for unknown self-Delete");
    // Nothing queued (step 3 discards before step 8).
    let (queue,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM inbox_queue")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(queue, 0);
}

/// Spec: §5.2 status table on `POST /v/{slug}/inbox` – applied before the
/// signature check: suspended → 403, deleted → 410, pending → 404,
/// unknown → 404.
#[tokio::test]
async fn club_inbox_applies_status_table_before_signature() {
    let app = common::debug_app().await;
    app.insert_club("tv-aktiv", "Aktiv", "active").await;
    app.insert_club("tv-suspended", "Suspended", "suspended")
        .await;
    app.insert_club("tv-deleted", "Deleted", "deleted").await;
    app.insert_club("tv-pending", "Pending", "pending").await;

    let body = serde_json::json!({
        "id": "https://mastodon.example/follows/1",
        "type": "Follow",
        "actor": "https://mastodon.example/users/alice",
        "object": DEBUG_CLUB,
    })
    .to_string();
    // Unsigned is enough: the status table runs first.
    for (slug, expected) in [
        ("tv-aktiv", StatusCode::UNAUTHORIZED), // active → pipeline → 401 (no signature)
        ("tv-suspended", StatusCode::FORBIDDEN),
        ("tv-deleted", StatusCode::GONE),
        ("tv-pending", StatusCode::NOT_FOUND),
        ("tv-unknown", StatusCode::NOT_FOUND),
    ] {
        let response = app
            .request(
                Request::post(format!("/v/{slug}/inbox"))
                    .header(header::CONTENT_TYPE, ACTIVITY_JSON)
                    .body(Body::from(body.clone()))
                    .unwrap(),
            )
            .await;
        assert_eq!(response.status(), expected, "{slug}");
    }
}

// ---------------------------------------------------------------------------
// Inbound worker (spec §5.5.4 step 8, ADR 0010): Follow → follower +
// Accept job, Undo → delete, Update → remote_actor, Delete → purge,
// everything else discarded; failures retried per schedule.
// ---------------------------------------------------------------------------

/// Runs one inbound worker pass over the due queue entries.
async fn process_once(app: &common::TestApp) {
    let data = app.federation.to_request_data();
    clubpub::federation::activities::process_pending(&data)
        .await
        .expect("process_pending");
}

async fn post_signed(
    app: &common::TestApp,
    fake: &common::fake::FakeRemote,
    path: &str,
    body: &str,
) -> StatusCode {
    let key_id = format!("{}#main-key", fake.actor_id);
    app.request(common::fake::signed_post(
        path,
        DOMAIN,
        body.as_bytes(),
        &fake.keypair.private_key,
        &key_id,
    ))
    .await
    .status()
}

/// Spec: §5.5.1 Follow, §5.5.4 step 8 – a signed Follow to a club (and to the
/// relay) is stored as `follower` with the inboxes, answered with an
/// `Accept{object: embedded Follow}` delivery job to the personal inbox, and
/// the queue entry is marked `done`.
#[tokio::test]
async fn inbound_worker_follow_creates_follower_and_accept_job() {
    use clubpub::db::models::{DeliveryJob, Follower};

    let app = common::debug_app().await;
    let club_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let fake = common::fake::start().await;

    // Follow the club and the relay.
    let body = follow_json(&fake, DEBUG_CLUB, 1);
    assert_eq!(
        post_signed(&app, &fake, "/v/tv-musterdorf/inbox", &body).await,
        StatusCode::ACCEPTED
    );
    let relay_ap = "http://vereine.example/relay";
    let body = follow_json(&fake, relay_ap, 2);
    assert_eq!(
        post_signed(&app, &fake, "/relay/inbox", &body).await,
        StatusCode::ACCEPTED
    );

    process_once(&app).await;

    let follower = sqlx::query_as::<_, Follower>(
        "SELECT * FROM follower WHERE local_actor_id = ? AND remote_actor_id = ?",
    )
    .bind(club_id)
    .bind(&fake.actor_id)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!(follower.inbox.as_deref(), Some(fake.inbox_url.as_str()));
    assert_eq!(
        follower.shared_inbox.as_deref(),
        Some(fake.shared_inbox_url.as_str())
    );
    assert_eq!(
        follower.follow_activity_id,
        format!("{}/activities/follow/1", fake.base_url)
    );

    // Relay follower too.
    let (relay_followers,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM follower f JOIN actor a ON a.id = f.local_actor_id WHERE a.slug = 'relay' AND f.remote_actor_id = ?")
            .bind(&fake.actor_id)
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(relay_followers, 1);

    // One Accept delivery job per follow, to the personal inbox, signed by
    // the local actor, with the embedded Follow as object.
    let jobs = sqlx::query_as::<_, DeliveryJob>("SELECT * FROM delivery_job ORDER BY id")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    assert_eq!(jobs.len(), 2);
    let job = &jobs[0];
    assert_eq!(job.actor_id, club_id);
    assert_eq!(job.inbox_url, fake.inbox_url);
    assert_eq!(job.host.as_deref(), Some("localhost"));
    let accept_id = job.activity_id.clone().expect("activity_id");
    assert!(accept_id.starts_with("http://vereine.example/v/tv-musterdorf#accept-"));
    let payload: serde_json::Value = serde_json::from_str(&job.payload).unwrap();
    assert_eq!(payload["type"], "Accept");
    assert_eq!(payload["actor"], DEBUG_CLUB);
    assert_eq!(payload["object"]["type"], "Follow");
    assert_eq!(
        payload["object"]["id"],
        format!("{}/activities/follow/1", fake.base_url)
    );
    assert_eq!(payload["to"], serde_json::json!([fake.actor_id]));

    // Queue entries done.
    let (pending,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM inbox_queue WHERE status != 'done'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(pending, 0);
}

/// Spec: §5.5.1 Undo{Follow} – the follower row is deleted.
#[tokio::test]
async fn inbound_worker_undo_removes_follower() {
    let app = common::debug_app().await;
    let club_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let fake = common::fake::start().await;

    let body = follow_json(&fake, DEBUG_CLUB, 1);
    assert_eq!(
        post_signed(&app, &fake, "/v/tv-musterdorf/inbox", &body).await,
        StatusCode::ACCEPTED
    );
    process_once(&app).await;

    let undo = serde_json::json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/activities/undo/1", fake.base_url),
        "type": "Undo",
        "actor": fake.actor_id,
        "object": serde_json::from_str::<serde_json::Value>(&body).unwrap(),
    })
    .to_string();
    assert_eq!(
        post_signed(&app, &fake, "/v/tv-musterdorf/inbox", &undo).await,
        StatusCode::ACCEPTED
    );
    process_once(&app).await;

    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM follower WHERE local_actor_id = ?")
        .bind(club_id)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

/// Spec: §5.5.1 Update/Delete of a remote actor – `Update` updates the known
/// `remote_actor`, self-`Delete` purges its follower rows and its row.
#[tokio::test]
async fn inbound_worker_update_and_delete_remote_actor() {
    let app = common::debug_app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let fake = common::fake::start().await;

    // Populate remote_actor + follower via a Follow.
    let body = follow_json(&fake, DEBUG_CLUB, 1);
    assert_eq!(
        post_signed(&app, &fake, "/inbox", &body).await,
        StatusCode::ACCEPTED
    );
    process_once(&app).await;

    // Update with embedded actor JSON (name changed).
    let actor_json = serde_json::json!({
        "id": fake.actor_id,
        "type": "Person",
        "preferredUsername": "alice",
        "name": "Alice Changed",
        "inbox": fake.inbox_url,
        "publicKey": {
            "id": format!("{}#main-key", fake.actor_id),
            "owner": fake.actor_id,
            "publicKeyPem": fake.keypair.public_key,
        },
    });
    let update = serde_json::json!({
        "id": format!("{}/activities/update/1", fake.base_url),
        "type": "Update",
        "actor": fake.actor_id,
        "object": actor_json,
    })
    .to_string();
    assert_eq!(
        post_signed(&app, &fake, "/inbox", &update).await,
        StatusCode::ACCEPTED
    );
    process_once(&app).await;
    let (name,): (Option<String>,) = sqlx::query_as("SELECT name FROM remote_actor WHERE id = ?")
        .bind(&fake.actor_id)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(name.as_deref(), Some("Alice Changed"));

    // Self-Delete purges follower + remote_actor.
    let delete = serde_json::json!({
        "id": format!("{}/activities/delete/1", fake.base_url),
        "type": "Delete",
        "actor": fake.actor_id,
        "object": fake.actor_id,
    })
    .to_string();
    assert_eq!(
        post_signed(&app, &fake, "/inbox", &delete).await,
        StatusCode::ACCEPTED
    );
    process_once(&app).await;
    let (remote,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM remote_actor WHERE id = ?")
        .bind(&fake.actor_id)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let (followers,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM follower WHERE remote_actor_id = ?")
            .bind(&fake.actor_id)
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(remote, 0);
    assert_eq!(followers, 0);
}

/// Spec: §5.5.1 – anything else is discarded (queue entry done, no side
/// effects); a failing handler is retried, not failed immediately.
#[tokio::test]
async fn inbound_worker_discards_unknown_and_retries_failures() {
    let app = common::debug_app().await;
    app.insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let fake = common::fake::start().await;

    // Announce → discarded, queue done.
    let announce = serde_json::json!({
        "id": format!("{}/activities/announce/1", fake.base_url),
        "type": "Announce",
        "actor": fake.actor_id,
        "object": "http://vereine.example/e/some-uuid",
    })
    .to_string();
    assert_eq!(
        post_signed(&app, &fake, "/inbox", &announce).await,
        StatusCode::ACCEPTED
    );

    // Follow whose actor is NOT in remote_actor and not fetchable with a valid
    // signature → handler error → retry scheduled (attempts 1, still
    // pending, next_attempt_at ≈ now + 60 s).
    let other_keys =
        activitypub_federation::http_signatures::generate_actor_keypair().expect("keypair");
    let key_id = format!("{}#main-key", fake.actor_id);
    let body = follow_json(&fake, DEBUG_CLUB, 99);
    let response = app
        .request(common::fake::signed_post(
            "/inbox",
            DOMAIN,
            body.as_bytes(),
            &other_keys.private_key,
            &key_id,
        ))
        .await;
    // Wrong key → 401 at receive, never queued. So craft a queued entry
    // directly instead: handler fails because remote_actor is missing.
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    // Actor carol is unknown to remote_actor → the Follow handler fails →
    // retry scheduled (attempts 1, still pending).
    let carol = format!("{}/users/carol", fake.base_url);
    sqlx::query("INSERT INTO inbox_queue (activity_json) VALUES (?)")
        .bind(
            serde_json::json!({
                "id": format!("{}/activities/follow/100", fake.base_url),
                "type": "Follow",
                "actor": carol,
                "object": DEBUG_CLUB,
            })
            .to_string(),
        )
        .execute(&app.state.db)
        .await
        .unwrap();

    process_once(&app).await;
    let (status, attempts): (String, i64) = sqlx::query_as(
        "SELECT status, attempts FROM inbox_queue WHERE activity_json LIKE '%follow/100%'",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!(status, "pending");
    assert_eq!(attempts, 1, "first failure schedules a retry");
    let (next,): (String,) = sqlx::query_as(
        "SELECT next_attempt_at FROM inbox_queue WHERE activity_json LIKE '%follow/100%'",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    assert!(next > now, "next_attempt_at in the future: {next} vs {now}");

    // The Announce entry is done.
    let (done,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM inbox_queue WHERE status = 'done'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(done, 1);
}

/// Spec: §5.6 Delivery – the worker classifies responses per the §5.6 table:
/// 5xx → retry (attempts + 1, pending), 410 → failed + the actor's follower
/// rows with that personal inbox are deleted, 429 → retry honoring
/// `Retry-After`, 2xx → done.
#[tokio::test]
async fn delivery_worker_classifies_retries_and_purges_on_410() {
    use clubpub::db::models::DeliveryJob;
    use clubpub::db::queue::enqueue_delivery_job;

    let app = common::debug_app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let fake = common::fake::start().await;
    let payload = r#"{"type":"Accept","actor":"http://vereine.example/v/tv-musterdorf"}"#;

    async fn run_once(app: &common::TestApp) {
        let data = app.federation.to_request_data();
        clubpub::delivery::worker::process_due_jobs(&data)
            .await
            .expect("process_due_jobs");
    }
    async fn job(app: &common::TestApp) -> DeliveryJob {
        sqlx::query_as::<_, DeliveryJob>("SELECT * FROM delivery_job ORDER BY id DESC LIMIT 1")
            .fetch_one(&app.state.db)
            .await
            .unwrap()
    }

    // 500 → retry: still pending, attempts = 1 (claim), next_attempt_at in
    // the future (schedule: attempt 2 after 1 min).
    let inbox_500 = format!("{}/fail/500", fake.base_url);
    enqueue_delivery_job(
        &app.state.db,
        club_id,
        "http://vereine.example/v/tv-musterdorf#a1",
        &inbox_500,
        payload,
    )
    .await
    .unwrap();
    run_once(&app).await;
    let j = job(&app).await;
    assert_eq!(j.status, "pending");
    assert_eq!(j.attempts, 1);
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    assert!(
        j.next_attempt_at > now,
        "retry scheduled: {}",
        j.next_attempt_at
    );
    assert!(j.last_error.is_some());

    // 429 with Retry-After: 120 → retry at ≈ now + 120 s.
    let inbox_429 = format!("{}/fail/429", fake.base_url);
    enqueue_delivery_job(
        &app.state.db,
        club_id,
        "http://vereine.example/v/tv-musterdorf#a2",
        &inbox_429,
        payload,
    )
    .await
    .unwrap();
    run_once(&app).await;
    let j = job(&app).await;
    assert_eq!(j.status, "pending");
    let next = chrono::DateTime::parse_from_rfc3339(&j.next_attempt_at)
        .unwrap()
        .with_timezone(&chrono::Utc);
    let now = chrono::Utc::now();
    let wait = (next - now).num_seconds();
    assert!(
        (100..=130).contains(&wait),
        "Retry-After 120 honored (±jitter-free): {wait}s"
    );

    // 410 from a personal inbox → failed + follower rows with that inbox
    // deleted.
    let inbox_410 = format!("{}/fail/410", fake.base_url);
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, shared_inbox, follow_activity_id)
         VALUES (?, ?, ?, NULL, 'https://localhost/x/follows/1')",
    )
    .bind(club_id)
    .bind("http://localhost/users/gone")
    .bind(&inbox_410)
    .execute(&app.state.db)
    .await
    .unwrap();
    enqueue_delivery_job(
        &app.state.db,
        club_id,
        "http://vereine.example/v/tv-musterdorf#a3",
        &inbox_410,
        payload,
    )
    .await
    .unwrap();
    run_once(&app).await;
    let j = job(&app).await;
    assert_eq!(j.status, "failed");
    let (followers,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM follower WHERE inbox = ?")
        .bind(&inbox_410)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(followers, 0, "410 from a personal inbox purges the follows");

    // 400 → failed permanently (no retry).
    let inbox_400 = format!("{}/fail/400", fake.base_url);
    enqueue_delivery_job(
        &app.state.db,
        club_id,
        "http://vereine.example/v/tv-musterdorf#a4",
        &inbox_400,
        payload,
    )
    .await
    .unwrap();
    run_once(&app).await;
    let j = job(&app).await;
    assert_eq!(j.status, "failed");

    // 202 → done.
    enqueue_delivery_job(
        &app.state.db,
        club_id,
        "http://vereine.example/v/tv-musterdorf#a5",
        &fake.inbox_url,
        payload,
    )
    .await
    .unwrap();
    run_once(&app).await;
    let j = job(&app).await;
    assert_eq!(j.status, "done");
    // The fake server recorded the delivery, signed with the club key.
    assert_eq!(fake.received.lock().expect("lock").len(), 1);
}

/// Spec: §5.6 host health (recovery, recipients) – a validly signed inbound
/// request from a degraded or unavailable host clears its state and
/// releases its waiting jobs; while a host is unavailable, no new delivery
/// jobs are created for it.
#[tokio::test]
async fn host_health_inbound_recovery_and_no_jobs_for_unavailable_hosts() {
    use clubpub::db::hosts;

    let app = common::debug_app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let fake = common::fake::start().await;
    let db = &app.state.db;
    let data = app.federation.to_request_data();

    // A follower on the fake host; the host is degraded and unavailable.
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, shared_inbox, follow_activity_id)
         VALUES (?, ?, ?, ?, 'http://localhost/x/follows/1')",
    )
    .bind(club_id)
    .bind(&fake.actor_id)
    .bind(&fake.inbox_url)
    .bind(&fake.shared_inbox_url)
    .execute(db)
    .await
    .unwrap();
    for _ in 0..hosts::DEGRADED_AFTER {
        hosts::record_failure(db, "localhost", "2026-12-01T10:00:00Z")
            .await
            .unwrap();
    }
    hosts::record_failure(db, "localhost", "2026-12-10T10:00:00Z")
        .await
        .unwrap();
    assert!(hosts::host_unavailable(db, "localhost").await.unwrap());

    // No new jobs for an unavailable host.
    let club = clubpub::db::actors::find_actor_by_id(db, club_id)
        .await
        .unwrap()
        .unwrap();
    let activity = serde_json::json!({"id": format!("{DEBUG_CLUB}#update-1"), "type": "Update"});
    let created =
        clubpub::federation::activities::enqueue_activity(&data, &club, &activity, &[club_id])
            .await
            .unwrap();
    assert_eq!(created, 0, "unavailable host gets no new jobs");

    // A waiting job from before; then a validly signed inbound request.
    clubpub::db::queue::enqueue_delivery_job(
        db,
        club_id,
        &format!("{DEBUG_CLUB}#old"),
        &fake.shared_inbox_url,
        "{}",
    )
    .await
    .unwrap();
    let body = follow_json(&fake, DEBUG_CLUB, 1);
    let response = app
        .request(signed_follow(&fake, "/v/tv-musterdorf/inbox", &body))
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let health = hosts::find(db, "localhost").await.unwrap().unwrap();
    assert_eq!(health.consecutive_failures, 0);
    assert!(health.unavailable_since.is_none() && health.next_probe_at.is_none());
    let (next,): (String,) = sqlx::query_as("SELECT next_attempt_at FROM delivery_job")
        .fetch_one(db)
        .await
        .unwrap();
    let wait = (chrono::DateTime::parse_from_rfc3339(&next)
        .unwrap()
        .with_timezone(&chrono::Utc)
        - chrono::Utc::now())
    .num_seconds();
    assert!(
        (-1..=600).contains(&wait),
        "released within 10 min: {wait}s"
    );

    // Recovered: new jobs are created again.
    let created =
        clubpub::federation::activities::enqueue_activity(&data, &club, &activity, &[club_id])
            .await
            .unwrap();
    assert_eq!(created, 1);
}

// ---------------------------------------------------------------------------
// GET /e/{uuid} (spec §5.2 status table + content negotiation)
// ---------------------------------------------------------------------------

async fn insert_event_raw(app: &common::TestApp, club_id: i64, uuid: &str, deleted: Option<&str>) {
    sqlx::query(
        "INSERT INTO event (uuid, actor_id, name, start_time, end_time, location_name, locality, lat, lon)
         VALUES (?, ?, 'Kinderturnen', '2027-01-15T16:00:00Z', '2027-01-15T17:00:00Z', 'Turnhalle', 'Musterdorf', 49.23, 7.0)",
    )
    .bind(uuid)
    .bind(club_id)
    .execute(&app.state.db)
    .await
    .unwrap();
    if let Some(d) = deleted {
        sqlx::query("UPDATE event SET deleted = ? WHERE uuid = ?")
            .bind(d)
            .bind(uuid)
            .execute(&app.state.db)
            .await
            .unwrap();
    }
}

/// Spec: §5.2 status table for `/e/{uuid}`, §5.4.3 – active club + live
/// event: AS2 → 200 Event with activity+json, browser → 303 to the web UI
/// event URL; unknown uuid / pending club → 404; suspended club → AS2 403
/// `club_suspended` + browser 303; deleted club / deleted event → AS2 410
/// Tombstone (`formerType: "Event"`) + browser 303.
#[tokio::test]
async fn event_route_status_table_and_negotiation() {
    async fn get_as2(app: &common::TestApp, uuid: &str) -> axum::response::Response<Body> {
        app.request(
            Request::get(format!("/e/{uuid}"))
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }
    async fn get_browser(app: &common::TestApp, uuid: &str) -> axum::response::Response<Body> {
        app.get(&format!("/e/{uuid}")).await
    }

    let app = common::app().await;
    let active = app.insert_club("tv-aktiv", "Aktiv", "active").await;
    let suspended = app.insert_club("tv-susp", "Suspended", "suspended").await;
    let deleted = app.insert_club("tv-del", "Deleted", "deleted").await;
    let pending = app.insert_club("tv-pend", "Pending", "pending").await;
    insert_event_raw(&app, active, "uuid-live", None).await;
    insert_event_raw(&app, active, "uuid-deleted", Some("2026-12-15T10:00:00Z")).await;
    insert_event_raw(&app, suspended, "uuid-susp", None).await;
    insert_event_raw(&app, deleted, "uuid-delclub", None).await;
    insert_event_raw(&app, pending, "uuid-pend", None).await;

    // active + live: AS2 200 Event, browser 303 to the web UI URL.
    let response = get_as2(&app, "uuid-live").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/activity+json"
    );
    let event = common::body_json(response).await;
    assert_eq!(event["type"], "Event");
    assert_eq!(event["id"], "https://vereine.example/e/uuid-live");
    assert_eq!(event["name"], "Kinderturnen");
    assert!(event["summary"].as_str().unwrap().contains("📅"));
    let response = get_browser(&app, "uuid-live").await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION],
        "https://vereine.example/termin/uuid-live"
    );

    // unknown uuid → 404 for both.
    assert_eq!(
        get_as2(&app, "uuid-unknown").await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get_browser(&app, "uuid-unknown").await.status(),
        StatusCode::NOT_FOUND
    );

    // pending club → 404 for both.
    assert_eq!(
        get_as2(&app, "uuid-pend").await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get_browser(&app, "uuid-pend").await.status(),
        StatusCode::NOT_FOUND
    );

    // suspended club → AS2 403 with JSON error club_suspended; browser 303.
    let response = get_as2(&app, "uuid-susp").await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = common::body_json(response).await;
    assert_eq!(body["error"], "club_suspended");
    assert_eq!(
        get_browser(&app, "uuid-susp").await.status(),
        StatusCode::SEE_OTHER
    );

    // deleted event of an active club → AS2 410 Tombstone; browser 303.
    let response = get_as2(&app, "uuid-deleted").await;
    assert_eq!(response.status(), StatusCode::GONE);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/activity+json"
    );
    let tomb = common::body_json(response).await;
    assert_eq!(tomb["type"], "Tombstone");
    assert_eq!(tomb["formerType"], "Event");
    assert_eq!(tomb["id"], "https://vereine.example/e/uuid-deleted");
    assert_eq!(tomb["deleted"], "2026-12-15T10:00:00Z");
    assert_eq!(
        get_browser(&app, "uuid-deleted").await.status(),
        StatusCode::SEE_OTHER
    );

    // deleted club → AS2 410 Tombstone; browser 303.
    let response = get_as2(&app, "uuid-delclub").await;
    assert_eq!(response.status(), StatusCode::GONE);
    let tomb = common::body_json(response).await;
    assert_eq!(tomb["type"], "Tombstone");
    assert_eq!(tomb["formerType"], "Event");
    assert_eq!(
        get_browser(&app, "uuid-delclub").await.status(),
        StatusCode::SEE_OTHER
    );
}

/// Spec: §5.2, §5.4.5, §5.5.3 – `GET /relay/outbox` is an `OrderedCollection`
/// with `totalItems` and `first`; `?page=1` is an `OrderedCollectionPage`
/// whose `orderedItems` are the relay's `Announce` activities (by URI) of
/// upcoming public events; invalid pages → 404.
#[tokio::test]
async fn relay_outbox_paged_announces_of_upcoming_public_events() {
    let app = common::app().await;
    let club = app
        .insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    insert_event_raw(&app, club, "uuid-upcoming", None).await;
    insert_event_raw(&app, club, "uuid-deleted", Some("2026-12-15T10:00:00Z")).await;
    // A past event is not upcoming (§5.9.2 window).
    sqlx::query(
        "INSERT INTO event (uuid, actor_id, name, start_time) VALUES ('uuid-past', ?, 'Alt', '2000-01-01T10:00:00Z')",
    )
    .bind(club)
    .execute(&app.state.db)
    .await
    .unwrap();

    // Collection document.
    let response = app.get("/relay/outbox").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/activity+json"
    );
    let collection = common::body_json(response).await;
    assert_eq!(collection["type"], "OrderedCollection");
    assert_eq!(collection["id"], "https://vereine.example/relay/outbox");
    assert_eq!(collection["totalItems"], 1, "only the upcoming live event");
    assert_eq!(
        collection["first"],
        "https://vereine.example/relay/outbox?page=1"
    );

    // First page: one Announce with the event by URI.
    let response = app.get("/relay/outbox?page=1").await;
    assert_eq!(response.status(), StatusCode::OK);
    let page = common::body_json(response).await;
    assert_eq!(page["type"], "OrderedCollectionPage");
    assert_eq!(page["id"], "https://vereine.example/relay/outbox?page=1");
    assert_eq!(page["partOf"], "https://vereine.example/relay/outbox");
    assert!(page.get("prev").is_none(), "first page has no prev");
    assert!(page.get("next").is_none(), "single page has no next");
    let items = page["orderedItems"].as_array().expect("orderedItems");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["type"], "Announce");
    assert_eq!(
        items[0]["id"],
        "https://vereine.example/relay/announces/uuid-upcoming"
    );
    assert_eq!(items[0]["actor"], "https://vereine.example/relay");
    assert_eq!(
        items[0]["object"], "https://vereine.example/e/uuid-upcoming",
        "object by URI (§5.5.3)"
    );
    assert_eq!(
        items[0]["to"],
        serde_json::json!(["https://www.w3.org/ns/activitystreams#Public"])
    );
    assert_eq!(
        items[0]["cc"],
        serde_json::json!(["https://vereine.example/relay/followers"])
    );

    // Invalid pages → 404 (§5.4.5).
    for uri in [
        "/relay/outbox?page=2",
        "/relay/outbox?page=0",
        "/relay/outbox?page=abc",
    ] {
        assert_eq!(app.get(uri).await.status(), StatusCode::NOT_FOUND, "{uri}");
    }
}

/// Spec: §5.2, §5.4.5 – `GET /relay/followers` answers an `OrderedCollection`
/// with only `id` and `totalItems` (no items, privacy).
#[tokio::test]
async fn relay_followers_total_items_only() {
    let app = common::app().await;
    let response = app.get("/relay/followers").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/activity+json"
    );
    let collection = common::body_json(response).await;
    assert_eq!(collection["type"], "OrderedCollection");
    assert_eq!(collection["id"], "https://vereine.example/relay/followers");
    assert_eq!(collection["totalItems"], 0);
    assert!(collection.get("orderedItems").is_none());
    assert!(collection.get("first").is_none());
}

/// Spec: §5.2 status table, §5.5.3 – `GET /relay/announces/{uuid}` serves the
/// relay's `Announce` (AS2), `303` for browsers; unknown event → 404; deleted
/// event → AS2 410 with `Tombstone` (`formerType: "Announce"`), browser 303;
/// suspended club → AS2 403, browser 303.
#[tokio::test]
async fn relay_announce_serves_announce_and_status_table() {
    async fn get_as2(app: &common::TestApp, uuid: &str) -> axum::response::Response<Body> {
        app.request(
            Request::get(format!("/relay/announces/{uuid}"))
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    let app = common::app().await;
    let active = app.insert_club("tv-aktiv", "Aktiv", "active").await;
    let suspended = app.insert_club("tv-susp", "Suspended", "suspended").await;
    insert_event_raw(&app, active, "uuid-live", None).await;
    insert_event_raw(&app, active, "uuid-deleted", Some("2026-12-15T10:00:00Z")).await;
    insert_event_raw(&app, suspended, "uuid-susp", None).await;

    // Live event: AS2 200 with the Announce; browser 303 to the web UI event.
    let response = get_as2(&app, "uuid-live").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/activity+json"
    );
    let announce = common::body_json(response).await;
    assert_eq!(announce["type"], "Announce");
    assert_eq!(
        announce["id"],
        "https://vereine.example/relay/announces/uuid-live"
    );
    assert_eq!(announce["actor"], "https://vereine.example/relay");
    assert_eq!(announce["object"], "https://vereine.example/e/uuid-live");
    let browser = app.get("/relay/announces/uuid-live").await;
    assert_eq!(browser.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        browser.headers()[header::LOCATION],
        "https://vereine.example/termin/uuid-live"
    );

    // Unknown event → 404 for both variants.
    assert_eq!(
        get_as2(&app, "uuid-unknown").await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.get("/relay/announces/uuid-unknown").await.status(),
        StatusCode::NOT_FOUND
    );

    // Deleted event → AS2 410 Tombstone (formerType Announce), browser 303.
    let response = get_as2(&app, "uuid-deleted").await;
    assert_eq!(response.status(), StatusCode::GONE);
    let tomb = common::body_json(response).await;
    assert_eq!(tomb["type"], "Tombstone");
    assert_eq!(tomb["formerType"], "Announce");
    assert_eq!(
        tomb["id"],
        "https://vereine.example/relay/announces/uuid-deleted"
    );
    assert_eq!(tomb["deleted"], "2026-12-15T10:00:00Z");
    assert_eq!(
        app.get("/relay/announces/uuid-deleted").await.status(),
        StatusCode::SEE_OTHER
    );

    // Suspended club → AS2 403 (no Tombstone, §5.2 rev 3), browser 303.
    let response = get_as2(&app, "uuid-susp").await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = common::body_json(response).await;
    assert_eq!(body["error"], "club_suspended");
    assert_eq!(
        app.get("/relay/announces/uuid-susp").await.status(),
        StatusCode::SEE_OTHER
    );
}

/// Spec: §5.2, §5.4.5 – `GET /v/{slug}/outbox` is an `OrderedCollection` with
/// `totalItems` and `first`; `?page=N` pages of at most 20 `Create{Event}`
/// activities with embedded objects, public and not deleted, newest
/// `published` first, with `next`/`prev` when present; invalid page → 404.
#[tokio::test]
async fn club_outbox_pages_create_events_newest_first() {
    let app = common::app().await;
    let club = app
        .insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    // Three live events (published is the insert time) and one deleted.
    for uuid in ["uuid-1", "uuid-2", "uuid-3"] {
        insert_event_raw(&app, club, uuid, None).await;
        sqlx::query("UPDATE event SET published = ? WHERE uuid = ?")
            .bind(format!(
                "2027-01-0{}T10:00:00Z",
                uuid.chars().last().unwrap()
            ))
            .bind(uuid)
            .execute(&app.state.db)
            .await
            .unwrap();
    }
    insert_event_raw(&app, club, "uuid-deleted", Some("2026-12-15T10:00:00Z")).await;
    // One live note between the events, one deleted note.
    insert_note_raw(&app, club, "uuid-note", None).await;
    sqlx::query("UPDATE note SET published = '2027-01-02T12:00:00Z' WHERE uuid = 'uuid-note'")
        .execute(&app.state.db)
        .await
        .unwrap();
    insert_note_raw(
        &app,
        club,
        "uuid-note-deleted",
        Some("2026-12-15T10:00:00Z"),
    )
    .await;

    // Collection document.
    let response = app.get("/v/tv-musterdorf/outbox").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/activity+json"
    );
    let collection = common::body_json(response).await;
    assert_eq!(collection["type"], "OrderedCollection");
    assert_eq!(
        collection["id"],
        format!("https://{DOMAIN}/v/tv-musterdorf/outbox")
    );
    assert_eq!(
        collection["totalItems"], 4,
        "deleted event and note not counted"
    );
    assert_eq!(
        collection["first"],
        format!("https://{DOMAIN}/v/tv-musterdorf/outbox?page=1")
    );

    // First page: newest published first, embedded Event objects.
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
        format!("https://{DOMAIN}/v/tv-musterdorf/outbox")
    );
    assert!(page.get("prev").is_none());
    assert!(page.get("next").is_none(), "one page only");
    let items = page["orderedItems"].as_array().expect("orderedItems");
    assert_eq!(items.len(), 4);
    let ids: Vec<&str> = items
        .iter()
        .map(|i| i["object"]["id"].as_str().expect("object id"))
        .collect();
    assert_eq!(
        ids,
        vec![
            format!("https://{DOMAIN}/e/uuid-3").as_str(),
            format!("https://{DOMAIN}/n/uuid-note").as_str(),
            format!("https://{DOMAIN}/e/uuid-2").as_str(),
            format!("https://{DOMAIN}/e/uuid-1").as_str(),
        ],
        "newest published first across events and notes (§5.4.5)"
    );
    for (i, item) in items.iter().enumerate() {
        assert_eq!(item["type"], "Create");
        assert_eq!(
            item["id"],
            format!("{}#create", ids[i]),
            "activity id §5.4.5"
        );
        assert_eq!(item["actor"], format!("https://{DOMAIN}/v/tv-musterdorf"));
        let expected_kind = if ids[i].contains("/n/") {
            "Note"
        } else {
            "Event"
        };
        assert_eq!(item["object"]["type"], expected_kind, "embedded object");
        assert_eq!(
            item["to"],
            serde_json::json!(["https://www.w3.org/ns/activitystreams#Public"])
        );
        assert_eq!(
            item["cc"],
            serde_json::json!([format!("https://{DOMAIN}/v/tv-musterdorf/followers")])
        );
    }

    // Invalid pages → 404 (§5.4.5).
    for uri in [
        "/v/tv-musterdorf/outbox?page=2",
        "/v/tv-musterdorf/outbox?page=0",
        "/v/tv-musterdorf/outbox?page=abc",
    ] {
        assert_eq!(app.get(uri).await.status(), StatusCode::NOT_FOUND, "{uri}");
    }
}

/// Review fixes of slice P2: `Update` and `Delete` of an event reach club
/// and relay followers and are always signed by the club (the activity's
/// `actor`); a moved start postpones the event; at most 10 `Update`s per
/// event and hour.
///
/// Spec: §5.6 Delivery (recipients), §5.4.3 Postponing, §5.11.3
#[tokio::test]
async fn event_update_delete_recipients_postponing_and_hourly_cap() {
    use clubpub::domain::events::{
        create_event, delete_event, process_due_federation, update_event, EventInput,
    };
    use std::sync::atomic::Ordering;

    let app = common::debug_app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    app.state
        .federation_coalesce_secs
        .store(0, Ordering::Relaxed);
    let db = &app.state.db;
    let relay = clubpub::db::actors::find_actor_by_slug(db, "relay")
        .await
        .unwrap()
        .expect("relay row");
    for (local, remote, inbox) in [
        (
            club_id,
            "http://mastodon.test/users/a",
            "http://mastodon.test/users/a/inbox",
        ),
        (
            relay.id,
            "http://mobilizon.test/relay",
            "http://mobilizon.test/relay/inbox",
        ),
    ] {
        sqlx::query(
            "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, shared_inbox, follow_activity_id)
             VALUES (?, ?, ?, NULL, ?)",
        )
        .bind(local)
        .bind(remote)
        .bind(inbox)
        .bind(format!("{remote}#follow"))
        .execute(db)
        .await
        .unwrap();
    }

    let data = app.federation.to_request_data();
    let club = clubpub::db::actors::find_actor_by_id(db, club_id)
        .await
        .unwrap()
        .expect("club row");
    let event = create_event(
        &data,
        &club,
        &EventInput {
            name: Some("Sommerfest".to_owned()),
            start_local: Some("2027-06-12T14:00".to_owned()),
            end_local: Some("2027-06-12T18:00".to_owned()),
            timezone: Some("Europe/Berlin".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("create");
    let event_id = format!("http://vereine.example/e/{}", event.uuid);

    // A new start without an explicit status postpones the event.
    let moved = update_event(
        &data,
        &club,
        &event.uuid,
        &EventInput {
            start_local: Some("2027-06-19T14:00".to_owned()),
            end_local: Some("2027-06-19T18:00".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("postpone");
    assert_eq!(moved.status, "postponed");
    assert_eq!(
        moved.previous_start_time.as_deref(),
        Some(event.start_time.as_str()),
        "originally announced start kept"
    );
    assert_eq!(process_due_federation(&data).await.unwrap(), 1);

    // Update jobs: club and relay followers, signed by the club.
    let jobs: Vec<(i64, String)> = sqlx::query_as(
        "SELECT actor_id, inbox_url FROM delivery_job WHERE activity_id LIKE ? ORDER BY inbox_url",
    )
    .bind(format!("{event_id}#update-%"))
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(
        jobs,
        vec![
            (club_id, "http://mastodon.test/users/a/inbox".to_owned()),
            (club_id, "http://mobilizon.test/relay/inbox".to_owned()),
        ]
    );

    // Hourly cap: 9 more Updates are sent, the 11th waits for a free slot.
    for n in 0..10 {
        update_event(
            &data,
            &club,
            &event.uuid,
            &EventInput {
                name: Some(format!("Sommerfest {n}")),
                ..Default::default()
            },
        )
        .await
        .expect("edit");
        let sent = process_due_federation(&data).await.unwrap();
        assert_eq!(sent, if n < 9 { 1 } else { 0 }, "edit {n}");
    }
    let (federate_after,): (Option<String>,) =
        sqlx::query_as("SELECT federate_after FROM event WHERE uuid = ?")
            .bind(&event.uuid)
            .fetch_one(db)
            .await
            .unwrap();
    let federate_after = federate_after.expect("rescheduled, not dropped");
    assert!(
        federate_after > chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "next slot lies in the future: {federate_after}"
    );

    // Delete: club and relay followers, signed by the club.
    delete_event(&data, &club, &event.uuid)
        .await
        .expect("delete");
    let jobs: Vec<(i64, String)> = sqlx::query_as(
        "SELECT actor_id, inbox_url FROM delivery_job WHERE activity_id = ? ORDER BY inbox_url",
    )
    .bind(format!("{event_id}#delete"))
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(
        jobs,
        vec![
            (club_id, "http://mastodon.test/users/a/inbox".to_owned()),
            (club_id, "http://mobilizon.test/relay/inbox".to_owned()),
        ]
    );
}

/// Inserts a note directly into the database.
async fn insert_note_raw(app: &common::TestApp, club_id: i64, uuid: &str, deleted: Option<&str>) {
    sqlx::query("INSERT INTO note (uuid, actor_id, content) VALUES (?, ?, 'Hallo Welt, siehe https://example.org!')")
        .bind(uuid)
        .bind(club_id)
        .execute(&app.state.db)
        .await
        .unwrap();
    if let Some(d) = deleted {
        sqlx::query("UPDATE note SET deleted = ? WHERE uuid = ?")
            .bind(d)
            .bind(uuid)
            .execute(&app.state.db)
            .await
            .unwrap();
    }
}

/// Spec: §5.14, §5.4.3, §5.4.4 – with a neutral configuration (language
/// `en`, no region/country), the Event's `contentMap` key and
/// `inLanguage` are `en`, the date/place line is English, and the address
/// has no `addressRegion`/`addressCountry`.
#[tokio::test]
async fn objects_use_instance_language_and_omit_unconfigured_region() {
    let dir = tempfile::tempdir().unwrap();
    let app = common::app_with_config(common::neutral_config(dir.path())).await;
    let club_id = app
        .insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let club = clubpub::db::actors::find_actor_by_id(&app.state.db, club_id)
        .await
        .unwrap()
        .unwrap();
    let mut event = common::test_event_row("uuid-en", "2027-05-01T10:00:00Z", None, false);
    event.actor_id = club_id;
    event.content = "Kaffee und Kuchen.".to_owned();
    let object =
        clubpub::federation::objects::event_object(&event, &club, &app.state.config).unwrap();
    let value = serde_json::to_value(&object).unwrap();
    assert_eq!(value["inLanguage"], "en");
    assert_eq!(value["contentMap"]["en"], value["content"]);
    assert!(value["contentMap"].get("de").is_none(), "{value}");
    let summary = value["summary"].as_str().unwrap();
    // 2027-05-01T10:00:00Z = 12:00 in Europe/Berlin → English date line.
    assert!(summary.contains("1 May 2027, 12:00"), "{summary}");
    let address = &value["location"]["address"];
    assert_eq!(address["streetAddress"], "Hauptstr. 1");
    assert!(address.get("addressRegion").is_none(), "{address}");
    assert!(address.get("addressCountry").is_none(), "{address}");

    // The Note likewise uses the instance language for contentMap.
    let note = clubpub::db::models::Note {
        uuid: "uuid-note-en".to_owned(),
        actor_id: club_id,
        content: "Hallo".to_owned(),
        published: "2027-05-01T10:00:00Z".to_owned(),
        updated: None,
        deleted: None,
        likes_count: 0,
        announces_count: 0,
        sequence: 0,
        federate_after: None,
        in_reply_to: None,
        reply_to_actor_id: None,
        reply_to_handle: None,
    };
    let note_obj =
        clubpub::federation::objects::note_object(&note, &club, &app.state.config).unwrap();
    let note_value = serde_json::to_value(&note_obj).unwrap();
    assert_eq!(note_value["contentMap"]["en"], note_value["content"]);
    assert!(note_value["contentMap"].get("de").is_none());

    // §5.9.4/§5.9.5: PRODID carries the upper-case instance language and
    // the RSS channel <language> is the instance language (§5.14).
    let response = app.get("/events.ics").await;
    assert_eq!(response.status(), StatusCode::OK);
    let ics = common::body_string(response).await;
    assert!(
        ics.contains("PRODID:-//ClubPub//vereine.example//EN\r\n"),
        "{ics}"
    );
    let response = app.get("/events.rss").await;
    assert_eq!(response.status(), StatusCode::OK);
    let rss = common::body_string(response).await;
    assert!(rss.contains("<language>en</language>"), "{rss}");
}

/// Spec: §5.4.4 – `GET /n/{uuid}` serves the AS2 `Note` with `id`
/// `{base_url}/n/{uuid}`, `url` = web UI note URL, `attributedTo` = club,
/// `content` and `contentMap.de` (HTML from the plain text), `published`,
/// `sensitive: false`, `to: [Public]`, `cc: [club followers]`, no `summary`.
#[tokio::test]
async fn note_route_serves_as2_note_object() {
    let app = common::app().await;
    let club = app
        .insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    insert_note_raw(&app, club, "uuid-note", None).await;

    let response = app
        .request(
            Request::get("/n/uuid-note")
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
    let note = common::body_json(response).await;
    assert_eq!(note["type"], "Note");
    assert_eq!(note["id"], format!("https://{DOMAIN}/n/uuid-note"));
    assert_eq!(
        note["url"],
        format!("https://{DOMAIN}/mitteilung/uuid-note")
    );
    assert_eq!(
        note["attributedTo"],
        format!("https://{DOMAIN}/v/tv-musterdorf")
    );
    let content = note["content"].as_str().unwrap();
    assert!(content.contains("href=\"https://example.org"), "{content}");
    assert!(
        content.contains("rel=\"nofollow noopener noreferrer\""),
        "{content}"
    );
    assert_eq!(note["contentMap"]["de"], note["content"]);
    assert!(note["published"].is_string());
    assert_eq!(note["sensitive"], false);
    assert_eq!(
        note["to"],
        serde_json::json!(["https://www.w3.org/ns/activitystreams#Public"])
    );
    assert_eq!(
        note["cc"],
        serde_json::json!([format!("https://{DOMAIN}/v/tv-musterdorf/followers")])
    );
    assert!(
        note.get("summary").is_none(),
        "no summary on a Note (§5.4.4)"
    );

    // Browser → 303 to the web UI note URL.
    let response = app.get("/n/uuid-note").await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION],
        format!("https://{DOMAIN}/mitteilung/uuid-note")
    );
}

/// Spec: §5.2 status table for `/n/{uuid}` (as for `/e/{uuid}`): unknown
/// note or pending/rejected club → 404; suspended club → AS2 403
/// `club_suspended`, browser 303; deleted note or deleted club → AS2 410
/// with `Tombstone` (`formerType: "Note"`), browser 303.
#[tokio::test]
async fn note_route_status_table() {
    async fn get_as2(app: &common::TestApp, uuid: &str) -> axum::response::Response<Body> {
        app.request(
            Request::get(format!("/n/{uuid}"))
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    let app = common::app().await;
    let active = app.insert_club("tv-aktiv", "Aktiv", "active").await;
    let suspended = app.insert_club("tv-susp", "Suspended", "suspended").await;
    let deleted = app.insert_club("tv-del", "Deleted", "deleted").await;
    let pending = app.insert_club("tv-pend", "Pending", "pending").await;
    insert_note_raw(&app, active, "uuid-live", None).await;
    insert_note_raw(&app, active, "uuid-deleted", Some("2026-12-15T10:00:00Z")).await;
    insert_note_raw(&app, suspended, "uuid-susp", None).await;
    insert_note_raw(&app, deleted, "uuid-delclub", None).await;
    insert_note_raw(&app, pending, "uuid-pend", None).await;

    // active + live → AS2 200 Note; browser 303.
    assert_eq!(get_as2(&app, "uuid-live").await.status(), StatusCode::OK);
    assert_eq!(
        app.get("/n/uuid-live").await.status(),
        StatusCode::SEE_OTHER
    );

    // unknown → 404 for both variants.
    assert_eq!(
        get_as2(&app, "uuid-unknown").await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.get("/n/uuid-unknown").await.status(),
        StatusCode::NOT_FOUND
    );

    // pending/rejected club → 404.
    assert_eq!(
        get_as2(&app, "uuid-pend").await.status(),
        StatusCode::NOT_FOUND
    );

    // suspended club → AS2 403 with the JSON error, browser 303.
    let response = get_as2(&app, "uuid-susp").await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = common::body_json(response).await;
    assert_eq!(body["error"], "club_suspended");
    assert_eq!(
        app.get("/n/uuid-susp").await.status(),
        StatusCode::SEE_OTHER
    );

    // deleted note → AS2 410 Tombstone (formerType Note), browser 303.
    let response = get_as2(&app, "uuid-deleted").await;
    assert_eq!(response.status(), StatusCode::GONE);
    let tomb = common::body_json(response).await;
    assert_eq!(tomb["type"], "Tombstone");
    assert_eq!(tomb["formerType"], "Note");
    assert_eq!(tomb["id"], format!("https://{DOMAIN}/n/uuid-deleted"));
    assert_eq!(tomb["deleted"], "2026-12-15T10:00:00Z");
    assert_eq!(
        app.get("/n/uuid-deleted").await.status(),
        StatusCode::SEE_OTHER
    );

    // deleted club → AS2 410 Tombstone, browser 303.
    let response = get_as2(&app, "uuid-delclub").await;
    assert_eq!(response.status(), StatusCode::GONE);
    let tomb = common::body_json(response).await;
    assert_eq!(tomb["formerType"], "Note");
    assert_eq!(
        app.get("/n/uuid-delclub").await.status(),
        StatusCode::SEE_OTHER
    );
}

/// Spec: §5.11.3, §5.10.5, §5.6 – `create_note` validates the content
/// (1–500 chars), stores the plain text and enqueues `Create{Note}` (id
/// `{note id}#create`, embedded Note object, to [Public], cc [club
/// followers]) as a delivery job to each club follower's (shared) inbox, signed
/// by the club. `delete_note` sets `deleted`, clears the content and
/// enqueues `Delete` with a `Tombstone` (`formerType: "Note"`); afterwards
/// `GET /n/{uuid}` answers `410`. Notes never go to relay followers.
#[tokio::test]
async fn note_create_delete_federation_jobs() {
    use clubpub::domain::error::DomainError;
    use clubpub::domain::notes::{create_note, delete_note};

    let app = common::debug_app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    let db = &app.state.db;
    let relay = clubpub::db::actors::find_actor_by_slug(db, "relay")
        .await
        .unwrap()
        .expect("relay row");
    // One club follower (Mastodon, shared inbox) and one relay follower.
    for (local, remote, inbox, shared) in [
        (
            club_id,
            "http://mastodon.test/users/a",
            "http://mastodon.test/users/a/inbox",
            Some("http://mastodon.test/inbox"),
        ),
        (
            relay.id,
            "http://mobilizon.test/relay",
            "http://mobilizon.test/relay/inbox",
            None,
        ),
    ] {
        sqlx::query(
            "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, shared_inbox, follow_activity_id)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(local)
        .bind(remote)
        .bind(inbox)
        .bind(shared)
        .bind(format!("{remote}#follow"))
        .execute(db)
        .await
        .unwrap();
    }

    let data = app.federation.to_request_data();
    let club = clubpub::db::actors::find_actor_by_id(db, club_id)
        .await
        .unwrap()
        .expect("club row");

    // Validation: empty → too_short, 501 chars → too_long; non-active → forbidden.
    let err = create_note(&data, &club, "").await.unwrap_err();
    assert!(matches!(
        err,
        DomainError::Validation {
            field: "content",
            code: "too_short"
        }
    ));
    let err = create_note(&data, &club, &"x".repeat(501))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        DomainError::Validation {
            field: "content",
            code: "too_long"
        }
    ));
    let suspended_id = app.insert_club("tv-susp", "Suspended", "suspended").await;
    let suspended = clubpub::db::actors::find_actor_by_id(db, suspended_id)
        .await
        .unwrap()
        .expect("suspended club");
    let err = create_note(&data, &suspended, "Hallo").await.unwrap_err();
    assert!(matches!(err, DomainError::Forbidden));

    // Create: one delivery job to the club follower's shared inbox, signed by
    // the club; the relay follower gets nothing.
    let note = create_note(&data, &club, "Training fällt aus! https://example.org/info")
        .await
        .expect("create_note");
    let note_id = format!("http://vereine.example/n/{}", note.uuid);
    let jobs: Vec<(i64, String, String)> =
        sqlx::query_as("SELECT actor_id, activity_id, inbox_url FROM delivery_job ORDER BY id")
            .fetch_all(db)
            .await
            .unwrap();
    assert_eq!(
        jobs,
        vec![(
            club_id,
            format!("{note_id}#create"),
            "http://mastodon.test/inbox".to_owned()
        )],
        "Create{{Note}} to the club follower's shared inbox only, not the relay"
    );
    let payload: String =
        sqlx::query_scalar("SELECT payload FROM delivery_job WHERE activity_id = ?")
            .bind(format!("{note_id}#create"))
            .fetch_one(db)
            .await
            .unwrap();
    let create: serde_json::Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(create["type"], "Create");
    assert_eq!(create["id"], format!("{note_id}#create"));
    assert_eq!(create["actor"], "http://vereine.example/v/tv-musterdorf");
    assert_eq!(create["object"]["type"], "Note");
    assert_eq!(create["object"]["id"], note_id);
    assert_eq!(
        create["object"]["attributedTo"],
        "http://vereine.example/v/tv-musterdorf"
    );
    assert!(create["object"]["content"]
        .as_str()
        .unwrap()
        .contains("href=\"https://example.org/info\""));
    assert_eq!(
        create["object"]["contentMap"]["de"],
        create["object"]["content"]
    );
    assert_eq!(create["object"]["sensitive"], false);
    assert!(create["object"].get("summary").is_none());
    assert_eq!(
        create["to"],
        serde_json::json!(["https://www.w3.org/ns/activitystreams#Public"])
    );
    assert_eq!(
        create["cc"],
        serde_json::json!(["http://vereine.example/v/tv-musterdorf/followers"])
    );

    // Delete: Delete with Tombstone to the club follower; /n/{uuid} → 410.
    delete_note(&data, &club, &note.uuid)
        .await
        .expect("delete_note");
    let jobs: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT actor_id, activity_id, inbox_url FROM delivery_job WHERE activity_id = ?",
    )
    .bind(format!("{note_id}#delete"))
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(
        jobs,
        vec![(
            club_id,
            format!("{note_id}#delete"),
            "http://mastodon.test/inbox".to_owned()
        )]
    );
    let payload: String =
        sqlx::query_scalar("SELECT payload FROM delivery_job WHERE activity_id = ?")
            .bind(format!("{note_id}#delete"))
            .fetch_one(db)
            .await
            .unwrap();
    let delete: serde_json::Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(delete["type"], "Delete");
    assert_eq!(delete["object"]["type"], "Tombstone");
    assert_eq!(delete["object"]["formerType"], "Note");
    assert_eq!(delete["object"]["id"], note_id);
    assert!(delete["object"]["deleted"].is_string());

    let (deleted, content): (Option<String>, String) =
        sqlx::query_as("SELECT deleted, content FROM note WHERE uuid = ?")
            .bind(&note.uuid)
            .fetch_one(db)
            .await
            .unwrap();
    assert!(deleted.is_some());
    assert_eq!(content, "", "content cleared on delete (§5.11.3)");

    let response = app
        .request(
            Request::get(format!("/n/{}", note.uuid))
                .header(header::ACCEPT, ACTIVITY_JSON)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::GONE);

    // Deleting again → gone; unknown uuid → not_found.
    let err = delete_note(&data, &club, &note.uuid).await.unwrap_err();
    assert!(matches!(err, DomainError::Gone));
    let err = delete_note(&data, &club, "00000000-0000-4000-8000-000000000000")
        .await
        .unwrap_err();
    assert!(matches!(err, DomainError::NotFound));
}

/// Spec: §5.10.5 `ClubPatch`, §5.4.1, §5.4.5, §5.6 – `update_club_profile`
/// validates the patch (field codes of §5.10.6), sets `updated_at`, and
/// sends `Update{Group}` (id `{actor id}#update-{unix_ms}`, unique per
/// change, object = the full Group) to the club followers iff a Group-shown
/// field changed. A category-only change does not federate (category is not
/// part of the Group object, §5.4.1).
#[tokio::test]
async fn club_profile_update_validation_and_update_group_federation() {
    use clubpub::domain::club::{update_club_profile, AddressPatch, ClubPatch, LocationPatch};
    use clubpub::domain::error::DomainError;

    let app = common::debug_app().await;
    let club_id = app
        .insert_club_real_keys("tv-musterdorf", "TV Musterdorf 1890 e.V.", "active")
        .await;
    let db = &app.state.db;
    sqlx::query(
        "INSERT INTO follower (local_actor_id, remote_actor_id, inbox, shared_inbox, follow_activity_id)
         VALUES (?, 'http://mastodon.test/users/a', 'http://mastodon.test/users/a/inbox', 'http://mastodon.test/inbox', 'http://mastodon.test/users/a#follow')",
    )
    .bind(club_id)
    .execute(db)
    .await
    .unwrap();
    let data = app.federation.to_request_data();
    let club = clubpub::db::actors::find_actor_by_id(db, club_id)
        .await
        .unwrap()
        .expect("club row");
    let ap_id = club.ap_id.clone();

    async fn expect_validation(
        data: &clubpub::federation::FedData,
        club: &clubpub::db::models::Actor,
        patch: ClubPatch,
        field: &'static str,
        code: &'static str,
    ) {
        let err = update_club_profile(data, club, &patch).await.unwrap_err();
        assert!(
            matches!(err, DomainError::Validation { field: f, code: c } if f == field && c == code),
            "expected {field}={code}, got {err:?}"
        );
    }
    expect_validation(
        &data,
        &club,
        ClubPatch {
            name: Some("x".repeat(101)),
            ..Default::default()
        },
        "name",
        "too_long",
    )
    .await;
    expect_validation(
        &data,
        &club,
        ClubPatch {
            website: Some("http://example.org".to_owned()),
            ..Default::default()
        },
        "website",
        "must_be_https",
    )
    .await;
    expect_validation(
        &data,
        &club,
        ClubPatch {
            website: Some("not a url".to_owned()),
            ..Default::default()
        },
        "website",
        "invalid_format",
    )
    .await;
    expect_validation(
        &data,
        &club,
        ClubPatch {
            legal_form: Some("xyz".to_owned()),
            ..Default::default()
        },
        "legal_form",
        "invalid_choice",
    )
    .await;
    expect_validation(
        &data,
        &club,
        ClubPatch {
            category: Some("nope".to_owned()),
            ..Default::default()
        },
        "category",
        "invalid_choice",
    )
    .await;
    expect_validation(
        &data,
        &club,
        ClubPatch {
            summary: Some("x".repeat(501)),
            ..Default::default()
        },
        "summary",
        "too_long",
    )
    .await;
    expect_validation(
        &data,
        &club,
        ClubPatch {
            address: Some(AddressPatch {
                postal_code: Some("123".to_owned()),
                ..Default::default()
            }),
            ..Default::default()
        },
        "address.postal_code",
        "invalid_format",
    )
    .await;
    expect_validation(
        &data,
        &club,
        ClubPatch {
            location: Some(LocationPatch {
                lat: Some(49.5),
                lon: None,
            }),
            ..Default::default()
        },
        "location",
        "incomplete_location",
    )
    .await;
    expect_validation(
        &data,
        &club,
        ClubPatch {
            location: Some(LocationPatch {
                lat: Some(10.0),
                lon: Some(7.0),
            }),
            ..Default::default()
        },
        "location",
        "outside_region",
    )
    .await;

    // Suspended club cannot change anything (§5.11.3).
    let susp_id = app.insert_club("tv-susp", "Suspended", "suspended").await;
    let susp = clubpub::db::actors::find_actor_by_id(db, susp_id)
        .await
        .unwrap()
        .expect("susp");
    let err = update_club_profile(
        &data,
        &susp,
        &ClubPatch {
            name: Some("Neu".to_owned()),
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(err, DomainError::Forbidden));

    let job_count = || async {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM delivery_job")
            .fetch_one(db)
            .await
            .unwrap()
    };

    // Unchanged values → no Update{Group}.
    let before = job_count().await;
    let updated = update_club_profile(
        &data,
        &club,
        &ClubPatch {
            name: Some(club.name.clone()),
            discoverable: Some(true),
            ..Default::default()
        },
    )
    .await
    .expect("unchanged patch");
    assert_eq!(
        job_count().await,
        before,
        "no Update{{Group}} for unchanged values"
    );
    assert!(updated.updated_at >= club.updated_at, "updated_at set");

    // Category-only change → no Update{Group} (not part of the Group object).
    update_club_profile(
        &data,
        &club,
        &ClubPatch {
            category: Some("music".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("category patch");
    assert_eq!(job_count().await, before, "category is local-only (§5.4.1)");

    // Name change → one Update{Group} to the follower's shared inbox.
    update_club_profile(
        &data,
        &club,
        &ClubPatch {
            name: Some("TV Musterdorf 1900 e.V.".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("name patch");
    assert_eq!(job_count().await, before + 1);
    let (actor_id, activity_id, inbox, payload): (i64, String, String, String) = sqlx::query_as(
        "SELECT actor_id, activity_id, inbox_url, payload FROM delivery_job ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(db)
    .await
    .unwrap();
    assert_eq!(actor_id, club_id, "signed by the club");
    assert_eq!(inbox, "http://mastodon.test/inbox");
    let suffix = activity_id
        .strip_prefix(&format!("{ap_id}#update-"))
        .expect("update id prefix");
    assert!(
        suffix.chars().all(|c| c.is_ascii_digit()),
        "unix ms suffix: {activity_id}"
    );
    let update: serde_json::Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(update["type"], "Update");
    assert_eq!(update["id"], activity_id);
    assert_eq!(update["actor"], ap_id);
    assert_eq!(
        update["object"]["type"], "Group",
        "full Group as served by /v/{{slug}}"
    );
    assert_eq!(update["object"]["id"], ap_id);
    assert_eq!(update["object"]["name"], "TV Musterdorf 1900 e.V.");
    assert_eq!(update["object"]["preferredUsername"], "tv-musterdorf");
    assert_eq!(
        update["to"],
        serde_json::json!(["https://www.w3.org/ns/activitystreams#Public"])
    );
    assert_eq!(
        update["cc"],
        serde_json::json!([format!("{ap_id}/followers")])
    );

    // The actor row and GET /v/{slug} reflect the change.
    let row = clubpub::db::actors::find_actor_by_id(db, club_id)
        .await
        .unwrap()
        .expect("club");
    assert_eq!(row.name, "TV Musterdorf 1900 e.V.");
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
    assert_eq!(group["name"], "TV Musterdorf 1900 e.V.");

    // Two quick changes → unique Update{Group} ids.
    update_club_profile(
        &data,
        &club,
        &ClubPatch {
            summary: Some("Neu".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("p1");
    update_club_profile(
        &data,
        &club,
        &ClubPatch {
            summary: Some("Neu 2".to_owned()),
            ..Default::default()
        },
    )
    .await
    .expect("p2");
    let ids: Vec<(String,)> = sqlx::query_as(
        "SELECT activity_id FROM delivery_job WHERE activity_id LIKE ? ORDER BY activity_id",
    )
    .bind(format!("{ap_id}#update-%"))
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(ids.len(), 3);
    let mut seen = std::collections::HashSet::new();
    for (id,) in &ids {
        assert!(seen.insert(id), "duplicate Update{{Group}} id {id}");
    }
}

/// Inserts an event with full control over fields.
struct EvFull<'a> {
    uuid: &'a str,
    name: &'a str,
    start: &'a str,
    end: Option<&'a str>,
    status: &'a str,
    category: Option<&'a str>,
    lat: Option<f64>,
    lon: Option<f64>,
    locality: Option<&'a str>,
}

async fn insert_event_full(app: &common::TestApp, club_id: i64, ev: EvFull<'_>) {
    sqlx::query(
        "INSERT INTO event (uuid, actor_id, name, start_time, end_time, status, category, lat, lon, locality, location_name)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'Turnhalle')",
    )
    .bind(ev.uuid)
    .bind(club_id)
    .bind(ev.name)
    .bind(ev.start)
    .bind(ev.end)
    .bind(ev.status)
    .bind(ev.category)
    .bind(ev.lat)
    .bind(ev.lon)
    .bind(ev.locality)
    .execute(&app.state.db)
    .await
    .unwrap();
}

/// Spec: §5.9.3, §5.9.1, §5.9.2 – `/map.geojson`: FeatureCollection of
/// Point features; active clubs with coordinates and events within the
/// default window (today..today+90 d); cancelled excluded, postponed
/// included with status; events without own coordinates fall back to the
/// club's (`coordinates_source`), events/clubs without any coordinates
/// omitted; category/place/date filters; limit; ETag + 304; 400 on bad
/// parameters.
#[tokio::test]
async fn geojson_map_clubs_and_events_with_filters_etag() {
    let app = common::app().await;
    let club = app
        .insert_club_full(&clubpub::db::actors::NewClub {
            slug: "tv-musterdorf",
            name: "TV Musterdorf",
            status: "active",
            summary: None,
            category: Some("sports"),
            legal_form: None,
            register_nr: None,
            register_court: None,
            website: None,
            street: Some("Hauptstr. 1"),
            postal_code: Some("66123"),
            locality: Some("Musterdorf"),
            lat: Some(49.234567),
            lon: Some(7.0000049),
            keys: &common::test_keypair(),
        })
        .await;
    // A club without coordinates: omitted from the map.
    app.insert_club_full(&clubpub::db::actors::NewClub {
        slug: "ohnegps",
        name: "Ohne GPS",
        status: "active",
        summary: None,
        category: Some("music"),
        legal_form: None,
        register_nr: None,
        register_court: None,
        website: None,
        street: None,
        postal_code: None,
        locality: Some("Andererort"),
        lat: None,
        lon: None,
        keys: &common::test_keypair(),
    })
    .await;
    app.insert_club("waiting", "Pending", "pending").await;
    app.insert_club("susp", "Suspended", "suspended").await;

    // Event times relative to today (default window is today..today+90 d,
    // Europe/Berlin).
    let in_30 = (chrono::Utc::now() + chrono::Duration::days(30))
        .format("%Y-%m-%dT10:00:00Z")
        .to_string();
    let in_30_end = (chrono::Utc::now() + chrono::Duration::days(30))
        .format("%Y-%m-%dT12:00:00Z")
        .to_string();
    let in_50 = (chrono::Utc::now() + chrono::Duration::days(50))
        .format("%Y-%m-%dT10:00:00Z")
        .to_string();
    // Event with own coordinates → coordinates_source "event".
    insert_event_full(
        &app,
        club,
        EvFull {
            uuid: "uuid-own",
            name: "Eigenes",
            start: &in_30,
            end: Some(&in_30_end),
            status: "scheduled",
            category: Some("music"),
            lat: Some(49.5),
            lon: Some(7.1),
            locality: Some("Musterdorf"),
        },
    )
    .await;
    // Event without own coordinates → club fallback, coordinates_source "club".
    insert_event_full(
        &app,
        club,
        EvFull {
            uuid: "uuid-fallback",
            name: "Fallback",
            start: &in_30,
            end: None,
            status: "scheduled",
            category: None,
            lat: None,
            lon: None,
            locality: None,
        },
    )
    .await;
    // Postponed event: included with status.
    insert_event_full(
        &app,
        club,
        EvFull {
            uuid: "uuid-postponed",
            name: "Verschoben",
            start: &in_50,
            end: None,
            status: "postponed",
            category: None,
            lat: None,
            lon: None,
            locality: None,
        },
    )
    .await;
    // Cancelled event: excluded (§5.9.3).
    insert_event_full(
        &app,
        club,
        EvFull {
            uuid: "uuid-cancelled",
            name: "Abgesagt",
            start: &in_30,
            end: None,
            status: "cancelled",
            category: None,
            lat: None,
            lon: None,
            locality: None,
        },
    )
    .await;
    // Past event: outside the default window.
    insert_event_full(
        &app,
        club,
        EvFull {
            uuid: "uuid-past",
            name: "Alt",
            start: "2000-01-01T10:00:00Z",
            end: None,
            status: "scheduled",
            category: None,
            lat: None,
            lon: None,
            locality: None,
        },
    )
    .await;

    let response = app.get("/map.geojson").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/geo+json; charset=utf-8"
    );
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "public, max-age=60"
    );
    let etag = response.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(etag.starts_with('"') && etag.ends_with('"'), "strong etag");
    let geojson = common::body_json(response).await;
    assert_eq!(geojson["type"], "FeatureCollection");
    let features = geojson["features"].as_array().unwrap();
    let ids: Vec<&str> = features.iter().filter_map(|f| f["id"].as_str()).collect();
    assert!(ids.contains(&"club:tv-musterdorf"));
    assert!(ids.contains(&"event:uuid-own"));
    assert!(ids.contains(&"event:uuid-fallback"));
    assert!(ids.contains(&"event:uuid-postponed"));
    assert!(!ids.contains(&"event:uuid-cancelled"), "cancelled excluded");
    assert!(!ids.contains(&"event:uuid-past"), "outside the window");
    assert!(
        !ids.contains(&"club:ohnegps"),
        "club without coordinates omitted"
    );
    assert!(!ids.contains(&"club:waiting") && !ids.contains(&"club:susp"));

    // Club feature: rounded coordinates, properties of §5.9.3.
    let club_feature = features
        .iter()
        .find(|f| f["id"] == "club:tv-musterdorf")
        .unwrap();
    assert_eq!(
        club_feature["geometry"]["coordinates"],
        serde_json::json!([7.0, 49.23457]),
        "[lon, lat] rounded to 5 decimals"
    );
    let props = &club_feature["properties"];
    assert_eq!(props["type"], "club");
    assert_eq!(props["slug"], "tv-musterdorf");
    assert_eq!(props["name"], "TV Musterdorf");
    assert_eq!(props["url"], "https://vereine.example/verein/tv-musterdorf");
    assert_eq!(props["category"], "sports");
    assert_eq!(props["locality"], "Musterdorf");
    assert_eq!(
        props["upcoming_event_count"], 3,
        "postponed counts, cancelled not"
    );

    // Event feature with own coordinates.
    let own = features
        .iter()
        .find(|f| f["id"] == "event:uuid-own")
        .unwrap();
    let props = &own["properties"];
    assert_eq!(props["type"], "event");
    assert_eq!(props["uuid"], "uuid-own");
    assert_eq!(
        props["url"],
        "https://vereine.example/termin/uuid-own".to_string()
    );
    assert_eq!(props["club_slug"], "tv-musterdorf");
    assert_eq!(props["club_name"], "TV Musterdorf");
    assert_eq!(props["category"], "music", "event's own category");
    assert_eq!(props["start"], in_30);
    assert_eq!(props["end"], in_30_end);
    assert_eq!(props["all_day"], false);
    assert_eq!(props["timezone"], "Europe/Berlin");
    assert_eq!(props["status"], "scheduled");
    assert_eq!(props["coordinates_source"], "event");
    assert_eq!(
        own["geometry"]["coordinates"],
        serde_json::json!([7.1, 49.5])
    );

    // Event feature with club fallback coordinates.
    let fallback = features
        .iter()
        .find(|f| f["id"] == "event:uuid-fallback")
        .unwrap();
    assert_eq!(fallback["properties"]["coordinates_source"], "club");
    assert_eq!(
        fallback["geometry"]["coordinates"],
        serde_json::json!([7.0, 49.23457]),
        "club coordinates"
    );
    assert_eq!(
        fallback["properties"]["category"], "sports",
        "club category inherited"
    );
    assert_eq!(fallback["properties"]["end"], serde_json::Value::Null);
    // Postponed event is included with its status.
    let postponed = features
        .iter()
        .find(|f| f["id"] == "event:uuid-postponed")
        .unwrap();
    assert_eq!(postponed["properties"]["status"], "postponed");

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

    // category filter: only music events (club tv-musterdorf is sports, so
    // its feature disappears; the event uuid-own has category music).
    let response = app.get("/map.geojson?category=music").await;
    let geojson = common::body_json(response).await;
    let ids: Vec<&str> = geojson["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["event:uuid-own"], "only the music event");

    // place filter: case-insensitive locality, exact postal code.
    let response = app.get("/map.geojson?place=MUSTERDORF").await;
    let geojson = common::body_json(response).await;
    let ids: Vec<&str> = geojson["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(ids.contains(&"club:tv-musterdorf"));
    assert!(
        ids.contains(&"event:uuid-fallback"),
        "club fallback for place"
    );
    let response = app.get("/map.geojson?place=66123").await;
    let geojson = common::body_json(response).await;
    let ids: Vec<&str> = geojson["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(ids.contains(&"club:tv-musterdorf"), "exact postal match");
    let response = app.get("/map.geojson?place=nowhere").await;
    let geojson = common::body_json(response).await;
    assert_eq!(geojson["features"].as_array().unwrap().len(), 0);

    // date filter: explicit window around the postponed event only.
    let from = (chrono::Utc::now() + chrono::Duration::days(45))
        .format("%Y-%m-%d")
        .to_string();
    let to = (chrono::Utc::now() + chrono::Duration::days(55))
        .format("%Y-%m-%d")
        .to_string();
    let response = app.get(&format!("/map.geojson?from={from}&to={to}")).await;
    let geojson = common::body_json(response).await;
    let ids: Vec<&str> = geojson["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert_eq!(
        ids,
        vec!["event:uuid-postponed", "club:tv-musterdorf"],
        "only the event in the window; dates never remove clubs (§5.9.1)"
    );

    // 400 on bad parameters.
    assert_eq!(
        app.get("/map.geojson?category=nope").await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.get("/map.geojson?from=2027-13-40").await.status(),
        StatusCode::BAD_REQUEST
    );
    let f = (chrono::Utc::now() + chrono::Duration::days(400))
        .format("%Y-%m-%d")
        .to_string();
    assert_eq!(
        app.get(&format!("/map.geojson?from=2027-01-01&to={f}"))
            .await
            .status(),
        StatusCode::BAD_REQUEST,
        "explicit window over 366 days"
    );
}

/// Parses an iCal document with the test-only `icalendar` parser
/// (dev-dependency, ADR 0016) and returns (calendar props, events) as
/// (name → value) maps.
type IcsProp = (String, String, bool);
type IcsEvent = Vec<IcsProp>;

fn parse_ics(ics: &str) -> (Vec<(String, String)>, Vec<IcsEvent>) {
    let unfolded = icalendar::parser::unfold(ics);
    let cal = icalendar::parser::read_calendar(&unfolded).expect("parses as iCal");
    let cal_props = cal
        .properties
        .iter()
        .map(|p| (p.name.as_str().to_uppercase(), p.val.as_str().to_owned()))
        .collect();
    let events = cal
        .components
        .iter()
        .filter(|c| c.name.as_str() == "VEVENT")
        .map(|c| {
            c.properties
                .iter()
                .map(|p| {
                    (
                        p.name.as_str().to_uppercase(),
                        p.val.as_str().to_owned(),
                        p.params.iter().any(|pa| {
                            pa.key.as_str().eq_ignore_ascii_case("VALUE")
                                && pa
                                    .val
                                    .as_ref()
                                    .map(|v| v.as_str().eq_ignore_ascii_case("DATE"))
                                    .unwrap_or(false)
                        }),
                    )
                })
                .collect()
        })
        .collect();
    (cal_props, events)
}

fn prop<'a>(props: &'a [(String, String, bool)], name: &str) -> Option<&'a str> {
    props
        .iter()
        .find(|(n, _, _)| n == name)
        .map(|(_, v, _)| v.as_str())
}

fn prop_date<'a>(props: &'a [(String, String, bool)], name: &str) -> Option<(&'a str, bool)> {
    props
        .iter()
        .find(|(n, _, _)| n == name)
        .map(|(_, v, d)| (v.as_str(), *d))
}

/// Spec: §5.9.4, §5.9.1 – `/events.ics` and `/v/{slug}.ics`: parses with a
/// real iCal parser; calendar and VEVENT properties as listed; UTC times for
/// timed events, `VALUE=DATE` (exclusive DTEND) for all-day in the event's
/// timezone; DTEND omitted without end; GEO only for own coordinates;
/// cancelled kept with STATUS:CANCELLED, deleted gone; ETag/304; 400.
#[tokio::test]
async fn ical_feeds_parse_and_vevent_fields() {
    let app = common::app().await;
    let club = app
        .insert_club_full(&clubpub::db::actors::NewClub {
            slug: "tv-musterdorf",
            name: "TV Musterdorf",
            status: "active",
            summary: Some("Turnen und Handball"),
            category: Some("sports"),
            legal_form: None,
            register_nr: None,
            register_court: None,
            website: None,
            street: Some("Hauptstr. 1"),
            postal_code: Some("66123"),
            locality: Some("Musterdorf"),
            lat: Some(49.23),
            lon: Some(7.0),
            keys: &common::test_keypair(),
        })
        .await;
    let in_100 = (chrono::Utc::now() + chrono::Duration::days(100))
        .format("%Y-%m-%dT10:00:00Z")
        .to_string();
    let in_100_end = (chrono::Utc::now() + chrono::Duration::days(100))
        .format("%Y-%m-%dT12:00:00Z")
        .to_string();
    // Timed event with own coordinates, own category, content.
    insert_event_full(
        &app,
        club,
        EvFull {
            uuid: "uuid-timed",
            name: "Kinderturnen; abc,def\\g",
            start: &in_100,
            end: Some(&in_100_end),
            status: "scheduled",
            category: Some("sports"),
            lat: Some(49.5),
            lon: Some(7.1),
            locality: Some("Musterdorf"),
        },
    )
    .await;
    sqlx::query("UPDATE event SET content = 'Jeden Dienstag, siehe https://example.org' WHERE uuid = 'uuid-timed'")
        .execute(&app.state.db).await.unwrap();
    // Timed event without end and without own coordinates (no GEO, club LOCATION).
    insert_event_full(
        &app,
        club,
        EvFull {
            uuid: "uuid-noend",
            name: "Offenes Training",
            start: &in_100,
            end: None,
            status: "scheduled",
            category: None,
            lat: None,
            lon: None,
            locality: None,
        },
    )
    .await;
    // All-day event 2027-06-12..2027-06-13 inclusive → DTEND exclusive 20270614.
    // Stored: start = local midnight 2027-06-12 = 2027-06-11T22:00:00Z,
    // end = local midnight 2027-06-14 = 2027-06-13T22:00:00Z.
    insert_event_full(
        &app,
        club,
        EvFull {
            uuid: "uuid-allday",
            name: "Vereinsfest",
            start: "2027-06-11T22:00:00Z",
            end: Some("2027-06-13T22:00:00Z"),
            status: "scheduled",
            category: None,
            lat: None,
            lon: None,
            locality: None,
        },
    )
    .await;
    sqlx::query("UPDATE event SET all_day = 1 WHERE uuid = 'uuid-allday'")
        .execute(&app.state.db)
        .await
        .unwrap();
    // Cancelled event: kept with STATUS:CANCELLED.
    insert_event_full(
        &app,
        club,
        EvFull {
            uuid: "uuid-cancelled",
            name: "Abgesagt",
            start: &in_100,
            end: None,
            status: "cancelled",
            category: None,
            lat: None,
            lon: None,
            locality: None,
        },
    )
    .await;
    // Deleted event: gone.
    insert_event_full(
        &app,
        club,
        EvFull {
            uuid: "uuid-deleted",
            name: "Gelöscht",
            start: &in_100,
            end: None,
            status: "scheduled",
            category: None,
            lat: None,
            lon: None,
            locality: None,
        },
    )
    .await;
    sqlx::query("UPDATE event SET deleted = '2026-12-15T10:00:00Z' WHERE uuid = 'uuid-deleted'")
        .execute(&app.state.db)
        .await
        .unwrap();

    for (uri, calname) in [
        ("/events.ics", "Vereine im Saarland".to_string()), // instance name default
        ("/v/tv-musterdorf.ics", "TV Musterdorf".to_string()),
    ] {
        let response = app.get(uri).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/calendar; charset=utf-8"
        );
        assert!(
            response
                .headers()
                .get(header::CONTENT_DISPOSITION)
                .is_none(),
            "no Content-Disposition"
        );
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "public, max-age=300"
        );
        let body = common::body_string(response).await;
        assert!(body.starts_with("BEGIN:VCALENDAR\r\n"));
        assert!(body.ends_with("END:VCALENDAR\r\n"));
        assert!(!body.replace("\r\n", "").contains('\n'), "CRLF only");
        for line in body.split("\r\n") {
            assert!(line.len() <= 75, "line folded at 75 octets: {line}");
        }
        let (cal_props, events) = parse_ics(&body);
        let get = |n: &str| {
            cal_props
                .iter()
                .find(|(k, _)| k == n)
                .map(|(_, v)| v.clone())
        };
        assert_eq!(get("VERSION").as_deref(), Some("2.0"));
        assert_eq!(
            get("PRODID").as_deref(),
            Some("-//ClubPub//vereine.example//DE")
        );
        assert_eq!(get("CALSCALE").as_deref(), Some("GREGORIAN"));
        assert_eq!(get("METHOD").as_deref(), Some("PUBLISH"));
        assert_eq!(get("X-WR-CALNAME").as_deref(), Some(calname.as_str()));
        assert_eq!(get("X-WR-TIMEZONE").as_deref(), Some("Europe/Berlin"));
        assert_eq!(get("REFRESH-INTERVAL").as_deref(), Some("PT1H"));
        assert_eq!(get("X-PUBLISHED-TTL").as_deref(), Some("PT1H"));

        // 4 VEVENTs (deleted gone; cancelled kept).
        assert_eq!(events.len(), 4, "{uri}");
        let find = |uid: &str| {
            events
                .iter()
                .find(|e| prop(e, "UID") == Some(&format!("{uid}@vereine.example")))
                .expect(uid)
        };

        let timed = find("uuid-timed");
        // The parser unescapes TEXT; the raw body carries the escapes.
        assert_eq!(
            prop(timed, "SUMMARY"),
            Some("Kinderturnen; abc,def\\g"),
            "parser unescapes TEXT"
        );
        assert!(
            body.contains("SUMMARY:Kinderturnen\\; abc\\,def\\\\g\r\n"),
            "raw body escapes \\ ; ,"
        );
        assert_eq!(prop(timed, "SEQUENCE"), Some("0"));
        assert!(prop(timed, "DTSTAMP").unwrap().ends_with('Z'));
        assert_eq!(prop(timed, "STATUS"), Some("CONFIRMED"));
        assert_eq!(prop(timed, "CATEGORIES"), Some("Sport"));
        let dtstart = in_100.replace(['-', ':'], "");
        assert_eq!(prop_date(timed, "DTSTART"), Some((dtstart.as_str(), false)));
        assert_eq!(
            prop(timed, "GEO"),
            Some("49.5;7.1"),
            "GEO for own coordinates"
        );
        assert_eq!(
            prop(timed, "URL").unwrap(),
            "https://vereine.example/termin/uuid-timed"
        );
        let desc = prop(timed, "DESCRIPTION").unwrap();
        assert!(
            desc.contains("Jeden Dienstag"),
            "plain text content: {desc}"
        );
        assert!(
            desc.contains("https://vereine.example/termin/uuid-timed"),
            "web URL appended"
        );
        assert!(
            prop(timed, "LOCATION").unwrap().contains("Turnhalle"),
            "place line with fallback"
        );

        let noend = find("uuid-noend");
        assert!(
            prop(noend, "DTEND").is_none(),
            "DTEND omitted without end_time"
        );
        assert!(
            prop(noend, "GEO").is_none(),
            "no GEO without own coordinates"
        );
        assert!(
            prop(noend, "LOCATION")
                .unwrap()
                .contains("Hauptstr. 1, 66123 Musterdorf"),
            "club fallback"
        );

        let allday = find("uuid-allday");
        assert_eq!(
            prop_date(allday, "DTSTART"),
            Some(("20270612", true)),
            "VALUE=DATE in event timezone"
        );
        assert_eq!(
            prop_date(allday, "DTEND"),
            Some(("20270614", true)),
            "exclusive DTEND"
        );

        let cancelled = find("uuid-cancelled");
        assert_eq!(prop(cancelled, "STATUS"), Some("CANCELLED"));
    }

    // 304 on a matching If-None-Match.
    let response = app.get("/events.ics").await;
    let etag = response.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    let response = app
        .request(
            Request::get("/events.ics")
                .header(header::IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);

    // 400 on a bad parameter.
    assert_eq!(
        app.get("/events.ics?from=nope").await.status(),
        StatusCode::BAD_REQUEST
    );

    // limit applies (max 5000, default 2000).
    let response = app.get("/events.ics?limit=2").await;
    let body = common::body_string(response).await;
    let (_, events) = parse_ics(&body);
    assert_eq!(events.len(), 2, "limit=2");
}

/// Spec: §5.9.4 – long German description folds at 75 octets without
/// splitting a UTF-8 character; unfolded it equals the escaped source.
#[tokio::test]
async fn ical_long_description_folds_on_utf8_boundaries() {
    let app = common::app().await;
    let club = app
        .insert_club("tv-musterdorf", "TV Musterdorf", "active")
        .await;
    let soon = (chrono::Utc::now() + chrono::Duration::days(100))
        .format("%Y-%m-%dT10:00:00Z")
        .to_string();
    insert_event_full(
        &app,
        club,
        EvFull {
            uuid: "uuid-long",
            name: "Langes Fest",
            start: &soon,
            end: None,
            status: "scheduled",
            category: None,
            lat: None,
            lon: None,
            locality: None,
        },
    )
    .await;
    let long = "äöüß ".repeat(60); // 360 octets of 2-byte chars + spaces
    sqlx::query("UPDATE event SET content = ? WHERE uuid = 'uuid-long'")
        .bind(&long)
        .execute(&app.state.db)
        .await
        .unwrap();

    let response = app.get("/events.ics").await;
    let body = common::body_string(response).await;
    for line in body.split("\r\n") {
        assert!(line.len() <= 75, "folded at 75 octets: {}", line.len());
    }
    let unfolded = body.replace("\r\n ", "");
    let expected = format!(
        "DESCRIPTION:{}\\n\\nhttps://vereine.example/termin/uuid-long",
        long.replace('\\', "\\\\")
            .replace(';', "\\;")
            .replace(',', "\\,")
    );
    if !unfolded.contains(&expected) {
        for l in unfolded.split('\n') {
            if l.contains("DESC") || l.contains("SUMMARY") {
                eprintln!("LINE: {:?}", &l[..l.len().min(120)]);
            }
        }
        eprintln!("EXPECT: {expected:?}");
    }
    assert!(
        unfolded.contains(&expected),
        "unfolded DESCRIPTION matches the escaped source"
    );
}

/// Spec: §5.9.5, §5.9.1 – `/events.rss` and `/v/{slug}.rss`: RSS 2.0 that
/// parses with a real parser (test dev-dependency `rss`, ADR 0016); events
/// and notes newest `published` first; cancelled/deleted omitted; no date
/// window by default (`from`/`to` filter events only when given); notes
/// filtered by the club's category/place; item fields (guid
/// isPermaLink="false" = object id, link = web UI URL, RFC 822 pubDate,
/// event title `12.06.2027 – Name` in the event's timezone, note title =
/// first 80 chars, escaped description, German category label); channel
/// fields (title, link, description, language de, lastBuildDate,
/// atom:link rel=self, ttl 60); Cache-Control, ETag/304, Last-Modified.
#[tokio::test]
async fn rss_feeds_parse_ordering_items_and_channel() {
    let app = common::app().await;
    let club = app
        .insert_club_full(&clubpub::db::actors::NewClub {
            slug: "tv-musterdorf",
            name: "TV Musterdorf",
            status: "active",
            summary: Some("Turnen & Handball <gern>"),
            category: Some("sports"),
            legal_form: None,
            register_nr: None,
            register_court: None,
            website: None,
            street: None,
            postal_code: Some("66123"),
            locality: Some("Musterdorf"),
            lat: None,
            lon: None,
            keys: &common::test_keypair(),
        })
        .await;
    let soon = (chrono::Utc::now() + chrono::Duration::days(30))
        .format("%Y-%m-%dT10:00:00Z")
        .to_string();
    // Event with special chars in name/content.
    insert_event_full(
        &app,
        club,
        EvFull {
            uuid: "uuid-ev",
            name: "Sommerfest & Umzug <2027>",
            start: &soon,
            end: None,
            status: "scheduled",
            category: None,
            lat: None,
            lon: None,
            locality: None,
        },
    )
    .await;
    sqlx::query("UPDATE event SET content = 'Alle sind eingeladen! <b>fett</b> & mehr', published = '2027-05-01T10:00:00Z' WHERE uuid = 'uuid-ev'")
        .execute(&app.state.db).await.unwrap();
    // Cancelled event: omitted.
    insert_event_full(
        &app,
        club,
        EvFull {
            uuid: "uuid-cancelled",
            name: "Abgesagt",
            start: &soon,
            end: None,
            status: "cancelled",
            category: None,
            lat: None,
            lon: None,
            locality: None,
        },
    )
    .await;
    // Note with older published.
    insert_note_raw(&app, club, "uuid-note", None).await;
    sqlx::query("UPDATE note SET published = '2027-04-01T10:00:00Z' WHERE uuid = 'uuid-note'")
        .execute(&app.state.db)
        .await
        .unwrap();

    for uri in ["/events.rss", "/v/tv-musterdorf.rss"] {
        let response = app.get(uri).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/rss+xml; charset=utf-8"
        );
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "public, max-age=300"
        );
        assert!(response.headers().get(header::LAST_MODIFIED).is_some());
        let body = common::body_string(response).await;
        // Escaping in the raw XML.
        assert!(
            body.contains("Sommerfest &amp; Umzug &lt;2027&gt;"),
            "{uri}"
        );
        assert!(body.contains("&lt;b&gt;fett&lt;/b&gt; &amp; mehr"));
        // Parses as RSS.
        let channel = rss::Channel::read_from(body.as_bytes()).expect("parses as RSS");
        assert_eq!(
            channel.title(),
            if uri == "/events.rss" {
                "Vereine im Saarland"
            } else {
                "TV Musterdorf"
            }
        );
        assert_eq!(channel.language(), Some("de"));
        assert_eq!(channel.ttl(), Some("60"));
        assert!(channel
            .last_build_date()
            .map(|d: &str| d.len() >= 20)
            .unwrap_or(false));
        let atom_ns = channel.namespaces().get("atom").expect("atom namespace");
        assert_eq!(atom_ns, "http://www.w3.org/2005/Atom");
        // atom:link rel=self — the rss crate exposes it via extensions.
        let links = channel
            .extensions()
            .get("atom")
            .and_then(|m| m.get("link"))
            .expect("atom:link");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].attrs.get("rel").map(|s| s.as_str()), Some("self"));
        assert!(links[0]
            .attrs
            .get("href")
            .unwrap()
            .contains(uri.split('?').next().unwrap()));
        // Items: note older than event → event first.
        let items = channel.items();
        assert_eq!(items.len(), 2, "{uri}: cancelled omitted");
        assert_eq!(
            items[0].title().unwrap(),
            format!("{} – Sommerfest & Umzug <2027>", {
                let soon_local = chrono::DateTime::parse_from_rfc3339(&soon)
                    .unwrap()
                    .with_timezone(&chrono_tz::Europe::Berlin);
                soon_local.format("%d.%m.%Y").to_string()
            }),
            "event title with date in event timezone"
        );
        assert_eq!(
            items[0].link().unwrap(),
            "https://vereine.example/termin/uuid-ev"
        );
        let guid = items[0].guid().unwrap();
        assert_eq!(guid.value(), "https://vereine.example/e/uuid-ev");
        assert!(!guid.is_permalink());
        assert_eq!(
            items[0].pub_date().unwrap(),
            "Sat, 01 May 2027 10:00:00 GMT"
        );
        assert!(
            items[0]
                .description()
                .unwrap()
                .contains("<b>fett</b> & mehr"),
            "description unescaped by parser"
        );
        assert_eq!(items[0].categories().first().unwrap().name(), "Sport");
        // Note item: title = first 80 chars of content.
        assert_eq!(
            items[1].guid().unwrap().value(),
            "https://vereine.example/n/uuid-note"
        );
        assert_eq!(
            items[1].link().unwrap(),
            "https://vereine.example/mitteilung/uuid-note"
        );
        assert!(items[1].title().unwrap().starts_with("Hallo Welt"));
    }

    // 304 on a matching If-None-Match.
    let response = app.get("/events.rss").await;
    let etag = response.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    let response = app
        .request(
            Request::get("/events.rss")
                .header(header::IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);

    // limit (max 100).
    let response = app.get("/events.rss?limit=1").await;
    let body = common::body_string(response).await;
    assert_eq!(
        rss::Channel::read_from(body.as_bytes())
            .unwrap()
            .items()
            .len(),
        1
    );

    // from/to filter events only when given; notes stay.
    let from = (chrono::Utc::now() + chrono::Duration::days(10))
        .format("%Y-%m-%d")
        .to_string();
    let to = (chrono::Utc::now() + chrono::Duration::days(40))
        .format("%Y-%m-%d")
        .to_string();
    let response = app.get(&format!("/events.rss?from={from}&to={to}")).await;
    let body = common::body_string(response).await;
    let channel = rss::Channel::read_from(body.as_bytes()).unwrap();
    assert_eq!(
        channel.items().len(),
        2,
        "event in window + note (notes ignore dates)"
    );
    // Window excluding the event: only the note remains.
    let from2 = (chrono::Utc::now() + chrono::Duration::days(100))
        .format("%Y-%m-%d")
        .to_string();
    let to2 = (chrono::Utc::now() + chrono::Duration::days(110))
        .format("%Y-%m-%d")
        .to_string();
    let response = app.get(&format!("/events.rss?from={from2}&to={to2}")).await;
    let body = common::body_string(response).await;
    let channel = rss::Channel::read_from(body.as_bytes()).unwrap();
    assert_eq!(channel.items().len(), 1, "only the note");
    assert!(channel.items()[0].guid().unwrap().value().contains("/n/"));

    // category filter (club's category for the note, effective for the event).
    let response = app.get("/events.rss?category=music").await;
    let body = common::body_string(response).await;
    assert_eq!(
        rss::Channel::read_from(body.as_bytes())
            .unwrap()
            .items()
            .len(),
        0
    );
    let response = app.get("/events.rss?category=sports").await;
    let body = common::body_string(response).await;
    assert_eq!(
        rss::Channel::read_from(body.as_bytes())
            .unwrap()
            .items()
            .len(),
        2
    );
    // place filter via the club.
    let response = app.get("/events.rss?place=66123").await;
    let body = common::body_string(response).await;
    assert_eq!(
        rss::Channel::read_from(body.as_bytes())
            .unwrap()
            .items()
            .len(),
        2
    );
    let response = app.get("/events.rss?place=nowhere").await;
    let body = common::body_string(response).await;
    assert_eq!(
        rss::Channel::read_from(body.as_bytes())
            .unwrap()
            .items()
            .len(),
        0
    );

    // 400 on a bad parameter.
    assert_eq!(
        app.get("/events.rss?to=2027-01-01&from=2027-06-01")
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
}
