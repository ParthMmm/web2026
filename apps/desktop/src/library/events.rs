//! What a library reports to the window, and how its lanes send it.

use crate::{
    albums::AlbumRecord,
    catalog::{PhotoId, PhotoRecord},
    cloud::CloudState,
    derivative::DerivativeSize,
};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::SyncSender,
    },
    time::Duration,
};

pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// The window's wake-up for library events ([`crate::Library::set_waker`]).
#[derive(Default)]
pub(super) struct EventWake {
    pub(super) waker: Mutex<Option<Waker>>,
    /// A wake went out, and the receiver hasn't found the channel empty since. Later events
    /// ride on that wake, so a burst of events wakes the window once.
    pub(super) pending: AtomicBool,
}

impl EventWake {
    pub(super) fn wake(&self) {
        if self.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let waker = self
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(waker) = waker {
            waker();
        }
    }
}

/// The lanes' side of the event channel: each event wakes the window, so it never waits for
/// a timer to read it. macOS can hold back a background window's timers for a long time.
#[derive(Clone)]
pub(crate) struct EventSender {
    pub(super) sender: SyncSender<Event>,
    pub(super) wake: Arc<EventWake>,
}

/// The window dropped the library, so nobody reads its events.
#[derive(Debug)]
pub(crate) struct Disconnected;

impl EventSender {
    pub(crate) fn send(&self, event: Event) -> Result<(), Disconnected> {
        self.sender.send(event).map_err(|_| Disconnected)?;
        self.wake.wake();
        Ok(())
    }
}

/// What happened to one source file during an import.
#[derive(Clone, Debug, PartialEq)]
pub enum ImportOutcome {
    /// New content, now in the library with a grid derivative.
    Added(PhotoRecord),
    /// Bytes already in the library under another path.
    Duplicate(PhotoRecord),
    /// Bytes whose every known path was missing; this path reconnects them.
    Relinked(PhotoRecord),
    /// Already imported from this path and unchanged.
    Unchanged(PhotoId),
    Failed(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub added: usize,
    pub duplicates: usize,
    pub relinked: usize,
    pub unchanged: usize,
    pub failed: usize,
}

impl ImportSummary {
    pub(super) fn count(&mut self, outcome: &ImportOutcome) {
        match outcome {
            ImportOutcome::Added(_) => self.added += 1,
            ImportOutcome::Duplicate(_) => self.duplicates += 1,
            ImportOutcome::Relinked(_) => self.relinked += 1,
            ImportOutcome::Unchanged(_) => self.unchanged += 1,
            ImportOutcome::Failed(_) => self.failed += 1,
        }
    }
}

#[derive(Debug)]
pub enum Event {
    /// Scanning discovered more files; `total` counts the whole import run.
    ImportProgress {
        processed: usize,
        total: usize,
    },
    Imported {
        source: PathBuf,
        outcome: ImportOutcome,
        processed: usize,
        total: usize,
        elapsed: Duration,
    },
    /// Every queued import has been processed.
    ImportFinished {
        summary: ImportSummary,
    },
    /// A photo lost its last source because that file's content changed.
    Removed {
        id: PhotoId,
    },
    Ready {
        id: PhotoId,
        size: DerivativeSize,
        path: PathBuf,
        elapsed: Duration,
        cache_hit: bool,
    },
    DerivativeFailed {
        id: PhotoId,
        size: DerivativeSize,
        message: String,
    },
    MetadataUpdated {
        photo: PhotoRecord,
    },
    /// A change to a photo's words or tags, or to an album, ended: the catalog has it, or the
    /// reason it couldn't keep it. Each change gets one, after the events that show it.
    /// `photo` is the changed photo; an album change has none.
    EditEnded {
        photo: Option<PhotoId>,
        result: Result<(), String>,
    },
    /// A photo lost its last source because that file's content changed, and stays because
    /// the cloud may hold it. It now shows its original as missing.
    Detached {
        photo: PhotoRecord,
    },
    FilmMetadataFinished,
    FailuresCleared,
    /// A photo's cloud state changed, and the catalog holds the new one.
    CloudChanged {
        id: PhotoId,
        state: CloudState,
    },
    /// An upload sent `files` of a photo's objects and the server now holds the photo. An
    /// upload the server already held sends nothing and reports no transfer.
    UploadTransferred {
        id: PhotoId,
        files: usize,
    },
    /// The library compared its cloud states with the server's list on open: how many it
    /// corrected, or why it couldn't.
    CloudChecked {
        corrected: Result<usize, String>,
    },
    /// The API refused the owner token. One photo failed with the reason; every other call
    /// waits, in its state, until a Retry finds a new token or the library opens again.
    CloudPaused,
    /// A Retry found a new owner token, and the waiting calls run again with it.
    CloudResumed,
    /// A Retry found the same owner token, or none, so the calls still wait.
    TokenUnchanged,
    /// An album changed, or how far the server has it: every album the window shows.
    AlbumsChanged {
        albums: Vec<AlbumRecord>,
    },
}
