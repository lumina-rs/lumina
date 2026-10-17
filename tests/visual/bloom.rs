//! HDR threshold bloom through the real present path: an `Rgba16Float` scene
//! resolved — bloom, then tone mapping — to sRGB by `HdrResolve`, exactly as
//! `Frame::present` does it (see `HeadlessConfig::hdr`).
//!
//! The assertions (a halo exists, decays with distance, keeps the scene's
//! symmetry and scales with its intensity; sub-threshold content is untouched
//! byte for byte; the tone curve lands where ACES puts it) are
//! GPU-environment independent. The look goes to review
//! (`lumina::testing::capture`).

use crate::common::frame::Frame;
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

/// The default tone curve, ACES filmic (Narkowicz 2015), on one channel.
fn aces(x: f32) -> f32 {
    ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0)
}

/// The scene value [`aces`] maps to `y`, found by bisection: the curve rises
/// monotonically from 0 and nears 1 by a scene value of 16.
fn aces_inverse(y: f32) -> f32 {
    let (mut low, mut high) = (0.0_f32, 16.0_f32);
    for _ in 0..40 {
        let mid = (low + high) / 2.0;
        if aces(mid) < y {
            low = mid;
        } else {
            high = mid;
        }
    }
    (low + high) / 2.0
}

/// Whether pixel `(x, y)` lies inside [`emitter`]'s quad.
fn in_emitter(x: u32, y: u32) -> bool {
    (56..72).contains(&x) && (56..72).contains(&y)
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

/// A halo appears around an HDR emitter, decays with distance, keeps the
/// scene's symmetry and grows in proportion to the intensity; without bloom
/// the emitter is ACES's 4.0 on a black field.
#[test]
#[ignore = "requires GPU backend"]
fn halo_surrounds_an_hdr_emitter_and_decays_radially() {
    let mut harness = hdr_harness(W, H);
    let off = Frame::new(
        harness.render_quads(&emitter(), BLACK).expect("render"),
        W,
        H,
    );
    off.assert_stores(1, "the emitter without bloom", |x, y| {
        Some([if in_emitter(x, y) { aces(4.0) } else { 0.0 }; 3])
    });

    let mut render_at = |intensity: f32| {
        set_bloom(
            &mut harness,
            Some(BloomConfig {
                intensity,
                ..Default::default()
            }),
        );
        Frame::new(
            harness.render_quads(&emitter(), BLACK).expect("render"),
            W,
            H,
        )
    };
    let frame = render_at(0.3);
    frame.capture("bloom/halo");
    let on = &frame.pixels;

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

    // The emitter is centred and square, so the frame is its own mirror image
    // both ways and its own transpose; a level may round differently between
    // mirrored sums.
    for (name, image_of) in [
        (
            "left to right",
            (|x, y| (W - 1 - x, y)) as fn(u32, u32) -> (u32, u32),
        ),
        ("top to bottom", |x, y| (x, H - 1 - y)),
        ("a transpose", |x, y| (y, x)),
    ] {
        frame.assert_stores(1, &format!("the halo mirrored {name}"), |x, y| {
            let (mx, my) = image_of(x, y);
            Some(frame.linear(mx, my))
        });
    }

    // The glow is added to the scene before tone mapping, so on the black
    // field ACES's inverse reads back intensity × glow: doubling the intensity
    // doubles it. Summed over the field, the 8-bit rounding of each pixel
    // averages out to well under the 1 % allowed.
    let doubled = render_at(0.6);
    let glow = |frame: &Frame| -> f32 {
        frame
            .coordinates()
            .filter(|&(x, y)| !in_emitter(x, y))
            .map(|(x, y)| aces_inverse(frame.linear(x, y)[0]))
            .sum()
    };
    let ratio = glow(&doubled) / glow(&frame);
    assert!(
        (ratio - 2.0).abs() < 0.02,
        "doubling the intensity should double the glow on the field: it grew {ratio:.3}×"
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
/// surroundings and veils the glyphs — lifts them well above their own colour
/// — which stay legible on it.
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
    let mut render = |bloom: Option<BloomConfig>| {
        set_bloom(&mut harness, bloom);
        harness
            .compositor_mut()
            .text("GLOW")
            .at(42.0, 54.0)
            .size(20.0)
            .color(Color::linear(0.02, 0.02, 0.03, 1.0))
            .queue();
        harness.render_quads(&scene, BLACK).expect("render")
    };
    let unveiled = render(None);
    let pixels = render(Some(BloomConfig {
        intensity: 0.25,
        ..Default::default()
    }));
    Frame::new(pixels.clone(), W, H).capture("bloom/text_over_glow");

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
    let darkest_glyph = |pixels: &[u8]| {
        (56..70)
            .flat_map(|y| (44..92).map(move |x| brightness(pixels, x, y)))
            .min()
            .unwrap_or(element)
    };
    let (veiled, bare) = (darkest_glyph(&pixels), darkest_glyph(&unveiled));
    assert!(
        veiled > bare + 150,
        "the glow should veil the glyphs, lifting them well above their own colour: \
         {veiled} with bloom, {bare} without"
    );
    assert!(
        veiled + 90 < element,
        "the text must be legible on the element: glyph {veiled} vs element {element}"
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
