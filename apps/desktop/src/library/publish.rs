//! Publishing: the calls that put a draft in the public gallery and take it out, the
//! words and tags a visitor sees, and the check on open that brings the catalog in line with the
//! server. The transfer lanes run every call here (`transfer.rs`).

use super::{
    Event, Shared,
    edits::Edit,
    transfer::{CHANGING_ANSWER, Claim, Transfer},
};
use crate::{
    api::{Api, CallError, DETAIL_TEXT_LIMIT, Details, Exposure},
    catalog::{Catalog, PhotoId, PhotoWords},
    cloud::{CloudFailure, CloudId, CloudState},
    tags::clean_tag,
};
use anyhow::{Context, Result};
use std::collections::HashMap;

/// The API refuses longer alt text.
pub const DESCRIPTION_LIMIT: usize = 300;

pub use crate::api::{CAPTION_LIMIT, TITLE_LIMIT};

/// At most this many pages of the server's list are read on open: 10,000 photos. A longer
/// list is compared as far as it was read, and nothing past it is taken as missing.
const RECONCILE_PAGES: usize = 50;

/// What a publish sends: the details a visitor reads beside the photo, and its tags by label.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Sent {
    details: Details,
    tags: Vec<String>,
}

/// Words the owner typed for a photo, not yet cleaned. Each one given replaces the kept one,
/// and `None` leaves it as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewWords {
    pub description: Option<String>,
    pub title: Option<String>,
    pub caption: Option<String>,
}

/// A change the owner made to what a visitor sees of a photo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhotoEdit {
    Words(NewWords),
    AddTag(String),
    /// Takes off the tag with this label, in any spelling.
    RemoveTag(String),
}

/// Publishes the photo with the details and tags the catalog holds now, and returns the
/// server's answer with what it was sent, for [`record_published`]. The tags go first, each
/// label found or made on the server, so a published photo's gallery lists follow them. The
/// catalog keeps no server tag ID: the server returns the same tag for a label each time.
pub(super) fn publish(
    shared: &Shared,
    api: &Api,
    id: &PhotoId,
    cloud_id: &CloudId,
) -> Result<(CloudState, Sent), CallError> {
    let sent = sent(&shared.catalog(), id);
    let tag_ids = sent
        .tags
        .iter()
        .map(|label| api.create_tag(label))
        .collect::<Result<Vec<_>, _>>()?;
    api.set_photo_tags(cloud_id, &tag_ids)
        .map_err(not_in_cloud)?;
    let view = api.publish(cloud_id, &sent.details).map_err(not_in_cloud)?;
    Ok((CloudState::reported(&view), sent))
}

/// Writes a publish's answer, unless the words or tags changed after they were sent.
/// Then the photo stays Publishing and goes back to a lane, so the server ends with the newest.
/// The check and the write share one catalog lock, so an edit saved at any moment is either
/// seen here or finds the photo Published and publishes it again ([`edit`]).
pub(super) fn record_published(
    shared: &Shared,
    claim: &Claim,
    state: CloudState,
    sent: &Sent,
) -> Result<Option<Event>> {
    let id = &claim.id;
    let mut queue = shared.queue();
    if !claim.holds(&queue) {
        return Ok(None);
    }
    let mut catalog = shared.catalog();
    if self::sent(&catalog, id) != *sent {
        drop(catalog);
        queue.transfers.push(Transfer::now(id.clone()));
        drop(queue);
        shared.wake.notify_all();
        return Ok(None);
    }
    let albums = catalog.set_cloud_state(id, &state)?;
    drop(catalog);
    drop(queue);
    super::albums::queue(shared, albums);
    Ok(Some(Event::CloudChanged {
        id: id.clone(),
        state,
    }))
}

/// Unpublishes the photo. A server that stops midway answers 503 and keeps the photo
/// Unpublishing; the lane's retry sends this again, which finishes the removal.
pub(super) fn unpublish(api: &Api, cloud_id: &CloudId) -> Result<CloudState, CallError> {
    api.unpublish(cloud_id)
        .map(|view| CloudState::reported(&view))
        .map_err(not_in_cloud)
}

/// A publish or unpublish of a photo the server doesn't know can't pass by itself.
fn not_in_cloud(error: CallError) -> CallError {
    match error {
        CallError::NotFound => CallError::Stop(CloudFailure::NotInCloud),
        other => other,
    }
}

