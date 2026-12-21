//! Public read side: map data and feeds (§5.9). Shared query parameters
//! (§5.9.1), the selection (§5.9.2), and the GeoJSON/iCal/RSS serializers
//! (ADR 0016: serialized by hand, no runtime dependency).
//!
//! Spec: §5.9

pub mod geojson;
pub mod ical;
pub mod rss;

use crate::config::Config;
use crate::db::models::{Actor, Event, Note};
use crate::domain::category::Category;
use crate::domain::dates::local_midnight_utc;
use chrono::{DateTime, NaiveDate, Utc};
use std::collections::HashMap;

/// Default window/limit per endpoint (§5.9.1, §5.9.3–§5.9.5).
///
/// Spec: §5.9.1
#[derive(Debug, Clone, Copy)]
pub struct FeedDefaults {
    /// Default `from` day (instance timezone); `None` = no default window.
    pub from: Option<NaiveDate>,
    /// Default `to` day; `None` = `from` + 90 days (§5.9.1).
    pub to: Option<NaiveDate>,
    /// Default `limit`.
    pub limit: i64,
    /// Maximum `limit` (larger values are clamped).
    pub max_limit: i64,
}

/// The parsed §5.9.1 query parameters of one request.
///
/// Spec: §5.9.1
#[derive(Debug, Clone)]
pub struct FeedQuery {
    /// Effective category slugs; `None` = all (§5.9.6).
    pub categories: Option<Vec<String>>,
    /// `place` filter (max 100 characters).
    pub place: Option<String>,
    /// Window start (inclusive), RFC 3339 UTC; `None` = no window (RSS default).
    pub from: Option<String>,
    /// Window end (exclusive = `to` + 1 day), RFC 3339 UTC; `None` = no window.
    pub to_end: Option<String>,
    /// Maximum number of items (already clamped to the endpoint maximum).
    pub limit: i64,
}

