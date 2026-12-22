//! Date/place lines for events (spec §5.4.3) in the instance locale
//! (§5.14: the patterns and prefixes come from `crate::locale`, selected by
//! `[instance] language`), formatted in the event's `timezone` (IANA via
//! chrono-tz), plus the club fallback for the address (§5.9.2, §5.11.6: per
//! group — if the event has any address field, the whole address is the
//! event's; `location_name` never falls back; same for coordinates).
//!
//! Spec: §5.4.3 (date/place line, postponing), §5.9.2, §5.11.6, §5.14

use crate::db::models::{Actor, Event};
use crate::domain::error::{DomainError, DomainResult};
use crate::domain::text::escape_html;
use crate::locale::Locale;
use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Timelike, Utc};
use chrono_tz::Tz;

/// Parses an IANA time zone name (`invalid_timezone` on error).
///
/// Spec: §5.10.5 `EventInput.timezone`, §5.10.6
pub fn parse_timezone(name: &str) -> DomainResult<Tz> {
    name.parse::<Tz>()
        .map_err(|_| DomainError::validation("timezone", "invalid_timezone"))
}

/// Parses a stored RFC 3339 UTC timestamp.
///
/// Spec: §5.3 (timestamps are RFC 3339 text in UTC)
pub fn parse_utc(value: &str) -> DomainResult<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|_| DomainError::validation("start_local", "invalid_format"))
}

/// Weekday abbreviation in the locale (de `Mo`–`So`, en `Mon`–`Sun`).
///
/// Spec: §5.4.3, §5.14
pub fn weekday_abbr(local: &DateTime<Tz>, locale: Locale) -> &'static str {
    locale.weekday_abbr(local.weekday().num_days_from_monday())
}

/// Formats a local date in the locale (de `Sa, 12.06.2027`, en
/// `Sat, 12 Jun 2027`).
fn fmt_date(local: &DateTime<Tz>, locale: Locale) -> String {
    locale.fmt_date(
        local.weekday().num_days_from_monday(),
        local.day(),
        local.month(),
        local.year(),
    )
}

/// Formats a local date without year in the locale, first date of a range
/// (de `Sa, 12.06.`, en `Sat, 12 Jun`).
fn fmt_date_short(local: &DateTime<Tz>, locale: Locale) -> String {
    locale.fmt_date_short(
        local.weekday().num_days_from_monday(),
        local.day(),
        local.month(),
    )
}

/// Formats a local time as `14:00`.
fn fmt_time(local: &DateTime<Tz>, locale: Locale) -> String {
    locale.fmt_time(local.hour(), local.minute())
}

/// The `📅` date line of §5.4.3 for the four cases, in the event's timezone
/// and the instance locale (§5.14: the per-locale patterns of the spec
/// table live in `crate::locale`):
/// same day with end / no end / all day / several days.
///
/// Spec: §5.4.3 (date/place line), §5.14
pub fn date_line(event: &Event, tz: &Tz, locale: Locale) -> DomainResult<String> {
    let start = parse_utc(&event.start_time)?.with_timezone(tz);
    let suffix = locale.time_suffix();
    if event.all_day {
        // All-day: start = local midnight of the first day, end = local
        // midnight after the last day (exclusive, §5.3).
        let start_date = start.date_naive();
        let end_date = match &event.end_time {
            Some(end) => {
                let end_local = parse_utc(end)?.with_timezone(tz);
                end_local.date_naive().pred_opt().unwrap_or(start_date)
            }
            None => start_date,
        };
        return Ok(if end_date == start_date {
            format!("{} ({})", fmt_date(&start, locale), locale.all_day_label())
        } else {
            let end_local = end_date
                .and_hms_opt(0, 0, 0)
                .and_then(|n| tz.from_local_datetime(&n).single())
                .unwrap_or_else(|| start.with_timezone(tz));
            format!(
                "{} – {} ({})",
                fmt_date_short(&start, locale),
                fmt_date(&end_local, locale),
                locale.all_day_label()
            )
        });
    }
    match &event.end_time {
        None => Ok(format!(
            "{}, {}{suffix}",
            fmt_date(&start, locale),
            fmt_time(&start, locale)
        )),
        Some(end) => {
            let end_local = parse_utc(end)?.with_timezone(tz);
            if end_local.date_naive() == start.date_naive() {
                Ok(format!(
                    "{}, {}–{}{suffix}",
                    fmt_date(&start, locale),
                    fmt_time(&start, locale),
                    fmt_time(&end_local, locale)
                ))
            } else {
                Ok(format!(
                    "{} – {}",
                    fmt_date_short(&start, locale),
                    fmt_date(&end_local, locale)
                ))
            }
        }
    }
}

