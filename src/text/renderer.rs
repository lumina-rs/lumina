//! Text rendering context with cosmic-text integration.

#![allow(clippy::too_many_arguments)]

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::Range;

use cosmic_text::{
    Attrs, Buffer, BufferLine, Family, FontSystem, LayoutGlyph, LayoutLine, ShapeGlyph, ShapeSpan,
    ShapeWord, Shaping, Style, Weight, Wrap,
};

use super::SCREEN_GLYPHS;
use crate::cache_budget::{Stamped, evict_unused};

/// Bytes of shaped buffers kept for runs the last frame did not use: a screen
/// of glyphs, each shaped and laid out.
const UNUSED_BUFFER_BUDGET: u64 = (SCREEN_GLYPHS
    * (std::mem::size_of::<ShapeGlyph>() + std::mem::size_of::<LayoutGlyph>()))
    as u64;

/// The browser's UI language (`navigator.language`), if available.
#[cfg(target_arch = "wasm32")]
fn navigator_locale() -> Option<String> {
    web_sys::window().and_then(|w| w.navigator().language())
}

/// True for codepoints that should never be reported as missing font
/// coverage: characters that legitimately shape to `.notdef` in some fonts,
/// or that render as nothing and thus need no glyph. Fetching a fallback
/// font for these would be a wasted request that can never resolve.
///
/// The list is the small set of default-ignorable ranges that appear in real
/// text — joiners, directional marks, variation selectors, BOM — not a full
/// Unicode `Default_Ignorable_Code_Point` table; anything outside it that
/// shapes to `.notdef` is genuinely missing coverage.
fn is_coverage_exempt(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_control()
        || matches!(u32::from(ch),
            0x200B..=0x200F     // ZWSP, ZWNJ, ZWJ, LRM, RLM
            | 0x2060..=0x2064   // word joiner, invisible math operators
            | 0xFE00..=0xFE0F   // variation selectors
            | 0xFEFF            // BOM / zero-width no-break space
            | 0xE0100..=0xE01EF // variation selectors supplement
        )
}

/// Cache key for shaped text buffers: everything that determines a run's
/// *shaping*. Width is deliberately absent — it only determines line
/// breaking, which the cached buffer redoes on demand (see
/// [`BufferCacheEntry::lay_out_at`]).
///
/// Uses bit representation of floats for exact equality comparison,
/// avoiding floating-point comparison issues.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct BufferCacheKey {
    /// Hash of text content.
    content_hash: u64,
    /// Font size as bits (for exact floating point comparison).
    font_size_bits: u32,
    /// Line height as bits.
    line_height_bits: u32,
    /// Letter spacing as bits (normalized so -0.0 and +0.0 share a slot).
    letter_spacing_bits: u32,
    /// Scale factor as bits (cache is invalidated on scale change).
    scale_bits: u32,
    /// Hash of font family name (0 = default font).
    font_family_hash: u64,
    /// Font weight (0 = default/Normal).
    font_weight: u16,
    /// Font style (0 = Normal, 1 = Italic, 2 = Oblique).
    font_style: u8,
    /// How the run is ellipsized.
    ellipsize: Ellipsize,
    /// Hash of OpenType font features (0 = no features).
    font_features_hash: u64,
    /// Hash of styled spans (0 = uniform plain text).
    spans_hash: u64,
    /// Explicit paragraph base direction (None = UAX #9 auto-detect).
    direction: Option<crate::api::ResolvedDirection>,
}

/// How a run truncates, as the buffer cache keys it: which end takes the
/// ellipsis, and after how many wrapped lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) struct Ellipsize {
    mode: EllipsizeMode,
    /// Lines shown before the ellipsis; the mode ignores it when `None`.
    lines: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
enum EllipsizeMode {
    #[default]
    None,
    End,
    Middle,
}

impl Ellipsize {
    pub(crate) const NONE: Self = Self {
        mode: EllipsizeMode::None,
        lines: 1,
    };

    /// The ellipsizing an overflow mode asks for: single-line modes truncate
    /// their one line, a capped wrap truncates its last permitted line, and
    /// clip or unlimited wrap truncate nothing.
    pub(crate) fn for_overflow(overflow: crate::api::TextOverflow) -> Self {
        use crate::api::TextOverflow;
        match overflow {
            TextOverflow::Ellipsis => Self {
                mode: EllipsizeMode::End,
                lines: 1,
            },
            TextOverflow::MiddleEllipsis => Self {
                mode: EllipsizeMode::Middle,
                lines: 1,
            },
            TextOverflow::Wrap {
                max_lines: Some(lines),
            } => Self {
                mode: EllipsizeMode::End,
                lines: lines.max(1),
            },
            TextOverflow::Clip | TextOverflow::Wrap { max_lines: None } => Self::NONE,
        }
    }

    fn is_none(self) -> bool {
        self.mode == EllipsizeMode::None
    }
}

impl BufferCacheKey {
    #[cfg(test)]
    fn new(content: &str, font_size: f32, line_height: f32, scale: f32) -> Self {
        Self::with_family(
            content,
            font_size,
            line_height,
            0.0,
            scale,
            None,
            None,
            None,
            Ellipsize::NONE,
            None,
            &[],
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn with_family(
        content: &str,
        font_size: f32,
        line_height: f32,
        letter_spacing: f32,
        scale: f32,
        font_family: Option<&str>,
        font_weight: Option<u16>,
        font_style: Option<crate::api::FontStyle>,
        ellipsize: Ellipsize,
        font_features: Option<&crate::api::FontFeatures>,
        spans: &[crate::api::StyledSpan],
        direction: Option<crate::api::ResolvedDirection>,
    ) -> Self {
        // Use a fast hash for the content
        let mut hasher = crate::hash::FastHasher::default();
        content.hash(&mut hasher);

        let font_family_hash = if let Some(family) = font_family {
            let mut fh = crate::hash::FastHasher::default();
            family.hash(&mut fh);
            fh.finish()
        } else {
            0
        };

        let font_features_hash = match font_features {
            Some(features) if !features.is_empty() => {
                let mut fh = crate::hash::FastHasher::default();
                features.hash(&mut fh);
                fh.finish()
            }
            _ => 0,
        };

        let spans_hash = if spans.is_empty() {
            0
        } else {
            let mut sh = crate::hash::FastHasher::default();
            crate::api::text_content::hash_styled_spans(spans, &mut sh);
            sh.finish()
        };

        let letter_spacing_bits = if letter_spacing == 0.0 {
            0.0f32.to_bits()
        } else {
            letter_spacing.to_bits()
        };

        Self {
            content_hash: hasher.finish(),
            font_size_bits: font_size.to_bits(),
            line_height_bits: line_height.to_bits(),
            letter_spacing_bits,
            scale_bits: scale.to_bits(),
            font_family_hash,
            font_weight: font_weight.unwrap_or(0),
            font_style: font_style
                .map(|s| match s {
                    crate::api::FontStyle::Normal => 0,
                    crate::api::FontStyle::Italic => 1,
                    crate::api::FontStyle::Oblique => 2,
                })
                .unwrap_or(0),
            ellipsize,
            font_features_hash,
            spans_hash,
            direction,
        }
    }
}

/// The width a buffer is laid out at, as the bits of the *physical* width;
/// `None` is unbounded (a single line).
type LaidOutWidth = Option<u32>;

/// Converts a logical wrap width to the [`LaidOutWidth`] it keys.
fn physical_width_bits(max_width: Option<f32>, scale: f32) -> LaidOutWidth {
    max_width.map(|w| (w * scale).to_bits())
}

/// Number of width → size results a cache entry remembers.
///
/// Taffy probes a text leaf at a handful of widths per layout (min-content,
/// max-content, its definite width); four slots hold them all so the
/// repeated probes within one layout never relayout the buffer.
const MEASURE_MEMO_SLOTS: usize = 4;

/// Sizes an entry has already been measured at, by width. FIFO-replaced;
/// never invalidated, because an entry's shaping never changes.
#[derive(Default)]
struct MeasureMemo {
    slots: [Option<(LaidOutWidth, (f32, f32))>; MEASURE_MEMO_SLOTS],
    next: usize,
}

impl MeasureMemo {
    fn get(&self, width: LaidOutWidth) -> Option<(f32, f32)> {
        self.slots
            .iter()
            .flatten()
            .find(|(w, _)| *w == width)
            .map(|(_, size)| *size)
    }

    fn insert(&mut self, width: LaidOutWidth, size: (f32, f32)) {
        self.slots[self.next] = Some((width, size));
        self.next = (self.next + 1) % MEASURE_MEMO_SLOTS;
    }
}

/// One shaped run in the buffer cache: shaped once, laid out at whatever
/// width and alignment were last asked for.
struct BufferCacheEntry {
    buffer: Buffer,
    /// Width the buffer's line layout currently reflects.
    laid_out_width: LaidOutWidth,
    /// Alignment the buffer's line layout currently reflects.
    laid_out_align: Option<cosmic_text::Align>,
    /// Sizes measured at earlier widths, so size-only queries skip layout.
    measured: MeasureMemo,
    /// Frame number when this entry was last accessed.
    last_access_frame: u64,
    /// [`buffer_bytes`] of the buffer as last laid out.
    bytes: usize,
}

impl Stamped for BufferCacheEntry {
    fn last_used(&self) -> u64 {
        self.last_access_frame
    }

    fn bytes(&self) -> u64 {
        (std::mem::size_of::<(BufferCacheKey, Self)>() + self.bytes) as u64
    }
}

impl BufferCacheEntry {
    /// Lays the buffer out at `(width, align)` unless it already is. Line
    /// breaking and alignment run over the cached shaping — cosmic-text keeps
    /// the shaped glyph runs across size/align changes and only redoes layout.
    /// Returns whether a relayout ran.
    fn lay_out_at(
        &mut self,
        width: LaidOutWidth,
        align: Option<cosmic_text::Align>,
        font_system: &mut FontSystem,
    ) -> bool {
        if self.laid_out_width == width && self.laid_out_align == align {
            return false;
        }
        if self.laid_out_align != align {
            for line in &mut self.buffer.lines {
                line.set_align(align);
            }
            self.laid_out_align = align;
        }
        if self.laid_out_width != width {
            self.buffer.set_size(width.map(f32::from_bits), None);
            self.laid_out_width = width;
        }
        self.buffer.shape_until_scroll(font_system, false);
        self.bytes = buffer_bytes(&self.buffer);
        true
    }
}

/// The heap a shaped buffer holds, in bytes: its text and its shaped and
/// laid-out glyphs, the parts that grow with the run. Attribute spans and
/// spare capacity are left out.
fn buffer_bytes(buffer: &Buffer) -> usize {
    use std::mem::size_of;
    buffer
        .lines
        .iter()
        .map(|line| {
            let shaped = line.shape_opt().map_or(0, |shape| {
                shape
                    .spans
                    .iter()
                    .map(|span| {
                        let words: usize = span
                            .words
                            .iter()
                            .map(|word| {
                                size_of::<ShapeWord>() + word.glyphs.len() * size_of::<ShapeGlyph>()
                            })
                            .sum();
                        size_of::<ShapeSpan>() + words
                    })
                    .sum()
            });
            let laid_out = line.layout_opt().map_or(0, |lines| {
                lines
                    .iter()
                    .map(|line| {
                        size_of::<LayoutLine>() + line.glyphs.len() * size_of::<LayoutGlyph>()
                    })
                    .sum()
            });
            size_of::<BufferLine>() + line.text().len() + shaped + laid_out
        })
        .sum()
}

/// A rasterized glyph as the atlas stores it: one coverage byte per pixel.
/// A colour glyph keeps its alpha, a subpixel mask the mean of its channels.
fn coverage(image: cosmic_text::SwashImage) -> Vec<u8> {
    match image.content {
        cosmic_text::SwashContent::Mask => image.data,
        cosmic_text::SwashContent::Color => {
            let (pixels, _) = image.data.as_chunks::<4>();
            pixels.iter().map(|&[_, _, _, a]| a).collect()
        }
        cosmic_text::SwashContent::SubpixelMask => {
            let (pixels, _) = image.data.as_chunks::<3>();
            pixels
                .iter()
                .map(|&[r, g, b]| ((u16::from(r) + u16::from(g) + u16::from(b)) / 3) as u8)
                .collect()
        }
    }
}

/// Statistics for buffer cache performance monitoring.
#[derive(Debug, Clone, Copy, Default)]
#[non_exhaustive]
pub struct BufferCacheStats {
    /// Number of cache hits this session.
    pub hits: u64,
    /// Number of cache misses this session.
    pub misses: u64,
    /// Hits that needed the buffer laid out at a different width.
    pub relayouts: u64,
    /// Current number of cached buffers.
    pub entries: usize,
    /// Bytes the cache holds: each run's text, its shaped and laid-out
    /// glyphs, and its slot in the cache.
    pub bytes: u64,
    /// Buffers dropped because runs no frame used outgrew the budget for them
    /// ([`TextRenderer::set_unused_buffer_budget`]).
    pub evictions: u64,
}

/// Specification for shaping a text run via [`TextRenderer::shape_buffer`].
///
/// Covers optional wrapping width, font family, weight, style, overflow
/// ellipsizing, OpenType features, and per-range styled spans in a single
/// builder without combinatorial method explosion.
#[derive(Debug, Clone, Copy)]
pub struct TextRun<'a> {
    text: &'a str,
    font_size: f32,
    line_height: f32,
    letter_spacing: f32,
    max_width: Option<f32>,
    font_family: Option<&'a str>,
    font_weight: Option<u16>,
    font_style: Option<crate::api::FontStyle>,
    overflow: Option<crate::api::TextOverflow>,
    font_features: Option<&'a crate::api::FontFeatures>,
    spans: &'a [crate::api::StyledSpan],
    direction: Option<crate::api::ResolvedDirection>,
    align: Option<crate::api::TextAlign>,
}

impl<'a> TextRun<'a> {
    /// Creates a new text run specification with required text and metrics
    /// (in logical pixels).
    #[inline]
    pub const fn new(text: &'a str, font_size: f32, line_height: f32) -> Self {
        Self {
            text,
            font_size,
            line_height,
            letter_spacing: 0.0,
            max_width: None,
            font_family: None,
            font_weight: None,
            font_style: None,
            overflow: None,
            font_features: None,
            spans: &[],
            direction: None,
            align: None,
        }
    }

