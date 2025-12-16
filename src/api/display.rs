//! Display configuration for HiDPI support.
//!
//! This module provides utilities for working with HiDPI/Retina displays,
//! allowing seamless conversion between logical and physical coordinates.
//!
//! # Coordinate Systems
//!
//! - **Logical coordinates**: The coordinate space your UI code works in.
//!   These are resolution-independent (e.g., "24px padding" means the same
//!   visual size on all displays).
//!
//! - **Physical coordinates**: Actual pixels on the display. On a 2x Retina
//!   display, a 100x100 logical rectangle becomes 200x200 physical pixels.
//!
//! # Usage
//!
//! ```ignore
//! let config = DisplayConfig::new(physical_width, physical_height, scale_factor);
//!
//! // Get logical viewport for layout calculations
//! let (w, h) = config.logical_size();
//!
//! // Convert mouse position from physical to logical
//! let (mx, my) = config.to_logical(physical_x, physical_y);
//!
//! // Apply scale factor to both compositor and text renderer at once
//! config.apply_scale(&mut compositor, &mut text_renderer);
//! ```

use crate::compositor::Compositor;
#[cfg(feature = "text")]
use crate::text::TextRenderer;

/// Display configuration for HiDPI rendering.
///
/// Stores the physical display size and scale factor, providing helper methods
/// for coordinate conversion. This is a lightweight utility struct that can be
/// copied and passed around freely.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayConfig {
    physical_width: u32,
    physical_height: u32,
    scale_factor: f32,
}

impl DisplayConfig {
    /// Creates a new display configuration.
    ///
    /// # Arguments
    /// * `physical_width` - Width in physical pixels
    /// * `physical_height` - Height in physical pixels
    /// * `scale_factor` - Display scale factor (1.0 for standard, 2.0 for Retina)
    ///
    /// # Example
    /// ```
    /// use lumina::api::DisplayConfig;
    ///
    /// // From a winit window:
    /// // let size = window.inner_size();
    /// // let scale = window.scale_factor() as f32;
    /// // let config = DisplayConfig::new(size.width, size.height, scale);
    ///
    /// let config = DisplayConfig::new(1920, 1080, 1.0);
    /// assert_eq!(config.logical_size(), (1920.0, 1080.0));
    ///
    /// let retina = DisplayConfig::new(2880, 1800, 2.0);
    /// assert_eq!(retina.logical_size(), (1440.0, 900.0));
    /// ```
    pub fn new(physical_width: u32, physical_height: u32, scale_factor: f32) -> Self {
        Self {
            physical_width,
            physical_height,
            scale_factor: scale_factor.max(0.001), // Prevent division by zero
        }
    }

    /// Returns the physical size in pixels.
    #[inline]
    pub fn physical_size(&self) -> (u32, u32) {
        (self.physical_width, self.physical_height)
    }

    /// Returns the logical size (physical size / scale factor).
    ///
    /// Use this for layout calculations. All UI code should work in logical
    /// coordinates for consistent sizing across different display densities.
    #[inline]
    pub fn logical_size(&self) -> (f32, f32) {
        (
            self.physical_width as f32 / self.scale_factor,
            self.physical_height as f32 / self.scale_factor,
        )
    }

    /// Returns the scale factor.
    #[inline]
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Converts physical coordinates to logical coordinates.
    ///
    /// Use this for mouse/touch input events, which are typically reported
    /// in physical pixels.
    ///
    /// # Example
    /// ```
    /// use lumina::api::DisplayConfig;
    ///
    /// let config = DisplayConfig::new(2880, 1800, 2.0);
    /// let (lx, ly) = config.to_logical(200.0, 100.0);
    /// assert_eq!((lx, ly), (100.0, 50.0));
    /// ```
    #[inline]
    pub fn to_logical(&self, physical_x: f32, physical_y: f32) -> (f32, f32) {
        (
            physical_x / self.scale_factor,
            physical_y / self.scale_factor,
        )
    }

    /// Converts logical coordinates to physical coordinates.
    ///
    /// Rarely needed in user code since the compositor handles this internally.
    #[inline]
    pub fn to_physical(&self, logical_x: f32, logical_y: f32) -> (f32, f32) {
        (
            logical_x * self.scale_factor,
            logical_y * self.scale_factor,
        )
    }

    /// Updates the physical size (e.g., after window resize).
    #[inline]
    pub fn set_physical_size(&mut self, width: u32, height: u32) {
        self.physical_width = width;
        self.physical_height = height;
    }

