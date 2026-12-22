//! Outgoing objects: `Event` (FEP-8a8e plus Mobilizon fields), `Note`, `Place`.
//!
//! Incoming objects are parsed leniently: `#[serde(default)]`, unknown fields
//! are ignored (spec §2.2).
//!
//! Spec: §5.4 Outgoing objects

use crate::config::Config;
use crate::db::models::{Actor, Event};
use crate::domain::category::Category;
use crate::domain::dates::{
    content_html, effective_address, effective_coordinates, parse_timezone, parse_utc, summary_html,
};
use crate::error::{Error, Result};
use crate::federation::FedData;
use activitypub_federation::kinds::link::MentionType;
use activitypub_federation::kinds::object::{EventType, NoteType, PlaceType};
use axum::extract::Path;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use chrono::TimeZone;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use url::Url;

/// `as:Public` [Spec].
pub const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";

/// The extended `@context` of the Event object (AS2 + schema.org + iCal +
/// Mobilizon + FEP-8a8e) [Conv: Mobilizon does not expand JSON-LD; the
/// context is given for correctness].
///
/// Spec: §5.4.3 Event example
pub fn event_context() -> serde_json::Value {
    serde_json::json!([
        "https://www.w3.org/ns/activitystreams",
        {
            "sc": "http://schema.org#",
            "ical": "http://www.w3.org/2002/12/cal/ical#",
            "mz": "https://mobilizon.org/ns#",
            "fep8a8e": "https://w3id.org/fep/8a8e#",
            "PostalAddress": "sc:PostalAddress",
            "address": { "@id": "sc:address", "@type": "sc:PostalAddress" },
            "streetAddress": "sc:streetAddress",
            "postalCode": "sc:postalCode",
            "addressLocality": "sc:addressLocality",
            "addressRegion": "sc:addressRegion",
            "addressCountry": "sc:addressCountry",
            "category": "sc:category",
            "uuid": "sc:identifier",
            "inLanguage": "sc:inLanguage",
            "status": { "@id": "ical:status", "@type": "ical:status" },
            "timezone": { "@id": "mz:timezone", "@type": "sc:Text" },
            "joinMode": { "@id": "mz:joinMode", "@type": "mz:joinModeType" },
            "externalParticipationUrl": { "@id": "mz:externalParticipationUrl", "@type": "sc:URL" },
            "anonymousParticipationEnabled": { "@id": "mz:anonymousParticipationEnabled", "@type": "sc:Boolean" },
            "repliesModerationOption": { "@id": "mz:repliesModerationOption", "@type": "mz:repliesModerationOptionType" },
            "isOnline": { "@id": "mz:isOnline", "@type": "sc:Boolean" },
            "eventStatus": "fep8a8e:eventStatus",
            "isAllDayEvent": "fep8a8e:isAllDayEvent",
            "previousStartTime": "fep8a8e:previousStartTime",
            "commentsEnabled": "mz:commentsEnabled",
            "draft": "mz:draft",
            "sensitive": "as:sensitive"
        }
    ])
}

/// Location as AS2 `Place` [Spec], with optional `PostalAddress` (schema.org,
/// Mobilizon) [Conv].
///
/// Spec: §5.4 (club: `location`; event: `location` with `address`)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    #[serde(rename = "type")]
    pub kind: PlaceType,
    /// Omitted when empty (e.g. a club with coordinates only, §5.4.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latitude: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub longitude: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<PostalAddress>,
}

/// Postal address per schema.org `PostalAddress` [Conv: Mobilizon]. Empty
/// fields are omitted; `addressRegion`/`addressCountry` come from
/// `[instance]` region/country (§5.4.1, §5.4.3).
///
/// Spec: §5.4.1 `location.address`, §5.4.3 Event `location.address`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostalAddress {
    #[serde(rename = "type", default = "postal_address_type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub street_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postal_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address_locality: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address_region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address_country: Option<String>,
}

