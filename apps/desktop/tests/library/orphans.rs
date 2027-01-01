//! What happens to a photo whose last source is gone.

use super::*;
use photo_prototype::{NewWords, PhotoWords, albums::AlbumRecord};

/// Waits for the album edit that `done` accepts.
fn until_albums(library: &Library, done: impl Fn(&[AlbumRecord]) -> bool) {
    loop {
        match library.recv_timeout(TIMEOUT).expect("albums stalled") {
            Event::AlbumsChanged { albums } if done(&albums) => return,
            _ => {}
        }
    }
}

#[test]
fn a_photo_with_words_a_tag_or_an_album_place_stays_when_its_original_changes_in_place() {
    let temp = tempfile::tempdir().unwrap();
    let sources: Vec<PathBuf> = ["all", "title", "caption", "description", "tag", "album"]
        .iter()
        .map(|name| temp.path().join(format!("{name}.jpg")))
        .collect();
    for (ix, source) in (0u8..).zip(&sources) {
        solid(source, 60, 40, [ix * 40, 60, 90]);
    }
    let root = temp.path().join("library");
    let library = open(&root);
    let ids: Vec<PhotoId> = sources
        .iter()
        .map(|source| added_id(&import(&library, std::slice::from_ref(source)).0[0].1))
        .collect();
    let words = |title: Option<&str>, caption: Option<&str>, description: Option<&str>| NewWords {
        title: title.map(Into::into),
        caption: caption.map(Into::into),
        description: description.map(Into::into),
    };
    library.keep_words(ids[0].clone(), words(Some("Harbour"), None, None));
    library.add_tag(ids[0].clone(), "sea".into());
    library.keep_words(ids[1].clone(), words(Some("Title"), None, None));
    library.keep_words(ids[2].clone(), words(None, Some("Caption"), None));
    library.keep_words(ids[3].clone(), words(None, None, Some("Description")));
    library.add_tag(ids[4].clone(), "sky".into());
    let members = [ids[0].clone(), ids[5].clone()];
    library.create_album("Coast".into(), members.to_vec());
    // Edits run in order, so the words and tags are kept once the album is.
    until_albums(&library, |albums| {
        albums.len() == 1 && albums[0].photos == members
    });
    let before = library.current_photos().unwrap();

    for (ix, source) in (0u8..).zip(&sources) {
        let modified = std::fs::metadata(source).unwrap().modified().unwrap();
        solid(source, 80, 40, [ix * 40, 60, 90]);
        // An import skips a file whose size and time are unchanged, so the time moves on.
        let file = std::fs::File::options().write(true).open(source).unwrap();
        file.set_modified(modified + Duration::from_secs(5))
            .unwrap();
    }
    library.import(sources.clone());
    let (mut detached, mut removed) = (Vec::new(), Vec::new());
    loop {
        match library.recv_timeout(TIMEOUT).unwrap() {
            Event::Detached { photo } => detached.push(photo.id),
            Event::Removed { id } => removed.push(id),
            Event::ImportFinished { .. } => break,
            _ => {}
        }
    }
    assert_eq!(removed, []);
    detached.sort();
    let mut kept = ids.clone();
    kept.sort();
    assert_eq!(detached, kept);
    drop(library);

    let library = open(&root);
    assert_eq!(library.photos().len(), 12, "the old photos and the new");
    for old in &before {
        let photo = library.photos().iter().find(|p| p.id == old.id).unwrap();
        assert!(photo.source_missing);
        assert_eq!(photo.words(), old.words());
        assert_eq!(photo.tags, old.tags);
    }
    for new in library.photos().iter().filter(|p| !ids.contains(&p.id)) {
        assert!(!new.source_missing);
        assert_eq!(new.words(), PhotoWords::default());
        assert!(new.tags.is_empty());
    }
    assert_eq!(library.albums()[0].photos, members);
}

#[test]
fn importing_a_new_path_leaves_an_unrelated_photo_without_sources_alone() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("photo.jpg");
    let other = temp.path().join("other.jpg");
    solid(&source, 60, 40, [30, 60, 90]);
    solid(&other, 60, 40, [90, 60, 30]);
    let root = temp.path().join("library");
    let library = open(&root);
    let (outcomes, _) = import(&library, &[source]);
    let id = added_id(&outcomes[0].1);
    drop(library);
    rusqlite::Connection::open(root.join("catalog.sqlite"))
        .unwrap()
        .execute("DELETE FROM sources", [])
        .unwrap();

    let library = open(&root);
    import(&library, &[other]);
    let photos = library.current_photos().unwrap();
    assert!(photos.iter().any(|photo| photo.id == id), "{photos:?}");
}
