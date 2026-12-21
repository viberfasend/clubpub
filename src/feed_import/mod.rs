//! Inbound RSS 2.0 / Atom 1.0 import: parser adapter, mapping and
//! classification (F-11, ADR 0022). Everything here is pure: bytes and a
//! mapping go in, values come out; no network and no database. Feed URLs and
//! bodies are never logged.
//!
//! Spec: §5.15.2 Feed adapter and mapping, §5.15.3 Setup, classification and
//! review, §5.15.4 (identity and hashes)

mod classify;
mod fetch;
mod html;
mod identity;
mod mapping;
mod model;
mod parse;
mod publisher;
mod scan;
mod service;
mod worker;

pub use classify::{
    classify, AutoBlocker, Classification, ClassificationSource, ClassifyContext, DefaultKind,
    EventDraft, ItemKind, NoteDraft, SourceStatus,
};
pub use fetch::{fetch_feed, validate_feed_url, FetchError, FetchOutcome, MAX_RETRY_AFTER};
pub use html::{html_to_text, normalize_plain_text};
pub use mapping::{
    CategoryMapping, CoreField, EventMapping, Mapping, Selector, StatusMapping, MAPPING_VERSION,
};
pub use model::{
    ExtensionValue, FeedFormat, FieldIssue, IdentityKind, NormalizedFeed, NormalizedItem,
};
pub use parse::parse_feed;
pub use publisher::{publish_item, PublishError, PublishMode, PublishOutcome};
pub use service::{import_item, ImportError, ImportMode, ImportOutcome, StoredDraft};
pub use worker::{
    poll_retry_delay, process_due_polls, run_with_shutdown, CLAIM_WINDOW, MAX_GLOBAL_FETCHES,
    MAX_PER_HOST_FETCHES,
};

/// Bounds applied while parsing one feed document.
///
/// Spec: §5.15.2, §5.15.4 (bounded body), AC-36
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeedLimits {
    /// Largest accepted document in bytes.
    pub max_bytes: usize,
    /// Most recent items returned.
    pub max_items: usize,
    /// Deepest accepted element nesting.
    pub max_depth: usize,
    /// Largest raw title, body or extension data kept per item, in bytes.
    pub max_text_bytes: usize,
}

impl Default for FeedLimits {
    fn default() -> Self {
        FeedLimits {
            max_bytes: 2 * 1024 * 1024,
            max_items: 25,
            max_depth: 64,
            max_text_bytes: 64 * 1024,
        }
    }
}

/// Why a feed document or mapping was refused. The messages never contain
/// feed content or URLs.
///
/// Spec: §5.15.2, §5.15.6 (error codes)
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FeedError {
    #[error("unsupported feed format (only RSS 2.0 and Atom 1.0)")]
    UnsupportedFormat,
    #[error("the document is an HTML page, not a feed")]
    HtmlNotFeed,
    #[error("the feed exceeds the size limit")]
    TooLarge,
    #[error("the feed could not be parsed: {0}")]
    ParseFailed(&'static str),
    #[error("invalid feed mapping")]
    InvalidMapping,
}

impl FeedError {
    /// The API error code.
    ///
    /// Spec: §5.15.6
    pub fn code(&self) -> &'static str {
        match self {
            FeedError::UnsupportedFormat => "unsupported_feed_format",
            FeedError::HtmlNotFeed | FeedError::ParseFailed(_) => "feed_parse_failed",
            FeedError::TooLarge => "feed_too_large",
            FeedError::InvalidMapping => "invalid_mapping",
        }
    }
}

#[cfg(test)]
mod tests;
