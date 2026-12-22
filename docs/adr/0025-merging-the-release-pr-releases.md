# 0025 – Merging the release PR releases; no hand-pushed tag

- Status: Accepted
- Date: 2026-12-22
- Spec: §5.7.5
- Relates to: 0018 (release automation), 0021 (admin-only publishing: its
  "the admin tags" and tag-based protection are replaced here), 0023 (release
  PR on demand, unchanged)

## Context

A release took three actions: start `Release PR` and merge it, push the tag
`vX.Y.Z` from a local clone, approve the run (ADR 0021). The tag step adds
nothing a reviewer has not already decided by merging, can be put on the
wrong commit, and needs a clone. The owner wants all viberfasend
repositories to release the same way, with the same branch and tag rules:
merge the release PR, approve, done.

## Decision

- release-plz, its release PR, its branch, its title `chore: release vX.Y.Z`
  and its version rules stay (ADR 0018, ADR 0023).
- `release.yml` runs on every push to `main`, and by `workflow_dispatch`.
  Its job `plan` (GitHub-hosted, read-only, `scripts/release.py`) releases
  only if the version in `Cargo.toml` has no tag **and** the commit is the
  release PR's squash commit (`chore: release vX.Y.Z (#NN)`) or the run was
  started by hand. A release title that names another version than
  `Cargo.toml` fails the run. Otherwise all other jobs are skipped.
- The build jobs are unchanged (ADR 0021): read-only token on the
  third-party runners, no caches.
- The publishing job runs in the environment `release`, which accepts **only
  the branch `main`** and needs an owner's approval. It attests the binaries,
  pushes the image, then uploads the assets into a draft GitHub Release and
  publishes it. Publishing creates the tag `vX.Y.Z` on the released commit,
  with `GITHUB_TOKEN`.
- `ci.yml` gets a last job `CI passed` that needs every other job. It is the
  only required check, so that the ruleset is the same in all repositories.
  `pr title` still runs but is not required (ADR 0018 planned that; the
  ruleset never required it).
- The tag ruleset `protect-release-tags` drops its rule that restricts
  **creating** `v*` tags. Changing and deleting them stays restricted.

## What this gives up

- **Any workflow with `contents: write`, and anyone with the Write role, can
  create a `v*` tag.** GitHub Actions cannot be named as a bypass actor, so
  the rule cannot stay for people and be lifted for the release job alone.
- A release is no longer pinned to the workflow file of a commit that only an
  admin could tag. The workflow that publishes is the one on `main`, and
  `protect-main` requires a pull request and the check `CI passed`, but no
  review. So the real boundary is who has the Write role (admins only;
  contributors work from forks).
- Attestations are signed on `refs/heads/main`, not on the release tag.

## Why this is acceptable

- A tag no longer triggers or publishes anything. `release.yml` has no tag
  trigger.
- Publishing needs the environment `release`: a run on any other branch or
  on a tag is refused, and a run on `main` waits for an owner.
- Published releases get their assets only in that job, and a tag, once
  created, cannot be moved or deleted by non-admins.
- There are still no release secrets.
- The gap of ADR 0021 is unchanged and still closed the same way: a workflow
  on a branch can ask for `packages: write` or `contents: write`, so only
  admins have the Write role.

A stray tag can still cause trouble: a tag for the pending version makes
`plan` skip that release, and a tag with a higher version keeps `latest` from
moving and is what release-plz counts from. An admin deletes it. A `v*` tag
pushed by a person onto a commit from before this change would start the old
`release.yml` of that commit; it builds, and the environment then refuses to
publish it.

## Consequences

- Merging the release PR starts the release. Complete the `CHANGELOG.md`
  section **before** merging. If it was merged too early, reject the
  approval, fix it in a `docs(changelog): …` PR and start `Release` by hand.
- **A failed release** (also a half-done one, such as an image on GHCR
  without a GitHub Release) has no tag yet. "Re-run failed jobs" builds
  nothing new and publishes the same binaries from the same commit; the image
  tags are pushed again and a leftover draft is replaced. If the code must
  change, merge the fix and start `Release` by hand: it releases the current
  `main` as that version and overwrites the image tags. An image that was
  pushed before the failure may have been pulled in between.
- While a release is not tagged, `Release PR` refuses to run, so that
  release-plz does not propose the next version on top of it.
- Verifying a release from here on:
  `gh attestation verify … --signer-workflow
  viberfasend/clubpub/.github/workflows/release.yml --source-ref
  refs/heads/main`. Releases up to 0.4.0 keep `--source-ref
  refs/tags/vX.Y.Z`.
- Tags are lightweight tags made by GitHub. Spec §5.7.5 has not required
  signed tags since ADR 0018.
- The environment and the ruleset must be changed by the owner
  (`docs/maintainers/releasing.md`, "One-time setup").

## Alternatives considered

- **Keep the hand-pushed tag (ADR 0021):** the strongest tag protection, but
  one manual step per release and a different flow from the other
  repositories.
- **A GitHub App or token that may bypass the tag ruleset:** keeps the
  creation rule, but is a credential to store and guard (rejected in ADR 0021
  for the same reason).
- **release-plz `release` command to tag on merge:** it would tag before the
  artefacts exist and before the approval; a failed build would leave a tag
  without a release.