    /// Sets run-level letter spacing (tracking) in logical pixels.
    ///
    /// Applied during shaping so line wrapping, alignment, truncation, cursor
    /// positions, and selection rectangles match rendered glyphs.
    #[inline]
    pub const fn letter_spacing(mut self, spacing: f32) -> Self {
        self.letter_spacing = spacing;
        self
    }

    /// Constrains layout to a maximum width in logical pixels (enables wrapping
    /// or ellipsizing depending on [`overflow`](Self::overflow)).
    #[inline]
    pub const fn max_width(mut self, width: f32) -> Self {
        self.max_width = Some(width);
        self
    }

    /// Sets an optional maximum layout width in logical pixels.
    #[inline]
    pub const fn max_width_opt(mut self, width: Option<f32>) -> Self {
        self.max_width = width;
        self
    }

    /// Requests a named font family from `fontdb` (falls back to sans-serif if
    /// unavailable).
    #[inline]
    pub const fn font_family(mut self, family: &'a str) -> Self {
        self.font_family = Some(family);
        self
    }

    /// Sets an optional font family name.
    #[inline]
    pub const fn font_family_opt(mut self, family: Option<&'a str>) -> Self {
        self.font_family = family;
        self
    }

    /// Sets a numeric font weight (100–900).
    #[inline]
    pub const fn font_weight(mut self, weight: u16) -> Self {
        self.font_weight = Some(weight);
        self
    }

    /// Sets an optional numeric font weight (100–900).
    #[inline]
    pub const fn font_weight_opt(mut self, weight: Option<u16>) -> Self {
        self.font_weight = weight;
        self
    }

    /// Sets the font style (normal, italic, oblique).
    #[inline]
    pub const fn font_style(mut self, style: crate::api::FontStyle) -> Self {
        self.font_style = Some(style);
        self
    }

    /// Sets an optional font style.
    #[inline]
    pub const fn font_style_opt(mut self, style: Option<crate::api::FontStyle>) -> Self {
        self.font_style = style;
        self
    }

    /// Configures overflow behavior (end/middle ellipsis, max-lines wrap).
    #[inline]
    pub const fn overflow(mut self, overflow: crate::api::TextOverflow) -> Self {
        self.overflow = Some(overflow);
        self
    }

    /// Applies OpenType font features during shaping.
    #[inline]
    pub const fn font_features(mut self, features: &'a crate::api::FontFeatures) -> Self {
        self.font_features = Some(features);
        self
    }

    /// Sets optional OpenType font features.
    #[inline]
    pub const fn font_features_opt(
        mut self,
        features: Option<&'a crate::api::FontFeatures>,
    ) -> Self {
        self.font_features = features;
        self
    }

    /// Attaches per-range styled spans over byte ranges of `text`.
    #[inline]
    pub const fn spans(mut self, spans: &'a [crate::api::StyledSpan]) -> Self {
        self.spans = spans;
        self
    }

    /// Forces the UAX #9 paragraph base direction for every line in this run.
    ///
    /// When omitted (`None`), `cosmic-text` infers each paragraph's base
    /// direction from its first strong directional character.
    #[inline]
    pub const fn direction(mut self, direction: crate::api::ResolvedDirection) -> Self {
        self.direction = Some(direction);
        self
    }

    /// Sets an optional explicit paragraph base direction.
    #[inline]
    pub const fn direction_opt(mut self, direction: Option<crate::api::ResolvedDirection>) -> Self {
        self.direction = direction;
        self
    }

    /// Sets the logical horizontal alignment for wrapped/bounded lines in this
    /// run, resolved against [`direction`](Self::direction) (defaulting to LTR).
    #[inline]
    pub const fn align(mut self, align: crate::api::TextAlign) -> Self {
        self.align = Some(align);
        self
    }

    /// Sets an optional logical horizontal alignment.
    #[inline]
    pub const fn align_opt(mut self, align: Option<crate::api::TextAlign>) -> Self {
        self.align = align;
        self
    }
}

/// A run to shape: the inputs that pick a cache entry, minus width and alignment.
struct RunSpec<'a> {
    text: &'a str,
    spans: &'a [crate::api::StyledSpan],
    font_size: f32,
    line_height: f32,
    letter_spacing: f32,
    font_family: Option<&'a str>,
    font_weight: Option<u16>,
    font_style: Option<crate::api::FontStyle>,
    ellipsize: Ellipsize,
    font_features: Option<&'a crate::api::FontFeatures>,
    direction: Option<crate::api::ResolvedDirection>,
}

impl RunSpec<'_> {
    fn key(&self, scale: f32) -> BufferCacheKey {
        BufferCacheKey::with_family(
            self.text,
            self.font_size,
            self.line_height,
            self.letter_spacing,
            scale,
            self.font_family,
            self.font_weight,
            self.font_style,
            self.ellipsize,
            self.font_features,
            self.spans,
            super::bidi::effective_shaping_direction(self.text, self.direction),
        )
    }
}

/// Measures a laid-out buffer in logical pixels: the widest line and the
/// bottom of the last line.
fn measure_buffer(buffer: &Buffer, scale: f32) -> (f32, f32) {
    let mut width: f32 = 0.0;
    let mut height: f32 = 0.0;
    for run in buffer.layout_runs() {
        width = width.max(run.line_w);
        height = height.max(run.line_top + run.line_height);
    }
    (width / scale, height / scale)
}

use crate::backend::buffers::{GlyphLayer, StyledTextInstance, TextInstance};
use crate::layout::TextMeasurer;

use super::color_atlas::{srgb_premul_to_linear_premul_srgb, straight_srgb_to_linear_premul_srgb};
use super::raster_placement::{RasterPlacement, RasterQuad, on_pixel_grid};
use super::rasterizer::GlyphRasterizer;
use super::size::shaping_metrics;
use super::snap::snap_origin;
use super::{
    AtlasGlyph, ColorGlyphAtlas, GlyphAtlas, GlyphDilation, GlyphHinting, GlyphKey, TextStyle,
    TextTransform,
};

mod cursor;
mod prepare;
#[cfg(feature = "text-sdf")]
mod sdf;
#[cfg(test)]
mod tests;

pub use cursor::{CursorAffinity, TextCursor, TextSelection};
pub use prepare::TextPrepareOptions;

/// Which atlas a resolved glyph was placed into.
enum ResolvedGlyph {
    Mask(AtlasGlyph),
    Color(AtlasGlyph),
}

/// A rasterized glyph quad tagged with its destination lane.
enum RoutedQuad {
    Mask(RasterQuad),
    Color(RasterQuad),
}

