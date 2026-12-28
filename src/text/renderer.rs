//! Text rendering context backed by `parley`, `fontique`, and `harfrust`.

#![allow(clippy::too_many_arguments)]

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use fontique::{
    Blob, Collection, CollectionOptions, GenericFamily, SourceCache, SourceCacheOptions,
};
use parley::setting::Tag;
use parley::{
    Alignment, AlignmentOptions, BaseDirection, FontContext, FontFamily, FontFamilyName,
    FontFeature as ParleyFeature, FontFeatures as ParleyFeatures, FontStyle as ParleyStyle,
    FontVariation as ParleyVariation, FontVariations as ParleyVariations,
    FontWeight as ParleyWeight, Layout, LayoutContext, LineHeight as ParleyLineHeight,
    OverflowWrap, PositionedLayoutItem, StyleProperty,
};
use unicode_segmentation::UnicodeSegmentation;

use super::SCREEN_GLYPHS;
use super::atlas::{FontId, GlyphKeyFlags};
use super::bidi::PhysicalAlign;
use crate::cache_budget::{Stamped, evict_unused};

/// Bytes of shaped buffers kept for runs the last frame did not use: a screen
/// of glyphs, each shaped and laid out (~64 bytes per glyph estimate).
const UNUSED_BUFFER_BUDGET: u64 = (SCREEN_GLYPHS * 64) as u64;

/// The browser's UI language (`navigator.language`), if available.
#[cfg(target_arch = "wasm32")]
fn navigator_locale() -> Option<String> {
    web_sys::window().and_then(|w| w.navigator().language())
}

/// Detects the host's BCP-47 locale from POSIX environment variables, falling
/// back to `"en-US"`.
#[cfg(not(target_arch = "wasm32"))]
fn detect_system_locale() -> String {
    for var in ["LC_ALL", "LC_CTYPE", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val
                .split('.')
                .next()
                .unwrap_or("")
                .split('@')
                .next()
                .unwrap_or("");
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case("C")
                && !trimmed.eq_ignore_ascii_case("POSIX")
            {
                return trimmed.replace('_', "-");
            }
        }
    }
    "en-US".to_string()
}

/// True for codepoints that should never be reported as missing font
/// coverage: characters that legitimately shape to `.notdef` in some fonts,
/// or that render as nothing and thus need no glyph. Fetching a fallback
/// font for these would be a wasted request that can never resolve.
fn is_coverage_exempt(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_control()
        || matches!(
            u32::from(ch),
            0x200B..=0x200F     // ZWSP, ZWNJ, ZWJ, LRM, RLM
            | 0x2060..=0x2064   // word joiner, invisible math operators
            | 0xFE00..=0xFE0F   // variation selectors
            | 0xFEFF            // BOM / zero-width no-break space
            | 0xE0100..=0xE01EF // variation selectors supplement
        )
}

/// Hashes normalized variable-font coordinates into a `u64` (`0` when empty).
pub(super) fn hash_normalized_coords(coords: impl IntoIterator<Item = i16>) -> u64 {
    let mut iter = coords.into_iter().peekable();
    if iter.peek().is_none() {
        return 0;
    }
    let mut hasher = crate::hash::FastHasher::default();
    for bits in iter {
        bits.hash(&mut hasher);
    }
    let h = hasher.finish();
    if h == 0 { 1 } else { h }
}

/// Extracts `GlyphKeyFlags` from a run's font synthesis suggestions.
pub(super) fn synthesis_flags(synthesis: fontique::Synthesis) -> GlyphKeyFlags {
    let mut flags = GlyphKeyFlags::EMPTY;
    if synthesis.skew().is_some_and(|deg| deg.abs() > 0.01) {
        flags = flags.union(GlyphKeyFlags::FAKE_ITALIC);
    }
    if synthesis.embolden() {
        flags = flags.union(GlyphKeyFlags::FAKE_BOLD);
    }
    flags
}

/// Summary of a single shaped glyph inside a [`TextBuffer`], in logical pixels.
///
/// Returned by [`TextBuffer::shaped_glyphs`] for diagnostics, tests, and
/// font-selection inspection without exposing shaping-engine internals.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ShapedGlyphInfo {
    /// Opaque font face identifier selected for this glyph.
    pub font_id: FontId,
    /// OpenType glyph index within `font_id` (`0` = `.notdef` tofu).
    pub glyph_id: u16,
    /// Byte range in [`TextBuffer::text`] that this glyph's cluster covers.
    pub byte_range: Range<usize>,
    /// Visual x position in logical pixels from the buffer origin.
    pub x: f32,
    /// Visual baseline y position (plus glyph y offset) in logical pixels from
    /// the buffer origin.
    pub y: f32,
    /// Horizontal advance width in logical pixels.
    pub advance: f32,
    /// Zero-based visual line index containing this glyph.
    pub line_index: usize,
}

/// An opaque shaped and laid-out text buffer produced by [`TextRenderer`].
///
/// Created via [`TextRenderer::shape_buffer`], [`TextRenderer::create_buffer`],
/// [`TextRenderer::create_buffer_with_width`], and related methods. Pass to
/// [`TextRenderer::prepare_buffer`], [`TextRenderer::measure`],
/// [`TextRenderer::hit_test`], [`TextRenderer::get_cursor_pos`], and
/// [`TextRenderer::get_selection_rects`].
///
/// Internal shaping data is intentionally private so future shaping-engine
/// upgrades remain non-breaking.
#[derive(Debug, Clone)]
pub struct TextBuffer {
    /// Display text matching the byte offsets stored inside `layout`.
    pub(crate) text: Arc<str>,
    /// Underlying `parley` layout (`brush = usize` palette index from `ResolvedSpans`).
    pub(crate) layout: Layout<usize>,
    /// Logical base font size (sanitized via `drawable_size`).
    pub(crate) logical_font_size: f32,
    /// Logical base line height (sanitized via `drawable_size`).
    pub(crate) logical_line_height: f32,
    /// Physical base font size used for shaping (`> 0`).
    #[cfg_attr(not(any(test, feature = "text-sdf")), allow(dead_code))]
    pub(crate) physical_font_size: f32,
    /// Scale factor at which this buffer was shaped.
    pub(crate) scale_factor: f32,
    /// Physical wrap width (`None` = unbounded).
    pub(crate) max_width_phys: Option<f32>,
    /// Physical horizontal alignment applied to the layout.
    pub(crate) align: Option<PhysicalAlign>,
    /// Explicit base direction passed when shaping (`None` = auto).
    pub(crate) direction: Option<crate::api::ResolvedDirection>,
    /// Approximate heap bytes held by this buffer (for cache eviction budgeting).
    pub(crate) approx_bytes: usize,
}

impl TextBuffer {
    /// Returns the text stored in this buffer.
    #[inline]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the number of laid-out visual lines.
    #[inline]
    pub fn line_count(&self) -> usize {
        self.layout.len()
    }

    /// Returns the logical y coordinate of the first visual line's baseline
    /// relative to the buffer origin, or `None` if the buffer has no lines.
    #[inline]
    pub fn first_baseline(&self) -> Option<f32> {
        self.layout
            .lines()
            .next()
            .map(|line| line.metrics().baseline / self.scale_factor)
    }

    /// Returns `true` if the buffer text is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Returns `true` if the resolved base direction of this buffer is RTL.
    #[inline]
    pub fn is_rtl(&self) -> bool {
        self.layout.is_rtl()
    }

    /// Returns the display scale factor this buffer was shaped at.
    #[inline]
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Returns the logical base font size of this buffer.
    #[inline]
    pub fn font_size(&self) -> f32 {
        self.logical_font_size
    }

    /// Returns the logical base line height of this buffer.
    #[inline]
    pub fn line_height(&self) -> f32 {
        self.logical_line_height
    }

    /// Returns the shaped glyphs across all visual lines in logical pixels.
    pub fn shaped_glyphs(&self) -> Vec<ShapedGlyphInfo> {
        let inv_scale = 1.0 / self.scale_factor;
        let mut out = Vec::new();
        for (line_index, line) in self.layout.lines().enumerate() {
            let mut pen_x = line.metrics().inline_min_coord + line.metrics().offset;
            let baseline = line.metrics().baseline;
            for run in line.runs() {
                let font = run.font();
                let font_id = FontId::new(font.data.id(), font.index);
                for cluster in run.visual_clusters() {
                    let byte_range = cluster.text_range();
                    let cluster_start_x = pen_x;
                    let mut glyph_x = cluster_start_x;
                    for glyph in cluster.glyphs() {
                        let Ok(glyph_id) = u16::try_from(glyph.id) else {
                            glyph_x += glyph.advance;
                            continue;
                        };
                        out.push(ShapedGlyphInfo {
                            font_id,
                            glyph_id,
                            byte_range: byte_range.clone(),
                            x: (glyph_x + glyph.x) * inv_scale,
                            y: (baseline + glyph.y) * inv_scale,
                            advance: glyph.advance * inv_scale,
                            line_index,
                        });
                        glyph_x += glyph.advance;
                    }
                    pen_x += cluster.advance();
                }
            }
        }
        out
    }
}

