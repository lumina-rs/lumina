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

    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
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

/// A hand-positioned white glyph run for the compositor-level fixtures below
/// (scroll RTT and overlay phases hand-build their groups, so the text is
/// hand-queued too).
fn positioned_text(z: f32, scroll_key: Option<&str>) -> lumina::layout::PositionedText {
    lumina::layout::PositionedText {
        view_id: View::new().id(),
        text: "XOXO".to_string(),
        x: 20.0,
        y: 30.0,
        z_index: z,
        width: 120.0,
        height: 40.0,
        font_size: 32.0,
        line_height: 1.2,
        color: [1.0, 1.0, 1.0, 1.0],
        paper: None,
        overflow: lumina::api::text_content::TextOverflow::Clip,
        clip_bounds: None,
        shadow: None,
        outline: None,
        vibrant: None,
        font_family: None,
        font_weight: None,
        font_style: None,
        font_features: None,
        letter_spacing: 0.0,
        render_layer: Default::default(),
        text_scale: 1.0,
        scroll_container_key: scroll_key.map(str::to_string),
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
    }
}

/// Counts bright (glyph-white) pixels in a rect of an RGBA buffer.
fn bright_pixels_in(pixels: &[u8], rect: [u32; 4]) -> usize {
    let mut count = 0;
    for y in rect[1]..rect[1] + rect[3] {
        for x in rect[0]..rect[0] + rect[2] {
            let px = pixel_at(pixels, x, y, W).expect("in bounds");
            if pixel_luminance(px) > 0.7 {
                count += 1;
            }
        }
    }
    count
}

/// Inside a scroll container's RTT, a quad lifted above the container's text
/// must occlude it — each container is z-banded by its own cuts.
#[test]
#[ignore = "requires GPU backend"]
fn lifted_quad_occludes_text_inside_scroll_container() {
    use lumina::api::{Quad, Style};
    use lumina::layout::{ClippedQuadGroup, ScrollContainerInfo};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("create harness");

    harness
        .compositor_mut()
        .queue_positioned_text(vec![positioned_text(0.0, Some("scroller"))]);

    // The container's content: a dark floor at z 0 and a red cover at z 1
    // spanning the whole container — above the text's z.
    let floor = Quad {
        position: [0.0, 0.0, 0.0],
        size: [160.0, 90.0],
        style: Style::new().background(Color::rgb(10, 10, 10)),
        render_layer: Default::default(),
        camera: None,
    };
    let cover = Quad {
        position: [0.0, 0.0, 1.0],
        size: [160.0, 90.0],
        style: Style::new().background(Color::rgb(220, 30, 30)),
        render_layer: Default::default(),
        camera: None,
    };
    let groups = vec![ClippedQuadGroup {
        clip_rect: Some([0.0, 0.0, 160.0, 90.0]),
        quads: vec![floor, cover],
        scroll_container_key: Some("scroller".to_string()),
        ..Default::default()
    }];
    let infos = vec![ScrollContainerInfo {
        key: "scroller".to_string(),
        bounds: [0.0, 0.0, 160.0, 90.0],
        clip: [0.0, 0.0, 160.0, 90.0],
        offset: (0.0, 0.0),
        overscan: [0.0; 4],
        z: 0.0,
    }];

    let pixels = harness
        .render_clipped_groups_cached(&groups, wgpu::Color::BLACK, 1, &infos, true)
        .expect("render scroll scene");

    let glyphs = bright_pixels_in(&pixels, [10, 20, 140, 60]);
    assert_eq!(
        glyphs, 0,
        "quad at z 1 inside the scroll container must occlude the container's \
         text at z 0, but {glyphs} bright glyph pixels are visible"
    );
}

