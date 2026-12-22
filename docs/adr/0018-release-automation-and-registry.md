# 0018 – Conventional Commits, release automation with release-plz, no registry publishing yet

- Status: Accepted; the release App (tag creation by release-plz) is superseded by [ADR 0021](0021-release-image-from-release-binaries.md) – admins tag by hand; the push trigger is replaced by a manual start ([ADR 0023](0023-release-pr-on-demand.md))
- Date: 2026-12-13
- Spec: §5.7.5

## Context

Releases (§5.7.5) are built by `.github/workflows/release.yml` from a tag
`v*`: musl binaries, a GitHub Release and a container image on GHCR. Until
now the version in `Cargo.toml`, the `CHANGELOG.md` section and the tag were
made by hand. The owner wants versions derived from commits, an automated
release flow and a decision on where to publish the crate.

Facts that shape the decision:

- `main` is protected: pull requests only, **squash merge only**, and the
  repository setting uses the **PR title** as the squash commit title (also
  for single-commit PRs). The commit history is already in Conventional
  Commits style.
- The ruleset `protect-release-tags` blocks creating, updating and deleting
  tags `v*` for everyone except repository admins.
- Tags and pull requests created with the workflow `GITHUB_TOKEN` start no
  further workflow runs, so `release.yml` would not run on such a tag and a
  release PR would get no CI.
- The crate is an application (binary) and, per ADR 0009, also a library
  (`clubpub::build`). It is licensed AGPL-3.0-only and has `publish = false`.
  Its library API is not designed as a stable contract yet; the stable
  contracts are ActivityPub, the feeds and `/api/v1`.

## Decision

1. **Conventional Commits, checked on the PR title.** Because of the squash
   merge only the PR title reaches `main`, so the new workflow `pr-title.yml`
   (job `pr title`) checks the title against `type(scope)!: description`
   with the types `feat fix docs test build ci refactor perf chore revert`.
   It is a plain shell check on the `pull_request` trigger: no third-party
   action, no token, no secrets, safe for forks. Linting every commit
   (commitlint) is not done: branch commits are discarded by the squash
   merge, and checking them would only burden contributors. `pr title`
   becomes a required status check in `protect-main`.
2. **release-plz** prepares releases (`release-plz.toml`,
   `.github/workflows/release-plz.yml`):
   - `git_only = true`: the last version comes from the tags `vX.Y.Z`, not
     from crates.io, and nothing is published.
   - On each push to `main` (since [ADR 0023](0023-release-pr-on-demand.md):
     when a maintainer starts it) it updates a **release PR** `chore: release
     vX.Y.Z` with the version in `Cargo.toml`/`Cargo.lock` and a new
     `CHANGELOG.md` section in Keep a Changelog form (`feat` → Added, `fix`
     → Fixed, `perf`/`refactor`/`revert`/breaking → Changed; docs, tests,
     CI, build and chores are left out).
   - `release_always = false`: only merging the release PR creates the tag
     `vX.Y.Z`; release-plz creates no GitHub Release (`git_release_enable =
     false`), `release.yml` does, with the tag's `CHANGELOG.md` section as
     notes.
   - Versions follow Cargo's SemVer rules, also below 1.0: a breaking change
     (`!`) bumps `0.x` to `0.(x+1).0`, everything else the patch version.
     The bump comes from these titles alone. Amended 2026-12-22:
     `cargo-semver-checks` is off (`semver_check = false`). It compared the
     `pub` items of the library target, which only the binary and the tests
     use, and proposed a minor release for internal clean-ups. It never
     covered the HTTP API, `config.toml` or federation, so a break there
     needs the `!`. Turn it on again if the library is published.
   - It acts through a **GitHub App** (installation token), so its tag starts
     `release.yml` and its PR gets CI; the App is a bypass actor of
     `protect-release-tags`. Without the App configured the jobs are
     skipped.
   - The first release `v0.1.0` is tagged by hand from the curated
     `CHANGELOG.md`; the release PR job waits for that tag.
3. **No registry publishing for now.** `publish = false` stays. Operators
   install the binaries or the container image (§5.7.4); nobody needs the
   crate from a registry yet. Publishing to **crates.io** is the right
   target once the library API (ADR 0009) is meant for third parties: it is
   the only registry `cargo install` and other crates use by default, it
   builds docs on docs.rs, and it supports trusted publishing (OIDC) from
   GitHub Actions without a long-lived token. Switching on is a
   configuration change (see Consequences). The name `clubpub` is free on
   crates.io today.

