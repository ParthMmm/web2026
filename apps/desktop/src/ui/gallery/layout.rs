//! The grid's geometry: how many columns fit, each tile's size, which panels show beside it,
//! and the zoom and panel toggles that change them.

use super::Gallery;
use crate::ui::{
    benchmark,
    view::{STATUS_BAR_HEIGHT, TITLE_BAR_HEIGHT},
};

/// Grid geometry. The grid is virtualised by row, so tiles have exact sizes
/// computed here rather than left to flex layout.
pub(in crate::ui) const GRID_GAP: f32 = 6.0;
/// Padding on each side of the grid. Wider than the gap between tiles,
/// because the window edge is a separate group from the next tile.
pub(in crate::ui) const GRID_GUTTER: f32 = 16.0;
/// The smallest tile the grid lays out, at the default zoom.
pub(super) const DEFAULT_TILE_WIDTH: f32 = 168.0;
/// The zoom range, as the smallest width a column may take, and one Zoom In
/// or Zoom Out step.
pub(in crate::ui) const TILE_WIDTH_RANGE: std::ops::RangeInclusive<f32> = 112.0..=360.0;
const TILE_WIDTH_STEP: f32 = 32.0;
/// Square tiles: every photo gets the same weight in the grid, whatever its
/// orientation.
const TILE_ASPECT: f32 = 1.0;
pub(in crate::ui) const INSPECTOR_WIDTH: f32 = 300.0;
const MIN_WIDTH_FOR_INSPECTOR: f32 = 760.0;
pub(in crate::ui) const SIDEBAR_WIDTH: f32 = 232.0;
pub(in crate::ui) const WINDOW_SIZE: (f32, f32) = (1200.0, 820.0);

/// Where the grid sits and how its rows divide, from the last layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) struct GridLayout {
    pub(in crate::ui) columns: usize,
    pub(in crate::ui) tile_width: f32,
    pub(in crate::ui) tile_height: f32,
    pub(in crate::ui) page_rows: usize,
    pub(in crate::ui) show_sidebar: bool,
    pub(in crate::ui) show_inspector: bool,
}

impl Gallery {
    pub(in crate::ui) fn toggle_sidebar(&mut self) {
        self.sidebar_hidden = !self.sidebar_hidden;
        self.layout_changed();
    }

    pub(in crate::ui) fn toggle_inspector(&mut self) {
        self.inspector_hidden = !self.inspector_hidden;
        self.layout_changed();
    }

    /// One Zoom In (`steps` 1) or Zoom Out (-1) step, or several.
    pub(in crate::ui) fn zoom(&mut self, steps: i32) {
        #[allow(clippy::cast_precision_loss)]
        self.set_zoom(self.min_tile_width + steps as f32 * TILE_WIDTH_STEP);
    }

    pub(in crate::ui) fn set_zoom(&mut self, min_tile_width: f32) {
        let width = min_tile_width.clamp(*TILE_WIDTH_RANGE.start(), *TILE_WIDTH_RANGE.end());
        if width != self.min_tile_width {
            self.min_tile_width = width;
            self.layout_changed();
        }
    }

    /// The menu bar names what each View toggle will do next.
    pub(super) fn layout_changed(&mut self) {
        self.update_menu();
    }

    /// Which panels show beside the grid. The benchmark hides the sidebar and keeps the
    /// inspector, as `benchmark.py` measured.
    fn panels(&self) -> (bool, bool) {
        let benchmarking = self.benchmark.is_some();
        let show_sidebar = !benchmarking && !self.sidebar_hidden;
        let show_inspector = benchmarking
            || (!self.inspector_hidden
                && !self.photos.is_empty()
                && self.window_size[0] >= MIN_WIDTH_FOR_INSPECTOR);
        (show_sidebar, show_inspector)
    }

    /// The grid's viewport: the window less the title bar, the status bar and the panels
    /// that show. Computed, not measured, so the frame right after a panel toggle, a zoom or
    /// a resize lays out the grid it will show.
    pub(in crate::ui) fn grid_size(&self) -> [f32; 2] {
        let (show_sidebar, show_inspector) = self.panels();
        let sidebar = if show_sidebar { SIDEBAR_WIDTH } else { 0.0 };
        let inspector = if show_inspector { INSPECTOR_WIDTH } else { 0.0 };
        [
            self.window_size[0] - sidebar - inspector,
            self.window_size[1] - TITLE_BAR_HEIGHT - STATUS_BAR_HEIGHT,
        ]
    }

    /// The grid's geometry for the current window. The benchmark's scripted
    /// scroll assumes a fixed column count, so its geometry stays what
    /// `benchmark.py` measured.
    pub(in crate::ui) fn layout(&self) -> GridLayout {
        let benchmarking = self.benchmark.is_some();
        let (show_sidebar, show_inspector) = self.panels();
        let [grid_width, grid_height] = self.grid_size();
        let min_tile = self.min_tile_width;
        let usable = (grid_width - GRID_GUTTER * 2.0).max(min_tile);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let columns = if benchmarking {
            benchmark::COLUMNS
        } else {
            (((usable + GRID_GAP) / (min_tile + GRID_GAP)).floor() as usize).max(1)
        };
        #[allow(clippy::cast_precision_loss)]
        let tile_width = ((usable - GRID_GAP * (columns - 1) as f32) / columns as f32).floor();
        let tile_height = (tile_width * TILE_ASPECT).floor();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let page_rows = (grid_height / (tile_height + GRID_GAP)).floor() as usize;
        GridLayout {
            columns,
            tile_width,
            tile_height,
            page_rows: page_rows.saturating_sub(1).max(1),
            show_sidebar,
            show_inspector,
        }
    }
}

/// A grid row's key: its first photo's, so a row keeps its key while photos
/// arrive after it. `position` is any photo's place in the grid.
pub(in crate::ui) fn row_key(gallery: &Gallery, position: usize, columns: usize) -> String {
    let first = position - position % columns.max(1);
    gallery.shown(first).map_or_else(
        || format!("row-{first}"),
        |photo| format!("row-{}", photo.key),
    )
}

impl GridLayout {
    pub(in crate::ui) fn row_height(&self) -> f32 {
        self.tile_height + GRID_GAP
    }
}
