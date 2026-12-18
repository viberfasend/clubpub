# 0009 – Headless backend with JSON API, web UI as a separate project

- Status: Accepted
- Date: 2026-12-13
- Spec: §1, §2.2, §5.2, §5.7, §5.10
- Partly supersedes: 0006

## Context

The first scaffold served HTML pages, static files and the map from the same
binary as the ActivityPub server. The owner wants the backend to be reusable:
someone should be able to take the server as a package, run it and put their
own interface in front of it. Also, the web interface will evolve at a
different pace than the protocol code, and its stack is not decided yet (Q-05).

Constraints from federation:

- AS2 objects have an `id` (fetched by servers) and a `url` (shown to people).
  Mastodon drops `url` if its host differs from the actor's host.
- Browsers opening an actor or object URI must end up on a human-readable page.
- Cookie sessions with simple CSRF protection need the UI and API on one origin.

## Decision

- ClubPub (this repository) is a **headless backend**: ActivityPub routes,
  feeds (`.ics`, `.rss`, `.geojson`) and a JSON API under `/api/v1`, described
  by an OpenAPI 3.1 document generated from the code. It serves no HTML.
- The **web UI lives in its own repository** and deployment. The MVP reference
  UI is static HTML/CSS/JS with MapLibre and the PMTiles file; its long-term
  stack is open (Q-05).
- **Same origin:** the reverse proxy routes backend paths to the backend and
  everything else to the UI (spec §5.7.4). Sessions use a `__Host-` cookie;
  CSRF protection relies on JSON-only bodies plus an `Origin` check. Other
  origins (bearer tokens, CORS) are Phase 2 (Q-09).
- **Browser requests** to `/v/{slug}`, `/e/{uuid}`, `/n/{uuid}` without an AS2
  `Accept` header get `303 See Other` to the UI URL. UI URLs are configured as
  path templates in `[web]`, so any UI can define its own routes.
- The crate is both a **library** (`clubpub::build` returns router and
  federation configuration) and a binary.
- The OpenAPI document is generated from code (candidate: `utoipa`, MIT/Apache-2.0,
  to be confirmed by `cargo deny`), so it cannot drift from the routes (AC-17).

## Consequences

- Two deployables; the installation guide must cover both (AC-10).
- The embedded static files, templates and the map (`static/`, `templates/`,
  `web::assets`, `askama`, `rust-embed`) move to the UI repository; the HTML
  club page built for F-01 is replaced by the `303` redirect.
- The API is a public contract: breaking changes need `/api/v2`.
- Login, registration and admin are API endpoints; their German wording lives
  in the UI.
- A future third-party UI on another origin needs Phase 2 work (Q-09).
- Note 2026-12-15: Q-05 is decided. The reference UI is a server-rendered Node
  application (Astro, ADR 0001 in `viberfasend/clubpub-web`), not static
  files, because §5.10.4 requires every function except the map to work
  without JavaScript. The reverse proxy forwards non-backend paths to it
  (spec §5.7.4); the same-origin model above is unchanged.
