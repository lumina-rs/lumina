//! Whole-frame output filter — pixel-level proof that `Compositor::set_output_filter`
//! grades the entire composited frame through the real render paths.
//!
//! These assertions are GPU-environment independent: they check channel
//! *relationships* (R ≈ G ≈ B after grayscale; a per-channel linear sum of ≈ 1
//! after invert) rather than exact bytes against a committed baseline — the
//! project's preferred style for new visual tests over stored-PNG goldens.
//!
//! Coverage spans both wired paths: `render_quads` exercises the non-clipped
//! family (`render_instances` → `render_with_instances`), and
//! `render_clipped_groups` exercises the clipped finalize.

use lumina::api::{Color, Filter, Quad};
use lumina::layout::ClippedQuadGroup;
use lumina::testing::CompositorTestHarness;

const W: u32 = 32;
const H: u32 = 32;
const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

/// A full-frame, saturated, asymmetric fill so colour transforms are
/// unambiguous (strong red-orange: R high, G mid-low, B low).
fn scene() -> Vec<Quad> {
    vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(Color::srgb(0.85, 0.30, 0.12)),
    ]
}

/// The same fill as a trivial (unclipped) clipped group, to drive the clipped
/// finalize path.
fn clipped_scene() -> Vec<ClippedQuadGroup> {
    vec![ClippedQuadGroup {
        filter: None,
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: None,
        quads: scene(),
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
        ..Default::default()
    }]
}

/// Centre-pixel (R, G, B) bytes of an `Rgba8UnormSrgb` readback buffer.
fn center_rgb(buf: &[u8]) -> (u8, u8, u8) {
    let idx = ((H as usize / 2) * W as usize + W as usize / 2) * 4;
    (buf[idx], buf[idx + 1], buf[idx + 2])
}

/// sRGB byte → linear [0, 1] (matches the target's decode).
fn s2l(b: u8) -> f32 {
    let c = b as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Largest minus smallest channel — a saturation proxy (0 ⇒ neutral grey).
fn spread((r, g, b): (u8, u8, u8)) -> i32 {
    let (r, g, b) = (r as i32, g as i32, b as i32);
    r.max(g).max(b) - r.min(g).min(b)
}

/// Grayscale collapses a saturated fill to neutral grey and clearing restores
/// the baseline; `invert(1)` complements each linear channel (`base + inv ≈ 1`);
/// and the clipped finalize path applies the output filter the same way.
#[test]
#[ignore = "requires GPU backend"]
fn output_filter_grades_unclipped_and_clipped_frames() {
    let mut h = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");

    // 1. Grayscale neutralizes whole frame, and clearing restores the baseline.
    assert!(h.compositor().output_filter().is_none());
    let base = center_rgb(&h.render_quads(&scene(), CLEAR).expect("render base"));
    assert!(
        spread(base) > 40,
        "baseline fill should be clearly coloured, got {base:?}"
    );

    h.compositor_mut().set_output_filter(Filter::Grayscale(1.0));
    assert!(h.compositor().output_filter().is_some());
    let grey = center_rgb(&h.render_quads(&scene(), CLEAR).expect("render grey"));
    assert!(
        spread(grey) <= 2,
        "grayscale(1) should neutralise channels (R≈G≈B), got {grey:?}"
    );
    assert!(
        spread(grey) + 30 < spread(base),
        "grayscale output should be far less saturated than the baseline"
    );

    h.compositor_mut().clear_output_filter();
    assert!(h.compositor().output_filter().is_none());
    let restored = center_rgb(&h.render_quads(&scene(), CLEAR).expect("render restored"));
    let d = |a: u8, b: u8| (a as i32 - b as i32).abs();
    assert!(
        d(restored.0, base.0) <= 2 && d(restored.1, base.1) <= 2 && d(restored.2, base.2) <= 2,
        "clearing the filter should restore the baseline: {restored:?} vs {base:?}"
    );

    // 2. `invert(1)` maps each linear channel `c → 1 - c`, so the linearised
    // base and inverted centre pixels sum to ≈ 1 per channel.
    h.compositor_mut().set_output_filter(Filter::Invert(1.0));
    let inv = center_rgb(&h.render_quads(&scene(), CLEAR).expect("render invert"));
    for (channel, b, i) in [
        ("R", base.0, inv.0),
        ("G", base.1, inv.1),
        ("B", base.2, inv.2),
    ] {
        let sum = s2l(b) + s2l(i);
        assert!(
            (sum - 1.0).abs() <= 0.03,
            "invert(1): linear {channel} of base + inverted should sum to 1, got {sum:.3} (bytes {b} + {i})"
        );
    }

    // 3. The clipped render path applies the output filter too.
    h.compositor_mut().clear_output_filter();
    let clipped_base = center_rgb(
        &h.render_clipped_groups(&clipped_scene(), CLEAR)
            .expect("render base"),
    );
    assert!(
        spread(clipped_base) > 40,
        "clipped baseline should be clearly coloured, got {clipped_base:?}"
    );

    h.compositor_mut().set_output_filter(Filter::Grayscale(1.0));
    let clipped_grey = center_rgb(
        &h.render_clipped_groups(&clipped_scene(), CLEAR)
            .expect("render grey"),
    );
    assert!(
        spread(clipped_grey) <= 2,
        "grayscale(1) on the clipped path should neutralise channels, got {clipped_grey:?}"
    );
}
