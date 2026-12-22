# 0014 – No geocoding service

- Status: Accepted; the German route names below were replaced by `/map.geojson`, `/events.ics` and `/events.rss` ([ADR 0017](0017-region-and-language-neutral-core.md)), and `location.source` became `coordinates_source` (§5.9.2)
- Date: 2026-12-13
- Spec: §5.11.6, §5.7.3, §5.9.2, §5.9.3, §5.10 (`Location`)

## Context

Clubs and events have addresses; the map and the `.geojson` feed need
coordinates. The obvious way is to turn addresses into coordinates with a
geocoder. ClubPub has two binding constraints: no tracking and no external
requests from the browser or the backend that leak user data (§5.7.3), and
a small single-binary deployment (§3). The instance covers one region and
defines it as `[instance] bbox`.

## Decision

- ClubPub does **not** geocode. Neither the backend nor the reference UI sends
  addresses to any geocoder.
- Coordinates come from the club: a click on the map in the UI, or manual input
  of latitude and longitude. `lat` and `lon` are given together and must lie
  inside `[instance] bbox` (`incomplete_location`, `outside_region`); stored
  rounded to 6 decimals (§5.11.6).
- An event without own coordinates falls back to the club location at read time
  and is marked `location.source = "club"` (§5.9.2).
- A postal-code centroid fallback from embedded OSM data is **Phase 2**
  (`osm_ref` is reserved). It needs no network request at runtime.

## Alternatives considered

- **Nominatim public API:** its usage policy limits requests (about one per
  second), forbids heavy or bulk use and requires identification. Calls from the
  browser would send the address and the visitor's IP to a third party; calls
  from the server would send the address and make the instance depend on an
  external service. Both break §5.7.3.
- **Self-hosted Nominatim or Photon:** keeps data local, but needs a planet or
  regional extract import, several GB of disk and noticeable RAM, plus its own
  updates. That is out of proportion for a service meant to run on a small VPS.
- **Commercial geocoders:** same privacy problem plus API keys and cost.

## Consequences

- Clubs without coordinates appear in lists but not on the map or in
  `karte.geojson` (§5.9.3).
- The UI must offer a map picker and a manual input; the club area should ask
  for a location after registration. This is a requirement on every UI built
  on the API, stated in §5.11.6.
- Typos in addresses are not detected; the displayed map pin is the single
  source of truth for the position.
- Map-click input depends on the self-hosted tile file of the UI project
  (ADR 0006, 0009), not on this backend.
- Phase 2 centroid fallback gives rough placement only and must be visibly
  marked as approximate when added.
