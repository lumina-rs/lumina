//! Text larger than the largest raster a glyph is given.
//!
//! A glyph past `MAX_RASTER_PX_PER_EM` is drawn from its raster at that size,
//! stretched to the size asked for. A zoomed subtree does the same to its
//! text by a simpler route: the glyph is prepared at its own size, texel for
//! pixel, and its quad is enlarged about the text's corner. So a letter three
//! times the limit and a letter at the limit zoomed by three are one picture,
//! and the scene draws both in one run. The outlined and vibrant shaders draw
//! the same glyph from the same quad, and are held to the plain render's
//! coverage.

use crate::common::coverage::Coverage;
use crate::common::frame::{Frame, blend_text_coverage_as_it_is};
use crate::common::zorder::label;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::PositionedText;
use lumina::testing::{Fuzz, compare_renders};
use lumina::text::MAX_RASTER_PX_PER_EM;
use lumina::{Degraded, TextShadow, VibrantTextConfig};

const W: u32 = 1880;
const H: u32 = 1280;

/// How many pixels a texel of the letters' rasters covers.
const STRETCH: f32 = 3.0;

/// The letters, each a text of its own so that its pen sits on a whole pixel,
/// and the x of its corner: a round bowl and a stem, and a descender.
const LETTERS: [(&str, f32); 2] = [("a", 40.0), ("g", 940.0)];

/// The y of the zoomed letters' corner, which puts their x-height near the
/// top of the frame.
const ZOOMED_TOP: f32 = -580.0;

/// A prediction read back through 8 bits rounds once more than the GPU's
/// single blend, so a pixel lands a level either side.
const ROUNDING: u8 = 1;

/// Lines 1.2 times their size apart, as `label` sets them.
fn line_height(size: f32) -> f32 {
    size * 1.2
}

/// How far below a text's corner its first baseline lies, at `size`.
fn baseline(ctx: &mut HeadlessContext, size: f32) -> f32 {
    let renderer = ctx.compositor_mut().text_renderer_mut().expect("text");
    let buffer = renderer.create_buffer("a", size, line_height(size));
    buffer.layout_runs().next().expect("one line").line_y
}

/// Each letter at `size` with its corner at `top`, zoomed by `zoom`.
fn letters(size: f32, top: f32, zoom: f32, ink: f32) -> Vec<PositionedText> {
    LETTERS
        .iter()
        .map(|&(letter, x)| PositionedText {
            text_scale: zoom,
            rotation: 0.0,
            ..label(
                letter,
                [x, top, size, line_height(size)],
                size,
                1.0,
                [ink, ink, ink, 1.0],
            )
        })
        .collect()
}

/// `texts` over `ground`, and how many glyphs the frame drew stretched.
fn draw(ctx: &mut HeadlessContext, texts: Vec<PositionedText>, ground: Color) -> (Frame, u32) {
    let quad = QuadInstance::new().size(W as f32, H as f32).color(ground);
    ctx.compositor_mut().queue_positioned_text(texts);
    ctx.render(&[quad], wgpu::Color::TRANSPARENT)
        .expect("frame renders");
    let stretched = ctx.last_fidelity_report().degraded(Degraded::Glyph);
    (
        Frame::new(ctx.read_pixels().expect("read back"), W, H),
        stretched,
    )
}

