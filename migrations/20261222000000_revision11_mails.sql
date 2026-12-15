-- Migration 11, spec §5.3 (issue #27): token, mail_job and pending_mail.
-- Tokens: 256-bit random value, only its SHA-256 stored (§5.11.2), single
-- use; reset_password valid 1 h, verify_email/change_email 24 h.
-- mail_job: durable mail queue of §5.11.7 – written in the same
-- transaction as the triggering change; a worker sends due jobs, `sent`
-- rows are purged after 24 h (M-12 throttle window).
-- pending_mail: mails without [smtp] (§5.11.1) or after failed sends
-- (§5.11.7), purged after 7 days (§5.13.2).

CREATE TABLE token (
    hash        TEXT    PRIMARY KEY,              -- SHA-256 of the 256-bit token value (§5.11.2)
    account_id  INTEGER NOT NULL REFERENCES account (id) ON DELETE CASCADE,
    purpose     TEXT    NOT NULL CHECK (purpose IN ('verify_email', 'change_email', 'reset_password')),
    new_email   TEXT,                             -- only for purpose change_email (§5.10.5)
    expires_at  TEXT    NOT NULL,
    used_at     TEXT                               -- single use (§5.11.2)
);

CREATE INDEX token_expires_at_idx ON token (expires_at);

CREATE TABLE mail_job (
    id              INTEGER PRIMARY KEY,
    kind            TEXT    NOT NULL CHECK (kind IN ('m01','m02','m03','m04','m05','m06','m07','m08','m09','m10','m11','m12')),
    to_address      TEXT    NOT NULL,
    subject         TEXT    NOT NULL,
    body            TEXT    NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT    NOT NULL,
    status          TEXT    NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'sent')),
    last_error      TEXT,                          -- error class, never the address (§5.7.3)
    created_at      TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);

CREATE INDEX mail_job_due_idx ON mail_job (status, next_attempt_at);
-- M-12 throttle: at most one m12 per address per 24 h (§5.11.7).
CREATE INDEX mail_job_throttle_idx ON mail_job (kind, to_address, created_at);

CREATE TABLE pending_mail (
    id          INTEGER PRIMARY KEY,
    kind        TEXT    NOT NULL CHECK (kind IN ('m01','m02','m03','m04','m05','m06','m07','m08','m09','m10','m11','m12')),
    to_address  TEXT    NOT NULL,
    subject     TEXT    NOT NULL,
    body        TEXT    NOT NULL,
    created_at  TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);
