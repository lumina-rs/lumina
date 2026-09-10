//! Z-band arithmetic for the clipped path's phased renderer.
//!
//! The clipped path cannot interleave individual quads and glyphs the way the
//! non-clipped path's `SortedRenderData` does — every group needs its own
//! scissor/stencil/filter context — so it renders in phases. These functions
//! decide where a phase must be *split* so that text renders at its z
//! position among the quads: `quad band 0 → text band 0 → quad band 1 → …`.
//!
//! A **cut** is a text z value with at least one quad strictly above it; text
//! z values with nothing above them need no split (their text simply renders
//! in the final band, which is where it would land anyway). Both quads and
//! text share one band formula, `band(item) = |{ cut : cut < item.z }|`: the
//! strict `<` gives z ties to the quad band *below* the cut, so text at the
//! same z as a quad still paints over it — a view's label stays above its
//! own background, matching the pre-band behavior.
//!
//! Exact float comparison is sound here: a view's label and its quads derive
//! z from the same `effective_z` accumulation in the scene walk, so ties are
//! bit-exact. Z values from *distinct* sources that differ by float drift
//! merely land in a deterministic adjacent band. Non-finite z values never
//! become cuts, and a NaN item z compares false against every cut, banding
//! the item at 0 — degenerate input degrades to the old "quads first" order
//! instead of poisoning the sort.

/// Returns the sorted, distinct text z values that require a phase split:
/// those with at least one finite quad z strictly above them.
///
/// A scene whose quads never rise above its text z values (the common case)
/// returns no cuts — one band, byte-identical phase structure to the
/// unbanded renderer.
///
/// `text_z` is the stream of cut candidates: text z values, and in the main
/// phase also the z of each cached scroll container, whose blit must sit
/// beneath anything lifted above it.
pub(crate) fn compute_cuts(
    text_z: impl Iterator<Item = f32>,
    quad_z: impl Iterator<Item = f32>,
) -> Vec<f32> {
    let max_quad_z = quad_z
        .filter(|z| z.is_finite())
        .fold(f32::NEG_INFINITY, f32::max);
    let mut cuts: Vec<f32> = text_z
        .filter(|z| z.is_finite() && *z < max_quad_z)
        .collect();
    cuts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    cuts.dedup();
    cuts
}

/// Band index for a quad or text item: `|{ cut ∈ cuts : cut < z }|`.
///
/// `cuts` must be sorted ascending (as [`compute_cuts`] returns). Quad band
/// `k` renders before text band `k`; both render before quad band `k + 1`.
pub(crate) fn band_of(cuts: &[f32], z: f32) -> u32 {
    cuts.partition_point(|&c| c < z) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "text")]
    #[test]
    fn no_text_means_no_cuts() {
        assert!(compute_cuts([].into_iter(), [0.0, 5.0].into_iter()).is_empty());
    }

    #[cfg(feature = "text")]
    #[test]
    fn no_quads_above_means_no_cuts() {
        // Quads at or below every text z: nothing to split.
        let cuts = compute_cuts([0.0, 1.0].into_iter(), [0.0, -2.0].into_iter());
        assert!(cuts.is_empty());
    }

    #[cfg(feature = "text")]
    #[test]
    fn single_cut_partitions_quads_around_text() {
        let cuts = compute_cuts([0.0].into_iter(), [0.0, 2.0].into_iter());
        assert_eq!(cuts, vec![0.0]);
        // Quads at the text's z stay below it (tie goes to the lower band)…
        assert_eq!(band_of(&cuts, 0.0), 0);
        // …and lifted quads land above.
        assert_eq!(band_of(&cuts, 2.0), 1);
    }

    #[cfg(feature = "text")]
    #[test]
    fn duplicate_text_z_yields_one_cut() {
        let cuts = compute_cuts([0.0, 0.0, 0.0].into_iter(), [1.0].into_iter());
        assert_eq!(cuts, vec![0.0]);
    }

    #[cfg(feature = "text")]
    #[test]
    fn multiple_cuts_band_in_order() {
        // Page text at 0, card text at 5, quads at 0 / 5 / 9.
        let cuts = compute_cuts([0.0, 5.0].into_iter(), [0.0, 5.0, 9.0].into_iter());
        assert_eq!(cuts, vec![0.0, 5.0]);
        assert_eq!(band_of(&cuts, 0.0), 0); // page background
        assert_eq!(band_of(&cuts, 0.0), band_of(&cuts, 0.0)); // text tie: same band
        assert_eq!(band_of(&cuts, 5.0), 1); // card background, above page text
        assert_eq!(band_of(&cuts, 9.0), 2); // decoration above card text
    }

    #[cfg(feature = "text")]
    #[test]
    fn text_above_all_quads_folds_into_last_band() {
        // Text at 7 has no quad above it: pruned, no third band.
        let cuts = compute_cuts([0.0, 7.0].into_iter(), [0.0, 5.0].into_iter());
        assert_eq!(cuts, vec![0.0]);
        assert_eq!(band_of(&cuts, 7.0), 1); // renders with the final text band
    }

    #[cfg(feature = "text")]
    #[test]
    fn non_finite_z_never_cuts_and_bands_low() {
        let cuts = compute_cuts(
            [f32::NAN, f32::INFINITY, 0.0].into_iter(),
            [f32::NAN, 3.0].into_iter(),
        );
        assert_eq!(cuts, vec![0.0]);
        // NaN compares false against every cut: band 0, not a crash.
        assert_eq!(band_of(&cuts, f32::NAN), 0);
    }

    #[test]
    fn empty_cuts_is_one_band() {
        assert_eq!(band_of(&[], -3.0), 0);
        assert_eq!(band_of(&[], 42.0), 0);
    }
}
