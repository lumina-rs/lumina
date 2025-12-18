//! GPU resources for the compositor.
//!
//! This module contains immutable GPU resources that can be borrowed
//! independently from mutable per-frame state. This separation enables
//! clean borrowing patterns in the unified render API.

use crate::backend::pipelines::{
    BlitPipeline, BlurPipeline, DualFilterPipeline, KawasePipeline, MaterialPipeline, Pipeline,
    SdfPipeline, StyledTextPipeline, TextPipeline, VibrantTextPipeline,
};
use crate::backend::render_targets::RenderTargetManager;
use crate::compositor::region_blur_pool::RegionBlurPool;

/// Immutable GPU resources owned by the compositor.
///
/// These resources are created during initialization and don't change during
/// rendering. By separating them from mutable state, we can borrow them
/// independently, avoiding borrow checker conflicts in the render path.
///
/// # Resource Lifecycle
///
/// - Created during `Compositor::initialize()` or `CompositorBuilder::build()`
/// - Used throughout the compositor's lifetime
/// - Dropped when the compositor is dropped
pub struct CompositorResources {
    /// SDF shape rendering pipeline (required)
    pub sdf_pipeline: SdfPipeline,

    /// Blit/composite pipeline (required)
    pub blit_pipeline: BlitPipeline,

    /// Render target manager for offscreen textures
    pub render_targets: RenderTargetManager,

    /// Instance buffer for quad uploads
    pub instance_buffer: wgpu::Buffer,

    /// Gaussian blur pipeline
    pub blur_pipeline: Option<BlurPipeline>,

    /// Kawase blur pipeline (faster alternative)
    pub kawase_pipeline: Option<KawasePipeline>,

    /// DualFilter blur pipeline (ultra-fast for large radii)
    pub dual_filter_pipeline: Option<DualFilterPipeline>,

    /// Material composite pipeline (vibrancy, brightness, noise)
    pub material_pipeline: Option<MaterialPipeline>,

    /// Text rendering pipeline
    pub text_pipeline: Option<TextPipeline>,

    /// Styled text pipeline (outlines and shadows)
    pub styled_text_pipeline: Option<StyledTextPipeline>,

    /// Vibrant text pipeline (backdrop-aware text)
    pub vibrant_text_pipeline: Option<VibrantTextPipeline>,

    /// Per-region blur target pool for artifact-free multi-region rendering
    pub region_blur_pool: Option<RegionBlurPool>,
}

impl CompositorResources {
    /// Checks if a specific pipeline is available.
    #[allow(dead_code)] // Useful for downstream API consumers
    pub fn has_pipeline(&self, pipeline: Pipeline) -> bool {
        match pipeline {
            Pipeline::Sdf => true, // Always present (required)
            Pipeline::Blit => true, // Always present (required)
            Pipeline::Blur => self.blur_pipeline.is_some(),
            Pipeline::Kawase => self.kawase_pipeline.is_some(),
            Pipeline::DualFilter => self.dual_filter_pipeline.is_some(),
            Pipeline::Material => self.material_pipeline.is_some(),
            Pipeline::Text => self.text_pipeline.is_some(),
            Pipeline::StyledText => self.styled_text_pipeline.is_some(),
            Pipeline::VibrantText => self.vibrant_text_pipeline.is_some(),
            #[cfg(feature = "text-sdf")]
            Pipeline::SdfText => false, // Not yet supported
        }
    }

    /// Returns true if any blur pipeline is available.
    pub fn has_any_blur_pipeline(&self) -> bool {
        self.blur_pipeline.is_some()
            || self.kawase_pipeline.is_some()
            || self.dual_filter_pipeline.is_some()
    }
}
