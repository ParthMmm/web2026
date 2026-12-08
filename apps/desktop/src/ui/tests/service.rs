//! The window's door to the outside in tests. A fixture backend answers each call from its
//! script, through the same reading a live window gives the real answer, and lands it on the
//! next frame; a call with no answer lands a failure, so no test reaches a picker, the disk or
//! the network by accident.

use super::{runtime, settle};
use crate::{
    photos::Picked,
    ui::{
        format,
        gallery::Gallery,
        service::{self, Answer, Backend, Fixture},
    },
};
use std::{
    io, os::unix::process::ExitStatusExt, path::PathBuf, process::ExitStatus, sync::mpsc::RecvError,
};

fn on(fixture: Fixture) -> rune::Runtime<Gallery> {
    let mut gallery = Gallery::demo();
    gallery.backend = Backend::Fixture(fixture);
    runtime(gallery)
}

#[test]
fn a_call_with_no_answer_lands_its_failure_on_the_next_frame() {
    let mut rt = on(Fixture::default());
    rt.update_if(|gallery, _| {
        let shown = gallery.backend.choose_files(|gallery, paths| {
            gallery.set_status(paths.unwrap_err());
        });
        assert_eq!(shown, Ok(true));
        false
    });
    assert!(
        rt.state.status().is_empty(),
        "nothing lands before the next poll"
    );
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.status(), "choose files: the fixture has no answer");
}

#[test]
fn an_answer_for_another_call_is_a_failure() {
    let mut rt = on(Fixture::default().answer(Answer::Files(Ok(Vec::new()))));
    rt.update_if(|gallery, _| {
        let _ = gallery
            .backend
            .choose_from_photos(PathBuf::new(), |gallery, result| {
                gallery.set_status(result.unwrap_err());
            });
        false
    });
    rt.frame(1.0 / 60.0);
    assert!(
        rt.state
            .status()
            .starts_with("choose from Photos: the fixture's next answer is Files("),
        "{}",
        rt.state.status()
    );
}

#[test]
fn import_on_a_fixture_shows_the_panel_and_a_cancel_ends_the_pick() {
    let mut rt = on(Fixture::default().answer(Answer::Files(Ok(Vec::new()))));
    let photos = rt.state.photos.len();
    rt.update_if(|gallery, _| {
        gallery.choose_files();
        true
    });
    assert!(rt.state.imports.picking());
    settle(&mut rt);
    assert!(!rt.state.imports.picking());
    assert_eq!(rt.state.photos.len(), photos);
    assert!(rt.state.status().is_empty());
}

#[test]
fn photos_that_could_not_load_are_said_when_the_picker_brings_nothing_else() {
    let picked = Picked {
        copies: Vec::new(),
        failures: vec!["the asset is in iCloud".into(), "another".into()],
    };
    let mut rt = on(Fixture::default().answer(Answer::Photos(Ok(Ok(picked)))));
    rt.update_if(|gallery, _| {
        gallery.choose_from_photos();
        true
    });
    assert!(rt.state.imports.picking());
    settle(&mut rt);
    assert!(!rt.state.imports.picking());
    assert_eq!(
        rt.state.status(),
        format::photos_not_loaded(2, "the asset is in iCloud")
    );
}

#[test]
fn a_picker_that_failed_says_why() {
    let mut rt = on(Fixture::default().answer(Answer::Photos(Ok(Err("no access".into())))));
    rt.update_if(|gallery, _| {
        gallery.choose_from_photos();
        true
    });
    settle(&mut rt);
    assert_eq!(rt.state.status(), "Couldn't import from Photos: no access");
}

#[test]
fn the_demo_backend_starts_nothing() {
    let mut rt = runtime(Gallery::demo());
    rt.update_if(|gallery, _| {
        gallery.choose_files();
        gallery.choose_from_photos();
        gallery.reveal_selected();
        true
    });
    assert!(!rt.state.imports.picking());
    assert!(rt.state.status().is_empty());
}

#[test]
fn a_panel_that_closed_without_sending_chose_nothing() {
    let chosen = vec![PathBuf::from("/a.jpg")];
    assert_eq!(service::chosen_files(Ok(chosen.clone())), Ok(chosen));
    assert_eq!(service::chosen_files(Err(RecvError)), Ok(Vec::new()));
}

#[test]
fn a_picker_that_closed_without_a_result_is_an_error() {
    assert_eq!(
        service::picked(Ok(Ok(Picked::default()))),
        Ok(Ok(Picked::default()))
    );
    assert_eq!(
        service::picked(Err(RecvError)),
        Err("the picker closed without a result".to_owned())
    );
}

/// Shows the focused photo in Finder on a fixture that answers `open -R` with `answer`, and
/// returns what the status bar says.
fn reveal_answered(answer: io::Result<ExitStatus>) -> String {
    let mut rt = on(Fixture::default().answer(Answer::Reveal(answer)));
    rt.update_if(|gallery, _| {
        gallery.reveal_selected();
        true
    });
    settle(&mut rt);
    rt.state.status().to_owned()
}

#[test]
fn show_in_finder_says_when_finder_could_not_show_the_photo() {
    // `open` ran, and exited 1: Finder showed nothing.
    assert_eq!(
        reveal_answered(Ok(ExitStatus::from_raw(1 << 8))),
        "Couldn't show the original in Finder: open -R exit status: 1"
    );
    assert_eq!(
        reveal_answered(Err(io::Error::from(io::ErrorKind::NotFound))),
        format!(
            "Couldn't show the original in Finder: open: {}",
            io::Error::from(io::ErrorKind::NotFound)
        )
    );
}

#[test]
fn show_in_finder_says_nothing_when_finder_shows_the_photo() {
    assert_eq!(reveal_answered(Ok(ExitStatus::from_raw(0))), "");
}

#[test]
fn a_menu_bar_the_platform_lacks_is_no_failure_but_a_rejected_one_is() {
    use rune::MenuError;
    assert_eq!(
        service::menu_outcome(Err(MenuError::Unsupported), Vec::new()),
        Ok(())
    );
    assert_eq!(service::menu_outcome(Ok(()), Vec::new()), Ok(()));
    assert_eq!(
        service::menu_outcome(Err(MenuError::Invalid("no title".into())), Vec::new()),
        Err(MenuError::Invalid("no title".into()).to_string())
    );
    assert_eq!(
        service::menu_outcome(Ok(()), vec![MenuError::Backend("NSMenu".into())]),
        Err(MenuError::Backend("NSMenu".into()).to_string())
    );
}
