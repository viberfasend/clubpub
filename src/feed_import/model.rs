//! ClubPub-owned normalized feed values; no parser crate types.
//!
//! Spec: §5.15.2 (normalized item)

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The accepted feed formats.
///
/// Spec: §5.15.2
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedFormat {
    Rss,
    Atom,
}

/// How an item identity was determined.
///
/// Spec: §5.15.4 (identity order)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentityKind {
    Id,
    Url,
    Weak,
}

/// A `{field, code}` problem.
///
/// Spec: §5.15.6 (`validation_errors`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldIssue {
    pub field: String,
    pub code: String,
}

impl FieldIssue {
    pub(crate) fn new(field: &str, code: &str) -> Self {
        FieldIssue {
            field: field.to_owned(),
            code: code.to_owned(),
        }
    }
}

/// One namespace-qualified element found inside an item. The XML prefix is
/// not kept: selectors match namespace URI and local name.
///
/// Spec: §5.15.2 (extension selectors)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionValue {
    pub namespace: String,
    pub name: String,
    /// Direct text of the element as plain text.
    pub value: Option<String>,
    /// Attributes by qualified name (namespace declarations excluded).
    pub attributes: BTreeMap<String, String>,
}

/// One feed item.
///
/// Spec: §5.15.2, §5.15.4
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalizedItem {
    /// The RSS `guid` / Atom `id`, or `identity_key` when there is none.
    pub external_id: String,
    /// `id:…`, `url:…` or `weak:…`.
    pub identity_key: String,
    pub identity_kind: IdentityKind,
    /// `false` for weak identity, which never auto-publishes.
    pub identity_strong: bool,
    /// The item link as published (credentials removed).
    pub original_link: Option<String>,
    /// The canonical link (tracking parameters removed).
    pub link: Option<String>,
    pub title: String,
    /// Plain text (§5.11.4 model); empty when `text_overflow`.
    pub text: String,
    /// The body was larger than the per-item cap and was not converted.
    pub text_overflow: bool,
    /// RFC 3339 with the offset of the feed.
    pub published: Option<String>,
    pub updated: Option<String>,
    pub categories: Vec<String>,
    pub extensions: Vec<ExtensionValue>,
    /// Hash over title, text, link and categories. Change detection with
    /// mapped fields uses `Classification::content_hash`.
    pub base_hash: String,
    /// Problems found while parsing; any of them blocks auto-publication.
    pub issues: Vec<FieldIssue>,
}

/// A parsed feed.
///
/// Spec: §5.15.2
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalizedFeed {
    pub format: FeedFormat,
    pub title: String,
    /// RSS `ttl` in minutes.
    pub ttl_minutes: Option<u32>,
    /// Interval derived from `sy:updatePeriod`/`sy:updateFrequency`.
    pub syndication_minutes: Option<u32>,
    pub items: Vec<NormalizedItem>,
    /// Items beyond `max_items` were left out.
    pub items_truncated: bool,
}

impl NormalizedFeed {
    /// The largest interval the feed asks for; it may only increase the
    /// source's own interval.
    ///
    /// Spec: §5.15.4 (`ttl`/syndication hints)
    pub fn interval_hint_minutes(&self) -> Option<u32> {
        self.ttl_minutes.max(self.syndication_minutes)
    }
}
