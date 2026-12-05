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

pub use catalog::{ImportFailure, PhotoId, PhotoRecord};
pub use derivative::DerivativeSize;
pub use library::{
    DESCRIPTION_LIMIT, Event, ImportOutcome, ImportSummary, Library, LibraryOptions, UploadRetry,
    clean_description, single_line,
};
