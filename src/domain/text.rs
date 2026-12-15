//! Plain text → HTML (spec §5.11.4, ADR 0012): blank line = paragraph,
//! newline = `<br>`, bare `https://` URLs become links with
//! `rel="nofollow noopener noreferrer"`. Everything is escaped first; the
//! result then goes through `ammonia` as a safety net.
//!
//! Only `p`, `br` and `a` are allowed in the output.
//!
//! Spec: §5.11.4 Content, §5.4 (Mastodon/Mobilizon display)

use crate::domain::error::DomainError;
use crate::domain::error::DomainResult;

/// Maximum length of an event description (plain text, characters).
///
/// Spec: §5.11.4 (limits)
pub const MAX_DESCRIPTION: usize = 5000;

/// Maximum length of a location name.
///
/// Spec: §5.11.4 (limits)
pub const MAX_LOCATION_NAME: usize = 150;

/// Maximum length of an announcement (plain text, characters).
///
/// Spec: §5.11.4 (limits)
pub const MAX_NOTE_CONTENT: usize = 500;

/// Maximum length of a club summary (plain text, characters).
///
/// Spec: §5.11.4 (limits)
pub const MAX_CLUB_SUMMARY: usize = 500;

/// Maximum length of sanitized remote content (`inbox_item`, characters of
/// the sanitized HTML); longer remote content is truncated and sanitized
/// again (§5.11.4, decided with issue #28).
///
/// Spec: §5.11.4 (incoming limit)
pub const MAX_REMOTE_CONTENT: usize = 10_000;

/// Escapes all HTML-significant characters.
///
/// Spec: §5.11.4 (escape everything)
pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(c),
        }
    }
    out
}

/// Converts plain text to safe HTML: paragraphs (`<p>`), line breaks (`<br>`)
/// and `https://` links, then sanitized with ammonia (whitelist `p`, `br`,
/// `a[href][rel]`).
///
/// Spec: §5.11.4, §5.4
pub fn plain_text_to_html(input: &str) -> String {
    let escaped = escape_html(input);
    let linkified = linkify_https(&escaped);
    let paragraphs = paragraphs(&linkified);
    ammonia_clean(&paragraphs)
}

/// Wraps bare `https://…` tokens in links with
/// `rel="nofollow noopener noreferrer"` (§5.11.4).
///
/// Spec: §5.11.4
fn linkify_https(escaped: &str) -> String {
    let mut out = String::with_capacity(escaped.len());
    let mut first = true;
    for token in escaped.split_inclusive(char::is_whitespace) {
        let trimmed = token.trim_end();
        let trailing = &token[trimmed.len()..];
        if trimmed.starts_with("https://") && !trimmed.contains('"') && !trimmed.contains('<') {
            out.push_str(&format!(
                "<a href=\"{trimmed}\" rel=\"nofollow noopener noreferrer\">{trimmed}</a>{trailing}"
            ));
        } else {
            out.push_str(token);
        }
        let _ = first;
        first = false;
    }
    out
}

/// Splits on blank lines into `<p>` paragraphs, joining single newlines with
/// `<br>`.
///
/// Spec: §5.11.4 (blank line = paragraph, newline = `<br>`)
fn paragraphs(linkified: &str) -> String {
    let mut out = String::new();
    for para in linkified.split("\n\n") {
        let para = para.trim_matches('\n');
        if para.trim().is_empty() {
            continue;
        }
        let joined = para.replace('\n', "<br>");
        out.push_str("<p>");
        out.push_str(&joined);
        out.push_str("</p>");
    }
    out
}

/// Safety net: ammonia with the whitelist `p`, `br`, `a[href, rel]`.
///
/// Spec: §5.11.4 ("passes it through ammonia"), ADR 0012
fn ammonia_clean(html: &str) -> String {
    let mut builder = ammonia::Builder::new();
    builder
        .tags(["p", "br", "a"].into_iter().collect())
        .add_tag_attributes("a", ["href"])
        // ammonia manages `rel` itself; it sets exactly this value on all links.
        .link_rel(Some("nofollow noopener noreferrer"))
        .url_schemes(["https"].into_iter().collect());
    builder.clean(html).to_string()
}

