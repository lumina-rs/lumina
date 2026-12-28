//! GPU texture management for SDF materials.
//!
//! This module provides [`TextureManager`] for loading and managing textures
//! that can be used with the SDF pipeline's uber-material system.
//!
//! # Example
//!
//! ```ignore
//! // Create texture manager
//! let mut textures = TextureManager::new(&device);
//!
//! // Load a texture from PNG bytes
//! let splash = textures.load_png(
//!     &device,
//!     &queue,
//!     sdf_pipeline.texture_bind_group_layout(),
//!     include_bytes!("assets/splash.png"),
//!     Some("Paint Splash"),
//! )?;
//!
//! // Use in a quad with 80% texture blend
//! let quad = QuadInstance::new()
//!     .with_texture(splash, 0.8);
//!
//! // Render with the texture bound
//! compositor.render(
//!     &mut encoder,
//!     &queue,
//!     &view,
//!     &sdf_pipeline,
//!     &instance_buffer,
//!     &quads,
//!     clear_color,
//!     time,
//!     textures.bind_group(splash),
//! );
//! ```
//!
//! # Real-Time Updates
//!
//! Textures can be updated every frame for visualizers, video playback, or dynamic content:
//!
//! ```ignore
//! // Load once
//! let tex = textures.load_rgba(&device, &queue, layout, 256, 256, &initial, None);
//!
//! // Update every frame (~30-80μs for 256-512px textures)
//! loop {
//!     generate_visualization(&mut pixels);
//!     textures.update(&queue, tex, &pixels)?;
//!     // render...
//! }
//! ```

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::allocate;
#[cfg(feature = "raster-images")]
use super::raster_decode::{
    RasterDecoder, decode_rgba, demanded_longest_edge, downscale_to_step, fit_to_side, ladder_step,
    mip_policy,
};
#[cfg(feature = "raster-images")]
use crate::api::ImageFit;
use crate::api::{GpuCanvasId, TextureId};
#[cfg(any(feature = "svg", feature = "raster-images"))]
use crate::cache_budget::{Stamped, evict_unused};

mod animated;
mod array;
mod canvas;
mod compressed;
mod foreign;
mod frame_targets;
#[cfg(feature = "hdr")]
mod hdr;
mod streaming;
#[cfg(test)]
mod tests;

pub use animated::{AnimatedFrame, AnimatedImageData, AnimatedTextureInfo, LoopMode};
#[cfg(feature = "raster-images")]
pub use animated::{decode_animated_image, is_animated_image};
pub use array::TextureArray;
pub use compressed::{CompressedFormat, TextureStagingBuffer};
pub use streaming::StreamingTexture;

/// Texture loading and update errors.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TextureError {
    /// Failed to decode image data.
    #[error("Failed to decode image: {0}")]
    Decode(String),

    /// Image format not supported.
    #[error("Unsupported image format")]
    UnsupportedFormat,

    /// The texture ID does not exist.
    #[error("Invalid texture ID: {0:?}")]
    InvalidId(TextureId),

    /// Pixel data size doesn't match texture dimensions.
    #[error("Pixel data size mismatch: expected {expected} bytes, got {actual}")]
    SizeMismatch {
        /// Expected byte count (width * height * 4).
        expected: usize,
        /// Actual byte count provided.
        actual: usize,
    },

    /// Update region exceeds texture bounds.
    #[error("Region {x},{y} + {width}x{height} exceeds texture bounds {tex_width}x{tex_height}")]
    RegionOutOfBounds {
        /// Region X offset.
        x: u32,
        /// Region Y offset.
        y: u32,
        /// Region width.
        width: u32,
        /// Region height.
        height: u32,
        /// Texture width.
        tex_width: u32,
        /// Texture height.
        tex_height: u32,
    },

    /// Texture array is full.
    #[error("Texture array full: max {max_layers} layers")]
    ArrayFull {
        /// Maximum number of layers in the array.
        max_layers: u32,
    },

    /// Invalid layer index in texture array.
    #[error("Invalid layer {layer}: array has {count} layers")]
    InvalidLayer {
        /// Requested layer index.
        layer: u32,
        /// Number of layers in the array.
        count: u32,
    },

    /// Compressed format not supported by device.
    #[error("Compressed format not supported by this GPU")]
    CompressedFormatNotSupported,

    /// Buffer mapping failed.
    #[error("Buffer mapping failed: {0}")]
    BufferMapFailed(String),
    /// The texture or buffer is larger than the device can hold.
    #[error(transparent)]
    TooLarge(#[from] crate::backend::OverDeviceLimit),
}

/// Hook a host installs so a decode that finishes on a worker thread can ask
/// for the frame that shows it.
///
/// See [`TextureManager::set_redraw_waker`]. Called from a decode worker, so
/// it must be safe to call from any thread.
pub type RedrawWaker = std::sync::Arc<dyn Fn() + Send + Sync>;

/// How a texture uses a mip chain.
///
/// One knob rather than a "generate" flag beside a "sample" flag, because
/// three of the four combinations those would allow are not meaningful.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Mipmaps {
    /// No chain: a single level, sampled bilinearly.
    #[default]
    None,
    /// Chain generated and sampled trilinearly, for a texture drawn well below
    /// its own resolution.
    ///
    /// Adds ~33% memory overhead and ~2ms generation time per 1024×1024 texture.
    Trilinear,
    /// Chain generated, but sampled at the top level only.
    ///
    /// For an upload already sized to the box it is drawn in: mip 0 is within
    /// 2x of the drawn size, so every level below it is an upscale of mip 0 and
    /// trilinear would blend that in as blur. The chain is still built, because
    /// the same upload is reused while the box shrinks toward the next rung.
    TopLevelOnly,
}

