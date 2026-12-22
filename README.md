# ClubPub

**Clubs in the Fediverse.** ClubPub gives every local club – sports club,
music society, volunteer fire brigade – its own profile in the
[Fediverse](https://en.wikipedia.org/wiki/Fediverse). People follow their club
from Mastodon or Mobilizon and see new events right in their timeline, or
subscribe to them in their calendar. No app, no account, no ads.

It starts with the clubs (*Vereine*) of the Saarland, Germany – but nothing
in the core is tied to a country or language: region, time zone, language and
legal texts are configuration ([spec §5.14](docs/spec.md#514-region-and-language-neutrality)).
English and German are built in; the Saarland pilot runs in German.

[![CI](https://github.com/viberfasend/clubpub/actions/workflows/ci.yml/badge.svg)](https://github.com/viberfasend/clubpub/actions/workflows/ci.yml)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](LICENSE)
![Status: pilot in development](https://img.shields.io/badge/status-pilot%20in%20development-orange)

![ClubPub demo: map of the Saarland with clubs and the next events](docs/images/demo-start.jpg)

## Why

Clubs announce their events on paper, in WhatsApp groups and on social
networks that most members do not use. ClubPub publishes them once, and they
reach people wherever they already are:

- **Fediverse:** each club is a followable account, e.g.
  `@tv-musterdorf@vereine.example`. A new event appears in the followers'
  Mastodon timeline with date and place; Mobilizon lists it as a real event.
- **Calendar:** every club and the whole region have an iCal feed (`.ics`)
  that Google, Apple, Outlook and Thunderbird can subscribe to.
- **Map and website:** a map of all clubs and upcoming events, plus RSS.
- **Any region, any language:** configure your region and language; English
  and German are built in, more can be added as locale modules.
- **Privacy first:** no tracking, no third-party scripts, no cookies for
  visitors, data stays on one server in the region.

![An event page next to a preview of how it looks in a Mastodon timeline](docs/images/demo-event.jpg)

## How it works

```mermaid
flowchart LR
    club["Club board<br/>(web UI)"] -->|creates event| cp["ClubPub server"]
    cp -->|ActivityPub| masto["Mastodon users"]
    cp -->|ActivityPub via relay| mobi["Mobilizon instances"]
    cp -->|iCal / RSS| cal["Calendars & feed readers"]
    cp -->|GeoJSON| map["Map on the website"]
    masto -->|follow, reply| cp
```

ClubPub is a **backend**: a single program that speaks
[ActivityPub](https://www.w3.org/TR/activitypub/) with other servers, serves
feeds, and offers a JSON API for a web interface. Any web interface can sit in
front of it; the reference web UI lives in its own repository (ADR 0009).

## Try it locally

Requirements: a Rust toolchain (see `rust-version` in `Cargo.toml`).

```sh
git clone https://github.com/viberfasend/clubpub.git && cd clubpub
cp config.example.toml config.toml
# in config.toml: domain = "localhost", debug = true,
# and [web] base_url = "http://localhost"
cargo run --example demo_seed -- config.toml   # six demo clubs with events
cargo run -- config.toml                       # listens on 127.0.0.1:8080
```

Then look at the protocol side and the API:

```sh
curl -s 'http://127.0.0.1:8080/.well-known/webfinger?resource=acct:tv-musterdorf@localhost'
curl -s -H 'Accept: application/activity+json' http://127.0.0.1:8080/v/tv-musterdorf
curl -s http://127.0.0.1:8080/api/v1/events
curl -s http://127.0.0.1:8080/events.ics
```

Federation with Mastodon or Mobilizon needs a public domain with TLS. To run
ClubPub on a public server, see [`docs/install.md`](docs/install.md).

## Status

ClubPub is under active development towards a **pilot** with a few real clubs
([spec §4.1](docs/spec.md#41-pilot-milestone)). It is not ready for production
yet.

| Area | State |
|---|---|
| Clubs as followable Fediverse accounts (WebFinger, actor, follow/unfollow) | ✅ done |
| Signed delivery with retries, signature verification of incoming requests | ✅ done |
| Events (create, update, cancel, postpone, delete) federated to Mastodon and Mobilizon | ✅ done |
| Relay for Mobilizon instances | ✅ done |
| Announcements, club profile updates | ✅ done |
| Map data (GeoJSON), iCal and RSS feeds | ✅ done |
| Abuse protection (rate limits, SSRF protection, response headers) | ✅ done |
| Region- and language-neutral core (locales `en`, `de`) | ✅ done |
| JSON API (`/api/v1`), club login, CSRF, data export | ✅ done |
| Inbound RSS/Atom import with review and durable publishing | ✅ done – deterministic import available ([spec §5.15](docs/spec.md#515-inbound-feed-import-f-11)); AI-assisted classification is not available (legal review open, §5.15.8) |
| CLI (`serve`/`healthcheck`/`backup`/`admin`/`club`/`domain-block`), moderation, audit log | ✅ done |
| `[legal]`/terms, backups, retention, graceful shutdown | ✅ done |
| Container image, releases, production `deploy/` files, [install guide](docs/install.md) | ✅ done |
| Reference web UI (separate project) | ⏳ next |
| Self-registration, moderation tools, reply inbox | after the pilot |

The detailed task list is in [`docs/tasks.md`](docs/tasks.md); every
acceptance criterion has a test in [`tests/acceptance.rs`](tests/acceptance.rs).

## Documentation

| Document | What it is |
|---|---|
| [`docs/spec.md`](docs/spec.md) | The specification – single source of truth for all behaviour |
| [`docs/adr/`](docs/adr/) | Architecture decisions and why they were made |
| [`docs/tasks.md`](docs/tasks.md) | What is done and what is next |
| [`docs/install.md`](docs/install.md) | Install on a fresh server in under 15 minutes (AC-10) |
| [`docs/README.md`](docs/README.md) | Guide to the documentation |
| [`CONTRIBUTING.md`](CONTRIBUTING.md) | How to contribute: claim an issue, pull requests, DCO |
| [`SUPPORT.md`](SUPPORT.md) | Where to ask questions |
| [`GOVERNANCE.md`](GOVERNANCE.md), [`MAINTAINERS.md`](MAINTAINERS.md) | Who decides and how |
| [`SECURITY.md`](SECURITY.md) | How to report a vulnerability |

## Technology

| Area | Choice |
|---|---|
| Language | Rust |
| Web framework | [axum](https://github.com/tokio-rs/axum) |
| ActivityPub | [activitypub_federation](https://github.com/LemmyNet/activitypub-federation-rust) (from the Lemmy project), own signature checks and delivery queue |
| Database | SQLite via [sqlx](https://github.com/launchbadge/sqlx) – one file, easy backups |
| Interoperability | W3C ActivityPub; Mastodon and Mobilizon conventions are marked as such in the spec and were checked against their source code |
| Operations | one static binary, one config file, [Caddy](https://caddyserver.com/) in front for TLS |

## Development

Requirement: current stable Rust (`rustup`).

```sh
cp config.example.toml config.toml   # set debug = true for local development
cargo run -- config.toml
curl http://127.0.0.1:8080/healthz
```

Before every commit:

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
```

The workflow is **spec first, then test, then code** – see
[`CONTRIBUTING.md`](CONTRIBUTING.md).

## Licence

[AGPL-3.0-only](LICENSE). If you run a modified version as a service, you
must publish your changes. Dependency licences are reviewed in
[ADR 0003](docs/adr/0003-license-agpl.md).
