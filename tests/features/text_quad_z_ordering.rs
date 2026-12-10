//! Tests for text-quad z-index interleaving.
//!
//! These tests verify that text and quads respect z-index ordering relative
//! to each other. Text should be able to render below quads (occluded) or
//! above quads based on their respective z-index values.
//!
//! Bug context: Previously, text was always rendered in a separate pass after
//! all quads, ignoring z-index values. This caused issues like modal scrims
//! (high z-index quads) occluding ALL text regardless of z-index.

use crate::common::frame::Frame;
use crate::common::zorder::{Fill, Layer, Scene, label, mask};
use lumina::TextOverflow;
use lumina::VibrantTextConfig;
use lumina::api::{Color, View};
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::PositionedText;

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 300;

fn dummy_view_id() -> lumina::ViewId {
    View::new().id()
}

const BG_COLOR: wgpu::Color = wgpu::Color {
    r: 0.1,
    g: 0.1,
    b: 0.15,
    a: 1.0,
};
/// [`BG_COLOR`], the clear colour, in linear light.
const BG: [f32; 3] = [0.1, 0.1, 0.15];
const SCRIM_COLOR: Color = Color::rgba(0, 0, 0, 179);
const CARD_COLOR: Color = Color::rgb(51, 51, 64);
const WHITE: [f32; 4] = [1.0; 4];

/// ISOLATION TEST: Just 3 text items, no quads - do all render?
#[test]
#[ignore = "requires GPU backend"]
fn isolation_text_only_no_quads() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let text = vec![
        PositionedText {
            view_id: dummy_view_id(),
            text: "Layer 1".to_string(),
            spans: Vec::new(),
            x: 50.0,
            y: 50.0,
            z_index: 10.0,
            width: 100.0,
            height: 30.0,
            font_size: 18.0,
            line_height: 1.2,
            color: [1.0, 1.0, 1.0, 1.0], // white
            paper: None,
            overflow: TextOverflow::Clip,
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
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
        PositionedText {
            view_id: dummy_view_id(),
            text: "Layer 2".to_string(),
            spans: Vec::new(),
            x: 150.0,
            y: 120.0,
            z_index: 100.0,
            width: 100.0,
            height: 30.0,
            font_size: 18.0,
            line_height: 1.2,
            color: [1.0, 1.0, 0.0, 1.0], // yellow
            paper: None,
            overflow: TextOverflow::Clip,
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
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
        PositionedText {
            view_id: dummy_view_id(),
            text: "Layer 3".to_string(),
            spans: Vec::new(),
            x: 250.0,
            y: 200.0,
            z_index: 300.0,
            width: 100.0,
            height: 30.0,
            font_size: 18.0,
            line_height: 1.2,
            color: [0.0, 1.0, 1.0, 1.0], // cyan
            paper: None,
            overflow: TextOverflow::Clip,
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
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
    ];

    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&[], BG_COLOR).expect("frame renders"); // NO QUADS

    let pixels = ctx.read_pixels().unwrap();

    // Count pixels of each color
    let white = pixels
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] > 200)
        .count();
    let yellow = pixels
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] < 100)
        .count();
    let cyan = pixels
        .chunks(4)
        .filter(|p| p[0] < 100 && p[1] > 200 && p[2] > 200)
        .count();

    eprintln!("White (Layer 1): {} pixels", white);
    eprintln!("Yellow (Layer 2): {} pixels", yellow);
    eprintln!("Cyan (Layer 3): {} pixels", cyan);

    assert!(white > 50, "Layer 1 (white) not visible: {} pixels", white);
    assert!(
        yellow > 50,
        "Layer 2 (yellow) not visible: {} pixels",
        yellow
    );
    assert!(cyan > 50, "Layer 3 (cyan) not visible: {} pixels", cyan);
}

