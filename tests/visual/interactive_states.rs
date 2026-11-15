//! Focus rings and outlines.
//!
//! The focus ring is the one interactive state Lumina draws itself: hover,
//! pressed, selected and disabled only apply the app's own style overrides.
//! The outline that draws it is a band on the element's own SDF, so these
//! tests pin the band's geometry on rotated, non-rect and glass shapes.

use lumina::api::{AlignItems, Color, InteractionState, Style, StyleOverride, Transition, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::{CompositorTestHarness, Fuzz, capture, compare_renders};
use lumina::{Key, KeyEvent, Modifiers, Radius};

const FOCUS_W: u32 = 200;
const FOCUS_H: u32 = 100;
const BUTTON: Color = Color::rgb(51, 102, 204);
const FOCUS_RING_RGB: [u8; 3] = [102, 179, 255];
const FOCUS_RING: Color = Color::rgb(FOCUS_RING_RGB[0], FOCUS_RING_RGB[1], FOCUS_RING_RGB[2]);

/// A 120×40 button centred in a 200×100 frame, ringed 3 px in its focus
/// colour while focused. With `ring_in_base_style` the button carries the
/// same ring in its own style, which draws the focused look with no focus
/// involved.
fn focus_scene(ring_in_base_style: bool) -> ViewTree {
    let style = Style::new()
        .width(120.0)
        .height(40.0)
        .background(BUTTON)
        .corner_radius(Radius::Px(8.0));
    let style = if ring_in_base_style {
        style.outline(3.0, FOCUS_RING)
    } else {
        style
    };
    let button = View::new()
        .key("button")
        .style(style)
        .focused_style(StyleOverride::new().outline(3.0, FOCUS_RING))
        .transition(Transition::INSTANT);
    let mut tree = ViewTree::new(
        View::new()
            .style(
                Style::new()
                    .width(FOCUS_W as f32)
                    .height(FOCUS_H as f32)
                    .background(Color::srgb(0.1, 0.1, 0.15))
                    .center(),
            )
            .child(button),
    )
    .expect("tree");
    tree.compute_layout(FOCUS_W as f32, FOCUS_H as f32)
        .expect("layout");
    tree
}

/// Renders `tree` with the button focused, its ring visible or not, or
/// unfocused (`None`), through the interaction state the frame loop keeps.
fn render_focus(
    harness: &mut CompositorTestHarness,
    tree: &ViewTree,
    focus_visible: Option<bool>,
) -> Vec<u8> {
    let mut ctx = InteractionContext::new();
    ctx.init_animations_from_tree(tree, Transition::INSTANT);
    if let Some(visible) = focus_visible {
        ctx.set_focused(Some("button"));
        ctx.set_focus_visible(visible);
    }
    ctx.update_animations(1.0 / 60.0);
    harness
        .render_quads(&tree.generate_animated_quads(&ctx), CLEAR)
        .expect("render")
}

/// Whether the pixel just outside the button's left edge, inside where a
/// 3 px ring sits, shows the ring colour.
fn ring_drawn(pixels: &[u8]) -> bool {
    // The button spans x 40..160; the ring the 3 px outside it.
    let pixel = rgb_at(pixels, FOCUS_W, 38, FOCUS_H / 2);
    pixel
        .iter()
        .zip(FOCUS_RING_RGB)
        .all(|(channel, ring)| channel.abs_diff(ring) <= 2)
}

/// Keyboard focus draws the focused style's ring, and nothing else: the
/// frame equals the unfocused button carrying the same ring in its own style.
#[test]
#[ignore = "requires GPU backend"]
fn visible_focus_draws_the_focused_ring() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(FOCUS_W, FOCUS_H)).expect("harness");
    let focused = render_focus(&mut harness, &focus_scene(false), Some(true));
    let reference = render_focus(&mut harness, &focus_scene(true), None);
    assert!(ring_drawn(&reference), "the reference draws a ring");
    compare_renders(
        "interactive/focus_ring_visible",
        &reference,
        &focused,
        FOCUS_W,
        FOCUS_H,
        Fuzz::EXACT,
    )
    .expect("focused = ring in the base style");
    capture("interactive/focus_ring_visible", &focused, FOCUS_W, FOCUS_H).expect("capture");
}

