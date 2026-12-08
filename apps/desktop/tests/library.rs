// These tests run the real libvips 8.18.3: `cargo test --features desktop,vips`.
#![cfg(feature = "vips")]

use exif::{Field, In, Rational, Tag, Value, experimental::Writer};
use image::{ImageEncoder, Rgb, RgbImage, codecs::jpeg::JpegEncoder};
use photo_prototype::{
    DerivativeSize, Event, ImportOutcome, ImportSummary, Library, LibraryOptions, PhotoId,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(20);

fn write_jpeg(path: &Path, image: &RgbImage, exif: Option<Vec<u8>>, icc: Option<Vec<u8>>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut encoder = JpegEncoder::new_with_quality(std::fs::File::create(path).unwrap(), 92);
    if let Some(exif) = exif {
        encoder.set_exif_metadata(exif).unwrap();
    }
    if let Some(icc) = icc {
        encoder.set_icc_profile(icc).unwrap();
    }
    encoder
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
}

fn solid(path: &Path, width: u32, height: u32, color: [u8; 3]) {
    write_jpeg(
        path,
        &RgbImage::from_pixel(width, height, Rgb(color)),
        None,
        None,
    );
}

fn exif_block(fields: &[Field]) -> Vec<u8> {
    let mut writer = Writer::new();
    for field in fields {
        writer.push_field(field);
    }
    let mut buffer = std::io::Cursor::new(Vec::new());
    writer.write(&mut buffer, false).unwrap();
    buffer.into_inner()
}

fn field(tag: Tag, value: Value) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    }
}

fn open(root: &Path) -> Library {
    Library::open(LibraryOptions::new(root)).unwrap()
}

fn import(library: &Library, inputs: &[PathBuf]) -> (Vec<(PathBuf, ImportOutcome)>, ImportSummary) {
    library.import(inputs.to_vec());
    let mut outcomes = Vec::new();
    loop {
        match library.recv_timeout(TIMEOUT).expect("import stalled") {
            Event::Imported {
                source, outcome, ..
            } => outcomes.push((source, outcome)),
            Event::ImportFinished { summary } => return (outcomes, summary),
            _ => {}
        }
    }
}

fn added_id(outcome: &ImportOutcome) -> PhotoId {
    match outcome {
        ImportOutcome::Added(photo) => photo.id.clone(),
        other => panic!("Expected a new photo, got {other:?}"),
    }
}

fn wait_for_desktop(library: &Library, id: &PhotoId) -> Result<PathBuf, String> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match library.recv_timeout(remaining).expect("preview stalled") {
            Event::Ready {
                id: ready,
                size: DerivativeSize::Desktop,
                path,
                ..
            } if &ready == id => return Ok(path),
            Event::DerivativeFailed {
                id: failed,
                size: DerivativeSize::Desktop,
                message,
            } if &failed == id => return Err(message),
            _ => {}
        }
    }
}

fn first_pixel(path: &Path) -> [u8; 3] {
    image::open(path).unwrap().to_rgb8().get_pixel(0, 0).0
}

#[test]
fn an_imported_photo_survives_restart_without_reimporting_and_the_original_is_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("photo.JPG");
    solid(&source, 1200, 800, [120, 80, 40]);
    let original = std::fs::read(&source).unwrap();
    let root = temp.path().join("library");

    let library = open(&root);
    let (outcomes, summary) = import(&library, std::slice::from_ref(&source));
    assert_eq!(summary.added, 1);
    let id = added_id(&outcomes[0].1);
    let grid = library.derivative_path(&id, DerivativeSize::Grid);
    assert_eq!(image::image_dimensions(&grid).unwrap(), (480, 320));
    assert_eq!(
        image::ImageFormat::from_path(&grid).unwrap(),
        image::ImageFormat::WebP
    );
    let grid_modified = std::fs::metadata(&grid).unwrap().modified().unwrap();
    drop(library);

    let reopened = open(&root);
    let photos = reopened.photos();
    assert_eq!(photos.len(), 1);
    assert_eq!((photos[0].width, photos[0].height), (1200, 800));
    assert_eq!(photos[0].source, source.canonicalize().unwrap());
    assert!(!photos[0].source_missing);
    let (outcomes, summary) = import(&reopened, std::slice::from_ref(&source));
    assert_eq!(summary.unchanged, 1);
    assert_eq!(outcomes[0].1, ImportOutcome::Unchanged(id));
    assert_eq!(
        std::fs::metadata(&grid).unwrap().modified().unwrap(),
        grid_modified
    );
    assert_eq!(std::fs::read(source).unwrap(), original);
}