    /// Updates the scale factor (e.g., when window moves to different display).
    #[inline]
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.scale_factor = scale.max(0.001);
    }

    /// Applies the scale factor to both the compositor and text renderer.
    ///
    /// This is a convenience method that ensures both renderers use the same
    /// scale factor, preventing HiDPI inconsistencies between shapes and text.
    ///
    /// # Example
    /// ```ignore
    /// use lumina::DisplayConfig;
    ///
    /// // Get display info from window
    /// let size = window.inner_size();
    /// let scale = window.scale_factor() as f32;
    /// let config = DisplayConfig::new(size.width, size.height, scale);
    ///
    /// // Apply to both renderers at once
    /// config.apply_scale(&mut compositor, &mut text_renderer);
    /// ```
    #[cfg(feature = "text")]
    #[inline]
    pub fn apply_scale(&self, compositor: &mut Compositor, text_renderer: &mut TextRenderer) {
        compositor.set_scale_factor(self.scale_factor);
        text_renderer.set_scale_factor(self.scale_factor);
    }

    /// Applies the scale factor to the compositor only.
    ///
    /// Use this when text rendering is disabled.
    #[inline]
    pub fn apply_scale_compositor(&self, compositor: &mut Compositor) {
        compositor.set_scale_factor(self.scale_factor);
    }
}

impl Default for DisplayConfig {
    /// Returns a default configuration (1920x1080 at 1.0 scale).
    fn default() -> Self {
        Self::new(1920, 1080, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_logical_size_standard_display() {
        let config = DisplayConfig::new(1920, 1080, 1.0);
        assert_eq!(config.logical_size(), (1920.0, 1080.0));
        assert_eq!(config.physical_size(), (1920, 1080));
    }

    #[test]
    fn test_logical_size_retina_display() {
        let config = DisplayConfig::new(2880, 1800, 2.0);
        assert_eq!(config.logical_size(), (1440.0, 900.0));
        assert_eq!(config.physical_size(), (2880, 1800));
    }

    #[test]
    fn test_coordinate_conversion_roundtrip() {
        let config = DisplayConfig::new(2880, 1800, 2.0);

        let logical = (100.0, 50.0);
        let physical = config.to_physical(logical.0, logical.1);
        let back = config.to_logical(physical.0, physical.1);

        assert!((back.0 - logical.0).abs() < 0.001);
        assert!((back.1 - logical.1).abs() < 0.001);
    }

    #[test]
    fn test_to_logical_mouse_position() {
        let config = DisplayConfig::new(2880, 1800, 2.0);

        // Physical mouse at (200, 100) should be logical (100, 50)
        let (lx, ly) = config.to_logical(200.0, 100.0);
        assert_eq!((lx, ly), (100.0, 50.0));
    }

    #[test]
    fn test_scale_factor_clamped() {
        let config = DisplayConfig::new(1920, 1080, 0.0);
        // Should be clamped to prevent division by zero
        assert!(config.scale_factor() > 0.0);
    }

    #[test]
    fn test_negative_scale_factor_clamped() {
        let config = DisplayConfig::new(1920, 1080, -2.0);
        assert!(config.scale_factor() > 0.0);
    }

    #[test]
    fn test_set_physical_size() {
        let mut config = DisplayConfig::new(1920, 1080, 1.0);
        config.set_physical_size(2560, 1440);
        assert_eq!(config.physical_size(), (2560, 1440));
        assert_eq!(config.logical_size(), (2560.0, 1440.0));
    }

    #[test]
    fn test_set_scale_factor() {
        let mut config = DisplayConfig::new(1920, 1080, 1.0);
        config.set_scale_factor(1.5);
        assert!((config.scale_factor() - 1.5).abs() < 0.001);
        assert_eq!(config.logical_size(), (1280.0, 720.0));
    }

    #[test]
    fn test_set_scale_factor_clamped() {
        let mut config = DisplayConfig::new(1920, 1080, 1.0);
        config.set_scale_factor(0.0);
        assert!(config.scale_factor() > 0.0);
    }

    #[test]
    fn test_default_config() {
        let config = DisplayConfig::default();
        assert_eq!(config.physical_size(), (1920, 1080));
        assert!((config.scale_factor() - 1.0).abs() < 0.001);
    }

    #[test]
    fn test_high_dpi_scale_factors() {
        // Test various common scale factors
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
            let config = DisplayConfig::new(1920, 1080, scale);
            assert!((config.scale_factor() - scale).abs() < 0.001);
            let (lw, lh) = config.logical_size();
            assert!((lw - 1920.0 / scale).abs() < 0.001);
            assert!((lh - 1080.0 / scale).abs() < 0.001);
        }
    }

    #[test]
    fn test_to_physical_conversion() {
        let config = DisplayConfig::new(2880, 1800, 2.0);
        let (px, py) = config.to_physical(100.0, 50.0);
        assert_eq!((px, py), (200.0, 100.0));
    }
}
