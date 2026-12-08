//! The window's cloud actions: Upload, Cancel, Publish, Unpublish and Retry for the selected
//! photos or for every photo, each photo's state as the library reports it, and the words the
//! status bar says about an upload run, each publish, and a refused owner token.

use super::{Gallery, Overlay};
use crate::ui::benchmark::UploadTotals;
use crate::{
    PhotoId,
    api::Connection,
    cloud::{CloudFailure, CloudState, CloudStep},
    ui::format,
};

/// What the window knows about the photo API.
pub(in crate::ui) struct Cloud {
    /// Whether uploads can run, and why not.
    pub(in crate::ui) connection: Connection,
    /// The uploads since the queue was last empty.
    pub(in crate::ui) uploads: Option<UploadRun>,
    /// The photo API refused the owner token, and no call runs until a Retry finds a new one.
    pub(in crate::ui) paused: bool,
}

impl Default for Cloud {
    fn default() -> Self {
        Self {
            connection: Connection::NotConnected {
                reason: "Opening the library".into(),
            },
            uploads: None,
            paused: false,
        }
    }
}

/// Uploads since the queue was last empty, for the status bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::ui) struct UploadRun {
    pub(in crate::ui) total: usize,
    pub(in crate::ui) drafts: usize,
    pub(in crate::ui) failed: usize,
}

impl UploadRun {
    pub(in crate::ui) fn finished(&self) -> usize {
        self.drafts + self.failed
    }
}

impl Gallery {
    pub(in crate::ui) fn is_connected(&self) -> bool {
        matches!(self.cloud.connection, Connection::Connected { .. })
    }

    /// Uploads each selected photo that is only in the library, or retries its upload. The
    /// other selected photos are skipped.
    pub(in crate::ui) fn upload_selected(&mut self) {
        self.ask_selected(CloudStep::Upload);
    }

    /// Publishes each selected draft, or retries its publish. Any unsaved words are saved
    /// first, so the publish carries them.
    pub(in crate::ui) fn publish_selected(&mut self) {
        self.save_words();
        self.ask_selected(CloudStep::Publish);
    }

    /// Takes each selected published photo out of the public gallery, or retries its unpublish.
    pub(in crate::ui) fn unpublish_selected(&mut self) {
        self.ask_selected(CloudStep::Unpublish);
    }

    /// Runs again, for each selected photo, the step that stopped, when a retry can help.
    pub(in crate::ui) fn retry_selected(&mut self) {
        let retries = self
            .selected_photos()
            .filter_map(|photo| Some((photo.record.cloud.retry()?, photo.record.id.clone())))
            .collect();
        self.ask_each(retries);
    }

    /// How many selected photos `step` can start from; a command is on when any can.
    pub(in crate::ui) fn selected_for(&self, step: CloudStep) -> usize {
        self.selected_photos()
            .filter(|photo| photo.record.cloud.start(step).is_some())
            .count()
    }

    /// How many selected photos a Retry can help.
    pub(in crate::ui) fn selected_retries(&self) -> usize {
        self.selected_photos()
            .filter(|photo| photo.record.cloud.retry().is_some())
            .count()
    }

    /// How many selected photos are queued or uploading, so a Cancel can stop them.
    pub(in crate::ui) fn selected_uploads(&self) -> usize {
        self.selected_photos()
            .filter(|photo| photo.record.cloud.is_pending())
            .count()
    }

    /// Stops the upload of each selected photo that is queued or uploading.
    pub(in crate::ui) fn cancel_selected(&mut self) {
        let ids = self
            .selected_photos()
            .map(|photo| photo.record.id.clone())
            .collect();
        self.cancel(ids);
    }

    /// Stops every queued or uploading photo's upload.
    pub(in crate::ui) fn cancel_all(&mut self) {
        let ids = self
            .photos
            .iter()
            .map(|photo| photo.record.id.clone())
            .collect();
        self.cancel(ids);
    }