/// The status prefix line for cancelled/postponed events in the instance
/// locale, if any (the postponed one with the previous start only when
/// `previous_start_time` is set); the texts are the §5.4.3 prefixes of
/// `crate::locale`.
///
/// Spec: §5.4.3 (status prefixes, postponing FEP-8a8e), §5.14
pub fn status_prefix(event: &Event, tz: &Tz, locale: Locale) -> DomainResult<Option<String>> {
    match event.status.as_str() {
        "cancelled" => Ok(Some(locale.cancelled_prefix().to_owned())),
        "postponed" => match &event.previous_start_time {
            Some(prev) => {
                let prev_local = parse_utc(prev)?.with_timezone(tz);
                Ok(Some(format!(
                    "{} ({}{}, {}{})",
                    locale.postponed_prefix(),
                    locale.postponed_was(),
                    fmt_date(&prev_local, locale),
                    fmt_time(&prev_local, locale),
                    locale.time_suffix()
                )))
            }
            None => Ok(Some(locale.postponed_prefix().to_owned())),
        },
        _ => Ok(None),
    }
}

/// Effective address fields of the event with the club fallback applied per
/// group (§5.11.6): if the event has any of street/postal_code/locality, the
/// whole address is the event's; otherwise the club's. `location_name` never
/// falls back.
///
/// Spec: §5.9.2, §5.11.6
pub fn effective_address<'a>(
    event: &'a Event,
    club: &'a Actor,
) -> (
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
) {
    let has_own = event.street.is_some() || event.postal_code.is_some() || event.locality.is_some();
    let (street, postal_code, locality) = if has_own {
        (
            event.street.as_deref(),
            event.postal_code.as_deref(),
            event.locality.as_deref(),
        )
    } else {
        (
            club.street.as_deref(),
            club.postal_code.as_deref(),
            club.locality.as_deref(),
        )
    };
    (
        event.location_name.as_deref(),
        street,
        postal_code,
        locality,
    )
}

/// Effective coordinates: the event's when both are set, else the club's.
///
/// Spec: §5.9.2, §5.11.6
pub fn effective_coordinates(event: &Event, club: &Actor) -> (Option<f64>, Option<f64>) {
    if event.lat.is_some() && event.lon.is_some() {
        (event.lat, event.lon)
    } else {
        (club.lat, club.lon)
    }
}

/// The `📍` place line: `location_name, street, postal_code locality` without
/// empty parts, with the club fallback (§5.9.2).
///
/// Spec: §5.4.3 (📍 line), §5.9.2, §5.11.6
pub fn place_line(event: &Event, club: &Actor) -> String {
    let (name, street, postal_code, locality) = effective_address(event, club);
    let mut parts: Vec<String> = Vec::new();
    if let Some(name) = name.filter(|s| !s.is_empty()) {
        parts.push(name.to_owned());
    }
    if let Some(street) = street.filter(|s| !s.is_empty()) {
        parts.push(street.to_owned());
    }
    let mut pc_locality = String::new();
    if let Some(pc) = postal_code.filter(|s| !s.is_empty()) {
        pc_locality.push_str(pc);
    }
    if let Some(loc) = locality.filter(|s| !s.is_empty()) {
        if !pc_locality.is_empty() {
            pc_locality.push(' ');
        }
        pc_locality.push_str(loc);
    }
    if !pc_locality.is_empty() {
        parts.push(pc_locality);
    }
    parts.join(", ")
}

/// The `summary` HTML of the Event object: the status prefix (if any), the
/// `📅` date line and the `📍` place line as one `<p>` block, escaped.
///
/// Spec: §5.4.3 (summary contains date and place; Mastodon shows only title,
/// summary and link – AC-02), §5.14
pub fn summary_html(event: &Event, club: &Actor, tz: &Tz, locale: Locale) -> DomainResult<String> {
    let mut lines: Vec<String> = Vec::new();
    if let Some(prefix) = status_prefix(event, tz, locale)? {
        lines.push(prefix);
    }
    lines.push(format!("📅 {}", date_line(event, tz, locale)?));
    let place = place_line(event, club);
    if !place.is_empty() {
        lines.push(format!("📍 {place}"));
    }
    let escaped: Vec<String> = lines.iter().map(|l| escape_html(l)).collect();
    Ok(format!("<p>{}</p>", escaped.join("<br>")))
}

