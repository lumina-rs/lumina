//! The layer blur's kernel on the CPU, to predict what a blurred render holds.

use lumina::math::calculate_gaussian_weights;

/// Blurs a `width × height` plane of premultiplied values the way
/// `blur.wgsl` does: separably, one tap per pixel out to ⌈3σ⌉, weighted by
/// [`calculate_gaussian_weights`], with nothing beyond the plane.
///
/// A filter layer's target is its element padded by 3σ on every side, so for
/// a whole-pixel 3σ the truncated kernel never reaches past the target and
/// the target's empty border reads the same as nothing.
pub fn gaussian_blur(plane: &[f32], width: u32, height: u32, sigma: f32) -> Vec<f32> {
    let (width, height) = (width as usize, height as usize);
    assert_eq!(plane.len(), width * height, "a {width} × {height} plane");
    let weights = calculate_gaussian_weights(sigma);
    let radius = weights.len() / 2;
    // The taps around `position` that land inside `0..length`, with their weights.
    let taps = |position: usize, length: usize| {
        weights.iter().enumerate().filter_map(move |(k, &w)| {
            let tap = (position + k).checked_sub(radius)?;
            (tap < length).then_some((tap, w))
        })
    };

    let mut horizontal = vec![0.0; plane.len()];
    for y in 0..height {
        for x in 0..width {
            horizontal[y * width + x] = taps(x, width)
                .map(|(tx, w)| w * plane[y * width + tx])
                .sum();
        }
    }
    let mut blurred = vec![0.0; plane.len()];
    for y in 0..height {
        for x in 0..width {
            blurred[y * width + x] = taps(y, height)
                .map(|(ty, w)| w * horizontal[ty * width + x])
                .sum();
        }
    }
    blurred
}
