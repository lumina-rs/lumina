//! Golden image comparison utilities.
//!
//! This module provides functionality for comparing rendered output
//! against expected "golden" reference images.

use std::path::{Path, PathBuf};

/// The GPU that rendered a golden directory's baselines.
///
/// Stored beside them as [`BASELINE.toml`](Self::FILE_NAME) whenever
/// baselines are written, so a later comparison can tell whether it is
/// looking at the same rasterizer. Two GPUs anti-alias edges, dither blur,
/// and round blends differently by a few levels on a few pixels: noise on a
/// diff image, but a real mismatch. Recording the GPU turns "93 goldens
/// failed by 0.01%" into one clear message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineProvenance {
    /// `wgpu::AdapterInfo::name`, e.g. `NVIDIA GeForce RTX 5090`
    pub adapter: String,
    /// `wgpu::Backend`, e.g. `Vulkan` or `Metal`
    pub backend: String,
    /// `wgpu::AdapterInfo::driver`
    pub driver: String,
    /// `wgpu::AdapterInfo::driver_info`, typically the driver version
    pub driver_info: String,
}

impl BaselineProvenance {
    /// File written at the golden root.
    pub const FILE_NAME: &'static str = "BASELINE.toml";

    /// Provenance of the adapter a context renders on.
    pub fn of(info: &wgpu::AdapterInfo) -> Self {
        Self {
            adapter: info.name.clone(),
            backend: format!("{:?}", info.backend),
            driver: info.driver.clone(),
            driver_info: info.driver_info.clone(),
        }
    }

    /// Whether two records name the same rasterizer. Driver versions are
    /// deliberately not part of the identity: a driver update is the one
    /// kind of drift the goldens should surface, not hide.
    pub fn same_gpu(&self, other: &Self) -> bool {
        self.adapter == other.adapter && self.backend == other.backend
    }

    /// Path of the record under `root`.
    pub fn path(root: &Path) -> PathBuf {
        root.join(Self::FILE_NAME)
    }

    /// Reads the record under `root`, `None` when the baselines carry no
    /// provenance (written before records existed).
    pub fn load(root: &Path) -> Result<Option<Self>, GoldenTestError> {
        let path = Self::path(root);
        if !path.exists() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path)?;
        Self::parse(&text)
            .map(Some)
            .ok_or(GoldenTestError::InvalidProvenance(path))
    }

    /// Writes the record under `root`, creating the directory.
    pub fn save(&self, root: &Path) -> Result<(), GoldenTestError> {
        std::fs::create_dir_all(root)?;
        std::fs::write(Self::path(root), self.to_toml())?;
        Ok(())
    }

    /// The record as a flat TOML table of strings, written and read here
    /// without a TOML dependency: four `key = "value"` lines.
    fn to_toml(&self) -> String {
        let mut out = String::from(
            "# The GPU that rendered the baselines in this directory.\n\
             # Written by UPDATE_GOLDEN=1; compared before any pixels are.\n",
        );
        for (key, value) in [
            ("adapter", &self.adapter),
            ("backend", &self.backend),
            ("driver", &self.driver),
            ("driver_info", &self.driver_info),
        ] {
            let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
            out.push_str(&format!("{key} = \"{escaped}\"\n"));
        }
        out
    }

    fn parse(text: &str) -> Option<Self> {
        let mut fields = [None, None, None, None];
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = line.split_once('=')?;
            let value = value.trim();
            let value = value.strip_prefix('"')?.strip_suffix('"')?;
            let unescaped = value.replace("\\\"", "\"").replace("\\\\", "\\");
            let slot = match key.trim() {
                "adapter" => 0,
                "backend" => 1,
                "driver" => 2,
                "driver_info" => 3,
                _ => continue,
            };
            fields[slot] = Some(unescaped);
        }
        let [adapter, backend, driver, driver_info] = fields;
        Some(Self {
            adapter: adapter?,
            backend: backend?,
            driver: driver?,
            driver_info: driver_info?,
        })
    }
}

impl std::fmt::Display for BaselineProvenance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} ({}, {} {})",
            self.adapter, self.backend, self.driver, self.driver_info
        )
    }
}

