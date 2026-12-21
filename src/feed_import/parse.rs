//! Adapter from the `rss` and `atom_syndication` crates to the normalized
//! model.
//!
//! Spec: §5.15.2 Feed adapter and mapping (ADR 0022)

use super::html::{html_to_text, normalize_plain_text};
use super::identity::{hash_parts, identity, links};
use super::model::{FeedFormat, FieldIssue, IdentityKind, NormalizedFeed, NormalizedItem};
use super::scan::{scan, Scan, ScannedItem, CONTENT_NS};
use super::{FeedError, FeedLimits};
use chrono::{DateTime, FixedOffset};
use std::collections::HashMap;

/// A text field as delivered by the feed.
struct Raw {
    value: String,
    is_html: bool,
}

struct RawItem {
    id: Option<String>,
    link: Option<String>,
    title: Raw,
    body: Raw,
    published: Option<DateTime<FixedOffset>>,
    updated: Option<DateTime<FixedOffset>>,
    categories: Vec<String>,
}

/// Parses an RSS 2.0 or Atom 1.0 document. `source_url` resolves relative
/// links and scopes weak identities; nothing is fetched. Items are ordered
/// newest first when every item is dated, else in document order, and cut to
/// `limits.max_items`.
///
/// Spec: §5.15.2, §5.15.4 (identity), AC-36
pub fn parse_feed(
    bytes: &[u8],
    limits: &FeedLimits,
    source_url: &str,
) -> Result<NormalizedFeed, FeedError> {
    let scanned = scan(bytes, limits)?;
    let (title, ttl_minutes, raw) = match scanned.format {
        FeedFormat::Rss => read_rss(bytes)?,
        FeedFormat::Atom => read_atom(bytes)?,
    };
    let Scan {
        format,
        items: extras,
        update_period,
        update_frequency,
    } = scanned;
    if raw.len() != extras.len() {
        return Err(FeedError::ParseFailed("inconsistent item structure"));
    }

    let mut items: Vec<NormalizedItem> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (raw, extra) in raw.into_iter().zip(extras) {
        let item = normalize(raw, extra, limits, source_url);
        match seen.get(&item.identity_key) {
            Some(&index) => {
                let first = &mut items[index];
                let conflict = FieldIssue::new("identity", "identity_conflict");
                if (first.base_hash != item.base_hash || first.extensions != item.extensions)
                    && !first.issues.contains(&conflict)
                {
                    first.issues.push(conflict);
                }
            }
            None => {
                seen.insert(item.identity_key.clone(), items.len());
                items.push(item);
            }
        }
    }

    let date = |item: &NormalizedItem| {
        item.published
            .as_deref()
            .or(item.updated.as_deref())
            .and_then(|d| DateTime::parse_from_rfc3339(d).ok())
    };
    if items.iter().all(|i| date(i).is_some()) {
        items.sort_by_key(|i| std::cmp::Reverse(date(i)));
    }
    let items_truncated = items.len() > limits.max_items;
    items.truncate(limits.max_items);

    Ok(NormalizedFeed {
        format,
        title: bounded_title(&title, limits),
        ttl_minutes,
        syndication_minutes: syndication_minutes(
            update_period.as_deref(),
            update_frequency.as_deref(),
        ),
        items,
        items_truncated,
    })
}

type FeedParts = (Raw, Option<u32>, Vec<RawItem>);

fn read_rss(bytes: &[u8]) -> Result<FeedParts, FeedError> {
    let channel =
        rss::Channel::read_from(bytes).map_err(|_| FeedError::ParseFailed("invalid RSS"))?;
    let plain = |value: Option<&str>| Raw {
        value: value.unwrap_or("").to_owned(),
        is_html: false,
    };
    let items = channel
        .items()
        .iter()
        .map(|item| RawItem {
            id: item.guid().map(|g| g.value().to_owned()),
            link: item.link().map(str::to_owned),
            title: plain(item.title()),
            body: Raw {
                value: item.description().unwrap_or("").to_owned(),
                is_html: true,
            },
            published: item
                .pub_date()
                .and_then(|d| DateTime::parse_from_rfc2822(d.trim()).ok()),
            updated: None,
            categories: item
                .categories()
                .iter()
                .map(|c| c.name().to_owned())
                .collect(),
        })
        .collect();
    let ttl = channel.ttl().and_then(|t| t.trim().parse().ok());
    Ok((plain(Some(channel.title())), ttl, items))
}

