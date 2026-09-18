//! 2D transform decompositions.
//!
//! Helpers that re-express richer 2D transforms in terms a renderer can apply
//! directly. The render substrate ([`NodeTransform`](crate::layout::NodeTransform))
//! offers only an origin-relative uniform scale plus a translation — no scale
//! pivot. [`anchored_scale_offset`] bridges that gap for free.

/// The translation that turns an origin-relative uniform scale into a scale
/// *about an anchor point*.
///
/// The render substrate scales about the origin and then translates; it has no
/// scale pivot. To make a box of `size` appear scaled about `anchor` — each
/// component a `0.0..=1.0` fraction of the box (`[0,0]` = top-left, `[0.5,0.5]`
/// = center, `[1,1]` = bottom-right) — apply an origin scale by `scale` *and*
/// the offset returned here.
///
/// # Derivation
///
/// Scaling a point `x` about `A = anchor ∘ size` by `k`:
///
/// ```text
/// A + (x − A)·k  =  x·k  +  A·(1 − k)
/// ```
///
/// The `x·k` term is the origin scale the substrate already does; the constant
/// `A·(1 − k)` is the compensating offset returned here. Because the result is
/// *uniform scale + constant translate*, it is closed under composition, so
/// nested anchored scales compose correctly (scales multiply, offsets add).
///
/// # Examples
///
/// ```
/// use lumina::math::anchored_scale_offset;
///
/// // No scale → no compensation.
/// assert_eq!(anchored_scale_offset(1.0, [0.5, 0.5], (100.0, 100.0)), (0.0, 0.0));
///
/// // Half-size about the center of a 100×100 box shifts in by a quarter-box.
/// assert_eq!(anchored_scale_offset(0.5, [0.5, 0.5], (100.0, 100.0)), (25.0, 25.0));
///
/// // Anchored at the top-left, the origin is already the pivot → no offset.
/// assert_eq!(anchored_scale_offset(0.5, [0.0, 0.0], (100.0, 100.0)), (0.0, 0.0));
/// ```
pub fn anchored_scale_offset(scale: f32, anchor: [f32; 2], size: (f32, f32)) -> (f32, f32) {
    (
        size.0 * anchor[0] * (1.0 - scale),
        size.1 * anchor[1] * (1.0 - scale),
    )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn identity_scale_has_no_offset() {
        assert_eq!(
            anchored_scale_offset(1.0, [0.5, 0.5], (200.0, 80.0)),
            (0.0, 0.0)
        );
        assert_eq!(
            anchored_scale_offset(1.0, [1.0, 0.0], (200.0, 80.0)),
            (0.0, 0.0)
        );
    }

    #[test]
    fn top_left_anchor_never_compensates() {
        // The origin IS the pivot, so an origin scale needs no correction.
        for &k in &[0.0_f32, 0.25, 0.5, 1.0, 2.0] {
            assert_eq!(
                anchored_scale_offset(k, [0.0, 0.0], (123.0, 45.0)),
                (0.0, 0.0)
            );
        }
    }

    #[test]
    fn center_half_scale_shifts_in_by_a_quarter() {
        assert_eq!(
            anchored_scale_offset(0.5, [0.5, 0.5], (100.0, 100.0)),
            (25.0, 25.0)
        );
    }

    proptest! {
        /// The defining property: applying origin-scale-by-k plus the returned
        /// offset must leave the anchor point exactly where it was.
        #[test]
        fn anchor_point_is_fixed(
            k in -3.0_f32..3.0,
            ax in 0.0_f32..=1.0,
            ay in 0.0_f32..=1.0,
            w in 1.0_f32..2000.0,
            h in 1.0_f32..2000.0,
        ) {
            let (ox, oy) = anchored_scale_offset(k, [ax, ay], (w, h));
            // The anchor point in box space.
            let (anchor_x, anchor_y) = (w * ax, h * ay);
            // Render it: origin scale by k, then add the compensation offset.
            let rendered_x = anchor_x * k + ox;
            let rendered_y = anchor_y * k + oy;
            prop_assert!((rendered_x - anchor_x).abs() < 1e-3, "x: {rendered_x} vs {anchor_x}");
            prop_assert!((rendered_y - anchor_y).abs() < 1e-3, "y: {rendered_y} vs {anchor_y}");
        }

        /// A non-anchor point must scale by exactly k *relative to the anchor*,
        /// confirming the decomposition reproduces a true scale-about-anchor.
        #[test]
        fn other_points_scale_about_anchor(
            k in 0.0_f32..3.0,
            ax in 0.0_f32..=1.0,
            ay in 0.0_f32..=1.0,
            w in 1.0_f32..2000.0,
            h in 1.0_f32..2000.0,
            px in 0.0_f32..=1.0,
            py in 0.0_f32..=1.0,
        ) {
            let (ox, oy) = anchored_scale_offset(k, [ax, ay], (w, h));
            let (anchor_x, anchor_y) = (w * ax, h * ay);
            let (point_x, point_y) = (w * px, h * py);
            let rendered_x = point_x * k + ox;
            let rendered_y = point_y * k + oy;
            // Expected: scale the point about the anchor directly.
            let expected_x = anchor_x + (point_x - anchor_x) * k;
            let expected_y = anchor_y + (point_y - anchor_y) * k;
            prop_assert!((rendered_x - expected_x).abs() < 1e-2, "x: {rendered_x} vs {expected_x}");
            prop_assert!((rendered_y - expected_y).abs() < 1e-2, "y: {rendered_y} vs {expected_y}");
        }
    }
}
