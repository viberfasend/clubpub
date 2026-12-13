# Governance

ClubPub is a small project with a single maintainer for now. This page says
who decides and how, so contributors know what to expect.

## Roles

- **Contributors:** anyone who opens an issue, reviews, tests or sends a pull
  request. Everyone follows the [Code of Conduct](CODE_OF_CONDUCT.md).
- **Maintainers:** listed in [`MAINTAINERS.md`](MAINTAINERS.md). They triage
  issues, assign claims, review and merge pull requests, and cut releases.
  Only maintainers merge, and only through pull requests – `main` is protected.

## How decisions are made

1. **Behaviour is decided in the spec.** [`docs/spec.md`](docs/spec.md) is the
   single source of truth. A change in behaviour is proposed in an issue,
   discussed there, and lands as a spec change with a change-log row (§0.2)
   before any code. Open questions are listed in §0.3 and tracked as
   `Decision Q-xx` issues.
2. **Architecture is decided in ADRs.** Significant technical choices
   (dependencies, storage, protocols, licence) get a numbered record in
   [`docs/adr/`](docs/adr/), proposed by pull request.
3. **Consensus first.** Maintainers try to reach agreement in the issue or PR.
   If there is none, the lead maintainer decides and writes down why.
4. **Security** reports follow [`SECURITY.md`](SECURITY.md) and are handled
   privately until a fix is out.

## Becoming a maintainer

Contributors with a record of good reviews and pull requests over a few months
may be invited by the existing maintainers. Maintainers who are inactive for
six months may be moved to an emeritus list.

## Changing this document

By pull request, approved by the lead maintainer.