/// Baselines and the current run disagree on the GPU.
///
/// `Debug` prints the same guidance as `Display`, so an `expect` on a golden
/// comparison tells the reader what to do instead of dumping fields.
#[derive(Clone, PartialEq, Eq)]
pub struct AdapterMismatch {
    /// Golden root whose record disagrees
    pub root: PathBuf,
    /// What rendered the baselines
    pub baseline: BaselineProvenance,
    /// What is rendering now
    pub current: BaselineProvenance,
}

impl std::fmt::Display for AdapterMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "baselines under {} were rendered on {}; this run renders on {}. \
             Render on the recorded GPU (LUMINA_ADAPTER=\"{}\"), regenerate on \
             this one (UPDATE_GOLDEN=1, and say so in the commit), or opt into \
             cross-rasterizer comparison (GOLDEN_MAX_DIFF_PERCENT=1)",
            self.root.display(),
            self.baseline,
            self.current,
            self.baseline.adapter
        )
    }
}

impl std::fmt::Debug for AdapterMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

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
    /// The baselines were rendered on a different GPU than this run, and
    /// cross-rasterizer comparison was not opted into
    AdapterMismatch(Box<AdapterMismatch>),
    /// The provenance record could not be parsed
    InvalidProvenance(PathBuf),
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
            Self::AdapterMismatch(m) => write!(f, "{m}"),
            Self::InvalidProvenance(path) => {
                write!(f, "unreadable baseline record: {}", path.display())
            }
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
///
/// Comparison is exact (within the per-channel tolerance) on the GPU that
/// rendered the baselines. On any other GPU it refuses with
/// [`GoldenTestError::AdapterMismatch`] unless cross-rasterizer mode is opted
/// into with a pixel budget ([`with_max_diff_fraction`](Self::with_max_diff_fraction),
/// `GOLDEN_MAX_DIFF_PERCENT`), in which case each golden matches when its
/// drift stays inside that budget — or, for blur-dominated baselines, inside a
/// mean-error budget ([`with_mean_error_budget`](Self::with_mean_error_budget)).
#[derive(Debug, Clone)]
pub struct GoldenTest {
    /// Root of the golden tree; the provenance record lives here
    root: PathBuf,
    /// Subdirectory under the root that names resolve in
    subdir: PathBuf,
    /// Per-channel tolerance for pixel comparison (0-255)
    tolerance: u8,
    /// Fraction of pixels allowed to differ while still matching (see
    /// [`with_max_diff_fraction`](Self::with_max_diff_fraction)).
    max_diff_fraction: f64,
    /// Mean channel error allowed instead of the pixel budget in
    /// cross-rasterizer mode (see [`with_mean_error_budget`](Self::with_mean_error_budget)).
    mean_error_budget: Option<f64>,
    /// Whether to (re)write golden images instead of comparing
    create_if_missing: bool,
    /// The GPU this run renders on, when known
    adapter: Option<BaselineProvenance>,
}

impl GoldenTest {
    /// Mean channel error (0–255 levels) that blur drift stays under across
    /// rasterizers. Measured Metal→Vulkan drift on the blur goldens averaged
    /// 1.0–2.5 levels; the one real defect found in the same sweep (a NaN
    /// painting a region's corners) averaged 5.7.
    pub const BLUR_MEAN_ERROR: f64 = 3.0;

