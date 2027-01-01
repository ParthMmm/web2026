//! Saves the catalog hasn't answered yet: a quit waits for them, and one that fails is shown and
//! can be saved again.

use super::{
    super::{press, settle, text_in},
    Setup, WAIT_STEP, flow, local,
};
use crate::{
    DerivativeSize,
    albums::AlbumSync,
    ui::gallery::{AlbumName, Destination, Gallery},
};
use rune::{QuitReason, QuitResponse, Runtime};
use std::{
    fs::File,
    process::{Child, Command},
    time::Instant,
};

/// The titles the catalog in `setup` holds, read as the next start would.
fn stored_titles(setup: &Setup) -> Vec<String> {
    let catalog = rusqlite::Connection::open(setup.root.join("catalog.sqlite")).unwrap();
    let mut titles = catalog
        .prepare("SELECT title FROM photos WHERE title IS NOT NULL")
        .unwrap();
    let rows = titles.query_map([], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

/// What the status bar says. Its text shares the key `status` with an album's sync mark.
fn said(rt: &Runtime<Gallery>) -> String {
    text_in(rt, "status-bar")
}

/// Runs frames until `done`, or fails with what the status bar says.
fn until_window(rt: &mut Runtime<Gallery>, done: impl Fn(&Runtime<Gallery>) -> bool) {
    let deadline = Instant::now() + flow::TIMEOUT;
    while !done(rt) {
        assert!(Instant::now() < deadline, "{}", said(rt));
        std::thread::sleep(WAIT_STEP);
        rt.frame(0.05);
    }
}

fn save_title(rt: &mut Runtime<Gallery>, title: &str) {
    press(rt, "photo-title");
    rt.paste(title);
    settle(rt);
    press(rt, "save-words");
}

/// Whether the app quit, or asked its host to: a headless host leaves that request in place.
fn quits(rt: &Runtime<Gallery>) -> bool {
    rt.quitted() || rt.shell_request == Some(rune::Shell::Quit)
}

fn says_not_saved(rt: &Runtime<Gallery>) -> bool {
    said(rt).contains("Couldn't save the change to")
}

/// Imports a named pipe, and returns once the background lane reads it. That import runs until
/// the returned end closes, then fails.
#[allow(
    clippy::disallowed_methods,
    reason = "the standard library makes no pipe with a name"
)]
fn import_that_waits(rt: &Runtime<Gallery>, setup: &Setup) -> File {
    let pipe = setup.root.join("pipe.jpg");
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    rt.state
        .backend
        .library()
        .unwrap()
        .import(vec![pipe.clone()]);
    // Opening the end to write waits for a reader.
    File::options().write(true).open(pipe).unwrap()
}

/// Closes the pipe's end in a moment, from another process, as a session's end blocks this one.
#[allow(clippy::disallowed_methods, reason = "a test can't start a thread")]
fn close_later(pipe: File) -> Child {
    Command::new("sleep")
        .arg("0.3")
        .stdout(pipe)
        .spawn()
        .unwrap()
}

#[test]
fn quitting_keeps_a_title_saved_while_a_photo_imports() {
    for reason in [QuitReason::User, QuitReason::SessionEnd] {
        let (mut rt, _api, setup) = local(1);
        let import = import_that_waits(&rt, &setup);
        save_title(&mut rt, "Low tide");
        let mut import = close_later(import);
        rt.request_quit(reason);
        if reason == QuitReason::User {
            until_window(&mut rt, quits);
        }
        assert!(quits(&rt));
        // The process ends here.
        assert_eq!(stored_titles(&setup), ["Low tide"], "{reason:?}");
        import.wait().unwrap();
    }
}

#[test]
fn a_save_that_fails_while_the_app_quits_calls_the_quit_off_and_can_be_saved_again() {
    let (mut rt, _api, setup) = local(1);
    let lock = rusqlite::Connection::open(setup.root.join("catalog.sqlite")).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    save_title(&mut rt, "Low tide");
    assert_eq!(rt.request_quit(QuitReason::User), QuitResponse::Defer);
    settle(&mut rt);
    assert!(said(&rt).contains("before quitting"));
    until_window(&mut rt, says_not_saved);
    assert!(!quits(&rt));
    assert_eq!(rt.state.photos[0].record.title, None);

    lock.execute_batch("ROLLBACK").unwrap();
    settle(&mut rt);
    press(&mut rt, "save-words");
    rt.request_quit(QuitReason::User);
    until_window(&mut rt, quits);
    assert_eq!(stored_titles(&setup), ["Low tide"]);
}

