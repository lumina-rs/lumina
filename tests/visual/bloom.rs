//! HDR threshold bloom through the real present path: an `Rgba16Float` scene
//! resolved — bloom, then tone mapping — to sRGB by `HdrResolve`, exactly as
//! `Frame::present` does it (see `HeadlessConfig::hdr`).
//!
//! The relationship assertions (a halo exists, decays with distance, is
//! centred; sub-threshold content is untouched byte for byte) are
//! GPU-environment independent. The two stored goldens pin the look.

use lumina::api::{BloomConfig, Color, DisplayTarget, HdrConfig, Quad};
use lumina::backend::headless::HeadlessConfig;
use lumina::backend::{HdrResolve, RenderTarget};
use lumina::testing::CompositorTestHarness;

const W: u32 = 128;
const H: u32 = 128;
const BLACK: wgpu::Color = wgpu::Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

/// An HDR harness: `Rgba16Float` scene, sRGB readback through `HdrResolve`.
fn hdr_harness(width: u32, height: u32) -> CompositorTestHarness {
    pollster::block_on(CompositorTestHarness::with_config_and_text(
        HeadlessConfig::new(width, height).hdr(),
        "tests/golden",
    ))
    .expect("HDR headless harness")
}

fn set_bloom(harness: &mut CompositorTestHarness, config: Option<BloomConfig>) {
    let resolve = harness
        .context_mut()
        .hdr_resolve_mut()
        .expect("harness was built with HeadlessConfig::hdr");
    match config {
        Some(config) => resolve.set_bloom_config(config),
        None => resolve.clear_bloom_config(),
    }
}

fn chain_depth(harness: &mut CompositorTestHarness) -> u32 {
    harness
        .context_mut()
        .hdr_resolve_mut()
        .expect("harness was built with HeadlessConfig::hdr")
        .bloom_chain_depth()
}

fn rgb(pixels: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * W + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2]]
}

fn brightness(pixels: &[u8], x: u32, y: u32) -> u32 {
    rgb(pixels, x, y).iter().map(|&c| c as u32).sum()
}

/// A 16 px emitter at 4x SDR white in the middle of a black field.
fn emitter() -> Vec<Quad> {
    vec![
        Quad::new()
            .at(56.0, 56.0)
            .size(16.0, 16.0)
            .color(Color::linear(4.0, 4.0, 4.0, 1.0)),
    ]
}

/// A halo appears around an HDR emitter, decays with distance, and is
/// centred on it; without bloom the same field is black.
#[test]
#[ignore = "requires GPU backend"]
fn halo_surrounds_an_hdr_emitter_and_decays_radially() {
    let mut harness = hdr_harness(W, H);
    let off = harness.render_quads(&emitter(), BLACK).expect("render");
    assert_eq!(rgb(&off, 76, 64), [0, 0, 0], "no bloom: field stays black");

    set_bloom(
        &mut harness,
        Some(BloomConfig {
            intensity: 0.3,
            ..Default::default()
        }),
    );
    let on = harness.render_quads(&emitter(), BLACK).expect("render");

    let ring: Vec<u32> = [74, 80, 88, 104, 124]
        .iter()
        .map(|&x| brightness(&on, x, 64))
        .collect();
    assert!(
        ring[0] > 30,
        "halo present just outside the emitter: {ring:?}"
    );
    for pair in ring.windows(2) {
        assert!(pair[1] <= pair[0], "halo decays outward: {ring:?}");
    }
    assert!(
        ring[4] < ring[0] / 4,
        "halo has faded well before the edge: {ring:?}"
    );

    for d in [4u32, 12, 24] {
        let (l, r) = (brightness(&on, 55 - d, 64), brightness(&on, 72 + d, 64));
        let (u, b) = (brightness(&on, 64, 55 - d), brightness(&on, 64, 72 + d));
        let spread = [l, r, u, b].iter().max().unwrap() - [l, r, u, b].iter().min().unwrap();
        assert!(spread <= 6, "halo centred at distance {d}: {l} {r} {u} {b}");
    }

    let golden = harness.compare_golden("bloom/halo", &on).expect("golden");
    assert!(
        golden.matches,
        "bloom/halo: {} differing pixels ({:.2}%)",
        golden.differing_pixels,
        golden.diff_percentage()
    );
}

/// Content that never crosses the knee is left byte-for-byte alone: the
/// zero-leak invariant that makes bloom safe to leave on.
#[test]
#[ignore = "requires GPU backend"]
fn sub_threshold_scene_is_byte_identical_with_bloom_on() {
    let scene = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(Color::linear(0.05, 0.05, 0.08, 1.0)),
        Quad::new()
            .at(16.0, 16.0)
            .size(48.0, 48.0)
            .color(Color::linear(0.4, 0.2, 0.1, 1.0))
            .corner_radius(8.0),
        Quad::new()
            .at(72.0, 40.0)
            .size(40.0, 72.0)
            .color(Color::linear(0.5, 0.5, 0.5, 1.0)),
    ];
    let mut harness = hdr_harness(W, H);
    let queue_text = |harness: &mut CompositorTestHarness| {
        harness
            .compositor_mut()
            .text("SDR only")
            .at(12.0, 90.0)
            .size(16.0)
            .color(Color::linear(0.5, 0.5, 0.5, 1.0))
            .queue();
    };

    queue_text(&mut harness);
    let off = harness.render_quads(&scene, BLACK).expect("render");
    set_bloom(&mut harness, Some(BloomConfig::default()));
    queue_text(&mut harness);
    let on = harness.render_quads(&scene, BLACK).expect("render");

    assert!(
        brightness(&off, 20, 96) > 0 || brightness(&off, 30, 96) > 0,
        "the text must be visible in the fixture"
    );
    assert_eq!(chain_depth(&mut harness), 4, "bloom ran over the frame");
    assert!(off == on, "bloom leaked into a sub-threshold scene");
}

