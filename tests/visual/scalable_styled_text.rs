//! Styled scalable text: shadows and outlines drawn through the SDF lane.
//!
//! Each effect is predicted from the plain scalable label's coverage, read
//! off renders in the same run (`common::coverage`): a shadow is that
//! coverage moved, or averaged over the blur's taps; an outline grows each
//! straight edge by its width and leaves nothing farther out. The fill and
//! each effect are drawn in colours that keep them apart in the frame: a
//! white fill over a red shadow or ring on black stores the fill in green
//! and their union in red. The scenes go to review.

#![cfg(feature = "text-sdf")]

use crate::common::coverage::Coverage;
use crate::common::frame::Frame;
use lumina::api::Color;
use lumina::compositor::TextBuilder;
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};

/// One step of a GPU's bilinear filtering, as coverage of a scalable glyph
/// `size` physical pixels tall. GPUs round a sample's position within its
/// texel to 1/256 (eight bits of sub-texel precision, as desktop GPUs, Apple's
/// and lavapipe do), and a texel of the field, generated at 48 px to the em,
/// is `size / 48` pixels of distance, which coverage follows one for one. Two
/// draws that sample one point by different routes (a shadow's offset, a
/// differently padded quad) can round apart by a step.
fn filter_step(size: f32) -> f32 {
    size / 48.0 / 256.0
}

/// One step of the field's own precision, as coverage of a scalable glyph
/// `size` physical pixels tall: each 8-bit channel stores the distance in 255
/// steps across the field's span of twice its 4-texel range. The ring reads
/// the true distance from one channel and the fill the median of three, so
/// their edges round a step apart at most.
fn field_step(size: f32) -> f32 {
    8.0 / 255.0 * size / 48.0
}

/// A level of an sRGB target near white, in linear light: the most a pixel's
/// readback can round.
const READBACK: f32 = 0.005;

/// Asserts every pixel stores `predict`'s linear colour to within `tolerance`.
fn assert_linear<F>(frame: &Frame, tolerance: f32, what: &str, predict: F)
where
    F: Fn(u32, u32) -> [f32; 3],
{
    let mut worst = (0.0f32, (0, 0), [0.0; 3], [0.0; 3]);
    for (x, y) in frame.coordinates() {
        let (got, want) = (frame.linear(x, y), predict(x, y));
        let off = (0..3).map(|i| (got[i] - want[i]).abs()).fold(0.0, f32::max);
        if off > worst.0 {
            worst = (off, (x, y), got, want);
        }
    }
    let (off, at, got, want) = worst;
    assert!(
        off <= tolerance,
        "{what}: {at:?} stores {got:?} where {want:?} belongs ({off:.4} off, {tolerance:.4} allowed)"
    );
}

const W: u32 = 320;
const H: u32 = 110;
const TEXT: &str = "Scalable";
const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const CLEAR: Color = Color::rgb(0, 0, 0);

/// The label, 40 px on a 48 px line at (20, 20), scalable.
fn label<'c>(builder: TextBuilder<'c>) -> TextBuilder<'c> {
    builder
        .at(20.0, 20.0)
        .size(40.0)
        .line_height(48.0)
        .scalable()
}

fn harness(width: u32, height: u32, scale: f32) -> CompositorTestHarness {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(width, height)).expect("harness");
    harness.compositor_mut().set_scale_factor(scale);
    harness
}

/// Renders the text `queue` queues on the clipped path over `clear`.
fn render<F>(harness: &mut CompositorTestHarness, clear: Color, queue: F) -> Frame
where
    F: FnOnce(&mut lumina::compositor::Compositor),
{
    queue(harness.compositor_mut());
    let (width, height) = harness.dimensions();
    let clear = wgpu::Color {
        r: f64::from(clear.r),
        g: f64::from(clear.g),
        b: f64::from(clear.b),
        a: 1.0,
    };
    Frame::new(
        harness.render_clipped_groups(&[], clear).expect("render"),
        width,
        height,
    )
}

/// The plain label's coverage, from `text` (the label at some size) drawn
/// white on black and black on white.
fn coverage<F>(harness: &mut CompositorTestHarness, text: F) -> Coverage
where
    F: Fn(&mut lumina::compositor::Compositor, Color),
{
    Coverage::new(
        render(harness, Color::BLACK, |c| text(c, Color::WHITE)),
        render(harness, Color::WHITE, |c| text(c, Color::BLACK)),
    )
}

/// The plain label's coverage at its own size.
fn plain(harness: &mut CompositorTestHarness) -> Coverage {
    coverage(harness, |c, colour| {
        label(c.text(TEXT)).color(colour).queue()
    })
}

