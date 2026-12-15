//! Dilated glyphs are thicker by what macOS's font smoothing adds, in the
//! raster lane and the distance-field lane alike.
//!
//! Everything is drawn on an `Rgba8Unorm` target, which blends a glyph's
//! coverage on encoded bytes: a pixel's distance from paper to ink is then
//! its coverage, and a stem's edges can be read from it to a hundredth of a
//! pixel.

use lumina::text::{GlyphDilation, GlyphHinting};
use lumina::{Color, HeadlessConfig, HeadlessContext};

const DILATED: GlyphDilation = GlyphDilation::ByInkAndSize;
const PLAIN: GlyphDilation = GlyphDilation::Undilated;

/// Which glyph pipeline draws.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lane {
    Raster,
    Scalable,
}

/// Ink and paper as grey levels, sRGB bytes.
#[derive(Clone, Copy, Debug)]
struct Greys {
    ink: u8,
    paper: u8,
}

const WHITE_ON_BLACK: Greys = Greys { ink: 255, paper: 0 };
const BLACK_ON_WHITE: Greys = Greys { ink: 0, paper: 255 };

fn grey(level: u8) -> Color {
    Color::rgb(level, level, level)
}

fn context(width: u32, height: u32) -> HeadlessContext {
    let config = HeadlessConfig::new(width, height)
        .format(wgpu::TextureFormat::Rgba8Unorm)
        .with_text()
        .bundled_fonts_only();
    pollster::block_on(HeadlessContext::new(config)).expect("headless context")
}

/// How much of each pixel is ink, row by row.
fn coverage(pixels: &[u8], width: u32, greys: Greys) -> Vec<Vec<f32>> {
    let (ink, paper) = (f32::from(greys.ink), f32::from(greys.paper));
    pixels
        .chunks_exact(width as usize * 4)
        .map(|row| {
            row.as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| (f32::from(pixel[0]) - paper) / (ink - paper))
                .collect()
        })
        .collect()
}

fn ink(coverage: &[Vec<f32>]) -> f32 {
    coverage.iter().flatten().sum()
}

/// An upright stem as its pixels show it: where its sides are across the
/// frame and where it starts and ends down it, in pixels.
#[derive(Debug, Clone, Copy)]
struct Stem {
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
}

impl Stem {
    fn width(self) -> f32 {
        self.right - self.left
    }
}

fn stem(coverage: &[Vec<f32>], lane: Lane) -> Stem {
    let rows: Vec<f32> = coverage.iter().map(|row| row.iter().sum()).collect();
    let widest = rows.iter().copied().fold(0.0, f32::max);
    // The rows the stem crosses whole: its ends cover part of a row.
    let whole: Vec<usize> = (0..rows.len())
        .filter(|&row| rows[row] > widest * 0.98)
        .collect();
    let across: Vec<f32> = (0..coverage[0].len())
        .map(|x| whole.iter().map(|&row| coverage[row][x]).sum::<f32>() / whole.len() as f32)
        .collect();
    // An edge lies in the first or last pixel the stem touches, as far in
    // as that pixel is covered.
    let first = across
        .iter()
        .position(|&cover| cover > 0.0)
        .expect("a stem");
    let last = across
        .iter()
        .rposition(|&cover| cover > 0.0)
        .expect("a stem");
    let (left, right) = (
        first as f32 + 1.0 - across[first],
        last as f32 + across[last],
    );
    let (top, bottom) = (whole[0], whole[whole.len() - 1]);
    // For the raster lane, ends are read from the full row ink so corner
    // bevels show up as a nearer end. For the MSDF lane, a sharp square corner
    // evaluates `min(cov_x, cov_y)` rather than `cov_x * cov_y`, which adds
    // up to 0.25 px per partial corner column depending on subpixel phase;
    // reading across the solid interior columns `(first + 1)..last` measures
    // the actual top/bottom edge without that corner-shaping bias.
    let ends = |slice: std::ops::Range<usize>| match lane {
        Lane::Raster => {
            let width: f32 = across.iter().sum();
            rows[slice].iter().sum::<f32>() / width
        }
        Lane::Scalable => {
            let cols = (first + 1)..last;
            assert!(!cols.is_empty(), "scalable stem needs interior columns");
            let sum: f32 = slice
                .map(|r| cols.clone().map(|x| coverage[r][x]).sum::<f32>())
                .sum();
            sum / cols.len() as f32
        }
    };
    Stem {
        left,
        right,
        top: top as f32 - ends(0..top),
        bottom: bottom as f32 + 1.0 + ends((bottom + 1)..rows.len()),
    }
}

