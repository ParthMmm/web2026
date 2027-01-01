// These tests run the real libvips 8.18.3: `cargo test --features desktop,vips`.
#![cfg(feature = "vips")]

//! Albums, driven through the library the way the window drives it, against an in-process photo
//! API: the catalog keeps each album's photos in order, and a transfer lane sends the album to
//! the server with only the photos the server holds.

mod support;

use photo_prototype::{
    Event, Library, PhotoId,
    albums::{AlbumRecord, AlbumSync},
    cloud::CloudState,
};
use std::time::Instant;
use support::{Action, Album, FakeApi, Route, TOKEN, flow::*, unavailable};

/// Waits for the albums `done` accepts, and returns them.
fn until_albums(library: &Library, done: impl Fn(&[AlbumRecord]) -> bool) -> Vec<AlbumRecord> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match library.recv_timeout(remaining) {
            Ok(Event::AlbumsChanged { albums }) if done(&albums) => return albums,
            Ok(_) => {}
            Err(_) => panic!("the albums never settled"),
        }
    }
}

fn all_synced(albums: &[AlbumRecord]) -> bool {
    !albums.is_empty() && albums.iter().all(|album| album.sync == AlbumSync::Synced)
}

/// Waits until every album is synced and the server holds what `done` accepts.
fn until_server(library: &Library, api: &FakeApi, done: impl Fn(&[(u64, Album)]) -> bool) {
    until_albums(library, |albums| all_synced(albums) && done(&api.albums()));
}

/// Imports `count` photos and uploads those at `uploaded`. Returns every photo's ID, and each
/// uploaded photo's cloud ID by index.
fn some_drafts(
    library: &Library,
    setup: &Setup,
    uploaded: &[usize],
) -> (Vec<PhotoId>, Vec<Option<String>>) {
    let ids = import(library, &setup.sources);
    let chosen: Vec<PhotoId> = uploaded.iter().map(|index| ids[*index].clone()).collect();
    library.upload(chosen.clone());
    let states = wait_all(library, &chosen, is_settled);
    let mut cloud = vec![None; ids.len()];
    for (index, state) in uploaded.iter().zip(states) {
        let CloudState::Draft { cloud_id } = state else {
            panic!("expected a draft: {state:?}");
        };
        cloud[*index] = Some(cloud_id.as_str().to_owned());
    }
    (ids, cloud)
}

fn members(albums: &[AlbumRecord]) -> Vec<PhotoId> {
    albums[0].photos.clone()
}

#[test]
fn an_album_keeps_its_order_across_a_restart() {
    let api = FakeApi::start();
    let setup = setup(3);
    let library = open(&setup.root, &api);
    let ids = import(&library, &setup.sources);
    let [a, b, c] = [&ids[0], &ids[1], &ids[2]].map(Clone::clone);

    library.create_album("  Coast   walks ".into(), vec![a.clone()]);
    let albums = until_albums(&library, |albums| albums.len() == 1);
    let album = albums[0].id;
    assert_eq!(albums[0].title, "Coast walks");
    library.add_to_album(album, vec![b.clone(), a.clone(), c.clone()]);
    let want = [a.clone(), b.clone(), c.clone()];
    until_albums(&library, |albums| members(albums) == want);

    library.move_in_album(album, c.clone(), -2);
    let want = [c.clone(), a.clone(), b.clone()];
    until_albums(&library, |albums| members(albums) == want);
    // Edits run in order, so these land before the last move the test waits for.
    library.create_album("COAST WALKS".into(), Vec::new());
    library.create_album(" \n ".into(), vec![a.clone()]);
    library.create_album("x".repeat(101), vec![a.clone()]);
    library.move_in_album(album, c.clone(), -1);
    library.move_in_album_to(album, a.clone(), 9);
    let want = [c.clone(), b.clone(), a.clone()];
    until_albums(&library, |albums| members(albums) == want);
    drop(library);

    let library = open(&setup.root, &api);
    let albums = library.albums();
    assert_eq!(albums.len(), 1, "one album per title, and none untitled");
    assert_eq!(albums[0].title, "Coast walks");
    assert_eq!(albums[0].photos, [c, b, a], "the order holds");
}

