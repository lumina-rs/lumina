//! What every renderer is asked to draw, and what it hands back.

use std::path::{Path, PathBuf};

use lumina::testing::text_calibration::InkMap;

/// Logical pixels of paper around a specimen's line, so renderers that
/// anchor a line differently all keep it inside the cell.
const MARGIN: f32 = 8.0;

/// A glyph's advance as a share of the font size, taken generously: Inter
/// Bold's widest capitals run about 0.75 em.
const ADVANCE_EM: f32 = 0.8;

/// A font face. Every renderer draws it from `file`, so all of them
/// rasterize the same outlines whatever is installed.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    pub family: String,
    pub weight: u16,
    pub file: PathBuf,
    /// A variable font's axes other than `wght`, each with the font's
    /// default for it; empty for a static font. Lumina sets no axis but
    /// `wght`, so the default instance is the one every renderer can be held
    /// to, and a reference that would choose another (an optical size from
    /// the font size) is told these values.
    pub instance: Vec<(String, f32)>,
}

impl Face {
    /// One of the Inter faces lumina bundles as its default font (WOFF2),
    /// decompressed to a `.ttf` under `out_dir` so external platform scripts
    /// (Core Text, Pango, DirectWrite) and browsers all rasterize the exact
    /// same outlines.
    pub fn inter_decompressed(weight: u16, woff2_file: &str, out_dir: &Path) -> Self {
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fonts")
            .join(woff2_file);
        let compressed =
            std::fs::read(&src).unwrap_or_else(|e| panic!("read {}: {e}", src.display()));
        let ttf = wuff::decompress_woff2(&compressed)
            .unwrap_or_else(|e| panic!("decompress {}: {e:?}", src.display()));
        let dst = out_dir.join(woff2_file.replace(".woff2", ".ttf"));
        std::fs::write(&dst, ttf).unwrap_or_else(|e| panic!("write {}: {e}", dst.display()));
        Self {
            family: "Inter".to_string(),
            weight,
            file: dst,
            instance: Vec::new(),
        }
    }

    /// `Inter 400`, as the report names a face.
    pub fn label(&self) -> String {
        format!("{} {}", self.family, self.weight)
    }
}

/// An ink colour on a paper colour, sRGB bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colours {
    pub name: &'static str,
    pub ink: [u8; 3],
    pub paper: [u8; 3],
}

/// One line of text for every renderer to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct Specimen {
    pub text: &'static str,
    pub face: Face,
    /// Font size in logical pixels.
    pub size: f32,
    pub colours: Colours,
    /// How far the line is moved from its anchor, in device pixels.
    pub nudge: [f32; 2],
}

impl Specimen {
    /// The cell the line is drawn in, in logical pixels: room for the line
    /// from its anchor, and a margin all round.
    pub fn cell(&self) -> [u32; 2] {
        let line = self.size * ADVANCE_EM * self.text.chars().count() as f32;
        let width = (line + 2.0 * MARGIN).ceil() as u32;
        let height = (self.size * 1.5 + 2.0 * MARGIN).ceil() as u32;
        [width, height]
    }

    /// The top-left corner of the line's box in its cell, in logical pixels,
    /// for a renderer that places text by its box.
    pub fn box_origin(&self, scale: u32) -> [f32; 2] {
        [0, 1].map(|i| MARGIN + self.nudge[i] / scale as f32)
    }

    /// The left end of the line's baseline in its cell, in logical pixels,
    /// for a renderer that places text by its baseline.
    pub fn baseline_origin(&self, scale: u32) -> [f32; 2] {
        let [x, y] = self.box_origin(scale);
        [x, y + self.size]
    }
}

/// The specimens one renderer draws in one go, at one pixel density.
#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    /// Device pixels per logical pixel.
    pub scale: u32,
    pub specimens: Vec<Specimen>,
}

/// A renderer's picture of one specimen: `specimen.cell() * scale` sRGB
/// RGBA pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Cell {
    /// The ink `specimen` left on this cell.
    pub fn ink(&self, specimen: &Specimen) -> Option<InkMap> {
        let Colours { ink, paper, .. } = specimen.colours;
        InkMap::from_rgba8(self.width, self.height, &self.rgba, ink, paper)
    }
}

/// Why a renderer handed back no cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrawError {
    /// The renderer cannot run on this machine: what it needs is missing.
    /// The report says so and goes on without it.
    Unavailable(String),
    /// The renderer ran and went wrong. The report cannot be trusted.
    Failed(String),
}

/// Anything that draws specimens: a lumina lane, or a platform's own text.
pub trait Renderer {
    /// What the report calls this renderer.
    fn name(&self) -> String;

    /// Draws every specimen of `sheet`: a cell each, in the sheet's order.
    fn draw(&mut self, sheet: &Sheet) -> Result<Vec<Cell>, DrawError>;
}
