-- Every final object key a finalize chose to remove from the private bucket. A
-- finalize records keys here only while the photo still holds the manifest that
-- superseded them, in one statement, and removes only keys recorded here. A
-- recorded key is never used again: bytes that come back to a photo get the
-- next revision, and so a new key. To undo, first check that no photo's current
-- object has a revision in its key, then drop the table.
CREATE TABLE photo_removed_object (
  photo_id TEXT NOT NULL,
  key      TEXT NOT NULL,
  PRIMARY KEY (photo_id, key)
) WITHOUT ROWID;
