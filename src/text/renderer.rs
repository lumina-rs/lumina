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
            scale,
            None,
            None,
            None,
            Ellipsize::NONE,
            None,
            &[],
        )
    }

    fn with_family(
        content: &str,
        font_size: f32,
        line_height: f32,
        scale: f32,
        font_family: Option<&str>,
        font_weight: Option<u16>,
        font_style: Option<crate::api::FontStyle>,
        ellipsize: Ellipsize,
        font_features: Option<&crate::api::FontFeatures>,
        spans: &[crate::api::StyledSpan],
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

        Self {
            content_hash: hasher.finish(),
            font_size_bits: font_size.to_bits(),
            line_height_bits: line_height.to_bits(),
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
/// width was last asked for.
struct BufferCacheEntry {
    buffer: Buffer,
    /// Width the buffer's line layout currently reflects.
    laid_out_width: LaidOutWidth,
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
    /// Lays the buffer out at `width` unless it already is. Line breaking
    /// over the cached shaping — cosmic-text keeps the shaped glyph runs
    /// across a size change and only redoes layout. Returns whether a
    /// relayout ran.
    fn lay_out_at(&mut self, width: LaidOutWidth, font_system: &mut FontSystem) -> bool {
        if self.laid_out_width == width {
            return false;
        }
        self.buffer.set_size(width.map(f32::from_bits), None);
        self.buffer.shape_until_scroll(font_system, false);
        self.laid_out_width = width;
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

/// A run to shape: the inputs that pick a cache entry, minus width.
struct RunSpec<'a> {
    text: &'a str,
    spans: &'a [crate::api::StyledSpan],
    font_size: f32,
    line_height: f32,
    font_family: Option<&'a str>,
    font_weight: Option<u16>,
    font_style: Option<crate::api::FontStyle>,
    ellipsize: Ellipsize,
    font_features: Option<&'a crate::api::FontFeatures>,
}

impl RunSpec<'_> {
    fn key(&self, scale: f32) -> BufferCacheKey {
        BufferCacheKey::with_family(
            self.text,
            self.font_size,
            self.line_height,
            scale,
            self.font_family,
            self.font_weight,
            self.font_style,
            self.ellipsize,
            self.font_features,
            self.spans,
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

/// Cursor affinity indicates which side of a grapheme boundary the cursor prefers.
///
/// This is important at line wraps where a cursor position could visually appear
/// at the end of one line or the beginning of the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorAffinity {
    /// Cursor prefers the position before/upstream of the grapheme.
    Before,
    /// Cursor prefers the position after/downstream of the grapheme.
    #[default]
    After,
}

/// A cursor position within text content.
///
/// Represents a position in the text buffer with enough information
/// to both edit text and render a visual caret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextCursor {
    /// Byte index in the source text string.
    pub index: usize,
    /// Line index (0-based).
    pub line: usize,
    /// Cursor affinity for ambiguous positions (e.g., at line wrap).
    pub affinity: CursorAffinity,
}

impl TextCursor {
    /// Creates a new cursor at the given byte index.
    pub fn new(index: usize) -> Self {
        Self {
            index,
            line: 0,
            affinity: CursorAffinity::After,
        }
    }

    /// Creates a cursor with full positioning information.
    pub fn with_line(index: usize, line: usize, affinity: CursorAffinity) -> Self {
        Self {
            index,
            line,
            affinity,
        }
    }
}

/// A text selection represented as a range of byte indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextSelection {
    /// The anchor point (where selection started).
    pub anchor: usize,
    /// The active point (where cursor currently is).
    pub active: usize,
}

impl TextSelection {
    /// Creates a new selection (or cursor if anchor == active).
    pub fn new(anchor: usize, active: usize) -> Self {
        Self { anchor, active }
    }

    /// Creates a collapsed selection (cursor with no selection).
    pub fn cursor(index: usize) -> Self {
        Self {
            anchor: index,
            active: index,
        }
    }

    /// Returns true if this is a collapsed cursor (no selection).
    pub fn is_cursor(&self) -> bool {
        self.anchor == self.active
    }

    /// Returns true if there is an active selection.
    pub fn is_selection(&self) -> bool {
        self.anchor != self.active
    }

    /// Returns the selection as an ordered range (start..end).
    pub fn range(&self) -> Range<usize> {
        if self.anchor <= self.active {
            self.anchor..self.active
        } else {
            self.active..self.anchor
        }
    }

    /// Returns the start of the selection (minimum of anchor/active).
    pub fn start(&self) -> usize {
        self.anchor.min(self.active)
    }

    /// Returns the end of the selection (maximum of anchor/active).
    pub fn end(&self) -> usize {
        self.anchor.max(self.active)
    }

    /// Returns the length of the selection.
    pub fn len(&self) -> usize {
        self.end() - self.start()
    }

    /// Returns true if the selection is empty (no characters selected).
    pub fn is_empty(&self) -> bool {
        self.anchor == self.active
    }
}

use crate::backend::buffers::{GlyphLayer, StyledTextInstance, TextInstance};
use crate::layout::TextMeasurer;

use super::color_atlas::{srgb_premul_to_linear_premul_srgb, straight_srgb_to_linear_premul_srgb};
use super::raster_placement::{RasterPlacement, RasterQuad, on_pixel_grid};
use super::rasterizer::GlyphRasterizer;
#[cfg(feature = "text-sdf")]
use super::size::drawable_size;
use super::size::shaping_metrics;
use super::snap::snap_origin;
use super::{
    AtlasGlyph, ColorGlyphAtlas, GlyphAtlas, GlyphDilation, GlyphHinting, GlyphKey, TextStyle,
    TextTransform,
};

#[cfg(feature = "text-sdf")]
use super::{SdfAtlas, SdfCacheKey, SdfGenerator, SdfGlyphLocation, SdfGlyphMetrics};

#[cfg(feature = "text-sdf")]
use crate::backend::buffers::SdfTextInstance;

/// Result of preparing a plain raster text run: monochrome mask glyphs and
/// RGBA color glyphs separated into their respective lanes.
pub(crate) struct PreparedPlainText {
    pub mask: Vec<TextInstance>,
    pub color: Vec<TextInstance>,
}

/// Result of preparing a styled raster text run: styled mask glyphs (outline /
/// shadow) and unstyled RGBA color glyphs (carrying only transform and alpha).
pub(crate) struct PreparedStyledText {
    pub styled: Vec<StyledTextInstance>,
    pub color: Vec<TextInstance>,
}

/// Result of preparing a scalable (SDF) text run: MSDF mask glyphs and
/// rasterized RGBA color glyphs.
#[cfg(feature = "text-sdf")]
pub(crate) struct PreparedSdfText {
    pub sdf: Vec<SdfTextInstance>,
    pub color: Vec<TextInstance>,
}

/// A color glyph resolved at a target device size for the scalable lane.
#[cfg(feature = "text-sdf")]
struct SizedColorGlyph {
    glyph: AtlasGlyph,
    stretch: f32,
}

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

/// `glyphs`, one instance each, repeated a layer at a time in the order a run
/// in `style` paints them.
fn in_paint_order<T: Copy>(
    glyphs: &[T],
    style: &TextStyle,
    on_layer: impl Fn(T, GlyphLayer) -> T,
) -> Vec<T> {
    let on_layer = &on_layer;
    style
        .layers()
        .flat_map(|layer| glyphs.iter().map(move |&glyph| on_layer(glyph, layer)))
        .collect()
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
        #[cfg(not(target_arch = "wasm32"))]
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
        // Load bundled Inter on all platforms so apps get a guaranteed
        // default font with full weight coverage.
        #[cfg(feature = "default-fonts")]
        {
            let db = font_system.db_mut();
            db.load_font_data(include_bytes!("../../fonts/Inter-Regular.ttf").to_vec());
            db.load_font_data(include_bytes!("../../fonts/Inter-Medium.ttf").to_vec());
            db.load_font_data(include_bytes!("../../fonts/Inter-SemiBold.ttf").to_vec());
            db.load_font_data(include_bytes!("../../fonts/Inter-Bold.ttf").to_vec());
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

    /// The family a run shapes in: its own when fontdb knows it, otherwise
    /// the generic sans-serif family — the same resolution `shape_buffer`
    /// applies to the run's `Attrs`.
    fn effective_family<'a>(&'a self, requested: Option<&'a str>) -> &'a str {
        match requested {
            Some(family) if self.known_families.contains(family) => family,
            _ => self.font_system.db().family_name(&Family::SansSerif),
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
    /// The default holds a screen of glyphs: 548 columns of 135 lines, a
    /// 3840 × 2160 display at scale 1 filled with 12 px text. Evicted runs
    /// are shaped again when next used.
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

    /// Internal: Get or create a cached buffer.
    fn get_or_create_buffer(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
    ) -> Buffer {
        self.get_or_create_buffer_with_family(
            text,
            font_size,
            line_height,
            max_width,
            None,
            None,
            None,
            Ellipsize::NONE,
            None,
        )
    }

    /// Internal: the cached buffer for a run, laid out at `max_width`
    /// (logical pixels; `None` = unbounded), as an owned clone.
    ///
    /// `ellipsize`: 0 = none, 1 = end, 2 = middle, 3 = start
    fn get_or_create_buffer_with_family(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        font_family: Option<&str>,
        font_weight: Option<u16>,
        font_style: Option<crate::api::FontStyle>,
        ellipsize: Ellipsize,
        font_features: Option<&crate::api::FontFeatures>,
    ) -> Buffer {
        self.create_buffer_for_run(
            text,
            &[],
            font_size,
            line_height,
            max_width,
            font_family,
            font_weight,
            font_style,
            ellipsize,
            font_features,
        )
    }

    /// Cached shaped buffer for a run (plain or styled spans), laid out at
    /// `max_width` (logical pixels; `None` = unbounded).
    pub(crate) fn create_buffer_for_run(
        &mut self,
        text: &str,
        spans: &[crate::api::StyledSpan],
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        font_family: Option<&str>,
        font_weight: Option<u16>,
        font_style: Option<crate::api::FontStyle>,
        ellipsize: Ellipsize,
        font_features: Option<&crate::api::FontFeatures>,
    ) -> Buffer {
        let run = RunSpec {
            text,
            spans,
            font_size,
            line_height,
            font_family,
            font_weight,
            font_style,
            ellipsize,
            font_features,
        };
        let key = run.key(self.scale_factor);
        let width = physical_width_bits(max_width, self.scale_factor);
        self.shape_if_absent(&key, width, &run);
        let frame = self.current_frame;
        let Some(entry) = self.buffer_cache.get_mut(&key) else {
            // `shape_if_absent` just inserted it; an absent entry can only
            // mean the map was emptied underneath us. Shape uncached.
            return self.shape_buffer(&run, width);
        };
        entry.last_access_frame = frame;
        if entry.lay_out_at(width, &mut self.font_system) {
            self.cache_stats.relayouts += 1;
        }
        entry.buffer.clone()
    }

    /// Shapes `run` into the cache if no entry exists for `key`, laid out
    /// at `width`. Counts the lookup as a hit or a miss.
    fn shape_if_absent(&mut self, key: &BufferCacheKey, width: LaidOutWidth, run: &RunSpec<'_>) {
        if self.buffer_cache.contains_key(key) {
            self.cache_stats.hits += 1;
            return;
        }
        self.cache_stats.misses += 1;
        let buffer = self.shape_buffer(run, width);
        self.buffer_cache.insert(
            key.clone(),
            BufferCacheEntry {
                bytes: buffer_bytes(&buffer),
                buffer,
                laid_out_width: width,
                measured: MeasureMemo::default(),
                last_access_frame: self.current_frame,
            },
        );
    }

    /// Shapes a run from scratch and lays it out at `width` (physical bits).
    /// The one place shaping happens for cached runs.
    fn shape_buffer(&mut self, run: &RunSpec<'_>, width: LaidOutWidth) -> Buffer {
        let metrics = shaping_metrics(run.font_size, run.line_height, self.scale_factor);
        let mut buffer = Buffer::new(&mut self.font_system, metrics);
        // Words never break inside (CSS `overflow-wrap: normal`): a run's
        // min-content width is its longest word, so a shrinkable label
        // measures as words, not as a one-glyph-wide column.
        buffer.set_wrap(Wrap::Word);
        buffer.set_size(width.map(f32::from_bits), None);

        let mut attrs = if let Some(family) = run.font_family {
            // Check if fontdb knows this font family name.  If not (e.g. a
            // stale virtual alias), fall back to the generic SansSerif which we
            // configured to a real font at init.
            if self.known_families.contains(family) {
                Attrs::new().family(Family::Name(family))
            } else {
                Attrs::new().family(Family::SansSerif)
            }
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

        let family = self.effective_family(run.font_family);
        if let Some(features) = self.resolve_font_features(family, run.font_features) {
            attrs = attrs.font_features(features);
        }

        let resolved = super::spans::resolve_spans(run.text, run.spans);
        if resolved.is_empty() {
            buffer.set_text(run.text, &attrs, Shaping::Advanced, None);
        } else {
            let segments: Vec<(&str, Attrs<'_>)> = resolved
                .segments
                .iter()
                .map(|seg| {
                    let slice = &run.text[seg.range.clone()];
                    let Some(span_style) = resolved.style_for(seg.style_index) else {
                        return (slice, attrs.clone());
                    };
                    let mut span_attrs = attrs.clone().metadata(seg.style_index);
                    if let Some(ref fam) = span_style.font_family {
                        span_attrs = if self.known_families.contains(fam.as_str()) {
                            span_attrs.family(Family::Name(fam.as_str()))
                        } else {
                            span_attrs.family(Family::SansSerif)
                        };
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
                    if let Some(ls) = span_style.letter_spacing
                        && effective_size > 0.0
                    {
                        span_attrs = span_attrs.letter_spacing(ls / effective_size);
                    }
                    if span_style.font_features.is_some() || span_style.font_family.is_some() {
                        let eff_fam = self.effective_family(
                            span_style.font_family.as_deref().or(run.font_family),
                        );
                        let feats = span_style.font_features.as_ref().or(run.font_features);
                        if let Some(resolved_feats) = self.resolve_font_features(eff_fam, feats) {
                            span_attrs = span_attrs.font_features(resolved_feats);
                        }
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
            buffer.set_rich_text(segments, &attrs, Shaping::Advanced, None);
        }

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

    /// The quad, in device pixels, that draws a glyph placed as `placement`
    /// in `ink`, its raster in `atlas`.
    ///
    /// `None` for a glyph with no texels and for one the atlas has no room
    /// for, as [`atlas_glyph`](Self::atlas_glyph) has them. A glyph drawn
    /// stretched counts toward the degraded glyphs.
    fn raster_quad(
        &mut self,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        placement: RasterPlacement,
        ink: [f32; 4],
    ) -> Option<RasterQuad> {
        let key = self.glyph_key(placement.raster, ink);
        let glyph = self.atlas_glyph(atlas, queue, key)?;
        self.degraded_glyphs += usize::from(placement.is_stretched());
        Some(placement.quad(glyph))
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
    /// let instances = text_renderer.prepare_buffer_with_transform(
    ///     &buffer, atlas, queue, pos, color,
    ///     TextTransform::scaled(scale, scale),
    /// );
    /// ```
    pub fn create_buffer(&mut self, text: &str, font_size: f32, line_height: f32) -> Buffer {
        self.get_or_create_buffer(text, font_size, line_height, None)
    }

    /// Creates a text buffer with a specific font family.
    ///
    /// If the font is not found in fontdb, cosmic-text falls back to the default font.
    pub fn create_buffer_family(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        font_family: Option<&str>,
    ) -> Buffer {
        self.get_or_create_buffer_with_family(
            text,
            font_size,
            line_height,
            None,
            font_family,
            None,
            None,
            Ellipsize::NONE,
            None,
        )
    }

    /// Creates a text buffer with a specific font family and weight.
    ///
    /// Font weight is specified as a numeric value (100-900). If `None`, the
    /// default weight (400/Normal) is used.
    pub fn create_buffer_family_weight(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        font_family: Option<&str>,
        font_weight: Option<u16>,
    ) -> Buffer {
        self.get_or_create_buffer_with_family(
            text,
            font_size,
            line_height,
            None,
            font_family,
            font_weight,
            None,
            Ellipsize::NONE,
            None,
        )
    }

    /// Creates a text buffer with a specific font family, weight, style, and OpenType features.
    ///
    /// Font weight is specified as a numeric value (100-900).
    /// Font style selects the italic/oblique typeface variant via cosmic-text.
    /// Font features control OpenType shaping (ligatures, small caps, etc.).
    pub fn create_buffer_family_weight_style(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        font_family: Option<&str>,
        font_weight: Option<u16>,
        font_style: Option<crate::api::FontStyle>,
        font_features: Option<&crate::api::FontFeatures>,
    ) -> Buffer {
        self.get_or_create_buffer_with_family(
            text,
            font_size,
            line_height,
            None,
            font_family,
            font_weight,
            font_style,
            Ellipsize::NONE,
            font_features,
        )
    }

    /// Creates a text buffer with a specific font family and width for wrapping.
    pub fn create_buffer_with_width_family(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        width: f32,
        font_family: Option<&str>,
    ) -> Buffer {
        self.get_or_create_buffer_with_family(
            text,
            font_size,
            line_height,
            Some(width),
            font_family,
            None,
            None,
            Ellipsize::NONE,
            None,
        )
    }

    /// Creates a text buffer with a specific font family, weight, and width for wrapping.
    pub fn create_buffer_with_width_family_weight(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        width: f32,
        font_family: Option<&str>,
        font_weight: Option<u16>,
    ) -> Buffer {
        self.get_or_create_buffer_with_family(
            text,
            font_size,
            line_height,
            Some(width),
            font_family,
            font_weight,
            None,
            Ellipsize::NONE,
            None,
        )
    }

    /// Creates a text buffer with a specific font family, weight, style, features, and width for wrapping.
    pub fn create_buffer_with_width_family_weight_style(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        width: f32,
        font_family: Option<&str>,
        font_weight: Option<u16>,
        font_style: Option<crate::api::FontStyle>,
        font_features: Option<&crate::api::FontFeatures>,
    ) -> Buffer {
        self.get_or_create_buffer_with_family(
            text,
            font_size,
            line_height,
            Some(width),
            font_family,
            font_weight,
            font_style,
            Ellipsize::NONE,
            font_features,
        )
    }

    /// Creates an ellipsized text buffer with the full set of font options.
    ///
    /// Uses cosmic-text's native ellipsizing which correctly handles shaping,
    /// ligatures, and complex scripts. `overflow` selects the mode:
    /// - `Ellipsis` → end ellipsizing ("Hello wo…")
    /// - `MiddleEllipsis` → middle ellipsizing ("He…rld")
    /// - `Wrap { max_lines: Some(n) }` → wraps `n` lines and end-ellipsizes the last
    ///
    /// A `width` constraint is required for ellipsizing to take effect.
    pub fn create_buffer_ellipsized(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        width: f32,
        font_family: Option<&str>,
        font_weight: Option<u16>,
        font_style: Option<crate::api::FontStyle>,
        overflow: crate::api::TextOverflow,
        font_features: Option<&crate::api::FontFeatures>,
    ) -> Buffer {
        let ellipsize = Ellipsize::for_overflow(overflow);
        self.get_or_create_buffer_with_family(
            text,
            font_size,
            line_height,
            Some(width),
            font_family,
            font_weight,
            font_style,
            ellipsize,
            font_features,
        )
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
            max_width,
            None,
            None,
            None,
            Ellipsize::NONE,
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
        self.get_or_create_buffer(text, font_size, line_height, Some(width))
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
        buffer.set_text(text, &Attrs::new(), Shaping::Advanced, None);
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
        let buffer = self.get_or_create_buffer_with_family(
            text,
            font_size,
            line_height,
            Some(max_width),
            None,
            None,
            None,
            Ellipsize::for_overflow(crate::api::TextOverflow::MiddleEllipsis),
            None,
        );
        // Return the original text — the buffer handles visual truncation via layout
        (buffer, text.to_string())
    }

    /// Prepares text for rendering by rasterizing glyphs and uploading to the atlas.
    ///
    /// Returns a list of TextInstance quads ready for GPU rendering. All coordinates
    /// in the returned instances are in **logical pixels**, matching the position
    /// parameter. The compositor will handle scaling to physical pixels.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
    /// * `color` - Text color [r, g, b, a]
    ///
    /// # Atlas Residency
    ///
    /// The instances hold their glyphs' places in `atlas`, which keeps them
    /// only through the frame they were prepared in: after
    /// [`GlyphAtlas::end_frame`], which the compositor calls at the end of each
    /// render call, a full atlas may give those places to another frame's
    /// glyphs. Prepare instances in each frame that draws them.
    ///
    /// A glyph is left out only when the glyphs one frame draws fill the atlas
    /// at its maximum size, or the glyph alone is larger than it; the
    /// compositor counts it as [`Dropped::Glyph`](crate::Dropped::Glyph), and
    /// it is rasterized once, not every frame it is missing. Animating size
    /// with [`TextTransform::scaled()`] rather than font size keeps that set
    /// small.
    ///
    /// # Large Text
    ///
    /// A glyph drawn larger than
    /// [`MAX_RASTER_PX_PER_EM`](super::MAX_RASTER_PX_PER_EM) device pixels
    /// per em is not rasterized at its size: its instance draws the raster of
    /// that size, stretched, so its `size` is larger than the texels its `uv`
    /// spans. The compositor counts it as
    /// [`Degraded::Glyph`](crate::Degraded::Glyph).
    pub fn prepare_buffer(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
    ) -> Vec<TextInstance> {
        self.prepare_buffer_spaced(buffer, atlas, queue, position, color, 0.0)
    }

    /// The glyph `key` in `atlas`, rasterized and inserted when the atlas does
    /// not hold it.
    ///
    /// `None` for a glyph with no texels, such as a space, and for one the
    /// atlas has no room for, which counts toward the skipped glyphs. A glyph
    /// the atlas refused is not rasterized again while it has no room. A glyph
    /// with no texels is rasterized again each time it is asked for: finding
    /// it empty costs about what drawing a held glyph does.
    fn atlas_glyph(
        &mut self,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        key: GlyphKey,
    ) -> Option<AtlasGlyph> {
        match self.resolve_glyph(atlas, None, queue, key)? {
            ResolvedGlyph::Mask(glyph) | ResolvedGlyph::Color(glyph) => Some(glyph),
        }
    }

    /// Resolves `key` into either the mask atlas or (when `color_atlas` is
    /// provided and the glyph produces color pixels) the RGBA color atlas.
    fn resolve_glyph(
        &mut self,
        atlas: &mut GlyphAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        queue: &wgpu::Queue,
        key: GlyphKey,
    ) -> Option<ResolvedGlyph> {
        if let Some(glyph) = atlas.get(&key) {
            return Some(ResolvedGlyph::Mask(glyph));
        }
        if let Some(ca) = color_atlas.as_deref_mut()
            && let Some(glyph) = ca.get(&key.glyph)
        {
            return Some(ResolvedGlyph::Color(glyph));
        }
        if atlas.refuses(&key)
            || color_atlas
                .as_deref_mut()
                .is_some_and(|ca| ca.refuses(&key.glyph))
        {
            self.skipped_glyphs += 1;
            return None;
        }
        let image = self.rasterizer.image(&mut self.font_system, key)?;
        let placement = image.placement;
        if placement.width == 0 || placement.height == 0 {
            return None;
        }
        if image.content == cosmic_text::SwashContent::Color
            && let Some(ca) = color_atlas
        {
            self.glyphs_rasterized += 1;
            let pixels = match image.source {
                swash::scale::Source::ColorOutline(_) => {
                    srgb_premul_to_linear_premul_srgb(&image.data)
                }
                _ => straight_srgb_to_linear_premul_srgb(&image.data),
            };
            return match ca.insert(queue, key.glyph, placement, &pixels) {
                Ok(glyph) => Some(ResolvedGlyph::Color(glyph)),
                Err(_) => {
                    self.skipped_glyphs += 1;
                    None
                }
            };
        }
        self.glyphs_rasterized += 1;
        match atlas.insert(queue, key, placement, &coverage(image)) {
            Ok(glyph) => Some(ResolvedGlyph::Mask(glyph)),
            Err(_) => {
                self.skipped_glyphs += 1;
                None
            }
        }
    }

    /// Prepares text for rendering with letter spacing applied.
    ///
    /// Like [`prepare_buffer`](Self::prepare_buffer) but with an additional
    /// `letter_spacing` (in logical pixels): each glyph moves right by its
    /// index in the line times the spacing, spaces counted, as layout
    /// measures a spaced line.
    pub fn prepare_buffer_spaced(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
        letter_spacing: f32,
    ) -> Vec<TextInstance> {
        self.prepare_buffer_rich_spaced(
            buffer,
            atlas,
            None,
            queue,
            position,
            color,
            letter_spacing,
            &super::spans::ResolvedSpans::default(),
        )
        .mask
    }

    /// Prepares plain raster glyph instances, resolving per-glyph span colors
    /// from `resolved` via each glyph's `metadata` slot and routing RGBA color
    /// glyphs into `color_atlas` when provided.
    pub(crate) fn prepare_buffer_rich_spaced(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
        letter_spacing: f32,
        resolved: &super::spans::ResolvedSpans,
    ) -> PreparedPlainText {
        let mut mask = Vec::new();
        let mut color_instances = Vec::new();
        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;
        let origin = snap_origin(position, scale).position;
        let has_spans = !resolved.is_empty();

        for run in buffer.layout_runs() {
            for (glyph_index, glyph) in run.glyphs.iter().enumerate() {
                let spacing_offset = glyph_index as f32 * letter_spacing;
                let placement = place_on_grid(
                    glyph,
                    &run,
                    origin,
                    spacing_offset,
                    scale,
                    self.glyph_hinting,
                );
                let glyph_color = if has_spans {
                    resolved.color_for(glyph.metadata, color)
                } else {
                    color
                };
                let Some(routed) = self.raster_quad_routed(
                    atlas,
                    color_atlas.as_deref_mut(),
                    queue,
                    placement,
                    glyph_color,
                ) else {
                    continue;
                };
                match routed {
                    RoutedQuad::Mask(quad) => {
                        let quad = quad.scaled(inv_scale);
                        mask.push(TextInstance::new(
                            quad.position,
                            quad.size,
                            quad.uv,
                            glyph_color,
                        ));
                    }
                    RoutedQuad::Color(quad) => {
                        let quad = quad.scaled(inv_scale);
                        color_instances.push(TextInstance::new(
                            quad.position,
                            quad.size,
                            quad.uv,
                            [1.0, 1.0, 1.0, glyph_color[3]],
                        ));
                    }
                }
            }
        }

        PreparedPlainText {
            mask,
            color: color_instances,
        }
    }

    /// Prepares text for rendering with affine transforms.
    ///
    /// Similar to [`prepare_buffer`](Self::prepare_buffer), but applies skew,
    /// rotation, and/or scale transforms to each glyph for stylized effects.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
    /// * `color` - Text color [r, g, b, a]
    /// * `transform` - Transform parameters (skew, rotation, scale)
    ///
    /// # Example
    /// ```ignore
    /// let transform = TextTransform::italic(-0.3);
    /// let instances = text_renderer.prepare_buffer_with_transform(
    ///     &buffer, atlas, queue, [100.0, 200.0], [1.0, 1.0, 1.0, 1.0], transform,
    /// );
    /// ```
    pub fn prepare_buffer_with_transform(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
        transform: TextTransform,
    ) -> Vec<TextInstance> {
        let mut instances = Vec::new();
        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;

        // Extract transform scale - we apply this CPU-side to both positions AND sizes
        // This ensures proper kerning when scaling text
        let (scale_x, scale_y) = transform.scale;
        let origin = snap_origin(position, scale).position;

        for run in buffer.layout_runs() {
            for glyph in run.glyphs.iter() {
                let placement = place_on_grid(glyph, &run, origin, 0.0, scale, self.glyph_hinting);
                let Some(quad) = self.raster_quad(atlas, queue, placement, color) else {
                    continue;
                };
                let quad = quad.scaled(inv_scale);
                let uv = quad.uv;

                // Offsets from the snapped origin, so the scale (applied CPU-side
                // to positions as well as sizes, which keeps kerning) grows the
                // run from its origin rather than from the page corner.
                let offset_x = quad.position[0] - origin[0];
                let offset_y = quad.position[1] - origin[1];
                let glyph_x = origin[0] + offset_x * scale_x;
                let glyph_y = origin[1] + offset_y * scale_y;
                let glyph_w = quad.size[0] * scale_x;
                let glyph_h = quad.size[1] * scale_y;

                // The pivot for skew and rotation, from the quad's corner. By
                // default the glyph's left edge on the baseline, which lies
                // `top` below the corner: a skew then leans every glyph about
                // the line it sits on, as an oblique face does.
                let origin = match transform.origin {
                    None => [0.0, quad.baseline * scale_y],
                    Some((x, y)) => [x * scale_x, y * scale_y],
                };

                // Pass skew/rotation to shader, but scale is already applied (use 1.0)
                instances.push(TextInstance::with_transform(
                    [glyph_x, glyph_y],
                    [glyph_w, glyph_h],
                    uv,
                    color,
                    [transform.skew, transform.rotation, 1.0, 1.0], // Scale already applied
                    origin,
                ));
            }
        }

        instances
    }

    /// Convenience method: prepare buffer with italic skew.
    ///
    /// This is a shorthand for `prepare_buffer_with_transform` with just a skew value.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
    /// * `color` - Text color [r, g, b, a]
    /// * `skew` - Skew factor (negative = italic left, e.g., -0.3)
    ///
    /// # Example
    /// ```ignore
    /// // Render italic text
    /// let instances = text_renderer.prepare_buffer_italic(
    ///     &buffer, atlas, queue, [100.0, 200.0], [1.0, 1.0, 1.0, 1.0], -0.35,
    /// );
    /// ```
    pub fn prepare_buffer_italic(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
        skew: f32,
    ) -> Vec<TextInstance> {
        self.prepare_buffer_with_transform(
            buffer,
            atlas,
            queue,
            position,
            color,
            TextTransform::italic(skew),
        )
    }

    /// Prepares styled text with outline and shadow effects.
    ///
    /// Returns [`StyledTextInstance`] quads for rendering with the
    /// [`StyledTextPipeline`]. Use this for titles, menu text, and
    /// other stylized text that needs outlines or shadows. They come a layer
    /// at a time in the order the run paints them, every glyph in each
    /// ([`GlyphLayer`]), so drawn in order every shadow lies under every ring
    /// and every ring under every fill.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
    /// * `style` - Text styling (fill, outline, shadow, transform)
    ///
    /// # Example
    /// ```ignore
    /// let style = TextStyle::new()
    ///     .fill([1.0, 1.0, 1.0, 1.0])
    ///     .outline([0.1, 0.1, 0.3, 1.0], 2.0)
    ///     .shadow([0.0, 0.0, 0.0, 0.6], [2.0, 2.0])
    ///     .italic(-0.2);
    ///
    /// let instances = text_renderer.prepare_buffer_styled(
    ///     &buffer, atlas, queue, [100.0, 200.0], style,
    /// );
    /// ```
    pub fn prepare_buffer_styled(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        style: TextStyle,
    ) -> Vec<StyledTextInstance> {
        self.prepare_buffer_rich_styled(
            buffer,
            atlas,
            None,
            queue,
            position,
            style,
            &super::spans::ResolvedSpans::default(),
        )
        .styled
    }

    /// Prepares styled raster glyph instances, resolving per-glyph dilation ink
    /// from `resolved` and tagging each instance's `style` field with its
    /// `glyph.metadata` palette slot (`0` = base, `k >= 1` = `palette[k - 1]`).
    /// Color glyphs bypass outline/shadow effects and emit into `color` with
    /// the run's transform and fill alpha.
    pub(crate) fn prepare_buffer_rich_styled(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        queue: &wgpu::Queue,
        position: [f32; 2],
        style: TextStyle,
        resolved: &super::spans::ResolvedSpans,
    ) -> PreparedStyledText {
        let mut instances = Vec::new();
        let mut color_instances = Vec::new();
        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;

        let transform = style.transform;
        let (scale_x, scale_y) = transform.scale;
        let letter_spacing = style.letter_spacing;
        let origin = snap_origin(position, scale).position;
        let has_spans = !resolved.is_empty();

        for run in buffer.layout_runs() {
            for (glyph_index, glyph) in run.glyphs.iter().enumerate() {
                let spacing_offset = glyph_index as f32 * letter_spacing;
                let placement = place_on_grid(
                    glyph,
                    &run,
                    origin,
                    spacing_offset,
                    scale,
                    self.glyph_hinting,
                );
                let glyph_color = if has_spans {
                    resolved.color_for(glyph.metadata, style.fill)
                } else {
                    style.fill
                };
                let Some(routed) = self.raster_quad_routed(
                    atlas,
                    color_atlas.as_deref_mut(),
                    queue,
                    placement,
                    glyph_color,
                ) else {
                    continue;
                };
                match routed {
                    RoutedQuad::Color(quad) => {
                        let quad = quad.scaled(inv_scale);
                        let offset_x = quad.position[0] - origin[0];
                        let offset_y = quad.position[1] - origin[1];
                        let glyph_x = origin[0] + offset_x * scale_x;
                        let glyph_y = origin[1] + offset_y * scale_y;
                        let glyph_w = quad.size[0] * scale_x;
                        let glyph_h = quad.size[1] * scale_y;
                        let pivot = match transform.origin {
                            None => [0.0, quad.baseline * scale_y],
                            Some((x, y)) => [x * scale_x, y * scale_y],
                        };
                        color_instances.push(TextInstance::with_transform(
                            [glyph_x, glyph_y],
                            [glyph_w, glyph_h],
                            quad.uv,
                            [1.0, 1.0, 1.0, glyph_color[3]],
                            [transform.skew, transform.rotation, 1.0, 1.0],
                            pivot,
                        ));
                    }
                    RoutedQuad::Mask(quad) => {
                        let quad = quad.scaled(inv_scale);
                        let uv = quad.uv;

                        let offset_x = quad.position[0] - origin[0];
                        let offset_y = quad.position[1] - origin[1];
                        let glyph_x = origin[0] + offset_x * scale_x;
                        let glyph_y = origin[1] + offset_y * scale_y;
                        let glyph_w = quad.size[0] * scale_x;
                        let glyph_h = quad.size[1] * scale_y;

                        // Calculate padding needed for outline and shadow
                        // The quad needs to be expanded to have room for effects outside the glyph
                        let outline_pad = style.outline_width;
                        let shadow_pad_x = style.shadow_offset[0].abs() + style.shadow_blur;
                        let shadow_pad_y = style.shadow_offset[1].abs() + style.shadow_blur;
                        let pad_x = outline_pad.max(shadow_pad_x);
                        let pad_y = outline_pad.max(shadow_pad_y);

                        // Expanded quad position and size
                        let expanded_x = glyph_x - pad_x;
                        let expanded_y = glyph_y - pad_y;
                        let expanded_w = glyph_w + pad_x * 2.0;
                        let expanded_h = glyph_h + pad_y * 2.0;

                        // Calculate expanded UV coordinates
                        // UV per pixel for the original glyph
                        let [u0, v0, u1, v1] = uv;
                        let uv_per_px_x = (u1 - u0) / glyph_w;
                        let uv_per_px_y = (v1 - v0) / glyph_h;

                        // Expand UV range (these may go "outside" the glyph, which is fine -
                        // the shader will return 0 when sampling outside glyph_uv_bounds)
                        let expanded_u0 = u0 - pad_x * uv_per_px_x;
                        let expanded_v0 = v0 - pad_y * uv_per_px_y;
                        let expanded_u1 = u1 + pad_x * uv_per_px_x;
                        let expanded_v1 = v1 + pad_y * uv_per_px_y;

                        // The pivot, from the padded quad's corner: by default the
                        // glyph's left edge on the baseline (see
                        // `prepare_buffer_with_transform`).
                        let origin = match transform.origin {
                            None => [pad_x, quad.baseline * scale_y + pad_y],
                            Some((x, y)) => [x * scale_x + pad_x, y * scale_y + pad_y],
                        };

                        let mut instance = StyledTextInstance::with_transform(
                            [expanded_x, expanded_y],
                            [expanded_w, expanded_h],
                            [expanded_u0, expanded_v0, expanded_u1, expanded_v1],
                            [transform.skew, transform.rotation, 1.0, 1.0],
                            origin,
                        );
                        // Set the original glyph UV bounds for sampling bounds checking
                        instance.glyph_uv_bounds = uv;
                        instance.style = if has_spans { glyph.metadata as u32 } else { 0 };
                        instances.push(instance);
                    }
                }
            }
        }

        PreparedStyledText {
            styled: in_paint_order(&instances, &style, StyledTextInstance::on_layer),
            color: color_instances,
        }
    }

    /// Prepares text with per-character instances for animation.
    ///
    /// Returns a vector of instances in character order. The index in the
    /// returned vector corresponds to the character index, enabling staggered
    /// animations (e.g., wave effects, typewriter reveals).
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
    /// * `color` - Text color [r, g, b, a]
    ///
    /// # Example
    /// ```ignore
    /// // Prepare once
    /// let char_instances = text_renderer.prepare_buffer_per_char(
    ///     &buffer, atlas, queue, [100.0, 200.0], [1.0, 1.0, 1.0, 1.0],
    /// );
    ///
    /// // Each frame - animate by character index
    /// for (i, inst) in char_instances.iter_mut().enumerate() {
    ///     let delay = i as f32 * 0.05;
    ///     let t = (time - delay).max(0.0).min(1.0);
    ///     // Apply wave effect
    ///     inst.position[1] += (t * std::f32::consts::PI).sin() * 5.0;
    /// }
    /// ```
    pub fn prepare_buffer_per_char(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
    ) -> Vec<TextInstance> {
        // This is the same as prepare_buffer, but guaranteed to be in character order
        // (which prepare_buffer already does, but this method makes the contract explicit)
        self.prepare_buffer(buffer, atlas, queue, position, color)
    }

    /// Measures the size of text without rendering.
    ///
    /// Returns (width, height) in **logical pixels**.
    pub fn measure(&self, buffer: &Buffer) -> (f32, f32) {
        measure_buffer(buffer, self.scale_factor)
    }

    /// Measures the width of a text buffer in logical pixels.
    pub fn measure_buffer_width(&self, buffer: &Buffer) -> f32 {
        self.measure(buffer).0
    }

    /// Measures the height of a text buffer in logical pixels.
    pub fn measure_buffer_height(&self, buffer: &Buffer) -> f32 {
        self.measure(buffer).1
    }

    // =========================================================================
    // Hit Testing & Cursor Positioning
    // =========================================================================

    /// Maps a screen position to a text cursor location.
    ///
    /// Given a position in **logical pixels** relative to the text origin,
    /// returns the cursor position within the text buffer. This is the foundation
    /// for click-to-position cursor placement.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `x` - X position relative to text origin, in logical pixels
    /// * `y` - Y position relative to text origin, in logical pixels
    ///
    /// # Returns
    /// A [`TextCursor`] containing the byte index, line, and affinity,
    /// or `None` if the position is outside all text content.
    ///
    /// # Example
    /// ```ignore
    /// // On mouse click at (local_x, local_y) relative to text origin
    /// if let Some(cursor) = text_renderer.hit_test(&buffer, local_x, local_y) {
    ///     text_state.cursor_index = cursor.index;
    /// }
    /// ```
    pub fn hit_test(&self, buffer: &Buffer, x: f32, y: f32) -> Option<TextCursor> {
        let scale = self.scale_factor;

        // Convert logical to physical for cosmic_text
        let phys_x = x * scale;
        let phys_y = y * scale;

        // cosmic_text::Buffer::hit returns a Cursor with line/index/affinity
        // NOTE: hit.index is line-relative, we need to convert to absolute
        let hit = buffer.hit(phys_x, phys_y)?;

        // Calculate absolute byte offset by summing lengths of previous lines
        let mut absolute_offset = 0usize;
        for (i, line) in buffer.lines.iter().enumerate() {
            if i == hit.line {
                break;
            }
            absolute_offset += line.text().len() + 1; // +1 for newline
        }
        let absolute_index = absolute_offset + hit.index;

        let affinity = match hit.affinity {
            cosmic_text::Affinity::Before => CursorAffinity::Before,
            cosmic_text::Affinity::After => CursorAffinity::After,
        };

        Some(TextCursor {
            index: absolute_index,
            line: hit.line,
            affinity,
        })
    }

    /// Gets the visual position of a cursor for caret rendering.
    ///
    /// Given a byte index in the text, returns the position and height
    /// for drawing a blinking caret in **logical pixels**.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `index` - Byte index in the source text
    ///
    /// # Returns
    /// `(x, y, height)` in logical pixels for drawing the caret,
    /// or `None` if the index is invalid.
    ///
    /// # Example
    /// ```ignore
    /// if let Some((x, y, height)) = text_renderer.get_cursor_pos(&buffer, cursor_index) {
    ///     draw_caret(text_origin_x + x, text_origin_y + y, height);
    /// }
    /// ```
    pub fn get_cursor_pos(&self, buffer: &Buffer, index: usize) -> Option<(f32, f32, f32)> {
        let inv_scale = 1.0 / self.scale_factor;

        // Build line byte offset map (glyph indices are line-relative)
        let mut line_byte_offsets: Vec<usize> = Vec::new();
        let mut cumulative_offset = 0usize;
        for line in buffer.lines.iter() {
            line_byte_offsets.push(cumulative_offset);
            cumulative_offset += line.text().len() + 1; // +1 for newline
        }

        for run in buffer.layout_runs() {
            let line_offset = line_byte_offsets.get(run.line_i).copied().unwrap_or(0);

            // Check if cursor is at the start of this line
            if run.glyphs.is_empty() {
                // Empty line - cursor at line start
                if index == line_offset {
                    let x = 0.0;
                    let y = run.line_top * inv_scale;
                    let height = run.line_height * inv_scale;
                    return Some((x, y, height));
                }
                continue;
            }

            for glyph in run.glyphs.iter() {
                let abs_start = line_offset + glyph.start;
                let abs_end = line_offset + glyph.end;

                // Cursor before this glyph
                if index == abs_start {
                    let x = glyph.x * inv_scale;
                    let y = run.line_top * inv_scale;
                    let height = run.line_height * inv_scale;
                    return Some((x, y, height));
                }

                // Cursor after this glyph (at end of glyph)
                if index == abs_end {
                    let x = (glyph.x + glyph.w) * inv_scale;
                    let y = run.line_top * inv_scale;
                    let height = run.line_height * inv_scale;
                    return Some((x, y, height));
                }
            }

            // Check if cursor is within this run's range
            if let Some(last_glyph) = run.glyphs.last() {
                let abs_start = line_offset + last_glyph.start;
                let abs_end = line_offset + last_glyph.end;
                if index > abs_start && index <= abs_end {
                    let x = (last_glyph.x + last_glyph.w) * inv_scale;
                    let y = run.line_top * inv_scale;
                    let height = run.line_height * inv_scale;
                    return Some((x, y, height));
                }
            }
        }

        // Fallback: cursor at end of text
        if let Some(run) = buffer.layout_runs().last() {
            if let Some(last_glyph) = run.glyphs.last() {
                let x = (last_glyph.x + last_glyph.w) * inv_scale;
                let y = run.line_top * inv_scale;
                let height = run.line_height * inv_scale;
                return Some((x, y, height));
            }
            // Empty last run
            let y = run.line_top * inv_scale;
            let height = run.line_height * inv_scale;
            return Some((0.0, y, height));
        }

        None
    }

    /// Moves the cursor up one visual line, preserving horizontal position.
    ///
    /// This implements native-style vertical cursor navigation where the cursor
    /// maintains its horizontal "affinity" position as it moves between lines.
    /// If a target line is shorter than the preferred X position, the cursor
    /// moves to the end of that line but remembers the original X for subsequent
    /// vertical movements.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `index` - Current cursor byte index
    /// * `preferred_x` - The horizontal position to try to maintain (in logical pixels)
    ///
    /// # Returns
    /// The new cursor byte index on the line above, or the document start
    /// if already on the first line.
    ///
    /// # Example
    /// ```ignore
    /// // Track preferred_x in your editor state
    /// let preferred_x = state.preferred_x.unwrap_or_else(|| {
    ///     text_renderer.get_cursor_pos(&buffer, state.cursor).map(|(x, _, _)| x).unwrap_or(0.0)
    /// });
    /// let new_index = text_renderer.cursor_up(&buffer, state.cursor, preferred_x);
    /// state.cursor = new_index;
    /// ```
    pub fn cursor_up(&self, buffer: &Buffer, index: usize, preferred_x: f32) -> Option<usize> {
        let inv_scale = 1.0 / self.scale_factor;

        // Build logical line byte offset map
        let mut line_byte_offsets: Vec<usize> = Vec::new();
        let mut cumulative_offset = 0usize;
        for line in buffer.lines.iter() {
            line_byte_offsets.push(cumulative_offset);
            cumulative_offset += line.text().len() + 1;
        }

        // Build visual line info from layout runs
        // Each layout run IS a visual line (handles wrapping correctly)
        // Store: (line_top, line_height, first_byte, last_byte)
        let mut visual_lines: Vec<(f32, f32, usize, usize)> = Vec::new();

        for run in buffer.layout_runs() {
            let line_offset = line_byte_offsets.get(run.line_i).copied().unwrap_or(0);

            // Calculate byte range for this visual line from its glyphs
            let (first_byte, last_byte) = if run.glyphs.is_empty() {
                (line_offset, line_offset)
            } else {
                let first = line_offset + run.glyphs.first().map(|g| g.start).unwrap_or(0);
                let last = line_offset + run.glyphs.last().map(|g| g.end).unwrap_or(0);
                (first, last)
            };

            visual_lines.push((run.line_top, run.line_height, first_byte, last_byte));
        }

        if visual_lines.is_empty() {
            return Some(0);
        }

        // Find current visual line based on cursor index
        let mut current_visual_line = 0;
        for (i, (_, _, first_byte, last_byte)) in visual_lines.iter().enumerate() {
            // Cursor is on this line if it's within or at the boundaries
            if index >= *first_byte && index <= *last_byte {
                current_visual_line = i;
                break;
            }
            // Also handle cursor at start of next line (between lines)
            if let Some((_, _, next_first, _)) = visual_lines.get(i + 1)
                && index > *last_byte
                && index < *next_first
            {
                current_visual_line = i;
                break;
            }
            // Fallback: cursor is past this line
            if index >= *first_byte {
                current_visual_line = i;
            }
        }

        // If on first line, move to document start
        if current_visual_line == 0 {
            return Some(0);
        }

        // Get target line (one above)
        let target_visual_line = current_visual_line - 1;
        let (target_y, target_height, _, _) = visual_lines[target_visual_line];

        // Hit test at preferred_x on the target line's vertical center
        let target_y_center = (target_y + target_height / 2.0) * inv_scale;
        self.hit_test(buffer, preferred_x, target_y_center)
            .map(|cursor| cursor.index)
    }

    /// Moves the cursor up one visual line - convenience method with buffer creation.
    ///
    /// This is the ergonomic version that handles buffer creation internally.
    /// Use this when you don't already have a buffer for other operations.
    ///
    /// # Arguments
    /// * `text` - The source text
    /// * `font_size` - Font size in logical pixels
    /// * `line_height` - Line height in logical pixels
    /// * `max_width` - Maximum width for text wrapping
    /// * `index` - Current cursor byte index
    /// * `preferred_x` - The horizontal position to try to maintain
    ///
    /// # Example
    /// ```ignore
    /// let new_index = text_renderer.cursor_up_in_text(
    ///     &text, 16.0, 24.0, 400.0,
    ///     cursor_index, preferred_x,
    /// );
    /// ```
    pub fn cursor_up_in_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: f32,
        index: usize,
        preferred_x: f32,
    ) -> Option<usize> {
        let buffer = self.create_buffer_with_width(text, font_size, line_height, max_width);
        self.cursor_up(&buffer, index, preferred_x)
    }

    /// Moves the cursor down one visual line - convenience method with buffer creation.
    ///
    /// This is the ergonomic version that handles buffer creation internally.
    /// Use this when you don't already have a buffer for other operations.
    ///
    /// # Arguments
    /// * `text` - The source text
    /// * `font_size` - Font size in logical pixels
    /// * `line_height` - Line height in logical pixels
    /// * `max_width` - Maximum width for text wrapping
    /// * `index` - Current cursor byte index
    /// * `preferred_x` - The horizontal position to try to maintain
    pub fn cursor_down_in_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: f32,
        index: usize,
        preferred_x: f32,
    ) -> Option<usize> {
        let buffer = self.create_buffer_with_width(text, font_size, line_height, max_width);
        self.cursor_down(&buffer, index, preferred_x)
    }

    /// Gets cursor position - convenience method with buffer creation.
    ///
    /// Use this when you don't already have a buffer for other operations.
    pub fn cursor_pos_in_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: f32,
        index: usize,
    ) -> Option<(f32, f32, f32)> {
        let buffer = self.create_buffer_with_width(text, font_size, line_height, max_width);
        self.get_cursor_pos(&buffer, index)
    }

    /// Moves the cursor down one visual line, preserving horizontal position.
    ///
    /// This implements native-style vertical cursor navigation where the cursor
    /// maintains its horizontal "affinity" position as it moves between lines.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `index` - Current cursor byte index
    /// * `preferred_x` - The horizontal position to try to maintain (in logical pixels)
    ///
    /// # Returns
    /// The new cursor byte index on the line below, or the document end
    /// if already on the last line.
    ///
    /// # Example
    /// ```ignore
    /// let preferred_x = state.preferred_x.unwrap_or_else(|| {
    ///     text_renderer.get_cursor_pos(&buffer, state.cursor).map(|(x, _, _)| x).unwrap_or(0.0)
    /// });
    /// let new_index = text_renderer.cursor_down(&buffer, state.cursor, preferred_x);
    /// state.cursor = new_index;
    /// ```
    pub fn cursor_down(&self, buffer: &Buffer, index: usize, preferred_x: f32) -> Option<usize> {
        let inv_scale = 1.0 / self.scale_factor;

        // Build logical line byte offset map
        let mut line_byte_offsets: Vec<usize> = Vec::new();
        let mut cumulative_offset = 0usize;
        for line in buffer.lines.iter() {
            line_byte_offsets.push(cumulative_offset);
            cumulative_offset += line.text().len() + 1;
        }

        let total_text_len = cumulative_offset.saturating_sub(1); // Subtract final newline

        // Build visual line info from layout runs
        // Each layout run IS a visual line (handles wrapping correctly)
        // Store: (line_top, line_height, first_byte, last_byte)
        let mut visual_lines: Vec<(f32, f32, usize, usize)> = Vec::new();

        for run in buffer.layout_runs() {
            let line_offset = line_byte_offsets.get(run.line_i).copied().unwrap_or(0);

            // Calculate byte range for this visual line from its glyphs
            let (first_byte, last_byte) = if run.glyphs.is_empty() {
                (line_offset, line_offset)
            } else {
                let first = line_offset + run.glyphs.first().map(|g| g.start).unwrap_or(0);
                let last = line_offset + run.glyphs.last().map(|g| g.end).unwrap_or(0);
                (first, last)
            };

            visual_lines.push((run.line_top, run.line_height, first_byte, last_byte));
        }

        if visual_lines.is_empty() {
            return Some(total_text_len);
        }

        // Find current visual line based on cursor index
        let mut current_visual_line = 0;
        for (i, (_, _, first_byte, last_byte)) in visual_lines.iter().enumerate() {
            // Cursor is on this line if it's within or at the boundaries
            if index >= *first_byte && index <= *last_byte {
                current_visual_line = i;
                break;
            }
            // Also handle cursor at start of next line (between lines)
            if let Some((_, _, next_first, _)) = visual_lines.get(i + 1)
                && index > *last_byte
                && index < *next_first
            {
                current_visual_line = i;
                break;
            }
            // Fallback: cursor is past this line
            if index >= *first_byte {
                current_visual_line = i;
            }
        }

        // If on last line, move to document end
        if current_visual_line >= visual_lines.len() - 1 {
            return Some(total_text_len);
        }

        // Get target line (one below)
        let target_visual_line = current_visual_line + 1;
        let (target_y, target_height, _, _) = visual_lines[target_visual_line];

        // Hit test at preferred_x on the target line's vertical center
        let target_y_center = (target_y + target_height / 2.0) * inv_scale;
        self.hit_test(buffer, preferred_x, target_y_center)
            .map(|cursor| cursor.index)
    }

    /// Gets the visual bounds of a text selection for highlight rendering.
    ///
    /// Given a selection range (start, end) as byte indices, returns a list
    /// of rectangles covering the selected text. Multiple rectangles are
    /// returned when the selection spans multiple lines.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `start` - Start byte index of selection
    /// * `end` - End byte index of selection
    ///
    /// # Returns
    /// A vector of `(x, y, width, height)` rectangles in logical pixels.
    ///
    /// # Example
    /// ```ignore
    /// let rects = text_renderer.get_selection_rects(&buffer, selection.start, selection.end);
    /// for (x, y, w, h) in rects {
    ///     draw_selection_highlight(text_origin_x + x, text_origin_y + y, w, h);
    /// }
    /// ```
    pub fn get_selection_rects(
        &self,
        buffer: &Buffer,
        start: usize,
        end: usize,
    ) -> Vec<(f32, f32, f32, f32)> {
        let mut rects = Vec::new();
        let inv_scale = 1.0 / self.scale_factor;

        let (sel_start, sel_end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };

        // Build a map of line index -> byte offset in the source text.
        // cosmic_text glyph.start/end are relative to the line, not absolute.
        let mut line_byte_offsets: Vec<usize> = Vec::new();
        let mut cumulative_offset = 0usize;
        for line in buffer.lines.iter() {
            line_byte_offsets.push(cumulative_offset);
            // Add line text length + 1 for the newline character
            cumulative_offset += line.text().len() + 1;
        }

        for run in buffer.layout_runs() {
            // Get the byte offset for this run's source line
            let line_offset = line_byte_offsets.get(run.line_i).copied().unwrap_or(0);

            // Track the selection region on this line
            let mut line_start_x: Option<f32> = None;
            let mut line_end_x: f32 = 0.0;

            for glyph in run.glyphs.iter() {
                // Convert line-relative glyph indices to absolute
                let abs_glyph_start = line_offset + glyph.start;
                let abs_glyph_end = line_offset + glyph.end;

                // Check if this glyph overlaps the selection
                let glyph_in_selection = abs_glyph_start < sel_end && abs_glyph_end > sel_start;

                if glyph_in_selection {
                    if line_start_x.is_none() {
                        line_start_x = Some(glyph.x);
                    }
                    line_end_x = glyph.x + glyph.w;
                }
            }

            // If we found selected text on this line, add a rect
            if let Some(start_x) = line_start_x {
                rects.push((
                    start_x * inv_scale,
                    run.line_top * inv_scale,
                    (line_end_x - start_x) * inv_scale,
                    run.line_height * inv_scale,
                ));
            }
        }

        rects
    }

    /// Returns a mutable reference to the font system.
    pub fn font_system_mut(&mut self) -> &mut FontSystem {
        &mut self.font_system
    }

    /// Returns a reference to the font system.
    pub fn font_system(&self) -> &FontSystem {
        &self.font_system
    }

    // =========================================================================
    // IME / Preedit Support
    // =========================================================================

    /// Creates a buffer with preedit text inserted at the cursor position.
    ///
    /// This is used for IME (Input Method Editor) rendering where provisional
    /// composition text needs to be displayed before being committed.
    ///
    /// # Arguments
    /// * `text` - The committed text content
    /// * `cursor` - Byte position where preedit should be inserted
    /// * `preedit` - The IME composition text to insert
    /// * `font_size` - Font size in logical pixels
    /// * `line_height` - Line height in logical pixels
    ///
    /// # Returns
    /// A tuple of `(Buffer, preedit_start, preedit_end)` where:
    /// - `Buffer` contains the display text (text + preedit)
    /// - `preedit_start` is the byte offset where preedit begins in the display text
    /// - `preedit_end` is the byte offset where preedit ends
    ///
    /// # Example
    /// ```ignore
    /// let (buffer, preedit_start, preedit_end) = text_renderer.create_buffer_with_preedit(
    ///     "Hello ",
    ///     6, // Cursor after "Hello "
    ///     "とうきょう",
    ///     16.0,
    ///     24.0,
    /// );
    /// // buffer contains "Hello とうきょう"
    /// // preedit_start = 6, preedit_end = 6 + "とうきょう".len()
    /// ```
    pub fn create_buffer_with_preedit(
        &mut self,
        text: &str,
        cursor: usize,
        preedit: &str,
        font_size: f32,
        line_height: f32,
    ) -> (Buffer, usize, usize) {
        let cursor = text.floor_char_boundary(cursor.min(text.len()));
        let preedit_start = cursor;
        let preedit_end = cursor + preedit.len();

        // Build display text: text[..cursor] + preedit + text[cursor..]
        let mut display_text = String::with_capacity(text.len() + preedit.len());
        display_text.push_str(&text[..cursor]);
        display_text.push_str(preedit);
        display_text.push_str(&text[cursor..]);

        let buffer = self.create_buffer(&display_text, font_size, line_height);
        (buffer, preedit_start, preedit_end)
    }

    /// Creates a buffer with preedit text, constrained to a width.
    ///
    /// Like [`create_buffer_with_preedit`](Self::create_buffer_with_preedit) but
    /// with text wrapping at the specified width.
    ///
    /// # Arguments
    /// * `text` - The committed text content
    /// * `cursor` - Byte position where preedit should be inserted
    /// * `preedit` - The IME composition text to insert
    /// * `font_size` - Font size in logical pixels
    /// * `line_height` - Line height in logical pixels
    /// * `width` - Maximum width for text wrapping
    pub fn create_buffer_with_preedit_and_width(
        &mut self,
        text: &str,
        cursor: usize,
        preedit: &str,
        font_size: f32,
        line_height: f32,
        width: f32,
    ) -> (Buffer, usize, usize) {
        let cursor = text.floor_char_boundary(cursor.min(text.len()));
        let preedit_start = cursor;
        let preedit_end = cursor + preedit.len();

        // Build display text
        let mut display_text = String::with_capacity(text.len() + preedit.len());
        display_text.push_str(&text[..cursor]);
        display_text.push_str(preedit);
        display_text.push_str(&text[cursor..]);

        let buffer = self.create_buffer_with_width(&display_text, font_size, line_height, width);
        (buffer, preedit_start, preedit_end)
    }

    /// Gets the underline rectangle for preedit text.
    ///
    /// Returns rectangles for rendering an underline beneath the preedit region.
    /// The underline indicates provisional (uncommitted) IME composition text.
    ///
    /// # Arguments
    /// * `buffer` - The shaped buffer containing preedit text
    /// * `preedit_start` - Start byte offset of preedit in the buffer
    /// * `preedit_end` - End byte offset of preedit in the buffer
    /// * `underline_offset` - Vertical offset from baseline (positive = down)
    /// * `underline_thickness` - Thickness of the underline
    ///
    /// # Returns
    /// Vector of `(x, y, width, height)` rectangles in logical pixels.
    /// Multiple rectangles are returned if preedit spans multiple lines.
    ///
    /// # Example
    /// ```ignore
    /// let (buffer, start, end) = text_renderer.create_buffer_with_preedit(
    ///     "Hello ", 6, "とうきょう", 16.0, 24.0
    /// );
    /// let underlines = text_renderer.get_preedit_underline_rects(
    ///     &buffer, start, end, 2.0, 1.0
    /// );
    /// for (x, y, w, h) in underlines {
    ///     draw_rect(text_origin_x + x, text_origin_y + y, w, h, underline_color);
    /// }
    /// ```
    pub fn get_preedit_underline_rects(
        &self,
        buffer: &Buffer,
        preedit_start: usize,
        preedit_end: usize,
        underline_offset: f32,
        underline_thickness: f32,
    ) -> Vec<(f32, f32, f32, f32)> {
        // Get selection rects for the preedit range
        let sel_rects = self.get_selection_rects(buffer, preedit_start, preedit_end);

        // Convert selection rects to underline rects
        // Selection rect: (x, y, width, height) where y is top of line
        // Underline: positioned at bottom of line + offset
        sel_rects
            .into_iter()
            .map(|(x, y, w, line_height)| {
                let underline_y = y + line_height + underline_offset;
                (x, underline_y, w, underline_thickness)
            })
            .collect()
    }

    /// Gets the cursor position within preedit text for IME window placement.
    ///
    /// This returns the screen position where the IME candidate window should
    /// appear, based on the cursor position within the preedit text.
    ///
    /// # Arguments
    /// * `buffer` - The shaped buffer containing preedit text
    /// * `preedit_start` - Start byte offset of preedit in the buffer
    /// * `preedit_cursor` - Cursor position within preedit as (start, end)
    ///
    /// # Returns
    /// `(x, y, height)` in logical pixels for IME window placement,
    /// or `None` if position cannot be determined.
    ///
    /// # Example
    /// ```ignore
    /// // preedit_cursor from ImeEvent::Preedit { cursor: Some((6, 6)), .. }
    /// if let Some((x, y, h)) = text_renderer.get_preedit_cursor_pos(
    ///     &buffer, preedit_start, (6, 6)
    /// ) {
    ///     // Convert to physical coordinates and set IME cursor area
    ///     window.set_ime_cursor_area(
    ///         PhysicalPosition::new(x * scale, y * scale),
    ///         PhysicalSize::new(1, h * scale),
    ///     );
    /// }
    /// ```
    pub fn get_preedit_cursor_pos(
        &self,
        buffer: &Buffer,
        preedit_start: usize,
        preedit_cursor: (usize, usize),
    ) -> Option<(f32, f32, f32)> {
        // The cursor position within the preedit is relative to preedit start
        let (cursor_offset, _) = preedit_cursor;
        let absolute_cursor = preedit_start + cursor_offset;
        self.get_cursor_pos(buffer, absolute_cursor)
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
        let run = RunSpec {
            text,
            spans,
            font_size,
            line_height,
            font_family,
            font_weight,
            font_style,
            ellipsize: Ellipsize::NONE,
            font_features,
        };
        let scale = self.scale_factor;
        let key = run.key(scale);
        let width = physical_width_bits(max_width, scale);
        self.shape_if_absent(&key, width, &run);
        let frame = self.current_frame;
        let Some(entry) = self.buffer_cache.get_mut(&key) else {
            let buffer = self.shape_buffer(&run, width);
            return measure_buffer(&buffer, scale);
        };
        entry.last_access_frame = frame;
        if let Some(size) = entry.measured.get(width) {
            return size;
        }
        if entry.lay_out_at(width, &mut self.font_system) {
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

// =============================================================================
// SDF Text Methods (feature: text-sdf)
// =============================================================================

#[cfg(feature = "text-sdf")]
impl TextRenderer {
    /// Prepares text for SDF rendering.
    ///
    /// Unlike raster rendering, SDF text is resolution-independent. The `target_size`
    /// determines the display size, while the actual SDF is generated at a fixed
    /// atlas size for quality.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer (from `create_buffer`)
    /// * `sdf_atlas` - The SDF glyph atlas
    /// * `sdf_generator` - The SDF generator
    /// * `queue` - GPU command queue
    /// * `position` - Base position [x, y] in logical pixels
    /// * `target_size` - Desired display font size in logical pixels
    /// * `letter_spacing` - Tracking after every glyph, spaces included, in
    ///   logical pixels at `target_size`
    ///
    /// # Returns
    /// Vector of SDF text instances ready for rendering, or empty if generation fails
    /// or `target_size` is no size above zero.
    ///
    /// # Example
    /// ```ignore
    /// // Create buffer at layout size (e.g., 24px for metric calculation)
    /// let buffer = text_renderer.create_buffer("Hello", 24.0, 28.8);
    ///
    /// // Render at dynamic size (e.g., animated 48px)
    /// let instances = text_renderer.prepare_buffer_sdf(
    ///     &buffer, &mut sdf_atlas, &sdf_generator, &queue,
    ///     [100.0, 200.0], 48.0, 0.0,
    /// );
    /// ```
    /// Prepares scalable (SDF) text for rendering.
    ///
    /// Color glyphs (emoji, COLR, CBDT/sbix bitmaps) are bitmaps rather than
    /// monochrome outlines and bypass SDF generation when prepared through the
    /// compositor, rendering via the color text lane instead.
    #[allow(clippy::too_many_arguments)] // All args are distinct and required for SDF text rendering
    pub fn prepare_buffer_sdf(
        &mut self,
        buffer: &Buffer,
        sdf_atlas: &mut SdfAtlas,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
        position: [f32; 2],
        target_size: f32,
        letter_spacing: f32,
    ) -> Vec<SdfTextInstance> {
        self.prepare_buffer_sdf_with_color(
            buffer,
            sdf_atlas,
            None,
            sdf_generator,
            queue,
            position,
            target_size,
            letter_spacing,
            1.0,
        )
        .sdf
    }

    /// Prepares scalable (SDF) text, routing color glyphs to `color_atlas` so
    /// emoji render in full color alongside resolution-independent MSDF text.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_buffer_sdf_with_color(
        &mut self,
        buffer: &Buffer,
        sdf_atlas: &mut SdfAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
        position: [f32; 2],
        target_size: f32,
        letter_spacing: f32,
        alpha: f32,
    ) -> PreparedSdfText {
        let target_size = drawable_size(target_size);
        if target_size == 0.0 {
            return PreparedSdfText {
                sdf: Vec::new(),
                color: Vec::new(),
            };
        }
        let mut instances = Vec::new();
        let mut color_instances = Vec::new();
        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;

        // Get the layout font size from buffer metrics
        let layout_size = buffer.metrics().font_size * inv_scale;

        // Scale factor from layout to target size
        let size_scale = target_size / layout_size;

        // SDF parameters for anti-aliasing
        let sdf_size = sdf_generator.glyph_size() as f32;
        let sdf_range = sdf_generator.range();

        for run in buffer.layout_runs() {
            for (glyph_index, glyph) in run.glyphs.iter().enumerate() {
                let glyph_size = glyph.font_size * inv_scale * size_scale;
                let [pen_x, baseline_y] = sdf_pen(glyph, &run, inv_scale * size_scale);
                let pen_x = pen_x + glyph_index as f32 * letter_spacing;

                if let Some(ca) = color_atlas.as_deref_mut()
                    && let Some(quad) =
                        self.try_color_glyph_at_size(ca, queue, glyph, glyph_size * scale)
                {
                    let logical_scale = quad.stretch * inv_scale;
                    color_instances.push(TextInstance::new(
                        [
                            position[0] + pen_x + quad.glyph.left as f32 * logical_scale,
                            position[1] + baseline_y - quad.glyph.top as f32 * logical_scale,
                        ],
                        [
                            quad.glyph.location.width as f32 * logical_scale,
                            quad.glyph.location.height as f32 * logical_scale,
                        ],
                        quad.glyph.location.uv(),
                        [1.0, 1.0, 1.0, alpha],
                    ));
                    continue;
                }

                let Some(location) = self.sdf_atlas_glyph(sdf_atlas, sdf_generator, queue, glyph)
                else {
                    continue;
                };
                let (uv, metrics) = (location.uv(), location.metrics);
                let screen_px_range = (glyph_size / sdf_size) * sdf_range * 2.0;

                // Position using plane_bounds (em units * glyph_size = pixels)
                let pb = &metrics.plane_bounds;
                let glyph_x = position[0] + pen_x + pb.left * glyph_size;
                let glyph_y = position[1] + baseline_y - pb.top * glyph_size;
                let glyph_w = pb.width() * glyph_size;
                let glyph_h = pb.height() * glyph_size;

                let mut instance = SdfTextInstance::new(
                    [glyph_x, glyph_y],
                    [glyph_w, glyph_h],
                    uv,
                    screen_px_range,
                );
                instance.style = glyph.metadata as u32;
                instances.push(instance);
            }
        }

        PreparedSdfText {
            sdf: instances,
            color: color_instances,
        }
    }

    /// Prepares styled SDF text with outline and shadow effects, a layer at a
    /// time in the order the run paints them, as
    /// [`prepare_buffer_styled`](Self::prepare_buffer_styled) does.
    ///
    /// Color glyphs bypass SDF and outline/shadow effects when prepared through
    /// the compositor, rendering through the color text lane with the run's
    /// transform and fill alpha.
    #[allow(clippy::too_many_arguments)] // All args are distinct and required for SDF text rendering
    pub fn prepare_buffer_sdf_styled(
        &mut self,
        buffer: &Buffer,
        sdf_atlas: &mut SdfAtlas,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
        position: [f32; 2],
        style: TextStyle,
        target_size: f32,
    ) -> Vec<SdfTextInstance> {
        self.prepare_buffer_sdf_styled_with_color(
            buffer,
            sdf_atlas,
            None,
            sdf_generator,
            queue,
            position,
            style,
            target_size,
        )
        .sdf
    }

    /// Prepares styled SDF text while routing color glyphs to `color_atlas`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_buffer_sdf_styled_with_color(
        &mut self,
        buffer: &Buffer,
        sdf_atlas: &mut SdfAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
        position: [f32; 2],
        style: TextStyle,
        target_size: f32,
    ) -> PreparedSdfText {
        let target_size = drawable_size(target_size);
        if target_size == 0.0 {
            return PreparedSdfText {
                sdf: Vec::new(),
                color: Vec::new(),
            };
        }
        let mut instances = Vec::new();
        let mut color_instances = Vec::new();
        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;

        let layout_size = buffer.metrics().font_size * inv_scale;
        let size_scale = target_size / layout_size;

        let transform = style.transform;
        let (scale_x, scale_y) = transform.scale;

        let sdf_size = sdf_generator.glyph_size() as f32;
        let sdf_range = sdf_generator.range();
        let scale_mean = (scale_x * scale_y).abs().sqrt();

        for run in buffer.layout_runs() {
            for (glyph_index, glyph) in run.glyphs.iter().enumerate() {
                let glyph_size = glyph.font_size * inv_scale * size_scale;
                let [pen_x, baseline_y] = sdf_pen(glyph, &run, inv_scale * size_scale);
                let pen_x = pen_x + glyph_index as f32 * style.letter_spacing;

                if let Some(ca) = color_atlas.as_deref_mut()
                    && let Some(quad) =
                        self.try_color_glyph_at_size(ca, queue, glyph, glyph_size * scale)
                {
                    let logical_scale = quad.stretch * inv_scale;
                    let base_x = pen_x + quad.glyph.left as f32 * logical_scale;
                    let base_y = baseline_y - quad.glyph.top as f32 * logical_scale;
                    let base_w = quad.glyph.location.width as f32 * logical_scale;
                    let base_h = quad.glyph.location.height as f32 * logical_scale;
                    let glyph_x = position[0] + base_x * scale_x;
                    let glyph_y = position[1] + base_y * scale_y;
                    let glyph_w = base_w * scale_x;
                    let glyph_h = base_h * scale_y;
                    let pivot = match transform.origin {
                        None => [0.0, quad.glyph.top as f32 * logical_scale * scale_y],
                        Some((x, y)) => [x * scale_x, y * scale_y],
                    };
                    color_instances.push(TextInstance::with_transform(
                        [glyph_x, glyph_y],
                        [glyph_w, glyph_h],
                        quad.glyph.location.uv(),
                        [1.0, 1.0, 1.0, style.fill[3]],
                        [transform.skew, transform.rotation, 1.0, 1.0],
                        pivot,
                    ));
                    continue;
                }

                let Some(location) = self.sdf_atlas_glyph(sdf_atlas, sdf_generator, queue, glyph)
                else {
                    continue;
                };
                let (uv, metrics) = (location.uv(), location.metrics);
                let drawn_size = glyph_size * scale_mean;
                let screen_px_range = (drawn_size / sdf_size) * sdf_range * 2.0;

                // Position using plane_bounds (em units * glyph_size = pixels)
                let pb = &metrics.plane_bounds;
                let base_x = pen_x + pb.left * glyph_size;
                let base_y = baseline_y - pb.top * glyph_size;
                let base_w = pb.width() * glyph_size;
                let base_h = pb.height() * glyph_size;

                // Apply transform scale
                let glyph_x = position[0] + base_x * scale_x;
                let glyph_y = position[1] + base_y * scale_y;
                let glyph_w = base_w * scale_x;
                let glyph_h = base_h * scale_y;

                // The quad reaches past the glyph as far as its shadow or
                // outline draws, and two pixels more for their anti-aliasing.
                let shadow_pad_x = style.shadow_offset[0].abs() + style.shadow_blur + 2.0;
                let shadow_pad_y = style.shadow_offset[1].abs() + style.shadow_blur + 2.0;
                let pad_x = shadow_pad_x.max(style.outline_width + 2.0);
                let pad_y = shadow_pad_y.max(style.outline_width + 2.0);

                // Expanded quad position and size
                let expanded_x = glyph_x - pad_x;
                let expanded_y = glyph_y - pad_y;
                let expanded_w = glyph_w + pad_x * 2.0;
                let expanded_h = glyph_h + pad_y * 2.0;

                // Calculate expanded UV coordinates
                // UV per pixel for the original glyph
                let [u0, v0, u1, v1] = uv;
                let uv_per_px_x = (u1 - u0) / glyph_w;
                let uv_per_px_y = (v1 - v0) / glyph_h;

                let expanded_u0 = u0 - pad_x * uv_per_px_x;
                let expanded_v0 = v0 - pad_y * uv_per_px_y;
                let expanded_u1 = u1 + pad_x * uv_per_px_x;
                let expanded_v1 = v1 + pad_y * uv_per_px_y;

                // The pivot, from the padded quad's corner: by default the
                // glyph's left edge on the baseline, which lies the plane
                // bounds' top below the glyph's.
                let origin = match transform.origin {
                    None => [pad_x, pb.top * glyph_size * scale_y + pad_y],
                    Some((x, y)) => [x * scale_x + pad_x, y * scale_y + pad_y],
                };

                let mut instance = SdfTextInstance::with_transform(
                    [expanded_x, expanded_y],
                    [expanded_w, expanded_h],
                    [expanded_u0, expanded_v0, expanded_u1, expanded_v1],
                    screen_px_range,
                    [transform.skew, transform.rotation, 1.0, 1.0], // Scale applied above
                    origin,
                );
                // Set the original glyph UV bounds for sampling bounds checking
                instance.glyph_uv_bounds = uv;
                instance.style = glyph.metadata as u32;
                instances.push(instance);
            }
        }

        PreparedSdfText {
            sdf: in_paint_order(&instances, &style, SdfTextInstance::on_layer),
            color: color_instances,
        }
    }

    /// Rasterizes `glyph` into `color_atlas` at `drawn_px_per_em` (capped at
    /// `MAX_RASTER_PX_PER_EM`) if and only if it is a color glyph.
    fn try_color_glyph_at_size(
        &mut self,
        color_atlas: &mut ColorGlyphAtlas,
        queue: &wgpu::Queue,
        glyph: &cosmic_text::LayoutGlyph,
        drawn_px_per_em: f32,
    ) -> Option<SizedColorGlyph> {
        let raster_px = drawn_px_per_em.min(super::MAX_RASTER_PX_PER_EM);
        let stretch = if drawn_px_per_em > super::MAX_RASTER_PX_PER_EM {
            drawn_px_per_em / super::MAX_RASTER_PX_PER_EM
        } else {
            1.0
        };
        let (cache_key, _, _) = cosmic_text::CacheKey::new(
            glyph.font_id,
            glyph.glyph_id,
            raster_px,
            (0.0, 0.0),
            glyph.font_weight,
            glyph.cache_key_flags | cosmic_text::CacheKeyFlags::DISABLE_HINTING,
        );
        if let Some(atlas_glyph) = color_atlas.get(&cache_key) {
            self.degraded_glyphs += usize::from(stretch > 1.0);
            return Some(SizedColorGlyph {
                glyph: atlas_glyph,
                stretch,
            });
        }
        if !self.rasterizer.is_color_glyph(
            &mut self.font_system,
            glyph.font_id,
            glyph.font_weight,
            glyph.glyph_id,
        ) {
            return None;
        }
        if color_atlas.refuses(&cache_key) {
            self.skipped_glyphs += 1;
            return None;
        }
        let image = self
            .rasterizer
            .image(&mut self.font_system, GlyphKey::from(cache_key))?;
        let placement = image.placement;
        if image.content != cosmic_text::SwashContent::Color
            || placement.width == 0
            || placement.height == 0
        {
            return None;
        }
        self.glyphs_rasterized += 1;
        let pixels = match image.source {
            swash::scale::Source::ColorOutline(_) => srgb_premul_to_linear_premul_srgb(&image.data),
            _ => straight_srgb_to_linear_premul_srgb(&image.data),
        };
        match color_atlas.insert(queue, cache_key, placement, &pixels) {
            Ok(atlas_glyph) => {
                self.degraded_glyphs += usize::from(stretch > 1.0);
                Some(SizedColorGlyph {
                    glyph: atlas_glyph,
                    stretch,
                })
            }
            Err(_) => {
                self.skipped_glyphs += 1;
                None
            }
        }
    }

    /// The glyph `glyph` in `sdf_atlas`, its distance field generated and
    /// inserted when the atlas does not hold it.
    ///
    /// `None` for a glyph with no outline, such as a space, and for one the
    /// atlas has no room for, which counts toward the skipped glyphs. A glyph
    /// the atlas refused is not generated again while it has no room.
    fn sdf_atlas_glyph(
        &mut self,
        sdf_atlas: &mut SdfAtlas,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
        glyph: &cosmic_text::LayoutGlyph,
    ) -> Option<SdfGlyphLocation> {
        let key = SdfCacheKey::new(glyph.font_id, glyph.glyph_id);
        if let Some(location) = sdf_atlas.get(&key) {
            return Some(location);
        }
        if sdf_atlas.refuses(&key) {
            self.skipped_glyphs += 1;
            return None;
        }
        let font_data = self.get_font_data(glyph.font_id)?;
        let generated = sdf_generator.generate_glyph(&font_data, 0, glyph.glyph_id)?;
        self.glyphs_rasterized += 1;
        let metrics = SdfGlyphMetrics {
            width: generated.width,
            height: generated.height,
            sdf_size: sdf_generator.glyph_size() as f32,
            range: sdf_generator.range(),
            plane_bounds: generated.plane_bounds,
        };
        match sdf_atlas.insert(
            queue,
            key,
            generated.width,
            generated.height,
            &generated.data,
            metrics,
        ) {
            Ok(location) => Some(location),
            Err(_) => {
                self.skipped_glyphs += 1;
                None
            }
        }
    }

    /// Gets font data bytes for a font ID.
    ///
    /// This extracts the raw font file bytes from fontdb, which is needed
    /// for SDF generation via swash.
    fn get_font_data(&self, font_id: fontdb::ID) -> Option<Vec<u8>> {
        let db = self.font_system.db();

        // Get the face info to find the source
        let face = db.face(font_id)?;

        // Get the font source
        match &face.source {
            fontdb::Source::Binary(data) => Some(data.as_ref().as_ref().to_vec()),
            fontdb::Source::File(path) => std::fs::read(path).ok(),
            fontdb::Source::SharedFile(_path, data) => Some(data.as_ref().as_ref().to_vec()),
        }
    }
}

impl Default for TextRenderer {
    fn default() -> Self {
        Self::new()
    }
}

/// Where `glyph`'s pen sits on its baseline, from the buffer's corner,
/// multiplied by `scale`: its shaped place unrounded, since an SDF glyph is
/// drawn at any size and `LayoutGlyph::physical` rounds to whole pixels of
/// the layout's size, which the scale to the drawn size would magnify.
#[cfg(feature = "text-sdf")]
fn sdf_pen(
    glyph: &cosmic_text::LayoutGlyph,
    run: &cosmic_text::LayoutRun<'_>,
    scale: f32,
) -> [f32; 2] {
    [
        (glyph.x + glyph.font_size * glyph.x_offset) * scale,
        (run.line_y + glyph.y - glyph.font_size * glyph.y_offset) * scale,
    ]
}

/// Places a glyph of a shaped run on the physical pixel grid.
///
/// The run's origin (logical, already snapped by [`snap_origin`]), the
/// letter-spacing advance and the run's baseline are folded into the position
/// that cosmic-text quantises: it truncates y to a whole physical pixel and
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{AtlasStats, MAX_RASTER_PX_PER_EM};

    #[test]
    fn coverage_is_one_byte_per_pixel() {
        let image = |content, data: Vec<u8>| cosmic_text::SwashImage {
            content,
            data,
            ..Default::default()
        };
        assert_eq!(
            coverage(image(cosmic_text::SwashContent::Mask, vec![7, 200])),
            [7, 200]
        );
        assert_eq!(
            coverage(image(
                cosmic_text::SwashContent::Color,
                vec![1, 2, 3, 40, 5, 6, 7, 80]
            )),
            [40, 80]
        );
        assert_eq!(
            coverage(image(
                cosmic_text::SwashContent::SubpixelMask,
                vec![30, 60, 90, 255, 255, 255]
            )),
            [60, 255]
        );
    }

    #[test]
    fn text_instance_size() {
        // Eight attributes: position and size, then six vec4s.
        assert_eq!(std::mem::size_of::<TextInstance>(), 128);
    }

    #[test]
    fn text_instance_new_defaults() {
        let inst = TextInstance::new(
            [10.0, 20.0],
            [100.0, 50.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
        );
        assert_eq!(inst.position, [10.0, 20.0]);
        assert_eq!(inst.size, [100.0, 50.0]);
        assert_eq!(inst.uv, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(inst.color, [1.0, 1.0, 1.0, 1.0]);
        // Default transform: no skew, no rotation, scale 1:1
        assert_eq!(inst.transform, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(inst.origin, [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn text_instance_with_transform() {
        let inst = TextInstance::with_transform(
            [10.0, 20.0],
            [100.0, 50.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
            [-0.3, 0.5, 1.2, 1.0],
            [5.0, 10.0],
        );
        assert_eq!(inst.transform, [-0.3, 0.5, 1.2, 1.0]);
        assert_eq!(inst.origin, [5.0, 10.0, 0.0, 0.0]);
    }

    #[test]
    fn text_instance_builder_methods() {
        let inst = TextInstance::new(
            [0.0, 0.0],
            [10.0, 10.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
        )
        .skew(-0.25)
        .rotation(0.1)
        .scale(1.5, 2.0)
        .transform_origin(8.0, 16.0);

        assert_eq!(inst.transform[0], -0.25); // skew
        assert!((inst.transform[1] - 0.1).abs() < 0.001); // rotation
        assert_eq!(inst.transform[2], 1.5); // scale_x
        assert_eq!(inst.transform[3], 2.0); // scale_y
        assert_eq!(inst.origin[0], 8.0);
        assert_eq!(inst.origin[1], 16.0);
    }

    #[test]
    fn text_instance_scaled_preserves_transform() {
        let inst = TextInstance::new(
            [100.0, 200.0],
            [50.0, 25.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 0.0, 0.0, 1.0],
        )
        .skew(-0.3)
        .rotation(0.5)
        .transform_origin(10.0, 20.0);

        let scaled = inst.scaled(2.0);

        // Position and size should be scaled
        assert_eq!(scaled.position, [200.0, 400.0]);
        assert_eq!(scaled.size, [100.0, 50.0]);
        // UV and color preserved
        assert_eq!(scaled.uv, inst.uv);
        assert_eq!(scaled.color, inst.color);
        // Transform angles/factors preserved (not scaled)
        assert_eq!(scaled.transform, inst.transform);
        // Origin offset is scaled (it's a dimensional value)
        assert_eq!(scaled.origin[0], 20.0);
        assert_eq!(scaled.origin[1], 40.0);
    }

    // =========================================================================
    // Text Measurement Tests
    // =========================================================================

    #[test]
    fn measure_single_line_height_equals_line_height() {
        // Single-line text height should equal the line_height, not line_y + line_height.
        // This test catches the bug where line_y (baseline) was incorrectly added.
        let mut renderer = TextRenderer::new();
        let font_size = 14.0;
        let line_height = 16.8;

        let buffer = renderer.create_buffer("Hello", font_size, line_height);
        let (_, measured_height) = renderer.measure(&buffer);

        // Height should be approximately line_height (within floating point tolerance)
        // If this fails with a value ~11px higher, the bug has regressed
        assert!(
            (measured_height - line_height).abs() < 1.0,
            "Single-line text height {measured_height} should be close to line_height {line_height}, \
             not inflated by baseline offset"
        );
    }

    #[test]
    fn measure_height_not_inflated_by_baseline() {
        // The original bug added line_y (baseline position, ~11px for 14px font) to the height.
        // For 14px font with 16.8 line_height, this caused 27.8px instead of 16.8px.
        let mut renderer = TextRenderer::new();
        let font_size = 14.0;
        let line_height = 16.8;

        let buffer = renderer.create_buffer("Test", font_size, line_height);
        let (_, measured_height) = renderer.measure(&buffer);

        // Height must not exceed 2x the line_height (catches double-counting)
        assert!(
            measured_height < line_height * 1.5,
            "Height {measured_height} appears inflated - possibly adding baseline to line_height"
        );
    }

    #[test]
    fn measure_multiline_text_height() {
        let mut renderer = TextRenderer::new();
        let font_size = 14.0;
        let line_height = 20.0;

        // Create a buffer with wrapping to force multiple lines
        let buffer = renderer.create_buffer_with_width(
            "Line one\nLine two\nLine three",
            font_size,
            line_height,
            200.0,
        );
        let (_, measured_height) = renderer.measure(&buffer);

        // Three lines should be approximately 3 * line_height
        let expected_height = line_height * 3.0;
        assert!(
            (measured_height - expected_height).abs() < line_height,
            "Multi-line height {measured_height} should be close to {expected_height} (3 lines)"
        );
    }

    #[test]
    fn measure_width_reasonable() {
        let mut renderer = TextRenderer::new();
        let buffer = renderer.create_buffer("Hello World", 14.0, 16.8);
        let (width, _) = renderer.measure(&buffer);

        // Width should be positive and reasonable for 11 characters
        assert!(width > 0.0, "Width should be positive");
        assert!(width < 500.0, "Width should be reasonable for short text");
    }

    #[test]
    fn measure_empty_text() {
        let mut renderer = TextRenderer::new();
        let buffer = renderer.create_buffer("", 14.0, 16.8);
        let (width, height) = renderer.measure(&buffer);

        // Empty text should have zero width (no glyphs to render)
        assert!(
            width < 1.0,
            "Empty text width should be near zero, got {width}"
        );
        // Note: cosmic-text may still return line_height for empty text (one empty line)
        // The important thing is that height is not inflated beyond line_height
        assert!(
            height <= 16.8 + 1.0,
            "Empty text height {height} should not exceed line_height"
        );
    }

    // =========================================================================
    // TextRenderer Construction Tests
    // =========================================================================

    #[test]
    fn text_renderer_new() {
        let renderer = TextRenderer::new();
        assert!((renderer.scale_factor() - 1.0).abs() < 0.001);
    }

    #[test]
    fn text_renderer_default() {
        let renderer = TextRenderer::default();
        assert!((renderer.scale_factor() - 1.0).abs() < 0.001);
    }

    #[test]
    fn text_renderer_set_scale_factor() {
        let mut renderer = TextRenderer::new();
        renderer.set_scale_factor(2.0);
        assert!((renderer.scale_factor() - 2.0).abs() < 0.001);
    }

    #[test]
    fn text_renderer_scale_factor_clamped() {
        let mut renderer = TextRenderer::new();
        renderer.set_scale_factor(0.0);
        assert!(renderer.scale_factor() > 0.0);

        renderer.set_scale_factor(-1.0);
        assert!(renderer.scale_factor() > 0.0);
    }

    // =========================================================================
    // Buffer Creation Tests
    // =========================================================================

    #[test]
    fn text_renderer_create_buffer() {
        let mut renderer = TextRenderer::new();
        let buffer = renderer.create_buffer("Hello", 16.0, 20.0);
        // Buffer should have metrics set
        assert!((buffer.metrics().font_size - 16.0).abs() < 0.001);
        assert!((buffer.metrics().line_height - 20.0).abs() < 0.001);
    }

    #[test]
    fn text_renderer_create_buffer_with_scale() {
        let mut renderer = TextRenderer::new();
        renderer.set_scale_factor(2.0);
        let buffer = renderer.create_buffer("Hello", 16.0, 20.0);
        // Buffer metrics should be scaled internally for HiDPI
        assert!((buffer.metrics().font_size - 32.0).abs() < 0.001);
        assert!((buffer.metrics().line_height - 40.0).abs() < 0.001);
    }

    #[test]
    fn text_renderer_create_buffer_with_width() {
        let mut renderer = TextRenderer::new();
        let buffer = renderer.create_buffer_with_width("Hello World", 14.0, 16.8, 100.0);
        // Buffer should be created successfully
        assert!((buffer.metrics().font_size - 14.0).abs() < 0.001);
    }

    // =========================================================================
    // TextMeasurer Implementation Tests
    // =========================================================================

    #[test]
    fn text_renderer_implements_text_measurer() {
        let mut renderer = TextRenderer::new();
        let (width, height) = renderer.measure_text("Test", 14.0, 16.8, None, None, None);

        assert!(width > 0.0);
        assert!(height > 0.0);
    }

    #[test]
    fn text_renderer_measure_text_with_max_width() {
        let mut renderer = TextRenderer::new();
        let (width, _) = renderer.measure_text(
            "Long text that should wrap",
            14.0,
            16.8,
            Some(50.0),
            None,
            None,
        );

        // Width should be constrained to max_width
        assert!(
            width <= 60.0,
            "Width {width} should be constrained to ~max_width 50.0"
        );
    }

    // =========================================================================
    // Font System Access Tests
    // =========================================================================

    #[test]
    fn text_renderer_font_system_access() {
        let renderer = TextRenderer::new();
        let _font_system = renderer.font_system();
        // Should not panic - we can access the font system
    }

    #[test]
    fn text_renderer_font_system_mut_access() {
        let mut renderer = TextRenderer::new();
        let _font_system = renderer.font_system_mut();
        // Should not panic - we can get mutable access
    }

    // =========================================================================
    // TextTransform Tests
    // =========================================================================

    #[test]
    fn text_transform_default() {
        let transform = TextTransform::default();
        assert_eq!(transform.skew, 0.0);
        assert_eq!(transform.rotation, 0.0);
        assert_eq!(transform.scale, (1.0, 1.0));
        assert_eq!(transform.origin, None);
    }

    #[test]
    fn text_transform_italic() {
        let transform = TextTransform::italic(-0.3);
        assert!(transform.skew < 0.0);
        assert_eq!(transform.rotation, 0.0);
    }

    #[test]
    fn text_transform_rotated() {
        let transform = TextTransform::rotated(0.5);
        assert_eq!(transform.skew, 0.0);
        assert!((transform.rotation - 0.5).abs() < 0.001);
    }

    #[test]
    fn text_transform_scaled() {
        let transform = TextTransform::scaled(2.0, 1.5);
        assert_eq!(transform.scale, (2.0, 1.5));
    }

    #[test]
    fn text_transform_builder_chain() {
        let transform = TextTransform::default()
            .with_skew(-0.25)
            .with_rotation(0.1)
            .with_scale(1.5, 1.2)
            .with_origin(10.0, 20.0);

        assert!((transform.skew + 0.25).abs() < 0.001);
        assert!((transform.rotation - 0.1).abs() < 0.001);
        assert_eq!(transform.scale, (1.5, 1.2));
        assert_eq!(transform.origin, Some((10.0, 20.0)));
    }

    // =========================================================================
    // TextStyle Tests
    // =========================================================================

    #[test]
    fn text_style_default() {
        let style = TextStyle::default();
        // Default fill should be white
        assert_eq!(style.fill, [1.0, 1.0, 1.0, 1.0]);
        // No outline by default
        assert_eq!(style.outline_width, 0.0);
        // No shadow by default
        assert_eq!(style.shadow_color[3], 0.0); // Alpha 0
    }

    #[test]
    fn text_style_new() {
        let style = TextStyle::new();
        assert_eq!(style.fill, [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn text_style_fill() {
        let style = TextStyle::new().fill([1.0, 0.0, 0.0, 1.0]);
        assert_eq!(style.fill, [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn text_style_outline() {
        let style = TextStyle::new().outline([0.0, 0.0, 0.0, 1.0], 2.0);
        assert_eq!(style.outline_color, [0.0, 0.0, 0.0, 1.0]);
        assert!((style.outline_width - 2.0).abs() < 0.001);
    }

    #[test]
    fn text_style_shadow() {
        let style = TextStyle::new().shadow([0.0, 0.0, 0.0, 0.5], [3.0, 3.0]);
        assert_eq!(style.shadow_color, [0.0, 0.0, 0.0, 0.5]);
        assert_eq!(style.shadow_offset, [3.0, 3.0]);
    }

    #[test]
    fn text_style_shadow_blur() {
        let style = TextStyle::new().shadow_blur([0.0, 0.0, 0.0, 0.5], [2.0, 2.0], 5.0);
        assert!((style.shadow_blur - 5.0).abs() < 0.001);
        assert_eq!(style.shadow_offset, [2.0, 2.0]);
    }

    #[test]
    fn text_style_italic() {
        let style = TextStyle::new().italic(-0.3);
        assert!(style.transform.skew < 0.0);
    }

    #[test]
    fn text_style_transform() {
        let transform = TextTransform::rotated(0.5);
        let style = TextStyle::new().transform(transform);
        assert!((style.transform.rotation - 0.5).abs() < 0.001);
    }

    #[test]
    fn text_style_builder_chain() {
        let style = TextStyle::new()
            .fill([1.0, 0.5, 0.0, 1.0])
            .outline([0.0, 0.0, 0.0, 1.0], 1.5)
            .shadow_blur([0.0, 0.0, 0.0, 0.4], [2.0, 2.0], 3.0)
            .italic(-0.2);

        assert_eq!(style.fill, [1.0, 0.5, 0.0, 1.0]);
        assert!((style.outline_width - 1.5).abs() < 0.001);
        assert_eq!(style.shadow_offset, [2.0, 2.0]);
        assert!((style.shadow_blur - 3.0).abs() < 0.001);
        assert!(style.transform.skew < 0.0);
    }

    // =========================================================================
    // HiDPI Scaling Tests
    // =========================================================================

    #[test]
    fn text_renderer_measure_consistent_with_hidpi() {
        let mut renderer_1x = TextRenderer::new();
        renderer_1x.set_scale_factor(1.0);

        let mut renderer_2x = TextRenderer::new();
        renderer_2x.set_scale_factor(2.0);

        // Measure the same text at both scale factors
        let buffer_1x = renderer_1x.create_buffer("Hello", 16.0, 20.0);
        let buffer_2x = renderer_2x.create_buffer("Hello", 16.0, 20.0);

        let (w1, h1) = renderer_1x.measure(&buffer_1x);
        let (w2, h2) = renderer_2x.measure(&buffer_2x);

        // Both should return approximately the same logical size
        // (within tolerance for font hinting differences)
        assert!(
            (w1 - w2).abs() < 5.0,
            "Logical widths should be similar: 1x={w1}, 2x={w2}"
        );
        assert!(
            (h1 - h2).abs() < 5.0,
            "Logical heights should be similar: 1x={h1}, 2x={h2}"
        );
    }

    // =========================================================================
    // Buffer Cache Tests
    // =========================================================================

    #[test]
    fn buffer_cache_hits_on_identical_calls() {
        let mut renderer = TextRenderer::new();

        // First call - cache miss
        let _ = renderer.create_buffer("Hello", 16.0, 20.0);
        let stats1 = renderer.buffer_cache_stats();
        assert_eq!(stats1.misses, 1);
        assert_eq!(stats1.hits, 0);

        // Second call - should be cache hit
        let _ = renderer.create_buffer("Hello", 16.0, 20.0);
        let stats2 = renderer.buffer_cache_stats();
        assert_eq!(stats2.misses, 1);
        assert_eq!(stats2.hits, 1);
    }

    #[test]
    fn buffer_cache_misses_on_different_text() {
        let mut renderer = TextRenderer::new();

        let _ = renderer.create_buffer("Hello", 16.0, 20.0);
        let _ = renderer.create_buffer("World", 16.0, 20.0);

        let stats = renderer.buffer_cache_stats();
        assert_eq!(stats.misses, 2);
        assert_eq!(stats.hits, 0);
        assert_eq!(stats.entries, 2);
    }

    #[test]
    fn buffer_cache_misses_on_different_font_size() {
        let mut renderer = TextRenderer::new();

        let _ = renderer.create_buffer("Hello", 16.0, 20.0);
        let _ = renderer.create_buffer("Hello", 18.0, 20.0);

        let stats = renderer.buffer_cache_stats();
        assert_eq!(stats.misses, 2);
        assert_eq!(stats.entries, 2);
    }

    #[test]
    fn buffer_cache_cleared_on_scale_change() {
        let mut renderer = TextRenderer::new();

        let _ = renderer.create_buffer("Hello", 16.0, 20.0);
        assert_eq!(renderer.buffer_cache_stats().entries, 1);

        renderer.set_scale_factor(2.0);
        assert_eq!(renderer.buffer_cache_stats().entries, 0);
    }

    #[test]
    fn buffer_cache_relays_out_one_entry_per_run_across_widths() {
        let mut renderer = TextRenderer::new();

        let _ = renderer.create_buffer_with_width("Hello World", 16.0, 20.0, 100.0);
        let _ = renderer.create_buffer_with_width("Hello World", 16.0, 20.0, 200.0);
        let _ = renderer.create_buffer_with_width("Hello World", 16.0, 20.0, 100.0);
        let _ = renderer.create_buffer("Hello World", 16.0, 20.0);

        let stats = renderer.buffer_cache_stats();
        assert_eq!(stats.entries, 1, "width is not part of the run's identity");
        assert_eq!(stats.misses, 1, "shaped once");
        assert_eq!(stats.hits, 3);
        assert_eq!(
            stats.relayouts, 3,
            "200, back to 100, then unbounded each re-lay the same shaping out"
        );
    }

    /// The cached path must produce the layout a fresh buffer at that width
    /// would: same measured size, same lines, same glyph placement.
    #[test]
    fn relayout_from_cached_shaping_matches_a_fresh_buffer() {
        let text =
            "The quick brown fox jumps over the lazy dog, then naps in the warm afternoon sun.";
        let widths = [
            None,
            Some(0.0),
            Some(40.0),
            Some(120.0),
            Some(300.0),
            Some(120.0),
            None,
        ];
        let mut cached = TextRenderer::new();
        for w in widths {
            let via_cache = match w {
                Some(w) => cached.create_buffer_with_width(text, 14.0, 18.0, w),
                None => cached.create_buffer(text, 14.0, 18.0),
            };
            let mut fresh_renderer = TextRenderer::new();
            let fresh = match w {
                Some(w) => fresh_renderer.create_buffer_with_width(text, 14.0, 18.0, w),
                None => fresh_renderer.create_buffer(text, 14.0, 18.0),
            };
            assert_eq!(
                cached.measure(&via_cache),
                fresh_renderer.measure(&fresh),
                "measurement at {w:?}"
            );
            let runs = |b: &Buffer| {
                b.layout_runs()
                    .map(|r| {
                        (
                            r.line_i,
                            r.line_top.to_bits(),
                            r.line_w.to_bits(),
                            r.glyphs.len(),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(runs(&via_cache), runs(&fresh), "line layout at {w:?}");
        }
        assert_eq!(
            cached.buffer_cache_stats().misses,
            1,
            "one shape across every width"
        );
    }

    /// A capped wrap shows its permitted lines and ends the last with an
    /// ellipsis rather than dropping the rest silently.
    #[test]
    fn max_lines_wraps_then_ellipsizes_the_last_line() {
        let mut renderer = TextRenderer::new();
        let text = "one two three four five six seven eight nine ten eleven twelve";
        let capped = renderer.create_buffer_ellipsized(
            text,
            16.0,
            20.0,
            120.0,
            None,
            None,
            None,
            crate::api::TextOverflow::Wrap { max_lines: Some(2) },
            None,
        );
        let runs: Vec<Vec<(usize, usize)>> = capped
            .layout_runs()
            .map(|run| run.glyphs.iter().map(|g| (g.start, g.end)).collect())
            .collect();
        assert_eq!(runs.len(), 2, "{runs:?}");
        // cosmic-text's ellipsis is a synthetic glyph with no source bytes,
        // and the elided tail never reaches the end of the text.
        let last = runs[1].last().copied().expect("the last line has glyphs");
        assert_eq!(last.0, last.1, "ends with an ellipsis glyph: {runs:?}");
        assert!(last.1 < text.len(), "the tail is elided: {runs:?}");

        let free = renderer.create_buffer_with_width(text, 16.0, 20.0, 120.0);
        assert!(
            free.layout_runs().count() > 2,
            "the uncapped run wraps further"
        );
    }

    #[test]
    fn ellipsize_modes_do_not_share_an_entry() {
        let mut renderer = TextRenderer::new();
        let _ = renderer.create_buffer_with_width("Hello World, hello again", 16.0, 20.0, 60.0);
        let _ = renderer.create_buffer_ellipsized(
            "Hello World, hello again",
            16.0,
            20.0,
            60.0,
            None,
            None,
            None,
            crate::api::TextOverflow::Ellipsis,
            None,
        );
        assert_eq!(renderer.buffer_cache_stats().entries, 2);
    }

    #[test]
    fn measure_memo_answers_repeated_widths_without_relayout() {
        let mut renderer = TextRenderer::new();
        let text = "wrap me across a few lines please";
        let at_100 = renderer.measure_text(text, 16.0, 20.0, Some(100.0), None, None);
        let at_200 = renderer.measure_text(text, 16.0, 20.0, Some(100.0 * 2.0), None, None);
        assert_eq!(
            at_100,
            renderer.measure_text(text, 16.0, 20.0, Some(100.0), None, None)
        );
        assert_eq!(
            at_200,
            renderer.measure_text(text, 16.0, 20.0, Some(200.0), None, None)
        );
        assert_ne!(at_100, at_200);

        let stats = renderer.buffer_cache_stats();
        assert_eq!(stats.misses, 1);
        assert_eq!(stats.hits, 3);
        assert_eq!(stats.relayouts, 1, "only the first query at 200 laid out");
        assert_eq!(stats.entries, 1);
    }

    #[test]
    fn measure_memo_evicts_oldest_width_first() {
        let mut renderer = TextRenderer::new();
        let text = "wrap me across a few lines please";
        for w in [100.0, 110.0, 120.0, 130.0, 140.0] {
            let _ = renderer.measure_text(text, 16.0, 20.0, Some(w), None, None);
        }
        let before = renderer.buffer_cache_stats().relayouts;
        // 100 was the first of five widths through a four-slot memo: gone.
        let _ = renderer.measure_text(text, 16.0, 20.0, Some(100.0), None, None);
        assert_eq!(renderer.buffer_cache_stats().relayouts, before + 1);
        // 140 is the newest: still memoized.
        let _ = renderer.measure_text(text, 16.0, 20.0, Some(140.0), None, None);
        assert_eq!(renderer.buffer_cache_stats().relayouts, before + 1);
    }

    #[test]
    fn buffer_cache_clear() {
        let mut renderer = TextRenderer::new();

        let _ = renderer.create_buffer("One", 16.0, 20.0);
        let _ = renderer.create_buffer("Two", 16.0, 20.0);
        assert_eq!(renderer.buffer_cache_stats().entries, 2);

        renderer.clear_buffer_cache();
        assert_eq!(renderer.buffer_cache_stats().entries, 0);
    }

    fn gpu() -> crate::backend::headless::HeadlessContext {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        pollster::block_on(HeadlessContext::new(HeadlessConfig::new(16, 16).software()))
            .expect("software GPU for glyph atlas tests")
    }

    #[test]
    fn a_glyphs_key_carries_the_dilation_of_its_ink_and_size() {
        let mut renderer = TextRenderer::new();
        let buffer = renderer.create_buffer("I", 16.0, 20.0);
        let run = buffer.layout_runs().next().expect("one line");
        let glyph = place_on_grid(
            &run.glyphs[0],
            &run,
            [0.0; 2],
            0.0,
            1.0,
            GlyphHinting::Hinted,
        );
        let (white, black) = ([1.0, 1.0, 1.0, 1.0], [0.0, 0.0, 0.0, 1.0]);
        let glyph = glyph.raster;
        assert_eq!(renderer.glyph_key(glyph, white), GlyphKey::from(glyph));

        renderer.set_glyph_dilation(GlyphDilation::ByInkAndSize);
        let distance = |ink| renderer.glyph_key(glyph, ink).dilation();
        assert_eq!(
            distance(white),
            GlyphDilation::ByInkAndSize.px(16.0, [1.0; 3])
        );
        assert_eq!(
            distance(black),
            GlyphDilation::ByInkAndSize.px(16.0, [0.0; 3])
        );
        assert!(distance(white) > distance(black) && distance(black) > 0.0);
        assert_eq!(
            distance([1.0, 1.0, 1.0, 0.25]),
            distance(white),
            "an ink's alpha moves nothing"
        );
    }

    /// Letter spacing moves each glyph by its index in the line, the space
    /// between words counted as layout counts it, so spaced text fills the
    /// box layout measured for it. Two whole pixels of spacing keep every
    /// glyph in its subpixel bin, so its quad moves by exactly that much.
    #[test]
    fn letter_spacing_counts_the_spaces_between_words() {
        let ctx = gpu();
        let mut atlas = GlyphAtlas::new(ctx.device(), 256, 1024);
        let mut renderer = TextRenderer::new();
        let buffer = renderer.create_buffer("Sharp ness", 28.0, 33.6);
        let position = [24.25, 40.5];
        // The space at 5 draws nothing but is counted.
        let indices = [0, 1, 2, 3, 4, 6, 7, 8, 9];

        let mut plain = Vec::new();
        let mut styled = Vec::new();
        for spacing in [0.0, 2.0] {
            let glyphs = renderer.prepare_buffer_spaced(
                &buffer,
                &mut atlas,
                ctx.queue(),
                position,
                [1.0; 4],
                spacing,
            );
            plain.push(glyphs.iter().map(|g| g.position).collect::<Vec<_>>());
            let style = TextStyle::new()
                .outline([0.0, 0.0, 0.0, 1.0], 1.0)
                .letter_spacing(spacing);
            let layers =
                renderer.prepare_buffer_styled(&buffer, &mut atlas, ctx.queue(), position, style);
            // The rings come first, a glyph each, then the fills.
            styled.push(layers[9..].iter().map(|g| g.position).collect::<Vec<_>>());
        }

        for (lane, runs) in [("plain", plain), ("styled", styled)] {
            let (unspaced, spaced) = (&runs[0], &runs[1]);
            assert_eq!(
                (unspaced.len(), spaced.len()),
                (9, 9),
                "{lane}: nine letters draw, the space between them does not"
            );
            for ((before, after), index) in unspaced.iter().zip(spaced).zip(indices) {
                assert!(
                    (after[0] - before[0] - index as f32 * 2.0).abs() < 1e-3
                        && after[1] == before[1],
                    "{lane}: glyph {index} of the line moves {index} × 2 px right: from \
                     {before:?} to {after:?}"
                );
            }
        }
    }

    /// By default every arm that skews pivots each glyph on the baseline: its
    /// pivot, measured from its quad's corner, lands on the run's baseline
    /// (stretched with the run), whatever the glyph's height, so italic leans
    /// the run about the line it sits on.
    #[test]
    fn a_skew_pivots_every_glyph_on_the_baseline() {
        let ctx = gpu();
        let mut atlas = GlyphAtlas::new(ctx.device(), 256, 1024);
        let mut renderer = TextRenderer::new();
        let buffer = renderer.create_buffer("Iag Tyx", 24.0, 30.0);
        let position = [10.25, 10.5];
        let scale_y = 1.5;
        let transform = TextTransform::italic(-0.25).with_scale(1.0, scale_y);
        let run = buffer.layout_runs().next().expect("one line");

        let origin = snap_origin(position, 1.0).position;
        let baseline =
            place_on_grid(&run.glyphs[0], &run, origin, 0.0, 1.0, GlyphHinting::Hinted).pen[1];
        let raster_baseline = origin[1] + (baseline - origin[1]) * scale_y;
        let plain = renderer.prepare_buffer_with_transform(
            &buffer,
            &mut atlas,
            ctx.queue(),
            position,
            [1.0; 4],
            transform,
        );
        let style = TextStyle::new()
            .outline([0.0, 0.0, 0.0, 1.0], 2.0)
            .transform(transform);
        let styled =
            renderer.prepare_buffer_styled(&buffer, &mut atlas, ctx.queue(), position, style);
        let pivots = plain
            .iter()
            .map(|glyph| glyph.position[1] + glyph.origin[1])
            .chain(
                styled
                    .iter()
                    .map(|glyph| glyph.position[1] + glyph.origin[1]),
            );
        for pivot in pivots {
            assert!(
                (pivot - raster_baseline).abs() < 1e-3,
                "a raster glyph pivots at y {pivot}, off the baseline at {raster_baseline}"
            );
        }
        assert!(plain.len() >= 6, "{} glyphs drew", plain.len());
        // An outlined run draws a ring and a fill for each glyph.
        assert_eq!(styled.len(), 2 * plain.len());

        #[cfg(feature = "text-sdf")]
        {
            let mut sdf_atlas = SdfAtlas::new(ctx.device(), 512, 1024);
            let generator = SdfGenerator::new();
            let target_size = 48.0;
            let sdf = renderer.prepare_buffer_sdf_styled(
                &buffer,
                &mut sdf_atlas,
                &generator,
                ctx.queue(),
                position,
                style,
                target_size,
            );
            let sdf_baseline = position[1] + run.line_y * target_size / 24.0 * scale_y;
            assert!(sdf.len() >= 6, "{} SDF glyphs drew", sdf.len());
            for glyph in &sdf {
                let pivot = glyph.position[1] + glyph.origin[1];
                assert!(
                    (pivot - sdf_baseline).abs() < 1e-3,
                    "an SDF glyph pivots at y {pivot}, off the baseline at {sdf_baseline}"
                );
            }
        }
    }

    /// A glyph drawn from the atlas sits where its raster put it the first
    /// time, on every path that rasterizes.
    #[test]
    fn a_glyph_the_atlas_holds_draws_where_its_raster_did() {
        let ctx = gpu();
        let mut atlas = GlyphAtlas::new(ctx.device(), 256, 1024);
        let mut renderer = TextRenderer::new();
        let buffer = renderer.create_buffer("Bearings: gjpqy ÅÉ", 16.0, 20.0);
        let position = [10.25, 10.0];
        let style = TextStyle::new().outline([0.0, 0.0, 0.0, 1.0], 1.0);
        let transform = TextTransform::italic(-0.3);
        let prepare = |renderer: &mut TextRenderer, atlas: &mut GlyphAtlas| {
            let plain = renderer.prepare_buffer(&buffer, atlas, ctx.queue(), position, [1.0; 4]);
            let skewed = renderer.prepare_buffer_with_transform(
                &buffer,
                atlas,
                ctx.queue(),
                position,
                [1.0; 4],
                transform,
            );
            let styled =
                renderer.prepare_buffer_styled(&buffer, atlas, ctx.queue(), position, style);
            let mut bytes = bytemuck::cast_slice::<_, u8>(&plain).to_vec();
            bytes.extend_from_slice(bytemuck::cast_slice(&skewed));
            bytes.extend_from_slice(bytemuck::cast_slice(&styled));
            bytes
        };
        let rasterized = prepare(&mut renderer, &mut atlas);
        let glyphs = atlas.glyph_count();
        let from_atlas = prepare(&mut renderer, &mut atlas);
        assert_eq!(atlas.glyph_count(), glyphs);
        assert!(rasterized == from_atlas, "a held glyph moved");

        // Each plain glyph's corner is its pen position plus its own raster's
        // placement, read from a rasterization the atlas never saw.
        let plain = renderer.prepare_buffer(&buffer, &mut atlas, ctx.queue(), position, [1.0; 4]);
        let origin = snap_origin(position, 1.0).position;
        let mut rasterizer = cosmic_text::SwashCache::new();
        let expected: Vec<[f32; 2]> = buffer
            .layout_runs()
            .flat_map(|run| {
                run.glyphs
                    .iter()
                    .map(|glyph| place_on_grid(glyph, &run, origin, 0.0, 1.0, GlyphHinting::Hinted))
                    .collect::<Vec<_>>()
            })
            .filter_map(|placed| {
                let image =
                    rasterizer.get_image_uncached(&mut renderer.font_system, placed.raster)?;
                let placement = image.placement;
                (placement.width > 0 && placement.height > 0).then(|| {
                    [
                        placed.pen[0] + placement.left as f32,
                        placed.pen[1] - placement.top as f32,
                    ]
                })
            })
            .collect();
        let corners: Vec<[f32; 2]> = plain.iter().map(|glyph| glyph.position).collect();
        assert_eq!(corners, expected);
    }

    /// Twenty glyphs, each with texels.
    const CAPITALS: &str = "ABCDEFGHKMNOPQRSTUVW";

    /// What one frame of a run cost and drew.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct FrameOfGlyphs {
        drawn: usize,
        skipped: usize,
        rasterized: u64,
        /// Glyphs the atlas took in.
        placed: u64,
    }

    /// The glyphs `renderer` has rasterized, and the glyphs an atlas with
    /// `stats` has taken in: each of those is still held or counted evicted.
    fn glyph_counts(renderer: &TextRenderer, stats: AtlasStats) -> (u64, u64) {
        (
            renderer.glyphs_rasterized(),
            stats.glyph_count as u64 + stats.glyphs_evicted_total,
        )
    }

    impl FrameOfGlyphs {
        /// Ends the frame of `renderer` that drew `drawn` glyphs and began at
        /// the counts `before`.
        fn ending(
            renderer: &mut TextRenderer,
            stats: AtlasStats,
            before: (u64, u64),
            drawn: usize,
        ) -> Self {
            let after = glyph_counts(renderer, stats);
            renderer.end_frame();
            Self {
                drawn,
                skipped: renderer.take_skipped_glyphs(),
                rasterized: after.0 - before.0,
                placed: after.1 - before.1,
            }
        }

        /// The frame after this one, when nothing about the text changed: the
        /// same glyphs drawn and missing, and nothing rasterized or placed.
        fn repeated(self) -> Self {
            Self {
                rasterized: 0,
                placed: 0,
                ..self
            }
        }
    }

    /// A frame whose glyphs fill the atlas pays for each glyph it cannot
    /// place once: not again for the second run that draws it, and not again
    /// in the frames after, which still count every place it is missing from.
    #[test]
    fn a_glyph_the_atlas_has_no_room_for_is_rasterized_once() {
        let ctx = gpu();
        let mut atlas = GlyphAtlas::new(ctx.device(), 256, 256);
        let mut renderer = TextRenderer::new();
        let buffer = renderer.create_buffer(CAPITALS, 100.0, 120.0);
        let mut frames = Vec::new();
        for _ in 0..4 {
            let before = glyph_counts(&renderer, atlas.stats());
            let mut drawn = 0;
            for _run in 0..2 {
                drawn += renderer
                    .prepare_buffer(&buffer, &mut atlas, ctx.queue(), [0.0; 2], [1.0; 4])
                    .len();
            }
            frames.push(FrameOfGlyphs::ending(
                &mut renderer,
                atlas.stats(),
                before,
                drawn,
            ));
            atlas.end_frame();
        }

        let first = frames[0];
        assert!(first.drawn > 0 && first.skipped > 0, "{first:?}");
        assert_eq!(first.drawn + first.skipped, 40, "{first:?}");
        assert_eq!(first.rasterized, 20, "each glyph once: {first:?}");
        assert_eq!(frames[1..], [first.repeated(); 3]);
    }

    /// A glyph larger than the whole atlas can never be placed, in any frame.
    #[test]
    fn a_glyph_larger_than_the_atlas_is_rasterized_once() {
        let ctx = gpu();
        let mut atlas = GlyphAtlas::new(ctx.device(), 256, 256);
        let mut renderer = TextRenderer::new();
        let buffer = renderer.create_buffer("Ag", 400.0, 480.0);
        let mut frames = Vec::new();
        for _ in 0..3 {
            let before = glyph_counts(&renderer, atlas.stats());
            let drawn = renderer
                .prepare_buffer(&buffer, &mut atlas, ctx.queue(), [0.0; 2], [1.0; 4])
                .len();
            frames.push(FrameOfGlyphs::ending(
                &mut renderer,
                atlas.stats(),
                before,
                drawn,
            ));
            atlas.end_frame();
        }
        let first = FrameOfGlyphs {
            drawn: 0,
            skipped: 2,
            rasterized: 2,
            placed: 0,
        };
        assert_eq!(frames, [first, first.repeated(), first.repeated()]);
    }

    /// A refusal is about one frame's glyphs: the frame that leaves room for
    /// the glyph draws it.
    #[test]
    fn a_refused_glyph_draws_in_the_frame_that_has_room_for_it() {
        let ctx = gpu();
        let mut atlas = GlyphAtlas::new(ctx.device(), 256, 256);
        let mut renderer = TextRenderer::new();
        let crowd = renderer.create_buffer("ABCDEFGHKMNOPQRSTUV", 100.0, 120.0);
        let alone = renderer.create_buffer("W", 100.0, 120.0);
        let prepare = |renderer: &mut TextRenderer, atlas: &mut GlyphAtlas, buffer| {
            let drawn = renderer
                .prepare_buffer(buffer, atlas, ctx.queue(), [0.0; 2], [1.0; 4])
                .len();
            (drawn, renderer.take_skipped_glyphs())
        };

        prepare(&mut renderer, &mut atlas, &crowd);
        assert_eq!(
            prepare(&mut renderer, &mut atlas, &alone),
            (0, 1),
            "the crowd must fill the atlas for the test to mean anything"
        );
        let rasterized = renderer.glyphs_rasterized();
        atlas.end_frame();

        assert_eq!(prepare(&mut renderer, &mut atlas, &alone), (1, 0));
        assert_eq!(renderer.glyphs_rasterized(), rasterized + 1);
    }

    /// A glyph past the largest raster is drawn where a raster of its own
    /// size would put it, from the raster at the limit: each edge of its quad
    /// is within one texel of that raster, as many pixels as it is stretched,
    /// of the edge its own raster has. Every raster path draws it so and
    /// counts it.
    #[test]
    fn a_glyph_past_the_largest_raster_is_drawn_at_its_own_size_from_that_raster() {
        let ctx = gpu();
        let mut atlas = GlyphAtlas::with_default_size(ctx.device());
        let mut renderer = TextRenderer::new();
        let stretch = 2.0;
        let size = MAX_RASTER_PX_PER_EM * stretch;
        let buffer = renderer.create_buffer("Ag", size, size);
        let position = [10.25, 10.0];
        let origin = snap_origin(position, 1.0).position;

        let plain = renderer.prepare_buffer(&buffer, &mut atlas, ctx.queue(), position, [1.0; 4]);
        assert_eq!(renderer.take_skipped_glyphs(), 0);
        assert_eq!(renderer.take_degraded_glyphs(), 2);
        assert_eq!(renderer.glyphs_rasterized(), 2);

        let mut rasterizer = cosmic_text::SwashCache::new();
        let own: Vec<[f32; 4]> = buffer
            .layout_runs()
            .flat_map(|run| {
                run.glyphs
                    .iter()
                    .map(|glyph| glyph.physical((origin[0], origin[1] + run.line_y), 1.0))
                    .collect::<Vec<_>>()
            })
            .map(|physical| {
                let image = rasterizer
                    .get_image_uncached(&mut renderer.font_system, physical.cache_key)
                    .expect("Inter draws both letters");
                let placement = image.placement;
                [
                    (physical.x + placement.left) as f32,
                    (physical.y - placement.top) as f32,
                    placement.width as f32,
                    placement.height as f32,
                ]
            })
            .collect();
        assert_eq!(plain.len(), own.len());
        for (glyph, own) in plain.iter().zip(&own) {
            let [u0, v0, u1, v1] = glyph.uv;
            assert_eq!(glyph.size, [(u1 - u0) * stretch, (v1 - v0) * stretch]);
            let edges = |[x, y, width, height]: [f32; 4]| [x, y, x + width, y + height];
            let [x, y] = glyph.position;
            let [width, height] = glyph.size;
            for (drawn, own) in edges([x, y, width, height]).into_iter().zip(edges(*own)) {
                assert!(
                    (drawn - own).abs() <= stretch + 0.25,
                    "an edge at {drawn}, its own raster's at {own}"
                );
            }
        }

        // The other raster paths draw the same quads from the same texels.
        let unmoved = renderer.prepare_buffer_with_transform(
            &buffer,
            &mut atlas,
            ctx.queue(),
            position,
            [1.0; 4],
            TextTransform::default(),
        );
        let styled = renderer.prepare_buffer_styled(
            &buffer,
            &mut atlas,
            ctx.queue(),
            position,
            TextStyle::new(),
        );
        let quads = |glyphs: &[TextInstance]| -> Vec<([f32; 2], [f32; 2], [f32; 4])> {
            glyphs
                .iter()
                .map(|glyph| (glyph.position, glyph.size, glyph.uv))
                .collect()
        };
        assert_eq!(quads(&unmoved), quads(&plain));
        let styled: Vec<_> = styled
            .iter()
            .map(|glyph| (glyph.position, glyph.size, glyph.glyph_uv_bounds))
            .collect();
        assert_eq!(styled, quads(&plain));
        assert_eq!(renderer.take_degraded_glyphs(), 4);
        assert_eq!(renderer.glyphs_rasterized(), 2, "one raster serves all");
    }

    /// The limit is in device pixels. On a screen of scale 2, text of 256 px
    /// is at it and drawn texel for pixel; text of 512 px is stretched by
    /// two, which its quad, in logical pixels, shows as a size equal to its
    /// texels.
    #[test]
    fn the_largest_raster_is_measured_in_device_pixels() {
        let ctx = gpu();
        let mut atlas = GlyphAtlas::with_default_size(ctx.device());
        let mut renderer = TextRenderer::new();
        renderer.set_scale_factor(2.0);
        let mut letter_at = |size: f32| {
            let buffer = renderer.create_buffer("A", size, size);
            let glyphs =
                renderer.prepare_buffer(&buffer, &mut atlas, ctx.queue(), [0.0; 2], [1.0; 4]);
            (glyphs[0], renderer.take_degraded_glyphs())
        };
        let texels = |glyph: &TextInstance| [glyph.uv[2] - glyph.uv[0], glyph.uv[3] - glyph.uv[1]];

        let (at_the_limit, stretched) = letter_at(MAX_RASTER_PX_PER_EM / 2.0);
        assert_eq!(stretched, 0);
        assert_eq!(
            at_the_limit.size,
            texels(&at_the_limit).map(|side| side / 2.0)
        );

        let (past_it, stretched) = letter_at(MAX_RASTER_PX_PER_EM);
        assert_eq!(stretched, 1);
        assert_eq!(past_it.size, texels(&past_it));
    }

    /// The printable ASCII characters, a weight of which is what the largest
    /// raster is sized to keep in the atlas together.
    fn printable_ascii() -> String {
        ('!'..='~').collect()
    }

    /// One frame of `text` at `size`: glyphs drawn, glyphs left out, glyphs
    /// drawn stretched.
    fn frame_at(
        renderer: &mut TextRenderer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        text: &str,
        size: f32,
    ) -> (usize, usize, usize) {
        let buffer = renderer.create_buffer(text, size, size);
        let drawn = renderer
            .prepare_buffer(&buffer, atlas, queue, [0.0; 2], [1.0; 4])
            .len();
        renderer.end_frame();
        atlas.end_frame();
        (
            drawn,
            renderer.take_skipped_glyphs(),
            renderer.take_degraded_glyphs(),
        )
    }

    /// What the largest raster is derived from: at it, a weight of printable
    /// ASCII fits an atlas in one frame. Past it the same glyphs draw at any
    /// size, every size from the one set of rasters.
    #[test]
    fn a_weight_of_ascii_fits_the_atlas_at_the_largest_raster_and_draws_at_any_size_past_it() {
        let ctx = gpu();
        let mut renderer = TextRenderer::new();
        let ascii = printable_ascii();

        let mut atlas = GlyphAtlas::with_default_size(ctx.device());
        let (drawn, skipped, stretched) = frame_at(
            &mut renderer,
            &mut atlas,
            ctx.queue(),
            &ascii,
            MAX_RASTER_PX_PER_EM,
        );
        assert!(drawn >= 90, "{drawn} of the set have texels");
        assert_eq!((skipped, stretched), (0, 0));

        let mut atlas = GlyphAtlas::with_default_size(ctx.device());
        let before = renderer.glyphs_rasterized();
        for size in [640.0, 1024.0, 2048.0, 4096.0] {
            assert_eq!(
                frame_at(&mut renderer, &mut atlas, ctx.queue(), &ascii, size),
                (drawn, 0, drawn),
                "{size}"
            );
        }
        assert_eq!(
            renderer.glyphs_rasterized() - before,
            drawn as u64,
            "every size past the limit draws from one set of rasters"
        );
    }

    /// A stretched glyph's raster is still a glyph the atlas needs room for:
    /// one it cannot hold is left out and counted dropped, not stretched, and
    /// is rasterized once.
    #[test]
    fn a_stretched_glyph_the_atlas_has_no_room_for_is_left_out() {
        let ctx = gpu();
        let mut atlas = GlyphAtlas::new(ctx.device(), 256, 256);
        let mut renderer = TextRenderer::new();
        for _frame in 0..3 {
            assert_eq!(
                frame_at(&mut renderer, &mut atlas, ctx.queue(), "Ag", 1024.0),
                (0, 2, 0)
            );
        }
        assert_eq!(renderer.glyphs_rasterized(), 2);
    }

    /// A stretched glyph is the dilated glyph of the largest raster,
    /// enlarged: its raster is dilated as a glyph of that size is, whatever
    /// size it is drawn at, so dilated text past the limit shares one raster
    /// as undilated text does.
    #[test]
    fn a_stretched_glyphs_raster_is_dilated_as_a_glyph_of_its_own_size_is() {
        let mut renderer = TextRenderer::new();
        renderer.set_glyph_dilation(GlyphDilation::ByInkAndSize);
        let white = [1.0; 4];
        let key = |renderer: &mut TextRenderer, size: f32| {
            let buffer = renderer.create_buffer("I", size, size);
            let run = buffer.layout_runs().next().expect("one line");
            let placement = place_on_grid(
                &run.glyphs[0],
                &run,
                [0.0; 2],
                0.0,
                1.0,
                GlyphHinting::Unhinted,
            );
            renderer.glyph_key(placement.raster, white)
        };
        let at_the_limit = key(&mut renderer, MAX_RASTER_PX_PER_EM);
        assert_eq!(
            at_the_limit.dilation(),
            GlyphDilation::ByInkAndSize.px(MAX_RASTER_PX_PER_EM, [1.0; 3])
        );
        assert!(at_the_limit.dilation() > 0.0);
        for size in [640.0, 1024.0, 4096.0] {
            assert_eq!(key(&mut renderer, size), at_the_limit, "{size}");
        }
    }

    /// The distance-field atlas refuses as the raster atlas does, on both of
    /// its paths: a field it has no room for is generated once.
    #[cfg(feature = "text-sdf")]
    #[test]
    fn a_distance_field_the_atlas_has_no_room_for_is_generated_once() {
        let ctx = gpu();
        let generator = SdfGenerator::new();
        for styled in [false, true] {
            let mut atlas = SdfAtlas::new(ctx.device(), 128, 128);
            let mut renderer = TextRenderer::new();
            let buffer = renderer.create_buffer(CAPITALS, 24.0, 30.0);
            let mut frames = Vec::new();
            for _ in 0..4 {
                let before = glyph_counts(&renderer, atlas.stats());
                let (queue, position, size) = (ctx.queue(), [0.0; 2], 48.0);
                let mut drawn = 0;
                for _run in 0..2 {
                    drawn += if styled {
                        let style = TextStyle::new();
                        renderer
                            .prepare_buffer_sdf_styled(
                                &buffer, &mut atlas, &generator, queue, position, style, size,
                            )
                            .len()
                    } else {
                        renderer
                            .prepare_buffer_sdf(
                                &buffer, &mut atlas, &generator, queue, position, size, 0.0,
                            )
                            .len()
                    };
                }
                frames.push(FrameOfGlyphs::ending(
                    &mut renderer,
                    atlas.stats(),
                    before,
                    drawn,
                ));
                atlas.end_frame();
            }

            let first = frames[0];
            assert!(first.drawn > 0 && first.skipped > 0, "{first:?}");
            assert_eq!(first.drawn + first.skipped, 40, "{first:?}");
            assert_eq!(first.rasterized, 20, "each glyph once: {first:?}");
            assert_eq!(frames[1..], [first.repeated(); 3], "styled: {styled}");
        }
    }

    #[test]
    fn a_frame_keeps_every_run_it_shapes_however_many() {
        let mut renderer = TextRenderer::new();
        renderer.set_unused_buffer_budget(0);
        let cells: Vec<String> = (0..600).map(|i| format!("cell {i}")).collect();
        for cell in &cells {
            let _ = renderer.create_buffer(cell, 14.0, 18.0);
        }
        renderer.end_frame();
        for cell in &cells {
            let _ = renderer.create_buffer(cell, 14.0, 18.0);
        }
        let stats = renderer.buffer_cache_stats();
        assert_eq!(stats.misses, 600, "the second frame shaped runs again");
        assert_eq!(stats.evictions, 0);
    }

    #[test]
    fn runs_no_frame_uses_are_held_to_the_budget_oldest_first() {
        let mut renderer = TextRenderer::new();
        let _ = renderer.create_buffer("run 1", 16.0, 20.0);
        let run_bytes = renderer.buffer_cache_stats().bytes;
        renderer.set_unused_buffer_budget(2 * run_bytes);
        renderer.end_frame();
        for text in ["run 2", "run 3", "run 4"] {
            let _ = renderer.create_buffer(text, 16.0, 20.0);
            renderer.end_frame();
        }
        let stats = renderer.buffer_cache_stats();
        assert_eq!((stats.entries, stats.evictions), (3, 1));
        assert_eq!(stats.bytes, 3 * run_bytes);

        let misses = stats.misses;
        for text in ["run 2", "run 3", "run 4"] {
            let _ = renderer.create_buffer(text, 16.0, 20.0);
        }
        assert_eq!(renderer.buffer_cache_stats().misses, misses);
        let _ = renderer.create_buffer("run 1", 16.0, 20.0);
        assert_eq!(renderer.buffer_cache_stats().misses, misses + 1);
    }

    #[test]
    fn a_relayout_recounts_the_bytes_of_a_run() {
        let mut renderer = TextRenderer::new();
        let text = "a run long enough to wrap onto several lines at a narrow width";
        let one_line = renderer.create_buffer(text, 16.0, 20.0);
        let wrapped = renderer.create_buffer_with_width(text, 16.0, 20.0, 60.0);
        assert_ne!(buffer_bytes(&wrapped), buffer_bytes(&one_line));

        let stats = renderer.buffer_cache_stats();
        let slot = std::mem::size_of::<(BufferCacheKey, BufferCacheEntry)>();
        assert_eq!((stats.entries, stats.relayouts), (1, 1));
        assert_eq!(stats.bytes, (slot + buffer_bytes(&wrapped)) as u64);
    }

    // =========================================================================
    // BufferCacheKey Font Family Tests
    // =========================================================================

    #[test]
    fn buffer_cache_key_differs_with_font_family() {
        let key_a = BufferCacheKey::with_family(
            "Hello",
            16.0,
            20.0,
            1.0,
            Some("Inter"),
            None,
            None,
            Ellipsize::NONE,
            None,
            &[],
        );
        let key_b = BufferCacheKey::with_family(
            "Hello",
            16.0,
            20.0,
            1.0,
            Some("SF Pro"),
            None,
            None,
            Ellipsize::NONE,
            None,
            &[],
        );
        assert_ne!(key_a, key_b);
    }

    #[test]
    fn buffer_cache_key_none_family_matches_default() {
        let key_new = BufferCacheKey::new("Hello", 16.0, 20.0, 1.0);
        let key_with_none = BufferCacheKey::with_family(
            "Hello",
            16.0,
            20.0,
            1.0,
            None,
            None,
            None,
            Ellipsize::NONE,
            None,
            &[],
        );
        assert_eq!(key_new, key_with_none);
    }

    #[test]
    fn buffer_cache_key_differs_with_font_weight() {
        let key_normal = BufferCacheKey::with_family(
            "Hello",
            16.0,
            20.0,
            1.0,
            None,
            None,
            None,
            Ellipsize::NONE,
            None,
            &[],
        );
        let key_bold = BufferCacheKey::with_family(
            "Hello",
            16.0,
            20.0,
            1.0,
            None,
            Some(700),
            None,
            Ellipsize::NONE,
            None,
            &[],
        );
        assert_ne!(key_normal, key_bold);
    }

    #[test]
    fn buffer_cache_key_differs_with_font_style() {
        use crate::api::FontStyle;
        let key_normal = BufferCacheKey::with_family(
            "Hello",
            16.0,
            20.0,
            1.0,
            None,
            None,
            None,
            Ellipsize::NONE,
            None,
            &[],
        );
        let key_italic = BufferCacheKey::with_family(
            "Hello",
            16.0,
            20.0,
            1.0,
            None,
            None,
            Some(FontStyle::Italic),
            Ellipsize::NONE,
            None,
            &[],
        );
        assert_ne!(key_normal, key_italic);
    }

    #[test]
    fn buffer_cache_key_italic_differs_from_oblique() {
        use crate::api::FontStyle;
        let key_italic = BufferCacheKey::with_family(
            "Hello",
            16.0,
            20.0,
            1.0,
            None,
            None,
            Some(FontStyle::Italic),
            Ellipsize::NONE,
            None,
            &[],
        );
        let key_oblique = BufferCacheKey::with_family(
            "Hello",
            16.0,
            20.0,
            1.0,
            None,
            None,
            Some(FontStyle::Oblique),
            Ellipsize::NONE,
            None,
            &[],
        );
        assert_ne!(key_italic, key_oblique);
    }

    #[test]
    fn buffer_cache_key_none_style_matches_normal() {
        use crate::api::FontStyle;
        let key_none = BufferCacheKey::with_family(
            "Hello",
            16.0,
            20.0,
            1.0,
            None,
            None,
            None,
            Ellipsize::NONE,
            None,
            &[],
        );
        let key_normal = BufferCacheKey::with_family(
            "Hello",
            16.0,
            20.0,
            1.0,
            None,
            None,
            Some(FontStyle::Normal),
            Ellipsize::NONE,
            None,
            &[],
        );
        assert_eq!(key_none, key_normal);
    }

    // =========================================================================
    // Font Family Fallback Tests
    // =========================================================================

    #[test]
    fn known_families_populated_at_init() {
        let renderer = TextRenderer::new();
        // fontdb should find at least one font family on any platform
        assert!(
            !renderer.known_families.is_empty(),
            "known_families should contain at least one family from fontdb"
        );
    }

    #[test]
    #[cfg(feature = "default-fonts")]
    fn inter_always_in_known_families() {
        let renderer = TextRenderer::new();
        assert!(
            renderer.known_families.contains("Inter"),
            "Inter should always be available when default-fonts is enabled"
        );
    }

    #[test]
    #[cfg(feature = "default-fonts")]
    fn inter_weights_all_resolve() {
        use cosmic_text::fontdb;
        let renderer = TextRenderer::new();
        let db = renderer.font_system.db();
        let families = [fontdb::Family::Name("Inter")];
        for (weight, label) in [
            (fontdb::Weight::NORMAL, "Regular (400)"),
            (fontdb::Weight(500), "Medium (500)"),
            (fontdb::Weight(600), "SemiBold (600)"),
            (fontdb::Weight::BOLD, "Bold (700)"),
        ] {
            let query = fontdb::Query {
                families: &families,
                weight,
                stretch: fontdb::Stretch::Normal,
                style: fontdb::Style::Normal,
            };
            assert!(
                db.query(&query).is_some(),
                "Inter {label} should resolve to a font"
            );
        }
    }

    // =========================================================================
    // Runtime Font Loading Tests
    // =========================================================================

    /// A renderer whose font database starts empty except for the bundled
    /// fonts `from_font_system` layers on top — the same construction WASM
    /// uses. Keeps coverage deterministic regardless of the host's installed
    /// fonts.
    fn renderer_without_system_fonts() -> TextRenderer {
        let db = cosmic_text::fontdb::Database::new();
        TextRenderer::from_font_system(FontSystem::new_with_locale_and_db("en-US".to_string(), db))
    }

    const INTER_REGULAR: &[u8] = include_bytes!("../../fonts/Inter-Regular.ttf");

    #[test]
    fn load_font_data_accepts_valid_font() {
        let mut renderer = renderer_without_system_fonts();
        assert!(
            renderer.load_font_data(INTER_REGULAR.to_vec()),
            "valid TTF data must be accepted"
        );
        assert_eq!(renderer.font_generation(), 1);
        assert!(
            renderer.known_families.contains("Inter"),
            "loaded font must be addressable by family name immediately"
        );
    }

    #[test]
    fn load_font_data_rejects_malformed_data() {
        let mut renderer = renderer_without_system_fonts();
        // Populate the buffer cache to observe that a rejected load leaves it alone.
        let _ = renderer.create_buffer("Hello", 16.0, 20.0);
        let cached_before = renderer.buffer_cache.len();

        assert!(!renderer.load_font_data(vec![0xDE, 0xAD, 0xBE, 0xEF]));
        assert_eq!(
            renderer.font_generation(),
            0,
            "rejected load must not bump the generation"
        );
        assert_eq!(
            renderer.buffer_cache.len(),
            cached_before,
            "rejected load must not clear shaped caches"
        );
    }

    #[test]
    fn load_font_data_clears_buffer_cache() {
        let mut renderer = renderer_without_system_fonts();
        let _ = renderer.create_buffer("Hello", 16.0, 20.0);
        assert!(
            !renderer.buffer_cache.is_empty(),
            "create_buffer should have populated the cache"
        );

        assert!(renderer.load_font_data(INTER_REGULAR.to_vec()));
        assert!(
            renderer.buffer_cache.is_empty(),
            "buffers shaped before a font load must be dropped — the new font \
             may change glyph selection for previously-unresolvable characters"
        );
    }

    #[test]
    fn load_font_data_generation_is_monotonic() {
        let mut renderer = renderer_without_system_fonts();
        assert_eq!(renderer.font_generation(), 0);
        assert!(renderer.load_font_data(INTER_REGULAR.to_vec()));
        assert_eq!(renderer.font_generation(), 1);
        assert!(renderer.load_font_data(INTER_REGULAR.to_vec()));
        assert_eq!(renderer.font_generation(), 2);
    }

    #[test]
    fn loaded_font_shapes_real_glyphs() {
        let mut renderer = renderer_without_system_fonts();
        assert!(renderer.load_font_data(INTER_REGULAR.to_vec()));

        let buffer = renderer.create_buffer("Hello", 16.0, 20.0);
        let glyph_ids: Vec<u16> = buffer
            .layout_runs()
            .flat_map(|run| run.glyphs.iter().map(|g| g.glyph_id).collect::<Vec<_>>())
            .collect();
        assert_eq!(glyph_ids.len(), 5, "one glyph per character of 'Hello'");
        assert!(
            glyph_ids.iter().all(|&id| id != 0),
            "a runtime-loaded font must shape to real glyphs, not .notdef: {glyph_ids:?}"
        );
    }

    #[test]
    fn rebuild_known_families_reflects_database_changes() {
        let mut renderer = renderer_without_system_fonts();
        assert!(renderer.load_font_data(INTER_REGULAR.to_vec()));
        assert!(renderer.known_families.contains("Inter"));

        // Mutate the database behind the cache's back, then rebuild — the set
        // must reflect the database's current state, not its state at init.
        let ids: Vec<_> = renderer.font_system.db().faces().map(|f| f.id).collect();
        for id in ids {
            renderer.font_system.db_mut().remove_face(id);
        }
        renderer.rebuild_known_families();
        assert!(
            renderer.known_families.is_empty(),
            "rebuild must drop families whose faces are gone"
        );
    }

    // =========================================================================
    // Missing Coverage Detection Tests
    // =========================================================================

    /// A renderer with exactly Inter Regular loaded — Latin/Cyrillic/Greek
    /// coverage, no CJK — regardless of the host's fonts or feature flags.
    fn renderer_with_inter_only() -> TextRenderer {
        let mut renderer = renderer_without_system_fonts();
        assert!(renderer.load_font_data(INTER_REGULAR.to_vec()));
        // Drain anything recorded during setup so tests observe only their own text.
        let _ = renderer.take_missing_coverage();
        renderer
    }

    #[test]
    fn missing_coverage_reports_uncovered_codepoints() {
        let mut renderer = renderer_with_inter_only();
        let _ = renderer.create_buffer("Hi 你好", 16.0, 20.0);
        assert_eq!(
            renderer.take_missing_coverage(),
            vec!['你', '好'],
            "only the CJK characters lack coverage; Latin and the space do not"
        );
    }

    #[test]
    fn take_missing_coverage_drains_the_set() {
        let mut renderer = renderer_with_inter_only();
        let _ = renderer.create_buffer("你", 16.0, 20.0);
        assert_eq!(renderer.take_missing_coverage(), vec!['你']);
        assert!(
            renderer.take_missing_coverage().is_empty(),
            "a second take without reshaping must return nothing"
        );
    }

    #[test]
    fn missing_coverage_empty_for_covered_text() {
        let mut renderer = renderer_with_inter_only();
        let _ = renderer.create_buffer("Hello, world!", 16.0, 20.0);
        assert!(renderer.take_missing_coverage().is_empty());
    }

    // =========================================================================
    // Family Default Feature Tests
    // =========================================================================

    /// The glyph ids `text` shapes to, so tests can see which alternate a
    /// feature selected without rasterising anything.
    fn glyph_ids(buffer: &Buffer) -> Vec<u16> {
        buffer
            .layout_runs()
            .flat_map(|run| run.glyphs.iter().map(|g| g.glyph_id))
            .collect()
    }

    fn shape(renderer: &mut TextRenderer, text: &str) -> Vec<u16> {
        let buffer = renderer.create_buffer(text, 16.0, 20.0);
        glyph_ids(&buffer)
    }

    fn shape_with_features(
        renderer: &mut TextRenderer,
        text: &str,
        features: &crate::api::FontFeatures,
    ) -> Vec<u16> {
        let buffer = renderer.create_buffer_family_weight_style(
            text,
            16.0,
            20.0,
            None,
            None,
            None,
            Some(features),
        );
        glyph_ids(&buffer)
    }

    /// A family default reaches runs that name no family: they resolve to the
    /// generic sans-serif, which is the bundled font.
    #[test]
    fn family_default_features_apply_to_unstyled_runs() {
        let mut renderer = renderer_with_inter_only();
        let plain = shape(&mut renderer, "0");

        renderer
            .set_family_default_features("Inter", crate::api::FontFeatures::new().slashed_zero());
        let slashed = shape(&mut renderer, "0");

        assert_ne!(
            plain, slashed,
            "the slashed-zero default must select a different glyph"
        );
        assert_eq!(
            slashed,
            shape_with_features(
                &mut renderer,
                "0",
                &crate::api::FontFeatures::new().slashed_zero()
            ),
            "the default selects the same glyph an explicit feature does"
        );
    }

    /// A run's own setting for a tag wins over the family default for it,
    /// while defaults for other tags still apply.
    #[test]
    fn run_features_override_family_defaults_per_tag() {
        let mut renderer = renderer_with_inter_only();
        let plain_zero = shape(&mut renderer, "0");
        let tailed_l = shape_with_features(
            &mut renderer,
            "l",
            &crate::api::FontFeatures::new().set(b"cv05", 1),
        );

        renderer.set_family_default_features(
            "Inter",
            crate::api::FontFeatures::new()
                .slashed_zero()
                .set(b"cv05", 1),
        );
        let opt_out = crate::api::FontFeatures::new().disable(b"zero");
        assert_eq!(
            shape_with_features(&mut renderer, "0", &opt_out),
            plain_zero,
            "a run disabling `zero` gets the plain zero back"
        );
        assert_eq!(
            shape_with_features(&mut renderer, "l", &opt_out),
            tailed_l,
            "the `cv05` default still applies to that run"
        );
    }

    /// Defaults are keyed by family: a different family shapes unchanged.
    #[test]
    fn family_default_features_do_not_leak_across_families() {
        let mut renderer = renderer_with_inter_only();
        let plain = shape(&mut renderer, "0");
        renderer.set_family_default_features(
            "Some Other Face",
            crate::api::FontFeatures::new().slashed_zero(),
        );
        assert_eq!(shape(&mut renderer, "0"), plain);
    }

    /// Changing defaults invalidates shaped state the way a font load does,
    /// so cached buffers and downstream instance caches regenerate.
    #[test]
    fn set_family_default_features_invalidates_shaped_state() {
        let mut renderer = renderer_with_inter_only();
        let generation = renderer.font_generation();
        let _ = renderer.create_buffer("0", 16.0, 20.0);
        assert!(!renderer.buffer_cache.is_empty());

        renderer
            .set_family_default_features("Inter", crate::api::FontFeatures::new().slashed_zero());
        assert!(renderer.buffer_cache.is_empty());
        assert_eq!(renderer.font_generation(), generation + 1);

        renderer.set_family_default_features("Inter", crate::api::FontFeatures::new());
        assert!(
            renderer.family_default_features("Inter").is_none(),
            "an empty set removes the entry"
        );
    }

    #[test]
    fn missing_coverage_exempts_invisible_codepoints() {
        let mut renderer = renderer_with_inter_only();
        // ZWJ and variation selector are default-ignorable: even if no loaded
        // font maps them, no fallback fetch can ever be warranted.
        let _ = renderer.create_buffer("a\u{200D}b\u{FE0F}c", 16.0, 20.0);
        assert!(renderer.take_missing_coverage().is_empty());
    }

    #[test]
    fn cache_hit_does_not_rereport_missing_coverage() {
        let mut renderer = renderer_with_inter_only();
        let _ = renderer.create_buffer("你", 16.0, 20.0);
        assert_eq!(renderer.take_missing_coverage(), vec!['你']);

        // Same text again — served from the buffer cache, no reshape, no report.
        let _ = renderer.create_buffer("你", 16.0, 20.0);
        assert!(renderer.take_missing_coverage().is_empty());
    }

    #[test]
    fn missing_coverage_rereports_after_font_load() {
        let mut renderer = renderer_with_inter_only();
        let _ = renderer.create_buffer("你", 16.0, 20.0);
        assert_eq!(renderer.take_missing_coverage(), vec!['你']);

        // A font load clears the shaped-buffer cache, so the same text
        // reshapes — and, still uncovered (this load adds no CJK), reports
        // again. Fallback providers rely on this to retry until a fetch
        // actually lands coverage; dedup across takes is their job.
        assert!(renderer.load_font_data(INTER_REGULAR.to_vec()));
        let _ = renderer.create_buffer("你", 16.0, 20.0);
        assert_eq!(renderer.take_missing_coverage(), vec!['你']);
    }

    #[test]
    fn set_buffer_text_records_missing_coverage() {
        let mut renderer = renderer_with_inter_only();
        let mut buffer = renderer.create_buffer("Hello", 16.0, 20.0);
        assert!(renderer.take_missing_coverage().is_empty());

        renderer.set_buffer_text(&mut buffer, "価格");
        assert_eq!(
            renderer.take_missing_coverage(),
            vec!['価', '格'],
            "editing paths must feed detection — form fields are the motivating case"
        );
    }

    #[test]
    fn create_buffer_rich_records_missing_coverage() {
        let mut renderer = renderer_with_inter_only();
        let _ = renderer.create_buffer_rich(
            [("plain ", Attrs::new()), ("你", Attrs::new())],
            16.0,
            20.0,
        );
        assert_eq!(renderer.take_missing_coverage(), vec!['你']);
    }

    // =========================================================================
    // WOFF2 Ingestion Tests
    // =========================================================================

    /// A real fonts.gstatic.com slice of Noto Sans SC (OFL, license file
    /// alongside). Its cmap covers U+56F9 '囹' among ~140 Han codepoints.
    const NOTO_SC_SUBSET_WOFF2: &[u8] =
        include_bytes!("../../tests/fixtures/fonts/noto-sans-sc-subset.woff2");

    #[test]
    fn load_font_data_accepts_woff2() {
        let mut renderer = renderer_without_system_fonts();
        assert!(
            renderer.load_font_data(NOTO_SC_SUBSET_WOFF2.to_vec()),
            "a real gstatic WOFF2 slice must decompress and load"
        );
        assert_eq!(renderer.font_generation(), 1);
    }

    #[test]
    fn woff2_coverage_resolves_reported_tofu() {
        // The full fallback round-trip the web path performs, minus the
        // network: tofu is reported, WOFF2 bytes arrive, the same text
        // reshapes to real glyphs and nothing is missing anymore.
        let mut renderer = renderer_with_inter_only();
        let _ = renderer.create_buffer("囹", 16.0, 20.0);
        assert_eq!(renderer.take_missing_coverage(), vec!['囹']);

        assert!(renderer.load_font_data(NOTO_SC_SUBSET_WOFF2.to_vec()));
        let buffer = renderer.create_buffer("囹", 16.0, 20.0);
        let glyph_ids: Vec<u16> = buffer
            .layout_runs()
            .flat_map(|run| run.glyphs.iter().map(|g| g.glyph_id).collect::<Vec<_>>())
            .collect();
        assert!(
            !glyph_ids.is_empty() && glyph_ids.iter().all(|&id| id != 0),
            "loaded slice must provide a real glyph for 囹: {glyph_ids:?}"
        );
        assert!(
            renderer.take_missing_coverage().is_empty(),
            "covered text must stop reporting missing coverage"
        );
    }

    #[test]
    fn load_font_data_rejects_truncated_woff2() {
        let mut renderer = renderer_without_system_fonts();
        assert!(!renderer.load_font_data(NOTO_SC_SUBSET_WOFF2[..64].to_vec()));
        assert_eq!(
            renderer.font_generation(),
            0,
            "a failed WOFF2 decode must not invalidate anything"
        );
    }

    #[test]
    fn load_font_data_accepts_woff2_with_overlap_bitmap() {
        // A real gstatic slice from the build Google serves to desktop
        // browser UAs, which sets the transformed-glyf overlapSimpleBitmap
        // flag. The woff2-rs crate lineage mis-sizes that bitmap (4-byte
        // padded instead of the spec's plain (numGlyphs + 7) >> 3) and
        // rejects 92 of 101 Noto Sans SC slices as truncated — in the
        // browser that surfaced as codepoints that never resolved from
        // tofu. Any decoder swap must keep passing this file.
        const OVERLAP_SLICE: &[u8] =
            include_bytes!("../../tests/fixtures/fonts/noto-sans-sc-overlap-subset.woff2");
        let mut renderer = renderer_without_system_fonts();
        assert!(
            renderer.load_font_data(OVERLAP_SLICE.to_vec()),
            "overlap-bitmap WOFF2 slices must decode"
        );
    }

    #[test]
    fn load_font_data_accepts_woff1() {
        // The same subset as the overlap fixture, wrapped as WOFF1 with
        // stored (uncompressed) tables — legal per spec. Older sites and
        // some CDN fallback paths still serve WOFF1.
        const WOFF1_SUBSET: &[u8] =
            include_bytes!("../../tests/fixtures/fonts/noto-sans-sc-subset.woff");
        let mut renderer = renderer_without_system_fonts();
        assert!(
            renderer.load_font_data(WOFF1_SUBSET.to_vec()),
            "WOFF1 fonts must decompress and load"
        );
        assert_eq!(renderer.font_generation(), 1);
    }

    #[test]
    fn new_with_locale_sets_shaping_locale() {
        let renderer = TextRenderer::new_with_locale(Some("ja-JP"));
        assert_eq!(renderer.locale(), "ja-JP");
    }

    #[test]
    fn coverage_exemption_classifies_correctly() {
        for exempt in [
            ' ',
            '\t',
            '\n',
            '\u{200D}',
            '\u{FE0F}',
            '\u{FEFF}',
            '\u{E0100}',
        ] {
            assert!(is_coverage_exempt(exempt), "{exempt:?} should be exempt");
        }
        for real in ['A', 'ß', '你', 'ع', '€'] {
            assert!(
                !is_coverage_exempt(real),
                "{real:?} is real coverage demand"
            );
        }
    }

    #[test]
    fn known_families_does_not_contain_apple_virtual_name() {
        let renderer = TextRenderer::new();
        // .AppleSystemUIFont is a Core Text virtual name, not a real PostScript
        // family — fontdb should never index it.
        assert!(
            !renderer.known_families.contains(".AppleSystemUIFont"),
            ".AppleSystemUIFont is a virtual font name and should not appear in fontdb"
        );
    }

    #[test]
    fn unknown_family_with_bold_still_produces_buffer() {
        let mut renderer = TextRenderer::new();
        // Request a bogus family with bold weight — should not panic and
        // should fall back to SansSerif rather than picking a random font.
        let buffer = renderer.create_buffer_family_weight_style(
            "Hello",
            16.0,
            20.0,
            Some(".NonexistentFontFamily"),
            Some(700), // Bold
            None,
            None,
        );
        assert!((buffer.metrics().font_size - 16.0).abs() < 0.001);
    }

    #[test]
    fn unknown_family_bold_matches_unknown_family_normal_font() {
        // When the family is unknown, both normal and bold should resolve to
        // the same base font (SansSerif fallback) rather than bold picking an
        // unrelated family.
        let mut renderer = TextRenderer::new();
        let buf_normal = renderer.create_buffer_family_weight_style(
            "Test",
            14.0,
            16.8,
            Some(".FakeVirtualFont"),
            None, // Normal
            None,
            None,
        );
        let buf_bold = renderer.create_buffer_family_weight_style(
            "Test",
            14.0,
            16.8,
            Some(".FakeVirtualFont"),
            Some(700), // Bold
            None,
            None,
        );
        let (w_normal, h_normal) = renderer.measure(&buf_normal);
        let (w_bold, h_bold) = renderer.measure(&buf_bold);
        // Heights should be identical (same font family, same size).
        assert!(
            (h_normal - h_bold).abs() < 1.0,
            "Normal height {h_normal} and bold height {h_bold} should match \
             (same font family fallback)"
        );
        // Widths may differ slightly (bold glyphs are wider) but should be
        // in the same ballpark — not wildly different as with a wrong family.
        assert!(
            (w_normal - w_bold).abs() < w_normal * 0.5,
            "Normal width {w_normal} and bold width {w_bold} should be similar \
             (same font family, not a different family)"
        );
    }

    #[test]
    fn sans_serif_configured_to_real_font() {
        use cosmic_text::fontdb;
        let renderer = TextRenderer::new();
        let db = renderer.font_system.db();
        let families = [fontdb::Family::SansSerif];
        // fontdb's SansSerif should resolve to a font that actually exists,
        // not the built-in default which may be absent on some systems.
        let query = fontdb::Query {
            families: &families,
            weight: fontdb::Weight::NORMAL,
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
        };
        assert!(
            db.query(&query).is_some(),
            "SansSerif should resolve to a real font after init"
        );
        // Bold variant should also resolve
        let query_bold = fontdb::Query {
            families: &families,
            weight: fontdb::Weight::BOLD,
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
        };
        assert!(
            db.query(&query_bold).is_some(),
            "SansSerif Bold should resolve to a real font after init"
        );
    }

    #[test]
    fn measure_rich_text_respects_span_font_size_and_weight() {
        use crate::api::{SpanStyle, StyledSpan};
        use crate::layout::TextMeasurer;

        let mut renderer = TextRenderer::new();
        let text = "Hello World";
        let (plain_w, plain_h) = renderer.measure_text(text, 16.0, 20.0, None, None, None);
        let (empty_w, empty_h) =
            renderer.measure_rich_text(text, &[], 16.0, 20.0, None, None, None, None, None);
        assert!(
            (plain_w - empty_w).abs() < 0.01 && (plain_h - empty_h).abs() < 0.01,
            "empty spans should match plain measure: ({plain_w}, {plain_h}) vs ({empty_w}, {empty_h})"
        );

        let large_spans = vec![StyledSpan::new(6..11, SpanStyle::new().font_size(32.0))];
        let (large_w, large_h) = renderer.measure_rich_text(
            text,
            &large_spans,
            16.0,
            20.0,
            None,
            None,
            None,
            None,
            None,
        );
        assert!(
            large_w > plain_w + 5.0,
            "32px span should measure wider than 16px plain text: {large_w} vs {plain_w}"
        );
        assert!(
            large_h > plain_h + 4.0,
            "32px span should measure taller than 16px plain text: {large_h} vs {plain_h}"
        );
    }

    #[test]
    fn styled_span_buffer_edit_geometry_and_hit_test() {
        use crate::api::{Color, FontWeight, SpanStyle, StyledSpan};

        let mut renderer = TextRenderer::new();
        let text = "Hello Big\nSmall";
        let spans = vec![
            StyledSpan::new(
                6..9,
                SpanStyle::new()
                    .font_size(32.0)
                    .weight(FontWeight::Bold)
                    .color(Color::srgb(1.0, 0.2, 0.2)),
            ),
            StyledSpan::new(10..15, SpanStyle::new().underline().strikethrough()),
        ];

        let buffer = renderer.create_buffer_with_spans(text, &spans, 16.0, 20.0, Some(300.0));

        let mut prev_x = -1.0f32;
        for byte_offset in [0, 3, 6, 9] {
            let (x, _y, h) = renderer
                .get_cursor_pos(&buffer, byte_offset)
                .expect("cursor pos on line 0");
            assert!(
                x > prev_x,
                "cursor x should increase monotonically across styled spans: {x} <= {prev_x} at {byte_offset}"
            );
            assert!(h > 0.0, "cursor height should be positive");
            prev_x = x;
        }

        let sel_rects = renderer.get_selection_rects(&buffer, 3, 12);
        assert!(
            sel_rects.len() >= 2,
            "multi-line selection across styled spans should span both rows, got {sel_rects:?}"
        );

        let (x6, y6, h6) = renderer.get_cursor_pos(&buffer, 6).expect("pos 6");
        let hit = renderer.hit_test(&buffer, x6 + 1.0, y6 + h6 * 0.5);
        assert!(hit.is_some(), "hit_test should succeed on styled span line");

        let layout = crate::a11y::text_layout::EditTextLayout::from_buffer(
            &buffer,
            [0.0, 0.0],
            1.0 / renderer.scale_factor(),
            Some((3, 12)),
        );
        assert_eq!(layout.runs.len(), 2, "two lines should produce two runs");
        assert!(
            layout.runs[0].bounds.height > layout.runs[1].bounds.height,
            "line with 32px span should be taller than 16px line: {} vs {}",
            layout.runs[0].bounds.height,
            layout.runs[1].bounds.height
        );
    }

    #[test]
    fn buffer_cache_distinguishes_different_spans() {
        use crate::api::{Color, SpanStyle, StyledSpan};
        use crate::layout::TextMeasurer;

        let mut renderer = TextRenderer::new();
        let text = "Cache Key";
        let spans_a = vec![StyledSpan::color(0..5, Color::srgb(1.0, 0.0, 0.0))];
        let spans_b = vec![StyledSpan::new(0..5, SpanStyle::new().font_size(30.0))];

        let (wa, ha) =
            renderer.measure_rich_text(text, &spans_a, 16.0, 20.0, None, None, None, None, None);
        let (wb, hb) =
            renderer.measure_rich_text(text, &spans_b, 16.0, 20.0, None, None, None, None, None);
        assert!(
            wb > wa && hb > ha,
            "different spans on the same text must not collide in buffer cache: ({wa},{ha}) vs ({wb},{hb})"
        );
    }
}
