//! Reduced transparency: a backdrop region that asks for it, or every
//! region when the user prefers it, draws its solid fallback colour instead
//! of a blur, and every other region in the frame still blurs.
//!
//! On the auto path the fallback is defined as a plain quad: the region's
//! bounds, its corner radii and its fallback colour. Those tests render that
//! quad the plain way and require the region to draw exactly the same
//! pixels. The clipped path (every `ViewTree`), the simple path and the
//! feedback path are then each required to draw what the auto path draws.

use crate::clipped_backdrop::{PANEL, PAST_EDGE_BAND, Rounded, checkerboard, glass, group};
use crate::clipped_backdrop::{render as render_clipped, steepest_step};
use crate::common::area::CLEAR_OF_EDGE;
use crate::common::create_backdrop_background;
use crate::common::frame::Frame;
use lumina::api::{Color, Quad};
use lumina::backend::buffers::{QuadInstance, RenderLayer};
use lumina::backend::materials::Material;
use lumina::compositor::{BackdropConfig, BackdropRegion};
use lumina::testing::{CompositorTestHarness, Fuzz, capture, compare_renders};
use lumina::{ColorScheme, GlassVariant, SystemPreferences, TransparencyPreference};

const W: u32 = 400;
const H: u32 = 300;

/// Reduced transparency under `scheme`, every other axis left alone.
fn reduced(color_scheme: ColorScheme) -> SystemPreferences {
    SystemPreferences {
        color_scheme,
        transparency: TransparencyPreference::Reduce,
        ..SystemPreferences::default()
    }
}

fn harness() -> CompositorTestHarness {
    pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness")
}

/// The plain quad a reduced-transparency region stands for under `scheme`.
/// It sits on the foreground layer, as a region's composite does: above the
/// background and out of what the other regions blur.
fn fallback_quad(region: &BackdropRegion, scheme: ColorScheme) -> QuadInstance {
    let (x, y, width, height) = region.bounds();
    QuadInstance::new()
        .at(x, y)
        .size(width, height)
        .color(region.config.solid_fallback(scheme))
        .corner_radii(region.corner_radii)
        .layer(RenderLayer::Foreground)
}

/// Splits `regions` into those that still blur under the compositor's
/// preferences and the plain quads the others stand for.
fn split(
    regions: &[BackdropRegion],
    preferences: SystemPreferences,
) -> (Vec<BackdropRegion>, Vec<QuadInstance>) {
    let falls_back =
        |region: &&BackdropRegion| region.config.uses_solid_fallback(preferences.transparency);
    let blurred = regions
        .iter()
        .filter(|region| !falls_back(region))
        .copied()
        .collect();
    let solid = regions
        .iter()
        .filter(falls_back)
        .map(|region| fallback_quad(region, preferences.color_scheme))
        .collect();
    (blurred, solid)
}

/// Renders `regions` over the backdrop background, and requires the frame
/// to equal the blurred regions alone with each fallback drawn as a plain
/// quad on top. Returns the frame.
fn assert_fallbacks_are_plain_quads(
    harness: &mut CompositorTestHarness,
    name: &str,
    regions: &[BackdropRegion],
) -> Vec<u8> {
    let background = create_backdrop_background();
    let frame = harness
        .render_with_backdrop(&background, regions, &[], wgpu::Color::WHITE)
        .expect("render");
    let (blurred, solid) = split(regions, harness.compositor().preferences());
    assert!(
        blurred.len() < regions.len(),
        "{name}: no region falls back, so the scene checks nothing"
    );
    let reference = if blurred.is_empty() {
        let mut quads = background;
        quads.extend(solid);
        harness.render_simple(&quads, wgpu::Color::WHITE)
    } else {
        harness.render_with_backdrop(&background, &blurred, &solid, wgpu::Color::WHITE)
    }
    .expect("reference");
    compare_renders(name, &reference, &frame, W, H, Fuzz::EXACT)
        .expect("each fallback region draws as its plain quad");
    capture(name, &frame, W, H).expect("capture");
    frame
}

/// The RGB of the pixel at the centre of `region`.
fn centre_of(pixels: &[u8], region: &BackdropRegion) -> [u8; 3] {
    let (x, y, width, height) = region.bounds();
    let (cx, cy) = ((x + width / 2.0) as usize, (y + height / 2.0) as usize);
    let i = (cy * W as usize + cx) * 4;
    [pixels[i], pixels[i + 1], pixels[i + 2]]
}

