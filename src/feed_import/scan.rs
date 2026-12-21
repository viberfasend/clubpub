//! Bounded safety pre-scan and namespace-aware extraction of item extensions.
//!
//! The scan runs before the parser crates: it rejects DOCTYPE (and with it
//! every custom entity), bounds nesting, attributes and namespace
//! declarations and detects the format. It also resolves every element
//! inside an item to namespace URI + local name, including `xmlns`
//! declarations on nested elements, which the parser crates do not expose.
//!
//! Spec: §5.15.2, AC-36

use super::model::{ExtensionValue, FeedFormat};
use super::{FeedError, FeedLimits};
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::{Namespace, ResolveResult};
use quick_xml::{NsReader, XmlVersion};
use std::collections::BTreeMap;

const ATOM_NS: &str = "http://www.w3.org/2005/Atom";
const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
pub(crate) const CONTENT_NS: &str = "http://purl.org/rss/1.0/modules/content/";
const SYNDICATION_NS: &str = "http://purl.org/rss/1.0/modules/syndication/";

const MAX_ATTRIBUTES: usize = 64;
const MAX_NAMESPACE_DECLARATIONS: usize = 1000;
const MAX_EXTENSIONS_PER_ITEM: usize = 200;

/// What the scan learned about one `item` / `entry`.
#[derive(Debug, Default)]
pub(crate) struct ScannedItem {
    pub extensions: Vec<ExtensionValue>,
    pub extension_bytes: usize,
    pub extensions_overflow: bool,
    /// A core text element holds unescaped child elements, which the parser
    /// crates would silently drop.
    pub markup_in_core: bool,
}

#[derive(Debug)]
pub(crate) struct Scan {
    pub format: FeedFormat,
    pub items: Vec<ScannedItem>,
    pub update_period: Option<String>,
    pub update_frequency: Option<String>,
}

struct Frame {
    /// Raw qualified name.
    name: Vec<u8>,
    namespace: Option<String>,
    local: String,
    text: String,
    /// Index into the current item's extensions.
    extension: Option<usize>,
    /// Descendants are inline markup, not extensions.
    opaque: bool,
    /// `type="xhtml"`: the atom crate keeps the child markup.
    xhtml: bool,
}

fn html_or(reason: &'static str, html: bool) -> FeedError {
    if html {
        FeedError::HtmlNotFeed
    } else {
        FeedError::ParseFailed(reason)
    }
}

