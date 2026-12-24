//! Display P3 wide-gamut SDR output through the real resolve path: an
//! `Rgba16Float` linear extended-sRGB scene resolved into Display P3 primaries
//! (`HeadlessConfig::display_p3`, `GamutResolvePipeline`, `Renderer::new_headless`,
//! and under `hdr`, `HdrResolve` with `DisplayEncoding::DisplayP3`).
//!
//! Because Display P3 uses wider primaries than sRGB under the same sRGB
//! transfer function and D65 white point:
//! - sRGB red (`Color::rgb(255, 0, 0)`) must land at Display P3 bytes
//!   `(234, 51, 35)` (color-managed, never oversaturated);
//! - pure Display P3 red (`Color::display_p3(1.0, 0.0, 0.0)`) must land at
//!   Display P3 bytes `(255, 0, 0)` (unclipped wide gamut);
//! - D65 neutrals (`BLACK`, mid-gray, `WHITE`) stay invariant;
//! - Oklab gradients between Display P3 stops keep full P3 saturation;
//! - `Renderer::new_headless` with `ColorGamut::DisplayP3` produces an
//!   sRGB-accurate `Screenshot` (sRGB red round-trips back to `(255, 0, 0)`).

use lumina::api::{Color, ColorGamut, Quad};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::backend::pipelines::{GamutOutputEncoding, GamutResolveParams, GamutResolvePipeline};
use lumina::backend::render_targets::RenderTarget;
use lumina::backend::{Gradient, Renderer, RendererConfig};
use lumina::math::color_gamut::encode_display_p3;
use lumina::testing::{CompositorTestHarness, capture};

const W: u32 = 192;
const H: u32 = 96;
const BLACK: wgpu::Color = wgpu::Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

fn p3_harness() -> CompositorTestHarness {
    pollster::block_on(CompositorTestHarness::with_config(
        HeadlessConfig::new(W, H).display_p3(),
    ))
    .expect("Display P3 headless harness")
}

fn rgb(pixels: &[u8], w: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * w + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2]]
}

fn assert_rgb_near(got: [u8; 3], want: [u8; 3], tol: i32, what: &str) {
    for (c, (g, w)) in got.into_iter().zip(want).enumerate() {
        assert!(
            (i32::from(g) - i32::from(w)).abs() <= tol,
            "{what} channel {c}: expected {want:?} (±{tol}), got {got:?}"
        );
    }
}

