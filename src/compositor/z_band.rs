//! Z-band arithmetic for the clipped path's phased renderer.
//!
//! The clipped path cannot interleave individual quads and glyphs the way the
//! non-clipped path's `SortedRenderData` does — every group needs its own
//! scissor/stencil/filter context — so it renders in phases. These functions
//! decide where a phase must be *split* so that text renders at its `(z, call_order)`
//! position among the quads: `quad band 0 → text band 0 → quad band 1 → …`.
//!
//! A **cut** is a text `(z, call_order)` key with at least one quad strictly
//! above it; text keys with nothing above them need no split (their text simply
//! renders in the final band, which is where it would land anyway). Both quads
//! and text share one band formula, `band(item) = |{ cut : cut < item }|`: the
//! strict `<` gives `(z, call_order)` ties to the quad band *below* the cut, so
//! text at the same z and call order as a quad still paints over it (a view's
//! label stays above its own background), while a later frame verb at equal z
//! (`call_order > text.call_order`) lands in the band above the earlier tree's
//! text and occludes it.
//!
//! Single-tree frames assign `call_order = 0` everywhere, reducing every
//! comparison to plain `z` and producing zero extra bands. Non-finite z values
//! never become cuts, and a NaN item z compares false against every cut,
//! banding the item at 0 instead of poisoning the sort.

use std::cmp::Ordering;

/// Ordering key `(z, call_order)` for z-band splitting on the clipped path.
///
/// Higher `z` always wins; equal `z` breaks ties by monotone `call_order` so
/// later frame verbs (`quads`, `view_tree`, `animated_view_tree`) paint above
/// earlier ones at the same z.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ZOrder {
    pub(crate) z: f32,
    pub(crate) call_order: u32,
}

impl ZOrder {
    #[inline]
    pub(crate) const fn new(z: f32, call_order: u32) -> Self {
        Self { z, call_order }
    }

    #[inline]
    pub(crate) fn is_finite(self) -> bool {
        self.z.is_finite()
    }

    #[inline]
    pub(crate) fn cmp_finite(self, other: Self) -> Ordering {
        self.z
            .partial_cmp(&other.z)
            .unwrap_or(Ordering::Equal)
            .then_with(|| self.call_order.cmp(&other.call_order))
    }

    #[inline]
    pub(crate) fn strictly_less(self, other: Self) -> bool {
        self.z < other.z || (self.z == other.z && self.call_order < other.call_order)
    }
}

/// Returns the sorted, distinct text `(z, call_order)` keys that require a
/// phase split: those with at least one finite quad key strictly above them.
///
/// A scene whose quads never rise above its text keys (the common case)
/// returns no cuts — one band, byte-identical phase structure to the
/// unbanded renderer.
///
/// `text_orders` is the stream of cut candidates: text keys, and in the main
/// phase also the `(z, call_order)` of each cached scroll container, whose blit
/// must sit beneath anything lifted above it.
pub(crate) fn compute_cuts(
    text_orders: impl Iterator<Item = ZOrder>,
    quad_orders: impl Iterator<Item = ZOrder>,
) -> Vec<ZOrder> {
    let mut max_quad: Option<ZOrder> = None;
    for q in quad_orders.filter(|q| q.is_finite()) {
        max_quad = Some(match max_quad {
            None => q,
            Some(cur) if cur.strictly_less(q) => q,
            Some(cur) => cur,
        });
    }
    let Some(max_quad) = max_quad else {
        return Vec::new();
    };
    let mut cuts: Vec<ZOrder> = text_orders
        .filter(|t| t.is_finite() && t.strictly_less(max_quad))
        .collect();
    cuts.sort_by(|a, b| a.cmp_finite(*b));
    cuts.dedup();
    cuts
}

