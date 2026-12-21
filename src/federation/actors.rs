//! Local actors: club as `Group` and the relay actor.
//!
//! Spec: §5.2 URL scheme, §5.4 Outgoing objects

use crate::db::actors::{find_active_actor_by_slug, find_actor_by_slug};
use crate::db::models::Actor;
use crate::error::{Error, Result};
use crate::federation::{FedData, ACTIVITY_JSON};
use activitypub_federation::http_signatures::{generate_actor_keypair, Keypair};
use activitypub_federation::kinds::actor::{ApplicationType, GroupType};
use activitypub_federation::kinds::object::{PlaceType, TombstoneType};
use activitypub_federation::protocol::context::WithContext;
use activitypub_federation::protocol::public_key::PublicKey;
use axum::extract::Path;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde::{Deserialize, Serialize};
use url::Url;

/// Generates an RSA 2048 key pair (PEM) for a new actor, used for HTTP
/// Signatures [Conv].
///
/// Spec: §5.3 `actor` (`private_key_pem`, `public_key_pem`), §5.5 HTTP
/// Signatures [Conv]
pub fn generate_keypair() -> Result<Keypair> {
    generate_actor_keypair().map_err(Error::Federation)
}

/// AS2 representation of a club as `Group` [Spec], exactly the fields of the
/// example in spec §5.4.1. `url` is the web UI page (§5.7.2 `[web]`, same host
/// as `id` – otherwise Mastodon drops it [Conv: Mastodon]); `publicKey` is
/// required for HTTP Signatures [Conv].
///
/// Spec: §5.4.1 Club (`Group`)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    #[serde(rename = "type")]
    pub kind: GroupType,
    pub id: Url,
    /// Web UI club page (§5.7.2 `[web] club` template).
    pub url: Url,
    pub preferred_username: String,
    /// `slug@domain` [FEP-2c59].
    pub webfinger: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// `created_at` of the actor row.
    pub published: String,
    /// `false`: follows are accepted automatically (§5.4.1).
    pub manually_approves_followers: bool,
    /// From `actor.discoverable` [Conv: Mastodon].
    pub discoverable: bool,
    /// From `actor.discoverable` [Conv: Mastodon].
    pub indexable: bool,
    /// `invite_only` [Conv: Mobilizon]; other values break Mobilizon (§5.4.1).
    pub openness: String,
    pub inbox: Url,
    pub outbox: Url,
    pub followers: Url,
    pub following: Url,
    pub endpoints: Endpoints,
    /// PropertyValues for website, address, register; empty ones omitted
    /// [Conv: Mastodon].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment: Vec<PropertyValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<crate::federation::objects::Place>,
    pub public_key: PublicKey,
}

/// Profile field as AS2 `PropertyValue` [Conv: Mastodon] for the `attachment`
/// of a Group (§5.4.1).
///
/// Spec: §5.4.1
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PropertyValue {
    #[serde(rename = "type")]
    pub kind: String,
    /// German label, e.g. `Webseite`, `Ort`, `Vereinsregister`.
    pub name: String,
    /// HTML for the website link, escaped text otherwise.
    pub value: String,
}

/// Extended `@context` of the Group object per spec §5.4.1 (AS2, security
/// context, schema.org/toot/Mobilizon terms).
///
/// Spec: §5.4.1
pub fn group_context() -> serde_json::Value {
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
}

/// `endpoints` of an actor [Spec 4.1].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Endpoints {
    /// Shared inbox [Spec 7.1.3].
    pub shared_inbox: Url,
}

/// AS2 representation of the relay actor (`Application`) for Mobilizon
/// instances [Conv], fields per spec §5.4.2.
///
/// Spec: §5.4.2 Relay (`Application`), §5.2 (`/relay`)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Relay {
    #[serde(rename = "type")]
    pub kind: ApplicationType,
    pub id: Url,
    /// Web UI root (`[web] base_url` + `/`).
    pub url: Url,
    pub preferred_username: String,
    /// Instance name (`[instance] name`).
    pub name: String,
    /// `false`: follows are accepted automatically.
    pub manually_approves_followers: bool,
    pub inbox: Url,
    pub outbox: Url,
    pub followers: Url,
    pub endpoints: Endpoints,
    pub public_key: PublicKey,
}

