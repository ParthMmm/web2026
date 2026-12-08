//! A benchmark run (`PHOTO_BENCH_SECONDS`): each `poll` steps its scripted scroll and preview
//! requests, and the last one prints the report `benchmark.py` reads and quits.

use super::{Gallery, Thumbnail};
use crate::ui::benchmark::Totals;
use rune::Tx;
use std::time::Duration;

const WAITING_POLL: Duration = Duration::from_millis(16);

impl Gallery {
    /// Advances the benchmark script. Returns whether it moved anything.
    pub(super) fn step_benchmark(&mut self, tx: &mut Tx) -> bool {
        if self.benchmark.is_none() {
            return false;
        }
        let row_height = self.layout().row_height();
        let photos = self.photos.len();
        let Some(benchmark) = &mut self.benchmark else {
            return false;
        };
        benchmark.record_poll();
        if let Some(remaining) = benchmark.remaining() {
            // Completion must not depend on another frame: a covered window
            // stops drawing, but its wakes still run.
            tx.wake_after(remaining);
        } else {
            self.finish_benchmark(tx);
            return false;
        }
        let Some(benchmark) = &mut self.benchmark else {
            return false;
        };
        let Some(step) = benchmark.step(photos) else {
            // No photo to scroll to yet. Poll at the display's pace anyway: the report's poll
            // gaps measure the window, not the wait for the first photo.
            tx.wake_after(WAITING_POLL);
            return false;
        };
        #[allow(clippy::cast_precision_loss)]
        tx.scroll_to_y(
            crate::ui::view::GRID_KEY,
            step.scroll_row as f32 * row_height,
        );
        if let Some(index) = step.preview_index
            && let Some(photo) = self.photos.get(index)
        {
            // Every scripted request counts, even when it repeats a selection.
            self.selection.select(photo.record.id.clone());
            self.request_preview();
        }
        // Sustained frame demand: ask for the next frame now.
        tx.wake_after(Duration::ZERO);
        true
    }

    pub(super) fn finish_benchmark(&mut self, tx: &mut Tx) {
        let Some(benchmark) = self.benchmark.take() else {
            return;
        };
        let totals = Totals {
            photos: self.photos.len(),
            thumbnails_completed: self
                .photos
                .iter()
                .filter(|photo| matches!(photo.thumbnail, Thumbnail::Ready(_)))
                .count(),
            failed: self.imports.session_failures()
                + self
                    .photos
                    .iter()
                    .filter(|photo| matches!(photo.thumbnail, Thumbnail::Failed))
                    .count(),
            uploads: self.upload_totals(),
        };
        let frames = self.performance.frames.borrow_mut().stop_recording();
        let report = benchmark.report(&totals, &frames, &self.thumbnails, &self.previews.images);
        println!("{report}");
        tx.quit();
    }
}
