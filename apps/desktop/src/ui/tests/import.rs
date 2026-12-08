//! Photos arriving from an import. One drain takes a batch of events; the grid is put in order
//! and filtered once at the end of the batch, not once per photo, and every event in the batch
//! finds the photos that arrived before it.

use super::{press, scene, window};
use crate::{
    Event, ImportOutcome, PhotoRecord,
    cloud::{CloudId, CloudState},
};
use std::{path::PathBuf, time::Duration};

fn imported(record: PhotoRecord) -> Event {
    Event::Imported {
        source: PathBuf::from(&record.source),
        outcome: ImportOutcome::Relinked(record),
        processed: 1,
        total: 1,
        elapsed: Duration::ZERO,
    }
}

#[test]
fn a_batch_of_imports_lands_in_path_order() {
    let mut rt = window(|gallery| {
        gallery.photos.clear();
        gallery.selection.clear();
        gallery.previews.current = None;
    });
    let mut records: Vec<PhotoRecord> = crate::ui::demo::photos()
        .into_iter()
        .map(|photo| photo.record)
        .collect();
    let mut want: Vec<_> = records.iter().map(|r| r.source.clone()).collect();
    want.sort();
    // The library finishes photos in any order.
    records.reverse();
    rt.update_if(|gallery, tx| {
        gallery.apply_all(records.into_iter().map(imported).collect(), tx);
        true
    });
    let got: Vec<_> = rt
        .state
        .photos
        .iter()
        .map(|p| p.record.source.clone())
        .collect();
    assert_eq!(got, want, "the grid keeps path order");
    assert_eq!(
        rt.state.focus(),
        Some(&rt.state.photos[0].record.id),
        "the first photo in path order is selected"
    );
}

#[test]
fn cloud_changes_between_imports_find_their_photos_and_the_grid_settles_in_order() {
    let mut rt = window(|gallery| {
        gallery.photos.clear();
        gallery.selection.clear();
        gallery.previews.current = None;
    });
    let mut records: Vec<PhotoRecord> = crate::ui::demo::photos()
        .into_iter()
        .map(|photo| photo.record)
        .collect();
    let mut want: Vec<_> = records.iter().map(|r| r.source.clone()).collect();
    want.sort();
    // The library finishes photos in any order, and a photo can change cloud state in the
    // same drain that brought it.
    records.reverse();
    let queued = records[0].id.clone();
    let mut events = Vec::new();
    for record in records {
        let id = record.id.clone();
        events.push(imported(record));
        events.push(Event::CloudChanged {
            id,
            state: CloudState::Queued,
        });
    }
    rt.update_if(|gallery, tx| {
        gallery.apply_all(events, tx);
        true
    });
    let got: Vec<_> = rt
        .state
        .photos
        .iter()
        .map(|p| p.record.source.clone())
        .collect();
    assert_eq!(got, want, "the grid keeps path order");
    assert!(
        rt.state
            .photos
            .iter()
            .all(|photo| photo.record.cloud == CloudState::Queued),
        "each cloud change found the photo that arrived before it"
    );
    assert_ne!(rt.state.photos[0].record.id, queued);
    assert_eq!(
        rt.state.focus(),
        Some(&rt.state.photos[0].record.id),
        "the first photo in path order is selected, not the first to arrive"
    );
}

#[test]
fn a_photo_imported_again_replaces_itself_in_place() {
    let mut rt = window(|_| {});
    let count = rt.state.photos.len();
    let mut record = rt.state.photos[5].record.clone();
    record.width += 1;
    rt.update_if(|gallery, tx| {
        gallery.apply_all(vec![imported(record.clone())], tx);
        true
    });
    assert_eq!(rt.state.photos.len(), count);
    assert_eq!(rt.state.photos[5].record.width, record.width);
}

#[test]
fn a_drain_that_publishes_and_removes_drafts_settles_what_drafts_shows() {
    let mut rt = window(|s| {
        scene("upload-draft")(s);
        s.set_status("");
    });
    press(&mut rt, "drafts");
    assert_eq!(rt.state.shown_len(), 6);
    let focus = rt
        .state
        .focus()
        .cloned()
        .expect("Drafts selects its first photo");
    let removed = rt.state.shown(1).unwrap().record.id.clone();
    rt.update_if(|gallery, tx| {
        gallery.apply_all(
            vec![
                Event::CloudChanged {
                    id: focus.clone(),
                    state: CloudState::Published {
                        cloud_id: CloudId::from_hex("ab"),
                    },
                },
                Event::Removed {
                    id: removed.clone(),
                },
            ],
            tx,
        );
        true
    });
    assert_eq!(
        rt.state.shown_len(),
        4,
        "Drafts drops the published and the removed photo"
    );
    let shown: Vec<_> = rt
        .state
        .shown_photos()
        .map(|photo| photo.record.id.clone())
        .collect();
    assert!(!shown.contains(&focus) && !shown.contains(&removed));
    assert_eq!(
        rt.state.focus(),
        shown.first(),
        "the focus leaves the published photo for the first draft"
    );
}
