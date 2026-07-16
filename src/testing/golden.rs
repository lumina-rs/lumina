//! Golden image comparison utilities.
//!
//! This module provides functionality for comparing rendered output
//! against expected "golden" reference images.

use std::path::{Path, PathBuf};

/// Result of comparing two images.
#[derive(Debug, Clone)]
pub struct ComparisonResult {
    /// Whether images match within tolerance
    pub matches: bool,
    /// Per-pixel mean absolute error (0.0-255.0)
    pub mean_error: f64,
    /// Maximum pixel difference found
    pub max_error: u8,
    /// Number of pixels that differ beyond tolerance
    pub differing_pixels: usize,
    /// Total number of pixels compared
    pub total_pixels: usize,
}

impl ComparisonResult {
    /// Returns the percentage of differing pixels.
    pub fn diff_percentage(&self) -> f64 {
        if self.total_pixels == 0 {
            0.0
        } else {
            (self.differing_pixels as f64 / self.total_pixels as f64) * 100.0
        }
    }
}

/// Errors that can occur during golden testing.
#[derive(Debug)]
pub enum GoldenTestError {
    /// Golden image file not found
    GoldenNotFound(PathBuf),
    /// Image dimensions don't match
    DimensionMismatch {
        /// Expected width
        expected_w: u32,
        /// Expected height
        expected_h: u32,
        /// Actual width
        actual_w: u32,
        /// Actual height
        actual_h: u32,
    },
    /// I/O error
    Io(std::io::Error),
    /// Image decode/encode error
    ImageError(String),
}

impl std::fmt::Display for GoldenTestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::GoldenNotFound(path) => write!(f, "golden image not found: {}", path.display()),
            Self::DimensionMismatch {
                expected_w,
                expected_h,
                actual_w,
                actual_h,
            } => write!(
                f,
                "dimension mismatch: expected {}x{}, got {}x{}",
                expected_w, expected_h, actual_w, actual_h
            ),
            Self::Io(e) => write!(f, "I/O error: {}", e),
            Self::ImageError(e) => write!(f, "image error: {}", e),
        }
    }
}

impl std::error::Error for GoldenTestError {}

impl From<std::io::Error> for GoldenTestError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Golden image test utility.
///
/// Compares rendered output against expected reference images.
pub struct GoldenTest {
    /// Directory containing golden images
    golden_dir: PathBuf,
    /// Per-channel tolerance for pixel comparison (0-255)
    tolerance: u8,
    /// Fraction of pixels allowed to differ while still matching (see
    /// [`with_max_diff_fraction`](Self::with_max_diff_fraction)).
    max_diff_fraction: f64,
    /// Whether to update golden images when they don't exist
    create_if_missing: bool,
}

impl GoldenTest {
    /// Creates a new golden test instance.
    ///
    /// # Arguments
    /// * `golden_dir` - Directory containing golden PNG files
    pub fn new(golden_dir: impl AsRef<Path>) -> Self {
        Self {
            golden_dir: golden_dir.as_ref().to_path_buf(),
            tolerance: 2,
            max_diff_fraction: 0.0,
            create_if_missing: false,
        }
    }

    /// Sets the per-channel tolerance for pixel comparison.
    ///
    /// Default is 2 (allows for minor rounding differences).
    pub fn with_tolerance(mut self, tolerance: u8) -> Self {
        self.tolerance = tolerance;
        self
    }

    /// Sets the fraction of pixels allowed to differ (beyond the per-channel
    /// tolerance) while still counting as a match.
    ///
    /// Default is `0.0` — every pixel must match. Non-zero budgets exist for
    /// comparing against baselines rendered by a *different* rasterizer
    /// (CI's llvmpipe vs a developer GPU), where anti-aliased edges shift by
    /// sub-perceptual amounts on a small fraction of pixels. Real
    /// regressions — layout shifts, color changes, missing elements — move
    /// orders of magnitude more pixels than rasterizer noise.
    pub fn with_max_diff_fraction(mut self, fraction: f64) -> Self {
        self.max_diff_fraction = fraction.clamp(0.0, 1.0);
        self
    }

    /// Sets whether to create golden images when they don't exist.
    ///
    /// Useful for initial test setup.
    pub fn with_create_if_missing(mut self, create: bool) -> Self {
        self.create_if_missing = create;
        self
    }

    /// Returns the path to a golden image file.
    pub fn golden_path(&self, name: &str) -> PathBuf {
        self.golden_dir.join(format!("{}.png", name))
    }

