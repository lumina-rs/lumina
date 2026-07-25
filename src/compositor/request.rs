//! Request types for the unified render API.

use crate::api::Quad;
use crate::backend::buffers::QuadInstance;
use crate::backend::cursors::CursorPosition;
use crate::backend::textures::TextureManager;
use crate::compositor::backdrop::BackdropRegion;
use crate::engine::DamageRegion;

/// Data for compositing a pre-rendered ViewTree texture.
///
/// This is used internally by the Frame API when a ViewTree has an active
/// `RenderTransform` (scale, opacity) that requires render-to-texture.
#[derive(Debug, Clone, Copy)]
pub struct RttComposite {
    /// Index into the ViewTreeTargetPool's active targets.
    pub target_index: usize,
    /// Destination rectangle [x, y, width, height] in logical pixels.
    pub dest_rect: [f32; 4],
    /// Opacity (0.0 to 1.0) from the RenderTransform.
    pub opacity: f32,
    /// Corner radii for rounded clipping [top_left, top_right, bottom_right, bottom_left].
    pub corner_radii: [f32; 4],
    /// Z-index for batch ordering (typically the ViewTree's base z-index).
    pub z_index: f32,
    /// Content size [width, height] in logical pixels.
    /// Used to calculate source UV rect since the texture may be larger (power-of-2).
    pub content_size: [f32; 2],
}

/// A flattened fading subtree rendered to a pooled texture, blitted into the
/// clipped frame with its group opacity.
///
/// Produced from a [`FadeLayer`](crate::layout::FadeLayer) by
/// [`Compositor::prepare_fade_composites`](crate::compositor::Compositor::prepare_fade_composites)
/// and consumed by `render_clipped_quads`, which blits main-tree layers after
/// the main text phase and each overlay's layers after that overlay's phase —
/// so a fading toast covers the content (and text) beneath it, and later
/// overlays still draw on top.
#[derive(Debug, Clone, Copy)]
pub struct FadeComposite {
    /// Index into the ViewTreeTargetPool's active targets.
    pub target_index: usize,
    /// Destination rectangle [x, y, width, height] in logical pixels.
    pub dest_rect: [f32; 4],
    /// Group opacity applied by the blit (0.0 to 1.0).
    pub opacity: f32,
    /// Content size [width, height] in logical pixels (the texture may be
    /// power-of-2 larger; this sizes the source UV rect).
    pub content_size: [f32; 2],
    /// Compositing depth from the [`FadeLayer`](crate::layout::FadeLayer),
    /// ordering overlapping fading siblings within their phase slot.
    pub z: f32,
    /// Which overlay's phase this layer composites after (`None` = main tree).
    pub overlay_index: Option<usize>,
}

/// One screen of an in-flight transition, to be rendered into a target of its
/// own and composited from it.
///
/// Unlike [`FadeComposite`] this carries no `target_index`: the caller has the
/// screen's clipped groups but not the machinery to render them at full
/// fidelity (backdrop strata, stencil clips, alpha masks, text bands), so the
/// compositor acquires the target and renders into it. This describes only
/// where the finished image goes.
///
/// Rendering a screen alone is what makes it an isolated layer: a backdrop-blur
/// surface inside it samples the screen's own content rather than whatever the
/// screen happens to be sliding over, and [`opacity`](Self::opacity) fades the
/// finished image instead of each primitive in it.
#[derive(Debug, Clone, Copy)]
pub struct ScreenComposite {
    /// Which screen this is — back = 0, front = 1, matching
    /// [`ClippedQuadGroup::screen_layer`](crate::layout::ClippedQuadGroup::screen_layer).
    pub layer: u8,
    /// Identifies the content in [`bounds`](Self::bounds) — the owning
    /// transition's [`id`] and [`content_generation`]. The compositor renders a
    /// screen once and reuses the texture while this holds, so it must change
    /// whenever the screen's pixels would.
    ///
    /// Deliberately says nothing about progress: an interactive transition
    /// scrubs backwards and can settle back at 0, and none of that changes what
    /// a screen looks like — only where it sits, which is
    /// [`dest_rect`](Self::dest_rect)'s job.
    ///
    /// [`id`]: crate::layout::ScreenTransition::id
    /// [`content_generation`]: crate::layout::ScreenTransition::content_generation
    pub content_key: (u64, u64),
    /// Whether this screen's image may be reused across frames.
    ///
    /// False for a screen carrying a continuous animation, which advances with
    /// the clock and would visibly freeze. Such a screen still renders into a
    /// target of its own — isolation is how a screen composites, not an
    /// optimization, and the two screens must not composite by different rules
    /// — it simply re-renders into it every frame.
    pub cacheable: bool,
    /// The screen's laid-out extent in logical pixels `[x, y, w, h]` — what its
    /// target covers, and the space its untransformed content is in.
    pub bounds: [f32; 4],
    /// Where the finished screen lands this frame, in logical pixels. The
    /// transform's scale shows up as this rect differing in size from
    /// [`bounds`](Self::bounds).
    pub dest_rect: [f32; 4],
    /// Group opacity applied by the composite blit (0.0 to 1.0).
    pub opacity: f32,
}

