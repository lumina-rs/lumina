//! GPU texture atlas for glyph caching.
//!
//! Glyphs are packed into rows of a single R8 texture by a
//! [`ShelfPacker`](super::shelf_packer), which decides where each goes, when
//! the texture grows and what it evicts; this module moves the texels.
//!
//! # Growth
//!
//! The atlas starts at an initial size (default 1024×1024) and doubles when a
//! glyph fits nowhere, up to a maximum (default 4096×4096). It grows in the
//! middle of a frame, on the insert that needs the room, and the glyph draws
//! in that frame: placements are texel positions, which growth keeps, and the
//! text shaders divide them by the size of the atlas they are bound to. Draws
//! recorded before the growth keep sampling the old texture.
//!
//! # Eviction
//!
//! At its maximum the atlas evicts whole shelves, least recently used first,
//! but never one the current frame uses: the frame's draws are recorded and
//! not yet submitted, and a texel write lands before them. The frame ends at
//! [`end_frame`](GlyphAtlas::end_frame), which the compositor calls once a
//! frame's commands are recorded.
//!
//! # Refusal
//!
//! A glyph is refused only when the frame's own glyphs fill the largest atlas,
//! or it is larger than the atlas alone, which takes an atlas smaller than
//! the default: the text renderer fills no raster past
//! [`MAX_RASTER_PX_PER_EM`](super::MAX_RASTER_PX_PER_EM). The atlas remembers
//! a refused glyph while frames keep asking for it:
//! [`refuses`](GlyphAtlas::refuses) says whether it would be refused again,
//! so it is rasterized once, not for every place and frame it is missing
//! from.

use super::shelf_packer::{AtlasRows, Full, PagedShelfPacker};

/// Opaque identifier for a loaded font face inside Lumina's font collection.
///
/// Uniquely identifies a font data blob and its collection face index (for
/// TrueType Collections such as `.ttc` files). Stable across compositors
/// sharing a [`SharedGpuResources`](crate::compositor::SharedGpuResources)
/// instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FontId {
    blob_id: u64,
    face_index: u32,
}

impl FontId {
    /// Creates a `FontId` from a resource blob ID and collection face index.
    #[inline]
    pub(crate) const fn new(blob_id: u64, face_index: u32) -> Self {
        Self {
            blob_id,
            face_index,
        }
    }

    /// Dummy sentinel for unit tests that only need a valid key.
    #[cfg(test)]
    #[inline]
    pub(crate) const fn dummy() -> Self {
        Self {
            blob_id: 0,
            face_index: 0,
        }
    }
}

/// Subpixel positioning bin (quarter-pixel quantization: 0.0, 0.25, 0.5, 0.75).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub(crate) enum SubpixelBin {
    #[default]
    Zero = 0,
    One = 1,
    Two = 2,
    Three = 3,
}

impl SubpixelBin {
    /// Quantizes a coordinate into `(whole_pixel, subpixel_bin)` using
    /// quarter-pixel rounding (matching standard subpixel text placement).
    #[inline]
    pub(crate) fn quantize(pos: f32) -> (i32, Self) {
        let trunc = pos as i32;
        let frac = pos - trunc as f32;
        if pos.is_sign_negative() {
            if frac > -0.125 {
                (trunc, Self::Zero)
            } else if frac > -0.375 {
                (trunc - 1, Self::Three)
            } else if frac > -0.625 {
                (trunc - 1, Self::Two)
            } else if frac > -0.875 {
                (trunc - 1, Self::One)
            } else {
                (trunc - 1, Self::Zero)
            }
        } else if frac < 0.125 {
            (trunc, Self::Zero)
        } else if frac < 0.375 {
            (trunc, Self::One)
        } else if frac < 0.625 {
            (trunc, Self::Two)
        } else if frac < 0.875 {
            (trunc, Self::Three)
        } else {
            (trunc + 1, Self::Zero)
        }
    }

