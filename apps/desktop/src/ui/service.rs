//! The window's one door to everything outside the process: the library, the threads that open
//! it and wait on a picker, the native menu bar, the Import panel, the Photos picker and Finder.
//! The library itself (`crate::Library`) is the door to disk, libvips and the photo API.
//!
//! Which door the window has is its `Backend`, chosen once when the gallery is made:
//! - `Live`, in a launched window: opens the library on a thread, shows the real panels and
//!   lands each answer through the app's handle.
//! - `Demo`, for headless renders and most tests: made-up photos, nothing on disk, and no call
//!   starts anything.
//! - `Fixture`, for tests: an optional real library, and a scripted answer for each call, landed
//!   on the next `poll`. A call with no answer lands a failure, so a test reaches no picker or
//!   Finder by accident.

use super::{gallery::Gallery, open_panel};
use crate::{
    Library,
    photos::{self, PickResult},
};
use rune::{AppHandle, MenuError, MenuItem, Tx};
use std::{io, path::PathBuf, process::ExitStatus, sync::mpsc::RecvError};

/// What a fixture call lands on the next `poll`.
pub(super) type Landing = Box<dyn FnOnce(&mut Gallery, &mut Tx)>;

pub(super) enum Backend {
    Live {
        handle: AppHandle<Gallery>,
        library: LibraryState,
    },
    /// What the demo gallery shows: its photos, or, for a scene, a library still opening or
    /// one that failed to open.
    Demo(Shown<'static>),
    #[cfg(test)]
    Fixture(Fixture),
}

/// A launched window's library.
pub(super) enum LibraryState {
    Opening,
    Open(Library),
    Unavailable(String),
}

/// What the grid has to show: photos, or why it has none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shown<'a> {
    Photos,
    Opening,
    Unavailable(&'a str),
}

impl Backend {
    /// The open library, when there is one.
    pub(super) fn library(&self) -> Option<&Library> {
        match self {
            Self::Live {
                library: LibraryState::Open(library),
                ..
            } => Some(library),
            Self::Live { .. } | Self::Demo(_) => None,
            #[cfg(test)]
            Self::Fixture(fixture) => fixture.library.as_ref(),
        }
    }

    pub(super) fn shown(&self) -> Shown<'_> {
        match self {
            Self::Live { library, .. } => match library {
                LibraryState::Opening => Shown::Opening,
                LibraryState::Open(_) => Shown::Photos,
                LibraryState::Unavailable(message) => Shown::Unavailable(message),
            },
            Self::Demo(shown) => *shown,
            #[cfg(test)]
            Self::Fixture(_) => Shown::Photos,
        }
    }

    /// Whether the grid can show photos and take imports.
    pub(super) fn is_open(&self) -> bool {
        self.shown() == Shown::Photos
    }

