//! The pictures the window draws: the grid's thumbnails for the rows in view, and the focused
//! photo's large rendition for the inspector and the viewer. Each is decoded into a bounded set
//! of slots, a few at a time.

use super::{Gallery, Thumbnail};
use crate::{
    PhotoId,
    ui::{demo, images::ImageSlots, service::Backend},
};
use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

const THUMBNAIL_CACHE_LIMIT: usize = 160;
const BENCHMARK_THUMBNAIL_CACHE_LIMIT: usize = 64;
const THUMBNAIL_DECODES: usize = 4;
const PREVIEW_CACHE_LIMIT: usize = 2;
const PREVIEW_DECODES: usize = 1;
/// Rows of thumbnails decoded beyond the visible ones, each side.
const OVERSCAN_ROWS: usize = 1;

/// The large rendition of the focused photo.
pub(in crate::ui) struct Preview {
    pub(in crate::ui) id: PhotoId,
    pub(in crate::ui) image: Option<Arc<Path>>,
    pub(in crate::ui) error: Option<String>,
}

/// The focused photo's large rendition, and the decoded ones the view draws.
pub(in crate::ui) struct Previews {
    pub(in crate::ui) current: Option<Preview>,
    pub(in crate::ui) images: ImageSlots,
}

impl Default for Previews {
    fn default() -> Self {
        Self {
            current: None,
            images: ImageSlots::new(PREVIEW_CACHE_LIMIT, PREVIEW_DECODES),
        }
    }
}

/// The grid's decoded thumbnails. A benchmark keeps fewer, as `benchmark.py` measured.
pub(super) fn thumbnail_slots(benchmarking: bool) -> ImageSlots {
    let limit = if benchmarking {
        BENCHMARK_THUMBNAIL_CACHE_LIMIT
    } else {
        THUMBNAIL_CACHE_LIMIT
    };
    ImageSlots::new(limit, THUMBNAIL_DECODES)
}

impl Gallery {
    pub(in crate::ui) fn request_preview(&mut self) {
        let Some(id) = self.focus().cloned() else {
            return;
        };
        let image = match &self.backend {
            Backend::Demo(_) => Some(demo::preview_path(&id)),
            backend => {
                let Some(library) = backend.library() else {
                    return;
                };
                library.request_preview(&id);
                None
            }
        };
        self.previews.current = Some(Preview {
            id,
            image,
            error: None,
        });
        if let Some(benchmark) = &mut self.benchmark {
            benchmark.preview_requested();
        }
        if let Backend::Demo(_) = self.backend {
            demo::decode(self);
        }
    }

    pub(super) fn preview_ready(&mut self, id: &PhotoId, path: PathBuf, cache_hit: bool) {
        let index = self.focused_position();
        let Some(preview) = self
            .previews
            .current
            .as_mut()
            .filter(|preview| &preview.id == id)
        else {
            return;
        };
        let path: Arc<Path> = path.into();
        preview.image = Some(path.clone());
        if let (Some(benchmark), Some(index)) = (&mut self.benchmark, index) {
            benchmark.preview_ready(index, cache_hit);
        }
        if let Some(cache) = &self.images {
            self.previews.images.request(cache, &path);
        }
        // A repeated preview is already decoded, so it never settles again.
        if self.previews.images.pixels(&path).is_some()
            && let Some(benchmark) = &mut self.benchmark
            && benchmark.awaiting_decode()
        {
            benchmark.preview_decoded(true);
        }
    }

    pub(super) fn preview_failed(&mut self, id: &PhotoId, message: String) {
        let Some(preview) = self
            .previews
            .current
            .as_mut()
            .filter(|preview| &preview.id == id)
        else {
            return;
        };
        preview.error = Some(message);
        if let Some(benchmark) = &mut self.benchmark {
            benchmark.preview_failed();
        }
    }

    pub(in crate::ui) fn set_visible_rows(&mut self, rows: Range<usize>) {
        self.visible_rows = rows;
        self.request_visible();
    }

    /// Starts decodes for the visible rows' thumbnails and the preview.
    pub(super) fn request_visible(&mut self) {
        let Some(cache) = &self.images else {
            return;
        };
        let columns = self.layout().columns;
        let start = self.visible_rows.start.saturating_sub(OVERSCAN_ROWS) * columns;
        let end = ((self.visible_rows.end + OVERSCAN_ROWS) * columns).min(self.shown_len());
        for position in start..end {
            let Some(index) = self.shown_index(position) else {
                break;
            };
            if let Thumbnail::Ready(path) = &self.photos[index].thumbnail
                && !self.thumbnails.request(cache, path)
            {
                break;
            }
        }
        if let Some(path) = self
            .previews
            .current
            .as_ref()
            .and_then(|preview| preview.image.clone())
        {
            self.previews.images.request(cache, &path);
        }
    }

    /// Settles finished decodes. Returns whether any finished.
    pub(super) fn settle_images(&mut self) -> bool {
        let thumbnails = self.thumbnails.settle();
        let previews = self.previews.images.settle();
        let current = self
            .previews
            .current
            .as_ref()
            .and_then(|preview| preview.image.clone());
        for (path, decoded) in &previews {
            if current.as_ref() == Some(path)
                && let Some(benchmark) = &mut self.benchmark
                && benchmark.awaiting_decode()
            {
                benchmark.preview_decoded(*decoded);
            }
        }
        let settled = !thumbnails.is_empty() || !previews.is_empty();
        if settled {
            // A finished decode frees a slot for a tile that had to wait.
            self.request_visible();
        }
        settled
    }
}
