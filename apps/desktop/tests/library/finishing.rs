//! How an import ends: an empty one, a failed app-owned copy, and the wakes the window gets.

use super::*;

#[test]
fn an_import_that_finds_no_jpegs_still_finishes() {
    let temp = tempfile::tempdir().unwrap();
    let empty = temp.path().join("empty-folder");
    std::fs::create_dir_all(&empty).unwrap();
    std::fs::write(empty.join("notes.txt"), b"no photos here").unwrap();
    let library = open(&temp.path().join("library"));

    library.import(vec![empty]);

    let deadline = Instant::now() + Duration::from_secs(3);
    let summary = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match library.recv_timeout(remaining) {
            Ok(Event::ImportFinished { summary }) => break summary,
            Ok(_) => {}
            Err(_) => panic!("the import never reported that it finished"),
        }
    };
    assert_eq!(summary, ImportSummary::default());
}

fn wait_for_finish(library: &Library) -> (Vec<ImportOutcome>, ImportSummary) {
    let mut outcomes = Vec::new();
    loop {
        match library.recv_timeout(TIMEOUT).expect("import stalled") {
            Event::Imported { outcome, .. } => outcomes.push(outcome),
            Event::ImportFinished { summary } => return (outcomes, summary),
            _ => {}
        }
    }
}

#[test]
fn a_failed_app_owned_copy_can_be_retried_and_is_deleted_only_when_cleared() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("library");
    let session = temp.path().join("imports/session-1");
    let copy = session.join("photo-000000.jpg");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(&copy, b"a conversion that was cut short").unwrap();

    let library = open(&root);
    library.import_copies(vec![copy.clone()]);
    let (_, summary) = wait_for_finish(&library);
    assert_eq!(summary.failed, 1);
    assert!(copy.exists(), "a failed copy stays, so a retry can read it");
    drop(library);

    let reopened = open(&root);
    assert_eq!(
        reopened.failures().len(),
        1,
        "the failure survives a restart"
    );
    solid(&copy, 60, 40, [10, 30, 90]);
    reopened.retry_failures();
    let (outcomes, summary) = wait_for_finish(&reopened);
    assert_eq!(summary.added, 1, "{outcomes:?}");
    drop(reopened);

    let other = session.join("photo-000001.jpg");
    std::fs::write(&other, b"also cut short").unwrap();
    let library = open(&root);
    library.import_copies(vec![other.clone()]);
    wait_for_finish(&library);
    library.clear_failures();
    while !matches!(
        library.recv_timeout(TIMEOUT).unwrap(),
        Event::FailuresCleared
    ) {}
    assert!(!other.exists(), "clearing the list deletes the unused copy");
    assert!(copy.exists(), "the imported copy is the photo's original");
}

/// Imports `source` and reads its events only after a wake, as the window does: each wake
/// reads until the channel is empty. Returns the wake count when the import finished.
fn import_on_wakes(library: &Library, wakes: &AtomicUsize, source: &Path) -> usize {
    let mut seen = wakes.load(Ordering::SeqCst);
    library.import(vec![source.to_path_buf()]);
    let deadline = Instant::now() + TIMEOUT;
    loop {
        assert!(
            Instant::now() < deadline,
            "no wake came for the import's events"
        );
        let now = wakes.load(Ordering::SeqCst);
        if now == seen {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        seen = now;
        let mut finished = false;
        while let Ok(event) = library.try_recv() {
            finished |= matches!(event, Event::ImportFinished { .. });
        }
        if finished {
            return seen;
        }
    }
}

#[test]
fn library_events_wake_the_receiver_again_after_it_empties_the_channel() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first.jpg");
    let second = temp.path().join("second.jpg");
    solid(&first, 600, 400, [200, 40, 40]);
    solid(&second, 600, 400, [40, 200, 40]);
    let library = open(&temp.path().join("library"));
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    library.set_waker(Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        1,
        "setting the waker wakes once, for events sent before it"
    );
    // The window reads on that wake, which finds the channel empty and rearms the wake.
    assert!(library.try_recv().is_err());
    let after_first = import_on_wakes(&library, &wakes, &first);
    let after_second = import_on_wakes(&library, &wakes, &second);
    assert!(after_second > after_first);
}