#[test]
fn nested_folders_and_overlapping_selections_import_each_source_once() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("imports");
    let sources = [
        folder.join("photo.jpg"),
        folder.join("2025/photo.JPG"),
        folder.join("2025/trip/exports/photo.JPG"),
        folder.join("2024/photo.JpEg"),
    ];
    for (ix, source) in sources.iter().enumerate() {
        solid(source, 60, 40, [ix as u8 * 40, 80, 40]);
    }
    std::fs::create_dir_all(folder.join("2025/trip/empty")).unwrap();
    std::fs::write(folder.join("2025/trip/notes.txt"), b"not a photo").unwrap();

    let library = open(&temp.path().join("library"));
    let (outcomes, summary) = import(
        &library,
        &[folder.clone(), folder.join("2025"), sources[2].clone()],
    );
    assert_eq!(summary.added, 4, "{outcomes:?}");
    assert_eq!(outcomes.len(), 4);
    let photos = library.current_photos().unwrap();
    for source in &sources {
        let source = source.canonicalize().unwrap();
        assert!(
            photos.iter().any(|photo| photo.source == source),
            "Missing {source:?}"
        );
    }
}

#[test]
fn duplicates_are_detected_by_content_not_by_file_name() {
    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().join("a/photo.jpg");
    let renamed = temp.path().join("b/renamed.jpg");
    let same_name_other_content = temp.path().join("c/photo.jpg");
    solid(&original, 60, 40, [10, 30, 90]);
    std::fs::create_dir_all(renamed.parent().unwrap()).unwrap();
    std::fs::copy(&original, &renamed).unwrap();
    solid(&same_name_other_content, 60, 40, [200, 30, 90]);

    let library = open(&temp.path().join("library"));
    let (outcomes, summary) = import(
        &library,
        &[original.clone(), renamed.clone(), same_name_other_content],
    );
    assert_eq!((summary.added, summary.duplicates), (2, 1), "{outcomes:?}");
    let photos = library.current_photos().unwrap();
    assert_eq!(photos.len(), 2);
    let shared = photos
        .iter()
        .find(|photo| photo.source == original.canonicalize().unwrap())
        .unwrap();
    assert_eq!(shared.source_count, 2);
}

#[test]
fn damaged_files_fail_individually_are_remembered_and_can_be_retried() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("imports");
    solid(&folder.join("good.jpg"), 60, 40, [10, 30, 90]);
    std::fs::write(folder.join("not-a-jpeg.jpg"), b"not a JPEG").unwrap();
    let complete = temp.path().join("complete.jpg");
    write_jpeg(
        &complete,
        &RgbImage::from_fn(400, 300, |x, y| Rgb([x as u8, y as u8, 90])),
        None,
        None,
    );
    let bytes = std::fs::read(&complete).unwrap();
    std::fs::write(folder.join("truncated.jpg"), &bytes[..bytes.len() / 2]).unwrap();
    let root = temp.path().join("library");

    let library = open(&root);
    let (outcomes, summary) = import(&library, std::slice::from_ref(&folder));
    assert_eq!((summary.added, summary.failed), (1, 2), "{outcomes:?}");
    for (source, outcome) in &outcomes {
        if let ImportOutcome::Failed(message) = outcome {
            assert!(!message.is_empty(), "{source:?}");
        }
    }
    drop(library);

    let reopened = open(&root);
    let failed: Vec<_> = reopened
        .failures()
        .iter()
        .map(|failure| failure.path.file_name().unwrap().to_owned())
        .collect();
    assert_eq!(failed, ["not-a-jpeg.jpg", "truncated.jpg"]);
    solid(&folder.join("not-a-jpeg.jpg"), 60, 40, [90, 30, 10]);
    let (_, summary) = import(&reopened, &[folder.join("not-a-jpeg.jpg")]);
    assert_eq!(summary.added, 1);
    reopened.clear_failures();
    while !matches!(
        reopened.recv_timeout(TIMEOUT).unwrap(),
        Event::FailuresCleared
    ) {}
    drop(reopened);
    assert!(open(&root).failures().is_empty());
}

#[test]
fn exif_orientation_is_applied_to_dimensions_and_derivatives() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rotated.jpg");
    let exif = exif_block(&[field(Tag::Orientation, Value::Short(vec![6]))]);
    write_jpeg(
        &source,
        &RgbImage::from_pixel(60, 40, Rgb([0, 90, 200])),
        Some(exif),
        None,
    );

    let library = open(&temp.path().join("library"));
    let (outcomes, _) = import(&library, &[source]);
    let ImportOutcome::Added(photo) = &outcomes[0].1 else {
        panic!("{outcomes:?}")
    };
    assert_eq!((photo.width, photo.height), (40, 60));
    let grid = library.derivative_path(&photo.id, DerivativeSize::Grid);
    assert_eq!(image::image_dimensions(grid).unwrap(), (40, 60));
}

