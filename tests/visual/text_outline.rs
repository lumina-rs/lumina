//! Pixel proofs for text outline compositing — banked before the gel golden.
//!
//! An outline dilates the glyph's coverage; the ring (`dilated − fill`) and
//! the fill are *nested coverages of one shape*, not independent alpha
//! layers. Compositing them with "A over B" under-covers wherever both are
//! fractional — at sub-pixel stroke widths the entire stroke sits in that
//! regime and renders as a translucent halo instead of a crisp fattening.
//! The shaders now partition the pixel (fill paint over stroke paint on the
//! fill fraction, stroke paint alone on the ring fraction), so a same-color
//! opaque stroke is a pure outward translation of the coverage ramp.
//!
//! These tests read real compositor output and assert on alpha profiles
//! across a glyph stem — no goldens, so they are GPU-environment
//! independent. The load-bearing assertion: the stroked profile matches the
//! baseline profile dilated by the stroke width, with no sub-unity plateau.
//!
//! DPI: `outline_width` rides `StyledTextInstance` in logical px and is
//! multiplied by the compositor scale factor on upload (`scale_styled_glyph`,
//! covered by a unit test in `compositor/render/text.rs`). The harness pins
//! scale to 1.0, so widths here are physical pixels.

#[cfg(feature = "text-sdf")]
use crate::common::scalable::{field_step, filter_step};
use lumina::api::Color;
use lumina::compositor::TextBuilder;
use lumina::testing::CompositorTestHarness;

const W: u32 = 192;
const H: u32 = 112;
const CLEAR: wgpu::Color = wgpu::Color::TRANSPARENT;

/// Renders a single "H" through the compositor's styled text path and
/// returns the RGBA readback. `configure` adds the outline (or other style)
/// to the builder.
fn render_h<F>(harness: &mut CompositorTestHarness, configure: F) -> Vec<u8>
where
    F: for<'c> FnOnce(TextBuilder<'c>) -> TextBuilder<'c>,
{
    let builder = harness
        .compositor_mut()
        .text("H")
        .at(48.0, 16.0)
        .size(64.0)
        .color(Color::BLACK);
    configure(builder).queue();
    harness
        .render_clipped_groups(&[], CLEAR)
        .expect("render text")
}

fn alpha_at(pixels: &[u8], x: u32, y: u32) -> u8 {
    pixels[((y * W + x) * 4 + 3) as usize]
}

/// The alpha profile of one row, as f32 for interpolation.
fn row_profile(pixels: &[u8], y: u32) -> Vec<f32> {
    (0..W).map(|x| alpha_at(pixels, x, y) as f32).collect()
}

/// Picks a row through the upper part of the glyph's stems — above the "H"
/// crossbar, so the row crosses two clean vertical edges per stem.
fn stem_row(pixels: &[u8]) -> u32 {
    let mut y_min = None;
    let mut y_max = 0;
    for y in 0..H {
        if (0..W).any(|x| alpha_at(pixels, x, y) > 128) {
            y_min.get_or_insert(y);
            y_max = y;
        }
    }
    let y_min = y_min.expect("glyph should have coverage");
    y_min + (y_max - y_min) / 4
}

/// Linear interpolation of a profile at fractional x.
fn sample(profile: &[f32], x: f32) -> f32 {
    let x = x.clamp(0.0, (profile.len() - 1) as f32);
    let i = x.floor() as usize;
    let frac = x - i as f32;
    if i + 1 >= profile.len() {
        profile[i]
    } else {
        profile[i] * (1.0 - frac) + profile[i + 1] * frac
    }
}

/// The 0.5-alpha crossing of the glyph's leftmost edge, sub-pixel via linear
/// interpolation.
fn left_crossing(profile: &[f32]) -> f32 {
    for x in 0..profile.len() - 1 {
        let (a, b) = (profile[x], profile[x + 1]);
        if a < 127.5 && b >= 127.5 {
            return x as f32 + (127.5 - a) / (b - a);
        }
    }
    panic!("no 0.5-alpha crossing found in profile");
}

/// The 1-D dilation of `base` by `width` px — what a same-color opaque
/// stroke's coverage must be along a row crossing vertical stem edges.
fn dilated(base: &[f32], x: usize, width: f32) -> f32 {
    sample(base, x as f32 - width)
        .max(base[x])
        .max(sample(base, x as f32 + width))
}

