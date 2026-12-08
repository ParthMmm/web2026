//! The grid's layout across a panel toggle, a zoom or the first photos, and at each window
//! size. The frame right after a change lays out the grid from a size the gallery computes;
//! that size must be the one the grid's viewport takes, or rows re-key a frame later and Page
//! Up and Page Down move by the wrong number of rows.

use super::{DARK, NARROW, Variant, scene, settle, window_in};
use crate::ui::gallery::{Gallery, GridLayout, TILE_WIDTH_RANGE};

/// A change to the window, and its name in a failure.
type Change = (&'static str, fn(&mut Gallery));

fn before_and_after_measure(
    rt: &mut rune::Runtime<Gallery>,
    change: impl FnOnce(&mut Gallery),
) -> (GridLayout, GridLayout) {
    rt.update(|s, _| change(s));
    let first = rt.state.layout();
    settle(rt);
    (first, rt.state.layout())
}

fn jumps_in(window: Variant) -> Vec<String> {
    let mut rt = window_in(scene("grid"), window);
    let mut jumps = Vec::new();
    let mut zoom = *TILE_WIDTH_RANGE.start();
    while zoom <= *TILE_WIDTH_RANGE.end() {
        let width = zoom;
        let changes: [Change; 3] = [
            ("zoom", |_| {}),
            ("sidebar", Gallery::toggle_sidebar),
            ("inspector", Gallery::toggle_inspector),
        ];
        for (name, change) in changes {
            for _ in 0..2 {
                let (first, measured) = before_and_after_measure(&mut rt, |s| {
                    s.set_zoom(width);
                    change(s);
                });
                if first != measured {
                    jumps.push(format!(
                        "zoom {width}, {name}: {first:?}\n  then {measured:?}"
                    ));
                }
            }
        }
        zoom += 4.0;
    }
    jumps
}

#[test]
fn a_panel_toggle_or_zoom_lays_out_the_measured_grid_at_once() {
    for window in [DARK, NARROW] {
        let jumps = jumps_in(window);
        assert!(
            jumps.is_empty(),
            "{} layouts changed on measure, first:\n{}",
            jumps.len(),
            jumps[0]
        );
    }
}

#[test]
fn photos_arriving_in_an_empty_library_lay_out_the_measured_grid_at_once() {
    let mut rt = window_in(scene("empty"), DARK);
    let photos = crate::ui::demo::photos();
    let (first, measured) = before_and_after_measure(&mut rt, move |s| s.photos = photos);
    assert_eq!(first, measured);
}

#[test]
fn the_grid_size_the_layout_uses_is_the_grid_the_window_shows_at_every_size() {
    let mut rt = window_in(scene("grid"), DARK);
    let mut misses = Vec::new();
    for size in [
        (1200.0, 820.0),
        (560.0, 420.0),
        (759.0, 600.0),
        (760.0, 600.0),
        (1013.0, 711.0),
        (1600.0, 1000.0),
    ] {
        for (sidebar_hidden, inspector_hidden) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            rt.set_viewport(size, 1.0);
            rt.update(|s, _| {
                s.sidebar_hidden = sidebar_hidden;
                s.inspector_hidden = inspector_hidden;
            });
            settle(&mut rt);
            let grid = rect(&rt, "photo-grid");
            let computed = rt.state.grid_size();
            if [grid[2], grid[3]] != computed {
                misses.push(format!(
                    "{size:?}, sidebar hidden {sidebar_hidden}, inspector hidden \
                     {inspector_hidden}: shows {:?}, computed {computed:?}",
                    [grid[2], grid[3]]
                ));
            }
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

fn rect(rt: &rune::Runtime<Gallery>, key: &str) -> [f32; 4] {
    rt.elements()
        .iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"))
        .rect
}

/// Every 2 pt from the narrowest window to the default one, with the sidebar shown and
/// hidden, so the zoom control leaves the bar before it can crowd the title at any width.
#[test]
fn the_title_bar_fits_every_window_size() {
    let mut rt = window_in(scene("grid"), NARROW);
    let mut misses = Vec::new();
    for sidebar_hidden in [false, true] {
        for width in (560..=1200).step_by(2) {
            #[allow(clippy::cast_precision_loss)]
            rt.set_viewport((width as f32, 600.0), 1.0);
            rt.update(|s, _| s.sidebar_hidden = sidebar_hidden);
            settle(&mut rt);
            let bar = rect(&rt, "title-bar");
            let commands = rect(&rt, "title-bar-commands");
            let count = rect(&rt, "photo-count");
            let at = format!("{width} pt window, sidebar hidden: {sidebar_hidden}");
            if commands[0] + commands[2] > bar[0] + bar[2] {
                misses.push(format!(
                    "{at}: the commands run past the window, {commands:?}"
                ));
            }
            if count[0] + count[2] > commands[0] {
                misses.push(format!(
                    "{at}: the photo count runs under the commands, {count:?} {commands:?}"
                ));
            }
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}
