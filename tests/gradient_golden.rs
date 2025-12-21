//! Golden image tests for advanced gradient rendering.
//!
//! These tests verify the gradient rendering pipeline including:
//! - Linear gradients with various angles
//! - Radial gradients (circular and elliptical)
//! - Conic/sweep gradients
//! - Multi-stop gradients
//! - Tile modes (clamp, repeat, mirror)
//! - Oklab perceptual color interpolation
//!
//! Run with `cargo test --features testing --test gradient_golden -- --ignored`
//! Update golden images with `UPDATE_GOLDEN=1 cargo test ...`

use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::gradients::{Gradient, GradientBuffer};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::backend::materials::{Material, MaterialBuffer};
use lumina::testing::{ComparisonResult, GoldenTest};

/// Helper to create a test harness with gradient support
struct GradientTestHarness {
    context: HeadlessContext,
    materials: MaterialBuffer,
    gradients: GradientBuffer,
    golden: GoldenTest,
}

impl GradientTestHarness {
    async fn new(width: u32, height: u32) -> Result<Self, Box<dyn std::error::Error>> {
        let config = HeadlessConfig::new(width, height);
        let context = HeadlessContext::new(config).await?;
        let materials = MaterialBuffer::new(context.device())?;
        let gradients = GradientBuffer::new(context.device())?;
        let golden = GoldenTest::new("tests/golden")
            .with_tolerance(2)
            .with_create_if_missing(std::env::var("UPDATE_GOLDEN").is_ok());

        Ok(Self {
            context,
            materials,
            gradients,
            golden,
        })
    }

    fn add_gradient(&mut self, gradient: lumina::GradientDefinition) -> u32 {
        self.gradients.add(gradient)
    }

    fn add_material(&mut self, gradient_id: u32) -> u32 {
        self.materials
            .add(Material::new().advanced_gradient(gradient_id).build())
    }

    fn sync(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        self.gradients
            .sync(self.context.device(), self.context.queue())?;
        self.materials
            .sync(self.context.device(), self.context.queue())?;
        Ok(())
    }

    fn render_and_compare(
        &mut self,
        name: &str,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
    ) -> Result<ComparisonResult, Box<dyn std::error::Error>> {
        self.context.render_with_materials_and_gradients(
            instances,
            &self.materials,
            &self.gradients,
            clear_color,
        );
        let pixels = self.context.read_pixels();
        let (width, height) = self.context.dimensions();
        let result = self.golden.compare(name, &pixels, width, height)?;
        Ok(result)
    }
}

// =============================================================================
// Linear Gradient Tests
// =============================================================================