fn postal_address_type() -> String {
    "PostalAddress".to_owned()
}

/// Event as AS2 `Event` per FEP-8a8e with the Mobilizon fields of §5.4.3.
///
/// In the MVP, `joinMode: external` applies with `externalParticipationUrl`
/// pointing to the own event page; no RSVPs via federation. No attachments.
///
/// Spec: §5.4.3 Event
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventObject {
    #[serde(rename = "@context")]
    pub context: serde_json::Value,
    #[serde(rename = "type")]
    pub kind: EventType,
    pub id: Url,
    pub url: Url,
    pub uuid: String,
    pub attributed_to: Url,
    pub name: String,
    /// HTML with the date/place line; Mastodon shows only name, summary and
    /// the link url (§5.4.3, AC-02).
    pub summary: String,
    #[serde(rename = "mediaType")]
    pub media_type: String,
    pub content: String,
    pub content_map: HashMap<String, String>,
    /// Local offset of `timezone`, seconds precision (§5.4.3 rules).
    pub start_time: String,
    /// Always present; 23:59:59 local of the start day without `end_time`.
    pub end_time: String,
    pub timezone: String,
    pub is_all_day_event: bool,
    pub status: String,
    #[serde(rename = "ical:status")]
    pub ical_status: String,
    pub event_status: String,
    /// Mobilizon category id, upper case (§5.9.6).
    pub category: String,
    pub in_language: String,
    pub join_mode: String,
    pub external_participation_url: Url,
    pub anonymous_participation_enabled: bool,
    pub replies_moderation_option: String,
    pub comments_enabled: bool,
    pub is_online: bool,
    pub draft: bool,
    pub sensitive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Place>,
    /// While postponed (FEP-8a8e), local offset like `startTime`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_start_time: Option<String>,
    pub tag: Vec<serde_json::Value>,
    pub to: Vec<Url>,
    pub cc: Vec<Url>,
    pub published: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
}

