//! Adapter, mapping and classification tests (§5.15.2, §5.15.3).

use super::*;
use chrono::{TimeZone, Utc};
use regex::Regex;

const RSS: &[u8] = include_bytes!("fixtures/events.rss");
const ATOM: &[u8] = include_bytes!("fixtures/events.atom");
const SOURCE: &str = "https://tv.example/feed.xml";
const EV: &str = "http://purl.org/rss/1.0/modules/event/";

fn parse(bytes: &[u8]) -> Result<NormalizedFeed, FeedError> {
    parse_feed(bytes, &FeedLimits::default(), SOURCE)
}

fn rss(items: &str) -> Vec<u8> {
    format!(
        "<rss version=\"2.0\" xmlns:ev=\"{EV}\"><channel><title>t</title><link>https://x.example/</link>\
         <description>d</description>{items}</channel></rss>"
    )
    .into_bytes()
}

fn item(body: &str) -> NormalizedItem {
    let mut feed = parse(&rss(&format!("<item>{body}</item>"))).expect("feed");
    feed.items.remove(0)
}

fn mapping() -> Mapping {
    Mapping::from_json(&format!(
        r#"{{"version":1,"event":{{
            "start":[{{"namespace":"{EV}","name":"startdate"}}],
            "end":[{{"namespace":"{EV}","name":"enddate"}}],
            "location_name":[{{"namespace":"{EV}","name":"location"}}]}},
            "categories":{{"event":["Termine"],"note":["news"]}}}}"#
    ))
    .expect("mapping")
}

fn ctx() -> ClassifyContext<'static> {
    ClassifyContext {
        now: Utc.with_ymd_and_hms(2026, 12, 21, 12, 0, 0).unwrap(),
        timezone: chrono_tz::Europe::Berlin,
        default_kind: DefaultKind::Review,
        manual_kind: None,
        ai_contributed: false,
        bbox: None,
        postal_code_pattern: None,
    }
}

fn event_item(start: &str, extra: &str) -> NormalizedItem {
    item(&format!(
        "<title>Fest</title><guid>g</guid><ev:startdate>{start}</ev:startdate>{extra}"
    ))
}

fn codes(c: &Classification) -> Vec<(&str, &str)> {
    c.validation_errors
        .iter()
        .map(|e| (e.field.as_str(), e.code.as_str()))
        .collect()
}

#[test]
fn rss_is_normalized_and_sanitized() {
    let feed = parse(RSS).unwrap();
    assert_eq!(feed.format, FeedFormat::Rss);
    assert_eq!(feed.interval_hint_minutes(), Some(720));
    let fest = &feed.items[0];
    assert_eq!(fest.identity_key, "id:fest-2027");
    assert_eq!(
        fest.link.as_deref(),
        Some("https://tv.example/termine/fest?id=7")
    );
    assert_eq!(fest.text, "Kaffee & Kuchen\n\nAb 14 Uhr.\nEintritt frei.");
    let note = &feed.items[1];
    assert_eq!(note.identity_key, "url:https://tv.example/news/trikots");
    assert_eq!(note.text, "Die Trikots sind da.");
    assert!(note.extensions.is_empty(), "{:?}", note.extensions);
    let json = serde_json::to_string(&feed).unwrap();
    for banned in ["<script", "alert", "color:red", "onerror", "track.example"] {
        assert!(!json.contains(banned), "{banned}");
    }
}

#[test]
fn unusual_prefix_classifies_by_rule() {
    let feed = parse(RSS).unwrap();
    let c = classify(&feed.items[0], &mapping(), &ctx());
    assert_eq!(c.suggested_kind, Some(ItemKind::Event));
    assert_eq!(c.classification_source, ClassificationSource::Rule);
    assert!(c.auto_eligible, "{:?}", c.validation_errors);
    let input = crate::domain::events::EventInput::from(c.event.unwrap());
    assert_eq!(input.start_local.as_deref(), Some("2027-06-12T14:00"));
    assert_eq!(input.location_name.as_deref(), Some("Turnhalle"));

    let c = classify(&feed.items[1], &mapping(), &ctx());
    assert_eq!(c.suggested_kind, Some(ItemKind::Note));
    assert_eq!(
        c.note.unwrap().content,
        "Neue Trikots\n\nDie Trikots sind da."
    );
    assert!(c.auto_eligible);
}

