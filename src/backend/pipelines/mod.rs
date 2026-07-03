//! Render pipeline definitions.
//!
//! Each pipeline handles a specific rendering task:
//! - `sdf`: Signed Distance Field rendering for shapes
//! - `blur`: Gaussian blur for backdrop blur effects
//! - `kawase`: Kawase blur for fast, high-quality backdrop blur (~7× faster)
//! - `dual_filter`: DualFilter blur for ultra-fast large-radius blur (~14× faster)
//! - `blit`: Full-screen texture copy/composite
//! - `material`: Material composite with vibrancy, brightness, noise
//! - `text`: Text rendering with texture atlas
//! - `styled_text`: Text rendering with outlines and shadows
//! - `vibrant_text`: Backdrop-aware text rendering
//! - `sdf_text`: Resolution-independent SDF text rendering (feature: `text-sdf`)
//!
//! # Pipeline Pre-warming
//!
//! Use [`PipelineSet`] to specify which pipelines to compile during initialization:
//!
//! ```ignore
//! use lumina::{Compositor, PipelineSet};
//!
//! // Default: STANDARD preset (Sdf, Text, Kawase, Blit)
//! let compositor = Compositor::new(&device, &queue, w, h, format, scale)?;
//!
//! // Custom: Use builder for advanced control
//! let compositor = Compositor::builder()
//!     .prewarm(PipelineSet::RICH)
//!     .build(&device, &queue, format)?;
//! ```

mod blit;
mod blur;
mod color_matrix;
mod drop_shadow;
mod dual_filter;
mod feedback;
mod kawase;
mod material;
mod region_index;
mod registry;
mod sdf;
mod text;
mod vibrant_text;

#[cfg(feature = "hdr")]
mod tonemap;

#[cfg(feature = "text-sdf")]
mod sdf_text;

pub use blit::{
    BlitCopyParams, BlitPipeline, BlitPositionedParams, BlitUniforms, MaskedBlitParams,
    MaskedBlitPipeline, PremultCompositeParams, PremultCompositePipeline,
};
pub use blur::{BlurPassParams, BlurPipeline, BlurStencilPipeline, BlurUniforms};
pub use color_matrix::{ColorMatrixParams, ColorMatrixPipeline, ColorMatrixUniforms};
pub use drop_shadow::{DropShadowParams, DropShadowPipeline, DropShadowUniforms};
pub use dual_filter::{DualFilterPipeline, DualFilterStencilPipeline, DualFilterUniforms};
pub use feedback::{FeedbackPassParams, FeedbackPipeline, FeedbackUniforms};
pub use kawase::{KawaseBlurParams, KawasePipeline, KawaseStencilPipeline, KawaseUniforms};
pub use material::{
    AdaptiveUniforms, MaterialCompositeParams, MaterialPipeline, MaterialUniforms,
    StencilCompositeParams, TemporalCompositeParams,
};
pub use region_index::{
    RegionCapacityError, RegionIndex, RegionIndexAllocator, StaleRegionIndexError,
};
pub use registry::{Pipeline, PipelineSet, PipelineSetBuilder};
pub use sdf::{
    SdfFrameUniforms, SdfMaskWritePipeline, SdfPipeline, SdfStencilPipeline, StencilCompare,
    StencilMode, Uniforms,
};
pub use text::{StyledTextPipeline, TextPipeline, TextUniforms};
pub use vibrant_text::{VibrantTextPipeline, VibrantTextUniforms};

#[cfg(feature = "hdr")]
pub use tonemap::{TonemapParams, TonemapPipeline, TonemapUniforms};

#[cfg(feature = "text-sdf")]
pub use sdf_text::{SdfTextPipeline, SdfTextUniforms};
