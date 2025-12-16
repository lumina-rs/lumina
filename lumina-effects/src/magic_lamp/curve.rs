//! Bezier curve utilities for magic lamp animation.
//!
//! These functions provide curve interpolation for the genie effect.

#![allow(dead_code)]

use glam::Vec2;

/// Evaluate a cubic Bezier curve at parameter t.
///
/// P(t) = (1-t)³P0 + 3(1-t)²tP1 + 3(1-t)t²P2 + t³P3
pub fn cubic_bezier(p0: Vec2, p1: Vec2, p2: Vec2, p3: Vec2, t: f32) -> Vec2 {
    let t = t.clamp(0.0, 1.0);
    let one_minus_t = 1.0 - t;
    let one_minus_t_sq = one_minus_t * one_minus_t;
    let one_minus_t_cu = one_minus_t_sq * one_minus_t;
    let t_sq = t * t;
    let t_cu = t_sq * t;

    p0 * one_minus_t_cu
        + p1 * (3.0 * one_minus_t_sq * t)
        + p2 * (3.0 * one_minus_t * t_sq)
        + p3 * t_cu
}

/// Evaluate a quadratic Bezier curve at parameter t.
///
/// P(t) = (1-t)²P0 + 2(1-t)tP1 + t²P2
pub fn quadratic_bezier(p0: Vec2, p1: Vec2, p2: Vec2, t: f32) -> Vec2 {
    let t = t.clamp(0.0, 1.0);
    let one_minus_t = 1.0 - t;

    p0 * (one_minus_t * one_minus_t) + p1 * (2.0 * one_minus_t * t) + p2 * (t * t)
}

/// Smoothstep interpolation (smooth start and end).
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Linear interpolation between two values.
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Linear interpolation between two vectors.
pub fn lerp_vec2(a: Vec2, b: Vec2, t: f32) -> Vec2 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubic_bezier_endpoints() {
        let p0 = Vec2::new(0.0, 0.0);
        let p1 = Vec2::new(0.0, 100.0);
        let p2 = Vec2::new(100.0, 100.0);
        let p3 = Vec2::new(100.0, 0.0);

        let start = cubic_bezier(p0, p1, p2, p3, 0.0);
        let end = cubic_bezier(p0, p1, p2, p3, 1.0);

        assert!((start - p0).length() < 0.001);
        assert!((end - p3).length() < 0.001);
    }

    #[test]
    fn cubic_bezier_midpoint() {
        let p0 = Vec2::new(0.0, 0.0);
        let p1 = Vec2::new(0.0, 0.0);
        let p2 = Vec2::new(100.0, 100.0);
        let p3 = Vec2::new(100.0, 100.0);

        let mid = cubic_bezier(p0, p1, p2, p3, 0.5);

        // Should be roughly in the middle
        assert!(mid.x > 20.0 && mid.x < 80.0);
        assert!(mid.y > 20.0 && mid.y < 80.0);
    }

    #[test]
    fn smoothstep_edges() {
        assert!((smoothstep(0.0, 1.0, 0.0) - 0.0).abs() < 0.001);
        assert!((smoothstep(0.0, 1.0, 1.0) - 1.0).abs() < 0.001);
    }

    #[test]
    fn smoothstep_midpoint() {
        let mid = smoothstep(0.0, 1.0, 0.5);
        assert!((mid - 0.5).abs() < 0.001);
    }

    #[test]
    fn lerp_basic() {
        assert!((lerp(0.0, 100.0, 0.0) - 0.0).abs() < 0.001);
        assert!((lerp(0.0, 100.0, 1.0) - 100.0).abs() < 0.001);
        assert!((lerp(0.0, 100.0, 0.5) - 50.0).abs() < 0.001);
    }
}
