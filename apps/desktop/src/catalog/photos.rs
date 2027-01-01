//! The catalog's photos, their sources, renditions, failed imports, cloud states, words and
//! tags: every query after `Catalog::open`.

use super::{
    Catalog, DerivativeRecord, ImportFailure, NewPhoto, PHOTO_SELECT, PhotoId, PhotoRecord,
    PhotoWords, SourceRecord, SourceStamp,
    albums::{changed_holding, server_knows},
    path_bytes, path_from_row, photo_from_row, signed, unix_now, unsigned, upsert_source,
};
use crate::{
    api::Manifest,
    cloud::CloudState,
    derivative::DerivativeSize,
    metadata::{CaptureTime, ExposureTime, FilmSimulation},
    tags::tag_key,
};
use anyhow::{Context, Result};
use rusqlite::{OptionalExtension, params};
use std::path::{Path, PathBuf};

impl Catalog {
    /// Every photo, ordered by preferred source path. A photo that lost its last source
    /// is among them when [`Self::remove_orphan`] kept it.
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

    /// Deletes the photo when it has no source left, unless the cloud may hold it or it has a
    /// word, a tag or an album place. Returns whether it was deleted.
    pub fn remove_orphan(&mut self, id: &PhotoId) -> Result<bool> {
        let deleted = self.connection.execute(
            "DELETE FROM photos WHERE id = ?1
                AND description IS NULL AND title IS NULL AND caption IS NULL
                AND NOT EXISTS (SELECT 1 FROM sources WHERE photo_id = ?1)
                AND NOT EXISTS (SELECT 1 FROM photo_tags WHERE photo_id = ?1)
                AND NOT EXISTS (SELECT 1 FROM album_photos WHERE photo_id = ?1)
                AND NOT EXISTS
                    (SELECT 1 FROM uploads WHERE photo_id = ?1 AND cloud_id IS NOT NULL)",
            [id.as_str()],
        )?;
        Ok(deleted > 0)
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

    /// Records a photo's cloud state, keeping its prepared manifest. When the photo becomes
    /// Draft or Published, or the server newly holds it, marks each album that holds it changed in
    /// the same transaction, so a quit can't lose the sync, and returns those albums.
    pub fn set_cloud_state(&mut self, id: &PhotoId, state: &CloudState) -> Result<Vec<i64>> {
        let settled = matches!(
            state,
            CloudState::Draft { .. } | CloudState::Published { .. }
        );
        let newly_held = server_knows(state).is_some()
            && !self
                .cloud_state(id)
                .is_ok_and(|before| server_knows(&before).is_some());
        let transaction = self.connection.transaction()?;
        transaction.execute(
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
        let albums = if settled || newly_held {
            changed_holding(&transaction, id)?
        } else {
            Vec::new()
        };
        transaction.commit()?;
        Ok(albums)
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
