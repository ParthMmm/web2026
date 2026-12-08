//! Persistent local catalog: photo identities, source references, derivative
//! records, per-file import failures, and each photo's cloud state.

use crate::{
    cloud::CloudState,
    metadata::{CaptureTime, ExposureTime, FilmSimulation, PhotoMetadata},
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
mod photos;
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
