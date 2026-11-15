//! How macOS's font smoothing thickens a glyph.
//!
//! Core Graphics draws text heavier than its outlines unless an application
//! turns font smoothing off. The weight is geometric: the outline is made
//! larger, and the larger shape is covered and blended exactly as the plain
//! one is. [`ink_dilation`] is how far the outline moves and [`dilated`] is
//! the shape it moves to.
//!
//! Two things set the distance: the glyph's size in device pixels per em,
//! and the luminance of its ink, in five steps from dark to white. Light text
//! is thickened most, which is why white on black gains about a third in
//! weight at reading sizes and black on white an eighth. Nothing else was
//! found to matter: not the ink's alpha, not what the text is drawn over, not
//! the font or its weight.
//!
//! The outline does not move along its normals. Every edge moves outward by
//! the distance sideways and by the distance up or down, so a slanted stroke
//! gains more than an upright one, up to 1.41 times at 45 degrees, and a
//! round letter about 1.27 times. The whole shape then sits higher by the
//! distance: its lower edges stay where the plain glyph has them and its
//! upper edges rise by twice the distance.
//!
//! Measured on macOS 27.2 from Core Text drawing into an sRGB bitmap context,
//! smoothed beside unsmoothed: the edges of a straight stem at sub-pixel
//! offsets, at 6 to 200 device pixels per em, in every grey and in colours
//! either side of each step; the width of the diagonals of fourteen letters,
//! 15 to 38 degrees from upright; and the corners of a stem.
//! `scripts/font_smoothing_probe.swift` measures the stem and the weights
//! again.

use super::text_blend::luminance;

/// How far an outline in the darkest inks moves, as a share of the em: the
/// mean over 26 to 48 device pixels per em, where a stem's width reads to
/// one part in 500.
const DARK_INK_EM: f32 = 0.00576;

/// How far an outline in white ink moves, as a share of the em.
const WHITE_INK_EM: f32 = 1.0 / 64.0;

/// The steps between the darkest inks and white. An ink takes the step its
/// luminance is nearest: the distance changed between the sRGB greys 99 and
/// 100, 164 and 165, 207 and 208, 240 and 241, which are the luminances
/// 1/8, 3/8, 5/8 and 7/8, and equally from each step to the next.
const INK_STEPS: f32 = 4.0;

/// The farthest any outline moves, in device pixels. White ink reaches it at
/// 19 device pixels per em and the darkest inks at 52; from 64 to 200 every
/// ink read 0.297.
const FARTHEST_PX: f32 = 19.0 / 64.0;

/// How far, in device pixels, font smoothing moves each edge of a glyph drawn
/// at `device_px_per_em` in `ink` (linear RGB) outward.
pub fn ink_dilation(device_px_per_em: f32, ink: [f32; 3]) -> f32 {
    let step = (luminance(ink) * INK_STEPS).round() / INK_STEPS;
    let per_em = DARK_INK_EM + (WHITE_INK_EM - DARK_INK_EM) * step;
    (per_em * device_px_per_em).clamp(0.0, FARTHEST_PX)
}

/// A point of an outline in device pixels, x to the right and y up.
pub type Point = [f32; 2];

/// One piece of a contour, drawn from where the piece before it ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Segment {
    /// A straight line to a point.
    Line(Point),
    /// A quadratic curve by a control point to a point.
    Quad(Point, Point),
    /// A cubic curve by two control points to a point.
    Cubic(Point, Point, Point),
}

impl Segment {
    fn end(self) -> Point {
        match self {
            Self::Line(end) | Self::Quad(_, end) | Self::Cubic(_, _, end) => end,
        }
    }

    fn moved(self, by: Point) -> Self {
        let moved = |point: Point| add(point, by);
        match self {
            Self::Line(end) => Self::Line(moved(end)),
            Self::Quad(control, end) => Self::Quad(moved(control), moved(end)),
            Self::Cubic(first, second, end) => Self::Cubic(moved(first), moved(second), moved(end)),
        }
    }
}