/// Request for automatic backdrop extraction from materials.
///
/// This is a simplified render request that lets the compositor automatically
/// extract backdrop regions from quads with backdrop materials. Use this when
/// you want the compositor to handle backdrop/foreground separation automatically.
///
/// # Example
///
/// ```ignore
/// compositor.render_with_auto_backdrop(&device, &queue, AutoBackdropRequest {
///     encoder: &mut encoder,
///     output: &view,
///     quads: &all_quads, // mixed backdrop and non-backdrop materials
///     clear_color: wgpu::Color::BLACK,
///     time: elapsed,
///     texture: None,
/// })?;
/// ```
///
/// # See Also
///
/// - [`RenderRequest`] for manual control over backdrop regions and layering
pub struct AutoBackdropRequest<'a> {
    /// Command encoder to record GPU commands into.
    pub encoder: &'a mut wgpu::CommandEncoder,

    /// Output texture view to render to.
    pub output: &'a wgpu::TextureView,

    /// All quads to render.
    ///
    /// The compositor will automatically partition these into:
    /// - Background: quads without backdrop materials
    /// - Foreground: quads with backdrop materials (rendered on top of blur)
    ///
    /// Backdrop regions are extracted from quads with `backdrop_blur` enabled
    /// in their materials, using the quad's bounds and the material's blur settings.
    ///
    /// Quads are automatically converted to GPU instances with material registration.
    pub quads: &'a [Quad],

    /// Background clear color.
    pub clear_color: wgpu::Color,

    /// Animation time in seconds for animated effects.
    pub time: f32,

    /// Optional texture bind group for textured quads (legacy single-texture path).
    pub texture: Option<&'a wgpu::BindGroup>,

    /// Optional texture manager for per-quad texture binding.
    ///
    /// When provided, the compositor resolves texture bind groups per-quad by
    /// looking up each instance's material `texture_id` in this manager. This
    /// enables different quads to use different textures in the same draw.
    ///
    /// Pass `None` if no quads use textures (the common case), which avoids
    /// the overhead of texture batching.
    pub textures: Option<&'a TextureManager>,

    /// Optional cursor position for cursor-relative lighting effects.
    ///
    /// Materials with `dynamic_lighting(LightingMode::Cursor, strength)` will
    /// shift their specular highlights based on this position.
    pub cursor: Option<&'a CursorPosition>,

    /// Optional pre-rendered ViewTree textures to composite.
    ///
    /// These are rendered by the Frame API when ViewTrees have active
    /// `RenderTransform`s (scale, opacity). They are composited at their
    /// z-index positions, interleaved with quads and text.
    pub rtt_composites: Option<&'a [RttComposite]>,

    /// Optional foreign textures to composite at their z-positions.
    ///
    /// Foreign textures are interleaved with quads and text by z-index,
    /// so shell chrome (toolbars, status bars) with higher z-indices
    /// renders on top of foreign content.
    pub foreign_composites: Option<&'a [crate::api::ForeignComposite]>,
}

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

    /// Quads to render (background layer when using backdrop).
    ///
    /// All coordinates should be in **logical pixels**. The compositor
    /// automatically scales them to physical pixels based on the configured
    /// scale factor.
    ///
    /// The compositor automatically converts Quads to GPU instances and
    /// registers any materials (shadows, borders, gradients, etc.) with
    /// the internal material cache. No manual material management needed.
    pub quads: &'a [Quad],

    /// Background clear color.
    pub clear_color: wgpu::Color,

    /// Animation time in seconds for animated effects.
    pub time: f32,

    /// Optional damage region for partial redraws (in logical pixels).
    ///
    /// When provided, the compositor optimizes rendering to only update
    /// the damaged region. Pass `None` to redraw the full viewport.
    pub damage: Option<&'a DamageRegion>,

    /// Optional texture bind group for textured quads (legacy single-texture path).
    ///
    /// Pass `None` to use the default dummy texture.
    pub texture: Option<&'a wgpu::BindGroup>,

    /// Optional texture manager for per-quad texture binding.
    ///
    /// When provided, the compositor resolves texture bind groups per-quad by
    /// looking up each instance's material `texture_id`. Pass `None` when no
    /// quads use textures.
    pub textures: Option<&'a TextureManager>,

    /// Optional backdrop blur configuration.
    ///
    /// When `Some`, enables multi-pass rendering with backdrop blur effects.
    /// When `None`, uses fast single-pass rendering.
    pub backdrop: Option<BackdropRequest<'a>>,

    /// Optional cursor position for late-latching.
    ///
    /// Pass the cursor position for low-latency cursor-relative effects
    /// (hover highlights, ripples, etc.). The cursor position is sent to
    /// the GPU via frame uniforms, enabling minimal latency between input
    /// sampling and display.
    ///
    /// Pass `None` for cursor at origin with pressure 1.0.
    pub cursor: Option<&'a CursorPosition>,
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
    pub foreground: &'a [Quad],
}