/// ISOLATION TEST: 3 text items + 1 quad - do all texts still render?
#[test]
#[ignore = "requires GPU backend"]
fn isolation_text_with_one_quad() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let text = vec![
        PositionedText {
            view_id: dummy_view_id(),
            text: "Layer 1".to_string(),
            spans: Vec::new(),
            x: 50.0,
            y: 50.0,
            z_index: 10.0,
            width: 100.0,
            height: 30.0,
            font_size: 18.0,
            line_height: 1.2,
            color: [1.0, 1.0, 1.0, 1.0], // white
            paper: None,
            overflow: TextOverflow::Clip,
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
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
        PositionedText {
            view_id: dummy_view_id(),
            text: "Layer 2".to_string(),
            spans: Vec::new(),
            x: 150.0,
            y: 120.0,
            z_index: 100.0,
            width: 100.0,
            height: 30.0,
            font_size: 18.0,
            line_height: 1.2,
            color: [1.0, 1.0, 0.0, 1.0], // yellow
            paper: None,
            overflow: TextOverflow::Clip,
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
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
        PositionedText {
            view_id: dummy_view_id(),
            text: "Layer 3".to_string(),
            spans: Vec::new(),
            x: 250.0,
            y: 200.0,
            z_index: 300.0,
            width: 100.0,
            height: 30.0,
            font_size: 18.0,
            line_height: 1.2,
            color: [0.0, 1.0, 1.0, 1.0], // cyan
            paper: None,
            overflow: TextOverflow::Clip,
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
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
    ];

    // ONE quad at z=50 (between Layer 1 z=10 and Layer 2 z=100)
    let quads = vec![
        QuadInstance::new()
            .at(30.0, 30.0)
            .z(50.0)
            .size(100.0, 80.0)
            .color(Color::srgba(0.0, 0.6, 0.0, 0.9)),
    ];

    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&quads, BG_COLOR).expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();

    let white = pixels
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] > 200)
        .count();
    let yellow = pixels
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] < 100)
        .count();
    let cyan = pixels
        .chunks(4)
        .filter(|p| p[0] < 100 && p[1] > 200 && p[2] > 200)
        .count();

    eprintln!("White (Layer 1): {} pixels", white);
    eprintln!("Yellow (Layer 2): {} pixels", yellow);
    eprintln!("Cyan (Layer 3): {} pixels", cyan);

    // Layer 1 covered by quad (z=50 > z=10) - expected
    // Layer 2 and 3 should be fully visible
    assert!(
        yellow > 50,
        "Layer 2 (yellow) not visible: {} pixels",
        yellow
    );
    assert!(cyan > 50, "Layer 3 (cyan) not visible: {} pixels", cyan);
}

/// ISOLATION TEST: 3 text items + 3 quads (full scenario)
#[test]
#[ignore = "requires GPU backend"]
fn isolation_text_with_three_quads() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let text = vec![
        PositionedText {
            view_id: dummy_view_id(),
            text: "Layer 1".to_string(),
            spans: Vec::new(),
            x: 50.0,
            y: 50.0,
            z_index: 10.0,
            width: 100.0,
            height: 30.0,
            font_size: 18.0,
            line_height: 1.2,
            color: [1.0, 1.0, 1.0, 1.0], // white
            paper: None,
            overflow: TextOverflow::Clip,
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
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
        PositionedText {
            view_id: dummy_view_id(),
            text: "Layer 2".to_string(),
            spans: Vec::new(),
            x: 150.0,
            y: 120.0,
            z_index: 100.0,
            width: 100.0,
            height: 30.0,
            font_size: 18.0,
            line_height: 1.2,
            color: [1.0, 1.0, 0.0, 1.0], // yellow
            paper: None,
            overflow: TextOverflow::Clip,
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
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
        PositionedText {
            view_id: dummy_view_id(),
            text: "Layer 3".to_string(),
            spans: Vec::new(),
            x: 250.0,
            y: 200.0,
            z_index: 300.0,
            width: 100.0,
            height: 30.0,
            font_size: 18.0,
            line_height: 1.2,
            color: [0.0, 1.0, 1.0, 1.0], // cyan
            paper: None,
            overflow: TextOverflow::Clip,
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
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
    ];

    // 3 quads at z=50, z=200, z=250
    let quads = vec![
        QuadInstance::new()
            .at(30.0, 30.0)
            .z(50.0)
            .size(200.0, 100.0)
            .color(Color::srgba(0.0, 0.6, 0.0, 0.9)),
        QuadInstance::new()
            .at(100.0, 80.0)
            .z(200.0)
            .size(200.0, 100.0)
            .color(Color::srgba(0.6, 0.0, 0.0, 0.9)),
        QuadInstance::new()
            .at(180.0, 150.0)
            .z(250.0)
            .size(200.0, 100.0)
            .color(Color::srgba(0.0, 0.0, 0.6, 0.9)),
    ];

    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&quads, BG_COLOR).expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();

    let white = pixels
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] > 200)
        .count();
    let yellow = pixels
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] < 100)
        .count();
    let cyan = pixels
        .chunks(4)
        .filter(|p| p[0] < 100 && p[1] > 200 && p[2] > 200)
        .count();

    eprintln!("White (Layer 1 z=10): {} pixels", white);
    eprintln!("Yellow (Layer 2 z=100): {} pixels", yellow);
    eprintln!("Cyan (Layer 3 z=300): {} pixels", cyan);

    // Layer 1 (z=10): covered by green (z=50)
    // Layer 2 (z=100): above green (z=50), covered by red (z=200)
    // Layer 3 (z=300): above all quads, should be visible!
    assert!(
        cyan > 50,
        "Layer 3 (cyan, z=300) should be visible above all quads! Got {} pixels",
        cyan
    );
}

