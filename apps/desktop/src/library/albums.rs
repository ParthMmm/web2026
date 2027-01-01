//! Albums: the owner's changes, which the background lane writes to the catalog, and the sync
//! that sends each album to the photo API on a transfer lane. A sync sends the album's title,
//! members and order, and never uploads or publishes a photo: a member the server doesn't hold
//! yet joins the server album once its upload finishes.

use super::{Event, EventSender, Queue, Shared, transfer};
use crate::{
    albums::{AlbumSync, append_photos, clean_album_title, move_photo, move_photo_to},
    api::{Api, CallError},
    catalog::{AlbumToSync, Catalog, PhotoId},
    cloud::{CloudFailure, CloudId},
};
use anyhow::Result;
use std::time::Instant;

/// A change the owner made to the albums, not yet in the catalog.
pub(super) enum AlbumEdit {
    Create {
        title: String,
        photos: Vec<PhotoId>,
    },
    Rename {
        album: i64,
        title: String,
    },
    Delete {
        album: i64,
    },
    Add {
        album: i64,
        photos: Vec<PhotoId>,
    },
    Remove {
        album: i64,
        photos: Vec<PhotoId>,
    },
    /// Moves the photo `delta` places, stopping at either end.
    Move {
        album: i64,
        photo: PhotoId,
        delta: isize,
    },
    /// Moves the photo to `index`, or last when the album is shorter.
    MoveTo {
        album: i64,
        photo: PhotoId,
        index: usize,
    },
    /// Syncs each album whose last sync failed again.
    Retry,
}

/// An album with a change to send, waiting for a transfer lane.
pub(super) struct AlbumWork {
    pub(super) album: i64,
    pub(super) due: Instant,
    /// Tries that already failed for a reason that may pass.
    failed_tries: u32,
}

impl AlbumWork {
    pub(super) fn now(album: i64) -> Self {
        Self {
            album,
            due: Instant::now(),
            failed_tries: 0,
        }
    }
}

/// Hands each album to the transfer lanes, once, when the library has a photo API.
pub(super) fn queue(shared: &Shared, albums: impl IntoIterator<Item = i64>) {
    if shared.api.is_none() {
        return;
    }
    let mut queue = shared.queue();
    for album in albums {
        push(&mut queue, album);
    }
    drop(queue);
    shared.wake.notify_all();
}

fn push(queue: &mut Queue, album: i64) {
    if !queue.album_syncs.iter().any(|work| work.album == album) {
        queue.album_syncs.push(AlbumWork::now(album));
    }
}

/// Hands on each album that holds one of the photos, which the server now holds.
pub(super) fn queue_holding(shared: &Shared, photos: &[PhotoId]) {
    let mut albums = Vec::new();
    {
        let catalog = shared.catalog();
        for photo in photos {
            albums.extend(catalog.albums_holding(photo).unwrap_or_default());
        }
    }
    if !albums.is_empty() {
        queue(shared, albums);
    }
}

/// The albums as the catalog holds them now, for the window.
pub(super) fn changed(shared: &Shared) -> Option<Event> {
    let albums = shared.catalog().albums().ok()?;
    Some(Event::AlbumsChanged { albums })
}

/// Writes the change to the catalog, hands the album to a transfer lane, and reports every
/// album, and the change when the catalog can't keep it.
pub(super) fn edit(shared: &Shared, edit: AlbumEdit) -> Vec<Event> {
    if let AlbumEdit::Retry = edit {
        let mut events = retry(shared);
        events.extend(changed(shared));
        return events;
    }
    let written = write(&mut shared.catalog(), edit);
    let mut events = Vec::new();
    match written {
        Ok(album) => queue(shared, album),
        Err(error) => events.push(Event::EditFailed {
            photo: None,
            message: format!("{error:#}"),
        }),
    }
    events.extend(changed(shared));
    events
}

