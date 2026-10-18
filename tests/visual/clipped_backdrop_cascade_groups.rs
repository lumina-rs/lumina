//! Backdrop blur across consecutive groups. A group holding glass breaks the
//! batching of its neighbours and composites on its own, against the scene
//! as the groups before it left it.

use crate::clipped_backdrop::{
    H, Rounded, W, assert_same_where, bare, checkerboard, glass, group, harness, render,
};
use crate::common::area::CLEAR_OF_EDGE;
use lumina::testing::{Fuzz, compare_renders};

const LEFT: Rounded = Rounded {
    x: 20.0,
    y: 40.0,
    width: 160.0,
    height: 220.0,
    radius: 24.0,
};

/// The right panel is the left one moved 200 px, which is not a whole
/// number of checkerboard periods: the two frost different patches, so a
/// composite that read the other group's blur would show it.
const RIGHT: Rounded = Rounded { x: 220.0, ..LEFT };

/// Two glass panels in consecutive groups after the checkerboard's, far
/// enough apart that neither frost reaches the other, draw the same bytes as
/// both panels in one group, where one sub-pass frosts them side by side;
/// around them the checkerboard is bare.
#[test]
#[ignore = "requires GPU backend"]
fn consecutive_glass_groups_each_frost_the_scene_before_them() {
    let mut harness = harness();
    let cascade = render(
        &mut harness,
        &[
            group(checkerboard()),
            group(vec![glass(LEFT)]),
            group(vec![glass(RIGHT)]),
        ],
    );
    cascade.capture("clipped_backdrop_cascade_groups/two_groups");
    let mut quads = checkerboard();
    quads.extend([glass(LEFT), glass(RIGHT)]);
    let one_group = render(&mut harness, &[group(quads)]);

    compare_renders(
        "clipped_backdrop_cascade_groups/two_groups",
        &one_group.pixels,
        &cascade.pixels,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("each glass group frosts its own patch, as one group frosts both");
    assert_same_where(
        &cascade,
        &bare(&mut harness),
        |x, y| LEFT.distance(x, y) > CLEAR_OF_EDGE && RIGHT.distance(x, y) > CLEAR_OF_EDGE,
        "outside both panels",
    );
}
