//! Press, key and drag tests for albums on the demo library: the sidebar's album rows show each
//! album's count and sync state and open its photos in album order, the "New album" field makes
//! one from the selection, and the menus and a drag change an album's photos.

use super::{CMD, key, key_with, press, press_tile, scene, settle, shows, text_in, window};
use rune::{Key, Mods, PopupItem, Runtime};

use crate::{PhotoId, ui::gallery::Gallery};

const ALT_CMD: Mods = Mods { alt: true, ..CMD };

fn id(rt: &Runtime<Gallery>, index: usize) -> PhotoId {
    rt.state.photos[index].record.id.clone()
}

fn ids(rt: &Runtime<Gallery>, indices: &[usize]) -> Vec<PhotoId> {
    indices.iter().map(|index| id(rt, *index)).collect()
}

fn shown(rt: &Runtime<Gallery>) -> Vec<PhotoId> {
    rt.state
        .shown_photos()
        .map(|photo| photo.record.id.clone())
        .collect()
}

fn members(rt: &Runtime<Gallery>, album: i64) -> Vec<PhotoId> {
    rt.state.album(album).expect("the album").photos.clone()
}

fn label(rt: &Runtime<Gallery>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .and_then(|e| e.label)
}

#[test]
fn each_album_row_shows_its_count_and_a_labelled_mark_unless_it_is_synced() {
    let rt = window(scene("albums"));
    assert_eq!(text_in(&rt, "sidebar-album-1"), "Coast 3");
    assert_eq!(text_in(&rt, "sidebar-album-4"), "Portfolio 0");
    assert!(!shows(&rt, "album-sync-1"), "a synced album shows no mark");
    assert_eq!(label(&rt, "album-sync-2").as_deref(), Some("Syncing"));
    assert_eq!(
        label(&rt, "album-sync-4").as_deref(),
        Some("Waiting to sync")
    );
    let failed = label(&rt, "album-sync-3").unwrap_or_default();
    assert!(
        failed.starts_with("Sync failed.") && failed.contains("Rename one of them"),
        "{failed}"
    );
}

#[test]
fn an_album_row_shows_its_photos_in_album_order() {
    let mut rt = window(scene("albums"));
    press(&mut rt, "sidebar-album-1");
    assert_eq!(text_in(&rt, "title"), "Coast 3");
    assert_eq!(
        shown(&rt),
        ids(&rt, &[8, 3, 0]),
        "album order, not grid order"
    );
    assert!(!shows(&rt, &rt.state.photos[1].key.clone()));

    press(&mut rt, "sidebar-album-4");
    assert!(text_in(&rt, "grid-region").contains("No photos in this album"));
    press(&mut rt, "all-photos");
    assert_eq!(rt.state.shown_len(), 24);
}

#[test]
fn the_new_album_field_makes_an_album_of_the_selection_once_per_title() {
    let mut rt = window(scene("albums"));
    press_tile(&mut rt, 5, Mods::default());
    press_tile(&mut rt, 7, CMD);
    press(&mut rt, "new-album");
    rt.paste("  Harbour   walls ");
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.albums.new_title.text, "", "the field empties");
    let made = rt
        .state
        .albums
        .records
        .iter()
        .find(|album| album.title == "Harbour walls")
        .map(|album| album.id)
        .expect("a new album");
    assert_eq!(members(&rt, made), ids(&rt, &[5, 7]));
    assert_eq!(
        text_in(&rt, &format!("sidebar-album-{made}")),
        "Harbour walls 2"
    );

    press_tile(&mut rt, 2, Mods::default());
    press(&mut rt, "new-album");
    rt.paste("HARBOUR WALLS");
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.albums.records.len(), 5, "one album per title");
    assert_eq!(members(&rt, made), ids(&rt, &[5, 7, 2]), "added last");
}

#[test]
fn a_blank_or_too_long_title_makes_no_album() {
    let mut rt = window(scene("albums"));
    press(&mut rt, "new-album");
    key(&mut rt, Key::Enter);
    rt.paste("x".repeat(crate::albums::ALBUM_TITLE_LIMIT + 1));
    settle(&mut rt);
    assert!(shows(&rt, "album-too-long"));
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.albums.records.len(), 4);
}

#[test]
fn move_up_and_move_down_move_the_focused_photo_and_stop_at_either_end() {
    let mut rt = window(scene("album-view"));
    assert_eq!(rt.state.focus(), Some(&id(&rt, 3)));
    key_with(&mut rt, Key::Up, ALT_CMD);
    assert_eq!(members(&rt, 1), ids(&rt, &[3, 8, 0]));
    assert_eq!(shown(&rt), ids(&rt, &[3, 8, 0]), "the grid follows");
    key_with(&mut rt, Key::Up, ALT_CMD);
    assert_eq!(members(&rt, 1), ids(&rt, &[3, 8, 0]), "first stays first");
    key_with(&mut rt, Key::Down, ALT_CMD);
    key_with(&mut rt, Key::Down, ALT_CMD);
    key_with(&mut rt, Key::Down, ALT_CMD);
    assert_eq!(members(&rt, 1), ids(&rt, &[8, 0, 3]), "last stays last");
    assert_eq!(
        rt.state.focus(),
        Some(&id(&rt, 3)),
        "the focus moves with it"
    );
}

