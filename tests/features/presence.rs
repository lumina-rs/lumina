//! Pixel-level tests for fades: fading subtrees and presence exit ghosts.
//!
//! The unit tests in `layout/presence.rs` and `view_tree_tests.rs` assert the
//! scene data (quads, alpha, clips, fade regions); these assert the fade
//! actually reaches pixels through the clipped-scene compositor path — as one
//! layer, `content·p + bg·(1−p)` in linear space where `p` is the fade, or
//! premultiplied per primitive where the subtree can't be a layer.

use lumina::Space;
use lumina::api::{ChildAnimation, Color, Style, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{InteractionContext, ViewTree};

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 300;

/// A full-viewport `animate_children` container, optionally clipping and
/// optionally holding one keyed, solid, centered box — no text, no corner
/// radius, so the box interior is a clean pixel to sample.
fn container(with_box: bool, clips: bool) -> View {
    let overflow = if clips {
        lumina::Overflow::Hidden
    } else {
        lumina::Overflow::Visible
    };
    let mut container = View::new()
        .animate_children(ChildAnimation::new()) // fade enter/exit
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .center()
                .overflow(overflow),
        );
    if with_box {
        container = container.child(
            View::new().key("box").style(
                Style::new()
                    .width(160.0)
                    .height(120.0)
                    .background(Color::srgb(0.85, 0.10, 0.10)),
            ),
        );
    }
    container
}

fn scene(with_box: bool, clips: bool) -> ViewTree {
    let mut tree = ViewTree::new(container(with_box, clips)).expect("Failed to create tree");
    tree.compute_layout(TEST_WIDTH as f32, TEST_HEIGHT as f32)
        .expect("Layout failed");
    tree
}