/// Top row: sRGB R/G/B + neutral white/mid-gray.
/// Bottom row: Display P3 R/G/B + P3 cyan/orange.
#[test]
#[ignore = "requires GPU backend"]
fn display_p3_preserves_srgb_accuracy_and_wide_gamut_primaries() {
    let mut harness = p3_harness();

    let top = [
        Color::rgb(255, 0, 0),
        Color::rgb(0, 255, 0),
        Color::rgb(0, 0, 255),
        Color::rgb(128, 128, 128),
        Color::WHITE,
    ];
    let bottom = [
        Color::display_p3(1.0, 0.0, 0.0),
        Color::display_p3(0.0, 1.0, 0.0),
        Color::display_p3(0.0, 0.0, 1.0),
        Color::display_p3(0.0, 1.0, 1.0),
        Color::display_p3(1.0, 0.5, 0.0),
    ];

    let mut quads = Vec::new();
    for (i, &c) in top.iter().enumerate() {
        quads.push(
            Quad::new()
                .at(8.0 + i as f32 * 36.0, 8.0)
                .size(28.0, 34.0)
                .color(c),
        );
    }
    for (i, &c) in bottom.iter().enumerate() {
        quads.push(
            Quad::new()
                .at(8.0 + i as f32 * 36.0, 52.0)
                .size(28.0, 34.0)
                .color(c),
        );
    }

    let pixels = harness.render_quads(&quads, BLACK).expect("render");
    capture("display_p3/primaries", &pixels, W, H).expect("capture");

    // sRGB primaries convert into interior Display P3 coordinates (never oversaturated).
    assert_rgb_near(rgb(&pixels, W, 22, 24), [234, 51, 35], 1, "sRGB red in P3");
    assert_rgb_near(
        rgb(&pixels, W, 58, 24),
        [117, 251, 76],
        1,
        "sRGB green in P3",
    );
    assert_rgb_near(rgb(&pixels, W, 94, 24), [0, 0, 245], 1, "sRGB blue in P3");
    // D65 neutrals stay invariant across the gamut matrix.
    assert_rgb_near(
        rgb(&pixels, W, 130, 24),
        [128, 128, 128],
        1,
        "neutral gray in P3",
    );
    assert_rgb_near(rgb(&pixels, W, 166, 24), [255, 255, 255], 1, "white in P3");
    assert_rgb_near(rgb(&pixels, W, 2, 2), [0, 0, 0], 1, "black in P3");

    // Pure Display P3 primaries reach the edges of the P3 cube unclipped.
    assert_rgb_near(rgb(&pixels, W, 22, 68), [255, 0, 0], 1, "P3 red");
    assert_rgb_near(rgb(&pixels, W, 58, 68), [0, 255, 0], 1, "P3 green");
    assert_rgb_near(rgb(&pixels, W, 94, 68), [0, 0, 255], 1, "P3 blue");
    assert_rgb_near(rgb(&pixels, W, 130, 68), [0, 255, 255], 1, "P3 cyan");
    assert_rgb_near(rgb(&pixels, W, 166, 68), [255, 128, 0], 1, "P3 orange");
}

/// Oklab gradients between Display P3 colors preserve full P3 saturation at
/// both stops rather than clamping `oklab_to_linear_srgb` to `[0, 1]`.
#[test]
#[ignore = "requires GPU backend"]
fn display_p3_oklab_gradient_preserves_wide_gamut_stops() {
    let mut harness = p3_harness();
    let grad_def = Gradient::linear(0.0)
        .stop(Color::display_p3(1.0, 0.0, 0.0), 0.0)
        .stop(Color::display_p3(0.0, 1.0, 0.0), 1.0)
        .in_oklab()
        .build();
    let grad_id = harness
        .context_mut()
        .compositor_mut()
        .gradients_mut()
        .expect("gradient buffer")
        .add(&grad_def);
    let quad = Quad::new()
        .at(8.0, 16.0)
        .size(176.0, 64.0)
        .advanced_gradient(grad_id);

    let pixels = harness.render_quads(&[quad], BLACK).expect("render");
    capture("display_p3/oklab_gradient", &pixels, W, H).expect("capture");

    // Left edge near t=0 must exceed sRGB red's P3 R code (234) and reach ~255
    // (1.5 px into the 176 px ramp gives a tiny linear G ≈ 0.005 that sRGB's
    // 12.92× dark slope encodes near byte 18).
    let left = rgb(&pixels, W, 9, 48);
    assert!(
        left[0] >= 250 && left[1] <= 24 && left[2] <= 5,
        "Oklab P3 red stop was clipped to sRGB: got {left:?}"
    );
    // Right edge near t=1 must reach full P3 green (~0, 255, 0), not sRGB green (117, 251, 76).
    let right = rgb(&pixels, W, 182, 48);
    assert!(
        right[1] >= 250 && right[0] <= 28 && right[2] <= 12,
        "Oklab P3 green stop was clipped to sRGB: got {right:?}"
    );
}

