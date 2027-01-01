//! Made-up photos for headless renders and the goldens, and the scenes `--scene` names. A
//! headless run never opens the library on disk, so a render never shows anyone's photos.
//! Every state the window can show has a scene: full, empty, opening, failed, importing,
//! long names, each end of the zoom, the panels hidden, each upload and publish state, several
//! photos selected, a photo's words unsaved, saving, saved, failed and too long, the Drafts and
//! Published destinations, tags and a tag's photos, albums in
//! each sync state and an album's photos in its order and mid-drag, a preview that failed in
//! the inspector and the viewer, a Photos import note, a cancelled
//! upload, and the pause after the photo API refused the owner token.
//! Demo uploads and publishes are made up too: the demo library makes no calls.

use super::{
    format,
    gallery::{
        AlbumName, Destination, Gallery, Overlay, TagInput, TagName, Thumbnail, UnsavedEdit,
        UploadRun, WordsEdit,
    },
    service::{Backend, Shown},
};
use crate::{
    Edit, NewWords, PhotoEdit, PhotoId,
    albums::{AlbumRecord, AlbumSync},
    api::Connection,
    cloud::{CloudFailure, CloudId, CloudState, CloudStep, ObjectKind},
};
use rune::TextEdit;
use std::path::PathBuf;

mod photos;
pub(in crate::ui) use photos::{decode, failures, photos, preview_path};

