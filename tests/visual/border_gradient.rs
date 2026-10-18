//! Border gradients: the annulus painted from a gradient rather than a flat
//! colour (CSS `border-image`).
//!
//! The gradient spans the border box in local space and is clipped to the
//! annulus by the same conserved coverage partition the flat border uses, so
//! adding one must not disturb the silhouette or let the fill and stroke
//! double-count. A conic gradient clipped to the ring is what reads as a
//! rainbow running around the outline.
//!
//! `border_gradient` leaves the edge colours transparent, which is a trapdoor:
//! `has_visible_border()` is false for such a style, so the behavioural tests
//! here pin that the view still produces a quad and still reaches the GPU.
//!
//! The pixel tests predict every pixel clear of the ring's edges, and check
//! the ring's coverage against a flat border's. Every scene also goes to
//! review (`lumina::testing::capture`).

use crate::common::area::{ESTIMATOR_ERROR, covered};
use crate::common::frame::{Frame, linear_rgb, over, srgb_byte};
use crate::common::gradient::{conic_t, sample};
use lumina::Radius;
use lumina::api::{Color, Shape, Style, View, srgb_u8_to_linear};
use lumina::backend::gradients::{Gradient, GradientDefinition};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::math::sdf::{sd_box_2d, sd_polygon_general, sd_rounded_box};
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};

/// A six-stop hue sweep, closed so the wrap point is seamless.
fn rainbow_conic() -> GradientDefinition {
    Gradient::conic()
        .stop(Color::srgb(1.0, 0.0, 0.0), 0.0)
        .stop(Color::srgb(1.0, 1.0, 0.0), 0.166)
        .stop(Color::srgb(0.0, 1.0, 0.0), 0.333)
        .stop(Color::srgb(0.0, 1.0, 1.0), 0.5)
        .stop(Color::srgb(0.0, 0.0, 1.0), 0.666)
        .stop(Color::srgb(1.0, 0.0, 1.0), 0.833)
        .stop(Color::srgb(1.0, 0.0, 0.0), 1.0)
        .build()
}

fn render_pixels(width: u32, height: u32, root: View) -> Vec<u8> {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(width, height)).expect("create harness");
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(width as f32, height as f32)
        .expect("layout");
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);
    harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
        .expect("render")
}

fn px(buf: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let o = (y * w + x) as usize * 4;
    [buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]
}

// =============================================================================
// Behavioural: the transparent-edge trapdoor
// =============================================================================

/// A border-gradient-only view has a transparent background *and* transparent
/// edge colours, so every "is this view visible?" gate that keys on
/// `has_visible_border()` would cull it. It must still emit a quad.
#[test]
fn border_gradient_only_view_is_not_culled() {
    let root = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .border_gradient(4.0, rainbow_conic()),
            ),
        );

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 200.0).expect("layout");
    let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 0.0);

    let quads: usize = scene.quad_groups.iter().map(|g| g.quads.len()).sum();
    assert_eq!(
        quads, 1,
        "the bordered view must produce a quad even though its edge colours \
         are transparent and its background is empty"
    );
}

/// `border_gradient` must set a width on all four edges, or the shader has no
/// annulus to clip the gradient to and it renders nothing at all.
#[test]
fn border_gradient_sets_a_uniform_border_width() {
    let style = Style::new().border_gradient(3.0, rainbow_conic());

    let (width, color) = style
        .uniform_border()
        .expect("border_gradient must produce a uniform border");
    assert_eq!(width, 3.0);
    assert_eq!(
        color.a, 0.0,
        "edge colour stays transparent so the gradient shows on its own"
    );
    assert!(style.border_gradient.is_some());
}

/// A later `border()` call keeps the gradient, which then composites over the
/// colour — that is the documented way to tint a solid border.
#[test]
fn border_color_and_border_gradient_compose() {
    let style = Style::new()
        .border_gradient(2.0, rainbow_conic())
        .border(2.0, Color::srgb(0.0, 0.0, 0.0));

    assert!(style.border_gradient.is_some());
    assert_eq!(style.uniform_border().map(|(w, _)| w), Some(2.0));
}

// =============================================================================
// Behavioural: pixels
// =============================================================================

