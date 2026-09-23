//! Golden and behavioral tests for perspective-projected 3D rotations.
//!
//! A quad with a 3D rotation and a perspective camera must foreshorten
//! toward the camera's vanishing point (CSS `perspective` + `rotateX`),
//! not just squash orthographically. These tests pin:
//! - the rotation sign convention (positive `rotate_x` tilts the top away),
//! - the exact projected geometry against the closed form,
//! - that a camera on unrotated geometry is a pixel-exact no-op,
//! - that `transform_origin_z` lifts the rotation pivot off the quad plane,
//! - near-plane saturation (no inversion when geometry nears the camera).

use lumina::Rotation3D;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::testing::CompositorTestHarness;
use lumina::{Radius, Space};

const RED: Color = Color {
    r: 1.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

/// Mirror of the shader's quaternion → mat3 conversion (sdf.wgsl,
/// `quat_to_mat3`), kept here to pin the rotation convention CPU-side.
/// WGSL mat3x3 is column-major: constructor args are columns.
fn quat_to_mat3_cols(q: [f32; 4]) -> [[f32; 3]; 3] {
    let [x, y, z, w] = q;
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y + w * z),
            2.0 * (x * z - w * y),
        ],
        [
            2.0 * (x * y - w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + w * x),
        ],
        [
            2.0 * (x * z + w * y),
            2.0 * (y * z - w * x),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

/// Applies the column-major matrix to a point, as `mat * vec` does in WGSL.
fn mat3_mul(cols: [[f32; 3]; 3], p: [f32; 3]) -> [f32; 3] {
    let mut out = [0.0f32; 3];
    for (c, col) in cols.iter().enumerate() {
        for (r, out_r) in out.iter_mut().enumerate() {
            *out_r += col[r] * p[c];
        }
    }
    out
}

/// Horizontal extent (inclusive) of strongly-red pixels in one row.
fn red_row_extent(pixels: &[u8], width: u32, row: u32) -> Option<(u32, u32)> {
    let stride = (width * 4) as usize;
    let row_bytes = &pixels[row as usize * stride..][..stride];
    let mut extent = None;
    for x in 0..width {
        let px = &row_bytes[(x * 4) as usize..][..4];
        if px[0] > 200 && px[1] < 100 && px[2] < 100 {
            extent = Some(match extent {
                None => (x, x),
                Some((lo, _)) => (lo, x),
            });
        }
    }
    extent
}

/// Rows (first, last) containing strongly-red pixels.
fn red_row_span(pixels: &[u8], width: u32, height: u32) -> Option<(u32, u32)> {
    let mut span = None;
    for y in 0..height {
        if red_row_extent(pixels, width, y).is_some() {
            span = Some(match span {
                None => (y, y),
                Some((first, _)) => (first, y),
            });
        }
    }
    span
}

/// Widest strongly-red row extent in the image, in pixels.
fn max_red_width(pixels: &[u8], width: u32, height: u32) -> u32 {
    (0..height)
        .filter_map(|y| red_row_extent(pixels, width, y))
        .map(|(lo, hi)| hi - lo + 1)
        .max()
        .unwrap_or(0)
}

/// Pins the rotation sign convention the perspective math depends on:
/// `Rotation3D::rotate_x(+θ)` must send the top edge (local -y, y-down
/// screen space) to negative z — away from the viewer — matching both the
/// API's documented behavior and CSS `rotateX`. The shader's perspective
/// divide (`w = 1 - z/d`) then makes that edge recede (w > 1 shrinks).
#[test]
fn rotate_x_positive_tilts_top_away_from_viewer() {
    let q = Rotation3D::rotate_x(60.0).to_quaternion();
    let cols = quat_to_mat3_cols(q);

    // Top-edge point of a centered quad: x = 0, y = -1 (y-down), on the
    // quad plane (z = 0).
    let top = mat3_mul(cols, [0.0, -1.0, 0.0]);
    assert!(
        top[2] < -0.5,
        "top edge should rotate away from the viewer (z < 0), got z = {}",
        top[2]
    );

    // And the projective w it produces must exceed 1 (receding shrinks).
    let d = 800.0;
    let w = 1.0 - (top[2] * 100.0) / d; // ±100px half-height quad
    assert!(w > 1.0, "receding edge must get w > 1, got {w}");
}

/// Pins today's orthographic projection of a 3D rotation (no camera):
/// rotate_x squashes vertically with no foreshortening. This golden is the
/// backwards-compatibility contract — it must never shift when perspective
/// features evolve.
#[test]
#[ignore = "requires GPU backend"]
fn golden_perspective_rotate_x_orthographic() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let quads = [QuadInstance::new()
        .at(100.0, 50.0)
        .size(200.0, 200.0)
        .color(RED)
        .rotation_3d(Rotation3D::rotate_x(60.0))];

    let result = harness
        .render_and_compare(
            "perspective/rotate_x_orthographic",
            &quads,
            wgpu::Color::WHITE,
        )
        .expect("Render failed");
    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// The same rotation with a camera: the top edge recedes toward the
/// vanishing point and narrows, the bottom edge comes toward the viewer
/// and widens — a trapezoid, not a squashed rectangle.
#[test]
#[ignore = "requires GPU backend"]
fn golden_perspective_rotate_x_foreshortened() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let quads = [QuadInstance::new()
        .at(100.0, 50.0)
        .size(200.0, 200.0)
        .color(RED)
        .rotation_3d(Rotation3D::rotate_x(60.0))
        .perspective(800.0, [200.0, 150.0])];

    let result = harness
        .render_and_compare(
            "perspective/rotate_x_foreshortened",
            &quads,
            wgpu::Color::WHITE,
        )
        .expect("Render failed");
    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Verifies the projected geometry against the exact closed form.
///
/// Quad 200x200 centered at (200, 150), rotate_x(60°), camera distance
/// d = 800 with the vanishing point at the quad center. For an edge at
/// local y = ±100 (y-down):
///
/// ```text
/// z    = ±100·sin60° = ±86.60      (top edge negative = receding)
/// w    = 1 − z/d                    (top 1.10825, bottom 0.89175)
/// y'   = 150 ± 100·cos60°/w         (top 104.88, bottom 206.07)
/// half = 100/w                      (top 90.23 → width 180.5,
///                                    bottom 112.14 → width 224.3)
/// ```
#[test]
#[ignore = "requires GPU backend"]
fn perspective_foreshortening_matches_closed_form() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let quads = [QuadInstance::new()
        .at(100.0, 50.0)
        .size(200.0, 200.0)
        .color(RED)
        .rotation_3d(Rotation3D::rotate_x(60.0))
        .perspective(800.0, [200.0, 150.0])];

    let pixels = harness
        .render_simple(&quads, wgpu::Color::WHITE)
        .expect("Render failed");

    let (top_row, bottom_row) = red_row_span(&pixels, 400, 300).expect("quad not rendered");
    assert!(
        (top_row as f32 - 104.88).abs() <= 2.0,
        "top edge row: expected ~105, got {top_row}"
    );
    assert!(
        (bottom_row as f32 - 206.07).abs() <= 2.0,
        "bottom edge row: expected ~206, got {bottom_row}"
    );

    // Measure a couple of rows inside the AA fringe of each edge.
    let (top_lo, top_hi) = red_row_extent(&pixels, 400, top_row + 2).expect("top row empty");
    let top_width = (top_hi - top_lo + 1) as f32;
    // Width grows slightly moving down from the top edge; the closed-form
    // width at the edge itself is 180.5.
    assert!(
        (top_width - 180.5).abs() <= 6.0,
        "top width: expected ~180.5, got {top_width}"
    );

    let (bot_lo, bot_hi) = red_row_extent(&pixels, 400, bottom_row - 2).expect("bottom row empty");
    let bottom_width = (bot_hi - bot_lo + 1) as f32;
    assert!(
        (bottom_width - 224.3).abs() <= 6.0,
        "bottom width: expected ~224.3, got {bottom_width}"
    );

    // The vanishing point sits on the quad's vertical centerline, so the
    // trapezoid must stay horizontally centered on x = 200.
    let top_center = (top_lo + top_hi) as f32 / 2.0;
    let bottom_center = (bot_lo + bot_hi) as f32 / 2.0;
    assert!(
        (top_center - 200.0).abs() <= 2.0,
        "top center: {top_center}"
    );
    assert!(
        (bottom_center - 200.0).abs() <= 2.0,
        "bottom center: {bottom_center}"
    );

    // And the trapezoid must actually foreshorten: near edge wider.
    assert!(bottom_width > top_width + 20.0);
}

