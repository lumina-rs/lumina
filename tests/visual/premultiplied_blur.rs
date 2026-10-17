//! Premultiplied-alpha content blur — correctness proof for Phase B's blur pass,
//! banked before the full layer-filter integration.
//!
//! The layer-filter pipeline renders an element's subtree to a transparent RTT
//! (premultiplied by construction — see `LAYER_FILTER..._PLAN.md` §5.8) and blurs
//! it with the existing separable Gaussian (`BlurPipeline`). The load-bearing
//! property: blurring **premultiplied** data across a transparent edge yields a
//! clean coverage ramp whose *unpremultiplied* colour stays the source colour —
//! **no dark/light fringe** (the failure mode of straight-alpha blur, where
//! transparent texels' colour bleeds into the soft edge).
//!
//! Two kinds of check here:
//!   1. Pixel-sampling assertions (GPU-environment independent, like
//!      `output_filter.rs`) — the regression gate.
//!   2. A blurred disc compared texel by texel with the same Gaussian run on the
//!      CPU (`common::blur`), then composited into a side-by-side image for
//!      review: a crisp disc, the premult blur (clean glow), and the naive
//!      straight composite (dirty dark fringe).
//!
//! `BlurPipeline` is format-agnostic, so the blur runs at **linear `Rgba8Unorm`**
//! (premult maths needs no 16-bit precision for these cases, and linear means no
//! sRGB gamma shift; production uses `Rgba16Float` for faint low-α content/HDR).

use crate::common::blur::gaussian_blur;
use lumina::backend::pipelines::{BlurPassParams, BlurPipeline};
use lumina::backend::readback::TextureReadback;
use lumina::testing::{CompositorTestHarness, capture};

/// Opaque mid-grey, premultiplied: straight (0.5, 0.5, 0.5, 1.0) → bytes
/// (128, 128, 128, 255). Unpremultiplying any blurred fraction must recover the
/// same grey — that is the no-fringe invariant.
const GREY: [u8; 4] = [128, 128, 128, 255];
const CLEAR: [u8; 4] = [0, 0, 0, 0];
const GREY_UNPREMULT: f32 = 128.0 / 255.0;

