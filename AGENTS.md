# AGENTS.md – Project knowledge for coding agents

For every AI coding agent working on ClubPub (Claude Code, Mistral Vibe,
Codex, Copilot, …). The **working rules** are in [`CLAUDE.md`](CLAUDE.md) and
apply to all agents, whatever their name: spec first, then test, then code;
English in the repository; Conventional Commit PR titles; signed-off commits;
linear history; never push to `main`; never merge your own PR. This file adds
the knowledge that is not obvious from the code and is easy to get wrong.

## Where things are

| What | Where |
|---|---|
| Single source of truth | `docs/spec.md` (change log §0.2, acceptance criteria §5.8) |
| Tasks, each with its spec section | `docs/tasks.md` |
| Architecture decisions | `docs/adr/` (numbered consecutively) |
| Acceptance tests (`AC-xx` in the name) | `tests/acceptance.rs` |
| Install guide for operators | `docs/install.md`, `deploy/` |
| How a release is made | `docs/maintainers/releasing.md` |
| What reviewers check, security-sensitive code | `docs/maintainers/pr-review.md` |
| Project page (GitHub Pages) and how to build it | `site/README.md` |
| Reference web UI (separate repository) | https://github.com/viberfasend/clubpub-web |

The backend is headless (ADR 0009): it serves no HTML. The web UI is an Astro
SSR Node server in its own repository; the backend links to it through the
`[web]` paths in `config.toml`, which must match the UI's routes.

## Before every commit

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
```

## How work is split between agents

Implementation is often done in slices handed to another coding agent (for
example the Mistral Vibe CLI). The planning agent then:

1. surveys what is open in `docs/tasks.md` and the spec,
2. writes **one self-contained prompt**: scope, the spec sections to read,
   the rules from `CLAUDE.md`, which `AC-xx` tests to enable or sharpen, and
   the PR rules (title, sign-off, branch). PR #53 is a good model for the
   shape of the result,
3. raises open spec decisions with the maintainer **before** the hand-off
   instead of letting the implementing agent decide them,
4. reviews the resulting PR afterwards.

The prompt must require the three checks of "Before every commit" and say
that a PR whose checks were not run locally is not ready. Mistral Vibe's
sandbox has had no `cargo fmt`/`cargo clippy`; #69 was opened with a failing
rustfmt check because of that. When reviewing, look at the CI result, not
the PR description's claims.

The planning agent does not start the implementing agent headless itself:
that agent pushes branches and opens PRs on its own.

## Releases and container images

Full process: `docs/maintainers/releasing.md`, ADR 0018 and ADR 0021. Points
that trip agents up:

- Do not bump the version or edit `CHANGELOG.md` release sections by hand.
  release-plz opens a release PR (`chore: release vX.Y.Z`) from the
  Conventional Commit titles of squash-merged PRs, but only when a
  maintainer runs the workflow `Release PR` by hand (ADR 0023). Do not start
  it unless the maintainer asks.
- **Merging the release PR releases** (ADR 0025); nobody pushes a tag. Agents
  must not merge it unless the maintainer asks. `release.yml` builds static
  musl binaries (x86_64, aarch64), then the job **"GitHub Release and
  container image" waits** for an owner to approve the `release` environment
  ("deployment protection rules", *Review deployments* in the run). A run in
  state `waiting` is normal, not an error. Agents must not approve it unless
  the maintainer asks explicitly: approving publishes the release and the
  image and creates the tag, which cannot be moved. A failed release is
  retried as described in `docs/maintainers/releasing.md`.
- The image is `ghcr.io/viberfasend/clubpub:X.Y.Z` (also `X.Y` and
  `latest`), multi-arch (`linux/amd64`, `linux/arm64`). It is assembled from
  the release binaries by `Dockerfile.release`; nothing is compiled in it.
- The first push of a new GHCR package may leave it **private**. Anonymous
  `docker pull` then fails with `denied`; the owner sets the package to
  public once (Packages → package settings → visibility).
- `Dockerfile.release` and `Dockerfile` produce the same runtime layout:
  `scratch`, user `65534:65534`, volume `/data`, `ENTRYPOINT ["/clubpub"]`,
  `CMD ["/config.toml"]`, built-in `HEALTHCHECK` (no shell in the image).
  So an installation that built its own image from `Dockerfile` switches to
  the release image by changing only the `image:` line; config, data volume
  and commands (`docker compose exec <service> /clubpub backup`, `admin
  create`, `club create`) stay the same. Keep both files in step.
- The web UI image is `ghcr.io/viberfasend/clubpub-web:<full commit sha>`
  (and `:main`), built on every push to `main` of that repository,
  `linux/amd64` only. Operators should pin the SHA, not `:main`.

## Operating an instance (what to tell operators)

- **Pin versions** in `compose.yml` / `.env` (`CLUBPUB_VERSION=X.Y.Z`),
  never run `latest` in production.
- **Update** = read the release notes (breaking changes, new `config.toml`
  keys, new `[web]` paths), `clubpub backup`, `docker compose pull`,
  `docker compose up -d`, check `/healthz` and the restart count after about
  45 seconds.
- **Migrations are forward-only.** If one is pending, the backend first writes
  `backups/pre-migrate-<migration>-<timestamp>.sqlite` (spec §5.7.5).
  There are no downgrades: going back means the old image *plus* the backup
  from before the update.
- **Switching from a self-built image:** the release must be the same commit
  or newer than the one the running image was built from, for the same
  reason.
- **Order when both change:** backend first, check it, then the UI. A newer UI
  can need a newer backend (for example, the UI's login, password reset and
  admin pages need the auth hardening of v0.1.0, #64).
- `config.toml`'s `domain` is permanent: every ActivityPub id contains it and
  the server refuses to start if it changes.
- `PUBLIC_ORIGIN` of the UI must equal the public origin exactly, otherwise
  every form answers 403 (CSRF origin check).
- **Mail in v0.1.0:** `[smtp]` with port 587 never connects (see the
  pitfall below). Fixed in v0.2.0: update.
- **Mails without SMTP** are only in the database table `pending_mail`;
  `GET /api/v1/admin/mail` is specified but not built (#30). See
  `docs/install.md` §6a.
- Backups contain the actors' private keys: copy them off the server only
  encrypted, together with `config.toml`.

## Pitfalls found in review

- **lettre `relay()` is implicit TLS (port 465), not STARTTLS.** STARTTLS
  is `starttls_relay()`. v0.1.0 used `relay()` with port 587, so no mail
  could be sent to a normal submission server (fixed in v0.2.0,
  spec §5.7.2). Check the library's doc comment, not the function name.
- **Do not decide "local" or "private" by string prefix** (`starts_with("10.")`
  also matches `10.example.com`). Parse an `IpAddr` and use `is_loopback()` /
  `is_private()`, as the SSRF checks of §5.12 do.
- **Caddy reads environment variables as `{$NAME}`**, not `${NAME}`. Check a
  changed Caddyfile with `caddy adapt` before committing it.

## Known stale documentation

Fix these in a PR when you touch the area, and remove the entry:

- clubpub-web `docs/deploy.md` still says the login, password, registration
  and admin pages are not built; they are on its `main` since the S4–S6
  slices.
