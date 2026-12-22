//! Premultiplied-alpha composite — correctness proof for Phase B's composite pass,
//! banked before the full layer-filter integration.
//!
//! After the layer-filter pipeline renders a subtree to a transparent RTT and runs
//! its blur / colour chain, the result is **premultiplied** (colour already scaled
//! by coverage — see `LAYER_FILTER..._PLAN.md` §5.8). [`PremultCompositePipeline`]
//! composites it back into the parent with `PREMULTIPLIED_ALPHA_BLENDING`, scaling
//! all four channels by the layer opacity and the inherited ancestor clip.
//!
//! The load-bearing properties proved here (GPU-environment-independent pixel
//! sampling, like `premultiplied_blur.rs`):
//!   1. Premultiplied "over" is exact: `out = src.rgb + bg·(1 − src.a)` — colour is
//!      added straight, **not** re-multiplied by `src.a` (the plain-alpha bug).
//!   2. Layer opacity scales coverage by multiplying **all four** channels, so a
//!      half-opaque opaque-white layer is a clean 50% veil, not a desaturated one.
//!   3. The inherited rounded ancestor clip masks the *composited* result — "filter
//!      first, ancestor clip second" — leaving everything outside it untouched.
//!
//! Linear `Rgba8Unorm` (not sRGB) so byte values map straight to the `[0, 1]` blend
//! maths; production composites into the `Rgba16Float` compositor target.

use lumina::backend::pipelines::{BlitPipeline, PremultCompositeParams, PremultCompositePipeline};
use lumina::backend::readback::TextureReadback;
use lumina::testing::CompositorTestHarness;

/// Opaque saturated blue background, in linear `Rgba8Unorm` bytes. Chosen so a
/// premultiplied-vs-straight error (which darkens toward black) is obvious, and so
/// each channel of the "over" result is easy to predict.
const BG: [u8; 4] = [0, 0, 255, 255];

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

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
        format: FORMAT,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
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

fn texel(buf: &[u8], w: u32, x: u32, y: u32) -> (u8, u8, u8, u8) {
    let i = ((y * w + x) * 4) as usize;
    (buf[i], buf[i + 1], buf[i + 2], buf[i + 3])
}

/// Fills a `w·h` buffer with a solid premultiplied colour.
fn solid(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut v = vec![0u8; (w * h * 4) as usize];
    for px in v.as_chunks_mut::<4>().0 {
        *px = rgba;
    }
    v
}

/// Composites a premultiplied `source` over a [`BG`]-filled target and returns the
/// `w·h·4` target in RGBA8 row order. `opacity`, `clip_rect`, and `clip_radii` are
/// the composite's coverage inputs; `clip_rect = [0; 4]` disables the SDF clip.
fn composite(
    harness: &CompositorTestHarness,
    pipeline: &PremultCompositePipeline,
    (w, h): (u32, u32),
    source: &[u8],
    opacity: f32,
    clip_rect: [f32; 4],
    clip_radii: [f32; 4],
) -> Vec<u8> {
    let device = harness.device();
    let queue = harness.queue();

    let (src_tex, src_view) = make_tex(
        device,
        w,
        h,
        "premult-composite src",
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    let (tgt_tex, tgt_view) = make_tex(
        device,
        w,
        h,
        "premult-composite target",
        wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
    );

    upload(queue, &src_tex, w, h, source);
    // Seed the target with the opaque background; the composite loads (not clears)
    // it so we observe the real premultiplied "over".
    upload(queue, &tgt_tex, w, h, &solid(w, h, BG));

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("premult-composite"),
    });
    pipeline.encode(
        &mut encoder,
        device,
        &PremultCompositeParams {
            source: &src_view,
            target: &tgt_view,
            source_rect: [0.0, 0.0, 1.0, 1.0],
            dest_rect: [0.0, 0.0, w as f32, h as f32],
            viewport_size: [w as f32, h as f32],
            opacity,
            clip_rect,
            clip_corner_radii: clip_radii,
            scissor_rect: None,
            clear: false,
        },
    );

    let readback = TextureReadback::new(device, w, h).expect("readback");
    readback.copy_texture_to_buffer(&mut encoder, &tgt_tex);
    queue.submit(Some(encoder.finish()));
    readback.read_pixels_blocking(device).expect("readback")
}

const W: u32 = 64;
const H: u32 = 16;

/// Runs all premultiplied-alpha composite proofs on the shared `harness`.
pub(crate) fn run_all(harness: &CompositorTestHarness) {
    let blit = BlitPipeline::new(harness.device(), FORMAT);
    let pipeline = blit.create_premult_composite_variant(harness.device(), FORMAT);
    premult_composite_over_is_exact(harness, &pipeline);
    premult_composite_opacity_scales_all_channels(harness, &pipeline);
    premult_composite_rounded_clip_masks_corners(harness, &pipeline);
}