/// Estimates heap bytes owned by a laid-out `parley::Layout` for cache budget tracking.
fn estimate_layout_bytes(text_len: usize, layout: &Layout<usize>) -> usize {
    let mut glyphs = 0usize;
    let mut lines = 0usize;
    for line in layout.lines() {
        lines += 1;
        for item in line.items() {
            if let PositionedLayoutItem::GlyphRun(gr) = item {
                glyphs += gr.glyphs().count();
            }
        }
    }
    // Text + ~48 bytes/glyph across clusters/chars/glyphs + ~128 bytes/line.
    text_len + glyphs * 48 + lines * 128 + std::mem::size_of::<TextBuffer>()
}

/// Cache key for shaped text buffers: everything that determines a run's
/// *shaping*. Width is deliberately absent — it only determines line
/// breaking, which the cached buffer redoes on demand (see
/// [`BufferCacheEntry::lay_out_at`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct BufferCacheKey {
    content_hash: u64,
    content_len: usize,
    font_size_bits: u32,
    line_height_bits: u32,
    letter_spacing_bits: u32,
    scale_bits: u32,
    font_family_hash: u64,
    font_weight: u16,
    font_style: u8,
    ellipsize: Ellipsize,
    /// Ellipsized buffers depend on width because truncation slices the text.
    ellipsize_width_bits: Option<u32>,
    font_features_hash: u64,
    font_variations_hash: u64,
    spans_hash: u64,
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
            None,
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
        ellipsize_width_bits: Option<u32>,
        font_features: Option<&crate::api::FontFeatures>,
        font_variations: Option<&crate::api::FontVariations>,
        spans: &[crate::api::StyledSpan],
        direction: Option<crate::api::ResolvedDirection>,
    ) -> Self {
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

        let font_variations_hash = match font_variations {
            Some(variations) if !variations.is_empty() => {
                let mut fh = crate::hash::FastHasher::default();
                variations.hash(&mut fh);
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
            content_len: content.len(),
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
            ellipsize_width_bits: if ellipsize.is_none() {
                None
            } else {
                ellipsize_width_bits
            },
            font_features_hash,
            font_variations_hash,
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
const MEASURE_MEMO_SLOTS: usize = 4;

/// Sizes an entry has already been measured at, by width.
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
    buffer: TextBuffer,
    laid_out_width: LaidOutWidth,
    laid_out_align: Option<PhysicalAlign>,
    measured: MeasureMemo,
    last_access_frame: u64,
}

impl Stamped for BufferCacheEntry {
    fn last_used(&self) -> u64 {
        self.last_access_frame
    }

    fn bytes(&self) -> u64 {
        (std::mem::size_of::<(BufferCacheKey, Self)>() + self.buffer.approx_bytes) as u64
    }
}

impl BufferCacheEntry {
    /// Re-breaks and re-aligns the cached `parley::Layout` without re-shaping.
    /// Returns whether a relayout ran.
    fn lay_out_at(&mut self, width: LaidOutWidth, align: Option<PhysicalAlign>) -> bool {
        if self.laid_out_width == width && self.laid_out_align == align {
            return false;
        }
        let max_advance = width.map(f32::from_bits);
        let parley_align = align.map_or(Alignment::Start, PhysicalAlign::to_parley);
        self.buffer
            .layout
            .set_alignment(parley_align, AlignmentOptions::default());
        self.buffer.layout.break_all_lines(max_advance);
        self.buffer.max_width_phys = max_advance;
        self.buffer.align = align;
        self.buffer.approx_bytes =
            estimate_layout_bytes(self.buffer.text.len(), &self.buffer.layout);
        self.laid_out_width = width;
        self.laid_out_align = align;
        true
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
/// ellipsizing, OpenType features, variable-font axes, and per-range styled
/// spans in a single builder without combinatorial method explosion.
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
    font_variations: Option<&'a crate::api::FontVariations>,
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
            font_variations: None,
            spans: &[],
            direction: None,
            align: None,
        }
    }

    /// Sets run-level letter spacing (tracking) in logical pixels.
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

    /// Requests a named font family (or CSS generic family keyword such as
    /// `"monospace"`, `"serif"`, `"sans-serif"`, `"system-ui"`).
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

    /// Applies OpenType variable-font axis settings (`wght`, `opsz`, `wdth`,
    /// `GRAD`, or custom 4-byte tags) during shaping and rasterization.
    #[inline]
    pub const fn font_variations(mut self, variations: &'a crate::api::FontVariations) -> Self {
        self.font_variations = Some(variations);
        self
    }

    /// Sets optional OpenType variable-font axis settings.
    #[inline]
    pub const fn font_variations_opt(
        mut self,
        variations: Option<&'a crate::api::FontVariations>,
    ) -> Self {
        self.font_variations = variations;
        self
    }

    /// Attaches per-range styled spans over byte ranges of `text`.
    #[inline]
    pub const fn spans(mut self, spans: &'a [crate::api::StyledSpan]) -> Self {
        self.spans = spans;
        self
    }

    /// Forces the UAX #9 paragraph base direction for this run.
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
    font_variations: Option<&'a crate::api::FontVariations>,
    direction: Option<crate::api::ResolvedDirection>,
}

impl RunSpec<'_> {
    fn key(&self, scale: f32, width: LaidOutWidth) -> BufferCacheKey {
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
            width,
            self.font_features,
            self.font_variations,
            self.spans,
            super::bidi::effective_shaping_direction(self.text, self.direction),
        )
    }
}

/// Measures a laid-out buffer in logical pixels: the widest line and total
/// height.
fn measure_buffer(buffer: &TextBuffer) -> (f32, f32) {
    let scale = buffer.scale_factor;
    if buffer.logical_font_size == 0.0 && buffer.logical_line_height == 0.0 {
        return (0.0, 0.0);
    }
    let sanitize = |v: f32| {
        if v.is_finite() {
            v.max(0.0)
        } else if v.is_sign_positive() && !v.is_nan() {
            1e30
        } else {
            0.0
        }
    };
    let width = if buffer.logical_font_size == 0.0 {
        0.0
    } else {
        sanitize(buffer.layout.width() / scale)
    };
    let height = if buffer.logical_line_height == 0.0 {
        0.0
    } else {
        sanitize(buffer.layout.height() / scale)
    };
    (width, height)
}

use crate::backend::buffers::{GlyphLayer, StyledTextInstance, TextInstance};
use crate::layout::TextMeasurer;

use super::color_atlas::{srgb_premul_to_linear_premul_srgb, straight_srgb_to_linear_premul_srgb};
use super::raster_placement::{RasterPlacement, RasterQuad, on_pixel_grid};
use super::rasterizer::{GlyphRasterizer, RasterContent, coverage};
use super::size::{drawable_size, shaping_metrics};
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
/// Handles text shaping (HarfRust via Parley), font discovery (Fontique),
/// variable-font axes & optical sizing, glyph rasterization, and atlas
/// management. Supports HiDPI displays by internally scaling font metrics for
/// crisp rendering while keeping all API coordinates in logical pixels.
///
/// ## Buffer Caching
///
/// Every run a frame shapes, measures, or draws stays cached however many
/// there are. Runs a frame did not use are kept up to a budget in bytes
/// ([`set_unused_buffer_budget`](Self::set_unused_buffer_budget)) and evicted
/// least recently used first past it. A frame ends at
/// [`end_frame`](Self::end_frame), which the compositor calls after each render
/// call; without it every run belongs to one frame and none is evicted.
pub struct TextRenderer {
    font_cx: FontContext,
    layout_cx: LayoutContext<usize>,
    locale: String,
    parsed_locale: Option<fontique::Language>,
    /// Rasterizes a glyph the atlas does not hold.
    rasterizer: GlyphRasterizer,
    /// Display scale factor (1.0 = standard, 2.0 = Retina)
    scale_factor: f32,
    /// Whether raster glyphs are fitted to the pixel grid.
    glyph_hinting: GlyphHinting,
    /// Whether glyphs are drawn heavier than their outlines.
    glyph_dilation: GlyphDilation,
    /// Shaped text buffers, one per run, re-laid-out in place when a different
    /// width or alignment is asked for.
    buffer_cache: HashMap<BufferCacheKey, BufferCacheEntry>,
    unused_buffer_budget: u64,
    current_frame: u64,
    cache_stats: BufferCacheStats,
    /// Known family names for fast existence checks and fallback routing.
    known_families: HashSet<String>,
    /// Resolved generic sans-serif family name (for `family_default_features` lookup).
    default_sans_family: String,
    /// OpenType features a family is shaped with unless the run sets the same
    /// tag itself, keyed by family name.
    family_default_features: HashMap<String, crate::api::FontFeatures>,
    /// Monotonic counter bumped on every successful [`load_font_data`] call or
    /// family default feature update.
    font_generation: u64,
    /// Number of faces loaded via `register_fonts` (used for opaque face counts).
    registered_face_count: usize,
    /// Map from `FontId` to family name for opaque inspection (`font_family_name`).
    face_family_names: HashMap<FontId, String>,
    /// Codepoints that shaped to `.notdef` since the last [`take_missing_coverage`].
    missing_coverage: BTreeSet<char>,
    skipped_glyphs: usize,
    degraded_glyphs: usize,
    glyphs_rasterized: u64,
}

