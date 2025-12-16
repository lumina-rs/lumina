//! Physics utilities for wobbly windows.
//!
//! Additional physics helpers beyond the core mesh system.
//! These functions are available for future refinements.

#![allow(dead_code)]

use glam::Vec2;

/// Calculate drag influence radius based on window size.
pub fn drag_influence_radius(window_size: Vec2) -> f32 {
    // Influence radius is roughly 1/4 of the smaller dimension
    window_size.min_element() * 0.25
}

/// Calculate velocity falloff for neighboring vertices.
///
/// Returns a multiplier (0.0-1.0) based on distance from grabbed vertex.
pub fn velocity_falloff(distance: f32, max_radius: f32) -> f32 {
    if distance >= max_radius {
        0.0
    } else {
        let normalized = distance / max_radius;
        // Smooth falloff curve
        1.0 - normalized * normalized
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn influence_radius() {
        let size = Vec2::new(800.0, 600.0);
        let radius = drag_influence_radius(size);
        assert!((radius - 150.0).abs() < 0.01);
    }

    #[test]
    fn falloff_at_center() {
        assert!((velocity_falloff(0.0, 100.0) - 1.0).abs() < 0.01);
    }

    #[test]
    fn falloff_at_edge() {
        assert!((velocity_falloff(100.0, 100.0) - 0.0).abs() < 0.01);
    }

    #[test]
    fn falloff_beyond_edge() {
        assert_eq!(velocity_falloff(150.0, 100.0), 0.0);
    }

    #[test]
    fn falloff_midway() {
        let f = velocity_falloff(50.0, 100.0);
        assert!(f > 0.0 && f < 1.0);
    }
}