/// `GET /v/{slug}` – club per the status table of spec §5.2 [Spec 3.2]:
/// active club → `200` Group JSON (AS2 `Accept`) or `303 See Other` to the
/// web UI club URL (browser, ADR 0009: no HTML); suspended → `403` with a
/// JSON error, no `Tombstone` (AS2) or `303` (browser); deleted → `410`
/// with `Tombstone` (AS2) or `303` (browser); unknown, pending or rejected →
/// `404` for both. Feeds (`.ics`/`.rss`) answer `404` for every non-active
/// club before reaching the feed stub. The suffix dispatch stays, because
/// axum 0.7 route patterns cannot match segment suffixes.
///
/// Spec: §5.2 URL scheme + status table (AC-18, AC-26 partly), §5.4.1
pub async fn club(
    Path(slug): Path<String>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    data: FedData,
) -> Result<Response> {
    let (slug, feed) = split_feed_suffix(&slug);
    match club_access(&data, slug, Some(&headers), feed.is_some()).await? {
        ClubAccess::Active(actor) => match feed {
            Some("ics") => {
                crate::web::routes::club_ical(slug, headers.clone(), uri.clone(), &data).await
            }
            Some("rss") => {
                crate::web::routes::club_rss(slug, headers.clone(), uri.clone(), &data).await
            }
            _ => {
                if accepts_activity_json(&headers) {
                    let group = group_from_actor(&actor, &data.config)?;
                    crate::federation::json_response(
                        &WithContext::new(group, group_context()),
                        ACTIVITY_JSON,
                    )
                } else {
                    Ok(redirect_to_web(&data.config, &actor))
                }
            }
        },
        ClubAccess::Denied(response) => Ok(response),
    }
}

/// Splits a `.ics`/`.rss` suffix off the slug (axum 0.7 cannot match segment
/// suffixes, so the actor route dispatches to the feeds itself).
fn split_feed_suffix(slug: &str) -> (&str, Option<&'static str>) {
    if let Some(s) = slug.strip_suffix(".ics") {
        (s, Some("ics"))
    } else if let Some(s) = slug.strip_suffix(".rss") {
        (s, Some("rss"))
    } else {
        (slug, None)
    }
}

/// Result of the §5.2 status check for a club route.
///
/// Spec: §5.2 status table
pub enum ClubAccess {
    /// Active club – serve the route normally.
    Active(Box<Actor>),
    /// Non-active club – send this response (404 / 403 / 410 / 303).
    Denied(Response),
}

/// Applies the §5.2 status table to a route under `/v/{slug}`.
///
/// - `accept`: `Some(headers)` for the actor page, where a browser request
///   (no AS2 media type) gets `303`; `None` for protocol-only routes
///   (outbox, followers, following), which have no browser variant.
/// - `feed`: the request targets a feed (`.ics`/`.rss`) – non-active clubs
///   answer `404` there.
///
/// Spec: §5.2 status table
pub async fn club_access(
    data: &FedData,
    slug: &str,
    accept: Option<&HeaderMap>,
    feed: bool,
) -> Result<ClubAccess> {
    let Some(actor) = find_actor_by_slug(&data.db, slug).await? else {
        return Ok(ClubAccess::Denied(Error::NotFound.into_response()));
    };
    let as2 = accept.is_some_and(accepts_activity_json);
    match actor.status.as_str() {
        "active" => Ok(ClubAccess::Active(Box::new(actor))),
        "suspended" => {
            if feed {
                Ok(ClubAccess::Denied(Error::NotFound.into_response()))
            } else if as2 || accept.is_none() {
                // Revision 3: 403, no Tombstone – a 410 would make Mobilizon
                // delete its copies, and suspension is reversible (§5.11.5).
                Ok(ClubAccess::Denied(forbidden_response(&actor)?))
            } else {
                Ok(ClubAccess::Denied(redirect_to_web(&data.config, &actor)))
            }
        }
        "deleted" => {
            if feed {
                Ok(ClubAccess::Denied(Error::NotFound.into_response()))
            } else if as2 || accept.is_none() {
                Ok(ClubAccess::Denied(tombstone_response(&actor)?))
            } else {
                Ok(ClubAccess::Denied(redirect_to_web(&data.config, &actor)))
            }
        }
        // pending, rejected → 404 for every variant (§5.2).
        _ => Ok(ClubAccess::Denied(Error::NotFound.into_response())),
    }
}

