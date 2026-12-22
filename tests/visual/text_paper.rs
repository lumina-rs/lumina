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
use lumina::{
    BlendSpace, Color, GlyphContrast, HeadlessConfig, HeadlessContext, Style, View, ViewTree,
};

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
    let config = HeadlessConfig::new(W, H)
        .format(format)
        .with_text()
        .bundled_fonts_only();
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
fn bands(ctx: &mut HeadlessContext, pairs: &[(Color, Color)], lane: Lane) -> Vec<u8> {
    bands_blended(ctx, pairs, lane, BlendSpace::Srgb)
}

/// [`bands`] with glyph coverage blended in `text_blend`.
fn bands_blended(
    ctx: &mut HeadlessContext,
    pairs: &[(Color, Color)],
    lane: Lane,
    text_blend: BlendSpace,
) -> Vec<u8> {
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
    let (ink, paper) = (
        [ink.linear_r(), ink.linear_g(), ink.linear_b()],
        [paper.linear_r(), paper.linear_g(), paper.linear_b()],
    );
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

/// Grey text, coloured text, and linear-light text blending, sharing one
/// `Rgba8Unorm` reference context and one `Rgba8UnormSrgb` linear context.
#[test]
#[ignore = "requires GPU backend"]
fn text_paper_blending() {
    let mut unorm = context(wgpu::TextureFormat::Rgba8Unorm);
    let mut srgb = context(wgpu::TextureFormat::Rgba8UnormSrgb);

    // 1. Grey text on a known paper stores the encoded blend across all lanes.
    {
        let pairs: Vec<(Color, Color)> = GREYS
            .iter()
            .map(|&(ink, paper)| (grey(ink), grey(paper)))
            .collect();
        for lane in LANES {
            let encoded = bands(&mut unorm, &pairs, lane);
            let linear = bands(&mut srgb, &pairs, lane);
            let name = format!("text_paper/greys_{lane:?}").to_lowercase();
            lumina::testing::capture(&format!("{name}_on_a_linear_target"), &linear, W, H)
                .expect("capture");

            // Hardware Rgba8UnormSrgb ROPs that quantize src_alpha to 8 bits
            // step 0 -> 13 -> 22 -> 29 near black (half-step = 6.5 -> 7 sRGB
            // levels); mid-tones stay within 2 levels.
            compare_renders(
                &name,
                &encoded,
                &linear,
                W,
                H,
                Fuzz {
                    max_difference: 7,
                    max_pixels: (W * H) as usize,
                },
            )
            .unwrap_or_else(|mismatch| {
                panic!("{lane:?} text on a known paper weighs the same on both targets: {mismatch}")
            });
        }
    }

    // 2. Coloured text on a known paper lands where `gamma_matched_coverage` says.
    {
        let pairs = [
            (Color::WHITE, Color::rgb(0, 65, 184)),
            (Color::rgb(0, 65, 184), Color::WHITE),
            (Color::rgb(255, 214, 10), Color::rgb(28, 28, 30)),
        ];
        let encoded = bands(&mut unorm, &pairs, Lane::Plain);
        let linear = bands(&mut srgb, &pairs, Lane::Plain);
        lumina::testing::capture("text_paper/colours_on_a_linear_target", &linear, W, H)
            .expect("capture");

        let band_bytes = (W * BAND_HEIGHT * 4) as usize;
        for (index, &(ink, paper)) in pairs.iter().enumerate() {
            let rows = index * band_bytes..(index + 1) * band_bytes;
            let largest = largest_difference(&encoded[rows.clone()], &linear[rows]);
            let stated = stated_shortfall(ink, paper);
            assert!(
                f32::from(largest) <= stated.ceil() + 2.0,
                "band {index}: {largest} levels from the encoded blend, the function leaves \
                 {stated:.1}"
            );
            assert!(
                stated < 32.0,
                "band {index}: the function itself leaves {stated:.1} levels"
            );
        }
    }

    // 3. Asked to blend coverage as it is (`BlendSpace::Linear`), a linear
    // target mixes light.
    {
        let pairs = [(Color::WHITE, Color::BLACK)];
        for lane in LANES {
            let coverage = bands(&mut unorm, &pairs, lane);
            let light = bands_blended(&mut srgb, &pairs, lane, BlendSpace::Linear);
            let mut part_covered = 0;
            for (covered, lit) in coverage
                .as_chunks::<4>()
                .0
                .iter()
                .zip(light.as_chunks::<4>().0)
            {
                let expected = (encoded(f32::from(covered[0]) / 255.0) * 255.0).round();
                let slope =
                    (encoded((f32::from(covered[0]) + 1.0) / 255.0) * 255.0 - expected).abs();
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

    // 4. DirectWrite glyph contrast lifts light-on-dark text while keeping
    // black-on-white near unadjusted weight, and stores the same pixels on
    // gamma and linear targets across all three glyph lanes.
    {
        let pairs: Vec<(Color, Color)> = GREYS
            .iter()
            .map(|&(ink, paper)| (grey(ink), grey(paper)))
            .collect();
        let band_bytes = (W * BAND_HEIGHT * 4) as usize;
        let band_ink = |pixels: &[u8], index: usize, ink: u8, paper: u8| -> f64 {
            let denom = f64::from(ink) - f64::from(paper);
            pixels[index * band_bytes..(index + 1) * band_bytes]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| ((f64::from(p[0]) - f64::from(paper)) / denom).clamp(0.0, 1.0))
                .sum()
        };

        for lane in LANES {
            unorm
                .compositor_mut()
                .set_glyph_contrast(GlyphContrast::Unadjusted);
            let plain = bands(&mut unorm, &pairs, lane);

            unorm
                .compositor_mut()
                .set_glyph_contrast(GlyphContrast::DirectWrite);
            srgb.compositor_mut()
                .set_glyph_contrast(GlyphContrast::DirectWrite);
            let dw_unorm = bands(&mut unorm, &pairs, lane);
            let dw_srgb = bands(&mut srgb, &pairs, lane);

            let name = format!("text_paper/direct_write_{lane:?}").to_lowercase();
            lumina::testing::capture(&name, &dw_srgb, W, H).expect("capture");

            compare_renders(
                &name,
                &dw_unorm,
                &dw_srgb,
                W,
                H,
                Fuzz {
                    max_difference: 7,
                    max_pixels: (W * H) as usize,
                },
            )
            .unwrap_or_else(|mismatch| {
                panic!(
                    "{lane:?} DirectWrite contrast matches on gamma and linear targets: {mismatch}"
                )
            });

            // Band 0 = black on white (stays near unadjusted); band 1 = white on black (lifts).
            let bow_ratio = band_ink(&dw_unorm, 0, 0, 255) / band_ink(&plain, 0, 0, 255);
            let wob_ratio = band_ink(&dw_unorm, 1, 255, 0) / band_ink(&plain, 1, 255, 0);
            assert!(
                (0.94..=1.02).contains(&bow_ratio),
                "{lane:?} DirectWrite black-on-white ratio {bow_ratio:.3}"
            );
            assert!(
                (1.12..=1.26).contains(&wob_ratio),
                "{lane:?} DirectWrite white-on-black ratio {wob_ratio:.3}"
            );
        }
        unorm
            .compositor_mut()
            .set_glyph_contrast(GlyphContrast::Unadjusted);
        srgb.compositor_mut()
            .set_glyph_contrast(GlyphContrast::Unadjusted);
    }
}