/// Parses the §5.9.1 query parameters (`category` comma-separated and
/// repeated, `place`, `from`/`to` as `YYYY-MM-DD` days in the instance
/// timezone, `limit`; unknown parameters ignored). Errors are plain-text
/// reasons for a `400` response: unknown category, malformed date,
/// `to < from`, `place` over 100 characters, or an explicitly given window
/// over 366 days (endpoint default windows are exempt).
///
/// Spec: §5.9.1
pub fn parse_feed_query(
    params: &[(String, String)],
    config: &Config,
    defaults: FeedDefaults,
) -> Result<FeedQuery, String> {
    let mut categories: Option<Vec<String>> = None;
    let mut place: Option<String> = None;
    let mut from: Option<NaiveDate> = None;
    let mut to: Option<NaiveDate> = None;
    let mut limit: Option<i64> = None;
    for (key, value) in params {
        match key.as_str() {
            "category" => {
                let cats = categories.get_or_insert_with(Vec::new);
                for part in value.split(',') {
                    let slug = part.trim();
                    if slug.is_empty() {
                        continue;
                    }
                    if Category::from_slug(slug).is_none() {
                        return Err(format!("unknown category: {slug}"));
                    }
                    if !cats.iter().any(|c| c == slug) {
                        cats.push(slug.to_owned());
                    }
                }
            }
            "place" => {
                if value.chars().count() > 100 {
                    return Err("place: max 100 characters".to_owned());
                }
                place = Some(value.clone());
            }
            "from" => {
                from = Some(parse_day(value, "from")?);
            }
            "to" => {
                to = Some(parse_day(value, "to")?);
            }
            "limit" => {
                let n: i64 = value
                    .parse()
                    .map_err(|_| format!("limit: not an integer: {value}"))?;
                if n < 1 {
                    return Err("limit: min 1".to_owned());
                }
                limit = Some(n);
            }
            _ => {} // unknown parameters are ignored (§5.9.1)
        }
    }

    // Window (§5.9.1): with no parameters at all the endpoint default window
    // applies (possibly none, RSS). With explicit `from`/`to` the §5.9.1 table
    // defaults fill the gaps (`from` = endpoint default or today, `to` =
    // `from` + 90 days); an explicit window over 366 days is a 400 (default
    // windows are exempt).
    let explicit_window = from.is_some() || to.is_some();
    let (from_day, to_day) = if explicit_window {
        let f = match from.or(defaults.from) {
            Some(f) => f,
            None => today_local(config)?,
        };
        let t = to.unwrap_or_else(|| f + chrono::Duration::days(90));
        (Some(f), Some(t))
    } else {
        (defaults.from, defaults.to)
    };
    let (from_utc, to_end_utc) = match (from_day, to_day) {
        (Some(f), Some(t)) => {
            if t < f {
                return Err("to before from".to_owned());
            }
            if explicit_window && (t - f).num_days() > 366 {
                return Err("window over 366 days".to_owned());
            }
            let tz = crate::domain::dates::parse_timezone(&config.instance.timezone)
                .map_err(|err| err.to_string())?;
            let from_utc = local_midnight_utc(f, &tz)
                .map_err(|_| "from: invalid day in instance timezone".to_owned())?;
            let to_end = t
                .checked_add_signed(chrono::Duration::days(1))
                .ok_or("to: invalid day")?;
            let to_end_utc = local_midnight_utc(to_end, &tz)
                .map_err(|_| "to: invalid day in instance timezone".to_owned())?;
            (
                Some(from_utc.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
                Some(to_end_utc.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
            )
        }
        _ => (None, None), // no default window (RSS)
    };

    let limit = limit.unwrap_or(defaults.limit).min(defaults.max_limit);
    Ok(FeedQuery {
        categories,
        place,
        from: from_utc,
        to_end: to_end_utc,
        limit,
    })
}

/// Parses one `YYYY-MM-DD` day; the error names the parameter (§5.9.1).
fn parse_day(value: &str, field: &str) -> Result<NaiveDate, String> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map_err(|_| format!("{field}: malformed date (YYYY-MM-DD): {value}"))
}

/// The effective category slug of an event: the event's, else the club's, else
/// `other` (§5.9.6, §5.4.3).
///
/// Spec: §5.9.2, §5.9.6
pub fn effective_category_slug(event: &Event, club: &Actor) -> &'static str {
    Category::from_slug_or_default(event.category.as_deref().or(club.category.as_deref())).slug()
}

/// `place` match (§5.9.1): case-insensitive substring on the locality, or
/// an exact match on the postal code. Events fall back to the club's
/// locality/postal code when they have none (§5.9.1, §5.9.2).
///
/// Spec: §5.9.1, §5.9.2
pub fn place_matches(place: &str, locality: Option<&str>, postal_code: Option<&str>) -> bool {
    let place_lower = place.to_lowercase();
    if locality
        .map(|l| l.to_lowercase().contains(&place_lower))
        .unwrap_or(false)
    {
        return true;
    }
    postal_code == Some(place)
}

/// The effective locality/postal of an event with the club fallback
/// (§5.9.2, §5.11.6 group-wise: only when the event has no address field at
/// all does it fall back for place matching).
///
/// Spec: §5.9.1, §5.11.6
pub fn effective_place<'a>(
    event: &'a Event,
    club: &'a Actor,
) -> (Option<&'a str>, Option<&'a str>) {
    let has_own = event.locality.is_some() || event.postal_code.is_some() || event.street.is_some();
    if has_own {
        (event.locality.as_deref(), event.postal_code.as_deref())
    } else {
        (club.locality.as_deref(), club.postal_code.as_deref())
    }
}

/// Applies the `place` filter to events (with club fallback) and returns the
/// ones that match, keeping the order (§5.9.1).
///
/// Spec: §5.9.1, §5.9.2
pub fn filter_events_by_place(
    events: Vec<Event>,
    clubs: &HashMap<i64, Actor>,
    place: &Option<String>,
) -> Vec<Event> {
    let Some(place) = place else { return events };
    events
        .into_iter()
        .filter(|e| {
            let club = clubs.get(&e.actor_id);
            let (locality, postal) = match club {
                Some(c) => effective_place(e, c),
                None => (e.locality.as_deref(), e.postal_code.as_deref()),
            };
            place_matches(place, locality, postal)
        })
        .collect()
}

