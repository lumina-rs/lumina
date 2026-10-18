//! A shape's silhouette in a rendered frame, checked against the CPU copy of
//! the shader's distance field.
//!
//! `lumina::math::sdf` holds the shader's distance functions (`sdf_compute`
//! holds the two to each other), so it says where a shape's edge lies. A pixel
//! whose centre is clear of that edge is wholly inside or outside and stores
//! the fill or the background exactly; a pixel on the edge stores a blend of
//! the two, and the blends, summed over the shape, make up its area.

use super::frame::{Frame, over};
use lumina::api::{CapStyle, Shape};
use lumina::math::normalize_corner_radii;
use lumina::math::sdf::{
    sd_arc, sd_box_2d, sd_ellipse, sd_line, sd_polygon_rounded, sd_rounded_box,
};

/// How far a pixel centre must sit from an edge for its coverage to be all or
/// nothing. The coverage estimator's 3×3 cells lie within √2/3 px of the
/// centre and each ramps over a sixth of a pixel, so coverage is exact past
/// 0.64 px; the rest is room for the GPU's distance to differ from the CPU's.
pub const CLEAR_OF_EDGE: f32 = 0.75;

/// How far the coverage a silhouette's pixels add up to may stray from its
/// area, per pixel on its edge, in px². The estimator integrates a straight
/// edge exactly, and each edge pixel's coverage is read through an 8-bit sRGB
/// byte, which rounds it by under 0.003 either way; across the shapes tests
/// corners and that rounding leave at most 0.001 px² per edge pixel. An edge
/// that loses the outer half of its anti-aliasing ramp, where it falls inside
/// a pixel, loses about 0.08 px² per edge pixel (an eighth of a pixel per
/// pixel of edge, over a band 1.5 px wide), and an edge drawn half a pixel off
/// moves 0.33, so either fails by a wide margin.
pub const AREA_BUDGET_PER_EDGE_PIXEL: f32 = 0.02;

/// A rectangle of pixels, `[x0, y0, x1, y1)`.
pub type Region = [u32; 4];

/// What a shape is filled with, in linear light: one colour, or a colour per
/// pixel.
pub trait Paint {
    fn at(&self, x: u32, y: u32) -> [f32; 3];
}

impl Paint for [f32; 3] {
    fn at(&self, _: u32, _: u32) -> [f32; 3] {
        *self
    }
}

impl<F: Fn(u32, u32) -> [f32; 3]> Paint for F {
    fn at(&self, x: u32, y: u32) -> [f32; 3] {
        self(x, y)
    }
}

/// A shape as a quad draws it: `shape` in the frame rect `[x, y, width,
/// height]`, with `radii` (top-left, top-right, bottom-right, bottom-left) for
/// a rounded rect. Its distance is what the shader's `calculate_shape_sdf`
/// evaluates for that quad, so the two agree on where the edge is.
#[derive(Debug, Clone, Copy)]
pub struct Placed {
    pub shape: Shape,
    pub rect: [f32; 4],
    pub radii: [f32; 4],
}

impl Placed {
    pub fn new(shape: Shape, rect: [f32; 4]) -> Self {
        Self {
            shape,
            rect,
            radii: [0.0; 4],
        }
    }

    pub fn rounded(rect: [f32; 4], radii: [f32; 4]) -> Self {
        Self {
            shape: Shape::RoundedRect,
            rect,
            radii,
        }
    }

    /// The rect moved by `(dx, dy)`.
    pub fn shifted(self, dx: f32, dy: f32) -> Self {
        let [x, y, w, h] = self.rect;
        Self {
            rect: [x + dx, y + dy, w, h],
            ..self
        }
    }

