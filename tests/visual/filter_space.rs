//! Filter color-space behavior: blurs in `BlendSpace::Linear` average light,
//! blurs in `BlendSpace::Srgb` average gamma-encoded values (the browser
//! behavior, with its dark fringe at bright-dark boundaries).
//!
//! The contract is measured on a black/white stripe field: any blur with
//! σ ≫ stripe period converges to the 50/50 mix of black and white *in its
//! working space* at every interior pixel, so the readout is
//! position-independent — encoded 187.5 for linear light, 127.5 for gamma
//! sRGB. (An edge-midpoint probe was tried first and abandoned: the blurred
//! profile sits ~2px off the geometric edge, so a fixed-position sample
//! measures geometry, not color space.)
//!
//! Under linear compositing the working textures are sRGB-format: the
//! hardware decodes every read, and a gamma blur re-encodes each tap in the
//! shader. That is exact only where nothing averages texels before the
//! shader sees them:
//!
//! - **Layer filters** (`Style::filter`, CSS `filter: blur()`) and the
//!   **Gaussian backdrop blur** tap texel centres, so `Srgb` hits pure gamma.
//! - **Kawase and DualFilter** tap between texels: the hardware averages the
//!   texels under a tap in linear light before the shader encodes it, so
//!   `Srgb` lands part-way to linear.
//! - **The backdrop capture** copies the scene into its blur slot at
//!   `capture_scale` (0.5 by default) through the same filter, averaging
//!   each 2×2 footprint in linear light. The stripes' edges fall on even
//!   pixels, so every footprint stays inside one stripe and the capture
//!   stays out of these readouts; shifted by a pixel, the Gaussian reads 135
//!   on an RTX 5090.
//!
//! Exact gamma for the last two needs the averaging done on encoded values,
//! through the textures' non-sRGB views — which is how gamma compositing
//! already blurs: its textures hold encoded bytes, and every path is exact.

use crate::common::pixel_at;
use lumina::api::{Color, Filter, View};
use lumina::backend::buffers::QuadInstance;
use lumina::compositor::{BackdropConfig, BackdropRegion, BlurAlgorithm};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;
use lumina::{BlendSpace, FilterChain, Radius, Space};

const W: u32 = 256;
const H: u32 = 128;

/// The stripes' 50/50 mix averaged as encoded values: 127.5, which renderers
/// round either way (an RTX 5090 reads 128; lavapipe and an M4 read 127).
const GAMMA_MIX: i32 = 128;

/// The 50/50 mix averaged in linear light, then encoded: 187.5.
const LINEAR_MIX: i32 = 188;

/// Kawase's and DualFilter's gamma mix, diluted by their between-texel taps
/// (see the module docs): 163 on an RTX 5090, 164 on lavapipe. Measured, not
/// derived; once their taps average encoded values it is `GAMMA_MIX`.
const DILUTED_GAMMA_MIX: i32 = 164;

/// How far a readout may sit from its expected mix: room for rounding, well
/// short of the next value a blur could read — gamma 128, diluted 164,
/// linear 188, or ~224 from decoding already-linear values.
const MIX_TOLERANCE: i32 = 6;

fn assert_mix(readout: u8, expected: i32, blur: &str) {
    assert!(
        (i32::from(readout) - expected).abs() <= MIX_TOLERANCE,
        "{blur}: 50% black/white should read {expected} ± {MIX_TOLERANCE}, got {readout}"
    );
}

/// 16px vertical black stripes over a white clear: 50% black / 50% white.
/// Wide enough that the SDF edge antialiasing (~1px per side) keeps most
/// texels at full black or full white — a 1px-stripe version rasterises as
/// flat grey and leaves the blur nothing to mix. Every edge is on an even
/// pixel, for the backdrop capture (see the module docs).
fn stripe_background() -> Vec<QuadInstance> {
    (0..W / 32)
        .map(|i| {
            QuadInstance::new()
                .at((i * 32) as f32, 0.0)
                .size(16.0, H as f32)
                .color(Color::BLACK)
        })
        .collect()
}

/// Renders a full-canvas backdrop blur over the stripe field and returns the
/// center pixel's red channel — the space-revealing half-mix value.
fn backdrop_stripe_mix(algorithm: BlurAlgorithm, filter_space: BlendSpace) -> u8 {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");

    // Pure blur: no tint, no vibrancy, no noise — the sampled pixel must be
    // the blur's own output, nothing composited on top. σ ≫ the 32px stripe
    // period, so the field fully converges to the half-mix.
    let config = BackdropConfig {
        blur_radius: 24.0,
        algorithm,
        filter_space,
        vibrancy: 1.0,
        brightness: 0.0,
        noise_intensity: 0.0,
        ..BackdropConfig::default()
    };
    let regions = [BackdropRegion::new(0.0, 0.0, W as f32, H as f32, config)];

    let pixels = harness
        .render_with_backdrop(&stripe_background(), &regions, &[], wgpu::Color::WHITE)
        .expect("render backdrop");
    pixel_at(&pixels, W / 2, H / 2, W).expect("center in bounds")[0]
}