/// A camera on unrotated geometry is a mathematical no-op (every vertex
/// stays on the quad plane, so w = 1). This must hold to the byte, because
/// the tree cascade attaches the camera to every quad under a perspective
/// container, rotated or not.
#[test]
#[ignore = "requires GPU backend"]
fn perspective_camera_on_unrotated_quad_is_identity() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let plain = [QuadInstance::new()
        .at(100.0, 50.0)
        .size(200.0, 200.0)
        .color(RED)
        .corner_radius(24.0)];
    let with_camera = [plain[0].perspective(800.0, [10.0, 10.0])];

    let a = harness
        .render_simple(&plain, wgpu::Color::WHITE)
        .expect("Render failed");
    let b = harness
        .render_simple(&with_camera, wgpu::Color::WHITE)
        .expect("Render failed");
    assert!(
        a == b,
        "camera on unrotated quad must be pixel-identical to no camera"
    );
}

/// `transform_origin_z` lifts the rotation pivot off the quad plane
/// (CSS transform-origin's z length). With the pivot 50px behind the
/// plane, every point of the rotated quad ends up nearer the viewer
/// (z_view = y·sinθ + 50·(1−cosθ) + ... > plane-pivot case), so the whole
/// projection magnifies relative to origin_z = 0.
#[test]
#[ignore = "requires GPU backend"]
fn transform_origin_z_lifts_pivot_off_the_plane() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let base = QuadInstance::new()
        .at(100.0, 50.0)
        .size(200.0, 200.0)
        .color(RED)
        .rotation_3d(Rotation3D::rotate_x(60.0))
        .perspective(800.0, [200.0, 150.0]);
    let lifted = base.transform_origin_3d(0.5, 0.5, 50.0);

    let a = harness
        .render_simple(&[base], wgpu::Color::WHITE)
        .expect("Render failed");
    let b = harness
        .render_simple(&[lifted], wgpu::Color::WHITE)
        .expect("Render failed");

    // origin_z = 50, θ = 60°: z_view gains 50·(1−cos60°) = +25 everywhere,
    // so the near (bottom) edge goes from w = 0.8917 to 0.8605 and its
    // width from 224.3 to ~232.4.
    let width_a = max_red_width(&a, 400, 300) as f32;
    let width_b = max_red_width(&b, 400, 300) as f32;
    assert!(
        (width_a - 224.3).abs() <= 6.0,
        "plane-pivot width: expected ~224.3, got {width_a}"
    );
    assert!(
        (width_b - 232.4).abs() <= 6.0,
        "lifted-pivot width: expected ~232.4, got {width_b}"
    );
}

