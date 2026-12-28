//! The probe suite: deterministic backdrops that each isolate one stage of
//! a glass material's pipeline.
//!
//! A probe is a function of its size alone (plus a seed where ordering
//! matters), so a reference captured over a probe and Lumina's own render
//! of the same probe share an identical backdrop pixel for pixel. Probes are
//! generated at *physical* resolution: an impulse is one device pixel, and
//! the mirror renderer uploads the image one texel per device pixel.

use std::fmt;

/// An 8-bit sRGB-encoded RGBA image at physical resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeImage {
    /// Width in physical pixels.
    pub width: u32,
    /// Height in physical pixels.
    pub height: u32,
    /// Row-major RGBA bytes, `width * height * 4` long.
    pub rgba: Vec<u8>,
}

impl ProbeImage {
    fn filled(width: u32, height: u32, color: [u8; 4]) -> Self {
        let pixels = (width as usize) * (height as usize);
        Self {
            width,
            height,
            rgba: color.repeat(pixels),
        }
    }

    fn generate(width: u32, height: u32, mut pixel: impl FnMut(u32, u32) -> [u8; 3]) -> Self {
        let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
        for y in 0..height {
            for x in 0..width {
                let [r, g, b] = pixel(x, y);
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        Self {
            width,
            height,
            rgba,
        }
    }

    fn set(&mut self, x: u32, y: u32, color: [u8; 3]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let i = ((y * self.width + x) * 4) as usize;
        self.rgba[i..i + 3].copy_from_slice(&color);
    }

    /// The pixel at `(x, y)`, or `None` outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = ((y * self.width + x) * 4) as usize;
        self.rgba.get(i..i + 4).map(|p| [p[0], p[1], p[2], p[3]])
    }
}

/// One probe of the suite. The number is the plan's stage order.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Probe {
    /// P1: 64 flat patches spanning the RGB cube plus a 16-step gray ramp,
    /// laid out in a 10×8 grid in seeded order. Isolates the colour
    /// transform over patch interiors.
    ColorGrid {
        /// Shuffles patch placement so no colour is always next to the same
        /// neighbours under blur.
        seed: u64,
    },
    /// P2: a single white pixel at the centre plus one horizontal and one
    /// vertical 1-px white line on black. Isolates the blur kernel.
    Impulse,
    /// P3: `R = x`, `G = y` linear ramps. A symmetric blur leaves a linear
    /// ramp unchanged, so each output pixel reads out its source coordinate:
    /// a direct displacement field. Quantised to 8 bits, so the readout
    /// resolves to `width / 256` device pixels.
    CoordinateRamp,
    /// P4: a uniform field at this sRGB-encoded gray level in `0.0..=1.0`.
    /// Isolates additive light (rim, specular, edge shading).
    UniformField {
        /// Encoded gray level.
        level: f32,
    },
    /// P5: a 2×2 black/white checker centred on the image, so each corner
    /// of a centred element lies on a hard-edged field of a different
    /// polarity. Isolates shape and registers the other probes.
    ContrastSilhouette,
    /// P6: white on the left half, saturated red on the right. Isolates the
    /// shadow and whether it takes the backdrop's colour.
    ShadowField,
    /// P7: 16 vertical bands stepping encoded luminance 0 → 1 left to right.
    /// Isolates adaptive appearance switching.
    LuminanceSweep,
    /// P8: the P1 grid, captured with foreground content on the glass.
    /// The backdrop is identical to [`Probe::ColorGrid`]; the difference is
    /// what the capture and the mirror place on top.
    ContentOnGlass {
        /// Same role as in [`Probe::ColorGrid`].
        seed: u64,
    },
}

impl Probe {
    /// Number of bands in the luminance sweep.
    pub const SWEEP_STEPS: u32 = 16;

