//! Render pipeline definitions.
//!
//! Each pipeline handles a specific rendering task:
//! - `sdf`: Signed Distance Field rendering for shapes
//! - `blur`: Gaussian blur for backdrop blur effects
//! - `blit`: Full-screen texture copy/composite
//! - `text`: Text rendering with texture atlas
//! - `styled_text`: Text rendering with outlines and shadows

mod blur;
mod blit;
mod sdf;
mod text;

pub use blur::{BlurPipeline, BlurUniforms};
pub use blit::BlitPipeline;
pub use sdf::{SdfPipeline, Uniforms};
pub use text::{StyledTextPipeline, TextPipeline, TextUniforms};