/// Text rendering context.
///
/// Handles text shaping, glyph rasterization, and atlas management. Supports
/// HiDPI displays by internally scaling font metrics for crisp rendering while
/// keeping all API coordinates in logical pixels.
///
/// ## Buffer Caching
///
/// Text shaping (via HarfBuzz) is expensive. This renderer caches shaped buffers
/// keyed by content hash, font size, line height, and max width. Cache hits return
/// cloned buffers without re-shaping.
///
/// Every run a frame shapes, measures or draws stays cached however many there
/// are. Runs a frame did not use are kept up to a budget in bytes
/// ([`set_unused_buffer_budget`](Self::set_unused_buffer_budget)) and evicted
/// least recently used first past it. A frame ends at
/// [`end_frame`](Self::end_frame), which the compositor calls after each render
/// call; without it every run belongs to one frame and none is evicted.
pub struct TextRenderer {
    font_system: FontSystem,
    /// Rasterizes a glyph the atlas does not hold.
    rasterizer: GlyphRasterizer,
    /// Display scale factor (1.0 = standard, 2.0 = Retina)
    scale_factor: f32,
    /// Whether raster glyphs are fitted to the pixel grid.
    glyph_hinting: GlyphHinting,
    /// Whether glyphs are drawn heavier than their outlines.
    glyph_dilation: GlyphDilation,
    /// Shaped text buffers, one per run, each re-laid-out in place when a
    /// different width is asked for. A drag-resize therefore costs line
    /// breaking per run per frame, never shaping.
    buffer_cache: HashMap<BufferCacheKey, BufferCacheEntry>,
    /// Bytes of shaped buffers kept for runs the last frame did not use.
    unused_buffer_budget: u64,
    /// The frame runs are stamped with when used.
    current_frame: u64,
    /// Cache statistics.
    cache_stats: BufferCacheStats,
    /// Font family names known to fontdb, built at init.  Used to detect
    /// virtual/alias names that fontdb can't resolve, so we can fall back to
    /// `Family::SansSerif` instead.
    known_families: HashSet<String>,
    /// OpenType features a family is shaped with unless the run sets the
    /// same tag itself, keyed by family name. Runs that name no family are
    /// looked up under the generic sans-serif family they resolve to. Set
    /// via [`set_family_default_features`].
    ///
    /// [`set_family_default_features`]: Self::set_family_default_features
    family_default_features: HashMap<String, crate::api::FontFeatures>,
    /// Monotonic counter bumped on every successful [`load_font_data`] call.
    /// Consumers holding shaped artifacts (the compositor's text instance
    /// cache) compare generations to detect that their cached output was
    /// produced before a font load and must be regenerated.
    ///
    /// [`load_font_data`]: Self::load_font_data
    font_generation: u64,
    /// Codepoints that shaped to `.notdef` since the last
    /// [`take_missing_coverage`] — no loaded font covers them. A `BTreeSet`
    /// so the drain order is deterministic.
    ///
    /// [`take_missing_coverage`]: Self::take_missing_coverage
    missing_coverage: BTreeSet<char>,
    /// Glyphs left out since the last [`take_skipped_glyphs`] because the
    /// atlas had no room for them.
    ///
    /// [`take_skipped_glyphs`]: Self::take_skipped_glyphs
    skipped_glyphs: usize,
    /// Glyphs drawn stretched from a smaller raster since the last
    /// [`take_degraded_glyphs`].
    ///
    /// [`take_degraded_glyphs`]: Self::take_degraded_glyphs
    degraded_glyphs: usize,
    /// Glyphs turned into texels, as coverage or as a distance field, since
    /// the renderer was made.
    glyphs_rasterized: u64,
    /// Per-face shared byte buffers and collection face indices for SDF
    /// generation, populated lazily from `fontdb` (`Arc::clone` for binary and
    /// shared-file faces; one `std::fs::read` per file-backed system face).
    /// Invalidated whenever `sdf_face_cache_gen != font_generation`.
    #[cfg(feature = "text-sdf")]
    sdf_face_cache: HashMap<fontdb::ID, (crate::text::sdf_generator::SharedFontBytes, u32)>,
    /// `font_generation` at which `sdf_face_cache` was last validated.
    #[cfg(feature = "text-sdf")]
    sdf_face_cache_gen: u64,
}

impl TextRenderer {
    /// Creates a new text renderer with available fonts.
    ///
    /// On native platforms, this scans system font directories and then loads
    /// bundled Inter fonts on top. On WASM, only bundled fonts are loaded
    /// (there are no system fonts to scan). In both cases, when the
    /// `default-fonts` feature is enabled, Inter is available in Regular,
    /// Medium, SemiBold, and Bold weights, and fontdb's generic `SansSerif`
    /// family points to it.
    ///
    /// Additional fonts can be loaded at runtime via [`load_font_data`],
    /// which also invalidates shaped state so existing text picks up the
    /// new coverage.
    ///
    /// [`load_font_data`]: Self::load_font_data
    pub fn new() -> Self {
        Self::new_with_locale(None)
    }

    /// Creates a text renderer loaded with the bundled fonts only, skipping
    /// the system font directory scan.
    ///
    /// Useful for CPU-only layout measurement and headless tests that render
    /// with the bundled Inter family and do not need host-installed fonts.
    /// When the `default-fonts` feature is disabled, falls back to
    /// [`new`](Self::new) so a system sans-serif family is still available.
    pub fn new_bundled() -> Self {
        Self::new_bundled_with_locale(None)
    }

    /// Like [`new_bundled`](Self::new_bundled) with an explicit BCP-47 shaping
    /// locale (defaulting to `"en-US"` when `None`).
    pub fn new_bundled_with_locale(locale: Option<&str>) -> Self {
        #[cfg(feature = "default-fonts")]
        {
            let db = cosmic_text::fontdb::Database::new();
            let locale = locale.unwrap_or("en-US").to_string();
            Self::from_font_system(FontSystem::new_with_locale_and_db(locale, db))
        }
        #[cfg(not(feature = "default-fonts"))]
        {
            Self::new_with_locale(locale)
        }
    }

    /// Creates a text renderer with an explicit BCP-47 shaping locale
    /// (e.g. `"ja-JP"`, `"zh-CN"`).
    ///
    /// The locale drives locale-sensitive shaping — most visibly Han
    /// unification, where the same codepoint renders with different strokes
    /// for Chinese, Japanese, and Korean. It is fixed for the renderer's
    /// lifetime (cosmic-text has no post-construction locale change).
    ///
    /// With `None`: native platforms auto-detect the system locale; WASM
    /// uses the browser's `navigator.language` — the typing user's own
    /// language, which is the right default for form input — falling back
    /// to `"en-US"`.
    pub fn new_with_locale(locale: Option<&str>) -> Self {
        tracing::info!(locale, "Initializing text renderer");
        #[cfg(target_arch = "wasm32")]
        let font_system = {
            let db = cosmic_text::fontdb::Database::new();
            let locale = locale
                .map(str::to_owned)
                .or_else(navigator_locale)
                .unwrap_or_else(|| "en-US".to_string());
            FontSystem::new_with_locale_and_db(locale, db)
        };
        #[cfg(target_os = "android")]
        let font_system = {
            let locale = locale
                .map(str::to_owned)
                .or_else(|| Some(FontSystem::new().locale().to_string()))
                .unwrap_or_else(|| "en-US".to_string());
            let mut db = cosmic_text::fontdb::Database::new();
            load_android_system_fonts(&mut db);
            FontSystem::new_with_locale_and_db_and_fallback(locale, db, AndroidFallback)
        };
        #[cfg(target_os = "ios")]
        let font_system = {
            let locale = locale
                .map(str::to_owned)
                .unwrap_or_else(|| FontSystem::new().locale().to_string());
            let mut db = cosmic_text::fontdb::Database::new();
            load_ios_system_fonts(&mut db);
            FontSystem::new_with_locale_and_db_and_fallback(locale, db, IosFallback)
        };
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        let font_system = match locale {
            Some(locale) => {
                let mut db = cosmic_text::fontdb::Database::new();
                db.load_system_fonts();
                FontSystem::new_with_locale_and_db(locale.to_string(), db)
            }
            None => FontSystem::new(),
        };

        Self::from_font_system(font_system)
    }

    /// The BCP-47 locale text is shaped with.
    pub fn locale(&self) -> &str {
        self.font_system.locale()
    }

    /// Builds a renderer from a pre-constructed [`FontSystem`], layering the
    /// bundled fonts and generic-family configuration on top.
    ///
    /// This is the shared tail of construction: `new()` supplies the
    /// platform-appropriate font system (system scan on native, empty
    /// database on WASM); tests supply a controlled database to get
    /// deterministic coverage regardless of the host's installed fonts.
    fn from_font_system(mut font_system: FontSystem) -> Self {
        // Load bundled Inter (WOFF2-compressed) on all platforms so apps get a
        // guaranteed default font with full weight coverage at ~440 KB instead
        // of ~1.66 MB of raw TTFs.
        #[cfg(feature = "default-fonts")]
        {
            const BUNDLED_INTER: &[&[u8]] = &[
                include_bytes!("../../fonts/Inter-Regular.woff2"),
                include_bytes!("../../fonts/Inter-Medium.woff2"),
                include_bytes!("../../fonts/Inter-SemiBold.woff2"),
                include_bytes!("../../fonts/Inter-Bold.woff2"),
            ];
            let db = font_system.db_mut();
            for woff2 in BUNDLED_INTER {
                match wuff::decompress_woff2(woff2) {
                    Ok(ttf) => db.load_font_data(ttf),
                    Err(e) => tracing::warn!("failed to decompress bundled Inter WOFF2: {e}"),
                }
            }
            db.set_sans_serif_family("Inter");
        }

        // When default-fonts is disabled, configure fontdb's generic
        // sans-serif to a system font that actually exists. The built-in
        // default ("Arial") may not be available on all systems.
        #[cfg(not(feature = "default-fonts"))]
        {
            let families: HashSet<String> = font_system
                .db()
                .faces()
                .flat_map(|face| face.families.iter().map(|f| f.0.clone()))
                .collect();
            let candidates = [
                "Helvetica Neue",
                "Helvetica",
                "Arial",
                "DejaVu Sans",
                "Liberation Sans",
            ];
            if let Some(&name) = candidates.iter().find(|n| families.contains(**n)) {
                font_system.db_mut().set_sans_serif_family(name);
            }
        }

        let known_families = Self::collect_known_families(&font_system);
        Self::configure_generic_families(&mut font_system, &known_families);

        Self::finish_construction(font_system, known_families)
    }

    /// Builds a renderer from an already-configured [`fontdb::Database`]
    /// cloned from [`SharedGpuResources`](crate::compositor::SharedGpuResources),
    /// skipping both system font scanning and bundled WOFF2 decompression so
    /// every compositor sharing the database preserves identical `fontdb::ID`s.
    pub(crate) fn from_prebuilt_database(
        locale: String,
        db: cosmic_text::fontdb::Database,
    ) -> Self {
        #[cfg(target_os = "android")]
        let font_system =
            FontSystem::new_with_locale_and_db_and_fallback(locale, db, AndroidFallback);
        #[cfg(target_os = "ios")]
        let font_system = FontSystem::new_with_locale_and_db_and_fallback(locale, db, IosFallback);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let font_system = FontSystem::new_with_locale_and_db(locale, db);

        let known_families = Self::collect_known_families(&font_system);
        Self::finish_construction(font_system, known_families)
    }

    fn finish_construction(font_system: FontSystem, known_families: HashSet<String>) -> Self {
        Self {
            font_system,
            rasterizer: GlyphRasterizer::new(),
            scale_factor: 1.0,
            glyph_hinting: GlyphHinting::default(),
            glyph_dilation: GlyphDilation::default(),
            buffer_cache: HashMap::new(),
            unused_buffer_budget: UNUSED_BUFFER_BUDGET,
            current_frame: 0,
            cache_stats: BufferCacheStats::default(),
            known_families,
            family_default_features: HashMap::new(),
            font_generation: 0,
            missing_coverage: BTreeSet::new(),
            skipped_glyphs: 0,
            degraded_glyphs: 0,
            glyphs_rasterized: 0,
            #[cfg(feature = "text-sdf")]
            sdf_face_cache: HashMap::new(),
            #[cfg(feature = "text-sdf")]
            sdf_face_cache_gen: 0,
        }
    }

