//! The screens the window shows, one at a time: the library itself, and what covers it (the
//! viewer, the failures sheet, the cloud problems sheet). Each says once what it draws over the
//! window, which keys it takes, and whether it shows the focused photo. The view and `on_key`
//! read this table; a new screen is a new `Overlay` variant, one line in `Overlay::screen`, and
//! its entry here.

use super::{
    gallery::{Gallery, Overlay},
    look::Look,
    view,
};
use crate::grid::Movement;
use rune::{El, Key, KeyEvent, Tx};

pub(super) struct Screen {
    /// Draws the screen into the window's top layer, over the library.
    pub(super) view: fn(&Gallery, &Look, &mut Vec<El>),
    /// A key no focused control took. Returns whether the screen used it.
    pub(super) on_key: fn(&mut Gallery, &KeyEvent, &mut Tx) -> bool,
    /// The screen shows the focused photo, so it closes when that photo leaves the grid.
    pub(super) shows_focus: bool,
}

impl Overlay {
    pub(super) fn screen(self) -> &'static Screen {
        match self {
            Self::None => &LIBRARY,
            Self::Viewer => &VIEWER,
            Self::Failures => &FAILURES,
            Self::CloudFailures => &CLOUD_FAILURES,
        }
    }
}

static LIBRARY: Screen = Screen {
    view: |_, _, _| {},
    on_key: library_key,
    shows_focus: false,
};

static VIEWER: Screen = Screen {
    view: |s, look, layer| layer.extend(view::viewer(s, look)),
    on_key: viewer_key,
    shows_focus: true,
};

static FAILURES: Screen = Screen {
    view: view::failures,
    on_key: |_, _, _| false,
    shows_focus: false,
};

static CLOUD_FAILURES: Screen = Screen {
    view: view::cloud_failures,
    on_key: |_, _, _| false,
    shows_focus: false,
};

fn is_space(event: &KeyEvent) -> bool {
    matches!(&event.key, Key::Text(typed) if typed == " ") && !event.mods.cmd
}

/// The viewer steps through the grid with the arrows, and Escape or Space closes it.
fn viewer_key(gallery: &mut Gallery, event: &KeyEvent, tx: &mut Tx) -> bool {
    match event.key {
        Key::Escape => gallery.close_overlay(),
        Key::Left => gallery.move_selection(Movement::Left, false, tx),
        Key::Right => gallery.move_selection(Movement::Right, false, tx),
        _ if is_space(event) => gallery.close_overlay(),
        _ => return false,
    }
    true
}

/// The grid moves the selection with the arrows (Shift extends it), opens the viewer with
/// Space or Return, selects all with Cmd-A, and moves a photo within its album with
/// Cmd-Option-Up and Down. A benchmark run takes no keys.
fn library_key(gallery: &mut Gallery, event: &KeyEvent, tx: &mut Tx) -> bool {
    if gallery.benchmark.is_some() {
        return false;
    }
    if is_space(event) || event.key == Key::Enter {
        gallery.open_viewer();
        return true;
    }
    // A focused field took its own Cmd-A before the window hears it.
    if event.is_command('a') && !event.mods.shift {
        gallery.select_all();
        return true;
    }
    // Move Up and Move Down, as the Album menu's equivalents, where no native menu
    // takes them first.
    if event.mods.cmd && event.mods.alt && gallery.open_album().is_some() {
        match event.key {
            Key::Up => gallery.move_focus_in_album(-1),
            Key::Down => gallery.move_focus_in_album(1),
            _ => return false,
        }
        return true;
    }
    let Some(movement) = grid_movement(event) else {
        return false;
    };
    gallery.move_selection(movement, event.mods.shift, tx);
    true
}

fn grid_movement(event: &KeyEvent) -> Option<Movement> {
    Some(match (&event.key, event.mods.cmd) {
        (Key::Left, false) => Movement::Left,
        (Key::Right, false) => Movement::Right,
        (Key::Up, false) => Movement::Up,
        (Key::Down, false) => Movement::Down,
        (Key::Up, true) | (Key::Home, _) => Movement::First,
        (Key::Down, true) | (Key::End, _) => Movement::Last,
        (Key::PageUp, _) => Movement::PageUp,
        (Key::PageDown, _) => Movement::PageDown,
        _ => return None,
    })
}
