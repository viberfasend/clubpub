# 0024 – Evaluate jiff instead of chrono/chrono-tz

- Status: Accepted (defer migration)
- Date: 2026-12-22
- Spec: §2.2, §5.4.3, §5.11.4
- Issue: [#38](https://github.com/viberfasend/clubpub/issues/38)

## Context

`chrono` 0.4.46 and `chrono-tz` 0.10.4 are flagged as unmaintained in
`deny.toml` (RUSTSEC-2026-0543, RUSTSEC-2026-0555). The `jiff` crate (v1.0+,
by BurntSushi) is a mature, actively maintained alternative with superior
DST handling and a safer API design.

ClubPub uses `chrono`/`chrono-tz` for:

- **Date/place lines** (§5.4.3): formatting event dates in the event's IANA
  timezone with DST-safe conversion (`src/domain/dates.rs`)
- **Event time parsing** (§5.10.5): parsing local times, handling DST gaps
  (`invalid_local_time`) and overlaps (`src/domain/events.rs`,
  `src/feed_import/classify.rs`)
- **RFC 3339 timestamps**: stored as strings in the database, parsed and
  formatted throughout the codebase
- **Locale date formatting** (§5.14): weekday, day, month, year extraction
  for `en`/`de` date lines (`src/locale/`)
- **Feed import** (§5.15.2): parsing RSS/Atom dates in various formats
  (`src/feed_import/`)

Approximately 117 usages across 30+ source files.

## Evaluation of jiff

**Strengths of jiff:**

- **DST-safe by design**: explicit disambiguation of gaps and folds,
  correct arithmetic across 23/25-hour days
- **IANA timezone support**: full tzdb integration, preserves timezone
  identifiers in serialization (RFC 9557)
- **Safer API**: separate types for instants (`Timestamp`), zoned date-times
  (`Zoned`) and civil dates (`civil::Date`, `civil::DateTime`)
- **Maturity**: v1.0+, by a respected maintainer, actively maintained
- **Better defaults**: "jump into the pit of success" design philosophy

**Challenges for migration:**

- **Scale**: 117 usages across 30+ files is a significant refactoring
- **Transitive dependencies**: `activitypub_federation` 0.6.6,
  `sqlx` 0.9.1 (chrono feature), `atom_syndication`, `icalendar` and
  `diligent-date-parser` all depend on `chrono`. Even after migrating
  ClubPub's own code, `chrono` remains in the dependency tree.
- **API translation**: every `DateTime<Utc>`, `DateTime<Tz>`,
  `NaiveDateTime`, `LocalResult`, `Duration` usage needs translation to
  jiff's type system
- **sqlx integration**: the `chrono` feature of sqlx would need replacement
  (though dates are stored as RFC 3339 strings, so this may be simpler)

## Decision

**Defer migration.** Keep `chrono`/`chrono-tz` for now and re-evaluate when:

1. `activitypub_federation` migrates off `chrono` (removing the largest
   transitive dependency), or
2. A concrete need arises (e.g. a DST bug in current handling, or a
   security advisory affecting chrono beyond the "unmaintained" flag)

The `deny.toml` ignores for RUSTSEC-2026-0543 and RUSTSEC-2026-0555 remain
in place with the reason "migration to jiff to be evaluated".

## Consequences

- `chrono`/`chrono-tz` remain direct dependencies of ClubPub
- The unmaintained flags in `deny.toml` stay ignored (documented as a
  known, accepted risk)
- When `activitypub_federation` drops `chrono`, a migration to `jiff`
  becomes more tractable (fewer transitive stragglers)
- This ADR can be revisited; a future ADR can supersede this one with the
  migration decision