/// A context drawing text on the flat path.
fn text_context() -> HeadlessContext {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext")
}

/// A context drawing vibrant text, which samples what lies beneath it.
fn vibrant_context() -> HeadlessContext {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_vibrant_text();
    pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext")
}

/// `fills` and `text` drawn on the flat path over [`BG_COLOR`].
fn render(ctx: &mut HeadlessContext, fills: &[Fill], text: &[PositionedText]) -> Frame {
    let quads: Vec<QuadInstance> = fills.iter().map(|fill| fill.instance()).collect();
    ctx.compositor_mut().queue_positioned_text(text.to_vec());
    ctx.render(&quads, BG_COLOR).expect("frame renders");
    Frame::new(
        ctx.read_pixels().expect("read pixels"),
        TEST_WIDTH,
        TEST_HEIGHT,
    )
}

/// The scene `fills` and `text` make, painted in z order: each text as its
/// mask, rendered alone in `ctx`, covers.
fn predict<'a>(fills: &[Fill], text: &[PositionedText], masks: &'a [Frame]) -> Scene<'a> {
    let quads = fills.iter().map(|fill| fill.layer());
    let glyphs = text
        .iter()
        .zip(masks)
        .map(|(text, mask)| Layer::text(mask, text.z_index, text.color));
    Scene::new(BG, quads.chain(glyphs).collect())
}

/// Every text's mask (see [`mask`]), in order.
fn masks(ctx: &mut HeadlessContext, text: &[PositionedText]) -> Vec<Frame> {
    text.iter().map(|text| mask(ctx, text)).collect()
}

/// The modal case: text on each side of a scrim. The main UI's line and its
/// card at z 0 lie under the z 500 scrim and are dimmed with it, the line
/// still drawn over its card, whose z it shares. The title and body at
/// z 1000 draw above the z 999 card, and the z 1001 button above it. Text
/// once always drew last, so the main line shone through the scrim.
#[test]
#[ignore = "requires GPU backend"]
fn modal_text_draws_on_its_side_of_the_scrim() {
    let mut ctx = text_context();
    let fills = [
        Fill {
            rect: [20.0, 30.0, 150.0, 50.0],
            radius: 8.0,
            z: 0.0,
            color: CARD_COLOR,
        },
        Fill {
            rect: [0.0, 0.0, TEST_WIDTH as f32, TEST_HEIGHT as f32],
            radius: 0.0,
            z: 500.0,
            color: SCRIM_COLOR,
        },
        Fill {
            rect: [100.0, 90.0, 200.0, 120.0],
            radius: 16.0,
            z: 999.0,
            color: Color::rgb(56, 56, 71),
        },
        Fill {
            rect: [140.0, 180.0, 120.0, 36.0],
            radius: 6.0,
            z: 1001.0,
            color: Color::rgb(204, 51, 51),
        },
    ];
    let text = [
        label(
            "Main UI (dimmed)",
            [30.0, 40.0, 200.0, 30.0],
            20.0,
            0.0,
            WHITE,
        ),
        label(
            "Delete Item?",
            [130.0, 110.0, 160.0, 35.0],
            24.0,
            1000.0,
            WHITE,
        ),
        label(
            "This cannot be undone.",
            [115.0, 150.0, 180.0, 25.0],
            16.0,
            1000.0,
            [0.8, 0.8, 0.8, 1.0],
        ),
    ];

    let frame = render(&mut ctx, &fills, &text);
    frame.capture("text_quad_z/modal_text_layering");
    let masks = masks(&mut ctx, &text);
    let scene = predict(&fills, &text, &masks);
    frame.assert_stores(2, "the modal scene", |x, y| scene.at(x, y));
}

