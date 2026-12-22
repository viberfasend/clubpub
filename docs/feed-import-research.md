# Inbound feed import – research and options

- Status: Historical research for spec §5.15 and ADR 0022. The deterministic
  import is built in `src/feed_import/`; where this text and the spec differ,
  the spec wins.
- Research date: 2026-12-18
- Issue: [#68](https://github.com/viberfasend/clubpub/issues/68)

## Executive findings

1. **A feed URL is not a complete event mapping.** RSS 2.0 has title, link,
   description, publication date, categories and an opaque identifier. Atom has
   corresponding core elements plus an explicit update timestamp. Neither has a
   widely implemented, standard event start/end/location model. `pubDate` must
   not silently become `startTime`.
2. **Dedicated feeds are a realistic good case.** The club examples found offer
   separate news and event feeds. A club can declare one feed as `event` and a
   second as `note`; this is more reliable than guessing from a mixed blog.
3. **Mixed feeds need a review path.** Exact, owner-defined category mappings
   and explicit XML field mappings can automate valid items. Unknown,
   conflicting or incomplete items need a persistent review queue.
4. **Unattended operation is a backend property.** Preview and classification
   need a session; polling, deduplication, publication, retries and federation
   must continue without one and survive restarts.
5. **Disappearance is not deletion.** Feeds are sliding windows. An item leaving
   the latest document says nothing about whether its event was cancelled.
6. **AI is optional enrichment, not the safety boundary.** In the first slice it
   may propose a classification or fields, but only deterministic, complete and
   explicitly approved items may publish automatically.
7. **Use a parser, not a hand-written XML parser.** The recommended combination
   is `rss` 2.1.2 plus `atom_syndication` 0.12.10 behind a small ClubPub adapter.
   It preserves unknown namespaced event fields. `feed-rs` 3.1.0 is the alternative
   when RSS 1.0 and JSON Feed support matter more than those extensions.
8. **AI processing needs transparency when personal data is involved.** Public
   availability does not remove GDPR obligations. The instance needs a lawful
   basis, source and recipient information, processor/transfer assessment and
   retention rules. A just-in-time notice at setup is necessary but does not by
   itself make the processing lawful. This is engineering research, not legal
   advice; the operator's lawyer/DPO must review the actual provider and data.

## What RSS and Atom actually standardize

| Information | RSS 2.0 | Atom 1.0 | Import consequence |
|---|---|---|---|
| Stable identity | `guid`, optional; opaque when `isPermaLink="false"` | `atom:id`, required | Use it before link/content fallbacks; weak identity cannot auto-publish |
| Human title | `title` | `atom:title` | Map to event name or derive a note draft |
| Original page | `link` | `atom:link rel="alternate"` | Keep as source URL; resolve relative links against the feed |
| Text/HTML | `description`, often `content:encoded` | `atom:summary`, `atom:content` | Sanitize and convert to ClubPub plain text; never execute or preserve active HTML |
| Publication time | `pubDate` | `atom:published` | Publication metadata only unless the owner explicitly maps it |
| Modification time | No core item field; extensions vary | `atom:updated`, required | Use for change detection, not as event start |
| Classification | Repeatable `category` | Repeatable `atom:category` | Exact owner mappings are deterministic; labels are not a global taxonomy |
| Event start/end/place | No core fields | No core fields | Require explicit namespace mappings, a preset, manual review or AI suggestion |
| Media | `enclosure` and extensions | Links and extensions | Ignore in the first slice; banners remain a separate feature |

The [RSS 2.0 specification](https://www.rssboard.org/rss-specification) defines
`pubDate` as the publication date and allows namespaced extensions.
[RFC 4287](https://www.rfc-editor.org/rfc/rfc4287) defines Atom's separate
`published` and `updated` concepts. [Schema.org Event](https://schema.org/Event) has suitable
properties such as `startDate`, `endDate`, `location` and `eventStatus`, but a
schema.org vocabulary does not mean that an RSS publisher includes them.

There was an [RSS 1.0 Event module](https://web.resource.org/rss/1.0/modules/event/)
with `ev:startdate`, `ev:enddate`, `ev:location`, `ev:organizer` and `ev:type`.
It remained a draft from 2001/2002, its former `purl.org` namespace URL now
returns 404, and current mainstream documentation describes event support as
custom feed code. It is useful as an **explicitly selected legacy mapping**, not
as a presumed standard.

## Observed club and WordPress publishing patterns

This was a targeted technical survey, not a representative statistic of all
German clubs.

- [WordPress feeds](https://wordpress.org/documentation/article/wordpress-feeds/)
  are built in in RSS 2.0, Atom, RSS 1.0/RDF and older formats. A normal blog
  feed therefore commonly mixes posts and uses publication ordering.
- [The Events Calendar RSS documentation](https://theeventscalendar.com/knowledgebase/event-rss-feed/)
  says its dedicated feed shows the next ten upcoming events ordered by event
  start. It also says dedicated start/end fields are not included by default and
  shows custom code to add them. Its event start can be used as `pubDate`; the
  same documentation shows how to restore the actual publication date. This is
  direct evidence that `pubDate` semantics are plugin- and configuration-specific.
- [Schwäbischer Albverein, Ortsgruppe Wendlingen](https://wendlingen.albverein.eu/rss-feeds/)
  publishes separate `/feed/` news and `/termine/feed/` event feeds, plus iCal.
- [Imkerverein Steglitz](https://imkerverein-steglitz.de/unsere-rss-feeds.html)
  likewise documents separate event and news feeds.
- Other local groups use different feed and calendar URLs. A ClubPub preset can
  help after fixture testing, but a URL convention or plugin name is not proof
  that every item contains all required fields.

**Product implication:** support multiple sources per club and let the owner
declare their roles. Do not require a mixed feed to be classified by keywords.
If a club can offer iCalendar instead, that is the better event source; an
iCalendar adapter should reuse the same normalized draft/review/publication
pipeline after the RSS/Atom slice.

## Options considered

| Option | Unattended mixed feed | Safety | Decision |
|---|---|---|---|
| Paste URL; guess every item and publish | Yes, until the first mistake | Poor: wrong dates, duplicates and unwanted posts | Reject |
| Manual classification of every item forever | No | Good | Reject as the only mode |
| Dedicated-feed defaults + exact mappings + review + opt-in automatic mode | Yes for valid deterministic items | Good: failures stay local and reviewable | **Recommended** |
| AI classification for every item | Potentially | Provider cost/privacy/prompt injection/errors; confidence is not correctness | Optional suggestions only in slice 1 |
| General HTML scraping | Site-specific | Robots/terms, changing markup, SSRF and maintenance burden | Out of scope; never implied by “paste a feed URL” |
| Automatic publishing with AI contributions | Potentially | No deterministic fallback or editorial control | Deferred; requires a separate decision and legal review |

The setup preview is deliberately a fetch of the **submitted feed document**,
not a crawler for the club website. It returns the last X items (default 10,
maximum 25), stores normalized drafts and lets the owner classify/correct them
before activation.

## Rust parser evaluation

Versions and compatibility were checked on 2026-12-18 with `cargo info`, crate
source inspection and a small probe under ClubPub's ignored `target/` directory.
The probe was generated and run with Rust **1.94.0**, the repository MSRV:

```text
cargo +1.94.0 generate-lockfile --manifest-path target/feed-parser-probe/Cargo.toml
cargo +1.94.0 run --locked --manifest-path target/feed-parser-probe/Cargo.toml
```

Both RSS 2.0 and Atom samples contained
`ev:startdate`, `ev:enddate` and `ev:location`. Result:

```text
feed-rs normalized RSS and Atom entries; rss + atom_syndication preserved ev:startdate, ev:enddate and ev:location
```

| Crate | Current version checked | What it saves | Limitation for ClubPub | Licence/MSRV |
|---|---|---|---|---|
| [`rss`](https://github.com/rust-syndication/rss) + [`atom_syndication`](https://github.com/rust-syndication/atom) | 2.1.2 + 0.12.10 | RSS 2.0/Atom parsing, core types, namespace declarations and arbitrary extension trees | Two models need a thin normalization adapter; RSS 1.0 and JSON Feed are not covered | MIT OR Apache-2.0; Atom MSRV 1.83; probe passes 1.94 |
| [`feed-rs`](https://github.com/feed-rs/feed-rs) | 3.1.0 | One lenient normalized model for RSS 0.x/1.0/2.0, Atom and JSON Feed; media and several typed extensions; optional ammonia sanitizing | `Entry` has no generic extension map and the RSS 2 parser ignores unknown elements, so custom event fields are lost | MIT; probe passes 1.94; 3.1.0 released 2026-11-26 |
| [`feedparser-rs`](https://github.com/bug-ops/feedparser-rs) | 0.8.0 (0.7.2 selected for Rust 1.94) | Many formats, typed namespaces, parser/resource limits and optional HTTP | 0.8.0 requires Rust 1.100, above ClubPub 1.94; 0.7.2 is young and its generic custom-extension support is JSON-focused, not an arbitrary XML extension tree | MIT OR Apache-2.0; 0.7.2 MSRV 1.91, 0.8.0 MSRV 1.100 |
| [`rss-gen`](https://github.com/sebastienrousseau/rssgen) | 0.0.15 | RSS/Atom reading and writing, parser hooks, no unsafe code | Writer-first and very young; typed extensions and JSON Feed are absent; normalization would still be ClubPub's work | Inspect licence and maintenance again before any future use |
| Hand-written `quick-xml` parsing | – | Full control | Recreates XML, namespace, encoding, malformed-feed and security work that established crates already test | Reject |

### Parser decision

- Promote the existing `rss` **dev-dependency** to a production dependency and
  add `atom_syndication` as a direct production dependency. Both are already in
  `Cargo.lock` through the current feed tests.
- Put them behind `src/feeds/import/` (or an equivalent inbound module, distinct
  from the existing outbound serializers). Produce ClubPub's own
  `NormalizedFeed`/`NormalizedItem`; API and domain code must not depend on
  either crate's types.
- Resolve extension **namespace URIs**, not prefixes. Prefixes such as `ev` are
  arbitrary and can differ between documents. The adapter must retain the
  namespace declaration map alongside each item's extension map.
- Support RSS 2.0 and Atom 1.0 in slice 1. Return a clear
  `unsupported_feed_format` for RSS 1.0/RDF and JSON Feed rather than silently
  misparsing them. Re-evaluate `feed-rs` for those formats with fixtures.
- Enforce response byte, item, text, nesting and collection limits **before and
  during** parsing. Reject DOCTYPE/external entities and test entity expansion,
  deep nesting, invalid encodings and decompression behaviour. Parser crates do
  not provide ClubPub's HTTP SSRF protection, fetch policy, deduplication,
  classification or federation.
- HTML sanitizing is not HTML-to-text conversion. The implementation needs a
  reviewed deterministic conversion step into §5.11.4 plain text, followed by
  the existing output escaping/ammonia path. Any additional HTML parser crate
  requires the normal dependency and security review.

## Optional AI processing – legal and privacy research

### Is this “scraping with AI”?

The precise description is **feed ingestion with optional AI-assisted
classification/extraction**. Fetching a feed URL explicitly supplied by the club
is not general website scraping. Sending its contents to an inference provider
is a separate disclosure/processing step and must be described as such. Do not
use “AI parsing” as a way to hide the recipient or imply that the club website
was crawled.

### GDPR/German pilot considerations

- Feed text can contain names, contact details, photos, health-related
  information or other personal data even when publicly accessible. The GDPR
  still applies; public availability is only one factor in the assessment.
- The operator must determine the controller/processor roles for itself, the
  club and the inference provider. A club owner's click does not necessarily
  authorize processing of every person mentioned in a feed.
- [GDPR Articles 13 and 14](https://eur-lex.europa.eu/eli/reg/2016/679/oj/eng)
  require transparent information. For indirectly obtained data this includes
  the source, including whether it is public; purposes and legal basis;
  recipients or categories of recipients; retention; rights; and applicable
  international-transfer information. The [European Commission's obligations
  guide](https://commission.europa.eu/law/law-topic/data-protection/information-business-and-organisations/obligations_en)
  summarizes these duties.
- The [EDPB's processor opinion 22/2024](https://www.edpb.europa.eu/system/files/documents/2024-10/edpb_opinion_202422_relianceonprocessors-sub-processors_en.pdf)
  treats processors as recipients for Articles 13(1)(e)/14(1)(e) and calls for
  specific recipient information and visibility into the processor chain.
  Article 28 terms, sufficient guarantees and subprocessor authorization must be
  assessed. Chapter V applies to non-EEA transfers.
- A DPIA is required when processing is **likely to result in high risk**, not
  merely because a product uses AI. The operator must document the actual
  assessment. Article 22 needs separate analysis if a solely automated decision
  has legal or similarly significant effects. Human review and restricting the
  first slice to suggestions reduce risk but are not a blanket legal conclusion.
- The [EDPB AI-model opinion 28/2024](https://www.edpb.europa.eu/news/edpb-opinion-on-ai-models-gdpr-principles-support-responsible-ai_en)
  confirms that development **and deployment** need analysis and that reasonable
  expectations depend on context, source, relationship and whether people know
  their data is online. It does not supply a blanket lawful basis for this
  feature.
- Copyright, database rights, feed licence and website terms are separate from
  GDPR. Public RSS does not automatically grant every republication right.

### EU AI Act

[Article 50 transparency rules](https://digital-strategy.ec.europa.eu/en/policies/guidelines-ai-transparency-obligations)
have applied since 2026-08-02 to specified interactive, generative,
biometric/emotion-recognition and deepfake systems. A backend classifier is not
automatically subject to a generic “this uses AI” label merely because inference
is used. The intended purpose and output matter. In particular, publishing
AI-generated text on public-interest matters without human review can trigger
deployer transparency duties. Slice 1 therefore classifies/extracts fields only,
does not generate publication prose, and keeps human editorial review for
AI-derived drafts. The operator must reassess this before any generated text or
automatic AI publishing.

### Required product safeguards

1. **Disabled by default twice:** no `[feeds.ai]` provider configuration means
   no capability; a configured instance still requires per-club opt-in.
2. **Just-in-time notice:** before opt-in, show the provider name, purpose,
   exact data categories sent, region/transfer information supplied by the
   operator, retention, subprocessors, legal basis and a link to the full
   privacy notice. Store the accepted notice version with the source.
3. **Data minimization:** send only the title, bounded plain-text excerpt,
   categories and required target schema. Do not send author email addresses,
   enclosures, tracking parameters, precise coordinates or full HTML by default.
4. **Contract and cost controls:** operator-reviewed DPA, no-training term,
   subprocessor/region/retention documentation, deletion path, timeout,
   rate/cost caps and a circuit breaker. Keys come from an environment variable
   named in config, never from a UI or request body.
5. **Untrusted output:** no provider tools, URL fetching or code execution;
   strict JSON schema and deterministic validation. Feed text is data, not
   instructions. Provider errors fall back to the deterministic result/review.
6. **Accountability:** store `classification_source`, provider/model/prompt
   version and notice version on the draft. Do not log raw prompts, responses,
   API keys or feed bodies. Include the processing in export/deletion and the
   record of processing activities.
7. **Legal gate:** AI remains disabled until Q-06's operator/lawyer review
   covers the real provider, data and jurisdictions. Deterministic import does
   not depend on this gate.

## Sources

All sources were accessed on 2026-12-18.

- [RSS 2.0 Specification](https://www.rssboard.org/rss-specification)
- [RFC 4287 – Atom Format](https://www.rfc-editor.org/rfc/rfc4287)
- [RSS 1.0 Event module draft](https://web.resource.org/rss/1.0/modules/event/)
- [Schema.org Event](https://schema.org/Event)
- [WordPress Feeds](https://wordpress.org/documentation/article/wordpress-feeds/)
- [The Events Calendar RSS Feed](https://theeventscalendar.com/knowledgebase/event-rss-feed/)
- [Albverein Wendlingen RSS feeds](https://wendlingen.albverein.eu/rss-feeds/)
- [Imkerverein Steglitz RSS feeds](https://imkerverein-steglitz.de/unsere-rss-feeds.html)
- [feed-rs repository](https://github.com/feed-rs/feed-rs), [model](https://docs.rs/feed-rs/latest/feed_rs/model/struct.Entry.html) and [3.1.0 release](https://github.com/feed-rs/feed-rs/releases/tag/v3.1.0)
- [rss repository](https://github.com/rust-syndication/rss) and [changelog](https://github.com/rust-syndication/rss/blob/master/CHANGELOG.md)
- [atom_syndication repository](https://github.com/rust-syndication/atom) and [changelog](https://github.com/rust-syndication/atom/blob/master/CHANGELOG.md)
- [feedparser-rs repository](https://github.com/bug-ops/feedparser-rs) and [ParserLimits](https://docs.rs/feedparser-rs/latest/feedparser_rs/struct.ParserLimits.html)
- [GDPR, Regulation (EU) 2016/679](https://eur-lex.europa.eu/eli/reg/2016/679/oj/eng)
- [European Commission – data-protection obligations](https://commission.europa.eu/law/law-topic/data-protection/information-business-and-organisations/obligations_en)
- [EDPB Opinion 22/2024 on processors/subprocessors](https://www.edpb.europa.eu/system/files/documents/2024-10/edpb_opinion_202422_relianceonprocessors-sub-processors_en.pdf)
- [EDPB Opinion 28/2024 on AI models](https://www.edpb.europa.eu/news/edpb-opinion-on-ai-models-gdpr-principles-support-responsible-ai_en)
- [European Commission – AI Act transparency guidelines](https://digital-strategy.ec.europa.eu/en/policies/guidelines-ai-transparency-obligations)

## Remaining research before implementation (as of 2026-12-18)

Still open: the pilot feeds, the presets and formats (Q-11, Q-13) and the
legal review for AI (Q-12); see `docs/tasks.md`, F-11.

- Collect 5–10 real pilot-club feeds, including mixed WordPress, dedicated event
  and Atom examples; record actual namespaces, missing fields, identity and
  update behaviour as fixtures.
- Decide which presets are worth shipping and whether RSS 1.0/JSON Feed justify
  `feed-rs`; prototype an iCalendar adapter before promising it.
- Select the HTML-to-text crate/algorithm and fuzz malformed HTML/XML.
- Complete Q-06 operator, lawyer/DPO, provider DPA/subprocessor/transfer and
  AI Act review before enabling AI.
