//! The colour stage's rim band: a second fill and brightness inside a
//! width at the edge, rendered through the same stage as the interior.
//!
//! On a uniform backdrop the interior is one value and the band another,
//! so the profile inward from the edge reads the primitive directly: the
//! band's pixels differ from a rim-less render, the rest of the element is
//! untouched by it, and the band is a fixed number of device pixels deep
//! at any scale because its width is a logical length.

use lumina::Material;
use lumina::api::Color;
use lumina::compositor::BackdropConfig;
use lumina::testing::{ElementRect, Frame, Probe, ProbeGeometry, ProbeImage, ProbeRenderer};

fn geometry(scale: f32) -> ProbeGeometry {
    ProbeGeometry {
        width: 200,
        height: 150,
        scale,
        element: ElementRect {
            x: 40.0,
            y: 30.0,
            width: 120.0,
            height: 90.0,
            radius: 8.0,
        },
    }
}

fn base() -> BackdropConfig {
    BackdropConfig::default()
        .blur_radius(4.0)
        .brightness(-0.3)
        .filter_space(lumina::backend::BlendSpace::Srgb)
        .glass_fill(Color::srgb(0.2, 0.2, 0.2).with_alpha(0.5))
}

/// Grey level (0–255) along the element's left edge, `inward` device
/// pixels in from its outermost pixel, averaged over the middle rows.
fn profile(frame: &Frame, geometry: &ProbeGeometry, inward: u32) -> f32 {
    mean_at(frame, geometry, inward, |v| v) * 255.0
}

/// The same in linear light, the space the band's coverage mixes in.
fn linear_profile(frame: &Frame, geometry: &ProbeGeometry, inward: u32) -> f32 {
    mean_at(frame, geometry, inward, srgb_to_linear)
}

fn mean_at(frame: &Frame, geometry: &ProbeGeometry, inward: u32, f: fn(f32) -> f32) -> f32 {
    let e = geometry.element_physical();
    let x = e.x + inward;
    let rows = e.y + e.height / 4..e.y + 3 * e.height / 4;
    let n = rows.len() as f32;
    rows.map(|y| {
        let p = frame.rgb[(y * frame.width + x) as usize];
        (f(p[0]) + f(p[1]) + f(p[2])) / 3.0
    })
    .sum::<f32>()
        / n
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn capture_probe(image: &ProbeImage, name: &str) {
    lumina::testing::capture(
        &format!("material_rim/{name}"),
        &image.rgba,
        image.width,
        image.height,
    )
    .expect("capture");
}

/// Renders `config` over `probe` on `renderer` and hands it to review as
/// `material_rim/<name>`.
fn render(
    renderer: &mut ProbeRenderer,
    probe: &ProbeImage,
    config: BackdropConfig,
    name: &str,
) -> (ProbeImage, Frame) {
    let material = Material::new().backdrop_blur(config);
    let image = renderer.render(probe, &material).expect("render");
    capture_probe(&image, name);
    let frame = Frame::from(&image);
    (image, frame)
}

fn assert_band_depth(plain: &Frame, rimmed: &Frame, g: &ProbeGeometry, scale: f32) {
    // 0.8 logical px is 0.8 device px at 1× (one partial pixel) and 1.6
    // at 2× (one full pixel, one at 0.6).
    let depth = (0.8 * scale).ceil() as u32;
    for d in 0..depth {
        let (a, b) = (profile(rimmed, g, d), profile(plain, g, d));
        assert!(
            a > b + 10.0,
            "scale {scale}: pixel {d} should carry the rim: {a:.1} vs {b:.1}"
        );
    }
    for d in depth..depth + 6 {
        let (a, b) = (profile(rimmed, g, d), profile(plain, g, d));
        assert!(
            (a - b).abs() <= 1.0,
            "scale {scale}: pixel {d} lies outside the band: {a:.1} vs {b:.1}"
        );
    }
    if scale == 2.0 {
        let (outer, inner) = (
            linear_profile(rimmed, g, 0) - linear_profile(plain, g, 0),
            linear_profile(rimmed, g, 1) - linear_profile(plain, g, 1),
        );
        let ratio = inner / outer;
        assert!(
            (ratio - 0.6).abs() < 0.08,
            "a 1.6 px band covers its second pixel at 0.6: {ratio:.2}"
        );
    }
}

/// Rim band depth at 1× and 2×, zero-width rim no-op, and colour-stage
/// integration, sharing one 1× and one 2× `ProbeRenderer` and reusing the 2×
/// plain baseline frame across all three checks.
#[test]
#[ignore = "requires GPU backend"]
fn material_rim_band_depth_zero_width_and_colour_stage() {
    // 1× band depth.
    let g1 = geometry(1.0);
    let (w1, h1) = g1.physical_size();
    let probe1 = Probe::UniformField { level: 0.5 }.render(w1, h1);
    let mut renderer1 = pollster::block_on(ProbeRenderer::new(g1)).expect("renderer");
    let (_, plain1) = render(&mut renderer1, &probe1, base(), "band_depth/plain_1x");
    let (_, rimmed1) = render(
        &mut renderer1,
        &probe1,
        base().rim(0.8, Color::WHITE.with_alpha(0.3), 0.0),
        "band_depth/rimmed_1x",
    );
    assert_band_depth(&plain1, &rimmed1, &g1, 1.0);

    // 2× band depth, zero-width rim, and interior-parameter colour-stage check.
    let g2 = geometry(2.0);
    let (w2, h2) = g2.physical_size();
    let probe2 = Probe::UniformField { level: 0.5 }.render(w2, h2);
    let mut renderer2 = pollster::block_on(ProbeRenderer::new(g2)).expect("renderer");
    let (plain2_image, plain2) = render(&mut renderer2, &probe2, base(), "band_depth/plain_2x");
    let (_, rimmed2) = render(
        &mut renderer2,
        &probe2,
        base().rim(0.8, Color::WHITE.with_alpha(0.3), 0.0),
        "band_depth/rimmed_2x",
    );
    assert_band_depth(&plain2, &rimmed2, &g2, 2.0);

    // Zero-width rim renders identically to no rim.
    capture_probe(&plain2_image, "zero_width/plain");
    let (_, zero) = render(
        &mut renderer2,
        &probe2,
        base().rim(0.0, Color::WHITE, 1.0),
        "zero_width/rimmed",
    );
    assert_eq!(plain2.rgb, zero.rgb);

    // A rim with the interior's own parameters is invisible: the band is
    // the same stage, not a layer on its result.
    capture_probe(&plain2_image, "interior_parameters/plain");
    let (_, same) = render(
        &mut renderer2,
        &probe2,
        base().rim(1.0, Color::srgb(0.2, 0.2, 0.2).with_alpha(0.5), -0.3),
        "interior_parameters/rimmed",
    );
    let worst = plain2
        .rgb
        .iter()
        .zip(&same.rgb)
        .map(|(a, b)| (0..3).map(|c| (a[c] - b[c]).abs()).fold(0.0, f32::max))
        .fold(0.0, f32::max);
    assert!(
        worst * 255.0 <= 1.0,
        "worst channel difference {}",
        worst * 255.0
    );
}