    /// Sets the OpenType features every run in `family` is shaped with
    /// unless the run sets the same tag itself.
    ///
    /// Features belong to a font, not to the renderer: a `cv` tag means
    /// something different in every family, so the defaults are keyed by
    /// family name. Runs that name no family are matched against the
    /// generic sans-serif family they resolve to, so defaults for the
    /// bundled font cover unstyled text too. An empty set removes the entry.
    ///
    /// Clears the shaped-buffer cache and bumps [`font_generation`], the same
    /// invalidation a font load performs; the compositor's wrapper also drops
    /// its rendered-pixel caches.
    ///
    /// [`font_generation`]: Self::font_generation
    pub fn set_family_default_features(
        &mut self,
        family: impl Into<String>,
        features: crate::api::FontFeatures,
    ) {
        let family = family.into();
        if features.is_empty() {
            self.family_default_features.remove(&family);
        } else {
            self.family_default_features.insert(family, features);
        }
        self.clear_buffer_cache();
        self.font_generation += 1;
    }

    /// The default features registered for `family`, if any.
    pub fn family_default_features(&self, family: &str) -> Option<&crate::api::FontFeatures> {
        self.family_default_features.get(family)
    }

    /// Maps CSS generic family keywords (`"monospace"`, `"serif"`,
    /// `"sans-serif"`, `"cursive"`, `"fantasy"`) to their `cosmic_text::Family`.
    fn parse_generic_family(name: &str) -> Option<Family<'static>> {
        if name.eq_ignore_ascii_case("monospace") {
            Some(Family::Monospace)
        } else if name.eq_ignore_ascii_case("serif") {
            Some(Family::Serif)
        } else if name.eq_ignore_ascii_case("sans-serif") {
            Some(Family::SansSerif)
        } else if name.eq_ignore_ascii_case("cursive") {
            Some(Family::Cursive)
        } else if name.eq_ignore_ascii_case("fantasy") {
            Some(Family::Fantasy)
        } else {
            None
        }
    }

    /// Configures fontdb's generic `monospace` and `serif` families to real
    /// installed faces so `font_family("monospace")` / `font_family("serif")`
    /// render with crisp platform defaults instead of missing or legacy names.
    fn configure_generic_families(font_system: &mut FontSystem, known_families: &HashSet<String>) {
        let mono_candidates: &[&str] = &[
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            "Menlo",
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            "SF Mono",
            #[cfg(target_os = "ios")]
            ".SF UI Mono",
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            "Monaco",
            #[cfg(target_os = "windows")]
            "Consolas",
            #[cfg(target_os = "windows")]
            "Cascadia Mono",
            #[cfg(target_os = "android")]
            "Droid Sans Mono",
            #[cfg(target_os = "android")]
            "Roboto Mono",
            "DejaVu Sans Mono",
            "Liberation Mono",
            "Noto Sans Mono",
            "Ubuntu Mono",
            "Menlo",
            "Consolas",
            "Courier New",
        ];
        if let Some(&name) = mono_candidates
            .iter()
            .find(|n| known_families.contains(**n))
        {
            font_system.db_mut().set_monospace_family(name);
        }

        let current_serif = font_system.db().family_name(&Family::Serif).to_string();
        if !known_families.contains(current_serif.as_str()) {
            let serif_candidates = [
                "Georgia",
                "Times New Roman",
                "DejaVu Serif",
                "Liberation Serif",
                "Noto Serif",
                "Droid Serif",
            ];
            if let Some(&name) = serif_candidates
                .iter()
                .find(|n| known_families.contains(**n))
            {
                font_system.db_mut().set_serif_family(name);
            }
        }
    }

    /// Resolves a requested font family string (exact face name or CSS generic
    /// family keyword) to a `cosmic_text::Family` backed by a loaded face,
    /// falling back to `Family::SansSerif` if unavailable.
    fn resolve_family<'a>(&'a self, requested: &'a str) -> Family<'a> {
        if let Some(generic) = Self::parse_generic_family(requested) {
            let resolved_name = self.font_system.db().family_name(&generic);
            if self.known_families.contains(resolved_name) {
                return generic;
            }
            return Family::SansSerif;
        }
        if self.known_families.contains(requested) {
            Family::Name(requested)
        } else {
            Family::SansSerif
        }
    }

    /// The family a run shapes in: its own (or generic target) when fontdb
    /// knows it, otherwise the generic sans-serif family — the same resolution
    /// `shape_buffer` applies to the run's `Attrs`.
    fn effective_family<'a>(&'a self, requested: Option<&'a str>) -> &'a str {
        let family = match requested {
            Some(name) => self.resolve_family(name),
            None => Family::SansSerif,
        };
        match family {
            Family::Name(name) => name,
            Family::Serif => self.font_system.db().family_name(&Family::Serif),
            Family::SansSerif => self.font_system.db().family_name(&Family::SansSerif),
            Family::Cursive => self.font_system.db().family_name(&Family::Cursive),
            Family::Fantasy => self.font_system.db().family_name(&Family::Fantasy),
            Family::Monospace => self.font_system.db().family_name(&Family::Monospace),
        }
    }

    /// The feature list a run is shaped with: the family's defaults, minus
    /// any tag the run sets itself, followed by the run's own features.
    fn resolve_font_features(
        &self,
        family: &str,
        run_features: Option<&crate::api::FontFeatures>,
    ) -> Option<cosmic_text::FontFeatures> {
        let defaults = self.family_default_features.get(family);
        let run = run_features.filter(|f| !f.is_empty());
        if defaults.is_none() && run.is_none() {
            return None;
        }
        let mut resolved = cosmic_text::FontFeatures::new();
        if let Some(defaults) = defaults {
            let overridden =
                |tag: &[u8; 4]| run.is_some_and(|r| r.as_slice().iter().any(|f| &f.tag == tag));
            for f in defaults.as_slice() {
                if !overridden(&f.tag) {
                    resolved.set(cosmic_text::FeatureTag::new(&f.tag), f.value);
                }
            }
        }
        if let Some(run) = run {
            for f in run.as_slice() {
                resolved.set(cosmic_text::FeatureTag::new(&f.tag), f.value);
            }
        }
        Some(resolved)
    }

    /// Collects every family name fontdb currently knows.
    fn collect_known_families(font_system: &FontSystem) -> HashSet<String> {
        font_system
            .db()
            .faces()
            .flat_map(|face| face.families.iter().map(|f| f.0.clone()))
            .collect()
    }

    /// Loads a font and invalidates all shaped state so existing text picks
    /// up the new coverage on its next prepare.
    ///
    /// Accepts TTF, OTF, TTC, WOFF, and WOFF2. The WOFF formats — what
    /// every webfont CDN serves — are detected by magic and decompressed
    /// before entering fontdb, so bytes fetched from e.g.
    /// `fonts.gstatic.com` load directly.
    ///
    /// Returns `true` if the database actually gained at least one face;
    /// malformed data is rejected (by the WOFF decoders or fontdb) and
    /// returns `false`, leaving all caches intact.
    ///
    /// On success the shaped-buffer cache is cleared, the known-families set
    /// is rebuilt (so the font is immediately addressable by name in
    /// `font_family()` lookups), and [`font_generation`] is bumped. The glyph
    /// atlas and SDF caches need no invalidation: their entries are keyed by
    /// font id, and a newly loaded font gets fresh ids.
    ///
    /// Callers are responsible for triggering a redraw; text on screen keeps
    /// its stale shape until the next frame renders. The compositor's
    /// `load_font` wrapper additionally drops its rendered-pixel caches —
    /// prefer it unless you are driving a `TextRenderer` directly.
    ///
    /// [`font_generation`]: Self::font_generation
    pub fn load_font_data(&mut self, data: Vec<u8>) -> bool {
        let decompressed = if data.starts_with(b"wOF2") {
            wuff::decompress_woff2(&data)
        } else if data.starts_with(b"wOFF") {
            wuff::decompress_woff1(&data)
        } else {
            Ok(data)
        };
        let data = match decompressed {
            Ok(opentype) => opentype,
            Err(error) => {
                tracing::warn!(%error, "WOFF decompression failed; font rejected");
                return false;
            }
        };
        let faces_before = self.font_system.db().len();
        self.font_system.db_mut().load_font_data(data);
        let loaded = self.font_system.db().len() > faces_before;
        if loaded {
            self.rebuild_known_families();
            self.clear_buffer_cache();
            self.font_generation += 1;
            tracing::info!(
                faces = self.font_system.db().len(),
                generation = self.font_generation,
                "font loaded, shaped caches invalidated"
            );
        } else {
            tracing::warn!("font data rejected by fontdb (malformed or unsupported format)");
        }
        loaded
    }

    /// Rebuilds the known font families cache from fontdb.
    ///
    /// Call after loading fonts through a path that bypasses
    /// [`load_font_data`] (e.g. writing to `font_system_mut().db_mut()`
    /// directly) so new families are recognized by `font_family()` lookups
    /// instead of falling back to `Family::SansSerif`.
    ///
    /// [`load_font_data`]: Self::load_font_data
    pub fn rebuild_known_families(&mut self) {
        self.known_families = Self::collect_known_families(&self.font_system);
        Self::configure_generic_families(&mut self.font_system, &self.known_families);
    }

    /// Monotonic counter bumped on every successful [`load_font_data`] call.
    ///
    /// Consumers holding shaped artifacts compare generations to detect that
    /// their cached output predates a font load and must be regenerated.
    ///
    /// [`load_font_data`]: Self::load_font_data
    pub fn font_generation(&self) -> u64 {
        self.font_generation
    }

    /// Takes the codepoints that shaped to `.notdef` since the last call —
    /// characters no loaded font covers.
    ///
    /// Font fallback providers poll this per frame and fetch coverage (e.g.
    /// a Noto subset for the missing script), then feed the bytes back
    /// through [`load_font_data`]. The set is drained on return; because
    /// detection runs at shaping time, still-uncovered text reports again
    /// whenever it reshapes — in particular after any font load, which
    /// clears the shaped-buffer cache. Callers own request dedup across
    /// takes.
    ///
    /// Returns codepoints in ascending order. When nothing is missing —
    /// the steady state — this is a branch on an empty set.
    ///
    /// [`load_font_data`]: Self::load_font_data
    pub fn take_missing_coverage(&mut self) -> Vec<char> {
        if self.missing_coverage.is_empty() {
            return Vec::new();
        }
        std::mem::take(&mut self.missing_coverage)
            .into_iter()
            .collect()
    }

    /// Glyphs left out since the last [`take_skipped_glyphs`], left counted.
    ///
    /// [`take_skipped_glyphs`]: Self::take_skipped_glyphs
    pub(crate) fn skipped_glyphs(&self) -> usize {
        self.skipped_glyphs
    }

    /// Glyphs left out since the last call because a full atlas had no room
    /// for them.
    pub(crate) fn take_skipped_glyphs(&mut self) -> usize {
        std::mem::take(&mut self.skipped_glyphs)
    }

    /// Glyphs drawn stretched since the last [`take_degraded_glyphs`], left
    /// counted.
    ///
    /// [`take_degraded_glyphs`]: Self::take_degraded_glyphs
    pub(crate) fn degraded_glyphs(&self) -> usize {
        self.degraded_glyphs
    }

    /// Glyphs drawn since the last call from a raster smaller than their size
    /// on screen, stretched: those past
    /// [`MAX_RASTER_PX_PER_EM`](super::MAX_RASTER_PX_PER_EM).
    pub(crate) fn take_degraded_glyphs(&mut self) -> usize {
        std::mem::take(&mut self.degraded_glyphs)
    }

    /// How many glyphs the renderer has turned into texels, as coverage or as
    /// a distance field, since it was made.
    ///
    /// Rasterizing is what a glyph costs the first time it is drawn. A glyph
    /// an atlas holds costs none, and neither does one an atlas has refused
    /// and still has no room for, so over frames of unchanging text the count
    /// stands still.
    pub fn glyphs_rasterized(&self) -> u64 {
        self.glyphs_rasterized
    }

    /// Records codepoints that shaped to `.notdef` (glyph id 0), meaning
    /// cosmic-text exhausted every loaded font without finding coverage.
    ///
    /// Called at each shaping choke point. Cache hits skip it by
    /// construction — a cached buffer was already scanned when shaped — so
    /// the cost is O(glyphs) per reshape and zero per frame at steady state.
    fn record_missing_coverage(&mut self, buffer: &Buffer) {
        for run in buffer.layout_runs() {
            for glyph in run.glyphs.iter().filter(|g| g.glyph_id == 0) {
                let cluster = run.text.get(glyph.start..glyph.end).unwrap_or("");
                for ch in cluster.chars() {
                    if !is_coverage_exempt(ch) {
                        self.missing_coverage.insert(ch);
                    }
                }
            }
        }
    }

    /// Ends the frame: runs it did not use are evicted, least recently used
    /// first, until their bytes fit the
    /// [unused budget](Self::set_unused_buffer_budget). Runs it used are kept.
    ///
    /// Call once per frame, after its text is measured and drawn. The
    /// compositor calls it at the end of each render call.
    pub fn end_frame(&mut self) {
        let evicted = evict_unused(
            &mut self.buffer_cache,
            self.current_frame,
            self.unused_buffer_budget,
        );
        self.cache_stats.evictions += evicted.len() as u64;
        self.current_frame += 1;
    }

    /// Sets how many bytes of shaped buffers are kept for runs a frame did
    /// not use; past it they are evicted at [`end_frame`](Self::end_frame).
    ///
    /// The default holds a screen of glyphs: 274 columns of 67 lines, a
    /// 1920 × 1080 logical viewport (4K at 2× HiDPI) filled with 12 px text.
    /// Evicted runs are shaped again when next used.
    pub fn set_unused_buffer_budget(&mut self, bytes: u64) {
        self.unused_buffer_budget = bytes;
    }

    /// Returns buffer cache statistics for performance monitoring.
    ///
    /// Use this to verify caching is working (high hit rate) and monitor
    /// memory usage.
    pub fn buffer_cache_stats(&self) -> BufferCacheStats {
        BufferCacheStats {
            entries: self.buffer_cache.len(),
            bytes: self.buffer_cache.values().map(Stamped::bytes).sum(),
            ..self.cache_stats
        }
    }

    /// Clears the buffer cache.
    ///
    /// Call this when fonts change, or to free memory. The cache will
    /// rebuild automatically as text is rendered.
    pub fn clear_buffer_cache(&mut self) {
        self.buffer_cache.clear();
        self.cache_stats = BufferCacheStats::default();
    }

    /// Cached shaped buffer for a run (plain or styled spans), laid out at
    /// `max_width` (logical pixels; `None` = unbounded) with optional explicit
    /// paragraph `direction` and physical `align`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_buffer_for_run(
        &mut self,
        text: &str,
        spans: &[crate::api::StyledSpan],
        font_size: f32,
        line_height: f32,
        letter_spacing: f32,
        max_width: Option<f32>,
        font_family: Option<&str>,
        font_weight: Option<u16>,
        font_style: Option<crate::api::FontStyle>,
        ellipsize: Ellipsize,
        font_features: Option<&crate::api::FontFeatures>,
        direction: Option<crate::api::ResolvedDirection>,
        align: Option<cosmic_text::Align>,
    ) -> Buffer {
        let run = RunSpec {
            text,
            spans,
            font_size,
            line_height,
            letter_spacing,
            font_family,
            font_weight,
            font_style,
            ellipsize,
            font_features,
            direction,
        };
        let key = run.key(self.scale_factor);
        let width = physical_width_bits(max_width, self.scale_factor);
        self.shape_if_absent(&key, width, align, &run);
        let frame = self.current_frame;
        let Some(entry) = self.buffer_cache.get_mut(&key) else {
            // `shape_if_absent` just inserted it; an absent entry can only
            // mean the map was emptied underneath us. Shape uncached.
            return self.shape_uncached(&run, width, align);
        };
        entry.last_access_frame = frame;
        if entry.lay_out_at(width, align, &mut self.font_system) {
            self.cache_stats.relayouts += 1;
        }
        entry.buffer.clone()
    }

    /// Shapes `run` into the cache if no entry exists for `key`, laid out
    /// at `(width, align)`. Counts the lookup as a hit or a miss.
    fn shape_if_absent(
        &mut self,
        key: &BufferCacheKey,
        width: LaidOutWidth,
        align: Option<cosmic_text::Align>,
        run: &RunSpec<'_>,
    ) {
        if self.buffer_cache.contains_key(key) {
            self.cache_stats.hits += 1;
            return;
        }
        self.cache_stats.misses += 1;
        let buffer = self.shape_uncached(run, width, align);
        self.buffer_cache.insert(
            key.clone(),
            BufferCacheEntry {
                bytes: buffer_bytes(&buffer),
                buffer,
                laid_out_width: width,
                laid_out_align: align,
                measured: MeasureMemo::default(),
                last_access_frame: self.current_frame,
            },
        );
    }

    /// Shapes a run from scratch and lays it out at `(width, align)`.
    /// The one place shaping happens for cached runs.
    fn shape_uncached(
        &mut self,
        run: &RunSpec<'_>,
        width: LaidOutWidth,
        align: Option<cosmic_text::Align>,
    ) -> Buffer {
        let metrics = shaping_metrics(run.font_size, run.line_height, self.scale_factor);
        let mut buffer = Buffer::new(&mut self.font_system, metrics);
        // Words never break inside (CSS `overflow-wrap: normal`): a run's
        // min-content width is its longest word, so a shrinkable label
        // measures as words, not as a one-glyph-wide column.
        buffer.set_wrap(Wrap::Word);
        buffer.set_size(width.map(f32::from_bits), None);

        let mut attrs = if let Some(family) = run.font_family {
            Attrs::new().family(self.resolve_family(family))
        } else {
            Attrs::new()
        };

        if let Some(w) = run.font_weight {
            attrs = attrs.weight(Weight(w));
        }

        if let Some(style) = run.font_style {
            attrs = attrs.style(match style {
                crate::api::FontStyle::Normal => Style::Normal,
                crate::api::FontStyle::Italic => Style::Italic,
                crate::api::FontStyle::Oblique => Style::Oblique,
            });
        }

        if run.letter_spacing != 0.0 && run.font_size > 0.0 {
            attrs = attrs.letter_spacing(run.letter_spacing / run.font_size);
        }

        let family = self.effective_family(run.font_family);
        if let Some(features) = self.resolve_font_features(family, run.font_features) {
            attrs = attrs.font_features(features);
        }

        let prepared = super::bidi::prepare_directional_text(run.text, run.direction);
        let shaped_text = prepared.text.as_ref();
        let remapped_spans = prepared.remap_spans(run.spans);
        let resolved = super::spans::resolve_spans(shaped_text, remapped_spans.as_ref());
        if resolved.is_empty() {
            buffer.set_text(shaped_text, &attrs, Shaping::Advanced, align);
        } else {
            let segments: Vec<(&str, Attrs<'_>)> = resolved
                .segments
                .iter()
                .map(|seg| {
                    let slice = &shaped_text[seg.range.clone()];
                    let Some(span_style) = resolved.style_for(seg.style_index) else {
                        return (slice, attrs.clone());
                    };
                    let mut span_attrs = attrs.clone().metadata(seg.style_index);
                    if let Some(ref fam) = span_style.font_family {
                        span_attrs = span_attrs.family(self.resolve_family(fam.as_str()));
                    }
                    if let Some(w) = span_style.weight {
                        span_attrs = span_attrs.weight(Weight(w.to_value()));
                    }
                    if let Some(st) = span_style.style {
                        span_attrs = span_attrs.style(match st {
                            crate::api::FontStyle::Normal => Style::Normal,
                            crate::api::FontStyle::Italic => Style::Italic,
                            crate::api::FontStyle::Oblique => Style::Oblique,
                        });
                    }
                    let effective_size = span_style.font_size.unwrap_or(run.font_size);
                    if let Some(span_size) = span_style.font_size {
                        let span_lh = if run.font_size > 0.0 {
                            run.line_height * (span_size / run.font_size)
                        } else {
                            span_size * 1.25
                        };
                        span_attrs = span_attrs.metrics(shaping_metrics(
                            span_size,
                            span_lh,
                            self.scale_factor,
                        ));
                    }
                    if let Some(ls) = span_style.letter_spacing {
                        if effective_size > 0.0 {
                            span_attrs = span_attrs.letter_spacing(ls / effective_size);
                        }
                    } else if run.letter_spacing != 0.0
                        && span_style.font_size.is_some()
                        && effective_size > 0.0
                    {
                        span_attrs = span_attrs.letter_spacing(run.letter_spacing / effective_size);
                    }
                    if span_style.font_features.is_some() || span_style.font_family.is_some() {
                        let eff_fam = self.effective_family(
                            span_style.font_family.as_deref().or(run.font_family),
                        );
                        let merged = crate::api::text_content::merge_font_features(
                            run.font_features,
                            span_style.font_features.as_ref(),
                        );
                        let resolved_feats = self
                            .resolve_font_features(eff_fam, merged.as_deref())
                            .unwrap_or_default();
                        span_attrs = span_attrs.font_features(resolved_feats);
                    }
                    if span_style.underline {
                        span_attrs = span_attrs.underline(cosmic_text::UnderlineStyle::Single);
                    }
                    if span_style.strikethrough {
                        span_attrs = span_attrs.strikethrough();
                    }
                    (slice, span_attrs)
                })
                .collect();
            buffer.set_rich_text(segments, &attrs, Shaping::Advanced, align);
        }
        prepared.apply_line_metadata(&mut buffer);

        if !run.ellipsize.is_none() {
            use cosmic_text::EllipsizeHeightLimit::Lines;
            let lines = run.ellipsize.lines.max(1) as usize;
            buffer.set_ellipsize(match run.ellipsize.mode {
                EllipsizeMode::End => cosmic_text::Ellipsize::End(Lines(lines)),
                EllipsizeMode::Middle => cosmic_text::Ellipsize::Middle(Lines(lines)),
                EllipsizeMode::None => cosmic_text::Ellipsize::None,
            });
        }

        buffer.shape_until_scroll(&mut self.font_system, false);
        self.record_missing_coverage(&buffer);
        buffer
    }

    /// Sets the display scale factor for HiDPI rendering.
    ///
    /// On HiDPI/Retina displays, this is typically 2.0. Get this value from
    /// `window.scale_factor()`.
    ///
    /// Once set, font sizes will be internally scaled for crisp rendering,
    /// while all API coordinates remain in logical pixels.
    ///
    /// # Example
    /// ```ignore
    /// let scale = window.scale_factor() as f32;
    /// text_renderer.set_scale_factor(scale);
    /// ```
    pub fn set_scale_factor(&mut self, scale: f32) {
        let new_scale = scale.max(0.001);
        // Clear buffer cache if scale changed (all cached metrics are invalid)
        if (new_scale - self.scale_factor).abs() > f32::EPSILON {
            self.clear_buffer_cache();
        }
        self.scale_factor = new_scale;
    }

    /// Returns the current display scale factor.
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Sets whether raster glyphs are fitted to the pixel grid. Takes effect
    /// on the next frame: a glyph's hinting is part of the key its raster is
    /// kept under, so both kinds can be in the atlas at once.
    pub fn set_glyph_hinting(&mut self, hinting: GlyphHinting) {
        self.glyph_hinting = hinting;
    }

    /// Returns whether raster glyphs are fitted to the pixel grid.
    pub fn glyph_hinting(&self) -> GlyphHinting {
        self.glyph_hinting
    }

    /// Sets whether glyphs are drawn heavier than their outlines. Takes
    /// effect on the next frame: how far a glyph's outline is moved is part
    /// of the key its raster is kept under, so thickened and plain glyphs can
    /// be in the atlas at once.
    pub fn set_glyph_dilation(&mut self, dilation: GlyphDilation) {
        self.glyph_dilation = dilation;
    }

    /// Returns whether glyphs are drawn heavier than their outlines.
    pub fn glyph_dilation(&self) -> GlyphDilation {
        self.glyph_dilation
    }

    /// The atlas key of the raster `glyph` drawn in `ink` (linear RGB, its
    /// alpha unread): the glyph with its outline moved as far as the
    /// renderer's dilation moves one of the raster's size in that ink.
    ///
    /// A raster drawn stretched is dilated as a glyph of its own size is, not
    /// by the distance on screen of the size it is drawn at: that distance
    /// would put the drawn size into the key, and every size past the largest
    /// raster would need rasters of its own. Its edges sit the stretch times
    /// as far out instead, less than a third of the width the stretch gives
    /// them.
    fn glyph_key(&self, glyph: cosmic_text::CacheKey, ink: [f32; 4]) -> GlyphKey {
        let raster_px_per_em = f32::from_bits(glyph.font_size_bits);
        let [r, g, b, _] = ink;
        GlyphKey::new(glyph, self.glyph_dilation.px(raster_px_per_em, [r, g, b]))
    }

    /// Resolves a raster glyph into either the monochrome mask atlas or the
    /// RGBA color atlas, returning the device-pixel quad and its lane.
    fn raster_quad_routed(
        &mut self,
        atlas: &mut GlyphAtlas,
        color_atlas: Option<&mut ColorGlyphAtlas>,
        queue: &wgpu::Queue,
        placement: RasterPlacement,
        ink: [f32; 4],
    ) -> Option<RoutedQuad> {
        let key = self.glyph_key(placement.raster, ink);
        let resolved = self.resolve_glyph(atlas, color_atlas, queue, key)?;
        self.degraded_glyphs += usize::from(placement.is_stretched());
        match resolved {
            ResolvedGlyph::Mask(glyph) => Some(RoutedQuad::Mask(placement.quad(glyph))),
            ResolvedGlyph::Color(glyph) => Some(RoutedQuad::Color(placement.quad(glyph))),
        }
    }

    /// Shapes and lays out a [`TextRun`] using the internal shaping cache.
    ///
    /// All dimensions on `run` are in **logical pixels** and are scaled
    /// internally by [`scale_factor`](Self::scale_factor).
    pub fn shape_buffer(&mut self, run: &TextRun<'_>) -> Buffer {
        let ellipsize = run
            .overflow
            .map_or(Ellipsize::NONE, Ellipsize::for_overflow);
        let align = run.align.map(|a| {
            super::bidi::physical_cosmic_align(
                a,
                run.direction.unwrap_or(crate::api::ResolvedDirection::Ltr),
            )
        });
        self.create_buffer_for_run(
            run.text,
            run.spans,
            run.font_size,
            run.line_height,
            run.letter_spacing,
            run.max_width,
            run.font_family,
            run.font_weight,
            run.font_style,
            ellipsize,
            run.font_features,
            run.direction,
            align,
        )
    }

    /// Creates a new text buffer for rendering.
    ///
    /// Font size and line height are in **logical pixels**. They will be
    /// internally scaled for crisp rendering on HiDPI displays.
    ///
    /// Either one below zero, infinite or not a number counts as zero, here
    /// and in every other `create_buffer` function: a run of no size has
    /// glyphs that cover no pixel, and lines of no height lie on one another.
    ///
    /// # Arguments
    /// * `text` - The text content to render
    /// * `font_size` - Font size in logical pixels (e.g., 16.0 for body text)
    /// * `line_height` - Line height in logical pixels
    ///
    /// # Font Size Caching Behavior
    ///
    /// **Important:** Each unique font size creates separate glyph cache entries in
    /// the atlas. This means:
    ///
    /// - `create_buffer("Hello", 16.0, 20.0)` caches glyphs at size 16
    /// - `create_buffer("Hello", 16.5, 20.0)` caches **different** glyphs at size 16.5
    /// - `create_buffer("Hello", 17.0, 20.0)` caches **different** glyphs at size 17
    ///
    /// **Avoid animating font sizes directly** (e.g., `font_size * spring_value`),
    /// as this will rapidly exhaust the glyph atlas with hundreds of cached sizes.
    ///
    /// ## Recommended Pattern for Animated Text
    ///
    /// Use a fixed font size and apply [`TextTransform::scaled()`] for animation:
    ///
    /// ```ignore
    /// // WRONG - exhausts atlas with unique sizes each frame
    /// let animated_size = 24.0 * spring.position().x;
    /// let buffer = text_renderer.create_buffer("Menu", animated_size, animated_size * 1.2);
    ///
    /// // CORRECT - single cached size, GPU-scaled animation
    /// let buffer = text_renderer.create_buffer("Menu", 24.0, 28.8);
    /// let scale = spring.position().x;
    /// let instances = text_renderer.prepare_buffer_with_options(
    ///     &buffer, atlas, queue, pos, color,
    ///     TextPrepareOptions::new().transform(TextTransform::scaled(scale, scale)),
    /// );
    /// ```
    pub fn create_buffer(&mut self, text: &str, font_size: f32, line_height: f32) -> Buffer {
        self.shape_buffer(&TextRun::new(text, font_size, line_height))
    }

    /// Creates a text buffer with rich text (multiple styled spans).
    ///
    /// Each span can have different font weight, style, size, and color.
    /// This enables mixed formatting like "Hello, **world**!" within a single
    /// text block.
    ///
    /// # Arguments
    /// * `spans` - Iterator of (text, attrs) pairs
    /// * `font_size` - Base font size in logical pixels
    /// * `line_height` - Line height in logical pixels
    ///
    /// # Example
    /// ```ignore
    /// use cosmic_text::{Attrs, Weight, Style};
    ///
    /// let spans = vec![
    ///     ("Hello, ", Attrs::new()),
    ///     ("world", Attrs::new().weight(Weight::BOLD)),
    ///     ("!", Attrs::new()),
    /// ];
    /// let buffer = text_renderer.create_buffer_rich(&spans, 16.0, 20.0);
    /// ```
    pub fn create_buffer_rich<'a, I>(
        &mut self,
        spans: I,
        font_size: f32,
        line_height: f32,
    ) -> Buffer
    where
        I: IntoIterator<Item = (&'a str, Attrs<'a>)>,
    {
        let metrics = shaping_metrics(font_size, line_height, self.scale_factor);
        let mut buffer = Buffer::new(&mut self.font_system, metrics);

        buffer.set_rich_text(spans, &Attrs::new(), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.font_system, false);

        self.record_missing_coverage(&buffer);

        buffer
    }

    /// Creates a cached text buffer shaped with byte-range [`StyledSpan`](crate::api::StyledSpan)
    /// overrides and optional wrap width (all dimensions in logical pixels).
    pub fn create_buffer_with_spans(
        &mut self,
        text: &str,
        spans: &[crate::api::StyledSpan],
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
    ) -> Buffer {
        self.create_buffer_for_run(
            text,
            spans,
            font_size,
            line_height,
            0.0,
            max_width,
            None,
            None,
            None,
            Ellipsize::NONE,
            None,
            None,
            None,
        )
    }

    /// Creates a text buffer with specified width for wrapping.
    ///
    /// All dimensions are in **logical pixels**.
    ///
    /// # Arguments
    /// * `text` - The text content to render
    /// * `font_size` - Font size in logical pixels
    /// * `line_height` - Line height in logical pixels
    /// * `width` - Maximum width for text wrapping, in logical pixels
    pub fn create_buffer_with_width(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        width: f32,
    ) -> Buffer {
        self.shape_buffer(&TextRun::new(text, font_size, line_height).max_width(width))
    }

    /// Update the text content of an existing buffer.
    ///
    /// This preserves the buffer's metrics and width settings while replacing
    /// the text content.
    ///
    /// # Arguments
    /// * `buffer` - The buffer to update
    /// * `text` - The new text content
    pub fn set_buffer_text(&mut self, buffer: &mut Buffer, text: &str) {
        let prepared = super::bidi::prepare_directional_text(text, None);
        buffer.set_text(
            prepared.text.as_ref(),
            &Attrs::new(),
            Shaping::Advanced,
            None,
        );
        prepared.apply_line_metadata(buffer);
        buffer.shape_until_scroll(&mut self.font_system, false);
        self.record_missing_coverage(buffer);
    }

    /// Creates a text buffer with middle truncation for long text.
    ///
    /// Uses cosmic-text's native middle ellipsizing, which correctly handles
    /// shaping, ligatures, and complex scripts. If the text exceeds `max_width`,
    /// it will be truncated with "…" in the middle, preserving both the start
    /// and end of the text. This is especially useful for file paths where both
    /// the directory and filename are important.
    ///
    /// All dimensions are in **logical pixels**.
    ///
    /// # Arguments
    /// * `text` - The text content to render
    /// * `font_size` - Font size in logical pixels
    /// * `line_height` - Line height in logical pixels
    /// * `max_width` - Maximum width in logical pixels
    ///
    /// # Example
    /// ```ignore
    /// // Long path will be truncated to fit
    /// let buffer = text_renderer.create_buffer_with_middle_truncation(
    ///     "/Users/you/Documents/Project/ImportantFile.txt",
    ///     14.0, 16.8, 200.0,
    /// );
    /// // Might render as: "/Users/.../ImportantFile.txt"
    /// ```
    pub fn create_buffer_with_middle_truncation(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: f32,
    ) -> (Buffer, String) {
        let buffer = self.shape_buffer(
            &TextRun::new(text, font_size, line_height)
                .max_width(max_width)
                .overflow(crate::api::TextOverflow::MiddleEllipsis),
        );
        // Return the original text — the buffer handles visual truncation via layout
        (buffer, text.to_string())
    }
}

