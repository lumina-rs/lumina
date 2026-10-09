//! Golden image tests for advanced gradient rendering.
//!
//! These tests verify the gradient rendering pipeline including:
//! - Linear gradients with various angles
//! - Radial gradients (circular and elliptical)
//! - Conic/sweep gradients
//! - Multi-stop gradients
//! - Tile modes (clamp, repeat, mirror)
//! - Oklab perceptual color interpolation

use crate::common::GradientTestHarness;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::gradients::Gradient;
use lumina::{Radius, Space};

// =============================================================================
// Linear Gradient Tests
// =============================================================================

/// Test a simple horizontal linear gradient (0 degrees)
#[test]
#[ignore = "requires GPU backend"]
fn golden_linear_gradient_horizontal() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let gradient = Gradient::linear(0.0)
        .stop(Color::srgb(1.0, 0.2, 0.2), 0.0)
        .stop(Color::srgb(0.2, 0.2, 1.0), 1.0)
        .build();

    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .material(mat_id)
        .corner_radii([16.0, 16.0, 16.0, 16.0])];

    let result = harness
        .render_and_compare("gradients/linear_horizontal", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test a vertical linear gradient (90 degrees)
#[test]
#[ignore = "requires GPU backend"]
fn golden_linear_gradient_vertical() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let gradient = Gradient::linear(90.0)
        .stop(Color::srgb(0.2, 0.8, 0.2), 0.0)
        .stop(Color::srgb(0.2, 0.2, 0.8), 1.0)
        .build();

    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .material(mat_id)
        .corner_radii([16.0, 16.0, 16.0, 16.0])];

    let result = harness
        .render_and_compare("gradients/linear_vertical", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test a diagonal linear gradient (45 degrees)
#[test]
#[ignore = "requires GPU backend"]
fn golden_linear_gradient_diagonal() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let gradient = Gradient::linear(45.0)
        .stop(Color::srgb(1.0, 0.6, 0.2), 0.0)
        .stop(Color::srgb(0.6, 0.2, 1.0), 1.0)
        .build();

    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .material(mat_id)
        .corner_radii([16.0, 16.0, 16.0, 16.0])];

    let result = harness
        .render_and_compare("gradients/linear_diagonal", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test a multi-stop linear gradient (sunset colors)
#[test]
#[ignore = "requires GPU backend"]
fn golden_linear_gradient_multi_stop() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let gradient = Gradient::linear(90.0)
        .stop(Color::srgb(1.0, 0.4, 0.4), 0.0)
        .stop(Color::srgb(1.0, 0.7, 0.3), 0.25)
        .stop(Color::srgb(1.0, 0.9, 0.4), 0.5)
        .stop(Color::srgb(0.5, 0.3, 0.8), 0.75)
        .stop(Color::srgb(0.2, 0.1, 0.4), 1.0)
        .build();

    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .material(mat_id)
        .corner_radii([16.0, 16.0, 16.0, 16.0])];

    let result = harness
        .render_and_compare("gradients/linear_multi_stop", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// =============================================================================
// Radial Gradient Tests
// =============================================================================

/// Test a centered radial gradient
#[test]
#[ignore = "requires GPU backend"]
fn golden_radial_gradient_centered() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let gradient = Gradient::radial()
        .center(0.5, 0.5)
        .radius(0.5, 0.5)
        .stop(Color::srgb(1.0, 1.0, 0.8), 0.0)
        .stop(Color::srgb(0.8, 0.4, 0.1), 0.5)
        .stop(Color::srgb(0.2, 0.1, 0.05), 1.0)
        .build();

    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 25.0)
        .size(300.0, 250.0)
        .material(mat_id)
        .corner_radii([16.0, 16.0, 16.0, 16.0])];

    let result = harness
        .render_and_compare("gradients/radial_centered", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test an off-center radial gradient (spotlight effect)
#[test]
#[ignore = "requires GPU backend"]
fn golden_radial_gradient_spotlight() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let gradient = Gradient::radial()
        .center(0.3, 0.3)
        .radius(0.7, 0.7)
        .stop(Color::srgb(1.0, 1.0, 1.0), 0.0)
        .stop(Color::srgba(0.0, 0.0, 0.0, 0.8), 1.0)
        .build();

    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 25.0)
        .size(300.0, 250.0)
        .material(mat_id)
        .corner_radii([16.0, 16.0, 16.0, 16.0])];

    let result = harness
        .render_and_compare("gradients/radial_spotlight", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// =============================================================================
// Conic Gradient Tests
// =============================================================================

/// Test a conic gradient (color wheel)
#[test]
#[ignore = "requires GPU backend"]
fn golden_conic_gradient_color_wheel() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 400)).expect("Failed to create harness");

    let gradient = Gradient::conic()
        .center(0.5, 0.5)
        .start_angle(0.0)
        .stop(Color::srgb(1.0, 0.0, 0.0), 0.0)
        .stop(Color::srgb(1.0, 1.0, 0.0), 0.166)
        .stop(Color::srgb(0.0, 1.0, 0.0), 0.333)
        .stop(Color::srgb(0.0, 1.0, 1.0), 0.5)
        .stop(Color::srgb(0.0, 0.0, 1.0), 0.666)
        .stop(Color::srgb(1.0, 0.0, 1.0), 0.833)
        .stop(Color::srgb(1.0, 0.0, 0.0), 1.0)
        .build();

    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 300.0)
        .material(mat_id)
        .corner_radii([150.0, 150.0, 150.0, 150.0])]; // Circular

    let result = harness
        .render_and_compare("gradients/conic_color_wheel", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// =============================================================================
// Tile Mode Tests
// =============================================================================

/// Test repeating linear gradient
#[test]
#[ignore = "requires GPU backend"]
fn golden_linear_gradient_repeating() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let gradient = Gradient::linear(0.0)
        .stop(Color::srgb(0.1, 0.1, 0.3), 0.0)
        .stop(Color::srgb(0.9, 0.9, 1.0), 0.2)
        .repeating()
        .build();

    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .material(mat_id)
        .corner_radii([8.0, 8.0, 8.0, 8.0])];

    let result = harness
        .render_and_compare("gradients/linear_repeating", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test mirrored linear gradient
#[test]
#[ignore = "requires GPU backend"]
fn golden_linear_gradient_mirrored() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let gradient = Gradient::linear(0.0)
        .stop(Color::srgb(0.9, 0.2, 0.2), 0.0)
        .stop(Color::srgb(0.2, 0.2, 0.9), 0.2)
        .mirrored()
        .build();

    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .material(mat_id)
        .corner_radii([8.0, 8.0, 8.0, 8.0])];

    let result = harness
        .render_and_compare("gradients/linear_mirrored", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// =============================================================================
// Color Space Tests
// =============================================================================

/// Test Oklab perceptual interpolation vs linear sRGB
#[test]
#[ignore = "requires GPU backend"]
fn golden_oklab_vs_srgb_comparison() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    // Top: sRGB (will look muddy/brown in the middle)
    let srgb_gradient = Gradient::linear(0.0)
        .stop(Color::srgb(1.0, 0.0, 0.0), 0.0)
        .stop(Color::srgb(0.0, 1.0, 0.0), 1.0)
        .in_srgb_linear()
        .build();

    // Bottom: Oklab (will go through yellow, look more natural)
    let oklab_gradient = Gradient::linear(0.0)
        .stop(Color::srgb(1.0, 0.0, 0.0), 0.0)
        .stop(Color::srgb(0.0, 1.0, 0.0), 1.0)
        .in_oklab()
        .build();

    let srgb_id = harness.add_gradient(srgb_gradient);
    let oklab_id = harness.add_gradient(oklab_gradient);

    let srgb_mat = harness.add_material(srgb_id);
    let oklab_mat = harness.add_material(oklab_id);

    harness.sync().expect("sync failed");

    let quads = [
        // sRGB on top
        QuadInstance::new()
            .at(50.0, 30.0)
            .size(300.0, 100.0)
            .material(srgb_mat)
            .corner_radii([8.0, 8.0, 8.0, 8.0]),
        // Oklab on bottom
        QuadInstance::new()
            .at(50.0, 170.0)
            .size(300.0, 100.0)
            .material(oklab_mat)
            .corner_radii([8.0, 8.0, 8.0, 8.0]),
    ];

    let result = harness
        .render_and_compare("gradients/oklab_vs_srgb", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// =============================================================================
// Gallery Test
// =============================================================================

/// Test multiple quads with different gradients
#[test]
#[ignore = "requires GPU backend"]
fn golden_gradient_gallery() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(500, 400)).expect("Failed to create harness");

    let linear = Gradient::linear(45.0)
        .stop(Color::srgb(0.9, 0.2, 0.4), 0.0)
        .stop(Color::srgb(0.2, 0.4, 0.9), 1.0)
        .in_oklab()
        .build();

    let radial = Gradient::radial()
        .stop(Color::srgb(1.0, 0.9, 0.7), 0.0)
        .stop(Color::srgb(0.4, 0.2, 0.6), 1.0)
        .build();

    let conic = Gradient::conic()
        .stop(Color::srgb(0.2, 0.7, 0.5), 0.0)
        .stop(Color::srgb(0.8, 0.4, 0.2), 0.5)
        .stop(Color::srgb(0.2, 0.7, 0.5), 1.0)
        .build();

    let striped = Gradient::linear(0.0)
        .stop(Color::srgb(0.1, 0.1, 0.1), 0.0)
        .stop(Color::srgb(0.9, 0.9, 0.9), 0.1)
        .repeating()
        .build();

    let linear_id = harness.add_gradient(linear);
    let radial_id = harness.add_gradient(radial);
    let conic_id = harness.add_gradient(conic);
    let striped_id = harness.add_gradient(striped);

    let linear_mat = harness.add_material(linear_id);
    let radial_mat = harness.add_material(radial_id);
    let conic_mat = harness.add_material(conic_id);
    let striped_mat = harness.add_material(striped_id);

    harness.sync().expect("sync failed");

    let quads = [
        // Top-left: Linear
        QuadInstance::new()
            .at(25.0, 25.0)
            .size(200.0, 150.0)
            .material(linear_mat)
            .corner_radii([12.0, 12.0, 12.0, 12.0]),
        // Top-right: Radial
        QuadInstance::new()
            .at(275.0, 25.0)
            .size(200.0, 150.0)
            .material(radial_mat)
            .corner_radii([12.0, 12.0, 12.0, 12.0]),
        // Bottom-left: Conic
        QuadInstance::new()
            .at(25.0, 225.0)
            .size(200.0, 150.0)
            .material(conic_mat)
            .corner_radii([12.0, 12.0, 12.0, 12.0]),
        // Bottom-right: Striped
        QuadInstance::new()
            .at(275.0, 225.0)
            .size(200.0, 150.0)
            .material(striped_mat)
            .corner_radii([12.0, 12.0, 12.0, 12.0]),
    ];

    let result = harness
        .render_and_compare("gradients/gallery", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// A gradient holds any number of stops: twelve hard-edged bands are 24
/// stops, and every band draws its own color. A second gradient registered
/// after it, with the bands reversed, reads its own run of the stop table —
/// were it to read the first gradient's, its row would repeat the first.
#[test]
#[ignore = "requires GPU backend"]
fn every_stop_of_a_many_stop_gradient_draws() {
    const BAND_PX: u32 = 20;
    const ROW_PX: u32 = 20;
    const HUES: [u32; 12] = [
        0xFF0000, 0xFF8000, 0xFFFF00, 0x80FF00, 0x00FF00, 0x00FF80, 0x00FFFF, 0x0080FF, 0x0000FF,
        0x8000FF, 0xFF00FF, 0xFF0080,
    ];
    let width = BAND_PX * HUES.len() as u32;
    let mut harness = pollster::block_on(GradientTestHarness::new(width, 2 * ROW_PX))
        .expect("Failed to create harness");

    let bands = |hues: &[u32]| {
        let n = hues.len() as f32;
        hues.iter()
            .enumerate()
            .fold(Gradient::linear(0.0), |g, (i, &hue)| {
                g.stop(Color::hex(hue), i as f32 / n)
                    .stop(Color::hex(hue), (i + 1) as f32 / n)
            })
            .build()
    };
    let reversed: Vec<u32> = HUES.iter().rev().copied().collect();
    let forward = bands(&HUES);
    assert_eq!(forward.stops.len(), 24);

    let forward_id = harness.add_gradient(forward);
    let reversed_id = harness.add_gradient(bands(&reversed));
    let forward_mat = harness.add_material(forward_id);
    let reversed_mat = harness.add_material(reversed_id);
    harness.sync().expect("sync failed");

    let row = |y: u32, mat: u32| {
        QuadInstance::new()
            .at(0.0, y as f32)
            .size(width as f32, ROW_PX as f32)
            .material(mat)
    };
    harness
        .context
        .render(
            &[row(0, forward_mat), row(ROW_PX, reversed_mat)],
            wgpu::Color::BLACK,
        )
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");

    for (y, hues) in [
        (ROW_PX / 2, &HUES[..]),
        (ROW_PX + ROW_PX / 2, &reversed[..]),
    ] {
        for (band, &hue) in hues.iter().enumerate() {
            let x = band as u32 * BAND_PX + BAND_PX / 2;
            let got = crate::common::pixel_at(&pixels, x, y, width).expect("pixel in bounds");
            let want = [(hue >> 16) as u8, (hue >> 8) as u8, hue as u8];
            let off = (0..3).map(|c| got[c].abs_diff(want[c])).max().unwrap_or(0);
            assert!(
                off <= 2,
                "band {band} at ({x}, {y}): want {want:?}, got {got:?}"
            );
        }
    }
}

/// Forty two-stop gradients outgrow both tables a `GradientBuffer` starts
/// with (32 records, 64 stops), so the frame reallocates them before it
/// draws; every gradient still draws its own color.
#[test]
#[ignore = "requires GPU backend"]
fn gradients_past_the_tables_first_size_all_draw() {
    const COLUMNS: u32 = 8;
    const ROWS: u32 = 5;
    const CELL_PX: u32 = 16;
    let (width, height) = (COLUMNS * CELL_PX, ROWS * CELL_PX);
    let mut harness = pollster::block_on(GradientTestHarness::new(width, height))
        .expect("Failed to create harness");

    let cells: Vec<(u32, u32, [u8; 3])> = (0..COLUMNS * ROWS)
        .map(|i| {
            let rgb = [(i * 6) as u8, (255 - i * 6) as u8, (i * 37 % 256) as u8];
            (i % COLUMNS * CELL_PX, i / COLUMNS * CELL_PX, rgb)
        })
        .collect();
    let quads: Vec<QuadInstance> = cells
        .iter()
        .map(|&(x, y, [r, g, b])| {
            let color = Color::hex(u32::from_be_bytes([0, r, g, b]));
            let id = harness.add_gradient(
                Gradient::linear(0.0)
                    .stop(color, 0.0)
                    .stop(color, 1.0)
                    .build(),
            );
            QuadInstance::new()
                .at(x as f32, y as f32)
                .size(CELL_PX as f32, CELL_PX as f32)
                .material(harness.add_material(id))
        })
        .collect();

    harness
        .context
        .render(&quads, wgpu::Color::BLACK)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");

    for &(x, y, want) in &cells {
        let (cx, cy) = (x + CELL_PX / 2, y + CELL_PX / 2);
        let got = crate::common::pixel_at(&pixels, cx, cy, width).expect("pixel in bounds");
        let off = (0..3).map(|c| got[c].abs_diff(want[c])).max().unwrap_or(0);
        assert!(off <= 2, "cell at ({cx}, {cy}): want {want:?}, got {got:?}");
    }
}

// =============================================================================
// Interpolation Color Space Tests
// =============================================================================

/// Renders a full-quad black→white gradient and returns the midpoint pixel.
fn midpoint_of(harness: &mut GradientTestHarness, gradient: lumina::GradientDefinition) -> [u8; 4] {
    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);
    let quads = [QuadInstance::new()
        .at(0.0, 0.0)
        .size(256.0, 64.0)
        .material(mat_id)];
    harness
        .context
        .render(&quads, wgpu::Color::BLACK)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");
    crate::common::pixel_at(&pixels, 128, 32, 256).expect("midpoint in bounds")
}

/// The contract for `ColorSpace::Srgb`: a black→white gradient's midpoint
/// encodes to ~128 (what every browser renders for CSS `linear-gradient`),
/// while linear-light interpolation encodes the same midpoint to ~188.
#[test]
#[ignore = "requires GPU backend"]
fn srgb_interpolation_midpoint_is_browser_encoded() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(256, 64)).expect("Failed to create harness");

    let stops =
        |g: lumina::backend::gradients::Gradient| g.stop(Color::BLACK, 0.0).stop(Color::WHITE, 1.0);

    let linear = midpoint_of(&mut harness, stops(Gradient::linear(0.0)).build());
    let srgb = midpoint_of(&mut harness, stops(Gradient::linear(0.0)).in_srgb().build());

    assert!(
        (linear[0] as i32 - 188).abs() <= 3,
        "linear-light midpoint should encode to ~188, got {}",
        linear[0]
    );
    assert!(
        (srgb[0] as i32 - 128).abs() <= 3,
        "gamma-sRGB midpoint should encode to ~128 (browser parity), got {}",
        srgb[0]
    );
}

