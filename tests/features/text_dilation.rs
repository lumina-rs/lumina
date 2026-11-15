//! Glyphs are drawn as their outlines have them unless the renderer is told
//! to dilate them, and the setting changes between frames.
//!
//! How far a glyph's outline is moved is part of the key its raster is kept
//! under in the glyph atlas, the setting is part of the key a still run's
//! instances are cached under, and a distance-field glyph is dilated by its
//! shader from the appearance its run names. So plain and dilated text can
//! be held at once, in every colour drawn, and a frame after the setting
//! changes draws what a renderer built with it draws. Both ways a frame is
//! drawn are covered: a frame's scene, whose still runs draw from the
//! instance cache, and `render_to_view`, which prepares its runs afresh.

use lumina::text::GlyphDilation;
use lumina::{Color, HeadlessConfig, HeadlessContext};

const W: u32 = 360;
const H: u32 = 96;
const CLEAR: wgpu::Color = wgpu::Color::BLACK;
const DILATED: GlyphDilation = GlyphDilation::ByInkAndSize;
const PLAIN: GlyphDilation = GlyphDilation::Undilated;

fn context(config: HeadlessConfig) -> HeadlessContext {
    pollster::block_on(HeadlessContext::new(config)).expect("headless context")
}

fn config() -> HeadlessConfig {
    HeadlessConfig::new(W, H).with_text()
}

#[derive(Clone, Copy, Debug)]
enum Route {
    Scene,
    RenderToView,
}

/// A raster line in white, the same line in a grey a step of dilation
/// under it, and a distance-field line: light ink on a dark frame, which is
/// dilated the most.
fn draw(ctx: &mut HeadlessContext, route: Route) -> Vec<u8> {
    let line = "Callout — Battery 98% · 12:45";
    for (y, ink, scalable) in [
        (6.0, Color::WHITE, false),
        (34.0, Color::rgb(200, 200, 200), false),
        (62.0, Color::WHITE, true),
    ] {
        let text = ctx
            .compositor_mut()
            .text(line)
            .at(8.3, y)
            .size(15.0)
            .color(ink);
        if scalable {
            text.scalable().queue();
        } else {
            text.queue();
        }
    }
    match route {
        Route::Scene => ctx.frame(CLEAR).render().expect("frame renders"),
        Route::RenderToView => {
            ctx.render(&[], CLEAR).expect("frame renders");
            ctx.read_pixels().expect("read pixels")
        }
    }
}

fn differing(a: &[u8], b: &[u8]) -> usize {
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(p, q)| p != q)
        .count()
}

/// The light in a band of rows of the frame: more of it is more ink.
fn light(pixels: &[u8], rows: std::ops::Range<u32>) -> u64 {
    let row = W as usize * 4;
    pixels[rows.start as usize * row..rows.end as usize * row]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| u64::from(pixel[0]))
        .sum()
}

#[test]
#[ignore = "requires GPU backend"]
fn glyphs_are_undilated_unless_the_renderer_is_told_otherwise() {
    for route in [Route::Scene, Route::RenderToView] {
        undilated_unless_told_otherwise(route);
    }
}

fn undilated_unless_told_otherwise(route: Route) {
    let default = draw(&mut context(config()), route);
    let mut ctx = context(config().glyph_dilation(PLAIN));
    let plain = draw(&mut ctx, route);
    // A still frame: its runs are now cached at the atlas's generation.
    assert_eq!(
        differing(&plain, &draw(&mut ctx, route)),
        0,
        "{route:?}: a still frame draws alike"
    );
    ctx.compositor_mut().set_glyph_dilation(DILATED);
    let dilated = draw(&mut ctx, route);
    let dilated_still = draw(&mut ctx, route);
    ctx.compositor_mut().set_glyph_dilation(PLAIN);
    let plain_again = draw(&mut ctx, route);
    let built_dilated = draw(&mut context(config().glyph_dilation(DILATED)), route);

    assert_eq!(
        differing(&default, &plain),
        0,
        "{route:?}: a renderer draws outlines as designed by default"
    );
    assert_eq!(
        differing(&dilated, &dilated_still),
        0,
        "{route:?}: a still dilated frame draws alike"
    );
    assert_eq!(
        differing(&plain, &plain_again),
        0,
        "{route:?}: switching back draws the plain glyphs again"
    );
    assert_eq!(
        differing(&dilated, &built_dilated),
        0,
        "{route:?}: a renderer built dilating draws what one switched to it does"
    );
    // Each of the three lines is heavier dilated: the two raster colours,
    // which are two rasters of every glyph, and the distance-field line.
    for (name, rows) in [("white", 0..30), ("grey", 30..58), ("scalable", 58..H)] {
        let (before, after) = (light(&plain, rows.clone()), light(&dilated, rows));
        assert!(
            after as f64 > before as f64 * 1.1,
            "{route:?}: the {name} line weighs {after} dilated and {before} plain"
        );
    }
}

/// White and a grey a step under it are moved different distances, so one
/// glyph in the two colours is two rasters in the atlas; undilated it is one.
#[test]
#[ignore = "requires GPU backend"]
fn each_step_of_ink_keeps_its_own_rasters() {
    let glyphs = |dilation| {
        let mut ctx = context(config().glyph_dilation(dilation));
        draw(&mut ctx, Route::Scene);
        ctx.compositor_mut()
            .glyph_atlas_mut()
            .expect("a glyph atlas")
            .glyph_count()
    };
    let (plain, dilated) = (glyphs(PLAIN), glyphs(DILATED));
    assert_eq!(
        dilated,
        plain * 2,
        "{plain} glyphs plain, {dilated} dilated"
    );
}