#[test]
fn only_photos_the_server_holds_reach_its_album_and_an_upload_that_finishes_joins_it() {
    let api = FakeApi::start();
    let setup = setup(3);
    let library = open(&setup.root, &api);
    let (ids, cloud) = some_drafts(&library, &setup, &[0, 2]);
    let (begins, puts, publishes) = (
        api.count(Route::Begin),
        api.puts(),
        api.count(Route::Publish),
    );

    library.create_album(
        "Coast".into(),
        vec![ids[2].clone(), ids[1].clone(), ids[0].clone()],
    );
    let known = [cloud[2].clone().unwrap(), cloud[0].clone().unwrap()];
    until_server(&library, &api, |albums| {
        albums.len() == 1 && albums[0].1.photos == known
    });
    assert_eq!(api.albums()[0].1.title, "Coast");

    library.upload(vec![ids[1].clone()]);
    let states = wait_for(&library, &ids[1], is_settled);
    let Some(CloudState::Draft { cloud_id }) = states.last() else {
        panic!("expected a draft: {states:?}");
    };
    let all = [
        cloud[2].clone().unwrap(),
        cloud_id.as_str().to_owned(),
        cloud[0].clone().unwrap(),
    ];
    until_server(&library, &api, |albums| albums[0].1.photos == all);
    assert_eq!(
        (begins + 1, api.count(Route::Publish)),
        (api.count(Route::Begin), publishes),
        "the album sent no upload but the one asked for, and no publish"
    );
    assert!(api.puts() > puts, "the third photo's upload ran");
}

#[test]
fn an_album_change_never_uploads_or_publishes_a_photo() {
    let api = FakeApi::start();
    let setup = setup(3);
    let library = open(&setup.root, &api);
    let (ids, cloud) = some_drafts(&library, &setup, &[0, 1, 2]);
    library.publish(vec![ids[0].clone()]);
    wait_for(&library, &ids[0], is_public);
    let before: Vec<usize> = [
        Route::Begin,
        Route::Publish,
        Route::Unpublish,
        Route::Finalize,
    ]
    .into_iter()
    .map(|route| api.count(route))
    .collect();
    let puts = api.puts();

    library.create_album("Walks".into(), ids.clone());
    let album = until_albums(&library, |albums| albums.len() == 1)[0].id;
    library.move_in_album(album, ids[2].clone(), -2);
    library.remove_from_album(album, vec![ids[1].clone()]);
    library.rename_album(album, "Long walks".into());
    let want = [cloud[2].clone().unwrap(), cloud[0].clone().unwrap()];
    until_server(&library, &api, |albums| {
        albums.len() == 1 && albums[0].1.title == "Long walks" && albums[0].1.photos == want
    });

    let after: Vec<usize> = [
        Route::Begin,
        Route::Publish,
        Route::Unpublish,
        Route::Finalize,
    ]
    .into_iter()
    .map(|route| api.count(route))
    .collect();
    assert_eq!(after, before, "no begin, finalize, publish or unpublish");
    assert_eq!(api.puts(), puts, "no object sent");
    assert!(Route::ALBUM.iter().any(|route| api.count(*route) > 0));
}

#[test]
fn a_dropped_album_call_is_tried_again_and_the_album_syncs() {
    let api = FakeApi::start();
    let setup = setup(2);
    let library = connected(&setup.root, &api, TOKEN, quick_retry(5));
    let (ids, cloud) = some_drafts(&library, &setup, &[0, 1]);
    api.fault(Route::AddAlbumPhoto, unavailable(), 2);
    api.fault(Route::OrderAlbum, unavailable(), 1);

    library.create_album("Coast".into(), vec![ids[1].clone(), ids[0].clone()]);
    let want = [cloud[1].clone().unwrap(), cloud[0].clone().unwrap()];
    until_server(&library, &api, |albums| {
        albums.len() == 1 && albums[0].1.photos == want
    });
    assert!(
        api.count(Route::AddAlbumPhoto) >= 4,
        "two dropped, two sent"
    );
}

#[test]
fn an_album_that_keeps_failing_says_why_and_retry_sends_it() {
    let api = FakeApi::start();
    let setup = setup(1);
    let library = connected(&setup.root, &api, TOKEN, quick_retry(2));
    let (ids, cloud) = some_drafts(&library, &setup, &[0]);
    api.fault(Route::CreateAlbum, unavailable(), 2);

    library.create_album("Coast".into(), ids.clone());
    let albums = until_albums(&library, |albums| albums[0].sync.is_failed());
    let AlbumSync::Failed { reason } = &albums[0].sync else {
        unreachable!();
    };
    assert!(reason.contains("didn't answer"), "{reason}");

    library.retry_albums();
    let want = [cloud[0].clone().unwrap()];
    until_server(&library, &api, |albums| albums[0].1.photos == want);
}

