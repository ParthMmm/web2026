//! Bringing photos in: the Import… panel, the Photos picker, and retrying or clearing the
//! files that didn't import.

use super::Gallery;
use crate::{
    Event, ImportOutcome, photos,
    ui::{
        format,
        service::{Backend, LibraryState},
    },
};
use std::path::PathBuf;

/// What the window knows about bringing photos in.
#[derive(Default)]
pub(in crate::ui) struct Imports {
    /// Files processed and found, while an import runs.
    progress: Option<(usize, usize)>,
    /// The Import… panel or the Photos picker shows.
    picking: bool,
    /// Imports asked for before the library finished opening.
    pending: Vec<PendingImport>,
    /// Files that failed to import since launch, for the benchmark's totals.
    session_failures: usize,
    /// Photos assets the picker could not load, said once the import they came with ends.
    photos_note: Option<String>,
}

/// An import asked for before the library finished opening.
struct PendingImport {
    inputs: Vec<PathBuf>,
    /// The files are copies the app made (from Photos), so they are deleted
    /// once imported or if the import can't run.
    owned: bool,
}

impl Imports {
    /// Files processed and found, while an import runs.
    pub(in crate::ui) fn progress(&self) -> Option<(usize, usize)> {
        self.progress
    }

    /// Whether the Import… panel or the Photos picker shows.
    pub(in crate::ui) fn picking(&self) -> bool {
        self.picking
    }

    /// Files that failed to import since launch.
    pub(super) fn session_failures(&self) -> usize {
        self.session_failures
    }

    /// Notes what a library event says about the import that runs. Returns the status line an
    /// import leaves when it ends.
    pub(in crate::ui) fn apply(&mut self, event: &Event) -> Option<String> {
        match event {
            Event::ImportProgress { processed, total } => {
                self.progress = Some((*processed, *total))
            }
            Event::Imported {
                outcome,
                processed,
                total,
                ..
            } => {
                self.progress = Some((*processed, *total));
                if let ImportOutcome::Failed(_) = outcome {
                    self.session_failures += 1;
                }
            }
            Event::ImportFinished { summary } => {
                self.progress = None;
                let summary = format::import_summary(summary);
                return Some(match self.photos_note.take() {
                    Some(note) => format!("{summary} · {note}"),
                    None => summary,
                });
            }
            _ => {}
        }
        None
    }

    /// An import the window asked for starts, before the library reports on it.
    fn start(&mut self) {
        self.progress.get_or_insert((0, 0));
    }
}

impl Gallery {
    pub(super) fn import(&mut self, inputs: Vec<PathBuf>, owned: bool) {
        let library = match &self.backend {
            Backend::Live {
                library: LibraryState::Open(library),
                ..
            } => library,
            Backend::Live {
                library: LibraryState::Opening,
                ..
            } => {
                self.imports.pending.push(PendingImport { inputs, owned });
                return;
            }
            Backend::Live {
                library: LibraryState::Unavailable(_),
                ..
            } => {
                if owned {
                    photos::cleanup_import(&inputs);
                }
                return;
            }
            // Nothing can reach a demo gallery from outside, so it never has copies to clean.
            Backend::Demo(_) => return,
            #[cfg(test)]
            Backend::Fixture(fixture) => match fixture.library() {
                Some(library) => library,
                None => return,
            },
        };
        if owned {
            library.import_copies(inputs);
        } else {
            library.import(inputs);
        }
        self.imports.start();
        self.set_status("Importing…");
    }

    /// Runs the imports asked for while the library opened.
    pub(super) fn run_pending_imports(&mut self) {
        for pending in std::mem::take(&mut self.imports.pending) {
            self.import(pending.inputs, pending.owned);
        }
    }

    /// Drops the imports asked for while the library failed to open, and the copies they own.
    pub(super) fn drop_pending_imports(&mut self) {
        for pending in std::mem::take(&mut self.imports.pending) {
            if pending.owned {
                photos::cleanup_import(&pending.inputs);
            }
        }
    }

    pub(in crate::ui) fn choose_files(&mut self) {
        if self.imports.picking {
            return;
        }
        let shown = self.backend.choose_files(|gallery: &mut Gallery, paths| {
            gallery.imports.picking = false;
            let paths = paths.unwrap_or_default();
            if !paths.is_empty() {
                gallery.import(paths, false);
            }
        });
        match shown {
            Ok(shown) => self.imports.picking = shown,
            Err(error) => self.set_status(format!("Couldn't choose files: {error}")),
        }
    }

    pub(in crate::ui) fn choose_from_photos(&mut self) {
        if self.imports.picking {
            return;
        }
        let root = photos::import_root(&self.library_root);
        let shown =
            self.backend
                .choose_from_photos(root, |gallery: &mut Gallery, result| {
                    gallery.imports.picking = false;
                    match result {
                        Ok(Ok(picked)) => {
                            let note = picked.failures.first().map(|reason| {
                                format::photos_not_loaded(picked.failures.len(), reason)
                            });
                            if picked.copies.is_empty() {
                                gallery.set_status(note.unwrap_or_default());
                            } else {
                                gallery.imports.photos_note = note;
                                gallery.import(picked.copies, true);
                            }
                        }
                        Ok(Err(error)) => {
                            gallery.set_status(format!("Couldn't import from Photos: {error}"));
                        }
                        // The picker closed without delivering a result.
                        Err(_) => {}
                    }
                });
        match shown {
            Ok(shown) => self.imports.picking = shown,
            Err(error) => self.set_status(format!("Couldn't open Photos: {error}")),
        }
    }

    pub(in crate::ui) fn retry_failures(&mut self) {
        if let Some(library) = self.backend.library()
            && !self.failures.is_empty()
        {
            library.retry_failures();
            self.imports.start();
            self.set_status("Importing…");
        }
        self.close_overlay();
    }

    pub(in crate::ui) fn clear_failures(&mut self) {
        if let Some(library) = self.backend.library() {
            library.clear_failures();
        }
        self.failures.clear();
        self.close_overlay();
    }
}
