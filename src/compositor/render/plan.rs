//! Render plan types for the unified render pipeline.
//!
//! This module defines the core types that describe *what* to render and *where*,
//! replacing hard-coded render pathways with data-driven render plans.
//!
//! # Architecture
//!
//! A [`RenderPlan`] is a sequence of [`RenderStep`]s. Each step either renders
//! content, applies an effect, or both. The compositor's plan executor iterates
//! through steps in order, resolving targets and applying damage-aware scissoring.
//!
//! # Example Plan (Backdrop)
//!
//! ```text
//! RenderPlan (6 steps, z: 0.0..100.0):
//!   0. Background to output → Output [content: BelowContentBoundary]
//!   1. Background to scene → Scene [content: BelowContentBoundary]
//!   2. Blit region to blur → RegionBlur(0, A) [effect: Blit]
//!   3. Blur region → RegionBlur(0, A) [effect: Blur]
//!   4. Composite region → Output [effect: MaterialComposite]
//!   5. Foreground to output → Output [content: AtOrAboveContentBoundary]
//! ```

use crate::compositor::config::BlurAlgorithm;
use crate::compositor::feedback::FeedbackConfig;

#[cfg(feature = "text")]
use crate::compositor::state::RenderBatch;

/// Identifies where rendering output goes.
///
/// Each target maps to a specific GPU texture view that the compositor manages.
/// The executor resolves these to actual `wgpu::TextureView` references at runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RenderTarget {
    /// Final output texture (swapchain surface).
    Output,
    /// Scene texture for blur sampling.
    ///
    /// Used by backdrop blur to capture the background before applying effects,
    /// and by vibrant text to sample backdrop luminance.
    Scene,
    /// Feedback ping-pong buffer.
    ///
    /// The feedback system alternates between two buffers each frame:
    /// - Buffer 0 (A) and Buffer 1 (B)
    /// - Current frame reads from one, writes to the other
    /// - After render, the indices swap
    Feedback(u8),
    /// Per-region blur target.
    ///
    /// Each backdrop region has its own pair of blur buffers for ping-pong
    /// blur algorithms (Kawase, DualFilter). The `buffer` field selects which
    /// of the pair (0 = A, 1 = B).
    RegionBlur {
        /// Index into the backdrop regions array.
        region: usize,
        /// Which ping-pong buffer (0 = A, 1 = B).
        buffer: u8,
    },
}

