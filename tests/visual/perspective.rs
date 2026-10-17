//! Behavioral tests for perspective-projected 3D rotations.
//!
//! A quad with a 3D rotation and a perspective camera must foreshorten
//! toward the camera's vanishing point (CSS `perspective` + `rotateX`),
//! not just squash orthographically. These tests pin:
//! - the rotation sign convention (positive `rotate_x` tilts the top away),
//! - every pixel of the projected geometry against the closed form,
//! - that a camera on unrotated geometry is a pixel-exact no-op,
//! - that `transform_origin_z` lifts the rotation pivot off the quad plane,
//! - near-plane saturation (no inversion when geometry nears the camera).
//!
//! The renders go to review (`lumina::testing::capture`).

use crate::common::frame::{Frame, linear_rgb};
use lumina::Rotation3D;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::math::sdf::sd_rounded_box;
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};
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

/// Widest strongly-red row extent in the image, in pixels.
fn max_red_width(pixels: &[u8], width: u32, height: u32) -> u32 {
    (0..height)
        .filter_map(|y| red_row_extent(pixels, width, y))
        .map(|(lo, hi)| hi - lo + 1)
        .max()
        .unwrap_or(0)
}

/// How far a projected quad's summed coverage may stray from its area, in px²
/// per px of edge: ten times the coverage estimator's error on the trapezoid
/// of [`perspective_foreshortening_matches_closed_form`] (0.002), and a fifth
/// of the 0.1 px² per px an edge a tenth of a pixel out of place adds.
const COVERAGE_ERROR_PER_EDGE_PX: f32 = 0.02;

/// How far a projected quad's centroid, read from its pixels' coverage, may
/// sit from the projection's, in px: ten times the trapezoid's 0.002.
const CENTROID_ERROR_PX: f32 = 0.02;

const W: u32 = 400;
const H: u32 = 300;

/// The shader's floor on a vertex's projective w (`MIN_PERSPECTIVE_W` in
/// sdf.wgsl): past it geometry saturates at 20x instead of inverting.
const MIN_W: f32 = 0.05;

/// The colours of the five-quad folds, as sRGB bytes so interiors store them
/// exactly.
const FOLD_COLORS: [Color; 5] = [
    Color::rgb(230, 51, 51),
    Color::rgb(230, 153, 51),
    Color::rgb(51, 178, 77),
    Color::rgb(51, 128, 230),
    Color::rgb(153, 77, 230),
];

/// A quad tilted by `rotate_x(angle)` about its centre and drawn through an
/// optional camera `(distance, vanishing point)`, projected as CSS projects
/// it: the quad's point (x, y), relative to its centre, turns to
/// (x, y cos θ, y sin θ) and lands at V + (P − V) / w, w = 1 − z / d.
#[derive(Clone, Copy)]
struct Tilted {
    rect: [f32; 4],
    radius: f32,
    angle: f32,
    camera: Option<(f32, [f32; 2])>,
    color: Color,
}

impl Tilted {
    fn instance(&self) -> QuadInstance {
        let [x, y, width, height] = self.rect;
        let quad = QuadInstance::new()
            .at(x, y)
            .size(width, height)
            .color(self.color)
            .corner_radius(self.radius)
            .rotation_3d(Rotation3D::rotate_x(self.angle));
        match self.camera {
            Some((distance, vanishing)) => quad.perspective(distance, vanishing),
            None => quad,
        }
    }

    fn half_size(&self) -> [f32; 2] {
        [self.rect[2] / 2.0, self.rect[3] / 2.0]
    }

