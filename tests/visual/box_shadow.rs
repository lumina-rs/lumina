//! Golden image tests for CSS `box-shadow`: stacked outer and inset shadows,
//! spread, and the rounded-rect closed form vs the ellipse fallback path.

use lumina::{Color, Material, QuadInstance, Shadow};

use crate::common::GradientTestHarness;

fn outer(offset: [f32; 2], blur: f32, spread: f32, color: Color) -> Shadow {
    Shadow {
        offset,
        blur,
        spread,
        color,
        inset: false,
    }
}

fn inset(offset: [f32; 2], blur: f32, spread: f32, color: Color) -> Shadow {
    Shadow {
        offset,
        blur,
        spread,
        color,
        inset: true,
    }
}

/// Identical shadow lists must intern to the same range, so two materials with
/// the same style deduplicate to a single id — while a different list does not.
/// This is the invariant that keeps repeated styles (e.g. every button) cheap.
#[test]
#[ignore = "requires GPU backend"]
fn shadow_lists_deduplicate() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(64, 64)).expect("Failed to create harness");

    let stack = || {
        Material::new().box_shadow(vec![
            outer([0.0, 6.0], 8.0, 0.0, Color::BLACK.with_alpha(0.3)),
            inset([0.0, 4.0], 8.0, 0.0, Color::BLACK.with_alpha(0.8)),
        ])
    };

    let id1 = harness.add_custom_material(stack());
    let id2 = harness.add_custom_material(stack());
    assert_eq!(id1, id2, "identical shadow stacks must deduplicate");

    let different = Material::new().box_shadow(vec![outer(
        [0.0, 2.0],
        4.0,
        0.0,
        Color::BLACK.with_alpha(0.3),
    )]);
    let id3 = harness.add_custom_material(different);
    assert_ne!(
        id1, id3,
        "a different shadow list must be a distinct material"
    );
}