/// Applies the `place` and `category` filters to clubs (§5.9.1: clubs match
/// their own category and own locality/postal).
///
/// Spec: §5.9.1
pub fn filter_clubs(clubs: Vec<Actor>, q: &FeedQuery) -> Vec<Actor> {
    clubs
        .into_iter()
        .filter(|c| {
            if let Some(cats) = &q.categories {
                let own = Category::from_slug_or_default(c.category.as_deref()).slug();
                if !cats.iter().any(|c2| c2 == own) {
                    return false;
                }
            }
            if let Some(place) = &q.place {
                if !place_matches(place, c.locality.as_deref(), c.postal_code.as_deref()) {
                    return false;
                }
            }
            true
        })
        .collect()
}

/// Applies the `place`/`category` filters to notes via their club (§5.9.5:
/// notes are filtered by the club's category and place).
///
/// Spec: §5.9.5
pub fn filter_notes_by_club(
    notes: Vec<Note>,
    clubs: &HashMap<i64, Actor>,
    q: &FeedQuery,
) -> Vec<Note> {
    notes
        .into_iter()
        .filter(|n| {
            let Some(club) = clubs.get(&n.actor_id) else {
                return false;
            };
            if let Some(cats) = &q.categories {
                let own = Category::from_slug_or_default(club.category.as_deref()).slug();
                if !cats.iter().any(|c| c == own) {
                    return false;
                }
            }
            if let Some(place) = &q.place {
                if !place_matches(place, club.locality.as_deref(), club.postal_code.as_deref()) {
                    return false;
                }
            }
            true
        })
        .collect()
}

/// Fetches the actors of the given ids into a map (the feeds need the club
/// of each event/note for the fallback rules).
///
/// Spec: §5.9.2
pub async fn club_map(
    pool: &sqlx::SqlitePool,
    ids: &[i64],
) -> Result<HashMap<i64, Actor>, sqlx::Error> {
    let mut map = HashMap::new();
    for id in ids {
        if !map.contains_key(id) {
            if let Some(actor) = crate::db::actors::find_actor_by_id(pool, *id).await? {
                map.insert(*id, actor);
            }
        }
    }
    Ok(map)
}

/// RFC 3339 UTC now.
///
/// Spec: §5.3 (timestamps are RFC 3339 text in UTC)
pub fn now_rfc3339() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// A strong `ETag` over the response body (SHA-256 hex in quotes, §5.9.3).
///
/// Spec: §5.9.3 (strong ETag), RFC 7232
pub fn strong_etag(body: &[u8]) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(body);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    format!("\"{hex}\"")
}

/// Whether `If-None-Match` matches the etag (RFC 7232: comma list, `W/` prefix
/// and `*` handled).
///
/// Spec: §5.9.3 (304 on If-None-Match)
pub fn if_none_match_matches(header: Option<&str>, etag: &str) -> bool {
    let Some(header) = header else { return false };
    header.split(',').any(|candidate| {
        let candidate = candidate
            .trim()
            .strip_prefix("W/")
            .unwrap_or(candidate.trim());
        candidate == "*" || candidate == etag
    })
}