/// Test a simple horizontal linear gradient (0 degrees)
#[test]
#[ignore = "requires GPU backend"]
fn golden_linear_gradient_horizontal() {
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let gradient = Gradient::linear(0.0)
        .stop(Color::from_rgb(1.0, 0.2, 0.2), 0.0)
        .stop(Color::from_rgb(0.2, 0.2, 1.0), 1.0)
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
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let gradient = Gradient::linear(90.0)
        .stop(Color::from_rgb(0.2, 0.8, 0.2), 0.0)
        .stop(Color::from_rgb(0.2, 0.2, 0.8), 1.0)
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
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let gradient = Gradient::linear(45.0)
        .stop(Color::from_rgb(1.0, 0.6, 0.2), 0.0)
        .stop(Color::from_rgb(0.6, 0.2, 1.0), 1.0)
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
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let gradient = Gradient::linear(90.0)
        .stop(Color::from_rgb(1.0, 0.4, 0.4), 0.0) // Warm red
        .stop(Color::from_rgb(1.0, 0.7, 0.3), 0.25) // Orange
        .stop(Color::from_rgb(1.0, 0.9, 0.4), 0.5) // Yellow
        .stop(Color::from_rgb(0.5, 0.3, 0.8), 0.75) // Purple
        .stop(Color::from_rgb(0.2, 0.1, 0.4), 1.0) // Dark purple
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
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let gradient = Gradient::radial()
        .center(0.5, 0.5)
        .radius(0.5, 0.5)
        .stop(Color::from_rgb(1.0, 1.0, 0.8), 0.0) // Light center
        .stop(Color::from_rgb(0.8, 0.4, 0.1), 0.5) // Orange
        .stop(Color::from_rgb(0.2, 0.1, 0.05), 1.0) // Dark edge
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
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let gradient = Gradient::radial()
        .center(0.3, 0.3) // Upper-left
        .radius(0.7, 0.7)
        .stop(Color::from_rgb(1.0, 1.0, 1.0), 0.0)
        .stop(Color::from_rgba(0.0, 0.0, 0.0, 0.8), 1.0)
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

/// Test an elliptical radial gradient
#[test]
#[ignore = "requires GPU backend"]
fn golden_radial_gradient_ellipse() {
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let gradient = Gradient::radial()
        .center(0.5, 0.5)
        .radius(0.6, 0.3) // Wide ellipse
        .stop(Color::from_rgb(0.3, 0.7, 1.0), 0.0)
        .stop(Color::from_rgb(0.1, 0.2, 0.5), 1.0)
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
        .render_and_compare("gradients/radial_ellipse", &quads, wgpu::Color::WHITE)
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
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 400))
        .expect("Failed to create harness");

    let gradient = Gradient::conic()
        .center(0.5, 0.5)
        .start_angle(0.0)
        .stop(Color::from_rgb(1.0, 0.0, 0.0), 0.0) // Red
        .stop(Color::from_rgb(1.0, 1.0, 0.0), 0.166) // Yellow
        .stop(Color::from_rgb(0.0, 1.0, 0.0), 0.333) // Green
        .stop(Color::from_rgb(0.0, 1.0, 1.0), 0.5) // Cyan
        .stop(Color::from_rgb(0.0, 0.0, 1.0), 0.666) // Blue
        .stop(Color::from_rgb(1.0, 0.0, 1.0), 0.833) // Magenta
        .stop(Color::from_rgb(1.0, 0.0, 0.0), 1.0) // Red (loop)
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

/// Test a conic gradient with offset start angle (gauge style)
#[test]
#[ignore = "requires GPU backend"]
fn golden_conic_gradient_gauge() {
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 400))
        .expect("Failed to create harness");

    let gradient = Gradient::conic()
        .center(0.5, 0.5)
        .start_angle(-135.0) // Start from bottom-left
        .stop(Color::from_rgb(0.2, 0.8, 0.2), 0.0) // Green
        .stop(Color::from_rgb(0.9, 0.9, 0.2), 0.5) // Yellow
        .stop(Color::from_rgb(0.9, 0.2, 0.2), 1.0) // Red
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
        .render_and_compare("gradients/conic_gauge", &quads, wgpu::Color::WHITE)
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

/// Test repeating linear gradient (CSS-like behavior)
///
/// Matches CSS `repeating-linear-gradient` semantics: define a short pattern
/// and it automatically repeats to fill the space.
#[test]
#[ignore = "requires GPU backend"]
fn golden_linear_gradient_repeating() {
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 300))
        .expect("Failed to create harness");

    // Define pattern from 0-20%, it repeats 5 times automatically
    let gradient = Gradient::linear(0.0)
        .stop(Color::from_rgb(0.1, 0.1, 0.3), 0.0)
        .stop(Color::from_rgb(0.9, 0.9, 1.0), 0.2)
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

/// Test mirrored linear gradient (ping-pong effect)
///
/// MIRROR mode creates seamless back-and-forth transitions.
#[test]
#[ignore = "requires GPU backend"]
fn golden_linear_gradient_mirrored() {
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 300))
        .expect("Failed to create harness");

    // Red to blue pattern at 20%, mirrors to create smooth ping-pong
    let gradient = Gradient::linear(0.0)
        .stop(Color::from_rgb(0.9, 0.2, 0.2), 0.0)
        .stop(Color::from_rgb(0.2, 0.2, 0.9), 0.2)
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