    /// Hands the queued or uploading photos among `ids` to the library to cancel, and shows
    /// each one only in the library at once. The demo library changes nothing.
    fn cancel(&mut self, ids: Vec<PhotoId>) {
        let Some(library) = self.backend.library() else {
            return;
        };
        let pending: Vec<(PhotoId, String)> = ids
            .into_iter()
            .filter_map(|id| {
                let photo = self.photos.iter().find(|photo| photo.record.id == id)?;
                photo
                    .record
                    .cloud
                    .is_pending()
                    .then(|| (id, photo.record.file_name()))
            })
            .collect();
        let Some((_, name)) = pending.first() else {
            return;
        };
        let words = format::cancelled(pending.len(), name);
        library.cancel(pending.iter().map(|(id, _)| id.clone()).collect());
        for (id, _) in pending {
            self.cloud_changed(&id, CloudState::Local);
        }
        self.set_status(words);
    }

    /// Uploads every photo that is only in the library, and retries the failed uploads a retry
    /// can help.
    pub(in crate::ui) fn upload_all(&mut self) {
        let ids = self
            .photos
            .iter()
            .map(|photo| photo.record.id.clone())
            .collect();
        self.ask(CloudStep::Upload, ids);
    }

    /// A benchmark run that uploads each photo as it lands.
    pub(super) fn benchmark_uploads(&self) -> bool {
        self.benchmark
            .as_ref()
            .is_some_and(super::Benchmark::uploads)
    }

    /// Uploads a photo that just landed, when the benchmark run asks for uploads.
    pub(super) fn benchmark_upload(&mut self, id: PhotoId) {
        if self.benchmark_uploads() {
            self.ask(CloudStep::Upload, vec![id]);
        }
    }

    /// Where each photo's upload stands, for the benchmark report.
    pub(in crate::ui) fn upload_totals(&self) -> UploadTotals {
        let mut totals = UploadTotals::default();
        for photo in &self.photos {
            let state = &photo.record.cloud;
            let count = match state {
                CloudState::Local => &mut totals.local,
                CloudState::Failed { .. } => &mut totals.failed,
                _ if state.is_pending() => &mut totals.pending,
                _ => &mut totals.in_cloud,
            };
            *count += 1;
        }
        totals
    }

    /// Retries every failure a retry can help, each with the step it needs.
    pub(in crate::ui) fn retry_cloud(&mut self) {
        let retries = self
            .cloud_failures()
            .filter_map(|(id, state)| Some((state.retry()?, id.clone())))
            .collect();
        self.ask_each(retries);
        if let Some(library) = self.backend.library() {
            library.retry_albums();
        }
        self.close_overlay();
    }

    /// Asks for each retry with the step it needs.
    fn ask_each(&mut self, retries: Vec<(CloudStep, PhotoId)>) {
        for step in CloudStep::ALL {
            let ids = retries
                .iter()
                .filter(|(wanted, _)| *wanted == step)
                .map(|(_, id)| id.clone())
                .collect();
            self.ask(step, ids);
        }
    }

    pub(in crate::ui) fn open_cloud_failures(&mut self) {
        self.overlay = Overlay::CloudFailures;
    }

    /// Photos whose cloud work stopped, with their failed state, in grid order.
    pub(in crate::ui) fn cloud_failures(&self) -> impl Iterator<Item = (&PhotoId, &CloudState)> {
        self.photos
            .iter()
            .filter(|photo| matches!(photo.record.cloud, CloudState::Failed { .. }))
            .map(|photo| (&photo.record.id, &photo.record.cloud))
    }

    fn ask_selected(&mut self, step: CloudStep) {
        let selected = self.selected_ids();
        self.ask(step, selected);
    }

    /// Hands the photos among `ids` that can take `step` to the library. The library writes
    /// the new state to the catalog before any call; the gallery shows it at once.
    fn ask(&mut self, step: CloudStep, ids: Vec<PhotoId>) {
        let Some(library) = self.backend.library() else {
            return;
        };
        if !self.is_connected() {
            return;
        }
        let started: Vec<(PhotoId, CloudState)> = ids
            .into_iter()
            .filter_map(|id| {
                let photo = self.photos.iter().find(|photo| photo.record.id == id)?;
                let next = photo.record.cloud.start(step)?;
                Some((id, next))
            })
            .collect();
        let ids: Vec<PhotoId> = started.iter().map(|(id, _)| id.clone()).collect();
        match step {
            CloudStep::Upload => library.upload(ids),
            CloudStep::Publish => library.publish(ids),
            CloudStep::Unpublish => library.unpublish(ids),
        }
        for (id, state) in started {
            self.cloud_changed(&id, state);
        }
    }