/// End-to-end promotion: a *simple* Style gradient with a non-default color
/// space must route through the multi-stop sampler via `Quad::to_instance`
/// and render the browser-encoded midpoint.
#[test]
#[ignore = "requires GPU backend"]
fn promoted_style_gradient_matches_browser_midpoint() {
    use lumina::api::{Quad, Style};
    use lumina::backend::gradients::ColorSpace;

    let mut harness =
        pollster::block_on(GradientTestHarness::new(256, 64)).expect("Failed to create harness");

    let style = Style::new()
        .background(Color::WHITE)
        .gradient(Color::BLACK, Color::WHITE)
        .gradient_color_space(ColorSpace::Srgb);
    let instance = Quad::new()
        .at(0.0, 0.0)
        .size(256.0, 64.0)
        .with_style(style)
        .to_instance(harness.context.compositor_mut());

    harness
        .context
        .render(&[instance], wgpu::Color::BLACK)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");
    let mid = crate::common::pixel_at(&pixels, 128, 32, 256).expect("midpoint in bounds");

    assert!(
        (mid[0] as i32 - 128).abs() <= 3,
        "promoted simple gradient should render the gamma-sRGB midpoint ~128, got {}",
        mid[0]
    );
}

/// Gradient stops hold straight alpha, as a flat fill does, so a brightness
/// override lightens a translucent stop toward white exactly as it lightens a
/// translucent background, and the two draw the same pixels.
#[test]
#[ignore = "requires GPU backend"]
fn brightened_translucent_stops_draw_like_a_brightened_flat_fill() {
    use lumina::api::{Quad, Style, StyleOverride};

    let mut harness =
        pollster::block_on(GradientTestHarness::new(128, 64)).expect("Failed to create harness");

    let grey = Color::linear_rgb(0.5, 0.5, 0.5).with_alpha(0.5);
    let lighten = StyleOverride::new().brightness(0.5);
    let flat = Style::new().background(grey);
    let gradient = Style::new().inline_gradient(
        Gradient::linear(0.0)
            .stop(grey, 0.0)
            .stop(grey, 1.0)
            .build(),
    );
    let instances: Vec<_> = [(0.0, flat), (64.0, gradient)]
        .into_iter()
        .map(|(x, style)| {
            Quad::new()
                .at(x, 0.0)
                .size(64.0, 64.0)
                .with_style(style.apply_override(&lighten, 1.0))
                .to_instance(harness.context.compositor_mut())
        })
        .collect();

    harness
        .context
        .render(&instances, wgpu::Color::BLACK)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");
    let flat = crate::common::pixel_at(&pixels, 32, 32, 128).expect("flat quad in bounds");
    let stops = crate::common::pixel_at(&pixels, 96, 32, 128).expect("gradient quad in bounds");

    let off = (0..3)
        .map(|c| flat[c].abs_diff(stops[c]))
        .max()
        .unwrap_or(0);
    assert!(
        off <= 1,
        "flat fill drew {flat:?}, gradient stops drew {stops:?}"
    );
}

