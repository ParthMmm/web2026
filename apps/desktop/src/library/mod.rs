//! The persistent photo library: import, duplicate detection, derivative
//! generation, preview scheduling, uploads and publishing. All file and image work runs on two
//! worker lanes owned by [`Library`], and calls to the photo API on their own transfer lanes;
//! callers receive [`Event`]s.

mod albums;
mod edits;
mod events;
mod lanes;
mod options;
mod publish;
mod queue;
mod transfer;
mod upload;

use crate::{
    albums::AlbumRecord,
    api::{Api, Connection, TokenSource},
    catalog::{Catalog, ImportFailure, PhotoId, PhotoRecord},
    cloud::{CloudState, CloudStep},
    derivative::{self, DerivativeSize, RECIPE_VERSION, Vips},
};
pub use albums::AlbumEdit;
use anyhow::{Context, Result};
pub use edits::Edit;
pub use publish::{
    CAPTION_LIMIT, DESCRIPTION_LIMIT, NewWords, PhotoEdit, TITLE_LIMIT, caption_text,
    clean_caption, clean_description, clean_title, single_line, utf16_length,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, TryRecvError},
    },
    thread::JoinHandle,
    time::Duration,
};
pub use transfer::UploadRetry;
use transfer::{CloudRequest, Transfer};

/// Wakes the window's event loop, as Rune's `Waker` does.
pub use events::{Event, ImportOutcome, ImportSummary, Waker};
use events::{EventSender, EventWake};
use lanes::{ensure_derivative, ensure_unchanged, run_background, run_interactive};
pub use options::LibraryOptions;
use queue::{ImportRequest, Queue};