    /// Subpixel offset in physical pixels (`0.0`, `0.25`, `0.5`, or `0.75`).
    #[inline]
    pub(crate) const fn as_float(self) -> f32 {
        match self {
            Self::Zero => 0.0,
            Self::One => 0.25,
            Self::Two => 0.5,
            Self::Three => 0.75,
        }
    }
}

/// Bitflags affecting rasterized glyph pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) struct GlyphKeyFlags(u8);

impl GlyphKeyFlags {
    pub(crate) const EMPTY: Self = Self(0);
    pub(crate) const DISABLE_HINTING: Self = Self(1 << 0);
    pub(crate) const FAKE_ITALIC: Self = Self(1 << 1);
    pub(crate) const FAKE_BOLD: Self = Self(1 << 2);

    #[inline]
    pub(crate) const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline]
    pub(crate) const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Placement metrics for a rasterized glyph bitmap being inserted into an atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct GlyphPlacement {
    /// Physical pixels from the pen origin right to the bitmap's left edge.
    pub left: i32,
    /// Physical pixels from the baseline up to the bitmap's top edge.
    pub top: i32,
    /// Bitmap width in texels.
    pub width: u32,
    /// Bitmap height in texels.
    pub height: u32,
}

impl GlyphPlacement {
    /// Creates a new glyph placement.
    #[inline]
    pub const fn new(left: i32, top: i32, width: u32, height: u32) -> Self {
        Self {
            left,
            top,
            width,
            height,
        }
    }
}

/// Opaque cache key for a rasterized glyph in [`GlyphAtlas`] or
/// [`ColorGlyphAtlas`](super::ColorGlyphAtlas).
///
/// Encodes the font face, glyph ID, physical font size, subpixel bin, hinting
/// and synthesis flags, variable-font coordinates, and outline dilation so
/// distinct rasters never alias in the atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    pub(crate) font_id: FontId,
    pub(crate) glyph_id: u16,
    pub(crate) font_size_bits: u32,
    pub(crate) x_bin: SubpixelBin,
    pub(crate) y_bin: SubpixelBin,
    pub(crate) flags: GlyphKeyFlags,
    pub(crate) variations_hash: u64,
    dilation_bits: u32,
}

impl GlyphKey {
    /// Creates an undilated raster glyph key.
    #[inline]
    pub(crate) fn new_raster(
        font_id: FontId,
        glyph_id: u16,
        font_size_px: f32,
        x_bin: SubpixelBin,
        y_bin: SubpixelBin,
        flags: GlyphKeyFlags,
        variations_hash: u64,
    ) -> Self {
        Self {
            font_id,
            glyph_id,
            font_size_bits: font_size_px.to_bits(),
            x_bin,
            y_bin,
            flags,
            variations_hash,
            dilation_bits: 0.0f32.to_bits(),
        }
    }

    /// Returns a copy of this key with its outline dilation set to `dilation`
    /// device pixels. A distance that is not above zero moves nothing.
    #[inline]
    pub fn with_dilation(mut self, dilation: f32) -> Self {
        let dilation = if dilation > 0.0 { dilation } else { 0.0 };
        self.dilation_bits = dilation.to_bits();
        self
    }

    /// Returns a copy of this key with dilation stripped (for color glyphs,
    /// which are never outline-dilated).
    #[inline]
    pub(crate) fn undilated(self) -> Self {
        self.with_dilation(0.0)
    }

    /// Font face that owns this glyph.
    #[inline]
    pub const fn font_id(&self) -> FontId {
        self.font_id
    }

    /// OpenType glyph index within the font face.
    #[inline]
    pub const fn glyph_id(&self) -> u16 {
        self.glyph_id
    }

    /// Physical pixels per em this raster is rendered at.
    #[inline]
    pub fn font_size_px(&self) -> f32 {
        f32::from_bits(self.font_size_bits)
    }

    /// How far, in device pixels, the glyph's outline is moved outward.
    #[inline]
    pub fn dilation(&self) -> f32 {
        f32::from_bits(self.dilation_bits)
    }
}

