//! The catalog's tags, kept again under the rules in `crate::tags` when those rules change.

use crate::tags::{clean_tag, tag_key};
use anyhow::Result;
use rusqlite::{Transaction, params};
use std::collections::HashMap;

/// Gives each tag the label and key the rules in `crate::tags` give it now, and makes tags that
/// now share a key one tag: the oldest stays, with every photo the others carried.
pub(super) fn rekey(transaction: &Transaction<'_>) -> Result<()> {
    let tags = {
        let mut statement = transaction.prepare("SELECT id, label FROM tags ORDER BY id")?;
        statement
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut kept: HashMap<String, i64> = HashMap::new();
    let mut relabel = Vec::new();
    for (id, label) in tags {
        let label = clean_tag(&label).unwrap_or(label);
        let key = tag_key(&label);
        if let Some(&survivor) = kept.get(&key) {
            transaction.execute(
                "INSERT INTO photo_tags (photo_id, tag_id)
                 SELECT photo_id, ?1 FROM photo_tags WHERE tag_id = ?2
                 ON CONFLICT (photo_id, tag_id) DO NOTHING",
                params![survivor, id],
            )?;
            transaction.execute("DELETE FROM photo_tags WHERE tag_id = ?1", [id])?;
            transaction.execute("DELETE FROM tags WHERE id = ?1", [id])?;
        } else {
            kept.insert(key.clone(), id);
            relabel.push((id, label, key));
        }
    }
    // So that no new key meets a tag's old one, every tag first takes a key no label gives: a
    // clean label never starts with a space.
    transaction.execute("UPDATE tags SET key = ' ' || id", [])?;
    for (id, label, key) in relabel {
        transaction.execute(
            "UPDATE tags SET label = ?2, key = ?3 WHERE id = ?1",
            params![id, label, key],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{
        catalog::{Catalog, NewPhoto, PhotoId, SourceStamp},
        metadata::PhotoMetadata,
    };
    use rusqlite::params;
    use std::path::{Path, PathBuf};

    fn photo(catalog: &mut Catalog, index: u8) -> PhotoId {
        let id = PhotoId::from_hash(blake3::hash(&[index]));
        catalog
            .insert_photo(NewPhoto {
                id: &id,
                source: &PathBuf::from(format!("/photos/{index}.jpg")),
                stamp: SourceStamp {
                    byte_size: 1,
                    modified_ns: 1,
                },
                width: 1,
                height: 1,
                metadata: &PhotoMetadata::default(),
            })
            .unwrap();
        id
    }

    fn tags_of(catalog: &Catalog, id: &PhotoId) -> Vec<String> {
        catalog
            .photos()
            .unwrap()
            .into_iter()
            .find(|photo| &photo.id == id)
            .unwrap()
            .tags
    }

    /// A schema 8 catalog: tags keyed as before NFC, with `(label, key, photo indexes)`.
    fn schema_8_catalog(path: &Path, tags: &[(&str, &str, &[usize])]) -> Vec<PhotoId> {
        let mut catalog = Catalog::open(path).unwrap();
        let ids: Vec<_> = (0..3).map(|index| photo(&mut catalog, index)).collect();
        for (label, key, photos) in tags {
            catalog
                .connection
                .execute(
                    "INSERT INTO tags (label, key) VALUES (?1, ?2)",
                    params![label, key],
                )
                .unwrap();
            let tag = catalog.connection.last_insert_rowid();
            for &index in *photos {
                catalog
                    .connection
                    .execute(
                        "INSERT INTO photo_tags (photo_id, tag_id) VALUES (?1, ?2)",
                        params![ids[index].as_str(), tag],
                    )
                    .unwrap();
            }
        }
        catalog
            .connection
            .pragma_update(None, "user_version", 8)
            .unwrap();
        ids
    }

    #[test]
    fn a_tag_kept_decomposed_is_found_and_removed_after_the_upgrade() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("catalog.sqlite");
        let ids = schema_8_catalog(&path, &[("Cafe\u{301}", "cafe\u{301}", &[0])]);

        let mut catalog = Catalog::open(&path).unwrap();
        assert_eq!(tags_of(&catalog, &ids[0]), ["Caf\u{e9}"]);
        assert!(
            !catalog.add_tag(&ids[0], "CAF\u{c9}").unwrap(),
            "the composed spelling is the same tag"
        );
        assert!(catalog.remove_tag(&ids[0], "Cafe\u{301}").unwrap());
        assert!(tags_of(&catalog, &ids[0]).is_empty());
    }

    #[test]
    fn two_spellings_kept_as_two_tags_become_one_with_every_photo() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("catalog.sqlite");
        let ids = schema_8_catalog(
            &path,
            &[
                ("Cafe\u{301}", "cafe\u{301}", &[0, 1]),
                ("caf\u{e9}", "caf\u{e9}", &[1, 2]),
                ("Sea", "sea", &[2]),
            ],
        );

        let mut catalog = Catalog::open(&path).unwrap();
        assert_eq!(tags_of(&catalog, &ids[0]), ["Caf\u{e9}"]);
        assert_eq!(tags_of(&catalog, &ids[1]), ["Caf\u{e9}"]);
        assert_eq!(tags_of(&catalog, &ids[2]), ["Caf\u{e9}", "Sea"]);
        let tags: i64 = catalog
            .connection
            .query_row("SELECT COUNT(*) FROM tags", [], |row| row.get(0))
            .unwrap();
        assert_eq!(tags, 2, "the older tag stays and the other is gone");

        assert!(catalog.remove_tag(&ids[2], "caf\u{e9}").unwrap());
        assert_eq!(tags_of(&catalog, &ids[2]), ["Sea"]);
        drop(catalog);
        let catalog = Catalog::open(&path).unwrap();
        assert_eq!(
            tags_of(&catalog, &ids[1]),
            ["Caf\u{e9}"],
            "and stays merged"
        );
    }
}
