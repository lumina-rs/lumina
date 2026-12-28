//! Text instance caching for GPU text rendering.
//!
//! Caches `Vec<TextInstance>` and `Vec<StyledTextInstance>` output from
//! `prepare_buffer_with_options()` / `prepare_buffer_styled()`, keyed by a content
//! hash of the text and its styling parameters. On cache hit, cached instances
//! are reused with a position delta applied, skipping the expensive glyph
//! iteration and atlas lookup path entirely.
//!
//! # Invalidation
//!
//! Cached instances store UV coordinates into the glyph atlas. When the atlas
//! evicts shelves, these UVs may name another glyph's texels. Each cache entry
//! records the atlas generation at creation time; mismatches trigger
//! regeneration. Growth keeps every UV, which is in texels.
//!
//! # Residency
//!
//! A hit draws glyphs without looking them up in the atlas, so the atlas
//! cannot see that the frame uses them. Each entry carries the
//! [`AtlasRows`] its glyphs sit on; a caller drawing a hit keeps those rows in
//! the atlas first, or a full atlas may evict them and write another glyph
//! over texels the same frame samples. Only complete runs are cached: a run
//! that lost glyphs to a full atlas must try again, and report the loss, the
//! next frame.
//!
//! # Fidelity
//!
//! A hit also skips the place a stretched glyph is counted, and a frame
//! reports what it drew approximately every time it draws it. Each entry
//! carries how many of its glyphs are stretched, for the caller drawing a hit
//! to report.
//!
//! Entries also record the text renderer's font generation. Loading a font at
//! runtime bumps it, which invalidates every entry shaped before the load —
//! glyphs that previously fell back (or shaped to `.notdef`) may now resolve
//! against the new font.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use crate::backend::buffers::{GlyphLayer, StyledTextInstance, TextInstance};
use crate::cache_budget::{Stamped, evict_unused};
use crate::text::SCREEN_GLYPHS;
use crate::text::shelf_packer::AtlasRows;

/// Bytes of instances kept for runs the last frame did not draw: a screen of
/// glyphs at the larger cost per glyph, the styled one, an instance for each
/// layer it paints.
const UNUSED_INSTANCE_BUDGET: u64 = (SCREEN_GLYPHS
    * GlyphLayer::PAINT_ORDER.len()
    * std::mem::size_of::<StyledTextInstance>()) as u64;

/// Cached text instances — either plain or styled.
#[derive(Debug, Clone)]
pub(crate) enum CachedInstances {
    /// Plain text glyphs (no outline/shadow effects).
    Plain(Vec<TextInstance>),
    /// Styled text glyphs with outline and/or shadow effects.
    Styled(Vec<StyledTextInstance>),
}

impl CachedInstances {
    /// Bytes of the glyph instances.
    fn bytes(&self) -> usize {
        match self {
            Self::Plain(instances) => std::mem::size_of_val(instances.as_slice()),
            Self::Styled(instances) => std::mem::size_of_val(instances.as_slice()),
        }
    }

    /// The atlas `(page, row)` shelves the glyphs sit on: a plain glyph's own
    /// UV rectangle, a styled glyph's bounds (its UV rectangle is widened for
    /// the outline and shadow).
    fn atlas_rows(&self) -> AtlasRows {
        match self {
            Self::Plain(instances) => {
                AtlasRows::of(instances.iter().map(|glyph| (glyph.page(), glyph.uv())))
            }
            Self::Styled(instances) => AtlasRows::of(
                instances
                    .iter()
                    .map(|glyph| (glyph.page(), glyph.glyph_uv_bounds())),
            ),
        }
    }
}

/// A single cache entry storing generated text instances.
#[derive(Debug, Clone)]
struct TextInstanceCacheEntry {
    /// The generated mask/styled glyph instances.
    instances: CachedInstances,
    /// The generated RGBA color glyph instances (empty for runs without color emoji).
    color_instances: Vec<TextInstance>,
    /// Position at which instances were generated (for delta computation).
    base_position: [f32; 2],
    /// The mask atlas rows the glyphs sit on, kept resident on every hit.
    rows: AtlasRows,
    /// The color atlas rows the color glyphs sit on, kept resident on every hit.
    color_rows: AtlasRows,
    /// How many of the glyphs are drawn stretched from a smaller raster,
    /// reported on every hit.
    degraded_glyphs: usize,
    /// Mask atlas generation when instances were created.
    atlas_generation: u64,
    /// Color atlas generation when instances were created.
    color_atlas_generation: u64,
    /// Text renderer font generation when instances were created.
    font_generation: u64,
    /// Last frame this entry was accessed.
    last_access_frame: u64,
}

