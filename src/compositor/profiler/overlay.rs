//! Profiler overlay — visual output for compositor-level users.
//!
//! Generates quads (and optionally text) from profiler data, positioned
//! at a caller-specified origin. No layout system, no widgets — just
//! absolute-positioned primitives that the caller renders alongside
//! their existing content.
//!
//! # Example
//!
//! ```ignore
//! use lumina::compositor::profiler::overlay;
//!
//! // Generate bar chart quads
//! let quads = overlay::overlay_quads(&profiler, [10.0, 10.0], 60.0, 1000.0);
//!
//! // Queue text labels (requires `text` feature)
//! overlay::overlay_text(&profiler, &mut compositor, [10.0, 10.0], 60.0, 1000.0);
//! ```
//!
//! # Borrow Note
//!
//! [`overlay_quads`] takes `&Profiler` and returns owned quads — no
//! compositor needed. [`overlay_text`] takes both `&Profiler` and
//! `&mut Compositor`. When the profiler lives inside the compositor
//! (as with Lumina's built-in compositor), the caller must avoid
//! overlapping borrows — see the function docs for the pattern.

use crate::api::Color;
use crate::backend::buffers::{QuadInstance, RenderLayer};

use super::Profiler;

// ── Layout constants (logical pixels) ──────────────────────────────

/// Padding inside the overlay panel.
const PADDING: f32 = 4.0;

/// Width of each frame bar (1px per frame in history).
const BAR_WIDTH: f32 = 1.0;

/// Height of the bar chart area.
const CHART_HEIGHT: f32 = 48.0;

/// Corner radius of the background panel.
const CORNER_RADIUS: f32 = 4.0;

/// Gap between chart bottom and first text line.
#[cfg(feature = "text")]
const TEXT_GAP: f32 = 2.0;

/// Font size for overlay labels.
#[cfg(feature = "text")]
const TEXT_SIZE: f32 = 10.0;

/// Line height for overlay labels.
#[cfg(feature = "text")]
const TEXT_LINE_HEIGHT: f32 = 13.0;

// ── Colors ──────────────────────────────────────────────────────────

/// Semi-transparent dark charcoal background (linear values ≈ sRGB #101018).
const BG_COLOR: Color = Color::linear(0.005, 0.005, 0.009, 0.88);

/// Bar color: under 50% of frame budget.
const BAR_GREEN: Color = Color::hex(0x22C55E);

/// Bar color: 50–100% of frame budget.
const BAR_YELLOW: Color = Color::hex(0xEAB308);

/// Bar color: over frame budget.
const BAR_RED: Color = Color::hex(0xEF4444);

/// Horizontal budget line.
const BUDGET_LINE_COLOR: Color = Color::linear(1.0, 1.0, 1.0, 0.4);

/// Label text color (crisp off-white).
#[cfg(feature = "text")]
const TEXT_COLOR: Color = Color::linear(0.90, 0.92, 0.96, 1.0);

// ── Dimension helpers ───────────────────────────────────────────────

/// Total width of the overlay for a given history capacity.
pub fn overlay_width(history_capacity: usize) -> f32 {
    PADDING * 2.0 + history_capacity as f32 * BAR_WIDTH
}

/// Total height of the overlay.
///
/// Includes the text area when the `text` feature is enabled.
pub fn overlay_height() -> f32 {
    #[cfg(feature = "text")]
    {
        PADDING + CHART_HEIGHT + TEXT_GAP + TEXT_LINE_HEIGHT * 2.0 + PADDING
    }
    #[cfg(not(feature = "text"))]
    {
        PADDING * 2.0 + CHART_HEIGHT
    }
}

// ── Core API ────────────────────────────────────────────────────────

