//! Persistent local catalog: photo identities, source references, derivative
//! records, per-file import failures, and each photo's cloud state.

use crate::{
    api::Manifest,
    cloud::CloudState,
    derivative::DerivativeSize,
    metadata::{CaptureTime, ExposureTime, FilmSimulation, PhotoMetadata},
    tags::tag_key,
};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::{
    ffi::OsStr,
    fmt,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

mod albums;
mod tags;

pub use albums::AlbumToSync;

const SCHEMA_VERSION: i64 = 9;

/// Content identity: the BLAKE3 hash of the original's bytes.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PhotoId(Arc<str>);

impl PhotoId {
    pub fn from_hash(hash: blake3::Hash) -> Self {
        Self(hash.to_hex().as_str().into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PhotoId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Size and modification time recorded when a source was last hashed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceStamp {
    pub byte_size: u64,
    pub modified_ns: i64,
}

impl SourceStamp {
    pub fn read(path: &Path) -> std::io::Result<Self> {
        let metadata = std::fs::metadata(path)?;
        let modified_ns = metadata
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| {
                i64::try_from(duration.as_nanos()).unwrap_or(i64::MAX)
            });
        Ok(Self {
            byte_size: metadata.len(),
            modified_ns,
        })
    }
}

/// One photo as the library presents it.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct PhotoRecord {
    pub id: PhotoId,
    /// Preferred original: the first present source, by path.
    pub source: PathBuf,
    /// True when no known source path currently exists on disk.
    pub source_missing: bool,
    /// Number of paths known to contain these exact bytes.
    pub source_count: usize,
    /// Upright pixel dimensions of the original.
    pub width: u32,
    pub height: u32,
    pub byte_size: u64,
    pub imported_at: i64,
    pub metadata: PhotoMetadata,
    /// Words that describe the photo for people who can't see it: the public alt text.
    pub description: Option<String>,
    /// The owner's name for the photo, shown above it in the public gallery.
    pub title: Option<String>,
    /// The owner's words shown below the photo in the public gallery, line breaks kept.
    pub caption: Option<String>,
    /// The tags the owner gave the photo, by label, ordered by label without case.
    pub tags: Vec<String>,
    pub cloud: CloudState,
}

impl PhotoRecord {
    pub fn file_name(&self) -> String {
        file_name(&self.source)
    }

    /// The words the owner gave the photo, as kept.
    pub fn words(&self) -> PhotoWords {
        PhotoWords {
            description: self.description.clone(),
            title: self.title.clone(),
            caption: self.caption.clone(),
        }
    }
}

/// The words a visitor reads with a photo, as the catalog keeps them: each clean, and `None`
/// when empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhotoWords {
    pub description: Option<String>,
    pub title: Option<String>,
    pub caption: Option<String>,
}

/// The last part of `path`, or the whole path when it has none.
pub fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceRecord {
    pub photo_id: PhotoId,
    pub stamp: SourceStamp,
    pub missing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DerivativeRecord {
    pub width: u32,
    pub height: u32,
    pub recipe: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportFailure {
    pub path: PathBuf,
    pub message: String,
    pub failed_at: i64,
}

/// Everything needed to insert a newly imported photo.
pub struct NewPhoto<'a> {
    pub id: &'a PhotoId,
    pub source: &'a Path,
    pub stamp: SourceStamp,
    pub width: u32,
    pub height: u32,
    pub metadata: &'a PhotoMetadata,
}

pub struct Catalog {
    connection: Connection,
}

impl Catalog {
    pub fn open(path: &Path) -> Result<Self> {
        let mut connection = Connection::open(path)
            .with_context(|| format!("Couldn't open the library catalog at {}", path.display()))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        anyhow::ensure!(
            version <= SCHEMA_VERSION,
            "This library was created by a newer version of the app (schema {version})"
        );
        if version < 1 {
            connection.execute_batch(
                "BEGIN;
                CREATE TABLE photos (
                    id TEXT PRIMARY KEY,
                    byte_size INTEGER NOT NULL,
                    width INTEGER NOT NULL,
                    height INTEGER NOT NULL,
                    imported_at INTEGER NOT NULL,
                    status TEXT NOT NULL DEFAULT 'draft',
                    iso INTEGER,
                    exposure_numerator INTEGER,
                    exposure_denominator INTEGER,
                    f_number REAL,
                    focal_length_mm REAL,
                    camera_make TEXT,
                    camera_model TEXT,
                    lens TEXT,
                    captured_local TEXT,
                    captured_offset TEXT
                );
                CREATE TABLE sources (
                    path BLOB PRIMARY KEY,
                    photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
                    byte_size INTEGER NOT NULL,
                    modified_ns INTEGER NOT NULL,
                    missing INTEGER NOT NULL DEFAULT 0,
                    added_at INTEGER NOT NULL
                );
                CREATE INDEX sources_by_photo ON sources(photo_id, missing, path);
                CREATE TABLE derivatives (
                    photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
                    size TEXT NOT NULL,
                    width INTEGER NOT NULL,
                    height INTEGER NOT NULL,
                    recipe INTEGER NOT NULL,
                    PRIMARY KEY (photo_id, size)
                );
                CREATE TABLE import_failures (
                    path BLOB PRIMARY KEY,
                    message TEXT NOT NULL,
                    failed_at INTEGER NOT NULL
                );
                PRAGMA user_version = 1;
                COMMIT;",
            )?;
        }
        if version < 2 {
            connection.execute_batch(
                "BEGIN;
                ALTER TABLE photos ADD COLUMN film_simulation TEXT;
                ALTER TABLE photos ADD COLUMN film_metadata_checked INTEGER NOT NULL DEFAULT 0;
                PRAGMA user_version = 2;
                COMMIT;",
            )?;
        }
        if version < 3 {
            connection.execute_batch(
                "BEGIN;
                ALTER TABLE import_failures ADD COLUMN owned INTEGER NOT NULL DEFAULT 0;
                PRAGMA user_version = 3;
                COMMIT;",
            )?;
        }
        if version < 4 {
            // A photo with no row is local. `cloud_id` repeats the state's own, so a query can
            // tell which photos the server may hold. `detached_source` remembers the last path
            // of a photo whose file now holds other bytes.
            connection.execute_batch(
                "BEGIN;
                ALTER TABLE photos ADD COLUMN detached_source BLOB;
                CREATE TABLE uploads (
                    photo_id TEXT PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
                    state TEXT NOT NULL,
                    cloud_id TEXT,
                    manifest TEXT,
                    updated_at INTEGER NOT NULL
                );
                PRAGMA user_version = 4;
                COMMIT;",
            )?;
        }
        if version < 5 {
            connection.execute_batch(
                "BEGIN;
                ALTER TABLE photos ADD COLUMN description TEXT;
                PRAGMA user_version = 5;
                COMMIT;",
            )?;
        }
        if version < 6 {
            // `key` is the label in NFC, lowercased, with single spaces (`tags::tag_key`), so two
            // spellings of one label are one tag, as the photo API keeps them.
            connection.execute_batch(
                "BEGIN;
                CREATE TABLE tags (
                    id INTEGER PRIMARY KEY,
                    label TEXT NOT NULL,
                    key TEXT NOT NULL UNIQUE
                );
                CREATE TABLE photo_tags (
                    photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
                    tag_id INTEGER NOT NULL REFERENCES tags(id),
                    PRIMARY KEY (photo_id, tag_id)
                );
                CREATE INDEX photo_tags_by_tag ON photo_tags(tag_id);
                PRAGMA user_version = 6;
                COMMIT;",
            )?;
        }
        if version < 7 {
            // An album's `key` is its title as `albums::album_key` gives it. `revision` counts
            // changes, so a sync marks the album Synced only when nothing changed while it ran.
            // A deleted album the server holds stays, hidden, until a transfer lane removes it.
            connection.execute_batch(
                "BEGIN;
                CREATE TABLE albums (
                    id INTEGER PRIMARY KEY,
                    title TEXT NOT NULL,
                    key TEXT NOT NULL UNIQUE,
                    server_id INTEGER,
                    sync TEXT NOT NULL,
                    revision INTEGER NOT NULL DEFAULT 0,
                    deleted INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE album_photos (
                    album_id INTEGER NOT NULL REFERENCES albums(id),
                    photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
                    position INTEGER NOT NULL,
                    PRIMARY KEY (album_id, photo_id)
                );
                CREATE INDEX album_photos_by_photo ON album_photos(photo_id);
                PRAGMA user_version = 7;
                COMMIT;",
            )?;
        }
        if version < 8 {
            connection.execute_batch(
                "BEGIN;
                ALTER TABLE photos ADD COLUMN title TEXT;
                ALTER TABLE photos ADD COLUMN caption TEXT;
                PRAGMA user_version = 8;
                COMMIT;",
            )?;
        }
        if version < 9 {
            // Tag keys became NFC (`tags::tag_key`): a key kept before then may not be the one
            // a lookup computes now.
            let transaction = connection.transaction()?;
            tags::rekey(&transaction)?;
            transaction.pragma_update(None, "user_version", 9)?;
            transaction.commit()?;
        }
        Ok(Self { connection })
    }

    /// Every photo, ordered by preferred source path. A photo without any source is kept only
    /// while the cloud may hold it.
    pub fn photos(&self) -> Result<Vec<PhotoRecord>> {
        let mut statement = self
            .connection
            .prepare(&format!("{PHOTO_SELECT} GROUP BY p.id"))?;
        let mut photos = statement
            .query_map([], photo_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        photos.sort_by(|a, b| a.source.cmp(&b.source));
        Ok(photos)
    }

    pub fn photo(&self, id: &PhotoId) -> Result<Option<PhotoRecord>> {
        Ok(self
            .connection
            .query_row(
                &format!("{PHOTO_SELECT} WHERE p.id = ?1 GROUP BY p.id"),
                [id.as_str()],
                photo_from_row,
            )
            .optional()?)
    }

    /// Returns photo IDs whose film metadata has not been checked.
    pub fn pending_film_metadata(&self) -> Result<Vec<PhotoId>> {
        let mut statement = self
            .connection
            .prepare("SELECT id FROM photos WHERE film_metadata_checked = 0 ORDER BY id")?;
        Ok(statement
            .query_map([], |row| Ok(PhotoId(row.get::<_, String>(0)?.into())))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn film_metadata_checked(&self, id: &PhotoId) -> Result<bool> {
        Ok(self
            .connection
            .query_row(
                "SELECT film_metadata_checked FROM photos WHERE id = ?1",
                [id.as_str()],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(true))
    }

    pub fn set_film_metadata(&mut self, id: &PhotoId, film: Option<FilmSimulation>) -> Result<()> {
        self.connection.execute(
            "UPDATE photos SET film_simulation = ?2, film_metadata_checked = 1
             WHERE id = ?1 AND film_metadata_checked = 0",
            params![id.as_str(), film.map(FilmSimulation::as_str)],
        )?;
        Ok(())
    }

    pub fn source(&self, path: &Path) -> Result<Option<SourceRecord>> {
        Ok(self
            .connection
            .query_row(
                "SELECT photo_id, byte_size, modified_ns, missing FROM sources WHERE path = ?1",
                [path_bytes(path)],
                |row| {
                    Ok(SourceRecord {
                        photo_id: PhotoId(row.get::<_, String>(0)?.into()),
                        stamp: SourceStamp {
                            byte_size: unsigned(row.get(1)?),
                            modified_ns: row.get(2)?,
                        },
                        missing: row.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn source_paths(&self) -> Result<Vec<(PathBuf, bool)>> {
        let mut statement = self
            .connection
            .prepare("SELECT path, missing FROM sources")?;
        let rows = statement
            .query_map([], |row| Ok((path_from_row(row, 0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn photo_source_paths(&self, id: &PhotoId) -> Result<Vec<PathBuf>> {
        let mut statement = self
            .connection
            .prepare("SELECT path FROM sources WHERE photo_id = ?1 ORDER BY missing, path")?;
        Ok(statement
            .query_map([id.as_str()], |row| path_from_row(row, 0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn contains_photo(&self, id: &PhotoId) -> Result<bool> {
        Ok(self
            .connection
            .query_row("SELECT 1 FROM photos WHERE id = ?1", [id.as_str()], |_| {
                Ok(())
            })
            .optional()?
            .is_some())
    }

    /// Returns the photo that held this path before, if another one did.
    pub fn insert_photo(&mut self, photo: NewPhoto<'_>) -> Result<Option<PhotoId>> {
        let now = unix_now();
        let metadata = photo.metadata;
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO photos (id, byte_size, width, height, imported_at, iso,
                exposure_numerator, exposure_denominator, f_number, focal_length_mm,
                camera_make, camera_model, lens, captured_local, captured_offset, film_simulation, film_metadata_checked)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, 1)",
            params![
                photo.id.as_str(),
                signed(photo.stamp.byte_size),
                photo.width,
                photo.height,
                now,
                metadata.iso,
                metadata.exposure_time.map(ExposureTime::numerator),
                metadata.exposure_time.map(ExposureTime::denominator),
                metadata.f_number,
                metadata.focal_length_mm,
                metadata.camera_make,
                metadata.camera_model,
                metadata.lens,
                metadata.captured_at.as_ref().map(CaptureTime::local),
                metadata.captured_at.as_ref().and_then(CaptureTime::offset),
                metadata.film_simulation.map(FilmSimulation::as_str),
            ],
        )?;
        let previous = upsert_source(&transaction, photo.id, photo.source, photo.stamp, now)?;
        transaction.execute(
            "DELETE FROM import_failures WHERE path = ?1",
            [path_bytes(photo.source)],
        )?;
        transaction.commit()?;
        Ok(previous)
    }

    /// Points `path` at `id`, replacing any previous assignment of that path. Returns the photo
    /// that held the path before, if another one did.
    pub fn link_source(
        &mut self,
        id: &PhotoId,
        path: &Path,
        stamp: SourceStamp,
    ) -> Result<Option<PhotoId>> {
        let transaction = self.connection.transaction()?;
        let previous = upsert_source(&transaction, id, path, stamp, unix_now())?;
        transaction.execute(
            "DELETE FROM import_failures WHERE path = ?1",
            [path_bytes(path)],
        )?;
        transaction.commit()?;
        Ok(previous)
    }

    pub fn set_source_missing(&mut self, path: &Path, missing: bool) -> Result<()> {
        self.connection.execute(
            "UPDATE sources SET missing = ?2 WHERE path = ?1",
            params![path_bytes(path), missing],
        )?;
        Ok(())
    }

    /// Deletes photos that no longer have any source, unless the cloud may hold them. Returns
    /// the deleted IDs.
    pub fn remove_orphans(&mut self) -> Result<Vec<PhotoId>> {
        let mut statement = self.connection.prepare(
            "DELETE FROM photos WHERE id NOT IN (SELECT photo_id FROM sources)
                AND id NOT IN (SELECT photo_id FROM uploads WHERE cloud_id IS NOT NULL)
             RETURNING id",
        )?;
        let ids = statement
            .query_map([], |row| Ok(PhotoId(row.get::<_, String>(0)?.into())))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids)
    }

    pub fn derivative(
        &self,
        id: &PhotoId,
        size: DerivativeSize,
    ) -> Result<Option<DerivativeRecord>> {
        Ok(self
            .connection
            .query_row(
                "SELECT width, height, recipe FROM derivatives WHERE photo_id = ?1 AND size = ?2",
                params![id.as_str(), size.key()],
                |row| {
                    Ok(DerivativeRecord {
                        width: row.get(0)?,
                        height: row.get(1)?,
                        recipe: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn record_derivative(
        &mut self,
        id: &PhotoId,
        size: DerivativeSize,
        record: DerivativeRecord,
    ) -> Result<()> {
        self.connection.execute(
            "INSERT INTO derivatives (photo_id, size, width, height, recipe)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (photo_id, size) DO UPDATE SET
                width = excluded.width, height = excluded.height, recipe = excluded.recipe",
            params![
                id.as_str(),
                size.key(),
                record.width,
                record.height,
                record.recipe
            ],
        )?;
        Ok(())
    }

    /// `owned` marks a copy the app made, which nothing else refers to.
    pub fn record_failure(&mut self, path: &Path, message: &str, owned: bool) -> Result<()> {
        self.connection.execute(
            "INSERT INTO import_failures (path, message, failed_at, owned) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (path) DO UPDATE SET message = excluded.message,
                failed_at = excluded.failed_at, owned = excluded.owned",
            params![path_bytes(path), message, unix_now(), owned],
        )?;
        Ok(())
    }

    /// Every failed path, with whether the app owns the file.
    pub fn failure_paths(&self) -> Result<Vec<(PathBuf, bool)>> {
        let mut statement = self
            .connection
            .prepare("SELECT path, owned FROM import_failures ORDER BY path")?;
        let rows = statement
            .query_map([], |row| Ok((path_from_row(row, 0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn clear_failure(&mut self, path: &Path) -> Result<()> {
        self.connection.execute(
            "DELETE FROM import_failures WHERE path = ?1",
            [path_bytes(path)],
        )?;
        Ok(())
    }

    pub fn clear_failures(&mut self) -> Result<()> {
        self.connection.execute("DELETE FROM import_failures", [])?;
        Ok(())
    }

    pub fn cloud_state(&self, id: &PhotoId) -> Result<CloudState> {
        let state: Option<String> = self
            .connection
            .query_row(
                "SELECT state FROM uploads WHERE photo_id = ?1",
                [id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        state.map_or(Ok(CloudState::Local), |state| {
            serde_json::from_str(&state).context("Unreadable cloud state")
        })
    }

    /// Records a photo's cloud state, keeping its prepared manifest.
    pub fn set_cloud_state(&mut self, id: &PhotoId, state: &CloudState) -> Result<()> {
        self.connection.execute(
            "INSERT INTO uploads (photo_id, state, cloud_id, updated_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (photo_id) DO UPDATE SET state = excluded.state,
                cloud_id = excluded.cloud_id, updated_at = excluded.updated_at",
            params![
                id.as_str(),
                serde_json::to_string(state)?,
                state
                    .cloud_id()
                    .map(|cloud_id| cloud_id.as_str().to_owned()),
                unix_now()
            ],
        )?;
        Ok(())
    }

    /// Records the manifest an upload declares together with the state that names it.
    pub fn set_prepared(
        &mut self,
        id: &PhotoId,
        manifest: &Manifest,
        state: &CloudState,
    ) -> Result<()> {
        self.connection.execute(
            "INSERT INTO uploads (photo_id, state, cloud_id, manifest, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (photo_id) DO UPDATE SET state = excluded.state,
                cloud_id = excluded.cloud_id, manifest = excluded.manifest,
                updated_at = excluded.updated_at",
            params![
                id.as_str(),
                serde_json::to_string(state)?,
                state
                    .cloud_id()
                    .map(|cloud_id| cloud_id.as_str().to_owned()),
                serde_json::to_string(manifest)?,
                unix_now()
            ],
        )?;
        Ok(())
    }

    /// The manifest the photo's upload declared, once prepared.
    pub fn manifest(&self, id: &PhotoId) -> Result<Option<Manifest>> {
        let manifest: Option<Option<String>> = self
            .connection
            .query_row(
                "SELECT manifest FROM uploads WHERE photo_id = ?1",
                [id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        manifest
            .flatten()
            .map(|manifest| serde_json::from_str(&manifest).context("Unreadable manifest"))
            .transpose()
    }

    /// Keeps the photo's description, title and caption together, as one save.
    pub fn set_words(&mut self, id: &PhotoId, words: &PhotoWords) -> Result<()> {
        self.connection.execute(
            "UPDATE photos SET description = ?2, title = ?3, caption = ?4 WHERE id = ?1",
            params![id.as_str(), words.description, words.title, words.caption],
        )?;
        Ok(())
    }

    /// Gives the photo the tag `label` names, making the tag when no tag has that label yet.
    /// Returns whether the photo gained it. `label` is already clean (`tags::clean_tag`).
    pub fn add_tag(&mut self, id: &PhotoId, label: &str) -> Result<bool> {
        let key = tag_key(label);
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO tags (label, key) VALUES (?1, ?2) ON CONFLICT (key) DO NOTHING",
            params![label, key],
        )?;
        let added = transaction.execute(
            "INSERT INTO photo_tags (photo_id, tag_id)
             SELECT ?1, id FROM tags WHERE key = ?2
             ON CONFLICT (photo_id, tag_id) DO NOTHING",
            params![id.as_str(), key],
        )?;
        transaction.commit()?;
        Ok(added > 0)
    }

    /// Takes the tag whose key `label` has off the photo. Returns whether it carried it. A tag
    /// no photo carries any more is forgotten, so the next spelling of it is the one kept.
    pub fn remove_tag(&mut self, id: &PhotoId, label: &str) -> Result<bool> {
        let key = tag_key(label);
        let transaction = self.connection.transaction()?;
        let removed = transaction.execute(
            "DELETE FROM photo_tags
             WHERE photo_id = ?1 AND tag_id = (SELECT id FROM tags WHERE key = ?2)",
            params![id.as_str(), key],
        )?;
        transaction.execute(
            "DELETE FROM tags
             WHERE key = ?1 AND NOT EXISTS (SELECT 1 FROM photo_tags WHERE tag_id = tags.id)",
            params![key],
        )?;
        transaction.commit()?;
        Ok(removed > 0)
    }

    /// Every photo that has been in the cloud or asked to be, with its state, in the order
    /// the states were written.
    pub fn cloud_states(&self) -> Result<Vec<(PhotoId, CloudState)>> {
        let mut statement = self
            .connection
            .prepare("SELECT photo_id, state FROM uploads ORDER BY updated_at, photo_id")?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    PhotoId(row.get::<_, String>(0)?.into()),
                    row.get::<_, String>(1)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(id, state)| Some((id, serde_json::from_str(&state).ok()?)))
            .collect())
    }

    pub fn failures(&self) -> Result<Vec<ImportFailure>> {
        let mut statement = self
            .connection
            .prepare("SELECT path, message, failed_at FROM import_failures ORDER BY path")?;
        let failures = statement
            .query_map([], |row| {
                Ok(ImportFailure {
                    path: path_from_row(row, 0)?,
                    message: row.get(1)?,
                    failed_at: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(failures)
    }
}

/// The preferred source is the first present path; `MIN` over a key that sorts
/// present paths before missing ones selects it in one pass. A photo with no source left
/// shows its last path, as missing.
const PHOTO_SELECT: &str = "
    SELECT p.id, p.byte_size, p.width, p.height, p.imported_at,
        p.iso, p.exposure_numerator, p.exposure_denominator, p.f_number, p.focal_length_mm,
        p.camera_make, p.camera_model, p.lens, p.captured_local, p.captured_offset, p.film_simulation,
        p.description, p.title, p.caption,
        (SELECT json_group_array(t.label ORDER BY t.key)
            FROM photo_tags pt JOIN tags t ON t.id = pt.tag_id
            WHERE pt.photo_id = p.id) AS tags,
        COALESCE(
            MIN(CAST(CAST(s.missing AS TEXT) || s.path AS BLOB)),
            CAST('1' || p.detached_source AS BLOB)
        ) AS preferred,
        COUNT(s.path) AS source_count,
        u.state AS cloud_state
    FROM photos p
    LEFT JOIN sources s ON s.photo_id = p.id
    LEFT JOIN uploads u ON u.photo_id = p.id";

fn photo_from_row(row: &Row<'_>) -> rusqlite::Result<PhotoRecord> {
    let preferred: Vec<u8> = row
        .get::<_, Option<Vec<u8>>>("preferred")?
        .unwrap_or_default();
    // The first byte is the text "0" for a present path and "1" for a missing one.
    let (missing, path) = preferred
        .split_first()
        .map_or((true, &[][..]), |(flag, path)| (*flag == b'1', path));
    let captured_local: Option<String> = row.get("captured_local")?;
    let captured_offset: Option<String> = row.get("captured_offset")?;
    let exposure = row
        .get::<_, Option<u32>>("exposure_numerator")?
        .zip(row.get::<_, Option<u32>>("exposure_denominator")?);
    Ok(PhotoRecord {
        id: PhotoId(row.get::<_, String>("id")?.into()),
        source: PathBuf::from(OsStr::from_bytes(path)),
        source_missing: missing,
        source_count: usize::try_from(row.get::<_, i64>("source_count")?).unwrap_or(0),
        width: row.get("width")?,
        height: row.get("height")?,
        byte_size: unsigned(row.get("byte_size")?),
        imported_at: row.get("imported_at")?,
        metadata: PhotoMetadata {
            film_simulation: row
                .get::<_, Option<String>>("film_simulation")?
                .as_deref()
                .and_then(FilmSimulation::from_name),
            iso: row.get("iso")?,
            exposure_time: exposure.and_then(|(n, d)| ExposureTime::new(n, d)),
            f_number: row.get("f_number")?,
            focal_length_mm: row.get("focal_length_mm")?,
            camera_make: row.get("camera_make")?,
            camera_model: row.get("camera_model")?,
            lens: row.get("lens")?,
            captured_at: captured_local.and_then(|local| CaptureTime::new(local, captured_offset)),
        },
        description: row.get("description")?,
        title: row.get("title")?,
        caption: row.get("caption")?,
        tags: row
            .get::<_, Option<String>>("tags")?
            .and_then(|tags| serde_json::from_str(&tags).ok())
            .unwrap_or_default(),
        cloud: row
            .get::<_, Option<String>>("cloud_state")?
            .and_then(|state| serde_json::from_str(&state).ok())
            .unwrap_or_default(),
    })
}

/// Returns the photo that held `path` before, if another one did. That photo remembers the
/// path, so it can still say where its original was.
fn upsert_source(
    connection: &Connection,
    id: &PhotoId,
    path: &Path,
    stamp: SourceStamp,
    now: i64,
) -> rusqlite::Result<Option<PhotoId>> {
    let previous: Option<String> = connection
        .query_row(
            "SELECT photo_id FROM sources WHERE path = ?1 AND photo_id != ?2",
            params![path_bytes(path), id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(previous) = &previous {
        connection.execute(
            "UPDATE photos SET detached_source = ?2 WHERE id = ?1",
            params![previous, path_bytes(path)],
        )?;
    }
    connection.execute(
        "INSERT INTO sources (path, photo_id, byte_size, modified_ns, missing, added_at)
         VALUES (?1, ?2, ?3, ?4, 0, ?5)
         ON CONFLICT (path) DO UPDATE SET photo_id = excluded.photo_id,
            byte_size = excluded.byte_size, modified_ns = excluded.modified_ns, missing = 0",
        params![
            path_bytes(path),
            id.as_str(),
            signed(stamp.byte_size),
            stamp.modified_ns,
            now
        ],
    )?;
    Ok(previous.map(|previous| PhotoId(previous.into())))
}

/// SQLite integers are signed 64-bit; file sizes never approach the limit.
fn signed(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn unsigned(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn path_bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

fn path_from_row(row: &Row<'_>, ix: usize) -> rusqlite::Result<PathBuf> {
    Ok(PathBuf::from(OsStr::from_bytes(
        &row.get::<_, Vec<u8>>(ix)?,
    )))
}

pub(crate) fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
        })
}