#[test]
fn a_save_whose_photo_cannot_be_read_can_be_saved_again_without_retyping() {
    let (mut rt, _api, setup) = local(1);
    let other = rusqlite::Connection::open(setup.root.join("catalog.sqlite")).unwrap();
    other
        .execute_batch("ALTER TABLE photo_tags RENAME TO photo_tags_away")
        .unwrap();
    save_title(&mut rt, "Low tide");
    until_window(&mut rt, says_not_saved);
    assert_eq!(rt.state.photos[0].record.title, None);

    other
        .execute_batch("ALTER TABLE photo_tags_away RENAME TO photo_tags")
        .unwrap();
    settle(&mut rt);
    press(&mut rt, "save-words");
    until_window(&mut rt, |rt| !says_not_saved(rt));
    assert_eq!(stored_titles(&setup), ["Low tide"]);
}

/// One value from the catalog in `setup`, read as the next start would.
fn stored<T: rusqlite::types::FromSql>(setup: &Setup, query: &str) -> T {
    let catalog = rusqlite::Connection::open(setup.root.join("catalog.sqlite")).unwrap();
    catalog.query_row(query, [], |row| row.get(0)).unwrap()
}

/// Waits until the catalog holds the tag `label`, with no frame, so the window reads nothing.
fn until_tagged(setup: &Setup, label: &str) {
    let query = format!(
        "SELECT COUNT(*) FROM photo_tags JOIN tags ON tags.id = tag_id WHERE label = '{label}'"
    );
    let deadline = Instant::now() + flow::TIMEOUT;
    while stored::<i64>(setup, &query) == 0 {
        assert!(Instant::now() < deadline, "{label} was never kept");
        std::thread::sleep(WAIT_STEP);
    }
}

