//! Classification of a normalized item into an event or announcement draft,
//! its validation and the separate auto-publication decision.
//!
//! Spec: §5.15.3 Setup, classification and review

use super::identity::hash_parts;
use super::mapping::{fold, CoreField, Mapping, Selector, StatusMapping};
use super::model::{FieldIssue, NormalizedItem};
use crate::domain::error::{DomainError, DomainResult};
use crate::domain::events::{validate_name, EventInput, MAX_DURATION_DAYS};
use crate::domain::text::{validate_description, validate_location_name, validate_note_content};
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use regex::Regex;
use serde::{Deserialize, Serialize};

/// Kind of object a draft becomes.
///
/// Spec: §5.15.3
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Event,
    Note,
}

/// The source's `default_kind`.
///
/// Spec: §5.15.3
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultKind {
    Event,
    Note,
    Review,
}

/// What decided the kind, in precedence order.
///
/// Spec: §5.15.3 (classification precedence)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassificationSource {
    Manual,
    Rule,
    Structured,
    Default,
    /// Reserved; no AI provider exists in this slice.
    Ai,
    /// Nothing decided: review.
    Unknown,
}

/// Status taken from an explicit source status mapping.
///
/// Spec: §5.15.4
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceStatus {
    Scheduled,
    Cancelled,
    Postponed,
}

/// Why an item must not be published without a person.
///
/// Spec: §5.15.3, §5.15.4, AC-35
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoBlocker {
    UnknownKind,
    WeakIdentity,
    Invalid,
    Conflict,
    AiContribution,
    /// Cancelled or postponed. A new event must not be created from it; for
    /// an already published event the publisher may apply the status through
    /// the normal lifecycle when this is the only blocker.
    StatusChange,
}

/// Normalized event input (§5.10.5); times are local in `timezone`.
///
/// Spec: §5.10.5 `EventInput`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventDraft {
    pub name: Option<String>,
    pub description: Option<String>,
    pub all_day: bool,
    pub start_local: Option<String>,
    pub end_local: Option<String>,
    pub timezone: String,
    pub location_name: Option<String>,
    pub street: Option<String>,
    pub postal_code: Option<String>,
    pub locality: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

impl From<EventDraft> for EventInput {
    fn from(d: EventDraft) -> Self {
        EventInput {
            name: d.name,
            description: d.description,
            category: None,
            all_day: Some(d.all_day),
            start_local: d.start_local,
            end_local: d.end_local,
            timezone: Some(d.timezone),
            location_name: d.location_name,
            street: d.street,
            postal_code: d.postal_code,
            locality: d.locality,
            lat: d.lat,
            lon: d.lon,
            // PATCH only; see `Classification::source_status`.
            status: None,
        }
    }
}

/// Normalized announcement input.
///
/// Spec: §5.10.5 `NoteInput`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteDraft {
    pub content: String,
}

/// Everything besides item and mapping that classification depends on.
///
/// Spec: §5.15.3
#[derive(Debug, Clone, Copy)]
pub struct ClassifyContext<'a> {
    pub now: DateTime<Utc>,
    /// `[instance] timezone`.
    pub timezone: Tz,
    pub default_kind: DefaultKind,
    /// The owner's current decision.
    pub manual_kind: Option<ItemKind>,
    /// Any published field or the kind depends on AI output.
    pub ai_contributed: bool,
    /// `[instance] bbox` as `[min_lon, min_lat, max_lon, max_lat]`.
    pub bbox: Option<[f64; 4]>,
    /// `[instance] postal_code_pattern`, compiled.
    pub postal_code_pattern: Option<&'a Regex>,
}

/// Result of classifying one item.
///
/// Spec: §5.15.3
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Classification {
    pub suggested_kind: Option<ItemKind>,
    pub classification_source: ClassificationSource,
    pub event: Option<EventDraft>,
    pub note: Option<NoteDraft>,
    pub validation_errors: Vec<FieldIssue>,
    /// Preview warnings, e.g. `publication_date_as_start`.
    pub warnings: Vec<FieldIssue>,
    pub source_status: Option<SourceStatus>,
    pub auto_blockers: Vec<AutoBlocker>,
    /// `true` only without any blocker. The source's `publish_policy` still
    /// applies.
    pub auto_eligible: bool,
    /// Hash over title, text, link, categories and mapped values (§5.15.4).
    pub content_hash: String,
}

/// A resolved field: the first valid value plus what else was found.
struct Picked<T> {
    value: Option<T>,
    conflict: bool,
    /// Code of the first invalid value, when no value was valid.
    error: Option<&'static str>,
    from_publication_date: bool,
}