/// Runs the pre-scan.
pub(crate) fn scan(bytes: &[u8], limits: &FeedLimits) -> Result<Scan, FeedError> {
    if bytes.len() > limits.max_bytes {
        return Err(FeedError::TooLarge);
    }
    let start = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let first = start.iter().find(|b| !b.is_ascii_whitespace());
    match first {
        Some(b'{' | b'[') => return Err(FeedError::UnsupportedFormat),
        None => return Err(FeedError::ParseFailed("empty document")),
        _ => {}
    }
    let lower: Vec<u8> = start
        .iter()
        .take(1024)
        .map(u8::to_ascii_lowercase)
        .collect();
    let looks_html = lower.windows(5).any(|w| w == b"<html")
        || lower.windows(14).any(|w| w == b"<!doctype html");

    let mut reader = NsReader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    let mut format = None;
    let mut closed_root = false;
    let mut declarations = 0usize;
    let mut scan = Scan {
        format: FeedFormat::Rss,
        items: Vec::new(),
        update_period: None,
        update_frequency: None,
    };
    let mut in_item = false;

    loop {
        buf.clear();
        let event = reader
            .read_event_into(&mut buf)
            .map_err(|_| html_or("malformed XML", looks_html))?;
        let (element, empty) = match event {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(_) => {
                close(&mut stack, &mut scan, &mut in_item, limits);
                closed_root |= stack.is_empty();
                continue;
            }
            Event::Text(t) => {
                let text = t.decode().map_err(|_| html_or("encoding", looks_html))?;
                push(&mut stack, &text);
                continue;
            }
            Event::CData(t) => {
                let text = reader
                    .decoder()
                    .decode(&t)
                    .map_err(|_| FeedError::ParseFailed("encoding"))?;
                push(&mut stack, &text);
                continue;
            }
            Event::GeneralRef(r) => {
                let name = r.decode().map_err(|_| FeedError::ParseFailed("encoding"))?;
                if let Some(s) = quick_xml::escape::resolve_predefined_entity(&name) {
                    push(&mut stack, s);
                } else if let Ok(Some(c)) = r.resolve_char_ref() {
                    push(&mut stack, c.encode_utf8(&mut [0; 4]));
                } else {
                    push(&mut stack, &format!("&{name};"));
                }
                continue;
            }
            Event::DocType(_) => return Err(html_or("DOCTYPE is not allowed", looks_html)),
            Event::Eof => break,
            _ => continue,
        };

        if closed_root {
            return Err(html_or("content after the root element", looks_html));
        }
        if stack.len() >= limits.max_depth {
            return Err(html_or("nesting too deep", looks_html));
        }
        let attributes = read_attributes(&reader, &element, &mut declarations)?;
        let (resolved, local) = reader.resolver().resolve_element(element.name());
        let namespace = match resolved {
            ResolveResult::Bound(Namespace(ns)) => Some(String::from_utf8_lossy(ns).into_owned()),
            _ => None,
        };
        let local = String::from_utf8_lossy(local.as_ref()).into_owned();
        let name = element.name().as_ref().to_vec();

        if stack.is_empty() {
            format = Some(root_format(
                &name,
                &local,
                namespace.as_deref(),
                &attributes,
            )?);
        }
        let is_item = match format {
            Some(FeedFormat::Rss) => {
                stack.len() == 2 && stack[1].name == b"channel" && name == b"item"
            }
            Some(FeedFormat::Atom) => stack.len() == 1 && name == b"entry",
            None => false,
        };
        if is_item {
            in_item = true;
            scan.items.push(ScannedItem::default());
        }

        let xhtml = attributes.get("type").is_some_and(|t| t == "xhtml");
        let parent_opaque = stack.last().is_some_and(|f| f.opaque);
        let mut extension = None;
        let mut opaque = parent_opaque;
        if in_item && !is_item {
            if let Some(item) = scan.items.last_mut() {
                if let Some(parent) = stack.last() {
                    if is_core_text(parent) {
                        // Atom allows markup only for `type="xhtml"`.
                        if !(parent.namespace.as_deref() == Some(ATOM_NS) && parent.xhtml) {
                            item.markup_in_core = true;
                        }
                        opaque = true;
                    }
                }
                if let (false, Some(ns)) = (opaque, &namespace) {
                    if item.extensions.len() >= MAX_EXTENSIONS_PER_ITEM {
                        item.extensions_overflow = true;
                    } else {
                        item.extension_bytes += attributes
                            .iter()
                            .map(|(k, v)| k.len() + v.len())
                            .sum::<usize>();
                        extension = Some(item.extensions.len());
                        item.extensions.push(ExtensionValue {
                            namespace: ns.clone(),
                            name: local.clone(),
                            value: None,
                            attributes,
                        });
                    }
                }
            }
        }

        stack.push(Frame {
            name,
            namespace,
            local,
            text: String::new(),
            extension,
            opaque,
            xhtml,
        });
        if empty {
            close(&mut stack, &mut scan, &mut in_item, limits);
            closed_root |= stack.is_empty();
        }
    }

    match format {
        Some(format) if closed_root => {
            scan.format = format;
            Ok(scan)
        }
        _ => Err(html_or("incomplete document", looks_html)),
    }
}

/// Text elements of RSS/Atom items whose child elements are not extensions.
fn is_core_text(frame: &Frame) -> bool {
    match frame.namespace.as_deref() {
        None => matches!(
            frame.name.as_slice(),
            b"title" | b"description" | b"link" | b"guid" | b"pubDate" | b"category"
        ),
        Some(ATOM_NS) => matches!(frame.local.as_str(), "title" | "summary" | "content"),
        Some(CONTENT_NS) => frame.local == "encoded",
        Some(_) => false,
    }
}

