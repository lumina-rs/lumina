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

use crate::common::blur::gaussian_blur;
use crate::common::frame::{Frame, linear_rgb};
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

const FRINGE_WIDTH: u32 = 320;
const FRINGE_HEIGHT: u32 = 240;
const FRINGE_SIGMA: f32 = 3.0;
const FRINGE_BACKGROUND: Color = Color::rgb(40, 40, 48);

/// The first strip lies above this row and the second below it, each with its
/// card's blur well clear of it.
const STRIP_SPLIT: u32 = 120;

/// Renders the fringe fixture: two strips, each a white card with a black
/// label, blurred `in linear light` above and `in gamma sRGB` below — or
/// unblurred, when `filtered` is false — over `background`, or over the bare
/// `clear` when it is `None`.
fn render_fringe(
    harness: &mut CompositorTestHarness,
    background: Option<Color>,
    clear: wgpu::Color,
    filtered: bool,
) -> Frame {
    use lumina::api::{TextAlign, TextValign};

    let strip = |space: BlendSpace, label: &'static str| {
        View::new()
            .with_style(move |s| {
                let s = s.width(280.0).height(96.0);
                if filtered {
                    s.filter(FilterChain::new(Filter::Blur(FRINGE_SIGMA)).filter_space(space))
                } else {
                    s
                }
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
        .with_style(move |s| {
            let s = s
                .width(FRINGE_WIDTH as f32)
                .height(FRINGE_HEIGHT as f32)
                .column()
                .center()
                .gap(Space::Px(16.0));
            match background {
                Some(color) => s.background(color),
                None => s,
            }
        })
        .child(strip(BlendSpace::Linear, "linear"))
        .child(strip(BlendSpace::Srgb, "srgb"));

    let mut tree = ViewTree::new(root).expect("tree");
    {
        let text_renderer = harness
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        tree.compute_layout_with_text(FRINGE_WIDTH as f32, FRINGE_HEIGHT as f32, text_renderer)
            .expect("layout");
    }
    let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 0.0);
    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    let pixels = harness
        .render_clipped_groups(&scene.quad_groups, clear)
        .expect("render fringe fixture");
    Frame::new(pixels, FRINGE_WIDTH, FRINGE_HEIGHT)
}

/// One plane per channel of a frame, plus its coverage: what the unfiltered
/// strips hold as a layer, read off them drawn over black and over white.
/// Over black a pixel stores its premultiplied colour; over white, that plus
/// `1 − α`.
struct Layer {
    premultiplied: [Vec<f32>; 3],
    alpha: Vec<f32>,
}

impl Layer {
    fn read(over_black: &Frame, over_white: &Frame) -> Self {
        let pixels: Vec<(u32, u32)> = over_black.coordinates().collect();
        let premultiplied = [0, 1, 2].map(|c| {
            pixels
                .iter()
                .map(|&(x, y)| over_black.linear(x, y)[c])
                .collect()
        });
        let alpha = pixels
            .iter()
            .map(|&(x, y)| {
                let (black, white) = (over_black.linear(x, y), over_white.linear(x, y));
                1.0 - (0..3).map(|c| white[c] - black[c]).sum::<f32>() / 3.0
            })
            .collect();
        Self {
            premultiplied,
            alpha,
        }
    }
}

/// The 8-bit sRGB encoding's continuous curve, and its inverse.
fn encode(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.max(0.0).powf(1.0 / 2.4) - 0.055
    }
}
fn decode(encoded: f32) -> f32 {
    if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// The same white card with a black label, blurred by σ 3 in each space over
/// a dark background. Every pixel of the linear strip is the layer's
/// premultiplied colour and coverage blurred in linear light and laid over
/// the background. In the sRGB strip, wherever the blur reads only opaque
/// layer — around the label — it averages encoded values, which darkens the
/// label's halo against linear light: the browser's fringe.
#[test]
#[ignore = "requires GPU backend"]
fn layer_blur_fringe_follows_its_filter_space() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(
        FRINGE_WIDTH,
        FRINGE_HEIGHT,
    ))
    .expect("create harness");

    let layer = Layer::read(
        &render_fringe(&mut harness, None, wgpu::Color::BLACK, false),
        &render_fringe(&mut harness, None, wgpu::Color::WHITE, false),
    );
    let frame = render_fringe(
        &mut harness,
        Some(FRINGE_BACKGROUND),
        wgpu::Color::BLACK,
        true,
    );
    frame.capture("filter_space/layer_blur_fringe");

    let blur = |plane: &[f32]| gaussian_blur(plane, FRINGE_WIDTH, FRINGE_HEIGHT, FRINGE_SIGMA);
    let alpha = blur(&layer.alpha);
    let linear = layer.premultiplied.clone().map(|plane| blur(&plane));
    let gamma = layer
        .premultiplied
        .clone()
        .map(|plane| blur(&plane.iter().map(|&v| encode(v)).collect::<Vec<_>>()));
    let background = linear_rgb(FRINGE_BACKGROUND);
    let index = |x: u32, y: u32| (y * FRINGE_WIDTH + x) as usize;

    // The layer's targets are the 8-bit render format, so the content and each
    // blur pass round to a byte on the way.
    frame.assert_stores(2, "the strip blurred in linear light", |x, y| {
        let i = index(x, y);
        (y < STRIP_SPLIT)
            .then(|| [0, 1, 2].map(|c| linear[c][i] + (1.0 - alpha[i]) * background[c]))
    });
    frame.assert_stores(2, "the label blurred in gamma sRGB", |x, y| {
        let i = index(x, y);
        (y >= STRIP_SPLIT && alpha[i] > 0.999).then(|| [0, 1, 2].map(|c| decode(gamma[c][i])))
    });
    frame.assert_stores(
        0,
        "the background clear of the sRGB strip's card",
        |x, y| (y >= STRIP_SPLIT && alpha[index(x, y)] == 0.0).then_some(background),
    );

    // The fringe itself: around the label, gamma averaging reads darker than
    // linear light would.
    let (darker, label_halo) = frame
        .coordinates()
        .filter(|&(x, y)| y >= STRIP_SPLIT && alpha[index(x, y)] > 0.999)
        .map(|(x, y)| linear[0][index(x, y)] - frame.linear(x, y)[0])
        .filter(|&gap| gap > 0.01)
        .fold((0usize, 0.0_f32), |(n, worst), gap| (n + 1, worst.max(gap)));
    assert!(
        darker > 100 && label_halo > 0.05,
        "gamma averaging should darken the label's halo against linear light: {darker} \
         pixels darker, by up to {label_halo:.3}"
    );
}