struct Shared {
    /// The checked libvips every rendition is made with.
    vips: Vips,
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

/// Starts one of the library's lanes on its own named thread: the one place the library starts
/// a thread.
#[allow(clippy::disallowed_methods, reason = "the library's lanes start here")]
fn start_lane(
    name: String,
    run: impl FnOnce() + Send + 'static,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new().name(name).spawn(run)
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
    /// Changes to words, tags and albums whose [`Event::EditEnded`] nobody has received yet.
    unended_edits: AtomicUsize,
    /// The background lane, which a drop waits for.
    background: Option<JoinHandle<()>>,
}

impl Library {
    /// Opens or creates the library, marks sources that are no longer on disk
    /// as missing, and schedules repairs for absent derivatives.
    pub fn open(options: LibraryOptions) -> Result<Self> {
        let vips = derivative::require_vips()?;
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
            vips,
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
            queue.backfill_film_metadata(shared.catalog().pending_film_metadata()?);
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
                        CloudState::Queued => queue.prepare(id),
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
                    queue.repair_grid(photo.id.clone());
                }
                if options.prepare_web_sizes {
                    for size in [DerivativeSize::Mobile, DerivativeSize::Desktop] {
                        if !photo.source_missing
                            && !shared.has_current_derivative(&photo.id, size)?
                        {
                            queue.make_web_size(photo.id.clone(), size);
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
        let background = start_lane("library-background".into(), move || {
            run_background(&background.0, &background.1);
        })?;
        let uploads_enabled = api.is_ok();
        if let Ok((api, _)) = api {
            for lane in 0..transfer::TRANSFER_LANES {
                let (shared, api, sender) = (shared.clone(), api.clone(), sender.clone());
                start_lane(format!("library-transfer-{lane}"), move || {
                    transfer::run_transfers(&shared, &api, &sender);
                })?;
            }
        }
        let interactive = shared.clone();
        start_lane("library-interactive".into(), move || {
            run_interactive(&interactive, &sender);
        })?;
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
            unended_edits: AtomicUsize::new(0),
            background: Some(background),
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
        self.shared.queue().film_metadata_busy()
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
            .ask(ids.into_iter().map(|id| (request, id)));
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
        self.edit(id, PhotoEdit::Words(words));
    }

    /// Gives the photo the tag `label` names, made when no tag has that label in any spelling.
    /// A published photo is published again with it. See [`crate::tags::clean_tag`] for what
    /// is kept; a label it refuses changes nothing.
    pub fn add_tag(&self, id: PhotoId, label: String) {
        self.edit(id, PhotoEdit::AddTag(label));
    }

    /// Takes the tag `label` names off the photo. A published photo is published again.
    pub fn remove_tag(&self, id: PhotoId, label: String) {
        self.edit(id, PhotoEdit::RemoveTag(label));
    }

    /// Makes the album titled `title`, with `photos` after its own, or adds them to the album
    /// that has the title in any spelling. See [`crate::albums::clean_album_title`] for what
    /// is kept; a title it refuses changes nothing.
    pub fn create_album(&self, title: String, photos: Vec<PhotoId>) {
        self.album_edit(AlbumEdit::Create { title, photos });
    }

    /// Gives the album a new title. A title another album has changes nothing.
    pub fn rename_album(&self, album: i64, title: String) {
        self.album_edit(AlbumEdit::Rename { album, title });
    }

    /// Deletes the album, here and on the server. Its photos stay.
    pub fn delete_album(&self, album: i64) {
        self.album_edit(AlbumEdit::Delete { album });
    }

    /// Puts each photo the album lacks last, in the given order.
    pub fn add_to_album(&self, album: i64, photos: Vec<PhotoId>) {
        self.album_edit(AlbumEdit::Add { album, photos });
    }

    pub fn remove_from_album(&self, album: i64, photos: Vec<PhotoId>) {
        self.album_edit(AlbumEdit::Remove { album, photos });
    }

    /// Moves the photo `delta` places in the album: back when negative, never past either end.
    pub fn move_in_album(&self, album: i64, photo: PhotoId, delta: isize) {
        self.album_edit(AlbumEdit::Move {
            album,
            photo,
            delta,
        });
    }

    /// Moves the photo to `index` in the album, or last when the album is shorter.
    pub fn move_in_album_to(&self, album: i64, photo: PhotoId, index: usize) {
        self.album_edit(AlbumEdit::MoveTo {
            album,
            photo,
            index,
        });
    }

    /// Sends each album whose last sync failed again.
    pub fn retry_albums(&self) {
        self.shared.queue().retry_albums();
        self.shared.wake.notify_all();
    }

    /// Albums present when the library was opened, by title without case. Each change since
    /// arrives as [`Event::AlbumsChanged`].
    pub fn albums(&self) -> &[AlbumRecord] {
        &self.albums
    }

    fn album_edit(&self, edit: AlbumEdit) {
        self.unended_edits.fetch_add(1, Ordering::Relaxed);
        self.shared.queue().album_edit(edit);
        self.shared.wake.notify_all();
    }

    fn edit(&self, id: PhotoId, edit: PhotoEdit) {
        self.unended_edits.fetch_add(1, Ordering::Relaxed);
        self.shared.queue().edit(id, edit);
        self.shared.wake.notify_all();
    }

    /// Whether a change to words, tags or albums has an [`Event::EditEnded`] still to receive.
    pub fn is_saving(&self) -> bool {
        self.unended_edits.load(Ordering::Relaxed) > 0
    }

    /// Leaves everything but changes to words, tags and albums in the queue, while a quit waits
    /// for those, or takes it up again. A job already running finishes; a scan starts over.
    pub fn only_edits(&self, only: bool) {
        self.shared.queue().only_edits = only;
        self.shared.wake.notify_all();
    }

    fn received(&self, event: Event) -> Event {
        if let Event::EditEnded { .. } = event {
            self.unended_edits.fetch_sub(1, Ordering::Relaxed);
        }
        event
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
        self.shared.queue().import(request);
        self.shared.wake.notify_all();
    }

    /// Requests the large preview. A newer request replaces an older pending one.
    pub fn request_preview(&self, id: &PhotoId) {
        self.shared.queue().ask_preview(id.clone());
        self.shared.wake.notify_all();
    }

    /// Imports every file in the failure list again.
    pub fn retry_failures(&self) {
        self.shared.queue().retry_failures();
        self.shared.wake.notify_all();
    }

    /// Empties the failure list and deletes the failed copies the app made.
    pub fn clear_failures(&self) {
        self.shared.queue().clear_failures();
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
        self.receiver
            .recv_timeout(timeout)
            .map(|event| self.received(event))
    }

    pub fn try_recv(&self) -> Result<Event, TryRecvError> {
        let received = match self.receiver.try_recv() {
            // Rearm, then look once more: an event sent before the rearm saw the old wake and
            // didn't call the waker, so it must be read now.
            Err(TryRecvError::Empty) => {
                self.wake.pending.store(false, Ordering::Release);
                self.receiver.try_recv()
            }
            received => received,
        };
        received.map(|event| self.received(event))
    }
}

/// Waits for the background job that runs and for every change to words, tags and albums, so
/// each one is in the catalog. Imports and renditions still queued are left.
impl Drop for Library {
    fn drop(&mut self) {
        self.shared.queue().stopped = true;
        self.shared.wake.notify_all();
        // The lane may be waiting to send into a full channel: closing it lets the lane go on.
        self.receiver = mpsc::channel().1;
        if let Some(background) = self.background.take() {
            let _ = background.join();
        }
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
