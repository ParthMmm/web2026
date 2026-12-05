//! The persistent photo library: import, duplicate detection, derivative
//! generation, preview scheduling, uploads and publishing. All file and image work runs on two
//! worker lanes owned by [`Library`], and calls to the photo API on their own transfer lanes;
//! callers receive [`Event`]s.

mod albums;
mod publish;
mod transfer;
mod upload;

use crate::{
    albums::AlbumRecord,
    api::{Api, Config, Connection, TokenSource, read_token},
    catalog::{
        Catalog, DerivativeRecord, ImportFailure, NewPhoto, PhotoId, PhotoRecord, SourceStamp,
    },
    cloud::{CloudState, CloudStep},
    derivative::{self, DerivativeSize, RECIPE_VERSION},
    metadata::{SourceExif, read_source_exif_reader},
};
use anyhow::{Context, Result};
pub use publish::{
    CAPTION_LIMIT, DESCRIPTION_LIMIT, NewWords, TITLE_LIMIT, caption_text, clean_caption,
    clean_description, clean_title, single_line, utf16_length,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::{BufReader, Seek},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError},
    },
    time::{Duration, Instant},
};
pub use transfer::UploadRetry;
use transfer::{CloudRequest, Transfer};

/// Wakes the window's event loop, as Rune's `Waker` does.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// The window's wake-up for library events ([`Library::set_waker`]).
#[derive(Default)]
struct EventWake {
    waker: Mutex<Option<Waker>>,
    /// A wake went out, and the receiver hasn't found the channel empty since. Later events
    /// ride on that wake, so a burst of events wakes the window once.
    pending: AtomicBool,
}

impl EventWake {
    fn wake(&self) {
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
    sender: SyncSender<Event>,
    wake: Arc<EventWake>,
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

/// Where a library lives, how much background work it does, and where it uploads.
#[derive(Clone)]
pub struct LibraryOptions {
    root: PathBuf,
    prepare_web_sizes: bool,
    cloud: Result<Config, String>,
    token_source: TokenSource,
    upload_retry: UploadRetry,
}

impl LibraryOptions {
    /// `root` holds `catalog.sqlite` and the `derivatives` directory. The library starts
    /// without a connection to the photo API.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            prepare_web_sizes: false,
            cloud: Err("Not set up".into()),
            token_source: Arc::new(read_token),
            upload_retry: UploadRetry::default(),
        }
    }

    /// Uploads to the photo API `cloud` describes, or says why it can't.
    pub fn cloud(mut self, cloud: Result<Config, String>) -> Self {
        self.cloud = cloud;
        self
    }

    /// Where a Retry reads the owner token again after the API refused it. By default
    /// `PHOTO_API_TOKEN`, else the Keychain item.
    pub fn token_source(mut self, source: TokenSource) -> Self {
        self.token_source = source;
        self
    }

    pub fn upload_retry(mut self, retry: UploadRetry) -> Self {
        self.upload_retry = retry;
        self
    }