/// Selects which batches from SortedRenderData to render.
///
/// Used to split content into background (below backdrop) and foreground (above backdrop),
/// or to render all content in the simple path.
///
/// # Layer-Based Selection
///
/// Prefer using [`BelowLayer`] and [`AtOrAboveLayer`] variants over raw z-thresholds.
/// These derive their thresholds from [`RenderLayer::z_threshold()`], ensuring
/// consistency across the codebase.
///
/// ```ignore
/// // Preferred: uses RenderLayer constants
/// let bg_content = ContentSelector::backdrop_source();
///
/// // Legacy: hardcoded threshold (avoid in new code)
/// let bg_content = ContentSelector::ZBelow(25.0);
/// ```
///
/// [`BelowLayer`]: ContentSelector::BelowLayer
/// [`AtOrAboveLayer`]: ContentSelector::AtOrAboveLayer
/// [`RenderLayer::z_threshold()`]: crate::backend::RenderLayer::z_threshold
#[derive(Debug, Clone, PartialEq)]
pub enum ContentSelector {
    /// All batches.
    All,
    /// Batches below a layer's z-threshold (content in previous layers).
    ///
    /// Uses [`RenderLayer::z_threshold()`] to determine the cutoff.
    /// Equivalent to `ZBelow(layer.z_threshold())`.
    ///
    /// [`RenderLayer::z_threshold()`]: crate::RenderLayer::z_threshold
    BelowLayer(crate::RenderLayer),
    /// Batches at or above a layer's z-threshold (content in this layer and above).
    ///
    /// Uses [`RenderLayer::z_threshold()`] to determine the cutoff.
    /// Equivalent to `ZAboveOrEqual(layer.z_threshold())`.
    ///
    /// [`RenderLayer::z_threshold()`]: crate::RenderLayer::z_threshold
    AtOrAboveLayer(crate::RenderLayer),
    /// Batches below the dynamic content boundary (background content for backdrop blur).
    ///
    /// The threshold is computed from actual quad data via [`SortedRenderData::layer_z_threshold()`],
    /// which finds the maximum z-index of Background layer quads and adds a small epsilon.
    ///
    /// Use this for backdrop blur source content where you need the exact boundary
    /// between Background and Foreground layers based on actual content.
    ///
    /// [`SortedRenderData::layer_z_threshold()`]: crate::compositor::state::SortedRenderData::layer_z_threshold
    BelowContentBoundary,
    /// Batches at or above the dynamic content boundary (foreground content for backdrop blur).
    ///
    /// The threshold is computed from actual quad data via [`SortedRenderData::layer_z_threshold()`].
    ///
    /// Use this for content rendered on top of backdrop blur effects.
    ///
    /// [`SortedRenderData::layer_z_threshold()`]: crate::compositor::state::SortedRenderData::layer_z_threshold
    AtOrAboveContentBoundary,
    /// Batches with min z-index below threshold (custom threshold).
    ///
    /// A batch is included if its minimum z-index is strictly less than the threshold.
    ///
    /// For standard layer-based selection, prefer [`BelowLayer`].
    /// For backdrop blur content boundaries, prefer [`BelowContentBoundary`].
    ///
    /// [`BelowLayer`]: ContentSelector::BelowLayer
    /// [`BelowContentBoundary`]: ContentSelector::BelowContentBoundary
    ZBelow(f32),
    /// Batches with min z-index at or above threshold (custom threshold).
    ///
    /// A batch is included if its minimum z-index is >= the threshold.
    ///
    /// For standard layer-based selection, prefer [`AtOrAboveLayer`].
    /// For backdrop blur content boundaries, prefer [`AtOrAboveContentBoundary`].
    ///
    /// [`AtOrAboveLayer`]: ContentSelector::AtOrAboveLayer
    /// [`AtOrAboveContentBoundary`]: ContentSelector::AtOrAboveContentBoundary
    ZAboveOrEqual(f32),
    /// Specific batch index range [start, end).
    BatchRange {
        /// First batch index (inclusive).
        start: usize,
        /// Last batch index (exclusive).
        end: usize,
    },
    /// Solid backdrop regions (accessibility path).
    ///
    /// Renders solid-colored quads from the pre-uploaded solid region buffer.
    /// Used when reduced_transparency is enabled on backdrop regions.
    /// The number of quads to render is specified.
    SolidRegions {
        /// Number of solid region quads to render.
        count: u32,
    },
}

impl ContentSelector {
    /// Creates a selector for backdrop blur source content.
    ///
    /// Selects content below the foreground layer, which is what gets
    /// blurred for backdrop effects.
    #[inline]
    pub fn backdrop_source() -> Self {
        Self::BelowLayer(crate::RenderLayer::Foreground)
    }

    /// Creates a selector for foreground content (above backdrop blur).
    ///
    /// Selects content at or above the foreground layer threshold.
    #[inline]
    pub fn foreground() -> Self {
        Self::AtOrAboveLayer(crate::RenderLayer::Foreground)
    }

    /// Returns the static z-threshold for this selector, if applicable.
    ///
    /// Returns `Some(threshold)` for selectors with static thresholds.
    /// Returns `None` for:
    /// - `BelowContentBoundary` / `AtOrAboveContentBoundary` (dynamic, computed from data)
    /// - `BatchRange` / `SolidRegions` (not z-based)
    /// - `All` (no threshold)
    #[inline]
    pub fn z_threshold(&self) -> Option<f32> {
        match self {
            Self::All => None,
            Self::BelowLayer(layer) => Some(layer.z_threshold()),
            Self::AtOrAboveLayer(layer) => Some(layer.z_threshold()),
            Self::BelowContentBoundary | Self::AtOrAboveContentBoundary => None,
            Self::ZBelow(z) | Self::ZAboveOrEqual(z) => Some(*z),
            Self::BatchRange { .. } | Self::SolidRegions { .. } => None,
        }
    }

