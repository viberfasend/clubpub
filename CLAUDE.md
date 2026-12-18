# CLAUDE.md – Working rules for ClubPub

These rules apply to every coding agent. Project knowledge that is easy to get
wrong (releases, images, operating an instance, multi-agent hand-offs) is in
[`AGENTS.md`](AGENTS.md).

## Core rule: spec first, then test, then code

1. **Spec:** `docs/spec.md` is the single source of truth. Every change in
   behaviour starts there. If something deviates from the spec or is unclear:
   change the spec first (and record it in the change log §0.2) or ask –
   **before** writing code.
2. **Test:** Every acceptance criterion (§5.8, AC-xx) has a test in
   `tests/acceptance.rs` whose name carries the criterion. Features not yet
   built are marked `#[ignore = "..."]`. When a feature is built, enable or
   sharpen the test first, then write the code.
3. **Code:** Every public function that implements spec behaviour refers to its
   section in the doc comment, e.g. `/// Spec: §5.5 Incoming activities`.

## Further rules

- Language: English for everything in the repository (docs, code, comments,
  test names, commit messages). User-facing text in the web interface stays
  German; route names follow the spec (§5.2).
- Architecture decisions go into `docs/adr/` as ADRs (numbered consecutively).
- Tasks live in `docs/tasks.md`, each with a reference to its spec section.
- Mark protocol behaviour: `[Spec]` = W3C ActivityPub/AS2,
  `[Conv]` = Mastodon/Mobilizon convention (e.g. HTTP Signatures, WebFinger, NodeInfo).
- Before every commit: `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test`.
- Small, self-contained commits.
- Commit messages and PR titles are Conventional Commits
  (`type(scope)!: description`, types `feat fix docs test build ci refactor
  perf chore revert`, `!` = breaking). PRs are squash-merged, so the PR title
  is the commit on `main` and drives the version and CHANGELOG (release-plz,
  ADR 0018). Do not bump the version or edit CHANGELOG release sections by
  hand (CONTRIBUTING.md, "Commit messages and PR titles").
- History stays linear: never create merge commits (no `git merge main` into a
  branch, no merge-style "Update branch"). Update branches with
  `git rebase origin/main` and `git push --force-with-lease`; pull requests are
  squash-merged.
- Every change goes through a branch and a pull request; never push to `main`
  directly (it is protected). Do not merge your own PRs. Commits are signed off
  (`git commit -s`, DCO, see CONTRIBUTING.md).
- Changes to `.github/workflows/`, `build.rs`, dependencies or the
  security-sensitive code listed in `docs/maintainers/pr-review.md` need an
  explicit reason in the PR.
