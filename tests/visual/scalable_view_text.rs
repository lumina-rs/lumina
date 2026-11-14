//! View-pipeline scalable (SDF) text on the clipped path, the one every
//! ViewTree render takes: `PositionedText` → `QueuedText` → the SDF lane of
//! `render_clipped_quads`.
//!
//! The SDF lane is checked against the raster glyphs of the same label, drawn
//! in the same run, which an MTSDF reconstruction tracks closely but never
//! byte for byte, and a scroll container's texture against the main phase.
//! The scenes go to review (`lumina::testing::capture`).

#![cfg(feature = "text-sdf")]

use crate::common::coverage::Coverage;
use crate::common::frame::{Frame, over};
use crate::common::scalable::{field_step, filter_step};
use lumina::TextOverflow;
use lumina::api::{Color, Quad, View};
use lumina::layout::{ClippedQuadGroup, PositionedText, ScrollContainerInfo};
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};

const W: u32 = 400;
const H: u32 = 150;
const TEXT: &str = "Sharp at any size";
/// The label's size, in px.
const SIZE: f32 = 28.0;

/// A label at (24, 40), 28 px on a 34 px line, as `PositionedText`.
fn label(colour: Color, scroll_key: Option<String>, scalable: bool) -> PositionedText {
    PositionedText {
        view_id: View::new().id(),
        text: TEXT.to_string(),
        x: 24.0,
        y: 40.0,
        z_index: 1.0,
        width: 352.0,
        height: 60.0,
        font_size: SIZE,
        line_height: 34.0,
        color: colour.into(),
        paper: None,
        overflow: TextOverflow::Clip,
        clip_bounds: None,
        shadow: None,
        outline: None,
        vibrant: None,
        font_family: None,
        letter_spacing: 0.0,
        font_weight: None,
        font_style: None,
        font_features: None,
        render_layer: Default::default(),
        text_scale: 1.0,
        scroll_container_key: scroll_key,
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable,
    }
}

/// A dark card under the whole frame.
fn background_group() -> ClippedQuadGroup {
    ClippedQuadGroup {
        quads: vec![
            Quad::new()
                .at(0.0, 0.0)
                .z(0.0)
                .size(W as f32, H as f32)
                .color(Color::rgb(18, 18, 31)),
        ],
        ..Default::default()
    }
}

fn harness() -> CompositorTestHarness {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    crate::common::frame::blend_text_coverage_as_it_is(harness.compositor_mut());
    harness
}

/// Renders `groups` with `text` on the clipped path over `clear`.
fn clipped(
    harness: &mut CompositorTestHarness,
    groups: &[ClippedQuadGroup],
    text: Vec<PositionedText>,
    clear: Color,
) -> Frame {
    harness.compositor_mut().queue_positioned_text(text);
    let clear = wgpu::Color {
        r: f64::from(clear.r),
        g: f64::from(clear.g),
        b: f64::from(clear.b),
        a: 1.0,
    };
    Frame::new(
        harness
            .render_clipped_groups(groups, clear)
            .expect("render"),
        W,
        H,
    )
}

/// The label's coverage on the clipped path, raster or scalable.
fn coverage(harness: &mut CompositorTestHarness, scalable: bool) -> Coverage {
    Coverage::new(
        clipped(
            harness,
            &[],
            vec![label(Color::WHITE, None, scalable)],
            Color::BLACK,
        ),
        clipped(
            harness,
            &[],
            vec![label(Color::BLACK, None, scalable)],
            Color::WHITE,
        ),
    )
}

/// `c` averaged over the 5 × 5 pixels around `(x, y)`: the glyphs' shapes,
/// short of how each pipeline draws their edges.
fn shape(c: &Coverage, x: i64, y: i64) -> f32 {
    let mut sum = 0.0;
    for dy in -2..=2 {
        for dx in -2..=2 {
            sum += c.at(x + dx, y + dy);
        }
    }
    sum / 25.0
}