/// A single soft outer shadow lifting a rounded card off the surface.
#[test]
#[ignore = "requires GPU backend"]
fn golden_single_outer_shadow() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::new().box_shadow(vec![outer(
        [0.0, 8.0],
        18.0,
        0.0,
        Color::BLACK.with_alpha(0.4),
    )]);
    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(110.0, 80.0)
        .size(180.0, 130.0)
        .color(Color::WHITE)
        .material(mat_id)
        .corner_radii([20.0; 4])];

    let result = harness
        .render_and_compare("box_shadow/single_outer", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// The gel-button stack: two outer shadows (drop + ambient) plus two inset
/// shadows (deep top shading + inner rim), exercising the full stacked path.
#[test]
#[ignore = "requires GPU backend"]
fn golden_stacked_outer_and_inset() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::new().box_shadow(vec![
        outer([0.0, 6.0], 8.0, 0.0, Color::BLACK.with_alpha(0.3)),
        outer(
            [0.0, 2.0],
            2.0,
            0.0,
            Color::srgb(0.0, 0.3, 0.73).with_alpha(0.5),
        ),
        inset(
            [0.0, 4.0],
            8.0,
            0.0,
            Color::srgb(0.0, 0.07, 0.19).with_alpha(0.8),
        ),
        inset(
            [0.0, 6.0],
            8.0,
            4.0,
            Color::srgb(0.0, 0.3, 0.73).with_alpha(0.75),
        ),
    ]);
    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(120.0, 110.0)
        .size(160.0, 80.0)
        .color(Color::srgb(0.13, 0.45, 0.78))
        .material(mat_id)
        .corner_radii([40.0; 4])];

    let result = harness
        .render_and_compare("box_shadow/stacked", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// A single inset shadow with positive spread — the shadow grows inward and is
/// clipped to the shape interior.
#[test]
#[ignore = "requires GPU backend"]
fn golden_inset_with_spread() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::new().box_shadow(vec![inset(
        [0.0, 0.0],
        12.0,
        6.0,
        Color::BLACK.with_alpha(0.55),
    )]);
    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(110.0, 80.0)
        .size(180.0, 130.0)
        .color(Color::srgb(0.9, 0.9, 0.92))
        .material(mat_id)
        .corner_radii([16.0; 4])];

    let result = harness
        .render_and_compare("box_shadow/inset_spread", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Per-corner radii through the exact closed form: a mixed-radii card (one
/// corner sharp) and an over-half bar in the gel-shine proportions (top arcs
/// cross the horizontal midline, side edges fully consumed), each casting an
/// outer and an inset shadow. Before per-corner support both silhouettes
/// shadowed as if every corner had the top-left radius.
#[test]
#[ignore = "requires GPU backend"]
fn golden_per_corner_radii() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let card_material = Material::new().box_shadow(vec![
        outer([8.0, 10.0], 20.0, 0.0, Color::BLACK.with_alpha(0.45)),
        inset([0.0, 6.0], 10.0, 0.0, Color::BLACK.with_alpha(0.5)),
    ]);
    let card_mat = harness.add_custom_material(card_material);
    let bar_material = Material::new().box_shadow(vec![
        outer(
            [0.0, 8.0],
            14.0,
            0.0,
            Color::srgb(0.05, 0.15, 0.5).with_alpha(0.55),
        ),
        inset([0.0, 4.0], 8.0, 0.0, Color::BLACK.with_alpha(0.6)),
    ]);
    let bar_mat = harness.add_custom_material(bar_material);
    harness.sync().expect("sync failed");

    let quads = [
        QuadInstance::new()
            .at(60.0, 40.0)
            .size(160.0, 110.0)
            .color(Color::WHITE)
            .material(card_mat)
            .corner_radii([40.0, 8.0, 24.0, 0.0]),
        // Over-half: on the 40px-tall bar the 30px top arcs pass the
        // midline and meet the 10px bottom arcs tangentially (30 + 10 = 40,
        // the side edges are fully consumed).
        QuadInstance::new()
            .at(70.0, 210.0)
            .size(260.0, 40.0)
            .color(Color::srgb(0.85, 0.88, 0.95))
            .material(bar_mat)
            .corner_radii([30.0, 30.0, 10.0, 10.0]),
    ];

    let result = harness
        .render_and_compare("box_shadow/per_corner", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Outer spread larger than some radii: css-backgrounds-3 eases the growth
/// with `growth · (1 + (r/growth − 1)³)`, so the nearly-sharp corners (r=2)
/// stay nearly sharp in the shadow perimeter while the round corners (r=24)
/// grow by the full spread. A linear `r + spread` would inflate all four
/// into visibly round corners.
#[test]
#[ignore = "requires GPU backend"]
fn golden_outer_spread_easing() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::new().box_shadow(vec![outer(
        [0.0, 0.0],
        6.0,
        16.0,
        Color::srgb(0.1, 0.1, 0.3).with_alpha(0.5),
    )]);
    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(120.0, 90.0)
        .size(160.0, 120.0)
        .color(Color::WHITE)
        .material(mat_id)
        .corner_radii([2.0, 24.0, 2.0, 24.0])];

    let result = harness
        .render_and_compare("box_shadow/spread_easing", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Stacked shadows on an ellipse, exercising the `gaussian_coverage(sdf)`
/// fallback (the closed form is rounded-rect only).
#[test]
#[ignore = "requires GPU backend"]
fn golden_shadow_on_ellipse() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::new().box_shadow(vec![
        outer([0.0, 6.0], 16.0, 0.0, Color::BLACK.with_alpha(0.4)),
        inset([0.0, 4.0], 10.0, 0.0, Color::BLACK.with_alpha(0.45)),
    ]);
    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(110.0, 90.0)
        .size(180.0, 120.0)
        .color(Color::srgb(0.85, 0.5, 0.3))
        .material(mat_id)
        .with_shape_type(1)]; // Ellipse

    let result = harness
        .render_and_compare("box_shadow/ellipse", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}