/// Builds a feed response with `Content-Type`, `Cache-Control`, strong
/// `ETag`, and `304 Not Modified` when `If-None-Match` matches.
///
/// Spec: §5.9.3–§5.9.5 (Cache-Control, ETag, 304)
pub fn feed_response(
    body: Vec<u8>,
    content_type: &'static str,
    cache_control: &'static str,
    if_none_match: Option<&str>,
    extra_headers: &[(&'static str, String)],
) -> axum::response::Response {
    use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
    use axum::response::IntoResponse;

    let etag = strong_etag(&body);
    let etag_value =
        HeaderValue::from_str(&etag).unwrap_or_else(|_| HeaderValue::from_static("\"\""));
    let mut headers = HeaderMap::new();
    headers.insert(header::ETAG, etag_value);
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    if if_none_match_matches(if_none_match, &etag) {
        return (StatusCode::NOT_MODIFIED, headers).into_response();
    }
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    for (name, value) in extra_headers {
        if let Ok(v) = HeaderValue::from_str(value) {
            headers.insert(axum::http::HeaderName::from_static(name), v);
        }
    }
    (StatusCode::OK, headers, body).into_response()
}

/// Parses the raw query string into pairs (axum's `Query<Vec<(String,
/// String)>>` keeps repeated parameters, which §5.9.1 allows for `category`).
///
/// Spec: §5.9.1
pub fn parse_query_pairs(raw_query: Option<&str>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(raw) = raw_query else { return out };
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        out.push((url_decode(k), url_decode(v)));
    }
    out
}

/// Percent-decoding for query pairs (`+` = space, per `application/x-www-form-urlencoded`).
fn url_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                if let Ok(b) = u8::from_str_radix(&input[i + 1..i + 3], 16) {
                    out.push(b);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `today` in the instance timezone (for the default windows, §5.9.1).
///
/// Spec: §5.9.1
pub fn today_local(config: &Config) -> Result<NaiveDate, String> {
    let tz = crate::domain::dates::parse_timezone(&config.instance.timezone)
        .map_err(|err| err.to_string())?;
    Ok(Utc::now().with_timezone(&tz).date_naive())
}

/// The default `from`/`to` days of an endpoint around today (§5.9.1, §5.9.3,
/// §5.9.4).
///
/// Spec: §5.9.1
pub fn default_window(
    config: &Config,
    from_offset_days: i64,
    to_offset_days: i64,
) -> Result<(NaiveDate, NaiveDate), String> {
    let today = today_local(config)?;
    let from = today
        .checked_add_signed(chrono::Duration::days(from_offset_days))
        .ok_or("invalid default window")?;
    let to = today
        .checked_add_signed(chrono::Duration::days(to_offset_days))
        .ok_or("invalid default window")?;
    Ok((from, to))
}

/// A date-time used for `Last-Modified`/`pubDate` etc. (RFC 3339 → RFC 822 is
/// done in the rss module).
///
/// Spec: §5.9.5
pub fn rfc3339_now() -> DateTime<Utc> {
    Utc::now()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config {
            domain: "vereine.example".to_owned(),
            listen: "127.0.0.1:0"
                .parse()
                .unwrap_or_else(|_| "127.0.0.1:8080".parse().unwrap()),
            data_dir: std::path::PathBuf::from("/tmp/clubpub-test"),
            admin_email: "admin@vereine.example".to_owned(),
            debug: true,
            // §5.14: tests that need a time zone set it explicitly.
            instance: crate::config::InstanceConfig {
                timezone: "Europe/Berlin".to_owned(),
                ..Default::default()
            },
            web: Default::default(),
            smtp: None,
            limits: Default::default(),
            backup: Default::default(),
            legal: None,
            feeds: Default::default(),
        }
    }

    fn pairs(raw: &str) -> Vec<(String, String)> {
        parse_query_pairs(Some(raw))
    }

    #[test]
    fn parses_category_csv_and_repeats() {
        let c = config();
        let (from, to) = default_window(&c, 0, 90).unwrap();
        let q = parse_feed_query(
            &pairs("category=sports,music&category=hobby"),
            &c,
            FeedDefaults {
                from: Some(from),
                to: Some(to),
                limit: 500,
                max_limit: 1000,
            },
        )
        .unwrap();
        assert_eq!(
            q.categories,
            Some(vec![
                "sports".to_owned(),
                "music".to_owned(),
                "hobby".to_owned()
            ])
        );
        assert_eq!(q.limit, 500);
    }

    #[test]
    fn rejects_unknown_category() {
        let c = config();
        let (from, to) = default_window(&c, 0, 90).unwrap();
        let err = parse_feed_query(
            &pairs("category=nope"),
            &c,
            FeedDefaults {
                from: Some(from),
                to: Some(to),
                limit: 500,
                max_limit: 1000,
            },
        )
        .unwrap_err();
        assert!(err.contains("unknown category"), "{err}");
    }

    #[test]
    fn rejects_bad_dates_and_windows() {
        let c = config();
        let (from, to) = default_window(&c, 0, 90).unwrap();
        let d = FeedDefaults {
            from: Some(from),
            to: Some(to),
            limit: 500,
            max_limit: 1000,
        };
        assert!(parse_feed_query(&pairs("from=2027-13-01"), &c, d).is_err());
        assert!(parse_feed_query(&pairs("from=2027-06-10&to=2027-06-01"), &c, d).is_err());
        let err = parse_feed_query(&pairs("from=2027-01-01&to=2028-01-03"), &c, d).unwrap_err();
        assert!(err.contains("366"), "{err}");
        // 366 days exactly is allowed.
        assert!(parse_feed_query(&pairs("from=2027-01-01&to=2028-01-02"), &c, d).is_ok());
        // Default windows are exempt (ics: -30/+365 = 395 days).
        let (f2, t2) = default_window(&c, -30, 365).unwrap();
        let d2 = FeedDefaults {
            from: Some(f2),
            to: Some(t2),
            limit: 2000,
            max_limit: 5000,
        };
        assert!(parse_feed_query(&[], &c, d2).is_ok());
    }

    #[test]
    fn place_limit_and_limit_clamped() {
        let c = config();
        let (from, to) = default_window(&c, 0, 90).unwrap();
        let d = FeedDefaults {
            from: Some(from),
            to: Some(to),
            limit: 500,
            max_limit: 1000,
        };
        assert!(parse_feed_query(&pairs(&format!("place={}", "x".repeat(101))), &c, d).is_err());
        let q = parse_feed_query(&pairs("limit=99999"), &c, d).unwrap();
        assert_eq!(q.limit, 1000, "clamped to max");
    }

    #[test]
    fn window_days_in_instance_timezone_across_dst() {
        // Europe/Berlin: 2027-03-28 spring forward (23 h day), 2027-10-31 fall
        // back (25 h day). The window boundaries are local midnights in UTC.
        let c = config();
        let d = FeedDefaults {
            from: None,
            to: None,
            limit: 50,
            max_limit: 100,
        };
        let q = parse_feed_query(&pairs("from=2027-03-27&to=2027-03-29"), &c, d).unwrap();
        // from = local midnight 2027-03-27 CET = 2027-03-26T23:00:00Z;
        // to_end = local midnight 2027-03-30 CEST = 2027-03-29T22:00:00Z.
        assert_eq!(q.from.as_deref(), Some("2027-03-26T23:00:00Z"));
        assert_eq!(q.to_end.as_deref(), Some("2027-03-29T22:00:00Z"));
    }

    #[test]
    fn no_window_when_no_defaults_and_no_params() {
        let c = config();
        let d = FeedDefaults {
            from: None,
            to: None,
            limit: 50,
            max_limit: 100,
        };
        let q = parse_feed_query(&[], &c, d).unwrap();
        assert!(q.from.is_none() && q.to_end.is_none());
    }

    #[test]
    fn etag_and_if_none_match() {
        let etag = strong_etag(b"body");
        assert!(etag.starts_with('"') && etag.ends_with('"'));
        assert!(if_none_match_matches(Some(&etag), &etag));
        assert!(if_none_match_matches(Some("*"), &etag));
        assert!(if_none_match_matches(
            Some(&format!("\"other\", W/{etag}")),
            &etag
        ));
        assert!(!if_none_match_matches(Some("\"other\""), &etag));
        assert!(!if_none_match_matches(None, &etag));
    }

    #[test]
    fn place_matching() {
        assert!(place_matches("muster", Some("Musterdorf"), None));
        assert!(place_matches("66123", None, Some("66123")));
        assert!(!place_matches("66124", Some("Musterdorf"), Some("66123")));
        assert!(place_matches("MUSTERDORF", Some("Musterdorf"), None));
    }
}
