//! The glass probe mirror, checked against what it stands in for.
//!
//! The fit jobs in `tests/glass_fit.rs` tune the glass presets by rendering
//! probes through `ProbeRenderer` into an sRGB target. These tests hold the
//! two things that tuning relies on: the mirror reproduces the probe exactly
//! where the glass does not reach, and the fitted colour stage reads the
//! same on the gamma-space target an app renders into.

use lumina::Material;
use lumina::api::Color;
use lumina::testing::{ElementRect, Probe, ProbeGeometry, ProbeRenderer};
use lumina::{ColorScheme, GlassVariant};

/// Logical pixels around the element that the material may draw into
/// (shadow, rim), left out of the texel-for-texel comparison.
const MATERIAL_MARGIN: f32 = 32.0;

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn probe_renderer_maps_one_texel_per_device_pixel() {
    let geometry = ProbeGeometry {
        width: 160,
        height: 120,
        scale: 2.0,
        element: ElementRect {
            x: 40.0,
            y: 30.0,
            width: 80.0,
            height: 60.0,
            radius: 12.0,
        },
    };
    let mut renderer = pollster::block_on(ProbeRenderer::new(geometry)).expect("renderer");
    let (pw, ph) = geometry.physical_size();
    assert_eq!((pw, ph), (320, 240));

    let probe = Probe::CoordinateRamp.render(pw, ph);
    let frame = renderer
        .render(
            &probe,
            &Material::glass(GlassVariant::Regular, ColorScheme::Light),
        )
        .expect("render");
    assert_eq!((frame.width, frame.height), (pw, ph));

    let element = geometry.element_physical();
    let shadow = element.expanded((MATERIAL_MARGIN * geometry.scale) as u32, pw, ph);
    let mut outside_exact = 0usize;
    let mut outside = 0usize;
    let mut inside_changed = 0usize;
    for y in 0..ph {
        for x in 0..pw {
            let src = probe.pixel(x, y).unwrap();
            let out = frame.pixel(x, y).unwrap();
            let in_shadow = x >= shadow.x
                && x < shadow.x + shadow.width
                && y >= shadow.y
                && y < shadow.y + shadow.height;
            let in_element = x >= element.x + 8
                && x < element.x + element.width - 8
                && y >= element.y + 8
                && y < element.y + element.height - 8;
            if !in_shadow {
                outside += 1;
                if (0..3).all(|c| src[c].abs_diff(out[c]) <= 1) {
                    outside_exact += 1;
                }
            } else if in_element && (0..3).any(|c| src[c].abs_diff(out[c]) > 8) {
                inside_changed += 1;
            }
        }
    }
    assert!(outside > 0);
    assert_eq!(
        outside_exact, outside,
        "the backdrop outside the element and its shadow must reproduce the probe texel for texel"
    );
    assert!(
        inside_changed > 0,
        "frosted glass over a ramp must change the pixels under it"
    );

    let wrong_size = Probe::Impulse.render(pw / 2, ph);
    assert!(
        renderer
            .render(
                &wrong_size,
                &Material::glass(GlassVariant::Clear, ColorScheme::Light)
            )
            .is_err()
    );
}

/// The colour stage is a property of the material, not of the render
/// target: a glass panel over a uniform backdrop reads the same whether the
/// compositor blends in linear light (sRGB-format target) or in gamma space
/// (Unorm target, the widget runner's default). Under gamma compositing the
/// blur texture already holds encoded values, and a stage that encoded them
/// again drove the fitted dark preset to black.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn glass_colour_stage_is_independent_of_the_target_format() {
    use lumina::ClippedQuadGroup;
    use lumina::Quad;
    use lumina::backend::headless::HeadlessConfig;
    use lumina::testing::CompositorTestHarness;
    let (w, h) = (400u32, 300u32);
    let bg = Color::srgb(30.0 / 255.0, 27.0 / 255.0, 75.0 / 255.0);
    let quads = || {
        vec![
            Quad::new().at(0.0, 0.0).size(w as f32, h as f32).color(bg),
            Quad::new()
                .at(50.0, 50.0)
                .z(1.0)
                .size(200.0, 120.0)
                .corner_radius(12.0)
                .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Dark)),
        ]
    };
    let at = |px: &[u8], x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        [px[i], px[i + 1], px[i + 2]]
    };
    let mut interiors = Vec::new();
    for format in [
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Rgba8Unorm,
    ] {
        let mut harness = pollster::block_on(CompositorTestHarness::with_config(
            HeadlessConfig::new(w, h).format(format),
        ))
        .expect("harness");
        let auto = harness
            .render_auto_backdrop(&quads(), wgpu::Color::BLACK, 0.0)
            .expect("auto path");
        let groups = vec![ClippedQuadGroup {
            filter: None,
            clip_rect: None,
            clip_shapes: vec![],
            alpha_mask: None,
            quads: quads(),
            overlay_index: None,
            screen_layer: None,
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: None,
        }];
        let clipped = harness
            .render_clipped_groups(&groups, wgpu::Color::BLACK)
            .expect("clipped path");
        assert_eq!(
            at(&auto, 150, 110),
            at(&clipped, 150, 110),
            "{format:?}: paths disagree"
        );
        assert_eq!(
            at(&auto, 20, 20),
            [30, 27, 75],
            "{format:?}: backdrop outside the glass"
        );
        interiors.push(at(&auto, 150, 110));
    }
    let [srgb, unorm] = [interiors[0], interiors[1]];
    assert!(
        (0..3).all(|c| srgb[c].abs_diff(unorm[c]) <= 2),
        "glass interior differs by target format: sRGB {srgb:?} vs Unorm {unorm:?}"
    );
    assert!(
        srgb[2] > 60,
        "the dark preset over a blue backdrop must keep the blue: {srgb:?}"
    );
}