/// Scalable text takes the clipped path's SDF lane: its glyphs are not the
/// raster ones, yet they have the raster glyphs' shapes, where the raster
/// layout puts them, and lie over the card in the label's colour.
#[test]
#[ignore = "requires GPU backend"]
fn scalable_text_draws_through_the_sdf_lane() {
    let mut harness = harness();
    let card = Color::rgb(18, 18, 31);
    let frame = clipped(
        &mut harness,
        &[background_group()],
        vec![label(Color::WHITE, None, true)],
        Color::BLACK,
    );
    frame.capture("scalable_view_text/main_phase");
    let raster = coverage(&mut harness, false);
    let sdf = coverage(&mut harness, true);

    frame.assert_stores(1, "white SDF glyphs over the card", |x, y| {
        let c = sdf.at(i64::from(x), i64::from(y));
        Some(over([card.r, card.g, card.b], [1.0; 3], c))
    });

    let pixels = || (0..i64::from(H)).flat_map(|y| (0..i64::from(W)).map(move |x| (x, y)));
    let redrawn = pixels()
        .filter(|&(x, y)| (sdf.at(x, y) - raster.at(x, y)).abs() > 0.1)
        .count();
    assert!(
        redrawn > 100,
        "the SDF lane draws its own edges, not the raster glyphs: {redrawn} pixels differ"
    );
    let centroid = |c: &Coverage| {
        let (mut mass, mut x_sum, mut y_sum) = (0.0, 0.0, 0.0);
        for (x, y) in pixels() {
            let w = c.at(x, y);
            mass += w;
            x_sum += w * x as f32;
            y_sum += w * y as f32;
        }
        [x_sum / mass, y_sum / mass]
    };
    let [dx, dy] = {
        let (s, r) = (centroid(&sdf), centroid(&raster));
        [s[0] - r[0], s[1] - r[1]]
    };
    // The SDF glyphs are the true outlines at the layout's exact pens, which
    // text_helpers' sdf_placement_tests pins. The raster glyphs are hinted
    // and stand on the baseline floored to a whole pixel, here 0.19 px up,
    // so the two centroids part by (-0.23, 0.53) px; the SDF lane laying out
    // on its own line height, or rounding its pens, parts them by a pixel.
    assert!(
        dx.abs() < 0.5 && dy.abs() < 0.8,
        "the SDF glyphs lie where the raster layout puts them: their centroid is ({dx:.2}, \
         {dy:.2}) px from the raster glyphs'"
    );
    // The raster glyphs moved onto the SDF ones, between pixels by bilinear
    // interpolation.
    let moved = |x: i64, y: i64| {
        let (u, v) = (x as f32 - dx, y as f32 - dy);
        let (x0, y0) = (u.floor() as i64, v.floor() as i64);
        let (fx, fy) = (u - u.floor(), v - v.floor());
        let row = |y| raster.at(x0, y) * (1.0 - fx) + raster.at(x0 + 1, y) * fx;
        row(y0) * (1.0 - fy) + row(y0 + 1) * fy
    };
    let (mut apart, mut ink) = (0.0, 0.0);
    for (x, y) in pixels() {
        let mut around = 0.0;
        for (ddx, ddy) in (-2..=2).flat_map(|ddy| (-2..=2).map(move |ddx| (ddx, ddy))) {
            around += moved(x + ddx, y + ddy) / 25.0;
        }
        apart += (shape(&sdf, x, y) - around).abs();
        ink += around;
    }
    // MTSDF reconstruction rounds corners and weights edges unlike the
    // rasterizer's coverage, about a tenth of the ink once each is averaged
    // over 5 × 5 pixels; glyphs sampled from the wrong part of the atlas
    // share little of it.
    assert!(
        apart / ink < 0.2,
        "the SDF glyphs have the raster glyphs' shapes: averaged over 5 × 5 px they differ by \
         {:.3} of the ink",
        apart / ink
    );
}

