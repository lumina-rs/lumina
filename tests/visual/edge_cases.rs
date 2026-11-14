//! Quads and backdrop regions at the edges of what the flat path is asked to
//! draw: zero, sub-pixel and oversized geometry, geometry past the frame's
//! edges, radii past their box, alphas at their extremes, deep overlap.
//!
//! Scenes on whole pixels are predicted on the CPU (`common::zorder`), and a
//! shape's area is read off its coverage (`common::coverage`); a scene that
//! should look like a simpler one is compared with it (`compare_renders`).
//! Every scene also goes to review under its old golden's name.

use crate::common::coverage::{self, ARC_ALLOWANCE, CORNER_OVER, CORNER_UNDER};
use crate::common::frame::{Frame, linear_rgb, over, srgb_byte};
use crate::common::rounded_rect::RoundedRect;
use crate::common::zorder::Scene;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::compositor::{BackdropConfig, BackdropRegion};
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};

fn harness(width: u32, height: u32) -> CompositorTestHarness {
    pollster::block_on(CompositorTestHarness::new(width, height)).expect("harness")
}

fn wgpu_color([r, g, b]: [f32; 3]) -> wgpu::Color {
    let [r, g, b] = [r, g, b].map(f64::from);
    wgpu::Color { r, g, b, a: 1.0 }
}

fn frame(harness: &CompositorTestHarness, pixels: Vec<u8>) -> Frame {
    let (width, height) = harness.dimensions();
    Frame::new(pixels, width, height)
}

/// Draws `quads` over `clear`, a linear-light colour.
fn render(harness: &mut CompositorTestHarness, quads: &[QuadInstance], clear: [f32; 3]) -> Frame {
    let pixels = harness
        .render_simple(quads, wgpu_color(clear))
        .expect("frame renders");
    frame(harness, pixels)
}

/// Draws `background`, frosts it in `regions`, then draws `foreground`, all
/// over `clear`.
fn render_backdrop(
    harness: &mut CompositorTestHarness,
    background: &[QuadInstance],
    regions: &[BackdropRegion],
    foreground: &[QuadInstance],
    clear: [f32; 3],
) -> Frame {
    let pixels = harness
        .render_with_backdrop(background, regions, foreground, wgpu_color(clear))
        .expect("frame renders");
    frame(harness, pixels)
}

/// The RGBA8 pixels of `frame` inside `[x, y, width, height]`.
fn crop(frame: &Frame, [x, y, width, height]: [u32; 4]) -> Vec<u8> {
    (y..y + height)
        .flat_map(|row| (x..x + width).flat_map(move |col| frame.at(col, row)))
        .collect()
}

/// A quad with no width, no height or neither draws nothing at all, not even
/// an anti-aliased hairline: the frame is the one its 50% reference quad
/// makes alone.
#[test]
#[ignore = "requires GPU backend"]
fn zero_size_quads_draw_nothing() {
    let mut harness = harness(200, 200);
    let reference = RoundedRect::uniform([60.0, 60.0, 80.0, 80.0], 0.0);
    let grey = Color::rgb(128, 128, 128).with_alpha(0.5);
    let empty = [
        ([50.0, 50.0], [0.0, 100.0], Color::rgb(255, 0, 0)),
        ([100.0, 50.0], [100.0, 0.0], Color::rgb(0, 255, 0)),
        ([75.0, 100.0], [0.0, 0.0], Color::rgb(0, 0, 255)),
    ]
    .map(|([x, y], [width, height], color)| {
        QuadInstance::new()
            .at(x, y)
            .size(width, height)
            .color(color)
    });

    let alone = render(&mut harness, &[reference.instance(grey)], [1.0; 3]);
    let mut quads = empty.to_vec();
    quads.push(reference.instance(grey));
    let with_empty = render(&mut harness, &quads, [1.0; 3]);
    with_empty.capture("edge_cases/zero_size_quads");

    let scene = Scene::new([1.0; 3], vec![reference.layer(0.0, grey)]);
    alone.assert_stores(1, "the reference quad", |x, y| scene.at(x, y));
    let (width, height) = harness.dimensions();
    compare_renders(
        "edge_cases/zero_size_quads",
        &alone.pixels,
        &with_empty.pixels,
        width,
        height,
        Fuzz::EXACT,
    )
    .expect("zero-size quads leave the frame as the reference alone draws it");
}