impl TextRenderer {
    /// Creates a new text renderer with available fonts.
    ///
    /// On native platforms, this discovers system fonts via the OS font
    /// backend (CoreText on macOS/iOS, DirectWrite on Windows, `fonts.xml` on
    /// Android, `fontconfig-dlopen` on Linux/BSD) and layers bundled Inter
    /// fonts on top when `default-fonts` is enabled. On WASM, only bundled
    /// fonts are loaded.
    pub fn new() -> Self {
        Self::new_with_locale(None)
    }

    /// Creates a text renderer loaded with bundled fonts only, skipping the
    /// system font scan.
    ///
    /// Useful for CPU-only layout measurement and headless tests that render
    /// with the bundled Inter family and do not need host-installed fonts.
    /// When `default-fonts` is disabled, falls back to [`new`](Self::new).
    pub fn new_bundled() -> Self {
        Self::new_bundled_with_locale(None)
    }

    /// Like [`new_bundled`](Self::new_bundled) with an explicit BCP-47 shaping
    /// locale (defaulting to `"en-US"` when `None`).
    pub fn new_bundled_with_locale(locale: Option<&str>) -> Self {
        #[cfg(feature = "default-fonts")]
        {
            let locale = locale.unwrap_or("en-US").to_string();
            let font_cx = FontContext {
                collection: Collection::new(CollectionOptions {
                    shared: false,
                    system_fonts: false,
                }),
                source_cache: SourceCache::default(),
            };
            Self::from_font_context(font_cx, locale, true)
        }
        #[cfg(not(feature = "default-fonts"))]
        {
            Self::new_with_locale(locale)
        }
    }

    /// Creates a text renderer with an explicit BCP-47 shaping locale
    /// (e.g. `"ja-JP"`, `"zh-CN"`).
    ///
    /// With `None`: native platforms detect the system locale; WASM uses
    /// `navigator.language`, falling back to `"en-US"`.
    pub fn new_with_locale(locale: Option<&str>) -> Self {
        tracing::info!(locale, "Initializing text renderer");
        #[cfg(target_arch = "wasm32")]
        let resolved_locale = locale
            .map(str::to_owned)
            .or_else(navigator_locale)
            .unwrap_or_else(|| "en-US".to_string());
        #[cfg(not(target_arch = "wasm32"))]
        let resolved_locale = locale
            .map(str::to_owned)
            .unwrap_or_else(detect_system_locale);

        let system_fonts = !cfg!(target_arch = "wasm32");
        let font_cx = FontContext {
            collection: Collection::new(CollectionOptions {
                shared: false,
                system_fonts,
            }),
            source_cache: SourceCache::default(),
        };
        Self::from_font_context(font_cx, resolved_locale, true)
    }

    /// Creates a shared baseline `FontContext` for
    /// [`SharedGpuResources`](crate::compositor::SharedGpuResources) so sibling
    /// compositors share registered fonts, system font discovery, and source
    /// blobs with identical [`FontId`]s.
    pub(crate) fn create_shared_font_context(
        bundled_fonts_only: bool,
        locale: Option<&str>,
    ) -> (FontContext, String) {
        #[cfg(target_arch = "wasm32")]
        let resolved_locale = locale
            .map(str::to_owned)
            .or_else(navigator_locale)
            .unwrap_or_else(|| "en-US".to_string());
        #[cfg(not(target_arch = "wasm32"))]
        let resolved_locale = locale
            .map(str::to_owned)
            .unwrap_or_else(detect_system_locale);

        let system_fonts = !cfg!(target_arch = "wasm32") && !bundled_fonts_only;
        let font_cx = FontContext {
            collection: Collection::new(CollectionOptions {
                shared: true,
                system_fonts,
            }),
            source_cache: SourceCache::new(SourceCacheOptions { shared: true }),
        };
        let renderer = Self::from_font_context(font_cx, resolved_locale.clone(), true);
        (renderer.font_cx, resolved_locale)
    }

    /// Builds a renderer from an already-configured shared `FontContext` cloned
    /// from [`SharedGpuResources`](crate::compositor::SharedGpuResources).
    pub(crate) fn from_shared_font_context(font_cx: FontContext, locale: String) -> Self {
        Self::from_font_context(font_cx, locale, false)
    }

    /// Creates a `TextRenderer` using an empty, non-system font collection
    /// without loading bundled fonts. Used by unit tests that want exact
    /// control over which fonts are present.
    #[cfg(test)]
    pub(crate) fn new_empty_for_test() -> Self {
        let mut font_cx = FontContext {
            collection: Collection::new(CollectionOptions {
                shared: false,
                system_fonts: false,
            }),
            source_cache: SourceCache::new(SourceCacheOptions { shared: false }),
        };
        let locale = "en-US".to_string();
        let parsed_locale = fontique::Language::parse(&locale).ok();
        let known_families = Self::collect_known_families(&mut font_cx);
        let default_sans_family = Self::resolve_default_sans_name(&mut font_cx);
        Self {
            font_cx,
            layout_cx: LayoutContext::new(),
            locale,
            parsed_locale,
            rasterizer: GlyphRasterizer::new(),
            scale_factor: 1.0,
            glyph_hinting: GlyphHinting::default(),
            glyph_dilation: GlyphDilation::default(),
            buffer_cache: HashMap::new(),
            unused_buffer_budget: UNUSED_BUFFER_BUDGET,
            current_frame: 0,
            cache_stats: BufferCacheStats::default(),
            known_families,
            default_sans_family,
            family_default_features: HashMap::new(),
            font_generation: 0,
            missing_coverage: BTreeSet::new(),
            skipped_glyphs: 0,
            degraded_glyphs: 0,
            glyphs_rasterized: 0,
            registered_face_count: 0,
            face_family_names: HashMap::new(),
        }
    }

    /// Validates raw font bytes (TTF/OTF/TTC/WOFF/WOFF2) and registers them
    /// directly into a shared `FontContext`, returning `true` if at least one
    /// valid face was added.
    pub(crate) fn register_font_into_context(font_cx: &mut FontContext, data: Vec<u8>) -> bool {
        let Some(opentype) = decompress_font_bytes(data) else {
            return false;
        };
        let is_color = has_color_font_table(&opentype);
        let blob = Blob::from(opentype);
        let registered = font_cx.collection.register_fonts(blob, None);
        if registered.is_empty() {
            return false;
        }
        let family_ids: Vec<fontique::FamilyId> = registered.iter().map(|(fid, _)| *fid).collect();
        font_cx
            .collection
            .append_generic_families(GenericFamily::SansSerif, family_ids.iter().copied());
        if is_color {
            font_cx
                .collection
                .append_generic_families(GenericFamily::Emoji, family_ids.into_iter());
        }
        true
    }

    /// Synchronizes local metadata caches after another compositor sharing the
    /// same [`SharedGpuResources`](crate::compositor::SharedGpuResources)
    /// loaded a font.
    pub(crate) fn notify_shared_fonts_changed(&mut self) {
        self.rebuild_known_families();
        self.clear_buffer_cache();
        self.font_generation += 1;
    }

    /// The BCP-47 locale text is shaped with.
    pub fn locale(&self) -> &str {
        &self.locale
    }