/// Exercises the 10-bit `DisplayP3Encoded` (`Rgb10a2Unorm`) and DX12
/// `ScRgbDisplayP3` (`Rgba16Float`) resolve paths directly on the GPU, plus
/// `PreMultiplied` alpha preservation for transparent Display P3 windows.
#[test]
#[ignore = "requires GPU backend"]
fn display_p3_encoded_10bit_scrgb_and_premultiplied_alpha() {
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(64, 32).format(wgpu::TextureFormat::Rgba16Float),
    ))
    .expect("Rgba16Float headless context");

    let p3_red = Color::display_p3(1.0, 0.0, 0.0);
    let srgb_red = Color::rgb(255, 0, 0);
    let translucent_p3 = Color::display_p3_alpha(1.0, 0.0, 0.0, 0.5);

    let quads = [
        Quad::new().at(0.0, 0.0).size(20.0, 32.0).color(p3_red),
        Quad::new().at(22.0, 0.0).size(20.0, 32.0).color(srgb_red),
        Quad::new()
            .at(44.0, 0.0)
            .size(20.0, 32.0)
            .color(translucent_p3),
    ];
    let instances: Vec<_> = quads
        .iter()
        .map(|q| q.clone().to_instance(ctx.compositor_mut()))
        .collect();
    ctx.render(&instances, wgpu::Color::TRANSPARENT)
        .expect("render scene");

    let device = ctx.device().clone();
    let queue = ctx.queue().clone();
    let scene_view = &ctx.render_target().view;

    // 1. 10-bit DisplayP3Encoded (Rgb10a2Unorm — opaque Metal/Vulkan path)
    let target_10 = RenderTarget::new(
        &device,
        64,
        32,
        wgpu::TextureFormat::Rgb10a2Unorm,
        Some("P3 10-bit Target"),
    )
    .expect("10-bit target");
    let resolve_10 = GamutResolvePipeline::new(&device, wgpu::TextureFormat::Rgb10a2Unorm);
    let readback_10 =
        lumina::backend::TextureReadback::new(&device, 64, 32).expect("readback 10-bit");
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    resolve_10.encode(
        &mut encoder,
        &device,
        &GamutResolveParams {
            source: scene_view,
            target: &target_10.view,
            encoding: GamutOutputEncoding::DisplayP3Encoded,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
        },
    );
    readback_10.copy_texture_to_buffer(&mut encoder, &target_10.texture);
    queue.submit(std::iter::once(encoder.finish()));
    let raw_10 = readback_10
        .read_pixels_blocking(&device)
        .expect("read 10-bit");
    let unpack = |x: u32, y: u32| {
        let i = ((y * 64 + x) * 4) as usize;
        let packed = u32::from_le_bytes([raw_10[i], raw_10[i + 1], raw_10[i + 2], raw_10[i + 3]]);
        [
            (packed & 0x3ff) as f32 / 1023.0,
            ((packed >> 10) & 0x3ff) as f32 / 1023.0,
            ((packed >> 20) & 0x3ff) as f32 / 1023.0,
        ]
    };
    let p3_10 = unpack(10, 16);
    assert!(
        (p3_10[0] - 1.0).abs() < 0.005 && p3_10[1] < 0.005 && p3_10[2] < 0.005,
        "10-bit P3 red should be (1, 0, 0), got {p3_10:?}"
    );
    let srgb_10 = unpack(32, 16);
    let want_srgb_in_p3 = encode_display_p3([1.0, 0.0, 0.0]);
    for c in 0..3 {
        assert!(
            (srgb_10[c] - want_srgb_in_p3[c]).abs() < 0.005,
            "10-bit sRGB red in P3 channel {c}: expected {}, got {}",
            want_srgb_in_p3[c],
            srgb_10[c]
        );
    }

    // 2. DX12 ScRgbDisplayP3 (Rgba16Float — extended linear sRGB clamped to P3 cube)
    let target_f16 = RenderTarget::new(
        &device,
        64,
        32,
        wgpu::TextureFormat::Rgba16Float,
        Some("P3 scRGB Target"),
    )
    .expect("fp16 target");
    let resolve_f16 = GamutResolvePipeline::new(&device, wgpu::TextureFormat::Rgba16Float);
    let readback_f16 = lumina::backend::TextureReadback::with_bytes_per_pixel(&device, 64, 32, 8)
        .expect("readback fp16");
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    resolve_f16.encode(
        &mut encoder,
        &device,
        &GamutResolveParams {
            source: scene_view,
            target: &target_f16.view,
            encoding: GamutOutputEncoding::ScRgbDisplayP3,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
        },
    );
    readback_f16.copy_texture_to_buffer(&mut encoder, &target_f16.texture);
    queue.submit(std::iter::once(encoder.finish()));
    let raw_f16 = readback_f16
        .read_pixels_blocking(&device)
        .expect("read fp16");
    let read_f16 = |x: u32, y: u32| {
        let i = ((y * 64 + x) * 8) as usize;
        [
            half::f16::from_le_bytes([raw_f16[i], raw_f16[i + 1]]).to_f32(),
            half::f16::from_le_bytes([raw_f16[i + 2], raw_f16[i + 3]]).to_f32(),
            half::f16::from_le_bytes([raw_f16[i + 4], raw_f16[i + 5]]).to_f32(),
        ]
    };
    let scrgb_p3_red = read_f16(10, 16);
    assert!(
        scrgb_p3_red[0] > 1.20 && scrgb_p3_red[1] < -0.03 && scrgb_p3_red[2] < -0.01,
        "DX12 scRGB Display P3 red must keep extended linear sRGB coords: got {scrgb_p3_red:?}"
    );
    let scrgb_srgb_red = read_f16(32, 16);
    assert!(
        (scrgb_srgb_red[0] - 1.0).abs() < 0.01
            && scrgb_srgb_red[1].abs() < 0.01
            && scrgb_srgb_red[2].abs() < 0.01,
        "DX12 scRGB sRGB red must stay (1, 0, 0): got {scrgb_srgb_red:?}"
    );

    // 3. Transparent PreMultiplied 8-bit Display P3 preserves true P3 chromaticity.
    let target_pm = RenderTarget::new(
        &device,
        64,
        32,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        Some("P3 Premult Target"),
    )
    .expect("premult target");
    let resolve_pm = GamutResolvePipeline::new(&device, wgpu::TextureFormat::Rgba8UnormSrgb);
    let readback_pm =
        lumina::backend::TextureReadback::new(&device, 64, 32).expect("readback premult");
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    resolve_pm.encode(
        &mut encoder,
        &device,
        &GamutResolveParams {
            source: scene_view,
            target: &target_pm.view,
            encoding: GamutOutputEncoding::DisplayP3Linear,
            alpha_mode: wgpu::CompositeAlphaMode::PreMultiplied,
        },
    );
    readback_pm.copy_texture_to_buffer(&mut encoder, &target_pm.texture);
    queue.submit(std::iter::once(encoder.finish()));
    let raw_pm = readback_pm
        .read_pixels_blocking(&device)
        .expect("read premult");
    let i = ((16 * 64 + 54) * 4) as usize;
    // Linear P3 (1, 0, 0) * 0.5 alpha = linear (0.5, 0, 0) → sRGB-encoded (188, 0, 0, 128).
    assert_rgb_near(
        [raw_pm[i], raw_pm[i + 1], raw_pm[i + 2]],
        [188, 0, 0],
        2,
        "premult P3 red",
    );
    assert!(
        (i32::from(raw_pm[i + 3]) - 128).abs() <= 1,
        "alpha: {}",
        raw_pm[i + 3]
    );
}

