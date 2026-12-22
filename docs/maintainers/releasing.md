# Releasing

How a ClubPub release is made (spec §5.7.5, [ADR 0018](../adr/0018-release-automation-and-registry.md),
[ADR 0025](../adr/0025-merging-the-release-pr-releases.md)).
Contributors only need the PR title rules in
[CONTRIBUTING.md](../../CONTRIBUTING.md#commit-messages-and-pr-titles).

## Overview

```text
PRs, squash-merged into main (title: "feat(api): …")
  |
  |  admin runs the workflow "Release PR" (release-plz.yml, by hand)
  v
release PR "chore: release vX.Y.Z" (+ CI started on it)
  |
  |  admin completes the CHANGELOG section and merges
  v
main
  |
  |  release.yml starts by itself: static musl binaries (native x86_64 + arm64)
  |
  |  owner approves the `release` environment in the run
  v
image ghcr.io/viberfasend/clubpub:X.Y.Z (from the binaries),
then the GitHub Release and the tag vX.Y.Z
```

Merging the release PR releases; nobody pushes a tag. Publishing waits for an
owner's approval, and there is no release App and no release secret (ADR 0021,
ADR 0025).

| Piece | File |
|---|---|
| PR title check (job `pr title`) | `.github/workflows/pr-title.yml` |
| Release PR (job `release PR`) | `.github/workflows/release-plz.yml` |
| Version and changelog rules | `release-plz.toml` |
| Build and publish a release, create its tag | `.github/workflows/release.yml` |
| Release decision and notes | `scripts/release.py` |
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
2. **Set up the environment `release`** (Settings → Environments). A workflow
   that names a missing environment creates it without any protection:
   - deployment branches and tags → *Selected branches and tags* → the
     **branch** `main`, and nothing else (remove the old `v*` tag entry);
   - *Required reviewers*: the owner(s); leave *Prevent self-review* off
     while there is a single admin, or nobody can approve.

   ```sh
   ADMIN_ID=$(gh api users/andi1984 -q .id)
   gh api -X PUT repos/viberfasend/clubpub/environments/release --input - <<EOF
   {"deployment_branch_policy":{"protected_branches":false,"custom_branch_policies":true},
    "prevent_self_review":false,"reviewers":[{"type":"User","id":$ADMIN_ID}]}
   EOF
   gh api -X POST repos/viberfasend/clubpub/environments/release/deployment-branch-policies \
     -f name=main -f type=branch
   # delete the old tag policy: list the ids, then delete the one named v*
   gh api repos/viberfasend/clubpub/environments/release/deployment-branch-policies
   gh api -X DELETE repos/viberfasend/clubpub/environments/release/deployment-branch-policies/<id>
   ```
3. **Tag ruleset** `protect-release-tags` on `v*`: remove *Restrict
   creations* (the release job creates the tag with `GITHUB_TOKEN`). Keep
   *Restrict updates*, *Restrict deletions* and *Block force pushes*, with
   only the repository role *Admin* as bypass actor.
4. **Ruleset `protect-main`:** the required status check is `CI passed`
   (source GitHub Actions), the last job of `ci.yml`, which needs all its
   other jobs.
5. Keep the repository setting *Pull requests → Allow squash merging →
   Default commit message: Pull request title* (it is set today; the PR
   title check relies on it).
6. Grant the *Write* role only to admins; contributors work from forks. A
   writer could otherwise push images to GHCR from a branch workflow
   (ADR 0021).

