//! Golden image tests for View-pipeline scalable (SDF) text.
//!
//! The immediate-mode `.scalable()` path is covered by `scalable_text.rs`;
//! these tests exercise the *clipped* path — the one every ViewTree render
//! takes — where scalable text flows `PositionedText` → `QueuedText` →
//! the SDF lane of `render_clipped_quads`.

#![cfg(feature = "text-sdf")]

use lumina::TextOverflow;
use lumina::api::{Color, Quad, View};
use lumina::layout::{ClippedQuadGroup, PositionedText, ScrollContainerInfo};
use lumina::testing::CompositorTestHarness;

/// A white label on a dark card, as `PositionedText` with the given flags.
fn label(text: &str, scroll_key: Option<String>, scalable: bool) -> PositionedText {
    PositionedText {
        view_id: View::new().id(),
        text: text.to_string(),
        x: 24.0,
        y: 40.0,
        z_index: 1.0,
        width: 352.0,
        height: 60.0,
        font_size: 28.0,
        line_height: 34.0,
        color: [1.0, 1.0, 1.0, 1.0],
        overflow: TextOverflow::Clip,
        clip_bounds: None,
        shadow: None,
        outline: None,
        vibrant: None,
        font_family: None,
        letter_spacing: 0.0,
        font_weight: None,
        font_style: None,
        font_features: None,
        render_layer: Default::default(),
        text_scale: 1.0,
        scroll_container_key: scroll_key,
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable,
    }
}

/// Dark full-frame background card so white glyphs are unambiguous.
fn background_group() -> ClippedQuadGroup {
    ClippedQuadGroup {
        quads: vec![
            Quad::new()
                .at(0.0, 0.0)
                .z(0.0)
                .size(400.0, 150.0)
                .color(Color::srgb(0.07, 0.07, 0.12)),
        ],
        ..Default::default()
    }
}

/// Counts bright (glyph) pixels in the label's region.
fn bright_pixels(pixels: &[u8], width: usize) -> usize {
    let mut bright = 0;
    for y in 30..90 {
        for x in 16..390 {
            let o = y * width * 4 + x * 4;
            if pixels[o] > 180 && pixels[o + 1] > 180 && pixels[o + 2] > 180 {
                bright += 1;
            }
        }
    }
    bright
}

/// Scalable text renders through the clipped path's SDF lane and differs
/// from the raster rendering of the identical scene — proof the flag
/// actually switches pipelines rather than being silently dropped.
#[test]
#[ignore = "requires GPU backend"]
fn golden_view_text_scalable_main_phase() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(400, 150))
        .expect("Failed to create harness");

    let groups = vec![background_group()];

    // Raster pass first (flag off).
    harness
        .compositor_mut()
        .queue_positioned_text(vec![label("Sharp at any size", None, false)]);
    let raster_pixels = harness
        .render_clipped_groups(&groups, wgpu::Color::BLACK)
        .expect("raster render failed");

    // Same scene with the flag on.
    harness
        .compositor_mut()
        .queue_positioned_text(vec![label("Sharp at any size", None, true)]);
    let sdf_pixels = harness
        .render_clipped_groups(&groups, wgpu::Color::BLACK)
        .expect("SDF render failed");

    // Both renders produced glyphs...
    assert!(
        bright_pixels(&raster_pixels, 400) > 100,
        "raster label should render bright glyphs"
    );
    assert!(
        bright_pixels(&sdf_pixels, 400) > 100,
        "scalable label should render bright glyphs"
    );
    // ...and they are not the same pixels: MTSDF reconstruction and raster
    // atlas sampling never agree bit-for-bit. If the SDF lane were silently
    // falling back to raster, these buffers would be identical.
    assert_ne!(
        raster_pixels, sdf_pixels,
        "scalable text must take the SDF lane, not fall back to raster"
    );

    let result = harness
        .compare_golden("scalable_view_text/main_phase", &sdf_pixels)
        .expect("golden comparison failed");
    assert!(
        result.matches,
        "golden mismatch: mean_error={} max_error={} differing={}/{}",
        result.mean_error, result.max_error, result.differing_pixels, result.total_pixels
    );
}

/// Scalable text inside a scroll container renders into the container's RTT
/// through the SDF lane (the second `queue_positioned_text` consumer the
/// engine has — losing it would silently rasterize all scrolled text).
#[test]
#[ignore = "requires GPU backend"]
fn golden_view_text_scalable_in_scroll_rtt() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(400, 150))
        .expect("Failed to create harness");

    let scroll_key = "sdf_scroll".to_string();
    let bounds = [16.0, 16.0, 368.0, 118.0];

    let groups = vec![
        background_group(),
        ClippedQuadGroup {
            clip_rect: Some(bounds),
            quads: vec![
                Quad::new()
                    .at(16.0, 16.0)
                    .z(0.5)
                    .size(368.0, 118.0)
                    .color(Color::srgb(0.10, 0.10, 0.18)),
            ],
            scroll_container_key: Some(scroll_key.clone()),
            ..Default::default()
        },
    ];
    let scroll_containers = vec![ScrollContainerInfo {
        key: scroll_key.clone(),
        bounds,
        clip: bounds,
        offset: (0.0, 0.0),
        overscan: [0.0; 4],
        z: 0.0,
    }];

    let mut text = label("Scrolled + sharp", Some(scroll_key), true);
    text.z_index = 1.5;
    text.clip_bounds = Some(bounds);
    harness.compositor_mut().queue_positioned_text(vec![text]);

    let pixels = harness
        .render_clipped_groups_cached(&groups, wgpu::Color::BLACK, 1, &scroll_containers, true)
        .expect("Render failed");

    assert!(
        bright_pixels(&pixels, 400) > 100,
        "scalable text inside the scroll RTT should survive the bake and blit"
    );

    let result = harness
        .compare_golden("scalable_view_text/scroll_rtt", &pixels)
        .expect("golden comparison failed");
    assert!(
        result.matches,
        "golden mismatch: mean_error={} max_error={} differing={}/{}",
        result.mean_error, result.max_error, result.differing_pixels, result.total_pixels
    );
}
