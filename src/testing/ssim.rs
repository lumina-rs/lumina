//! Structural similarity between two renders, for a comparison that wants a
//! score rather than a pass or a fail.

/// Computes the Structural Similarity Index (SSIM) between two RGBA images.
///
/// Returns a value in \[0, 1\] where 1.0 means identical images. Uses 8×8
/// non-overlapping blocks on the Rec. 709 luminance channel with the standard
/// SSIM constants for 8-bit dynamic range (K₁=0.01, K₂=0.03, L=255).
///
/// # Panics
///
/// Panics if the pixel buffers have different lengths or don't match
/// the specified dimensions (width × height × 4 bytes).
pub fn compute_ssim(pixels_a: &[u8], pixels_b: &[u8], width: u32, height: u32) -> f64 {
    let expected_len = (width as usize) * (height as usize) * 4;
    assert_eq!(
        pixels_a.len(),
        pixels_b.len(),
        "pixel buffer length mismatch: {} vs {}",
        pixels_a.len(),
        pixels_b.len()
    );
    assert_eq!(
        pixels_a.len(),
        expected_len,
        "pixel buffer size {} doesn't match {}×{}×4 = {}",
        pixels_a.len(),
        width,
        height,
        expected_len
    );

    let w = width as usize;
    let h = height as usize;

    // Rec. 709 luminance from RGBA pixel buffer
    let luminance = |pixels: &[u8], i: usize| -> f64 {
        let r = pixels[i * 4] as f64;
        let g = pixels[i * 4 + 1] as f64;
        let b = pixels[i * 4 + 2] as f64;
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };

    // SSIM constants for 8-bit dynamic range (L = 255)
    const C1: f64 = (0.01 * 255.0) * (0.01 * 255.0); // 6.5025
    const C2: f64 = (0.03 * 255.0) * (0.03 * 255.0); // 58.5225
    const BLOCK: usize = 8;

    let blocks_x = w / BLOCK;
    let blocks_y = h / BLOCK;

    if blocks_x == 0 || blocks_y == 0 {
        return 0.0;
    }

    let block_count = blocks_x * blocks_y;
    let n = (BLOCK * BLOCK) as f64;
    let mut ssim_sum = 0.0;

    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            // Compute block means
            let mut sum_a = 0.0;
            let mut sum_b = 0.0;
            for dy in 0..BLOCK {
                for dx in 0..BLOCK {
                    let idx = (by * BLOCK + dy) * w + (bx * BLOCK + dx);
                    sum_a += luminance(pixels_a, idx);
                    sum_b += luminance(pixels_b, idx);
                }
            }
            let mean_a = sum_a / n;
            let mean_b = sum_b / n;

            // Compute variances and covariance
            let mut var_a = 0.0;
            let mut var_b = 0.0;
            let mut cov_ab = 0.0;
            for dy in 0..BLOCK {
                for dx in 0..BLOCK {
                    let idx = (by * BLOCK + dy) * w + (bx * BLOCK + dx);
                    let da = luminance(pixels_a, idx) - mean_a;
                    let db = luminance(pixels_b, idx) - mean_b;
                    var_a += da * da;
                    var_b += db * db;
                    cov_ab += da * db;
                }
            }
            // Unbiased sample statistics (n - 1)
            let denom = n - 1.0;
            var_a /= denom;
            var_b /= denom;
            cov_ab /= denom;

            let numerator = (2.0 * mean_a * mean_b + C1) * (2.0 * cov_ab + C2);
            let denominator = (mean_a * mean_a + mean_b * mean_b + C1) * (var_a + var_b + C2);

            ssim_sum += numerator / denominator;
        }
    }

    ssim_sum / block_count as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssim_identical_uniform() {
        // 16×16 uniform gray — SSIM of identical images must be 1.0
        let pixels = vec![128u8; 16 * 16 * 4];
        let score = compute_ssim(&pixels, &pixels, 16, 16);
        assert!(
            (score - 1.0).abs() < 1e-10,
            "identical images should have SSIM ≈ 1.0, got {score}"
        );
    }

    #[test]
    fn ssim_identical_patterned() {
        // 16×16 with varying pixel values — confirms non-trivial variance case
        let mut pixels = vec![0u8; 16 * 16 * 4];
        for i in 0..(16 * 16) {
            let v = ((i * 17) % 256) as u8;
            pixels[i * 4] = v;
            pixels[i * 4 + 1] = v / 2;
            pixels[i * 4 + 2] = 255 - v;
            pixels[i * 4 + 3] = 255;
        }
        let score = compute_ssim(&pixels, &pixels, 16, 16);
        assert!(
            (score - 1.0).abs() < 1e-10,
            "identical patterned images should have SSIM ≈ 1.0, got {score}"
        );
    }

    #[test]
    fn ssim_completely_different() {
        // Uniform black vs uniform white — should be near zero
        let black = vec![0u8; 16 * 16 * 4];
        let white = vec![255u8; 16 * 16 * 4];
        let score = compute_ssim(&black, &white, 16, 16);
        assert!(
            score < 0.01,
            "black vs white should have very low SSIM, got {score}"
        );
    }

    #[test]
    fn ssim_slight_perturbation() {
        // Small noise should yield SSIM close to 1.0
        let mut base = vec![0u8; 32 * 32 * 4];
        for i in 0..(32 * 32) {
            let v = ((i * 7 + 50) % 200) as u8;
            base[i * 4] = v;
            base[i * 4 + 1] = v;
            base[i * 4 + 2] = v;
            base[i * 4 + 3] = 255;
        }
        let mut noisy = base.clone();
        // Perturb every 5th pixel by ±2
        for i in (0..32 * 32).step_by(5) {
            noisy[i * 4] = noisy[i * 4].saturating_add(2);
            noisy[i * 4 + 1] = noisy[i * 4 + 1].saturating_sub(1);
        }
        let score = compute_ssim(&base, &noisy, 32, 32);
        assert!(
            score > 0.98,
            "slightly perturbed images should have SSIM > 0.98, got {score}"
        );
    }

    #[test]
    fn ssim_moderate_noise() {
        // Moderate noise — SSIM should be clearly below 1 but above 0
        let mut base = vec![128u8; 32 * 32 * 4];
        for i in 0..(32 * 32) {
            base[i * 4 + 3] = 255;
        }
        let mut noisy = base.clone();
        for i in 0..(32 * 32) {
            let offset = ((i * 37) % 60) as u8;
            noisy[i * 4] = noisy[i * 4].wrapping_add(offset);
        }
        let score = compute_ssim(&base, &noisy, 32, 32);
        assert!(
            score > 0.3 && score < 0.99,
            "moderate noise should yield intermediate SSIM, got {score}"
        );
    }
}