/// Quads reaching past the frame's left and top edges draw the part inside
/// it, where it belongs.
#[test]
#[ignore = "requires GPU backend"]
fn quads_past_the_frames_edges_draw_the_part_inside() {
    let mut harness = harness(200, 200);
    let quads = [
        ([-50.0, 50.0, 100.0, 100.0], Color::rgb(204, 51, 51)),
        ([100.0, -30.0, 80.0, 80.0], Color::rgb(51, 204, 51)),
        ([-25.0, -25.0, 100.0, 100.0], Color::rgb(51, 51, 204)),
    ]
    .map(|(rect, color)| (RoundedRect::uniform(rect, 0.0), color));

    let frame = render(
        &mut harness,
        &quads.map(|(shape, color)| shape.instance(color)),
        [1.0; 3],
    );
    frame.capture("edge_cases/negative_position");
    let scene = Scene::new(
        [1.0; 3],
        quads
            .iter()
            .map(|(shape, color)| shape.layer(0.0, *color))
            .collect(),
    );
    frame.assert_stores(0, "quads past the edges", |x, y| scene.at(x, y));
}

/// A quad twice the frame's size covers all of it, and a translucent quad
/// blends over it as over any other.
#[test]
#[ignore = "requires GPU backend"]
fn a_quad_larger_than_the_frame_covers_it() {
    let mut harness = harness(200, 200);
    let quads = [
        ([-100.0, -100.0, 400.0, 400.0], Color::rgb(77, 128, 179)),
        ([50.0, 50.0, 100.0, 100.0], Color::WHITE.with_alpha(0.5)),
    ]
    .map(|(rect, color)| (RoundedRect::uniform(rect, 0.0), color));

    let frame = render(
        &mut harness,
        &quads.map(|(shape, color)| shape.instance(color)),
        [1.0; 3],
    );
    frame.capture("edge_cases/oversized_quads");
    let scene = Scene::new(
        [1.0; 3],
        quads
            .iter()
            .map(|(shape, color)| shape.layer(0.0, *color))
            .collect(),
    );
    frame.assert_stores(1, "an oversized quad", |x, y| scene.at(x, y));
}

/// Radii past their box scale down by the CSS overlap rule: radius 100 on
/// an 80-wide box and radius 200 on a 60-wide one both become stadiums, and
/// each shape covers the area of its stadium.
#[test]
#[ignore = "requires GPU backend"]
fn radii_past_their_box_scale_down_to_fit() {
    let mut harness = harness(300, 200);
    let shapes = [
        (
            RoundedRect::uniform([20.0, 50.0, 80.0, 100.0], 100.0),
            Color::rgb(204, 77, 77),
        ),
        (
            RoundedRect::uniform([120.0, 50.0, 60.0, 80.0], 200.0),
            Color::rgb(77, 204, 77),
        ),
        (
            RoundedRect::uniform([200.0, 50.0, 80.0, 100.0], 20.0),
            Color::rgb(77, 77, 204),
        ),
    ];

    let frame = render(
        &mut harness,
        &shapes.map(|(shape, color)| shape.instance(color)),
        [1.0; 3],
    );
    frame.capture("edge_cases/oversized_corner_radii");
    let scene = Scene::new(
        [1.0; 3],
        shapes
            .iter()
            .map(|(shape, color)| shape.layer(0.0, *color))
            .collect(),
    );
    frame.assert_stores(0, "radii past their box", |x, y| scene.at(x, y));

    // The scaled radii are a stadium's: half the narrower side.
    for ((shape, _), stadium) in shapes.iter().zip([40.0, 30.0]) {
        let radii = shape.drawn_radii();
        assert!(
            radii.iter().all(|r| (r - stadium).abs() < 1e-4),
            "{radii:?} scale to {stadium}"
        );
    }
    for (i, (shape, _)) in shapes.iter().enumerate() {
        let coverage = coverage::of_quads(&mut harness, &[shape.instance(Color::WHITE)]);
        coverage.assert_area(
            |x, y| shape.distance(x, y),
            shape.area(),
            shape.turns() * ARC_ALLOWANCE,
            &format!("shape {i}"),
        );
    }
}

