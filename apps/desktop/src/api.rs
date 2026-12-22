//! The one door to the photo API. Only this module talks to the network: it reads where the
//! API is and the owner token, and turns each answer into what the transfer lanes do next.
//! The token never reaches the catalog, a log or an error message.

use crate::cloud::{CloudFailure, CloudId};
use photo_upload_client::{AlbumPhotos, ApiError, Client, ClientError, PhotoDetails, Problem};
use std::{
    fmt,
    path::Path,
    process::Command,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

pub use photo_upload_client::{
    CAPTION_LIMIT, DETAIL_TEXT_LIMIT, Derivative, Exposure, Kind as ObjectKind, Manifest, Original,
    PhotoDetails as Details, PhotoView, TITLE_LIMIT,
};

/// The most photos one page of the list holds; the API's own limit.
const LIST_PAGE: u32 = 200;

const ADDRESS_VARIABLE: &str = "PHOTO_API_URL";
const TOKEN_VARIABLE: &str = "PHOTO_API_TOKEN";
const KEYCHAIN_SERVICE: &str = "dev.parth.photo-prototype";
const KEYCHAIN_ACCOUNT: &str = "owner-token";

/// The owner token. It has no `Display`, and its `Debug` hides the value.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(hidden)")
    }
}

/// Where the library reads the owner token again after the API refused it: by default
/// [`read_token`]. Runs off the UI thread.
pub type TokenSource = Arc<dyn Fn() -> Option<Token> + Send + Sync>;

/// Where the API is, and the token that opens it.
#[derive(Clone, Debug)]
pub struct Config {
    pub address: String,
    pub token: Token,
}

impl Config {
    /// Reads `PHOTO_API_URL`, then `PHOTO_API_TOKEN` or the Keychain item. Runs `security`, so
    /// call it off the UI thread. The error says what to set.
    pub fn from_environment() -> Result<Self, String> {
        let address = std::env::var(ADDRESS_VARIABLE)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("Set {ADDRESS_VARIABLE} to the photo API's address"))?;
        let token = read_token().ok_or_else(|| {
            format!(
                "Set {TOKEN_VARIABLE}, or add the Keychain item {KEYCHAIN_SERVICE} / {KEYCHAIN_ACCOUNT}"
            )
        })?;
        Ok(Self {
            address: address.trim().to_owned(),
            token,
        })
    }
}

/// The owner token from `PHOTO_API_TOKEN`, else the Keychain item. Runs `security`, so call
/// it off the UI thread.
pub fn read_token() -> Option<Token> {
    std::env::var(TOKEN_VARIABLE)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(keychain_token)
        .map(|token| Token::new(token.trim()))
}

// The door to the Keychain's owner token.
#[allow(
    clippy::disallowed_methods,
    reason = "the one door that reads the owner token from the Keychain"
)]
fn keychain_token() -> Option<String> {
    let output = Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", KEYCHAIN_SERVICE])
        .args(["-a", KEYCHAIN_ACCOUNT, "-w"])
        .output()
        .ok()?;
    let token = String::from_utf8(output.stdout).ok()?;
    (output.status.success() && !token.trim().is_empty()).then_some(token)
}

/// Whether uploads can run, as the window shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    Connected { address: String },
    NotConnected { reason: String },
}

/// What a failed call means for the work that made it.
#[derive(Debug)]
pub(crate) enum CallError {
    /// May pass: a transport error or a server that is briefly unavailable.
    Transient(String),
    /// The server doesn't know the photo: an upload begins again, a publish stops.
    NotFound,
    /// The photo became a draft before this write; ask the server again.
    AlreadyDraft,
    /// The local file to send couldn't be opened or read.
    File(String),
    /// Retrying the same call cannot help.
    Stop(CloudFailure),
    /// The queue paused after the API refused the owner token, so the call was not made.
    Paused,
    /// The API refused a token that a Retry has since replaced; the call may pass with the new
    /// one.
    Superseded,
}