/// The fill and the effect a frame of a white fill over a red effect on
/// black stores at a pixel: green is the fill's coverage, red the union of
/// the fill and the effect.
fn fill_and_union(frame: &Frame, x: u32, y: u32) -> (f32, f32) {
    let [r, g, _] = frame.linear(x, y);
    (g, r)
}

/// A hard shadow is the label's coverage moved by its offset, at its alpha:
/// the frame is the white fill over the red shadow over black.
#[test]
#[ignore = "requires GPU backend"]
fn a_hard_shadow_is_the_glyphs_moved() {
    let mut harness = harness(W, H, 1.0);
    let frame = render(&mut harness, CLEAR, |c| {
        label(c.text(TEXT))
            .color(Color::WHITE)
            .shadow([1.0, 0.0, 0.0, 0.6], [3.0, 2.0])
            .queue();
    });
    frame.capture("scalable_styled_text/hard_shadow");
    let c = plain(&mut harness);
    // The shadow samples the field at its offset, the fill at its own point:
    // each may round a filter step from the plain glyph's samples.
    assert_linear(
        &frame,
        2.0 * filter_step(40.0) + READBACK,
        "the white fill over the shadow moved (3, 2) at 0.6",
        |x, y| {
            let (x, y) = (i64::from(x), i64::from(y));
            let fill = c.at(x, y);
            let shadow = 0.6 * c.at(x - 3, y - 2);
            [fill + (1.0 - fill) * shadow, fill, fill]
        },
    );
}

/// The raster lane's 32-tap Vogel disk, `r = sqrt(i / 32)`, `θ = i · 2.3999632`.
fn vogel(i: usize) -> (f32, f32) {
    let r = (i as f32 / 32.0).sqrt();
    let theta = i as f32 * 2.399_963_2;
    (r * theta.cos(), r * theta.sin())
}

/// A blurred shadow is the label's coverage averaged over the Vogel disk of
/// the blur's radius about each pixel moved by the offset: the mean of the
/// plain label drawn at each tap's offset. With the fill transparent the
/// frame is the shadow alone, in red. The letters stand 12 px apart, so no
/// disk reaches two of them: each glyph blurs its own shadow and they lay
/// over each other where they meet, where CSS blurs the line as one shape
/// (a gap the raster lane shares).
#[test]
#[ignore = "requires GPU backend"]
fn a_blurred_shadow_averages_the_glyphs_over_its_disk() {
    const BLUR: f32 = 4.0;
    const SPACING: f32 = 12.0;
    let mut harness = harness(2 * W, H, 1.0);
    let frame = render(&mut harness, CLEAR, |c| {
        label(c.text(TEXT))
            .letter_spacing(SPACING)
            .color(Color::TRANSPARENT)
            .shadow_blur(RED, [3.0, 2.0], BLUR)
            .queue();
    });
    frame.capture("scalable_styled_text/blurred_shadow");
    let taps: Vec<Coverage> = (0..32)
        .map(|i| {
            let (dx, dy) = vogel(i);
            let at = (20.0 + 3.0 - dx * BLUR, 20.0 + 2.0 - dy * BLUR);
            coverage(&mut harness, |c, colour| {
                c.text(TEXT)
                    .at(at.0, at.1)
                    .size(40.0)
                    .line_height(48.0)
                    .letter_spacing(SPACING)
                    .scalable()
                    .color(colour)
                    .queue();
            })
        })
        .collect();
    let mean = |x: u32, y: u32| {
        taps.iter()
            .map(|tap| tap.at(i64::from(x), i64::from(y)))
            .sum::<f32>()
            / 32.0
    };
    // Each tap may round a filter step apart from its plain twin.
    assert_linear(
        &frame,
        2.0 * filter_step(40.0) + READBACK,
        "the shadow is the label averaged over its 4 px disk",
        |x, y| [mean(x, y), 0.0, 0.0],
    );
    let (mut squares, mut count) = (0.0, 0.0);
    for (x, y) in frame.coordinates() {
        let (stored, predicted) = (frame.linear(x, y)[0], mean(x, y));
        if stored > 0.0 || predicted > 0.0 {
            squares += (stored - predicted).powi(2);
            count += 1.0;
        }
    }
    let rms = (squares / count).sqrt();
    // The taps' rounding is independent, so the mean's error averages down.
    assert!(
        rms < filter_step(40.0),
        "the shadow is the label averaged over its 4 px disk: {rms:.5} RMS"
    );
}

/// The stems a row crosses, as `[left, right]` edges in pixels. Across a
/// straight edge scalable coverage is a one-pixel ramp, `clamp(distance from
/// the pixel's centre to the edge + 0.5)`, so a stem's first and last covered
/// pixels place its edges: the left at `x + 1 - c`, the right at `x + c`.
fn stems(row: &[f32]) -> Vec<[f32; 2]> {
    let mut stems = Vec::new();
    let mut x = 0;
    while x < row.len() {
        if row[x] > 0.0 {
            let first = x;
            while x + 1 < row.len() && row[x + 1] > 0.0 {
                x += 1;
            }
            stems.push([first as f32 + 1.0 - row[first], x as f32 + row[x]]);
        }
        x += 1;
    }
    stems
}

