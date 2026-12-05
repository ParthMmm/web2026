-- Tags the owner gives photos. `label` is the first spelling the owner used;
-- `normalized` is that label trimmed, single-spaced and lowercased by the
-- Worker, so two spellings of one label are one tag. To undo, drop the
-- triggers, then photo_tag, then tag.
CREATE TABLE tag (
  tag_id     INTEGER PRIMARY KEY,
  label      TEXT NOT NULL,
  normalized TEXT NOT NULL UNIQUE
);
CREATE TABLE photo_tag (
  photo_id TEXT NOT NULL REFERENCES photo (photo_id),
  tag_id   INTEGER NOT NULL REFERENCES tag (tag_id),
  PRIMARY KEY (photo_id, tag_id)
);
CREATE INDEX photo_tag_by_tag ON photo_tag (tag_id);
-- A published photo's tags are part of what the gallery lists, so adding or
-- removing one raises the gallery version as a publish does. A draft's tags
-- change nothing public.
CREATE TRIGGER gallery_version_tag_added AFTER INSERT ON photo_tag
WHEN (SELECT publication FROM photo WHERE photo_id = NEW.photo_id) = 'Published'
BEGIN
  UPDATE gallery SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER gallery_version_tag_removed AFTER DELETE ON photo_tag
WHEN (SELECT publication FROM photo WHERE photo_id = OLD.photo_id) = 'Published'
BEGIN
  UPDATE gallery SET version = version + 1 WHERE id = 1;
END;