/// `303 See Other` to the web UI club page (`[web] club`, ADR 0009).
///
/// Spec: §5.2 content negotiation
fn redirect_to_web(config: &crate::config::Config, actor: &Actor) -> Response {
    // In axum 0.7, `Redirect::to` is 303 See Other.
    Redirect::to(&config.web_club_url(&actor.slug)).into_response()
}

/// `403 Forbidden` with a JSON error body for a suspended club – AS2-free,
/// no `Tombstone` (§5.2 revision 3, §5.11.5).
///
/// Spec: §5.2 status table
pub fn forbidden_response(actor: &Actor) -> Result<Response> {
    let body = serde_json::json!({
        "error": "club_suspended",
        "message": format!("club '{}' is suspended", actor.slug),
    });
    let mut response = crate::federation::json_response(&body, "application/json")?;
    *response.status_mut() = StatusCode::FORBIDDEN;
    Ok(response)
}

/// AS2 `Tombstone` for a deleted club, answered with `410 Gone` and
/// `Content-Type: application/activity+json`.
/// [Conv: Mobilizon re-fetches a deleted object and deletes its copy only
/// on 410/404]. `deleted` is omitted: the actor row keeps no deletion
/// timestamp.
///
/// Spec: §5.2 status table
fn tombstone_response(actor: &Actor) -> Result<Response> {
    #[derive(Serialize)]
    struct Tombstone {
        #[serde(rename = "type")]
        kind: TombstoneType,
        id: String,
        #[serde(rename = "formerType")]
        former_type: &'static str,
    }
    let tombstone = Tombstone {
        kind: TombstoneType::Tombstone,
        id: actor.ap_id.clone(),
        former_type: "Group",
    };
    let mut response = crate::federation::json_response(
        &WithContext::new(
            tombstone,
            serde_json::json!("https://www.w3.org/ns/activitystreams"),
        ),
        ACTIVITY_JSON,
    )?;
    *response.status_mut() = StatusCode::GONE;
    Ok(response)
}

/// Content negotiation per spec §5.2 [Spec 3.2]: AS2 JSON if the `Accept`
/// header contains `application/activity+json` or the AS2 `ld+json` profile,
/// otherwise a browser request (303 to the web UI, ADR 0009).
pub fn accepts_activity_json(headers: &HeaderMap) -> bool {
    let Some(accept) = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    accept.contains(ACTIVITY_JSON)
        || accept.contains("application/ld+json; profile=\"https://www.w3.org/ns/activitystreams\"")
}