/// End-to-end `Renderer::new_headless` with `ColorGamut::DisplayP3`: verifies
/// active gamut reporting, surface color space, and color-accurate sRGB
/// `Screenshot` readback (decoding Display P3 swapchain pixels back to sRGB).
#[test]
#[ignore = "requires GPU backend"]
fn renderer_headless_display_p3_screenshot_decodes_back_to_srgb() {
    let mut renderer = pollster::block_on(Renderer::new_headless(
        96,
        48,
        1.0,
        RendererConfig::default().with_color_gamut(ColorGamut::DisplayP3),
    ))
    .expect("headless Display P3 renderer");

    assert_eq!(renderer.active_color_gamut(), ColorGamut::DisplayP3);
    assert_eq!(
        renderer.surface_color_space(),
        wgpu::SurfaceColorSpace::DisplayP3
    );

    let quads = [
        Quad::new()
            .at(8.0, 8.0)
            .size(32.0, 32.0)
            .color(Color::rgb(255, 0, 0)),
        Quad::new()
            .at(56.0, 8.0)
            .size(32.0, 32.0)
            .color(Color::rgb(0, 255, 0)),
    ];

    renderer.request_screenshot();
    renderer
        .frame(BLACK, 0.0)
        .expect("begin frame")
        .quads(&quads)
        .present()
        .expect("present");

    let shot = renderer
        .take_screenshot()
        .expect("screenshot ready")
        .expect("screenshot ok");
    assert_eq!((shot.width, shot.height), (96, 48));

    // Screenshot decodes 8-bit Display P3 back to sRGB: sRGB red reads back as
    // (255, 0, 0) and sRGB green as (0, 255, 0) rather than desaturated P3
    // bytes (234, 51, 35) / (117, 251, 76). Tolerance is 5 bytes on the zero
    // channels because ±0.5 LSB quantization at mid-level P3 byte 117 expands
    // through sRGB's 12.92× near-black slope (~3–4 bytes).
    assert_rgb_near(
        rgb(&shot.rgba, 96, 24, 24),
        [255, 0, 0],
        5,
        "screenshot sRGB red",
    );
    assert_rgb_near(
        rgb(&shot.rgba, 96, 72, 24),
        [0, 255, 0],
        5,
        "screenshot sRGB green",
    );
}

