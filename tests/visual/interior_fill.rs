//! Tests for interior fill elision (Phase 10 performance optimization).
//!
//! Interior fill elision skips the full SDF effect pipeline for pixels deep
//! inside a shape, returning the premultiplied fill color directly. These tests
//! verify that the elision produces output identical to the full pipeline.

use crate::common::{pixel_at, GradientTestHarness};
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::Material;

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

/// Verify that a large opaque card's interior pixels match the expected fill color.
///
/// This exercises the primary elision path: material_id=0, opaque fill, no effects.
#[test]
#[ignore = "requires GPU backend"]
fn interior_fill_opaque_card() {
    let width = 400u32;
    let height = 300u32;
    let config = HeadlessConfig::new(width, height);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create context");

    // Store sRGB values for comparison (Color::srgb converts to linear internally,
    // but the framebuffer converts back to sRGB on readback).
    let srgb = [0.2f32, 0.5, 0.8];
    let fill = Color::srgb(srgb[0], srgb[1], srgb[2]);
    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(fill)
        .corner_radii([16.0; 4])];

    ctx.render(&quads, wgpu::Color::WHITE);
    let pixels = ctx.read_pixels().expect("read_pixels");

    // Center pixel (200, 150) is deep interior — hits the elision path
    let center = pixel_at(&pixels, 200, 150, width).expect("center pixel");
    assert_pixel_srgb(center, srgb, 2, "Interior center pixel");
    assert_eq!(center[3], 255, "Interior pixel should be fully opaque");
}

/// Verify that a large card with shadow still renders correctly.
///
/// The elision fires for opaque fills even when shadow_softness > 0 because
/// shadow is behind the shape and an opaque fill covers it completely.
#[test]
#[ignore = "requires GPU backend"]
fn interior_fill_opaque_card_with_shadow() {
    let width = 500u32;
    let height = 400u32;

    let mut harness =
        pollster::block_on(GradientTestHarness::new(width, height)).expect("Failed to create");

    let material = Material::new()
        .shadow(12.0, Color::srgba(0.0, 0.0, 0.0, 0.5), [4.0, 4.0])
        .build();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync");

    let srgb = [0.9f32, 0.3, 0.2];
    let fill = Color::srgb(srgb[0], srgb[1], srgb[2]);
    let quads = [QuadInstance::new()
        .at(80.0, 80.0)
        .size(300.0, 200.0)
        .color(fill)
        .material(mat_id)
        .corner_radii([12.0; 4])];

    harness.context.render(&quads, wgpu::Color::WHITE);
    let pixels = harness.context.read_pixels().expect("read_pixels");

    // Center pixel: deep interior, opaque fill → shadow fully covered
    let center = pixel_at(&pixels, 230, 180, width).expect("center pixel");
    assert_pixel_srgb(center, srgb, 2, "Interior with shadow (opaque fill covers shadow)");
}

/// Verify that semi-transparent fills with shadow are NOT elided.
///
/// For semi-transparent shapes with shadow, the shadow bleeds through.
/// The elision correctly skips this case, so the output includes shadow
/// composited behind the semi-transparent fill.
#[test]
#[ignore = "requires GPU backend"]
fn interior_fill_transparent_with_shadow_not_elided() {
    let width = 500u32;
    let height = 400u32;

    let mut harness =
        pollster::block_on(GradientTestHarness::new(width, height)).expect("Failed to create");

    let material = Material::new()
        .shadow(12.0, Color::srgba(0.0, 0.0, 0.0, 0.8), [0.0, 0.0])
        .build();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync");

    // Semi-transparent blue over white background with black shadow
    let fill = Color::srgba(0.0, 0.4, 0.9, 0.5);
    let quads = [QuadInstance::new()
        .at(80.0, 80.0)
        .size(300.0, 200.0)
        .color(fill)
        .material(mat_id)
        .corner_radii([8.0; 4])];

    harness.context.render(&quads, wgpu::Color::WHITE);
    let pixels = harness.context.read_pixels().expect("read_pixels");

    // Center pixel: semi-transparent fill over shadow over white background.
    // If elision incorrectly fires, we'd get just the fill over white (no shadow).
    // The shadow contribution should darken the result noticeably.
    let center = pixel_at(&pixels, 230, 180, width).expect("center pixel");

    // The black shadow (alpha 0.8) behind the 50% transparent fill makes
    // the result significantly darker than fill-over-white alone. Verify
    // the green channel is below what a no-shadow composite would produce.
    // Without shadow: ~0.4 sRGB green at 50% over white ≈ green ~179.
    // With shadow: much darker because shadow sits between fill and white.
    assert!(
        center[1] < 170,
        "Interior pixel should include shadow contribution (darker). \
         Got G={}, expected < 170 (fill-only would be ~179)",
        center[1]
    );
}

