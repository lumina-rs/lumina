//! Pipeline enumeration and preset configurations.
//!
//! This module provides types for identifying and grouping pipelines
//! for pre-warming during compositor initialization.
//!
//! # Pipeline Pre-warming
//!
//! GPU pipelines require shader compilation, which can cause visible stutter
//! (50-200ms on WASM, 10-50ms native) on first use. Pre-warming compiles
//! pipelines during initialization to eliminate this stutter.
//!
//! # Presets
//!
//! Use [`PipelineSet`] preset functions for common configurations:
//!
//! - [`PipelineSet::minimal()`] - Just SDF shapes (embedded kiosks)
//! - [`PipelineSet::core()`] - Shapes + text (simple apps)
//! - [`PipelineSet::standard()`] - Core + blur/blit (default for most apps)
//! - [`PipelineSet::rich()`] - Standard + materials/styled text (game HUDs)
//! - [`PipelineSet::all()`] - Everything (OS shells, testing)

use std::collections::HashSet;

/// Individual pipeline identifiers.
///
/// Each variant corresponds to a render pipeline that can be pre-warmed
/// during compositor initialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Pipeline {
    /// SDF shape rendering (rounded rects, shadows, borders).
    Sdf,
    /// Basic text rendering from glyph atlas.
    Text,
    /// RGBA color glyph rendering (emoji, COLR, CBDT/sbix).
    ColorText,
    /// Styled text with outlines and shadows.
    StyledText,
    /// Gaussian blur for backdrop effects.
    Blur,
    /// Kawase blur (fast alternative to Gaussian, ~7x faster).
    Kawase,
    /// DualFilter blur (ultra-fast for large radii, ~14x faster).
    DualFilter,
    /// Material composite with vibrancy, brightness, noise.
    Material,
    /// Backdrop-aware text rendering.
    VibrantText,
    /// Texture copy/composite operations.
    Blit,
    /// Feedback effects (trails, tunnels, warp distortions).
    Feedback,
    /// Colour-matrix post-processing filter (brightness, grayscale, sepia, hue-rotate, …).
    ColorMatrix,
    /// Mip-pyramid progressive blur (downsample chain + per-pixel LOD resolve).
    MipPyramid,
    /// SDF text rendering (resolution-independent).
    #[cfg(feature = "text-sdf")]
    SdfText,
}

impl Pipeline {
    /// Returns all pipeline variants.
    fn all_variants() -> &'static [Pipeline] {
        &[
            Pipeline::Sdf,
            Pipeline::Text,
            Pipeline::ColorText,
            Pipeline::StyledText,
            Pipeline::Blur,
            Pipeline::Kawase,
            Pipeline::DualFilter,
            Pipeline::Material,
            Pipeline::VibrantText,
            Pipeline::Blit,
            Pipeline::Feedback,
            Pipeline::ColorMatrix,
            Pipeline::MipPyramid,
            #[cfg(feature = "text-sdf")]
            Pipeline::SdfText,
        ]
    }
}

/// A set of pipelines to pre-warm.
///
/// Use the preset functions for common configurations, or build a custom
/// set with the builder pattern.
///
/// # Example
///
/// ```
/// use lumina::backend::pipelines::{Pipeline, PipelineSet};
///
/// // Use a preset
/// let standard = PipelineSet::standard();
///
/// // Customize a preset
/// let custom = PipelineSet::standard()
///     .with(Pipeline::Material)
///     .without(Pipeline::Kawase);
///
/// // Build from scratch
/// let minimal = PipelineSet::builder()
///     .include(Pipeline::Sdf)
///     .include(Pipeline::Text)
///     .build();
/// ```
#[derive(Debug, Clone)]
pub struct PipelineSet {
    pipelines: HashSet<Pipeline>,
}

impl PipelineSet {
    /// Creates an empty pipeline set.
    pub fn empty() -> Self {
        Self {
            pipelines: HashSet::new(),
        }
    }

    /// Creates the MINIMAL preset (runtime version).
    ///
    /// Just SDF shapes - smallest possible footprint.
    /// Use case: Embedded kiosk with pre-rendered text.
    pub fn minimal() -> Self {
        Self {
            pipelines: [Pipeline::Sdf].into_iter().collect(),
        }
    }

    /// Creates the CORE preset (runtime version).
    ///
    /// Shapes + basic text - most apps need both.
    /// Use case: Simple desktop/mobile apps.
    pub fn core() -> Self {
        Self {
            pipelines: [Pipeline::Sdf, Pipeline::Text].into_iter().collect(),
        }
    }