/// Pointer focus leaves the ring hidden: the frame equals the unfocused
/// button, while the same focus made visible does draw the ring.
#[test]
#[ignore = "requires GPU backend"]
fn hidden_focus_draws_no_ring() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(FOCUS_W, FOCUS_H)).expect("harness");
    let tree = focus_scene(false);
    let focused = render_focus(&mut harness, &tree, Some(false));
    let unfocused = render_focus(&mut harness, &tree, None);
    compare_renders(
        "interactive/focus_ring_hidden",
        &unfocused,
        &focused,
        FOCUS_W,
        FOCUS_H,
        Fuzz::EXACT,
    )
    .expect("pointer focus = unfocused");
    assert!(
        ring_drawn(&render_focus(&mut harness, &tree, Some(true))),
        "the focus this test hides is focus that draws a ring when visible"
    );
}

// ============================================================================
// Focus on an interaction group
// ============================================================================

/// A 140×40 row centred in the frame that takes Tab, holding a 24×24 box and
/// a label bar: the shape of a checkbox. The box follows the row's focus and
/// is ringed 3 px while the row has keyboard focus. With `ring_in_base_style`
/// the box carries the same ring in its own style, which draws the focused
/// look with no focus involved.
fn group_focus_scene(ring_in_base_style: bool) -> ViewTree {
    let box_style = Style::new()
        .width(24.0)
        .height(24.0)
        .background(BUTTON)
        .corner_radius(Radius::Px(6.0));
    let box_style = if ring_in_base_style {
        box_style.outline(3.0, FOCUS_RING)
    } else {
        box_style
    };
    let part = View::new()
        .style(box_style)
        .focused_style(StyleOverride::new().outline(3.0, FOCUS_RING))
        .follow_group(InteractionState::Focused)
        .transition(Transition::INSTANT);
    let label = View::new().style(
        Style::new()
            .width(80.0)
            .height(12.0)
            .margin_left(12.0)
            .background(Color::rgb(200, 200, 210)),
    );
    let row = View::new()
        .style(
            Style::new()
                .row()
                .align(AlignItems::Center)
                .width(140.0)
                .height(40.0),
        )
        .interaction_group()
        .focusable(true)
        .child(part)
        .child(label);
    let mut tree = ViewTree::new(
        View::new()
            .style(
                Style::new()
                    .width(FOCUS_W as f32)
                    .height(FOCUS_H as f32)
                    .background(Color::srgb(0.1, 0.1, 0.15))
                    .center(),
            )
            .child(row),
    )
    .expect("tree");
    tree.compute_layout(FOCUS_W as f32, FOCUS_H as f32)
        .expect("layout");
    tree
}

/// Renders `tree` at rest, after pressing Tab in it when `tab` is set.
fn render_group_focus(
    harness: &mut CompositorTestHarness,
    tree: &mut ViewTree,
    tab: bool,
) -> Vec<u8> {
    let mut ctx = InteractionContext::new();
    ctx.init_animations_from_tree(tree, Transition::INSTANT);
    if tab {
        tree.handle_key_event(&mut ctx, KeyEvent::down(Key::Tab, Modifiers::default()));
        assert!(ctx.is_focus_visible(), "Tab landed on the row");
    }
    ctx.update_animations(1.0 / 60.0);
    harness
        .render_quads(&tree.generate_animated_quads(&ctx), CLEAR)
        .expect("render")
}

/// Tab onto a row rings the box inside it that follows the row's focus, and
/// rings nothing else: the frame equals the unfocused row whose box carries
/// the ring in its own style.
#[test]
#[ignore = "requires GPU backend"]
fn keyboard_focus_on_a_group_rings_the_part_that_follows_it() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(FOCUS_W, FOCUS_H)).expect("harness");
    let focused = render_group_focus(&mut harness, &mut group_focus_scene(false), true);
    let reference = render_group_focus(&mut harness, &mut group_focus_scene(true), false);

    // The row spans x 30..170 and the box x 30..54, so the ring's left side
    // is x 27..30: outside the row the box sits flush in.
    let ring_px = rgb_at(&reference, FOCUS_W, 28, FOCUS_H / 2);
    assert!(
        ring_px
            .iter()
            .zip(FOCUS_RING_RGB)
            .all(|(channel, ring)| channel.abs_diff(ring) <= 2),
        "the reference rings the box: {ring_px:?}"
    );
    compare_renders(
        "interactive/group_focus_ring",
        &reference,
        &focused,
        FOCUS_W,
        FOCUS_H,
        Fuzz::EXACT,
    )
    .expect("Tab on the row = ring in the box's base style");

    let unfocused = render_group_focus(&mut harness, &mut group_focus_scene(false), false);
    assert_ne!(unfocused, focused, "the ring is drawn only by focus");
    capture("interactive/group_focus_ring", &focused, FOCUS_W, FOCUS_H).expect("capture");
}