// =============================================================================
// TextMeasurer Implementation
// =============================================================================

impl TextMeasurer for TextRenderer {
    /// Measures text dimensions for layout calculation.
    ///
    /// Reads the cached shaped run in place — no buffer clone. A width the
    /// run was already measured at is answered from the entry's memo; a new
    /// width re-lays the cached shaping out, never reshapes it.
    fn measure_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        font_weight: Option<u16>,
        font_family: Option<&str>,
    ) -> (f32, f32) {
        self.measure_rich_text(
            text,
            &[],
            font_size,
            line_height,
            max_width,
            font_weight,
            font_family,
            None,
            None,
        )
    }

    fn measure_rich_text(
        &mut self,
        text: &str,
        spans: &[crate::api::StyledSpan],
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        font_weight: Option<u16>,
        font_family: Option<&str>,
        font_style: Option<crate::api::FontStyle>,
        font_features: Option<&crate::api::FontFeatures>,
    ) -> (f32, f32) {
        self.measure_text_styled(
            text,
            spans,
            font_size,
            line_height,
            max_width,
            font_weight,
            font_family,
            font_style,
            font_features,
            0.0,
        )
    }

    fn measure_text_styled(
        &mut self,
        text: &str,
        spans: &[crate::api::StyledSpan],
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        font_weight: Option<u16>,
        font_family: Option<&str>,
        font_style: Option<crate::api::FontStyle>,
        font_features: Option<&crate::api::FontFeatures>,
        letter_spacing: f32,
    ) -> (f32, f32) {
        let run = RunSpec {
            text,
            spans,
            font_size,
            line_height,
            letter_spacing,
            font_family,
            font_weight,
            font_style,
            ellipsize: Ellipsize::NONE,
            font_features,
            direction: None,
        };
        let scale = self.scale_factor;
        let key = run.key(scale);
        let width = physical_width_bits(max_width, scale);
        self.shape_if_absent(&key, width, None, &run);
        let frame = self.current_frame;
        let Some(entry) = self.buffer_cache.get_mut(&key) else {
            let buffer = self.shape_uncached(&run, width, None);
            return measure_buffer(&buffer, scale);
        };
        entry.last_access_frame = frame;
        if let Some(size) = entry.measured.get(width) {
            return size;
        }
        if entry.lay_out_at(width, entry.laid_out_align, &mut self.font_system) {
            self.cache_stats.relayouts += 1;
        }
        let size = measure_buffer(&entry.buffer, scale);
        entry.measured.insert(width, size);
        size
    }

    fn font_generation(&self) -> u64 {
        self.font_generation
    }
}

