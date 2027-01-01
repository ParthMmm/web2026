// The window's press tests run the fake API from `tests/support`, which names this crate.
#[cfg(all(test, feature = "desktop"))]
extern crate self as photo_prototype;

pub mod albums;
pub mod api;
pub mod catalog;
pub mod cloud;
pub mod derivative;
pub mod grid;
mod library;
pub mod metadata;
#[cfg(feature = "desktop")]
pub mod photos;
pub mod selection;
pub mod tags;
#[cfg(feature = "desktop")]
pub mod ui;

pub use catalog::{ImportFailure, PhotoId, PhotoRecord, PhotoWords};
pub use derivative::DerivativeSize;
pub use library::{
    AlbumEdit, CAPTION_LIMIT, DESCRIPTION_LIMIT, Edit, Event, ImportOutcome, ImportSummary,
    Library, LibraryOptions, NewWords, PhotoEdit, TITLE_LIMIT, UploadRetry, caption_text,
    clean_caption, clean_description, clean_title, single_line, utf16_length,
};
