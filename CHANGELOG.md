# Changelog

All notable changes are listed here. The format follows [Keep a
Changelog](https://keepachangelog.com/en/1.1.0/); versions follow [Semantic
Versioning](https://semver.org/) once released. Each release names database
migrations, configuration changes and API changes (spec §5.7.5).
From 0.1.0 on, release sections are generated from the Conventional Commit
PR titles by release-plz and completed by hand in the release PR (ADR 0018);
do not add entries under Unreleased in feature PRs.

## [Unreleased]

## [0.4.0](https://github.com/viberfasend/clubpub/compare/v0.3.0...v0.4.0) - 2026-12-22

### Added

- *(api)* Let a club pause a feed source ([#87](https://github.com/viberfasend/clubpub/pull/87))
- *(locale)* Add French locale (fr) ([#92](https://github.com/viberfasend/clubpub/pull/92))

### Fixed

- *(api)* List the public routes in the OpenAPI document (§5.10.1) ([#88](https://github.com/viberfasend/clubpub/pull/88))
- *(mail)* M-01 wording fits email change, no full stop after link ([#89](https://github.com/viberfasend/clubpub/pull/89)) ([#91](https://github.com/viberfasend/clubpub/pull/91))
- *(api)* PATCH null clears optional event fields; remove private key after Delete{Group} ([#95](https://github.com/viberfasend/clubpub/pull/95))

## [0.3.0](https://github.com/viberfasend/clubpub/compare/v0.2.0...v0.3.0) - 2026-12-22

### Added

- *(feeds)* Add feed import foundation and announcement editing (§5.15, §5.11.3) ([#77](https://github.com/viberfasend/clubpub/pull/77))
- *(feeds)* Add SSRF-safe conditional feed fetcher (§5.15.4, §5.15.7) ([#78](https://github.com/viberfasend/clubpub/pull/78))
- *(feeds)* Add draft import and transactional publisher (§5.15.3, §5.15.5) ([#79](https://github.com/viberfasend/clubpub/pull/79))
- *(api)* Add feed source and review endpoints (§5.15.6) ([#80](https://github.com/viberfasend/clubpub/pull/80))
- *(feeds)* Add durable poll worker and club lifecycle (§5.15.4, §5.15.5) ([#81](https://github.com/viberfasend/clubpub/pull/81))
- *(feeds)* Add feed mails, retention and export (§5.11.7, §5.13.2) ([#82](https://github.com/viberfasend/clubpub/pull/82))

## [0.2.0](https://github.com/viberfasend/clubpub/compare/v0.1.0...v0.2.0) - 2026-12-19

### Added

- *(mail)* Email setup for hosters – SMTP TLS modes, mail test command, docs (§5.7.2, §5.11.7) ([#69](https://github.com/viberfasend/clubpub/pull/69))

### Fixed

- *(mail)* Use STARTTLS for [smtp] ports other than 465 ([#72](https://github.com/viberfasend/clubpub/pull/72)).
  In 0.1.0 no mail could be sent on the default port 587: the client
  expected implicit TLS. Mail queued while it failed is retried as usual or
  sits in `pending_mail` for the admin.

### Configuration

- `[smtp] security` (optional): `starttls`, `tls` or `none`. Without it,
  port 465 uses implicit TLS and every other port requires STARTTLS, so
  existing `[smtp]` sections keep working, including the port 465
  workaround for 0.1.0. `none` is accepted only for a local relay (loopback
  or private IP address, `localhost`, or a single-label name such as a
  Compose service).
- `[smtp] username` and `password` may both be empty (no SMTP AUTH, local
  relay); `port` defaults to 587.
- New command `clubpub mail test <to>` sends a test mail directly over SMTP
  (`docker compose exec backend /clubpub mail test you@example.org`). Guide:
  `docs/email.md`.
- No database migrations; no API changes.

## [0.1.0] - 2026-12-18

First release: the pilot of spec §4.1, plus parts of the MVP built ahead of
it.

### Added

- Clubs as ActivityPub `Group` actors: WebFinger, actor documents, followers
  and outbox collections, NodeInfo with the FEP-2677 relay link.
- Receive pipeline for the club, shared and relay inboxes: HTTP Signature
  verification, digest and date checks, domain blocks, duplicate detection and
  a persistent inbound queue.
- Follow/unfollow with automatic `Accept`; remote actor updates and deletions.
- Persistent delivery queue with signing, retry schedule over about three
  days, result classification and SSRF checks of inbox URLs; delivery host
  health (unavailable hosts are probed instead of retried, AC-15).
- Events: date/place line, Mobilizon-compatible `Event` objects, create,
  update (coalesced), cancel, postpone and delete; `GET /e/{uuid}`.
- Relay for Mobilizon instances: `Announce` by URI, backfill after a follow,
  relay outbox.
- Announcements (`Note`) and club profile updates (`Update{Group}`).
- `Like`/`Announce` counters on own events and notes (AC-16).
- Club inbox: replies and mentions from the Fediverse as inbox items with
  sanitized content, and the inbox API (`/api/v1/me/inbox`).
- Map data `/map.geojson`, iCal (`/events.ics`) and RSS (`/events.rss`)
  feeds, global and per club.
- Region- and language-neutral core (ADR 0017): locales `en` and `de`
  selected by `[instance] language`; optional `region`, `country`, `bbox`,
  `postal_code_pattern`.
- Abuse protection: rate limits per IP and verified signing domain, DNS
  resolution that refuses private addresses, security response headers.
- JSON API under `/api/v1` with an OpenAPI 3.1 document: public endpoints,
  login with server-side sessions (`__Host-session` cookie), CSRF checks,
  club endpoints `/api/v1/me/*` (profile, events, notes, password, email
  change, data export).
- Self-registration with email verification and admin approval or
  rejection (`POST /api/v1/auth/register`, AC-19); unverified registrations
  are deleted after 3 days, rejected slugs released after 30 days.
- Admin API: stats, clubs (approve, reject, suspend, unsuspend, delete),
  domain blocks, delivery hosts, audit log.
- Mails M-01 to M-12 in both locales over SMTP (`lettre`), with a durable
  queue and retries, or stored as pending mails without `[smtp]`; password
  reset by mail.
- CLI (`clubpub`): `serve`, `healthcheck`, `backup` (VACUUM INTO with 0600
  files, daily/weekly pruning), `admin create`, `club
  create|set-password|suspend|unsuspend|delete`, `domain-block
  add|remove|list`; moderation writes `audit_log` entries.
- `[legal]` configuration with operator data and terms of use
  (`GET /api/v1/terms`); `[backup]` configuration.
- Graceful shutdown on SIGTERM/SIGINT (both drain limits start at the
  signal) and a daily retention job (§5.13.2).
- Operations: production files in `deploy/` (compose, Caddyfile, config
  example, backup timer) and the install guide `docs/install.md`.
- Releases: static musl binaries for x86_64 and aarch64 with checksums, and
  a multi-arch container image `ghcr.io/viberfasend/clubpub:0.1.0`, built in
  CI from the release binaries, with SBOM, provenance and attestations
  (ADR 0021). Versions and release notes come from the Conventional Commit
  PR titles (release-plz, ADR 0018); only admins can release.

### Security

- Passwords: Argon2id, at least 15 characters, checked against an embedded
  list of common passwords; outdated hashes are re-hashed on login; at most
  four hashes run at once.
- Registration and login never reveal whether an email is registered
  (answers and timing); login lockout per email and per client IP (behind
  the reverse proxy via `[limits] trusted_proxies`, IPv6 per /64), with
  bounded in-memory limiters (ADR 0020).

### Changed

- Feed routes are English: `/map.geojson`, `/events.ics`, `/events.rss`.
- `legal_form` values are `registered` / `unregistered`.
- Default `[instance] timezone` is `UTC`, default language `en`.
- `[instance] registration_open` is honoured (NodeInfo, `GET
  /api/v1/instance`, `auth/register`); set it to `false` while your web UI
  has no registration pages.
- The local demo stack (`demo/`) was removed; the reference UI lives in
  `viberfasend/clubpub-web`, the demo seed is `examples/demo_seed.rs`.

### Database migrations

- `20261212000000_initial`, `20261213000000_revision2_actor`,
  `20261214000000_revision3_receive_pipeline`, `20261215000000_revision4_event`,
  `20261216000000_revision5_note`, `20261217000000_revision6_legal_form`,
  `20261218000000_revision7_accounts`, `20261219000000_revision8_audit_log`,
  `20261220000000_revision9_host_health`,
  `20261221000000_revision10_object_reaction`,
  `20261222000000_revision11_mails`, `20261223000000_revision12_inbox_item`.

### Configuration

- Sections `[instance]`, `[web]`, `[limits]`, `[legal]`, `[backup]` and the
  optional `[smtp]`; see `deploy/config.example.toml`. `[legal] terms_path`
  is required unless `debug = true`.
- `deploy/compose.yml` pulls `ghcr.io/viberfasend/clubpub:${CLUBPUB_VERSION}`;
  set `CLUBPUB_VERSION=0.1.0` in `.env` next to it.
