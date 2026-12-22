# Pull request review checklist (maintainers)

Every pull request from outside the maintainer team is **untrusted code**
until reviewed. This checklist keeps reviews consistent and safe. Process rules
for contributors are in [`CONTRIBUTING.md`](../../CONTRIBUTING.md).

## 1. Triage (first response within 7 days)

- [ ] Linked issue (`Closes #N`) exists, and the author was assigned to it.
      If not: check for an assigned claim or another open PR for the same issue.
- [ ] **Competing PRs** for the same issue? Apply the rule in
      CONTRIBUTING.md: ready first + passing CI + matching spec wins; an
      assigned claim beats an unclaimed PR. Combine if useful and credit with
      `Co-authored-by:`. Close the other one with thanks and a link.
- [ ] Scope matches the issue; no unrelated files. Large PRs: ask to split.
- [ ] Commits carry `Signed-off-by:` (DCO). If missing, ask for
      `git rebase --signoff upstream/main && git push --force-with-lease`.
- [ ] "Allow edits by maintainers" is on (the API field is
      `maintainerCanModify`); ask for it if a rebase may be needed.
- [ ] No merge commits in the branch (`gh pr view N --json commits`); when
      updating a branch use "Update with rebase", never the merge button.
- [ ] Conflicts with `main`? Ask the author to rebase (commands in
      CONTRIBUTING.md), or rebase it yourself if edits are allowed.

## 2. Safety checks before anything runs

GitHub only runs CI for a first-time contributor after a maintainer approves
the run. **Do these checks before approving the run.**

Read the diff on GitHub (*Files changed*) or as text, without checking out or
building the branch:

```sh
gh pr view N --json files,commits,author,headRepositoryOwner,maintainerCanModify
gh pr diff N > /tmp/prN.diff
git apply --check --stat /tmp/prN.diff      # what it touches, does it apply
```

- [ ] **Hidden and bidirectional Unicode** (Trojan Source, CVE-2021-42574):
      GitHub shows a warning banner on affected files – never dismiss it
      without reading. Check the text too:

      ```sh
      LC_ALL=C.UTF-8 grep -nP '[\x{00AD}\x{061C}\x{180E}\x{200B}-\x{200F}\x{202A}-\x{202E}\x{2060}-\x{2064}\x{2066}-\x{2069}\x{FEFF}\x{E0000}-\x{E007F}]' /tmp/prN.diff
      LC_ALL=C.UTF-8 grep -oP '[^\x00-\x7F]' /tmp/prN.diff | sort | uniq -c   # all non-ASCII, at a glance
      ```

      The first command must print nothing. In the second, `– § → …` and
      German umlauts are normal for this repository; homoglyphs (Cyrillic
      `а`, `е`, `о` in identifiers or URLs) are not.
- [ ] **Whitespace and conflict markers:** `git apply --check` above, or after
      fetching the branch without building it:
      `git fetch upstream pull/N/head:prN && git diff --check upstream/main...prN`.
- [ ] **CI and workflow changes:** anything under `.github/` (workflows,
      actions, `dependabot.yml`, CODEOWNERS) needs a maintainer's explicit OK.
      Look for new triggers (`pull_request_target`, `workflow_run`), wider
      `permissions:`, unpinned third-party actions, use of secrets, `curl | sh`.
- [ ] **Code that runs at build time:** a new or changed `build.rs`, new
      proc-macro crates, `[build-dependencies]`, `.cargo/config.toml`,
      `rust-toolchain.toml`, `Dockerfile`, `Dockerfile.release`, `deploy/*.sh`. These execute on CI
      and on every developer machine.
- [ ] **New or changed dependencies** (`Cargo.toml`, `Cargo.lock`): is it
      needed? Well-known and maintained? Licence AGPL-compatible
      ([ADR 0003](../adr/0003-license-agpl.md); `cargo deny` in CI checks it)?
      Does `Cargo.lock` change more than the stated crate? Is a crate source
      other than crates.io (git, path) introduced?
- [ ] **Binary files** (images, archives, `.pmtiles`, fonts, compiled code):
      reject unless the issue asked for them and the origin is clear.
- [ ] **Secrets and personal data:** keys, tokens, `config.toml` with real
      values, email addresses, database files, logs.
- [ ] **Links and text:** tracking links or third-party footers added to docs,
      changed URLs in `SECURITY.md`, `README.md` or templates.

## 3. Security-sensitive code – read line by line

Changes here need a second careful read and tests that prove the security
property still holds. Prefer a maintainer-written test over trusting the PR's
own tests.

| Area | Spec | Files |
|---|---|---|
| HTTP Signature verification, receive pipeline | §5.5.4 | `src/federation/signatures.rs`, `src/federation/inbox.rs`, `src/federation/verifier.rs`, `src/federation/remote_actor.rs` |
| SSRF protection, inbound limits, rate limits | §5.12 | `src/federation/verifier.rs`, `src/delivery/`, `src/ratelimit.rs` |
| HTML sanitising of content | §5.11.4 | `src/domain/text.rs` |
| Feed import: fetching and parsing foreign documents | §5.15.4, §5.15.7 | `src/feed_import/` (`fetch.rs`, `scan.rs`, `parse.rs`, `html.rs`) |
| Sessions, CSRF, passwords | §5.10.2, §5.11.2 | `src/api/auth.rs`, `src/api/mod.rs`, `src/db/accounts.rs` |
| Keys, backups, releases | §5.7.5 | `src/db/startup.rs`, `deploy/`, `Dockerfile`, `Dockerfile.release` |
| Database schema | §5.3 | `migrations/` (never edit an existing migration) |

Watch especially for: a check that is removed, weakened or moved after the
action it guards; new `unsafe`; new `unwrap`/`expect` outside tests;
disabled or `#[ignore]`d tests; changed constants (timeouts, size limits,
clock skew, rate limits); allow-lists that grow.

## 4. Running the code

- **Never build or run an untrusted PR on your own machine** outside a
  sandbox: `cargo build`/`cargo test` execute `build.rs` and proc macros with
  your user's rights. Let CI run it (after the checks above), or use a
  throwaway VM or container without your SSH keys, tokens or home directory.
- Approve the CI run only after section 2 is clean.

## 5. Spec, tests, docs

- [ ] Behaviour changes are in `docs/spec.md` first, with a change-log row (§0.2).
- [ ] Acceptance tests enabled or sharpened (`tests/acceptance.rs`).
- [ ] Public functions cite their spec section (`/// Spec: §x.y`).
- [ ] What operators or API clients must do (migration, configuration key,
      breaking API change) is in the PR description. `CHANGELOG.md` is not edited
      in PRs; the release PR generates it (ADR 0018).
- [ ] English in the repository; German only in user-facing UI text.

## 6. Merging

- **Squash merge.** Edit the commit message: Conventional Commits title,
  `Closes #N`, keep all `Signed-off-by:` lines, and add `Co-authored-by:`
  for everyone whose work went in.
- Never merge with failing or skipped required checks, and never push to
  `main` directly.
- Taking over a stale PR: push to the contributor's branch if edits are
  allowed, otherwise continue on a new branch that keeps their commits (or a
  `Co-authored-by:` line), and link the original PR.
