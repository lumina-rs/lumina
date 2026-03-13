//! Overlay compositor for game engine integration.

use std::sync::Arc;

use crate::api::Color;
use crate::backend::buffers::QuadInstance;
use crate::compositor::config::OverlayConfig;
use crate::compositor::error::CompositorError;
use crate::compositor::Compositor;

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
    /// Returns [`CompositorError`] if compositor initialization fails.
    pub fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        width: u32,
        height: u32,
        config: OverlayConfig,
    ) -> Result<Self, CompositorError> {
        let inner = Compositor::from_device(
            device.clone(),
            queue,
            width,
            height,
            config.format,
        )?;

        let (ui_texture, ui_view) = Self::create_texture(&device, width, height, &config);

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
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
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
        });
        let view = texture.create_view(&Default::default());
        (texture, view)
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
        time: f32,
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
        time: f32,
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

    /// Resizes the overlay render target.
    ///
    /// Call this when the game window is resized.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == self.width && height == self.height {
            return;
        }

        self.width = width;
        self.height = height;

        // Clone device Arc to avoid borrow conflict
        if let Some(device) = self.inner.device().cloned() {
            let (texture, view) = Self::create_texture(&device, width, height, &self.config);
            self.ui_texture = texture;
            self.ui_view = view;
            self.inner.resize(&device, width, height);
        }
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
