-- Migration 14, spec §5.3 / §5.15 (F-11): inbound RSS/Atom feed import.
-- `feed_source`, `feed_item` and the durable `feed_poll_job` queue (ADR 0022).
-- JSON columns are opaque to the database; their types belong to the feed
-- adapter. Timestamps are UTC `YYYY-MM-DDTHH:MM:SSZ` (they sort as text).
--
-- Source deletion (§5.15.5) keeps a `deleted` source row with its published
-- items reduced to minimal origin tombstones. Club deletion purges all rows
-- (`db::feed_import::purge_club`; a removed actor row also cascades).

CREATE TABLE feed_source (
    id                    TEXT PRIMARY KEY,   -- UUID
    actor_id              INTEGER NOT NULL REFERENCES actor (id) ON DELETE CASCADE,
    url                   TEXT NOT NULL,      -- may hold secrets; never logged
    url_hash              TEXT NOT NULL,      -- SHA-256 of the full URL
    status                TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'active', 'paused', 'error', 'deleted')),
    default_kind          TEXT NOT NULL CHECK (default_kind IN ('event', 'note', 'review')),
    publish_policy        TEXT NOT NULL DEFAULT 'review'
        CHECK (publish_policy IN ('review', 'automatic')),
    mapping_json          TEXT NOT NULL,
    mapping_version       INTEGER NOT NULL,
    poll_interval_seconds INTEGER NOT NULL
        CHECK (poll_interval_seconds BETWEEN 300 AND 86400),
    ai_assistance         INTEGER NOT NULL DEFAULT 0 CHECK (ai_assistance IN (0, 1)),
    ai_notice_version     TEXT,
    terms_version         TEXT NOT NULL,
    etag                  TEXT,
    last_modified         TEXT,
    last_polled_at        TEXT,
    last_success_at       TEXT,
    next_poll_at          TEXT,
    consecutive_failures  INTEGER NOT NULL DEFAULT 0 CHECK (consecutive_failures >= 0),
    last_error_code       TEXT,
    last_error_at         TEXT,
    failure_notified_at   TEXT,
    review_notified_at    TEXT,
    created_at            TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at            TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    UNIQUE (id, actor_id)                     -- target of feed_item's composite key
);

CREATE INDEX feed_source_actor_idx ON feed_source (actor_id, status);

CREATE TABLE feed_item (
    id                    TEXT PRIMARY KEY,   -- UUID
    source_id             TEXT NOT NULL,
    actor_id              INTEGER NOT NULL REFERENCES actor (id) ON DELETE CASCADE,
    external_id           TEXT NOT NULL,
    identity_key          TEXT NOT NULL,      -- §5.15.4: id:…, url:… or weak:…
    identity_strong       INTEGER NOT NULL CHECK (identity_strong IN (0, 1)),
    source_url            TEXT,
    title                 TEXT NOT NULL,
    content_text          TEXT NOT NULL,
    content_hash          TEXT NOT NULL,
    source_published_at   TEXT,
    source_updated_at     TEXT,
    categories_json       TEXT NOT NULL DEFAULT '[]',
    payload_json          TEXT NOT NULL,      -- normalized event/note draft
    suggested_kind        TEXT NOT NULL CHECK (suggested_kind IN ('event', 'note', 'unknown')),
    classification_source TEXT NOT NULL
        CHECK (classification_source IN ('manual', 'rule', 'default', 'structured', 'ai', 'unknown')),
    ai_metadata_json      TEXT,
    reviewed_kind         TEXT CHECK (reviewed_kind IN ('event', 'note')),
    status                TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'approved', 'ignored', 'published', 'failed')),
    validation_json       TEXT NOT NULL DEFAULT '[]',
    object_type           TEXT CHECK (object_type IN ('event', 'note')),
    object_uuid           TEXT,
    ignore_reason         TEXT,
    first_seen_at         TEXT NOT NULL,
    last_seen_at          TEXT NOT NULL,
    created_at            TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at            TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    -- An item can never belong to another club than its source.
    FOREIGN KEY (source_id, actor_id) REFERENCES feed_source (id, actor_id) ON DELETE CASCADE,
    CHECK ((object_type IS NULL) = (object_uuid IS NULL)),
    CHECK (status != 'published' OR object_uuid IS NOT NULL),
    UNIQUE (source_id, external_id)
);

-- §5.15.4: strong identities are unique per club across all its sources,
-- weak ones only per source.
CREATE UNIQUE INDEX feed_item_strong_identity_idx
    ON feed_item (actor_id, identity_key) WHERE identity_strong = 1;
CREATE UNIQUE INDEX feed_item_weak_identity_idx
    ON feed_item (source_id, identity_key) WHERE identity_strong = 0;
-- Tombstone and identity lookups of both strengths.
CREATE INDEX feed_item_identity_idx ON feed_item (actor_id, identity_key);
CREATE INDEX feed_item_source_status_idx ON feed_item (source_id, status);
CREATE INDEX feed_item_actor_status_idx ON feed_item (actor_id, status);
CREATE INDEX feed_item_retention_idx ON feed_item (last_seen_at) WHERE object_uuid IS NULL;

CREATE TABLE feed_poll_job (
    id              INTEGER PRIMARY KEY,
    source_id       TEXT NOT NULL REFERENCES feed_source (id) ON DELETE CASCADE,
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT NOT NULL,     -- finished jobs: time of completion
    claimed_until   TEXT,
    status          TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'done', 'failed')),
    last_error      TEXT,
    created_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);

-- At most one pending job per source (§5.15.4).
CREATE UNIQUE INDEX feed_poll_job_pending_idx ON feed_poll_job (source_id) WHERE status = 'pending';
CREATE INDEX feed_poll_job_due_idx ON feed_poll_job (status, next_attempt_at);
CREATE INDEX feed_poll_job_source_idx ON feed_poll_job (source_id);