impl Mipmaps {
    /// Whether a chain is generated and stored.
    pub fn generates_chain(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Options for texture creation.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct TextureOptions {
    /// How the texture uses a mip chain.
    ///
    /// Recommended for textures displayed at varying sizes (album art with
    /// beat pulse, zoomable UIs, etc.).
    pub mipmaps: Mipmaps,
}

impl TextureOptions {
    /// Builds texture options by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of these texture options by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Sets the mipmap generation mode.
    #[must_use]
    pub const fn mipmaps(mut self, mipmaps: Mipmaps) -> Self {
        self.mipmaps = mipmaps;
        self
    }
}

/// Manages GPU textures for the SDF pipeline.
///
/// TextureManager handles loading, caching, and binding textures for use
/// with the uber-material system. Each loaded texture gets a unique
/// [`TextureId`] that can be used in [`QuadInstance`](crate::QuadInstance).
///
/// # Real-Time Updates
///
/// All textures support real-time updates via [`update`](Self::update),
/// [`update_region`](Self::update_region), or [`update_procedural`](Self::update_procedural).
/// This is much more efficient than creating a new texture each frame.
///
/// # Lifecycle Management
///
/// Use [`resize`](Self::resize) to change texture dimensions in-place (e.g., window resize)
/// and [`remove`](Self::remove) to explicitly free GPU memory.
pub struct TextureManager {
    /// Loaded textures indexed by ID
    textures: HashMap<u32, ManagedTexture>,
    /// Bind groups for each texture
    bind_groups: HashMap<u32, wgpu::BindGroup>,
    /// Next available texture ID (0 is reserved for NONE)
    next_id: u32,
    /// Shared sampler for all textures (linear filtering)
    sampler: wgpu::Sampler,
    /// Trilinear is wrong for a decode already sized to its box; this one
    /// stays on mip 0. See [`Mipmaps::TopLevelOnly`].
    top_level_sampler: wgpu::Sampler,
    /// Shared sampler with mipmapping enabled
    mipmap_sampler: wgpu::Sampler,
    /// Rasterized SVGs keyed by (content hash, physical width, physical
    /// height). Bounded by [`svg_cache_budget`](Self::set_svg_cache_budget):
    /// entries not used in the current resolve pass are evicted LRU-first
    /// once their bytes exceed the budget.
    #[cfg(feature = "svg")]
    svg_cache: HashMap<(u64, u32, u32), ImageCacheEntry>,
    /// Eviction threshold for `svg_cache` in bytes. Only *stale* entries
    /// (not used in the current resolve pass) count against it — a live
    /// working set larger than the budget stays fully resident.
    #[cfg(feature = "svg")]
    svg_cache_budget: u64,
    /// Shared shelf-packed RGBA8 atlas for small rasterized SVG icons
    /// (`<= SVG_ATLAS_MAX_ICON_SIDE` px per side) so icons share one
    /// [`TextureId`] and bind group across draw calls.
    #[cfg(feature = "svg")]
    svg_atlas: Option<SvgIconAtlas>,
    /// Decoded raster images keyed by content hash. A bitmap is
    /// size-independent, so one mipmapped texture serves every display size.
    /// Bounded by [`raster_cache_budget`](Self::set_raster_cache_budget)
    /// under the same stale-only LRU rule as `svg_cache`.
    #[cfg(feature = "raster-images")]
    raster_cache: HashMap<(u64, u32, Mipmaps), ImageCacheEntry>,
    /// Eviction threshold for `raster_cache` in bytes.
    #[cfg(feature = "raster-images")]
    raster_cache_budget: u64,
    /// Intrinsic pixel dimensions per raster content hash, learned from the
    /// first decode. They are what lets a later pass pick the ladder step
    /// before it looks the texture up, and they outlive the textures they
    /// describe — a re-decode needs the dimensions, not the pixels.
    #[cfg(feature = "raster-images")]
    raster_intrinsics: HashMap<u64, (u32, u32)>,
    /// How to get the host to draw a frame once a deferred decode lands.
    /// Absent means every decode runs inline — see
    /// [`raster_decode`](super::raster_decode).
    #[cfg(feature = "raster-images")]
    raster_waker: Option<RedrawWaker>,
    /// Spawned on the first decode that would otherwise block, so an app
    /// that shows no images owns no decode threads.
    #[cfg(feature = "raster-images")]
    raster_decoder: Option<RasterDecoder>,
    /// Monotonic image-resolve-pass counter, advanced by
    /// [`finish_image_resolve`](Self::finish_image_resolve). Cache hits stamp
    /// their entry with the current value, which is what protects them from
    /// eviction within the pass.
    #[cfg(any(feature = "svg", feature = "raster-images"))]
    image_pass: u64,
    /// Views of textures another renderer owns, by id (shared with
    /// `textures`). See [`register_foreign`](Self::register_foreign).
    foreign: HashMap<u32, Arc<wgpu::TextureView>>,
    /// Layout-managed [`GpuCanvas`](crate::api::GpuCanvas) backing textures.
    canvases: HashMap<GpuCanvasId, canvas::ManagedCanvas>,
    /// Reverse index from raw texture id to owning [`GpuCanvasId`].
    canvas_by_texture: HashMap<u32, GpuCanvasId>,
    /// Canvases prepared since the last frame paint, deduplicated by id.
    pending_canvases: HashMap<GpuCanvasId, canvas::PendingCanvasPaint>,
    /// Deterministic paint order matching the first preparation order in the frame.
    pending_canvas_order: Vec<GpuCanvasId>,
    /// Monotonic frame pass counter for sweeping unmounted canvases.
    canvas_pass: u64,
    /// Whether at least one resolve pass ran since the last canvas sweep.
    canvas_resolve_ran: bool,
    /// Ids reserved for render targets bound as images, in binding order;
    /// the first `frame_targets_bound` are bound this frame. See
    /// [`bind_frame_target`](Self::bind_frame_target).
    frame_target_ids: Vec<u32>,
    frame_targets_bound: usize,
    /// Images that failed to decode or rasterize synchronously since the
    /// last [`take_failed_images`](Self::take_failed_images).
    failed_images: usize,
    /// Images held at fewer pixels than their source or box asked for,
    /// because the device's textures stop short, since the last
    /// [`take_shrunk_images`](Self::take_shrunk_images).
    shrunk_images: usize,
    /// Active animated textures (GIF, APNG, animated WebP, or procedural frame
    /// sequences), keyed by raw [`TextureId`] value.
    animated: HashMap<u32, animated::AnimatedTextureState>,
    /// Independent playback variants (`(base_texture_id, playing, loop_mode)`)
    /// sharing the decoded frame buffers of a cached animated raster texture so
    /// views displaying the same GIF with different playback settings (e.g. a
    /// paused sidebar thumbnail alongside an animated canvas) never clobber
    /// each other.
    #[cfg(feature = "raster-images")]
    animated_variants: HashMap<(u32, bool, Option<LoopMode>), ImageCacheEntry>,
    /// Wall-clock timestamp of the last automatic animation tick in
    /// [`tick_animated_textures`](Self::tick_animated_textures).
    last_animated_tick: Option<web_time::Instant>,
}

/// A cached image texture with LRU bookkeeping.
#[cfg(any(feature = "svg", feature = "raster-images"))]
struct ImageCacheEntry {
    texture: TextureId,
    /// GPU size of the texture, mip chain included.
    bytes: u64,
    /// The resolve pass that last requested this entry.
    last_used: u64,
}

#[cfg(any(feature = "svg", feature = "raster-images"))]
impl Stamped for ImageCacheEntry {
    fn last_used(&self) -> u64 {
        self.last_used
    }

    fn bytes(&self) -> u64 {
        self.bytes
    }
}

/// Default [`svg_cache`](TextureManager) eviction budget. Generous for icon
/// sets (a 96×96 icon is ~36KB) while keeping the debris of a resize drag
/// over a large SVG from staying resident forever.
#[cfg(feature = "svg")]
const SVG_CACHE_DEFAULT_BUDGET: u64 = 16 * 1024 * 1024;

/// Side length in texels of the shared RGBA8 SVG icon atlas (4 MiB at 1024²).
#[cfg(feature = "svg")]
const SVG_ATLAS_MAX_SIDE: u32 = 1024;

/// Maximum physical side length of an SVG eligible for packing into the shared
/// icon atlas. Larger SVGs allocate standalone textures managed by `svg_cache`.
#[cfg(feature = "svg")]
const SVG_ATLAS_MAX_ICON_SIDE: u32 = 128;

/// Shelf-packed GPU atlas storing small rasterized SVG icons in one texture.
#[cfg(feature = "svg")]
struct SvgIconAtlas {
    texture_id: TextureId,
    width: u32,
    height: u32,
    cursor_x: u32,
    cursor_y: u32,
    shelf_height: u32,
    entries: HashMap<(u64, u32, u32), [f32; 4]>,
}

#[cfg(feature = "svg")]
impl SvgIconAtlas {
    fn allocate_slot(&mut self, w: u32, h: u32) -> Option<(u32, u32, [f32; 4])> {
        let padded_w = w.checked_add(2)?;
        let padded_h = h.checked_add(2)?;
        if padded_w > self.width || padded_h > self.height {
            return None;
        }
        if self.cursor_x + padded_w > self.width {
            self.cursor_x = 0;
            self.cursor_y = self.cursor_y.checked_add(self.shelf_height)?;
            self.shelf_height = 0;
        }
        if self.cursor_y + padded_h > self.height {
            return None;
        }
        let slot_x = self.cursor_x + 1;
        let slot_y = self.cursor_y + 1;
        self.cursor_x += padded_w;
        self.shelf_height = self.shelf_height.max(padded_h);
        let uv_rect = [
            slot_x as f32 / self.width as f32,
            slot_y as f32 / self.height as f32,
            w as f32 / self.width as f32,
            h as f32 / self.height as f32,
        ];
        Some((slot_x, slot_y, uv_rect))
    }
}

/// Default [`raster_cache`](TextureManager) eviction budget. One photo is
/// tens of megabytes where an icon is tens of kilobytes (a 12 MP image is
/// 48 MB before its mip chain), so this holds a few no-longer-displayed
/// photos without letting a browsed album pin VRAM forever.
#[cfg(feature = "raster-images")]
const RASTER_CACHE_DEFAULT_BUDGET: u64 = 64 * 1024 * 1024;

/// Cross-frame stability of a [`TextureId`]'s texels for scene damage tracking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum TextureStamp {
    /// `TextureId::NONE` (procedural/solid fill without a bound texture).
    None,
    /// Managed texture whose texels only change when `generation` advances.
    Versioned {
        /// Underlying raw texture ID.
        id: u32,
        /// Monotonically increasing mutation counter for this texture slot.
        generation: u64,
    },
    /// Foreign texture, transient frame render target, or unresolvable ID whose
    /// contents may change externally between frames.
    Dynamic,
}

/// Live watch handle for a texture's content stamp so caches (such as
/// [`ContentLayerCache`](crate::compositor::content_layer::ContentLayerCache))
/// can detect in-place `update` / `update_region` / `resize` / `remove`
/// mutations across frames without holding a borrow on [`TextureManager`].
#[derive(Clone)]
pub(crate) enum TextureStampWatch {
    /// `TextureId::NONE`.
    None,
    /// Managed texture with its snapshotted generation and live counter.
    Versioned {
        /// Underlying raw texture ID.
        id: u32,
        /// Generation observed when the cache rendered.
        generation: u64,
        /// Live counter bumped on every in-place mutation, resize, or removal.
        counter: Arc<AtomicU64>,
    },
    /// Foreign texture, canvas, frame render target, or unresolvable ID.
    Dynamic,
}

/// A loaded GPU texture with metadata.
struct ManagedTexture {
    texture: wgpu::Texture,
    /// Stored for potential custom view descriptors in future.
    #[allow(dead_code)]
    view: wgpu::TextureView,
    width: u32,
    height: u32,
    /// Number of mip levels (1 = no mipmaps)
    mip_levels: u32,
    /// How the chain is sampled. Stored so a resize rebuilds the bind group
    /// with the same policy instead of inferring it from the level count,
    /// which cannot tell `Trilinear` from `TopLevelOnly`.
    mipmaps: Mipmaps,
    /// GPU texture format (Rgba8UnormSrgb for SDR, Rgba16Float for HDR)
    format: wgpu::TextureFormat,
    /// Monotonic counter incremented on in-place uploads, resizes, and removal
    /// so damage tracking and content-layer caches detect pixel changes behind
    /// a stable `TextureId`.
    generation: Arc<AtomicU64>,
}

impl TextureManager {
    /// Creates a new texture manager.
    ///
    /// The manager starts with no textures loaded. Texture ID 0 is reserved
    /// for "no texture" (pure vector rendering).
    pub fn new(device: &wgpu::Device) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("TextureManager Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let mipmap_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("TextureManager Mipmap Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            // Use anisotropic filtering for mipmapped textures
            anisotropy_clamp: 16,
            ..Default::default()
        });