#[cfg(feature = "hdr")]
#[test]
#[ignore = "requires GPU backend"]
fn hdr_resolve_display_p3_matches_gamut_resolve() {
    use lumina::api::{DisplayEncoding, DisplayTarget, HdrConfig, ToneMapOperator};
    use lumina::backend::HdrResolve;

    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(64, 32).format(wgpu::TextureFormat::Rgba16Float),
    ))
    .expect("Rgba16Float headless context");

    let quads = [
        Quad::new()
            .at(0.0, 0.0)
            .size(32.0, 32.0)
            .color(Color::rgb(255, 0, 0)),
        Quad::new()
            .at(32.0, 0.0)
            .size(32.0, 32.0)
            .color(Color::display_p3(1.0, 0.0, 0.0)),
    ];
    let instances: Vec<_> = quads
        .iter()
        .map(|q| q.clone().to_instance(ctx.compositor_mut()))
        .collect();
    ctx.render(&instances, BLACK).expect("render");

    let device = ctx.device().clone();
    let queue = ctx.queue().clone();
    let target = RenderTarget::new(
        &device,
        64,
        32,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        Some("HDR Display P3 Target"),
    )
    .expect("target");
    let mut resolve = HdrResolve::new(
        &device,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        DisplayTarget::new(DisplayEncoding::DisplayP3),
        HdrConfig {
            operator: ToneMapOperator::Passthrough,
            ..HdrConfig::default()
        },
    );
    let readback = lumina::backend::TextureReadback::new(&device, 64, 32).expect("readback");
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    resolve
        .encode(&mut encoder, &device, ctx.render_target(), &target.view)
        .expect("hdr resolve");
    readback.copy_texture_to_buffer(&mut encoder, &target.texture);
    queue.submit(std::iter::once(encoder.finish()));
    let pixels = readback.read_pixels_blocking(&device).expect("pixels");

    assert_rgb_near(
        rgb(&pixels, 64, 16, 16),
        [234, 51, 35],
        1,
        "HdrResolve sRGB red in P3",
    );
    assert_rgb_near(
        rgb(&pixels, 64, 48, 16),
        [255, 0, 0],
        1,
        "HdrResolve P3 red",
    );
}
