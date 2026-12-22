# Architecture Decision Records

Format after Michael Nygard: context, decision, consequences. Numbered
consecutively, never deleted; superseded ADRs get the status "Superseded by NNNN".
Every ADR refers to the affected sections of `docs/spec.md`.

| No. | Title | Status |
|---|---|---|
| [0001](0001-spec-driven-development.md) | Spec-driven development | Accepted |
| [0002](0002-rust-axum-activitypub-federation.md) | Rust, axum 0.7 and activitypub_federation 0.6 | Accepted |
| [0003](0003-license-agpl.md) | AGPL-3.0 licence and dependency compatibility | Accepted |
| [0004](0004-own-delivery-queue.md) | Own delivery queue in SQLite | Accepted |
| [0005](0005-sqlite-sqlx-migrations.md) | SQLite with sqlx and embedded migrations | Accepted |
| [0006](0006-static-files-and-map.md) | Embedded static files, external tile file | Partly superseded by 0009 |
| [0007](0007-protocol-conventions.md) | Marking W3C spec vs. Fediverse conventions | Accepted |
| [0008](0008-english-as-repository-language.md) | English as repository language | Accepted |
| [0009](0009-headless-backend-separate-web-ui.md) | Headless backend with JSON API, web UI as a separate project | Accepted |
| [0010](0010-persistent-inbound-queue.md) | Persistent inbound queue | Accepted |
| [0011](0011-sessions-and-csrf.md) | Server-side sessions and CSRF protection | Accepted |
| [0012](0012-plain-text-input-and-html-sanitizing.md) | Plain-text input and HTML sanitizing | Accepted |
| [0013](0013-delivery-host-health.md) | Delivery host health | Accepted |
| [0014](0014-no-geocoding-service.md) | No geocoding service | Accepted |
| [0015](0015-openapi-generated-from-code.md) | OpenAPI generated from code | Accepted |
| [0016](0016-feeds-serialized-by-hand.md) | Feeds serialized by hand | Accepted |
| [0017](0017-region-and-language-neutral-core.md) | Region- and language-neutral core | Accepted |
| [0018](0018-release-automation-and-registry.md) | Conventional Commits, release automation with release-plz, no registry publishing yet | Accepted, partly superseded by 0021 and 0025 |
| [0019](0019-durable-mail-queue.md) | Durable mail queue and lettre for SMTP | Accepted |
| [0020](0020-authentication-hardening.md) | Authentication hardening: enumeration-safe registration, bounded limiters, embedded password blocklist | Accepted |
| [0021](0021-release-image-from-release-binaries.md) | Release image from the release binaries, admin-only publishing, no release App | Accepted, partly superseded by 0025 |
| [0022](0022-inbound-feed-import.md) | Inbound RSS/Atom import with durable review and publication | Accepted |
| [0023](0023-release-pr-on-demand.md) | Release PR on demand instead of on every push to `main` | Accepted, partly superseded by 0025 |
| [0024](0024-jiff-for-date-time-handling.md) | Evaluate jiff instead of chrono/chrono-tz | Accepted (defer migration) |
| [0025](0025-merging-the-release-pr-releases.md) | Merging the release PR releases; no hand-pushed tag | Accepted |
