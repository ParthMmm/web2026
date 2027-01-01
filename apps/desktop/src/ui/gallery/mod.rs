//! The gallery's state: the library, its photos in grid order, the selection and its large
//! preview, what covers the window, and the decoded images the view draws.

mod albums;
mod cloud;
mod description;
mod events;
mod import;
mod layout;
mod measure;
mod performance;
mod pictures;
mod selection;
mod tags;

use super::{
    MenuState,
    benchmark::Benchmark,
    demo,
    frames::SharedFrameLog,
    images::ImageSlots,
    service::{Backend, LibraryState, Shown},
};
use crate::{
    Edit, ImportFailure, Library, LibraryOptions, PhotoId, PhotoRecord, PhotoWords, api::Config,
    cloud::CloudStep, selection::Selection,
};
pub(super) use albums::{AlbumName, Albums, album_menu};
pub(super) use cloud::{Cloud, UploadRun, failure_of};
pub(super) use description::{Field, WordsEdit};
use import::Imports;
pub(super) use layout::{
    GRID_GAP, GRID_GUTTER, GridLayout, INSPECTOR_WIDTH, SIDEBAR_WIDTH, TILE_WIDTH_RANGE,
    WINDOW_SIZE, row_key,
};
use performance::Performance;
pub(super) use pictures::Previews;
use rune::{AppHandle, ImageCache, QuitReason, QuitResponse, Tx, Waker};
pub(super) use selection::{Destination, TagName};
use std::{
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};
pub(super) use tags::TagInput;

pub(super) enum Thumbnail {
    Pending,
    Ready(Arc<Path>),
    Failed,
}

pub(super) struct GalleryPhoto {
    pub(super) record: PhotoRecord,
    /// The words the library last said it has. `record` shows a save before its answer.
    stored_words: PhotoWords,
    pub(super) key: String,
    pub(super) thumbnail: Thumbnail,
}

impl GalleryPhoto {
    pub(super) fn new(record: PhotoRecord, thumbnail: Thumbnail) -> Self {
        Self {
            key: format!("photo-{}", record.id),
            stored_words: record.words(),
            record,
            thumbnail,
        }
    }

    /// Takes the library's newer copy of the photo but keeps its cloud state. The cloud state
    /// arrives only in `CloudChanged`, and another lane may have read `record` before the last
    /// one, so its copy can carry an older state.
    pub(super) fn replace_record(&mut self, record: PhotoRecord) {
        let cloud = self.record.cloud.clone();
        self.stored_words = record.words();
        self.record = PhotoRecord { cloud, ..record };
    }

    /// Shows the words the library has, in place of a save it couldn't keep.
    fn restore_words(&mut self) {
        let PhotoWords {
            description,
            title,
            caption,
        } = self.stored_words.clone();
        self.record.description = description;
        self.record.title = title;
        self.record.caption = caption;
    }
}

/// A change the catalog couldn't keep, and what the status bar says of it.
pub(super) struct UnsavedEdit {
    pub(super) edit: Edit,
    pub(super) words: String,
}

/// What covers the library. One at a time: each is modal.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Overlay {
    None,
    Viewer,
    Failures,
    CloudFailures,
}

pub struct GalleryOptions {
    pub library_root: PathBuf,
    pub inputs: Vec<PathBuf>,
    pub benchmark_seconds: Option<u64>,
    /// A benchmark run uploads each photo as it lands.
    pub benchmark_uploads: bool,
}

pub struct Gallery {
    pub(super) library_root: PathBuf,
    pub(super) photos: Vec<GalleryPhoto>,
    pub(super) failures: Vec<ImportFailure>,
    /// The selected photos and the focused one.
    pub(super) selection: Selection<PhotoId>,
    /// What the menu bar shows now.
    pub(super) menu: MenuState,
    /// The sidebar destination the grid shows.
    pub(super) destination: Destination,
    /// Indices into `photos` of the destination's photos, unless it is every photo.
    filtered: Vec<usize>,
    /// Whether events moved photos out of path order, for `settle_order` to sort.
    order_dirty: bool,
    /// Whether events changed which photos `filtered` holds, for `settle_order` to rebuild it.
    filter_dirty: bool,
    /// The focused photo's large rendition, and the decoded ones the view draws.
    pub(super) previews: Previews,
    pub(super) overlay: Overlay,
    /// The person hid the sidebar or the inspector from the View menu.
    pub(super) sidebar_hidden: bool,
    pub(super) inspector_hidden: bool,
    /// The grid's zoom: the smallest width a tile may take.
    pub(super) min_tile_width: f32,
    /// Imports running, waiting for the library, or waiting on a picker.
    pub(super) imports: Imports,
    /// Whether uploads can run, the run in progress, and a refused owner token.
    pub(super) cloud: Cloud,
    /// The focused photo's title, description and caption as the inspector edits them.
    pub(super) words: WordsEdit,
    pub(super) tag_input: TagInput,
    pub(super) albums: Albums,
    /// The status bar's line. `set_status` is its one writer.
    status: String,
    /// The changes that failed, oldest first, each until it is saved after all or the person
    /// dismisses them.
    pub(super) unsaved: Vec<UnsavedEdit>,
    /// The person asked to quit while changes were being saved; the app quits once they are.
    pub(super) quitting: bool,
    /// The performance panel and the frame log it reads.
    pub(super) performance: Performance,
    pub(super) images: Option<ImageCache>,
    pub(super) thumbnails: ImageSlots,
    visible_rows: Range<usize>,
    /// The window's size, from its last layout.
    pub(super) window_size: [f32; 2],
    pub(super) benchmark: Option<Benchmark>,
    /// The library and the door to everything outside the process. `Demo` for a demo
    /// gallery, which starts nothing.
    pub(super) backend: Backend,
    /// The event loop's wake-up from `setup`, which the library calls for each event.
    waker: Option<Waker>,
}

