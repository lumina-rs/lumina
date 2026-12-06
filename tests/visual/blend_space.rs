//! Blend-space behavior: `BlendSpace::Linear` composites physical light
//! (Lumina's default); `BlendSpace::Srgb` composites gamma-encoded bytes,
//! the way browsers blend SDR content.
//!
//! The blend space is derived from the render format (`BlendSpace::of_format`)
//! — an sRGB-view target blends linearly in hardware; a raw UNORM target
//! blends stored bytes with fragments gamma-encoding their output. Tests
//! select the space through `HeadlessConfig::format`.
//!
//! The acceptance number comes from the gel-button investigation:
//! CSS `rgba(0,65,184,.625)` over white renders `(96,136,211)` in a browser
//! and `(168,174,215)` in linear light. Expectations below are *computed*
//! from the transfer functions rather than hard-coded, with the browser
//! triple double-checked explicitly.

use crate::common::frame::Frame;
use crate::common::pixel_at;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::HeadlessConfig;
use lumina::testing::CompositorTestHarness;
use lumina::{Radius, Space};

const W: u32 = 128;
const H: u32 = 128;

/// The gel body fill: CSS `rgba(0, 65, 184, 0.625)`.
fn gel_blue() -> Color {
    Color::srgba(0.0, 65.0 / 255.0, 184.0 / 255.0, 0.625)
}

// IEC 61966-2-1 transfer functions, f64, for computing expectations.
fn dec(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}
fn enc(l: f64) -> f64 {
    if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}
fn to_byte(v: f64) -> i32 {
    (v * 255.0).round() as i32
}

/// `src` (encoded rgb + alpha) OVER `dst` (encoded rgb), blending encoded
/// bytes — browser SDR compositing.
fn gamma_over(src: [f64; 4], dst: [f64; 3]) -> [f64; 3] {
    let a = src[3];
    [0, 1, 2].map(|i| src[i] * a + dst[i] * (1.0 - a))
}

/// The same OVER on decoded light, re-encoded — Lumina's linear default.
fn linear_over(src: [f64; 4], dst: [f64; 3]) -> [f64; 3] {
    let a = src[3];
    [0, 1, 2].map(|i| enc(dec(src[i]) * a + dec(dst[i]) * (1.0 - a)))
}

const GEL_SRC: [f64; 4] = [0.0, 65.0 / 255.0, 184.0 / 255.0, 0.625];
const WHITE3: [f64; 3] = [1.0, 1.0, 1.0];
const SHINE_SRC: [f64; 4] = [1.0, 1.0, 1.0, 0.3];

fn render_center(harness: &mut CompositorTestHarness, quads: &[QuadInstance]) -> [u8; 4] {
    let pixels = harness
        .render_simple(quads, wgpu::Color::WHITE)
        .expect("render");
    pixel_at(&pixels, W / 2, H / 2, W).expect("center in bounds")
}

fn assert_rgb(actual: [u8; 4], expected: [f64; 3], tol: i32, what: &str) {
    for i in 0..3 {
        let e = to_byte(expected[i]);
        let a = actual[i] as i32;
        assert!(
            (a - e).abs() <= tol,
            "{what}: channel {i} expected ~{e}, got {a} (full pixel {actual:?})"
        );
    }
}