/// The photo API, for the upload workers. The token can change while the lanes run: see
/// [`Api::reauthorize`].
pub(crate) struct Api {
    address: String,
    current: Mutex<Current>,
}

/// The token in use, its client, and how many times a new token replaced it, so a refusal can
/// be told apart from one of a token already replaced.
struct Current {
    token: Token,
    client: Arc<Client>,
    generation: u64,
}

impl Api {
    pub(crate) fn connect(config: &Config) -> Result<Self, String> {
        let client = client(&config.address, &config.token)?;
        Ok(Self {
            address: config.address.clone(),
            current: Mutex::new(Current {
                token: config.token.clone(),
                client: Arc::new(client),
                generation: 0,
            }),
        })
    }

    /// Uses `token` for every later call. Returns whether it differs from the token in use;
    /// the same token changes nothing.
    pub(crate) fn reauthorize(&self, token: Token) -> Result<bool, String> {
        let mut current = self.current();
        if current.token == token {
            return Ok(false);
        }
        current.client = Arc::new(client(&self.address, &token)?);
        current.token = token;
        current.generation += 1;
        Ok(true)
    }

    fn current(&self) -> MutexGuard<'_, Current> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `call` with the client in use. A refusal of a token that a newer one replaced while
    /// the call ran is [`CallError::Superseded`], not a refusal of the token in use.
    fn call<T>(
        &self,
        call: impl FnOnce(&Client) -> Result<T, ClientError>,
    ) -> Result<T, CallError> {
        let (client, generation) = {
            let current = self.current();
            (current.client.clone(), current.generation)
        };
        call(&client).map_err(|error| match classify(error) {
            CallError::Stop(CloudFailure::Unauthorized)
                if self.current().generation != generation =>
            {
                CallError::Superseded
            }
            error => error,
        })
    }

    pub(crate) fn begin(&self, manifest: &Manifest) -> Result<PhotoView, CallError> {
        self.call(|client| client.begin(manifest))
    }

    /// Streams the file at `path` as one object, with its length from disk. The original goes
    /// straight to storage through a presigned URL; the web sizes go through the API.
    pub(crate) fn put_file(
        &self,
        id: &CloudId,
        kind: ObjectKind,
        path: &Path,
    ) -> Result<(), CallError> {
        self.call(|client| match kind {
            ObjectKind::Original => client.put_original_file(id.as_str(), path),
            _ => client.put_file(id.as_str(), kind, path),
        })
    }

    pub(crate) fn finalize(&self, id: &CloudId) -> Result<PhotoView, CallError> {
        self.call(|client| client.finalize(id.as_str()))
    }

    /// Publishes a draft, or replaces a published photo's details.
    pub(crate) fn publish(
        &self,
        id: &CloudId,
        details: &PhotoDetails,
    ) -> Result<PhotoView, CallError> {
        self.call(|client| client.publish(id.as_str(), details))
    }

    /// The server's ID for the tag `label` names. The server makes the tag the first time and
    /// returns the same one for every spelling of the label after.
    pub(crate) fn create_tag(&self, label: &str) -> Result<u64, CallError> {
        self.call(|client| client.create_tag(label))
            .map(|tag| tag.id)
    }

    /// Makes the photo carry exactly the tags `tag_ids` name.
    pub(crate) fn set_photo_tags(&self, id: &CloudId, tag_ids: &[u64]) -> Result<(), CallError> {
        self.call(|client| client.set_photo_tags(id.as_str(), tag_ids))
            .map(drop)
    }

    /// The server's ID for the album titled `title`, made when none has that title.
    pub(crate) fn create_album(&self, title: &str) -> Result<u64, CallError> {
        self.call(|client| client.create_album(title))
            .map(|album| album.id)
    }

    pub(crate) fn album(&self, album_id: u64) -> Result<AlbumPhotos, CallError> {
        self.call(|client| client.album(album_id))
    }

    pub(crate) fn rename_album(&self, album_id: u64, title: &str) -> Result<(), CallError> {
        self.call(|client| client.rename_album(album_id, title))
            .map(drop)
    }