#[test]
fn icc_profiles_convert_to_srgb_and_invalid_profiles_fall_back_to_srgb() {
    let display_p3 = std::fs::read("/System/Library/ColorSync/Profiles/Display P3.icc")
        .expect("macOS ships the Display P3 profile");
    let temp = tempfile::tempdir().unwrap();
    let pixels = RgbImage::from_pixel(64, 64, Rgb([40, 180, 60]));
    let untagged = temp.path().join("untagged.jpg");
    let tagged = temp.path().join("display-p3.jpg");
    let invalid = temp.path().join("invalid-profile.jpg");
    write_jpeg(&untagged, &pixels, None, None);
    write_jpeg(&tagged, &pixels, None, Some(display_p3));
    write_jpeg(
        &invalid,
        &pixels,
        None,
        Some(b"not an ICC profile".repeat(8)),
    );

    let library = open(&temp.path().join("library"));
    let (outcomes, summary) = import(&library, &[untagged, tagged, invalid]);
    assert_eq!(summary.added, 3, "{outcomes:?}");
    let pixel = |name: &str| {
        let (_, outcome) = outcomes
            .iter()
            .find(|(source, _)| source.file_name().unwrap() == name)
            .unwrap();
        first_pixel(&library.derivative_path(&added_id(outcome), DerivativeSize::Grid))
    };
    let untagged_pixel = pixel("untagged.jpg");
    let p3_pixel = pixel("display-p3.jpg");
    let distance =
        |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
    assert!(
        distance(untagged_pixel, p3_pixel) > 8,
        "Display P3 green must become more saturated sRGB: {untagged_pixel:?} vs {p3_pixel:?}"
    );
    assert!(distance(untagged_pixel, pixel("invalid-profile.jpg")) <= 2);
}

#[test]
fn photographic_metadata_is_stored_and_private_tags_never_reach_the_catalog_or_derivatives() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("shot.jpg");
    let exif = exif_block(&[
        field(Tag::Make, Value::Ascii(vec![b"Canon".to_vec()])),
        field(Tag::Model, Value::Ascii(vec![b"Canon EOS R5".to_vec()])),
        field(
            Tag::BodySerialNumber,
            Value::Ascii(vec![b"SERIAL-8675309".to_vec()]),
        ),
        field(
            Tag::LensModel,
            Value::Ascii(vec![b"RF85mm F1.2 L USM".to_vec()]),
        ),
        field(Tag::PhotographicSensitivity, Value::Short(vec![400])),
        field(
            Tag::ExposureTime,
            Value::Rational(vec![Rational { num: 1, denom: 250 }]),
        ),
        field(
            Tag::FNumber,
            Value::Rational(vec![Rational { num: 28, denom: 10 }]),
        ),
        field(
            Tag::FocalLength,
            Value::Rational(vec![Rational { num: 85, denom: 1 }]),
        ),
        field(
            Tag::DateTimeOriginal,
            Value::Ascii(vec![b"2025:09:12 18:04:31".to_vec()]),
        ),
        field(
            Tag::OffsetTimeOriginal,
            Value::Ascii(vec![b"-07:00".to_vec()]),
        ),
        Field {
            tag: Tag::GPSLatitude,
            ifd_num: In::PRIMARY,
            value: Value::Rational(vec![
                Rational { num: 37, denom: 1 },
                Rational { num: 46, denom: 1 },
                Rational { num: 30, denom: 1 },
            ]),
        },
    ]);
    write_jpeg(
        &source,
        &RgbImage::from_pixel(80, 60, Rgb([60, 60, 60])),
        Some(exif),
        None,
    );
    let root = temp.path().join("library");

    let library = open(&root);
    let (outcomes, _) = import(&library, &[source]);
    let id = added_id(&outcomes[0].1);
    drop(library);
    let reopened = open(&root);
    let photo = &reopened.photos()[0];
    let metadata = &photo.metadata;
    assert_eq!(
        metadata.exposure_summary().as_deref(),
        Some("ISO 400 · 1/250 s · f/2.8 · 85 mm")
    );
    assert_eq!(metadata.camera().as_deref(), Some("Canon EOS R5"));
    assert_eq!(metadata.lens.as_deref(), Some("RF85mm F1.2 L USM"));
    assert_eq!(
        metadata
            .captured_at
            .as_ref()
            .map(ToString::to_string)
            .as_deref(),
        Some("2025-09-12 18:04 (UTC-07:00)")
    );

    drop(reopened);
    for file in std::fs::read_dir(&root).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            assert!(
                !bytes.windows(14).any(|window| window == b"SERIAL-8675309"),
                "Serial number leaked into {path:?}"
            );
        }
    }
    let grid = root.join("derivatives").join(format!("{id}-grid.webp"));
    let bytes = std::fs::read(&grid).unwrap();
    for chunk in [b"EXIF", b"ICCP", b"XMP "] {
        assert!(
            !bytes.windows(4).any(|window| window == chunk),
            "{chunk:?} in derivative"
        );
    }
}