#[test]
fn atom_with_nested_default_namespace_and_attribute_selector() {
    let feed = parse(ATOM).unwrap();
    assert_eq!(feed.format, FeedFormat::Atom);
    let concert = &feed.items[0];
    assert_eq!(concert.text, "Mit Chor.");
    assert_eq!(concert.link.as_deref(), Some("https://tv.example/konzert"));
    assert!(concert.published.is_none());
    assert_eq!(feed.items[1].text, "Literal <b> text");
    let mapping = Mapping::from_json(
        r#"{"version":1,"event":{"start":[{"namespace":"urn:example:cal","name":"when","attribute":"start"}]}}"#,
    )
    .unwrap();
    let c = classify(concert, &mapping, &ctx());
    assert_eq!(c.classification_source, ClassificationSource::Structured);
    assert_eq!(
        c.event.unwrap().start_local.as_deref(),
        Some("2027-03-05T19:30")
    );
}

#[test]
fn namespace_declared_on_nested_elements_resolves() {
    let body = format!(
        "<title>Fest</title><guid>g</guid><a:startdate xmlns:a=\"{EV}\">2027-06-12</a:startdate>\
         <wrap><b:location xmlns:b=\"{EV}\">Halle</b:location></wrap>\
         <ev:enddate xmlns:ev=\"urn:other\">2027-06-14</ev:enddate>"
    );
    let c = classify(&item(&body), &mapping(), &ctx());
    let event = c.event.unwrap();
    assert!(event.all_day);
    assert_eq!(event.location_name.as_deref(), Some("Halle"));
    // The redeclared prefix no longer means the event namespace.
    assert_eq!(event.end_local, None);
}

