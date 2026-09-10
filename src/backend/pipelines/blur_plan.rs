//! Sigma-exact planning for the fast blur algorithms.
//!
//! `BackdropConfig::blur_radius` is a Gaussian-equivalent σ in logical pixels
//! for every algorithm. The Gaussian takes σ directly; Kawase and DualFilter
//! run a discrete number of passes whose blur grows in steps, so this module
//! turns σ into a pass count plus a continuous offset scale that lands on it,
//! through a variance model per algorithm. Each model carries one measured
//! constant pinned by a calibration test (`tests/visual/blur_plan.rs`), the
//! way the mip pyramid's resolve does.
//!
//! The algorithm on a config is a performance preference: when σ is beyond
//! Kawase's reach at unit scale the plan escalates to DualFilter, and past
//! DualFilter's deepest chain at unit offset the plan clamps there, with a
//! warning logged once. Offsets never exceed unit: wider taps skip source
//! texels and the blur turns blocky.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::compositor::BlurAlgorithm;

/// Iterations Kawase runs at most. Eight reaches σ ≈ 12 slot texels at unit
/// offset scale.
pub const KAWASE_MAX_ITERATIONS: u32 = 8;

/// Levels DualFilter descends at most; the pipeline's pyramid depth.
pub const DUAL_FILTER_MAX_LEVELS: u32 = super::dual_filter::MAX_MIP_LEVELS as u32;

/// Measured multiplier on the Kawase variance model.
///
/// Iteration `i` (1-based) samples a centre tap and four diagonal taps at
/// `offset_scale · (i − ½)` slot texels, weight ⅕ each, so per axis it adds
/// `0.8 · ((s(i − ½))² + b(s(i − ½)))` with `b(o) = frac(o)(1 − frac(o))` the
/// bilinear straddle of a tap between texel centres. The constant absorbs what
/// the closed form leaves out and is pinned by the calibration test.
pub const KAWASE_VARIANCE_SCALE: f32 = 1.0;

/// Measured multiplier on the DualFilter variance model.
///
/// The pyramid's level 0 is the source size and each deeper level halves it.
/// A downsample pass puts half its weight on the centre and half on four
/// diagonal taps `o` destination texels out (`0.5 o²` per axis); an upsample
/// pass puts a quarter on four axial taps at `2o` and three quarters on four
/// diagonal taps at `o` (`1.25 o²`). Every tap also carries the bilinear
/// straddle of where it lands between source texel centres, which is what
/// keeps a shallow chain at a small offset from collapsing to zero blur. The
/// model sums those per pass in base texels; the constant absorbs what it
/// leaves out and is pinned by the calibration test.
pub const DUAL_FILTER_VARIANCE_SCALE: f32 = 0.98;

/// A Kawase run: `iterations` passes with every tap offset scaled by
/// `offset_scale` (`1.0` is the classic `0.5, 1.5, 2.5, …` schedule).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KawasePlan {
    /// Passes to run, `1..=KAWASE_MAX_ITERATIONS`.
    pub iterations: u32,
    /// Multiplier on every pass's tap offset, `(0, 1]` unless escalation
    /// failed.
    pub offset_scale: f32,
}

/// A DualFilter run: `levels` of downsample and upsample with tap offsets
/// scaled by `offset` (`1.0` is the classic schedule).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DualFilterPlan {
    /// Pyramid depth, `1..=DUAL_FILTER_MAX_LEVELS`.
    pub levels: u32,
    /// Multiplier on every pass's tap offset, `(0, 1]`.
    pub offset: f32,
}

/// The passes that produce a requested σ.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BlurPlan {
    /// Separable Gaussian at `sigma` slot texels.
    Gaussian {
        /// σ in slot texels.
        sigma: f32,
    },
    /// Kawase passes.
    Kawase(KawasePlan),
    /// DualFilter passes.
    DualFilter(DualFilterPlan),
}

/// Bilinear straddle variance of a tap at `offset` texels from a texel
/// centre: zero on a centre, ¼ halfway between two.
fn straddle(offset: f32) -> f32 {
    let f = offset.fract().abs();
    f * (1.0 - f)
}

/// Per-axis variance, in slot texels², of `iterations` Kawase passes at
/// `offset_scale`, before the measured constant.
pub fn kawase_model_variance(iterations: u32, offset_scale: f32) -> f32 {
    (1..=iterations.max(1))
        .map(|i| {
            let o = offset_scale * (i as f32 - 0.5);
            0.8 * (o * o + straddle(o))
        })
        .sum()
}

/// Per-axis variance of `iterations` Kawase passes at `offset_scale`, in
/// slot texels², with the measured constant applied.
pub fn kawase_variance(iterations: u32, offset_scale: f32) -> f32 {
    KAWASE_VARIANCE_SCALE * kawase_model_variance(iterations, offset_scale)
}

