//! How a library is opened: where it lives, how much background work it does, and where it
//! uploads.

use super::UploadRetry;
use crate::api::{Config, TokenSource, read_token};
use std::{path::PathBuf, sync::Arc};

/// Where a library lives, how much background work it does, and where it uploads.
#[derive(Clone)]
pub struct LibraryOptions {
    pub(super) root: PathBuf,
    pub(super) prepare_web_sizes: bool,
    pub(super) cloud: Result<Config, String>,
    pub(super) token_source: TokenSource,
    pub(super) upload_retry: UploadRetry,
}

impl LibraryOptions {
    /// `root` holds `catalog.sqlite` and the `derivatives` directory. The library starts
    /// without a connection to the photo API.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            prepare_web_sizes: false,
            cloud: Err("Not set up".into()),
            token_source: Arc::new(read_token),
            upload_retry: UploadRetry::default(),
        }
    }

    /// Uploads to the photo API `cloud` describes, or says why it can't.
    pub fn cloud(mut self, cloud: Result<Config, String>) -> Self {
        self.cloud = cloud;
        self
    }

    /// Where a Retry reads the owner token again after the API refused it. By default
    /// `PHOTO_API_TOKEN`, else the Keychain item.
    pub fn token_source(mut self, source: TokenSource) -> Self {
        self.token_source = source;
        self
    }

    pub fn upload_retry(mut self, retry: UploadRetry) -> Self {
        self.upload_retry = retry;
        self
    }

    /// Also render mobile and desktop sizes for every photo once imports and
    /// grid repairs are idle. Interactive previews always take priority.
    pub fn prepare_web_sizes(mut self, prepare: bool) -> Self {
        self.prepare_web_sizes = prepare;
        self
    }
}