/// Golden: the same red→blue gradient in all three interpolation spaces,
/// labelled, driven entirely through the Style API (the srgb and oklab strips
/// exercise the simple-gradient promotion through real scene generation).
#[test]
#[ignore = "requires GPU backend"]
fn golden_gradient_interpolation_spaces() {
    use lumina::api::{TextAlign, TextValign, View};
    use lumina::backend::gradients::ColorSpace;
    use lumina::layout::{InteractionContext, ViewTree};
    use lumina::testing::CompositorTestHarness;

    const W: u32 = 360;
    const H: u32 = 200;

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("create harness");

    let strip = |space: ColorSpace, label: &'static str| {
        View::new()
            .with_style(move |s| {
                s.width(320.0)
                    .height(48.0)
                    .gradient(Color::rgb(255, 0, 0), Color::rgb(0, 0, 255))
                    .gradient_color_space(space)
                    .corner_radius(Radius::Px(6.0))
            })
            .text(label)
            .text_color(Color::WHITE)
            .text_align(TextAlign::Center)
            .text_valign(TextValign::Center)
    };

    let root = View::new()
        .with_style(|s| {
            s.width(W as f32)
                .height(H as f32)
                .column()
                .center()
                .gap(Space::Px(12.0))
        })
        .child(strip(ColorSpace::LinearSrgb, "in srgb-linear"))
        .child(strip(ColorSpace::Srgb, "in srgb"))
        .child(strip(ColorSpace::Oklab, "in oklab"));

    let mut tree = ViewTree::new(root).expect("tree");
    {
        let text_renderer = harness
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        tree.compute_layout_with_text(W as f32, H as f32, text_renderer)
            .expect("layout");
    }
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);

    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    let result = harness
        .render_clipped_groups_and_compare(
            "gradients/interpolation_spaces",
            &scene.quad_groups,
            wgpu::Color::WHITE,
        )
        .expect("render interpolation spaces");

    assert!(
        result.matches,
        "interpolation spaces golden regressed: {:.2}% of pixels differ",
        result.diff_percentage()
    );
}

