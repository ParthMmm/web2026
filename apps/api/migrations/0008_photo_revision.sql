-- `revision` rises when a publish, an unpublish or a reopen of the photo starts.
-- A publish marks the row only at the revision its own start gave it, so one
-- still running after a later call changes nothing. Each publish of a draft
-- copies to names of its own, made from its revision, and its mark sets
-- `generation` to that revision: the gallery names only those copies. So a
-- publish that never marks the row writes to no address a visitor was given,
-- and a cleanup removes only copies that no publish can still mark. Generation
-- 0 is the names that copies had before this migration.
ALTER TABLE photo ADD COLUMN revision INTEGER NOT NULL DEFAULT 0;
ALTER TABLE photo ADD COLUMN generation INTEGER NOT NULL DEFAULT 0;
-- A published photo whose copies are replaced changes paths in the gallery,
-- even when its details stay the same. To undo, drop the trigger, then both
-- columns.
CREATE TRIGGER gallery_version_generation AFTER UPDATE OF generation ON photo
WHEN OLD.generation <> NEW.generation
  AND OLD.publication = 'Published' AND NEW.publication = 'Published'
BEGIN
  UPDATE gallery SET version = version + 1 WHERE id = 1;
END;
