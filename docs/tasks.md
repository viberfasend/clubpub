# Tasks

Every task refers to its section in `docs/spec.md`. Order per task: check or
extend the spec → test (enable AC-xx from §5.8 or write a unit test) → code.
Status: `[ ]` open, `[~]` scaffold/stub exists or needs alignment with
the current spec, `[x]` done.

## What is open

As of 2026-12-22 (after the merge of release PR v0.3.0); details in the
sections below.

- **Pilot:** interoperability run on a staging instance
  ([#17](https://github.com/viberfasend/clubpub/issues/17), test environment Q-08
  [#23](https://github.com/viberfasend/clubpub/issues/23)); pilot clubs
  ([#18](https://github.com/viberfasend/clubpub/issues/18)); trademark search Q-02,
  operator and legal review Q-06, categories Q-07.
- **MVP rest:** reports and incoming `Flag` with their admin endpoints
  ([#29](https://github.com/viberfasend/clubpub/issues/29), AC-29, M-11).
  `GET /api/v1/admin/mail` ([#30](https://github.com/viberfasend/clubpub/issues/30)) is done.
- **Known deviations** from the spec
  ([#45](https://github.com/viberfasend/clubpub/issues/45)): `null` in event
  `PATCH`; the private key stays after a club deletion was delivered.
- **Feed import:** pilot feeds as fixtures and a four-week pilot run; AI
  suggestions only after Q-12 (AC-37).

## Pilot plan (spec §4.1)

The pilot comes first. Slices in order; each slice is one prompt for the
coding agent and ends with all its acceptance tests green. Items below that
the pilot defers are marked *(MVP)*.

| Slice | Content | Spec | Acceptance |
|---|---|---|---|
| P1 | Receive pipeline, follow/unfollow, remote actors, basic delivery | §5.5.4, §5.5.1, §5.6 | AC-01, AC-09, AC-14 |
| P2 | Events: date/place line, Event object, `GET /e/{uuid}`, Create/Update/Delete, cancel, postpone, coalescing; relay Announce, backfill, relay outbox; club outbox pages | §5.4.3, §5.4.5, §5.5.3, §5.6, §5.11.3 | AC-02, AC-03, AC-04, AC-06, AC-11, AC-12, AC-13 |
| P3 | Announcements (`note`), `GET /n/{uuid}`; `Update{Group}` | §5.4.4, §5.4.1 | AC-18 (rest) |
| P4 | Categories, `/map.geojson`, iCal, RSS | §5.9 | AC-07, AC-08 |
| P5 | SSRF with DNS check, rate limits, clock warning | §5.12 | – (unit + integration tests: `tests/ratelimit.rs`) |
| P6 ([#12](https://github.com/viberfasend/clubpub/issues/12)) | API skeleton, OpenAPI (utoipa), errors, paging, public endpoints, search | §5.10.1, §5.10.3, §5.10.5, §5.10.6 | AC-17 (done) |
| P7 ([#13](https://github.com/viberfasend/clubpub/issues/13)) | Accounts without registration: `account`, `session`, Argon2id, login/logout/me, lockout, CSRF; club endpoints (profile, events, notes, password, export) – done; location rules | §5.10.2, §5.11.2, §5.11.6, §5.13 | AC-20, AC-21, AC-22, AC-23, AC-24 (all enabled) |
| P8 ([#14](https://github.com/viberfasend/clubpub/issues/14)) | CLI subcommands (`serve`/`healthcheck`/`backup`/`admin create`/`club …`/`domain-block …`), audit log, moderation effects, `[legal]` + terms, retention job, graceful shutdown – done (reports/Flag deferred, §4.1; admin API built ahead of the MVP, #30) | §5.7.1, §5.11.5, §5.13 | AC-26, AC-27, AC-28 (enabled) |
| P9 ([#15](https://github.com/viberfasend/clubpub/issues/15)) | Container image (HEALTHCHECK, non-root), release workflow (musl x86_64/aarch64, GHCR multi-arch), `deploy/` files, `docs/install.md` – done | §5.7.4, §5.7.5 | AC-10 (enabled; stopwatch run manual) |
| P10 | Release automation: Conventional Commit PR title check, release-plz release PR and tag, release notes from the tag's CHANGELOG section (ADR 0018) – done; tags are pushed by an admin, without a release App (ADR 0021), and the release PR is opened on demand (ADR 0023). v0.1.0 and v0.2.0 are released. Since ADR 0025 merging the release PR releases; no tag is pushed by hand | §5.7.5 | – |
| UI ([#16](https://github.com/viberfasend/clubpub/issues/16)) | Reference UI (`viberfasend/clubpub-web`), pilot pages per §4.1 – done, plus registration, password reset, admin and feed pages | §5.10.4, §4.1 | – |
| Staging ([#17](https://github.com/viberfasend/clubpub/issues/17)) | Interoperability protocol steps 1, 2, 5–10 on staging | §5.8.1 | AC-01–AC-06 (real servers) – open |

Deferred to the MVP and still open: the report form and `Flag` handling
(AC-29) and `GET /admin/mail`. Everything else that was deferred – registration
and approval (AC-19), host health (AC-15), reactions (AC-16), inbox items
(AC-05, AC-25), mails and password reset (AC-31 partly) and the admin API – was
built ahead of the MVP.

## Revision 4: region- and language-neutral core (spec §5.14, ADR 0017)

Before the API slices (P6, P7), so new code is neutral from the start.

- [x] `[instance] language` (`en`, `de`; unknown = config error via `locale::Locale`), neutral defaults (`UTC`, no region/country/bbox), `postal_code_pattern` (validated regex at load) – §5.7.2, §5.14
- [x] Locale modules `en` and `de` (`src/locale/`): date/place line, status prefixes, category labels, RSS title dates, built-in self-declaration; used everywhere – §5.4.3, §5.9.5, §5.9.6, §5.11.1
- [x] `contentMap` key and `inLanguage` from the instance language; `addressRegion`/`addressCountry` only when configured – §5.4.3, §5.4.4, §5.14
- [x] Feed routes renamed to `/map.geojson`, `/events.ics`, `/events.rss` (no aliases); English `[web]` defaults; `Config::reserved_slugs()` = §5.3 fixed list + first `[web]` path segments (enforced at registration, P7) – §5.2, §5.3, §5.7.2
- [x] `legal_form` `registered`/`unregistered` – migration 6 (`20261217000000_revision6_legal_form.sql`, maps `ev`/`nev`, rebuilds the table, neutral `instance.default_timezone` default `'UTC'`) – §5.3, §5.14
- [x] `[legal] declaration_path` – §5.11.1 (`[legal]` section with terms_path/declaration_path; built-in locale text as fallback)
- [x] Neutral `config.example.toml` (Saarland values as commented examples); the demo stack that used them was removed later (§0.2, 2026-12-15) – §5.14

## 0. Scaffold and housekeeping

- [x] Project scaffold, licence, CI, Dockerfile – §2.2, ADR 0002–0006
- [x] Health endpoint `GET /healthz` – §5.2
- [x] First schema: `instance`, `actor`, `event`, `follower`, `delivery_job` – §5.3
- [x] WebFinger: resolve `acct:slug@domain` to active actors [Conv] – §5.2
- [x] Automate dependency licence check (`cargo deny`, `deny.toml`, CI job) – §2.2, ADR 0003
- [x] Harden CI for pull requests from forks: SHA-pinned actions, least-privilege tokens, workflow lint (actionlint, zizmor), hidden-character check (`scripts/check-hidden-chars.py`), dependency review, CodeQL, OpenSSF Scorecard – §2.2, ADR 0003; CONTRIBUTING.md
- [x] Declare an MSRV (`rust-version = "1.94"` in `Cargo.toml`, set by sqlx 0.9) and add a cheap MSRV CI check (`msrv` job: `cargo check` with 1.94.0) – §2.2
- [ ] Re-check RUSTSEC-2023-0071 ([#37](https://github.com/viberfasend/clubpub/issues/37)) (rsa, Marvin attack) when rsa 0.10 is stable – `deny.toml`
- [x] Evaluate replacing `chrono`/`chrono-tz` ([#38](https://github.com/viberfasend/clubpub/issues/38)) (flagged unmaintained) with `jiff` – decided via ADR 0024: defer migration, re-evaluate when `activitypub_federation` drops `chrono` – `deny.toml`
- [ ] Q-02 trademark search ([#19](https://github.com/viberfasend/clubpub/issues/19)); Q-06 operator ([#21](https://github.com/viberfasend/clubpub/issues/21)); Q-07 categories ([#22](https://github.com/viberfasend/clubpub/issues/22)); Q-08 interop test environment ([#23](https://github.com/viberfasend/clubpub/issues/23)) – §0.3
- [x] Verify the Docker build and the static musl binary ([#15](https://github.com/viberfasend/clubpub/issues/15)); `HEALTHCHECK` via `clubpub healthcheck`; `release.yml` checks static linking, architecture and version of the binaries – §2.2, §5.7.1
- [x] Remove HTML, templates and embedded static files from the backend
      (`templates/`, `static/`, `web::assets`, `web::templates`, `askama`,
      `rust-embed`); they move to the web UI repository – ADR 0009, §2.2
- [x] Introduce a `domain` layer between API/federation and `db` ([#32](https://github.com/viberfasend/clubpub/issues/32)): all direct `sqlx::query*` calls in `src/api/`, `src/federation/` and `src/delivery/` moved into `src/domain/` (PRs #108, #109); `tests/domain_isolation.rs` guards it; remaining `db::` helper calls from handlers are Phase 3 (Postgres) – ADR 0009
- [x] Migration 3: receive pipeline tables (`remote_actor`, `received_activity`,
      `inbox_queue`, `domain_block`), `follower.inbox`/`shared_inbox`,
      `delivery_job.activity_id`/`host` – §5.3
- [x] Migration 2: actor part done (status values, new columns, nullable
      `private_key_pem`, `instance.default_timezone`, relay row created at
      startup); the remaining tables/columns of §5.3 followed with their
      features (only `report` is open, #29) – §5.3
- [x] Startup order: `domain` guard against the instance row, pre-migration
      backup (`pre-migrate-{last_migration}-{ts}.sqlite`, mode 0600),
      migrations, instance row sync from `[instance]` (`db::startup`) – §5.3, §5.7.1, §5.7.5 → **AC-30**

## 1. MVP features (§4)

### F-01 Club as Group actor, followable from Mastodon and Mobilizon – §5.2, §5.4.1, §5.5

- [x] Group object per §5.4.1 incl. revision 3: `location` for coordinates
      or address (`name` = address line, `address` as `PostalAddress` with
      region/country), `@context` with `sensitive` and `webfinger` – §5.4.1
- [x] RSA 2048 key pair on actor creation (`db::actors::insert_club`) – §5.3
- [x] `GET /v/{slug}`: `303` to `[web] club` for browsers; `404` for
      unknown/pending/rejected; suspended → `403` without `Tombstone`
      (revision 3), deleted → `410` with `Tombstone` – §5.2 → **AC-18** (partly)
- [x] Status table of §5.2 for all routes under `/v/{slug}` (actor, outbox,
      followers, following, feeds, inbox `POST`) – §5.2 → **AC-26** (partly)
- [x] WebFinger: `profile-page` link to the web UI, `self` link type exactly
      `application/activity+json`, `404` also for rejected/deleted – §5.2
- [x] NodeInfo: `Content-Type: application/json` for the links document, FEP-2677
      relay link, `openRegistrations` from `[instance]` – §5.2 → **AC-11** (partly)
- [x] Followers/following with `totalItems` only – §5.2
- [x] Receive pipeline steps 1–8 for club, shared and relay inbox – §5.5.4 → **AC-09**, **AC-14** (enabled)
- [x] `received_activity`, `inbox_queue` and its worker (retries 1 min/5 min/15 min/1 h, then failed) – §5.5.4, ADR 0010
- [x] `Follow` → `Accept` (embedded Follow), store follower; `Undo{Follow}` – §5.5.1 → **AC-01** follow part (enabled), **AC-04** open
- [x] Outbox pages with `Create{Event|Note}`, newest `published` first across both – §5.4.5 → **AC-04** (enabled)
- [x] `remote_actor` cache, `Update{actor}`, self-`Delete` of actors – §5.5.1
- [x] `http_signature_compat(true)`, `signed_fetch_actor` = relay, `UrlVerifier`
      with the `domain_block` list – §5.5.4, §5.12
- [x] SSRF protection with DNS pinning: `SafeResolver` (reqwest `dns::Resolve`)
      drops forbidden addresses and fails when none is left; used by the
      delivery client and the library's client (`federation::verifier`,
      `federation::fetch_client`) – §5.12 (P5)
- [x] `Update{Group}` on profile change (`domain::club::update_club_profile`, id `{actor id}#update-{unix_ms}`, unique per change; category-only changes are local-only) – §5.4.1, §5.4.5, §5.10.5
- [x] `audit_log` table (migration 8) – CLI moderation writes entries with `detail = 'cli'`, API entries `detail = 'api'` with the acting account; `legal_form`/`register_nr`/`register_court` changes are recorded with the old and new values (action `register change`) – §5.10.5, §5.11.5, §5.3

### F-02 Events – §5.4.3, §5.6, §5.11.3

- [x] Event struct per §5.4.3 (summary line, Mobilizon fields, mapping, floats) – §5.4.3 → **AC-12** (enabled)
- [x] German date/place line formatter (4 time cases, status prefixes, DST-safe) – §5.4.3, §5.11.4
- [x] `GET /e/{uuid}`: AS2, `303`, `410` with Tombstone, full §5.2 status table – §5.2 → **AC-13** (enabled)
- [x] `Create`/`Update`/`Delete{Event}` as domain functions (`domain::events`), cancel, `sequence`, coalescing via `federate_after` (worker calls `process_due_federation` each poll) – §5.6, §5.11.3, §5.4.5 → **AC-02**, **AC-06** (enabled); **AC-24** open (needs the API)
- [x] Event state table, `DomainError::InvalidState` (API maps to `409 invalid_state` later) – §5.11.3, §5.10.6
- [x] Postponing with `previous_start_time` / `previousStartTime` (FEP-8a8e) – §5.4.3
- [x] Location rules: `bbox` check and group-wise club fallback; `address_source`/`coordinates_source` are computed when the API answers, not stored – §5.11.6
- [x] Delivery worker: jobs, classification, retry schedule, claiming,
      cleanup, sharedInbox bundling – §5.6, ADR 0004 → **AC-15** (enabled)
- [x] `host_health` (Q-03; [#31](https://github.com/viberfasend/clubpub/issues/31)): migration 9, `db::hosts`, degraded/probe/unavailable/recovery in `delivery::worker`, inbound recovery in the receive pipeline, retention – §5.6, ADR 0013 → **AC-15** (enabled); `GET /api/v1/admin/hosts` built with the admin API ([#30](https://github.com/viberfasend/clubpub/issues/30))

### F-03 Announcements – §5.4.4 (editing: see F-11)

- [x] Table `note` (migration 5) – §5.3
- [x] `Create{Note}`, `Delete{Note}` as domain functions (`domain::notes`), `GET /n/{uuid}` with the §5.2 status table – §5.4.4, §5.2, §5.11.3

### F-04 Map data – §5.9

- [x] `GET /map.geojson` with filters (§5.9.1 params, §5.9.2 window), FeatureCollection per §5.9.3, strong ETag/304 – `src/feeds/geojson.rs` → **AC-07** (enabled)
- [x] Categories enum with German labels and Mobilizon ids – §5.9.6
- [x] Shared §5.9.1 query parameters + §5.9.2 selection (`src/feeds/mod.rs`, `src/db/feeds.rs`)
- [x] Map and list in the reference UI (UI repository; [#16](https://github.com/viberfasend/clubpub/issues/16)) – §5.10.4

### F-05 Feeds – §5.9.4, §5.9.5

- [x] iCal global (`/events.ics`) and per club (`/v/{slug}.ics`), serialized by hand (ADR 0016), default window today−30d..today+365d, ETag/304 – `src/feeds/ical.rs` → **AC-08** (enabled)
- [x] RSS global (`/events.rss`) and per club (`/v/{slug}.rss`), serialized by hand (ADR 0016), events+notes newest first, ETag/304/Last-Modified – `src/feeds/rss.rs`

### F-06 Inbox – §5.5.2

- [x] `inbox_item` (unique per activity and club; [#28](https://github.com/viberfasend/clubpub/issues/28)) with routing against all active clubs, sanitizing and the 10 000-character limit, `Update{Note}`/`Delete`, purges – §5.5.1–§5.5.2, §5.11.4 → **AC-05**, **AC-25** (enabled)
- [x] `object_reaction` (migration 10, `db::reactions`), `Like`/`Announce`/`Undo` in the inbound worker, counters recounted per change, purge on actor self-`Delete`, object deletion and club purge ([#28](https://github.com/viberfasend/clubpub/issues/28)) – §5.5.1 → **AC-16** (enabled)
- [x] Inbox endpoints `GET`/`PATCH`/`DELETE /api/v1/me/inbox` with `?unread=true`, AC-23 isolation, OpenAPI, export ([#28](https://github.com/viberfasend/clubpub/issues/28); the report endpoint stays open for #29) – §5.10.3, §5.10.5
- [x] Reply to a public inbox item, `POST /api/v1/me/inbox/{id}/reply` (migration 16): `Note` with `inReplyTo` and `Mention`, delivered to the author too – §5.5.2, §5.4.4, §5.6, §5.10.3 → **AC-40** (enabled)

### F-07 Registration and accounts – §5.11.1, §5.11.2

- [x] `account`, `session` (migration 7); `token`, `pending_mail` – §5.3 (with the MVP features they belong to)
- [x] Register, verify email, approve, reject ([#26](https://github.com/viberfasend/clubpub/issues/26)) – §5.11.1 → **AC-19** (enabled)
- [x] Argon2id (m=47104,t=1,p=1), login, lockout, logout – §5.11.2 → **AC-20**, **AC-21** (enabled)
- [x] CSRF check for the API – §5.10.2 → **AC-22** (enabled)
- [x] Mail sending via SMTP (`lettre`, ADR 0019) or `pending_mail`, durable `mail_job` queue with retries (1/5/24 min) and a mail worker beside the delivery worker; mails M-01 to M-12 in both locales – §5.11.1, §5.11.7 → **AC-31** (enabled partly; the report trigger follows in [#29](https://github.com/viberfasend/clubpub/issues/29))
- [x] Email change via `change_email` token (`PUT /me/email`, `POST /auth/verify-email`, M-01/M-09/M-12) and password reset (`POST /auth/password/forgot`, `POST /auth/password/reset`, M-07/M-08, reset request limit 3 per address per hour) ([#27](https://github.com/viberfasend/clubpub/issues/27)) – §5.10.3, §5.10.5, §5.11.2, §5.11.7
- [x] Login lockout per email address and per IP (in memory, SHA-256 keys) – §5.11.2 → **AC-20** (enabled)
- [x] Terms of use: `[legal] terms_path`, `GET /api/v1/terms`, `terms_version` – §5.13
- [x] `clubpub admin create`, `clubpub admin reset-password` (one-time reset link, audit entry) – §5.7.1, §5.11.1, §5.11.2

### F-08 Moderation – §5.11.5

- [x] `domain_block`, `audit_log` tables; `report` deferred with the report form (§4.1) – §5.3
- [ ] Visitor and club reports, incoming `Flag`, optional forwarding ([#29](https://github.com/viberfasend/clubpub/issues/29)) – §5.11.5 → **AC-29**
- [x] Suspend/unsuspend via CLI (`domain::moderation`), club state table, no deliveries while suspended – §5.11.5 → **AC-26** (enabled)
- [x] Delete club via CLI with `Delete{Group}` delivery jobs + purge, slug reserved – §5.11.5 → **AC-27** (enabled)
- [x] Domain blocks via CLI: inbound 403, pending jobs failed, followers/inbox items removed, audit entries – §5.11.5, §5.12 → **AC-28** (enabled)
- [x] Admin API: stats, clubs list/detail, approve/reject, suspend/unsuspend/delete, domain blocks, hosts, audit log; admin guard, one audit entry per action (reports/resolve and mail are open: [#29](https://github.com/viberfasend/clubpub/issues/29), [#30](https://github.com/viberfasend/clubpub/issues/30)) – §5.10.3, §5.10.5 ([#30](https://github.com/viberfasend/clubpub/issues/30), [#26](https://github.com/viberfasend/clubpub/issues/26)) → **AC-23**, **AC-26**, **AC-27**, **AC-28** (API variants enabled)

### F-09 Relay – §5.4.2, §5.5.3

- [x] `GET /relay` – `Application` per §5.4.2, `303` to `[web] base_url` for
      browsers – §5.2
- [x] `POST /relay/inbox` – §5.2, §5.5.4 (receive pipeline)
- [x] Relay `Follow` → `Accept` and backfill (one `Announce` per upcoming public event); `Announce` by URI for new events – §5.5.3 → **AC-03**, **AC-11** (enabled)
- [x] `/relay/outbox` (paged Announces), `/relay/followers` (`totalItems`), `/relay/announces/{uuid}` (Announce / `410` Tombstone) – §5.2, §5.4.5

### F-10 Client API – §5.10

- [x] API skeleton: error format (§5.10.6 JSON), paging, OpenAPI via utoipa 5 + utoipa-axum 0.1.3 (ADR 0015), 64 KiB body limit – `src/api/mod.rs` → **AC-17** (enabled)
- [x] Public endpoints `/api/v1/instance`, `/categories`, `/clubs…`, `/events…`, `/notes…` with §5.9.1 selection and `q` search – `src/api/public.rs` – §5.10.3, §5.10.5
- [x] Club endpoints `/api/v1/me/*` (club, events incl. cancel, notes, password, export) – `src/api/me.rs` – §5.10.3 → **AC-23**, **AC-24** (enabled)
- [x] Admin endpoints except reports/resolve and mail ([#30](https://github.com/viberfasend/clubpub/issues/30)) – §5.10.3
- [x] `GET /api/v1/admin/mail`: show `pending_mail` to the admin ([#30](https://github.com/viberfasend/clubpub/issues/30)) – §5.10.3, §5.11.1
- [x] List the public club, event and note routes in the OpenAPI document; the document comes from the router's registry and the AC-17 test checks routed = documented ([#85](https://github.com/viberfasend/clubpub/issues/85)) – §5.10.1 → **AC-17**
- [x] Payloads and error codes per §5.10.5, §5.10.6; JSON Merge Patch on `PATCH /me/club`; search `q` – §5.10
- [x] Data export `GET /api/v1/me/export` (at most once per hour) – §5.13

## 2. Operations and security – §5.7, §5.12, §5.13

- [x] Configuration: `[instance]` (incl. `description`, `bbox`) and `[web]`
      (incl. `login`, `forgot_password`, `admin_club`, `admin_reports`,
      `base_url` = `{base_url}` exactly, `{id}` template) done; `[limits]`
      (delivery concurrency, `inbox_per_minute_per_ip`, `trusted_proxies`)
      done (P5); `[legal]`, `[backup]`, `[smtp]` and `[feeds]` done – §5.7.2
- [x] Subcommands `serve`, `healthcheck`, `backup`, `admin`, `club`, `domain-block`, `mail test` ([#14](https://github.com/viberfasend/clubpub/issues/14)) – §5.7.1
- [x] Graceful shutdown with workers ([#14](https://github.com/viberfasend/clubpub/issues/14)) – §5.7.1
- [x] Rate limiting and trusted proxies: in-memory token bucket per client
      IP (`[limits] inbox_per_minute_per_ip`), 10 failed signature checks per
      10 min → 429 for 10 min, 600/min per signing domain; client IP from
      `ConnectInfo` or `X-Forwarded-For` behind `trusted_proxies`
      (`ratelimit.rs`, tests in `tests/ratelimit.rs`) – §5.12 (P5)
- [x] SSRF-safe HTTP client for fetches and deliveries – §5.12 (P5)
- [x] Retention jobs (§5.13 table; [#14](https://github.com/viberfasend/clubpub/issues/14))
- [x] `docs/install.md` with Caddyfile and systemd unit (Docker and no-Docker paths) – §5.7.4 → **AC-10** (enabled)
- [x] Clock check at startup (warning) – §5.12 (P5)
- [x] Response headers `X-Content-Type-Options: nosniff`,
      `Referrer-Policy: no-referrer` on all backend responses – §5.12 (P5)
- [x] Releases: CHANGELOG, musl binaries, checksums; backups with mode `0600` ([#15](https://github.com/viberfasend/clubpub/issues/15)) – §5.7.5
- [ ] Interop protocol run on staging (record in `docs/interop/`, to be created; [#17](https://github.com/viberfasend/clubpub/issues/17)) – §5.8.1

## 3. Acceptance criteria → tests (§5.8)

| AC | Test in `tests/acceptance.rs` | Status |
|---|---|---|
| AC-01 | `ac01_mastodon_finds_club_via_webfinger_and_fetches_actor` and `ac01_mastodon_finds_club_via_search_and_can_follow` | enabled (both tests) |
| AC-02 | `ac02_new_event_appears_within_one_minute_with_date_and_place` | enabled |
| AC-03 | `ac03_mobilizon_instance_follows_relay_and_lists_event` | enabled |
| AC-04 | `ac04_mobilizon_user_follows_club_and_sees_events` | enabled |
| AC-05 | `ac05_reply_from_mastodon_lands_in_club_inbox` | enabled |
| AC-06 | `ac06_updating_and_deleting_an_event_is_delivered` | enabled |
| AC-07 | `ac07_map_shows_active_clubs_and_upcoming_events_filterable` | enabled |
| AC-08 | `ac08_ical_feed_can_be_subscribed` | enabled |
| AC-09 | `ac09_unsigned_or_badly_signed_inbox_requests_return_401` | enabled |
| AC-10 | `ac10_installation_in_under_15_minutes` | enabled (guide checks automated; stopwatch run manual) |
| AC-11 | `ac11_relay_is_discoverable_and_backfills_on_follow` | enabled |
| AC-12 | `ac12_outgoing_event_matches_mobilizon_and_mastodon_rules` | enabled |
| AC-13 | `ac13_deleted_event_is_tombstoned_and_answers_410` | enabled |
| AC-14 | `ac14_receive_pipeline_limits_and_duplicates` | enabled |
| AC-15 | `ac15_delivery_retries_and_host_health` | enabled |
| AC-16 | `ac16_likes_and_announces_are_counted_once` | enabled |
| AC-17 | `ac17_openapi_document_lists_implemented_routes` | enabled |
| AC-18 | `ac18_browser_requests_to_v_slug_are_redirected_to_web_ui` and `ac18_browser_requests_to_e_and_n_are_redirected_to_web_ui` | enabled (both tests) |
| AC-19 | `ac19_registration_and_approval_flow` | enabled |
| AC-20 | `ac20_passwords_and_login_rate_limit` | enabled |
| AC-21 | `ac21_session_cookie_lifecycle` | enabled |
| AC-22 | `ac22_csrf_protection_on_state_changing_requests` | enabled |
| AC-23 | `ac23_clubs_are_isolated_and_roles_enforced` and `ac23_admin_api_routes_enforce_roles` | enabled |
| AC-24 | `ac24_event_lifecycle_via_api_federates_correctly` | enabled |
| AC-25 | `ac25_content_is_sanitized_and_limited` | enabled |
| AC-26 | `ac26_suspended_club_is_hidden_and_not_federated` and `ac26_suspend_via_admin_api_has_the_same_effects_as_the_cli` | enabled |
| AC-27 | `ac27_deleted_club_sends_delete_group_and_reserves_slug` and `ac27_delete_via_admin_api_purges_and_reserves_slug` | enabled |
| AC-28 | `ac28_domain_block_and_audit_log` and `ac28_domain_blocks_via_admin_api_write_audit_entries` | enabled |
| AC-29 | `ac29_reports_from_visitors_and_flags` | ignored |
| AC-30 | `ac30_startup_backup_and_domain_guard` | enabled |
| AC-31 | `ac31_mail_triggers_send_one_mail_each` | enabled (partly; the report trigger follows in #29) |
| AC-32 | `ac32_feed_source_preview_review_and_activation_api` | enabled (slice C) |
| AC-33 | `ac33_unattended_feed_polling_is_durable_and_idempotent` | enabled (slice D) |
| AC-34 | `ac34_feed_updates_and_disappearance_follow_explicit_lifecycle` | enabled (slice D) |
| AC-35 | `ac35_feed_classification_fails_closed_to_review` | enabled (slice C) |
| AC-36 | `ac36_feed_fetch_and_parser_security_limits` | enabled (slice D) |
| AC-37 | `ac37_ai_feed_classification_is_optional_and_fail_closed` | ignored (F-11 + Q-12) |
| AC-38 | `ac38_feed_lifecycle_retention_export_and_notifications` | enabled (slice E) |
| AC-39 | `ac39_club_pauses_and_resumes_a_feed_source` | enabled (#86) |
| AC-40 | `ac40_club_replies_to_an_inbox_item` | enabled |

## F-11 Inbound feed import (§5.15, ADR 0022, #68)

Built except the AI part; the reference UI only consumes §5.15.6.

- [x] Research RSS/Atom event semantics, club/WordPress patterns, legal/privacy
  questions and Rust parsers; run the RSS/Atom extension probe on Rust 1.94 –
  `docs/feed-import-research.md`
- [x] Proposed spec, ADR 0022 and AC-32–AC-38 stubs – §5.15, §5.8
- [ ] Collect 5–10 real pilot feeds and turn identity/namespace/update cases into
  fixtures; decide presets and RSS 1.0/JSON Feed/iCalendar scope (Q-11, Q-13)
- [x] Add `feed_source`, `feed_item`, `feed_poll_job` migration and retained
  origin mappings; implement normalized adapter types – §5.3, §5.15.2 → AC-32/33
- [x] SSRF-safe conditional feed fetcher (`feed_import::fetch`,
  `tests/feed_fetch.rs`): URL rules, domain block and §5.12 address checks on
  every hop, one hand-followed re-validated redirect, streamed body cap,
  retry classification with capped `Retry-After` – §5.15.4, §5.15.7, §5.12 →
  AC-36 (enabled in the worker slice)
- [x] Promote `rss` to production and add direct `atom_syndication`; implement
  RSS 2.0/Atom 1.0 parsing, namespace-URI mappings, bounded text/HTML conversion
  and malformed-feed fixtures; dependency review required – §5.15.2 → AC-35/36
- [x] Implement source/preview/review/activation/publication API with club
  isolation, CSRF, errors and generated OpenAPI (`src/api/feeds.rs`; the
  manual poll route came with the worker) – §5.15.6 → AC-32/35 (enabled)
- [x] Implement durable conditional-GET worker (`feed_import::worker`),
  backoff, per-host limits, identity/content hashes and transactional
  `FeedPublisher`; refactor existing event/note domain functions into
  transactional variants – §5.15.4–§5.15.5 → AC-33/34 (enabled)
- [x] Pause endpoint (`POST /api/v1/me/feed-sources/{id}/pause`, #86) –
  §5.15.5, §5.15.6 → AC-39
- [x] Manual poll endpoint (`POST /api/v1/me/feed-sources/{id}/poll`: `202`,
  job pull-forward without disturbing a claimed job, once per source per
  minute) and club lifecycle: suspending pauses the club's sources and drops
  their jobs, deleting a club purges them (`domain::moderation`, same
  functions on the CLI path) – §5.15.6, §5.15.5 → AC-33/38
- [x] Add `Update{Note}` and note PATCH; transactional event/note functions –
  §5.11.3, §5.15.5 → AC-34
- [x] Share the event time/location rules between `domain::events` and
  `feed_import::classify` – §5.10.5, §5.15.3
- [x] Draft import (`feed_import::service`) and transactional publisher
  (`feed_import::publisher`): stored drafts, the automatic-publication gate in
  the upsert transaction, kind-change/deleted-object rules, clearing updates;
  tests in `tests/feed_import.rs` – §5.15.3–§5.15.5 → AC-33/34/35
- [x] Add explicit update/kind/delete rules and
  replay-resistant source/club lifecycle – §5.10, §5.11.3, §5.15.5 → AC-34/38
  (enabled)
- [x] Add feed security/robustness tests (truncated and byte-flipped feeds),
  retention (`purge_expired` from the daily run, origin-mapping rule),
  export (`feed_sources`/`feed_items`) and M-13 to M-15 in both locales –
  §5.7, §5.11.7, §5.12–§5.13 → AC-36/38 (enabled)
- [x] `[web] feed_source`/`feed_review` link templates (defaults
  `/club/feeds/{id}`, `/club/feed-items`), operator docs (`docs/install.md`
  §6b) and the README feature row – §5.7.2, §5.15.7
- [ ] After Q-12 legal/provider approval only: implement the internal AI
  provider port, versioned notice/opt-in, minimization, schema validation, cost
  controls and fail-closed suggestions – §5.15.8 → AC-37
- [x] Setup/health/review pages in `viberfasend/clubpub-web`; no UI
  implementation in this repository – §5.10.4, §5.15.6
- [ ] Pilot real feeds for four weeks: measure false publications, duplicates,
  missed updates, fetch failures, review backlog and operator/club effort before
  enabling automatic mode more broadly – §5.15, Q-11

## Phase 2 and 3

See §4. Not part of the MVP; RSVPs via `Join` are Phase 2 (Q-01 decided).

- Phase 2: replies, banners and RSVP ([#33](https://github.com/viberfasend/clubpub/issues/33)); announcement edits are done with F-11 above; API for other origins (Q-09; [#25](https://github.com/viberfasend/clubpub/issues/25), [#34](https://github.com/viberfasend/clubpub/issues/34)), and community features ([#35](https://github.com/viberfasend/clubpub/issues/35)).
- Phase 3: own domains, account migration, Postgres and RFC 9421 ([#36](https://github.com/viberfasend/clubpub/issues/36)).
- Pilot notice-and-action decision: notices by email only (Q-10; [#24](https://github.com/viberfasend/clubpub/issues/24)).
