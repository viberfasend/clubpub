//! Item identity and content hashes.
//!
//! Spec: §5.15.4 Polling, identity and changes

use super::model::IdentityKind;
use sha2::{Digest, Sha256};
use url::Url;

/// Longest `guid`/`id` or link used as identity, in bytes.
const MAX_IDENTITY_BYTES: usize = 2048;

/// SHA-256 (hex) over the JSON array of `parts`, so part boundaries cannot
/// be confused.
pub(crate) fn hash_parts(parts: &[&str]) -> String {
    let encoded = serde_json::Value::from(parts.to_vec()).to_string();
    Sha256::digest(encoded.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Parses an item link relative to the feed URL. Only `http(s)` survives;
/// credentials are removed. The second value also drops tracking parameters.
pub(crate) fn links(raw: &str, source_url: &str) -> Option<(String, String)> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_IDENTITY_BYTES {
        return None;
    }
    let mut url = match Url::parse(raw) {
        Ok(url) => url,
        Err(url::ParseError::RelativeUrlWithoutBase) => {
            Url::parse(source_url).ok()?.join(raw).ok()?
        }
        Err(_) => return None,
    };
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    // Both fail only for URLs without a host, which http(s) URLs always have.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    let original = url.to_string();
    if let Some(query) = url.query().map(str::to_owned) {
        let kept: Vec<&str> = query.split('&').filter(|p| !is_tracking(p)).collect();
        let kept = kept.join("&");
        url.set_query((!kept.is_empty()).then_some(kept.as_str()));
    }
    Some((original, url.to_string()))
}

fn is_tracking(pair: &str) -> bool {
    let key = pair.split('=').next().unwrap_or("").to_ascii_lowercase();
    key.starts_with("utm_") || matches!(key.as_str(), "fbclid" | "gclid" | "mc_cid" | "mc_eid")
}

/// Determines `(identity_key, kind)`: `guid`/`id`, else canonical link, else
/// a weak hash. A front-page link is shared by many items and therefore
/// still a link identity; duplicates within a feed are flagged by the parser.
pub(crate) fn identity(
    id: Option<&str>,
    link: Option<&str>,
    source_url: &str,
    title: &str,
    published: Option<&str>,
    content: &str,
) -> (String, IdentityKind) {
    if let Some(id) = id.map(str::trim) {
        if !id.is_empty() && id.len() <= MAX_IDENTITY_BYTES {
            return (format!("id:{id}"), IdentityKind::Id);
        }
    }
    if let Some(link) = link {
        return (format!("url:{link}"), IdentityKind::Url);
    }
    let hash = hash_parts(&[source_url, title, published.unwrap_or(""), content]);
    (format!("weak:{hash}"), IdentityKind::Weak)
}
