//! Render graph and pass management.
//!
//! The compositor orchestrates the rendering process:
//! - Building the render graph from the view hierarchy
//! - Managing render passes (scene, blur, composite)
//! - Handling offscreen render targets
//! - Text rendering on top of effects
//! - Automatic HiDPI scaling from logical to physical coordinates
//!
//! # HiDPI Support
//!
//! The compositor supports HiDPI/Retina displays transparently. Set the scale
//! factor once via [`Compositor::set_scale_factor`], and all rendering methods
//! will automatically scale coordinates from logical to physical pixels.
//!
//! ## Important: Both Compositor and TextRenderer Need Scale Factor
//!
//! If you're rendering text, you must set the scale factor on **both** the
//! compositor and the text renderer to ensure consistent scaling:
//!
//! ```ignore
//! // Setup (once, when creating renderers)
//! let scale = window.scale_factor() as f32;
//!
//! // IMPORTANT: Set scale factor on BOTH compositor and text renderer
//! compositor.set_scale_factor(scale);
//! text_renderer.set_scale_factor(scale);
//!
//! // In render loop - work entirely in logical coordinates
//! let (w, h) = compositor.logical_size();
//! let quad = QuadInstance::new()
//!     .at(24.0, 24.0)           // logical pixels
//!     .size(w - 48.0, 100.0);   // logical pixels
//! compositor.render(...)?;  // returns Result, scaling handled automatically
//! ```
//!
//! If you forget to set the scale factor on the text renderer, text will
//! appear at the wrong size on HiDPI displays.

mod backdrop;
mod builder;
mod compositor;
mod config;
mod error;
mod feedback;
mod occlusion;
mod overlay;
mod region_blur_pool;
mod render;
mod request;
mod resources;
mod state;
#[cfg(feature = "text")]
mod text_builder;

// Re-export all public types
pub use backdrop::{partition_quads, regions_from_quads, BackdropRegion, PartitionedQuads};
pub use builder::CompositorBuilder;
pub use compositor::Compositor;
pub use config::{
    AdaptiveVibrancyConfig, BackdropConfig, BlurAlgorithm, MaterialQuality, OverlayConfig,
    VibrancyBlendMode,
};
pub use feedback::{FeedbackConfig, WarpMode};
pub use error::CompositorError;
pub use occlusion::{OcclusionResult, OcclusionTracker, OpaqueRegion};
pub use overlay::OverlayCompositor;
pub use region_blur_pool::{ExpandedRect, RegionBlurPool, DEFAULT_MAX_REGIONS, MAX_REGIONS_LIMIT};
pub use request::{
    AutoBackdropRequest, BackdropRequest, InstanceBackdropRequest, InstanceRenderRequest,
    RenderRequest,
};
#[cfg(feature = "text")]
pub use text_builder::TextBuilder;
