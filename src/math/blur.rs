//! Gaussian blur weight calculation.

/// Compute the kernel radius for a given sigma.
///
/// The radius captures 99.7% of the Gaussian distribution (3σ).
pub const fn gaussian_radius(sigma: f32) -> usize {
    if sigma <= 0.0 {
        return 0;
    }
    (sigma * 3.0).ceil() as usize
}

/// Calculates Gaussian blur weights for a given sigma.
///
/// Returns a vector of weights that sum to approximately 1.0.
/// The kernel size is automatically determined based on sigma.
///
/// # Arguments
/// * `sigma` - The standard deviation of the Gaussian distribution
///
/// # Example
/// ```
/// use lumina::math::calculate_gaussian_weights;
/// let weights = calculate_gaussian_weights(2.0);
/// let sum: f32 = weights.iter().sum();
/// assert!((sum - 1.0).abs() < 0.001);
/// ```
pub fn calculate_gaussian_weights(sigma: f32) -> Vec<f32> {
    if sigma <= 0.0 {
        return vec![1.0];
    }

    let radius = gaussian_radius(sigma);
    let size = radius * 2 + 1;
    let mut weights = Vec::with_capacity(size);

    let two_sigma_sq = 2.0 * sigma * sigma;
    let normalization = 1.0 / (std::f32::consts::PI * two_sigma_sq).sqrt();

    let mut sum = 0.0;
    for i in 0..size {
        let x = i as f32 - radius as f32;
        let weight = normalization * (-x * x / two_sigma_sq).exp();
        weights.push(weight);
        sum += weight;
    }

    // Normalize to ensure weights sum to 1.0
    for weight in &mut weights {
        *weight /= sum;
    }

    weights
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_sum_to_one() {
        for sigma in [0.5, 1.0, 2.0, 5.0, 10.0] {
            let weights = calculate_gaussian_weights(sigma);
            let sum: f32 = weights.iter().sum();
            assert!(
                (sum - 1.0).abs() < 0.001,
                "sigma={sigma}: sum={sum}, expected ~1.0"
            );
        }
    }

    #[test]
    fn gaussian_radius_basic() {
        assert_eq!(gaussian_radius(0.0), 0);
        assert_eq!(gaussian_radius(-1.0), 0);
        assert_eq!(gaussian_radius(1.0), 3); // ceil(3.0) = 3
        assert_eq!(gaussian_radius(2.0), 6); // ceil(6.0) = 6
        assert_eq!(gaussian_radius(0.5), 2); // ceil(1.5) = 2
    }

    #[test]
    fn gaussian_radius_is_const() {
        // Verify it can be used in const context
        const R: usize = gaussian_radius(2.0);
        assert_eq!(R, 6);
    }

    #[test]
    fn zero_sigma_returns_single_weight() {
        let weights = calculate_gaussian_weights(0.0);
        assert_eq!(weights, vec![1.0]);
    }

    #[test]
    fn weights_are_symmetric() {
        let weights = calculate_gaussian_weights(2.0);
        let n = weights.len();
        for i in 0..n / 2 {
            assert!(
                (weights[i] - weights[n - 1 - i]).abs() < 1e-6,
                "weights not symmetric at index {i}"
            );
        }
    }

    #[test]
    fn center_weight_is_largest() {
        let weights = calculate_gaussian_weights(2.0);
        let center = weights.len() / 2;
        let max_weight = weights.iter().cloned().fold(0.0f32, f32::max);
        assert_eq!(weights[center], max_weight);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn weights_sum_to_one(sigma in 0.1_f32..50.0) {
            let weights = calculate_gaussian_weights(sigma);
            prop_assert!(!weights.is_empty());
            let sum: f32 = weights.iter().sum();
            prop_assert!(
                (sum - 1.0).abs() < 0.01,
                "sigma={}: sum={}, expected ~1.0", sigma, sum
            );
        }

        #[test]
        fn weights_are_symmetric(sigma in 0.1_f32..50.0) {
            let weights = calculate_gaussian_weights(sigma);
            let n = weights.len();
            for i in 0..n / 2 {
                prop_assert!(
                    (weights[i] - weights[n - 1 - i]).abs() < 1e-6,
                    "sigma={}: asymmetric at index {}", sigma, i
                );
            }
        }

        #[test]
        fn weights_are_non_negative(sigma in 0.1_f32..50.0) {
            let weights = calculate_gaussian_weights(sigma);
            for (i, &w) in weights.iter().enumerate() {
                prop_assert!(w >= 0.0, "sigma={}: negative weight at {}", sigma, i);
            }
        }

        #[test]
        fn center_weight_is_maximum(sigma in 0.1_f32..50.0) {
            let weights = calculate_gaussian_weights(sigma);
            let center = weights.len() / 2;
            let max_weight = weights.iter().cloned().fold(0.0_f32, f32::max);
            prop_assert!(
                (weights[center] - max_weight).abs() < 1e-10,
                "sigma={}: center={} but max={}", sigma, weights[center], max_weight
            );
        }

        #[test]
        fn no_nan_weights(sigma in 0.1_f32..50.0) {
            let weights = calculate_gaussian_weights(sigma);
            for (i, &w) in weights.iter().enumerate() {
                prop_assert!(!w.is_nan(), "sigma={}: NaN at index {}", sigma, i);
            }
        }
    }
}