    /// The probe's short id, `p1`..`p8`, as used in reference manifests.
    pub fn id(&self) -> &'static str {
        match self {
            Self::ColorGrid { .. } => "p1",
            Self::Impulse => "p2",
            Self::CoordinateRamp => "p3",
            Self::UniformField { .. } => "p4",
            Self::ContrastSilhouette => "p5",
            Self::ShadowField => "p6",
            Self::LuminanceSweep => "p7",
            Self::ContentOnGlass { .. } => "p8",
        }
    }

    /// A file stem naming the probe and its parameters, e.g. `p4_level0.50`,
    /// so an exported probe image and a manifest entry agree on the probe.
    pub fn file_stem(&self) -> String {
        match self {
            Self::ColorGrid { seed } | Self::ContentOnGlass { seed } => {
                format!("{}_seed{seed}", self.id())
            }
            Self::UniformField { level } => format!("{}_level{level:.2}", self.id()),
            _ => self.id().to_owned(),
        }
    }

    /// Builds a probe from its manifest id and parameters.
    ///
    /// `seed` applies to `p1`/`p8`, `level` to `p4`; both default when
    /// absent. Returns `None` for an unknown id.
    pub fn from_id(id: &str, seed: Option<u64>, level: Option<f32>) -> Option<Self> {
        let seed = seed.unwrap_or(1);
        Some(match id {
            "p1" => Self::ColorGrid { seed },
            "p2" => Self::Impulse,
            "p3" => Self::CoordinateRamp,
            "p4" => Self::UniformField {
                level: level.unwrap_or(0.5),
            },
            "p5" => Self::ContrastSilhouette,
            "p6" => Self::ShadowField,
            "p7" => Self::LuminanceSweep,
            "p8" => Self::ContentOnGlass { seed },
            _ => return None,
        })
    }

    /// The default suite, one entry per probe, with P4 at black, mid-gray
    /// and white.
    pub fn suite() -> Vec<Self> {
        vec![
            Self::ColorGrid { seed: 1 },
            Self::Impulse,
            Self::CoordinateRamp,
            Self::UniformField { level: 0.0 },
            Self::UniformField { level: 0.5 },
            Self::UniformField { level: 1.0 },
            Self::ContrastSilhouette,
            Self::ShadowField,
            Self::LuminanceSweep,
            Self::ContentOnGlass { seed: 1 },
        ]
    }

    /// Renders the probe at the given physical size.
    pub fn render(&self, width: u32, height: u32) -> ProbeImage {
        match *self {
            Self::ColorGrid { seed } | Self::ContentOnGlass { seed } => {
                color_grid(width, height, seed)
            }
            Self::Impulse => impulse(width, height),
            Self::CoordinateRamp => {
                ProbeImage::generate(width, height, |x, y| [ramp(x, width), ramp(y, height), 0])
            }
            Self::UniformField { level } => {
                let v = encode(level);
                ProbeImage::filled(width, height, [v, v, v, 255])
            }
            Self::ContrastSilhouette => ProbeImage::generate(width, height, |x, y| {
                let left = x < width / 2;
                let top = y < height / 2;
                if left == top { [255; 3] } else { [0; 3] }
            }),
            Self::ShadowField => ProbeImage::generate(width, height, |x, _| {
                if x < width / 2 {
                    [255, 255, 255]
                } else {
                    [255, 0, 0]
                }
            }),
            Self::LuminanceSweep => ProbeImage::generate(width, height, |x, _| {
                let band = (u64::from(x) * u64::from(Self::SWEEP_STEPS) / u64::from(width.max(1)))
                    .min(u64::from(Self::SWEEP_STEPS - 1));
                let v = encode(band as f32 / f32::from(Self::SWEEP_STEPS as u16 - 1));
                [v; 3]
            }),
        }
    }
}

impl fmt::Display for Probe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ColorGrid { seed } | Self::ContentOnGlass { seed } => {
                write!(f, "{} seed={seed}", self.id())
            }
            Self::UniformField { level } => write!(f, "{} level={level}", self.id()),
            _ => f.write_str(self.id()),
        }
    }
}

