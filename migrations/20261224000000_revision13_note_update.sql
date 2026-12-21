-- Migration 13 (spec §5.11.3 "Edit announcement"): editing announcements
-- needs a `sequence` for the `Update{Note}` activity id (§5.4.5) and
-- `federate_after` for coalescing, like `event`. Existing rows are kept.

ALTER TABLE note ADD COLUMN sequence INTEGER NOT NULL DEFAULT 0;
ALTER TABLE note ADD COLUMN federate_after TEXT;