    /// Rows of the homography taking a point of the quad, relative to its
    /// centre, to homogeneous screen coordinates (X w, Y w, w).
    ///
    /// The shader floors w per vertex, not per pixel: a vertex it lifts gains
    /// (MIN_W − w)(V, 1), and the rasterizer interpolates that across the
    /// quad. Under `rotate_x` both vertices of an edge share their w, so the
    /// lift is linear in y, A + B y, and the quad stays one plane.
    fn homography(&self) -> [[f32; 3]; 3] {
        let [x, y, width, height] = self.rect;
        let (cx, cy) = (x + width / 2.0, y + height / 2.0);
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let Some((distance, [vx, vy])) = self.camera else {
            return [[1.0, 0.0, cx], [0.0, cos, cy], [0.0, 0.0, 1.0]];
        };
        // w = 1 − k y, the top edge at y = −height / 2.
        let k = sin / distance;
        let lift = |w: f32| (MIN_W - w).max(0.0);
        let (top, bottom) = (lift(1.0 + k * height / 2.0), lift(1.0 - k * height / 2.0));
        let (a, b) = ((top + bottom) / 2.0, (bottom - top) / height);
        [
            [1.0, vx * (b - k), cx + vx * a],
            [0.0, cos + vy * (b - k), cy + vy * a],
            [0.0, b - k, 1.0 + a],
        ]
    }

    /// Where the quad's corners land on screen, clockwise from the top left.
    fn screen_corners(&self) -> [[f32; 2]; 4] {
        let [hx, hy] = self.half_size();
        let plane = self.homography();
        [[-hx, -hy], [hx, -hy], [hx, hy], [-hx, hy]].map(|[x, y]| {
            let [sx, sy, w] = apply(plane, [x, y, 1.0]);
            [sx / w, sy / w]
        })
    }
}

fn apply(m: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

fn invert(m: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let cofactor = |r: usize, c: usize| {
        let (r0, r1) = ((r + 1) % 3, (r + 2) % 3);
        let (c0, c1) = ((c + 1) % 3, (c + 2) % 3);
        m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0]
    };
    let det = (0..3).map(|c| m[0][c] * cofactor(0, c)).sum::<f32>();
    std::array::from_fn(|r| std::array::from_fn(|c| cofactor(c, r) / det))
}

/// The linear colour every pixel of a `width × height` frame cleared to
/// `background` stores with `quads` drawn over it in order, or `None` where
/// an edge passes within a pixel of the pixel's centre.
///
/// Each pixel is tested at 25 points within a pixel of its centre, unprojected
/// onto each quad. Past 0.64 px from an edge a pixel's coverage is all or
/// nothing (`AA_MARGIN_PX` in sdf.wgsl), so where every point agrees the pixel
/// stores the quad's colour or what lay beneath it exactly.
fn predict(
    quads: &[Tilted],
    background: [f32; 3],
    (width, height): (u32, u32),
) -> Vec<Option<[f32; 3]>> {
    let mut frame = vec![Some(background); (width * height) as usize];
    for quad in quads {
        let unproject = invert(quad.homography());
        let inside = |sx: f32, sy: f32| {
            let [x, y, w] = apply(unproject, [sx, sy, 1.0]);
            w > 0.0 && sd_rounded_box([x / w, y / w], quad.half_size(), [quad.radius; 4]) < 0.0
        };
        let corners = quad.screen_corners();
        let reach = |axis: usize| {
            let along = corners.map(|corner| corner[axis]);
            let low = along.iter().copied().fold(f32::INFINITY, f32::min) - 2.0;
            let high = along.iter().copied().fold(f32::NEG_INFINITY, f32::max) + 2.0;
            low..high
        };
        let (xs, ys) = (reach(0), reach(1));
        for (i, pixel) in frame.iter_mut().enumerate() {
            let x = (i as u32 % width) as f32 + 0.5;
            let y = (i as u32 / width) as f32 + 0.5;
            if !xs.contains(&x) || !ys.contains(&y) {
                continue;
            }
            let covered = (0..25)
                .filter(|n| {
                    inside(
                        x + (n % 5) as f32 * 0.5 - 1.0,
                        y + (n / 5) as f32 * 0.5 - 1.0,
                    )
                })
                .count();
            match covered {
                0 => {}
                25 => *pixel = Some(linear_rgb(quad.color)),
                _ => *pixel = None,
            }
        }
    }
    frame
}

/// `quads` drawn on white through the plain instance path.
fn render(harness: &mut CompositorTestHarness, quads: &[Tilted]) -> Frame {
    let instances: Vec<QuadInstance> = quads.iter().map(Tilted::instance).collect();
    let pixels = harness
        .render_simple(&instances, wgpu::Color::WHITE)
        .expect("Render failed");
    Frame::new(pixels, W, H)
}