/// The coverage a row of `stems` stores at `x`.
fn stems_at(stems: &[[f32; 2]], x: usize) -> f32 {
    let x = x as f32;
    stems
        .iter()
        .map(|[left, right]| (x + 1.0 - left).min(right - x).clamp(0.0, 1.0))
        .fold(0.0, f32::max)
}

/// The distance from each pixel to the nearest pixel the glyph covers at
/// least half, in pixels between centres.
fn distance_to_glyph(c: &Coverage, width: u32, height: u32) -> Vec<f32> {
    let inside: Vec<(i64, i64)> = (0..i64::from(height))
        .flat_map(|y| (0..i64::from(width)).map(move |x| (x, y)))
        .filter(|&(x, y)| c.at(x, y) >= 0.5)
        .collect();
    (0..i64::from(height))
        .flat_map(|y| (0..i64::from(width)).map(move |x| (x, y)))
        .map(|(x, y)| {
            inside
                .iter()
                .map(|&(gx, gy)| (((gx - x).pow(2) + (gy - y).pow(2)) as f32).sqrt())
                .fold(f32::INFINITY, f32::min)
        })
        .collect()
}

/// Checks an outlined `text`, "HI" and maybe more set well apart, of `size`
/// px against the plain one: the fill is the plain glyphs, the union grows
/// each straight edge of the H and the I by `width` across the row through
/// the I's middle (whose nearest ink lies on the row), covers whatever lies
/// within `width - 1` px of the glyphs at least `inside`, and nothing past
/// `width + 2` px.
fn assert_outline(name: &str, text: &str, size: f32, width: f32, inside: f32) {
    let (fw, fh) = (200, 120);
    let mut harness = harness(fw, fh, 1.0);
    fn h<'c>(
        c: &'c mut lumina::compositor::Compositor,
        text: &str,
        colour: Color,
        size: f32,
    ) -> TextBuilder<'c> {
        c.text(text)
            .at(40.0, 16.0)
            .size(size)
            .line_height(size * 1.2)
            .scalable()
            .color(colour)
    }
    let frame = render(&mut harness, CLEAR, |c| {
        h(c, text, Color::WHITE, size).outline(RED, width).queue();
    });
    frame.capture(name);
    let c = coverage(&mut harness, |comp, colour| {
        h(comp, text, colour, size).queue()
    });

    let mut fill_off = 0.0f32;
    for (x, y) in frame.coordinates() {
        let (fill, _) = fill_and_union(&frame, x, y);
        fill_off = fill_off.max((fill - c.at(i64::from(x), i64::from(y))).abs());
    }
    assert!(
        fill_off < 0.01,
        "{name}: the fill is the plain glyph, untouched by its ring: {fill_off:.4} apart"
    );

    let rows: Vec<u32> = (0..fh)
        .filter(|&y| (0..fw).any(|x| c.at(i64::from(x), i64::from(y)) > 0.5))
        .collect();
    let row = rows[rows.len() / 2];
    let plain_row: Vec<f32> = (0..fw)
        .map(|x| c.at(i64::from(x), i64::from(row)))
        .collect();
    let plain_stems = stems(&plain_row);
    assert_eq!(
        plain_stems.len(),
        2,
        "{name}: the row crosses the H, along its crossbar, and the I"
    );
    let grown: Vec<[f32; 2]> = plain_stems
        .iter()
        .map(|[left, right]| [left - width, right + width])
        .collect();
    let tolerance = field_step(size) + filter_step(size) + 2.0 * READBACK;
    let past_the_i = (plain_stems[1][1] + width + 1.5).ceil() as u32;
    for x in 0..past_the_i {
        let (_, union) = fill_and_union(&frame, x, row);
        let expected = stems_at(&grown, x as usize);
        assert!(
            (union - expected).abs() <= tolerance,
            "{name}: across the stems at x = {x} the outlined glyph covers {union:.3}, the stems \
             grown by {width} px {expected:.3}"
        );
    }

    let distance = distance_to_glyph(&c, fw, fh);
    for (x, y) in frame.coordinates() {
        let (_, union) = fill_and_union(&frame, x, y);
        let d = distance[(y * fw + x) as usize];
        assert!(
            d > width - 1.0 || union >= inside,
            "{name}: ({x}, {y}), {d:.2} px from the glyph, lies inside its {width} px outline but \
             is covered {union:.3}"
        );
        // The distance runs to the centres the glyph covers at least half,
        // which at a square corner lie up to √2 px inside its point.
        assert!(
            d < width + 2.0 || union < 0.003,
            "{name}: ({x}, {y}), {d:.2} px from the glyph, lies past its {width} px outline but \
             is covered {union:.3}"
        );
    }
}