impl Default for TextRenderer {
    fn default() -> Self {
        Self::new()
    }
}

/// Places a glyph of a shaped run on the physical pixel grid.
///
/// The run's origin (logical, already snapped by [`snap_origin`]), the
/// letter-spacing advance and the run's baseline are folded into the position
/// that cosmic-text quantises: it rounds y to the nearest whole physical pixel and
/// moves the fractional x into the cache key's subpixel bin, so the fraction
/// shifts the raster instead of the quad. The placement's pen is in absolute
/// physical pixels. Passing a zero offset and adding the origin afterwards
/// would put whole-pixel rasters on fractional quads and blur every glyph.
/// The raster's key also carries whether the renderer's hinting fits it to
/// the grid, which the rasterizer reads from it.
fn place_on_grid(
    glyph: &cosmic_text::LayoutGlyph,
    run: &cosmic_text::LayoutRun<'_>,
    origin: [f32; 2],
    spacing_offset: f32,
    scale: f32,
    hinting: GlyphHinting,
) -> RasterPlacement {
    let physical = on_pixel_grid(
        glyph,
        (
            (origin[0] + spacing_offset) * scale,
            origin[1] * scale + run.line_y,
        ),
    );
    RasterPlacement::on_grid(physical, hinting)
}

/// Relative paths (under `/` on device, or `$SIMULATOR_ROOT` on iOS
/// Simulator) containing Apple's read-only iOS system font collections.
#[cfg(any(target_os = "ios", all(test, not(target_arch = "wasm32"))))]
const IOS_SYSTEM_FONT_SUBDIRS: &[&str] = &[
    "System/Library/Fonts/Core",
    "System/Library/Fonts/CoreAddition",
    "System/Library/Fonts/CoreUI",
    "System/Library/Fonts/LanguageSupport",
    "System/Library/Fonts/UnicodeSupport",
    "System/Library/Fonts/WebFonts",
    "System/Library/PrivateFrameworks/FontServices.framework/CorePrivate",
];

