# 0008 – English as repository language

- Status: Accepted; the German route names below were replaced by `/map.geojson`, `/events.ics` and `/events.rss` ([ADR 0017](0017-region-and-language-neutral-core.md))
- Date: 2026-12-13
- Spec: §0, §5.2, §5.8

## Context

The scaffold was written in German. ClubPub is meant as an open-source project
in the Fediverse, where contributors and the ecosystem (ActivityPub, Mastodon,
Mobilizon, Lemmy) work in English.

## Decision

- Everything in the repository is English: spec, ADRs, tasks, README,
  CLAUDE.md, code, doc comments, test names, error messages, commit messages.
- Acceptance criteria are named `AC-xx` (formerly `AK-xx`), the convention
  marker is `[Conv]` (formerly `[Konv]`).
- **Stays German:** user-facing text of the web interface (the audience is
  clubs in the Saarland) and route names defined in spec §5.2
  (`/karte.geojson`, `/termine.ics`, `/v/`, `/e/`, `/n/`).
- Commits made before this decision keep their German messages.

## Consequences

- If the web interface is later meant to support several languages, that is a
  new spec change (i18n), not part of this decision.
