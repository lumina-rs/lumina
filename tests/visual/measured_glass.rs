//! Goldens for every measured glass variant × scheme over the probes that
//! exercise its stages: P1 (colour), P3 (refraction) and P5 (shape and
//! blur), at a small and a large element. They pin lumina's own output
//! against regression; the comparison to the reference is the fit report
//! in `tests/glass_fit.rs`.

use lumina::testing::{ElementRect, GoldenTest, Probe, ProbeGeometry, ProbeRenderer};
use lumina::{ColorScheme, GlassVariant, Material};

const W: u32 = 320;
const H: u32 = 240;

fn geometry(large: bool) -> ProbeGeometry {
    let (w, h, r) = if large {
        (240.0, 176.0, 16.0)
    } else {
        (120.0, 44.0, 12.0)
    };
    ProbeGeometry {
        width: W,
        height: H,
        scale: 1.0,
        element: ElementRect {
            x: (W as f32 - w) / 2.0,
            y: (H as f32 - h) / 2.0,
            width: w,
            height: h,
            radius: r,
        },
    }
}

fn run(variant: GlassVariant, scheme: ColorScheme) {
    let material = Material::glass(variant, scheme);
    let label = format!("{variant:?}_{scheme:?}").to_lowercase();
    for large in [false, true] {
        let g = geometry(large);
        let mut renderer = pollster::block_on(ProbeRenderer::new(g)).expect("renderer");
        let golden = GoldenTest::from_env("tests/golden")
            .with_subdir("measured_glass")
            .with_tolerance(2)
            .with_adapter(renderer.adapter_info());
        for probe in [
            Probe::ColorGrid { seed: 1 },
            Probe::CoordinateRamp,
            Probe::ContrastSilhouette,
        ] {
            let frame = renderer
                .render(&probe.render(W, H), &material)
                .expect("render");
            let name = format!(
                "{label}_{}_{}",
                probe.id(),
                if large { "large" } else { "small" }
            );
            let result = golden
                .compare(&name, &frame.rgba, W, H)
                .expect("golden compare");
            assert!(
                result.matches,
                "{name} regressed: {:.2}% of pixels differ",
                result.diff_percentage()
            );
        }
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn measured_glass_regular_light() {
    run(GlassVariant::Regular, ColorScheme::Light);
}

#[test]
#[ignore = "requires GPU backend"]
fn measured_glass_regular_dark() {
    run(GlassVariant::Regular, ColorScheme::Dark);
}

#[test]
#[ignore = "requires GPU backend"]
fn measured_glass_clear_light() {
    run(GlassVariant::Clear, ColorScheme::Light);
}

#[test]
#[ignore = "requires GPU backend"]
fn measured_glass_clear_dark() {
    run(GlassVariant::Clear, ColorScheme::Dark);
}

#[test]
#[ignore = "requires GPU backend"]
fn measured_glass_menu_light() {
    run(GlassVariant::Menu, ColorScheme::Light);
}

#[test]
#[ignore = "requires GPU backend"]
fn measured_glass_menu_dark() {
    run(GlassVariant::Menu, ColorScheme::Dark);
}

#[test]
#[ignore = "requires GPU backend"]
fn measured_glass_tooltip_light() {
    run(GlassVariant::Tooltip, ColorScheme::Light);
}

#[test]
#[ignore = "requires GPU backend"]
fn measured_glass_tooltip_dark() {
    run(GlassVariant::Tooltip, ColorScheme::Dark);
}
