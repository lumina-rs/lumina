//! Test scene building utilities.
//!
//! This module provides convenient builders for creating test scenes.
//! These utilities simplify writing GPU tests by providing common patterns.
//!
//! # Example
//!
//! ```ignore
//! use lumina::testing::TestSceneBuilder;
//! use lumina::api::Color;
//!
//! let scene = TestSceneBuilder::new(800, 600);
//!
//! // Create a grid of colored rectangles
//! let quads = scene.color_grid(4, 4, 10.0);
//!
//! // Create a common blur test scene (bright object on dark background)
//! let halo_test = scene.halo_test_scene();
//! ```

use crate::api::Color;
use crate::backend::buffers::QuadInstance;

/// Builder for creating common test scenes.
///
/// Provides factory methods for creating quad instances in common patterns
/// useful for testing SDF rendering, blur effects, and compositing.
#[derive(Debug, Clone)]
pub struct TestSceneBuilder {
    /// Viewport width
    pub width: f32,
    /// Viewport height
    pub height: f32,
}

impl TestSceneBuilder {
    /// Creates a new scene builder for the given viewport dimensions.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width: width as f32,
            height: height as f32,
        }
    }

    /// Creates a solid colored rectangle.
    pub fn solid_rect(&self, x: f32, y: f32, w: f32, h: f32, color: Color) -> QuadInstance {
        QuadInstance::new().at(x, y).size(w, h).color(color)
    }

    /// Creates a rounded rectangle.
    pub fn rounded_rect(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        color: Color,
    ) -> QuadInstance {
        QuadInstance::new()
            .at(x, y)
            .size(w, h)
            .color(color)
            .corner_radii([radius, radius, radius, radius])
    }

    /// Creates a circle (rounded rect with radius = min dimension / 2).
    pub fn circle(&self, cx: f32, cy: f32, radius: f32, color: Color) -> QuadInstance {
        let x = cx - radius;
        let y = cy - radius;
        let size = radius * 2.0;
        QuadInstance::new()
            .at(x, y)
            .size(size, size)
            .color(color)
            .corner_radii([radius, radius, radius, radius])
    }

    /// Creates a full-viewport background.
    pub fn background(&self, color: Color) -> QuadInstance {
        self.solid_rect(0.0, 0.0, self.width, self.height, color)
    }

    /// Creates a centered rectangle.
    pub fn centered_rect(&self, w: f32, h: f32, color: Color) -> QuadInstance {
        let x = (self.width - w) / 2.0;
        let y = (self.height - h) / 2.0;
        self.solid_rect(x, y, w, h, color)
    }

    /// Creates a centered circle.
    pub fn centered_circle(&self, radius: f32, color: Color) -> QuadInstance {
        self.circle(self.width / 2.0, self.height / 2.0, radius, color)
    }

    /// Creates a grid of colored rectangles.
    ///
    /// Useful for testing batch rendering and visual inspection.
    ///
    /// # Arguments
    /// * `cols` - Number of columns
    /// * `rows` - Number of rows
    /// * `padding` - Padding between cells
    pub fn color_grid(&self, cols: usize, rows: usize, padding: f32) -> Vec<QuadInstance> {
        let cell_w = (self.width - padding * (cols + 1) as f32) / cols as f32;
        let cell_h = (self.height - padding * (rows + 1) as f32) / rows as f32;

        let mut quads = Vec::with_capacity(cols * rows);

        for row in 0..rows {
            for col in 0..cols {
                let x = padding + col as f32 * (cell_w + padding);
                let y = padding + row as f32 * (cell_h + padding);

                // Generate a color based on position
                let hue = (col as f32 / cols as f32 + row as f32 / rows as f32) / 2.0;
                let color = hsv_to_color(hue, 0.8, 0.9);

                quads.push(self.solid_rect(x, y, cell_w, cell_h, color));
            }
        }

        quads
    }

    /// Creates a horizontal gradient (useful for testing color blending).
    ///
    /// # Arguments
    /// * `steps` - Number of gradient steps
    /// * `from` - Start color
    /// * `to` - End color
    pub fn horizontal_gradient(&self, steps: usize, from: Color, to: Color) -> Vec<QuadInstance> {
        let step_width = self.width / steps as f32;
        let mut quads = Vec::with_capacity(steps);

        for i in 0..steps {
            let t = i as f32 / (steps - 1).max(1) as f32;
            let color = lerp_color(from, to, t);
            quads.push(self.solid_rect(i as f32 * step_width, 0.0, step_width, self.height, color));
        }

        quads
    }

    /// Creates the canonical dark halo test scene.
    ///
    /// This scene is designed to detect dark halo artifacts in blur:
    /// - Black background fills the viewport
    /// - Bright white circle in the center
    ///
    /// When blurred incorrectly (in sRGB space instead of linear),
    /// a dark halo appears around the white circle.
    pub fn halo_test_scene(&self) -> Vec<QuadInstance> {
        vec![
            // Black background
            self.background(Color::BLACK),
            // Bright white circle in center
            self.centered_circle(50.0, Color::WHITE),
        ]
    }

    /// Creates a checkerboard pattern.
    ///
    /// Useful for testing transparency and blending.
    ///
    /// # Arguments
    /// * `cell_size` - Size of each checker cell
    /// * `color_a` - First color (typically dark)
    /// * `color_b` - Second color (typically light)
    pub fn checkerboard(
        &self,
        cell_size: f32,
        color_a: Color,
        color_b: Color,
    ) -> Vec<QuadInstance> {
        let cols = (self.width / cell_size).ceil() as usize;
        let rows = (self.height / cell_size).ceil() as usize;
        let mut quads = Vec::with_capacity(cols * rows);

        for row in 0..rows {
            for col in 0..cols {
                let is_dark = (row + col) % 2 == 0;
                let color = if is_dark { color_a } else { color_b };
                let x = col as f32 * cell_size;
                let y = row as f32 * cell_size;
                let w = cell_size.min(self.width - x);
                let h = cell_size.min(self.height - y);
                quads.push(self.solid_rect(x, y, w, h, color));
            }
        }

        quads
    }

    /// Creates a scene with multiple overlapping circles.
    ///
    /// Useful for testing blending and alpha compositing.
    pub fn overlapping_circles(&self) -> Vec<QuadInstance> {
        let cx = self.width / 2.0;
        let cy = self.height / 2.0;
        let radius = self.width.min(self.height) * 0.25;
        let offset = radius * 0.5;

        vec![
            self.background(Color::WHITE),
            self.circle(cx - offset, cy, radius, Color::linear(1.0, 0.0, 0.0, 0.7)),
            self.circle(
                cx + offset,
                cy - offset * 0.5,
                radius,
                Color::linear(0.0, 1.0, 0.0, 0.7),
            ),
            self.circle(
                cx + offset,
                cy + offset * 0.5,
                radius,
                Color::linear(0.0, 0.0, 1.0, 0.7),
            ),
        ]
    }

    /// Creates a scene for testing various corner radii.
    pub fn corner_radius_showcase(&self) -> Vec<QuadInstance> {
        let mut quads = Vec::new();
        quads.push(self.background(Color::linear_rgb(0.2, 0.2, 0.2)));

        let radii = [0.0, 5.0, 10.0, 20.0, 40.0];
        let size = 80.0;
        let padding = 20.0;
        let start_x = (self.width - (radii.len() as f32 * (size + padding) - padding)) / 2.0;
        let y = (self.height - size) / 2.0;

        for (i, radius) in radii.iter().enumerate() {
            let x = start_x + i as f32 * (size + padding);
            quads.push(self.rounded_rect(x, y, size, size, *radius, Color::WHITE));
        }

        quads
    }

    /// Creates a backdrop blur test scene with multiple windows.
    ///
    /// Returns (background, regions, foreground) ready for backdrop testing.
    pub fn backdrop_windows_scene(
        &self,
    ) -> (
        Vec<QuadInstance>,
        Vec<crate::compositor::BackdropRegion>,
        Vec<QuadInstance>,
    ) {
        use crate::compositor::{BackdropConfig, BackdropRegion};

        // Colorful background
        let background = self.color_grid(8, 6, 5.0);

        // Window regions for backdrop blur
        let regions = vec![
            BackdropRegion::frosted_glass(50.0, 50.0, 200.0, 150.0),
            BackdropRegion::new(
                300.0,
                100.0,
                180.0,
                200.0,
                BackdropConfig {
                    blur_radius: 15.0,
                    vibrancy: 1.2,
                    ..Default::default()
                },
            ),
            BackdropRegion::vibrant_dark(520.0, 50.0, 230.0, 180.0),
        ];

        // Semi-transparent window frames
        let foreground = vec![
            // Window 1 frame
            QuadInstance::new()
                .at(50.0, 50.0)
                .size(200.0, 150.0)
                .color(Color::linear(1.0, 1.0, 1.0, 0.2))
                .corner_radii([10.0; 4]),
            // Window 2 frame
            QuadInstance::new()
                .at(300.0, 100.0)
                .size(180.0, 200.0)
                .color(Color::linear(1.0, 1.0, 1.0, 0.15))
                .corner_radii([8.0; 4]),
            // Window 3 frame
            QuadInstance::new()
                .at(520.0, 50.0)
                .size(230.0, 180.0)
                .color(Color::linear(0.0, 0.0, 0.0, 0.3))
                .corner_radii([12.0; 4]),
        ];

        (background, regions, foreground)
    }
}