/// Frosted regions flush with the frame's right edge, bottom edge and
/// corner blur the frame as if its edge content went on past it, and leave
/// everything outside them as drawn.
///
/// The frame is compared with the same scene drawn `MARGIN` px into a larger
/// frame whose blue really does go on, cut back to the original's size. The
/// frost runs without its noise grain there, since grain follows the screen
/// position and the larger frame moves it; vibrancy and brightness stay.
///
/// Both frames are a power of two across and down, 256 and 512. A blur tap's
/// position is a pixel's divided by its frame's size, which is then exact in
/// both, so the two frames filter the same texels at the same weights. At
/// other sizes the quotient rounds, differently in each frame, and a renderer
/// that filters in floating point from the position it is given rounds a tap
/// midway between two texels up in one frame and down in the other:
/// lavapipe stored a level's difference in 3 pixels at 300 × 200 in
/// 556 × 456, and in none at any pair of power-of-two sizes.
#[test]
#[ignore = "requires GPU backend"]
fn backdrop_regions_at_the_frames_edges_blur_what_it_holds() {
    // Past the blur's reach (σ 20, so about 60 px), and a whole number of
    // the half-resolution capture's texels at every level of its pyramid.
    const MARGIN: f32 = 128.0;
    const SQUARE: [f32; 4] = [56.0, 106.0, 100.0, 100.0];
    // Flush with the right edge, the bottom edge, and both.
    const REGIONS: [[f32; 4]; 3] = [
        [156.0, 106.0, 100.0, 100.0],
        [6.0, 156.0, 100.0, 100.0],
        [156.0, 156.0, 100.0, 100.0],
    ];
    let (width, height) = (256.0, 256.0);
    let blue = Color::rgb(77, 128, 179);
    let yellow = Color::rgb(230, 204, 51);
    let scene_at = |dx: f32, dy: f32, frame: [f32; 2], config: &BackdropConfig| {
        let background = vec![
            QuadInstance::new().size(frame[0], frame[1]).color(blue),
            QuadInstance::new()
                .at(SQUARE[0] + dx, SQUARE[1] + dy)
                .size(SQUARE[2], SQUARE[3])
                .color(yellow),
        ];
        let regions =
            REGIONS.map(|[x, y, w, h]| BackdropRegion::new(x + dx, y + dy, w, h, *config));
        (background, regions)
    };

    let frosted = BackdropConfig::frosted_glass();
    let grainless = BackdropConfig {
        noise_intensity: 0.0,
        ..BackdropConfig::frosted_glass()
    };
    let mut harness = harness(width as u32, height as u32);
    let (background, regions) = scene_at(0.0, 0.0, [width, height], &frosted);
    render_backdrop(&mut harness, &background, &regions, &[], [1.0; 3])
        .capture("edge_cases/backdrop_at_edge");
    let (background, regions) = scene_at(0.0, 0.0, [width, height], &grainless);
    let at_edge = render_backdrop(&mut harness, &background, &regions, &[], [1.0; 3]);

    let big = [width + 2.0 * MARGIN, height + 2.0 * MARGIN];
    let mut larger = self::harness(big[0] as u32, big[1] as u32);
    let (big_background, big_regions) = scene_at(MARGIN, MARGIN, big, &grainless);
    let inside = render_backdrop(&mut larger, &big_background, &big_regions, &[], [1.0; 3]);
    let inside = crop(
        &inside,
        [MARGIN as u32, MARGIN as u32, width as u32, height as u32],
    );
    compare_renders(
        "edge_cases/backdrop_at_edge",
        &inside,
        &at_edge.pixels,
        width as u32,
        height as u32,
        Fuzz::EXACT,
    )
    .expect("a region at the frame's edge blurs as if the frame went on");

    // Outside the regions the frame is the scene as drawn.
    let in_region = |x: u32, y: u32| {
        REGIONS.iter().any(|&[rx, ry, rw, rh]| {
            (rx..rx + rw).contains(&(x as f32 + 0.5)) && (ry..ry + rh).contains(&(y as f32 + 0.5))
        })
    };
    let drawn = Scene::new(
        [1.0; 3],
        vec![
            RoundedRect::uniform([0.0, 0.0, width, height], 0.0).layer(0.0, blue),
            RoundedRect::uniform(SQUARE, 0.0).layer(0.0, yellow),
        ],
    );
    at_edge.assert_stores(0, "outside the regions", |x, y| {
        (!in_region(x, y)).then(|| drawn.at(x, y)).flatten()
    });

    // Inside, the yellow square's edge at x = 56 is spread across the
    // lower-left region: ten pixels either side of it differ by a fraction
    // of the sharp step.
    let red = |x: u32| f32::from(at_edge.at(x, 181)[0]);
    let step = f32::from(srgb_byte(yellow.r)) - f32::from(srgb_byte(blue.r));
    assert!(
        (red(61) - red(51)).abs() < step / 2.0,
        "the frost blurs the square's edge: red {} then {} across it, where the sharp step is {step}",
        red(51),
        red(61)
    );
}

