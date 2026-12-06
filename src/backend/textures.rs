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
#[cfg(feature = "hdr")]
use super::raster_decode::fit_float_to_side;
use super::raster_decode::{
    RasterDecoder, decode_rgba, demanded_longest_edge, downscale_to_step, fit_to_side, ladder_step,
    mip_policy,
};
use crate::api::{ImageFit, TextureId};
use crate::cache_budget::{Stamped, evict_unused};

mod foreign;
mod frame_targets;

/// Texture loading and update errors.
#[derive(Debug, thiserror::Error)]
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
pub struct TextureOptions {
    /// How the texture uses a mip chain.
    ///
    /// Recommended for textures displayed at varying sizes (album art with
    /// beat pulse, zoomable UIs, etc.).
    pub mipmaps: Mipmaps,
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
    /// Decoded raster images keyed by content hash. A bitmap is
    /// size-independent, so one mipmapped texture serves every display size.
    /// Bounded by [`raster_cache_budget`](Self::set_raster_cache_budget)
    /// under the same stale-only LRU rule as `svg_cache`.
    raster_cache: HashMap<(u64, u32, Mipmaps), ImageCacheEntry>,
    /// Eviction threshold for `raster_cache` in bytes.
    raster_cache_budget: u64,
    /// Intrinsic pixel dimensions per raster content hash, learned from the
    /// first decode. They are what lets a later pass pick the ladder step
    /// before it looks the texture up, and they outlive the textures they
    /// describe — a re-decode needs the dimensions, not the pixels.
    raster_intrinsics: HashMap<u64, (u32, u32)>,
    /// How to get the host to draw a frame once a deferred decode lands.
    /// Absent means every decode runs inline — see
    /// [`raster_decode`](super::raster_decode).
    raster_waker: Option<RedrawWaker>,
    /// Spawned on the first decode that would otherwise block, so an app
    /// that shows no images owns no decode threads.
    raster_decoder: Option<RasterDecoder>,
    /// Monotonic image-resolve-pass counter, advanced by
    /// [`finish_image_resolve`](Self::finish_image_resolve). Cache hits stamp
    /// their entry with the current value, which is what protects them from
    /// eviction within the pass.
    image_pass: u64,
    /// Views of textures another renderer owns, by id (shared with
    /// `textures`). See [`register_foreign`](Self::register_foreign).
    foreign: HashMap<u32, Arc<wgpu::TextureView>>,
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
}

/// A cached image texture with LRU bookkeeping.
struct ImageCacheEntry {
    texture: TextureId,
    /// GPU size of the texture, mip chain included.
    bytes: u64,
    /// The resolve pass that last requested this entry.
    last_used: u64,
}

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

