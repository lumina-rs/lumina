//! Render target management for offscreen rendering.
//!
//! This module provides a system to manage offscreen textures used for
//! multi-pass rendering effects like blur and compositing.
//!
//! # Sizes
//!
//! Target sides round up to 64-pixel boundaries ("bucketing"), so a 1000x800
//! window and a 1020x810 window both use 1024x832 textures and a resize within
//! a bucket keeps them. One that crosses a bucket allocates new textures and
//! frees the old: only the live targets are held.
//!
//! # Depth/Stencil Support
//!
//! The module also provides depth and stencil buffer management for advanced
//! rendering techniques like stencil-masked blur optimization.

// ============================================================================
// Depth/Stencil Configuration
// ============================================================================

/// Configuration for depth/stencil attachment.
///
/// Used to specify what kind of depth and/or stencil buffer is needed
/// for a render pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DepthStencilMode {
    /// No depth or stencil buffer (default).
    #[default]
    None,
    /// Stencil buffer only (8-bit).
    ///
    /// Use this for stencil-based masking operations like limiting
    /// blur to specific screen regions.
    StencilOnly,
    /// Depth buffer only (24-bit).
    ///
    /// Use this for depth testing without stencil operations.
    DepthOnly,
    /// Combined depth (24-bit) and stencil (8-bit) buffer.
    ///
    /// Use this when both depth testing and stencil masking are needed.
    DepthStencil,
}

impl DepthStencilMode {
    /// Returns the wgpu texture format for this mode.
    ///
    /// Returns `None` for [`DepthStencilMode::None`].
    pub fn format(&self) -> Option<wgpu::TextureFormat> {
        match self {
            Self::None => None,
            Self::StencilOnly => Some(wgpu::TextureFormat::Stencil8),
            Self::DepthOnly => Some(wgpu::TextureFormat::Depth24Plus),
            Self::DepthStencil => Some(wgpu::TextureFormat::Depth24PlusStencil8),
        }
    }

    /// Returns true if this mode includes a stencil buffer.
    #[inline]
    pub fn has_stencil(&self) -> bool {
        matches!(self, Self::StencilOnly | Self::DepthStencil)
    }

    /// Returns true if this mode includes a depth buffer.
    #[inline]
    pub fn has_depth(&self) -> bool {
        matches!(self, Self::DepthOnly | Self::DepthStencil)
    }
}

/// Error when creating a depth/stencil buffer with `DepthStencilMode::None`.
#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("DepthStencilBuffer requires a non-None mode")]
pub struct DepthStencilModeError;

/// A depth/stencil buffer with its associated texture and view.
pub struct DepthStencilBuffer {
    /// The underlying texture.
    pub texture: wgpu::Texture,
    /// View for using this buffer as a depth/stencil attachment.
    pub view: wgpu::TextureView,
    /// The depth/stencil format.
    pub format: wgpu::TextureFormat,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The mode this buffer was created for.
    pub mode: DepthStencilMode,
}

