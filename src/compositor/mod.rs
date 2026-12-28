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
pub(crate) mod blend_draw;
mod builder;
mod clip_planning;
mod clipped;
#[allow(clippy::module_inception)]
mod compositor;
mod config;
pub(crate) mod content_layer;
pub(crate) mod damage;
#[cfg(feature = "debug-overlay")]
mod debug_overlay;
mod diagnostics;
mod error;
mod feedback;
mod fidelity;
mod frame_capture;
pub(crate) mod gpu_timestamps;
mod layer_filter_cache;
mod layer_overlay;
mod occlusion;
mod overlay;
pub mod profiler;
mod region_blur_pool;
mod render;
mod request;
mod resources;
mod rtt;
pub(crate) mod screen_snapshot;
#[cfg(all(test, feature = "text", feature = "a11y", not(target_arch = "wasm32")))]
mod served_text_tests;
mod shared;
mod state;
#[cfg(feature = "text")]
mod text_builder;
pub(crate) mod texture_batching;
pub(crate) mod transformed_tree;
mod z_band;

// Re-export public types
pub use crate::api::text_content::VibrantTextConfig;
pub use crate::engine::DamageStats;
#[cfg(test)]
pub(crate) use backdrop::regions_from_quads;
#[doc(hidden)]
pub use backdrop::{BackdropRegion, ClipShape};
pub use builder::CompositorBuilder;
pub use compositor::{Compositor, RenderStats};
pub use config::{
    AdaptiveVibrancyConfig, BackdropConfig, BlurAlgorithm, MaterialQuality, OverlayConfig,
    VibrancyBlendMode,
};
#[cfg(feature = "debug-overlay")]
pub use debug_overlay::DebugOverlayMode;
pub use diagnostics::{QuadUploadSummary, TextUploadSummary};
pub use error::CompositorError;
pub use feedback::{FeedbackConfig, WarpMode};
pub use fidelity::{Degraded, Dropped, FidelityReport};
pub(crate) use fidelity::{DropPolicy, warn_on_start};
pub use frame_capture::{CapturePhase, FrameCapture, FrameCaptureCallback, FrameCaptureTracker};
#[cfg(feature = "gpu-profiler")]
pub use gpu_timestamps::{GpuFrameTiming, GpuPassTiming, GpuTimestamps, GpuTimestampsError};
pub(crate) use occlusion::OpaqueRegion;
#[doc(hidden)]
pub use overlay::OverlayCompositor;
pub use profiler::{
    CpuSpan, FrameProfile, FrameSnapshot, ProfileHistory, ProfileSummary, Profiler, RollingStat,
};
#[doc(hidden)]
pub use region_blur_pool::{DEFAULT_MAX_REGIONS, MAX_REGIONS_LIMIT};
pub(crate) use region_blur_pool::{RegionBlurPool, clamp_max_regions};
pub use request::RenderRequest;
pub(crate) use request::ScreenComposite;
#[doc(hidden)]
pub use request::{
    AutoBackdropRequest, BackdropRequest, InstanceBackdropRequest, InstanceRenderRequest,
};
pub use shared::{
    SharedFrameBatch, SharedGpuResources, SharedGpuResourcesBuilder, SharedGpuResourcesStats,
};
pub use state::DeltaUploadStats;
#[cfg(feature = "text")]
pub use state::TextHitCache;
#[cfg(feature = "text")]
pub use text_builder::TextBuilder;

/// Clamps a scissor rect to viewport bounds.
///
/// Returns `None` if the rect is fully outside the viewport (should skip draw).
/// Returns `Some((x, y, w, h))` with clamped values otherwise.
///
/// # Arguments
///
/// * `x, y` - Top-left corner in physical pixels
/// * `w, h` - Size in physical pixels
/// * `viewport_width, viewport_height` - Render target dimensions
#[inline]
pub(crate) fn clamp_scissor_rect(
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    viewport_width: u32,
    viewport_height: u32,
) -> Option<(u32, u32, u32, u32)> {
    // If origin is already outside viewport, rect is fully clipped
    if x >= viewport_width || y >= viewport_height {
        return None;
    }

    // Clamp size to remaining viewport space
    let clamped_w = w.min(viewport_width - x);
    let clamped_h = h.min(viewport_height - y);

    // If clamped to zero size, skip
    if clamped_w == 0 || clamped_h == 0 {
        return None;
    }

    Some((x, y, clamped_w, clamped_h))
}

