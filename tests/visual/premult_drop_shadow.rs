//! Drop-shadow composite pass — correctness proof for a layer-filter chain's
//! `DropShadow` segment, banked like `premult_color_matrix.rs` before the full
//! integration.
//!
//! The segment blurs the layer's premultiplied working buffer (the shared
//! Gaussian — its alpha channel becomes the blurred coverage), then runs this
//! one new pass: sample the blurred buffer at `uv − offset`, tint the coverage
//! with the shadow colour, and composite the untouched content **over** it
//! (`DropShadowPipeline`, `drop_shadow.wgsl`). These tests feed both source
//! textures directly, so each property is pinned in isolation:
//!
//! - the shadow lands at `+offset` (and nowhere else),
//! - the tint is the premultiplied product `(rgb·a_color·a_blur, a_color·a_blur)`,
//! - content composites over the shadow, not under it,
//! - taps outside the buffer are masked to exact zero — ClampToEdge alone would
//!   smear an opaque edge texel across the whole out-of-range band.
//!
//! GPU-environment-independent pixel sampling. Linear `Rgba8Unorm` (not sRGB) so
//! byte values map straight to the `[0, 1]` maths; production runs this on the
//! `Rgba16Float` layer RTT.

use lumina::backend::pipelines::{DropShadowParams, DropShadowPipeline};
use lumina::backend::readback::TextureReadback;
use lumina::testing::CompositorTestHarness;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

const W: u32 = 64;
const H: u32 = 32;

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
        format: FORMAT,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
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

fn texel(buf: &[u8], x: u32, y: u32) -> (u8, u8, u8, u8) {
    let i = ((y * W + x) * 4) as usize;
    (buf[i], buf[i + 1], buf[i + 2], buf[i + 3])
}

/// A `W·H` buffer filled with `rgba` inside the `[x, y, w, h]` rect and
/// transparent black elsewhere.
fn rect_fill(rect: [u32; 4], rgba: [u8; 4]) -> Vec<u8> {
    let [rx, ry, rw, rh] = rect;
    let mut v = vec![0u8; (W * H * 4) as usize];
    for y in ry..(ry + rh).min(H) {
        for x in rx..(rx + rw).min(W) {
            let i = ((y * W + x) * 4) as usize;
            v[i..i + 4].copy_from_slice(&rgba);
        }
    }
    v
}

/// Runs one drop-shadow composite pass over the given premultiplied `content`
/// and `blurred` byte buffers and returns the `W·H·4` target in RGBA8 row order
/// — exactly what a layer-filter chain encodes per `DropShadow` segment.
fn run_pass(
    harness: &CompositorTestHarness,
    pipeline: &DropShadowPipeline,
    content: &[u8],
    blurred: &[u8],
    offset: [f32; 2],
    color: [f32; 4],
) -> Vec<u8> {
    let device = harness.device();
    let queue = harness.queue();

    let src_usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    let (content_tex, content_view) = make_tex(device, "drop-shadow content", src_usage);
    let (blurred_tex, blurred_view) = make_tex(device, "drop-shadow blurred", src_usage);
    let (target_tex, target_view) = make_tex(
        device,
        "drop-shadow target",
        wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC,
    );

    upload(queue, &content_tex, content);
    upload(queue, &blurred_tex, blurred);

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("drop-shadow pass"),
    });
    pipeline.encode(
        &mut encoder,
        device,
        &DropShadowParams {
            blurred: &blurred_view,
            content: &content_view,
            target: &target_view,
            width: W,
            height: H,
            offset,
            filter_space: lumina::BlendSpace::Linear,
            color,
        },
    );

    let readback = TextureReadback::new(device, W, H).expect("readback");
    readback.copy_texture_to_buffer(&mut encoder, &target_tex);
    queue.submit(Some(encoder.finish()));
    readback.read_pixels_blocking(device).expect("readback")
}

/// Opaque red, the shadow tint for the position/mask tests — one hot channel
/// makes any misplaced shadow unambiguous.
const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

/// Runs all drop-shadow pass proofs on the shared `harness`.
pub(crate) fn run_all(harness: &CompositorTestHarness) {
    let pipeline = DropShadowPipeline::new(harness.device(), FORMAT);
    drop_shadow_lands_at_positive_offset(harness, &pipeline);
    drop_shadow_tint_is_the_premultiplied_product(harness, &pipeline);
    drop_shadow_content_composites_over_the_shadow(harness, &pipeline);
    drop_shadow_shows_through_translucent_content(harness, &pipeline);
    drop_shadow_masks_taps_outside_the_buffer(harness, &pipeline);
}

/// The shadow lands at `+offset`, and only there: an opaque coverage block at
/// `[8, 4, 16, 8]` with offset `(32, 12)` paints the tint over the shifted rect
/// — the original position stays empty. Over transparent content the output is
/// the pure shadow, so this pins the sampling direction (`uv − offset`, not
/// `uv + offset`) in both axes.
fn drop_shadow_lands_at_positive_offset(
    harness: &CompositorTestHarness,
    pipeline: &DropShadowPipeline,
) {
    let content = vec![0u8; (W * H * 4) as usize];
    let blurred = rect_fill([8, 4, 16, 8], [255, 255, 255, 255]);

    let out = run_pass(harness, pipeline, &content, &blurred, [32.0, 12.0], RED);

    // Interior of the shifted rect ([40, 56) × [16, 24)): the full tint.
    let (r, g, b, a) = texel(&out, 48, 20);
    assert!(
        r >= 252 && g <= 3 && b <= 3 && a >= 252,
        "shadow interior at +offset should be opaque red, got ({r},{g},{b},{a})"
    );

    // Interior of the ORIGINAL rect (clear of the shifted one): nothing.
    let (r, g, b, a) = texel(&out, 16, 8);
    assert!(
        r <= 3 && g <= 3 && b <= 3 && a <= 3,
        "the unshifted position must stay empty, got ({r},{g},{b},{a})"
    );
}