/// Formats a local time as RFC 3339 with local offset and seconds precision,
/// e.g. `2027-06-12T14:00:00+02:00` (§5.4.3 rules).
///
/// Spec: §5.4.3
fn fmt_local(local: &chrono::DateTime<chrono_tz::Tz>) -> String {
    local.format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// Builds the AS2 `Event` object of §5.4.3 from the database row, with the
/// club fallback for address and coordinates (§5.9.2, §5.11.6).
///
/// Spec: §5.4.3 Event, §5.9.2
pub fn event_object(event: &Event, club: &Actor, config: &Config) -> Result<EventObject> {
    let tz = parse_timezone(&event.timezone)
        .map_err(|err| Error::Internal(anyhow::anyhow!("event {} timezone: {err}", event.uuid)))?;
    let start_utc = parse_utc(&event.start_time).map_err(|err| {
        Error::Internal(anyhow::anyhow!("event {} start_time: {err}", event.uuid))
    })?;
    let start_local = start_utc.with_timezone(&tz);

    // endTime is always present: without end_time 23:59:59 local of the
    // start day; all-day 23:59:59 local of the last day (§5.4.3 rules).
    let end_local = if event.all_day {
        let last_day = match &event.end_time {
            Some(end) => {
                let end_utc = parse_utc(end).map_err(|err| {
                    Error::Internal(anyhow::anyhow!("event {} end_time: {err}", event.uuid))
                })?;
                end_utc
                    .with_timezone(&tz)
                    .date_naive()
                    .pred_opt()
                    .unwrap_or_else(|| start_local.date_naive())
            }
            None => start_local.date_naive(),
        };
        let naive = last_day
            .and_hms_opt(23, 59, 59)
            .ok_or_else(|| Error::Internal(anyhow::anyhow!("invalid end date")))?;
        tz.from_local_datetime(&naive)
            .earliest()
            .ok_or_else(|| Error::Internal(anyhow::anyhow!("DST gap at end of all-day event")))?
    } else {
        match &event.end_time {
            Some(end) => parse_utc(end)
                .map_err(|err| {
                    Error::Internal(anyhow::anyhow!("event {} end_time: {err}", event.uuid))
                })?
                .with_timezone(&tz),
            None => {
                let naive = start_local
                    .date_naive()
                    .and_hms_opt(23, 59, 59)
                    .ok_or_else(|| Error::Internal(anyhow::anyhow!("invalid start date")))?;
                tz.from_local_datetime(&naive)
                    .earliest()
                    .ok_or_else(|| Error::Internal(anyhow::anyhow!("DST gap at 23:59:59")))?
            }
        }
    };

    let summary = summary_html(event, club, &tz, config.locale())
        .map_err(|err| Error::Internal(anyhow::anyhow!("event {} summary: {err}", event.uuid)))?;
    let content = content_html(event, club, &tz, config.locale())
        .map_err(|err| Error::Internal(anyhow::anyhow!("event {} content: {err}", event.uuid)))?;

    // Status mapping of the §5.4.3 table.
    let (status, event_status) = match event.status.as_str() {
        "scheduled" => ("CONFIRMED", "EventScheduled"),
        "cancelled" => ("CANCELLED", "EventCancelled"),
        "postponed" => ("TENTATIVE", "EventPostponed"),
        other => {
            return Err(Error::Internal(anyhow::anyhow!(
                "unknown event status {other:?}"
            )))
        }
    };

    // Effective category: event's own, else the club's; unknown → MEETING.
    let category =
        Category::from_slug_or_default(event.category.as_deref().or(club.category.as_deref()))
            .mobilizon_id()
            .to_owned();

    // Location with club fallback (§5.9.2, §5.11.6).
    let (name, street, postal_code, locality) = effective_address(event, club);
    let (lat, lon) = effective_coordinates(event, club);
    let address = if street.is_some() || postal_code.is_some() || locality.is_some() {
        Some(PostalAddress {
            kind: postal_address_type(),
            street_address: street.map(|s| s.to_owned()),
            postal_code: postal_code.map(|s| s.to_owned()),
            address_locality: locality.map(|s| s.to_owned()),
            address_region: config.instance.region.clone(),
            address_country: config.instance.country.clone(),
        })
    } else {
        None
    };
    let location = if name.is_some() || address.is_some() || (lat.is_some() && lon.is_some()) {
        Some(Place {
            kind: PlaceType::Place,
            name: name.map(|s| s.to_owned()),
            latitude: lat,
            longitude: lon,
            address,
        })
    } else {
        None
    };

    let ap_id = format!("{}/e/{}", config.base_url(), event.uuid);
    let club_ap_id = club.ap_id.clone();
    let web_url = config.web_event_url(&event.uuid);
    let previous_start_time = match (&event.previous_start_time, event.status.as_str()) {
        (Some(prev), "postponed") => Some(
            parse_utc(prev)
                .map_err(|err| {
                    Error::Internal(anyhow::anyhow!(
                        "event {} previous_start_time: {err}",
                        event.uuid
                    ))
                })?
                .with_timezone(&tz)
                .format("%Y-%m-%dT%H:%M:%S%:z")
                .to_string(),
        ),
        _ => None,
    };

    Ok(EventObject {
        context: event_context(),
        kind: EventType::Event,
        id: Url::parse(&ap_id).map_err(|err| Error::Internal(anyhow::anyhow!("ap_id: {err}")))?,
        url: Url::parse(&web_url)
            .map_err(|err| Error::Internal(anyhow::anyhow!("web url: {err}")))?,
        uuid: event.uuid.clone(),
        attributed_to: Url::parse(&club_ap_id)
            .map_err(|err| Error::Internal(anyhow::anyhow!("club ap_id: {err}")))?,
        name: event.name.clone(),
        summary,
        media_type: "text/html".to_owned(),
        content: content.clone(),
        // §5.14: contentMap key and inLanguage are the instance language.
        content_map: HashMap::from([(config.locale().tag().to_owned(), content)]),
        start_time: fmt_local(&start_local),
        end_time: fmt_local(&end_local),
        timezone: event.timezone.clone(),
        is_all_day_event: event.all_day,
        status: status.to_owned(),
        ical_status: status.to_owned(),
        event_status: event_status.to_owned(),
        category,
        in_language: config.locale().tag().to_owned(),
        join_mode: "external".to_owned(),
        external_participation_url: Url::parse(&web_url)
            .map_err(|err| Error::Internal(anyhow::anyhow!("web url: {err}")))?,
        anonymous_participation_enabled: false,
        replies_moderation_option: "allow_all".to_owned(),
        comments_enabled: true,
        is_online: false,
        draft: false,
        sensitive: false,
        location,
        previous_start_time,
        tag: Vec::new(),
        to: vec![
            Url::parse(PUBLIC).map_err(|err| Error::Internal(anyhow::anyhow!("public: {err}")))?
        ],
        cc: vec![Url::parse(&format!("{club_ap_id}/followers"))
            .map_err(|err| Error::Internal(anyhow::anyhow!("followers url: {err}")))?],
        published: event.published.clone(),
        updated: event.updated.clone(),
    })
}

/// Validates a serialized Event object against the §5.4.3 rules (AC-12):
/// enum values only from the mapping, `name` 3–200 characters without `<`/`>`,
/// `endTime` present and ≥ `startTime`, `as:Public` in `to`, float coordinates,
/// date and place in `summary` and `content`. Returns all violations.
///
/// Spec: §5.4.3 Rules, §5.8 AC-12
pub fn validate_event_object(value: &serde_json::Value) -> Vec<String> {
    let mut errors: Vec<String> = Vec::new();
    let mut err = |msg: String| errors.push(msg);

    if value["type"] != "Event" {
        err("type must be Event".to_owned());
    }
    let name = value["name"].as_str().unwrap_or("");
    let name_len = name.chars().count();
    if !(3..=200).contains(&name_len) {
        err(format!("name length {name_len} outside 3–200"));
    }
    if name.contains('<') || name.contains('>') {
        err("name must not contain < or >".to_owned());
    }
    for field in ["status", "ical:status"] {
        let v = value[field].as_str().unwrap_or("");
        if !matches!(v, "CONFIRMED" | "CANCELLED" | "TENTATIVE") {
            err(format!("{field} = {v:?} not in enum"));
        }
    }
    let event_status = value["eventStatus"].as_str().unwrap_or("");
    if !matches!(
        event_status,
        "EventScheduled" | "EventCancelled" | "EventPostponed"
    ) {
        err(format!("eventStatus = {event_status:?} not in enum"));
    }
    if value["joinMode"].as_str() != Some("external") {
        err("joinMode must be external".to_owned());
    }
    if value["repliesModerationOption"].as_str() != Some("allow_all") {
        err("repliesModerationOption must be allow_all".to_owned());
    }
    let category = value["category"].as_str().unwrap_or("");
    let valid_categories: Vec<&str> = Category::ALL.iter().map(|c| c.mobilizon_id()).collect();
    if !valid_categories.contains(&category) {
        err(format!("category {category:?} not a Mobilizon id (§5.9.6)"));
    }
    // endTime present and >= startTime (both RFC 3339 with offset).
    let start = value["startTime"].as_str().unwrap_or("");
    let end = value["endTime"].as_str().unwrap_or("");
    if end.is_empty() {
        err("endTime missing".to_owned());
    }
    let start_parsed = chrono::DateTime::parse_from_rfc3339(start);
    let end_parsed = chrono::DateTime::parse_from_rfc3339(end);
    match (&start_parsed, &end_parsed) {
        (Ok(s), Ok(e)) => {
            if e < s {
                err("endTime < startTime".to_owned());
            }
        }
        _ => err("startTime/endTime not RFC 3339 with offset".to_owned()),
    }
    // as:Public in to.
    let to_ok = value["to"]
        .as_array()
        .map(|a| a.iter().any(|u| u.as_str() == Some(PUBLIC)))
        .unwrap_or(false);
    if !to_ok {
        err("as:Public missing in to".to_owned());
    }
    // Coordinates are finite floats when present.
    if let Some(loc) = value.get("location") {
        for field in ["latitude", "longitude"] {
            if let Some(v) = loc.get(field) {
                match v.as_f64() {
                    Some(f) if f.is_finite() => {}
                    _ => err(format!("location.{field} is not a finite float")),
                }
            }
        }
    }
    // Date and place in summary and content (AC-02/AC-12).
    let summary = value["summary"].as_str().unwrap_or("");
    let content = value["content"].as_str().unwrap_or("");
    if !summary.contains("📅") {
        err("summary lacks the 📅 date line".to_owned());
    }
    if !content.contains("📅") {
        err("content lacks the 📅 date line".to_owned());
    }
    errors
}

/// Announcement as AS2 `Note`: `id` = `{base_url}/n/{uuid}`, `url` = web UI
/// announcement URL, `attributedTo` = club, `content` and
/// `contentMap.{language}` (`{language}` = `[instance] language`, §5.14; HTML
/// from the plain-text source, §5.11.4), `published`, `updated`,
/// `sensitive: false`, `to: [Public]`, `cc: [club followers]`. No `summary`
/// (Mastodon would show it as a content warning on a Note) [Spec]. A reply to
/// an inbox item adds `inReplyTo`, the author in `cc` and a `Mention`.
///
/// Spec: §5.4.4 Announcement, §5.3 `note`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteObject {
    #[serde(rename = "type")]
    pub kind: NoteType,
    pub id: Url,
    pub url: Url,
    pub attributed_to: Url,
    pub content: String,
    pub content_map: HashMap<String, String>,
    pub published: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
    pub sensitive: bool,
    /// The remote object a reply answers [Spec]; absent on announcements.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<Url>,
    pub to: Vec<Url>,
    pub cc: Vec<Url>,
    /// The author of `in_reply_to` as a `Mention`, so that Mastodon notifies
    /// them [Conv: Mastodon].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tag: Vec<MentionTag>,
}

