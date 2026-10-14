//! Mip-pyramid progressive blur — pass-level proofs for `MipPyramidPipeline`,
//! banked beside the layer-filter integration in `layer_filter.rs`.
//!
//! Three properties carry the feature:
//!   1. **Calibration.** The resolve converts σ to a level of detail through a
//!      variance model (`4^l / 2 − 1/6` per integer level, times
//!      `PYRAMID_VARIANCE_SCALE`). Rendering each level in isolation and fitting
//!      its variance pins the constant: a kernel or reconstruction change that
//!      moves it fails here, not in a golden.
//!   2. **Sharp end is exact.** A ramp value of 0 reads level 0 at texel centres,
//!      so the source comes back to the byte.
//!   3. **Blurred end matches `Filter::Blur`.** At ramp value 1 the fitted σ of the
//!      output agrees with the requested σ, so `ProgressiveBlur { sigma }` and
//!      `Blur(sigma)` mean the same radius.
//!
//! Like `premultiplied_blur.rs`, the passes run at linear `Rgba8Unorm`: the
//! pipeline is format-agnostic and a linear intermediate keeps the variance fit
//! free of gamma.

use lumina::BlendSpace;
use lumina::api::BlurRamp;
use lumina::backend::pipelines::{
    BlurPassParams, BlurPipeline, MAX_PROGRESSIVE_LEVELS, MipPyramidPipeline,
    PYRAMID_VARIANCE_SCALE, PyramidResolveParams, PyramidTarget, pyramid_levels,
};
use lumina::backend::readback::TextureReadback;
use lumina::testing::CompositorTestHarness;

/// Wide enough that level 7's 3σ reach (about 270 px) stays clear of the
/// clamped edges from the centre.
const W: u32 = 1024;
const H: u32 = 32;

/// Per-level variance of the model with `variance_scale = 1` (see
/// `level_variance` in `mip_pyramid.wgsl`).
fn model_variance(level: u32) -> f64 {
    if level == 0 {
        0.0
    } else {
        4f64.powi(level as i32) * 7.0 / 12.0 - 0.25
    }
}

/// Width of the test bar. Wide enough that level 6's peak stays tens of
/// alpha levels above the 8-bit floor, so quantisation does not clip the
/// tails the variance fit depends on; its own variance is subtracted.
const BAR: u32 = 16;
const BAR_VARIANCE: f64 = (BAR * BAR) as f64 / 12.0;

struct Pyramid {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    level_views: Vec<wgpu::TextureView>,
}

impl Pyramid {
    fn new(device: &wgpu::Device, levels: u32) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pyramid"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let level_views = (0..levels)
            .map(|level| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        Self {
            texture,
            view,
            level_views,
        }
    }

    fn target(&self) -> PyramidTarget<'_> {
        PyramidTarget {
            view: &self.view,
            level_views: &self.level_views,
            width: W,
            height: H,
        }
    }
}

