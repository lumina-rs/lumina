//! Window screenshots read straight from the swapchain.
//!
//! A screenshot is requested with `Renderer::request_screenshot`, fulfilled
//! by the next presented frame, and collected with
//! `Renderer::take_screenshot`. Reading the surface texture itself means the
//! capture needs neither the window's position on screen nor any OS
//! screenshot tool — it works identically on Wayland (which never tells a
//! client where its window is), X11, macOS, Windows, and the web canvas.

#[cfg(feature = "png")]
use std::io::Cursor;

use crate::api::Color;

use super::readback::ReadbackError;

/// An RGBA8 copy of one presented frame, in physical pixels, rows top-down.
///
/// This is what an SDR display would show of the swapchain: an HDR surface
/// (`Rgba16Float` scRGB or `Rgb10a2Unorm`) is clamped to SDR range and
/// sRGB-encoded, so values brighter than white saturate exactly as they do
/// when that surface is presented on an SDR monitor. To capture an HDR scene
/// without clipping, switch the tone mapping operator away from
/// `Passthrough` before requesting the screenshot.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Screenshot {
    /// Width in physical pixels.
    pub width: u32,
    /// Height in physical pixels.
    pub height: u32,
    /// Straight-alpha RGBA8 pixels, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

/// Why a requested screenshot could not be produced.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ScreenshotError {
    /// The surface cannot be read back on this device or format.
    #[error("surface cannot be read back: {0}")]
    Unsupported(String),
    /// Copying the surface texture to CPU memory failed.
    #[error("readback failed: {0}")]
    Readback(#[from] ReadbackError),
    /// Encoding the pixels as PNG failed.
    #[error("PNG encoding failed: {0}")]
    Encode(String),
}

impl Screenshot {
    /// Encodes the screenshot as a PNG file.
    #[cfg(feature = "png")]
    pub fn to_png(&self) -> Result<Vec<u8>, ScreenshotError> {
        // The encoder asserts on a short buffer; check first so a malformed
        // value is an error, never a panic.
        let expected = (self.width as usize) * (self.height as usize) * 4;
        if self.rgba.len() != expected {
            return Err(ScreenshotError::Encode(format!(
                "pixel buffer is {} bytes, expected {expected} for {}x{} RGBA8",
                self.rgba.len(),
                self.width,
                self.height
            )));
        }
        let mut buf = Cursor::new(Vec::new());
        image::write_buffer_with_format(
            &mut buf,
            &self.rgba,
            self.width,
            self.height,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )
        .map_err(|e| ScreenshotError::Encode(e.to_string()))?;
        Ok(buf.into_inner())
    }
}

/// How a swapchain stores its pixels, as far as readback needs to know: the
/// byte layout of the format and the signal its color space puts in it.
///
/// The sRGB-encoded layouts only need reordering and rescaling. The HDR
/// signals are decoded to linear light first: `Rgba16Float` is scRGB (values
/// above 1.0 are brighter than SDR white) and HDR10 is PQ-encoded BT.2020
/// in absolute nits. A [`Screenshot`] is what an SDR display would show of
/// that surface, so those are clamped to `[0, 1]` and sRGB-encoded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum SurfaceEncoding {
    /// Bytes are already R, G, B, A (sRGB).
    Rgba8,
    /// Bytes are B, G, R, A (sRGB) — the common swapchain layout on desktop.
    Bgra8,
    /// Bytes are R, G, B, A in Display P3 (sRGB transfer, P3 primaries).
    Rgba8DisplayP3,
    /// Bytes are B, G, R, A in Display P3 (sRGB transfer, P3 primaries).
    Bgra8DisplayP3,
    /// Four little-endian half floats, linear extended sRGB.
    Rgba16Float,
    /// One little-endian `u32`: 10 bits each of R, G, B from the low end,
    /// then 2 bits of alpha; sRGB-encoded.
    Rgb10a2Unorm,
    /// Same 10:10:10:2 packing carrying Display P3 (sRGB transfer, P3 primaries).
    Rgb10a2DisplayP3,
    /// The same packing carrying an HDR10 signal: PQ-encoded BT.2020, whose
    /// absolute luminance `sdr_white_nits` maps back to a scale where 1.0
    /// is SDR white.
    Rgb10a2Pq {
        /// Luminance the display shows a value of 1.0 at, in nits.
        sdr_white_nits: f32,
    },
}