/// Sub-pixel raster outline, zero-width outline identity, and (under
/// `text-sdf`) sub-pixel SDF outline, sharing one 192×112 text harness.
#[test]
#[ignore = "requires GPU backend"]
fn text_outline_compositing() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    crate::common::frame::blend_text_coverage_as_it_is(harness.compositor_mut());

    // 1. A same-color opaque sub-pixel stroke is pure edge displacement: the
    // alpha ramp translates outward by the stroke width and still reaches full
    // opacity (no translucent plateau).
    {
        const WIDTH: f32 = 0.6;
        let base_px = render_h(&mut harness, |b| b);
        let stroked_px = render_h(&mut harness, |b| b.outline([0.0, 0.0, 0.0, 1.0], WIDTH));

        let row = stem_row(&base_px);
        let base = row_profile(&base_px, row);
        let stroked = row_profile(&stroked_px, row);

        assert!(
            base.iter().any(|&a| a >= 254.0),
            "baseline stem should be opaque"
        );
        assert!(
            stroked.iter().any(|&a| a >= 254.0),
            "stroked stem should be opaque"
        );

        for x in 0..W as usize {
            assert!(
                stroked[x] >= base[x] - 3.0,
                "x={x}: stroked alpha {} fell below baseline {}",
                stroked[x],
                base[x]
            );
        }

        for x in 1..(W as usize - 1) {
            let expected = dilated(&base, x, WIDTH);
            if base[x] > 5.0 && base[x] < 250.0 {
                assert!(
                    (stroked[x] - expected).abs() <= 30.0,
                    "x={x}: stroked alpha {} should track dilated coverage {expected} \
                     (a deficit here is the translucent-halo regression)",
                    stroked[x]
                );
            } else {
                let spread_cap = dilated(&base, x, WIDTH + 1.0) + 30.0;
                assert!(
                    stroked[x] <= spread_cap,
                    "x={x}: stroked alpha {} spreads past the stroke width (cap {spread_cap})",
                    stroked[x]
                );
            }
        }

        let shift = left_crossing(&base) - left_crossing(&stroked);
        assert!(
            (0.2..=1.2).contains(&shift),
            "outer edge should shift outward by ≈{WIDTH}px, measured {shift:.2}px"
        );

        let cross = left_crossing(&stroked).floor() as usize;
        for x in (cross.saturating_sub(3))..(cross + 3).min(W as usize - 1) {
            assert!(
                stroked[x + 1] >= stroked[x] - 3.0,
                "outer ramp should be monotonic at x={x}: {} -> {}",
                stroked[x],
                stroked[x + 1]
            );
        }
    }

    // 2. `outline_width == 0` must not move a single byte.
    {
        fn shadow(b: TextBuilder<'_>) -> TextBuilder<'_> {
            b.shadow_blur([0.1, 0.2, 0.8, 0.5], [3.0, 3.0], 2.0)
        }
        let without = render_h(&mut harness, shadow);
        let with_zero = render_h(&mut harness, |b| {
            shadow(b).outline([1.0, 0.0, 0.0, 1.0], 0.0)
        });
        assert_eq!(
            without, with_zero,
            "a zero-width outline must render byte-identically to no outline"
        );
    }

    // 3. A same-colour opaque sub-pixel outline on scalable text is the glyph
    // dilated exactly by the true SDF.
    #[cfg(feature = "text-sdf")]
    {
        const WIDTH: f32 = 0.6;
        const SIZE: f32 = 64.0;
        let render = |harness: &mut CompositorTestHarness, outline: bool| {
            let builder = harness
                .compositor_mut()
                .text("H")
                .at(48.0, 16.0)
                .size(SIZE)
                .color(Color::BLACK)
                .scalable();
            let builder = if outline {
                builder.outline([0.0, 0.0, 0.0, 1.0], WIDTH)
            } else {
                builder
            };
            builder.queue();
            harness
                .render_clipped_groups(&[], CLEAR)
                .expect("render sdf text")
        };
        let base_px = render(&mut harness, false);
        let stroked_px = render(&mut harness, true);

        let row = stem_row(&base_px);
        let base = row_profile(&base_px, row);
        let stroked = row_profile(&stroked_px, row);
        let plain = stems(&base);
        assert_eq!(plain.len(), 2, "the row crosses the H's two stems");
        let grown: Vec<[f32; 2]> = plain
            .iter()
            .map(|[left, right]| [left - WIDTH, right + WIDTH])
            .collect();
        let tolerance = (field_step(SIZE) + filter_step(SIZE)) * 255.0 + 1.5;
        for (x, &alpha) in stroked.iter().enumerate() {
            let expected = stem_alpha(&grown, x);
            assert!(
                (alpha - expected).abs() <= tolerance,
                "x={x}: the outlined stems store alpha {alpha} where the plain stems grown by \
                 {WIDTH} px store {expected:.1} ({tolerance:.1} allowed)"
            );
        }
    }
}

/// The stems a row of scalable text crosses, as `[left, right]` edge
/// positions in pixels. A scalable glyph's coverage across a straight edge is
/// a one-pixel ramp, `clamp(distance from the pixel's centre to the edge +
/// 0.5)`, so a stem's first and last covered pixels place its edges exactly:
/// the left at `x + 1 - c`, the right at `x + c`, for coverage `c`.
#[cfg(feature = "text-sdf")]
fn stems(profile: &[f32]) -> Vec<[f32; 2]> {
    let mut stems = Vec::new();
    let mut x = 0;
    while x < profile.len() {
        if profile[x] > 0.0 {
            let first = x;
            while x + 1 < profile.len() && profile[x + 1] > 0.0 {
                x += 1;
            }
            stems.push([
                first as f32 + 1.0 - profile[first] / 255.0,
                x as f32 + profile[x] / 255.0,
            ]);
        }
        x += 1;
    }
    stems
}

/// The alpha a row of `stems` stores at `x`.
#[cfg(feature = "text-sdf")]
fn stem_alpha(stems: &[[f32; 2]], x: usize) -> f32 {
    let x = x as f32;
    stems
        .iter()
        .map(|[left, right]| (x + 1.0 - left).min(right - x).clamp(0.0, 1.0))
        .fold(0.0, f32::max)
        * 255.0
}