/// A backdrop region with no blur composites the scene behind it unchanged,
/// at a full-resolution capture: the frame is the one the scene and its
/// overlay make with no region at all.
#[test]
#[ignore = "requires GPU backend"]
fn a_backdrop_without_blur_composites_the_scene_unchanged() {
    let mut harness = harness(300, 200);
    let background = [
        QuadInstance::new()
            .size(150.0, 200.0)
            .color(Color::rgb(204, 51, 51)),
        QuadInstance::new()
            .at(150.0, 0.0)
            .size(150.0, 200.0)
            .color(Color::rgb(51, 51, 204)),
    ];
    let overlay = RoundedRect::uniform([75.0, 50.0, 150.0, 100.0], 12.0)
        .instance(Color::WHITE.with_alpha(0.3));
    let config = BackdropConfig {
        blur_radius: 0.0,
        capture_scale: 1.0,
        ..BackdropConfig::default()
    };
    let region = BackdropRegion::new(75.0, 50.0, 150.0, 100.0, config).with_corner_radius(12.0);

    let with_region = render_backdrop(&mut harness, &background, &[region], &[overlay], [1.0; 3]);
    with_region.capture("edge_cases/zero_blur_radius");
    let mut plain = background.to_vec();
    plain.push(overlay);
    let without = render(&mut harness, &plain, [1.0; 3]);
    let (width, height) = harness.dimensions();
    compare_renders(
        "edge_cases/zero_blur_radius",
        &without.pixels,
        &with_region.pixels,
        width,
        height,
        Fuzz::EXACT,
    )
    .expect("a zero-blur region leaves the scene behind it as it was");
}

/// A degree of hue `h`, saturation `s` and lightness `l` as sRGB components.
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;

    let (r, g, b) = match (h / 60.0) as u32 % 6 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    (r + m, g + m, b + m)
}

/// A hundred 30% quads, up to nine deep, accumulate in draw order: every
/// pixel clear of a rounded corner stores the quads over it laid on white in
/// turn.
#[test]
#[ignore = "requires GPU backend"]
fn many_translucent_quads_accumulate_in_draw_order() {
    let mut harness = harness(300, 300);
    let quads: Vec<(RoundedRect, Color)> = (0..100)
        .map(|i| {
            let x = (i % 10) as f32 * 20.0 + 20.0;
            let y = (i / 10) as f32 * 20.0 + 20.0;
            let (r, g, b) = hsl_to_rgb(i as f32 / 100.0 * 360.0, 0.7, 0.5);
            (
                RoundedRect::uniform([x, y, 60.0, 60.0], 8.0),
                Color::srgba(r, g, b, 0.3),
            )
        })
        .collect();

    let instances: Vec<QuadInstance> = quads
        .iter()
        .map(|(shape, color)| shape.instance(*color))
        .collect();
    let frame = render(&mut harness, &instances, [1.0; 3]);
    frame.capture("edge_cases/many_overlapping");
    let scene = Scene::new(
        [1.0; 3],
        quads
            .iter()
            .map(|(shape, color)| shape.layer(0.0, *color))
            .collect(),
    );
    // Each blend rounds what it stores to half a level, and every later 30%
    // quad passes 70% of that on: at most ½ (1 + 0.7 + 0.7² + …) < 1.7.
    frame.assert_stores(2, "a hundred overlapping quads", |x, y| scene.at(x, y));
}

