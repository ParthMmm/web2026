//! The desktop photo library window.

mod benchmark;
mod demo;
mod format;
mod frames;
mod gallery;
mod icons;
mod images;
mod look;
mod open_panel;
#[cfg(test)]
mod tests;
mod view;

use gallery::{Gallery, GalleryOptions};

use crate::grid::Movement;
use frames::FrameLog;
use gallery::Overlay;
use rune::{AppSpec, Chrome, Key, KeyEvent, MacWindowOptions, MenuItem, Tx, WindowOptions};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

/// The window's object, shown in the toolbar.
pub(super) const APP_NAME: &str = "Photo prototype";
const MIN_WINDOW_SIZE: (f32, f32) = (560.0, 420.0);

/// JPEG files or folders named on the command line, after Rune's own flags.
pub fn inputs() -> Vec<PathBuf> {
    rune::extra_args().iter().map(PathBuf::from).collect()
}

/// Opens the library window and runs until the app quits. `inputs` are JPEG
/// files or folders to import on launch.
pub fn run(library_root: PathBuf, inputs: Vec<PathBuf>) {
    rune::prewarm_gpu();
    // Any flag but `--native` asks for a headless run (a render, a tree, a
    // script). It shows the demo gallery, so no render holds real photos.
    let headless = std::env::args()
        .skip(1)
        .any(|arg| arg.starts_with("--") && arg != "--native");
    let benchmark_seconds = benchmark::seconds_from_env().filter(|_| !headless);
    let benchmarking = benchmark_seconds.is_some();
    let frames = Rc::new(RefCell::new(FrameLog::default()));
    let app = app();
    let handle = app.handle();
    let recorder = frames.clone();
    let options = GalleryOptions {
        library_root,
        inputs,
        benchmark_seconds,
        benchmark_uploads: benchmark::uploads_from_env(),
    };
    let mut app = app
        .init(move || {
            if headless {
                Gallery::demo()
            } else {
                Gallery::new(options, frames, handle)
            }
        })
        .on_frame_encoded(move |frame| recorder.borrow_mut().record(frame));
    for item in menus(&MenuState::default()) {
        app = app.menu_item(item);
    }
    if benchmarking {
        // A non-activating panel at the pop-up level stays visible to the
        // compositor without taking focus, so a covered window doesn't stop
        // drawing mid-run.
        app = app
            .open_inactive()
            .window_options(WindowOptions {
                always_on_top: true,
                ..WindowOptions::default()
            })
            .macos_window(
                MacWindowOptions::default()
                    .nonactivating_panel(true)
                    .level(benchmark::WINDOW_LEVEL),
            );
    }
    app.run();
}

/// The window's hooks, fonts, scenes and chrome: what `run` opens and what the tests drive
/// headless.
fn app() -> rune::App<Gallery> {
    let spec = AppSpec {
        min_size: Some(MIN_WINDOW_SIZE),
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        scenes: demo::SCENES,
        fonts: look::FONTS,
        families: look::FAMILIES,
        ..AppSpec::new(APP_NAME, gallery::WINDOW_SIZE, Gallery::demo, view::view)
    };
    // One chrome band: the title bar spans the window, and the traffic lights sit on its centre
    // line.
    rune::App::new(spec).chrome(Chrome {
        full_size_content: true,
        traffic_lights: Some((16.0, (view::TITLE_BAR_HEIGHT - 14.0) / 2.0)),
        drag_regions: true,
    })
}

fn setup(gallery: &mut Gallery, waker: rune::Waker) {
    gallery.setup(waker);
}

fn poll(gallery: &mut Gallery, _clock: f64, tx: &mut Tx) -> bool {
    gallery.poll(tx)
}

/// What the menu bar shows that changes: what each View toggle will do, and which cloud
/// commands the selection allows. The gallery rebuilds the bar when it changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct MenuState {
    pub(super) sidebar_hidden: bool,
    pub(super) inspector_hidden: bool,
    /// More than one photo is selected, so the commands name photos.
    pub(super) several: bool,
    pub(super) upload: bool,
    pub(super) publish: bool,
    pub(super) unpublish: bool,
    /// A selected photo is queued or uploading.
    pub(super) cancel: bool,
    /// Any photo is queued or uploading.
    pub(super) cancel_all: bool,
    /// The albums Add to names, in sidebar order: each title, and whether a selected photo
    /// isn't in it yet.
    pub(super) albums: Vec<(String, bool)>,
    /// The open album's title, when the grid shows one.
    pub(super) album: Option<String>,
}