/// Resolves iOS system font directories for either an iOS Simulator runtime
/// (`SIMULATOR_ROOT` / `IPHONE_SIMULATOR_ROOT` set) or a physical iOS device
/// (`None`, rooted at `/`).
#[cfg(any(target_os = "ios", all(test, not(target_arch = "wasm32"))))]
fn ios_font_dirs(sim_root: Option<&std::path::Path>) -> Vec<std::path::PathBuf> {
    let base = sim_root.unwrap_or_else(|| std::path::Path::new("/"));
    IOS_SYSTEM_FONT_SUBDIRS
        .iter()
        .map(|subdir| base.join(subdir))
        .collect()
}

/// Scans iOS's system font directories into `db`.
///
/// `fontdb::Database::load_system_fonts()` is a no-op on iOS, leaving only
/// the bundled Latin Inter font and rendering CJK, emoji, and other scripts as
/// tofu. On physical devices, system fonts live directly under `/System/Library`;
/// inside the iOS Simulator, Apple mounts the runtime root at `$SIMULATOR_ROOT`
/// (also `$IPHONE_SIMULATOR_ROOT`).
#[cfg(target_os = "ios")]
fn load_ios_system_fonts(db: &mut cosmic_text::fontdb::Database) {
    let sim_root = std::env::var_os("SIMULATOR_ROOT")
        .or_else(|| std::env::var_os("IPHONE_SIMULATOR_ROOT"))
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from);
    for path in ios_font_dirs(sim_root.as_deref()) {
        if path.is_dir() {
            db.load_fonts_dir(&path);
        }
    }
    tracing::info!(
        faces = db.len(),
        simulator_root = sim_root.is_some(),
        "Loaded iOS system fonts"
    );
}

/// Scans Android's system font directories into `db`.
///
/// `fontdb::Database::load_system_fonts()` is a no-op on Android, leaving only
/// the bundled Latin Inter font and rendering CJK, emoji, and other scripts as
/// tofu. Android exposes its system Noto/Roboto faces directly under
/// `/system/fonts` (and optionally `/product/fonts` / `/system_ext/fonts`).
#[cfg(target_os = "android")]
fn load_android_system_fonts(db: &mut cosmic_text::fontdb::Database) {
    for dir in ["/system/fonts", "/product/fonts", "/system_ext/fonts"] {
        let path = std::path::Path::new(dir);
        if path.is_dir() {
            db.load_fonts_dir(path);
        }
    }
    tracing::info!(
        faces = db.len(),
        "loaded Android system font faces from /system/fonts"
    );
}

/// Script-aware fallback list for Android's `/system/fonts` Noto/Roboto stack.
///
/// `cosmic-text` uses an empty `PlatformFallback` on `target_os = "android"`,
/// so without a custom [`cosmic_text::Fallback`] implementation, shaping never
/// resolves CJK, emoji, or non-Latin system fonts even after they are loaded.
#[cfg(any(target_os = "android", all(test, not(target_arch = "wasm32"))))]
#[derive(Debug)]
struct AndroidFallback;

#[cfg(any(target_os = "android", all(test, not(target_arch = "wasm32"))))]
impl AndroidFallback {
    fn han_unification(locale: &str) -> &'static [&'static str] {
        let lower = locale.to_ascii_lowercase();
        if lower.starts_with("ja") {
            &[
                "Noto Sans CJK JP",
                "Noto Sans CJK SC",
                "Droid Sans Fallback",
            ]
        } else if lower.starts_with("ko") {
            &[
                "Noto Sans CJK KR",
                "Noto Sans CJK SC",
                "Droid Sans Fallback",
            ]
        } else if lower.starts_with("zh-hk") || lower.starts_with("zh-hant-hk") {
            &[
                "Noto Sans CJK HK",
                "Noto Sans CJK TC",
                "Noto Sans CJK SC",
                "Droid Sans Fallback",
            ]
        } else if lower.starts_with("zh-tw")
            || lower.starts_with("zh-mo")
            || lower.starts_with("zh-hant")
        {
            &[
                "Noto Sans CJK TC",
                "Noto Sans CJK SC",
                "Droid Sans Fallback",
            ]
        } else {
            &[
                "Noto Sans CJK SC",
                "Noto Sans CJK TC",
                "Noto Sans CJK JP",
                "Droid Sans Fallback",
            ]
        }
    }
}

