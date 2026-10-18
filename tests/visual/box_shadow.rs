//! CSS `box-shadow`: stacked outer and inset shadows, spread, per-corner
//! radii, and the rounded-rect closed form against the ellipse's
//! distance-field fallback.
//!
//! A shadow is the Gaussian blur of the (offset, spread) silhouette, so each
//! test predicts every pixel clear of the shape's edge from `lumina::math::sdf`
//! (unit-tested against a brute-force 2-D convolution): outside, the outer
//! shadows over the clear, last-listed first; inside, the fill under the inset
//! shadows. Colours composite in linear light. Every scene also goes to review
//! (`lumina::testing::capture`) under its old name.

use lumina::math::sdf::{
    gaussian_coverage, rounded_box_shadow, sd_ellipse, sd_rounded_box, spread_corner_radius,
};
use lumina::{Color, Material, QuadInstance, Shadow};

use crate::common::GradientTestHarness;
use crate::common::frame::{Frame, linear_rgb, over};

/// How far a pixel centre must sit from an edge for its coverage to be all or
/// nothing. The coverage estimator's 3×3 cells lie within √2/3 px of the
/// centre and each ramps over a sixth of a pixel, so coverage is exact past
/// 0.64 px; the rest is room for the GPU's distance to differ from the CPU's.
const CLEAR_OF_EDGE: f32 = 0.75;

/// One level of rounding when the GPU's float result and the prediction
/// straddle a byte boundary.
const ROUNDING: u8 = 1;

fn outer(offset: [f32; 2], blur: f32, spread: f32, color: Color) -> Shadow {
    Shadow {
        offset,
        blur,
        spread,
        color,
        inset: false,
    }
}

fn inset(offset: [f32; 2], blur: f32, spread: f32, color: Color) -> Shadow {
    Shadow {
        offset,
        blur,
        spread,
        color,
        inset: true,
    }
}

/// The outline a shape casts its shadows from.
#[derive(Debug, Clone, Copy)]
enum Silhouette {
    /// Corner radii `[top-left, top-right, bottom-right, bottom-left]`, legal
    /// as given (no edge oversubscribed).
    RoundedRect([f32; 4]),
    Ellipse,
}

/// A filled shape and its shadows. The quad is drawn from it and every
/// coverage is evaluated from it, so the two cannot disagree on the scene.
struct Shadowed {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    silhouette: Silhouette,
    fill: Color,
    shadows: Vec<Shadow>,
}

impl Shadowed {
    fn quad(&self, harness: &mut GradientTestHarness) -> QuadInstance {
        let material =
            harness.add_custom_material(Material::new().box_shadow(self.shadows.clone()));
        let quad = QuadInstance::new()
            .at(self.x, self.y)
            .size(self.width, self.height)
            .color(self.fill)
            .material(material);
        match self.silhouette {
            Silhouette::RoundedRect(radii) => quad.corner_radii(radii),
            Silhouette::Ellipse => quad.with_shape_type(1),
        }
    }

    fn half_size(&self) -> [f32; 2] {
        [self.width / 2.0, self.height / 2.0]
    }

    /// Signed distance from `p` (relative to the shape's centre) to the
    /// silhouette, negative inside.
    fn distance(&self, p: [f32; 2]) -> f32 {
        match self.silhouette {
            Silhouette::RoundedRect(radii) => sd_rounded_box(p, self.half_size(), radii),
            Silhouette::Ellipse => sd_ellipse(p, self.half_size()),
        }
    }

    /// How much of the silhouette, offset by `shadow`'s offset, grown by
    /// `growth` and blurred by its σ (half the CSS blur), covers `p`.
    fn blurred(&self, p: [f32; 2], shadow: &Shadow, growth: f32) -> f32 {
        let p = [p[0] - shadow.offset[0], p[1] - shadow.offset[1]];
        let sigma = shadow.blur / 2.0;
        let half = self.half_size().map(|h| (h + growth).max(0.0));
        match self.silhouette {
            // css-backgrounds-3's shadow shape: each corner follows the
            // spread, a small radius growing by less.
            Silhouette::RoundedRect(radii) => rounded_box_shadow(
                half,
                p,
                sigma,
                radii.map(|r| spread_corner_radius(r, growth)),
            ),
            Silhouette::Ellipse => gaussian_coverage(sd_ellipse(p, half), sigma),
        }
    }

    /// How far past the shape the quad grows to hold its outer shadows: the
    /// farthest offset, three σ and spread. Nothing is drawn beyond it.
    fn reach(&self) -> f32 {
        self.shadows
            .iter()
            .filter(|s| !s.inset)
            .map(|s| s.offset[0].hypot(s.offset[1]) + 1.5 * s.blur + s.spread.max(0.0))
            .fold(0.0, f32::max)
    }

