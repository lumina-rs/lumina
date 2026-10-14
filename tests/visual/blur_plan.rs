//! Sigma-exact blur planning — the proofs behind `blur_plan`.
//!
//! Three properties carry the feature:
//!   1. **Calibration.** Each algorithm's variance model has one measured
//!      constant. Running each pass count in isolation over a bar and fitting
//!      the variance pins it: a kernel change that moves it fails here.
//!   2. **The planner lands on σ.** For a spread of σ the planned passes fit
//!      σ within 5%, for Kawase and DualFilter alike.
//!   3. **`blur_radius` means σ end to end.** Through `render_with_backdrop`,
//!      every algorithm at `blur(8.0)` fits 8 within 8% at both capture scales,
//!      and the same radius on a narrow and a wide region fits the same σ.
//!
//! Pass-level renders run at linear `Rgba8Unorm`, like the pyramid's tests.

use lumina::BlendSpace;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::pipelines::{
    DUAL_FILTER_MAX_LEVELS, DUAL_FILTER_VARIANCE_SCALE, DualFilterPipeline, DualFilterPlan,
    KAWASE_MAX_ITERATIONS, KAWASE_VARIANCE_SCALE, KawasePipeline, KawasePlan,
    dual_filter_model_variance, dual_filter_plan, kawase_model_variance, kawase_plan,
};
use lumina::backend::readback::TextureReadback;
use lumina::compositor::{BackdropConfig, BackdropRegion, BlurAlgorithm};
use lumina::testing::CompositorTestHarness;

const W: u32 = 1024;
const H: u32 = 32;
const BAR: u32 = 16;
/// Variance of a bar spanning `BAR` whole texels: the discrete uniform
/// `(N² − 1)/12`, not the continuous `N²/12`.
const BAR_VARIANCE: f64 = (BAR * BAR - 1) as f64 / 12.0;

fn texture(device: &wgpu::Device, label: &str) -> (wgpu::Texture, wgpu::TextureView) {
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
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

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

/// Runs the Kawase passes of `plan` over the bar and returns the result row.
fn kawase_profile(harness: &CompositorTestHarness, plan: KawasePlan) -> Vec<f64> {
    let device = harness.device();
    let queue = harness.queue();
    let pipeline = KawasePipeline::new(device, wgpu::TextureFormat::Rgba8Unorm);
    let (a_tex, a_view) = texture(device, "kawase a");
    let (b_tex, b_view) = texture(device, "kawase b");
    upload(queue, &a_tex, &bar_image());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("kawase plan test"),
    });
    let in_a = pipeline.encode_blur_isolated(
        &mut encoder,
        device,
        &a_view,
        &b_view,
        W,
        H,
        plan,
        BlendSpace::Linear,
    );
    let readback = TextureReadback::new(device, W, H).expect("readback");
    readback.copy_texture_to_buffer(&mut encoder, if in_a { &a_tex } else { &b_tex });
    queue.submit(Some(encoder.finish()));
    row(
        &readback.read_pixels_blocking(device).expect("readback"),
        W,
        3,
    )
}

/// Runs the DualFilter passes of `plan` over the bar and returns the result row.
fn dual_filter_profile(harness: &CompositorTestHarness, plan: DualFilterPlan) -> Vec<f64> {
    let device = harness.device();
    let queue = harness.queue();
    let pipeline = DualFilterPipeline::new(device, wgpu::TextureFormat::Rgba8Unorm);
    let (a_tex, a_view) = texture(device, "dual a");
    let (b_tex, b_view) = texture(device, "dual b");
    upload(queue, &a_tex, &bar_image());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("dual filter plan test"),
    });
    let ok = pipeline
        .encode_blur_isolated(
            &mut encoder,
            device,
            0,
            &a_view,
            &b_view,
            W,
            H,
            plan,
            BlendSpace::Linear,
        )
        .expect("pyramid within the device");
    assert!(ok, "pyramid should build for {W}x{H}");
    let readback = TextureReadback::new(device, W, H).expect("readback");
    readback.copy_texture_to_buffer(&mut encoder, &b_tex);
    queue.submit(Some(encoder.finish()));
    row(
        &readback.read_pixels_blocking(device).expect("readback"),
        W,
        3,
    )
}

/// Channel `c` of the middle row of a `width`-wide RGBA8 buffer.
fn row(buf: &[u8], width: u32, c: usize) -> Vec<f64> {
    let y = H / 2;
    (0..width)
        .map(|x| buf[((y * width + x) * 4) as usize + c] as f64)
        .collect()
}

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

