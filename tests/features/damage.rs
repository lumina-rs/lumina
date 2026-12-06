//! Tests for damage-aware rendering functionality.
//!
//! These tests verify that the damage tracking and scissor rect optimization
//! work correctly across different scenarios.

use lumina::{DamageRegion, DamageTracker};

// =============================================================================
// DamageRegion Tests
// =============================================================================

#[test]
fn damage_region_to_physical_scales_correctly() {
    let region = DamageRegion::new(10, 20, 100, 50);
    let physical = region.to_physical(2.0);

    assert_eq!(physical.x, 20);
    assert_eq!(physical.y, 40);
    assert_eq!(physical.width, 200);
    assert_eq!(physical.height, 100);
}

#[test]
fn damage_region_to_logical_scales_correctly() {
    let region = DamageRegion::new(20, 40, 200, 100);
    let logical = region.to_logical(2.0);

    assert_eq!(logical.x, 10);
    assert_eq!(logical.y, 20);
    assert_eq!(logical.width, 100);
    assert_eq!(logical.height, 50);
}

#[test]
fn damage_region_roundtrip_conversion() {
    let original = DamageRegion::new(15, 25, 120, 80);
    let physical = original.to_physical(1.5);
    let back_to_logical = physical.to_logical(1.5);

    // Note: Some precision loss is expected due to integer truncation
    assert!((back_to_logical.x as i32 - original.x as i32).abs() <= 1);
    assert!((back_to_logical.y as i32 - original.y as i32).abs() <= 1);
}

#[test]
fn damage_region_is_full_viewport_exact() {
    let region = DamageRegion::new(0, 0, 1920, 1080);
    assert!(region.is_full_viewport(1920, 1080));
}

#[test]
fn damage_region_is_full_viewport_larger() {
    let region = DamageRegion::new(0, 0, 2000, 1200);
    assert!(region.is_full_viewport(1920, 1080));
}

#[test]
fn damage_region_not_full_viewport_offset() {
    let region = DamageRegion::new(1, 0, 1920, 1080);
    assert!(!region.is_full_viewport(1920, 1080));
}

#[test]
fn damage_region_not_full_viewport_smaller() {
    let region = DamageRegion::new(0, 0, 960, 540);
    assert!(!region.is_full_viewport(1920, 1080));
}

#[test]
fn damage_region_expand_basic() {
    let region = DamageRegion::new(100, 100, 200, 150);
    let expanded = region.expand(10);

    assert_eq!(expanded.x, 90);
    assert_eq!(expanded.y, 90);
    assert_eq!(expanded.width, 220);
    assert_eq!(expanded.height, 170);
}

#[test]
fn damage_region_expand_at_origin() {
    let region = DamageRegion::new(5, 5, 100, 100);
    let expanded = region.expand(10);

    // Should saturate at 0 for x and y
    assert_eq!(expanded.x, 0);
    assert_eq!(expanded.y, 0);
    assert_eq!(expanded.width, 120);
    assert_eq!(expanded.height, 120);
}

#[test]
fn damage_region_clamp_within_viewport() {
    let region = DamageRegion::new(100, 100, 100, 100);
    let clamped = region.clamp(1920, 1080);

    // Should be unchanged
    assert_eq!(clamped.x, 100);
    assert_eq!(clamped.y, 100);
    assert_eq!(clamped.width, 100);
    assert_eq!(clamped.height, 100);
}

#[test]
fn damage_region_clamp_overflow() {
    let region = DamageRegion::new(1900, 1060, 100, 100);
    let clamped = region.clamp(1920, 1080);

    assert_eq!(clamped.x, 1900);
    assert_eq!(clamped.y, 1060);
    assert_eq!(clamped.width, 20); // 1920 - 1900
    assert_eq!(clamped.height, 20); // 1080 - 1060
}

#[test]
fn damage_region_as_scissor_rect() {
    let region = DamageRegion::new(50, 60, 200, 150);
    let (x, y, w, h) = region.as_scissor_rect();

    assert_eq!(x, 50);
    assert_eq!(y, 60);
    assert_eq!(w, 200);
    assert_eq!(h, 150);
}

#[test]
fn damage_region_union_separate() {
    let a = DamageRegion::new(10, 10, 50, 50);
    let b = DamageRegion::new(100, 100, 50, 50);
    let union = a.union(&b);

    assert_eq!(union.x, 10);
    assert_eq!(union.y, 10);
    assert_eq!(union.width, 140);
    assert_eq!(union.height, 140);
}

#[test]
fn damage_region_union_overlapping() {
    let a = DamageRegion::new(10, 10, 50, 50);
    let b = DamageRegion::new(40, 40, 50, 50);
    let union = a.union(&b);

    assert_eq!(union.x, 10);
    assert_eq!(union.y, 10);
    assert_eq!(union.width, 80);
    assert_eq!(union.height, 80);
}

#[test]
fn damage_region_intersection_overlapping() {
    let a = DamageRegion::new(10, 10, 50, 50);
    let b = DamageRegion::new(40, 40, 50, 50);
    let intersection = a.intersection(&b).unwrap();

    assert_eq!(intersection.x, 40);
    assert_eq!(intersection.y, 40);
    assert_eq!(intersection.width, 20);
    assert_eq!(intersection.height, 20);
}

#[test]
fn damage_region_intersection_no_overlap() {
    let a = DamageRegion::new(0, 0, 50, 50);
    let b = DamageRegion::new(100, 100, 50, 50);
    let intersection = a.intersection(&b);

    assert!(intersection.is_none());
}

// =============================================================================
// DamageTracker Tests
// =============================================================================

#[test]
fn damage_tracker_new_requests_full_redraw() {
    let tracker = DamageTracker::new(1920, 1080);
    assert!(tracker.needs_full_redraw());
}

#[test]
fn damage_tracker_clear_resets_full_redraw() {
    let mut tracker = DamageTracker::new(1920, 1080);
    tracker.clear();
    assert!(!tracker.needs_full_redraw());
}

#[test]
fn damage_tracker_resize_triggers_full_redraw() {
    let mut tracker = DamageTracker::new(1920, 1080);
    tracker.clear();
    tracker.resize(3840, 2160);
    assert!(tracker.needs_full_redraw());
}

#[test]
fn damage_tracker_mark_damaged_accumulates() {
    let mut tracker = DamageTracker::new(1920, 1080);
    tracker.clear();

    tracker.mark_damaged(DamageRegion::new(100, 100, 50, 50));
    tracker.mark_damaged(DamageRegion::new(200, 200, 30, 30));

    assert_eq!(tracker.region_count(), 2);
}

#[test]
fn damage_tracker_compute_scissor_region_union() {
    let mut tracker = DamageTracker::new(1920, 1080);
    tracker.clear();

    tracker.mark_damaged(DamageRegion::new(100, 100, 50, 50));
    tracker.mark_damaged(DamageRegion::new(200, 200, 30, 30));

    let scissor = tracker.compute_scissor_region();

    // Union should cover both regions
    assert_eq!(scissor.x, 100);
    assert_eq!(scissor.y, 100);
    assert_eq!(scissor.width, 130); // 200 + 30 - 100
    assert_eq!(scissor.height, 130); // 200 + 30 - 100
}

