# 0016 – Feeds serialized by hand

- Status: Accepted; the German route names below were replaced by `/map.geojson`, `/events.ics` and `/events.rss` ([ADR 0017](0017-region-and-language-neutral-core.md))
- Date: 2026-12-13
- Spec: §5.9 (map data and feeds)

## Context

The map data (`/karte.geojson`) and the calendar/RSS feeds (`/termine.ics`,
`/v/{slug}.ics`, `/termine.rss`, `/v/{slug}.rss`) must match spec §5.9 exactly:
RFC 5545 line folding at 75 octets without splitting a UTF-8 character, TEXT
escaping, `VALUE=DATE` all-day events in the event's timezone without
VTIMEZONE, exclusive `DTEND`, RSS 2.0 with `atom:link`, strong ETags over the
body. The `icalendar` crate was a candidate, but its folding and VTIMEZONE
support are limited and its output format is not fully under our control;
RSS/GeoJSON serializers would add further dependencies.

## Decision

- GeoJSON is built with `serde_json`; iCal and RSS are written by small
  hand-written serializers in `src/feeds/` (escaping, CRLF, folding at
  75 octets on UTF-8 boundaries). No runtime dependency is added for feed
  serialization.
- For tests only, parser dev-dependencies (an iCalendar parser and an
  XML/RSS parser) validate that the output parses and round-trips (§5.9);
  their licences are AGPL-3.0-compatible (ADR 0003).

## Consequences

- The exact bytes of §5.9 are under our control and covered by round-trip
  tests: unfold iCal and compare, parse RSS as XML, parse GeoJSON as JSON.
- The serializers are small and audited once; new feed fields must extend
  them deliberately.
