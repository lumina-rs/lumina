//! A platform's own text, drawn by a script in a language the platform
//! already has: nothing is linked into lumina to reach it.
//!
//! The script is run as `<program> <script> <manifest.json> <pixels> <args…>`.
//! It reads the manifest ([`crate::manifest`]), writes the answer's bytes to
//! `<pixels>` and says what it is on its first line of output, as
//! `Pango 1.58 + cairo 1.18, grayscale`. It exits `69` (sysexits'
//! `EX_UNAVAILABLE`) when the machine lacks what it draws with.

use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

use crate::manifest;
use crate::specimen::{Cell, DrawError, Renderer, Sheet};

const EX_UNAVAILABLE: i32 = 69;

/// What runs a Swift script: part of Apple's developer tools, which a Mac
/// that builds lumina has for its linker.
#[cfg(target_os = "macos")]
const SWIFT: &str = "swift";

#[cfg(target_os = "macos")]
const CORE_TEXT: &str = "scripts/text_reference_coretext.swift";

/// One script, with the arguments that pick how it draws.
pub struct Script {
    /// What the report calls it until it has said what it is.
    title: String,
    program: &'static str,
    /// Relative to the repository.
    script: &'static str,
    args: Vec<&'static str>,
    described: Option<String>,
}

impl Script {
    /// Pango and cairo over FreeType, as GTK applications on a Linux desktop
    /// draw text, with fontconfig's hinting for each face and `antialias`
    /// (`grayscale` or `subpixel`) stated, since the desktop's choice of
    /// those two lives in its own settings rather than in fontconfig.
    #[cfg(target_os = "linux")]
    pub fn pango(antialias: &'static str) -> Self {
        Self {
            title: format!("Pango + cairo, {antialias}"),
            program: "python3",
            script: "scripts/text_reference_pango.py",
            args: vec![antialias],
            described: None,
        }
    }

    /// Core Text and Core Graphics, as AppKit applications on a Mac draw
    /// text, with `smoothing` (`smoothed` or `unsmoothed`) stated: Core
    /// Graphics thickens glyphs unless the application drawing them turns
    /// that off, and both kinds of application are common.
    #[cfg(target_os = "macos")]
    pub fn core_text(smoothing: &'static str) -> Self {
        Self {
            title: format!("Core Text, {smoothing}"),
            program: SWIFT,
            script: CORE_TEXT,
            args: vec![smoothing],
            described: None,
        }
    }
}

/// The face a Mac draws its own interface in, as the Core Text script
/// answers `desktop-face`: the system font's family and file, and its
/// default instance. `None` when the script cannot be run or names no face.
#[cfg(target_os = "macos")]
pub fn system_face() -> Option<crate::specimen::Face> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join(CORE_TEXT);
    let output = Command::new(SWIFT)
        .arg(script)
        .arg("desktop-face")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let answer = String::from_utf8(output.stdout).ok()?;
    let mut lines = answer.lines();
    let (family, file) = (lines.next()?, lines.next()?);
    let instance = lines
        .map(|line| {
            let (axis, default) = line.split_once(' ')?;
            Some((axis.to_string(), default.parse().ok()?))
        })
        .collect::<Option<Vec<(String, f32)>>>()?;
    Some(crate::specimen::Face {
        family: family.to_string(),
        weight: 400,
        file: file.into(),
        instance,
    })
}

fn failed(what: impl std::fmt::Display, error: impl std::fmt::Display) -> DrawError {
    DrawError::Failed(format!("{what}: {error}"))
}

impl Renderer for Script {
    fn name(&self) -> String {
        self.described.clone().unwrap_or_else(|| self.title.clone())
    }

    fn draw(&mut self, sheet: &Sheet) -> Result<Vec<Cell>, DrawError> {
        let scratch = tempfile::tempdir().map_err(|error| failed("no scratch directory", error))?;
        let manifest_path = scratch.path().join("manifest.json");
        let pixels_path = scratch.path().join("pixels.rgba");
        std::fs::write(&manifest_path, manifest::json(sheet).to_string())
            .map_err(|error| failed(manifest_path.display(), error))?;

        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join(self.script);
        let output = Command::new(self.program)
            .arg(&script)
            .arg(&manifest_path)
            .arg(&pixels_path)
            .args(&self.args)
            .output()
            .map_err(|error| match error.kind() {
                ErrorKind::NotFound => {
                    DrawError::Unavailable(format!("{} is not installed", self.program))
                }
                _ => failed(self.program, error),
            })?;
        let said = String::from_utf8_lossy(&output.stderr).trim().to_string();
        match output.status.code() {
            Some(0) => {}
            Some(EX_UNAVAILABLE) => return Err(DrawError::Unavailable(said)),
            _ => return Err(failed(self.script, said)),
        }

        self.described = String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .map(str::to_string);
        let pixels =
            std::fs::read(&pixels_path).map_err(|error| failed(pixels_path.display(), error))?;
        manifest::cells(sheet, &pixels)
    }
}