/// Returns the album to sync. A title another album has, or one `clean_album_title` refuses,
/// changes nothing.
fn write(catalog: &mut Catalog, edit: AlbumEdit) -> Result<Option<i64>> {
    match edit {
        AlbumEdit::Create { title, photos } => clean_album_title(&title)
            .map(|title| catalog.create_album(&title, &photos))
            .transpose(),
        AlbumEdit::Rename { album, title } => clean_album_title(&title)
            .map_or(Ok(false), |title| catalog.rename_album(album, &title))
            .map(|renamed| renamed.then_some(album)),
        AlbumEdit::Delete { album } => catalog.delete_album(album).map(|()| Some(album)),
        AlbumEdit::Add { album, photos } => catalog
            .reorder_album(album, |order| append_photos(order, photos))
            .map(|()| Some(album)),
        AlbumEdit::Remove { album, photos } => catalog
            .reorder_album(album, |order| order.retain(|photo| !photos.contains(photo)))
            .map(|()| Some(album)),
        AlbumEdit::Move {
            album,
            photo,
            delta,
        } => catalog
            .reorder_album(album, |order| move_photo(order, &photo, delta))
            .map(|()| Some(album)),
        AlbumEdit::MoveTo {
            album,
            photo,
            index,
        } => catalog
            .reorder_album(album, |order| move_photo_to(order, &photo, index))
            .map(|()| Some(album)),
        AlbumEdit::Retry => Ok(None),
    }
}

/// Sets each failed album Waiting and hands it on. While the queue is paused, first reads the
/// owner token again, as a photo's Retry does: the same token, or none, leaves each failed.
fn retry(shared: &Shared) -> Vec<Event> {
    let failed: Vec<i64> = shared
        .catalog()
        .albums()
        .unwrap_or_default()
        .into_iter()
        .filter(|album| album.sync.is_failed())
        .map(|album| album.id)
        .collect();
    if failed.is_empty() {
        return Vec::new();
    }
    let mut events = Vec::new();
    if shared.queue().paused {
        if !transfer::resume(shared) {
            return vec![Event::TokenUnchanged];
        }
        events.push(Event::CloudResumed);
    }
    {
        let mut catalog = shared.catalog();
        for album in &failed {
            let _ = catalog.set_album_sync(*album, &AlbumSync::Waiting);
        }
    }
    queue(shared, failed);
    events
}

/// What stopped a sync step, or why it waits.
enum Stopped {
    /// The queue paused, or a Retry replaced the token mid-call: wait, and send it again.
    Wait,
    /// A reason that may pass: try again later.
    Again(String),
    /// A reason the person must act on.
    Failed(String),
    /// The API refused the owner token.
    Refused,
}

impl From<CallError> for Stopped {
    fn from(error: CallError) -> Self {
        match error {
            CallError::Paused | CallError::Superseded => Self::Wait,
            CallError::Transient(message) | CallError::File(message) => Self::Again(message),
            CallError::AlreadyDraft => Self::Again(transfer::CHANGING_ANSWER.into()),
            CallError::NotFound => Self::Failed(
                "The photo API no longer holds a photo in this album. Retry once its upload finishes."
                    .into(),
            ),
            CallError::Stop(CloudFailure::Unauthorized) => Self::Refused,
            CallError::Stop(CloudFailure::Rejected { message }) => Self::Failed(message),
            CallError::Stop(failure) => Self::Failed(failure.message()),
        }
    }
}

