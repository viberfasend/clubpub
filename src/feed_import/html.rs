//! Deterministic HTML → plain text for feed bodies. `ammonia` (html5ever)
//! reduces the markup to attribute-less block tags and drops scripts, styles
//! and embedded content; the remaining serialization is then flattened.
//!
//! Spec: §5.11.4 Content, §5.15.2

use std::collections::{HashMap, HashSet};

const BLOCK_TAGS: [&str; 24] = [
    "p",
    "div",
    "ul",
    "ol",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "table",
    "tr",
    "blockquote",
    "section",
    "article",
    "header",
    "footer",
    "pre",
    "hr",
    "dl",
    "nav",
    "aside",
    "figure",
    "figcaption",
];
const LINE_TAGS: [&str; 4] = ["br", "li", "dt", "dd"];
const CELL_TAGS: [&str; 2] = ["td", "th"];
const DROPPED: [&str; 12] = [
    "script", "style", "template", "noscript", "iframe", "object", "svg", "math", "title", "head",
    "textarea", "select",
];

/// Converts HTML to the plain-text model: blank line = paragraph, newline =
/// line break. No markup, attribute, script or style content survives.
///
/// Spec: §5.11.4, §5.15.2 (deterministic conversion)
pub fn html_to_text(html: &str) -> String {
    let mut builder = ammonia::Builder::new();
    builder
        .tags(
            BLOCK_TAGS
                .into_iter()
                .chain(LINE_TAGS)
                .chain(CELL_TAGS)
                .collect(),
        )
        .clean_content_tags(DROPPED.into_iter().collect())
        .tag_attributes(HashMap::new())
        .generic_attributes(HashSet::new())
        .link_rel(None);
    let clean = builder.clean(html).to_string();

    let mut out = String::with_capacity(clean.len());
    let mut rest = clean.as_str();
    while let Some(open) = rest.find('<') {
        push_text(&mut out, &rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('>') else {
            rest = "";
            break;
        };
        let tag = after[..close].trim_start_matches('/');
        let name = tag
            .split(|c: char| !c.is_ascii_alphanumeric())
            .next()
            .unwrap_or("");
        if BLOCK_TAGS.contains(&name) {
            out.push_str("\n\n");
        } else if name == "br" || (LINE_TAGS.contains(&name) && !after.starts_with('/')) {
            out.push('\n');
        } else if CELL_TAGS.contains(&name) {
            out.push(' ');
        }
        rest = &after[close + 1..];
    }
    push_text(&mut out, rest);
    normalize_plain_text(&out)
}

/// Appends HTML text: source whitespace collapses to one space, then the
/// entities of the serializer are decoded.
fn push_text(out: &mut String, text: &str) {
    let mut collapsed = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_ascii_whitespace() {
            space = true;
        } else {
            if space {
                collapsed.push(' ');
                space = false;
            }
            collapsed.push(c);
        }
    }
    if space {
        collapsed.push(' ');
    }
    out.push_str(
        &collapsed
            .replace("&nbsp;", " ")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#x27;", "'")
            .replace("&#39;", "'")
            .replace("&amp;", "&"),
    );
}

/// Normalizes plain text: `\n` line endings, no control characters, trimmed
/// lines, at most one blank line in a row.
///
/// Spec: §5.11.4 (plain-text model)
pub fn normalize_plain_text(text: &str) -> String {
    let unified = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(unified.len());
    let mut blank = false;
    for line in unified.split('\n') {
        let line: String = line
            .chars()
            .map(|c| if c == '\t' { ' ' } else { c })
            .filter(|c| !c.is_control())
            .collect();
        let line = line.trim();
        if line.is_empty() {
            blank = true;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank { "\n\n" } else { "\n" });
        }
        blank = false;
        out.push_str(line);
    }
    out
}
