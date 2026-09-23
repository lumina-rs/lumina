//! Raster glyph quads land on the device-pixel grid.
//!
//! Layout hands the text renderer fractional origins (tier line heights
//! stack into positions like 256.35). A whole-pixel raster drawn on a quad
//! that is half a pixel off the grid is bilinear-blurred across an extra row,
//! which dissolves one-pixel features such as small descenders. These tests
//! check the prepared instances, not pixels: every quad's physical y must be
//! a whole pixel and its physical x a quarter pixel (the resolution of
//! cosmic-text's horizontal subpixel bins).

#![cfg(feature = "text")]

use lumina::testing::CompositorTestHarness;
use lumina::text::TextStyle;

const TEXT: &str = "footnote — The quick brown fox";

/// Asserts that `(x, y)` in physical pixels sits on a quarter-pixel x and a
/// whole-pixel y, within float noise from the logical round trip.
fn assert_on_grid(x: f32, y: f32, what: &str) {
    let quarter_x = x * 4.0;
    assert!(
        (quarter_x - quarter_x.round()).abs() < 1e-3,
        "{what}: physical x {x} is not on a quarter pixel"
    );
    assert!(
        (y - y.round()).abs() < 1e-3,
        "{what}: physical y {y} is not on a whole pixel"
    );
}

fn harness(scale: f32) -> CompositorTestHarness {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(320, 64)).expect("harness");
    harness
        .compositor_mut()
        .text_renderer_mut()
        .expect("text renderer")
        .set_scale_factor(scale);
    harness
}

#[test]
#[ignore = "requires GPU backend"]
fn plain_glyphs_snap_at_1x() {
    let mut harness = harness(1.0);
    let queue = harness.queue().clone();
    let (renderer, atlas) = harness
        .compositor_mut()
        .text_resources_mut()
        .expect("text resources");
    let buffer = renderer.create_buffer(TEXT, 11.0, 14.3);
    let instances =
        renderer.prepare_buffer_spaced(&buffer, atlas, &queue, [16.3, 256.35], [0.0; 4], 0.3);
    assert!(
        instances.len() > 20,
        "expected a glyph per visible character"
    );
    for i in &instances {
        assert_on_grid(i.position[0], i.position[1], "plain 1x");
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn plain_glyphs_snap_at_fractional_dpr() {
    let scale = 1.5;
    let mut harness = harness(scale);
    let queue = harness.queue().clone();
    let (renderer, atlas) = harness
        .compositor_mut()
        .text_resources_mut()
        .expect("text resources");
    let buffer = renderer.create_buffer(TEXT, 11.0, 14.3);
    let instances =
        renderer.prepare_buffer_spaced(&buffer, atlas, &queue, [16.3, 256.35], [0.0; 4], 0.3);
    assert!(
        instances.len() > 20,
        "expected a glyph per visible character"
    );
    for i in &instances {
        assert_on_grid(i.position[0] * scale, i.position[1] * scale, "plain 1.5x");
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn styled_glyphs_snap() {
    let mut harness = harness(1.0);
    let queue = harness.queue().clone();
    let (renderer, atlas) = harness
        .compositor_mut()
        .text_resources_mut()
        .expect("text resources");
    let buffer = renderer.create_buffer(TEXT, 11.0, 14.3);
    let style = TextStyle::new()
        .fill([0.0, 0.0, 0.0, 1.0])
        .shadow([0.0, 0.0, 0.0, 0.5], [1.0, 1.0])
        .letter_spacing(0.3);
    let instances = renderer.prepare_buffer_styled(&buffer, atlas, &queue, [16.3, 256.35], style);
    assert!(
        instances.len() > 20,
        "expected a glyph per visible character"
    );
    // The quad is padded by the whole-pixel shadow offset, so it stays on the grid.
    for i in &instances {
        assert_on_grid(i.position[0], i.position[1], "styled");
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn transformed_glyphs_snap_under_identity() {
    let mut harness = harness(1.0);
    let queue = harness.queue().clone();
    let (renderer, atlas) = harness
        .compositor_mut()
        .text_resources_mut()
        .expect("text resources");
    let buffer = renderer.create_buffer(TEXT, 11.0, 14.3);
    let instances = renderer.prepare_buffer_with_transform(
        &buffer,
        atlas,
        &queue,
        [16.3, 256.35],
        [0.0; 4],
        lumina::text::TextTransform::default(),
    );
    assert!(
        instances.len() > 20,
        "expected a glyph per visible character"
    );
    for i in &instances {
        assert_on_grid(i.position[0], i.position[1], "transformed");
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn the_same_phase_reuses_the_same_rasters() {
    // Two origins a whole number of pixels apart produce identical quads
    // shifted by that amount — the invariant the instance cache relies on
    // when it reuses an entry with a position delta.
    let mut harness = harness(1.0);
    let queue = harness.queue().clone();
    let (renderer, atlas) = harness
        .compositor_mut()
        .text_resources_mut()
        .expect("text resources");
    let buffer = renderer.create_buffer(TEXT, 11.0, 14.3);
    let a = renderer.prepare_buffer_spaced(&buffer, atlas, &queue, [16.3, 256.35], [0.0; 4], 0.3);
    let b = renderer.prepare_buffer_spaced(&buffer, atlas, &queue, [28.3, 300.35], [0.0; 4], 0.3);
    assert_eq!(a.len(), b.len());
    for (ga, gb) in a.iter().zip(&b) {
        assert_eq!(ga.uv, gb.uv, "same phase must sample the same raster");
        assert!(((gb.position[0] - ga.position[0]) - 12.0).abs() < 1e-3);
        assert!(((gb.position[1] - ga.position[1]) - 44.0).abs() < 1e-3);
    }
}