## Alternatives considered

- **commitlint on every commit** – stricter, but checks commits that the
  squash merge throws away; needs Node.
- **amannn/action-semantic-pull-request** – the common PR title action
  (used e.g. by ratatui), but recommended with `pull_request_target` and a
  token to comment on PRs; a dozen lines of shell do the same check with no
  privileges.
- **cargo-release** – a local CLI: the maintainer chooses the bump level and
  runs it; no version inference from commits, no release PR.
- **release-please** – the same release-PR flow with a `rust` strategy, but
  Node based and generic; release-plz is Rust-native (Cargo workspaces,
  Cargo SemVer below 1.0) and common in Rust projects.
- **semantic-release** (+ semantic-release-cargo) – releases directly on each
  merge without a reviewable release PR; Node toolchain.
- **GitHub Packages** – supports npm, RubyGems, Maven, Gradle, NuGet and
  containers, **not Cargo**. ClubPub already uses its container registry
  (GHCR) for the image.
- **Other cargo registries** – self-hosted (kellnr, Gitea/Forgejo package
  registry), hosted (Cloudsmith, Shipyard, JFrog Artifactory, AWS
  CodeArtifact, GitLab's experimental registry). All are meant for private
  crates; for an open-source AGPL project they add operations or cost and
  make the crate harder to find than crates.io.
- **Publishing a placeholder now to reserve the name** – crates.io's usage
  policy forbids name squatting; only a real, working release is
  acceptable, and published versions cannot be deleted after 72 hours
  (only yanked).

## Consequences

- Contributors write Conventional Commit PR titles; CONTRIBUTING.md
  explains types, scopes, `!` and how versions follow.
- Contributors no longer edit `CHANGELOG.md` or the version. Notes that
  operators need (migrations, configuration, breaking API changes, §5.7.5)
  go into the PR description; the maintainer adds them to the release PR
  before merging it. If `main` moves on after such an edit, release-plz
  closes the edited release PR and opens a fresh one (the edit is kept in
  the closed PR and has to be carried over).
- The repository owner sets up a GitHub App, the variable
  `RELEASE_APP_CLIENT_ID`, the secret `RELEASE_APP_PRIVATE_KEY`, the App as
  bypass actor in `protect-release-tags`, and `pr title` as required check
  (`docs/maintainers/releasing.md`).
- §5.7.5 no longer requires a signed tag: tags made by the release App are
  created through the GitHub API. Hand-made tags may still be signed.
- **To publish on crates.io later:** add an `include` list to `Cargo.toml`
  (today `cargo package` would ship `demo/`, `site/` and `docs/`), remove
  `publish = false`, publish the first version by hand, configure trusted
  publishing for `viberfasend/clubpub` and `release-plz.yml` on crates.io,
  then set `git_only = false` in `release-plz.toml` and give the `release
  tag` job `id-token: write`. A new ADR records that decision.

## Sources

- Conventional Commits 1.0: https://www.conventionalcommits.org/en/v1.0.0/
- release-plz configuration (`git_only`, `release_always`,
  `features_always_increment_minor`, changelog): https://release-plz.dev/docs/config
- release-plz and GitHub tokens: https://release-plz.dev/docs/github/token
- release-plz quickstart and trusted publishing: https://release-plz.dev/docs/github/quickstart
- GITHUB_TOKEN does not trigger workflows: https://docs.github.com/en/actions/security-for-github-actions/security-guides/automatic-token-authentication
- Ruleset bypass for apps: https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/creating-rulesets-for-a-repository
- GitHub Packages supported registries: https://docs.github.com/en/packages/learn-github-packages/introduction-to-github-packages
- crates.io trusted publishing: https://rust-lang.github.io/rfcs/3691-trusted-publishing-cratesio.html and https://blog.rust-lang.org/2025/07/11/crates-io-development-update-2025-07/
- crates.io usage policy (name squatting, deletion): https://crates.io/policies
- Cargo SemVer compatibility: https://doc.rust-lang.org/cargo/reference/semver.html
- cargo-release: https://github.com/crate-ci/cargo-release
- release-please: https://github.com/googleapis/release-please
- amannn/action-semantic-pull-request: https://github.com/amannn/action-semantic-pull-request
- ratatui (PR title check + release-plz): https://github.com/ratatui/ratatui/tree/main/.github/workflows
- kellnr: https://kellnr.io, Cloudsmith Cargo: https://docs.cloudsmith.com/formats/cargo-registry
