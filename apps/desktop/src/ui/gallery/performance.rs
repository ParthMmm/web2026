//! The performance panel: frames drawn in the last second and the slowest one's CPU time,
//! read from the window's frame log every quarter second while the panel shows.

use super::Gallery;
use crate::ui::frames::FrameLog;
use rune::Tx;
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

const PERFORMANCE_REFRESH: Duration = Duration::from_millis(250);

pub(in crate::ui) struct Performance {
    /// The panel's line while it shows.
    pub(in crate::ui) line: Option<PerformanceLine>,
    /// What `App::on_frame_encoded` records, shared with that hook.
    pub(in crate::ui) frames: Rc<RefCell<FrameLog>>,
}

impl Performance {
    pub(super) fn new(frames: Rc<RefCell<FrameLog>>) -> Self {
        Self { line: None, frames }
    }
}

/// The performance panel's line, and when `poll` last read it from the
/// frame log.
pub(in crate::ui) struct PerformanceLine {
    pub(in crate::ui) text: String,
    read_at: Instant,
}

impl Gallery {
    pub(in crate::ui) fn toggle_performance(&mut self) {
        if self.performance.line.take().is_none() {
            self.refresh_performance();
        }
    }

    /// Rereads the panel's line when it is due, and asks for the next read. Returns whether
    /// the line changed.
    pub(super) fn poll_performance(&mut self, tx: &mut Tx) -> bool {
        let Some(line) = &self.performance.line else {
            return false;
        };
        let due = line.read_at.elapsed() >= PERFORMANCE_REFRESH;
        let changed = due && self.refresh_performance();
        tx.wake_after(PERFORMANCE_REFRESH);
        changed
    }

    /// Rereads the frame log into the panel's line. Returns whether it changed.
    fn refresh_performance(&mut self) -> bool {
        let read_at = Instant::now();
        let text = self
            .performance
            .frames
            .borrow()
            .last_second(read_at)
            .map_or_else(
                || "Idle: no frames in the last second".to_owned(),
                |(frames, slowest)| format!("{frames} frames/s · slowest {slowest:.1} ms CPU"),
            );
        let changed = self
            .performance
            .line
            .as_ref()
            .is_none_or(|line| line.text != text);
        self.performance.line = Some(PerformanceLine { text, read_at });
        changed
    }
}