/// Quads smaller than a pixel draw, each covering its area: a pixel-aligned
/// 1×1 quad its pixel, a 0.5×0.5 quad a quarter of one, a 0.3 px line 0.3 of
/// each pixel along its 100 px. (Half a pixel would store half coverage,
/// which sRGB encodes 0.02 of a level from a rounding.)
///
/// The estimator reads a pixel through 3×3 cells, each taking the edge as
/// straight at its centre's distance. That is exact along a straight edge and
/// errs only in the cell holding a corner, by at most [`CORNER_OVER`] over and
/// [`CORNER_UNDER`] under per corner; the 0.5 px quad's lower-right corner
/// sits on a cell's centre, so it reads a quarter plus 1/36.
#[test]
#[ignore = "requires GPU backend"]
fn sub_pixel_quads_cover_their_area() {
    let mut harness = harness(200, 200);
    let subjects = [
        ([50.0, 50.0, 1.0, 1.0], [49, 49, 3, 3]),
        ([100.0, 50.0, 0.5, 0.5], [99, 49, 3, 3]),
        ([50.0, 100.0, 100.0, 0.3], [48, 99, 104, 3]),
    ];
    let quad = |[x, y, width, height]: [f32; 4], color: Color| {
        QuadInstance::new()
            .at(x, y)
            .size(width, height)
            .color(color)
    };
    let reference = RoundedRect::uniform([70.0, 130.0, 60.0, 40.0], 0.0);
    let grey = Color::rgb(128, 128, 128);

    let mut quads: Vec<QuadInstance> = subjects
        .iter()
        .map(|&(rect, _)| quad(rect, Color::BLACK))
        .collect();
    quads.push(reference.instance(grey));
    let frame = render(&mut harness, &quads, [1.0; 3]);
    frame.capture("edge_cases/subpixel_quads");
    let near_subject = |x: u32, y: u32| {
        subjects
            .iter()
            .any(|&(_, [sx, sy, sw, sh])| (sx..sx + sw).contains(&x) && (sy..sy + sh).contains(&y))
    };
    let scene = Scene::new([1.0; 3], vec![reference.layer(0.0, grey)]);
    frame.assert_stores(0, "away from the sub-pixel quads", |x, y| {
        (!near_subject(x, y)).then(|| scene.at(x, y)).flatten()
    });

    let instances: Vec<QuadInstance> = subjects
        .iter()
        .map(|&(rect, _)| quad(rect, Color::WHITE))
        .collect();
    let coverage = coverage::of_quads(&mut harness, &instances);
    for ([_, _, width, height], [sx, sy, sw, sh]) in subjects {
        let area = width * height;
        let pixels = (sy..sy + sh).flat_map(|y| (sx..sx + sw).map(move |x| (x, y)));
        let (covered, slack) = coverage.sum(pixels);
        let (least, most) = (
            area - 4.0 * CORNER_UNDER - slack,
            area + 4.0 * CORNER_OVER + slack,
        );
        assert!(
            (least..=most).contains(&covered),
            "a {width}×{height} quad covers {covered} px², not between {least} and {most} \
             (its area {area}, readback slack {slack})"
        );
    }
}

/// Alpha at its extremes blends by its value: 1.0 is the colour, 0.99 lets a
/// percent of white through, 0.5 half, 0.01 a percent of the colour, and a
/// quad at alpha 0 draws nothing over the quads beneath it.
#[test]
#[ignore = "requires GPU backend"]
fn alpha_extremes_blend_by_their_value() {
    let mut harness = harness(300, 200);
    let columns = [
        (20.0, Color::rgb(204, 51, 51), 1.0),
        (90.0, Color::rgb(51, 204, 51), 0.99),
        (160.0, Color::rgb(51, 51, 204), 0.5),
        (230.0, Color::rgb(204, 204, 51), 0.01),
    ]
    .map(|(x, color, alpha)| {
        (
            RoundedRect::uniform([x, 50.0, 60.0, 100.0], 0.0),
            color.with_alpha(alpha),
        )
    });
    let invisible = QuadInstance::new()
        .at(100.0, 75.0)
        .size(100.0, 50.0)
        .color(Color::BLACK.with_alpha(0.0));

    let without: Vec<QuadInstance> = columns
        .iter()
        .map(|(shape, color)| shape.instance(*color))
        .collect();
    let mut with = without.clone();
    with.push(invisible);
    let frame = render(&mut harness, &with, [1.0; 3]);
    frame.capture("edge_cases/transparency_extremes");
    let scene = Scene::new(
        [1.0; 3],
        columns
            .iter()
            .map(|(shape, color)| shape.layer(0.0, *color))
            .collect(),
    );
    frame.assert_stores(1, "alpha extremes", |x, y| scene.at(x, y));

    // A level of tolerance would let the 1% column pass undrawn. Its blue
    // lies 0.4 of a level past the rounding between 254 and white, so it is
    // 254 exactly; its red and green sit on that rounding.
    let faint = over([1.0; 3], linear_rgb(columns[3].1), 0.01);
    assert_eq!(srgb_byte(faint[2]), 254);
    for (x, y) in frame.coordinates() {
        if (230..290).contains(&x) && (50..150).contains(&y) {
            assert_eq!(frame.at(x, y)[2], 254, "the 1% column draws at ({x}, {y})");
        }
    }

    let alone = render(&mut harness, &without, [1.0; 3]);
    let (width, height) = harness.dimensions();
    compare_renders(
        "edge_cases/transparency_extremes",
        &alone.pixels,
        &frame.pixels,
        width,
        height,
        Fuzz::EXACT,
    )
    .expect("a quad at alpha 0 leaves the frame as it was");
}