    fn from_font_context(mut font_cx: FontContext, locale: String, load_bundled: bool) -> Self {
        #[cfg_attr(not(feature = "default-fonts"), allow(unused_mut))]
        let mut registered_face_count = 0usize;
        #[cfg_attr(not(feature = "default-fonts"), allow(unused_mut))]
        let mut face_family_names = HashMap::new();

        if load_bundled {
            #[cfg(feature = "default-fonts")]
            {
                const BUNDLED_INTER: &[&[u8]] = &[
                    include_bytes!("../../fonts/Inter-Regular.woff2"),
                    include_bytes!("../../fonts/Inter-Medium.woff2"),
                    include_bytes!("../../fonts/Inter-SemiBold.woff2"),
                    include_bytes!("../../fonts/Inter-Bold.woff2"),
                ];
                let mut inter_family_id = None;
                for woff2 in BUNDLED_INTER {
                    match wuff::decompress_woff2(woff2) {
                        Ok(ttf) => {
                            let blob = Blob::from(ttf);
                            let blob_id = blob.id();
                            let registered = font_cx.collection.register_fonts(blob, None);
                            for (fid, faces) in registered {
                                if inter_family_id.is_none() {
                                    inter_family_id = Some(fid);
                                }
                                let fam_name = font_cx
                                    .collection
                                    .family_name(fid)
                                    .unwrap_or("Inter")
                                    .to_string();
                                for face in &faces {
                                    face_family_names.insert(
                                        FontId::new(blob_id, face.index()),
                                        fam_name.clone(),
                                    );
                                }
                                registered_face_count += faces.len();
                            }
                        }
                        Err(e) => tracing::warn!("failed to decompress bundled Inter WOFF2: {e}"),
                    }
                }
                if let Some(inter_id) = inter_family_id {
                    let existing: Vec<fontique::FamilyId> = font_cx
                        .collection
                        .generic_families(GenericFamily::SansSerif)
                        .filter(|&id| id != inter_id)
                        .collect();
                    font_cx.collection.set_generic_families(
                        GenericFamily::SansSerif,
                        std::iter::once(inter_id).chain(existing),
                    );
                }
            }
        }

        let known_families = Self::collect_known_families(&mut font_cx);
        Self::configure_generic_families(&mut font_cx, &known_families);
        let default_sans_family = Self::resolve_default_sans_name(&mut font_cx);
        let registered_face_count =
            Self::count_collection_faces(&mut font_cx).max(registered_face_count);
        let parsed_locale = fontique::Language::parse(&locale).ok();

        Self {
            font_cx,
            layout_cx: LayoutContext::new(),
            locale,
            parsed_locale,
            rasterizer: GlyphRasterizer::new(),
            scale_factor: 1.0,
            glyph_hinting: GlyphHinting::default(),
            glyph_dilation: GlyphDilation::default(),
            buffer_cache: HashMap::new(),
            unused_buffer_budget: UNUSED_BUFFER_BUDGET,
            current_frame: 0,
            cache_stats: BufferCacheStats::default(),
            known_families,
            default_sans_family,
            family_default_features: HashMap::new(),
            font_generation: 0,
            registered_face_count,
            face_family_names,
            missing_coverage: BTreeSet::new(),
            skipped_glyphs: 0,
            degraded_glyphs: 0,
            glyphs_rasterized: 0,
        }
    }

    fn resolve_default_sans_name(font_cx: &mut FontContext) -> String {
        let first_id = font_cx
            .collection
            .generic_families(GenericFamily::SansSerif)
            .next();
        first_id
            .and_then(|id| font_cx.collection.family_name(id).map(str::to_owned))
            .unwrap_or_else(|| "sans-serif".to_string())
    }

    fn collect_known_families(font_cx: &mut FontContext) -> HashSet<String> {
        font_cx
            .collection
            .family_names()
            .map(str::to_owned)
            .collect()
    }

    fn count_collection_faces(font_cx: &mut FontContext) -> usize {
        let ids: Vec<fontique::FamilyId> = font_cx.collection.family_ids().collect();
        let mut count = 0usize;
        for id in ids {
            if let Some(info) = font_cx.collection.family(id) {
                count += info.fonts().len();
            }
        }
        count
    }