// =============================================================================
// Pixel-Period Tiling Tests
// =============================================================================
// A gradient with `period_px` spans its stops over a fixed number of logical
// pixels along the axis instead of the box's projection. These tests assert
// band placement numerically (a scan of pixel rows, not a golden eyeball —
// thin stripes moiré in image viewers).

use crate::common::{pixel_at, pixel_luminance};

/// Black/white pinstripes: 4px black then 4px white, tiling every 8 logical
/// pixels top-to-bottom regardless of box height.
fn pinstripe_8px(phase_px: f32) -> lumina::GradientDefinition {
    let black = Color::srgb(0.0, 0.0, 0.0);
    let white = Color::srgb(1.0, 1.0, 1.0);
    Gradient::linear(90.0)
        .stop(black, 0.0)
        .stop(black, 0.5)
        .stop(white, 0.5)
        .stop(white, 1.0)
        .repeating()
        .period_px(8.0)
        .phase_px(phase_px)
        .build()
}

/// Scans one pixel column of a pinstriped quad and asserts every row lands in
/// the band the period predicts: band `k = y_local / band_px`, alternating
/// colors. Skips 2 rows at each end of the quad (SDF edge antialiasing).
///
/// Coordinates are physical pixels. The clear color behind the quad must be
/// neither near-black nor near-white so a scan that misses the quad fails.
fn assert_pinstripe_bands(
    pixels: &[u8],
    image_width: u32,
    column_x: u32,
    quad_y: u32,
    quad_h: u32,
    band_px: u32,
    first_band_is_black: bool,
) {
    for y_local in 2..quad_h - 2 {
        let band = y_local / band_px;
        let expect_black = band.is_multiple_of(2) == first_band_is_black;
        let px = pixel_at(pixels, column_x, quad_y + y_local, image_width)
            .expect("scan column inside the image");
        let lum = pixel_luminance(px);
        if expect_black {
            assert!(
                lum < 0.15,
                "row {y_local} (band {band}) should be black, got {px:?} (luminance {lum:.3})"
            );
        } else {
            assert!(
                lum > 0.85,
                "row {y_local} (band {band}) should be white, got {px:?} (luminance {lum:.3})"
            );
        }
    }
}