/// Checks every pixel of `frame` clear of an edge against [`predict`].
fn assert_projects(frame: &Frame, what: &str, quads: &[Tilted]) {
    let expected = predict(quads, [1.0; 3], (W, H));
    frame.assert_stores(1, what, |x, y| expected[(y * W + x) as usize]);
}

/// The area a red quad covers on a white frame, summed from its pixels, and
/// its centroid: red over white leaves green at 1 − coverage in linear light.
fn red_coverage(frame: &Frame) -> (f32, [f32; 2]) {
    let (mut area, mut moment) = (0.0, [0.0, 0.0]);
    for (x, y) in frame.coordinates() {
        let coverage = 1.0 - frame.linear(x, y)[1];
        area += coverage;
        moment[0] += coverage * (x as f32 + 0.5);
        moment[1] += coverage * (y as f32 + 0.5);
    }
    (area, moment.map(|m| m / area))
}

/// The area and centroid of a sharp-cornered quad's projection: a homography
/// keeps straight edges straight, so the shoelace formulas over its corners.
fn projected_area(quad: &Tilted) -> (f32, [f32; 2]) {
    let corners = quad.screen_corners();
    let (mut twice_area, mut moment) = (0.0, [0.0, 0.0]);
    for i in 0..4 {
        let ([x0, y0], [x1, y1]) = (corners[i], corners[(i + 1) % 4]);
        let cross = x0 * y1 - x1 * y0;
        twice_area += cross;
        moment[0] += (x0 + x1) * cross;
        moment[1] += (y0 + y1) * cross;
    }
    (
        twice_area.abs() / 2.0,
        moment.map(|m| m / (3.0 * twice_area)),
    )
}

/// Checks that the pixels of `frame` cover `quad`'s projection: its area, so
/// an edge misplaced by less than [`predict`]'s margin shows as half a pixel
/// per pixel of edge, and its centroid, so the whole quad does not sit off by
/// a fraction of a pixel.
fn assert_covers_its_projection(frame: &Frame, quad: &Tilted) {
    let (covered, [cx, cy]) = red_coverage(frame);
    let (area, [px, py]) = projected_area(quad);
    let corners = quad.screen_corners();
    let perimeter: f32 = (0..4)
        .map(|i| {
            let ([x0, y0], [x1, y1]) = (corners[i], corners[(i + 1) % 4]);
            (x1 - x0).hypot(y1 - y0)
        })
        .sum();
    assert!(
        (covered - area).abs() <= COVERAGE_ERROR_PER_EDGE_PX * perimeter,
        "the pixels cover {covered:.1} px², the projection {area:.1} px²"
    );
    assert!(
        (cx - px).abs().max((cy - py).abs()) <= CENTROID_ERROR_PX,
        "the pixels centre on ({cx:.3}, {cy:.3}), the projection on ({px:.3}, {py:.3})"
    );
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

/// Without a camera a 3D rotation projects orthographically, the
/// backwards-compatibility contract: rotate_x(60) squashes the quad to rows
/// 100..200 (150 ± 100 cos 60°), every one spanning x 100..300, with no
/// foreshortening.
#[test]
#[ignore = "requires GPU backend"]
fn rotate_x_without_a_camera_projects_orthographically() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");
    let quad = Tilted {
        rect: [100.0, 50.0, 200.0, 200.0],
        radius: 0.0,
        angle: 60.0,
        camera: None,
        color: RED,
    };

    let frame = render(&mut harness, &[quad]);
    frame.capture("perspective/rotate_x_orthographic");
    assert_projects(&frame, "orthographic rotate_x", &[quad]);
    assert_covers_its_projection(&frame, &quad);
}