/// `Mention` tag of a reply.
///
/// Spec: §5.4.4 (reply to an inbox item)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MentionTag {
    #[serde(rename = "type")]
    pub kind: MentionType,
    pub href: Url,
    pub name: String,
}

/// Builds the AS2 `Note` of an announcement per §5.4.4 from the stored
/// plain-text `content` (HTML is generated deterministically on output,
/// §5.11.4).
///
/// Spec: §5.4.4 Announcement, §5.11.4
pub fn note_object(
    note: &crate::db::models::Note,
    club: &Actor,
    config: &Config,
) -> Result<NoteObject> {
    let base = config.base_url();
    let id = Url::parse(&format!("{base}/n/{}", note.uuid))
        .map_err(|err| Error::Internal(anyhow::anyhow!("invalid base_url: {err}")))?;
    let url = Url::parse(&config.web_note_url(&note.uuid))
        .map_err(|err| Error::Internal(anyhow::anyhow!("invalid web note url: {err}")))?;
    let attributed_to = Url::parse(&club.ap_id)
        .map_err(|err| Error::Internal(anyhow::anyhow!("invalid ap_id in database: {err}")))?;
    let followers = Url::parse(&format!("{}/followers", club.ap_id))
        .map_err(|err| Error::Internal(anyhow::anyhow!("invalid ap_id in database: {err}")))?;
    let content = crate::domain::text::plain_text_to_html(&note.content);
    // §5.14: contentMap key is the instance language.
    let mut content_map = HashMap::new();
    content_map.insert(config.locale().tag().to_owned(), content.clone());
    let remote_url = |uri: &String| {
        Url::parse(uri)
            .map_err(|err| Error::Internal(anyhow::anyhow!("note {} reply: {err}", note.uuid)))
    };
    let in_reply_to = note.in_reply_to.as_ref().map(remote_url).transpose()?;
    let reply_to_actor = note
        .reply_to_actor_id
        .as_ref()
        .map(remote_url)
        .transpose()?;
    let mut cc = vec![followers];
    let mut tag = Vec::new();
    if let Some(href) = reply_to_actor {
        cc.push(href.clone());
        tag.push(MentionTag {
            kind: MentionType::Mention,
            name: note
                .reply_to_handle
                .clone()
                .unwrap_or_else(|| href.to_string()),
            href,
        });
    }
    Ok(NoteObject {
        kind: NoteType::Note,
        id,
        url,
        attributed_to,
        content,
        content_map,
        published: note.published.clone(),
        updated: note.updated.clone(),
        sensitive: false,
        in_reply_to,
        to: vec![
            Url::parse(PUBLIC).map_err(|err| Error::Internal(anyhow::anyhow!("public: {err}")))?
        ],
        cc,
        tag,
    })
}