    /// The linear colour pixel `(x, y)` stores once this shape is drawn over
    /// `below`; `None` within the anti-aliasing of the shape's edge.
    fn paint(&self, x: u32, y: u32, below: [f32; 3]) -> Option<[f32; 3]> {
        let p = [
            x as f32 + 0.5 - (self.x + self.width / 2.0),
            y as f32 + 0.5 - (self.y + self.height / 2.0),
        ];
        let [hx, hy] = self.half_size();
        let reach = self.reach();
        if p[0].abs() > hx + reach || p[1].abs() > hy + reach {
            return Some(below);
        }
        let d = self.distance(p);
        if d.abs() <= CLEAR_OF_EDGE {
            return None;
        }
        // CSS paints the first-listed shadow on top.
        let stack = self.shadows.iter().rev();
        Some(if d > 0.0 {
            stack.filter(|s| !s.inset).fold(below, |c, s| {
                over(
                    c,
                    linear_rgb(s.color),
                    s.color.a * self.blurred(p, s, s.spread),
                )
            })
        } else {
            stack
                .filter(|s| s.inset)
                .fold(linear_rgb(self.fill), |c, s| {
                    let lit = self.blurred(p, s, -s.spread);
                    over(c, linear_rgb(s.color), s.color.a * (1.0 - lit))
                })
        })
    }
}

/// Draws `shapes` in order over white, hands the frame to review as `name`,
/// and asserts every pixel clear of each shape's edge stores what the shapes'
/// shadows and fills predict.
fn assert_shadows(width: u32, height: u32, shapes: &[Shadowed], name: &str, what: &str) {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(width, height)).expect("headless harness");
    let quads: Vec<QuadInstance> = shapes.iter().map(|s| s.quad(&mut harness)).collect();
    harness
        .context
        .render(&quads, wgpu::Color::WHITE)
        .expect("frame renders");
    let frame = Frame::new(
        harness.context.read_pixels().expect("read pixels"),
        width,
        height,
    );
    frame.capture(name);

    frame.assert_stores(ROUNDING, what, |x, y| {
        shapes
            .iter()
            .try_fold([1.0; 3], |below, shape| shape.paint(x, y, below))
    });
}

/// Identical shadow lists must intern to the same range, so two materials with
/// the same style deduplicate to a single id — while a different list does not.
/// This is the invariant that keeps repeated styles (e.g. every button) cheap.
#[test]
#[ignore = "requires GPU backend"]
fn shadow_lists_deduplicate() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(64, 64)).expect("Failed to create harness");

    let stack = || {
        Material::new().box_shadow(vec![
            outer([0.0, 6.0], 8.0, 0.0, Color::BLACK.with_alpha(0.3)),
            inset([0.0, 4.0], 8.0, 0.0, Color::BLACK.with_alpha(0.8)),
        ])
    };

    let id1 = harness.add_custom_material(stack());
    let id2 = harness.add_custom_material(stack());
    assert_eq!(id1, id2, "identical shadow stacks must deduplicate");

    let different = Material::new().box_shadow(vec![outer(
        [0.0, 2.0],
        4.0,
        0.0,
        Color::BLACK.with_alpha(0.3),
    )]);
    let id3 = harness.add_custom_material(different);
    assert_ne!(
        id1, id3,
        "a different shadow list must be a distinct material"
    );
}

/// A single soft outer shadow lifting a rounded card off the surface: the
/// card's silhouette blurred at σ = 9 (CSS blur 18), 8 px lower, under the
/// card.
#[test]
#[ignore = "requires GPU backend"]
fn an_outer_shadow_is_the_blurred_offset_silhouette() {
    let card = Shadowed {
        x: 110.0,
        y: 80.0,
        width: 180.0,
        height: 130.0,
        silhouette: Silhouette::RoundedRect([20.0; 4]),
        fill: Color::WHITE,
        shadows: vec![outer([0.0, 8.0], 18.0, 0.0, Color::BLACK.with_alpha(0.4))],
    };
    assert_shadows(
        400,
        300,
        &[card],
        "box_shadow/single_outer",
        "an outer shadow",
    );
}

/// The gel-button stack: two outer shadows (drop + ambient) under the button
/// and two inset shadows (deep top shading + inner rim) over its fill, each
/// group painted with its first-listed shadow on top.
#[test]
#[ignore = "requires GPU backend"]
fn stacked_shadows_paint_in_css_order() {
    let button = Shadowed {
        x: 120.0,
        y: 110.0,
        width: 160.0,
        height: 80.0,
        silhouette: Silhouette::RoundedRect([40.0; 4]),
        fill: Color::srgb(0.13, 0.45, 0.78),
        shadows: vec![
            outer([0.0, 6.0], 8.0, 0.0, Color::BLACK.with_alpha(0.3)),
            outer(
                [0.0, 2.0],
                2.0,
                0.0,
                Color::srgb(0.0, 0.3, 0.73).with_alpha(0.5),
            ),
            inset(
                [0.0, 4.0],
                8.0,
                0.0,
                Color::srgb(0.0, 0.07, 0.19).with_alpha(0.8),
            ),
            inset(
                [0.0, 6.0],
                8.0,
                4.0,
                Color::srgb(0.0, 0.3, 0.73).with_alpha(0.75),
            ),
        ],
    };
    assert_shadows(
        400,
        300,
        &[button],
        "box_shadow/stacked",
        "two outer and two inset shadows",
    );
}