impl Stamped for TextInstanceCacheEntry {
    fn last_used(&self) -> u64 {
        self.last_access_frame
    }

    /// The instances and the entry's slot in the map; the rows are a few
    /// shelves' offsets, left out.
    fn bytes(&self) -> u64 {
        (std::mem::size_of::<(u64, Self)>()
            + self.instances.bytes()
            + std::mem::size_of_val(self.color_instances.as_slice())) as u64
    }
}

/// A run the cache holds, as a hit returns it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CachedRun<'a> {
    /// The run's mask/styled glyph instances.
    pub instances: &'a CachedInstances,
    /// The run's color glyph instances (empty when the run has no color glyphs).
    pub color_instances: &'a [TextInstance],
    /// The position the instances were made at.
    pub base_position: [f32; 2],
    /// The mask atlas rows a caller drawing the run must keep resident.
    pub rows: &'a AtlasRows,
    /// The color atlas rows a caller drawing the run must keep resident.
    pub color_rows: &'a AtlasRows,
    /// How many of the run's glyphs are drawn stretched from a smaller
    /// raster, for a caller drawing the run to report.
    pub degraded_glyphs: usize,
}

/// Per-frame cache statistics.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct TextInstanceCacheStats {
    /// Cache hits this frame.
    pub hits: u64,
    /// Cache misses this frame.
    pub misses: u64,
    /// Misses due to atlas generation change (stale UVs) or font generation
    /// change (glyph selection may differ after a font load).
    pub stale_misses: u64,
    /// Total entries in the cache.
    pub entries: usize,
}

/// Cache for text instance generation results.
///
/// Keyed by content hash (a hash of all fields that affect the generated
/// `TextInstance` values — text content, font parameters, color, etc.).
/// Position is excluded from the hash and handled via delta adjustment.
///
/// Runs a frame draws are kept however many there are; runs it did not draw
/// are held to [`UNUSED_INSTANCE_BUDGET`] (see [`cache_budget`]).
///
/// [`cache_budget`]: crate::cache_budget
#[derive(Debug)]
pub(crate) struct TextInstanceCache {
    entries: HashMap<u64, TextInstanceCacheEntry>,
    /// Bytes kept for runs the last frame did not draw.
    unused_budget: u64,
    current_frame: u64,
    frame_hits: u64,
    frame_misses: u64,
    frame_stale_misses: u64,
}

impl TextInstanceCache {
    /// Creates a new empty cache.
    pub fn new() -> Self {
        Self::with_unused_budget(UNUSED_INSTANCE_BUDGET)
    }

    fn with_unused_budget(unused_budget: u64) -> Self {
        Self {
            entries: HashMap::new(),
            unused_budget,
            current_frame: 0,
            frame_hits: 0,
            frame_misses: 0,
            frame_stale_misses: 0,
        }
    }

    /// Starts the next frame: runs the frame that ended did not draw are
    /// evicted, least recently drawn first, until their bytes fit the budget,
    /// and the per-frame stats reset.
    pub fn advance_frame(&mut self) {
        evict_unused(&mut self.entries, self.current_frame, self.unused_budget);
        self.current_frame += 1;
        self.frame_hits = 0;
        self.frame_misses = 0;
        self.frame_stale_misses = 0;
    }

    /// Looks up a cached run by content hash.
    ///
    /// Returns `None` if:
    /// - No entry exists for this hash
    /// - The atlas generation doesn't match (UVs are stale)
    /// - The font generation doesn't match (instances were shaped before a
    ///   font load and glyph selection may have changed)
    pub fn get(
        &mut self,
        content_hash: u64,
        atlas_generation: u64,
        color_atlas_generation: u64,
        font_generation: u64,
    ) -> Option<CachedRun<'_>> {
        // Check generations first to decide hit vs stale
        let generations_match = self.entries.get(&content_hash).is_some_and(|e| {
            e.atlas_generation == atlas_generation
                && e.color_atlas_generation == color_atlas_generation
                && e.font_generation == font_generation
        });

