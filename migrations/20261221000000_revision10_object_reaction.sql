-- Migration 10, spec §5.3 / §5.5.1 (F-06, AC-16): reactions of remote actors
-- to own events and notes. `event.likes_count`/`announces_count` and the
-- same `note` columns are denormalised from this table (recounted on every
-- change), so `Undo` and duplicates stay correct.
-- Retention (§5.13.2): until `Undo`, remote actor deletion, or deletion of
-- the object.

CREATE TABLE object_reaction (
    object_uri      TEXT NOT NULL,   -- {base_url}/e/{uuid} or {base_url}/n/{uuid}
    remote_actor_id TEXT NOT NULL,   -- actor URI
    kind            TEXT NOT NULL CHECK (kind IN ('like', 'announce')),
    activity_id     TEXT NOT NULL,   -- the Like/Announce id (for Undo by id)
    created_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    PRIMARY KEY (object_uri, remote_actor_id, kind)
);

-- The primary key serves lookups by object_uri (§5.3 index list).
CREATE INDEX object_reaction_actor_idx ON object_reaction (remote_actor_id, activity_id);