    /// An upload sent files and the server holds the photo now. The benchmark counts it; a
    /// photo the server already held reports no transfer, so it never counts.
    pub(in crate::ui) fn upload_transferred(&mut self) {
        if let Some(benchmark) = &mut self.benchmark {
            benchmark.upload_transferred();
        }
    }

    /// Applies a photo's new cloud state. Uploads count in the run, and when nothing is left
    /// to upload, the status bar says how the run ended. A publish or unpublish that ends says
    /// so in the status bar.
    pub(in crate::ui) fn cloud_changed(&mut self, id: &PhotoId, state: CloudState) {
        let Some(photo) = self.photos.iter_mut().find(|photo| &photo.record.id == id) else {
            return;
        };
        let was_pending = photo.record.cloud.is_pending();
        let now_pending = state.is_pending();
        let run = self.cloud.uploads.get_or_insert_default();
        if !was_pending && now_pending {
            run.total += 1;
        }
        if was_pending && !now_pending {
            match state {
                CloudState::Failed { .. } => run.failed += 1,
                // Cancelled: no longer part of the run.
                CloudState::Local => run.total = run.total.saturating_sub(1),
                _ => run.drafts += 1,
            }
        }
        let name = photo.record.file_name();
        let words = format::publish_outcome(&photo.record.cloud, &state, &name);
        photo.record.cloud = state;
        if let Some(words) = words {
            self.set_status(words);
        }
        self.filter_dirty = true;
        if !self
            .photos
            .iter()
            .any(|photo| photo.record.cloud.is_pending())
            && let Some(run) = self.cloud.uploads.take()
            && run.total > 0
        {
            self.set_status(format::upload_summary(&run));
        }
    }

    /// Says what the check against the server's list found, when there is anything to say.
    pub(in crate::ui) fn cloud_checked(&mut self, corrected: Result<usize, String>) {
        match corrected {
            Ok(0) => {}
            Ok(corrected) => {
                self.set_status(format!(
                    "Matched the photo API: updated {}",
                    format::count(corrected, "photo", "photos")
                ));
            }
            Err(message) => {
                self.set_status(format!("Couldn't compare with the photo API: {message}"))
            }
        }
    }

    /// The API refused the owner token: one photo failed with the reason, and the rest wait.
    pub(in crate::ui) fn cloud_paused(&mut self) {
        self.cloud.paused = true;
        self.set_status("The photo API refused the owner token, so uploads and publishing are paused. Update PHOTO_API_TOKEN or the Keychain item, then retry.");
    }

    pub(in crate::ui) fn cloud_resumed(&mut self) {
        self.cloud.paused = false;
        self.set_status("Resumed uploads and publishing with the new owner token");
    }

    pub(in crate::ui) fn token_unchanged(&mut self) {
        self.set_status("The owner token is the same, so uploads and publishing stay paused. Update PHOTO_API_TOKEN or the Keychain item, then retry.");
    }

    /// Counts the uploads a restart left pending, so the status bar shows them resuming.
    pub(super) fn resume_uploads(&mut self) {
        let pending = self
            .photos
            .iter()
            .filter(|photo| photo.record.cloud.is_pending())
            .count();
        self.cloud.uploads = (pending > 0).then_some(UploadRun {
            total: pending,
            ..UploadRun::default()
        });
    }

    /// How many photos are being published and unpublished, for the status bar.
    pub(in crate::ui) fn publishing(&self) -> (usize, usize) {
        self.photos
            .iter()
            .fold((0, 0), |(publishing, unpublishing), photo| {
                match photo.record.cloud {
                    CloudState::Publishing { .. } => (publishing + 1, unpublishing),
                    CloudState::Unpublishing { .. } => (publishing, unpublishing + 1),
                    _ => (publishing, unpublishing),
                }
            })
    }
}

/// The failure a failed state carries, for the sheet and the inspector.
pub(in crate::ui) fn failure_of(state: &CloudState) -> Option<(&CloudFailure, CloudStep)> {
    match state {
        CloudState::Failed { failure, step, .. } => Some((failure, *step)),
        _ => None,
    }
}
