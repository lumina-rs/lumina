//! WGPU backend management.
//!
//! This module handles all GPU-related operations:
//! - Device and surface initialization
//! - Render pipeline management
//! - Buffer and texture handling
//! - Render target management for multi-pass effects
//! - Headless rendering for testing
//! - Late-latching cursor input for low-latency rendering
//!
//! # Platform Support
//!
//! - **Desktop**: Uses [`Renderer`] with winit window integration
//! - **Web/WASM**: Uses `WebContext` (on `wasm32`) with HTML canvas integration

/// Result of a buffer sync operation.
///
/// This enum indicates whether a GPU buffer was reallocated during sync,
/// which is critical for determining when bind groups need to be rebuilt.
///
/// # Usage
///
/// ```ignore
/// let mat_sync = materials.sync(device, queue)?;
/// let grad_sync = gradients.sync(device, queue)?;
///
/// // Only rebuild bind groups if any buffer was reallocated
/// if mat_sync.needs_bind_group_rebuild() || grad_sync.needs_bind_group_rebuild() {
///     bind_group = create_bind_group(device, materials.gpu_buffer(), gradients.gpu_buffer());
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SyncResult {
    /// No changes were made (buffer was already up-to-date).
    NoChanges,
    /// Data was updated in place, existing bind groups remain valid.
    Updated,
    /// Buffer was reallocated, all bind groups referencing this buffer must be recreated.
    Reallocated,
}

impl SyncResult {
    /// Returns true if bind groups referencing this buffer need to be rebuilt.
    ///
    /// Only returns true for `Reallocated`, as in-place updates don't invalidate
    /// existing bind groups.
    #[inline]
    pub fn needs_bind_group_rebuild(self) -> bool {
        matches!(self, Self::Reallocated)
    }
}

/// Device limits to request from `adapter`.
///
/// The WebGPU defaults are the baseline, so shaders keep validating against a
/// portable envelope on every machine. Texture dimensions, buffer alignments,
/// and inter-stage shader variable counts are clamped to what the adapter
/// supports, because conformant mobile drivers can report tighter ceilings than
/// WebGPU's desktop defaults (V3DV on Raspberry Pi caps 2D textures at 4096 vs
/// 8192; iOS Metal caps `max_inter_stage_shader_variables` at 15 vs 16).
pub fn device_limits(adapter: &wgpu::Adapter) -> wgpu::Limits {
    let adapter_limits = adapter.limits();
    let mut limits = wgpu::Limits::default()
        .using_resolution(adapter_limits.clone())
        .using_alignment(adapter_limits.clone());
    limits.max_inter_stage_shader_variables = limits
        .max_inter_stage_shader_variables
        .min(adapter_limits.max_inter_stage_shader_variables);
    limits
}

/// Resolves the initial [`wgpu::Backends`] set and whether secondary-backend
/// fallback is permitted.
///
/// An explicit `WGPU_BACKEND` override is honoured verbatim without fallback.
/// Otherwise only [`wgpu::Backends::PRIMARY`] (Vulkan, Metal, DX12, WebGPU) is
/// initialized first: [`wgpu::Backends::all`] also brings up secondary
/// backends such as OpenGL/EGL on Linux, which opens `libEGL`, creates a
/// surfaceless context, and probes GL extensions only to be discarded when
/// Vulkan is present (~35–50 ms on Wayland).
pub(crate) fn initial_backends(env_override: Option<wgpu::Backends>) -> (wgpu::Backends, bool) {
    match env_override {
        Some(backends) => (backends, false),
        None => (wgpu::Backends::PRIMARY, true),
    }
}

/// Creates the initial [`wgpu::Instance`] and reports whether a caller may
/// fall back to [`secondary_instance`] if no primary adapter is available.
pub(crate) fn primary_instance() -> (wgpu::Instance, bool) {
    let (backends, allow_fallback) = initial_backends(wgpu::Backends::from_env());
    // Android APKs do not bundle Vulkan validation layers, and Android
    // Emulator's `vulkan.ranchu.so` segfaults inside
    // `vk_common_SetDebugUtilsObjectNameEXT` when `InstanceFlags::DEBUG`
    // labels objects in debug builds. Start empty on Android while still
    // honouring `WGPU_DEBUG` / `WGPU_VALIDATION` via `with_env()`.
    #[cfg(target_os = "android")]
    let flags = wgpu::InstanceFlags::empty().with_env();
    #[cfg(not(target_os = "android"))]
    let flags = wgpu::InstanceFlags::from_build_config().with_env();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends,
        flags,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    (instance, allow_fallback)
}

