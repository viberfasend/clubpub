# Releasing

How a ClubPub release is made (spec §5.7.5, [ADR 0018](../adr/0018-release-automation-and-registry.md)).
Contributors only need the PR title rules in
[CONTRIBUTING.md](../../CONTRIBUTING.md#commit-messages-and-pr-titles).

## Overview

```text
PR "feat(api): …"  --squash-->  main
                                  |
            admin: Run workflow "Release PR" (release-plz.yml, by hand)
                                  |
                                  v
                       release PR "chore: release v0.2.0"
                                                              (+ CI started on it)
                                                                  |
                                          admin completes CHANGELOG, merges
                                                                  |
                                     admin: git tag -a v0.2.0 -m v0.2.0 && git push origin v0.2.0
                                                                  |
                         release.yml: musl binaries (Blacksmith, native x86_64 + arm64)
                                                                  |
                              admin approves the `release` environment in the run
                                                                  |
                     image ghcr.io/viberfasend/clubpub:0.2.0 (from the binaries), GitHub Release
```

Only repository admins can release: only they may create `v*` tags, and the
publishing job waits for an admin's approval. There is no release App and no
release secret (ADR 0021).

| Piece | File |
|---|---|
| PR title check (job `pr title`) | `.github/workflows/pr-title.yml` |
| Release PR (job `release PR`) | `.github/workflows/release-plz.yml` |
| Version and changelog rules | `release-plz.toml` |
| Build and publish artefacts on `v*` tags | `.github/workflows/release.yml` |
| Release image (COPY of the release binaries) | `Dockerfile.release` |

## One-time setup (repository owner)

1. **Let Actions open the release PR:** Settings → Actions → General →
   Workflow permissions → keep *Read repository contents* and tick *Allow
   GitHub Actions to create and approve pull requests*. Without it the job
   `release PR` fails with "GitHub Actions is not permitted to create or
   approve pull requests".

   ```sh
   gh api -X PUT repos/viberfasend/clubpub/actions/permissions/workflow \
     -f default_workflow_permissions=read -F can_approve_pull_request_reviews=true
   ```
2. **Create the environment `release`** (Settings → Environments → New, or
   the API below) *before* the first tag – a workflow that names a missing
   environment creates it without any protection:
   - deployment branches and tags → *Selected branches and tags* → **tag**
     `v*`;
   - *Required reviewers*: the admin(s); leave *Prevent self-review* off
     while there is a single admin, or nobody can approve.

   ```sh
   ADMIN_ID=$(gh api users/andi1984 -q .id)
   gh api -X PUT repos/viberfasend/clubpub/environments/release --input - <<EOF
   {"deployment_branch_policy":{"protected_branches":false,"custom_branch_policies":true},
    "prevent_self_review":false,"reviewers":[{"type":"User","id":$ADMIN_ID}]}
   EOF
   gh api -X POST repos/viberfasend/clubpub/environments/release/deployment-branch-policies \
     -f name='v*' -f type=tag
   ```
3. **Keep the tag ruleset** `protect-release-tags` as it is: only the
   repository role *Admin* may create, move or delete `v*` tags. Add no bot
   or App to its bypass list.
4. **Make `pr title` a required check** in the ruleset `protect-main`
   (Rules → Require status checks to pass → Add checks → `pr title`, source
   GitHub Actions), next to `rustfmt`, `clippy`, `test` and
   `licences and advisories`. Do this after the check has run once on a PR,
   so GitHub offers it. The release PR gets no `pr title` run on its own
   (it is opened by `GITHUB_TOKEN`, whose events start no workflows); close
   and reopen it once before merging – your reopen starts `pr title` and
   CI.
5. Keep the repository setting *Pull requests → Allow squash merging →
   Default commit message: Pull request title* (it is set today; the PR
   title check relies on it).
6. Grant the *Write* role only to admins; contributors work from forks. A
   writer could otherwise push images to GHCR from a branch workflow
   (ADR 0021).

## First release: v0.1.0 by hand

The history before 0.1.0 is summarised by hand in `CHANGELOG.md` under
`## [Unreleased]`; a generated section would list every commit since the
start. So the first tag is made by hand, and the release PR job waits for it.

1. Open a PR `chore: release v0.1.0` that only inserts
   `## [0.1.0] - YYYY-MM-DD` (release date) directly below `## [Unreleased]`,
   leaving `## [Unreleased]` empty. `Cargo.toml` already says `0.1.0`.
   Merge it.
2. As a repository admin, tag the squash commit and push the tag:

   ```sh
   git fetch origin
   git log -1 origin/main            # the "chore: release v0.1.0" commit
   git tag -a v0.1.0 -m "v0.1.0" origin/main
   git push origin v0.1.0
   ```

3. `release.yml` builds the binaries; approve the `release` environment in
   the run (Actions → the run → *Review deployments*). It then pushes the
   image and creates the GitHub Release (notes = the `## [0.1.0]` section).
   Later releases start with the workflow `Release PR` (below); it never
   runs on its own.

## Regular releases

1. When a release is due, start the workflow by hand (ADR 0023):

   ```sh
   gh workflow run release-plz.yml --repo viberfasend/clubpub --ref main
   ```

   (or Actions → *Release PR* → *Run workflow* on `main`). The job
   `release PR` opens or updates the PR `chore: release vX.Y.Z` (label
   `release`, author: `github-actions`). Merges to `main` after that do not
   update it: run the workflow again to pick them up. It
   changes `Cargo.toml`, `Cargo.lock` and adds `## [X.Y.Z](compare link) -
   date` to `CHANGELOG.md`, built from the PR titles since the last tag. The
   job then starts CI on the release branch (`workflow_dispatch`), so the
   required checks appear on the PR. After you push an edit to the branch
   yourself, CI runs as usual.
2. **Before merging, complete the section** in the release PR (edit the
   file on the PR branch, sign off as usual). §5.7.5 requires every release
   to name:
   - database migrations (new files in `migrations/`),
   - configuration changes (new keys, changed defaults),
   - breaking API changes (`/api/v1`).

   Use `### Database migrations`, `### Configuration` and the generated
   `### Changed` as in the 0.1.0 section; the PR descriptions of the merged
   PRs say what operators must do. Reword generated lines where helpful.
   Do this last: if `main` gets new commits after your edit and you run the
   workflow again, release-plz closes the edited PR (it never overwrites someone else's commits) and
   opens a new one; copy your edit over.
3. **Check the version.** Below 1.0: `!` (breaking) → `0.(x+1).0`, everything
   else → patch. If a breaking change was merged without `!`, change the
   version in `Cargo.toml` and the heading in the release PR by hand (or run
   `release-plz set-version clubpub@0.3.0` locally and push).
4. **Merge** the release PR (squash, title stays `chore: release vX.Y.Z`).
   Nothing is released yet.
5. **Tag** the merge commit as an admin and push the tag:

   ```sh
   git fetch origin
   git log -1 --format=%s origin/main   # "chore: release vX.Y.Z (#NN)"
   git tag -a vX.Y.Z -m "vX.Y.Z" origin/main   # -s instead of -a if you have a signing key
   git push origin vX.Y.Z
   ```

   `release.yml` checks that `Cargo.toml` says `X.Y.Z` and that
   `CHANGELOG.md` has a `## [X.Y.Z]` section; a wrong tag fails before
   anything is published.
   If the release PR was merged before its section was complete, complete it
   in a `docs(changelog): …` PR and tag that merge commit instead (as for
   0.2.0): no release PR may be merged in between.
6. **Approve** the `release` environment in the `Release` run (Actions →
   *Review deployments*). The image and the GitHub Release follow within a
   few minutes.
7. Run the manual interoperability protocol (§5.8.1) against the staging
   instance for the release.

Not every merge needs a release: the release PR can stay open and collect
changes. Commits of type `docs`, `test`, `build`, `ci` and `chore` do not
appear in the changelog but still count for a patch release.

## Using a release image

```sh
docker pull ghcr.io/viberfasend/clubpub:0.1.0      # exact version (recommended)
docker pull ghcr.io/viberfasend/clubpub:0.1        # newest patch of 0.1
gh attestation verify oci://ghcr.io/viberfasend/clubpub:0.1.0 \
  --repo viberfasend/clubpub --source-ref refs/tags/v0.1.0
gh attestation verify clubpub-x86_64 --repo viberfasend/clubpub
```

`deploy/compose.yml` takes the version from `CLUBPUB_VERSION` (default
`latest`); pin it in `.env` next to the compose file and change it to
upgrade.

## If something goes wrong

- **No release PR appears:** check the run of `Release PR`. A notice "No
  tag v* yet" means the first release was not tagged yet; "not permitted to
  create or approve pull requests" means setup step 1 is missing.
- **The release PR has no checks:** the step "Run CI on the release
  branch" failed or was skipped; start CI by hand: `gh workflow run ci.yml
  --ref <release branch>`.
- **Pushing the tag fails with a rule violation:** you are not an admin, or
  the tag already exists (tags cannot be moved).
- **`release.yml` fails at "Check static linking, architecture and
  version":** `Cargo.toml`'s version differs from the tag. The release PR
  sets both; for a hand-made tag, fix `Cargo.toml` first.
- **The run waits forever:** the `release` environment needs an approval
  (*Review deployments*).
- **`release.yml` fails at "CHANGELOG section for this tag":** `CHANGELOG.md`
  has no `## [X.Y.Z]` heading for the tag. Fix the changelog in a PR, delete
  the tag (admin) and tag again.

## Publishing the crate (not enabled)

The crate is not published to any cargo registry (`publish = false`,
`git_only = true`); see ADR 0018 for why and for the steps to enable
crates.io with trusted publishing.