const SIDE: u32 = 96;

/// A capital I alone in a frame: one upright stem with square ends.
fn capital_i(
    ctx: &mut HeadlessContext,
    lane: Lane,
    size: f32,
    greys: Greys,
    hinting: GlyphHinting,
    dilation: GlyphDilation,
) -> Stem {
    ctx.compositor_mut().set_glyph_hinting(hinting);
    ctx.compositor_mut().set_glyph_dilation(dilation);
    let text = ctx
        .compositor_mut()
        .text("I")
        .at(40.0, 24.0)
        .size(size)
        .color(grey(greys.ink));
    match lane {
        Lane::Raster => text.queue(),
        Lane::Scalable => text.scalable().queue(),
    }
    let clear = f64::from(greys.paper) / 255.0;
    let pixels = ctx
        .frame(wgpu::Color {
            r: clear,
            g: clear,
            b: clear,
            a: 1.0,
        })
        .render()
        .expect("frame renders");
    stem(&coverage(&pixels, SIDE, greys), lane)
}

const SHEET: (u32, u32) = (360, 200);

/// Four lines of text in `greys`: a reading size and a heading size, each
/// drawn by the raster lane and by the distance-field lane. Returns each
/// line's ink, in pixels, in that order.
fn sheet(ctx: &mut HeadlessContext, name: &str, greys: Greys, dilation: GlyphDilation) -> [f32; 4] {
    const LINE: u32 = 50;
    let (width, height) = SHEET;
    // As a window on macOS draws: 13 px is fitted to the grid, 26 px is not.
    ctx.compositor_mut()
        .set_glyph_hinting(GlyphHinting::SmallWholeSizes);
    ctx.compositor_mut().set_glyph_dilation(dilation);
    let lines = [
        (Lane::Raster, 13.0),
        (Lane::Raster, 26.0),
        (Lane::Scalable, 13.0),
        (Lane::Scalable, 26.0),
    ];
    for (index, (lane, size)) in lines.into_iter().enumerate() {
        let text = ctx
            .compositor_mut()
            .text("Hamburgefonstiv 0123")
            .at(10.0, (index as u32 * LINE) as f32 + 8.0)
            .size(size)
            .color(grey(greys.ink));
        match lane {
            Lane::Raster => text.queue(),
            Lane::Scalable => text.scalable().queue(),
        }
    }
    let clear = f64::from(greys.paper) / 255.0;
    let pixels = ctx
        .frame(wgpu::Color {
            r: clear,
            g: clear,
            b: clear,
            a: 1.0,
        })
        .render()
        .expect("frame renders");
    lumina::testing::capture(&format!("text_dilation/{name}"), &pixels, width, height)
        .expect("capture");
    let coverage = coverage(&pixels, width, greys);
    [0, 1, 2, 3].map(|line| ink(&coverage[line * LINE as usize..(line + 1) * LINE as usize]))
}

