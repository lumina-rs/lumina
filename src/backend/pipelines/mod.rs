//! Render pipeline definitions.
//!
//! Each pipeline handles a specific rendering task:
//! - `sdf`: Signed Distance Field rendering for shapes
//! - `blur`: Gaussian blur for glass effects
//! - `text`: Text rendering with texture atlas

mod sdf;

pub use sdf::{SdfPipeline, Uniforms};