/// Bilinear straddle of a tap whose position, relative to a texel centre, is
/// `frac + shift` averaged over the two phases a half-resolution pixel grid
/// lands on (¼ and ¾ of a source texel).
fn phase_averaged_straddle(shift: f32) -> f32 {
    0.5 * (straddle(shift + 0.25) + straddle(shift + 0.75))
}

/// Per-axis variance, in slot texels², of a `levels`-deep DualFilter chain at
/// tap `offset`, before the measured constant.
///
/// Level 0 is a same-size pass: its taps sit `o` texels from texel centres.
/// A deeper downsample's destination pixel sits on a source texel boundary
/// (straddle ¼ source texel², a sixteenth of a destination texel²) and its
/// diagonals `2o` source texels from there. An upsample's destination pixel
/// sits a quarter or three quarters into a source texel, its axials `o` and
/// its diagonals `o/2` source texels further; a source texel there is two
/// destination texels, so those straddles scale by four.
pub fn dual_filter_model_variance(levels: u32, offset: f32) -> f32 {
    let n = levels.clamp(1, DUAL_FILTER_MAX_LEVELS);
    let o = offset;
    let o2 = o * o;
    let down_same = 0.5 * o2 + 0.5 * straddle(o);
    let down_half = 0.5 * o2 + 0.5 * (0.25 / 4.0) + 0.5 * (straddle(2.0 * o + 0.5) / 4.0);
    let up_double = 1.25 * o2
        + 4.0 * (0.25 * phase_averaged_straddle(o) + 0.75 * phase_averaged_straddle(0.5 * o));
    let up_same = 1.25 * o2 + 0.25 * straddle(2.0 * o) + 0.75 * straddle(o);
    let deeper: f32 = (1..n)
        .map(|l| 4f32.powi(l as i32) * down_half + 4f32.powi(l as i32 - 1) * up_double)
        .sum();
    down_same + deeper + up_same
}

/// Per-axis variance of a DualFilter chain with the measured constant applied.
pub fn dual_filter_variance(levels: u32, offset: f32) -> f32 {
    DUAL_FILTER_VARIANCE_SCALE * dual_filter_model_variance(levels, offset)
}

/// Finds `x` in `(0, hi]` with `f(x) == target` for a monotone `f`, by
/// bisection. `f(hi)` must be at least `target`.
fn solve_monotone(target: f32, hi: f32, f: impl Fn(f32) -> f32) -> f32 {
    let (mut lo, mut hi) = (0.0f32, hi);
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        if f(mid) < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    hi
}

/// The Kawase passes for `sigma` slot texels, or `None` when eight
/// iterations at unit scale cannot reach it.
pub fn kawase_plan(sigma: f32) -> Option<KawasePlan> {
    let target = sigma.max(0.0) * sigma.max(0.0);
    let iterations = (1..=KAWASE_MAX_ITERATIONS).find(|&n| kawase_variance(n, 1.0) >= target)?;
    let offset_scale = solve_monotone(target, 1.0, |s| kawase_variance(iterations, s));
    Some(KawasePlan {
        iterations,
        offset_scale,
    })
}

/// The DualFilter passes for `sigma` slot texels: the shallowest chain that
/// reaches it at unit offset, with the offset shrunk to land on it. Past the
/// deepest chain the plan clamps there; the clamp is logged once per process.
pub fn dual_filter_plan(sigma: f32) -> DualFilterPlan {
    let target = sigma.max(0.0) * sigma.max(0.0);
    let Some(levels) =
        (1..=DUAL_FILTER_MAX_LEVELS).find(|&n| dual_filter_variance(n, 1.0) >= target)
    else {
        static WARNED: AtomicBool = AtomicBool::new(false);
        if !WARNED.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                sigma,
                max_sigma = dual_filter_variance(DUAL_FILTER_MAX_LEVELS, 1.0).sqrt(),
                "backdrop blur sigma exceeds DualFilter's reach at this capture scale; clamping"
            );
        }
        return DualFilterPlan {
            levels: DUAL_FILTER_MAX_LEVELS,
            offset: 1.0,
        };
    };
    let offset = solve_monotone(target, 1.0, |o| dual_filter_variance(levels, o));
    DualFilterPlan { levels, offset }
}

