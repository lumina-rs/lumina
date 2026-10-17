//! Progressive (ramped) backdrop blur — `BackdropConfig::ramp` through both
//! render paths: the render-plan executor (`render_with_backdrop`) and the
//! clipped-groups sub-pass (`render_clipped_groups`).
//!
//! The scene is a comb of thin vertical stripes; a region with a vertical
//! ramp sits over it. Along the region's bottom edge the ramp reads 0, so the
//! stripes under it keep their contrast; along the top edge it reads 1, so they
//! flatten. The relationship assertions pin that, and review shows the look.

use crate::common::frame::{Frame, linear_rgb, over, srgb_byte, stores};
use lumina::api::{BlurRamp, Color, Quad};
use lumina::backend::buffers::QuadInstance;
use lumina::backend::materials::Material;
use lumina::compositor::{BackdropConfig, BackdropRegion};
use lumina::layout::ClippedQuadGroup;
use lumina::testing::{CompositorTestHarness, capture};

const W: u32 = 240;
const H: u32 = 200;
/// Stripe period in px: 4 dark, 4 light.
const PERIOD: u32 = 8;
/// The region: full width, the middle band of the scene.
const REGION: [f32; 4] = [0.0, 40.0, W as f32, 120.0];
const SIGMA: f32 = 10.0;

/// The default config is a pure blur, so the test measures the blur alone.
fn region_config() -> BackdropConfig {
    BackdropConfig::default()
        .blur_radius(SIGMA)
        .ramp(BlurRamp::vertical())
}

fn stripes_instances() -> Vec<QuadInstance> {
    stripes_instances_with_period(PERIOD)
}

fn stripes_instances_with_period(period: u32) -> Vec<QuadInstance> {
    let mut quads = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(Color::srgb(0.12, 0.12, 0.16)),
    ];
    for x in (0..W).step_by(period as usize) {
        quads.push(
            QuadInstance::new()
                .at(x as f32, 0.0)
                .size(period as f32 / 2.0, H as f32)
                .color(Color::srgb(0.92, 0.92, 0.96)),
        );
    }
    quads
}

fn stripes_quads() -> Vec<Quad> {
    let mut quads = vec![
        Quad::new()
            .at(0.0, 0.0)
            .z(0.0)
            .size(W as f32, H as f32)
            .color(Color::srgb(0.12, 0.12, 0.16)),
    ];
    for x in (0..W).step_by(PERIOD as usize) {
        quads.push(
            Quad::new()
                .at(x as f32, 0.0)
                .z(0.0)
                .size(PERIOD as f32 / 2.0, H as f32)
                .color(Color::srgb(0.92, 0.92, 0.96)),
        );
    }
    quads
}

/// Peak-to-trough luminance across one row, over the middle third of the
/// width (clear of any edge effects).
fn row_contrast(buf: &[u8], y: u32) -> f32 {
    let lum = |x: u32| {
        let i = ((y * W + x) * 4) as usize;
        0.2126 * buf[i] as f32 + 0.7152 * buf[i + 1] as f32 + 0.0722 * buf[i + 2] as f32
    };
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for x in W / 3..2 * W / 3 {
        let l = lum(x);
        lo = lo.min(l);
        hi = hi.max(l);
    }
    hi - lo
}