/// Band index for a quad or text item: `|{ cut ∈ cuts : cut < item }|`.
///
/// `cuts` must be sorted ascending (as [`compute_cuts`] returns). Quad band
/// `k` renders before text band `k`; both render before quad band `k + 1`.
pub(crate) fn band_of(cuts: &[ZOrder], item: ZOrder) -> u32 {
    if !item.is_finite() {
        return 0;
    }
    cuts.partition_point(|&c| c.strictly_less(item)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn z(v: f32) -> ZOrder {
        ZOrder::new(v, 0)
    }

    #[cfg(feature = "text")]
    #[test]
    fn no_text_means_no_cuts() {
        assert!(compute_cuts([].into_iter(), [z(0.0), z(5.0)].into_iter()).is_empty());
    }

    #[cfg(feature = "text")]
    #[test]
    fn no_quads_above_means_no_cuts() {
        let cuts = compute_cuts([z(0.0), z(1.0)].into_iter(), [z(0.0), z(-2.0)].into_iter());
        assert!(cuts.is_empty());
    }

    #[cfg(feature = "text")]
    #[test]
    fn single_cut_partitions_quads_around_text() {
        let cuts = compute_cuts([z(0.0)].into_iter(), [z(0.0), z(2.0)].into_iter());
        assert_eq!(cuts, vec![z(0.0)]);
        assert_eq!(band_of(&cuts, z(0.0)), 0);
        assert_eq!(band_of(&cuts, z(2.0)), 1);
    }

    #[cfg(feature = "text")]
    #[test]
    fn equal_z_later_call_order_cuts_above_earlier_text() {
        let t0 = ZOrder::new(0.0, 0);
        let q0 = ZOrder::new(0.0, 0);
        let q1 = ZOrder::new(0.0, 1);
        let cuts = compute_cuts([t0].into_iter(), [q0, q1].into_iter());
        assert_eq!(cuts, vec![t0]);
        assert_eq!(band_of(&cuts, q0), 0);
        assert_eq!(band_of(&cuts, t0), 0);
        assert_eq!(band_of(&cuts, q1), 1);
    }

    #[cfg(feature = "text")]
    #[test]
    fn duplicate_text_z_yields_one_cut() {
        let cuts = compute_cuts([z(0.0), z(0.0), z(0.0)].into_iter(), [z(1.0)].into_iter());
        assert_eq!(cuts, vec![z(0.0)]);
    }

    #[cfg(feature = "text")]
    #[test]
    fn multiple_cuts_band_in_order() {
        let cuts = compute_cuts(
            [z(0.0), z(5.0)].into_iter(),
            [z(0.0), z(5.0), z(9.0)].into_iter(),
        );
        assert_eq!(cuts, vec![z(0.0), z(5.0)]);
        assert_eq!(band_of(&cuts, z(0.0)), 0);
        assert_eq!(band_of(&cuts, z(5.0)), 1);
        assert_eq!(band_of(&cuts, z(9.0)), 2);
    }

    #[cfg(feature = "text")]
    #[test]
    fn text_above_all_quads_folds_into_last_band() {
        let cuts = compute_cuts([z(0.0), z(7.0)].into_iter(), [z(0.0), z(5.0)].into_iter());
        assert_eq!(cuts, vec![z(0.0)]);
        assert_eq!(band_of(&cuts, z(7.0)), 1);
    }

    #[cfg(feature = "text")]
    #[test]
    fn non_finite_z_never_cuts_and_bands_low() {
        let cuts = compute_cuts(
            [z(f32::NAN), z(f32::INFINITY), z(0.0)].into_iter(),
            [z(f32::NAN), z(3.0)].into_iter(),
        );
        assert_eq!(cuts, vec![z(0.0)]);
        assert_eq!(band_of(&cuts, z(f32::NAN)), 0);
    }

    #[test]
    fn empty_cuts_is_one_band() {
        assert_eq!(band_of(&[], z(-3.0)), 0);
        assert_eq!(band_of(&[], z(42.0)), 0);
    }
}