/// Encodes a `0.0..=1.0` level to 8 bits, rounding to nearest.
fn encode(level: f32) -> u8 {
    (level.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The ramp value at index `i` of `n` samples: 0 at the first, 255 at the last.
fn ramp(i: u32, n: u32) -> u8 {
    if n <= 1 {
        return 0;
    }
    ((u64::from(i) * 255 + u64::from(n - 1) / 2) / u64::from(n - 1)) as u8
}

/// The 80 P1 patches: 4×4×4 RGB cube corners and interior, then 16 grays.
fn color_grid_patches() -> Vec<[u8; 3]> {
    let cube = [0u8, 85, 170, 255];
    let mut patches = Vec::with_capacity(80);
    for r in cube {
        for g in cube {
            for b in cube {
                patches.push([r, g, b]);
            }
        }
    }
    for i in 0..16u32 {
        let v = ramp(i, 16);
        patches.push([v, v, v]);
    }
    patches
}

fn color_grid(width: u32, height: u32, seed: u64) -> ProbeImage {
    const COLS: u32 = 10;
    const ROWS: u32 = 8;
    let mut patches = color_grid_patches();
    shuffle(&mut patches, seed);
    ProbeImage::generate(width, height, |x, y| {
        let col =
            (u64::from(x) * u64::from(COLS) / u64::from(width.max(1))).min(u64::from(COLS - 1));
        let row =
            (u64::from(y) * u64::from(ROWS) / u64::from(height.max(1))).min(u64::from(ROWS - 1));
        patches[(row * u64::from(COLS) + col) as usize]
    })
}

fn impulse(width: u32, height: u32) -> ProbeImage {
    let mut image = ProbeImage::filled(width, height, [0, 0, 0, 255]);
    let white = [255; 3];
    image.set(width / 2, height / 2, white);
    let line_y = height * 3 / 8;
    let line_x = width * 3 / 8;
    for x in 0..width {
        image.set(x, line_y, white);
    }
    for y in 0..height {
        image.set(line_x, y, white);
    }
    image
}

/// Fisher–Yates with a SplitMix64 stream, so the layout is a pure function
/// of the seed on every platform.
fn shuffle<T>(items: &mut [T], seed: u64) {
    let mut state = seed;
    let mut next = move || {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    for i in (1..items.len()).rev() {
        let j = (next() % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_probe_renders_at_size_and_is_opaque() {
        for probe in Probe::suite() {
            let img = probe.render(40, 24);
            assert_eq!(img.rgba.len(), 40 * 24 * 4, "{probe}");
            assert!(img.rgba.chunks(4).all(|p| p[3] == 255), "{probe}");
        }
    }

    #[test]
    fn probes_are_deterministic_and_seed_sensitive() {
        let a = Probe::ColorGrid { seed: 7 }.render(100, 80);
        let b = Probe::ColorGrid { seed: 7 }.render(100, 80);
        let c = Probe::ColorGrid { seed: 8 }.render(100, 80);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a, Probe::ContentOnGlass { seed: 7 }.render(100, 80));
    }

    #[test]
    fn color_grid_covers_all_eighty_patches() {
        let img = Probe::ColorGrid { seed: 3 }.render(100, 80);
        let mut seen: Vec<[u8; 3]> = img.rgba.chunks(4).map(|p| [p[0], p[1], p[2]]).collect();
        seen.sort_unstable();
        seen.dedup();
        let mut expected = color_grid_patches();
        expected.sort_unstable();
        expected.dedup();
        assert_eq!(seen, expected);
    }

    #[test]
    fn impulse_has_one_pixel_and_two_lines() {
        let img = Probe::Impulse.render(64, 32);
        let white = img.rgba.chunks(4).filter(|p| p[0] == 255).count();
        assert_eq!(white, 64 + 32 - 1 + 1);
        assert_eq!(img.pixel(32, 16), Some([255, 255, 255, 255]));
        assert_eq!(img.pixel(0, 12), Some([255, 255, 255, 255]));
        assert_eq!(img.pixel(24, 0), Some([255, 255, 255, 255]));
    }

    #[test]
    fn coordinate_ramp_reads_out_position() {
        let img = Probe::CoordinateRamp.render(256, 256);
        assert_eq!(img.pixel(0, 0), Some([0, 0, 0, 255]));
        assert_eq!(img.pixel(255, 0), Some([255, 0, 0, 255]));
        assert_eq!(img.pixel(0, 255), Some([0, 255, 0, 255]));
        assert_eq!(img.pixel(128, 64), Some([128, 64, 0, 255]));
    }

    #[test]
    fn silhouette_shadow_and_sweep_fields() {
        let s = Probe::ContrastSilhouette.render(40, 40);
        assert_eq!(s.pixel(0, 0).map(|p| p[0]), Some(255));
        assert_eq!(s.pixel(39, 0).map(|p| p[0]), Some(0));
        assert_eq!(s.pixel(0, 39).map(|p| p[0]), Some(0));
        assert_eq!(s.pixel(39, 39).map(|p| p[0]), Some(255));

        let f = Probe::ShadowField.render(40, 10);
        assert_eq!(f.pixel(0, 0), Some([255, 255, 255, 255]));
        assert_eq!(f.pixel(39, 0), Some([255, 0, 0, 255]));

        let l = Probe::LuminanceSweep.render(160, 4);
        assert_eq!(l.pixel(0, 0).map(|p| p[0]), Some(0));
        assert_eq!(l.pixel(159, 0).map(|p| p[0]), Some(255));
        let bands: std::collections::BTreeSet<u8> = l.rgba.chunks(4).map(|p| p[0]).collect();
        assert_eq!(bands.len(), Probe::SWEEP_STEPS as usize);
    }

    #[test]
    fn file_stems_are_distinct_across_the_suite() {
        let stems: std::collections::BTreeSet<String> =
            Probe::suite().iter().map(Probe::file_stem).collect();
        assert_eq!(stems.len(), Probe::suite().len());
        assert_eq!(
            Probe::UniformField { level: 0.5 }.file_stem(),
            "p4_level0.50"
        );
        assert_eq!(Probe::ColorGrid { seed: 3 }.file_stem(), "p1_seed3");
    }

    #[test]
    fn ids_round_trip() {
        for probe in Probe::suite() {
            let (seed, level) = match probe {
                Probe::ColorGrid { seed } | Probe::ContentOnGlass { seed } => (Some(seed), None),
                Probe::UniformField { level } => (None, Some(level)),
                _ => (None, None),
            };
            assert_eq!(Probe::from_id(probe.id(), seed, level), Some(probe));
        }
        assert_eq!(Probe::from_id("p9", None, None), None);
    }
}
