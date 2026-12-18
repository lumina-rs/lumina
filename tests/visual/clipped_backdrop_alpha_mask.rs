//! Backdrop blur inside an alpha-mask group (`overflow: hidden` with rounded
//! corners). The glass renders into the mask's offscreen layer, its frost
//! sampled from `scene_tex`, and the masked blit cuts the layer to the mask's
//! shape. When earlier strata or coalesced groups in the same mask draw behind
//! the glass (for instance a modal scrim inside a rounded preview artboard),
//! they flush to `scene_tex` first so the glass blurs them rather than sampling
//! past them.

use crate::clipped_backdrop::{
    PANEL, Rounded, assert_close_where, assert_same_where, checkerboard, glass, group, render,
};
use crate::common::area::CLEAR_OF_EDGE;
use crate::common::frame::Frame;
use lumina::api::{Color, Quad, Shape, Style};
use lumina::layout::{AlphaMaskRegion, ClippedQuadGroup, FilterRegion};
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

fn scrim_over_mask() -> Quad {
    Quad::new()
        .at(MASK.x, MASK.y)
        .size(MASK.width, MASK.height)
        .z(0.5)
        .with_style(Style::new().background(Color::BLACK.with_alpha(0.5)))
}

/// A glass panel in an alpha-mask group after the checkerboard's: outside
/// the mask the panel is gone and the checkerboard bare, inside it the
/// frost is the unmasked panel's.
pub(crate) fn check_alpha_mask(harness: &mut CompositorTestHarness, bare: &Frame) {
    let mask_region = AlphaMaskRegion {
        shape: Shape::RoundedRect,
        bounds: MASK.bounds(),
        corner_radii: [MASK.radius; 4],
        feather: 0.0,
    };
    let masked = render(
        harness,
        &[
            group(checkerboard()),
            ClippedQuadGroup {
                alpha_mask: Some(mask_region.clone()),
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

    // Scrim + glass panel sharing an alpha mask (both single-group strata and
    // two coalesced groups): the scrim must flush into the target surface
    // before the glass backdrop sub-pass samples, matching both the unmasked
    // reference and the pre-settle FilterRegion::fade frame with no snap.
    let unmasked_scrim_glass = render(
        harness,
        &[
            group(checkerboard()),
            group(vec![scrim_over_mask(), glass(PANEL)]),
        ],
    );
    let same_group_scrim_glass = render(
        harness,
        &[
            group(checkerboard()),
            ClippedQuadGroup {
                alpha_mask: Some(mask_region.clone()),
                ..group(vec![scrim_over_mask(), glass(PANEL)])
            },
        ],
    );
    let coalesced_scrim_glass = render(
        harness,
        &[
            group(checkerboard()),
            ClippedQuadGroup {
                alpha_mask: Some(mask_region.clone()),
                ..group(vec![scrim_over_mask()])
            },
            ClippedQuadGroup {
                alpha_mask: Some(mask_region.clone()),
                ..group(vec![glass(PANEL)])
            },
        ],
    );
    let fading_scrim_glass = render(
        harness,
        &[
            group(checkerboard()),
            ClippedQuadGroup {
                alpha_mask: Some(mask_region.clone()),
                filter: Some(FilterRegion::fade(MASK.bounds(), 0.998)),
                ..group(vec![scrim_over_mask()])
            },
            ClippedQuadGroup {
                alpha_mask: Some(mask_region),
                filter: Some(FilterRegion::fade(PANEL.bounds(), 0.998)),
                ..group(vec![glass(PANEL)])
            },
        ],
    );
    // Stay inside both the mask and the glass panel, well clear of the mask's
    // border where the unmasked scrim's blur kernel reaches beyond `MASK`.
    let deep_in_panel = |x: u32, y: u32| {
        let (x, y) = (x as f32, y as f32);
        x > PANEL.x.max(MASK.x) + 28.0
            && x < (PANEL.x + PANEL.width - 12.0).min(MASK.x + MASK.width - 28.0)
            && y > PANEL.y.max(MASK.y) + 28.0
            && y < (PANEL.y + PANEL.height - 12.0).min(MASK.y + MASK.height - 28.0)
    };
    // Allow 2 levels of 8-bit intermediate RTT quantization between direct
    // scene blending and the alpha-mask/filter-layer RTT round-trip (missing
    // the scrim shifts pixels by ~30–60 levels).
    assert_close_where(
        &same_group_scrim_glass,
        &unmasked_scrim_glass,
        deep_in_panel,
        2,
        "same-group scrim + glass inside rounded alpha mask",
    );
    assert_same_where(
        &coalesced_scrim_glass,
        &same_group_scrim_glass,
        deep_in_panel,
        "coalesced scrim + glass matches same-group scrim + glass",
    );
    assert_close_where(
        &coalesced_scrim_glass,
        &fading_scrim_glass,
        deep_in_panel,
        2,
        "settled alpha-mask scrim + glass matches fading entry frame without snap",
    );

    // TextureMask path (feathered mask): verify lazy mask write + mid-set flush.
    let feathered_mask = AlphaMaskRegion {
        shape: Shape::RoundedRect,
        bounds: MASK.bounds(),
        corner_radii: [MASK.radius; 4],
        feather: 2.0,
    };
    let feathered_scrim_glass = render(
        harness,
        &[
            group(checkerboard()),
            ClippedQuadGroup {
                alpha_mask: Some(feathered_mask.clone()),
                ..group(vec![scrim_over_mask()])
            },
            ClippedQuadGroup {
                alpha_mask: Some(feathered_mask),
                ..group(vec![glass(PANEL)])
            },
        ],
    );
    assert_close_where(
        &feathered_scrim_glass,
        &unmasked_scrim_glass,
        deep_in_panel,
        2,
        "feathered TextureMask scrim + glass flushes scrim before backdrop blur",
    );
}
