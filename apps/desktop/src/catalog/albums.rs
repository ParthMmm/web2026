//! The catalog's albums. Each change bumps the album's `revision` and sets it Waiting, so a
//! transfer lane that sent an older revision knows to send again. A member's `position` counts
//! from 0 with no gaps; every change writes the whole order in one transaction.

use super::{Catalog, PhotoId};
use crate::{
    albums::{AlbumRecord, AlbumSync, album_key, append_photos},
    cloud::{CloudId, CloudState, CloudStep},
};
use anyhow::Result;
use rusqlite::{OptionalExtension, Transaction, params};

/// An album as a transfer lane syncs it.
#[derive(Debug)]
pub struct AlbumToSync {
    pub title: String,
    pub server_id: Option<u64>,
    pub revision: i64,
    pub deleted: bool,
    /// The cloud IDs of the members the server knows, in album order.
    pub known: Vec<CloudId>,
}

/// Whether the server holds a photo in `state`, so it can be an album member there.
pub(super) fn server_knows(state: &CloudState) -> Option<&CloudId> {
    match state {
        CloudState::Draft { cloud_id }
        | CloudState::Publishing { cloud_id }
        | CloudState::Published { cloud_id }
        | CloudState::Unpublishing { cloud_id }
        | CloudState::Failed {
            cloud_id: Some(cloud_id),
            step: CloudStep::Publish | CloudStep::Unpublish,
            ..
        } => Some(cloud_id),
        _ => None,
    }
}

const WAITING: &str = r#"{"state":"Waiting"}"#;