/// Builds the AS2 `Group` object of a club actor per spec §5.4.1 [Spec].
/// `location` is a `Place` only if the actor has coordinates (floats);
/// `publicKey` with `id` = `{ap_id}#main-key` is required for HTTP Signatures
/// [Conv]. `endpoints.sharedInbox` is `{base_url}/inbox` [Spec 7.1.3].
///
/// Spec: §5.4.1 Club (`Group`), §5.2 URL scheme
pub fn group_from_actor(actor: &Actor, config: &crate::config::Config) -> Result<Group> {
    let ap_id = actor_url(actor, "")?;
    let shared_inbox = Url::parse(&format!("{}/inbox", config.base_url()))
        .map_err(|err| Error::Internal(anyhow::anyhow!("invalid base_url: {err}")))?;
    let url = Url::parse(&config.web_club_url(&actor.slug))
        .map_err(|err| Error::Internal(anyhow::anyhow!("invalid web club url: {err}")))?;
    // `actor.summary` is the plain-text source; HTML is generated on output
    // (§5.3 text fields, §5.11.4).
    let summary = if actor.summary.trim().is_empty() {
        None
    } else {
        Some(crate::domain::text::plain_text_to_html(&actor.summary))
    };
    let location = club_location(actor, config);
    Ok(Group {
        kind: GroupType::Group,
        id: ap_id.clone(),
        url,
        preferred_username: actor.slug.clone(),
        webfinger: format!("{}@{}", actor.slug, config.domain),
        name: actor.name.clone(),
        summary,
        published: actor.created_at.clone(),
        manually_approves_followers: false,
        discoverable: actor.discoverable,
        indexable: actor.discoverable,
        openness: "invite_only".to_owned(),
        inbox: actor_url(actor, "/inbox")?,
        outbox: actor_url(actor, "/outbox")?,
        followers: actor_url(actor, "/followers")?,
        following: actor_url(actor, "/following")?,
        endpoints: Endpoints { shared_inbox },
        attachment: attachments(actor),
        location,
        public_key: PublicKey {
            id: format!("{ap_id}#main-key"),
            owner: ap_id,
            public_key_pem: actor.public_key_pem.clone(),
        },
    })
}

/// `location` of a club as AS2 `Place`: present when the club has
/// coordinates **or** any address field. `name` is the address line
/// (`street, postal_code locality`, empty parts left out); `latitude`/
/// `longitude` only when both are set, as floats; `address` is a
/// `PostalAddress` with `addressRegion`/`addressCountry` from `[instance]` (omitted when not configured, §5.14)
/// (empty fields omitted).
///
/// Spec: §5.4.1 Club (`location`), §5.4 general rules (floats)
fn club_location(
    actor: &Actor,
    config: &crate::config::Config,
) -> Option<crate::federation::objects::Place> {
    let has_coords = matches!((actor.lat, actor.lon), (Some(_), Some(_)));
    let has_address = [
        actor.street.as_deref(),
        actor.postal_code.as_deref(),
        actor.locality.as_deref(),
    ]
    .iter()
    .any(|f| f.is_some_and(|s| !s.is_empty()));
    if !has_coords && !has_address {
        return None;
    }
    let (latitude, longitude) = match (actor.lat, actor.lon) {
        (Some(lat), Some(lon)) => (Some(lat), Some(lon)),
        _ => (None, None),
    };
    let address = if has_address {
        Some(crate::federation::objects::PostalAddress {
            kind: "PostalAddress".to_owned(),
            street_address: non_empty(actor.street.as_deref()),
            postal_code: non_empty(actor.postal_code.as_deref()),
            address_locality: non_empty(actor.locality.as_deref()),
            address_region: non_empty(config.instance.region.as_deref()),
            address_country: non_empty(config.instance.country.as_deref()),
        })
    } else {
        None
    };
    Some(crate::federation::objects::Place {
        kind: PlaceType::Place,
        name: Some(address_line(
            actor.street.as_deref(),
            actor.postal_code.as_deref(),
            actor.locality.as_deref(),
        ))
        .filter(|line| !line.is_empty()),
        latitude,
        longitude,
        address,
    })
}

/// `Some` for a non-empty string, `None` otherwise (empty fields are
/// omitted in AS2 output).
fn non_empty(value: Option<&str>) -> Option<String> {
    value.filter(|s| !s.is_empty()).map(str::to_owned)
}