#[test]
fn malformed_metadata_does_not_block_an_import() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("odd.jpg");
    let exif = exif_block(&[
        field(
            Tag::DateTimeOriginal,
            Value::Ascii(vec![b"0000:00:00 00:00:00".to_vec()]),
        ),
        field(
            Tag::FNumber,
            Value::Rational(vec![Rational { num: 0, denom: 0 }]),
        ),
        field(Tag::Orientation, Value::Short(vec![42])),
    ]);
    write_jpeg(
        &source,
        &RgbImage::from_pixel(60, 40, Rgb([1, 2, 3])),
        Some(exif),
        None,
    );

    let library = open(&temp.path().join("library"));
    let (outcomes, _) = import(&library, &[source]);
    let ImportOutcome::Added(photo) = &outcomes[0].1 else {
        panic!("{outcomes:?}")
    };
    assert_eq!((photo.width, photo.height), (60, 40));
    assert_eq!(photo.metadata.captured_at, None);
    assert_eq!(photo.metadata.f_number, None);
}

#[test]
fn a_moved_original_is_flagged_missing_and_reconnected_by_importing_it_again() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("before/photo.jpg");
    let moved = temp.path().join("after/photo.jpg");
    solid(&source, 600, 400, [30, 60, 90]);
    let root = temp.path().join("library");
    let library = open(&root);
    let (outcomes, _) = import(&library, std::slice::from_ref(&source));
    let id = added_id(&outcomes[0].1);
    drop(library);

    std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
    std::fs::rename(&source, &moved).unwrap();
    let reopened = open(&root);
    assert!(reopened.photos()[0].source_missing);
    assert!(
        reopened
            .derivative_path(&id, DerivativeSize::Grid)
            .is_file()
    );
    reopened.request_preview(&id);
    let message = wait_for_desktop(&reopened, &id).unwrap_err();
    assert!(message.contains("missing"), "{message}");

    let (outcomes, summary) = import(&reopened, std::slice::from_ref(&moved));
    assert_eq!(summary.relinked, 1, "{outcomes:?}");
    reopened.request_preview(&id);
    assert!(wait_for_desktop(&reopened, &id).is_ok());
    drop(reopened);
    let restored = open(&root);
    let photo = &restored.photos()[0];
    assert!(!photo.source_missing);
    assert_eq!(photo.source, moved.canonicalize().unwrap());
}

#[test]
fn replacing_an_originals_content_in_place_replaces_its_photo() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("photo.jpg");
    solid(&source, 60, 40, [30, 60, 90]);
    let library = open(&temp.path().join("library"));
    let (outcomes, _) = import(&library, std::slice::from_ref(&source));
    let first = added_id(&outcomes[0].1);

    std::thread::sleep(Duration::from_millis(20));
    solid(&source, 80, 40, [90, 60, 30]);
    library.import(vec![source]);
    let mut removed = None;
    let mut added = None;
    loop {
        match library.recv_timeout(TIMEOUT).unwrap() {
            Event::Removed { id } => removed = Some(id),
            Event::Imported { outcome, .. } => added = Some(added_id(&outcome)),
            Event::ImportFinished { .. } => break,
            _ => {}
        }
    }
    assert_eq!(removed, Some(first.clone()));
    assert_ne!(added, Some(first.clone()));
    assert_eq!(library.current_photos().unwrap().len(), 1);
    assert!(
        !library
            .derivative_path(&first, DerivativeSize::Grid)
            .exists()
    );
}

#[test]
fn opening_a_photo_waits_for_at_most_one_in_flight_background_import() {
    let temp = tempfile::tempdir().unwrap();
    let small = temp.path().join("small.jpg");
    solid(&small, 600, 400, [20, 90, 130]);
    let library = open(&temp.path().join("library"));
    let (outcomes, _) = import(&library, &[small]);
    let small_id = added_id(&outcomes[0].1);

    let large: Vec<PathBuf> = (0..4)
        .map(|ix| {
            let path = temp.path().join(format!("large-{ix}.jpg"));
            write_jpeg(
                &path,
                &RgbImage::from_fn(4000, 3000, |x, y| {
                    Rgb([ix * 60, (x % 256) as u8, (y % 256) as u8])
                }),
                None,
                None,
            );
            path
        })
        .collect();
    library.import(large);
    library.request_preview(&small_id);
    let mut imports_before_preview = 0;
    loop {
        match library.recv_timeout(TIMEOUT).unwrap() {
            Event::Imported { .. } => imports_before_preview += 1,
            Event::Ready {
                size: DerivativeSize::Desktop,
                id,
                path,
                ..
            } if id == small_id => {
                assert_eq!(image::image_dimensions(path).unwrap(), (600, 400));
                break;
            }
            _ => {}
        }
    }
    assert!(
        imports_before_preview <= 1,
        "{imports_before_preview} imports ran first"
    );
}

#[test]
fn a_repeated_preview_hits_the_desktop_derivative_without_rerendering() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("photo.jpg");
    solid(&source, 3000, 2000, [120, 80, 40]);
    let library = open(&temp.path().join("library"));
    let (outcomes, _) = import(&library, &[source]);
    let id = added_id(&outcomes[0].1);
    for expected_hit in [false, true] {
        library.request_preview(&id);
        loop {
            if let Event::Ready {
                size: DerivativeSize::Desktop,
                cache_hit,
                path,
                ..
            } = library.recv_timeout(TIMEOUT).unwrap()
            {
                assert_eq!(cache_hit, expected_hit);
                assert_eq!(image::image_dimensions(path).unwrap(), (2400, 1600));
                break;
            }
        }
    }
}