impl SurfaceEncoding {
    /// Classifies a surface for readback, rejecting anything the renderer
    /// never negotiates as a swapchain.
    ///
    /// `sdr_white_nits` is the display's SDR white, which only an HDR10
    /// surface needs.
    pub(crate) fn of(
        format: wgpu::TextureFormat,
        color_space: wgpu::SurfaceColorSpace,
        sdr_white_nits: f32,
    ) -> Result<Self, ScreenshotError> {
        use wgpu::TextureFormat::*;
        let is_p3 = color_space == wgpu::SurfaceColorSpace::DisplayP3;
        match format {
            Rgba8Unorm | Rgba8UnormSrgb if is_p3 => Ok(Self::Rgba8DisplayP3),
            Rgba8Unorm | Rgba8UnormSrgb => Ok(Self::Rgba8),
            Bgra8Unorm | Bgra8UnormSrgb if is_p3 => Ok(Self::Bgra8DisplayP3),
            Bgra8Unorm | Bgra8UnormSrgb => Ok(Self::Bgra8),
            Rgba16Float => Ok(Self::Rgba16Float),
            Rgb10a2Unorm if color_space == wgpu::SurfaceColorSpace::Bt2100Pq => {
                Ok(Self::Rgb10a2Pq { sdr_white_nits })
            }
            Rgb10a2Unorm if is_p3 => Ok(Self::Rgb10a2DisplayP3),
            Rgb10a2Unorm => Ok(Self::Rgb10a2Unorm),
            other => Err(ScreenshotError::Unsupported(format!(
                "surface format {other:?} is not a swapchain format readback understands"
            ))),
        }
    }

    /// Bytes per texel as stored, the stride readback copies with.
    pub(crate) fn bytes_per_pixel(self) -> u32 {
        match self {
            Self::Rgba8
            | Self::Bgra8
            | Self::Rgba8DisplayP3
            | Self::Bgra8DisplayP3
            | Self::Rgb10a2Unorm
            | Self::Rgb10a2DisplayP3
            | Self::Rgb10a2Pq { .. } => 4,
            Self::Rgba16Float => 8,
        }
    }
}