    /// Configures fallback generic families when the platform backend did not
    /// already populate them (or when bundled-only fonts are active).
    fn configure_generic_families(font_cx: &mut FontContext, known_families: &HashSet<String>) {
        if font_cx
            .collection
            .generic_families(GenericFamily::SansSerif)
            .next()
            .is_none()
        {
            let candidates = [
                "Inter",
                "Helvetica Neue",
                "Helvetica",
                "Arial",
                "DejaVu Sans",
                "Liberation Sans",
            ];
            if let Some(&name) = candidates.iter().find(|n| known_families.contains(**n))
                && let Some(id) = font_cx.collection.family_id(name)
            {
                font_cx
                    .collection
                    .set_generic_families(GenericFamily::SansSerif, std::iter::once(id));
            }
        }

        let mono_candidates: &[&str] = &[
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            "Menlo",
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            "SF Mono",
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
            && let Some(id) = font_cx.collection.family_id(name)
        {
            let existing: Vec<_> = font_cx
                .collection
                .generic_families(GenericFamily::Monospace)
                .filter(|&other| other != id)
                .collect();
            font_cx.collection.set_generic_families(
                GenericFamily::Monospace,
                std::iter::once(id).chain(existing),
            );
        }

        if font_cx
            .collection
            .generic_families(GenericFamily::Serif)
            .next()
            .is_none()
        {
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
                && let Some(id) = font_cx.collection.family_id(name)
            {
                font_cx
                    .collection
                    .set_generic_families(GenericFamily::Serif, std::iter::once(id));
            }
        }
    }

    /// Loads system fonts into this renderer if it was constructed with
    /// [`new_bundled`](Self::new_bundled).
    ///
    /// Clears shaped caches and rebuilds the known-family table.
    pub fn load_system_fonts(&mut self) {
        self.font_cx.collection.load_system_fonts();
        self.rebuild_known_families();
        self.clear_buffer_cache();
        self.font_generation += 1;
    }

    /// Returns `true` if a font family with `name` (case-sensitive) is loaded.
    pub fn has_font_family(&self, name: &str) -> bool {
        self.known_families.contains(name)
    }

    /// Returns the number of distinct font families currently known.
    pub fn font_family_count(&self) -> usize {
        self.known_families.len()
    }

    /// Returns the number of faces currently available across all known
    /// families in this renderer's font collection.
    pub fn font_face_count(&self) -> usize {
        self.registered_face_count
    }

    /// Returns the primary family name for an opaque [`FontId`], if known.
    pub fn font_family_name(&self, font_id: FontId) -> Option<&str> {
        self.face_family_names.get(&font_id).map(String::as_str)
    }

    /// Records `font_id` → family name from a shaped font blob when not yet cached.
    fn cache_font_family_name(&mut self, font_data: &parley::FontData) {
        let fid = FontId::new(font_data.data.id(), font_data.index);
        if self.face_family_names.contains_key(&fid) {
            return;
        }
        if let Some(face) =
            swash::FontRef::from_index(font_data.data.data(), font_data.index as usize)
            && let Some(name) = face
                .localized_strings()
                .find_by_id(swash::StringId::Family, None)
        {
            self.face_family_names.insert(fid, name.to_string());
        }
    }

    /// Sets the OpenType features every run in `family` is shaped with
    /// unless the run sets the same tag itself.
    ///
    /// Clears the shaped-buffer cache and bumps [`font_generation`].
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
    /// `"sans-serif"`, `"cursive"`, `"fantasy"`, `"system-ui"`, `"emoji"`,
    /// `"ui-sans-serif"`, `"ui-serif"`, `"ui-monospace"`, `"ui-rounded"`).
    fn parse_generic_family(name: &str) -> Option<GenericFamily> {
        if name.eq_ignore_ascii_case("monospace") {
            Some(GenericFamily::Monospace)
        } else if name.eq_ignore_ascii_case("serif") {
            Some(GenericFamily::Serif)
        } else if name.eq_ignore_ascii_case("sans-serif") {
            Some(GenericFamily::SansSerif)
        } else if name.eq_ignore_ascii_case("cursive") {
            Some(GenericFamily::Cursive)
        } else if name.eq_ignore_ascii_case("fantasy") {
            Some(GenericFamily::Fantasy)
        } else if name.eq_ignore_ascii_case("system-ui") {
            Some(GenericFamily::SystemUi)
        } else if name.eq_ignore_ascii_case("emoji") {
            Some(GenericFamily::Emoji)
        } else if name.eq_ignore_ascii_case("ui-sans-serif") {
            Some(GenericFamily::UiSansSerif)
        } else if name.eq_ignore_ascii_case("ui-serif") {
            Some(GenericFamily::UiSerif)
        } else if name.eq_ignore_ascii_case("ui-monospace") {
            Some(GenericFamily::UiMonospace)
        } else if name.eq_ignore_ascii_case("ui-rounded") {
            Some(GenericFamily::UiRounded)
        } else {
            None
        }
    }

    /// Resolves a requested font family to a `parley` family stack, always
    /// appending `GenericFamily::SansSerif` as a fallback so bundled/loaded
    /// fonts stay reachable when the primary family lacks coverage.
    fn resolve_family_stack<'a>(&self, requested: Option<&'a str>) -> Vec<FontFamilyName<'a>> {
        let mut stack = Vec::with_capacity(2);
        if let Some(req) = requested {
            if let Some(generic) = Self::parse_generic_family(req) {
                stack.push(FontFamilyName::Generic(generic));
                if generic != GenericFamily::SansSerif {
                    stack.push(FontFamilyName::Generic(GenericFamily::SansSerif));
                }
                return stack;
            }
            if self.known_families.contains(req) {
                stack.push(FontFamilyName::Named(Cow::Borrowed(req)));
                stack.push(FontFamilyName::Generic(GenericFamily::SansSerif));
                return stack;
            }
        }
        stack.push(FontFamilyName::Generic(GenericFamily::SansSerif));
        stack
    }

    /// The primary family name a run shapes in, for `family_default_features` lookup.
    fn effective_family_name(&mut self, requested: Option<&str>) -> String {
        if let Some(req) = requested {
            if let Some(generic) = Self::parse_generic_family(req) {
                let first_id = self.font_cx.collection.generic_families(generic).next();
                if let Some(id) = first_id
                    && let Some(name) = self.font_cx.collection.family_name(id)
                {
                    return name.to_string();
                }
                return self.default_sans_family.clone();
            }
            if self.known_families.contains(req) {
                return req.to_string();
            }
        }
        self.default_sans_family.clone()
    }

    /// The OpenType feature list a run is shaped with: family defaults merged
    /// with run overrides.
    fn resolve_font_features(
        &self,
        family: &str,
        run_features: Option<&crate::api::FontFeatures>,
    ) -> Vec<ParleyFeature> {
        let defaults = self.family_default_features.get(family);
        let run = run_features.filter(|f| !f.is_empty());
        if defaults.is_none() && run.is_none() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some(defaults) = defaults {
            let overridden =
                |tag: &[u8; 4]| run.is_some_and(|r| r.as_slice().iter().any(|f| &f.tag == tag));
            for f in defaults.as_slice() {
                if !overridden(&f.tag) {
                    out.push(ParleyFeature::new(
                        Tag::new(&f.tag),
                        u16::try_from(f.value).unwrap_or(u16::MAX),
                    ));
                }
            }
        }
        if let Some(run) = run {
            for f in run.as_slice() {
                out.push(ParleyFeature::new(
                    Tag::new(&f.tag),
                    u16::try_from(f.value).unwrap_or(u16::MAX),
                ));
            }
        }
        out
    }

    /// Builds `parley::FontVariation` settings for a run, automatically
    /// injecting `opsz = logical_font_size` (optical sizing) unless the caller
    /// explicitly supplied an `opsz` axis setting.
    fn resolve_font_variations(
        logical_font_size: f32,
        variations: Option<&crate::api::FontVariations>,
    ) -> Vec<ParleyVariation> {
        let mut out = Vec::new();
        let has_explicit_opsz = variations.is_some_and(|v| v.contains_tag(b"opsz"));
        if !has_explicit_opsz && logical_font_size > 0.0 && logical_font_size.is_finite() {
            out.push(ParleyVariation::new(Tag::new(b"opsz"), logical_font_size));
        }
        if let Some(vars) = variations {
            for v in vars.as_slice() {
                out.push(ParleyVariation::new(Tag::new(&v.tag), v.value));
            }
        }
        out
    }

    /// Loads a font and invalidates all shaped state so existing text picks
    /// up the new coverage on its next prepare.
    ///
    /// Accepts TTF, OTF, TTC, WOFF, and WOFF2. WOFF/WOFF2 streams are detected
    /// by magic bytes and decompressed automatically before registration.
    ///
    /// Returns `true` if at least one valid face was loaded; malformed data is
    /// rejected and returns `false`, leaving all caches intact.
    pub fn load_font_data(&mut self, data: Vec<u8>) -> bool {
        let Some(opentype) = decompress_font_bytes(data) else {
            return false;
        };
        let is_color = has_color_font_table(&opentype);
        let blob = Blob::from(opentype);
        let blob_id = blob.id();
        let registered = self.font_cx.collection.register_fonts(blob, None);
        if registered.is_empty() {
            tracing::warn!("font data rejected by fontique (malformed or unsupported format)");
            return false;
        }
        let mut added_faces = 0usize;
        let mut family_ids = Vec::with_capacity(registered.len());
        for (fid, faces) in registered {
            family_ids.push(fid);
            if let Some(fam_name) = self.font_cx.collection.family_name(fid).map(str::to_owned) {
                for face in &faces {
                    self.face_family_names
                        .insert(FontId::new(blob_id, face.index()), fam_name.clone());
                }
            }
            added_faces += faces.len();
        }
        self.registered_face_count += added_faces;
        self.font_cx
            .collection
            .append_generic_families(GenericFamily::SansSerif, family_ids.iter().copied());
        if is_color {
            self.font_cx
                .collection
                .append_generic_families(GenericFamily::Emoji, family_ids.into_iter());
        }
        self.rebuild_known_families();
        self.clear_buffer_cache();
        self.font_generation += 1;
        tracing::info!(
            added_faces,
            generation = self.font_generation,
            "font loaded, shaped caches invalidated"
        );
        true
    }

    /// Rebuilds the known font families cache from the font collection.
    pub fn rebuild_known_families(&mut self) {
        self.known_families = Self::collect_known_families(&mut self.font_cx);
        Self::configure_generic_families(&mut self.font_cx, &self.known_families);
        self.default_sans_family = Self::resolve_default_sans_name(&mut self.font_cx);
        self.registered_face_count = Self::count_collection_faces(&mut self.font_cx);
    }

    /// Monotonic counter bumped on every successful
    /// [`load_font_data`](Self::load_font_data) call.
    pub fn font_generation(&self) -> u64 {
        self.font_generation
    }

    /// Takes the codepoints that shaped to `.notdef` since the last call —
    /// characters no loaded font covers.
    pub fn take_missing_coverage(&mut self) -> Vec<char> {
        if self.missing_coverage.is_empty() {
            return Vec::new();
        }
        std::mem::take(&mut self.missing_coverage)
            .into_iter()
            .collect()
    }

    /// Glyphs left out since the last [`take_skipped_glyphs`], left counted.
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
    pub(crate) fn degraded_glyphs(&self) -> usize {
        self.degraded_glyphs
    }

    /// Glyphs drawn since the last call from a raster smaller than their size
    /// on screen, stretched.
    pub(crate) fn take_degraded_glyphs(&mut self) -> usize {
        std::mem::take(&mut self.degraded_glyphs)
    }

    /// How many glyphs the renderer has turned into texels, as coverage or as
    /// a distance field, since it was made.
    pub fn glyphs_rasterized(&self) -> u64 {
        self.glyphs_rasterized
    }

    /// Records codepoints that shaped to `.notdef` (glyph id 0) and caches
    /// font family names for shaped faces.
    fn record_missing_coverage(&mut self, buffer: &TextBuffer) {
        let text = buffer.text.as_ref();
        let mut fonts_to_cache: Vec<parley::FontData> = Vec::new();
        for line in buffer.layout.lines() {
            for run in line.runs() {
                let fd = run.font();
                let fid = FontId::new(fd.data.id(), fd.index);
                if !self.face_family_names.contains_key(&fid) {
                    fonts_to_cache.push(fd.clone());
                }
                for cluster in run.clusters() {
                    if cluster.glyphs().any(|g| g.id == 0) {
                        let slice = text.get(cluster.text_range()).unwrap_or("");
                        for ch in slice.chars() {
                            if !is_coverage_exempt(ch) {
                                self.missing_coverage.insert(ch);
                            }
                        }
                    }
                }
            }
        }
        for fd in fonts_to_cache {
            self.cache_font_family_name(&fd);
        }
    }

    /// Ends the frame: runs it did not use are evicted, least recently used
    /// first, until their bytes fit the
    /// [unused budget](Self::set_unused_buffer_budget). Runs it used are kept.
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
    pub fn set_unused_buffer_budget(&mut self, bytes: u64) {
        self.unused_buffer_budget = bytes;
    }

    /// Returns buffer cache statistics for performance monitoring.
    pub fn buffer_cache_stats(&self) -> BufferCacheStats {
        BufferCacheStats {
            entries: self.buffer_cache.len(),
            bytes: self.buffer_cache.values().map(Stamped::bytes).sum(),
            ..self.cache_stats
        }
    }

    /// Clears the buffer cache.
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
        font_variations: Option<&crate::api::FontVariations>,
        direction: Option<crate::api::ResolvedDirection>,
        align: Option<PhysicalAlign>,
    ) -> TextBuffer {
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
            font_variations,
            direction,
        };
        let width = physical_width_bits(max_width, self.scale_factor);
        let key = run.key(self.scale_factor, width);
        self.shape_if_absent(&key, width, align, &run);
        let frame = self.current_frame;
        let Some(entry) = self.buffer_cache.get_mut(&key) else {
            return self.shape_uncached(&run, width, align);
        };
        entry.last_access_frame = frame;
        if entry.lay_out_at(width, align) {
            self.cache_stats.relayouts += 1;
        }
        entry.buffer.clone()
    }

    fn shape_if_absent(
        &mut self,
        key: &BufferCacheKey,
        width: LaidOutWidth,
        align: Option<PhysicalAlign>,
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
                buffer,
                laid_out_width: width,
                laid_out_align: align,
                measured: MeasureMemo::default(),
                last_access_frame: self.current_frame,
            },
        );
    }

    /// Builds and breaks a single `parley::Layout` for `text` + `spans`.
    fn build_layout_inner(
        &mut self,
        text: &str,
        spans: &[crate::api::StyledSpan],
        run: &RunSpec<'_>,
        max_advance: Option<f32>,
        align: Option<PhysicalAlign>,
    ) -> TextBuffer {
        let scale = self.scale_factor;
        let logical_font_size = drawable_size(run.font_size);
        let logical_line_height = drawable_size(run.line_height);
        let phys_metrics = shaping_metrics(run.font_size, run.line_height, scale);
        let shape_font_size = phys_metrics.font_size / scale;
        let shape_line_height = phys_metrics.line_height / scale;

        let base_family_name = self.effective_family_name(run.font_family);
        let base_family_stack = self.resolve_family_stack(run.font_family);
        let base_features = self.resolve_font_features(&base_family_name, run.font_features);
        let base_variations = Self::resolve_font_variations(logical_font_size, run.font_variations);
        let resolved = super::spans::resolve_spans(text, spans);

        // Pre-resolve per-span family stacks, features, and variations before
        // borrowing `self.font_cx` and `self.layout_cx` mutably for the builder.
        struct SpanPrepared<'a> {
            range: Range<usize>,
            style_index: usize,
            family_stack: Option<Vec<FontFamilyName<'a>>>,
            weight: Option<ParleyWeight>,
            style: Option<ParleyStyle>,
            font_size: Option<f32>,
            line_height: Option<f32>,
            letter_spacing: Option<f32>,
            features: Option<Vec<ParleyFeature>>,
            variations: Option<Vec<ParleyVariation>>,
            underline: bool,
            strikethrough: bool,
        }

        let mut prepared_spans: Vec<SpanPrepared<'_>> = Vec::new();
        if !resolved.is_empty() {
            for seg in &resolved.segments {
                let Some(span_style) = resolved.style_for(seg.style_index) else {
                    continue;
                };
                let family_stack = span_style.font_family.as_deref().map(|f| {
                    self.resolve_family_stack(Some(f))
                        .into_iter()
                        .map(|n| match n {
                            FontFamilyName::Named(c) => {
                                FontFamilyName::Named(Cow::Owned(c.into_owned()))
                            }
                            FontFamilyName::Generic(g) => FontFamilyName::Generic(g),
                        })
                        .collect()
                });
                let weight = span_style
                    .weight
                    .map(|w| ParleyWeight::new(f32::from(w.to_value())));
                let style = span_style.style.map(to_parley_style);
                let span_logical_size = span_style.font_size.map(drawable_size);
                let (font_size, line_height) = match span_logical_size {
                    Some(sz) => {
                        let lh = if logical_font_size > 0.0 {
                            logical_line_height * (sz / logical_font_size)
                        } else {
                            sz * 1.25
                        };
                        let m = shaping_metrics(sz, lh, scale);
                        (Some(m.font_size / scale), Some(m.line_height / scale))
                    }
                    None => (None, None),
                };
                let letter_spacing = span_style.letter_spacing;
                let features =
                    if span_style.font_features.is_some() || span_style.font_family.is_some() {
                        let eff_fam = self.effective_family_name(
                            span_style.font_family.as_deref().or(run.font_family),
                        );
                        let merged = crate::api::text_content::merge_font_features(
                            run.font_features,
                            span_style.font_features.as_ref(),
                        );
                        Some(self.resolve_font_features(&eff_fam, merged.as_deref()))
                    } else {
                        None
                    };
                let variations =
                    if span_style.font_variations.is_some() || span_logical_size.is_some() {
                        let merged = crate::api::text_content::merge_font_variations(
                            run.font_variations,
                            span_style.font_variations.as_ref(),
                        );
                        let eff_size = span_logical_size.unwrap_or(logical_font_size);
                        Some(Self::resolve_font_variations(eff_size, merged.as_deref()))
                    } else {
                        None
                    };
                prepared_spans.push(SpanPrepared {
                    range: seg.range.clone(),
                    style_index: seg.style_index,
                    family_stack,
                    weight,
                    style,
                    font_size,
                    line_height,
                    letter_spacing,
                    features,
                    variations,
                    underline: span_style.underline,
                    strikethrough: span_style.strikethrough,
                });
            }
        }

        let mut builder = self
            .layout_cx
            .ranged_builder(&mut self.font_cx, text, scale, false);

        builder.set_base_direction(match run.direction {
            None => BaseDirection::Auto,
            Some(crate::api::ResolvedDirection::Ltr) => BaseDirection::Ltr,
            Some(crate::api::ResolvedDirection::Rtl) => BaseDirection::Rtl,
        });

        builder.push_default(StyleProperty::Brush(0usize));
        builder.push_default(StyleProperty::FontFamily(FontFamily::List(Cow::Borrowed(
            &base_family_stack,
        ))));
        builder.push_default(StyleProperty::FontSize(shape_font_size));
        builder.push_default(StyleProperty::LineHeight(ParleyLineHeight::Absolute(
            shape_line_height,
        )));
        builder.push_default(StyleProperty::OverflowWrap(OverflowWrap::Normal));
        if let Some(lang) = self.parsed_locale {
            builder.push_default(StyleProperty::Locale(Some(lang)));
        }
        if let Some(w) = run.font_weight {
            builder.push_default(StyleProperty::FontWeight(ParleyWeight::new(f32::from(w))));
        }
        if let Some(st) = run.font_style {
            builder.push_default(StyleProperty::FontStyle(to_parley_style(st)));
        }
        if run.letter_spacing != 0.0 {
            builder.push_default(StyleProperty::LetterSpacing(run.letter_spacing));
        }
        if !base_features.is_empty() {
            builder.push_default(StyleProperty::FontFeatures(ParleyFeatures::List(
                Cow::Borrowed(&base_features),
            )));
        }
        if !base_variations.is_empty() {
            builder.push_default(StyleProperty::FontVariations(ParleyVariations::List(
                Cow::Borrowed(&base_variations),
            )));
        }

        for sp in &prepared_spans {
            builder.push(StyleProperty::Brush(sp.style_index), sp.range.clone());
            if let Some(ref stack) = sp.family_stack {
                builder.push(
                    StyleProperty::FontFamily(FontFamily::List(Cow::Borrowed(stack))),
                    sp.range.clone(),
                );
            }
            if let Some(w) = sp.weight {
                builder.push(StyleProperty::FontWeight(w), sp.range.clone());
            }
            if let Some(st) = sp.style {
                builder.push(StyleProperty::FontStyle(st), sp.range.clone());
            }
            if let Some(sz) = sp.font_size {
                builder.push(StyleProperty::FontSize(sz), sp.range.clone());
            }
            if let Some(lh) = sp.line_height {
                builder.push(
                    StyleProperty::LineHeight(ParleyLineHeight::Absolute(lh)),
                    sp.range.clone(),
                );
            }
            if let Some(ls) = sp.letter_spacing {
                builder.push(StyleProperty::LetterSpacing(ls), sp.range.clone());
            }
            if let Some(ref feats) = sp.features {
                builder.push(
                    StyleProperty::FontFeatures(ParleyFeatures::List(Cow::Borrowed(feats))),
                    sp.range.clone(),
                );
            }
            if let Some(ref vars) = sp.variations {
                builder.push(
                    StyleProperty::FontVariations(ParleyVariations::List(Cow::Borrowed(vars))),
                    sp.range.clone(),
                );
            }
            if sp.underline {
                builder.push(StyleProperty::Underline(true), sp.range.clone());
            }
            if sp.strikethrough {
                builder.push(StyleProperty::Strikethrough(true), sp.range.clone());
            }
        }

        let mut layout = builder.build(text);
        let parley_align = align.map_or(Alignment::Start, PhysicalAlign::to_parley);
        layout.set_alignment(parley_align, AlignmentOptions::default());
        layout.break_all_lines(max_advance);
        let approx_bytes = estimate_layout_bytes(text.len(), &layout);

        TextBuffer {
            text: Arc::from(text),
            layout,
            logical_font_size,
            logical_line_height,
            physical_font_size: phys_metrics.font_size,
            scale_factor: scale,
            max_width_phys: max_advance,
            align,
            direction: run.direction,
            approx_bytes,
        }
    }

    /// Shapes a run from scratch, applying ellipsizing if requested.
    fn shape_uncached(
        &mut self,
        run: &RunSpec<'_>,
        width: LaidOutWidth,
        align: Option<PhysicalAlign>,
    ) -> TextBuffer {
        let max_advance = width.map(f32::from_bits);
        let buffer = match (run.ellipsize.mode, max_advance) {
            (EllipsizeMode::End, Some(max_w)) if max_w.is_finite() => {
                self.shape_ellipsized_end(run, max_w, run.ellipsize.lines.max(1) as usize, align)
            }
            (EllipsizeMode::Middle, Some(max_w)) if max_w.is_finite() => {
                self.shape_ellipsized_middle(run, max_w, align)
            }
            _ => self.build_layout_inner(run.text, run.spans, run, max_advance, align),
        };
        self.record_missing_coverage(&buffer);
        buffer
    }

    /// Shapes `run` truncated at the end with `"…"` so at most `max_lines` fit
    /// within `max_w` physical pixels.
    fn shape_ellipsized_end(
        &mut self,
        run: &RunSpec<'_>,
        max_w: f32,
        max_lines: usize,
        align: Option<PhysicalAlign>,
    ) -> TextBuffer {
        let full = if max_lines == 1 {
            // Single-line ellipsis: first check unbounded width on the first paragraph.
            let single_line = self.build_layout_inner(run.text, run.spans, run, None, align);
            if single_line.layout.len() <= 1 && single_line.layout.width() <= max_w + 0.01 {
                if align.is_some() {
                    return self.build_layout_inner(run.text, run.spans, run, Some(max_w), align);
                }
                return single_line;
            }
            single_line
        } else {
            let wrapped = self.build_layout_inner(run.text, run.spans, run, Some(max_w), align);
            let overflows_width = wrapped
                .layout
                .lines()
                .any(|l| (l.metrics().advance - l.metrics().hanging_advance) > max_w + 0.01);
            if wrapped.layout.len() <= max_lines && !overflows_width {
                return wrapped;
            }
            wrapped
        };

        let target_idx = max_lines.saturating_sub(1);
        let Some(target_line) = full.layout.get(target_idx) else {
            return full;
        };
        let prefix_end = target_line.text_range().start;
        let line_slice_end = if max_lines == 1 {
            // Single-line ellipsis truncates up to the first hard line break.
            run.text[prefix_end..]
                .find(['\n', '\r'])
                .map_or(run.text.len(), |i| prefix_end + i)
        } else {
            // Multi-line capped wrap can pull characters from the remainder of
            // the paragraph up to the next hard break so the ellipsis fills the
            // last allowed line rather than leaving an awkward early break.
            run.text[prefix_end..]
                .find(['\n', '\r'])
                .map_or(run.text.len(), |i| prefix_end + i)
        };
        let tail_text = &run.text[prefix_end..line_slice_end];
        let mut boundaries: Vec<usize> = tail_text
            .grapheme_indices(true)
            .map(|(i, _)| prefix_end + i)
            .collect();
        boundaries.push(line_slice_end);

        // Binary search for the longest prefix + "…" that fits in `max_lines` and `max_w`.
        let mut lo = 0usize;
        let mut hi = boundaries.len().saturating_sub(1);
        let mut best_buf: Option<TextBuffer> = None;
        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            let cut = boundaries[mid];
            let mut candidate = String::with_capacity(cut + "…".len());
            candidate.push_str(&run.text[..cut]);
            candidate.push('…');
            let clamped_spans = clamp_spans_prefix(run.spans, cut);
            let break_w = if max_lines == 1 { None } else { Some(max_w) };
            let buf = self.build_layout_inner(&candidate, &clamped_spans, run, break_w, align);
            let fits = buf.layout.len() <= max_lines
                && buf
                    .layout
                    .lines()
                    .all(|l| (l.metrics().advance - l.metrics().hanging_advance) <= max_w + 0.01);
            if fits {
                best_buf = Some(buf);
                if mid == boundaries.len().saturating_sub(1) {
                    break;
                }
                lo = mid + 1;
            } else {
                if mid == 0 {
                    break;
                }
                hi = mid - 1;
            }
        }

        let mut result = best_buf.unwrap_or_else(|| {
            let mut candidate = String::with_capacity(prefix_end + "…".len());
            candidate.push_str(&run.text[..prefix_end]);
            candidate.push('…');
            let clamped_spans = clamp_spans_prefix(run.spans, prefix_end);
            self.build_layout_inner(&candidate, &clamped_spans, run, Some(max_w), align)
        });
        // Ensure alignment uses `max_w` even when single-line was measured unbounded.
        if max_lines == 1 && align.is_some() {
            let parley_align = align.map_or(Alignment::Start, PhysicalAlign::to_parley);
            result
                .layout
                .set_alignment(parley_align, AlignmentOptions::default());
            result.layout.break_all_lines(Some(max_w));
            result.max_width_phys = Some(max_w);
        }
        result
    }

    /// Shapes `run` truncated in the middle with `"…"` so a single line fits
    /// within `max_w` physical pixels.
    fn shape_ellipsized_middle(
        &mut self,
        run: &RunSpec<'_>,
        max_w: f32,
        align: Option<PhysicalAlign>,
    ) -> TextBuffer {
        let single_line = self.build_layout_inner(run.text, run.spans, run, None, align);
        if single_line.layout.len() <= 1 && single_line.layout.width() <= max_w + 0.01 {
            if align.is_some() {
                return self.build_layout_inner(run.text, run.spans, run, Some(max_w), align);
            }
            return single_line;
        }

        let line_end = run.text.find(['\n', '\r']).unwrap_or(run.text.len());
        let text = &run.text[..line_end];
        let mut boundaries: Vec<usize> = text.grapheme_indices(true).map(|(i, _)| i).collect();
        boundaries.push(text.len());
        let n_graphemes = boundaries.len().saturating_sub(1);

        let mut lo = 0usize;
        let mut hi = n_graphemes.saturating_sub(1);
        let mut best_buf: Option<TextBuffer> = None;

        while lo <= hi {
            let kept = lo + (hi - lo) / 2;
            let left_count = kept.div_ceil(2);
            let right_count = kept / 2;
            let left_end = boundaries[left_count];
            let right_start = boundaries[n_graphemes - right_count];
            let mut candidate =
                String::with_capacity(left_end + "…".len() + (text.len() - right_start));
            candidate.push_str(&text[..left_end]);
            candidate.push('…');
            candidate.push_str(&text[right_start..]);
            let remapped_spans = remap_spans_middle(run.spans, left_end, right_start, "…".len());
            let buf = self.build_layout_inner(&candidate, &remapped_spans, run, None, align);
            if buf.layout.width() <= max_w + 0.01 {
                best_buf = Some(buf);
                if kept == n_graphemes.saturating_sub(1) {
                    break;
                }
                lo = kept + 1;
            } else {
                if kept == 0 {
                    break;
                }
                hi = kept - 1;
            }
        }

        let mut result =
            best_buf.unwrap_or_else(|| self.build_layout_inner("…", &[], run, None, align));
        if align.is_some() {
            let parley_align = align.map_or(Alignment::Start, PhysicalAlign::to_parley);
            result
                .layout
                .set_alignment(parley_align, AlignmentOptions::default());
            result.layout.break_all_lines(Some(max_w));
            result.max_width_phys = Some(max_w);
        }
        result
    }

    /// Sets the display scale factor for HiDPI rendering.
    pub fn set_scale_factor(&mut self, scale: f32) {
        let new_scale = scale.max(0.001);
        if (new_scale - self.scale_factor).abs() > f32::EPSILON {
            self.clear_buffer_cache();
        }
        self.scale_factor = new_scale;
    }

    /// Returns the current display scale factor.
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Sets whether raster glyphs are fitted to the pixel grid.
    pub fn set_glyph_hinting(&mut self, hinting: GlyphHinting) {
        self.glyph_hinting = hinting;
    }

    /// Returns whether raster glyphs are fitted to the pixel grid.
    pub fn glyph_hinting(&self) -> GlyphHinting {
        self.glyph_hinting
    }

    /// Sets whether glyphs are drawn heavier than their outlines.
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
    fn glyph_key(&self, glyph: GlyphKey, ink: [f32; 4]) -> GlyphKey {
        let raster_px_per_em = glyph.font_size_px();
        let [r, g, b, _] = ink;
        glyph.with_dilation(self.glyph_dilation.px(raster_px_per_em, [r, g, b]))
    }

    /// Resolves a raster glyph into either the monochrome mask atlas or the
    /// RGBA color atlas, returning the device-pixel quad and its lane.
    fn raster_quad_routed(
        &mut self,
        atlas: &mut GlyphAtlas,
        color_atlas: Option<&mut ColorGlyphAtlas>,
        queue: &wgpu::Queue,
        font_data: &[u8],
        face_index: u32,
        normalized_coords: &[i16],
        placement: RasterPlacement,
        ink: [f32; 4],
    ) -> Option<RoutedQuad> {
        let key = self.glyph_key(placement.raster, ink);
        let resolved = self.resolve_glyph(
            atlas,
            color_atlas,
            queue,
            font_data,
            face_index,
            normalized_coords,
            key,
        )?;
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
    pub fn shape_buffer(&mut self, run: &TextRun<'_>) -> TextBuffer {
        let ellipsize = run
            .overflow
            .map_or(Ellipsize::NONE, Ellipsize::for_overflow);
        let align = run.align.map(|a| {
            PhysicalAlign::from_logical(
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
            run.font_variations,
            run.direction,
            align,
        )
    }

    /// Creates a new shaped text buffer for rendering.
    ///
    /// Font size and line height are in **logical pixels**. They are
    /// internally scaled for crisp rendering on HiDPI displays.
    pub fn create_buffer(&mut self, text: &str, font_size: f32, line_height: f32) -> TextBuffer {
        self.shape_buffer(&TextRun::new(text, font_size, line_height))
    }

    /// Creates a text buffer from a [`RichText`](crate::api::RichText) document
    /// (multiple styled spans with weights, styles, sizes, colors, features,
    /// and variable-font axes).
    pub fn create_buffer_rich(
        &mut self,
        rich: &crate::api::RichText,
        font_size: f32,
        line_height: f32,
    ) -> TextBuffer {
        let (text, spans) = rich.to_text_and_spans();
        self.create_buffer_with_spans(&text, &spans, font_size, line_height, None)
    }

    /// Creates a cached text buffer shaped with byte-range
    /// [`StyledSpan`](crate::api::StyledSpan) overrides and optional wrap width
    /// (all dimensions in logical pixels).
    pub fn create_buffer_with_spans(
        &mut self,
        text: &str,
        spans: &[crate::api::StyledSpan],
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
    ) -> TextBuffer {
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
            None,
        )
    }

    /// Creates a text buffer with specified width for wrapping (in logical pixels).
    pub fn create_buffer_with_width(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        width: f32,
    ) -> TextBuffer {
        self.shape_buffer(&TextRun::new(text, font_size, line_height).max_width(width))
    }

    /// Replaces the text content of an existing buffer, preserving its metrics,
    /// width, alignment, and base direction.
    pub fn set_buffer_text(&mut self, buffer: &mut TextBuffer, text: &str) {
        let max_width = buffer.max_width_phys.map(|w| w / buffer.scale_factor);
        let run = RunSpec {
            text,
            spans: &[],
            font_size: buffer.logical_font_size,
            line_height: buffer.logical_line_height,
            letter_spacing: 0.0,
            font_family: None,
            font_weight: None,
            font_style: None,
            ellipsize: Ellipsize::NONE,
            font_features: None,
            font_variations: None,
            direction: buffer.direction,
        };
        let width = physical_width_bits(max_width, self.scale_factor);
        *buffer = self.shape_uncached(&run, width, buffer.align);
    }

    /// Creates a text buffer with middle truncation (`"…"`) for long text.
    ///
    /// All dimensions are in **logical pixels**.
    pub fn create_buffer_with_middle_truncation(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: f32,
    ) -> (TextBuffer, String) {
        let buffer = self.shape_buffer(
            &TextRun::new(text, font_size, line_height)
                .max_width(max_width)
                .overflow(crate::api::TextOverflow::MiddleEllipsis),
        );
        (buffer, text.to_string())
    }
}

// =============================================================================
// TextMeasurer Implementation
// =============================================================================

impl TextMeasurer for TextRenderer {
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
            font_variations: None,
            direction: None,
        };
        let scale = self.scale_factor;
        let width = physical_width_bits(max_width, scale);
        let key = run.key(scale, width);
        self.shape_if_absent(&key, width, None, &run);
        let frame = self.current_frame;
        let Some(entry) = self.buffer_cache.get_mut(&key) else {
            let buffer = self.shape_uncached(&run, width, None);
            return measure_buffer(&buffer);
        };
        entry.last_access_frame = frame;
        if let Some(size) = entry.measured.get(width) {
            return size;
        }
        if entry.lay_out_at(width, entry.laid_out_align) {
            self.cache_stats.relayouts += 1;
        }
        let size = measure_buffer(&entry.buffer);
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

/// Converts Lumina's `FontStyle` to `parley::FontStyle`.
fn to_parley_style(style: crate::api::FontStyle) -> ParleyStyle {
    match style {
        crate::api::FontStyle::Normal => ParleyStyle::Normal,
        crate::api::FontStyle::Italic => ParleyStyle::Italic,
        crate::api::FontStyle::Oblique => ParleyStyle::Oblique(None),
    }
}

/// Decompresses WOFF1/WOFF2 font streams into raw SFNT bytes, passing TTF/OTF/TTC through.
fn decompress_font_bytes(data: Vec<u8>) -> Option<Vec<u8>> {
    let decompressed = if data.starts_with(b"wOF2") {
        wuff::decompress_woff2(&data)
    } else if data.starts_with(b"wOFF") {
        wuff::decompress_woff1(&data)
    } else {
        Ok(data)
    };
    match decompressed {
        Ok(opentype) => Some(opentype),
        Err(error) => {
            tracing::warn!(%error, "WOFF decompression failed; font rejected");
            None
        }
    }
}

/// Returns `true` if any face in `opentype` carries a color glyph table
/// (`COLR`, `CBDT`, `sbix`, or `SVG `).
fn has_color_font_table(opentype: &[u8]) -> bool {
    let mut index = 0usize;
    while let Some(face) = swash::FontRef::from_index(opentype, index) {
        if face.table(swash::Tag::from_be_bytes(*b"COLR")).is_some()
            || face.table(swash::Tag::from_be_bytes(*b"CBDT")).is_some()
            || face.table(swash::Tag::from_be_bytes(*b"sbix")).is_some()
            || face.table(swash::Tag::from_be_bytes(*b"SVG ")).is_some()
        {
            return true;
        }
        index += 1;
        if index >= 64 {
            break;
        }
    }
    false
}

/// Clamps styled spans to the prefix `0..cut`.
fn clamp_spans_prefix(spans: &[crate::api::StyledSpan], cut: usize) -> Vec<crate::api::StyledSpan> {
    spans
        .iter()
        .filter_map(|span| {
            let start = span.range.start.min(cut);
            let end = span.range.end.min(cut);
            (start < end).then(|| crate::api::StyledSpan {
                range: start..end,
                style: span.style.clone(),
            })
        })
        .collect()
}

/// Remaps styled spans around a middle ellipsis removing `left_end..right_start`
/// and inserting `ellipsis_len` bytes at `left_end`.
fn remap_spans_middle(
    spans: &[crate::api::StyledSpan],
    left_end: usize,
    right_start: usize,
    ellipsis_len: usize,
) -> Vec<crate::api::StyledSpan> {
    let mut out = Vec::new();
    for span in spans {
        if span.range.start < left_end {
            let start = span.range.start;
            let end = span.range.end.min(left_end);
            if start < end {
                out.push(crate::api::StyledSpan {
                    range: start..end,
                    style: span.style.clone(),
                });
            }
        }
        if span.range.end > right_start {
            let start = left_end + ellipsis_len + span.range.start.saturating_sub(right_start);
            let end = left_end + ellipsis_len + (span.range.end - right_start);
            if start < end {
                out.push(crate::api::StyledSpan {
                    range: start..end,
                    style: span.style.clone(),
                });
            }
        }
    }
    out
}

/// Places a positioned glyph from a `parley` run onto the physical pixel grid.
#[allow(clippy::too_many_arguments)]
fn place_on_grid(
    font_id: FontId,
    glyph_id: u16,
    font_size_px: f32,
    glyph_x: f32,
    glyph_y: f32,
    origin: [f32; 2],
    spacing_offset: f32,
    scale: f32,
    flags: GlyphKeyFlags,
    variations_hash: u64,
    hinting: GlyphHinting,
) -> RasterPlacement {
    let physical = on_pixel_grid(
        font_id,
        glyph_id,
        font_size_px,
        glyph_x + (origin[0] + spacing_offset) * scale,
        glyph_y + origin[1] * scale,
        flags,
        variations_hash,
    );
    RasterPlacement::on_grid(physical, hinting)
}