/// An inset shadow with positive spread: the silhouette shrinks by the spread
/// before blurring, so the shadow grows inward from every edge, and none of it
/// falls outside the shape.
#[test]
#[ignore = "requires GPU backend"]
fn an_inset_spread_shrinks_the_silhouette_before_blur() {
    let card = Shadowed {
        x: 110.0,
        y: 80.0,
        width: 180.0,
        height: 130.0,
        silhouette: Silhouette::RoundedRect([16.0; 4]),
        fill: Color::srgb(0.9, 0.9, 0.92),
        shadows: vec![inset([0.0, 0.0], 12.0, 6.0, Color::BLACK.with_alpha(0.55))],
    };
    assert_shadows(
        400,
        300,
        &[card],
        "box_shadow/inset_spread",
        "an inset shadow with spread",
    );
}

/// Each corner shadows with its own radius: a card with one sharp corner and
/// an over-half bar in the gel-shine proportions (top arcs cross the
/// horizontal midline, the side edges are fully consumed), each casting an
/// outer and an inset shadow. Before per-corner support both silhouettes
/// shadowed as if every corner had the top-left radius.
#[test]
#[ignore = "requires GPU backend"]
fn each_corner_casts_its_own_radius() {
    let card = Shadowed {
        x: 60.0,
        y: 40.0,
        width: 160.0,
        height: 110.0,
        silhouette: Silhouette::RoundedRect([40.0, 8.0, 24.0, 0.0]),
        fill: Color::WHITE,
        shadows: vec![
            outer([8.0, 10.0], 20.0, 0.0, Color::BLACK.with_alpha(0.45)),
            inset([0.0, 6.0], 10.0, 0.0, Color::BLACK.with_alpha(0.5)),
        ],
    };
    // On the 40 px bar the 30 px top arcs pass the midline and meet the 10 px
    // bottom arcs tangentially (30 + 10 = 40).
    let bar = Shadowed {
        x: 70.0,
        y: 210.0,
        width: 260.0,
        height: 40.0,
        silhouette: Silhouette::RoundedRect([30.0, 30.0, 10.0, 10.0]),
        fill: Color::srgb(0.85, 0.88, 0.95),
        shadows: vec![
            outer(
                [0.0, 8.0],
                14.0,
                0.0,
                Color::srgb(0.05, 0.15, 0.5).with_alpha(0.55),
            ),
            inset([0.0, 4.0], 8.0, 0.0, Color::BLACK.with_alpha(0.6)),
        ],
    };
    assert_shadows(
        400,
        300,
        &[card, bar],
        "box_shadow/per_corner",
        "shadows of per-corner radii",
    );
}

/// An outer spread larger than some radii: css-backgrounds-3 eases the growth
/// with `growth · (1 + (r/growth − 1)³)`, so the nearly sharp corners (r = 2)
/// grow to 7.3 rather than 18 while the round ones (r = 24) grow by the full
/// spread to 40.
#[test]
#[ignore = "requires GPU backend"]
fn outer_spread_eases_small_radii() {
    let card = Shadowed {
        x: 120.0,
        y: 90.0,
        width: 160.0,
        height: 120.0,
        silhouette: Silhouette::RoundedRect([2.0, 24.0, 2.0, 24.0]),
        fill: Color::WHITE,
        shadows: vec![outer(
            [0.0, 0.0],
            6.0,
            16.0,
            Color::srgb(0.1, 0.1, 0.3).with_alpha(0.5),
        )],
    };
    assert_shadows(
        400,
        300,
        &[card],
        "box_shadow/spread_easing",
        "an outer shadow with spread",
    );
}

/// Stacked shadows on an ellipse, where no closed form exists: each is the
/// Gaussian coverage of the distance to the offset ellipse.
#[test]
#[ignore = "requires GPU backend"]
fn an_ellipse_shadows_through_its_distance_field() {
    let ellipse = Shadowed {
        x: 110.0,
        y: 90.0,
        width: 180.0,
        height: 120.0,
        silhouette: Silhouette::Ellipse,
        fill: Color::srgb(0.85, 0.5, 0.3),
        shadows: vec![
            outer([0.0, 6.0], 16.0, 0.0, Color::BLACK.with_alpha(0.4)),
            inset([0.0, 4.0], 10.0, 0.0, Color::BLACK.with_alpha(0.45)),
        ],
    };
    assert_shadows(
        400,
        300,
        &[ellipse],
        "box_shadow/ellipse",
        "outer and inset shadows on an ellipse",
    );
}
