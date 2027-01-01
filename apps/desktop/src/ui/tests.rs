//! The window, driven in `cargo test` on the CPU with no GPU. Press tests press the real view
//! and check what the person would see. Golden trees build every demo scene, run 1.5 s of
//! frames, and write one line per element to `goldens/<scene>.txt`: indent for depth, then the
//! last part of its path, role, key, label, text, help, rect, fill, text colour and opacity. A
//! change to what any scene shows fails `cargo test`. After a change you meant, rewrite them
//! with `PHOTO_PROTOTYPE_UPDATE_GOLDENS=1 cargo test --features desktop goldens` and read the
//! diff.

use super::{demo, gallery::Gallery, gallery::WINDOW_SIZE};
use crate::{
    AlbumEdit, Edit, NewWords, PhotoEdit, PhotoId,
    cloud::{CloudFailure, CloudId, CloudState, CloudStep},
};
use rune::{Env, Key, KeyEvent, Mods, PhysicalInput, PopupItem, Runtime, ScrollBars};

/// 1.5 s, as `--snap --at 1.5`, in steps long enough to be quick.
const STEPS: usize = 3;
const STEP: f64 = 0.5;

mod albums;
/// Press tests on a real library: they run libvips, so they build with the `vips` feature.
#[cfg(feature = "vips")]
mod cloud;
mod goldens;
mod import;
mod layout;
mod service;
mod tags;
mod wakes;

/// Scenes the goldens draw again in another way: the light appearance, and the smallest
/// window `run` allows. Each writes `goldens/<scene>.<variant>.txt`, as `--scene <scene>` with
/// `--theme light` or `--size 560x420` renders it.
const VARIANTS: &[(&str, &str, Variant)] = &[
    ("grid", "light", LIGHT),
    ("viewer", "light", LIGHT),
    ("failures", "light", LIGHT),
    ("attention", "light", LIGHT),
    ("grid", "narrow", NARROW),
    ("viewer", "narrow", NARROW),
    ("album-view", "narrow", NARROW),
];

/// The window's size and whether it is dark.
#[derive(Clone, Copy)]
struct Variant((f32, f32), bool);

const DARK: Variant = Variant(WINDOW_SIZE, true);
const LIGHT: Variant = Variant(WINDOW_SIZE, false);
const NARROW: Variant = Variant(super::MIN_WINDOW_SIZE, true);

fn window(apply: fn(&mut Gallery)) -> Runtime<Gallery> {
    window_in(apply, DARK)
}

fn window_in(apply: fn(&mut Gallery), variant: Variant) -> Runtime<Gallery> {
    let mut gallery = Gallery::demo();
    apply(&mut gallery);
    runtime_in(gallery, variant)
}

/// The real app on `gallery`, as a headless render builds it (its view, `poll`, keys, `setup`,
/// fonts and chrome), settled. Only the app's own fonts load, so a golden written on one host
/// matches the same tree on another.
fn runtime(gallery: Gallery) -> Runtime<Gallery> {
    runtime_in(gallery, DARK)
}

fn runtime_in(gallery: Gallery, Variant(size, dark): Variant) -> Runtime<Gallery> {
    rune::text::set_system_fonts(false);
    let mut rt = super::app()
        .init(move || gallery)
        .headless_runtime(size, Env::new(dark, 1.0));
    rt.set_system_scroll_bars(ScrollBars::Always);
    settle(&mut rt);
    rt
}

