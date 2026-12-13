-- Migration 8, spec §5.3 (pilot §4.1): append-only audit log (§5.11.5).
-- CLI commands write entries with account_id NULL and detail = 'cli';
-- the entry survives deletion of the account (ON DELETE SET NULL).
-- Retention: 1 year (§5.13.2), purged by the daily retention job.

CREATE TABLE audit_log (
    id          INTEGER PRIMARY KEY,
    at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    account_id  INTEGER REFERENCES account (id) ON DELETE SET NULL,
    action      TEXT NOT NULL,      -- approve, reject, suspend, unsuspend, delete, block, unblock, ...
    target      TEXT,               -- club slug, domain, ...
    detail      TEXT NOT NULL DEFAULT ''
);

CREATE INDEX audit_log_at_idx ON audit_log (at);