/// The `content` HTML: the summary block plus the description paragraphs
/// (§5.11.4).
///
/// Spec: §5.4.3 (content repeats the date/place line as first paragraph)
pub fn content_html(event: &Event, club: &Actor, tz: &Tz, locale: Locale) -> DomainResult<String> {
    let summary = summary_html(event, club, tz, locale)?;
    let description = crate::domain::text::plain_text_to_html(&event.content);
    if description.is_empty() {
        Ok(summary)
    } else {
        Ok(format!("{summary}{description}"))
    }
}

/// Local midnight of a date in `tz`, as UTC (all-day storage, §5.3).
///
/// Spec: §5.3 (all-day events: local midnight converted to UTC)
pub fn local_midnight_utc(date: NaiveDate, tz: &Tz) -> DomainResult<DateTime<Utc>> {
    let naive = date
        .and_hms_opt(0, 0, 0)
        .ok_or(DomainError::validation("start_local", "invalid_format"))?;
    tz.from_local_datetime(&naive)
        .earliest()
        .map(|d| d.with_timezone(&Utc))
        .ok_or(DomainError::validation("start_local", "invalid_local_time"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tz() -> Tz {
        parse_timezone("Europe/Berlin").unwrap()
    }

    fn club() -> Actor {
        Actor {
            id: 1,
            kind: "group".to_owned(),
            slug: "tv-musterdorf".to_owned(),
            ap_id: "https://vereine.example/v/tv-musterdorf".to_owned(),
            name: "TV Musterdorf".to_owned(),
            summary: String::new(),
            category: Some("sports".to_owned()),
            legal_form: None,
            register_nr: None,
            register_court: None,
            website: None,
            street: Some("Hauptstr. 1".to_owned()),
            postal_code: Some("66123".to_owned()),
            locality: Some("Musterdorf".to_owned()),
            lat: Some(49.23),
            lon: Some(7.0),
            osm_ref: None,
            status: "active".to_owned(),
            status_reason: None,
            approved_at: None,
            discoverable: true,
            private_key_pem: None,
            public_key_pem: "PUBLIC".to_owned(),
            created_at: "2026-12-15T00:00:00Z".to_owned(),
            updated_at: "2026-12-15T00:00:00Z".to_owned(),
        }
    }

    fn event(start: &str, end: Option<&str>, all_day: bool) -> Event {
        Event {
            uuid: "uuid-1".to_owned(),
            actor_id: 1,
            name: "Sommerfest 2027".to_owned(),
            content: String::new(),
            category: None,
            start_time: start.to_owned(),
            end_time: end.map(|e| e.to_owned()),
            previous_start_time: None,
            federate_after: None,
            timezone: "Europe/Berlin".to_owned(),
            all_day,
            status: "scheduled".to_owned(),
            location_name: Some("Turnhalle Musterdorf".to_owned()),
            street: Some("Hauptstr. 1".to_owned()),
            postal_code: Some("66123".to_owned()),
            locality: Some("Musterdorf".to_owned()),
            lat: Some(49.23),
            lon: Some(7.0),
            sequence: 0,
            likes_count: 0,
            announces_count: 0,
            published: "2027-05-01T10:00:00Z".to_owned(),
            updated: None,
            deleted: None,
        }
    }

    #[test]
    fn date_line_same_day_with_end() {
        // 2027-06-12 14:00–18:00 Europe/Berlin = 12:00–16:00 UTC.
        let e = event("2027-06-12T12:00:00Z", Some("2027-06-12T16:00:00Z"), false);
        assert_eq!(
            date_line(&e, &tz(), Locale::De).unwrap(),
            "Sa, 12.06.2027, 14:00–18:00 Uhr"
        );
    }

    #[test]
    fn date_line_no_end() {
        let e = event("2027-06-12T12:00:00Z", None, false);
        assert_eq!(
            date_line(&e, &tz(), Locale::De).unwrap(),
            "Sa, 12.06.2027, 14:00 Uhr"
        );
    }

    #[test]
    fn date_line_all_day() {
        // All-day 12.06.2027: local midnight = 2027-06-11T22:00:00Z, exclusive
        // end = 2027-06-13T22:00:00Z.
        let e = event("2027-06-11T22:00:00Z", Some("2027-06-12T22:00:00Z"), true);
        assert_eq!(
            date_line(&e, &tz(), Locale::De).unwrap(),
            "Sa, 12.06.2027 (ganztägig)"
        );
    }

    #[test]
    fn date_line_several_days() {
        let e = event("2027-06-12T12:00:00Z", Some("2027-06-13T16:00:00Z"), false);
        assert_eq!(
            date_line(&e, &tz(), Locale::De).unwrap(),
            "Sa, 12.06. – So, 13.06.2027"
        );
        // All-day over three days.
        let e = event("2027-06-11T22:00:00Z", Some("2027-06-14T22:00:00Z"), true);
        assert_eq!(
            date_line(&e, &tz(), Locale::De).unwrap(),
            "Sa, 12.06. – Mo, 14.06.2027 (ganztägig)"
        );
    }

    #[test]
    fn date_line_dst_spring_gap() {
        // 2027-03-28: 02:00 → 03:00 in Europe/Berlin. 00:30 UTC = 01:30 CET,
        // 01:30 UTC = 03:30 CEST.
        let e = event("2027-03-28T00:30:00Z", None, false);
        assert_eq!(
            date_line(&e, &tz(), Locale::De).unwrap(),
            "So, 28.03.2027, 01:30 Uhr"
        );
        let e = event("2027-03-28T01:30:00Z", None, false);
        assert_eq!(
            date_line(&e, &tz(), Locale::De).unwrap(),
            "So, 28.03.2027, 03:30 Uhr"
        );
    }

    #[test]
    fn date_line_dst_autumn_overlap() {
        // 2027-10-31: clocks back 03:00 → 02:00. 00:30 UTC = 02:30 CEST,
        // 01:30 UTC = 02:30 CET – UTC is unambiguous, display works.
        let e = event("2027-10-31T00:30:00Z", None, false);
        assert_eq!(
            date_line(&e, &tz(), Locale::De).unwrap(),
            "So, 31.10.2027, 02:30 Uhr"
        );
        let e = event("2027-10-31T01:30:00Z", None, false);
        assert_eq!(
            date_line(&e, &tz(), Locale::De).unwrap(),
            "So, 31.10.2027, 02:30 Uhr"
        );
    }

    #[test]
    fn place_line_with_event_address_and_fallback() {
        let club = club();
        // Event with own address: location_name + own address.
        let e = event("2027-06-12T12:00:00Z", None, false);
        assert_eq!(
            place_line(&e, &club),
            "Turnhalle Musterdorf, Hauptstr. 1, 66123 Musterdorf"
        );
        // Event without any address field → club address, but no location_name.
        let mut e = event("2027-06-12T12:00:00Z", None, false);
        e.location_name = None;
        e.street = None;
        e.postal_code = None;
        e.locality = None;
        assert_eq!(place_line(&e, &club), "Hauptstr. 1, 66123 Musterdorf");
        // Event with only a postal code → the whole address is the event's.
        let mut e = event("2027-06-12T12:00:00Z", None, false);
        e.location_name = None;
        e.street = None;
        e.postal_code = Some("66666".to_owned());
        e.locality = None;
        assert_eq!(place_line(&e, &club), "66666");
    }

    #[test]
    fn status_prefixes() {
        let mut e = event("2027-06-12T12:00:00Z", None, false);
        assert_eq!(status_prefix(&e, &tz(), Locale::De).unwrap(), None);
        e.status = "cancelled".to_owned();
        assert_eq!(
            status_prefix(&e, &tz(), Locale::De).unwrap().as_deref(),
            Some("❌ Abgesagt")
        );
        e.status = "postponed".to_owned();
        assert_eq!(
            status_prefix(&e, &tz(), Locale::De).unwrap().as_deref(),
            Some("⏳ Verschoben")
        );
        e.previous_start_time = Some("2027-06-12T12:00:00Z".to_owned());
        assert_eq!(
            status_prefix(&e, &tz(), Locale::De).unwrap().as_deref(),
            Some("⏳ Verschoben (bisher: Sa, 12.06.2027, 14:00 Uhr)")
        );
    }

    #[test]
    fn summary_html_matches_spec_example() {
        let e = event("2027-06-12T12:00:00Z", Some("2027-06-12T16:00:00Z"), false);
        assert_eq!(
            summary_html(&e, &club(), &tz(), Locale::De).unwrap(),
            "<p>📅 Sa, 12.06.2027, 14:00–18:00 Uhr<br>📍 Turnhalle Musterdorf, Hauptstr. 1, 66123 Musterdorf</p>"
        );
    }

    #[test]
    fn content_html_prefixes_summary() {
        let mut e = event("2027-06-12T12:00:00Z", None, false);
        e.content = "Kaffee, Kuchen, Kinderturnen.".to_owned();
        let html = content_html(&e, &club(), &tz(), Locale::De).unwrap();
        assert!(
            html.starts_with("<p>📅 Sa, 12.06.2027, 14:00 Uhr<br>📍"),
            "{html}"
        );
        assert!(
            html.contains("<p>Kaffee, Kuchen, Kinderturnen.</p>"),
            "{html}"
        );
    }

    #[test]
    fn invalid_timezone_is_rejected() {
        assert!(parse_timezone("Mars/Olympus").is_err());
        assert!(parse_timezone("Europe/Berlin").is_ok());
    }

    /// Spec: §5.14, §5.4.3 – the same four cases in the `en` locale
    /// (`Sat, 12 Jun 2027, 14:00–18:00`, …, `Sat, 12 Jun 2027 (all day)`,
    /// `Sat, 12 Jun – Sun, 13 Jun 2027`) and the `en` status prefixes
    /// (`❌ Cancelled`, `⏳ Postponed (was: Sat, 12 Jun 2027, 14:00)`).
    #[test]
    fn date_line_and_prefixes_in_english() {
        let en = Locale::En;
        // 2027-06-12 14:00–18:00 Europe/Berlin = 12:00–16:00 UTC.
        let e = event("2027-06-12T12:00:00Z", Some("2027-06-12T16:00:00Z"), false);
        assert_eq!(
            date_line(&e, &tz(), en).unwrap(),
            "Sat, 12 Jun 2027, 14:00–18:00"
        );
        let e = event("2027-06-12T12:00:00Z", None, false);
        assert_eq!(date_line(&e, &tz(), en).unwrap(), "Sat, 12 Jun 2027, 14:00");
        let e = event("2027-06-11T22:00:00Z", Some("2027-06-12T22:00:00Z"), true);
        assert_eq!(
            date_line(&e, &tz(), en).unwrap(),
            "Sat, 12 Jun 2027 (all day)"
        );
        let e = event("2027-06-12T12:00:00Z", Some("2027-06-13T16:00:00Z"), false);
        assert_eq!(
            date_line(&e, &tz(), en).unwrap(),
            "Sat, 12 Jun – Sun, 13 Jun 2027"
        );
        // All-day over three days.
        let e = event("2027-06-11T22:00:00Z", Some("2027-06-14T22:00:00Z"), true);
        assert_eq!(
            date_line(&e, &tz(), en).unwrap(),
            "Sat, 12 Jun – Mon, 14 Jun 2027 (all day)"
        );

        let mut e = event("2027-06-12T12:00:00Z", None, false);
        e.status = "cancelled".to_owned();
        assert_eq!(
            status_prefix(&e, &tz(), en).unwrap().as_deref(),
            Some("❌ Cancelled")
        );
        e.status = "postponed".to_owned();
        e.previous_start_time = Some("2027-06-12T12:00:00Z".to_owned());
        assert_eq!(
            status_prefix(&e, &tz(), en).unwrap().as_deref(),
            Some("⏳ Postponed (was: Sat, 12 Jun 2027, 14:00)")
        );

        // Summary in English.
        let e = event("2027-06-12T12:00:00Z", Some("2027-06-12T16:00:00Z"), false);
        assert_eq!(
            summary_html(&e, &club(), &tz(), en).unwrap(),
            "<p>📅 Sat, 12 Jun 2027, 14:00–18:00<br>📍 Turnhalle Musterdorf, Hauptstr. 1, 66123 Musterdorf</p>"
        );
    }

    /// Spec: §5.9.5 – RSS title date and §5.11.1 declaration per locale.
    #[test]
    fn rss_title_date_and_declaration_per_locale() {
        // 2027-06-12 in Europe/Berlin.
        assert_eq!(Locale::De.rss_title_date(12, 6, 2027), "12.06.2027");
        assert_eq!(Locale::En.rss_title_date(12, 6, 2027), "12 Jun 2027");
        assert_eq!(Locale::Fr.rss_title_date(12, 6, 2027), "12 juin 2027");
        assert!(Locale::De.declaration().contains("Verein"));
        assert!(Locale::En.declaration().contains("club"));
        assert!(Locale::Fr.declaration().contains("club"));
    }
}
