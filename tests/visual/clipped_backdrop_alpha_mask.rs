//! Backdrop blur inside an alpha-mask group (`overflow: hidden` with rounded
//! corners). The glass renders into the mask's offscreen layer, its frost
//! sampled from `scene_tex` (the layer itself holds nothing behind it), and
//! the masked blit cuts the layer to the mask's shape.

use crate::clipped_backdrop::{
    PANEL, Rounded, assert_same_where, checkerboard, glass, group, render,
};
use crate::common::area::CLEAR_OF_EDGE;
use crate::common::frame::Frame;
use lumina::api::Shape;
use lumina::layout::{AlphaMaskRegion, ClippedQuadGroup};
use lumina::testing::CompositorTestHarness;

/// The mask cuts the panel's top-left away and reaches past its bottom-right
/// corner, so it both clips glass and holds bare checkerboard.
const MASK: Rounded = Rounded {
    x: 130.0,
    y: 80.0,
    width: 240.0,
    height: 200.0,
    radius: 30.0,
};

/// A glass panel in an alpha-mask group after the checkerboard's: outside
/// the mask the panel is gone and the checkerboard bare, inside it the
/// frost is the unmasked panel's.
pub(crate) fn check_alpha_mask(harness: &mut CompositorTestHarness, bare: &Frame) {
    let masked = render(
        harness,
        &[
            group(checkerboard()),
            ClippedQuadGroup {
                alpha_mask: Some(AlphaMaskRegion {
                    shape: Shape::RoundedRect,
                    bounds: MASK.bounds(),
                    corner_radii: [MASK.radius; 4],
                    feather: 0.0,
                }),
                ..group(vec![glass(PANEL)])
            },
        ],
    );
    masked.capture("clipped_backdrop_alpha_mask/rounded");

    assert_same_where(
        &masked,
        bare,
        |x, y| MASK.distance(x, y) > CLEAR_OF_EDGE,
        "outside the mask",
    );
    let inside_mask = |x, y| MASK.distance(x, y) < -CLEAR_OF_EDGE;
    assert_same_where(
        &masked,
        bare,
        |x, y| inside_mask(x, y) && PANEL.distance(x, y) > CLEAR_OF_EDGE,
        "inside the mask, beside the panel",
    );
    assert_same_where(
        &masked,
        &render(harness, &[group(checkerboard()), group(vec![glass(PANEL)])]),
        |x, y| inside_mask(x, y) && PANEL.distance(x, y) < -CLEAR_OF_EDGE,
        "inside the mask, against the unmasked panel",
    );
}
