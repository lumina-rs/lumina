//! Gaussian blur weight calculation.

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

    // Kernel radius: 3 * sigma captures 99.7% of the distribution
    let radius = (sigma * 3.0).ceil() as usize;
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
