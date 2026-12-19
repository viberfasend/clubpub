# 0022 – Inbound RSS/Atom import with durable review and publication

- Status: Proposed
- Date: 2026-12-18
- Spec: §5.15, §5.3, §5.10, §5.11.3–§5.11.4, §5.12–§5.13
- Relates to: 0004, 0009, 0012, 0014, 0015, 0016, 0019
- Issue: [#68](https://github.com/viberfasend/clubpub/issues/68)

## Context

Club owners already publish news and events on their websites. Re-entering every
item in ClubPub is duplicative, but arbitrary RSS does not carry a reliable event
model. A fully automatic mixed-feed importer would eventually invent event dates,
classify announcements incorrectly, duplicate items or publish content the owner
did not intend to share.

The desired unattended behaviour therefore needs more than an XML parser:
per-source semantics, stable identity, change detection, durable scheduling,
idempotent publication and a way to handle incomplete items while nobody is
logged in. The backend must expose all of this through its JSON API; the separate
reference UI is only one client.

Research and a Rust 1.94 probe are recorded in
[../feed-import-research.md](../feed-import-research.md).

## Decision

1. **Normalize before domain logic.** An inbound adapter converts RSS 2.0 or
   Atom 1.0 into ClubPub-owned `NormalizedFeed`/`NormalizedItem` values. The API,
   reviewer and publisher depend only on those values and a versioned mapping,
   never on parser crate types or UI concepts.
2. **Use `rss` 2.1.2 and `atom_syndication` 0.12.10.** Promote `rss` from its
   current test-only use and add Atom as a direct dependency. Both preserve
   arbitrary namespaced extension trees, allowing explicit mappings such as
   `ev:startdate`. Resolve namespace URIs rather than prefixes. RSS 1.0/RDF and
   JSON Feed are rejected clearly in slice 1.
3. **Make setup a two-phase API workflow.** A club creates a `pending` source,
   previews the latest items into persistent drafts, classifies/corrects them,
   then activates the source with an explicit baseline policy. Dedicated feeds
   can default to event/note; mixed feeds use exact category mappings or review.
4. **Separate review from publication.** Unknown, conflicting, incomplete,
   weak-identity and AI-assisted drafts never auto-publish. `automatic` mode is an
   explicit per-source opt-in for deterministic, valid items only. Manual
   approval and publication use the same domain service as the worker.
5. **Poll durably and publish idempotently.** A SQLite-backed worker uses
   conditional GET, bounded exponential backoff, per-host concurrency and the
   existing DNS-pinned SSRF client rules. Source identity and content hashes
   survive restarts. Draft state, event/note mutation and delivery jobs commit
   in one transaction. Feed-window disappearance never deletes content.
6. **Support changes explicitly.** Material changes to unpublished drafts reset
   approval. Valid deterministic updates to published items may update through
   the existing coalescing lifecycle; all others wait for review. F-11 includes
   `Update{Note}` so imported announcements are not create-only. Kind changes
   and deletions require an explicit owner decision.
7. **Keep AI behind a provider port and a legal gate.** A hoster-configured
   provider may suggest kind/fields after per-club notice acceptance. Output is
   schema-validated untrusted data. Every AI-assisted draft remains in review in
   slice 1, including AI-supplied fields; no publication prose is generated.
   Raw prompts/responses and keys are not
   logged.

## Alternatives considered

- **`feed-rs` 3.1.0:** excellent normalized RSS 0.x/1.0/2.0, Atom and JSON Feed
  model, actively released and MSRV-compatible in the probe. Its public `Entry`
  has no generic extension map and unknown RSS elements are ignored, which loses
  the custom event fields this feature needs. Reconsider for additional formats
  with real fixtures.
- **`feedparser-rs`:** attractive limits and broad namespace support, but 0.8.0
  requires Rust 1.100 (ClubPub uses 1.94); 0.7.2 is younger and does not offer the
  required generic XML extension tree.
- **Hand-written `quick-xml` parser:** unnecessary XML/namespace/encoding and
  security maintenance.
- **Fully automatic AI classification:** privacy, cost, prompt-injection and
  correctness risks; deferred rather than hidden behind a confidence threshold.
- **General website scraping:** separate crawler, terms/robots and changing
  markup problems. The preview fetches only the submitted feed document.

## Consequences

- `Cargo.toml` gains production use for `rss` and a direct
  `atom_syndication` dependency; both are already locked. Licence/advisory checks
  and the reason for the dependency change must appear in the implementation PR.
  HTML-to-text may require one further reviewed dependency.
- New `feed_source`, `feed_item` and `feed_poll_job` tables and a feed worker are
  required. Existing event/note creation needs transactional variants so crash
  recovery cannot duplicate publications.
- Supporting imported announcement edits adds `Update{Note}` ahead of its former
  Phase 2 slot. Event and note APIs gain the minimum edit behaviour needed by the
  shared publisher.
- The reference UI needs a separate implementation for source setup, mapping,
  preview, review and health. No HTML, JavaScript, provider key or UI-specific
  route enters this backend repository.
- Deterministic import can ship without AI. AI remains disabled until operator,
  legal/DPO, processor/transfer and AI Act review is complete.
- Real pilot feeds remain a release gate: parser acceptance tests with synthetic
  XML cannot prove that a club's actual feed contains usable event data.
