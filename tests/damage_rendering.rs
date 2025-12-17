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