    /// Returns true if this selector uses a dynamic content boundary.
    ///
    /// Dynamic selectors compute their threshold from [`SortedRenderData::layer_z_threshold()`]
    /// at selection time.
    #[inline]
    pub fn is_dynamic(&self) -> bool {
        matches!(self, Self::BelowContentBoundary | Self::AtOrAboveContentBoundary)
    }
}

/// Effects that transform render targets.
///
/// Each effect is a separate GPU pass with explicit source/target. This matches
/// the GPU execution model where effects are always separate render passes.
///
/// Effects are applied AFTER content rendering for a step. If a step has both
/// content and an effect, the content is rendered first, then the effect is applied.
#[derive(Debug, Clone)]
pub enum Effect {
    /// Apply blur algorithm to a source texture.
    ///
    /// The blur may internally use ping-pong buffers for multi-pass algorithms.
    /// The executor tracks which buffer contains the final result.
    Blur {
        /// Source texture to blur.
        source: RenderTarget,
        /// Blur algorithm to use.
        algorithm: BlurAlgorithm,
        /// Blur radius in logical pixels.
        radius: f32,
        /// Whether to use linear color space for blur calculations.
        linear_space: bool,
    },
    /// Apply feedback transform (zoom, rotation, warp, fade).
    ///
    /// Transforms the previous frame's feedback buffer to create motion trails,
    /// tunnel effects, and other temporal effects.
    FeedbackTransform {
        /// Source feedback buffer.
        source: RenderTarget,
        /// Feedback configuration (decay, zoom, rotation, warp).
        config: FeedbackConfig,
    },
    /// Composite blurred region with material effects.
    ///
    /// Applies vibrancy, displacement, and noise to the blurred backdrop region
    /// and composites it onto the target with proper corner radius masking.
    ///
    /// Note: Uniforms must be prepared via `prepare_region_uniforms()` before
    /// the plan is executed. This effect uses the pre-prepared uniforms by region_index.
    MaterialComposite {
        /// Source blurred texture (not used directly - blur_results_in_a determines actual source).
        source: RenderTarget,
        /// Index into backdrop regions array.
        region_index: usize,
        /// Backdrop material configuration.
        config: crate::compositor::config::BackdropConfig,
        /// Physical pixel rect for SDF clipping [x, y, width, height].
        physical_rect: [u32; 4],
        /// Corner radii in physical pixels [tl, tr, br, bl].
        corner_radii: [f32; 4],
        /// Adjusted source rect for UV mapping.
        source_rect: [f32; 4],
        /// Scissor rect (may be expanded for displacement) [x, y, width, height].
        scissor_rect: [u32; 4],
        /// Whether this region uses adaptive vibrancy (temporal blending).
        adaptive: bool,
        /// Shape type for SDF masking (0=RoundedRect, 1=Ellipse, 2=Polygon, 3=Line).
        shape_type: u8,
    },
    /// Copy from source to target.
    ///
    /// Simple blit operation, typically used to copy feedback buffer to output
    /// or scene texture to blur input.
    Blit {
        /// Source texture to copy from.
        source: RenderTarget,
        /// Optional source UV rect [u, v, width, height] to copy a subregion.
        /// None means copy the entire source.
        source_rect: Option<[f32; 4]>,
    },
}

impl Effect {
    /// Returns a short name for logging and debugging.
    pub const fn name(&self) -> &'static str {
        match self {
            Effect::Blur { .. } => "Blur",
            Effect::FeedbackTransform { .. } => "FeedbackTransform",
            Effect::MaterialComposite { .. } => "MaterialComposite",
            Effect::Blit { .. } => "Blit",
        }
    }
}