impl<'a> RenderRequest<'a> {
    /// Creates a request from the required fields, with every optional
    /// (`damage`, `texture`, `textures`, `backdrop`, `cursor`) defaulting to
    /// `None`. `RenderRequest` can't derive `Default` — `encoder` and `output`
    /// are references with no default — so this is the equivalent base.
    ///
    /// To set an optional, use struct-update from here:
    ///
    /// ```ignore
    /// RenderRequest {
    ///     cursor: Some(&cursor),
    ///     ..RenderRequest::new(&mut encoder, &view, &quads, clear_color, time)
    /// }
    /// ```
    pub fn new(
        encoder: &'a mut wgpu::CommandEncoder,
        output: &'a wgpu::TextureView,
        quads: &'a [Quad],
        clear_color: wgpu::Color,
        time: f32,
    ) -> Self {
        Self {
            encoder,
            output,
            quads,
            clear_color,
            time,
            damage: None,
            texture: None,
            textures: None,
            backdrop: None,
            cursor: None,
        }
    }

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

/// Request for rendering pre-converted QuadInstances directly.
///
/// This is an advanced API for performance-critical code paths that work with
/// `QuadInstance` directly, such as the engine interpolation module. Most users
/// should use [`RenderRequest`] with `&[Quad]` instead.
///
/// # When to Use
///
/// Use `InstanceRenderRequest` when:
/// - You're integrating with the engine's interpolation system (240Hz physics)
/// - You've pre-converted quads and want to avoid redundant conversions
/// - You need zero-allocation rendering in a hot loop
///
/// # Example
///
/// ```ignore
/// // With engine interpolation
/// let instances = interpolated_state.render(alpha);
/// compositor.render_instances(&device, &queue, InstanceRenderRequest {
///     encoder: &mut encoder,
///     output: &view,
///     instances,
///     clear_color: wgpu::Color::BLACK,
///     time: elapsed,
///     damage: None,
///     texture: None,
///     backdrop: None,
/// })?;
/// ```
pub struct InstanceRenderRequest<'a> {
    /// Command encoder to record GPU commands into.
    pub encoder: &'a mut wgpu::CommandEncoder,

    /// Output texture view to render to.
    pub output: &'a wgpu::TextureView,

    /// Pre-converted quad instances to render.
    ///
    /// These are rendered directly without conversion. Material IDs must
    /// already be set correctly (typically 0 for simple colors, or registered
    /// with the compositor for effects).
    pub instances: &'a [QuadInstance],

    /// Background clear color.
    pub clear_color: wgpu::Color,

    /// Animation time in seconds for animated effects.
    pub time: f32,

    /// Optional damage region for partial redraws.
    pub damage: Option<&'a DamageRegion>,

    /// Optional texture bind group for textured quads (legacy single-texture path).
    pub texture: Option<&'a wgpu::BindGroup>,

    /// Optional texture manager for per-quad texture binding.
    pub textures: Option<&'a TextureManager>,

    /// Optional backdrop blur configuration with pre-converted foreground.
    pub backdrop: Option<InstanceBackdropRequest<'a>>,
}

/// Backdrop request with pre-converted QuadInstances.
///
/// This is the instance-based version of [`BackdropRequest`] for use with
/// [`InstanceRenderRequest`].
pub struct InstanceBackdropRequest<'a> {
    /// Regions to apply backdrop effects.
    pub regions: &'a [BackdropRegion],

    /// Pre-converted foreground instances to render on top of blurred regions.
    pub foreground: &'a [QuadInstance],
}

