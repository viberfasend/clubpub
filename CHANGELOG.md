# Changelog

All notable changes are listed here. The format follows [Keep a
Changelog](https://keepachangelog.com/en/1.1.0/); versions follow [Semantic
Versioning](https://semver.org/) once released. Each release names database
migrations, configuration changes and API changes (spec §5.7.5).
From 0.1.0 on, release sections are generated from the Conventional Commit
PR titles by release-plz and completed by hand in the release PR (ADR 0018);
do not add entries under Unreleased in feature PRs.

## [Unreleased]

Development towards the pilot (spec §4.1).

### Added

- Clubs as ActivityPub `Group` actors: WebFinger, actor documents, followers
  and outbox collections, NodeInfo with the FEP-2677 relay link.
- Receive pipeline for the club, shared and relay inboxes: HTTP Signature
  verification, digest and date checks, domain blocks, duplicate detection and
  a persistent inbound queue.
- Follow/unfollow with automatic `Accept`; remote actor updates and deletions.
- Persistent delivery queue with signing, retry schedule over about three
  days, result classification and SSRF checks of inbox URLs.
- Events: German date/place line, Mobilizon-compatible `Event` objects,
  create, update (coalesced), cancel, postpone and delete; `GET /e/{uuid}`.
- Relay for Mobilizon instances: `Announce` by URI, backfill after a follow,
  relay outbox.
- Announcements (`Note`) and club profile updates (`Update{Group}`).
- Map data `/map.geojson`, iCal (`/events.ics`) and RSS (`/events.rss`) feeds, global and per club.
- `[instance]`, `[web]` and `[limits]` configuration; startup with domain
  guard, pre-migration backup and migrations.
- Demo setup with Docker Compose, Caddy and a demo web UI (`demo/`).
- Region- and language-neutral core (ADR 0017): locales `en` and `de`
  selected by `[instance] language`; optional `region`, `country`, `bbox`,
  `postal_code_pattern`; English `[web]` defaults.
- Abuse protection: rate limits per IP and verified signing domain, DNS
  resolution that refuses private addresses, security response headers.
- JSON API under `/api/v1`: OpenAPI 3.1 document (`utoipa` 5 + `utoipa-axum`),
  public instance/categories/clubs/events/notes endpoints, club login with
  Argon2id password hashing, server-side sessions (`__Host-session` cookie,
  SHA-256 stored only), login lockout, CSRF checks on state-changing
  requests, and the club endpoints `/api/v1/me/*` (profile, events, notes,
  password, data export).
- CLI (`clubpub`): `serve`, `healthcheck`, `backup` (VACUUM INTO with
  0600 files, daily/weekly pruning), `admin create`, `club
  create|set-password|suspend|unsuspend|delete`, `domain-block
  add|remove|list`; moderation writes `audit_log` entries.
- `[legal]` configuration with operator data and terms of use
  (`GET /api/v1/terms`); `[backup]` configuration.
- Graceful shutdown on SIGTERM/SIGINT (HTTP drain 10 s, workers 15 s, WAL
  checkpoint) and a daily retention job (§5.13.2).
- Operations: container image with `HEALTHCHECK` via `clubpub healthcheck`,
  release workflow (musl binaries x86_64/aarch64 + checksums, GHCR
  multi-arch image), production files in `deploy/` (compose, Caddyfile,
  config example, backup timer) and the install guide `docs/install.md`.
- Release process: Conventional Commit PR titles (checked in CI), release
  PRs and `v*` tags by release-plz, release notes from the tag's
  `CHANGELOG.md` section (ADR 0018).

### Changed

- Feed routes renamed to English: `/map.geojson`, `/events.ics`, `/events.rss`.
- `legal_form` values are `registered` / `unregistered`.
- Default `[instance] timezone` is `UTC`, default language `en`.

### Database migrations

- `20261212000000_initial`, `20261213000000_revision2_actor`,
  `20261214000000_revision3_receive_pipeline`, `20261215000000_revision4_event`,
  `20261216000000_revision5_note`, `20261217000000_revision6_legal_form`,
  `20261218000000_revision7_accounts`, `20261219000000_revision8_audit_log`.
- New configuration sections: `[backup]`, `[legal]` (both optional;
  `[legal] terms_path` required unless `debug = true`).
