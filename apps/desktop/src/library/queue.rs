//! What the library's lanes have to do, behind one lock. The background lane takes its jobs in
//! one fixed order ([`Queue::next_background_job`]); the interactive lane takes the preview; the
//! transfer lanes take the cloud work.

use super::{
    albums::{AlbumEdit, AlbumWork},
    events::{ImportOutcome, ImportSummary},
    publish::PhotoEdit,
    transfer::{CloudRequest, Transfer},
};
use crate::{catalog::PhotoId, derivative::DerivativeSize};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
};

pub(super) struct PendingSource {
    pub(super) path: PathBuf,
    /// App-owned copies (for example from the Photos picker) are deleted when
    /// they duplicate existing content, instead of lingering unused.
    pub(super) owned: bool,
}

pub(super) struct ImportRequest {
    pub(super) inputs: Vec<PathBuf>,
    pub(super) owned: bool,
}

/// A job the background lane runs.
pub(super) enum Job {
    ClearFailures,
    RetryFailures,
    Ask(Vec<(CloudRequest, PhotoId)>),
    Edit(PhotoId, PhotoEdit),
    Album(AlbumEdit),
    RetryAlbums,
    PrepareUpload(PhotoId),
    Scan(ImportRequest),
    Import(PendingSource),
    Derivative(PhotoId, DerivativeSize),
    FilmMetadata(PhotoId),
}

#[derive(Default)]
pub(super) struct Queue {
    requests: VecDeque<ImportRequest>,
    sources: VecDeque<PendingSource>,
    grid_repairs: VecDeque<PhotoId>,
    film_metadata: VecDeque<PhotoId>,
    film_metadata_running: bool,
    web_sizes: VecDeque<(PhotoId, DerivativeSize)>,
    clear_failures: bool,
    retry_failures: bool,
    preview: Option<PhotoId>,
    preview_running: bool,
    /// Steps and cancels the person asked for, in order, not yet in the catalog.
    cloud_requests: Vec<(CloudRequest, PhotoId)>,
    /// New words and tag changes, not yet in the catalog.
    edits: VecDeque<(PhotoId, PhotoEdit)>,
    /// Album changes, not yet in the catalog.
    album_edits: VecDeque<AlbumEdit>,
    /// Sync each album whose last sync failed again. Not an edit, so a closing library leaves it.
    retry_albums: bool,
    /// Queued photos to hash and give their web sizes.
    prepares: VecDeque<PhotoId>,
    /// The transfer lanes' state, below, is theirs to read and change.
    ///
    /// How many times each photo's upload was cancelled. A lane's `transfer::Claim` holds
    /// the count from when it took the photo, and records nothing once it differs.
    pub(super) cancelled: HashMap<PhotoId, u64>,
    /// The API refused the owner token: no lane takes a transfer until a Retry finds a new one.
    pub(super) paused: bool,
    /// Albums with a change to send, for the transfer lanes, each with when it may start.
    pub(super) album_syncs: Vec<AlbumWork>,
    /// Albums a transfer lane is sending now. No other lane takes one until it finishes.
    pub(super) albums_syncing: HashSet<i64>,
    /// Photos with cloud work under way, for the transfer lanes, each with when it may start.
    pub(super) transfers: Vec<Transfer>,
    /// A transfer lane compares the catalog with the server's list before any transfer.
    pub(super) reconcile_due: bool,
    pub(super) reconciling: bool,
    /// The import that runs: files done and found, and what became of them.
    processed: usize,
    total: usize,
    summary: ImportSummary,
    /// A quit waits for the changes to words, tags and albums: the background lane writes those,
    /// and no lane starts anything else.
    pub(super) only_edits: bool,
    pub(super) stopped: bool,
}

impl Queue {
    /// The background lane's next job, in priority order: clearing or retrying the failure
    /// list, words and album changes (before cloud requests, so a publish asked for right after
    /// a save carries the new words and tags), a retry of failed albums, cloud requests, upload
    /// preparation, scans, imports, grid repairs, the film-metadata backfill, then web sizes when
    /// the library makes them. None when there is nothing to do.
    pub(super) fn next_background_job(&mut self, prepare_web_sizes: bool) -> Option<Job> {
        if std::mem::take(&mut self.clear_failures) {
            Some(Job::ClearFailures)
        } else if std::mem::take(&mut self.retry_failures) {
            Some(Job::RetryFailures)
        } else if let Some(job) = self.next_edit() {
            Some(job)
        } else if std::mem::take(&mut self.retry_albums) {
            Some(Job::RetryAlbums)
        } else if !self.cloud_requests.is_empty() {
            Some(Job::Ask(std::mem::take(&mut self.cloud_requests)))
        } else if let Some(id) = self.prepares.pop_front() {
            Some(Job::PrepareUpload(id))
        } else if let Some(request) = self.requests.pop_front() {
            Some(Job::Scan(request))
        } else if let Some(source) = self.sources.pop_front() {
            Some(Job::Import(source))
        } else if let Some(id) = self.grid_repairs.pop_front() {
            Some(Job::Derivative(id, DerivativeSize::Grid))
        } else if let Some(id) = self.film_metadata.pop_front() {
            self.film_metadata_running = true;
            Some(Job::FilmMetadata(id))
        } else if prepare_web_sizes && let Some((id, size)) = self.web_sizes.pop_front() {
            Some(Job::Derivative(id, size))
        } else {
            None
        }
    }