impl<'a> InstanceRenderRequest<'a> {
    /// Returns true if this request needs backdrop blur processing.
    #[inline]
    pub fn needs_backdrop(&self) -> bool {
        self.backdrop
            .as_ref()
            .map(|b| !b.regions.is_empty())
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::config::BackdropConfig;

    // Note: Full integration tests require GPU context and are in tests/
    // These tests verify the request type logic only.

    #[test]
    fn backdrop_request_empty_regions() {
        let regions: &[BackdropRegion] = &[];
        let backdrop = BackdropRequest {
            regions,
            foreground: &[],
        };
        assert!(backdrop.regions.is_empty());
    }

    #[test]
    fn backdrop_request_with_regions() {
        let region = BackdropRegion::new(0.0, 0.0, 100.0, 100.0, BackdropConfig::default());
        let backdrop = BackdropRequest {
            regions: &[region],
            foreground: &[],
        };
        assert!(!backdrop.regions.is_empty());
        assert_eq!(backdrop.regions.len(), 1);
    }

    #[test]
    fn backdrop_request_multiple_regions() {
        let regions = [
            BackdropRegion::frosted_glass(0.0, 0.0, 100.0, 100.0),
            BackdropRegion::vibrant_dark(200.0, 0.0, 100.0, 100.0),
            BackdropRegion::default_at(400.0, 0.0, 100.0, 100.0),
        ];
        let backdrop = BackdropRequest {
            regions: &regions,
            foreground: &[],
        };
        assert_eq!(backdrop.regions.len(), 3);
    }

    #[test]
    fn backdrop_request_with_foreground() {
        let quads = [
            Quad::new().at(10.0, 10.0).size(50.0, 50.0),
            Quad::new().at(100.0, 100.0).size(30.0, 30.0),
        ];
        let backdrop = BackdropRequest {
            regions: &[],
            foreground: &quads,
        };
        assert_eq!(backdrop.foreground.len(), 2);
    }

    #[test]
    fn backdrop_request_empty_foreground() {
        let region = BackdropRegion::frosted_glass(0.0, 0.0, 100.0, 100.0);
        let backdrop = BackdropRequest {
            regions: &[region],
            foreground: &[],
        };
        assert!(backdrop.foreground.is_empty());
    }

    #[test]
    fn backdrop_request_regions_with_different_configs() {
        use crate::compositor::config::BlurAlgorithm;

        let config1 = BackdropConfig {
            blur_radius: 10.0,
            algorithm: BlurAlgorithm::Gaussian,
            ..Default::default()
        };

        let config2 = BackdropConfig {
            blur_radius: 30.0,
            algorithm: BlurAlgorithm::Kawase,
            ..Default::default()
        };

        let regions = [
            BackdropRegion::new(0.0, 0.0, 100.0, 100.0, config1),
            BackdropRegion::new(200.0, 0.0, 100.0, 100.0, config2),
        ];

        let backdrop = BackdropRequest {
            regions: &regions,
            foreground: &[],
        };

        assert!((backdrop.regions[0].config.blur_radius - 10.0).abs() < 0.001);
        assert!((backdrop.regions[1].config.blur_radius - 30.0).abs() < 0.001);
    }

    // Tests for RenderRequest path selection logic
    // These use a helper to simulate the is_simple/needs_backdrop logic
    // without needing actual wgpu types

    /// Helper function that mimics RenderRequest::needs_backdrop logic
    fn simulated_needs_backdrop(backdrop: Option<&BackdropRequest>) -> bool {
        backdrop.map(|b| !b.regions.is_empty()).unwrap_or(false)
    }

    /// Helper function that mimics RenderRequest::is_simple logic
    fn simulated_is_simple(backdrop: Option<&BackdropRequest>) -> bool {
        !simulated_needs_backdrop(backdrop)
    }

    #[test]
    fn is_simple_no_backdrop() {
        assert!(simulated_is_simple(None));
    }

    #[test]
    fn is_simple_empty_regions() {
        let backdrop = BackdropRequest {
            regions: &[],
            foreground: &[],
        };
        assert!(simulated_is_simple(Some(&backdrop)));
    }

    #[test]
    fn is_simple_with_foreground_but_no_regions() {
        let quads = [Quad::new().at(0.0, 0.0).size(100.0, 100.0)];
        let backdrop = BackdropRequest {
            regions: &[],
            foreground: &quads,
        };
        // Still simple because regions are empty (foreground doesn't trigger backdrop path)
        assert!(simulated_is_simple(Some(&backdrop)));
    }

    #[test]
    fn needs_backdrop_with_regions() {
        let region = BackdropRegion::frosted_glass(0.0, 0.0, 100.0, 100.0);
        let backdrop = BackdropRequest {
            regions: &[region],
            foreground: &[],
        };
        assert!(!simulated_is_simple(Some(&backdrop)));
        assert!(simulated_needs_backdrop(Some(&backdrop)));
    }

    #[test]
    fn needs_backdrop_multiple_regions() {
        let regions = [
            BackdropRegion::frosted_glass(0.0, 0.0, 100.0, 100.0),
            BackdropRegion::vibrant_dark(200.0, 200.0, 150.0, 150.0),
        ];
        let backdrop = BackdropRequest {
            regions: &regions,
            foreground: &[],
        };
        assert!(simulated_needs_backdrop(Some(&backdrop)));
    }

    // ==========================================================================
    // InstanceBackdropRequest Tests
    // ==========================================================================

    #[test]
    fn instance_backdrop_request_empty_regions() {
        let regions: &[BackdropRegion] = &[];
        let foreground: &[QuadInstance] = &[];
        let backdrop = InstanceBackdropRequest {
            regions,
            foreground,
        };
        assert!(backdrop.regions.is_empty());
        assert!(backdrop.foreground.is_empty());
    }

    #[test]
    fn instance_backdrop_request_with_regions() {
        let region = BackdropRegion::frosted_glass(0.0, 0.0, 100.0, 100.0);
        let foreground: &[QuadInstance] = &[];
        let backdrop = InstanceBackdropRequest {
            regions: &[region],
            foreground,
        };
        assert!(!backdrop.regions.is_empty());
        assert_eq!(backdrop.regions.len(), 1);
    }

    #[test]
    fn instance_backdrop_request_with_foreground() {
        let instances = [QuadInstance::default(), QuadInstance::default()];
        let backdrop = InstanceBackdropRequest {
            regions: &[],
            foreground: &instances,
        };
        assert_eq!(backdrop.foreground.len(), 2);
    }

    #[test]
    fn instance_backdrop_request_with_regions_and_foreground() {
        let region = BackdropRegion::frosted_glass(50.0, 50.0, 200.0, 150.0);
        let instances = [QuadInstance::default()];
        let backdrop = InstanceBackdropRequest {
            regions: &[region],
            foreground: &instances,
        };
        assert_eq!(backdrop.regions.len(), 1);
        assert_eq!(backdrop.foreground.len(), 1);
    }

    // ==========================================================================
    // InstanceRenderRequest needs_backdrop Tests
    // ==========================================================================

    /// Helper function that mimics InstanceRenderRequest::needs_backdrop logic
    fn simulated_instance_needs_backdrop(backdrop: Option<&InstanceBackdropRequest>) -> bool {
        backdrop.map(|b| !b.regions.is_empty()).unwrap_or(false)
    }

    #[test]
    fn instance_render_request_no_backdrop() {
        assert!(!simulated_instance_needs_backdrop(None));
    }

    #[test]
    fn instance_render_request_empty_regions() {
        let foreground: &[QuadInstance] = &[];
        let backdrop = InstanceBackdropRequest {
            regions: &[],
            foreground,
        };
        assert!(!simulated_instance_needs_backdrop(Some(&backdrop)));
    }

    #[test]
    fn instance_render_request_with_foreground_but_no_regions() {
        let instances = [QuadInstance::default()];
        let backdrop = InstanceBackdropRequest {
            regions: &[],
            foreground: &instances,
        };
        // Still simple because regions are empty (foreground doesn't trigger backdrop path)
        assert!(!simulated_instance_needs_backdrop(Some(&backdrop)));
    }

    #[test]
    fn instance_render_request_needs_backdrop_with_regions() {
        let region = BackdropRegion::frosted_glass(0.0, 0.0, 100.0, 100.0);
        let foreground: &[QuadInstance] = &[];
        let backdrop = InstanceBackdropRequest {
            regions: &[region],
            foreground,
        };
        assert!(simulated_instance_needs_backdrop(Some(&backdrop)));
    }

    #[test]
    fn instance_render_request_needs_backdrop_multiple_regions() {
        let regions = [
            BackdropRegion::frosted_glass(0.0, 0.0, 100.0, 100.0),
            BackdropRegion::vibrant_dark(200.0, 200.0, 150.0, 150.0),
        ];
        let foreground: &[QuadInstance] = &[];
        let backdrop = InstanceBackdropRequest {
            regions: &regions,
            foreground,
        };
        assert!(simulated_instance_needs_backdrop(Some(&backdrop)));
    }
}