fn press(rt: &mut Runtime<Gallery>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("no element keyed {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

/// Clicks tile `index` while `mods` are held, as a Cmd- or Shift-click.
fn press_tile(rt: &mut Runtime<Gallery>, index: usize, mods: Mods) {
    let key = format!("{}/hit", rt.state.photos[index].key);
    rt.physical_input(PhysicalInput::Modifiers(mods));
    press(rt, &key);
    rt.physical_input(PhysicalInput::Modifiers(Mods::default()));
}

const CMD: Mods = Mods {
    shift: false,
    cmd: true,
    alt: false,
    ctrl: false,
    logo: true,
};
const SHIFT: Mods = Mods {
    shift: true,
    cmd: false,
    alt: false,
    ctrl: false,
    logo: false,
};

fn key(rt: &mut Runtime<Gallery>, key: Key) {
    key_with(rt, key, Mods::default());
}

fn key_with(rt: &mut Runtime<Gallery>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    settle(rt);
}

/// Runs the same 1.5 s as a render, so a sheet that slides in has arrived. One long frame
/// does not move a slide past its first step.
fn settle(rt: &mut Runtime<Gallery>) {
    for _ in 0..STEPS {
        rt.frame(STEP);
    }
    rt.settle_all();
    rt.frame(0.0);
}

/// The text shown under the element keyed `key`, joined in reading order.
fn text_in(rt: &Runtime<Gallery>, key: &str) -> String {
    let elements = rt.elements();
    let Some(root) = elements
        .iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
    else {
        return String::new();
    };
    let prefix = format!("{}/", root.path);
    elements
        .iter()
        .filter(|e| !e.exiting && (e.path == root.path || e.path.starts_with(&prefix)))
        .filter_map(|e| e.text.clone())
        .collect::<Vec<_>>()
        .join(" ")
}

fn shows(rt: &Runtime<Gallery>, key: &str) -> bool {
    rt.elements()
        .iter()
        .any(|e| e.key.as_deref() == Some(key) && !e.exiting)
}

fn name(rt: &Runtime<Gallery>, index: usize) -> String {
    rt.state.photos[index].record.file_name()
}

#[test]
fn pressing_a_tile_shows_it_in_the_inspector() {
    let mut rt = window(|_| {});
    let tile = rt.state.photos[4].key.clone();
    press(&mut rt, &format!("{tile}/hit"));
    assert!(text_in(&rt, "inspector").contains(&name(&rt, 4)));
}

#[test]
fn cmd_and_shift_clicks_select_several_photos_and_the_inspector_counts_them() {
    let mut rt = window(|_| {});
    assert!(text_in(&rt, "status").ends_with("1 selected"));
    press_tile(&mut rt, 3, CMD);
    assert_eq!(text_in(&rt, "status"), "24 photos · 2 selected");
    let inspector = text_in(&rt, "inspector");
    assert!(inspector.contains("2 photos selected"), "{inspector}");
    assert!(!inspector.contains(&name(&rt, 3)), "no one photo's details");
    press_tile(&mut rt, 5, SHIFT);
    assert_eq!(
        text_in(&rt, "status"),
        "24 photos · 3 selected",
        "Shift-click runs from the photo Cmd-click added"
    );
    press_tile(&mut rt, 3, CMD);
    assert_eq!(text_in(&rt, "status"), "24 photos · 2 selected");
    press_tile(&mut rt, 7, Mods::default());
    assert_eq!(text_in(&rt, "status"), "24 photos · 1 selected");
    assert!(text_in(&rt, "inspector").contains(&name(&rt, 7)));
}

#[test]
fn shift_arrows_extend_the_selection_cmd_a_takes_all_and_an_arrow_collapses_it() {
    let mut rt = window(|_| {});
    key_with(&mut rt, Key::Right, SHIFT);
    key_with(&mut rt, Key::Right, SHIFT);
    assert_eq!(text_in(&rt, "status"), "24 photos · 3 selected");
    key_with(&mut rt, Key::Command('a'), CMD);
    assert_eq!(text_in(&rt, "status"), "24 photos · 24 selected");
    key(&mut rt, Key::Left);
    assert_eq!(text_in(&rt, "status"), "24 photos · 1 selected");
    assert!(
        text_in(&rt, "inspector").contains(&name(&rt, 1)),
        "the arrow moves from the focused photo"
    );
}

#[test]
fn the_tile_menu_acts_on_the_selection_and_a_photo_outside_it_replaces_it() {
    let mut rt = window(scene("multi-select"));
    let right_click = |rt: &mut Runtime<Gallery>, index: usize| {
        let key = rt.state.photos[index].key.clone();
        let (x, y) = rt.find(&key).expect("the tile");
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.0);
        rt.popup_menu().expect("a context menu").clone()
    };
    let menu = right_click(&mut rt, 2);
    assert_eq!(rt.state.selection.len(), 4, "inside the selection it stays");
    for item in ["upload", "publish", "unpublish"] {
        assert!(
            menu.find(item).is_some_and(PopupItem::is_enabled),
            "{item} applies to one of the selected photos"
        );
    }
    rt.resolve_popup(None).unwrap();
    // Photo 0 is a draft outside the selection.
    let menu = right_click(&mut rt, 0);
    assert_eq!(rt.state.selection.len(), 1, "outside it, the photo alone");
    assert!(menu.find("publish").is_some_and(PopupItem::is_enabled));
    assert!(
        menu.find("unpublish")
            .is_some_and(|item| !item.is_enabled())
    );
}

#[test]
fn keys_step_through_the_viewer() {
    let mut rt = window(|_| {});
    key(&mut rt, Key::Right);
    assert!(
        text_in(&rt, "inspector").contains(&name(&rt, 1)),
        "Right selects the next photo"
    );
    key(&mut rt, Key::Enter);
    assert!(shows(&rt, "viewer"), "Return opens the viewer");
    key(&mut rt, Key::Right);
    let bar = text_in(&rt, "viewer-bar");
    assert!(
        bar.contains(&name(&rt, 2)) && bar.contains("3 of 24"),
        "Right steps the viewer: {bar}"
    );
    key(&mut rt, Key::Escape);
    assert!(!shows(&rt, "viewer"), "Esc closes the viewer");
}

#[test]
fn clearing_the_failures_hides_the_attention_row() {
    let mut rt = window(|s| s.failures = demo::failures());
    press(&mut rt, "not-imported");
    assert!(shows(&rt, "failures-sheet"), "the row opens the list");
    press(&mut rt, "clear-failures");
    assert!(rt.state.failures.is_empty(), "the list is cleared");
    assert!(!shows(&rt, "failures-sheet"), "the list closes");
    assert!(!shows(&rt, "not-imported"), "the sidebar row leaves");
}

#[test]
fn the_title_bar_hides_the_panels_and_zooms_the_grid() {
    let mut rt = window(|_| {});
    let columns = rt.state.layout().columns;
    press(&mut rt, "toggle-sidebar");
    press(&mut rt, "toggle-info");
    assert!(!shows(&rt, "sidebar-pane"), "the sidebar hides");
    assert!(!shows(&rt, "inspector"), "the inspector hides");
    assert!(
        rt.state.layout().columns > columns,
        "the grid takes the room"
    );
    let wide = rt.state.layout().columns;
    rt.state.zoom(2);
    settle(&mut rt);
    assert!(
        rt.state.layout().columns < wide,
        "Zoom In makes tiles larger"
    );
}

fn scene(name: &str) -> fn(&mut Gallery) {
    demo::SCENES
        .iter()
        .find(|(scene, _)| *scene == name)
        .unwrap_or_else(|| panic!("no scene {name}"))
        .1
}

#[test]
fn the_cloud_problems_row_lists_each_reason() {
    let mut rt = window(scene("upload-failed"));
    press(&mut rt, "cloud-problems");
    assert!(shows(&rt, "cloud-failures-sheet"), "the row opens the list");
    let list = text_in(&rt, "cloud-failures-sheet");
    assert!(
        list.contains("didn't answer") && list.contains("w1200 carries metadata"),
        "{list}"
    );
    press(&mut rt, "close-cloud-failures");
    assert!(!shows(&rt, "cloud-failures-sheet"), "the list closes");
}

#[test]
fn the_cloud_problems_list_names_the_step_that_stopped() {
    let mut rt = window(scene("publish-failed"));
    press(&mut rt, "cloud-problems");
    let list = text_in(&rt, "cloud-failures-sheet");
    assert!(
        list.contains("Couldn't publish") && list.contains("Couldn't unpublish"),
        "{list}"
    );
}

#[test]
fn a_draft_offers_publish_and_says_it_is_private() {
    let mut rt = window(scene("description-edit"));
    let cloud = text_in(&rt, "cloud");
    assert!(cloud.contains("Only you can see it"), "{cloud}");
    assert!(shows(&rt, "publish-photo") && !shows(&rt, "unpublish-photo"));
    let before = rt.state.photos[0].record.cloud.clone();
    press(&mut rt, "publish-photo");
    assert_eq!(
        rt.state.photos[0].record.cloud, before,
        "the demo library makes no calls"
    );
}

#[test]
fn a_published_photo_offers_unpublish_and_says_it_is_public() {
    let rt = window(scene("published"));
    let cloud = text_in(&rt, "cloud");
    assert!(cloud.contains("Anyone can see it"), "{cloud}");
    assert!(shows(&rt, "unpublish-photo") && !shows(&rt, "publish-photo"));
}

#[test]
fn a_failed_publish_offers_a_retry_of_that_step() {
    let rt = window(scene("publish-failed"));
    assert!(shows(&rt, "retry-publish"), "{}", text_in(&rt, "cloud"));
    let rt = window(scene("unpublish-failed"));
    assert!(shows(&rt, "retry-unpublish"), "{}", text_in(&rt, "cloud"));
    assert!(text_in(&rt, "cloud").contains("It may still be public"));
}

#[test]
fn the_status_bar_says_what_is_being_published_and_how_it_ended() {
    let mut rt = window(scene("published"));
    let id = rt.state.photos[0].record.id.clone();
    let cloud_id = CloudId::from_hex("ab");
    rt.state.cloud_changed(
        &id,
        CloudState::Publishing {
            cloud_id: cloud_id.clone(),
        },
    );
    settle(&mut rt);
    assert_eq!(text_in(&rt, "publish-status"), "Publishing 1 photo…");
    rt.state
        .cloud_changed(&id, CloudState::Published { cloud_id });
    settle(&mut rt);
    assert!(!shows(&rt, "publish-status"));
    assert_eq!(
        text_in(&rt, "status"),
        format!("Published {}", name(&rt, 0))
    );
}

#[test]
fn a_description_is_counted_and_saved_as_one_line() {
    let mut rt = window(scene("published"));
    press(&mut rt, "description");
    rt.paste("  The tram at dawn\n ");
    settle(&mut rt);
    let length = "The tram at dawn".len()
        + rt.state.photos[1]
            .record
            .description
            .as_ref()
            .map_or(0, |kept| kept.chars().count() + 1);
    assert!(
        text_in(&rt, "description-count").starts_with(&format!("{length} / ")),
        "{}",
        text_in(&rt, "description-count")
    );
    assert!(shows(&rt, "save-words"));
    press(&mut rt, "save-words");
    let kept = rt.state.photos[1].record.description.clone().unwrap();
    assert!(!kept.contains('\n') && !kept.contains("  "), "{kept:?}");
    assert!(kept.contains("The tram at dawn"), "{kept:?}");
    assert!(!shows(&rt, "save-words"), "nothing is left to save");
}

#[test]
fn a_title_and_caption_are_counted_in_utf16_units_and_saved_together() {
    let mut rt = window(scene("description-edit"));
    press(&mut rt, "photo-title");
    rt.paste("  Tram 28,  at dusk 📷 ");
    press(&mut rt, "photo-caption");
    rt.paste("The last climb.\n\n\nShot from the steps.  ");
    settle(&mut rt);
    // The emoji is two UTF-16 units, as the API counts it.
    assert_eq!(text_in(&rt, "photo-title-count"), "19 / 120");
    assert_eq!(text_in(&rt, "photo-caption-count"), "37 / 1000");
    press(&mut rt, "save-words");
    let record = &rt.state.photos[0].record;
    assert_eq!(record.title.as_deref(), Some("Tram 28, at dusk 📷"));
    assert_eq!(
        record.caption.as_deref(),
        Some("The last climb.\n\nShot from the steps.")
    );
    assert_eq!(
        record.description.as_deref(),
        Some("A tram climbs past the cathedral in the last light, its windows lit gold."),
        "the description being edited is saved with them"
    );
    assert!(!shows(&rt, "save-words"), "nothing is left to save");
}

#[test]
fn moving_to_another_photo_keeps_the_title_and_caption_typed() {
    let mut rt = window(scene("words-edit"));
    press_tile(&mut rt, 4, Mods::default());
    let record = &rt.state.photos[1].record;
    assert_eq!(record.title.as_deref(), Some("Tram 28 at golden hour"));
    assert!(
        record
            .caption
            .as_deref()
            .unwrap()
            .contains("\n\nShot from the steps")
    );
    assert_eq!(
        text_in(&rt, "photo-title-count"),
        "0 / 120",
        "the new photo has none"
    );
}

#[test]
fn a_save_the_catalog_refused_puts_the_stored_words_back_and_says_so() {
    let mut rt = window(scene("words-edit"));
    let stored = rt.state.photos[1].record.clone();
    rt.update_if(|gallery, tx| {
        let photo = stored.clone();
        gallery.apply_all(vec![crate::Event::MetadataUpdated { photo }], tx);
        true
    });
    let words = PhotoEdit::Words(NewWords::default());
    let ended = |result| crate::Event::EditEnded {
        edit: Edit::Photo(stored.id.clone(), words.clone()),
        result,
    };
    press(&mut rt, "save-words");
    assert!(!shows(&rt, "save-words"));
    rt.update_if(|gallery, tx| {
        // An import that ends in the same batch doesn't hide the failure.
        let finished = crate::Event::ImportFinished {
            summary: crate::ImportSummary::default(),
        };
        let failed = ended(Err("database or disk is full".into()));
        gallery.apply_all(vec![failed, finished], tx);
        true
    });
    settle(&mut rt);
    assert_eq!(rt.state.photos[1].record.words(), stored.words());
    let said = text_in(&rt, "status");
    assert!(said.contains("Couldn't save the change to"), "{said}");
    assert!(said.contains("database or disk is full"), "{said}");
    assert!(
        shows(&rt, "save-words"),
        "the typed words stay in the fields to save again"
    );

    press(&mut rt, "save-words");
    rt.update_if(|gallery, tx| {
        gallery.apply_all(vec![ended(Ok(()))], tx);
        true
    });
    settle(&mut rt);
    let said = text_in(&rt, "status");
    assert!(!said.contains("Couldn't save"), "{said}");
}

#[test]
fn a_failed_change_stays_in_the_status_bar_until_it_is_saved_or_dismissed() {
    let mut rt = window(scene("grid"));
    let photo = rt.state.photos[1].record.id.clone();
    let other = rt.state.photos[2].record.id.clone();
    let words = || Edit::Photo(photo.clone(), PhotoEdit::Words(NewWords::default()));
    let tag = |label: &str| Edit::Photo(photo.clone(), PhotoEdit::AddTag(label.into()));
    let add = |album, photo: &PhotoId| {
        Edit::Album(AlbumEdit::Add {
            album,
            photos: vec![photo.clone()],
        })
    };
    let create = |title: &str| {
        Edit::Album(AlbumEdit::Create {
            title: title.into(),
            photos: vec![photo.clone()],
        })
    };
    let delete = |album| Edit::Album(AlbumEdit::Delete { album });
    let step = |delta| {
        let photo = photo.clone();
        Edit::Album(AlbumEdit::Move {
            album: 1,
            photo,
            delta,
        })
    };
    let place = |index| {
        let photo = photo.clone();
        Edit::Album(AlbumEdit::MoveTo {
            album: 1,
            photo,
            index,
        })
    };
    let mut batch = |edits: Vec<(Edit, bool)>| {
        rt.update_if(|gallery, tx| {
            let events = edits
                .into_iter()
                .map(|(edit, kept)| crate::Event::EditEnded {
                    edit,
                    result: kept.then_some(()).ok_or_else(|| "disk is full".into()),
                });
            gallery.apply_all(events.collect(), tx);
            true
        });
        settle(&mut rt);
        text_in(&rt, "status").contains("Couldn't save the change")
    };
    // Each failed change, one that leaves it unsaved, and one that settles it.
    for (failed, unrelated, retry) in [
        (words(), tag("Night"), words()),
        (tag("Night"), tag("Harbour"), tag("night")),
        (tag("Night"), words(), tag("Night")),
        (add(1, &photo), add(2, &photo), add(1, &photo)),
        (add(1, &photo), add(1, &other), add(1, &photo)),
        (add(1, &photo), delete(2), delete(1)),
        (create("Sea"), create("Coast"), create("sea")),
        // A step may stop at an end, so it says nothing about the move that failed.
        (place(0), step(1), place(0)),
        (step(1), step(1), place(2)),
    ] {
        let what = format!("{failed:?}");
        assert!(batch(vec![(failed, false), (unrelated, true)]), "{what}");
        assert!(!batch(vec![(retry, true)]), "{what}");
    }

    // Two failures: saving the later one leaves the earlier one shown.
    assert!(batch(vec![(add(1, &photo), false), (delete(1), false)]));
    assert!(batch(vec![(words(), false), (words(), true)]));
    assert!(text_in(&rt, "status").contains("1 more not saved"));
    press(&mut rt, "dismiss-unsaved");
    assert!(!text_in(&rt, "status").contains("Couldn't save"));
    assert!(!shows(&rt, "dismiss-unsaved"));
}

#[test]
fn a_title_or_caption_over_its_limit_says_so_and_nothing_is_saved() {
    for (scene_name, alert) in [
        ("title-long", "photo-title-too-long"),
        ("caption-long", "photo-caption-too-long"),
    ] {
        let mut rt = window(scene(scene_name));
        let before = rt.state.photos[1].record.words();
        assert!(shows(&rt, alert), "{scene_name}");
        press(&mut rt, "save-words");
        assert_eq!(rt.state.photos[1].record.words(), before, "{scene_name}");
        rt.state.save_words();
        assert_eq!(rt.state.photos[1].record.words(), before, "{scene_name}");
    }
}

#[test]
fn a_description_over_the_limit_says_so_and_is_not_saved() {
    let mut rt = window(scene("description-long"));
    let before = rt.state.photos[1].record.description.clone();
    assert!(shows(&rt, "description-too-long"));
    press(&mut rt, "save-words");
    assert_eq!(rt.state.photos[1].record.description, before);
}

#[test]
fn upload_in_the_demo_library_starts_nothing() {
    let mut rt = window(|_| {});
    assert!(text_in(&rt, "cloud").contains("Only in this library"));
    press(&mut rt, "upload-photo");
    assert!(
        rt.state
            .photos
            .iter()
            .all(|photo| photo.record.cloud == CloudState::Local),
        "the demo library makes no calls and queues nothing"
    );
}

#[test]
fn the_benchmark_report_counts_where_each_upload_stands() {
    let mut rt = window(|_| {});
    let ids: Vec<_> = rt.state.photos[..4]
        .iter()
        .map(|photo| photo.record.id.clone())
        .collect();
    let cloud_id = CloudId::from_hex("ab");
    rt.state.cloud_changed(&ids[0], CloudState::Queued);
    rt.state.cloud_changed(
        &ids[1],
        CloudState::Uploading {
            cloud_id: cloud_id.clone(),
            missing: Vec::new(),
        },
    );
    rt.state.cloud_changed(
        &ids[2],
        CloudState::Published {
            cloud_id: cloud_id.clone(),
        },
    );
    rt.state.cloud_changed(
        &ids[3],
        CloudState::Failed {
            cloud_id: None,
            failure: CloudFailure::OriginalMissing,
            step: CloudStep::Upload,
        },
    );
    let totals = rt.state.upload_totals();
    assert_eq!(
        (totals.local, totals.pending, totals.in_cloud, totals.failed),
        (rt.state.photos.len() - 4, 2, 1, 1)
    );
}

#[test]
fn the_benchmark_counts_only_uploads_the_transfer_lane_says_sent_files() {
    let mut rt = window(|_| {});
    rt.state.benchmark = Some(super::benchmark::Benchmark::new(30, true));
    let id = rt.state.photos[0].record.id.clone();
    let cloud_id = CloudId::from_hex("ab");
    // Preparation sets Uploading before `begin`. When the server already holds the photo,
    // `begin` answers Draft and no file is sent, so the state change alone counts nothing.
    rt.state.cloud_changed(&id, CloudState::Queued);
    rt.state.cloud_changed(
        &id,
        CloudState::Uploading {
            cloud_id: cloud_id.clone(),
            missing: Vec::new(),
        },
    );
    rt.state.cloud_changed(&id, CloudState::Draft { cloud_id });
    assert_eq!(rt.state.benchmark.as_ref().unwrap().transferred(), 0);
    rt.state.upload_transferred();
    assert_eq!(rt.state.benchmark.as_ref().unwrap().transferred(), 1);
}

#[test]
fn the_status_bar_counts_an_upload_run_and_then_sums_it_up() {
    let mut rt = window(|_| {});
    let ids: Vec<_> = rt.state.photos[..3]
        .iter()
        .map(|photo| photo.record.id.clone())
        .collect();
    for id in &ids {
        rt.state.cloud_changed(id, CloudState::Queued);
    }
    settle(&mut rt);
    assert!(
        text_in(&rt, "upload-progress").contains("0 of 3"),
        "{}",
        text_in(&rt, "status-bar")
    );
    let cloud_id = CloudId::from_hex("ab");
    rt.state.cloud_changed(
        &ids[0],
        CloudState::Draft {
            cloud_id: cloud_id.clone(),
        },
    );
    rt.state.cloud_changed(
        &ids[1],
        CloudState::Draft {
            cloud_id: cloud_id.clone(),
        },
    );
    rt.state.cloud_changed(
        &ids[2],
        CloudState::Failed {
            cloud_id: None,
            failure: CloudFailure::OriginalMissing,
            step: CloudStep::Upload,
        },
    );
    settle(&mut rt);
    assert!(
        !shows(&rt, "upload-progress"),
        "the bar leaves when nothing is left"
    );
    assert_eq!(
        text_in(&rt, "status"),
        "Uploaded 2 photos as private drafts · 1 failed"
    );
}

#[test]
fn the_drafts_and_published_rows_count_and_filter_the_grid() {
    let mut rt = window(|s| {
        scene("upload-draft")(s);
        s.set_status("");
    });
    assert_eq!(text_in(&rt, "drafts"), "Drafts 6");
    assert_eq!(text_in(&rt, "published"), "Published 0");
    press(&mut rt, "drafts");
    assert_eq!(rt.state.shown_len(), 6);
    assert_eq!(text_in(&rt, "status"), "6 photos · 1 selected");
    assert!(
        !shows(&rt, &rt.state.photos[6].key),
        "a local photo leaves the grid"
    );
    press(&mut rt, "published");
    assert!(shows(&rt, "grid-region") && rt.state.shown_len() == 0);
    assert!(text_in(&rt, "grid-region").contains("Nothing is published"));
    assert!(text_in(&rt, "inspector").contains("Select a photo"));
    press(&mut rt, "all-photos");
    assert_eq!(rt.state.shown_len(), 24);
}

#[test]
fn the_cloud_rows_hide_without_a_connection() {
    let rt = window(scene("not-connected"));
    assert!(shows(&rt, "all-photos"));
    assert!(!shows(&rt, "drafts") && !shows(&rt, "published"));
}