/// Converts raw surface bytes to straight RGBA8 as an SDR display would
/// present them.
///
/// - `Opaque` surfaces ignore stored alpha, so alpha is forced to 255.
/// - `PreMultiplied` surfaces hold premultiplied RGB, so RGB is un-premultiplied
///   back to straight RGBA8 (in linear light when `blend_space` is `Linear` or
///   the format is float/PQ, and in encoded space when `blend_space` is `Srgb`).
/// - `PostMultiplied` / `Inherit` / `Auto` surfaces already hold straight RGB.
pub(crate) fn to_rgba8(
    pixels: &[u8],
    encoding: SurfaceEncoding,
    alpha_mode: wgpu::CompositeAlphaMode,
    blend_space: crate::backend::BlendSpace,
) -> Vec<u8> {
    let opaque = alpha_mode == wgpu::CompositeAlphaMode::Opaque;
    let premultiplied = alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied;
    let decode_p3_unit = |r: f32, g: f32, b: f32, a: f32| -> [u8; 4] {
        let [mut lr, mut lg, mut lb] = [r, g, b].map(crate::api::srgb_f32_to_linear);
        if premultiplied {
            let ac = a.clamp(0.0, 1.0);
            if ac > 1e-4 {
                lr /= ac;
                lg /= ac;
                lb /= ac;
            } else {
                lr = 0.0;
                lg = 0.0;
                lb = 0.0;
            }
        }
        let [sr, sg, sb] = crate::math::color_gamut::linear_p3_to_linear_srgb([lr, lg, lb]);
        Color::linear(sr, sg, sb, a).to_rgba8()
    };
    let mut rgba: Vec<u8> = match encoding {
        SurfaceEncoding::Rgba8 => pixels.to_vec(),
        SurfaceEncoding::Bgra8 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[b, g, r, a]| [r, g, b, a])
            .collect(),
        SurfaceEncoding::Rgba8DisplayP3 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[r, g, b, a]| {
                decode_p3_unit(
                    f32::from(r) / 255.0,
                    f32::from(g) / 255.0,
                    f32::from(b) / 255.0,
                    f32::from(a) / 255.0,
                )
            })
            .collect(),
        SurfaceEncoding::Bgra8DisplayP3 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[b, g, r, a]| {
                decode_p3_unit(
                    f32::from(r) / 255.0,
                    f32::from(g) / 255.0,
                    f32::from(b) / 255.0,
                    f32::from(a) / 255.0,
                )
            })
            .collect(),
        SurfaceEncoding::Rgba16Float => pixels
            .as_chunks::<8>()
            .0
            .iter()
            .flat_map(|&[r0, r1, g0, g1, b0, b1, a0, a1]| {
                let channel = |lo, hi| half::f16::from_le_bytes([lo, hi]).to_f32();
                let (mut r, mut g, mut b, a) = (
                    channel(r0, r1),
                    channel(g0, g1),
                    channel(b0, b1),
                    channel(a0, a1),
                );
                if premultiplied {
                    let ac = a.clamp(0.0, 1.0);
                    if ac > 1e-4 {
                        r /= ac;
                        g /= ac;
                        b /= ac;
                    } else {
                        r = 0.0;
                        g = 0.0;
                        b = 0.0;
                    }
                }
                Color::linear(r, g, b, a).to_rgba8()
            })
            .collect(),
        SurfaceEncoding::Rgb10a2Unorm => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&bytes| {
                let [mut r, mut g, mut b, a] = unpack_10_10_10_2(bytes);
                if premultiplied {
                    if a > 1e-4 {
                        r /= a;
                        g /= a;
                        b /= a;
                    } else {
                        r = 0.0;
                        g = 0.0;
                        b = 0.0;
                    }
                }
                [to_byte(r), to_byte(g), to_byte(b), to_byte(a)]
            })
            .collect(),
        SurfaceEncoding::Rgb10a2DisplayP3 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&bytes| {
                let [r, g, b, a] = unpack_10_10_10_2(bytes);
                decode_p3_unit(r, g, b, a)
            })
            .collect(),
        SurfaceEncoding::Rgb10a2Pq { sdr_white_nits } => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&bytes| {
                let [r, g, b, a] = unpack_10_10_10_2(bytes);
                let [mut r, mut g, mut b] =
                    crate::math::hdr_transfer::decode_hdr10([r, g, b], sdr_white_nits);
                if premultiplied {
                    if a > 1e-4 {
                        r /= a;
                        g /= a;
                        b /= a;
                    } else {
                        r = 0.0;
                        g = 0.0;
                        b = 0.0;
                    }
                }
                Color::linear(r, g, b, a).to_rgba8()
            })
            .collect(),
    };
    if opaque {
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
    } else if premultiplied && matches!(encoding, SurfaceEncoding::Rgba8 | SurfaceEncoding::Bgra8) {
        for px in rgba.as_chunks_mut::<4>().0 {
            let a = px[3];
            if a == 0 {
                px[0] = 0;
                px[1] = 0;
                px[2] = 0;
            } else if a < 255 {
                let af = f32::from(a) / 255.0;
                match blend_space {
                    crate::backend::BlendSpace::Linear => {
                        let [r, g, b, _] = Color::linear(
                            crate::api::srgb_u8_to_linear(px[0]) / af,
                            crate::api::srgb_u8_to_linear(px[1]) / af,
                            crate::api::srgb_u8_to_linear(px[2]) / af,
                            af,
                        )
                        .to_rgba8();
                        px[0] = r;
                        px[1] = g;
                        px[2] = b;
                    }
                    crate::backend::BlendSpace::Srgb => {
                        for c in &mut px[..3] {
                            *c = to_byte((f32::from(*c) / 255.0) / af);
                        }
                    }
                }
            }
        }
    }
    rgba
}