    /// Opens the library on its own thread, with what `open` does there, and lands it through
    /// `land`. Only a live window opens one; the others are made with theirs.
    pub(super) fn open_library<T: Send + 'static>(
        &self,
        open: impl FnOnce() -> Result<T, String> + Send + 'static,
        land: impl FnOnce(&mut Gallery, Result<T, String>, &mut Tx) + Send + 'static,
    ) {
        if let Self::Live { handle, .. } = self {
            spawn(handle, open, land);
        }
    }

    /// Keeps the library that opened, or why it couldn't.
    pub(super) fn library_opened(&mut self, opened: Result<Library, String>) {
        if let Self::Live { library, .. } = self {
            *library = match opened {
                Ok(open) => LibraryState::Open(open),
                Err(message) => LibraryState::Unavailable(message),
            };
        }
    }

    /// Closes the open library, which waits until the catalog has every saved change. Rune ends
    /// the process without dropping the window's state, so the quit has to ask for it.
    pub(super) fn close_library(&mut self) {
        match self {
            Self::Live { library, .. } => *library = LibraryState::Opening,
            Self::Demo(_) => {}
            #[cfg(test)]
            Self::Fixture(fixture) => fixture.library = None,
        }
    }

    /// The fixture's landings since the last `poll`. Empty for any other backend.
    pub(super) fn take_landings(&mut self) -> Vec<Landing> {
        match self {
            #[cfg(test)]
            Self::Fixture(fixture) => std::mem::take(&mut fixture.landings),
            _ => Vec::new(),
        }
    }

    /// Replaces the native menu bar's items. Returns why the bar refused them, or why an
    /// earlier set failed to install.
    pub(super) fn set_menu(&self, items: Vec<MenuItem<Gallery>>) -> Result<(), String> {
        match self {
            Self::Live { handle, .. } => {
                menu_outcome(handle.set_menu(items), handle.take_menu_errors())
            }
            // A demo has no menu bar to refuse.
            Self::Demo(_) => Ok(()),
            #[cfg(test)]
            Self::Fixture(fixture) => {
                let (refused, deferred) = &fixture.menu;
                menu_outcome(refused.clone().map_or(Ok(()), Err), deferred.clone())
            }
        }
    }

    /// Takes an import that no library will run. Deletes the files when they are copies the
    /// app made (`owned`, from Photos), since nothing else will.
    #[allow(
        clippy::disallowed_methods,
        reason = "the door deletes the picker's copies"
    )]
    pub(super) fn drop_import(&mut self, inputs: Vec<PathBuf>, owned: bool) {
        match self {
            Self::Live { .. } => {
                if owned {
                    photos::cleanup_import(&inputs);
                }
            }
            // Nothing can reach a demo gallery from outside, so it never has copies to delete.
            Self::Demo(_) => {}
            #[cfg(test)]
            Self::Fixture(fixture) => fixture.dropped.push((inputs, owned)),
        }
    }

    /// Shows `source` in Finder. `land` gets whether Finder could.
    #[allow(clippy::disallowed_methods, reason = "the door runs `open`")]
    pub(super) fn reveal(
        &mut self,
        source: PathBuf,
        land: impl FnOnce(&mut Gallery, Result<(), String>) + Send + 'static,
    ) {
        match self {
            Self::Live { handle, .. } => spawn(
                handle,
                move || {
                    open_outcome(
                        std::process::Command::new("open")
                            .arg("-R")
                            .arg(source)
                            .status(),
                    )
                },
                move |gallery, shown, _| land(gallery, shown),
            ),
            Self::Demo(_) => {}
            #[cfg(test)]
            Self::Fixture(fixture) => {
                let answer = fixture.take("show in Finder", |answer| match answer {
                    Answer::Reveal(status) => Ok(status),
                    other => Err(other),
                });
                fixture.land(answer.and_then(open_outcome), move |gallery, shown, _| {
                    land(gallery, shown);
                });
            }
        }
    }

    /// Shows the Import… panel. `land` gets the chosen files and folders (none when the person
    /// cancels). Returns whether the panel shows, or why it can't.
    pub(super) fn choose_files(
        &mut self,
        land: impl FnOnce(&mut Gallery, Result<Vec<PathBuf>, String>) + Send + 'static,
    ) -> Result<bool, String> {
        match self {
            Self::Live { handle, .. } => {
                let receiver = open_panel::open().map_err(|error| format!("{error:#}"))?;
                spawn(
                    handle,
                    move || chosen_files(receiver.recv()),
                    move |gallery, paths, _| land(gallery, paths),
                );
                Ok(true)
            }
            Self::Demo(_) => Ok(false),
            #[cfg(test)]
            Self::Fixture(fixture) => {
                let answer = fixture.take("choose files", |answer| match answer {
                    Answer::Files(received) => Ok(received),
                    other => Err(other),
                });
                fixture.land(answer.and_then(chosen_files), move |gallery, paths, _| {
                    land(gallery, paths);
                });
                Ok(true)
            }
        }
    }

    /// Shows the Photos picker, which copies what the person picks under `import_root`. `land`
    /// gets the picker's result, or an error when it closed without one. Returns whether the
    /// picker shows, or why it can't.
    pub(super) fn choose_from_photos(
        &mut self,
        import_root: PathBuf,
        land: impl FnOnce(&mut Gallery, Result<PickResult, String>) + Send + 'static,
    ) -> Result<bool, String> {
        match self {
            Self::Live { handle, .. } => {
                let receiver = photos::open(import_root).map_err(|error| format!("{error:#}"))?;
                spawn(
                    handle,
                    move || picked(receiver.recv()),
                    move |gallery, result, _| land(gallery, result),
                );
                Ok(true)
            }
            Self::Demo(_) => Ok(false),
            #[cfg(test)]
            Self::Fixture(fixture) => {
                let answer = fixture.take("choose from Photos", |answer| match answer {
                    Answer::Photos(received) => Ok(received),
                    other => Err(other),
                });
                fixture.land(answer.and_then(picked), move |gallery, result, _| {
                    land(gallery, result);
                });
                Ok(true)
            }
        }
    }
}

/// Runs `work` on its own thread and lands its answer on the UI thread through `land`.
#[allow(clippy::disallowed_methods, reason = "the door's one thread spawn")]
fn spawn<T: Send + 'static>(
    handle: &AppHandle<Gallery>,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
    land: impl FnOnce(&mut Gallery, Result<T, String>, &mut Tx) + Send + 'static,
) {
    let handle = handle.clone();
    std::thread::spawn(move || {
        let answer = work();
        // `update`, not `update_if`: its frame runs `poll`, which owns the timed wakes. An
        // `update_if` that returned false would run no `poll`, so a landing that needs one
        // would also have to `wake_after(Duration::ZERO)`.
        handle.update(move |gallery: &mut Gallery, tx| land(gallery, answer, tx));
    });
}

