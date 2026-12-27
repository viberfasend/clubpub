# ClubPub – Clubs in the Fediverse: Tech Stack and MVP Specification

Last updated: 2026-12-22 · Author: Andreas

> This document is the **single source of truth** for ClubPub.
> Code, tests and ADRs refer to its sections (`§5.5` etc.).
> Imported from the Claude Docs document "Vereine im Fediverse: Tech-Stack und
> MVP-Spezifikation"; from now on changes are made only here and recorded in §0.2.

Terminology: a *club* is any local association (German *Verein*, French
*association*, …). ClubPub is the **backend**: ActivityPub server, JSON API and
feeds. The web interface is a separate project (§5.10, ADR 0009).

**Region and language neutrality (§5.14, ADR 0017):** the core contains no
hard-coded country, region, language, time zone or law. These come from the
configuration and from bundled locales. The first deployment – the pilot,
§4.1 – runs in the Saarland, Germany, with German texts; examples in this
spec (`Vereine im Saarland`, `Europe/Berlin`, German date lines) show that
deployment's configuration, not built-in behaviour.

## 0. About this document

### 0.1 Markers

- **[Spec]** = W3C ActivityPub / Activity Streams 2.0 (normative).
- **[Conv]** = Mastodon or Mobilizon convention (not part of the W3C
  specification, but required for interoperability). Where the source was
  read, the convention names the software, e.g. [Conv: Mobilizon].
- **[FEP-xxxx]** = Fediverse Enhancement Proposal.

### 0.2 Change log