/// How many pixels inside `region` differ between two frames.
fn pixels_changed_within(a: &[u8], b: &[u8], region: &BackdropRegion) -> usize {
    let (x, y, width, height) = region.bounds();
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x + width) as usize, (y + height) as usize);
    (y0..y1)
        .flat_map(|row| (x0..x1).map(move |col| (row * W as usize + col) * 4))
        .filter(|&i| a[i..i + 4] != b[i..i + 4])
        .count()
}

/// Auto-backdrop reduced-transparency scenes (per-region custom colours,
/// corner radii, mixed solid+blurred frame, and system preference override)
/// share one 400×300 harness.
#[test]
#[ignore = "requires GPU backend"]
fn reduced_transparency_auto_backdrop() {
    let mut harness = harness();

    // 1. Each fallback region keeps its own colour.
    {
        let fallback = |r, g, b| {
            BackdropConfig::default().with_reduced_transparency(Some(Color::srgba(r, g, b, 0.9)))
        };
        let regions = [
            BackdropRegion::new(30.0, 100.0, 100.0, 100.0, fallback(0.2, 0.4, 0.8))
                .with_corner_radius(12.0),
            BackdropRegion::new(150.0, 100.0, 100.0, 100.0, fallback(0.2, 0.7, 0.3))
                .with_corner_radius(12.0),
            BackdropRegion::new(270.0, 100.0, 100.0, 100.0, fallback(0.8, 0.2, 0.2))
                .with_corner_radius(12.0),
        ];
        let frame = assert_fallbacks_are_plain_quads(
            &mut harness,
            "accessibility/custom_fallback_colors",
            &regions,
        );
        let [blue, green, red] = regions.map(|region| centre_of(&frame, &region));
        assert!(blue[2] > blue[0] && green[1] > green[0] && red[0] > red[2]);
    }

    // 2. Fallback keeps per-corner radii.
    {
        let config = BackdropConfig::frosted_glass()
            .with_reduced_transparency(Some(Color::srgba(0.9, 0.9, 0.92, 0.9)));
        let regions = [
            BackdropRegion::new(20.0, 20.0, 120.0, 80.0, config),
            BackdropRegion::new(160.0, 20.0, 120.0, 80.0, config).with_corner_radius(16.0),
            BackdropRegion::new(20.0, 120.0, 120.0, 80.0, config)
                .with_corner_radii([0.0, 24.0, 0.0, 24.0]),
            BackdropRegion::new(160.0, 120.0, 120.0, 80.0, config).with_corner_radius(40.0),
            BackdropRegion::new(90.0, 220.0, 220.0, 60.0, config)
                .with_corner_radii([32.0, 4.0, 32.0, 4.0]),
        ];
        assert_fallbacks_are_plain_quads(
            &mut harness,
            "accessibility/fallback_corner_radii",
            &regions,
        );
    }

    // 3. Two reduced-transparency regions and a blurred one in one frame: each
    // fallback draws its colour and the third region blurs.
    {
        let fallback = |config: BackdropConfig, grey| {
            config.with_reduced_transparency(Some(Color::srgba(grey, grey, grey, 0.95)))
        };
        let regions = [
            BackdropRegion::new(
                30.0,
                50.0,
                150.0,
                100.0,
                fallback(BackdropConfig::frosted_glass(), 0.95),
            )
            .with_corner_radius(8.0),
            BackdropRegion::new(
                220.0,
                50.0,
                150.0,
                100.0,
                fallback(BackdropConfig::vibrant_dark(), 0.15),
            )
            .with_corner_radius(8.0),
            BackdropRegion::new(125.0, 170.0, 150.0, 100.0, BackdropConfig::frosted_glass())
                .with_corner_radius(8.0),
        ];
        let frame = assert_fallbacks_are_plain_quads(
            &mut harness,
            "accessibility/multiple_solid_regions",
            &regions,
        );
        let unblurred = harness
            .render_simple(&create_backdrop_background(), wgpu::Color::WHITE)
            .expect("background alone");
        let changed = pixels_changed_within(&frame, &unblurred, &regions[2]);
        assert!(
            changed > 150 * 100 / 2,
            "the blurred region differs from the bare background: {changed} pixels"
        );
    }

    // 4. Under the user's preference every region falls back, whatever its
    // config asks for.
    {
        harness
            .compositor_mut()
            .set_preferences(reduced(ColorScheme::Light));
        let regions = [
            BackdropRegion::new(30.0, 75.0, 150.0, 150.0, BackdropConfig::frosted_glass())
                .with_corner_radius(12.0),
            BackdropRegion::new(220.0, 75.0, 150.0, 150.0, BackdropConfig::vibrant_dark())
                .with_corner_radius(24.0),
        ];
        assert_fallbacks_are_plain_quads(
            &mut harness,
            "accessibility/preference_reduces_every_region",
            &regions,
        );
        harness
            .compositor_mut()
            .set_preferences(SystemPreferences::default());
    }
}