    /// Creates a new golden test instance.
    ///
    /// # Arguments
    /// * `root` - Root directory of the golden PNG tree
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().to_path_buf(),
            subdir: PathBuf::new(),
            tolerance: 2,
            max_diff_fraction: 0.0,
            mean_error_budget: None,
            create_if_missing: false,
            adapter: None,
        }
    }

    /// [`new`](Self::new) configured from the environment the way every
    /// harness in this repository does: `UPDATE_GOLDEN=1` rewrites baselines,
    /// `GOLDEN_MAX_DIFF_PERCENT=<n>` opts into cross-rasterizer comparison
    /// with an `n`% pixel budget.
    pub fn from_env(root: impl AsRef<Path>) -> Self {
        let budget = std::env::var("GOLDEN_MAX_DIFF_PERCENT")
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .unwrap_or(0.0);
        Self::new(root)
            .with_create_if_missing(update_golden_requested())
            .with_max_diff_fraction(budget / 100.0)
    }

    /// Resolves names under `root/subdir` while keeping the provenance
    /// record at the root, so one record covers the whole tree.
    pub fn with_subdir(mut self, subdir: impl AsRef<Path>) -> Self {
        self.subdir = subdir.as_ref().to_path_buf();
        self
    }

    /// Records the GPU this run renders on, enabling the provenance check
    /// and letting `UPDATE_GOLDEN` write the record.
    pub fn with_adapter(mut self, info: &wgpu::AdapterInfo) -> Self {
        self.adapter = Some(BaselineProvenance::of(info));
        self
    }

    /// For blur-dominated baselines: in cross-rasterizer mode, match on mean
    /// channel error at or under `levels` instead of the pixel budget.
    ///
    /// Blur dither differs by a level or two across most of a blurred
    /// region, so a pixel budget loose enough to pass it would also pass a
    /// real defect confined to a few percent of the image; the mean tells
    /// the two apart. Exact comparison on the recorded GPU is unaffected.
    pub fn with_mean_error_budget(mut self, levels: f64) -> Self {
        self.mean_error_budget = Some(levels.max(0.0));
        self
    }

    /// Whether comparison runs in cross-rasterizer mode.
    pub fn cross_rasterizer(&self) -> bool {
        self.max_diff_fraction > 0.0
    }

    /// Root of the golden tree.
    pub fn root(&self) -> &Path {
        &self.root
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
        self.root.join(&self.subdir).join(format!("{}.png", name))
    }

    /// Returns the path for a diff image file.
    pub fn diff_path(&self, name: &str) -> PathBuf {
        self.root
            .join(&self.subdir)
            .join(format!("{}_diff.png", name))
    }

    /// Returns the path for an actual (rendered) image file.
    pub fn actual_path(&self, name: &str) -> PathBuf {
        self.root
            .join(&self.subdir)
            .join(format!("{}_actual.png", name))
    }

    /// Writes the golden and, when the GPU is known, the provenance record.
    fn write_baseline(
        &self,
        golden_path: &Path,
        rendered: &[u8],
        width: u32,
        height: u32,
    ) -> Result<ComparisonResult, GoldenTestError> {
        self.save_image(golden_path, rendered, width, height)?;
        if let Some(adapter) = &self.adapter {
            adapter.save(&self.root)?;
        }
        Ok(ComparisonResult {
            matches: true,
            mean_error: 0.0,
            max_error: 0,
            differing_pixels: 0,
            total_pixels: (width * height) as usize,
        })
    }

    /// Refuses to compare against baselines from another GPU unless
    /// cross-rasterizer mode is on. Baselines without a record predate
    /// provenance and are compared as before.
    fn check_provenance(&self) -> Result<(), GoldenTestError> {
        let Some(current) = &self.adapter else {
            return Ok(());
        };
        match BaselineProvenance::load(&self.root)? {
            Some(baseline) if !baseline.same_gpu(current) && !self.cross_rasterizer() => Err(
                GoldenTestError::AdapterMismatch(Box::new(AdapterMismatch {
                    root: self.root.clone(),
                    baseline,
                    current: current.clone(),
                })),
            ),
            _ => Ok(()),
        }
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

        // UPDATE_GOLDEN mode writes (or creates) the baseline instead of comparing
        if self.create_if_missing {
            return self.write_baseline(&golden_path, rendered, width, height);
        }
        if !golden_path.exists() {
            return Err(GoldenTestError::GoldenNotFound(golden_path));
        }
        self.check_provenance()?;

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

        // Exact on the recorded GPU; in cross-rasterizer mode, the pixel
        // budget or (for blur) the mean-error budget.
        let matches = match (self.cross_rasterizer(), self.mean_error_budget) {
            (false, _) => differing_pixels == 0,
            (true, Some(budget)) => mean_error <= budget,
            (true, None) => {
                let allowed = (self.max_diff_fraction * total_pixels as f64).floor() as usize;
                differing_pixels <= allowed
            }
        };
        ComparisonResult {
            matches,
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

/// Whether the environment asks for baselines to be rewritten rather than
/// compared: `UPDATE_GOLDEN=1` or `UPDATE_GOLDEN=true`, case-insensitive.
///
/// Every golden harness in the workspace routes through this one definition.
/// Two of them is how the name and the accepted values drifted apart once
/// already. Anything else — `0`, an empty value, a stale `export UPDATE_GOLDEN=`
/// left in a shell profile — compares, because a run that silently overwrites
/// every baseline is indistinguishable from a run where nothing regressed.
pub fn update_golden_requested() -> bool {
    update_requested_from(std::env::var("UPDATE_GOLDEN").ok().as_deref())
}

/// The decision in [`update_golden_requested`], separated from the environment
/// read so it is testable — `std::env::set_var` is `unsafe` in edition 2024.
fn update_requested_from(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        let value = value.trim();
        value == "1" || value.eq_ignore_ascii_case("true")
    })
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

    fn info(name: &str, backend: wgpu::Backend) -> wgpu::AdapterInfo {
        wgpu::AdapterInfo {
            name: name.to_owned(),
            vendor: 0,
            device: 0,
            device_type: wgpu::DeviceType::DiscreteGpu,
            device_pci_bus_id: String::new(),
            driver: "drv".to_owned(),
            driver_info: "1.0".to_owned(),
            backend,
            subgroup_min_size: 0,
            subgroup_max_size: 0,
            transient_saves_memory: Some(false),
            limit_bucket: None,
        }
    }

    /// A fresh, empty golden root for one test.
    fn scratch_root(test: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("lumina-golden-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch root");
        root
    }

    fn gray(level: u8) -> Vec<u8> {
        vec![level; 4 * 4 * 4]
    }

    #[test]
    fn provenance_round_trips_through_toml_with_escapes() {
        let record = BaselineProvenance {
            adapter: r#"Odd "GPU" \ name"#.to_owned(),
            backend: "Vulkan".to_owned(),
            driver: "radv".to_owned(),
            driver_info: "Mesa 26.2.2".to_owned(),
        };
        let root = scratch_root("provenance_roundtrip");
        record.save(&root).expect("save");
        let text = std::fs::read_to_string(BaselineProvenance::path(&root)).expect("read");
        assert!(
            text.lines().take(2).all(|l| l.starts_with('#')),
            "record carries its explanation:\n{text}"
        );
        assert_eq!(BaselineProvenance::load(&root).expect("load"), Some(record));
    }

    #[test]
    fn missing_provenance_reads_as_none_and_garbage_is_an_error() {
        let root = scratch_root("provenance_missing");
        assert_eq!(BaselineProvenance::load(&root).expect("load"), None);
        std::fs::write(BaselineProvenance::path(&root), "adapter = unquoted\n").expect("write");
        assert!(matches!(
            BaselineProvenance::load(&root),
            Err(GoldenTestError::InvalidProvenance(_))
        ));
    }

    #[test]
    fn same_gpu_ignores_driver_version() {
        let a = BaselineProvenance::of(&info("GPU", wgpu::Backend::Vulkan));
        let mut b = a.clone();
        b.driver_info = "2.0".to_owned();
        assert!(a.same_gpu(&b));
        b.backend = "Gl".to_owned();
        assert!(!a.same_gpu(&b));
    }

    #[test]
    fn update_writes_the_baseline_and_its_provenance() {
        let root = scratch_root("update_writes_record");
        let golden = GoldenTest::new(&root)
            .with_create_if_missing(true)
            .with_subdir("shapes")
            .with_adapter(&info("GPU A", wgpu::Backend::Vulkan));
        let result = golden.compare("box", &gray(100), 4, 4).expect("compare");
        assert!(result.matches);
        assert!(
            root.join("shapes/box.png").exists(),
            "golden lands under the subdir"
        );
        assert_eq!(
            BaselineProvenance::load(&root).expect("load"),
            Some(BaselineProvenance::of(&info(
                "GPU A",
                wgpu::Backend::Vulkan
            ))),
            "record lands at the root"
        );
    }

    #[test]
    fn another_gpu_is_refused_before_pixels_are_compared() {
        let root = scratch_root("refuse_other_gpu");
        GoldenTest::new(&root)
            .with_create_if_missing(true)
            .with_adapter(&info("GPU A", wgpu::Backend::Vulkan))
            .compare("box", &gray(100), 4, 4)
            .expect("write");

        // Identical pixels, different GPU: still refused in strict mode.
        let other = GoldenTest::new(&root).with_adapter(&info("GPU B", wgpu::Backend::Metal));
        match other.compare("box", &gray(100), 4, 4) {
            Err(GoldenTestError::AdapterMismatch(m)) => {
                assert_eq!(m.baseline.adapter, "GPU A");
                assert_eq!(m.current.adapter, "GPU B");
                // What an `expect` on the comparison prints: the guidance.
                let shown = format!("{m:?}");
                assert!(shown.contains("LUMINA_ADAPTER=\"GPU A\""), "{shown}");
                assert!(shown.contains("GOLDEN_MAX_DIFF_PERCENT"), "{shown}");
            }
            other => panic!("expected AdapterMismatch, got {other:?}"),
        }
        assert!(
            !root.join("box_actual.png").exists(),
            "no pixel comparison ran"
        );

        // The same GPU, and an unpinned run, compare normally.
        let same = GoldenTest::new(&root).with_adapter(&info("GPU A", wgpu::Backend::Vulkan));
        assert!(
            same.compare("box", &gray(100), 4, 4)
                .expect("compare")
                .matches
        );
        assert!(
            GoldenTest::new(&root)
                .compare("box", &gray(100), 4, 4)
                .expect("compare")
                .matches
        );
    }

    #[test]
    fn cross_rasterizer_mode_compares_another_gpu_within_its_budget() {
        let root = scratch_root("cross_rasterizer_budget");
        GoldenTest::new(&root)
            .with_create_if_missing(true)
            .with_adapter(&info("GPU A", wgpu::Backend::Vulkan))
            .compare("box", &gray(100), 4, 4)
            .expect("write");
        let mut drifted = gray(100);
        drifted[0] = 110; // one pixel of 16 = 6.25%

        let budgeted = GoldenTest::new(&root)
            .with_adapter(&info("GPU B", wgpu::Backend::Metal))
            .with_max_diff_fraction(0.10);
        assert!(
            budgeted
                .compare("box", &drifted, 4, 4)
                .expect("compare")
                .matches
        );

        let tight = GoldenTest::new(&root)
            .with_adapter(&info("GPU B", wgpu::Backend::Metal))
            .with_max_diff_fraction(0.01);
        assert!(
            !tight
                .compare("box", &drifted, 4, 4)
                .expect("compare")
                .matches
        );
    }

    #[test]
    fn mean_error_budget_applies_only_in_cross_rasterizer_mode() {
        // Every pixel one level off: 100% over the pixel budget, mean 1.0.
        let expected = gray(100);
        let grain = gray(103);
        let strict =
            GoldenTest::new("/tmp/unused").with_mean_error_budget(GoldenTest::BLUR_MEAN_ERROR);
        assert!(!strict.compare_pixels(&expected, &grain, 4, 4).matches);

        let cross = strict.clone().with_max_diff_fraction(0.01);
        assert!(cross.compare_pixels(&expected, &grain, 4, 4).matches);

        // A defect: a quarter of the image off by 40 levels, mean 10.
        let mut defect = gray(100);
        for p in 0..4 {
            for c in 0..4 {
                defect[p * 4 + c] = 140;
            }
        }
        assert!(!cross.compare_pixels(&expected, &defect, 4, 4).matches);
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

    /// Only an explicit opt-in rewrites baselines. `0`, an empty value, or a
    /// stale `export UPDATE_GOLDEN=` must compare — silently overwriting every
    /// baseline looks exactly like a run where nothing regressed.
    #[test]
    fn update_is_requested_only_by_an_explicit_opt_in() {
        assert!(update_requested_from(Some("1")));
        assert!(update_requested_from(Some("true")));
        assert!(update_requested_from(Some("TRUE")));
        assert!(update_requested_from(Some(" 1 ")));

        assert!(!update_requested_from(None));
        assert!(!update_requested_from(Some("")));
        assert!(!update_requested_from(Some("0")));
        assert!(!update_requested_from(Some("false")));
        assert!(!update_requested_from(Some("yes")));
    }
}