        let top_level_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("TextureManager Top Level Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            // The chain exists for later, smaller draws; this sampler is for
            // an upload already sized to its box, where mip 0 is the only
            // level at or above the drawn size.
            lod_max_clamp: 0.0,
            ..Default::default()
        });

        Self {
            textures: HashMap::new(),
            bind_groups: HashMap::new(),
            next_id: 1, // 0 is reserved for NONE
            sampler,
            mipmap_sampler,
            top_level_sampler,
            #[cfg(feature = "svg")]
            svg_cache: HashMap::new(),
            #[cfg(feature = "svg")]
            svg_cache_budget: SVG_CACHE_DEFAULT_BUDGET,
            #[cfg(feature = "svg")]
            svg_atlas: None,
            #[cfg(feature = "raster-images")]
            raster_cache: HashMap::new(),
            #[cfg(feature = "raster-images")]
            raster_cache_budget: RASTER_CACHE_DEFAULT_BUDGET,
            #[cfg(feature = "raster-images")]
            raster_intrinsics: HashMap::new(),
            #[cfg(feature = "raster-images")]
            raster_waker: None,
            #[cfg(feature = "raster-images")]
            raster_decoder: None,
            #[cfg(any(feature = "svg", feature = "raster-images"))]
            image_pass: 0,
            foreign: HashMap::new(),
            canvases: HashMap::new(),
            canvas_by_texture: HashMap::new(),
            pending_canvases: HashMap::new(),
            pending_canvas_order: Vec::new(),
            canvas_pass: 0,
            canvas_resolve_ran: false,
            frame_target_ids: Vec::new(),
            frame_targets_bound: 0,
            failed_images: 0,
            shrunk_images: 0,
            animated: HashMap::new(),
            #[cfg(feature = "raster-images")]
            animated_variants: HashMap::new(),
            last_animated_tick: None,
        }
    }

    /// The sampler that realises a mip policy.
    fn sampler_for(&self, mipmaps: Mipmaps) -> &wgpu::Sampler {
        match mipmaps {
            Mipmaps::None => &self.sampler,
            Mipmaps::Trilinear => &self.mipmap_sampler,
            Mipmaps::TopLevelOnly => &self.top_level_sampler,
        }
    }

    /// Loads a texture from PNG bytes.
    ///
    /// Returns a [`TextureId`] that can be used in [`Quad::with_texture`](crate::Quad::with_texture)
    /// or via the style builder.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout from [`Compositor::texture_bind_group_layout`](crate::Compositor::texture_bind_group_layout)
    /// * `bytes` - PNG image data
    /// * `label` - Optional debug label for the texture
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data is invalid.
    #[cfg(feature = "raster-images")]
    pub fn load_png(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        self.load_png_with_options(
            device,
            queue,
            bind_group_layout,
            bytes,
            label,
            TextureOptions::default(),
        )
    }

    /// Loads a texture from PNG bytes with options.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout
    /// * `bytes` - PNG image data
    /// * `label` - Optional debug label for the texture
    /// * `options` - Texture creation options (mipmapping, etc.)
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data is invalid.
    #[cfg(feature = "raster-images")]
    pub fn load_png_with_options(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
        options: TextureOptions,
    ) -> Result<TextureId, TextureError> {
        let rgba = self.fit_to_device(device, decode_rgba(bytes)?);
        let (width, height) = rgba.dimensions();

        self.load_rgba_with_options(
            device,
            queue,
            bind_group_layout,
            width,
            height,
            &rgba,
            label,
            options,
        )
    }

    /// Loads a texture from encoded image bytes.
    ///
    /// Supports any format the [`image`] crate can decode: PNG, JPEG, BMP, GIF,
    /// TIFF, WebP, and more. This is the general-purpose replacement for
    /// [`load_png`](Self::load_png), which despite its name also accepts multiple
    /// formats.
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data cannot be decoded.
    #[cfg(feature = "raster-images")]
    pub fn load_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        self.load_image_with_options(
            device,
            queue,
            bind_group_layout,
            bytes,
            label,
            TextureOptions::default(),
        )
    }

    /// Loads a texture from encoded image bytes with options.
    ///
    /// Like [`load_image`](Self::load_image), but accepts [`TextureOptions`] for
    /// mipmapping and other settings.
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data cannot be decoded.
    #[cfg(feature = "raster-images")]
    pub fn load_image_with_options(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
        options: TextureOptions,
    ) -> Result<TextureId, TextureError> {
        let rgba = self.fit_to_device(device, decode_rgba(bytes)?);
        let (width, height) = rgba.dimensions();

        self.load_rgba_with_options(
            device,
            queue,
            bind_group_layout,
            width,
            height,
            &rgba,
            label,
            options,
        )
    }

    /// Loads a texture from raw RGBA pixel data.
    ///
    /// This is the preferred method for embedded systems where you want to avoid
    /// image decoding overhead. The data is uploaded directly to the GPU without
    /// any processing. Use this with pre-converted `.raw` files or procedurally
    /// generated pixel data.
    ///
    /// Returns a [`TextureId`] that can be used in quads.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout from [`Compositor::texture_bind_group_layout`](crate::Compositor::texture_bind_group_layout)
    /// * `width` - Texture width in pixels
    /// * `height` - Texture height in pixels
    /// * `pixels` - RGBA pixel data (4 bytes per pixel, row-major order)
    /// * `label` - Optional debug label for the texture
    ///
    /// # Errors
    ///
    /// [`TextureError::SizeMismatch`] if `pixels.len() != width * height * 4`,
    /// and [`TextureError::TooLarge`] if a side is longer than the device
    /// allows.
    #[allow(clippy::too_many_arguments)]
    pub fn load_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        pixels: &[u8],
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        self.load_rgba_with_options(
            device,
            queue,
            bind_group_layout,
            width,
            height,
            pixels,
            label,
            TextureOptions::default(),
        )
    }

    /// Loads a texture from raw RGBA pixel data with options.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout
    /// * `width` - Texture width in pixels
    /// * `height` - Texture height in pixels
    /// * `pixels` - RGBA pixel data (4 bytes per pixel, row-major order)
    /// * `label` - Optional debug label for the texture
    /// * `options` - Texture creation options (mipmapping, etc.)
    ///
    /// # Errors
    ///
    /// As [`load_rgba`](Self::load_rgba).
    #[allow(clippy::too_many_arguments)]
    pub fn load_rgba_with_options(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        pixels: &[u8],
        label: Option<&str>,
        options: TextureOptions,
    ) -> Result<TextureId, TextureError> {
        tracing::debug!(width, height, label, "Loading texture");
        let expected = u64::from(width) * u64::from(height) * 4;
        if pixels.len() as u64 != expected {
            return Err(TextureError::SizeMismatch {
                expected: usize::try_from(expected).unwrap_or(usize::MAX),
                actual: pixels.len(),
            });
        }

        let mip_levels = if options.mipmaps.generates_chain() {
            calculate_mip_levels(width, height)
        } else {
            1
        };

        let texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
                label,
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: mip_levels,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
        )?;

        // Write base mip level
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        // Generate mipmaps if requested
        if options.mipmaps.generates_chain() && mip_levels > 1 {
            generate_mipmaps(queue, &texture, width, height, pixels, mip_levels);
        }

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let sampler = self.sampler_for(options.mipmaps);

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Texture Bind Group"),
            layout: bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });

        let id = self.next_id;
        self.next_id += 1;

        self.textures.insert(
            id,
            ManagedTexture {
                texture,
                view,
                width,
                height,
                mip_levels,
                mipmaps: options.mipmaps,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                generation: Arc::new(AtomicU64::new(1)),
            },
        );
        self.bind_groups.insert(id, bind_group);

        Ok(TextureId(id))
    }

    /// Creates a procedural texture using a generator function.
    ///
    /// This is useful for creating textures at runtime, such as noise patterns,
    /// gradients, or paint splash effects.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout from [`Compositor::texture_bind_group_layout`](crate::Compositor::texture_bind_group_layout)
    /// * `width` - Texture width in pixels
    /// * `height` - Texture height in pixels
    /// * `generator` - Function that returns RGBA values for each pixel coordinate
    /// * `label` - Optional debug label for the texture
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create a simple gradient texture
    /// let gradient = textures.create_procedural(
    ///     &device, &queue, layout, 256, 256,
    ///     |x, y| {
    ///         let r = (x as f32 / 255.0 * 255.0) as u8;
    ///         let g = (y as f32 / 255.0 * 255.0) as u8;
    ///         [r, g, 128, 255]
    ///     },
    ///     Some("Gradient"),
    /// );
    /// ```
    #[allow(clippy::too_many_arguments)]
    pub fn create_procedural(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        generator: impl Fn(u32, u32) -> [u8; 4],
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        // Before the pixels are built: a size the device refuses could be
        // too large to hold in memory at all.
        allocate::check_texture_side(device, label, width, height)?;
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                let rgba = generator(x, y);
                pixels.extend_from_slice(&rgba);
            }
        }

        self.load_rgba(
            device,
            queue,
            bind_group_layout,
            width,
            height,
            &pixels,
            label,
        )
    }

    /// Loads an SVG and rasterizes it to a texture at the specified size.
    ///
    /// The SVG is parsed with `usvg` and rasterized with `resvg` at
    /// `width × height` logical pixels scaled by `scale_factor`. This produces
    /// a pixel-perfect texture at the rendered size.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout from [`Compositor::texture_bind_group_layout`](crate::Compositor::texture_bind_group_layout)
    /// * `svg_data` - Raw SVG file content (UTF-8 XML)
    /// * `width` - Desired width in logical pixels
    /// * `height` - Desired height in logical pixels
    /// * `scale_factor` - DPI scale (1.0 for 96dpi, 2.0 for retina)
    /// * `label` - Optional debug label for the texture
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the SVG data is invalid or cannot be parsed.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let icon = textures.load_svg(
    ///     &device, &queue, layout,
    ///     include_bytes!("assets/icon.svg"),
    ///     24, 24, 2.0, // 24×24 logical → 48×48 physical
    ///     Some("Settings Icon"),
    /// )?;
    /// ```
    #[cfg(feature = "svg")]
    #[allow(clippy::too_many_arguments)]
    pub fn load_svg(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        svg_data: &[u8],
        width: u32,
        height: u32,
        scale_factor: f32,
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        // An SVG longer than the device holds rasterizes smaller, a texel
        // inside the side so its ceiled size cannot round past it.
        let max_side = allocate::max_texture_side(device) as f32;
        let longest = (width.max(height) as f32 * scale_factor).ceil();
        let scale_factor = if longest > max_side {
            self.shrunk_images += 1;
            scale_factor * (max_side - 1.0) / longest
        } else {
            scale_factor
        };
        let pixels = rasterize_svg_to_straight_alpha(svg_data, width, height, scale_factor)?;
        let physical_w = (width as f32 * scale_factor).ceil() as u32;
        let physical_h = (height as f32 * scale_factor).ceil() as u32;

        self.load_rgba(
            device,
            queue,
            bind_group_layout,
            physical_w,
            physical_h,
            &pixels,
            label,
        )
    }

    /// Rasterizes an SVG at the given physical pixel size, cached by content
    /// hash and size.
    ///
    /// The first call for a given `(content_hash, width, height)` rasterizes
    /// and uploads a texture; later calls return the existing [`TextureId`],
    /// so per-frame resolve passes are cheap once an image has been shown at
    /// a size. Entries that fall out of use are evicted once the cache
    /// exceeds its byte budget — see
    /// [`finish_image_resolve`](Self::finish_image_resolve).
    ///
    /// `content_hash` must be a hash of `svg_data` (see
    /// [`SvgImageSource`](crate::api::SvgImageSource), which computes it once
    /// at construction).
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the SVG data is invalid.
    #[cfg(feature = "svg")]
    #[allow(clippy::too_many_arguments)]
    pub fn load_svg_cached(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        svg_data: &[u8],
        content_hash: u64,
        physical_width: u32,
        physical_height: u32,
    ) -> Result<TextureId, TextureError> {
        let key = (content_hash, physical_width, physical_height);
        if let Some(entry) = self.svg_cache.get_mut(&key) {
            entry.last_used = self.image_pass;
            return Ok(entry.texture);
        }
        let id = self.load_svg(
            device,
            queue,
            bind_group_layout,
            svg_data,
            physical_width,
            physical_height,
            1.0,
            Some("SVG image"),
        )?;
        let bytes = u64::from(physical_width) * u64::from(physical_height) * 4;
        self.svg_cache.insert(
            key,
            ImageCacheEntry {
                texture: id,
                bytes,
                last_used: self.image_pass,
            },
        );
        Ok(id)
    }

    /// Rasterizes a small SVG into the shared icon atlas when it fits, falling
    /// back to a standalone [`load_svg_cached`](Self::load_svg_cached) texture
    /// for oversized icons or once the atlas is full.
    ///
    /// Returns `(texture_id, uv_rect)` where `uv_rect` is `[u0, v0, u_span, v_span]`.
    #[cfg(feature = "svg")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn load_svg_cached_atlas(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        svg_data: &[u8],
        content_hash: u64,
        physical_width: u32,
        physical_height: u32,
    ) -> Result<(TextureId, [f32; 4]), TextureError> {
        let key = (content_hash, physical_width, physical_height);
        if let Some(atlas) = self.svg_atlas.as_ref()
            && let Some(&uv_rect) = atlas.entries.get(&key)
        {
            return Ok((atlas.texture_id, uv_rect));
        }

        if physical_width > 0
            && physical_height > 0
            && physical_width <= SVG_ATLAS_MAX_ICON_SIDE
            && physical_height <= SVG_ATLAS_MAX_ICON_SIDE
        {
            // Lazily allocate the shared atlas texture on first eligible icon.
            if self.svg_atlas.is_none() {
                let side = allocate::max_texture_side(device).min(SVG_ATLAS_MAX_SIDE);
                if side >= physical_width + 2 && side >= physical_height + 2 {
                    let texture = allocate::texture(
                        device,
                        &wgpu::TextureDescriptor {
                            label: Some("SVG Icon Atlas"),
                            size: wgpu::Extent3d {
                                width: side,
                                height: side,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::Rgba8UnormSrgb,
                            usage: wgpu::TextureUsages::TEXTURE_BINDING
                                | wgpu::TextureUsages::COPY_DST,
                            view_formats: &[],
                            texture_binding_view_dimension: None,
                        },
                    )?;
                    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("SVG Icon Atlas Bind Group"),
                        layout: bind_group_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(&view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&self.sampler),
                            },
                        ],
                    });
                    let id = self.next_id;
                    self.next_id += 1;
                    self.textures.insert(
                        id,
                        ManagedTexture {
                            texture,
                            view,
                            width: side,
                            height: side,
                            mip_levels: 1,
                            mipmaps: Mipmaps::None,
                            format: wgpu::TextureFormat::Rgba8UnormSrgb,
                            generation: Arc::new(AtomicU64::new(1)),
                        },
                    );
                    self.bind_groups.insert(id, bind_group);
                    self.svg_atlas = Some(SvgIconAtlas {
                        texture_id: TextureId(id),
                        width: side,
                        height: side,
                        cursor_x: 0,
                        cursor_y: 0,
                        shelf_height: 0,
                        entries: HashMap::new(),
                    });
                }
            }

            if let Some(atlas) = self.svg_atlas.as_mut() {
                let pixels = rasterize_svg_to_straight_alpha(
                    svg_data,
                    physical_width,
                    physical_height,
                    1.0,
                )?;
                if let Some((slot_x, slot_y, uv_rect)) =
                    atlas.allocate_slot(physical_width, physical_height)
                    && let Some(managed) = self.textures.get(&atlas.texture_id.0)
                {
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &managed.texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d {
                                x: slot_x,
                                y: slot_y,
                                z: 0,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        &pixels,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(physical_width * 4),
                            rows_per_image: Some(physical_height),
                        },
                        wgpu::Extent3d {
                            width: physical_width,
                            height: physical_height,
                            depth_or_array_layers: 1,
                        },
                    );
                    atlas.entries.insert(key, uv_rect);
                    return Ok((atlas.texture_id, uv_rect));
                }
            }
        }

        let id = self.load_svg_cached(
            device,
            queue,
            bind_group_layout,
            svg_data,
            content_hash,
            physical_width,
            physical_height,
        )?;
        Ok((id, [0.0, 0.0, 1.0, 1.0]))
    }

    /// Installs the hook that wakes the host when a deferred decode lands,
    /// which is also what allows decodes to be deferred at all.
    ///
    /// With no waker every raster decode runs inline, blocking the frame it
    /// arrives in: correct, but a 12 MP photo costs three frames at 120 Hz.
    /// With one, decoding moves to worker threads and the view renders
    /// without its texture until the pixels land and this hook asks for the
    /// frame that shows them. It is called from a worker thread.
    ///
    /// [`Renderer::set_window`](crate::Renderer::set_window) installs one
    /// that requests a window redraw; a host that is not driving a winit
    /// window installs its own.
    pub fn set_redraw_waker(&mut self, wake: RedrawWaker) {
        #[cfg(feature = "raster-images")]
        {
            self.raster_waker = Some(wake);
        }
        #[cfg(not(feature = "raster-images"))]
        let _ = wake;
    }

    /// Removes the redraw waker, dropping any window reference it captures.
    pub fn clear_redraw_waker(&mut self) {
        #[cfg(feature = "raster-images")]
        {
            self.raster_waker = None;
        }
    }

    /// Resolves a raster source to a texture sized for `box_size`, decoding
    /// off-thread when a redraw waker is installed.
    ///
    /// Returns `None` while a decode is in flight — the view renders without
    /// a texture for those frames — and also once a source has been found
    /// undecodable, so doomed bytes are attempted once rather than every
    /// frame. With no waker installed this blocks and always resolves, which
    /// is what [`load_raster_cached`](Self::load_raster_cached) does.
    #[cfg(feature = "raster-images")]
    #[allow(clippy::too_many_arguments)]
    pub fn request_raster(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        data: &std::sync::Arc<[u8]>,
        content_hash: u64,
        box_size: (u32, u32),
        fit: ImageFit,
    ) -> Option<TextureId> {
        let max_side = allocate::max_texture_side(device);
        let known = self.raster_intrinsics.get(&content_hash).copied();
        if let Some(intrinsic) = known {
            let needed = demanded_longest_edge(intrinsic, box_size, fit);
            let step = ladder_step(intrinsic, box_size, fit, max_side);
            let mipmaps = mip_policy(step, needed);
            let cache_key = if self
                .raster_cache
                .contains_key(&(content_hash, step, mipmaps))
            {
                Some((content_hash, step, mipmaps))
            } else if self
                .raster_cache
                .contains_key(&(content_hash, step, Mipmaps::None))
            {
                Some((content_hash, step, Mipmaps::None))
            } else {
                None
            };
            if let Some(key) = cache_key
                && let Some(entry) = self.raster_cache.get_mut(&key)
            {
                entry.last_used = self.image_pass;
                self.shrunk_images += usize::from(needed > max_side as f32);
                return Some(entry.texture);
            }
        }

        let Some(wake) = self.raster_waker.clone() else {
            return self.decode_raster_inline(
                device,
                queue,
                bind_group_layout,
                data,
                content_hash,
                box_size,
                fit,
            );
        };

        if self.raster_decoder.is_none() {
            let Some(decoder) = RasterDecoder::new(wake) else {
                // Nothing to decode on. Dropping the waker keeps every later
                // frame on the inline path without retrying the spawn.
                self.raster_waker = None;
                return self.decode_raster_inline(
                    device,
                    queue,
                    bind_group_layout,
                    data,
                    content_hash,
                    box_size,
                    fit,
                );
            };
            self.raster_decoder = Some(decoder);
        }

        if let Some(decoder) = self.raster_decoder.as_mut()
            && !decoder.has_failed(content_hash)
        {
            let step = known.map(|intrinsic| ladder_step(intrinsic, box_size, fit, max_side));
            decoder.request(content_hash, step, data, box_size, fit, max_side);
        }
        self.best_decoded(content_hash)
    }

    /// The best texture already decoded from these bytes, whatever step it
    /// was decoded at.
    ///
    /// A view whose own step is still decoding draws this rather than
    /// nothing. The same photograph is usually already resident at the size
    /// some other view asked for — a gallery tile's thumbnail, when opening
    /// it asks for a screen-sized decode of the same file — and showing it
    /// soft until the better one lands is what a photo application does. The
    /// alternative is an empty frame for as long as a full-resolution decode
    /// takes, which is not bounded by anything the user can see.
    ///
    /// Scanning the cache is not worth indexing away. It runs only where the
    /// step-keyed lookup missed, which is a source mid-decode — a handful at
    /// a time — and a per-hash index would have to stay correct across
    /// eviction for no measurable gain.
    #[cfg(feature = "raster-images")]
    fn best_decoded(&mut self, content_hash: u64) -> Option<TextureId> {
        let key = self
            .raster_cache
            .iter()
            .filter(|((hash, _, _), _)| *hash == content_hash)
            .max_by_key(|((_, step, _), _)| *step)
            .map(|(key, _)| *key)?;
        // Touched like any other hit: a texture being drawn from must not be
        // evicted out from under the frame that is standing in on it.
        let entry = self.raster_cache.get_mut(&key)?;
        entry.last_used = self.image_pass;
        Some(entry.texture)
    }

    /// Decodes in the calling frame, logging a failure rather than raising it
    /// — a view whose image will not decode still renders its background.
    #[cfg(feature = "raster-images")]
    #[allow(clippy::too_many_arguments)]
    fn decode_raster_inline(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        data: &[u8],
        content_hash: u64,
        box_size: (u32, u32),
        fit: ImageFit,
    ) -> Option<TextureId> {
        self.load_raster_cached(
            device,
            queue,
            bind_group_layout,
            data,
            content_hash,
            box_size,
            fit,
        )
        .inspect_err(|error| {
            tracing::warn!("raster image decode failed, view renders without it: {error}");
            self.failed_images += 1;
        })
        .ok()
    }

    /// Counts an image whose view renders without it, for the frame's
    /// fidelity report.
    #[cfg(feature = "svg")]
    pub(crate) fn note_failed_image(&mut self) {
        self.failed_images += 1;
    }

    /// Images held at fewer pixels than asked for since the last call,
    /// because the device's textures stop short.
    pub(crate) fn take_shrunk_images(&mut self) -> usize {
        std::mem::take(&mut self.shrunk_images)
    }

    /// `image` within the device's longest texture side, counted as shrunk
    /// if it had to be.
    #[cfg(feature = "raster-images")]
    fn fit_to_device(
        &mut self,
        device: &wgpu::Device,
        image: image::RgbaImage,
    ) -> image::RgbaImage {
        let (fitted, shrunk) = fit_to_side(image, allocate::max_texture_side(device));
        self.shrunk_images += usize::from(shrunk);
        fitted
    }

    /// Images that failed to decode or rasterize since the last call, the
    /// background decoder's included.
    pub(crate) fn take_failed_images(&mut self) -> usize {
        #[cfg(feature = "raster-images")]
        let deferred = self
            .raster_decoder
            .as_mut()
            .map_or(0, |decoder| decoder.take_new_failures());
        #[cfg(not(feature = "raster-images"))]
        let deferred = 0;
        std::mem::take(&mut self.failed_images) + deferred
    }

    /// Uploads every deferred decode that finished since the last call.
    ///
    /// Runs at the top of an image resolve pass, so pixels that landed while
    /// the last frame was in flight are on the GPU before this frame's views
    /// look for them.
    #[cfg(feature = "raster-images")]
    pub fn apply_finished_decodes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
    ) {
        let Some(decoder) = self.raster_decoder.as_mut() else {
            return;
        };
        for decoded in decoder.collect() {
            self.raster_intrinsics
                .insert(decoded.hash, decoded.intrinsic);
            let (width, height) = decoded.pixels.dimensions();
            let uploaded = self.load_rgba_with_options(
                device,
                queue,
                bind_group_layout,
                width,
                height,
                &decoded.pixels,
                Some(if decoded.animation.is_some() {
                    "Animated raster image"
                } else {
                    "Raster image"
                }),
                TextureOptions {
                    mipmaps: decoded.mipmaps,
                },
            );
            match uploaded {
                Ok(id) => {
                    let extra_bytes = if let Some(anim) = decoded.animation {
                        let state = animated::AnimatedTextureState::new(anim, true);
                        let cpu = state.cpu_bytes();
                        self.animated.insert(id.0, state);
                        cpu
                    } else {
                        0
                    };
                    self.insert_raster_entry_with_bytes(
                        decoded.hash,
                        decoded.step,
                        decoded.mipmaps,
                        id,
                        extra_bytes,
                    );
                }
                Err(error) => {
                    tracing::warn!(
                        "decoded raster image upload failed, view renders without it: {error}"
                    );
                    self.failed_images += 1;
                }
            }
        }
    }

    /// Records a freshly uploaded raster texture against its cache budget.
    #[cfg(feature = "raster-images")]
    fn insert_raster_entry(
        &mut self,
        content_hash: u64,
        step: u32,
        mipmaps: Mipmaps,
        id: TextureId,
    ) {
        self.insert_raster_entry_with_bytes(content_hash, step, mipmaps, id, 0);
    }

    #[cfg(feature = "raster-images")]
    fn insert_raster_entry_with_bytes(
        &mut self,
        content_hash: u64,
        step: u32,
        mipmaps: Mipmaps,
        id: TextureId,
        extra_bytes: u64,
    ) {
        let gpu_bytes = self
            .textures
            .get(&id.0)
            .map_or(0, |t| mip_chain_bytes(t.width, t.height, t.mip_levels));
        self.raster_cache.insert(
            (content_hash, step, mipmaps),
            ImageCacheEntry {
                texture: id,
                bytes: gpu_bytes.saturating_add(extra_bytes),
                last_used: self.image_pass,
            },
        );
    }

    /// Decodes an encoded raster image into a mipmapped texture sized to the
    /// box it will be drawn in, cached by content hash and that size.
    ///
    /// `box_size` is the view's laid-out box in physical pixels and `fit` how
    /// the texture maps to it. Together with the image's own dimensions they
    /// pick a step on a fixed ladder — 256, 512, 1024, 2048, native — and the
    /// image decodes and downscales to it, so a photograph in a thumbnail
    /// grid costs a thumbnail's memory rather than a photograph's. Steps are
    /// coarse on purpose: a box that grows by a pixel keeps its texture, and
    /// only crossing a step decodes again.
    ///
    /// The first call for a `(content_hash, step)` decodes and uploads; later
    /// calls return the existing [`TextureId`], so per-frame resolve passes
    /// are cheap once an image has been shown. Mipmaps are always generated:
    /// the step above the box is up to twice its size, and minifying without
    /// them shimmers. Entries that fall out of use are evicted once the cache
    /// exceeds its byte budget — see
    /// [`finish_image_resolve`](Self::finish_image_resolve).
    ///
    /// `content_hash` must be a hash of `bytes` (see
    /// [`RasterImageSource`](crate::api::RasterImageSource), which computes
    /// it once at construction).
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the bytes are not an image in an
    /// enabled format.
    #[cfg(feature = "raster-images")]
    #[allow(clippy::too_many_arguments)]
    pub fn load_raster_cached(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        content_hash: u64,
        box_size: (u32, u32),
        fit: ImageFit,
    ) -> Result<TextureId, TextureError> {
        let max_side = allocate::max_texture_side(device);
        // Intrinsics from an earlier decode name the step before the lookup;
        // without them the step is unknowable and the decode has to happen.
        if let Some(&intrinsic) = self.raster_intrinsics.get(&content_hash) {
            let needed = demanded_longest_edge(intrinsic, box_size, fit);
            let step = ladder_step(intrinsic, box_size, fit, max_side);
            let mipmaps = mip_policy(step, needed);
            let cache_key = if self
                .raster_cache
                .contains_key(&(content_hash, step, mipmaps))
            {
                Some((content_hash, step, mipmaps))
            } else if self
                .raster_cache
                .contains_key(&(content_hash, step, Mipmaps::None))
            {
                Some((content_hash, step, Mipmaps::None))
            } else {
                None
            };
            if let Some(key) = cache_key
                && let Some(entry) = self.raster_cache.get_mut(&key)
            {
                entry.last_used = self.image_pass;
                self.shrunk_images += usize::from(needed > max_side as f32);
                return Ok(entry.texture);
            }
        }

        if is_animated_image(bytes) {
            let anim = decode_animated_image(bytes)?;
            if anim.is_animated() {
                let intrinsic = anim.dimensions();
                self.raster_intrinsics.insert(content_hash, intrinsic);
                let needed = demanded_longest_edge(intrinsic, box_size, fit);
                let step = ladder_step(intrinsic, box_size, fit, max_side);
                self.shrunk_images += usize::from(needed > max_side as f32);
                let scaled = anim.downscale_all_frames(step);
                let (width, height) = scaled.dimensions();
                let first_pixels = scaled
                    .frames()
                    .first()
                    .ok_or_else(|| TextureError::Decode("empty animated image".into()))?
                    .pixels
                    .as_slice();
                let id = self.load_rgba_with_options(
                    device,
                    queue,
                    bind_group_layout,
                    width,
                    height,
                    first_pixels,
                    Some("Animated raster image"),
                    TextureOptions {
                        mipmaps: Mipmaps::None,
                    },
                )?;
                let state = animated::AnimatedTextureState::new(scaled, true);
                let cpu_bytes = state.cpu_bytes();
                self.animated.insert(id.0, state);
                self.insert_raster_entry_with_bytes(
                    content_hash,
                    step,
                    Mipmaps::None,
                    id,
                    cpu_bytes,
                );
                return Ok(id);
            }
        }

        let decoded = decode_rgba(bytes)?;
        let intrinsic = decoded.dimensions();
        self.raster_intrinsics.insert(content_hash, intrinsic);
        let needed = demanded_longest_edge(intrinsic, box_size, fit);
        let step = ladder_step(intrinsic, box_size, fit, max_side);
        let mipmaps = mip_policy(step, needed);
        self.shrunk_images += usize::from(needed > max_side as f32);
        let sized = downscale_to_step(decoded, step);
        let (width, height) = sized.dimensions();

        let id = self.load_rgba_with_options(
            device,
            queue,
            bind_group_layout,
            width,
            height,
            &sized,
            Some("Raster image"),
            TextureOptions { mipmaps },
        )?;
        self.insert_raster_entry(content_hash, step, mipmaps, id);
        Ok(id)
    }

    /// Marks the end of an image resolve pass: evicts stale entries of both
    /// image caches, LRU-first, until their bytes fit each cache's budget,
    /// and advances the recency clock.
    ///
    /// `Renderer::resolve_images` / `HeadlessContext::resolve_images` call
    /// this once per pass. Entries requested during the pass that just
    /// completed are never evicted and never count against the budget, so a
    /// live working set larger than the budget stays resident and still
    /// leaves the whole budget to no-longer-displayed data (sizes minted
    /// during a window resize over a large SVG, photos scrolled out of an
    /// album).
    pub fn finish_image_resolve(&mut self) {
        #[cfg(feature = "svg")]
        for entry in evict_unused(&mut self.svg_cache, self.image_pass, self.svg_cache_budget) {
            if let Some(removed) = self.textures.remove(&entry.texture.0) {
                removed.generation.fetch_add(1, Ordering::Relaxed);
            }
            self.bind_groups.remove(&entry.texture.0);
        }
        #[cfg(feature = "raster-images")]
        {
            let evicted_bases: Vec<u32> = evict_unused(
                &mut self.raster_cache,
                self.image_pass,
                self.raster_cache_budget,
            )
            .into_iter()
            .map(|entry| {
                if let Some(removed) = self.textures.remove(&entry.texture.0) {
                    removed.generation.fetch_add(1, Ordering::Relaxed);
                }
                self.bind_groups.remove(&entry.texture.0);
                self.animated.remove(&entry.texture.0);
                entry.texture.0
            })
            .collect();
            if !evicted_bases.is_empty() {
                let mut orphaned = Vec::new();
                self.animated_variants.retain(|&(base_id, ..), entry| {
                    if evicted_bases.contains(&base_id) {
                        orphaned.push(entry.texture);
                        false
                    } else {
                        true
                    }
                });
                for tex_id in orphaned {
                    if let Some(removed) = self.textures.remove(&tex_id.0) {
                        removed.generation.fetch_add(1, Ordering::Relaxed);
                    }
                    self.bind_groups.remove(&tex_id.0);
                    self.animated.remove(&tex_id.0);
                }
            }
            for entry in evict_unused(
                &mut self.animated_variants,
                self.image_pass,
                self.raster_cache_budget,
            ) {
                if let Some(removed) = self.textures.remove(&entry.texture.0) {
                    removed.generation.fetch_add(1, Ordering::Relaxed);
                }
                self.bind_groups.remove(&entry.texture.0);
                self.animated.remove(&entry.texture.0);
            }
            // The memo deliberately outlives the textures it describes, so a
            // re-decode still knows its step. Left alone it would grow with every
            // image a long browse ever touched, so it is swept once it has drifted
            // well past the cache — rarely, and never on the frames that matter.
            if self.raster_intrinsics.len() > self.raster_cache.len() * 4 + 256 {
                let live: std::collections::HashSet<u64> =
                    self.raster_cache.keys().map(|&(hash, ..)| hash).collect();
                self.raster_intrinsics.retain(|hash, _| live.contains(hash));
            }
        }
        #[cfg(any(feature = "svg", feature = "raster-images"))]
        {
            self.image_pass += 1;
        }
    }

    /// Sets the byte budget for stale rasterized-SVG textures (default 16MiB).
    ///
    /// See [`finish_image_resolve`](Self::finish_image_resolve) for the
    /// eviction contract. Raise it for apps that render large SVG artwork at
    /// many sizes; the icon sets of a typical UI stay well under the default.
    #[cfg(feature = "svg")]
    pub fn set_svg_cache_budget(&mut self, bytes: u64) {
        self.svg_cache_budget = bytes;
    }

    /// Sets the byte budget for stale decoded raster images (default 64MiB).
    ///
    /// See [`finish_image_resolve`](Self::finish_image_resolve) for the
    /// eviction contract. Raise it for a photo browser that flips between
    /// many large images; lower it on memory-constrained devices.
    #[cfg(feature = "raster-images")]
    pub fn set_raster_cache_budget(&mut self, bytes: u64) {
        self.raster_cache_budget = bytes;
    }

    /// Re-rasterizes an SVG at a new size or scale factor.
    ///
    /// Use this when the DPI changes (e.g., window moved to a different monitor)
    /// or when the icon needs to be displayed at a different size. The existing
    /// texture is removed and a new one is created.
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the SVG data is invalid, or
    /// [`TextureError::InvalidId`] if the old texture ID doesn't exist.
    #[cfg(feature = "svg")]
    #[allow(clippy::too_many_arguments)]
    pub fn rerasterize_svg(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        old_id: TextureId,
        svg_data: &[u8],
        width: u32,
        height: u32,
        scale_factor: f32,
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        // Verify old ID exists before removing
        if !self.textures.contains_key(&old_id.0) {
            return Err(TextureError::InvalidId(old_id));
        }
        self.remove(old_id)?;
        self.load_svg(
            device,
            queue,
            bind_group_layout,
            svg_data,
            width,
            height,
            scale_factor,
            label,
        )
    }

    /// Gets the bind group for a texture.
    ///
    /// Returns `None` if the texture ID is invalid or is `TextureId::NONE`.
    /// Use the returned bind group with [`Compositor::render`](crate::Compositor::render)
    /// (passing it via [`RenderRequest`](crate::compositor::RenderRequest)).
    pub fn bind_group(&self, id: TextureId) -> Option<&wgpu::BindGroup> {
        self.bind_groups.get(&id.0)
    }

    /// Returns the dimensions (width, height) of a texture.
    ///
    /// Returns `None` if the texture ID is invalid or is `TextureId::NONE`.
    pub fn dimensions(&self, id: TextureId) -> Option<(u32, u32)> {
        self.textures
            .get(&id.0)
            .map(|t| (t.width, t.height))
            .or_else(|| self.foreign_dimensions(id))
            .or_else(|| self.canvas_dimensions(id))
    }

    /// Returns the GPU [`wgpu::TextureView`] backing `id` (covering managed
    /// textures, foreign textures, and [`GpuCanvas`](crate::GpuCanvas) targets).
    pub(crate) fn texture_view(&self, id: TextureId) -> Option<&wgpu::TextureView> {
        self.textures
            .get(&id.0)
            .map(|t| &t.view)
            .or_else(|| self.foreign.get(&id.0).map(Arc::as_ref))
            .or_else(|| self.canvas_texture_view(id))
    }

    /// Returns the number of loaded textures.
    pub fn len(&self) -> usize {
        self.textures.len()
    }

    /// Returns `true` if no textures have been loaded.
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty()
    }

    /// Returns information about a loaded texture.
    ///
    /// Returns `None` if the texture ID is invalid or is `TextureId::NONE`.
    pub fn get_info(&self, id: TextureId) -> Option<TextureInfo> {
        self.dimensions(id)
            .map(|(width, height)| TextureInfo { width, height })
    }

    /// Returns the cross-frame content stamp for `id`, enabling scene damage
    /// tracking to detect in-place [`update`](Self::update) / [`resize`](Self::resize)
    /// mutations as well as uncacheable foreign and frame-target textures.
    pub(crate) fn texture_stamp(&self, id: TextureId) -> TextureStamp {
        if id == TextureId::NONE {
            return TextureStamp::None;
        }
        if self.is_foreign(id) || self.is_frame_target(id) || self.is_canvas(id) {
            return TextureStamp::Dynamic;
        }
        match self.textures.get(&id.0) {
            Some(tex) => TextureStamp::Versioned {
                id: id.0,
                generation: tex.generation.load(Ordering::Relaxed),
            },
            None => TextureStamp::Dynamic,
        }
    }

    /// Returns a live watch handle for `id`'s content generation so cached
    /// layers can detect subsequent in-place mutations without re-borrowing
    /// `TextureManager`.
    pub(crate) fn texture_stamp_watch(&self, id: TextureId) -> TextureStampWatch {
        if id == TextureId::NONE {
            return TextureStampWatch::None;
        }
        if self.is_foreign(id) || self.is_frame_target(id) || self.is_canvas(id) {
            return TextureStampWatch::Dynamic;
        }
        match self.textures.get(&id.0) {
            Some(tex) => TextureStampWatch::Versioned {
                id: id.0,
                generation: tex.generation.load(Ordering::Relaxed),
                counter: Arc::clone(&tex.generation),
            },
            None => TextureStampWatch::Dynamic,
        }
    }

    /// Updates an existing texture with new pixel data.
    ///
    /// This is the recommended way to update textures every frame for
    /// visualizers, video playback, or dynamic content. Much faster than
    /// creating a new texture each frame.
    ///
    /// # Performance
    ///
    /// | Resolution | Time | Notes |
    /// |------------|------|-------|
    /// | 256×256 | ~30μs | Negligible |
    /// | 512×512 | ~80μs | Fine for 144 FPS |
    /// | 1024×1024 | ~250μs | Fine for 60 FPS |
    /// | 1920×1080 | ~500μs | Budget 3% at 60 FPS |
    ///
    /// # Errors
    ///
    /// - [`TextureError::InvalidId`] if the texture ID doesn't exist
    /// - [`TextureError::SizeMismatch`] if `pixels.len() != width * height * 4`
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Load once
    /// let tex = textures.load_rgba(&device, &queue, layout, 256, 256, &initial, None);
    ///
    /// // Update every frame
    /// loop {
    ///     generate_visualization(&mut pixels);
    ///     textures.update(&queue, tex, &pixels)?;
    ///     // render...
    /// }
    /// ```
    pub fn update(
        &self,
        queue: &wgpu::Queue,
        id: TextureId,
        pixels: &[u8],
    ) -> Result<(), TextureError> {
        let tex = self
            .textures
            .get(&id.0)
            .ok_or(TextureError::InvalidId(id))?;

        let bpp = format_bytes_per_pixel(tex.format);
        let expected = (tex.width * tex.height * bpp) as usize;
        if pixels.len() != expected {
            return Err(TextureError::SizeMismatch {
                expected,
                actual: pixels.len(),
            });
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(tex.width * bpp),
                rows_per_image: Some(tex.height),
            },
            wgpu::Extent3d {
                width: tex.width,
                height: tex.height,
                depth_or_array_layers: 1,
            },
        );

        // Regenerate mipmaps if the texture has them (Rgba8 SDR only;
        // HDR mipmaps require f32→f16 conversion not available from raw bytes)
        if tex.mip_levels > 1 && tex.format == wgpu::TextureFormat::Rgba8UnormSrgb {
            generate_mipmaps(
                queue,
                &tex.texture,
                tex.width,
                tex.height,
                pixels,
                tex.mip_levels,
            );
        }

        tex.generation.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Updates a rectangular region of an existing texture.
    ///
    /// More efficient than full update when only part changes. Perfect for:
    /// - Scrolling spectrograms (update one column at a time)
    /// - Partial video decode
    /// - Incremental drawing
    ///
    /// # Performance
    ///
    /// Updating a single column (1×256): ~5μs
    ///
    /// # Errors
    ///
    /// - [`TextureError::InvalidId`] if the texture ID doesn't exist
    /// - [`TextureError::RegionOutOfBounds`] if region exceeds texture dimensions
    /// - [`TextureError::SizeMismatch`] if `pixels.len() != width * height * 4`
    ///
    /// # Note
    ///
    /// Partial updates do NOT regenerate mipmaps. If the texture has mipmaps
    /// and you need them updated, call [`update`](Self::update) with the full
    /// pixel data after making your region updates.
    #[allow(clippy::too_many_arguments)]
    pub fn update_region(
        &self,
        queue: &wgpu::Queue,
        id: TextureId,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Result<(), TextureError> {
        let tex = self
            .textures
            .get(&id.0)
            .ok_or(TextureError::InvalidId(id))?;

        // Bounds check
        if x + width > tex.width || y + height > tex.height {
            return Err(TextureError::RegionOutOfBounds {
                x,
                y,
                width,
                height,
                tex_width: tex.width,
                tex_height: tex.height,
            });
        }

        let bpp = format_bytes_per_pixel(tex.format);
        let expected = width as usize * height as usize * bpp as usize;
        if pixels.len() != expected {
            return Err(TextureError::SizeMismatch {
                expected,
                actual: pixels.len(),
            });
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * bpp),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        tex.generation.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Updates a texture using a generator function.
    ///
    /// Convenience method that handles pixel buffer allocation internally.
    /// Useful for procedural updates without manual buffer management.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Animated noise
    /// textures.update_procedural(&queue, tex, |x, y| {
    ///     let t = time * 0.001;
    ///     let v = ((x as f32 * 0.1 + t).sin() * (y as f32 * 0.1 + t).cos() * 127.0 + 128.0) as u8;
    ///     [v, v, v, 255]
    /// })?;
    /// ```
    ///
    /// # Errors
    ///
    /// - [`TextureError::InvalidId`] if the texture ID doesn't exist
    pub fn update_procedural(
        &self,
        queue: &wgpu::Queue,
        id: TextureId,
        generator: impl Fn(u32, u32) -> [u8; 4],
    ) -> Result<(), TextureError> {
        let tex = self
            .textures
            .get(&id.0)
            .ok_or(TextureError::InvalidId(id))?;

        let mut pixels = Vec::with_capacity((tex.width * tex.height * 4) as usize);
        for y in 0..tex.height {
            for x in 0..tex.width {
                pixels.extend_from_slice(&generator(x, y));
            }
        }

        // Reuse update() for the actual write
        self.update(queue, id, &pixels)
    }

    /// Resizes a texture, discarding old content.
    ///
    /// Creates a new GPU texture with the new dimensions. The old texture
    /// is dropped. The TextureId remains valid but now points to a
    /// different-sized texture.
    ///
    /// # Use Case
    ///
    /// Window resize for render-to-texture scenarios.
    ///
    /// # Errors
    ///
    /// - [`TextureError::InvalidId`] if the texture ID doesn't exist
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        id: TextureId,
        new_width: u32,
        new_height: u32,
    ) -> Result<(), TextureError> {
        let old_tex = self
            .textures
            .get(&id.0)
            .ok_or(TextureError::InvalidId(id))?;

        let mip_levels = old_tex.mip_levels;
        let use_mipmaps = mip_levels > 1;
        let mipmaps = old_tex.mipmaps;
        let format = old_tex.format;
        let generation = Arc::clone(&old_tex.generation);

        // Recalculate mip levels for new size if mipmaps were enabled
        let new_mip_levels = if use_mipmaps {
            calculate_mip_levels(new_width, new_height)
        } else {
            1
        };

        // Create new texture with new dimensions (preserving original format)
        let texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("Resized Texture"),
                size: wgpu::Extent3d {
                    width: new_width,
                    height: new_height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: new_mip_levels,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
        )?;

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let sampler = self.sampler_for(mipmaps);

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Resized Texture Bind Group"),
            layout: bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });

        // Bump the shared generation handle so any cached layer referencing
        // this TextureId invalidates on the next frame.
        generation.fetch_add(1, Ordering::Relaxed);

        // Replace old texture
        self.textures.insert(
            id.0,
            ManagedTexture {
                texture,
                view,
                width: new_width,
                height: new_height,
                mip_levels: new_mip_levels,
                mipmaps,
                format,
                generation,
            },
        );
        self.bind_groups.insert(id.0, bind_group);

        Ok(())
    }

    /// Removes a texture, freeing GPU memory.
    ///
    /// The TextureId becomes invalid after this call.
    ///
    /// # Errors
    ///
    /// - [`TextureError::InvalidId`] if the texture ID doesn't exist
    pub fn remove(&mut self, id: TextureId) -> Result<(), TextureError> {
        let Some(removed) = self.textures.remove(&id.0) else {
            return Err(TextureError::InvalidId(id));
        };
        removed.generation.fetch_add(1, Ordering::Relaxed);
        self.bind_groups.remove(&id.0);
        #[cfg(feature = "svg")]
        {
            self.svg_cache.retain(|_, entry| entry.texture != id);
            if self
                .svg_atlas
                .as_ref()
                .is_some_and(|atlas| atlas.texture_id == id)
            {
                self.svg_atlas = None;
            }
        }
        #[cfg(feature = "raster-images")]
        {
            self.raster_cache.retain(|_, entry| entry.texture != id);
            let mut orphaned = Vec::new();
            self.animated_variants.retain(|&(base_id, ..), entry| {
                if entry.texture == id {
                    false
                } else if base_id == id.0 {
                    orphaned.push(entry.texture);
                    false
                } else {
                    true
                }
            });
            for tex_id in orphaned {
                if let Some(removed) = self.textures.remove(&tex_id.0) {
                    removed.generation.fetch_add(1, Ordering::Relaxed);
                }
                self.bind_groups.remove(&tex_id.0);
                self.animated.remove(&tex_id.0);
            }
        }
        self.animated.remove(&id.0);
        Ok(())
    }

    // =========================================================================
    // Animated Textures (GIF, APNG, animated WebP, and procedural sequences)
    // =========================================================================

    /// Creates an animated texture from pre-decoded or procedural RGBA8 frames.
    ///
    /// Returns a standard [`TextureId`] usable anywhere a static texture is
    /// accepted (`View::image`, `QuadInstance::with_texture`, clipped layers,
    /// masks, etc.). Call [`advance_animated_textures`](Self::advance_animated_textures)
    /// (or let `Renderer::resolve_images` tick automatically) to advance frames;
    /// GPU uploads occur only when the active frame index changes.
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::TooLarge`] if dimensions exceed device limits or
    /// [`TextureError::SizeMismatch`] / [`TextureError::Decode`] if frame data
    /// is invalid.
    pub fn create_animated_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        data: AnimatedImageData,
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        let (width, height) = data.dimensions();
        let first_pixels = data
            .frames()
            .first()
            .ok_or_else(|| TextureError::Decode("animated image has no frames".into()))?
            .pixels
            .as_slice();
        let id = self.load_rgba_with_options(
            device,
            queue,
            bind_group_layout,
            width,
            height,
            first_pixels,
            label.or(Some("Animated texture")),
            TextureOptions {
                mipmaps: Mipmaps::None,
            },
        )?;
        self.animated
            .insert(id.0, animated::AnimatedTextureState::new(data, false));
        Ok(id)
    }

    /// Loads an animated image (GIF, APNG, or animated WebP) from encoded
    /// bytes and returns a managed [`TextureId`].
    ///
    /// Static images (1 frame) also succeed cleanly and return a standard
    /// texture without registering unnecessary animation state.
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the bytes cannot be decoded or
    /// [`TextureError::TooLarge`] if dimensions exceed device limits.
    #[cfg(feature = "raster-images")]
    pub fn load_animated_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        let data = decode_animated_image(bytes)?;
        let max_side = allocate::max_texture_side(device);
        let longest = data.width().max(data.height());
        let data = if longest > max_side {
            self.shrunk_images += 1;
            data.downscale_all_frames(max_side)
        } else {
            data
        };
        if !data.is_animated() {
            let (w, h) = data.dimensions();
            let first = data
                .frames()
                .first()
                .ok_or_else(|| TextureError::Decode("empty image".into()))?;
            return self.load_rgba_with_options(
                device,
                queue,
                bind_group_layout,
                w,
                h,
                &first.pixels,
                label.or(Some("Image")),
                TextureOptions::default(),
            );
        }
        self.create_animated_rgba(device, queue, bind_group_layout, data, label)
    }

    /// Advances every active animated texture by `dt`, uploading only textures
    /// whose displayed frame index changed. Returns `true` if at least one
    /// GPU texture was updated.
    pub fn advance_animated_textures(
        &mut self,
        queue: &wgpu::Queue,
        dt: std::time::Duration,
    ) -> bool {
        if self.animated.is_empty() {
            return false;
        }
        let mut changed_ids = Vec::new();
        for (&raw_id, state) in &mut self.animated {
            if state.advance(dt) {
                changed_ids.push(raw_id);
            }
        }
        let mut uploaded = false;
        for raw_id in changed_ids {
            if let Some(state) = self.animated.get(&raw_id)
                && self
                    .update(queue, TextureId(raw_id), state.current_pixels())
                    .is_ok()
            {
                uploaded = true;
            }
        }
        uploaded
    }

    /// Returns the shortest remaining duration until any active animated
    /// texture needs to advance to its next frame, or `None` if all animations
    /// are paused, finished, overridden, or under reduced motion.
    ///
    /// Feed this into `ControlFlow::WaitUntil` or `FramePacer::decide`
    /// (`external_deadline`) so a 10 FPS GIF sleeps cleanly between frames
    /// instead of waking at monitor refresh rate.
    pub fn next_animated_texture_wake(&self) -> Option<std::time::Duration> {
        self.animated
            .values()
            .filter_map(animated::AnimatedTextureState::time_until_next_frame)
            .min()
    }

    /// Returns `true` if any active animated texture is currently playing and
    /// will advance on a future frame.
    pub fn has_active_animated_textures(&self) -> bool {
        self.next_animated_texture_wake().is_some()
    }

    /// Pauses or resumes an animated texture. Resuming a finished finite
    /// animation restarts it from frame 0. Returns `false` if `id` is not an
    /// animated texture.
    pub fn set_animated_playing(&mut self, id: TextureId, playing: bool) -> bool {
        let Some(state) = self.animated.get_mut(&id.0) else {
            return false;
        };
        state.set_playing(playing);
        true
    }

    /// Overrides the [`LoopMode`] of an animated texture. Returns `false` if
    /// `id` is not an animated texture.
    pub fn set_animated_loop_mode(&mut self, id: TextureId, mode: LoopMode) -> bool {
        let Some(state) = self.animated.get_mut(&id.0) else {
            return false;
        };
        state.set_loop_mode(mode);
        true
    }

    /// Sets the playback speed multiplier (`1.0` = real time, `2.0` = double
    /// speed, `0.0` = frozen) for an animated texture. Returns `false` if `id`
    /// is not an animated texture.
    pub fn set_animated_speed(&mut self, id: TextureId, speed: f32) -> bool {
        let Some(state) = self.animated.get_mut(&id.0) else {
            return false;
        };
        state.set_speed(speed);
        true
    }

    /// Pins an animated texture to an explicit frame (`Some(index)`, clamped to
    /// `0..frame_count`) or returns it to timed playback (`None`), uploading
    /// immediately if the displayed frame changed.
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::InvalidId`] if `id` is not a managed animated
    /// texture.
    pub fn set_animated_frame(
        &mut self,
        queue: &wgpu::Queue,
        id: TextureId,
        frame: Option<usize>,
    ) -> Result<bool, TextureError> {
        let Some(state) = self.animated.get_mut(&id.0) else {
            return Err(TextureError::InvalidId(id));
        };
        let changed = state.set_frame_override(frame);
        if changed && let Some(state) = self.animated.get(&id.0) {
            self.update(queue, id, state.current_pixels())?;
        }
        Ok(changed)
    }

    /// Returns a read-only playback snapshot for an animated texture, or `None`
    /// if `id` is static or unknown.
    pub fn animated_texture_info(&self, id: TextureId) -> Option<AnimatedTextureInfo> {
        self.animated
            .get(&id.0)
            .map(animated::AnimatedTextureState::info)
    }

    /// Marks all `raster_cache`-owned animated textures inactive at the start
    /// of a `resolve_images` pass; views referencing them re-activate them.
    pub(crate) fn begin_cached_animated_pass(&mut self) {
        for state in self.animated.values_mut() {
            if state.cached_raster {
                state.active_this_pass = false;
            }
        }
    }

    /// Resolves a cached animated raster texture for a view's `(playing,
    /// loop_mode)` controls. Default playback (`playing == true &&
    /// loop_mode.is_none()`) reuses `base_id` directly; non-default playback
    /// uses a lightweight variant texture sharing the same `Arc<[AnimatedFrame]>`
    /// buffers so paused thumbnails and distinct loop-mode views never clobber
    /// each other.
    #[cfg(feature = "raster-images")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn resolve_cached_animated_view(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        base_id: TextureId,
        playing: bool,
        loop_mode: Option<LoopMode>,
    ) -> TextureId {
        let is_cached_animated = self
            .animated
            .get(&base_id.0)
            .is_some_and(|state| state.cached_raster);
        if !is_cached_animated {
            return base_id;
        }
        if playing && loop_mode.is_none() {
            if let Some(state) = self.animated.get_mut(&base_id.0) {
                state.active_this_pass = true;
                state.sync_view_controls(true, None);
            }
            return base_id;
        }

        let key = (base_id.0, playing, loop_mode);
        if let Some(entry) = self.animated_variants.get_mut(&key) {
            entry.last_used = self.image_pass;
            let variant_id = entry.texture;
            if let Some(state) = self.animated.get_mut(&variant_id.0) {
                state.active_this_pass = true;
            }
            return variant_id;
        }

        let Some(base_state) = self.animated.get(&base_id.0) else {
            return base_id;
        };
        let (width, height) = base_state.dimensions();
        let variant_state = base_state.spawn_variant(playing, loop_mode);
        let first_pixels = variant_state.frame_zero_pixels().to_vec();
        let gpu_bytes = mip_chain_bytes(width, height, 1);

        let Ok(variant_id) = self.load_rgba_with_options(
            device,
            queue,
            bind_group_layout,
            width,
            height,
            &first_pixels,
            Some("Animated raster variant"),
            TextureOptions {
                mipmaps: Mipmaps::None,
            },
        ) else {
            return base_id;
        };

        self.animated.insert(variant_id.0, variant_state);
        self.animated_variants.insert(
            key,
            ImageCacheEntry {
                texture: variant_id,
                bytes: gpu_bytes,
                last_used: self.image_pass,
            },
        );
        variant_id
    }

    /// Syncs `reduce_motion` without advancing wall-clock time (used by
    /// deterministic `HeadlessContext::resolve_images`).
    pub(crate) fn sync_reduced_motion_animated(
        &mut self,
        queue: &wgpu::Queue,
        reduce_motion: bool,
    ) {
        let mut changed = Vec::new();
        for (&raw_id, state) in &mut self.animated {
            if state.cached_raster && state.set_reduced_motion(reduce_motion) {
                changed.push(raw_id);
            }
        }
        for raw_id in changed {
            if let Some(state) = self.animated.get(&raw_id) {
                let _ = self.update(queue, TextureId(raw_id), state.current_pixels());
            }
        }
    }

    /// Automatically ticks active animated textures by clamped wall-clock time
    /// since the previous resolve pass, syncing `reduce_motion` first.
    pub(crate) fn tick_animated_textures(&mut self, queue: &wgpu::Queue, reduce_motion: bool) {
        self.sync_reduced_motion_animated(queue, reduce_motion);
        if self.animated.is_empty() {
            self.last_animated_tick = None;
            return;
        }
        let now = web_time::Instant::now();
        let dt = match self.last_animated_tick.replace(now) {
            Some(prev) => now
                .saturating_duration_since(prev)
                .min(animated::MAX_ANIMATED_TICK_DT),
            None => std::time::Duration::ZERO,
        };
        if !dt.is_zero() {
            self.advance_animated_textures(queue, dt);
        }
    }
}

