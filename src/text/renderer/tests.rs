//! Unit tests for `TextRenderer`.

use super::*;
use crate::text::rasterizer::RasterizedGlyph;
use crate::text::{AtlasStats, GlyphPlacement, MAX_RASTER_PX_PER_EM};
#[cfg(feature = "text-sdf")]
use crate::text::{SdfAtlas, SdfGenerator};

#[test]
fn coverage_is_one_byte_per_pixel() {
    let glyph = |content, data: Vec<u8>| RasterizedGlyph {
        content,
        placement: GlyphPlacement {
            left: 0,
            top: 0,
            width: 2,
            height: 1,
        },
        data,
    };
    assert_eq!(coverage(glyph(RasterContent::Mask, vec![7, 200])), [7, 200]);
    assert_eq!(
        coverage(glyph(
            RasterContent::ColorPremulSrgb,
            vec![1, 2, 3, 40, 5, 6, 7, 80]
        )),
        [40, 80]
    );
    assert_eq!(
        coverage(glyph(
            RasterContent::SubpixelMask,
            vec![30, 60, 90, 255, 255, 255]
        )),
        [60, 255]
    );
}

#[test]
fn text_instance_size() {
    // Nine attributes: position and size, six vec4s, and atlas page index.
    assert_eq!(std::mem::size_of::<TextInstance>(), 132);
}