/// The fallback the panel scenes below draw, in sRGB bytes so the pixels
/// inside the panel read it exactly.
const SOLID: [u8; 3] = [230, 230, 235];

/// A panel over `shape` whose own config asks for reduced transparency.
fn solid_panel(shape: Rounded) -> Quad {
    let [r, g, b] = SOLID;
    let config =
        BackdropConfig::frosted_glass().with_reduced_transparency(Some(Color::rgb(r, g, b)));
    Quad::new()
        .at(shape.x, shape.y)
        .z(1.0)
        .size(shape.width, shape.height)
        .corner_radius(shape.radius)
        .with_material(Material::new().backdrop_blur(config))
}

fn clipped_harness() -> CompositorTestHarness {
    crate::clipped_backdrop::harness()
}

/// `quads` through the auto-backdrop path, the route the plain-quad tests
/// above pin.
fn auto(harness: &mut CompositorTestHarness, quads: &[Quad]) -> Frame {
    let pixels = harness
        .render_auto_backdrop(quads, wgpu::Color::BLACK, 0.0)
        .expect("auto render");
    Frame::new(
        pixels,
        crate::clipped_backdrop::W,
        crate::clipped_backdrop::H,
    )
}

fn assert_same_frames(name: &str, reference: &Frame, frame: &Frame) {
    compare_renders(
        name,
        &reference.pixels,
        &frame.pixels,
        frame.width,
        frame.height,
        Fuzz::EXACT,
    )
    .unwrap_or_else(|e| panic!("{name}: {e}"));
}

/// Every pixel inside `PANEL`, clear of its edge, reads `grey`.
fn assert_panel_is(frame: &Frame, grey: u8, what: &str) {
    let inside: Vec<(u32, u32)> = frame
        .coordinates()
        .filter(|&(x, y)| PANEL.distance(x, y) < -CLEAR_OF_EDGE)
        .collect();
    assert!(
        inside.len() > 10_000,
        "{what}: the panel covers {} pixels",
        inside.len()
    );
    for (x, y) in inside {
        let [r, g, b, _] = frame.at(x, y);
        assert_eq!([r, g, b], [grey; 3], "{what}: ({x}, {y}) inside the panel");
    }
}

