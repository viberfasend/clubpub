# 0021 – Release image from the release binaries, admin-only publishing, no release App

- Status: Accepted; tagging by the admin, the tag trigger and the tag-only environment are superseded by [ADR 0025](0025-merging-the-release-pr-releases.md)
- Date: 2026-12-18
- Spec: §5.7.5
- Relates to: 0018 (release automation; its release App is replaced here)

## Context

ADR 0018 designed the release flow (release PR → tag → `release.yml`), but
nothing was ever released: the release App was not set up and `v0.1.0` was
never tagged. Operators therefore build the image on their server, which
takes about ten minutes. `release.yml` itself had three problems:

- The image job compiled the whole project a second time inside buildx,
  for `arm64` under QEMU emulation (budget 90 minutes), instead of using the
  binaries the same workflow had just built.
- The binaries were cross-compiled with `cross`, which was itself compiled
  from source on every run (`cargo install cross`).
- The release assets did not exist under the names the release step used:
  `upload-artifact` kept the `target/<triple>/release/` path, so
  `artifacts/clubpub-x86_64` was never there, and the checksum files named
  the `target/…` path.

The owner also wants releases to be startable by repository admins only,
and the release App of ADR 0018 is a credential to create, store and guard
for a step an admin can do in one command.

## Decision

- **Binaries** are built natively per architecture on Blacksmith runners
  (`blacksmith-8vcpu-ubuntu-2404` and `…-arm`) inside the pinned
  `rust:1-alpine` image – the musl toolchain `Dockerfile` already uses – so
  neither `cross` nor QEMU is needed. The job checks that the binary is
  static, built for the runner's architecture, and that `clubpub --version`
  equals the tag. It has a read-only token and no secrets.
- **The image** is assembled from those binaries with `Dockerfile.release`:
  `FROM scratch` plus `COPY` only, so a multi-arch build needs no emulation
  and takes seconds. `Dockerfile` stays for local and self builds.
- **Tags and metadata** come from `docker/metadata-action`: `X.Y.Z`, `X.Y`,
  the major alone from 1.0 on, `latest` only when the tag is the highest
  `v*` tag (a re-run of an old release cannot move it back). OCI labels and
  annotations, BuildKit SBOM and provenance (`mode=max`), and
  `actions/attest-build-provenance` attestations for the binaries and the
  image (`gh attestation verify`).
- **One publishing job** (GitHub Release and image) on a GitHub-hosted
  runner, after the binaries. Write tokens and the OIDC token for
  attestations never reach the third-party runner. The image is pushed
  before the GitHub Release is created, so the release notes' `docker pull`
  line always works.
- **No build caches** in the release. Caches written on `main` are readable
  by tag runs, so a cache would let any workflow on `main` influence a
  release (cache poisoning). With native runners and no QEMU the build is
  fast without one; the image build has nothing to cache.
- **No release App; the admin tags.** release-plz still opens and updates
  the release PR on every push to `main` (since ADR 0023: only when a
  maintainer starts it by hand) (version and CHANGELOG from the
  Conventional Commits), now with `GITHUB_TOKEN`. Events of that token start
  no workflows, so the job then starts `ci.yml` on the release branch with
  `workflow_dispatch` (the documented exception); the check runs attach to
  the head commit and satisfy the required checks. This needs the setting
  "Allow GitHub Actions to create and approve pull requests". After merging
  the release PR an admin pushes `vX.Y.Z`; `release.yml` refuses a tag whose
  version differs from `Cargo.toml` or has no CHANGELOG section.
- **Admin-only publishing**, in two layers:
  1. The tag ruleset `protect-release-tags` lets only admins create `v*`
     tags; no bot is a bypass actor. For a tag push GitHub runs the workflow
     file of the tagged commit, so a branch cannot change what a release
     does.
  2. The publishing job runs in the environment `release`: deployment
     policy "tags `v*`" only, the admin as required reviewer (self-review
     allowed while there is one admin). A job on a branch that names the
     environment is refused before it sees anything, and re-runs need the
     approval again.
  There are no release secrets at all, so none can leak to a branch.
  The remaining gap – a workflow on a branch can request `packages: write`
  and push to GHCR with `GITHUB_TOKEN` – is closed by giving the write role
  only to admins (contributors work from forks), as today.
- **Version rule unchanged** (ADR 0018, Cargo SemVer below 1.0).

## Consequences

- A release takes a few minutes; the server only pulls.
- Every release is two admin actions: push the tag, approve the run.
- GitHub Actions may create and approve pull requests in this repository.
  Pull requests need no approvals today (`protect-main`), so this grants
  workflows nothing beyond opening PRs; revisit it if approvals become
  required.
- The image tag changes from `vX.Y.Z` to `X.Y.Z` (no image was ever
  published under the old scheme).
- `RUST_IMAGE` in `release.yml` is pinned by digest and must be bumped by
  hand together with `Dockerfile`'s base image.

## Alternatives considered

- **Native per-arch image builds plus a manifest merge:** needed only if the
  image compiled the code; with prebuilt binaries it adds jobs for nothing.
- **`cargo-zigbuild` or `cross` (prebuilt):** cross-compilation where native
  runners are available adds a toolchain and risk without a speed gain.
- **Keep the release App (ADR 0018):** fully automatic tag on merge, but a
  private key to store and guard (it may bypass the tag ruleset) for one
  command per release.
- **A `workflow_dispatch` "cut release" workflow instead of release-plz:**
  `workflow_dispatch` is open to every writer, and committing the version to
  the protected `main` needs an App or token bypass; it would replace
  release-plz with own scripts.
- **A personal access token instead of the App:** a long-lived credential
  tied to a person.
- **A personal access token for GHCR in the environment:** would also stop
  branch workflows from pushing images, but is a long-lived credential tied
  to a person; not worth it while only admins have write access.