impl DepthStencilBuffer {
    /// Creates a new depth/stencil buffer with the given dimensions.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `width` - Width in pixels
    /// * `height` - Height in pixels
    /// * `mode` - The depth/stencil mode (must not be `None`)
    /// * `label` - Optional debug label
    ///
    /// # Errors
    ///
    /// Returns [`DepthStencilModeError`] if `mode` is `DepthStencilMode::None`.
    pub fn new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        mode: DepthStencilMode,
        label: Option<&str>,
    ) -> Result<Self, DepthStencilModeError> {
        let format = mode.format().ok_or(DepthStencilModeError)?;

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
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        Ok(Self {
            texture,
            view,
            format,
            width,
            height,
            mode,
        })
    }

    /// Creates a wgpu depth/stencil attachment for a render pass.
    ///
    /// # Arguments
    ///
    /// * `clear` - If true, clears the buffer at the start of the pass
    pub fn as_attachment(&self, clear: bool) -> wgpu::RenderPassDepthStencilAttachment<'_> {
        wgpu::RenderPassDepthStencilAttachment {
            view: &self.view,
            depth_ops: if self.mode.has_depth() {
                Some(wgpu::Operations {
                    load: if clear {
                        wgpu::LoadOp::Clear(1.0)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                })
            } else {
                None
            },
            stencil_ops: if self.mode.has_stencil() {
                Some(wgpu::Operations {
                    load: if clear {
                        wgpu::LoadOp::Clear(0)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                })
            } else {
                None
            },
        }
    }

    /// Creates a stencil-only attachment (depth ops disabled).
    ///
    /// Use this when you only want to write/test stencil, ignoring depth.
    pub fn as_stencil_attachment(&self, clear: bool) -> wgpu::RenderPassDepthStencilAttachment<'_> {
        wgpu::RenderPassDepthStencilAttachment {
            view: &self.view,
            depth_ops: None,
            stencil_ops: if self.mode.has_stencil() {
                Some(wgpu::Operations {
                    load: if clear {
                        wgpu::LoadOp::Clear(0)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                })
            } else {
                None
            },
        }
    }

    /// Resizes the depth/stencil buffer to new dimensions.
    ///
    /// This recreates the underlying texture and view.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `width` - New width in pixels
    /// * `height` - New height in pixels
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if self.width == width && self.height == height {
            return;
        }

        self.texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Lumina Depth Buffer"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });

        self.view = self
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.width = width;
        self.height = height;
    }
}

// ============================================================================
// Bucketed sizes
// ============================================================================

/// Bucket size for texture dimension rounding (64 pixels).
const BUCKET_SIZE: u32 = 64;

/// Rounds a dimension up to the nearest bucket boundary.
#[inline]
fn round_to_bucket(size: u32) -> u32 {
    ((size.saturating_sub(1) / BUCKET_SIZE) + 1) * BUCKET_SIZE
}

// ============================================================================
// Render Targets
// ============================================================================

/// Returns the compositor's intermediate texture format.
///
/// When the `hdr` feature is enabled, this returns `Rgba16Float` so that
/// HDR values (> 1.0) survive blending and compositing in the intermediate
/// buffer. A final tone-mapping or blit pass converts to the display format.
///
/// When `hdr` is disabled, this returns the surface format unchanged.
#[inline]
pub fn compositor_format(surface_format: wgpu::TextureFormat) -> wgpu::TextureFormat {
    #[cfg(feature = "hdr")]
    {
        let _ = surface_format;
        wgpu::TextureFormat::Rgba16Float
    }
    #[cfg(not(feature = "hdr"))]
    {
        surface_format
    }
}

/// The surface configuration and display encoding an HDR-capable
/// [`Renderer`](crate::Renderer) settles on; see
/// [`negotiate_hdr_surface`].
#[cfg(feature = "hdr")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceNegotiation {
    /// Format for `SurfaceConfiguration`.
    pub surface_format: wgpu::TextureFormat,
    /// Format for the views the tonemap pass writes through; the surface
    /// format itself on HDR surfaces, its sRGB variant on SDR ones.
    pub render_format: wgpu::TextureFormat,
    /// Color space for `SurfaceConfiguration`.
    pub color_space: wgpu::SurfaceColorSpace,
    /// How the tonemap pass must encode pixels for that color space.
    pub encoding: crate::api::DisplayEncoding,
}

