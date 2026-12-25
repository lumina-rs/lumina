//! Scores one renderer's text against another's.
//!
//! Two renderers asked for the same line of text put it at slightly different
//! places, so their pixels cannot be subtracted as they come. Each render is
//! first read as an [`InkMap`]: how much of the ink colour each pixel holds
//! over the paper colour, in the encoded bytes a display is sent. That makes
//! a dark-on-light and a light-on-dark render, or a grayscale and an
//! LCD-subpixel one, the same kind of thing. [`score`] then lays the test map
//! over the reference by whole pixels and states what differs: how much ink
//! there is, how concentrated it is, whether it has the same shape, how wide
//! the line runs and the fraction of a pixel left between the two.
//! [`motion`] reads one renderer's maps of a line drawn at successive
//! fractions of a pixel and states how its ink changes as it moves and how
//! closely it follows.
//!
//! Nothing here draws: the maps come from whatever produced the pixels, so
//! one scoring serves every platform's reference.

/// How much ink each pixel of a render holds: `0.0` is bare paper, `1.0` the
/// full ink colour.
///
/// The amount is measured on encoded sRGB bytes, the values a display is
/// sent and close to how light a pixel looks, not on linear light. A
/// renderer that blends coverage on encoded bytes therefore stores its
/// coverage as its ink; one that blends in linear light stores less ink for
/// the same coverage of a dark colour on a light one, and more for a light
/// colour on a dark one, which is the difference in weight the eye sees.
#[derive(Debug, Clone, PartialEq)]
pub struct InkMap {
    width: u32,
    height: u32,
    ink: Vec<f32>,
}

/// The side of the square window structural similarity is taken over, in
/// pixels: the block size of the original SSIM measure.
const WINDOW: usize = 8;

/// How far one window starts from the last, in pixels: half a window, so
/// every stroke falls well inside at least one.
const WINDOW_STEP: usize = WINDOW / 2;

/// The least ink a window holds, in either render, to count toward the
/// similarity: one pixel's worth. Windows of bare paper are alike in every
/// render and would pull every score toward 1.
const WINDOW_INK: f64 = 1.0;

/// SSIM's stabilising constants `(K·L)²` for ink in `0.0..=1.0` (`L = 1`),
/// with the measure's standard `K₁ = 0.01` and `K₂ = 0.03`.
const C1: f64 = 0.01 * 0.01;
const C2: f64 = 0.03 * 0.03;

/// How far, in whole pixels, the overlay is tried either side of where the
/// two lines' top-left corners meet. One renderer's first stroke or tallest
/// glyph can start a pixel before another's, from hinting or a wider soft
/// edge; the rest is margin.
const ALIGN_REACH: i64 = 3;

/// The registration stops once a step moves it less than this, in pixels: a
/// tenth of the hundredths its results are read to.
const REGISTRATION_SETTLED: f64 = 0.001;

/// The most steps a registration takes. From the half pixel a whole-pixel
/// overlay can leave, each step closes most of what remains, and real text
/// settles in three to five; a pair that never settles (two renders with
/// little in common) stops here with the estimate it has.
const REGISTRATION_STEPS: u32 = 12;

/// The least ink a column or row holds to count as part of the line, in
/// pixels of full ink: an eighth, below any stroke's edge and above stray
/// fringe.
const LINE_INK: f64 = 0.125;