/// Unpacks a little-endian 10:10:10:2 texel to unit-range channels: 10 bits
/// each of R, G, B from the low end, then 2 bits of alpha.
fn unpack_10_10_10_2(bytes: [u8; 4]) -> [f32; 4] {
    let packed = u32::from_le_bytes(bytes);
    let ten = |shift: u32| ((packed >> shift) & 0x3ff) as f32 / 1023.0;
    [ten(0), ten(10), ten(20), (packed >> 30) as f32 / 3.0]
}

/// `[0, 1]` to a rounded byte; NaN and out-of-range values clamp.
fn to_byte(unit: f32) -> u8 {
    (unit.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_covers_every_negotiated_swapchain_format() {
        use wgpu::TextureFormat::*;
        assert_eq!(
            SurfaceEncoding::of(Rgba8UnormSrgb, wgpu::SurfaceColorSpace::Auto, 80.0).unwrap(),
            SurfaceEncoding::Rgba8
        );
        assert_eq!(
            SurfaceEncoding::of(Rgba8Unorm, wgpu::SurfaceColorSpace::Auto, 80.0).unwrap(),
            SurfaceEncoding::Rgba8
        );
        assert_eq!(
            SurfaceEncoding::of(Bgra8UnormSrgb, wgpu::SurfaceColorSpace::Auto, 80.0).unwrap(),
            SurfaceEncoding::Bgra8
        );
        assert_eq!(
            SurfaceEncoding::of(Bgra8Unorm, wgpu::SurfaceColorSpace::Auto, 80.0).unwrap(),
            SurfaceEncoding::Bgra8
        );
        assert_eq!(
            SurfaceEncoding::of(Rgba16Float, wgpu::SurfaceColorSpace::Auto, 80.0).unwrap(),
            SurfaceEncoding::Rgba16Float
        );
        assert_eq!(
            SurfaceEncoding::of(Rgb10a2Unorm, wgpu::SurfaceColorSpace::Auto, 80.0).unwrap(),
            SurfaceEncoding::Rgb10a2Unorm
        );
        assert!(matches!(
            SurfaceEncoding::of(Rgba32Float, wgpu::SurfaceColorSpace::Auto, 80.0),
            Err(ScreenshotError::Unsupported(_))
        ));
        assert!(matches!(
            SurfaceEncoding::of(Depth24PlusStencil8, wgpu::SurfaceColorSpace::Auto, 80.0),
            Err(ScreenshotError::Unsupported(_))
        ));
    }

    #[test]
    fn stride_matches_the_stored_texel() {
        assert_eq!(SurfaceEncoding::Rgba8.bytes_per_pixel(), 4);
        assert_eq!(SurfaceEncoding::Bgra8.bytes_per_pixel(), 4);
        assert_eq!(SurfaceEncoding::Rgb10a2Unorm.bytes_per_pixel(), 4);
        assert_eq!(SurfaceEncoding::Rgba16Float.bytes_per_pixel(), 8);
    }

    #[test]
    fn bgra_is_swizzled_and_opaque_alpha_forced() {
        let bgra = [1, 2, 3, 0, 10, 20, 30, 7];
        assert_eq!(
            to_rgba8(
                &bgra,
                SurfaceEncoding::Bgra8,
                wgpu::CompositeAlphaMode::Opaque,
                crate::backend::BlendSpace::Linear,
            ),
            vec![3, 2, 1, 255, 30, 20, 10, 255]
        );
    }

    #[test]
    fn rgba_and_alpha_are_kept_for_postmultiplied_surfaces() {
        let rgba = [1, 2, 3, 0, 10, 20, 30, 7];
        assert_eq!(
            to_rgba8(
                &rgba,
                SurfaceEncoding::Rgba8,
                wgpu::CompositeAlphaMode::PostMultiplied,
                crate::backend::BlendSpace::Linear,
            ),
            rgba
        );
    }

    #[test]
    fn premultiplied_surfaces_unpremultiply_to_straight_rgba8() {
        // Srgb blend space: straight (200, 100, 0) at alpha ~0.5 (128) stored as ~(100, 50, 0, 128).
        let premult_srgb = [100, 50, 0, 128, 10, 20, 30, 0];
        let out_srgb = to_rgba8(
            &premult_srgb,
            SurfaceEncoding::Rgba8,
            wgpu::CompositeAlphaMode::PreMultiplied,
            crate::backend::BlendSpace::Srgb,
        );
        assert_eq!(out_srgb[..4], [199, 100, 0, 128]);
        assert_eq!(out_srgb[4..], [0, 0, 0, 0]);

        // Linear Rgba16Float: straight linear (0.5, 1.0, 0.0) at a=0.5 stored premultiplied as (0.25, 0.5, 0.0, 0.5).
        let px = half_pixel([0.25, 0.5, 0.0, 0.5]);
        assert_eq!(
            to_rgba8(
                &px,
                SurfaceEncoding::Rgba16Float,
                wgpu::CompositeAlphaMode::PreMultiplied,
                crate::backend::BlendSpace::Linear,
            ),
            vec![188, 255, 0, 128]
        );
    }

    fn half_pixel(rgba: [f32; 4]) -> Vec<u8> {
        rgba.iter()
            .flat_map(|&v| half::f16::from_f32(v).to_le_bytes())
            .collect()
    }

    #[test]
    fn half_float_surfaces_are_srgb_encoded() {
        // Linear 0.5 encodes to sRGB 188; 1.0 to 255; 0.0 to 0.
        let px = half_pixel([0.5, 1.0, 0.0, 1.0]);
        assert_eq!(
            to_rgba8(
                &px,
                SurfaceEncoding::Rgba16Float,
                wgpu::CompositeAlphaMode::PostMultiplied,
                crate::backend::BlendSpace::Linear,
            ),
            vec![188, 255, 0, 255]
        );
        // The linear segment: 0.002 * 12.92 = 0.0258 → 7.
        let px = half_pixel([0.002, 0.002, 0.002, 0.5]);
        assert_eq!(
            to_rgba8(
                &px,
                SurfaceEncoding::Rgba16Float,
                wgpu::CompositeAlphaMode::PostMultiplied,
                crate::backend::BlendSpace::Linear,
            ),
            vec![7, 7, 7, 128]
        );
    }

    #[test]
    fn hdr_values_clamp_to_sdr_white_and_negatives_to_black() {
        let px = half_pixel([4.0, -0.25, 65504.0, 3.0]);
        assert_eq!(
            to_rgba8(
                &px,
                SurfaceEncoding::Rgba16Float,
                wgpu::CompositeAlphaMode::PostMultiplied,
                crate::backend::BlendSpace::Linear,
            ),
            vec![255, 0, 255, 255]
        );
        let px = half_pixel([f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN]);
        let out = to_rgba8(
            &px,
            SurfaceEncoding::Rgba16Float,
            wgpu::CompositeAlphaMode::PostMultiplied,
            crate::backend::BlendSpace::Linear,
        );
        assert_eq!(out, vec![0, 255, 0, 0]);
    }

    #[test]
    fn half_float_opaque_surfaces_ignore_stored_alpha() {
        let px = half_pixel([1.0, 1.0, 1.0, 0.0]);
        assert_eq!(
            to_rgba8(
                &px,
                SurfaceEncoding::Rgba16Float,
                wgpu::CompositeAlphaMode::Opaque,
                crate::backend::BlendSpace::Linear,
            ),
            vec![255, 255, 255, 255]
        );
    }

    fn packed_10_10_10_2(r: u32, g: u32, b: u32, a: u32) -> [u8; 4] {
        (r | (g << 10) | (b << 20) | (a << 30)).to_le_bytes()
    }

    #[test]
    fn ten_bit_surfaces_unpack_from_the_low_bits_up() {
        let px = packed_10_10_10_2(1023, 0, 512, 3);
        // An sRGB 10-bit surface rescales: 512/1023 → 128.
        assert_eq!(
            to_rgba8(
                &px,
                SurfaceEncoding::Rgb10a2Unorm,
                wgpu::CompositeAlphaMode::PostMultiplied,
                crate::backend::BlendSpace::Linear,
            ),
            vec![255, 0, 128, 255]
        );
        let px = packed_10_10_10_2(0, 1023, 0, 1);
        assert_eq!(
            to_rgba8(
                &px,
                SurfaceEncoding::Rgb10a2Unorm,
                wgpu::CompositeAlphaMode::PostMultiplied,
                crate::backend::BlendSpace::Linear,
            ),
            vec![0, 255, 0, 85]
        );
    }

    #[test]
    fn hdr10_surfaces_decode_pq_to_sdr() {
        use crate::math::hdr_transfer::{encode_hdr10, pq_encode};
        let pq = SurfaceEncoding::Rgb10a2Pq {
            sdr_white_nits: 203.0,
        };
        let code = |unit: f32| (unit * 1023.0).round() as u32;

        // Reference white: PQ(203 nits) in every channel decodes to white.
        let white = code(pq_encode(203.0));
        let px = packed_10_10_10_2(white, white, white, 3);
        assert_eq!(
            to_rgba8(
                &px,
                pq,
                wgpu::CompositeAlphaMode::PostMultiplied,
                crate::backend::BlendSpace::Linear,
            ),
            vec![255, 255, 255, 255]
        );

        // Black stays black.
        let px = packed_10_10_10_2(0, 0, 0, 3);
        assert_eq!(
            to_rgba8(
                &px,
                pq,
                wgpu::CompositeAlphaMode::PostMultiplied,
                crate::backend::BlendSpace::Linear,
            ),
            vec![0, 0, 0, 255]
        );

        // A quarter of SDR white: linear 0.25 → sRGB 137, within a level.
        let [r, g, b] = encode_hdr10([0.25, 0.25, 0.25], 203.0).map(code);
        let out = to_rgba8(
            &packed_10_10_10_2(r, g, b, 3),
            pq,
            wgpu::CompositeAlphaMode::PostMultiplied,
            crate::backend::BlendSpace::Linear,
        );
        for c in &out[..3] {
            assert!((*c as i32 - 137).abs() <= 1, "got {out:?}");
        }

        // Brighter than SDR white clips to white on the SDR screenshot.
        let bright = code(pq_encode(1000.0));
        let px = packed_10_10_10_2(bright, bright, bright, 3);
        assert_eq!(
            to_rgba8(
                &px,
                pq,
                wgpu::CompositeAlphaMode::PostMultiplied,
                crate::backend::BlendSpace::Linear,
            ),
            vec![255, 255, 255, 255]
        );

        // Pure BT.709 red survives the BT.2020 round trip.
        let [r, g, b] = encode_hdr10([1.0, 0.0, 0.0], 203.0).map(code);
        let out = to_rgba8(
            &packed_10_10_10_2(r, g, b, 3),
            pq,
            wgpu::CompositeAlphaMode::PostMultiplied,
            crate::backend::BlendSpace::Linear,
        );
        assert_eq!(out[0], 255);
        assert!(out[1] <= 2 && out[2] <= 2, "got {out:?}");
    }

    #[test]
    fn ten_bit_encoding_follows_the_color_space() {
        use wgpu::SurfaceColorSpace;
        use wgpu::TextureFormat::Rgb10a2Unorm;
        assert_eq!(
            SurfaceEncoding::of(Rgb10a2Unorm, SurfaceColorSpace::Bt2100Pq, 203.0).unwrap(),
            SurfaceEncoding::Rgb10a2Pq {
                sdr_white_nits: 203.0
            }
        );
        assert_eq!(
            SurfaceEncoding::of(Rgb10a2Unorm, SurfaceColorSpace::Srgb, 80.0).unwrap(),
            SurfaceEncoding::Rgb10a2Unorm
        );
        assert_eq!(
            SurfaceEncoding::of(Rgb10a2Unorm, SurfaceColorSpace::Auto, 80.0).unwrap(),
            SurfaceEncoding::Rgb10a2Unorm
        );
        assert_eq!(
            SurfaceEncoding::of(Rgb10a2Unorm, SurfaceColorSpace::DisplayP3, 80.0).unwrap(),
            SurfaceEncoding::Rgb10a2DisplayP3
        );
        assert_eq!(
            SurfaceEncoding::of(
                wgpu::TextureFormat::Bgra8UnormSrgb,
                SurfaceColorSpace::DisplayP3,
                80.0
            )
            .unwrap(),
            SurfaceEncoding::Bgra8DisplayP3
        );
        assert_eq!(
            SurfaceEncoding::of(
                wgpu::TextureFormat::Rgba8UnormSrgb,
                SurfaceColorSpace::DisplayP3,
                80.0
            )
            .unwrap(),
            SurfaceEncoding::Rgba8DisplayP3
        );
    }

    #[test]
    fn display_p3_surfaces_decode_back_to_srgb_rgba8() {
        // sRGB red (255, 0, 0) stored in Display P3 is (234, 51, 35).
        let p3_srgb_red_bgra = [35, 51, 234, 255];
        let out = to_rgba8(
            &p3_srgb_red_bgra,
            SurfaceEncoding::Bgra8DisplayP3,
            wgpu::CompositeAlphaMode::Opaque,
            crate::backend::BlendSpace::Linear,
        );
        assert_eq!(out[0], 255);
        assert!(out[1] <= 2 && out[2] <= 2, "got {out:?}");
        assert_eq!(out[3], 255);

        // 10-bit Display P3 sRGB red round-trips to exact sRGB (255, 0, 0).
        let enc = crate::math::color_gamut::encode_display_p3([1.0, 0.0, 0.0]);
        let code = |u: f32| (u * 1023.0).round() as u32;
        let px10 = packed_10_10_10_2(code(enc[0]), code(enc[1]), code(enc[2]), 3);
        let out10 = to_rgba8(
            &px10,
            SurfaceEncoding::Rgb10a2DisplayP3,
            wgpu::CompositeAlphaMode::Opaque,
            crate::backend::BlendSpace::Linear,
        );
        assert_eq!(out10, vec![255, 0, 0, 255]);

        // Pure Display P3 red clamps cleanly to sRGB (255, 0, 0) for SDR PNG.
        let pure_p3_red = [255, 0, 0, 255];
        let out_clamped = to_rgba8(
            &pure_p3_red,
            SurfaceEncoding::Rgba8DisplayP3,
            wgpu::CompositeAlphaMode::Opaque,
            crate::backend::BlendSpace::Linear,
        );
        assert_eq!(out_clamped, vec![255, 0, 0, 255]);
    }

    #[cfg(feature = "png")]
    #[test]
    fn png_round_trips_pixels() {
        let shot = Screenshot {
            width: 2,
            height: 2,
            rgba: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        };
        let png = shot.to_png().unwrap();
        let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded.dimensions(), (2, 2));
        assert_eq!(decoded.into_raw(), shot.rgba);
    }

    #[cfg(feature = "png")]
    #[test]
    fn png_rejects_mismatched_buffer() {
        let shot = Screenshot {
            width: 3,
            height: 3,
            rgba: vec![0; 4],
        };
        assert!(matches!(shot.to_png(), Err(ScreenshotError::Encode(_))));
    }
}
