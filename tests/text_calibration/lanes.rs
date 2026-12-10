//! Lumina's own text, one renderer per lane and blend space.

use lumina::api::Color;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::PositionedText;
use lumina::text::{GlyphContrast, GlyphDilation, GlyphHinting};
use lumina::{TextOverflow, View};

use crate::specimen::{Cell, DrawError, Renderer, Sheet, Specimen};

/// Which of lumina's glyph pipelines draws the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyphs {
    /// Coverage masks rasterized at the size drawn, outlines fitted to the
    /// pixel grid by the font's hinting.
    Raster,
    /// Coverage masks of the outlines as designed
    /// ([`GlyphHinting::Unhinted`]), as a platform that does not hint draws.
    Unhinted,
    /// Distance fields, `.scalable()` text.
    #[cfg(feature = "text-sdf")]
    Sdf,
}

/// The space the target blends coverage in, which follows its format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// Encoded bytes: lumina-ui's default.
    Gamma,
    /// Linear light: lumina's default. Glyph coverage is corrected there
    /// to store what a blend of encoded values stores.
    Linear,
}

impl Target {
    fn format(self) -> wgpu::TextureFormat {
        match self {
            Self::Gamma => wgpu::TextureFormat::Rgba8Unorm,
            Self::Linear => wgpu::TextureFormat::Rgba8UnormSrgb,
        }
    }
}

/// One way lumina draws text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lane {
    pub glyphs: Glyphs,
    pub target: Target,
    /// Whether the glyphs are drawn heavier than their outlines.
    pub dilation: GlyphDilation,
    /// Platform contrast and gamma curve applied to monochrome glyph coverage.
    pub contrast: GlyphContrast,
}

impl Lane {
    /// Every lane this build can draw: each pipeline on each target with
    /// plain coverage and outlines as designed, plus the platform's own
    /// adjustment where it has one (macOS dilation, Windows DirectWrite
    /// contrast).
    pub fn all() -> Vec<Self> {
        let glyphs = [
            Glyphs::Raster,
            Glyphs::Unhinted,
            #[cfg(feature = "text-sdf")]
            Glyphs::Sdf,
        ];
        let mut profiles = vec![(GlyphDilation::Undilated, GlyphContrast::Unadjusted)];
        let platform = (GlyphDilation::platform(), GlyphContrast::platform());
        if platform != profiles[0] {
            profiles.push(platform);
        }
        let mut lanes = Vec::new();
        for (dilation, contrast) in profiles {
            for glyphs in glyphs {
                for target in [Target::Gamma, Target::Linear] {
                    lanes.push(Self {
                        glyphs,
                        target,
                        dilation,
                        contrast,
                    });
                }
            }
        }
        lanes
    }

    fn scalable(self) -> bool {
        match self.glyphs {
            Glyphs::Raster | Glyphs::Unhinted => false,
            #[cfg(feature = "text-sdf")]
            Glyphs::Sdf => true,
        }
    }

    fn hinting(self) -> GlyphHinting {
        match self.glyphs {
            Glyphs::Unhinted => GlyphHinting::Unhinted,
            _ => GlyphHinting::Hinted,
        }
    }

    fn label(self, specimen: &Specimen, scale: u32) -> PositionedText {
        let [x, y] = specimen.box_origin(scale);
        let [width, height] = specimen.cell().map(|side| side as f32);
        let [r, g, b] = specimen.colours.ink;
        let ink = Color::rgb(r, g, b);
        let [r, g, b] = specimen.colours.paper;
        let paper = Color::rgb(r, g, b);
        PositionedText {
            view_id: View::new().id(),
            text: specimen.text.to_string(),
            spans: Vec::new(),
            x,
            y,
            z_index: 1.0,
            width: width - x,
            height: height - y,
            font_size: specimen.size,
            line_height: specimen.size * 1.25,
            color: [ink.r, ink.g, ink.b, 1.0],
            // Stated, as a tree states it for text on a solid fill: a
            // linear target's lanes are measured as an interface draws them.
            paper: Some([paper.r, paper.g, paper.b]),
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: Some(specimen.face.family.clone()),
            font_weight: Some(specimen.face.weight),
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: self.scalable(),
        }
    }
}

/// The clear colour that stores `paper`'s bytes. A headless frame takes its
/// clear in linear light whatever its target blends in.
fn clear(paper: [u8; 3]) -> wgpu::Color {
    let [r, g, b] = paper;
    let paper = Color::rgb(r, g, b);
    wgpu::Color {
        r: f64::from(paper.r),
        g: f64::from(paper.g),
        b: f64::from(paper.b),
        a: 1.0,
    }
}