/// At equal z, text wins the tie and draws over its button.
#[test]
#[ignore = "requires GPU backend"]
fn text_wins_a_tie_with_its_quad() {
    let mut ctx = text_context();
    let fills = [Fill {
        rect: [120.0, 120.0, 160.0, 60.0],
        radius: 8.0,
        z: 100.0,
        color: Color::rgb(51, 128, 204),
    }];
    let text = [label(
        "Button Label",
        [135.0, 135.0, 130.0, 30.0],
        18.0,
        100.0,
        WHITE,
    )];

    let frame = render(&mut ctx, &fills, &text);
    frame.capture("text_quad_z/text_same_z_as_quad");
    let masks = masks(&mut ctx, &text);
    let scene = predict(&fills, &text, &masks);
    frame.assert_stores(2, "the label over its button", |x, y| scene.at(x, y));
}

/// Three lines and three translucent quads interleave by z: the z 10 line
/// lies under the z 50 green quad and shows through it, the z 100 line lies
/// clear of every quad, and the z 300 line draws over the z 250 blue quad.
#[test]
#[ignore = "requires GPU backend"]
fn text_interleaves_with_quads_by_z() {
    let mut ctx = text_context();
    let fills = [
        Fill {
            rect: [30.0, 30.0, 200.0, 100.0],
            radius: 0.0,
            z: 50.0,
            color: Color::rgba(0, 153, 0, 230),
        },
        Fill {
            rect: [100.0, 80.0, 200.0, 100.0],
            radius: 0.0,
            z: 200.0,
            color: Color::rgba(153, 0, 0, 230),
        },
        Fill {
            rect: [180.0, 150.0, 200.0, 100.0],
            radius: 0.0,
            z: 250.0,
            color: Color::rgba(0, 0, 153, 230),
        },
    ];
    let text = [
        label("Layer 1", [50.0, 50.0, 100.0, 30.0], 18.0, 10.0, WHITE),
        label(
            "Layer 2",
            [20.0, 200.0, 100.0, 30.0],
            18.0,
            100.0,
            [1.0, 1.0, 0.0, 1.0],
        ),
        label(
            "Layer 3",
            [250.0, 180.0, 100.0, 30.0],
            18.0,
            300.0,
            [0.0, 1.0, 1.0, 1.0],
        ),
    ];

    let frame = render(&mut ctx, &fills, &text);
    frame.capture("text_quad_z/complex_z_interleaving");
    let masks = masks(&mut ctx, &text);
    let scene = predict(&fills, &text, &masks);
    frame.assert_stores(2, "the interleaved scene", |x, y| scene.at(x, y));
}