/// Information about a loaded texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextureInfo {
    /// Texture width in pixels.
    pub width: u32,
    /// Texture height in pixels.
    pub height: u32,
}

/// The full mip chain a `width × height` texture can hold: down to a 1×1
/// level along the longer side.
pub(crate) fn calculate_mip_levels(width: u32, height: u32) -> u32 {
    (width.max(height) as f32).log2().floor() as u32 + 1
}

/// Texels of a `width × height` texture with `mip_levels` levels: each level
/// halves both dimensions (never below one texel), so a full chain holds
/// about a third more than the base level.
pub(crate) fn mip_chain_texels(width: u32, height: u32, mip_levels: u32) -> u64 {
    (0..mip_levels)
        .map(|level| {
            let w = u64::from((width >> level).max(1));
            let h = u64::from((height >> level).max(1));
            w * h
        })
        .sum()
}

/// GPU bytes of an RGBA8 texture with `mip_levels` levels.
#[cfg(feature = "raster-images")]
fn mip_chain_bytes(width: u32, height: u32, mip_levels: u32) -> u64 {
    mip_chain_texels(width, height, mip_levels) * 4
}

/// Returns bytes per pixel for uncompressed texture formats.
///
/// Used for size calculations in update/upload operations.
fn format_bytes_per_pixel(format: wgpu::TextureFormat) -> u32 {
    match format {
        wgpu::TextureFormat::Rgba16Float => 8,
        _ => 4,
    }
}