/// Dilation measurements across stems (unhinted and hinted) and full lines,
/// sharing one stem context and one sheet context across all settings.
#[test]
#[ignore = "requires GPU backend"]
fn glyph_dilation() {
    let mut stem_ctx = context(SIDE, SIDE);

    // 1. At 40 px per em Core Graphics moves an outline 0.2304 px in black ink
    // and 0.297 px, the farthest it moves any, in white: a stem gains that on
    // each side and twice that upward, and keeps its foot.
    for lane in [Lane::Raster, Lane::Scalable] {
        for (greys, distance) in [(WHITE_ON_BLACK, 0.297), (BLACK_ON_WHITE, 0.2304)] {
            let plain = capital_i(
                &mut stem_ctx,
                lane,
                40.0,
                greys,
                GlyphHinting::Unhinted,
                PLAIN,
            );
            let thick = capital_i(
                &mut stem_ctx,
                lane,
                40.0,
                greys,
                GlyphHinting::Unhinted,
                DILATED,
            );
            let (within, bevels) = match lane {
                Lane::Raster => (0.02, distance * distance / thick.width()),
                Lane::Scalable => (0.06, 0.0),
            };
            let near = |moved: f32, expected: f32, what: &str| {
                assert!(
                    (moved - expected).abs() <= within,
                    "{lane:?} {greys:?}: the stem's {what} moved {moved}, not {expected} \
                     ({plain:?} to {thick:?})"
                );
            };
            near(plain.left - thick.left, distance, "left side");
            near(thick.right - plain.right, distance, "right side");
            near(plain.top - thick.top, 2.0 * distance - bevels, "top");
            near(thick.bottom - plain.bottom, -bevels, "foot");
        }
    }

    // 2. Text fitted to the pixel grid keeps the rows it was fitted to: its
    // stems widen by the distance each side, 0.2031 px for white ink at 13 px
    // per em, and its top stays on the row hinting put it on.
    {
        let plain = capital_i(
            &mut stem_ctx,
            Lane::Raster,
            13.0,
            WHITE_ON_BLACK,
            GlyphHinting::Hinted,
            PLAIN,
        );
        let thick = capital_i(
            &mut stem_ctx,
            Lane::Raster,
            13.0,
            WHITE_ON_BLACK,
            GlyphHinting::Hinted,
            DILATED,
        );
        let widened = thick.width() - plain.width();
        assert!(
            (widened - 2.0 * 0.2031).abs() <= 0.02,
            "{plain:?} to {thick:?}"
        );
        // Its bevelled corners bring each end 0.03 of a row nearer.
        for (end, moved) in [
            ("top", thick.top - plain.top),
            ("foot", plain.bottom - thick.bottom),
        ] {
            assert!(
                (moved - 0.2031 * 0.2031 / thick.width()).abs() <= 0.02,
                "its {end} moved {moved}: {plain:?} to {thick:?}"
            );
        }
    }

    // 3. What dilation adds to a line of text.
    let mut sheet_ctx = context(SHEET.0, SHEET.1);
    let mut gains = |name: &str, greys, least: f32, most: f32| {
        let plain = sheet(&mut sheet_ctx, &format!("{name}_plain"), greys, PLAIN);
        let thick = sheet(&mut sheet_ctx, &format!("{name}_dilated"), greys, DILATED);
        let gains = [0, 1, 2, 3].map(|line| thick[line] / plain[line]);
        for gain in gains {
            assert!(
                (least..=most).contains(&gain),
                "{name}: lines gained {gains:?}"
            );
        }
        let (raster, scalable) = (gains[1], gains[3]);
        assert!(
            (raster - scalable).abs() <= 0.02,
            "{name}: lines gained {gains:?}"
        );
        gains
    };
    let light = gains("white_on_black", WHITE_ON_BLACK, 1.20, 1.45);
    let dark = gains("black_on_white", BLACK_ON_WHITE, 1.08, 1.20);
    // Light ink is moved farther than dark, in each lane and at each size.
    for line in 0..4 {
        assert!(
            light[line] > dark[line] + 0.05,
            "{light:?} in white, {dark:?} in black"
        );
    }
}