        if !generations_match {
            // Remove stale entry if it exists (generation mismatch) or no entry
            if self.entries.remove(&content_hash).is_some() {
                tracing::trace!(
                    hash = content_hash,
                    "text cache miss: atlas or font generation changed (stale)"
                );
                self.frame_stale_misses += 1;
            } else {
                tracing::trace!(hash = content_hash, "text cache miss: no entry");
            }
            self.frame_misses += 1;
            return None;
        }

        // Generations match — update LRU and return
        let current_frame = self.current_frame;
        if let Some(entry) = self.entries.get_mut(&content_hash) {
            entry.last_access_frame = current_frame;
            self.frame_hits += 1;
            Some(CachedRun {
                instances: &entry.instances,
                color_instances: &entry.color_instances,
                base_position: entry.base_position,
                rows: &entry.rows,
                color_rows: &entry.color_rows,
                degraded_glyphs: entry.degraded_glyphs,
            })
        } else {
            self.frame_misses += 1;
            None
        }
    }

    /// Inserts generated instances into the cache: a complete run, every
    /// glyph of it in the atlas, `degraded_glyphs` of them drawn stretched.
    #[allow(clippy::too_many_arguments)]
    pub fn insert(
        &mut self,
        content_hash: u64,
        instances: CachedInstances,
        color_instances: Vec<TextInstance>,
        base_position: [f32; 2],
        atlas_generation: u64,
        color_atlas_generation: u64,
        font_generation: u64,
        degraded_glyphs: usize,
    ) {
        let color_rows = AtlasRows::of(
            color_instances
                .iter()
                .map(|glyph| (glyph.page(), glyph.uv())),
        );
        self.entries.insert(
            content_hash,
            TextInstanceCacheEntry {
                rows: instances.atlas_rows(),
                color_rows,
                instances,
                color_instances,
                base_position,
                degraded_glyphs,
                atlas_generation,
                color_atlas_generation,
                font_generation,
                last_access_frame: self.current_frame,
            },
        );
    }

    /// Returns per-frame statistics.
    pub fn frame_stats(&self) -> TextInstanceCacheStats {
        TextInstanceCacheStats {
            hits: self.frame_hits,
            misses: self.frame_misses,
            stale_misses: self.frame_stale_misses,
            entries: self.entries.len(),
        }
    }
}

/// Parameters for computing a text instance content hash.
///
/// Contains all fields that affect the generated `TextInstance` values.
/// Excludes z_index and text_scale (applied post-generation), clip_bounds
/// (used for scissor, not instance data), and vibrant config (rendering-only).
/// Position is handled via delta, except for its subpixel phase: instances
/// prepared on a different quarter of a physical pixel are drawn from
/// different rasters, so [`x_phase`](Self::x_phase) is part of the key.
pub(crate) struct ContentHashParams<'a> {
    pub content: &'a str,
    pub spans: &'a [crate::api::StyledSpan],
    /// Quarter-pixel phase of the snapped origin (`SnappedOrigin::x_phase`).
    pub x_phase: u8,
    pub font_size: f32,
    pub line_height: f32,
    pub max_width: Option<f32>,
    pub color: [f32; 4],
    pub font_family: Option<&'a str>,
    pub font_weight: Option<u16>,
    pub font_style: Option<crate::api::FontStyle>,
    pub font_features: Option<&'a crate::api::FontFeatures>,
    pub font_variations: Option<&'a crate::api::FontVariations>,
    pub letter_spacing: f32,
    pub overflow: crate::api::TextOverflow,
    pub scale_factor: f32,
    /// The renderer's hinting: a hinted and an unhinted raster of one glyph
    /// are different pixels.
    pub hinting: crate::text::GlyphHinting,
    /// The renderer's dilation: a thickened and a plain raster of one glyph
    /// are different pixels.
    pub dilation: crate::text::GlyphDilation,
    pub style: Option<&'a crate::text::TextStyle>,
    /// Explicit paragraph base direction (None = auto).
    pub direction: Option<crate::api::ResolvedDirection>,
    /// Physical horizontal alignment applied inside the buffer.
    pub buffer_align: Option<crate::text::PhysicalAlign>,
}