/// `attachment` PropertyValues of a club per spec §5.4.1: website (as `<a>`
/// with `rel="nofollow noopener noreferrer"`), address (`Ort`) and register
/// entry (`Vereinsregister`); empty ones are omitted. All values are escaped.
///
/// Spec: §5.4.1 [Conv: Mastodon]
fn attachments(actor: &Actor) -> Vec<PropertyValue> {
    let mut out = Vec::new();
    if let Some(website) = &actor.website {
        let host = Url::parse(website)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_else(|| website.clone());
        out.push(PropertyValue {
            kind: "PropertyValue".to_owned(),
            name: "Webseite".to_owned(),
            value: format!(
                "<a href=\"{}\" rel=\"nofollow noopener noreferrer\">{}</a>",
                escape_html(website),
                escape_html(&host)
            ),
        });
    }
    let address = address_line(
        actor.street.as_deref(),
        actor.postal_code.as_deref(),
        actor.locality.as_deref(),
    );
    if !address.is_empty() {
        out.push(PropertyValue {
            kind: "PropertyValue".to_owned(),
            name: "Ort".to_owned(),
            value: escape_html(&address),
        });
    }
    if let Some(register_nr) = &actor.register_nr {
        let value = match &actor.register_court {
            Some(court) => format!("{register_nr}, {court}"),
            None => register_nr.clone(),
        };
        out.push(PropertyValue {
            kind: "PropertyValue".to_owned(),
            name: "Vereinsregister".to_owned(),
            value: escape_html(&value),
        });
    }
    out
}

/// Address as one line: `street, postal_code locality` without empty parts
/// (same shape as the 📍 line of §5.4.3).
///
/// Spec: §5.4.1, §5.4.3
fn address_line(street: Option<&str>, postal_code: Option<&str>, locality: Option<&str>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(street) = street.filter(|s| !s.is_empty()) {
        parts.push(street.to_owned());
    }
    let city = format!(
        "{} {}",
        postal_code.unwrap_or("").trim(),
        locality.unwrap_or("").trim()
    )
    .trim()
    .to_owned();
    if !city.is_empty() {
        parts.push(city);
    }
    parts.join(", ")
}

/// Escapes HTML special characters (§5.4: the server builds the HTML, all
/// values are escaped).
///
/// Spec: §5.4 General rules
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Parses `{ap_id}{suffix}` into a `Url` (ap_id comes from our own database).
fn actor_url(actor: &Actor, suffix: &str) -> Result<Url> {
    Url::parse(&format!("{}{suffix}", actor.ap_id))
        .map_err(|err| Error::Internal(anyhow::anyhow!("invalid ap_id in database: {err}")))
}

/// `GET /relay` – relay actor as AS2 `Application` JSON [Conv] for AS2
/// requests, `303 See Other` to the web UI root (`[web] base_url` + `/`) for
/// browsers (ADR 0009).
///
/// Spec: §5.2 URL scheme, §5.4.2 Relay
pub async fn relay(headers: HeaderMap, data: FedData) -> Result<Response> {
    let actor = find_active_actor_by_slug(&data.db, "relay")
        .await?
        .ok_or(Error::NotFound)?;
    if accepts_activity_json(&headers) {
        let relay = relay_from_actor(&actor, &data.config)?;
        crate::federation::json_response(&WithContext::new(relay, group_context()), ACTIVITY_JSON)
    } else {
        Ok(Redirect::to(&format!("{}/", data.config.web_base_url())).into_response())
    }
}

