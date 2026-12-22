//! Web derivatives rendered by the pinned libvips helper. The library's one door to `vips`.
#![allow(
    clippy::disallowed_methods,
    reason = "the library's one door to libvips runs the `vips` helper"
)]

use anyhow::{Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub const REQUIRED_VIPS: &str = "vips-8.18.3";

/// Bump when the encoder settings change so stale derivatives are regenerated.
pub const RECIPE_VERSION: u32 = 1;

/// Provisional until reviewed against the owner's representative exports.
pub const WEBP_QUALITY: u32 = 82;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DerivativeSize {
    /// Library grid and inspector placeholder.
    Grid,
    /// Phone-width public view.
    Mobile,
    /// Large preview and desktop public view.
    Desktop,
}

impl DerivativeSize {
    pub const ALL: [Self; 3] = [Self::Grid, Self::Mobile, Self::Desktop];

    /// Longest edge in pixels. Smaller originals are never upscaled.
    pub fn edge(self) -> u32 {
        match self {
            Self::Grid => 480,
            Self::Mobile => 1200,
            Self::Desktop => 2400,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::Mobile => "mobile",
            Self::Desktop => "desktop",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|size| size.key() == key)
    }
}

/// The `vips` binary that [`require_vips`] found to be the version renditions are made with.
/// [`render`] takes one and runs that binary, so nothing renders with an unchecked libvips, even
/// when PATH changes after the check.
#[derive(Debug)]
pub struct Vips(PathBuf);

/// Finds `vips` on PATH and checks that it is the version the renditions are made with.
/// `Library::open` runs it before any image work, so each library checks again and a test can
/// change PATH between libraries.
pub fn require_vips() -> Result<Vips> {
    let binary = std::env::var_os("PATH")
        .and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join("vips"))
                .find(|path| path.is_file())
        })
        .context("libvips 8.18.3 is required; see apps/desktop/README.md")?;
    check_vips(binary)
}

/// Checks that `binary` is the libvips version the renditions are made with.
fn check_vips(binary: PathBuf) -> Result<Vips> {
    let output = Command::new(&binary)
        .arg("--version")
        .output()
        .context("libvips 8.18.3 is required; see apps/desktop/README.md")?;
    let version = String::from_utf8_lossy(&output.stdout);
    anyhow::ensure!(
        output.status.success() && version.trim() == REQUIRED_VIPS,
        "Unsupported libvips: expected {REQUIRED_VIPS}, found {}. See apps/desktop/README.md",
        version.trim()
    );
    Ok(Vips(binary))
}

/// Renders an upright, sRGB, metadata-free WebP no larger than `size.edge()`.
///
/// libvips applies EXIF orientation and converts an embedded ICC profile to
/// sRGB. Untagged sources are treated as sRGB. `keep=none` strips EXIF, XMP,
/// IPTC, and ICC from the output, which is correct because pixels are sRGB.
/// Truncated JPEGs fail instead of producing a partially grey image.
pub fn render(
    Vips(binary): &Vips,
    source: &Path,
    output: &Path,
    size: DerivativeSize,
) -> Result<(u32, u32)> {
    let temporary = temporary_path(output);
    let edge = size.edge().to_string();
    let result = Command::new(binary)
        .env("VIPS_CONCURRENCY", "2")
        .arg("thumbnail")
        .arg(source)
        .arg(format!(
            "{}[Q={WEBP_QUALITY},keep=none]",
            temporary.display()
        ))
        .arg(&edge)
        .args(["--height", &edge, "--size", "down"])
        .args(["--output-profile", "srgb", "--fail-on", "truncated"])
        .output()
        .context("libvips is required; see apps/desktop/README.md")
        .and_then(|finished| {
            anyhow::ensure!(
                finished.status.success(),
                "{}",
                describe_vips_failure(&String::from_utf8_lossy(&finished.stderr))
            );
            let dimensions = image::image_dimensions(&temporary)
                .context("libvips produced an unreadable derivative")?;
            fs::rename(&temporary, output)?;
            Ok(dimensions)
        });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn temporary_path(output: &Path) -> PathBuf {
    // Two lanes can render the same derivative; each writes its own file and
    // the atomic rename makes the last identical result visible.
    let thread = format!("{:?}", std::thread::current().id())
        .chars()
        .filter(char::is_ascii_digit)
        .collect::<String>();
    output.with_extension(format!("{}-{thread}.tmp.webp", std::process::id()))
}

fn describe_vips_failure(stderr: &str) -> String {
    let detail = stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("unknown error");
    if detail.contains("not a known file format") || detail.contains("is not a known") {
        "Not a readable JPEG".to_owned()
    } else if detail.contains("truncated") || detail.contains("premature end") {
        format!("The JPEG is incomplete or damaged ({detail})")
    } else {
        format!("libvips couldn't convert this file ({detail})")
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A fake `vips` in `dir` that reports `version`, and leaves a `rendered` file beside
    /// itself when asked for anything else.
    fn fake_vips(dir: &Path, version: &str) -> PathBuf {
        let binary = dir.join("vips");
        fs::write(
            &binary,
            format!(
                "#!/bin/sh\nif [ \"$1\" = --version ]; then echo {version}; exit 0; fi\n: > \"$(dirname \"$0\")/rendered\"\nexit 1\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        binary
    }

    #[test]
    fn render_runs_the_vips_that_was_checked() {
        let temp = tempfile::tempdir().unwrap();
        let vips = check_vips(fake_vips(temp.path(), REQUIRED_VIPS)).unwrap();
        let rendered = render(
            &vips,
            &temp.path().join("photo.jpg"),
            &temp.path().join("photo.webp"),
            DerivativeSize::Grid,
        );
        assert!(rendered.is_err());
        assert!(
            temp.path().join("rendered").exists(),
            "render ran another vips"
        );
    }

    #[test]
    fn another_vips_version_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let error = check_vips(fake_vips(temp.path(), "vips-9.0.0")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("expected vips-8.18.3, found vips-9.0.0"),
            "{error}"
        );
    }
}
