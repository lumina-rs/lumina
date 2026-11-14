//! Styled text: drop shadows, outlines, italic skew and their combinations.
//!
//! Every effect is a coverage of the glyph laid over the frame, so each scene
//! is predicted from coverages read off simpler renders in the same run. The
//! text drawn plain in white on black gives the glyph's coverage `c` at each
//! pixel, and a hard shadow is that coverage moved by its offset. An outline
//! drawn in the fill's own colour gives the dilated coverage `D`. A styled
//! line lays every glyph's shadow, then every glyph's ring, then every glyph's
//! fill over the frame in straight alpha, so the predictions hold to within a
//! level of rounding on any GPU. The scenes go to review
//! (`lumina::testing::capture`).

use crate::common::coverage::Coverage;
use crate::common::filter::{UNORM8_RESULT, weight_error};
use crate::common::frame::{Frame, linear_rgb, over};
use crate::common::zorder::label;
use lumina::TextBuilder;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::PositionedText;
use lumina::testing::{Fuzz, compare_renders};
use lumina::{TextShadow, VibrantTextConfig};

const W: u32 = 400;
const H: u32 = 200;

/// A prediction from coverages read back through 8 bits rounds once more
/// than the GPU's single blend, so a pixel lands a level either side.
const ROUNDING: u8 = 1;

/// How far a pixel may sit from a prediction that composes two of a text's
/// layers exactly, where the GPU blended one and then the other (two
/// glyphs' shadows or rings where they overlap, a stroke and the fill on
/// it): a level for each blend. A blend reads the byte under it to within
/// half a level (`common::filter::srgb_read_error`) and rounds what it
/// stores, and the second starts from the first's byte. Black blended twice
/// over each of the 256 greys, at six pairs of alphas, stores 2 levels from
/// the exact composite on 5 of the 1,536 on lavapipe and 1 on Metal, and
/// never 3.
const TWO_BLENDS: u8 = 2;

const WHITE: [f32; 3] = [1.0; 3];
const BLACK: [f32; 3] = [0.0; 3];

/// A line of styled text as a scene lays it out.
#[derive(Clone, Copy)]
struct Label {
    text: &'static str,
    x: f32,
    y: f32,
    size: f32,
}

impl Label {
    /// `text` at 48 px from (50, 80), where most scenes put it.
    const fn new(text: &'static str) -> Self {
        Self::at(text, 50.0, 80.0, 48.0)
    }

    const fn at(text: &'static str, x: f32, y: f32, size: f32) -> Self {
        Self { text, x, y, size }
    }
}

type Style<'a> = dyn Fn(TextBuilder<'_>) -> TextBuilder<'_> + 'a;

fn context() -> HeadlessContext {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H).with_text()))
        .expect("headless context");
    crate::common::frame::blend_text_coverage_as_it_is(ctx.compositor_mut());
    ctx
}

