# Contributing to ClubPub

Thanks for your interest! ClubPub is at an early stage, so feedback on the
[specification](docs/spec.md) is as valuable as code. Questions go where
[`SUPPORT.md`](SUPPORT.md) says; how decisions are made is in
[`GOVERNANCE.md`](GOVERNANCE.md).

## Ways to help

- **Interoperability reports:** if you run Mastodon, Mobilizon or another
  Fediverse server and can test against a ClubPub instance, use the
  *Interoperability report* issue template.
- **Spec review:** open an issue that names the section (e.g. `§5.4.3`).
- **Code and docs:** pick an open issue (see [`docs/tasks.md`](docs/tasks.md))
  and claim it first – see below. Issues labelled `good first issue` are meant
  for newcomers.
- **Clubs in the Saarland** interested in the pilot: open an issue or get in
  touch with the maintainers.

## Issue first: claim before you code

Every pull request belongs to an issue. This keeps two people from doing the
same work.

1. **Find or open an issue.** For anything bigger than a typo, open an issue
   first and wait for a maintainer to confirm the direction – especially if it
   changes behaviour (which means changing the spec, see below).
2. **Claim it.** Comment "I'd like to work on this" on the issue. Do not start
   on an issue that is already assigned to someone else.
3. **A maintainer assigns you.** The assignee is the claim. Until you are
   assigned, someone else may be picked.
4. **Show progress.** Open a **draft pull request** within **7 days** of being
   assigned, even if it is not finished. A claim without a draft PR expires
   after 7 days: the maintainer unassigns you and the issue is free again. If
   you need longer, say so in the issue – that is fine.
5. **Let go openly.** If you cannot continue, comment so; your work in progress
   is still welcome as a starting point for someone else.

One claimed issue per new contributor at a time, please.

## The workflow: spec → test → code

1. **Spec.** [`docs/spec.md`](docs/spec.md) is the single source of truth. A
   change in behaviour starts there, with a row in the change log (§0.2). If
   something is unclear, ask in an issue before writing code.
2. **Test.** Every acceptance criterion (§5.8, `AC-xx`) has a test in
   [`tests/acceptance.rs`](tests/acceptance.rs) whose name carries the
   criterion. Features not yet built are `#[ignore]`d. Enable or sharpen the
   test first, then write the code.
3. **Code.** Public functions that implement spec behaviour cite their
   section in the doc comment, e.g. `/// Spec: §5.5 Incoming activities`.
   Protocol behaviour is marked `[Spec]` (W3C) or `[Conv]` (Mastodon or
   Mobilizon convention).

Architecture decisions go into [`docs/adr/`](docs/adr/) as numbered ADRs.

## Branches and pull requests

`main` is protected: **nobody pushes to it directly**, maintainers included.
Every change – code, docs, CI – goes through a branch and a pull request with
passing CI and a review.

```sh
# once: fork on GitHub, then
git clone git@github.com:<you>/clubpub.git
cd clubpub
git remote add upstream https://github.com/viberfasend/clubpub.git

# for each change: a fresh branch from the current upstream main
git fetch upstream
git switch -c fix/short-description upstream/main
# … work, commit with sign-off (see below) …
git push -u origin fix/short-description
```

Then open the pull request against `main`:

- Put `Closes #N` in the description so the issue closes on merge.
- Keep **"Allow edits and access to secrets by maintainers"** (shown as
  "Allow edits by maintainers" on some forks) enabled. It is on by default and
  can be changed in the PR sidebar. With it, maintainers can resolve merge
  conflicts, rebase onto `main` or make small fixes directly on your PR branch
  instead of waiting for a round trip. Forks owned by an **organization**
  cannot grant this: fork into your personal account if you can; otherwise a
  maintainer may take your commits into their own PR and credit you with
  `Co-authored-by:`.
- **Keep it small.** One issue, one concern. A focused PR of a few hundred
  lines gets reviewed in days; a large one may wait weeks or be asked to be
  split. Refactorings, formatting and dependency bumps go in separate PRs.
- **Do not touch unrelated files.** Changes to `.github/workflows/`,
  `build.rs`, `Cargo.toml`/`Cargo.lock`, `deny.toml`, `Dockerfile` or
  `deploy/` need a reason stated in the issue and get extra review (see
  [`docs/maintainers/pr-review.md`](docs/maintainers/pr-review.md)).

