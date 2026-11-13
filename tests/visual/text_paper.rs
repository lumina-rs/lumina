//! Text on a target that blends in linear light weighs what it does on one
//! that blends encoded values.
//!
//! The same labels are drawn on an `Rgba8Unorm` target, where the hardware
//! blends a glyph's coverage on encoded bytes as every platform's text is
//! blended, and on an `Rgba8UnormSrgb` target, where it blends in linear
//! light and the glyph shaders correct the coverage for it. The first is
//! the reference: with the paper known the second has to store the same
//! pixels.

use lumina::testing::{Fuzz, compare_renders};
use lumina::{BlendSpace, Color, HeadlessConfig, HeadlessContext, Style, View, ViewTree};

const W: u32 = 260;
const H: u32 = 320;
const BAND_HEIGHT: u32 = 64;

/// Ink on paper, sRGB bytes. Greys, where one coverage can store the exact
/// pixel, at both ends of the range and inside it.
const GREYS: [(u8, u8); 5] = [(0, 255), (255, 0), (118, 255), (200, 32), (255, 119)];

/// The glyph pipelines, each of which blends its own coverage.
#[derive(Clone, Copy, Debug)]
enum Lane {
    /// Raster glyphs in the text's colour.
    Plain,
    /// Raster glyphs through the pipeline that draws shadows and outlines,
    /// here with a shadow that shows nothing.
    Styled,
    /// Distance-field glyphs.
    Scalable,
}

const LANES: [Lane; 3] = [Lane::Plain, Lane::Styled, Lane::Scalable];

fn grey(level: u8) -> Color {
    Color::rgb(level, level, level)
}

fn context(format: wgpu::TextureFormat) -> HeadlessContext {
    let config = HeadlessConfig::new(W, H).format(format).with_text();
    pollster::block_on(HeadlessContext::new(config)).expect("headless context")
}

/// A band of `paper` across the frame with a small and a larger label in
/// `ink` on it, one under the other: small text is nearly all part-covered
/// pixels.
fn band(ink: Color, paper: Color, lane: Lane) -> View {
    let label = |text: &str, size: f32| {
        let label = View::new()
            .text(text)
            .font_size(size)
            .style(Style::new().text_color(ink).flex_shrink(0.0));
        match lane {
            Lane::Plain => label,
            Lane::Styled => label.text_shadow(Color::linear(0.0, 0.0, 0.0, 0.0), [0.0, 0.0]),
            Lane::Scalable => label.text_scalable(),
        }
    };
    View::new()
        .style(
            Style::new()
                .column()
                .width(W as f32)
                .height(BAND_HEIGHT as f32)
                .flex_shrink(0.0)
                .padding(lumina::Space::Px(3.0))
                .background(paper),
        )
        .child(label("Hamburgefonstiv 0123456789", 11.0))
        .child(label("Hamburgefonstiv", 16.0))
}

/// The bands under one another, drawn through a tree, which states each
/// label's paper.
fn bands(format: wgpu::TextureFormat, pairs: &[(Color, Color)], lane: Lane) -> Vec<u8> {
    bands_blended(format, pairs, lane, BlendSpace::Srgb)
}

/// [`bands`] with glyph coverage blended in `text_blend`.
fn bands_blended(
    format: wgpu::TextureFormat,
    pairs: &[(Color, Color)],
    lane: Lane,
    text_blend: BlendSpace,
) -> Vec<u8> {
    let mut ctx = context(format);
    ctx.compositor_mut().set_text_blend_space(text_blend);
    // No gap: the coloured test reads each band's rows by its height.
    let mut root = View::new().style(
        Style::new()
            .column()
            .gap(lumina::Space::Px(0.0))
            .width(W as f32)
            .height(H as f32),
    );
    for &(ink, paper) in pairs {
        root = root.child(band(ink, paper, lane));
    }
    let mut tree = ViewTree::new(root).expect("tree");
    ctx.layout_view_tree(&mut tree, W as f32, H as f32, 0.0)
        .expect("layout");
    ctx.frame(wgpu::Color::BLACK)
        .view_tree(&tree)
        .render()
        .expect("frame renders")
}

/// The largest difference between two renders, in levels.
fn largest_difference(a: &[u8], b: &[u8]) -> u8 {
    a.iter()
        .zip(b)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0)
}