fn read_atom(bytes: &[u8]) -> Result<FeedParts, FeedError> {
    use atom_syndication::{Text, TextType};
    let feed = atom_syndication::Feed::read_from(bytes)
        .map_err(|_| FeedError::ParseFailed("invalid Atom"))?;
    let text = |t: &Text| Raw {
        value: t.value.clone(),
        is_html: !matches!(t.r#type, TextType::Text),
    };
    // The atom crate reports a missing `updated` as the epoch.
    let dated = |d: &DateTime<FixedOffset>| (d.timestamp() != 0).then_some(*d);
    let items = feed
        .entries()
        .iter()
        .map(|entry| {
            let content = entry.content().and_then(|c| {
                let value = c.value()?.to_owned();
                let kind = c.content_type().unwrap_or("text").to_ascii_lowercase();
                match kind.as_str() {
                    "text" | "text/plain" => Some(Raw {
                        value,
                        is_html: false,
                    }),
                    "html" | "xhtml" | "text/html" | "application/xhtml+xml" => Some(Raw {
                        value,
                        is_html: true,
                    }),
                    _ => None,
                }
            });
            let link = entry
                .links()
                .iter()
                .filter(|l| l.rel() == "alternate")
                .min_by_key(|l| l.mime_type().is_some_and(|m| m != "text/html"))
                .map(|l| l.href().to_owned());
            RawItem {
                id: Some(entry.id().to_owned()),
                link,
                title: text(entry.title()),
                body: content
                    .or_else(|| entry.summary().map(text))
                    .unwrap_or(Raw {
                        value: String::new(),
                        is_html: false,
                    }),
                published: entry.published().and_then(dated),
                updated: dated(entry.updated()),
                categories: entry
                    .categories()
                    .iter()
                    .flat_map(|c| c.label().into_iter().chain([c.term()]))
                    .map(str::to_owned)
                    .collect(),
            }
        })
        .collect();
    Ok((text(feed.title()), None, items))
}

fn bounded_title(title: &Raw, limits: &FeedLimits) -> String {
    if title.value.len() > limits.max_text_bytes {
        return String::new();
    }
    let text = if title.is_html {
        html_to_text(&title.value)
    } else {
        normalize_plain_text(&title.value)
    };
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize(
    raw: RawItem,
    extra: ScannedItem,
    limits: &FeedLimits,
    source_url: &str,
) -> NormalizedItem {
    let mut issues = Vec::new();
    // `content:encoded` is matched by namespace, not by the `content` prefix.
    let encoded = extra
        .extensions
        .iter()
        .find(|e| e.namespace == CONTENT_NS && e.name == "encoded")
        .and_then(|e| e.value.clone());
    let body = match encoded {
        Some(value) => Raw {
            value,
            is_html: true,
        },
        None => raw.body,
    };

    if raw.title.value.len() > limits.max_text_bytes {
        issues.push(FieldIssue::new("name", "too_long"));
    }
    let title = bounded_title(&raw.title, limits);

    let text_overflow = body.value.len() > limits.max_text_bytes;
    let text = if text_overflow {
        issues.push(FieldIssue::new("description", "too_long"));
        String::new()
    } else if body.is_html {
        html_to_text(&body.value)
    } else {
        normalize_plain_text(&body.value)
    };

    if extra.markup_in_core {
        issues.push(FieldIssue::new("description", "invalid_format"));
    }
    if extra.extensions_overflow {
        issues.push(FieldIssue::new("extensions", "too_long"));
    }
    let extensions = extra
        .extensions
        .into_iter()
        // The body is stored as `text`; raw markup is not kept.
        .filter(|e| !(e.namespace == CONTENT_NS && e.name == "encoded"))
        .map(|mut e| {
            e.value = e.value.map(|v| {
                if v.contains('<') {
                    html_to_text(&v)
                } else {
                    normalize_plain_text(&v)
                }
            });
            // Atom core elements carry the body as XML text content.
            if matches!(e.name.as_str(), "content" | "summary")
                && e.namespace == "http://www.w3.org/2005/Atom"
            {
                e.value = None;
            }
            e
        })
        .collect();

    let (original_link, link) = match raw.link.as_deref().and_then(|l| links(l, source_url)) {
        Some((original, canonical)) => (Some(original), Some(canonical)),
        None => (None, None),
    };
    let published = raw.published.map(|d| d.to_rfc3339());
    let updated = raw.updated.map(|d| d.to_rfc3339());

    let mut categories: Vec<String> = Vec::new();
    for category in raw.categories {
        let category = normalize_plain_text(&category);
        if category.len() > 200 {
            issues.push(FieldIssue::new("categories", "too_long"));
        } else if !category.is_empty() && !categories.contains(&category) {
            categories.push(category);
        }
        if categories.len() >= 50 {
            break;
        }
    }

    // An oversized body still has to change the hash when it changes.
    let content = if text_overflow {
        hash_parts(&[&body.value])
    } else {
        text.clone()
    };
    let (identity_key, identity_kind) = identity(
        raw.id.as_deref(),
        link.as_deref(),
        source_url,
        &title,
        published.as_deref(),
        &content,
    );
    let mut sorted = categories.clone();
    sorted.sort();
    let mut parts = vec![
        title.as_str(),
        content.as_str(),
        link.as_deref().unwrap_or(""),
    ];
    parts.extend(sorted.iter().map(String::as_str));
    let base_hash = hash_parts(&parts);
    let external_id = identity_key
        .strip_prefix("id:")
        .unwrap_or(&identity_key)
        .to_owned();

    NormalizedItem {
        external_id,
        identity_strong: identity_kind != IdentityKind::Weak,
        identity_key,
        identity_kind,
        original_link,
        link,
        title,
        text,
        text_overflow,
        published,
        updated,
        categories,
        extensions,
        base_hash,
        issues,
    }
}

fn syndication_minutes(period: Option<&str>, frequency: Option<&str>) -> Option<u32> {
    if period.is_none() && frequency.is_none() {
        return None;
    }
    let minutes: u32 = match period.unwrap_or("daily") {
        "hourly" => 60,
        "daily" => 1440,
        "weekly" => 10_080,
        "monthly" => 43_200,
        "yearly" => 525_600,
        _ => return None,
    };
    let frequency: u32 = frequency.and_then(|f| f.parse().ok()).unwrap_or(1);
    Some(minutes / frequency.max(1))
}