/// The incoming whitelist of §5.4 for remote HTML (stored in `inbox_item`
/// only): `p br a strong em ul ol li blockquote`, links only `http(s)`
/// with `rel="nofollow noopener noreferrer"`. `ammonia` removes every other
/// tag (including `<script>` and its content), every event-handler and
/// `style` attribute, and non-http(s) URL schemes such as `javascript:`.
///
/// Spec: §5.4 (incoming whitelist), §5.11.4, §5.8 AC-25
fn ammonia_remote(html: &str) -> String {
    let mut builder = ammonia::Builder::new();
    builder
        .tags(
            [
                "p",
                "br",
                "a",
                "strong",
                "em",
                "ul",
                "ol",
                "li",
                "blockquote",
            ]
            .into_iter()
            .collect(),
        )
        .add_tag_attributes("a", ["href"])
        .link_rel(Some("nofollow noopener noreferrer"))
        .url_schemes(["http", "https"].into_iter().collect());
    builder.clean(html).to_string()
}

/// Sanitizes incoming remote HTML with the §5.4 whitelist before it is
/// stored (§5.11.4). Content longer than [`MAX_REMOTE_CONTENT`] characters
/// of sanitized HTML is truncated and sanitized again, so a tag cut in
/// half cannot survive as markup (truncation cannot introduce new markup,
/// and the second pass normalizes any dangling fragment).
///
/// Spec: §5.4 (incoming whitelist), §5.11.4 (10 000-character limit), AC-25
pub fn sanitize_remote_html(input: &str) -> String {
    let cleaned = ammonia_remote(input);
    if cleaned.chars().count() <= MAX_REMOTE_CONTENT {
        return cleaned;
    }
    let truncated: String = cleaned.chars().take(MAX_REMOTE_CONTENT).collect();
    ammonia_remote(&truncated)
}

/// Reduces remote markup to plain text (for names stored in `remote_actor`,
/// §5.11.4): tags are stripped (including the content of `<script>` and
/// `<style>`), remaining entities are decoded so the stored value is true
/// plain text.
///
/// Spec: §5.11.4 (names in `remote_actor` as plain text)
pub fn plain_text_from_remote(input: &str) -> String {
    let mut builder = ammonia::Builder::new();
    builder.tags(std::collections::HashSet::new());
    let escaped = builder.clean(input).to_string();
    // html5ever serializes text with the five entities of `escape_html`;
    // decode them back so the stored string is plain text, not escaped HTML.
    escaped
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
}

/// Validates a plain-text event description: max 5000 characters.
///
/// Spec: §5.11.4 (limits), §5.10.5 `EventInput.description`
pub fn validate_description(input: &str) -> DomainResult<()> {
    if input.chars().count() > MAX_DESCRIPTION {
        return Err(DomainError::validation("description", "too_long"));
    }
    Ok(())
}

/// Validates a location name: max 150 characters.
///
/// Spec: §5.11.4 (limits), §5.10.5 `EventInput.location_name`
pub fn validate_location_name(input: &str) -> DomainResult<()> {
    if input.chars().count() > MAX_LOCATION_NAME {
        return Err(DomainError::validation("location_name", "too_long"));
    }
    Ok(())
}

