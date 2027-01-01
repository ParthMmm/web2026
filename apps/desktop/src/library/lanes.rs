//! What the two worker lanes run: scans, imports, renditions and the film-metadata backfill.

use super::{
    Shared, albums,
    events::{Event, EventSender, ImportOutcome},
    publish,
    queue::{ImportRequest, Job, PendingSource, Queue},
    transfer, upload,
};
use crate::{
    catalog::{DerivativeRecord, NewPhoto, PhotoId, SourceStamp},
    derivative::{self, DerivativeSize, RECIPE_VERSION},
    metadata::{SourceExif, read_source_exif_reader},
};
use anyhow::{Context, Result};
use std::{
    fs,
    io::{BufReader, Seek},
    ops::ControlFlow,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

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

pub(super) fn run_background(shared: &Shared, sender: &EventSender) {
    loop {
        let job = {
            let mut queue = shared.queue();
            loop {
                if queue.leaves_other_work() {
                    // The window shows these changes as saved, so they are kept first.
                    if let Some(job) = queue.next_edit() {
                        break job;
                    }
                    if queue.stopped {
                        return;
                    }
                } else if !queue.preview_busy()
                    && let Some(job) = queue.next_background_job(shared.prepare_web_sizes)
                {
                    break job;
                }
                queue = shared
                    .wake
                    .wait(queue)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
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
                        queue.import(ImportRequest { inputs, owned });
                    }
                }
                Vec::new()
            }
            Job::Ask(requests) => transfer::ask(shared, requests),
            Job::Edit(id, edit) => publish::edit(shared, &id, edit),
            Job::Album(edit) => albums::edit(shared, edit),
            Job::RetryAlbums => {
                let mut events = albums::retry(shared);
                events.extend(albums::changed(shared));
                events
            }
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
                if shared.queue().film_metadata_done() {
                    events.push(Event::FilmMetadataFinished);
                }
                events
            }
        };
        for event in events {
            // Nobody reads events once the library closes; the next turn ends the lane.
            if sender.send(event).is_err() {
                break;
            }
        }
    }
}