#[test]
fn refused_documents() {
    let bomb = b"<?xml version=\"1.0\"?><!DOCTYPE rss [<!ENTITY a \"aaaaaaaaaa\">\
                 <!ENTITY b \"&a;&a;&a;&a;&a;\">]><rss version=\"2.0\"><channel><title>&b;</title></channel></rss>";
    let code = |b: &[u8]| parse(b).unwrap_err().code();
    assert_eq!(code(bomb), "feed_parse_failed");
    let deep = rss(&format!(
        "<item>{}{}</item>",
        "<x>".repeat(500),
        "</x>".repeat(500)
    ));
    assert_eq!(code(&deep), "feed_parse_failed");
    assert_eq!(
        parse(b"<!DOCTYPE html><html><body>x</body></html>"),
        Err(FeedError::HtmlNotFeed)
    );
    assert_eq!(parse(b"<html><p>x<br></html>"), Err(FeedError::HtmlNotFeed));
    assert_eq!(
        code(b"{\"version\":\"https://jsonfeed.org\"}"),
        "unsupported_feed_format"
    );
    assert_eq!(
        code(b"<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"/>"),
        "unsupported_feed_format"
    );
    assert_eq!(
        code(b"<rss version=\"0.91\"><channel/></rss>"),
        "unsupported_feed_format"
    );
    assert_eq!(code(b""), "feed_parse_failed");
    assert_eq!(code(b"<rss version=\"2.0\"><channel>"), "feed_parse_failed");
    assert_eq!(
        code(b"<rss version=\"2.0\"><channel></item></rss>"),
        "feed_parse_failed"
    );
    let small = FeedLimits {
        max_bytes: 10,
        ..FeedLimits::default()
    };
    assert_eq!(parse_feed(RSS, &small, SOURCE), Err(FeedError::TooLarge));
    let many: String = (0..100).map(|i| format!(" a{i}=\"\"")).collect();
    assert_eq!(code(&rss(&format!("<item{many}/>"))), "feed_parse_failed");
}

#[test]
fn overlong_text_is_an_error_not_a_truncation() {
    let long = "x".repeat(70_000);
    let big = item(&format!(
        "<title>t</title><guid>g</guid><description>{long}</description>"
    ));
    assert!(big.text_overflow && big.text.is_empty());
    let mut ctx = ctx();
    ctx.default_kind = DefaultKind::Note;
    let c = classify(&big, &Mapping::default(), &ctx);
    assert!(codes(&c).contains(&("description", "too_long")));
    assert!(!c.auto_eligible);

    let medium = item(&format!(
        "<title>t</title><guid>g</guid><description>{}</description>",
        "y".repeat(600)
    ));
    let c = classify(&medium, &Mapping::default(), &ctx);
    assert!(codes(&c).contains(&("content", "too_long")));
    assert!(c.note.unwrap().content.len() > 600);

    let markup = item("<title>t</title><guid>g</guid><description><p>lost</p></description>");
    assert!(!classify(&markup, &Mapping::default(), &ctx).auto_eligible);
}

#[test]
fn identity_and_duplicates() {
    let feed = parse(&rss(
        "<item><guid>g</guid><title>a</title></item><item><guid>g</guid><title>a</title></item>\
         <item><guid>h</guid><title>a</title></item><item><guid>h</guid><title>b</title></item>\
         <item><title>weak</title></item>",
    ))
    .unwrap();
    assert_eq!(feed.items.len(), 3);
    assert!(feed.items[0].issues.is_empty());
    assert_eq!(feed.items[1].issues[0].code, "identity_conflict");
    let weak = &feed.items[2];
    assert!(weak.identity_key.starts_with("weak:") && !weak.identity_strong);
    let mut ctx = ctx();
    ctx.default_kind = DefaultKind::Note;
    let c = classify(weak, &Mapping::default(), &ctx);
    assert_eq!(c.auto_blockers, [AutoBlocker::WeakIdentity]);
}

#[test]
fn newest_items_are_kept() {
    let dated = |day: u8| {
        format!("<item><guid>{day}</guid><pubDate>{day:02} Dec 2026 10:00:00 GMT</pubDate></item>")
    };
    let limits = FeedLimits {
        max_items: 2,
        ..FeedLimits::default()
    };
    let bytes = rss(&[dated(1), dated(3), dated(2)].concat());
    let feed = parse_feed(&bytes, &limits, SOURCE).unwrap();
    let ids: Vec<_> = feed.items.iter().map(|i| i.external_id.as_str()).collect();
    assert_eq!(ids, ["3", "2"]);
    assert!(feed.items_truncated);
}

#[test]
fn local_times_offsets_and_dst() {
    let run = |start: &str| {
        classify(&event_item(start, ""), &mapping(), &{
            let mut c = ctx();
            c.default_kind = DefaultKind::Event;
            c
        })
    };
    let start = |c: Classification| c.event.unwrap().start_local;
    assert_eq!(
        start(run("2027-06-12T14:00:00")).as_deref(),
        Some("2027-06-12T14:00")
    );
    assert_eq!(
        start(run("2027-06-12T12:00:00Z")).as_deref(),
        Some("2027-06-12T14:00")
    );
    assert!(codes(&run("2027-03-28T02:30")).contains(&("start_local", "invalid_local_time")));
    // Autumn: the earlier instant is expressible, the later one is not.
    assert!(run("2027-10-31T02:30:00+02:00").auto_eligible);
    assert!(
        codes(&run("2027-10-31T02:30:00+01:00")).contains(&("start_local", "ambiguous_local_time"))
    );
    assert!(codes(&run("2026-01-01T10:00")).contains(&("start_local", "start_in_past")));
    assert!(codes(&run("12.06.2027")).contains(&("start_local", "invalid_format")));
}

#[test]
fn event_validation_errors() {
    let with = |extra: &str| classify(&event_item("2027-06-12T14:00", extra), &mapping(), &ctx());
    assert!(codes(&with("<ev:enddate>2027-06-12T13:00</ev:enddate>"))
        .contains(&("end_local", "end_before_start")));
    assert!(codes(&with("<ev:enddate>2027-07-12T13:00</ev:enddate>"))
        .contains(&("end_local", "too_long_duration")));
    assert!(codes(&with("<ev:enddate>2027-06-13</ev:enddate>"))
        .contains(&("end_local", "invalid_format")));

    let geo = Mapping::from_json(&format!(
        r#"{{"version":1,"event":{{"start":[{{"namespace":"{EV}","name":"startdate"}}],
            "postal_code":[{{"namespace":"{EV}","name":"zip"}}],
            "lat":[{{"namespace":"{EV}","name":"lat"}}]}}}}"#
    ))
    .unwrap();
    let pattern = Regex::new("^[0-9]{5}$").unwrap();
    let mut ctx = ctx();
    ctx.postal_code_pattern = Some(&pattern);
    let c = classify(
        &event_item("2027-06-12", "<ev:zip>abc</ev:zip><ev:lat>49.2</ev:lat>"),
        &geo,
        &ctx,
    );
    assert!(codes(&c).contains(&("address.postal_code", "invalid_format")));
    assert!(codes(&c).contains(&("location", "incomplete_location")));
}