    /// Signed distance from `point`, in frame pixels, to the shape's edge;
    /// negative inside.
    pub fn distance(&self, point: [f32; 2]) -> f32 {
        let [x, y, w, h] = self.rect;
        let half = [w / 2.0, h / 2.0];
        let p = [point[0] - (x + half[0]), point[1] - (y + half[1])];
        let local = |(u, v): (f32, f32)| [u * w - half[0], v * h - half[1]];
        match self.shape {
            Shape::RoundedRect => sd_rounded_box(p, half, normalize_corner_radii(self.radii, w, h)),
            Shape::Ellipse => sd_ellipse(p, half),
            Shape::Line {
                start,
                end,
                cap,
                thickness,
            } => {
                let cap = match cap {
                    CapStyle::Round => 0,
                    CapStyle::Square => 1,
                    CapStyle::Flat => 2,
                };
                sd_line(p, local(start), local(end), thickness / 2.0, cap).max(sd_box_2d(p, half))
            }
            Shape::Polygon {
                vertices,
                radii,
                count,
            } => {
                let n = usize::from(count);
                let v: Vec<[f32; 2]> = vertices[..n].iter().copied().map(local).collect();
                let r: Vec<f32> = radii[..n].iter().map(|r| r * w.min(h)).collect();
                sd_polygon_rounded(p, &v, &r, n).max(sd_box_2d(p, half))
            }
            Shape::Arc {
                start_angle,
                sweep_angle,
                inner_radius,
                outer_radius,
            } => {
                let half_min = half[0].min(half[1]);
                sd_arc(
                    p,
                    start_angle,
                    sweep_angle,
                    inner_radius * half_min,
                    outer_radius * half_min,
                )
            }
        }
    }

    /// The signed distance at the centre of pixel `(x, y)`.
    pub fn at_pixel(&self, x: u32, y: u32) -> f32 {
        self.distance([x as f32 + 0.5, y as f32 + 0.5])
    }

    /// The pixels the quad can touch, anti-aliasing included, within `frame`.
    pub fn region(&self, frame: &Frame) -> Region {
        let [x, y, w, h] = self.rect;
        let margin = 2.0;
        [
            (x - margin).floor().max(0.0) as u32,
            (y - margin).floor().max(0.0) as u32,
            ((x + w + margin).ceil() as u32).min(frame.width),
            ((y + h + margin).ceil() as u32).min(frame.height),
        ]
    }

