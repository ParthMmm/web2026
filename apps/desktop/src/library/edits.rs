//! What a change the owner saves is, so a change that failed can be told from every other one.

use super::{albums::AlbumEdit, publish::PhotoEdit};
use crate::{albums::album_key, catalog::PhotoId, tags::tag_key};

/// A change to a photo's words or tags, or to an album.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Photo(PhotoId, PhotoEdit),
    Album(AlbumEdit),
}

impl Edit {
    /// Whether this change, once kept, leaves nothing of `failed` to save: it changed the same
    /// words, tag, album title, memberships or place, or deleted the album.
    pub fn settles(&self, failed: &Self) -> bool {
        match (self, failed) {
            (Self::Photo(id, kept), Self::Photo(other, failed)) => {
                id == other && kept.settles(failed)
            }
            (Self::Album(kept), Self::Album(failed)) => kept.settles(failed),
            _ => false,
        }
    }
}

impl PhotoEdit {
    fn settles(&self, failed: &Self) -> bool {
        match (self, failed) {
            // The window saves all of a photo's words together.
            (Self::Words(_), Self::Words(_)) => true,
            (
                Self::AddTag(label) | Self::RemoveTag(label),
                Self::AddTag(other) | Self::RemoveTag(other),
            ) => tag_key(label) == tag_key(other),
            _ => false,
        }
    }
}

impl AlbumEdit {
    /// The album changed; a new one has no number yet.
    fn album(&self) -> Option<i64> {
        match self {
            Self::Create { .. } => None,
            Self::Rename { album, .. }
            | Self::Delete { album }
            | Self::Add { album, .. }
            | Self::Remove { album, .. }
            | Self::Move { album, .. }
            | Self::MoveTo { album, .. } => Some(*album),
        }
    }

    fn settles(&self, failed: &Self) -> bool {
        let holds = |photos: &[PhotoId], others: &[PhotoId]| {
            others.iter().all(|photo| photos.contains(photo))
        };
        if let (
            Self::Create { title, photos },
            Self::Create {
                title: other,
                photos: others,
            },
        ) = (self, failed)
        {
            return album_key(title) == album_key(other) && holds(photos, others);
        }
        if self.album().is_none() || self.album() != failed.album() {
            return false;
        }
        match (self, failed) {
            (Self::Delete { .. }, _) | (Self::Rename { .. }, Self::Rename { .. }) => true,
            (
                Self::Add { photos, .. } | Self::Remove { photos, .. },
                Self::Add { photos: others, .. } | Self::Remove { photos: others, .. },
            ) => holds(photos, others),
            (
                // Moving by some places can stop at an end, or start from where the failed
                // move left the photo, so only a move to a place settles one.
                Self::MoveTo { photo, .. },
                Self::Move { photo: other, .. } | Self::MoveTo { photo: other, .. },
            ) => photo == other,
            _ => false,
        }
    }
}
