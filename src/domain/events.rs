//! Event lifecycle: `create_event`, `update_event`, `cancel_event`,
//! `delete_event` – domain functions behind the API; the `_tx` variants run
//! inside a caller's transaction (§5.15.5). Each validates input per §5.10.5 `EventInput`, applies the state table of
//! §5.11.3 and federates per §5.6/§5.4.5.
//!
//! Spec: §5.11.3 Event lifecycle, §5.10.5 EventInput, §5.10.6 Error codes,
//! §5.6 Delivery, §5.11.6 Locations

use crate::config::Config;
use crate::db::events::{find_event_by_uuid, list_due_federation_events};
use crate::db::models::{Actor, Event};
use crate::domain::category::Category;
use crate::domain::dates::{local_midnight_utc, parse_timezone};
use crate::domain::error::{DomainError, DomainResult};
use crate::domain::text::{validate_description, validate_location_name};
use crate::federation::objects::event_object;
use crate::federation::FedData;
use chrono::{DateTime, NaiveDate, NaiveDateTime, SubsecRound, TimeZone, Utc};
use sqlx::{SqliteConnection, SqliteExecutor};

/// Maximum event duration: 14 days (§5.11.3).
///
/// Spec: §5.11.3
pub const MAX_DURATION_DAYS: i64 = 14;

/// Coalescing delay for `Update{Event}`: `federate_after = now + 60 s`
/// (§5.11.3). Overridable in tests via `AppState`.
///
/// Spec: §5.11.3
pub const FEDERATE_AFTER_SECS: u64 = 60;

/// Input for create/update, per §5.10.5 `EventInput`. On update, `None`
/// fields are unchanged; `Some("")` clears a text field to NULL. `status` is
/// PATCH-only (`scheduled` or `postponed`).
///
/// `lat`/`lon` use `Option<Option<f64>>` (JSON Merge Patch, §5.10.1):
/// `None` = unchanged, `Some(None)` = clear to NULL, `Some(Some(x))` = set.
///
/// Spec: §5.10.1, §5.10.5 EventInput
#[derive(Debug, Clone, Default)]
pub struct EventInput {
    pub name: Option<String>,
    pub description: Option<String>,
    /// `None` = inherit the club's category.
    pub category: Option<String>,
    pub all_day: Option<bool>,
    /// `YYYY-MM-DDTHH:MM` (timed) or `YYYY-MM-DD` (all-day), in `timezone`.
    pub start_local: Option<String>,
    pub end_local: Option<String>,
    /// IANA name, default `[instance] timezone`.
    pub timezone: Option<String>,
    pub location_name: Option<String>,
    pub street: Option<String>,
    pub postal_code: Option<String>,
    pub locality: Option<String>,
    /// `None` = unchanged, `Some(None)` = clear, `Some(Some(x))` = set.
    pub lat: Option<Option<f64>>,
    /// `None` = unchanged, `Some(None)` = clear, `Some(Some(x))` = set.
    pub lon: Option<Option<f64>>,
    /// PATCH only: `scheduled` or `postponed`.
    pub status: Option<String>,
}