/// The physical scissor `[x, y, w, h]` for a logical clip rect: exactly the
/// pixels whose centres lie inside `clip × scale`.
///
/// This is the rule the quad shader's clip test applies (a fragment at pixel
/// centre `c` survives when `edge ≤ c < edge + extent`), so a clip cuts the
/// same pixels whether its content is drawn directly or composited from a
/// layer. Per axis the first kept pixel is `ceil(edge − 0.5)` and the end is
/// `ceil(edge + extent − 0.5)`; both floor at zero, so a clip reaching past
/// the target's top-left keeps the pixels that exist. Clamp the result to the
/// viewport with [`clamp_scissor_rect`].
pub(crate) fn pixel_centre_scissor(clip: [f32; 4], scale: f32) -> [u32; 4] {
    pixel_centre_scissor_with_origin(clip, scale, [0.0, 0.0])
}

/// Like [`pixel_centre_scissor`], in the coordinate space of a render target
/// whose pixel `(0, 0)` sits at `origin` in window physical pixels.
///
/// Shifting into target space before clamping to zero preserves overscanned
/// scroll-target regions whose logical coordinates are negative in window space.
pub(crate) fn pixel_centre_scissor_with_origin(
    clip: [f32; 4],
    scale: f32,
    origin: [f32; 2],
) -> [u32; 4] {
    let span = |edge: f32, extent: f32, axis_origin: f32| {
        let first = (edge * scale - axis_origin - 0.5).ceil().max(0.0);
        let end = ((edge + extent) * scale - axis_origin - 0.5)
            .ceil()
            .max(first);
        (first as u32, (end - first) as u32)
    };
    let (x, w) = span(clip[0], clip[2], origin[0]);
    let (y, h) = span(clip[1], clip[3], origin[1]);
    [x, y, w, h]
}

/// Records text reaching the rasterization boundary in a build without the
/// `text` feature.
///
/// Scenes generate and route positioned text regardless of features — the
/// glyph pipeline is the only thing missing — so the text is skipped exactly
/// where it would have been rasterized. Silent vanishing text is a support
/// ticket; one debug line is an answer.
#[cfg(not(feature = "text"))]
pub(crate) fn note_dropped_text(count: usize) {
    if count == 0 {
        return;
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::debug!(
            count,
            "text items reached rendering but this build has no `text` feature; \
             they are skipped. Enable the `text` feature to rasterize glyphs, or \
             render pre-rasterized text as textured quads."
        );
    });
}

#[cfg(test)]
mod tests {
    use super::{clamp_scissor_rect, pixel_centre_scissor, pixel_centre_scissor_with_origin};

    #[test]
    fn pixel_centre_scissor_with_origin_shifts_into_target_space() {
        // Positive target origin (scroll container offset into window) at 2×.
        assert_eq!(
            pixel_centre_scissor_with_origin([110.0, 60.0, 80.0, 40.0], 2.0, [200.0, 100.0]),
            [20, 20, 160, 80]
        );
        // Negative target origin (overscanned scroll RTT above the window top).
        assert_eq!(
            pixel_centre_scissor_with_origin([0.0, -50.0, 100.0, 120.0], 2.0, [0.0, -200.0]),
            [0, 100, 200, 240]
        );
        // Clip starting before the target's own origin clamps to target 0.
        assert_eq!(
            pixel_centre_scissor_with_origin([95.0, 40.0, 20.0, 30.0], 2.0, [200.0, 100.0]),
            [0, 0, 30, 40]
        );
    }

    #[test]
    fn pixel_centre_scissor_keeps_pixels_whose_centres_are_inside() {
        // Integral edges keep exactly the covered pixels.
        assert_eq!(
            pixel_centre_scissor([10.0, 20.0, 30.0, 40.0], 1.0),
            [10, 20, 30, 40]
        );
        assert_eq!(
            pixel_centre_scissor([10.0, 20.0, 30.0, 40.0], 2.0),
            [20, 40, 60, 80]
        );
        // x = 0.3 covers pixel 0's centre (0.5); x = 0.7 does not.
        assert_eq!(
            pixel_centre_scissor([0.3, 0.0, 10.0, 1.0], 1.0),
            [0, 0, 10, 1]
        );
        assert_eq!(
            pixel_centre_scissor([0.7, 0.0, 10.0, 1.0], 1.0),
            [1, 0, 10, 1]
        );
        // End at 10.3 excludes pixel 10 (centre 10.5); at 10.7 includes it.
        assert_eq!(
            pixel_centre_scissor([0.0, 0.0, 10.3, 1.0], 1.0),
            [0, 0, 10, 1]
        );
        assert_eq!(
            pixel_centre_scissor([0.0, 0.0, 10.7, 1.0], 1.0),
            [0, 0, 11, 1]
        );
        // A clip starting left of the target keeps the pixels that exist; an
        // empty or inverted one keeps none.
        assert_eq!(
            pixel_centre_scissor([-5.0, 0.0, 10.0, 1.0], 1.0),
            [0, 0, 5, 1]
        );
        assert_eq!(
            pixel_centre_scissor([4.0, 0.0, 0.0, 1.0], 1.0),
            [4, 0, 0, 1]
        );
        assert_eq!(
            pixel_centre_scissor([-20.0, 0.0, 10.0, 1.0], 1.0),
            [0, 0, 0, 1]
        );
    }