/// Test repeating radial gradient (concentric rings)
#[test]
#[ignore = "requires GPU backend"]
fn golden_radial_gradient_repeating() {
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 400))
        .expect("Failed to create harness");

    // Blue/yellow rings that repeat outward
    let gradient = Gradient::radial()
        .center(0.5, 0.5)
        .radius(0.5, 0.5)
        .stop(Color::from_rgb(0.2, 0.4, 0.8), 0.0)
        .stop(Color::from_rgb(0.9, 0.9, 0.3), 0.25) // 4 ring cycles
        .repeating()
        .build();

    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 300.0)
        .material(mat_id)
        .corner_radii([8.0, 8.0, 8.0, 8.0])];

    let result = harness
        .render_and_compare("gradients/radial_repeating", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test mirrored radial gradient (smooth concentric waves)
#[test]
#[ignore = "requires GPU backend"]
fn golden_radial_gradient_mirrored() {
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 400))
        .expect("Failed to create harness");

    let gradient = Gradient::radial()
        .center(0.5, 0.5)
        .radius(0.5, 0.5)
        .stop(Color::from_rgb(0.9, 0.2, 0.2), 0.0)
        .stop(Color::from_rgb(0.2, 0.2, 0.9), 0.25) // 4 mirrored cycles
        .mirrored()
        .build();

    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 300.0)
        .material(mat_id)
        .corner_radii([8.0, 8.0, 8.0, 8.0])];

    let result = harness
        .render_and_compare("gradients/radial_mirrored", &quads, wgpu::Color::WHITE)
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
///
/// Red to green should go through yellow in Oklab, not brown in sRGB
#[test]
#[ignore = "requires GPU backend"]
fn golden_oklab_vs_srgb_comparison() {
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 300))
        .expect("Failed to create harness");

    // Top: sRGB (will look muddy/brown in the middle)
    let srgb_gradient = Gradient::linear(0.0)
        .stop(Color::from_rgb(1.0, 0.0, 0.0), 0.0)
        .stop(Color::from_rgb(0.0, 1.0, 0.0), 1.0)
        .srgb()
        .build();

    // Bottom: Oklab (will go through yellow, look more natural)
    let oklab_gradient = Gradient::linear(0.0)
        .stop(Color::from_rgb(1.0, 0.0, 0.0), 0.0)
        .stop(Color::from_rgb(0.0, 1.0, 0.0), 1.0)
        .oklab()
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

/// Test Oklab on blue-to-yellow (maintains saturation)
#[test]
#[ignore = "requires GPU backend"]
fn golden_oklab_blue_yellow() {
    let mut harness = pollster::block_on(GradientTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let gradient = Gradient::linear(0.0)
        .stop(Color::from_rgb(0.0, 0.3, 1.0), 0.0)
        .stop(Color::from_rgb(1.0, 0.9, 0.0), 1.0)
        .oklab()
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
        .render_and_compare("gradients/oklab_blue_yellow", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// =============================================================================
// Multiple Quads Test
// =============================================================================

/// Test multiple quads with different gradients
#[test]
#[ignore = "requires GPU backend"]
fn golden_gradient_gallery() {
    let mut harness = pollster::block_on(GradientTestHarness::new(500, 400))
        .expect("Failed to create harness");

    // Create various gradients
    let linear = Gradient::linear(45.0)
        .stop(Color::from_rgb(0.9, 0.2, 0.4), 0.0)
        .stop(Color::from_rgb(0.2, 0.4, 0.9), 1.0)
        .oklab()
        .build();

    let radial = Gradient::radial()
        .stop(Color::from_rgb(1.0, 0.9, 0.7), 0.0)
        .stop(Color::from_rgb(0.4, 0.2, 0.6), 1.0)
        .build();

    let conic = Gradient::conic()
        .stop(Color::from_rgb(0.2, 0.7, 0.5), 0.0)
        .stop(Color::from_rgb(0.8, 0.4, 0.2), 0.5)
        .stop(Color::from_rgb(0.2, 0.7, 0.5), 1.0)
        .build();

    let striped = Gradient::linear(0.0)
        .stop(Color::from_rgb(0.1, 0.1, 0.1), 0.0)
        .stop(Color::from_rgb(0.9, 0.9, 0.9), 0.1)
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
