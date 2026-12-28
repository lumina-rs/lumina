//! Scores rendered frames against reference frames in CIEDE2000 and writes
//! the fit report.
//!
//! A [`Frame`] is a linear-light-agnostic sRGB-encoded float image, so an
//! 8-bit render and a 16-bit reference meet in one type. The comparison
//! runs over a [`PixelRect`] — usually the element plus a margin for its
//! shadow — and reports the mean, 95th percentile and maximum ΔE₀₀, the
//! numbers the plan's budget is stated in.

use std::fmt::{self, Write as _};

use crate::math::{Lab, ciede2000};
use crate::testing::probe::ProbeImage;
use crate::testing::probe_render::PixelRect;

/// An sRGB-encoded RGB float image, components in `0.0..=1.0`.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Row-major RGB triples, `width * height` long.
    pub rgb: Vec<[f32; 3]>,
}

impl Frame {
    /// Builds a frame from 8-bit RGBA bytes.
    pub fn from_rgba8(width: u32, height: u32, rgba: &[u8]) -> Option<Self> {
        Self::from_rgba(width, height, rgba, |c| f32::from(c) / 255.0)
    }

    /// Builds a frame from 16-bit RGBA samples.
    pub fn from_rgba16(width: u32, height: u32, rgba: &[u16]) -> Option<Self> {
        Self::from_rgba(width, height, rgba, |c| f32::from(c) / 65535.0)
    }

    fn from_rgba<T: Copy>(
        width: u32,
        height: u32,
        rgba: &[T],
        decode: impl Fn(T) -> f32,
    ) -> Option<Self> {
        let pixels = (width as usize).checked_mul(height as usize)?;
        if rgba.len() != pixels.checked_mul(4)? {
            return None;
        }
        let rgb = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&[r, g, b, _]| [decode(r), decode(g), decode(b)])
            .collect();
        Some(Self { width, height, rgb })
    }

    /// The CIELAB value of pixel `(x, y)`, or `None` outside the frame.
    pub fn lab(&self, x: u32, y: u32) -> Option<Lab> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let [r, g, b] = *self.rgb.get((y * self.width + x) as usize)?;
        Some(Lab::from_srgb(r, g, b))
    }
}

impl From<&ProbeImage> for Frame {
    fn from(image: &ProbeImage) -> Self {
        // A ProbeImage's buffer is `width * height * 4` by construction.
        Self::from_rgba8(image.width, image.height, &image.rgba).unwrap_or(Self {
            width: 0,
            height: 0,
            rgb: Vec::new(),
        })
    }
}

/// Colour-difference statistics over one region.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FitStats {
    /// Mean ΔE₀₀.
    pub mean: f32,
    /// 95th-percentile ΔE₀₀.
    pub p95: f32,
    /// Maximum ΔE₀₀.
    pub max: f32,
    /// Pixels compared.
    pub samples: usize,
}

/// Why two frames could not be compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FitError {
    /// The frames differ in size.
    #[error(
        "reference is {reference_width}x{reference_height}, render is {render_width}x{render_height}"
    )]
    SizeMismatch {
        /// Reference width.
        reference_width: u32,
        /// Reference height.
        reference_height: u32,
        /// Rendered width.
        render_width: u32,
        /// Rendered height.
        render_height: u32,
    },
    /// The region lies outside the frames or is empty.
    #[error("region {0:?} is empty or outside the frame")]
    EmptyRegion(PixelRect),
}

/// Compares `render` to `reference` over `region`.
pub fn compare_region(
    reference: &Frame,
    render: &Frame,
    region: PixelRect,
) -> Result<FitStats, FitError> {
    compare_region_excluding(reference, render, region, |_, _| false)
}