/// Premultiplied "over" is exact across opaque, semi-transparent, and transparent
/// source pixels: `out = src.rgb + bg·(1 − src.a)`, with colour added straight.
fn premult_composite_over_is_exact(
    harness: &CompositorTestHarness,
    pipeline: &PremultCompositePipeline,
) {
    // Three vertical bands over the blue background:
    //   [0, 21)  opaque white      premult (255,255,255,255)
    //   [21, 42) half-alpha red    straight red @ a=0.5 → premult (128,0,0,128)
    //   [42, 64) transparent       (0,0,0,0)
    let mut src = vec![0u8; (W * H * 4) as usize];
    for y in 0..H {
        for x in 0..W {
            let i = ((y * W + x) * 4) as usize;
            let c = if x < 21 {
                [255, 255, 255, 255]
            } else if x < 42 {
                [128, 0, 0, 128]
            } else {
                [0, 0, 0, 0]
            };
            src[i..i + 4].copy_from_slice(&c);
        }
    }

    let out = composite(harness, pipeline, (W, H), &src, 1.0, [0.0; 4], [0.0; 4]);
    let row = H / 2;

    // Opaque white fully replaces the background (src.a = 1 ⇒ bg contributes 0).
    let (r, g, b, a) = texel(&out, W, 10, row);
    assert!(
        r >= 252 && g >= 252 && b >= 252 && a >= 252,
        "opaque white should fully cover, got ({r},{g},{b},{a})"
    );

    // Half-alpha premultiplied red over blue: rgb = (0.5,0,0) + (0,0,1)·0.5 =
    // (0.5,0,0.5) → ~(128,0,128); alpha = 0.5 + 1·0.5 = 1.0 → 255. A plain-alpha
    // (non-premult) blend would instead darken red to (0.25,0,...) — the bug.
    let (r, g, b, a) = texel(&out, W, 31, row);
    assert!(
        (r as i32 - 128).abs() <= 4 && g <= 4 && (b as i32 - 128).abs() <= 4 && a >= 252,
        "half-alpha premult red over blue should be ~(128,0,128,255), got ({r},{g},{b},{a})"
    );

    // Transparent source leaves the background untouched.
    let (r, g, b, a) = texel(&out, W, 53, row);
    assert!(
        r <= 3 && g <= 3 && b >= 252 && a >= 252,
        "transparent source should leave bg blue, got ({r},{g},{b},{a})"
    );
}

/// Layer opacity scales coverage by multiplying all four premultiplied channels:
/// an opaque-white layer at opacity 0.5 is a clean half-veil. `rgb = (0.5,0.5,0.5)
/// + blue·0.5 = (0.5,0.5,1.0) → ~(128,128,255)`, alpha = 0.5 + 0.5 = 1.0.
fn premult_composite_opacity_scales_all_channels(
    harness: &CompositorTestHarness,
    pipeline: &PremultCompositePipeline,
) {
    let src = solid(W, H, [255, 255, 255, 255]); // opaque white, premultiplied
    let out = composite(harness, pipeline, (W, H), &src, 0.5, [0.0; 4], [0.0; 4]);

    for &(x, y) in &[(8u32, 8u32), (32, 4), (60, 12)] {
        let (r, g, b, a) = texel(&out, W, x, y);
        assert!(
            (r as i32 - 128).abs() <= 4 && (g as i32 - 128).abs() <= 4 && b >= 252 && a >= 252,
            "opacity-0.5 white over blue should be ~(128,128,255,255) at ({x},{y}), \
             got ({r},{g},{b},{a})"
        );
    }
}

/// The inherited rounded ancestor clip masks the composited result: a fully-rounded
/// clip (radius = H/2) keeps the centre but erases the corners back to background —
/// proving the clip is applied to the filtered output, antialiased, for free.
fn premult_composite_rounded_clip_masks_corners(
    harness: &CompositorTestHarness,
    pipeline: &PremultCompositePipeline,
) {
    // Square target so a radius-H/2 clip is a centred circle.
    let n = H;
    let src = solid(n, n, [255, 255, 255, 255]); // opaque white
    let radius = n as f32 / 2.0;
    let out = composite(
        harness,
        pipeline,
        (n, n),
        &src,
        1.0,
        [0.0, 0.0, n as f32, n as f32],
        [radius; 4],
    );

    // Centre is inside the circle → opaque white.
    let (r, g, b, a) = texel(&out, n, n / 2, n / 2);
    assert!(
        r >= 252 && g >= 252 && b >= 252 && a >= 252,
        "clip centre should stay white, got ({r},{g},{b},{a})"
    );

    // The four corners are outside the inscribed circle → background blue.
    for &(x, y) in &[(0u32, 0u32), (n - 1, 0), (0, n - 1), (n - 1, n - 1)] {
        let (r, g, b, a) = texel(&out, n, x, y);
        assert!(
            r <= 4 && g <= 4 && b >= 252 && a >= 252,
            "clip corner ({x},{y}) should be masked back to bg blue, got ({r},{g},{b},{a})"
        );
    }
}