/// Negotiates the most capable surface the adapter offers, HDR first.
///
/// A format only counts as HDR together with a color space that makes it
/// so: `Rgba16Float` presented as extended linear sRGB (scRGB), or
/// `Rgb10a2Unorm` presented as BT.2100 PQ (HDR10). Either format under the
/// plain sRGB color space is an SDR surface that happens to be deep, and is
/// not chosen over the sRGB formats a driver lists first.
///
/// Preference order:
/// 1. `Rgba16Float` + extended linear sRGB — linear floats reach the display
///    unencoded (macOS EDR, Windows scRGB, Vulkan where the driver offers it)
/// 2. `Rgb10a2Unorm` + BT.2100 PQ — HDR10, which the tonemap pass PQ-encodes
/// 3. The best sRGB format, standard dynamic range
#[cfg(feature = "hdr")]
pub fn negotiate_hdr_surface(caps: &wgpu::SurfaceCapabilities) -> SurfaceNegotiation {
    use crate::api::DisplayEncoding;
    use wgpu::{SurfaceColorSpace, SurfaceColorSpaces, TextureFormat};

    let offers = |format: TextureFormat, space: SurfaceColorSpaces| {
        caps.format_capabilities
            .iter()
            .any(|f| f.format == format && f.color_spaces.contains(space))
    };

    if offers(
        TextureFormat::Rgba16Float,
        SurfaceColorSpaces::EXTENDED_SRGB_LINEAR,
    ) {
        return SurfaceNegotiation {
            surface_format: TextureFormat::Rgba16Float,
            render_format: TextureFormat::Rgba16Float,
            color_space: SurfaceColorSpace::ExtendedSrgbLinear,
            encoding: DisplayEncoding::ScRgbLinear,
        };
    }

    if offers(TextureFormat::Rgb10a2Unorm, SurfaceColorSpaces::BT2100_PQ) {
        return SurfaceNegotiation {
            surface_format: TextureFormat::Rgb10a2Unorm,
            render_format: TextureFormat::Rgb10a2Unorm,
            color_space: SurfaceColorSpace::Bt2100Pq,
            encoding: DisplayEncoding::Bt2100Pq,
        };
    }

    let surface_format = caps
        .formats
        .iter()
        .find(|f| f.is_srgb())
        .copied()
        .unwrap_or(caps.formats[0]);
    SurfaceNegotiation {
        surface_format,
        render_format: surface_format.add_srgb_suffix(),
        color_space: SurfaceColorSpace::Srgb,
        encoding: DisplayEncoding::Srgb,
    }
}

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
///
/// # Sizes
///
/// Dimensions are rounded up to 64-pixel boundaries, so the actual texture
/// may be slightly larger than the requested size and a resize within a
/// bucket keeps every target. Crossing a bucket allocates new targets and
/// frees the old ones.
///
/// # Depth/Stencil Support
///
/// A depth/stencil buffer can be lazily created via [`ensure_depth_stencil`](Self::ensure_depth_stencil)
/// for advanced rendering techniques like stencil-masked blur.
///
/// # Displacement Support
///
/// A normal texture can be lazily created via [`ensure_normal_target`](Self::ensure_normal_target)
/// for displacement/refraction effects. The normal texture stores surface normals
/// from SDF shapes, which are then used to offset backdrop UV sampling.
pub struct RenderTargetManager {
    /// Full-resolution scene target (for capturing the scene before blur)
    pub scene: RenderTarget,
    /// Downsampled target for blur horizontal pass (1/2 or 1/4 size)

    /// Current requested width (not bucket-rounded)
    width: u32,
    /// Current requested height (not bucket-rounded)
    height: u32,
    /// Texture format for all targets
    format: wgpu::TextureFormat,
    /// Optional depth/stencil buffer (lazy-created)
    depth_stencil: Option<DepthStencilBuffer>,
    /// Optional normal texture for displacement effects (lazy-created)
    normal_target: Option<RenderTarget>,
}

impl RenderTargetManager {
    /// Creates a new render target manager.
    ///
    /// # Arguments
    /// * `device` - The WGPU device
    /// * `width` - Initial width in pixels
    /// * `height` - Initial height in pixels
    /// * `format` - The texture format to use
    pub fn new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Self {
        let scene = RenderTarget::new(
            device,
            round_to_bucket(width),
            round_to_bucket(height),
            format,
            Some("Scene Target"),
        );

        Self {
            scene,
            width,
            height,
            format,
            depth_stencil: None,
            normal_target: None,
        }
    }