/// Single-blend gel blue, stacked white shine, and dark linear clear in both
/// blend spaces, sharing one linear and one gamma harness.
#[test]
#[ignore = "requires GPU backend"]
fn gel_shine_and_clear_select_blend_space() {
    let mut gamma_harness = pollster::block_on(CompositorTestHarness::with_config(
        HeadlessConfig::new(W, H).format(wgpu::TextureFormat::Rgba8Unorm),
    ))
    .expect("create gamma harness");
    let mut linear_harness = pollster::block_on(CompositorTestHarness::with_config(
        HeadlessConfig::new(W, H).format(wgpu::TextureFormat::Rgba8UnormSrgb),
    ))
    .expect("create linear harness");

    // 1. Single-blend acceptance number: gel blue over white reads the
    // browser's bytes under gamma compositing and the linear-light bytes under
    // the default — both computed, with the browser triple cross-checked.
    let body = [QuadInstance::new()
        .at(0.0, 0.0)
        .size(W as f32, H as f32)
        .color(gel_blue())];

    let gamma = render_center(&mut gamma_harness, &body);
    let expected_gamma = gamma_over(GEL_SRC, WHITE3);
    assert_rgb(
        gamma,
        expected_gamma,
        1,
        "gamma blend of gel blue over white",
    );
    // The browser cross-check from the gel investigation.
    assert_eq!(
        expected_gamma.map(to_byte),
        [96, 136, 211],
        "computed gamma expectation should equal the browser-measured triple"
    );

    let linear = render_center(&mut linear_harness, &body);
    assert_rgb(
        linear,
        linear_over(GEL_SRC, WHITE3),
        2,
        "linear blend of gel blue over white",
    );

    // 2. Stacked shine: 30% white over the translucent body compounds two
    // blends, and the two spaces diverge hardest on the red channel.
    let quads = [
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(gel_blue()),
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(Color::srgba(1.0, 1.0, 1.0, 0.3)),
    ];

    let gamma = render_center(&mut gamma_harness, &quads);
    let expected_gamma = gamma_over(SHINE_SRC, gamma_over(GEL_SRC, WHITE3));
    assert_rgb(gamma, expected_gamma, 2, "gamma shine stack");

    let linear = render_center(&mut linear_harness, &quads);
    let expected_linear = linear_over(SHINE_SRC, linear_over(GEL_SRC, WHITE3));
    assert_rgb(linear, expected_linear, 2, "linear shine stack");

    // The divergence itself: the gamma-composited shine keeps the blue tint
    // (red stays far below linear's washed-out value).
    assert!(
        (linear[0] as i32) - (gamma[0] as i32) >= 15,
        "linear red should exceed gamma red substantially, got linear={} gamma={}",
        linear[0],
        gamma[0]
    );

    // 3. A linear-light clear must display the same under both blend spaces:
    // the sRGB-view target encodes on store, while the raw UNORM target needs
    // the compositor to encode the clear value itself. Both the flat planner
    // path (`render_simple`) and the clipped-group path are checked.
    // Linear 0.005 encodes to byte 16; stored raw it would read as byte 1.
    let dark = wgpu::Color {
        r: 0.005,
        g: 0.005,
        b: 0.005,
        a: 1.0,
    };
    let expected = to_byte(enc(0.005));

    for (format, harness) in [
        (wgpu::TextureFormat::Rgba8UnormSrgb, &mut linear_harness),
        (wgpu::TextureFormat::Rgba8Unorm, &mut gamma_harness),
    ] {
        let flat = harness.render_simple(&[], dark).expect("render flat");
        let flat = pixel_at(&flat, W / 2, H / 2, W).expect("center in bounds");
        let clipped = harness
            .render_clipped_groups(&[], dark)
            .expect("render clipped");
        let clipped = pixel_at(&clipped, W / 2, H / 2, W).expect("center in bounds");

        for (path, actual) in [("flat", flat), ("clipped", clipped)] {
            for (channel, &value) in actual.iter().take(3).enumerate() {
                let a = value as i32;
                assert!(
                    (a - expected).abs() <= 1,
                    "{format:?} {path} path: channel {channel} read {a}, expected {expected} \
                     (a raw, unencoded clear reads as 1)"
                );
            }
        }
    }
}

const FIXTURE_WIDTH: u32 = 320;
const FIXTURE_HEIGHT: u32 = 220;

/// The fixture's background, `(228, 228, 234)`, encoded.
const FIXTURE_BACKGROUND: [f64; 3] = [228.0 / 255.0, 228.0 / 255.0, 234.0 / 255.0];

/// One mixed-content fixture — translucent stack, simple gradient, text, and a
/// blurred layer composite — rendered on a target of `format`, which selects
/// the blend space. Laid out in a column centred in the frame: the card on rows
/// 18–106, the gradient strip on 118–146, the blurred strip on 158–202, each
/// 280 px wide from x = 20.
fn render_blend_space_fixture(format: wgpu::TextureFormat) -> Frame {
    use lumina::api::{Filter, TextAlign, TextValign, View};
    use lumina::layout::{InteractionContext, ViewTree};
    use lumina::{BlendSpace, FilterChain};

    let config = HeadlessConfig::new(FIXTURE_WIDTH, FIXTURE_HEIGHT).format(format);
    let mut harness = pollster::block_on(CompositorTestHarness::with_config_and_text(config))
        .expect("create harness");

    // Card: the gel body blue with a 30% white shine bar and a label —
    // the stacked-translucency case the two spaces disagree on hardest.
    let card = View::new()
        .with_style(|s| {
            s.width(280.0)
                .height(88.0)
                .background(gel_blue())
                .corner_radius(Radius::Px(12.0))
        })
        .child(View::new().with_style(|s| {
            s.absolute()
                .left(8.0)
                .top(6.0)
                .width(264.0)
                .height(34.0)
                .background(Color::srgba(1.0, 1.0, 1.0, 0.3))
                .corner_radius(Radius::Px(8.0))
        }))
        .text("blend space")
        .text_color(Color::BLACK)
        .text_align(TextAlign::Center)
        .text_valign(TextValign::Center);

    // Inline gradient with an *authored* linear-light interpolation space.
    // Simple-gradient defaults follow the blend space (browsers interpolate
    // default gradients on encoded values), but the inline/advanced path
    // keeps explicit spaces — this strip must render identically in both
    // modes, pinning that escape hatch.
    let gradient_strip = View::new().with_style(|s| {
        s.width(280.0)
            .height(28.0)
            .corner_radius(Radius::Px(6.0))
            .inline_gradient(
                lumina::Gradient::linear(0.0)
                    .stop(Color::rgb(255, 0, 0), 0.0)
                    .stop(Color::rgb(0, 0, 255), 1.0)
                    .in_srgb_linear()
                    .build(),
            )
    });

    // Blurred copy of a small white card — the layer-filter composite arm.
    let blurred = View::new()
        .with_style(|s| {
            s.width(280.0)
                .height(44.0)
                .filter(FilterChain::new(Filter::Blur(2.0)).filter_space(BlendSpace::Srgb))
        })
        .child(View::new().with_style(|s| {
            s.absolute()
                .left(70.0)
                .top(6.0)
                .width(140.0)
                .height(32.0)
                .background(Color::WHITE)
                .corner_radius(Radius::Px(8.0))
        }));

    let root = View::new()
        .with_style(|s| {
            s.width(FIXTURE_WIDTH as f32)
                .height(FIXTURE_HEIGHT as f32)
                .background(Color::rgb(228, 228, 234))
                .column()
                .center()
                .gap(Space::Px(12.0))
        })
        .child(card)
        .child(gradient_strip)
        .child(blurred);

    let mut tree = ViewTree::new(root).expect("tree");
    {
        let text_renderer = harness
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        tree.compute_layout_with_text(FIXTURE_WIDTH as f32, FIXTURE_HEIGHT as f32, text_renderer)
            .expect("layout");
    }
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);

    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    let pixels = harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::WHITE)
        .expect("render blend-space fixture");
    Frame::new(pixels, FIXTURE_WIDTH, FIXTURE_HEIGHT)
}