### Before you open a pull request

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
```

CI runs the same checks plus the ones below. New dependencies must have a
licence compatible with AGPL-3.0 ([ADR 0003](docs/adr/0003-license-agpl.md)).

## What CI checks and how to run it locally

| Check (job name) | Workflow | Run locally |
|---|---|---|
| `rustfmt` | `ci.yml` | `cargo fmt --all --check` |
| `clippy` | `ci.yml` | `cargo clippy --all-targets --locked -- -D warnings` |
| `test` | `ci.yml` | `cargo test --locked` |
| `msrv` | `ci.yml` | `cargo +1.94.0 check --locked --all-targets` (the `rust-version` in `Cargo.toml`) |
| `licences and advisories` | `ci.yml` | `cargo deny check` ([`deny.toml`](deny.toml)) |
| `hidden characters and lockfile` | `ci.yml` | `python3 scripts/check-hidden-chars.py` and `cargo metadata --locked --format-version 1 >/dev/null` |
| `actionlint`, `zizmor` | `workflow-lint.yml` | `actionlint` and `uvx zizmor@1.33.1 .` (only when you touch `.github/`) |
| `build` | `pages.yml` | see [`site/README.md`](site/README.md) (project page; only when it or the code it describes changes) |
| `dependency review` | `dependency-review.yml` | – (GitHub service; `cargo deny check` covers the same ground) |
| `CodeQL (rust)`, `CodeQL (actions)` | `codeql.yml` | – (results under *Security → Code scanning*) |
| Scorecard | `scorecard.yml` | – (runs on `main` and weekly only) |

- **`Cargo.lock` is committed** and every build uses `--locked`: if you change
  dependencies, commit the updated lock file.
- **Hidden characters:** the check fails on Unicode bidirectional controls
  ("Trojan Source", CVE-2021-42574), zero-width and other invisible
  characters, a byte order mark that is not at the start of a file, Unicode
  tag characters, runs of variation selectors, stray control characters and
  invalid UTF-8. Umlauts, typographic punctuation and emoji are fine. If you
  really need such a character, write it as an escape (`"\u{200b}"`). Use
  `--changed origin/main` to check only your changed files; the script's own
  tests run with `python3 -m unittest discover -s scripts/tests`.
- **`CI passed`** is the one required check: it fails if any job of `ci.yml`
  failed or was cancelled.
- **Dependency review** fails a pull request that adds a dependency with a
  known vulnerability or a licence outside the list in `deny.toml`.
- **CodeQL** does not analyse `tests/` and `examples/`: test fixtures such as
  literal passwords are not shipped and would only produce false positives.
  `#[cfg(test)]` modules inside `src/` are analysed; a maintainer dismisses
  their fixture alerts as "used in tests". Production code never contains
  literal credentials.

**Pull requests from forks.** Workflows for pull requests from external
contributors only start after a maintainer approves the run (repository
policy for all outside contributors), so a first CI result may take a while –
that is a safety default, not a judgement of your PR.
The workflows use the `pull_request` trigger: your code runs with a read-only
token and no secrets. Actions are pinned to full commit SHAs and updated by
Dependabot; a new push to a pull request cancels its runs still in progress,
and every job has a timeout. Changes to `.github/workflows/` get extra review.

