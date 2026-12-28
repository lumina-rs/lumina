//! Device-pixel snapping for raster text.
//!
//! Layout hands the text renderer fractional origins: tier line heights such
//! as 14.3 or 16.9 stack into positions like 256.35, and a glyph raster drawn
//! on a quad half a pixel off the grid is bilinear-filtered across an extra
//! row at half intensity. Every glyph goes soft and one-pixel features, such
//! as the descender of an 11px `q`, dissolve into the background.
//!
//! The renderer therefore places raster glyphs from a snapped origin: whole
//! physical pixels vertically (no vertical subpixel positioning, as in every
//! browser and OS text stack) and quarter physical pixels horizontally, the
//! resolution of the rasterizer's horizontal subpixel bins. The fractional
//! quarter is not lost — it selects a raster shifted by that amount — so
//! text keeps its horizontal rhythm while every quad edge lands on a pixel.

/// A text origin on the device-pixel grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SnappedOrigin {
    /// The origin in logical pixels, snapped so that its physical x is a
    /// multiple of a quarter pixel and its physical y a whole pixel.
    pub position: [f32; 2],
    /// Which quarter of a physical pixel the snapped x sits on (0–3).
    ///
    /// Instances prepared at different phases are drawn from different
    /// rasters, so this is part of any cache key over prepared instances.
    pub x_phase: u8,
}

/// Snaps a logical text origin to the device-pixel grid at `scale`.
pub(crate) fn snap_origin(position: [f32; 2], scale: f32) -> SnappedOrigin {
    let quarters = (position[0] * scale * 4.0).round();
    let rows = (position[1] * scale).round();
    SnappedOrigin {
        position: [quarters / 4.0 / scale, rows / scale],
        x_phase: quarters.rem_euclid(4.0) as u8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_pixels_are_untouched() {
        let s = snap_origin([16.0, 256.0], 1.0);
        assert_eq!(s.position, [16.0, 256.0]);
        assert_eq!(s.x_phase, 0);
    }

    #[test]
    fn y_rounds_to_a_whole_physical_pixel() {
        assert_eq!(snap_origin([0.0, 256.35], 1.0).position[1], 256.0);
        assert_eq!(snap_origin([0.0, 256.5], 1.0).position[1], 257.0);
        // At 2x, 10.3 logical is 20.6 physical → 21 physical → 10.5 logical.
        assert_eq!(snap_origin([0.0, 10.3], 2.0).position[1], 10.5);
    }

    #[test]
    fn x_rounds_to_a_quarter_physical_pixel_and_reports_the_phase() {
        let s = snap_origin([16.3, 0.0], 1.0);
        assert_eq!(s.position[0], 16.25);
        assert_eq!(s.x_phase, 1);
        let s = snap_origin([16.6, 0.0], 1.0);
        assert_eq!(s.position[0], 16.5);
        assert_eq!(s.x_phase, 2);
        let s = snap_origin([16.9, 0.0], 1.0);
        assert_eq!(s.position[0], 17.0);
        assert_eq!(s.x_phase, 0);
        // At 2x the quarters are of a physical pixel: 8.1 logical = 16.2
        // physical → 16.25 physical, phase 1.
        let s = snap_origin([8.1, 0.0], 2.0);
        assert_eq!(s.position[0], 8.125);
        assert_eq!(s.x_phase, 1);
    }

    #[test]
    fn negative_origins_keep_a_phase_in_range() {
        let s = snap_origin([-0.3, -0.7], 1.0);
        assert_eq!(s.position, [-0.25, -1.0]);
        assert_eq!(s.x_phase, 3);
    }

    #[test]
    fn snapping_is_idempotent() {
        let once = snap_origin([123.37, 45.61], 1.5);
        let twice = snap_origin(once.position, 1.5);
        assert_eq!(once, twice);
    }

    #[test]
    fn same_phase_origins_differ_by_whole_physical_pixels() {
        let a = snap_origin([10.3, 5.2], 1.0);
        let b = snap_origin([22.3, 9.7], 1.0);
        assert_eq!(a.x_phase, b.x_phase);
        assert_eq!((b.position[0] - a.position[0]).fract(), 0.0);
        assert_eq!((b.position[1] - a.position[1]).fract(), 0.0);
    }
}