/// Mid-red clear: luminance ~0.21 fails both the black (<0.15) and white
/// (>0.85) band assertions, so a scan that misses the quad cannot pass.
const STRIPE_TEST_CLEAR: wgpu::Color = wgpu::Color {
    r: 1.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

/// The entire point of `period_px`: the same 8px-period gradient renders
/// identical 4px bands on a 64px-tall and a 256px-tall box.
#[test]
#[ignore = "requires GPU backend"]
fn stripes_are_px_stable_across_box_heights() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(240, 300)).expect("Failed to create harness");

    let grad_id = harness.add_gradient(pinstripe_8px(0.0));
    let mat_id = harness.add_material(grad_id);

    let quads = [
        QuadInstance::new()
            .at(20.0, 20.0)
            .size(60.0, 64.0)
            .material(mat_id),
        QuadInstance::new()
            .at(140.0, 20.0)
            .size(60.0, 256.0)
            .material(mat_id),
    ];

    let result = harness
        .render_and_compare("gradients/px_period_pinstripes", &quads, STRIPE_TEST_CLEAR)
        .expect("Render failed");
    let pixels = harness.context.read_pixels().expect("read pixels");

    assert_pinstripe_bands(&pixels, 240, 50, 20, 64, 4, true);
    assert_pinstripe_bands(&pixels, 240, 170, 20, 256, 4, true);
    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// `period_px` is logical: at scale factor 2 an 8px period covers 16 physical