/// Scalable text in a scroll container is baked into the container's texture
/// through the SDF lane and blitted intact: the bytes the same label draws in
/// the main phase, clipped to the container, except where the two sample the
/// field apart. In the texture the glyphs sit 16 px nearer its origin, so
/// their sample points differ from the main phase's by float rounding, which
/// a texture unit can turn into a step: each sample within a filter step per
/// axis and half a field step of the exact one, so the two within a field step
/// and four filter steps of each other. That reaches only pixels within a
/// pixel of the label's partly covered ones; elsewhere the card, the
/// background and the glyphs' interiors are drawn exactly.
#[test]
#[ignore = "requires GPU backend"]
fn scalable_text_survives_a_scroll_container_s_texture() {
    const CARD: [u8; 3] = [26, 26, 46];
    let key = "sdf_scroll".to_string();
    let bounds = [16.0, 16.0, 368.0, 118.0];
    let groups = |scroll_container_key: Option<String>| {
        vec![
            background_group(),
            ClippedQuadGroup {
                clip_rect: Some(bounds),
                quads: vec![
                    Quad::new()
                        .at(16.0, 16.0)
                        .z(0.5)
                        .size(368.0, 118.0)
                        .color(Color::rgb(CARD[0], CARD[1], CARD[2])),
                ],
                scroll_container_key,
                ..Default::default()
            },
        ]
    };
    let text = |scroll_key: Option<String>| {
        let mut text = label(Color::WHITE, scroll_key, true);
        text.z_index = 1.5;
        text.clip_bounds = Some(bounds);
        vec![text]
    };

    let mut harness = harness();
    harness
        .compositor_mut()
        .queue_positioned_text(text(Some(key.clone())));
    let scrolled = harness
        .render_clipped_groups_cached(
            &groups(Some(key.clone())),
            wgpu::Color::BLACK,
            1,
            &[ScrollContainerInfo {
                key,
                bounds,
                clip: bounds,
                offset: (0.0, 0.0),
                overscan: [0.0; 4],
                z: 0.0,
            }],
            true,
        )
        .expect("render");
    let scrolled = Frame::new(scrolled, W, H);
    scrolled.capture("scalable_view_text/scroll_rtt");
    let direct = clipped(&mut harness, &groups(None), text(None), Color::BLACK);

    let partly_covered: Vec<bool> = direct
        .coordinates()
        .map(|(x, y)| {
            let stored = &direct.at(x, y)[..3];
            stored != CARD && stored != [255, 255, 255] && {
                let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
                (bounds[0]..bounds[0] + bounds[2]).contains(&x)
                    && (bounds[1]..bounds[1] + bounds[3]).contains(&y)
            }
        })
        .collect();
    let near_an_edge = |x: u32, y: u32| {
        (-1..=1).any(|dy: i64| {
            (-1..=1).any(|dx: i64| {
                let (x, y) = (i64::from(x) + dx, i64::from(y) + dy);
                (0..i64::from(W)).contains(&x)
                    && (0..i64::from(H)).contains(&y)
                    && partly_covered[(y * i64::from(W) + x) as usize]
            })
        })
    };
    scrolled.assert_stores(
        0,
        "the scroll container draws as the main phase away from the label's edges",
        |x, y| (!near_an_edge(x, y)).then(|| direct.linear(x, y)),
    );
    let apart = field_step(SIZE) + 4.0 * filter_step(SIZE);
    scrolled.assert_stores_within(
        1,
        "the scroll container's label edges sample the field as the main phase's do",
        |x, y| near_an_edge(x, y).then(|| (direct.linear(x, y), apart)),
    );
}

/// Renders `text` on the clipped path at display `scale` into a `width` ×
/// `height` physical frame over black.
fn at_scale(text: Vec<PositionedText>, scale: f32, width: u32, height: u32) -> Frame {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(width, height)).expect("harness");
    crate::common::frame::blend_text_coverage_as_it_is(harness.compositor_mut());
    harness.compositor_mut().set_scale_factor(scale);
    harness.compositor_mut().queue_positioned_text(text);
    Frame::new(
        harness
            .render_clipped_groups(&[], wgpu::Color::BLACK)
            .expect("render"),
        width,
        height,
    )
}

