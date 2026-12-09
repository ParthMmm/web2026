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
use rune::MenuError;
use std::{
    io, os::unix::process::ExitStatusExt, path::PathBuf, process::ExitStatus, sync::mpsc::RecvError,
};

fn on(fixture: Fixture) -> rune::Runtime<Gallery> {
    let mut gallery = Gallery::demo();
    gallery.backend = Backend::Fixture(fixture);
    runtime(gallery)
}

/// The fixture the runtime's gallery has.
fn fixture(rt: &rune::Runtime<Gallery>) -> &Fixture {
    let Backend::Fixture(fixture) = &rt.state.backend else {
        unreachable!("the test made a fixture backend")
    };
    fixture
}

#[test]
fn a_cancelled_import_panel_ends_the_pick_and_imports_nothing() {
    let mut rt = on(Fixture::default().answer(Answer::Files(Ok(Vec::new()))));
    rt.update_if(|gallery, _| {
        gallery.choose_files();
        true
    });
    assert!(rt.state.imports.picking());
    settle(&mut rt);
    assert!(!rt.state.imports.picking());
    assert!(fixture(&rt).dropped().is_empty());
    assert!(rt.state.status().is_empty());
}

#[test]
fn files_chosen_in_the_import_panel_are_imported_as_the_persons_own() {
    let chosen = vec![PathBuf::from("/a.jpg"), PathBuf::from("/b")];
    let mut rt = on(Fixture::default().answer(Answer::Files(Ok(chosen.clone()))));
    rt.update_if(|gallery, _| {
        gallery.choose_files();
        true
    });
    settle(&mut rt);
    assert!(!rt.state.imports.picking());
    // The fixture has no library, so the import reaches the door's drop, unowned: the
    // person's own files are never deleted.
    assert_eq!(fixture(&rt).dropped(), [(chosen, false)]);
}

#[test]
fn photos_copies_no_library_takes_go_to_the_door_to_be_deleted() {
    let copies = vec![PathBuf::from("/imports/session-1/photo-000000.jpg")];
    let picked = Picked {
        copies: copies.clone(),
        failures: Vec::new(),
    };
    let mut rt = on(Fixture::default().answer(Answer::Photos(Ok(Ok(picked)))));
    rt.update_if(|gallery, _| {
        gallery.choose_from_photos();
        true
    });
    settle(&mut rt);
    assert_eq!(fixture(&rt).dropped(), [(copies, true)]);
}

#[test]
fn a_picker_that_closed_without_a_result_ends_the_pick_quietly() {
    let mut rt = on(Fixture::default().answer(Answer::Photos(Err(RecvError))));
    rt.update_if(|gallery, _| {
        gallery.choose_from_photos();
        true
    });
    assert!(rt.state.imports.picking());
    settle(&mut rt);
    assert!(!rt.state.imports.picking());
    assert!(fixture(&rt).dropped().is_empty());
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
    let mut gallery = Gallery::demo();
    let landed = |gallery: &mut Gallery| gallery.set_status("landed");
    assert_eq!(
        gallery
            .backend
            .choose_files(move |gallery, _| landed(gallery)),
        Ok(false)
    );
    assert_eq!(
        gallery
            .backend
            .choose_from_photos(PathBuf::new(), move |gallery, _| landed(gallery)),
        Ok(false)
    );
    gallery
        .backend
        .reveal(PathBuf::from("/a.jpg"), move |gallery, _| landed(gallery));
    assert!(gallery.backend.take_landings().is_empty());

    // Through the window: the demo gallery has a focused photo, so each press reaches the door.
    let mut rt = runtime(Gallery::demo());
    assert!(rt.state.focused_photo().is_some());
    rt.update_if(|gallery, _| {
        gallery.choose_files();
        gallery.choose_from_photos();
        gallery.reveal_selected();
        true
    });
    assert!(!rt.state.imports.picking());
    settle(&mut rt);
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
fn the_status_line_says_when_the_menu_bar_refuses_and_the_window_does_not_retry() {
    let refused = MenuError::Invalid("no title".into());
    let mut rt = on(Fixture::default().menu_answer(Err(refused.clone()), Vec::new()));
    let said = format!("Couldn't update the menu bar: {refused}");
    rt.update_if(|gallery, _| {
        gallery.set_status(String::new());
        gallery.sidebar_hidden = !gallery.sidebar_hidden;
        true
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.status(), said);
    // The menu state is kept, so the next frame asks the bar nothing.
    rt.update_if(|gallery, _| {
        gallery.set_status(String::new());
        true
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.status().is_empty(), "{}", rt.state.status());
}

#[test]
fn a_menu_bar_that_takes_the_items_says_nothing() {
    let mut rt = on(Fixture::default().menu_answer(Err(MenuError::Unsupported), Vec::new()));
    rt.update_if(|gallery, _| {
        gallery.sidebar_hidden = !gallery.sidebar_hidden;
        true
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.status().is_empty(), "{}", rt.state.status());
}

#[test]
fn a_menu_bar_the_platform_lacks_is_no_failure_but_a_rejected_one_is() {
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
    // A missing menu bar, now or deferred, hides no real refusal.
    assert_eq!(
        service::menu_outcome(
            Err(MenuError::Unsupported),
            vec![MenuError::Backend("NSMenu".into())]
        ),
        Err(MenuError::Backend("NSMenu".into()).to_string())
    );
    assert_eq!(
        service::menu_outcome(
            Ok(()),
            vec![MenuError::Unsupported, MenuError::Backend("NSMenu".into())]
        ),
        Err(MenuError::Backend("NSMenu".into()).to_string())
    );
    assert_eq!(
        service::menu_outcome(Ok(()), vec![MenuError::Unsupported]),
        Ok(())
    );
}