/// Creates a fallback [`wgpu::Instance`] restricted to
/// [`wgpu::Backends::SECONDARY`] (OpenGL / GLES / WebGL).
///
/// Passing an owned display handle allows EGL on Wayland/X11 to bind the
/// native display instead of falling back to surfaceless EGL.
pub(crate) fn secondary_instance(
    display: Option<Box<dyn wgpu::wgt::WgpuHasDisplayHandle>>,
) -> wgpu::Instance {
    wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::SECONDARY,
        display,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    })
}

/// The ID a GPU table gives an entry it has no row for, because the table is
/// already as long as the device binds. A quad whose appearance names it is
/// not drawn, and the frame reports it as
/// [`Dropped::TableFull`](crate::compositor::Dropped::TableFull).
pub const NO_ROW: u32 = u32::MAX;

/// The largest 2D texture dimension every target lumina runs on supports:
/// V3DV on Raspberry Pi caps it at 4096, below WebGPU's default of 8192.
/// Textures sized before the device is known (atlas maxima) stay within it.
pub const PORTABLE_TEXTURE_LIMIT: u32 = 4096;

/// Frames a surface may queue ahead of the display: one presenting while the
/// next renders, the fewest that let CPU recording and GPU drawing overlap.
/// wgpu's recommended default; each further frame adds a frame of latency.
pub(crate) const MAX_FRAME_LATENCY: u32 = 2;

/// Selects the swapchain texture usages to request when configuring a surface.
///
/// `COPY_SRC` lets [`Renderer::request_screenshot`] read the presented frame
/// back, and `COPY_DST` lets `finalize_scene_to_target` DMA-copy the composed
/// scene straight into the swapchain instead of running a fullscreen shader.
///
/// On [`wgpu::Backend::BrowserWebGpu`], `wgpu`'s `Surface::get_capabilities`
/// hardcodes `RENDER_ATTACHMENT` only even though `Surface::configure`
/// forwards `usage` directly to `GPUCanvasConfiguration.usage`, where the W3C
/// WebGPU spec supports `COPY_SRC` and `COPY_DST` on every standard canvas
/// format (`bgra8unorm`, `rgba8unorm`, `rgba16float`). Request them on
/// `BrowserWebGpu` so swapchain screenshot readback and direct copies work in
/// browsers.
pub(crate) fn select_surface_usage(
    backend: wgpu::Backend,
    caps_usages: wgpu::TextureUsages,
) -> wgpu::TextureUsages {
    let offered = if backend == wgpu::Backend::BrowserWebGpu {
        caps_usages | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST
    } else {
        caps_usages
    };
    wgpu::TextureUsages::RENDER_ATTACHMENT
        | (offered & (wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST))
}

pub(crate) mod allocate;
pub(crate) mod blend_space;
pub(crate) mod blue_noise;
pub mod buffers;
pub(crate) mod cursors;
mod frame_scene;
pub(crate) mod glyph_style_buffer;
pub mod gradients;
#[cfg(feature = "hdr")]
#[doc(hidden)]
pub mod hdr_resolve;
pub mod headless;
mod image_resolve;
pub(crate) mod material_config;
pub mod materials;
pub mod pipelines;
pub mod platform_backend;
pub mod polygon_buffer;
#[cfg(feature = "raster-images")]
mod raster_decode;
#[doc(hidden)]
pub mod readback;
#[doc(hidden)]
pub mod render_targets;
mod runs;
pub(crate) mod screenshot;
#[doc(hidden)]
pub mod shaders;
pub(crate) mod staging;
pub(crate) mod style_buffer;
mod table_rows;
pub mod textures;
pub(crate) mod window_driver;

mod renderer;

// Web-specific backend (only on wasm32)
#[cfg(target_arch = "wasm32")]
pub mod web;

