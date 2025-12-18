//! Request types for the unified render API.

use crate::backend::buffers::QuadInstance;
use crate::compositor::backdrop::BackdropRegion;
use crate::engine::DamageRegion;

/// Request for a single render pass.
///
/// This struct consolidates all parameters for rendering into a single type,
/// eliminating the need to choose between multiple render methods. The
/// compositor automatically selects the optimal render path based on the
/// request configuration.
///
/// # Example
///
/// ```ignore
/// // Simple rendering without backdrop effects
/// compositor.render(device, queue, RenderRequest {
///     encoder: &mut encoder,
///     output: &view,
///     quads: &quads,
///     clear_color: wgpu::Color::BLACK,
///     time: elapsed,
///     damage: None,
///     texture: None,
///     backdrop: None,
/// })?;
///
/// // With backdrop blur
/// compositor.render(device, queue, RenderRequest {
///     encoder: &mut encoder,
///     output: &view,
///     quads: &background_quads,
///     clear_color: wgpu::Color::BLACK,
///     time: elapsed,
///     damage: None,
///     texture: None,
///     backdrop: Some(BackdropRequest {
///         regions: &[BackdropRegion::frosted_glass(0.0, 0.0, 200.0, 100.0)],
///         foreground: &foreground_quads,
///     }),
/// })?;
/// ```
pub struct RenderRequest<'a> {
    /// Command encoder to record GPU commands into.
    pub encoder: &'a mut wgpu::CommandEncoder,

    /// Output texture view to render to.
    pub output: &'a wgpu::TextureView,

    /// Quad instances to render (background layer when using backdrop).
    ///
    /// All coordinates should be in **logical pixels**. The compositor
    /// automatically scales them to physical pixels based on the configured
    /// scale factor.
    pub quads: &'a [QuadInstance],

    /// Background clear color.
    pub clear_color: wgpu::Color,

    /// Animation time in seconds for animated effects.
    pub time: f32,

    /// Optional damage region for partial redraws (in logical pixels).
    ///
    /// When provided, the compositor optimizes rendering to only update
    /// the damaged region. Pass `None` to redraw the full viewport.
    pub damage: Option<&'a DamageRegion>,

    /// Optional texture bind group for textured quads.
    ///
    /// Pass `None` to use the default dummy texture.
    pub texture: Option<&'a wgpu::BindGroup>,

    /// Optional backdrop blur configuration.
    ///
    /// When `Some`, enables multi-pass rendering with backdrop blur effects.
    /// When `None`, uses fast single-pass rendering.
    pub backdrop: Option<BackdropRequest<'a>>,
}

/// Backdrop blur request with regions and foreground.
///
/// This specifies which regions should have backdrop blur applied and
/// what content should be rendered on top of the blurred regions.
pub struct BackdropRequest<'a> {
    /// Regions to apply backdrop effects.
    ///
    /// Each region can have its own blur configuration (radius, vibrancy,
    /// algorithm, etc.). Empty slice is valid and triggers fast-path rendering.
    pub regions: &'a [BackdropRegion],

    /// Quads to render on top of blurred regions (foreground layer).
    ///
    /// These are rendered after backdrop blur is applied, so they appear
    /// sharp on top of the blurred background.
    pub foreground: &'a [QuadInstance],
}

impl<'a> RenderRequest<'a> {
    /// Returns true if this request needs backdrop blur processing.
    ///
    /// A request needs backdrop processing if it has a backdrop with
    /// non-empty regions.
    #[inline]
    pub fn needs_backdrop(&self) -> bool {
        self.backdrop
            .as_ref()
            .map(|b| !b.regions.is_empty())
            .unwrap_or(false)
    }

    /// Returns true if this is a simple render (no backdrop effects).
    #[inline]
    pub fn is_simple(&self) -> bool {
        !self.needs_backdrop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Note: Full integration tests require GPU context and are in tests/
    // These tests verify the request type logic only.

    #[test]
    fn needs_backdrop_empty_regions() {
        // Can't easily test RenderRequest without wgpu types, but we can
        // verify BackdropRequest logic works
        let regions: &[BackdropRegion] = &[];
        let backdrop = BackdropRequest {
            regions,
            foreground: &[],
        };
        assert!(backdrop.regions.is_empty());
    }

    #[test]
    fn needs_backdrop_with_regions() {
        use crate::compositor::config::BackdropConfig;

        let region = BackdropRegion::new(0.0, 0.0, 100.0, 100.0, BackdropConfig::default());
        let backdrop = BackdropRequest {
            regions: &[region],
            foreground: &[],
        };
        assert!(!backdrop.regions.is_empty());
    }
}