#[cfg(any(target_os = "android", all(test, not(target_arch = "wasm32"))))]
impl cosmic_text::Fallback for AndroidFallback {
    fn common_fallback(&self) -> &'static [&'static str] {
        &[
            "Roboto",
            "Noto Sans",
            "Noto Sans CJK SC",
            "Noto Sans Symbols",
            "Noto Sans Symbols2",
            "Noto Color Emoji",
            "Droid Sans Fallback",
        ]
    }

    fn forbidden_fallback(&self) -> &'static [&'static str] {
        &[]
    }

    fn script_fallback(
        &self,
        script: unicode_script::Script,
        locale: &str,
    ) -> &'static [&'static str] {
        use unicode_script::Script;
        match script {
            Script::Adlam => &["Noto Sans Adlam"],
            Script::Arabic => &["Noto Sans Arabic", "Noto Naskh Arabic"],
            Script::Armenian => &["Noto Sans Armenian"],
            Script::Bengali => &["Noto Sans Bengali"],
            Script::Bopomofo | Script::Han => Self::han_unification(locale),
            Script::Cherokee => &["Noto Sans Cherokee"],
            Script::Devanagari => &["Noto Sans Devanagari"],
            Script::Ethiopic => &["Noto Sans Ethiopic"],
            Script::Georgian => &["Noto Sans Georgian"],
            Script::Gujarati => &["Noto Sans Gujarati"],
            Script::Gurmukhi => &["Noto Sans Gurmukhi"],
            Script::Hangul => &["Noto Sans CJK KR", "Noto Sans CJK SC"],
            Script::Hebrew => &["Noto Sans Hebrew"],
            Script::Hiragana | Script::Katakana => &["Noto Sans CJK JP", "Noto Sans CJK SC"],
            Script::Javanese => &["Noto Sans Javanese"],
            Script::Kannada => &["Noto Sans Kannada"],
            Script::Khmer => &["Noto Sans Khmer"],
            Script::Lao => &["Noto Sans Lao"],
            Script::Malayalam => &["Noto Sans Malayalam"],
            Script::Mongolian => &["Noto Sans Mongolian"],
            Script::Myanmar => &["Noto Sans Myanmar"],
            Script::Oriya => &["Noto Sans Oriya"],
            Script::Sinhala => &["Noto Sans Sinhala"],
            Script::Syriac => &["Noto Sans Syriac"],
            Script::Tamil => &["Noto Sans Tamil"],
            Script::Telugu => &["Noto Sans Telugu"],
            Script::Thaana => &["Noto Sans Thaana"],
            Script::Thai => &["Noto Sans Thai"],
            Script::Tibetan => &["Noto Serif Tibetan"],
            Script::Yi => &["Noto Sans Yi", "Noto Sans CJK SC"],
            _ => &[],
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod android_fallback_tests {
    use super::AndroidFallback;
    use cosmic_text::Fallback;
    use unicode_script::Script;

    #[test]
    fn han_unification_matches_bcp47_locale_prefixes() {
        assert_eq!(
            AndroidFallback.script_fallback(Script::Han, "zh-CN")[0],
            "Noto Sans CJK SC"
        );
        assert_eq!(
            AndroidFallback.script_fallback(Script::Han, "en-US")[0],
            "Noto Sans CJK SC"
        );
        assert_eq!(
            AndroidFallback.script_fallback(Script::Han, "zh-TW")[0],
            "Noto Sans CJK TC"
        );
        assert_eq!(
            AndroidFallback.script_fallback(Script::Han, "zh-Hant-TW")[0],
            "Noto Sans CJK TC"
        );
        assert_eq!(
            AndroidFallback.script_fallback(Script::Han, "zh-HK")[0],
            "Noto Sans CJK HK"
        );
        assert_eq!(
            AndroidFallback.script_fallback(Script::Han, "ja-JP")[0],
            "Noto Sans CJK JP"
        );
        assert_eq!(
            AndroidFallback.script_fallback(Script::Han, "ko-KR")[0],
            "Noto Sans CJK KR"
        );
    }

    #[test]
    fn kana_hangul_and_emoji_fallbacks_present() {
        assert_eq!(
            AndroidFallback.script_fallback(Script::Hiragana, "en-US")[0],
            "Noto Sans CJK JP"
        );
        assert_eq!(
            AndroidFallback.script_fallback(Script::Hangul, "en-US")[0],
            "Noto Sans CJK KR"
        );
        assert!(
            AndroidFallback
                .common_fallback()
                .contains(&"Noto Color Emoji")
        );
        assert!(
            AndroidFallback
                .common_fallback()
                .contains(&"Noto Sans CJK SC")
        );
    }
}

/// Script-aware fallback list for iOS's Apple system font stack.
///
/// `cosmic-text` 0.19 falls through to its Linux (`unix.rs`) `PlatformFallback`
/// on `target_os = "ios"`, which requests DejaVu/Noto family names that do not
/// exist on iOS and omits `.LastResort` from `forbidden_fallback()`. This table
/// maps scripts and BCP-47 Han locales directly to the system families Apple
/// ships in iOS's Core, CoreAddition, CoreUI, LanguageSupport, UnicodeSupport,
/// and FontServices CorePrivate directories.
#[cfg(any(target_os = "ios", all(test, not(target_arch = "wasm32"))))]
#[derive(Debug)]
struct IosFallback;

#[cfg(any(target_os = "ios", all(test, not(target_arch = "wasm32"))))]
impl IosFallback {
    fn han_unification(locale: &str) -> &'static [&'static str] {
        let lower = locale.to_ascii_lowercase();
        if lower.starts_with("ja") {
            &["Hiragino Sans", "Hiragino Kaku Gothic ProN", "PingFang SC"]
        } else if lower.starts_with("ko") {
            &["Apple SD Gothic Neo", "PingFang SC", "Hiragino Sans"]
        } else if lower.starts_with("zh-hk") || lower.starts_with("zh-hant-hk") {
            &["PingFang HK", "PingFang TC", "PingFang SC", "Hiragino Sans"]
        } else if lower.starts_with("zh-mo") || lower.starts_with("zh-hant-mo") {
            &["PingFang MO", "PingFang TC", "PingFang SC", "Hiragino Sans"]
        } else if lower.starts_with("zh-tw") || lower.starts_with("zh-hant") {
            &["PingFang TC", "PingFang SC", "Hiragino Sans"]
        } else {
            &[
                "PingFang SC",
                "PingFang TC",
                "Hiragino Sans",
                "Apple SD Gothic Neo",
            ]
        }
    }
}

#[cfg(any(target_os = "ios", all(test, not(target_arch = "wasm32"))))]
impl cosmic_text::Fallback for IosFallback {
    fn common_fallback(&self) -> &'static [&'static str] {
        &[
            ".SF UI",
            "Menlo",
            ".SF UI Mono",
            "Apple Color Emoji",
            "Apple Symbols",
            "PingFang SC",
            "Hiragino Sans",
        ]
    }

    fn forbidden_fallback(&self) -> &'static [&'static str] {
        &[".LastResort"]
    }

    fn script_fallback(
        &self,
        script: unicode_script::Script,
        locale: &str,
    ) -> &'static [&'static str] {
        use unicode_script::Script;
        match script {
            Script::Adlam => &["Noto Sans Adlam"],
            Script::Arabic => &[".SF Arabic", "Geeza Pro"],
            Script::Armenian => &[".SF Armenian", "Noto Sans Armenian"],
            Script::Bengali => &["Kohinoor Bangla", ".SF Bangla"],
            Script::Bopomofo | Script::Han => Self::han_unification(locale),
            Script::Buhid => &["Noto Sans Buhid"],
            Script::Canadian_Aboriginal => &["Euphemia UCAS"],
            Script::Chakma => &["Noto Sans Chakma"],
            Script::Devanagari => &[
                "Kohinoor Devanagari",
                ".SF Devanagari",
                "Devanagari Sangam MN",
            ],
            Script::Ethiopic => &["Kefa III", "Kefa"],
            Script::Georgian => &[".SF Georgian"],
            Script::Gothic => &["Noto Sans Gothic"],
            Script::Grantha => &["Grantha Sangam MN"],
            Script::Gujarati => &["Kohinoor Gujarati", ".SF Gujarati"],
            Script::Gurmukhi => &["Mukta Mahee", ".SF Gurmukhi"],
            Script::Hangul => &["Apple SD Gothic Neo", "PingFang SC"],
            Script::Hanunoo => &["Noto Sans Hanunoo"],
            Script::Hebrew => &[".SF Hebrew", "Arial Hebrew"],
            Script::Hiragana | Script::Katakana => &["Hiragino Sans", "Hiragino Kaku Gothic ProN"],
            Script::Javanese => &["Noto Sans Javanese"],
            Script::Kannada => &["Noto Sans Kannada", ".SF Kannada"],
            Script::Khmer => &["Khmer Sangam MN"],
            Script::Lao => &["Lao Sangam MN"],
            Script::Malayalam => &["Malayalam Sangam MN", ".SF Malayalam"],
            Script::Mongolian => &["Noto Sans Mongolian"],
            Script::Myanmar => &["Noto Sans Myanmar", "Myanmar Sangam MN"],
            Script::Oriya => &["Noto Sans Oriya", ".SF Odia"],
            Script::Sinhala => &["Sinhala Sangam MN"],
            Script::Syriac => &["Noto Sans Syriac"],
            Script::Tagalog => &["Noto Sans Tagalog"],
            Script::Tagbanwa => &["Noto Sans Tagbanwa"],
            Script::Tai_Le => &["Noto Sans Tai Le"],
            Script::Tai_Tham => &["Noto Sans Tai Tham"],
            Script::Tai_Viet => &["Noto Sans Tai Viet"],
            Script::Tamil => &["Tamil Sangam MN", ".SF Tamil"],
            Script::Telugu => &["Kohinoor Telugu", ".SF Telugu"],
            Script::Thaana => &["Noto Sans Thaana"],
            Script::Thai => &["Thonburi"],
            Script::Tibetan => &["Kailasa"],
            Script::Tifinagh => &["Noto Sans Tifinagh"],
            Script::Vai => &["Noto Sans Vai"],
            Script::Yi => &["Noto Sans Yi", "PingFang SC"],
            _ => &[],
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod ios_fallback_tests {
    use super::{IosFallback, ios_font_dirs};
    use cosmic_text::Fallback;
    use std::path::Path;
    use unicode_script::Script;

    #[test]
    fn ios_font_dirs_prefixes_simulator_root_when_present() {
        let device_dirs = ios_font_dirs(None);
        assert_eq!(device_dirs[0], Path::new("/System/Library/Fonts/Core"));
        assert!(
            device_dirs
                .iter()
                .any(|p| p == Path::new("/System/Library/Fonts/CoreAddition"))
        );
        assert!(
            device_dirs
                .iter()
                .any(|p| p.ends_with("FontServices.framework/CorePrivate"))
        );

        let sim_dirs = ios_font_dirs(Some(Path::new("/sim/RuntimeRoot")));
        assert_eq!(
            sim_dirs[0],
            Path::new("/sim/RuntimeRoot/System/Library/Fonts/Core")
        );
        assert!(
            sim_dirs
                .iter()
                .any(|p| p == Path::new("/sim/RuntimeRoot/System/Library/Fonts/CoreAddition"))
        );
        assert!(sim_dirs.iter().all(|p| p.starts_with("/sim/RuntimeRoot")));
    }

    #[test]
    fn han_unification_matches_bcp47_locale_prefixes() {
        assert_eq!(
            IosFallback.script_fallback(Script::Han, "zh-CN")[0],
            "PingFang SC"
        );
        assert_eq!(
            IosFallback.script_fallback(Script::Han, "en-US")[0],
            "PingFang SC"
        );
        assert_eq!(
            IosFallback.script_fallback(Script::Han, "zh-TW")[0],
            "PingFang TC"
        );
        assert_eq!(
            IosFallback.script_fallback(Script::Han, "zh-Hant-TW")[0],
            "PingFang TC"
        );
        assert_eq!(
            IosFallback.script_fallback(Script::Han, "zh-HK")[0],
            "PingFang HK"
        );
        assert_eq!(
            IosFallback.script_fallback(Script::Han, "zh-MO")[0],
            "PingFang MO"
        );
        assert_eq!(
            IosFallback.script_fallback(Script::Han, "ja-JP")[0],
            "Hiragino Sans"
        );
        assert_eq!(
            IosFallback.script_fallback(Script::Han, "ko-KR")[0],
            "Apple SD Gothic Neo"
        );
    }

    #[test]
    fn apple_scripts_emoji_and_last_resort_rules() {
        assert_eq!(
            IosFallback.script_fallback(Script::Hiragana, "en-US")[0],
            "Hiragino Sans"
        );
        assert_eq!(
            IosFallback.script_fallback(Script::Hangul, "en-US")[0],
            "Apple SD Gothic Neo"
        );
        assert_eq!(
            IosFallback.script_fallback(Script::Arabic, "en-US")[0],
            ".SF Arabic"
        );
        assert_eq!(
            IosFallback.script_fallback(Script::Devanagari, "en-US")[0],
            "Kohinoor Devanagari"
        );
        assert_eq!(
            IosFallback.script_fallback(Script::Thai, "en-US")[0],
            "Thonburi"
        );
        assert!(IosFallback.common_fallback().contains(&"Apple Color Emoji"));
        assert!(IosFallback.common_fallback().contains(&".SF UI"));
        assert!(IosFallback.forbidden_fallback().contains(&".LastResort"));
    }
}