/// Downsamples an RGBA8 image by half along each axis (clamped to >= 1) via a
/// rounded 2×2 box average. Used for mipmap chain generation with no dependency
/// on external image codecs.
fn downsample_rgba8_half(src: &[u8], width: u32, height: u32) -> (Vec<u8>, u32, u32) {
    let dst_w = (width / 2).max(1);
    let dst_h = (height / 2).max(1);
    let mut dst = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    for dy in 0..dst_h {
        let sy0 = (dy * 2).min(height.saturating_sub(1));
        let sy1 = (sy0 + 1).min(height.saturating_sub(1));
        for dx in 0..dst_w {
            let sx0 = (dx * 2).min(width.saturating_sub(1));
            let sx1 = (sx0 + 1).min(width.saturating_sub(1));
            let mut sum = [0u32; 4];
            for sy in [sy0, sy1] {
                for sx in [sx0, sx1] {
                    let base = ((sy as usize) * (width as usize) + (sx as usize)) * 4;
                    if let Some(px) = src.get(base..base + 4) {
                        sum[0] += u32::from(px[0]);
                        sum[1] += u32::from(px[1]);
                        sum[2] += u32::from(px[2]);
                        sum[3] += u32::from(px[3]);
                    }
                }
            }
            let dst_base = ((dy as usize) * (dst_w as usize) + (dx as usize)) * 4;
            if let Some(out) = dst.get_mut(dst_base..dst_base + 4) {
                out[0] = ((sum[0] + 2) / 4) as u8;
                out[1] = ((sum[1] + 2) / 4) as u8;
                out[2] = ((sum[2] + 2) / 4) as u8;
                out[3] = ((sum[3] + 2) / 4) as u8;
            }
        }
    }
    (dst, dst_w, dst_h)
}