#[test]
fn web_sizes_are_prepared_in_the_background_without_upscaling() {
    let temp = tempfile::tempdir().unwrap();
    let wide = temp.path().join("wide.jpg");
    let small = temp.path().join("small.jpg");
    solid(&wide, 3000, 2000, [10, 20, 30]);
    solid(&small, 900, 600, [30, 20, 10]);
    let library =
        Library::open(LibraryOptions::new(temp.path().join("library")).prepare_web_sizes(true))
            .unwrap();
    let (outcomes, _) = import(&library, &[wide.clone(), small]);
    let mut expected = std::collections::HashMap::new();
    for (source, outcome) in &outcomes {
        let id = added_id(outcome);
        let (mobile, desktop) = if source == &wide.canonicalize().unwrap() {
            ((1200, 800), (2400, 1600))
        } else {
            ((900, 600), (900, 600))
        };
        expected.insert((id.clone(), DerivativeSize::Mobile), mobile);
        expected.insert((id, DerivativeSize::Desktop), desktop);
    }
    while !expected.is_empty() {
        if let Event::Ready { id, size, path, .. } = library.recv_timeout(TIMEOUT).unwrap() {
            let dimensions = expected.remove(&(id, size)).expect("unexpected derivative");
            assert_eq!(image::image_dimensions(path).unwrap(), dimensions);
        }
    }
}

#[test]
fn app_owned_copies_of_existing_photos_are_deleted_instead_of_kept() {
    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().join("photo.jpg");
    solid(&original, 60, 40, [10, 30, 90]);
    let session = temp.path().join("photos-import/session");
    let copy = session.join("copy.jpg");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::copy(&original, &copy).unwrap();

    let library = open(&temp.path().join("library"));
    import(&library, std::slice::from_ref(&original));
    library.import_copies(vec![copy.clone()]);
    loop {
        match library.recv_timeout(TIMEOUT).unwrap() {
            Event::Imported { outcome, .. } => {
                assert!(
                    matches!(outcome, ImportOutcome::Duplicate(_)),
                    "{outcome:?}"
                )
            }
            Event::ImportFinished { .. } => break,
            _ => {}
        }
    }
    assert!(!copy.exists());
    assert!(!session.exists());
    assert!(original.exists());
    assert_eq!(library.current_photos().unwrap()[0].source_count, 1);
}

#[cfg(unix)]
#[test]
fn opening_a_library_rejects_a_different_libvips_version_before_processing() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let helper = temp.path().join("vips");
    std::fs::write(&helper, "#!/bin/sh\nprintf 'vips-9.0.0\\n'\n").unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let source = temp.path().join("photo.jpg");
    solid(&source, 60, 40, [120, 80, 40]);
    // A separate process isolates PATH and the cached version check.
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_benchmark-pipeline"))
        .arg(temp.path().join("library"))
        .arg(source)
        .env("PATH", temp.path())
        .output()
        .unwrap();
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(error.contains("expected vips-8.18.3"), "{error}");
    assert!(!temp.path().join("library").exists());
}

fn fuji_note(mode: u16) -> Vec<u8> {
    let mut note = b"FUJIFILM".to_vec();
    note.extend_from_slice(&12_u32.to_le_bytes());
    note.extend_from_slice(&1_u16.to_le_bytes());
    note.extend_from_slice(&0x1401_u16.to_le_bytes());
    note.extend_from_slice(&3_u16.to_le_bytes());
    note.extend_from_slice(&1_u32.to_le_bytes());
    note.extend_from_slice(&mode.to_le_bytes());
    note.extend_from_slice(&[0; 6]);
    note
}

fn film_jpeg(path: &Path, mode: u16) {
    write_jpeg(
        path,
        &RgbImage::from_pixel(60, 40, Rgb([30, 60, 90])),
        Some(exif_block(&[
            field(Tag::MakerNote, Value::Undefined(fuji_note(mode), 0)),
            field(Tag::PhotographicSensitivity, Value::Short(vec![400])),
            field(
                Tag::BodySerialNumber,
                Value::Ascii(vec![b"PRIVATE-SERIAL".to_vec()]),
            ),
            field(
                Tag::DateTimeOriginal,
                Value::Ascii(vec![b"2025:09:12 18:04:31".to_vec()]),
            ),
        ])),
        None,
    );
}

fn mark_film_pending(root: &Path) {
    let connection = rusqlite::Connection::open(root.join("catalog.sqlite")).unwrap();
    connection
        .execute(
            "UPDATE photos SET film_simulation = NULL, film_metadata_checked = 0",
            [],
        )
        .unwrap();
}

fn drain_film_metadata(library: &Library) {
    while library.film_metadata_busy() {
        library
            .recv_timeout(TIMEOUT)
            .expect("film metadata worker stalled");
    }
}