fn output_texture(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pyramid out"),
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC,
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

/// A `BAR`-pixel opaque white vertical bar centred on `W / 2`, on transparent black.
fn bar_image() -> Vec<u8> {
    let mut img = vec![0u8; (W * H * 4) as usize];
    for y in 0..H {
        for x in W / 2 - BAR / 2..W / 2 + BAR / 2 {
            let i = ((y * W + x) * 4) as usize;
            img[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
    }
    img
}

/// A texture with structure at every scale: a sloped gradient with a
/// checkerboard riding on it, so any resampling error shows up somewhere.
fn detailed_image() -> Vec<u8> {
    let mut img = vec![0u8; (W * H * 4) as usize];
    for y in 0..H {
        for x in 0..W {
            let i = ((y * W + x) * 4) as usize;
            let checker = u8::from((x / 3 + y / 5) % 2 == 0) * 90;
            let ramp = (x * 160 / W) as u8;
            let v = ramp + checker;
            img[i..i + 4].copy_from_slice(&[v, v / 2, 255 - v, 255]);
        }
    }
    img
}

/// Runs the downsample chain over `source` and one resolve with the given
/// ramp/σ/scale, returning the resolved RGBA8 bytes.
fn resolve(
    harness: &CompositorTestHarness,
    source: &[u8],
    ramp: BlurRamp,
    sigma_px: f32,
    variance_scale: f32,
) -> Vec<u8> {
    let device = harness.device();
    let queue = harness.queue();
    let pipeline = MipPyramidPipeline::new(device, wgpu::TextureFormat::Rgba8Unorm);
    let levels = pyramid_levels(W, H);
    assert_eq!(
        levels, MAX_PROGRESSIVE_LEVELS,
        "1024 px holds the full chain"
    );
    let pyramid = Pyramid::new(device, levels);
    upload(queue, &pyramid.texture, source);
    let (out_tex, out_view) = output_texture(device);

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("pyramid test"),
    });
    pipeline.encode_downsample_chain(&mut encoder, device, pyramid.target(), BlendSpace::Linear);
    pipeline.encode_resolve(
        &mut encoder,
        device,
        &PyramidResolveParams {
            source: pyramid.target(),
            target: &out_view,
            ramp,
            element_origin: [0.0, 0.0],
            element_size: [W as f32, H as f32],
            sigma_px,
            variance_scale,
            filter_space: BlendSpace::Linear,
        },
    );
    let readback = TextureReadback::new(device, W, H).expect("readback");
    readback.copy_texture_to_buffer(&mut encoder, &out_tex);
    queue.submit(Some(encoder.finish()));
    readback.read_pixels_blocking(device).expect("readback")
}

/// The separable Gaussian at `sigma` over `source`, for the σ comparison.
fn gaussian(harness: &CompositorTestHarness, source: &[u8], sigma: f32) -> Vec<u8> {
    let device = harness.device();
    let queue = harness.queue();
    let blur = BlurPipeline::new(device, wgpu::TextureFormat::Rgba8Unorm);
    let pyramid = Pyramid::new(device, 1);
    upload(queue, &pyramid.texture, source);
    let (_ping_tex, ping_view) = output_texture(device);
    let (pong_tex, pong_view) = output_texture(device);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("gaussian reference"),
    });
    fn params<'a>(
        source: &'a wgpu::TextureView,
        target: &'a wgpu::TextureView,
        sigma: f32,
    ) -> BlurPassParams<'a> {
        BlurPassParams {
            source,
            target,
            width: W,
            height: H,
            sigma,
            filter_space: BlendSpace::Linear,
        }
    }
    blur.encode_horizontal_pass(
        &mut encoder,
        device,
        &params(&pyramid.view, &ping_view, sigma),
    );
    blur.encode_vertical_pass(&mut encoder, device, &params(&ping_view, &pong_view, sigma));
    let readback = TextureReadback::new(device, W, H).expect("readback");
    readback.copy_texture_to_buffer(&mut encoder, &pong_tex);
    queue.submit(Some(encoder.finish()));
    readback.read_pixels_blocking(device).expect("readback")
}

/// Alpha profile of the middle row.
fn alpha_row(buf: &[u8]) -> Vec<f64> {
    let y = H / 2;
    (0..W)
        .map(|x| buf[((y * W + x) * 4 + 3) as usize] as f64)
        .collect()
}

/// Variance of a profile about its centroid, in px². The source bar has its
/// own `BAR_VARIANCE`, so a Gaussian σ fits `sqrt(var − BAR_VARIANCE)`.
fn profile_variance(profile: &[f64]) -> f64 {
    let mass: f64 = profile.iter().sum();
    let mean = profile
        .iter()
        .enumerate()
        .map(|(x, v)| x as f64 * v)
        .sum::<f64>()
        / mass;
    profile
        .iter()
        .enumerate()
        .map(|(x, v)| (x as f64 - mean).powi(2) * v)
        .sum::<f64>()
        / mass
}

fn fitted_sigma(profile: &[f64]) -> f64 {
    (profile_variance(profile) - BAR_VARIANCE).max(0.0).sqrt()
}

/// Everything on the far side of a degenerate ramp reads 1 — the whole
/// element at full σ.
fn full_ramp() -> BlurRamp {
    BlurRamp::linear([0.5, 0.5], [0.5, 0.5])
}

// ---------------------------------------------------------------------------
// 1. Calibration: each isolated level's measured variance pins the constant.
// ---------------------------------------------------------------------------

/// With `variance_scale = 1` a σ equal to the model's own value for level `k`
/// resolves at exactly `lod = k`, so the output is that level alone,
/// reconstructed. Its variance over the model's prediction is the correction
/// the shipped constant must equal.
#[test]
#[ignore = "requires GPU backend"]
fn pyramid_levels_match_the_variance_model_within_the_pinned_scale() {
    let harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let bar = bar_image();
    let mut scales = Vec::new();
    for level in 1..=6u32 {
        let sigma = model_variance(level).sqrt() as f32;
        let out = resolve(&harness, &bar, full_ramp(), sigma, 1.0);
        let measured = profile_variance(&alpha_row(&out)) - BAR_VARIANCE;
        let scale = measured / model_variance(level);
        println!("level {level}: σ_model {sigma:.3}  var_measured {measured:.3}  scale {scale:.4}");
        scales.push(scale);
    }
    let mean = scales.iter().sum::<f64>() / scales.len() as f64;
    println!("mean variance scale {mean:.4} (shipped {PYRAMID_VARIANCE_SCALE})");
    for (i, s) in scales.iter().enumerate() {
        assert!(
            (s - PYRAMID_VARIANCE_SCALE as f64).abs() / PYRAMID_VARIANCE_SCALE as f64 <= 0.08,
            "level {}: measured scale {s:.4} is off the shipped constant by more than 8%",
            i + 1
        );
    }
    assert!(
        (mean - PYRAMID_VARIANCE_SCALE as f64).abs() / PYRAMID_VARIANCE_SCALE as f64 <= 0.03,
        "mean scale {mean:.4} drifted from the shipped constant by more than 3%; \
         update PYRAMID_VARIANCE_SCALE"
    );
}

