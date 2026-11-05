//! A polygon-shaped backdrop region masks to its polygon on every render
//! path.
//!
//! The material composite reads the polygon table through its own bind
//! group, which starts on an empty placeholder; a path that uploaded the
//! table for the SDF pipeline but never rebound it for the material
//! pipeline composited a callout against a zero polygon and drew nothing,
//! while the auto-backdrop path drew it. The two paths have to agree.

use lumina::api::{CalloutConfig, Color, Edge};
use lumina::backend::headless::HeadlessConfig;
use lumina::testing::CompositorTestHarness;
use lumina::{ClippedQuadGroup, ColorScheme, GlassVariant, Material, Quad, Style};

const W: u32 = 300;
const H: u32 = 160;

/// Orange bars over blue, a glass callout above them. The pointer tip
/// hangs over a bar, so a composited pointer reads as tinted orange and a
/// missing one as the bar itself.
fn scene() -> Vec<Quad> {
    let mut quads = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(Color::hex(0x1E3A8A)),
    ];
    for i in 0..6 {
        quads.push(
            Quad::new()
                .at(i as f32 * 50.0, 0.0)
                .size(25.0, H as f32)
                .color(Color::hex(0xE0742A)),
        );
    }
    let callout = CalloutConfig::new(Edge::Bottom)
        .pointer_size(30.0, 12.0)
        .corner_radius(13.0)
        .build(80.0, 50.0);
    quads.push(
        Quad::new()
            .at(110.0, 40.0)
            .z(1.0)
            .size(80.0, 50.0)
            .with_style(
                Style::new()
                    .shape(callout)
                    .background(Color::TRANSPARENT)
                    .with_material(Material::glass(GlassVariant::Tooltip, ColorScheme::Dark)),
            ),
    );
    quads
}

fn at(px: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * W + x) * 4) as usize;
    [px[i], px[i + 1], px[i + 2]]
}

#[test]
#[ignore = "requires GPU backend"]
fn polygon_backdrop_composites_on_the_clipped_path() {
    let mut harness = pollster::block_on(CompositorTestHarness::with_config(HeadlessConfig::new(
        W, H,
    )))
    .expect("harness");
    let auto = harness
        .render_auto_backdrop(&scene(), wgpu::Color::BLACK, 0.0)
        .expect("auto path");
    lumina::testing::capture("backdrop_polygon_clip/auto", &auto, W, H).expect("capture");
    let groups = vec![ClippedQuadGroup {
        filter: None,
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: None,
        quads: scene(),
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
    }];
    let clipped = harness
        .render_clipped_groups(&groups, wgpu::Color::BLACK)
        .expect("clipped path");
    lumina::testing::capture("backdrop_polygon_clip/clipped", &clipped, W, H).expect("capture");

    // Inside the pill over a bar, and in the pointer over the same bar.
    for (x, y, what) in [(160, 60, "pill"), (150, 94, "pointer")] {
        let bar = [0xE0, 0x74, 0x2A];
        let a = at(&auto, x, y);
        let c = at(&clipped, x, y);
        assert_ne!(a, bar, "auto path: the {what} must composite over the bar");
        assert_ne!(
            c, bar,
            "clipped path: the {what} must composite over the bar"
        );
        assert!(
            (0..3).all(|i| a[i].abs_diff(c[i]) <= 2),
            "{what}: paths disagree, auto {a:?} vs clipped {c:?}"
        );
    }
    // Beside the pointer the bar is untouched: the mask is the polygon.
    assert_eq!(at(&clipped, 122, 94), [0xE0, 0x74, 0x2A]);
}