/// pixels, so each band is 8 physical pixels.
#[test]
#[ignore = "requires GPU backend"]
fn stripes_scale_with_dpr() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(160, 160)).expect("Failed to create harness");
    harness.context.compositor_mut().set_scale_factor(2.0);

    let grad_id = harness.add_gradient(pinstripe_8px(0.0));
    let mat_id = harness.add_material(grad_id);

    // Logical (8, 8) 48x64 → physical (16, 16) 96x128.
    let quads = [QuadInstance::new()
        .at(8.0, 8.0)
        .size(48.0, 64.0)
        .material(mat_id)];

    harness
        .context
        .render(&quads, STRIPE_TEST_CLEAR)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");

    assert_pinstripe_bands(&pixels, 160, 60, 16, 128, 8, true);
}

/// A half-period phase slides the pattern by one band, inverting which color
/// lands where — without touching the stop list.
#[test]
#[ignore = "requires GPU backend"]
fn phase_shifts_the_pattern() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(120, 120)).expect("Failed to create harness");

    let grad_id = harness.add_gradient(pinstripe_8px(4.0));
    let mat_id = harness.add_material(grad_id);

    let quads = [QuadInstance::new()
        .at(20.0, 20.0)
        .size(60.0, 64.0)
        .material(mat_id)];

    harness
        .context
        .render(&quads, STRIPE_TEST_CLEAR)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");

    // Same geometry as the unphased tests, but band 0 is now white.
    assert_pinstripe_bands(&pixels, 120, 50, 20, 64, 4, false);
}