    /// Resizes all render targets to match new dimensions.
    ///
    /// This should be called whenever the window is resized. If the new size
    /// maps to the same bucket as the current size (within 64 pixels), this is
    /// a no-op; otherwise the targets are replaced and the old ones freed.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if width == self.width && height == self.height {
            return;
        }

        if width == 0 || height == 0 {
            return;
        }

        // Check if new size maps to same buckets (optimization: avoid swap if same bucket)
        let new_scene_bucket = (round_to_bucket(width), round_to_bucket(height));
        let old_scene_bucket = (self.scene.width, self.scene.height);

        self.width = width;
        self.height = height;

        // Only swap scene if bucket changed
        if new_scene_bucket != old_scene_bucket {
            self.scene = RenderTarget::new(
                device,
                new_scene_bucket.0,
                new_scene_bucket.1,
                self.format,
                Some("Scene Target"),
            );
        }

        // Resize depth/stencil buffer if it exists and dimensions changed.
        // Recreates the texture in place via the buffer's own infallible
        // `resize` (preserving its mode) rather than rebuilding through the
        // fallible `new` and swallowing the result — which silently dropped
        // the buffer, disabling z-ordering, if `new` ever returned an error.
        if let Some(ds) = self.depth_stencil.as_mut()
            && (ds.width != new_scene_bucket.0 || ds.height != new_scene_bucket.1)
        {
            ds.resize(device, new_scene_bucket.0, new_scene_bucket.1);
        }

        if self
            .normal_target
            .as_ref()
            .is_some_and(|normal| (normal.width, normal.height) != new_scene_bucket)
        {
            self.normal_target = Some(normal_target(device, new_scene_bucket));
        }
    }

    /// Returns the current full resolution dimensions.
    #[inline]
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    // ========================================================================
    // Depth/Stencil Buffer Management
    // ========================================================================

    /// Ensures a depth/stencil buffer exists with the specified mode.
    ///
    /// If a buffer already exists with a different mode, it will be replaced.
    /// If the mode is `DepthStencilMode::None`, any existing buffer is dropped.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `mode` - The depth/stencil mode to use
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Enable stencil buffer for masked blur
    /// manager.ensure_depth_stencil(device, DepthStencilMode::StencilOnly);
    ///
    /// // Get the stencil buffer for a render pass
    /// if let Some(ds) = manager.depth_stencil() {
    ///     let attachment = ds.as_stencil_attachment(true);
    ///     // Use attachment in render pass...
    /// }
    /// ```
    pub fn ensure_depth_stencil(&mut self, device: &wgpu::Device, mode: DepthStencilMode) {
        match mode {
            DepthStencilMode::None => {
                self.depth_stencil = None;
            }
            _ => {
                // Check if we already have the right buffer
                if let Some(ref ds) = self.depth_stencil
                    && ds.mode == mode
                    && ds.width == self.scene.width
                    && ds.height == self.scene.height
                {
                    return; // Already have the right buffer
                }

                // Create new buffer at scene dimensions (bucket-rounded). `mode` is
                // non-None here (the `None` arm returned above), so `new` cannot fail;
                // surface a broken invariant in tests rather than silently nulling the
                // buffer, which would disable z-ordering at runtime with no trace.
                self.depth_stencil = match DepthStencilBuffer::new(
                    device,
                    self.scene.width,
                    self.scene.height,
                    mode,
                    Some("Depth/Stencil Buffer"),
                ) {
                    Ok(ds) => Some(ds),
                    Err(_) => {
                        debug_assert!(false, "non-None depth/stencil mode must build");
                        None
                    }
                };
            }
        }
    }

    /// Returns a reference to the depth/stencil buffer, if one exists.
    ///
    /// Call [`ensure_depth_stencil`](Self::ensure_depth_stencil) first to create the buffer.
    #[inline]
    pub fn depth_stencil(&self) -> Option<&DepthStencilBuffer> {
        self.depth_stencil.as_ref()
    }

    /// Returns true if a depth/stencil buffer exists.
    #[inline]
    pub fn has_depth_stencil(&self) -> bool {
        self.depth_stencil.is_some()
    }

    /// Drops the depth/stencil buffer, freeing GPU memory.
    pub fn clear_depth_stencil(&mut self) {
        self.depth_stencil = None;
    }

    // ========================================================================
    // Normal Target Management (for Displacement)
    // ========================================================================

    /// Ensures a normal texture exists for displacement effects.
    ///
    /// The normal texture stores surface normals from SDF shapes, which are
    /// then used to offset backdrop UV sampling for refraction/distortion effects.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Enable normal texture for displacement
    /// manager.ensure_normal_target(device);
    ///
    /// // Get the normal texture for a render pass
    /// if let Some(normal) = manager.normal_target() {
    ///     // Use normal.view as a render target in SDF pipeline
    /// }
    /// ```
    pub fn ensure_normal_target(&mut self, device: &wgpu::Device) {
        if self.normal_target.is_some() {
            return; // Already exists
        }

        self.normal_target = Some(normal_target(device, (self.scene.width, self.scene.height)));
    }

    /// Returns a reference to the normal texture, if one exists.
    ///
    /// Call [`ensure_normal_target`](Self::ensure_normal_target) first to create the texture.
    #[inline]
    pub fn normal_target(&self) -> Option<&RenderTarget> {
        self.normal_target.as_ref()
    }

    /// Returns true if a normal texture exists.
    #[inline]
    pub fn has_normal_target(&self) -> bool {
        self.normal_target.is_some()
    }

    /// Drops the normal texture, freeing GPU memory.
    pub fn clear_normal_target(&mut self) {
        self.normal_target = None;
    }
}