impl InkMap {
    /// Reads `rgba`, `width * height` sRGB-encoded RGBA pixels of text drawn
    /// in `ink` over `paper`.
    ///
    /// Each pixel is projected onto the line from `paper` to `ink` in encoded
    /// RGB and clamped to it, so the coloured fringe of an LCD-subpixel
    /// render counts by the ink its three channels hold together.
    ///
    /// `None` when `rgba` is not `width * height` pixels, or `ink` and
    /// `paper` are one colour and no pixel can tell them apart.
    pub fn from_rgba8(
        width: u32,
        height: u32,
        rgba: &[u8],
        ink: [u8; 3],
        paper: [u8; 3],
    ) -> Option<Self> {
        let pixels = (width as usize).checked_mul(height as usize)?;
        if rgba.len() != pixels.checked_mul(4)? {
            return None;
        }
        let axis = [0, 1, 2].map(|i| f32::from(ink[i]) - f32::from(paper[i]));
        let length_squared: f32 = axis.iter().map(|a| a * a).sum();
        if length_squared == 0.0 {
            return None;
        }
        let ink = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| {
                let along: f32 = (0..3)
                    .map(|i| (f32::from(pixel[i]) - f32::from(paper[i])) * axis[i])
                    .sum();
                (along / length_squared).clamp(0.0, 1.0)
            })
            .collect();
        Some(Self { width, height, ink })
    }

    /// A map of the given ink amounts, row by row, each clamped to
    /// `0.0..=1.0`.
    ///
    /// `None` when `ink` is not `width * height` long.
    pub fn from_ink(width: u32, height: u32, ink: Vec<f32>) -> Option<Self> {
        let pixels = (width as usize).checked_mul(height as usize)?;
        if ink.len() != pixels {
            return None;
        }
        let ink = ink.into_iter().map(|a| a.clamp(0.0, 1.0)).collect();
        Some(Self { width, height, ink })
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The ink at `(x, y)`; off the map there is only paper.
    pub fn at(&self, x: i64, y: i64) -> f32 {
        let inside =
            (0..i64::from(self.width)).contains(&x) && (0..i64::from(self.height)).contains(&y);
        if !inside {
            return 0.0;
        }
        let index = y as usize * self.width as usize + x as usize;
        self.ink.get(index).copied().unwrap_or(0.0)
    }

    /// The ink on the whole map, in pixels of full ink: its weight.
    pub fn weight(&self) -> f64 {
        self.ink.iter().map(|&a| f64::from(a)).sum()
    }

    /// How concentrated the ink is: the ink level of the pixel the average
    /// unit of ink sits in, `Σa² / Σa`.
    ///
    /// `1.0` when every inked pixel is fully inked, as hard-edged strokes
    /// standing on whole pixels nearly are; lower the more of the ink lies
    /// in partly covered pixels, as soft or thin strokes leave it. `None`
    /// for a map with no ink.
    pub fn density(&self) -> Option<f64> {
        let weight = self.weight();
        let squared: f64 = self.ink.iter().map(|&a| f64::from(a) * f64::from(a)).sum();
        (weight > 0.0).then_some(squared / weight)
    }

    /// The box the line fills: its first and last inked columns and rows,
    /// `[left, top, right, bottom]`. `None` for a map with no line on it.
    fn line_bounds(&self) -> Option<[u32; 4]> {
        let mut columns = vec![0.0_f64; self.width as usize];
        let mut rows = vec![0.0_f64; self.height as usize];
        for (index, &a) in self.ink.iter().enumerate() {
            let (x, y) = (index % self.width as usize, index / self.width as usize);
            if let (Some(column), Some(row)) = (columns.get_mut(x), rows.get_mut(y)) {
                *column += f64::from(a);
                *row += f64::from(a);
            }
        }
        let span = |sums: &[f64]| {
            let first = sums.iter().position(|&sum| sum >= LINE_INK)?;
            let last = sums.iter().rposition(|&sum| sum >= LINE_INK)?;
            Some((first as u32, last as u32))
        };
        let ((left, right), (top, bottom)) = (span(&columns)?, span(&rows)?);
        Some([left, top, right, bottom])
    }

    /// How wide the line runs: the pixels from its first inked column to its
    /// last. `0` for a map with no line on it.
    pub fn ink_width(&self) -> u32 {
        self.line_bounds()
            .map_or(0, |[left, _, right, _]| right - left + 1)
    }

    /// The sum of absolute ink differences from `reference` when this map is
    /// read `shift` pixels along from it.
    fn difference(&self, reference: &Self, shift: [i64; 2]) -> f64 {
        // Every pixel either map inks is inside one of the two frames.
        let left = shift[0].min(0);
        let top = shift[1].min(0);
        let right = (i64::from(self.width) + shift[0]).max(i64::from(reference.width));
        let bottom = (i64::from(self.height) + shift[1]).max(i64::from(reference.height));
        let mut sum = 0.0;
        for y in top..bottom {
            for x in left..right {
                let test = self.at(x - shift[0], y - shift[1]);
                sum += f64::from((test - reference.at(x, y)).abs());
            }
        }
        sum
    }

    /// Where this map lies best over `reference`: the whole-pixel shift of
    /// this map that leaves the least ink unmatched, searched around the
    /// shift that brings the two lines' top-left corners together. The
    /// corners, not the centres of ink: two renderers that weigh thin
    /// strokes differently have centres pixels apart with the lines in one
    /// place.
    fn shift_onto(&self, reference: &Self) -> Option<[i64; 2]> {
        let (own, theirs) = (self.line_bounds()?, reference.line_bounds()?);
        let corner = [0, 1].map(|i| i64::from(theirs[i]) - i64::from(own[i]));
        let mut best = (f64::INFINITY, corner);
        for dy in -ALIGN_REACH..=ALIGN_REACH {
            for dx in -ALIGN_REACH..=ALIGN_REACH {
                let shift = [corner[0] + dx, corner[1] + dy];
                let unmatched = self.difference(reference, shift);
                if unmatched < best.0 {
                    best = (unmatched, shift);
                }
            }
        }
        Some(best.1)
    }

    /// The mean structural similarity of this map, moved by `shift`, and
    /// `reference`, over every window either inks. `None` when no window
    /// holds ink.
    fn similarity(&self, reference: &Self, shift: [i64; 2]) -> Option<f64> {
        let n = (WINDOW * WINDOW) as f64;
        let (mut sum, mut windows) = (0.0, 0_u32);
        let reach = |extent: u32| (0..i64::from(extent)).step_by(WINDOW_STEP);
        for top in reach(reference.height) {
            for left in reach(reference.width) {
                let (mut a, mut b, mut aa, mut bb, mut ab) = (0.0, 0.0, 0.0, 0.0, 0.0);
                for y in top..top + WINDOW as i64 {
                    for x in left..left + WINDOW as i64 {
                        let test = f64::from(self.at(x - shift[0], y - shift[1]));
                        let refer = f64::from(reference.at(x, y));
                        a += test;
                        b += refer;
                        aa += test * test;
                        bb += refer * refer;
                        ab += test * refer;
                    }
                }
                if a < WINDOW_INK && b < WINDOW_INK {
                    continue;
                }
                let (mean_a, mean_b) = (a / n, b / n);
                let var_a = aa / n - mean_a * mean_a;
                let var_b = bb / n - mean_b * mean_b;
                let cov = ab / n - mean_a * mean_b;
                sum += ((2.0 * mean_a * mean_b + C1) * (2.0 * cov + C2))
                    / ((mean_a * mean_a + mean_b * mean_b + C1) * (var_a + var_b + C2));
                windows += 1;
            }
        }
        (windows > 0).then(|| sum / f64::from(windows))
    }

    /// The ink at a point between pixel centres, by linear interpolation: the
    /// map as it would read moved by a fraction of a pixel. For a stroke at
    /// least a pixel wide that is its coverage there exactly.
    fn between(&self, x: f64, y: f64) -> f64 {
        let (left, top) = (x.floor(), y.floor());
        let (fx, fy) = (x - left, y - top);
        let at = |dx: i64, dy: i64| f64::from(self.at(left as i64 + dx, top as i64 + dy));
        let upper = at(0, 0) * (1.0 - fx) + at(1, 0) * fx;
        let lower = at(0, 1) * (1.0 - fx) + at(1, 1) * fx;
        upper * (1.0 - fy) + lower * fy
    }

    /// How far this map, moved by `shift`, still sits from `reference`, as a
    /// fraction of a pixel `[x, y]`, right and down positive.
    ///
    /// Least-squares registration: the map is moved back by the estimate so
    /// far, and the ink the two still do not share, weighed by how the ink
    /// changes from pixel to pixel, says how much further to go. A centre of
    /// ink would not do: two renderers that weigh thin strokes differently
    /// move a line's centre without moving the line. This reads only where
    /// ink changes, and a change of weight alone leaves it at zero.
    ///
    /// Both maps hold a line: the caller has laid one over the other.
    fn residual(&self, reference: &Self, shift: [i64; 2]) -> [f64; 2] {
        let refer = |x: i64, y: i64| f64::from(reference.at(x, y));
        // One pixel past both frames, where a stroke on an edge still has a
        // gradient.
        let left = shift[0].min(0) - 1;
        let top = shift[1].min(0) - 1;
        let right = (i64::from(self.width) + shift[0]).max(i64::from(reference.width)) + 1;
        let bottom = (i64::from(self.height) + shift[1]).max(i64::from(reference.height)) + 1;

        let mut apart = [0.0_f64; 2];
        for _ in 0..REGISTRATION_STEPS {
            let test = |x: i64, y: i64| {
                self.between(
                    (x - shift[0]) as f64 + apart[0],
                    (y - shift[1]) as f64 + apart[1],
                )
            };
            let (mut xx, mut xy, mut yy, mut xe, mut ye) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for y in top..bottom {
                for x in left..right {
                    let gx =
                        (test(x + 1, y) - test(x - 1, y) + refer(x + 1, y) - refer(x - 1, y)) / 4.0;
                    let gy =
                        (test(x, y + 1) - test(x, y - 1) + refer(x, y + 1) - refer(x, y - 1)) / 4.0;
                    let unshared = test(x, y) - refer(x, y);
                    xx += gx * gx;
                    xy += gx * gy;
                    yy += gy * gy;
                    xe += gx * unshared;
                    ye += gy * unshared;
                }
            }
            // A map moved by `d` differs from the other by `-d · gradient`:
            // two equations in its two components. They always have one
            // solution, because ink that ends somewhere changes both ways
            // there, and never in step with itself across a whole frame.
            let determinant = xx * yy - xy * xy;
            let step = [
                -(yy * xe - xy * ye) / determinant,
                -(xx * ye - xy * xe) / determinant,
            ];
            apart = [apart[0] + step[0], apart[1] + step[1]];
            if step[0].abs().max(step[1].abs()) < REGISTRATION_SETTLED {
                break;
            }
        }
        apart
    }
}