/// Clamp + period: the pattern renders once across its first `period_px`
/// pixels, then holds the edge color for the rest of the box.
#[test]
#[ignore = "requires GPU backend"]
fn clamped_period_holds_edge_color() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(120, 120)).expect("Failed to create harness");

    let gradient = Gradient::linear(90.0)
        .stop(Color::srgb(0.0, 0.0, 0.0), 0.0)
        .stop(Color::srgb(1.0, 1.0, 1.0), 1.0)
        .period_px(8.0)
        .build();
    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);

    let quads = [QuadInstance::new()
        .at(20.0, 20.0)
        .size(60.0, 64.0)
        .material(mat_id)];

    harness
        .context
        .render(&quads, STRIPE_TEST_CLEAR)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");

    let luminance_at_row = |y_local: u32| {
        let px = pixel_at(&pixels, 50, 20 + y_local, 120).expect("scan column inside the image");
        pixel_luminance(px)
    };

    // Rows 0..8 ramp black→white; sample two interior rows of the ramp.
    let early = luminance_at_row(2);
    let late = luminance_at_row(5);
    assert!(
        early > 0.15 && early < 0.9,
        "row 2 should be mid-ramp, got luminance {early:.3}"
    );
    assert!(
        early < late,
        "ramp must brighten downward: row 2 = {early:.3}, row 5 = {late:.3}"
    );

    // Past one period the gradient clamps to the last stop: solid white.
    for y_local in 8..62 {
        let lum = luminance_at_row(y_local);
        assert!(
            lum > 0.95,
            "row {y_local} should hold the white edge color, got luminance {lum:.3}"
        );
    }
}