## Making a release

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
   `### Changed` as in the 0.2.0 section; the PR descriptions of the merged
   PRs say what operators must do. Reword generated lines where helpful.
   Do this last: if `main` gets new commits after your edit and you run the
   workflow again, release-plz closes the edited PR (it never overwrites
   someone else's commits) and opens a new one; copy your edit over.
3. **Check the version.** Below 1.0: `!` (breaking) → `0.(x+1).0`, everything
   else → patch. If a breaking change was merged without `!`, change the
   version in `Cargo.toml` and the heading in the release PR by hand (or run
   `release-plz set-version clubpub@X.Y.0` locally and push).
4. **Merge** the release PR (squash). Keep the title
   `chore: release vX.Y.Z`: it is how `release.yml` recognises a release. If
   you changed the version by hand, change the title to match.
5. **Approve** the `release` environment in the `Release` run (Actions →
   *Review deployments*). The image, the GitHub Release and the tag follow
   within a few minutes. If the changelog section was merged incomplete,
   reject instead, fix it in a `docs(changelog): …` PR and start the workflow
   by hand (below).
6. Run the manual interoperability protocol (§5.8.1) against the staging
   instance for the release.

Not every merge needs a release. Commits of type `docs`, `test`, `build`, `ci` and `chore` do not
appear in the changelog but still count for a patch release.

## Retrying a failed release

The tag is created last, so a release that failed has none, even if its image
is already on GHCR.

- **Same code** (runner problem, expired approval, network): *Re-run failed
  jobs* on the run. It publishes the same commit; image tags are pushed again
  and a leftover draft release is replaced.
- **A fix is needed:** merge it, then
  `gh workflow run release.yml --repo viberfasend/clubpub --ref main`. This
  releases the current `main` as the version in `Cargo.toml`, so add what
  changed to that version's `CHANGELOG.md` section in the fix PR. An image
  pushed by the failed run is overwritten.

`Release PR` refuses to run until the pending release is tagged.

## Using a release image

```sh
docker pull ghcr.io/viberfasend/clubpub:X.Y.Z      # exact version (recommended)
docker pull ghcr.io/viberfasend/clubpub:X.Y        # newest patch of X.Y
gh attestation verify oci://ghcr.io/viberfasend/clubpub:X.Y.Z \
  --repo viberfasend/clubpub --source-ref refs/heads/main \
  --signer-workflow viberfasend/clubpub/.github/workflows/release.yml
gh attestation verify clubpub-x86_64 --repo viberfasend/clubpub \
  --source-ref refs/heads/main \
  --signer-workflow viberfasend/clubpub/.github/workflows/release.yml
```

Releases up to 0.4.0 were built from their tag: use
`--source-ref refs/tags/vX.Y.Z` for them. To check that an attestation
belongs to the release commit, add
`--source-digest "$(git rev-parse 'vX.Y.Z^{commit}')"`.

`deploy/compose.yml` takes the version from `CLUBPUB_VERSION` (default
`latest`); pin it in `.env` next to the compose file and change it to
upgrade.

## If something goes wrong

- **No release PR appears:** check the run of `Release PR`: "not permitted to
  create or approve pull requests" means setup step 1 is missing. The workflow never runs on its
  own (ADR 0023).
- **The release PR has no checks:** the step "Run CI on the release
  branch" failed or was skipped; start CI by hand: `gh workflow run ci.yml
  --ref <release branch>`.
- **Merging the release PR released nothing** (only `plan` ran): the squash
  commit's title is not `chore: release vX.Y.Z (#NN)`, or the tag exists
  already. Start `Release` by hand if the version is not tagged.
- **`release.yml` fails at "Check static linking, architecture and
  version":** the binary does not report the version in `Cargo.toml`.
- **The run waits forever:** the `release` environment needs an approval
  (*Review deployments*).
- **"Branch main is not allowed to deploy":** setup step 2 is missing.
- **"Release notes from CHANGELOG.md" fails:** `CHANGELOG.md` has no
  `## [X.Y.Z]` heading for the version. Fix it in a PR and start `Release` by
  hand.
- **The GitHub Release step fails on the tag:** setup step 3 is missing. If it
  fails with 403 after a newer commit on `main` changed a workflow file, start
  `Release` by hand instead of re-running the old run.

## Publishing the crate (not enabled)

The crate is not published to any cargo registry (`publish = false`,
`git_only = true`); see ADR 0018 for why and for the steps to enable
crates.io with trusted publishing.
