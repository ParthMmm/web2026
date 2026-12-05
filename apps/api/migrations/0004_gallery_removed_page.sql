-- Every gallery page key a writer chose to remove. A writer records a key
-- here only while the gallery version still matches the rows its index came
-- from, in one statement, and removes only keys recorded here. A writer reads
-- this table after its version read and never names a recorded key again: a
-- page whose bytes would hash to one gets a higher revision, and so a new key.
-- To undo, drop the table.
CREATE TABLE gallery_removed_page (
  key TEXT PRIMARY KEY
) WITHOUT ROWID;