/// How a test render of one line of text differs from a reference render of
/// it. Every ratio is test over reference, so `1.0` is "the same".
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Score {
    /// Ink on the test render over ink on the reference: below `1.0` the
    /// test's text is lighter, above it heavier.
    pub weight: f64,
    /// The test's [`InkMap::density`] over the reference's: below `1.0` the
    /// test's strokes are softer or thinner where they are darkest.
    pub density: f64,
    /// Mean structural similarity (SSIM) of the two maps once overlaid, over
    /// 8×8 windows that hold ink: `1.0` for the same shapes in the same
    /// place, lower as strokes differ in form, sharpness or position.
    pub similarity: f64,
    /// The width the test's line runs over the reference's: off `1.0` the
    /// two space their glyphs differently.
    pub width: f64,
    /// The fraction of a pixel the test's line still sits from the
    /// reference's once overlaid by whole pixels, `[x, y]`, right and down
    /// positive. The whole pixels are not reported: they come from where
    /// each renderer was asked to anchor the line, not from how it draws.
    pub offset: [f64; 2],
}

/// Scores `test` against `reference`, two renders of one line of text at one
/// pixel density.
///
/// The frames may differ in size and the line may sit anywhere in each: the
/// maps are overlaid by whole pixels first. `None` when either render holds
/// no line: less than an eighth of a pixel of ink in any column or row.
pub fn score(test: &InkMap, reference: &InkMap) -> Option<Score> {
    let shift = test.shift_onto(reference)?;
    Some(Score {
        weight: test.weight() / reference.weight(),
        density: test.density()? / reference.density()?,
        similarity: test.similarity(reference, shift)?,
        width: f64::from(test.ink_width()) / f64::from(reference.ink_width()),
        offset: test.residual(reference, shift),
    })
}

