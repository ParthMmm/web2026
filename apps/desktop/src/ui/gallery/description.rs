//! The selected photo's words: a title shown above it in the public gallery, the description a
//! visitor's screen reader says for it (sent as alt text), and a caption shown below it. The
//! inspector edits a copy of all three; Save (or ⌘↩, or Enter in the title) keeps them
//! together, and so does moving to another photo. A published photo is published again with
//! the new words, in one call.

use super::{Gallery, GalleryPhoto, LibraryState};
use crate::{
    CAPTION_LIMIT, DESCRIPTION_LIMIT, NewWords, PhotoId, PhotoRecord, PhotoWords, TITLE_LIMIT,
    caption_text, clean_caption, clean_description, clean_title, single_line, utf16_length,
};
use rune::TextEdit;

/// One of the words the inspector edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Field {
    Title,
    Description,
    Caption,
}

impl Field {
    pub(in crate::ui) const ALL: [Field; 3] = [Field::Title, Field::Description, Field::Caption];

    /// The most the field takes, as [`Field::length`] counts.
    pub(in crate::ui) fn limit(self) -> usize {
        match self {
            Field::Title => TITLE_LIMIT,
            Field::Description => DESCRIPTION_LIMIT,
            Field::Caption => CAPTION_LIMIT,
        }
    }

    /// How long `text` is once kept, as the API counts it: characters for a description, UTF-16
    /// units for a title or caption.
    pub(in crate::ui) fn length(self, text: &str) -> usize {
        match self {
            Field::Title => utf16_length(&single_line(text)),
            Field::Description => description_length(text),
            Field::Caption => utf16_length(&caption_text(text)),
        }
    }

    fn kept(self, record: &PhotoRecord) -> Option<&String> {
        match self {
            Field::Title => record.title.as_ref(),
            Field::Description => record.description.as_ref(),
            Field::Caption => record.caption.as_ref(),
        }
    }
}

/// The words being edited, and the photo they belong to.
#[derive(Default)]
pub(in crate::ui) struct WordsEdit {
    pub(in crate::ui) id: Option<PhotoId>,
    pub(in crate::ui) title: TextEdit,
    pub(in crate::ui) description: TextEdit,
    pub(in crate::ui) caption: TextEdit,
}

impl WordsEdit {
    /// An edit of `record`'s kept words.
    pub(in crate::ui) fn of(record: &PhotoRecord) -> Self {
        let kept = |field: Field| TextEdit::new(field.kept(record).cloned().unwrap_or_default());
        WordsEdit {
            id: Some(record.id.clone()),
            title: kept(Field::Title),
            description: kept(Field::Description),
            caption: kept(Field::Caption),
        }
    }

    pub(in crate::ui) fn field(&self, field: Field) -> &TextEdit {
        match field {
            Field::Title => &self.title,
            Field::Description => &self.description,
            Field::Caption => &self.caption,
        }
    }

    fn field_mut(&mut self, field: Field) -> &mut TextEdit {
        match field {
            Field::Title => &mut self.title,
            Field::Description => &mut self.description,
            Field::Caption => &mut self.caption,
        }
    }

    /// The words as the catalog would keep them.
    fn cleaned(&self) -> PhotoWords {
        PhotoWords {
            description: clean_description(&self.description.text),
            title: clean_title(&self.title.text),
            caption: clean_caption(&self.caption.text),
        }
    }

    fn fits(&self) -> bool {
        Field::ALL
            .into_iter()
            .all(|field| field.length(&self.field(field).text) <= field.limit())
    }
}

impl Gallery {
    /// The field's text for `photo`: the edit when it is this photo's, else what is kept.
    pub(in crate::ui) fn words_edit(&self, photo: &GalleryPhoto, field: Field) -> TextEdit {
        if self.words.id.as_ref() == Some(&photo.record.id) {
            self.words.field(field).clone()
        } else {
            TextEdit::new(field.kept(&photo.record).cloned().unwrap_or_default())
        }
    }

    /// The edit a field changes, all three started from the focused photo's kept words.
    pub(in crate::ui) fn words_mut(&mut self, field: Field) -> &mut TextEdit {
        let id = self.focused_photo().map(|photo| photo.record.id.clone());
        if self.words.id != id {
            self.words = self
                .focused_photo()
                .map(|photo| WordsEdit::of(&photo.record))
                .unwrap_or_default();
        }
        self.words.field_mut(field)
    }

    /// Whether the fields hold words for `photo` that differ from what is kept.
    pub(in crate::ui) fn words_changed(&self, photo: &GalleryPhoto) -> bool {
        self.words.id.as_ref() == Some(&photo.record.id)
            && self.words.cleaned() != photo.record.words()
    }

    /// Keeps the edited words for their photo, all three together, when they changed and each
    /// fits. The library writes them to the catalog and publishes a published photo again; the
    /// demo library keeps them in memory.
    pub(in crate::ui) fn save_words(&mut self) {
        let Some(id) = self.words.id.clone() else {
            return;
        };
        if !self.words.fits() {
            return;
        }
        let kept = self.words.cleaned();
        let Some(photo) = self.photos.iter_mut().find(|photo| photo.record.id == id) else {
            return;
        };
        if photo.record.words() == kept {
            return;
        }
        photo.record.description = kept.description;
        photo.record.title = kept.title;
        photo.record.caption = kept.caption;
        if let LibraryState::Open(library) = &self.library {
            let typed = |field: Field| Some(self.words.field(field).text.clone());
            library.keep_words(
                id,
                NewWords {
                    description: typed(Field::Description),
                    title: typed(Field::Title),
                    caption: typed(Field::Caption),
                },
            );
        }
    }
}

/// How long the words are once kept, in characters, as the API counts them.
pub(in crate::ui) fn description_length(text: &str) -> usize {
    single_line(text).chars().count()
}