fn raw_values(item: &NormalizedItem, selector: &Selector) -> Vec<String> {
    let values: Vec<Option<&str>> = match selector {
        Selector::Field(field) => vec![match field {
            CoreField::Title => Some(item.title.as_str()),
            CoreField::Text => Some(item.text.as_str()),
            CoreField::Link => item.link.as_deref(),
            CoreField::Published => item.published.as_deref(),
            CoreField::Updated => item.updated.as_deref(),
        }],
        Selector::Element {
            namespace,
            name,
            attribute,
        } => item
            .extensions
            .iter()
            .filter(|e| &e.namespace == namespace && &e.name == name)
            .map(|e| match attribute {
                Some(a) => e.attributes.get(a).map(String::as_str),
                None => e.value.as_deref(),
            })
            .collect(),
    };
    values
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect()
}

fn pick<T: PartialEq>(
    item: &NormalizedItem,
    selectors: &[Selector],
    parse: impl Fn(&str) -> Result<T, &'static str>,
) -> Picked<T> {
    let mut picked = Picked {
        value: None,
        conflict: false,
        error: None,
        from_publication_date: false,
    };
    for selector in selectors {
        for raw in raw_values(item, selector) {
            match parse(&raw) {
                Ok(value) => match &picked.value {
                    None => {
                        picked.value = Some(value);
                        picked.from_publication_date = selector.is_publication_date();
                    }
                    Some(first) => picked.conflict |= *first != value,
                },
                Err(code) => {
                    picked.error.get_or_insert(code);
                }
            }
        }
    }
    if picked.value.is_some() {
        picked.error = None;
    }
    picked
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum When {
    Day(NaiveDate),
    Minute(NaiveDateTime),
}

impl When {
    fn format(self) -> String {
        match self {
            When::Day(d) => d.format("%Y-%m-%d").to_string(),
            When::Minute(t) => t.format("%Y-%m-%dT%H:%M").to_string(),
        }
    }

    /// The instant `EventInput` will denote: earlier one when ambiguous.
    fn instant(self, tz: &Tz) -> Option<DateTime<Utc>> {
        let naive = match self {
            When::Day(d) => d.and_hms_opt(0, 0, 0)?,
            When::Minute(t) => t,
        };
        tz.from_local_datetime(&naive)
            .earliest()
            .map(|d| d.with_timezone(&Utc))
    }
}

/// Parses a date, a local time or a time with offset (RFC 3339 / RFC 2822),
/// converted to local time in `tz`. Seconds are dropped.
fn parse_when(raw: &str, tz: &Tz) -> Result<When, &'static str> {
    if let Ok(day) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        return Ok(When::Day(day));
    }
    let minute = |t: NaiveDateTime| {
        NaiveDateTime::parse_from_str(&t.format("%Y-%m-%dT%H:%M").to_string(), "%Y-%m-%dT%H:%M")
            .map(When::Minute)
            .map_err(|_| "invalid_format")
    };
    for format in [
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(local) = NaiveDateTime::parse_from_str(raw, format) {
            // `EventInput` rejects a time inside the DST gap.
            if tz.from_local_datetime(&local).earliest().is_none() {
                return Err("invalid_local_time");
            }
            return minute(local);
        }
    }
    let with_offset: DateTime<FixedOffset> = DateTime::parse_from_rfc3339(raw)
        .or_else(|_| DateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M%:z"))
        .or_else(|_| DateTime::parse_from_rfc2822(raw))
        .map_err(|_| "invalid_format")?;
    let local = with_offset.with_timezone(tz);
    // In the repeated autumn hour only the earlier instant can be expressed.
    if tz
        .from_local_datetime(&local.naive_local())
        .earliest()
        .is_some_and(|first| first != local)
    {
        return Err("ambiguous_local_time");
    }
    minute(local.naive_local())
}

#[derive(Default)]
struct Problems {
    errors: Vec<FieldIssue>,
    conflict: bool,
}

impl Problems {
    fn add(&mut self, field: &str, code: &str) {
        let issue = FieldIssue::new(field, code);
        if !self.errors.contains(&issue) {
            self.errors.push(issue);
        }
    }

    fn domain(&mut self, result: DomainResult<()>) {
        if let Err(DomainError::Validation { field, code }) = result {
            self.add(field, code);
        }
    }

    fn take<T>(&mut self, field: &str, picked: Picked<T>) -> Option<T> {
        if picked.conflict {
            self.conflict = true;
            self.add(field, "conflicting_values");
        }
        if let Some(code) = picked.error {
            self.add(field, code);
        }
        picked.value
    }
}

fn text_value(raw: &str) -> Result<String, &'static str> {
    Ok(raw.to_owned())
}

fn coordinate(limit: f64) -> impl Fn(&str) -> Result<f64, &'static str> {
    move |raw| {
        raw.parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && v.abs() <= limit)
            .ok_or("invalid_format")
    }
}

