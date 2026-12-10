//! `RenderLayer::Overlay` on the clipped path: on top of everything.
//!
//! The clipped path has no depth buffer, so only phase order puts one draw
//! above another. Overlay-layer quads and text — the F12 inspector's boxes
//! and labels, or anything a frame adds on that layer — render in a phase of
//! their own, after the tree's overlays. These tests sample the pixels of
//! that contract directly, as `z_order` does; the inspector-shaped case
//! predicts its whole frame and goes to review (`lumina::testing::capture`).

use lumina::RenderLayer;
use lumina::api::{Color, Quad, View};
use lumina::layout::{ClippedQuadGroup, PositionedText};
use lumina::testing::CompositorTestHarness;

use crate::common::frame::Frame;
use crate::common::zorder::{Layer, Scene};
use crate::common::{pixel_at, pixel_luminance};

const W: u32 = 200;
const H: u32 = 100;

/// The inspector-style badge: a dark box behind the label.
const BADGE: [u32; 4] = [10, 20, 140, 60];

/// A main-tree floor under a tree overlay that covers the whole surface in
/// red, at an overlay z far above anything on the main tree.
fn floor_and_red_overlay() -> Vec<ClippedQuadGroup> {
    vec![
        ClippedQuadGroup {
            quads: vec![solid([0, 0, W, H], 0.0, Color::rgb(10, 10, 10))],
            ..Default::default()
        },
        ClippedQuadGroup {
            quads: vec![solid([0, 0, W, H], 1000.0, Color::rgb(220, 30, 30))],
            overlay_index: Some(0),
            ..Default::default()
        },
    ]
}

fn solid(rect: [u32; 4], z: f32, color: Color) -> Quad {
    Quad::new()
        .at(rect[0] as f32, rect[1] as f32)
        .z(z)
        .size(rect[2] as f32, rect[3] as f32)
        .color(color)
}

/// White glyphs on the overlay layer at z 0 — below every tree overlay by z,
/// so only the layer can put them on top.
fn overlay_layer_label() -> PositionedText {
    PositionedText {
        view_id: View::new().id(),
        text: "XOXO".to_string(),
        spans: Vec::new(),
        x: 20.0,
        y: 30.0,
        z_index: 0.0,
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
        render_layer: RenderLayer::Overlay,
        text_scale: 1.0,
        rotation: 0.0,
        scroll_container_key: None,
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
    }
}

fn render(
    harness: &mut CompositorTestHarness,
    groups: &[ClippedQuadGroup],
    text: Vec<PositionedText>,
) -> Vec<u8> {
    harness.compositor_mut().queue_positioned_text(text);
    harness
        .render_clipped_groups(groups, wgpu::Color::BLACK)
        .expect("render clipped groups")
}

fn bright_pixels_in(pixels: &[u8], rect: [u32; 4]) -> usize {
    (rect[1]..rect[1] + rect[3])
        .flat_map(|y| (rect[0]..rect[0] + rect[2]).map(move |x| (x, y)))
        .filter(|&(x, y)| pixel_at(pixels, x, y, W).is_some_and(|p| pixel_luminance(p) > 0.7))
        .count()
}

/// `RenderLayer::Overlay` quads and text both draw above tree overlays —
/// together (the inspector's badge-and-label case) and with text alone —
/// sharing one 200 × 100 text harness.
#[test]
#[ignore = "requires GPU backend"]
fn overlay_layer_draws_above_tree_overlays() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("create harness");

    // Inspector's case: a badge and its label, both on the overlay layer,
    // handed in with the main tree's content at z 0.
    let badge_color = Color::rgb(20, 40, 160);
    let mut groups = floor_and_red_overlay();
    groups[0]
        .quads
        .push(solid(BADGE, 0.0, badge_color).layer(RenderLayer::Overlay));

    let frame = Frame::new(
        render(&mut harness, &groups, vec![overlay_layer_label()]),
        W,
        H,
    );
    frame.capture("clipped_layer_overlay/badge_and_label");

    // The label alone, white over black with that paper stated, stores its
    // coverage as the byte.
    let black_floor = ClippedQuadGroup {
        quads: vec![solid([0, 0, W, H], 0.0, Color::BLACK)],
        ..Default::default()
    };
    let on_black = PositionedText {
        paper: Some([0.0; 3]),
        ..overlay_layer_label()
    };
    let mask = Frame::new(render(&mut harness, &[black_floor], vec![on_black]), W, H);

    let rect = |r: [u32; 4]| r.map(|v| v as f32);
    // Layers listed in the order the phases draw them.
    let scene = Scene::new(
        [0.0; 3],
        vec![
            Layer::quad(rect([0, 0, W, H]), 0.0, 0.0, Color::rgb(10, 10, 10)),
            Layer::quad(rect([0, 0, W, H]), 0.0, 1.0, Color::rgb(220, 30, 30)),
            Layer::quad(rect(BADGE), 0.0, 2.0, badge_color),
            Layer::text(&mask, 3.0, [1.0; 4]),
        ],
    );
    frame.assert_stores(2, "the badge and label over the overlay", |x, y| {
        scene.at(x, y)
    });

    // Overlay-layer text with no overlay-layer quad still gets a phase above
    // the tree overlays.
    let pixels = render(
        &mut harness,
        &floor_and_red_overlay(),
        vec![overlay_layer_label()],
    );
    let glyphs = bright_pixels_in(&pixels, BADGE);
    assert!(
        glyphs > 0,
        "the overlay-layer label must draw above the red tree overlay"
    );
}
