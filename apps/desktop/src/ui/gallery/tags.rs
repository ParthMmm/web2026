//! The focused photo's tags: the inspector's field adds one on Enter, and each tag's remove
//! button takes it off. The sidebar lists every tag in the library with its photo count. A
//! published photo is published again with its new tags, so the public gallery lists follow.
//! With a library open, a change shows when the catalog has it (`Event::MetadataUpdated`), so
//! an answer about an earlier change never hides a later one; the demo library changes the
//! photo in memory.

use super::{Destination, Gallery, LibraryState};
use crate::{
    PhotoId,
    tags::{clean_tag, tag_key},
};
use rune::TextEdit;
use std::collections::BTreeMap;

/// The label being typed, and the photo it is for.
#[derive(Default)]
pub(in crate::ui) struct TagInput {
    pub(in crate::ui) id: Option<PhotoId>,
    pub(in crate::ui) edit: TextEdit,
}

/// One tag in the sidebar: its label and how many photos carry it.
pub(in crate::ui) struct LibraryTag {
    pub(in crate::ui) label: String,
    pub(in crate::ui) count: usize,
}

impl Gallery {
    /// The field's text for the photo `id`: what is typed when it is for this photo, else
    /// nothing.
    pub(in crate::ui) fn tag_input(&self, id: &PhotoId) -> TextEdit {
        if self.tag_input.id.as_ref() == Some(id) {
            self.tag_input.edit.clone()
        } else {
            TextEdit::default()
        }
    }

    /// The edit the field changes, emptied when the focus moved to another photo.
    pub(in crate::ui) fn tag_input_mut(&mut self) -> &mut TextEdit {
        let id = self.focus().cloned();
        if self.tag_input.id != id {
            self.tag_input = TagInput {
                id,
                edit: TextEdit::default(),
            };
        }
        &mut self.tag_input.edit
    }

    /// Gives the field's photo the typed tag and empties the field. A blank or too long label
    /// changes nothing and stays in the field.
    pub(in crate::ui) fn add_typed_tag(&mut self) {
        let Some(id) = self.tag_input.id.clone() else {
            return;
        };
        let Some(label) = clean_tag(&self.tag_input.edit.text) else {
            return;
        };
        self.tag_input.edit = TextEdit::default();
        if let LibraryState::Open(library) = &self.library {
            library.add_tag(id, label);
            return;
        }
        let Some(photo) = self.photo_mut(&id) else {
            return;
        };
        let key = tag_key(&label);
        let tags = &mut photo.record.tags;
        if tags.iter().any(|tag| tag_key(tag) == key) {
            return;
        }
        tags.push(label);
        tags.sort_by_key(|tag| tag_key(tag));
        self.refilter();
    }

    /// Takes the tag `label` names off the photo `id`.
    pub(in crate::ui) fn remove_tag(&mut self, id: &PhotoId, label: &str) {
        if let LibraryState::Open(library) = &self.library {
            library.remove_tag(id.clone(), label.to_owned());
            return;
        }
        let key = tag_key(label);
        let Some(photo) = self.photo_mut(id) else {
            return;
        };
        photo.record.tags.retain(|tag| tag_key(tag) != key);
        self.refilter();
    }

    /// Every tag a photo in the library carries, in label order without case, with its count.
    pub(in crate::ui) fn library_tags(&self) -> Vec<LibraryTag> {
        let mut tags: BTreeMap<String, LibraryTag> = BTreeMap::new();
        for tag in self.photos.iter().flat_map(|photo| &photo.record.tags) {
            tags.entry(tag_key(tag))
                .or_insert_with(|| LibraryTag {
                    label: tag.clone(),
                    count: 0,
                })
                .count += 1;
        }
        tags.into_values().collect()
    }

    /// Whether the grid shows the photos with a tag, so a tag change may move a photo in or
    /// out of it.
    pub(super) fn shows_a_tag(&self) -> bool {
        matches!(self.destination, Destination::Tag(_))
    }
}
