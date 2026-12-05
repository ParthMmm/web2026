//! Albums: ordered lists of photos the owner curates. The library and the photo API keep one
//! album per title, whatever its case or spacing, as with tags. An album syncs on its own: a
//! change to its photos or their order never uploads or publishes a photo again.

use crate::{PhotoId, single_line};
use serde::{Deserialize, Serialize};

/// The API refuses a longer title, in characters.
pub const ALBUM_TITLE_LIMIT: usize = 100;

/// The title the library keeps for `text`: one line, single spaces, and none when it is empty
/// or longer than [`ALBUM_TITLE_LIMIT`].
pub fn clean_album_title(text: &str) -> Option<String> {
    let title = single_line(text);
    let length = title.chars().count();
    (length > 0 && length <= ALBUM_TITLE_LIMIT).then_some(title)
}

/// What two spellings of one title share: the cleaned title, lowercased.
pub fn album_key(title: &str) -> String {
    single_line(title).to_lowercase()
}

/// Puts each photo `order` lacks last, in the given order.
pub fn append_photos(order: &mut Vec<PhotoId>, photos: impl IntoIterator<Item = PhotoId>) {
    for photo in photos {
        if !order.contains(&photo) {
            order.push(photo);
        }
    }
}

/// Moves the photo `delta` places: back when negative, never past either end.
pub fn move_photo(order: &mut [PhotoId], photo: &PhotoId, delta: isize) {
    if let Some(from) = order.iter().position(|member| member == photo) {
        let to = from.saturating_add_signed(delta).min(order.len() - 1);
        if to < from {
            order[to..=from].rotate_right(1);
        } else {
            order[from..=to].rotate_left(1);
        }
    }
}

/// Moves the photo to `index`, or last when `order` is shorter.
pub fn move_photo_to(order: &mut Vec<PhotoId>, photo: &PhotoId, index: usize) {
    if let Some(from) = order.iter().position(|member| member == photo) {
        let moved = order.remove(from);
        order.insert(index.min(order.len()), moved);
    }
}

/// How far the server has an album's latest change.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state")]
pub enum AlbumSync {
    /// A change the server doesn't have yet, or no photo API to send it to.
    #[default]
    Waiting,
    /// A transfer lane is sending it.
    Syncing,
    /// The server holds the album as the library does, for the photos it knows.
    Synced,
    /// The last sync stopped; a Retry sends it again.
    Failed { reason: String },
}

impl AlbumSync {
    pub fn is_failed(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }
}

/// One album as the window shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumRecord {
    /// The library's own ID, never the server's.
    pub id: i64,
    pub title: String,
    /// The album's photos, in album order.
    pub photos: Vec<PhotoId>,
    pub sync: AlbumSync,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_one_line_with_single_spaces_and_fits_the_api_limit() {
        assert_eq!(
            clean_album_title("  Coast \n  Walks "),
            Some("Coast Walks".into())
        );
        assert_eq!(clean_album_title(" \t "), None);
        assert_eq!(
            clean_album_title(&"é".repeat(ALBUM_TITLE_LIMIT))
                .unwrap()
                .chars()
                .count(),
            ALBUM_TITLE_LIMIT
        );
        assert_eq!(clean_album_title(&"x".repeat(ALBUM_TITLE_LIMIT + 1)), None);
    }

    #[test]
    fn two_spellings_of_one_title_share_a_key() {
        assert_eq!(album_key("Coast  Walks"), album_key(" coast walks "));
    }

    #[test]
    fn a_move_stops_at_either_end_and_an_append_skips_members() {
        let [a, b, c] = [1u8, 2, 3].map(|n| PhotoId::from_hash(blake3::hash(&[n])));
        let mut order = vec![a.clone(), b.clone()];
        append_photos(&mut order, [b.clone(), c.clone()]);
        assert_eq!(order, [a.clone(), b.clone(), c.clone()]);
        move_photo(&mut order, &c, -5);
        assert_eq!(order, [c.clone(), a.clone(), b.clone()]);
        move_photo(&mut order, &c, 1);
        assert_eq!(order, [a.clone(), c.clone(), b.clone()]);
        move_photo_to(&mut order, &a, 9);
        assert_eq!(order, [c, b, a]);
    }

    #[test]
    fn a_sync_state_reads_back_as_written() {
        for sync in [
            AlbumSync::Waiting,
            AlbumSync::Syncing,
            AlbumSync::Synced,
            AlbumSync::Failed {
                reason: "the server is unavailable".into(),
            },
        ] {
            let text = serde_json::to_string(&sync).unwrap();
            assert_eq!(serde_json::from_str::<AlbumSync>(&text).unwrap(), sync);
        }
    }
}