    pub(crate) fn delete_album(&self, album_id: u64) -> Result<(), CallError> {
        self.call(|client| client.delete_album(album_id))
    }

    /// Puts the photo last in the album. A photo already there counts as added.
    pub(crate) fn add_album_photo(&self, album_id: u64, id: &CloudId) -> Result<(), CallError> {
        self.call(
            |client| match client.add_album_photo(album_id, id.as_str()) {
                Err(ClientError::Http {
                    status: 409,
                    error: Some(ApiError::AlbumPhotoAlreadyMember { .. }),
                }) => Ok(()),
                result => result.map(drop),
            },
        )
    }

    pub(crate) fn remove_album_photo(&self, album_id: u64, id: &str) -> Result<(), CallError> {
        self.call(|client| client.remove_album_photo(album_id, id))
            .map(drop)
    }

    pub(crate) fn order_album(&self, album_id: u64, ids: &[CloudId]) -> Result<(), CallError> {
        let ids: Vec<String> = ids.iter().map(|id| id.as_str().to_owned()).collect();
        self.call(|client| client.order_album(album_id, &ids))
            .map(drop)
    }

    pub(crate) fn unpublish(&self, id: &CloudId) -> Result<PhotoView, CallError> {
        self.call(|client| client.unpublish(id.as_str()))
    }

    /// Every photo the server holds, read page by page, up to `max_pages` pages. The flag says
    /// whether the list is complete, so a caller can tell a photo the server lacks from one on a
    /// page it never read.
    pub(crate) fn list(&self, max_pages: usize) -> Result<(Vec<PhotoView>, bool), CallError> {
        self.call(|client| {
            let mut photos = Vec::new();
            let mut after: Option<String> = None;
            for _ in 0..max_pages {
                let page = client.list(after.as_deref(), Some(LIST_PAGE))?;
                photos.extend(page.photos);
                match page.next {
                    Some(next) => after = Some(next),
                    None => return Ok((photos, true)),
                }
            }
            Ok((photos, false))
        })
    }
}

/// The error names the address, never the token.
fn client(address: &str, token: &Token) -> Result<Client, String> {
    Client::new(address, &token.0).map_err(|error| format!("Can't use {address}: {error}"))
}

fn classify(error: ClientError) -> CallError {
    let (status, error) = match error {
        ClientError::Transport(error) => {
            let reason = if error.is_timeout() {
                "the request timed out"
            } else if error.is_connect() {
                "couldn't connect"
            } else {
                "the connection failed"
            };
            return CallError::Transient(reason.into());
        }
        ClientError::File(error) => return CallError::File(error.kind().to_string()),
        ClientError::Storage { status, code } => return classify_storage(status, code.as_deref()),
        ClientError::Http { status, error } => (status, error),
    };
    match (status, error) {
        (401, _) => CallError::Stop(CloudFailure::Unauthorized),
        (_, Some(ApiError::AlbumTitleTaken { .. })) => CallError::Stop(CloudFailure::Rejected {
            message:
                "Another album on the photo API has this title. Rename one of them, then retry."
                    .into(),
        }),
        (_, Some(ApiError::AlbumOrderMismatch { .. })) => CallError::Stop(CloudFailure::Rejected {
            message: "The photo API's album changed while it was sent. Retry to send it again."
                .into(),
        }),
        (_, Some(ApiError::AlbumFull { limit, .. })) => CallError::Stop(CloudFailure::Rejected {
            message: format!(
                "The photo API holds at most {limit} photos in an album. Remove some, then retry."
            ),
        }),
        (409, Some(ApiError::PhotoAlreadyDraft { .. })) => CallError::AlreadyDraft,
        (409, Some(ApiError::PhotoNotDraft { .. })) => CallError::Stop(CloudFailure::NotDraft),
        (409, _) => CallError::Stop(CloudFailure::Conflict),
        (404, _) => CallError::NotFound,
        (408 | 429 | 500..=599, _) => CallError::Transient(format!("HTTP {status}")),
        (_, Some(ApiError::FinalizeRejected { problems, .. })) => {
            CallError::Stop(CloudFailure::Rejected {
                message: problems.iter().map(describe).collect::<Vec<_>>().join("; "),
            })
        }
        (_, Some(ApiError::HashMismatch { kind })) => CallError::Stop(CloudFailure::Rejected {
            message: format!("{} doesn't match its checksum", kind.as_str()),
        }),
        (_, Some(ApiError::LengthMismatch { kind, .. })) => {
            CallError::Stop(CloudFailure::Rejected {
                message: format!("{} has the wrong length", kind.as_str()),
            })
        }
        _ => CallError::Stop(CloudFailure::Rejected {
            message: format!("HTTP {status}"),
        }),
    }
}

