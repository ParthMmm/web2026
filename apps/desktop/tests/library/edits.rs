//! Words, tags and albums the owner saved: kept when the library closes with them still queued,
//! and reported when the catalog can't keep them.

use super::*;
use photo_prototype::{Edit, NewWords};
use rusqlite::Connection;

fn titled(title: &str) -> NewWords {
    NewWords {
        title: Some(title.into()),
        ..NewWords::default()
    }
}

/// A second connection to the library's catalog.
fn catalog(root: &Path) -> Connection {
    Connection::open(root.join("catalog.sqlite")).unwrap()
}

/// A library in `root` with one photo.
fn with_photo(temp: &Path, root: &Path) -> (Library, PhotoId) {
    let source = temp.join("photo.jpg");
    solid(&source, 60, 40, [10, 30, 90]);
    let library = open(root);
    let (outcomes, _) = import(&library, &[source]);
    let id = added_id(&outcomes[0].1);
    (library, id)
}

/// Waits for the next failed edit, and returns its photo, none for an album, and the reason.
fn until_failed(library: &Library) -> (Option<PhotoId>, String) {
    loop {
        if let Event::EditEnded {
            edit,
            result: Err(reason),
        } = library
            .recv_timeout(TIMEOUT)
            .expect("no failure was reported")
        {
            let photo = match edit {
                Edit::Photo(id, _) => Some(id),
                Edit::Album(_) => None,
            };
            return (photo, reason);
        }
    }
}

#[test]
fn edits_queued_behind_an_import_are_kept_when_the_library_closes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("library");
    let (library, id) = with_photo(temp.path(), &root);
    library.create_album("Sea".into(), Vec::new());
    while !matches!(
        library.recv_timeout(TIMEOUT).unwrap(),
        Event::EditEnded { .. }
    ) {}
    let other = catalog(&root);
    other
        .execute(
            r#"UPDATE albums SET sync = '{"state":"Failed","reason":"no answer"}'"#,
            [],
        )
        .unwrap();

    // Nobody reads the events, so the import fills the channel and its job stays unfinished.
    let damaged = temp.path().join("damaged");
    std::fs::create_dir_all(&damaged).unwrap();
    for ix in 0..80 {
        std::fs::write(
            damaged.join(format!("{ix}.jpg")),
            format!("not a JPEG {ix}"),
        )
        .unwrap();
    }
    library.import(vec![damaged]);
    let failed = || -> i64 {
        other
            .query_row("SELECT COUNT(*) FROM import_failures", [], |row| row.get(0))
            .unwrap()
    };
    let deadline = Instant::now() + TIMEOUT;
    while failed() < 64 {
        assert!(
            Instant::now() < deadline,
            "the import never filled the channel"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    library.keep_words(id.clone(), titled("Low tide"));
    library.add_tag(id.clone(), "Harbour".into());
    library.retry_albums();
    library.create_album("Coast".into(), vec![id.clone()]);
    drop(library);
    assert!(
        failed() < 80,
        "closing the library ran the rest of the import"
    );

    let reopened = open(&root);
    let photo = &reopened.photos()[0];
    assert_eq!(photo.title.as_deref(), Some("Low tide"));
    assert_eq!(photo.tags, ["Harbour"]);
    let albums: Vec<_> = reopened
        .albums()
        .iter()
        .map(|album| (album.title.as_str(), album.photos.clone()))
        .collect();
    assert_eq!(albums, [("Coast", vec![id]), ("Sea", Vec::new())]);
    assert!(
        reopened.albums()[1].sync.is_failed(),
        "closing the library retried the album"
    );
}

#[test]
fn a_save_while_the_catalog_is_locked_past_the_timeout_is_reported_and_can_be_retried() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("library");
    let (library, id) = with_photo(temp.path(), &root);
    let lock = catalog(&root);
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    library.keep_words(id.clone(), titled("Low tide"));
    let (photo, message) = until_failed(&library);
    assert_eq!(photo.as_ref(), Some(&id));
    assert_eq!(library.current_photos().unwrap()[0].title, None);
    assert!(message.contains("locked"), "{message}");

    lock.execute_batch("ROLLBACK").unwrap();
    library.keep_words(id, titled("Low tide"));
    loop {
        if let Event::MetadataUpdated { photo } = library.recv_timeout(TIMEOUT).unwrap() {
            assert_eq!(photo.title.as_deref(), Some("Low tide"));
            break;
        }
    }
}

#[test]
fn a_tag_or_album_change_the_catalog_refuses_is_reported() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("library");
    let (library, id) = with_photo(temp.path(), &root);
    library.add_tag(id.clone(), "Harbour".into());
    library.create_album("Coast".into(), vec![id.clone()]);
    let album = loop {
        if let Event::AlbumsChanged { albums } = library.recv_timeout(TIMEOUT).unwrap() {
            break albums[0].id;
        }
    };
    catalog(&root)
        .execute_batch(
            "CREATE TRIGGER no_tag BEFORE INSERT ON photo_tags
                BEGIN SELECT RAISE(ABORT, 'no room'); END;
             CREATE TRIGGER no_untag BEFORE DELETE ON photo_tags
                BEGIN SELECT RAISE(ABORT, 'no room'); END;
             CREATE TRIGGER no_album BEFORE UPDATE ON albums
                BEGIN SELECT RAISE(ABORT, 'no room'); END;",
        )
        .unwrap();
    let refused = |photo: Option<&PhotoId>| {
        let (failed, message) = until_failed(&library);
        assert_eq!(failed.as_ref(), photo);
        assert!(message.contains("no room"), "{message}");
    };

    library.add_tag(id.clone(), "Night".into());
    refused(Some(&id));
    library.remove_tag(id.clone(), "Harbour".into());
    refused(Some(&id));
    library.rename_album(album, "Sea".into());
    refused(None);
    library.remove_from_album(album, vec![id]);
    refused(None);
    assert!(!library.is_saving(), "every change has ended");
}

#[test]
fn a_save_for_a_photo_that_left_the_library_is_reported() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("library");
    let (library, gone) = with_photo(temp.path(), &root);
    let source = temp.path().join("photo.jpg");
    solid(&source, 80, 40, [90, 30, 10]);
    import(&library, &[source]);
    library.keep_words(gone.clone(), titled("Low tide"));
    let (photo, message) = until_failed(&library);
    assert_eq!(photo, Some(gone));
    assert!(message.contains("no longer in the library"), "{message}");
}
