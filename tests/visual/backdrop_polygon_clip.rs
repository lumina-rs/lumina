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

/// The bars' colour.
const BAR: [u8; 3] = [0xE0, 0x74, 0x2A];

/// The least red a bar shows where no glass covers it. The dark tooltip's
/// halo is black at 0.07 alpha at its strongest, so the halo alone takes at
/// most 7% off the bar's 224; the glass's body takes it to 100, as measured.
const BAR_UNDER_HALO: u8 = 208;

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
        ..Default::default()
    }];
    let clipped = harness
        .render_clipped_groups(&groups, wgpu::Color::BLACK)
        .expect("clipped path");
    lumina::testing::capture("backdrop_polygon_clip/clipped", &clipped, W, H).expect("capture");

    // The callout's box is 80 × 50 at (110, 40): the pill fills rows 40..78
    // and the 30 × 12 pointer rows 78..90, narrowing to its tip at x 150, so
    // in row 82 the pointer spans x 140..160. The bar under it spans x 150..175.
    for (x, y, what) in [(160, 60, "pill"), (154, 82, "pointer")] {
        let a = at(&auto, x, y);
        let c = at(&clipped, x, y);
        assert!(
            a[0] < BAR_UNDER_HALO,
            "auto path: the {what} must composite over the bar, which shows {a:?}"
        );
        assert!(
            c[0] < BAR_UNDER_HALO,
            "clipped path: the {what} must composite over the bar, which shows {c:?}"
        );
        assert!(
            (0..3).all(|i| a[i].abs_diff(c[i]) <= 2),
            "{what}: paths disagree, auto {a:?} vs clipped {c:?}"
        );
    }
    // In the same row beside the pointer, still inside the callout's box,
    // the bar shows under the halo alone: the mask is the polygon.
    for (path, frame) in [("auto", &auto), ("clipped", &clipped)] {
        let beside = at(frame, 168, 82);
        assert!(
            beside[0] >= BAR_UNDER_HALO && beside[0] <= BAR[0],
            "{path} path: glass composited beside the pointer, where the bar shows {beside:?}"
        );
    }
}