impl Gallery {
    pub(super) fn new(
        options: GalleryOptions,
        frames: SharedFrameLog,
        handle: AppHandle<Self>,
    ) -> Self {
        let benchmark = options
            .benchmark_seconds
            .map(|seconds| Benchmark::new(seconds, options.benchmark_uploads));
        if benchmark.is_some() {
            frames.borrow_mut().start_recording();
        }
        let backend = Backend::Live {
            handle,
            library: LibraryState::Opening,
        };
        let mut gallery = Self::blank(backend, options.library_root, frames, benchmark);
        if !options.inputs.is_empty() {
            gallery.import(options.inputs, false);
        }
        gallery
    }

    /// The gallery headless renders and tests start from: made-up photos,
    /// the first one selected, and no library on disk.
    pub(super) fn demo() -> Self {
        let mut gallery = Self::blank(
            Backend::Demo(Shown::Photos),
            PathBuf::new(),
            Rc::default(),
            None,
        );
        gallery.cloud.connection = demo::connection();
        gallery.photos = demo::photos();
        if let Some(first) = gallery.photos.first() {
            gallery.selection.select(first.record.id.clone());
        }
        gallery.request_preview();
        gallery
    }

    /// The gallery on the fixture's open library, as the window shows it once the library
    /// lands, for press tests whose presses run real library calls.
    #[cfg(all(test, feature = "vips"))]
    pub(super) fn with_library(fixture: super::service::Fixture) -> Self {
        let library = fixture.library().expect("the fixture holds a library");
        let root = library.root().to_path_buf();
        let failures = library.failures().to_vec();
        let connection = library.connection().clone();
        let records = library.current_photos().expect("the catalog reads");
        let photos = events::gallery_photos(library, &records);
        let albums = library.albums().to_vec();
        let mut gallery = Self::blank(Backend::Fixture(fixture), root, Rc::default(), None);
        gallery.failures = failures;
        gallery.cloud.connection = connection;
        gallery.photos = photos;
        gallery.albums.records = albums;
        gallery.resume_uploads();
        if let Some(first) = gallery.photos.first() {
            gallery.selection.select(first.record.id.clone());
        }
        gallery
    }

    fn blank(
        backend: Backend,
        library_root: PathBuf,
        frames: SharedFrameLog,
        benchmark: Option<Benchmark>,
    ) -> Self {
        Self {
            library_root,
            photos: Vec::new(),
            failures: Vec::new(),
            selection: Selection::default(),
            menu: MenuState::default(),
            destination: Destination::All,
            filtered: Vec::new(),
            order_dirty: false,
            filter_dirty: false,
            previews: Previews::default(),
            overlay: Overlay::None,
            sidebar_hidden: false,
            inspector_hidden: false,
            min_tile_width: layout::DEFAULT_TILE_WIDTH,
            imports: Imports::default(),
            cloud: Cloud::default(),
            words: WordsEdit::default(),
            tag_input: TagInput::default(),
            albums: Albums::default(),
            status: String::new(),
            unsaved: Vec::new(),
            quitting: false,
            performance: Performance::new(frames),
            images: None,
            thumbnails: pictures::thumbnail_slots(),
            visible_rows: 0..0,
            window_size: [WINDOW_SIZE.0, WINDOW_SIZE.1],
            benchmark,
            backend,
            waker: None,
        }
    }

    /// Runs once, before the first frame, with the waker image decodes and library events use.
    pub(super) fn setup(&mut self, waker: Waker) {
        #[cfg(test)]
        let waker = match &self.backend {
            Backend::Fixture(fixture) => fixture.waker().cloned().unwrap_or(waker),
            _ => waker,
        };
        self.images = Some(ImageCache::new(waker.clone()));
        if let Some(library) = self.backend.library() {
            library.set_waker(waker.clone());
        }
        self.waker = Some(waker);
        match self.backend {
            Backend::Live { .. } => self.open_library(),
            Backend::Demo(_) => demo::decode(self),
            #[cfg(test)]
            Backend::Fixture(_) => {}
        }
    }