#[test]
fn damage_tracker_threshold_triggers_full_redraw() {
    let mut tracker = DamageTracker::new(100, 100);
    tracker.clear();

    // Mark more than 50% of viewport (default threshold)
    tracker.mark_damaged(DamageRegion::new(0, 0, 80, 80));

    assert!(tracker.needs_full_redraw());
}

#[test]
fn damage_tracker_full_redraw_returns_full_viewport() {
    let tracker = DamageTracker::new(1920, 1080);

    let scissor = tracker.compute_scissor_region();

    assert_eq!(scissor.x, 0);
    assert_eq!(scissor.y, 0);
    assert_eq!(scissor.width, 1920);
    assert_eq!(scissor.height, 1080);
}

#[test]
fn damage_tracker_mark_quad_damaged_includes_padding() {
    let mut tracker = DamageTracker::new(1920, 1080);
    tracker.clear();

    // Mark a quad at (100, 100) with size 50x50 and shadow padding of 10
    tracker.mark_quad_damaged(100.0, 100.0, 50.0, 50.0, 10.0);

    let scissor = tracker.compute_scissor_region();

    // Should include padding on all sides (10 + 1 = 11)
    assert!(scissor.x <= 89);
    assert!(scissor.y <= 89);
    assert!(scissor.width >= 72);
    assert!(scissor.height >= 72);
}

#[test]
fn damage_tracker_clamps_to_viewport() {
    let mut tracker = DamageTracker::new(100, 100);
    tracker.clear();

    // Mark a region that extends past viewport
    tracker.mark_damaged(DamageRegion::new(90, 90, 50, 50));

    let scissor = tracker.compute_scissor_region();

    // Should be clamped to viewport
    assert!(scissor.x + scissor.width <= 100);
    assert!(scissor.y + scissor.height <= 100);
}

// =============================================================================
// Integration Tests
// =============================================================================

#[test]
fn damage_workflow_typical_frame() {
    let mut tracker = DamageTracker::new(1920, 1080);

    // First frame: full redraw
    assert!(tracker.needs_full_redraw());
    let scissor1 = tracker.compute_scissor_region();
    assert!(scissor1.is_full_viewport(1920, 1080));
    tracker.clear();

    // Second frame: partial update (cursor blink)
    tracker.mark_damaged(DamageRegion::new(100, 100, 2, 20));
    assert!(!tracker.needs_full_redraw());
    let scissor2 = tracker.compute_scissor_region();
    assert!(!scissor2.is_full_viewport(1920, 1080));
    assert_eq!(scissor2.area(), 2 * 20);
    tracker.clear();

    // Third frame: resize triggers full redraw
    tracker.resize(3840, 2160);
    assert!(tracker.needs_full_redraw());
}

#[test]
fn damage_workflow_hidpi_scaling() {
    let mut tracker = DamageTracker::new(3840, 2160); // 4K at 2x
    tracker.clear();

    // Mark damage in logical coordinates (1920x1080 logical)
    let logical_damage = DamageRegion::new(100, 100, 50, 50);

    // Scale to physical for GPU
    let physical_damage = logical_damage.to_physical(2.0);

    assert_eq!(physical_damage.x, 200);
    assert_eq!(physical_damage.y, 200);
    assert_eq!(physical_damage.width, 100);
    assert_eq!(physical_damage.height, 100);
}

#[test]
fn damage_workflow_blur_expansion() {
    // When doing backdrop blur, damage needs to expand by blur radius
    let damage = DamageRegion::new(100, 100, 50, 50);
    let blur_radius = 20u32;

    // Expand for blur kernel
    let blur_expanded = damage.expand(blur_radius);

    assert_eq!(blur_expanded.x, 80);
    assert_eq!(blur_expanded.y, 80);
    assert_eq!(blur_expanded.width, 90); // 50 + 20*2
    assert_eq!(blur_expanded.height, 90);

    // Clamp to viewport
    let clamped = blur_expanded.clamp(1920, 1080);

    assert!(clamped.x + clamped.width <= 1920);
    assert!(clamped.y + clamped.height <= 1080);
}

// =============================================================================
// Fractional-DPI & Multi-Frame GPU Pixel-Parity Tests
// =============================================================================

#[test]
fn damage_region_fractional_dpi_never_drops_boundary_pixels() {
    // At 1.5x scale, logical [1, 1]..[11, 11] spans physical [1.5, 1.5]..[16.5, 16.5],
    // which must cover physical pixels [1..17] (width=16, height=16).
    let logical = DamageRegion::new(1, 1, 10, 10);
    let phys = logical.to_physical(1.5);
    assert_eq!(phys, DamageRegion::new(1, 1, 16, 16));

    let phys_125 = logical.to_physical(1.25);
    // [1.25, 1.25]..[13.75, 13.75] -> [1..14] -> width=13, height=13.
    assert_eq!(phys_125, DamageRegion::new(1, 1, 13, 13));
}

#[cfg(feature = "text")]
mod gpu_parity {
    use lumina::api::{Color, Filter, Overflow, Quad, Shape, Style, View};
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::backend::materials::Material;
    use lumina::backend::pipelines::PipelineSet;
    use lumina::layout::{InteractionContext, ViewTree};
    use lumina::testing::CompositorTestHarness;
    use lumina::{ColorScheme, GlassVariant, Radius};

    const LOGICAL_W: u32 = 320;
    const LOGICAL_H: u32 = 240;
    const CLEAR: wgpu::Color = wgpu::Color {
        r: 0.08,
        g: 0.09,
        b: 0.12,
        a: 1.0,
    };

    const GLASS_W: u32 = 520;
    const GLASS_H: u32 = 280;

    fn make_sized_ctx(logical_w: u32, logical_h: u32, scale: f32) -> HeadlessContext {
        let pw = (logical_w as f32 * scale).round() as u32;
        let ph = (logical_h as f32 * scale).round() as u32;
        let config = HeadlessConfig::new(pw, ph)
            .with_text()
            .prewarm(PipelineSet::standard())
            .max_backdrop_regions(8);
        let mut ctx = pollster::block_on(HeadlessContext::new(config)).expect("headless context");
        ctx.compositor_mut().set_scale_factor(scale);
        ctx
    }

    fn make_ctx(scale: f32) -> HeadlessContext {
        make_sized_ctx(LOGICAL_W, LOGICAL_H, scale)
    }