    /// Returns the path for a diff image file.
    pub fn diff_path(&self, name: &str) -> PathBuf {
        self.golden_dir.join(format!("{}_diff.png", name))
    }

    /// Returns the path for an actual (rendered) image file.
    pub fn actual_path(&self, name: &str) -> PathBuf {
        self.golden_dir.join(format!("{}_actual.png", name))
    }

    /// Compares rendered pixels against the named golden image.
    ///
    /// # Arguments
    /// * `name` - Name of the test (used to find `{name}.png`)
    /// * `rendered` - RGBA pixel data from rendering
    /// * `width` - Image width
    /// * `height` - Image height
    pub fn compare(
        &self,
        name: &str,
        rendered: &[u8],
        width: u32,
        height: u32,
    ) -> Result<ComparisonResult, GoldenTestError> {
        let golden_path = self.golden_path(name);

        // Check if golden exists
        if !golden_path.exists() {
            if self.create_if_missing {
                // Save as new golden
                self.save_image(&golden_path, rendered, width, height)?;
                return Ok(ComparisonResult {
                    matches: true,
                    mean_error: 0.0,
                    max_error: 0,
                    differing_pixels: 0,
                    total_pixels: (width * height) as usize,
                });
            }
            return Err(GoldenTestError::GoldenNotFound(golden_path));
        }

        // UPDATE_GOLDEN mode: overwrite existing golden with new render
        if self.create_if_missing {
            self.save_image(&golden_path, rendered, width, height)?;
            return Ok(ComparisonResult {
                matches: true,
                mean_error: 0.0,
                max_error: 0,
                differing_pixels: 0,
                total_pixels: (width * height) as usize,
            });
        }

        // Load golden image
        let golden_img = image::open(&golden_path)
            .map_err(|e| GoldenTestError::ImageError(e.to_string()))?
            .to_rgba8();

        // Check dimensions
        if golden_img.width() != width || golden_img.height() != height {
            return Err(GoldenTestError::DimensionMismatch {
                expected_w: golden_img.width(),
                expected_h: golden_img.height(),
                actual_w: width,
                actual_h: height,
            });
        }

        // Compare pixels
        let golden_pixels = golden_img.as_raw();
        let result = self.compare_pixels(golden_pixels, rendered, width, height);

        // Save actual and diff if mismatch
        if !result.matches {
            let actual_path = self.actual_path(name);
            self.save_image(&actual_path, rendered, width, height)?;

            let diff_path = self.diff_path(name);
            self.save_diff_image(&diff_path, golden_pixels, rendered, width, height)?;
        }

        Ok(result)
    }

    /// Compares two pixel buffers and returns the result.
    fn compare_pixels(
        &self,
        expected: &[u8],
        actual: &[u8],
        width: u32,
        height: u32,
    ) -> ComparisonResult {
        let total_pixels = (width * height) as usize;
        let mut differing_pixels = 0usize;
        let mut total_error = 0u64;
        let mut max_error = 0u8;

        for i in 0..total_pixels {
            let base = i * 4;
            let mut pixel_differs = false;

            for c in 0..4 {
                let e = expected[base + c];
                let a = actual[base + c];
                let diff = (e as i16 - a as i16).unsigned_abs() as u8;

                if diff > self.tolerance {
                    pixel_differs = true;
                }

                total_error += diff as u64;
                max_error = max_error.max(diff);
            }

            if pixel_differs {
                differing_pixels += 1;
            }
        }

        let mean_error = if total_pixels > 0 {
            total_error as f64 / (total_pixels * 4) as f64
        } else {
            0.0
        };

        let allowed = (self.max_diff_fraction * total_pixels as f64).floor() as usize;
        ComparisonResult {
            matches: differing_pixels <= allowed,
            mean_error,
            max_error,
            differing_pixels,
            total_pixels,
        }
    }