/// Load operation for a render target.
///
/// Wraps `wgpu::LoadOp` to provide `Copy` semantics for use in render plans.
#[derive(Debug, Clone, Copy)]
pub enum LoadOp {
    /// Clear the target with the specified color.
    Clear(wgpu::Color),
    /// Preserve existing target contents.
    Load,
}

impl LoadOp {
    /// Converts to the corresponding wgpu load operation.
    #[inline]
    pub fn to_wgpu(self) -> wgpu::LoadOp<wgpu::Color> {
        match self {
            LoadOp::Clear(color) => wgpu::LoadOp::Clear(color),
            LoadOp::Load => wgpu::LoadOp::Load,
        }
    }
}

/// A single render step in the plan.
///
/// A step renders content, applies an effect, or both. Each step is one logical
/// operation for clarity and debuggability.
///
/// # Execution Order
///
/// 1. If `content` is `Some`, render the selected batches to `target`
/// 2. If `effect` is `Some`, apply the effect to `target`
///
/// The `load_op` determines whether the target is cleared or preserved before
/// the step begins.
#[derive(Debug, Clone)]
pub struct RenderStep {
    /// Human-readable label for debugging.
    pub label: &'static str,
    /// Where to render.
    pub target: RenderTarget,
    /// What content to render (None = effect-only step).
    pub content: Option<ContentSelector>,
    /// Effect to apply (None = content-only step).
    pub effect: Option<Effect>,
    /// Clear or preserve existing content.
    pub load_op: LoadOp,
}

/// Complete render plan for a frame.
///
/// Contains an ordered list of render steps plus z-index bounds for normalization.
/// The compositor caches plans and reuses them when the render configuration
/// (backdrop regions, feedback config) hasn't changed.
#[derive(Debug, Clone)]
pub struct RenderPlan {
    /// Ordered list of render steps.
    pub steps: Vec<RenderStep>,
    /// Minimum z-index for normalization.
    pub min_z: f32,
    /// Maximum z-index for normalization.
    pub max_z: f32,
}

impl RenderPlan {
    /// Creates an empty render plan.
    pub fn new() -> Self {
        Self {
            steps: Vec::new(),
            min_z: 0.0,
            max_z: 0.0,
        }
    }

    /// Returns a human-readable summary for debugging.
    ///
    /// # Example Output
    ///
    /// ```text
    /// RenderPlan (6 steps, z: 0.0..100.0):
    ///   0. Background to output → Output [content: BelowContentBoundary]
    ///   1. Background to scene → Scene [content: BelowContentBoundary]
    ///   ...
    /// ```
    pub fn summary(&self) -> String {
        use std::fmt::Write;

        let mut s = format!(
            "RenderPlan ({} steps, z: {:.1}..{:.1}):\n",
            self.steps.len(),
            self.min_z,
            self.max_z
        );

        for (i, step) in self.steps.iter().enumerate() {
            write!(s, "  {}. {} → {:?}", i, step.label, step.target).unwrap();
            if let Some(ref sel) = step.content {
                write!(s, " [content: {:?}]", sel).unwrap();
            }
            if let Some(ref eff) = step.effect {
                write!(s, " [effect: {}]", eff.name()).unwrap();
            }
            s.push('\n');
        }

        s
    }

    /// Returns the number of steps in this plan.
    #[inline]
    pub fn len(&self) -> usize {
        self.steps.len()
    }

    /// Returns true if this plan has no steps.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

impl Default for RenderPlan {
    fn default() -> Self {
        Self::new()
    }
}

/// Reference to a batch with pre-computed buffer ranges.
///
/// When selecting batches, text batches need their buffer ranges (start, count)
/// into the pre-accumulated text instance buffers. This struct carries both
/// the batch reference and those ranges.
#[cfg(feature = "text")]
#[derive(Clone)]
pub struct BatchRef<'a> {
    /// Reference to the render batch.
    pub batch: &'a RenderBatch,
    /// Range into scaled_text_buffer for plain Text batches: (start, count).
    pub text_range: Option<(u32, u32)>,
    /// Range into scaled_styled_text_buffer for styled Text batches: (start, count).
    pub styled_text_range: Option<(u32, u32)>,
    /// Range into scaled_vibrant_text_buffer for VibrantText batches: (start, count).
    pub vibrant_range: Option<(u32, u32)>,
}

