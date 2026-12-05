-- Albums the owner curates. `title` is the spelling the owner last gave;
-- `normalized` is that title trimmed, single-spaced and lowercased by the
-- Worker, so two spellings of one title are one album, as with tags.
-- `position` orders an album's photos from 0 with no gaps. The Worker
-- rewrites it in one statement for an order or after a removal; no UNIQUE
-- constraint holds it, because SQLite checks one per row mid-statement.
-- To undo, drop the triggers, then album_photo, then album.
CREATE TABLE album (
  album_id   INTEGER PRIMARY KEY,
  title      TEXT NOT NULL,
  normalized TEXT NOT NULL UNIQUE
);
CREATE TABLE album_photo (
  album_id INTEGER NOT NULL REFERENCES album (album_id),
  photo_id TEXT NOT NULL REFERENCES photo (photo_id),
  position INTEGER NOT NULL,
  PRIMARY KEY (album_id, photo_id)
);
CREATE INDEX album_photo_by_position ON album_photo (album_id, position);
CREATE INDEX album_photo_by_photo ON album_photo (photo_id);
-- A published member, its place, and its album's title are part of what the
-- gallery lists, so changing any of them raises the gallery version as a
-- publish does. A draft member changes nothing public.
CREATE TRIGGER gallery_version_album_photo_added AFTER INSERT ON album_photo
WHEN (SELECT publication FROM photo WHERE photo_id = NEW.photo_id) = 'Published'
BEGIN
  UPDATE gallery SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER gallery_version_album_photo_removed AFTER DELETE ON album_photo
WHEN (SELECT publication FROM photo WHERE photo_id = OLD.photo_id) = 'Published'
BEGIN
  UPDATE gallery SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER gallery_version_album_photo_moved AFTER UPDATE OF position ON album_photo
WHEN OLD.position <> NEW.position
  AND (SELECT publication FROM photo WHERE photo_id = NEW.photo_id) = 'Published'
BEGIN
  UPDATE gallery SET version = version + 1 WHERE id = 1;
END;
CREATE TRIGGER gallery_version_album_renamed AFTER UPDATE OF title ON album
WHEN OLD.title <> NEW.title
  AND EXISTS (
    SELECT 1 FROM album_photo ap JOIN photo p ON p.photo_id = ap.photo_id
    WHERE ap.album_id = NEW.album_id AND p.publication = 'Published'
  )
BEGIN
  UPDATE gallery SET version = version + 1 WHERE id = 1;
END;