// ============================================================================
// Outline band on the element's own SDF
// ============================================================================
//
// The outline is a clone of the element's quad marked outline-only; the
// shader paints the shape grown by `offset + width` minus the shape grown by
// `offset`. These scenes pin the properties the old grown-quad outline
// dropped: rotation, non-rect shapes, corner smoothing, and a glass material.

use lumina::api::{Quad, Shape};
use lumina::compositor::BackdropConfig;
use lumina::{Material, OUTLINE_Z_LIFT};

const RING: Color = Color::RED;
const FACE: Color = Color::WHITE;
const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.1,
    g: 0.1,
    b: 0.15,
    a: 1.0,
};

/// Reads the RGB bytes of the pixel at `(x, y)` from a row-major RGBA8 buffer.
fn rgb_at(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * width + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2]]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Paint {
    Face,
    Ring,
    Ground,
}

/// Classifies a pixel of a scene painted with a white face, a red ring and a
/// dark ground. Anti-aliased edge pixels are mixtures and classify as the
/// side that dominates, so run lengths below are within a pixel of exact.
fn classify(rgb: [u8; 3]) -> Paint {
    let [r, g, _] = rgb;
    if r > 128 && g > 128 {
        Paint::Face
    } else if r > 128 {
        Paint::Ring
    } else {
        Paint::Ground
    }
}

/// Walks a ray from `(cx, cy)` in direction `angle` and returns the lengths
/// along it, in px, of (face, gap, ring): what the ray crosses on its way out
/// of an outlined shape. Lengths are Euclidean, so a diagonal ray reports the
/// same widths as an axis-aligned one, to within the half pixel that
/// classifying anti-aliased edge pixels moves each transition.
fn runs_along_ray(pixels: &[u8], width: u32, cx: f32, cy: f32, angle: f32) -> (f32, f32, f32) {
    let (dx, dy) = (angle.cos(), angle.sin());
    let mut face_end = 0.0;
    let mut ring_start = None;
    let mut ring_end = 0.0;
    let mut t = 0.0;
    while t < 120.0 {
        let px = (cx + dx * t).floor() as u32;
        let py = (cy + dy * t).floor() as u32;
        match classify(rgb_at(pixels, width, px, py)) {
            Paint::Face => face_end = t,
            Paint::Ground if ring_start.is_none() => {}
            Paint::Ground => break,
            Paint::Ring => {
                ring_start.get_or_insert(t);
                ring_end = t;
            }
        }
        t += 0.125;
    }
    let ring_start = ring_start.unwrap_or(ring_end);
    (face_end, ring_start - face_end, ring_end - ring_start)
}

/// `value` is within a pixel of `expected`.
fn within_px(value: f32, expected: f32) -> bool {
    (value - expected).abs() <= 1.0
}

fn outlined(quad: Quad) -> Vec<Quad> {
    let outline = quad.outline_clone().expect("visible outline");
    vec![quad, outline]
}