**Runners.** Pull requests (from forks and from branches) run on free
GitHub-hosted runners (`ubuntu-latest`). Pushes to `main` run the Rust jobs on
faster [Blacksmith](https://www.blacksmith.sh/) runners, and releases build
the binaries there; job names and steps are identical, so results are the
same. Pull request jobs are never routed to Blacksmith.

## Code conventions

- **Language:** English for code, comments, docs and commit messages. Texts
  for end users (mails, date lines, category labels) live in the locale modules
  `src/locale/` in every built-in language (spec §5.14,
  [ADR 0008](docs/adr/0008-english-as-repository-language.md)).
- **Commits:** small and self-contained, in the style described below.
- **No unwrap/expect** outside tests; errors go through `src/error.rs`.

## Commit messages and PR titles

ClubPub uses [Conventional Commits 1.0](https://www.conventionalcommits.org/en/v1.0.0/).
Pull requests are **squash-merged**, and the squash commit on `main` takes
the **PR title** as its message. So the PR title is what counts: the
`pr title` check fails until it has the form

```text
type(scope)!: description
```

- **type** – one of:

  | Type | For | Release effect |
  |---|---|---|
  | `feat` | new behaviour for users, operators or API clients | CHANGELOG "Added" |
  | `fix` | a bug fix | CHANGELOG "Fixed" |
  | `perf`, `refactor`, `revert` | performance work, restructuring, reverting an earlier change | CHANGELOG "Changed" |
  | `docs`, `test`, `build`, `ci`, `chore` | documentation, tests, build and dependencies, CI, everything else | not listed |

- **scope** (optional) – a lowercase area in parentheses, e.g. `(api)`,
  `(federation)`, `(feeds)`, `(deps)`.
- **`!`** before the colon marks a **breaking change**: removed or renamed
  API fields or routes, configuration keys without a default, anything an
  operator or API client has to act on. Explain it in the PR description; a
  `BREAKING CHANGE:` footer in the description is welcome but the `!` in the
  title is what the tooling reads.
- **description** – imperative, lowercase start, no full stop, ideally under
  72 characters. A spec section or task in parentheses is fine.

Examples:

```text
feat(api): add club search to /api/v1/clubs
fix(federation): retry deliveries on 429 without Retry-After
feat(config)!: require [legal] terms_path in production
docs: explain the restore procedure (§5.7.5)
build(deps): bump tokio from 1.54.2 to 1.55.0
revert: feat(api): add club search
```

GitHub's *Revert* button proposes `Revert "…"`; rename it to `revert: …`.
Commits inside your branch should follow the same style, but they are not
checked – only the PR title ends up on `main`.

**How versions are derived.** Releases are prepared by
[release-plz](https://release-plz.dev/) ([ADR 0018](docs/adr/0018-release-automation-and-registry.md)).
When a release is due, a maintainer starts it, and it opens a release PR
`chore: release vX.Y.Z` that bumps
the version in `Cargo.toml` and adds a `CHANGELOG.md` section built from the
PR titles since the last tag. While ClubPub is below 1.0, a breaking change
(`!`) bumps `0.x.y` to `0.(x+1).0` and everything else bumps the patch
version; from 1.0 on, `feat` bumps the minor and `!` the major version
([Cargo's SemVer rules](https://doc.rust-lang.org/cargo/reference/semver.html)).
A maintainer merges the release PR when a release is due, which builds the
binaries and the container image; after an owner's approval they are
published and tagged `vX.Y.Z`
([ADR 0025](docs/adr/0025-merging-the-release-pr-releases.md)). So you do
**not** change the version or `CHANGELOG.md` in your PR. If operators have to
act on your change – a database migration, a new or changed configuration
key, a breaking API change (spec §5.7.5) – say so in the PR description; the
maintainer adds it to the release PR.
Details for maintainers: [`docs/maintainers/releasing.md`](docs/maintainers/releasing.md).

## Clean, linear history

The history of `main` stays linear: one commit per pull request, no merge
commits anywhere.

- `main` accepts **squash merges only**. Merge commits and rebase merges are
  disabled in the repository settings, and a ruleset requires linear history.
- Update a branch by **rebasing** onto `main` (commands below), never with
  `git merge main` and never with GitHub's "Update branch" merge button – use
  **"Update with rebase"** instead.
- Recommended once: `git config pull.rebase true`, so `git pull` rebases too.
- After a rebase push with `git push --force-with-lease` (never plain
  `--force`); this only touches your own PR branch.

Maintainers and AI coding agents follow the same rules.

## Keeping your branch up to date and resolving conflicts

Update your branch only when needed: GitHub shows a conflict, CI on `main`
changed under you, or a maintainer asks. **Rebase, do not merge `main` into
your branch** – merge commits from `main` make the history hard to review.

```sh
git fetch upstream
git switch fix/short-description
git rebase upstream/main
# on conflicts: git status lists the files; edit them, remove the
# <<<<<<< ======= >>>>>>> markers, then for each file:
git add path/to/file
git rebase --continue          # repeat until done; git rebase --abort starts over
cargo fmt --all && cargo clippy --all-targets -- -D warnings && cargo test
git push --force-with-lease    # never plain --force
```

If you get stuck, say so in the PR. With maintainer edits allowed (see above),
a maintainer can do the rebase for you. Pull requests are **squash-merged**, so
you do not need to tidy your commits; the PR title becomes the commit message.

## Competing pull requests

Sometimes two pull requests solve the same issue anyway. Then:

1. The PR that is **ready first** (not draft), has **passing CI** and **matches
   the spec** is taken. The assigned claim counts: a PR from someone who
   skipped the claim does not win just by being faster.
2. If both have good parts, a maintainer may **combine** them and credit both
   authors with `Co-authored-by:` lines in the squash commit.
3. The other PR is closed with thanks and a link. It is never personal – this
   is why we ask you to claim first.

## Reviews and response times

- A maintainer aims to give a **first response within 7 days** (issues and
  PRs). ClubPub is run by volunteers; a friendly ping after a week is welcome.
- Reviews ask for changes in comments. Push new commits to the same branch;
  do not open a new PR. Mark conversations resolved only after addressing them.
- **Stale PRs:** if a PR waits for its author for **30 days**, we ask once
  whether you are still on it. After another **14 days** without reply it is
  closed (you can reopen it any time) or a maintainer takes it over, keeping
  your authorship.
- Who reviews what is in [`.github/CODEOWNERS`](.github/CODEOWNERS); how we
  review is in [`docs/maintainers/pr-review.md`](docs/maintainers/pr-review.md).

## Sign your commits off (DCO)

ClubPub uses the [Developer Certificate of Origin](https://developercertificate.org/)
(DCO) instead of a contributor licence agreement. By adding a `Signed-off-by:`
line to each commit you certify that you wrote the change or otherwise have
the right to submit it under the project licence. There is nothing to sign
elsewhere and no rights are transferred: your contribution stays yours,
licensed under AGPL-3.0-only like the rest of the project.

```sh
git commit -s -m "fix: …"               # adds Signed-off-by: Your Name <email>
git rebase --signoff upstream/main      # sign off commits you already made
git push --force-with-lease
```

Use your real name (or the name you are known by) and an email address you
can be reached at; a GitHub no-reply address is fine.

## AI-assisted development

Much of this code is written with AI coding assistants, guided by the spec and
reviewed by a human. [`CLAUDE.md`](CLAUDE.md) holds the working rules given to
them; they apply to human contributors just the same. Contributions made with
AI tools are welcome under the same rules: you are responsible for what you
submit, and it must pass review, tests and the licence check. Your sign-off
covers AI-assisted changes too, so read and understand what you submit.

## Licence

By contributing you agree that your contributions are licensed under the
[AGPL-3.0-only](LICENSE) licence of the project.