    /// The vertices of a polygon in frame pixels.
    pub fn vertices(&self) -> Vec<[f32; 2]> {
        let [x, y, w, h] = self.rect;
        match self.shape {
            Shape::Polygon {
                vertices, count, ..
            } => vertices[..usize::from(count)]
                .iter()
                .map(|&(u, v)| [x + u * w, y + v * h])
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// The pixels of `region`, row by row.
pub fn pixels(region: Region) -> impl Iterator<Item = (u32, u32)> {
    let [x0, y0, x1, y1] = region;
    (y0..y1).flat_map(move |y| (x0..x1).map(move |x| (x, y)))
}

/// The signed distance at the centre of pixel `(x, y)` of a field given in
/// frame pixels.
pub fn centre_distance(distance: &impl Fn([f32; 2]) -> f32, x: u32, y: u32) -> f32 {
    distance([x as f32 + 0.5, y as f32 + 0.5])
}

/// Where a linear colour lies between `background` (0) and `fill` (1), read
/// on the channel the two differ most in.
pub fn blend_of(linear: [f32; 3], fill: [f32; 3], background: [f32; 3]) -> f32 {
    let channel = (0..3)
        .max_by(|&a, &b| {
            let span = |c: usize| (fill[c] - background[c]).abs();
            span(a).total_cmp(&span(b))
        })
        .unwrap_or(0);
    (linear[channel] - background[channel]) / (fill[channel] - background[channel])
}

/// Asserts that every pixel of `region` clear of the edge `distance` draws
/// stores `fill` inside and `background` outside, to within a level.
pub fn assert_clear_pixels(
    frame: &Frame,
    region: Region,
    distance: impl Fn([f32; 2]) -> f32,
    fill: impl Paint,
    background: [f32; 3],
    what: &str,
) {
    let [x0, y0, x1, y1] = region;
    frame.assert_stores(1, &format!("{what}: pixels clear of the edge"), |x, y| {
        if x < x0 || x >= x1 || y < y0 || y >= y1 {
            return None;
        }
        let d = centre_distance(&distance, x, y);
        if d < -CLEAR_OF_EDGE {
            Some(fill.at(x, y))
        } else if d > CLEAR_OF_EDGE {
            Some(background)
        } else {
            None
        }
    });
}

/// Asserts that every pixel of `region` on the edge `distance` draws stores a
/// blend of `fill` and `background`: the colour the channel they differ most
/// in places it at, no more than all of either, on every channel to within
/// two levels.
pub fn assert_edge_blends(
    frame: &Frame,
    region: Region,
    distance: impl Fn([f32; 2]) -> f32,
    fill: impl Paint,
    background: [f32; 3],
    what: &str,
) {
    let [x0, y0, x1, y1] = region;
    frame.assert_stores(2, &format!("{what}: edge pixels"), |x, y| {
        if x < x0 || x >= x1 || y < y0 || y >= y1 {
            return None;
        }
        let d = centre_distance(&distance, x, y);
        let fill = fill.at(x, y);
        (d.abs() <= CLEAR_OF_EDGE).then(|| {
            let blend = blend_of(frame.linear(x, y), fill, background).clamp(0.0, 1.0);
            over(background, fill, blend)
        })
    });
}

/// The coverage the pixels of `region` add up to, each read as a blend of
/// `fill` over `background`, in px².
pub fn coverage_sum(frame: &Frame, region: Region, fill: impl Paint, background: [f32; 3]) -> f32 {
    pixels(region)
        .map(|(x, y)| blend_of(frame.linear(x, y), fill.at(x, y), background))
        .sum()
}

/// How many pixels of `region` lie on the edge `distance` draws.
pub fn edge_pixels(region: Region, distance: impl Fn([f32; 2]) -> f32) -> usize {
    pixels(region)
        .filter(|&(x, y)| centre_distance(&distance, x, y).abs() <= CLEAR_OF_EDGE)
        .count()
}

/// The area `distance` encloses within `region`, in px², by quadrature: a
/// pixel more than a pixel from the edge counts whole or not at all, and the
/// rest are sampled at 1024 points of the R2 low-discrepancy sequence. Unlike
/// a regular grid, its points never line up with an edge of rational slope,
/// which would count a diamond's or a diagonal line's edge in or out along
/// its whole length.
pub fn area(region: Region, distance: impl Fn([f32; 2]) -> f32) -> f32 {
    const SAMPLES: u32 = 1024;
    // The plastic number's reciprocals, which spread the sequence's points
    // most evenly over the square (Roberts, 2018).
    const STEP: [f64; 2] = [0.754_877_666_246_692_7, 0.569_840_290_998_053_3];
    pixels(region)
        .map(|(x, y)| {
            let d = centre_distance(&distance, x, y);
            if d < -1.0 {
                return 1.0;
            }
            if d > 1.0 {
                return 0.0;
            }
            let inside = (0..SAMPLES)
                .filter(|&i| {
                    let [u, v] = STEP.map(|step| (0.5 + step * f64::from(i)).fract() as f32);
                    distance([x as f32 + u, y as f32 + v]) < 0.0
                })
                .count();
            inside as f32 / SAMPLES as f32
        })
        .sum()
}

/// The area of a simple polygon, in px², by the shoelace formula.
pub fn shoelace(vertices: &[[f32; 2]]) -> f32 {
    let twice: f32 = vertices
        .iter()
        .zip(vertices.iter().cycle().skip(1))
        .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
        .sum();
    twice.abs() / 2.0
}

/// Asserts that the coverage of `region`, a blend of `fill` over
/// `background`, adds up to `area` within [`AREA_BUDGET_PER_EDGE_PIXEL`] for
/// each pixel on the edge `distance` draws.
pub fn assert_coverage_is_area(
    frame: &Frame,
    region: Region,
    distance: impl Fn([f32; 2]) -> f32,
    (fill, background): (impl Paint, [f32; 3]),
    area: f32,
    what: &str,
) {
    let covered = coverage_sum(frame, region, fill, background);
    let edge = edge_pixels(region, distance);
    let budget = AREA_BUDGET_PER_EDGE_PIXEL * edge as f32;
    assert!(
        (covered - area).abs() <= budget,
        "{what}: the coverage adds up to {covered:.2} px² where the shape's area is {area:.2} \
         (budget {budget:.2} over {edge} edge pixels)"
    );
}

/// [`assert_clear_pixels`], [`assert_edge_blends`] and
/// [`assert_coverage_is_area`] for one shape drawn over a plain background,
/// against the area its distance field encloses.
pub fn assert_silhouette(
    frame: &Frame,
    shape: Placed,
    fill: impl Paint + Copy,
    background: [f32; 3],
    what: &str,
) {
    let region = shape.region(frame);
    let distance = |p| shape.distance(p);
    assert_clear_pixels(frame, region, distance, fill, background, what);
    assert_edge_blends(frame, region, distance, fill, background, what);
    assert_coverage_is_area(
        frame,
        region,
        distance,
        (fill, background),
        area(region, distance),
        what,
    );
}
