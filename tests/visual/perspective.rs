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

const RED: Color = Color::RED;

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
/// of [`perspective_projection`] (0.002), and a fifth of the 0.1 px² per px
/// an edge a tenth of a pixel out of place adds.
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

/// Perspective projection scenes (orthographic fallback, foreshortened
/// trapezoid, unrotated identity, lifted `transform_origin_z`, near-plane
/// saturation, and ViewTree perspective cascade) share one 400×300 harness.
#[test]
#[ignore = "requires GPU backend"]
fn perspective_projection() {
    use lumina::{Style, View, ViewTree};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");

    // 1. Without a camera a 3D rotation projects orthographically.
    {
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

    // 2. The same rotation through a camera foreshortens to the closed-form
    // trapezoid.
    {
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

    // 3. A camera on unrotated geometry is a pixel-exact identity.
    {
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

    // 4. `transform_origin_z` lifts the rotation pivot off the quad plane.
    {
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
        let width_a = max_red_width(&a, W, H) as f32;
        let width_b = max_red_width(&b, W, H) as f32;
        assert!(
            (width_a - 224.3).abs() <= 6.0,
            "plane-pivot width: expected ~224.3, got {width_a}"
        );
        assert!(
            (width_b - 232.4).abs() <= 6.0,
            "lifted-pivot width: expected ~232.4, got {width_b}"
        );
    }

    // 5. Geometry approaching the camera plane saturates (w clamped at 0.05)
    // instead of inverting or producing NaN.
    {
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

    // 6. `Style::perspective` on a ViewTree container cascades a shared camera
    // to its children's quads.
    {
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
}

/// Nested `preserve-3d` hierarchy with two overlapping Z-offset planes inside a
/// rotating 3D stage. At `rotate_y(20°)` the `+Z` blue plane is closer to the
/// viewer and paints over the `-Z` red plane; at `rotate_y(160°)` their
/// view-space depths invert and Newell 3D depth sorting brings the red plane in
/// front even though it was declared earlier in DOM order.
#[test]
#[ignore = "requires GPU backend"]
fn preserve_3d_depth_sort_and_rotation_swap() {
    use lumina::{Position, Style, View, ViewTree};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");

    let render_angle = |harness: &mut CompositorTestHarness, angle_deg: f32| -> Frame {
        let stage = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(160.0)
                    .position(Position::Relative)
                    .preserve_3d()
                    .rotation_3d(Rotation3D::rotate_y(angle_deg)),
            )
            // Declared FIRST in DOM, behind at z = -50 in stage space.
            .child(
                View::new().style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(20.0)
                        .top(10.0)
                        .width(160.0)
                        .height(140.0)
                        .translate_z(-50.0)
                        .background(Color::rgb(220, 40, 40)),
                ),
            )
            // Declared SECOND in DOM, in front at z = +50 in stage space.
            .child(
                View::new().style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(20.0)
                        .top(10.0)
                        .width(160.0)
                        .height(140.0)
                        .translate_z(50.0)
                        .background(Color::rgb(40, 80, 230)),
                ),
            );

        let root = View::new()
            .style(
                Style::new()
                    .width(W as f32)
                    .height(H as f32)
                    .perspective(800.0)
                    .center(),
            )
            .child(stage);

        let mut tree = ViewTree::new(root).expect("Failed to create ViewTree");
        tree.compute_layout(W as f32, H as f32)
            .expect("Layout failed");
        let scene = tree.generate_clipped_scene(&lumina::layout::InteractionContext::new(), 1.0);
        let pixels = harness
            .render_clipped_groups(&scene.quad_groups, wgpu::Color::WHITE)
            .expect("Render failed");
        Frame::new(pixels, W, H)
    };

    let front = render_angle(&mut harness, 20.0);
    front.capture("perspective/preserve3d_depth_front");
    let center_front = front.at(W / 2, H / 2);
    assert!(
        center_front[2] > 180 && center_front[0] < 90,
        "at 20° the +Z blue plane must occlude the -Z red plane at center, got {:?}",
        center_front
    );

    let swapped = render_angle(&mut harness, 160.0);
    swapped.capture("perspective/preserve3d_depth_swapped");
    let center_swapped = swapped.at(W / 2, H / 2);
    assert!(
        center_swapped[0] > 180 && center_swapped[2] < 90,
        "at 160° the -Z red plane rotates in front and must occlude blue at center, got {:?}",
        center_swapped
    );
}

/// Raster and scalable (MTSDF) text inside a perspective-tilted card must
/// project through the card's 3D plane transform and foreshorten toward the
/// receding edge rather than floating flat in 2D.
#[test]
#[ignore = "requires GPU backend"]
fn preserve_3d_projected_text_raster_and_sdf() {
    use lumina::{Style, View, ViewTree};

    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(W, H))
        .expect("Failed to create text harness");

    // Uniform capital-H rows let us measure vertical glyph height directly on
    // the closer (left) vs receding (right) half of the rotated card.
    let raster_view = View::new()
        .text("HHHHHHHHHH")
        .font_size(26.0)
        .line_height(34.0)
        .text_color(Color::WHITE);
    let sdf_view = View::new()
        .text("HHHHHHHHHH")
        .font_size(26.0)
        .line_height(34.0)
        .text_scalable()
        .text_color(Color::WHITE);

    let card = View::new()
        .style(
            Style::new()
                .width(260.0)
                .height(170.0)
                .background(Color::rgb(20, 28, 48))
                .corner_radius(Radius::Px(14.0))
                .rotation_3d(Rotation3D::rotate_y(44.0))
                .column()
                .center()
                .gap(Space::Px(18.0))
                .padding(Space::Px(16.0)),
        )
        .child(raster_view)
        .child(sdf_view);

    let root = View::new()
        .style(
            Style::new()
                .width(W as f32)
                .height(H as f32)
                .perspective(550.0)
                .center(),
        )
        .child(card);

    let mut tree = ViewTree::new(root).expect("Failed to create ViewTree");
    {
        let text_renderer = harness
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        tree.compute_layout_with_text(W as f32, H as f32, text_renderer)
            .expect("Layout with text failed");
    }
    let scene = tree.generate_clipped_scene(&lumina::layout::InteractionContext::new(), 1.0);
    harness.compositor_mut().queue_positioned_text(scene.text);

    let pixels = harness
        .render_clipped_groups(
            &scene.quad_groups,
            wgpu::Color {
                r: 0.01,
                g: 0.015,
                b: 0.03,
                a: 1.0,
            },
        )
        .expect("Render failed");
    let frame = Frame::new(pixels, W, H);
    frame.capture("perspective/preserve3d_projected_text");

    // Measure vertical span of bright white text pixels in the left (closer,
    // x < 185) vs right (receding, x > 215) bands across BOTH the upper (raster)
    // and lower (SDF) rows. Under rotate_y(+44°) with perspective(550), the
    // closer left glyphs must project strictly taller than the receding right glyphs.
    let measure_band = |x_range: std::ops::Range<u32>,
                        y_range: std::ops::Range<u32>|
     -> Option<(u32, u32, usize)> {
        let mut min_y = u32::MAX;
        let mut max_y = 0u32;
        let mut count = 0usize;
        for y in y_range {
            for x in x_range.clone() {
                let px = frame.at(x, y);
                if px[0] > 180 && px[1] > 180 && px[2] > 180 {
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                    count += 1;
                }
            }
        }
        (count > 0).then_some((min_y, max_y, count))
    };

    // Full card band (both rows combined).
    let (left_min, left_max, left_count) =
        measure_band(80..185, 0..H).expect("expected bright projected text pixels on left half");
    let (right_min, right_max, right_count) =
        measure_band(215..320, 0..H).expect("expected bright projected text pixels on right half");
    let left_span = left_max - left_min;
    let right_span = right_max - right_min;

    assert!(
        left_count > 40 && right_count > 30,
        "expected projected text pixels on both halves, got left={left_count}, right={right_count}"
    );
    assert!(
        left_span > right_span + 6,
        "projected text must foreshorten across the tilted card: left_span={left_span}px ({left_min}..={left_max}), right_span={right_span}px ({right_min}..={right_max})"
    );

    // Individual row check: top half (raster) and bottom half (SDF) each must
    // independently show bright text on both left & right sides and foreshorten.
    for (label, y_range) in [("raster row", 0..(H / 2)), ("SDF row", (H / 2)..H)] {
        let (lmin, lmax, lcnt) = measure_band(80..185, y_range.clone())
            .unwrap_or_else(|| panic!("expected bright {label} pixels on left half"));
        let (rmin, rmax, rcnt) = measure_band(215..320, y_range)
            .unwrap_or_else(|| panic!("expected bright {label} pixels on right half"));
        let lspan = lmax - lmin;
        let rspan = rmax - rmin;
        assert!(
            lcnt > 15 && rcnt > 10 && lspan > rspan + 2,
            "{label} must foreshorten: left={lspan}px ({lcnt}px), right={rspan}px ({rcnt}px)"
        );
    }
}

/// Frosted glass backdrop blur tilted in 3D must blur the background inside
/// its perspective-foreshortened trapezoid while leaving pixels inside the
/// un-tilted card rect / screen-space AABB but outside the trapezoid crisp and
/// unblurred (proving inverse-homography SDF masking in `material.wgsl`).
#[test]
#[ignore = "requires GPU backend"]
fn preserve_3d_projected_backdrop_blur() {
    use lumina::{Position, Style, View, ViewTree};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");

    let root = View::new()
        .style(
            Style::new()
                .width(W as f32)
                .height(H as f32)
                .position(Position::Relative),
        )
        // Vivid red left half behind the glass.
        .child(
            View::new().style(
                Style::new()
                    .position(Position::Absolute)
                    .left(0.0)
                    .top(0.0)
                    .width((W / 2) as f32)
                    .height(H as f32)
                    .background(Color::rgb(240, 30, 30)),
            ),
        )
        // Vivid blue right half behind the glass.
        .child(
            View::new().style(
                Style::new()
                    .position(Position::Absolute)
                    .left((W / 2) as f32)
                    .top(0.0)
                    .width((W / 2) as f32)
                    .height(H as f32)
                    .background(Color::rgb(30, 60, 240)),
            ),
        )
        // Tilted frosted-glass card centered over the red/blue seam.
        .child(
            View::new()
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(0.0)
                        .top(0.0)
                        .width(W as f32)
                        .height(H as f32)
                        .perspective(550.0)
                        .center(),
                )
                .child(
                    View::new().style(
                        Style::new()
                            .width(220.0)
                            .height(200.0)
                            .corner_radius(Radius::Px(16.0))
                            .rotation_3d(Rotation3D::rotate_y(42.0))
                            .backdrop(14.0)
                            .background(Color::rgba(255, 255, 255, 36))
                            .border(1.5, Color::rgba(255, 255, 255, 72)),
                    ),
                ),
        );

    let mut tree = ViewTree::new(root).expect("Failed to create ViewTree");
    tree.compute_layout(W as f32, H as f32)
        .expect("Layout failed");
    let scene = tree.generate_clipped_scene(&lumina::layout::InteractionContext::new(), 1.0);
    let pixels = harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
        .expect("Render failed");
    let frame = Frame::new(pixels, W, H);
    frame.capture("perspective/preserve3d_projected_backdrop");

    // 1. Center seam inside the frosted card must show blurred mixing of red + blue.
    let center = frame.at(W / 2, H / 2);
    assert!(
        center[0] > 40 && center[2] > 40,
        "center seam inside tilted glass must blur red and blue together, got {:?}",
        center
    );

    // 2. At rotate_y(42°) with perspective(550), the card's left edge expands
    //    above y = 50 (to y ≈ 35) so the projected capture AABB reaches y ≈ 35,
    //    while the receding right edge shrinks downward to y ≈ 62 at x ≈ 272.
    //    Pixel (260, 48) is inside BOTH the screen-space AABB and the un-tilted
    //    card rect [90..310, 50..250], yet strictly OUTSIDE the tilted trapezoid
    //    silhouette — it must remain pure unblurred blue!
    let outside_trapezoid = frame.at(260, 48);
    assert!(
        outside_trapezoid[2] > 210 && outside_trapezoid[0] < 45 && outside_trapezoid[1] < 75,
        "pixel (260, 48) outside the foreshortened trapezoid must stay crisp unblurred blue, got {:?}",
        outside_trapezoid
    );

    // 3. Pixel (295, 150) is inside the un-tilted 2D rect [90..310] but past
    //    the foreshortened right edge (~272) — must also stay crisp unblurred blue.
    let past_right_edge = frame.at(295, 150);
    assert!(
        past_right_edge[2] > 210 && past_right_edge[0] < 45 && past_right_edge[1] < 75,
        "pixel (295, 150) past the foreshortened right edge must stay crisp blue, got {:?}",
        past_right_edge
    );
}