/// Verify that a large card with specular highlights renders the full pipeline.
///
/// Specular is an edge-dependent effect, but the elision conservatively skips
/// the fast path when specular_intensity > 0.
#[test]
#[ignore = "requires GPU backend"]
fn interior_fill_card_with_specular_not_elided() {
    let width = 400u32;
    let height = 300u32;

    let mut harness =
        pollster::block_on(GradientTestHarness::new(width, height)).expect("Failed to create");

    let material = Material::new()
        .specular(0.8, 32.0)
        .light_position(0.3, 0.3)
        .build();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgb(0.3, 0.5, 0.7))
        .material(mat_id)
        .corner_radii([24.0; 4])];

    let result = harness
        .render_and_compare("interior_fill/specular_card", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression for specular card: {:.2}% different",
        result.diff_percentage()
    );
}

/// Verify a grid of large cards to exercise the elision at scale.
///
/// This is the representative scenario from the performance plan:
/// cards at 140×100, where ~90% of each card's pixels are interior.
#[test]
#[ignore = "requires GPU backend"]
fn interior_fill_card_grid() {
    let width = 800u32;
    let height = 600u32;
    let config = HeadlessConfig::new(width, height);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create context");

    let card_w = 140.0f32;
    let card_h = 100.0f32;
    let gap = 10.0f32;
    let cols = 5;
    let rows = 5;

    // Store sRGB values alongside Color for pixel comparison
    let srgb_values: [[f32; 3]; 5] = [
        [0.22, 0.49, 0.78],
        [0.85, 0.32, 0.24],
        [0.18, 0.72, 0.42],
        [0.95, 0.68, 0.15],
        [0.55, 0.27, 0.68],
    ];

    let mut quads = Vec::new();
    for row in 0..rows {
        for col in 0..cols {
            let x = gap + (card_w + gap) * col as f32;
            let y = gap + (card_h + gap) * row as f32;
            let srgb = &srgb_values[(row * cols + col) % srgb_values.len()];
            let color = Color::srgb(srgb[0], srgb[1], srgb[2]);

            quads.push(
                QuadInstance::new()
                    .at(x, y)
                    .size(card_w, card_h)
                    .color(color)
                    .corner_radii([12.0; 4]),
            );
        }
    }

    ctx.render(&quads, wgpu::Color::WHITE);
    let pixels = ctx.read_pixels().expect("read_pixels");

    // Verify interior pixels across all cards
    for row in 0..rows {
        for col in 0..cols {
            let cx = (gap + (card_w + gap) * col as f32 + card_w * 0.5) as u32;
            let cy = (gap + (card_h + gap) * row as f32 + card_h * 0.5) as u32;
            let srgb = srgb_values[(row * cols + col) % srgb_values.len()];

            if let Some(pixel) = pixel_at(&pixels, cx, cy, width) {
                assert_pixel_srgb(
                    pixel,
                    srgb,
                    2,
                    &format!("Card ({col},{row})"),
                );
            }
        }
    }
}
