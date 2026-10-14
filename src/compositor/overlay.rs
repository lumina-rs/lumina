//! Overlay compositor for game engine integration.

use std::sync::Arc;

use crate::api::Color;
use crate::backend::allocate::{self, OverDeviceLimit};
use crate::backend::buffers::QuadInstance;
use crate::compositor::Compositor;
use crate::compositor::config::OverlayConfig;
use crate::compositor::error::CompositorError;

/// Overlay compositor for game engine integration.
///
/// This is a convenience wrapper around [`Compositor`] that manages an internal
/// render target texture, providing a simpler API for rendering UI as an
/// overlay texture that can be composited over a game scene.
///
/// # Example
///
/// ```ignore
/// use lumina::compositor::{OverlayCompositor, OverlayConfig};
/// use std::sync::Arc;
///
/// // Get device/queue from your game engine
/// let device: Arc<wgpu::Device> = game_engine.device();
/// let queue: Arc<wgpu::Queue> = game_engine.queue();
///
/// // Create overlay compositor
/// let mut overlay = OverlayCompositor::new(
///     device,
///     queue,
///     1920,
///     1080,
///     OverlayConfig::default(),
/// );
///
/// // In render loop
/// let mut encoder = device.create_command_encoder(&Default::default());
/// let ui_view = overlay.render(&mut encoder, &quads, 0.0)?;
///
/// // Composite ui_view over your game scene
/// ```
pub struct OverlayCompositor {
    inner: Compositor,
    config: OverlayConfig,
    ui_texture: wgpu::Texture,
    ui_view: wgpu::TextureView,
    width: u32,
    height: u32,
}