    /// Creates the STANDARD preset (runtime version).
    ///
    /// Core + glass effects - blur, materials, and compositing.
    /// Use case: Web dashboards, desktop apps with frosted glass.
    /// This is the DEFAULT for `Compositor::new()`.
    pub fn standard() -> Self {
        Self {
            pipelines: [
                Pipeline::Sdf,
                Pipeline::Text,
                Pipeline::Kawase,
                Pipeline::Material,
                Pipeline::Blit,
            ]
            .into_iter()
            .collect(),
        }
    }

    /// Creates the RICH preset (runtime version).
    ///
    /// Standard + styled text for outlines/shadows.
    /// Use case: Game HUD with rich aesthetics.
    pub fn rich() -> Self {
        Self {
            pipelines: [
                Pipeline::Sdf,
                Pipeline::Text,
                Pipeline::StyledText,
                Pipeline::Kawase,
                Pipeline::DualFilter,
                Pipeline::Material,
                Pipeline::Blit,
            ]
            .into_iter()
            .collect(),
        }
    }

    /// Creates the ALL preset (runtime version).
    ///
    /// All pipelines compiled.
    /// Use case: OS shell compositor, testing.
    pub fn all() -> Self {
        Self {
            pipelines: Pipeline::all_variants().iter().copied().collect(),
        }
    }

    /// Creates a builder for constructing a custom pipeline set.
    pub fn builder() -> PipelineSetBuilder {
        PipelineSetBuilder::new()
    }

    /// Adds a pipeline to this set.
    #[must_use]
    pub fn with(mut self, pipeline: Pipeline) -> Self {
        self.pipelines.insert(pipeline);
        self
    }

    /// Removes a pipeline from this set.
    #[must_use]
    pub fn without(mut self, pipeline: Pipeline) -> Self {
        self.pipelines.remove(&pipeline);
        self
    }

    /// Returns true if this set contains the given pipeline.
    pub fn contains(&self, pipeline: Pipeline) -> bool {
        self.pipelines.contains(&pipeline)
    }

    /// Returns an iterator over the pipelines in this set.
    pub fn iter(&self) -> impl Iterator<Item = Pipeline> + '_ {
        self.pipelines.iter().copied()
    }

    /// Returns the number of pipelines in this set.
    pub fn len(&self) -> usize {
        self.pipelines.len()
    }

    /// Returns true if this set is empty.
    pub fn is_empty(&self) -> bool {
        self.pipelines.is_empty()
    }
}

impl Default for PipelineSet {
    fn default() -> Self {
        Self::standard()
    }
}

/// Builder for constructing custom pipeline sets.
#[derive(Debug, Clone, Default)]
pub struct PipelineSetBuilder {
    pipelines: HashSet<Pipeline>,
}

impl PipelineSetBuilder {
    /// Creates a new empty builder.
    pub fn new() -> Self {
        Self {
            pipelines: HashSet::new(),
        }
    }

    /// Includes a pipeline in the set.
    #[must_use]
    pub fn include(mut self, pipeline: Pipeline) -> Self {
        self.pipelines.insert(pipeline);
        self
    }

    /// Includes the SDF pipeline.
    #[must_use]
    pub fn sdf(self) -> Self {
        self.include(Pipeline::Sdf)
    }

    /// Includes the Text pipeline.
    #[must_use]
    pub fn text(self) -> Self {
        self.include(Pipeline::Text)
    }

    /// Includes the ColorText pipeline.
    #[must_use]
    pub fn color_text(self) -> Self {
        self.include(Pipeline::ColorText)
    }

    /// Includes the StyledText pipeline.
    #[must_use]
    pub fn styled_text(self) -> Self {
        self.include(Pipeline::StyledText)
    }

    /// Includes the Blur pipeline.
    #[must_use]
    pub fn blur(self) -> Self {
        self.include(Pipeline::Blur)
    }

    /// Includes the Kawase blur pipeline.
    #[must_use]
    pub fn kawase(self) -> Self {
        self.include(Pipeline::Kawase)
    }

    /// Includes the DualFilter blur pipeline.
    #[must_use]
    pub fn dual_filter(self) -> Self {
        self.include(Pipeline::DualFilter)
    }

    /// Includes the Material pipeline.
    #[must_use]
    pub fn material(self) -> Self {
        self.include(Pipeline::Material)
    }

    /// Includes the VibrantText pipeline.
    #[must_use]
    pub fn vibrant_text(self) -> Self {
        self.include(Pipeline::VibrantText)
    }

    /// Includes the Blit pipeline.
    #[must_use]
    pub fn blit(self) -> Self {
        self.include(Pipeline::Blit)
    }