/// A refused presigned upload. Each try asks for a new URL, so an expired one may pass.
fn classify_storage(status: u16, code: Option<&str>) -> CallError {
    match (status, code) {
        (400, Some("BadDigest")) => CallError::Stop(CloudFailure::Rejected {
            message: "original doesn't match its checksum".into(),
        }),
        (403 | 408 | 429 | 500..=599, _) => CallError::Transient(format!("storage HTTP {status}")),
        (_, code) => CallError::Stop(CloudFailure::Rejected {
            message: format!("storage HTTP {status} {}", code.unwrap_or_default())
                .trim_end()
                .to_owned(),
        }),
    }
}

fn describe(problem: &Problem) -> String {
    match problem {
        Problem::Missing { kind } => format!("{} is missing", kind.as_str()),
        Problem::Corrupt { kind } => format!("{} is damaged", kind.as_str()),
        Problem::NotWebp { kind } => format!("{} is not a WebP", kind.as_str()),
        Problem::HasMetadata { kind } => format!("{} carries metadata", kind.as_str()),
        Problem::Animated { kind } => format!("{} is animated", kind.as_str()),
        Problem::DimensionsMismatch { kind, .. } => {
            format!("{} has other dimensions than declared", kind.as_str())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishing_an_unfinished_upload_stops_with_a_reason() {
        let refused = ClientError::Http {
            status: 409,
            error: Some(ApiError::PhotoNotDraft {
                photo_id: "ab".into(),
            }),
        };
        assert!(matches!(
            classify(refused),
            CallError::Stop(CloudFailure::NotDraft)
        ));
    }

    #[test]
    fn storage_refusing_the_bytes_stops_and_an_expired_link_is_tried_again() {
        let refused = ClientError::Storage {
            status: 400,
            code: Some("BadDigest".into()),
        };
        assert!(matches!(
            classify(refused),
            CallError::Stop(CloudFailure::Rejected { .. })
        ));
        let expired = ClientError::Storage {
            status: 403,
            code: Some("AccessDenied".into()),
        };
        assert!(matches!(classify(expired), CallError::Transient(_)));
    }

    #[test]
    fn a_taken_album_title_or_a_stale_order_stops_with_a_reason_a_person_can_act_on() {
        let taken = ClientError::Http {
            status: 409,
            error: Some(ApiError::AlbumTitleTaken { album_id: 3 }),
        };
        let CallError::Stop(CloudFailure::Rejected { message }) = classify(taken) else {
            panic!("a taken title stops");
        };
        assert!(message.contains("Rename"), "{message}");
        let stale = ClientError::Http {
            status: 422,
            error: Some(ApiError::AlbumOrderMismatch {
                album_id: 3,
                duplicate: Vec::new(),
                extra: Vec::new(),
                missing: vec!["ab".into()],
            }),
        };
        assert!(matches!(
            classify(stale),
            CallError::Stop(CloudFailure::Rejected { .. })
        ));
    }

    #[test]
    fn a_local_file_error_is_not_blamed_on_the_server() {
        let error = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert!(matches!(
            classify(ClientError::File(error)),
            CallError::File(_)
        ));
    }
}