/// Where a glyph sits in an atlas, in texels (and which texture array page
/// holds it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct GlyphLocation {
    /// Left edge
    pub x: u32,
    /// Top edge
    pub y: u32,
    /// Width
    pub width: u32,
    /// Height
    pub height: u32,
    /// Zero-based `texture_2d_array` page (layer) holding this glyph.
    pub page: u32,
}

impl GlyphLocation {
    /// A glyph with no texels, such as a space.
    pub(crate) const fn empty() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            page: 0,
        }
    }

    /// Whether the glyph covers no texels.
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// The glyph's UV rectangle `[u0, v0, u1, v1]`, in atlas texels.
    ///
    /// Texels rather than fractions of the atlas: the text shaders divide by
    /// the size of the atlas they sample, so a rectangle taken before the atlas
    /// grows addresses the same glyph after it.
    pub fn uv(&self) -> [f32; 4] {
        [
            self.x as f32,
            self.y as f32,
            (self.x + self.width) as f32,
            (self.y + self.height) as f32,
        ]
    }
}

/// A glyph in the raster atlas: where its texels are, and where they sit from
/// the glyph's pen position, so a glyph the atlas holds draws without being
/// rasterized again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct AtlasGlyph {
    /// Where the glyph's texels are.
    pub location: GlyphLocation,
    /// Physical pixels from the pen position right to the texels' left edge.
    pub left: i32,
    /// Physical pixels from the baseline up to the texels' top edge.
    pub top: i32,
}

impl AtlasGlyph {
    pub(super) fn new(location: GlyphLocation, bearing: Bearing) -> Self {
        Self {
            location,
            left: bearing.left,
            top: bearing.top,
        }
    }
}

/// Where a glyph's texels sit from its pen position: what [`AtlasGlyph`] adds
/// to a packed location.
#[derive(Debug, Clone, Copy)]
pub(super) struct Bearing {
    pub(super) left: i32,
    pub(super) top: i32,
}

/// Statistics for a glyph atlas (raster or SDF).
///
/// Use this to monitor atlas health at runtime. Available via
/// [`GlyphAtlas::stats()`] and `SdfAtlas::stats()` (requires `text-sdf`).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct AtlasStats {
    /// Current atlas page side length in pixels (width = height).
    pub current_size: u32,
    /// Maximum atlas page side length for auto-growth.
    pub max_size: u32,
    /// Current number of active `texture_2d_array` pages (`1..=max_pages`).
    pub page_count: u32,
    /// Maximum number of pages this atlas may allocate.
    pub max_pages: u32,
    /// Number of cached glyphs across all pages.
    pub glyph_count: usize,
    /// Number of shelves in use across all pages.
    pub shelf_count: usize,
    /// Fill percentage across all active pages (0.0–100.0).
    pub fill_percentage: f32,
    /// Number of times the atlas has grown (page 0 doublings + spill page allocations).
    pub growth_events: u32,
    /// Number of shelf eviction events.
    pub eviction_events: u32,
    /// Generation counter — increments whenever an eviction or idle page drop frees glyphs.
    pub generation: u64,
    /// Total number of shelves evicted over the atlas lifetime.
    pub shelves_evicted_total: u64,
    /// Total number of glyphs evicted over the atlas lifetime.
    pub glyphs_evicted_total: u64,
}

/// Error when glyph atlas operations fail.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum AtlasError {
    /// The glyphs the current frame draws fill the atlas at its maximum size,
    /// or the glyph alone is larger than it.
    Full {
        /// Current number of glyphs cached
        cached_glyphs: usize,
        /// Atlas size in pixels (width = height)
        atlas_size: u32,
    },
}

impl std::fmt::Display for AtlasError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Full {
                cached_glyphs,
                atlas_size,
            } => {
                write!(
                    f,
                    "glyph atlas full: the frame's glyphs need more than a \
                     {atlas_size}x{atlas_size} atlas ({cached_glyphs} glyphs cached)"
                )
            }
        }
    }
}