fn read_attributes(
    reader: &NsReader<&[u8]>,
    element: &BytesStart<'_>,
    declarations: &mut usize,
) -> Result<BTreeMap<String, String>, FeedError> {
    let mut out = BTreeMap::new();
    // Duplicate checking is quadratic; the count is bounded instead.
    for (count, attribute) in element.attributes().with_checks(false).enumerate() {
        if count >= MAX_ATTRIBUTES {
            return Err(FeedError::ParseFailed("too many attributes"));
        }
        let attribute = attribute.map_err(|_| FeedError::ParseFailed("malformed attribute"))?;
        let key = String::from_utf8_lossy(attribute.key.as_ref()).into_owned();
        if key == "xmlns" || key.starts_with("xmlns:") {
            *declarations += 1;
            if *declarations > MAX_NAMESPACE_DECLARATIONS {
                return Err(FeedError::ParseFailed("too many namespace declarations"));
            }
            continue;
        }
        let value = attribute
            .decoded_and_normalized_value(XmlVersion::Implicit1_0, reader.decoder())
            .map_err(|_| FeedError::ParseFailed("malformed attribute"))?;
        out.insert(key, value.into_owned());
    }
    Ok(out)
}

fn root_format(
    name: &[u8],
    local: &str,
    namespace: Option<&str>,
    attributes: &BTreeMap<String, String>,
) -> Result<FeedFormat, FeedError> {
    if local.eq_ignore_ascii_case("html") {
        return Err(FeedError::HtmlNotFeed);
    }
    if local == "RDF" && namespace == Some(RDF_NS) {
        return Err(FeedError::UnsupportedFormat);
    }
    let rss2 = attributes
        .get("version")
        .is_some_and(|v| v.trim().starts_with("2."));
    if name == b"rss" && rss2 {
        Ok(FeedFormat::Rss)
    } else if name == b"feed" && namespace == Some(ATOM_NS) {
        Ok(FeedFormat::Atom)
    } else {
        Err(FeedError::UnsupportedFormat)
    }
}

/// Appends to the innermost element; the total is bounded by the document
/// size limit.
fn push(stack: &mut [Frame], text: &str) {
    if let Some(frame) = stack.last_mut() {
        frame.text.push_str(text);
    }
}

/// Body elements are capped as item text by the adapter, not as extensions.
fn is_body(frame: &Frame) -> bool {
    match frame.namespace.as_deref() {
        Some(ATOM_NS) => matches!(frame.local.as_str(), "summary" | "content"),
        Some(CONTENT_NS) => frame.local == "encoded",
        _ => false,
    }
}

fn close(stack: &mut Vec<Frame>, scan: &mut Scan, in_item: &mut bool, limits: &FeedLimits) {
    let Some(frame) = stack.pop() else {
        return;
    };
    let value = frame.text.trim();
    let depth = stack.len();
    if *in_item {
        if let (Some(index), Some(item)) = (frame.extension, scan.items.last_mut()) {
            if !is_body(&frame) {
                item.extension_bytes += value.len();
            }
            if item.extension_bytes > limits.max_text_bytes {
                item.extensions_overflow = true;
            } else if let Some(ext) = item.extensions.get_mut(index) {
                ext.value = (!value.is_empty()).then(|| value.to_owned());
            }
        }
        let item_depth = match stack.first() {
            Some(root) if root.name == b"rss" => 2,
            _ => 1,
        };
        if depth == item_depth {
            *in_item = false;
        }
    } else if frame.namespace.as_deref() == Some(SYNDICATION_NS) && depth <= 2 {
        match frame.local.as_str() {
            "updatePeriod" => scan.update_period = Some(value.to_owned()),
            "updateFrequency" => scan.update_frequency = Some(value.to_owned()),
            _ => {}
        }
    }
}
