# 0019 – Durable mail queue and lettre for SMTP

- Status: Accepted; the kinds were extended to `m13`–`m15` for the feed mails (§5.11.7), and the admin view of `pending_mail` (`GET /api/v1/admin/mail`) was built in #107
- Date: 2026-12-15
- Spec: §5.3 (`mail_job`, `pending_mail`, `token`), §5.11.1, §5.11.7, §5.13.2, §5.7.2 (`[smtp]`)
- Relates to: 0004 (own delivery queue), 0017 (locale mails)

## Context

Spec §5.11.7 requires one plain-text mail per trigger, sent via `[smtp]` or –
without it, or after failed sends – stored in `pending_mail`, with failed
sends retried 3 times over 30 minutes. Mails are the only way a club can
recover an account (password reset) or learn about moderation (M-05, M-06,
M-10), so a mail must not be lost if the process crashes between the
database change that triggers it and the SMTP conversation. The same
problem for federation deliveries is solved by the `delivery_job` table
(ADR 0004).

For the SMTP client itself the alternatives were: hand-rolled SMTP over
`tokio` + `rustls` (full control, but SMTP auth, TLS and header encoding are
easy to get wrong), `lettre` (the standard Rust mail library, used by
Forgejo, matrix-smtp and many others), or shelling out to `sendmail`
(needs a local MTA, wrong model for a container deployment behind a
relaying reverse proxy or a submission host).

## Decision

1. **Durable queue before sending.** Every mail is written to the table
   `mail_job` in the *same transaction* as the change that triggers it
   (`suspend_club`, password reset, email change, …). A mail worker beside
   the delivery worker claims due jobs (`next_attempt_at`), sends them and
   marks them `sent`. On failure it retries after 1, 5 and 24 minutes
   (3 retries over 30 minutes, §5.11.7); after the third retry it logs the
   failure *without the address*, keeps the mail as a `pending_mail` row and
   removes the job. Without `[smtp]` no job is created: the mail becomes a
   `pending_mail` row directly, as before.
2. **`sent` jobs are kept for 24 hours**, then purged by the retention job.
   They are never delivered twice (a claimed job that crashes mid-send is
   retried; SMTP delivery is at-least-once, like federation deliveries),
   but the row is needed by the M-12 throttle ("at most one M-12 per
   address per 24 h"), which is answered from the database and therefore
   survives a restart.
3. **`lettre` with a minimal feature set**: `default-features = false`,
   only `tokio1`, `rustls` (no native-tls/OpenSSL), `builder` and
   `smtp-transport`. Licence MIT OR Apache-2.0, compatible with AGPL-3.0
   (ADR 0003; `cargo deny check`). No mailto/IMAP/serialization features.
   The transport is built once at startup from `[smtp]` and lives in the
   application state behind a `MailTransport` trait, so tests inject a
   recording implementation and inspect what would have been sent.

## Consequences

- One more background worker and one more table; both follow the patterns of
  `delivery_job` and the delivery worker (claim via `next_attempt_at`,
  graceful shutdown, retention purge).
- A crash between "mail queued" and "mail sent" replays the send – the mail
  arrives late, never twice per queue entry, and an SMTP server may see a
  duplicate across crashes. Acceptable for the low mail volume of a club
  instance; M-12 is additionally throttled per address.
- `pending_mail` gains a `kind` column (`m01`–`m12`), which the admin view
  (§5.10.5 `PendingMail` keeps the spec fields; `kind` is storage) and the
  M-12 throttle use.
- Swapping the SMTP library later means reimplementing one
  `MailTransport`; everything else (queue, retries, templates, locale)
  is independent of it.