    /// Also render mobile and desktop sizes for every photo once imports and
    /// grid repairs are idle. Interactive previews always take priority.
    pub fn prepare_web_sizes(mut self, prepare: bool) -> Self {
        self.prepare_web_sizes = prepare;
        self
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
    fn count(&mut self, outcome: &ImportOutcome) {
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

struct PendingSource {
    path: PathBuf,
    /// App-owned copies (for example from the Photos picker) are deleted when
    /// they duplicate existing content, instead of lingering unused.
    owned: bool,
}

struct ImportRequest {
    inputs: Vec<PathBuf>,
    owned: bool,
}

#[derive(Default)]
struct Queue {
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
    /// How many times each photo's upload was cancelled. A lane's [`transfer::Claim`] holds
    /// the count from when it took the photo, and records nothing once it differs.
    cancelled: HashMap<PhotoId, u64>,
    /// The API refused the owner token: no lane takes a transfer until a Retry finds a new one.
    paused: bool,
    /// New words and tag changes, not yet in the catalog.
    edits: VecDeque<(PhotoId, publish::Edit)>,
    /// Album changes, not yet in the catalog.
    album_edits: VecDeque<albums::AlbumEdit>,
    /// Albums with a change to send, for the transfer lanes, each with when it may start.
    album_syncs: Vec<albums::AlbumWork>,
    /// Albums a transfer lane is sending now. No other lane takes one until it finishes.
    albums_syncing: HashSet<i64>,
    /// Queued photos to hash and give their web sizes.
    prepares: VecDeque<PhotoId>,
    /// Photos with cloud work under way, for the transfer lanes, each with when it may start.
    transfers: Vec<Transfer>,
    /// A transfer lane compares the catalog with the server's list before any transfer.
    reconcile_due: bool,
    reconciling: bool,
    processed: usize,
    total: usize,
    summary: ImportSummary,
    stopped: bool,
}

impl Queue {
    fn has_background_work(&self, prepare_web_sizes: bool) -> bool {
        self.clear_failures
            || self.retry_failures
            || !self.cloud_requests.is_empty()
            || !self.edits.is_empty()
            || !self.album_edits.is_empty()
            || !self.prepares.is_empty()
            || !self.requests.is_empty()
            || !self.sources.is_empty()
            || !self.grid_repairs.is_empty()
            || !self.film_metadata.is_empty()
            || (prepare_web_sizes && !self.web_sizes.is_empty())
    }
}

enum Job {
    ClearFailures,
    RetryFailures,
    Ask(Vec<(CloudRequest, PhotoId)>),
    Edit(PhotoId, publish::Edit),
    Album(albums::AlbumEdit),
    PrepareUpload(PhotoId),
    Scan(ImportRequest),
    Import(PendingSource),
    Derivative(PhotoId, DerivativeSize),
    FilmMetadata(PhotoId),
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    catalog: Mutex<Catalog>,
    derivatives: PathBuf,
    /// Upload copies of the web sizes, one folder per photo, kept until it is a draft.
    uploads: PathBuf,
    prepare_web_sizes: bool,
    upload_retry: UploadRetry,
    /// The photo API the transfer lanes call, when connected.
    api: Option<Arc<Api>>,
    token_source: TokenSource,
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn catalog(&self) -> MutexGuard<'_, Catalog> {
        self.catalog
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn derivative_path(&self, id: &PhotoId, size: DerivativeSize) -> PathBuf {
        self.derivatives.join(format!("{id}-{}.webp", size.key()))
    }

    fn upload_dir(&self, id: &PhotoId) -> PathBuf {
        self.uploads.join(id.as_str())
    }

    fn has_current_derivative(&self, id: &PhotoId, size: DerivativeSize) -> Result<bool> {
        let recorded = self.catalog().derivative(id, size)?;
        Ok(
            recorded.is_some_and(|record| record.recipe == RECIPE_VERSION)
                && self.derivative_path(id, size).is_file(),
        )
    }
}

pub struct Library {
    root: PathBuf,
    connection: Connection,
    uploads_enabled: bool,
    photos: Vec<PhotoRecord>,
    albums: Vec<AlbumRecord>,
    failures: Vec<ImportFailure>,
    receiver: Receiver<Event>,
    wake: Arc<EventWake>,
    shared: Arc<Shared>,
}

impl Library {
    /// Opens or creates the library, marks sources that are no longer on disk
    /// as missing, and schedules repairs for absent derivatives.
    pub fn open(options: LibraryOptions) -> Result<Self> {
        derivative::require_vips()?;
        let derivatives = options.root.join("derivatives");
        fs::create_dir_all(&derivatives)
            .with_context(|| format!("Couldn't create {}", derivatives.display()))?;
        let mut catalog = Catalog::open(&options.root.join("catalog.sqlite"))?;
        for (path, was_missing) in catalog.source_paths()? {
            let missing = !path.is_file();
            if missing != was_missing {
                catalog.set_source_missing(&path, missing)?;
            }
        }
        let photos = catalog.photos()?;
        let albums = catalog.albums()?;
        let unsynced_albums = catalog.albums_to_sync()?;
        let failures = catalog.failures()?;
        let api = options
            .cloud
            .and_then(|config| Api::connect(&config).map(|api| (Arc::new(api), config.address)));
        let connection = match &api {
            Ok((_, address)) => Connection::Connected {
                address: address.clone(),
            },
            Err(reason) => Connection::NotConnected {
                reason: reason.clone(),
            },
        };
        let cloud_states = catalog.cloud_states()?;
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            wake: Condvar::new(),
            catalog: Mutex::new(catalog),
            derivatives,
            uploads: options.root.join("uploads"),
            prepare_web_sizes: options.prepare_web_sizes,
            upload_retry: options.upload_retry,
            api: api.as_ref().ok().map(|(api, _)| api.clone()),
            token_source: options.token_source,
        });
        {
            let mut queue = shared.queue();
            queue
                .film_metadata
                .extend(shared.catalog().pending_film_metadata()?);
            // Work a restart cut short resumes, and the server's answers decide what is left:
            // `begin` for an upload, a repeated publish or unpublish for those. The server's
            // list corrects every other photo first.
            if api.is_ok() {
                queue.reconcile_due = true;
                for (id, state) in cloud_states
                    .into_iter()
                    .filter(|(_, state)| state.is_busy())
                {
                    match state {
                        CloudState::Queued => queue.prepares.push_back(id),
                        _ => queue.transfers.push(Transfer::now(id)),
                    }
                }
                // Each album the server may not have as the library does, and each deleted
                // one it may still hold. Without an API they wait.
                for album in unsynced_albums {
                    queue.album_syncs.push(albums::AlbumWork::now(album));
                }
            }
            for photo in &photos {
                if !shared.has_current_derivative(&photo.id, DerivativeSize::Grid)? {
                    queue.grid_repairs.push_back(photo.id.clone());
                }
                if options.prepare_web_sizes {
                    for size in [DerivativeSize::Mobile, DerivativeSize::Desktop] {
                        if !photo.source_missing
                            && !shared.has_current_derivative(&photo.id, size)?
                        {
                            queue.web_sizes.push_back((photo.id.clone(), size));
                        }
                    }
                }
            }
        }
        let (sender, receiver) = mpsc::sync_channel(64);
        let wake = Arc::new(EventWake::default());
        let sender = EventSender {
            sender,
            wake: wake.clone(),
        };
        // Two lanes bound encoder work to two helper processes. Background work
        // waits while an interactive preview is pending or running; a running
        // background job is never cancelled halfway through a write.
        let background = (shared.clone(), sender.clone());
        std::thread::Builder::new()
            .name("library-background".into())
            .spawn(move || run_background(&background.0, &background.1))?;
        let uploads_enabled = api.is_ok();
        if let Ok((api, _)) = api {
            for lane in 0..transfer::TRANSFER_LANES {
                let (shared, api, sender) = (shared.clone(), api.clone(), sender.clone());
                std::thread::Builder::new()
                    .name(format!("library-transfer-{lane}"))
                    .spawn(move || transfer::run_transfers(&shared, &api, &sender))?;
            }
        }
        let interactive = shared.clone();
        std::thread::Builder::new()
            .name("library-interactive".into())
            .spawn(move || run_interactive(&interactive, &sender))?;
        Ok(Self {
            root: options.root,
            connection,
            uploads_enabled,
            photos,
            albums,
            failures,
            receiver,
            wake,
            shared,
        })
    }

    /// Photos present when the library was opened, ordered by source path.
    pub fn photos(&self) -> &[PhotoRecord] {
        &self.photos
    }

    /// Reads the catalog again. Blocks on the catalog lock; not for UI threads.
    pub fn current_photos(&self) -> Result<Vec<PhotoRecord>> {
        self.shared.catalog().photos()
    }

    /// Writes only probe-compatible public records. Pending legacy metadata
    /// must finish first; failed source reads require a relink or later retry.
    pub fn export_film_metadata(&self, destination: &Path) -> Result<()> {
        let catalog = self.shared.catalog();
        anyhow::ensure!(
            catalog.pending_film_metadata()?.is_empty(),
            "Film metadata is incomplete. Wait for background work, then reconnect or reimport unreadable originals."
        );
        let photos = catalog.photos()?;
        let manifest = FilmMetadataExport {
            version: 1,
            photos: photos
                .iter()
                .map(|photo| PublicPhoto {
                    id: photo.id.as_str(),
                    captured_at: None,
                    state: PublicState::Draft,
                    film_simulation: photo.metadata.film_simulation.map(|film| film.as_str()),
                })
                .collect(),
        };
        let bytes = serde_json::to_vec_pretty(&manifest)?;
        drop(catalog);
        let parent = destination
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let temporary = parent.join(format!(
            ".film-metadata-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        let result = (|| -> Result<()> {
            use std::io::Write;
            let mut file = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temporary)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::rename(&temporary, destination)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    pub fn film_metadata_busy(&self) -> bool {
        let queue = self.shared.queue();
        queue.film_metadata_running || !queue.film_metadata.is_empty()
    }

    /// Import failures recorded before this session, ordered by path.
    pub fn failures(&self) -> &[ImportFailure] {
        &self.failures
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether uploads can run, and why not.
    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Uploads each photo as a private draft. A photo already queued, uploading or in the
    /// cloud is left alone; a failed one starts again. Does nothing without a connection.
    pub fn upload(&self, ids: Vec<PhotoId>) {
        self.ask(CloudStep::Upload, ids);
    }

    /// Publishes each draft, and retries each publish that stopped. Other photos are left
    /// alone. Does nothing without a connection.
    pub fn publish(&self, ids: Vec<PhotoId>) {
        self.ask(CloudStep::Publish, ids);
    }

    /// Takes each published photo out of the public gallery, and retries each unpublish that
    /// stopped. Other photos are left alone. Does nothing without a connection.
    pub fn unpublish(&self, ids: Vec<PhotoId>) {
        self.ask(CloudStep::Unpublish, ids);
    }

    /// Stops each queued or uploading photo's upload and returns it to Local, deleting its
    /// staged copies. A call already under way finishes or drops, and nothing it answers is
    /// recorded. Other photos are left alone. Works without a connection.
    pub fn cancel(&self, ids: Vec<PhotoId>) {
        if ids.is_empty() {
            return;
        }
        self.request(CloudRequest::Cancel, ids);
    }

    fn ask(&self, step: CloudStep, ids: Vec<PhotoId>) {
        if self.uploads_enabled {
            self.request(CloudRequest::Start(step), ids);
        }
    }

    fn request(&self, request: CloudRequest, ids: Vec<PhotoId>) {
        if ids.is_empty() {
            return;
        }
        self.shared
            .queue()
            .cloud_requests
            .extend(ids.into_iter().map(|id| (request, id)));
        self.shared.wake.notify_all();
    }

    /// Keeps the photo's description, the alt text a publish sends. A published photo is
    /// published again with it. See [`clean_description`] for what is kept.
    pub fn describe(&self, id: PhotoId, description: String) {
        self.keep_words(
            id,
            NewWords {
                description: Some(description),
                ..NewWords::default()
            },
        );
    }

    /// Keeps the words given in one catalog write; a published photo whose words changed is
    /// published again, with all of them in one call. See [`clean_description`],
    /// [`clean_title`] and [`clean_caption`] for what is kept.
    pub fn keep_words(&self, id: PhotoId, words: NewWords) {
        self.edit(id, publish::Edit::Words(words));
    }

    /// Gives the photo the tag `label` names, made when no tag has that label in any spelling.
    /// A published photo is published again with it. See [`crate::tags::clean_tag`] for what
    /// is kept; a label it refuses changes nothing.
    pub fn add_tag(&self, id: PhotoId, label: String) {
        self.edit(id, publish::Edit::AddTag(label));
    }

    /// Takes the tag `label` names off the photo. A published photo is published again.
    pub fn remove_tag(&self, id: PhotoId, label: String) {
        self.edit(id, publish::Edit::RemoveTag(label));
    }

    /// Makes the album titled `title`, with `photos` after its own, or adds them to the album
    /// that has the title in any spelling. See [`crate::albums::clean_album_title`] for what
    /// is kept; a title it refuses changes nothing.
    pub fn create_album(&self, title: String, photos: Vec<PhotoId>) {
        self.album_edit(albums::AlbumEdit::Create { title, photos });
    }

    /// Gives the album a new title. A title another album has changes nothing.
    pub fn rename_album(&self, album: i64, title: String) {
        self.album_edit(albums::AlbumEdit::Rename { album, title });
    }

    /// Deletes the album, here and on the server. Its photos stay.
    pub fn delete_album(&self, album: i64) {
        self.album_edit(albums::AlbumEdit::Delete { album });
    }

    /// Puts each photo the album lacks last, in the given order.
    pub fn add_to_album(&self, album: i64, photos: Vec<PhotoId>) {
        self.album_edit(albums::AlbumEdit::Add { album, photos });
    }

    pub fn remove_from_album(&self, album: i64, photos: Vec<PhotoId>) {
        self.album_edit(albums::AlbumEdit::Remove { album, photos });
    }

    /// Moves the photo `delta` places in the album: back when negative, never past either end.
    pub fn move_in_album(&self, album: i64, photo: PhotoId, delta: isize) {
        self.album_edit(albums::AlbumEdit::Move {
            album,
            photo,
            delta,
        });
    }

    /// Moves the photo to `index` in the album, or last when the album is shorter.
    pub fn move_in_album_to(&self, album: i64, photo: PhotoId, index: usize) {
        self.album_edit(albums::AlbumEdit::MoveTo {
            album,
            photo,
            index,
        });
    }

    /// Sends each album whose last sync failed again.
    pub fn retry_albums(&self) {
        self.album_edit(albums::AlbumEdit::Retry);
    }

    /// Albums present when the library was opened, by title without case. Each change since
    /// arrives as [`Event::AlbumsChanged`].
    pub fn albums(&self) -> &[AlbumRecord] {
        &self.albums
    }

    fn album_edit(&self, edit: albums::AlbumEdit) {
        self.shared.queue().album_edits.push_back(edit);
        self.shared.wake.notify_all();
    }

    fn edit(&self, id: PhotoId, edit: publish::Edit) {
        self.shared.queue().edits.push_back((id, edit));
        self.shared.wake.notify_all();
    }

    pub fn derivative_path(&self, id: &PhotoId, size: DerivativeSize) -> PathBuf {
        self.shared.derivative_path(id, size)
    }

    /// Queues JPEG files and folders (searched recursively). Originals are
    /// only read, never modified or moved.
    pub fn import(&self, inputs: Vec<PathBuf>) {
        self.enqueue(ImportRequest {
            inputs,
            owned: false,
        });
    }

    /// Like [`Self::import`], for copies the app created itself. A copy that
    /// duplicates existing content is deleted. A copy that fails stays in the
    /// failure list until a retry imports it or the list is cleared.
    pub fn import_copies(&self, inputs: Vec<PathBuf>) {
        self.enqueue(ImportRequest {
            inputs,
            owned: true,
        });
    }

    fn enqueue(&self, request: ImportRequest) {
        self.shared.queue().requests.push_back(request);
        self.shared.wake.notify_all();
    }

    /// Requests the large preview. A newer request replaces an older pending one.
    pub fn request_preview(&self, id: &PhotoId) {
        self.shared.queue().preview = Some(id.clone());
        self.shared.wake.notify_all();
    }

    /// Imports every file in the failure list again.
    pub fn retry_failures(&self) {
        self.shared.queue().retry_failures = true;
        self.shared.wake.notify_all();
    }

    /// Empties the failure list and deletes the failed copies the app made.
    pub fn clear_failures(&self) {
        self.shared.queue().clear_failures = true;
        self.shared.wake.notify_all();
    }

    /// Calls `waker` whenever an event arrives while the receiver hasn't yet found the channel
    /// empty since the last call, and once now for events sent before it was set.
    pub fn set_waker(&self, waker: Waker) {
        *self
            .wake
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(waker);
        self.wake_again();
    }

    /// Wakes the window again, for events it left in the channel.
    pub fn wake_again(&self) {
        self.wake.pending.store(false, Ordering::Release);
        self.wake.wake();
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<Event, RecvTimeoutError> {
        self.wake.pending.store(false, Ordering::Release);
        self.receiver.recv_timeout(timeout)
    }

    pub fn try_recv(&self) -> Result<Event, TryRecvError> {
        match self.receiver.try_recv() {
            // Rearm, then look once more: an event sent before the rearm saw the old wake and
            // didn't call the waker, so it must be read now.
            Err(TryRecvError::Empty) => {
                self.wake.pending.store(false, Ordering::Release);
                self.receiver.try_recv()
            }
            received => received,
        }
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        self.shared.queue().stopped = true;
        self.shared.wake.notify_all();
    }
}

#[derive(serde::Serialize)]
struct FilmMetadataExport<'a> {
    version: u32,
    photos: Vec<PublicPhoto<'a>>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PublicPhoto<'a> {
    id: &'a str,
    captured_at: Option<&'a str>,
    state: PublicState,
    #[serde(skip_serializing_if = "Option::is_none")]
    film_simulation: Option<&'a str>,
}

#[derive(serde::Serialize)]
#[serde(tag = "_tag")]
enum PublicState {
    Draft,
}

fn refresh_film_metadata(
    shared: &Shared,
    id: &PhotoId,
    path: &Path,
    events: &mut Vec<Event>,
) -> Result<()> {
    if shared.catalog().film_metadata_checked(id)? {
        return Ok(());
    }
    let (actual, exif) = read_hashed_source(path)?;
    anyhow::ensure!(&actual == id, "Original content changed; import it again");
    shared
        .catalog()
        .set_film_metadata(id, exif.metadata.film_simulation)?;
    if let Some(photo) = shared.catalog().photo(id)? {
        events.push(Event::MetadataUpdated { photo });
    }
    Ok(())
}

fn run_background(shared: &Shared, sender: &EventSender) {
    loop {
        let job = {
            let mut queue = shared.queue();
            loop {
                if queue.stopped {
                    return;
                }
                let interactive_busy = queue.preview.is_some() || queue.preview_running;
                if !interactive_busy && queue.has_background_work(shared.prepare_web_sizes) {
                    break;
                }
                queue = shared
                    .wake
                    .wait(queue)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            if std::mem::take(&mut queue.clear_failures) {
                Job::ClearFailures
            } else if std::mem::take(&mut queue.retry_failures) {
                Job::RetryFailures
            } else if let Some((id, edit)) = queue.edits.pop_front() {
                // Before cloud requests, so a publish asked for right after a save carries the
                // new words and tags.
                Job::Edit(id, edit)
            } else if let Some(edit) = queue.album_edits.pop_front() {
                Job::Album(edit)
            } else if !queue.cloud_requests.is_empty() {
                Job::Ask(std::mem::take(&mut queue.cloud_requests))
            } else if let Some(id) = queue.prepares.pop_front() {
                Job::PrepareUpload(id)
            } else if let Some(request) = queue.requests.pop_front() {
                Job::Scan(request)
            } else if let Some(source) = queue.sources.pop_front() {
                Job::Import(source)
            } else if let Some(id) = queue.grid_repairs.pop_front() {
                Job::Derivative(id, DerivativeSize::Grid)
            } else if let Some(id) = queue.film_metadata.pop_front() {
                queue.film_metadata_running = true;
                Job::FilmMetadata(id)
            } else if let Some((id, size)) = queue.web_sizes.pop_front() {
                Job::Derivative(id, size)
            } else {
                continue;
            }
        };
        let events = match job {
            Job::ClearFailures => {
                let failed = shared.catalog().failure_paths().unwrap_or_default();
                for (path, _) in failed.iter().filter(|(_, owned)| *owned) {
                    remove_copy(shared, path);
                }
                let _ = shared.catalog().clear_failures();
                vec![Event::FailuresCleared]
            }
            Job::RetryFailures => {
                let failed = shared.catalog().failure_paths().unwrap_or_default();
                let mut queue = shared.queue();
                for owned in [false, true] {
                    let inputs: Vec<PathBuf> = failed
                        .iter()
                        .filter(|(_, is_owned)| *is_owned == owned)
                        .map(|(path, _)| path.clone())
                        .collect();
                    if !inputs.is_empty() {
                        queue.requests.push_back(ImportRequest { inputs, owned });
                    }
                }
                Vec::new()
            }
            Job::Ask(requests) => transfer::ask(shared, requests),
            Job::Edit(id, edit) => publish::edit(shared, &id, edit),
            Job::Album(edit) => albums::edit(shared, edit),
            Job::PrepareUpload(id) => upload::prepare(shared, &id),
            Job::Scan(request) => scan(shared, request),
            Job::Import(source) => import_one(shared, source),
            Job::Derivative(id, size) => vec![derivative_event(shared, id, size)],
            Job::FilmMetadata(id) => {
                let mut events = Vec::new();
                let paths = shared.catalog().photo_source_paths(&id).unwrap_or_default();
                for path in paths {
                    if refresh_film_metadata(shared, &id, &path, &mut events).is_ok() {
                        break;
                    }
                }
                let mut queue = shared.queue();
                queue.film_metadata_running = false;
                if queue.film_metadata.is_empty() {
                    events.push(Event::FilmMetadataFinished);
                }
                events
            }
        };
        for event in events {
            if sender.send(event).is_err() {
                return;
            }
        }
    }
}

fn run_interactive(shared: &Shared, sender: &EventSender) {
    loop {
        let id = {
            let mut queue = shared.queue();
            loop {
                if queue.stopped {
                    return;
                }
                if let Some(id) = queue.preview.take() {
                    queue.preview_running = true;
                    break id;
                }
                queue = shared
                    .wake
                    .wait(queue)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        let event = derivative_event(shared, id, DerivativeSize::Desktop);
        shared.queue().preview_running = false;
        shared.wake.notify_all();
        if sender.send(event).is_err() {
            return;
        }
    }
}

fn scan(shared: &Shared, request: ImportRequest) -> Vec<Event> {
    let mut found = Vec::new();
    let mut events = Vec::new();
    let mut failed = Vec::new();
    for input in &request.inputs {
        if let Err(error) = collect_jpegs(input, &mut found) {
            failed.push((input.clone(), format!("{error:#}")));
        }
    }
    found.sort();
    found.dedup();
    let mut queue = shared.queue();
    let already_queued: HashSet<PathBuf> = queue
        .sources
        .iter()
        .map(|source| source.path.clone())
        .collect();
    found.retain(|path| !already_queued.contains(path));
    queue.total += found.len() + failed.len();
    queue
        .sources
        .extend(found.into_iter().map(|path| PendingSource {
            path,
            owned: request.owned,
        }));
    for (input, message) in failed {
        let _ = shared
            .catalog()
            .record_failure(&input, &message, request.owned);
        let outcome = ImportOutcome::Failed(message);
        queue.summary.count(&outcome);
        queue.processed += 1;
        events.push(Event::Imported {
            source: input,
            outcome,
            processed: queue.processed,
            total: queue.total,
            elapsed: Duration::ZERO,
        });
    }
    events.push(Event::ImportProgress {
        processed: queue.processed,
        total: queue.total,
    });
    events.extend(finish_if_idle(&mut queue));
    events
}

fn finish_if_idle(queue: &mut Queue) -> Option<Event> {
    let idle = queue.requests.is_empty() && queue.sources.is_empty();
    if !idle {
        return None;
    }
    let summary = std::mem::take(&mut queue.summary);
    queue.processed = 0;
    queue.total = 0;
    Some(Event::ImportFinished { summary })
}

fn import_one(shared: &Shared, source: PendingSource) -> Vec<Event> {
    let start = Instant::now();
    let mut events = Vec::new();
    let outcome = match import_source(shared, &source, &mut events) {
        Ok(outcome) => outcome,
        Err(error) => {
            let message = format!("{error:#}");
            let _ = shared
                .catalog()
                .record_failure(&source.path, &message, source.owned);
            ImportOutcome::Failed(message)
        }
    };
    // A failed copy stays until it imports on a retry or the list is cleared.
    if source.owned && matches!(outcome, ImportOutcome::Duplicate(_)) {
        remove_copy(shared, &source.path);
    }
    if shared.prepare_web_sizes
        && let ImportOutcome::Added(photo) | ImportOutcome::Relinked(photo) = &outcome
    {
        let mut queue = shared.queue();
        for size in [DerivativeSize::Mobile, DerivativeSize::Desktop] {
            queue.web_sizes.push_back((photo.id.clone(), size));
        }
    }
    let mut queue = shared.queue();
    queue.summary.count(&outcome);
    queue.processed += 1;
    events.push(Event::Imported {
        source: source.path,
        outcome,
        processed: queue.processed,
        total: queue.total,
        elapsed: start.elapsed(),
    });
    events.extend(finish_if_idle(&mut queue));
    events
}

fn import_source(
    shared: &Shared,
    source: &PendingSource,
    events: &mut Vec<Event>,
) -> Result<ImportOutcome> {
    let path = source.path.as_path();
    let stamp = SourceStamp::read(path).context("Couldn't read the file")?;
    let source_identity = fs::metadata(path)?;
    let known = shared.catalog().source(path)?;
    // Bind lookups before branching: a catalog guard held in an `if let`
    // condition would live through the branch and deadlock nested locks.
    let unchanged_photo = match &known {
        Some(known) if known.stamp == stamp => shared.catalog().photo(&known.photo_id)?,
        _ => None,
    };
    if let (Some(known), Some(photo)) = (&known, unchanged_photo) {
        refresh_film_metadata(shared, &photo.id, path, events)?;
        ensure_grid(shared, &photo.id, path)?;
        if known.missing || photo.source_missing {
            shared.catalog().set_source_missing(path, false)?;
            return relinked(shared, &photo.id);
        }
        return Ok(ImportOutcome::Unchanged(photo.id));
    }

    let (id, exif) = read_hashed_source(path)?;
    let existing = shared.catalog().photo(&id)?;
    if existing.is_some() {
        if !shared.catalog().film_metadata_checked(&id)? {
            shared
                .catalog()
                .set_film_metadata(&id, exif.metadata.film_simulation)?;
            if let Some(photo) = shared.catalog().photo(&id)? {
                events.push(Event::MetadataUpdated { photo });
            }
        }
        let existing = shared.catalog().photo(&id)?.context("Photo disappeared")?;
        let same_path = known.as_ref().is_some_and(|known| known.photo_id == id);
        let was_missing = existing.source_missing;
        if source.owned && !was_missing && !same_path {
            return Ok(ImportOutcome::Duplicate(existing));
        }
        let previous = shared.catalog().link_source(&id, path, stamp)?;
        remove_orphans(shared, previous, events)?;
        ensure_grid(shared, &id, path)?;
        return if same_path {
            Ok(ImportOutcome::Unchanged(id))
        } else if was_missing {
            relinked(shared, &id)
        } else {
            let photo = shared.catalog().photo(&id)?.context("Photo disappeared")?;
            Ok(ImportOutcome::Duplicate(photo))
        };
    }

    let (mut width, mut height) = image::ImageReader::open(path)?
        .with_guessed_format()?
        .into_dimensions()
        .map_err(|_| anyhow::anyhow!("Not a readable JPEG"))?;
    if exif.swaps_dimensions() {
        std::mem::swap(&mut width, &mut height);
    }
    let grid = shared.derivative_path(&id, DerivativeSize::Grid);
    let (grid_width, grid_height) = derivative::render(path, &grid, DerivativeSize::Grid)?;
    let current_identity = fs::metadata(path)?;
    anyhow::ensure!(
        SourceStamp::read(path)? == stamp
            && source_identity.dev() == current_identity.dev()
            && source_identity.ino() == current_identity.ino(),
        "Original changed during import; retry it"
    );
    let previous = {
        let mut catalog = shared.catalog();
        let previous = catalog.insert_photo(NewPhoto {
            id: &id,
            source: path,
            stamp,
            width,
            height,
            metadata: &exif.metadata,
        })?;
        catalog.record_derivative(
            &id,
            DerivativeSize::Grid,
            DerivativeRecord {
                width: grid_width,
                height: grid_height,
                recipe: RECIPE_VERSION,
            },
        )?;
        previous
    };
    remove_orphans(shared, previous, events)?;
    let photo = shared.catalog().photo(&id)?.context("Photo disappeared")?;
    Ok(ImportOutcome::Added(photo))
}

/// A path whose bytes changed in place now belongs to different content; a
/// photo left without any path is removed with its derivatives. A photo the cloud may hold
/// stays, with its original missing, so its cloud record is never dropped. `previous` is
/// the photo that held the path before, if another one did.
fn remove_orphans(
    shared: &Shared,
    previous: Option<PhotoId>,
    events: &mut Vec<Event>,
) -> Result<()> {
    let removed = shared.catalog().remove_orphans()?;
    for orphan in &removed {
        for size in DerivativeSize::ALL {
            let _ = fs::remove_file(shared.derivative_path(orphan, size));
        }
        let _ = fs::remove_dir_all(shared.upload_dir(orphan));
        events.push(Event::Removed { id: orphan.clone() });
    }
    if let Some(previous) = previous.filter(|previous| !removed.contains(previous))
        && let Some(photo) = shared.catalog().photo(&previous)?
        && photo.source_count == 0
    {
        events.push(Event::Detached { photo });
    }
    Ok(())
}

fn relinked(shared: &Shared, id: &PhotoId) -> Result<ImportOutcome> {
    let photo = shared.catalog().photo(id)?.context("Photo disappeared")?;
    Ok(ImportOutcome::Relinked(photo))
}

/// Re-renders a grid derivative that was deleted or made by an older recipe.
fn ensure_grid(shared: &Shared, id: &PhotoId, source: &Path) -> Result<()> {
    if shared.has_current_derivative(id, DerivativeSize::Grid)? {
        return Ok(());
    }
    let output = shared.derivative_path(id, DerivativeSize::Grid);
    let (width, height) = derivative::render(source, &output, DerivativeSize::Grid)?;
    shared.catalog().record_derivative(
        id,
        DerivativeSize::Grid,
        DerivativeRecord {
            width,
            height,
            recipe: RECIPE_VERSION,
        },
    )
}

fn derivative_event(shared: &Shared, id: PhotoId, size: DerivativeSize) -> Event {
    let start = Instant::now();
    match ensure_derivative(shared, &id, size) {
        Ok((path, cache_hit)) => Event::Ready {
            id,
            size,
            path,
            elapsed: start.elapsed(),
            cache_hit,
        },
        Err(error) => Event::DerivativeFailed {
            id,
            size,
            message: format!("{error:#}"),
        },
    }
}

fn ensure_derivative(
    shared: &Shared,
    id: &PhotoId,
    size: DerivativeSize,
) -> Result<(PathBuf, bool)> {
    let output = shared.derivative_path(id, size);
    if shared.has_current_derivative(id, size)? {
        return Ok((output, true));
    }
    let photo = shared
        .catalog()
        .photo(id)?
        .context("This photo is no longer in the library")?;
    anyhow::ensure!(
        !photo.source_missing,
        "The original is missing from {}. Import it from its new location to reconnect it.",
        photo.source.display()
    );
    let recorded = shared.catalog().source(&photo.source)?;
    let current = SourceStamp::read(&photo.source).context("Couldn't read the original")?;
    anyhow::ensure!(
        recorded.is_some_and(|recorded| recorded.stamp == current),
        "The original changed after import. Import it again to refresh this photo."
    );
    let (width, height) = derivative::render(&photo.source, &output, size)?;
    shared.catalog().record_derivative(
        id,
        size,
        DerivativeRecord {
            width,
            height,
            recipe: RECIPE_VERSION,
        },
    )?;
    Ok((output, false))
}

fn read_hashed_source(path: &Path) -> Result<(PhotoId, SourceExif)> {
    let before = SourceStamp::read(path)?;
    let mut file = fs::File::open(path)?;
    let opened = file.metadata()?;
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(&mut file)?;
    let id = PhotoId::from_hash(hasher.finalize());
    file.rewind()?;
    let exif = read_source_exif_reader(&mut BufReader::new(&mut file))?;
    ensure_unchanged(path, &file, &opened, before)
        .context("Original changed while reading metadata")?;
    Ok((id, exif))
}

/// Fails when `path` no longer names the opened `file`, or the file changed while it was read.
fn ensure_unchanged(
    path: &Path,
    file: &fs::File,
    opened: &fs::Metadata,
    before: SourceStamp,
) -> Result<()> {
    let current = fs::metadata(path)?;
    let after = file.metadata()?;
    anyhow::ensure!(
        opened.dev() == current.dev()
            && opened.ino() == current.ino()
            && opened.len() == after.len()
            && opened.modified()? == after.modified()?
            && SourceStamp::read(path)? == before,
        "The file changed while it was read"
    );
    Ok(())
}

fn remove_copy(shared: &Shared, path: &Path) {
    let _ = fs::remove_file(path);
    let _ = shared.catalog().clear_failure(path);
    if let Some(parent) = path.parent() {
        // Only succeeds once the import session directory is empty.
        let _ = fs::remove_dir(parent);
    }
}

fn collect_jpegs(path: &Path, sources: &mut Vec<PathBuf>) -> Result<()> {
    let metadata =
        fs::symlink_metadata(path).with_context(|| format!("Couldn't read {}", path.display()))?;
    if metadata.file_type().is_symlink() {
        return Ok(());
    }
    if metadata.is_dir() {
        let skipped = path
            .extension()
            .is_some_and(|extension| extension == "photoslibrary" || extension == "photolibrary")
            || path
                .file_name()
                .is_some_and(|name| name == "Photo Booth Library");
        if skipped {
            return Ok(());
        }
        let entries = fs::read_dir(path)
            .with_context(|| format!("Couldn't open folder {}", path.display()))?;
        for entry in entries {
            collect_jpegs(&entry?.path(), sources)?;
        }
    } else if path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg")
        })
    {
        sources.push(path.canonicalize()?);
    }
    Ok(())
}
