//! Golden trees: every demo scene, and each scene in `VARIANTS`, drawn and settled, one line per
//! element, compared with `goldens/<scene>.txt`.

use super::{DARK, VARIANTS, Variant, demo, scene, window_in};
use crate::ui::gallery::Gallery;
use std::{fmt::Write as _, path::PathBuf};

/// The settled window's elements, one line each.
fn tree(apply: fn(&mut Gallery), variant: Variant) -> String {
    let rt = window_in(apply, variant);
    let mut out = String::new();
    for e in rt.elements().iter().filter(|e| !e.exiting) {
        let depth = e.path.matches('/').count();
        let name = e.path.rsplit('/').next().unwrap_or_default();
        let field = |v: &Option<String>| {
            v.as_deref()
                .map_or_else(|| "-".to_owned(), |t| t.replace('\n', "\\n"))
        };
        let [x, y, w, h] = e.rect.map(|v| (v * 10.0).round() / 10.0);
        let color = e.text_color.map_or_else(|| "-".to_owned(), |c| c.hex());
        let _ = writeln!(
            out,
            "{:depth$}{name}\t{}\t{}\t{}\t{}\t{}\t{x},{y},{w},{h}\t{}\t{color}\t{:.2}",
            "",
            e.role,
            field(&e.key),
            field(&e.label),
            field(&e.text),
            field(&e.help),
            e.fill.hex(),
            e.opacity,
        );
    }
    out
}

/// The checkout this run tests, read at run time, so a test binary built in
/// one worktree and run from another writes only where it was run.
fn checkout() -> PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR")
        .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")), PathBuf::from)
}

fn first_difference(want: &str, got: &str) -> String {
    let (want, got): (Vec<&str>, Vec<&str>) = (want.lines().collect(), got.lines().collect());
    let at = want
        .iter()
        .zip(&got)
        .position(|(a, b)| a != b)
        .unwrap_or(want.len().min(got.len()));
    let line = |v: &[&str]| {
        v.get(at)
            .map_or("(end)", |l| l.trim_start())
            .chars()
            .take(160)
            .collect::<String>()
    };
    format!("line {}: was {} | now {}", at + 1, line(&want), line(&got))
}

#[test]
fn goldens_every_scene_draws_as_its_golden() {
    let update = std::env::var_os("PHOTO_PROTOTYPE_UPDATE_GOLDENS").is_some();
    let folder = checkout().join("goldens");
    let actual = checkout().join("target/goldens-actual");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&actual).unwrap();
    let mut differ = Vec::new();
    let variants = VARIANTS
        .iter()
        .map(|(name, variant, shown)| (format!("{name}.{variant}"), scene(name), *shown));
    let goldens: Vec<_> = demo::SCENES
        .iter()
        .map(|(name, apply)| ((*name).to_owned(), *apply, DARK))
        .chain(variants)
        .collect();
    for (name, apply, shown) in &goldens {
        let got = tree(*apply, *shown);
        let path = folder.join(format!("{name}.txt"));
        if update {
            std::fs::write(&path, &got).unwrap();
            continue;
        }
        let want = std::fs::read_to_string(&path).unwrap_or_default();
        if want != got {
            std::fs::write(actual.join(format!("{name}.txt")), &got).unwrap();
            differ.push(format!("  {name}: {}", first_difference(&want, &got)));
        }
    }
    assert!(
        differ.is_empty(),
        "{} of {} scenes differ from goldens/ (now in target/goldens-actual/). If the change is meant, rewrite them with PHOTO_PROTOTYPE_UPDATE_GOLDENS=1 cargo test --features desktop goldens, and read the diff.\n{}",
        differ.len(),
        goldens.len(),
        differ.join("\n")
    );
}