#[test]
fn film_simulation_survives_import_restart_and_an_exact_privacy_safe_export() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("private-source.jpg");
    film_jpeg(&source, 0x600);
    let original = std::fs::read(&source).unwrap();
    let absent = temp.path().join("absent.jpg");
    solid(&absent, 60, 40, [90, 60, 30]);
    let root = temp.path().join("library");
    let library = open(&root);
    let (outcomes, summary) = import(&library, &[source.clone(), absent]);
    assert_eq!(summary.added, 2);
    let film_id = outcomes
        .iter()
        .find_map(|(_, outcome)| match outcome {
            ImportOutcome::Added(photo) if photo.metadata.film_simulation.is_some() => {
                Some(photo.id.clone())
            }
            _ => None,
        })
        .unwrap();
    drop(library);
    let reopened = open(&root);
    let film = reopened
        .current_photos()
        .unwrap()
        .into_iter()
        .find(|photo| photo.id == film_id)
        .unwrap();
    assert_eq!(
        film.metadata.film_simulation.unwrap().as_str(),
        "Classic Chrome"
    );
    assert_eq!(film.metadata.iso, Some(400));
    let destination = temp.path().join("public.json");
    reopened.export_film_metadata(&destination).unwrap();
    let exported: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&destination).unwrap()).unwrap();
    let expected: Vec<_> = reopened.current_photos().unwrap().iter().map(|photo| {
        let mut value = serde_json::json!({"id":photo.id.as_str(),"capturedAt":null,"state":{"_tag":"Draft"}});
        if photo.id == film_id { value["filmSimulation"] = serde_json::json!("Classic Chrome"); }
        value
    }).collect();
    assert_eq!(exported, serde_json::json!({"version":1,"photos":expected}));
    assert_eq!(std::fs::read(source).unwrap(), original);
    let grid = reopened.derivative_path(&film_id, DerivativeSize::Grid);
    let bytes = std::fs::read(grid).unwrap();
    assert!(
        !bytes
            .windows(4)
            .any(|part| part == b"EXIF" || part == b"XMP ")
    );
}

#[test]
fn unchanged_and_owned_duplicate_imports_refresh_pending_film_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("photo.jpg");
    film_jpeg(&source, 0x120);
    let root = temp.path().join("library");
    let library = open(&root);
    import(&library, std::slice::from_ref(&source));
    mark_film_pending(&root);
    let (_, summary) = import(&library, std::slice::from_ref(&source));
    assert_eq!(summary.unchanged, 1);
    assert_eq!(
        library.current_photos().unwrap()[0]
            .metadata
            .film_simulation
            .unwrap()
            .as_str(),
        "Astia"
    );
    mark_film_pending(&root);
    let duplicate = temp.path().join("copies/session/photo.jpg");
    std::fs::create_dir_all(duplicate.parent().unwrap()).unwrap();
    std::fs::copy(&source, &duplicate).unwrap();
    library.import_copies(vec![duplicate.clone()]);
    let summary = loop {
        if let Event::ImportFinished { summary } = library.recv_timeout(TIMEOUT).unwrap() {
            break summary;
        }
    };
    assert_eq!(summary.duplicates, 1);
    assert!(!duplicate.exists());
    assert_eq!(
        library.current_photos().unwrap()[0]
            .metadata
            .film_simulation
            .unwrap()
            .as_str(),
        "Astia"
    );
    assert_eq!(library.current_photos().unwrap()[0].source_count, 1);
}

