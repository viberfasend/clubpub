-- Migration 15, spec §5.11.7 (F-11, slice E): the feed mails M-13 to M-15.
-- SQLite cannot alter a CHECK constraint, so both mail tables are rebuilt
-- with the extended kind list (m13, m14, m15 added; every previous kind
-- keeps working and existing rows are copied over unchanged).

CREATE TABLE mail_job_new (
    id              INTEGER PRIMARY KEY,
    kind            TEXT    NOT NULL CHECK (kind IN ('m01','m02','m03','m04','m05','m06','m07','m08','m09','m10','m11','m12','m13','m14','m15')),
    to_address      TEXT    NOT NULL,
    subject         TEXT    NOT NULL,
    body            TEXT    NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT    NOT NULL,
    status          TEXT    NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'sent')),
    last_error      TEXT,                          -- error class, never the address (§5.7.3)
    created_at      TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);

INSERT INTO mail_job_new (id, kind, to_address, subject, body, attempts, next_attempt_at, status, last_error, created_at)
    SELECT id, kind, to_address, subject, body, attempts, next_attempt_at, status, last_error, created_at
    FROM mail_job;

DROP TABLE mail_job;
ALTER TABLE mail_job_new RENAME TO mail_job;

CREATE INDEX mail_job_due_idx ON mail_job (status, next_attempt_at);
-- M-12 throttle: at most one m12 per address per 24 h (§5.11.7).
CREATE INDEX mail_job_throttle_idx ON mail_job (kind, to_address, created_at);

CREATE TABLE pending_mail_new (
    id          INTEGER PRIMARY KEY,
    kind        TEXT    NOT NULL CHECK (kind IN ('m01','m02','m03','m04','m05','m06','m07','m08','m09','m10','m11','m12','m13','m14','m15')),
    to_address  TEXT    NOT NULL,
    subject     TEXT    NOT NULL,
    body        TEXT    NOT NULL,
    created_at  TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);

INSERT INTO pending_mail_new (id, kind, to_address, subject, body, created_at)
    SELECT id, kind, to_address, subject, body, created_at FROM pending_mail;

DROP TABLE pending_mail;
ALTER TABLE pending_mail_new RENAME TO pending_mail;