/// The annulus must actually take the gradient's colours. A conic rainbow on a
/// square border puts distinct hues on opposite edges, so sampling the left and
/// right strokes proves both that the gradient is sampled and that it varies
/// across the ring rather than painting one flat colour.
#[test]
#[ignore = "requires GPU backend"]
fn border_gradient_paints_varying_hues_around_the_ring() {
    let root = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(
            View::new().style(
                Style::new()
                    .width(160.0)
                    .height(160.0)
                    .margin(20.0)
                    .border_gradient(10.0, rainbow_conic()),
            ),
        );
    let buf = render_pixels(200, 200, root);

    // Mid-height on each vertical stroke, safely inside the 10px band.
    let left = px(&buf, 200, 25, 100);
    let right = px(&buf, 200, 174, 100);

    assert!(
        left[3] > 200,
        "left stroke should be opaque, got alpha {}",
        left[3]
    );
    assert!(
        right[3] > 200,
        "right stroke should be opaque, got alpha {}",
        right[3]
    );

    let delta = (left[0] as i32 - right[0] as i32).abs()
        + (left[1] as i32 - right[1] as i32).abs()
        + (left[2] as i32 - right[2] as i32).abs();
    assert!(
        delta > 60,
        "a conic gradient must differ across the ring; left {left:?} right {right:?}"
    );
}

/// The interior must stay untouched: the gradient is clipped to the annulus,
/// not painted over the whole shape.
#[test]
#[ignore = "requires GPU backend"]
fn border_gradient_does_not_bleed_into_the_fill() {
    let root = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(
            View::new().style(
                Style::new()
                    .width(160.0)
                    .height(160.0)
                    .margin(20.0)
                    .background(Color::srgb(0.1, 0.1, 0.1))
                    .border_gradient(8.0, rainbow_conic()),
            ),
        );
    let buf = render_pixels(200, 200, root);

    let center = px(&buf, 200, 100, 100);
    // `Color::srgb` takes an sRGB-encoded component and the surface re-encodes
    // on write, so 0.1 round-trips to byte 0.1 * 255.
    let expected = (0.1 * 255.0) as i32;
    for (channel, value) in center[..3].iter().enumerate() {
        assert!(
            (*value as i32 - expected).abs() < 4,
            "fill channel {channel} should stay the background colour (~{expected}), \
             got {center:?} — the gradient leaked past the annulus"
        );
    }
}

// =============================================================================
// Pixels: the ring, predicted
// =============================================================================
//
// Each scene below draws one bordered box over black and predicts every pixel
// clear of the ring's two edges from the CPU distance field: outside, the
// clear; in the ring, the background, the border colour and the gradient laid
// over one another in linear light (the gradient evaluated across the whole
// border box, `common::gradient`); inside, the background.

/// How far a pixel centre must sit from an edge for its coverage to be all or
/// nothing. The coverage estimator's 3×3 cells lie within √2/3 px of the
/// centre and each ramps over a sixth of a pixel, so coverage is exact past
/// 0.64 px; the rest is room for the GPU's distance to differ from the CPU's.
const CLEAR_OF_EDGE: f32 = 0.75;

/// One level of rounding when the GPU's float result and the prediction
/// straddle a byte boundary.
const ROUNDING: u8 = 1;

/// A bordered box as the scenes lay it out: `margin` in from the frame's
/// top-left corner.
struct Ring {
    margin: f32,
    width: f32,
    height: f32,
    border: f32,
    outline: Outline,
}

/// The outline a ring follows.
enum Outline {
    Rounded(f32),
    /// Vertices relative to the box's centre, in pixels.
    Polygon(Vec<[f32; 2]>),
}

impl Ring {
    fn rounded(margin: f32, width: f32, height: f32, radius: f32, border: f32) -> Self {
        Self {
            margin,
            width,
            height,
            border,
            outline: Outline::Rounded(radius),
        }
    }

    /// `Shape::hexagon()` scaled to a `side` × `side` box.
    fn hexagon(margin: f32, side: f32, border: f32) -> Self {
        let Shape::Polygon {
            vertices, count, ..
        } = Shape::hexagon()
        else {
            panic!("a hexagon is a polygon");
        };
        let vertices = vertices[..usize::from(count)]
            .iter()
            .map(|&(x, y)| [(x - 0.5) * side, (y - 0.5) * side])
            .collect();
        Self {
            margin,
            width: side,
            height: side,
            border,
            outline: Outline::Polygon(vertices),
        }
    }

    /// Pixel `(x, y)`'s centre relative to the box's centre.
    fn local(&self, x: u32, y: u32) -> [f32; 2] {
        self.relative([x as f32 + 0.5, y as f32 + 0.5])
    }