/// Sends one album's latest change to the server, then records how far it got. A change made
/// while it ran sends again.
pub(super) fn sync_one(shared: &Shared, api: &Api, sender: &EventSender, work: AlbumWork) {
    let album = work.album;
    let result = send(shared, api, sender, album);
    let mut queue = shared.queue();
    queue.albums_syncing.remove(&album);
    if queue.stopped {
        return;
    }
    let mut pausing = false;
    let sync = match result {
        Ok(()) => None,
        Err(Stopped::Wait) => {
            push(&mut queue, album);
            Some(AlbumSync::Waiting)
        }
        Err(Stopped::Again(message)) => {
            let failed_tries = work.failed_tries + 1;
            if failed_tries < shared.upload_retry.attempts {
                queue.album_syncs.push(AlbumWork {
                    album,
                    due: Instant::now() + shared.upload_retry.wait(work.failed_tries),
                    failed_tries,
                });
                Some(AlbumSync::Waiting)
            } else {
                Some(AlbumSync::Failed {
                    reason: CloudFailure::Unavailable {
                        message: format!("{message}, {failed_tries} tries"),
                    }
                    .message(),
                })
            }
        }
        Err(Stopped::Failed(reason)) => Some(AlbumSync::Failed { reason }),
        // Another lane met the refusal first and already said so: wait for a Retry.
        Err(Stopped::Refused) if queue.paused => {
            push(&mut queue, album);
            Some(AlbumSync::Waiting)
        }
        Err(Stopped::Refused) => {
            pausing = true;
            queue.paused = true;
            Some(AlbumSync::Failed {
                reason: CloudFailure::Unauthorized.message(),
            })
        }
    };
    drop(queue);
    shared.wake.notify_all();
    if let Some(sync) = sync {
        let _ = shared.catalog().set_album_sync(album, &sync);
    }
    transfer::report(sender, changed(shared));
    if pausing {
        let _ = sender.send(Event::CloudPaused);
    }
}

/// The sync's steps, each call made only while the queue isn't paused.
fn send(shared: &Shared, api: &Api, sender: &EventSender, album: i64) -> Result<(), Stopped> {
    let gate = || {
        if shared.queue().paused {
            Err(Stopped::Wait)
        } else {
            Ok(())
        }
    };
    let Ok(Some(mut wanted)) = shared.catalog().album_to_sync(album) else {
        return Ok(());
    };
    if wanted.deleted {
        if let Some(server_id) = wanted.server_id {
            gate()?;
            api.delete_album(server_id)?;
        }
        let _ = shared.catalog().forget_album(album);
        return Ok(());
    }
    let _ = shared.catalog().set_album_sync(album, &AlbumSync::Syncing);
    transfer::report(sender, changed(shared));
    let mut found_again = false;
    let server = loop {
        let server_id = match wanted.server_id {
            Some(server_id) => server_id,
            None => {
                gate()?;
                let server_id = api.create_album(&wanted.title)?;
                let kept = shared
                    .catalog()
                    .set_album_server_id(album, Some(server_id))
                    .unwrap_or(false);
                if !kept {
                    // The owner deleted the album while the call ran.
                    api.delete_album(server_id)?;
                    return Ok(());
                }
                server_id
            }
        };
        gate()?;
        match api.album(server_id) {
            Ok(server) => break server,
            // Someone deleted it on the server: make it again, once.
            Err(CallError::NotFound) if !found_again => {
                found_again = true;
                let _ = shared.catalog().set_album_server_id(album, None);
                wanted.server_id = None;
            }
            Err(error) => return Err(error.into()),
        }
    };
    if server.title != wanted.title {
        gate()?;
        api.rename_album(server.id, &wanted.title)?;
    }
    let order: Vec<&str> = wanted.known.iter().map(CloudId::as_str).collect();
    for photo in server
        .photo_ids
        .iter()
        .filter(|id| !order.contains(&id.as_str()))
    {
        gate()?;
        api.remove_album_photo(server.id, photo)?;
    }
    let mut held: Vec<&str> = server
        .photo_ids
        .iter()
        .map(String::as_str)
        .filter(|id| order.contains(id))
        .collect();
    for photo in &wanted.known {
        if !held.contains(&photo.as_str()) {
            gate()?;
            api.add_album_photo(server.id, photo)?;
            held.push(photo.as_str());
        }
    }
    if held != order {
        gate()?;
        api.order_album(server.id, &wanted.known)?;
    }
    finish(shared, album, &wanted);
    Ok(())
}

/// Marks the album Synced, or hands it on again when it changed while the sync ran.
fn finish(shared: &Shared, album: i64, sent: &AlbumToSync) {
    let synced = shared
        .catalog()
        .finish_album_sync(album, sent.revision)
        .unwrap_or(false);
    if !synced {
        push(&mut shared.queue(), album);
    }
}