    /// The next change to words, tags or albums. A library that closes, or may soon, still
    /// runs these.
    pub(super) fn next_edit(&mut self) -> Option<Job> {
        if let Some((id, edit)) = self.edits.pop_front() {
            Some(Job::Edit(id, edit))
        } else {
            self.album_edits.pop_front().map(Job::Album)
        }
    }

    /// Whether the background lane writes the queued changes and starts nothing else.
    pub(super) fn leaves_other_work(&self) -> bool {
        self.only_edits || self.stopped
    }

    /// Whether the interactive lane has a preview asked for or making.
    pub(super) fn preview_busy(&self) -> bool {
        self.preview.is_some() || self.preview_running
    }

    /// Asks for `id`'s preview, in place of one asked for before.
    pub(super) fn ask_preview(&mut self, id: PhotoId) {
        self.preview = Some(id);
    }

    /// The preview asked for, which the interactive lane now makes.
    pub(super) fn take_preview(&mut self) -> Option<PhotoId> {
        let id = self.preview.take()?;
        self.preview_running = true;
        Some(id)
    }

    pub(super) fn preview_made(&mut self) {
        self.preview_running = false;
    }

    pub(super) fn import(&mut self, request: ImportRequest) {
        self.requests.push_back(request);
    }

    /// Puts back a scan that was cut short, to start over.
    pub(super) fn scan_again(&mut self, request: ImportRequest) {
        self.requests.push_front(request);
    }

    pub(super) fn retry_failures(&mut self) {
        self.retry_failures = true;
    }

    pub(super) fn clear_failures(&mut self) {
        self.clear_failures = true;
    }

    pub(super) fn ask(&mut self, requests: impl IntoIterator<Item = (CloudRequest, PhotoId)>) {
        self.cloud_requests.extend(requests);
    }

    pub(super) fn edit(&mut self, id: PhotoId, edit: PhotoEdit) {
        self.edits.push_back((id, edit));
    }

    pub(super) fn album_edit(&mut self, edit: AlbumEdit) {
        self.album_edits.push_back(edit);
    }

    pub(super) fn retry_albums(&mut self) {
        self.retry_albums = true;
    }

    pub(super) fn prepare(&mut self, id: PhotoId) {
        self.prepares.push_back(id);
    }

    pub(super) fn forget_prepare(&mut self, id: &PhotoId) {
        self.prepares.retain(|queued| queued != id);
    }

    pub(super) fn repair_grid(&mut self, id: PhotoId) {
        self.grid_repairs.push_back(id);
    }

    pub(super) fn make_web_size(&mut self, id: PhotoId, size: DerivativeSize) {
        self.web_sizes.push_back((id, size));
    }

    pub(super) fn backfill_film_metadata(&mut self, ids: impl IntoIterator<Item = PhotoId>) {
        self.film_metadata.extend(ids);
    }

    /// Whether the film-metadata backfill has photos left or one running.
    pub(super) fn film_metadata_busy(&self) -> bool {
        self.film_metadata_running || !self.film_metadata.is_empty()
    }

    /// The backfill finished its photo. Returns whether it has none left.
    pub(super) fn film_metadata_done(&mut self) -> bool {
        self.film_metadata_running = false;
        self.film_metadata.is_empty()
    }

    /// Queues the JPEGs a scan found that aren't queued already, and counts them, and the
    /// inputs that failed, into the import that runs.
    pub(super) fn add_sources(&mut self, mut found: Vec<PathBuf>, owned: bool, failed: usize) {
        let queued: HashSet<&PathBuf> = self.sources.iter().map(|source| &source.path).collect();
        found.retain(|path| !queued.contains(path));
        self.total += found.len() + failed;
        self.sources
            .extend(found.into_iter().map(|path| PendingSource { path, owned }));
    }

    /// Counts a finished file into the import that runs. Returns the files done and found.
    pub(super) fn count(&mut self, outcome: &ImportOutcome) -> (usize, usize) {
        self.summary.count(outcome);
        self.processed += 1;
        (self.processed, self.total)
    }

    /// The import's files done and found.
    pub(super) fn progress(&self) -> (usize, usize) {
        (self.processed, self.total)
    }

    /// Ends the import when nothing is left to scan or import. Returns what it did.
    pub(super) fn finish_if_idle(&mut self) -> Option<ImportSummary> {
        if !self.requests.is_empty() || !self.sources.is_empty() {
            return None;
        }
        self.processed = 0;
        self.total = 0;
        Some(std::mem::take(&mut self.summary))
    }
}