    /// Saves RGBA pixels to a PNG file.
    fn save_image(
        &self,
        path: &Path,
        pixels: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(), GoldenTestError> {
        // Ensure directory exists
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let img = image::RgbaImage::from_raw(width, height, pixels.to_vec())
            .ok_or_else(|| GoldenTestError::ImageError("failed to create image buffer".into()))?;

        img.save(path)
            .map_err(|e| GoldenTestError::ImageError(e.to_string()))?;

        Ok(())
    }

    /// Saves a diff visualization showing pixel differences.
    fn save_diff_image(
        &self,
        path: &Path,
        expected: &[u8],
        actual: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(), GoldenTestError> {
        let mut diff_pixels = vec![0u8; (width * height * 4) as usize];

        for i in 0..(width * height) as usize {
            let base = i * 4;
            let mut has_diff = false;

            for c in 0..3 {
                // RGB channels
                let e = expected[base + c];
                let a = actual[base + c];
                let diff = (e as i16 - a as i16).unsigned_abs() as u8;

                if diff > self.tolerance {
                    has_diff = true;
                }

                // Amplify difference for visibility
                diff_pixels[base + c] = diff.saturating_mul(4);
            }

            // Set alpha and highlight differing pixels in red
            if has_diff {
                diff_pixels[base] = 255; // Red channel
                diff_pixels[base + 1] = diff_pixels[base + 1].min(100);
                diff_pixels[base + 2] = diff_pixels[base + 2].min(100);
            }
            diff_pixels[base + 3] = 255; // Full alpha
        }

        self.save_image(path, &diff_pixels, width, height)
    }

    /// Saves rendered pixels as a new golden image.
    ///
    /// Use this to update golden images when intentional changes are made.
    pub fn update_golden(
        &self,
        name: &str,
        pixels: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(), GoldenTestError> {
        let path = self.golden_path(name);
        self.save_image(&path, pixels, width, height)
    }
}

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
    fn identical_images_match() {
        let golden = GoldenTest::new("/tmp/test_golden");
        let pixels = vec![128u8; 4 * 4 * 4]; // 4x4 gray image

        let result = golden.compare_pixels(&pixels, &pixels, 4, 4);

        assert!(result.matches);
        assert_eq!(result.mean_error, 0.0);
        assert_eq!(result.max_error, 0);
        assert_eq!(result.differing_pixels, 0);
    }

    #[test]
    fn diff_budget_absorbs_scattered_pixels() {
        // 1 differing pixel out of 16 = 6.25%; a 10% budget matches, the
        // default zero budget does not.
        let expected = vec![100u8; 4 * 4 * 4];
        let mut actual = expected.clone();
        actual[0] = 200;

        let strict = GoldenTest::new("/tmp/test_golden");
        assert!(!strict.compare_pixels(&expected, &actual, 4, 4).matches);

        let budgeted = GoldenTest::new("/tmp/test_golden").with_max_diff_fraction(0.10);
        let result = budgeted.compare_pixels(&expected, &actual, 4, 4);
        assert!(result.matches);
        // The result still reports the truth about the difference.
        assert_eq!(result.differing_pixels, 1);
    }

    #[test]
    fn diff_budget_does_not_hide_real_regressions() {
        // A quarter of the image changed — far beyond any rasterizer noise.
        let expected = vec![100u8; 4 * 4 * 4];
        let mut actual = expected.clone();
        for p in 0..4 {
            actual[p * 4] = 200;
        }
        let budgeted = GoldenTest::new("/tmp/test_golden").with_max_diff_fraction(0.10);
        assert!(!budgeted.compare_pixels(&expected, &actual, 4, 4).matches);
    }

    #[test]
    fn small_differences_within_tolerance() {
        let golden = GoldenTest::new("/tmp/test_golden").with_tolerance(5);

        let expected = vec![100u8; 4 * 4 * 4];
        let mut actual = expected.clone();
        actual[0] = 103; // Diff of 3, within tolerance

        let result = golden.compare_pixels(&expected, &actual, 4, 4);

        assert!(result.matches);
        assert_eq!(result.differing_pixels, 0);
    }

    #[test]
    fn large_differences_detected() {
        let golden = GoldenTest::new("/tmp/test_golden").with_tolerance(2);

        let expected = vec![100u8; 4 * 4 * 4];
        let mut actual = expected.clone();
        actual[0] = 150; // Diff of 50, exceeds tolerance

        let result = golden.compare_pixels(&expected, &actual, 4, 4);

        assert!(!result.matches);
        assert_eq!(result.differing_pixels, 1);
        assert_eq!(result.max_error, 50);
    }

    #[test]
    fn diff_percentage_calculation() {
        let result = ComparisonResult {
            matches: false,
            mean_error: 5.0,
            max_error: 50,
            differing_pixels: 25,
            total_pixels: 100,
        };

        assert!((result.diff_percentage() - 25.0).abs() < 0.001);
    }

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