#[test]
fn conflicting_selectors_need_review() {
    let c = classify(
        &event_item(
            "2027-06-12T14:00",
            "<ev:startdate>2027-06-13T14:00</ev:startdate>",
        ),
        &mapping(),
        &ctx(),
    );
    assert_eq!(
        c.event.as_ref().unwrap().start_local.as_deref(),
        Some("2027-06-12T14:00")
    );
    assert!(codes(&c).contains(&("start_local", "conflicting_values")));
    assert!(c.auto_blockers.contains(&AutoBlocker::Conflict));
    // Equal values are no conflict.
    let same = "<ev:startdate>2027-06-12T14:00:00</ev:startdate>";
    assert!(classify(&event_item("2027-06-12T14:00", same), &mapping(), &ctx()).auto_eligible);
}

#[test]
fn precedence_and_conflicts() {
    let structured = event_item("2027-06-12T14:00", "");
    let mut ctx = ctx();
    ctx.default_kind = DefaultKind::Note;
    let c = classify(&structured, &mapping(), &ctx);
    assert_eq!(c.classification_source, ClassificationSource::Default);
    assert_eq!(c.suggested_kind, Some(ItemKind::Note));
    assert!(codes(&c).contains(&("kind", "structured_conflict")));
    assert!(!c.auto_eligible);

    ctx.manual_kind = Some(ItemKind::Note);
    let c = classify(&structured, &mapping(), &ctx);
    assert_eq!(c.classification_source, ClassificationSource::Manual);
    assert!(c.validation_errors.is_empty());

    ctx.manual_kind = None;
    ctx.default_kind = DefaultKind::Review;
    let plain = item("<title>Hallo</title><guid>g</guid>");
    let c = classify(&plain, &mapping(), &ctx);
    assert_eq!(c.classification_source, ClassificationSource::Unknown);
    assert_eq!(c.auto_blockers, [AutoBlocker::UnknownKind]);

    let both =
        item("<title>x</title><guid>g</guid><category>TERMINE</category><category>News</category>");
    let c = classify(&both, &mapping(), &ctx);
    assert!(codes(&c).contains(&("kind", "conflicting_rules")));
    assert_eq!(c.suggested_kind, None);

    ctx.ai_contributed = true;
    let c = classify(&structured, &mapping(), &ctx);
    assert_eq!(c.auto_blockers, [AutoBlocker::AiContribution]);
}