    /// Includes the SdfText pipeline.
    #[cfg(feature = "text-sdf")]
    #[must_use]
    pub fn sdf_text(self) -> Self {
        self.include(Pipeline::SdfText)
    }

    /// Includes the Feedback pipeline.
    #[must_use]
    pub fn feedback(self) -> Self {
        self.include(Pipeline::Feedback)
    }

    /// Includes the colour-matrix filter pipeline.
    #[must_use]
    pub fn color_matrix(self) -> Self {
        self.include(Pipeline::ColorMatrix)
    }

    /// Builds the pipeline set.
    pub fn build(self) -> PipelineSet {
        PipelineSet {
            pipelines: self.pipelines,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipeline_set_minimal() {
        let set = PipelineSet::minimal();
        assert!(set.contains(Pipeline::Sdf));
        assert!(!set.contains(Pipeline::Text));
        assert_eq!(set.len(), 1);
    }

    #[test]
    fn pipeline_set_core() {
        let set = PipelineSet::core();
        assert!(set.contains(Pipeline::Sdf));
        assert!(set.contains(Pipeline::Text));
        assert_eq!(set.len(), 2);
    }

    #[test]
    fn pipeline_set_standard() {
        let set = PipelineSet::standard();
        assert!(set.contains(Pipeline::Sdf));
        assert!(set.contains(Pipeline::Text));
        assert!(set.contains(Pipeline::Kawase));
        assert!(set.contains(Pipeline::Material));
        assert!(set.contains(Pipeline::Blit));
        assert_eq!(set.len(), 5);
    }

    #[test]
    fn pipeline_set_rich() {
        let set = PipelineSet::rich();
        assert!(set.contains(Pipeline::Sdf));
        assert!(set.contains(Pipeline::Text));
        assert!(set.contains(Pipeline::StyledText));
        assert!(set.contains(Pipeline::Kawase));
        assert!(set.contains(Pipeline::DualFilter));
        assert!(set.contains(Pipeline::Material));
        assert!(set.contains(Pipeline::Blit));
        assert_eq!(set.len(), 7);
    }

    #[test]
    fn pipeline_set_all() {
        let set = PipelineSet::all();
        assert!(set.contains(Pipeline::Sdf));
        assert!(set.contains(Pipeline::Text));
        assert!(set.contains(Pipeline::ColorText));
        assert!(set.contains(Pipeline::StyledText));
        assert!(set.contains(Pipeline::Blur));
        assert!(set.contains(Pipeline::Kawase));
        assert!(set.contains(Pipeline::DualFilter));
        assert!(set.contains(Pipeline::Material));
        assert!(set.contains(Pipeline::VibrantText));
        assert!(set.contains(Pipeline::Blit));
        assert!(set.contains(Pipeline::Feedback));
        assert!(set.contains(Pipeline::ColorMatrix));
        assert!(set.contains(Pipeline::MipPyramid));
        #[cfg(not(feature = "text-sdf"))]
        assert_eq!(set.len(), 13);
        #[cfg(feature = "text-sdf")]
        assert_eq!(set.len(), 14);
    }

    #[test]
    fn pipeline_set_with_without() {
        let set = PipelineSet::standard()
            .with(Pipeline::Material)
            .without(Pipeline::Kawase);

        assert!(set.contains(Pipeline::Sdf));
        assert!(set.contains(Pipeline::Text));
        assert!(!set.contains(Pipeline::Kawase));
        assert!(set.contains(Pipeline::Blit));
        assert!(set.contains(Pipeline::Material));
    }

    #[test]
    fn pipeline_set_builder() {
        let set = PipelineSet::builder().sdf().text().kawase().build();

        assert!(set.contains(Pipeline::Sdf));
        assert!(set.contains(Pipeline::Text));
        assert!(set.contains(Pipeline::Kawase));
        assert!(!set.contains(Pipeline::Blit));
        assert_eq!(set.len(), 3);
    }

    #[test]
    fn pipeline_set_empty() {
        let set = PipelineSet::empty();
        assert!(set.is_empty());
        assert_eq!(set.len(), 0);
    }

    #[test]
    fn pipeline_set_default_is_standard() {
        let default = PipelineSet::default();
        let standard = PipelineSet::standard();
        assert_eq!(default.len(), standard.len());
    }

    #[test]
    fn pipeline_set_iter() {
        let set = PipelineSet::core();
        let pipelines: Vec<_> = set.iter().collect();
        assert_eq!(pipelines.len(), 2);
        assert!(pipelines.contains(&Pipeline::Sdf));
        assert!(pipelines.contains(&Pipeline::Text));
    }
}