    /// Opens the library on its own thread.
    fn open_library(&mut self) {
        let benchmarking = self.benchmark.is_some();
        let library_only = benchmarking && !self.benchmark_uploads();
        let options =
            LibraryOptions::new(self.library_root.clone()).prepare_web_sizes(!benchmarking);
        self.backend.open_library(
            move || {
                // A benchmark measures the library alone unless it asks to upload.
                let cloud = if library_only {
                    Err("Uploads are off while benchmarking".into())
                } else {
                    Config::from_environment()
                };
                events::open_library(options.cloud(cloud)).map_err(|error| format!("{error:#}"))
            },
            |gallery, opened, tx| gallery.library_opened(opened, tx),
        );
    }

    /// Runs before every frame and on every wake. Returns whether anything the view shows
    /// changed. Library events and finished decodes wake the window, so only the benchmark and
    /// the performance panel ask for timed wakes.
    pub(super) fn poll(&mut self, tx: &mut Tx) -> bool {
        let landings = self.backend.take_landings();
        let mut changed = !landings.is_empty();
        for land in landings {
            land(self, tx);
        }
        changed |= self.drain(tx);
        let saved = |library: &Library| !library.is_saving();
        if self.quitting && self.backend.library().is_some_and(saved) {
            tx.quit();
        }
        // Landings above, such as a cloud step's result, may leave the order or filter stale.
        self.settle_order(tx);
        self.update_menu();
        changed |= self.settle_images();
        changed |= self.step_benchmark(tx);
        changed |= self.poll_performance(tx);
        changed
    }

    /// Answers a quit. One the person asked for waits until the catalog has answered every
    /// change, and a change it can't keep calls the quit off, so the window can say so. A
    /// session's end never waits here: closing the library still writes the changes.
    pub(super) fn quit_requested(&mut self, reason: QuitReason) -> QuitResponse {
        if reason.is_session_end() || !self.backend.library().is_some_and(Library::is_saving) {
            return QuitResponse::Quit;
        }
        self.quitting = true;
        self.only_edits(true);
        QuitResponse::Defer
    }

    /// Has the library leave its other work while a quit waits, or take it up again.
    fn only_edits(&self, only: bool) {
        if let Some(library) = self.backend.library() {
            library.only_edits(only);
        }
    }

    pub(super) fn dismiss_unsaved(&mut self) {
        self.unsaved.clear();
    }

    /// The status bar's line.
    pub(in crate::ui) fn status(&self) -> &str {
        &self.status
    }

    /// Says `words` in the status bar, in place of what it said.
    pub(in crate::ui) fn set_status(&mut self, words: impl Into<String>) {
        self.status = words.into();
    }

    pub(super) fn open_viewer(&mut self) {
        if self.focus().is_some() && self.benchmark.is_none() {
            self.overlay = Overlay::Viewer;
        }
    }

    pub(super) fn close_overlay(&mut self) {
        self.overlay = Overlay::None;
    }

    pub(super) fn open_failures(&mut self) {
        self.overlay = Overlay::Failures;
    }

    pub(super) fn is_importing(&self) -> bool {
        self.imports.progress().is_some()
    }

    /// What the menu bar should show for the panels and the selection.
    /// One pass over the selection, as `poll` asks before every frame.
    pub(super) fn menu_state(&self) -> MenuState {
        let mut state = MenuState {
            sidebar_hidden: self.sidebar_hidden,
            inspector_hidden: self.inspector_hidden,
            several: self.selection.len() > 1,
            cancel_all: self
                .photos
                .iter()
                .any(|photo| photo.record.cloud.is_pending()),
            cancel: self.selected_uploads() > 0,
            albums: self.album_menu_state(),
            album: self.open_album().map(|album| album.title.clone()),
            ..MenuState::default()
        };
        if !self.is_connected() {
            return state;
        }
        for photo in self.selected_photos() {
            let can = |step| photo.record.cloud.start(step).is_some();
            state.upload |= can(CloudStep::Upload);
            state.publish |= can(CloudStep::Publish);
            state.unpublish |= can(CloudStep::Unpublish);
        }
        state
    }

    /// Rebuilds the menu bar when what it shows changed. A benchmark run measures the
    /// library alone, so it skips the work.
    fn update_menu(&mut self) {
        if self.benchmark.is_some() {
            return;
        }
        let state = self.menu_state();
        if state == self.menu {
            return;
        }
        // A refused bar keeps the state, so `poll` doesn't retry it before every frame.
        if let Err(error) = self.backend.set_menu(super::menus(&state)) {
            self.set_status(format!("Couldn't update the menu bar: {error}"));
        }
        self.menu = state;
    }

    /// Shows the focused photo's original in Finder.
    pub(super) fn reveal_selected(&mut self) {
        if let Some(photo) = self.focused_photo() {
            let source = photo.record.source.clone();
            self.backend.reveal(source, |gallery, shown| {
                if let Err(error) = shown {
                    gallery.set_status(format!("Couldn't show the original in Finder: {error}"));
                }
            });
        }
    }
}
