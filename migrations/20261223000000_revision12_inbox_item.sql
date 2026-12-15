-- Migration 12, spec §5.3 / §5.5.1–§5.5.2 (F-06, AC-05, AC-25): inbox items.
-- One row per (activity, club); `object_json` holds the remote Note reduced
-- to id, url?, content? (sanitized per §5.11.4) and inReplyTo?. Incoming
-- remote HTML is sanitized before storing (§5.11.4); routing rules and the
-- unique key make the worker idempotent (§5.5.4 step 8).
-- Retention (§5.13.2): until deleted by the club, a remote Delete of the
-- Note, the remote actor's self-Delete, a domain block or club deletion.

CREATE TABLE inbox_item (
    id              INTEGER PRIMARY KEY,
    activity_id     TEXT NOT NULL,      -- the Create/Update activity id
    object_id       TEXT NOT NULL,      -- the remote Note's id
    actor_id        INTEGER NOT NULL REFERENCES actor (id) ON DELETE CASCADE,
    kind            TEXT NOT NULL CHECK (kind IN ('mention', 'reply')),
    remote_actor_id TEXT NOT NULL,      -- sender, remote_actor.id
    object_json     TEXT NOT NULL,      -- sanitized remote Note (§5.11.4)
    private         INTEGER NOT NULL DEFAULT 0 CHECK (private IN (0, 1)),
    received_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    read            INTEGER NOT NULL DEFAULT 0 CHECK (read IN (0, 1)),
    UNIQUE (activity_id, actor_id)
);

-- Inbox listing with the unread filter (§5.3 index list).
CREATE INDEX inbox_item_actor_idx ON inbox_item (actor_id, read, received_at);
