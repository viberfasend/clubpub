-- Migration 7, spec §5.3 (pilot §4.1): account and session tables for
-- club logins (CLI-created accounts, email_verified_at set). Registration
-- tables (token, pending_mail, report, inbox_item, ...) come with the MVP
-- features they belong to.

CREATE TABLE account (
    id                  INTEGER PRIMARY KEY,
    actor_id            INTEGER UNIQUE REFERENCES actor (id) ON DELETE CASCADE,  -- NULL for admins
    email               TEXT    NOT NULL UNIQUE,   -- lowercase
    pw_hash             TEXT    NOT NULL,           -- Argon2id PHC string (§5.11.2)
    is_admin            INTEGER NOT NULL DEFAULT 0 CHECK (is_admin IN (0, 1)),
    email_verified_at   TEXT,                       -- set by the CLI in the pilot (§4.1)
    declaration         TEXT    NOT NULL DEFAULT '', -- self-declaration, verbatim (§5.11.1)
    declaration_version TEXT    NOT NULL DEFAULT '',
    terms_version       TEXT    NOT NULL DEFAULT '',
    declared_at         TEXT,
    created_at          TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    last_login_at       TEXT
);

CREATE TABLE session (
    id_hash     TEXT    PRIMARY KEY,               -- SHA-256 of the 256-bit cookie value (§5.11.2)
    account_id  INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    created_at  TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    last_seen_at TEXT   NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    expires_at  TEXT    NOT NULL                    -- absolute expiry (§5.11.2)
);

-- Index of spec §5.3: session(expires_at) – for the retention job (§5.13).
CREATE INDEX session_expires_at_idx ON session (expires_at);