pub(super) fn run_interactive(shared: &Shared, sender: &EventSender) {
    loop {
        let id = {
            let mut queue = shared.queue();
            loop {
                if queue.stopped {
                    return;
                }
                if !queue.only_edits
                    && let Some(id) = queue.take_preview()
                {
                    break id;
                }
                queue = shared
                    .wake
                    .wait(queue)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        let event = derivative_event(shared, id, DerivativeSize::Desktop);
        shared.queue().preview_made();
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
        match collect_jpegs(shared, input, &mut found) {
            Ok(ControlFlow::Continue(())) => {}
            Ok(ControlFlow::Break(())) => {
                shared.queue().scan_again(request);
                return Vec::new();
            }
            Err(error) => failed.push((input.clone(), format!("{error:#}"))),
        }
    }
    found.sort();
    found.dedup();
    let mut queue = shared.queue();
    queue.add_sources(found, request.owned, failed.len());
    for (input, message) in failed {
        let _ = shared
            .catalog()
            .record_failure(&input, &message, request.owned);
        let outcome = ImportOutcome::Failed(message);
        let (processed, total) = queue.count(&outcome);
        events.push(Event::Imported {
            source: input,
            outcome,
            processed,
            total,
            elapsed: Duration::ZERO,
        });
    }
    let (processed, total) = queue.progress();
    events.push(Event::ImportProgress { processed, total });
    events.extend(finish_if_idle(&mut queue));
    events
}

fn finish_if_idle(queue: &mut Queue) -> Option<Event> {
    queue
        .finish_if_idle()
        .map(|summary| Event::ImportFinished { summary })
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
            queue.make_web_size(photo.id.clone(), size);
        }
    }
    let mut queue = shared.queue();
    let (processed, total) = queue.count(&outcome);
    events.push(Event::Imported {
        source: source.path,
        outcome,
        processed,
        total,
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
    let (grid_width, grid_height) =
        derivative::render(&shared.vips, path, &grid, DerivativeSize::Grid)?;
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
    let (width, height) = derivative::render(&shared.vips, source, &output, DerivativeSize::Grid)?;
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

pub(super) fn ensure_derivative(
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
    let (width, height) = derivative::render(&shared.vips, &photo.source, &output, size)?;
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
pub(super) fn ensure_unchanged(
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

/// Adds the JPEGs at `path` to `sources`. Breaks off when a quit waits for this scan.
fn collect_jpegs(
    shared: &Shared,
    path: &Path,
    sources: &mut Vec<PathBuf>,
) -> Result<ControlFlow<()>> {
    if shared.queue().leaves_other_work() {
        return Ok(ControlFlow::Break(()));
    }
    let metadata =
        fs::symlink_metadata(path).with_context(|| format!("Couldn't read {}", path.display()))?;
    if metadata.file_type().is_symlink() {
        return Ok(ControlFlow::Continue(()));
    }
    if metadata.is_dir() {
        let skipped = path
            .extension()
            .is_some_and(|extension| extension == "photoslibrary" || extension == "photolibrary")
            || path
                .file_name()
                .is_some_and(|name| name == "Photo Booth Library");
        if skipped {
            return Ok(ControlFlow::Continue(()));
        }
        let entries = fs::read_dir(path)
            .with_context(|| format!("Couldn't open folder {}", path.display()))?;
        for entry in entries {
            if collect_jpegs(shared, &entry?.path(), sources)?.is_break() {
                return Ok(ControlFlow::Break(()));
            }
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
    Ok(ControlFlow::Continue(()))
}

#[cfg(all(test, feature = "vips"))]
mod tests {
    use super::*;
    use crate::{Library, LibraryOptions};

    #[test]
    fn a_scan_a_quit_cuts_short_starts_over_when_the_quit_is_called_off() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("folder");
        fs::create_dir_all(&folder).unwrap();
        image::RgbImage::new(60, 40)
            .save(folder.join("photo.jpg"))
            .unwrap();
        let library = Library::open(LibraryOptions::new(temp.path().join("library"))).unwrap();
        library.only_edits(true);
        let request = ImportRequest {
            inputs: vec![folder],
            owned: false,
        };
        assert!(scan(&library.shared, request).is_empty());

        library.only_edits(false);
        loop {
            let event = library.recv_timeout(Duration::from_secs(30)).unwrap();
            if let Event::ImportFinished { summary } = event {
                assert_eq!(summary.added, 1);
                break;
            }
        }
    }
    #[test]
    fn a_preview_asked_for_stays_queued_while_a_quit_waits() {
        let temp = tempfile::tempdir().unwrap();
        let photo = temp.path().join("photo.jpg");
        image::RgbImage::new(60, 40).save(&photo).unwrap();
        let library = Library::open(LibraryOptions::new(temp.path().join("library"))).unwrap();
        let until = |done: &dyn Fn(&Event) -> bool| {
            while !done(&library.recv_timeout(Duration::from_secs(30)).unwrap()) {}
        };
        library.import(vec![photo]);
        until(&|event| matches!(event, Event::ImportFinished { .. }));
        let id = library.current_photos().unwrap()[0].id.clone();

        library.only_edits(true);
        library.request_preview(&id);
        library.add_tag(id.clone(), "Harbour".into());
        until(&|event| matches!(event, Event::EditEnded { .. }));
        {
            let mut queue = library.shared.queue();
            assert_eq!(queue.take_preview(), Some(id.clone()));
            queue.preview_made();
            queue.ask_preview(id);
        }

        library.only_edits(false);
        until(&|event| {
            matches!(
                event,
                Event::Ready {
                    size: DerivativeSize::Desktop,
                    ..
                }
            )
        });
    }
}