/// The scene for the main-vs-container contract: a cached scroll container
/// filled red, and a green main-tree quad at `cover_z` overlapping its
/// right half. Returns the pixels.
fn render_cover_over_container(cover_z: f32) -> Vec<u8> {
    use lumina::api::{Quad, Style};
    use lumina::layout::{ClippedQuadGroup, ScrollContainerInfo};

    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");

    let quad = |x: f32, w: f32, z: f32, color: Color| Quad {
        position: [x, 0.0, z],
        size: [w, H as f32],
        style: Style::new().background(color),
        render_layer: Default::default(),
        camera: None,
    };
    let groups = vec![
        ClippedQuadGroup {
            quads: vec![quad(0.0, W as f32, 0.0, Color::rgb(10, 10, 10))],
            ..Default::default()
        },
        ClippedQuadGroup {
            clip_rect: Some([0.0, 0.0, 160.0, H as f32]),
            quads: vec![quad(0.0, 160.0, 0.0, Color::rgb(220, 30, 30))],
            scroll_container_key: Some("scroller".to_string()),
            ..Default::default()
        },
        ClippedQuadGroup {
            quads: vec![quad(80.0, 100.0, cover_z, Color::rgb(30, 200, 30))],
            ..Default::default()
        },
    ];
    let infos = vec![ScrollContainerInfo {
        key: "scroller".to_string(),
        bounds: [0.0, 0.0, 160.0, H as f32],
        clip: [0.0, 0.0, 160.0, H as f32],
        offset: (0.0, 0.0),
        overscan: [0.0; 4],
        z: 0.0,
    }];

    harness
        .render_clipped_groups_cached(&groups, wgpu::Color::BLACK, 1, &infos, true)
        .expect("render container scene")
}

/// Counts pixels in the overlap of the cover and the container that are
/// the cover's green.
fn green_overlap_pixels(pixels: &[u8]) -> usize {
    let mut count = 0;
    for y in 4..(H - 4) {
        for x in 84..156 {
            let [r, g, b, _] = pixel_at(pixels, x, y, W).expect("in bounds");
            if g > 150 && r < 80 && b < 80 {
                count += 1;
            }
        }
    }
    count
}

/// A main-tree quad lifted above a cached scroll container's z must paint
/// over the container's blit — the blit sits in the container's own z-band,
/// not unconditionally over everything.
#[test]
#[ignore = "requires GPU backend"]
fn lifted_quad_paints_over_cached_scroll_container() {
    let pixels = render_cover_over_container(1.0);
    let green = green_overlap_pixels(&pixels);
    let overlap = (72 * (H - 8)) as usize;
    assert_eq!(
        green, overlap,
        "quad at z 1 must cover the container at z 0, but only {green} of \
         {overlap} overlap pixels are the cover's green"
    );
}

/// A main-tree quad at the container's own z stays beneath the blit: ties go
/// to the container, as they always did.
#[test]
#[ignore = "requires GPU backend"]
fn same_z_quad_stays_beneath_cached_scroll_container() {
    let pixels = render_cover_over_container(0.0);
    let green = green_overlap_pixels(&pixels);
    assert_eq!(
        green, 0,
        "quad at the container's z must stay beneath its blit, but {green} \
         overlap pixels are the cover's green"
    );
}

/// Inside an overlay, a quad lifted above the overlay's text must occlude it
/// — each overlay phase is z-banded independently.
#[test]
#[ignore = "requires GPU backend"]
fn lifted_quad_occludes_text_inside_overlay() {
    use lumina::api::{Quad, Style};
    use lumina::layout::ClippedQuadGroup;

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("create harness");

    // Overlay 0's text lives in the [1000, 2000) band.
    harness
        .compositor_mut()
        .queue_positioned_text(vec![positioned_text(1200.0, None)]);

    // Main-tree floor, plus an overlay-0 red cover lifted above the overlay
    // text's z.
    let floor = Quad {
        position: [0.0, 0.0, 0.0],
        size: [W as f32, H as f32],
        style: Style::new().background(Color::rgb(10, 10, 10)),
        render_layer: Default::default(),
        camera: None,
    };
    let cover = Quad {
        position: [0.0, 0.0, 1500.0],
        size: [W as f32, H as f32],
        style: Style::new().background(Color::rgb(220, 30, 30)),
        render_layer: Default::default(),
        camera: None,
    };
    let groups = vec![
        ClippedQuadGroup {
            quads: vec![floor],
            ..Default::default()
        },
        ClippedQuadGroup {
            quads: vec![cover],
            overlay_index: Some(0),
            ..Default::default()
        },
    ];

    let pixels = harness
        .render_clipped_groups(&groups, wgpu::Color::BLACK)
        .expect("render overlay scene");

    let glyphs = bright_pixels_in(&pixels, [10, 20, 140, 60]);
    assert_eq!(
        glyphs, 0,
        "overlay quad at z 1500 must occlude the overlay's text at z 1200, \
         but {glyphs} bright glyph pixels are visible"
    );
}
