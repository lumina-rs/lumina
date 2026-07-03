//! Golden image tests for overflow:hidden + corner_radius stencil clipping.
//!
//! Verifies that children of a container with `overflow: Hidden` and non-zero
//! `corner_radii` are clipped to the parent's rounded rectangle boundary.
//! This matches CSS `overflow: hidden` + `border-radius` behavior.

use lumina::api::{Color, Overflow, Quad, Shape, View};
use lumina::layout::{ClipRegion, ClippedQuadGroup, InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;

// ==========================================================================
// Direct compositor path: hand-built ClippedQuadGroups with stencil clips
// ==========================================================================

/// Helper to create a stencil-clipped group.
fn stencil_group(
    clip_shape: Shape,
    bounds: [f32; 4],
    corner_radii: [f32; 4],
    quads: Vec<Quad>,
) -> ClippedQuadGroup {
    ClippedQuadGroup {
        filter: None,
        clip_rect: Some(bounds),
        clip_shapes: vec![ClipRegion {
            shape: clip_shape,
            bounds,
            corner_radii,
            depth: 1,
        }],
        alpha_mask: None,
        quads,
        overlay_index: None,
        screen_layer: None,
        scroll_container_key: None,
    }
}

/// Red rectangle clipped to a rounded rect — corners should be cut.
#[test]
#[ignore = "requires GPU backend"]
fn golden_stencil_rounded_rect() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("Failed to create harness");

    let groups = vec![stencil_group(
        Shape::RoundedRect,
        [10.0, 10.0, 180.0, 180.0],
        [24.0; 4],
        vec![
            Quad::new()
                .at(10.0, 10.0)
                .size(180.0, 180.0)
                .color(Color::srgb(0.9, 0.2, 0.2)),
        ],
    )];

    let result = harness
        .render_clipped_groups_and_compare(
            "overflow_clip/stencil_rounded_rect",
            &groups,
            wgpu::Color::BLACK,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Ellipse stencil clip — circle cutout on a blue square.
#[test]
#[ignore = "requires GPU backend"]
fn golden_stencil_ellipse() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("Failed to create harness");

    let groups = vec![stencil_group(
        Shape::Ellipse,
        [10.0, 10.0, 180.0, 180.0],
        [0.0; 4],
        vec![
            Quad::new()
                .at(10.0, 10.0)
                .size(180.0, 180.0)
                .color(Color::srgb(0.2, 0.4, 0.9)),
        ],
    )];

    let result = harness
        .render_clipped_groups_and_compare(
            "overflow_clip/stencil_ellipse",
            &groups,
            wgpu::Color::BLACK,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Asymmetric corner radii — different radius per corner.
#[test]
#[ignore = "requires GPU backend"]
fn golden_stencil_asymmetric_radii() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(300, 200)).expect("Failed to create harness");

    let groups = vec![stencil_group(
        Shape::RoundedRect,
        [10.0, 10.0, 280.0, 180.0],
        [40.0, 8.0, 40.0, 8.0], // big TL, small TR, big BR, small BL
        vec![
            Quad::new()
                .at(10.0, 10.0)
                .size(280.0, 180.0)
                .color(Color::srgb(0.2, 0.8, 0.4)),
        ],
    )];

    let result = harness
        .render_clipped_groups_and_compare(
            "overflow_clip/stencil_asymmetric_radii",
            &groups,
            wgpu::Color::BLACK,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// ==========================================================================
// ViewTree path: overflow:hidden + corner_radius auto-promotion
// ==========================================================================

/// End-to-end: ViewTree with overflow:hidden + corner_radius auto-promotes
/// to stencil clipping. Red child fills a rounded blue container.
#[test]
#[ignore = "requires GPU backend"]
fn golden_viewtree_overflow_rounded() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("Failed to create harness");

    let child = View::new().with_style(|s| {
        s.width_percent(100.0)
            .height_percent(100.0)
            .background(Color::srgb(0.9, 0.2, 0.2))
    });

    let container = View::new()
        .with_style(|s| {
            s.width(180.0)
                .height(180.0)
                .overflow(Overflow::Hidden)
                .corner_radius(24.0)
                .background(Color::srgb(0.2, 0.4, 0.9))
        })
        .child(child);

    let root = View::new()
        .with_style(|s| {
            s.width(200.0)
                .height(200.0)
                .center()
                .background(Color::BLACK)
        })
        .child(container);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 200.0).unwrap();

    let interaction = InteractionContext::new();
    let groups = tree
        .generate_clipped_scene_uncached(&interaction, 0.0)
        .quad_groups;

    let result = harness
        .render_clipped_groups_and_compare(
            "overflow_clip/viewtree_overflow_rounded",
            &groups,
            wgpu::Color::BLACK,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Overflow:hidden WITHOUT corner_radius should clip rectangularly (no stencil).
/// Child extends beyond parent bounds — should be cut at the rect edge.
#[test]
#[ignore = "requires GPU backend"]
fn golden_viewtree_overflow_rect_only() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("Failed to create harness");

    let child = View::new().with_style(|s| {
        s.width(300.0)
            .height(300.0)
            .background(Color::srgb(0.9, 0.6, 0.1))
    });

    let container = View::new()
        .with_style(|s| {
            s.width(140.0)
                .height(140.0)
                .overflow(Overflow::Hidden)
                // No corner_radius — should use scissor only
                .background(Color::srgb(0.2, 0.2, 0.3))
        })
        .child(child);

    let root = View::new()
        .with_style(|s| {
            s.width(200.0)
                .height(200.0)
                .center()
                .background(Color::BLACK)
        })
        .child(container);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 200.0).unwrap();

    let interaction = InteractionContext::new();
    let groups = tree
        .generate_clipped_scene_uncached(&interaction, 0.0)
        .quad_groups;

    let result = harness
        .render_clipped_groups_and_compare(
            "overflow_clip/viewtree_overflow_rect_only",
            &groups,
            wgpu::Color::BLACK,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}
