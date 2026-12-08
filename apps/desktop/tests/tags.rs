// These tests run the real libvips 8.18.3: `cargo test --features desktop,vips`.
#![cfg(feature = "vips")]

//! Tags, driven through the library the way the window drives it, against an in-process photo
//! API: the catalog keeps them, and a publish carries them to the server.

mod support;

use photo_prototype::{
    Event, Library, LibraryOptions, PhotoId,
    cloud::{CloudFailure, CloudState, CloudStep},
};
use support::{FakeApi, Route, TOKEN, flow::*, unavailable};

/// Waits until the catalog gives the photo exactly `tags`.
fn until_tagged(library: &Library, id: &PhotoId, tags: &[&str]) {
    loop {
        match library
            .recv_timeout(TIMEOUT)
            .expect("the tags never landed")
        {
            Event::MetadataUpdated { photo } if &photo.id == id && photo.tags == tags => return,
            _ => {}
        }
    }
}

fn tags_of(library: &Library, id: &PhotoId) -> Vec<String> {
    library
        .current_photos()
        .unwrap()
        .into_iter()
        .find(|photo| &photo.id == id)
        .expect("photo is in the catalog")
        .tags
}

#[test]
fn a_draft_keeps_its_tags_across_a_restart_and_its_publish_sends_them() {
    let api = FakeApi::start();
    let setup = setup(1);
    let library = open(&setup.root, &api);
    let (id, cloud_id) = drafts(&library, &setup).remove(0);

    library.add_tag(id.clone(), "  Street   photos ".into());
    until_tagged(&library, &id, &["Street photos"]);
    library.add_tag(id.clone(), "harbour".into());
    until_tagged(&library, &id, &["harbour", "Street photos"]);
    library.add_tag(id.clone(), "STREET PHOTOS".into());
    library.add_tag(id.clone(), " \n ".into());
    library.add_tag(id.clone(), "x".repeat(65));
    library.add_tag(id.clone(), "Film".into());
    until_tagged(&library, &id, &["Film", "harbour", "Street photos"]);
    assert_eq!(api.count(Route::SetTags), 0, "a draft's tags are only kept");
    drop(library);

    let library = open(&setup.root, &api);
    assert_eq!(
        tags_of(&library, &id),
        ["Film", "harbour", "Street photos"],
        "one tag per label in any spelling, and a blank or too long label is refused"
    );
    library.publish(vec![id.clone()]);
    let states = wait_for(&library, &id, is_public);
    assert_eq!(states.last(), Some(&published(&cloud_id)), "{states:?}");
    assert_eq!(api.tags_of(&cloud_id), ["Film", "harbour", "Street photos"]);
}

#[test]
fn a_tag_change_republishes_a_published_photo_so_the_gallery_lists_follow() {
    let api = FakeApi::start();
    let setup = setup(1);
    let library = open(&setup.root, &api);
    let (id, cloud_id) = drafts(&library, &setup).remove(0);
    library.publish(vec![id.clone()]);
    wait_for(&library, &id, is_public);

    library.add_tag(id.clone(), "Sea".into());
    let states = wait_for(&library, &id, is_public);
    assert!(
        matches!(states.first(), Some(CloudState::Publishing { .. })),
        "{states:?}"
    );
    assert_eq!(states.last(), Some(&published(&cloud_id)), "{states:?}");
    assert_eq!(api.tags_of(&cloud_id), ["Sea"]);

    library.remove_tag(id.clone(), "sea".into());
    let states = wait_for(&library, &id, is_public);
    assert_eq!(states.last(), Some(&published(&cloud_id)), "{states:?}");
    assert_eq!(api.tags_of(&cloud_id), Vec::<String>::new());
    assert!(tags_of(&library, &id).is_empty());
    assert_eq!(api.count(Route::Publish), 3);
}

#[test]
fn a_tag_sync_the_api_drops_fails_the_publish_and_a_retry_sends_the_tag() {
    let api = FakeApi::start();
    let setup = setup(1);
    let (id, cloud_id) = {
        let library = open(&setup.root, &api);
        drafts(&library, &setup).remove(0)
    };
    let library = connected(&setup.root, &api, TOKEN, quick_retry(2));
    library.add_tag(id.clone(), "Sea".into());
    until_tagged(&library, &id, &["Sea"]);
    api.fault(Route::SetTags, unavailable(), 2);

    library.publish(vec![id.clone()]);
    let states = wait_for(&library, &id, is_public);
    let CloudState::Failed { failure, step, .. } = states.last().unwrap() else {
        panic!("expected a failure, got {states:?}");
    };
    assert_eq!(*step, CloudStep::Publish);
    assert!(
        matches!(failure, CloudFailure::Unavailable { .. }),
        "{failure:?}"
    );
    assert_eq!(
        api.count(Route::Publish),
        0,
        "nothing published without its tags"
    );
    assert!(api.gallery().is_empty());

    library.publish(vec![id.clone()]);
    let states = wait_for(&library, &id, is_public);
    assert_eq!(states.last(), Some(&published(&cloud_id)), "{states:?}");
    assert_eq!(api.tags_of(&cloud_id), ["Sea"]);
    drop(library);
    let library = Library::open(LibraryOptions::new(&setup.root)).unwrap();
    assert_eq!(tags_of(&library, &id), ["Sea"]);
}
