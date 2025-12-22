//! Shared test utilities for integration tests.
//!
//! This module is not compiled as a test itself - it provides
//! common helpers for other test modules.

use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::gradients::GradientBuffer;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::backend::materials::{Material, MaterialBuffer};
use lumina::testing::{ComparisonResult, GoldenTest};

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
    pub materials: MaterialBuffer,
    pub gradients: GradientBuffer,
    pub golden: GoldenTest,
}

impl GradientTestHarness {
    pub async fn new(width: u32, height: u32) -> Result<Self, Box<dyn std::error::Error>> {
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

    pub fn add_gradient(&mut self, gradient: lumina::GradientDefinition) -> u32 {
        self.gradients.add(gradient)
    }

    pub fn add_material(&mut self, gradient_id: u32) -> u32 {
        self.materials
            .add(Material::new().advanced_gradient(gradient_id).build())
    }

    /// Add an arbitrary material (for optical effects testing, etc.)
    pub fn add_custom_material(&mut self, material: lumina::QuadMaterial) -> u32 {
        self.materials.add(material)
    }

    pub fn sync(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        self.gradients
            .sync(self.context.device(), self.context.queue())?;
        self.materials
            .sync(self.context.device(), self.context.queue())?;
        Ok(())
    }

    pub fn render_and_compare(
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

    /// Render and compare at a specific time for animated effects.
    pub fn render_and_compare_at_time(
        &mut self,
        name: &str,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
        time: f32,
    ) -> Result<ComparisonResult, Box<dyn std::error::Error>> {
        self.context.render_with_materials_and_gradients_at_time(
            instances,
            &self.materials,
            &self.gradients,
            clear_color,
            time,
        );
        let pixels = self.context.read_pixels();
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
            .color(Color::from_rgb(0.2, 0.4, 0.8)),
        QuadInstance::new()
            .at(200.0, 0.0)
            .size(200.0, 300.0)
            .color(Color::from_rgb(0.8, 0.3, 0.5)),
        // Some overlaid shapes
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(100.0, 100.0)
            .color(Color::from_rgb(1.0, 0.8, 0.2)),
        QuadInstance::new()
            .at(250.0, 150.0)
            .size(80.0, 80.0)
            .color(Color::from_rgb(0.2, 0.8, 0.4)),
    ]
}