/// Text on a glowing element: the glow spills past the element onto the
/// surroundings and veils the glyphs, which stay legible on it.
#[test]
#[ignore = "requires GPU backend"]
fn text_over_a_glowing_element() {
    let scene = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(Color::linear(0.02, 0.02, 0.03, 1.0)),
        Quad::new()
            .at(32.0, 44.0)
            .size(64.0, 40.0)
            .color(Color::linear(3.0, 2.0, 0.5, 1.0))
            .corner_radius(6.0),
    ];
    let mut harness = hdr_harness(W, H);
    set_bloom(
        &mut harness,
        Some(BloomConfig {
            intensity: 0.25,
            ..Default::default()
        }),
    );
    harness
        .compositor_mut()
        .text("GLOW")
        .at(42.0, 54.0)
        .size(20.0)
        .color(Color::linear(0.02, 0.02, 0.03, 1.0))
        .queue();
    let pixels = harness.render_quads(&scene, BLACK).expect("render");

    let field = brightness(&pixels, 4, 4);
    assert!(
        brightness(&pixels, 104, 64) > field + 20,
        "halo past the element's edge"
    );
    assert!(
        brightness(&pixels, 64, 30) > field + 20,
        "halo above the element"
    );

    // The glow veils the glyphs (they sit under the element's own bloom),
    // so legibility is a clear step down from the element, not black text.
    let element = brightness(&pixels, 36, 48);
    let pixels_ref = &pixels;
    let darkest_glyph = (56..70)
        .flat_map(|y| (44..92).map(move |x| brightness(pixels_ref, x, y)))
        .min()
        .unwrap_or(element);
    assert!(
        darkest_glyph + 90 < element,
        "the text must be legible on the element: glyph {darkest_glyph} vs element {element}"
    );

    let golden = harness
        .compare_golden("bloom/text_over_glow", &pixels)
        .expect("golden");
    assert!(
        golden.matches,
        "bloom/text_over_glow: {} differing pixels ({:.2}%)",
        golden.differing_pixels,
        golden.diff_percentage()
    );
}

/// Intensity zero adds nothing: the bytes equal bloom-off exactly.
#[test]
#[ignore = "requires GPU backend"]
fn zero_intensity_equals_off() {
    let mut harness = hdr_harness(W, H);
    let off = harness.render_quads(&emitter(), BLACK).expect("render");
    set_bloom(
        &mut harness,
        Some(BloomConfig {
            intensity: 0.0,
            ..Default::default()
        }),
    );
    let zero = harness.render_quads(&emitter(), BLACK).expect("render");
    assert_eq!(chain_depth(&mut harness), 4, "the chain still ran");
    assert!(off == zero);
}

/// The chain is as deep as the viewport allows, capped by the config, and
/// gone once bloom is cleared.
#[test]
#[ignore = "requires GPU backend"]
fn chain_depth_follows_the_viewport_and_the_cap() {
    let mut harness = hdr_harness(W, H);
    assert_eq!(chain_depth(&mut harness), 0, "no bloom, no chain");

    set_bloom(&mut harness, Some(BloomConfig::default()));
    harness.render_quads(&emitter(), BLACK).expect("render");
    assert_eq!(
        chain_depth(&mut harness),
        4,
        "128 px: mips of 64, 32, 16, 8"
    );

    set_bloom(
        &mut harness,
        Some(BloomConfig {
            max_mip_levels: 2,
            ..Default::default()
        }),
    );
    harness.render_quads(&emitter(), BLACK).expect("render");
    assert_eq!(chain_depth(&mut harness), 2, "capped by the config");

    set_bloom(&mut harness, None);
    harness.render_quads(&emitter(), BLACK).expect("render");
    assert_eq!(chain_depth(&mut harness), 0, "cleared");

    let mut tiny = hdr_harness(12, 12);
    set_bloom(&mut tiny, Some(BloomConfig::default()));
    tiny.render_quads(&[], BLACK).expect("render");
    assert_eq!(chain_depth(&mut tiny), 0, "too small for a single 8 px mip");
}

/// A resized scene gets a chain rebuilt to its new size on the next encode.
#[test]
#[ignore = "requires GPU backend"]
fn chain_rebuilds_when_the_scene_is_resized() {
    let harness = hdr_harness(W, H);
    let device = harness.context().device();
    let scene_of = |w: u32, h: u32| {
        RenderTarget::new(
            device,
            w,
            h,
            wgpu::TextureFormat::Rgba16Float,
            Some("scene"),
        )
        .expect("scene target")
    };
    let display = RenderTarget::new(
        device,
        W,
        H,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        Some("display"),
    )
    .expect("display target");
    let mut resolve = HdrResolve::new(
        device,
        display.format,
        DisplayTarget::sdr(),
        HdrConfig::default(),
    );
    resolve.set_bloom_config(BloomConfig::default());

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    resolve
        .encode(&mut encoder, device, &scene_of(64, 64), &display.view)
        .expect("bloom chain");
    assert_eq!(resolve.bloom_chain_depth(), 3, "64 px: mips of 32, 16, 8");
    resolve
        .encode(&mut encoder, device, &scene_of(256, 256), &display.view)
        .expect("bloom chain");
    assert_eq!(resolve.bloom_chain_depth(), 5, "256 px: capped at five");
    resolve
        .encode(&mut encoder, device, &scene_of(256, 12), &display.view)
        .expect("bloom chain");
    assert_eq!(resolve.bloom_chain_depth(), 0, "the short side rules");
    harness.context().queue().submit([encoder.finish()]);
}