fn srgb_to_linear(byte: u8) -> f32 {
    let s = byte as f32 / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn sample_center(pixels: &[u8]) -> [u8; 3] {
    let idx = (((TEST_HEIGHT / 2) * TEST_WIDTH + TEST_WIDTH / 2) * 4) as usize;
    [pixels[idx], pixels[idx + 1], pixels[idx + 2]]
}

/// An exiting child's ghost must render its last live frame exactly at
/// capture, blend `content·p + bg·(1−p)` (the same `p` on every channel)
/// mid-exit as one layer — under a clipping container too — and leave
/// nothing behind once expired.
#[test]
#[ignore = "requires GPU backend"]
fn presence_exit_ghost_fades_with_exact_linear_blend() {
    for clips in [false, true] {
        exit_ghost_fades_with_exact_linear_blend(clips);
    }
}

fn exit_ghost_fades_with_exact_linear_blend(clips: bool) {
    // Saturated, non-gray clear so a wrong/ignored channel is unmistakable.
    let bg = wgpu::Color {
        r: 0.15,
        g: 0.30,
        b: 0.05,
        a: 1.0,
    };

    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // References: full content (live box, no animation running) and bare bg.
    let mut tree = scene(true, clips);
    let state = InteractionContext::new();
    // Warm the scene-fragment cache — exit capture freezes from it.
    let _ = tree.generate_clipped_scene(&state, 0.0);
    let content_px = sample_center(&ctx.render_clipped_view_tree(&tree, bg).unwrap());
    let bg_px = sample_center(
        &ctx.render_clipped_view_tree(&scene(false, clips), bg)
            .unwrap(),
    );
    assert_ne!(content_px, bg_px, "sample point must land inside the box");

    // Remove the box: the freshly captured ghost (progress 1.0) must replay
    // the last live frame pixel-for-pixel.
    tree.set_root(container(false, clips))
        .expect("set_root failed");
    tree.compute_layout(TEST_WIDTH as f32, TEST_HEIGHT as f32)
        .expect("Layout failed");
    let captured_px = sample_center(&ctx.render_clipped_view_tree(&tree, bg).unwrap());
    assert_eq!(
        captured_px, content_px,
        "at capture the ghost is the last live frame"
    );

    // Mid-exit: derive the blend factor from the red channel and require the
    // other channels to agree — a per-quad premultiplied fade has one p.
    for _ in 0..6 {
        tree.update_presence_ghosts(1.0 / 60.0);
    }
    let faded_px = sample_center(&ctx.render_clipped_view_tree(&tree, bg).unwrap());
    assert_ne!(
        faded_px, content_px,
        "mid-exit ghost must have started fading"
    );
    assert_ne!(faded_px, bg_px, "mid-exit ghost must still be visible");
    assert!(
        tree.generate_clipped_scene(&state, 0.0)
            .quad_groups
            .iter()
            .any(|g| g.filter.as_ref().is_some_and(|f| f.is_fade())),
        "clips={clips}: the mid-exit ghost renders as one layer"
    );

    let lin = |px: [u8; 3], ch: usize| srgb_to_linear(px[ch]);
    let p = (lin(faded_px, 0) - lin(bg_px, 0)) / (lin(content_px, 0) - lin(bg_px, 0));
    assert!(
        p > 0.05 && p < 0.95,
        "blend factor should be strictly mid-fade, got {p}"
    );
    for ch in 1..3 {
        let expected = p * lin(content_px, ch) + (1.0 - p) * lin(bg_px, ch);
        let actual = lin(faded_px, ch);
        assert!(
            (actual - expected).abs() < 0.01,
            "clips={clips}, channel {ch}: expected linear {expected} for blend factor {p}, \
             got {actual}"
        );
    }

    // Expired: the ghost leaves no residue.
    while tree.update_presence_ghosts(1.0 / 60.0) {}
    let after_px = sample_center(&ctx.render_clipped_view_tree(&tree, bg).unwrap());
    assert_eq!(
        after_px, bg_px,
        "expired ghost must leave only the background"
    );
}

/// Fading views painted before the one under test, each a layer of its own.
const OTHER_FADES: usize = 16;

/// [`OTHER_FADES`] small views keyed `other-N`, positioned out of the sampled
/// areas. Paint them before a view under test and fade them with
/// [`fade_others`].
fn other_fades() -> impl Iterator<Item = View> {
    (0..OTHER_FADES).map(|i| {
        View::new().key(format!("other-{i}")).style(
            Style::new()
                .position(lumina::api::Position::Absolute)
                .left(i as f32 * 8.0)
                .top(TEST_HEIGHT as f32 - 6.0)
                .width(4.0)
                .height(4.0)
                .background(Color::WHITE),
        )
    })
}

fn fade_others(tree: &mut ViewTree) {
    for i in 0..OTHER_FADES {
        assert!(tree.set_node_transform_by_key(
            &format!("other-{i}"),
            lumina::layout::NodeTransform {
                opacity: 0.5,
                ..Default::default()
            },
        ));
    }
}

/// A card with two overlapping translucent children — the case where group
/// opacity (flatten, then fade) and per-quad premultiply provably differ.
fn overlap_scene(with_card: bool) -> ViewTree {
    overlap_tree(overlap_root(with_card, false))
}

fn overlap_tree(root: View) -> ViewTree {
    let mut tree = ViewTree::new(root).expect("Failed to create tree");
    tree.compute_layout(TEST_WIDTH as f32, TEST_HEIGHT as f32)
        .expect("Layout failed");
    tree
}

/// The overlap scene's root, optionally with [`other_fades`] painted before
/// the card.
fn overlap_root(with_card: bool, with_others: bool) -> View {
    let mut root = View::new().style(
        Style::new()
            .width(TEST_WIDTH as f32)
            .height(TEST_HEIGHT as f32),
    );
    if with_others {
        root = root.children(other_fades());
    }
    if with_card {
        let child = |dx: f32| {
            View::new().with_style(move |mut s| {
                s.width = 160.0.into();
                s.height = 120.0.into();
                s.background = lumina::api::Color::linear(0.85, 0.10, 0.10, 0.5);
                s.translation = [dx, 0.0];
                s
            })
        };
        root = root.child(
            View::new()
                .key("card")
                .style(Style::new().width(400.0).height(300.0))
                // Two 160-wide children at the same flex slot, the second
                // shifted left so they overlap across x 80..160.
                .children([child(0.0), child(-80.0)]),
        );
    }
    root
}

/// Sample inside the overlap region (x 80..160, y 0..120).
fn sample_overlap(pixels: &[u8]) -> [u8; 3] {
    let idx = ((60 * TEST_WIDTH + 120) * 4) as usize;
    [pixels[idx], pixels[idx + 1], pixels[idx + 2]]
}

/// The per-quad premultiply prediction at the overlap: each child's 0.5 alpha
/// is scaled by the fade `p` and the two blend through each other.
fn premultiply_prediction(content_lin: f32, bg_lin: f32, p: f32) -> f32 {
    // content-over-bg at full opacity: 0.75·c + 0.25·bg → recover pure c.
    let c = (content_lin - 0.25 * bg_lin) / 0.75;
    let a = 0.5 * p;
    let first = a * c + (1.0 - a) * bg_lin;
    a * c + (1.0 - a) * first
}

#[test]
#[ignore = "requires GPU backend"]
fn presence_fade_flattens_overlapping_translucency() {
    const FADE: f32 = 0.5;
    let bg = wgpu::Color {
        r: 0.15,
        g: 0.30,
        b: 0.05,
        a: 1.0,
    };
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let bg_px = sample_overlap(
        &ctx.render_clipped_view_tree(&overlap_scene(false), bg)
            .unwrap(),
    );
    let mut tree = overlap_scene(true);
    let content_px = sample_overlap(&ctx.render_clipped_view_tree(&tree, bg).unwrap());
    assert_ne!(content_px, bg_px, "sample point must land in the overlap");

    tree.set_node_transform_by_key(
        "card",
        lumina::layout::NodeTransform {
            opacity: FADE,
            ..Default::default()
        },
    );
    let faded_px = sample_overlap(&ctx.render_clipped_view_tree(&tree, bg).unwrap());

    let lin = |px: [u8; 3], ch: usize| srgb_to_linear(px[ch]);
    for ch in 0..3 {
        // Group opacity: fading the flattened card is a straight lerp between
        // the background and the full-opacity composition.
        let group = FADE * lin(content_px, ch) + (1.0 - FADE) * lin(bg_px, ch);
        let premultiply = premultiply_prediction(lin(content_px, ch), lin(bg_px, ch), FADE);
        let actual = lin(faded_px, ch);
        assert!(
            (actual - group).abs() < 0.015,
            "channel {ch}: expected group blend {group}, got {actual} (premultiply would be {premultiply})"
        );
    }
    // The two semantics must actually be distinguishable at this sample point,
    // or the assertions above prove nothing.
    let group_r = FADE * lin(content_px, 0) + (1.0 - FADE) * lin(bg_px, 0);
    let premultiply_r = premultiply_prediction(lin(content_px, 0), lin(bg_px, 0), FADE);
    assert!(
        (group_r - premultiply_r).abs() > 0.04,
        "test scene no longer distinguishes the two semantics"
    );
}

/// However many views fade in a frame, each flattens into a layer of its
/// own: the card painted after a crowd of fades is still the group blend.
#[test]
#[ignore = "requires GPU backend"]
fn presence_fade_flattens_behind_a_crowd_of_fades() {
    const FADE: f32 = 0.5;
    let bg = wgpu::Color {
        r: 0.15,
        g: 0.30,
        b: 0.05,
        a: 1.0,
    };
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let bg_px = sample_overlap(
        &ctx.render_clipped_view_tree(&overlap_scene(false), bg)
            .unwrap(),
    );
    let mut tree = overlap_tree(overlap_root(true, true));
    let content_px = sample_overlap(&ctx.render_clipped_view_tree(&tree, bg).unwrap());

    fade_others(&mut tree);
    tree.set_node_transform_by_key(
        "card",
        lumina::layout::NodeTransform {
            opacity: FADE,
            ..Default::default()
        },
    );
    let faded_px = sample_overlap(&ctx.render_clipped_view_tree(&tree, bg).unwrap());

    let lin = |px: [u8; 3], ch: usize| srgb_to_linear(px[ch]);
    for ch in 0..3 {
        let group = FADE * lin(content_px, ch) + (1.0 - FADE) * lin(bg_px, ch);
        let premultiply = premultiply_prediction(lin(content_px, ch), lin(bg_px, ch), FADE);
        let actual = lin(faded_px, ch);
        assert!(
            (actual - group).abs() < 0.015,
            "channel {ch}: expected group blend {group}, got {actual} (premultiply would be {premultiply})"
        );
    }
}

/// A card whose only border is its left edge — the edges disagree, so it is
/// drawn as a rectangle of its own rather than the SDF annulus — inside a
/// clipping root, the shape every app has. With `clips_inside`, the card
/// clips a child of its own, away from the sampled pixels: a subtree holding
/// two clips cannot flatten into one layer, so its fade premultiplies.
fn edge_border_scene(clips_inside: bool) -> ViewTree {
    let card = View::new().key("card").style(
        Style::new()
            .width(160.0)
            .height(120.0)
            .background(Color::linear(0.10, 0.10, 0.10, 1.0))
            .border_left(16.0, Color::WHITE)
            .overflow(lumina::Overflow::Hidden),
    );
    let card = if clips_inside {
        card.child(
            View::new().style(
                Style::new()
                    .position(lumina::api::Position::Absolute)
                    .left(140.0)
                    .top(100.0)
                    .width(40.0)
                    .height(40.0)
                    .background(Color::WHITE),
            ),
        )
    } else {
        card
    };
    let root = View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .overflow(lumina::Overflow::Hidden),
        )
        .child(card);
    let mut tree = ViewTree::new(root).expect("Failed to create tree");
    tree.compute_layout(TEST_WIDTH as f32, TEST_HEIGHT as f32)
        .expect("Layout failed");
    tree
}

