//! Premultiplied-alpha content blur — the correctness proof for Phase B's blur
//! pass, banked before the full layer-filter integration.
//!
//! The layer-filter pipeline renders an element's subtree to a transparent RTT
//! (premultiplied by construction — see `LAYER_FILTER..._PLAN.md` §5.8) and
//! blurs it with the existing separable Gaussian (`BlurPipeline`). The
//! load-bearing property: blurring **premultiplied** data across a transparent
//! edge yields a clean coverage ramp whose *unpremultiplied* colour stays the
//! source colour — **no dark/light fringe**. That is exactly what a straight-alpha
//! blur gets wrong (transparent texels' colour bleeds into the soft edge).
//!
//! These are pixel-sampling assertions (GPU-environment independent), not a
//! stored-PNG golden — the project's preferred style for new visual tests, and
//! the same choice as `output_filter.rs`. `BlurPipeline` is format-agnostic, so
//! the test runs at **linear `Rgba8Unorm`**: the premult maths needs no 16-bit
//! precision for a hard edge, and the linear format means no sRGB gamma shift
//! (production uses `Rgba16Float` for faint low-α content and HDR).

use lumina::backend::pipelines::{BlurPassParams, BlurPipeline};
use lumina::backend::readback::TextureReadback;
use lumina::testing::CompositorTestHarness;

const W: u32 = 64;
const H: u32 = 16;
const SIGMA: f32 = 4.0; // 3σ = 12 px of reach

/// Opaque mid-grey, premultiplied: straight (0.5, 0.5, 0.5, 1.0) → bytes
/// (128, 128, 128, 255). Unpremultiplying any blurred fraction must recover the
/// same grey — that is the no-fringe invariant.
const GREY: [u8; 4] = [128, 128, 128, 255];
const CLEAR: [u8; 4] = [0, 0, 0, 0];
/// The recovered (unpremultiplied) grey: 128/255.
const GREY_UNPREMULT: f32 = 128.0 / 255.0;

fn make_tex(
    device: &wgpu::Device,
    label: &str,
    usage: wgpu::TextureUsages,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        // Linear, NOT sRGB: a premultiplied blur is a linear-light weighted
        // average, and an sRGB intermediate would gamma-shift the ramp.
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn upload(queue: &wgpu::Queue, tex: &wgpu::Texture, data: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(W * 4),
            rows_per_image: Some(H),
        },
        wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
    );
}

/// Runs the separable premultiplied blur (H then V) over `source` and returns
/// the W·H·4 result in RGBA8 row order.
fn blur(source: &[u8]) -> Vec<u8> {
    let h = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let device = h.device();
    let queue = h.queue();

    let blur = BlurPipeline::new(device, wgpu::TextureFormat::Rgba8Unorm);

    let (src_tex, src_view) = make_tex(
        device,
        "premult-blur src",
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    let (_ping_tex, ping_view) = make_tex(
        device,
        "premult-blur ping",
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let (pong_tex, pong_view) = make_tex(
        device,
        "premult-blur pong",
        wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC,
    );

    upload(queue, &src_tex, source);

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("premult-blur"),
    });

    // Horizontal: src → ping.
    blur.encode_horizontal_pass(
        &mut encoder,
        queue,
        device,
        &BlurPassParams {
            source: &src_view,
            target: &ping_view,
            width: W,
            height: H,
            sigma: SIGMA,
        },
    );
    // Vertical: ping → pong.
    blur.encode_vertical_pass(
        &mut encoder,
        queue,
        device,
        &BlurPassParams {
            source: &ping_view,
            target: &pong_view,
            width: W,
            height: H,
            sigma: SIGMA,
        },
    );

    let readback = TextureReadback::new(device, W, H);
    readback.copy_texture_to_buffer(&mut encoder, &pong_tex);
    queue.submit(Some(encoder.finish()));

    readback.read_pixels_blocking(device).expect("readback")
}

fn texel(buf: &[u8], x: u32, y: u32) -> (u8, u8, u8, u8) {
    let i = ((y * W + x) * 4) as usize;
    (buf[i], buf[i + 1], buf[i + 2], buf[i + 3])
}

