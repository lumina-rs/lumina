//! A frame read back from an sRGB target, and the colour arithmetic that
//! predicts what it stores.
//!
//! Colours are predicted in linear light, where compositing happens, and
//! compared as the bytes an sRGB target stores, to within a level of rounding.

use lumina::api::{Color, srgb_u8_to_linear};
use lumina::testing::capture;
use lumina::{BlendSpace, Compositor};

/// `width × height` RGBA8 pixels read back from an sRGB target.
pub struct Frame {
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl Frame {
    pub fn new(pixels: Vec<u8>, width: u32, height: u32) -> Self {
        assert_eq!(
            pixels.len(),
            width as usize * height as usize * 4,
            "a {width} × {height} frame holds that many RGBA8 pixels"
        );
        Self {
            pixels,
            width,
            height,
        }
    }

    pub fn at(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        [
            self.pixels[i],
            self.pixels[i + 1],
            self.pixels[i + 2],
            self.pixels[i + 3],
        ]
    }

    /// The linear-light colour the pixel at `(x, y)` stores.
    pub fn linear(&self, x: u32, y: u32) -> [f32; 3] {
        let [r, g, b, _] = self.at(x, y);
        [r, g, b].map(srgb_u8_to_linear)
    }

    /// Every pixel's coordinates, row by row.
    pub fn coordinates(&self) -> impl Iterator<Item = (u32, u32)> + use<> {
        let (width, height) = (self.width, self.height);
        (0..height).flat_map(move |y| (0..width).map(move |x| (x, y)))
    }

    /// Hands the frame to review under `name` (see `lumina::testing::capture`).
    pub fn capture(&self, name: &str) {
        capture(name, &self.pixels, self.width, self.height).expect("capture");
    }

    /// Asserts that every pixel `expected` predicts a linear colour for stores
    /// it, to within `tolerance` levels per channel; pixels it returns `None`
    /// for go unchecked. The panic names how many disagree and the worst.
    pub fn assert_stores(
        &self,
        tolerance: u8,
        what: &str,
        expected: impl Fn(u32, u32) -> Option<[f32; 3]>,
    ) {
        self.assert_stores_between(tolerance, what, |x, y| {
            expected(x, y).map(|want| (want, want))
        });
    }

    /// Like [`assert_stores`](Self::assert_stores) for a prediction of a
    /// linear colour and how far, in linear light, the pixel may sit from it.
    pub fn assert_stores_within(
        &self,
        tolerance: u8,
        what: &str,
        expected: impl Fn(u32, u32) -> Option<([f32; 3], f32)>,
    ) {
        self.assert_stores_between(tolerance, what, |x, y| {
            expected(x, y).map(|(colour, allowance)| {
                (colour.map(|c| c - allowance), colour.map(|c| c + allowance))
            })
        });
    }

    /// Like [`assert_stores`](Self::assert_stores) for a prediction that knows
    /// a pixel only to a range of linear colours, lowest and highest per
    /// channel: each pixel stores a colour within it, to within `tolerance`
    /// levels per channel.
    pub fn assert_stores_between(
        &self,
        tolerance: u8,
        what: &str,
        expected: impl Fn(u32, u32) -> Option<([f32; 3], [f32; 3])>,
    ) {
        let (mut checked, mut wrong, mut worst) = (0usize, 0usize, None);
        for (x, y) in self.coordinates() {
            let Some((low, high)) = expected(x, y) else {
                continue;
            };
            checked += 1;
            let got = self.at(x, y);
            let (low, high) = (low.map(srgb_byte), high.map(srgb_byte));
            let off = (0..3)
                .map(|c| {
                    low[c]
                        .saturating_sub(got[c])
                        .max(got[c].saturating_sub(high[c]))
                })
                .max()
                .unwrap_or(0);
            if off > tolerance {
                wrong += 1;
                if worst.is_none_or(|(_, _, _, _, _, worst_off)| off > worst_off) {
                    worst = Some((x, y, got, low, high, off));
                }
            }
        }
        assert!(checked > 0, "{what}: the prediction covers no pixel");
        if let Some((x, y, got, low, high, off)) = worst {
            let belongs = if low == high {
                format!("{low:?}")
            } else {
                format!("{low:?}..={high:?}")
            };
            panic!(
                "{what}: {wrong} of {checked} pixels differ from the prediction by more than \
                 {tolerance} levels; worst ({x}, {y}) stores {got:?} where {belongs} belongs \
                 ({off} levels off)"
            );
        }
    }
}

/// The 8-bit sRGB encoding of a linear-light value, as an sRGB target stores it.
pub fn srgb_byte(linear: f32) -> u8 {
    let c = linear.clamp(0.0, 1.0);
    let encoded = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round() as u8
}

/// The linear value an sRGB target's byte `level` stores, for any real level
/// in 0–255, so a byte's rounding interval can be decoded.
fn decode(level: f32) -> f32 {
    let c = level / 255.0;
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Half a level of `byte`, in linear light: the wider half of the byte's
/// rounding interval, so the furthest a value that stores as `byte` can sit
/// from the byte's decode.
pub fn half_level(byte: u8) -> f32 {
    let level = f32::from(byte);
    let below = decode(level) - decode((level - 0.5).max(0.0));
    let above = decode((level + 0.5).min(255.0)) - decode(level);
    below.max(above)
}

/// Whether `pixel` stores the linear colour `expected`, to within a level of
/// rounding per channel.
pub fn stores(pixel: [u8; 4], expected: [f32; 3]) -> bool {
    pixel
        .iter()
        .zip(expected)
        .all(|(&got, want)| got.abs_diff(srgb_byte(want)) <= 1)
}

pub fn linear_rgb(color: Color) -> [f32; 3] {
    [color.linear_r(), color.linear_g(), color.linear_b()]
}

/// Has `compositor` blend glyph coverage as it is, in linear light. A scene
/// that reads a glyph's coverage off renders of it and predicts its frame
/// with [`over`] is stating its geometry (where a shadow lands, how far an
/// outline reaches) in that arithmetic. The blend text gets by default, which
/// gives it the weight a blend of encoded values does, has its own tests.
pub fn blend_text_coverage_as_it_is(compositor: &mut Compositor) {
    compositor.set_text_blend_space(BlendSpace::Linear);
}

/// `top` laid over `bottom` at alpha `alpha`, in linear light.
pub fn over(bottom: [f32; 3], top: [f32; 3], alpha: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| bottom[i] + (top[i] - bottom[i]) * alpha)
}