/// What a visitor sees of the photo: its tags, its title and caption, its description as alt
/// text, and the allowlisted shooting details the catalog read from EXIF. Nothing else from
/// EXIF leaves the library.
fn sent(catalog: &Catalog, id: &PhotoId) -> Sent {
    let Ok(Some(photo)) = catalog.photo(id) else {
        return Sent::default();
    };
    let metadata = photo.metadata;
    let details = Details {
        alt: photo.description,
        camera: metadata.camera().map(|camera| detail_text(&camera)),
        caption: photo.caption,
        captured_at: metadata
            .captured_at
            .map(|captured| captured.local().to_owned()),
        exposure: metadata.exposure_time.map(|time| Exposure {
            denominator: time.denominator(),
            numerator: time.numerator(),
        }),
        f_number: metadata.f_number,
        film: metadata
            .film_simulation
            .map(|film| film.as_str().to_owned()),
        focal_length_mm: metadata.focal_length_mm,
        iso: metadata.iso,
        lens: metadata.lens.as_deref().map(detail_text),
        title: photo.title,
    };
    Sent {
        details,
        tags: photo.tags,
    }
}

/// `text` cut to the API's limit for a camera or lens, so a long EXIF string never fails a
/// publish.
fn detail_text(text: &str) -> String {
    cut_units(text, DETAIL_TEXT_LIMIT)
}

/// `text` cut to at most `limit` UTF-16 units, the way the API counts, never inside a
/// character.
fn cut_units(text: &str, limit: usize) -> String {
    let mut units = 0;
    text.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= limit
        })
        .collect()
}

/// How long `text` is in UTF-16 units, as the API counts a title or caption.
pub fn utf16_length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The words of `text` on one line, single-spaced: what a description keeps and counts.
pub fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The words the catalog keeps for a description: one line, single spaces, at most
/// [`DESCRIPTION_LIMIT`] characters, and none when empty.
pub fn clean_description(text: &str) -> Option<String> {
    kept(single_line(text).chars().take(DESCRIPTION_LIMIT).collect())
}

/// `capped` without trailing white space, or none when nothing is left.
fn kept(capped: String) -> Option<String> {
    let capped = capped.trim_end();
    (!capped.is_empty()).then(|| capped.to_owned())
}

/// The words the catalog keeps for a title: one line, single spaces, at most [`TITLE_LIMIT`]
/// UTF-16 units, and none when empty.
pub fn clean_title(text: &str) -> Option<String> {
    kept(cut_units(&single_line(text), TITLE_LIMIT))
}

/// A caption's text as kept, before the limit: each line single-spaced, at most one empty line
/// between paragraphs, and no empty line at either end.
pub fn caption_text(text: &str) -> String {
    let mut kept: Vec<String> = Vec::new();
    for line in text.lines().map(single_line) {
        let after_empty = kept.last().is_some_and(String::is_empty);
        if !(line.is_empty() && (kept.is_empty() || after_empty)) {
            kept.push(line);
        }
    }
    while kept.last().is_some_and(String::is_empty) {
        kept.pop();
    }
    kept.join("\n")
}

/// The words the catalog keeps for a caption: [`caption_text`], at most [`CAPTION_LIMIT`]
/// UTF-16 units, and none when empty.
pub fn clean_caption(text: &str) -> Option<String> {
    kept(cut_units(&caption_text(text), CAPTION_LIMIT))
}

/// Keeps the photo's new words or tag change. A published photo that changed is
/// published again, so the public alt text and gallery lists follow; the catalog says
/// Publishing before the call. A draft's tags reach the server when it is published. The last
/// event says how the change ended.
pub(super) fn edit(shared: &Shared, id: &PhotoId, edit: PhotoEdit) -> Vec<Event> {
    let (mut events, result) = match keep(shared, id, edit.clone()) {
        Ok(events) => (events, Ok(())),
        Err(error) => (Vec::new(), Err(format!("{error:#}"))),
    };
    events.push(Event::EditEnded {
        edit: Edit::Photo(id.clone(), edit),
        result,
    });
    events
}

fn keep(shared: &Shared, id: &PhotoId, edit: PhotoEdit) -> Result<Vec<Event>> {
    let mut catalog = shared.catalog();
    let before = catalog
        .photo(id)?
        .context("This photo is no longer in the library")?;
    let changed = match edit {
        PhotoEdit::Words(new) => {
            let kept = before.words();
            let words = PhotoWords {
                description: new
                    .description
                    .map_or(kept.description.clone(), |text| clean_description(&text)),
                title: new
                    .title
                    .map_or(kept.title.clone(), |text| clean_title(&text)),
                caption: new
                    .caption
                    .map_or(kept.caption.clone(), |text| clean_caption(&text)),
            };
            let changed = words != kept;
            if changed {
                catalog.set_words(id, &words)?;
            }
            changed
        }
        PhotoEdit::AddTag(label) => match clean_tag(&label) {
            Some(label) => catalog.add_tag(id, &label)?,
            None => false,
        },
        PhotoEdit::RemoveTag(label) => catalog.remove_tag(id, &label)?,
    };
    if !changed {
        return Ok(Vec::new());
    }
    // A photo still Publishing needs nothing more: its lane sees the change when it records
    // the answer (`record_published`) and sends it again.
    let mut republish = None;
    if let CloudState::Published { cloud_id } = &before.cloud {
        let publishing = CloudState::Publishing {
            cloud_id: cloud_id.clone(),
        };
        if catalog.set_cloud_state(id, &publishing).is_ok() {
            republish = Some(publishing);
        }
    }
    let photo = catalog.photo(id).ok().flatten();
    drop(catalog);
    let mut events: Vec<Event> = photo
        .into_iter()
        .map(|photo| Event::MetadataUpdated { photo })
        .collect();
    if let Some(state) = republish {
        shared.queue().transfers.push(Transfer::now(id.clone()));
        shared.wake.notify_all();
        events.push(Event::CloudChanged {
            id: id.clone(),
            state,
        });
    }
    Ok(events)
}