/// Validates announcement content (`NoteInput.content`): required, 1–500
/// characters of plain text.
///
/// Spec: §5.11.4 (limits), §5.10.5 `NoteInput`
pub fn validate_note_content(input: &str) -> DomainResult<()> {
    let len = input.chars().count();
    if len < 1 {
        return Err(DomainError::validation("content", "too_short"));
    }
    if len > MAX_NOTE_CONTENT {
        return Err(DomainError::validation("content", "too_long"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_everything() {
        assert_eq!(
            escape_html("<b>&\"'</b>"),
            "&lt;b&gt;&amp;&quot;&#x27;&lt;/b&gt;"
        );
    }

    #[test]
    fn paragraphs_and_breaks() {
        assert_eq!(plain_text_to_html("a\nb"), "<p>a<br>b</p>");
        assert_eq!(plain_text_to_html("a\n\nb"), "<p>a</p><p>b</p>");
        assert_eq!(plain_text_to_html(""), "");
        assert_eq!(plain_text_to_html("a\n\n\nb"), "<p>a</p><p>b</p>");
    }

    #[test]
    fn script_is_neutralized() {
        let html = plain_text_to_html("<script>alert(1)</script>");
        assert!(!html.contains("<script>"), "{html}");
        assert!(html.contains("&lt;script&gt;"), "{html}");
    }

    #[test]
    fn https_urls_become_links() {
        let html = plain_text_to_html("siehe https://example.org/x?a=1&b=2 mehr");
        assert!(
            html.contains("<a href=\"https://example.org/x?a=1&amp;b=2\" rel=\"nofollow noopener noreferrer\">"),
            "{html}"
        );
        // http URLs stay plain text.
        let html = plain_text_to_html("http://example.org");
        assert!(!html.contains("<a "), "{html}");
    }

    #[test]
    fn ammonia_keeps_only_p_br_a() {
        // Even if our own pipeline were bypassed, ammonia strips the rest.
        let mut builder = ammonia::Builder::new();
        builder
            .tags(["p", "br", "a"].into_iter().collect())
            .add_tag_attributes("a", ["href"])
            .link_rel(Some("nofollow noopener noreferrer"))
            .url_schemes(["https"].into_iter().collect());
        let cleaned = builder
            .clean(
                "<p>ok</p><script>x</script><b>no</b><a href=\"https://x\" rel=\"nofollow\">l</a>",
            )
            .to_string();
        assert_eq!(
            cleaned,
            "<p>ok</p>no<a href=\"https://x\" rel=\"nofollow noopener noreferrer\">l</a>"
        );
    }

    #[test]
    fn description_limit() {
        assert!(validate_description(&"x".repeat(5000)).is_ok());
        assert!(validate_description(&"x".repeat(5001)).is_err());
        assert!(validate_location_name(&"x".repeat(150)).is_ok());
        assert!(validate_location_name(&"x".repeat(151)).is_err());
    }

    /// Spec: §5.4 incoming whitelist, §5.11.4, AC-25
    #[test]
    fn remote_html_is_sanitized_with_the_incoming_whitelist() {
        let html = sanitize_remote_html(
            "<p>ok <strong>bold</strong> <em>italic</em></p>\
             <script>alert(1)</script>\
             <p onclick=\"evil()\">handler</p>\
             <a href=\"javascript:alert(2)\">bad</a>\
             <a href=\"https://good.example\" style=\"color:red\">good</a>\
             <img src=x onerror=alert(3)>\
             <ul><li>one</li></ul><blockquote>quote</blockquote><b>dropped</b>",
        );
        for banned in [
            "<script",
            "alert(1)",
            "onclick",
            "javascript:",
            "style=",
            "onerror",
            "<b>",
        ] {
            assert!(!html.contains(banned), "{banned} in {html}");
        }
        for allowed in ["<p>", "<strong>", "<em>", "<ul>", "<li>", "<blockquote>"] {
            assert!(html.contains(allowed), "{allowed} missing in {html}");
        }
        assert!(
            html.contains("<a href=\"https://good.example\" rel=\"nofollow noopener noreferrer\">"),
            "{html}"
        );
    }

    /// Spec: §5.11.4 (10 000-character limit), issue #28
    #[test]
    fn oversized_remote_content_is_truncated_and_resanitized() {
        let input = format!("<p>{}</p>", "a".repeat(MAX_REMOTE_CONTENT + 500));
        let html = sanitize_remote_html(&input);
        assert!(html.chars().count() <= MAX_REMOTE_CONTENT + 7 + 30);
        assert!(!html.contains("<p><p>"), "no dangling tag: {html}");
        // At the boundary nothing is cut.
        let exact = format!("<p>{}</p>", "a".repeat(MAX_REMOTE_CONTENT - 7));
        assert_eq!(
            sanitize_remote_html(&exact).chars().count(),
            MAX_REMOTE_CONTENT
        );
    }

    /// Spec: §5.11.4 (names in `remote_actor` as plain text)
    #[test]
    fn remote_name_markup_is_stripped_to_plain_text() {
        assert_eq!(
            plain_text_from_remote("Alice <b>&amp; friends</b>"),
            "Alice & friends"
        );
        assert_eq!(
            plain_text_from_remote("<script>alert(1)</script>Bob"),
            "Bob"
        );
        assert_eq!(
            plain_text_from_remote("Carla \"C\" &amp; Co"),
            "Carla \"C\" & Co"
        );
    }
}