/// Clipped-path and simple-path reduced-transparency scenes share one
/// `clipped_harness()`.
#[test]
#[ignore = "requires GPU backend"]
fn reduced_transparency_clipped_and_simple_paths() {
    let mut harness = clipped_harness();

    // 1. A region on the clipped path whose config asks for reduced
    // transparency draws its fallback, as the auto path does.
    {
        harness
            .compositor_mut()
            .set_preferences(SystemPreferences::default());
        let mut quads = checkerboard();
        quads.push(solid_panel(PANEL));

        let reference = auto(&mut harness, &quads);
        let frame = render_clipped(&mut harness, &[group(quads)]);
        frame.capture("accessibility/clipped_region_asks_for_fallback");
        assert_same_frames(
            "accessibility/clipped_region_asks_for_fallback",
            &reference,
            &frame,
        );

        let inside: Vec<(u32, u32)> = frame
            .coordinates()
            .filter(|&(x, y)| PANEL.distance(x, y) < -CLEAR_OF_EDGE)
            .collect();
        assert!(
            inside.len() > 10_000,
            "the panel covers {} pixels",
            inside.len()
        );
        for (x, y) in inside {
            let [r, g, b, _] = frame.at(x, y);
            assert_eq!([r, g, b], SOLID, "({x}, {y}) inside the panel");
        }
    }

    // 2. Under the user's preference a glass panel on the clipped path falls
    // back as it does on the auto path: flat inside, where without the
    // preference it frosts the checkerboard.
    {
        harness
            .compositor_mut()
            .set_preferences(SystemPreferences::default());
        let mut quads = checkerboard();
        quads.push(glass(PANEL));

        let frosted = render_clipped(&mut harness, &[group(quads.clone())]);
        assert!(
            steepest_step(&frosted, PANEL, PAST_EDGE_BAND) > 0,
            "without the preference the panel frosts the checkerboard"
        );

        harness
            .compositor_mut()
            .set_preferences(reduced(ColorScheme::Light));
        let reference = auto(&mut harness, &quads);
        let frame = render_clipped(&mut harness, &[group(quads)]);
        frame.capture("accessibility/clipped_preference_fallback");
        assert_same_frames(
            "accessibility/clipped_preference_fallback",
            &reference,
            &frame,
        );
        assert_eq!(
            steepest_step(&frame, PANEL, PAST_EDGE_BAND),
            0,
            "under the preference the panel is one flat colour"
        );
    }

    // 3. The simple path draws the fallback under the user's preference
    // instead of reporting it dropped.
    {
        harness
            .compositor_mut()
            .set_preferences(reduced(ColorScheme::Light));
        let mut quads = checkerboard();
        quads.push(glass(PANEL));

        let reference = auto(&mut harness, &quads);
        // `Quad::to_instance` keeps `RenderLayer::Background` by default; the
        // simple path has no backdrop pass and must render it cleanly in debug
        // builds without requiring callers to manually promote its layer.
        let instances: Vec<QuadInstance> = quads
            .iter()
            .map(|quad| quad.to_instance(harness.compositor_mut()))
            .collect();
        let pixels = harness
            .render_simple(&instances, wgpu::Color::BLACK)
            .expect("nothing is dropped under the preference");
        let frame = Frame::new(pixels, reference.width, reference.height);
        assert_same_frames("accessibility/simple_path_fallback", &reference, &frame);
    }

    // 3b. A rotated ellipse glass card under reduced transparency matches
    // between the auto path (`solid_fallback_quad`) and the clipped path
    // (`fallback_beneath`).
    {
        harness
            .compositor_mut()
            .set_preferences(reduced(ColorScheme::Light));
        let mut quads = checkerboard();
        quads.push(
            Quad::new()
                .at(PANEL.x, PANEL.y)
                .z(1.0)
                .size(PANEL.width, PANEL.height)
                .with_style(lumina::Style::new().shape(lumina::api::Shape::Ellipse))
                .rotation(std::f32::consts::FRAC_PI_6)
                .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Light)),
        );
        let auto_frame = auto(&mut harness, &quads);
        let clipped_frame = render_clipped(&mut harness, &[group(quads)]);
        assert_same_frames(
            "accessibility/rotated_ellipse_fallback",
            &clipped_frame,
            &auto_frame,
        );
    }

    // 4. Under the preference each glass variant falls back to the grey
    // measured for it.
    for (variant, scheme, grey) in [
        (GlassVariant::Regular, ColorScheme::Light, 246),
        (GlassVariant::Regular, ColorScheme::Dark, 51),
        (GlassVariant::Clear, ColorScheme::Light, 71),
        (GlassVariant::Clear, ColorScheme::Dark, 7),
    ] {
        harness.compositor_mut().set_preferences(reduced(scheme));
        let mut quads = checkerboard();
        quads.push(
            Quad::new()
                .at(PANEL.x, PANEL.y)
                .z(1.0)
                .size(PANEL.width, PANEL.height)
                .corner_radius(PANEL.radius)
                .with_material(Material::glass(variant, scheme)),
        );
        let frame = render_clipped(&mut harness, &[group(quads)]);
        let what = format!("{variant:?} {scheme}");
        frame.capture(&format!(
            "accessibility/glass_fallback_{}_{scheme}",
            format!("{variant:?}").to_lowercase()
        ));
        assert_panel_is(&frame, grey, &what);
    }

    // 5. A backdrop whose config names no fallback colour takes the colour
    // scheme's grey.
    for (scheme, grey) in [(ColorScheme::Light, 246), (ColorScheme::Dark, 51)] {
        harness.compositor_mut().set_preferences(reduced(scheme));
        let mut quads = checkerboard();
        quads.push(
            Quad::new()
                .at(PANEL.x, PANEL.y)
                .z(1.0)
                .size(PANEL.width, PANEL.height)
                .corner_radius(PANEL.radius)
                .with_material(Material::new().backdrop_blur(BackdropConfig::default())),
        );
        let frame = render_clipped(&mut harness, &[group(quads)]);
        frame.capture(&format!("accessibility/unnamed_fallback_{scheme}"));
        assert_panel_is(&frame, grey, &format!("{scheme}"));
    }
}