fn event_draft(
    item: &NormalizedItem,
    mapping: &Mapping,
    ctx: &ClassifyContext<'_>,
    problems: &mut Problems,
    warnings: &mut Vec<FieldIssue>,
) -> EventDraft {
    let m = &mapping.event;
    let tz = ctx.timezone;
    let non_empty = |s: &str| (!s.is_empty()).then(|| s.to_owned());
    let mut draft = EventDraft {
        timezone: tz.name().to_owned(),
        ..EventDraft::default()
    };

    draft.name = if m.name.is_empty() {
        non_empty(&item.title)
    } else {
        problems.take("name", pick(item, &m.name, text_value))
    };
    draft.description = if m.description.is_empty() {
        non_empty(&item.text)
    } else {
        problems.take("description", pick(item, &m.description, text_value))
    };
    let parse = |raw: &str| parse_when(raw, &tz);
    let start = pick(item, &m.start, parse);
    if start.from_publication_date {
        warnings.push(FieldIssue::new("start_local", "publication_date_as_start"));
    }
    let start = problems.take("start_local", start);
    let end = problems.take("end_local", pick(item, &m.end, parse));
    draft.location_name = problems.take("location_name", pick(item, &m.location_name, text_value));
    draft.street = problems.take("address.street", pick(item, &m.street, text_value));
    draft.postal_code = problems.take(
        "address.postal_code",
        pick(item, &m.postal_code, text_value),
    );
    draft.locality = problems.take("address.locality", pick(item, &m.locality, text_value));
    draft.lat = problems.take("location", pick(item, &m.lat, coordinate(90.0)));
    draft.lon = problems.take("location", pick(item, &m.lon, coordinate(180.0)));

    match &draft.name {
        Some(name) => problems.domain(validate_name(name)),
        None => problems.add("name", "required"),
    }
    if let Some(description) = &draft.description {
        problems.domain(validate_description(description));
    }
    if let Some(location) = &draft.location_name {
        problems.domain(validate_location_name(location));
    }

    // TODO(F-11 integration): the checks below mirror the private
    // `validate_postal_code`/`validate_coordinates`/`resolve_times` rules of
    // `domain::events` without needing a `Config`; share them.
    if let Some(pc) = &draft.postal_code {
        let ok = match ctx.postal_code_pattern {
            Some(re) => re.is_match(pc),
            None => pc.chars().count() <= 16,
        };
        if !ok {
            problems.add("address.postal_code", "invalid_format");
        }
    }
    match (draft.lat, draft.lon) {
        (Some(lat), Some(lon)) => {
            if let Some([min_lon, min_lat, max_lon, max_lat]) = ctx.bbox {
                if !(min_lon..=max_lon).contains(&lon) || !(min_lat..=max_lat).contains(&lat) {
                    problems.add("location", "outside_region");
                }
            }
        }
        (None, None) => {}
        _ => problems.add("location", "incomplete_location"),
    }
    match start {
        None => {
            if !problems.errors.iter().any(|e| e.field == "start_local") {
                problems.add("start_local", "required");
            }
        }
        Some(start) => {
            draft.all_day = matches!(start, When::Day(_));
            draft.start_local = Some(start.format());
            match start.instant(&tz) {
                Some(begin) => {
                    if begin < ctx.now {
                        problems.add("start_local", "start_in_past");
                    }
                    if let Some(end) = end {
                        draft.end_local = Some(end.format());
                        if matches!(end, When::Day(_)) != draft.all_day {
                            problems.add("end_local", "invalid_format");
                        } else if let Some(finish) = end.instant(&tz) {
                            if finish < begin {
                                problems.add("end_local", "end_before_start");
                            } else if (finish - begin).num_days() > MAX_DURATION_DAYS {
                                problems.add("end_local", "too_long_duration");
                            }
                        } else {
                            problems.add("end_local", "invalid_local_time");
                        }
                    }
                }
                None => problems.add("start_local", "invalid_local_time"),
            }
        }
    }
    draft
}

fn note_draft(item: &NormalizedItem, problems: &mut Problems) -> NoteDraft {
    // Title and body, without repeating a title the body starts with.
    let content = if item.text.is_empty() {
        item.title.clone()
    } else if item.text.starts_with(&item.title) {
        item.text.clone()
    } else {
        format!("{}\n\n{}", item.title, item.text)
    };
    problems.domain(validate_note_content(&content));
    NoteDraft { content }
}

fn source_status(
    item: &NormalizedItem,
    mapping: Option<&StatusMapping>,
    problems: &mut Problems,
) -> Option<SourceStatus> {
    let mapping = mapping?;
    let parse = |raw: &str| {
        let label = fold(raw);
        let has = |list: &[String]| list.iter().any(|l| fold(l) == label);
        if has(&mapping.cancelled) {
            Ok(SourceStatus::Cancelled)
        } else if has(&mapping.postponed) {
            Ok(SourceStatus::Postponed)
        } else if has(&mapping.scheduled) {
            Ok(SourceStatus::Scheduled)
        } else {
            Err("invalid_choice")
        }
    };
    problems.take("status", pick(item, &mapping.from, parse))
}