impl std::error::Error for AtlasError {}

/// Edge lengths, in texels, of a square atlas texture: where it starts and how
/// far it may grow.
///
/// Both stay within the device: a texture past `max_texture_dimension_2d` is a
/// validation error (V3DV on Raspberry Pi stops at 4096), and an empty one is
/// invalid everywhere. The maximum never falls below the start.
pub(crate) fn atlas_extent(size: u32, max_size: u32, device_limit: u32) -> (u32, u32) {
    let size = size.max(1).min(device_limit);
    (size, max_size.max(size).min(device_limit))
}

/// The edge a full atlas grows to: double, capped at `max_size`.
pub(crate) fn grown_size(size: u32, max_size: u32) -> u32 {
    size.saturating_mul(2).min(max_size)
}

/// Clamps a requested page count into `1..=device_max_layers`.
pub(crate) fn atlas_max_pages(max_pages: u32, device_max_layers: u32) -> u32 {
    max_pages.clamp(1, device_max_layers.max(1))
}

/// Creates a `D2Array` view spanning every layer of an atlas `texture`.
pub(crate) fn atlas_texture_view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        base_array_layer: 0,
        array_layer_count: Some(texture.depth_or_array_layers()),
        ..Default::default()
    })
}

/// Replaces `texture` with one `side × side × layers` holding every live
/// layer's texels at the same coordinates, whenever either `side` or `layers`
/// changed (page 0 growth, spill-page allocation, or idle spill-page compaction).
///
/// The copy is submitted at once, after any writes already queued to the old
/// texture, so it carries every glyph placed so far with zero re-rasterization.
pub(crate) fn resize_atlas_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    side: u32,
    layers: u32,
    create: impl FnOnce(&wgpu::Device, u32, u32) -> wgpu::Texture,
) -> Option<wgpu::Texture> {
    let old_side = texture.width();
    let old_layers = texture.depth_or_array_layers();
    if old_side == side && old_layers == layers {
        return None;
    }
    let resized = create(device, side, layers);
    let copy_side = old_side.min(side);
    let copy_layers = old_layers.min(layers);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Glyph Atlas Resize Copy"),
    });
    encoder.copy_texture_to_texture(
        texture.as_image_copy(),
        resized.as_image_copy(),
        wgpu::Extent3d {
            width: copy_side,
            height: copy_side,
            depth_or_array_layers: copy_layers,
        },
    );
    queue.submit(std::iter::once(encoder.finish()));
    Some(resized)
}

/// Writes zeros over `rows` on array layer `page` of a square atlas `texture`
/// with `bytes_per_texel` bytes a texel: what an evicted shelf held, so that
/// whatever lands there next pads onto blank texels.
pub(crate) fn clear_rows(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    page: u32,
    rows: std::ops::Range<u32>,
    bytes_per_texel: u32,
) {
    let width = texture.width();
    let height = rows.end.saturating_sub(rows.start);
    if height == 0 || page >= texture.depth_or_array_layers() {
        return;
    }
    let bytes_per_row = width * bytes_per_texel;
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: rows.start,
                z: page,
            },
            aspect: wgpu::TextureAspect::All,
        },
        &vec![0; bytes_per_row as usize * height as usize],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bytes_per_row),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

/// Writes zeros over `rect` (on layer `rect.page`) of an atlas `texture` with
/// `bytes_per_texel` bytes per texel: what an individual glyph reclaimed from
/// a pinned shelf held, so its replacement pads onto blank texels without
/// touching live neighbours.
pub(crate) fn clear_rect(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    rect: GlyphLocation,
    bytes_per_texel: u32,
) {
    if rect.is_empty() || rect.page >= texture.depth_or_array_layers() {
        return;
    }
    let bytes_per_row = rect.width * bytes_per_texel;
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: rect.x,
                y: rect.y,
                z: rect.page,
            },
            aspect: wgpu::TextureAspect::All,
        },
        &vec![0; bytes_per_row as usize * rect.height as usize],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bytes_per_row),
            rows_per_image: Some(rect.height),
        },
        wgpu::Extent3d {
            width: rect.width,
            height: rect.height,
            depth_or_array_layers: 1,
        },
    );
}

