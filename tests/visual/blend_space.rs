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

fn render_center(format: wgpu::TextureFormat, quads: &[QuadInstance]) -> [u8; 4] {
    let config = HeadlessConfig::new(W, H).format(format);
    let mut harness =
        pollster::block_on(CompositorTestHarness::with_config(config, "tests/golden"))
            .expect("create harness");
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

/// The single-blend acceptance number: gel blue over white reads the
/// browser's bytes under gamma compositing and the linear-light bytes under
/// the default — both computed, with the browser triple cross-checked.
#[test]
#[ignore = "requires GPU backend"]
fn gel_number_selects_blend_space() {
    let body = [QuadInstance::new()
        .at(0.0, 0.0)
        .size(W as f32, H as f32)
        .color(gel_blue())];

    let gamma = render_center(wgpu::TextureFormat::Rgba8Unorm, &body);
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

    let linear = render_center(wgpu::TextureFormat::Rgba8UnormSrgb, &body);
    assert_rgb(
        linear,
        linear_over(GEL_SRC, WHITE3),
        2,
        "linear blend of gel blue over white",
    );
}

/// The stacked case the gel shine exposed: 30% white over the translucent
/// body compounds two blends, and the two spaces diverge hardest on the red
/// channel (the tint-killing "solid shine" effect).
#[test]
#[ignore = "requires GPU backend"]
fn shine_stack_selects_blend_space() {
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

    let gamma = render_center(wgpu::TextureFormat::Rgba8Unorm, &quads);
    let expected_gamma = gamma_over(SHINE_SRC, gamma_over(GEL_SRC, WHITE3));
    assert_rgb(gamma, expected_gamma, 2, "gamma shine stack");

    let linear = render_center(wgpu::TextureFormat::Rgba8UnormSrgb, &quads);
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
}

/// Golden pair: one mixed-content fixture — translucent stack, simple
/// gradient, text, and a blurred layer composite — rendered in each blend
/// space. The srgb golden is the browser look (darker translucency, tinted
/// shine); the linear golden pins today's default against regression.
fn render_blend_space_golden(
    format: wgpu::TextureFormat,
    golden_name: &str,
    pixel_checks: &[(&str, (u32, u32), [u8; 3])],
) {
    use lumina::api::{Filter, TextAlign, TextValign, View};
    use lumina::layout::{InteractionContext, ViewTree};
    use lumina::{BlendSpace, FilterChain};

    const GW: u32 = 320;
    const GH: u32 = 220;

    let config = HeadlessConfig::new(GW, GH).format(format);
    let mut harness = pollster::block_on(CompositorTestHarness::with_config_and_text(
        config,
        "tests/golden",
    ))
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
            s.width(GW as f32)
                .height(GH as f32)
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
        tree.compute_layout_with_text(GW as f32, GH as f32, text_renderer)
            .expect("layout");
    }
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);

    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    let result = harness
        .render_clipped_groups_and_compare(golden_name, &scene.quad_groups, wgpu::Color::WHITE)
        .expect("render blend-space fixture");

    assert!(
        result.matches,
        "{golden_name} regressed: {:.2}% of pixels differ",
        result.diff_percentage()
    );

    // Pixel invariants, independent of the stored golden.
    let pixels = harness.read_pixels();
    for (what, (x, y), expected) in pixel_checks {
        let actual = pixel_at(&pixels, *x, *y, GW).expect("check in bounds");
        for i in 0..3 {
            assert!(
                (actual[i] as i32 - expected[i] as i32).abs() <= 1,
                "{golden_name} / {what}: channel {i} expected ~{}, got {} \
                 (full pixel {actual:?})",
                expected[i],
                actual[i]
            );
        }
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn golden_blend_space_linear() {
    render_blend_space_golden(
        wgpu::TextureFormat::Rgba8UnormSrgb,
        "blend_space/fixture_linear",
        // Opaque content is blend-space-independent by construction.
        &[("background", (10, 10), [228, 228, 234])],
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn golden_blend_space_srgb() {
    render_blend_space_golden(
        wgpu::TextureFormat::Rgba8Unorm,
        "blend_space/fixture_srgb",
        &[
            // Opaque content must not shift with the blend space — this
            // catches any writer pipeline missing its output encode (the
            // symptom is raw linear bytes, e.g. background reading 198).
            ("background", (10, 10), [228, 228, 234]),
            ("gradient interior", (160, 134), [187, 0, 188]),
            // Browser integer arithmetic, exact:
            // .625·(0,65,184) + .375·(228,228,234) = (86,126,203)
            ("card over background", (160, 80), [86, 126, 203]),
            // .3·255 + .7·(86,126,203) = (137,165,219) — the tinted shine
            ("shine over card", (160, 52), [137, 165, 219]),
        ],
    );
}

/// A linear-light clear must display the same under both blend spaces: the
/// sRGB-view target encodes on store, while the raw UNORM target needs the
/// compositor to encode the clear value itself. Both the flat planner path
/// (`render_simple`) and the clipped-group path are checked, with no quads
/// so nothing but the clear reaches the target.
#[test]
#[ignore = "requires GPU backend"]
fn dark_clear_displays_the_same_in_both_blend_spaces() {
    // Linear 0.005 encodes to byte 16; stored raw it would read as byte 1.
    let dark = wgpu::Color {
        r: 0.005,
        g: 0.005,
        b: 0.005,
        a: 1.0,
    };
    let expected = to_byte(enc(0.005));

    for format in [
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Rgba8Unorm,
    ] {
        let config = HeadlessConfig::new(W, H).format(format);
        let mut harness =
            pollster::block_on(CompositorTestHarness::with_config(config, "tests/golden"))
                .expect("create harness");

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