#[cfg(feature = "text")]
impl std::fmt::Debug for BatchRef<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BatchRef")
            .field("batch", &"<RenderBatch>")
            .field("text_range", &self.text_range)
            .field("styled_text_range", &self.styled_text_range)
            .field("vibrant_range", &self.vibrant_range)
            .finish()
    }
}

/// Pre-computed text buffer ranges for a batch.
///
/// Used during batch selection to attach the correct buffer ranges to each
/// text batch. Ranges are computed during the text accumulation phase before
/// any render passes begin.
#[cfg(feature = "text")]
#[derive(Debug, Clone, Default)]
pub struct TextBatchRange {
    /// Range into scaled_text_buffer: (start, count).
    pub plain: Option<(u32, u32)>,
    /// Range into scaled_styled_text_buffer: (start, count).
    pub styled: Option<(u32, u32)>,
    /// Range into scaled_vibrant_text_buffer: (start, count).
    pub vibrant: Option<(u32, u32)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_plan_summary() {
        let plan = RenderPlan {
            steps: vec![
                RenderStep {
                    label: "Background to output",
                    target: RenderTarget::Output,
                    content: Some(ContentSelector::ZBelow(50.0)),
                    effect: None,
                    load_op: LoadOp::Clear(wgpu::Color::BLACK),
                },
                RenderStep {
                    label: "Blur region",
                    target: RenderTarget::RegionBlur {
                        region: 0,
                        buffer: 0,
                    },
                    content: None,
                    effect: Some(Effect::Blur {
                        source: RenderTarget::Scene,
                        algorithm: BlurAlgorithm::Kawase,
                        radius: 20.0,
                        linear_space: false,
                    }),
                    load_op: LoadOp::Load,
                },
            ],
            min_z: 0.0,
            max_z: 100.0,
        };

        let summary = plan.summary();
        assert!(summary.contains("2 steps"));
        assert!(summary.contains("z: 0.0..100.0"));
        assert!(summary.contains("Background to output"));
        assert!(summary.contains("ZBelow(50.0)"));
        assert!(summary.contains("Blur region"));
        assert!(summary.contains("[effect: Blur]"));
    }

    #[test]
    fn test_load_op_to_wgpu() {
        let clear = LoadOp::Clear(wgpu::Color::RED);
        match clear.to_wgpu() {
            wgpu::LoadOp::Clear(c) => {
                assert_eq!(c.r, 1.0);
                assert_eq!(c.g, 0.0);
            }
            _ => panic!("Expected Clear"),
        }

        let load = LoadOp::Load;
        assert!(matches!(load.to_wgpu(), wgpu::LoadOp::Load));
    }

    #[test]
    fn test_effect_name() {
        assert_eq!(
            Effect::Blur {
                source: RenderTarget::Scene,
                algorithm: BlurAlgorithm::Kawase,
                radius: 10.0,
                linear_space: false,
            }
            .name(),
            "Blur"
        );
        assert_eq!(
            Effect::Blit {
                source: RenderTarget::Output,
                source_rect: None,
            }
            .name(),
            "Blit"
        );
    }

    #[test]
    fn test_render_target_equality() {
        assert_eq!(RenderTarget::Output, RenderTarget::Output);
        assert_eq!(RenderTarget::Feedback(0), RenderTarget::Feedback(0));
        assert_ne!(RenderTarget::Feedback(0), RenderTarget::Feedback(1));
        assert_eq!(
            RenderTarget::RegionBlur {
                region: 0,
                buffer: 0
            },
            RenderTarget::RegionBlur {
                region: 0,
                buffer: 0
            }
        );
        assert_ne!(
            RenderTarget::RegionBlur {
                region: 0,
                buffer: 0
            },
            RenderTarget::RegionBlur {
                region: 1,
                buffer: 0
            }
        );
    }