/// Generates profiler overlay quads positioned at `origin`.
///
/// Returns quads for the background panel, frame time bar chart, and
/// budget line. The caller renders these with their existing render
/// call — no special pass needed.
///
/// Each bar is 1 logical pixel wide, height proportional to frame time.
/// Color indicates budget usage: green (under 50%), yellow (50–100%),
/// red (over budget). A horizontal line marks the target frame time.
///
/// Bars are right-aligned within the chart so the newest frame is
/// always at the right edge.
pub fn overlay_quads(
    profiler: &Profiler,
    origin: [f32; 2],
    target_fps: f32,
    z_index: f32,
) -> Vec<QuadInstance> {
    let history = profiler.history();
    if history.is_empty() {
        return Vec::new();
    }

    let budget_us = 1_000_000.0_f64 / target_fps as f64;

    // Chart ceiling: at least 2× budget so under-budget frames use the
    // bottom half, with headroom for spikes above budget.
    let max_time = history
        .iter()
        .map(|f| f.wall_time_us)
        .fold(0.0_f64, f64::max);
    let ceiling = f64::max(budget_us * 2.0, max_time);

    let chart_width = history.capacity() as f32 * BAR_WIDTH;
    let total_width = PADDING * 2.0 + chart_width;
    let total_height = overlay_height();

    let [ox, oy] = origin;
    let chart_x = ox + PADDING;
    let chart_y = oy + PADDING;
    let chart_bottom = chart_y + CHART_HEIGHT;

    // Right-align bars so the newest frame is always at the right edge.
    let bar_offset = (history.capacity() - history.len()) as f32 * BAR_WIDTH;

    let mut quads = Vec::with_capacity(history.len() + 2);

    // Background panel
    quads.push(
        QuadInstance::new()
            .at(ox, oy)
            .z(z_index)
            .size(total_width, total_height)
            .color(BG_COLOR)
            .corner_radius(CORNER_RADIUS)
            .layer(RenderLayer::Overlay),
    );

    // Frame time bars (oldest → newest, right-aligned)
    for (i, frame) in history.iter().enumerate() {
        let fraction = (frame.wall_time_us / ceiling) as f32;
        let bar_height = (fraction * CHART_HEIGHT).max(1.0);
        let color = bar_color(frame.wall_time_us, budget_us);

        quads.push(
            QuadInstance::new()
                .at(
                    chart_x + bar_offset + i as f32 * BAR_WIDTH,
                    chart_bottom - bar_height,
                )
                .z(z_index + 0.1)
                .size(BAR_WIDTH, bar_height)
                .color(color)
                .layer(RenderLayer::Overlay),
        );
    }

    // Budget line
    let budget_fraction = (budget_us / ceiling) as f32;
    let budget_y = chart_bottom - budget_fraction * CHART_HEIGHT;
    quads.push(
        QuadInstance::new()
            .at(chart_x, budget_y)
            .z(z_index + 0.2)
            .size(chart_width, 1.0)
            .color(BUDGET_LINE_COLOR)
            .layer(RenderLayer::Overlay),
    );

    quads
}

/// Queues profiler overlay text (FPS, frame time, CPU/GPU summary).
///
/// Queues two text lines below the bar chart:
/// - Line 1: `"60 fps / 8.2ms"` — average FPS and frame time
/// - Line 2: `"CPU 4.1ms  GPU 1.2ms"` — instrumented CPU/GPU time
///
/// Call before the render pass.
///
/// # Borrow Pattern
///
/// When the profiler lives inside the compositor, extract the summary
/// data first to avoid overlapping borrows:
///
/// ```ignore
/// // 1. Get quads while profiler is immutably borrowed
/// let quads = overlay::overlay_quads(compositor.profiler(), origin, fps, z);
/// // 2. Extract summary (owned, releases the borrow)
/// let summary = compositor.profiler().summary();
/// // 3. Now safe to mutably borrow compositor for text
/// // ... or use the pre-extracted summary with your own text calls
/// ```
#[cfg(feature = "text")]
pub fn overlay_text(
    profiler: &Profiler,
    compositor: &mut crate::compositor::Compositor,
    origin: [f32; 2],
    target_fps: f32,
    z_index: f32,
) {
    let _ = target_fps;
    let Some((fps_line, detail_line)) = text_lines(profiler) else {
        return;
    };

    let tl = text_layout(origin, z_index);

    let tabular = crate::api::FontFeatures::new().tabular_figures();

    compositor
        .text(&fps_line)
        .at(tl.fps_origin[0], tl.fps_origin[1])
        .z(tl.z_index)
        .size(tl.font_size)
        .color(tl.color)
        .font_features(tabular.clone())
        .layer(tl.layer)
        .queue();

    compositor
        .text(&detail_line)
        .at(tl.detail_origin[0], tl.detail_origin[1])
        .z(tl.z_index)
        .size(tl.font_size)
        .color(tl.color)
        .font_features(tabular)
        .layer(tl.layer)
        .queue();
}