#[test]
fn text_instance_new_defaults() {
    let inst = TextInstance::new(
        [10.0, 20.0],
        [100.0, 50.0],
        [0.0, 0.0, 1.0, 1.0],
        [1.0, 1.0, 1.0, 1.0],
    );
    assert_eq!(inst.position(), [10.0, 20.0]);
    assert_eq!(inst.size(), [100.0, 50.0]);
    assert_eq!(inst.uv(), [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(inst.color(), [1.0, 1.0, 1.0, 1.0]);
    // Default transform: no skew, no rotation, scale 1:1
    assert_eq!(inst.transform(), [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(inst.raw_origin(), [0.0, 0.0, 0.0, 0.0]);
    assert_eq!(inst.page(), 0);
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
    assert_eq!(inst.transform(), [-0.3, 0.5, 1.2, 1.0]);
    assert_eq!(inst.raw_origin(), [5.0, 10.0, 0.0, 0.0]);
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
    .transform_origin(8.0, 16.0)
    .with_page(2);

    assert_eq!(inst.transform()[0], -0.25); // skew
    assert!((inst.transform()[1] - 0.1).abs() < 0.001); // rotation
    assert_eq!(inst.transform()[2], 1.5); // scale_x
    assert_eq!(inst.transform()[3], 2.0); // scale_y
    assert_eq!(inst.origin()[0], 8.0);
    assert_eq!(inst.origin()[1], 16.0);
    assert_eq!(inst.page(), 2);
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
    .transform_origin(10.0, 20.0)
    .with_page(3);

    let scaled = inst.scaled(2.0);

    // Position and size should be scaled
    assert_eq!(scaled.position(), [200.0, 400.0]);
    assert_eq!(scaled.size(), [100.0, 50.0]);
    // UV, color, and page preserved
    assert_eq!(scaled.uv(), inst.uv());
    assert_eq!(scaled.color(), inst.color());
    assert_eq!(scaled.page(), 3);
    // Transform angles/factors preserved (not scaled)
    assert_eq!(scaled.transform(), inst.transform());
    // Origin offset is scaled (it's a dimensional value)
    assert_eq!(scaled.origin()[0], 20.0);
    assert_eq!(scaled.origin()[1], 40.0);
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
    // Note: layout may still return line_height for empty text (one empty line)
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
    assert!((buffer.font_size() - 16.0).abs() < 0.001);
    assert!((buffer.line_height() - 20.0).abs() < 0.001);
}

#[test]
fn text_renderer_create_buffer_with_scale() {
    let mut renderer = TextRenderer::new();
    renderer.set_scale_factor(2.0);
    let buffer = renderer.create_buffer("Hello", 16.0, 20.0);
    // Physical font size should be scaled internally for HiDPI while logical size stays 16.0.
    assert!((buffer.font_size() - 16.0).abs() < 0.001);
    assert!((buffer.physical_font_size - 32.0).abs() < 0.001);
    assert!((buffer.scale_factor() - 2.0).abs() < 0.001);
}

#[test]
fn text_renderer_create_buffer_with_width() {
    let mut renderer = TextRenderer::new();
    let buffer = renderer.create_buffer_with_width("Hello World", 14.0, 16.8, 100.0);
    assert!((buffer.font_size() - 14.0).abs() < 0.001);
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
// Font Collection Inspection Tests
// =========================================================================

#[test]
fn text_renderer_font_collection_inspection() {
    let renderer = TextRenderer::new();
    assert!(renderer.font_family_count() > 0);
    assert!(renderer.font_face_count() > 0);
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
    let text = "The quick brown fox jumps over the lazy dog, then naps in the warm afternoon sun.";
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
        let runs = |b: &TextBuffer| {
            b.layout
                .lines()
                .enumerate()
                .map(|(idx, line)| {
                    let m = line.metrics();
                    let glyph_count: usize = line
                        .items()
                        .filter_map(|it| match it {
                            PositionedLayoutItem::GlyphRun(gr) => Some(gr.glyphs().count()),
                            PositionedLayoutItem::InlineBox(_) => None,
                        })
                        .sum();
                    (
                        idx,
                        m.block_min_coord.to_bits(),
                        (m.advance - m.hanging_advance).to_bits(),
                        glyph_count,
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
    let capped = renderer.shape_buffer(
        &TextRun::new(text, 16.0, 20.0)
            .max_width(120.0)
            .overflow(crate::api::TextOverflow::Wrap { max_lines: Some(2) }),
    );
    assert_eq!(capped.line_count(), 2, "capped text: {:?}", capped.text());
    assert!(
        capped.text().ends_with('…'),
        "last line should end with ellipsis, got {:?}",
        capped.text()
    );
    assert!(
        capped.text().len() < text.len(),
        "tail must be elided: {:?}",
        capped.text()
    );

    let free = renderer.create_buffer_with_width(text, 16.0, 20.0, 120.0);
    assert!(free.line_count() > 2, "the uncapped run wraps further");
}

#[test]
fn ellipsize_modes_do_not_share_an_entry() {
    let mut renderer = TextRenderer::new();
    let _ = renderer.create_buffer_with_width("Hello World, hello again", 16.0, 20.0, 60.0);
    let _ = renderer.shape_buffer(
        &TextRun::new("Hello World, hello again", 16.0, 20.0)
            .max_width(60.0)
            .overflow(crate::api::TextOverflow::Ellipsis),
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
    let line = buffer.layout.lines().next().expect("one line");
    let PositionedLayoutItem::GlyphRun(gr) = line.items().next().expect("one run") else {
        panic!("expected glyph run");
    };
    let run = gr.run();
    let font = run.font();
    let font_id = FontId::new(font.data.id(), font.index);
    let g = gr.positioned_glyphs().next().expect("one glyph");
    let glyph = place_on_grid(
        font_id,
        g.id as u16,
        run.font_size(),
        g.x,
        g.y,
        [0.0; 2],
        0.0,
        1.0,
        synthesis_flags(run.synthesis()),
        0,
        GlyphHinting::Hinted,
    );
    let (white, black) = ([1.0, 1.0, 1.0, 1.0], [0.0, 0.0, 0.0, 1.0]);
    let glyph = glyph.raster;
    assert_eq!(renderer.glyph_key(glyph, white), glyph);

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
        let glyphs = renderer.prepare_buffer_with_options(
            &buffer,
            &mut atlas,
            ctx.queue(),
            position,
            [1.0; 4],
            TextPrepareOptions::new().letter_spacing(spacing),
        );
        plain.push(glyphs.iter().map(|g| g.position()).collect::<Vec<_>>());
        let style = TextStyle::new()
            .outline([0.0, 0.0, 0.0, 1.0], 1.0)
            .letter_spacing(spacing);
        let layers =
            renderer.prepare_buffer_styled(&buffer, &mut atlas, ctx.queue(), position, style);
        // The rings come first, a glyph each, then the fills.
        styled.push(layers[9..].iter().map(|g| g.position()).collect::<Vec<_>>());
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
                (after[0] - before[0] - index as f32 * 2.0).abs() < 1e-3 && after[1] == before[1],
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
    let line = buffer.layout.lines().next().expect("one line");

    let origin = snap_origin(position, 1.0).position;
    let PositionedLayoutItem::GlyphRun(gr) = line.items().next().expect("one run") else {
        panic!("expected glyph run");
    };
    let g0 = gr.positioned_glyphs().next().expect("one glyph");
    let baseline = place_on_grid(
        FontId::new(gr.run().font().data.id(), gr.run().font().index),
        g0.id as u16,
        gr.run().font_size(),
        g0.x,
        g0.y,
        origin,
        0.0,
        1.0,
        synthesis_flags(gr.run().synthesis()),
        0,
        GlyphHinting::Hinted,
    )
    .pen[1];
    let raster_baseline = origin[1] + (baseline - origin[1]) * scale_y;
    let plain = renderer.prepare_buffer_with_options(
        &buffer,
        &mut atlas,
        ctx.queue(),
        position,
        [1.0; 4],
        TextPrepareOptions::new().transform(transform),
    );
    let style = TextStyle::new()
        .outline([0.0, 0.0, 0.0, 1.0], 2.0)
        .transform(transform);
    let styled = renderer.prepare_buffer_styled(&buffer, &mut atlas, ctx.queue(), position, style);
    let pivots = plain
        .iter()
        .map(|glyph| glyph.position()[1] + glyph.origin()[1])
        .chain(
            styled
                .iter()
                .map(|glyph| glyph.position()[1] + glyph.origin()[1]),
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
        let line_baseline = line.metrics().baseline;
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
        let sdf_baseline = position[1] + line_baseline * target_size / 24.0 * scale_y;
        assert!(sdf.len() >= 6, "{} SDF glyphs drew", sdf.len());
        for glyph in &sdf {
            let pivot = glyph.position()[1] + glyph.origin()[1];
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
        let skewed = renderer.prepare_buffer_with_options(
            &buffer,
            atlas,
            ctx.queue(),
            position,
            [1.0; 4],
            TextPrepareOptions::new().transform(transform),
        );
        let styled = renderer.prepare_buffer_styled(&buffer, atlas, ctx.queue(), position, style);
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
    let mut rasterizer = GlyphRasterizer::new();
    let mut expected: Vec<[f32; 2]> = Vec::new();
    for line in buffer.layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(gr) = item else {
                continue;
            };
            let run = gr.run();
            let font = run.font();
            let font_id = FontId::new(font.data.id(), font.index);
            let coords: Vec<i16> = run
                .normalized_coords()
                .iter()
                .map(|c| c.to_bits())
                .collect();
            let var_hash = hash_normalized_coords(coords.iter().copied());
            let synth = synthesis_flags(run.synthesis());
            for g in gr.positioned_glyphs() {
                let placed = place_on_grid(
                    font_id,
                    g.id as u16,
                    run.font_size(),
                    g.x,
                    g.y,
                    origin,
                    0.0,
                    1.0,
                    synth,
                    var_hash,
                    GlyphHinting::Hinted,
                );
                if let Some(image) =
                    rasterizer.rasterize(font.data.data(), font.index, &coords, placed.raster)
                    && image.placement.width > 0
                    && image.placement.height > 0
                {
                    expected.push([
                        placed.pen[0] + image.placement.left as f32,
                        placed.pen[1] - image.placement.top as f32,
                    ]);
                }
            }
        }
    }
    let corners: Vec<[f32; 2]> = plain.iter().map(|glyph| glyph.position()).collect();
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
    let mut atlas = GlyphAtlas::with_max_pages(ctx.device(), 256, 256, 1);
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
    let mut atlas = GlyphAtlas::with_max_pages(ctx.device(), 256, 256, 1);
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

    use crate::text::atlas::SubpixelBin;
    let mut rasterizer = GlyphRasterizer::new();
    let mut own: Vec<[f32; 4]> = Vec::new();
    for line in buffer.layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(gr) = item else {
                continue;
            };
            let run = gr.run();
            let font = run.font();
            let font_id = FontId::new(font.data.id(), font.index);
            let coords: Vec<i16> = run
                .normalized_coords()
                .iter()
                .map(|c| c.to_bits())
                .collect();
            let var_hash = hash_normalized_coords(coords.iter().copied());
            let synth = synthesis_flags(run.synthesis());
            for g in gr.positioned_glyphs() {
                let raw_x = origin[0] + g.x;
                let raw_y = origin[1] + g.y;
                let (phys_x, x_bin) = SubpixelBin::quantize(raw_x);
                let phys_y = raw_y.round() as i32;
                let own_key = GlyphKey::new_raster(
                    font_id,
                    g.id as u16,
                    run.font_size(),
                    x_bin,
                    SubpixelBin::Zero,
                    synth,
                    var_hash,
                );
                let image = rasterizer
                    .rasterize(font.data.data(), font.index, &coords, own_key)
                    .expect("Inter draws both letters");
                let placement = image.placement;
                own.push([
                    (phys_x + placement.left) as f32,
                    (phys_y - placement.top) as f32,
                    placement.width as f32,
                    placement.height as f32,
                ]);
            }
        }
    }
    assert_eq!(plain.len(), own.len());
    for (glyph, own) in plain.iter().zip(&own) {
        let [u0, v0, u1, v1] = glyph.uv();
        assert_eq!(glyph.size(), [(u1 - u0) * stretch, (v1 - v0) * stretch]);
        let edges = |[x, y, width, height]: [f32; 4]| [x, y, x + width, y + height];
        let [x, y] = glyph.position();
        let [width, height] = glyph.size();
        for (drawn, own) in edges([x, y, width, height]).into_iter().zip(edges(*own)) {
            assert!(
                (drawn - own).abs() <= stretch + 0.25,
                "an edge at {drawn}, its own raster's at {own}"
            );
        }
    }

    // The other raster paths draw the same quads from the same texels.
    let unmoved = renderer.prepare_buffer_with_options(
        &buffer,
        &mut atlas,
        ctx.queue(),
        position,
        [1.0; 4],
        TextPrepareOptions::default(),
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
            .map(|glyph| (glyph.position(), glyph.size(), glyph.uv()))
            .collect()
    };
    assert_eq!(quads(&unmoved), quads(&plain));
    let styled: Vec<_> = styled
        .iter()
        .map(|glyph| (glyph.position(), glyph.size(), glyph.glyph_uv_bounds()))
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
        let glyphs = renderer.prepare_buffer(&buffer, &mut atlas, ctx.queue(), [0.0; 2], [1.0; 4]);
        (glyphs[0], renderer.take_degraded_glyphs())
    };
    let texels = |glyph: &TextInstance| {
        let uv = glyph.uv();
        [uv[2] - uv[0], uv[3] - uv[1]]
    };

    let (at_the_limit, stretched) = letter_at(MAX_RASTER_PX_PER_EM / 2.0);
    assert_eq!(stretched, 0);
    assert_eq!(
        at_the_limit.size(),
        texels(&at_the_limit).map(|side| side / 2.0)
    );

    let (past_it, stretched) = letter_at(MAX_RASTER_PX_PER_EM);
    assert_eq!(stretched, 1);
    assert_eq!(past_it.size(), texels(&past_it));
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

/// Drawing 512 px ASCII and then 640 px ASCII in the same atlas shares some
/// glyph keys (pinning their shelves) while introducing new subpixel keys for
/// the rest. Reclaiming dead glyph slots on pinned shelves must place every
/// glyph of the second frame with zero drops.
#[test]
fn adjacent_large_sizes_in_same_atlas_reclaim_pinned_shelves() {
    let ctx = gpu();
    let mut renderer = TextRenderer::new();
    let ascii = printable_ascii();
    let mut atlas = GlyphAtlas::with_default_size(ctx.device());

    let (drawn, skipped_512, stretched_512) = frame_at(
        &mut renderer,
        &mut atlas,
        ctx.queue(),
        &ascii,
        MAX_RASTER_PX_PER_EM,
    );
    assert!(drawn >= 90, "{drawn} of the set have texels");
    assert_eq!((skipped_512, stretched_512), (0, 0));

    let (drawn_640, skipped_640, stretched_640) =
        frame_at(&mut renderer, &mut atlas, ctx.queue(), &ascii, 640.0);
    assert_eq!(
        (drawn_640, skipped_640, stretched_640),
        (drawn, 0, drawn),
        "640 px after 512 px in the same atlas must drop zero glyphs"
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
        let line = buffer.layout.lines().next().expect("one line");
        let PositionedLayoutItem::GlyphRun(gr) = line.items().next().expect("one run") else {
            panic!("expected glyph run");
        };
        let run = gr.run();
        let font = run.font();
        let g = gr.positioned_glyphs().next().expect("one glyph");
        let placement = place_on_grid(
            FontId::new(font.data.id(), font.index),
            g.id as u16,
            run.font_size(),
            g.x,
            g.y,
            [0.0; 2],
            0.0,
            1.0,
            synthesis_flags(run.synthesis()),
            0,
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
        let mut atlas = SdfAtlas::with_max_pages(ctx.device(), 128, 128, 1);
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
    assert_ne!(wrapped.approx_bytes, one_line.approx_bytes);

    let stats = renderer.buffer_cache_stats();
    let slot = std::mem::size_of::<(BufferCacheKey, BufferCacheEntry)>();
    assert_eq!((stats.entries, stats.relayouts), (1, 1));
    assert_eq!(stats.bytes, (slot + wrapped.approx_bytes) as u64);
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
        0.0,
        1.0,
        Some("Inter"),
        None,
        None,
        Ellipsize::NONE,
        None,
        None,
        None,
        &[],
        None,
    );
    let key_b = BufferCacheKey::with_family(
        "Hello",
        16.0,
        20.0,
        0.0,
        1.0,
        Some("SF Pro"),
        None,
        None,
        Ellipsize::NONE,
        None,
        None,
        None,
        &[],
        None,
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
        0.0,
        1.0,
        None,
        None,
        None,
        Ellipsize::NONE,
        None,
        None,
        None,
        &[],
        None,
    );
    assert_eq!(key_new, key_with_none);
}

#[test]
fn buffer_cache_key_differs_with_font_weight() {
    let key_normal = BufferCacheKey::with_family(
        "Hello",
        16.0,
        20.0,
        0.0,
        1.0,
        None,
        None,
        None,
        Ellipsize::NONE,
        None,
        None,
        None,
        &[],
        None,
    );
    let key_bold = BufferCacheKey::with_family(
        "Hello",
        16.0,
        20.0,
        0.0,
        1.0,
        None,
        Some(700),
        None,
        Ellipsize::NONE,
        None,
        None,
        None,
        &[],
        None,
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
        0.0,
        1.0,
        None,
        None,
        None,
        Ellipsize::NONE,
        None,
        None,
        None,
        &[],
        None,
    );
    let key_italic = BufferCacheKey::with_family(
        "Hello",
        16.0,
        20.0,
        0.0,
        1.0,
        None,
        None,
        Some(FontStyle::Italic),
        Ellipsize::NONE,
        None,
        None,
        None,
        &[],
        None,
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
        0.0,
        1.0,
        None,
        None,
        Some(FontStyle::Italic),
        Ellipsize::NONE,
        None,
        None,
        None,
        &[],
        None,
    );
    let key_oblique = BufferCacheKey::with_family(
        "Hello",
        16.0,
        20.0,
        0.0,
        1.0,
        None,
        None,
        Some(FontStyle::Oblique),
        Ellipsize::NONE,
        None,
        None,
        None,
        &[],
        None,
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
        0.0,
        1.0,
        None,
        None,
        None,
        Ellipsize::NONE,
        None,
        None,
        None,
        &[],
        None,
    );
    let key_normal = BufferCacheKey::with_family(
        "Hello",
        16.0,
        20.0,
        0.0,
        1.0,
        None,
        None,
        Some(FontStyle::Normal),
        Ellipsize::NONE,
        None,
        None,
        None,
        &[],
        None,
    );
    assert_eq!(key_none, key_normal);
}

// =========================================================================
// Font Family Fallback Tests
// =========================================================================

#[test]
fn known_families_populated_at_init() {
    let renderer = TextRenderer::new();
    // Font collection should find at least one font family on any platform
    assert!(
        !renderer.known_families.is_empty(),
        "known_families should contain at least one family"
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
    let mut renderer = TextRenderer::new_bundled();
    let mut seen_fonts = std::collections::HashSet::new();
    for (weight, label) in [
        (400u16, "Regular (400)"),
        (500, "Medium (500)"),
        (600, "SemiBold (600)"),
        (700, "Bold (700)"),
    ] {
        let buf = renderer.shape_buffer(
            &TextRun::new("Hello", 16.0, 20.0)
                .font_family("Inter")
                .font_weight(weight),
        );
        let glyphs = buf.shaped_glyphs();
        assert!(!glyphs.is_empty(), "Inter {label} should shape glyphs");
        assert!(
            glyphs.iter().all(|g| g.glyph_id != 0),
            "Inter {label} should shape non-notdef glyphs"
        );
        seen_fonts.insert(glyphs[0].font_id);
    }
    assert_eq!(
        seen_fonts.len(),
        4,
        "all 4 bundled Inter weights should resolve to distinct FontIds"
    );
}

// =========================================================================
// Runtime Font Loading Tests
// =========================================================================

/// A renderer whose font collection starts completely empty (no system fonts,
/// no bundled fonts). Keeps coverage deterministic regardless of the host's
/// installed fonts.
fn renderer_without_system_fonts() -> TextRenderer {
    TextRenderer::new_empty_for_test()
}

const INTER_REGULAR: &[u8] = include_bytes!("../../../fonts/Inter-Regular.woff2");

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
        .shaped_glyphs()
        .into_iter()
        .map(|g| g.glyph_id)
        .collect();
    assert_eq!(glyph_ids.len(), 5, "one glyph per character of 'Hello'");
    assert!(
        glyph_ids.iter().all(|&id| id != 0),
        "a runtime-loaded font must shape to real glyphs, not .notdef: {glyph_ids:?}"
    );
}

#[test]
fn rebuild_known_families_reflects_collection_changes() {
    let mut renderer = renderer_without_system_fonts();
    assert!(renderer.known_families.is_empty());
    assert!(renderer.load_font_data(INTER_REGULAR.to_vec()));
    assert!(renderer.known_families.contains("Inter"));

    renderer.known_families.clear();
    renderer.rebuild_known_families();
    assert!(
        renderer.known_families.contains("Inter"),
        "rebuild must rediscover registered families in the collection"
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
fn glyph_ids(buffer: &TextBuffer) -> Vec<u16> {
    buffer
        .shaped_glyphs()
        .into_iter()
        .map(|g| g.glyph_id)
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
    let buffer = renderer.shape_buffer(&TextRun::new(text, 16.0, 20.0).font_features(features));
    glyph_ids(&buffer)
}

/// A family default reaches runs that name no family: they resolve to the
/// generic sans-serif, which is the bundled font.
#[test]
fn family_default_features_apply_to_unstyled_runs() {
    let mut renderer = renderer_with_inter_only();
    let plain = shape(&mut renderer, "0");

    renderer.set_family_default_features("Inter", crate::api::FontFeatures::new().slashed_zero());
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

    renderer.set_family_default_features("Inter", crate::api::FontFeatures::new().slashed_zero());
    assert!(renderer.buffer_cache.is_empty());
    assert_eq!(renderer.font_generation(), generation + 1);

    renderer.set_family_default_features("Inter", crate::api::FontFeatures::new());
    assert!(
        renderer.family_default_features("Inter").is_none(),
        "an empty set removes the entry"
    );
}

#[test]
fn shaped_letter_spacing_aligns_glyphs_cursor_and_selection() {
    let mut renderer = renderer_with_inter_only();
    let text = "Hello world";
    let unspaced = renderer.shape_buffer(&TextRun::new(text, 16.0, 20.0));
    let spaced = renderer.shape_buffer(&TextRun::new(text, 16.0, 20.0).letter_spacing(2.0));

    // Glyph k shifts right by k * 2.0 px during shaping itself.
    let xs =
        |buf: &TextBuffer| -> Vec<f32> { buf.shaped_glyphs().into_iter().map(|g| g.x).collect() };
    let xs0 = xs(&unspaced);
    let xs2 = xs(&spaced);
    assert_eq!(xs0.len(), xs2.len());
    for (idx, (&a, &b)) in xs0.iter().zip(&xs2).enumerate() {
        assert!(
            ((b - a) - idx as f32 * 2.0).abs() < 1e-2,
            "glyph {idx} shifted by {}, expected {}",
            b - a,
            idx as f32 * 2.0
        );
    }

    // Cursor position at byte 6 ('w') shifts by 6 * 2.0 = 12.0 px.
    let (cx0, _, _) = renderer.get_cursor_pos(&unspaced, 6).expect("cursor 0");
    let (cx2, _, _) = renderer.get_cursor_pos(&spaced, 6).expect("cursor 2");
    assert!(
        ((cx2 - cx0) - 12.0).abs() < 1e-2,
        "cursor at byte 6 shifted by {}, expected 12.0",
        cx2 - cx0
    );

    // Selection rect over "world" (bytes 6..11, 5 glyphs) widens by 5 * 2.0 = 10.0 px.
    let r0 = renderer.get_selection_rects(&unspaced, 6, 11);
    let r2 = renderer.get_selection_rects(&spaced, 6, 11);
    assert_eq!(r0.len(), 1);
    assert_eq!(r2.len(), 1);
    assert!(
        ((r2[0].0 - r0[0].0) - 12.0).abs() < 1e-2,
        "selection start shifted by {}, expected 12.0",
        r2[0].0 - r0[0].0
    );
    assert!(
        ((r2[0].2 - r0[0].2) - 10.0).abs() < 1e-2,
        "selection width grew by {}, expected 10.0",
        r2[0].2 - r0[0].2
    );
}

#[test]
fn span_font_features_merge_with_run_features() {
    let mut renderer = renderer_with_inter_only();
    let run_feats = crate::api::FontFeatures::new().slashed_zero();
    let span_feats = crate::api::FontFeatures::new().tabular_figures();
    let spans = vec![crate::api::StyledSpan::new(
        0..2,
        crate::api::SpanStyle::new().font_features(span_feats),
    )];
    let merged_buf = renderer.shape_buffer(
        &TextRun::new("01", 16.0, 20.0)
            .font_features(&run_feats)
            .spans(&spans),
    );
    let both = crate::api::FontFeatures::new()
        .slashed_zero()
        .tabular_figures();
    let direct_buf = renderer.shape_buffer(&TextRun::new("01", 16.0, 20.0).font_features(&both));

    let ids = |b: &TextBuffer| -> Vec<u16> {
        b.shaped_glyphs().into_iter().map(|g| g.glyph_id).collect()
    };
    assert_eq!(
        ids(&merged_buf),
        ids(&direct_buf),
        "span font_features should merge onto run font_features rather than discarding slashed_zero"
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
    let rich = crate::api::RichText::new()
        .push(crate::api::TextSpan::new("plain "))
        .push(crate::api::TextSpan::new("你"));
    let _ = renderer.create_buffer_rich(&rich, 16.0, 20.0);
    assert_eq!(renderer.take_missing_coverage(), vec!['你']);
}

// =========================================================================
// WOFF2 Ingestion Tests
// =========================================================================

/// A real fonts.gstatic.com slice of Noto Sans SC (OFL, license file
/// alongside). Its cmap covers U+56F9 '囹' among ~140 Han codepoints.
const NOTO_SC_SUBSET_WOFF2: &[u8] =
    include_bytes!("../../../tests/fixtures/fonts/noto-sans-sc-subset.woff2");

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
        .shaped_glyphs()
        .into_iter()
        .map(|g| g.glyph_id)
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
        include_bytes!("../../../tests/fixtures/fonts/noto-sans-sc-overlap-subset.woff2");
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
        include_bytes!("../../../tests/fixtures/fonts/noto-sans-sc-subset.woff");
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
    // family — the collection should never expose it as a regular family.
    assert!(
        !renderer.known_families.contains(".AppleSystemUIFont"),
        ".AppleSystemUIFont is a virtual font name and should not appear in known_families"
    );
}

#[test]
fn unknown_family_with_bold_still_produces_buffer() {
    let mut renderer = TextRenderer::new();
    // Request a bogus family with bold weight — should not panic and
    // should fall back to SansSerif rather than picking a random font.
    let buffer = renderer.shape_buffer(
        &TextRun::new("Hello", 16.0, 20.0)
            .font_family(".NonexistentFontFamily")
            .font_weight(700),
    );
    assert!((buffer.font_size() - 16.0).abs() < 0.001);
}

#[test]
fn unknown_family_bold_matches_unknown_family_normal_font() {
    // When the family is unknown, both normal and bold should resolve to
    // the same base font (SansSerif fallback) rather than bold picking an
    // unrelated family.
    let mut renderer = TextRenderer::new();
    let buf_normal =
        renderer.shape_buffer(&TextRun::new("Test", 14.0, 16.8).font_family(".FakeVirtualFont"));
    let buf_bold = renderer.shape_buffer(
        &TextRun::new("Test", 14.0, 16.8)
            .font_family(".FakeVirtualFont")
            .font_weight(700),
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
    let mut renderer = TextRenderer::new();
    let normal = renderer.shape_buffer(&TextRun::new("Hello", 16.0, 20.0));
    let bold = renderer.shape_buffer(&TextRun::new("Hello", 16.0, 20.0).font_weight(700));
    for (label, buf) in [("normal", normal), ("bold", bold)] {
        let glyphs = buf.shaped_glyphs();
        assert!(!glyphs.is_empty(), "SansSerif {label} should shape glyphs");
        assert!(
            glyphs.iter().all(|g| g.glyph_id != 0),
            "SansSerif {label} should resolve to real glyphs"
        );
    }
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
    let (large_w, large_h) =
        renderer.measure_rich_text(text, &large_spans, 16.0, 20.0, None, None, None, None, None);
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

    #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
    {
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

#[test]
fn cursor_and_selection_handle_crlf_line_endings() {
    let mut renderer = TextRenderer::new();
    // Byte offsets:
    // Line 0: "abc"  -> 0..3, "\r\n" -> 3..5
    // Line 1: "def"  -> 5..8, "\r\n" -> 8..10
    // Line 2: "ghi"  -> 10..13
    let text = "abc\r\ndef\r\nghi";
    let buffer = renderer.create_buffer(text, 16.0, 20.0);

    // Cursor at start of each line lands at x == 0 on distinct lines.
    let (x0, y0, _) = renderer.get_cursor_pos(&buffer, 0).expect("line 0 start");
    let (x1, y1, _) = renderer.get_cursor_pos(&buffer, 5).expect("line 1 start");
    let (x2, y2, _) = renderer.get_cursor_pos(&buffer, 10).expect("line 2 start");
    assert!(x0.abs() < 0.01 && x1.abs() < 0.01 && x2.abs() < 0.01);
    assert!(y1 > y0, "line 1 ({y1}) must sit below line 0 ({y0})");
    assert!(y2 > y1, "line 2 ({y2}) must sit below line 1 ({y1})");

    // Cursor after 'd' on line 1 (byte 6) must have positive x on line 1's y.
    let (x1_mid, y1_mid, _) = renderer.get_cursor_pos(&buffer, 6).expect("line 1 mid");
    assert!(x1_mid > 0.0);
    assert!((y1_mid - y1).abs() < 0.01);

    // Moving down from line 0 col 1 (byte 1) lands on line 1 at byte 6 (not 5!).
    let (x_col1, _, _) = renderer.get_cursor_pos(&buffer, 1).expect("col 1");
    let down1 = renderer
        .cursor_down(&buffer, 1, x_col1)
        .expect("down to line 1");
    assert_eq!(
        down1, 6,
        "CRLF must advance line 1 start to byte 5, col 1 = 6"
    );

    let down2 = renderer
        .cursor_down(&buffer, down1, x_col1)
        .expect("down to line 2");
    assert_eq!(
        down2, 11,
        "CRLF must advance line 2 start to byte 10, col 1 = 11"
    );

    // Moving down from the last line clamps to the exact UTF-8 byte length (13).
    assert_eq!(
        renderer.cursor_down(&buffer, down2, x_col1),
        Some(text.len())
    );

    // Moving back up returns to line 1 col 1 (byte 6), then line 0 col 1 (byte 1).
    assert_eq!(renderer.cursor_up(&buffer, down2, x_col1), Some(6));
    assert_eq!(renderer.cursor_up(&buffer, 6, x_col1), Some(1));
    assert_eq!(renderer.cursor_up(&buffer, 1, x_col1), Some(0));

    // Selection covering "def" (bytes 5..8) produces a single rect on line 1.
    let rects = renderer.get_selection_rects(&buffer, 5, 8);
    assert_eq!(rects.len(), 1);
    assert!((rects[0].1 - y1).abs() < 0.01);
    assert!(rects[0].2 > 0.0);
}

#[test]
fn text_prepare_options_builders_and_defaults() {
    let default = TextPrepareOptions::default();
    assert_eq!(default.letter_spacing, 0.0);
    assert!(default.transform.is_identity());

    let composed = TextPrepareOptions::new()
        .letter_spacing(2.5)
        .transform(TextTransform::scaled(1.5, 2.0).with_rotation(0.25))
        .italic(-0.3);
    assert_eq!(composed.letter_spacing, 2.5);
    assert_eq!(composed.transform.scale, (1.5, 2.0));
    assert!((composed.transform.rotation - 0.25).abs() < 1e-6);
    assert_eq!(composed.transform.skew, -0.3);
    assert!(!composed.transform.is_identity());

    // `.italic` alone sets skew without altering scale or rotation.
    let italic_only = TextPrepareOptions::new().italic(-0.2);
    assert_eq!(italic_only.letter_spacing, 0.0);
    assert_eq!(italic_only.transform.skew, -0.2);
    assert_eq!(italic_only.transform.scale, (1.0, 1.0));
    assert_eq!(italic_only.transform.rotation, 0.0);
}

#[test]
fn build_plain_instance_identity_matches_new_and_non_identity_transforms() {
    let quad = RasterQuad {
        position: [30.0, 42.0],
        size: [10.0, 14.0],
        uv: [0.0, 0.0, 10.0, 14.0],
        page: 2,
        baseline: 11.0,
    };
    let origin = [20.0, 40.0];
    let color = [0.2, 0.4, 0.6, 1.0];

    let plain = prepare::build_plain_instance(quad, origin, TextTransform::new(), color);
    assert_eq!(plain.position(), [30.0, 42.0]);
    assert_eq!(plain.size(), [10.0, 14.0]);
    assert_eq!(plain.transform(), [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(plain.raw_origin(), [0.0, 0.0, 0.0, 0.0]);
    assert_eq!(plain.page(), 2);

    let transform = TextTransform::scaled(2.0, 1.5).with_skew(-0.3);
    let transformed = prepare::build_plain_instance(quad, origin, transform, color);
    assert_eq!(transformed.position(), [40.0, 43.0]);
    assert_eq!(transformed.size(), [20.0, 21.0]);
    assert_eq!(transformed.transform(), [-0.3, 0.0, 1.0, 1.0]);
    assert_eq!(transformed.raw_origin(), [0.0, 16.5, 0.0, 0.0]);
    assert_eq!(transformed.page(), 2);
}

/// `prepare_buffer_with_options` composes `letter_spacing` with affine
/// transforms (`scale`, `italic`, `rotation`) in one call rather than forcing
/// callers to pick one or the other.
#[test]
fn prepare_buffer_with_options_composes_letter_spacing_and_transform() {
    let ctx = gpu();
    let mut atlas = GlyphAtlas::new(ctx.device(), 256, 1024);
    let mut renderer = TextRenderer::new();
    let buffer = renderer.create_buffer("AB CD", 24.0, 30.0);
    let position = [20.0, 40.0];
    let spacing = 3.0;
    let scale_x = 1.5;
    let skew = -0.25;

    let spaced_only = renderer.prepare_buffer_with_options(
        &buffer,
        &mut atlas,
        ctx.queue(),
        position,
        [1.0; 4],
        TextPrepareOptions::new().letter_spacing(spacing),
    );
    let unspaced_transformed = renderer.prepare_buffer_with_options(
        &buffer,
        &mut atlas,
        ctx.queue(),
        position,
        [1.0; 4],
        TextPrepareOptions::new()
            .transform(TextTransform::scaled(scale_x, 1.0))
            .italic(skew),
    );
    let composed = renderer.prepare_buffer_with_options(
        &buffer,
        &mut atlas,
        ctx.queue(),
        position,
        [1.0; 4],
        TextPrepareOptions::new()
            .letter_spacing(spacing)
            .transform(TextTransform::scaled(scale_x, 1.0))
            .italic(skew),
    );

    // Space at index 2 has no ink; visible glyph indices are 0, 1, 3, 4.
    let indices = [0, 1, 3, 4];
    assert_eq!(composed.len(), 4);
    assert_eq!(spaced_only.len(), 4);
    assert_eq!(unspaced_transformed.len(), 4);
    for ((base, both), idx) in unspaced_transformed.iter().zip(&composed).zip(indices) {
        let expected_dx = idx as f32 * spacing * scale_x;
        assert!(
            (both.position()[0] - base.position()[0] - expected_dx).abs() < 1e-3,
            "glyph {idx}: expected dx {expected_dx}, got {}",
            both.position()[0] - base.position()[0]
        );
        assert_eq!(both.position()[1], base.position()[1]);
        assert_eq!(both.size(), base.size());
        assert_eq!(both.transform(), [skew, 0.0, 1.0, 1.0]);
        assert_eq!(both.raw_origin(), base.raw_origin());
    }
}

// =========================================================================
// Phase 2: Explicit Paragraph Direction, Bidi Caret, Selection & Navigation
// =========================================================================

#[test]
fn rtl_direction_override_shapes_neutral_numeric_and_latin_as_rtl() {
    use crate::api::ResolvedDirection;

    let mut renderer = TextRenderer::new();

    for sample in ["42 items", "(123)", "Hello!", ""] {
        let buffer = renderer.shape_buffer(
            &TextRun::new(sample, 16.0, 20.0)
                .max_width(240.0)
                .direction(ResolvedDirection::Rtl),
        );
        assert!(
            buffer.is_rtl(),
            "expected RTL paragraph level for {sample:?}"
        );
    }

    // In `"Hello!"`, explicit RTL moves the trailing neutral `'!'` to the
    // visual LEFT of `'H'`, whereas explicit LTR keeps `'!'` on the visual RIGHT.
    let rtl_buf = renderer
        .shape_buffer(&TextRun::new("Hello!", 16.0, 20.0).direction(ResolvedDirection::Rtl));
    let ltr_buf = renderer
        .shape_buffer(&TextRun::new("Hello!", 16.0, 20.0).direction(ResolvedDirection::Ltr));
    let glyph_x_for = |buf: &TextBuffer, raw_byte: usize| -> f32 {
        buf.shaped_glyphs()
            .into_iter()
            .find(|g| g.byte_range.start == raw_byte)
            .expect("glyph")
            .x
    };
    let rtl_h = glyph_x_for(&rtl_buf, 0);
    let rtl_bang = glyph_x_for(&rtl_buf, 5);
    assert!(
        rtl_bang < rtl_h,
        "RTL paragraph must place trailing '!' left of 'H' (bang={rtl_bang}, H={rtl_h})"
    );
    let ltr_h = glyph_x_for(&ltr_buf, 0);
    let ltr_bang = glyph_x_for(&ltr_buf, 5);
    assert!(
        ltr_bang > ltr_h,
        "LTR paragraph must place trailing '!' right of 'H' (bang={ltr_bang}, H={ltr_h})"
    );

    // Explicit LTR on Arabic `"مرحبا!"` forces paragraph level LTR so `'!'` sits
    // on the visual RIGHT of the Arabic word.
    let arabic_ltr = renderer
        .shape_buffer(&TextRun::new("مرحبا!", 16.0, 20.0).direction(ResolvedDirection::Ltr));
    assert!(
        !arabic_ltr.is_rtl(),
        "explicit LTR must override Arabic paragraph level"
    );
    let bang_byte = "مرحبا".len();
    let arabic_x = glyph_x_for(&arabic_ltr, 0);
    let bang_x = glyph_x_for(&arabic_ltr, bang_byte);
    assert!(
        bang_x > arabic_x,
        "explicit LTR must place trailing '!' right of Arabic word (bang={bang_x}, start={arabic_x})"
    );

    // EditTextLayout must strip the injected directional mark transparently.
    #[cfg(feature = "a11y")]
    {
        let layout = crate::a11y::text_layout::EditTextLayout::from_buffer(
            &rtl_buf,
            [0.0, 0.0],
            1.0 / renderer.scale_factor(),
            None,
        );
        assert_eq!(layout.text, "Hello!");
    }
}

#[test]
fn rtl_caret_position_places_start_at_right_and_end_at_left() {
    use crate::api::ResolvedDirection;

    let mut renderer = TextRenderer::new();
    let text = "שלום";
    let buffer = renderer.shape_buffer(
        &TextRun::new(text, 16.0, 20.0)
            .max_width(200.0)
            .direction(ResolvedDirection::Rtl),
    );

    let boundaries: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(text.len()))
        .collect();
    let xs: Vec<f32> = boundaries
        .iter()
        .map(|&b| renderer.get_cursor_pos(&buffer, b).expect("cursor pos").0)
        .collect();

    // Logical byte 0 sits at the rightmost edge; advancing logically moves left.
    for pair in xs.windows(2) {
        assert!(
            pair[0] > pair[1],
            "RTL caret x must decrease as logical byte increases: {xs:?}"
        );
    }
    assert!(
        (xs[0] - 200.0).abs() < 2.0,
        "RTL start caret should sit near right edge (200), got {}",
        xs[0]
    );
}

#[test]
fn rtl_empty_line_caret_sits_at_inline_start_edge() {
    use crate::api::{ResolvedDirection, TextAlign};

    let mut renderer = TextRenderer::new();
    let rtl_empty = renderer.shape_buffer(
        &TextRun::new("", 16.0, 20.0)
            .max_width(200.0)
            .direction(ResolvedDirection::Rtl),
    );
    let (rtl_x, _, _) = renderer.get_cursor_pos(&rtl_empty, 0).expect("rtl empty");
    assert!(
        (rtl_x - 200.0).abs() < 0.5,
        "empty RTL line caret must sit at container right edge (200), got {rtl_x}"
    );

    let ltr_empty = renderer.shape_buffer(
        &TextRun::new("", 16.0, 20.0)
            .max_width(200.0)
            .direction(ResolvedDirection::Ltr),
    );
    let (ltr_x, _, _) = renderer.get_cursor_pos(&ltr_empty, 0).expect("ltr empty");
    assert!(
        ltr_x.abs() < 0.5,
        "empty LTR line caret must sit at left edge (0), got {ltr_x}"
    );

    let centered_empty = renderer.shape_buffer(
        &TextRun::new("", 16.0, 20.0)
            .max_width(200.0)
            .direction(ResolvedDirection::Rtl)
            .align(TextAlign::Center),
    );
    let (center_x, _, _) = renderer
        .get_cursor_pos(&centered_empty, 0)
        .expect("center empty");
    assert!(
        (center_x - 100.0).abs() < 0.5,
        "centered empty line caret must sit at midpoint (100), got {center_x}"
    );

    // Trailing newline in RTL keeps the empty second line anchored to the right edge.
    let trailing_nl = "שלום\n";
    let rtl_nl = renderer.shape_buffer(
        &TextRun::new(trailing_nl, 16.0, 20.0)
            .max_width(200.0)
            .direction(ResolvedDirection::Rtl),
    );
    let (nl_x, nl_y, _) = renderer
        .get_cursor_pos(&rtl_nl, trailing_nl.len())
        .expect("trailing newline caret");
    assert!(
        (nl_x - 200.0).abs() < 0.5 && nl_y > 0.0,
        "trailing empty RTL line caret should be at right edge on row 1, got ({nl_x}, {nl_y})"
    );
}

#[test]
fn mixed_bidi_selection_emits_disjoint_positive_width_rects() {
    use crate::api::ResolvedDirection;

    let mut renderer = TextRenderer::new();
    // "Hello שלום World":
    //   "Hello " = bytes 0..6 (LTR)
    //   "שלום"  = bytes 6..14 (RTL: ש=6..8, ל=8..10, ו=10..12, ם=12..14)
    //   " World" = bytes 14..20 (LTR)
    // Visual order: [Hello ][ם][ו][ל][ש][ World]
    // Selecting bytes 3..10 ("lo של") highlights "lo " on the left and "של" on
    // the RIGHT side of the Hebrew word, leaving unselected "ום" in the middle!
    let text = "Hello שלום World";
    let buffer =
        renderer.shape_buffer(&TextRun::new(text, 16.0, 20.0).direction(ResolvedDirection::Ltr));

    let sel_start = 3; // 'l' in "Hello"
    let sel_end = "Hello של".len(); // after 'ל'
    let rects = renderer.get_selection_rects(&buffer, sel_start, sel_end);

    assert_eq!(
        rects.len(),
        2,
        "cross-run bidi selection must emit 2 visually disjoint rects, got {rects:?}"
    );
    for (x, _, w, h) in &rects {
        assert!(
            *w > 0.0 && *h > 0.0,
            "selection rect must have positive size: ({x}, {w}, {h})"
        );
    }
    let gap = rects[1].0 - (rects[0].0 + rects[0].2);
    assert!(
        gap > 1.0,
        "unselected Hebrew suffix 'ום' must remain an unhighlighted gap between rects: {rects:?}"
    );

    // Pure RTL selection must also emit a positive-width rect.
    let rtl_text = "שלום עולם";
    let rtl_buf = renderer.shape_buffer(
        &TextRun::new(rtl_text, 16.0, 20.0)
            .max_width(240.0)
            .direction(ResolvedDirection::Rtl),
    );
    let rtl_rects = renderer.get_selection_rects(&rtl_buf, 0, "שלום".len());
    assert_eq!(
        rtl_rects.len(),
        1,
        "pure RTL selection should be 1 span: {rtl_rects:?}"
    );
    assert!(
        rtl_rects[0].2 > 0.0,
        "pure RTL selection must have positive width, got {:?}",
        rtl_rects[0]
    );
}

#[test]
fn mixed_bidi_hit_test_and_cursor_affinity() {
    use crate::api::ResolvedDirection;

    let mut renderer = TextRenderer::new();

    // Hit-testing an RTL-forced Latin/numeric string must return raw byte offsets
    // (never shifted by the injected 3-byte RLM prefix).
    let forced = "42 items";
    let rtl_buf = renderer.shape_buffer(
        &TextRun::new(forced, 16.0, 20.0)
            .max_width(240.0)
            .direction(ResolvedDirection::Rtl),
    );
    for probe_x in [10.0, 120.0, 200.0, 238.0] {
        if let Some(hit) = renderer.hit_test(&rtl_buf, probe_x, 10.0) {
            assert!(
                hit.index <= forced.len() && forced.is_char_boundary(hit.index),
                "hit_test returned invalid raw offset {} for {forced:?}",
                hit.index
            );
        }
    }

    // At the bidi seam byte 3 in "ab שלום cd", Before attaches to the trailing
    // edge of the LTR space (left side of Hebrew) while After attaches to the
    // leading edge of 'ש' (right side of Hebrew).
    let mixed = "ab שלום cd";
    let mixed_buf =
        renderer.shape_buffer(&TextRun::new(mixed, 16.0, 20.0).direction(ResolvedDirection::Ltr));
    let (x_before, _, _) = renderer
        .get_cursor_pos_with_affinity(&mixed_buf, 3, CursorAffinity::Before)
        .expect("before");
    let (x_after, _, _) = renderer
        .get_cursor_pos_with_affinity(&mixed_buf, 3, CursorAffinity::After)
        .expect("after");
    assert!(
        x_after > x_before + 5.0,
        "affinity After should sit at right of Hebrew while Before sits at left: before={x_before}, after={x_after}"
    );
}

#[test]
fn rtl_wrapped_vertical_cursor_navigation() {
    use crate::api::ResolvedDirection;

    let mut renderer = TextRenderer::new();
    let text = "שלום עולם אחד שתיים שלוש ארבע חמש שש";
    let buffer = renderer.shape_buffer(
        &TextRun::new(text, 16.0, 20.0)
            .max_width(90.0)
            .direction(ResolvedDirection::Rtl),
    );
    let row_count = buffer.line_count();
    assert!(row_count >= 2, "expected wrapped RTL rows, got {row_count}");

    let (x0, y0, _) = renderer.get_cursor_pos(&buffer, 0).expect("row 0 start");
    let down = renderer.cursor_down(&buffer, 0, x0).expect("cursor_down");
    let (_, y1, _) = renderer.get_cursor_pos(&buffer, down).expect("row 1 pos");
    assert!(
        y1 > y0,
        "cursor_down on wrapped RTL must descend to row 1 (y0={y0}, y1={y1}, down={down})"
    );

    let up = renderer.cursor_up(&buffer, down, x0).expect("cursor_up");
    let (_, y_back, _) = renderer.get_cursor_pos(&buffer, up).expect("row 0 back");
    assert!(
        (y_back - y0).abs() < 0.5,
        "cursor_up on wrapped RTL must return to row 0 (y0={y0}, y_back={y_back})"
    );
}

#[test]
fn visual_left_right_stepping_across_pure_rtl_and_mixed_bidi() {
    use crate::api::ResolvedDirection;

    let mut renderer = TextRenderer::new();

    // 1. Pure RTL "שלום": visual Left walks 0 -> 2 -> 4 -> 6 -> 8; visual Right reverses.
    let rtl = "שלום";
    let rtl_buf = renderer.shape_buffer(
        &TextRun::new(rtl, 16.0, 20.0)
            .max_width(200.0)
            .direction(ResolvedDirection::Rtl),
    );
    let mut left_walk = vec![0usize];
    let mut cur = 0;
    while let Some(next) = renderer.move_cursor_visual_left(&rtl_buf, cur) {
        assert_ne!(next, cur, "visual left must not stall");
        left_walk.push(next);
        cur = next;
    }
    assert_eq!(left_walk, vec![0, 2, 4, 6, 8]);

    let mut right_walk = vec![8usize];
    let mut cur = 8;
    while let Some(next) = renderer.move_cursor_visual_right(&rtl_buf, cur) {
        assert_ne!(next, cur, "visual right must not stall");
        right_walk.push(next);
        cur = next;
    }
    assert_eq!(right_walk, vec![8, 6, 4, 2, 0]);

    // 2. Mixed LTR+RTL strings: full visual Right traversal must move x
    // strictly left-to-right with zero loops, and Left must reverse it.
    for (sample, dir) in [
        ("ab של cd", ResolvedDirection::Ltr),
        ("ab של", ResolvedDirection::Ltr),
        ("שלום ab", ResolvedDirection::Rtl),
        ("שלום hi עולם", ResolvedDirection::Rtl),
    ] {
        let buf = renderer.shape_buffer(&TextRun::new(sample, 16.0, 20.0).direction(dir));
        let line = buf.layout.lines().next().expect("line");
        let stops = crate::text::bidi::visual_stops_for_line(
            &line,
            &buf.layout,
            buf.align,
            buf.max_width_phys,
            1.0 / renderer.scale_factor(),
        );
        let leftmost = stops.first().expect("leftmost").byte;
        let rightmost = stops.last().expect("rightmost").byte;

        let mut forward = vec![leftmost];
        let mut c = leftmost;
        while let Some(next) = renderer.move_cursor_visual_right(&buf, c) {
            assert!(
                !forward.contains(&next),
                "visual right looped on {sample:?}: {forward:?} -> {next}"
            );
            let prev_x = renderer.get_cursor_pos(&buf, c).expect("prev").0;
            let next_x = renderer.get_cursor_pos(&buf, next).expect("next").0;
            assert!(
                next_x >= prev_x - 0.5,
                "visual right moved backwards on {sample:?}: {prev_x} -> {next_x}"
            );
            forward.push(next);
            c = next;
        }
        assert_eq!(
            c, rightmost,
            "visual right must reach rightmost stop on {sample:?}"
        );
        assert_eq!(
            forward.len(),
            stops.len(),
            "must visit every stop on {sample:?}"
        );

        let mut backward = vec![rightmost];
        let mut c = rightmost;
        while let Some(next) = renderer.move_cursor_visual_left(&buf, c) {
            assert!(
                !backward.contains(&next),
                "visual left looped on {sample:?}: {backward:?} -> {next}"
            );
            backward.push(next);
            c = next;
        }
        backward.reverse();
        assert_eq!(
            backward, forward,
            "visual left must mirror visual right on {sample:?}"
        );
    }

    // 3. Multi-line RTL: Left past leftmost of row 0 advances to rightmost of row 1.
    let ml = "שלום\nעולם";
    let ml_buf = renderer.shape_buffer(
        &TextRun::new(ml, 16.0, 20.0)
            .max_width(200.0)
            .direction(ResolvedDirection::Rtl),
    );
    let end_of_row0 = "שלום".len();
    let start_of_row1 = "שלום\n".len();
    assert_eq!(
        renderer.move_cursor_visual_left(&ml_buf, end_of_row0),
        Some(start_of_row1),
        "Left from end of RTL row 0 must wrap to start of row 1"
    );
    assert_eq!(
        renderer.move_cursor_visual_right(&ml_buf, start_of_row1),
        Some(end_of_row0),
        "Right from start of RTL row 1 must wrap back to end of row 0"
    );
}

#[test]
fn generic_font_families_resolve_and_do_not_inherit_sans_features() {
    let mut renderer = TextRenderer::new();

    // Case-insensitive CSS generic family names map to fontique GenericFamily variants.
    assert_eq!(
        TextRenderer::parse_generic_family("monospace"),
        Some(GenericFamily::Monospace)
    );
    assert_eq!(
        TextRenderer::parse_generic_family("MONOSPACE"),
        Some(GenericFamily::Monospace)
    );
    assert_eq!(
        TextRenderer::parse_generic_family("serif"),
        Some(GenericFamily::Serif)
    );
    assert_eq!(
        TextRenderer::parse_generic_family("sans-serif"),
        Some(GenericFamily::SansSerif)
    );
    assert_eq!(
        TextRenderer::parse_generic_family("cursive"),
        Some(GenericFamily::Cursive)
    );
    assert_eq!(
        TextRenderer::parse_generic_family("fantasy"),
        Some(GenericFamily::Fantasy)
    );
    assert_eq!(
        TextRenderer::parse_generic_family("NonexistentLuminaFontXYZ"),
        None
    );

    // When the host system provides a distinct monospace family, shaping
    // `font_family("monospace")` produces equal-advance monospace metrics both
    // at run level and on inline spans, and does not inherit Inter's default
    // font features.
    let sans_name = renderer.effective_family_name(None);
    let mono_name = renderer.effective_family_name(Some("monospace"));
    if mono_name != sans_name {
        let sans_i_buf = renderer.shape_buffer(&TextRun::new("iiii", 16.0, 20.0));
        let sans_w_buf = renderer.shape_buffer(&TextRun::new("WWWW", 16.0, 20.0));
        let (sans_i, _) = renderer.measure(&sans_i_buf);
        let (sans_w, _) = renderer.measure(&sans_w_buf);
        assert!(
            sans_w > sans_i + 4.0,
            "proportional sans-serif should make W wider than i ({sans_i} vs {sans_w})"
        );

        let mono_i_buf =
            renderer.shape_buffer(&TextRun::new("iiii", 16.0, 20.0).font_family("monospace"));
        let mono_w_buf =
            renderer.shape_buffer(&TextRun::new("WWWW", 16.0, 20.0).font_family("monospace"));
        let (mono_i, _) = renderer.measure(&mono_i_buf);
        let (mono_w, _) = renderer.measure(&mono_w_buf);
        assert!(
            (mono_w - mono_i).abs() <= 0.25,
            "generic monospace run should give equal advances for i and W ({mono_i} vs {mono_w})"
        );

        // Inline span switching to monospace must also shape with monospace advances.
        let span_text = "x iiii WWWW";
        let spans = vec![
            crate::api::StyledSpan::new(
                2..6,
                crate::api::SpanStyle::new().font_family("monospace"),
            ),
            crate::api::StyledSpan::new(
                7..11,
                crate::api::SpanStyle::new().font_family("monospace"),
            ),
        ];
        let buf = renderer.shape_buffer(&TextRun::new(span_text, 16.0, 20.0).spans(&spans));
        let glyphs = buf.shaped_glyphs();
        let i_adv: f32 = glyphs
            .iter()
            .filter(|g| g.byte_range.start >= 2 && g.byte_range.end <= 6)
            .map(|g| g.advance)
            .sum();
        let w_adv: f32 = glyphs
            .iter()
            .filter(|g| g.byte_range.start >= 7 && g.byte_range.end <= 11)
            .map(|g| g.advance)
            .sum();
        assert!(
            (w_adv - i_adv).abs() <= 0.25,
            "inline monospace spans should have equal advances for i and W ({i_adv} vs {w_adv})"
        );

        // Inter's default features (e.g. cv05) must not leak to monospace.
        assert!(
            renderer.resolve_font_features(&mono_name, None).is_empty(),
            "monospace family {mono_name:?} should not inherit Inter's default features"
        );
    }

    // In bundled-only mode (mirroring WASM where no system monospace face is
    // installed), generic "monospace" must fall back cleanly with real glyphs
    // (zero `.notdef`).
    let mut bundled = TextRenderer::new_bundled();
    let buf = bundled.shape_buffer(&TextRun::new("code", 16.0, 20.0).font_family("monospace"));
    let glyphs = buf.shaped_glyphs();
    assert_eq!(glyphs.len(), 4);
    assert!(
        glyphs.iter().all(|g| g.glyph_id != 0),
        "bundled fallback must not produce .notdef glyphs"
    );
}

#[test]
fn non_crlf_bidi_paragraph_separators_do_not_panic_on_direction_mismatch() {
    let mut renderer = TextRenderer::new_bundled();

    // Exact text payload from CI fuzz_text_shaping crash-6f2be209eeed1458bc355f9d44a102155a051718.
    let fuzz_crash = "80410\u{FFFD}0ا 👯\u{200D}👧 👯\u{200D}\u{FFFD}\u{FFFD}\u{2029}\u{FFFD}\u{FFFD}\u{200D}\u{FFFD}";
    let buf = renderer.create_buffer_with_width(fuzz_crash, 1.0, 1.0, 1.0);
    let _ = renderer.get_cursor_pos(&buf, 0);
    let _ = renderer.get_cursor_pos(&buf, fuzz_crash.len());
    let _ = renderer.hit_test(&buf, 10.0, 10.0);

    // Every non-CRLF Unicode BidiClass::B separator between RTL and LTR runs.
    for sep in ['\u{001C}', '\u{001D}', '\u{001E}', '\u{0085}', '\u{2029}'] {
        let rtl_then_ltr = format!("مرحبا{sep}hello");
        let ltr_then_rtl = format!("hello{sep}مرحبا");
        for sample in [&rtl_then_ltr, &ltr_then_rtl] {
            let b = renderer.create_buffer(sample, 16.0, 20.0);
            let (_, y0, _) = renderer
                .get_cursor_pos(&b, 0)
                .expect("cursor pos at byte 0");
            let second_line_byte = sample.find(sep).expect("sep") + sep.len_utf8();
            let (_, y1, _) = renderer
                .get_cursor_pos(&b, second_line_byte)
                .expect("cursor pos at second paragraph start");
            let (_, y_end, _) = renderer
                .get_cursor_pos(&b, sample.len())
                .expect("cursor pos at end");
            // parley breaks paragraphs on `\n`, `\r`, `\u{2028}`, and `\u{2029}`;
            // control/information separators (0x1C..=0x1E, 0x85) shape and
            // position cursors cleanly without panicking.
            if sep == '\u{2029}' {
                assert!(
                    y1 > y0 && (y_end - y1).abs() < 0.01,
                    "expected byte offset after {sep:?} to land on second paragraph (y0={y0}, y1={y1}, y_end={y_end})"
                );
            } else {
                assert!(y1 >= y0 && y_end >= y1);
            }

            #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
            {
                // EditTextLayout must reconstruct the exact original raw text and byte offsets.
                let edit_layout = crate::a11y::text_layout::EditTextLayout::from_buffer(
                    &b,
                    [0.0, 0.0],
                    1.0,
                    None,
                );
                assert_eq!(edit_layout.text, *sample);
            }

            // Explicit LTR and RTL overrides plus styled spans across the separator.
            for dir in [
                crate::api::ResolvedDirection::Ltr,
                crate::api::ResolvedDirection::Rtl,
            ] {
                let spans = [crate::api::StyledSpan::new(
                    second_line_byte..sample.len(),
                    crate::api::SpanStyle::new().underline(),
                )];
                let styled = renderer.shape_buffer(
                    &TextRun::new(sample, 16.0, 20.0)
                        .direction(dir)
                        .spans(&spans),
                );
                assert!(renderer.get_cursor_pos(&styled, sample.len()).is_some());
            }

            let mut reusable = renderer.create_buffer("init", 16.0, 20.0);
            renderer.set_buffer_text(&mut reusable, sample);
            assert!(
                renderer.get_cursor_pos(&reusable, sample.len()).is_some(),
                "set_buffer_text cursor pos missing for {sample:?}"
            );
            #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
            {
                let reusable_layout = crate::a11y::text_layout::EditTextLayout::from_buffer(
                    &reusable,
                    [0.0, 0.0],
                    1.0,
                    None,
                );
                assert_eq!(reusable_layout.text, *sample);
            }
        }
    }
}

#[test]
fn text_shaping_fuzz_adversarial_bidi_and_separator_combinations() {
    const TOKENS: &[&str] = &[
        "a",
        "80410",
        "ا",
        "مرحبا",
        "שלום",
        " ",
        "\t",
        "\n",
        "\r",
        "\r\n",
        "\n\r",
        "\u{001C}",
        "\u{001D}",
        "\u{001E}",
        "\u{0085}",
        "\u{2028}",
        "\u{2029}",
        "\u{200D}",
        "\u{200E}",
        "\u{200F}",
        "\u{202A}",
        "\u{202B}",
        "\u{202C}",
        "\u{2066}",
        "\u{2067}",
        "\u{2068}",
        "\u{2069}",
        "\u{FFFD}",
        "👯\u{200D}👧",
    ];

    let mut renderer = TextRenderer::new_bundled();
    let mut state: u64 = 0x5EED_F022_B1D1_2029;
    let mut next_u64 = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        state
    };

    for case in 0..256 {
        let len = (next_u64() as usize % 18) + 1;
        let mut s = String::new();
        for _ in 0..len {
            let idx = (next_u64() >> 32) as usize % TOKENS.len();
            s.push_str(TOKENS[idx]);
        }
        let font_size = [1.0_f32, 12.0, 16.0, 64.0][case % 4];
        let line_height = [1.0_f32, 16.0, 24.0, 80.0][(case / 4) % 4];
        let buf = match case % 3 {
            0 => renderer.create_buffer(&s, font_size, line_height),
            1 => renderer.create_buffer_with_width(&s, font_size, line_height, 1.0),
            _ => renderer.create_buffer_with_width(&s, font_size, line_height, 120.0),
        };
        let _ = renderer.get_cursor_pos(&buf, 0);
        let _ = renderer.get_cursor_pos(&buf, s.len());
        let _ = renderer.hit_test(&buf, 10.0, 10.0);
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        {
            let layout =
                crate::a11y::text_layout::EditTextLayout::from_buffer(&buf, [0.0, 0.0], 1.0, None);
            assert_eq!(layout.text, s, "raw text mismatch on case {case}");
        }
    }
}

#[test]
fn font_variations_builder_merge_and_cache_key_distinction() {
    use crate::api::FontVariations;

    let base = FontVariations::new().weight(500.0).optical_size(14.0);
    assert!(!base.is_empty());
    assert!(base.contains_tag(b"wght"));
    assert!(base.contains_tag(b"opsz"));
    assert!(!base.contains_tag(b"wdth"));

    let overlay = FontVariations::new()
        .optical_size(28.0)
        .width(85.0)
        .grade(50.0)
        .set(b"CASL", 1.0);
    let merged = base.merged_with(&overlay);
    assert_eq!(merged.as_slice().len(), 5);
    assert_eq!(
        merged
            .as_slice()
            .iter()
            .find(|v| &v.tag == b"opsz")
            .map(|v| v.value),
        Some(28.0)
    );
    assert_eq!(
        merged
            .as_slice()
            .iter()
            .find(|v| &v.tag == b"wght")
            .map(|v| v.value),
        Some(500.0)
    );

    let mut renderer = TextRenderer::new_bundled();
    let v1 = FontVariations::new().weight(400.0);
    let v2 = FontVariations::new().weight(700.0);
    let _ = renderer.shape_buffer(&TextRun::new("Hello", 16.0, 20.0).font_variations(&v1));
    let _ = renderer.shape_buffer(&TextRun::new("Hello", 16.0, 20.0).font_variations(&v2));
    assert_eq!(
        renderer.buffer_cache_stats().entries,
        2,
        "distinct FontVariations must occupy distinct buffer cache entries"
    );
}

#[test]
fn automatic_optical_sizing_injects_opsz_unless_explicitly_overridden() {
    use crate::api::FontVariations;

    let auto_vars = TextRenderer::resolve_font_variations(13.0, None);
    assert_eq!(auto_vars.len(), 1);
    assert_eq!(auto_vars[0].tag.to_bytes(), *b"opsz");
    assert!((auto_vars[0].value - 13.0).abs() < 1e-5);

    let explicit = FontVariations::new().optical_size(32.0).weight(600.0);
    let resolved = TextRenderer::resolve_font_variations(13.0, Some(&explicit));
    assert_eq!(resolved.len(), 2);
    assert_eq!(
        resolved
            .iter()
            .find(|v| v.tag.to_bytes() == *b"opsz")
            .map(|v| v.value),
        Some(32.0)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_system_variable_font_applies_optical_sizing_and_weight_variations() {
    use crate::api::FontVariations;

    let Ok(sf_bytes) = std::fs::read("/System/Library/Fonts/SFNS.ttf") else {
        return;
    };
    let mut renderer = renderer_without_system_fonts();
    assert!(
        renderer.load_font_data(sf_bytes),
        "SFNS.ttf should load into fontique"
    );

    let text = "The quick brown fox jumps over the lazy dog 0123456789";
    let opsz_13 = FontVariations::new().optical_size(13.0);
    let opsz_28 = FontVariations::new().optical_size(28.0);
    let buf_text = renderer.shape_buffer(
        &TextRun::new(text, 24.0, 30.0)
            .font_family("System Font")
            .font_variations(&opsz_13),
    );
    let buf_display = renderer.shape_buffer(
        &TextRun::new(text, 24.0, 30.0)
            .font_family("System Font")
            .font_variations(&opsz_28),
    );
    let (w_text, _) = renderer.measure(&buf_text);
    let (w_display, _) = renderer.measure(&buf_display);
    // SF Pro Text (opsz=13) has wider sidebearings/proportions than SF Pro Display (opsz=28).
    assert!(
        (w_text - w_display).abs() > 1.0,
        "opsz=13 ({w_text}) and opsz=28 ({w_display}) must produce distinct shaped widths on SFNS"
    );

    // Automatic optical sizing at 13px must match explicit opsz=13 at 13px.
    let buf_auto_13 =
        renderer.shape_buffer(&TextRun::new(text, 13.0, 16.0).font_family("System Font"));
    let buf_explicit_13 = renderer.shape_buffer(
        &TextRun::new(text, 13.0, 16.0)
            .font_family("System Font")
            .font_variations(&opsz_13),
    );
    let (w_auto_13, _) = renderer.measure(&buf_auto_13);
    let (w_exp_13, _) = renderer.measure(&buf_explicit_13);
    assert!(
        (w_auto_13 - w_exp_13).abs() < 0.01,
        "auto opsz at 13px ({w_auto_13}) should match explicit opsz=13 ({w_exp_13})"
    );
}

#[test]
fn end_and_middle_ellipsize_truncate_to_budget_with_styled_spans() {
    use crate::api::{Color, StyledSpan, TextOverflow};

    let mut renderer = TextRenderer::new_bundled();
    let text = "very_long_identifier_name_that_exceeds_its_box.rs";
    let spans = [
        StyledSpan::color(0..9, Color::rgb(255, 100, 100)),
        StyledSpan::color(text.len() - 3..text.len(), Color::rgb(100, 200, 255)),
    ];

    let end_buf = renderer.shape_buffer(
        &TextRun::new(text, 16.0, 20.0)
            .max_width(140.0)
            .overflow(TextOverflow::Ellipsis)
            .spans(&spans),
    );
    assert_eq!(end_buf.line_count(), 1);
    assert!(end_buf.text().ends_with('…'), "got {:?}", end_buf.text());
    assert!(renderer.measure(&end_buf).0 <= 140.5);

    let mid_buf = renderer.shape_buffer(
        &TextRun::new(text, 16.0, 20.0)
            .max_width(140.0)
            .overflow(TextOverflow::MiddleEllipsis)
            .spans(&spans),
    );
    assert_eq!(mid_buf.line_count(), 1);
    assert!(mid_buf.text().contains('…'), "got {:?}", mid_buf.text());
    assert!(
        mid_buf.text().starts_with("very") && mid_buf.text().ends_with(".rs"),
        "middle ellipsis should keep prefix and suffix, got {:?}",
        mid_buf.text()
    );
    assert!(renderer.measure(&mid_buf).0 <= 140.5);
}