/// A 3 px ring at a 2 px offset around a rotated ellipse: the band is the
/// ellipse's exact offset curve, so its width is the same along both
/// semi-axes and the gap is the offset on both.
#[test]
#[ignore = "requires GPU backend"]
fn outline_rotated_ellipse_band_is_uniform() {
    const W: u32 = 200;
    const H: u32 = 200;
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");

    let rotation = 30.0_f32.to_radians();
    let quads = outlined(Quad {
        position: [40.0, 60.0, 0.0],
        size: [120.0, 80.0],
        style: Style::new()
            .background(FACE)
            .shape(Shape::Ellipse)
            .rotate(rotation)
            .outline(3.0, RING)
            .outline_offset(2.0),
        ..Quad::new()
    });

    let pixels = harness.render_quads(&quads, CLEAR).expect("Render failed");

    let (cx, cy) = (100.0, 100.0);
    let major = runs_along_ray(&pixels, W, cx, cy, rotation);
    let minor = runs_along_ray(&pixels, W, cx, cy, rotation + std::f32::consts::FRAC_PI_2);
    assert!(
        within_px(major.0, 60.0) && within_px(minor.0, 40.0),
        "face semi-axes should be 60 and 40: {major:?} {minor:?}"
    );
    for (name, (_, gap, ring)) in [("major", major), ("minor", minor)] {
        assert!(
            within_px(gap, 2.0),
            "{name}: gap should be the 2 px offset, got {gap}"
        );
        assert!(
            within_px(ring, 3.0),
            "{name}: band should be 3 px wide, got {ring}"
        );
    }

    capture("interactive/outline_rotated_ellipse", &pixels, W, H).expect("capture");
}

/// A squircle's corner bulges out past a circular one, so the ring must bulge
/// with it: the gap along the diagonal is the offset, as on the flat sides.
#[test]
#[ignore = "requires GPU backend"]
fn outline_squircle_band_follows_the_face() {
    const W: u32 = 200;
    const H: u32 = 200;
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");

    let quads = outlined(Quad {
        position: [40.0, 40.0, 0.0],
        size: [120.0, 120.0],
        style: Style::new()
            .background(FACE)
            .corner_radius(Radius::Px(48.0))
            .with_material(Material::new().corner_smoothing(1.0))
            .outline(3.0, RING)
            .outline_offset(3.0),
        ..Quad::new()
    });

    let pixels = harness.render_quads(&quads, CLEAR).expect("Render failed");

    let (cx, cy) = (100.0, 100.0);
    let side = runs_along_ray(&pixels, W, cx, cy, 0.0);
    let diagonal = runs_along_ray(&pixels, W, cx, cy, std::f32::consts::FRAC_PI_4);
    assert!(
        within_px(side.0, 60.0),
        "face half-width should be 60: {side:?}"
    );
    for (name, (_, gap, ring)) in [("side", side), ("diagonal", diagonal)] {
        assert!(
            within_px(gap, 3.0),
            "{name}: gap should be the 3 px offset, got {gap}"
        );
        assert!(
            within_px(ring, 3.0),
            "{name}: band should be 3 px wide, got {ring}"
        );
    }
    // Smoothing pushes the corner out past the circular arc (12·√2 + 48 ≈ 65
    // along the diagonal); a ring built for the circular arc would sit off
    // the face here, and the gap above would show it.
    assert!(
        diagonal.0 > 66.0,
        "a squircle's diagonal extent exceeds a circle's: {diagonal:?}"
    );

    capture("interactive/outline_squircle", &pixels, W, H).expect("capture");
}