#[test]
fn the_album_menu_names_each_album_and_offers_removal_only_in_an_album() {
    let mut rt = window(scene("albums"));
    let menu = rt.state.menu_state();
    assert_eq!(
        menu.albums,
        [
            ("Coast".to_owned(), true),
            ("Lisbon trams".to_owned(), false),
            ("Night".to_owned(), true),
            ("Portfolio".to_owned(), true),
        ],
        "photo 1 is already in Lisbon trams"
    );
    assert_eq!(menu.album, None);
    press(&mut rt, "sidebar-album-1");
    assert_eq!(rt.state.menu_state().album.as_deref(), Some("Coast"));
    rt.state.remove_selected_from_album();
    settle(&mut rt);
    assert_eq!(members(&rt, 1), ids(&rt, &[3, 0]));
    assert_eq!(
        rt.state.focus(),
        Some(&id(&rt, 3)),
        "the next photo takes the focus"
    );
}

#[test]
fn the_tile_menu_adds_the_selection_to_an_album_and_moves_it_within_one() {
    let mut rt = window(scene("album-view"));
    let right_click = |rt: &mut Runtime<Gallery>, index: usize| {
        let key = rt.state.photos[index].key.clone();
        let (x, y) = rt.find(&key).expect("the tile");
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.0);
        rt.popup_menu().expect("a context menu").clone()
    };
    let menu = right_click(&mut rt, 0);
    assert!(
        menu.find("add-to-album-1")
            .is_some_and(|item| !item.is_enabled()),
        "the photo is in Coast already"
    );
    assert!(
        menu.find("add-to-album-4")
            .is_some_and(PopupItem::is_enabled)
    );
    assert!(menu.find("remove-from-album").is_some());
    rt.resolve_popup(Some("move-up")).unwrap();
    settle(&mut rt);
    assert_eq!(members(&rt, 1), ids(&rt, &[8, 0, 3]));

    right_click(&mut rt, 0);
    rt.resolve_popup(Some("add-to-album-4")).unwrap();
    settle(&mut rt);
    assert_eq!(members(&rt, 4), ids(&rt, &[0]));
}

#[test]
fn dragging_a_tile_in_an_album_moves_its_photo_to_where_it_drops() {
    let mut rt = window(scene("album-view"));
    let layout = rt.state.layout();
    let step = layout.tile_width + crate::ui::gallery::GRID_GAP;
    let key = format!("{}/hit", rt.state.photos[8].key);
    let (x, y) = rt.find(&key).expect("the first tile");
    rt.pointer_down(x, y);
    for part in 1..=4 {
        rt.pointer_move(x + step * 2.0 * part as f32 / 4.0, y);
        rt.frame(0.0);
    }
    rt.pointer_up(x + step * 2.0, y);
    settle(&mut rt);
    assert_eq!(members(&rt, 1), ids(&rt, &[3, 0, 8]));
    assert_eq!(shown(&rt), ids(&rt, &[3, 0, 8]));
    assert!(rt.state.albums.dragging.is_none());
}

#[test]
fn an_album_whose_sync_failed_shows_in_cloud_problems_with_a_retry() {
    let mut rt = window(scene("albums"));
    assert_eq!(text_in(&rt, "cloud-problems"), "Cloud problems 1");
    press(&mut rt, "cloud-problems");
    let sheet = text_in(&rt, "cloud-failures-sheet");
    assert!(
        sheet.contains("Night") && sheet.contains("Album sync failed."),
        "{sheet}"
    );
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("retry-cloud") && e.focusable),
        "Retry all is on"
    );
}

#[test]
fn a_plain_click_still_selects_a_tile_in_an_album() {
    let mut rt = window(scene("album-view"));
    press_tile(&mut rt, 0, Mods::default());
    assert_eq!(rt.state.focus(), Some(&id(&rt, 0)));
    assert_eq!(
        members(&rt, 1),
        ids(&rt, &[8, 3, 0]),
        "a click moves nothing"
    );
}

#[test]
fn a_dragged_tile_draws_over_the_tiles_it_crosses() {
    let rt = window(scene("album-dragging"));
    let (dragged, ..) = rt.state.albums.dragging.clone().unwrap();
    let key = &rt
        .state
        .photos
        .iter()
        .find(|p| p.record.id == dragged)
        .unwrap()
        .key;
    // The dragged tile sits over its right-hand neighbour here (goldens/album-dragging.txt).
    let picked = rt.element_at(750.0, 200.0).expect("a tile is there");
    assert!(
        picked.path().contains(&format!("/{key}/")),
        "the neighbour is on top: {}",
        picked.path()
    );
}