fn assert_backdrop_mixes(algorithm: BlurAlgorithm, gamma_mix: i32) {
    assert_mix(
        backdrop_stripe_mix(algorithm, BlendSpace::Linear),
        LINEAR_MIX,
        &format!("{algorithm:?} backdrop blur (linear)"),
    );
    assert_mix(
        backdrop_stripe_mix(algorithm, BlendSpace::Srgb),
        gamma_mix,
        &format!("{algorithm:?} backdrop blur (srgb)"),
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn gaussian_backdrop_stripe_mix() {
    assert_backdrop_mixes(BlurAlgorithm::Gaussian, GAMMA_MIX);
}

#[test]
#[ignore = "requires GPU backend"]
fn kawase_backdrop_stripe_mix() {
    assert_backdrop_mixes(BlurAlgorithm::Kawase, DILUTED_GAMMA_MIX);
}

#[test]
#[ignore = "requires GPU backend"]
fn dual_filter_backdrop_stripe_mix() {
    assert_backdrop_mixes(BlurAlgorithm::DualFilter, DILUTED_GAMMA_MIX);
}

/// Renders a stripe-filled view carrying `filter: blur(24)` in the given
/// space through the real scene pipeline, and returns the center pixel.
fn layer_blur_stripe_mix(filter_space: BlendSpace) -> u8 {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");

    let mut root = View::new().with_style(|s| {
        s.width(W as f32)
            .height(H as f32)
            .background(Color::WHITE)
            .filter(FilterChain::new(Filter::Blur(24.0)).filter_space(filter_space))
    });
    for i in 0..W / 32 {
        root = root.child(View::new().with_style(move |s| {
            s.absolute()
                .left((i * 32) as f32)
                .top(0.0)
                .width(16.0)
                .height(H as f32)
                .background(Color::BLACK)
        }));
    }

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);

    let pixels = harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::WHITE)
        .expect("render layer blur");
    pixel_at(&pixels, W / 2, H / 2, W).expect("center in bounds")[0]
}

#[test]
#[ignore = "requires GPU backend"]
fn layer_blur_respects_filter_space() {
    assert_mix(
        layer_blur_stripe_mix(BlendSpace::Linear),
        LINEAR_MIX,
        "layer blur (linear)",
    );
    assert_mix(
        layer_blur_stripe_mix(BlendSpace::Srgb),
        GAMMA_MIX,
        "layer blur (srgb)",
    );
}

/// Exploratory readout of every blur in both spaces — run with
/// `--nocapture` to see the raw values.
#[test]
#[ignore = "requires GPU backend"]
fn report_stripe_mixes() {
    for algorithm in [
        BlurAlgorithm::Gaussian,
        BlurAlgorithm::Kawase,
        BlurAlgorithm::DualFilter,
    ] {
        for space in [BlendSpace::Linear, BlendSpace::Srgb] {
            let mix = backdrop_stripe_mix(algorithm, space);
            println!("{algorithm:?} / {space:?}: mix = {mix}");
        }
    }
    for space in [BlendSpace::Linear, BlendSpace::Srgb] {
        println!(
            "LayerBlur / {space:?}: mix = {}",
            layer_blur_stripe_mix(space)
        );
    }
}

/// Golden: the same white-card-plus-label content blurred by two sibling
/// layer filters — `in linear light` above, `in gamma sRGB` below. The gamma
/// copy shows the browser's characteristic dark fringe where the blur
/// crosses the card's bright-dark boundary; that fringe *is* the documented
/// trade-off of `BlendSpace::Srgb`, pinned here on purpose.
#[test]
#[ignore = "requires GPU backend"]
fn golden_layer_blur_fringe() {
    use lumina::api::{TextAlign, TextValign};

    const GW: u32 = 320;
    const GH: u32 = 240;

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(GW, GH)).expect("create harness");

    let strip = |space: BlendSpace, label: &'static str| {
        View::new()
            .with_style(move |s| {
                s.width(280.0)
                    .height(96.0)
                    .filter(FilterChain::new(Filter::Blur(3.0)).filter_space(space))
            })
            .child(
                View::new()
                    .with_style(|s| {
                        s.absolute()
                            .left(60.0)
                            .top(18.0)
                            .width(160.0)
                            .height(60.0)
                            .background(Color::WHITE)
                            .corner_radius(Radius::Px(10.0))
                    })
                    .text(label)
                    .text_color(Color::BLACK)
                    .text_align(TextAlign::Center)
                    .text_valign(TextValign::Center),
            )
    };

    let root = View::new()
        .with_style(|s| {
            s.width(GW as f32)
                .height(GH as f32)
                .background(Color::rgb(40, 40, 48))
                .column()
                .center()
                .gap(Space::Px(16.0))
        })
        .child(strip(BlendSpace::Linear, "linear"))
        .child(strip(BlendSpace::Srgb, "srgb"));

    let mut tree = ViewTree::new(root).expect("tree");
    {
        let text_renderer = harness
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        tree.compute_layout_with_text(GW as f32, GH as f32, text_renderer)
            .expect("layout");
    }
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);

    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    let result = harness
        .render_clipped_groups_and_compare(
            "filter_space/layer_blur_fringe",
            &scene.quad_groups,
            wgpu::Color::BLACK,
        )
        .expect("render fringe fixture");

    assert!(
        result.matches,
        "layer blur fringe golden regressed: {:.2}% of pixels differ",
        result.diff_percentage()
    );
}