/// Multi-page glyph atlas for caching rasterized glyphs on the GPU.
///
/// Backed by a `texture_2d_array<f32>` (`R8Unorm`): page 0 grows automatically
/// up to `max_size`, then spills up to `max_pages` (default 4, 64 MiB cap)
/// when hot shelves fill page 0, and releases idle trailing spill pages after
/// 300 idle frames.
///
/// # Monitoring
///
/// Use [`fill_percentage()`](Self::fill_percentage), [`page_count()`](Self::page_count),
/// and [`stats()`](Self::stats) to monitor atlas health.
pub struct GlyphAtlas {
    /// Kept to replace the texture when the atlas grows, spills, or compacts.
    device: wgpu::Device,
    texture: wgpu::Texture,
    texture_view: wgpu::TextureView,
    packer: PagedShelfPacker<GlyphKey, Bearing>,
}

impl GlyphAtlas {
    /// Default initial atlas page size (1024×1024 = 1 MiB for R8).
    pub const DEFAULT_SIZE: u32 = 1024;

    /// Default maximum atlas page size for auto-growth: the portable texture
    /// limit (4096×4096 = 16 MiB per page for R8).
    pub const DEFAULT_MAX_SIZE: u32 = crate::backend::PORTABLE_TEXTURE_LIMIT;

    /// Default maximum number of array pages (4 × 4096×4096 R8 = 64 MiB cap).
    pub const DEFAULT_MAX_PAGES: u32 = 4;

    /// Texels between glyphs: bilinear sampling at a glyph's edge reads one
    /// texel beyond it.
    const PADDING: u32 = 1;

    /// Creates a new glyph atlas with the given initial and maximum page sizes
    /// and [`DEFAULT_MAX_PAGES`](Self::DEFAULT_MAX_PAGES) maximum pages.
    ///
    /// Page 0 starts at `size` and automatically doubles when full up to
    /// `max_size`, then spills to additional array layers up to `max_pages`.
    /// Extents and layer count are clamped to the device's limits.
    pub fn new(device: &wgpu::Device, size: u32, max_size: u32) -> Self {
        Self::with_max_pages(device, size, max_size, Self::DEFAULT_MAX_PAGES)
    }

    /// Creates a new glyph atlas with an explicit page cap `max_pages` (clamped
    /// to `1..=device.limits().max_texture_array_layers`).
    pub fn with_max_pages(device: &wgpu::Device, size: u32, max_size: u32, max_pages: u32) -> Self {
        let limits = device.limits();
        let limit = limits.max_texture_dimension_2d;
        if size.max(max_size) > limit {
            tracing::warn!(
                size,
                max_size,
                limit,
                "Glyph atlas request exceeds the device's texture limit; clamping"
            );
        }
        let max_layers = limits.max_texture_array_layers;
        if max_pages > max_layers {
            tracing::warn!(
                max_pages,
                max_layers,
                "Glyph atlas max_pages exceeds device max_texture_array_layers; clamping"
            );
        }
        let (size, max_size) = atlas_extent(size, max_size, limit);
        let max_pages = atlas_max_pages(max_pages, max_layers);
        tracing::info!(size, max_size, max_pages, "Creating glyph atlas");
        let texture = Self::create_texture(device, size, 1);
        let texture_view = atlas_texture_view(&texture);

        Self {
            device: device.clone(),
            texture,
            texture_view,
            packer: PagedShelfPacker::new(size, max_size, Self::PADDING, max_pages),
        }
    }