/// `GET /e/{uuid}` – the Event object per §5.4.3. Content negotiation per
/// §5.2: AS2 `Accept` → the Event with `Content-Type: application/activity+json`;
/// otherwise `303 See Other` to the web UI event URL. Status table (§5.2):
/// unknown event or club pending/rejected → `404`; suspended club → AS2
/// `403` with the JSON error `club_suspended`, browser `303`; deleted event
/// or deleted club → AS2 `410` with a `Tombstone` (`formerType: "Event"`,
/// `deleted` when known), browser `303`.
///
/// Spec: §5.2 URL scheme + status table, §5.4.3 Event, §5.8 AC-13
pub async fn event(
    Path(uuid): Path<String>,
    headers: HeaderMap,
    data: FedData,
) -> Result<Response> {
    use crate::db::actors::find_actor_by_id;
    use crate::db::events::find_event_by_uuid;
    use crate::federation::actors::{accepts_activity_json, forbidden_response};
    use crate::federation::{json_response, ACTIVITY_JSON};

    let as2 = accepts_activity_json(&headers);
    let Some(event) = find_event_by_uuid(&data.db, &uuid).await? else {
        return Err(Error::NotFound);
    };
    let Some(club) = find_actor_by_id(&data.db, event.actor_id).await? else {
        return Err(Error::NotFound);
    };
    let web_redirect =
        || Ok(axum::response::Redirect::to(&data.config.web_event_url(&uuid)).into_response());
    match club.status.as_str() {
        "active" => {
            if event.deleted.is_some() {
                if as2 {
                    event_tombstone_response(&event, &data.config)
                } else {
                    web_redirect()
                }
            } else if as2 {
                let object = event_object(&event, &club, &data.config)?;
                json_response(&object, ACTIVITY_JSON)
            } else {
                web_redirect()
            }
        }
        "suspended" => {
            if as2 {
                forbidden_response(&club)
            } else {
                web_redirect()
            }
        }
        "deleted" => {
            if as2 {
                event_tombstone_response(&event, &data.config)
            } else {
                web_redirect()
            }
        }
        // pending, rejected, unknown → 404 (§5.2).
        _ => Err(Error::NotFound),
    }
}

