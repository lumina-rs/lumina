//! A glyph's coverage, read off renders of it rather than predicted.
//!
//! Text drawn in white on black stores its coverage at each pixel, and drawn
//! in black on white its complement. An sRGB target stores dark values finely
//! and light ones coarsely, so each pixel is read from the render that stores
//! it dark: either way the coverage is known to a fraction of a level.

use super::area::CLEAR_OF_EDGE;
use super::frame::Frame;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::testing::CompositorTestHarness;

/// A coverage per pixel of one frame.
pub struct Coverage {
    pub on_black: Frame,
    pub on_white: Frame,
}

impl Coverage {
    /// The coverage two renders of one text store: in white on black, and in
    /// black on white.
    pub fn new(on_black: Frame, on_white: Frame) -> Self {
        assert_eq!(
            (on_black.width, on_black.height),
            (on_white.width, on_white.height),
            "both renders are of one frame"
        );
        Self { on_black, on_white }
    }

    /// The coverage at `(x, y)`; nothing is drawn off the frame.
    pub fn at(&self, x: i64, y: i64) -> f32 {
        let inside = (0..i64::from(self.on_black.width)).contains(&x)
            && (0..i64::from(self.on_black.height)).contains(&y);
        if !inside {
            return 0.0;
        }
        let (x, y) = (x as u32, y as u32);
        let lit = self.on_black.linear(x, y)[0];
        if lit < 0.5 {
            lit
        } else {
            1.0 - self.on_white.linear(x, y)[0]
        }
    }
}

/// How far the coverage estimator can over-count a shape's area along its
/// rounded edges, in px² per full turn of arc (a rounded rect's four corners
/// make one). Each of a pixel's 3×3 cells reads the edge as a straight one at
/// its centre's distance, ramping over its own width `h = 1/3` px; integrated
/// across a circle's edge that ramp covers `πr² + πh²/12`, since its outer
/// half sweeps more ring than its inner half gives up. Sampling the ramp at
/// cell centres rather than integrating it is allowed as much again.
pub const ARC_ALLOWANCE: f32 = std::f32::consts::PI / 54.0;

/// The most the coverage estimator over-counts at one sharp convex corner, in
/// px². Only the cell holding the corner errs: it reads the corner as a
/// straight edge, which with the corner at the cell's centre covers half the
/// cell where a quarter is inside. That is a quarter of one of the pixel's
/// nine cells.
pub const CORNER_OVER: f32 = 1.0 / 36.0;

/// The most the coverage estimator under-counts at one sharp convex corner,
/// in px². A corner just outside the cell's centre, diagonally, still covers
/// `(1/2 - 1/(2√2))²` of the cell when the cell's distance to it has already
/// ramped to nothing: 0.0214 of a cell, a ninth of that of the pixel.
pub const CORNER_UNDER: f32 = 0.0214 / 9.0;

/// The linear value an sRGB target's byte `level` stores, for any real level
/// in 0–255, so a byte's rounding interval can be decoded.
fn decode(level: f32) -> f32 {
    let c = level / 255.0;
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// How far the linear value read from `byte` can sit from the value that was
/// stored as it: the wider half of the byte's rounding interval.
fn readback_slack(byte: u8) -> f32 {
    let level = f32::from(byte);
    let below = decode(level) - decode((level - 0.5).max(0.0));
    let above = decode((level + 0.5).min(255.0)) - decode(level);
    below.max(above)
}

impl Coverage {
    /// How far the coverage read at `(x, y)` can sit from the coverage drawn:
    /// half a level of the byte it was read from, in linear light; none off
    /// the frame, where nothing is drawn.
    pub fn slack(&self, x: i64, y: i64) -> f32 {
        let inside = (0..i64::from(self.on_black.width)).contains(&x)
            && (0..i64::from(self.on_black.height)).contains(&y);
        if !inside {
            return 0.0;
        }
        let (x, y) = (x as u32, y as u32);
        let lit = self.on_black.linear(x, y)[0];
        if lit < 0.5 {
            readback_slack(self.on_black.at(x, y)[0])
        } else {
            readback_slack(self.on_white.at(x, y)[0])
        }
    }

    /// The coverage summed over `pixels`, and how far that sum can sit from
    /// the coverage drawn there.
    pub fn sum(&self, pixels: impl IntoIterator<Item = (u32, u32)>) -> (f32, f32) {
        pixels.into_iter().fold((0.0, 0.0), |(sum, slack), (x, y)| {
            (
                sum + self.at(x.into(), y.into()),
                slack + self.slack(x.into(), y.into()),
            )
        })
    }

    /// The area a shape covers, from `distance`, its signed distance at a
    /// pixel's centre (negative inside), and how far that can sit from the
    /// area drawn. A pixel deeper inside than [`CLEAR_OF_EDGE`] counts whole
    /// and one farther out not at all, as the single-sample estimate there
    /// is exact; one nearer the edge counts its coverage as read.
    pub fn area(&self, distance: impl Fn(u32, u32) -> f32) -> (f32, f32) {
        let mut inside = 0.0;
        let mut edge = Vec::new();
        for (x, y) in self.on_black.coordinates() {
            let d = distance(x, y);
            if d < -CLEAR_OF_EDGE {
                inside += 1.0;
            } else if d <= CLEAR_OF_EDGE {
                edge.push((x, y));
            }
        }
        let (sum, slack) = self.sum(edge);
        (inside + sum, slack)
    }

    /// Asserts the shape whose signed distance at a pixel's centre is
    /// `distance` covers `area` px², to within the readback's slack and the
    /// estimator's `allowance`.
    pub fn assert_area(
        &self,
        distance: impl Fn(u32, u32) -> f32,
        area: f32,
        allowance: f32,
        what: &str,
    ) {
        let (covered, slack) = self.area(distance);
        assert!(
            (covered - area).abs() <= slack + allowance,
            "{what}: the pixels are covered {covered} px² in all where the shape covers {area} \
             px² (readback slack {slack}, estimator allowance {allowance})"
        );
    }
}

/// The coverage `quads` draw together on `harness`'s flat path, read off
/// renders of them in white on black and in black on white.
pub fn of_quads(harness: &mut CompositorTestHarness, quads: &[QuadInstance]) -> Coverage {
    let (width, height) = harness.dimensions();
    let mut render = |ink: Color, clear: wgpu::Color| {
        let inked: Vec<QuadInstance> = quads.iter().map(|quad| quad.color(ink)).collect();
        let pixels = harness
            .render_simple(&inked, clear)
            .expect("coverage renders");
        Frame::new(pixels, width, height)
    };
    let on_black = render(Color::WHITE, wgpu::Color::BLACK);
    let on_white = render(Color::BLACK, wgpu::Color::WHITE);
    Coverage::new(on_black, on_white)
}