    /// Creates a new glyph atlas with default initial size, max size, and max pages.
    pub fn with_default_size(device: &wgpu::Device) -> Self {
        Self::new(device, Self::DEFAULT_SIZE, Self::DEFAULT_MAX_SIZE)
    }

    /// Creates the GPU `texture_2d_array` for the atlas.
    fn create_texture(device: &wgpu::Device, size: u32, layers: u32) -> wgpu::Texture {
        crate::backend::allocate::atlas_texture(
            device,
            "Glyph Atlas Texture",
            size,
            layers,
            wgpu::TextureFormat::R8Unorm,
        )
    }

    /// Returns the maximum atlas page size.
    #[inline]
    pub fn max_size(&self) -> u32 {
        self.packer.max_side()
    }

    /// Returns the current number of active `texture_2d_array` pages (`>= 1`).
    #[inline]
    pub fn page_count(&self) -> u32 {
        self.packer.page_count()
    }

    /// Returns the configured maximum number of `texture_2d_array` pages.
    #[inline]
    pub fn max_pages(&self) -> u32 {
        self.packer.max_pages()
    }

    /// Returns the atlas `D2Array` texture view.
    ///
    /// Growth, spilling, and compaction replace the texture, so take the view
    /// when binding it, not before the frame's text is prepared.
    #[inline]
    pub fn texture_view(&self) -> &wgpu::TextureView {
        &self.texture_view
    }

    /// Returns the current atlas page side length in texels.
    #[inline]
    pub fn size(&self) -> u32 {
        self.texture.width()
    }

    /// Returns the number of array layers currently allocated on the GPU texture.
    #[inline]
    pub fn gpu_page_count(&self) -> u32 {
        self.texture.depth_or_array_layers()
    }

    /// Returns the generation counter.
    ///
    /// Increments whenever an eviction frees glyphs, after which a location
    /// read before may hold another glyph. The text instance cache drops
    /// instances made under an older generation.
    #[inline]
    pub fn generation(&self) -> u64 {
        self.packer.generation()
    }

    /// Looks up a cached glyph, keeping it resident for the current frame.
    pub fn get(&mut self, key: &GlyphKey) -> Option<AtlasGlyph> {
        self.packer
            .get(key)
            .map(|(location, &bearing)| AtlasGlyph::new(location, bearing))
    }

    /// Whether the atlas refused `key` before and still has no room for it.
    ///
    /// Ask after a [`get`](Self::get) that found nothing and before rasterizing:
    /// `true` means an [`insert`](Self::insert) would fail, so the glyph's
    /// pixels are not worth making. A refusal lasts the frame it happened in.
    /// In a later frame the glyph's size is tried against what that frame has
    /// drawn so far, evicting nothing, and `false` means it now fits. A
    /// refusal no frame asks about is forgotten.
    pub fn refuses(&mut self, key: &GlyphKey) -> bool {
        self.packer.refuses(key)
    }

    /// Keeps the glyphs on `rows` resident for the current frame: a run drawn
    /// from cached instances uses them without looking them up.
    pub(crate) fn keep(&mut self, rows: &AtlasRows) {
        self.packer.keep(rows);
    }

    /// Ends the frame: glyphs it drew may be evicted from the next one on, and
    /// trailing spill pages idle for 300+ frames are dropped from the packer.
    ///
    /// Call [`compact`](Self::compact) (which the compositor calls
    /// automatically at frame end) to shrink the backing GPU texture array
    /// immediately after idle spill pages are released.
    pub fn end_frame(&mut self) {
        self.packer.end_frame();
    }

    /// Compacts the backing GPU `texture_2d_array` when trailing idle spill
    /// pages were released by [`end_frame`](Self::end_frame), copying remaining
    /// live layers intact and dropping the larger texture. Returns `true` if
    /// the GPU texture was replaced.
    pub fn compact(&mut self, queue: &wgpu::Queue) -> bool {
        let target_side = self.packer.side();
        let target_layers = self.packer.page_count();
        if let Some(resized) = resize_atlas_texture(
            &self.device,
            queue,
            &self.texture,
            target_side,
            target_layers,
            Self::create_texture,
        ) {
            tracing::info!(
                side = target_side,
                pages = target_layers,
                cached_glyphs = self.packer.len(),
                "Compacted glyph atlas texture array"
            );
            self.texture_view = atlas_texture_view(&resized);
            self.texture = resized;
            return true;
        }
        false
    }