// Helper functions

/// Converts HSV to Color (simple implementation for test utilities).
fn hsv_to_color(h: f32, s: f32, v: f32) -> Color {
    let h = h.fract();
    let h = if h < 0.0 { h + 1.0 } else { h };

    let i = (h * 6.0).floor();
    let f = h * 6.0 - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);

    let (r, g, b) = match i as i32 % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };

    Color::linear_rgb(r, g, b)
}

/// Linearly interpolates between two colors.
fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    a.lerp(b, t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scene_builder_creation() {
        let scene = TestSceneBuilder::new(800, 600);
        assert_eq!(scene.width, 800.0);
        assert_eq!(scene.height, 600.0);
    }

    #[test]
    fn test_solid_rect() {
        let scene = TestSceneBuilder::new(800, 600);
        let red = Color::linear_rgb(1.0, 0.0, 0.0);
        let quad = scene.solid_rect(10.0, 20.0, 100.0, 50.0, red);
        // QuadInstance uses position [x, y, z] and size internally
        assert_eq!(quad.position, [10.0, 20.0, 0.0]);
        assert_eq!(quad.size, [100.0, 50.0]);
    }

    #[test]
    fn test_centered_rect() {
        let scene = TestSceneBuilder::new(800, 600);
        let blue = Color::linear_rgb(0.0, 0.0, 1.0);
        let quad = scene.centered_rect(200.0, 100.0, blue);
        // Should be centered: (800-200)/2 = 300, (600-100)/2 = 250
        assert_eq!(quad.position, [300.0, 250.0, 0.0]);
        assert_eq!(quad.size, [200.0, 100.0]);
    }

    #[test]
    fn test_color_grid() {
        let scene = TestSceneBuilder::new(400, 300);
        let grid = scene.color_grid(4, 3, 10.0);
        assert_eq!(grid.len(), 12);
    }

    #[test]
    fn test_halo_test_scene() {
        let scene = TestSceneBuilder::new(400, 400);
        let quads = scene.halo_test_scene();
        assert_eq!(quads.len(), 2);
        // First is black background
        assert_eq!(quads[0].size, [400.0, 400.0]);
        // Second is white circle
        assert_eq!(quads[1].size, [100.0, 100.0]); // radius 50 * 2
    }

    #[test]
    fn test_hsv_to_color() {
        let red = hsv_to_color(0.0, 1.0, 1.0);
        assert!((red.linear_r() - 1.0).abs() < 0.01);
        assert!(red.linear_g() < 0.01);
        assert!(red.linear_b() < 0.01);
    }

    #[test]
    fn test_lerp_color() {
        let black = Color::BLACK;
        let white = Color::WHITE;
        let mid = lerp_color(black, white, 0.5);
        assert!((mid.linear_r() - 0.5).abs() < 0.01);
        assert!((mid.linear_g() - 0.5).abs() < 0.01);
        assert!((mid.linear_b() - 0.5).abs() < 0.01);
    }
}