/// Builds the AS2 `Application` object of the relay actor per spec §5.4.2:
/// `id` = `{base_url}/relay`, `preferredUsername` `relay`, instance name,
/// inbox/outbox/followers, `endpoints.sharedInbox`, `publicKey`,
/// `manuallyApprovesFollowers: false`.
///
/// Spec: §5.4.2 Relay, §5.2 URL scheme
pub fn relay_from_actor(actor: &Actor, config: &crate::config::Config) -> Result<Relay> {
    let ap_id = actor_url(actor, "")?;
    let shared_inbox = Url::parse(&format!("{}/inbox", config.base_url()))
        .map_err(|err| Error::Internal(anyhow::anyhow!("invalid base_url: {err}")))?;
    let url = Url::parse(&format!("{}/", config.web_base_url()))
        .map_err(|err| Error::Internal(anyhow::anyhow!("invalid web base_url: {err}")))?;
    Ok(Relay {
        kind: ApplicationType::Application,
        id: ap_id.clone(),
        url,
        preferred_username: actor.slug.clone(),
        name: actor.name.clone(),
        manually_approves_followers: false,
        inbox: actor_url(actor, "/inbox")?,
        outbox: actor_url(actor, "/outbox")?,
        followers: actor_url(actor, "/followers")?,
        endpoints: Endpoints { shared_inbox },
        public_key: PublicKey {
            id: format!("{ap_id}#main-key"),
            owner: ap_id,
            public_key_pem: actor.public_key_pem.clone(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, InstanceConfig, WebConfig};

    fn test_config() -> Config {
        Config {
            domain: "vereine.example".to_owned(),
            listen: "127.0.0.1:0".parse().unwrap(),
            data_dir: "/tmp".into(),
            admin_email: "admin@vereine.example".to_owned(),
            debug: false,
            // §5.14: the test sets its instance values explicitly.
            instance: InstanceConfig {
                name: "Test Instance".to_owned(),
                ..Default::default()
            },
            web: WebConfig::default(),
            smtp: None,
            limits: Default::default(),
            backup: Default::default(),
            legal: None,
            feeds: Default::default(),
        }
    }

    fn relay_actor() -> Actor {
        Actor {
            id: 1,
            kind: "relay".to_owned(),
            slug: "relay".to_owned(),
            ap_id: "https://vereine.example/relay".to_owned(),
            name: "Test Instance".to_owned(),
            summary: String::new(),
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
            osm_ref: None,
            status: "active".to_owned(),
            status_reason: None,
            approved_at: None,
            discoverable: true,
            private_key_pem: Some("PRIVATE".to_owned()),
            public_key_pem: "PUBLIC".to_owned(),
            created_at: "2026-12-01T10:00:00Z".to_owned(),
            updated_at: "2026-12-01T10:00:00Z".to_owned(),
        }
    }

    /// Spec: §5.4.2 – the relay `Application` object: id {base_url}/relay,
    /// preferredUsername relay, instance name, inbox/outbox/followers,
    /// sharedInbox, publicKey, manuallyApprovesFollowers false.
    #[test]
    fn relay_from_actor_matches_spec_5_4_2() {
        let config = test_config();
        let relay = relay_from_actor(&relay_actor(), &config).unwrap();
        let json = serde_json::to_value(WithContext::new(relay, group_context())).unwrap();
        assert_eq!(json["type"], "Application");
        assert_eq!(json["id"], "https://vereine.example/relay");
        assert_eq!(json["url"], "https://vereine.example/");
        assert_eq!(json["preferredUsername"], "relay");
        assert_eq!(json["name"], "Test Instance");
        assert_eq!(json["manuallyApprovesFollowers"], false);
        assert_eq!(json["inbox"], "https://vereine.example/relay/inbox");
        assert_eq!(json["outbox"], "https://vereine.example/relay/outbox");
        assert_eq!(json["followers"], "https://vereine.example/relay/followers");
        assert_eq!(
            json["endpoints"]["sharedInbox"],
            "https://vereine.example/inbox"
        );
        assert_eq!(
            json["publicKey"]["id"],
            "https://vereine.example/relay#main-key"
        );
        assert_eq!(json["publicKey"]["publicKeyPem"], "PUBLIC");
    }

    /// Spec: §5.3, §5.5 [Conv] – RSA 2048 key pair in PEM format.
    #[test]
    fn generate_keypair_returns_rsa2048_pem() {
        let keypair = generate_keypair().unwrap();
        assert!(keypair
            .private_key
            .starts_with("-----BEGIN PRIVATE KEY-----"));
        assert!(keypair.public_key.starts_with("-----BEGIN PUBLIC KEY-----"));
        // RSA 2048: SPKI PEM body is ~392 base64 characters.
        let body: String = keypair
            .public_key
            .lines()
            .filter(|l| !l.starts_with("-----"))
            .collect();
        assert!(
            (380..=400).contains(&body.len()),
            "unexpected public key length: {}",
            body.len()
        );
    }
}
