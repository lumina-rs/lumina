//! Tests for interior fill elision (Phase 10 performance optimization).
//!
//! Interior fill elision skips the full SDF effect pipeline for pixels deep
//! inside a shape, returning the premultiplied fill color directly. These tests
//! verify that the elision produces output identical to the full pipeline.

use crate::common::{GradientTestHarness, pixel_at};
use lumina::Material;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;

/// Asserts that pixel [R,G,B] matches expected sRGB values within tolerance.
fn assert_pixel_srgb(pixel: [u8; 4], srgb: [f32; 3], tolerance: u8, label: &str) {
    let er = (srgb[0] * 255.0) as u8;
    let eg = (srgb[1] * 255.0) as u8;
    let eb = (srgb[2] * 255.0) as u8;

    assert!(
        (pixel[0] as i16 - er as i16).unsigned_abs() <= tolerance as u16
            && (pixel[1] as i16 - eg as i16).unsigned_abs() <= tolerance as u16
            && (pixel[2] as i16 - eb as i16).unsigned_abs() <= tolerance as u16,
        "{label}: got [{}, {}, {}, {}], expected ~[{er}, {eg}, {eb}]",
        pixel[0],
        pixel[1],
        pixel[2],
        pixel[3],
    );
}

/// Verify interior fill elision for opaque cards (bare and with an outer
/// shadow) and that outer shadows stay outside a semi-transparent card's
/// interior, sharing one 500 × 400 `GradientTestHarness`.
#[test]
#[ignore = "requires GPU backend"]
fn interior_fill_elision_and_outer_shadows() {
    let width = 500u32;
    let height = 400u32;
    let mut harness =
        pollster::block_on(GradientTestHarness::new(width, height)).expect("Failed to create");

    // 1. Primary elision path: material_id=0, opaque fill, no effects.
    let srgb = [0.2f32, 0.5, 0.8];
    let fill = Color::srgb(srgb[0], srgb[1], srgb[2]);
    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(fill)
        .corner_radii([16.0; 4])];
    harness
        .context
        .render(&quads, wgpu::Color::WHITE)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read_pixels");
    let center = pixel_at(&pixels, 200, 150, width).expect("center pixel");
    assert_pixel_srgb(center, srgb, 2, "Interior center pixel");
    assert_eq!(center[3], 255, "Interior pixel should be fully opaque");

    // 2. Opaque card with an outer shadow: interior is still the fill colour.
    let material = Material::new().shadow(12.0, Color::srgba(0.0, 0.0, 0.0, 0.5), [4.0, 4.0]);
    let mat_id = harness.add_custom_material(material);
    let srgb = [0.9f32, 0.3, 0.2];
    let fill = Color::srgb(srgb[0], srgb[1], srgb[2]);
    let quads = [QuadInstance::new()
        .at(80.0, 80.0)
        .size(300.0, 200.0)
        .color(fill)
        .material(mat_id)
        .corner_radii([12.0; 4])];
    harness
        .context
        .render(&quads, wgpu::Color::WHITE)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read_pixels");
    let center = pixel_at(&pixels, 230, 180, width).expect("center pixel");
    assert_pixel_srgb(
        center,
        srgb,
        2,
        "Interior with shadow (opaque fill covers shadow)",
    );

    // 3. Outer shadow on a semi-transparent card: darkens just outside the
    // edge and does not bleed through the fill interior.
    let material = Material::new().shadow(12.0, Color::srgba(0.0, 0.0, 0.0, 0.8), [0.0, 0.0]);
    let mat_id = harness.add_custom_material(material);
    let fill = Color::srgba(0.0, 0.4, 0.9, 0.5);
    let quads = [QuadInstance::new()
        .at(80.0, 80.0)
        .size(300.0, 200.0)
        .color(fill)
        .material(mat_id)
        .corner_radii([8.0; 4])];
    harness
        .context
        .render(&quads, wgpu::Color::WHITE)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read_pixels");

    let far = pixel_at(&pixels, 15, 15, width).expect("far pixel");
    let center = pixel_at(&pixels, 230, 180, width).expect("center pixel");
    let outside = pixel_at(&pixels, 76, 180, width).expect("outside pixel");
    assert!(
        outside[0] + 10 < far[0],
        "Outer shadow should darken just outside the edge (outside R={}, background R={})",
        outside[0],
        far[0]
    );
    assert!(
        center[2] > 200,
        "Outer shadow must not bleed through the fill interior (interior B={})",
        center[2]
    );
}
