# 0002 – Rust, axum 0.7 and activitypub_federation 0.6

- Status: Accepted; askama and the embedded static files were removed with [ADR 0009](0009-headless-backend-separate-web-ui.md)
- Date: 2026-12-12
- Spec: §1, §2

## Context

The spec (§2.1) justifies the choice of Rust and `activitypub_federation`
(Lemmy). The library is stable at 0.6.6; 0.7 is only published as a beta.
Version 0.6.6 depends on **axum 0.7** (middleware `FederationMiddleware`,
extractor `ActivityData`). The current axum release is 0.8.

## Decision

- Rust edition 2021, axum **0.7.x**, `activitypub_federation` **0.6.x** with
  the `axum` feature (without actix-web).
- askama for server-side templates; askama ≥ 0.13 no longer ships an axum
  integration, so templates are rendered to `String` and returned as `Html`.
- `tokio` as runtime, `tracing` for logs.
- The application is a library (`src/lib.rs`) plus a thin `src/main.rs`, so
  integration tests can call the router directly.

## Consequences

- No move to axum 0.8 until a stable `activitypub_federation` version supports
  it. Such an upgrade mainly affects `web::routes` and `federation::inbox`.
- `reqwest` in the library uses rustls (ring); no OpenSSL dependency, which
  makes the static musl binary easier.