#[test]
fn v1_catalog_migrates_and_background_backfills_without_reimporting() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("photo.jpg");
    film_jpeg(&source, 0x600);
    let root = temp.path().join("library");
    let library = open(&root);
    let (outcomes, _) = import(&library, &[source]);
    let before = library.current_photos().unwrap()[0].clone();
    let id = added_id(&outcomes[0].1);
    drop(library);
    let connection = rusqlite::Connection::open(root.join("catalog.sqlite")).unwrap();
    connection
        .execute_batch(
            "ALTER TABLE photos DROP COLUMN film_simulation;
        ALTER TABLE photos DROP COLUMN film_metadata_checked;
        ALTER TABLE import_failures DROP COLUMN owned;
        ALTER TABLE photos DROP COLUMN detached_source; DROP TABLE uploads;
        ALTER TABLE photos DROP COLUMN description;
        ALTER TABLE photos DROP COLUMN title; ALTER TABLE photos DROP COLUMN caption;
        DROP TABLE photo_tags; DROP TABLE tags;
        DROP TABLE album_photos; DROP TABLE albums;
        PRAGMA user_version = 1;",
        )
        .unwrap();
    drop(connection);
    let reopened = open(&root);
    drain_film_metadata(&reopened);
    let after = reopened.current_photos().unwrap()[0].clone();
    assert_eq!(after, before);
    assert_eq!(after.id, id);
    let connection = rusqlite::Connection::open(root.join("catalog.sqlite")).unwrap();
    assert_eq!(
        connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
            .unwrap(),
        9
    );
    assert_eq!(
        connection
            .query_row("SELECT COUNT(*) FROM derivatives", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        connection
            .query_row("SELECT film_metadata_checked FROM photos", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn missing_legacy_source_stays_pending_until_a_duplicate_relinks_it() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("photo.jpg");
    let moved = temp.path().join("moved.jpg");
    film_jpeg(&source, 0x600);
    let root = temp.path().join("library");
    let library = open(&root);
    import(&library, std::slice::from_ref(&source));
    drop(library);
    mark_film_pending(&root);
    std::fs::rename(source, &moved).unwrap();
    let reopened = open(&root);
    drain_film_metadata(&reopened);
    let destination = temp.path().join("public.json");
    assert!(reopened.export_film_metadata(&destination).is_err());
    assert!(!destination.exists());
    let (_, summary) = import(&reopened, &[moved]);
    assert_eq!(summary.relinked, 1);
    assert_eq!(
        reopened.current_photos().unwrap()[0]
            .metadata
            .film_simulation
            .unwrap()
            .as_str(),
        "Classic Chrome"
    );
    reopened.export_film_metadata(&destination).unwrap();
}

#[test]
fn replaced_legacy_source_cannot_attach_film_metadata_to_the_old_identity() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("photo.jpg");
    film_jpeg(&source, 0x600);
    let root = temp.path().join("library");
    let library = open(&root);
    import(&library, std::slice::from_ref(&source));
    let original_id = library.current_photos().unwrap()[0].id.clone();
    drop(library);
    mark_film_pending(&root);
    film_jpeg(&source, 0x120);
    let reopened = open(&root);
    drain_film_metadata(&reopened);
    let photo = &reopened.current_photos().unwrap()[0];
    assert_eq!(photo.id, original_id);
    assert_eq!(photo.metadata.film_simulation, None);
    assert!(
        reopened
            .export_film_metadata(&temp.path().join("public.json"))
            .is_err()
    );
    let (_, summary) = import(&reopened, &[source]);
    assert_eq!(summary.added, 1);
    assert_eq!(
        reopened.current_photos().unwrap()[0]
            .metadata
            .film_simulation
            .unwrap()
            .as_str(),
        "Astia"
    );
}

#[test]
fn fuji_maker_note_uses_its_own_byte_order_in_little_and_big_endian_jpeg_exif() {
    let temp = tempfile::tempdir().unwrap();
    for little_endian in [true, false] {
        let source = temp.path().join(format!("photo-{little_endian}.jpg"));
        let fields = [
            field(Tag::MakerNote, Value::Undefined(fuji_note(0x600), 0)),
            field(Tag::PhotographicSensitivity, Value::Short(vec![400])),
        ];
        let mut writer = Writer::new();
        for value in &fields {
            writer.push_field(value);
        }
        let mut buffer = std::io::Cursor::new(Vec::new());
        writer.write(&mut buffer, little_endian).unwrap();
        write_jpeg(
            &source,
            &RgbImage::from_pixel(60, 40, Rgb([30, 60, 90])),
            Some(buffer.into_inner()),
            None,
        );
        let exif = photo_prototype::metadata::read_source_exif(&source);
        assert_eq!(
            exif.metadata.film_simulation.unwrap().as_str(),
            "Classic Chrome"
        );
        assert_eq!(exif.metadata.iso, Some(400));
    }
}

#[test]
fn malformed_and_foreign_maker_notes_do_not_discard_standard_exif_or_infer_lightroom_profiles() {
    let temp = tempfile::tempdir().unwrap();
    let mut malformed = fuji_note(0x600);
    malformed[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    for (index, note) in [
        malformed,
        b"ForeignMakerNote Classic Chrome".to_vec(),
        fuji_note(0xffff),
    ]
    .into_iter()
    .enumerate()
    {
        let source = temp.path().join(format!("photo-{index}.jpg"));
        write_jpeg(
            &source,
            &RgbImage::from_pixel(60, 40, Rgb([30, 60, 90])),
            Some(exif_block(&[
                field(Tag::MakerNote, Value::Undefined(note, 0)),
                field(Tag::PhotographicSensitivity, Value::Short(vec![400])),
                field(
                    Tag::Software,
                    Value::Ascii(vec![b"Adobe Lightroom Classic Chrome".to_vec()]),
                ),
            ])),
            None,
        );
        let exif = photo_prototype::metadata::read_source_exif(&source);
        assert_eq!(exif.metadata.film_simulation, None);
        assert_eq!(exif.metadata.iso, Some(400));
    }
}

#[cfg(unix)]
#[test]
fn replacing_a_source_during_render_cannot_commit_metadata_under_the_previous_hash() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("photo.jpg");
    let replacement = temp.path().join("replacement.jpg");
    film_jpeg(&source, 0x600);
    film_jpeg(&replacement, 0x120);
    let real_vips = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|path| path.join("vips"))
        .find(|path| path.is_file())
        .expect("vips is installed");
    let helper_dir = temp.path().join("helper");
    std::fs::create_dir(&helper_dir).unwrap();
    let helper = helper_dir.join("vips");
    std::fs::write(&helper, "#!/bin/sh\nif [ \"$1\" != \"--version\" ]; then\n  /bin/cp \"$PHOTO_TEST_REPLACEMENT\" \"$PHOTO_TEST_SOURCE\"\nfi\nexec \"$PHOTO_TEST_VIPS\" \"$@\"\n").unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut paths = vec![helper_dir];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let root = temp.path().join("library");
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_benchmark-pipeline"))
        .arg(&root)
        .arg(&source)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("PHOTO_TEST_REPLACEMENT", &replacement)
        .env("PHOTO_TEST_SOURCE", &source)
        .env("PHOTO_TEST_VIPS", real_vips)
        .output()
        .unwrap();
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(error.contains("Original changed during import"), "{error}");
    let catalog = photo_prototype::catalog::Catalog::open(&root.join("catalog.sqlite")).unwrap();
    assert!(catalog.photos().unwrap().is_empty());
}