#[test]
fn deleting_an_album_removes_it_from_the_server_and_a_server_delete_makes_it_again() {
    let api = FakeApi::start();
    let setup = setup(1);
    let library = open(&setup.root, &api);
    let (ids, cloud) = some_drafts(&library, &setup, &[0]);
    library.create_album("Coast".into(), ids.clone());
    let album = until_albums(&library, all_synced)[0].id;
    let want = [cloud[0].clone().unwrap()];
    assert_eq!(api.albums()[0].1.photos, want);

    // Another client deleted it: the next change makes it again, with every photo.
    api.delete_album_directly(api.albums()[0].0);
    library.rename_album(album, "Shore".into());
    until_server(&library, &api, |albums| {
        albums.len() == 1 && albums[0].1.title == "Shore" && albums[0].1.photos == want
    });

    library.delete_album(album);
    until_albums(&library, |albums| {
        albums.is_empty() && api.albums().is_empty()
    });
    assert_eq!(api.count(Route::DeleteAlbum), 1);
    drop(library);
    let library = open(&setup.root, &api);
    assert!(library.albums().is_empty());
}

#[test]
fn a_title_another_server_album_has_fails_with_a_reason_a_person_can_act_on() {
    let api = FakeApi::start();
    let setup = setup(1);
    let library = open(&setup.root, &api);
    library.create_album("Coast".into(), Vec::new());
    let album = until_albums(&library, all_synced)[0].id;
    // Another client made an album the library doesn't know.
    api.create_album_directly("Sea");

    library.rename_album(album, "SEA".into());
    let albums = until_albums(&library, |albums| albums[0].sync.is_failed());
    let AlbumSync::Failed { reason } = &albums[0].sync else {
        unreachable!();
    };
    assert!(reason.contains("Rename one of them"), "{reason}");
    assert_eq!(
        albums[0].title, "SEA",
        "the library keeps the owner's title"
    );
}

#[test]
fn a_quit_before_a_batch_ends_still_puts_its_finished_photo_in_the_server_album() {
    let api = FakeApi::start();
    let setup = setup(2);
    let library = open(&setup.root, &api);
    let ids = import(&library, &setup.sources);
    library.create_album("Coast".into(), vec![ids[0].clone()]);
    until_server(&library, &api, |albums| albums[0].1.photos.is_empty());

    api.fault(Route::Finalize, Action::Hold, 2);
    library.upload(ids.clone());
    until_held(&api);
    // A quit that waits starts no other lane work, so the album is not sent before it.
    library.only_edits(true);
    api.release();
    let states = wait_for(&library, &ids[0], is_settled);
    let Some(CloudState::Draft { cloud_id }) = states.last() else {
        panic!("expected a draft: {states:?}");
    };
    drop(library);
    assert!(api.albums()[0].1.photos.is_empty(), "not sent yet");

    let library = open(&setup.root, &api);
    let want = [cloud_id.as_str().to_owned()];
    until_server(&library, &api, |albums| albums[0].1.photos == want);
}

#[test]
fn an_upload_the_catalog_cannot_record_is_asked_again_until_its_album_lists_it() {
    let api = FakeApi::start();
    let setup = setup(1);
    let library = open(&setup.root, &api);
    let ids = import(&library, &setup.sources);
    library.create_album("Coast".into(), ids.clone());
    until_server(&library, &api, |albums| albums[0].1.photos.is_empty());

    let catalog = rusqlite::Connection::open(setup.root.join("catalog.sqlite")).unwrap();
    catalog
        .execute_batch(
            "CREATE TRIGGER no_draft BEFORE UPDATE ON uploads WHEN NEW.state LIKE '%Draft%'
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .unwrap();
    library.upload(ids.clone());
    let deadline = Instant::now() + TIMEOUT;
    while api.count(Route::Begin) < 3 {
        match library.recv_timeout(std::time::Duration::from_millis(20)) {
            Ok(Event::CloudChanged { state, .. }) => {
                assert!(!is_settled(&state), "shown before it was kept: {state:?}");
            }
            _ => assert!(Instant::now() < deadline, "never asked again"),
        }
    }

    catalog.execute_batch("DROP TRIGGER no_draft").unwrap();
    // The album may sync on another lane before the Draft is reported, so watch for both.
    let (mut listed, mut synced) = (None, false);
    while listed.is_none() || !synced || api.albums()[0].1.photos != Vec::from_iter(listed.clone())
    {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match library.recv_timeout(remaining) {
            Ok(Event::CloudChanged {
                state: CloudState::Draft { cloud_id },
                ..
            }) => listed = Some(cloud_id.as_str().to_owned()),
            Ok(Event::AlbumsChanged { albums }) => synced = all_synced(&albums),
            Ok(_) => {}
            Err(_) => panic!("never listed: draft {listed:?}, synced {synced}"),
        }
    }
}
