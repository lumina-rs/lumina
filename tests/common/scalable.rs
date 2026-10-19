//! How finely a scalable glyph's coverage is known, from the precision of
//! its distance field and of the GPU's filtering of it.

/// One step of a GPU's bilinear filtering, as coverage of a scalable glyph
/// `size` physical pixels tall. GPUs round a sample's position within its
/// texel to 1/256 (eight bits of sub-texel precision, as desktop GPUs, Apple's
/// and lavapipe do), and a texel of the field, generated at 48 px to the em,
/// is `size / 48` pixels of distance, which coverage follows one for one. Two
/// draws that sample one point by different routes (a shadow's offset, a
/// differently padded quad) can round apart by a step.
pub fn filter_step(size: f32) -> f32 {
    size / 48.0 / 256.0
}

/// One step of the field's own precision, as coverage of a scalable glyph
/// `size` physical pixels tall: each 8-bit channel stores the distance in 255
/// steps across the field's span of twice its 4-texel range. An outline reads
/// the true distance from one channel and the fill the median of three, so
/// their edges round a step apart at most.
pub fn field_step(size: f32) -> f32 {
    8.0 / 255.0 * size / 48.0
}
