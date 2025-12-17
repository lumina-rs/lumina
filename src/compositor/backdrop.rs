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