/// A scene: its name for `--scene`, and what it does to the demo gallery.
pub(super) type Scene = (&'static str, fn(&mut Gallery));

pub(super) static SCENES: &[Scene] = &[
    ("grid", |_| {}),
    ("opening", |s| {
        clear(s);
        s.backend = Backend::Demo(Shown::Opening);
    }),
    ("unavailable", |s| {
        clear(s);
        let message = "Permission denied (os error 13) at ~/Library/Application Support/dev.parth.photo-prototype/library";
        s.set_status(format!("Couldn't open the library: {message}"));
        s.backend = Backend::Demo(Shown::Unavailable(message));
    }),
    ("empty", clear),
    ("scanning", |s| {
        clear(s);
        s.imports.apply(&crate::Event::ImportProgress {
            processed: 0,
            total: 0,
        });
        s.set_status("Importing…");
    }),
    ("importing", |s| {
        s.imports.apply(&crate::Event::ImportProgress {
            processed: 9,
            total: 40,
        });
        s.set_status("Importing…");
        for photo in s.photos.iter_mut().skip(18) {
            photo.thumbnail = Thumbnail::Pending;
        }
    }),
    ("attention", |s| {
        s.failures = failures();
        s.photos[2].record.source_missing = true;
        s.photos[4].thumbnail = Thumbnail::Failed;
        s.photos[5].thumbnail = Thumbnail::Pending;
        select(s, 2);
    }),
    ("viewer", |s| {
        select(s, 3);
        s.overlay = Overlay::Viewer;
    }),
    ("viewer-loading", |s| {
        select(s, 3);
        if let Some(preview) = &mut s.previews.current {
            preview.image = None;
        }
        s.overlay = Overlay::Viewer;
    }),
    ("viewer-failed", |s| {
        select(s, 3);
        failed_preview(s);
        s.overlay = Overlay::Viewer;
    }),
    ("preview-failed", |s| {
        select(s, 3);
        failed_preview(s);
    }),
    ("photos-note", |s| {
        let summary = crate::ImportSummary {
            added: 3,
            ..Default::default()
        };
        s.set_status(format!(
            "{} · {}",
            format::import_summary(&summary),
            format::photos_not_loaded(2, "the photo is in iCloud and not downloaded")
        ));
    }),
    ("failures", |s| {
        s.failures = failures();
        s.overlay = Overlay::Failures;
    }),
    ("long", |s| {
        let record = &mut s.photos[1].record;
        record.source = PathBuf::from(
            "/Users/demo/Pictures/Exports/2026/October/A weekend walking the coast from Porto down to Aveiro, mostly in the rain/DSCF4521 - the harbour wall at low tide, second attempt with the 23mm.JPG",
        );
        record.metadata.lens =
            Some("XF23mmF1.4 R LM WR with a very long adapter name for testing".into());
        record.source_count = 12;
        s.failures = failures();
        select(s, 1);
    }),
    ("performance", |s| s.toggle_performance()),
    ("zoomed-in", |s| s.set_zoom(f32::MAX)),
    ("zoomed-out", |s| s.set_zoom(0.0)),
    ("panels-hidden", |s| {
        s.toggle_sidebar();
        s.toggle_inspector();
    }),
    ("uploading", |s| {
        uploads_in_flight(s);
        select(s, 1);
    }),
    ("upload-waiting", |s| {
        uploads_in_flight(s);
        select(s, 2);
    }),
    ("uploads-selected", |s| {
        uploads_in_flight(s);
        // An uploading photo, a queued one, and a draft: Cancel stops the first two.
        select(s, 1);
        add_to_selection(s, &[2, 4]);
    }),
    ("upload-cancelled", |s| {
        uploads_in_flight(s);
        set_cloud(s, 1, |_| CloudState::Local);
        s.cloud.uploads = Some(UploadRun {
            total: 6,
            drafts: 3,
            failed: 1,
        });
        s.set_status(format::cancelled(1, &s.photos[1].record.file_name()));
        select(s, 1);
    }),
    ("token-refused", |s| {
        uploads_in_flight(s);
        set_cloud(s, 5, |cloud_id| CloudState::Failed {
            cloud_id: Some(cloud_id),
            failure: CloudFailure::Unauthorized,
            step: CloudStep::Upload,
        });
        s.cloud_paused();
        select(s, 5);
    }),
    ("upload-draft", |s| {
        for index in 0..6 {
            set_cloud(s, index, |cloud_id| CloudState::Draft { cloud_id });
        }
        s.set_status(format::upload_summary(&UploadRun {
            total: 6,
            drafts: 6,
            failed: 0,
        }));
        select(s, 0);
    }),
    ("upload-failed", |s| {
        uploads_finished(s);
        select(s, 5);
    }),
    ("upload-failures", |s| {
        uploads_finished(s);
        s.overlay = Overlay::CloudFailures;
    }),
    ("not-connected", |s| {
        s.cloud.connection = Connection::NotConnected {
            reason: "Set PHOTO_API_URL to the photo API's address".into(),
        };
    }),
    ("published", |s| {
        in_the_gallery(s);
        select(s, 1);
        s.open_destination(Destination::Published);
    }),
    ("drafts", |s| {
        in_the_gallery(s);
        select(s, 0);
        s.open_destination(Destination::Drafts);
    }),
    ("multi-select", |s| {
        in_the_gallery(s);
        // A published photo, a draft, and two photos only in the library.
        select(s, 1);
        add_to_selection(s, &[2, 9, 10]);
    }),
    ("publishing", |s| {
        in_the_gallery(s);
        set_cloud(s, 0, |cloud_id| CloudState::Publishing { cloud_id });
        set_cloud(s, 3, |cloud_id| CloudState::Unpublishing { cloud_id });
        select(s, 0);
    }),
    ("unpublishing", |s| {
        in_the_gallery(s);
        set_cloud(s, 3, |cloud_id| CloudState::Unpublishing { cloud_id });
        select(s, 3);
    }),
    ("publish-failed", |s| {
        publishes_failed(s);
        select(s, 2);
    }),
    ("unpublish-failed", |s| {
        publishes_failed(s);
        select(s, 4);
    }),
    ("cloud-problems", |s| {
        publishes_failed(s);
        set_cloud(s, 5, unavailable);
        s.overlay = Overlay::CloudFailures;
    }),
    ("description-edit", |s| {
        in_the_gallery(s);
        select(s, 0);
        editing(
            s,
            0,
            "A tram climbs past the cathedral in the last light, its windows lit gold.",
        );
    }),
    ("description-long", |s| {
        in_the_gallery(s);
        select(s, 1);
        let long = "Low sun on the tram lines in Alfama, with the river beyond the roofs and a cat asleep on a step. ".repeat(4);
        editing(s, 1, &long);
    }),
    ("words-edit", |s| {
        in_the_gallery(s);
        select(s, 1);
        editing_words(s, 1, TITLE, CAPTION);
    }),
    ("words-saving", |s| {
        worded(s);
        set_cloud(s, 1, |cloud_id| CloudState::Publishing { cloud_id });
        select(s, 1);
    }),
    ("words-saved", |s| {
        worded(s);
        select(s, 1);
    }),
    ("words-failed", |s| {
        worded(s);
        set_cloud(s, 1, |cloud_id| {
            unavailable_at(CloudStep::Publish, cloud_id)
        });
        select(s, 1);
    }),
    ("words-not-saved", |s| {
        in_the_gallery(s);
        select(s, 1);
        editing_words(s, 1, TITLE, CAPTION);
        let name = s.photos[1].record.file_name();
        s.unsaved.push(UnsavedEdit {
            edit: Edit::Photo(
                s.photos[1].record.id.clone(),
                PhotoEdit::Words(NewWords::default()),
            ),
            words: format::not_saved(Some(&name), "database or disk is full"),
        });
    }),
    ("quit-saving", |s| {
        s.imports.apply(&crate::Event::ImportProgress {
            processed: 9,
            total: 40,
        });
        s.quitting = true;
    }),
    ("title-long", |s| {
        in_the_gallery(s);
        select(s, 1);
        let long = "Low sun on the tram lines in Alfama, with the river beyond the roofs and a cat on a step";
        editing_words(s, 1, &format!("{long} — {long}"), "");
    }),
    ("caption-long", |s| {
        in_the_gallery(s);
        select(s, 1);
        let paragraph = "We waited an hour for the 28 to climb past the cathedral. The light went gold, then copper, and the tram came with every window lit.\n\n";
        editing_words(s, 1, TITLE, &paragraph.repeat(8));
    }),
    ("tags", |s| {
        tagged(s);
        select(s, 1);
    }),
    ("tag-filter", |s| {
        tagged(s);
        select(s, 1);
        s.open_destination(Destination::Tag(TagName::new("Trams")));
    }),
    ("tag-filter-empty", |s| {
        tagged(s);
        select(s, 1);
        s.open_destination(Destination::Tag(TagName::new("Night")));
    }),
    ("tag-typing", |s| {
        tagged(s);
        select(s, 3);
        typing_tag(s, 3, "Boats");
    }),
    ("tag-too-long", |s| {
        tagged(s);
        select(s, 3);
        typing_tag(s, 3, &"Harbour walls at low tide ".repeat(3));
    }),
    ("albums", |s| {
        with_albums(s);
        select(s, 1);
    }),
    ("album-view", |s| {
        with_albums(s);
        select(s, 3);
        let coast = AlbumName::from(&s.albums.records[0]);
        s.open_destination(Destination::Album(coast));
    }),
    ("album-dragging", |s| {
        with_albums(s);
        select(s, 3);
        let coast = AlbumName::from(&s.albums.records[0]);
        s.open_destination(Destination::Album(coast));
        let dragged = s.albums.records[0].photos[1].clone();
        s.albums.dragging = Some((dragged, 150.0, 24.0));
    }),
    ("album-typing", |s| {
        with_albums(s);
        select(s, 5);
        add_to_selection(s, &[6]);
        s.albums.new_title = TextEdit::new("Night walks");
    }),
];

/// The focused photo's large rendition could not be made.
fn failed_preview(s: &mut Gallery) {
    if let Some(preview) = &mut s.previews.current {
        preview.image = None;
        preview.error = Some("vips: unable to load the original: unexpected end of file".into());
    }
}

/// Four albums, one in each sync state. Coast keeps its photos out of grid order.
fn with_albums(s: &mut Gallery) {
    in_the_gallery(s);
    let album = |id: i64, title: &str, photos: &[usize], sync: AlbumSync| AlbumRecord {
        id,
        title: title.into(),
        photos: photos
            .iter()
            .map(|index| s.photos[*index].record.id.clone())
            .collect(),
        sync,
    };
    s.albums.records = vec![
        album(1, "Coast", &[8, 3, 0], AlbumSync::Synced),
        album(2, "Lisbon trams", &[1, 2], AlbumSync::Syncing),
        album(
            3,
            "Night",
            &[4],
            AlbumSync::Failed {
                reason:
                    "Another album on the photo API has this title. Rename one of them, then retry."
                        .into(),
            },
        ),
        album(4, "Portfolio", &[], AlbumSync::Waiting),
    ];
}

/// The gallery with tags on some photos: the published tram photo carries two.
fn tagged(s: &mut Gallery) {
    in_the_gallery(s);
    for (index, tags) in [
        (0, &["Lisbon", "Trams"][..]),
        (1, &["Lisbon", "Trams"]),
        (2, &["Lisbon"]),
        (3, &["Coast"]),
        (8, &["Coast"]),
    ] {
        s.photos[index].record.tags = tags.iter().map(|tag| (*tag).to_owned()).collect();
    }
}

/// The inspector's tag field for photo `index`, holding `text` not yet added.
fn typing_tag(s: &mut Gallery, index: usize, text: &str) {
    s.tag_input = TagInput {
        id: Some(s.photos[index].record.id.clone()),
        edit: TextEdit::new(text),
    };
}

/// Drafts and two published photos, each with words a visitor's screen reader says.
fn in_the_gallery(s: &mut Gallery) {
    for index in 0..8 {
        set_cloud(s, index, |cloud_id| CloudState::Draft { cloud_id });
    }
    for index in [1, 3] {
        set_cloud(s, index, |cloud_id| CloudState::Published { cloud_id });
    }
    s.photos[1].record.description = Some("Low sun on the tram lines in Alfama".into());
    s.photos[3].record.description = Some("A fisherman's boat pulled up on the shingle".into());
}

/// A publish that stopped and can be retried, an unpublish that stopped while the server was
/// still removing the photo, and a publish the server refused because it holds an unfinished
/// upload.
fn publishes_failed(s: &mut Gallery) {
    in_the_gallery(s);
    set_cloud(s, 2, |cloud_id| {
        unavailable_at(CloudStep::Publish, cloud_id)
    });
    set_cloud(s, 4, |cloud_id| {
        unavailable_at(CloudStep::Unpublish, cloud_id)
    });
    set_cloud(s, 6, |cloud_id| CloudState::Failed {
        cloud_id: Some(cloud_id),
        failure: CloudFailure::NotDraft,
        step: CloudStep::Publish,
    });
}

/// The title and caption the word scenes give the published photo 1.
const TITLE: &str = "Tram 28 at golden hour";
const CAPTION: &str =
    "The last climb of the evening past Sé cathedral.\n\nShot from the steps on Rua Augusto Rosa.";

/// The published photo 1 with a title and caption kept, as after a save.
fn worded(s: &mut Gallery) {
    in_the_gallery(s);
    let record = &mut s.photos[1].record;
    record.title = Some(TITLE.into());
    record.caption = Some(CAPTION.into());
}

/// The inspector's description field for photo `index`, holding `text` not yet saved.
fn editing(s: &mut Gallery, index: usize, text: &str) {
    s.words = WordsEdit {
        description: TextEdit::new(text),
        ..WordsEdit::of(&s.photos[index].record)
    };
}

/// The inspector's title and caption fields for photo `index`, holding words not yet saved.
fn editing_words(s: &mut Gallery, index: usize, title: &str, caption: &str) {
    s.words = WordsEdit {
        title: TextEdit::new(title),
        caption: TextEdit::new(caption),
        ..WordsEdit::of(&s.photos[index].record)
    };
}

/// What the demo library says about its connection: made up, and never called.
pub(super) fn connection() -> Connection {
    Connection::Connected {
        address: "https://photos.example.dev".into(),
    }
}

/// Three drafts, one photo halfway, two waiting, and one that stopped.
fn uploads_in_flight(s: &mut Gallery) {
    for index in [0, 4, 6] {
        set_cloud(s, index, |cloud_id| CloudState::Draft { cloud_id });
    }
    set_cloud(s, 1, |cloud_id| CloudState::Uploading {
        cloud_id,
        missing: vec![ObjectKind::W1200, ObjectKind::W2400],
    });
    set_cloud(s, 2, |_| CloudState::Queued);
    set_cloud(s, 3, |_| CloudState::Queued);
    set_cloud(s, 5, unavailable);
    s.cloud.uploads = Some(UploadRun {
        total: 7,
        drafts: 3,
        failed: 1,
    });
}

/// A finished run: drafts, one failure a retry can help, and one it can't.
fn uploads_finished(s: &mut Gallery) {
    for index in [0, 1, 2, 3, 4, 6] {
        set_cloud(s, index, |cloud_id| CloudState::Draft { cloud_id });
    }
    set_cloud(s, 5, unavailable);
    set_cloud(s, 7, |cloud_id| CloudState::Failed {
        cloud_id: Some(cloud_id),
        failure: CloudFailure::Rejected {
            message: "w1200 carries metadata".into(),
        },
        step: CloudStep::Upload,
    });
    s.set_status(format::upload_summary(&UploadRun {
        total: 8,
        drafts: 6,
        failed: 2,
    }));
}

fn unavailable(cloud_id: CloudId) -> CloudState {
    unavailable_at(CloudStep::Upload, cloud_id)
}

/// `step` stopped after the API didn't answer five times.
fn unavailable_at(step: CloudStep, cloud_id: CloudId) -> CloudState {
    CloudState::Failed {
        cloud_id: Some(cloud_id),
        failure: CloudFailure::Unavailable {
            message: "HTTP 503, 5 tries".into(),
        },
        step,
    }
}

/// Gives photo `index` a cloud state, with a made-up cloud identity.
fn set_cloud(s: &mut Gallery, index: usize, state: fn(CloudId) -> CloudState) {
    let record = &mut s.photos[index].record;
    record.cloud = state(CloudId::from_hex(record.id.as_str()));
}

fn clear(s: &mut Gallery) {
    s.photos.clear();
    s.selection.clear();
    s.previews.current = None;
}

fn select(s: &mut Gallery, index: usize) {
    s.selection.select(s.photos[index].record.id.clone());
    s.request_preview();
}

/// Adds photos `indices` to the selection, as Cmd-clicks do; the last one takes the focus.
fn add_to_selection(s: &mut Gallery, indices: &[usize]) {
    let order: Vec<PhotoId> = s
        .photos
        .iter()
        .map(|photo| photo.record.id.clone())
        .collect();
    for &index in indices {
        s.selection.toggle(order[index].clone(), &order);
    }
    s.request_preview();
}