/// The direction a line of text is moved in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// Along the line.
    Horizontal,
    /// Across it.
    Vertical,
}

/// How one renderer's text behaves as it moves by fractions of a pixel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    /// How much the line's ink changes on the way: its largest weight less
    /// its smallest, over its mean. Text whose flicker is not near zero
    /// brightens and dims as it glides.
    pub flicker: f64,
    /// How far the line strays from where it was asked to be: the
    /// root-mean-square, in pixels, of each step's movement from the first
    /// less the movement asked for. A renderer that draws every fraction
    /// scores near zero; one that snaps to whole pixels stands still and
    /// then jumps, and scores 0.29 over a pixel of even steps.
    pub tracking: f64,
}

/// Reads `steps`, one renderer's renders of one line drawn at successive
/// positions along `axis`, each with the distance in pixels it was asked to
/// move from the first position.
///
/// `None` for fewer than two steps or a step with no line on it.
pub fn motion(axis: Axis, steps: &[(f32, &InkMap)]) -> Option<Motion> {
    let (&(first_asked, first), rest) = steps.split_first()?;
    if rest.is_empty() {
        return None;
    }
    let along = match axis {
        Axis::Horizontal => 0,
        Axis::Vertical => 1,
    };
    let (mut lightest, mut heaviest, mut total) = (f64::INFINITY, 0.0_f64, 0.0);
    let mut squared_error = 0.0;
    for &(asked, map) in steps {
        let weight = map.weight();
        lightest = lightest.min(weight);
        heaviest = heaviest.max(weight);
        total += weight;
        // Laid over the first step by `shift`, the step sits that many
        // whole pixels back from it, and a fraction on.
        let shift = map.shift_onto(first)?;
        let moved = map.residual(first, shift)[along] - shift[along] as f64;
        let error = moved - f64::from(asked - first_asked);
        squared_error += error * error;
    }
    let count = steps.len() as f64;
    Some(Motion {
        flicker: (heaviest - lightest) / (total / count),
        tracking: (squared_error / count).sqrt(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 48;
    const H: u32 = 24;

    /// A map whose pixel `(x, y)` holds `ink(x, y)`.
    fn map(ink: impl Fn(u32, u32) -> f32) -> InkMap {
        let pixels = (0..H).flat_map(|y| (0..W).map(move |x| (x, y)));
        InkMap::from_ink(W, H, pixels.map(|(x, y)| ink(x, y)).collect()).expect("W × H amounts")
    }

    /// The ink a pixel holds of a stroke covering `from..to` along one axis.
    fn covered(pixel: u32, from: f32, to: f32) -> f32 {
        let (near, far) = (pixel as f32, pixel as f32 + 1.0);
        (far.min(to) - near.max(from)).clamp(0.0, 1.0)
    }

    /// Two upright strokes and a bar across them, an "H", with its left edge
    /// at `x` and its strokes `stem` wide.
    fn letter(x: f32, stem: f32) -> InkMap {
        map(|px, py| {
            let rows = covered(py, 6.0, 18.0);
            let left = covered(px, x, x + stem);
            let right = covered(px, x + 10.0, x + 10.0 + stem);
            let bar = covered(px, x, x + 10.0 + stem) * covered(py, 11.0, 13.0);
            (rows * (left + right)).max(bar)
        })
    }

    fn rgba(pixels: &[[u8; 3]]) -> Vec<u8> {
        pixels
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect()
    }

    fn close(actual: f64, expected: f64, within: f64) -> bool {
        (actual - expected).abs() <= within
    }

    #[test]
    fn dark_ink_on_light_paper_reads_as_ink() {
        let pixels = rgba(&[[255; 3], [0; 3], [128; 3]]);
        let map = InkMap::from_rgba8(3, 1, &pixels, [0; 3], [255; 3]).expect("three pixels");
        assert_eq!(map.at(0, 0), 0.0);
        assert_eq!(map.at(1, 0), 1.0);
        assert!(close(f64::from(map.at(2, 0)), 127.0 / 255.0, 1e-6));
    }

    #[test]
    fn light_ink_on_dark_paper_reads_the_same_way() {
        let pixels = rgba(&[[0; 3], [255; 3], [64; 3]]);
        let map = InkMap::from_rgba8(3, 1, &pixels, [255; 3], [0; 3]).expect("three pixels");
        assert_eq!(map.at(0, 0), 0.0);
        assert_eq!(map.at(1, 0), 1.0);
        assert!(close(f64::from(map.at(2, 0)), 64.0 / 255.0, 1e-6));
    }

    /// An LCD-subpixel edge darkens its channels by different amounts; the
    /// pixel holds the mean of them.
    #[test]
    fn a_coloured_fringe_counts_by_the_ink_of_its_channels() {
        let pixels = rgba(&[[255, 153, 51]]);
        let map = InkMap::from_rgba8(1, 1, &pixels, [0; 3], [255; 3]).expect("one pixel");
        assert!(close(f64::from(map.at(0, 0)), 0.4, 1e-6));
    }

    #[test]
    fn coloured_ink_is_measured_along_its_own_line() {
        let (ink, paper) = ([200, 30, 30], [20, 30, 90]);
        let half = [110, 30, 60];
        let pixels = rgba(&[paper, ink, half]);
        let map = InkMap::from_rgba8(3, 1, &pixels, ink, paper).expect("three pixels");
        assert_eq!(map.at(0, 0), 0.0);
        assert_eq!(map.at(1, 0), 1.0);
        assert!(close(f64::from(map.at(2, 0)), 0.5, 1e-6));
    }

    #[test]
    fn a_pixel_past_either_colour_is_clamped() {
        let pixels = rgba(&[[10; 3], [250; 3]]);
        let map = InkMap::from_rgba8(2, 1, &pixels, [20; 3], [240; 3]).expect("two pixels");
        assert_eq!(map.at(0, 0), 1.0);
        assert_eq!(map.at(1, 0), 0.0);
    }

    #[test]
    fn unreadable_renders_are_refused() {
        let pixels = rgba(&[[0; 3], [255; 3]]);
        assert!(InkMap::from_rgba8(2, 1, &pixels, [7; 3], [7; 3]).is_none());
        assert!(InkMap::from_rgba8(3, 1, &pixels, [0; 3], [255; 3]).is_none());
        assert!(InkMap::from_rgba8(u32::MAX, u32::MAX, &pixels, [0; 3], [255; 3]).is_none());
        assert!(InkMap::from_ink(2, 2, vec![0.0; 3]).is_none());
        assert!(InkMap::from_ink(u32::MAX, u32::MAX, vec![0.0; 3]).is_none());
    }

    #[test]
    fn a_map_keeps_its_size_and_clamps_what_it_is_given() {
        let map = InkMap::from_ink(2, 1, vec![-0.5, 1.5]).expect("two amounts");
        assert_eq!((map.width(), map.height()), (2, 1));
        assert_eq!((map.at(0, 0), map.at(1, 0)), (0.0, 1.0));
    }

    #[test]
    fn there_is_only_paper_off_the_map() {
        let map = map(|_, _| 1.0);
        for (x, y) in [(-1, 0), (0, -1), (i64::from(W), 0), (0, i64::from(H))] {
            assert_eq!(map.at(x, y), 0.0);
        }
    }

    #[test]
    fn weight_is_the_ink_on_the_map() {
        let stroke = map(|x, y| covered(x, 10.0, 12.5) * covered(y, 4.0, 14.0));
        assert!(close(stroke.weight(), 25.0, 1e-4));
    }

    #[test]
    fn density_tells_hard_strokes_from_soft_ones() {
        let hard = map(|x, _| covered(x, 10.0, 12.0));
        let soft = map(|x, _| 0.5 * covered(x, 10.0, 14.0));
        assert!(close(hard.weight(), soft.weight(), 1e-4));
        assert!(close(hard.density().expect("ink"), 1.0, 1e-6));
        assert!(close(soft.density().expect("ink"), 0.5, 1e-6));
    }

    #[test]
    fn the_ink_width_runs_from_the_first_stroke_to_the_last() {
        assert_eq!(letter(8.0, 2.0).ink_width(), 12);
        // Less than an eighth of a pixel of ink in a column is fringe.
        let faint = map(|x, y| if (x, y) == (3, 3) { 0.1 } else { 0.0 });
        assert_eq!(faint.ink_width(), 0);
    }

    #[test]
    fn a_blank_map_has_no_measures() {
        let blank = map(|_, _| 0.0);
        assert_eq!(blank.weight(), 0.0);
        assert_eq!(blank.ink_width(), 0);
        assert!(blank.density().is_none());
        assert!(score(&blank, &letter(8.0, 2.0)).is_none());
        assert!(score(&letter(8.0, 2.0), &blank).is_none());
    }

    /// Ink too faint to make a column or a row is no line to lay another
    /// over.
    #[test]
    fn a_render_without_a_line_is_not_scored() {
        let faint = map(|x, y| if (x, y) == (3, 3) { 0.1 } else { 0.0 });
        assert!(score(&letter(8.0, 2.0), &faint).is_none());
        assert!(score(&faint, &letter(8.0, 2.0)).is_none());
    }

    #[test]
    fn a_render_scores_one_against_itself() {
        let letter = letter(8.0, 2.0);
        let score = score(&letter, &letter).expect("ink in both");
        assert!(close(score.weight, 1.0, 1e-9));
        assert!(close(score.density, 1.0, 1e-9));
        assert!(close(score.similarity, 1.0, 1e-9));
        assert!(close(score.width, 1.0, 1e-9));
        assert!(close(score.offset[0], 0.0, 1e-9) && close(score.offset[1], 0.0, 1e-9));
    }

    /// Where each renderer anchors a line is not a difference in how it
    /// draws: whole pixels between the two are taken out before scoring.
    #[test]
    fn whole_pixels_between_two_renders_do_not_count() {
        let reference = letter(8.0, 2.0);
        let moved = letter(19.0, 2.0);
        let score = score(&moved, &reference).expect("ink in both");
        assert!(close(score.similarity, 1.0, 1e-9));
        assert!(close(score.offset[0], 0.0, 1e-6));
    }

    /// Renders of different frame sizes compare: the reference's line sits
    /// in a wider, taller frame here.
    #[test]
    fn frames_of_different_sizes_compare() {
        let small = letter(8.0, 2.0);
        let (wide, tall) = (W + 20, H + 10);
        let ink = (0..tall)
            .flat_map(|y| (0..wide).map(move |x| (x, y)))
            .map(|(x, y)| small.at(i64::from(x) - 15, i64::from(y) - 7))
            .collect();
        let large = InkMap::from_ink(wide, tall, ink).expect("wide × tall amounts");
        for (test, reference) in [(&small, &large), (&large, &small)] {
            let score = score(test, reference).expect("ink in both");
            assert!(close(score.weight, 1.0, 1e-6));
            assert!(close(score.similarity, 1.0, 1e-6));
        }
    }

    #[test]
    fn a_fraction_of_a_pixel_between_two_renders_is_reported() {
        let reference = letter(8.0, 2.0);
        let nudged = letter(8.25, 2.0);
        let score = score(&nudged, &reference).expect("ink in both");
        assert!(close(score.offset[0], 0.25, 0.01), "{:?}", score.offset);
        assert!(close(score.offset[1], 0.0, 1e-9));
        let back = super::score(&reference, &nudged).expect("ink in both");
        assert!(close(back.offset[0], -0.25, 0.01), "{:?}", back.offset);
        assert!(close(score.weight, 1.0, 1e-5));
        assert!(score.similarity < 0.999, "{}", score.similarity);
        assert!(score.density < 1.0, "{}", score.density);
    }

    /// A renderer that draws partly covered pixels lighter thins a soft
    /// stroke more than a hard one. With the hard stroke at one end of the
    /// line the centre of ink moves toward it, by 3.5 px here, though no
    /// stroke has moved: neither the overlay nor the offset reads the
    /// centre.
    #[test]
    fn a_change_of_weight_is_not_an_offset() {
        let strokes = |soft: f32| {
            map(move |x, y| {
                let hard = covered(x, 8.0, 11.0);
                let soft = soft * (covered(x, 30.5, 31.5) + covered(x, 34.5, 35.5));
                covered(y, 6.0, 18.0) * (hard + soft)
            })
        };
        let (reference, thinned) = (strokes(1.0), strokes(0.5));
        let centre = |map: &InkMap| {
            let pixels = (0..H).flat_map(|y| (0..W).map(move |x| (x, y)));
            let moment: f64 = pixels
                .map(|(x, y)| f64::from(x) * f64::from(map.at(i64::from(x), i64::from(y))))
                .sum();
            moment / map.weight()
        };
        assert!(close(centre(&reference) - centre(&thinned), 3.525, 1e-4));

        let score = score(&thinned, &reference).expect("ink in both");
        assert!(close(score.offset[0], 0.0, 1e-9), "{:?}", score.offset);
        assert!(close(score.offset[1], 0.0, 1e-9), "{:?}", score.offset);
        assert!(close(score.weight, 0.8, 1e-6));
    }

    #[test]
    fn heavier_strokes_weigh_more() {
        let reference = letter(8.0, 2.0);
        let bold = letter(8.0, 3.0);
        let score = score(&bold, &reference).expect("ink in both");
        assert!(score.weight > 1.3, "{}", score.weight);
        assert!(score.similarity < 0.95, "{}", score.similarity);
        assert!(close(score.width, 13.0 / 12.0, 1e-9));
    }

    /// The same shapes at four fifths of the ink: lighter and less dense by
    /// that much, and nearly the same structure.
    #[test]
    fn fainter_strokes_weigh_less_in_the_same_shape() {
        let reference = letter(8.0, 2.0);
        let faint = map(|x, y| 0.8 * reference.at(i64::from(x), i64::from(y)));
        let score = score(&faint, &reference).expect("ink in both");
        assert!(close(score.weight, 0.8, 1e-6));
        assert!(close(score.density, 0.8, 1e-6));
        assert!(score.similarity > 0.95 && score.similarity < 1.0);
    }

    #[test]
    fn text_that_tracks_its_position_moves_without_flicker() {
        let steps: Vec<(f32, InkMap)> = (0..8)
            .map(|i| i as f32 / 8.0)
            .map(|moved| (moved, letter(8.0 + moved, 2.0)))
            .collect();
        let steps: Vec<(f32, &InkMap)> = steps.iter().map(|(at, map)| (*at, map)).collect();
        let motion = motion(Axis::Horizontal, &steps).expect("eight inked steps");
        assert!(motion.flicker < 1e-5, "{}", motion.flicker);
        assert!(motion.tracking < 0.01, "{}", motion.tracking);
    }

    /// Text drawn on whole pixels only stands still while it is asked to
    /// move: at 0, ¼, ½ and ¾ px it is 0, ¼, ½ and ¾ px behind.
    #[test]
    fn text_snapped_to_whole_pixels_does_not_track() {
        let still = letter(8.0, 2.0);
        let steps: Vec<(f32, &InkMap)> = (0..4).map(|i| (i as f32 / 4.0, &still)).collect();
        let motion = motion(Axis::Horizontal, &steps).expect("four inked steps");
        assert_eq!(motion.flicker, 0.0);
        let expected = ((0.0 + 0.0625 + 0.25 + 0.5625) / 4.0_f64).sqrt();
        assert!(close(motion.tracking, expected, 1e-9));
    }

    /// A line that thins as it moves flickers, and is still where it was
    /// asked to be: its lost ink is not read as movement.
    #[test]
    fn ink_that_changes_on_the_way_flickers() {
        let full = map(|x, y| covered(x, 10.0, 14.0) * covered(y, 4.0, 14.0));
        let thin = map(|x, y| 0.5 * covered(x, 10.0, 14.0) * covered(y, 4.25, 14.25));
        let steps = [(0.0, &full), (0.25, &thin)];
        let motion = motion(Axis::Vertical, &steps).expect("two inked steps");
        // Weights 40 and 20 about a mean of 30.
        assert!(close(motion.flicker, 20.0 / 30.0, 1e-6));
        assert!(motion.tracking < 0.01, "{}", motion.tracking);
    }

    /// A step a whole pixel and a fraction on is read as both.
    #[test]
    fn movement_past_a_whole_pixel_is_tracked() {
        let steps: Vec<(f32, InkMap)> = [0.0, 0.75, 1.25, 2.0]
            .map(|moved| (moved, letter(8.0 + moved, 2.0)))
            .into();
        let steps: Vec<(f32, &InkMap)> = steps.iter().map(|(at, map)| (*at, map)).collect();
        let motion = motion(Axis::Horizontal, &steps).expect("four inked steps");
        assert!(motion.tracking < 0.01, "{}", motion.tracking);
    }

    #[test]
    fn motion_needs_two_inked_steps() {
        let letter = letter(8.0, 2.0);
        let blank = map(|_, _| 0.0);
        assert!(motion(Axis::Horizontal, &[]).is_none());
        assert!(motion(Axis::Horizontal, &[(0.0, &letter)]).is_none());
        assert!(motion(Axis::Horizontal, &[(0.0, &letter), (0.5, &blank)]).is_none());
        assert!(motion(Axis::Horizontal, &[(0.0, &blank), (0.5, &letter)]).is_none());
    }
}