/// Asserts that the blurred white card's halo climbs from the background to
/// white without dipping below the background: white laid over anything at any
/// alpha only brightens it. The card spans x 90–230, y 164–196; its halo
/// reaches 6 px out.
fn assert_halo_climbs_to_white(frame: &Frame) {
    let background = to_byte(FIXTURE_BACKGROUND[0]) as u8;
    for (what, profile) in [
        (
            "down through the top edge",
            (156..172).map(|y| frame.at(160, y)).collect::<Vec<_>>(),
        ),
        (
            "across the left edge",
            (82..98).map(|x| frame.at(x, 180)).collect(),
        ),
    ] {
        assert!(
            profile.windows(2).all(|pair| pair[1][0] >= pair[0][0])
                && profile.iter().all(|pixel| pixel[0] >= background)
                && profile.first().is_some_and(|pixel| pixel[0] == background)
                && profile.last().is_some_and(|pixel| pixel[0] == 255),
            "the halo {what} should climb from the background to white: {:?}",
            profile.iter().map(|pixel| pixel[0]).collect::<Vec<_>>()
        );
    }
}

/// Asserts the fixture's computed pixels: each `(what, (x, y), expected)`
/// stores the encoded colour `expected` to within a level.
fn assert_fixture_pixels(frame: &Frame, checks: &[(&str, (u32, u32), [f64; 3])]) {
    for &(what, (x, y), expected) in checks {
        assert_rgb(frame.at(x, y), expected, 1, what);
    }
}

/// Under linear compositing the fixture's translucent stack blends decoded
/// light while under gamma (browser) compositing it blends encoded bytes;
/// opaque content and the gradient authored in linear light agree in both
/// modes, and the blurred white card's halo only brightens the background.
#[test]
#[ignore = "requires GPU backend"]
fn blend_space_fixture_in_linear_and_gamma() {
    let linear = render_blend_space_fixture(wgpu::TextureFormat::Rgba8UnormSrgb);
    linear.capture("blend_space/fixture_linear");
    let card = linear_over(GEL_SRC, FIXTURE_BACKGROUND);
    assert_fixture_pixels(
        &linear,
        &[
            ("background", (10, 10), FIXTURE_BACKGROUND),
            ("card over background", (160, 80), card),
            ("shine over card", (160, 52), linear_over(SHINE_SRC, card)),
        ],
    );

    let gamma = render_blend_space_fixture(wgpu::TextureFormat::Rgba8Unorm);
    gamma.capture("blend_space/fixture_srgb");
    let differing = (120..145)
        .flat_map(|y| (28..292).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let (a, b) = (linear.at(x, y), gamma.at(x, y));
            (0..3).any(|c| a[c].abs_diff(b[c]) > 1)
        })
        .count();
    assert_eq!(
        differing, 0,
        "a gradient authored in linear light should not move with the blend space"
    );
    assert_halo_climbs_to_white(&linear);

    let bytes = |rgb: [u8; 3]| rgb.map(|c| f64::from(c) / 255.0);
    assert_fixture_pixels(
        &gamma,
        &[
            // Opaque content must not shift with the blend space — this
            // catches any writer pipeline missing its output encode (the
            // symptom is raw linear bytes, e.g. background reading 198).
            ("background", (10, 10), FIXTURE_BACKGROUND),
            ("gradient interior", (160, 134), bytes([187, 0, 188])),
            // Browser integer arithmetic, exact:
            // .625·(0,65,184) + .375·(228,228,234) = (86,126,203)
            ("card over background", (160, 80), bytes([86, 126, 203])),
            // .3·255 + .7·(86,126,203) = (137,165,219) — the tinted shine
            ("shine over card", (160, 52), bytes([137, 165, 219])),
        ],
    );
    assert_halo_climbs_to_white(&gamma);
}
