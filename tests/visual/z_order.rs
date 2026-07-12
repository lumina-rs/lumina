//! Quad/text z-order in the clipped path (the z-band contract).
//!
//! CSS paints a quad with a z-index above a text run's z-index *over* the
//! glyphs — the Aqua gel button's top shine (`z-index: 2`) washing the label
//! is the motivating case. These tests pin that contract behaviorally, by
//! sampling pixels through the real scene pipeline (View → ViewTree →
//! clipped scene → compositor), per
//! `docs/implementation_plans/CLIPPED_TEXT_Z_BANDING_PLAN.md` Step 1:
//!
//! - a lifted quad (z 1) fully covering text (z 0) must occlude it;
//! - a same-z quad must stay *under* its view's text (ties go to the text,
//!   preserving "labels paint over their own background");
//! - a lifted `Filter::Blur` subtree is an atomic isolation layer and must
//!   composite over the text like the plain quad does.
//!
//! No goldens here: golden images are for visual regression, not behavioral
//! verification. Each assertion states the pixel-level contract directly.

use lumina::api::{Color, Filter, TextAlign, TextValign, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;

use crate::common::{pixel_at, pixel_luminance};

const W: u32 = 200;
const H: u32 = 100;

/// The covering child quad's box, chosen to sit over the label's glyphs.
const COVER: [f32; 4] = [40.0, 20.0, 120.0, 60.0];

/// A dark page with a centered white label at z 0 and one red child quad
/// covering the label box. `cover_z` lifts (or doesn't lift) the cover above
/// the text; `blur` wraps the cover in a `Filter::Blur` isolation layer.
fn scene(cover_z: f32, blur: Option<f32>) -> View {
    let cover = View::new().with_style(|s| {
        let s = s
            .absolute()
            .top(COVER[1])
            .left(COVER[0])
            .width(COVER[2])
            .height(COVER[3])
            .background(Color::rgb(220, 30, 30))
            .z_index(cover_z);
        match blur {
            Some(radius) => s.filter(Filter::Blur(radius)),
            None => s,
        }
    });

    View::new()
        .with_style(|s| {
            s.width(W as f32)
                .height(H as f32)
                .background(Color::rgb(10, 10, 10))
        })
        .text("XOXO")
        .font_size(40.0)
        .text_color(Color::WHITE)
        .text_align(TextAlign::Center)
        .text_valign(TextValign::Center)
        .child(cover)
}

/// Walks the view through the real clipped pipeline and reads back pixels.
fn render(root: View) -> Vec<u8> {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("create harness");

    let mut tree = ViewTree::new(root).expect("tree");
    {
        let text_renderer = harness
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        tree.compute_layout_with_text(W as f32, H as f32, text_renderer)
            .expect("layout");
    }
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);
    assert!(
        !scene.text.is_empty(),
        "fixture must produce text — the contract under test is quad-vs-text order"
    );

    harness.compositor_mut().queue_positioned_text(&scene.text);
    harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
        .expect("render scene")
}

/// Counts pixels in the cover's interior (inset past anti-aliased edges and
/// blur falloff) that are not the cover's red — i.e. glyph pixels showing
/// through where the cover should occlude them.
fn non_red_interior_pixels(pixels: &[u8], inset: u32) -> usize {
    let x0 = COVER[0] as u32 + inset;
    let y0 = COVER[1] as u32 + inset;
    let x1 = (COVER[0] + COVER[2]) as u32 - inset;
    let y1 = (COVER[1] + COVER[3]) as u32 - inset;
    let mut count = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let [r, g, b, _] = pixel_at(pixels, x, y, W).expect("in bounds");
            if !(r > 150 && g < 80 && b < 80) {
                count += 1;
            }
        }
    }
    count
}

/// Counts bright (glyph-white) pixels inside the cover box.
fn bright_interior_pixels(pixels: &[u8], inset: u32) -> usize {
    let x0 = COVER[0] as u32 + inset;
    let y0 = COVER[1] as u32 + inset;
    let x1 = (COVER[0] + COVER[2]) as u32 - inset;
    let y1 = (COVER[1] + COVER[3]) as u32 - inset;
    let mut count = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let px = pixel_at(pixels, x, y, W).expect("in bounds");
            if pixel_luminance(px) > 0.7 {
                count += 1;
            }
        }
    }
    count
}

/// A quad lifted above the text's z must occlude the glyphs.
#[test]
#[ignore = "requires GPU backend"]
fn lifted_quad_occludes_text() {
    let pixels = render(scene(1.0, None));
    let leaks = non_red_interior_pixels(&pixels, 4);
    assert_eq!(
        leaks, 0,
        "quad at z 1 must occlude text at z 0, but {leaks} interior pixels \
         are not the cover's red (glyphs bleeding through the lifted quad)"
    );
}

/// A quad at the same z as the text stays under it: a view's label always
/// paints over its own background. This is today's behavior and must survive
/// the z-band change (ties go to the quad band below the cut).
#[test]
#[ignore = "requires GPU backend"]
fn same_z_text_stays_on_top() {
    let pixels = render(scene(0.0, None));
    let glyph_pixels = bright_interior_pixels(&pixels, 4);
    assert!(
        glyph_pixels > 50,
        "text at z 0 must paint over a same-z quad, but only {glyph_pixels} \
         bright glyph pixels are visible inside the cover box"
    );
}

/// A lifted `Filter::Blur` subtree is an atomic isolation layer that
/// composites at its stacking position — above the text, exactly like the
/// plain lifted quad. (This is the gel button's top shine, reduced.)
#[test]
#[ignore = "requires GPU backend"]
fn lifted_blur_layer_composites_over_text() {
    let pixels = render(scene(1.0, Some(2.0)));
    // Inset well past the blur falloff so the sampled interior is pure fill.
    let leaks = non_red_interior_pixels(&pixels, 10);
    assert_eq!(
        leaks, 0,
        "blurred layer at z 1 must composite over text at z 0, but {leaks} \
         interior pixels are not the cover's red"
    );
}
