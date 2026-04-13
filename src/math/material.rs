//! Reference implementations of material composition functions.
//!
//! Rust ports of the WGSL helpers in `src/backend/shaders/material.wgsl`.
//! Same dual role as `math::sdf`:
//!
//! 1. **Property tests** — unit tests verify mathematical invariants that
//!    golden image tests can't pin (zero preservation, identity at neutral,
//!    range clamping).
//!
//! 2. **GPU conformance baseline** — the compute test in
//!    `tests/visual/sdf_compute.rs` evaluates the real WGSL function on the
//!    GPU and compares against this reference, catching drift if either side
//!    is edited without the other.

/// Multiplicative brightness applied to RGB.
///
/// Mirror of `apply_brightness` in `material.wgsl`. Multiplies by
/// `max(0, 1 + brightness)` so the multiplier stays non-negative when the
/// caller passes brightness < -1.
///
/// - `brightness = 0.0` → identity
/// - `brightness = -0.5` → 0.5×
/// - `brightness = -1.0` → 0× (black)
/// - `brightness = +1.0` → 2×
pub fn apply_brightness(rgb: [f32; 3], brightness: f32) -> [f32; 3] {
    let k = (1.0 + brightness).max(0.0);
    [rgb[0] * k, rgb[1] * k, rgb[2] * k]
}

#[cfg(test)]
mod tests {
    use super::apply_brightness;

    fn approx_eq(a: [f32; 3], b: [f32; 3], tol: f32) -> bool {
        (a[0] - b[0]).abs() < tol && (a[1] - b[1]).abs() < tol && (a[2] - b[2]).abs() < tol
    }

    #[test]
    fn neutral_brightness_is_identity() {
        let rgb = [0.3, 0.5, 0.8];
        assert_eq!(apply_brightness(rgb, 0.0), rgb);
    }

    #[test]
    fn negative_brightness_preserves_black() {
        // The whole point of the multiplicative form: dark backdrops don't
        // clip past zero into negative-rendered-as-black no matter how
        // strongly the user dials brightness down.
        for b in [-0.1, -0.5, -1.0, -2.0] {
            assert_eq!(apply_brightness([0.0, 0.0, 0.0], b), [0.0, 0.0, 0.0]);
        }
    }

    #[test]
    fn negative_brightness_scales_proportionally() {
        // -0.5 should halve every channel uniformly.
        let out = apply_brightness([0.4, 0.6, 0.2], -0.5);
        assert!(approx_eq(out, [0.2, 0.3, 0.1], 1e-6));
    }

    #[test]
    fn positive_brightness_scales_proportionally() {
        // +0.5 should multiply by 1.5.
        let out = apply_brightness([0.2, 0.4, 0.6], 0.5);
        assert!(approx_eq(out, [0.3, 0.6, 0.9], 1e-6));
    }

    #[test]
    fn brightness_below_minus_one_clamps_to_black() {
        // Out-of-range input must not produce a negative multiplier.
        // Without the clamp, brightness=-2 would invert the sign of the RGB.
        assert_eq!(apply_brightness([0.5, 0.5, 0.5], -2.0), [0.0, 0.0, 0.0]);
        assert_eq!(apply_brightness([1.0, 0.7, 0.3], -10.0), [0.0, 0.0, 0.0]);
    }

    #[test]
    fn brightness_does_not_clip_high_values() {
        // Multiplying can produce values > 1.0 — that's intended.
        // Display-side clipping is the renderer's job, not this function's.
        let out = apply_brightness([0.6, 0.6, 0.6], 1.0);
        assert!(approx_eq(out, [1.2, 1.2, 1.2], 1e-6));
    }
}
