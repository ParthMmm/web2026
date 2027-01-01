//! What the library reports, applied to the gallery: the library opening, imports landing
//! a batch at a time, renditions finishing, and photos leaving.

use super::{Gallery, GalleryPhoto, Thumbnail, UnsavedEdit};
use crate::{
    DerivativeSize, Edit, Event, ImportFailure, ImportOutcome, Library, LibraryOptions, PhotoId,
    PhotoRecord, ui::format,
};
use rune::Tx;
use std::{collections::HashMap, path::PathBuf};

/// Each photo's place in `photos`, built at a drain's first arrival so later arrivals find
/// their photo without a scan. A removal shifts places, so it drops the index.
type Places = Option<HashMap<PhotoId, usize>>;

const EVENTS_PER_TICK: usize = 32;

impl Gallery {
    pub(super) fn library_opened(
        &mut self,
        opened: Result<(Library, Vec<GalleryPhoto>), String>,
        tx: &mut Tx,
    ) {
        // The library lands just after launch: show it in place, not animated in.
        tx.instant();
        match opened {
            Ok((library, photos)) => {
                if let Some(waker) = &self.waker {
                    library.set_waker(waker.clone());
                }
                self.failures = library.failures().to_vec();
                self.cloud.connection = library.connection().clone();
                self.photos = photos;
                self.albums.records = library.albums().to_vec();
                self.refilter();
                self.resume_uploads();
                self.backend.library_opened(Ok(library));
                if self.benchmark_uploads() {
                    self.upload_all();
                }
                // A photo is selected on open, so the inspector carries content
                // and the first arrow key moves somewhere.
                if self.focus().is_none() {
                    self.select_position(0, tx);
                }
                // The count lives on the sidebar and the weight in its footer, so
                // the status line is free for transient state.
                self.set_status(String::new());
                self.run_pending_imports();
            }
            Err(message) => {
                self.set_status(format!("Couldn't open the library: {message}"));
                self.backend.library_opened(Err(message));
                self.drop_pending_imports();
            }
        }
        self.request_visible();
    }

    /// Applies queued library events. Returns whether there were any. The library calls the
    /// window's waker for each event it sends, so nothing here needs a timed wake.
    pub(super) fn drain(&mut self, tx: &mut Tx) -> bool {
        let Some(library) = self.backend.library() else {
            return false;
        };
        let events: Vec<Event> = (0..EVENTS_PER_TICK)
            .map_while(|_| library.try_recv().ok())
            .collect();
        let received = !events.is_empty();
        if events.len() == EVENTS_PER_TICK {
            library.wake_again();
        }
        self.apply_all(events, tx);
        if received {
            self.request_visible();
        }
        received
    }

    /// Applies a batch of library events, as one drain takes them. Each event changes the grid
    /// in place and only marks its order or filter as stale; one `settle_order` at the end puts
    /// the grid in path order and filters it once, so a later event in the batch finds every
    /// photo an earlier one brought.
    pub(in crate::ui) fn apply_all(&mut self, events: Vec<Event>, tx: &mut Tx) {
        let mut places = None;
        for event in events {
            self.apply_one(event, &mut places);
        }
        self.settle_order(tx);
    }

    fn apply_one(&mut self, event: Event, places: &mut Places) {
        if let Some(line) = self.imports.apply(&event) {
            self.set_status(line);
        }
        match event {
            Event::ImportProgress { .. } | Event::ImportFinished { .. } => {}
            Event::Imported {
                source, outcome, ..
            } => self.apply_outcome(source, outcome, places),
            Event::Removed { id } => {
                *places = None;
                self.remove(&id);
            }
            Event::Ready {
                id,
                size,
                path,
                cache_hit,
                ..
            } => match size {
                DerivativeSize::Grid => {
                    if let Some(photo) = self.photo_mut(&id) {
                        photo.thumbnail = Thumbnail::Ready(path.into());
                    }
                }
                DerivativeSize::Desktop => self.preview_ready(&id, path, cache_hit),
                DerivativeSize::Mobile => {}
            },
            Event::DerivativeFailed { id, size, message } => match size {
                DerivativeSize::Grid => {
                    if let Some(photo) = self.photo_mut(&id) {
                        photo.thumbnail = Thumbnail::Failed;
                    }
                }
                DerivativeSize::Desktop => self.preview_failed(&id, message),
                DerivativeSize::Mobile => {}
            },
            Event::MetadataUpdated { photo: record } | Event::Detached { photo: record } => {
                let Some(photo) = self.photo_mut(&record.id) else {
                    return;
                };
                let retagged = photo.record.tags != record.tags;
                photo.replace_record(record);
                if retagged && self.shows_a_tag() {
                    self.filter_dirty = true;
                }
            }
            Event::EditEnded { edit, result } => self.edit_ended(edit, result),
            Event::CloudChanged { id, state } => self.cloud_changed(&id, state),
            Event::UploadTransferred { .. } => self.upload_transferred(),
            Event::CloudChecked { corrected } => self.cloud_checked(corrected),
            Event::CloudPaused => self.cloud_paused(),
            Event::CloudResumed => self.cloud_resumed(),
            Event::TokenUnchanged => self.token_unchanged(),
            Event::FilmMetadataFinished => {}
            Event::FailuresCleared => self.failures.clear(),
            Event::AlbumsChanged { albums } => self.albums_changed(albums),
        }
    }

