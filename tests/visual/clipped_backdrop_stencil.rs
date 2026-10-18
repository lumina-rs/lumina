//! Backdrop blur inside a stencil-clipped group: the composite is
//! stencil-tested, so the frost stays inside the clip shape.

use crate::clipped_backdrop::{
    H, PANEL, W, assert_close_where, assert_same_where, bare, checkerboard, glass, group, harness,
    render,
};
use crate::common::area::CLEAR_OF_EDGE;
use lumina::api::Shape;
use lumina::layout::{ClipRegion, ClippedQuadGroup};
use lumina::math::sdf::sd_ellipse;

/// The clip ellipse's bounds `[x, y, w, h]`: it cuts through the panel's
/// corners and leaves a black margin round the frame.
const ELLIPSE: [f32; 4] = [20.0, 10.0, W as f32 - 40.0, H as f32 - 20.0];

/// How far inside the ellipse, in px, the frost no longer sees past it.
/// Outside the clip the scene is black, so nearer the ellipse the frost
/// blends black in, as the content behind it holds (by up to 34 levels at
/// the edge, 2 at 40 px in). Past this reach only the blur's tail remains,
/// under a level, which rounds either way.
const BLUR_REACH: f32 = 50.0;

/// Signed distance from pixel `(x, y)`'s centre to the clip ellipse.
fn ellipse_distance(x: u32, y: u32) -> f32 {
    let [ex, ey, ew, eh] = ELLIPSE;
    sd_ellipse(
        [
            x as f32 + 0.5 - (ex + ew / 2.0),
            y as f32 + 0.5 - (ey + eh / 2.0),
        ],
        [ew / 2.0, eh / 2.0],
    )
}

/// A glass panel and its checkerboard, both inside an ellipse stencil clip:
/// outside the ellipse nothing draws at all, inside it the checkerboard is
/// untouched around the panel, and deep inside both the frost is the
/// unclipped panel's.
#[test]
#[ignore = "requires GPU backend"]
fn a_stencil_clip_cuts_the_frost_to_its_shape() {
    let mut harness = harness();
    let mut quads = checkerboard();
    quads.push(glass(PANEL));
    let clipped = render(
        &mut harness,
        &[ClippedQuadGroup {
            clip_shapes: vec![ClipRegion {
                shape: Shape::Ellipse,
                bounds: ELLIPSE,
                corner_radii: [0.0; 4],
                depth: 1,
            }],
            quads: quads.clone(),
            ..Default::default()
        }],
    );
    clipped.capture("clipped_backdrop_stencil/ellipse");

    let outside: Vec<(u32, u32)> = clipped
        .coordinates()
        .filter(|&(x, y)| ellipse_distance(x, y) > CLEAR_OF_EDGE)
        .filter(|&(x, y)| clipped.at(x, y) != [0, 0, 0, 255])
        .collect();
    assert!(
        outside.is_empty(),
        "{} pixels outside the clip ellipse are drawn, first {:?} reading {:?}",
        outside.len(),
        outside[0],
        clipped.at(outside[0].0, outside[0].1)
    );

    let inside_clip = |x: u32, y: u32| ellipse_distance(x, y) < -CLEAR_OF_EDGE;
    assert_same_where(
        &clipped,
        &bare(&mut harness),
        |x, y| inside_clip(x, y) && PANEL.distance(x, y) > CLEAR_OF_EDGE,
        "inside the clip, around the panel",
    );
    assert_close_where(
        &clipped,
        &render(&mut harness, &[group(quads)]),
        |x, y| ellipse_distance(x, y) < -BLUR_REACH && PANEL.distance(x, y) < -CLEAR_OF_EDGE,
        1,
        "the panel beyond the blur's reach of the clip, against the unclipped panel",
    );
}
