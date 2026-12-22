# 0003 – AGPL-3.0 licence and dependency compatibility

- Status: Accepted; askama and the embedded static files were removed with [ADR 0009](0009-headless-backend-separate-web-ui.md)
- Date: 2026-12-12
- Spec: §2.2 ("check the library's licence before starting")

## Context

ClubPub is to be licensed under the AGPL-3.0: whoever runs the software as a
service and modifies it must offer the source code to its users. We had to
check whether `activitypub_federation` and the other dependencies fit.

## Review (Cargo.lock as of 2026-12-12)

| Crate | Licence | Assessment |
|---|---|---|
| `activitypub_federation` 0.6.6 | AGPL-3.0 | Same licence – fits. Conversely it requires ClubPub to be licensed AGPL-compatibly. |
| `http-signature-normalization` 0.7.1, `http-signature-normalization-reqwest` 0.12.0 | AGPL-3.0 | Same licence – fits. |
| `activitystreams-kinds` 0.3.0 | GPL-3.0 | GPLv3 §13 explicitly permits combination with AGPLv3 works – fits. |
| `webpki-roots` | CDLA-Permissive-2.0 | Permissive data licence – fits. |
| others (axum, tokio, sqlx, askama, serde, …) | MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0, Unlicense | Permissive – fits. |

No dependency uses a licence incompatible with the AGPL.

## Decision

- ClubPub is licensed **AGPL-3.0-only** (`license = "AGPL-3.0-only"` in
  `Cargo.toml`, full text in `LICENSE`). This matches the SPDX identifier used
  by `activitypub_federation` ("AGPL-3.0" = "AGPL-3.0-only").
- The files shipped from MapLibre GL JS (BSD-3-Clause) and pmtiles.js
  (BSD-3-Clause) keep their licence notices in `static/vendor/`.
- Map data (OpenStreetMap, ODbL) requires attribution on the map.

## Consequences

- Every instance must offer the source code (including its own changes); the
  web interface therefore links to the repository in the footer.
- New dependencies are checked for their licence when added. An automated
  check (e.g. `cargo deny`) is tracked as a task in `docs/tasks.md`.
- Whether "-or-later" is wanted can be decided later (only with the consent of
  all contributors).
