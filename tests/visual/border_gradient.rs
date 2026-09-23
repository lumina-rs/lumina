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

use lumina::Radius;
use lumina::api::{Color, Style, View};
use lumina::backend::gradients::{Gradient, GradientDefinition};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;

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

/// A gradient border must not shift the silhouette. The conserved partition
/// gives the annulus `shape_alpha - fill_cov`; sampling the gradient for that
/// band instead of a constant must leave the outer edge exactly where a flat
/// border of the same width puts it.
#[test]
#[ignore = "requires GPU backend"]
fn border_gradient_matches_flat_border_silhouette() {
    let build = |style: Style| {
        View::new()
            .style(Style::new().width(120.0).height(120.0))
            .child(View::new().style(style.width(80.0).height(80.0).margin(20.0)))
    };

    let flat = render_pixels(
        120,
        120,
        build(Style::new().border(6.0, Color::srgb(1.0, 1.0, 1.0))),
    );
    let grad = render_pixels(
        120,
        120,
        build(Style::new().border_gradient(6.0, rainbow_conic())),
    );

    for y in 0..120 {
        for x in 0..120 {
            let a = px(&flat, 120, x, y)[3];
            let b = px(&grad, 120, x, y)[3];
            assert!(
                (a as i32 - b as i32).abs() <= 2,
                "silhouette differs at ({x},{y}): flat alpha {a}, gradient alpha {b}"
            );
        }
    }
}

// =============================================================================
// Goldens
// =============================================================================

/// The headline case: a conic rainbow border on a rounded rect.
#[test]
#[ignore = "requires GPU backend"]
fn golden_conic_rainbow_border() {
    let root = View::new()
        .style(Style::new().width(300.0).height(200.0))
        .child(
            View::new().style(
                Style::new()
                    .width(240.0)
                    .height(140.0)
                    .margin(30.0)
                    .corner_radius(Radius::Px(24.0))
                    .background(Color::srgb(0.06, 0.06, 0.08))
                    .border_gradient(4.0, rainbow_conic()),
            ),
        );
    compare(300, 200, root, "border_gradient/conic_rainbow");
}

/// A linear two-stop gradient border — the gradient runs across the box, so
/// opposite edges differ in the linear direction only.
#[test]
#[ignore = "requires GPU backend"]
fn golden_linear_border() {
    let gradient = Gradient::linear(45.0)
        .stop(Color::srgb(1.0, 0.3, 0.0), 0.0)
        .stop(Color::srgb(0.0, 0.5, 1.0), 1.0)
        .build();
    let root = View::new()
        .style(Style::new().width(300.0).height(200.0))
        .child(
            View::new().style(
                Style::new()
                    .width(240.0)
                    .height(140.0)
                    .margin(30.0)
                    .corner_radius(Radius::Px(16.0))
                    .border_gradient(6.0, gradient),
            ),
        );
    compare(300, 200, root, "border_gradient/linear");
}

/// Gradient border over a filled background: the annulus and the fill are
/// disjoint partitions of the same coverage, so their seam must be invisible.
#[test]
#[ignore = "requires GPU backend"]
fn golden_border_over_fill() {
    let root = View::new()
        .style(Style::new().width(300.0).height(200.0))
        .child(
            View::new().style(
                Style::new()
                    .width(240.0)
                    .height(140.0)
                    .margin(30.0)
                    .corner_radius(Radius::Px(20.0))
                    .background(Color::srgb(0.85, 0.85, 0.9))
                    .border_gradient(8.0, rainbow_conic()),
            ),
        );
    compare(300, 200, root, "border_gradient/over_fill");
}

/// A translucent gradient over a solid border colour — pins the compositing
/// rule (gradient *over* colour, not replacing it).
#[test]
#[ignore = "requires GPU backend"]
fn golden_translucent_over_solid_border() {
    let gradient = Gradient::linear(0.0)
        .stop(Color::srgb(1.0, 1.0, 1.0).with_alpha(0.0), 0.0)
        .stop(Color::srgb(1.0, 1.0, 1.0).with_alpha(0.9), 1.0)
        .build();
    let root = View::new()
        .style(Style::new().width(300.0).height(200.0))
        .child(
            View::new().style(
                Style::new()
                    .width(240.0)
                    .height(140.0)
                    .margin(30.0)
                    .corner_radius(Radius::Px(16.0))
                    .border_gradient(10.0, gradient)
                    .border(10.0, Color::srgb(0.8, 0.1, 0.3)),
            ),
        );
    compare(300, 200, root, "border_gradient/translucent_over_solid");
}

/// A 1px border at 1x — the thinnest annulus the device-pixel snapping leaves
/// intact, and the case where a coverage regression shows first.
#[test]
#[ignore = "requires GPU backend"]
fn golden_hairline_border() {
    let root = View::new()
        .style(Style::new().width(200.0).height(120.0))
        .child(
            View::new().style(
                Style::new()
                    .width(160.0)
                    .height(80.0)
                    .margin(20.0)
                    .corner_radius(Radius::Px(12.0))
                    .border_gradient(1.0, rainbow_conic()),
            ),
        );
    compare(200, 120, root, "border_gradient/hairline");
}

/// A non-rounded-rect silhouette: the annulus comes from the polygon SDF, so
/// this covers the shape path the rounded-rect goldens cannot.
#[test]
#[ignore = "requires GPU backend"]
fn golden_polygon_border() {
    use lumina::api::Shape;
    let root = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(
            View::new().style(
                Style::new()
                    .width(160.0)
                    .height(160.0)
                    .margin(20.0)
                    .shape(Shape::hexagon())
                    .border_gradient(6.0, rainbow_conic()),
            ),
        );
    compare(200, 200, root, "border_gradient/polygon");
}

fn compare(width: u32, height: u32, root: View, name: &str) {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(width, height)).expect("create harness");
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(width as f32, height as f32)
        .expect("layout");
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);
    let result = harness
        .render_clipped_groups_and_compare(name, &scene.quad_groups, wgpu::Color::BLACK)
        .expect("render");
    assert!(
        result.matches,
        "Visual regression in {name}: {:.2}% different",
        result.diff_percentage()
    );
}