/// The same rotation through a camera: the top edge recedes toward the
/// vanishing point and narrows, the bottom edge comes toward the viewer and
/// widens — a trapezoid, not a squashed rectangle.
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
///
/// Every pixel clear of an edge is checked against that projection, and the
/// pixels together cover its area.
#[test]
#[ignore = "requires GPU backend"]
fn perspective_foreshortening_matches_closed_form() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");
    let quad = Tilted {
        rect: [100.0, 50.0, 200.0, 200.0],
        radius: 0.0,
        angle: 60.0,
        camera: Some((800.0, [200.0, 150.0])),
        color: RED,
    };

    let frame = render(&mut harness, &[quad]);
    frame.capture("perspective/rotate_x_foreshortened");
    assert_projects(&frame, "foreshortened rotate_x", &[quad]);
    assert_covers_its_projection(&frame, &quad);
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
fn quads_sharing_a_camera_aim_at_one_vanishing_point() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");

    // Strip centered at x = 200; five 48px quads, angles rolling
    // +60 → 0 → −60 like the Unity launcher fold.
    let quads: Vec<Tilted> = [60.0, 30.0, 0.0, -30.0, -60.0]
        .into_iter()
        .zip(FOLD_COLORS)
        .enumerate()
        .map(|(i, (angle, color))| Tilted {
            rect: [176.0, 21.0 + i as f32 * 55.0, 48.0, 48.0],
            radius: 8.0,
            angle,
            camera: Some((600.0, [200.0, 150.0])),
            color,
        })
        .collect();

    let frame = render(&mut harness, &quads);
    frame.capture("perspective/shared_vanishing_point");
    assert_projects(&frame, "a fold through one camera", &quads);
}

/// Geometry approaching the camera plane saturates (w clamped at 0.05,
/// max 20x magnification) instead of inverting or producing NaN. At
/// rotate_x(89°) with d = 100, the near edge reaches z ≈ 99.98 ≈ d where
/// unclamped w would nearly vanish and throw the edge thousands of pixels
/// down. Clamped, it lands at 150 + 100 cos 89° / 0.05 ≈ 184.9, spanning the
/// frame, while the far edge stays at w ≈ 2.
#[test]
#[ignore = "requires GPU backend"]
fn geometry_nearing_the_camera_saturates_instead_of_inverting() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");
    let quad = Tilted {
        rect: [100.0, 50.0, 200.0, 200.0],
        radius: 0.0,
        angle: 89.0,
        camera: Some((100.0, [200.0, 150.0])),
        color: RED,
    };

    let frame = render(&mut harness, &[quad]);
    frame.capture("perspective/near_plane_clamp");
    assert_projects(&frame, "a quad at the camera plane", &[quad]);
}

/// The full ViewTree path: `Style::perspective` on a container cascades a
/// shared camera to its children's quads (fill through the layout walk) —
/// the exact API the Unity-launcher fold builds on. Assembled with flex
/// column layout, no hand-built instances, it draws the bytes the same quads
/// draw built by hand through the container's camera.
#[test]
#[ignore = "requires GPU backend"]
fn a_perspective_container_projects_its_children_through_its_camera() {
    use lumina::{Style, View, ViewTree};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");

    let angles = [70.0, 35.0, 0.0, -35.0, -70.0];
    let mut container = View::new().style(
        Style::new()
            .width(W as f32)
            .height(H as f32)
            .perspective(600.0)
            .center()
            .column()
            .gap(Space::Px(8.0)),
    );
    for (angle, color) in angles.iter().zip(FOLD_COLORS) {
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
    tree.compute_layout(W as f32, H as f32)
        .expect("Layout failed");
    let pixels = harness
        .render_quads(&tree.generate_quads(), wgpu::Color::WHITE)
        .expect("Render failed");
    let from_tree = Frame::new(pixels, W, H);
    from_tree.capture("perspective/viewtree_fold");

    // A centred column of five 48 px quads 8 px apart is 272 px tall, from
    // y = 14; the container's camera looks from its centre.
    let by_hand: Vec<Tilted> = angles
        .into_iter()
        .zip(FOLD_COLORS)
        .enumerate()
        .map(|(i, (angle, color))| Tilted {
            rect: [176.0, 14.0 + i as f32 * 56.0, 48.0, 48.0],
            radius: 10.0,
            angle,
            camera: Some((600.0, [200.0, 150.0])),
            color,
        })
        .collect();
    assert_projects(&from_tree, "the container's fold", &by_hand);
    compare_renders(
        "perspective/viewtree_fold",
        &render(&mut harness, &by_hand).pixels,
        &from_tree.pixels,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("the tree draws the quads it lays out, through its camera");
}
