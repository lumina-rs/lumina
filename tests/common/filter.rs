//! How far a GPU's bilinear filtering can sit from the exact sample a
//! prediction computes.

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