// ---------------------------------------------------------------------------
// 1. Calibration
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires GPU backend"]
fn kawase_passes_match_the_variance_model_within_the_pinned_scale() {
    let harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let mut scales = Vec::new();
    for n in 1..=KAWASE_MAX_ITERATIONS {
        let plan = KawasePlan {
            iterations: n,
            offset_scale: 1.0,
        };
        let measured = profile_variance(&kawase_profile(&harness, plan)) - BAR_VARIANCE;
        let scale = measured / kawase_model_variance(n, 1.0) as f64;
        println!("kawase n={n}: var {measured:.3}  scale {scale:.4}");
        scales.push(scale);
    }
    let mean = scales.iter().sum::<f64>() / scales.len() as f64;
    println!("kawase mean scale {mean:.4} (shipped {KAWASE_VARIANCE_SCALE})");
    for (i, s) in scales.iter().enumerate() {
        assert!(
            (s - KAWASE_VARIANCE_SCALE as f64).abs() / KAWASE_VARIANCE_SCALE as f64 <= 0.08,
            "kawase n={}: measured scale {s:.4} is off the shipped constant by more than 8%",
            i + 1
        );
    }
    assert!(
        (mean - KAWASE_VARIANCE_SCALE as f64).abs() / KAWASE_VARIANCE_SCALE as f64 <= 0.03,
        "kawase mean scale {mean:.4} drifted; update KAWASE_VARIANCE_SCALE"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn dual_filter_levels_match_the_variance_model_within_the_pinned_scale() {
    let harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let mut scales = Vec::new();
    for n in 1..=DUAL_FILTER_MAX_LEVELS {
        let plan = DualFilterPlan {
            levels: n,
            offset: 1.0,
        };
        let measured = profile_variance(&dual_filter_profile(&harness, plan)) - BAR_VARIANCE;
        let scale = measured / dual_filter_model_variance(n, 1.0) as f64;
        println!("dual n={n}: var {measured:.3}  scale {scale:.4}");
        scales.push(scale);
    }
    let mean = scales.iter().sum::<f64>() / scales.len() as f64;
    println!("dual mean scale {mean:.4} (shipped {DUAL_FILTER_VARIANCE_SCALE})");
    for (i, s) in scales.iter().enumerate() {
        assert!(
            (s - DUAL_FILTER_VARIANCE_SCALE as f64).abs() / DUAL_FILTER_VARIANCE_SCALE as f64
                <= 0.08,
            "dual n={}: measured scale {s:.4} is off the shipped constant by more than 8%",
            i + 1
        );
    }
    assert!(
        (mean - DUAL_FILTER_VARIANCE_SCALE as f64).abs() / DUAL_FILTER_VARIANCE_SCALE as f64
            <= 0.03,
        "dual mean scale {mean:.4} drifted; update DUAL_FILTER_VARIANCE_SCALE"
    );
}

// ---------------------------------------------------------------------------
// 2. The planner lands on σ
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires GPU backend"]
fn planned_kawase_fits_the_requested_sigma() {
    let harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    for sigma in [1.5f32, 3.0, 6.0, 9.0, 11.0] {
        let plan = kawase_plan(sigma).expect("within Kawase's reach");
        let fitted = fitted_sigma(&kawase_profile(&harness, plan));
        println!("kawase σ {sigma}: plan {plan:?} fits {fitted:.3}");
        assert!(
            (fitted - sigma as f64).abs() / sigma as f64 <= 0.05,
            "kawase σ {sigma}: fitted {fitted:.3}, more than 5% off"
        );
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn planned_dual_filter_fits_the_requested_sigma() {
    let harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    for sigma in [3.0f32, 6.0, 12.0, 24.0, 30.0] {
        let plan = dual_filter_plan(sigma);
        let fitted = fitted_sigma(&dual_filter_profile(&harness, plan));
        println!("dual σ {sigma}: plan {plan:?} fits {fitted:.3}");
        assert!(
            (fitted - sigma as f64).abs() / sigma as f64 <= 0.05,
            "dual σ {sigma}: fitted {fitted:.3}, more than 5% off"
        );
    }
}

// ---------------------------------------------------------------------------
// 3. blur_radius means σ end to end
// ---------------------------------------------------------------------------

const SCENE_W: u32 = 1024;
const SCENE_H: u32 = 48;

/// A white bar on black through a backdrop region of `region_w` logical px
/// centred on the bar, blurred by `algorithm` at `radius` and `capture`.
fn backdrop_bar_profile(
    algorithm: BlurAlgorithm,
    radius: f32,
    capture: f32,
    region_w: f32,
) -> Vec<f64> {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(SCENE_W, SCENE_H)).expect("create harness");
    let background = [
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(SCENE_W as f32, SCENE_H as f32)
            .color(Color::BLACK),
        QuadInstance::new()
            .at((SCENE_W / 2 - BAR / 2) as f32, 0.0)
            .size(BAR as f32, SCENE_H as f32)
            .color(Color::WHITE),
    ];
    let config = BackdropConfig::default()
        .blur_radius(radius)
        .algorithm(algorithm)
        .capture_scale(capture);
    let x = SCENE_W as f32 / 2.0 - region_w / 2.0;
    let regions = [BackdropRegion::new(
        x,
        0.0,
        region_w,
        SCENE_H as f32,
        config,
    )];
    let pixels = harness
        .render_with_backdrop(&background, &regions, &[], wgpu::Color::BLACK)
        .expect("render");
    // The blur runs in linear light and the surface stores sRGB; decoding
    // the bytes recovers the linear filter of the bar, whose moments are the
    // kernel's. Fitting the encoded bytes would read the lifted tails as
    // extra blur.
    let y = SCENE_H / 2;
    (0..SCENE_W)
        .map(|px| srgb_to_linear(pixels[((y * SCENE_W + px) * 4) as usize]))
        .collect()
}

fn srgb_to_linear(byte: u8) -> f64 {
    let s = byte as f64 / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn every_algorithm_renders_the_requested_sigma_at_both_capture_scales() {
    for algorithm in [
        BlurAlgorithm::Gaussian,
        BlurAlgorithm::Kawase,
        BlurAlgorithm::DualFilter,
    ] {
        for capture in [0.5f32, 1.0] {
            let fitted = fitted_sigma(&backdrop_bar_profile(algorithm, 8.0, capture, 600.0));
            println!("{algorithm:?} at capture {capture}: blur(8) fits σ {fitted:.3}");
            assert!(
                (fitted - 8.0).abs() / 8.0 <= 0.08,
                "{algorithm:?} at capture {capture}: fitted {fitted:.3}, more than 8% off 8"
            );
        }
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn the_same_radius_blurs_narrow_and_wide_regions_alike() {
    let narrow = fitted_sigma(&backdrop_bar_profile(
        BlurAlgorithm::Kawase,
        6.0,
        0.5,
        120.0,
    ));
    let wide = fitted_sigma(&backdrop_bar_profile(
        BlurAlgorithm::Kawase,
        6.0,
        0.5,
        1000.0,
    ));
    println!("blur(6): narrow region fits {narrow:.3}, wide region fits {wide:.3}");
    assert!(
        (narrow - wide).abs() / wide <= 0.05,
        "region size changed the blur: {narrow:.3} vs {wide:.3}"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn a_region_flush_with_the_viewport_edge_keeps_its_sigma() {
    // The region spans the scene's full height, so the padded box is clamped
    // top and bottom and the copy is a thin strip in its slot. The blit
    // duplicates the scene's edge rows into the rest of the slot; were the
    // strip surrounded by transparent black instead, the pyramid's deep
    // levels would lose most of their taps to it and hand back a hollowed
    // kernel with a sharp core, fitting σ 33 here rather than 50.
    for algorithm in [BlurAlgorithm::DualFilter, BlurAlgorithm::Gaussian] {
        let profile = backdrop_bar_profile(algorithm, 50.0, 0.5, 600.0);
        let fitted = fitted_sigma(&profile);
        let centre = (SCENE_W / 2) as usize;
        let peak = profile[centre];
        // Two pixels outside the bar: a σ-50 blur drops ~2% here, a surviving
        // sharp core drops by most of the peak.
        let shoulder = profile[centre + BAR as usize / 2 + 2];
        println!(
            "{algorithm:?} at the viewport edge: blur(50) fits σ {fitted:.2}, peak {peak:.4}, shoulder {shoulder:.4}"
        );
        assert!(
            (fitted - 50.0).abs() / 50.0 <= 0.05,
            "{algorithm:?}: fitted {fitted:.2}, more than 5% off 50"
        );
        assert!(
            peak - shoulder < 0.1 * peak,
            "{algorithm:?}: a sharp core of the bar survives the blur ({peak:.4} vs {shoulder:.4})"
        );
    }
}