/// `BackfaceVisibility::Hidden` culls a quad rotated 180° away from the viewer,
/// while `BackfaceVisibility::Visible` renders its back face normally.
#[test]
#[ignore = "requires GPU backend"]
fn preserve_3d_backface_visibility() {
    use lumina::{BackfaceVisibility, Style, View, ViewTree};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");

    let root = View::new()
        .style(
            Style::new()
                .width(W as f32)
                .height(H as f32)
                .perspective(800.0)
                .row()
                .center()
                .gap(Space::Px(40.0)),
        )
        // Left card: rotated 180°, backface hidden -> culled (white background shows).
        .child(
            View::new().style(
                Style::new()
                    .width(120.0)
                    .height(160.0)
                    .background(Color::rgb(220, 40, 40))
                    .rotation_3d(Rotation3D::rotate_y(180.0))
                    .backface_hidden(),
            ),
        )
        // Right card: rotated 180°, backface visible -> blue renders.
        .child(
            View::new().style(
                Style::new()
                    .width(120.0)
                    .height(160.0)
                    .background(Color::rgb(40, 80, 230))
                    .rotation_3d(Rotation3D::rotate_y(180.0))
                    .backface_visibility(BackfaceVisibility::Visible),
            ),
        );

    let mut tree = ViewTree::new(root).expect("Failed to create ViewTree");
    tree.compute_layout(W as f32, H as f32)
        .expect("Layout failed");
    let scene = tree.generate_clipped_scene(&lumina::layout::InteractionContext::new(), 1.0);
    let pixels = harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::WHITE)
        .expect("Render failed");
    let frame = Frame::new(pixels, W, H);
    frame.capture("perspective/preserve3d_backface_visibility");

    // Left card occupies x: [60..180], center (120, 150).
    let left = frame.at(120, 150);
    assert!(
        left[0] >= 250 && left[1] >= 250 && left[2] >= 250,
        "backface-hidden card rotated 180° must be culled to white, got {:?}",
        left
    );

    // Right card occupies x: [220..340], center (280, 150).
    let right = frame.at(280, 150);
    assert!(
        right[2] > 180 && right[0] < 90,
        "backface-visible card rotated 180° must still render blue, got {:?}",
        right
    );
}
