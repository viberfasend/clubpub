# Documentation

ClubPub is developed **spec first**: behaviour is written down before it is
built, and every acceptance criterion has a test.

| Document | Purpose |
|---|---|
| [`spec.md`](spec.md) | The specification. Single source of truth for behaviour, data model, protocol details and operations. Sections are referenced from code (`Spec: §5.5`). |
| [`feed-import-research.md`](feed-import-research.md) | Research behind the F-11 RSS/Atom import (2026-12-18, historical): feed/club patterns, Rust parser spike, product options and AI/legal research. The built behaviour is in §5.15 and ADR 0022. |
| [`tasks.md`](tasks.md) | Task list with status, ordered by the pilot plan. |
| [`adr/`](adr/) | Architecture Decision Records: context, decision and consequences of each significant choice. |
| [`install.md`](install.md) | Installing ClubPub on a fresh server (Docker or binary), with the web UI, feed import, backups and upgrades. |
| [`email.md`](email.md) | Email/SMTP setup for hosters: configuration, provider examples, DNS records (SPF/DKIM/DMARC), testing and troubleshooting (§5.11.7). |
| [`terms.example.md`](terms.example.md) | Template for an instance's terms of use (German). |
| [`images/`](images/) | Screenshots of the reference web UI with the demo data, used in the README. |
| [`maintainers/pr-review.md`](maintainers/pr-review.md) | Maintainer checklist for reviewing pull requests, including security checks for untrusted contributions. |
| [`maintainers/releasing.md`](maintainers/releasing.md) | How releases are made: release PR, approval, retry, one-time setup of the release automation. |

## Reading the spec

A good path through [`spec.md`](spec.md):

1. **§1 Summary** and **§4 Features** – what ClubPub is and what the pilot and the MVP contain.
2. **§5.2 URL scheme** – every endpoint at a glance.
3. **§5.4 Outgoing objects** – what a club, an event and an announcement look like in ActivityPub, and why (Mastodon shows only `name`, `summary` and `url` of an event).
4. **§5.5 Incoming activities** and **§5.6 Delivery** – the federation core.
5. **§5.8 Acceptance criteria** – how "done" is checked.

Markers: **[Spec]** is W3C ActivityPub/Activity Streams behaviour, **[Conv]**
a Mastodon or Mobilizon convention needed for interoperability, **[FEP-xxxx]**
a Fediverse Enhancement Proposal.

## Changing the spec

Every change gets a row in the change log (§0.2). Open questions are listed in
§0.3. Larger decisions get an ADR.
