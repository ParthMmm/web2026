//! What the library reports, applied to the gallery: the library opening, imports landing
//! one photo at a time, renditions finishing, and photos leaving.

use super::{Gallery, GalleryPhoto, Thumbnail};
use crate::{
    DerivativeSize, Event, ImportFailure, ImportOutcome, Library, LibraryOptions, PhotoId,
    PhotoRecord,
};
use rune::Tx;
use std::path::PathBuf;

const EVENTS_PER_TICK: usize = 32;

#[derive(Default)]
pub(super) struct Drained {
    pub(super) received: bool,
    /// Work is still running, so the next poll should come soon.
    pub(super) outstanding: bool,
}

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

    /// Applies queued library events.
    pub(super) fn drain(&mut self, tx: &mut Tx) -> Drained {
        let Some(library) = self.backend.library() else {
            return Drained::default();
        };
        let events: Vec<Event> = (0..EVENTS_PER_TICK)
            .map_while(|_| library.try_recv().ok())
            .collect();
        let received = !events.is_empty();
        if events.len() == EVENTS_PER_TICK {
            library.wake_again();
        }
        for event in events {
            self.apply(event, tx);
        }
        if received {
            self.request_visible();
        }
        let outstanding = received
            || self.benchmark.is_some()
            || self.imports.progress().is_some()
            || self
                .previews
                .current
                .as_ref()
                .is_some_and(|preview| preview.image.is_none() && preview.error.is_none());
        Drained {
            received,
            outstanding,
        }
    }

    pub(in crate::ui) fn apply(&mut self, event: Event, tx: &mut Tx) {
        if let Some(line) = self.imports.apply(&event) {
            self.set_status(line);
        }
        match event {
            Event::ImportProgress { .. } | Event::ImportFinished { .. } => {}
            Event::Imported {
                source, outcome, ..
            } => self.apply_outcome(source, outcome, tx),
            Event::Removed { id } => self.remove(&id),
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
                    self.refilter();
                }
            }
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

    fn apply_outcome(&mut self, source: PathBuf, outcome: ImportOutcome, tx: &mut Tx) {
        match outcome {
            ImportOutcome::Added(record) => {
                let Some(library) = self.backend.library() else {
                    return;
                };
                let grid = library.derivative_path(&record.id, DerivativeSize::Grid);
                let id = record.id.clone();
                self.upsert(record, Thumbnail::Ready(grid.into()), tx);
                self.benchmark_upload(id);
            }
            ImportOutcome::Duplicate(record) | ImportOutcome::Relinked(record) => {
                let id = record.id.clone();
                self.upsert(record, Thumbnail::Pending, tx);
                self.benchmark_upload(id);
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

    /// Inserts or updates a photo, keeping the grid ordered by original path.
    fn upsert(&mut self, record: PhotoRecord, thumbnail: Thumbnail, tx: &mut Tx) {
        let existing = self
            .photos
            .iter()
            .position(|photo| photo.record.id == record.id)
            .map(|index| self.photos.remove(index));
        let photo = match existing {
            Some(mut photo) => {
                photo.replace_record(record);
                photo
            }
            None => GalleryPhoto::new(record, thumbnail),
        };
        let index = self
            .photos
            .partition_point(|other| other.record.source < photo.record.source);
        self.photos.insert(index, photo);
        self.refilter();
        // A library that opens while its first import runs has nothing to
        // select at open time. The first photo to arrive repairs that.
        if self.focus().is_none() {
            self.select_position(0, tx);
        }
    }

    fn remove(&mut self, id: &PhotoId) {
        self.photos.retain(|photo| &photo.record.id != id);
        self.refilter();
        self.deselect(id);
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