/// [`compare_region`] with pixels for which `excluded` is true left out of
/// the statistics: ink the reference carries that the render does not,
/// such as a label's text.
pub fn compare_region_excluding(
    reference: &Frame,
    render: &Frame,
    region: PixelRect,
    excluded: impl Fn(u32, u32) -> bool,
) -> Result<FitStats, FitError> {
    if (reference.width, reference.height) != (render.width, render.height) {
        return Err(FitError::SizeMismatch {
            reference_width: reference.width,
            reference_height: reference.height,
            render_width: render.width,
            render_height: render.height,
        });
    }
    let x1 = region.x.saturating_add(region.width).min(reference.width);
    let y1 = region.y.saturating_add(region.height).min(reference.height);
    if region.x >= x1 || region.y >= y1 {
        return Err(FitError::EmptyRegion(region));
    }
    let mut diffs = Vec::with_capacity(((x1 - region.x) * (y1 - region.y)) as usize);
    for y in region.y..y1 {
        for x in region.x..x1 {
            if excluded(x, y) {
                continue;
            }
            if let (Some(a), Some(b)) = (reference.lab(x, y), render.lab(x, y)) {
                diffs.push(ciede2000(a, b));
            }
        }
    }
    Ok(stats(diffs))
}

fn stats(mut diffs: Vec<f32>) -> FitStats {
    let samples = diffs.len();
    if samples == 0 {
        return FitStats {
            mean: 0.0,
            p95: 0.0,
            max: 0.0,
            samples,
        };
    }
    diffs.sort_by(f32::total_cmp);
    let mean = diffs.iter().map(|&d| f64::from(d)).sum::<f64>() / samples as f64;
    // Nearest-rank percentile: the smallest value at or above 95 % of samples.
    let rank = ((samples as f64 * 0.95).ceil() as usize).clamp(1, samples);
    FitStats {
        mean: mean as f32,
        p95: diffs[rank - 1],
        max: diffs[samples - 1],
        samples,
    }
}

/// One line of the fit report.
#[derive(Debug, Clone, PartialEq)]
pub struct FitRow {
    /// Preset and appearance being scored.
    pub preset: String,
    /// The probe, as `Probe::to_string()`.
    pub probe: String,
    /// Reference file or capture id.
    pub reference: String,
    /// The score, or why it could not be computed.
    pub result: Result<FitStats, String>,
}

/// The fit report: every scored capture plus per-preset summaries.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FitReport {
    /// Free-form header lines: GPU, reference set, date.
    pub header: Vec<String>,
    /// Rows in the order they were scored.
    pub rows: Vec<FitRow>,
}

impl FitReport {
    /// Adds a row.
    pub fn push(&mut self, row: FitRow) {
        self.rows.push(row);
    }

    /// Mean of the row means and the worst p95, per preset, so a preset's
    /// budget can be read from one line.
    pub fn summaries(&self) -> Vec<(String, FitStats)> {
        let mut out: Vec<(String, FitStats)> = Vec::new();
        for row in &self.rows {
            let Ok(s) = row.result else { continue };
            match out.iter_mut().find(|(p, _)| *p == row.preset) {
                Some((_, acc)) => {
                    let n = acc.samples as f32;
                    acc.mean = (acc.mean * n + s.mean) / (n + 1.0);
                    acc.p95 = acc.p95.max(s.p95);
                    acc.max = acc.max.max(s.max);
                    acc.samples += 1;
                }
                None => out.push((row.preset.clone(), FitStats { samples: 1, ..s })),
            }
        }
        out
    }
}

