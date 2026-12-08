//! When the window sleeps. Library events and finished decodes call the window's waker, so a
//! window with nothing on a clock asks for no timed wake: an open window at rest costs nothing.

use super::{scene, window};

#[test]
fn a_window_at_rest_asks_for_no_timed_wake() {
    // A grid at rest, a viewer whose rendition is still being made, an import underway, and a
    // rendition that failed: each waits on the library or a decode, which wake the window.
    for name in ["grid", "viewer-loading", "importing", "viewer-failed"] {
        let rt = window(scene(name));
        assert_eq!(rt.wake_deadline(), None, "{name} asked for a timed wake");
    }
}

#[test]
fn the_performance_panel_still_rereads_on_its_clock() {
    let mut rt = window(scene("grid"));
    rt.update(|gallery, _| gallery.toggle_performance());
    rt.frame(1.0 / 60.0);
    assert!(
        rt.wake_deadline().is_some(),
        "the panel's line goes stale without its quarter-second read"
    );
}