/// Blurring a premultiplied opaque-grey region against a transparent edge must
/// produce a clean coverage ramp whose unpremultiplied colour stays grey across
/// the whole soft edge — no fringe.
#[test]
#[ignore = "requires GPU backend"]
fn premult_blur_preserves_colour_across_a_transparent_edge() {
    // Left half opaque premultiplied grey, right half transparent: a vertical
    // edge between pixels 31 and 32 (centre 31.5). 3σ = 12, so x ≤ 16 and
    // x ≥ 48 are beyond the blur's reach.
    let mut src = vec![0u8; (W * H * 4) as usize];
    for y in 0..H {
        for x in 0..W {
            let i = ((y * W + x) * 4) as usize;
            let c = if x < W / 2 { GREY } else { CLEAR };
            src[i..i + 4].copy_from_slice(&c);
        }
    }

    let out = blur(&src);
    let row = H / 2;

    // Visual confirmation of the ramp shape (run with --nocapture).
    let profile: Vec<u8> = (0..W).step_by(2).map(|x| texel(&out, x, row).3).collect();
    println!("alpha profile (every 2px, x=0..64): {profile:?}");

    // 1. Deep interior is the untouched opaque grey.
    let (r, g, b, a) = texel(&out, 8, row);
    assert!(a >= 250, "interior should stay opaque, α={a}");
    assert!(
        (r as i32 - 128).abs() <= 4 && (g as i32 - 128).abs() <= 4 && (b as i32 - 128).abs() <= 4,
        "interior should stay grey, got ({r},{g},{b})"
    );

    // 2. Deep exterior is fully transparent.
    let a_out = texel(&out, 56, row).3;
    assert!(a_out <= 4, "exterior should be transparent, α={a_out}");

    // 3. THE premult property: wherever there is coverage, the unpremultiplied
    //    colour is the source grey and the channels stay neutral (r≈g≈b). A
    //    straight-alpha blur would darken r/α toward 0 near the transparent side.
    for x in 0..W {
        let (r, g, b, a) = texel(&out, x, row);
        if a >= 40 {
            let unpremult = r as f32 / a as f32;
            assert!(
                (unpremult - GREY_UNPREMULT).abs() <= 0.05,
                "x={x}: unpremultiplied colour {unpremult:.3} drifted from grey \
                 {GREY_UNPREMULT:.3} (α={a}, rgb=({r},{g},{b})) — a fringe"
            );
            assert!(
                (r as i32 - g as i32).abs() <= 2 && (r as i32 - b as i32).abs() <= 2,
                "x={x}: channels should stay neutral, got ({r},{g},{b})"
            );
        }
    }

    // 4. The coverage ramp is symmetric about the 31.5 edge — the Gaussian CDF:
    //    pixels (31−j) and (32+j) are equidistant, so their α sum ≈ 255.
    for j in [3u32, 7] {
        let lo = texel(&out, 31 - j, row).3 as i32;
        let hi = texel(&out, 32 + j, row).3 as i32;
        assert!(
            (lo + hi - 255).abs() <= 8,
            "edge should be symmetric about 31.5 at j={j}: α={lo} + α={hi} ≈ 255"
        );
    }

    // ...and monotonically non-increasing left→right (no overshoot/ringing).
    let mut running_min = 256i32;
    for x in 0..W {
        let a = texel(&out, x, row).3 as i32;
        assert!(
            a <= running_min + 2,
            "α should be (essentially) monotonic at x={x}: {a} > running min {running_min}"
        );
        running_min = running_min.min(a);
    }
}

/// Blurring a fully-opaque uniform field changes nothing — the weighted average
/// of a constant is the constant. Catches kernel-normalisation / energy bugs.
#[test]
#[ignore = "requires GPU backend"]
fn premult_blur_of_uniform_opaque_field_is_unchanged() {
    let mut src = vec![0u8; (W * H * 4) as usize];
    for px in src.chunks_exact_mut(4) {
        px.copy_from_slice(&GREY);
    }

    let out = blur(&src);
    for y in 0..H {
        for x in 0..W {
            let (r, g, b, a) = texel(&out, x, y);
            assert!(
                (r as i32 - 128).abs() <= 3
                    && (g as i32 - 128).abs() <= 3
                    && (b as i32 - 128).abs() <= 3
                    && (a as i32 - 255).abs() <= 3,
                "uniform opaque field must be unchanged at ({x},{y}), got ({r},{g},{b},{a})"
            );
        }
    }
}