/// Rows just inside the region's bottom edge stay as crisp as the untouched
/// scene; rows just inside its top edge are flattened; contrast never rises
/// going up.
fn assert_ramp_shape(buf: &[u8], label: &str) {
    let [_, ry, _, rh] = REGION;
    let (top, bottom) = (ry as u32, (ry + rh) as u32);
    let outside = row_contrast(buf, bottom + 12);
    let sharp_end = row_contrast(buf, bottom - 3);
    let soft_end = row_contrast(buf, top + 3);
    println!("{label}: outside {outside:.1}, sharp end {sharp_end:.1}, soft end {soft_end:.1}");
    assert!(
        outside > 150.0,
        "{label}: the scene itself should be high contrast"
    );
    assert!(
        sharp_end > outside * 0.9,
        "{label}: the ramp's sharp end should keep the stripes ({sharp_end:.1} vs {outside:.1})"
    );
    assert!(
        soft_end < outside * 0.15,
        "{label}: the ramp's soft end should flatten the stripes ({soft_end:.1})"
    );
    let mut previous = f32::MAX;
    for y in (top + 3..bottom - 3).rev().step_by(8) {
        let c = row_contrast(buf, y);
        assert!(
            c <= previous + 4.0,
            "{label}: contrast rose going up the ramp at y={y}: {c:.1} after {previous:.1}"
        );
        previous = c;
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn ramped_backdrop_blurs_toward_the_top_through_the_render_plan() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let [x, y, w, h] = REGION;
    let regions = [BackdropRegion::new(x, y, w, h, region_config())];
    let pixels = harness
        .render_with_backdrop(&stripes_instances(), &regions, &[], wgpu::Color::BLACK)
        .expect("render");
    assert_ramp_shape(&pixels, "render plan");
}

#[test]
#[ignore = "requires GPU backend"]
fn ramped_backdrop_blurs_toward_the_top_through_the_clipped_sub_pass() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let [x, y, w, h] = REGION;
    let glass = Quad::new()
        .at(x, y)
        .z(1.0)
        .size(w, h)
        .with_material(Material::new().backdrop_blur(region_config()));
    let groups = [
        ClippedQuadGroup {
            quads: stripes_quads(),
            ..Default::default()
        },
        ClippedQuadGroup {
            quads: vec![glass],
            ..Default::default()
        },
    ];
    let pixels = harness
        .render_clipped_groups(&groups, wgpu::Color::BLACK)
        .expect("render");
    assert_ramp_shape(&pixels, "clipped sub-pass");
}

/// A frosted toolbar band, the ramped blur with a hairline along its bottom
/// edge the way a real bar draws one, keeps the ramp's shape.
#[test]
#[ignore = "requires GPU backend"]
fn progressive_toolbar_keeps_its_ramp_under_a_hairline() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let [x, y, w, h] = REGION;
    let regions = [BackdropRegion::new(x, y, w, h, region_config())];
    let hairline = [QuadInstance::new()
        .at(x, y + h - 1.0)
        .size(w, 1.0)
        .color(Color::srgba(1.0, 1.0, 1.0, 0.6))];
    let pixels = harness
        .render_with_backdrop(
            &stripes_instances(),
            &regions,
            &hairline,
            wgpu::Color::BLACK,
        )
        .expect("render");
    capture("backdrop/progressive_toolbar", &pixels, W, H).expect("capture");
    assert_ramp_shape(&pixels, "toolbar");

    // The hairline is laid over the band's sharp end and changes nothing else.
    let bare = harness
        .render_with_backdrop(&stripes_instances(), &regions, &[], wgpu::Color::BLACK)
        .expect("render");
    let (bare, toolbar) = (Frame::new(bare, W, H), Frame::new(pixels, W, H));
    let hairline_row = (y + h) as u32 - 1;
    let white = Color::WHITE.with_alpha(0.6);
    for (px, py) in toolbar.coordinates() {
        if py == hairline_row {
            let expected = over(bare.linear(px, py), linear_rgb(white), white.a);
            assert!(
                stores(toolbar.at(px, py), expected),
                "the hairline at ({px}, {py}) reads {:?} where it over {:?} gives {:?}",
                toolbar.at(px, py),
                bare.at(px, py),
                expected.map(srgb_byte)
            );
        } else {
            assert_eq!(
                toolbar.at(px, py),
                bare.at(px, py),
                "the hairline changed ({px}, {py}) off its row"
            );
        }
    }
}

/// A ramp captures at full density, so its sharp end resolves detail a
/// half-density capture cannot: two-pixel stripes keep their contrast at the
/// region's sharp edge.
#[test]
#[ignore = "requires GPU backend"]
fn ramped_backdrop_keeps_two_pixel_stripes_sharp_at_its_sharp_end() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let [x, y, w, h] = REGION;
    let config = region_config();
    assert_eq!(config.capture_scale, 1.0, "a ramp captures at full density");
    let regions = [BackdropRegion::new(x, y, w, h, config)];
    let pixels = harness
        .render_with_backdrop(
            &stripes_instances_with_period(4),
            &regions,
            &[],
            wgpu::Color::BLACK,
        )
        .expect("render");
    let bottom = (y + h) as u32;
    let outside = row_contrast(&pixels, bottom + 12);
    let sharp_end = row_contrast(&pixels, bottom - 2);
    println!("4-px stripes: outside {outside:.1}, sharp end {sharp_end:.1}");
    assert!(
        outside > 150.0,
        "the 4-px comb itself should be high contrast"
    );
    assert!(
        sharp_end >= outside * 0.98,
        "the sharp end should keep 2-px stripes crisp ({sharp_end:.1} vs {outside:.1})"
    );
}