/// Reads the server's list once and corrects each local state that disagrees with it, such as
/// a publish from an earlier run whose answer was lost. Runs while no transfer does. A state
/// that becomes busy (the server is still unpublishing) is handed to a lane to finish.
pub(super) fn reconcile(shared: &Shared, api: &Api) -> Vec<Event> {
    let (views, complete) = match api.list(RECONCILE_PAGES) {
        Ok(listed) => listed,
        Err(error) => {
            return vec![Event::CloudChecked {
                corrected: Err(describe_error(error)),
            }];
        }
    };
    let server: HashMap<&str, CloudState> = views
        .iter()
        .map(|view| (view.photo_id(), CloudState::reported(view)))
        .collect();
    let mut events = Vec::new();
    let mut busy = Vec::new();
    let mut albums = Vec::new();
    {
        let mut catalog = shared.catalog();
        let Ok(states) = catalog.cloud_states() else {
            return Vec::new();
        };
        for (id, state) in states {
            let Some(cloud_id) = state.cloud_id() else {
                continue;
            };
            let found = server.get(cloud_id.as_str());
            if found.is_none() && !complete {
                continue;
            }
            let Some(corrected) = state.reconciled(found) else {
                continue;
            };
            let Ok(waiting) = catalog.set_cloud_state(&id, &corrected) else {
                continue;
            };
            albums.extend(waiting);
            if corrected.is_busy() {
                busy.push(id.clone());
            }
            events.push(Event::CloudChanged {
                id,
                state: corrected,
            });
        }
    }
    super::albums::queue(shared, albums);
    let corrected = events.len();
    shared
        .queue()
        .transfers
        .extend(busy.into_iter().map(Transfer::now));
    shared.wake.notify_all();
    events.push(Event::CloudChecked {
        corrected: Ok(corrected),
    });
    events
}

fn describe_error(error: CallError) -> String {
    match error {
        CallError::Transient(message) | CallError::File(message) => message,
        CallError::NotFound => "HTTP 404".into(),
        CallError::AlreadyDraft => CHANGING_ANSWER.into(),
        CallError::Stop(failure) => failure.message(),
        CallError::Paused => "the queue is paused".into(),
        CallError::Superseded => "the owner token changed during the call".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_description_is_trimmed_capped_and_empty_means_none() {
        assert_eq!(
            clean_description("  low\n tide  at noon \n"),
            Some("low tide at noon".into())
        );
        assert_eq!(clean_description(" \n\t "), None);
        let long = "é".repeat(DESCRIPTION_LIMIT + 20);
        assert_eq!(
            clean_description(&long).unwrap().chars().count(),
            DESCRIPTION_LIMIT
        );
    }

    #[test]
    fn a_title_is_one_line_capped_in_utf16_units_and_empty_means_none() {
        assert_eq!(
            clean_title("  Low\n tide,  Alfama "),
            Some("Low tide, Alfama".into())
        );
        assert_eq!(clean_title(" \n "), None);
        let astral = clean_title(&"📷".repeat(TITLE_LIMIT)).unwrap();
        assert_eq!(utf16_length(&astral), TITLE_LIMIT);
    }

    #[test]
    fn a_caption_keeps_its_line_breaks_and_one_empty_line_between_paragraphs() {
        assert_eq!(
            caption_text("\n\n  Low  tide. \n\n\n\nThe ferry\twas late.\n \n"),
            "Low tide.\n\nThe ferry was late."
        );
        assert_eq!(clean_caption(" \n\t\n "), None);
        let long = clean_caption(&"a\n".repeat(CAPTION_LIMIT)).unwrap();
        assert_eq!(utf16_length(&long), CAPTION_LIMIT - 1, "{long:?}");
        assert!(!long.ends_with('\n'));
    }

    #[test]
    fn a_camera_or_lens_name_is_cut_to_the_api_limit_in_utf16_units() {
        assert_eq!(detail_text("XF23mmF1.4 R LM WR"), "XF23mmF1.4 R LM WR");
        assert_eq!(
            detail_text(&"a".repeat(DETAIL_TEXT_LIMIT + 5)).len(),
            DETAIL_TEXT_LIMIT
        );
        let astral = detail_text(&"📷".repeat(DETAIL_TEXT_LIMIT));
        assert_eq!(astral.encode_utf16().count(), DETAIL_TEXT_LIMIT);
    }
}
