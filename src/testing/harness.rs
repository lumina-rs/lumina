//! Headless test harness for GPU rendering tests.
//!
//! Combines `HeadlessContext` with `GoldenTest` for easy test writing.

use std::path::Path;

use crate::backend::buffers::QuadInstance;
use crate::backend::headless::{HeadlessConfig, HeadlessContext, HeadlessError};
use crate::testing::golden::{ComparisonResult, GoldenTest, GoldenTestError};

/// Combined error type for test harness operations.
#[derive(Debug)]
pub enum HarnessError {
    /// Headless rendering error
    Headless(HeadlessError),
    /// Golden comparison error
    Golden(GoldenTestError),
}

impl std::fmt::Display for HarnessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Headless(e) => write!(f, "headless error: {}", e),
            Self::Golden(e) => write!(f, "golden test error: {}", e),
        }
    }
}

impl std::error::Error for HarnessError {}

impl From<HeadlessError> for HarnessError {
    fn from(e: HeadlessError) -> Self {
        Self::Headless(e)
    }
}

impl From<GoldenTestError> for HarnessError {
    fn from(e: GoldenTestError) -> Self {
        Self::Golden(e)
    }
}

/// Headless test harness combining GPU rendering with golden image comparison.
///
/// Provides a simple interface for writing rendering tests.
///
/// # Example
/// ```ignore
/// let harness = pollster::block_on(HeadlessTestHarness::new(400, 300))?;
///
/// let instances = vec![QuadInstance { /* ... */ }];
/// let result = harness.render_and_compare(
///     "rounded_rect",
///     &instances,
///     wgpu::Color::WHITE,
/// )?;
///
/// assert!(result.matches, "Image mismatch: {:.2}% different", result.diff_percentage());
/// ```
pub struct HeadlessTestHarness {
    context: HeadlessContext,
    golden: GoldenTest,
}

impl HeadlessTestHarness {
    /// Creates a new test harness with the given dimensions.
    ///
    /// Uses the default golden directory (`tests/golden/`).
    pub async fn new(width: u32, height: u32) -> Result<Self, HarnessError> {
        Self::with_golden_dir(width, height, "tests/golden").await
    }

    /// Creates a new test harness with a custom golden directory.
    pub async fn with_golden_dir(
        width: u32,
        height: u32,
        golden_dir: impl AsRef<Path>,
    ) -> Result<Self, HarnessError> {
        let config = HeadlessConfig::new(width, height);
        let context = HeadlessContext::new(config).await?;

        let golden = GoldenTest::new(golden_dir).with_tolerance(2);

        Ok(Self { context, golden })
    }

    /// Sets the tolerance for pixel comparison.
    pub fn with_tolerance(mut self, tolerance: u8) -> Self {
        self.golden = GoldenTest::new(self.golden.golden_path("").parent().unwrap())
            .with_tolerance(tolerance);
        self
    }

    /// Enables creating golden images when they don't exist.
    pub fn with_create_if_missing(mut self, create: bool) -> Self {
        self.golden = GoldenTest::new(self.golden.golden_path("").parent().unwrap())
            .with_create_if_missing(create);
        self
    }

    /// Renders instances and compares against a golden image.
    ///
    /// # Arguments
    /// * `name` - Test name (used to find `{name}.png` in golden dir)
    /// * `instances` - Quad instances to render
    /// * `clear_color` - Background color
    ///
    /// # Returns
    /// Comparison result indicating whether the images match.
    pub fn render_and_compare(
        &mut self,
        name: &str,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
    ) -> Result<ComparisonResult, HarnessError> {
        self.context.render(instances, clear_color);
        let pixels = self.context.read_pixels()?;
        let (width, height) = self.context.dimensions();

        let result = self.golden.compare(name, &pixels, width, height)?;
        Ok(result)
    }

    /// Renders instances and saves as a new golden image.
    ///
    /// Use this to create initial golden images or update them
    /// after intentional visual changes.
    pub fn render_and_save(
        &mut self,
        name: &str,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
    ) -> Result<(), HarnessError> {
        self.context.render(instances, clear_color);
        let pixels = self.context.read_pixels()?;
        let (width, height) = self.context.dimensions();

        self.golden.update_golden(name, &pixels, width, height)?;
        Ok(())
    }

    /// Returns the rendered pixels after rendering the given instances.
    ///
    /// This is useful for custom post-processing or saving to arbitrary paths.
    pub fn render_to_pixels(
        &mut self,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, HarnessError> {
        self.context.render(instances, clear_color);
        Ok(self.context.read_pixels()?)
    }

    /// Returns a reference to the underlying headless context.
    pub fn context(&self) -> &HeadlessContext {
        &self.context
    }

    /// Returns a mutable reference to the underlying headless context.
    pub fn context_mut(&mut self) -> &mut HeadlessContext {
        &mut self.context
    }

    /// Returns a reference to the golden test configuration.
    pub fn golden(&self) -> &GoldenTest {
        &self.golden
    }
}
