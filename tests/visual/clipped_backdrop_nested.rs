//! Multi-stratum backdrop blur within one group: every glass quad starts a
//! stratum, and its frost samples everything the group drew below it,
//! including content between two glass panels.

use crate::clipped_backdrop::{H, Rounded, W, checkerboard, glass, group, harness, render};
use lumina::api::{Color, Quad};
use lumina::math::sdf::sd_rounded_box;
use lumina::testing::{Fuzz, compare_renders};

const LOWER: Rounded = Rounded {
    x: 30.0,
    y: 20.0,
    width: 340.0,
    height: 260.0,
    radius: 24.0,
};

/// The red quad between the panels, at z 1.5: `[x, y, w, h]`.
const RED: [f32; 4] = [50.0, 40.0, 150.0, 110.0];

/// The upper panel before its rotation, which turns it about its centre.
const UPPER: Rounded = Rounded {
    x: 60.0,
    y: 30.0,
    width: 240.0,
    height: 200.0,
    radius: 24.0,
};
const UPPER_DEGREES: f32 = 25.0;

/// The scene below the upper panel, in z order (the stratum accumulator
/// takes its input z-sorted): the checkerboard, a gradient circle under
/// both panels, the lower panel, and the red quad above it.
fn below_upper() -> Vec<Quad> {
    let mut quads = checkerboard();
    quads.push(
        Quad::new()
            .at(300.0, 120.0)
            .z(0.5)
            .size(100.0, 100.0)
            .gradient(Color::rgb(0, 0, 255), Color::rgb(255, 0, 0))
            .corner_radius(50.0),
    );
    quads.push(glass(LOWER));
    let [x, y, w, h] = RED;
    quads.push(
        Quad::new()
            .at(x, y)
            .z(1.5)
            .size(w, h)
            .color(Color::rgb(255, 0, 0)),
    );
    quads
}

fn upper() -> Quad {
    glass(UPPER).z(2.0).rotate_degrees(UPPER_DEGREES)
}

/// Signed distance from pixel `(x, y)`'s centre to the rotated upper panel:
/// the point turned back by the panel's angle about its centre, measured in
/// the panel's own frame.
fn upper_distance(x: u32, y: u32) -> f32 {
    let (cx, cy) = (UPPER.x + UPPER.width / 2.0, UPPER.y + UPPER.height / 2.0);
    let (sin, cos) = UPPER_DEGREES.to_radians().sin_cos();
    let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
    sd_rounded_box(
        [dx * cos + dy * sin, -dx * sin + dy * cos],
        [UPPER.width / 2.0, UPPER.height / 2.0],
        [UPPER.radius; 4],
    )
}

/// Two Clear glass panels in one group with a red quad between them in z:
/// the upper, rotated panel frosts the red into its glass, exactly as it
/// does when it sits in a group of its own after the rest of the scene,
/// and the red stands bare where the upper panel does not cover it.
#[test]
#[ignore = "requires GPU backend"]
fn a_second_stratum_frosts_what_lies_between_the_panels() {
    let mut harness = harness();
    let mut quads = below_upper();
    quads.push(upper());
    let strata = render(&mut harness, &[group(quads)]);
    strata.capture("clipped_backdrop_nested/two_panels");
    let groups = render(&mut harness, &[group(below_upper()), group(vec![upper()])]);

    compare_renders(
        "clipped_backdrop_nested/two_panels",
        &groups.pixels,
        &strata.pixels,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("the upper stratum frosts the scene as a later group would");

    let [rx, ry, rw, rh] = RED;
    let red_pixels = || {
        strata.coordinates().filter(move |&(x, y)| {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            px > rx + 1.0 && px < rx + rw - 1.0 && py > ry + 1.0 && py < ry + rh - 1.0
        })
    };
    let bare_red: Vec<_> = red_pixels()
        .filter(|&(x, y)| upper_distance(x, y) > 1.0)
        .collect();
    assert!(
        bare_red.len() > 100,
        "the scene leaves too little of the red quad uncovered: {} pixels",
        bare_red.len()
    );
    for &(x, y) in &bare_red {
        assert_eq!(
            strata.at(x, y),
            [255, 0, 0, 255],
            "the red quad beside the upper panel at ({x}, {y})"
        );
    }

    // Deep under the upper panel, and far enough inside the red quad that the
    // frost sees red all round, the red shows through the glass: still red,
    // with green and blue lifted by the glass (it reads 255, 66, 66). Red
    // drawn over the glass instead stays pure.
    let frosted: Vec<_> = red_pixels()
        .filter(|&(x, y)| upper_distance(x, y) < -20.0)
        .filter(|&(x, y)| {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            px > rx + 55.0 && px < rx + rw - 55.0 && py > ry + 45.0 && py < ry + rh - 45.0
        })
        .collect();
    assert!(
        frosted.len() > 100,
        "too little of the red lies deep under the upper panel: {} pixels",
        frosted.len()
    );
    for &(x, y) in &frosted {
        let [r, g, b, _] = strata.at(x, y);
        assert!(
            r > 200 && (30..100).contains(&g) && (30..100).contains(&b),
            "the upper panel at ({x}, {y}) frosts the red beneath it, but reads {:?}",
            [r, g, b]
        );
    }
}