/// A fading box's per-edge border fades with it on both routes: as one layer,
/// and premultiplied when the box clips a child.
///
/// In the layer, border and fill are one opaque surface, so the border pixel
/// is `F·border + (1−F)·bg`. Premultiplied, the border draws over the faded
/// fill: `F·border + (1−F)·(F·fill + (1−F)·bg)`. An edge drawn at full
/// opacity over its faded copy reads as the border colour itself.
#[test]
#[ignore = "requires GPU backend"]
fn presence_fade_dims_a_per_edge_border_on_both_routes() {
    use lumina::layout::NodeTransform;

    const FADE: f32 = 0.25;
    let bg = wgpu::Color {
        r: 0.15,
        g: 0.30,
        b: 0.05,
        a: 1.0,
    };
    let sample = |pixels: &[u8], x: u32| -> [u8; 3] {
        let idx = ((60 * TEST_WIDTH + x) * 4) as usize;
        [pixels[idx], pixels[idx + 1], pixels[idx + 2]]
    };
    const BORDER_X: u32 = 8;
    const FILL_X: u32 = 80;

    for clips_inside in [false, true] {
        let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
        let mut ctx = pollster::block_on(HeadlessContext::new(config))
            .expect("Failed to create HeadlessContext");

        let mut tree = edge_border_scene(clips_inside);
        let opaque = ctx.render_clipped_view_tree(&tree, bg).unwrap();
        let border_px = sample(&opaque, BORDER_X);
        let fill_px = sample(&opaque, FILL_X);
        assert_ne!(
            border_px, fill_px,
            "the border sample must land on the border"
        );

        tree.set_node_transform_by_key(
            "card",
            NodeTransform {
                opacity: FADE,
                ..Default::default()
            },
        );
        let faded = ctx.render_clipped_view_tree(&tree, bg).unwrap();
        let faded_px = sample(&faded, BORDER_X);

        let bg_lin = [bg.r as f32, bg.g as f32, bg.b as f32];
        for ch in 0..3 {
            let border = srgb_to_linear(border_px[ch]);
            let beneath = if clips_inside {
                FADE * srgb_to_linear(fill_px[ch]) + (1.0 - FADE) * bg_lin[ch]
            } else {
                bg_lin[ch]
            };
            let expected = FADE * border + (1.0 - FADE) * beneath;
            let actual = srgb_to_linear(faded_px[ch]);
            assert!(
                (actual - expected).abs() < 0.015,
                "clips_inside={clips_inside}, channel {ch}: expected {expected}, got {actual}"
            );
        }
    }
}

