//! Raster glyphs are hinted unless the renderer is told otherwise.
//!
//! A glyph's hinting is part of the key its raster is kept under, in the
//! glyph atlas and in the text instance cache alike, so the setting changes
//! between frames of one context and both kinds of raster can be held at
//! once. Both ways a frame is drawn are covered: a frame's scene, whose
//! still runs draw from the instance cache, and `render_to_view`, which
//! prepares its runs afresh.

use lumina::text::GlyphHinting;
use lumina::{Color, HeadlessConfig, HeadlessContext};

const W: u32 = 360;
const H: u32 = 64;
const CLEAR: wgpu::Color = wgpu::Color::WHITE;
const INK: Color = Color::rgb(26, 26, 31);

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

/// Two lines at the sizes hinting changes most: their horizontal strokes
/// (dashes, x-height tops, crossbars) land between pixel rows unhinted.
fn draw(ctx: &mut HeadlessContext, route: Route) -> Vec<u8> {
    for (line, y, size) in [
        ("Callout — Battery 98% · 12:45", 8.0, 13.0),
        ("footnote — HTTP 404", 32.0, 11.0),
    ] {
        ctx.compositor_mut()
            .text(line)
            .at(8.3, y)
            .size(size)
            .color(INK)
            .queue();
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

#[test]
#[ignore = "requires GPU backend"]
fn glyphs_are_hinted_unless_the_renderer_is_told_otherwise() {
    for route in [Route::Scene, Route::RenderToView] {
        hinted_unless_told_otherwise(route);
    }
}

fn hinted_unless_told_otherwise(route: Route) {
    let default = draw(&mut context(config()), route);
    let mut ctx = context(config().glyph_hinting(GlyphHinting::Hinted));
    let hinted = draw(&mut ctx, route);
    // A still frame: its runs are now cached at the atlas's generation.
    assert_eq!(
        differing(&hinted, &draw(&mut ctx, route)),
        0,
        "{route:?}: a still frame draws alike"
    );
    ctx.compositor_mut()
        .set_glyph_hinting(GlyphHinting::Unhinted);
    let unhinted = draw(&mut ctx, route);
    ctx.compositor_mut().set_glyph_hinting(GlyphHinting::Hinted);
    let hinted_again = draw(&mut ctx, route);
    let built_unhinted = draw(
        &mut context(config().glyph_hinting(GlyphHinting::Unhinted)),
        route,
    );
    if let Route::Scene = route {
        for (name, pixels) in [("hinted", &hinted), ("unhinted", &unhinted)] {
            lumina::testing::capture(&format!("text_hinting/{name}"), pixels, W, H)
                .expect("capture");
        }
    }

    assert_eq!(
        differing(&default, &hinted),
        0,
        "{route:?}: a renderer hints its glyphs by default"
    );
    let moved = differing(&hinted, &unhinted);
    assert!(
        moved > 100,
        "{route:?}: unhinted glyphs are other pixels than hinted ones: {moved} pixels differ"
    );
    assert_eq!(
        differing(&hinted, &hinted_again),
        0,
        "{route:?}: switching back draws the hinted rasters again"
    );
    assert_eq!(
        differing(&unhinted, &built_unhinted),
        0,
        "{route:?}: a renderer built unhinted draws what one switched to it does"
    );
}