pub use allocate::{DeviceLimit, GpuAllocationStats, OverDeviceLimit, gpu_allocation_stats};
pub use blend_space::BlendSpace;
pub use cursors::{CursorPosition, LateUniforms, SmoothedCursor};
pub(crate) use glyph_style_buffer::GlyphStyle;
#[cfg(feature = "text")]
pub(crate) use glyph_style_buffer::GlyphStyleBuffer;
pub use gradients::{
    ColorSpace, Gradient, GradientBuffer, GradientDefinition, GradientError, GradientStop,
    GradientTile, GradientType,
};
#[cfg(feature = "hdr")]
#[doc(hidden)]
pub use hdr_resolve::HdrResolve;
pub use headless::{
    HeadlessAdapter, HeadlessConfig, HeadlessContext, HeadlessError, HeadlessFrame,
};
pub use material_config::{MaterialBorder, MaterialConfig, MaterialGradient, MaterialGradientKind};
pub use materials::{
    DisplacementShape, GlassVariant, LightingMode, Material, MaterialCache, MaterialError,
    QuadMaterial, Shadow, ShadowMode, SurfaceEffect,
};
pub use platform_backend::{
    PlatformBackend, PlatformCapabilities, PlatformError, PlatformOutputReport,
};
pub use polygon_buffer::{PolygonBuffer, PolygonData, PolygonError};
#[cfg(feature = "raster-images")]
pub use raster_decode::image_dimensions;
#[doc(hidden)]
pub use readback::{ReadbackError, TextureReadback};
#[doc(hidden)]
pub use render_targets::{
    DepthStencilBuffer, DepthStencilError, DepthStencilMode, RenderTarget, RenderTargetManager,
};
pub use renderer::{
    Frame, PresentationMode, RenderError, Renderer, RendererConfig, SurfaceFailure,
};
pub use screenshot::{Screenshot, ScreenshotError};
#[doc(hidden)]
pub use textures::fuzz_downsample_rgba8_half;
#[cfg(feature = "svg")]
pub use textures::rasterize_svg_to_straight_alpha;
pub use textures::{
    CompressedFormat, Mipmaps, RedrawWaker, StreamingTexture, TextureArray, TextureError,
    TextureInfo, TextureManager, TextureOptions, TextureStagingBuffer,
};

// Web-specific exports (only on wasm32)
#[cfg(target_arch = "wasm32")]
pub use web::{WebContext, WebError};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_result_no_changes_does_not_need_rebuild() {
        assert!(!SyncResult::NoChanges.needs_bind_group_rebuild());
    }

    #[test]
    fn sync_result_updated_does_not_need_rebuild() {
        assert!(!SyncResult::Updated.needs_bind_group_rebuild());
    }

    #[test]
    fn sync_result_reallocated_needs_rebuild() {
        assert!(SyncResult::Reallocated.needs_bind_group_rebuild());
    }

    #[test]
    fn sync_result_equality() {
        assert_eq!(SyncResult::NoChanges, SyncResult::NoChanges);
        assert_eq!(SyncResult::Updated, SyncResult::Updated);
        assert_eq!(SyncResult::Reallocated, SyncResult::Reallocated);
        assert_ne!(SyncResult::NoChanges, SyncResult::Updated);
        assert_ne!(SyncResult::Updated, SyncResult::Reallocated);
    }

    #[test]
    fn initial_backends_defaults_to_primary_with_fallback() {
        let (backends, allow_fallback) = initial_backends(None);
        assert_eq!(backends, wgpu::Backends::PRIMARY);
        assert!(allow_fallback);
    }

    #[test]
    fn initial_backends_honors_env_override_without_fallback() {
        let (backends, allow_fallback) = initial_backends(Some(wgpu::Backends::GL));
        assert_eq!(backends, wgpu::Backends::GL);
        assert!(!allow_fallback);
    }

    #[test]
    fn select_surface_usage_requests_copy_flags_on_browser_webgpu() {
        let usage = select_surface_usage(
            wgpu::Backend::BrowserWebGpu,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        assert_eq!(
            usage,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST
        );
    }

    #[test]
    fn select_surface_usage_respects_caps_on_other_backends() {
        let usage = select_surface_usage(wgpu::Backend::Gl, wgpu::TextureUsages::RENDER_ATTACHMENT);
        assert_eq!(usage, wgpu::TextureUsages::RENDER_ATTACHMENT);

        let metal = select_surface_usage(
            wgpu::Backend::Metal,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        assert_eq!(
            metal,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC
        );
    }

    #[test]
    fn max_frame_latency_enables_cpu_gpu_overlap() {
        // 1 queues no overlap; 2 lets CPU record frame N+1 while GPU presents frame N
        // (matching wgpu::Surface::get_default_config).
        assert_eq!(MAX_FRAME_LATENCY, 2);
    }
}