/// Two toasts with differently-colored text, both mid-fade in one frame.
///
/// Neither toast paints a surface, and text alone has no quad group to be a
/// layer, so both premultiply — this locks that side: each toast must keep
/// its own glyphs at its own position with the fade folded into the text
/// alpha, with no cross-contamination between the two simultaneously fading
/// subtrees.
#[test]
#[ignore = "requires GPU backend"]
fn presence_two_simultaneous_text_fades_keep_their_own_content() {
    use lumina::layout::NodeTransform;

    const FADE: f32 = 0.6;
    let bg = wgpu::Color {
        r: 0.02,
        g: 0.02,
        b: 0.03,
        a: 1.0,
    };

    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Two keyed toasts under an animate_children container: 60 px and 120 px
    // tall (different RTT content sizes), "RED TOAST" in red and "BLUE TOAST"
    // in blue, both oversized so glyph pixels are easy to find.
    let toast = |key: &'static str, height: f32, label: &'static str, color: Color| {
        View::new()
            .key(key)
            .style(Style::new().height(height))
            .child(
                View::new()
                    .text(label)
                    .font_size(30.0)
                    .text_color(color)
                    .with_style(|s| s.padding(Space::Px(8.0))),
            )
    };
    let root = View::new()
        .animate_children(ChildAnimation::new())
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .column(),
        )
        .child(toast("red", 60.0, "RED TOAST", Color::srgb(1.0, 0.1, 0.1)))
        .child(toast(
            "blue",
            120.0,
            "BLUE TOAST",
            Color::srgb(0.2, 0.4, 1.0),
        ));

    let mut tree = ViewTree::new(root).expect("tree");
    {
        let measurer = ctx.compositor_mut().text_renderer_mut().unwrap();
        tree.compute_layout_with_text(TEST_WIDTH as f32, TEST_HEIGHT as f32, measurer)
            .expect("layout");
    }

    // Put both toasts mid-fade directly.
    assert!(tree.set_node_transform_by_key(
        "red",
        NodeTransform {
            opacity: FADE,
            ..Default::default()
        }
    ));
    assert!(tree.set_node_transform_by_key(
        "blue",
        NodeTransform {
            opacity: FADE,
            ..Default::default()
        }
    ));

    let pixels = ctx.render_clipped_view_tree(&tree, bg).expect("render");

    // Count red-ish / blue-ish pixels per toast's row band. Text at 60%
    // opacity over a near-black background keeps its channel dominance.
    let count_in_band = |y0: u32, y1: u32, is_match: &dyn Fn(u8, u8, u8) -> bool| {
        let mut n = 0usize;
        for y in y0..y1 {
            for x in 0..TEST_WIDTH {
                let idx = ((y * TEST_WIDTH + x) * 4) as usize;
                if is_match(pixels[idx], pixels[idx + 1], pixels[idx + 2]) {
                    n += 1;
                }
            }
        }
        n
    };
    let reddish =
        |r: u8, g: u8, b: u8| r > 90 && r > g.saturating_mul(2) && r > b.saturating_mul(2);
    let bluish = |r: u8, _g: u8, b: u8| b > 90 && b > r.saturating_mul(2);

    let red_in_red_band = count_in_band(0, 60, &reddish);
    let blue_in_red_band = count_in_band(0, 60, &bluish);
    let blue_in_blue_band = count_in_band(60, 180, &bluish);

    assert!(
        red_in_red_band > 50,
        "the red toast must render its own red glyphs (found {red_in_red_band} red pixels)"
    );
    assert!(
        blue_in_blue_band > 50,
        "the blue toast must render its own blue glyphs (found {blue_in_blue_band} blue pixels)"
    );
    assert_eq!(
        blue_in_red_band, 0,
        "the red toast's flattened layer must not contain the blue toast's glyphs"
    );
}

