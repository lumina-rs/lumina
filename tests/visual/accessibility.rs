//! Reduced transparency: a backdrop region that opts in draws its solid
//! fallback colour instead of a blur, and every other region in the frame
//! still blurs.
//!
//! The fallback is defined as a plain quad: the region's bounds, its corner
//! radii and its fallback colour. Each test renders that quad the plain way
//! and requires the region to draw exactly the same pixels.

use crate::common::create_backdrop_background;
use lumina::api::Color;
use lumina::backend::buffers::{QuadInstance, RenderLayer};
use lumina::compositor::{BackdropConfig, BackdropRegion};
use lumina::testing::{CompositorTestHarness, Fuzz, capture, compare_renders};

const W: u32 = 400;
const H: u32 = 300;

fn harness() -> CompositorTestHarness {
    pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness")
}

/// The plain quad a reduced-transparency region stands for. It sits on the
/// foreground layer, as a region's composite does: above the background and
/// out of what the other regions blur.
fn fallback_quad(region: &BackdropRegion) -> QuadInstance {
    let (x, y, width, height) = region.bounds();
    QuadInstance::new()
        .at(x, y)
        .size(width, height)
        .color(region.config.solid_fallback_color)
        .corner_radii(region.corner_radii)
        .layer(RenderLayer::Foreground)
}

/// Splits `regions` into those that still blur and the plain quads the
/// others stand for.
fn split(regions: &[BackdropRegion]) -> (Vec<BackdropRegion>, Vec<QuadInstance>) {
    let blurred = regions
        .iter()
        .filter(|region| !region.config.reduced_transparency)
        .copied()
        .collect();
    let solid = regions
        .iter()
        .filter(|region| region.config.reduced_transparency)
        .map(fallback_quad)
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
    let (blurred, solid) = split(regions);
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

#[test]
#[ignore = "requires GPU backend"]
fn reduced_transparency_draws_the_fallback_colour() {
    let mut harness = harness();
    let config = BackdropConfig::frosted_glass()
        .with_reduced_transparency(Some(Color::srgba(0.9, 0.9, 0.92, 0.95)));
    let region = BackdropRegion::new(100.0, 75.0, 200.0, 150.0, config).with_corner_radius(12.0);
    let frame = assert_fallbacks_are_plain_quads(
        &mut harness,
        "accessibility/reduced_transparency",
        &[region],
    );
    // The region's centre sits on the background's blue and pink halves'
    // seam; the near-white fallback covers it.
    let [r, g, b] = centre_of(&frame, &region);
    assert!(
        r > 200 && g > 200 && b > 200,
        "fallback colour shows: {r} {g} {b}"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn each_fallback_region_keeps_its_colour() {
    let mut harness = harness();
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

#[test]
#[ignore = "requires GPU backend"]
fn fallback_keeps_per_corner_radii() {
    let mut harness = harness();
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

/// A blurred region beside a reduced-transparency one keeps its blur.
#[test]
#[ignore = "requires GPU backend"]
fn blur_beside_a_fallback_region_still_blurs() {
    let mut harness = harness();
    let blurred = BackdropRegion::new(30.0, 75.0, 150.0, 150.0, BackdropConfig::frosted_glass())
        .with_corner_radius(12.0);
    let solid = BackdropRegion::new(
        220.0,
        75.0,
        150.0,
        150.0,
        BackdropConfig::frosted_glass()
            .with_reduced_transparency(Some(Color::srgba(0.9, 0.9, 0.92, 0.9))),
    )
    .with_corner_radius(12.0);
    let frame = assert_fallbacks_are_plain_quads(
        &mut harness,
        "accessibility/blur_vs_solid",
        &[blurred, solid],
    );
    let unblurred = harness
        .render_simple(&create_backdrop_background(), wgpu::Color::WHITE)
        .expect("background alone");
    let changed = pixels_changed_within(&frame, &unblurred, &blurred);
    assert!(
        changed > 150 * 150 / 2,
        "the blurred region differs from the bare background: {changed} pixels"
    );
}

/// Two reduced-transparency regions and a blurred one in one frame: each
/// fallback draws its colour and the third region blurs.
#[test]
#[ignore = "requires GPU backend"]
fn fallback_regions_and_a_blurred_one_share_a_frame() {
    let mut harness = harness();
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
