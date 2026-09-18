//! CSS corner-radius normalization.
//!
//! CSS `border-radius` lets the two curves sharing an edge consume the whole
//! edge, but they must never overlap: when the sum of any edge's two adjacent
//! radii exceeds that edge's length, **all four** radii are scaled by the
//! single factor `f = min over edges of (edge length / sum of adjacent
//! radii)`. Scaling every radius by one factor (rather than clamping each
//! independently) preserves the corners' relative proportions, and on the
//! binding edge it makes the two arcs meet exactly tangentially — zero
//! straight segment between them.
//!
//! This runs once at the Style→quad lowering, so every consumer of corner
//! radii (fill, borders, overflow clips, hit-testing) sees the same shape.

/// Normalize per-corner radii to fit a `width` × `height` box, per the CSS
/// `border-radius` overlap rule.
///
/// `radii` order is `[top-left, top-right, bottom-right, bottom-left]`, the
/// convention used throughout the renderer. Negative radii and dimensions are
/// treated as zero. When no edge is oversubscribed the input is returned
/// unchanged (bit-exact), so legal radii are unaffected.
///
/// A normalized radius may still exceed *half* the box dimension — only the
/// combined span of two adjacent curves is bounded. `sd_rounded_box` accepts
/// such radii; see its general path.
pub fn normalize_corner_radii(radii: [f32; 4], width: f32, height: f32) -> [f32; 4] {
    let [tl, tr, br, bl] = radii.map(|r| r.max(0.0));
    let w = width.max(0.0);
    let h = height.max(0.0);

    let mut factor = 1.0_f32;
    for (sum, edge) in [(tl + tr, w), (bl + br, w), (tl + bl, h), (tr + br, h)] {
        // `sum > edge` implies `sum > 0`, so the division is safe.
        if sum > edge {
            factor = factor.min(edge / sum);
        }
    }
    [tl * factor, tr * factor, br * factor, bl * factor]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_radii_approx(actual: [f32; 4], expected: [f32; 4]) {
        for (i, (a, e)) in actual.iter().zip(expected.iter()).enumerate() {
            assert!(
                (a - e).abs() < 1e-3,
                "radius {i}: got {a}, expected {e} (all: {actual:?} vs {expected:?})"
            );
        }
    }

    /// The gel shine: CSS `border-radius: 2em 2em .5em .5em` at 1em = 48px on
    /// a 258 × 27.7 band. The left/right edges bind: f = 27.7 / 120.
    #[test]
    fn gel_shine_fixture() {
        let out = normalize_corner_radii([96.0, 96.0, 24.0, 24.0], 258.0, 27.7);
        assert_radii_approx(out, [22.16, 22.16, 5.54, 5.54]);
    }

    /// On the binding edge the scaled arcs meet exactly: their radii sum to
    /// the full edge length, leaving no straight segment.
    #[test]
    fn binding_edge_arcs_meet_tangentially() {
        let [tl, _, _, bl] = normalize_corner_radii([96.0, 96.0, 24.0, 24.0], 258.0, 27.7);
        assert!((tl + bl - 27.7).abs() < 1e-3, "tl {tl} + bl {bl} != 27.7");
    }

    /// Legal radii come back bit-exact, including the boundary case where an
    /// edge is exactly consumed (sum == edge is legal, not oversubscribed).
    #[test]
    fn legal_radii_unchanged() {
        let legal = [5.0, 10.0, 15.0, 20.0];
        assert_eq!(normalize_corner_radii(legal, 100.0, 60.0), legal);

        let exactly_consumed = [50.0, 50.0, 50.0, 50.0];
        assert_eq!(
            normalize_corner_radii(exactly_consumed, 100.0, 100.0),
            exactly_consumed
        );
    }

    /// A huge uniform radius (the CSS `border-radius: 1000px` pill idiom)
    /// normalizes to half the smaller dimension — a capsule.
    #[test]
    fn huge_uniform_radius_becomes_capsule() {
        let out = normalize_corner_radii([1000.0; 4], 100.0, 40.0);
        assert_radii_approx(out, [20.0; 4]);
    }

    /// Zero-size boxes produce zero radii, with no division by zero.
    #[test]
    fn degenerate_zero_size() {
        assert_eq!(normalize_corner_radii([10.0; 4], 0.0, 0.0), [0.0; 4]);
        assert_eq!(normalize_corner_radii([10.0; 4], 100.0, 0.0), [0.0; 4]);
        assert_eq!(normalize_corner_radii([0.0; 4], 0.0, 0.0), [0.0; 4]);
    }

    /// Negative radii and dimensions are sanitized to zero before scaling.
    #[test]
    fn negative_inputs_treated_as_zero() {
        assert_eq!(
            normalize_corner_radii([-5.0, 10.0, -5.0, 10.0], 100.0, 60.0),
            [0.0, 10.0, 0.0, 10.0]
        );
        assert_eq!(normalize_corner_radii([10.0; 4], -100.0, 60.0), [0.0; 4]);
    }

    /// Opposite over-half corners are valid CSS and survive normalization:
    /// [28, 0, 28, 0] on 40 × 30 oversubscribes no edge (each edge hosts one
    /// 28 and one 0), even though 28 exceeds half of both dimensions.
    #[test]
    fn diagonal_over_half_radii_are_legal() {
        let radii = [28.0, 0.0, 28.0, 0.0];
        assert_eq!(normalize_corner_radii(radii, 40.0, 30.0), radii);
    }

    /// The factor is the minimum over all four edges, not just the first
    /// oversubscribed one.
    #[test]
    fn most_oversubscribed_edge_binds() {
        // Top edge: 30 + 30 = 60 over w = 40 → 40/60. Left edge: 30 + 0 over
        // h = 12 → 12/30, the smaller factor.
        let out = normalize_corner_radii([30.0, 30.0, 0.0, 0.0], 40.0, 12.0);
        assert_radii_approx(out, [12.0, 12.0, 0.0, 0.0]);
    }

    /// NaN inputs sanitize to zero instead of poisoning every radius.
    #[test]
    fn nan_inputs_are_sanitized() {
        let out = normalize_corner_radii([f32::NAN, 10.0, 10.0, 10.0], 100.0, 60.0);
        assert_eq!(out, [0.0, 10.0, 10.0, 10.0]);
        let out = normalize_corner_radii([10.0; 4], f32::NAN, 60.0);
        assert_eq!(out, [0.0; 4]);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// The output always satisfies the CSS constraint: no edge's adjacent
        /// radii sum past the edge length (within float tolerance).
        #[test]
        fn output_never_oversubscribes_any_edge(
            r0 in 0.0f32..500.0,
            r1 in 0.0f32..500.0,
            r2 in 0.0f32..500.0,
            r3 in 0.0f32..500.0,
            w in 0.0f32..500.0,
            h in 0.0f32..500.0,
        ) {
            let [tl, tr, br, bl] = normalize_corner_radii([r0, r1, r2, r3], w, h);
            let tol = 1e-3 * (1.0 + w.max(h));
            prop_assert!(tl + tr <= w + tol, "top edge: {tl} + {tr} > {w}");
            prop_assert!(bl + br <= w + tol, "bottom edge: {bl} + {br} > {w}");
            prop_assert!(tl + bl <= h + tol, "left edge: {tl} + {bl} > {h}");
            prop_assert!(tr + br <= h + tol, "right edge: {tr} + {br} > {h}");
        }

        /// Scaling by a single factor preserves the corners' proportions:
        /// output radii are pairwise proportional to the inputs.
        #[test]
        fn proportions_preserved(
            r0 in 0.0f32..500.0,
            r1 in 0.0f32..500.0,
            r2 in 0.0f32..500.0,
            r3 in 0.0f32..500.0,
            w in 1.0f32..500.0,
            h in 1.0f32..500.0,
        ) {
            let input = [r0, r1, r2, r3];
            let output = normalize_corner_radii(input, w, h);
            for i in 0..4 {
                for j in 0..4 {
                    let cross_a = f64::from(output[i]) * f64::from(input[j]);
                    let cross_b = f64::from(output[j]) * f64::from(input[i]);
                    let scale = cross_a.abs().max(cross_b.abs()).max(1.0);
                    prop_assert!(
                        (cross_a - cross_b).abs() / scale < 1e-4,
                        "corners {i},{j} not proportional: {input:?} -> {output:?}"
                    );
                }
            }
        }
    }
}
