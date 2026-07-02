//! Pixel-level tests for presence exit-ghost rendering.
//!
//! The unit tests in `layout/presence.rs` and `view_tree_tests.rs` assert the
//! scene data (quads, alpha, clips); these assert the ghost actually reaches
//! pixels through the clipped-scene compositor path with the correct
//! premultiplied fade blend — `content·p + bg·(1−p)` in linear space, where
//! `p` is the exit spring's progress.

use lumina::api::{ChildAnimation, Color, Style, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{InteractionContext, ViewTree};

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 300;

/// A full-viewport `animate_children` container, optionally holding one keyed,
/// solid, centered box — no text, no corner radius, so the box interior is a
/// clean pixel to sample.
fn container(with_box: bool) -> View {
    let mut container = View::new()
        .animate_children(ChildAnimation::new()) // fade enter/exit
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .center(),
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

fn scene(with_box: bool) -> ViewTree {
    let mut tree = ViewTree::new(container(with_box)).expect("Failed to create tree");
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
/// mid-exit, and leave nothing behind once expired.
#[test]
#[ignore = "requires GPU backend"]
fn presence_exit_ghost_fades_with_exact_linear_blend() {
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
    let mut tree = scene(true);
    let state = InteractionContext::new();
    // Warm the scene-fragment cache — exit capture freezes from it.
    let _ = tree.generate_clipped_scene(&state, 0.0);
    let content_px = sample_center(&ctx.render_clipped_view_tree(&tree, bg).unwrap());
    let bg_px = sample_center(&ctx.render_clipped_view_tree(&scene(false), bg).unwrap());
    assert_ne!(content_px, bg_px, "sample point must land inside the box");

    // Remove the box: the freshly captured ghost (progress 1.0) must replay
    // the last live frame pixel-for-pixel.
    tree.set_root(container(false)).expect("set_root failed");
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
            "channel {ch}: expected linear {expected} for blend factor {p}, got {actual}"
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

/// A card with two overlapping translucent children — the case where group
/// opacity (flatten, then fade) and per-quad premultiply provably differ.
fn overlap_scene(with_card: bool) -> ViewTree {
    let mut root = View::new().style(
        Style::new()
            .width(TEST_WIDTH as f32)
            .height(TEST_HEIGHT as f32),
    );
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
    let mut tree = ViewTree::new(root).expect("Failed to create tree");
    tree.compute_layout(TEST_WIDTH as f32, TEST_HEIGHT as f32)
        .expect("Layout failed");
    tree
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

#[test]
#[ignore = "requires GPU backend"]
fn presence_fade_falls_back_to_premultiply_past_pool_cap() {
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

    // Exhaust the pool: every fade layer must fall back to premultiply.
    ctx.compositor_mut().set_max_view_tree_targets(0);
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
        let premultiply = premultiply_prediction(lin(content_px, ch), lin(bg_px, ch), FADE);
        let actual = lin(faded_px, ch);
        assert!(
            (actual - premultiply).abs() < 0.015,
            "channel {ch}: expected premultiply fallback {premultiply}, got {actual}"
        );
    }
}