/// Two whole-tree RTT composites with text in one frame — the multi-pass
/// case for the shared RTT instance/text buffers and the per-pass viewport
/// uniforms.
///
/// Regression test for the deferred-write clobber: buffer writes execute
/// immediately but render passes run at submit, so a second RTT pass
/// writing the shared buffers at offset 0 (or rewriting a shared viewport
/// uniform with its own content size) corrupts the first pass — the red
/// tree's texture would show the blue tree's quads and glyphs, mis-scaled.
#[test]
#[ignore = "requires GPU backend"]
fn two_transformed_text_trees_composite_independently() {
    use lumina::layout::RenderTransform;

    let bg = wgpu::Color {
        r: 0.02,
        g: 0.02,
        b: 0.03,
        a: 1.0,
    };
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Two independent trees, each faded via a whole-tree RenderTransform
    // (opacity < 1 forces the RTT path): a red-labeled card in the top band
    // and a taller blue-labeled card in the bottom band.
    let card = |label: &'static str, text_color: Color, w: f32, h: f32| {
        View::new()
            .style(
                Style::new()
                    .width(w)
                    .height(h)
                    .background(Color::srgb(0.10, 0.10, 0.12)),
            )
            .child(
                View::new()
                    .text(label)
                    .font_size(30.0)
                    .text_color(text_color)
                    .with_style(|s| s.padding(Space::Px(8.0))),
            )
    };

    let mut red_tree =
        ViewTree::new(card("RED CARD", Color::srgb(1.0, 0.1, 0.1), 300.0, 60.0)).expect("red tree");
    let mut blue_tree = ViewTree::new(card("BLUE CARD", Color::srgb(0.2, 0.4, 1.0), 380.0, 120.0))
        .expect("blue tree");
    {
        let measurer = ctx.compositor_mut().text_renderer_mut().unwrap();
        red_tree
            .compute_layout_with_text(300.0, 60.0, measurer)
            .expect("layout red");
        blue_tree
            .compute_layout_with_text(380.0, 120.0, measurer)
            .expect("layout blue");
    }
    red_tree.set_transform(RenderTransform {
        opacity: 0.7,
        ..Default::default()
    });
    blue_tree.set_transform(RenderTransform {
        offset: (0.0, 100.0),
        opacity: 0.7,
        ..Default::default()
    });

    let pixels = ctx
        .frame(bg)
        .animated_view_tree(&red_tree)
        .animated_view_tree(&blue_tree)
        .render()
        .expect("render");

    let count_in_band = |y0: u32, y1: u32, is_match: &dyn Fn(u8, u8, u8) -> bool| {
        let mut n = 0usize;
        for y in y0..y1 {
            for x in 0..TEST_WIDTH {
                let idx = ((y * TEST_WIDTH + x) * 4) as usize;
                if is_match(pixels[idx], pixels[idx + 1], pixels[idx + 2]) {
                    n += 1;
                }
            }
        }
        n
    };
    let reddish =
        |r: u8, g: u8, b: u8| r > 90 && r > g.saturating_mul(2) && r > b.saturating_mul(2);
    let bluish = |r: u8, _g: u8, b: u8| b > 90 && b > r.saturating_mul(2);

    // Red card occupies y 0..60; blue card y 100..220.
    let red_in_red_band = count_in_band(0, 60, &reddish);
    let blue_in_red_band = count_in_band(0, 60, &bluish);
    let blue_in_blue_band = count_in_band(100, 220, &bluish);

    assert!(
        red_in_red_band > 50,
        "the red tree's texture must hold its own red glyphs (found {red_in_red_band})"
    );
    assert!(
        blue_in_blue_band > 50,
        "the blue tree's texture must hold its own blue glyphs (found {blue_in_blue_band})"
    );
    assert_eq!(
        blue_in_red_band, 0,
        "the red tree's texture must not contain the blue tree's content"
    );
}