#[test]
fn an_import_that_finds_no_jpegs_still_finishes() {
    let temp = tempfile::tempdir().unwrap();
    let empty = temp.path().join("empty-folder");
    std::fs::create_dir_all(&empty).unwrap();
    std::fs::write(empty.join("notes.txt"), b"no photos here").unwrap();
    let library = open(&temp.path().join("library"));

    library.import(vec![empty]);

    let deadline = Instant::now() + Duration::from_secs(3);
    let summary = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match library.recv_timeout(remaining) {
            Ok(Event::ImportFinished { summary }) => break summary,
            Ok(_) => {}
            Err(_) => panic!("the import never reported that it finished"),
        }
    };
    assert_eq!(summary, ImportSummary::default());
}

fn wait_for_finish(library: &Library) -> (Vec<ImportOutcome>, ImportSummary) {
    let mut outcomes = Vec::new();
    loop {
        match library.recv_timeout(TIMEOUT).expect("import stalled") {
            Event::Imported { outcome, .. } => outcomes.push(outcome),
            Event::ImportFinished { summary } => return (outcomes, summary),
            _ => {}
        }
    }
}

#[test]
fn a_failed_app_owned_copy_can_be_retried_and_is_deleted_only_when_cleared() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("library");
    let session = temp.path().join("imports/session-1");
    let copy = session.join("photo-000000.jpg");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(&copy, b"a conversion that was cut short").unwrap();

    let library = open(&root);
    library.import_copies(vec![copy.clone()]);
    let (_, summary) = wait_for_finish(&library);
    assert_eq!(summary.failed, 1);
    assert!(copy.exists(), "a failed copy stays, so a retry can read it");
    drop(library);

    let reopened = open(&root);
    assert_eq!(
        reopened.failures().len(),
        1,
        "the failure survives a restart"
    );
    solid(&copy, 60, 40, [10, 30, 90]);
    reopened.retry_failures();
    let (outcomes, summary) = wait_for_finish(&reopened);
    assert_eq!(summary.added, 1, "{outcomes:?}");
    drop(reopened);

    let other = session.join("photo-000001.jpg");
    std::fs::write(&other, b"also cut short").unwrap();
    let library = open(&root);
    library.import_copies(vec![other.clone()]);
    wait_for_finish(&library);
    library.clear_failures();
    while !matches!(
        library.recv_timeout(TIMEOUT).unwrap(),
        Event::FailuresCleared
    ) {}
    assert!(!other.exists(), "clearing the list deletes the unused copy");
    assert!(copy.exists(), "the imported copy is the photo's original");
}

/// Imports `source` and reads its events only after a wake, as the window does: each wake
/// reads until the channel is empty. Returns the wake count when the import finished.
fn import_on_wakes(library: &Library, wakes: &AtomicUsize, source: &Path) -> usize {
    let mut seen = wakes.load(Ordering::SeqCst);
    library.import(vec![source.to_path_buf()]);
    let deadline = Instant::now() + TIMEOUT;
    loop {
        assert!(
            Instant::now() < deadline,
            "no wake came for the import's events"
        );
        let now = wakes.load(Ordering::SeqCst);
        if now == seen {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        seen = now;
        let mut finished = false;
        while let Ok(event) = library.try_recv() {
            finished |= matches!(event, Event::ImportFinished { .. });
        }
        if finished {
            return seen;
        }
    }
}

#[test]
fn library_events_wake_the_receiver_again_after_it_empties_the_channel() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first.jpg");
    let second = temp.path().join("second.jpg");
    solid(&first, 600, 400, [200, 40, 40]);
    solid(&second, 600, 400, [40, 200, 40]);
    let library = open(&temp.path().join("library"));
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    library.set_waker(Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        1,
        "setting the waker wakes once, for events sent before it"
    );
    // The window reads on that wake, which finds the channel empty and rearms the wake.
    assert!(library.try_recv().is_err());
    let after_first = import_on_wakes(&library, &wakes, &first);
    let after_second = import_on_wakes(&library, &wakes, &second);
    assert!(after_second > after_first);
}