/// Generates a UUID v4 (immutable object id, §5.4.5).
///
/// Spec: §5.4.5 (UUID v4)
pub fn new_uuid() -> String {
    let mut bytes = [0u8; 16];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // variant 1
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

/// RFC 3339 UTC now (storage convention §5.3).
fn now_utc() -> DateTime<Utc> {
    Utc::now()
}

fn now_str() -> String {
    now_utc().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Adds seconds to an RFC 3339 timestamp (falls back to now on a parse error).
pub(crate) fn add_seconds(rfc3339: &str, secs: i64) -> String {
    let parsed = DateTime::parse_from_rfc3339(rfc3339)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| now_utc());
    (parsed + chrono::Duration::seconds(secs))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// Strictly increasing `updated` (§5.4.3: every `Update` carries an `updated`
/// strictly greater than the previous one).
///
/// Spec: §5.4.3 Rules [Conv: Mastodon]
pub(crate) fn next_updated(previous: &Option<String>) -> String {
    // Whole seconds, as stored: a fraction would compare as "later" than the
    // previous value of the same second and repeat it.
    let mut updated = now_utc().trunc_subsecs(0);
    if let Some(old) = previous {
        if let Ok(old) = DateTime::parse_from_rfc3339(old) {
            if updated <= old.with_timezone(&Utc) {
                updated = old.with_timezone(&Utc) + chrono::Duration::seconds(1);
            }
        }
    }
    updated.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Loads the event and checks the club/event state (§5.11.3): suspended club
/// → `forbidden`; deleted event → `gone`; missing or another club's event →
/// `not_found` (§5.10.6: 404, no information leak).
///
/// Spec: §5.11.3 (state table), §5.11.5, §5.10.6
async fn load_live_event(
    executor: impl SqliteExecutor<'_>,
    club: &Actor,
    uuid: &str,
) -> DomainResult<Event> {
    if club.status == "suspended" {
        return Err(DomainError::Forbidden);
    }
    let event = find_event_by_uuid(executor, uuid)
        .await
        .map_err(DomainError::internal)?
        .ok_or(DomainError::NotFound)?;
    if event.deleted.is_some() {
        return Err(DomainError::Gone);
    }
    if event.actor_id != club.id {
        return Err(DomainError::NotFound);
    }
    Ok(event)
}

/// Validates `name` (§5.4.3/§5.10.5: 3–200 characters, no `<`/`>`).
///
/// Spec: §5.4.3 Rules, §5.10.5, §5.10.6 field codes
pub fn validate_name(name: &str) -> DomainResult<()> {
    let len = name.chars().count();
    if len < 3 {
        return Err(DomainError::validation("name", "too_short"));
    }
    if len > 200 {
        return Err(DomainError::validation("name", "too_long"));
    }
    if name.contains('<') || name.contains('>') {
        return Err(DomainError::validation("name", "invalid_format"));
    }
    Ok(())
}

/// The postal-code rule (§5.11.6, §5.14) without a `Config`: with the
/// pattern the regex decides, otherwise any 1–16 characters. Shared with
/// `feed_import::classify`, which holds the pattern, not the config.
///
/// Spec: §5.10.5 Address, §5.11.6, §5.14
pub(crate) fn postal_code_valid(pattern: Option<&regex::Regex>, pc: &str) -> bool {
    match pattern {
        Some(re) => re.is_match(pc),
        None => (1..=16).contains(&pc.chars().count()),
    }
}

/// Validates a postal code: with `[instance] postal_code_pattern` when set
/// (regex match), otherwise any 1–16 characters (§5.11.6, §5.14).
///
/// Spec: §5.10.5 Address, §5.11.6, §5.14
pub(crate) fn validate_postal_code(config: &Config, pc: &str) -> DomainResult<()> {
    if postal_code_valid(config.postal_code_regex().as_ref(), pc) {
        Ok(())
    } else {
        Err(DomainError::validation(
            "address.postal_code",
            "invalid_format",
        ))
    }
}

/// The coordinate rules (§5.11.6) without a `Config`: `lat` and `lon` both
/// or none (`incomplete_location`), inside `bbox` when set
/// (`outside_region`). Returns the violated rule's code. Shared with
/// `feed_import::classify`, which holds the bbox, not the config.
///
/// Spec: §5.11.6, §5.10.5 Location, §5.10.6
pub(crate) fn coordinate_error(
    bbox: Option<[f64; 4]>,
    lat: Option<f64>,
    lon: Option<f64>,
) -> Option<&'static str> {
    match (lat, lon) {
        (None, None) => None,
        (Some(lat), Some(lon)) => {
            if let Some([min_lon, min_lat, max_lon, max_lat]) = bbox {
                if !(min_lon..=max_lon).contains(&lon) || !(min_lat..=max_lat).contains(&lat) {
                    return Some("outside_region");
                }
            }
            None
        }
        _ => Some("incomplete_location"),
    }
}

/// Validates lat/lon: both or none (`incomplete_location`), inside
/// `[instance] bbox` (`outside_region`), rounded to 6 decimals (§5.11.6).
///
/// Spec: §5.11.6, §5.10.5 Location, §5.10.6
pub(crate) fn validate_coordinates(
    config: &Config,
    lat: Option<f64>,
    lon: Option<f64>,
) -> DomainResult<(Option<f64>, Option<f64>)> {
    if let Some(code) = coordinate_error(config.instance.bbox, lat, lon) {
        return Err(DomainError::validation("location", code));
    }
    Ok(match (lat, lon) {
        (Some(lat), Some(lon)) => (
            Some((lat * 1e6).round() / 1e6),
            Some((lon * 1e6).round() / 1e6),
        ),
        _ => (None, None),
    })
}

/// Which §5.10.5 time-range rules a resolved start/end pair violates.
/// Callers map the flags to errors in their own order, so existing
/// behaviour does not change. Shared with `feed_import::classify`.
///
/// Spec: §5.10.5 EventInput rules, §5.11.3
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct TimeRangeProblems {
    pub end_before_start: bool,
    pub too_long_duration: bool,
    /// Only on create (§5.11.3: an event cannot start in the past).
    pub start_in_past: bool,
}

/// The §5.10.5 time-range rules for a resolved start/end pair:
/// `end_before_start`, `too_long_duration` (14 days, §5.11.3) and
/// `start_in_past` on create. Shared with `feed_import::classify`.
///
/// Spec: §5.10.5 EventInput rules, §5.11.3
pub(crate) fn time_range_problems(
    start: DateTime<Utc>,
    end: Option<DateTime<Utc>>,
    is_create: bool,
    now: DateTime<Utc>,
) -> TimeRangeProblems {
    let (end_before_start, too_long_duration) = match end {
        Some(end) => (end < start, (end - start).num_days() > MAX_DURATION_DAYS),
        None => (false, false),
    };
    TimeRangeProblems {
        end_before_start,
        too_long_duration,
        start_in_past: is_create && start < now,
    }
}

/// Parses a local datetime (`YYYY-MM-DDTHH:MM`) or date (`YYYY-MM-DD`) in `tz`.
/// DST gap → `invalid_local_time`; ambiguous → earlier instant (§5.10.5).
///
/// Spec: §5.10.5 EventInput times, §5.10.6 `invalid_local_time`
fn parse_local(
    input: &str,
    all_day: bool,
    tz: &chrono_tz::Tz,
    field: &'static str,
) -> DomainResult<DateTime<Utc>> {
    if all_day {
        let date = NaiveDate::parse_from_str(input, "%Y-%m-%d")
            .map_err(|_| DomainError::validation(field, "invalid_format"))?;
        local_midnight_utc(date, tz)
            .map_err(|_| DomainError::validation(field, "invalid_local_time"))
    } else {
        let naive = NaiveDateTime::parse_from_str(input, "%Y-%m-%dT%H:%M")
            .map_err(|_| DomainError::validation(field, "invalid_format"))?;
        match tz.from_local_datetime(&naive) {
            chrono::LocalResult::Single(dt) => Ok(dt.with_timezone(&Utc)),
            chrono::LocalResult::Ambiguous(earliest, _) => Ok(earliest.with_timezone(&Utc)), // earlier instant
            chrono::LocalResult::None => Err(DomainError::validation(field, "invalid_local_time")), // DST gap
        }
    }
}

/// Resolves and validates the time fields after merging `input` over `event`
/// (update) or the defaults (create): `end_local` after `start_local`
/// (`end_before_start`), at most 14 days (`too_long_duration`), start not in
/// the past on create (`start_in_past`). All-day events are stored as local
/// midnight of the first day and local midnight **after** the last day
/// (exclusive), in `timezone` converted to UTC (§5.3).
///
/// Spec: §5.10.5 EventInput rules, §5.3 (all-day storage), §5.11.3
#[allow(clippy::type_complexity)]
fn resolve_times(
    config: &Config,
    existing: Option<&Event>,
    input: &EventInput,
    is_create: bool,
) -> DomainResult<(String, Option<String>, bool, String)> {
    let all_day = input
        .all_day
        .unwrap_or(existing.map(|e| e.all_day).unwrap_or(false));
    let timezone = match input.timezone.clone() {
        Some(tz) => tz,
        None => existing
            .map(|e| e.timezone.clone())
            .unwrap_or_else(|| config.instance.timezone.clone()),
    };
    let tz = parse_timezone(&timezone)?;

    let start_str = input
        .start_local
        .clone()
        .or_else(|| existing.map(|e| e.start_time.clone()))
        .ok_or(DomainError::validation("start_local", "required"))?;
    // On create, start_local is a local time from the input; on update
    // without a new start it is the stored UTC timestamp (has a 'Z' suffix).
    let start = if is_create || input.start_local.is_some() {
        parse_local(&start_str, all_day, &tz, "start_local")?
    } else {
        chrono::DateTime::parse_from_rfc3339(&start_str)
            .map(|d| d.with_timezone(&Utc))
            .map_err(|_| DomainError::validation("start_local", "invalid_format"))?
    };

    let end = match &input.end_local {
        Some(e) if !e.is_empty() => Some(parse_local(e, all_day, &tz, "end_local")?),
        Some(_) => None, // empty string clears the end
        None => match existing.and_then(|e| e.end_time.clone()) {
            Some(e) => Some(
                chrono::DateTime::parse_from_rfc3339(&e)
                    .map(|d| d.with_timezone(&Utc))
                    .map_err(|_| DomainError::validation("end_local", "invalid_format"))?,
            ),
            None => None,
        },
    };

    let range = time_range_problems(start, end, is_create, now_utc());
    if range.end_before_start {
        return Err(DomainError::validation("end_local", "end_before_start"));
    }
    if range.too_long_duration {
        return Err(DomainError::validation("end_local", "too_long_duration"));
    }
    if range.start_in_past {
        return Err(DomainError::validation("start_local", "start_in_past"));
    }

    // All-day storage (§5.3): local midnight of the first day and local
    // midnight after the last day (exclusive); `end_local` is an inclusive
    // date (§5.10.5).
    let (start_stored, end_stored) = if all_day {
        let start_date = start.with_timezone(&tz).date_naive();
        let last_day = match end {
            Some(e) => e.with_timezone(&tz).date_naive(),
            None => start_date,
        };
        let after_last_day = last_day
            .succ_opt()
            .ok_or(DomainError::validation("end_local", "invalid_format"))?;
        let start_utc = local_midnight_utc(start_date, &tz)
            .map_err(|_| DomainError::validation("start_local", "invalid_local_time"))?;
        let end_utc = local_midnight_utc(after_last_day, &tz)
            .map_err(|_| DomainError::validation("end_local", "invalid_local_time"))?;
        (start_utc, Some(end_utc))
    } else {
        (start, end)
    };

    Ok((
        start_stored.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        end_stored.map(|e| e.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
        all_day,
        timezone,
    ))
}

/// Validates the scalar input fields (name, description, category, location
/// name, address, coordinates).
///
/// Spec: §5.10.5 EventInput, §5.11.4 (limits), §5.11.6, §5.9.6
fn validate_fields(config: &Config, input: &EventInput) -> DomainResult<()> {
    if let Some(name) = &input.name {
        validate_name(name)?;
    }
    if let Some(desc) = &input.description {
        validate_description(desc)?;
    }
    if let Some(cat) = &input.category {
        if !cat.is_empty() && Category::from_slug(cat).is_none() {
            return Err(DomainError::validation("category", "invalid_choice"));
        }
    }
    if let Some(loc) = &input.location_name {
        validate_location_name(loc)?;
    }
    if let Some(pc) = &input.postal_code {
        if !pc.is_empty() {
            validate_postal_code(config, pc)?;
        }
    }
    // Validate coordinates only when they are being set (not unchanged).
    // `Some(None)` (clear) is always valid.
    if input.lat.is_some() || input.lon.is_some() {
        validate_coordinates(config, input.lat.flatten(), input.lon.flatten())?;
    }
    Ok(())
}

/// The coalescing delay in seconds (default 60, §5.11.3; tests lower it via
/// `AppState`).
///
/// Spec: §5.11.3
pub(crate) fn coalesce_secs(data: &FedData) -> i64 {
    use std::sync::atomic::Ordering;
    data.federation_coalesce_secs.load(Ordering::Relaxed) as i64
}

/// Validated, storable values of a new event.
struct NewEvent {
    name: String,
    lat: Option<f64>,
    lon: Option<f64>,
    start_time: String,
    end_time: Option<String>,
    all_day: bool,
    timezone: String,
}

/// The create rules of §5.10.5, without touching the database.
///
/// Spec: §5.10.5 EventInput, §5.11.3 (start not in the past)
fn prepare_create(config: &Config, input: &EventInput) -> DomainResult<NewEvent> {
    validate_fields(config, input)?;
    let (lat, lon) = validate_coordinates(config, input.lat.flatten(), input.lon.flatten())?;
    let name = input
        .name
        .clone()
        .ok_or(DomainError::validation("name", "required"))?;
    let (start_time, end_time, all_day, timezone) = resolve_times(config, None, input, true)?;
    Ok(NewEvent {
        name,
        lat,
        lon,
        start_time,
        end_time,
        all_day,
        timezone,
    })
}

/// Checks that `input` is a complete, valid `EventInput` for a new event,
/// without writing anything (e.g. for reviewing an imported draft).
///
/// Spec: §5.10.5 EventInput, §5.15.5 (the draft is validated)
pub fn validate_create_event(config: &Config, input: &EventInput) -> DomainResult<()> {
    prepare_create(config, input).map(|_| ())
}

/// Creates an event for `club` and federates `Create{Event}` (id
/// `{event id}#create`) to the club followers plus the relay `Announce` (id
/// `{base_url}/relay/announces/{uuid}`) to the relay followers.
///
/// Spec: §5.11.3 (create row), §5.6 (Create{Event} + relay Announce), §5.4.5
pub async fn create_event(data: &FedData, club: &Actor, input: &EventInput) -> DomainResult<Event> {
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(DomainError::internal)?;
    let event = create_event_tx(&mut tx, data, club, input).await?;
    tx.commit().await.map_err(DomainError::internal)?;
    Ok(event)
}

/// [`create_event`] on a caller-supplied write transaction: event and delivery
/// jobs commit or roll back together. On an error the caller must roll back.
///
/// Spec: §5.15.5 (transactional publication), §5.11.3 (create row)
pub async fn create_event_tx(
    conn: &mut SqliteConnection,
    data: &FedData,
    club: &Actor,
    input: &EventInput,
) -> DomainResult<Event> {
    if club.status != "active" {
        // pending/rejected/suspended clubs cannot create events (§5.10.5,
        // §5.11.5).
        return Err(DomainError::Forbidden);
    }
    let NewEvent {
        name,
        lat,
        lon,
        start_time,
        end_time,
        all_day,
        timezone,
    } = prepare_create(&data.config, input)?;

    let uuid = new_uuid();
    let now = now_str();
    let event = sqlx::query_as::<_, Event>(
        "INSERT INTO event (uuid, actor_id, name, content, category, start_time, end_time, timezone, all_day, status, location_name, street, postal_code, locality, lat, lon, published)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'scheduled', ?, ?, ?, ?, ?, ?, ?)
         RETURNING *",
    )
    .bind(&uuid)
    .bind(club.id)
    .bind(&name)
    .bind(input.description.clone().unwrap_or_default())
    .bind(input.category.clone().filter(|c| !c.is_empty()))
    .bind(&start_time)
    .bind(&end_time)
    .bind(&timezone)
    .bind(all_day)
    .bind(input.location_name.clone().filter(|s| !s.is_empty()))
    .bind(input.street.clone().filter(|s| !s.is_empty()))
    .bind(input.postal_code.clone().filter(|s| !s.is_empty()))
    .bind(input.locality.clone().filter(|s| !s.is_empty()))
    .bind(lat)
    .bind(lon)
    .bind(&now)
    .fetch_one(&mut *conn)
    .await
    .map_err(DomainError::internal)?;
    federate_create(conn, data, club, &event).await?;
    Ok(event)
}

/// Federates `Create{Event}` to the club followers and the relay `Announce`
/// to the relay followers.
///
/// Spec: §5.11.3, §5.6 (recipients), §5.5.3
async fn federate_create(
    conn: &mut SqliteConnection,
    data: &FedData,
    club: &Actor,
    event: &Event,
) -> DomainResult<()> {
    let event_ap_id = format!("{}/e/{}", data.config.base_url(), event.uuid);
    let object = event_object(event, club, &data.config).map_err(DomainError::internal)?;
    let object_value =
        serde_json::to_value(&object).map_err(|err| DomainError::internal(err.to_string()))?;
    let create = crate::federation::activities::create_activity(club, &event_ap_id, &object_value);
    crate::federation::activities::enqueue_activity_tx(&mut *conn, club, &create, &[club.id])
        .await
        .map_err(DomainError::internal)?;
    // Relay Announce to the relay followers (§5.6).
    if let Some(relay) = crate::db::actors::find_actor_by_slug(&mut *conn, "relay")
        .await
        .map_err(DomainError::internal)?
    {
        let announce = crate::federation::activities::announce_activity(
            &relay,
            &data.config.base_url(),
            &event.uuid,
            &event_ap_id,
        );
        crate::federation::activities::enqueue_activity_tx(
            &mut *conn,
            &relay,
            &announce,
            &[relay.id],
        )
        .await
        .map_err(DomainError::internal)?;
    }
    Ok(())
}

/// Updates an event (merge of changed fields), validates per §5.10.5, applies
/// the state table, sets `sequence + 1`, a strictly increasing `updated` and
/// `federate_after = now + coalesce` (§5.11.3). Postponing (status
/// `postponed` with a new start) stores `previous_start_time` once (FEP-8a8e).
///
/// Spec: §5.11.3 (edit/postpone row), §5.10.5, §5.4.3 (postponing)
pub async fn update_event(
    data: &FedData,
    club: &Actor,
    uuid: &str,
    input: &EventInput,
) -> DomainResult<Event> {
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(DomainError::internal)?;
    let event = update_event_tx(&mut tx, data, club, uuid, input).await?;
    tx.commit().await.map_err(DomainError::internal)?;
    Ok(event)
}

/// [`update_event`] on a caller-supplied write transaction. On an error the
/// caller must roll back.
///
/// Spec: §5.15.5 (transactional publication), §5.11.3 (edit/postpone row)
pub async fn update_event_tx(
    conn: &mut SqliteConnection,
    data: &FedData,
    club: &Actor,
    uuid: &str,
    input: &EventInput,
) -> DomainResult<Event> {
    let mut event = load_live_event(&mut *conn, club, uuid).await?;
    if event.status == "cancelled" {
        return Err(DomainError::InvalidState); // cancelled: only delete (§5.11.3)
    }
    validate_fields(&data.config, input)?;
    if let Some(status) = &input.status {
        if !matches!(status.as_str(), "scheduled" | "postponed") {
            return Err(DomainError::validation("status", "invalid_choice"));
        }
    }

    let (start_time, end_time, all_day, timezone) =
        resolve_times(&data.config, Some(&event), input, false)?;

    // Postponing (§5.4.3): a new start of a published event stores the
    // originally announced start once and sets the status `postponed`, unless
    // the club explicitly sets `scheduled`.
    let start_moved = start_time != event.start_time;
    let previous_start_time = if start_moved && event.previous_start_time.is_none() {
        Some(event.start_time.clone())
    } else {
        event.previous_start_time.clone()
    };

    let updated = next_updated(&event.updated);
    let sequence = event.sequence + 1;
    let status = match input.status.clone() {
        Some(status) => status,
        None if start_moved => "postponed".to_owned(),
        None => event.status.clone(),
    };
    let federate_after = add_seconds(&now_str(), coalesce_secs(data));

    let new_name = input.name.clone().unwrap_or_else(|| event.name.clone());
    let new_content = input
        .description
        .clone()
        .unwrap_or_else(|| event.content.clone());

    sqlx::query(
        "UPDATE event SET name = ?, content = ?, category = ?, start_time = ?, end_time = ?,
            previous_start_time = ?, timezone = ?, all_day = ?, status = ?,
            location_name = ?, street = ?, postal_code = ?, locality = ?, lat = ?, lon = ?,
            sequence = ?, updated = ?, federate_after = ?
         WHERE uuid = ?",
    )
    .bind(&new_name)
    .bind(&new_content)
    .bind(
        input
            .category
            .clone()
            .map(|c| if c.is_empty() { None } else { Some(c) })
            .unwrap_or(event.category.clone()),
    )
    .bind(&start_time)
    .bind(&end_time)
    .bind(&previous_start_time)
    .bind(&timezone)
    .bind(all_day)
    .bind(&status)
    .bind(
        input
            .location_name
            .clone()
            .map(|s| if s.is_empty() { None } else { Some(s) })
            .unwrap_or(event.location_name.clone()),
    )
    .bind(
        input
            .street
            .clone()
            .map(|s| if s.is_empty() { None } else { Some(s) })
            .unwrap_or(event.street.clone()),
    )
    .bind(
        input
            .postal_code
            .clone()
            .map(|s| if s.is_empty() { None } else { Some(s) })
            .unwrap_or(event.postal_code.clone()),
    )
    .bind(
        input
            .locality
            .clone()
            .map(|s| if s.is_empty() { None } else { Some(s) })
            .unwrap_or(event.locality.clone()),
    )
    .bind(match input.lat {
        None => event.lat,
        Some(None) => None,
        Some(Some(x)) => Some(x),
    })
    .bind(match input.lon {
        None => event.lon,
        Some(None) => None,
        Some(Some(x)) => Some(x),
    })
    .bind(sequence)
    .bind(&updated)
    .bind(&federate_after)
    .bind(uuid)
    .execute(&mut *conn)
    .await
    .map_err(DomainError::internal)?;

    event = find_event_by_uuid(&mut *conn, uuid)
        .await
        .map_err(DomainError::internal)?
        .ok_or(DomainError::NotFound)?;
    Ok(event)
}

/// Cancels an event (`status = cancelled`, `sequence + 1`, `federate_after`) –
/// not allowed on an already ended or already cancelled event (§5.11.3).
/// Cancellation is federated as `Update` with `CANCELLED`, never `Delete`
/// (§5.6).
///
/// Spec: §5.11.3 (cancel row, state table), §5.6 (cancellation shape)
pub async fn cancel_event(data: &FedData, club: &Actor, uuid: &str) -> DomainResult<Event> {
    let mut tx = crate::db::begin_write(&data.db)
        .await
        .map_err(DomainError::internal)?;
    let event = cancel_event_tx(&mut tx, data, club, uuid).await?;
    tx.commit().await.map_err(DomainError::internal)?;
    Ok(event)
}

/// [`cancel_event`] on a caller-supplied write transaction. On an error the
/// caller must roll back.
///
/// Spec: §5.15.5 (transactional publication), §5.11.3 (cancel row)
pub async fn cancel_event_tx(
    conn: &mut SqliteConnection,
    data: &FedData,
    club: &Actor,
    uuid: &str,
) -> DomainResult<Event> {
    let event = load_live_event(&mut *conn, club, uuid).await?;
    if event.status == "cancelled" {
        return Err(DomainError::InvalidState);
    }
    // A past event (ended) may not be cancelled (§5.11.3).
    let end = event
        .end_time
        .clone()
        .unwrap_or_else(|| event.start_time.clone());
    let ended = chrono::DateTime::parse_from_rfc3339(&end)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| now_utc());
    if ended < now_utc() {
        return Err(DomainError::InvalidState);
    }
    let updated = next_updated(&event.updated);
    let sequence = event.sequence + 1;
    let federate_after = add_seconds(&now_str(), coalesce_secs(data));
    sqlx::query(
        "UPDATE event SET status = 'cancelled', sequence = ?, updated = ?, federate_after = ? WHERE uuid = ?",
    )
    .bind(sequence)
    .bind(&updated)
    .bind(&federate_after)
    .bind(uuid)
    .execute(&mut *conn)
    .await
    .map_err(DomainError::internal)?;
    find_event_by_uuid(&mut *conn, uuid)
        .await
        .map_err(DomainError::internal)?
        .ok_or(DomainError::NotFound)
}

/// Deletes an event: `deleted = now`, content cleared, and `Delete` with a
/// `Tombstone` (id `{event id}#delete`) is federated to club followers **and**
/// relay followers (§5.6). Afterwards `GET /e/{uuid}` answers `410` (§5.2).
///
/// Spec: §5.11.3 (delete row), §5.6 (Delete shape, recipients), §5.8 AC-13
pub async fn delete_event(data: &FedData, club: &Actor, uuid: &str) -> DomainResult<()> {
    let event = load_live_event(&data.db, club, uuid).await?;
    let now = now_str();
    sqlx::query("UPDATE event SET deleted = ?, content = '', updated = ? WHERE uuid = ?")
        .bind(&now)
        .bind(&now)
        .bind(uuid)
        .execute(&data.db)
        .await
        .map_err(DomainError::internal)?;

    let event_ap_id = format!("{}/e/{}", data.config.base_url(), event.uuid);
    // Reactions live until the object is deleted (§5.13.2).
    crate::db::reactions::remove_by_object(&data.db, &event_ap_id)
        .await
        .map_err(DomainError::internal)?;
    let delete = crate::federation::activities::delete_activity(club, &event_ap_id, &now);
    // Club followers and relay followers (§5.6), signed by the club, which is
    // the activity's `actor` – a relay signature would be rejected.
    let targets = federation_targets(&data.db, club).await?;
    crate::federation::activities::enqueue_activity(data, club, &delete, &targets)
        .await
        .map_err(DomainError::internal)?;
    Ok(())
}

/// Maximum number of `Update` activities per event or announcement and hour
/// (§5.11.3).
pub const MAX_UPDATES_PER_HOUR: i64 = 10;

/// Followers that receive `Update`/`Delete` of a club's event: the club's
/// and the relay's (§5.6).
///
/// Spec: §5.6 Delivery (recipients)
async fn federation_targets(
    executor: impl SqliteExecutor<'_>,
    club: &Actor,
) -> DomainResult<Vec<i64>> {
    let mut targets = vec![club.id];
    if let Some(relay) = crate::db::actors::find_actor_by_slug(executor, "relay")
        .await
        .map_err(DomainError::internal)?
    {
        targets.push(relay.id);
    }
    Ok(targets)
}

/// `None` if another `Update` may be sent now; otherwise the time of the next
/// free slot: one hour after the oldest of the last 10 Updates of this object.
///
/// Spec: §5.11.3 (at most 10 per object per hour)
pub(crate) async fn next_update_slot(
    executor: impl SqliteExecutor<'_>,
    object_ap_id: &str,
) -> DomainResult<Option<String>> {
    let hour_ago = add_seconds(&now_str(), -3600);
    let recent: Vec<(String,)> = sqlx::query_as(
        "SELECT MIN(created_at) FROM delivery_job
         WHERE activity_id LIKE ? ESCAPE '\\' AND created_at > ?
         GROUP BY activity_id ORDER BY MIN(created_at) ASC",
    )
    .bind(format!(
        "{}#update-%",
        object_ap_id.replace('%', "\\%").replace('_', "\\_")
    ))
    .bind(&hour_ago)
    .fetch_all(executor)
    .await
    .map_err(DomainError::internal)?;
    if (recent.len() as i64) < MAX_UPDATES_PER_HOUR {
        return Ok(None);
    }
    Ok(Some(add_seconds(&recent[0].0, 3600)))
}

/// Sends one `Update` (id `{object id}#update-{sequence}`) per due event and
/// announcement (`federate_after <= now`), coalescing edits, and clears
/// `federate_after`. Called by the delivery worker each poll.
///
/// Spec: §5.11.3 (edit row, coalescing), §5.6
pub async fn process_due_federation(data: &FedData) -> DomainResult<usize> {
    let now = now_str();
    let events = list_due_federation_events(&data.db, &now, 100)
        .await
        .map_err(DomainError::internal)?;
    let mut sent = 0;
    for candidate in events {
        let mut tx = crate::db::begin_write(&data.db)
            .await
            .map_err(DomainError::internal)?;
        // Re-read under the write lock: deleted or edited again meanwhile?
        let event = find_event_by_uuid(&mut *tx, &candidate.uuid)
            .await
            .map_err(DomainError::internal)?;
        let Some(event) = event.filter(|e| {
            e.deleted.is_none()
                && e.federate_after
                    .as_deref()
                    .is_some_and(|at| at <= now.as_str())
        }) else {
            continue;
        };
        let club = crate::db::actors::find_actor_by_id(&mut *tx, event.actor_id)
            .await
            .map_err(DomainError::internal)?;
        let Some(club) = club.filter(|c| c.status == "active") else {
            continue;
        };
        let event_ap_id = format!("{}/e/{}", data.config.base_url(), event.uuid);
        // At most 10 Updates per event per hour (§5.11.3): otherwise move
        // `federate_after` to the next free slot; the last state is sent then.
        let next_slot = next_update_slot(&mut *tx, &event_ap_id).await?;
        if next_slot.is_none() {
            let object =
                event_object(&event, &club, &data.config).map_err(DomainError::internal)?;
            let object_value = serde_json::to_value(&object)
                .map_err(|err| DomainError::internal(err.to_string()))?;
            let update = crate::federation::activities::update_activity(
                &club,
                &event_ap_id,
                event.sequence,
                &object_value,
            );
            let targets = federation_targets(&mut *tx, &club).await?;
            crate::federation::activities::enqueue_activity_tx(&mut tx, &club, &update, &targets)
                .await
                .map_err(DomainError::internal)?;
            sent += 1;
        }
        sqlx::query("UPDATE event SET federate_after = ? WHERE uuid = ?")
            .bind(&next_slot)
            .bind(&event.uuid)
            .execute(&mut *tx)
            .await
            .map_err(DomainError::internal)?;
        tx.commit().await.map_err(DomainError::internal)?;
    }
    sent += crate::domain::notes::process_due_note_updates(data, &now).await?;
    Ok(sent)
}

/// All events of a club, newest first (`start_time` desc, `uuid` asc).
///
/// Spec: §5.10.3 `GET /me/events`
pub async fn list_events_by_actor(data: &FedData, actor_id: i64) -> DomainResult<Vec<Event>> {
    sqlx::query_as::<_, Event>(
        "SELECT * FROM event WHERE actor_id = ? ORDER BY start_time DESC, uuid ASC",
    )
    .bind(actor_id)
    .fetch_all(&data.db)
    .await
    .map_err(DomainError::internal)
}

/// The live (not deleted) events of a club, newest first (§5.13 export).
///
/// Spec: §5.10.3 `GET /me/export`, §5.13
pub async fn list_live_events_by_actor(data: &FedData, actor_id: i64) -> DomainResult<Vec<Event>> {
    sqlx::query_as::<_, Event>(
        "SELECT * FROM event WHERE actor_id = ? AND deleted IS NULL ORDER BY start_time DESC",
    )
    .bind(actor_id)
    .fetch_all(&data.db)
    .await
    .map_err(DomainError::internal)
}

/// The name of a live event of the club, for `inReplyTo` of an inbox item
/// (§5.10.5); `None` when the event is unknown, deleted or belongs to
/// another club.
///
/// Spec: §5.10.5 Inbox item (`inReplyTo`)
pub async fn event_name_if_live(
    data: &FedData,
    uuid: &str,
    actor_id: i64,
) -> DomainResult<Option<String>> {
    sqlx::query_scalar("SELECT name FROM event WHERE uuid = ? AND actor_id = ? AND deleted IS NULL")
        .bind(uuid)
        .bind(actor_id)
        .fetch_optional(&data.db)
        .await
        .map_err(DomainError::internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_v4_format() {
        let uuid = new_uuid();
        assert_eq!(uuid.len(), 36);
        assert_eq!(uuid.chars().nth(14), Some('4'));
        assert!(matches!(uuid.chars().nth(19), Some('8' | '9' | 'a' | 'b')));
        assert_ne!(new_uuid(), uuid);
    }

    /// Spec: §5.4.3 – also within the same second.
    #[test]
    fn updated_is_strictly_increasing() {
        let first = next_updated(&None);
        let second = next_updated(&Some(first.clone()));
        assert!(second > first, "{second} > {first}");
    }

    #[test]
    fn name_rules() {
        assert!(validate_name("ab").is_err());
        assert!(validate_name(&"x".repeat(201)).is_err());
        assert!(validate_name("a<b").is_err());
        assert!(validate_name("Sommerfest 2027").is_ok());
    }

    /// Spec: §5.11.6, §5.14 – with `[instance] postal_code_pattern` the
    /// regex decides; without it any 1–16 characters pass.
    #[test]
    fn postal_code_rules() {
        let mut config = crate::config::Config {
            domain: "vereine.example".to_owned(),
            listen: "127.0.0.1:0".parse().unwrap(),
            data_dir: "/tmp".into(),
            admin_email: "a@b".to_owned(),
            debug: false,
            instance: Default::default(),
            web: Default::default(),
            smtp: None,
            limits: Default::default(),
            backup: Default::default(),
            legal: None,
            feeds: Default::default(),
        };
        // No pattern: 1–16 characters.
        assert!(validate_postal_code(&config, "66123").is_ok());
        assert!(validate_postal_code(&config, "A1 2BC").is_ok());
        assert!(validate_postal_code(&config, "").is_err());
        assert!(validate_postal_code(&config, &"x".repeat(17)).is_err());
        // With a pattern (e.g. the German pilot's ^[0-9]{5}$).
        config.instance.postal_code_pattern = Some("^[0-9]{5}$".to_owned());
        assert!(validate_postal_code(&config, "66123").is_ok());
        assert!(validate_postal_code(&config, "6612").is_err());
        assert!(validate_postal_code(&config, "abcde").is_err());
    }
}