/// Fuzzing & regression-corpus entry point for the pure-CPU RGBA8 2×2 mipmap
/// downsampler.
#[doc(hidden)]
pub fn fuzz_downsample_rgba8_half(src: &[u8], width: u32, height: u32) -> (Vec<u8>, u32, u32) {
    downsample_rgba8_half(src, width, height)
}

fn generate_mipmaps(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    base_pixels: &[u8],
    mip_levels: u32,
) {
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if base_pixels.len() != expected || width == 0 || height == 0 {
        return; // Invalid pixel data, skip mipmap generation
    }

    let mut cur_pixels = base_pixels.to_vec();
    let mut cur_w = width;
    let mut cur_h = height;

    for level in 1..mip_levels {
        let (next_pixels, new_width, new_height) = downsample_rgba8_half(&cur_pixels, cur_w, cur_h);
        cur_pixels = next_pixels;
        cur_w = new_width;
        cur_h = new_height;

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &cur_pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(new_width * 4),
                rows_per_image: Some(new_height),
            },
            wgpu::Extent3d {
                width: new_width,
                height: new_height,
                depth_or_array_layers: 1,
            },
        );
    }
}

// =============================================================================
// SVG RASTERIZATION
// =============================================================================

/// Rasterizes SVG data to RGBA pixels at the given logical size and scale factor.
///
/// This is a pure function with no GPU dependencies — it can be used standalone
/// for testing or batch processing.
///
/// # Returns
///
/// RGBA pixel data with dimensions `(width * scale_factor) × (height * scale_factor)`.
#[cfg(feature = "svg")]
fn rasterize_svg(
    svg_data: &[u8],
    width: u32,
    height: u32,
    scale_factor: f32,
) -> Result<Vec<u8>, TextureError> {
    use resvg::usvg;

    let tree = usvg::Tree::from_data(svg_data, &usvg::Options::default())
        .map_err(|e| TextureError::Decode(format!("SVG parse error: {e}")))?;

    let physical_w = (width as f32 * scale_factor).ceil() as u32;
    let physical_h = (height as f32 * scale_factor).ceil() as u32;

    if physical_w == 0 || physical_h == 0 {
        return Err(TextureError::Decode("SVG rasterize size is zero".into()));
    }

    let mut pixmap = resvg::tiny_skia::Pixmap::new(physical_w, physical_h)
        .ok_or_else(|| TextureError::Decode("Failed to create pixmap".into()))?;

    let svg_size = tree.size();
    let scale_x = physical_w as f32 / svg_size.width();
    let scale_y = physical_h as f32 / svg_size.height();
    let transform = resvg::tiny_skia::Transform::from_scale(scale_x, scale_y);

    resvg::render(&tree, transform, &mut pixmap.as_mut());

    Ok(pixmap.data().to_vec())
}

/// Rasterizes SVG data to premultiplied RGBA pixels, then converts to straight alpha.
///
/// `resvg` outputs premultiplied alpha. GPU textures with `Rgba8UnormSrgb` expect
/// straight alpha, so we un-premultiply here.
#[cfg(feature = "svg")]
pub fn rasterize_svg_to_straight_alpha(
    svg_data: &[u8],
    width: u32,
    height: u32,
    scale_factor: f32,
) -> Result<Vec<u8>, TextureError> {
    let mut pixels = rasterize_svg(svg_data, width, height, scale_factor)?;

    // resvg outputs premultiplied RGBA. Un-premultiply for GPU texture upload.
    for [r, g, b, a] in pixels.as_chunks_mut::<4>().0 {
        if *a > 0 && *a < 255 {
            let a_f = *a as f32 / 255.0;
            *r = (*r as f32 / a_f).min(255.0) as u8;
            *g = (*g as f32 / a_f).min(255.0) as u8;
            *b = (*b as f32 / a_f).min(255.0) as u8;
        }
    }

    Ok(pixels)
}