    /// The frame point `p` relative to the box's centre.
    fn relative(&self, p: [f32; 2]) -> [f32; 2] {
        [
            p[0] - (self.margin + self.width / 2.0),
            p[1] - (self.margin + self.height / 2.0),
        ]
    }

    /// Pixel `(x, y)`'s centre, normalised over the border box.
    fn uv(&self, x: u32, y: u32) -> (f32, f32) {
        let [px, py] = self.local(x, y);
        (px / self.width + 0.5, py / self.height + 0.5)
    }

    /// Signed distance from pixel `(x, y)`'s centre to the box's outer edge,
    /// negative inside; the ring's inner edge lies `border` further in.
    fn distance(&self, x: u32, y: u32) -> f32 {
        self.distance_at([x as f32 + 0.5, y as f32 + 0.5])
    }

    /// Signed distance from the frame point `p` to the box's outer edge.
    fn distance_at(&self, p: [f32; 2]) -> f32 {
        let p = self.relative(p);
        let half = [self.width / 2.0, self.height / 2.0];
        match &self.outline {
            Outline::Rounded(radius) => sd_rounded_box(p, half, [*radius; 4]),
            Outline::Polygon(vertices) => {
                sd_polygon_general(p, vertices, vertices.len()).max(sd_box_2d(p, half))
            }
        }
    }

    /// What pixel `(x, y)` stores, in linear light: `ring` there over black in
    /// the ring, `fill` inside it, black outside; `None` near either edge.
    fn predict(
        &self,
        x: u32,
        y: u32,
        fill: [f32; 3],
        ring: impl Fn(f32, f32) -> [f32; 3],
    ) -> Option<[f32; 3]> {
        let d = self.distance(x, y);
        let inner = d + self.border;
        if d > CLEAR_OF_EDGE {
            Some([0.0; 3])
        } else if d < -CLEAR_OF_EDGE && inner > CLEAR_OF_EDGE {
            let (u, v) = self.uv(x, y);
            Some(ring(u, v))
        } else if inner < -CLEAR_OF_EDGE {
            Some(fill)
        } else {
            None
        }
    }
}

/// The linear-light step of one level at the byte that stores `linear`.
fn level_at(linear: f32) -> f32 {
    let byte = srgb_byte(linear);
    (srgb_u8_to_linear(byte.saturating_add(1)) - srgb_u8_to_linear(byte.saturating_sub(1))) / 2.0
}

/// `gradient` at `t` laid over `below`, in linear light.
fn gradient_over(gradient: &GradientDefinition, below: [f32; 3], t: f32) -> [f32; 3] {
    let [r, g, b, a] = sample(gradient, t);
    over(below, [r, g, b], a)
}

/// Renders `root` over black as a frame and hands it to review as `name`.
fn render_frame(width: u32, height: u32, root: View, name: &str) -> Frame {
    let frame = Frame::new(render_pixels(width, height, root), width, height);
    frame.capture(name);
    frame
}

/// The view tree of one bordered box `margin` in from the top-left of a
/// `frame_w` × `frame_h` frame.
fn bordered(frame_w: f32, frame_h: f32, ring: &Ring, style: Style) -> View {
    View::new()
        .style(Style::new().width(frame_w).height(frame_h))
        .child(
            View::new().style(
                style
                    .width(ring.width)
                    .height(ring.height)
                    .margin(ring.margin),
            ),
        )
}

/// The ring takes a conic rainbow evaluated across the border box, starting
/// red at 3 o'clock, while the background fills the inside untouched.
#[test]
#[ignore = "requires GPU backend"]
fn a_conic_border_gradient_runs_round_the_ring() {
    let ring = Ring::rounded(30.0, 240.0, 140.0, 24.0, 4.0);
    let gradient = rainbow_conic();
    let background = Color::rgb(15, 15, 20);
    let style = Style::new()
        .corner_radius(Radius::Px(24.0))
        .background(background)
        .border_gradient(4.0, gradient.clone());
    let frame = render_frame(
        300,
        200,
        bordered(300.0, 200.0, &ring, style),
        "border_gradient/conic_rainbow",
    );

    let fill = linear_rgb(background);
    frame.assert_stores(ROUNDING, "a conic border gradient", |x, y| {
        ring.predict(x, y, fill, |u, v| {
            gradient_over(&gradient, fill, conic_t(&gradient, u, v))
        })
    });
}

