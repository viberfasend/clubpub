## What and why

<!-- What does this change do, and which spec section (§x.y) does it implement? -->

Closes #

## Checklist

- [ ] I claimed the linked issue and a maintainer assigned it to me
- [ ] 'Allow edits by maintainers' is enabled (forks from personal accounts)
- [ ] All commits are signed off (`git commit -s`, DCO – see CONTRIBUTING.md)
- [ ] Behaviour changes are in `docs/spec.md` first, with a change-log row (§0.2)
- [ ] Tests added or enabled (acceptance criteria in `tests/acceptance.rs`)
- [ ] Public functions cite their spec section (`/// Spec: §x.y`)
- [ ] `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`, `cargo test` pass
- [ ] No changes to `.github/`, `build.rs` or dependencies – or the reason is explained above
- [ ] New dependencies have an AGPL-compatible licence (`cargo deny check`)
- [ ] `CHANGELOG.md` updated if users or operators notice the change