/// Draws each label, styled by its function, over `background`.
fn draw(ctx: &mut HeadlessContext, background: Color, labels: &[(Label, &Style<'_>)]) -> Frame {
    for (label, style) in labels {
        let text = ctx
            .compositor_mut()
            .text(label.text)
            .at(label.x, label.y)
            .size(label.size);
        style(text).queue();
    }
    let clear = wgpu::Color {
        r: f64::from(background.r),
        g: f64::from(background.g),
        b: f64::from(background.b),
        a: 1.0,
    };
    ctx.render(&[], clear).expect("frame renders");
    Frame::new(ctx.read_pixels().expect("readback"), W, H)
}

/// A coverage render's style: it applies the ink to whatever it measures.
type Inked<'a> = dyn Fn(TextBuilder<'_>, Color) -> TextBuilder<'_> + 'a;

/// The glyphs' own coverage: `label` drawn plain.
fn coverage_of(ctx: &mut HeadlessContext, label: Label) -> Coverage {
    inked(ctx, label, &|text, ink| text.color(ink))
}

/// The coverage of `label` styled by `style` in each ink.
fn inked(ctx: &mut HeadlessContext, label: Label, style: &Inked<'_>) -> Coverage {
    Coverage::new(
        draw(
            ctx,
            Color::BLACK,
            &[(label, &|text| style(text, Color::WHITE))],
        ),
        draw(
            ctx,
            Color::WHITE,
            &[(label, &|text| style(text, Color::BLACK))],
        ),
    )
}

/// The distance from each pixel's centre to the nearest centre of a pixel
/// `within` holds, searched out to `reach` px; farther is `f32::INFINITY`.
fn distances(within: impl Fn(i64, i64) -> bool, reach: i64) -> Vec<f32> {
    let mut nearest = vec![f32::INFINITY; (W * H) as usize];
    for y in 0..i64::from(H) {
        for x in 0..i64::from(W) {
            if !within(x, y) {
                continue;
            }
            for dy in -reach..=reach {
                for dx in -reach..=reach {
                    let (px, py) = (x + dx, y + dy);
                    if !(0..i64::from(W)).contains(&px) || !(0..i64::from(H)).contains(&py) {
                        continue;
                    }
                    let i = (py * i64::from(W) + px) as usize;
                    let d = ((dx * dx + dy * dy) as f32).sqrt();
                    nearest[i] = nearest[i].min(d);
                }
            }
        }
    }
    nearest
}

/// The frame a text with coverage `fill`, dilated by its outline to
/// `dilated` and opaque in both paints, stores over `behind`: the fill
/// fraction holds fill paint, the ring between it and the dilation stroke
/// paint, and the rest whatever lies behind.
fn outlined(
    fill: [f32; 3],
    stroke: [f32; 3],
    c: f32,
    dilated: f32,
    behind: [f32; 3],
) -> Option<[f32; 3]> {
    Some([0, 1, 2].map(|i| c * fill[i] + (dilated - c) * stroke[i] + (1.0 - dilated) * behind[i]))
}

/// A hard shadow is the glyphs' own coverage moved by its offset, at the
/// shadow's alpha, under the white fill.
#[test]
#[ignore = "requires GPU backend"]
fn a_hard_shadow_is_the_glyph_moved_by_its_offset() {
    let mut ctx = context();
    let label = Label::new("Hard Shadow");
    let background = Color::rgb(124, 149, 170);
    let frame = draw(
        &mut ctx,
        background,
        &[(label, &|text| {
            text.color(Color::WHITE)
                .shadow([0.0, 0.0, 0.0, 0.8], [4.0, 4.0])
        })],
    );
    frame.capture("styled_text/hard_shadow");
    let c = coverage_of(&mut ctx, label);
    frame.assert_stores(ROUNDING, "white text over its hard shadow", |x, y| {
        let (x, y) = (i64::from(x), i64::from(y));
        let shadowed = over(linear_rgb(background), BLACK, 0.8 * c.at(x - 4, y - 4));
        Some(over(shadowed, WHITE, c.at(x, y)))
    });
}

/// A shadow takes its own colour, not black's.
#[test]
#[ignore = "requires GPU backend"]
fn a_shadow_takes_its_own_colour() {
    let mut ctx = context();
    let label = Label::new("Color Shadow");
    let background = Color::rgb(89, 89, 108);
    let shadow = [0.8, 0.2, 0.1];
    let frame = draw(
        &mut ctx,
        background,
        &[(label, &|text| {
            text.color(Color::WHITE)
                .shadow([shadow[0], shadow[1], shadow[2], 0.7], [4.0, 4.0])
        })],
    );
    frame.capture("styled_text/colored_shadow");
    let c = coverage_of(&mut ctx, label);
    frame.assert_stores(ROUNDING, "white text over its red shadow", |x, y| {
        let (x, y) = (i64::from(x), i64::from(y));
        let shadowed = over(linear_rgb(background), shadow, 0.7 * c.at(x - 4, y - 4));
        Some(over(shadowed, WHITE, c.at(x, y)))
    });
}

/// A blurred shadow averages the glyph over styled_text.wgsl's 32-tap disk:
/// tap i sits at radius √(i/32) × blur and angle i × 2.3999632 rad, and each
/// is a bilinear sample of the glyph moved by the offset. The white fill lies
/// over it as over a hard one.
#[test]
#[ignore = "requires GPU backend"]
fn a_blurred_shadow_averages_the_glyph_over_its_disk() {
    const BLUR: f32 = 4.0;
    const OFFSET: f32 = 3.0;
    fn shadowed(text: TextBuilder<'_>) -> TextBuilder<'_> {
        text.color(Color::WHITE)
            .shadow_blur([0.0, 0.0, 0.0, 0.6], [OFFSET, OFFSET], BLUR)
    }
    fn shadow_alone(text: TextBuilder<'_>, ink: Color) -> TextBuilder<'_> {
        text.color(Color::linear(0.0, 0.0, 0.0, 0.0)).shadow_blur(
            ink.into(),
            [OFFSET, OFFSET],
            BLUR,
        )
    }
    let background = Color::rgb(124, 149, 170);

    // The whole line: every glyph's fill over the shadows of all of them.
    // Where two glyphs' blurs meet, each glyph's shadow lies over the other's
    // at 0.6, and a coverage `u` read at full alpha cannot say how it splits
    // between them: the line's shadow there lies between 0.6 × u (one glyph's
    // alone) and 1 − (1 − u)^0.6 (many glyphs' faint ones). It is read off the
    // frame, the three channels' readings combined by least squares (one
    // channel's 8 bits leave the others' prediction a level adrift), and held
    // to those bounds; the fill lies over it.
    let mut ctx = context();
    let line = Label::new("Soft Shadow");
    let frame = draw(&mut ctx, background, &[(line, &shadowed)]);
    frame.capture("styled_text/blurred_shadow");
    let plain = coverage_of(&mut ctx, line);
    let soft = inked(&mut ctx, line, &shadow_alone);
    let ground = linear_rgb(background);
    let edge = 0.5 / 255.0;
    frame.assert_stores(
        TWO_BLENDS,
        "white text over the shadows of all its glyphs",
        |x, y| {
            let (u, p) = (
                soft.at(i64::from(x), i64::from(y)),
                plain.at(i64::from(x), i64::from(y)),
            );
            if p >= 1.0 - edge {
                return Some(WHITE);
            }
            // Each channel stores ground × (1 − shadow) × (1 − p) + p.
            let stored = frame.linear(x, y);
            let (along, norm) = (0..3).fold((0.0, 0.0), |(along, norm), c| {
                let weight = (1.0 - p) * ground[c];
                (along + weight * (stored[c] - p), norm + weight * weight)
            });
            let stored = 1.0 - along / norm;
            let u = u.clamp(0.0, 1.0);
            let (least, most) = (0.6 * u, 1.0 - (1.0 - u).powf(0.6));
            let shadow = stored.clamp(least, most.max(least));
            Some(over(over(ground, BLACK, shadow), WHITE, p))
        },
    );

    // The glyph is the first in its context, on the atlas's first shelf: a
    // sample at its top edge blends in the gutter above it, as on any shelf.
    let mut ctx = context();
    // One glyph: a line's glyphs lay their shadows over each other where
    // their blurs meet, which this average of one glyph does not model.
    let glyph = Label::new("S");
    let frame = draw(&mut ctx, background, &[(glyph, &shadowed)]);
    let plain = coverage_of(&mut ctx, glyph);
    let soft = inked(&mut ctx, glyph, &shadow_alone);

    let taps: Vec<[f32; 2]> = (0..32)
        .map(|i| {
            let (radius, angle) = ((i as f32 / 32.0).sqrt(), i as f32 * 2.399_963_2);
            [BLUR * radius * angle.cos(), BLUR * radius * angle.sin()]
        })
        .collect();
    // Bilinear between the texel centres around the point, which the plain
    // render stores at the pixel centres.
    let bilinear = |px: f32, py: f32| -> f32 {
        let (u, v) = (px - 0.5, py - 0.5);
        let (x, y) = (u.floor() as i64, v.floor() as i64);
        let (fx, fy) = (u - u.floor(), v - v.floor());
        let row = |y| plain.at(x, y) * (1.0 - fx) + plain.at(x + 1, y) * fx;
        row(y) * (1.0 - fy) + row(y + 1) * fy
    };
    let (mut squares, mut worst) = (0.0, (0.0f32, 0, 0));
    for (x, y) in frame.coordinates() {
        let (cx, cy) = (x as f32 + 0.5 - OFFSET, y as f32 + 0.5 - OFFSET);
        let expected = taps
            .iter()
            .map(|[tx, ty]| bilinear(cx + tx, cy + ty))
            .sum::<f32>()
            / 32.0;
        let off = (soft.at(i64::from(x), i64::from(y)) - expected).abs();
        squares += off * off;
        if off > worst.0 {
            worst = (off, x, y);
        }
    }
    // Over the 60 px square around the glyph the two agree to 0.0007 RMS and
    // 0.003 at worst, the filter's weights rounding; a blur 5 % too wide or
    // too narrow is off by 0.009 RMS, and taps masked at the glyph's atlas
    // rect, short of the half texel its filter reaches, by 0.01 at the rim.
    let rms = (squares / (60.0 * 60.0)).sqrt();
    assert!(
        rms < 0.0015 && worst.0 < 0.006,
        "the shadow alone is the glyph averaged over the disk: off by {rms:.4} RMS around the \
         glyph, by {:.4} at worst at ({}, {})",
        worst.0,
        worst.1,
        worst.2
    );

    frame.assert_stores(ROUNDING, "white text over its blurred shadow", |x, y| {
        let (x, y) = (i64::from(x), i64::from(y));
        let shadowed = over(linear_rgb(background), BLACK, 0.6 * soft.at(x, y));
        Some(over(shadowed, WHITE, plain.at(x, y)))
    });
}

/// A text's shadows lie under all of its glyphs, as CSS paints a text
/// shadow under the whole text: a shadow reaching back over the glyph before
/// it (a negative offset, or a blur wider than the offset) leaves that
/// glyph's fill whole.
#[test]
#[ignore = "requires GPU backend"]
fn a_text_s_shadows_lie_under_all_its_glyphs() {
    let mut ctx = context();
    let label = Label::new("Hard Shadow");
    let background = Color::rgb(124, 149, 170);
    let frame = draw(
        &mut ctx,
        background,
        &[(label, &|text| {
            text.color(Color::WHITE)
                .shadow([0.0, 0.0, 0.0, 0.8], [-6.0, 0.0])
        })],
    );
    let c = coverage_of(&mut ctx, label);
    frame.assert_stores(
        ROUNDING,
        "a text's shadows lie under all of its glyphs",
        |x, y| {
            let (x, y) = (i64::from(x), i64::from(y));
            let shadowed = over(linear_rgb(background), BLACK, 0.8 * c.at(x + 6, y));
            Some(over(shadowed, WHITE, c.at(x, y)))
        },
    );
}

/// A text's outline rings lie under all of its glyphs, as an outline renders
/// under the fill: a ring reaching over the next glyph or the one before
/// leaves that glyph's fill whole. Tightly spaced glyphs under a 6 px ring
/// put every glyph's ring over its neighbours.
#[test]
#[ignore = "requires GPU backend"]
fn a_text_s_outline_rings_lie_under_all_its_glyphs() {
    const SPACING: f32 = -4.0;
    let mut ctx = context();
    let label = Label::new("AVAW");
    let frame = draw(
        &mut ctx,
        Color::rgb(124, 149, 170),
        &[(label, &|text| {
            text.color(Color::WHITE)
                .letter_spacing(SPACING)
                .outline([0.0, 0.0, 0.0, 1.0], 6.0)
        })],
    );
    let c = inked(&mut ctx, label, &|text, ink| {
        text.color(ink).letter_spacing(SPACING)
    });
    let edge = 0.5 / 255.0;
    frame.assert_stores(
        ROUNDING,
        "a text's outline rings lie under all of its glyphs",
        |x, y| (c.at(i64::from(x), i64::from(y)) >= 1.0 - edge).then_some(WHITE),
    );
}

/// Checks an outlined scene: it stores its fill over its stroke on the
/// dilation read off an outline in the fill's own colour, and that dilation
/// reaches `width` px past the glyphs and no farther.
fn assert_outlined(name: &str, label: Label, width: f32, fill: Color, background: Color) {
    let stroke = [0.0, 0.0, 0.0];
    let mut ctx = context();
    let frame = draw(
        &mut ctx,
        background,
        &[(label, &|text| {
            text.color(fill)
                .outline([stroke[0], stroke[1], stroke[2], 1.0], width)
        })],
    );
    frame.capture(name);
    let c = coverage_of(&mut ctx, label);
    let dilated = inked(&mut ctx, label, &|text, ink| {
        text.color(ink).outline(ink.into(), width)
    });

    frame.assert_stores(
        TWO_BLENDS,
        "fill over stroke on the dilated glyphs",
        |x, y| {
            let (x, y) = (i64::from(x), i64::from(y));
            outlined(
                linear_rgb(fill),
                stroke,
                c.at(x, y),
                dilated.at(x, y),
                linear_rgb(background),
            )
        },
    );

    // The dilation holds the glyph: wherever the fill covers, so does it.
    let level = 1.0 / 255.0;
    for (x, y) in frame.coordinates() {
        let (x, y) = (i64::from(x), i64::from(y));
        assert!(
            dilated.at(x, y) >= c.at(x, y) - level,
            "{name}: the outline's dilation ({}) holds the glyph's coverage ({}) at ({x}, {y})",
            dilated.at(x, y),
            c.at(x, y)
        );
    }

    // On a half-covered edge pixel the glyph lies within half a pixel, so a
    // dilation by a pixel or more covers it whole. Compositing the ring over
    // the fill as separate layers leaves it at 1 − c(1 − c), three quarters
    // at c = ½: a translucent halo.
    let edge: Vec<f32> = frame
        .coordinates()
        .map(|(x, y)| (i64::from(x), i64::from(y)))
        .filter(|&(x, y)| (0.25..=0.75).contains(&c.at(x, y)))
        .map(|(x, y)| dilated.at(x, y))
        .collect();
    let mean = edge.iter().sum::<f32>() / edge.len() as f32;
    assert!(
        mean > 0.97,
        "{name}: the outline covers the glyph's {} half-covered edge pixels whole; they average \
         {mean:.3}",
        edge.len()
    );

    // A pixel within width − 1 of a half-covered pixel's centre has glyph
    // within `width` of its own, so the dilation covers it, but for the odd
    // pixel off a sharp corner, which the shader's 16 directions can step
    // past. One past width + 1.5 of any inked pixel has no glyph within
    // `width` of it, nor a bilinear sample reaching any.
    let reach = width as i64;
    let inner = distances(|x, y| c.at(x, y) >= 0.5, reach + 2);
    let inked = distances(|x, y| c.at(x, y) > 0.0, reach + 2);
    let (mut covered, mut near) = (0.0, 0.0);
    for (x, y) in frame.coordinates() {
        let i = (y * W + x) as usize;
        let d = dilated.at(i64::from(x), i64::from(y));
        if inner[i] <= width - 1.0 {
            covered += d;
            near += 1.0;
        }
        assert!(
            inked[i] <= width + 1.5 || d == 0.0,
            "{name}: ({x}, {y}) lies over {} px past the glyphs, beyond a {width} px outline, \
             yet the outline covers {d:.3} of it",
            width + 1.5
        );
    }
    assert!(
        covered / near > 0.98,
        "{name}: within {} px of the glyphs a {width} px outline covers all but a corner \
         pixel or two; it averages {:.3} over {near} pixels",
        width - 1.0,
        covered / near
    );
}

/// A one-pixel outline is a crisp fattening: its partly covered edge pixels
/// are covered whole, not a translucent halo.
#[test]
#[ignore = "requires GPU backend"]
fn a_thin_outline_fattens_the_glyph() {
    assert_outlined(
        "styled_text/thin_outline",
        Label::new("Thin Outline"),
        1.0,
        Color::WHITE,
        Color::rgb(203, 203, 218),
    );
}

/// A three-pixel outline surrounds the fill without eating it.
#[test]
#[ignore = "requires GPU backend"]
fn a_thick_outline_surrounds_the_fill() {
    assert_outlined(
        "styled_text/thick_outline",
        Label::new("Bold Outline"),
        3.0,
        Color::rgb(255, 230, 0),
        Color::rgb(124, 124, 137),
    );
}

/// A shadow lies under the outline: the undilated glyph moved by the
/// shadow's offset, beneath the stroke and the fill.
#[test]
#[ignore = "requires GPU backend"]
fn a_shadow_lies_under_the_outline() {
    let mut ctx = context();
    let label = Label::new("Combined");
    let background = Color::rgb(170, 188, 203);
    let stroke = [0.2, 0.2, 0.3];
    let frame = draw(
        &mut ctx,
        background,
        &[(label, &|text| {
            text.color(Color::WHITE)
                .shadow([0.0, 0.0, 0.0, 0.6], [3.0, 3.0])
                .outline([stroke[0], stroke[1], stroke[2], 1.0], 2.0)
        })],
    );
    frame.capture("styled_text/shadow_and_outline");
    let c = coverage_of(&mut ctx, label);
    let dilated = inked(&mut ctx, label, &|text, ink| {
        text.color(ink).outline(ink.into(), 2.0)
    });
    frame.assert_stores(ROUNDING, "the outlined text over its shadow", |x, y| {
        let (x, y) = (i64::from(x), i64::from(y));
        let shadowed = over(linear_rgb(background), BLACK, 0.6 * c.at(x - 3, y - 3));
        outlined(WHITE, stroke, c.at(x, y), dilated.at(x, y), shadowed)
    });
}

/// Hollow text: a transparent fill with an outline leaves the glyph open, the
/// ring alone in the outline's colour, as with CSS's `-webkit-text-stroke`
/// over a transparent `-webkit-text-fill-color`.
#[test]
#[ignore = "requires GPU backend"]
fn hollow_text_draws_only_its_ring() {
    let mut ctx = context();
    let label = Label::at("Hollow Text", 50.0, 60.0, 36.0);
    let stroke = Color::rgb(51, 102, 204);
    let background = Color::WHITE;
    let frame = draw(
        &mut ctx,
        background,
        &[(label, &|text| {
            text.color(Color::linear(0.0, 0.0, 0.0, 0.0))
                .outline([stroke.r, stroke.g, stroke.b, 1.0], 2.0)
        })],
    );
    frame.capture("styled_text/outline_only");
    let c = coverage_of(&mut ctx, label);
    let dilated = inked(&mut ctx, label, &|text, ink| {
        text.color(ink).outline(ink.into(), 2.0)
    });
    // Inside the glyphs the frame shows through, and clear of them the ring is
    // the dilation. Each glyph's ring is its own, as CSS strokes each glyph,
    // so where one glyph's ring reaches into the next one's anti-aliased edge
    // it lies there whole: between the two, a pixel stores a stroke between
    // the dilation less the glyphs and the dilation, read off its red channel,
    // where the stroke lies farthest from the white beneath.
    let stroke = linear_rgb(stroke);
    let edge = 0.5 / 255.0;
    frame.assert_stores(
        ROUNDING,
        "hollow text shows the frame through its glyphs",
        |x, y| {
            let (d, g) = (
                dilated.at(i64::from(x), i64::from(y)),
                c.at(i64::from(x), i64::from(y)),
            );
            let stored = (1.0 - frame.linear(x, y)[0]) / (1.0 - stroke[0]);
            let ring = if g >= 1.0 - edge {
                0.0
            } else {
                stored.clamp(d - g, d)
            };
            Some(over(linear_rgb(background), stroke, ring))
        },
    );
}

/// The row a glyph run's baseline sits on, read off its first glyph: the
/// first column with ink, followed down to its last inked row. Holds for a
/// run starting with a flat-bottomed glyph like `I`.
fn baseline(c: &Coverage) -> i64 {
    let (x, top) = (0..i64::from(W))
        .find_map(|x| {
            (0..i64::from(H))
                .find(|&y| c.at(x, y) > 0.5)
                .map(|y| (x, y))
        })
        .expect("the run has ink");
    (top..i64::from(H))
        .find(|&y| c.at(x, y) <= 0.5)
        .expect("the glyph ends inside the frame")
}

/// The leading edge of row `y`: where its coverage first crosses ½, to a
/// fraction of a pixel.
fn leading_edge(c: &Coverage, y: i64) -> Option<f32> {
    let x = (0..i64::from(W)).find(|&x| c.at(x, y) > 0.5)?;
    let (before, after) = (c.at(x - 1, y), c.at(x, y));
    Some(x as f32 - 0.5 + (0.5 - before) / (after - before))
}

const SKEW: f32 = -0.2;

/// How far the glyph shader's filtered read of the 8-bit atlas, between taps
/// spanning `spread` along `axes` axes, can sit from the exact sample: its
/// weights' error, and the format's rounding once for each axis. A texture
/// unit that filters in the atlas's own 8 bits, as lavapipe's does, rounds
/// the lerp along each row and then the lerp between the rows. Equal taps
/// read exactly.
fn atlas_filter_error(spread: f32, axes: u32) -> f32 {
    if spread > 0.0 {
        weight_error(spread, axes) + UNORM8_RESULT * axes as f32
    } else {
        0.0
    }
}

/// How far, in texels, a sheared glyph's samples can sit from where its quad's
/// corners put them: the corners land on tenths of a pixel, and a rasterizer
/// with 8 bits of sub-pixel precision places them to 1/256 px, moving a sample
/// by up to half that.
const SNAPPED_CORNER: f32 = 1.0 / 512.0;

/// `.italic(skew)` shears the glyphs: each row moves right by −skew per pixel
/// it sits above another, so a stem's edge leans at that slope.
#[test]
#[ignore = "requires GPU backend"]
fn italic_leans_the_glyphs_by_their_skew() {
    let mut ctx = context();
    let label = Label::new("Italic Style");
    let background = Color::rgb(108, 108, 124);
    let frame = draw(
        &mut ctx,
        background,
        &[(label, &|text| text.color(Color::WHITE).italic(SKEW))],
    );
    frame.capture("styled_text/italic");
    let upright = coverage_of(&mut ctx, label);
    let italic = inked(&mut ctx, label, &|text, ink| text.color(ink).italic(SKEW));

    // The rows the first glyph's straight stem spans: where the upright run's
    // leading edge stands still.
    let stem_x = leading_edge(&upright, baseline(&upright) - 1).expect("ink above the baseline");
    let rows: Vec<i64> = (0..i64::from(H))
        .filter(|&y| leading_edge(&upright, y).is_some_and(|x| (x - stem_x).abs() < 0.05))
        .collect();
    assert!(rows.len() > 20, "the stem spans {} rows", rows.len());
    let shifts: Vec<(f32, f32)> = rows
        .iter()
        .map(|&y| {
            let shift = leading_edge(&italic, y).expect("the sheared stem") - stem_x;
            (y as f32, shift)
        })
        .collect();
    let n = shifts.len() as f32;
    let (mean_y, mean_shift) = shifts
        .iter()
        .fold((0.0, 0.0), |(sy, ss), &(y, s)| (sy + y / n, ss + s / n));
    let slope = shifts
        .iter()
        .map(|&(y, s)| (y - mean_y) * (s - mean_shift))
        .sum::<f32>()
        / shifts
            .iter()
            .map(|&(y, _)| (y - mean_y).powi(2))
            .sum::<f32>();
    assert!(
        (slope - SKEW).abs() < 0.005,
        "the stem's edge moves {slope:.4} px per row; a skew of {SKEW} leans it {SKEW}"
    );
    frame.assert_stores(ROUNDING, "the italic text", |x, y| {
        let c = italic.at(i64::from(x), i64::from(y));
        Some(over(linear_rgb(background), WHITE, c))
    });
}

/// A skew of −2/7 moves every seventh row a whole number of pixels: there
/// the shader samples texel centres and copies the glyphs exactly.
const WHOLE_SKEW: f32 = -2.0 / 7.0;

/// Italic leans about the baseline: a row moves by −skew × its height above
/// the baseline, the baseline stays where it was, and so does every glyph's
/// place along it, whatever its height. On the rows a skew moves whole
/// pixels, the italic run is the upright run moved that far.
#[test]
#[ignore = "requires GPU backend"]
fn italic_leans_about_the_baseline() {
    let mut ctx = context();
    let label = Label::new("Italic Style");
    let upright = coverage_of(&mut ctx, label);
    let italic = inked(&mut ctx, label, &|text, ink| {
        text.color(ink).italic(WHOLE_SKEW)
    });
    let base = baseline(&upright) as f32;
    let whole_shift = |y: u32| {
        let shift = -WHOLE_SKEW * (base - (y as f32 + 0.5));
        ((shift - shift.round()).abs() < 1e-4).then(|| shift.round() as i64)
    };
    let inked_rows = (0..H)
        .filter(|&y| {
            whole_shift(y).is_some() && (0..i64::from(W)).any(|x| upright.at(x, y.into()) > 0.5)
        })
        .count();
    assert!(inked_rows >= 5, "{inked_rows} inked rows move whole pixels");
    italic
        .on_black
        .assert_stores(2, "italic text is sheared about its baseline", |x, y| {
            let shift = whole_shift(y)?;
            Some([upright.at(i64::from(x) - shift, i64::from(y)); 3])
        });
}

/// A sheared glyph keeps its anti-aliased edges: every row of italic text is
/// the upright row moved by −skew × its height above the baseline and read
/// between pixels by the filter, out to the half texel the filter reaches
/// past each glyph's bitmap. A skew of −0.2 leaves no row on whole pixels.
/// Each pixel is predicted to within what the filter, the snapped corners and
/// reading the upright run allow.
#[test]
#[ignore = "requires GPU backend"]
fn italic_keeps_its_anti_aliased_edges() {
    let mut ctx = context();
    let label = Label::new("Italic Style");
    let upright = coverage_of(&mut ctx, label);
    let italic = inked(&mut ctx, label, &|text, ink| text.color(ink).italic(SKEW));
    let base = baseline(&upright) as f32;
    italic.on_black.assert_stores_within(
        ROUNDING,
        "italic text keeps its anti-aliased edges",
        |x, y| {
            // Rows keep their texel rows, so the filter's sample is a linear
            // one along the row, at the shift's fraction.
            let shift = -SKEW * (base - (y as f32 + 0.5));
            let source = x as f32 - shift;
            let (left, t) = (source.floor() as i64, source.fract());
            let row = i64::from(y);
            let (a, b) = (upright.at(left, row), upright.at(left + 1, row));
            let spread = (b - a).abs();
            let allowance = atlas_filter_error(spread, 1)
                + spread * SNAPPED_CORNER
                + upright.slack(left, row).max(upright.slack(left + 1, row));
            Some(([a * (1.0 - t) + b * t; 3], allowance))
        },
    );
}

/// Text drawn at a text scale is its glyphs resampled: every pixel is the
/// upright run's coverage read through the scale about the text's origin,
/// between pixels by the filter, the anti-aliasing at each glyph's bitmap
/// edge included where the scale moves it off the pixel grid. Plain, styled
/// and vibrant glyphs are drawn by shaders of their own: a shadow nothing
/// can see sends a run through the styled one with the plain run's fill, and
/// over black, vibrant text inks in its primary colour at the glyph's
/// coverage and discards what covers less than 1 %.
#[test]
#[ignore = "requires GPU backend"]
fn scaled_text_keeps_its_anti_aliased_edges() {
    const SCALE: f32 = 1.5;
    const DISCARDED: f32 = 0.01;
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H).with_vibrant_text(),
    ))
    .expect("headless context");
    crate::common::frame::blend_text_coverage_as_it_is(ctx.compositor_mut());
    let origin = [24.0, 40.0];
    let text = |scale: f32, ink: f32, vibrant: Option<VibrantTextConfig>| PositionedText {
        text_scale: scale,
        vibrant,
        ..label(
            "Scaled Edges",
            [origin[0], origin[1], 352.0, 60.0],
            24.0,
            1.0,
            [ink, ink, ink, 1.0],
        )
    };
    // Vibrant text adapts to what is drawn before it, so each frame lays its
    // ground as a quad first.
    let mut draw = |text: PositionedText, ground: Color| {
        let quad = QuadInstance::new().size(W as f32, H as f32).color(ground);
        ctx.compositor_mut().queue_positioned_text(vec![text]);
        ctx.render(&[quad], wgpu::Color::TRANSPARENT)
            .expect("frame renders");
        Frame::new(ctx.read_pixels().expect("read back"), W, H)
    };
    let mut coverage = |scale: f32| {
        Coverage::new(
            draw(text(scale, 1.0, None), Color::BLACK),
            draw(text(scale, 0.0, None), Color::WHITE),
        )
    };
    let upright = coverage(1.0);
    let scaled = coverage(SCALE);
    let config = VibrantTextConfig::default();
    let styled = draw(
        PositionedText {
            shadow: Some(TextShadow {
                color: Color::TRANSPARENT,
                // Its quad pads by the offset, less than the half texel a
                // stretched glyph's filter reaches.
                offset: [0.25, 0.25],
                blur: 0.0,
            }),
            ..text(SCALE, 1.0, None)
        },
        Color::BLACK,
    );
    let vibrant = draw(text(SCALE, 1.0, Some(config)), Color::BLACK);
    scaled.on_black.capture("styled_text/scaled_edges");

    // The upright coverage at the pixel's centre carried back through the
    // scale, as a position among the upright pixels' centres, and how far a
    // GPU's sample of the atlas and the upright run's reading can sit from it.
    let resampled = |x: u32, y: u32| {
        let source = [
            origin[0] + (x as f32 + 0.5 - origin[0]) / SCALE - 0.5,
            origin[1] + (y as f32 + 0.5 - origin[1]) / SCALE - 0.5,
        ];
        let (left, top) = (source[0].floor() as i64, source[1].floor() as i64);
        let (tx, ty) = (source[0].fract(), source[1].fract());
        let taps = [
            (left, top),
            (left + 1, top),
            (left, top + 1),
            (left + 1, top + 1),
        ];
        let (low, high, slack) = taps.iter().fold(
            (f32::INFINITY, f32::NEG_INFINITY, 0.0f32),
            |(low, high, slack), &(x, y)| {
                let c = upright.at(x, y);
                (low.min(c), high.max(c), slack.max(upright.slack(x, y)))
            },
        );
        let row = |y| upright.at(left, y) * (1.0 - tx) + upright.at(left + 1, y) * tx;
        let c = row(top) * (1.0 - ty) + row(top + 1) * ty;
        (c, atlas_filter_error(high - low, 2) + slack)
    };
    scaled.on_black.assert_stores_within(
        ROUNDING,
        "scaled text keeps its anti-aliased edges",
        |x, y| {
            let (c, allowance) = resampled(x, y);
            Some(([c; 3], allowance))
        },
    );
    styled.assert_stores_within(
        ROUNDING,
        "scaled styled text keeps its anti-aliased edges",
        |x, y| {
            let (c, allowance) = resampled(x, y);
            Some(([c; 3], allowance))
        },
    );
    vibrant.assert_stores_within(
        ROUNDING,
        "scaled vibrant text keeps its anti-aliased edges",
        |x, y| {
            let (c, allowance) = resampled(x, y);
            // Too near the threshold to tell which side the shader saw.
            if (c - DISCARDED).abs() < 0.002 + allowance {
                return None;
            }
            if c < DISCARDED {
                return Some(([0.0; 3], 0.0));
            }
            let alpha = c * config.primary_color[3];
            Some((
                [0, 1, 2].map(|i| config.primary_color[i] * alpha),
                allowance,
            ))
        },
    );
}

