# 0023 – Release PR on demand instead of on every push to `main`

- Status: Accepted; "only an admin tags" is superseded by [ADR 0025](0025-merging-the-release-pr-releases.md)
- Date: 2026-12-19
- Spec: §5.7.5
- Relates to: 0018 (release automation), 0021 (admin-only publishing)

## Context

`.github/workflows/release-plz.yml` ran on every push to `main` (ADR 0018,
kept by ADR 0021). Right after v0.1.0, merging two docs-only PRs (#67, #70)
opened the release PR #71 `chore: release v0.1.1`. release-plz bumps the
version for any commit since the last tag, but `release-plz.toml` leaves
`docs`, `test`, `ci`, `build` and `chore` out of the changelog, so the PR
proposed a release with an empty `CHANGELOG.md` section. The maintainer wants
to decide when a release is prepared, not have a release PR follow every
merge.

## Decision

The workflow `Release PR` runs only on `workflow_dispatch`. A maintainer
starts it on `main` when a release is due:

```sh
gh workflow run release-plz.yml --repo viberfasend/clubpub --ref main
```

Everything else stays as in ADR 0018 and ADR 0021: release-plz computes the
version and the changelog section from the Conventional Commit titles since
the last tag, opens or updates the release PR with `GITHUB_TOKEN`, starts
CI on the release branch, and only an admin tags and approves the release.

## Consequences

- No release PR appears on its own; merges to `main` leave an open release
  PR unchanged. Before merging a release PR, run the workflow again if
  `main` moved, or the release misses the newest commits.
- The workflow still refuses any ref but `main` (job condition), so a
  dispatch on another branch does nothing.
- Running it needs the *Write* role on Actions; contributors cannot start
  it from forks.

## Alternatives considered

- **Keep the push trigger and skip docs-only pushes** (`paths-ignore` or a
  check for releasable commits): still opens release PRs nobody asked for
  after every `fix`/`feat`, and the rule would need to mirror the changelog
  parsers.
- **Close unwanted release PRs by hand:** release-plz reopens one on the next
  push; the noise stays.
