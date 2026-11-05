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
use lumina::testing::{ElementRect, Frame, Probe, ProbeGeometry, ProbeRenderer};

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

/// Renders `config` over a uniform field and hands it to review as
/// `material_rim/<name>`.
fn render(geometry: ProbeGeometry, config: BackdropConfig, name: &str) -> Frame {
    let (w, h) = geometry.physical_size();
    let probe = Probe::UniformField { level: 0.5 }.render(w, h);
    let mut renderer = pollster::block_on(ProbeRenderer::new(geometry)).expect("renderer");
    let material = Material::new().backdrop_blur(config);
    let image = renderer.render(&probe, &material).expect("render");
    lumina::testing::capture(
        &format!("material_rim/{name}"),
        &image.rgba,
        image.width,
        image.height,
    )
    .expect("capture");
    Frame::from(&image)
}

#[test]
#[ignore = "requires GPU backend"]
fn rim_band_is_a_fixed_depth_in_device_pixels_at_any_scale() {
    for scale in [1.0, 2.0] {
        let g = geometry(scale);
        let plain = render(g, base(), &format!("band_depth/plain_{scale}x"));
        let rimmed = render(
            g,
            base().rim(0.8, Color::WHITE.with_alpha(0.3), 0.0),
            &format!("band_depth/rimmed_{scale}x"),
        );
        // 0.8 logical px is 0.8 device px at 1× (one partial pixel) and 1.6
        // at 2× (one full pixel, one at 0.6).
        let depth = (0.8 * scale).ceil() as u32;
        for d in 0..depth {
            let (a, b) = (profile(&rimmed, &g, d), profile(&plain, &g, d));
            assert!(
                a > b + 10.0,
                "scale {scale}: pixel {d} should carry the rim: {a:.1} vs {b:.1}"
            );
        }
        for d in depth..depth + 6 {
            let (a, b) = (profile(&rimmed, &g, d), profile(&plain, &g, d));
            assert!(
                (a - b).abs() <= 1.0,
                "scale {scale}: pixel {d} lies outside the band: {a:.1} vs {b:.1}"
            );
        }
        if scale == 2.0 {
            let (outer, inner) = (
                linear_profile(&rimmed, &g, 0) - linear_profile(&plain, &g, 0),
                linear_profile(&rimmed, &g, 1) - linear_profile(&plain, &g, 1),
            );
            let ratio = inner / outer;
            assert!(
                (ratio - 0.6).abs() < 0.08,
                "a 1.6 px band covers its second pixel at 0.6: {ratio:.2}"
            );
        }
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn rim_of_zero_width_renders_as_no_rim() {
    let g = geometry(2.0);
    let plain = render(g, base(), "zero_width/plain");
    let zero = render(g, base().rim(0.0, Color::WHITE, 1.0), "zero_width/rimmed");
    assert_eq!(plain.rgb, zero.rgb);
}

#[test]
#[ignore = "requires GPU backend"]
fn rim_runs_through_the_colour_stage_not_over_it() {
    // A rim with the interior's own parameters is invisible: the band is
    // the same stage, not a layer on its result.
    let g = geometry(2.0);
    let plain = render(g, base(), "interior_parameters/plain");
    let same = render(
        g,
        base().rim(1.0, Color::srgb(0.2, 0.2, 0.2).with_alpha(0.5), -0.3),
        "interior_parameters/rimmed",
    );
    let worst = plain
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
