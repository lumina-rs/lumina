//! Device-pixel snapping for crisp box geometry.
//!
//! A 1px border, divider, or fill edge only renders as a crisp, fully-opaque
//! line when it lands on a whole device pixel. At a fractional device position
//! the edge splits across two pixels at partial coverage and washes out — a
//! full visible pixel of artifact at 1× density, which cheap 1×-panel devices
//! (a first-class Lumina target) actually ship on. Snapping the geometry to the
//! device grid is what makes the edge land on a pixel.
//!
//! This is the pure math; the traversal in `view_tree_scene` decides *when* to
//! apply it (only to static, axis-aligned subtrees, so in-flight animation is
//! never quantised into judder).

/// Snaps a logical-pixel rectangle to the device-pixel grid.
///
/// Each **edge** coordinate is rounded independently in device space
/// (`round(coord × scale)`), and the result is returned in logical space. Two
/// rectangles that share a logical edge therefore snap to the *same* device
/// edge — so adjacent and nested boxes stay seam-free, the property a
/// snap-position-plus-size scheme cannot guarantee.
///
/// A box with positive extent never collapses: if both edges round together
/// (a sub-device-pixel hairline) the width/height floors at one device pixel,
/// giving the "minimum crisp 1px line" browsers also enforce. A zero-extent
/// input stays zero, and non-finite or non-positive-scale inputs pass through
/// untouched.
///
/// `scale` is the logical→device factor (the display scale / DPR).
pub fn snap_rect_to_device(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    scale: f32,
) -> (f32, f32, f32, f32) {
    if !scale.is_finite()
        || scale <= 0.0
        || !x.is_finite()
        || !y.is_finite()
        || !width.is_finite()
        || !height.is_finite()
    {
        return (x, y, width, height);
    }

    let left = (x * scale).round();
    let top = (y * scale).round();
    let right = ((x + width) * scale).round();
    let bottom = ((y + height) * scale).round();

    // Floor positive extents at one device pixel so a hairline stays crisp
    // rather than vanishing; leave a genuinely empty rect empty.
    let dev_w = if width > 0.0 {
        (right - left).max(1.0)
    } else {
        right - left
    };
    let dev_h = if height > 0.0 {
        (bottom - top).max(1.0)
    } else {
        bottom - top
    };

    (left / scale, top / scale, dev_w / scale, dev_h / scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// After snapping, every edge sits on a whole device pixel.
    #[test]
    fn edges_land_on_device_grid() {
        for &scale in &[1.0_f32, 1.5, 2.0, 3.0] {
            let (x, y, w, h) = snap_rect_to_device(20.37, 10.81, 100.4, 40.2, scale);
            for edge in [x, y, x + w, y + h] {
                let dev = edge * scale;
                assert!(
                    (dev - dev.round()).abs() < 1e-3,
                    "edge {edge} at scale {scale} is off-grid ({dev})"
                );
            }
        }
    }

    /// Two rects sharing a logical edge snap to the same device edge — no seam.
    #[test]
    fn shared_edge_stays_shared() {
        // A: [50, 100), B: [100, 130) on the x axis; shared edge at x = 100.
        let scale = 1.5;
        let (ax, _, aw, _) = snap_rect_to_device(50.0, 0.0, 50.7, 10.0, scale);
        let (bx, _, _, _) = snap_rect_to_device(100.7, 0.0, 30.0, 10.0, scale);
        // A's right edge and B's left edge must coincide exactly.
        assert!(
            ((ax + aw) - bx).abs() < 1e-4,
            "seam: A right {} != B left {bx}",
            ax + aw
        );
    }

    /// Integer-scale geometry already on the grid is unchanged.
    #[test]
    fn already_aligned_is_noop() {
        let (x, y, w, h) = snap_rect_to_device(20.0, 30.0, 100.0, 40.0, 2.0);
        assert_eq!((x, y, w, h), (20.0, 30.0, 100.0, 40.0));
    }

    /// A sub-device-pixel-wide box floors at one device pixel, not zero.
    #[test]
    fn hairline_floors_to_one_device_pixel() {
        let (_, _, w, h) = snap_rect_to_device(10.2, 10.2, 0.3, 0.3, 1.0);
        assert_eq!(w, 1.0);
        assert_eq!(h, 1.0);
    }

    /// A genuinely empty rect stays empty (no phantom 1px line).
    #[test]
    fn zero_extent_stays_zero() {
        let (_, _, w, h) = snap_rect_to_device(10.0, 10.0, 0.0, 0.0, 2.0);
        assert_eq!(w, 0.0);
        assert_eq!(h, 0.0);
    }

    /// Non-finite and non-positive scale pass through untouched.
    #[test]
    fn degenerate_inputs_pass_through() {
        let same = (5.5_f32, 6.5, 7.5, 8.5);
        assert_eq!(
            snap_rect_to_device(same.0, same.1, same.2, same.3, 0.0),
            same
        );
        let (nx, ny, nw, nh) = snap_rect_to_device(f32::NAN, same.1, same.2, same.3, 2.0);
        assert!(nx.is_nan());
        assert_eq!((ny, nw, nh), (same.1, same.2, same.3));
    }
}