#[test]
fn publication_date_only_by_explicit_mapping() {
    let dated =
        item("<title>Fest</title><guid>g</guid><pubDate>Sat, 12 Jun 2027 10:00:00 GMT</pubDate>");
    let mapping =
        Mapping::from_json(r#"{"version":1,"event":{"start":[{"field":"published"}]}}"#).unwrap();
    let mut ctx = ctx();
    let c = classify(&dated, &mapping, &ctx);
    assert_eq!(c.suggested_kind, None);
    ctx.default_kind = DefaultKind::Event;
    let c = classify(&dated, &mapping, &ctx);
    assert_eq!(c.warnings[0].code, "publication_date_as_start");
    assert_eq!(
        c.event.unwrap().start_local.as_deref(),
        Some("2027-06-12T12:00")
    );
    let c = classify(&dated, &Mapping::default(), &ctx);
    assert!(codes(&c).contains(&("start_local", "required")));
}

#[test]
fn explicit_status_mapping() {
    let mapping = Mapping::from_json(&format!(
        r#"{{"version":1,"event":{{"start":[{{"namespace":"{EV}","name":"startdate"}}],
            "status":{{"from":[{{"namespace":"{EV}","name":"status"}}],"cancelled":["Abgesagt"]}}}}}}"#
    ))
    .unwrap();
    let c = classify(
        &event_item("2027-06-12", "<ev:status>ABGESAGT</ev:status>"),
        &mapping,
        &ctx(),
    );
    assert_eq!(c.source_status, Some(SourceStatus::Cancelled));
    assert_eq!(c.auto_blockers, [AutoBlocker::StatusChange]);
    let c = classify(
        &event_item("2027-06-12", "<ev:status>vielleicht</ev:status>"),
        &mapping,
        &ctx(),
    );
    assert!(codes(&c).contains(&("status", "invalid_choice")));
}

#[test]
fn mapping_is_strict() {
    for bad in [
        r#"{}"#,
        r#"{"version":2}"#,
        r#"{"version":1,"extra":true}"#,
        r#"{"version":1,"event":{"begin":[]}}"#,
        r#"{"version":1,"event":{"start":[{"name":"x"}]}}"#,
        r#"{"version":1,"event":{"start":[{"namespace":"u","name":"ev:x"}]}}"#,
        r#"{"version":1,"event":{"start":[{"field":"published","name":"x"}]}}"#,
        r#"{"version":1,"event":{"start":[{"field":"body"}]}}"#,
        r#"{"version":1,"categories":{"event":["A"],"note":["a"]}}"#,
    ] {
        assert_eq!(
            Mapping::from_json(bad),
            Err(FeedError::InvalidMapping),
            "{bad}"
        );
        assert!(serde_json::from_str::<Mapping>(bad).is_err(), "{bad}");
    }
    let stored = serde_json::to_string(&mapping()).unwrap();
    assert_eq!(Mapping::from_json(&stored).unwrap(), mapping());
}

#[test]
fn hashes_ignore_formatting_and_cover_mapped_fields() {
    let hash = |body: &str| classify(&item(body), &mapping(), &ctx()).content_hash;
    let base = hash("<guid>g</guid><title>T</title><description>&lt;p&gt;a b&lt;/p&gt;</description><ev:startdate>2027-01-01</ev:startdate>");
    let reformatted = hash("\n <ev:startdate> 2027-01-01 </ev:startdate>\n <description><![CDATA[<div>a\n   b</div>]]></description>\n <title>T</title> <guid>g</guid><ev:views>9</ev:views>");
    assert_eq!(base, reformatted);
    let moved = hash("<guid>g</guid><title>T</title><description>a b</description><ev:startdate>2027-01-02</ev:startdate>");
    assert_ne!(base, moved);
}

#[test]
fn damaged_input_never_panics() {
    for fixture in [RSS, ATOM] {
        for end in (0..fixture.len()).step_by(7) {
            let _ = parse(&fixture[..end]);
        }
        for at in (0..fixture.len()).step_by(5) {
            for byte in [b'<', b'>', b'&', b'"', b':', 0, 0xff] {
                let mut damaged = fixture.to_vec();
                damaged[at] = byte;
                let _ = parse(&damaged);
            }
        }
    }
}

#[test]
fn declared_latin1_encoding_is_decoded() {
    let mut bytes = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><rss version=\"2.0\"><channel><title>t</title><link>https://x.example/</link><description>d</description><item><guid>g</guid><title>Fr\xfchschoppen</title></item></channel></rss>".to_vec();
    assert_eq!(parse(&bytes).unwrap().items[0].title, "Frühschoppen");
    bytes.truncate(bytes.len() - 6);
    assert!(parse(&bytes).is_err());
}