/// Plain, shadowed and plain again in one frame: each run draws in its own
/// pipeline and colour, as it does alone.
#[test]
#[ignore = "requires GPU backend"]
fn plain_and_styled_runs_share_a_frame() {
    let mut ctx = context();
    let background = Color::rgb(124, 137, 149);
    let runs: [(Label, &Style<'_>); 3] = [
        (Label::at("Plain", 20.0, 50.0, 32.0), &|text| {
            text.color(Color::WHITE)
        }),
        (Label::at("Styled", 20.0, 100.0, 32.0), &|text| {
            text.color(Color::rgb(255, 204, 51))
                .shadow([0.0, 0.0, 0.0, 0.7], [2.0, 2.0])
        }),
        (Label::at("More Plain", 20.0, 150.0, 32.0), &|text| {
            text.color(Color::rgb(204, 230, 255))
        }),
    ];
    let mixed = draw(&mut ctx, background, &runs);
    mixed.capture("styled_text/mixed_styles");

    // Each run alone, its band of rows cut out: the runs' glyphs and the
    // styled run's shadow keep to [y, y + 45) of their own y.
    let mut expected = Vec::with_capacity(mixed.pixels.len());
    let alone: Vec<Frame> = runs
        .iter()
        .map(|run| draw(&mut ctx, background, std::slice::from_ref(run)))
        .collect();
    for y in 0..H {
        let band = match y {
            0..95 => &alone[0],
            95..145 => &alone[1],
            _ => &alone[2],
        };
        let row = (y * W * 4) as usize..((y + 1) * W * 4) as usize;
        expected.extend_from_slice(&band.pixels[row]);
    }
    compare_renders(
        "styled_text/mixed_styles",
        &expected,
        &mixed.pixels,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("each run draws as it does alone");
}