/// A closed contour of an outline: where it starts and the pieces that
/// follow. A contour that does not end where it started is closed by a
/// straight line.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Contour {
    /// Where the contour starts.
    pub start: Point,
    /// The pieces that follow, each from the end of the one before.
    pub segments: Vec<Segment>,
}

fn add(a: Point, b: Point) -> Point {
    [a[0] + b[0], a[1] + b[1]]
}

fn lerp(a: Point, b: Point, t: f32) -> Point {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// Twice the area a contour's points enclose, positive when they run
/// anticlockwise. Control points count as corners, which is enough to tell
/// which way an outline runs.
fn doubled_area(contour: &Contour) -> f32 {
    let mut points = vec![contour.start];
    for segment in &contour.segments {
        match *segment {
            Segment::Line(end) => points.push(end),
            Segment::Quad(control, end) => points.extend([control, end]),
            Segment::Cubic(first, second, end) => points.extend([first, second, end]),
        }
    }
    (0..points.len())
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % points.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum()
}

/// Where between its ends (exclusive) a curve turns back along x or along y,
/// in order: the values of `t` at which either coordinate of its derivative,
/// `a t^2 + b t + c`, is zero.
fn turning_points(a: Point, b: Point, c: Point) -> Vec<f32> {
    let mut turns = Vec::new();
    for axis in 0..2 {
        let (a, b, c) = (a[axis], b[axis], c[axis]);
        if a == 0.0 {
            if b != 0.0 {
                turns.push(-c / b);
            }
            continue;
        }
        let discriminant = b * b - 4.0 * a * c;
        if discriminant >= 0.0 {
            let root = discriminant.sqrt();
            turns.extend([(-b - root) / (2.0 * a), (-b + root) / (2.0 * a)]);
        }
    }
    turns.retain(|t| *t > 0.0 && *t < 1.0);
    turns.sort_by(f32::total_cmp);
    turns.dedup();
    turns
}

/// A curve from `from` cut into pieces that each run one way along x and one
/// way along y. A straight line is one such piece already.
fn monotone_pieces(from: Point, segment: Segment) -> Vec<Segment> {
    let scaled = |point: Point, by: f32| [point[0] * by, point[1] * by];
    let turns = match segment {
        Segment::Line(_) => return vec![segment],
        // The derivative of a quadratic is linear in `t`.
        Segment::Quad(control, end) => turning_points(
            [0.0; 2],
            add(add(from, scaled(control, -2.0)), end),
            add(control, scaled(from, -1.0)),
        ),
        Segment::Cubic(first, second, end) => turning_points(
            add(
                add(end, scaled(second, -3.0)),
                add(scaled(first, 3.0), scaled(from, -1.0)),
            ),
            scaled(add(add(second, scaled(first, -2.0)), from), 2.0),
            add(first, scaled(from, -1.0)),
        ),
    };

    let mut pieces = Vec::with_capacity(turns.len() + 1);
    let (mut from, mut rest, mut cut_so_far) = (from, segment, 0.0);
    for turn in turns {
        // The part already cut off shortens what `turn` is a share of.
        let t = (turn - cut_so_far) / (1.0 - cut_so_far);
        let (head, tail) = split(from, rest, t);
        from = head.end();
        pieces.push(head);
        rest = tail;
        cut_so_far = turn;
    }
    pieces.push(rest);
    pieces
}

/// The two curves a curve from `from` is at either side of `t`.
fn split(from: Point, segment: Segment, t: f32) -> (Segment, Segment) {
    match segment {
        Segment::Line(end) => {
            let middle = lerp(from, end, t);
            (Segment::Line(middle), Segment::Line(end))
        }
        Segment::Quad(control, end) => {
            let (a, b) = (lerp(from, control, t), lerp(control, end, t));
            let middle = lerp(a, b, t);
            (Segment::Quad(a, middle), Segment::Quad(b, end))
        }
        Segment::Cubic(first, second, end) => {
            let (a, b, c) = (
                lerp(from, first, t),
                lerp(first, second, t),
                lerp(second, end, t),
            );
            let (d, e) = (lerp(a, b, t), lerp(b, c, t));
            let middle = lerp(d, e, t);
            (Segment::Cubic(a, d, middle), Segment::Cubic(e, c, end))
        }
    }
}

/// How far a piece running from `from` to `to` moves: `distance` outward
/// along each axis its outward side faces, and `distance` up with the rest
/// of the shape. A piece that runs along an axis faces only the other one.
fn shift(from: Point, to: Point, distance: f32, ink_on_left: bool) -> Point {
    let along = [to[0] - from[0], to[1] - from[1]];
    let outward = if ink_on_left {
        [along[1], -along[0]]
    } else {
        [-along[1], along[0]]
    };
    let facing = |side: f32| {
        if side > 0.0 {
            distance
        } else if side < 0.0 {
            -distance
        } else {
            0.0
        }
    };
    [facing(outward[0]), facing(outward[1]) + distance]
}

/// The outline macOS's font smoothing draws in place of `contours`: every
/// edge `distance` farther out sideways and up or down, and the whole shape
/// `distance` higher.
///
/// Each contour is cut where it turns back along x or y. A piece between two
/// turns faces one way along each axis, so it moves as a whole; where two
/// neighbours move apart a straight line joins them, which is what flattens
/// the top of a thickened `o` and bevels the corners of a thickened stem.
/// Where they move together they overlap, inside the ink, which a non-zero
/// fill ignores: the result is for filling by that rule. Which side of a
/// contour is ink is read from the way the outline runs as a whole, so a
/// counter, which runs the other way, closes in.
pub fn dilated(contours: &[Contour], distance: f32) -> Vec<Contour> {
    let ink_on_left = contours.iter().map(doubled_area).sum::<f32>() > 0.0;
    contours
        .iter()
        .map(|contour| {
            let mut moved = Contour::default();
            let mut from = contour.start;
            let mut drawn_to: Option<Point> = None;
            let closing =
                (from_end(contour) != contour.start).then_some(Segment::Line(contour.start));
            for segment in contour.segments.iter().copied().chain(closing) {
                for piece in monotone_pieces(from, segment) {
                    let to = piece.end();
                    if to != from {
                        let by = shift(from, to, distance, ink_on_left);
                        let start = add(from, by);
                        match drawn_to {
                            None => moved.start = start,
                            Some(end) if end != start => moved.segments.push(Segment::Line(start)),
                            Some(_) => {}
                        }
                        moved.segments.push(piece.moved(by));
                        drawn_to = Some(add(to, by));
                    }
                    from = to;
                }
            }
            moved
        })
        .collect()
}

/// Where a contour's last piece ends.
fn from_end(contour: &Contour) -> Point {
    contour
        .segments
        .last()
        .map_or(contour.start, |segment| segment.end())
}

/// The highest an outline reaches. Its curves are cut where they turn back,
/// so the highest point of each is an end of one of its pieces.
fn top(contours: &[Contour]) -> f32 {
    let mut top = f32::MIN;
    for contour in contours {
        let mut from = contour.start;
        top = top.max(from[1]);
        for segment in &contour.segments {
            for piece in monotone_pieces(from, *segment) {
                top = top.max(piece.end()[1]);
            }
            from = segment.end();
        }
    }
    top
}

/// [`dilated`], for an outline that was fitted to the pixel grid: the part
/// of the thicker shape above the baseline is squeezed until its top is
/// where the plain outline's is.
///
/// Core Graphics fits small text to pixel rows after thickening it, so a
/// smoothed glyph is as tall as the unsmoothed one and its strokes grow into
/// the space inside it. Hinting fits an outline before it is thickened here,
/// and the growth upward would lift the top of every letter off the row it
/// was fitted to, by up to 0.6 px. How Core Graphics fits was not worked out;
/// this keeps what its pixels show. Against its smoothed text at 11 to 16 px
/// per em, hinted text thickened this way weighs 0.96 to 1.03 in black and in
/// white ink, where [`dilated`] alone gives 0.99 to 1.07.
///
/// The baseline is `y = 0`. An outline that does not rise above it is left
/// as [`dilated`] has it.
pub fn dilated_to_height(contours: &[Contour], distance: f32) -> Vec<Contour> {
    let mut moved = dilated(contours, distance);
    let (plain, thick) = (top(contours), top(&moved));
    if plain > 0.0 && thick > plain {
        let squeeze = |point: &mut Point| {
            if point[1] > 0.0 {
                point[1] *= plain / thick;
            }
        };
        for contour in &mut moved {
            squeeze(&mut contour.start);
            for segment in &mut contour.segments {
                match segment {
                    Segment::Line(end) => squeeze(end),
                    Segment::Quad(control, end) => [control, end].into_iter().for_each(squeeze),
                    Segment::Cubic(first, second, end) => {
                        [first, second, end].into_iter().for_each(squeeze);
                    }
                }
            }
        }
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::srgb_f32_to_linear;

    fn grey(byte: u8) -> [f32; 3] {
        [srgb_f32_to_linear(f32::from(byte) / 255.0); 3]
    }

    /// The distance Core Graphics moved a stem's edges, per side in device
    /// pixels, as read from its pixels to within 0.003.
    fn assert_measured(device_px_per_em: f32, ink: [f32; 3], measured: f32) {
        let dilation = ink_dilation(device_px_per_em, ink);
        assert!(
            (dilation - measured).abs() < 0.003,
            "{device_px_per_em} px per em in {ink:?}: {dilation}, measured {measured}"
        );
    }

    #[test]
    fn black_ink_matches_what_core_graphics_drew() {
        for (size, measured) in [
            (9.0, 0.0510),
            (13.0, 0.0745),
            (16.0, 0.0902),
            (26.0, 0.1502),
            (32.0, 0.1839),
            (48.0, 0.2773),
        ] {
            assert_measured(size, grey(0), measured);
        }
    }

    #[test]
    fn white_ink_matches_what_core_graphics_drew() {
        for (size, measured) in [
            (9.0, 0.1408),
            (13.0, 0.2047),
            (16.0, 0.2498),
            (18.0, 0.2835),
        ] {
            assert_measured(size, grey(255), measured);
        }
    }

    #[test]
    fn no_outline_moves_farther_than_the_cap() {
        for size in [20.0, 32.0, 64.0, 200.0] {
            assert_measured(size, grey(255), 0.297);
        }
        for size in [64.0, 96.0, 200.0] {
            assert_measured(size, grey(0), 0.297);
        }
    }

    #[test]
    fn an_ink_takes_the_step_its_luminance_is_nearest() {
        let at_16 = |byte| ink_dilation(16.0, grey(byte));
        for (below, above) in [(99, 100), (164, 165), (207, 208), (240, 241)] {
            assert!(
                at_16(above) - at_16(below) > 0.03,
                "the distance steps between grey {below} and grey {above}"
            );
        }
        for (first, last) in [(0, 99), (100, 164), (165, 207), (208, 240), (241, 255)] {
            assert_eq!(
                at_16(first),
                at_16(last),
                "greys {first} to {last} are one step"
            );
        }
        for (byte, measured) in [(128, 0.1328), (180, 0.1723), (224, 0.2091)] {
            assert_measured(16.0, grey(byte), measured);
        }
    }

    #[test]
    fn a_colour_is_stepped_by_its_luminance() {
        let ink = |r: u8, g: u8, b: u8| [grey(r)[0], grey(g)[0], grey(b)[0]];
        for (colour, measured) in [
            (ink(0, 0, 255), 0.0902),
            (ink(255, 0, 0), 0.1320),
            (ink(0, 190, 0), 0.1325),
            (ink(0, 200, 0), 0.1708),
            (ink(0, 255, 0), 0.2105),
            (ink(255, 255, 0), 0.2497),
        ] {
            assert_measured(16.0, colour, measured);
        }
    }

    fn polygon(points: &[Point]) -> Contour {
        Contour {
            start: points[0],
            segments: points[1..]
                .iter()
                .map(|&point| Segment::Line(point))
                .collect(),
        }
    }

    /// The corners of a contour's outline, its curves walked in 32 steps.
    fn corners(contour: &Contour) -> Vec<Point> {
        let mut points = vec![contour.start];
        let mut from = contour.start;
        for segment in &contour.segments {
            for step in 1..=32 {
                let (head, _) = split(from, *segment, step as f32 / 32.0);
                points.push(head.end());
            }
            from = segment.end();
        }
        points
    }

    fn area(contour: &Contour) -> f32 {
        doubled_area(&polygon(&corners(contour))).abs() / 2.0
    }

    /// The least and greatest x, then the least and greatest y.
    fn bounds(contour: &Contour) -> [f32; 4] {
        let points = corners(contour);
        let span = |axis: usize| {
            points
                .iter()
                .fold([f32::MAX, f32::MIN], |[low, high], point| {
                    [low.min(point[axis]), high.max(point[axis])]
                })
        };
        let ([left, right], [bottom, top]) = (span(0), span(1));
        [left, right, bottom, top]
    }

    fn assert_near(actual: &[f32], expected: &[f32], within: f32) {
        assert_eq!(actual.len(), expected.len());
        for (a, e) in actual.iter().zip(expected) {
            assert!((a - e).abs() <= within, "{actual:?} is not {expected:?}");
        }
    }

    const STEM: [Point; 4] = [[0.0, 0.0], [2.0, 0.0], [2.0, 10.0], [0.0, 10.0]];

    #[test]
    fn a_stem_grows_sideways_and_upward_from_its_foot() {
        let moved = dilated(&[polygon(&STEM)], 0.25);
        assert_eq!(
            moved,
            [polygon(&[
                [0.0, 0.0],
                [2.0, 0.0],
                [2.25, 0.25],
                [2.25, 10.25],
                [2.0, 10.5],
                [0.0, 10.5],
                [-0.25, 10.25],
                [-0.25, 0.25],
            ])]
        );
    }

    #[test]
    fn the_way_an_outline_runs_does_not_change_its_shape() {
        let mut clockwise = STEM;
        clockwise.reverse();
        let (one_way, other_way) = (
            dilated(&[polygon(&STEM)], 0.25),
            dilated(&[polygon(&clockwise)], 0.25),
        );
        assert_eq!(bounds(&one_way[0]), bounds(&other_way[0]));
        assert_eq!(area(&one_way[0]), area(&other_way[0]));
        // Two and a half wide and ten and a half tall, less four corners
        // bevelled a quarter each way.
        assert_near(&[area(&one_way[0])], &[2.5 * 10.5 - 4.0 * 0.03125], 1e-4);
    }

    /// Core Graphics widened the diagonals of fourteen letters by
    /// `2 d (|nx| + |ny|)` along their normals: a stroke that leans gains
    /// from the sideways move and from the vertical one.
    #[test]
    fn a_leaning_stroke_gains_from_both_moves() {
        // One wide at any height, leaning three across for every four up.
        let stroke = polygon(&[[0.0, 0.0], [1.0, 0.0], [4.0, 4.0], [3.0, 4.0]]);
        let moved = dilated(&[stroke], 0.2);
        let width_at = |y: f32| {
            let points = corners(&moved[0]);
            let crossings: Vec<f32> = (0..points.len())
                .filter_map(|i| {
                    let (a, b) = (points[i], points[(i + 1) % points.len()]);
                    ((a[1] - y) * (b[1] - y) < 0.0)
                        .then(|| a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]))
                })
                .collect();
            assert_eq!(crossings.len(), 2, "the stroke is crossed once each side");
            (crossings[0] - crossings[1]).abs()
        };
        // Sideways it gains 0.2 each side; the upper edge of its lower side
        // stays and that of its upper side rises 0.4, which a lean of 3 in 4
        // turns into 0.3 more across.
        // Read between the corners the walk along each edge leaves.
        assert_near(&[width_at(2.03)], &[1.0 + 0.4 + 0.3], 1e-5);
    }

    #[test]
    fn a_counter_closes_in() {
        let body = polygon(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]);
        let counter = polygon(&[[3.0, 3.0], [3.0, 7.0], [7.0, 7.0], [7.0, 3.0]]);
        let moved = dilated(&[body.clone(), counter.clone()], 0.25);
        assert_near(&bounds(&moved[0]), &[-0.25, 10.25, 0.0, 10.5], 0.0);
        // Its sides come in a quarter each. The ink under it rises a half
        // and the ink over it stays, as the body's own upper and lower edges
        // do. Each side keeps its length, so its ends reach a quarter past
        // the corners into the ink, where they change nothing.
        let edges: Vec<[Point; 2]> = {
            let points = corners(&moved[1]);
            (0..points.len())
                .map(|i| [points[i], points[(i + 1) % points.len()]])
                .filter(|[a, b]| a[0] == b[0] || a[1] == b[1])
                .collect()
        };
        let sides: Vec<f32> = edges
            .iter()
            .filter(|[a, b]| a[0] == b[0] && a != b)
            .map(|[a, _]| a[0])
            .collect();
        let floors: Vec<f32> = edges
            .iter()
            .filter(|[a, b]| a[1] == b[1] && a != b)
            .map(|[a, _]| a[1])
            .collect();
        assert!(sides.contains(&3.25) && sides.contains(&6.75), "{sides:?}");
        assert!(floors.contains(&3.5) && floors.contains(&7.0), "{floors:?}");

        // The counter alone would be ink the other way round: read with the
        // body, it is the body that says which side the ink is on.
        let alone = dilated(&[counter], 0.25);
        assert_near(&bounds(&alone[0]), &[2.75, 7.25, 3.0, 7.5], 0.0);
    }

    #[test]
    fn a_fitted_outline_keeps_its_height_and_thickens_inward() {
        let body = polygon(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]);
        let counter = polygon(&[[3.0, 3.0], [3.0, 7.0], [7.0, 7.0], [7.0, 3.0]]);
        let moved = dilated_to_height(&[body, counter], 0.25);
        assert_near(&bounds(&moved[0]), &[-0.25, 10.25, 0.0, 10.0], 1e-6);
        // The bar under the counter and the bar over it each gain a third of
        // a pixel on their three: the counter's floor rises and its ceiling
        // comes down, where unsqueezed only the floor would move.
        let [.., floor, ceiling] = {
            let mut heights: Vec<f32> = corners(&moved[1])
                .windows(2)
                .filter(|pair| pair[0][1] == pair[1][1] && pair[0] != pair[1])
                .map(|pair| pair[0][1])
                .collect();
            heights.sort_by(f32::total_cmp);
            [heights[0], heights[0], heights[heights.len() - 1]]
        };
        assert_near(
            &[floor, ceiling],
            &[3.5 * 10.0 / 10.5, 7.0 * 10.0 / 10.5],
            1e-5,
        );
    }

    #[test]
    fn what_hangs_under_the_baseline_is_not_squeezed() {
        // A stem from three under the baseline to seven over it.
        let stem = polygon(&[[0.0, -3.0], [2.0, -3.0], [2.0, 7.0], [0.0, 7.0]]);
        let moved = dilated_to_height(std::slice::from_ref(&stem), 0.25);
        assert_near(&bounds(&moved[0]), &[-0.25, 2.25, -3.0, 7.0], 1e-6);
        // Its sides start a quarter above its foot, as unsqueezed.
        let lowest_side = |contours: &[Contour]| {
            corners(&contours[0])
                .iter()
                .filter(|point| point[0] < 0.0)
                .fold(f32::MAX, |low, point| low.min(point[1]))
        };
        assert_near(
            &[lowest_side(&moved)],
            &[lowest_side(&dilated(&[stem], 0.25))],
            1e-6,
        );
    }

    #[test]
    fn an_outline_under_the_baseline_is_dilated_as_any_other() {
        let comma = polygon(&[[0.0, -3.0], [2.0, -3.0], [2.0, -1.0], [0.0, -1.0]]);
        assert_eq!(
            dilated_to_height(std::slice::from_ref(&comma), 0.25),
            dilated(&[comma], 0.25)
        );
    }

    /// A circle of four cubic arcs, anticlockwise from its rightmost point.
    fn circle(radius: f32) -> Contour {
        let k = radius * 0.552_284_8;
        let r = radius;
        Contour {
            start: [r, 0.0],
            segments: vec![
                Segment::Cubic([r, k], [k, r], [0.0, r]),
                Segment::Cubic([-k, r], [-r, k], [-r, 0.0]),
                Segment::Cubic([-r, -k], [-k, -r], [0.0, -r]),
                Segment::Cubic([k, -r], [r, -k], [r, 0.0]),
            ],
        }
    }

    #[test]
    fn a_round_shape_gains_more_than_a_stem_its_size() {
        let (radius, distance) = (10.0, 0.25);
        let round = circle(radius);
        let moved = dilated(std::slice::from_ref(&round), distance);
        assert_near(&bounds(&moved[0]), &[-10.25, 10.25, -10.0, 10.5], 1e-5);
        // Each quarter moves a quarter out both ways, leaving a strip
        // `2 d` wide across each of the two diameters and a square in the
        // middle: `8 r d + 4 d^2` in all, where moving every edge along its
        // normal would add `2 pi r d`.
        let gained = area(&moved[0]) - area(&round);
        assert_near(
            &[gained],
            &[8.0 * radius * distance + 4.0 * distance * distance],
            1e-3,
        );
    }

    #[test]
    fn a_curve_is_cut_where_it_turns_back() {
        // An arch that rises and falls in one curve, on a flat foot.
        let arch = Contour {
            start: [4.0, 0.0],
            segments: vec![Segment::Quad([2.0, 4.0], [0.0, 0.0])],
        };
        let moved = dilated(&[arch], 0.5);
        // Its crown, at half its control point's height, rises a whole
        // pixel; its two halves part by a pixel there and a flat joins them.
        assert_near(&bounds(&moved[0]), &[-0.5, 4.5, 0.0, 3.0], 1e-6);
        let flat = moved[0]
            .segments
            .iter()
            .any(|segment| matches!(*segment, Segment::Line(end) if end == [1.5, 3.0]));
        assert!(flat, "{:?}", moved[0]);
    }

    #[test]
    fn a_cubic_that_turns_twice_along_an_axis_is_cut_at_both() {
        // An S on its side: up, down and up again along y, always rightward.
        let pieces = monotone_pieces(
            [0.0, 0.0],
            Segment::Cubic([1.0, 3.0], [2.0, -3.0], [3.0, 0.0]),
        );
        assert_eq!(pieces.len(), 3);
        let mut from = [0.0, 0.0];
        let mut rises = Vec::new();
        for piece in pieces {
            assert!(piece.end()[0] > from[0], "every piece runs rightward");
            rises.push(piece.end()[1] > from[1]);
            from = piece.end();
        }
        assert_eq!(rises, [true, false, true]);
        assert_near(&from, &[3.0, 0.0], 1e-6);
    }

    #[test]
    fn a_contour_with_no_length_stays_empty() {
        let point = Contour {
            start: [1.0, 1.0],
            segments: vec![Segment::Line([1.0, 1.0])],
        };
        assert_eq!(dilated(&[point], 0.25)[0].segments, []);
    }

    #[test]
    fn a_size_of_nothing_moves_nothing() {
        assert_eq!(ink_dilation(0.0, grey(255)), 0.0);
        assert_eq!(ink_dilation(-4.0, grey(255)), 0.0);
    }
}
