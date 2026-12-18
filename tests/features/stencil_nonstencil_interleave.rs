//! Tests that stencil-clipped and non-stencil groups render in their original
//! order (painter's algorithm), NOT batched by type.
//!
//! This is a regression test for the bug where `render_clipped_quad_groups`
//! rendered all non-stencil groups first and all stencil groups second,
//! ignoring the group ordering from view_tree_render.rs. The symptom was that
//! stencil-clipped content (e.g. overflow:hidden containers) always painted
//! on top of later non-stencil siblings (e.g. slider thumbs).

use lumina::api::{Color, Quad, Shape};
use lumina::layout::{ClipRegion, ClippedQuadGroup};
use lumina::testing::CompositorTestHarness;

/// Helper: a non-stencil group with a single colored quad.
fn plain_group(x: f32, y: f32, w: f32, h: f32, color: Color) -> ClippedQuadGroup {
    ClippedQuadGroup {
        filter: None,
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: None,
        quads: vec![Quad::new().at(x, y).size(w, h).color(color)],
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
        ..Default::default()
    }
}

/// Helper: a stencil-clipped group (simulates overflow:hidden + border-radius).
fn stencil_group(bounds: [f32; 4], corner_radii: [f32; 4], quads: Vec<Quad>) -> ClippedQuadGroup {
    ClippedQuadGroup {
        filter: None,
        clip_rect: Some(bounds),
        clip_shapes: vec![ClipRegion {
            shape: Shape::RoundedRect,
            bounds,
            corner_radii,
            depth: 1,
        }],
        alpha_mask: None,
        quads,
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
        ..Default::default()
    }
}

/// Non-stencil group appearing AFTER a stencil group in the array should
/// paint on top of the stencil group's content (painter's algorithm).
///
/// Layout:
/// - Group 0 (stencil): red rect at (20,20) 160x160, clipped to rounded rect
/// - Group 1 (non-stencil): blue rect at (60,60) 80x80, overlapping the stencil content
///
/// At pixel (100, 100) — the center of the blue rect — we should see blue,
/// because the non-stencil group comes after the stencil group.
///
/// Before the fix, the compositor rendered all non-stencil groups first, then
/// all stencil groups, so the red stencil content would paint over the blue.
#[test]
#[ignore = "requires GPU backend"]
fn nonstencil_after_stencil_paints_on_top() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("Failed to create harness");

    let groups = vec![
        // Group 0: stencil-clipped red content (renders first = underneath)
        stencil_group(
            [20.0, 20.0, 160.0, 160.0],
            [16.0; 4],
            vec![
                Quad::new()
                    .at(20.0, 20.0)
                    .size(160.0, 160.0)
                    .color(Color::srgb(0.9, 0.1, 0.1)),
            ],
        ),
        // Group 1: non-stencil blue content (renders second = on top)
        plain_group(60.0, 60.0, 80.0, 80.0, Color::srgb(0.1, 0.1, 0.9)),
    ];

    let pixels = harness
        .render_clipped_groups(&groups, wgpu::Color::BLACK)
        .expect("Render failed");

    // Sample center of the blue rect (100, 100)
    let idx = (100 * 200 + 100) * 4;
    let (r, g, b) = (pixels[idx], pixels[idx + 1], pixels[idx + 2]);

    assert!(
        b > 150 && r < 80,
        "Expected blue on top at (100,100), got RGB({r}, {g}, {b}). \
         Stencil content painted over non-stencil sibling — interleaving is broken."
    );
}

/// Stencil group appearing AFTER a non-stencil group should paint on top.
///
/// This is the inverse case: the stencil group is the later sibling, so its
/// clipped content should occlude the earlier non-stencil content.
#[test]
#[ignore = "requires GPU backend"]
fn stencil_after_nonstencil_paints_on_top() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("Failed to create harness");

    let groups = vec![
        // Group 0: non-stencil green content (renders first = underneath)
        plain_group(40.0, 40.0, 120.0, 120.0, Color::srgb(0.1, 0.9, 0.1)),
        // Group 1: stencil-clipped red content (renders second = on top)
        stencil_group(
            [60.0, 60.0, 80.0, 80.0],
            [12.0; 4],
            vec![
                Quad::new()
                    .at(60.0, 60.0)
                    .size(80.0, 80.0)
                    .color(Color::srgb(0.9, 0.1, 0.1)),
            ],
        ),
    ];

    let pixels = harness
        .render_clipped_groups(&groups, wgpu::Color::BLACK)
        .expect("Render failed");

    // Sample center of overlap (100, 100) — should be red (stencil on top)
    let idx = (100 * 200 + 100) * 4;
    let (r, g, b) = (pixels[idx], pixels[idx + 1], pixels[idx + 2]);

    assert!(
        r > 150 && g < 80,
        "Expected red on top at (100,100), got RGB({r}, {g}, {b}). \
         Stencil content should paint over earlier non-stencil sibling."
    );
}