// ── Renderer-level convenience ──────────────────────────────────────

/// Layout information for positioning overlay text lines.
///
/// Returned by [`text_layout`]. Use alongside [`text_lines`] to render
/// profiler text through any text API (Renderer, Compositor, or custom)
/// without hardcoding the overlay's internal layout constants.
///
/// ```ignore
/// let layout = overlay::text_layout(origin, z);
/// let tabular = lumina::FontFeatures::new().tabular_figures();
/// if let Some((fps, detail)) = overlay::text_lines(&profiler) {
///     renderer.text(&fps)
///         .at(layout.fps_origin[0], layout.fps_origin[1])
///         .z(layout.z_index)
///         .size(layout.font_size)
///         .color(layout.color)
///         .font_features(tabular.clone())
///         .layer(layout.layer)
///         .queue();
///     renderer.text(&detail)
///         .at(layout.detail_origin[0], layout.detail_origin[1])
///         .z(layout.z_index)
///         .size(layout.font_size)
///         .color(layout.color)
///         .font_features(tabular)
///         .layer(layout.layer)
///         .queue();
/// }
/// ```
#[cfg(feature = "text")]
pub struct OverlayTextLayout {
    /// Top-left position for the FPS / frame time line.
    pub fps_origin: [f32; 2],
    /// Top-left position for the CPU / GPU detail line.
    pub detail_origin: [f32; 2],
    /// Z-index for text (above bars and budget line).
    pub z_index: f32,
    /// Font size in logical pixels.
    pub font_size: f32,
    /// Text color.
    pub color: Color,
    /// Render layer.
    pub layer: RenderLayer,
}

/// Computes text positions for the overlay at `origin`.
///
/// Returns layout information that pairs with [`text_lines`] for
/// rendering overlay text through any text API. This avoids callers
/// needing to reconstruct internal layout constants.
#[cfg(feature = "text")]
pub fn text_layout(origin: [f32; 2], z_index: f32) -> OverlayTextLayout {
    let [ox, oy] = origin;
    let text_y = oy + PADDING + CHART_HEIGHT + TEXT_GAP;
    OverlayTextLayout {
        fps_origin: [ox + PADDING, text_y],
        detail_origin: [ox + PADDING, text_y + TEXT_LINE_HEIGHT],
        z_index: z_index + 0.3,
        font_size: TEXT_SIZE,
        color: TEXT_COLOR,
        layer: RenderLayer::Overlay,
    }
}

/// Returns the overlay text content without requiring a mutable compositor.
///
/// Produces the same two lines that [`overlay_text`] would queue:
/// - Line 1: `"60 fps / 8.2ms"` — average FPS and frame time
/// - Line 2: `"CPU 4.1ms  GPU 1.2ms"` — instrumented CPU/GPU breakdown
///
/// This is the borrow-safe path: extract text while holding `&Profiler`,
/// then queue it via `renderer.text()` or `compositor.text()` separately.
pub fn text_lines(profiler: &Profiler) -> Option<(String, String)> {
    let summary = profiler.summary()?;

    // Quantize values to discrete steps so the formatted strings stay stable
    // across frames, reducing text measurement cache misses.
    let frame_ms = quantize_ms(summary.frame_time.avg / 1000.0);
    let fps_line = if summary.fps >= 0.5 || summary.frame_count < 2 {
        format!("{:.0} fps / {:.1}ms", summary.fps.round(), frame_ms)
    } else {
        format!("-- fps / {:.1}ms", frame_ms)
    };

    let cpu_us: f64 = summary.cpu_phases.iter().map(|(_, stat)| stat.avg).sum();
    let cpu_ms = quantize_ms(cpu_us / 1000.0);
    let gpu_part = if summary.gpu_time.avg > 0.0 {
        let gpu_ms = quantize_ms(summary.gpu_time.avg / 1000.0);
        format!("  GPU {:.1}ms", gpu_ms)
    } else {
        String::new()
    };
    let detail_line = format!("CPU {:.1}ms{}", cpu_ms, gpu_part);

    Some((fps_line, detail_line))
}