    /// Inserts a glyph rasterized at `placement` into the atlas.
    ///
    /// The glyph data should be grayscale (one byte per pixel), `placement`'s
    /// width by its height. A glyph already cached returns where it is.
    ///
    /// When nothing fits, page 0 grows up to `max_size`, cold shelves are
    /// reclaimed, spill pages allocate up to `max_pages`, and at the page cap
    /// least-recently-used unpinned shelves are evicted across all pages.
    ///
    /// # Errors
    ///
    /// Returns [`AtlasError::Full`] when the glyphs the current frame uses fill
    /// all pages at `max_size`, or the glyph alone is larger than `max_size`.
    /// The atlas [`refuses`](Self::refuses) the glyph from then on.
    pub fn insert(
        &mut self,
        queue: &wgpu::Queue,
        key: GlyphKey,
        placement: GlyphPlacement,
        data: &[u8],
    ) -> Result<AtlasGlyph, AtlasError> {
        if let Some(glyph) = self.get(&key) {
            return Ok(glyph);
        }
        let GlyphPlacement {
            left,
            top,
            width,
            height,
        } = placement;
        let bearing = Bearing { left, top };
        let placed = self.packer.insert(key, width, height, bearing);
        if let Some(resized) = resize_atlas_texture(
            &self.device,
            queue,
            &self.texture,
            self.packer.side(),
            self.packer.page_count(),
            Self::create_texture,
        ) {
            tracing::info!(
                new_size = self.packer.side(),
                pages = self.packer.page_count(),
                cached_glyphs = self.packer.len(),
                "Resized glyph atlas texture array"
            );
            self.texture_view = atlas_texture_view(&resized);
            self.texture = resized;
        }
        for (page, rows) in self.packer.take_freed_rows() {
            clear_rows(queue, &self.texture, page, rows, 1);
        }
        for rect in self.packer.take_freed_rects() {
            clear_rect(queue, &self.texture, rect, 1);
        }
        let location = placed.map_err(|Full| AtlasError::Full {
            cached_glyphs: self.packer.len(),
            atlas_size: self.size(),
        })?;

        if !location.is_empty() && !data.is_empty() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: location.x,
                        y: location.y,
                        z: location.page,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        Ok(AtlasGlyph::new(location, bearing))
    }

    /// Returns the number of cached glyphs.
    #[inline]
    pub fn glyph_count(&self) -> usize {
        self.packer.len()
    }