/// A glass lens keeps its own thin border while outlined: the ring is a
/// separate band outside the lens, so every lens pixel renders as it did
/// unselected and only the band differs.
#[test]
#[ignore = "requires GPU backend"]
fn outline_over_glass_keeps_the_lens_border() {
    const W: u32 = 200;
    const H: u32 = 200;
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");

    // Stripes under the lens so the blur has something to show.
    let mut scene: Vec<Quad> = (0..10)
        .map(|i| Quad {
            position: [i as f32 * 20.0, 0.0, 0.0],
            size: [20.0, 200.0],
            style: Style::new().background(if i % 2 == 0 {
                Color::srgb(0.2, 0.6, 0.9)
            } else {
                Color::srgb(0.9, 0.7, 0.2)
            }),
            ..Quad::new()
        })
        .collect();
    let lens = Quad {
        position: [50.0, 60.0, 1.0],
        size: [100.0, 80.0],
        style: Style::new()
            .corner_radius(Radius::Px(24.0))
            .rotate(20.0_f32.to_radians())
            .with_material(
                Material::new()
                    .backdrop_blur(BackdropConfig::default().blur_radius(8.0))
                    .border(2.0, FACE),
            )
            .outline(3.0, RING)
            .outline_offset(2.0),
        ..Quad::new()
    };
    let outline = lens.outline_clone().expect("visible outline");
    scene.push(lens);

    let unselected = harness
        .render_auto_backdrop(&scene, CLEAR, 0.0)
        .expect("Render failed");
    scene.push(outline);
    let selected = harness
        .render_auto_backdrop(&scene, CLEAR, 0.0)
        .expect("Render failed");

    // Inside the lens (its blurred fill and its white border) nothing changes.
    let (cx, cy) = (100.0, 100.0);
    let inside: Vec<(u32, u32)> = (0..8)
        .flat_map(|i| {
            let a = i as f32 * std::f32::consts::FRAC_PI_4 + 20.0_f32.to_radians();
            [(a, 20.0), (a, 35.0)]
        })
        .map(|(a, r)| ((cx + a.cos() * r) as u32, (cy + a.sin() * r) as u32))
        .collect();
    for (x, y) in inside {
        assert_eq!(
            rgb_at(&unselected, W, x, y),
            rgb_at(&selected, W, x, y),
            "lens pixel ({x}, {y}) changed when outlined"
        );
    }
    // Along the lens's own x axis its right edge is 50 px out, the 2 px
    // white border just inside it, the gap and then the 3 px band.
    let axis = 20.0_f32.to_radians();
    let at = |r: f32, pixels: &[u8]| {
        rgb_at(
            pixels,
            W,
            (cx + axis.cos() * r) as u32,
            (cy + axis.sin() * r) as u32,
        )
    };
    let border_px = at(49.0, &selected);
    assert_eq!(
        classify(border_px),
        Paint::Face,
        "lens border should stay white: {border_px:?}"
    );
    assert_eq!(border_px, at(49.0, &unselected));

    // The band exists and is the ring colour, on both renders' difference.
    let changed = (0..H)
        .flat_map(|y| (0..W).map(move |x| (x, y)))
        .filter(|&(x, y)| rgb_at(&unselected, W, x, y) != rgb_at(&selected, W, x, y))
        .count();
    assert!(
        (1000..=2600).contains(&changed),
        "a 3 px band around a 100x80 lens changes ~1.3k pixels, got {changed}"
    );
    let ring_px = at(50.0 + 2.0 + 1.5, &selected);
    assert_eq!(
        classify(ring_px),
        Paint::Ring,
        "band beside the lens: {ring_px:?}"
    );
    assert_eq!(
        at(50.0 + 1.0, &selected),
        at(50.0 + 1.0, &unselected),
        "the gap beside the lens shows the scene, not the band"
    );

    capture("interactive/outline_over_glass", &selected, W, H).expect("capture");
}

/// The band paints above a later sibling at the element's own z, the way a
/// focused list row's ring crosses into the next row.
#[test]
#[ignore = "requires GPU backend"]
fn outline_paints_over_a_later_sibling() {
    const W: u32 = 240;
    const H: u32 = 120;
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");

    let first = Quad {
        position: [20.0, 20.0, 0.0],
        size: [100.0, 80.0],
        style: Style::new().background(FACE).outline(4.0, RING),
        ..Quad::new()
    };
    let outline = first.outline_clone().expect("visible outline");
    assert_eq!(outline.position[2], OUTLINE_Z_LIFT);
    let later = Quad {
        position: [120.0, 20.0, 0.0],
        size: [100.0, 80.0],
        style: Style::new().background(Color::srgb(0.3, 0.3, 0.9)),
        ..Quad::new()
    };
    let quads = vec![first, later, outline];

    let pixels = harness.render_quads(&quads, CLEAR).expect("Render failed");

    let over_sibling = rgb_at(&pixels, W, 122, 60);
    assert_eq!(
        classify(over_sibling),
        Paint::Ring,
        "band over the later sibling: {over_sibling:?}"
    );
    let sibling = rgb_at(&pixels, W, 140, 60);
    assert!(
        sibling[2] > 128 && sibling[0] < 128,
        "sibling shows past the band: {sibling:?}"
    );
    let (_, gap, ring) = runs_along_ray(&pixels, W, 70.0, 60.0, std::f32::consts::PI);
    assert!(
        within_px(gap, 0.0),
        "no offset: the band starts at the edge, got {gap}"
    );
    assert!(within_px(ring, 4.0), "band should be 4 px wide, got {ring}");

    capture("interactive/outline_over_sibling", &pixels, W, H).expect("capture");
}
