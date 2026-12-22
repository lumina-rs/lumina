//! Premultiplied colour-matrix pass — correctness proof for a layer-filter chain's
//! `Color` segment, banked like `premult_composite.rs` before the full integration.
//!
//! A layer's working buffer is **premultiplied** (colour already scaled by coverage
//! — see `LAYER_FILTER..._PLAN.md` §5.8), but a CSS colour matrix is defined on
//! **straight** colour. [`ColorMatrixPipeline::new_premultiplied`] therefore
//! unpremultiplies (`rgb / max(a, ε)`), applies the matrix on straight colour, then
//! re-premultiplies by the *output* alpha. The straight whole-frame pipeline
//! (`ColorMatrixPipeline::new`, `fs_main`) would matrix the premultiplied data
//! directly — wrong on any non-opaque pixel.
//!
//! The discipline is only *visible* for a matrix with a non-zero **offset**: a
//! linear (offset-free) matrix `M` commutes with the scalar premultiply
//! (`M(α·c) = α·M(c)`), so grayscale / saturate / sepia / brightness look identical
//! either way. `invert` and `contrast` carry an offset, so they are the decisive
//! probes — the offset must be scaled by coverage, and a transparent texel must not
//! pick the offset up. Both tests below use `invert`.
//!
//! GPU-environment-independent pixel sampling (like `premultiplied_blur.rs` /
//! `premult_composite.rs`). Linear `Rgba8Unorm` (not sRGB) so byte values map straight
//! to the `[0, 1]` matrix maths; production runs this on the `Rgba16Float` layer RTT.

use lumina::api::ColorMatrix;
use lumina::backend::pipelines::{ColorMatrixParams, ColorMatrixPipeline};
use lumina::backend::readback::TextureReadback;
use lumina::testing::CompositorTestHarness;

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

/// Fills a `w·h` buffer with a solid RGBA8 colour.
fn solid(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut v = vec![0u8; (w * h * 4) as usize];
    for px in v.as_chunks_mut::<4>().0 {
        *px = rgba;
    }
    v
}

/// Runs the **premultiplied** colour-matrix pass over `source` and returns the
/// `w·h·4` target in RGBA8 row order. One isolated pass — exactly what a layer-filter
/// chain encodes per `Color` segment.
fn apply_premult(
    harness: &CompositorTestHarness,
    pipeline: &ColorMatrixPipeline,
    w: u32,
    h: u32,
    source: &[u8],
    matrix: &ColorMatrix,
) -> Vec<u8> {
    let device = harness.device();
    let queue = harness.queue();

    let (src_tex, src_view) = make_tex(
        device,
        w,
        h,
        "premult-color-matrix src",
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    let (tgt_tex, tgt_view) = make_tex(
        device,
        w,
        h,
        "premult-color-matrix target",
        wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC,
    );

    upload(queue, &src_tex, w, h, source);

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("premult-color-matrix"),
    });
    pipeline.encode(
        &mut encoder,
        device,
        &ColorMatrixParams {
            source: &src_view,
            target: &tgt_view,
            matrix,
            clear: true,
            filter_space: lumina::BlendSpace::Linear,
        },
    );

    let readback = TextureReadback::new(device, w, h).expect("readback");
    readback.copy_texture_to_buffer(&mut encoder, &tgt_tex);
    queue.submit(Some(encoder.finish()));
    readback.read_pixels_blocking(device).expect("readback")
}

const W: u32 = 64;
const H: u32 = 16;

/// Runs all premultiplied colour-matrix pass proofs on the shared `harness`.
pub(crate) fn run_all(harness: &CompositorTestHarness) {
    let pipeline = ColorMatrixPipeline::new_premultiplied(harness.device(), FORMAT);
    premult_color_matrix_scales_offset_by_coverage(harness, &pipeline);
    premult_color_matrix_no_fringe_across_alpha_edge(harness, &pipeline);
}

/// A uniform semi-transparent colour through `invert(1)` reproduces the *premultiplied*
/// straight grade: unpremultiply → invert → re-premultiply by coverage. The input is
/// straight `(0.75, 0.5, 0.25)` at 50% coverage — premultiplied `(96, 64, 32, 128)` —
/// and the inverted straight colour `(0.25, 0.5, 0.75)` re-premultiplied by 0.5 is
/// `(32, 64, 96, 128)` (R and B swap, coverage preserved). The straight `fs_main`
/// shader, matrixing the premultiplied bytes directly, would instead read
/// `~(159, 191, 223, 128)` — the offset is added at full strength, unscaled by
/// coverage. So this pins the unpremultiply / re-premultiply round-trip.
fn premult_color_matrix_scales_offset_by_coverage(
    harness: &CompositorTestHarness,
    pipeline: &ColorMatrixPipeline,
) {
    let src = solid(W, H, [96, 64, 32, 128]);
    let out = apply_premult(harness, pipeline, W, H, &src, &ColorMatrix::invert(1.0));

    for &(x, y) in &[(8u32, 8u32), (32, 4), (60, 12)] {
        let (r, g, b, a) = texel(&out, W, x, y);
        assert!(
            (r as i32 - 32).abs() <= 4
                && (g as i32 - 64).abs() <= 4
                && (b as i32 - 96).abs() <= 4
                && (a as i32 - 128).abs() <= 2,
            "invert of premult (96,64,32,128) should re-premultiply to ~(32,64,96,128) \
             at ({x},{y}), got ({r},{g},{b},{a})"
        );
    }
}

/// The discipline proof: across a hard opaque→transparent edge, `invert(1)`'s `+1`
/// offset must **not** leak onto the transparent side. The opaque white left band
/// inverts to opaque black `(0,0,0,255)`; the transparent right band stays exactly
/// `(0,0,0,0)`. The straight `fs_main` shader would turn the transparent texels into
/// `(255,255,255,0)` — a premultiplied bright fringe that a following blur would smear
/// into the halo. Sampled at band interiors so no bilinear tap straddles the edge.
fn premult_color_matrix_no_fringe_across_alpha_edge(
    harness: &CompositorTestHarness,
    pipeline: &ColorMatrixPipeline,
) {
    // Left half opaque white (premultiplied), right half fully transparent.
    let mut src = vec![0u8; (W * H * 4) as usize];
    for y in 0..H {
        for x in 0..W {
            let i = ((y * W + x) * 4) as usize;
            let c = if x < W / 2 {
                [255, 255, 255, 255]
            } else {
                [0, 0, 0, 0]
            };
            src[i..i + 4].copy_from_slice(&c);
        }
    }

    let out = apply_premult(harness, pipeline, W, H, &src, &ColorMatrix::invert(1.0));
    let row = H / 2;

    // Opaque white → opaque black.
    let (r, g, b, a) = texel(&out, W, 10, row);
    assert!(
        r <= 4 && g <= 4 && b <= 4 && a >= 252,
        "opaque white should invert to opaque black, got ({r},{g},{b},{a})"
    );

    // Transparent side stays transparent-black — the offset never leaks onto coverage 0.
    for &x in &[40u32, 52, 63] {
        let (r, g, b, a) = texel(&out, W, x, row);
        assert!(
            r <= 3 && g <= 3 && b <= 3 && a <= 3,
            "transparent texel at x={x} must stay (0,0,0,0) — no offset fringe, \
             got ({r},{g},{b},{a})"
        );
    }
}