    /// Returns true if the atlas has no cached glyphs.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.packer.len() == 0
    }

    /// Returns `(texels covered by glyphs, total texels across active pages)`.
    #[inline]
    pub fn usage(&self) -> (u64, u64) {
        let side = u64::from(self.size());
        (
            self.packer.texels_used(),
            side * side * u64::from(self.page_count()),
        )
    }

    /// Returns the atlas fill percentage (0.0 to 100.0).
    ///
    /// A full atlas is a working cache, not a fault: at its maximum it evicts
    /// what the frame does not draw.
    #[inline]
    pub fn fill_percentage(&self) -> f32 {
        self.packer.fill_percentage()
    }

    /// Returns true if the atlas is more than 80% full.
    #[inline]
    pub fn is_nearly_full(&self) -> bool {
        self.fill_percentage() > 80.0
    }

    /// Returns atlas statistics for monitoring.
    pub fn stats(&self) -> AtlasStats {
        self.packer.stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyph() -> GlyphKey {
        GlyphKey::new_raster(
            FontId::dummy(),
            7,
            16.0,
            SubpixelBin::Zero,
            SubpixelBin::Zero,
            GlyphKeyFlags::EMPTY,
            0,
        )
    }

    #[test]
    fn a_dilated_glyph_is_keyed_apart_from_a_plain_one() {
        let plain = glyph();
        assert_eq!(plain.dilation(), 0.0);
        assert_eq!(plain, glyph().with_dilation(0.0));
        let thick = glyph().with_dilation(0.25);
        assert_eq!(thick.dilation(), 0.25);
        assert_ne!(thick, plain);
        assert_ne!(thick, glyph().with_dilation(0.2));
    }

    #[test]
    fn a_distance_that_moves_nothing_is_the_plain_key() {
        let plain = glyph();
        for distance in [-0.0, -0.25, f32::NAN] {
            assert_eq!(glyph().with_dilation(distance), plain, "{distance}");
        }
    }

    #[test]
    fn a_location_reads_as_its_texel_rectangle() {
        let location = GlyphLocation {
            x: 256,
            y: 128,
            width: 64,
            height: 32,
            page: 0,
        };
        assert_eq!(location.uv(), [256.0, 128.0, 320.0, 160.0]);
    }

    #[test]
    fn a_location_without_texels_is_empty() {
        assert!(GlyphLocation::empty().is_empty());
        let line = GlyphLocation {
            x: 3,
            y: 4,
            width: 5,
            height: 0,
            page: 0,
        };
        assert!(line.is_empty());
    }

    #[test]
    fn extent_keeps_a_request_the_device_allows() {
        assert_eq!(atlas_extent(1024, 4096, 8192), (1024, 4096));
    }

    #[test]
    fn extent_clamps_to_the_device_limit() {
        assert_eq!(atlas_extent(1024, 8192, 4096), (1024, 4096));
        assert_eq!(atlas_extent(8192, 16384, 4096), (4096, 4096));
    }

    #[test]
    fn extent_max_below_start_means_no_growth() {
        assert_eq!(atlas_extent(2048, 1024, 8192), (2048, 2048));
    }

    #[test]
    fn extent_is_never_empty() {
        assert_eq!(atlas_extent(0, 0, 8192), (1, 1));
    }

    #[test]
    fn growth_doubles_up_to_the_max() {
        assert_eq!(grown_size(1024, 4096), 2048);
        assert_eq!(grown_size(2048, 3000), 3000);
        assert_eq!(grown_size(4096, 4096), 4096);
        assert_eq!(grown_size(u32::MAX, u32::MAX), u32::MAX);
    }

    #[test]
    fn default_max_pages_bounds_raster_atlas_memory() {
        assert_eq!(GlyphAtlas::DEFAULT_MAX_PAGES, 4);
        assert_eq!(atlas_max_pages(GlyphAtlas::DEFAULT_MAX_PAGES, 256), 4);
        assert_eq!(atlas_max_pages(8, 2), 2);
        assert_eq!(atlas_max_pages(0, 256), 1);
        let max_bytes = u64::from(GlyphAtlas::DEFAULT_MAX_SIZE)
            * u64::from(GlyphAtlas::DEFAULT_MAX_SIZE)
            * u64::from(GlyphAtlas::DEFAULT_MAX_PAGES);
        assert_eq!(max_bytes, 64 * 1024 * 1024);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// Growing from any extent reaches the maximum and never passes the
        /// device limit, so no growth step creates an invalid texture.
        #[test]
        fn growth_stays_within_the_device(
            size in 0_u32..40_000,
            max_size in 0_u32..40_000,
            device_limit in 1_u32..=32_768,
        ) {
            let (start, max) = atlas_extent(size, max_size, device_limit);
            prop_assert!(1 <= start && start <= max && max <= device_limit);
            let mut edge = start;
            while edge < max {
                edge = grown_size(edge, max);
                prop_assert!(edge <= device_limit);
            }
            prop_assert_eq!(edge, max);
        }
    }
}