impl OverlayCompositor {
    /// Creates a new overlay compositor.
    ///
    /// The overlay will render to an internal texture that can be sampled
    /// in your game's final composite pass.
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError`] if compositor initialization fails, and
    /// [`CompositorError::OverDeviceLimit`] when a side is longer than the
    /// device's largest texture: the host composites the overlay at its own
    /// size, so it is never drawn smaller.
    pub fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        width: u32,
        height: u32,
        config: OverlayConfig,
    ) -> Result<Self, CompositorError> {
        let inner = Compositor::from_device(device.clone(), queue, width, height, config.format)?;

        let (ui_texture, ui_view) = Self::create_texture(&device, width, height, &config)?;

        Ok(Self {
            inner,
            config,
            ui_texture,
            ui_view,
            width,
            height,
        })
    }

    fn create_texture(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        config: &OverlayConfig,
    ) -> Result<(wgpu::Texture, wgpu::TextureView), OverDeviceLimit> {
        let texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("lumina_overlay_target"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: config.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        )?;
        let view = texture.create_view(&Default::default());
        Ok((texture, view))
    }

    /// Renders UI to the internal texture and returns its view.
    ///
    /// The returned view can be sampled in your game's final composite pass.
    ///
    /// # Arguments
    ///
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `quads` - Quad instances to render (in logical pixels)
    /// * `time` - Current time for animated effects
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError`] if rendering fails.
    pub fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        quads: &[QuadInstance],
        time: f64,
    ) -> Result<&wgpu::TextureView, CompositorError> {
        self.inner.render_to_view(
            encoder,
            &self.ui_view,
            quads,
            Some(Color::TRANSPARENT),
            time,
            None,
        )?;
        Ok(&self.ui_view)
    }

    /// Renders UI immediately without managing the command encoder.
    ///
    /// Creates an encoder internally and submits immediately.
    /// Use [`render`](Self::render) for batched submission with other GPU work.
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError`] if rendering fails.
    pub fn render_immediate(
        &mut self,
        quads: &[QuadInstance],
        time: f64,
    ) -> Result<&wgpu::TextureView, CompositorError> {
        self.inner.render_to_view_immediate(
            &self.ui_view,
            quads,
            Some(Color::TRANSPARENT),
            time,
        )?;
        Ok(&self.ui_view)
    }

    /// Returns the UI texture view for compositing.
    ///
    /// This can be bound as a texture in your game's shader to composite
    /// the UI over the game scene.
    pub fn texture_view(&self) -> &wgpu::TextureView {
        &self.ui_view
    }

    /// Returns the raw UI texture.
    ///
    /// Useful for advanced use cases where you need direct texture access.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.ui_texture
    }

    /// Whether a resize request to `requested` is a no-op given `current`.
    ///
    /// A resize to identical dimensions must short-circuit: recreating the
    /// render target every frame (game engines call `resize` liberally) would
    /// churn GPU memory and invalidate the bind groups the compositor caches
    /// against the view. Extracted as a pure predicate so this decision is
    /// covered without a GPU device — the wiring is exercised by the
    /// integration tests below.
    fn resize_is_noop(current: (u32, u32), requested: (u32, u32)) -> bool {
        current == requested
    }

    /// Resizes the overlay render target.
    ///
    /// Call this when the game window is resized.
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`] when a side is longer than the device's largest
    /// texture; the overlay is then unchanged.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), OverDeviceLimit> {
        if Self::resize_is_noop((self.width, self.height), (width, height)) {
            return Ok(());
        }

        // Clone device Arc to avoid borrow conflict
        if let Some(device) = self.inner.device().cloned() {
            let (texture, view) = Self::create_texture(&device, width, height, &self.config)?;
            self.inner.resize(&device, width, height)?;
            self.ui_texture = texture;
            self.ui_view = view;
        }
        self.width = width;
        self.height = height;
        Ok(())
    }

    /// Returns the current overlay size.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Returns the underlying compositor for advanced configuration.
    pub fn compositor(&self) -> &Compositor {
        &self.inner
    }

    /// Returns a mutable reference to the underlying compositor.
    pub fn compositor_mut(&mut self) -> &mut Compositor {
        &mut self.inner
    }

    /// Sets the display scale factor for HiDPI rendering.
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.inner.set_scale_factor(scale);
    }

    /// Returns the current display scale factor.
    pub fn scale_factor(&self) -> f32 {
        self.inner.scale_factor()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::headless::{HeadlessConfig, HeadlessContext};

    // ----------------------------------------------------------------------
    // Resize short-circuit — pure logic, runs in the default (GPU-less) gate.
    // The `#[ignore]`d integration tests below still verify the wiring on a
    // real device (same-size resize keeps the texture; a real change swaps it).
    // ----------------------------------------------------------------------

    #[test]
    fn resize_to_identical_dimensions_is_a_noop() {
        assert!(OverlayCompositor::resize_is_noop((800, 600), (800, 600)));
        assert!(OverlayCompositor::resize_is_noop((1, 1), (1, 1)));
    }

    #[test]
    fn resize_to_any_changed_dimension_is_not_a_noop() {
        // Both axes changed, and each axis independently.
        assert!(!OverlayCompositor::resize_is_noop((800, 600), (1024, 768)));
        assert!(!OverlayCompositor::resize_is_noop((800, 600), (801, 600)));
        assert!(!OverlayCompositor::resize_is_noop((800, 600), (800, 601)));
    }

    async fn create_overlay(width: u32, height: u32) -> OverlayCompositor {
        let ctx = HeadlessContext::new(HeadlessConfig::new(width, height))
            .await
            .expect("GPU context");
        OverlayCompositor::new(
            ctx.device_arc(),
            ctx.queue_arc(),
            width,
            height,
            OverlayConfig::default(),
        )
        .expect("overlay creation")
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn overlay_new_succeeds() {
        let _overlay = pollster::block_on(create_overlay(800, 600));
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn overlay_size_matches_constructor() {
        let overlay = pollster::block_on(create_overlay(1920, 1080));
        assert_eq!(overlay.size(), (1920, 1080));
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn overlay_resize_changes_size() {
        let mut overlay = pollster::block_on(create_overlay(800, 600));
        overlay.resize(1024, 768).expect("resize");
        assert_eq!(overlay.size(), (1024, 768));
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn overlay_resize_noop_same_dimensions() {
        let mut overlay = pollster::block_on(create_overlay(800, 600));
        let tex_ptr = overlay.texture() as *const wgpu::Texture;
        overlay.resize(800, 600).expect("resize");
        // Same pointer means texture was not recreated
        assert_eq!(overlay.texture() as *const wgpu::Texture, tex_ptr);
        assert_eq!(overlay.size(), (800, 600));
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn overlay_resize_creates_new_texture() {
        let mut overlay = pollster::block_on(create_overlay(800, 600));
        overlay.resize(1024, 768).expect("resize");
        assert_eq!(overlay.texture().size().width, 1024);
        assert_eq!(overlay.texture().size().height, 768);
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn overlay_scale_factor_default() {
        let overlay = pollster::block_on(create_overlay(800, 600));
        assert_eq!(overlay.scale_factor(), 1.0);
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn overlay_set_scale_factor() {
        let mut overlay = pollster::block_on(create_overlay(800, 600));
        overlay.set_scale_factor(2.0);
        assert_eq!(overlay.scale_factor(), 2.0);
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn overlay_compositor_accessors() {
        let mut overlay = pollster::block_on(create_overlay(800, 600));
        // Immutable access
        let _compositor = overlay.compositor();
        // Mutable access — set scale factor through inner compositor
        overlay.compositor_mut().set_scale_factor(1.5);
        assert_eq!(overlay.scale_factor(), 1.5);
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn overlay_texture_dimensions() {
        let overlay = pollster::block_on(create_overlay(800, 600));
        let tex = overlay.texture();
        assert_eq!(tex.size().width, 800);
        assert_eq!(tex.size().height, 600);
        // texture_view() is accessible
        let _view = overlay.texture_view();
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn overlay_render_empty_quads() {
        let mut overlay = pollster::block_on(create_overlay(800, 600));
        let result = overlay.render_immediate(&[], 0.0);
        assert!(result.is_ok());
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn overlay_render_with_encoder() {
        let ctx = pollster::block_on(async {
            HeadlessContext::new(HeadlessConfig::new(800, 600))
                .await
                .expect("GPU context")
        });
        let device = ctx.device_arc();
        let queue = ctx.queue_arc();
        let mut overlay =
            OverlayCompositor::new(device.clone(), queue, 800, 600, OverlayConfig::default())
                .expect("overlay");

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("test_encoder"),
        });
        let result = overlay.render(&mut encoder, &[], 0.0);
        assert!(result.is_ok());
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn overlay_multiple_resizes() {
        let mut overlay = pollster::block_on(create_overlay(800, 600));
        for (w, h) in [(1024, 768), (640, 480), (1920, 1080), (320, 240)] {
            overlay.resize(w, h).expect("resize");
            assert_eq!(overlay.size(), (w, h));
            assert_eq!(overlay.texture().size().width, w);
            assert_eq!(overlay.texture().size().height, h);
        }
    }
}
