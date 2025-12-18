//! Builder for configuring compositor initialization.
//!
//! Use [`CompositorBuilder`] when you need fine-grained control over
//! pipeline pre-warming, or when you want to defer compilation to a
//! loading screen.
//!
//! # Example
//!
//! ```ignore
//! use lumina::{Compositor, PipelineSet};
//!
//! // Simple usage - STANDARD pipelines pre-warmed automatically
//! let compositor = Compositor::new(&device, &queue, width, height, format, scale)?;
//!
//! // Advanced usage - defer pipeline compilation
//! let compositor = Compositor::builder()
//!     .size(width, height)
//!     .scale(scale)
//!     .skip_prewarm()
//!     .build(&device, &queue, format)?;
//!
//! // Later, during loading screen
//! compositor.prewarm_pipelines(PipelineSet::RICH)?;
//!
//! // Minimal footprint for embedded
//! let compositor = Compositor::builder()
//!     .size(800, 480)
//!     .scale(1.0)
//!     .prewarm(PipelineSet::MINIMAL)
//!     .build(&device, &queue, format)?;
//! ```

use crate::backend::pipelines::PipelineSet;
use crate::compositor::{Compositor, CompositorError};

/// Builder for configuring compositor initialization.
///
/// Create a builder using [`Compositor::builder()`], then configure it with
/// method chaining, and finally call [`build()`](Self::build) to create
/// the compositor.
///
/// # Defaults
///
/// - Size: 800x600
/// - Scale: 1.0
/// - Pre-warm: [`PipelineSet::STANDARD`]
///
/// # Example
///
/// ```ignore
/// let compositor = Compositor::builder()
///     .size(1920, 1080)
///     .scale(2.0)  // HiDPI
///     .prewarm(PipelineSet::RICH)
///     .build(&device, &queue, format)?;
/// ```
#[derive(Debug, Clone)]
pub struct CompositorBuilder {
    width: u32,
    height: u32,
    scale: f32,
    prewarm_set: Option<PipelineSet>,
    buffer_capacity: usize,
}

/// Default buffer capacity for quad instances (1024 quads)
const DEFAULT_BUFFER_CAPACITY: usize = 1024;

impl CompositorBuilder {
    /// Creates a new builder with default settings.
    ///
    /// Defaults:
    /// - Size: 800x600
    /// - Scale: 1.0
    /// - Pre-warm: [`PipelineSet::STANDARD`]
    /// - Buffer capacity: 1024 quads
    pub fn new() -> Self {
        Self {
            width: 800,
            height: 600,
            scale: 1.0,
            prewarm_set: Some(PipelineSet::standard()),
            buffer_capacity: DEFAULT_BUFFER_CAPACITY,
        }
    }

    /// Sets the viewport size in physical pixels.
    ///
    /// This should match `window.inner_size()`.
    #[must_use]
    pub fn size(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// Sets the HiDPI scale factor.
    ///
    /// This should match `window.scale_factor()`:
    /// - 1.0 for standard displays
    /// - 2.0 for Retina/HiDPI displays
    #[must_use]
    pub fn scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// Specifies which pipelines to pre-warm during build.
    ///
    /// Use preset constants like [`PipelineSet::STANDARD`] or build
    /// a custom set with [`PipelineSet::builder()`].
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Use a preset
    /// builder.prewarm(PipelineSet::RICH)
    ///
    /// // Custom set
    /// builder.prewarm(
    ///     PipelineSet::STANDARD
    ///         .with(Pipeline::Material)
    ///         .without(Pipeline::Kawase)
    /// )
    /// ```
    #[must_use]
    pub fn prewarm(mut self, set: PipelineSet) -> Self {
        self.prewarm_set = Some(set);
        self
    }

    /// Skips automatic pre-warming during build.
    ///
    /// Use this when you want to control pipeline compilation timing,
    /// such as during a loading screen. Call
    /// [`Compositor::prewarm_pipelines`] manually before first render.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create compositor without pre-warming
    /// let mut compositor = Compositor::builder()
    ///     .size(width, height)
    ///     .scale(scale)
    ///     .skip_prewarm()
    ///     .build(&device, &queue, format)?;
    ///
    /// // Later, during loading screen
    /// compositor.prewarm_pipelines(PipelineSet::RICH)?;
    /// ```
    #[must_use]
    pub fn skip_prewarm(mut self) -> Self {
        self.prewarm_set = None;
        self
    }

    /// Sets the instance buffer capacity (number of quads).
    ///
    /// The default is 1024 quads, which is sufficient for most UI. Increase
    /// this for applications that render many quads per frame (e.g., particle
    /// systems, data visualizations, benchmarks).
    ///
    /// # Memory Usage
    ///
    /// Each quad uses ~184 bytes. Examples:
    /// - 1,024 quads (default): ~184 KB
    /// - 10,000 quads: ~1.8 MB
    /// - 100,000 quads: ~18 MB
    ///
    /// For embedded devices with limited memory, consider using a smaller
    /// capacity and batching renders if needed.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Benchmark with 10K+ quads
    /// let compositor = Compositor::builder()
    ///     .size(width, height)
    ///     .buffer_capacity(100_000)
    ///     .build(&device, &queue, format)?;
    /// ```
    #[must_use]
    pub fn buffer_capacity(mut self, capacity: usize) -> Self {
        self.buffer_capacity = capacity;
        self
    }

    /// Builds the compositor with the configured settings.
    ///
    /// This compiles the specified pipelines (unless [`skip_prewarm()`](Self::skip_prewarm)
    /// was called) and initializes all GPU resources.
    ///
    /// # Arguments
    ///
    /// - `device`: WGPU device for GPU resource creation
    /// - `queue`: WGPU queue for initial buffer uploads
    /// - `surface_format`: Texture format for render targets (from surface capabilities)
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::PipelineCompilationFailed`] if any pipeline
    /// fails to compile (usually indicates a GPU driver issue).
    pub fn build(
        self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Result<Compositor, CompositorError> {
        Compositor::new_with_options(
            device,
            queue,
            self.width,
            self.height,
            surface_format,
            self.scale,
            self.prewarm_set,
            self.buffer_capacity,
        )
    }
}

impl Default for CompositorBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_defaults() {
        let builder = CompositorBuilder::new();
        assert_eq!(builder.width, 800);
        assert_eq!(builder.height, 600);
        assert_eq!(builder.scale, 1.0);
        assert!(builder.prewarm_set.is_some());
    }

    #[test]
    fn builder_size() {
        let builder = CompositorBuilder::new().size(1920, 1080);
        assert_eq!(builder.width, 1920);
        assert_eq!(builder.height, 1080);
    }

    #[test]
    fn builder_scale() {
        let builder = CompositorBuilder::new().scale(2.0);
        assert_eq!(builder.scale, 2.0);
    }

    #[test]
    fn builder_prewarm() {
        let builder = CompositorBuilder::new().prewarm(PipelineSet::minimal());
        assert!(builder.prewarm_set.is_some());
        assert_eq!(builder.prewarm_set.unwrap().len(), 1);
    }

    #[test]
    fn builder_skip_prewarm() {
        let builder = CompositorBuilder::new().skip_prewarm();
        assert!(builder.prewarm_set.is_none());
    }

    #[test]
    fn builder_chaining() {
        let builder = CompositorBuilder::new()
            .size(1920, 1080)
            .scale(2.0)
            .prewarm(PipelineSet::rich());

        assert_eq!(builder.width, 1920);
        assert_eq!(builder.height, 1080);
        assert_eq!(builder.scale, 2.0);
        assert!(builder.prewarm_set.is_some());
    }
}