/// An outline within the field's reach (a 64 px glyph's reaches 5.3 px) is
/// the glyph dilated exactly by the true SDF.
#[test]
#[ignore = "requires GPU backend"]
fn an_outline_within_the_fields_reach_is_the_dilated_glyph() {
    assert_outline(
        "scalable_styled_text/outline_within_reach",
        "HI",
        64.0,
        3.0,
        0.97,
    );
}

/// An outline past the field's reach (a 24 px glyph's reaches 2 px) is still
/// the dilated glyph, and nothing past it: the union of the glyph grown as
/// far as the field allows, at the centre and around a circle of the rest.
#[test]
#[ignore = "requires GPU backend"]
fn an_outline_past_the_fields_reach_is_the_dilated_glyph_and_nothing_more() {
    assert_outline(
        "scalable_styled_text/outline_past_reach",
        "HI",
        24.0,
        4.0,
        0.97,
    );
}

/// A wide outline on small text, whose period is smaller than the outline's
/// reach past the field: right beside it the circle of 16 taps passes clear
/// of the mark, and the glyph grown as far as the field allows, at the
/// centre, covers what they miss. Two spaces keep the period's outline off
/// the I's. A tap is the glyph grown as far as the field allows, whole only
/// half a pixel inside that edge, so where the circle's nearest tap grazes
/// the mark the union falls short: by a sixteenth at most here, where
/// without the centre half the pixel beside the mark goes uncovered.
#[test]
#[ignore = "requires GPU backend"]
fn a_wide_outline_on_a_small_mark_leaves_no_gap_beside_it() {
    assert_outline(
        "scalable_styled_text/outline_small_mark",
        "HI  .",
        16.0,
        4.0,
        0.9,
    );
}

/// The styled label at a display scale of 2 is the picture it draws at 1
/// with its size, place and effects doubled: the outline and blur keep their
/// logical size, and the shadow its offset.
#[test]
#[ignore = "requires GPU backend"]
fn styled_scalable_text_at_2x_is_the_label_drawn_twice_as_large() {
    let at_2x = render(&mut harness(2 * W, 2 * H, 2.0), CLEAR, |c| {
        label(c.text(TEXT))
            .color(Color::WHITE)
            .shadow_blur(RED, [3.0, 2.0], 2.0)
            .outline([0.0, 0.0, 1.0, 1.0], 1.5)
            .queue();
    });
    at_2x.capture("scalable_styled_text/at_2x");
    let doubled = render(&mut harness(2 * W, 2 * H, 1.0), CLEAR, |c| {
        c.text(TEXT)
            .at(40.0, 40.0)
            .size(80.0)
            .line_height(96.0)
            .scalable()
            .color(Color::WHITE)
            .shadow_blur(RED, [6.0, 4.0], 4.0)
            .outline([0.0, 0.0, 1.0, 1.0], 3.0)
            .queue();
    });
    // The quads reach past their glyphs by two pixels of the size they were
    // laid out at, four at 2x and two in the doubled label, so the GPU
    // interpolates their texture coordinates over different extents and an
    // edge pixel's samples may round a filter step apart.
    assert_linear(
        &at_2x,
        filter_step(80.0) + READBACK,
        "the styled label at 2x is the label drawn twice as large at 1x",
        |x, y| doubled.linear(x, y),
    );
}

/// A style that scales the label draws the picture the label draws at the
/// scaled size: its edges ramp over a pixel of the larger glyph.
#[test]
#[ignore = "requires GPU backend"]
fn a_scaled_style_draws_the_label_at_the_larger_size() {
    let mut harness = harness(2 * W, 2 * H, 1.0);
    let scaled = render(&mut harness, CLEAR, |c| {
        label(c.text(TEXT))
            .color(Color::WHITE)
            .outline(RED, 1.5)
            .scale(2.0, 2.0)
            .queue();
    });
    scaled.capture("scalable_styled_text/scaled_style");
    let larger = render(&mut harness, CLEAR, |c| {
        c.text(TEXT)
            .at(20.0, 20.0)
            .size(80.0)
            .line_height(96.0)
            .scalable()
            .color(Color::WHITE)
            .outline(RED, 1.5)
            .queue();
    });
    compare_renders(
        "scalable_styled_text/scaled_style",
        &larger.pixels,
        &scaled.pixels,
        2 * W,
        2 * H,
        Fuzz::EXACT,
    )
    .expect("a label scaled by its style is the label at the scaled size");
}