/// Multiple interleaved stencil and non-stencil groups maintain paint order.
///
/// Layout (in group order):
/// - Group 0 (stencil): red, full overlap area
/// - Group 1 (non-stencil): green, full overlap area
/// - Group 2 (stencil): blue, full overlap area
///
/// At the center, blue should be visible (last painter wins).
#[test]
#[ignore = "requires GPU backend"]
fn multiple_interleaved_groups_paint_in_order() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("Failed to create harness");

    let groups = vec![
        // Group 0: stencil red (bottom)
        stencil_group(
            [40.0, 40.0, 120.0, 120.0],
            [8.0; 4],
            vec![
                Quad::new()
                    .at(40.0, 40.0)
                    .size(120.0, 120.0)
                    .color(Color::srgb(0.9, 0.1, 0.1)),
            ],
        ),
        // Group 1: non-stencil green (middle)
        plain_group(40.0, 40.0, 120.0, 120.0, Color::srgb(0.1, 0.9, 0.1)),
        // Group 2: stencil blue (top)
        stencil_group(
            [40.0, 40.0, 120.0, 120.0],
            [8.0; 4],
            vec![
                Quad::new()
                    .at(40.0, 40.0)
                    .size(120.0, 120.0)
                    .color(Color::srgb(0.1, 0.1, 0.9)),
            ],
        ),
    ];

    let pixels = harness
        .render_clipped_groups(&groups, wgpu::Color::BLACK)
        .expect("Render failed");

    // Center (100, 100) should be blue — last group wins
    let idx = (100 * 200 + 100) * 4;
    let (r, g, b) = (pixels[idx], pixels[idx + 1], pixels[idx + 2]);

    assert!(
        b > 150 && r < 80 && g < 80,
        "Expected blue at (100,100), got RGB({r}, {g}, {b}). \
         Last stencil group should paint on top of interleaved non-stencil."
    );
}

/// A group with clip shapes but no quads must not shift the stencil shapes of
/// the groups after it.
///
/// Every group's clip shapes become stencil-write quads, but a group with no
/// quads draws nothing and is skipped — which must step past its stencil
/// writes too, or the next group writes the empty group's shape instead of
/// its own.
///
/// Layout (200x100):
/// - Group 0: no quads, clipped to the left half
/// - Group 1: a full-surface green quad, clipped to the right half
///
/// Green belongs only in the right half.
#[test]
#[ignore = "requires GPU backend"]
fn empty_stencil_group_keeps_later_clip_shapes_aligned() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 100)).expect("Failed to create harness");

    let clipped_to = |bounds: [f32; 4], quads: Vec<Quad>| ClippedQuadGroup {
        clip_shapes: vec![ClipRegion {
            shape: Shape::RoundedRect,
            bounds,
            corner_radii: [0.0; 4],
            depth: 1,
        }],
        quads,
        ..Default::default()
    };
    let groups = vec![
        clipped_to([0.0, 0.0, 100.0, 100.0], Vec::new()),
        clipped_to(
            [100.0, 0.0, 100.0, 100.0],
            vec![
                Quad::new()
                    .at(0.0, 0.0)
                    .size(200.0, 100.0)
                    .color(Color::srgb(0.1, 0.9, 0.1)),
            ],
        ),
    ];

    let pixels = harness
        .render_clipped_groups(&groups, wgpu::Color::BLACK)
        .expect("Render failed");

    let green_at = |x: usize, y: usize| {
        let idx = (y * 200 + x) * 4;
        pixels[idx + 1] > 150 && pixels[idx] < 80
    };
    assert!(
        green_at(150, 50),
        "the right half is group 1's clip and must show its green quad"
    );
    assert!(
        !green_at(50, 50),
        "green in the left half: group 1 wrote the empty group 0's clip shape"
    );
}