fn members(transaction: &Transaction<'_>, album: i64) -> Result<Vec<PhotoId>> {
    let mut statement = transaction.prepare(
        "SELECT photo_id FROM album_photos WHERE album_id = ?1 ORDER BY position, photo_id",
    )?;
    let rows = statement
        .query_map([album], |row| Ok(PhotoId(row.get::<_, String>(0)?.into())))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Writes `order` as the album's members and marks the album changed.
fn write_order(transaction: &Transaction<'_>, album: i64, order: &[PhotoId]) -> Result<()> {
    transaction.execute("DELETE FROM album_photos WHERE album_id = ?1", [album])?;
    for (position, photo) in order.iter().enumerate() {
        transaction.execute(
            "INSERT INTO album_photos (album_id, photo_id, position)
             SELECT ?1, id, ?3 FROM photos WHERE id = ?2",
            params![album, photo.as_str(), position as i64],
        )?;
    }
    changed(transaction, album)
}

fn changed(transaction: &Transaction<'_>, album: i64) -> Result<()> {
    transaction.execute(
        "UPDATE albums SET revision = revision + 1, sync = ?2 WHERE id = ?1",
        params![album, WAITING],
    )?;
    Ok(())
}

/// Marks each album that holds the photo changed, and returns them. Only a Synced one becomes
/// Waiting: any other is sent again already, and a Failed one keeps its reason and its Retry.
pub(super) fn changed_holding(transaction: &Transaction<'_>, photo: &PhotoId) -> Result<Vec<i64>> {
    let mut statement = transaction.prepare(
        "UPDATE albums SET revision = revision + 1,
            sync = CASE sync WHEN '{\"state\":\"Synced\"}' THEN ?2 ELSE sync END
         WHERE id IN (SELECT album_id FROM album_photos WHERE photo_id = ?1) RETURNING id",
    )?;
    let albums = statement
        .query_map(params![photo.as_str(), WAITING], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(albums)
}

impl Catalog {
    /// Every album that isn't deleted, in title order without case, with its photos in order.
    pub fn albums(&self) -> Result<Vec<AlbumRecord>> {
        let mut statement = self.connection.prepare(
            "SELECT a.id, a.title, a.sync,
                (SELECT json_group_array(photo_id) FROM
                    (SELECT photo_id FROM album_photos WHERE album_id = a.id
                     ORDER BY position, photo_id))
             FROM albums a WHERE a.deleted = 0 ORDER BY a.key, a.id",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .map(|(id, title, sync, photos)| AlbumRecord {
                id,
                title,
                photos: photos
                    .and_then(|photos| serde_json::from_str::<Vec<String>>(&photos).ok())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|photo| PhotoId(photo.into()))
                    .collect(),
                sync: serde_json::from_str(&sync).unwrap_or_default(),
            })
            .collect())
    }

    /// The album titled `title` in any spelling, made when none is, with `photos` added after
    /// its own. `title` is already clean (`albums::clean_album_title`).
    pub fn create_album(&mut self, title: &str, photos: &[PhotoId]) -> Result<i64> {
        let key = album_key(title);
        let transaction = self.connection.transaction()?;
        let album: i64 = transaction.query_row(
            "INSERT INTO albums (title, key, sync) VALUES (?1, ?2, ?3)
             ON CONFLICT (key) DO UPDATE SET deleted = 0
             RETURNING id",
            params![title, key, WAITING],
            |row| row.get(0),
        )?;
        let mut order = members(&transaction, album)?;
        append_photos(&mut order, photos.iter().cloned());
        write_order(&transaction, album, &order)?;
        transaction.commit()?;
        Ok(album)
    }

    /// Gives the album a new title. Returns false, changing nothing, when another album has it.
    pub fn rename_album(&mut self, album: i64, title: &str) -> Result<bool> {
        let key = album_key(title);
        let transaction = self.connection.transaction()?;
        let taken: Option<i64> = transaction
            .query_row(
                "SELECT id FROM albums WHERE key = ?1 AND id <> ?2",
                params![key, album],
                |row| row.get(0),
            )
            .optional()?;
        if taken.is_some() {
            return Ok(false);
        }
        transaction.execute(
            "UPDATE albums SET title = ?2, key = ?3 WHERE id = ?1",
            params![album, title, key],
        )?;
        changed(&transaction, album)?;
        transaction.commit()?;
        Ok(true)
    }

    /// Removes the album; its photos stay. One the server holds stays as a deleted row until a
    /// transfer lane removes it there.
    pub fn delete_album(&mut self, album: i64) -> Result<()> {
        let transaction = self.connection.transaction()?;
        transaction.execute("DELETE FROM album_photos WHERE album_id = ?1", [album])?;
        transaction.execute(
            "DELETE FROM albums WHERE id = ?1 AND server_id IS NULL",
            [album],
        )?;
        transaction.execute("UPDATE albums SET deleted = 1 WHERE id = ?1", [album])?;
        changed(&transaction, album)?;
        transaction.commit()?;
        Ok(())
    }

    /// Changes the album's order with `change`, which gets the members in order.
    pub fn reorder_album(
        &mut self,
        album: i64,
        change: impl FnOnce(&mut Vec<PhotoId>),
    ) -> Result<()> {
        let transaction = self.connection.transaction()?;
        let before = members(&transaction, album)?;
        let mut order = before.clone();
        change(&mut order);
        if order != before {
            write_order(&transaction, album, &order)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// What a transfer lane sends for the album, or none when no row is left.
    pub fn album_to_sync(&self, album: i64) -> Result<Option<AlbumToSync>> {
        let row = self
            .connection
            .query_row(
                "SELECT title, server_id, revision, deleted FROM albums WHERE id = ?1",
                [album],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((title, server_id, revision, deleted)) = row else {
            return Ok(None);
        };
        let mut statement = self.connection.prepare(
            "SELECT u.state FROM album_photos ap JOIN uploads u ON u.photo_id = ap.photo_id
             WHERE ap.album_id = ?1 ORDER BY ap.position, ap.photo_id",
        )?;
        let known = statement
            .query_map([album], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|state| serde_json::from_str::<CloudState>(&state).ok())
            .filter_map(|state| server_knows(&state).cloned())
            .collect();
        Ok(Some(AlbumToSync {
            title,
            server_id: server_id.and_then(|id| u64::try_from(id).ok()),
            revision,
            deleted,
            known,
        }))
    }

    /// Keeps the server's ID for the album. Returns false when the album is gone.
    pub fn set_album_server_id(&mut self, album: i64, server_id: Option<u64>) -> Result<bool> {
        let changed = self.connection.execute(
            "UPDATE albums SET server_id = ?2 WHERE id = ?1",
            params![album, server_id.and_then(|id| i64::try_from(id).ok())],
        )?;
        Ok(changed > 0)
    }

    pub fn set_album_sync(&mut self, album: i64, sync: &AlbumSync) -> Result<()> {
        self.connection.execute(
            "UPDATE albums SET sync = ?2 WHERE id = ?1",
            params![album, serde_json::to_string(sync)?],
        )?;
        Ok(())
    }

    /// Marks the album Synced when its revision is still `revision`, else Waiting. Returns
    /// whether it is synced.
    pub fn finish_album_sync(&mut self, album: i64, revision: i64) -> Result<bool> {
        let synced = self.connection.execute(
            "UPDATE albums SET sync = '{\"state\":\"Synced\"}' WHERE id = ?1 AND revision = ?2",
            params![album, revision],
        )? > 0;
        if !synced {
            self.set_album_sync(album, &AlbumSync::Waiting)?;
        }
        Ok(synced)
    }

    /// Forgets a deleted album the server no longer holds.
    pub fn forget_album(&mut self, album: i64) -> Result<()> {
        self.connection
            .execute("DELETE FROM albums WHERE id = ?1 AND deleted = 1", [album])?;
        Ok(())
    }

    /// Every album a lane should sync: each not Synced, and each deleted row.
    pub fn albums_to_sync(&self) -> Result<Vec<i64>> {
        let mut statement = self.connection.prepare(
            "SELECT id FROM albums WHERE deleted = 1 OR sync <> '{\"state\":\"Synced\"}' ORDER BY id",
        )?;
        let rows = statement
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::{NewPhoto, SourceStamp},
        metadata::PhotoMetadata,
    };
    use std::path::PathBuf;

    fn catalog_with(count: u8) -> (tempfile::TempDir, Catalog, Vec<PhotoId>) {
        let temp = tempfile::tempdir().unwrap();
        let mut catalog = Catalog::open(&temp.path().join("catalog.sqlite")).unwrap();
        let metadata = PhotoMetadata::default();
        let ids = (0..count)
            .map(|index| {
                let id = PhotoId::from_hash(blake3::hash(&[index]));
                let source = PathBuf::from(format!("/photos/{index}.jpg"));
                catalog
                    .insert_photo(NewPhoto {
                        id: &id,
                        source: &source,
                        stamp: SourceStamp {
                            byte_size: 1,
                            modified_ns: 1,
                        },
                        width: 1,
                        height: 1,
                        metadata: &metadata,
                    })
                    .unwrap();
                id
            })
            .collect();
        (temp, catalog, ids)
    }

    fn photos(catalog: &Catalog) -> Vec<Vec<PhotoId>> {
        catalog
            .albums()
            .unwrap()
            .into_iter()
            .map(|album| album.photos)
            .collect()
    }

    #[test]
    fn an_album_keeps_one_title_per_spelling_and_its_order_across_a_reopen() {
        let (temp, mut catalog, ids) = catalog_with(3);
        let album = catalog.create_album("Coast", &ids[..1]).unwrap();
        assert_eq!(catalog.create_album("coast", &ids).unwrap(), album);
        catalog
            .reorder_album(album, |order| order.rotate_right(1))
            .unwrap();
        drop(catalog);

        let catalog = Catalog::open(&temp.path().join("catalog.sqlite")).unwrap();
        let albums = catalog.albums().unwrap();
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].title, "Coast", "the first spelling stays");
        assert_eq!(
            albums[0].photos,
            [ids[2].clone(), ids[0].clone(), ids[1].clone()]
        );
        assert_eq!(albums[0].sync, AlbumSync::Waiting);
    }

    #[test]
    fn a_rename_to_another_albums_title_is_refused() {
        let (_temp, mut catalog, _) = catalog_with(0);
        let coast = catalog.create_album("Coast", &[]).unwrap();
        catalog.create_album("Sea", &[]).unwrap();
        assert!(!catalog.rename_album(coast, "SEA").unwrap());
        assert!(catalog.rename_album(coast, "COAST").unwrap());
        let titles: Vec<String> = catalog
            .albums()
            .unwrap()
            .into_iter()
            .map(|album| album.title)
            .collect();
        assert_eq!(titles, ["COAST", "Sea"]);
    }

    #[test]
    fn a_sync_marks_the_album_synced_only_when_nothing_changed_while_it_ran() {
        let (_temp, mut catalog, ids) = catalog_with(2);
        let album = catalog.create_album("Coast", &ids).unwrap();
        let sent = catalog.album_to_sync(album).unwrap().unwrap();
        catalog
            .reorder_album(album, |order| order.reverse())
            .unwrap();
        assert!(!catalog.finish_album_sync(album, sent.revision).unwrap());
        assert_eq!(catalog.albums_to_sync().unwrap(), [album]);

        let sent = catalog.album_to_sync(album).unwrap().unwrap();
        assert!(catalog.finish_album_sync(album, sent.revision).unwrap());
        assert_eq!(catalog.albums().unwrap()[0].sync, AlbumSync::Synced);
        assert!(catalog.albums_to_sync().unwrap().is_empty());
    }

    #[test]
    fn a_sync_sends_only_the_members_the_server_holds_in_album_order() {
        let (_temp, mut catalog, ids) = catalog_with(4);
        let cloud = |index: usize| CloudId::from_hex(&format!("{index:064}"));
        catalog
            .set_cloud_state(&ids[0], &CloudState::Draft { cloud_id: cloud(0) })
            .unwrap();
        catalog
            .set_cloud_state(
                &ids[1],
                &CloudState::Uploading {
                    cloud_id: cloud(1),
                    missing: Vec::new(),
                },
            )
            .unwrap();
        catalog
            .set_cloud_state(&ids[2], &CloudState::Published { cloud_id: cloud(2) })
            .unwrap();
        let album = catalog
            .create_album(
                "Coast",
                &[
                    ids[2].clone(),
                    ids[3].clone(),
                    ids[1].clone(),
                    ids[0].clone(),
                ],
            )
            .unwrap();
        let sent = catalog.album_to_sync(album).unwrap().unwrap();
        assert_eq!(sent.known, [cloud(2), cloud(0)]);
    }

    #[test]
    fn a_photo_that_becomes_draft_or_published_sets_its_synced_album_waiting() {
        let (_temp, mut catalog, ids) = catalog_with(1);
        let cloud_id = CloudId::from_hex(&"a".repeat(64));
        let album = catalog.create_album("Coast", &ids).unwrap();
        let draft = CloudState::Draft {
            cloud_id: cloud_id.clone(),
        };
        let published = CloudState::Published {
            cloud_id: cloud_id.clone(),
        };
        let unpublishing = CloudState::Unpublishing { cloud_id };
        for (before, after) in [
            (&CloudState::Queued, &draft),
            (&draft, &published),
            (&unpublishing, &draft),
        ] {
            catalog.set_cloud_state(&ids[0], before).unwrap();
            let sent = catalog.album_to_sync(album).unwrap().unwrap();
            assert!(catalog.finish_album_sync(album, sent.revision).unwrap());

            catalog.set_cloud_state(&ids[0], after).unwrap();
            assert_eq!(catalog.albums().unwrap()[0].sync, AlbumSync::Waiting);
            assert_eq!(catalog.albums_to_sync().unwrap(), [album], "{after:?}");
            assert!(
                !catalog.finish_album_sync(album, sent.revision).unwrap(),
                "a sync that ran meanwhile sends again"
            );
        }
    }

    #[test]
    fn a_failed_album_keeps_its_reason_when_its_photo_becomes_a_draft() {
        let (_temp, mut catalog, ids) = catalog_with(1);
        let album = catalog.create_album("Coast", &ids).unwrap();
        let failed = AlbumSync::Failed {
            reason: "The photo API refused the owner token.".into(),
        };
        catalog.set_album_sync(album, &failed).unwrap();
        let cloud_id = CloudId::from_hex(&"a".repeat(64));
        let albums = catalog
            .set_cloud_state(&ids[0], &CloudState::Draft { cloud_id })
            .unwrap();
        assert_eq!(albums, [album], "still sent");
        assert_eq!(catalog.albums().unwrap()[0].sync, failed);
    }

    #[test]
    fn a_deleted_album_the_server_holds_waits_hidden_until_a_lane_removes_it() {
        let (_temp, mut catalog, ids) = catalog_with(1);
        let local = catalog.create_album("Local", &ids).unwrap();
        let held = catalog.create_album("Held", &ids).unwrap();
        assert!(catalog.set_album_server_id(held, Some(7)).unwrap());
        catalog.delete_album(local).unwrap();
        catalog.delete_album(held).unwrap();
        assert!(catalog.albums().unwrap().is_empty(), "both hidden");
        assert!(
            catalog.album_to_sync(local).unwrap().is_none(),
            "never sent: gone"
        );
        assert_eq!(catalog.albums_to_sync().unwrap(), [held]);
        let sent = catalog.album_to_sync(held).unwrap().unwrap();
        assert!(sent.deleted && sent.server_id == Some(7));

        catalog.forget_album(held).unwrap();
        assert!(catalog.albums_to_sync().unwrap().is_empty());
        assert_eq!(photos(&catalog), Vec::<Vec<PhotoId>>::new());
    }
}
