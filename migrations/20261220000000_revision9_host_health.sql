-- Migration 9, spec §5.3 / §5.6 (Q-03, ADR 0013): per-host delivery health.
-- A row is created on the first host failure (5xx, timeout, DNS, TLS or
-- connect error); a host without a row is healthy. `domain` is the
-- lowercased host of the inbox URL without port (= delivery_job.host).
-- Retention: rows without failures and without activity for 30 days are
-- deleted by the daily retention job (§5.13.2).

CREATE TABLE host_health (
    domain               TEXT PRIMARY KEY,
    consecutive_failures INTEGER NOT NULL DEFAULT 0,
    probe_count          INTEGER NOT NULL DEFAULT 0,
    first_failure_at     TEXT,
    last_success_at      TEXT,
    next_probe_at        TEXT,   -- set when the host becomes degraded (5 failures)
    unavailable_since    TEXT    -- set 7 days after first_failure_at without success
);

-- Waiting jobs are looked up per host (probe selection, recovery, 3-day rule).
CREATE INDEX delivery_job_host_idx ON delivery_job (host, status);