    // Viewport: 1600x1200 for all tests (matches bug report)
    const VP_W: u32 = 1600;
    const VP_H: u32 = 1200;

    #[test]
    fn fully_inside_viewport() {
        // Normal case: rect fully inside viewport
        let result = clamp_scissor_rect(100, 100, 200, 150, VP_W, VP_H);
        assert_eq!(result, Some((100, 100, 200, 150)));
    }

    #[test]
    fn exactly_at_viewport_edge() {
        // Rect touching right edge exactly
        let result = clamp_scissor_rect(1400, 100, 200, 150, VP_W, VP_H);
        assert_eq!(result, Some((1400, 100, 200, 150)));

        // Rect touching bottom edge exactly
        let result = clamp_scissor_rect(100, 1050, 200, 150, VP_W, VP_H);
        assert_eq!(result, Some((100, 1050, 200, 150)));

        // Rect touching both edges exactly
        let result = clamp_scissor_rect(1400, 1050, 200, 150, VP_W, VP_H);
        assert_eq!(result, Some((1400, 1050, 200, 150)));
    }

    #[test]
    fn partially_overlapping_right() {
        // Rect extends 100px past right edge
        let result = clamp_scissor_rect(1500, 100, 200, 150, VP_W, VP_H);
        assert_eq!(result, Some((1500, 100, 100, 150))); // w clamped to 100
    }

    #[test]
    fn partially_overlapping_bottom() {
        // Rect extends 50px past bottom edge
        let result = clamp_scissor_rect(100, 1100, 200, 150, VP_W, VP_H);
        assert_eq!(result, Some((100, 1100, 200, 100))); // h clamped to 100
    }

    #[test]
    fn partially_overlapping_both() {
        // Rect extends past both right and bottom
        let result = clamp_scissor_rect(1500, 1100, 200, 150, VP_W, VP_H);
        assert_eq!(result, Some((1500, 1100, 100, 100))); // both clamped
    }

    #[test]
    fn fully_outside_right() {
        // Bug case: x >= viewport_width (from bug report: x=1736, viewport=1600)
        let result = clamp_scissor_rect(1736, 324, 0, 40, VP_W, VP_H);
        assert_eq!(result, None);
    }

    #[test]
    fn fully_outside_bottom() {
        // y >= viewport_height
        let result = clamp_scissor_rect(100, 1300, 200, 150, VP_W, VP_H);
        assert_eq!(result, None);
    }

    #[test]
    fn fully_outside_both() {
        // Both x and y outside
        let result = clamp_scissor_rect(1700, 1300, 200, 150, VP_W, VP_H);
        assert_eq!(result, None);
    }

    #[test]
    fn zero_width_input() {
        // Zero width should return None
        let result = clamp_scissor_rect(100, 100, 0, 150, VP_W, VP_H);
        assert_eq!(result, None);
    }

    #[test]
    fn zero_height_input() {
        // Zero height should return None
        let result = clamp_scissor_rect(100, 100, 200, 0, VP_W, VP_H);
        assert_eq!(result, None);
    }

    #[test]
    fn clamped_to_zero_width() {
        // x at exact edge, any width would overflow
        let result = clamp_scissor_rect(1600, 100, 200, 150, VP_W, VP_H);
        assert_eq!(result, None); // x >= viewport_width
    }

    #[test]
    fn clamped_to_zero_height() {
        // y at exact edge
        let result = clamp_scissor_rect(100, 1200, 200, 150, VP_W, VP_H);
        assert_eq!(result, None); // y >= viewport_height
    }

    #[test]
    fn full_viewport_rect() {
        // Rect covers entire viewport
        let result = clamp_scissor_rect(0, 0, VP_W, VP_H, VP_W, VP_H);
        assert_eq!(result, Some((0, 0, VP_W, VP_H)));
    }

    #[test]
    fn origin_at_zero() {
        // Origin at (0,0) with partial overlap
        let result = clamp_scissor_rect(0, 0, 2000, 1500, VP_W, VP_H);
        assert_eq!(result, Some((0, 0, VP_W, VP_H))); // Clamped to viewport
    }

    #[test]
    fn one_pixel_visible() {
        // Just barely visible: 1px inside viewport
        let result = clamp_scissor_rect(1599, 1199, 100, 100, VP_W, VP_H);
        assert_eq!(result, Some((1599, 1199, 1, 1))); // 1x1 visible
    }
}