    /// A change the catalog couldn't keep puts the photo's stored words back and calls off a
    /// quit that waits for it.
    fn edit_ended(&mut self, edit: Edit, result: Result<(), String>) {
        let Err(reason) = result else {
            self.unsaved.retain(|unsaved| !edit.settles(&unsaved.edit));
            return;
        };
        // The same change failing again is listed once.
        self.unsaved
            .retain(|unsaved| !(edit.settles(&unsaved.edit) && unsaved.edit.settles(&edit)));
        let name = match &edit {
            Edit::Photo(id, _) => self.photo_mut(id).map(|photo| {
                photo.restore_words();
                photo.record.file_name()
            }),
            Edit::Album(_) => None,
        };
        self.quitting = false;
        self.only_edits(false);
        self.unsaved.push(UnsavedEdit {
            edit,
            words: format::not_saved(name.as_deref(), &reason),
        });
    }

    fn apply_outcome(&mut self, source: PathBuf, outcome: ImportOutcome, places: &mut Places) {
        match outcome {
            ImportOutcome::Added(record) => {
                let Some(library) = self.backend.library() else {
                    return;
                };
                let grid = library.derivative_path(&record.id, DerivativeSize::Grid);
                self.arrive(record, Thumbnail::Ready(grid.into()), places);
            }
            ImportOutcome::Duplicate(record) | ImportOutcome::Relinked(record) => {
                self.arrive(record, Thumbnail::Pending, places);
            }
            ImportOutcome::Unchanged(_) => {}
            ImportOutcome::Failed(message) => {
                self.failures.retain(|failure| failure.path != source);
                let index = self
                    .failures
                    .partition_point(|failure| failure.path < source);
                self.failures.insert(
                    index,
                    ImportFailure {
                        path: source,
                        message,
                        failed_at: crate::catalog::unix_now(),
                    },
                );
                return;
            }
        }
        self.failures.retain(|failure| failure.path != source);
    }

    /// Puts a photo that arrived in the grid: in place of its old record when the grid
    /// has it, and at the end otherwise. `settle_order` sorts it into place.
    fn arrive(&mut self, record: PhotoRecord, thumbnail: Thumbnail, places: &mut Places) {
        let id = record.id.clone();
        let places = places.get_or_insert_with(|| {
            self.photos
                .iter()
                .enumerate()
                .map(|(at, photo)| (photo.record.id.clone(), at))
                .collect()
        });
        if let Some(&at) = places.get(&id) {
            self.photos[at].replace_record(record);
        } else {
            places.insert(id.clone(), self.photos.len());
            self.photos.push(GalleryPhoto::new(record, thumbnail));
        }
        self.order_dirty = true;
        self.filter_dirty = true;
        self.benchmark_upload(id);
    }

    fn remove(&mut self, id: &PhotoId) {
        self.photos.retain(|photo| &photo.record.id != id);
        self.filter_dirty = true;
        self.deselect(id);
    }

    /// Puts the grid in path order and filters it, when events since the last call changed
    /// either. A library that opens while its first import runs has nothing to select at open
    /// time, so when photos arrived and nothing is focused, the first photo in path order is.
    pub(super) fn settle_order(&mut self, tx: &mut Tx) {
        let arrived = std::mem::take(&mut self.order_dirty);
        if arrived {
            self.photos
                .sort_by(|a, b| a.record.source.cmp(&b.record.source));
        }
        if std::mem::take(&mut self.filter_dirty) || arrived {
            self.refilter();
        }
        if arrived && self.focus().is_none() {
            self.select_position(0, tx);
        }
    }

    pub(super) fn photo_mut(&mut self, id: &PhotoId) -> Option<&mut GalleryPhoto> {
        self.photos.iter_mut().find(|photo| &photo.record.id == id)
    }
}

pub(super) fn open_library(
    options: LibraryOptions,
) -> anyhow::Result<(Library, Vec<GalleryPhoto>)> {
    let library = Library::open(options)?;
    let photos = gallery_photos(&library, library.photos());
    Ok((library, photos))
}

/// `records` as the grid shows them, with each grid rendition already made.
pub(super) fn gallery_photos(library: &Library, records: &[PhotoRecord]) -> Vec<GalleryPhoto> {
    records
        .iter()
        .map(|record| {
            let grid = library.derivative_path(&record.id, DerivativeSize::Grid);
            let thumbnail = if grid.is_file() {
                Thumbnail::Ready(grid.into())
            } else {
                Thumbnail::Pending
            };
            GalleryPhoto::new(record.clone(), thumbnail)
        })
        .collect()
}
