//! Shared test utilities for integration tests.
//!
//! This module is not compiled as a test itself - it provides
//! common helpers for other test modules.

// Each test binary includes this module independently, so items used
// by some binaries but not others will appear unused in the latter.
#![allow(dead_code)]

pub mod area;
pub mod blur;
pub mod coverage;
pub mod frame;
pub mod gradient;
pub mod rounded_rect;
pub mod silhouette;
pub mod zorder;

use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::backend::materials::Material;
use lumina::testing::{ComparisonResult, GoldenTest};

/// Asserts two renders of one `(width, height)` frame agree to within
/// `tolerance` levels on every channel. When they do not, both are saved under
/// `debug_dir` as `{name}_{left}.png` and `{name}_{right}.png`, and the panic
/// names how many pixels differ, by how much, and where.
pub fn assert_renders_agree(
    name: &str,
    (left_name, left): (&str, &[u8]),
    (right_name, right): (&str, &[u8]),
    (width, height): (u32, u32),
    tolerance: u8,
    debug_dir: &str,
) {
    assert_eq!(left.len(), right.len(), "{name}: renders of one size");
    let differing: Vec<u32> = left
        .as_chunks::<4>()
        .0
        .iter()
        .zip(right.as_chunks::<4>().0)
        .enumerate()
        .filter(|(_, (a, b))| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > tolerance))
        .map(|(pixel, _)| pixel as u32)
        .collect();
    if differing.is_empty() {
        return;
    }

    let largest = left
        .iter()
        .zip(right)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    let (min_x, min_y, max_x, max_y) =
        differing
            .iter()
            .fold((u32::MAX, u32::MAX, 0, 0), |(x0, y0, x1, y1), pixel| {
                let (x, y) = (pixel % width, pixel / width);
                (x0.min(x), y0.min(y), x1.max(x), y1.max(y))
            });
    let _ = std::fs::create_dir_all(debug_dir);
    for (side, pixels) in [(left_name, left), (right_name, right)] {
        let path = format!("{debug_dir}/{name}_{side}.png");
        let _ = image::save_buffer(path, pixels, width, height, image::ColorType::Rgba8);
    }
    panic!(
        "{name}: {} pixels differ by more than {tolerance} levels, by up to {largest}, within \
         ({min_x}, {min_y})–({max_x}, {max_y}); renders saved under {debug_dir}",
        differing.len()
    );
}

/// Returns the RGBA values of a single pixel from an RGBA pixel buffer.
///
/// Returns `None` if (x, y) is out of bounds for the given width and buffer length.
pub fn pixel_at(pixels: &[u8], x: u32, y: u32, width: u32) -> Option<[u8; 4]> {
    let idx = (y as usize)
        .checked_mul(width as usize)?
        .checked_add(x as usize)?
        .checked_mul(4)?;
    let slice = pixels.get(idx..idx + 4)?;
    Some([slice[0], slice[1], slice[2], slice[3]])
}

/// Computes the perceptual luminance (Rec. 709) of an RGBA pixel, in 0.0..1.0.
pub fn pixel_luminance(pixel: [u8; 4]) -> f32 {
    let r = pixel[0] as f32 / 255.0;
    let g = pixel[1] as f32 / 255.0;
    let b = pixel[2] as f32 / 255.0;
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Helper to save pixels as PNG for visual inspection.
pub fn save_png(path: &str, pixels: &[u8], width: u32, height: u32) {
    if let Some(parent) = std::path::Path::new(path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Some(img) = image::RgbaImage::from_raw(width, height, pixels.to_vec()) {
        let _ = img.save(path);
    }
}

/// Test harness with gradient and material buffer support.
///
/// Use this when tests need to render with gradients or custom materials.
pub struct GradientTestHarness {
    pub context: HeadlessContext,
    pub golden: GoldenTest,
}

impl GradientTestHarness {
    pub async fn new(width: u32, height: u32) -> Result<Self, Box<dyn std::error::Error>> {
        let config = HeadlessConfig::new(width, height);
        let context = HeadlessContext::new(config).await?;
        // Captured by the test harness and shown only on failure, so a golden
        // mismatch names the GPU that rendered it.
        let gpu = context.adapter_info();
        eprintln!(
            "headless adapter: {} ({:?}, {:?}, {} {})",
            gpu.name, gpu.backend, gpu.device_type, gpu.driver, gpu.driver_info
        );
        let golden = GoldenTest::from_env("tests/golden")
            .with_tolerance(2)
            .with_adapter(context.adapter_info());

        Ok(Self { context, golden })
    }

    pub fn add_gradient(&mut self, gradient: lumina::GradientDefinition) -> u32 {
        self.context
            .compositor_mut()
            .gradients_mut()
            .expect("compositor initialized")
            .add(&gradient)
    }

    pub fn add_material(&mut self, gradient_id: u32) -> u32 {
        self.context
            .compositor_mut()
            .materials_mut()
            .expect("compositor initialized")
            .get_or_insert(
                Material::new()
                    .advanced_gradient(gradient_id)
                    .build()
                    .unwrap(),
            )
    }

    /// Add an arbitrary material (for optical effects testing, etc.).
    ///
    /// Accepts a raw [`QuadMaterial`](lumina::QuadMaterial) or a
    /// [`Material`] builder (including one carrying box-shadows).
    pub fn add_custom_material(&mut self, material: impl Into<Material>) -> u32 {
        self.context
            .compositor_mut()
            .materials_mut()
            .expect("compositor initialized")
            .get_or_insert(material)
    }

    /// Syncs materials and gradients to GPU.
    ///
    /// Note: This is now a no-op since the compositor handles syncing
    /// automatically during render(). Kept for backward compatibility.
    pub fn sync(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        Ok(())
    }

    pub fn render_and_compare(
        &mut self,
        name: &str,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
    ) -> Result<ComparisonResult, Box<dyn std::error::Error>> {
        self.context
            .render(instances, clear_color)
            .expect("frame renders");
        let pixels = self.context.read_pixels()?;
        let (width, height) = self.context.dimensions();
        let result = self.golden.compare(name, &pixels, width, height)?;
        Ok(result)
    }

    /// Render and compare at a specific time for animated effects.
    pub fn render_and_compare_at_time(
        &mut self,
        name: &str,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
        time: f64,
    ) -> Result<ComparisonResult, Box<dyn std::error::Error>> {
        self.context
            .render_at_time(instances, clear_color, time)
            .expect("frame renders");
        let pixels = self.context.read_pixels()?;
        let (width, height) = self.context.dimensions();
        let result = self.golden.compare(name, &pixels, width, height)?;
        Ok(result)
    }
}

/// Helper to create a colorful background pattern for backdrop tests.
pub fn create_backdrop_background() -> Vec<QuadInstance> {
    vec![
        // Base gradient-like pattern
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(200.0, 300.0)
            .color(Color::srgb(0.2, 0.4, 0.8)),
        QuadInstance::new()
            .at(200.0, 0.0)
            .size(200.0, 300.0)
            .color(Color::srgb(0.8, 0.3, 0.5)),
        // Some overlaid shapes
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(100.0, 100.0)
            .color(Color::srgb(1.0, 0.8, 0.2)),
        QuadInstance::new()
            .at(250.0, 150.0)
            .size(80.0, 80.0)
            .color(Color::srgb(0.2, 0.8, 0.4)),
    ]
}