| Date       | Section | Change |
|------------|---------|--------|
| 2026-12-12 | all     | Imported from the Claude Docs document, sections numbered, acceptance criteria given IDs. |
| 2026-12-12 | §0.3    | Open questions added (Q-01 to Q-04). |
| 2026-12-12 | §2.2    | axum 0.7 (required by `activitypub_federation` 0.6.6); tile file is not embedded. |
| 2026-12-12 | §5.2    | Added `GET /healthz`, `/static/…`, `/tiles/saarland.pmtiles`; content negotiation specified per AP §3.2. |
| 2026-12-12 | §5.3    | Table and column names in English; new tables `instance` and `received_activity`; `actor` covers clubs and the relay; `delivery_job` stores the signing actor and the last error. |
| 2026-12-12 | §5.5    | HTTP Signatures and Digest marked as conventions. |
| 2026-12-12 | §5.7    | Configuration fields specified, `debug` for development. |
| 2026-12-13 | all     | Translated to English; markers [Konv] → [Conv]; acceptance criteria renamed AK-xx → AC-xx. |
| 2026-12-13 | §0.3    | Q-01 decided: RSVPs stay in Phase 2. |
| 2026-12-13 | §5.2, §5.3 | F-01 slice 1: WebFinger JRD shape and 404 cases, followers/following as `OrderedCollection` with `totalItems` only, NodeInfo 2.1 fields, RSA 2048 key pair on actor creation. |
| 2026-12-13 | all     | **Revision 2** after interoperability research (Mobilizon 5.3 and Mastodon source read, activitypub_federation 0.6.6 source read). Summary below. |
| 2026-12-13 | §2.2, §5.2, §5.10 | Web UI separated from the backend (ADR 0009): the backend serves AS2, a JSON API (`/api/v1`, OpenAPI) and feeds, no HTML; browsers get `303` to the web UI. The backend is also usable as a library crate. Embedded static files and the map move to the UI project (ADR 0006 partly superseded). |
| 2026-12-13 | §5.3    | Full column lists for all tables; new tables `session`, `token`, `object_reaction`, `inbox_queue`, `host_health`, `audit_log`, `pending_mail`; `actor.status` gains `rejected`, `deleted`; `event` gains `category`, `sequence`, counters. |
| 2026-12-13 | §5.4    | Corrected: Mastodon ignores `content` of an `Event` and shows `name`, `summary`, `url` – date and place go into `summary`. Event example with the Mobilizon field set and value mapping; enum values that Mobilizon would reject are forbidden. Group gains `url`, `following`, `discoverable`, `indexable`, `openness`, `attachment`. Corrected the claim that `Image` attachments break Mobilizon. |
| 2026-12-13 | §5.5    | Receive pipeline with order, status codes and time window; inbox routing rules; `Undo{Like/Announce}`, `Update{Note}`; relay discovery (FEP-2677) and `Announce` by URI with backfill – required for Mobilizon to list events publicly. |
| 2026-12-13 | §5.6    | Retry schedule, result classification, host health (Q-03), recipients, Update/Delete shapes, `410` after deletion. |
| 2026-12-13 | §5.7    | Subcommands, backup, logging, installation outline, new configuration sections. |
| 2026-12-13 | §5.8    | AC-07, AC-08, AC-10 sharpened; AC-11 to AC-29 added. |
| 2026-12-13 | §5.9–§5.13 | New: feeds and map data (Q-04 decided), categories, client API, registration and moderation, inbound limits and security, legal and privacy. |
| 2026-12-13 | §5.10.5, §5.10.6 | **Revision 3:** API resources and payloads (club, event, note, inbox item, account, report, admin views), input formats for local times and all-day events, JSON Merge Patch for `PATCH`, catalogue of error codes. |
| 2026-12-13 | §5.3, §5.7.2 | Configuration is the only source of instance settings; the `instance` row mirrors it at startup and guards against a changed `domain`. Text fields store the plain-text source; HTML is generated on output. `[instance]` gains `description` and `bbox`. |
| 2026-12-13 | §5.11.6 | Locations: no geocoding service; coordinates come from the club (map click or input) and must lie inside `bbox`; events fall back to the club location. |
| 2026-12-13 | §5.11.7 | Mails: list of triggers, recipients and German texts. |
| 2026-12-13 | §5.7.5 | Releases, upgrades with automatic pre-migration backup, restore procedure, backups contain private keys. |
| 2026-12-13 | §5.8.1, §0.3 | Interoperability test protocol; Q-08 approach decided (staging instance with public domain plus a manual protocol per release). AC-30 and AC-31 added. |
| 2026-12-13 | §5.13, §5.11.1 | Terms of use („Nutzungsregeln“): file from `[legal] terms_path`, versioned by hash, served by the API; minimum content listed. |
| 2026-12-13 | §5.10.1, §5.10.3, §5.12 | Search `q` semantics; data export `GET /api/v1/me/export`; synchronised server clock required. |
| 2026-12-13 | all | Review fixes (revision 3): suspension answers `403` instead of `410` (non-destructive); login lockout per email whether or not it exists; separate `terms_version`; unique `Update{Group}` ids; inbox items per club; base URL defined; email change storage; merge-patch media type; feed windows; state transitions with `409 invalid_state`; edit coalescing; location sources; retention and missing columns; JSON-LD terms; ordering of §5.11; M-12. |
| 2026-12-13 | §5.7.5 | Pre-migration backup named after the newest applied migration (the database stores no binary version). |
| 2026-12-13 | §5.2, §5.4.1, §5.7.2, §5.7.5 | Clarified after code review: suspended clubs answer `club_suspended`; Place `name` omitted without address; `domain` must be lowercase; `backups/` is mode `0700`. |
| 2026-12-13 | §4.1, §5.7.1, §0.3 | **Pilot milestone** before the full MVP: federation, events, announcements, feeds, map, minimal club API and reference UI; clubs and moderation via CLI; self-registration, mails, inbox view, reactions, reports and admin API follow in the MVP. New CLI commands `club …` and `domain-block …`; Q-10. |
| 2026-12-13 | §5.5.4, §5.6, §5.12 | After review of slice P1: inbound signatures verified by ClubPub itself; deliveries follow no redirects (`3xx` = failed), check the inbox URL against the SSRF rules before each attempt, and use the schedule when `Retry-After` is missing. |
| 2026-12-13 | §5.9.1, §5.9.3, §5.9.4 | Clarified after slice P4: `limit` above the maximum is clamped; `from` alone means 90 days; `upcoming_event_count` excludes cancelled events; source of `X-WR-CALDESC`. |
| 2026-12-13 | all, §5.14 | **Revision 4: region- and language-neutral core** (ADR 0017). Locales `en` and `de` bundled, selected by `[instance] language` (default `en`); neutral defaults (timezone `UTC`, no region, country, bounding box or postal-code rule); feed routes in English (`/map.geojson`, `/events.ics`, `/events.rss`); `[web]` defaults in English; `legal_form` `registered`/`unregistered`; self-declaration from a file; German law moved to §5.13.1 as an example jurisdiction. The Saarland pilot keeps German via configuration. |
| 2026-12-13 | §5.3, §5.4.3 | Postponed events keep `previous_start_time` and emit `previousStartTime` [FEP-8a8e]; the date line names the old date. |
| 2026-12-13 | §5.7.5 | Release process (ADR 0018): Conventional Commit PR titles, release PR and tag by release-plz, release notes from the tag's `CHANGELOG.md` section; tags no longer required to be signed (created by the release App); no crates.io publishing for now. |
| 2026-12-14 | §5.6 | Host health clarified for the implementation (AC-15): key = inbox host without port, row created on the first host failure, probe = oldest due job (claiming advances `next_probe_at`), unavailable hosts probed only while jobs exist, waiting jobs of degraded hosts failed after 3 days, recovery resets all columns and spreads waiting jobs over 10 minutes. |
| 2026-12-14 | §2.2 | MSRV declared (`rust-version = "1.94"`, set by sqlx 0.9) and checked in CI. |
| 2026-12-14 | §5.5.1 | Reactions (AC-16): own, not deleted objects only; duplicates ignored; `Undo` matched by activity id or by (object, actor, kind); reactions removed with the object (also on club purge). |
| 2026-12-15 | §5.14 | Local demo stack (`demo/`: Compose, Caddy, static demo UI) removed; the reference UI lives in its own repository (ADR 0009). The demo seed becomes `examples/demo_seed.rs`; the Saarland pilot values are referenced from `config.example.toml`. |
| 2026-12-15 | §4.1, §5.10.3, §5.10.5, §5.11.5 | Admin API built ahead of the MVP (issue #30) except `approve`/`reject` (#26), `reports`/`resolve` (#29) and `GET /admin/mail` (#27). Open points written down: `GET /admin/stats` returns `open_reports: 0` until #29; `DELETE /admin/clubs/{id}` has no body; the `status` values and sort order of `GET /admin/clubs`; paging and sort order of hosts and audit log; `DomainBlock.created_by` shows the account email; `AdminClub.flags`; audit `detail` values (`api`, `cli`); blocking an already blocked domain → `409`. |
| 2026-12-15 | §4.1 | Inbox items, the inbox API and content sanitizing are built ahead of the MVP (like host health and reactions before them): F-06 and F-10 rows updated, AC-05 and AC-25 and protocol steps 3 and 4 no longer deferred. |
| 2026-12-15 | §5.5.2 | Decided with issue #28: "live" for `inReplyTo` = own, not deleted event or note of an *active* club; clubs that are not `active` receive no items (discarded, no replay on unsuspend); `Public` spellings; `Update{Note}` replaces only the stored content, never the routing. |
| 2026-12-15 | §5.11.4 | Incoming remote Note content is limited to 10 000 characters of the sanitized HTML (truncated and sanitized again, the item is kept); remote actor names are stored as plain text with markup stripped. |
| 2026-12-15 | §5.10.5, §5.3 | `inbox_item.object_json` holds the remote Note reduced to `id`, `url?`, `content?` (sanitized), `inReplyTo?`; `object_url` is the Note's `url` (absolute http(s)) else absent; `author.url` is omitted (the `remote_actor` cache stores no `url`). Inbox items are part of the data export (§5.13.2). |
| 2026-12-15 | §4.1 | Pilot table updated: host health (AC-15) and reactions (AC-16), built ahead of the MVP, are part of the pilot; mails, password reset by mail and email change are built ahead of the MVP too (registration stays closed), `[smtp]` is honoured; AC-15, AC-16 and AC-31 (partly) removed from the deferred list. |
| 2026-12-15 | §5.3 | New table `mail_job` (durable mail queue, §5.11.7); `pending_mail` gains `kind` (`m01`–`m12`); new indexes `token(expires_at)`, `mail_job(status, next_attempt_at)` and `mail_job(kind, to_address, created_at)`. |
| 2026-12-15 | §5.11.7 | Mail sending made concrete and restart-safe: every mail is written to `mail_job` in the same transaction as the change that triggers it; a mail worker beside the delivery worker sends it; retries after 1, 5 and 24 minutes, then the failure is logged without the address and the mail is kept as `pending_mail`; `sent` jobs are purged after 24 h (M-12 throttle survives a restart). |
| 2026-12-15 | §5.13.2 | Retention of `mail_job` (`sent` 24 h) added; `pending_mail` row covers mails without SMTP and after failed sends. |
| 2026-12-15 | §5.10.5 | Clarified with the implementation: `POST /auth/verify-email` answers `409 invalid_state` when the new address was taken by another account between the change request and the verification. |
| 2026-12-16 | §4.1, §5.10.3, §5.11.1 | Registration, email verification and approval (`auth/register`, `admin/clubs/{id}/approve`, `…/reject`, M-02 to M-04, AC-19) built ahead of the MVP (#26). `[instance] registration_open` is no longer forced to `false` in the pilot: it drives NodeInfo `openRegistrations`, `GET /api/v1/instance` and `auth/register` alike; the pilot instance sets it to `false` until the reference UI has registration pages. The registration limit (3 per IP per hour, §5.11.2) uses the client IP of §5.12 (`X-Forwarded-For` from trusted proxies). |
| 2026-12-15 | §5.7.1 | Shutdown clarified after a bug (the 10 s HTTP limit ran from the start, so the server stopped 10 s after every start): both drain limits start at the signal and run in parallel; a server error without a signal stops the workers too and exits non-zero. |
| 2026-12-15 | §0.3, §2.2, §5.7.4 | Q-05 decided: the reference UI (`viberfasend/clubpub-web`) is an Astro server-rendered Node application, because §5.10.4 requires every function except the map to work without JavaScript. Caddy proxies non-backend paths to the UI server instead of serving files; `[limits] trusted_proxies` lists Caddy and the UI server; the UI sends `Origin = [web] base_url` on non-GET API calls and serves the PMTiles file. |
| 2026-12-18 | §5.11.1, §5.11.2 | Authentication hardening after review of #60/#63 (ADR 0020): registration checks ordered so no answer or timing depends on a registered email, data-dependent checks in one write transaction; approve/reject only from `pending` in the transaction; rejection clears the personal data on the actor row at once; login uses the §5.12 client IP; IPv6 limits per /64; limiter maps capped (fail closed); at most 4 concurrent Argon2 hashes; the rehash on login is now done; the common-password blocklist embeds the SecLists list. |
| 2026-12-18 | §5.11.2, §5.8 AC-20 | Minimum password length raised from 12 to 15 characters (NIST SP 800-63B-4, password as the only factor). Checked when a password is set (registration, change, reset, CLI); existing shorter passwords still log in. The embedded blocklist holds only entries of 15+ characters. |
| 2026-12-18 | §5.7.5 | Release image built in CI from the release binaries (no build on the server): tags `X.Y.Z`, `X.Y`, `latest` for the highest release, OCI labels, SBOM, provenance and attestations; releases only by admins: the release PR is opened with `GITHUB_TOKEN` (CI started on it by `workflow_dispatch`), the admin tags by hand, the publishing job waits in the environment `release` (ADR 0021; the release App of ADR 0018 is dropped). |
| 2026-12-18 | §4, §5.3, §5.7–§5.13, new §5.15 | **Proposed F-11 inbound RSS/Atom import** (#68, ADR 0022): versioned source mappings, persistent preview/review, deterministic opt-in automatic publishing, durable idempotent polling, explicit update/delete semantics, `Update{Note}`, and optional AI suggestions behind legal/privacy gates. Research and Rust 1.94 parser spike in `docs/feed-import-research.md`; AC-32 to AC-38 added ignored. |
| 2026-12-19 | §5.7.2 | `[smtp]` TLS mode made explicit after a bug: the transport used implicit TLS on every port, so the documented default port 587 (STARTTLS) never worked. Port 465 uses implicit TLS; every other port requires STARTTLS (no plain-text fallback). |
| 2026-12-19 | §5.7.5 | The release PR is no longer opened on every push to `main`: a maintainer starts the release automation by hand when a release is due (ADR 0023). A docs-only merge had opened a release PR with an empty changelog section. |
| 2026-12-19 | §5.7.1, §5.7.2, §5.11.7 | Email setup for hosters: `[smtp]` gains `security` (`starttls`/`tls`/`none`) and optional authentication (both `username`/`password` empty = no AUTH for a local relay); `security = "none"` only for a local relay (loopback/private IP, `localhost` or a single-label name). New CLI command `clubpub mail test <to>` sends a test mail directly via SMTP to verify the setup. New guide `docs/email.md` (provider examples, DNS records SPF/DKIM/DMARC, troubleshooting); `docs/install.md` gained an email setup step. |
| 2026-12-21 | §5.8, §5.15 | F-11 inbound feed import accepted (ADR 0022); deterministic import is being implemented in slices. AI suggestions (§5.15.8, AC-37) stay out until the Q-12 review is complete. |
| 2026-12-21 | §5.3, §5.15.2, §5.15.3 | Feed import clarified while building the adapter: classification source `unknown`, core-field and status mapping format, content of imported announcements, additional validation codes, reclassification after reconfiguring a source. |
| 2026-12-21 | §5.15.4 | Feed fetch clarified while building the fetcher: accepted/refused media types and `Content-Encoding`, streamed body cap, one hand-followed re-validated redirect, and the fetch error codes (`invalid_feed_url`, `feed_fetch_failed`, `feed_too_large`, `feed_parse_failed`) with their retryable cases. |
| 2026-12-21 | §5.15.4, §5.15.5 | Automatic publication pinned down while building the import/publisher: it runs only from a poll in the same transaction as the upsert (created item or update of a published item), so items pending at activation never publish by themselves; kind changes are refused with `invalid_state`, deleted objects set the item `ignored`/`object_deleted`, and disappeared event fields are cleared on update. |
| 2026-12-21 | §5.15.6, §5.10.3 | Feed API clarified while building it: with `[feeds] enabled = false` all feed routes answer `404 not_found` and the OpenAPI document omits them; `GET /api/v1/instance` reports `feeds: {enabled, max_sources_per_club}` without the `ai` part until §5.15.8; preview limit range and 10 s rate limit, activate `409` on an active source, and the `content_hash` stale check on item review. |
| 2026-12-21 | §5.15.6 | Manual poll clarified while building the worker: it answers `202` with the source, pulls an unclaimed pending job forward or creates one without disturbing a claimed job, and is limited to once per source per minute (`429` with `Retry-After`). |
| 2026-12-21 | §5.11.7, §5.13.2, §5.15.7 | Feed mails, retention and export pinned down while building them: `{feed_name}` is the host name of the feed URL only; M-13 fires when a source enters `error` or on its third consecutive failure, once per incident (`failure_notified_at`), M-14 on the first success after an M-13 (marker read and mail queued in the same transaction; owner reactivation clears the marker without a mail), M-15 as one digest per club per 7 days while pending items exist, checked after successful polls, never for suspended clubs; an origin mapping is removed only when its object tombstone is purged and the item was last seen more than 90 days ago, and a `deleted` source without items is removed; the export gains `feed_sources` and `feed_items` with the same JSON as §5.15.6, without cache validators. |
| 2026-12-22 | §4, §4.1, §5.3, §5.10.3, §5.10.5, §5.11.1, §5.11.7, §5.13.2, §5.15 | Documentation brought in line with the code, no change in behaviour: the reference UI has registration, password reset, admin club and feed pages; `approve`/`reject` are built; `GET /admin/mail` and the report routes are the only admin routes not built; F-11 is implemented except AI (AC-37); accepted terms are stored in `account.terms_version` (the text named `declaration_version`); `postal_code` follows `postal_code_pattern`. |
| 2026-12-22 | §5.8 AC-39, §5.10.3, §5.15.5, §5.15.6 | A club can pause its own feed source: `POST /api/v1/me/feed-sources/{id}/pause` turns an `active` source `paused` (else `409 invalid_state`), drops its poll job and stops a poll in flight from writing drafts or publishing; `activate` resumes (#86). |
| 2026-12-22 | §5.8, §5.10.1 | AC-17 pinned down: the OpenAPI document lists every routed `/api/v1` path and method. The public club, event and note routes were served but missing from it ([#85](https://github.com/viberfasend/clubpub/issues/85)); no change in route behaviour. |
| 2026-12-22 | §5.11.7 | M-01 wording fits both triggers (registration and email change): „Falls Sie das nicht angefordert haben" instead of „Wenn Sie sich nicht registriert haben"; no full stop directly after `{link}` (mail clients may include it in the link) (#89). |
| 2026-12-22 | §5.7.5 | Merging the release PR releases (ADR 0025): no hand-pushed tag. CI on `main` builds, the publishing job waits for an owner's approval in the environment `release` (branch `main` only) and creates the tag `vX.Y.Z` with the GitHub Release; creating `v*` tags is no longer restricted to admins. |
| 2026-12-22 | §4, §4.1, §5.3, §5.4.4, §5.5.2, §5.6, §5.8 AC-40, §5.9.5, §5.10.3, §5.10.5, §5.10.6, §5.11.3, §5.13.2 | Replying to inbox items built (F-06, was Phase 2): `POST /api/v1/me/inbox/{id}/reply` publishes a public `Note` with `inReplyTo` and a `Mention` of the author, delivered to the club followers **and** the author. Private items cannot be answered (`409 reply_not_allowed`), because every ClubPub note is public. Replies are listed in `GET /me/notes` and the outbox, but not in the public announcement list or RSS. |
| 2026-12-27 | §5.10.3, §5.10.5 | `GET /api/v1/admin/mail` built (#30): paged `PendingMail` list of `pending_mail`, newest first (`created_at` descending, then `id` descending). |

### 0.3 Open questions

- **Q-01 RSVPs in the MVP?** *Decided 2026-12-13:* No. RSVPs (`Join`,
  capacity limit, waiting list) remain Phase 2 as in §4. In the MVP,
  `joinMode: external` applies (§5.4).
- **Q-02 Trademark search** for "ClubPub" at DPMA and EUIPO is pending (§1).
- **Q-03 Deferring servers** with persistent failures. *Decided 2026-12-13:*
  host health per §5.6 (degraded after 5 consecutive host failures, unavailable
  after 7 days without success, recovery on any successful delivery or validly
  signed inbound request).
- **Q-04 Filter parameters.** *Decided 2026-12-13:* English query parameters
  `category`, `place`, `from`, `to`, `limit` for feeds and the API (§5.9.1).
  They are an API contract, like the JSON API (§5.10). Since revision 4,
  route names are English too (§5.14).
- **Q-05 Web UI stack.** *Decided 2026-12-15:* the reference UI
  (`viberfasend/clubpub-web`, its ADR 0001) is Astro with server-side
  rendering on Node. A static UI cannot list events or submit forms without
  JavaScript (§5.10.4; forms cannot send JSON, §5.10.2), so pages render on
  the server and call the API from there. JavaScript is used for the map and
  small enhancements.
- **Q-06 Operator of the reference instance.** Open. Who runs it (person or
  association) determines the Impressum data (§5.13). Legal texts need review
  by a lawyer.
- **Q-07 Category list.** The list in §5.9.6 is a proposal; check it with a
  few clubs of the pilot region before the first release.
- **Q-08 Interoperability test environment.** *Approach decided 2026-12-13:*
  automated tests with fake servers in CI, plus a manual protocol (§5.8.1) per
  release against a staging instance on a public domain, a real Mastodon
  (≥ 4.5) and a self-hosted Mobilizon (≥ 5.3). Still open: who provides the
  staging domain and the Mobilizon instance.
- **Q-09 Third-party UIs on other origins.** Phase 2: bearer tokens and CORS
  for the API (§5.10.2). In the MVP the API is same-origin only.
- **Q-10 Notices in the pilot.** In the pilot, content can be reported only by
  email to the operator (address in the Impressum and the terms of use). Check
  with a lawyer whether that meets the notice-and-action duty of hosting
  services (Art. 16 DSA) for a small pilot; the report form follows in the MVP.
- **Q-11 Pilot feed fixtures and presets.** Open. Collect 5–10 real club feeds
  and decide which mapping presets, if any, are reliable. Real fixtures are a
  release gate for F-11; no preset may infer event start from `pubDate`.
- **Q-12 AI provider and legal review.** Open and blocking only for
  `[feeds.ai] enabled = true`: operator/controller roles, lawful basis, provider
  DPA/subprocessors, international transfers, retention/deletion, DPIA/article
  22 assessment, copyright/feed terms and AI Act intended purpose need review
  under Q-06. Deterministic F-11 does not depend on this decision.
- **Q-13 Additional feed formats.** Open. RSS 1.0/RDF, JSON Feed and iCalendar
  need real-world fixtures and a parser decision (`feed-rs` is the candidate for
  the first two). They are not promised by F-11 slice 1.

## 1. Summary

The decision is **Rust**: a single binary based on axum and
`activitypub_federation` (Lemmy), with SQLite. ClubPub is a headless backend:
ActivityPub, a JSON API and feeds. The web interface is a separate project
that talks to the API, so anyone can run the backend with their own UI
(ADR 0009). The protocol part (signatures, WebFinger, inbox) comes
ready-made, and the compiler catches many errors when processing foreign
Fediverse data.

Performance was not the deciding factor. With a few thousand clubs the load is
small. Go would have been equally viable; Rust fits the existing experience
better and comes with the more complete ActivityPub library.

**Name:** The software is called **ClubPub** ("Pub" for ActivityPub and the
club's local pub). A trademark search at DPMA and EUIPO is still pending.

## 2. Stack

### 2.1 Stack comparison

| Criterion | Go | Rust | Elixir | TypeScript |
|---|---|---|---|---|
| ActivityPub library | superseriousbusiness/activity (go-fed fork maintained by GoToSocial, last commit Jan 2026); GoActivityPub (NLnet-funded since Oct 2025) | `activitypub_federation` 0.6.6 by Lemmy: signatures, WebFinger, inbox, delivery queue with retries, for axum and actix | None standalone; code lives inside Mobilizon and Akkoma | Fedify: the most complete framework |
| HTTP Signatures | superseriousbusiness/httpsig (draft-cavage) | Included in the library | Inside each project | Included in Fedify |
| Reference project | GoToSocial (SQLite or Postgres, 250–350 MiB RAM) | Lemmy | Mobilizon, Akkoma | Hollo, Ghost |
| Delivery | One static binary, even without a C compiler using pure-Go SQLite | One binary, long compile times | Erlang release, runtime required | Node, Deno or Bun plus dependencies |
| Onboarding and third-party contributions | Easy to learn, many developers | Steep learning curve | Small community | Very easy |
| Fits the requirements | Yes | Yes, but more effort | Partly | No (Node excluded) |

**Decision:** Rust (2026-12-12), because the experience exists and
`activitypub_federation` provides the protocol part ready-made. Go remains in
the comparison as rationale.

### 2.2 Rust stack

- **Web:** axum 0.7 with `activitypub_federation` 0.6.x for signatures,
  WebFinger and inbox processing. The library depends on axum 0.7; moving to
  axum 0.8 only with a stable library version that supports it. Library
  licence: AGPL-3.0, checked in ADR 0003. What the library covers and what
  ClubPub adds is listed in §5.5.4.
- **Objects:** Own serde structs for Group, Application (relay), Event
  (FEP-8a8e plus Mobilizon fields) and Note; parse leniently on receipt
  (`#[serde(default)]`, ignore unknown fields).
- **Delivery:** The library's queue keeps jobs in memory. ClubPub uses an own
  table `delivery_job` (§5.3) and sends via `SendActivityTask`, so nothing is
  lost on restart (ADR 0004).
- **Database:** SQLite in WAL mode via sqlx, Postgres optional later.
- **API:** JSON under `/api/v1`, described by an OpenAPI 3.1 document that is
  generated from the code and served at `/api/v1/openapi.json` (§5.10).
- **Packaging:** library crate `clubpub` plus the binary. `clubpub::build`
  returns the router and federation configuration, so the backend can be
  embedded or run as is (ADR 0009).
- **Web UI:** separate repository and deployment (ADR 0009, Q-05). The
  reference UI is a Node server (Astro, server-side rendering) that the
  reverse proxy forwards all non-backend paths to. It calls the API
  server-side, uses MapLibre GL JS for the map and serves a self-hosted
  PMTiles file covering only the instance region (pilot: Saarland). The
  backend serves none of it.
- **Delivery format:** one static binary (musl). No embedded static files.
- **Minimum supported Rust version (MSRV):** declared as `rust-version` in
  `Cargo.toml` (currently 1.94, set by sqlx 0.9) and checked in CI by
  `cargo check --locked --all-targets` with exactly that toolchain. It is
  raised only when a dependency or a needed language feature requires it;
  releases are built with the current stable toolchain.

## 3. Performance

Load does not come from page views but from distribution to other servers and
from signatures. Both are easily manageable at this size.

- **Distribution:** An event of a club with 500 followers on 100 servers means
  about 100 signed POST requests thanks to `sharedInbox`, not 500. With a few
  thousand clubs and a few events per week, that is a few requests per minute.
- **Signatures:** One RSA signature per outgoing request; per incoming request
  one verification plus a cached fetch of the remote key. That takes milliseconds.
- **Real bottlenecks:** slow or dead remote servers. Hence asynchronous delivery
  with timeouts, exponential backoff, host health and giving up after about
  3 days (§5.6).
- **SQLite:** A single writer is enough as long as writes are short. WAL mode
  allows concurrent reads.

The figures are estimates, not measurements. A load test belongs in the pilot.

## 4. MVP and later features

| Feature | MVP | Phase 2 | Phase 3 |
|---|---|---|---|
| F-01 Club as Group actor, followable from Mastodon and Mobilizon | Yes | | |
| F-02 Events (Event per FEP-8a8e, Mobilizon-compatible) | Yes | | |
| F-03 Announcements (Note) | Yes | | |
| F-04 Map and list with filters (category, place, date) – data via `/map.geojson` and the API | Yes | | |
| F-05 iCal and RSS feed per club and global | Yes | | |
| F-06 Inbox for mentions and replies | Yes | | |
| F-07 Club registration with self-declaration, approval by admin | Yes | | |
| F-08 Moderation: report, suspend, block servers | Yes | | |
| F-09 Relay actor for Mobilizon instances | Yes | | |
| F-10 JSON API with OpenAPI for any web UI (same origin) | Yes | | |
| F-11 RSS/Atom import with preview, review and durable publishing (§5.15) | | Yes, deterministic; AI suggestions after Q-12 | Automatic AI publishing and additional formats |
| Replying to public inbox items from the club account (§5.5.2) | | Yes, built with F-06 | |
| Editing announcements (`Update{Note}`) | | Yes, built with F-11 | |
| Event banners (`Image`/`Document` attachment) after interop tests | | Yes | |
| API for UIs on other origins (bearer tokens, CORS) | | Yes | |
| RSVP via Join, capacity limit, waiting list (TentativeAccept) | | Yes | |
| RSVP from Mastodon via poll, web form without account | | Yes | |
| Postcode verification, check mark on the map | | Yes | |
| Foreign clubs (Mobilizon groups) on the map | | Yes | |
| Email reminders | | Yes | |
| Multiple board members per club with roles | | Yes | |
| TOTP for the admin account | | Yes | |
| Own domain per club | | | Yes |
| Account migration (Move), export | | | Yes |
| Postgres as an option, multiple regions | | | Yes |
| RFC 9421 signatures | | | Yes, once Mastodon uses them for outgoing requests |

### 4.1 Pilot milestone

Before the full MVP, a **pilot** runs with a few real clubs (about 3–10) on one
instance. It proves the core value – clubs are followable from Mastodon and
Mobilizon, their events federate and appear on the map and in calendars –
with less code. Everything in the pilot is built exactly as specified in §5;
the pilot leaves parts out, it does not change behaviour.

| Area | In the pilot | Deferred to the MVP |
|---|---|---|
| F-01 Group actor | complete: discovery, receive pipeline, follow/unfollow, remote actor updates and deletes (§5.2, §5.4.1, §5.5.4) | – |
| Delivery | §5.6 complete; host health (Q-03, AC-15) was built ahead of the MVP | – |
| F-02 Events, F-09 relay | complete (§5.4.3, §5.5.3, §5.6, §5.11.3) | – |
| F-03 Announcements | create and delete; editing (`Update{Note}`) built with F-11 | – |
| F-04, F-05 Map data and feeds | complete (§5.9) | – |
| F-06 Inbox | complete: incoming `Create{Note}` is routed to inbox items (§5.5.2, AC-05) and `Like`/`Announce`/`Undo` are counted (§5.5.1, AC-16); replying to public items (§5.5.2, AC-40), built ahead of Phase 2 | – |
| F-07 Accounts | clubs created by the admin with `clubpub club create` (status `active`); login, logout, sessions, CSRF, password change (§5.10.2, §5.11.2); password reset by mail and email change, built ahead of the MVP like AC-15/AC-16, including mail delivery (§5.11.7) and the mails it triggers (M-01, M-05 to M-10, M-12); self-registration, email verification of registrations and the approval flow (§5.11.1, M-02 to M-04, AC-19), also built ahead of the MVP ([#26](https://github.com/viberfasend/clubpub/issues/26)) | – |
| F-08 Moderation | CLI: `club suspend`, `club unsuspend`, `club delete`, `domain-block add/remove`; behaviour as in §5.11.5 including `Delete{Group}`; audit log entries for these commands; the mails of §5.11.7 (M-05, M-06, M-10) go out with these actions | report form, incoming `Flag` (answered `202` and discarded), admin API for reports and mail (§5.10.3: `reports`, `resolve`, `GET /admin/mail`; the other admin endpoints, including `approve`/`reject`, are built ahead of the MVP, issues #30 and #26), M-11 |
| F-10 API | OpenAPI; public endpoints except `POST /reports`; `auth/register` (ahead of the MVP, #26), `auth/login`, `auth/logout`, `auth/me`, `auth/password/forgot`, `auth/password/reset`, `auth/verify-email`, `PUT /me/email`; club endpoints for profile, events, announcements, password, inbox; data export; admin endpoints for clubs (including `approve`/`reject`, #26), domain blocks, hosts and audit log (issue #30, ahead of the MVP) | admin endpoints for reports and mail |
| Security and operations | §5.12 complete (SSRF, rate limits, clock); subcommands, backup, `[legal]`, terms of use, retention jobs, install guide, container image, startup order (§5.7) | – |
| Reference UI | map and list, club page, event page, announcement page, login, club area (profile with map picker, events, announcements, password), `/impressum`, `/datenschutz`, `/nutzungsregeln`; registration, password reset, admin pages for clubs and the feed pages (§5.15), built ahead of the MVP | inbox view, report form, admin pages for reports and mail |

**Configuration in the pilot:** `[smtp]` is honoured (without it, mails are
stored as `pending_mail`, §5.11.1) and `[instance] registration_open` is
honoured like everywhere else: it drives NodeInfo `openRegistrations`,
`registration_open` in `GET /api/v1/instance` and whether `auth/register`
answers (`403 registration_closed` when `false`, §5.11.1). The reference UI
has registration pages; the pilot starts with `registration_open = false`
(clubs are created by the admin), and the operator decides when to open it.

**Pilot acceptance:** AC-01 to AC-04, AC-06 to AC-14, AC-17, AC-18, AC-20 (login
part: Argon2id, uniform failures, lockout), AC-21 to AC-25, AC-26, AC-27 (via
CLI), AC-28 (via CLI and via the admin API, without the report part), AC-30,
AC-31 (partly – the report trigger follows in the MVP), and
the interoperability protocol §5.8.1 steps 1 to 10. Host health (AC-15),
reactions (AC-16), inbox items (AC-05), content sanitizing (AC-25) and the
mail part of AC-31 were deferred to the MVP and are built ahead of it, as is
registration with approval (AC-19). Deferred: AC-29 (reports).

**Pilot exit:** the interoperability protocol passes on the staging instance,
at least three clubs have published events for four weeks, and there is no
open issue of severity "data loss" or "security". Then the MVP completes the
deferred parts.

## 5. MVP specification

The MVP is a single server for one region. Clubs publish events and
announcements that appear on a map and are federated into the Fediverse.

### 5.1 Roles

- **Instance admin:** approves clubs, moderates, blocks servers. Created with
  `clubpub admin create` (§5.7); not an actor.
- **Club account:** one login per club (email plus password, Argon2id, §5.11).
  People are not actors.
- **Visitor:** sees map, clubs and events without an account; can report content.
- **Fediverse user:** follows, mentions, replies, likes and boosts from
  Mastodon, Mobilizon etc.
- **Web UI:** any client of the API (§5.10); the reference UI is one of them.

### 5.2 URL scheme

All paths below are served by the backend. Every other path on the domain
belongs to the web UI; the reverse proxy routes accordingly (§5.7.4).

**Protocol and discovery**

| Path | Purpose |
|---|---|
| `GET /healthz` | Health check: `200 OK`, body `ok`, checks the database connection |
| `GET /.well-known/webfinger` | Resolve `acct:slug@domain` to the actor's ap_id, RFC 7033 [Conv]. JRD (`application/jrd+json`) with `subject` and links: `self` (`type` exactly `application/activity+json`) and `http://webfinger.net/rel/profile-page` (web UI URL). The relay resolves as `acct:relay@domain`. 404 for unknown, pending, suspended, rejected or deleted actors and foreign domains; 400 for a malformed `resource` |
| `GET /.well-known/nodeinfo` | Links document, `Content-Type: application/json` [Conv: Mobilizon rejects other types]: link to `/nodeinfo/2.1` and `{"rel": "https://www.w3.org/ns/activitystreams#Application", "href": "{base_url}/relay"}` [FEP-2677] |
| `GET /nodeinfo/2.1` | Software name `clubpub`, version of the binary, `protocols: ["activitypub"]`, `openRegistrations` = registration enabled (§5.11), `usage.users.total` = number of active clubs |
| `GET /v/{slug}` | Club actor (`Group`) |
| `POST /v/{slug}/inbox` | Club inbox [Spec] |
| `GET /v/{slug}/outbox` | Outbox, paged (§5.4.5) [Spec] |
| `GET /v/{slug}/followers`, `/following` | `OrderedCollection` with `@context`, `type`, `id`, `totalItems` only, no `first` – privacy; Mastodon shows the count and hides the list [Conv]. `following` is always 0 |
| `POST /inbox` | Shared inbox [Spec 7.1.3] |
| `GET /relay`, `POST /relay/inbox`, `GET /relay/outbox`, `GET /relay/followers` | Relay actor (`Application`) for Mobilizon instances [Conv] |
| `GET /relay/announces/{uuid}` | The relay's `Announce` of an event (§5.5.3) |
| `GET /e/{uuid}`, `GET /n/{uuid}` | Event or announcement object |

**Feeds** (§5.9)

| Path | Purpose |
|---|---|
| `GET /map.geojson` | Clubs and upcoming events for the map |
| `GET /events.ics`, `GET /v/{slug}.ics` | iCal feeds, global and per club |
| `GET /events.rss`, `GET /v/{slug}.rss` | RSS feeds, global and per club |

**API** (§5.10): `GET|POST|PATCH|PUT|DELETE /api/v1/…`, OpenAPI at
`GET /api/v1/openapi.json`.

**Content negotiation [Spec 3.2]** for `/v/{slug}`, `/e/{uuid}`, `/n/{uuid}`
and `/relay`:

- If the `Accept` header contains
  `application/ld+json; profile="https://www.w3.org/ns/activitystreams"` or
  `application/activity+json`, the AS2 object is served with
  `Content-Type: application/activity+json`.
- Otherwise the backend answers `303 See Other` with `Location` = the web UI
  URL of the object (§5.7.2 `[web]`). The backend serves no HTML.
- Status rules for both variants. They apply to every route under
  `/v/{slug}` (actor, inbox `POST`, outbox, followers, following, feeds) and
  to `/e/{uuid}`, `/n/{uuid}` and `/relay/announces/{uuid}`:

| State | AS2 / protocol routes | Browser | Feeds |
|---|---|---|---|
| active club, live object | `200` (inbox `202`) | `303` | `200` |
| unknown, pending or rejected club; unknown object | `404` | `404` | `404` |
| suspended club and its objects | `403` with the JSON error `club_suspended` (§5.10.6), no AS2 body | `303` (the UI shows a notice) | `404` |
| deleted club, deleted event or note (and its relay `Announce`) | `410` with `Tombstone` (`formerType`, `deleted`); inbox `410` | `303` | `404` |

`410` after deletion is required: Mobilizon re-fetches a deleted object and
deletes its copy only on `410` or `404` [Conv: Mobilizon]. A suspension must
not trigger that, so suspended objects answer `403`: remote servers keep
their copies and the suspension stays reversible (§5.11.5).

### 5.3 Data model (SQLite)

Conventions: table and column names are English. Timestamps are RFC 3339 text
in UTC. Booleans are `INTEGER` 0/1 with a `CHECK`. `PRAGMA foreign_keys=ON`;
foreign keys cascade on delete unless stated. Exceptions with `ON DELETE SET
NULL`, so history survives account deletion: `audit_log.account_id`,
`report.resolved_by`, `report.reporter` (account ids), `domain_block.created_by`. In
the last column, "1" is the first migration and "new" a later one (`migrations/`); only `report` does
not exist yet (§5.11.5).

| Table | Columns | Migration |
|---|---|---|
| `instance` | id (always 1), domain, name, description, default_timezone (from `[instance] timezone`), created_at – mirror of `[instance]`, see below | 1 (+ column new) |
| `actor` | id, kind (`group` = club, `relay`), slug (immutable), ap_id, name, summary, category (§5.9.6 slug), legal_form (`registered`, `unregistered`), register_nr, register_court, website, street, postal_code, locality, lat, lon, osm_ref, status (`pending`, `active`, `suspended`, `rejected`, `deleted`), status_reason, approved_at, discoverable (default 1), private_key_pem (NULL after deletion is delivered), public_key_pem, created_at, updated_at | 1 (+ columns new) |
| `event` | uuid, actor_id, name, content, category (NULL = club's), start_time, end_time, previous_start_time, federate_after, timezone, all_day, status (`scheduled`, `cancelled`, `postponed`), location_name, street, postal_code, locality, lat, lon, sequence (default 0), likes_count, announces_count, published, updated, deleted; `CHECK (end_time IS NULL OR end_time >= start_time)` | 1 (+ columns new) |
| `note` | uuid, actor_id, content, published, updated, deleted, sequence (default 0), federate_after, likes_count, announces_count; only for replies to inbox items (§5.5.2): in_reply_to (remote object id), reply_to_actor_id (its author, a `remote_actor` id), reply_to_handle (`@user@host`) | new (+ columns with F-11 and replies) |
| `follower` | id, local_actor_id (club or relay), remote_actor_id (URI), inbox, shared_inbox, follow_activity_id, created_at; unique (local_actor_id, remote_actor_id) | 1 (+ columns new) |
| `delivery_job` | id, actor_id (signing actor), activity_id, inbox_url, host (lowercased host of `inbox_url`), payload, attempts, next_attempt_at, status (`pending`, `done`, `failed`), last_error, created_at | 1 (+ columns new) |
| `host_health` | domain (PK), consecutive_failures, probe_count, first_failure_at, last_success_at, next_probe_at, unavailable_since | new |
| `remote_actor` | id (URI, PK), kind, preferred_username, name, inbox, shared_inbox, public_key_id, public_key_pem, fetched_at, last_used_at | new |
| `received_activity` | activity_id (PK), received_at – duplicate detection, kept 7 days | new |
| `inbox_queue` | id, activity_json, target_actor_id (NULL = shared inbox), received_at, attempts, next_attempt_at, status (`pending`, `done`, `failed`), last_error – kept 7 days | new |
| `inbox_item` | id, activity_id, object_id, actor_id (club); unique (activity_id, actor_id), kind (`mention`, `reply`), remote_actor_id, object_json (the remote Note reduced to `id`, `url?`, `content?` sanitized per §5.11.4, `inReplyTo?`), private, received_at, read | new |
| `object_reaction` | object_uri, remote_actor_id, kind (`like`, `announce`), activity_id, created_at; PK (object_uri, remote_actor_id, kind). The `*_count` columns are denormalised from it, so `Undo` and duplicates stay correct | new |
| `account` | id, actor_id (unique; NULL for admins), email (unique, lowercase), pw_hash (Argon2id PHC string), is_admin, email_verified_at, declaration (verbatim text), declaration_version, terms_version, declared_at, created_at, last_login_at | new |
| `session` | id_hash (PK, SHA-256 of the cookie value), account_id, created_at, last_seen_at, expires_at | new |
| `token` | hash (PK), account_id, purpose (`verify_email`, `change_email`, `reset_password`), new_email (only for `change_email`), expires_at, used_at | new |
| `mail_job` | id, kind (`m01`–`m15`), to_address, subject, body, attempts, next_attempt_at, status (`pending`, `sent`), last_error, created_at – durable mail queue (§5.11.7); `sent` rows are purged after 24 h | new |
| `pending_mail` | id, kind (`m01`–`m15`), to_address, subject, body, created_at – without SMTP (§5.11.1) or after failed sends (§5.11.7), purged after 7 days | new |
| `feed_source` | id (UUID), actor_id, url, url_hash, status (`pending`, `active`, `paused`, `error`, `deleted`), default_kind (`event`, `note`, `review`), publish_policy (`review`, `automatic`), mapping_json, mapping_version, poll_interval_seconds, ai_assistance, ai_notice_version (NULL), terms_version, etag, last_modified, last_polled_at, last_success_at, next_poll_at, consecutive_failures, last_error_code, last_error_at, failure_notified_at, review_notified_at, created_at, updated_at – §5.15 | new |
| `feed_item` | id (UUID), source_id, actor_id, external_id, identity_key, identity_strong, source_url, title, content_text, content_hash, source_published_at, source_updated_at, categories_json, payload_json (normalized event/note draft), suggested_kind (`event`, `note`, `unknown`), classification_source (`manual`, `rule`, `default`, `structured`, `ai`, `unknown`), ai_metadata_json (NULL), reviewed_kind (NULL/`event`/`note`), status (`pending`, `approved`, `ignored`, `published`, `failed`), validation_json, object_type (NULL/`event`/`note`), object_uuid (NULL), ignore_reason (NULL), first_seen_at, last_seen_at, created_at, updated_at – §5.15; unique (source_id, external_id), strong (actor_id, identity_key) unique across sources | new |
| `feed_poll_job` | id, source_id, attempts, next_attempt_at, claimed_until, status (`pending`, `done`, `failed`), last_error, created_at – durable feed poll queue (§5.15.4) | new |
| `report` | id, source (`visitor`, `club`, `federation`), reporter (remote actor URI or account id, NULL for visitors), contact_email, target_type (`club`, `event`, `note`, `remote_object`), target_ref, reason (`spam`, `illegal`, `not_a_club`, `other`), comment, activity_id (unique, NULL), status (`open`, `resolved`, `dismissed`), resolution, created_at, notified_at, resolved_at, resolved_by | new |
| `domain_block` | domain (PK), reason (internal), public_note, created_at, created_by | new |
| `audit_log` | id, at, account_id, action, target, detail – append-only, kept 1 year | new |

**Slugs** (club `actor.slug`): 3–40 characters of `[a-z0-9-]`, starting with a
letter, no trailing or double hyphen; unique; immutable. Reserved and refused
at registration: `relay admin api inbox outbox static tiles healthz nodeinfo
well-known map events clubs notes login logout register e n v`, plus the
first path segment of every `[web]` template (e.g. `verein`, `termin`,
`anmelden` in the pilot), so a slug never collides with a UI route. A rejected slug is
released 30 days after rejection; the slug of a deleted club is never reused
(the row stays with status `deleted`).

**Keys:** when an actor is created, an RSA 2048 key pair in PEM format (PKCS#8
private key, SPKI public key) is generated and stored; it is used for HTTP
Signatures (§5.5) [Conv]. `{base_url}` in this spec is `https://{domain}`
(`http://` when `debug`), without path or trailing slash; all AS2 ids are
built from it. The `ap_id` of a club is `{base_url}/v/{slug}`, of the relay
`{base_url}/relay`. The relay row is created by migration or on first
start.

**Instance row:** the configuration (§5.7.2) is the only source of instance
settings. At startup the backend writes `name`, `description` and
`default_timezone` from `[instance]` into the row (creating it on first start
with `domain` and `created_at`). If `domain` differs from the stored one, the
backend refuses to start: every actor id contains the domain, and a change
would orphan all followers. Changing the domain is out of scope (Phase 3, Move).

**Text fields** (`actor.summary`, `event.content`, `note.content`) store the
plain-text source as entered (§5.11.4). HTML for AS2, feeds and the API is
generated from it on output, deterministically, so editing returns the
original text.

**All-day events and time zones:** times are stored in UTC. For all-day
events, `start_time` is local midnight of the first day and `end_time` local
midnight after the last day (exclusive), both in `timezone` converted to UTC.

**Indexes:** `event(actor_id, start_time) WHERE deleted IS NULL`,
`event(start_time) WHERE deleted IS NULL`, `actor(kind, status, category)`,
`note(actor_id, published) WHERE deleted IS NULL`,
`note(federate_after) WHERE deleted IS NULL` (F-11),
`note(reply_to_actor_id) WHERE reply_to_actor_id IS NOT NULL`,
`delivery_job(status, next_attempt_at)`, `follower(remote_actor_id)`,
`inbox_item(actor_id, read, received_at)`, `session(expires_at)`,
`token(expires_at)`, `mail_job(status, next_attempt_at)`,
`mail_job(kind, to_address, created_at)` (M-12 throttle),
`object_reaction(object_uri)`, `feed_source(actor_id, status)`,
`feed_source(status, next_poll_at)`, `feed_item(source_id, status, last_seen_at)`,
`feed_item(actor_id, status)`, unique `feed_item(source_id, external_id)`,
unique `feed_item(actor_id, identity_key) WHERE identity_strong = 1`,
`feed_poll_job(status, next_attempt_at)`, `feed_poll_job(source_id, status)`.

**Retention:** tombstones (`event.deleted`, `note.deleted`) are kept 90 days
for `410` answers, then purged. Other periods are listed in §5.13.

Mapping to the former German names: `vereine` → `actor` (kind `group`),
`konten` → `account`, `termine` → `event`, `mitteilungen` → `note`,
`remote_actors` → `remote_actor`, `follower` → `follower`, `posteingang` →
`inbox_item`, `zustellungen` → `delivery_job`, `meldungen` → `report`,
`domain_blocks` → `domain_block`.

### 5.4 Outgoing objects

General rules for all outgoing AS2 objects:

- `Content-Type: application/activity+json`.
- Outgoing HTML is generated by the server from plain text (§5.11.4) and uses
  only `p`, `br` and `a`; it is passed through `ammonia` as a safety net.
  Links get `rel="nofollow noopener noreferrer"`. Incoming remote HTML is
  sanitized with the wider whitelist `p br a strong em ul ol li blockquote`
  before it is stored (§5.11.4).
- Coordinates are JSON floats (`7.0`, never `7`) [Conv: Mobilizon reads only floats].
- `id` is the backend URI; `url` is the web UI page (§5.7.2 `[web]`). `url`
  must be on the same host as `id`, otherwise Mastodon drops it [Conv: Mastodon].

#### 5.4.1 Club (`Group`)

```json
{
  "@context": [
    "https://www.w3.org/ns/activitystreams",
    "https://w3id.org/security/v1",
    { "schema": "http://schema.org#", "PropertyValue": "schema:PropertyValue", "value": "schema:value",
      "toot": "http://joinmastodon.org/ns#", "discoverable": "toot:discoverable", "indexable": "toot:indexable",
      "manuallyApprovesFollowers": "as:manuallyApprovesFollowers",
      "mz": "https://mobilizon.org/ns#", "openness": "mz:openness",
      "sensitive": "as:sensitive",
      "webfinger": "https://purl.archive.org/socialweb/webfinger#webfinger" }
  ],
  "type": "Group",
  "id": "https://vereine.example/v/tv-musterdorf",
  "url": "https://vereine.example/verein/tv-musterdorf",
  "preferredUsername": "tv-musterdorf",
  "webfinger": "tv-musterdorf@vereine.example",
  "name": "TV Musterdorf 1890 e.V.",
  "summary": "<p>Turnen, Handball, Kinderturnen</p>",
  "published": "2026-12-01T10:00:00Z",
  "manuallyApprovesFollowers": false,
  "discoverable": true,
  "indexable": true,
  "openness": "invite_only",
  "inbox": "https://vereine.example/v/tv-musterdorf/inbox",
  "outbox": "https://vereine.example/v/tv-musterdorf/outbox",
  "followers": "https://vereine.example/v/tv-musterdorf/followers",
  "following": "https://vereine.example/v/tv-musterdorf/following",
  "endpoints": { "sharedInbox": "https://vereine.example/inbox" },
  "attachment": [
    { "type": "PropertyValue", "name": "Webseite", "value": "<a href=\"https://tv-musterdorf.example\" rel=\"nofollow noopener noreferrer\">tv-musterdorf.example</a>" },
    { "type": "PropertyValue", "name": "Ort", "value": "Hauptstraße 5, 66123 Musterdorf" },
    { "type": "PropertyValue", "name": "Vereinsregister", "value": "VR 1234, AG Saarbrücken" }
  ],
  "location": { "type": "Place", "name": "Hauptstraße 5, 66123 Musterdorf", "latitude": 49.23, "longitude": 7.0,
    "address": { "type": "PostalAddress", "streetAddress": "Hauptstraße 5", "postalCode": "66123",
                 "addressLocality": "Musterdorf", "addressRegion": "Saarland", "addressCountry": "DE" } },
  "publicKey": { "id": "https://vereine.example/v/tv-musterdorf#main-key", "owner": "https://vereine.example/v/tv-musterdorf", "publicKeyPem": "..." }
}
```

- `manuallyApprovesFollowers: false`: follows are accepted automatically.
- `discoverable`, `indexable` from `actor.discoverable` [Conv: Mastodon]; true
  by default, because clubs are public organisations.
- `openness: invite_only` [Conv: Mobilizon]: Mobilizon shows no "join group"
  button, so it sends no `Join` that ClubPub cannot handle. Other values than
  `invite_only | moderated | open` break Mobilizon.
- No `members`, `events`, `resources` endpoints; Mobilizon reads the outbox
  first and tolerates their absence [Conv: Mobilizon].
- `attachment`: PropertyValue profile fields, empty ones omitted [Conv: Mastodon].
- `webfinger`: FEP-2c59. `icon` (logo) comes later.
- `location`: only if the club has coordinates or an address; `name` is the
  address line (`street, postal_code locality`) and is omitted when the club
  has no address (coordinates only); `address` as for events.
- Profile changes are sent as `Update{Group}` to followers [Spec 7.3].

#### 5.4.2 Relay (`Application`)

`id = {base_url}/relay`, `preferredUsername: "relay"`, `name` (instance name),
`inbox`, `outbox`, `followers`, `endpoints.sharedInbox`, `publicKey`,
`manuallyApprovesFollowers: false`. The relay also signs outgoing GET requests
(§5.5.4) and outgoing `Flag` activities (§5.11.5).

#### 5.4.3 Event

[Spec AS2 `Event`; extensions [Conv: Mobilizon] and [FEP-8a8e]. Mobilizon
does not expand JSON-LD; the context is given for correctness.]

```json
{
  "@context": [
    "https://www.w3.org/ns/activitystreams",
    {
      "sc": "http://schema.org#",
      "ical": "http://www.w3.org/2002/12/cal/ical#",
      "mz": "https://mobilizon.org/ns#",
      "fep8a8e": "https://w3id.org/fep/8a8e#",
      "PostalAddress": "sc:PostalAddress",
      "address": { "@id": "sc:address", "@type": "sc:PostalAddress" },
      "streetAddress": "sc:streetAddress", "postalCode": "sc:postalCode",
      "addressLocality": "sc:addressLocality", "addressRegion": "sc:addressRegion",
      "addressCountry": "sc:addressCountry",
      "category": "sc:category", "uuid": "sc:identifier", "inLanguage": "sc:inLanguage",
      "status": { "@id": "ical:status", "@type": "ical:status" },
      "timezone": { "@id": "mz:timezone", "@type": "sc:Text" },
      "joinMode": { "@id": "mz:joinMode", "@type": "mz:joinModeType" },
      "externalParticipationUrl": { "@id": "mz:externalParticipationUrl", "@type": "sc:URL" },
      "anonymousParticipationEnabled": { "@id": "mz:anonymousParticipationEnabled", "@type": "sc:Boolean" },
      "repliesModerationOption": { "@id": "mz:repliesModerationOption", "@type": "mz:repliesModerationOptionType" },
      "isOnline": { "@id": "mz:isOnline", "@type": "sc:Boolean" },
      "eventStatus": "fep8a8e:eventStatus",
      "isAllDayEvent": "fep8a8e:isAllDayEvent",
      "previousStartTime": "fep8a8e:previousStartTime",
      "commentsEnabled": "mz:commentsEnabled",
      "draft": "mz:draft",
      "sensitive": "as:sensitive"
    }
  ],
  "type": "Event",
  "id": "https://vereine.example/e/3f6c1a9e-6b0e-4d5e-9a3c-2b1f0c9d8e7a",
  "url": "https://vereine.example/termin/3f6c1a9e-6b0e-4d5e-9a3c-2b1f0c9d8e7a",
  "uuid": "3f6c1a9e-6b0e-4d5e-9a3c-2b1f0c9d8e7a",
  "attributedTo": "https://vereine.example/v/tv-musterdorf",
  "name": "Sommerfest 2027",
  "summary": "<p>📅 Sa, 12.06.2027, 14:00–18:00 Uhr<br>📍 Turnhalle Musterdorf, Hauptstr. 1, 66123 Musterdorf</p>",
  "mediaType": "text/html",
  "content": "<p>📅 Sa, 12.06.2027, 14:00–18:00 Uhr<br>📍 Turnhalle Musterdorf, Hauptstr. 1, 66123 Musterdorf</p><p>Kaffee, Kuchen, Kinderturnen.</p>",
  "contentMap": { "de": "<p>📅 Sa, 12.06.2027, 14:00–18:00 Uhr<br>📍 Turnhalle Musterdorf, Hauptstr. 1, 66123 Musterdorf</p><p>Kaffee, Kuchen, Kinderturnen.</p>" },
  "startTime": "2027-06-12T14:00:00+02:00",
  "endTime": "2027-06-12T18:00:00+02:00",
  "timezone": "Europe/Berlin",
  "isAllDayEvent": false,
  "status": "CONFIRMED",
  "ical:status": "CONFIRMED",
  "eventStatus": "EventScheduled",
  "category": "SPORTS",
  "inLanguage": "de",
  "joinMode": "external",
  "externalParticipationUrl": "https://vereine.example/termin/3f6c1a9e-6b0e-4d5e-9a3c-2b1f0c9d8e7a",
  "anonymousParticipationEnabled": false,
  "repliesModerationOption": "allow_all",
  "commentsEnabled": true,
  "isOnline": false,
  "draft": false,
  "sensitive": false,
  "location": {
    "type": "Place",
    "name": "Turnhalle Musterdorf",
    "latitude": 49.23, "longitude": 7.0,
    "address": {
      "type": "PostalAddress",
      "streetAddress": "Hauptstr. 1", "postalCode": "66123",
      "addressLocality": "Musterdorf", "addressRegion": "Saarland", "addressCountry": "DE"
    }
  },
  "tag": [],
  "to": ["https://www.w3.org/ns/activitystreams#Public"],
  "cc": ["https://vereine.example/v/tv-musterdorf/followers"],
  "published": "2027-05-01T10:00:00Z",
  "updated": "2027-05-02T09:30:00Z"
}
```

**Display in Mastodon [Conv: Mastodon, `StatusParser#processed_text`]:**
Mastodon turns an `Event` into a status made of `name` as a heading, then
`summary`, then the link `url`. It ignores `content`. Therefore date and place
go into **`summary`**, and are repeated as the first paragraph of `content` for
software that shows `content` (Mobilizon, Akkoma, Friendica). Misskey and
Akkoma show `summary` as a content warning; that is accepted, because the
warning text is then the date/place line.

**Date/place line** (in the instance language, §5.14; formatted in the
event's `timezone`). The bundled locales:

| Case | `en` | `de` |
|---|---|---|
| Same day, with end | `Sat, 12 Jun 2027, 14:00–18:00` | `Sa, 12.06.2027, 14:00–18:00 Uhr` |
| No end time | `Sat, 12 Jun 2027, 14:00` | `Sa, 12.06.2027, 14:00 Uhr` |
| All day | `Sat, 12 Jun 2027 (all day)` | `Sa, 12.06.2027 (ganztägig)` |
| Several days | `Sat, 12 Jun – Sun, 13 Jun 2027` | `Sa, 12.06. – So, 13.06.2027` |

`📍` line: `location_name, street, postal_code locality` without empty parts;
fallback to the club address (§5.9.2). A cancelled or postponed event gets a
first line in `summary` and `content`: `en` `❌ Cancelled` / `⏳ Postponed
(was: Sat, 12 Jun 2027, 14:00)`, `de` `❌ Abgesagt` / `⏳ Verschoben (bisher:
Sa, 12.06.2027, 14:00 Uhr)`.

**Postponing [FEP-8a8e]:** when an already published event gets a new
`start_time`, the old value is stored in `previous_start_time` (only the first
time; later moves keep the originally announced start) and the status becomes
`postponed` unless the club sets `scheduled` explicitly. While the status is
`postponed`, the Event carries `previousStartTime` (local offset, like
`startTime`). Mobilizon ignores the field; FEP-8a8e consumers show it.

**Rules:**

- `name`: plain text, 3–200 characters, no HTML [FEP-8a8e; Conv: Mobilizon
  drops the event otherwise]. Mastodon inserts it unescaped, so `<` and `>`
  are refused at input.
- `startTime`, `endTime`: local offset of `timezone`, seconds precision, no
  fractions. `endTime` is always present. Without `end_time` it is 23:59:59
  local time of the start day; Mobilizon reads this as "no end" [Conv: Mobilizon].
- All-day: `isAllDayEvent: true`, start 00:00:00, end 23:59:59 local time of
  the last day [FEP-8a8e].
- `as:Public` must be in `to`; in `cc` only, Mobilizon lists the event as
  unlisted [Conv: Mobilizon].
- Only the enum values in the mapping table below. Mobilizon rejects the whole
  event on any other value of `status`, `joinMode`, `repliesModerationOption`
  [Conv: Mobilizon]; an unknown `category` becomes `MEETING`.
- Every `Update` carries an `updated` strictly greater than the previous one;
  Mastodon ignores text changes otherwise [Conv: Mastodon].
- No `actor` property on the object. No attachments in the MVP. Mobilizon
  accepts `Image`/`Document` attachments as a banner; banners are Phase 2
  after interop tests.

**Field mapping** (DB → AS2):

| DB | AS2 | Notes |
|---|---|---|
| `event.uuid` | `id` = `{base_url}/e/{uuid}`, `uuid`; `url` and `externalParticipationUrl` = web UI event URL | UUID v4, immutable |
| `actor.ap_id` of `event.actor_id` | `attributedTo` | Mobilizon: the Group is organizer and owner [Conv: Mobilizon] |
| `event.name` | `name` | see rules |
| date/place line | `summary` | HTML |
| date/place line + `event.content` | `content`, `contentMap.{language}`, `mediaType: text/html` | sanitized; `{language}` = `[instance] language` |
| `event.start_time`, `end_time`, `timezone`, `all_day` | `startTime`, `endTime`, `timezone`, `isAllDayEvent` | see rules |
| `event.status` `scheduled` | `status` = `ical:status` = `CONFIRMED`, `eventStatus: EventScheduled` | |
| `event.status` `cancelled` | `CANCELLED`, `EventCancelled` | |
| `event.status` `postponed` | `TENTATIVE`, `EventPostponed` | Mobilizon has no "postponed" |
| `event.category` or club `category` | `category` = Mobilizon id (§5.9.6) | upper case |
| `event.location_name`, `street`, `postal_code`, `locality` | `location.name`, `location.address.*` | fallback to the club address |
| `[instance]` region and country (§5.7.2) | `addressRegion`, `addressCountry` | omitted when not configured (pilot: `Saarland`, `DE`) |
| `event.lat`, `lon` | `location.latitude`, `longitude` | floats; omitted if unknown |
| `event.published`, `updated` | `published`, `updated` | |
| constants | `joinMode: external`, `anonymousParticipationEnabled: false`, `repliesModerationOption: allow_all`, `commentsEnabled: true`, `isOnline: false`, `draft: false`, `inLanguage` = `[instance] language`, `sensitive: false`, `tag: []` | |

Replies from Mobilizon comments and Mastodon land in the club inbox (§5.5.2).

#### 5.4.4 Announcement (`Note`)

`type: Note`, `id = {base_url}/n/{uuid}`, `url` = web UI announcement URL,
`attributedTo` = club, `content` and `contentMap.{language}` (max 500 characters of
text, §5.11.4), `published`, `updated`, `sensitive: false`, `to: [Public]`,
`cc: [club followers]`. No `summary` (Mastodon would show it as a content
warning on a Note).

A **reply** to an inbox item (§5.5.2) is the same `Note` plus `inReplyTo` = the
remote object's `id` [Spec], the author's id in `cc`, and `tag: [{"type":
"Mention", "href": <author id>, "name": "@user@host"}]`, which makes Mastodon
notify the author [Conv: Mastodon]. `name` is the author's id when the handle
is unknown. Announcements that are no reply have neither `inReplyTo` nor `tag`.

#### 5.4.5 Outbox and collections

`GET /v/{slug}/outbox` [Spec 5.1]:

```json
{ "@context": "https://www.w3.org/ns/activitystreams",
  "id": "https://vereine.example/v/tv-musterdorf/outbox", "type": "OrderedCollection",
  "totalItems": 42, "first": "https://vereine.example/v/tv-musterdorf/outbox?page=1" }
```

`GET /v/{slug}/outbox?page=N`: `OrderedCollectionPage` with `id`, `partOf`,
`orderedItems` (at most 20 `Create{Event|Note}` activities with embedded
objects, public and not deleted, newest `published` first) and `next`/`prev`
when present. An invalid `page` → `404`. Mobilizon reads only the first page,
once a day [Conv: Mobilizon]; Mastodon reads only `totalItems` [Conv: Mastodon].

`GET /relay/outbox`: same format with the relay's `Announce` activities of
upcoming public events. `GET /relay/followers`: `totalItems` only.

Activity ids: `Create` = `{object id}#create`, `Update{Event}` =
`{object id}#update-{sequence}`, `Update{Group}` = `{actor id}#update-{unix_ms}`
(milliseconds of the change), `Update{Note}` = `{object id}#update-{sequence}`,
`Delete` = `{object id}#delete`, `Accept` = `{actor id}#accept-{random}`, relay
`Announce` = `{base_url}/relay/announces/{uuid}`.

### 5.5 Incoming activities

#### 5.5.1 Activities

| Activity | Target | Behaviour |
|---|---|---|
| `Follow` | Club | Automatic `Accept{actor: club, object: <embedded Follow>}`; store follower with inbox and shared inbox [Spec 7.5] |
| `Follow` | Relay | `Accept` as above; store follower; then backfill (§5.5.3) [Conv: Mobilizon] |
| `Undo{Follow}` | Club, relay | Remove follower |
| `Create{Note}` matching the routing rules (§5.5.2) | Club | Into `inbox_item` |
| `Update{Note}` | Inbox item | Replace the stored object if same `id` and same actor |
| `Delete` of a Note/Tombstone | Inbox item | Delete the inbox item of the same actor |
| `Like`, `Announce` of an own object | Event, note | Insert `object_reaction`, update counter; only for own, not deleted events and notes (`object` as URI or embedded object with `id`); a repeated reaction of the same kind by the same actor is ignored |
| `Undo{Like}`, `Undo{Announce}` | Event, note | Delete `object_reaction`, update counter; matched by the reaction's activity id, or for an embedded reaction with an unknown id by (object, actor, kind); only the actor's own reactions |
| `Update{Person/Group/Service/Application/Organization}` | – | Update `remote_actor` if known |
| `Delete` of an actor by itself | – | Purge the sender's followers, inbox items, reactions and `remote_actor` (§5.5.4 steps 3 and 6) |
| `Flag` | Club, event or note | `report` with `source=federation` (§5.11.5) |
| `Join`, `Leave` | Event | `202` and discard (RSVPs are Phase 2) |
| anything else | – | `202` and discard |

Clubs never `Announce` received posts. A club's followers collection in `cc`
of a mention (Mastodon adds it for groups) is not a request to re-share
[Conv: Mastodon].

#### 5.5.2 Inbox routing

The same rules apply to the club inbox and the shared inbox (Mastodon delivers
replies to the shared inbox) [Conv: Mastodon]. A `Create{Note}` belongs to club
C if at least one holds:

- `inReplyTo` (URI or embedded object's `id`) is a live event or note of C;
- `tag` contains a `Mention` whose `href` is C's id;
- `to` or `cc` contains C's id.

`kind` is `reply` if `inReplyTo` matches, otherwise `mention`. Without `Public`
in `to`/`cc` the item is marked `private`. Content is sanitized before storing
(§5.11.4). Notes matching no club are discarded with `202`.

Decided with issue #28:

- **"Live" object:** `inReplyTo` (URI or embedded object's `id`) matches only
  an own event or note that is not deleted (a tombstone is not live, §5.11.3)
  **and** whose club is `active`.
- **Suspended clubs receive no items:** routing runs against `active` clubs
  only. A Note that would route only to a club that is not `active` is
  discarded with `202` – like the club inbox, which answers `403` while the
  club is suspended (§5.2). Unsuspending does not replay anything (§5.11.5).
- **Public spellings [Conv: Mastodon]:** `Public` is any of
  `https://www.w3.org/ns/activitystreams#Public`, `as:Public` or `Public`,
  in `to` or `cc` (a string or an array entry).
- **`Update{Note}`** replaces only the stored content of the items of the
  same `(object id, actor)`; it never creates items and never changes the
  routing, `kind`, `private`, `read` or `received_at` of an item. An `Update`
  by any other actor is ignored.
- **`Delete` of a Note/Tombstone** removes the items of that actor for that
  object id; a club's `Announce` of received posts never happens (§5.5.1).

**Replying to an item** (`POST /api/v1/me/inbox/{id}/reply`, §5.10.3): the
club's answer is stored as a `note` with `in_reply_to` = the item's `object_id`
and federated as the reply `Note` of §5.4.4. The item itself does not change;
it can be answered more than once. Afterwards the reply is an ordinary note:
`PATCH`/`DELETE /me/notes/{uuid}` edit and delete it, and it outlives the
inbox item. The answer is `409 reply_not_allowed` if

- the item is `private`: ClubPub notes are always public, so a reply would
  expose a private conversation;
- the host of `object_id` differs from the author's host: the reply would be
  attached to a third party's post;
- the author's actor document is neither cached nor retrievable, so that there
  is no inbox to deliver to.

#### 5.5.3 Relay

- **Discovery:** NodeInfo links document with the FEP-2677 `Application` link
  (§5.2) and WebFinger `acct:relay@{domain}` [Conv: Mobilizon].
- **Follow:** Mobilizon sends `Follow{actor: https://{mz}/relay, object:
  {base_url}/relay}`; the object is the actor, not Public. ClubPub answers
  `Accept` and stores the follower.
- **Backfill:** right after the `Accept`, the relay sends one `Announce` per
  upcoming public event to the new follower. Without it, a new Mobilizon
  instance lists nothing until the next event.
- **Publishing:** for every new public event, the relay sends
  `Announce{id: {base_url}/relay/announces/{uuid}, actor: relay, object:
  "<event id>", to: [Public], cc: [relay followers]}` to all relay followers.
  The object is given **by URI**: Mobilizon re-fetches it and checks that
  `attributedTo` has the same host [Conv: Mobilizon].
- **Why Announce:** Mobilizon lists a remote event publicly only if an actor
  followed by its relay shared it. A `Create` from a club that the Mobilizon
  relay does not follow is stored but not listed; events from an outbox
  backfill are not listed either [Conv: Mobilizon, `filter_local_or_from_followed_instances_events`].

#### 5.5.4 Receive pipeline

Every `POST` to an inbox runs these steps in order:

1. **Domain block (header):** host of the signature's `keyId` (from the
   `Signature` header) is blocked (exact host or subdomain) → `403`, no
   remote request, body not read.
2. **Body:** larger than 200 KiB → `413` (the library's own limit would answer
   `500`). Not JSON, or missing `id`, `type` or `actor` → `400`. Host of
   `actor` blocked → `403`. Host of `id` ≠ host of `actor` → `400`.
3. **Unknown actor deletes or updates itself:** `Delete` or `Update` with
   `actor` = `object` (or `object.id`) from an actor not in `remote_actor` →
   `202`, discard, no fetch [Conv: Mastodon].
4. **Signature** [Conv: draft-cavage-http-signatures-12]:
   - `Signature` header (or `Authorization: Signature …`) present;
   - `algorithm` absent, `rsa-sha256` or `hs2019`; verification is always
     RSASSA-PKCS1-v1_5 with SHA-256;
   - the `headers` parameter contains `(request-target)`, `host`, `digest` and
     `date` or `(created)`;
   - host of `keyId` = host of `actor`, and the key's owner is `actor`;
   - `Date` (or `created`) parses and lies at most 1 h in the past and at most
     1 h in the future; `(expires)`, if present, is not exceeded. This matches
     Mastodon's clock-skew margin [Conv: Mastodon]; replays inside the window
     are caught by step 7;
   - `Digest` contains `SHA-256=<base64>` matching the body;
   - on mismatch, refetch the actor once (`dereference_forced`, at most once
     per 5 minutes per actor) and verify again;
   - every failure in this step → `401` (AC-09), including a malformed header.
     A validly signed activity whose signer is not `actor` (forwarded) → `401`.
5. **Key fetch:** network error, timeout or `5xx` from the remote server →
   `503`, so the sender retries. `404`/`410` → `401`, except in step 6.
6. **Delete of a known actor:** verify with the stored key, without refetching
   (the actor usually answers `410` already). On success, purge as in §5.5.1.
7. **Duplicates:** `id` already in `received_activity` → `202`, discard.
8. **Store and answer:** insert into `received_activity` and `inbox_queue` in
   one transaction, answer `202 Accepted`. A worker polls the queue every 5 s
   and processes entries in order of arrival; a failed processing is retried
   after 1 min, 5 min, 15 min and 1 h, then marked `failed` (5 attempts).
   Processing survives a crash after the `202` and must be idempotent. The
   signature and its time window are checked only at receipt, never again
   by the worker.

Routing (§5.5.2) is evaluated against all local clubs, whichever inbox
received the activity; a Note mentioning two clubs creates one inbox item per
club.

GET requests to protocol routes need no signature; a signature on a GET is
ignored (no secure mode in the MVP).

**Library coverage** (activitypub_federation 0.6.6, ADR 0002):

| Concern | Library | ClubPub adds |
|---|---|---|
| RSA key generation | `generate_actor_keypair` | storing keys |
| Signing POST and GET | `sign_request`, signed fetch | `http_signature_compat(true)` (signs `(request-target) content-type date digest host`, no `(created)`; required for Mastodon signed GETs with `host`); `signed_fetch_actor` = relay |
| Digest, signature, id/actor host | `receive_activity` (not used) | ClubPub verifies inbound signatures itself (`federation::signatures`, `rsa` crate), because the pipeline needs control over every step and status code; the library is used for actor fetches |
| Key refresh on failure | no (24 h refetch only) | one forced refetch, rate-limited |
| Deleted actors | `410` → `ObjectDeleted` + `Object::delete` | map to `202`; purge data in `Object::delete` |
| Status codes, body limit | returns errors; 200 KiB limit answers 500 | mapping to 400/401/403/413/503/202 |
| Asynchronous processing, duplicates | no (`receive` runs inline) | `received_activity`, `inbox_queue` |
| Domain blocks | `UrlVerifier` hook | implement it plus the early `403` |
| Actor fetch safety | content type, id = final URL, one redirect (applies to all remote fetches), fetch limit | SSRF rules (§5.12) |
| Inbox routing | no | §5.5.2 |

### 5.6 Delivery

- **Recipients:**
  - `Create{Event}`, `Create{Note}`, `Update{Note}`, `Delete{Note}`,
    `Update{Group}`: club followers. If the note is a reply (§5.4.4), also the
    author of the post it answers, whose id is in `cc` of the activity.
  - Relay `Announce{Event}`: relay followers (§5.5.3).
  - `Update{Event}`, `Delete{Event}`, `Delete{Group}`: club followers **and**
    relay followers; `Delete{Group}` also the authors the club has replied to,
    because their servers hold a copy of the reply.
  - Targets are bundled by `sharedInbox`, otherwise the individual inbox
    [Spec 7.1.3]; duplicates removed by URL. Blocked domains (§5.11.5) and
    unavailable hosts (below) get no jobs.
- **Shapes [Spec]:**
  - Event change: `Update{actor: club, object: <full Event>, to: [Public], cc:
    [club followers]}` with a new `updated`; `event.sequence` +1 in the same
    transaction. The embedded object is applied [Conv: Mobilizon, Mastodon].
  - Announcement change: `Update{actor: club, object: <full Note>, to: [Public],
    cc: [club followers]}` with a strictly newer `updated` and `note.sequence` +1
    in the same transaction (with F-11).
  - Cancellation: `Update` with status `CANCELLED`, never `Delete`.
  - Deletion: `Delete{actor: club, object: {"type": "Tombstone", "id":
    <event id>, "formerType": "Event", "deleted": <ts>}, to: [Public], cc:
    [club followers]}`; afterwards `GET /e/{uuid}` answers `410` (§5.2).
  - Club deleted: `Delete{actor: club, object: club id, to: [Public]}`. The key
    pair is kept until all jobs of this activity are finished, then the
    private key is removed.
- **Signing:** every request signed with the signing actor's key, `Date` set
  fresh per attempt (§5.5.4 library row) [Conv].
- **Timeouts:** connect 5 s, total 10 s; response body ignored beyond 64 KiB;
  redirects are not followed (a signature covers the original path, and the
  target could not be checked); a `3xx` answer is a permanent failure. The
  inbox URL is checked against the SSRF rules (§5.12) before every attempt,
  because it comes from a remote actor document.
- **Concurrency:** global 16 requests in flight, per host 2 (configurable,
  §5.7.2). The worker polls every 5 s for `status='pending' AND
  next_attempt_at <= now`, ordered by `next_attempt_at`. It also processes due
  event and, with F-11, note federation rows using the §5.11.3 coalescing rules.
- **Claiming:** a job is claimed by setting `next_attempt_at = now + 2 min`
  before sending; a crash re-sends at most once. Receivers deduplicate by `id`.
- **Result classification:**

| Result | Handling |
|---|---|
| `2xx` | `done`; host success |
| `410 Gone` | job `failed`; if the target is a personal inbox, delete that remote actor's `follower` rows |
| other `4xx` except below | job `failed` (permanent); host not penalised [Conv: library `handle_response`] |
| `3xx` | job `failed` (redirects are not followed) |
| `408`, `425`, `429` | retry; honour `Retry-After` (capped at 24 h), otherwise the schedule below |
| `5xx`, timeout, DNS, TLS or connect error | retry; host failure |

- **Retry schedule** (±20 % jitter):

| Attempt | Delay before this attempt | Cumulative |
|---|---|---|
| 1 | 0 (immediate) | 0 |
| 2 | 1 min | 1 min |
| 3 | 5 min | 6 min |
| 4 | 15 min | 21 min |
| 5 | 1 h | ≈ 1.4 h |
| 6 | 3 h | ≈ 4.4 h |
| 7 | 6 h | ≈ 10 h |
| 8 | 12 h | ≈ 22 h |
| 9 | 24 h | ≈ 46 h |
| 10 | 24 h | ≈ 70 h, then `failed` |

- **Host health (Q-03):** table `host_health`.
  - A host failure is a `5xx`, timeout, DNS, TLS or connect error. A `2xx`
    resets `consecutive_failures` and clears `unavailable_since`.
  - The key (`domain`) is the lowercased host of the inbox URL without port,
    the same value as `delivery_job.host`. A row is created on the first host
    failure; a host without a row is healthy.
  - **Degraded:** after 5 consecutive host failures across all jobs, pending
    jobs for the host wait; one probe job is sent per `next_probe_at` (1 h,
    then 6 h, then every 24 h; `probe_count` selects the step). The probe is
    the oldest due job of the host; claiming it increments `probe_count` and
    moves `next_probe_at` to the next step, so a crash cannot send two
    probes. Waiting jobs are not claimed and do not use up attempts; a probe
    uses one attempt like any other delivery. Jobs already claimed in the
    worker run that crossed the threshold are still sent.
  - **Unavailable:** 7 days after `first_failure_at` without any success, the
    host becomes unavailable (`unavailable_since`, set on the next host
    failure): no new jobs are created for it; the daily probe continues as
    long as a pending job exists, otherwise only an inbound request (below)
    recovers the host.
  - **Maximum job age:** independent of host state, a job older than 3 days
    (`created_at`) becomes `failed`; waiting jobs of a degraded host are
    failed by the worker on every poll once they are older than 3 days.
  - **Recovery:** any successful delivery (`2xx`), or any validly signed
    inbound request from the host (§5.5.4 after step 6), clears the state
    (`consecutive_failures`, `probe_count`, `first_failure_at`,
    `next_probe_at`, `unavailable_since`; `last_success_at` = now); if the
    host was degraded, its pending jobs become due at a random time within
    the next 10 minutes.
  - This is Mastodon's 7-day rule combined with Lemmy's per-host backoff
    [Conv: Mastodon `DeliveryFailureTracker`, Lemmy].
- **Cleanup:** daily, `done` jobs older than 24 h and `failed` jobs older than
  7 days are deleted.
- **Shutdown:** on SIGTERM the worker stops claiming and waits up to 15 s for
  requests in flight, in parallel with the HTTP drain (§5.7.1).

### 5.7 Operations

#### 5.7.1 Binary and commands

- One binary, one TOML configuration, one SQLite file. TLS via a reverse
  proxy such as Caddy. Configuration path via command-line argument, default
  `config.toml`.
- Subcommands:
  - `clubpub serve [CONFIG]` (default when no subcommand is given);
  - `clubpub healthcheck [CONFIG]`: calls `/healthz` on `listen`, exit 0 or 1
    (the container image has no shell);
  - `clubpub backup [CONFIG] [--out PATH]`;
  - `clubpub admin create <email>` (prompts for the password; sets
    `email_verified_at` to now, no mail);
  - `clubpub admin reset-password <email>` (prints a one-time reset link);
  - `clubpub club create <slug> --name <name> --email <email> [--category
    <slug>] [--legal-form registered|unregistered] [--register-nr …] [--register-court …]`:
    creates an `active` club with key pair and account, prompts for the
    password, sets `email_verified_at` to now (pilot, §4.1; in the MVP the
    normal way is registration, §5.11.1);
  - `clubpub club set-password <slug>` (prompts; revokes all sessions);
  - `clubpub club suspend <slug> --reason <text>`, `clubpub club unsuspend
    <slug>`, `clubpub club delete <slug>` (asks for the slug again as
    confirmation): same state rules and effects as §5.11.5;
  - `clubpub domain-block add <domain> --reason <text> [--public-note <text>]`,
    `clubpub domain-block remove <domain>`, `clubpub domain-block list`;
  - `clubpub mail test <to>`: sends a test mail directly via the configured
    `[smtp]` transport (not through the queue) to verify the email setup
    (§5.11.7); fails when the server is unreachable or the credentials are
    wrong. Without `[smtp]` it explains the configuration and exits non-zero;
  - every `club …` and `domain-block …` command writes an `audit_log` entry
    with `account_id` NULL and `detail` = `cli`.
  Commands that change data run against the same database file as a running
  server (WAL mode allows it); effects that need delivery (e.g.
  `Delete{Group}`) are written as `delivery_job` rows and sent by the running
  server.
- Startup order: load and validate the configuration; open the database;
  check `domain` against the instance row (§5.3), abort if it differs; write
  the pre-migration backup if migrations are pending (§5.7.5); run
  migrations; sync the instance row; open the listener. A failure at any step
  aborts with a non-zero exit.
- Graceful shutdown on SIGTERM/SIGINT: stop accepting; finish HTTP requests
  (10 s) and drain the inbound, delivery, mail and F-11 feed workers (15 s,
  §5.6, §5.15.4) in parallel; checkpoint the WAL;
  exit. Both limits start at the signal – before it, the server and the
  workers run without any time limit. Total at most about 20 s; the systemd
  unit allows 30 s. If the HTTP server stops without a signal (an error), the
  workers are stopped the same way, the WAL is checkpointed and the process
  exits non-zero.

#### 5.7.2 Configuration

```toml
domain = "vereine.example"     # plain lowercase host name, no scheme or port
listen = "127.0.0.1:8080"
data_dir = "./data"            # contains clubpub.sqlite
admin_email = "admin@vereine.example"   # notification address
debug = false                  # http and localhost federation, no SSRF check; development only

[instance]                     # optional, defaults shown (§5.14: no region built in)
name = "ClubPub"
description = ""               # shown by the UI, NodeInfo metadata
language = "en"                # locale of server-generated text: "en" or "de" (§5.14)
timezone = "UTC"               # default event time zone (IANA)
registration_open = true
# region = "Saarland"          # optional: addressRegion (§5.4.3)
# country = "DE"               # optional: addressCountry, ISO 3166-1 alpha-2
# bbox = [6.35, 49.1, 7.41, 49.64]   # optional: [min_lon, min_lat, max_lon, max_lat]; no location check without it (§5.11.6)
# postal_code_pattern = "^[0-9]{5}$" # optional regex for postal codes; without it any 1–16 characters

[web]                          # web UI URLs for `url`, 303 redirects, mails
base_url = "https://vereine.example"   # scheme://domain only, no path or trailing slash (§5.3)
club = "/clubs/{slug}"
event = "/events/{uuid}"
note = "/notes/{uuid}"
feed_source = "/club/feeds/{id}"       # F-11 source health/setup (§5.15)
feed_review = "/club/feed-items"      # F-11 review queue (§5.15)
verify_email = "/verify-email?token={token}"
reset_password = "/reset-password?token={token}"
login = "/login"
forgot_password = "/forgot-password"
admin_club = "/admin/clubs/{id}"
admin_reports = "/admin/reports"
# The German pilot UI sets e.g. club = "/verein/{slug}", event = "/termin/{uuid}".

[smtp]                         # optional (§5.11.1, §5.11.7)
host = "..."
port = 587                     # 587 = STARTTLS, 465 = implicit TLS, 25 = local relay
security = "starttls"          # optional: "starttls", "tls" or "none" (local relay only); default by port: 465 = "tls", otherwise "starttls"
username = "..."               # both empty = no SMTP AUTH (local relay)
password = "..."
from = "ClubPub <noreply@vereine.example>"

[legal]                        # required unless debug = true (§5.13)
operator_name = "..."
operator_address = "..."
operator_email = "..."
operator_representative = ""   # for associations
terms_path = "terms.md"       # terms of use, relative to data_dir (§5.13)
declaration_path = "declaration.md"   # optional self-declaration text (§5.11.1); built-in locale text if absent

[limits]                       # optional, defaults shown
delivery_concurrency = 16
delivery_per_host = 2
inbox_per_minute_per_ip = 60
trusted_proxies = ["127.0.0.1", "::1"]

[feeds]                        # optional, F-11 disabled by default (§5.15.7)
enabled = false
poll_interval_seconds = 900
max_sources_per_club = 3
max_preview_items = 25
max_response_bytes = 1048576
max_items_per_poll = 100
# Optional [feeds.ai] provider and notice settings: §5.15.7; disabled until Q-12.

[backup]                       # optional, defaults shown
dir = "backups"                # relative to data_dir
keep_daily = 14
keep_weekly = 8
```

`[web]` lets anyone run the backend with their own UI: the paths are templates
with `{slug}`, `{uuid}`, `{token}` and `{id}` (= `actor.id`, or the feed source
id in `feed_source`). `[web] base_url` must equal `{base_url}` (§5.3); the
backend refuses to start otherwise. Config key `[instance] timezone` is stored
as `instance.default_timezone`.

`[smtp]` is validated at startup (§5.7.1): `host` and `from` must not be
empty; `username` and `password` must both be set (SMTP AUTH) or both empty
(no authentication – local relay). `security` is `starttls` (STARTTLS
required, no plain-text fallback), `tls` (implicit TLS from the first byte)
or `none` (no encryption). Without `security`, port 465 means `tls` and every
other port `starttls`, so configurations from before the key keep working. `none`
is accepted only for a local relay: a loopback, private, link-local or unique
local IP address, `localhost`, or a single-label name such as a Compose
service; every dotted host name is refused, since names are not resolved at
startup. See `docs/email.md` for provider examples, DNS
records (SPF/DKIM/DMARC) and troubleshooting. `clubpub mail test <to>` sends
a test mail directly via SMTP to verify the setup.

#### 5.7.3 Backup, logging, privacy

- **Backup:** `clubpub backup` runs `VACUUM INTO
  'backups/clubpub-YYYYMMDD-HHMMSS.sqlite'` (consistent snapshot while
  running) and prunes by `keep_daily`/`keep_weekly`. Scheduled by a systemd
  timer or cron; no HTTP endpoint. The tile file belongs to the web UI
  deployment and is backed up there.
- **Logging:** application logs to stdout via `tracing`, level via `RUST_LOG`.
  No IP addresses, request bodies or email addresses in application logs. Feed
  URLs are represented by `feed_source.url_hash`; raw feed/AI payloads and
  provider keys are never logged (§5.15). The reverse proxy holds the only IP
  logs, kept at most 7 days.
- **Privacy:** no tracking, no external scripts or requests from the browser
  (also a rule for the reference UI), only the session cookie (§5.11.2).

#### 5.7.4 Installation (AC-10)

`docs/install.md` describes: download binary; create user `clubpub` and
`/var/lib/clubpub`; copy `config.example.toml` to `/etc/clubpub/config.toml`
and set `domain`, `data_dir = "/var/lib/clubpub"`, `admin_email` and
`[legal]`; copy `docs/terms.example.md` to `/var/lib/clubpub/terms.md` and
adapt it; install and start the reference UI server (systemd unit or
container, listening on `127.0.0.1:4321`, with `saarland.pmtiles`; see its
README); install the systemd unit and Caddyfile; `systemctl enable --now
clubpub caddy`; `curl https://DOMAIN/healthz`; `clubpub admin create`.

The UI server needs `PUBLIC_ORIGIN` equal to `[web] base_url` (it sends that
`Origin` on non-GET API calls, §5.10.2) and `BACKEND_URL` (here
`http://127.0.0.1:8080`, the backend's `listen`). It forwards `X-Forwarded-For` with its peer
appended, so `[limits] trusted_proxies` must list both Caddy and the UI
server as exact IP addresses (on one host: the defaults `127.0.0.1` and
`::1`; in containers, pinned addresses); otherwise the rate limits of §5.12
count the UI server as one client. Minimal Caddyfile:

```
vereine.example {
    encode zstd gzip
    request_body { max_size 1MB }
    log {
        output file /var/log/caddy/clubpub.log {
            roll_size 50MiB
            roll_keep 7
            roll_keep_for 168h
        }
    }
    @backend path /healthz /.well-known/* /nodeinfo/* /api/* /inbox /relay /relay/* /v/* /e/* /n/* /map.geojson /events.ics /events.rss
    handle @backend {
        reverse_proxy 127.0.0.1:8080
    }
    handle {
        reverse_proxy 127.0.0.1:4321
    }
}
```

Minimal systemd unit: `User=clubpub`, `ExecStart=/opt/clubpub/clubpub serve
/etc/clubpub/config.toml`, `Restart=on-failure`, `TimeoutStopSec=30`,
`NoNewPrivileges=yes`, `ProtectSystem=strict`, `ProtectHome=yes`,
`PrivateTmp=yes`, `ReadWritePaths=/var/lib/clubpub`.

#### 5.7.5 Releases, upgrades and restore

- **Versions:** Semantic Versioning. The API version (`/api/v1`) is
  independent of the binary version. Every release has a `CHANGELOG.md` entry
  that names migrations, configuration changes and breaking API changes.
- **Release artefacts:** static musl binaries for `x86_64` and `aarch64`, a
  container image, and SHA-256 checksums; built by CI from the release
  commit on `main`, which gets the tag `vX.Y.Z` (ADR 0025). The release notes
  are the version's `CHANGELOG.md` section. The
  image (`ghcr.io/viberfasend/clubpub`, `linux/amd64` and `linux/arm64`) is
  assembled from the same binaries, tagged `X.Y.Z`, `X.Y` and – for the
  highest release only – `latest` (the major alone from 1.0 on), carries the
  OCI version labels, an SBOM and build provenance; binaries and image have
  GitHub artifact attestations. Operators pull it instead of building
  (ADR 0021).
- **Who can release:** the publishing job runs in the environment `release`,
  which accepts only the branch `main` and needs an owner's approval. Only
  admins have the Write role. Existing `v*` tags cannot be moved or deleted
  except by admins; a tag triggers nothing (ADR 0025).
- **Release process (ADR 0018):** commit titles on `main` are Conventional
  Commits (squash merge: the PR title is the commit). When a release is due,
  a maintainer starts the release automation (release-plz) by hand; it opens
  or updates a release PR with the next version and a generated
  `CHANGELOG.md` section (ADR 0023); maintainers complete that section
  (migrations, configuration, breaking API changes) in the release PR.
  Merging it releases: CI builds the artefacts, and after the approval pushes
  the image, creates the GitHub Release and with it the tag (ADR 0025). A
  release that failed is retried from `main`. Below 1.0, a breaking change bumps the minor
  version and everything else the patch version (Cargo SemVer). The crate is
  not published to a cargo registry (`publish = false`).
- **Upgrade:** stop the service, replace the binary, start it. Migrations are
  forward-only. If migrations are pending, the backend first writes
  `backups/pre-migrate-{last_migration}-{timestamp}.sqlite` (`{last_migration}` = version of the newest applied migration, `{timestamp}` = `YYYYMMDD-HHMMSS` UTC; file mode `0600` in directory `backups/` with mode `0700`) with `VACUUM INTO`,
  then migrates. Each migration runs in its own transaction; if one fails,
  earlier ones of the same upgrade stay applied and the process exits
  non-zero – restore the pre-migration backup and use the old binary. Downgrades are not supported;
  rolling back means restoring the pre-migration backup with the old binary.
- **New configuration keys** always have defaults, except where a release
  note says otherwise; unknown keys are rejected (typos surface at startup).
- **Restore:** stop the service; move `clubpub.sqlite`, `clubpub.sqlite-wal`
  and `clubpub.sqlite-shm` aside; copy the backup to `clubpub.sqlite`; start
  with the binary version that wrote the backup or a newer one. Deliveries
  and inbox items after the backup are lost; remote servers re-send failed
  deliveries on their own.
- **Backups are secret:** they contain the actors' private keys and password
  hashes. Backup files are written with mode `0600`; off-site copies must be
  encrypted. A leaked key lets others impersonate clubs until key rotation
  (Phase 3).

### 5.8 Acceptance criteria

Tests live in `tests/acceptance.rs` (CLAUDE.md). Where a criterion needs a
foreign server, the test uses a local fake server; AC-01 to AC-06 are
additionally checked against real Mastodon and Mobilizon (Q-08).

**Federation**

- **AC-01** A Mastodon account finds `@tv-musterdorf@vereine.example` via search and can follow it.
- **AC-02** A new event appears in the follower's Mastodon timeline within one
  minute, with date and place in the text (`summary`, §5.4.3).
- **AC-03** A Mobilizon instance follows the relay and lists the event publicly.
- **AC-04** A Mobilizon user follows a club and sees its events.
- **AC-05** A reply from Mastodon lands in the club's inbox.
- **AC-06** Updating and deleting an event reaches Mastodon and Mobilizon.
- **AC-09** Unsigned or incorrectly signed requests to the inbox are rejected with 401.
- **AC-11** The relay is discoverable via NodeInfo (FEP-2677 link, `Content-Type:
  application/json`) and WebFinger `acct:relay@domain`. After a relay `Follow`
  ClubPub sends `Accept` and one `Announce` (by URI) per upcoming public event.
- **AC-12** Every outgoing `Event` passes a validator for §5.4.3: enum values
  only from the mapping, `name` 3–200 characters without HTML, `endTime`
  present and ≥ `startTime`, `as:Public` in `to`, floats for coordinates,
  date and place in `summary` and `content`.
- **AC-13** After deleting an event, a `Delete` with `Tombstone` is delivered and
  `GET /e/{uuid}` answers `410` for AS2 requests.
- **AC-14** Receive pipeline: body > 200 KiB → `413`; `Date` more than 1 h off
  → `401`; blocked domain → `403`; the same activity `id` twice is processed
  once; an unknown actor's self-`Delete` → `202` without a remote request.
- **AC-15** Delivery: `5xx` is retried per the schedule; `4xx` (except 408,
  425, 429) ends the job; after 5 consecutive host failures, further jobs for
  that host wait for the probe; a success releases them.
- **AC-16** `Like`, `Announce` and their `Undo` change the counters exactly
  once per remote actor.

**Feeds and map**

- **AC-07** `/map.geojson` contains all active clubs with coordinates and the
  upcoming events, and filters by `category`, `place`, `from` and `to`;
  pending, suspended and cancelled entries never appear.
- **AC-08** The iCal feed can be subscribed to in a calendar: it is valid
  RFC 5545, `UID` is stable, `SEQUENCE` grows with every change, a cancelled
  event has `STATUS:CANCELLED`, a deleted event disappears.

**API, accounts, moderation**

- **AC-17** `GET /api/v1/openapi.json` is valid OpenAPI 3.1 and lists exactly
  the implemented `/api/v1` routes: every routed path and method is documented
  and every documented one is routed (§5.10.1).
- **AC-18** A browser request (no AS2 `Accept`) to `/v/{slug}`, `/e/{uuid}` or
  `/n/{uuid}` gets `303` to the configured web UI URL.
- **AC-19** Registration creates a `pending` club that is invisible to
  WebFinger, AS2, the API and the feeds; after email verification the admin is
  notified; approval makes it `active` and discoverable; rejection sets
  `rejected`.
- **AC-20** Passwords are stored as Argon2id PHC strings (m ≥ 19456 KiB);
  passwords shorter than 15 characters or on the blocklist are refused; a
  login with an unknown email and one with a wrong password give the same
  response; the 6th failed login within 15 minutes gives `429`.
- **AC-21** The session cookie is `__Host-session` with `HttpOnly`, `Secure`,
  `SameSite=Lax`; it is new after login and invalid after logout, expiry and
  password change.
- **AC-22** A state-changing API request without `Content-Type:
  application/json` or with a foreign `Origin` gets `403`.
- **AC-23** A club cannot read or change another club's events, notes or inbox
  (`404`); a club session gets `403` on `/api/v1/admin/…`; without a session
  `401`.
- **AC-24** Event lifecycle via the API: create → `Create{Event}` (and relay
  `Announce`), edit → `Update{Event}` with new `updated` and `sequence`,
  cancel → `Update` with `CANCELLED` and no `Delete`, delete → `Delete`
  (AC-13). An event starting in the past cannot be created.
- **AC-25** `<script>` and event-handler attributes are removed from club,
  event and note text and from stored inbox items; length limits are enforced.
- **AC-26** A suspended club answers `403` (not `410`) on its AS2 URLs and
  inbox, is absent from the API lists and feeds, gets no new deliveries, and
  nothing is federated; unsuspending restores it.
- **AC-27** Deleting a club sends `Delete{Group}` to club and relay followers,
  purges its data and keeps the slug reserved.
- **AC-28** A domain block rejects inbound activities, creates no deliveries,
  removes that domain's followers, and every admin action writes `audit_log`.
- **AC-29** A visitor report creates a `report` without IP address; an incoming
  `Flag` creates one with `source=federation`.

**Operations**

- **AC-10** Installation on a fresh server with binary, configuration file,
  reference UI and Caddy in under 15 minutes, following `docs/install.md`
  (manual check).
- **AC-30** Starting with pending migrations writes a pre-migration backup
  first; starting with a changed `domain` aborts with a clear error and leaves
  the database unchanged.
- **AC-31** Every mail trigger of §5.11.7 produces exactly one mail (or
  `pending_mail` row without SMTP) to the right recipient, with a working link
  built from `[web]`, and no mail reveals whether an address is registered.

**Inbound feed import (F-11)**

- **AC-32** A club creates a pending source, previews at most 25 items, classifies
  and corrects persistent drafts, then activates with each baseline policy; another
  club gets `404`, CSRF rules apply and OpenAPI lists exactly the implemented routes.
- **AC-33** Dedicated valid event/note sources publish without a session and after
  a restart; conditional `304`, strong-identity deduplication across two sources,
  weak-identity review and transaction retry create exactly one local object and
  one logical federation sequence.
- **AC-34** Changed items follow §5.15.4: valid deterministic event and Note updates
  federate once with increasing `updated`/sequence, unapproved changes leave the
  published version untouched, kind changes need review and feed-window disappearance
  never deletes or cancels anything.
- **AC-35** Mixed, conflicting, incomplete, overlong, past-event and AI-assisted drafts
  never auto-publish; exact defaults/rules publish only valid deterministic items,
  and manual approval/publish uses the same validation and transaction as the worker.
- **AC-36** Feed fetching/parsing refuses credentials, blocked/private/redirect-
  unsafe targets, HTML instead of a feed, oversized bodies/items/text, DOCTYPE/
  entity expansion, deep nesting and active HTML; retries/backoff/concurrency follow
  §5.15 and logs contain no full feed URL, body or provider key.
- **AC-37** AI is unavailable without instance and club opt-in; the accepted notice
  version is enforced, payloads are minimized, malformed/hostile provider output and
  timeouts fall back to review, and no AI-assisted item auto-publishes or raw prompt/
  response/key is logged.
- **AC-38** Suspension pauses without replay; source deletion preserves published
  objects and replay tombstones; club deletion purges feed data; retention/export
  match §5.13.2 and M-13 to M-15 are deduplicated per incident/7 days.
- **AC-39** A club pauses its own `active` source: no job stays queued, a poll in
  flight writes no draft and publishes nothing, published objects remain, and
  `activate` resumes. Other states answer `409`, another club `404`.

**Replies to inbox items (F-06)**

- **AC-40** A club answers a public inbox item: the author's server receives one
  signed `Create{Note}` with `inReplyTo` = the item's `object_id` and a `Mention`
  of the author, even if the author does not follow the club; `Update` and
  `Delete` of the reply reach it too. The reply is in `GET /me/notes` and the
  outbox, not in the public announcement list or RSS. A suspended club gets
  `403 club_suspended`, no session `401`, an unknown item or another club's
  `404 inbox_item_not_found`, a private item `409 reply_not_allowed`, invalid
  content `422`; none of these stores or sends anything.

#### 5.8.1 Interoperability test protocol

Automated tests cannot prove AC-01 to AC-06; real servers can. Before every
release, run this protocol against a staging instance with a public domain
and a valid certificate, and record the result (date, versions, pass/fail,
screenshots) in `docs/interop/YYYY-MM-DD.md`.

| Step | Server | Check | AC |
|---|---|---|---|
| 1 | Mastodon ≥ 4.5 | Search `@club@staging`, profile shows name, fields, follower count; follow is accepted at once | AC-01 |
| 2 | Mastodon | Create an event; within 1 min it is in the home timeline with title, date/place line and link | AC-02 |
| 3 | Mastodon | Reply to the event; it appears in the club inbox via the API | AC-05 |
| 4 | Mastodon | Like and boost; counters change; undo both; counters return | AC-16 |
| 5 | Mastodon | Edit the event title; the post changes. Delete the event; the post disappears | AC-06 |
| 6 | Mobilizon ≥ 5.3 | Admin follows the relay (instance follow by domain); follow is accepted | AC-03, AC-11 |
| 7 | Mobilizon | Upcoming events of staging appear in search and on the home page for a logged-out visitor | AC-03 |
| 8 | Mobilizon | A user follows a club; its events show under followed groups; no "join group" button | AC-04 |
| 9 | Mobilizon | Edit, cancel and delete an event; Mobilizon shows the change, the cancelled state and removes the deleted one | AC-06 |
| 10 | both | Suspend the club; nothing changes remotely; unsuspend; delete the club; the profile disappears remotely | AC-26, AC-27 |

Mastodon refuses `http` and private addresses, so a local container setup
needs public DNS and certificates; a small staging VM is simpler.

### 5.9 Feeds and map data

#### 5.9.1 Common query parameters

For `/map.geojson`, `/events.ics`, `/v/{slug}.ics`, `/events.rss`,
`/v/{slug}.rss` and the API lists (§5.10):

| Parameter | Format | Default | Meaning |
|---|---|---|---|
| `category` | §5.9.6 slugs, comma-separated (repeats allowed) | all | Events match their effective category (event's, else club's); clubs their own |
| `place` | text, max 100 characters | – | Case-insensitive match on `locality`, or exact match on `postal_code`; events fall back to the club's |
| `from` | `YYYY-MM-DD`, a day in the instance timezone | today | Event still running at 00:00 of that day or later |
| `to` | `YYYY-MM-DD`, inclusive | `from` + 90 days (also when only `from` is given); without both parameters the endpoint default window applies | Event starts before 00:00 of the following day |
| `limit` | integer ≥ 1 | per endpoint | Maximum number of events; values above the endpoint maximum are clamped to it, `0` or negative → `400` |

Unknown parameters are ignored. Unknown category, malformed date, `to < from`
or an explicitly given window (`from`/`to`) over 366 days → `400` with a
plain-text reason; endpoint default windows are exempt. Dates never remove
clubs from `/map.geojson`. For `/api/v1` lists the same parameters apply
except `limit` (paging uses `page`/`per_page`), and errors are JSON `400
invalid_parameter` with `fields` (§5.10.1).

#### 5.9.2 Visibility and "upcoming"

- Only clubs with status `active` and their objects appear in feeds, the map
  and API lists.
- Window test: `COALESCE(end_time, start_time) >= from AND start_time < to+1 day`,
  with days in the instance timezone converted to UTC. Running and multi-day
  events stay visible until they end. Recurring events are out of scope.
- An event without own coordinates or address uses the club's at read time
  (never copied into the row).

#### 5.9.3 `GET /map.geojson`

- `Content-Type: application/geo+json; charset=utf-8` (RFC 7946), a
  `FeatureCollection` of `Point` features, coordinates `[lon, lat]` in WGS 84
  rounded to 5 decimals. Feature `id` is `club:{slug}` or `event:{uuid}`.
- Clubs: active with coordinates. Properties `type: "club"`, `slug`, `name`,
  `url` (web UI), `category`, `locality`, `upcoming_event_count` (events not
  deleted, not cancelled, not yet ended; postponed ones count).
- Events: club active, not deleted, not cancelled, within the window. Postponed
  events are included with their `status`. Coordinates: event's own, else the
  club's (`coordinates_source: "club"`); without either the event is omitted.
  Properties `type: "event"`, `uuid`, `name`, `url`, `club_slug`, `club_name`,
  `category` (effective), `start`, `end` (RFC 3339 UTC, may be null), `all_day`,
  `timezone`, `status`, `location_name`, `locality`, `coordinates_source`.
- `limit` default 500, maximum 1000 events; clubs are not limited.
- Order: events by `start_time`, then `uuid`; clubs by `slug`.
- `Cache-Control: public, max-age=60`, strong `ETag`, `304` on `If-None-Match`.

#### 5.9.4 iCal: `GET /events.ics`, `GET /v/{slug}.ics` (RFC 5545)

- `Content-Type: text/calendar; charset=utf-8`, no `Content-Disposition:
  attachment`. `Cache-Control: public, max-age=300`, `ETag`. CRLF line ends,
  lines folded at 75 octets, TEXT values escaped.
- Calendar: `VERSION:2.0`, `PRODID:-//ClubPub//{domain}//{LANGUAGE}` (upper-case instance language),
  `CALSCALE:GREGORIAN`, `METHOD:PUBLISH`, `X-WR-CALNAME` (club or instance
  name), `X-WR-CALDESC` (instance description for the global feed, club summary as
  plain text for a club feed), `X-WR-TIMEZONE:{[instance] timezone}`,
  `REFRESH-INTERVAL;VALUE=DURATION:PT1H`, `X-PUBLISHED-TTL:PT1H`.
- Default window: today − 30 days to today + 365 days (overridden by §5.9.1);
  `limit` default 2000, maximum 5000.
- VEVENT: `UID:{uuid}@{domain}` (immutable); `DTSTAMP` and `LAST-MODIFIED` =
  `updated` or `published`; `SEQUENCE` = `event.sequence`; `SUMMARY` = name;
  `DESCRIPTION` = plain text of `content` plus the web UI URL; `URL`;
  `LOCATION` = `location_name, street, postal_code locality`; `GEO` only for
  the event's own coordinates; `CATEGORIES` = category label in the instance language; `STATUS` =
  `CONFIRMED`, `CANCELLED`, or `TENTATIVE` for postponed.
- Timed events in UTC (`DTSTART:…Z`), no VTIMEZONE; `DTEND` omitted without
  `end_time`. All-day events: `DTSTART;VALUE=DATE` and `DTEND;VALUE=DATE`
  (exclusive) in the event's timezone.
- Deleted events are omitted; cancelled events stay until they leave the window.

#### 5.9.5 RSS: `GET /events.rss`, `GET /v/{slug}.rss`

RSS 2.0, `Content-Type: application/rss+xml; charset=utf-8`. Items are events
and notes, newest `published` first, 50 items (`limit` maximum 100),
cancelled and deleted items omitted. No date window by default; `from`/`to`
apply only when given and filter events by the event window. Notes ignore
dates and are filtered by `category` and `place` of their club; replies to
inbox items (§5.5.2) are omitted, they make no sense without the post they
answer. Item: `guid isPermaLink="false"`
= object id; `link` = web UI URL; `pubDate` = `published` (RFC 822); `title`
= date and name for events (`en` `12 Jun 2027 – Summer fair`, `de`
`12.06.2027 – Sommerfest`), the first 80 characters for notes; `description` =
escaped content; `category` = label in the instance language. Channel:
`title`, `link`, `description`, `language` = instance language,
`lastBuildDate`, `atom:link rel=self`,
`ttl` 60. `Cache-Control: public, max-age=300`, `ETag`, `Last-Modified`.

#### 5.9.6 Categories

A fixed list in code (Rust enum) with labels per locale (§5.14). A club has
one category; an event inherits it unless it sets its own. Output to Mobilizon uses the upper-case id
[Conv: Mobilizon `categories.ex`]. The list is to be checked with clubs (Q-07).

| Slug | `en` label | `de` label | Mobilizon id |
|---|---|---|---|
| `sports` | Sports | Sport | `SPORTS` |
| `music` | Music | Musik | `MUSIC` |
| `culture` | Culture & theatre | Kultur & Theater | `PERFORMING_VISUAL_ARTS` |
| `fire_rescue` | Fire & rescue | Feuerwehr & Rettung | `COMMUNITY` |
| `social` | Social & health | Soziales & Gesundheit | `CAUSES` |
| `nature` | Nature & environment | Natur & Umwelt | `OUTDOORS_ADVENTURE` |
| `heritage` | Heritage & traditions | Heimat & Brauchtum | `LANGUAGE_CULTURE` |
| `church` | Church & faith | Kirche & Religion | `SPIRITUALITY_RELIGION_BELIEFS` |
| `youth_family` | Youth & family | Jugend & Familie | `FAMILY_EDUCATION` |
| `education` | Education & science | Bildung & Wissenschaft | `LEARNING` |
| `hobby` | Hobbies & leisure | Hobby & Freizeit | `GAMES` |
| `politics` | Politics & civic action | Politik & Bürgerinitiativen | `MOVEMENTS_POLITICS` |
| `other` | Other | Sonstiges | `MEETING` |

### 5.10 Client API

#### 5.10.1 Principles

- JSON over HTTPS under `/api/v1`, described by an OpenAPI 3.1 document
  generated from the code, served at `/api/v1/openapi.json` (ADR 0009). It
  lists every routed `/api/v1` endpoint (path and method), public ones
  included, and nothing else; the only exception are the feed routes while
  feeds are disabled (§5.15.6).
- Request and response bodies are `application/json; charset=utf-8`; field
  names `snake_case`; timestamps RFC 3339; event times as in §5.10.5.
- `POST` creates, `PUT` replaces a single value (password, email), `PATCH`
  uses JSON Merge Patch (RFC 7396): absent field = unchanged, `null` = clear
  (only for optional fields; `null` on a required field → `422`).
- Unknown fields in request bodies → `400` (`unknown_field`), so typos in a
  third-party UI surface early.
- Errors: `{"error": "<code>", "message": "<English text>", "fields":
  {"<field>": "<code>"}}` with `400` (malformed), `401` (no session), `403`
  (forbidden, CSRF), `404`, `409` (conflict, e.g. slug taken), `410`, `422`
  (validation), `429` (with `Retry-After`). The UI translates codes into its language.
- Lists: `page` (from 1) and `per_page` (default 20, max 100); response
  `{"items": […], "page", "per_page", "total"}`.
- Search `q`: 2–100 characters, case-insensitive substring match (SQLite
  `LIKE` with escaped `%` and `_`, Unicode lower-casing in code). Clubs: name
  and locality. Events: name, location name, locality and club name. No
  full-text index in the MVP; results keep the endpoint's normal order.
- Breaking changes need `/api/v2`; additive changes are allowed in `v1`.

#### 5.10.2 Origin, sessions and CSRF

- Same origin only in the MVP: the web UI and the API share the domain through
  the reverse proxy (§5.7.4). No CORS headers. Other origins are Phase 2 (Q-09).
- Authentication by session cookie (§5.11.2).
- CSRF: every non-GET request must have `Content-Type: application/json` (or
  `application/merge-patch+json` for `PATCH`; parameters such as `charset`
  are ignored) and an `Origin` equal to `[web] base_url` (or `Sec-Fetch-Site:
  same-origin`); otherwise `403 csrf_failed`. Body-less requests (logout,
  `DELETE`, `…/cancel`, `approve`) send the same `Content-Type` with an empty
  body. Browsers cannot send such a request cross-site without a CORS
  preflight, which the API never grants. This protects browser sessions only;
  non-browser clients can set any `Origin`, which is fine because they have
  no victim's cookie.
- `Cache-Control: no-store` on all responses that depend on the session.

#### 5.10.3 Endpoints

**Public**

| Method, path | Purpose |
|---|---|
| `GET /api/v1/instance` | Name, description, domain, region, `bbox`, `registration_open`, legal data from `[legal]`, `smtp_enabled`, `declaration: {version, text}`, `feeds: {enabled, max_sources_per_club, ai: {enabled, provider_name, notice: {version, text}}?` (§5.15; never an API key) |
| `GET /api/v1/categories` | §5.9.6 with labels |
| `GET /api/v1/terms` | Terms of use: `{version, text}` (§5.13) |
| `GET /api/v1/clubs` | Active clubs; `category`, `place`, `q` (name), paging |
| `GET /api/v1/clubs/{slug}` | Club profile, follower count, handle `@slug@domain` |
| `GET /api/v1/clubs/{slug}/events`, `/notes` | Upcoming events, announcements (without replies to inbox items) |
| `GET /api/v1/events` | Events; §5.9.1 parameters plus `q`, paging |
| `GET /api/v1/events/{uuid}`, `GET /api/v1/notes/{uuid}` | Single object; deleted → `410` |
| `POST /api/v1/reports` | Visitor report (§5.11.5) |

**Authentication**

| Method, path | Purpose |
|---|---|
| `POST /api/v1/auth/register` | Registration (§5.11.1) |
| `POST /api/v1/auth/verify-email` | `{token}` |
| `POST /api/v1/auth/login`, `POST /api/v1/auth/logout` | Session |
| `GET /api/v1/auth/me` | Account, role, club slug and status |
| `POST /api/v1/auth/password/forgot` | Always `202` |
| `POST /api/v1/auth/password/reset` | `{token, password}` |

**Club** (role club; objects outside the own club → `404`; suspended club: read-only, `403` on writes)

| Method, path | Purpose |
|---|---|
| `GET`, `PATCH /api/v1/me/club` | Profile: name, summary, category, website, address, `lat`/`lon`, `discoverable` → `Update{Group}` |
| `DELETE /api/v1/me/club` | `{slug, password}` → club deletion (§5.11.5) |
| `GET`, `POST /api/v1/me/events` | List (also past), create |
| `GET`, `PATCH`, `DELETE /api/v1/me/events/{uuid}` | Read, edit, delete |
| `POST /api/v1/me/events/{uuid}/cancel` | Cancel |
| `GET`, `POST /api/v1/me/notes`; `PATCH`, `DELETE /api/v1/me/notes/{uuid}` | Announcements, including replies to inbox items; PATCH edits content and federates `Update{Note}` (with F-11) |
| `GET`, `POST /api/v1/me/feed-sources`; `GET`, `PATCH`, `DELETE /api/v1/me/feed-sources/{id}` | F-11 source setup/configuration (§5.15.6) |
| `POST /api/v1/me/feed-sources/{id}/preview`, `/activate`, `/pause`, `/poll` | F-11 preview, activation/baseline, pause and manual poll (§5.15.6) |
| `GET /api/v1/me/feed-items`; `GET`, `PATCH /api/v1/me/feed-items/{id}`; `POST /api/v1/me/feed-items/{id}/publish` | F-11 persistent review and publication (§5.15.6) |
| `GET /api/v1/me/inbox` | Inbox items, `unread` filter |
| `PATCH`, `DELETE /api/v1/me/inbox/{id}` | Mark read, delete |
| `POST /api/v1/me/inbox/{id}/reply` | Answer a public item with a federated note (§5.5.2) |
| `POST /api/v1/me/inbox/{id}/report` | Report a remote item |
| `PUT /api/v1/me/password` | `{current, new}`; revokes other sessions |
| `PUT /api/v1/me/email` | `{email, password}`; new verification |
| `GET /api/v1/me/export` | Data export as JSON (§5.13); at most once per hour |

**Admin** (role admin; `account.is_admin`; admin sessions per §5.11.2: 2 h idle, 12 h absolute. Without a session → `401 unauthenticated`; a club session → `403 forbidden` on every admin route (AC-23). Admins have no actor, so `/api/v1/me/…` answers `403 forbidden` for them.)

| Method, path | Purpose |
|---|---|
| `GET /api/v1/admin/stats` | `AdminStats` (§5.10.5): pending clubs, open reports, failing hosts |
| `GET /api/v1/admin/clubs?status=` | Clubs by status, including declaration and register data |
| `GET /api/v1/admin/clubs/{id}` | Detail; `{id}` = `actor.id` |
| `POST /api/v1/admin/clubs/{id}/approve`, `/reject` | With `reason` for reject (§5.11.1) |
| `POST /api/v1/admin/clubs/{id}/suspend`, `/unsuspend` | With `reason` for suspend; no body for unsuspend |
| `DELETE /api/v1/admin/clubs/{id}` | Club deletion (no body) |
| `GET /api/v1/admin/reports`, `GET /api/v1/admin/reports/{id}` | Reports; follows with the report form (§5.11.5, not built yet) |
| `POST /api/v1/admin/reports/{id}/resolve` | `{resolution, status, forward}`; not built yet |
| `GET`, `POST /api/v1/admin/domain-blocks`; `DELETE /api/v1/admin/domain-blocks/{domain}` | Domain blocks |
| `GET /api/v1/admin/hosts` | `host_health` entries |
| `GET /api/v1/admin/audit-log` | Read-only, newest first |
| `GET /api/v1/admin/mail` | `pending_mail` (no SMTP or failed sends, §5.11.7) |

Routes whose feature does not exist yet (reports, resolve) are
not routed until it does. List endpoints use the shared paging of
§5.10.1 (`page`/`per_page`, default 20, max 100): clubs are sorted newest
first (`created_at` descending, then `id` descending), hosts by `domain`
ascending, audit entries newest first (`id` descending), pending mails
newest first (`created_at` descending, then `id` descending). `status` on the
club list is one of `pending`, `active`, `suspended`, `rejected`, `deleted`;
absent means all clubs; any other value → `400 invalid_parameter`.

#### 5.10.4 Requirements for a web UI

Any UI may be used. The reference UI, and any UI on a public instance, must:
serve the pages named in `[web]`; show `/impressum` and `/datenschutz` with
data from `GET /api/v1/instance` (§5.13); load no external resources;
meet WCAG 2.1 AA (in Germany: BITV 2.0); offer every function
except the map without JavaScript where feasible, and offer the event list as
the equivalent of the map.

#### 5.10.5 Resources and payloads

The OpenAPI document (§5.10.1) is generated from these definitions. Field
types: `string`, `int`, `bool`, `date` (`YYYY-MM-DD`), `local_datetime`
(`YYYY-MM-DDTHH:MM`, no offset, minutes precision), `timestamp` (RFC 3339
UTC), `url`. `?` marks optional fields (may be absent or `null`).

**Shared objects**

| Object | Fields |
|---|---|
| `Address` | `street?`, `postal_code?` (must match `[instance] postal_code_pattern` when set, §5.14), `locality?` |
| `Location` | `lat` (float), `lon` (float) – both or none (§5.11.6) |
| `ClubRef` | `slug`, `name`, `url` (web UI), `handle` (`@slug@domain`) |
| `Category` | `slug`, `label` (instance language), `mobilizon_id` |
| `Page<T>` | `items: [T]`, `page`, `per_page`, `total` |

**Club**

`ClubPublic` (`GET /api/v1/clubs`, `/clubs/{slug}`):

| Field | Notes |
|---|---|
| `slug`, `handle`, `name` | |
| `ap_id`, `url` | backend id, web UI URL |
| `summary_html` | generated HTML (§5.11.4) |
| `category` | slug, always set |
| `legal_form` | `registered` or `unregistered` |
| `register_nr?`, `register_court?`, `website?` | |
| `address` (`Address`), `location?` (`Location`) | |
| `follower_count`, `upcoming_event_count` | |
| `created_at` | |

`ClubOwn` (`GET /api/v1/me/club`) = `ClubPublic` plus `summary` (plain-text
source), `status`, `status_reason?`, `discoverable`, `approved_at?`.

`ClubPatch` (`PATCH /api/v1/me/club`), all optional: `name`, `summary`,
`category`, `legal_form`, `register_nr`, `register_court`, `website`,
`address`, `location`, `discoverable`. `slug` is immutable (`400
unknown_field` if sent). A change to any field shown in the Group object
(§5.4.1) sends `Update{Group}`. Changing `legal_form`, `register_nr` or
`register_court` is allowed but recorded in `audit_log` with the old values
so the admin can re-check.

**Event**

`EventPublic` (`GET /api/v1/events`, `/events/{uuid}`, club lists):

| Field | Notes |
|---|---|
| `uuid`, `ap_id`, `url` | |
| `club` | `ClubRef` |
| `name`, `description_html` | |
| `category` | effective slug; `category_own` = event's own or `null` |
| `all_day` | |
| `start`, `end?` | `timestamp`; for all-day events local midnight converted to UTC (§5.3) |
| `start_local`, `end_local?` | timed: `local_datetime`; all-day: `date`, `end_local` inclusive |
| `timezone` | IANA |
| `status` | `scheduled`, `cancelled`, `postponed` |
| `location` | `{name?, address: Address, location?: Location, address_source: "event" \| "club", coordinates_source: "event" \| "club" \| null}` with the club fallback applied (§5.11.6); `name` never falls back |
| `published`, `updated?`, `likes_count`, `announces_count` | |

`EventOwn` (`/api/v1/me/events…`) = `EventPublic` plus `description` (plain
text), `sequence`, `deleted?`. The list includes past events (`?when=past`,
`upcoming` (default), `all`).

`EventInput` (`POST /api/v1/me/events`; `PATCH` takes the same fields, all
optional):

| Field | Rules |
|---|---|
| `name` | required, 3–200 characters, no `<` or `>` |
| `description` | optional plain text, max 5000 |
| `category` | optional slug; `null` = inherit the club's |
| `all_day` | default `false` |
| `start_local` | required. Timed: `local_datetime`; all-day: `date` |
| `end_local` | optional. Timed: `local_datetime` after `start_local`; all-day: `date` ≥ `start_local` (inclusive) |
| `timezone` | optional IANA name, default `[instance] timezone` |
| `location_name` | optional, max 150 |
| `address` | optional `Address` |
| `location` | optional `Location` inside `bbox` |
| `status` | `PATCH` only: `scheduled` or `postponed`; cancelling uses `POST …/cancel` |

Local times are converted with `timezone`. Errors are `422
validation_failed` with these field codes: a local time that does not exist
(spring DST gap) → `fields.start_local` or `fields.end_local` =
`invalid_local_time`; an ambiguous one (autumn) takes the earlier instant.
Duration over 14 days → `fields.end_local = too_long_duration`. Creating an
event that starts before now → `fields.start_local = start_in_past`. A
`PATCH` on a cancelled or deleted event → `409 invalid_state` (§5.11.3). Response: `201` with
`EventOwn` and `Location` header.

**Announcement**

`NotePublic`: `uuid`, `ap_id`, `url`, `club` (`ClubRef`), `content_html`,
`published`, `updated?`, `likes_count`, `announces_count`, `in_reply_to_id?` (the
remote object id, only for replies to inbox items). `NoteOwn` adds
`content` (plain text) and `sequence`. `NoteInput`: `content`, required, 1–500 characters;
`PATCH /me/notes/{uuid}` takes the same field optionally and returns `NoteOwn`.
F-11 `FeedSource`, `FeedSourceInput`, `FeedItem` and review payloads are defined
in §5.15.6 and included in the same generated OpenAPI document.

**Inbox item** (`GET /api/v1/me/inbox`)

| Field | Notes |
|---|---|
| `id`, `kind` (`mention`, `reply`), `private`, `read`, `received_at` | |
| `author` | `{id, name?, handle?}` from `remote_actor`; `url` is omitted (the cache stores no remote `url`) |
| `object_id`, `object_url?` | remote Note: `object_url` is the Note's `url` if it is an absolute http(s) URI, else absent |
| `content_html` | sanitized (§5.11.4) |
| `in_reply_to?` | `{type: "event" \| "note", uuid, name?}` for replies to own objects |

`PATCH /api/v1/me/inbox/{id}`: `{read: bool}`. Query `?unread=true`.
`POST /api/v1/me/inbox/{id}/reply`: `NoteInput`; `201` with `NoteOwn` and a
`Location` header, like `POST /me/notes`.

**Account and authentication**

| Request | Body | Response |
|---|---|---|
| `POST /auth/register` | `name`, `slug`, `legal_form`, `register_nr?`, `register_court?`, `category`, `address` (all three fields required), `location?`, `website?`, `email`, `password`, `declaration_accepted: true`, `declaration_version`, `terms_version`, `website_url` (honeypot, must be empty) | `201` `{status: "pending"}` – also when the email is already registered (then nothing is stored and M-12 goes to that address) or the honeypot is filled (nothing stored, no mail) |
| `POST /auth/verify-email` | `token` | `204`; `409 invalid_state` if the new address was taken by another account between the change request and the verification (§5.11.7) |
| `POST /auth/login` | `email`, `password` | `200` `Me`, sets the cookie |
| `POST /auth/logout` | – | `204` |
| `GET /auth/me` | – | `200` `Me` or `401` |
| `POST /auth/password/forgot` | `email` | `202` always |
| `POST /auth/password/reset` | `token`, `password` | `204` |
| `PUT /me/password` | `current`, `new` | `204` |
| `PUT /me/email` | `email`, `password` | `202` (M-01 to the new address via a `change_email` token; the old address stays until verified; if the new address is taken, M-12 goes to it instead and nothing changes) |
| `DELETE /me/club` | `slug`, `password` | `202` |

`Me`: `{email, email_verified, is_admin, club: {slug, name, status} | null}`.
Login before the email is verified → `403 email_not_verified` (checked only
after the password is correct, so it reveals nothing to strangers). A pending
or rejected club can log in and sees its status; it cannot create events or
notes (`403 forbidden`).
`GET /api/v1/instance` returns `declaration: {version, text}` – the
self-declaration wording of §5.11.1, a constant in code with a version string
– so the UI shows exactly what is stored. The terms of use have their own
`terms_version` (§5.13, `GET /api/v1/terms`). With F-11 it also returns the feed
capabilities and, when AI is enabled, the current notice `{version, text}` of
§5.15.8 so the UI can show exactly what the club accepts; never an API key.

**Report**

`ReportInput` (`POST /api/v1/reports`): `target_type` (`club`, `event`,
`note`), `target_ref` (slug or uuid), `reason` (`spam`, `illegal`,
`not_a_club`, `other`), `comment?` (max 1000), `contact_email?`. Response
`202`. `POST /me/inbox/{id}/report` takes `reason`, `comment?`.

**Admin views**

| Resource | Fields |
|---|---|
| `AdminStats` | `pending_clubs` (int), `open_reports` (int; `0` until reports exist, §5.11.5), `failing_hosts` (int; `host_health` rows with `consecutive_failures > 0`) |
| `AdminClub` | `ClubOwn` + `id`, `email`, `email_verified_at?`, `declaration`, `declaration_version`, `terms_version`, `declared_at`, `flags: ["postal_code_outside_region", …]`, `created_at` |
| `AdminReport` | all `report` columns; `target` resolved to `ClubRef`/`EventPublic`/`NotePublic` or the remote URI |
| `DomainBlock` | `domain`, `reason`, `public_note?`, `created_at`, `created_by` |
| `HostHealth` | all `host_health` columns plus `pending_jobs` (count of `delivery_job` rows with `status = 'pending'` for the host) |
| `AuditEntry` | `id`, `at`, `account_email`, `action`, `target`, `detail` |
| `PendingMail` | `id`, `to_address`, `subject`, `body`, `created_at` |

`AdminClub` is built from the club's account where one exists (deleted clubs
have none); `email` is `null` then. `flags` lists the warnings of §5.11.1 that
were **not** refused at registration, only flagged: `postal_code_outside_region`
when the postal code does not match `[instance] postal_code_pattern` (only
when a pattern is set) and `location_outside_region` when the coordinates lie
outside `[instance] bbox` (only when a bbox is set); `[]` otherwise.

`DomainBlock.created_by` is the email of the account that created the block
(the column stores the account id as text; CLI entries show `cli`).

Admin actions: `approve` (no body), `reject` and `suspend` (`{reason}`,
required, max 1000), `unsuspend` (no body), `resolve` (`{status: "resolved" |
"dismissed", resolution, forward: bool}`), `POST /admin/domain-blocks`
(`{domain, reason, public_note?}`; `domain` is a plain host name, lowercased,
validated like the CLI command; `reason` required, max 1000). Body-less admin
requests (`unsuspend`, `DELETE`) send the CSRF `Content-Type` with an empty
body like all others (§5.10.2). `DELETE /admin/clubs/{id}` and
`DELETE /admin/domain-blocks/{domain}` have no body and answer `204`.
Blocking a domain that is already blocked → `409 invalid_state`; the other
transitions outside the club state machine of §5.11.5 → `409 invalid_state`;
an unknown `{id}` or `{domain}` → `404`.

#### 5.10.6 Error codes

`error` is one of the codes below; `fields` maps field names (dotted for
nested fields, e.g. `address.postal_code`) to codes. The UI translates them.

| HTTP | `error` | Meaning |
|---|---|---|
| 400 | `malformed_json`, `unknown_field`, `invalid_parameter` | request cannot be read |
| 401 | `unauthenticated`, `invalid_credentials` | no session; wrong email or password (same for both) |
| 403 | `forbidden`, `csrf_failed`, `registration_closed`, `club_suspended`, `email_not_verified` | |
| 404 | `not_found`, `inbox_item_not_found` | also for objects of other clubs; `inbox_item_not_found` only from `POST /me/inbox/{id}/reply` |
| 409 | `invalid_state`, `reply_not_allowed` | action not allowed in the current state (§5.11.3, §5.11.5); the inbox item cannot be answered (§5.5.2) |
| 410 | `gone` | deleted object |
| 413 | `payload_too_large` | |
| 422 | `validation_failed` (details in `fields`), `invalid_token`, `token_expired` | |
| 429 | `rate_limited`, `pending_limit_reached` | `Retry-After` header |
| 500 | `internal` | no details in the body |

Field codes: `required`, `too_short`, `too_long`, `invalid_format`,
`invalid_choice`, `slug_reserved`, `slug_taken` (with `422 validation_failed`), `outside_region`,
`end_before_start`, `start_in_past`, `too_long_duration`,
`invalid_local_time`, `invalid_timezone`, `password_too_short`,
`password_too_long`, `password_blocked`, `must_be_https`, `must_be_true`,
`incomplete_location`, `outdated` (stale `declaration_version`, `terms_version`
or `ai_notice_version`), `invalid_feed_url`, `unsupported_feed_format`,
`invalid_mapping`, `incomplete_draft`, `stale_draft`, `feed_fetch_failed`,
`feed_parse_failed`, `feed_too_large`, `ai_not_enabled` (§5.15).

### 5.11 Accounts, registration, content and moderation

#### 5.11.1 Registration and approval (F-07)

Fields: club name (max 100), slug (§5.3), legal form (`registered`,
`unregistered`), registration number and registry (required for
`registered`; e.g. Vereinsregister number and court in Germany), category, street, postal code, locality,
website (optional, `https` only), contact email (also the login), password,
self-declaration (required), honeypot field.

Self-declaration (stored verbatim with version and time in `account`): text
file at `[legal] declaration_path`, written by the operator for their region
and jurisdiction; its version is the first 12 hex digits of its SHA-256, like
the terms of use (§5.13). Without the file, the built-in text of the instance
locale is used: `en` „We are a club. I am authorised to represent it online.
The details are correct. The club accepts the terms of use, and the contact
details may be published.“ The Saarland pilot uses: „Wir sind ein Verein mit
Sitz im Saarland. Ich bin berechtigt, den Verein im Internet zu vertreten. Die
Angaben sind richtig. Der Verein verfolgt keine verfassungsfeindlichen oder
strafbaren Zwecke und akzeptiert die Nutzungsregeln. Die eingegebenen
Kontaktdaten dürfen veröffentlicht werden.“

Flow:

1. `register` creates `actor` (status `pending`, key pair generated) and
   `account`, and sends a verification mail (token valid 24 h). Pending clubs
   are invisible everywhere (AC-19). Addresses that do not match `[instance]
   postal_code_pattern`, or coordinates outside `bbox`, are flagged for the
   admin, not refused.
2. Verification sets `email_verified_at` and notifies `admin_email`.
   Unverified registrations are deleted after 3 days. At most 50 verified
   pending clubs; further registrations get `429`.
3. Approve: status `active`, `approved_at`, mail to the club, audit entry.
   Nothing is federated until the club publishes.
4. Reject (reason required): status `rejected`, mail with the reason, data
   purged at once (account, sessions, tokens, and the address, register data,
   website and coordinates on the actor row); the slug stays reserved and is
   released after 30 days. Nothing is federated.

Approve and reject change the status only from `pending`, inside the
transaction that queues the mail; a concurrent second decision gets `409
invalid_state` and sends nothing.

Order of the registration checks, so that no answer depends on whether the
email is registered (§5.11.2): `registration_open`, IP limit, honeypot, field
validation (`422`), then – for every valid request – password hashing and key
generation, then in one write transaction slug taken (`422 slug_taken`),
pending limit (`429`), and only last the email (registered → M-12, nothing
stored; otherwise create). The same `201` in both cases.

Without `[smtp]`, every mail is stored in `pending_mail` and shown to the admin
(`GET /api/v1/admin/mail`, §5.10.3), who passes the link on. Password reset without SMTP: `clubpub admin
reset-password`. `registration_open = false` disables
`register` (`403`).

#### 5.11.2 Passwords and sessions

- **Passwords:** Argon2id, m = 47104 KiB (46 MiB), t = 1, p = 1 (OWASP), PHC
  string, re-hashed on login when parameters change; hashing in
  `spawn_blocking`, at most 4 hashes at once (fewer on smaller machines;
  further requests wait), so a flood cannot exhaust memory or CPU. Length
  15–128 characters (NIST SP 800-63B-4: 15 when the password is the only
  factor; existing shorter passwords keep working until they are changed),
  no composition rules, no expiry, blocklist of common
  passwords plus club name, slug and email. The blocklist embeds the
  SecLists `Pwdb_top-1000000` entries of 15–128 printable ASCII characters
  (MIT, about 5 000), matched case-insensitively as given and without
  trailing digits and symbols, plus a few local entries matched as
  substrings. Unknown emails are checked against a dummy hash (same time).
- **Sessions:** random 256-bit value in cookie `__Host-session` (`HttpOnly;
  Secure; SameSite=Lax; Path=/`), only its SHA-256 in `session`. Idle timeout
  8 h, absolute 30 days; admin 2 h idle, 12 h absolute. New session on login;
  password change or reset revokes all other sessions.
- **Rate limits:** failed logins are counted per normalised email address
  (in memory, keyed by SHA-256 of the lowercased address), whether or not an
  account exists; the 6th failure within 15 min gives `429` for 15 min, the
  same for known and unknown addresses. Additionally per IP in memory. A
  successful login resets the counter. Registration 3 per IP per hour,
  reports 5 per IP per hour, reset requests 3 per address per hour. Every
  per-IP limit uses the client IP of §5.12 (`X-Forwarded-For` only from
  `trusted_proxies`); IPv6 addresses count per /64 prefix. Each in-memory
  limiter holds at most 100 000 keys; when it is full after removing
  expired keys, new keys get `429` (fail closed).
- **Tokens:** 256-bit random, stored hashed in `token`, single use; reset
  valid 1 h, verification 24 h. Responses of login, registration, email change
  and password reset never reveal whether an email exists.

#### 5.11.3 Event and announcement lifecycle

| Action (API) | DB change | Federated |
|---|---|---|
| Create event | insert, `status=scheduled` | `Create{Event}` to club followers; relay `Announce` |
| Edit event | update, `updated=now`, `sequence+1`, `federate_after` = now + 60 s | one `Update{Event}` when `federate_after` is reached; edits in between are coalesced. At most 10 `Update`s per event per hour: further edits move `federate_after` to the next free slot, so the last state is always sent |
| Cancel | `status=cancelled`, `sequence+1` | `Update{Event}` with `CANCELLED` |
| Postpone | `PATCH` with new times and/or `status=postponed`, `sequence+1`; `previous_start_time` per §5.4.3 | `Update{Event}` with `previousStartTime` |
| Delete event | `deleted=now`, content cleared | `Delete` with `Tombstone`; `410` |
| Create announcement | insert `note` | `Create{Note}` |
| Edit announcement | update `content`, strictly newer `updated`, `sequence+1`, `federate_after=now+60 s`; at most 10 updates/hour, further edits move to the next free slot | `Update{Note}` with full Note (with F-11) |
| Reply to an inbox item | insert `note` with `in_reply_to` (§5.5.2); edit and delete as for announcements | `Create{Note}` with `inReplyTo`, also to the author |
| Delete announcement | `deleted=now` | `Delete` with `Tombstone`; `410` |
| F-11 feed create/update | same event/note rules plus origin mapping in one transaction (§5.15.5) | same activities; never a duplicate on retry |

An event cannot start in the past at creation. An event lasts at most 14
days. Suspended clubs cannot change anything. F-11 adds no exception: stale or
past imported events wait for review instead of being published automatically.

**Event states:**

| From | Allowed | Not allowed (`409 invalid_state`) |
|---|---|---|
| `scheduled` | edit, → `postponed`, cancel (if not yet ended), delete | – |
| `postponed` | edit, → `scheduled`, cancel (if not yet ended), delete | – |
| `cancelled` | delete | edit, un-cancel, cancel again |
| deleted | – | everything (`410`) |

A past event (ended) may be edited or deleted, but not cancelled.

#### 5.11.4 Content

Input is plain text: blank line = paragraph, newline = `<br>`, bare `https://`
URLs become links. The server escapes and builds the HTML and passes it
through `ammonia` (§5.4). Remote HTML is stored only in `inbox_item` (and
names in `remote_actor`, stored as plain text – markup is stripped); it is
sanitized with the incoming whitelist of §5.4 before storing. Sanitized
remote Note content is limited to 10 000 characters: longer content is
truncated to 10 000 characters and sanitized again, so no dangling tag
survives the cut, and the item is stored (decided with issue #28). F-11 feed
HTML is instead converted to bounded plain text before storage; raw feed HTML is
not retained and preview HTML is regenerated/sanitized from that text (§5.15.2).
Limits: event name 3–200, location name 150, event description 5000,
announcement 500, club summary 500 characters.

#### 5.11.5 Moderation (F-08)

- **Reports:** visitors report a club, event or announcement with a reason and
  a comment (max 1000) and an optional contact email; no IP is stored. Clubs
  report remote inbox items. Incoming `Flag` creates a report with
  `source=federation`; duplicates (same `id`) are dropped.
- **Forwarding:** for a report about remote content, the admin may forward a
  `Flag` to the origin server, signed by the relay actor, with only the object
  URIs and a neutral comment, never the reporter. Default off.
- **Suspend** (reversible): status `suspended` with reason. The club's AS2
  URLs and inbox answer `403` (§5.2), WebFinger `404`; it disappears from the
  API lists and feeds; no new deliveries. Remote copies stay as they were. **Nothing is federated**, data
  and keys are kept, unsuspend restores everything (no replay). F-11 sources
  pause and remain paused after unsuspend until the owner resumes them (§5.15.5).
  The club can log in and sees the reason.
- **Delete club** (irreversible; club or admin): `Delete{Group}` (§5.6), then
  events, notes, followers, inbox items, feed sources/items/jobs/origin mappings,
  account and sessions are purged; the `actor` row stays with status `deleted`
  (slug reserved, `410`).
- **Domain block:** domain, internal reason, optional public note. Inbound
  activities from the domain (and subdomains) get `403`; no deliveries or
  fetches; pending jobs become `failed`; its followers and inbox items are
  deleted. Unblocking restores nothing.
- **Club states:** `pending` → `active` (approve) or `rejected` (reject);
  `active` → `suspended`; `suspended` → `active` (unsuspend); `pending`,
  `active`, `suspended` → `deleted`. Rejected clubs are purged after 30 days.
  Any other admin action → `409 invalid_state`.
- **Audit log:** approve, reject, suspend, unsuspend, delete (by admin or by
  the club), block, unblock, resolve report, changes of `legal_form`,
  `register_nr` or `register_court`, admin login, failed admin login, F-11 source
  activation/configuration/AI-notice changes (target = source id, never feed
  content or URL query), and the CLI commands `admin create` and
  `admin reset-password`. Append-only; the
  entry survives deletion of the account (§5.3). Entries name the acting
  account (`account_id`, shown as `account_email` in the API); CLI entries
  have `account_id` NULL and `detail = 'cli'`, API moderation entries
  `detail = 'api'`. The old and new values of a `legal_form`/`register_nr`/
  `register_court` change go into `detail` (action `register change`,
  target = club slug); a failed admin login stores the
  email address used as `target` with `account_id` NULL. `detail` never
  contains passwords, tokens or session values; the suspend reason lives in
  `actor.status_reason`, not in `detail`.

#### 5.11.6 Locations

- **No geocoding service.** Neither the backend nor the reference UI sends
  addresses to an external geocoder (privacy, §5.7.3; no external requests).
  Coordinates come from the club: it clicks on the self-hosted map in the UI
  or enters latitude and longitude. A postal-code centroid fallback from
  embedded OSM data is Phase 2.
- **Validation:** `lat` and `lon` are given together or not at all
  (`incomplete_location`); they must lie inside `[instance] bbox`
  (`outside_region`). Stored rounded to 6 decimals.
- **Club location** is optional at registration. A club without coordinates
  appears in lists but not on the map (§5.9.3); the club area of the UI should
  ask for it.
- **Event location:** an event may set its own `location_name`, `address`
  and `location`. Missing parts are filled from the club at read time
  (§5.9.2) and marked in the API with `address_source` and
  `coordinates_source` (§5.10.5). The fallback applies per group: if the
  event has any address field, the whole address is the event's; likewise
  for coordinates. `location_name` never falls back.
- `osm_ref` is reserved for Phase 2 and not exposed in the API.

#### 5.11.7 Mails

Plain-text mails (UTF-8) in the instance language (§5.14), sent via `[smtp]`
or stored in `pending_mail` (§5.11.1). Sender `[smtp] from`. Links are built
from `[web]`. Texts live in the backend's locales (one template per mail and
language, compiled into the binary); a UI cannot change them. Placeholders in
`{…}`; `{instance}` is `[instance] name`. The subjects and bodies below are the
`de` locale (formal address „Sie“); the `en` locale has the same mails,
placeholders and structure in English.

| ID | Trigger | Recipient | Subject |
|---|---|---|---|
| M-01 | Registration; email change | the (new) address | `{instance}: Bitte E-Mail-Adresse bestätigen` |
| M-02 | Email verified for a new registration | `admin_email` | `{instance}: Neue Registrierung – {club}` |
| M-03 | Club approved | club | `{instance}: Ihr Verein ist freigeschaltet` |
| M-04 | Club rejected | club | `{instance}: Ihre Registrierung wurde abgelehnt` |
| M-05 | Club suspended | club | `{instance}: Ihr Verein wurde gesperrt` |
| M-06 | Club unsuspended | club | `{instance}: Ihre Sperre wurde aufgehoben` |
| M-07 | Password reset requested (known address only) | account | `{instance}: Passwort zurücksetzen` |
| M-08 | Password changed or reset | account | `{instance}: Ihr Passwort wurde geändert` |
| M-09 | Email changed | old address | `{instance}: Ihre E-Mail-Adresse wurde geändert` |
| M-10 | Club deleted | last address | `{instance}: Ihr Verein wurde gelöscht` |
| M-11 | New report | `admin_email`, at most one mail per hour listing all reports with `notified_at` NULL, which are then set | `{instance}: Neue Meldungen ({count})` |
| M-12 | Registration or email change with an address that is already registered | that address | `{instance}: Registrierungsversuch mit Ihrer E-Mail-Adresse` |
| M-13 | F-11 source enters `error` or its third consecutive poll fails, whichever comes first; at most one per incident | club | `{instance}: Problem mit einem Feed` |
| M-14 | First successful F-11 poll after M-13 | club | `{instance}: Feed wieder erreichbar` |
| M-15 | F-11 review queue is non-empty; at most one digest per club per 7 days | club | `{instance}: {count} Feed-Einträge zur Prüfung` |

Bodies (each ends with the signature `– {instance}\n{web.base_url}`):

- **M-01:** „Guten Tag, bitte bestätigen Sie Ihre E-Mail-Adresse für
  {instance} mit diesem Link: {link} Der Link ist 24 Stunden gültig. Falls Sie
  das nicht angefordert haben, ignorieren Sie diese E-Mail.“
- **M-02:** „Ein neuer Verein wartet auf Freigabe: {club} ({slug}),
  {locality}. {flags} Prüfen: {admin_link}“ (`[web] admin_club`) – `{flags}` lists warnings such as
  „Postleitzahl außerhalb der Region“.
- **M-03:** „Ihr Verein {club} ist jetzt freigeschaltet. Im Fediverse ist er
  unter {handle} zu finden, im Web unter {club_url}. Anmelden: {login_link}“
- **M-04:** „Ihre Registrierung für {club} wurde abgelehnt. Begründung:
  {reason}. Bei Fragen antworten Sie bitte an {operator_email}.“
- **M-05:** „Ihr Verein {club} wurde gesperrt und ist nicht mehr öffentlich
  sichtbar. Begründung: {reason}. Bei Fragen antworten Sie bitte an
  {operator_email}.“
- **M-06:** „Die Sperre für {club} wurde aufgehoben. Der Verein ist wieder
  öffentlich sichtbar.“
- **M-07:** „Sie können Ihr Passwort mit diesem Link neu setzen: {link}. Der
  Link ist eine Stunde gültig. Wenn Sie das nicht angefordert haben,
  ignorieren Sie diese E-Mail; Ihr Passwort bleibt unverändert.“
- **M-08:** „Ihr Passwort wurde am {date} geändert. Alle anderen Anmeldungen
  wurden beendet. Waren Sie das nicht, setzen Sie Ihr Passwort sofort zurück:
  {reset_link}, und schreiben Sie an {operator_email}.“
- **M-09:** „Die E-Mail-Adresse Ihres Kontos wurde am {date} auf {new_email}
  geändert. Waren Sie das nicht, schreiben Sie bitte sofort an
  {operator_email}.“
- **M-10:** „Ihr Verein {club} wurde am {date} gelöscht. Die Löschung wurde an
  die Server im Fediverse gemeldet; Kopien auf fremden Servern können wir
  nicht technisch zurückholen.“
- **M-11:** „Es gibt {count} neue Meldungen: {list}. Bearbeiten: {admin_link}“ (`[web] admin_reports`)
- **M-12:** „Jemand hat versucht, mit Ihrer E-Mail-Adresse ein Konto bei
  {instance} anzulegen oder sie einem anderen Konto zuzuordnen. Ihr Konto
  bleibt unverändert. Haben Sie Ihr Passwort vergessen? {reset_link}. Waren
  Sie das nicht, können Sie diese E-Mail ignorieren.“ – at most one M-12 per
  address per 24 h.
- **M-13:** „Der Feed {feed_name} konnte nicht verarbeitet werden
  ({error_code}). Die automatische Verarbeitung ist vorerst unterbrochen.
  Prüfen Sie die Quelle: {feed_source_link}.“
- **M-14:** „Der Feed {feed_name} ist wieder erreichbar. Die automatische
  Verarbeitung wird fortgesetzt. Prüfen Sie die Eintragsliste:
  {feed_source_link}.“
- **M-15:** „{count} importierte Einträge warten auf Ihre Prüfung:
  {feed_review_link}. Diese Einträge werden bis zur Freigabe nicht
  veröffentlicht.“

`{feed_name}` is the host name of the feed URL only, never the full URL
(source URLs may contain sensitive query values, §5.15.7). M-13 fires when
the source enters `error` or on its third consecutive failed poll, whichever
comes first, at most once per incident: the mail and the
`failure_notified_at` marker are written in one transaction. M-14 fires on
the first successful poll after an M-13 – the success recording reads the
marker and queues the mail in the same transaction that clears it;
reactivating the source by the owner clears the marker without a mail. M-15
is one digest per club per 7 days while pending items exist (also with
several sources): it is checked after successful polls, never sent for
suspended clubs, and sets `review_notified_at` on all sources of the club.

No mail goes out for a reset request to an unknown address, and the API
answer is the same either way (§5.11.2).

**Queue and sending (restart-safe):** every mail is first written to the
durable queue `mail_job` (§5.3) **in the same transaction** as the change
that triggers it, so a crash between the change and the send can lose no
mail. A mail worker beside the delivery worker (§5.7.1) sends the due jobs
via `[smtp]`. A failed send is retried 3 times over 30 minutes (after 1, 5
and 24 minutes); after the third retry the failure is logged **without the
address** (§5.7.3), the mail is kept as a `pending_mail` row and the job is
removed. `pending_mail` is what `GET /api/v1/admin/mail` will show (§5.10.3).
Without `[smtp]` no job is created: the mail is stored as a `pending_mail`
row directly. Successful jobs keep status `sent` for 24 hours – so the M-12
throttle of the last 24 h survives a restart – and are then purged (§5.13.2).
F-11 stores `failure_notified_at`/`review_notified_at` on the source, so M-13
incident deduplication and the M-15 7-day throttle also survive a restart.
Recipient addresses appear in no application log and live only in
`mail_job` and `pending_mail` (§5.7.3).

### 5.12 Inbound limits and security

- **Body size:** inbox `POST` max 200 KiB (§5.5.4), API requests max 64 KiB;
  feed responses max `[feeds] max_response_bytes` (default 1 MiB, §5.15.7);
  the reverse proxy caps all incoming bodies at 1 MB.
- **Rate limiting:** in the application (plain Caddy has none): token bucket
  per IP, 60 inbox requests per minute; 10 failed signature checks per 10 min
  → `429` for 10 min; per signing domain 600 requests per minute. The client
  IP is taken from `X-Forwarded-For` only if the peer is in
  `trusted_proxies`. Counters live in memory only. F-11 adds the per-source
  manual-poll limit and global/per-host worker concurrency of §5.15.4.
- **SSRF protection for remote fetches** (actors, keys, WebFinger, F-11 feeds
  and operator-configured AI endpoints) and deliveries: `https` only and port
  443; DNS resolved first, refusing
  loopback, private (RFC 1918), link-local, CGNAT, ULA, multicast and
  unspecified addresses, then connecting to the checked address; no
  credentials in URLs; fetches follow at most 1 redirect, re-checked;
  deliveries follow none; response max
  1 MiB; fetched actors cached, refetched at most every 5 min per URL.
  `debug = true` disables the address checks and allows `http`.
- **Clock:** the server clock must be synchronised (NTP, e.g.
  `systemd-timesyncd`), because inbound signatures are checked against a ±1 h
  window (§5.5.4) and outgoing `Date` headers are checked the same way by
  others. `clubpub serve` logs a warning at startup if `timedatectl` reports
  the clock as unsynchronised (best effort, Linux only).
- **HTTP headers on API responses:** `X-Content-Type-Options: nosniff`,
  `Referrer-Policy: no-referrer`. The web UI sets its own CSP (reference UI:
  `default-src 'self'; img-src 'self' data:; frame-ancestors 'none'`).

### 5.13 Legal and privacy

*Not legal advice; the texts need review by a lawyer (Q-06).*

The core is jurisdiction-neutral: it stores operator data (`[legal]`), serves
the operator's terms of use and self-declaration files, keeps the retention
periods below, and offers deletion and export. Which pages a web UI must show,
and what they must say, depends on where the instance runs. §5.13.1 describes
Germany, where the pilot runs.

#### 5.13.1 Example jurisdiction: Germany (pilot)

- **Impressum** (§5 DDG) for the operator, from `[legal]`, shown by the web UI
  at `/impressum` and linked from every page. Club pages show the club's name,
  register number and court; they need no own Impressum while they are hosted
  content of the operator's service.
- **Privacy notice** (Arts. 13/14 GDPR) at `/datenschutz`: controller, purposes
  and legal bases (Art. 6(1)(b) club accounts, 6(1)(f) logs and federation),
  recipients (federated servers – copies cannot be recalled technically),
  retention, rights, supervisory authority (Unabhängiges Datenschutzzentrum
  Saarland), cookie statement. With F-11 it also names feed sources and
  republication purposes; with AI enabled it includes §5.15.8's provider,
  source, recipient, transfer and retention information.
- **Cookies:** only the session cookie after login, strictly necessary under
  §25(2) no. 2 TDDDG – no consent banner. Anonymous visitors get no cookie.
#### 5.13.2 Retention, deletion, export (all jurisdictions)

- **Retention:**

| Data | Where | Retention |
|---|---|---|
| Contact email, password hash | `account` | while the club exists |
| Club data entered by the club | `actor`, `event`, `note` | controlled by the club; purged on deletion |
| Follower URIs | `follower` | until `Undo`, remote `Delete`, block or club deletion |
| Cached remote actors | `remote_actor` | refreshed; purged 30 days after `last_used_at` (set when the actor follows, reacts, writes to an inbox or is shown); kept while a note that is not deleted replies to the actor, so its `Update`/`Delete` can be delivered |
| Inbox items | `inbox_item` | until deleted by the club or club deletion |
| Author of an answered post (id, handle) | `note` | until the reply is deleted or the remote actor deletes itself |
| Reactions | `object_reaction` | until `Undo`, remote actor deletion, or deletion of the object |
| Reports | `report` | `contact_email` cleared on resolution; resolved or dismissed reports deleted after 1 year |
| Host health | `host_health` | rows without failures and without activity for 30 days deleted |
| Rejected registrations | `actor`, `account` | 30 days after rejection |
| Unverified registrations | `actor`, `account` | 3 days |
| Delivery payloads | `delivery_job` | `done` 24 h, `failed` 7 days |
| Feed source configuration | `feed_source` | while the club exists; pending payloads removed on source deletion |
| Unpublished feed drafts | `feed_item` | 90 days after `last_seen_at`; published normalized drafts/origin mappings while the object/tombstone exists, reduced to origin tombstones on source deletion (§5.15.7) |
| Feed poll jobs | `feed_poll_job` | `done` 24 h, `failed` 7 days |
| Raw feed documents and AI prompts/responses | not stored | not retained; only bounded normalized drafts and classification metadata |
| Received activity ids, inbound queue | `received_activity`, `inbox_queue` | 7 days |
| Tombstones | `event`, `note` | 90 days |
| Sessions, tokens | `session`, `token` | until expiry |
| Mail queue | `mail_job` | `sent` 24 h; failed mails move to `pending_mail` (§5.11.7) |
| Mails without SMTP or after failed sends | `pending_mail` | 7 days |
| Audit log | `audit_log` | 1 year |
| IP addresses | reverse proxy log only | at most 7 days |

- **Deletion** of a club is the Art. 17 path: §5.11.5.
- **Export** (Art. 15 and 20 GDPR): `GET /api/v1/me/export` returns one JSON
  document with the account (email, dates, declaration), the club profile, all
  events and notes including past ones (plain-text source and generated HTML),
  the follower count, the inbox items, and F-11 source configuration, review
  drafts, AI notice acceptances and origin mappings (§5.15.7) as the keys
  `feed_sources` and `feed_items` – the same JSON as §5.15.6, without cache
  validators. Follower URIs, raw feed documents and raw AI payloads are not
  exported (third-party data or
  not retained); deleted objects are not included.
- **Terms of use** (pilot: „Nutzungsregeln“): text file at `[legal]
  terms_path` (Markdown, in the instance language), maintained by the
  operator; required unless
  `debug = true`. Its version is the first 12 hex digits of its SHA-256; the
  API serves `{version, text}` at `GET /api/v1/terms`, and the reference UI
  shows it at a page of its choice (pilot: `/nutzungsregeln`). Registration stores the accepted version
  (`account.terms_version`); a request with an outdated version gets
  `422` (`fields.terms_version = "outdated"`). When the file changes,
  existing clubs are not asked again in the MVP; the operator informs them by
  mail. Minimum content: who may register (clubs with seat in the region),
  what may be published (club events and announcements, no advertising for
  third parties, no unlawful content), that content is copied to other
  servers, moderation rights of the operator (suspend, delete), contact for
  complaints, and the operator's liability limits. With F-11 it also covers the
  club's right to import/republish feed content and the optional AI processing;
  source creation stores the accepted `terms_version`, and AI uses the separate
  versioned notice of §5.15.8. A template ships as
  `docs/terms.example.md` (to be reviewed by a lawyer, Q-06).

### 5.14 Region and language neutrality

ClubPub runs anywhere; the Saarland is its first deployment. Rules for the
core (ADR 0017):

- **No hard-coded region, country, language, time zone or law** in code
  outside the locale modules. Tests that need a region use explicit
  configuration.
- **Configuration** (§5.7.2) provides what differs per instance: `[instance]
  language`, `timezone`, optional `region`, `country`, `bbox` and
  `postal_code_pattern`; `[web]` path templates; `[legal]` operator data,
  terms of use and self-declaration files. Defaults are neutral: language
  `en`, timezone `UTC`, no region, country, bounding box or postal-code rule,
  English `[web]` paths.
- **Locales** are compiled into the binary, one module per language (`en`,
  `de` bundled). A locale provides: date/place line and status prefixes
  (§5.4.3), category labels (§5.9.6), RSS title dates (§5.9.5), mail subjects
  and bodies (§5.11.7) and the default self-declaration (§5.11.1). Adding a
  language means adding a locale module and its tests; an unknown
  `[instance] language` is a configuration error. Locales format dates
  themselves (no system locale), so output is deterministic.
- **Language tags in AS2:** `contentMap` key and `inLanguage` are the instance
  language.
- **Routes and API** are English (`/map.geojson`, `/events.ics`,
  `/events.rss`, `/api/v1/…`). Error codes are language-neutral; the UI
  translates them (§5.10.6).
- **Legal form** is `registered` or `unregistered`; the registration number
  and registry are free text. What they mean locally is up to the operator's
  terms and the UI labels.
- **Validation** of postal codes uses `postal_code_pattern` when set; location
  checks use `bbox` when set (§5.11.6).
- **Example deployment:** the Saarland pilot configures `language = "de"`,
  `timezone = "Europe/Berlin"`, `region = "Saarland"`, `country = "DE"`, the
  Saarland `bbox`, `postal_code_pattern = "^[0-9]{5}$"` and German `[web]`
  paths (commented values in `config.example.toml`).

### 5.15 Inbound feed import (F-11)

**Status: accepted for Phase 2 (2026-12-21) and implemented, except the AI part
(§5.15.8, AC-37), which waits for Q-12.
Research and parser evidence: [`feed-import-research.md`](feed-import-research.md);
architecture: ADR 0022.**

#### 5.15.1 Goals and non-goals

A club may register one or more RSS/Atom sources and maintain its existing
website instead of re-entering every item. Once per-source setup is complete,
valid deterministic items are polled, published and federated without a club
session, including after a server restart.

- The API supports multiple sources per club; a source has an explicit default
  kind (`event`, `note` or `review`), field/category mapping and publish policy.
- Setup offers a persistent preview of the latest items, manual classification
  and correction, and an explicit activation/baseline decision.
- `review` policy never publishes without approval. `automatic` is an explicit
  per-source opt-in and applies only to complete, deterministic, valid items.
- Unknown, conflicting, incomplete and weak-identity items remain reviewable.
  AI may suggest kind or fields, but any draft whose classification or published
  fields depend on AI output remains reviewable and never auto-publishes in this
  slice.
- Only the submitted feed document is fetched. General HTML crawling, arbitrary
  website scraping, media import, geocoding and AI-generated publication prose
  are out of scope.
- RSS 2.0 and Atom 1.0 are supported initially. RSS 1.0/RDF and JSON Feed answer
  `unsupported_feed_format`; they are not silently treated as RSS 2.0.
- iCalendar may later use the same normalized draft/review/publication pipeline;
  it is not implied by this section.

#### 5.15.2 Feed adapter and mapping

`src/feeds` outbound serialization remains independent. A new inbound adapter
uses `rss` 2.1.2 and `atom_syndication` 0.12.10 and emits ClubPub-owned
`NormalizedFeed`/`NormalizedItem` values (ADR 0022). Domain and API types do not
expose parser crate types.

A normalized item contains source identity, original and canonical links,
title, sanitized plain text, publication/update timestamps, categories,
namespace-qualified extension values and a content hash. Raw XML and active
HTML are not stored. HTML is converted deterministically to the plain-text model
of §5.11.4; preview HTML is generated from that text and sanitized. Scripts,
event handlers, external resources and tracking attributes never survive.
Enclosures and other media are ignored in this slice.

The source stores a versioned JSON mapping. Extension selectors match
**namespace URI + local name**, never an XML prefix; core fields use adapter
logical names. An optional attribute selects values such as a link `href`.
Example (illustrative, not a universal preset):

```json
{
  "version": 1,
  "event": {
    "start": [{"namespace": "http://purl.org/rss/1.0/modules/event/", "name": "startdate"}],
    "end": [{"namespace": "http://purl.org/rss/1.0/modules/event/", "name": "enddate"}],
    "location_name": [{"namespace": "http://purl.org/rss/1.0/modules/event/", "name": "location"}]
  },
  "categories": {
    "event": ["Termine", "Events"],
    "note": ["Neuigkeiten", "News"]
  }
}
```

- The first selector that yields a valid value is used. If several selectors
  yield conflicting values, the item needs review instead of silently choosing.
- Mapping `pubDate`, `atom:published` or `dc:date` to event start is allowed only
  as an explicit per-source mapping. Preview displays a warning that publication
  and event times can differ; no preset may do this implicitly.
- A core-field selector is `{"field": "title" | "text" | "link" | "published" |
  "updated"}`. Source status is mapped only explicitly:
  `event.status = {"from": [selector], "scheduled": [], "cancelled": [],
  "postponed": []}` with exact case-folded labels. A cancelled or postponed item
  never creates a new event automatically.
- Category mappings are exact case-folded labels. Keyword or date inference is
  not deterministic classification in this slice.
- Structured event fields may use the old `ev:` module, schema.org XML elements
  or another explicitly mapped namespace. JSON-LD in a linked HTML page is not
  fetched. Coordinates are never geocoded; §5.11.6 still applies.
- Mapping format changes increment `version`. Unknown versions/fields are
  rejected with `invalid_mapping`; additive mapping revisions are migration-
  tested before rollout.

#### 5.15.3 Setup, classification and review

A new source starts `pending` and performs no fetch until preview is requested.
Preview fetches at most the requested number of recent items (default 10,
maximum 25), upserts normalized drafts and returns them. It never publishes and
does not activate polling. Drafts persist so classification survives logout.

Classification precedence is:

1. the owner's current manual decision;
2. an exact per-item/category rule explicitly selected in the mapping;
3. a complete structured event mapping, marked
   `classification_source="structured"`, unless it conflicts with the source
   default;
4. the source default `event` or `note`;
5. an optional AI suggestion, marked `classification_source="ai"`;
6. `unknown` → review.

Matching both an `event` and a `note` category rule is a conflict and gives
`unknown`. A publication-date selector never makes an item structured evidence
of an event; it only fills the start once the kind is `event`. Reconfiguring a
source reclassifies pending drafts the owner has not decided on.

An imported announcement's content is the title, a blank line and the text; the
title is not repeated when the text already starts with it, and no link is
added. Besides the codes of §5.10.6, `validation_errors` may contain
`conflicting_values`, `conflicting_rules`, `structured_conflict`,
`identity_conflict` and `ambiguous_local_time` (the later pass of the repeated
hour at the end of DST, which `EventInput` cannot express).

Automatic eligibility additionally requires that no published field depends on
AI output; `ai_metadata_json` records such contributions even when the kind came
from a default/rule. A conflict between explicit structured fields and the
selected kind, missing required event fields, invalid local times/location,
overlong text, unstable identity or stale approval always produces validation
errors and prevents
automatic publication. Required fields and limits are exactly §5.10.5 and
§5.11.4; text is not truncated silently to make an item fit.

An item draft has `suggested_kind`, `classification_source` (`manual`, `rule`,
`default`, `structured`, `ai`, `unknown`), optional provider confidence, `reviewed_kind`,
`status` (`pending`, `approved`, `ignored`, `published`, `failed`) and normalized
`event` or `note` input. `approved` requires a complete valid draft. Material
source changes reset an unpublished approval to `pending`; published objects
remain unchanged until an approved update is published.

Activation chooses how items already seen during setup are handled:

- `skip`: mark the current baseline ignored with reason `baseline`;
- `review`: leave them pending;
- `publish_approved`: publish every currently approved, valid baseline item and
  leave all others pending.

The source then becomes `active` and schedules its first poll. Manual review and
activation are the only setup actions requiring a session.

#### 5.15.4 Polling, identity and changes

A durable `feed_poll_job` worker polls active sources independently of sessions.
The instance default is 15 minutes; each source may select 5 minutes to 24 hours.
Polling uses jitter, at most 2 global fetches and 1 per host, connect timeout
5 s/total 10 s, and no fetch while its club is suspended.

- Send `User-Agent: ClubPub/<version> (+{base_url})`,
  `Accept: application/rss+xml, application/atom+xml, application/xml, text/xml`
  and `Accept-Encoding: identity`. Accept common XML feed media types
  (`application/rss+xml`, `application/atom+xml`, `application/xml`,
  `text/xml`, any `+xml` type) and a missing or generic type
  (`application/octet-stream`, `text/plain`); an explicit `text/html`,
  `application/xhtml+xml` or any other non-XML media type is refused with
  `feed_parse_failed` before the body is read, and a `Content-Encoding`
  other than `identity` is refused with `feed_fetch_failed`. Otherwise
  sniff only the bounded body to distinguish a feed from HTML, never to
  crawl. The body is streamed and cut at `[feeds] max_response_bytes`
  (`feed_too_large`); `Content-Length` only refuses early, it is never
  trusted. At most one redirect (`301`, `302`, `303`, `307`, `308`) is
  followed by hand, with relative `Location` values resolved and the target
  re-validated like the first URL (URL rules, domain block, §5.12 address
  checks); a second redirect is a permanent `feed_fetch_failed`. URL rule
  violations answer `invalid_feed_url`; network errors, timeouts, `408`,
  `425`, `429`, `5xx` and blocked or address-refused targets answer
  `feed_fetch_failed` – retryable only for the network/timeout/`408`/`425`/
  `429`/`5xx` cases.
- Store ETag/Last-Modified when supplied and use conditional GET. `304` schedules
  the next poll without changing items. Feed `ttl`/syndication hints may increase
  but never decrease the source's selected minimum interval.
- Retry network errors, `408`, `425`, `429` and `5xx` with capped exponential
  backoff (1 min, 5 min, 15 min, 1 h, 6 h, 24 h), honouring `Retry-After` up to
  24 h. Other `4xx`, invalid mappings and malformed feeds become source `error`
  after the applicable retry and stop automatic publication until reviewed.
- A successful poll clears the error streak. Failure/recovery and review
  notifications use the durable mail queue, at most one failure mail per incident
  and one review digest per 7 days; response bodies and URLs with credentials are
  never logged.

Identity is determined in this order:

1. Atom `id` or RSS `guid` as an opaque value (`id:<value>`), regardless of
   `isPermaLink`;
2. otherwise the canonical alternate link (`url:<normalized URL>`);
3. otherwise a weak hash of source URL, title, publication timestamp and content
   (`weak:<sha256>`).

Strong identity keys are unique per club across all its sources, preventing a
second feed from replaying the same item. Weak keys are unique only per source,
are labelled `identity_strong=false` and never auto-publish. A parser-generated
random UUID is never used as identity. Recurring events with different strong
IDs remain distinct; the same ID with a changed start is an update.

The content hash covers normalized title/text/link/categories/mapped fields, not
XML formatting. Same identity + same hash is a no-op. Same identity + a new hash
updates the draft. For a published item:

- automatic mode may apply a valid deterministic update through §5.11.3, with
  the existing event coalescing and strictly increasing `updated`;
- every other change becomes `pending` review and leaves the published version
  untouched;
- changing `event` ↔ `note` or deleting requires explicit owner action.
  Automatic kind changes and deletes are forbidden. Cancellation/postponement is
  accepted only from an explicit source status mapping and follows the normal
  event lifecycle.

Automatic publication happens only from a poll, only in the **same
transaction** as the upsert that stores the item, and only when the source is
`active`, `publish_policy = "automatic"`, the classification is
`auto_eligible`, `reviewed_kind` is NULL and `classification_source` is not
`manual`, and the upsert either created the item or updated an item whose
previous status was `published` (a valid deterministic update; a cancellation
or postponement of an existing event is allowed when `StatusChange` is the
only blocker). An item that was already pending when the source was activated
therefore never publishes by itself, and a cancelled or postponed item never
creates a new event automatically. A crash cannot leave an item that is
silently skipped later: the publication commits or rolls back with the upsert.

An item disappearing from a feed window changes nothing and supplies no status
inference; there is no automatic deletion from feed absence.

#### 5.15.5 Transactional publication and lifecycle

One internal `FeedPublisher` serves worker and API requests. For each item it
validates the current source revision and draft, then in **one SQLite
transaction** writes the item state, event/note mutation, origin mapping and all
outbox/delivery jobs. Existing event/note domain functions gain transactional
variants rather than duplicating federation rules.

- First publication creates the normal Event or Note and relay/follower jobs.
- An approved changed draft for an already published item updates that object;
  it never creates a second object. `Update{Note}` is included in F-11 and uses
  the same coalescing principle as events.
- A crash retries with the stored object UUID and origin mapping. Unique source
  identity plus the transaction prevents duplicate local objects/jobs; existing
  ActivityPub id deduplication protects remote servers.
- If the reviewed kind differs from the published `object_type`, publication is
  refused with `invalid_state`: the owner deletes the published object
  themselves and decides the new kind explicitly. If the published object was
  deleted in ClubPub, the item is set to `ignored` with reason
  `object_deleted` and is never created again, even while the feed still lists
  it. On an event update a field that disappeared from the feed is cleared
  (`Some("")` semantics of §5.10.5), not kept; the end time is cleared the
  same way.
- Suspending a club pauses its sources and creates no deliveries. Unsuspending
  does not replay a backlog: sources remain paused until the owner resumes and
  chooses how to handle current items.
- The owner may pause an `active` source (§5.15.6). In one transaction the
  source becomes `paused`, `next_poll_at` is cleared and its pending poll job is
  deleted, claimed or not. A poll already in flight may finish its request, but
  while the source is `paused` it writes no draft, publishes nothing and
  schedules no further poll. Drafts, failure state and cache validators are
  kept. Nothing resumes the source automatically; the owner resumes it with
  `activate`, whose `existing` choice covers the drafts already stored. Entries
  that appeared in the feed while it was paused are not stored yet: the first
  poll treats them as new items under `publish_policy`, unless the owner runs
  `preview` before `activate`, which stores them (up to
  `max_preview_items`) so that `existing` covers them too.
- Pausing/deleting a source never deletes already published events/notes. Source
  deletion removes pending payloads but retains minimal origin tombstones while
  published objects/tombstones exist, so re-adding a feed cannot replay them.
- Club deletion purges sources, drafts, jobs and origin mappings with the club.

#### 5.15.6 Club API

All routes use §5.10 authentication, club isolation, CSRF, paging, error envelope
and generated OpenAPI. Another club's source/item answers `404`. The reference
UI is a client only; no UI route or provider credential appears here.
With `[feeds] enabled = false` every route of this section answers
`404 not_found` and the OpenAPI document omits them; `GET /api/v1/instance`
then reports `feeds: {enabled: false, max_sources_per_club}` (the `ai` part
follows with §5.15.8). A suspended club gets `403 club_suspended` on every
write; only an `active` club may preview, activate or publish.

| Method, path | Purpose |
|---|---|
| `GET`, `POST /api/v1/me/feed-sources` | List/create sources; create starts `pending` and does not fetch |
| `GET`, `PATCH`, `DELETE /api/v1/me/feed-sources/{id}` | Read, reconfigure or delete; configuration changes return the source to `pending` |
| `POST /api/v1/me/feed-sources/{id}/preview` | `{limit?}` (1 to `[feeds] max_preview_items`, default 10; outside → `422`); fetch/upsert recent drafts without publishing or activating; at most one preview per source every 10 s (in memory), else `429` with `Retry-After`; a fetch/parse failure answers `422 validation_failed` with `fields.url` = the code and records the code on the source without changing its status |
| `POST /api/v1/me/feed-sources/{id}/activate` | `{existing: "skip" \| "review" \| "publish_approved"}`; start durable polling; an `active` source → `409 invalid_state` |
| `POST /api/v1/me/feed-sources/{id}/pause` | Stop polling (§5.15.5); only an `active` source, else `409 invalid_state` (also when already `paused`, and for `pending` and `error`, which are not polled anyway); no body; answers `200` with the `paused` source. Resume with `activate` |
| `POST /api/v1/me/feed-sources/{id}/poll` | Manual poll, rate-limited to once per source per minute (in memory), else `429` with `Retry-After`; only an `active` source, else `409 invalid_state`. Pulls an existing unclaimed pending job forward to now or creates one – a claimed job is not disturbed – and answers `202` with the source |
| `GET /api/v1/me/feed-items?source_id=&status=` | Paged drafts, newest source update first |
| `GET`, `PATCH /api/v1/me/feed-items/{id}` | Read or review `{reviewed_kind, event?, note?, decision}`; decision = `pending`, `approved`, `ignored`. The owner's `event`/`note` replaces the draft and sets `classification_source = manual`; `approved` requires a complete valid draft, else `422` with the field codes (`incomplete_draft` when the draft is missing). An optional `content_hash` that no longer matches → `422` with `content_hash: stale_draft` |
| `POST /api/v1/me/feed-items/{id}/publish` | Publish an approved draft or its approved update; `201` create, `200` update |

`FeedSourceInput`: `url`, `default_kind`, `publish_policy` (`review` /
`automatic`), `mapping`, `poll_interval_seconds`, `ai_assistance` (default
`false`), `ai_notice_version?` (required when AI is requested) and the current
`terms_version`. URLs are absolute HTTPS without userinfo; §5.12 address/domain
rules apply.

`FeedSource`: `id`, `url`, `status` (`pending`, `active`, `paused`, `error`,
`deleted`), `default_kind`, `publish_policy`, `mapping`, `poll_interval_seconds`,
`ai_assistance`, `terms_version`, `last_polled_at?`, `last_success_at?`,
`consecutive_failures`, `last_error: {code, at}?`, pending/approved counts and
timestamps. Secrets and
raw response bodies are never returned.

`FeedItem`: `id`, `source_id`, `external_id`, `identity_strong`, `source_url`,
`title`, plain `content`, generated `content_html`, `source_published_at?`,
`source_updated_at?`, `categories`, `content_hash`, `suggested_kind`,
`classification_source`, `reviewed_kind?`, `status`, `event?`, `note?`,
`validation_errors: [{field, code}]`, `object_type?`, `object_uuid?`,
`first_seen_at`, `last_seen_at`. AI metadata contains provider/model/prompt and
notice versions, never a key or raw prompt/response.

New field/error codes are `invalid_feed_url`, `unsupported_feed_format`,
`invalid_mapping`, `incomplete_draft`, `stale_draft`, `feed_fetch_failed`,
`feed_parse_failed`, `feed_too_large`, `ai_not_enabled` and `outdated` for an
AI notice version. Fetch/parse failures are normally represented on the source
or item so a UI can render them without losing the review queue.

#### 5.15.7 Configuration, security, retention and export

Optional configuration, feature-disabled by default (§5.7.2):

```toml
[feeds]
enabled = false
poll_interval_seconds = 900
max_sources_per_club = 3
max_preview_items = 25
max_response_bytes = 1048576
max_items_per_poll = 100

# Optional; absent means no AI capability. The operator must also complete
# the legal/provider review in §5.15.8 before setting enabled = true.
[feeds.ai]
enabled = false
provider = "openai_compatible"
provider_name = "Example inference provider"
endpoint = "https://inference.example/v1/chat/completions"
model = "..."
api_key_env = "CLUBPUB_FEED_AI_API_KEY"
notice_path = "feed-ai-notice.md"
provider_privacy_url = "https://inference.example/privacy"
request_timeout_seconds = 20
max_items_per_day = 1000
```

Configuration validation enforces 5 minutes ≤ `poll_interval_seconds` ≤ 24 hours,
1 ≤ `max_preview_items` ≤ 25, 64 KiB ≤ `max_response_bytes` ≤ 1 MiB and
1 ≤ `max_items_per_poll` ≤ 100. AI responses are capped at 64 KiB. The API key
environment variable must be present when AI is enabled; missing configuration
aborts startup rather than silently disabling a club's chosen source.

Feed fetches reuse §5.12: HTTPS/port 443, no URL credentials, blocked-domain
checks, DNS resolution and pinning through `SafeResolver`, private/loopback /
link-local/CGNAT/ULA/multicast/unspecified refusal, at most one revalidated
redirect, bounded streaming response and no browser requests. `debug` has the
same narrow meaning as elsewhere. XML/HTML parser limits, entity/DOCTYPE tests,
per-source/per-host rate limits and cost caps are mandatory. Source URLs may
contain sensitive query values; `url_hash` is the SHA-256 of the full URL and
logs store only that hash, never the full URL.

Raw feed documents and raw AI payloads are not retained. Source configuration is
kept while the club exists. Unpublished item payloads are kept 90 days after
`last_seen_at`, then purged. Published normalized drafts and origin mappings live
as long as the object/tombstone so updates remain possible; source deletion
reduces them to the minimal origin tombstone. An origin mapping is removed
only when its object tombstone has been purged (90 days, §5.13.2) **and**
the item was last seen more than 90 days ago; while the feed still lists
the item (`last_seen_at` within 90 days) the mapping is kept, so the feed
cannot bring back an object that was deleted in ClubPub. A `deleted` source
without items is removed. Done poll jobs are purged after
24 h and failed jobs after 7 days. Source/item configuration, reviews, AI notice
acceptance and origin links are included in `GET /api/v1/me/export`; third-party
provider raw payloads are not. Retention details are added to §5.13.2.

#### 5.15.8 Optional AI classification and legal/privacy gate

AI is an internal `ClassificationProvider` port, not an API key held by a UI.
The provider receives only a bounded plain-text title/excerpt, categories and a
strict target schema. Author email addresses, media, tracking parameters and
precise coordinates are excluded by default. The endpoint uses HTTPS, a timeout,
bounded response, rate/cost limits and a circuit breaker; its key is read only
from `api_key_env`.

Provider output is untrusted data: no tools, URL fetching or code execution;
strict JSON schema, enum/range/length checks and deterministic validation are
mandatory. Feed text must not be able to change instructions. Timeout/error or
invalid output falls back to the deterministic classification or review. Drafts
record provider/model/prompt/notice versions and `classification_source="ai"`
when AI supplied the kind; `ai_metadata_json` also records AI-supplied fields.
Raw prompts, responses, feed bodies and keys are not logged. Every AI-assisted
draft remains `pending` even when the source is `automatic`. A changed notice
version invalidates the club's AI opt-in and returns affected sources to
`pending` until the current version is accepted.

Before per-club opt-in, the API serves the operator's just-in-time notice from
`notice_path`; its version is the first 12 hex digits of the file's SHA-256, as
for the terms. The notice covers: controller and roles, purpose/lawful basis,
source and data categories, provider/subprocessors as recipients, regions and
transfer safeguards,
retention/deletion, rights, and any automated-decision information required by
the operator's assessment. The accepted version is stored on the source.

*Not legal advice.* Public feed content can still contain personal data. GDPR
Articles 13/14 transparency, Article 6 lawful basis, Article 28 processor terms,
Chapter V transfers and a risk-based Article 35 DPIA assessment must be reviewed
for the actual deployment; Article 22 and copyright/feed terms also need
consideration. AI Act Article 50 depends on intended purpose/output, especially
AI-generated public-interest text without human review. Slice 1 therefore does
not generate prose and keeps AI-derived drafts under human editorial control.
AI stays disabled until the Q-06 operator/lawyer/DPO review is complete; the
deterministic feature does not depend on that review. See
[`feed-import-research.md`](feed-import-research.md) for sources.

## 6. Sources

- [GoToSocial documentation](https://docs.gotosocial.org/en/)
- [superseriousbusiness/activity](https://codeberg.org/superseriousbusiness/activity)
- [superseriousbusiness/httpsig](https://pkg.go.dev/code.superseriousbusiness.org/httpsig)
- [GoActivityPub at NLnet](https://nlnet.nl/project/GoActivityPub/)
- [activitypub_federation (Rust)](https://docs.rs/activitypub_federation)
- [Mobilizon ActivityPub documentation](https://docs.mobilizon.org/5.%20Interoperability/1.activity_pub/)
- [Mobilizon source](https://framagit.org/framasoft/mobilizon) – converter `event.ex`, `actor.ex`, `address.ex`; `transmogrifier.ex`, `relay.ex`, `refresher.ex`, `node_info.ex`, `web_finger.ex`, `events.ex`, `categories.ex` (read at 5.3.0, 2026-11)
- [Mastodon ActivityPub documentation](https://docs.joinmastodon.org/spec/activitypub/) and [security](https://docs.joinmastodon.org/spec/security/)
- [Mastodon source](https://github.com/mastodon/mastodon) – `status_parser.rb`, `signed_request.rb`, `process_account_service.rb`, `delivery_failure_tracker.rb`, `delivery_worker.rb`
- [Lemmy federation queue](https://github.com/LemmyNet/lemmy) – `crates/apub/send/src/worker.rs`
- [Gancio source](https://framagit.org/les/gancio)
- [FEP-8a8e](https://fediverse.codeberg.page/fep/fep/8a8e/), [FEP-2677](https://codeberg.org/fediverse/fep/src/branch/main/fep/2677/fep-2677.md), [FEP-2c59](https://codeberg.org/fediverse/fep/src/branch/main/fep/2c59/fep-2c59.md)
- [W3C ActivityPub](https://www.w3.org/TR/activitypub/)
- [draft-cavage-http-signatures-12](https://datatracker.ietf.org/doc/html/draft-cavage-http-signatures-12)
- [RFC 5545 iCalendar](https://www.rfc-editor.org/rfc/rfc5545), [RFC 7946 GeoJSON](https://www.rfc-editor.org/rfc/rfc7946)
- [RSS 2.0](https://www.rssboard.org/rss-specification), [RFC 4287 Atom](https://www.rfc-editor.org/rfc/rfc4287), [RSS 1.0 Event module draft](https://web.resource.org/rss/1.0/modules/event/), [Schema.org Event](https://schema.org/Event)
- [rust-syndication/rss](https://github.com/rust-syndication/rss), [rust-syndication/atom](https://github.com/rust-syndication/atom), [feed-rs](https://github.com/feed-rs/feed-rs) (F-11 parser research, 2026-12-18)
- [GDPR](https://eur-lex.europa.eu/eli/reg/2016/679/oj/eng), [EDPB processor opinion 22/2024](https://www.edpb.europa.eu/system/files/documents/2024-10/edpb_opinion_202422_relianceonprocessors-sub-processors_en.pdf), [EDPB AI-model opinion 28/2024](https://www.edpb.europa.eu/news/edpb-opinion-on-ai-models-gdpr-principles-support-responsible-ai_en), [EU AI Act transparency guidelines](https://digital-strategy.ec.europa.eu/en/policies/guidelines-ai-transparency-obligations)
- [OWASP Password Storage](https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html), [OWASP CSRF](https://cheatsheetseries.owasp.org/cheatsheets/Cross-Site_Request_Forgery_Prevention_Cheat_Sheet.html), [NIST SP 800-63B](https://pages.nist.gov/800-63-4/sp800-63b.html)
- [§5 DDG](https://www.gesetze-im-internet.de/ddg/__5.html), [§25 TDDDG](https://www.gesetze-im-internet.de/ttdsg/__25.html), [GDPR](https://eur-lex.europa.eu/eli/reg/2016/679/oj)
- [Predecessor report: Saarland in the Fediverse](https://claude.ai/artifact/XjUDgw7pJtXAysop9TRNF2)