/// At a display scale of 2, scalable text is the picture the same label
/// draws at 1 with its size and place doubled: the field's span on screen
/// grows with the scale, so an edge ramps over one physical pixel, not two.
#[test]
#[ignore = "requires GPU backend"]
fn scalable_text_at_2x_is_the_label_drawn_twice_as_large() {
    let at_2x = at_scale(vec![label(Color::WHITE, None, true)], 2.0, 2 * W, 2 * H);
    at_2x.capture("scalable_view_text/at_2x");
    let mut doubled = label(Color::WHITE, None, true);
    doubled.x *= 2.0;
    doubled.y *= 2.0;
    doubled.width *= 2.0;
    doubled.height *= 2.0;
    doubled.font_size *= 2.0;
    doubled.line_height *= 2.0;
    let doubled = at_scale(vec![doubled], 1.0, 2 * W, 2 * H);
    compare_renders(
        "scalable_view_text/at_2x",
        &doubled.pixels,
        &at_2x.pixels,
        2 * W,
        2 * H,
        Fuzz::EXACT,
    )
    .expect("scalable text at 2x is the label drawn twice as large at 1x");

    // A vertical stem's edge: no more than one pixel on each side of the
    // capital I's bar is part covered.
    let bar = |colour: Color| {
        let mut text = label(colour, None, true);
        text.text = "I".to_string();
        text.font_size = 40.0;
        text.line_height = 48.0;
        text
    };
    let on_black = at_scale(vec![bar(Color::WHITE)], 2.0, 2 * W, 2 * H);
    let mut white_ground =
        pollster::block_on(CompositorTestHarness::new_with_text(2 * W, 2 * H)).expect("harness");
    crate::common::frame::blend_text_coverage_as_it_is(white_ground.compositor_mut());
    white_ground.compositor_mut().set_scale_factor(2.0);
    white_ground
        .compositor_mut()
        .queue_positioned_text(vec![bar(Color::BLACK)]);
    let on_white = Frame::new(
        white_ground
            .render_clipped_groups(&[], wgpu::Color::WHITE)
            .expect("render"),
        2 * W,
        2 * H,
    );
    let bar = Coverage::new(on_black, on_white);
    let rows: Vec<i64> = (0..i64::from(2 * H))
        .filter(|&y| (0..i64::from(2 * W)).any(|x| bar.at(x, y) > 0.99))
        .collect();
    let middle = rows[rows.len() / 2];
    let part_covered = (0..i64::from(2 * W))
        .filter(|&x| (0.03..0.97).contains(&bar.at(x, middle)))
        .count();
    assert!(
        (1..=2).contains(&part_covered),
        "the bar's two edges each ramp over one physical pixel at 2x: {part_covered} pixels of \
         row {middle} are part covered"
    );
}

/// The clipped path hands scalable text its letter spacing: the line's last
/// glyph stands the sixteen gaps between its seventeen characters times the
/// spacing right of where it stands unspaced.
#[test]
#[ignore = "requires GPU backend"]
fn scalable_text_takes_its_letter_spacing() {
    let mut harness = harness();
    let mut spaced = label(Color::WHITE, None, true);
    spaced.letter_spacing = 3.0;
    let tracked = clipped(&mut harness, &[], vec![spaced], Color::BLACK);
    tracked.capture("scalable_view_text/letter_spacing");
    let plain = clipped(
        &mut harness,
        &[],
        vec![label(Color::WHITE, None, true)],
        Color::BLACK,
    );
    let right_edge = |frame: &Frame| {
        (0..W)
            .rev()
            .find(|&x| (0..H).any(|y| frame.at(x, y)[0] > 0))
            .expect("ink")
    };
    let moved = right_edge(&tracked) as f32 - right_edge(&plain) as f32;
    assert!(
        (moved - 48.0).abs() <= 1.0,
        "the line's end moves 16 × 3 px right: it moved {moved} px"
    );
}
