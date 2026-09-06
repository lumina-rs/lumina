//! Golden image tests for alpha mask rendering.
//!
//! These tests verify the RTT + mask texture + masked blit compositing pipeline.
//! Alpha masks apply smooth SDF-based clipping to children via offscreen rendering.

use lumina::api::{Color, Quad, Shape};
use lumina::layout::ClippedQuadGroup;
use lumina::testing::CompositorTestHarness;

/// Helper to create a ClippedQuadGroup with an alpha mask.
fn masked_group(
    mask_shape: Shape,
    bounds: [f32; 4],
    corner_radii: [f32; 4],
    feather: f32,
    quads: Vec<Quad>,
) -> ClippedQuadGroup {
    ClippedQuadGroup {
        filter: None,
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: Some(lumina::layout::AlphaMaskRegion {
            shape: mask_shape,
            bounds,
            corner_radii,
            feather,
        }),
        quads,
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
    }
}

/// Elliptical alpha mask clipping a colored rectangle.
#[test]
#[ignore = "requires GPU backend"]
fn golden_alpha_mask_ellipse() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("Failed to create harness");

    let groups = vec![masked_group(
        Shape::Ellipse,
        [0.0, 0.0, 200.0, 200.0],
        [0.0; 4],
        1.0,
        vec![
            Quad::new()
                .at(0.0, 0.0)
                .size(200.0, 200.0)
                .color(Color::srgb(0.2, 0.5, 0.8)),
        ],
    )];

    let result = harness
        .render_clipped_groups_and_compare("alpha_masks/ellipse", &groups, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Rounded rectangle alpha mask with large feather for soft edge.
#[test]
#[ignore = "requires GPU backend"]
fn golden_alpha_mask_soft_rounded_rect() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("Failed to create harness");

    let groups = vec![masked_group(
        Shape::RoundedRect,
        [10.0, 10.0, 180.0, 180.0],
        [24.0; 4],
        12.0,
        vec![
            Quad::new()
                .at(10.0, 10.0)
                .size(180.0, 180.0)
                .color(Color::srgb(0.8, 0.3, 0.3)),
        ],
    )];

    let result = harness
        .render_clipped_groups_and_compare(
            "alpha_masks/soft_rounded_rect",
            &groups,
            wgpu::Color::WHITE,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Multiple children inside one alpha mask.
#[test]
#[ignore = "requires GPU backend"]
fn golden_alpha_mask_multiple_children() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(300, 200)).expect("Failed to create harness");

    let groups = vec![masked_group(
        Shape::Ellipse,
        [0.0, 0.0, 300.0, 200.0],
        [0.0; 4],
        2.0,
        vec![
            // Red left half
            Quad::new()
                .at(0.0, 0.0)
                .size(150.0, 200.0)
                .color(Color::srgb(0.9, 0.2, 0.2)),
            // Blue right half
            Quad::new()
                .at(150.0, 0.0)
                .size(150.0, 200.0)
                .color(Color::srgb(0.2, 0.2, 0.9)),
        ],
    )];

    let result = harness
        .render_clipped_groups_and_compare(
            "alpha_masks/multiple_children",
            &groups,
            wgpu::Color::WHITE,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Alpha mask with high feather for gradient-like edge fade.
#[test]
#[ignore = "requires GPU backend"]
fn golden_alpha_mask_high_feather() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 200))
        .expect("Failed to create harness")
        .with_blur_criterion();

    let groups = vec![masked_group(
        Shape::RoundedRect,
        [0.0, 0.0, 200.0, 200.0],
        [0.0; 4],
        40.0, // Very large feather — gradient-like fade
        vec![
            Quad::new()
                .at(0.0, 0.0)
                .size(200.0, 200.0)
                .color(Color::srgb(0.3, 0.8, 0.4)),
        ],
    )];

    let result = harness
        .render_clipped_groups_and_compare("alpha_masks/high_feather", &groups, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Mixed groups: unmasked group followed by masked group.
#[test]
#[ignore = "requires GPU backend"]
fn golden_alpha_mask_mixed_groups() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 200)).expect("Failed to create harness");

    let groups = vec![
        // Unmasked background quad
        ClippedQuadGroup {
            filter: None,
            clip_rect: None,
            clip_shapes: vec![],
            alpha_mask: None,
            quads: vec![
                Quad::new()
                    .at(10.0, 10.0)
                    .size(180.0, 180.0)
                    .color(Color::srgb(0.9, 0.9, 0.9))
                    .corner_radius(8.0),
            ],
            overlay_index: None,
            screen_layer: None,
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: None,
        },
        // Masked foreground
        masked_group(
            Shape::Ellipse,
            [200.0, 0.0, 200.0, 200.0],
            [0.0; 4],
            1.0,
            vec![
                Quad::new()
                    .at(200.0, 0.0)
                    .size(200.0, 200.0)
                    .color(Color::srgb(0.2, 0.5, 0.8)),
            ],
        ),
    ];

    let result = harness
        .render_clipped_groups_and_compare("alpha_masks/mixed_groups", &groups, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Star alpha mask — polygon with inner/outer vertices.
/// This is critical for regression: the buffer write race bug (pre-accumulation fix)
/// was only visible with polygon shapes like stars.
#[test]
#[ignore = "requires GPU backend"]
fn golden_alpha_mask_star() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("Failed to create harness");

    let groups = vec![masked_group(
        Shape::star(5, lumina::CLASSIC_STAR_RATIO),
        [0.0, 0.0, 200.0, 200.0],
        [0.0; 4],
        2.0,
        vec![
            Quad::new()
                .at(0.0, 0.0)
                .size(200.0, 200.0)
                .color(Color::srgb(0.6, 0.2, 0.8)),
        ],
    )];

    let result = harness
        .render_clipped_groups_and_compare("alpha_masks/star", &groups, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Multiple concurrent alpha mask groups — tests pre-accumulation pattern.
/// Each group gets its own mask shape instance at a unique buffer offset.
/// Regression test for the buffer write race condition where all masks
/// were written to offset 0 and only the last shape survived.
#[test]
#[ignore = "requires GPU backend"]
fn golden_alpha_mask_concurrent_shapes() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 200)).expect("Failed to create harness");

    let groups = vec![
        // Left: hexagonal mask
        masked_group(
            Shape::hexagon(),
            [0.0, 0.0, 200.0, 200.0],
            [0.0; 4],
            2.0,
            vec![
                Quad::new()
                    .at(0.0, 0.0)
                    .size(200.0, 200.0)
                    .color(Color::srgb(0.2, 0.8, 0.4)),
            ],
        ),
        // Right: star mask
        masked_group(
            Shape::star(5, lumina::CLASSIC_STAR_RATIO),
            [200.0, 0.0, 200.0, 200.0],
            [0.0; 4],
            2.0,
            vec![
                Quad::new()
                    .at(200.0, 0.0)
                    .size(200.0, 200.0)
                    .color(Color::srgb(0.8, 0.4, 0.2)),
            ],
        ),
    ];

    let result = harness
        .render_clipped_groups_and_compare(
            "alpha_masks/concurrent_shapes",
            &groups,
            wgpu::Color::WHITE,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Hexagonal alpha mask.
#[test]
#[ignore = "requires GPU backend"]
fn golden_alpha_mask_hexagon() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("Failed to create harness");

    let groups = vec![masked_group(
        Shape::hexagon(),
        [0.0, 0.0, 200.0, 200.0],
        [0.0; 4],
        2.0,
        vec![
            Quad::new()
                .at(0.0, 0.0)
                .size(200.0, 200.0)
                .color(Color::srgb(0.8, 0.6, 0.2)),
        ],
    )];

    let result = harness
        .render_clipped_groups_and_compare("alpha_masks/hexagon", &groups, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}