#[test]
#[ignore = "requires GPU backend"]
fn a_letter_past_the_largest_raster_is_that_raster_enlarged() {
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H)
            .with_vibrant_text()
            .bundled_fonts_only(),
    ))
    .expect("headless context");
    blend_text_coverage_as_it_is(ctx.compositor_mut());
    let large = MAX_RASTER_PX_PER_EM * STRETCH;

    // A pen sits on a whole pixel of the size its text is shaped at: the
    // zoomed letters' at the limit, enlarged with them, and the large
    // letters' at their own size. The large letters' corner is placed so the
    // two baselines are one row.
    let zoomed_pen = (ZOOMED_TOP + baseline(&mut ctx, MAX_RASTER_PX_PER_EM)).trunc();
    let zoomed_baseline = ZOOMED_TOP + (zoomed_pen - ZOOMED_TOP) * STRETCH;
    let large_top = zoomed_baseline - baseline(&mut ctx, large).floor();

    let (zoomed, zoomed_stretched) = draw(
        &mut ctx,
        letters(MAX_RASTER_PX_PER_EM, ZOOMED_TOP, STRETCH, 1.0),
        Color::BLACK,
    );
    let (on_black, stretched) = draw(&mut ctx, letters(large, large_top, 1.0, 1.0), Color::BLACK);
    on_black.capture("large_text/three_times_the_largest_raster");
    assert_eq!(
        (zoomed_stretched, stretched),
        (0, LETTERS.len() as u32),
        "a zoomed glyph is at its own size, a glyph past the limit is reported"
    );
    compare_renders(
        "large_text/three_times_the_largest_raster",
        &zoomed.pixels,
        &on_black.pixels,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("a letter past the largest raster is that raster enlarged");

    let (on_white, _) = draw(&mut ctx, letters(large, large_top, 1.0, 0.0), Color::WHITE);
    let coverage = Coverage::new(on_black, on_white);

    // Along a row through the stem of the `a`, from the paper on its right:
    // the edge ramps over about as many pixels as the raster is stretched (a
    // texel's width where the raster's own edge is whole, two where it is
    // part covered), and the stem behind it is solid.
    let row = zoomed_baseline as i64 - 300;
    let across: Vec<f32> = (0..LETTERS[1].1 as i64)
        .rev()
        .map(|x| coverage.at(x, row))
        .skip_while(|&c| c < 0.05)
        .collect();
    let ramp = across.iter().take_while(|&&c| c < 0.95).count();
    let stem = across[ramp..].iter().take_while(|&&c| c >= 0.95).count();
    assert!(
        (STRETCH as usize - 1..=2 * STRETCH as usize).contains(&ramp),
        "the stem's edge ramps over {ramp} pixels"
    );
    assert!(stem >= 100, "the stem is {stem} pixels of solid ink");

    let styled: Vec<PositionedText> = letters(large, large_top, 1.0, 1.0)
        .into_iter()
        .map(|text| PositionedText {
            // A shadow nothing can see sends the run through the outlined
            // shader. Its quad pads by the offset, less than the half texel a
            // stretched glyph's filter reaches.
            shadow: Some(TextShadow {
                color: Color::TRANSPARENT,
                offset: [0.25, 0.25],
                blur: 0.0,
            }),
            ..text
        })
        .collect();
    let (styled, styled_stretched) = draw(&mut ctx, styled, Color::BLACK);
    assert_eq!(styled_stretched, LETTERS.len() as u32);
    styled.assert_stores_within(
        ROUNDING,
        "an outlined letter past the largest raster draws as the plain one",
        |x, y| {
            let (x, y) = (i64::from(x), i64::from(y));
            Some(([coverage.at(x, y); 3], coverage.slack(x, y)))
        },
    );

    // Over black, vibrant text inks in its primary colour at the glyph's
    // coverage and discards what covers less than 1 %.
    const DISCARDED: f32 = 0.01;
    let config = VibrantTextConfig::default();
    let vibrant: Vec<PositionedText> = letters(large, large_top, 1.0, 1.0)
        .into_iter()
        .map(|text| PositionedText {
            vibrant: Some(config),
            ..text
        })
        .collect();
    let (vibrant, vibrant_stretched) = draw(&mut ctx, vibrant, Color::BLACK);
    assert_eq!(vibrant_stretched, LETTERS.len() as u32);
    vibrant.assert_stores_within(
        ROUNDING,
        "a vibrant letter past the largest raster draws as the plain one",
        |x, y| {
            let (x, y) = (i64::from(x), i64::from(y));
            let (c, allowance) = (coverage.at(x, y), coverage.slack(x, y));
            // Too near the threshold to tell which side the shader saw.
            if (c - DISCARDED).abs() < 0.002 + allowance {
                return None;
            }
            if c < DISCARDED {
                return Some(([0.0; 3], 0.0));
            }
            let alpha = c * config.primary_color[3];
            Some((
                [0, 1, 2].map(|i| config.primary_color[i] * alpha),
                allowance,
            ))
        },
    );
}
