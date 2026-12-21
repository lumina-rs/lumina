//! What is measured: the lines every renderer draws at each pixel density.

use std::ops::Range;

use lumina::testing::text_calibration::Axis;

use crate::specimen::{Colours, Face, Sheet, Specimen};

/// A word type designers proof a face with: stems, bowls, diagonals and
/// crossbars in fifteen letters with no space, so it shows how a renderer
/// draws glyphs and little of how it spaces words.
const WORD: &str = "Hamburgefonstiv";

/// A sentence of thirty-five characters, where a difference in how two
/// renderers advance from glyph to glyph adds up along the line.
const SENTENCE: &str = "The five boxing wizards jump quickly";

/// Interface sizes in logical pixels, from the smallest caption lumina's
/// type ramp sets to a heading: where hinting and thin stems matter most,
/// and one size large enough that they no longer do.
const SIZES: [f32; 6] = [11.0, 13.0, 14.0, 16.0, 20.0, 32.0];

/// Ink and paper pairs at both ends of the luminance range and inside it. A
/// renderer's weight depends on which of the two is lighter and by how
/// much, which is what a correction keyed to ink luminance has to follow.
const COLOURS: [Colours; 4] = [
    Colours {
        name: "black on white",
        ink: [0, 0, 0],
        paper: [255, 255, 255],
    },
    Colours {
        name: "grey on white",
        ink: [118, 118, 118],
        paper: [255, 255, 255],
    },
    Colours {
        name: "light on dark",
        ink: [200, 200, 200],
        paper: [32, 32, 32],
    },
    Colours {
        name: "white on black",
        ink: [255, 255, 255],
        paper: [0, 0, 0],
    },
];

/// The sizes a line is glided at: a small text size and a larger one.
const GLIDE_SIZES: [f32; 2] = [13.0, 20.0];

/// A glide moves a line one device pixel in this many equal steps: eighths,
/// finer than the quarter pixels lumina's raster glyphs are placed to.
const GLIDE_STEPS: u32 = 8;

/// One line drawn at successive fractions of a pixel along one axis.
#[derive(Debug, Clone, PartialEq)]
pub struct Glide {
    pub size: f32,
    pub axis: Axis,
    /// Where its steps are in the sheet.
    pub cells: Range<usize>,
}

/// The specimens of one run.
pub struct Plan {
    faces: Vec<Face>,
    /// Holds decompressed `.ttf` copies of the bundled Inter `.woff2` fonts for
    /// external reference scripts (Core Text, Pango, DirectWrite) that expect
    /// uncompressed OpenType/TrueType files on disk.
    _decompressed_fonts: tempfile::TempDir,
}

impl Plan {
    /// Inter, which lumina bundles and draws by default on every platform,
    /// in its regular and bold weights, and the face this machine's desktop
    /// draws its own interface in when one is found.
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir for decompressed Inter fonts");
        let mut faces = vec![
            Face::inter_decompressed(400, "Inter-Regular.woff2", dir.path()),
            Face::inter_decompressed(700, "Inter-Bold.woff2", dir.path()),
        ];
        faces.extend(desktop_face());
        Self {
            faces,
            _decompressed_fonts: dir,
        }
    }

    pub fn faces(&self) -> &[Face] {
        &self.faces
    }

    /// Every still specimen: each text in each face, size and colour pair.
    pub fn stills(&self) -> Vec<Specimen> {
        let mut stills = Vec::new();
        for face in &self.faces {
            for text in [WORD, SENTENCE] {
                for size in SIZES {
                    for colours in COLOURS {
                        stills.push(Specimen {
                            text,
                            face: face.clone(),
                            size,
                            colours,
                            nudge: [0.0; 2],
                        });
                    }
                }
            }
        }
        stills
    }

    /// The sheet for one pixel density: the stills, then the glides' steps,
    /// with where each glide's steps are.
    pub fn sheet(&self, scale: u32) -> (Sheet, Vec<Glide>) {
        let mut specimens = self.stills();
        let mut glides = Vec::new();
        let Some(face) = self.faces.first() else {
            return (Sheet { scale, specimens }, glides);
        };
        for size in GLIDE_SIZES {
            for axis in [Axis::Horizontal, Axis::Vertical] {
                let start = specimens.len();
                for step in 0..GLIDE_STEPS {
                    let moved = step as f32 / GLIDE_STEPS as f32;
                    specimens.push(Specimen {
                        text: WORD,
                        face: face.clone(),
                        size,
                        colours: COLOURS[0],
                        nudge: match axis {
                            Axis::Horizontal => [moved, 0.0],
                            Axis::Vertical => [0.0, moved],
                        },
                    });
                }
                glides.push(Glide {
                    size,
                    axis,
                    cells: start..specimens.len(),
                });
            }
        }
        (Sheet { scale, specimens }, glides)
    }
}

/// Whether `file` holds one face. A collection is not loaded from a file
/// the same way by every renderer here.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn single_face(file: &std::path::Path) -> bool {
    file.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ttf") || ext.eq_ignore_ascii_case("otf"))
}

/// The regular sans face fontconfig resolves for the desktop: the font
/// native text on this machine is seen in. `None` when fontconfig is absent
/// or names a collection or a variable font.
#[cfg(target_os = "linux")]
fn desktop_face() -> Option<Face> {
    let output = std::process::Command::new("fc-match")
        .args([
            "-f",
            "%{family[0]}\n%{file}\n%{variable}\n",
            "sans-serif:weight=regular",
        ])
        .output()
        .ok()?;
    let answer = String::from_utf8(output.stdout).ok()?;
    let mut lines = answer.lines();
    let (family, file, variable) = (lines.next()?, lines.next()?, lines.next()?);
    let file = std::path::PathBuf::from(file);
    (single_face(&file) && variable == "False" && family != "Inter").then(|| Face {
        family: family.to_string(),
        weight: 400,
        file,
        instance: Vec::new(),
    })
}

/// The system interface font, from the file the platform's text stack names
/// for it. On macOS it is a variable font pinned to its default instance; on
/// Windows it is the static message font (Segoe UI). `None` when the script
/// cannot be run or names a collection.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn desktop_face() -> Option<Face> {
    crate::script::system_face().filter(|face| single_face(&face.file))
}

/// No desktop face is measured on other platforms yet: a platform adds its
/// own with its reference.
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn desktop_face() -> Option<Face> {
    None
}