/// The tint is the premultiplied product: coverage `a_blur = 0.5` under colour
/// `rgba(1, 0, 0, 0.5)` emits `(rgb·a_color·a_blur, a_color·a_blur)` =
/// `(0.25, 0, 0, 0.25)` — bytes `(64, 0, 0, 64)`. A straight (unpremultiplied)
/// emission would write `(255, 0, 0, 64)`; forgetting the colour's own alpha
/// would write `(128, 0, 0, 128)`. Both are far outside the tolerance.
fn drop_shadow_tint_is_the_premultiplied_product(
    harness: &CompositorTestHarness,
    pipeline: &DropShadowPipeline,
) {
    let content = vec![0u8; (W * H * 4) as usize];
    // Uniform half coverage; the blurred buffer is premultiplied so a coverage-
    // only field is (0, 0, 0, 128).
    let blurred = rect_fill([0, 0, W, H], [0, 0, 0, 128]);

    let out = run_pass(
        harness,
        pipeline,
        &content,
        &blurred,
        [0.0, 0.0],
        [1.0, 0.0, 0.0, 0.5],
    );

    for &(x, y) in &[(8u32, 8u32), (32, 16), (56, 24)] {
        let (r, g, b, a) = texel(&out, x, y);
        assert!(
            (r as i32 - 64).abs() <= 3 && g <= 2 && b <= 2 && (a as i32 - 64).abs() <= 3,
            "half coverage × half-alpha red should premultiply to ~(64,0,0,64) \
             at ({x},{y}), got ({r},{g},{b},{a})"
        );
    }
}

/// Content composites OVER the shadow: where the content is opaque the shadow
/// vanishes behind it (output = content exactly); where the content is absent
/// the shadow shows. A pass that put the shadow on top would tint the white
/// block red.
fn drop_shadow_content_composites_over_the_shadow(
    harness: &CompositorTestHarness,
    pipeline: &DropShadowPipeline,
) {
    // Opaque white content block; coverage follows the content (the real
    // arm feeds the blurred copy of this same buffer). Zero offset makes the
    // shadow land exactly under the block.
    let block = [16u32, 8, 24, 16];
    let content = rect_fill(block, [255, 255, 255, 255]);
    let blurred = content.clone();

    let out = run_pass(harness, pipeline, &content, &blurred, [0.0, 0.0], RED);

    // Under the opaque content: pure content, no red bleed.
    let (r, g, b, a) = texel(&out, 28, 16);
    assert!(
        r >= 252 && g >= 252 && b >= 252 && a >= 252,
        "opaque content must fully hide the shadow, got ({r},{g},{b},{a})"
    );

    // Outside the block there is no coverage and no content: empty.
    let (r, g, b, a) = texel(&out, 4, 4);
    assert!(
        r <= 3 && g <= 3 && b <= 3 && a <= 3,
        "outside content and shadow should be transparent, got ({r},{g},{b},{a})"
    );
}

/// A semi-transparent content pixel lets the shadow show through underneath:
/// 50% white content over full red shadow coverage blends to
/// `content + shadow·(1 − a_content)` = `(0.5+0.5, 0.5, 0.5, 1.0)` — pink, not
/// the pure content and not the pure shadow. This is the OVER operator itself.
fn drop_shadow_shows_through_translucent_content(
    harness: &CompositorTestHarness,
    pipeline: &DropShadowPipeline,
) {
    // Premultiplied 50% white everywhere; full coverage everywhere.
    let content = rect_fill([0, 0, W, H], [128, 128, 128, 128]);
    let blurred = rect_fill([0, 0, W, H], [0, 0, 0, 255]);

    let out = run_pass(harness, pipeline, &content, &blurred, [0.0, 0.0], RED);

    let (r, g, b, a) = texel(&out, 32, 16);
    assert!(
        (r as i32 - 255).abs() <= 3
            && (g as i32 - 128).abs() <= 3
            && (b as i32 - 128).abs() <= 3
            && a >= 252,
        "50% white over red shadow should blend to (255,128,128,255), got ({r},{g},{b},{a})"
    );
}

/// Out-of-range taps are masked to exact zero. The coverage buffer is opaque all
/// the way to its edge — the harshest case: with offset `(16, 0)`, every output
/// pixel at `x < 16` samples `shadow_uv.x < 0`, and ClampToEdge alone would
/// replicate the opaque edge texel across that whole band. The `step()` mask
/// must zero it instead.
fn drop_shadow_masks_taps_outside_the_buffer(
    harness: &CompositorTestHarness,
    pipeline: &DropShadowPipeline,
) {
    let content = vec![0u8; (W * H * 4) as usize];
    let blurred = rect_fill([0, 0, W, H], [255, 255, 255, 255]);

    let out = run_pass(harness, pipeline, &content, &blurred, [16.0, 0.0], RED);

    // The out-of-range band: exactly empty, not a clamped smear.
    for &x in &[0u32, 4, 12] {
        let (r, g, b, a) = texel(&out, x, 16);
        assert!(
            r == 0 && g == 0 && b == 0 && a == 0,
            "x={x} samples outside the buffer and must be exactly zero, \
             got ({r},{g},{b},{a})"
        );
    }

    // In range, the shadow is intact.
    let (r, _, _, a) = texel(&out, 32, 16);
    assert!(
        r >= 252 && a >= 252,
        "in-range shadow should be full red, got r={r} a={a}"
    );
}