    #[test]
    fn test_content_selector_variants() {
        // Just ensure all variants can be constructed
        let _ = ContentSelector::All;
        let _ = ContentSelector::ZBelow(50.0);
        let _ = ContentSelector::ZAboveOrEqual(50.0);
        let _ = ContentSelector::BatchRange { start: 0, end: 5 };
        let _ = ContentSelector::BelowLayer(crate::RenderLayer::Foreground);
        let _ = ContentSelector::AtOrAboveLayer(crate::RenderLayer::Foreground);
        let _ = ContentSelector::BelowContentBoundary;
        let _ = ContentSelector::AtOrAboveContentBoundary;
    }

    #[test]
    fn test_content_selector_backdrop_source() {
        let selector = ContentSelector::backdrop_source();
        assert!(matches!(
            selector,
            ContentSelector::BelowLayer(crate::RenderLayer::Foreground)
        ));
    }

    #[test]
    fn test_content_selector_foreground() {
        let selector = ContentSelector::foreground();
        assert!(matches!(
            selector,
            ContentSelector::AtOrAboveLayer(crate::RenderLayer::Foreground)
        ));
    }

    #[test]
    fn test_content_selector_z_threshold() {
        use crate::RenderLayer;

        // Layer-based selectors return layer thresholds
        assert_eq!(
            ContentSelector::BelowLayer(RenderLayer::Foreground).z_threshold(),
            Some(25.0)
        );
        assert_eq!(
            ContentSelector::AtOrAboveLayer(RenderLayer::Overlay).z_threshold(),
            Some(75.0)
        );

        // Raw z-based selectors return their value
        assert_eq!(ContentSelector::ZBelow(42.0).z_threshold(), Some(42.0));
        assert_eq!(ContentSelector::ZAboveOrEqual(99.0).z_threshold(), Some(99.0));

        // Dynamic selectors return None (threshold computed at selection time)
        assert_eq!(ContentSelector::BelowContentBoundary.z_threshold(), None);
        assert_eq!(ContentSelector::AtOrAboveContentBoundary.z_threshold(), None);

        // Non-z-based selectors return None
        assert_eq!(ContentSelector::All.z_threshold(), None);
        assert_eq!(
            ContentSelector::BatchRange { start: 0, end: 5 }.z_threshold(),
            None
        );
        assert_eq!(ContentSelector::SolidRegions { count: 3 }.z_threshold(), None);
    }

    #[test]
    fn test_content_selector_is_dynamic() {
        // Only content boundary selectors are dynamic
        assert!(ContentSelector::BelowContentBoundary.is_dynamic());
        assert!(ContentSelector::AtOrAboveContentBoundary.is_dynamic());

        // All other selectors are not dynamic
        assert!(!ContentSelector::All.is_dynamic());
        assert!(!ContentSelector::BelowLayer(crate::RenderLayer::Foreground).is_dynamic());
        assert!(!ContentSelector::AtOrAboveLayer(crate::RenderLayer::Foreground).is_dynamic());
        assert!(!ContentSelector::ZBelow(50.0).is_dynamic());
        assert!(!ContentSelector::ZAboveOrEqual(50.0).is_dynamic());
        assert!(!ContentSelector::BatchRange { start: 0, end: 5 }.is_dynamic());
        assert!(!ContentSelector::SolidRegions { count: 3 }.is_dynamic());
    }

    #[test]
    fn test_content_selector_layer_equivalence() {
        use crate::RenderLayer;

        // BelowLayer should be equivalent to ZBelow with the layer's threshold
        let layer_selector = ContentSelector::BelowLayer(RenderLayer::Foreground);
        let z_selector = ContentSelector::ZBelow(RenderLayer::Foreground.z_threshold());

        assert_eq!(layer_selector.z_threshold(), z_selector.z_threshold());
    }

    #[test]
    fn test_render_plan_empty() {
        let plan = RenderPlan::new();
        assert!(plan.is_empty());
        assert_eq!(plan.len(), 0);
    }
}
