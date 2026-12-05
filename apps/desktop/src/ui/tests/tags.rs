//! Press and key tests for tags on the demo library: the sidebar's tag rows filter the grid, and
//! the inspector adds and removes tags from the keyboard.

use super::{key, press, press_tile, scene, shows, text_in, window};
use rune::{Key, Mods, Runtime};

use crate::ui::gallery::{Destination, Gallery, TagName};

/// The key of the element that holds keyboard focus, or of the keyed element around it.
fn focus_within(rt: &Runtime<Gallery>, key: &str) -> bool {
    let elements = rt.elements();
    let Some(focused) = elements.iter().find(|e| e.focused) else {
        return false;
    };
    elements.iter().any(|e| {
        e.key.as_deref() == Some(key)
            && (focused.path == e.path || focused.path.starts_with(&format!("{}/", e.path)))
    })
}

fn tags(rt: &Runtime<Gallery>, index: usize) -> Vec<String> {
    rt.state.photos[index].record.tags.clone()
}

#[test]
fn a_tag_row_counts_its_photos_and_filters_the_grid_to_them() {
    let mut rt = window(scene("tags"));
    assert_eq!(text_in(&rt, "sidebar-tag-trams"), "Trams 2");
    assert_eq!(text_in(&rt, "sidebar-tag-lisbon"), "Lisbon 3");

    press(&mut rt, "sidebar-tag-trams");
    assert_eq!(
        rt.state.destination,
        Destination::Tag(TagName::new("trams"))
    );
    assert_eq!(text_in(&rt, "title"), "Trams 2");
    assert!(
        rt.state
            .shown_photos()
            .all(|photo| photo.record.tags.contains(&"Trams".to_owned())),
        "only photos with the tag"
    );
    assert!(
        !shows(&rt, &rt.state.photos[2].key),
        "Lisbon alone leaves the grid"
    );

    press(&mut rt, "remove-tag-trams");
    assert_eq!(tags(&rt, 1), ["Lisbon"]);
    assert_eq!(
        rt.state.shown_len(),
        1,
        "the untagged photo leaves the grid"
    );
    assert_eq!(text_in(&rt, "sidebar-tag-trams"), "Trams 1");

    press(&mut rt, "all-photos");
    assert_eq!(rt.state.shown_len(), 24);
}

#[test]
fn a_tag_no_photo_carries_shows_an_empty_grid_that_says_so() {
    let rt = window(scene("tag-filter-empty"));
    assert_eq!(rt.state.shown_len(), 0);
    assert!(text_in(&rt, "grid-region").contains("No photos with this tag"));
    assert!(text_in(&rt, "inspector").contains("Select a photo"));
}

#[test]
fn the_tag_field_adds_the_typed_tag_on_enter_once_per_spelling() {
    let mut rt = window(scene("tags"));
    press_tile(&mut rt, 3, Mods::default());
    press(&mut rt, "tag-input");
    assert!(focus_within(&rt, "tag-input"));
    rt.paste("  Harbour   walls ");
    key(&mut rt, Key::Enter);
    assert_eq!(tags(&rt, 3), ["Coast", "Harbour walls"]);
    assert_eq!(rt.state.tag_input.edit.text, "", "the field empties");
    assert_eq!(text_in(&rt, "sidebar-tag-harbour walls"), "Harbour walls 1");

    rt.paste("COAST");
    key(&mut rt, Key::Enter);
    assert_eq!(
        tags(&rt, 3),
        ["Coast", "Harbour walls"],
        "one tag per label"
    );
}

#[test]
fn tab_reaches_each_remove_button_and_space_takes_that_tag_off() {
    let mut rt = window(scene("tags"));
    press(&mut rt, "tag-input");
    let mut reached = false;
    for _ in 0..40 {
        if focus_within(&rt, "remove-tag-trams") {
            reached = true;
            break;
        }
        key(&mut rt, Key::Tab);
    }
    assert!(reached, "Tab never reached the Trams remove button");
    key(&mut rt, Key::Text(" ".into()));
    assert_eq!(tags(&rt, 1), ["Lisbon"]);
}

#[test]
fn a_tag_over_the_limit_says_so_and_is_not_added() {
    let mut rt = window(scene("tag-too-long"));
    assert!(shows(&rt, "tag-too-long"));
    press(&mut rt, "tag-input");
    key(&mut rt, Key::Enter);
    assert_eq!(tags(&rt, 3), ["Coast"]);
    assert!(shows(&rt, "tag-too-long"), "the words stay to be cut");
}

#[test]
fn a_tag_that_ends_in_capital_sigma_filters_the_grid_to_its_photo() {
    let mut rt = window(scene("tags"));
    press_tile(&mut rt, 3, Mods::default());
    press(&mut rt, "tag-input");
    rt.paste("ΟΔΟΣ");
    key(&mut rt, Key::Enter);
    assert_eq!(tags(&rt, 3), ["Coast", "ΟΔΟΣ"]);

    press(&mut rt, "sidebar-tag-οδος");
    assert_eq!(text_in(&rt, "title"), "ΟΔΟΣ 1");
    assert_eq!(rt.state.shown_len(), 1);
    assert!(
        shows(&rt, &rt.state.photos[3].key),
        "the tagged photo stays in the grid"
    );
}