    fn translucent_and_text_tree(badge_color: Color, badge_label: &str) -> View {
        View::new()
            .with_style(|s| s.size(LOGICAL_W as f32, LOGICAL_H as f32))
            // Static opaque left card
            .child(View::new().with_style(|s| {
                s.absolute()
                    .left(20.0)
                    .top(24.0)
                    .size(140.0, 180.0)
                    .background(Color::rgb(42, 76, 132))
                    .corner_radius(Radius::Px(14.0))
            }))
            // Static translucent card straddling the middle & right badge area — catches
            // both missing scissored clears (double-blend darkening inside D) and leaked
            // draws outside D!
            .child(View::new().with_style(|s| {
                s.absolute()
                    .left(90.0)
                    .top(60.0)
                    .size(190.0, 120.0)
                    .background(Color::rgba(230, 180, 70, 115))
                    .corner_radius(Radius::Px(16.0))
            }))
            // Static heading text
            .child(View::new().text("Static Scene Header").with_style(|s| {
                s.absolute()
                    .left(32.0)
                    .top(36.0)
                    .size(180.0, 28.0)
                    .text_color(Color::WHITE)
            }))
            // Small dynamic badge on the right
            .child(View::new().text(badge_label).with_style(move |s| {
                s.absolute()
                    .left(220.0)
                    .top(96.0)
                    .size(64.0, 28.0)
                    .background(badge_color)
                    .corner_radius(Radius::Px(8.0))
                    .text_color(Color::WHITE)
            }))
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn flat_partial_translucent_and_text_matches_fresh_at_1x_and_2x() {
        for scale in [1.0_f32, 2.0_f32] {
            let mut inc = make_ctx(scale);

            let mut tree1 =
                ViewTree::new(translucent_and_text_tree(Color::rgb(200, 60, 60), "Idle"))
                    .expect("tree1");
            inc.layout_view_tree(&mut tree1, LOGICAL_W as f32, LOGICAL_H as f32, 0.0)
                .expect("layout1");

            // Frame 1: initial full redraw.
            let px1 = inc.render_view_tree(&tree1, CLEAR).expect("frame 1");
            let s1 = inc.compositor().damage_stats();
            assert!(
                s1.full_redraw,
                "scale {scale}: first frame must full redraw"
            );
            assert_eq!(s1.area_fraction, 1.0);

            // Frame 2: identical repeat — clean frame (0 scene passes).
            let px2 = inc.render_view_tree(&tree1, CLEAR).expect("frame 2");
            let s2 = inc.compositor().damage_stats();
            assert!(
                !s2.full_redraw,
                "scale {scale}: repeat frame must not full redraw"
            );
            assert_eq!(
                s2.region_count, 0,
                "scale {scale}: repeat frame must be clean"
            );
            assert_eq!(s2.area_fraction, 0.0);
            assert_eq!(
                px2, px1,
                "scale {scale}: clean repeat frame must match frame 1"
            );

            // Frame 3: mutate only the small 64x28 badge overlapping the translucent card.
            let mut tree3 =
                ViewTree::new(translucent_and_text_tree(Color::rgb(40, 180, 110), "Live"))
                    .expect("tree3");
            inc.layout_view_tree(&mut tree3, LOGICAL_W as f32, LOGICAL_H as f32, 0.0)
                .expect("layout3");
            let px3_inc = inc.render_view_tree(&tree3, CLEAR).expect("frame 3 inc");
            let s3 = inc.compositor().damage_stats();
            assert!(
                !s3.full_redraw,
                "scale {scale}: badge update must be partial"
            );
            assert!(
                s3.area_fraction > 0.0 && s3.area_fraction < 0.20,
                "scale {scale}: expected small partial area, got {}",
                s3.area_fraction
            );

            // Fresh reference context rendering Frame 3 from scratch.
            let mut fresh = make_ctx(scale);
            let mut tree3_ref =
                ViewTree::new(translucent_and_text_tree(Color::rgb(40, 180, 110), "Live"))
                    .expect("tree3_ref");
            fresh
                .layout_view_tree(&mut tree3_ref, LOGICAL_W as f32, LOGICAL_H as f32, 0.0)
                .expect("layout3_ref");
            let px3_fresh = fresh
                .render_view_tree(&tree3_ref, CLEAR)
                .expect("frame 3 fresh");

            assert_eq!(
                px3_inc, px3_fresh,
                "scale {scale}: incremental partial redraw on flat path must match fresh full redraw byte-for-byte"
            );
        }
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn clipped_partial_translucent_and_text_matches_fresh_at_1x_and_2x() {
        for scale in [1.0_f32, 2.0_f32] {
            let mut inc = make_ctx(scale);

            let mut tree1 =
                ViewTree::new(translucent_and_text_tree(Color::rgb(200, 60, 60), "Idle"))
                    .expect("tree1");
            inc.layout_view_tree(&mut tree1, LOGICAL_W as f32, LOGICAL_H as f32, 0.0)
                .expect("layout1");

            let px1 = inc
                .render_clipped_view_tree(&tree1, CLEAR)
                .expect("clipped frame 1");
            assert!(inc.compositor().damage_stats().full_redraw);

            // Frame 2: clean repeat.
            let px2 = inc
                .render_clipped_view_tree(&tree1, CLEAR)
                .expect("clipped frame 2");
            let s2 = inc.compositor().damage_stats();
            assert_eq!(s2.region_count, 0);
            assert_eq!(s2.area_fraction, 0.0);
            assert_eq!(px2, px1);

            // Frame 3: partial update of badge.
            let mut tree3 =
                ViewTree::new(translucent_and_text_tree(Color::rgb(40, 180, 110), "Live"))
                    .expect("tree3");
            inc.layout_view_tree(&mut tree3, LOGICAL_W as f32, LOGICAL_H as f32, 0.0)
                .expect("layout3");
            let px3_inc = inc
                .render_clipped_view_tree(&tree3, CLEAR)
                .expect("clipped frame 3 inc");
            let s3 = inc.compositor().damage_stats();
            assert!(
                !s3.full_redraw,
                "scale {scale}: clipped badge update must be partial"
            );
            assert!(
                s3.area_fraction > 0.0 && s3.area_fraction < 0.20,
                "scale {scale}: expected small partial area, got {}",
                s3.area_fraction
            );

            let mut fresh = make_ctx(scale);
            let mut tree3_ref =
                ViewTree::new(translucent_and_text_tree(Color::rgb(40, 180, 110), "Live"))
                    .expect("tree3_ref");
            fresh
                .layout_view_tree(&mut tree3_ref, LOGICAL_W as f32, LOGICAL_H as f32, 0.0)
                .expect("layout3_ref");
            let px3_fresh = fresh
                .render_clipped_view_tree(&tree3_ref, CLEAR)
                .expect("clipped frame 3 fresh");

            assert_eq!(
                px3_inc, px3_fresh,
                "scale {scale}: incremental partial redraw on clipped path must match fresh full redraw byte-for-byte"
            );
        }
    }

    fn dual_glass_quads(halo_tile_color: Color, fg_badge_color: Color) -> Vec<Quad> {
        let glass = Material::glass(GlassVariant::Clear, ColorScheme::Dark);
        vec![
            // Static background checkerboard stripes
            Quad::new()
                .at(0.0, 0.0)
                .z(0.0)
                .size(GLASS_W as f32, GLASS_H as f32)
                .color(Color::rgb(28, 32, 44)),
            Quad::new()
                .at(36.0, 40.0)
                .z(1.0)
                .size(56.0, 150.0)
                .color(Color::rgb(235, 190, 60)),
            Quad::new()
                .at(360.0, 40.0)
                .z(1.0)
                .size(56.0, 150.0)
                .color(Color::rgb(70, 175, 240)),
            // Tile sitting just outside Panel A's left edge (x=8..24 vs Panel A x=28),
            // strictly inside Panel A's blur capture halo S_A \ C_A!
            Quad::new()
                .at(8.0, 80.0)
                .z(2.0)
                .size(16.0, 60.0)
                .color(halo_tile_color),
            // Glass Panel A (left)
            Quad::new()
                .at(28.0, 48.0)
                .z(10.0)
                .size(96.0, 108.0)
                .with_style(
                    Style::new()
                        .corner_radius(Radius::Px(18.0))
                        .with_material(glass.clone())
                        .backdrop(14.0),
                ),
            // Glass Panel B (right, far from Panel A)
            Quad::new()
                .at(340.0, 48.0)
                .z(10.0)
                .size(96.0, 108.0)
                .with_style(
                    Style::new()
                        .corner_radius(Radius::Px(18.0))
                        .with_material(glass)
                        .backdrop(14.0),
                ),
            // Foreground button ON TOP of Glass Panel A (z = 20.0 > 10.0)
            Quad::new()
                .at(48.0, 84.0)
                .z(20.0)
                .size(48.0, 24.0)
                .with_style(
                    Style::new()
                        .background(fg_badge_color)
                        .corner_radius(Radius::Px(6.0)),
                ),
        ]
    }

    fn dual_glass_view(halo_tile_color: Color, fg_badge_color: Color) -> View {
        let glass = Material::glass(GlassVariant::Clear, ColorScheme::Dark);
        View::new()
            .with_style(|s| {
                s.size(GLASS_W as f32, GLASS_H as f32)
                    .background(Color::rgb(28, 32, 44))
            })
            .child(View::new().with_style(|s| {
                s.absolute()
                    .left(36.0)
                    .top(40.0)
                    .z_index(1.0)
                    .size(56.0, 150.0)
                    .background(Color::rgb(235, 190, 60))
            }))
            .child(View::new().with_style(|s| {
                s.absolute()
                    .left(360.0)
                    .top(40.0)
                    .z_index(1.0)
                    .size(56.0, 150.0)
                    .background(Color::rgb(70, 175, 240))
            }))
            // Halo tile inside S_A \ C_A
            .child(View::new().with_style(move |s| {
                s.absolute()
                    .left(8.0)
                    .top(80.0)
                    .z_index(2.0)
                    .size(16.0, 60.0)
                    .background(halo_tile_color)
            }))
            // Glass Panel A
            .child(View::new().with_style({
                let glass = glass.clone();
                move |s| {
                    s.absolute()
                        .left(28.0)
                        .top(48.0)
                        .z_index(10.0)
                        .size(96.0, 108.0)
                        .corner_radius(Radius::Px(18.0))
                        .with_material(glass.clone())
                        .backdrop(14.0)
                }
            }))
            // Glass Panel B
            .child(View::new().with_style(move |s| {
                s.absolute()
                    .left(340.0)
                    .top(48.0)
                    .z_index(10.0)
                    .size(96.0, 108.0)
                    .corner_radius(Radius::Px(18.0))
                    .with_material(glass.clone())
                    .backdrop(14.0)
            }))
            // Foreground button ON TOP of Glass Panel A
            .child(View::new().with_style(move |s| {
                s.absolute()
                    .left(48.0)
                    .top(84.0)
                    .z_index(20.0)
                    .size(48.0, 24.0)
                    .background(fg_badge_color)
                    .corner_radius(Radius::Px(6.0))
            }))
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn auto_backdrop_blur_cache_hits_and_halo_misses_match_fresh_at_1x_and_2x() {
        for scale in [1.0_f32, 2.0_f32] {
            let mut inc = make_sized_ctx(GLASS_W, GLASS_H, scale);

            let q1 = dual_glass_quads(Color::rgb(90, 90, 110), Color::rgb(220, 70, 70));
            let px1 = inc.frame(CLEAR).quads(&q1).render().expect("frame 1");
            let s1 = inc.compositor().damage_stats();
            assert_eq!(s1.blur_cache_hits, 0);
            assert_eq!(s1.blur_cache_misses, 2);

            // Frame 2: static — both glass panels hit cache, 0 damage.
            let px2 = inc.frame(CLEAR).quads(&q1).render().expect("frame 2");
            let s2 = inc.compositor().damage_stats();
            assert_eq!(
                s2.blur_cache_hits, 2,
                "scale {scale}: both panels should hit cache"
            );
            assert_eq!(s2.blur_cache_misses, 0);
            assert_eq!(s2.region_count, 0);
            assert_eq!(px2, px1);

            // Frame 3: mutate background halo tile next to Panel A -> Panel A misses, Panel B hits!
            let q3 = dual_glass_quads(Color::rgb(250, 40, 180), Color::rgb(220, 70, 70));
            let px3_inc = inc.frame(CLEAR).quads(&q3).render().expect("frame 3 inc");
            let s3 = inc.compositor().damage_stats();
            assert_eq!(
                s3.blur_cache_hits, 1,
                "scale {scale}: Panel B must hit cache"
            );
            assert_eq!(
                s3.blur_cache_misses, 1,
                "scale {scale}: Panel A must re-blur halo"
            );
            assert!(!s3.full_redraw);

            let mut fresh3 = make_sized_ctx(GLASS_W, GLASS_H, scale);
            let px3_fresh = fresh3
                .frame(CLEAR)
                .quads(&q3)
                .render()
                .expect("frame 3 fresh");
            assert_eq!(
                px3_inc, px3_fresh,
                "scale {scale}: auto-backdrop halo miss must match fresh full redraw byte-for-byte"
            );

            // Frame 4: mutate ONLY foreground badge ON TOP of Panel A -> BOTH panels hit cache!
            let q4 = dual_glass_quads(Color::rgb(250, 40, 180), Color::rgb(45, 210, 120));
            let px4_inc = inc.frame(CLEAR).quads(&q4).render().expect("frame 4 inc");
            let s4 = inc.compositor().damage_stats();
            assert_eq!(
                s4.blur_cache_hits, 2,
                "scale {scale}: foreground mutation above glass must not re-blur either panel"
            );
            assert_eq!(s4.blur_cache_misses, 0);
            assert!(!s4.full_redraw);

            let mut fresh4 = make_sized_ctx(GLASS_W, GLASS_H, scale);
            let px4_fresh = fresh4
                .frame(CLEAR)
                .quads(&q4)
                .render()
                .expect("frame 4 fresh");
            assert_eq!(
                px4_inc, px4_fresh,
                "scale {scale}: foreground update over cached glass on auto-backdrop path must match fresh full redraw byte-for-byte"
            );
        }
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn clipped_backdrop_blur_cache_hits_halo_misses_and_foreground_over_glass_at_1x_and_2x() {
        for scale in [1.0_f32, 2.0_f32] {
            let mut inc = make_sized_ctx(GLASS_W, GLASS_H, scale);

            let mut t1 = ViewTree::new(dual_glass_view(
                Color::rgb(90, 90, 110),
                Color::rgb(220, 70, 70),
            ))
            .expect("t1");
            inc.layout_view_tree(&mut t1, GLASS_W as f32, GLASS_H as f32, 0.0)
                .expect("l1");
            let px1 = inc.render_clipped_view_tree(&t1, CLEAR).expect("f1");
            let s1 = inc.compositor().damage_stats();
            assert_eq!(s1.blur_cache_hits, 0);
            assert_eq!(s1.blur_cache_misses, 2);

            // Frame 2: static — both glass panels hit cache, 0 damage.
            let px2 = inc.render_clipped_view_tree(&t1, CLEAR).expect("f2");
            let s2 = inc.compositor().damage_stats();
            assert_eq!(s2.blur_cache_hits, 2);
            assert_eq!(s2.blur_cache_misses, 0);
            assert_eq!(s2.region_count, 0);
            assert_eq!(px2, px1);

            // Frame 3: mutate background halo tile next to Panel A -> Panel A misses, Panel B hits!
            let mut t3 = ViewTree::new(dual_glass_view(
                Color::rgb(250, 40, 180),
                Color::rgb(220, 70, 70),
            ))
            .expect("t3");
            inc.layout_view_tree(&mut t3, GLASS_W as f32, GLASS_H as f32, 0.0)
                .expect("l3");
            let px3_inc = inc.render_clipped_view_tree(&t3, CLEAR).expect("f3 inc");
            let s3 = inc.compositor().damage_stats();
            assert_eq!(
                s3.blur_cache_hits, 1,
                "scale {scale}: Panel B must hit cache"
            );
            assert_eq!(
                s3.blur_cache_misses, 1,
                "scale {scale}: Panel A must re-blur halo"
            );
            assert!(!s3.full_redraw);

            let mut fresh3 = make_sized_ctx(GLASS_W, GLASS_H, scale);
            let mut t3_ref = ViewTree::new(dual_glass_view(
                Color::rgb(250, 40, 180),
                Color::rgb(220, 70, 70),
            ))
            .expect("t3_ref");
            fresh3
                .layout_view_tree(&mut t3_ref, GLASS_W as f32, GLASS_H as f32, 0.0)
                .expect("l3_ref");
            let px3_fresh = fresh3
                .render_clipped_view_tree(&t3_ref, CLEAR)
                .expect("f3 fresh");
            assert_eq!(
                px3_inc, px3_fresh,
                "scale {scale}: clipped backdrop halo miss must match fresh full redraw byte-for-byte"
            );

            // Frame 4: mutate ONLY foreground button ON TOP of Glass Panel A -> 2 hits, 0 misses!
            let mut t4 = ViewTree::new(dual_glass_view(
                Color::rgb(250, 40, 180),
                Color::rgb(45, 210, 120),
            ))
            .expect("t4");
            inc.layout_view_tree(&mut t4, GLASS_W as f32, GLASS_H as f32, 0.0)
                .expect("l4");
            let px4_inc = inc.render_clipped_view_tree(&t4, CLEAR).expect("f4 inc");
            let s4 = inc.compositor().damage_stats();
            assert_eq!(
                s4.blur_cache_hits, 2,
                "scale {scale}: foreground mutation above clipped glass must hit cache for both panels"
            );
            assert_eq!(s4.blur_cache_misses, 0);
            assert!(!s4.full_redraw);

            let mut fresh4 = make_sized_ctx(GLASS_W, GLASS_H, scale);
            let mut t4_ref = ViewTree::new(dual_glass_view(
                Color::rgb(250, 40, 180),
                Color::rgb(45, 210, 120),
            ))
            .expect("t4_ref");
            fresh4
                .layout_view_tree(&mut t4_ref, GLASS_W as f32, GLASS_H as f32, 0.0)
                .expect("l4_ref");
            let px4_fresh = fresh4
                .render_clipped_view_tree(&t4_ref, CLEAR)
                .expect("f4 fresh");
            assert_eq!(
                px4_inc, px4_fresh,
                "scale {scale}: foreground update over cached glass on clipped path must match fresh full redraw byte-for-byte"
            );
        }
    }

    fn special_arms_view(pill_color: Color) -> View {
        View::new()
            .with_style(|s| s.size(LOGICAL_W as f32, LOGICAL_H as f32))
            // 1. Rounded Overflow::Hidden container (alpha-mask arm) straddling the dynamic pill
            .child(
                View::new()
                    .with_style(|s| {
                        s.absolute()
                            .left(16.0)
                            .top(20.0)
                            .size(130.0, 90.0)
                            .overflow(Overflow::Hidden)
                            .corner_radius(Radius::Px(22.0))
                            .background(Color::rgb(52, 68, 110))
                    })
                    .child(View::new().with_style(|s| {
                        s.absolute()
                            .left(-10.0)
                            .top(10.0)
                            .size(90.0, 50.0)
                            .background(Color::rgb(230, 130, 60))
                    }))
                    .child(View::new().with_style(move |s| {
                        s.absolute()
                            .left(74.0)
                            .top(32.0)
                            .size(44.0, 28.0)
                            .background(pill_color)
                            .corner_radius(Radius::Px(6.0))
                    })),
            )
            // 2. Polygon clip container (stencil arm)
            .child(
                View::new()
                    .with_style(|s| {
                        s.absolute()
                            .left(180.0)
                            .top(20.0)
                            .size(110.0, 90.0)
                            .overflow(Overflow::Hidden)
                            .shape(Shape::hexagon())
                            .background(Color::rgb(40, 100, 85))
                    })
                    .child(View::new().with_style(|s| {
                        s.absolute()
                            .left(10.0)
                            .top(15.0)
                            .size(90.0, 60.0)
                            .background(Color::rgb(160, 225, 140))
                    })),
            )
            // 3. Filter::blur subtree (filter-layer arm)
            .child(
                View::new()
                    .with_style(|s| {
                        s.absolute()
                            .left(40.0)
                            .top(135.0)
                            .size(180.0, 75.0)
                            .filter(Filter::Blur(3.0))
                            .background(Color::rgb(120, 70, 160))
                            .corner_radius(Radius::Px(12.0))
                    })
                    .child(View::new().text("Filtered Layer").with_style(|s| {
                        s.absolute()
                            .left(16.0)
                            .top(22.0)
                            .size(140.0, 30.0)
                            .text_color(Color::WHITE)
                    })),
            )
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn clipped_stencil_alpha_mask_and_filter_layer_partial_damage_parity() {
        for scale in [1.0_f32, 2.0_f32] {
            let mut inc = make_ctx(scale);

            let mut t1 = ViewTree::new(special_arms_view(Color::rgb(220, 65, 95))).expect("t1");
            inc.layout_view_tree(&mut t1, LOGICAL_W as f32, LOGICAL_H as f32, 0.0)
                .expect("l1");
            let px1 = inc.render_clipped_view_tree(&t1, CLEAR).expect("f1");

            // Repeat frame: 0 damage across all three arms.
            let px2 = inc.render_clipped_view_tree(&t1, CLEAR).expect("f2");
            assert_eq!(inc.compositor().damage_stats().region_count, 0);
            assert_eq!(px2, px1);

            // Mutate pill inside the rounded alpha-mask container while stencil & filter arms stay untouched.
            let mut t3 = ViewTree::new(special_arms_view(Color::rgb(65, 200, 220))).expect("t3");
            inc.layout_view_tree(&mut t3, LOGICAL_W as f32, LOGICAL_H as f32, 0.0)
                .expect("l3");
            let px3_inc = inc.render_clipped_view_tree(&t3, CLEAR).expect("f3 inc");
            let s3 = inc.compositor().damage_stats();
            assert!(!s3.full_redraw);
            assert!(s3.area_fraction > 0.0 && s3.area_fraction < 0.15);

            let mut fresh = make_ctx(scale);
            let mut t3_ref =
                ViewTree::new(special_arms_view(Color::rgb(65, 200, 220))).expect("t3_ref");
            fresh
                .layout_view_tree(&mut t3_ref, LOGICAL_W as f32, LOGICAL_H as f32, 0.0)
                .expect("l3_ref");
            let px3_fresh = fresh
                .render_clipped_view_tree(&t3_ref, CLEAR)
                .expect("f3 fresh");
            assert_eq!(
                px3_inc, px3_fresh,
                "scale {scale}: alpha-mask + stencil + filter partial redraw must match fresh full redraw byte-for-byte"
            );
        }
    }

    fn cached_scroll_view(item_color: Color) -> View {
        View::new()
            .key("root-scroll")
            .with_style(|s| {
                s.size(LOGICAL_W as f32, LOGICAL_H as f32)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true)
                    .background(Color::rgb(26, 30, 38))
            })
            .child(
                View::new()
                    .key("scroll-body")
                    .with_style(|s| s.size(LOGICAL_W as f32, 480.0))
                    .child(View::new().with_style(|s| {
                        s.absolute()
                            .left(20.0)
                            .top(20.0)
                            .size(180.0, 90.0)
                            .background(Color::rgb(54, 78, 122))
                            .corner_radius(Radius::Px(10.0))
                    }))
                    .child(View::new().with_style(move |s| {
                        s.absolute()
                            .left(230.0)
                            .top(40.0)
                            .size(44.0, 24.0)
                            .background(item_color)
                            .corner_radius(Radius::Px(6.0))
                    })),
            )
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn cached_scroll_container_in_place_widget_update_damages_only_widget() {
        let mut harness =
            pollster::block_on(CompositorTestHarness::new_with_text(LOGICAL_W, LOGICAL_H))
                .expect("harness");
        let state = InteractionContext::new();

        // Frame 1: initial quiescent render (rebuild 1).
        let mut tree1 = ViewTree::new(cached_scroll_view(Color::rgb(210, 70, 70))).expect("tree1");
        tree1
            .compute_layout(LOGICAL_W as f32, LOGICAL_H as f32)
            .expect("layout1");
        let valid1 = harness.compositor().valid_content_layer_keys(1);
        let scene1 = tree1.generate_clipped_scene_with_cache(&state, 0.0, &valid1);
        let px1 = harness
            .render_clipped_groups_cached(
                &scene1.quad_groups,
                CLEAR,
                1,
                &scene1.scroll_containers,
                true,
            )
            .expect("f1");
        assert!(harness.compositor().damage_stats().full_redraw);

        // Frame 2: cache-served quiescent frame (rebuild 1) -> 0 damage!
        let valid2 = harness.compositor().valid_content_layer_keys(1);
        assert!(valid2.contains("root-scroll"));
        let scene2 = tree1.generate_clipped_scene_with_cache(&state, 0.0, &valid2);
        let px2 = harness
            .render_clipped_groups_cached(
                &scene2.quad_groups,
                CLEAR,
                1,
                &scene2.scroll_containers,
                true,
            )
            .expect("f2");
        assert_eq!(harness.compositor().damage_stats().region_count, 0);
        assert_eq!(px2, px1);

        // Frame 3: rebuild 2 mutates ONLY the 44x24 badge inside `root-scroll` at the same offset!
        let mut tree3 = ViewTree::new(cached_scroll_view(Color::rgb(55, 205, 115))).expect("tree3");
        tree3
            .compute_layout(LOGICAL_W as f32, LOGICAL_H as f32)
            .expect("layout3");
        let valid3 = harness.compositor().valid_content_layer_keys(2);
        let scene3 = tree3.generate_clipped_scene_with_cache(&state, 0.0, &valid3);
        let px3_inc = harness
            .render_clipped_groups_cached(
                &scene3.quad_groups,
                CLEAR,
                2,
                &scene3.scroll_containers,
                true,
            )
            .expect("f3 inc");
        let s3 = harness.compositor().damage_stats();
        assert!(
            !s3.full_redraw && s3.area_fraction > 0.0 && s3.area_fraction < 0.10,
            "in-place widget update inside cached ScrollView must damage only the widget, got {s3:?}"
        );

        // Frame 4: quiescent cache-served frame after in-place update -> 0 damage again!
        let valid4 = harness.compositor().valid_content_layer_keys(2);
        assert!(valid4.contains("root-scroll"));
        let scene4 = tree3.generate_clipped_scene_with_cache(&state, 0.0, &valid4);
        let px4 = harness
            .render_clipped_groups_cached(
                &scene4.quad_groups,
                CLEAR,
                2,
                &scene4.scroll_containers,
                true,
            )
            .expect("f4");
        assert_eq!(harness.compositor().damage_stats().region_count, 0);
        assert_eq!(px4, px3_inc);

        // Fresh reference render of Frame 3.
        let mut fresh =
            pollster::block_on(CompositorTestHarness::new_with_text(LOGICAL_W, LOGICAL_H))
                .expect("fresh harness");
        let empty = std::collections::HashSet::new();
        let scene3_ref = tree3.generate_clipped_scene_with_cache(&state, 0.0, &empty);
        let px3_fresh = fresh
            .render_clipped_groups_cached(
                &scene3_ref.quad_groups,
                CLEAR,
                2,
                &scene3_ref.scroll_containers,
                true,
            )
            .expect("f3 fresh");
        assert_eq!(px3_inc, px3_fresh);
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn invalidation_hooks_and_in_place_texture_update_trigger_redraws() {
        let mut ctx = make_ctx(1.0);

        let tex_red: Vec<u8> = [220u8, 40, 40, 255].repeat(32 * 32);
        let tex_green: Vec<u8> = [40u8, 210, 90, 255].repeat(32 * 32);
        let tex_id = ctx
            .load_rgba_texture(32, 32, &tex_red, Some("dyn_badge"))
            .expect("compositor initialized")
            .expect("texture fits");

        let quads = [
            Quad::new()
                .at(20.0, 20.0)
                .size(120.0, 120.0)
                .color(Color::rgb(45, 65, 110)),
            Quad::new()
                .at(200.0, 80.0)
                .size(48.0, 48.0)
                .with_texture(tex_id, 1.0),
        ];

        // Frame 1: initial full redraw.
        let px1 = ctx.frame(CLEAR).quads(&quads).render().expect("f1");
        assert!(ctx.compositor().damage_stats().full_redraw);

        // Frame 2: static -> clean.
        let px2 = ctx.frame(CLEAR).quads(&quads).render().expect("f2");
        assert_eq!(ctx.compositor().damage_stats().region_count, 0);
        assert_eq!(px2, px1);

        // Frame 3: update `tex_id` IN PLACE without changing `quads` or `TextureId`!
        ctx.textures()
            .update(ctx.queue(), tex_id, &tex_green)
            .expect("texture update");
        let px3 = ctx.frame(CLEAR).quads(&quads).render().expect("f3");
        let s3 = ctx.compositor().damage_stats();
        assert!(
            !s3.full_redraw && s3.region_count > 0 && s3.area_fraction < 0.15,
            "in-place TextureManager::update must trigger partial redraw of the textured quad, got {s3:?}"
        );
        assert_ne!(px3, px2, "updated texture pixels must appear on screen");

        // Verify byte-for-byte parity with a fresh context holding `tex_green`.
        let mut fresh = make_ctx(1.0);
        let fresh_tex = fresh
            .load_rgba_texture(32, 32, &tex_green, Some("dyn_badge_ref"))
            .expect("init")
            .expect("fits");
        let fresh_quads = [
            Quad::new()
                .at(20.0, 20.0)
                .size(120.0, 120.0)
                .color(Color::rgb(45, 65, 110)),
            Quad::new()
                .at(200.0, 80.0)
                .size(48.0, 48.0)
                .with_texture(fresh_tex, 1.0),
        ];
        let px3_fresh = fresh
            .frame(CLEAR)
            .quads(&fresh_quads)
            .render()
            .expect("f3 fresh");
        assert_eq!(px3, px3_fresh);

        // Frame 4: changing clear_color triggers full redraw and matches fresh.
        let alt_clear = wgpu::Color {
            r: 0.25,
            g: 0.12,
            b: 0.18,
            a: 1.0,
        };
        let px4 = ctx.frame(alt_clear).quads(&quads).render().expect("f4");
        assert!(
            ctx.compositor().damage_stats().full_redraw,
            "clear_color change must trigger full redraw"
        );
        let px4_fresh = fresh
            .frame(alt_clear)
            .quads(&fresh_quads)
            .render()
            .expect("f4 fresh");
        assert_eq!(px4, px4_fresh);
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn filter_layer_cache_survives_clean_and_disjoint_partial_frames_beyond_max_age() {
        let mut ctx = make_ctx(1.0);
        let build_scene = |left: f32, badge: Color| {
            View::new()
                .with_style(|s| {
                    s.size(LOGICAL_W as f32, LOGICAL_H as f32)
                        .background(Color::rgb(24, 28, 38))
                })
                .child(View::new().with_style(move |s| {
                    s.absolute()
                        .left(16.0)
                        .top(16.0)
                        .size(28.0, 28.0)
                        .background(badge)
                }))
                .child(View::new().with_style(move |s| {
                    s.absolute()
                        .left(left)
                        .top(110.0)
                        .size(90.0, 70.0)
                        .background(Color::rgb(230, 80, 70))
                        .filter(Filter::Blur(3.0))
                }))
        };

        // Frame 1: initial miss populates LayerFilterCache.
        let mut t1 = ViewTree::new(build_scene(170.0, Color::rgb(60, 140, 220))).expect("t1");
        ctx.layout_view_tree(&mut t1, LOGICAL_W as f32, LOGICAL_H as f32, 0.0)
            .expect("l1");
        ctx.render_clipped_view_tree(&t1, CLEAR).expect("f1");
        assert_eq!(ctx.compositor_mut().take_layer_filter_cache_stats(), (0, 1));

        // 6 clean frames (past LayerFilterCache's max_age = 4).
        for _ in 0..6 {
            ctx.render_clipped_view_tree(&t1, CLEAR).expect("clean");
            assert_eq!(ctx.compositor_mut().take_layer_filter_cache_stats(), (1, 0));
        }

        // 6 disjoint partial-damage frames (top-left badge blinks; blurred card in bottom-right untouched).
        for step in 0..6 {
            let badge = if step % 2 == 0 {
                Color::rgb(240, 190, 50)
            } else {
                Color::rgb(60, 140, 220)
            };
            let mut tp = ViewTree::new(build_scene(170.0, badge)).expect("tp");
            ctx.layout_view_tree(&mut tp, LOGICAL_W as f32, LOGICAL_H as f32, 0.0)
                .expect("lp");
            ctx.render_clipped_view_tree(&tp, CLEAR).expect("partial");
            assert_eq!(ctx.compositor_mut().take_layer_filter_cache_stats(), (1, 0));
        }

        // Translate the blurred card by 12 px: its cached blur must STILL be live and hit!
        let mut t_moved =
            ViewTree::new(build_scene(182.0, Color::rgb(60, 140, 220))).expect("t_moved");
        ctx.layout_view_tree(&mut t_moved, LOGICAL_W as f32, LOGICAL_H as f32, 0.0)
            .expect("l_moved");
        let px_inc = ctx
            .render_clipped_view_tree(&t_moved, CLEAR)
            .expect("moved");
        assert_eq!(
            ctx.compositor_mut().take_layer_filter_cache_stats(),
            (1, 0),
            "translated FilterLayer must reuse cached blur after clean and disjoint partial frames"
        );

        let mut fresh = make_ctx(1.0);
        let px_fresh = fresh
            .render_clipped_view_tree(&t_moved, CLEAR)
            .expect("fresh");
        assert_eq!(px_inc, px_fresh);
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn auto_backdrop_clear_color_change_invalidates_scene_and_blur_cache() {
        let mut inc = make_ctx(1.0);
        let glass = Material::glass(GlassVariant::Clear, ColorScheme::Dark);

        // Glass card sits directly over bare clear color (no full-screen background quad)
        // so any stale `RenderTarget::Scene` / blur cache entry leaks the old clear color.
        let glass_quads = vec![
            Quad::new()
                .at(12.0, 12.0)
                .z(1.0)
                .size(32.0, 32.0)
                .color(Color::rgb(220, 160, 60)),
            Quad::new()
                .at(110.0, 64.0)
                .z(10.0)
                .size(120.0, 100.0)
                .with_style(
                    Style::new()
                        .corner_radius(Radius::Px(16.0))
                        .with_material(glass)
                        .backdrop(14.0),
                ),
        ];
        let simple_quads = vec![
            Quad::new()
                .at(12.0, 12.0)
                .z(1.0)
                .size(32.0, 32.0)
                .color(Color::rgb(220, 160, 60)),
        ];

        // Frame 1: initial miss populates Scene + blur cache with `CLEAR`.
        let px1 = inc.frame(CLEAR).quads(&glass_quads).render().expect("f1");
        let s1 = inc.compositor().damage_stats();
        assert_eq!(s1.blur_cache_hits, 0);
        assert_eq!(s1.blur_cache_misses, 1);

        // Frame 2: static repeat -> blur cache hit, clean frame.
        let px2 = inc.frame(CLEAR).quads(&glass_quads).render().expect("f2");
        let s2 = inc.compositor().damage_stats();
        assert_eq!(s2.blur_cache_hits, 1);
        assert_eq!(s2.blur_cache_misses, 0);
        assert_eq!(s2.region_count, 0);
        assert_eq!(px2, px1);

        // Frame 3: direct clear_color change with identical quads -> must invalidate Scene & blur cache.
        let alt_clear = wgpu::Color {
            r: 0.72,
            g: 0.16,
            b: 0.24,
            a: 1.0,
        };
        let px3_inc = inc
            .frame(alt_clear)
            .quads(&glass_quads)
            .render()
            .expect("f3 inc");
        let s3 = inc.compositor().damage_stats();
        assert_eq!(
            s3.blur_cache_hits, 0,
            "clear_color change must invalidate flat-path backdrop blur cache"
        );
        assert_eq!(s3.blur_cache_misses, 1);
        assert_ne!(px3_inc, px2);

        let mut fresh3 = make_ctx(1.0);
        let px3_fresh = fresh3
            .frame(alt_clear)
            .quads(&glass_quads)
            .render()
            .expect("f3 fresh");
        assert_eq!(
            px3_inc, px3_fresh,
            "auto-backdrop frame after direct clear_color change must match fresh redraw"
        );

        // Frame 4: switch to simple (non-backdrop) path with a third clear_color.
        // This advances `prev_globals` while leaving `RenderTarget::Scene` at `alt_clear`.
        let third_clear = wgpu::Color {
            r: 0.12,
            g: 0.62,
            b: 0.34,
            a: 1.0,
        };
        inc.frame(third_clear)
            .quads(&simple_quads)
            .render()
            .expect("f4 simple");

        // Frame 5: return to auto-backdrop quads with `third_clear` -> must still invalidate Scene & blur cache.
        let px5_inc = inc
            .frame(third_clear)
            .quads(&glass_quads)
            .render()
            .expect("f5 inc");
        let s5 = inc.compositor().damage_stats();
        assert_eq!(
            s5.blur_cache_hits, 0,
            "backdrop -> simple(new clear) -> backdrop(new clear) must invalidate Scene & blur cache"
        );
        assert_eq!(s5.blur_cache_misses, 1);

        let mut fresh5 = make_ctx(1.0);
        let px5_fresh = fresh5
            .frame(third_clear)
            .quads(&glass_quads)
            .render()
            .expect("f5 fresh");
        assert_eq!(
            px5_inc, px5_fresh,
            "auto-backdrop frame after cross-path clear_color change must match fresh redraw"
        );
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn clipped_skipped_alpha_mask_backdrop_keeps_scene_item_cut_aligned() {
        let mut inc = make_sized_ctx(GLASS_W, GLASS_H, 1.0);
        let build_scene = |badge_count: usize, tile_color: Color, fg_badge_color: Color| {
            let glass = Material::glass(GlassVariant::Clear, ColorScheme::Dark);
            let mut root = View::new().with_style(|s| {
                s.size(GLASS_W as f32, GLASS_H as f32)
                    .background(Color::rgb(26, 30, 42))
            });

            // Variable-count badges in the far top-left corner BEFORE the alpha-masked glass
            // in paint order and strictly outside its blur + refraction capture halo.
            for idx in 0..badge_count {
                let left = 10.0 + (idx as f32) * 24.0;
                root = root.child(View::new().with_style(move |s| {
                    s.absolute()
                        .left(left)
                        .top(12.0)
                        .size(18.0, 18.0)
                        .background(Color::rgb(220, 170, 50))
                }));
            }

            // Background tile behind the alpha-masked glass container on the far right.
            root = root.child(View::new().with_style(move |s| {
                s.absolute()
                    .left(340.0)
                    .top(106.0)
                    .size(136.0, 126.0)
                    .background(tile_color)
            }));

            // Rounded Overflow::Hidden container (alpha-mask arm) holding a glass card.
            root = root.child(
                View::new()
                    .with_style(|s| {
                        s.absolute()
                            .left(356.0)
                            .top(120.0)
                            .size(104.0, 96.0)
                            .overflow(Overflow::Hidden)
                            .corner_radius(Radius::Px(18.0))
                    })
                    .child(View::new().with_style(move |s| {
                        s.absolute()
                            .left(0.0)
                            .top(0.0)
                            .size(104.0, 96.0)
                            .with_material(glass)
                            .backdrop(12.0)
                    })),
            );

            // Foreground badge AFTER the alpha-masked glass in paint order, sitting ON TOP of it.
            root.child(View::new().with_style(move |s| {
                s.absolute()
                    .left(384.0)
                    .top(156.0)
                    .z_index(20.0)
                    .size(48.0, 24.0)
                    .background(fg_badge_color)
                    .corner_radius(Radius::Px(6.0))
            }))
        };

        let tile_a = Color::rgb(64, 145, 225);
        let tile_b = Color::rgb(230, 85, 165);
        let fg_a = Color::rgb(220, 70, 70);
        let fg_b = Color::rgb(55, 210, 125);

        // Frame 1: 3 badges before the glass card -> initial miss populates blur cache.
        let mut t1 = ViewTree::new(build_scene(3, tile_a, fg_a)).expect("t1");
        inc.layout_view_tree(&mut t1, GLASS_W as f32, GLASS_H as f32, 0.0)
            .expect("l1");
        inc.render_clipped_view_tree(&t1, CLEAR).expect("f1");
        let s1 = inc.compositor().damage_stats();
        assert_eq!(s1.blur_cache_hits, 0);
        assert_eq!(s1.blur_cache_misses, 1);

        // Frame 2: delete 2 top-left badges so `curr_cut` shrinks while damage stays disjoint
        // from the alpha-masked container (alpha_mask.rs skips the group on cache hit).
        let mut t2 = ViewTree::new(build_scene(1, tile_a, fg_a)).expect("t2");
        inc.layout_view_tree(&mut t2, GLASS_W as f32, GLASS_H as f32, 0.0)
            .expect("l2");
        let px2_inc = inc.render_clipped_view_tree(&t2, CLEAR).expect("f2 inc");
        let s2 = inc.compositor().damage_stats();
        assert!(!s2.full_redraw, "expected partial redraw on f2, got {s2:?}");
        assert_eq!(s2.blur_cache_hits, 1, "expected blur hit on f2, got {s2:?}");
        assert_eq!(
            s2.blur_cache_misses, 0,
            "expected 0 misses on f2, got {s2:?}"
        );

        let mut fresh2 = make_sized_ctx(GLASS_W, GLASS_H, 1.0);
        let px2_fresh = fresh2
            .render_clipped_view_tree(&t2, CLEAR)
            .expect("f2 fresh");
        assert_eq!(px2_inc, px2_fresh);

        // Frame 3: mutate ONLY the foreground badge ON TOP of the glass card.
        // If Frame 2 had left `scene_item_cut` stale at Frame 1's index, `pre_backdrop_damage`
        // would now slice past the glass into the foreground badge and falsely miss the cache.
        let mut t3 = ViewTree::new(build_scene(1, tile_a, fg_b)).expect("t3");
        inc.layout_view_tree(&mut t3, GLASS_W as f32, GLASS_H as f32, 0.0)
            .expect("l3");
        let px3_inc = inc.render_clipped_view_tree(&t3, CLEAR).expect("f3 inc");
        let s3 = inc.compositor().damage_stats();
        assert!(!s3.full_redraw);
        assert_eq!(
            s3.blur_cache_hits, 1,
            "foreground mutation over skipped alpha-masked glass must keep hitting blur cache after item-cut shift"
        );
        assert_eq!(s3.blur_cache_misses, 0);

        let mut fresh3 = make_sized_ctx(GLASS_W, GLASS_H, 1.0);
        let px3_fresh = fresh3
            .render_clipped_view_tree(&t3, CLEAR)
            .expect("f3 fresh");
        assert_eq!(px3_inc, px3_fresh);

        // Frame 4: mutate the background tile behind the alpha-masked glass -> must miss and match fresh.
        let mut t4 = ViewTree::new(build_scene(1, tile_b, fg_b)).expect("t4");
        inc.layout_view_tree(&mut t4, GLASS_W as f32, GLASS_H as f32, 0.0)
            .expect("l4");
        let px4_inc = inc.render_clipped_view_tree(&t4, CLEAR).expect("f4 inc");
        let s4 = inc.compositor().damage_stats();
        assert_eq!(s4.blur_cache_hits, 0);
        assert_eq!(s4.blur_cache_misses, 1);

        let mut fresh4 = make_sized_ctx(GLASS_W, GLASS_H, 1.0);
        let px4_fresh = fresh4
            .render_clipped_view_tree(&t4, CLEAR)
            .expect("f4 fresh");
        assert_eq!(px4_inc, px4_fresh);
    }
}