/// Default [`raster_cache`](TextureManager) eviction budget. One photo is
/// tens of megabytes where an icon is tens of kilobytes (a 12 MP image is
/// 48 MB before its mip chain), so this holds a few no-longer-displayed
/// photos without letting a browsed album pin VRAM forever.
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
    /// Monotonic counter incremented on in-place uploads and resizes so
    /// partial redraw tracking detects pixel changes behind a stable `TextureId`.
    generation: AtomicU64,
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
            raster_cache: HashMap::new(),
            raster_cache_budget: RASTER_CACHE_DEFAULT_BUDGET,
            raster_intrinsics: HashMap::new(),
            raster_waker: None,
            raster_decoder: None,
            image_pass: 0,
            foreign: HashMap::new(),
            frame_target_ids: Vec::new(),
            frame_targets_bound: 0,
            failed_images: 0,
            shrunk_images: 0,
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
    /// Returns a [`TextureId`] that can be used in [`QuadInstance::with_texture`]
    /// or via the style builder.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout from [`SdfPipeline::texture_bind_group_layout`]
    /// * `bytes` - PNG image data
    /// * `label` - Optional debug label for the texture
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data is invalid.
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
    /// * `bind_group_layout` - The texture bind group layout from [`SdfPipeline::texture_bind_group_layout`]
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
                generation: AtomicU64::new(1),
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
    /// * `bind_group_layout` - The texture bind group layout from [`SdfPipeline::texture_bind_group_layout`]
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
    /// * `bind_group_layout` - The texture bind group layout from [`SdfPipeline::texture_bind_group_layout`]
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
        self.raster_waker = Some(wake);
    }

    /// Resolves a raster source to a texture sized for `box_size`, decoding
    /// off-thread when a redraw waker is installed.
    ///
    /// Returns `None` while a decode is in flight — the view renders without
    /// a texture for those frames — and also once a source has been found
    /// undecodable, so doomed bytes are attempted once rather than every
    /// frame. With no waker installed this blocks and always resolves, which
    /// is what [`load_raster_cached`](Self::load_raster_cached) does.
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
            if let Some(entry) = self.raster_cache.get_mut(&(content_hash, step, mipmaps)) {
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
        let deferred = self
            .raster_decoder
            .as_mut()
            .map_or(0, |decoder| decoder.take_new_failures());
        std::mem::take(&mut self.failed_images) + deferred
    }

    /// Uploads every deferred decode that finished since the last call.
    ///
    /// Runs at the top of an image resolve pass, so pixels that landed while
    /// the last frame was in flight are on the GPU before this frame's views
    /// look for them.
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
                Some("Raster image"),
                TextureOptions {
                    mipmaps: decoded.mipmaps,
                },
            );
            match uploaded {
                Ok(id) => {
                    self.insert_raster_entry(decoded.hash, decoded.step, decoded.mipmaps, id);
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
    fn insert_raster_entry(
        &mut self,
        content_hash: u64,
        step: u32,
        mipmaps: Mipmaps,
        id: TextureId,
    ) {
        let bytes = self
            .textures
            .get(&id.0)
            .map_or(0, |t| mip_chain_bytes(t.width, t.height, t.mip_levels));
        self.raster_cache.insert(
            (content_hash, step, mipmaps),
            ImageCacheEntry {
                texture: id,
                bytes,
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
            if let Some(entry) = self.raster_cache.get_mut(&(content_hash, step, mipmaps)) {
                entry.last_used = self.image_pass;
                self.shrunk_images += usize::from(needed > max_side as f32);
                return Ok(entry.texture);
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
            self.textures.remove(&entry.texture.0);
            self.bind_groups.remove(&entry.texture.0);
        }
        for entry in evict_unused(
            &mut self.raster_cache,
            self.image_pass,
            self.raster_cache_budget,
        ) {
            self.textures.remove(&entry.texture.0);
            self.bind_groups.remove(&entry.texture.0);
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
        self.image_pass += 1;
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
    /// Use the returned bind group with [`Compositor::render`] or
    /// [`Compositor::render_with_backdrop`].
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
        if self.is_foreign(id) || self.is_frame_target(id) {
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
        let next_generation = old_tex.generation.load(Ordering::Relaxed).wrapping_add(1);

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
                generation: AtomicU64::new(next_generation),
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
        if self.textures.remove(&id.0).is_none() {
            return Err(TextureError::InvalidId(id));
        }
        self.bind_groups.remove(&id.0);
        #[cfg(feature = "svg")]
        self.svg_cache.retain(|_, entry| entry.texture != id);
        self.raster_cache.retain(|_, entry| entry.texture != id);
        Ok(())
    }
}

/// Information about a loaded texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// Generates mipmaps for a texture using CPU-side image resizing.
///
/// Every level is exactly a halving, so the box average `thumbnail` performs
/// is a 2x2 mean — the filter the hardware would use, without the ringing a
/// windowed sinc adds at that ratio, and 3.1x cheaper (`benches/raster_image.rs`).
fn generate_mipmaps(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    base_pixels: &[u8],
    mip_levels: u32,
) {
    use image::RgbaImage;

    let Some(mut current) = RgbaImage::from_raw(width, height, base_pixels.to_vec()) else {
        return; // Invalid pixel data, skip mipmap generation
    };

    for level in 1..mip_levels {
        let new_width = (current.width() / 2).max(1);
        let new_height = (current.height() / 2).max(1);

        current = image::imageops::thumbnail(&current, new_width, new_height);

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &current,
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

// =============================================================================
// STREAMING TEXTURE (Double-Buffered)
// =============================================================================

/// A double-buffered texture for high-frequency 4K+ updates.
///
/// Uses two GPU textures internally, alternating between them each frame
/// to prevent GPU stalls during upload. When you call [`update`](Self::update),
/// data is written to the back buffer while the GPU reads from the front buffer,
/// then the buffers are swapped.
///
/// # When to Use
///
/// Use `StreamingTexture` instead of [`TextureManager::update`] when:
/// - Updating 4K+ textures at 144+ FPS (single buffer causes ~4ms stalls)
/// - Video playback where consistent frame timing is critical
/// - Real-time camera feeds or screen capture
///
/// # Example
///
/// ```ignore
/// let streaming = StreamingTexture::new(&device, layout, 3840, 2160, Some("4K Video"));
///
/// // Each frame
/// video_decoder.decode_frame(&mut pixels);
/// streaming.update(&queue, &pixels)?;
///
/// // Use streaming.bind_group() when rendering
/// ```
///
/// # Memory
///
/// Uses 2× the memory of a single texture (two full copies on GPU).
pub struct StreamingTexture {
    textures: [wgpu::Texture; 2],
    /// Views stored for potential custom descriptors in future.
    #[allow(dead_code)]
    views: [wgpu::TextureView; 2],
    bind_groups: [wgpu::BindGroup; 2],
    current: usize,
    width: u32,
    height: u32,
}

impl StreamingTexture {
    /// Creates a new double-buffered streaming texture.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `bind_group_layout` - The texture bind group layout from [`SdfPipeline::texture_bind_group_layout`]
    /// * `width` - Texture width in pixels
    /// * `height` - Texture height in pixels
    /// * `label` - Optional debug label
    pub fn new(
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        label: Option<&str>,
    ) -> Result<Self, TextureError> {
        let create_texture = |suffix: &str| {
            let label_str = label.map(|l| format!("{} {}", l, suffix));
            allocate::texture(
                device,
                &wgpu::TextureDescriptor {
                    label: label_str.as_deref(),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8UnormSrgb,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
            )
        };

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("StreamingTexture Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let tex_a = create_texture("A")?;
        let tex_b = create_texture("B")?;
        let view_a = tex_a.create_view(&wgpu::TextureViewDescriptor::default());
        let view_b = tex_b.create_view(&wgpu::TextureViewDescriptor::default());

        let create_bind_group = |view: &wgpu::TextureView, suffix: &str| {
            let label_str = label.map(|l| format!("{} BindGroup {}", l, suffix));
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: label_str.as_deref(),
                layout: bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            })
        };

        let bind_group_a = create_bind_group(&view_a, "A");
        let bind_group_b = create_bind_group(&view_b, "B");

        Ok(Self {
            textures: [tex_a, tex_b],
            views: [view_a, view_b],
            bind_groups: [bind_group_a, bind_group_b],
            current: 0,
            width,
            height,
        })
    }

    /// Updates the back buffer and swaps it to front.
    ///
    /// The GPU continues reading from the previous front buffer while
    /// we upload to the back buffer, preventing stalls.
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::SizeMismatch`] if `pixels.len() != width * height * 4`.
    pub fn update(&mut self, queue: &wgpu::Queue, pixels: &[u8]) -> Result<(), TextureError> {
        let expected = self.width as usize * self.height as usize * 4;
        if pixels.len() != expected {
            return Err(TextureError::SizeMismatch {
                expected,
                actual: pixels.len(),
            });
        }

        // Write to back buffer
        let back = 1 - self.current;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.textures[back],
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.width * 4),
                rows_per_image: Some(self.height),
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );

        // Swap buffers
        self.current = back;
        Ok(())
    }

    /// Returns the bind group for the current front buffer.
    ///
    /// Use this when rendering to read from the most recently updated texture.
    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_groups[self.current]
    }

    /// Returns (width, height) of the texture.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Returns the width of the texture in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Returns the height of the texture in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }
}

// =============================================================================
// TEXTURE ARRAY
// =============================================================================

/// A texture array that packs multiple same-sized textures into layers.
///
/// Reduces bind group switches when rendering many different textures.
/// All textures in the array must have the same dimensions.
///
/// # When to Use
///
/// Use `TextureArray` when rendering 100+ different textures per frame:
/// - Tile-based games (terrain tiles, item icons)
/// - Icon grids (file browsers, emoji pickers)
/// - Sprite sheets where each sprite needs independent control
///
/// # Example
///
/// ```ignore
/// // Create array for up to 256 32×32 icons
/// let mut icons = TextureArray::new(&device, layout, 32, 32, 256, Some("Icons"));
///
/// // Load icons
/// let sword = icons.add(&queue, &sword_pixels)?;
/// let shield = icons.add(&queue, &shield_pixels)?;
///
/// // Render with single bind group bound for all icons
/// for item in inventory {
///     quads.push(QuadInstance::new()
///         .at(item.x, item.y)
///         .size(32.0, 32.0)
///         .with_texture_layer(item.icon_layer, 1.0));
/// }
/// ```
///
/// # Shader Integration
///
/// The shader must use `texture_2d_array` instead of `texture_2d`:
/// ```wgsl
/// @group(2) @binding(0) var texture_array: texture_2d_array<f32>;
/// let color = textureSample(texture_array, sampler, uv, layer);
/// ```
pub struct TextureArray {
    texture: wgpu::Texture,
    #[allow(dead_code)]
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
    layer_count: u32,
    max_layers: u32,
}

impl TextureArray {
    /// Creates a new texture array.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `bind_group_layout` - The texture array bind group layout
    /// * `width` - Width of each texture in the array
    /// * `height` - Height of each texture in the array
    /// * `max_layers` - Maximum number of textures the array can hold
    /// * `label` - Optional debug label
    ///
    /// # Note
    ///
    /// Requires a bind group layout with `texture_2d_array` view dimension.
    pub fn new(
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        max_layers: u32,
        label: Option<&str>,
    ) -> Result<Self, TextureError> {
        let texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
                label,
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: max_layers,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
        )?;

        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("TextureArray Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let label_str = label.map(|l| format!("{} BindGroup", l));
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: label_str.as_deref(),
            layout: bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        Ok(Self {
            texture,
            view,
            bind_group,
            width,
            height,
            layer_count: 0,
            max_layers,
        })
    }

    /// Adds a texture to the array, returning its layer index.
    ///
    /// # Errors
    ///
    /// - [`TextureError::ArrayFull`] if the array has reached max_layers
    /// - [`TextureError::SizeMismatch`] if pixel data size is wrong
    pub fn add(&mut self, queue: &wgpu::Queue, pixels: &[u8]) -> Result<u32, TextureError> {
        if self.layer_count >= self.max_layers {
            return Err(TextureError::ArrayFull {
                max_layers: self.max_layers,
            });
        }

        let expected = self.width as usize * self.height as usize * 4;
        if pixels.len() != expected {
            return Err(TextureError::SizeMismatch {
                expected,
                actual: pixels.len(),
            });
        }

        let layer = self.layer_count;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.width * 4),
                rows_per_image: Some(self.height),
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );

        self.layer_count += 1;
        Ok(layer)
    }

    /// Updates an existing layer in the array.
    ///
    /// # Errors
    ///
    /// - [`TextureError::InvalidLayer`] if the layer index is out of range
    /// - [`TextureError::SizeMismatch`] if pixel data size is wrong
    pub fn update_layer(
        &self,
        queue: &wgpu::Queue,
        layer: u32,
        pixels: &[u8],
    ) -> Result<(), TextureError> {
        if layer >= self.layer_count {
            return Err(TextureError::InvalidLayer {
                layer,
                count: self.layer_count,
            });
        }

        let expected = self.width as usize * self.height as usize * 4;
        if pixels.len() != expected {
            return Err(TextureError::SizeMismatch {
                expected,
                actual: pixels.len(),
            });
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.width * 4),
                rows_per_image: Some(self.height),
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );

        Ok(())
    }

    /// Returns the single bind group for all textures in the array.
    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    /// Returns the number of textures currently in the array.
    pub fn len(&self) -> u32 {
        self.layer_count
    }

    /// Returns true if no textures have been added.
    pub fn is_empty(&self) -> bool {
        self.layer_count == 0
    }

    /// Returns the maximum number of layers this array can hold.
    pub fn capacity(&self) -> u32 {
        self.max_layers
    }

    /// Returns (width, height) of each texture in the array.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

// =============================================================================
// COMPRESSED TEXTURE FORMATS
// =============================================================================

/// GPU-compressed texture format.
///
/// Compressed textures use 4× less memory and bandwidth than RGBA8.
/// Different formats are supported on different platforms:
///
/// | Format | Platforms | Quality |
/// |--------|-----------|---------|
/// | BC1 | Windows, Linux, macOS | Low (no alpha) |
/// | BC3 | Windows, Linux, macOS | Medium |
/// | BC7 | Modern desktop | High |
/// | ASTC 4×4 | iOS, modern Android | High |
/// | ETC2 | Android, WebGL | Medium |
///
/// # Workflow
///
/// 1. Pre-compress textures during build with tools like `texconv`, `astcenc`, or `basisu`
/// 2. Check [`is_supported`](Self::is_supported) at runtime
/// 3. Load with [`TextureManager::load_compressed`]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CompressedFormat {
    /// BC1 (DXT1) - 4:1 compression, 1-bit alpha. Desktop only.
    Bc1,
    /// BC3 (DXT5) - 4:1 compression, full alpha. Desktop only.
    Bc3,
    /// BC7 - 4:1 compression, highest quality. Modern desktop (DX11+).
    Bc7,
    /// ASTC 4×4 block - 4:1 compression. Mobile (iOS, modern Android).
    Astc4x4,
    /// ETC2 RGB - 4:1 compression. Mobile (Android, WebGL).
    Etc2,
}

impl CompressedFormat {
    /// Returns the wgpu texture format for this compression type.
    pub fn wgpu_format(self) -> wgpu::TextureFormat {
        match self {
            Self::Bc1 => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
            Self::Bc3 => wgpu::TextureFormat::Bc3RgbaUnormSrgb,
            Self::Bc7 => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
            Self::Astc4x4 => wgpu::TextureFormat::Astc {
                block: wgpu::AstcBlock::B4x4,
                channel: wgpu::AstcChannel::UnormSrgb,
            },
            Self::Etc2 => wgpu::TextureFormat::Etc2Rgb8UnormSrgb,
        }
    }

    /// Returns the block size (width, height) for this format.
    ///
    /// All current formats use 4×4 blocks.
    pub fn block_size(self) -> (u32, u32) {
        (4, 4)
    }

    /// Returns bytes per block for this format.
    pub fn bytes_per_block(self) -> u32 {
        match self {
            Self::Bc1 | Self::Etc2 => 8,
            Self::Bc3 | Self::Bc7 | Self::Astc4x4 => 16,
        }
    }

    /// Checks if the device supports this compressed format.
    pub fn is_supported(self, device: &wgpu::Device) -> bool {
        let features = device.features();
        match self {
            Self::Bc1 | Self::Bc3 | Self::Bc7 => {
                features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
            }
            Self::Astc4x4 => features.contains(wgpu::Features::TEXTURE_COMPRESSION_ASTC),
            Self::Etc2 => features.contains(wgpu::Features::TEXTURE_COMPRESSION_ETC2),
        }
    }

    /// Returns the best available compressed format for the device.
    ///
    /// Prefers BC7 (highest quality) on desktop, then BC3, then mobile formats.
    /// Returns `None` if no compressed format is supported.
    pub fn best_available(device: &wgpu::Device) -> Option<Self> {
        // Prefer quality: BC7 > BC3 > BC1 > ASTC > ETC2
        if Self::Bc7.is_supported(device) {
            Some(Self::Bc7)
        } else if Self::Bc3.is_supported(device) {
            Some(Self::Bc3)
        } else if Self::Bc1.is_supported(device) {
            Some(Self::Bc1)
        } else if Self::Astc4x4.is_supported(device) {
            Some(Self::Astc4x4)
        } else if Self::Etc2.is_supported(device) {
            Some(Self::Etc2)
        } else {
            None
        }
    }

    /// Calculates the expected data size for a compressed texture.
    pub fn data_size(self, width: u32, height: u32) -> usize {
        let (block_w, block_h) = self.block_size();
        let blocks_x = width.div_ceil(block_w);
        let blocks_y = height.div_ceil(block_h);
        (blocks_x * blocks_y * self.bytes_per_block()) as usize
    }
}

impl TextureManager {
    /// Loads a compressed texture from pre-compressed data.
    ///
    /// The data must already be in the specified compressed format.
    /// Use tools like `texconv` (DirectXTex), `astcenc`, or `basisu` to compress
    /// textures during your build process.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue
    /// * `bind_group_layout` - The texture bind group layout
    /// * `format` - The compressed format of the data
    /// * `width` - Texture width in pixels
    /// * `height` - Texture height in pixels
    /// * `data` - Pre-compressed texture data
    /// * `label` - Optional debug label
    ///
    /// # Errors
    ///
    /// - [`TextureError::CompressedFormatNotSupported`] if the GPU doesn't support the format
    /// - [`TextureError::SizeMismatch`] if data size doesn't match expected block size
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Check for format support first
    /// if let Some(format) = CompressedFormat::best_available(&device) {
    ///     let bc7_data = include_bytes!("assets/atlas.bc7");
    ///     let atlas = textures.load_compressed(
    ///         &device, &queue, layout,
    ///         format, 2048, 2048, bc7_data,
    ///         Some("UI Atlas"),
    ///     )?;
    /// }
    /// ```
    #[allow(clippy::too_many_arguments)]
    pub fn load_compressed(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        format: CompressedFormat,
        width: u32,
        height: u32,
        data: &[u8],
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        if !format.is_supported(device) {
            return Err(TextureError::CompressedFormatNotSupported);
        }

        let expected_size = format.data_size(width, height);
        if data.len() != expected_size {
            return Err(TextureError::SizeMismatch {
                expected: expected_size,
                actual: data.len(),
            });
        }

        let (block_w, _) = format.block_size();
        let blocks_x = width.div_ceil(block_w);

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
                format: format.wgpu_format(),
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
        )?;

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(blocks_x * format.bytes_per_block()),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Compressed Texture Bind Group"),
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
                width,
                height,
                mip_levels: 1,
                mipmaps: Mipmaps::None,
                format: format.wgpu_format(),
                generation: AtomicU64::new(1),
            },
        );
        self.bind_groups.insert(id, bind_group);

        Ok(TextureId(id))
    }
}

// =============================================================================
// STAGING BUFFER (Async Upload)
// =============================================================================

/// A staging buffer for non-blocking large texture uploads.
///
/// For very large textures (>2K), `queue.write_texture()` may block the CPU
/// if the GPU is busy. This staging buffer allows uploading data without
/// blocking, with the actual GPU copy happening during command submission.
///
/// # When to Use
///
/// Use staging buffers when:
/// - Uploading large textures (2K+) while maintaining smooth frame rate
/// - Loading textures in the background
/// - Streaming texture data from disk/network
///
/// # Example
///
/// ```ignore
/// let staging = TextureStagingBuffer::new(&device, 2048, 2048, Some("Large Texture"));
///
/// // Write data (immediate, doesn't wait for GPU)
/// staging.write(&queue, &large_pixel_data);
///
/// // Copy to texture during command encoding
/// staging.encode_copy_to_texture(&mut encoder, &texture.texture);
/// ```
pub struct TextureStagingBuffer {
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
}

impl TextureStagingBuffer {
    /// Creates a new staging buffer for textures of the given size.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `width` - Texture width in pixels
    /// * `height` - Texture height in pixels
    /// * `label` - Optional debug label
    ///
    /// # Errors
    ///
    /// [`TextureError::TooLarge`] when `width` × `height` RGBA pixels pass
    /// the device's largest buffer.
    pub fn new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        label: Option<&str>,
    ) -> Result<Self, TextureError> {
        let label_str = label.map(|l| format!("{} Staging", l));
        let buffer = allocate::buffer(
            device,
            &wgpu::BufferDescriptor {
                label: label_str.as_deref(),
                size: u64::from(width) * u64::from(height) * 4,
                usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        )?;

        Ok(Self {
            buffer,
            width,
            height,
        })
    }

    /// Writes pixel data to the staging buffer.
    ///
    /// This is a synchronous write that doesn't block on the GPU.
    /// The data will be copied to the GPU buffer immediately.
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::SizeMismatch`] if pixel data size is wrong.
    pub fn write(&self, queue: &wgpu::Queue, pixels: &[u8]) -> Result<(), TextureError> {
        let expected = self.width as usize * self.height as usize * 4;
        if pixels.len() != expected {
            return Err(TextureError::SizeMismatch {
                expected,
                actual: pixels.len(),
            });
        }

        queue.write_buffer(&self.buffer, 0, pixels);
        Ok(())
    }

    /// Encodes a copy from the staging buffer to a texture.
    ///
    /// Call this during command encoding. The actual copy happens
    /// when the command buffer is submitted.
    pub fn encode_copy_to_texture(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
    ) {
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.width * 4),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Returns (width, height) of the staging buffer.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

// =============================================================================
// HDR IMAGE LOADING (Rgba16Float)
// =============================================================================

/// Converts f32 pixel data to f16 (half-precision) bytes for GPU upload.
///
/// Each f32 value is converted to IEEE 754 half-precision via the `half` crate.
/// The resulting bytes are in little-endian order, matching wgpu's expected layout
/// for `Rgba16Float` textures.
#[cfg(feature = "hdr")]
fn f32_to_f16_bytes(data: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(data.len() * 2);
    for &val in data {
        bytes.extend_from_slice(&half::f16::from_f32(val).to_le_bytes());
    }
    bytes
}

/// Generates mipmaps for a Rgba16Float texture using CPU-side float image resizing.
///
/// Operates entirely in f32 space to avoid banding artifacts in dark gradients,
/// converting to f16 only for the GPU upload of each mip level.
#[cfg(feature = "hdr")]
fn generate_mipmaps_f16(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    base_f32: &[f32],
    mip_levels: u32,
) {
    let _span = tracing::debug_span!("generate_mipmaps_f16", width, height, mip_levels).entered();
    // Lanczos3 where the SDR chain box-averages: `imageops::thumbnail` clamps
    // its output to the subpixel's declared range, which for f32 is 0..1, so
    // it would flatten every HDR highlight. `resize` accumulates in f32 and
    // writes back unclamped.
    use image::{ImageBuffer, Rgba, imageops::FilterType};

    let Some(mut current) =
        ImageBuffer::<Rgba<f32>, Vec<f32>>::from_raw(width, height, base_f32.to_vec())
    else {
        return; // Invalid pixel data, skip mipmap generation
    };

    for level in 1..mip_levels {
        let new_width = (current.width() / 2).max(1);
        let new_height = (current.height() / 2).max(1);

        current = image::imageops::resize(&current, new_width, new_height, FilterType::Lanczos3);

        let f16_bytes = f32_to_f16_bytes(current.as_raw());

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &f16_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(new_width * 8), // 4 channels × 2 bytes per f16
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

#[cfg(feature = "hdr")]
impl TextureManager {
    /// Loads an HDR image (.hdr Radiance RGBE format) into a Rgba16Float texture.
    ///
    /// The image is decoded to linear f32 RGBA, then converted to f16 for GPU upload.
    /// HDR values > 1.0 are preserved — they flow through the Rgba16Float compositor
    /// intermediate and are tone-mapped at the final output stage.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout from [`SdfPipeline::texture_bind_group_layout`]
    /// * `bytes` - Radiance HDR (.hdr) image data
    /// * `label` - Optional debug label for the texture
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data is not valid HDR format.
    pub fn load_hdr(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        self.load_hdr_with_options(
            device,
            queue,
            bind_group_layout,
            bytes,
            label,
            TextureOptions::default(),
        )
    }

    /// Loads an HDR image with options (mipmapping, etc.).
    ///
    /// Enable mipmaps for HDR images that will be displayed at varying sizes.
    /// Mipmap generation operates in f32 space before converting to f16,
    /// avoiding banding artifacts in dark gradients.
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data is not valid HDR format.
    pub fn load_hdr_with_options(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
        options: TextureOptions,
    ) -> Result<TextureId, TextureError> {
        let _span = tracing::debug_span!(
            "TextureManager::load_hdr",
            bytes = bytes.len(),
            label,
            mipmaps = ?options.mipmaps
        )
        .entered();
        let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Hdr)
            .map_err(|e| TextureError::Decode(format!("HDR decode error: {e}")))?;
        let (rgba32f, shrunk) =
            fit_float_to_side(img.to_rgba32f(), allocate::max_texture_side(device));
        self.shrunk_images += usize::from(shrunk);
        let (width, height) = rgba32f.dimensions();
        self.load_float_image(
            device,
            queue,
            bind_group_layout,
            width,
            height,
            rgba32f.as_raw(),
            label,
            options,
        )
    }

    /// Loads an OpenEXR image into a Rgba16Float texture.
    ///
    /// The image is decoded to linear f32 RGBA, then converted to f16 for GPU upload.
    /// OpenEXR supports arbitrary float ranges, multi-channel data, and deep images —
    /// this method extracts the primary RGBA channels.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout from [`SdfPipeline::texture_bind_group_layout`]
    /// * `bytes` - OpenEXR (.exr) image data
    /// * `label` - Optional debug label for the texture
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data is not valid OpenEXR format.
    pub fn load_exr(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        self.load_exr_with_options(
            device,
            queue,
            bind_group_layout,
            bytes,
            label,
            TextureOptions::default(),
        )
    }

    /// Loads an OpenEXR image with options (mipmapping, etc.).
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data is not valid OpenEXR format.
    pub fn load_exr_with_options(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
        options: TextureOptions,
    ) -> Result<TextureId, TextureError> {
        let _span = tracing::debug_span!(
            "TextureManager::load_exr",
            bytes = bytes.len(),
            label,
            mipmaps = ?options.mipmaps
        )
        .entered();
        let img = image::load_from_memory_with_format(bytes, image::ImageFormat::OpenExr)
            .map_err(|e| TextureError::Decode(format!("OpenEXR decode error: {e}")))?;
        let (rgba32f, shrunk) =
            fit_float_to_side(img.to_rgba32f(), allocate::max_texture_side(device));
        self.shrunk_images += usize::from(shrunk);
        let (width, height) = rgba32f.dimensions();
        self.load_float_image(
            device,
            queue,
            bind_group_layout,
            width,
            height,
            rgba32f.as_raw(),
            label,
            options,
        )
    }

    /// Internal: creates a Rgba16Float texture from f32 pixel data.
    ///
    /// Shared implementation for `load_hdr` and `load_exr`. Converts f32 RGBA
    /// to f16 for GPU upload and optionally generates mipmaps in float space.
    #[allow(clippy::too_many_arguments)]
    fn load_float_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        rgba_f32: &[f32],
        label: Option<&str>,
        options: TextureOptions,
    ) -> Result<TextureId, TextureError> {
        let _span = tracing::debug_span!("TextureManager::load_float_image", width, height, label)
            .entered();

        let mip_levels = if options.mipmaps.generates_chain() {
            calculate_mip_levels(width, height)
        } else {
            1
        };

        // Convert f32 to f16 bytes for GPU upload
        let f16_bytes = f32_to_f16_bytes(rgba_f32);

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
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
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
            &f16_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 8), // 4 channels × 2 bytes per f16
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        // Generate mipmaps in float space if requested
        if options.mipmaps.generates_chain() && mip_levels > 1 {
            generate_mipmaps_f16(queue, &texture, width, height, rgba_f32, mip_levels);
        }

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let sampler = self.sampler_for(options.mipmaps);

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("HDR Texture Bind Group"),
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
                format: wgpu::TextureFormat::Rgba16Float,
                generation: AtomicU64::new(1),
            },
        );
        self.bind_groups.insert(id, bind_group);

        Ok(TextureId(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ==================== TextureId Tests ====================

    #[test]
    fn texture_id_none_is_zero() {
        assert_eq!(TextureId::NONE, TextureId(0));
    }

    #[test]
    fn texture_id_equality() {
        assert_eq!(TextureId(1), TextureId(1));
        assert_ne!(TextureId(1), TextureId(2));
    }

    #[test]
    fn texture_id_debug_format() {
        let id = TextureId(42);
        assert_eq!(format!("{:?}", id), "TextureId(42)");
    }

    // ==================== TextureError Tests ====================

    #[test]
    fn error_decode_display() {
        let err = TextureError::Decode("bad header".into());
        assert!(err.to_string().contains("bad header"));
    }

    #[test]
    fn error_size_mismatch_display() {
        let err = TextureError::SizeMismatch {
            expected: 1024,
            actual: 512,
        };
        let msg = err.to_string();
        assert!(msg.contains("1024"));
        assert!(msg.contains("512"));
    }

    #[test]
    fn error_region_out_of_bounds_display() {
        let err = TextureError::RegionOutOfBounds {
            x: 100,
            y: 100,
            width: 200,
            height: 200,
            tex_width: 256,
            tex_height: 256,
        };
        let msg = err.to_string();
        assert!(msg.contains("100"));
        assert!(msg.contains("256"));
    }

    #[test]
    fn error_invalid_id_display() {
        let err = TextureError::InvalidId(TextureId(99));
        assert!(err.to_string().contains("99"));
    }

    #[test]
    fn error_unsupported_format_display() {
        let err = TextureError::UnsupportedFormat;
        assert!(err.to_string().contains("Unsupported"));
    }

    // ==================== TextureInfo Tests ====================

    #[test]
    fn texture_info_equality() {
        let a = TextureInfo {
            width: 64,
            height: 64,
        };
        let b = TextureInfo {
            width: 64,
            height: 64,
        };
        let c = TextureInfo {
            width: 128,
            height: 64,
        };
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    // ==================== TextureOptions Tests ====================

    #[test]
    fn texture_options_default() {
        let opts = TextureOptions::default();
        assert_eq!(opts.mipmaps, Mipmaps::None);
        assert!(!opts.mipmaps.generates_chain());
    }

    /// `TopLevelOnly` still builds the chain — the same upload is reused while
    /// the box shrinks toward the next rung, and only the sampler differs.
    #[test]
    fn only_the_absent_chain_skips_generation() {
        assert!(!Mipmaps::None.generates_chain());
        assert!(Mipmaps::Trilinear.generates_chain());
        assert!(Mipmaps::TopLevelOnly.generates_chain());
    }

    // ==================== Mipmap Calculation Tests ====================

    #[test]
    fn mip_levels_power_of_two() {
        assert_eq!(calculate_mip_levels(256, 256), 9); // 256 → 1
        assert_eq!(calculate_mip_levels(1024, 1024), 11);
        assert_eq!(calculate_mip_levels(1, 1), 1);
    }

    #[test]
    fn mip_levels_non_power_of_two() {
        // max(300,200) = 300, log2(300) ≈ 8.2, floor = 8, +1 = 9
        assert_eq!(calculate_mip_levels(300, 200), 9);
        // max(1920,1080) = 1920, log2(1920) ≈ 10.9, floor = 10, +1 = 11
        assert_eq!(calculate_mip_levels(1920, 1080), 11);
    }

    #[test]
    fn mip_levels_asymmetric() {
        // max(512, 64) = 512, log2(512) = 9, +1 = 10
        assert_eq!(calculate_mip_levels(512, 64), 10);
        assert_eq!(calculate_mip_levels(64, 512), 10);
    }

    #[test]
    fn mip_chain_texels_sums_every_level() {
        assert_eq!(mip_chain_texels(4, 4, 1), 16);
        // 4×4 + 2×2 + 1×1.
        assert_eq!(mip_chain_texels(4, 4, 3), 16 + 4 + 1);
        // A narrow level clamps to one texel wide, not zero.
        assert_eq!(mip_chain_texels(8, 2, 4), 16 + 4 + 2 + 1);
    }

    #[test]
    fn mip_chain_bytes_are_four_per_texel() {
        assert_eq!(mip_chain_bytes(4, 4, 3), (16 + 4 + 1) * 4);
    }

    // ==================== New Error Variant Tests ====================

    #[test]
    fn error_array_full_display() {
        let err = TextureError::ArrayFull { max_layers: 256 };
        let msg = err.to_string();
        assert!(msg.contains("256"));
        assert!(msg.contains("full"));
    }

    #[test]
    fn error_invalid_layer_display() {
        let err = TextureError::InvalidLayer {
            layer: 10,
            count: 5,
        };
        let msg = err.to_string();
        assert!(msg.contains("10"));
        assert!(msg.contains("5"));
    }

    #[test]
    fn error_compressed_format_not_supported_display() {
        let err = TextureError::CompressedFormatNotSupported;
        assert!(err.to_string().contains("not supported"));
    }

    #[test]
    fn error_buffer_map_failed_display() {
        let err = TextureError::BufferMapFailed("timeout".into());
        assert!(err.to_string().contains("timeout"));
    }

    // ==================== CompressedFormat Tests ====================

    #[test]
    fn compressed_format_block_size() {
        // All formats use 4x4 blocks
        assert_eq!(CompressedFormat::Bc1.block_size(), (4, 4));
        assert_eq!(CompressedFormat::Bc3.block_size(), (4, 4));
        assert_eq!(CompressedFormat::Bc7.block_size(), (4, 4));
        assert_eq!(CompressedFormat::Astc4x4.block_size(), (4, 4));
        assert_eq!(CompressedFormat::Etc2.block_size(), (4, 4));
    }

    #[test]
    fn compressed_format_bytes_per_block() {
        // BC1 and ETC2 are 8 bytes per block
        assert_eq!(CompressedFormat::Bc1.bytes_per_block(), 8);
        assert_eq!(CompressedFormat::Etc2.bytes_per_block(), 8);
        // BC3, BC7, ASTC are 16 bytes per block
        assert_eq!(CompressedFormat::Bc3.bytes_per_block(), 16);
        assert_eq!(CompressedFormat::Bc7.bytes_per_block(), 16);
        assert_eq!(CompressedFormat::Astc4x4.bytes_per_block(), 16);
    }

    #[test]
    fn compressed_format_data_size() {
        // 256x256 with 4x4 blocks = 64x64 blocks = 4096 blocks
        // BC1: 4096 * 8 = 32768 bytes
        assert_eq!(CompressedFormat::Bc1.data_size(256, 256), 32768);
        // BC7: 4096 * 16 = 65536 bytes
        assert_eq!(CompressedFormat::Bc7.data_size(256, 256), 65536);

        // Non-power-of-two: 100x100 with 4x4 blocks
        // ceil(100/4) = 25 blocks each dimension = 625 blocks
        // BC3: 625 * 16 = 10000 bytes
        assert_eq!(CompressedFormat::Bc3.data_size(100, 100), 10000);
    }

    #[test]
    fn compressed_format_wgpu_format() {
        assert_eq!(
            CompressedFormat::Bc1.wgpu_format(),
            wgpu::TextureFormat::Bc1RgbaUnormSrgb
        );
        assert_eq!(
            CompressedFormat::Bc7.wgpu_format(),
            wgpu::TextureFormat::Bc7RgbaUnormSrgb
        );
        assert_eq!(
            CompressedFormat::Etc2.wgpu_format(),
            wgpu::TextureFormat::Etc2Rgb8UnormSrgb
        );
    }

    #[test]
    fn compressed_format_equality() {
        assert_eq!(CompressedFormat::Bc7, CompressedFormat::Bc7);
        assert_ne!(CompressedFormat::Bc7, CompressedFormat::Bc3);
    }

    #[test]
    fn compressed_format_debug() {
        assert_eq!(format!("{:?}", CompressedFormat::Bc7), "Bc7");
        assert_eq!(format!("{:?}", CompressedFormat::Astc4x4), "Astc4x4");
    }

    // ==================== SVG Rasterization Tests ====================

    #[cfg(feature = "svg")]
    mod svg_tests {
        use super::*;

        /// Minimal valid SVG: a 100×100 red circle.
        const CIRCLE_SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 100 100\"><circle cx=\"50\" cy=\"50\" r=\"50\" fill=\"red\"/></svg>";

        /// Minimal valid SVG: a 200×100 blue rectangle.
        const RECT_SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 200 100\"><rect width=\"200\" height=\"100\" fill=\"blue\"/></svg>";

        #[test]
        fn rasterize_svg_basic() {
            let pixels = rasterize_svg(CIRCLE_SVG, 48, 48, 1.0).unwrap();
            // 48×48 at 1x = 48×48 pixels = 9216 bytes
            assert_eq!(pixels.len(), 48 * 48 * 4);
        }

        #[test]
        fn rasterize_svg_retina_scale() {
            let pixels = rasterize_svg(CIRCLE_SVG, 24, 24, 2.0).unwrap();
            // 24×24 at 2x = 48×48 pixels = 9216 bytes
            assert_eq!(pixels.len(), 48 * 48 * 4);
        }

        #[test]
        fn rasterize_svg_fractional_scale() {
            let pixels = rasterize_svg(CIRCLE_SVG, 24, 24, 1.5).unwrap();
            // 24×24 at 1.5x = ceil(36)×ceil(36) = 36×36
            assert_eq!(pixels.len(), 36 * 36 * 4);
        }

        #[test]
        fn rasterize_svg_non_square() {
            let pixels = rasterize_svg(RECT_SVG, 200, 100, 1.0).unwrap();
            assert_eq!(pixels.len(), 200 * 100 * 4);
        }

        #[test]
        fn rasterize_svg_invalid_data() {
            let result = rasterize_svg(b"not valid svg", 48, 48, 1.0);
            assert!(result.is_err());
            let err = result.unwrap_err();
            assert!(matches!(err, TextureError::Decode(_)));
        }

        #[test]
        fn rasterize_svg_zero_size() {
            let result = rasterize_svg(CIRCLE_SVG, 0, 48, 1.0);
            assert!(result.is_err());
        }

        #[test]
        fn rasterize_svg_has_opaque_pixels() {
            let pixels = rasterize_svg(CIRCLE_SVG, 100, 100, 1.0).unwrap();
            // Center pixel of a red circle should be opaque (alpha > 0)
            let center_idx = (50 * 100 + 50) * 4;
            let alpha = pixels[center_idx + 3];
            assert!(alpha > 0, "Center pixel of circle should be opaque");
        }

        #[test]
        fn rasterize_svg_corner_transparent() {
            let pixels = rasterize_svg(CIRCLE_SVG, 100, 100, 1.0).unwrap();
            // Top-left corner (0,0) of a circle should be transparent
            let alpha = pixels[3]; // first pixel's alpha
            assert_eq!(alpha, 0, "Corner of circle should be transparent");
        }

        #[test]
        fn rasterize_svg_to_straight_alpha_basic() {
            let pixels = rasterize_svg_to_straight_alpha(CIRCLE_SVG, 48, 48, 1.0).unwrap();
            assert_eq!(pixels.len(), 48 * 48 * 4);
        }

        #[test]
        fn rasterize_svg_to_straight_alpha_unpremultiplies() {
            // Create SVG with semi-transparent fill
            let semi_svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\" fill=\"red\" fill-opacity=\"0.5\"/></svg>";
            let pixels = rasterize_svg_to_straight_alpha(semi_svg, 10, 10, 1.0).unwrap();
            // Center pixel: after un-premultiply, red channel should be near 255
            let center = (5 * 10 + 5) * 4;
            let r = pixels[center];
            let a = pixels[center + 3];
            assert!(
                a > 0 && a < 255,
                "Should have semi-transparent alpha, got {a}"
            );
            // After un-premultiply, red should be closer to 255 than the premultiplied value
            assert!(r > 200, "Un-premultiplied red should be near 255, got {r}");
        }
    }

    // ==================== Format Bytes Per Pixel Tests ====================

    #[test]
    fn format_bpp_rgba8() {
        assert_eq!(
            format_bytes_per_pixel(wgpu::TextureFormat::Rgba8UnormSrgb),
            4
        );
        assert_eq!(format_bytes_per_pixel(wgpu::TextureFormat::Rgba8Unorm), 4);
    }

    #[test]
    fn format_bpp_rgba16float() {
        assert_eq!(format_bytes_per_pixel(wgpu::TextureFormat::Rgba16Float), 8);
    }

    // ==================== HDR Image Loading Tests ====================

    #[cfg(feature = "hdr")]
    mod hdr_tests {
        use super::*;

        #[test]
        fn f32_to_f16_round_trip_zero() {
            let input = [0.0f32; 4];
            let bytes = f32_to_f16_bytes(&input);
            assert_eq!(bytes.len(), 8); // 4 values × 2 bytes
            // All bytes should be zero for 0.0
            assert!(bytes.iter().all(|&b| b == 0));
        }

        #[test]
        fn f32_to_f16_round_trip_one() {
            let input = [1.0f32; 4];
            let bytes = f32_to_f16_bytes(&input);
            assert_eq!(bytes.len(), 8);
            // f16 representation of 1.0 is 0x3C00 (little-endian: [0x00, 0x3C])
            for chunk in bytes.as_chunks::<2>().0 {
                assert_eq!(*chunk, [0x00, 0x3C]);
            }
        }

        #[test]
        fn f32_to_f16_preserves_hdr_values() {
            // Values > 1.0 should be preserved (not clamped)
            let input = [2.0f32, 5.0, 10.0, 1.0];
            let bytes = f32_to_f16_bytes(&input);
            assert_eq!(bytes.len(), 8);
            // Convert back to f32 to verify
            let r = half::f16::from_le_bytes([bytes[0], bytes[1]]).to_f32();
            let g = half::f16::from_le_bytes([bytes[2], bytes[3]]).to_f32();
            let b = half::f16::from_le_bytes([bytes[4], bytes[5]]).to_f32();
            let a = half::f16::from_le_bytes([bytes[6], bytes[7]]).to_f32();
            assert!((r - 2.0).abs() < 0.01, "r={r}");
            assert!((g - 5.0).abs() < 0.01, "g={g}");
            assert!((b - 10.0).abs() < 0.1, "b={b}");
            assert!((a - 1.0).abs() < 0.001, "a={a}");
        }

        #[test]
        fn f32_to_f16_negative_values() {
            // Negative values can occur in extended color spaces
            let input = [-0.5f32, 0.0, 0.5, 1.0];
            let bytes = f32_to_f16_bytes(&input);
            let r = half::f16::from_le_bytes([bytes[0], bytes[1]]).to_f32();
            assert!((r - (-0.5)).abs() < 0.001, "r={r}");
        }

        #[test]
        fn f32_to_f16_output_size() {
            // 2×2 RGBA image = 16 f32 values = 32 bytes of f16
            let input = vec![0.5f32; 16];
            let bytes = f32_to_f16_bytes(&input);
            assert_eq!(bytes.len(), 32);
        }

        #[test]
        fn f32_to_f16_precision_small_values() {
            // Small values matter for dark gradients — verify precision
            let input = [0.001f32, 0.01, 0.1, 1.0];
            let bytes = f32_to_f16_bytes(&input);
            let r = half::f16::from_le_bytes([bytes[0], bytes[1]]).to_f32();
            let g = half::f16::from_le_bytes([bytes[2], bytes[3]]).to_f32();
            // f16 has ~3 decimal digits of precision
            assert!((r - 0.001).abs() < 0.0005, "r={r}");
            assert!((g - 0.01).abs() < 0.001, "g={g}");
        }

        #[test]
        fn f32_to_f16_very_large_values() {
            // f16 max is ~65504. Values above clamp to infinity.
            let input = [100.0f32, 1000.0, 65504.0, 1.0];
            let bytes = f32_to_f16_bytes(&input);
            let r = half::f16::from_le_bytes([bytes[0], bytes[1]]).to_f32();
            let g = half::f16::from_le_bytes([bytes[2], bytes[3]]).to_f32();
            let b = half::f16::from_le_bytes([bytes[4], bytes[5]]).to_f32();
            assert!((r - 100.0).abs() < 1.0, "r={r}");
            assert!((g - 1000.0).abs() < 2.0, "g={g}");
            assert!((b - 65504.0).abs() < 1.0, "b={b}");
        }

        #[test]
        fn load_hdr_invalid_data() {
            // Attempting to load non-HDR data should return a Decode error
            let result =
                image::load_from_memory_with_format(b"not valid hdr data", image::ImageFormat::Hdr);
            assert!(result.is_err());
        }

        #[test]
        fn load_exr_invalid_data() {
            // Attempting to load non-EXR data should return a Decode error
            let result = image::load_from_memory_with_format(
                b"not valid exr data",
                image::ImageFormat::OpenExr,
            );
            assert!(result.is_err());
        }
    }
}
