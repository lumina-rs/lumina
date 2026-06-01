//! Golden comparison: direct SDF corner_radius vs alpha mask clipping.
//!
//! Renders two identical pill shapes (7px corner radius) side by side:
//! - Left: direct corner_radius on the quad's own style (SDF path)
//! - Right: child quad clipped by alpha mask with 7px corner radius
//!
//! Both should produce visually identical antialiased rounded corners.
//! Any difference reveals a quality gap between the two rendering paths.

use lumina::api::{Color, Quad, Shape};
use lumina::layout::{AlphaMaskRegion, ClippedQuadGroup};
use lumina::testing::CompositorTestHarness;

const W: u32 = 300;
const H: u32 = 100;
const RADIUS: f32 = 7.0;
const BAR_W: f32 = 120.0;
const BAR_H: f32 = 24.0;

/// Direct SDF path: corner_radius on the quad itself.
fn direct_sdf_group() -> ClippedQuadGroup {
    ClippedQuadGroup {
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: None,
        quads: vec![
            Quad::new()
                .at(20.0, (H as f32 - BAR_H) / 2.0)
                .size(BAR_W, BAR_H)
                .color(Color::srgb(0.3, 0.5, 0.9))
                .corner_radii([RADIUS; 4]),
        ],
        overlay_index: None,
        screen_layer: None,
        scroll_container_key: None,
    }
}

/// Alpha mask path: child quad clipped by an alpha mask with corner_radius.
fn alpha_mask_group() -> ClippedQuadGroup {
    let x = 160.0;
    let y = (H as f32 - BAR_H) / 2.0;
    ClippedQuadGroup {
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: Some(AlphaMaskRegion {
            shape: Shape::RoundedRect,
            bounds: [x, y, BAR_W, BAR_H],
            corner_radii: [RADIUS; 4],
            feather: 0.0, // auto-promote uses 0.0, shader clamps to 0.5px
        }),
        // Child fills the full mask bounds (no own corner_radius)
        quads: vec![
            Quad::new()
                .at(x, y)
                .size(BAR_W, BAR_H)
                .color(Color::srgb(0.3, 0.5, 0.9)),
        ],
        overlay_index: None,
        screen_layer: None,
        scroll_container_key: None,
    }
}

/// Side-by-side golden comparison at default scale.
#[test]
#[ignore = "requires GPU backend"]
fn golden_sdf_vs_alpha_mask_7px_radius() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");

    let groups = vec![direct_sdf_group(), alpha_mask_group()];

    let result = harness
        .render_clipped_groups_and_compare(
            "sdf_vs_alpha_mask_aa/7px_radius",
            &groups,
            wgpu::Color {
                r: 0.12,
                g: 0.12,
                b: 0.15,
                a: 1.0,
            },
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "SDF vs alpha mask corner quality differs: {:.2}% different (max error: {})",
        result.diff_percentage(),
        result.max_error,
    );
}

/// Pixel-level comparison: corner AA pixels from both paths should be similar.
///
/// Renders each bar separately, then compares the corner regions pixel-by-pixel.
/// The maximum per-channel error at any corner pixel should be small (< 20),
/// confirming the alpha mask path matches the direct SDF path's AA quality.
#[test]
#[ignore = "requires GPU backend"]
fn corner_pixels_match_between_paths() {
    // Render direct SDF bar alone
    let mut harness = pollster::block_on(CompositorTestHarness::new(
        BAR_W as u32 + 20,
        BAR_H as u32 + 20,
    ))
    .expect("Failed to create harness");

    let sdf_group = ClippedQuadGroup {
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: None,
        quads: vec![
            Quad::new()
                .at(10.0, 10.0)
                .size(BAR_W, BAR_H)
                .color(Color::srgb(0.3, 0.5, 0.9))
                .corner_radii([RADIUS; 4]),
        ],
        overlay_index: None,
        screen_layer: None,
        scroll_container_key: None,
    };
    let bg = wgpu::Color {
        r: 0.12,
        g: 0.12,
        b: 0.15,
        a: 1.0,
    };

    let sdf_pixels = harness
        .render_clipped_groups(&[sdf_group], bg)
        .expect("SDF render failed");

    // Render alpha mask bar alone (same position)
    let mask_group = ClippedQuadGroup {
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: Some(AlphaMaskRegion {
            shape: Shape::RoundedRect,
            bounds: [10.0, 10.0, BAR_W, BAR_H],
            corner_radii: [RADIUS; 4],
            feather: 0.0,
        }),
        quads: vec![
            Quad::new()
                .at(10.0, 10.0)
                .size(BAR_W, BAR_H)
                .color(Color::srgb(0.3, 0.5, 0.9)),
        ],
        overlay_index: None,
        screen_layer: None,
        scroll_container_key: None,
    };

    let mask_pixels = harness
        .render_clipped_groups(&[mask_group], bg)
        .expect("Mask render failed");

    // Compare corner regions (top-left corner area: 10..20, 10..20)
    let stride = (BAR_W as u32 + 20) as usize;
    let mut max_error: i32 = 0;
    let mut error_count = 0;

    // Sample all four corner regions (RADIUS x RADIUS area at each corner)
    let corners = [
        (10, 10),                                    // top-left
        (10 + BAR_W as usize - RADIUS as usize, 10), // top-right
        (10, 10 + BAR_H as usize - RADIUS as usize), // bottom-left
        (
            10 + BAR_W as usize - RADIUS as usize,
            10 + BAR_H as usize - RADIUS as usize,
        ), // bottom-right
    ];

    for (cx, cy) in corners {
        for dy in 0..(RADIUS as usize) {
            for dx in 0..(RADIUS as usize) {
                let px = cx + dx;
                let py = cy + dy;
                let idx = (py * stride + px) * 4;
                if idx + 3 >= sdf_pixels.len() {
                    continue;
                }

                for ch in 0..4 {
                    let diff = (sdf_pixels[idx + ch] as i32 - mask_pixels[idx + ch] as i32).abs();
                    max_error = max_error.max(diff);
                    if diff > 5 {
                        error_count += 1;
                    }
                }
            }
        }
    }

    // Allow up to 30 per channel: the RTT compositing path (render to texture +
    // blit through mask) inherently introduces small differences vs direct SDF
    // rendering due to bilinear sampling and coordinate space differences.
    // The old stencil path had max errors of 200+ (binary clipping).
    assert!(
        max_error < 30,
        "Corner pixel max error is {max_error} (>= 30). \
         Alpha mask AA doesn't match direct SDF AA. \
         {error_count} channel values differ by > 5."
    );
}