/// The menu bar's own items, in the order the macOS Human Interface Guidelines
/// give. A View toggle names what it will do and a cloud command is on when any
/// selected photo can take it, so the bar is rebuilt when one of those changes.
pub(super) fn menus(state: &MenuState) -> Vec<MenuItem<Gallery>> {
    let MenuState {
        sidebar_hidden,
        inspector_hidden,
        several,
        ..
    } = *state;
    let photos = |verb: &str| {
        if several {
            format!("{verb} Photos")
        } else {
            format!("{verb} Photo")
        }
    };
    let shortcut = |chord: &str| chord.parse().expect("menu shortcut parses");
    let show_hide = |hidden: bool, noun: &str| {
        if hidden {
            format!("Show {noun}")
        } else {
            format!("Hide {noun}")
        }
    };
    vec![
        MenuItem::new("Import…", |gallery: &mut Gallery, _| {
            gallery.choose_files()
        })
        .id("import")
        .menu("File")
        .key_equivalent(shortcut("cmd+o")),
        MenuItem::new("Import from Photos…", |gallery: &mut Gallery, _| {
            gallery.choose_from_photos();
        })
        .id("import-photos")
        .menu("File")
        .key_equivalent(shortcut("cmd+shift+o")),
        MenuItem::separator().menu("File"),
        MenuItem::new("Show in Finder", |gallery: &mut Gallery, _| {
            gallery.reveal_selected();
        })
        .id("reveal")
        .menu("File")
        .key_equivalent(shortcut("cmd+alt+r")),
        MenuItem::new("Files Not Imported…", |gallery: &mut Gallery, _| {
            gallery.open_failures();
        })
        .id("failures")
        .menu("File"),
        MenuItem::separator().menu("File"),
        MenuItem::new(photos("Upload"), |gallery: &mut Gallery, _| {
            gallery.upload_selected();
        })
        .id("upload")
        .enabled(state.upload)
        .menu("File")
        .key_equivalent(shortcut("cmd+u")),
        MenuItem::new("Upload All Photos", |gallery: &mut Gallery, _| {
            gallery.upload_all();
        })
        .id("upload-all")
        .menu("File")
        .key_equivalent(shortcut("cmd+shift+u")),
        MenuItem::new(
            if several {
                "Cancel Uploads"
            } else {
                "Cancel Upload"
            },
            |gallery: &mut Gallery, _| {
                gallery.cancel_selected();
            },
        )
        .id("cancel-upload")
        .enabled(state.cancel)
        .menu("File"),
        MenuItem::new("Cancel All Uploads", |gallery: &mut Gallery, _| {
            gallery.cancel_all();
        })
        .id("cancel-all-uploads")
        .enabled(state.cancel_all)
        .menu("File"),
        MenuItem::separator().menu("File"),
        MenuItem::new(photos("Publish"), |gallery: &mut Gallery, _| {
            gallery.publish_selected();
        })
        .id("publish")
        .enabled(state.publish)
        .menu("File")
        .key_equivalent(shortcut("cmd+p")),
        MenuItem::new(photos("Unpublish"), |gallery: &mut Gallery, _| {
            gallery.unpublish_selected();
        })
        .id("unpublish")
        .enabled(state.unpublish)
        .menu("File")
        .key_equivalent(shortcut("cmd+shift+p")),
        MenuItem::new("Cloud Problems…", |gallery: &mut Gallery, _| {
            gallery.open_cloud_failures();
        })
        .id("cloud-failures")
        .menu("File"),
        MenuItem::new(
            show_hide(sidebar_hidden, "Sidebar"),
            |gallery: &mut Gallery, _| {
                gallery.toggle_sidebar();
            },
        )
        .id("toggle-sidebar")
        .menu("View")
        .key_equivalent(shortcut("ctrl+cmd+s")),
        MenuItem::new(
            show_hide(inspector_hidden, "Info"),
            |gallery: &mut Gallery, _| {
                gallery.toggle_inspector();
            },
        )
        .id("toggle-info")
        .menu("View")
        .key_equivalent(shortcut("cmd+i")),
        MenuItem::separator().menu("View"),
        MenuItem::new("Open Photo", |gallery: &mut Gallery, _| {
            gallery.open_viewer()
        })
        .id("open-photo")
        .menu("View"),
        MenuItem::new("Zoom In", |gallery: &mut Gallery, _| gallery.zoom(1))
            .id("zoom-in")
            .menu("View")
            .key_equivalent(shortcut("cmd+equal")),
        MenuItem::new("Zoom Out", |gallery: &mut Gallery, _| gallery.zoom(-1))
            .id("zoom-out")
            .menu("View")
            .key_equivalent(shortcut("cmd+minus")),
        MenuItem::separator().menu("View"),
        MenuItem::new("Show or Hide Performance", |gallery: &mut Gallery, _| {
            gallery.toggle_performance();
        })
        .id("performance")
        .menu("View")
        .key_equivalent(shortcut("cmd+alt+p")),
    ]
    .into_iter()
    .chain(gallery::album_menu(state))
    .collect()
}

fn on_key(gallery: &mut Gallery, event: &KeyEvent, tx: &mut Tx) -> bool {
    if rune_kit::shell::is_sidebar_toggle(event) {
        gallery.toggle_sidebar();
        return true;
    }
    let space = matches!(&event.key, Key::Text(typed) if typed == " ") && !event.mods.cmd;
    match gallery.overlay {
        Overlay::Viewer => {
            match event.key {
                Key::Escape => gallery.close_overlay(),
                Key::Left => gallery.move_selection(Movement::Left, false, tx),
                Key::Right => gallery.move_selection(Movement::Right, false, tx),
                _ if space => gallery.close_overlay(),
                _ => return false,
            }
            true
        }
        Overlay::Failures | Overlay::CloudFailures => false,
        Overlay::None if gallery.benchmark.is_some() => false,
        Overlay::None => {
            if space || event.key == Key::Enter {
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
    }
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
