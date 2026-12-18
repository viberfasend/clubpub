# 0020 – Authentication hardening: enumeration-safe registration, bounded limiters, embedded password blocklist

- Status: Accepted
- Date: 2026-12-18
- Spec: §5.11.1, §5.11.2, §5.12
- Relates to: 0011 (sessions and CSRF)

## Context

Two pull requests (#60, #63) implemented registration (§5.11.1). A review
of both against the OWASP Authentication, Credential Stuffing and Denial of
Service cheat sheets and ASVS 5.0 (V6) found gaps, some of them already on
`main`:

- Registration answered faster for a registered email (no Argon2, no RSA key
  generation) and, in #60, answered `201` for a registered email even with
  invalid fields – both reveal registered addresses.
- Login took the per-IP lockout key from the TCP peer. Behind the reverse
  proxy that is always `127.0.0.1`, so six failures from anyone locked
  everyone out.
- In-memory rate limiters grew without bound on client-chosen keys.
- Argon2 (46 MiB each) and RSA key generation had no concurrency cap; RSA
  ran on an async worker thread.
- Approve/reject checked the status outside the transaction (double mails,
  a racing reject could purge an approved club).
- "Re-hashed on login" was documented but not done; the blocklist had 16
  entries.

## Decision

- **Registration order:** validation never reads the database; hashing and
  key generation run for every valid request; slug, pending limit and email
  are checked in one `BEGIN IMMEDIATE` transaction, email last. Response and
  work are the same for registered and new emails.
- **Client IP:** login and registration use `ratelimit::client_ip` (§5.12);
  IPv6 is bucketed per /64.
- **Limiters:** capped at 100 000 keys, swept when full, failing closed.
  Own code instead of `governor`: the existing sliding windows give exact
  `Retry-After` values and need no new dependency.
- **Argon2:** a process-wide semaphore of `min(cores, 4)` permits around hash
  and verify; RSA key generation in `spawn_blocking`.
- **Blocklist:** the SecLists `Pwdb_top-1000000` list (MIT), filtered to
  15–128 printable ASCII characters (the minimum length, see below; about
  5 000 entries, 94 KB), embedded
  with `include_str!` and binary-searched. Chosen over `zxcvbn`: its
  dictionaries are English-only, it adds a regex stack and scores instead of
  a deterministic, auditable list. An online breach check (HIBP) is out:
  it would send data from a self-hosted server to a third party.

## Consequences

- The minimum password length is 15 (NIST SP 800-63B-4 §3.1.1.2 for a
  password that is the only factor), up from 12. It applies when a password
  is set; existing shorter passwords keep working.
- The list adds about 94 KB to the binary; the list file is checked by a unit test
  (sorted, unique, allowed characters).
- Under a hash flood, logins queue behind the semaphore instead of taking
  the server down.
- A full limiter refuses new clients until keys expire – deliberate, memory
  matters more than availability of one endpoint.

## Not yet done (follow-ups)

Forgot-password timing and per-IP limit, invalidating older reset tokens and
claiming the token in the password transaction, a limit on current-password
checks in `PUT /me/password` and `PUT /me/email`, a cap of sessions per
account, and Unicode normalisation of passwords and emails.