/// A platform with no menu bar (Linux) is no failure; any other refusal is.
pub(super) fn menu_outcome(
    set: Result<(), MenuError>,
    deferred: Vec<MenuError>,
) -> Result<(), String> {
    match set {
        Err(MenuError::Unsupported) | Ok(()) => {}
        Err(error) => return Err(error.to_string()),
    }
    deferred
        .into_iter()
        .find(|error| *error != MenuError::Unsupported)
        .map_or(Ok(()), |error| Err(error.to_string()))
}

/// What `open -R` gave: Finder showed the file only when `open` ran and exited with success.
pub(super) fn open_outcome(status: io::Result<ExitStatus>) -> Result<(), String> {
    let status = status.map_err(|error| format!("open: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("open -R {status}"))
    }
}

/// What the Import… panel sent. A panel that closed without sending chose nothing.
pub(super) fn chosen_files(
    received: Result<Vec<PathBuf>, RecvError>,
) -> Result<Vec<PathBuf>, String> {
    Ok(received.unwrap_or_default())
}

/// What the Photos picker sent, or an error when it closed without a result.
pub(super) fn picked(received: Result<PickResult, RecvError>) -> Result<PickResult, String> {
    received.map_err(|_| "the picker closed without a result".to_owned())
}

/// A test's backend: an optional real library, and the answers its calls get, in order.
#[cfg(test)]
#[derive(Default)]
pub(super) struct Fixture {
    library: Option<Library>,
    answers: std::collections::VecDeque<Answer>,
    landings: Vec<Landing>,
    /// What the menu bar answers each `set_menu`: why the set failed, if it did, and the errors
    /// that deferred installs report.
    menu: (Option<MenuError>, Vec<MenuError>),
    /// The imports that reached no library, and whether the app owned their files.
    dropped: Vec<(Vec<PathBuf>, bool)>,
    /// Stands in for the host's wake-up, so a test can count the wakes the library asks for.
    waker: Option<rune::Waker>,
}

/// A scripted answer to one call: what the outside world gave back, before the window reads
/// it, so the test runs the same reading as a live window.
#[cfg(test)]
#[derive(Debug)]
pub(super) enum Answer {
    /// What the Import… panel's channel gave.
    Files(Result<Vec<PathBuf>, RecvError>),
    /// What the Photos picker's channel gave.
    Photos(Result<PickResult, RecvError>),
    /// What running `open -R` gave.
    Reveal(io::Result<ExitStatus>),
}

#[cfg(test)]
impl Fixture {
    #[cfg(feature = "vips")]
    pub(super) fn with_library(library: Library) -> Self {
        Self {
            library: Some(library),
            ..Self::default()
        }
    }

    /// Adds `answer` after the answers already scripted.
    pub(super) fn answer(mut self, answer: Answer) -> Self {
        self.answers.push_back(answer);
        self
    }

    /// Answers every `set_menu` with `set`, then `deferred` as the bar's later errors.
    pub(super) fn menu_answer(
        mut self,
        set: Result<(), MenuError>,
        deferred: Vec<MenuError>,
    ) -> Self {
        self.menu = (set.err(), deferred);
        self
    }

    /// The imports that reached no library, and whether the app owned their files.
    pub(super) fn dropped(&self) -> &[(Vec<PathBuf>, bool)] {
        &self.dropped
    }

    /// Wakes `waker` in place of the host's wake-up.
    #[cfg(feature = "vips")]
    pub(super) fn waking(mut self, waker: rune::Waker) -> Self {
        self.waker = Some(waker);
        self
    }

    pub(super) fn library(&self) -> Option<&Library> {
        self.library.as_ref()
    }

    pub(super) fn waker(&self) -> Option<&rune::Waker> {
        self.waker.as_ref()
    }

    /// The next answer, when `pick` takes it for `call`. Any other answer, or none, is a
    /// failure that names the call.
    fn take<T>(
        &mut self,
        call: &str,
        pick: impl FnOnce(Answer) -> Result<T, Answer>,
    ) -> Result<T, String> {
        let Some(answer) = self.answers.pop_front() else {
            return Err(format!("{call}: the fixture has no answer"));
        };
        pick(answer).map_err(|other| format!("{call}: the fixture's next answer is {other:?}"))
    }

    /// Lands `answer` through `land` on the next `poll`.
    fn land<T: 'static>(
        &mut self,
        answer: Result<T, String>,
        land: impl FnOnce(&mut Gallery, Result<T, String>, &mut Tx) + 'static,
    ) {
        self.landings
            .push(Box::new(move |gallery, tx| land(gallery, answer, tx)));
    }
}
