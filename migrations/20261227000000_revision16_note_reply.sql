-- Migration 16 (spec §5.3 `note`, §5.5.2 "Replying to an item"): a note can
-- answer an inbox item. The values are copied from the item, because the
-- reply outlives it. All three are NULL for ordinary announcements.

ALTER TABLE note ADD COLUMN in_reply_to TEXT;       -- the remote object's id
ALTER TABLE note ADD COLUMN reply_to_actor_id TEXT; -- its author (remote_actor.id)
ALTER TABLE note ADD COLUMN reply_to_handle TEXT;   -- @user@host of the author

CREATE INDEX note_reply_to_actor_idx ON note (reply_to_actor_id)
    WHERE reply_to_actor_id IS NOT NULL;