fn refuse_titles(setup: &Setup) {
    rusqlite::Connection::open(setup.root.join("catalog.sqlite"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_title BEFORE UPDATE OF title ON photos
                BEGIN SELECT RAISE(ABORT, 'no room'); END",
        )
        .unwrap();
}

#[test]
fn a_quit_that_waits_starts_no_other_work_until_it_is_called_off() {
    let (mut rt, _api, setup) = local(1);
    let id = rt.state.photos[0].record.id.clone();
    rt.state
        .backend
        .library()
        .unwrap()
        .create_album("Sea".into(), Vec::new());
    until_window(&mut rt, |rt| {
        rt.state
            .albums
            .records
            .first()
            .is_some_and(|album| album.sync == AlbumSync::Synced)
    });
    rusqlite::Connection::open(setup.root.join("catalog.sqlite"))
        .unwrap()
        .execute_batch(r#"UPDATE albums SET sync = '{"state":"Failed","reason":"no answer"}'"#)
        .unwrap();
    refuse_titles(&setup);
    let next = setup.root.join("next.jpg");
    flow::photo(&next, 9);

    let import = import_that_waits(&rt, &setup);
    let library = rt.state.backend.library().unwrap();
    let preview = library.derivative_path(&id, DerivativeSize::Desktop);
    library.import(vec![next]);
    library.retry_albums();
    library.create_album("Coast".into(), Vec::new());
    save_title(&mut rt, "Low tide");
    assert_eq!(rt.request_quit(QuitReason::User), QuitResponse::Defer);
    let library = rt.state.backend.library().unwrap();
    library.request_preview(&id);
    drop(import);

    // The window reads nothing here, so it can't know yet that the save failed.
    let albums = "SELECT COUNT(*) FROM albums";
    let deadline = Instant::now() + flow::TIMEOUT;
    while stored::<i64>(&setup, albums) < 2 {
        assert!(Instant::now() < deadline, "the album was never kept");
        std::thread::sleep(WAIT_STEP);
    }
    library.add_tag(id, "Night".into());
    until_tagged(&setup, "Night");
    let photos = "SELECT COUNT(*) FROM photos";
    let failed = "SELECT COUNT(*) FROM albums WHERE sync LIKE '%Failed%'";
    assert_eq!(stored::<i64>(&setup, photos), 1, "the next import ran");
    assert_eq!(stored::<i64>(&setup, failed), 1, "the album was retried");
    let synced = "SELECT COUNT(*) FROM albums WHERE sync LIKE '%Synced%'";
    assert_eq!(stored::<i64>(&setup, synced), 0, "the new album was sent");
    assert!(!preview.exists(), "the preview was made");

    until_window(&mut rt, says_not_saved);
    assert!(!quits(&rt));
    until_window(&mut rt, |_| {
        stored::<i64>(&setup, photos) == 2 && stored::<i64>(&setup, synced) == 2 && preview.exists()
    });
}

#[test]
fn a_tag_kept_after_a_title_that_failed_leaves_the_failure_shown() {
    let (mut rt, _api, setup) = local(1);
    let id = rt.state.photos[0].record.id.clone();
    refuse_titles(&setup);
    save_title(&mut rt, "Low tide");
    let library = rt.state.backend.library().unwrap();
    library.add_tag(id, "Harbour".into());
    until_tagged(&setup, "Harbour");
    until_window(&mut rt, |rt| {
        !rt.state.backend.library().unwrap().is_saving()
    });
    settle(&mut rt);
    assert!(says_not_saved(&rt), "{}", said(&rt));

    rusqlite::Connection::open(setup.root.join("catalog.sqlite"))
        .unwrap()
        .execute_batch("DROP TRIGGER no_title")
        .unwrap();
    press(&mut rt, "save-words");
    until_window(&mut rt, |rt| !says_not_saved(rt));
    assert_eq!(stored_titles(&setup), ["Low tide"]);
}

#[test]
fn a_drag_that_failed_stays_shown_after_a_step_that_moved_nothing() {
    let (mut rt, _api, setup) = local(3);
    let ids: Vec<_> = rt
        .state
        .photos
        .iter()
        .map(|photo| photo.record.id.clone())
        .collect();
    let last = ids[2].clone();
    let library = rt.state.backend.library().unwrap();
    library.create_album("Sea".into(), ids.clone());
    until_window(&mut rt, |rt| !rt.state.albums.records.is_empty());
    let album = rt.state.albums.records[0].id;
    rt.update_if(|gallery, _| {
        let name = AlbumName::from(&gallery.albums.records[0]);
        gallery.open_destination(Destination::Album(name));
        gallery.selection.select(last.clone());
        true
    });
    let catalog = rusqlite::Connection::open(setup.root.join("catalog.sqlite")).unwrap();
    catalog
        .execute_batch(
            "CREATE TRIGGER no_order BEFORE UPDATE OF revision ON albums
                BEGIN SELECT RAISE(ABORT, 'no room'); END",
        )
        .unwrap();
    let saved = |rt: &Runtime<Gallery>| !rt.state.backend.library().unwrap().is_saving();
    let drag = |rt: &Runtime<Gallery>| {
        let library = rt.state.backend.library().unwrap();
        library.move_in_album_to(album, last.clone(), 0);
    };
    let step = |rt: &mut Runtime<Gallery>, delta| {
        rt.update_if(|gallery, _| {
            gallery.move_focus_in_album(delta);
            true
        });
    };
    let order = |rt: &Runtime<Gallery>| rt.state.albums.records[0].photos.clone();

    let import = import_that_waits(&rt, &setup);
    drag(&rt);
    step(&mut rt, 1);
    drop(import);
    until_window(&mut rt, saved);
    settle(&mut rt);
    let line = said(&rt);
    assert!(line.contains("Couldn't save the change: no room"), "{line}");
    assert!(!line.contains("more not saved"), "{line}");

    // A step up that fails is listed too, and asking for it again takes it off.
    step(&mut rt, -1);
    until_window(&mut rt, |rt| said(rt).contains("1 more not saved"));
    catalog.execute_batch("DROP TRIGGER no_order").unwrap();
    step(&mut rt, -1);
    until_window(&mut rt, saved);
    settle(&mut rt);
    assert_eq!(order(&rt), [&ids[0], &ids[2], &ids[1]].map(Clone::clone));
    let line = said(&rt);
    assert!(line.contains("Couldn't save the change: no room"), "{line}");
    assert!(!line.contains("more not saved"), "{line}");

    drag(&rt);
    until_window(&mut rt, saved);
    settle(&mut rt);
    assert_eq!(order(&rt), [&ids[2], &ids[0], &ids[1]].map(Clone::clone));
    assert!(!said(&rt).contains("Couldn't save"));
}