/// The passes for `sigma` slot texels under `preference`. Kawase escalates
/// to DualFilter when σ is beyond its eight iterations.
pub fn plan(preference: BlurAlgorithm, sigma: f32) -> BlurPlan {
    match preference {
        BlurAlgorithm::Gaussian => BlurPlan::Gaussian {
            sigma: sigma.max(0.0),
        },
        BlurAlgorithm::Kawase => match kawase_plan(sigma) {
            Some(k) => BlurPlan::Kawase(k),
            None => {
                tracing::debug!(sigma, "Kawase cannot reach sigma; escalating to DualFilter");
                BlurPlan::DualFilter(dual_filter_plan(sigma))
            }
        },
        BlurAlgorithm::DualFilter => BlurPlan::DualFilter(dual_filter_plan(sigma)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kawase_model_matches_the_hand_derivation() {
        // One pass at unit scale: taps at ±0.5 straddle two texels (¼), so
        // 0.8 · (0.25 + 0.25) = 0.4.
        assert!((kawase_model_variance(1, 1.0) - 0.4).abs() < 1e-6);
        // Two passes add 0.8 · (2.25 + 0.25) = 2.0.
        assert!((kawase_model_variance(2, 1.0) - 2.4).abs() < 1e-6);
    }

    #[test]
    fn dual_filter_model_matches_the_hand_derivation() {
        // One level at unit offset: a same-size downsample (0.5, taps on
        // texel centres) and a same-size upsample (1.25).
        assert!((dual_filter_model_variance(1, 1.0) - 1.75).abs() < 1e-5);
        // At half offset the same passes straddle texels: 0.125 + 0.125 from
        // the downsample, 0.3125 + 0 + 0.1875 from the upsample.
        assert!((dual_filter_model_variance(1, 0.5) - 0.75).abs() < 1e-5);
        // Two levels add a halving downsample (4 · 0.5625) and a doubling
        // upsample (2.0): 1.75 + 2.25 + 2.0.
        assert!((dual_filter_model_variance(2, 1.0) - 6.0).abs() < 1e-5);
    }

    #[test]
    fn dual_filter_chains_keep_a_blur_floor_below_the_next_shallower_chain() {
        // The planner picks the shallowest chain that reaches σ at unit
        // offset, then shrinks the offset; the chain's resampling floor must
        // sit below where the shallower chain handed over.
        for n in 2..=DUAL_FILTER_MAX_LEVELS {
            assert!(dual_filter_model_variance(n, 0.0) < dual_filter_model_variance(n - 1, 1.0));
        }
    }

    #[test]
    fn kawase_plan_lands_on_the_requested_variance() {
        for sigma in [0.3f32, 1.0, 2.0, 3.7, 6.0, 9.0, 11.0] {
            let p = kawase_plan(sigma).expect("within reach");
            let v = kawase_variance(p.iterations, p.offset_scale);
            assert!(
                (v - sigma * sigma).abs() <= 1e-3 * sigma * sigma + 1e-4,
                "σ {sigma}: plan {p:?} gives variance {v}"
            );
            assert!(p.offset_scale > 0.0 && p.offset_scale <= 1.0);
            // The smallest count that reaches σ at unit scale.
            assert!(p.iterations == 1 || kawase_variance(p.iterations - 1, 1.0) < sigma * sigma);
        }
    }

    #[test]
    fn kawase_escalates_past_eight_iterations() {
        let reach = kawase_variance(KAWASE_MAX_ITERATIONS, 1.0).sqrt();
        assert!(kawase_plan(reach * 1.01).is_none());
        assert!(matches!(
            plan(BlurAlgorithm::Kawase, reach * 1.01),
            BlurPlan::DualFilter(_)
        ));
        assert!(matches!(
            plan(BlurAlgorithm::Kawase, reach * 0.99),
            BlurPlan::Kawase(_)
        ));
    }

    #[test]
    fn dual_filter_plan_lands_on_the_requested_variance_and_clamps() {
        for sigma in [1.0f32, 3.0, 8.0, 20.0, 30.0] {
            let p = dual_filter_plan(sigma);
            let v = dual_filter_variance(p.levels, p.offset);
            assert!(
                (v - sigma * sigma).abs() <= 1e-3 * sigma * sigma + 1e-4,
                "σ {sigma}: plan {p:?} gives variance {v}"
            );
            assert!(p.offset > 0.0 && p.offset <= 1.0);
            // The shallowest chain that reaches σ at unit offset.
            assert!(p.levels == 1 || dual_filter_variance(p.levels - 1, 1.0) < sigma * sigma);
        }
        let clamped = dual_filter_plan(1000.0);
        assert_eq!(clamped.levels, DUAL_FILTER_MAX_LEVELS);
        assert_eq!(clamped.offset, 1.0);
    }

    #[test]
    fn gaussian_passes_sigma_through() {
        assert_eq!(
            plan(BlurAlgorithm::Gaussian, 7.5),
            BlurPlan::Gaussian { sigma: 7.5 }
        );
    }
}
