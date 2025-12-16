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

mod blur;
mod blit;
mod dual_filter;
mod kawase;
mod material;
mod sdf;
mod text;
mod vibrant_text;

#[cfg(feature = "text-sdf")]
mod sdf_text;

pub use blur::{BlurPassParams, BlurPipeline, BlurUniforms};
pub use blit::{BlitCopyParams, BlitPipeline, BlitUniforms};
pub use dual_filter::{DualFilterBlurParams, DualFilterPipeline, DualFilterUniforms};
pub use kawase::{KawaseBlurParams, KawasePipeline, KawaseUniforms};
pub use material::{MaterialCompositeParams, MaterialPipeline, MaterialUniforms};
pub use sdf::{SdfPipeline, Uniforms};
pub use text::{StyledTextPipeline, TextPipeline, TextUniforms};
pub use vibrant_text::{VibrantTextPipeline, VibrantTextUniforms};

#[cfg(feature = "text-sdf")]
pub use sdf_text::{SdfTextPipeline, SdfTextUniforms};