/// A border gradient spans the border box, not the ring's inside: a left to
/// right gradient holds its first stop at the box's left edge and its last at
/// the right, and the top and bottom strokes ramp between them column by
/// column. With no background, the inside stays clear.
#[test]
#[ignore = "requires GPU backend"]
fn a_border_gradient_spans_the_border_box() {
    let ring = Ring::rounded(30.0, 240.0, 140.0, 16.0, 6.0);
    let gradient = Gradient::linear(0.0)
        .stop(Color::rgb(255, 149, 0), 0.0)
        .stop(Color::rgb(0, 128, 255), 1.0)
        .build();
    let style = Style::new()
        .corner_radius(Radius::Px(16.0))
        .border_gradient(6.0, gradient.clone());
    let frame = render_frame(
        300,
        200,
        bordered(300.0, 200.0, &ring, style),
        "border_gradient/linear",
    );

    frame.assert_stores(ROUNDING, "a linear border gradient", |x, y| {
        ring.predict(x, y, [0.0; 3], |u, _| gradient_over(&gradient, [0.0; 3], u))
    });
}

/// The ring and the fill are disjoint parts of one coverage, so where they meet
/// a pixel shows the two mixed by how much of it each covers: a gap or a
/// double-counted overlap would show the black clear through, and a fill drawn
/// in the ring's colour would move the inner edge.
#[test]
#[ignore = "requires GPU backend"]
fn the_ring_and_the_fill_meet_without_a_seam() {
    let ring = Ring::rounded(30.0, 240.0, 140.0, 20.0, 8.0);
    let gradient = rainbow_conic();
    let background = Color::rgb(217, 217, 230);
    let style = Style::new()
        .corner_radius(Radius::Px(20.0))
        .background(background)
        .border_gradient(8.0, gradient.clone());
    let frame = render_frame(
        300,
        200,
        bordered(300.0, 200.0, &ring, style),
        "border_gradient/over_fill",
    );

    let fill = linear_rgb(background);
    let ring_colour = |u: f32, v: f32| gradient_over(&gradient, fill, conic_t(&gradient, u, v));
    frame.assert_stores(ROUNDING, "a conic border gradient over a fill", |x, y| {
        ring.predict(x, y, fill, ring_colour)
    });

    // Along the inner edge the pixel lies wholly inside the shape, so its
    // colour is the ring's and the fill's mixed by the area each covers.
    let mut checked = 0;
    for (x, y) in frame.coordinates() {
        let inner = ring.distance(x, y) + ring.border;
        if inner.abs() > 1.5 {
            continue;
        }
        checked += 1;
        let filled = covered(x, y, |p| ring.distance_at(p) < -ring.border);
        let (u, v) = ring.uv(x, y);
        let stroke = ring_colour(u, v);
        let got = frame.linear(x, y);
        for c in 0..3 {
            let want = fill[c] * filled + stroke[c] * (1.0 - filled);
            let level = level_at(want);
            let allowed = ESTIMATOR_ERROR * (fill[c] - stroke[c]).abs() + level;
            assert!(
                (got[c] - want).abs() <= allowed,
                "where the ring meets the fill, ({x}, {y}) mixes them by area: channel {c} \
                 stores {:.4} where {want:.4} belongs (fill covers {filled:.3} of it)",
                got[c]
            );
        }
    }
    assert!(checked > 1000, "the seam band covers the ring's inner edge");
}

/// A translucent gradient lays over the solid border colour rather than
/// replacing it: clear at the left, where the stroke shows the colour, and 90%
/// white at the right.
#[test]
#[ignore = "requires GPU backend"]
fn a_translucent_border_gradient_lays_over_the_border_colour() {
    let ring = Ring::rounded(30.0, 240.0, 140.0, 16.0, 10.0);
    let gradient = Gradient::linear(0.0)
        .stop(Color::WHITE.with_alpha(0.0), 0.0)
        .stop(Color::WHITE.with_alpha(0.9), 1.0)
        .build();
    let solid = Color::rgb(204, 26, 77);
    let style = Style::new()
        .corner_radius(Radius::Px(16.0))
        .border_gradient(10.0, gradient.clone())
        .border(10.0, solid);
    let frame = render_frame(
        300,
        200,
        bordered(300.0, 200.0, &ring, style),
        "border_gradient/translucent_over_solid",
    );

    let stroke = linear_rgb(solid);
    frame.assert_stores(ROUNDING, "a translucent border gradient", |x, y| {
        ring.predict(x, y, [0.0; 3], |u, _| gradient_over(&gradient, stroke, u))
    });
}

