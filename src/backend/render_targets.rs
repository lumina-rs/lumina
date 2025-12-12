//! Render target management for offscreen rendering.
//!
//! This module provides a system to manage offscreen textures used for
//! multi-pass rendering effects like blur and compositing.

/// A render target with its associated texture and view.
pub struct RenderTarget {
    /// The underlying texture
    pub texture: wgpu::Texture,
    /// View for reading/sampling from this target
    pub view: wgpu::TextureView,
    /// The texture format
    pub format: wgpu::TextureFormat,
    /// Width in pixels
    pub width: u32,
    /// Height in pixels
    pub height: u32,
}

impl RenderTarget {
    /// Creates a new render target with the given dimensions and format.
    pub fn new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        label: Option<&str>,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            texture,
            view,
            format,
            width,
            height,
        }
    }

    /// Creates a render target at a fraction of the given size (for downsampling).
    pub fn new_scaled(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        scale: f32,
        format: wgpu::TextureFormat,
        label: Option<&str>,
    ) -> Self {
        let scaled_width = ((width as f32 * scale).ceil() as u32).max(1);
        let scaled_height = ((height as f32 * scale).ceil() as u32).max(1);
        Self::new(device, scaled_width, scaled_height, format, label)
    }
}

/// Manages render targets for multi-pass rendering.
///
/// The manager maintains a set of render targets that automatically
/// resize when the window dimensions change.
pub struct RenderTargetManager {
    /// Full-resolution scene target (for capturing the scene before blur)
    pub scene: RenderTarget,
    /// Downsampled target for blur horizontal pass (1/2 or 1/4 size)
    pub blur_a: RenderTarget,
    /// Downsampled target for blur vertical pass (ping-pong)
    pub blur_b: RenderTarget,
    /// The downsample factor (0.5 = half size, 0.25 = quarter size)
    downsample_factor: f32,
    /// Current full resolution width
    width: u32,
    /// Current full resolution height
    height: u32,
    /// Texture format for all targets
    format: wgpu::TextureFormat,
}

impl RenderTargetManager {
    /// Creates a new render target manager.
    ///
    /// # Arguments
    /// * `device` - The WGPU device
    /// * `width` - Initial width in pixels
    /// * `height` - Initial height in pixels
    /// * `format` - The texture format to use
    /// * `downsample_factor` - Factor for blur targets (0.5 = half, 0.25 = quarter)
    pub fn new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        downsample_factor: f32,
    ) -> Self {
        let scene = RenderTarget::new(device, width, height, format, Some("Scene Target"));

        let blur_a = RenderTarget::new_scaled(
            device,
            width,
            height,
            downsample_factor,
            format,
            Some("Blur Target A"),
        );

        let blur_b = RenderTarget::new_scaled(
            device,
            width,
            height,
            downsample_factor,
            format,
            Some("Blur Target B"),
        );

        Self {
            scene,
            blur_a,
            blur_b,
            downsample_factor,
            width,
            height,
            format,
        }
    }

    /// Resizes all render targets to match new dimensions.
    ///
    /// This should be called whenever the window is resized.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if width == self.width && height == self.height {
            return;
        }

        if width == 0 || height == 0 {
            return;
        }

        self.width = width;
        self.height = height;

        self.scene = RenderTarget::new(device, width, height, self.format, Some("Scene Target"));

        self.blur_a = RenderTarget::new_scaled(
            device,
            width,
            height,
            self.downsample_factor,
            self.format,
            Some("Blur Target A"),
        );

        self.blur_b = RenderTarget::new_scaled(
            device,
            width,
            height,
            self.downsample_factor,
            self.format,
            Some("Blur Target B"),
        );
    }

    /// Returns the current full resolution dimensions.
    #[inline]
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Returns the downsampled dimensions used for blur.
    #[inline]
    pub fn blur_size(&self) -> (u32, u32) {
        (self.blur_a.width, self.blur_a.height)
    }

    /// Returns the downsample factor.
    #[inline]
    pub fn downsample_factor(&self) -> f32 {
        self.downsample_factor
    }
}

#[cfg(test)]
mod tests {
    // Note: GPU tests require a test harness with wgpu software backend.
    // These tests verify the logic without requiring GPU access.

    #[test]
    fn scaled_dimensions_calculation() {
        // Test that scaled dimensions are calculated correctly
        let scale = 0.5;
        let width = 1920u32;
        let height = 1080u32;

        let scaled_width = ((width as f32 * scale).ceil() as u32).max(1);
        let scaled_height = ((height as f32 * scale).ceil() as u32).max(1);

        assert_eq!(scaled_width, 960);
        assert_eq!(scaled_height, 540);
    }

    #[test]
    fn scaled_dimensions_minimum() {
        // Ensure minimum of 1 pixel
        let scale = 0.001;
        let width = 100u32;
        let height = 100u32;

        let scaled_width = ((width as f32 * scale).ceil() as u32).max(1);
        let scaled_height = ((height as f32 * scale).ceil() as u32).max(1);

        assert_eq!(scaled_width, 1);
        assert_eq!(scaled_height, 1);
    }
}
