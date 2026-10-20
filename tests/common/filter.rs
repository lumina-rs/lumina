//! How far a GPU's texture reads can sit from the exact sample a prediction
//! computes.

use super::frame::half_level;

/// The most a texture unit's bilinear sample can sit from the exact one,
/// read along `axes` axes between taps whose values span `spread`: it weighs
/// each axis with 8 fractional bits, so a weight can be off by 1/256 and the
/// sample by that much of the spread per axis. A sample on texel centres has
/// whole weights and no error.
pub fn weight_error(spread: f32, axes: u32) -> f32 {
    spread * axes as f32 / 256.0
}

/// The most a filtered sample of an 8-bit texture can sit from its exact
/// value beyond its weights, in the texture's units: a texture unit may
/// return it at the format's own precision, rounded to half a level.
pub const UNORM8_RESULT: f32 = 0.5 / 255.0;

/// The most a GPU's read of an 8-bit sRGB texel can sit from the exact decode
/// of its `byte`, in linear light: half a level. Decoders are not exact — an
/// RTX 5090 reads byte 251 0.43 of a level low and 230 0.21 high, through
/// loads and filtered samples alike — but a read further off would not encode
/// back to its own byte, and a GPU's sRGB textures round-trip their bytes.
pub fn srgb_read_error(byte: u8) -> f32 {
    half_level(byte)
}
