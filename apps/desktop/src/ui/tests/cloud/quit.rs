//! Saves the catalog hasn't answered yet: a quit waits for them, and one that fails is shown and
//! can be saved again.

use super::{
    super::{press, settle, text_in},
    Setup, WAIT_STEP, flow, local,
};
use crate::{Event, albums::AlbumSync, ui::gallery::Gallery};
use rune::{QuitReason, QuitResponse, Runtime};
use std::time::Instant;

/// The titles the catalog in `setup` holds, read as the next start would.
fn stored_titles(setup: &Setup) -> Vec<String> {
    let catalog = rusqlite::Connection::open(setup.root.join("catalog.sqlite")).unwrap();
    let mut titles = catalog
        .prepare("SELECT title FROM photos WHERE title IS NOT NULL")
        .unwrap();
    let rows = titles.query_map([], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

/// Runs frames until `done`, or fails with what the status bar says.
fn until_window(rt: &mut Runtime<Gallery>, done: impl Fn(&Runtime<Gallery>) -> bool) {
    let deadline = Instant::now() + flow::TIMEOUT;
    while !done(rt) {
        assert!(Instant::now() < deadline, "{}", text_in(rt, "status"));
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
    text_in(rt, "status").contains("Couldn't save the change to")
}

#[test]
fn quitting_keeps_a_title_saved_while_a_photo_imports() {
    for reason in [QuitReason::User, QuitReason::SessionEnd] {
        let (mut rt, _api, setup) = local(1);
        let large = setup.root.join("large.jpg");
        image::RgbImage::from_fn(5000, 4000, |x, y| image::Rgb([x as u8, y as u8, 90]))
            .save(&large)
            .unwrap();
        let library = rt.state.backend.library().unwrap();
        library.import(vec![large]);
        while !matches!(
            library.recv_timeout(flow::TIMEOUT).unwrap(),
            Event::ImportProgress { .. }
        ) {}
        save_title(&mut rt, "Low tide");
        rt.request_quit(reason);
        if reason == QuitReason::User {
            until_window(&mut rt, quits);
        }
        assert!(quits(&rt));
        // The process ends here.
        assert_eq!(stored_titles(&setup), ["Low tide"], "{reason:?}");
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
    assert!(text_in(&rt, "status").contains("before quitting"));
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
    let [large, next] = ["large.jpg", "next.jpg"].map(|name| setup.root.join(name));
    image::RgbImage::from_fn(5000, 4000, |x, y| image::Rgb([x as u8, y as u8, 90]))
        .save(&large)
        .unwrap();
    flow::photo(&next, 9);

    let library = rt.state.backend.library().unwrap();
    library.import(vec![large]);
    while !matches!(
        library.recv_timeout(flow::TIMEOUT).unwrap(),
        Event::ImportProgress { .. }
    ) {}
    library.import(vec![next]);
    library.retry_albums();
    library.add_tag(id.clone(), "Harbour".into());
    save_title(&mut rt, "Low tide");
    assert_eq!(rt.request_quit(QuitReason::User), QuitResponse::Defer);

    // The window reads nothing here, so it can't know yet that the save failed.
    until_tagged(&setup, "Harbour");
    rt.state
        .backend
        .library()
        .unwrap()
        .add_tag(id, "Night".into());
    until_tagged(&setup, "Night");
    let photos = "SELECT COUNT(*) FROM photos";
    let failed = "SELECT COUNT(*) FROM albums WHERE sync LIKE '%Failed%'";
    assert_eq!(stored::<i64>(&setup, photos), 2, "the next import ran");
    assert_eq!(stored::<i64>(&setup, failed), 1, "the album was retried");

    until_window(&mut rt, says_not_saved);
    assert!(!quits(&rt));
    until_window(&mut rt, |_| {
        stored::<i64>(&setup, photos) == 3 && stored::<i64>(&setup, failed) == 0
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
    assert!(says_not_saved(&rt), "{}", text_in(&rt, "status"));

    rusqlite::Connection::open(setup.root.join("catalog.sqlite"))
        .unwrap()
        .execute_batch("DROP TRIGGER no_title")
        .unwrap();
    press(&mut rt, "save-words");
    until_window(&mut rt, |rt| !says_not_saved(rt));
    assert_eq!(stored_titles(&setup), ["Low tide"]);
}