fn make_tex(
    device: &wgpu::Device,
    w: u32,
    h: u32,
    label: &str,
    usage: wgpu::TextureUsages,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: w,
            height: h,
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

fn upload(queue: &wgpu::Queue, tex: &wgpu::Texture, w: u32, h: u32, data: &[u8]) {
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
            bytes_per_row: Some(w * 4),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
}

/// Runs the separable premultiplied blur (H then V) over `source` and returns
/// the w·h·4 result in RGBA8 row order.
fn blur(w: u32, h: u32, sigma: f32, source: &[u8]) -> Vec<u8> {
    let harness = pollster::block_on(CompositorTestHarness::new(w, h)).expect("create harness");
    let device = harness.device();
    let queue = harness.queue();

    let blur = BlurPipeline::new(device, wgpu::TextureFormat::Rgba8Unorm);

    let (src_tex, src_view) = make_tex(
        device,
        w,
        h,
        "premult-blur src",
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    let (_ping_tex, ping_view) = make_tex(
        device,
        w,
        h,
        "premult-blur ping",
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let (pong_tex, pong_view) = make_tex(
        device,
        w,
        h,
        "premult-blur pong",
        wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC,
    );

    upload(queue, &src_tex, w, h, source);

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("premult-blur"),
    });
    blur.encode_horizontal_pass(
        &mut encoder,
        device,
        &BlurPassParams {
            source: &src_view,
            target: &ping_view,
            width: w,
            height: h,
            sigma,
            filter_space: lumina::BlendSpace::Linear,
        },
    );
    blur.encode_vertical_pass(
        &mut encoder,
        device,
        &BlurPassParams {
            source: &ping_view,
            target: &pong_view,
            width: w,
            height: h,
            sigma,
            filter_space: lumina::BlendSpace::Linear,
        },
    );

    let readback = TextureReadback::new(device, w, h).expect("readback");
    readback.copy_texture_to_buffer(&mut encoder, &pong_tex);
    queue.submit(Some(encoder.finish()));

    readback.read_pixels_blocking(device).expect("readback")
}

fn texel(buf: &[u8], w: u32, x: u32, y: u32) -> (u8, u8, u8, u8) {
    let i = ((y * w + x) * 4) as usize;
    (buf[i], buf[i + 1], buf[i + 2], buf[i + 3])
}

// ---------------------------------------------------------------------------
// 1. Numeric correctness gate (no images).
// ---------------------------------------------------------------------------

const EW: u32 = 64;
const EH: u32 = 16;
const ESIGMA: f32 = 4.0; // 3σ = 12 px of reach

/// Blurring a premultiplied opaque-grey region against a transparent edge must
/// produce a clean coverage ramp whose unpremultiplied colour stays grey across
/// the whole soft edge — no fringe.
#[test]
#[ignore = "requires GPU backend"]
fn premult_blur_preserves_colour_across_a_transparent_edge() {
    // Left half opaque premultiplied grey, right half transparent: a vertical
    // edge between pixels 31 and 32 (centre 31.5). 3σ = 12, so x ≤ 16 and
    // x ≥ 48 are beyond the blur's reach.
    let mut src = vec![0u8; (EW * EH * 4) as usize];
    for y in 0..EH {
        for x in 0..EW {
            let i = ((y * EW + x) * 4) as usize;
            let c = if x < EW / 2 { GREY } else { CLEAR };
            src[i..i + 4].copy_from_slice(&c);
        }
    }

    let out = blur(EW, EH, ESIGMA, &src);
    let row = EH / 2;

    let profile: Vec<u8> = (0..EW)
        .step_by(2)
        .map(|x| texel(&out, EW, x, row).3)
        .collect();
    println!("alpha profile (every 2px, x=0..64): {profile:?}");

    // 1. Deep interior is the untouched opaque grey.
    let (r, g, b, a) = texel(&out, EW, 8, row);
    assert!(a >= 250, "interior should stay opaque, α={a}");
    assert!(
        (r as i32 - 128).abs() <= 4 && (g as i32 - 128).abs() <= 4 && (b as i32 - 128).abs() <= 4,
        "interior should stay grey, got ({r},{g},{b})"
    );

    // 2. Deep exterior is fully transparent.
    let a_out = texel(&out, EW, 56, row).3;
    assert!(a_out <= 4, "exterior should be transparent, α={a_out}");

    // 3. THE premult property: wherever there is coverage, the unpremultiplied
    //    colour is the source grey and the channels stay neutral (r≈g≈b). A
    //    straight-alpha blur would darken r/α toward 0 near the transparent side.
    for x in 0..EW {
        let (r, g, b, a) = texel(&out, EW, x, row);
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
        let lo = texel(&out, EW, 31 - j, row).3 as i32;
        let hi = texel(&out, EW, 32 + j, row).3 as i32;
        assert!(
            (lo + hi - 255).abs() <= 8,
            "edge should be symmetric about 31.5 at j={j}: α={lo} + α={hi} ≈ 255"
        );
    }

    // ...and monotonically non-increasing left→right (no overshoot/ringing).
    let mut running_min = 256i32;
    for x in 0..EW {
        let a = texel(&out, EW, x, row).3 as i32;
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
    let mut src = vec![0u8; (EW * EH * 4) as usize];
    for px in src.as_chunks_mut::<4>().0 {
        *px = GREY;
    }

    let out = blur(EW, EH, ESIGMA, &src);
    for y in 0..EH {
        for x in 0..EW {
            let (r, g, b, a) = texel(&out, EW, x, y);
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

/// Runs two independent separable premult blurs (σ `sigma_a`, σ `sigma_b`) over
/// the same `source`, **interleaved in one command encoder and one submit**, and
/// returns `(result_a, result_b)`. The single submission is what makes this a
/// clobber probe: a pipeline that reused one H/V uniform buffer would let the
/// deferred GPU writes race, so every pass would read the last σ.
fn blur_two_in_one_encoder(
    w: u32,
    h: u32,
    sigma_a: f32,
    sigma_b: f32,
    source: &[u8],
) -> (Vec<u8>, Vec<u8>) {
    let harness = pollster::block_on(CompositorTestHarness::new(w, h)).expect("create harness");
    let device = harness.device();
    let queue = harness.queue();
    let blur = BlurPipeline::new(device, wgpu::TextureFormat::Rgba8Unorm);

    let read = wgpu::TextureUsages::TEXTURE_BINDING;
    let draw = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT;
    let (src_tex, src_view) = make_tex(
        device,
        w,
        h,
        "two-blur src",
        read | wgpu::TextureUsages::COPY_DST,
    );
    // Named locals (even the unused `_ping`s) keep every texture alive until submit.
    let (_a_ping_tex, a_ping) = make_tex(device, w, h, "two-blur a ping", draw);
    let (a_pong_tex, a_pong) = make_tex(
        device,
        w,
        h,
        "two-blur a pong",
        draw | wgpu::TextureUsages::COPY_SRC,
    );
    let (_b_ping_tex, b_ping) = make_tex(device, w, h, "two-blur b ping", draw);
    let (b_pong_tex, b_pong) = make_tex(
        device,
        w,
        h,
        "two-blur b pong",
        draw | wgpu::TextureUsages::COPY_SRC,
    );
    upload(queue, &src_tex, w, h, source);

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("two-sigma-blur"),
    });
    // Interleave the two chains (H_a, H_b, V_a, V_b): with a shared uniform buffer
    // the second write of each direction would clobber the first before any pass ran.
    let pass = |enc: &mut wgpu::CommandEncoder, horizontal: bool, src, tgt, sigma| {
        let params = BlurPassParams {
            source: src,
            target: tgt,
            width: w,
            height: h,
            sigma,
            filter_space: lumina::BlendSpace::Linear,
        };
        if horizontal {
            blur.encode_horizontal_pass(enc, device, &params);
        } else {
            blur.encode_vertical_pass(enc, device, &params);
        }
    };
    pass(&mut encoder, true, &src_view, &a_ping, sigma_a);
    pass(&mut encoder, true, &src_view, &b_ping, sigma_b);
    pass(&mut encoder, false, &a_ping, &a_pong, sigma_a);
    pass(&mut encoder, false, &b_ping, &b_pong, sigma_b);

    let rb_a = TextureReadback::new(device, w, h).expect("readback");
    let rb_b = TextureReadback::new(device, w, h).expect("readback");
    rb_a.copy_texture_to_buffer(&mut encoder, &a_pong_tex);
    rb_b.copy_texture_to_buffer(&mut encoder, &b_pong_tex);
    queue.submit(Some(encoder.finish()));

    (
        rb_a.read_pixels_blocking(device).expect("readback a"),
        rb_b.read_pixels_blocking(device).expect("readback b"),
    )
}

/// Two blurs with **different σ**, encoded together and submitted once, must keep
/// their own σ. This is the regression guard for per-encode uniform isolation: a
/// shared H/V uniform buffer loses every `write_buffer` but the last to the
/// deferred-write clobber, so both blurs would silently run at the second σ and
/// the two results would be byte-identical. The gel needs exactly this — its gloss
/// `blur(1px)` and glow `blur(3px)` blur in the same frame.
#[test]
#[ignore = "requires GPU backend"]
fn two_blurs_in_one_encoder_keep_their_own_sigma() {
    const N: u32 = 64;
    const C: u32 = N / 2;
    // A centred 8×8 opaque-white premultiplied square on transparent black.
    let mut src = vec![0u8; (N * N * 4) as usize];
    for y in (C - 4)..(C + 4) {
        for x in (C - 4)..(C + 4) {
            let i = ((y * N + x) * 4) as usize;
            src[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
    }

    let (sharp, soft) = blur_two_in_one_encoder(N, N, 2.0, 8.0, &src);

    // If the σ=2 pass were clobbered to σ=8, the two buffers would be identical.
    assert_ne!(
        sharp, soft,
        "two different-σ blurs collapsed to one result (clobber)"
    );

    // σ=2 concentrates the energy: its centre stays far brighter than σ=8, which
    // spreads the same square over ~16× the area.
    let c_sharp = texel(&sharp, N, C, C).3 as i32;
    let c_soft = texel(&soft, N, C, C).3 as i32;
    assert!(
        c_sharp > c_soft + 20,
        "σ=2 centre α ({c_sharp}) should dominate σ=8 centre α ({c_soft})"
    );

    // 10 px from centre (6 px past the square's edge) — at the limit of σ=2's
    // 3σ=6 reach (≈0), but well inside σ=8's 3σ=24, so only σ=8 has real coverage.
    let o_sharp = texel(&sharp, N, C + 10, C).3 as i32;
    let o_soft = texel(&soft, N, C + 10, C).3 as i32;
    assert!(
        o_soft > o_sharp + 5,
        "10px out: σ=8 α ({o_soft}) should exceed the ~0 σ=2 α ({o_sharp})"
    );
}

// ---------------------------------------------------------------------------
// 2. The blur against the CPU's, and a comparison image for review.
// ---------------------------------------------------------------------------

const DW: u32 = 160;
const DH: u32 = 160;
const DSIGMA: f32 = 8.0;
const DISC_R: f32 = 50.0;
/// Background to composite over, in **linear** light: a saturated teal, so a
/// desaturated/darkened fringe stands out.
const BG: [f32; 3] = [0.0, 0.45, 0.6];

fn lin_to_srgb_u8(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Composites a premultiplied (linear) pixel over [`BG`] and returns sRGB bytes.
/// `straight = true` reproduces the *bug*: treating premultiplied data as
/// straight and compositing `rgb·a + bg·(1−a)`, which re-applies α and darkens
/// the soft edge — the dark fringe.
fn over(premult: [f32; 4], straight: bool) -> [u8; 3] {
    let a = premult[3];
    let mut out = [0u8; 3];
    for i in 0..3 {
        let fg = if straight { premult[i] * a } else { premult[i] };
        out[i] = lin_to_srgb_u8(fg + BG[i] * (1.0 - a));
    }
    out
}

/// Linear-light luminance of a premultiplied pixel composited over [`BG`].
fn composited_luma(premult: [f32; 4], straight: bool) -> f32 {
    let a = premult[3];
    let lin = |i: usize| {
        let fg = if straight { premult[i] * a } else { premult[i] };
        fg + BG[i] * (1.0 - a)
    };
    0.2126 * lin(0) + 0.7152 * lin(1) + 0.0722 * lin(2)
}

/// Renders an opaque-white disc on transparent and blurs it through the real GPU
/// pipeline: every texel holds the CPU's Gaussian of the disc. The result goes
/// to review as a three-panel image — crisp source ▸ premult blur (clean glow) ▸
/// naive straight composite (dark fringe) — and assertions guard that the image
/// shows the effect.
#[test]
#[ignore = "requires GPU backend"]
fn premult_blur_of_a_disc_is_the_cpu_gaussian() {
    // Premultiplied white disc: opaque (255,255,255,255) inside, transparent
    // (0,0,0,0) outside.
    let mut src = vec![0u8; (DW * DH * 4) as usize];
    let (cx, cy) = (DW as f32 / 2.0, DH as f32 / 2.0);
    for y in 0..DH {
        for x in 0..DW {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            if dx * dx + dy * dy <= DISC_R * DISC_R {
                let i = ((y * DW + x) * 4) as usize;
                src[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
    }

    let blurred = blur(DW, DH, DSIGMA, &src);

    // The disc is premultiplied white, so all four channels carry its coverage.
    // The horizontal pass rounds to the 8-bit target before the vertical pass
    // reads it, so a texel may sit a level off the CPU's unrounded result.
    let coverage: Vec<f32> = src
        .as_chunks::<4>()
        .0
        .iter()
        .map(|texel| f32::from(texel[3]) / 255.0)
        .collect();
    let expected = gaussian_blur(&coverage, DW, DH, DSIGMA);
    let off: Vec<(usize, u8, u8)> = blurred
        .as_chunks::<4>()
        .0
        .iter()
        .zip(&expected)
        .enumerate()
        .filter_map(|(i, (texel, &want))| {
            let want = (want * 255.0).round() as u8;
            let got = texel.iter().copied().max_by_key(|got| got.abs_diff(want))?;
            (got.abs_diff(want) > 1).then_some((i, got, want))
        })
        .collect();
    if let Some(&(i, got, want)) = off.first() {
        panic!(
            "{} texels differ from the CPU Gaussian by more than a level; first ({}, {}) \
             holds {got} where {want} belongs",
            off.len(),
            i as u32 % DW,
            i as u32 / DW
        );
    }

    let premult_at = |buf: &[u8], x: u32, y: u32| {
        let (r, g, b, a) = texel(buf, DW, x, y);
        [
            r as f32 / 255.0,
            g as f32 / 255.0,
            b as f32 / 255.0,
            a as f32 / 255.0,
        ]
    };

    // Three panels side by side, separated by a 6px black gutter.
    const SEP: u32 = 6;
    let total_w = DW * 3 + SEP * 2;
    let mut img = vec![0u8; (total_w * DH * 4) as usize];
    for px in img.as_chunks_mut::<4>().0 {
        px[3] = 255; // opaque gutter
    }
    let mut put = |panel: u32, x: u32, y: u32, rgb: [u8; 3]| {
        let gx = panel * (DW + SEP) + x;
        let i = ((y * total_w + gx) * 4) as usize;
        img[i] = rgb[0];
        img[i + 1] = rgb[1];
        img[i + 2] = rgb[2];
        img[i + 3] = 255;
    };
    for y in 0..DH {
        for x in 0..DW {
            let s = premult_at(&src, x, y);
            let b = premult_at(&blurred, x, y);
            put(0, x, y, over(s, false)); // crisp source over bg
            put(1, x, y, over(b, false)); // premult blur — clean glow
            put(2, x, y, over(b, true)); // naive straight — dark fringe
        }
    }

    // Guard that the image shows the effect: on the soft halo the premult
    // composite is clearly brighter than the naive straight one (no fringe),
    // while the opaque core is identical (α=1 ⇒ both equal the source colour).
    let row = DH / 2;
    let halo_x = (cx + DISC_R) as u32; // the original hard edge → α≈0.5 after blur
    let halo = premult_at(&blurred, halo_x, row);
    assert!(
        (0.2..=0.8).contains(&halo[3]),
        "halo sample should be a soft edge, α={}",
        halo[3]
    );
    let clean = composited_luma(halo, false);
    let fringe = composited_luma(halo, true);
    assert!(
        clean > fringe + 0.05,
        "premult halo ({clean:.3}) should be brighter than the straight fringe ({fringe:.3})"
    );

    let core = premult_at(&blurred, cx as u32, cy as u32);
    assert!(
        core[3] >= 0.99,
        "disc core should stay opaque, α={}",
        core[3]
    );
    assert!(
        (composited_luma(core, false) - composited_luma(core, true)).abs() <= 0.01,
        "opaque core must be identical under both composites"
    );

    capture("premultiplied_blur/premult_vs_straight", &img, total_w, DH).expect("capture");
}