/// The GPU the lanes draw on, as the report names it.
pub fn adapter() -> String {
    let config = HeadlessConfig::new(1, 1).with_text();
    match pollster::block_on(HeadlessContext::new(config)) {
        Ok(ctx) => {
            let info = ctx.adapter_info();
            format!("{} ({:?})", info.name, info.backend)
        }
        Err(error) => format!("no headless GPU: {error}"),
    }
}

fn failed(what: &str, error: impl std::fmt::Display) -> DrawError {
    DrawError::Failed(format!("{what}: {error}"))
}

impl Renderer for Lane {
    fn name(&self) -> String {
        let glyphs = match self.glyphs {
            Glyphs::Raster => "raster",
            Glyphs::Unhinted => "raster unhinted",
            #[cfg(feature = "text-sdf")]
            Glyphs::Sdf => "SDF",
        };
        let target = match self.target {
            Target::Gamma => "gamma",
            Target::Linear => "linear",
        };
        let dilated = match self.dilation {
            GlyphDilation::Undilated => "",
            GlyphDilation::ByInkAndSize => " dilated",
        };
        let contrast = match self.contrast {
            GlyphContrast::Unadjusted => "",
            GlyphContrast::DirectWrite => " DirectWrite",
        };
        format!("lumina {glyphs}{dilated}{contrast}, {target} target")
    }

    fn draw(&mut self, sheet: &Sheet) -> Result<Vec<Cell>, DrawError> {
        let scale = sheet.scale;
        let cells: Vec<[u32; 2]> = sheet
            .specimens
            .iter()
            .map(|specimen| specimen.cell().map(|side| side * scale))
            .collect();
        let frame = [0, 1].map(|i| cells.iter().map(|cell| cell[i]).max().unwrap_or(1));
        let config = HeadlessConfig::new(frame[0], frame[1])
            .format(self.target.format())
            .glyph_hinting(self.hinting())
            .glyph_dilation(self.dilation)
            .glyph_contrast(self.contrast)
            .with_text();
        let mut ctx = pollster::block_on(HeadlessContext::new(config))
            .map_err(|error| failed("no headless context", error))?;
        ctx.compositor_mut().set_scale_factor(scale as f32);

        let mut loaded: Vec<&std::path::Path> = Vec::new();
        for specimen in &sheet.specimens {
            let file = specimen.face.file.as_path();
            if loaded.contains(&file) {
                continue;
            }
            loaded.push(file);
            let data = std::fs::read(file)
                .map_err(|error| failed(&format!("font {}", file.display()), error))?;
            let renderer = ctx
                .compositor_mut()
                .text_renderer_mut()
                .ok_or_else(|| failed("headless context", "no text renderer"))?;
            let known = |renderer: &lumina::text::TextRenderer| {
                renderer.font_system().db().faces().any(|face| {
                    face.families
                        .iter()
                        .any(|(name, _)| *name == specimen.face.family)
                })
            };
            if known(renderer) {
                continue;
            }
            if !renderer.load_font_data(data) {
                return Err(failed(&format!("font {}", file.display()), "not a font"));
            }
            // Asked for a family it does not know, lumina draws a fallback.
            if !known(renderer) {
                return Err(failed(
                    &format!("font {}", file.display()),
                    format!("not the family {}", specimen.face.family),
                ));
            }
        }

        let mut drawn = Vec::with_capacity(sheet.specimens.len());
        for (specimen, [width, height]) in sheet.specimens.iter().zip(cells) {
            ctx.compositor_mut()
                .queue_positioned_text(vec![self.label(specimen, scale)]);
            ctx.render(&[], clear(specimen.colours.paper))
                .map_err(|error| failed(specimen.text, error))?;
            let pixels = ctx
                .read_pixels()
                .map_err(|error| failed("readback", error))?;
            let row = |y: u32| {
                let start = (y * frame[0]) as usize * 4;
                pixels.get(start..start + width as usize * 4)
            };
            let rgba: Vec<u8> = (0..height).filter_map(row).flatten().copied().collect();
            if rgba.len() != (width * height) as usize * 4 {
                return Err(failed("readback", "shorter than the frame"));
            }
            if rgba.get(..3) != Some(specimen.colours.paper.as_slice()) {
                return Err(failed(
                    specimen.text,
                    format!(
                        "paper {:?} drew as {:?}",
                        specimen.colours.paper,
                        rgba.get(..3)
                    ),
                ));
            }
            drawn.push(Cell {
                width,
                height,
                rgba,
            });
        }
        Ok(drawn)
    }
}