impl fmt::Display for FitReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "# Glass fit report")?;
        writeln!(f)?;
        for line in &self.header {
            writeln!(f, "{line}")?;
        }
        writeln!(f)?;
        writeln!(
            f,
            "## Per preset (mean of means, worst p95, worst max, over N captures)"
        )?;
        writeln!(f)?;
        writeln!(f, "| preset | mean ΔE₀₀ | p95 | max | captures |")?;
        writeln!(f, "|---|---:|---:|---:|---:|")?;
        for (preset, s) in self.summaries() {
            writeln!(
                f,
                "| {preset} | {:.2} | {:.2} | {:.2} | {} |",
                s.mean, s.p95, s.max, s.samples
            )?;
        }
        writeln!(f)?;
        writeln!(f, "## Per capture")?;
        writeln!(f)?;
        writeln!(
            f,
            "| preset | probe | reference | mean ΔE₀₀ | p95 | max | pixels |"
        )?;
        writeln!(f, "|---|---|---|---:|---:|---:|---:|")?;
        for row in &self.rows {
            let mut cells = String::new();
            match &row.result {
                Ok(s) => write!(
                    cells,
                    "{:.2} | {:.2} | {:.2} | {}",
                    s.mean, s.p95, s.max, s.samples
                )?,
                Err(e) => write!(cells, "error: {e} | | | ")?,
            }
            writeln!(
                f,
                "| {} | {} | {} | {cells} |",
                row.preset, row.probe, row.reference
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u32, height: u32, rgb: [f32; 3]) -> Frame {
        Frame {
            width,
            height,
            rgb: vec![rgb; (width * height) as usize],
        }
    }

    fn region(x: u32, y: u32, width: u32, height: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn identical_frames_score_zero() {
        let a = solid(8, 8, [0.5, 0.2, 0.7]);
        let s = compare_region(&a, &a, region(0, 0, 8, 8)).unwrap();
        assert_eq!(s.samples, 64);
        assert_eq!((s.mean, s.p95, s.max), (0.0, 0.0, 0.0));
    }

    #[test]
    fn region_is_clipped_and_stats_track_the_outlier() {
        let reference = solid(10, 10, [0.5; 3]);
        let mut render = reference.clone();
        render.rgb[0] = [1.0, 0.0, 0.0];
        let s = compare_region(&reference, &render, region(0, 0, 100, 100)).unwrap();
        assert_eq!(s.samples, 100);
        assert!(s.max > 30.0, "{s:?}");
        assert_eq!(s.p95, 0.0, "one outlier in a hundred sits above p95");
        assert!((s.mean - s.max / 100.0).abs() < 1e-3, "{s:?}");

        let inner = compare_region(&reference, &render, region(1, 1, 5, 5)).unwrap();
        assert_eq!(inner.samples, 25);
        assert_eq!(inner.max, 0.0);
    }

    #[test]
    fn size_and_empty_region_are_errors() {
        let a = solid(4, 4, [0.0; 3]);
        let b = solid(5, 4, [0.0; 3]);
        assert!(matches!(
            compare_region(&a, &b, region(0, 0, 4, 4)),
            Err(FitError::SizeMismatch { .. })
        ));
        assert!(matches!(
            compare_region(&a, &a, region(4, 0, 4, 4)),
            Err(FitError::EmptyRegion(_))
        ));
        assert!(matches!(
            compare_region(&a, &a, region(0, 0, 0, 4)),
            Err(FitError::EmptyRegion(_))
        ));
    }

    #[test]
    fn frames_decode_8_and_16_bit_alike() {
        let eight = Frame::from_rgba8(1, 1, &[255, 128, 0, 255]).unwrap();
        let sixteen = Frame::from_rgba16(1, 1, &[65535, 32896, 0, 65535]).unwrap();
        for c in 0..3 {
            assert!((eight.rgb[0][c] - sixteen.rgb[0][c]).abs() < 1e-3);
        }
        assert!(Frame::from_rgba8(2, 2, &[0; 4]).is_none());
        let image = ProbeImage {
            width: 1,
            height: 1,
            rgba: vec![0, 0, 0, 255],
        };
        assert_eq!(Frame::from(&image).rgb, vec![[0.0; 3]]);
    }

    #[test]
    fn report_summarises_per_preset_and_renders() {
        let mut report = FitReport::default();
        report.header.push("gpu: test".into());
        let ok = |mean, p95, max| {
            Ok(FitStats {
                mean,
                p95,
                max,
                samples: 10,
            })
        };
        report.push(FitRow {
            preset: "regular/light".into(),
            probe: "p1".into(),
            reference: "a.png".into(),
            result: ok(2.0, 4.0, 9.0),
        });
        report.push(FitRow {
            preset: "regular/light".into(),
            probe: "p2".into(),
            reference: "b.png".into(),
            result: ok(4.0, 3.0, 5.0),
        });
        report.push(FitRow {
            preset: "clear/dark".into(),
            probe: "p1".into(),
            reference: "c.png".into(),
            result: Err("missing".into()),
        });
        let summaries = report.summaries();
        assert_eq!(summaries.len(), 1);
        let (preset, s) = &summaries[0];
        assert_eq!(preset, "regular/light");
        assert_eq!((s.mean, s.p95, s.max, s.samples), (3.0, 4.0, 9.0, 2));

        let text = report.to_string();
        assert!(
            text.contains("| regular/light | 3.00 | 4.00 | 9.00 | 2 |"),
            "{text}"
        );
        assert!(text.contains("error: missing"), "{text}");
        assert!(text.contains("gpu: test"), "{text}");
    }
}