/// The displacement normal target at a bucketed scene `size`: `Rgba16Float`
/// for accurate normals, RGB the normal's XYZ and A the displacement strength.
fn normal_target(device: &wgpu::Device, size: (u32, u32)) -> RenderTarget {
    RenderTarget::new(
        device,
        size.0,
        size.1,
        wgpu::TextureFormat::Rgba16Float,
        Some("Normal Target"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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

    // ========================================================================
    // Bucketed Size Tests
    // ========================================================================

    #[test]
    fn round_to_bucket_basic() {
        // Exact multiple stays the same
        assert_eq!(round_to_bucket(64), 64);
        assert_eq!(round_to_bucket(128), 128);
        assert_eq!(round_to_bucket(1024), 1024);
    }

    #[test]
    fn round_to_bucket_rounds_up() {
        // Values round up to next 64-pixel boundary
        assert_eq!(round_to_bucket(1), 64);
        assert_eq!(round_to_bucket(63), 64);
        assert_eq!(round_to_bucket(65), 128);
        assert_eq!(round_to_bucket(100), 128);
        assert_eq!(round_to_bucket(1000), 1024);
        assert_eq!(round_to_bucket(1920), 1920); // Exact multiple of 64
        assert_eq!(round_to_bucket(1080), 1088); // 1080 -> 1088 (17*64)
    }

    #[test]
    fn round_to_bucket_zero() {
        // Zero rounds to 64 (minimum bucket size)
        assert_eq!(round_to_bucket(0), 64);
    }

    fn gpu() -> crate::backend::headless::HeadlessContext {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        pollster::block_on(HeadlessContext::new(HeadlessConfig::new(16, 16).software()))
            .expect("software GPU for render target tests")
    }

    #[test]
    fn a_resize_within_a_bucket_keeps_every_target() {
        let ctx = gpu();
        let device = ctx.device();
        let mut targets =
            RenderTargetManager::new(device, 100, 75, wgpu::TextureFormat::Rgba8Unorm);
        targets.ensure_normal_target(device);
        let scene = targets.scene.texture.clone();
        let normal = targets.normal_target().map(|normal| normal.texture.clone());

        targets.resize(device, 120, 90);
        assert!(targets.scene.texture == scene);
        assert!(targets.normal_target().map(|normal| normal.texture.clone()) == normal);
        assert_eq!((targets.scene.width, targets.scene.height), (128, 128));
    }

    #[test]
    fn a_resize_across_a_bucket_replaces_every_target_at_the_new_bucket() {
        let ctx = gpu();
        let device = ctx.device();
        let mut targets =
            RenderTargetManager::new(device, 100, 75, wgpu::TextureFormat::Rgba8Unorm);
        targets.ensure_normal_target(device);

        targets.resize(device, 130, 75);
        assert_eq!((targets.scene.width, targets.scene.height), (192, 128));
        let normal = targets.normal_target().expect("the normal target");
        assert_eq!((normal.width, normal.height), (192, 128));
    }

    // ========================================================================
    // Depth/Stencil Mode Tests
    // ========================================================================

    #[test]
    fn depth_stencil_mode_default() {
        let mode = DepthStencilMode::default();
        assert_eq!(mode, DepthStencilMode::None);
    }

    #[test]
    fn depth_stencil_mode_format() {
        assert_eq!(DepthStencilMode::None.format(), None);
        assert_eq!(
            DepthStencilMode::StencilOnly.format(),
            Some(wgpu::TextureFormat::Stencil8)
        );
        assert_eq!(
            DepthStencilMode::DepthOnly.format(),
            Some(wgpu::TextureFormat::Depth24Plus)
        );
        assert_eq!(
            DepthStencilMode::DepthStencil.format(),
            Some(wgpu::TextureFormat::Depth24PlusStencil8)
        );
    }

    #[test]
    fn depth_stencil_mode_has_stencil() {
        assert!(!DepthStencilMode::None.has_stencil());
        assert!(DepthStencilMode::StencilOnly.has_stencil());
        assert!(!DepthStencilMode::DepthOnly.has_stencil());
        assert!(DepthStencilMode::DepthStencil.has_stencil());
    }

    #[test]
    fn depth_stencil_mode_has_depth() {
        assert!(!DepthStencilMode::None.has_depth());
        assert!(!DepthStencilMode::StencilOnly.has_depth());
        assert!(DepthStencilMode::DepthOnly.has_depth());
        assert!(DepthStencilMode::DepthStencil.has_depth());
    }

    // ========================================================================
    // HDR Surface Negotiation Tests
    // ========================================================================

    #[cfg(feature = "hdr")]
    fn make_caps(
        formats: Vec<(wgpu::TextureFormat, wgpu::SurfaceColorSpaces)>,
    ) -> wgpu::SurfaceCapabilities {
        let format_capabilities = formats
            .iter()
            .map(|&(format, color_spaces)| wgpu::SurfaceFormatCapabilities {
                format,
                color_spaces,
            })
            .collect();
        // Like wgpu, list only the formats the default color space can
        // configure in `formats`.
        let formats = formats
            .iter()
            .filter(|(format, spaces)| {
                spaces.contains(wgpu::SurfaceColorSpaces::SRGB)
                    || (*format == wgpu::TextureFormat::Rgba16Float
                        && spaces.contains(wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR))
            })
            .map(|&(format, _)| format)
            .collect();
        wgpu::SurfaceCapabilities {
            formats,
            format_capabilities,
            present_modes: vec![wgpu::PresentMode::Fifo],
            alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
            usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
        }
    }

    #[cfg(feature = "hdr")]
    #[test]
    fn negotiate_hdr_prefers_scrgb_rgba16float() {
        use wgpu::SurfaceColorSpaces as S;
        let caps = make_caps(vec![
            (wgpu::TextureFormat::Bgra8UnormSrgb, S::SRGB),
            (wgpu::TextureFormat::Rgb10a2Unorm, S::SRGB | S::BT2100_PQ),
            (wgpu::TextureFormat::Rgba16Float, S::EXTENDED_SRGB_LINEAR),
        ]);
        let n = negotiate_hdr_surface(&caps);
        assert_eq!(n.surface_format, wgpu::TextureFormat::Rgba16Float);
        assert_eq!(n.render_format, wgpu::TextureFormat::Rgba16Float);
        assert_eq!(n.color_space, wgpu::SurfaceColorSpace::ExtendedSrgbLinear);
        assert_eq!(n.encoding, crate::api::DisplayEncoding::ScRgbLinear);
        assert!(n.encoding.is_hdr());
    }

    #[cfg(feature = "hdr")]
    #[test]
    fn negotiate_hdr_takes_hdr10_over_sdr() {
        use wgpu::SurfaceColorSpaces as S;
        let caps = make_caps(vec![
            (wgpu::TextureFormat::Bgra8UnormSrgb, S::SRGB),
            (wgpu::TextureFormat::Rgb10a2Unorm, S::SRGB | S::BT2100_PQ),
        ]);
        let n = negotiate_hdr_surface(&caps);
        assert_eq!(n.surface_format, wgpu::TextureFormat::Rgb10a2Unorm);
        assert_eq!(n.render_format, wgpu::TextureFormat::Rgb10a2Unorm);
        assert_eq!(n.color_space, wgpu::SurfaceColorSpace::Bt2100Pq);
        assert_eq!(n.encoding, crate::api::DisplayEncoding::Bt2100Pq);
    }

    #[cfg(feature = "hdr")]
    #[test]
    fn negotiate_hdr_finds_pq_only_formats() {
        // In HDR mode some drivers offer Rgb10a2Unorm only under PQ, so it
        // is absent from `formats` and present only in `format_capabilities`.
        use wgpu::SurfaceColorSpaces as S;
        let caps = make_caps(vec![
            (wgpu::TextureFormat::Bgra8UnormSrgb, S::SRGB),
            (wgpu::TextureFormat::Rgb10a2Unorm, S::BT2100_PQ),
        ]);
        assert!(!caps.formats.contains(&wgpu::TextureFormat::Rgb10a2Unorm));
        let n = negotiate_hdr_surface(&caps);
        assert_eq!(n.surface_format, wgpu::TextureFormat::Rgb10a2Unorm);
        assert_eq!(n.color_space, wgpu::SurfaceColorSpace::Bt2100Pq);
    }

    #[cfg(feature = "hdr")]
    #[test]
    fn negotiate_hdr_ignores_deep_formats_without_an_hdr_color_space() {
        // A 10-bit or fp16 surface presented as plain sRGB is SDR: choosing
        // it and writing linear light would be dim and gamma-wrong.
        use wgpu::SurfaceColorSpaces as S;
        let caps = make_caps(vec![
            (wgpu::TextureFormat::Rgb10a2Unorm, S::SRGB),
            (wgpu::TextureFormat::Rgba16Float, S::SRGB),
            (wgpu::TextureFormat::Bgra8UnormSrgb, S::SRGB),
        ]);
        let n = negotiate_hdr_surface(&caps);
        assert_eq!(n.surface_format, wgpu::TextureFormat::Bgra8UnormSrgb);
        assert_eq!(n.render_format, wgpu::TextureFormat::Bgra8UnormSrgb);
        assert_eq!(n.color_space, wgpu::SurfaceColorSpace::Srgb);
        assert_eq!(n.encoding, crate::api::DisplayEncoding::Srgb);
        assert!(!n.encoding.is_hdr());
    }

    #[cfg(feature = "hdr")]
    #[test]
    fn negotiate_hdr_non_srgb_fallback() {
        // On WebGPU, only non-sRGB formats may be offered
        let caps = make_caps(vec![(
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::SurfaceColorSpaces::SRGB,
        )]);
        let n = negotiate_hdr_surface(&caps);
        assert_eq!(n.surface_format, wgpu::TextureFormat::Bgra8Unorm);
        // render_format gets sRGB suffix added
        assert_eq!(n.render_format, wgpu::TextureFormat::Bgra8UnormSrgb);
        assert_eq!(n.encoding, crate::api::DisplayEncoding::Srgb);
    }

    #[cfg(feature = "hdr")]
    #[test]
    fn negotiate_hdr_rgba16float_only() {
        let caps = make_caps(vec![(
            wgpu::TextureFormat::Rgba16Float,
            wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR,
        )]);
        let n = negotiate_hdr_surface(&caps);
        assert_eq!(n.surface_format, wgpu::TextureFormat::Rgba16Float);
        assert_eq!(n.encoding, crate::api::DisplayEncoding::ScRgbLinear);
    }
}
