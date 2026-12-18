# Releasing

How a ClubPub release is made (spec §5.7.5, [ADR 0018](../adr/0018-release-automation-and-registry.md)).
Contributors only need the PR title rules in
[CONTRIBUTING.md](../../CONTRIBUTING.md#commit-messages-and-pr-titles).

## Overview

```text
PR "feat(api): …"  --squash-->  main  --release-plz.yml-->  release PR "chore: release v0.2.0"
                                                                  |
                                                     maintainer completes CHANGELOG, merges
                                                                  |
                                       release-plz.yml creates tag v0.2.0 (release App)
                                                                  |
                         release.yml: musl binaries (Blacksmith, native x86_64 + arm64)
                                                                  |
                              admin approves the `release` environment in the run
                                                                  |
                     image ghcr.io/viberfasend/clubpub:X.Y.Z (from the binaries), GitHub Release
```

Only repository admins can start a release: only they (and the release App)
may create `v*` tags, the publishing job waits for an admin's approval, and
the App's key is only available on `main` (ADR 0021).

| Piece | File |
|---|---|
| PR title check (job `pr title`) | `.github/workflows/pr-title.yml` |
| Release PR and tag (jobs `release PR`, `release tag`) | `.github/workflows/release-plz.yml` |
| Version and changelog rules | `release-plz.toml` |
| Build and publish artefacts on `v*` tags | `.github/workflows/release.yml` |
| Release image (COPY of the release binaries) | `Dockerfile.release` |

## One-time setup (repository owner)

Until step 3 is done, the jobs in `release-plz.yml` are skipped, so merging
the automation changes nothing by itself.

1. **Create a GitHub App** (Settings → Developer settings → GitHub Apps → New),
   e.g. `clubpub-release`:
   - Homepage URL: the repository URL. Webhook: off.
   - Repository permissions: **Contents: Read and write**, **Pull requests:
     Read and write** (Metadata: read-only is added automatically). Nothing
     else; in particular no *Workflows* permission, so the App cannot change
     workflow files.
   - Where can it be installed: only this account.
   - Generate a **private key** and note the **Client ID**.
   - Install the App on **only** `viberfasend/clubpub`.

   Why an App and not `GITHUB_TOKEN`: tags and pull requests created with
   `GITHUB_TOKEN` start no workflows, so `release.yml` would not run on the
   tag and the release PR would get no CI. A fine-grained personal access
   token works too, but it acts as a person and does not expire with the job.
2. **Create the two environments** (Settings → Environments, or the API
   below; create them *before* the first run – a workflow that names a
   missing environment creates it without any protection):
   - `release-tagging`: deployment branches and tags → *Selected branches
     and tags* → branch `main`. No reviewers (release-plz runs on every
     push to `main`).
   - `release`: deployment branches and tags → *Selected branches and tags*
     → **tag** `v*`; *Required reviewers*: the admin(s); leave *Prevent
     self-review* off while there is a single admin, or nobody can approve.

   ```sh
   ADMIN_ID=$(gh api users/andi1984 -q .id)
   gh api -X PUT repos/viberfasend/clubpub/environments/release-tagging --input - <<'EOF'
   {"deployment_branch_policy":{"protected_branches":false,"custom_branch_policies":true}}
   EOF
   gh api -X POST repos/viberfasend/clubpub/environments/release-tagging/deployment-branch-policies \
     -f name=main -f type=branch
   gh api -X PUT repos/viberfasend/clubpub/environments/release --input - <<EOF
   {"deployment_branch_policy":{"protected_branches":false,"custom_branch_policies":true},
    "prevent_self_review":false,"reviewers":[{"type":"User","id":$ADMIN_ID}]}
   EOF
   gh api -X POST repos/viberfasend/clubpub/environments/release/deployment-branch-policies \
     -f name='v*' -f type=tag
   ```
3. **Store the credentials:**
   - repository variable `RELEASE_APP_CLIENT_ID` = the Client ID (Settings →
     Secrets and variables → Actions → Variables; not secret, and the jobs
     test it before the environment is entered),
   - **environment** secret `RELEASE_APP_PRIVATE_KEY` in `release-tagging`
     = the content of the `.pem` file (Settings → Environments →
     `release-tagging` → Add secret). Never a repository secret: those are
     readable from any branch, and the App may create release tags.

   ```sh
   gh variable set RELEASE_APP_CLIENT_ID --body "<client id>"
   gh secret set RELEASE_APP_PRIVATE_KEY --env release-tagging < clubpub-release.private-key.pem
   ```
4. **Let the App create release tags.** The ruleset `protect-release-tags`
   allows only repository admins to create `v*` tags. Add the App as a bypass
   actor (Settings → Rules → Rulesets → `protect-release-tags` → Bypass list →
   Add bypass → the App, mode *Always*). Or with the API, where `APP_ID` is
   the numeric App ID shown on the App's settings page:

   ```sh
   gh api repos/viberfasend/clubpub/rulesets/29428336 --method PUT --input - <<'EOF'
   { "bypass_actors": [
       { "actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "always" },
       { "actor_id": APP_ID, "actor_type": "Integration", "bypass_mode": "always" } ] }
   EOF
   ```

   The App does not need the *Administration* permission for this.
5. **Make `pr title` a required check** in the ruleset `protect-main`
   (Rules → Require status checks to pass → Add checks → `pr title`, source
   GitHub Actions), next to `rustfmt`, `clippy`, `test` and
   `licences and advisories`. Do this after the check has run once on a PR,
   so GitHub offers it.
6. Keep the repository setting *Pull requests → Allow squash merging →
   Default commit message: Pull request title* (it is set today; the PR
   title check relies on it).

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
   git tag -s v0.1.0 -m "v0.1.0" origin/main
   git push origin v0.1.0
   ```

3. `release.yml` builds the binaries; approve the `release` environment in
   the run (Actions → the run → *Review deployments*). It then pushes the
   image and creates the GitHub Release (notes = the `## [0.1.0]` section). From the next push to `main` on,
   release-plz keeps a release PR open.

## Regular releases

1. After every merge to `main`, the job `release PR` opens or updates the PR
   `chore: release vX.Y.Z` (label `release`, author: the App). It changes
   `Cargo.toml`, `Cargo.lock` and adds `## [X.Y.Z](compare link) - date` to
   `CHANGELOG.md`, built from the PR titles since the last tag. CI runs on it
   like on any PR.
2. **Before merging, complete the section** in the release PR (edit the
   file on the PR branch, sign off as usual). §5.7.5 requires every release
   to name:
   - database migrations (new files in `migrations/`),
   - configuration changes (new keys, changed defaults),
   - breaking API changes (`/api/v1`).

   Use `### Database migrations`, `### Configuration` and the generated
   `### Changed` as in the 0.1.0 section; the PR descriptions of the merged
   PRs say what operators must do. Reword generated lines where helpful.
   Do this last: if `main` gets new commits after your edit, release-plz
   closes the edited PR (it never overwrites someone else's commits) and
   opens a new one; copy your edit over.
3. **Check the version.** Below 1.0: `!` (breaking) → `0.(x+1).0`, everything
   else → patch. If a breaking change was merged without `!`, change the
   version in `Cargo.toml` and the heading in the release PR by hand (or run
   `release-plz set-version clubpub@0.3.0` locally and push).
4. **Merge** the release PR (squash, title stays `chore: release vX.Y.Z`).
   The job `release tag` sees that the commit came from a `release-plz-*`
   branch and creates the tag `vX.Y.Z` through the App; `release.yml` then
   builds and publishes the release. Nothing is released on any other push.
5. **Approve** the `release` environment in the `Release` run (Actions →
   *Review deployments*). The image and the GitHub Release follow within a
   few minutes.
6. Run the manual interoperability protocol (§5.8.1) against the staging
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

- **No release PR appears:** check the run of `Release PR and tag`. Skipped
  jobs mean `RELEASE_APP_CLIENT_ID` is not set; a notice "No tag v* yet"
  means the first release was not tagged yet.
- **Tag creation fails with a rule violation:** the App is missing from the
  bypass list of `protect-release-tags` (setup step 3).
- **The tag exists but `release.yml` did not run:** the tag was created with
  `GITHUB_TOKEN` instead of the App token.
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
