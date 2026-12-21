//! The versioned per-source mapping with strict deserialization.
//!
//! Spec: §5.15.2 (versioned JSON mapping)

use super::FeedError;
use serde::{Deserialize, Serialize};

/// The only supported mapping version.
///
/// Spec: §5.15.2
pub const MAPPING_VERSION: u32 = 1;

const MAX_SELECTORS: usize = 10;
const MAX_LABELS: usize = 100;

/// Adapter logical names of core fields.
///
/// Spec: §5.15.2 (core fields use adapter logical names)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoreField {
    Title,
    Text,
    Link,
    Published,
    Updated,
}

/// Where a value comes from: `{"field": …}` or
/// `{"namespace": …, "name": …, "attribute"?: …}`.
///
/// Spec: §5.15.2 (selectors match namespace URI + local name)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawSelector", into = "RawSelector")]
pub enum Selector {
    Field(CoreField),
    Element {
        namespace: String,
        name: String,
        attribute: Option<String>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSelector {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    field: Option<CoreField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    namespace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attribute: Option<String>,
}

impl TryFrom<RawSelector> for Selector {
    type Error = FeedError;

    fn try_from(raw: RawSelector) -> Result<Self, FeedError> {
        match raw {
            RawSelector {
                field: Some(field),
                namespace: None,
                name: None,
                attribute: None,
            } => Ok(Selector::Field(field)),
            RawSelector {
                field: None,
                namespace: Some(namespace),
                name: Some(name),
                attribute,
            } if !namespace.is_empty()
                && !name.is_empty()
                && !name.contains(':')
                && attribute.as_deref() != Some("") =>
            {
                Ok(Selector::Element {
                    namespace,
                    name,
                    attribute,
                })
            }
            _ => Err(FeedError::InvalidMapping),
        }
    }
}

impl From<Selector> for RawSelector {
    fn from(selector: Selector) -> Self {
        let mut raw = RawSelector {
            field: None,
            namespace: None,
            name: None,
            attribute: None,
        };
        match selector {
            Selector::Field(field) => raw.field = Some(field),
            Selector::Element {
                namespace,
                name,
                attribute,
            } => {
                raw.namespace = Some(namespace);
                raw.name = Some(name);
                raw.attribute = attribute;
            }
        }
        raw
    }
}

impl Selector {
    /// Whether the selector reads a publication timestamp, which as event
    /// start needs a preview warning.
    ///
    /// Spec: §5.15.2 (`pubDate`, `atom:published`, `dc:date`)
    pub fn is_publication_date(&self) -> bool {
        match self {
            Selector::Field(field) => {
                matches!(field, CoreField::Published | CoreField::Updated)
            }
            Selector::Element {
                namespace, name, ..
            } => {
                (namespace == "http://purl.org/dc/elements/1.1/" && name == "date")
                    || (namespace == "http://purl.org/dc/terms/"
                        && matches!(name.as_str(), "date" | "issued" | "created" | "modified"))
                    || (namespace == "http://www.w3.org/2005/Atom"
                        && matches!(name.as_str(), "published" | "updated"))
            }
        }
    }
}

/// Explicit mapping of source status values.
///
/// Spec: §5.15.4 (explicit source status mapping)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusMapping {
    pub from: Vec<Selector>,
    #[serde(default)]
    pub scheduled: Vec<String>,
    #[serde(default)]
    pub cancelled: Vec<String>,
    #[serde(default)]
    pub postponed: Vec<String>,
}

/// Selectors per event field; an empty list means unmapped. `name` and
/// `description` default to the item title and text.
///
/// Spec: §5.15.2, §5.10.5 `EventInput`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct EventMapping {
    pub name: Vec<Selector>,
    pub description: Vec<Selector>,
    pub start: Vec<Selector>,
    pub end: Vec<Selector>,
    pub location_name: Vec<Selector>,
    pub street: Vec<Selector>,
    pub postal_code: Vec<Selector>,
    pub locality: Vec<Selector>,
    pub lat: Vec<Selector>,
    pub lon: Vec<Selector>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<StatusMapping>,
}

impl EventMapping {
    pub(crate) fn selector_lists(&self) -> [&[Selector]; 11] {
        [
            &self.name,
            &self.description,
            &self.start,
            &self.end,
            &self.location_name,
            &self.street,
            &self.postal_code,
            &self.locality,
            &self.lat,
            &self.lon,
            self.status.as_ref().map_or(&[], |s| s.from.as_slice()),
        ]
    }
}

/// Exact category labels per kind, compared case-folded.
///
/// Spec: §5.15.2 (category mappings)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CategoryMapping {
    pub event: Vec<String>,
    pub note: Vec<String>,
}

/// Case folding for category and status labels.
pub(crate) fn fold(label: &str) -> String {
    label.trim().to_uppercase().to_lowercase()
}

/// A validated source mapping.
///
/// Spec: §5.15.2
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawMapping")]
pub struct Mapping {
    pub version: u32,
    pub event: EventMapping,
    pub categories: CategoryMapping,
}

impl Default for Mapping {
    fn default() -> Self {
        Mapping {
            version: MAPPING_VERSION,
            event: EventMapping::default(),
            categories: CategoryMapping::default(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMapping {
    version: u32,
    #[serde(default)]
    event: EventMapping,
    #[serde(default)]
    categories: CategoryMapping,
}

impl TryFrom<RawMapping> for Mapping {
    type Error = FeedError;

    fn try_from(raw: RawMapping) -> Result<Self, FeedError> {
        let status_labels: Vec<&String> = raw.event.status.iter().fold(Vec::new(), |mut all, s| {
            all.extend(s.scheduled.iter().chain(&s.cancelled).chain(&s.postponed));
            all
        });
        let note: Vec<String> = raw.categories.note.iter().map(|l| fold(l)).collect();
        let mut folded_status: Vec<String> = status_labels.iter().map(|l| fold(l)).collect();
        let status_count = folded_status.len();
        folded_status.sort();
        folded_status.dedup();
        let invalid = raw.version != MAPPING_VERSION
            || raw
                .event
                .selector_lists()
                .iter()
                .any(|l| l.len() > MAX_SELECTORS)
            || raw.categories.event.len() > MAX_LABELS
            || raw.categories.note.len() > MAX_LABELS
            || status_count > MAX_LABELS
            || folded_status.len() != status_count
            || raw.categories.event.iter().any(|l| note.contains(&fold(l)));
        if invalid {
            return Err(FeedError::InvalidMapping);
        }
        Ok(Mapping {
            version: raw.version,
            event: raw.event,
            categories: raw.categories,
        })
    }
}

impl Mapping {
    /// Parses a stored or submitted mapping; unknown versions and fields are
    /// rejected.
    ///
    /// Spec: §5.15.2 (`invalid_mapping`)
    pub fn from_json(json: &str) -> Result<Mapping, FeedError> {
        serde_json::from_str(json).map_err(|_| FeedError::InvalidMapping)
    }
}