#[test]
#[ignore = "requires GPU backend"]
fn grey_text_on_a_known_paper_stores_the_encoded_blend() {
    let pairs: Vec<(Color, Color)> = GREYS
        .iter()
        .map(|&(ink, paper)| (grey(ink), grey(paper)))
        .collect();
    for lane in LANES {
        let encoded = bands(wgpu::TextureFormat::Rgba8Unorm, &pairs, lane);
        let linear = bands(wgpu::TextureFormat::Rgba8UnormSrgb, &pairs, lane);
        let name = format!("text_paper/greys_{lane:?}").to_lowercase();
        lumina::testing::capture(&format!("{name}_on_a_linear_target"), &linear, W, H)
            .expect("capture");

        // Each target rounds its own blend to a byte, and the linear one's
        // coverage has been through the correction's arithmetic: a level or
        // two.
        compare_renders(
            &name,
            &encoded,
            &linear,
            W,
            H,
            Fuzz {
                max_difference: 2,
                max_pixels: (W * H) as usize,
            },
        )
        .unwrap_or_else(|mismatch| {
            panic!("{lane:?} text on a known paper weighs the same on both targets: {mismatch}")
        });
    }
}

fn encoded(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

/// How far, in levels, the stated function leaves `ink` on `paper` from the
/// encoded blend at its worst coverage and channel.
fn stated_shortfall(ink: Color, paper: Color) -> f32 {
    let (ink, paper) = ([ink.r, ink.g, ink.b], [paper.r, paper.g, paper.b]);
    let mut worst = 0.0_f32;
    for step in 0..=255 {
        let coverage = step as f32 / 255.0;
        let matched = lumina::math::text_blend::gamma_matched_coverage(coverage, ink, paper);
        for i in 0..3 {
            let wanted = encoded(paper[i]) + coverage * (encoded(ink[i]) - encoded(paper[i]));
            let drawn = encoded(paper[i] + matched * (ink[i] - paper[i]));
            worst = worst.max((drawn - wanted).abs() * 255.0);
        }
    }
    worst
}

/// One coverage cannot store the exact pixel in three channels that differ,
/// and `math::text_blend` states which one is taken instead. White on a
/// saturated blue is the common case, a primary button. The shader has to
/// land where the statement says, so each band may differ from the encoded
/// blend by what the statement leaves and no more.
#[test]
#[ignore = "requires GPU backend"]
fn coloured_text_on_a_known_paper_lands_where_the_function_says() {
    let pairs = [
        (Color::WHITE, Color::rgb(0, 65, 184)),
        (Color::rgb(0, 65, 184), Color::WHITE),
        (Color::rgb(255, 214, 10), Color::rgb(28, 28, 30)),
    ];
    let encoded = bands(wgpu::TextureFormat::Rgba8Unorm, &pairs, Lane::Plain);
    let linear = bands(wgpu::TextureFormat::Rgba8UnormSrgb, &pairs, Lane::Plain);
    lumina::testing::capture("text_paper/colours_on_a_linear_target", &linear, W, H)
        .expect("capture");

    let band_bytes = (W * BAND_HEIGHT * 4) as usize;
    for (index, &(ink, paper)) in pairs.iter().enumerate() {
        let rows = index * band_bytes..(index + 1) * band_bytes;
        let largest = largest_difference(&encoded[rows.clone()], &linear[rows]);
        let stated = stated_shortfall(ink, paper);
        // Two levels for each target's rounding, as between greys.
        assert!(
            f32::from(largest) <= stated.ceil() + 2.0,
            "band {index}: {largest} levels from the encoded blend, the function leaves {stated:.1}"
        );
        assert!(
            stated < 32.0,
            "band {index}: the function itself leaves {stated:.1} levels"
        );
    }
}

/// Asked to blend coverage as it is, a linear target mixes light: white text
/// at coverage `a` on black stores `a` of white's light, where the encoded
/// target stores the byte `a` itself.
#[test]
#[ignore = "requires GPU backend"]
fn text_blended_in_linear_light_stores_its_coverage_as_light() {
    let pairs = [(Color::WHITE, Color::BLACK)];
    for lane in LANES {
        let coverage = bands(wgpu::TextureFormat::Rgba8Unorm, &pairs, lane);
        let light = bands_blended(
            wgpu::TextureFormat::Rgba8UnormSrgb,
            &pairs,
            lane,
            BlendSpace::Linear,
        );
        let mut part_covered = 0;
        for (covered, lit) in coverage
            .as_chunks::<4>()
            .0
            .iter()
            .zip(light.as_chunks::<4>().0)
        {
            let expected = (encoded(f32::from(covered[0]) / 255.0) * 255.0).round();
            // A level for each target's rounding; the encoding is steep near
            // black, where a level of coverage is several of light.
            let slope = (encoded((f32::from(covered[0]) + 1.0) / 255.0) * 255.0 - expected).abs();
            assert!(
                (f32::from(lit[0]) - expected).abs() <= slope.max(1.0) + 1.0,
                "{lane:?}: coverage {} stores {} where {expected} belongs",
                covered[0],
                lit[0]
            );
            part_covered += usize::from((1..255).contains(&covered[0]));
        }
        assert!(
            part_covered > 200,
            "{lane:?}: {part_covered} part-covered pixels"
        );
    }
}