/// Vibrant text at z 50 draws between the red z 10 quad, whose colour it
/// adapts to, and the half-black z 100 scrim, which dims the part beneath
/// it. Vibrant text once always drew last, above the scrim.
#[test]
#[ignore = "requires GPU backend"]
fn vibrant_text_draws_between_the_quads_around_its_z() {
    let mut ctx = vibrant_context();
    let red = Fill {
        rect: [50.0, 50.0, 300.0, 200.0],
        radius: 0.0,
        z: 10.0,
        color: Color::rgb(204, 51, 51),
    };
    let scrim = Fill {
        rect: [150.0, 100.0, 100.0, 100.0],
        radius: 0.0,
        z: 100.0,
        color: Color::rgba(0, 0, 0, 128),
    };
    let text = [PositionedText {
        vibrant: Some(VibrantTextConfig::default()),
        ..label(
            "Vibrant Menu",
            [100.0, 120.0, 200.0, 40.0],
            24.0,
            50.0,
            WHITE,
        )
    }];

    let frame = render(&mut ctx, &[red, scrim], &text);
    frame.capture("text_quad_z/vibrant_text_interleaved");
    let beneath = render(&mut ctx, &[red], &text);
    let bare = render(&mut ctx, &[red], &[]);

    // The red's luminance is below the default config's floor, so the text
    // takes its primary colour, white, and its contrast boost carries the
    // glyph cores to full white.
    let ink = |x: u32, y: u32| beneath.at(x, y) != bare.at(x, y);
    let in_scrim = |x: u32, y: u32| (150..250).contains(&x) && (100..200).contains(&y);
    let under_scrim = beneath
        .coordinates()
        .filter(|&(x, y)| in_scrim(x, y) && ink(x, y))
        .count();
    assert!(
        under_scrim > 50,
        "the line must run under the scrim for the scrim to dim it: {under_scrim} px of ink there"
    );
    let white = beneath
        .coordinates()
        .filter(|&(x, y)| x < 150 && beneath.at(x, y) == [255, 255, 255, 255])
        .count();
    assert!(
        white > 20,
        "on dark red the vibrant text is white: {white} white px left of the scrim"
    );

    let scene = Scene::new(BG, vec![Layer::image(&beneath, 0.0), scrim.layer()]);
    frame.assert_stores(1, "the scrim over the vibrant line", |x, y| scene.at(x, y));
}

/// Vibrant text at z 10 lies under a z 500 modal scrim and is dimmed with
/// what it adapts to, while the plain z 1000 title draws above the z 900
/// card.
#[test]
#[ignore = "requires GPU backend"]
fn vibrant_text_under_a_modal_scrim_is_dimmed_with_it() {
    let mut ctx = vibrant_context();
    let ground = Fill {
        rect: [0.0, 0.0, TEST_WIDTH as f32, TEST_HEIGHT as f32],
        radius: 0.0,
        z: 0.0,
        color: Color::rgb(26, 51, 102),
    };
    let modal = [
        Fill {
            rect: [0.0, 0.0, TEST_WIDTH as f32, TEST_HEIGHT as f32],
            radius: 0.0,
            z: 500.0,
            color: Color::rgba(0, 0, 0, 179),
        },
        Fill {
            rect: [100.0, 80.0, 200.0, 140.0],
            radius: 16.0,
            z: 900.0,
            color: Color::rgb(51, 51, 64),
        },
    ];
    let menu = PositionedText {
        vibrant: Some(VibrantTextConfig::default()),
        ..label("Main Menu", [20.0, 50.0, 150.0, 40.0], 20.0, 10.0, WHITE)
    };
    let title = label(
        "Confirm Action",
        [120.0, 110.0, 180.0, 40.0],
        22.0,
        1000.0,
        WHITE,
    );

    let mut fills = vec![ground];
    fills.extend(modal);
    let frame = render(&mut ctx, &fills, &[menu.clone(), title.clone()]);
    frame.capture("text_quad_z/vibrant_text_modal_layering");
    let beneath = render(&mut ctx, &[ground], &[menu]);
    let ground_byte = beneath.at(0, 0);
    let ink = beneath
        .coordinates()
        .filter(|&(x, y)| beneath.at(x, y) != ground_byte)
        .count();
    assert!(ink > 50, "the vibrant line draws over its ground: {ink} px");

    let title_mask = mask(&mut ctx, &title);
    let scene = Scene::new(
        BG,
        vec![
            Layer::image(&beneath, 0.0),
            modal[0].layer(),
            modal[1].layer(),
            Layer::text(&title_mask, title.z_index, title.color),
        ],
    );
    frame.assert_stores(2, "the modal over the vibrant line", |x, y| scene.at(x, y));
}