/// The launcher-fold arrangement: a column of quads sharing ONE camera,
/// folding progressively toward both ends. All receding edges must aim at
/// the same vanishing point (the strip center) — one coherent 3D space,
/// not per-quad vanishing points.
#[test]
#[ignore = "requires GPU backend"]
fn golden_perspective_shared_vanishing_point() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    // Strip centered at x = 200; five 48px quads, angles rolling
    // +60 → 0 → −60 like the Unity launcher fold.
    let vanishing = [200.0, 150.0];
    let angles = [60.0, 30.0, 0.0, -30.0, -60.0];
    let colors = [
        Color::srgb(0.9, 0.2, 0.2),
        Color::srgb(0.9, 0.6, 0.2),
        Color::srgb(0.2, 0.7, 0.3),
        Color::srgb(0.2, 0.5, 0.9),
        Color::srgb(0.6, 0.3, 0.9),
    ];

    let quads: Vec<QuadInstance> = angles
        .iter()
        .zip(colors)
        .enumerate()
        .map(|(i, (&angle, color))| {
            QuadInstance::new()
                .at(176.0, 21.0 + i as f32 * 55.0)
                .size(48.0, 48.0)
                .color(color)
                .corner_radius(8.0)
                .rotation_3d(Rotation3D::rotate_x(angle))
                .perspective(600.0, vanishing)
        })
        .collect();

    let result = harness
        .render_and_compare(
            "perspective/shared_vanishing_point",
            &quads,
            wgpu::Color::WHITE,
        )
        .expect("Render failed");
    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Geometry approaching the camera plane saturates (w clamped at 0.05,
/// max 20x magnification) instead of inverting or producing NaN. At
/// rotate_x(89°) with d = 100, the near edge reaches z ≈ 99.98 ≈ d where
/// unclamped w would cross zero and flip the geometry inside out.
#[test]
#[ignore = "requires GPU backend"]
fn golden_perspective_near_plane_clamp() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let quads = [QuadInstance::new()
        .at(100.0, 50.0)
        .size(200.0, 200.0)
        .color(RED)
        .rotation_3d(Rotation3D::rotate_x(89.0))
        .perspective(100.0, [200.0, 150.0])];

    let result = harness
        .render_and_compare("perspective/near_plane_clamp", &quads, wgpu::Color::WHITE)
        .expect("Render failed");
    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// The full ViewTree path: `Style::perspective` on a container cascades a
/// shared camera to its children's quads (fill through the layout walk) —
/// the exact API the Unity-launcher fold builds on. Assembled with flex
/// column layout, no hand-built instances.
#[test]
#[ignore = "requires GPU backend"]
fn golden_perspective_viewtree_fold() {
    use lumina::{Style, View, ViewTree};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let angles = [70.0, 35.0, 0.0, -35.0, -70.0];
    let colors = [
        Color::srgb(0.9, 0.2, 0.2),
        Color::srgb(0.9, 0.6, 0.2),
        Color::srgb(0.2, 0.7, 0.3),
        Color::srgb(0.2, 0.5, 0.9),
        Color::srgb(0.6, 0.3, 0.9),
    ];

    let mut container = View::new().style(
        Style::new()
            .width(400.0)
            .height(300.0)
            .perspective(600.0)
            .center()
            .column()
            .gap(Space::Px(8.0)),
    );
    for (angle, color) in angles.iter().zip(colors) {
        container = container.child(
            View::new().style(
                Style::new()
                    .width(48.0)
                    .height(48.0)
                    .background(color)
                    .corner_radius(Radius::Px(10.0))
                    .rotation_3d(Rotation3D::rotate_x(*angle)),
            ),
        );
    }

    let mut tree = ViewTree::new(container).expect("Failed to create ViewTree");
    tree.compute_layout(400.0, 300.0).expect("Layout failed");
    let quads = tree.generate_quads();

    let result = harness
        .render_quads_and_compare("perspective/viewtree_fold", &quads, wgpu::Color::WHITE)
        .expect("Render failed");
    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// The fold in motion: a spring drives the belt focus from the strip's
/// center to its top across four frames; every icon re-aims through the
/// same camera each frame. Golden per frame — pins that the projection is
/// stable under animation, not just in a static pose.
#[test]
#[ignore = "requires GPU backend"]
fn golden_perspective_fold_roll() {
    use lumina::math::spring_step;

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 300)).expect("Failed to create harness");

    let camera_vp = [100.0, 150.0];
    let colors = [
        Color::srgb(0.9, 0.2, 0.2),
        Color::srgb(0.9, 0.6, 0.2),
        Color::srgb(0.2, 0.7, 0.3),
        Color::srgb(0.2, 0.5, 0.9),
        Color::srgb(0.6, 0.3, 0.9),
    ];

    let (mut focus, mut velocity) = (2.0f32, 0.0f32);
    for frame in 0..4 {
        // Roll the belt: spring the focus toward the first slot.
        (focus, velocity) = spring_step(focus, velocity, 0.0, 170.0, 1.0, 1.0 / 30.0);

        let quads: Vec<QuadInstance> = (0..5)
            .map(|i| {
                let offset = i as f32 - focus;
                let angle = (offset.abs() * 30.0).min(75.0);
                let signed = if offset < 0.0 { angle } else { -angle };
                QuadInstance::new()
                    .at(76.0, 22.0 + i as f32 * 54.0)
                    .size(48.0, 48.0)
                    .color(colors[i])
                    .corner_radius(10.0)
                    .rotation_3d(Rotation3D::rotate_x(signed))
                    .perspective(600.0, camera_vp)
            })
            .collect();

        let pixels = harness
            .render_simple(&quads, wgpu::Color::WHITE)
            .expect("Render failed");
        let result = harness
            .compare_golden(&format!("perspective/fold_roll_{frame}"), &pixels)
            .expect("Golden comparison failed");
        assert!(
            result.matches,
            "Frame {frame}: {:.2}% different",
            result.diff_percentage()
        );
    }
}