fn content_hash(item: &NormalizedItem, mapping: &Mapping) -> String {
    let mut parts = vec![item.base_hash.clone()];
    for (field, selectors) in mapping.event.selector_lists().iter().enumerate() {
        for selector in selectors.iter() {
            for value in raw_values(item, selector) {
                let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
                parts.push(format!("{field}={value}"));
            }
        }
    }
    parts.sort();
    parts.dedup();
    hash_parts(&parts.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Classifies `item` with the precedence manual decision, category rule,
/// complete structured event mapping, source default, unknown, builds the
/// draft for the chosen kind and decides separately about auto-publication.
///
/// Spec: §5.15.3, §5.15.2, §5.15.4, AC-35
pub fn classify(
    item: &NormalizedItem,
    mapping: &Mapping,
    ctx: &ClassifyContext<'_>,
) -> Classification {
    let labels: Vec<String> = item.categories.iter().map(|c| fold(c)).collect();
    let matches = |list: &[String]| list.iter().any(|l| labels.contains(&fold(l)));
    let rule_event = matches(&mapping.categories.event);
    let rule_note = matches(&mapping.categories.note);

    // A publication date is never evidence that an item is an event.
    let explicit: Vec<Selector> = mapping
        .event
        .start
        .iter()
        .filter(|s| !s.is_publication_date())
        .cloned()
        .collect();
    let explicit_start = pick(item, &explicit, |raw| parse_when(raw, &ctx.timezone));
    let has_explicit_start = explicit_start.value.is_some() || explicit_start.error.is_some();
    let structured = explicit_start.value.is_some()
        && (!item.title.is_empty() || !mapping.event.name.is_empty());

    let mut problems = Problems::default();
    let mut kind_conflict = false;
    let default = match ctx.default_kind {
        DefaultKind::Event => Some(ItemKind::Event),
        DefaultKind::Note => Some(ItemKind::Note),
        DefaultKind::Review => None,
    };
    let (kind, source) = if let Some(kind) = ctx.manual_kind {
        (Some(kind), ClassificationSource::Manual)
    } else if rule_event && rule_note {
        kind_conflict = true;
        problems.add("kind", "conflicting_rules");
        (None, ClassificationSource::Unknown)
    } else if rule_event {
        (Some(ItemKind::Event), ClassificationSource::Rule)
    } else if rule_note {
        (Some(ItemKind::Note), ClassificationSource::Rule)
    } else if structured && ctx.default_kind != DefaultKind::Note {
        (Some(ItemKind::Event), ClassificationSource::Structured)
    } else if let Some(kind) = default {
        (Some(kind), ClassificationSource::Default)
    } else {
        (None, ClassificationSource::Unknown)
    };
    if kind == Some(ItemKind::Note) && has_explicit_start {
        kind_conflict = true;
        // The owner's decision settles the conflict.
        if source != ClassificationSource::Manual {
            problems.add("kind", "structured_conflict");
        }
    }

    for issue in &item.issues {
        problems.add(&issue.field, &issue.code);
    }
    let mut warnings = Vec::new();
    let mut event = None;
    let mut note = None;
    match kind {
        Some(ItemKind::Event) => {
            event = Some(event_draft(
                item,
                mapping,
                ctx,
                &mut problems,
                &mut warnings,
            ));
        }
        Some(ItemKind::Note) => note = Some(note_draft(item, &mut problems)),
        None => {}
    }
    let status = source_status(item, mapping.event.status.as_ref(), &mut problems);

    let mut blockers = Vec::new();
    let mut block = |condition: bool, blocker: AutoBlocker| {
        if condition {
            blockers.push(blocker);
        }
    };
    block(kind.is_none(), AutoBlocker::UnknownKind);
    block(!item.identity_strong, AutoBlocker::WeakIdentity);
    block(!problems.errors.is_empty(), AutoBlocker::Invalid);
    block(problems.conflict || kind_conflict, AutoBlocker::Conflict);
    block(
        ctx.ai_contributed || source == ClassificationSource::Ai,
        AutoBlocker::AiContribution,
    );
    block(
        matches!(
            status,
            Some(SourceStatus::Cancelled | SourceStatus::Postponed)
        ),
        AutoBlocker::StatusChange,
    );

    Classification {
        suggested_kind: kind,
        classification_source: source,
        event,
        note,
        validation_errors: problems.errors,
        warnings,
        source_status: status,
        auto_eligible: blockers.is_empty(),
        auto_blockers: blockers,
        content_hash: content_hash(item, mapping),
    }
}