/// A layer at a fractional position composites exactly where its content
/// would draw inline: every pixel across the box's edges is the fade's linear
/// blend of the opaque render and the background — no shift, no resampling.
/// A `NodeTransform` offset puts it there, as a view sliding in is; geometry
/// at rest sits on whole pixels.
#[test]
#[ignore = "requires GPU backend"]
fn a_fade_layer_at_a_fractional_position_matches_its_inline_render() {
    use lumina::layout::NodeTransform;

    const FADE: f32 = 0.5;
    let bg = wgpu::Color {
        r: 0.15,
        g: 0.30,
        b: 0.05,
        a: 1.0,
    };
    let root = View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .overflow(lumina::Overflow::Hidden),
        )
        .child(
            View::new().key("card").style(
                Style::new()
                    .position(lumina::api::Position::Absolute)
                    .left(20.0)
                    .top(40.0)
                    .width(100.0)
                    .height(60.0)
                    .corner_radius(lumina::Radius::Px(12.0))
                    .background(Color::srgb(0.85, 0.10, 0.10)),
            ),
        );
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(TEST_WIDTH as f32, TEST_HEIGHT as f32)
        .expect("layout");
    let row = |pixels: &[u8], y: u32| -> Vec<[u8; 3]> {
        (0..TEST_WIDTH)
            .map(|x| {
                let i = ((y * TEST_WIDTH + x) * 4) as usize;
                [pixels[i], pixels[i + 1], pixels[i + 2]]
            })
            .collect()
    };

    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");
    for dx in [0.3, 0.5, 0.7] {
        let offset = (dx, 0.4);
        tree.set_node_transform_by_key(
            "card",
            NodeTransform {
                offset,
                ..Default::default()
            },
        );
        let opaque = ctx.render_clipped_view_tree(&tree, bg).unwrap();
        tree.set_node_transform_by_key(
            "card",
            NodeTransform {
                offset,
                opacity: FADE,
                ..Default::default()
            },
        );
        let faded = ctx.render_clipped_view_tree(&tree, bg).unwrap();
        let bg_lin = [bg.r as f32, bg.g as f32, bg.b as f32];
        // One row through the straight sides, one through the corners.
        for y in [70, 42] {
            for (col, (o, f)) in row(&opaque, y).iter().zip(row(&faded, y)).enumerate() {
                for ch in 0..3 {
                    let expected = FADE * srgb_to_linear(o[ch]) + (1.0 - FADE) * bg_lin[ch];
                    let actual = srgb_to_linear(f[ch]);
                    assert!(
                        (actual - expected).abs() < 0.015,
                        "dx={dx}, row {y}, column {col}, channel {ch}: expected {expected}, got {actual}"
                    );
                }
            }
        }
    }
}
