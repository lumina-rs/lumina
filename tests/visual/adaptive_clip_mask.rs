//! The adaptive-vibrancy composite must clip to its region's shape.
//!
//! `fs_material_temporal` is the only path that masks through
//! `apply_border_blend`, which used to carry its own copy of the clip-mask
//! setup. The copies drifted: the feathered one skipped SDF masking for any
//! shape whose `corner_radii` were zero and which was not an ellipse, while the
//! crisp one also excepted polygons. Polygons keep their vertices in the polygon
//! storage buffer and leave `corner_radii` zero, so a polygon region on the
//! adaptive path was not masked at all — the material filled its whole
//! axis-aligned bounding box, corners included.
//!
//! No golden covered the temporal path, which is how it survived. These assert
//! on the pixels rather than a baseline, so they fail on the leak itself.

use lumina::api::{Color, Shape, TriangleDirection};
use lumina::backend::buffers::QuadInstance;
use lumina::compositor::{AdaptiveVibrancyConfig, BackdropConfig, BackdropRegion, ClipShape};
use lumina::testing::CompositorTestHarness;

const W: u32 = 240;
const H: u32 = 200;

/// An up-triangle region over a flat background, composited through the
/// adaptive path. Returns the rendered pixels.
///
/// The triangle's apex is top-centre, so the *top corners* of its bounding box
/// are far outside the shape — that is where an unmasked composite shows.
fn render_triangle_region(border_blend: f32) -> Vec<u8> {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");

    let polygon_id = harness
        .compositor_mut()
        .polygons_mut()
        .expect("No polygon buffer")
        .add_shape(&Shape::triangle(TriangleDirection::Up));

    // Flat mid-tone field: any vibrancy applied over it shifts the pixel, so a
    // leak outside the triangle is unambiguous.
    let background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(Color::srgb(0.45, 0.45, 0.48)),
    ];

    let config = BackdropConfig::vibrant_dark()
        .blur_radius(12.0)
        .with_adaptive_config(AdaptiveVibrancyConfig {
            border_blend,
            ..AdaptiveVibrancyConfig::default()
        });
    let regions = [
        BackdropRegion::new(40.0, 40.0, 160.0, 120.0, config).with_shape(ClipShape::Polygon {
            id: polygon_id,
            vertices: 3,
        }),
    ];

    harness
        .render_with_backdrop(&background, &regions, &[], wgpu::Color::BLACK)
        .expect("Render failed")
}

/// The background colour, as rendered with no region at all — the reference for
/// "nothing was composited here".
fn plain_background() -> Vec<u8> {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");
    let background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(Color::srgb(0.45, 0.45, 0.48)),
    ];
    harness
        .render_with_backdrop(&background, &[], &[], wgpu::Color::BLACK)
        .expect("Render failed")
}

fn luma(px: &[u8], x: u32, y: u32) -> i32 {
    let o = ((y * W + x) * 4) as usize;
    (px[o] as i32 + px[o + 1] as i32 + px[o + 2] as i32) / 3
}

#[test]
#[ignore = "requires GPU backend"]
fn adaptive_composite_clips_to_a_polygon_region() {
    let plain = plain_background();
    let rendered = render_triangle_region(0.0);

    // Region bounds are (40, 40) to (200, 160); the up-triangle's apex is at
    // x = 120, so both top corners of the box are empty. Sample well inside
    // them, clear of the edge falloff.
    for (x, y, name) in [(48u32, 48u32, "top-left"), (192, 48, "top-right")] {
        let before = luma(&plain, x, y);
        let after = luma(&rendered, x, y);
        assert!(
            (before - after).abs() <= 2,
            "adaptive composite leaked outside the polygon at the {name} corner \
             ({x},{y}): background {before}, rendered {after} — the region's shape \
             is not masking the temporal path"
        );
    }

    // ...and it must actually be compositing inside the triangle, or the test
    // above would pass on a region that rendered nothing at all.
    let inside = luma(&rendered, 120, 140);
    let inside_plain = luma(&plain, 120, 140);
    assert!(
        (inside_plain - inside).abs() > 4,
        "the adaptive composite did not render inside the triangle: \
         background {inside_plain}, rendered {inside}"
    );
}

/// A hard edge must not be sharper than one pixel. `border_blend = 1.0` asked
/// for a 0.5px feather — a ramp narrower than the sampling grid, which buys
/// aliasing rather than sharpness — so the width is floored at a pixel, where
/// the mask is the shape's true area coverage.
///
/// Measured on the triangle's left diagonal, the orientation that shows the
/// stair-stepping: a correctly filtered edge puts at least a few pixels at
/// intermediate values down that run.
#[test]
#[ignore = "requires GPU backend"]
fn a_hard_border_blend_still_anti_aliases() {
    let plain = plain_background();
    let rendered = render_triangle_region(1.0);

    // Walk rows across the lower half and count, per row, how many pixels on the
    // left diagonal are neither fully background nor fully composited.
    let mut partial_rows = 0;
    for y in 100..150u32 {
        let mut has_partial = false;
        for x in 40..120u32 {
            let bg = luma(&plain, x, y);
            let px = luma(&rendered, x, y);
            let delta = (bg - px).abs();
            // Between "untouched" and "fully inside" for this row.
            let inside = (bg - luma(&rendered, 118, y)).abs();
            if inside > 4 && delta > 2 && delta < inside - 2 {
                has_partial = true;
                break;
            }
        }
        if has_partial {
            partial_rows += 1;
        }
    }
    assert!(
        partial_rows >= 40,
        "a hard border_blend must still anti-alias its diagonal edge; only \
         {partial_rows} of 50 rows had a partially covered pixel (a sub-pixel \
         feather leaves a hard staircase)"
    );
}
