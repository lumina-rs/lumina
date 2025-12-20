//! Backdrop region types for per-element blur effects.

use crate::compositor::config::BackdropConfig;

/// A region with backdrop blur effect applied.
///
/// Use this to apply backdrop blur to specific UI elements rather than
/// the entire screen. Each region has its own configuration, allowing
/// for different blur strengths, vibrancy, etc. per element.
#[derive(Debug, Clone, Copy)]
pub struct BackdropRegion {
    /// Bounding rectangle in logical pixels: (x, y, width, height).
    pub rect: [f32; 4],
    /// Corner radii in logical pixels: [top-left, top-right, bottom-right, bottom-left].
    /// Set to [0.0; 4] for sharp corners.
    pub corner_radii: [f32; 4],
    /// Configuration for this region's backdrop effect.
    pub config: BackdropConfig,
}

impl BackdropRegion {
    /// Creates a new backdrop region with sharp corners.
    pub fn new(x: f32, y: f32, width: f32, height: f32, config: BackdropConfig) -> Self {
        Self {
            rect: [x, y, width, height],
            corner_radii: [0.0; 4],
            config,
        }
    }

    /// Creates a new backdrop region with rounded corners.
    ///
    /// # Arguments
    /// * `x`, `y` - Position in logical pixels
    /// * `width`, `height` - Size in logical pixels
    /// * `corner_radii` - Corner radii [top-left, top-right, bottom-right, bottom-left]
    /// * `config` - Backdrop configuration
    pub fn new_rounded(
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        corner_radii: [f32; 4],
        config: BackdropConfig,
    ) -> Self {
        Self {
            rect: [x, y, width, height],
            corner_radii,
            config,
        }
    }

    /// Creates a backdrop region with default configuration.
    pub fn default_at(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self::new(x, y, width, height, BackdropConfig::default())
    }

    /// Creates a frosted glass region.
    pub fn frosted_glass(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self::new(x, y, width, height, BackdropConfig::frosted_glass())
    }

    /// Creates a vibrant dark region.
    pub fn vibrant_dark(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self::new(x, y, width, height, BackdropConfig::vibrant_dark())
    }

    /// Sets uniform corner radius, returning self for chaining.
    #[must_use]
    pub fn with_corner_radius(mut self, radius: f32) -> Self {
        self.corner_radii = [radius; 4];
        self
    }

    /// Sets per-corner radii, returning self for chaining.
    #[must_use]
    pub fn with_corner_radii(mut self, radii: [f32; 4]) -> Self {
        self.corner_radii = radii;
        self
    }

    /// Returns the region bounds as (x, y, width, height).
    #[inline]
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        (self.rect[0], self.rect[1], self.rect[2], self.rect[3])
    }

    /// Returns true if any corner has a non-zero radius.
    #[inline]
    pub fn has_rounded_corners(&self) -> bool {
        self.corner_radii.iter().any(|&r| r > 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backdrop_region_new() {
        let region = BackdropRegion::new(10.0, 20.0, 100.0, 50.0, BackdropConfig::default());
        assert_eq!(region.rect, [10.0, 20.0, 100.0, 50.0]);
        assert_eq!(region.corner_radii, [0.0; 4]);
    }

    #[test]
    fn backdrop_region_new_rounded() {
        let radii = [5.0, 10.0, 15.0, 20.0];
        let region = BackdropRegion::new_rounded(0.0, 0.0, 200.0, 100.0, radii, BackdropConfig::default());
        assert_eq!(region.corner_radii, radii);
    }

    #[test]
    fn backdrop_region_bounds() {
        let region = BackdropRegion::new(15.0, 25.0, 300.0, 150.0, BackdropConfig::default());
        let (x, y, w, h) = region.bounds();
        assert!((x - 15.0).abs() < 0.001);
        assert!((y - 25.0).abs() < 0.001);
        assert!((w - 300.0).abs() < 0.001);
        assert!((h - 150.0).abs() < 0.001);
    }

    #[test]
    fn backdrop_region_has_rounded_corners_false() {
        let region = BackdropRegion::new(0.0, 0.0, 100.0, 100.0, BackdropConfig::default());
        assert!(!region.has_rounded_corners());
    }

    #[test]
    fn backdrop_region_has_rounded_corners_true() {
        let region = BackdropRegion::new(0.0, 0.0, 100.0, 100.0, BackdropConfig::default())
            .with_corner_radius(10.0);
        assert!(region.has_rounded_corners());
    }

    #[test]
    fn backdrop_region_has_rounded_corners_single_corner() {
        let region = BackdropRegion::new_rounded(
            0.0, 0.0, 100.0, 100.0,
            [5.0, 0.0, 0.0, 0.0], // Only top-left
            BackdropConfig::default(),
        );
        assert!(region.has_rounded_corners());
    }

    #[test]
    fn backdrop_region_with_corner_radius() {
        let region = BackdropRegion::new(0.0, 0.0, 100.0, 100.0, BackdropConfig::default())
            .with_corner_radius(8.0);
        assert_eq!(region.corner_radii, [8.0, 8.0, 8.0, 8.0]);
    }

    #[test]
    fn backdrop_region_with_corner_radii() {
        let radii = [1.0, 2.0, 3.0, 4.0];
        let region = BackdropRegion::new(0.0, 0.0, 100.0, 100.0, BackdropConfig::default())
            .with_corner_radii(radii);
        assert_eq!(region.corner_radii, radii);
    }

    #[test]
    fn backdrop_region_default_at() {
        let region = BackdropRegion::default_at(50.0, 60.0, 200.0, 100.0);
        assert_eq!(region.rect, [50.0, 60.0, 200.0, 100.0]);
        assert_eq!(region.corner_radii, [0.0; 4]);
    }

    #[test]
    fn backdrop_region_frosted_glass() {
        let region = BackdropRegion::frosted_glass(0.0, 0.0, 100.0, 100.0);
        // frosted_glass config should have specific values
        assert!(region.config.blur_radius > 0.0);
    }

    #[test]
    fn backdrop_region_vibrant_dark() {
        let region = BackdropRegion::vibrant_dark(0.0, 0.0, 100.0, 100.0);
        // vibrant_dark should have vibrancy > 1.0
        assert!(region.config.vibrancy > 1.0);
    }

    #[test]
    fn backdrop_region_builder_chain() {
        let region = BackdropRegion::frosted_glass(10.0, 20.0, 300.0, 200.0)
            .with_corner_radius(12.0)
            .with_corner_radii([5.0, 10.0, 15.0, 20.0]);

        // Last call wins
        assert_eq!(region.corner_radii, [5.0, 10.0, 15.0, 20.0]);
        assert_eq!(region.rect, [10.0, 20.0, 300.0, 200.0]);
    }
}