// ---------------------------------------------------------------------------
// 2. The sharp end reproduces the source.
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires GPU backend"]
fn ramp_value_zero_reads_the_source_exactly() {
    let harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let src = detailed_image();
    // A ramp that starts beyond the right edge: every pixel projects behind
    // `from`, so the whole element reads 0.
    let ramp = BlurRamp::linear([2.0, 0.5], [3.0, 0.5]);
    let out = resolve(&harness, &src, ramp, 32.0, PYRAMID_VARIANCE_SCALE);
    let worst = src
        .iter()
        .zip(&out)
        .map(|(a, b)| (*a as i32 - *b as i32).abs())
        .max()
        .unwrap_or(0);
    assert!(
        worst <= 1,
        "ramp value 0 should be exact; worst byte error {worst}"
    );
}

// ---------------------------------------------------------------------------
// 3. The blurred end has the requested σ.
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires GPU backend"]
fn full_ramp_matches_the_gaussian_sigma() {
    let harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let bar = bar_image();
    for sigma in [2.0f32, 4.0, 8.0, 16.0, 32.0] {
        let out = resolve(&harness, &bar, full_ramp(), sigma, PYRAMID_VARIANCE_SCALE);
        let reference = gaussian(&harness, &bar, sigma);
        let fitted = fitted_sigma(&alpha_row(&out));
        let fitted_ref = fitted_sigma(&alpha_row(&reference));
        println!("σ {sigma}: pyramid fit {fitted:.3}, gaussian fit {fitted_ref:.3}");
        assert!(
            (fitted - sigma as f64).abs() / sigma as f64 <= 0.05,
            "σ {sigma}: pyramid blur fits σ {fitted:.3}, more than 5% off"
        );
        // Both spread the same energy: the bar's mass is conserved.
        let mass_out: f64 = alpha_row(&out).iter().sum();
        let mass_ref: f64 = alpha_row(&reference).iter().sum();
        assert!(
            (mass_out - mass_ref).abs() / mass_ref <= 0.03,
            "σ {sigma}: mass {mass_out:.1} vs gaussian {mass_ref:.1}"
        );
    }
}

// ---------------------------------------------------------------------------
// 4. Along a ramp the blur only grows.
// ---------------------------------------------------------------------------

/// A comb of one-pixel bars every 32 px under a horizontal ramp: local
/// contrast (peak minus trough per period) must fall monotonically left to
/// right, with a small tolerance for the reconstruction's own texel phase.
#[test]
#[ignore = "requires GPU backend"]
fn linear_ramp_blurs_monotonically() {
    let harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    const PERIOD: u32 = 32;
    let mut comb = vec![0u8; (W * H * 4) as usize];
    for y in 0..H {
        for x in (PERIOD / 2..W).step_by(PERIOD as usize) {
            let i = ((y * W + x) * 4) as usize;
            comb[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
    }
    let out = resolve(
        &harness,
        &comb,
        BlurRamp::horizontal(),
        12.0,
        PYRAMID_VARIANCE_SCALE,
    );
    let row = alpha_row(&out);
    let contrasts: Vec<f64> = (0..W / PERIOD)
        .map(|p| {
            let seg = &row[(p * PERIOD) as usize..((p + 1) * PERIOD) as usize];
            let max = seg.iter().cloned().fold(0.0, f64::max);
            let min = seg.iter().cloned().fold(255.0, f64::min);
            max - min
        })
        .collect();
    println!("period contrasts: {contrasts:?}");
    assert!(contrasts[0] > 250.0, "the sharp end keeps the bar crisp");
    assert!(
        *contrasts.last().expect("periods") < 10.0,
        "the blurred end flattens the comb"
    );
    for pair in contrasts.windows(2) {
        assert!(
            pair[1] <= pair[0] + 2.0,
            "contrast rose along the ramp: {:.1} → {:.1}",
            pair[0],
            pair[1]
        );
    }
}