/// Quantize a millisecond value to a discrete step to reduce text cache churn.
fn quantize_ms(ms: f64) -> f64 {
    if ms >= 10.0 {
        (ms * 10.0).round() / 10.0 // nearest 0.1ms
    } else {
        (ms * 20.0).round() / 20.0 // nearest 0.05ms
    }
}

/// Like [`overlay_quads`], but returns public [`Quad`](crate::Quad) objects for use
/// with [`Frame::quads`](crate::backend::Frame::quads).
///
/// Use this when rendering through the [`Renderer`](crate::Renderer)
/// API (examples, apps). Use [`overlay_quads`] when working directly
/// with the [`Compositor`](crate::compositor::Compositor).
pub fn render_quads(
    profiler: &Profiler,
    origin: [f32; 2],
    target_fps: f32,
    z_index: f32,
) -> Vec<crate::Quad> {
    overlay_quads(profiler, origin, target_fps, z_index)
        .into_iter()
        .map(|qi| {
            crate::Quad::new()
                .at(qi.position[0], qi.position[1])
                .z(qi.position[2])
                .size(qi.size[0], qi.size[1])
                .color(qi.color)
                .corner_radii(qi.radii)
                .layer(qi.render_layer())
        })
        .collect()
}

// ── Internal ────────────────────────────────────────────────────────

/// Returns the bar color based on frame time relative to budget.
fn bar_color(wall_time_us: f64, budget_us: f64) -> Color {
    let usage = wall_time_us / budget_us;
    if usage <= 0.5 {
        BAR_GREEN
    } else if usage <= 1.0 {
        BAR_YELLOW
    } else {
        BAR_RED
    }
}

