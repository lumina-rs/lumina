//! Filter color-space behavior: blurs in `BlendSpace::Linear` average light,
//! blurs in `BlendSpace::Srgb` average gamma-encoded values (the browser
//! behavior, with its dark fringe at bright-dark boundaries).
//!
//! The contract is measured on a black/white stripe field: any blur with
//! σ ≫ stripe period converges to the 50/50 mix of black and white *in its
//! working space* at every interior pixel, so the readout is
//! position-independent — encoded ~188 for linear light, ~128 for gamma
//! sRGB. (An edge-midpoint probe was tried first and abandoned: the blurred
//! profile sits ~2px off the geometric edge, so a fixed-position sample
//! measures geometry, not color space. A double conversion — decoding
//! already-linear values, the bug this branch fixed — would read ~224;
//! the linear assertions pin that regression out.)
//!
//! Two different fidelity regimes, both asserted below:
//!
//! - **Layer filters** (`Style::filter`, CSS `filter: blur()`) run at full
//!   resolution: their `Srgb` mode hits the pure gamma value.
//! - **Backdrop blur** copies the scene into globally half-res blur buffers
//!   through the hardware sampler, which mixes texels in *linear* light
//!   before the gamma-space blur ever runs (browsers downsample encoded
//!   values). `Srgb` backdrop output therefore lands part-way between pure
//!   gamma (128) and linear (188) on pixel-frequency content — measured
//!   ~147 on this fixture, identically across all three algorithms. Exact
//!   backdrop gamma needs a gamma-aware downsample blit or full-res
//!   buffers; tracked in the per-operation color-space plan.

use crate::common::pixel_at;
use lumina::api::{Color, Filter, View};
use lumina::backend::buffers::QuadInstance;
use lumina::compositor::{BackdropConfig, BackdropRegion, BlurAlgorithm};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;
use lumina::{BlendSpace, FilterChain, Radius, Space};

const W: u32 = 256;
const H: u32 = 128;

/// 16px vertical black stripes over a white clear: 50% black / 50% white.
/// Wide enough that the SDF edge antialiasing (~1px per side) and the
/// backdrop path's half-res downsample keep most texels at full black or
/// full white — a 1px-stripe version rasterises as flat grey and leaves the
/// blur nothing to mix.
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

fn assert_backdrop_mixes(algorithm: BlurAlgorithm) {
    let linear = backdrop_stripe_mix(algorithm, BlendSpace::Linear);
    assert!(
        (linear as i32 - 188).abs() <= 6,
        "{algorithm:?} linear blur: 50% black/white should encode to ~188, got {linear}"
    );

    // Diluted-gamma band: pure gamma is 128; the half-res linear downsample
    // pulls the measured value up to ~147 (see module docs). The band pins
    // both failure directions: a broken flag reads ~188 (linear), the old
    // double-conversion bug reads ~224.
    let srgb = backdrop_stripe_mix(algorithm, BlendSpace::Srgb);
    assert!(
        (128..=165).contains(&(srgb as i32)),
        "{algorithm:?} gamma backdrop blur should land in the diluted-gamma band \
         [128, 165] (pure gamma 128 + half-res linear-downsample dilution), got {srgb}"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn gaussian_backdrop_stripe_mix() {
    assert_backdrop_mixes(BlurAlgorithm::Gaussian);
}

#[test]
#[ignore = "requires GPU backend"]
fn kawase_backdrop_stripe_mix() {
    assert_backdrop_mixes(BlurAlgorithm::Kawase);
}

#[test]
#[ignore = "requires GPU backend"]
fn dual_filter_backdrop_stripe_mix() {
    assert_backdrop_mixes(BlurAlgorithm::DualFilter);
}

/// Renders a stripe-filled view carrying `filter: blur(24)` in the given
/// space through the real scene pipeline, and returns the center pixel.
/// The layer-filter chain works at full resolution, so unlike the backdrop
/// path there is no downsample dilution — `Srgb` must hit pure gamma.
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
    let linear = layer_blur_stripe_mix(BlendSpace::Linear);
    assert!(
        (linear as i32 - 188).abs() <= 6,
        "layer blur (linear): 50% black/white should encode to ~188, got {linear}"
    );

    let srgb = layer_blur_stripe_mix(BlendSpace::Srgb);
    assert!(
        (srgb as i32 - 128).abs() <= 6,
        "layer blur (srgb): 50% black/white should encode to ~128 (pure gamma, \
         browser parity), got {srgb}"
    );
}

/// Exploratory readout of every backdrop algorithm in both spaces — run with
/// `--nocapture` to see the raw values.
#[test]
#[ignore = "requires GPU backend"]
fn report_edge_midpoints() {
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