/// AS2 `Tombstone` for a deleted event (or an event of a deleted club),
/// answered `410 Gone` with `Content-Type: application/activity+json`;
/// `deleted` is included when known (§5.2 status table).
///
/// Spec: §5.2 status table, §5.4.3, §5.8 AC-13
fn event_tombstone_response(event: &Event, config: &Config) -> Result<Response> {
    tombstone_response(
        format!("{}/e/{}", config.base_url(), event.uuid),
        "Event",
        event.deleted.clone(),
    )
}

/// AS2 `Tombstone` for a deleted announcement, answered `410 Gone`
/// (`formerType: "Note"`, `deleted` when known) (§5.2 status table).
///
/// Spec: §5.2 status table, §5.4.4
fn note_tombstone_response(note: &crate::db::models::Note, config: &Config) -> Result<Response> {
    tombstone_response(
        format!("{}/n/{}", config.base_url(), note.uuid),
        "Note",
        note.deleted.clone(),
    )
}

/// Shared `410 Gone` response with an AS2 `Tombstone` body
/// (`Content-Type: application/activity+json`).
///
/// Spec: §5.2 status table
fn tombstone_response(
    id: String,
    former_type: &'static str,
    deleted: Option<String>,
) -> Result<Response> {
    use activitypub_federation::kinds::object::TombstoneType;
    use activitypub_federation::protocol::context::WithContext;
    use axum::http::StatusCode;

    #[derive(Serialize)]
    struct Tombstone {
        #[serde(rename = "type")]
        kind: TombstoneType,
        id: String,
        #[serde(rename = "formerType")]
        former_type: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        deleted: Option<String>,
    }
    let tombstone = Tombstone {
        kind: TombstoneType::Tombstone,
        id,
        former_type,
        deleted,
    };
    let mut response = crate::federation::json_response(
        &WithContext::new(
            tombstone,
            serde_json::json!("https://www.w3.org/ns/activitystreams"),
        ),
        crate::federation::ACTIVITY_JSON,
    )?;
    *response.status_mut() = StatusCode::GONE;
    Ok(response)
}