// ── Tests ───────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::profiler::test_helpers::*;

    // ── Structural tests ────────────────────────────────────────────

    #[test]
    fn empty_profiler_returns_empty() {
        let profiler = Profiler::new();
        let quads = overlay_quads(&profiler, [0.0, 0.0], 60.0, 0.0);
        assert!(quads.is_empty());
    }

    #[test]
    fn single_frame_produces_three_quads() {
        let profiler = profiler_with_times(&[8000.0]);
        let quads = overlay_quads(&profiler, [0.0, 0.0], 60.0, 0.0);
        // background + 1 bar + budget line
        assert_eq!(quads.len(), 3);
    }

    #[test]
    fn quad_count_matches_frame_count() {
        for n in [1, 5, 50, 300] {
            let times: Vec<f64> = (0..n).map(|i| 5000.0 + i as f64 * 100.0).collect();
            let profiler = profiler_with_times(&times);
            let quads = overlay_quads(&profiler, [0.0, 0.0], 60.0, 0.0);
            assert_eq!(
                quads.len(),
                n + 2,
                "expected {} quads for {} frames",
                n + 2,
                n
            );
        }
    }

    // ── Color tests ─────────────────────────────────────────────────

    #[test]
    fn bar_color_green_under_half_budget() {
        // 60fps budget = 16667µs, 25% usage = 4167µs
        assert_eq!(bar_color(4167.0, 16667.0), BAR_GREEN);
        // Exactly 50% → green (boundary)
        assert_eq!(bar_color(8333.0, 16667.0), BAR_GREEN);
    }

    #[test]
    fn bar_color_yellow_half_to_full_budget() {
        // 60% usage
        assert_eq!(bar_color(10000.0, 16667.0), BAR_YELLOW);
        // Exactly 100% → yellow (boundary)
        assert_eq!(bar_color(16667.0, 16667.0), BAR_YELLOW);
    }

    #[test]
    fn bar_color_red_over_budget() {
        // 120% usage
        assert_eq!(bar_color(20000.0, 16667.0), BAR_RED);
        // Just barely over
        assert_eq!(bar_color(16668.0, 16667.0), BAR_RED);
    }

    #[test]
    fn frame_bars_colored_by_budget() {
        // 60fps budget ≈ 16667µs
        let profiler = profiler_with_times(&[
            4000.0,  // green (24%)
            12000.0, // yellow (72%)
            25000.0, // red (150%)
        ]);
        let quads = overlay_quads(&profiler, [0.0, 0.0], 60.0, 0.0);
        // quads[0] = background, quads[1..4] = bars, quads[4] = budget line
        assert_eq!(quads[1].color, BAR_GREEN);
        assert_eq!(quads[2].color, BAR_YELLOW);
        assert_eq!(quads[3].color, BAR_RED);
    }

    // ── Budget line tests ───────────────────────────────────────────

    #[test]
    fn budget_line_at_half_height_when_all_under_budget() {
        // All frames well under budget → ceiling = 2 × budget
        // Budget line at budget / (2×budget) = 0.5 of chart height
        let profiler = profiler_with_times(&[5000.0, 6000.0, 7000.0]);
        let quads = overlay_quads(&profiler, [0.0, 0.0], 60.0, 100.0);
        let budget_quad = quads.last().unwrap();

        let chart_bottom = PADDING + CHART_HEIGHT;
        let expected_y = chart_bottom - 0.5 * CHART_HEIGHT;
        assert!(
            (budget_quad.position[1] - expected_y).abs() < 0.01,
            "budget line y={}, expected {}",
            budget_quad.position[1],
            expected_y,
        );
    }

    #[test]
    fn budget_line_has_correct_width() {
        let profiler = profiler_with_times(&[8000.0]);
        let quads = overlay_quads(&profiler, [0.0, 0.0], 60.0, 0.0);
        let budget_quad = quads.last().unwrap();
        let expected_width = profiler.history().capacity() as f32 * BAR_WIDTH;
        assert!(
            (budget_quad.size[0] - expected_width).abs() < f32::EPSILON,
            "budget line width={}, expected {}",
            budget_quad.size[0],
            expected_width,
        );
        assert!((budget_quad.size[1] - 1.0).abs() < f32::EPSILON);
    }

    // ── Bar geometry tests ──────────────────────────────────────────

    #[test]
    fn bars_right_aligned() {
        let profiler = profiler_with_times(&[8000.0, 9000.0]);
        let capacity = profiler.history().capacity();
        let quads = overlay_quads(&profiler, [10.0, 20.0], 60.0, 0.0);

        // First bar should be offset from the left by (capacity - 2) pixels
        let expected_x = 10.0 + PADDING + (capacity - 2) as f32 * BAR_WIDTH;
        assert!(
            (quads[1].position[0] - expected_x).abs() < 0.01,
            "first bar x={}, expected {}",
            quads[1].position[0],
            expected_x,
        );

        // Second bar one pixel to the right
        let expected_x2 = expected_x + BAR_WIDTH;
        assert!(
            (quads[2].position[0] - expected_x2).abs() < 0.01,
            "second bar x={}, expected {}",
            quads[2].position[0],
            expected_x2,
        );
    }

    #[test]
    fn bar_height_proportional_to_frame_time() {
        // Two frames: one at half the other's time
        let profiler = profiler_with_times(&[5000.0, 10000.0]);
        let quads = overlay_quads(&profiler, [0.0, 0.0], 60.0, 0.0);

        let bar_a = &quads[1];
        let bar_b = &quads[2];
        let ratio = bar_b.size[1] / bar_a.size[1];
        assert!(
            (ratio - 2.0).abs() < 0.01,
            "expected 2:1 height ratio, got {:.3}",
            ratio,
        );
    }

    #[test]
    fn bar_minimum_height_one_pixel() {
        // Frame with near-zero time should still have 1px bar
        let profiler = profiler_with_times(&[0.001]);
        let quads = overlay_quads(&profiler, [0.0, 0.0], 60.0, 0.0);
        assert!(
            (quads[1].size[1] - 1.0).abs() < f32::EPSILON,
            "minimum bar height should be 1.0, got {}",
            quads[1].size[1],
        );
    }

    #[test]
    fn ceiling_adjusts_for_spikes() {
        let budget_us = 1_000_000.0 / 60.0; // ~16667µs
        // One frame at 5× budget → ceiling must exceed 2× budget
        let spike = budget_us * 5.0;
        let profiler = profiler_with_times(&[5000.0, spike]);
        let quads = overlay_quads(&profiler, [0.0, 0.0], 60.0, 0.0);

        // Spike bar should use full chart height (fraction ≈ 1.0)
        let spike_bar = &quads[2];
        assert!(
            (spike_bar.size[1] - CHART_HEIGHT).abs() < 0.01,
            "spike bar height={}, expected chart height {}",
            spike_bar.size[1],
            CHART_HEIGHT,
        );
    }

    // ── Layer and z-index tests ─────────────────────────────────────

    #[test]
    fn all_quads_on_overlay_layer() {
        let profiler = profiler_with_times(&[8000.0, 12000.0, 20000.0]);
        let quads = overlay_quads(&profiler, [0.0, 0.0], 60.0, 50.0);
        for (i, quad) in quads.iter().enumerate() {
            assert_eq!(
                quad.render_layer(),
                RenderLayer::Overlay,
                "quad {} should be on Overlay layer",
                i,
            );
        }
    }

    #[test]
    fn z_ordering_background_below_bars_below_budget() {
        let profiler = profiler_with_times(&[8000.0]);
        let z = 100.0;
        let quads = overlay_quads(&profiler, [0.0, 0.0], 60.0, z);

        let bg_z = quads[0].position[2];
        let bar_z = quads[1].position[2];
        let budget_z = quads[2].position[2];

        assert!(
            bg_z < bar_z,
            "background z ({}) should be below bar z ({})",
            bg_z,
            bar_z
        );
        assert!(
            bar_z < budget_z,
            "bar z ({}) should be below budget z ({})",
            bar_z,
            budget_z
        );
    }

    #[test]
    fn z_index_offset_from_origin() {
        let profiler = profiler_with_times(&[8000.0]);
        let z = 500.0;
        let quads = overlay_quads(&profiler, [0.0, 0.0], 60.0, z);

        assert!((quads[0].position[2] - 500.0).abs() < f32::EPSILON);
        assert!((quads[1].position[2] - 500.1).abs() < 0.01);
        assert!((quads[2].position[2] - 500.2).abs() < 0.01);
    }

    // ── Background tests ────────────────────────────────────────────

    #[test]
    fn background_position_and_size() {
        let profiler = profiler_with_times(&[8000.0]);
        let quads = overlay_quads(&profiler, [50.0, 100.0], 60.0, 0.0);
        let bg = &quads[0];

        assert!((bg.position[0] - 50.0).abs() < f32::EPSILON);
        assert!((bg.position[1] - 100.0).abs() < f32::EPSILON);

        let expected_w = overlay_width(profiler.history().capacity());
        let expected_h = overlay_height();
        assert!(
            (bg.size[0] - expected_w).abs() < f32::EPSILON,
            "bg width={}, expected {}",
            bg.size[0],
            expected_w,
        );
        assert!(
            (bg.size[1] - expected_h).abs() < f32::EPSILON,
            "bg height={}, expected {}",
            bg.size[1],
            expected_h,
        );
    }

    #[test]
    fn background_has_corner_radius() {
        let profiler = profiler_with_times(&[8000.0]);
        let quads = overlay_quads(&profiler, [0.0, 0.0], 60.0, 0.0);
        let bg = &quads[0];
        for r in bg.radii {
            assert!((r - CORNER_RADIUS).abs() < f32::EPSILON);
        }
    }

    // ── Dimension helper tests ──────────────────────────────────────

    #[test]
    fn overlay_width_for_default_capacity() {
        let expected = PADDING * 2.0 + 300.0 * BAR_WIDTH;
        assert!((overlay_width(300) - expected).abs() < f32::EPSILON);
    }

    #[test]
    fn overlay_width_for_custom_capacity() {
        let expected = PADDING * 2.0 + 100.0 * BAR_WIDTH;
        assert!((overlay_width(100) - expected).abs() < f32::EPSILON);
    }

    #[test]
    fn overlay_height_consistent_with_background() {
        let profiler = profiler_with_times(&[8000.0]);
        let quads = overlay_quads(&profiler, [0.0, 0.0], 60.0, 0.0);
        assert!(
            (quads[0].size[1] - overlay_height()).abs() < f32::EPSILON,
            "background height should match overlay_height()",
        );
    }

    // ── Origin offset tests ─────────────────────────────────────────

    #[test]
    fn origin_offsets_all_quads() {
        let profiler = profiler_with_times(&[8000.0]);
        let quads_origin = overlay_quads(&profiler, [0.0, 0.0], 60.0, 0.0);
        let quads_offset = overlay_quads(&profiler, [100.0, 200.0], 60.0, 0.0);

        for (a, b) in quads_origin.iter().zip(quads_offset.iter()) {
            assert!(
                (b.position[0] - a.position[0] - 100.0).abs() < 0.01,
                "x offset mismatch",
            );
            assert!(
                (b.position[1] - a.position[1] - 200.0).abs() < 0.01,
                "y offset mismatch",
            );
        }
    }

    // ── Target FPS variation ────────────────────────────────────────

    #[test]
    fn different_fps_changes_bar_colors() {
        // 8ms frame → green at 60fps (48% budget), yellow at 144fps (115% budget)
        let profiler = profiler_with_times(&[8000.0]);
        let quads_60 = overlay_quads(&profiler, [0.0, 0.0], 60.0, 0.0);
        let quads_144 = overlay_quads(&profiler, [0.0, 0.0], 144.0, 0.0);

        assert_eq!(quads_60[1].color, BAR_GREEN, "8ms should be green at 60fps");
        assert_eq!(quads_144[1].color, BAR_RED, "8ms should be red at 144fps");
    }

    // ── text_lines tests ────────────────────────────────────────────

    #[test]
    fn text_lines_empty_profiler() {
        let profiler = Profiler::new();
        assert!(text_lines(&profiler).is_none());
    }

    #[test]
    fn text_lines_format() {
        let profiler = profiler_with_times(&[8000.0, 9000.0, 10000.0]);
        let (fps_line, detail_line) = text_lines(&profiler).unwrap();
        // Should contain "fps" and "ms"
        assert!(fps_line.contains("fps"), "fps_line: {fps_line}");
        assert!(fps_line.contains("ms"), "fps_line: {fps_line}");
        // Detail should contain "CPU"
        assert!(detail_line.contains("CPU"), "detail_line: {detail_line}");
    }

    // ── text_layout tests ────────────────────────────────────────────

    #[test]
    #[cfg(feature = "text")]
    fn text_layout_positions() {
        let tl = text_layout([50.0, 100.0], 10.0);
        let expected_text_y = 100.0 + PADDING + CHART_HEIGHT + TEXT_GAP;

        assert!(
            (tl.fps_origin[0] - (50.0 + PADDING)).abs() < f32::EPSILON,
            "fps x={}, expected {}",
            tl.fps_origin[0],
            50.0 + PADDING,
        );
        assert!(
            (tl.fps_origin[1] - expected_text_y).abs() < f32::EPSILON,
            "fps y={}, expected {}",
            tl.fps_origin[1],
            expected_text_y,
        );
        assert!(
            (tl.detail_origin[0] - tl.fps_origin[0]).abs() < f32::EPSILON,
            "detail x should match fps x",
        );
        assert!(
            (tl.detail_origin[1] - (expected_text_y + TEXT_LINE_HEIGHT)).abs() < f32::EPSILON,
            "detail y={}, expected {}",
            tl.detail_origin[1],
            expected_text_y + TEXT_LINE_HEIGHT,
        );
    }

    #[test]
    #[cfg(feature = "text")]
    fn text_layout_z_above_budget_line() {
        let tl = text_layout([0.0, 0.0], 50.0);
        // Budget line is at z + 0.2, text should be above at z + 0.3
        assert!(
            (tl.z_index - 50.3).abs() < 0.01,
            "text z={}, expected 50.3",
            tl.z_index,
        );
    }

    #[test]
    #[cfg(feature = "text")]
    fn text_layout_styling() {
        let tl = text_layout([0.0, 0.0], 0.0);
        assert!((tl.font_size - TEXT_SIZE).abs() < f32::EPSILON);
        assert_eq!(tl.color, TEXT_COLOR);
        assert_eq!(tl.layer, RenderLayer::Overlay);
    }

    // ── render_quads tests ──────────────────────────────────────────

    #[test]
    fn render_quads_same_count_as_overlay_quads() {
        let profiler = profiler_with_times(&[8000.0, 12000.0, 20000.0]);
        let instances = overlay_quads(&profiler, [0.0, 0.0], 60.0, 0.0);
        let api_quads = render_quads(&profiler, [0.0, 0.0], 60.0, 0.0);
        assert_eq!(instances.len(), api_quads.len());
    }

    #[test]
    fn render_quads_preserves_positions() {
        let profiler = profiler_with_times(&[8000.0]);
        let instances = overlay_quads(&profiler, [50.0, 100.0], 60.0, 10.0);
        let api_quads = render_quads(&profiler, [50.0, 100.0], 60.0, 10.0);

        for (qi, q) in instances.iter().zip(api_quads.iter()) {
            assert!(
                (q.position[0] - qi.position[0]).abs() < f32::EPSILON,
                "x mismatch",
            );
            assert!(
                (q.position[1] - qi.position[1]).abs() < f32::EPSILON,
                "y mismatch",
            );
            assert!(
                (q.position[2] - qi.position[2]).abs() < f32::EPSILON,
                "z mismatch",
            );
            assert!(
                (q.size[0] - qi.size[0]).abs() < f32::EPSILON,
                "width mismatch",
            );
            assert!(
                (q.size[1] - qi.size[1]).abs() < f32::EPSILON,
                "height mismatch",
            );
        }
    }

    #[test]
    fn render_quads_all_overlay_layer() {
        let profiler = profiler_with_times(&[8000.0, 12000.0]);
        let api_quads = render_quads(&profiler, [0.0, 0.0], 60.0, 0.0);
        for (i, q) in api_quads.iter().enumerate() {
            assert_eq!(
                q.render_layer,
                RenderLayer::Overlay,
                "render quad {} should be Overlay layer",
                i,
            );
        }
    }

    #[test]
    fn render_quads_empty_profiler() {
        let profiler = Profiler::new();
        let api_quads = render_quads(&profiler, [0.0, 0.0], 60.0, 0.0);
        assert!(api_quads.is_empty());
    }

    #[test]
    #[ignore = "requires GPU"]
    #[cfg(all(feature = "text", feature = "testing", not(target_arch = "wasm32")))]
    fn overlay_text_enables_tabular_figures() {
        let profiler = profiler_with_times(&[8000.0, 9000.0, 10000.0]);
        let mut harness = pollster::block_on(crate::testing::CompositorTestHarness::new_with_text(
            320, 120,
        ))
        .expect("harness");
        overlay_text(
            &profiler,
            harness.compositor_mut(),
            [10.0, 10.0],
            60.0,
            100.0,
        );

        let queued = &harness.compositor().state.text.queued_text;
        assert_eq!(queued.len(), 2, "expected FPS line and CPU/GPU detail line");
        for item in queued {
            let has_tnum = item.font_features.as_ref().is_some_and(|f| {
                f.as_slice()
                    .iter()
                    .any(|feat| feat.tag == *b"tnum" && feat.value == 1)
            });
            assert!(
                has_tnum,
                "profiler overlay text {:?} should enable tabular figures",
                item.content
            );
        }
    }
}
