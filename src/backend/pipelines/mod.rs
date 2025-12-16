//! Render pipeline definitions.
//!
//! Each pipeline handles a specific rendering task:
//! - `sdf`: Signed Distance Field rendering for shapes
//! - `blur`: Gaussian blur for backdrop blur effects
//! - `blit`: Full-screen texture copy/composite
//! - `text`: Text rendering with texture atlas
//! - `styled_text`: Text rendering with outlines and shadows
//! - `sdf_text`: Resolution-independent SDF text rendering (feature: `text-sdf`)

mod blur;
mod blit;
mod sdf;
mod text;

#[cfg(feature = "text-sdf")]
mod sdf_text;

pub use blur::{BlurPassParams, BlurPipeline, BlurUniforms};
pub use blit::{BlitCopyParams, BlitPipeline};
pub use sdf::{SdfPipeline, Uniforms};
pub use text::{StyledTextPipeline, TextPipeline, TextUniforms};

#[cfg(feature = "text-sdf")]
pub use sdf_text::{SdfTextPipeline, SdfTextUniforms};
