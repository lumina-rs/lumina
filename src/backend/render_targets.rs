//! Render target management for offscreen rendering.
//!
//! This module provides a system to manage offscreen textures used for
//! multi-pass rendering effects like blur and compositing.
//!
//! # Sizes
//!
//! The scene targets are the frame's size exactly: passes sample them pixel
//! for pixel. The backdrop blur pool's slot arrays round their sides up to
//! 64-pixel boundaries instead (`round_to_bucket`), so a resize within a
//! bucket keeps them; one that crosses a bucket allocates new arrays and
//! frees the old.
//!
//! # Depth/Stencil Support
//!
//! The module also provides depth and stencil buffer management for advanced
//! rendering techniques like stencil-masked blur optimization.

use super::allocate::{self, OverDeviceLimit};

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

/// Why a depth/stencil buffer could not be created.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DepthStencilError {
    /// `DepthStencilMode::None` has no format to create.
    #[error("DepthStencilBuffer requires a non-None mode")]
    NoMode,
    /// A side is longer than the device allows.
    #[error(transparent)]
    OverDeviceLimit(#[from] OverDeviceLimit),
}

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
    /// [`DepthStencilError::NoMode`] if `mode` is `DepthStencilMode::None`,
    /// and [`DepthStencilError::OverDeviceLimit`] for a side longer than the
    /// device allows.
    pub fn new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        mode: DepthStencilMode,
        label: Option<&str>,
    ) -> Result<Self, DepthStencilError> {
        let format = mode.format().ok_or(DepthStencilError::NoMode)?;
        let texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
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
                texture_binding_view_dimension: None,
            },
        )?;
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
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`] for a side longer than the device allows; the
    /// buffer is then unchanged.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<(), OverDeviceLimit> {
        if self.width == width && self.height == height {
            return Ok(());
        }

        self.texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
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
                texture_binding_view_dimension: None,
            },
        )?;
        self.view = self
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.width = width;
        self.height = height;
        Ok(())
    }
}

// ============================================================================
// Bucketed sizes
// ============================================================================

/// Bucket size for texture dimension rounding (64 pixels).
const BUCKET_SIZE: u32 = 64;

/// Rounds a dimension up to the nearest bucket boundary, never past the
/// device's longest texture side `max_side`; a dimension already past it is
/// left for the device to refuse.
#[inline]
pub(crate) fn round_to_bucket(size: u32, max_side: u32) -> u32 {
    let bucket = ((size.saturating_sub(1) / BUCKET_SIZE) + 1) * BUCKET_SIZE;
    bucket.min(max_side).max(size)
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

/// The surface configuration and gamut-resolve encoding an SDR
/// [`Renderer`](crate::Renderer) settles on; see [`negotiate_sdr_surface`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct SdrSurfaceNegotiation {
    /// Format for `SurfaceConfiguration`.
    pub surface_format: wgpu::TextureFormat,
    /// Format for the render views written to the swapchain.
    pub render_format: wgpu::TextureFormat,
    /// Color space for `SurfaceConfiguration`.
    pub color_space: wgpu::SurfaceColorSpace,
    /// The actual gamut achieved (may fall back to [`ColorGamut::Srgb`](crate::api::ColorGamut::Srgb) on
    /// surfaces that do not advertise wide-gamut support).
    pub color_gamut: crate::api::ColorGamut,
    /// When `Some`, the compositor renders into an `Rgba16Float` intermediate
    /// in linear extended sRGB and [`GamutResolvePipeline`](super::pipelines::GamutResolvePipeline)
    /// resolves it to the swapchain with this encoding. `None` renders directly
    /// to the sRGB swapchain with zero extra passes.
    pub resolve_encoding: Option<super::pipelines::GamutOutputEncoding>,
}

/// Searches `caps.format_capabilities` for the best `SurfaceColorSpace::DisplayP3`
/// surface format.
///
/// Preference order:
/// 1. `Rgb10a2Unorm` when `!transparent` (10-bit RGB eliminates banding across
///    the wider P3 gamut; skipped for transparent windows because 2-bit alpha
///    bands translucent window edges).
/// 2. Any 8-bit `*Srgb` format (`Bgra8UnormSrgb` / `Rgba8UnormSrgb`) so the
///    hardware applies the sRGB OETF on store with no extra view format.
/// 3. Any 8-bit non-sRGB format (`Bgra8Unorm` / `Rgba8Unorm`, e.g. WebGPU)
///    rendered through its `*Srgb` view format.
fn find_display_p3_surface(
    caps: &wgpu::SurfaceCapabilities,
    transparent: bool,
) -> Option<(
    wgpu::TextureFormat,
    wgpu::TextureFormat,
    super::pipelines::GamutOutputEncoding,
)> {
    use super::pipelines::GamutOutputEncoding;
    use wgpu::{SurfaceColorSpaces, TextureFormat};

    let offers_p3 = |format: TextureFormat| {
        caps.format_capabilities
            .iter()
            .any(|f| f.format == format && f.color_spaces.contains(SurfaceColorSpaces::DISPLAY_P3))
    };

    if !transparent && offers_p3(TextureFormat::Rgb10a2Unorm) {
        return Some((
            TextureFormat::Rgb10a2Unorm,
            TextureFormat::Rgb10a2Unorm,
            GamutOutputEncoding::DisplayP3Encoded,
        ));
    }

    if let Some(srgb_fmt) = caps
        .format_capabilities
        .iter()
        .find(|f| {
            f.color_spaces.contains(SurfaceColorSpaces::DISPLAY_P3)
                && matches!(
                    f.format,
                    TextureFormat::Bgra8UnormSrgb | TextureFormat::Rgba8UnormSrgb
                )
        })
        .map(|f| f.format)
    {
        return Some((srgb_fmt, srgb_fmt, GamutOutputEncoding::DisplayP3Linear));
    }

    if let Some(unorm_fmt) = caps
        .format_capabilities
        .iter()
        .find(|f| {
            f.color_spaces.contains(SurfaceColorSpaces::DISPLAY_P3)
                && matches!(
                    f.format,
                    TextureFormat::Bgra8Unorm | TextureFormat::Rgba8Unorm
                )
        })
        .map(|f| f.format)
    {
        return Some((
            unorm_fmt,
            unorm_fmt.add_srgb_suffix(),
            GamutOutputEncoding::DisplayP3Linear,
        ));
    }

    None
}

/// Negotiates an SDR surface format and color space honoring `color_gamut`.
///
/// - When `color_gamut` is [`ColorGamut::Srgb`](crate::api::ColorGamut::Srgb), returns the standard direct
///   sRGB swapchain configuration (`resolve_encoding: None`, zero overhead).
/// - When `color_gamut` is [`ColorGamut::DisplayP3`](crate::api::ColorGamut::DisplayP3), prefers a native
///   `SurfaceColorSpace::DisplayP3` swapchain (Metal, Vulkan/Wayland, WebGPU),
///   falling back to `Rgba16Float` + `ExtendedSrgbLinear` with P3-clamped SDR
///   output (DX12, where DXGI exposes wide gamut via scRGB), and finally to
///   standard sRGB on sRGB-only surfaces.
pub fn negotiate_sdr_surface(
    caps: &wgpu::SurfaceCapabilities,
    color_gamut: crate::api::ColorGamut,
    blend_space: crate::backend::BlendSpace,
    transparent: bool,
) -> SdrSurfaceNegotiation {
    use super::pipelines::GamutOutputEncoding;
    use crate::api::ColorGamut;
    use wgpu::{SurfaceColorSpace, SurfaceColorSpaces, TextureFormat};

    if color_gamut == ColorGamut::DisplayP3 {
        if let Some((surface_format, render_format, encoding)) =
            find_display_p3_surface(caps, transparent)
        {
            return SdrSurfaceNegotiation {
                surface_format,
                render_format,
                color_space: SurfaceColorSpace::DisplayP3,
                color_gamut: ColorGamut::DisplayP3,
                resolve_encoding: Some(encoding),
            };
        }

        let offers_scrgb = caps.format_capabilities.iter().any(|f| {
            f.format == TextureFormat::Rgba16Float
                && f.color_spaces
                    .contains(SurfaceColorSpaces::EXTENDED_SRGB_LINEAR)
        });
        if offers_scrgb {
            return SdrSurfaceNegotiation {
                surface_format: TextureFormat::Rgba16Float,
                render_format: TextureFormat::Rgba16Float,
                color_space: SurfaceColorSpace::ExtendedSrgbLinear,
                color_gamut: ColorGamut::DisplayP3,
                resolve_encoding: Some(GamutOutputEncoding::ScRgbDisplayP3),
            };
        }
    }

    let surface_format = caps
        .formats
        .iter()
        .find(|f| f.has_srgb_suffix())
        .copied()
        .unwrap_or(caps.formats[0]);
    let render_format = match blend_space {
        crate::backend::BlendSpace::Linear => surface_format.add_srgb_suffix(),
        crate::backend::BlendSpace::Srgb => surface_format.remove_srgb_suffix(),
    };
    SdrSurfaceNegotiation {
        surface_format,
        render_format,
        color_space: SurfaceColorSpace::Auto,
        color_gamut: ColorGamut::Srgb,
        resolve_encoding: None,
    }
}

/// The surface configuration and display encoding an HDR-capable
/// [`Renderer`](crate::Renderer) settles on; see
/// [`negotiate_hdr_surface`] and [`negotiate_hdr_surface_with_options`].
#[cfg(feature = "hdr")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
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
/// Equivalent to
/// [`negotiate_hdr_surface_with_options`]
/// with [`ColorGamut::Srgb`](crate::api::ColorGamut::Srgb) and `transparent = false`.
#[cfg(feature = "hdr")]
pub fn negotiate_hdr_surface(caps: &wgpu::SurfaceCapabilities) -> SurfaceNegotiation {
    negotiate_hdr_surface_with_options(caps, crate::api::ColorGamut::Srgb, false)
}

/// Negotiates the most capable surface the adapter offers: HDR first, then
/// wide-gamut Display P3 SDR when requested via `color_gamut`, then sRGB.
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
/// 3. When `color_gamut == ColorGamut::DisplayP3`: Display P3 SDR
///    (`Rgb10a2Unorm` when opaque, else 8-bit `*Srgb` / UNORM with `*Srgb` view)
/// 4. The best sRGB format, standard dynamic range
#[cfg(feature = "hdr")]
pub fn negotiate_hdr_surface_with_options(
    caps: &wgpu::SurfaceCapabilities,
    color_gamut: crate::api::ColorGamut,
    transparent: bool,
) -> SurfaceNegotiation {
    use crate::api::{ColorGamut, DisplayEncoding};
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

    if color_gamut == ColorGamut::DisplayP3
        && let Some((surface_format, render_format, _)) = find_display_p3_surface(caps, transparent)
    {
        return SurfaceNegotiation {
            surface_format,
            render_format,
            color_space: SurfaceColorSpace::DisplayP3,
            encoding: DisplayEncoding::DisplayP3,
        };
    }

    let surface_format = caps
        .formats
        .iter()
        .find(|f| f.has_srgb_suffix())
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
    ) -> Result<Self, OverDeviceLimit> {
        let raw_format = allocate::non_srgb_view_format(device, format);
        let view_formats_storage = raw_format.map(|f| [f]);
        let view_formats: &[wgpu::TextureFormat] = view_formats_storage
            .as_ref()
            .map_or(&[], |formats| formats.as_slice());

        let texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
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
                view_formats,
                texture_binding_view_dimension: None,
            },
        )?;

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        Ok(Self {
            texture,
            view,
            format,
            width,
            height,
        })
    }

    /// Creates a non-sRGB alias view over `self.texture` when `self.format.has_srgb_suffix()`.
    pub(crate) fn create_raw_view(&self, device: &wgpu::Device) -> Option<wgpu::TextureView> {
        allocate::non_srgb_view_format(device, self.format).map(|fmt| {
            self.texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(fmt),
                ..Default::default()
            })
        })
    }

    /// Creates a render target at a fraction of the given size (for downsampling).
    pub fn new_scaled(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        scale: f32,
        format: wgpu::TextureFormat,
        label: Option<&str>,
    ) -> Result<Self, OverDeviceLimit> {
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
/// Every target is the frame's size exactly. A scene capture larger than its
/// frame would be drawn stretched over it, and every edge would fall off the
/// pixel grid for the passes that sample it.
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
    /// Non-sRGB alias view over `scene.texture` when `format.has_srgb_suffix()`, letting
    /// gamma-space backdrop captures average encoded bytes in hardware.
    pub(crate) scene_raw_view: Option<wgpu::TextureView>,
    /// Current width
    width: u32,
    /// Current height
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
    ) -> Result<Self, OverDeviceLimit> {
        let scene = RenderTarget::new(device, width, height, format, Some("Scene Target"))?;
        let scene_raw_view = scene.create_raw_view(device);

        Ok(Self {
            scene,
            scene_raw_view,
            width,
            height,
            format,
            depth_stencil: None,
            normal_target: None,
        })
    }

    /// Returns the texture format configured for targets in this manager.
    #[inline]
    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Resizes all render targets to match new dimensions.
    ///
    /// This should be called whenever the window is resized. A new size
    /// replaces the targets and frees the old ones; the same size keeps them.
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`] for a side longer than the device's largest
    /// texture; the targets are then unchanged.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<(), OverDeviceLimit> {
        if width == self.width && height == self.height {
            return Ok(());
        }
        if width == 0 || height == 0 {
            return Ok(());
        }
        // Every target below is the frame's size, so once it fits, they all do.
        allocate::check_texture_side(device, Some("Scene Target"), width, height)?;

        self.width = width;
        self.height = height;
        self.scene = RenderTarget::new(device, width, height, self.format, Some("Scene Target"))?;
        self.scene_raw_view = self.scene.create_raw_view(device);

        // The depth/stencil buffer resizes in place through its own `resize`,
        // which keeps its mode.
        if let Some(ds) = self.depth_stencil.as_mut() {
            ds.resize(device, width, height)?;
        }

        if self.normal_target.is_some() {
            self.normal_target = Some(normal_target(device, (width, height))?);
        }
        Ok(())
    }

    /// Updates tracked dimensions and resizes any active auxiliary targets
    /// without eagerly reallocating [`scene`](Self::scene). Callers on the
    /// flat-frame path call [`ensure_scene_sized`](Self::ensure_scene_sized)
    /// before reading `scene`; clipped-path frames use `clipped_scene_target`
    /// and avoid allocating an unused full-resolution scene texture on every
    /// interactive resize frame.
    pub(crate) fn resize_deferred(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<(), OverDeviceLimit> {
        if width == self.width && height == self.height {
            return Ok(());
        }
        if width == 0 || height == 0 {
            return Ok(());
        }
        allocate::check_texture_side(device, Some("Scene Target"), width, height)?;

        self.width = width;
        self.height = height;
        if let Some(ds) = self.depth_stencil.as_mut() {
            ds.resize(device, width, height)?;
        }
        if self.normal_target.is_some() {
            self.normal_target = Some(normal_target(device, (width, height))?);
        }
        Ok(())
    }

    /// Reallocates [`scene`](Self::scene) to match `(self.width, self.height)`
    /// if a prior [`resize_deferred`](Self::resize_deferred) updated the size.
    pub(crate) fn ensure_scene_sized(
        &mut self,
        device: &wgpu::Device,
    ) -> Result<(), OverDeviceLimit> {
        if self.scene.width == self.width && self.scene.height == self.height {
            return Ok(());
        }
        if self.width == 0 || self.height == 0 {
            return Ok(());
        }
        self.scene = RenderTarget::new(
            device,
            self.width,
            self.height,
            self.format,
            Some("Scene Target"),
        )?;
        self.scene_raw_view = self.scene.create_raw_view(device);
        Ok(())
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
    pub fn ensure_depth_stencil(
        &mut self,
        device: &wgpu::Device,
        mode: DepthStencilMode,
    ) -> Result<(), OverDeviceLimit> {
        if mode == DepthStencilMode::None {
            self.depth_stencil = None;
            return Ok(());
        }
        if let Some(ref ds) = self.depth_stencil
            && ds.mode == mode
            && ds.width == self.width
            && ds.height == self.height
        {
            return Ok(());
        }

        // At scene dimensions, which the scene target already
        // holds on this device; `mode` is not `None`, so neither error is
        // expected, and the first is passed on rather than hidden.
        self.depth_stencil = match DepthStencilBuffer::new(
            device,
            self.width,
            self.height,
            mode,
            Some("Depth/Stencil Buffer"),
        ) {
            Ok(ds) => Some(ds),
            Err(DepthStencilError::OverDeviceLimit(over)) => return Err(over),
            Err(DepthStencilError::NoMode) => None,
        };
        Ok(())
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
    pub fn ensure_normal_target(&mut self, device: &wgpu::Device) -> Result<(), OverDeviceLimit> {
        if self.normal_target.is_none() {
            self.normal_target = Some(normal_target(device, (self.width, self.height))?);
        }
        Ok(())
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

/// The displacement normal target at the scene's `size`: `Rgba16Float`
/// for accurate normals, RGB the normal's XYZ and A the displacement strength.
fn normal_target(device: &wgpu::Device, size: (u32, u32)) -> Result<RenderTarget, OverDeviceLimit> {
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

    /// A device side no bucket here reaches.
    const ANY_SIDE: u32 = u32::MAX;

    #[test]
    fn round_to_bucket_basic() {
        // Exact multiple stays the same
        assert_eq!(round_to_bucket(64, ANY_SIDE), 64);
        assert_eq!(round_to_bucket(128, ANY_SIDE), 128);
        assert_eq!(round_to_bucket(1024, ANY_SIDE), 1024);
    }

    #[test]
    fn round_to_bucket_rounds_up() {
        // Values round up to next 64-pixel boundary
        assert_eq!(round_to_bucket(1, ANY_SIDE), 64);
        assert_eq!(round_to_bucket(63, ANY_SIDE), 64);
        assert_eq!(round_to_bucket(65, ANY_SIDE), 128);
        assert_eq!(round_to_bucket(100, ANY_SIDE), 128);
        assert_eq!(round_to_bucket(1000, ANY_SIDE), 1024);
        assert_eq!(round_to_bucket(1920, ANY_SIDE), 1920); // Exact multiple of 64
        assert_eq!(round_to_bucket(1080, ANY_SIDE), 1088); // 1080 -> 1088 (17*64)
    }

    #[test]
    fn round_to_bucket_zero() {
        // Zero rounds to 64 (minimum bucket size)
        assert_eq!(round_to_bucket(0, ANY_SIDE), 64);
    }

    /// A device whose side is no multiple of the bucket: a size in the last
    /// partial bucket rounds to the side, not past it.
    #[test]
    fn a_bucket_stops_at_the_device_side() {
        assert_eq!(round_to_bucket(3990, 4000), 4000);
        assert_eq!(round_to_bucket(4000, 4000), 4000);
        assert_eq!(round_to_bucket(3900, 4000), 3904);
        // Past the side the size is kept, for the device to refuse.
        assert_eq!(round_to_bucket(4100, 4000), 4100);
    }

    fn gpu() -> crate::backend::headless::HeadlessContext {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        pollster::block_on(HeadlessContext::new(HeadlessConfig::new(16, 16).software()))
            .expect("software GPU for render target tests")
    }

    #[test]
    fn a_resize_to_the_same_size_keeps_every_target() {
        let ctx = gpu();
        let device = ctx.device();
        let mut targets =
            RenderTargetManager::new(device, 100, 75, wgpu::TextureFormat::Rgba8Unorm)
                .expect("targets");
        targets.ensure_normal_target(device).expect("normal target");
        let scene = targets.scene.texture.clone();
        let normal = targets.normal_target().map(|normal| normal.texture.clone());

        targets.resize(device, 100, 75).expect("resize");
        assert!(targets.scene.texture == scene);
        assert!(targets.normal_target().map(|normal| normal.texture.clone()) == normal);
        assert_eq!((targets.scene.width, targets.scene.height), (100, 75));
    }

    #[test]
    fn a_resize_replaces_every_target_at_the_new_size() {
        let ctx = gpu();
        let device = ctx.device();
        let mut targets =
            RenderTargetManager::new(device, 100, 75, wgpu::TextureFormat::Rgba8Unorm)
                .expect("targets");
        targets
            .ensure_depth_stencil(device, DepthStencilMode::StencilOnly)
            .expect("stencil");
        targets.ensure_normal_target(device).expect("normal target");

        targets.resize(device, 101, 75).expect("resize");
        assert_eq!((targets.scene.width, targets.scene.height), (101, 75));
        let normal = targets.normal_target().expect("the normal target");
        assert_eq!((normal.width, normal.height), (101, 75));
        let stencil = targets.depth_stencil().expect("the stencil buffer");
        assert_eq!((stencil.width, stencil.height), (101, 75));
    }

    /// On a device of 100-texel sides, a frame past the side is refused with
    /// every target kept.
    #[test]
    fn targets_fit_the_device_side_and_refuse_past_it() {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        let ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(16, 16).software().max_texture_side(100),
        ))
        .expect("software GPU capped at 100 texels");
        let device = ctx.device();
        let mut targets = RenderTargetManager::new(device, 90, 40, wgpu::TextureFormat::Rgba8Unorm)
            .expect("targets");
        targets
            .ensure_depth_stencil(device, DepthStencilMode::StencilOnly)
            .expect("stencil");
        targets.ensure_normal_target(device).expect("normal target");
        assert_eq!((targets.scene.width, targets.scene.height), (90, 40));

        let refused = targets.resize(device, 120, 40).expect_err("past the side");
        assert_eq!(refused.limit, allocate::DeviceLimit::TextureSide);
        assert_eq!((refused.requested, refused.allowed), (120, 100));
        assert_eq!(targets.size(), (90, 40));
        assert_eq!((targets.scene.width, targets.scene.height), (90, 40));

        assert!(
            RenderTargetManager::new(device, 40, 101, wgpu::TextureFormat::Rgba8Unorm).is_err()
        );
        assert!(
            DepthStencilBuffer::new(device, 101, 1, DepthStencilMode::StencilOnly, None)
                .is_err_and(|error| matches!(error, DepthStencilError::OverDeviceLimit(_)))
        );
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
    // Surface Negotiation Tests (SDR Wide-Gamut + HDR)
    // ========================================================================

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

    #[test]
    fn negotiate_sdr_srgb_default_stays_direct() {
        use crate::api::ColorGamut;
        use crate::backend::BlendSpace;
        use wgpu::SurfaceColorSpaces as S;
        let caps = make_caps(vec![
            (wgpu::TextureFormat::Bgra8Unorm, S::SRGB | S::DISPLAY_P3),
            (wgpu::TextureFormat::Bgra8UnormSrgb, S::SRGB | S::DISPLAY_P3),
            (wgpu::TextureFormat::Rgb10a2Unorm, S::SRGB | S::DISPLAY_P3),
        ]);
        let n = negotiate_sdr_surface(&caps, ColorGamut::Srgb, BlendSpace::Linear, false);
        assert_eq!(n.surface_format, wgpu::TextureFormat::Bgra8UnormSrgb);
        assert_eq!(n.render_format, wgpu::TextureFormat::Bgra8UnormSrgb);
        assert_eq!(n.color_space, wgpu::SurfaceColorSpace::Auto);
        assert_eq!(n.color_gamut, ColorGamut::Srgb);
        assert_eq!(n.resolve_encoding, None);
    }

    #[test]
    fn negotiate_sdr_display_p3_prefers_10bit_when_opaque_and_8bit_srgb_when_transparent() {
        use crate::api::ColorGamut;
        use crate::backend::BlendSpace;
        use crate::backend::pipelines::GamutOutputEncoding;
        use wgpu::SurfaceColorSpaces as S;
        // Metal advertises Bgra8Unorm, Bgra8UnormSrgb, Rgba16Float, Rgb10a2Unorm with DISPLAY_P3.
        let metal_caps = make_caps(vec![
            (wgpu::TextureFormat::Bgra8Unorm, S::SRGB | S::DISPLAY_P3),
            (wgpu::TextureFormat::Bgra8UnormSrgb, S::SRGB | S::DISPLAY_P3),
            (
                wgpu::TextureFormat::Rgba16Float,
                S::SRGB | S::DISPLAY_P3 | S::EXTENDED_SRGB_LINEAR,
            ),
            (wgpu::TextureFormat::Rgb10a2Unorm, S::SRGB | S::DISPLAY_P3),
        ]);

        let opaque = negotiate_sdr_surface(
            &metal_caps,
            ColorGamut::DisplayP3,
            BlendSpace::Linear,
            false,
        );
        assert_eq!(opaque.surface_format, wgpu::TextureFormat::Rgb10a2Unorm);
        assert_eq!(opaque.render_format, wgpu::TextureFormat::Rgb10a2Unorm);
        assert_eq!(opaque.color_space, wgpu::SurfaceColorSpace::DisplayP3);
        assert_eq!(opaque.color_gamut, ColorGamut::DisplayP3);
        assert_eq!(
            opaque.resolve_encoding,
            Some(GamutOutputEncoding::DisplayP3Encoded)
        );

        let transparent =
            negotiate_sdr_surface(&metal_caps, ColorGamut::DisplayP3, BlendSpace::Linear, true);
        assert_eq!(
            transparent.surface_format,
            wgpu::TextureFormat::Bgra8UnormSrgb
        );
        assert_eq!(
            transparent.render_format,
            wgpu::TextureFormat::Bgra8UnormSrgb
        );
        assert_eq!(transparent.color_space, wgpu::SurfaceColorSpace::DisplayP3);
        assert_eq!(transparent.color_gamut, ColorGamut::DisplayP3);
        assert_eq!(
            transparent.resolve_encoding,
            Some(GamutOutputEncoding::DisplayP3Linear)
        );
    }

    #[test]
    fn negotiate_sdr_display_p3_webgpu_adds_srgb_view_format() {
        use crate::api::ColorGamut;
        use crate::backend::BlendSpace;
        use crate::backend::pipelines::GamutOutputEncoding;
        use wgpu::SurfaceColorSpaces as S;
        let web_caps = make_caps(vec![
            (wgpu::TextureFormat::Bgra8Unorm, S::SRGB | S::DISPLAY_P3),
            (wgpu::TextureFormat::Rgba8Unorm, S::SRGB | S::DISPLAY_P3),
        ]);
        let n = negotiate_sdr_surface(&web_caps, ColorGamut::DisplayP3, BlendSpace::Linear, false);
        assert_eq!(n.surface_format, wgpu::TextureFormat::Bgra8Unorm);
        assert_eq!(n.render_format, wgpu::TextureFormat::Bgra8UnormSrgb);
        assert_eq!(n.color_space, wgpu::SurfaceColorSpace::DisplayP3);
        assert_eq!(n.color_gamut, ColorGamut::DisplayP3);
        assert_eq!(
            n.resolve_encoding,
            Some(GamutOutputEncoding::DisplayP3Linear)
        );
    }

    #[test]
    fn negotiate_sdr_display_p3_dx12_falls_back_to_scrgb_p3() {
        use crate::api::ColorGamut;
        use crate::backend::BlendSpace;
        use crate::backend::pipelines::GamutOutputEncoding;
        use wgpu::SurfaceColorSpaces as S;
        // DXGI never reports DISPLAY_P3, only SRGB + EXTENDED_SRGB_LINEAR on Rgba16Float.
        let dx12_caps = make_caps(vec![
            (wgpu::TextureFormat::Bgra8UnormSrgb, S::SRGB),
            (wgpu::TextureFormat::Rgb10a2Unorm, S::SRGB | S::BT2100_PQ),
            (wgpu::TextureFormat::Rgba16Float, S::EXTENDED_SRGB_LINEAR),
        ]);
        let n = negotiate_sdr_surface(&dx12_caps, ColorGamut::DisplayP3, BlendSpace::Linear, false);
        assert_eq!(n.surface_format, wgpu::TextureFormat::Rgba16Float);
        assert_eq!(n.render_format, wgpu::TextureFormat::Rgba16Float);
        assert_eq!(n.color_space, wgpu::SurfaceColorSpace::ExtendedSrgbLinear);
        assert_eq!(n.color_gamut, ColorGamut::DisplayP3);
        assert_eq!(
            n.resolve_encoding,
            Some(GamutOutputEncoding::ScRgbDisplayP3)
        );
    }

    #[test]
    fn negotiate_sdr_display_p3_falls_back_to_srgb_when_unsupported() {
        use crate::api::ColorGamut;
        use crate::backend::BlendSpace;
        use wgpu::SurfaceColorSpaces as S;
        let srgb_only = make_caps(vec![(wgpu::TextureFormat::Bgra8UnormSrgb, S::SRGB)]);
        let n = negotiate_sdr_surface(&srgb_only, ColorGamut::DisplayP3, BlendSpace::Linear, false);
        assert_eq!(n.surface_format, wgpu::TextureFormat::Bgra8UnormSrgb);
        assert_eq!(n.render_format, wgpu::TextureFormat::Bgra8UnormSrgb);
        assert_eq!(n.color_space, wgpu::SurfaceColorSpace::Auto);
        assert_eq!(n.color_gamut, ColorGamut::Srgb);
        assert_eq!(n.resolve_encoding, None);
    }

    #[cfg(feature = "hdr")]
    #[test]
    fn negotiate_hdr_with_display_p3_falls_back_to_p3_before_srgb() {
        use crate::api::{ColorGamut, DisplayEncoding};
        use wgpu::SurfaceColorSpaces as S;
        // Surface without HDR (e.g. WebGPU or Wayland SDR with P3)
        let p3_sdr = make_caps(vec![
            (wgpu::TextureFormat::Bgra8UnormSrgb, S::SRGB | S::DISPLAY_P3),
            (wgpu::TextureFormat::Rgb10a2Unorm, S::SRGB | S::DISPLAY_P3),
        ]);
        let n = negotiate_hdr_surface_with_options(&p3_sdr, ColorGamut::DisplayP3, false);
        assert_eq!(n.surface_format, wgpu::TextureFormat::Rgb10a2Unorm);
        assert_eq!(n.color_space, wgpu::SurfaceColorSpace::DisplayP3);
        assert_eq!(n.encoding, DisplayEncoding::DisplayP3);
        assert!(!n.encoding.is_hdr());
        assert!(n.encoding.is_wide_gamut());

        // When transparent, skips 2-bit alpha Rgb10a2Unorm.
        let t = negotiate_hdr_surface_with_options(&p3_sdr, ColorGamut::DisplayP3, true);
        assert_eq!(t.surface_format, wgpu::TextureFormat::Bgra8UnormSrgb);
        assert_eq!(t.color_space, wgpu::SurfaceColorSpace::DisplayP3);
        assert_eq!(t.encoding, DisplayEncoding::DisplayP3);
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