/// `GET /n/{uuid}` – announcement as HTML or AS2 JSON.
///
/// Spec: §5.2 URL scheme
/// `GET /n/{uuid}` – the announcement as AS2 `Note` per §5.4.4. Content
/// negotiation per §5.2: AS2 `Accept` → the Note with
/// `Content-Type: application/activity+json`; otherwise `303 See Other` to
/// the web UI note URL. Status table (§5.2) as for events: unknown note or
/// club pending/rejected → `404`; suspended club → AS2 `403` with the JSON
/// error `club_suspended`, browser `303`; deleted note or deleted club →
/// AS2 `410` with a `Tombstone` (`formerType: "Note"`, `deleted` when
/// known), browser `303`.
///
/// Spec: §5.2 URL scheme + status table, §5.4.4 Announcement
pub async fn note(Path(uuid): Path<String>, headers: HeaderMap, data: FedData) -> Result<Response> {
    use crate::db::actors::find_actor_by_id;
    use crate::db::notes::find_note_by_uuid;
    use crate::federation::actors::{accepts_activity_json, forbidden_response};
    use crate::federation::{json_response, ACTIVITY_JSON};

    let as2 = accepts_activity_json(&headers);
    let Some(note) = find_note_by_uuid(&data.db, &uuid).await? else {
        return Err(Error::NotFound);
    };
    let Some(club) = find_actor_by_id(&data.db, note.actor_id).await? else {
        return Err(Error::NotFound);
    };
    let web_redirect =
        || Ok(axum::response::Redirect::to(&data.config.web_note_url(&uuid)).into_response());
    match club.status.as_str() {
        "active" => {
            if note.deleted.is_some() {
                if as2 {
                    note_tombstone_response(&note, &data.config)
                } else {
                    web_redirect()
                }
            } else if as2 {
                let object = note_object(&note, &club, &data.config)?;
                json_response(&object, ACTIVITY_JSON)
            } else {
                web_redirect()
            }
        }
        "suspended" => {
            if as2 {
                forbidden_response(&club)
            } else {
                web_redirect()
            }
        }
        "deleted" => {
            if as2 {
                note_tombstone_response(&note, &data.config)
            } else {
                web_redirect()
            }
        }
        // pending, rejected, unknown → 404 (§5.2).
        _ => Err(Error::NotFound),
    }
}