/// A 1 px ring keeps full coverage: on each straight edge the ring's one row or
/// column shows the gradient at full strength, with the clear on both sides.
/// Its corners are `a_white_border_gradient_draws_exactly_a_white_border`'s.
#[test]
#[ignore = "requires GPU backend"]
fn a_hairline_border_gradient_keeps_full_coverage() {
    let ring = Ring::rounded(20.0, 160.0, 80.0, 12.0, 1.0);
    let gradient = rainbow_conic();
    let style = Style::new()
        .corner_radius(Radius::Px(12.0))
        .border_gradient(1.0, gradient.clone());
    let frame = render_frame(
        200,
        120,
        bordered(200.0, 120.0, &ring, style),
        "border_gradient/hairline",
    );

    // The box spans pixels 20..180 across and 20..100 down; its straight
    // edges run between the 12 px corners.
    let edges = |x: u32, y: u32| {
        let along_top = (32..168).contains(&x);
        let along_side = (32..88).contains(&y);
        let row = along_top && [19, 20, 21, 98, 99, 100].contains(&y);
        let column = along_side && [19, 20, 21, 178, 179, 180].contains(&x);
        row || column
    };
    frame.assert_stores(ROUNDING, "a hairline border gradient's edges", |x, y| {
        if !edges(x, y) {
            return None;
        }
        let on_ring = [20, 99].contains(&y) || [20, 179].contains(&x);
        Some(if on_ring {
            let (u, v) = ring.uv(x, y);
            gradient_over(&gradient, [0.0; 3], conic_t(&gradient, u, v))
        } else {
            [0.0; 3]
        })
    });
}

/// The ring follows a polygon's own outline: a hexagon's 6 px band takes the
/// rainbow, inside and outside it stay clear.
#[test]
#[ignore = "requires GPU backend"]
fn a_polygon_takes_a_border_gradient_on_its_own_outline() {
    let ring = Ring::hexagon(20.0, 160.0, 6.0);
    let gradient = rainbow_conic();
    let style = Style::new()
        .shape(Shape::hexagon())
        .border_gradient(6.0, gradient.clone());
    let frame = render_frame(
        200,
        200,
        bordered(200.0, 200.0, &ring, style),
        "border_gradient/polygon",
    );

    frame.assert_stores(ROUNDING, "a hexagon's border gradient", |x, y| {
        ring.predict(x, y, [0.0; 3], |u, v| {
            gradient_over(&gradient, [0.0; 3], conic_t(&gradient, u, v))
        })
    });
}

/// A border gradient covers exactly what a flat border of its width covers: a
/// white-to-white gradient draws the same bytes as a white border, on a
/// rounded box, at a hairline and on a polygon. A gradient band with its own
/// coverage would move the silhouette or the inner edge.
#[test]
#[ignore = "requires GPU backend"]
fn a_white_border_gradient_draws_exactly_a_white_border() {
    let white = Color::WHITE;
    let solid_white = || {
        Gradient::linear(0.0)
            .stop(white, 0.0)
            .stop(white, 1.0)
            .build()
    };
    let cases: [(&str, Style); 3] = [
        ("rounded", Style::new().corner_radius(Radius::Px(24.0))),
        ("hairline", Style::new().corner_radius(Radius::Px(12.0))),
        ("hexagon", Style::new().shape(Shape::hexagon())),
    ];
    for ((name, shape), width) in cases.into_iter().zip([4.0, 1.0, 6.0]) {
        let build = |style: Style| {
            View::new()
                .style(Style::new().width(160.0).height(120.0))
                .child(
                    View::new().style(
                        style
                            .width(120.0)
                            .height(80.0)
                            .margin(20.0)
                            .background(Color::rgb(30, 30, 40)),
                    ),
                )
        };
        let flat = render_pixels(160, 120, build(shape.clone().border(width, white)));
        let graded = render_pixels(160, 120, build(shape.border_gradient(width, solid_white())));
        compare_renders(
            &format!("border_gradient/white_{name}"),
            &flat,
            &graded,
            160,
            120,
            Fuzz::EXACT,
        )
        .unwrap_or_else(|mismatch| panic!("{mismatch}"));
    }
}