/// Computes a content hash from all fields that affect generated text instances.
pub(crate) fn compute_content_hash(params: &ContentHashParams<'_>) -> u64 {
    let ContentHashParams {
        content,
        spans,
        x_phase,
        font_size,
        line_height,
        max_width,
        color,
        font_family,
        font_weight,
        font_style,
        font_features,
        font_variations,
        letter_spacing,
        overflow,
        scale_factor,
        hinting,
        dilation,
        style,
        direction,
        buffer_align,
    } = params;
    let mut hasher = crate::hash::FastHasher::default();

    content.hash(&mut hasher);
    crate::api::text_content::hash_styled_spans(spans, &mut hasher);
    x_phase.hash(&mut hasher);
    font_size.to_bits().hash(&mut hasher);
    line_height.to_bits().hash(&mut hasher);
    max_width.map(|w| w.to_bits()).hash(&mut hasher);
    scale_factor.to_bits().hash(&mut hasher);
    hinting.hash(&mut hasher);
    dilation.hash(&mut hasher);

    // Color as bits
    for c in color {
        c.to_bits().hash(&mut hasher);
    }

    // Font selection
    font_family.hash(&mut hasher);
    font_weight.hash(&mut hasher);
    font_style.map(|s| s as u8).hash(&mut hasher);

    font_features.hash(&mut hasher);
    font_variations.hash(&mut hasher);

    letter_spacing.to_bits().hash(&mut hasher);
    std::mem::discriminant(overflow).hash(&mut hasher);
    overflow.max_lines().hash(&mut hasher);
    direction.hash(&mut hasher);
    buffer_align.map(|a| a as u8).hash(&mut hasher);

    // Styled text parameters
    if let Some(s) = style {
        1u8.hash(&mut hasher);
        for c in &s.fill {
            c.to_bits().hash(&mut hasher);
        }
        for c in &s.outline_color {
            c.to_bits().hash(&mut hasher);
        }
        s.outline_width.to_bits().hash(&mut hasher);
        for c in &s.shadow_color {
            c.to_bits().hash(&mut hasher);
        }
        for o in &s.shadow_offset {
            o.to_bits().hash(&mut hasher);
        }
        s.shadow_blur.to_bits().hash(&mut hasher);
        s.letter_spacing.to_bits().hash(&mut hasher);
        // Transform affects glyph positions
        s.transform.skew.to_bits().hash(&mut hasher);
        s.transform.rotation.to_bits().hash(&mut hasher);
        s.transform.scale.0.to_bits().hash(&mut hasher);
        s.transform.scale.1.to_bits().hash(&mut hasher);
        s.transform
            .origin
            .map(|(x, y)| (x.to_bits(), y.to_bits()))
            .hash(&mut hasher);
    } else {
        0u8.hash(&mut hasher);
    }

    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{FontStyle, TextOverflow};
    use crate::backend::buffers::TextInstance;

    fn make_test_instance(x: f32, y: f32) -> TextInstance {
        TextInstance::new([x, y], [10.0, 12.0], [0.1, 0.2, 0.3, 0.4], [1.0; 4])
    }

    fn base_params() -> ContentHashParams<'static> {
        ContentHashParams {
            content: "Hello",
            spans: &[],
            x_phase: 0,
            font_size: 16.0,
            line_height: 24.0,
            max_width: None,
            color: [1.0, 1.0, 1.0, 1.0],
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            font_variations: None,
            letter_spacing: 0.0,
            overflow: TextOverflow::Clip,
            scale_factor: 1.0,
            hinting: crate::text::GlyphHinting::Hinted,
            dilation: crate::text::GlyphDilation::Undilated,
            style: None,
            direction: None,
            buffer_align: None,
        }
    }

    fn base_hash() -> u64 {
        compute_content_hash(&base_params())
    }

    // =========================================================================
    // Content Hash Tests
    // =========================================================================

    #[test]
    fn content_hash_deterministic() {
        let h1 = base_hash();
        let h2 = base_hash();
        assert_eq!(h1, h2, "Same inputs must produce same hash");
    }

    #[test]
    fn content_hash_x_phase_change() {
        let h1 = base_hash();
        let h2 = compute_content_hash(&ContentHashParams {
            x_phase: 1,
            ..base_params()
        });
        assert_ne!(
            h1, h2,
            "A different subpixel phase is drawn from different rasters"
        );
    }

    #[test]
    fn content_hash_text_change() {
        let h1 = base_hash();
        let h2 = compute_content_hash(&ContentHashParams {
            content: "World",
            ..base_params()
        });
        assert_ne!(h1, h2, "Different text must produce different hash");
    }

    #[test]
    fn content_hash_font_size_change() {
        let h1 = base_hash();
        let h2 = compute_content_hash(&ContentHashParams {
            font_size: 20.0,
            ..base_params()
        });
        assert_ne!(h1, h2, "Different font_size must produce different hash");
    }

    #[test]
    fn content_hash_color_change() {
        let h1 = base_hash();
        let h2 = compute_content_hash(&ContentHashParams {
            color: [1.0, 0.0, 0.0, 1.0],
            ..base_params()
        });
        assert_ne!(h1, h2, "Different color must produce different hash");
    }

    #[test]
    fn content_hash_font_family_change() {
        let h1 = base_hash();
        let h2 = compute_content_hash(&ContentHashParams {
            font_family: Some("Roboto"),
            ..base_params()
        });
        assert_ne!(h1, h2, "Different font_family must produce different hash");
    }

    #[test]
    fn content_hash_font_weight_change() {
        let h1 = base_hash();
        let h2 = compute_content_hash(&ContentHashParams {
            font_weight: Some(700),
            ..base_params()
        });
        assert_ne!(h1, h2, "Different font_weight must produce different hash");
    }

    #[test]
    fn content_hash_font_style_change() {
        let h1 = base_hash();
        let h2 = compute_content_hash(&ContentHashParams {
            font_style: Some(FontStyle::Italic),
            ..base_params()
        });
        assert_ne!(h1, h2, "Different font_style must produce different hash");
    }

    #[test]
    fn content_hash_letter_spacing_change() {
        let h1 = base_hash();
        let h2 = compute_content_hash(&ContentHashParams {
            letter_spacing: 2.0,
            ..base_params()
        });
        assert_ne!(
            h1, h2,
            "Different letter_spacing must produce different hash"
        );
    }

    #[test]
    fn content_hash_overflow_change() {
        let h1 = base_hash();
        let h2 = compute_content_hash(&ContentHashParams {
            overflow: TextOverflow::Ellipsis,
            ..base_params()
        });
        assert_ne!(h1, h2, "Different overflow must produce different hash");
    }

    #[test]
    fn content_hash_max_width_change() {
        let h1 = base_hash();
        let h2 = compute_content_hash(&ContentHashParams {
            max_width: Some(200.0),
            ..base_params()
        });
        assert_ne!(h1, h2, "Different max_width must produce different hash");
    }

    #[test]
    fn content_hash_scale_factor_change() {
        let h1 = base_hash();
        let h2 = compute_content_hash(&ContentHashParams {
            scale_factor: 2.0,
            ..base_params()
        });
        assert_ne!(h1, h2, "Different scale_factor must produce different hash");
    }

    #[test]
    fn content_hash_hinting_change() {
        let h1 = base_hash();
        let h2 = compute_content_hash(&ContentHashParams {
            hinting: crate::text::GlyphHinting::Unhinted,
            ..base_params()
        });
        assert_ne!(h1, h2, "An unhinted run is drawn from different rasters");
    }

    #[test]
    fn content_hash_dilation_change() {
        let h1 = base_hash();
        let h2 = compute_content_hash(&ContentHashParams {
            dilation: crate::text::GlyphDilation::ByInkAndSize,
            ..base_params()
        });
        assert_ne!(h1, h2, "A thickened run is drawn from different rasters");
    }

    #[test]
    fn content_hash_style_change() {
        let h1 = base_hash();
        let style = crate::text::TextStyle::new().outline([0.0, 0.0, 0.0, 1.0], 2.0);
        let h2 = compute_content_hash(&ContentHashParams {
            style: Some(&style),
            ..base_params()
        });
        assert_ne!(h1, h2, "Styled vs unstyled must produce different hash");
    }

    #[test]
    fn content_hash_line_height_change() {
        let h1 = base_hash();
        let h2 = compute_content_hash(&ContentHashParams {
            line_height: 30.0,
            ..base_params()
        });
        assert_ne!(h1, h2, "Different line_height must produce different hash");
    }

    // =========================================================================
    // Cache Get/Insert Tests
    // =========================================================================

    #[test]
    fn cache_hit_returns_instances() {
        let mut cache = TextInstanceCache::new();
        let instances = vec![make_test_instance(100.0, 200.0)];
        let hash = 42;
        let atlas_gen = 0;

        cache.insert(
            hash,
            CachedInstances::Plain(instances.clone()),
            Vec::new(),
            [100.0, 200.0],
            atlas_gen,
            0,
            0,
            0,
        );

        let result = cache.get(hash, atlas_gen, 0, 0);
        assert!(result.is_some());
        let run = result.unwrap();
        assert_eq!(run.base_position, [100.0, 200.0]);
        assert!(run.color_instances.is_empty());
        match run.instances {
            CachedInstances::Plain(insts) => assert_eq!(insts.len(), 1),
            CachedInstances::Styled(_) => panic!("Expected plain instances"),
        }
    }

    #[test]
    fn cache_miss_returns_none() {
        let mut cache = TextInstanceCache::new();
        assert!(cache.get(42, 0, 0, 0).is_none());
    }

    #[test]
    fn cache_atlas_invalidation() {
        let mut cache = TextInstanceCache::new();
        let instances = vec![make_test_instance(0.0, 0.0)];
        cache.insert(
            42,
            CachedInstances::Plain(instances),
            Vec::new(),
            [0.0, 0.0],
            0,
            0,
            0,
            0,
        );

        // Same atlas generation → hit
        assert!(cache.get(42, 0, 0, 0).is_some());
        // Different atlas generation → miss (and entry removed)
        assert!(cache.get(42, 1, 0, 0).is_none());
        // Entry was removed, so another lookup also misses
        assert!(cache.get(42, 0, 0, 0).is_none());
    }

    #[test]
    fn cache_color_atlas_invalidation() {
        let mut cache = TextInstanceCache::new();
        let color = vec![make_test_instance(10.0, 20.0)];
        cache.insert(
            42,
            CachedInstances::Plain(Vec::new()),
            color,
            [0.0, 0.0],
            0,
            0,
            0,
            0,
        );

        assert_eq!(cache.get(42, 0, 0, 0).unwrap().color_instances.len(), 1);
        assert!(cache.get(42, 0, 1, 0).is_none());
        assert_eq!(cache.frame_stats().stale_misses, 1);
    }

    #[test]
    fn cache_font_generation_invalidation() {
        let mut cache = TextInstanceCache::new();
        let instances = vec![make_test_instance(0.0, 0.0)];
        cache.insert(
            42,
            CachedInstances::Plain(instances),
            Vec::new(),
            [0.0, 0.0],
            0,
            0,
            0,
            0,
        );

        // Same font generation → hit
        assert!(cache.get(42, 0, 0, 0).is_some());
        // Font loaded since the entry was shaped → stale miss (entry removed)
        assert!(cache.get(42, 0, 0, 1).is_none());
        assert_eq!(cache.frame_stats().stale_misses, 1);
        // Entry was removed, so another lookup also misses
        assert!(cache.get(42, 0, 0, 1).is_none());
    }

    #[test]
    fn cache_position_delta() {
        let mut cache = TextInstanceCache::new();
        let instances = vec![
            make_test_instance(110.0, 205.0),
            make_test_instance(120.0, 205.0),
        ];
        cache.insert(
            42,
            CachedInstances::Plain(instances),
            Vec::new(),
            [100.0, 200.0],
            0,
            0,
            0,
            0,
        );

        let run = cache.get(42, 0, 0, 0).unwrap();
        let base_pos = run.base_position;
        let new_pos = [150.0, 300.0];
        let delta = [new_pos[0] - base_pos[0], new_pos[1] - base_pos[1]];

        match run.instances {
            CachedInstances::Plain(insts) => {
                let adjusted: Vec<_> = insts
                    .iter()
                    .map(|inst| {
                        let mut out = *inst;
                        out.translate(delta);
                        out
                    })
                    .collect();
                // Original was at (110, 205), delta is (50, 100)
                assert!((adjusted[0].position()[0] - 160.0).abs() < f32::EPSILON);
                assert!((adjusted[0].position()[1] - 305.0).abs() < f32::EPSILON);
                assert!((adjusted[1].position()[0] - 170.0).abs() < f32::EPSILON);
                assert!((adjusted[1].position()[1] - 305.0).abs() < f32::EPSILON);
            }
            CachedInstances::Styled(_) => panic!("Expected plain instances"),
        }
    }

    /// The bytes of a cached run of one plain glyph.
    fn one_glyph_run_bytes() -> u64 {
        (std::mem::size_of::<(u64, TextInstanceCacheEntry)>() + std::mem::size_of::<TextInstance>())
            as u64
    }

    fn insert_one_glyph_run(cache: &mut TextInstanceCache, hash: u64) {
        let instances = CachedInstances::Plain(vec![make_test_instance(0.0, 0.0)]);
        cache.insert(hash, instances, Vec::new(), [0.0, 0.0], 0, 0, 0, 0);
    }

    #[test]
    fn a_frame_keeps_every_run_it_draws_however_many() {
        let mut cache = TextInstanceCache::with_unused_budget(0);
        let runs = 600;
        for hash in 0..runs {
            insert_one_glyph_run(&mut cache, hash);
        }
        cache.advance_frame();
        for hash in 0..runs {
            assert!(cache.get(hash, 0, 0, 0).is_some(), "run {hash} was evicted");
        }
        assert_eq!(cache.frame_stats().misses, 0);
    }

    #[test]
    fn runs_a_frame_did_not_draw_are_held_to_the_budget_oldest_first() {
        let mut cache = TextInstanceCache::with_unused_budget(2 * one_glyph_run_bytes());
        for hash in 0..4 {
            insert_one_glyph_run(&mut cache, hash);
            cache.advance_frame();
        }
        assert!(cache.get(0, 0, 0, 0).is_none());
        for hash in 1..4 {
            assert!(cache.get(hash, 0, 0, 0).is_some(), "run {hash} was evicted");
        }
    }

    #[test]
    fn a_run_within_the_budget_is_kept_however_long_it_goes_undrawn() {
        let mut cache = TextInstanceCache::with_unused_budget(one_glyph_run_bytes());
        insert_one_glyph_run(&mut cache, 42);
        for _ in 0..1000 {
            cache.advance_frame();
        }
        assert!(cache.get(42, 0, 0, 0).is_some());
    }

    #[test]
    fn cache_frame_stats() {
        let mut cache = TextInstanceCache::new();
        let instances = vec![make_test_instance(0.0, 0.0)];
        cache.insert(
            42,
            CachedInstances::Plain(instances),
            Vec::new(),
            [0.0, 0.0],
            0,
            0,
            0,
            0,
        );

        cache.advance_frame();
        cache.get(42, 0, 0, 0); // hit
        cache.get(99, 0, 0, 0); // miss

        let stats = cache.frame_stats();
        assert_eq!(stats.hits, 1);
        assert_eq!(stats.misses, 1);
        assert_eq!(stats.entries, 1);
    }

    #[test]
    fn a_hit_names_the_rows_its_glyphs_sit_on() {
        let mut cache = TextInstanceCache::new();
        let low = TextInstance::new([0.0, 0.0], [10.0, 12.0], [40.0, 64.0, 52.0, 80.0], [1.0; 4]);
        let high = TextInstance::new([12.0, 0.0], [10.0, 12.0], [0.0, 0.0, 9.0, 14.0], [1.0; 4]);
        let beside = TextInstance::new(
            [24.0, 0.0],
            [10.0, 12.0],
            [53.0, 64.0, 60.0, 79.0],
            [1.0; 4],
        )
        .with_page(1);
        cache.insert(
            42,
            CachedInstances::Plain(vec![low, high, beside]),
            Vec::new(),
            [0.0, 0.0],
            0,
            0,
            0,
            0,
        );
        let rows = cache.get(42, 0, 0, 0).expect("hit").rows;
        assert_eq!(
            *rows,
            AtlasRows::of([
                (0, [0.0, 0.0, 0.0, 0.0]),
                (0, [0.0, 64.0, 0.0, 0.0]),
                (1, [0.0, 64.0, 0.0, 0.0]),
            ])
        );
    }

    /// A hit draws without preparing, where a stretched glyph is counted, so
    /// the entry says how many of its glyphs are.
    #[test]
    fn a_hit_says_how_many_of_its_glyphs_are_stretched() {
        let mut cache = TextInstanceCache::new();
        let glyphs = vec![make_test_instance(0.0, 0.0); 3];
        cache.insert(
            42,
            CachedInstances::Plain(glyphs),
            Vec::new(),
            [0.0, 0.0],
            0,
            0,
            0,
            2,
        );
        insert_one_glyph_run(&mut cache, 43);
        for _frame in 0..2 {
            assert_eq!(cache.get(42, 0, 0, 0).expect("hit").degraded_glyphs, 2);
            assert_eq!(cache.get(43, 0, 0, 0).expect("hit").degraded_glyphs, 0);
            cache.advance_frame();
        }
    }

    #[test]
    fn a_styled_hit_names_its_glyph_bounds_rows_not_its_widened_uv() {
        let mut cache = TextInstanceCache::new();
        let glyph = StyledTextInstance::new([0.0, 0.0], [10.0, 10.0], [8.0, 28.0, 30.0, 50.0])
            .with_glyph_uv_bounds([10.0, 32.0, 28.0, 46.0])
            .with_page(2);
        cache.insert(
            42,
            CachedInstances::Styled(vec![glyph]),
            Vec::new(),
            [0.0, 0.0],
            0,
            0,
            0,
            0,
        );
        let rows = cache.get(42, 0, 0, 0).expect("hit").rows;
        assert_eq!(*rows, AtlasRows::of([(2, [0.0, 32.0, 0.0, 0.0])]));
    }

    #[test]
    fn cache_styled_instances() {
        let mut cache = TextInstanceCache::new();
        let instance = StyledTextInstance::new([10.0, 20.0], [8.0, 12.0], [0.0; 4]);
        cache.insert(
            42,
            CachedInstances::Styled(vec![instance]),
            Vec::new(),
            [0.0, 0.0],
            0,
            0,
            0,
            0,
        );

        let result = cache.get(42, 0, 0, 0);
        assert!(result.is_some());
        match result.unwrap().instances {
            CachedInstances::Plain(_) => panic!("Expected styled instances"),
            CachedInstances::Styled(insts) => assert_eq!(insts.len(), 1),
        }
    }

    #[test]
    fn content_hash_differs_when_spans_change() {
        use crate::api::{Color, FontWeight, SpanStyle, StyledSpan};

        let make_hash = |spans: &[StyledSpan]| {
            compute_content_hash(&ContentHashParams {
                content: "Hello world",
                spans,
                x_phase: 0,
                font_size: 16.0,
                line_height: 20.0,
                max_width: None,
                color: [1.0, 1.0, 1.0, 1.0],
                font_family: None,
                font_weight: None,
                font_style: None,
                font_features: None,
                font_variations: None,
                letter_spacing: 0.0,
                overflow: TextOverflow::Clip,
                scale_factor: 1.0,
                hinting: crate::text::GlyphHinting::default(),
                dilation: crate::text::GlyphDilation::Undilated,
                style: None,
                direction: None,
                buffer_align: None,
            })
        };

        let plain = make_hash(&[]);
        let red = make_hash(&[StyledSpan::color(0..5, Color::srgb(1.0, 0.0, 0.0))]);
        let blue = make_hash(&[StyledSpan::color(0..5, Color::srgb(0.0, 0.0, 1.0))]);
        let bold = make_hash(&[StyledSpan::new(
            0..5,
            SpanStyle::new().weight(FontWeight::Bold),
        )]);
        assert_ne!(plain, red, "spans must change content hash");
        assert_ne!(red, blue, "span color change must change content hash");
        assert_ne!(red, bold, "span weight change must change content hash");
    }
}
