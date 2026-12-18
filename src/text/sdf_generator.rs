//! SDF glyph generation from fonts.
//!
//! This module provides the bridge between cosmic-text's font system and fontdf's
//! MTSDF generation. It handles:
//! - Font data extraction from cosmic-text's fontdb
//! - Glyph outline extraction via swash
//! - MTSDF generation via fontdf
//!
//! # Architecture
//!
//! ```text
//! cosmic-text (FontSystem)
//!       ↓ fontdb::Database
//!       ↓ font source (bytes)
//! swash::FontRef → fontdf::SwashFontSource
//!       ↓
//! fontdf::MsdfGenerator::generate_glyph() → MTSDF bitmap + plane_bounds
//!       ↓
//! SdfAtlas (GPU texture)
//! ```

use fontdf::{
    CubicSegment, DistanceFieldFormat, EdgeSegment, FontSource, LineSegment, MsdfGenerator,
    PlaneBounds, Point2, QuadraticSegment, Shape, SwashFontSource,
};

/// Configuration for SDF glyph generation.
#[derive(Debug, Clone)]
pub struct SdfGeneratorConfig {
    /// Size to render glyphs at in the atlas (pixels).
    /// Larger = higher quality but more atlas space.
    pub glyph_size: u32,
    /// Distance field range (spread) in pixels.
    /// Larger = more room for effects but less precision.
    pub range: f32,
}

impl Default for SdfGeneratorConfig {
    fn default() -> Self {
        Self {
            glyph_size: 48,
            range: 4.0,
        }
    }
}

/// Result of generating an SDF glyph.
#[non_exhaustive]
pub struct GeneratedSdfGlyph {
    /// MTSDF pixel data (RGBA8, 4 bytes per pixel)
    pub data: Vec<u8>,
    /// Width in pixels
    pub width: u32,
    /// Height in pixels
    pub height: u32,
    /// Glyph bounds in em units relative to typographic origin (pen position on baseline).
    ///
    /// To position the glyph at render time (Y-down screen coordinates):
    /// ```ignore
    /// let x = pen_x + plane_bounds.left * font_size;
    /// let y = baseline_y - plane_bounds.top * font_size;
    /// let w = plane_bounds.width() * font_size;
    /// let h = plane_bounds.height() * font_size;
    /// ```
    pub plane_bounds: PlaneBounds,
}

/// SDF glyph generator.
///
/// Wraps fontdf's MSDF generation with caching and configuration appropriate
/// for UI text rendering.
pub struct SdfGenerator {
    /// The fontdf generator
    generator: MsdfGenerator,
    /// Configuration
    config: SdfGeneratorConfig,
}

impl SdfGenerator {
    /// Creates a new SDF generator with default configuration.
    pub fn new() -> Self {
        Self {
            generator: MsdfGenerator::new(),
            config: SdfGeneratorConfig::default(),
        }
    }

    /// Creates a new SDF generator with custom configuration.
    pub fn with_config(config: SdfGeneratorConfig) -> Self {
        Self {
            generator: MsdfGenerator::new(),
            config,
        }
    }

    /// Returns the configured glyph size.
    pub fn glyph_size(&self) -> u32 {
        self.config.glyph_size
    }

    /// Returns the configured distance field range.
    pub fn range(&self) -> f32 {
        self.config.range
    }

    /// Generates an MTSDF glyph from font data.
    ///
    /// # Arguments
    /// * `font_data` - Raw font file bytes (TTF/OTF)
    /// * `font_index` - Font index within the file (usually 0)
    /// * `glyph_id` - The glyph ID to generate
    ///
    /// # Returns
    /// The generated MTSDF bitmap with plane_bounds for positioning,
    /// or None if the glyph has no outline (e.g., space character).
    pub fn generate_glyph(
        &self,
        font_data: &[u8],
        font_index: u32,
        glyph_id: u16,
    ) -> Option<GeneratedSdfGlyph> {
        // Create swash font reference
        let font = swash::FontRef::from_index(font_data, font_index as usize)?;

        // Use SwashFontSource to get glyph bounds and outline
        let font_source = SwashFontSource::new(&font);

        // Get glyph bounds in em units (FontSource provides this helper)
        let bounds_em = font_source.bounds_em(glyph_id)?;

        // Get the glyph outline shape (in font units)
        let mut shape = font_source.outline(glyph_id)?;

        // Scale shape from font units to em units
        let units_per_em = font_source.units_per_em() as f32;
        let scale = 1.0 / units_per_em;
        scale_shape(&mut shape, scale);

        // Generate MTSDF with tight-fitting bitmap and plane_bounds
        let result = self.generator.generate_glyph(
            &mut shape,
            bounds_em,
            self.config.glyph_size as f32, // em_size (pixels per em)
            self.config.range,
            DistanceFieldFormat::Mtsdf,
        );

        // Get dimensions before consuming bitmap
        let width = result.bitmap.width();
        let height = result.bitmap.height();

        // Skip empty glyphs
        if width == 0 || height == 0 {
            return None;
        }

        Some(GeneratedSdfGlyph {
            data: result.bitmap.into_data(),
            width,
            height,
            plane_bounds: result.plane_bounds,
        })
    }

    /// Generates an MTSDF glyph for a character.
    ///
    /// Convenience method that maps character to glyph ID.
    pub fn generate_char(
        &self,
        font_data: &[u8],
        font_index: u32,
        c: char,
    ) -> Option<GeneratedSdfGlyph> {
        let font = swash::FontRef::from_index(font_data, font_index as usize)?;
        let glyph_id = font.charmap().map(c);
        if glyph_id == 0 {
            return None;
        }
        self.generate_glyph(font_data, font_index, glyph_id)
    }
}

impl Default for SdfGenerator {
    fn default() -> Self {
        Self::new()
    }
}

/// Scale all edges in a shape by a uniform factor.
fn scale_shape(shape: &mut Shape, scale: f32) {
    for contour in &mut shape.contours {
        for edge in &mut contour.edges {
            *edge = scale_edge(edge, scale);
        }
    }
}

/// Scale an edge segment by a uniform factor.
fn scale_edge(edge: &EdgeSegment, scale: f32) -> EdgeSegment {
    match edge {
        EdgeSegment::Line(l) => EdgeSegment::Line(LineSegment::with_color(
            Point2::new(l.p0.x * scale, l.p0.y * scale),
            Point2::new(l.p1.x * scale, l.p1.y * scale),
            l.color,
        )),
        EdgeSegment::Quadratic(q) => EdgeSegment::Quadratic(QuadraticSegment::with_color(
            Point2::new(q.p0.x * scale, q.p0.y * scale),
            Point2::new(q.p1.x * scale, q.p1.y * scale),
            Point2::new(q.p2.x * scale, q.p2.y * scale),
            q.color,
        )),
        EdgeSegment::Cubic(c) => EdgeSegment::Cubic(CubicSegment::with_color(
            Point2::new(c.p0.x * scale, c.p0.y * scale),
            Point2::new(c.p1.x * scale, c.p1.y * scale),
            Point2::new(c.p2.x * scale, c.p2.y * scale),
            Point2::new(c.p3.x * scale, c.p3.y * scale),
            c.color,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fontdf::EdgeColor;

    // =========================================================================
    // SdfGeneratorConfig Tests
    // =========================================================================

    #[test]
    fn config_default() {
        let config = SdfGeneratorConfig::default();
        assert_eq!(config.glyph_size, 48);
        assert!((config.range - 4.0).abs() < 0.001);
    }

    #[test]
    fn config_struct_fields() {
        let config = SdfGeneratorConfig {
            glyph_size: 64,
            range: 8.0,
        };
        assert_eq!(config.glyph_size, 64);
        assert!((config.range - 8.0).abs() < 0.001);
    }

    #[test]
    fn config_clone() {
        let config = SdfGeneratorConfig {
            glyph_size: 32,
            range: 2.0,
        };
        let cloned = config.clone();
        assert_eq!(cloned.glyph_size, config.glyph_size);
        assert!((cloned.range - config.range).abs() < 0.001);
    }

    // =========================================================================
    // SdfGenerator Tests
    // =========================================================================

    #[test]
    fn generator_new() {
        let generator = SdfGenerator::new();
        assert_eq!(generator.glyph_size(), 48);
        assert!((generator.range() - 4.0).abs() < 0.001);
    }

    #[test]
    fn generator_default_trait() {
        let generator = SdfGenerator::default();
        assert_eq!(generator.glyph_size(), 48);
        assert!((generator.range() - 4.0).abs() < 0.001);
    }

    #[test]
    fn generator_new_equals_default() {
        let new = SdfGenerator::new();
        let default = SdfGenerator::default();
        assert_eq!(new.glyph_size(), default.glyph_size());
        assert!((new.range() - default.range()).abs() < 0.001);
    }

    #[test]
    fn generator_with_config() {
        let config = SdfGeneratorConfig {
            glyph_size: 64,
            range: 8.0,
        };
        let generator = SdfGenerator::with_config(config);
        assert_eq!(generator.glyph_size(), 64);
        assert!((generator.range() - 8.0).abs() < 0.001);
    }

    #[test]
    fn generator_with_small_config() {
        let config = SdfGeneratorConfig {
            glyph_size: 16,
            range: 2.0,
        };
        let generator = SdfGenerator::with_config(config);
        assert_eq!(generator.glyph_size(), 16);
        assert!((generator.range() - 2.0).abs() < 0.001);
    }

    #[test]
    fn generator_with_large_config() {
        let config = SdfGeneratorConfig {
            glyph_size: 128,
            range: 16.0,
        };
        let generator = SdfGenerator::with_config(config);
        assert_eq!(generator.glyph_size(), 128);
        assert!((generator.range() - 16.0).abs() < 0.001);
    }

    // =========================================================================
    // Edge Scaling Tests
    // =========================================================================

    #[test]
    fn scale_edge_line() {
        let line = EdgeSegment::Line(LineSegment::with_color(
            Point2::new(0.0, 0.0),
            Point2::new(100.0, 100.0),
            EdgeColor::WHITE,
        ));

        let scaled = scale_edge(&line, 0.5);
        if let EdgeSegment::Line(l) = scaled {
            assert!((l.p0.x - 0.0).abs() < 0.001);
            assert!((l.p0.y - 0.0).abs() < 0.001);
            assert!((l.p1.x - 50.0).abs() < 0.001);
            assert!((l.p1.y - 50.0).abs() < 0.001);
        } else {
            panic!("Expected LineSegment");
        }
    }

    #[test]
    fn scale_edge_quadratic() {
        let quad = EdgeSegment::Quadratic(QuadraticSegment::with_color(
            Point2::new(0.0, 0.0),
            Point2::new(50.0, 100.0),
            Point2::new(100.0, 0.0),
            EdgeColor::WHITE,
        ));

        let scaled = scale_edge(&quad, 2.0);
        if let EdgeSegment::Quadratic(q) = scaled {
            assert!((q.p0.x - 0.0).abs() < 0.001);
            assert!((q.p0.y - 0.0).abs() < 0.001);
            assert!((q.p1.x - 100.0).abs() < 0.001);
            assert!((q.p1.y - 200.0).abs() < 0.001);
            assert!((q.p2.x - 200.0).abs() < 0.001);
            assert!((q.p2.y - 0.0).abs() < 0.001);
        } else {
            panic!("Expected QuadraticSegment");
        }
    }

    #[test]
    fn scale_edge_cubic() {
        let cubic = EdgeSegment::Cubic(CubicSegment::with_color(
            Point2::new(0.0, 0.0),
            Point2::new(33.0, 100.0),
            Point2::new(66.0, 100.0),
            Point2::new(100.0, 0.0),
            EdgeColor::WHITE,
        ));

        let scaled = scale_edge(&cubic, 0.5);
        if let EdgeSegment::Cubic(c) = scaled {
            assert!((c.p0.x - 0.0).abs() < 0.001);
            assert!((c.p0.y - 0.0).abs() < 0.001);
            assert!((c.p1.x - 16.5).abs() < 0.001);
            assert!((c.p1.y - 50.0).abs() < 0.001);
            assert!((c.p2.x - 33.0).abs() < 0.001);
            assert!((c.p2.y - 50.0).abs() < 0.001);
            assert!((c.p3.x - 50.0).abs() < 0.001);
            assert!((c.p3.y - 0.0).abs() < 0.001);
        } else {
            panic!("Expected CubicSegment");
        }
    }

    #[test]
    fn scale_edge_identity() {
        let line = EdgeSegment::Line(LineSegment::with_color(
            Point2::new(10.0, 20.0),
            Point2::new(30.0, 40.0),
            EdgeColor::WHITE,
        ));

        let scaled = scale_edge(&line, 1.0);
        if let EdgeSegment::Line(l) = scaled {
            assert!((l.p0.x - 10.0).abs() < 0.001);
            assert!((l.p0.y - 20.0).abs() < 0.001);
            assert!((l.p1.x - 30.0).abs() < 0.001);
            assert!((l.p1.y - 40.0).abs() < 0.001);
        } else {
            panic!("Expected LineSegment");
        }
    }

    // =========================================================================
    // Shape Scaling Tests
    // =========================================================================

    /// Helper to create a shape with a single contour containing one line
    fn make_shape_with_line(x0: f32, y0: f32, x1: f32, y1: f32) -> Shape {
        let mut shape = Shape::new();
        let mut contour = fontdf::Contour::new();
        contour.add_line(Point2::new(x0, y0), Point2::new(x1, y1));
        shape.contours.push(contour);
        shape
    }

    /// Helper to create a shape with a single contour containing two lines
    fn make_shape_with_two_lines() -> Shape {
        let mut shape = Shape::new();
        let mut contour = fontdf::Contour::new();
        contour.add_line(Point2::new(0.0, 0.0), Point2::new(100.0, 0.0));
        contour.add_line(Point2::new(100.0, 0.0), Point2::new(100.0, 100.0));
        shape.contours.push(contour);
        shape
    }

    #[test]
    fn scale_shape_empty() {
        let mut shape = Shape::new();
        scale_shape(&mut shape, 2.0);
        assert!(shape.contours.is_empty());
    }

    #[test]
    fn scale_shape_single_contour() {
        let mut shape = make_shape_with_line(0.0, 0.0, 100.0, 100.0);

        scale_shape(&mut shape, 0.1);

        if let EdgeSegment::Line(l) = &shape.contours[0].edges[0] {
            assert!((l.p1.x - 10.0).abs() < 0.001);
            assert!((l.p1.y - 10.0).abs() < 0.001);
        } else {
            panic!("Expected LineSegment");
        }
    }

    #[test]
    fn scale_shape_multiple_edges() {
        let mut shape = make_shape_with_two_lines();

        scale_shape(&mut shape, 0.5);

        if let EdgeSegment::Line(l) = &shape.contours[0].edges[0] {
            assert!((l.p1.x - 50.0).abs() < 0.001);
        } else {
            panic!("Expected LineSegment");
        }

        if let EdgeSegment::Line(l) = &shape.contours[0].edges[1] {
            assert!((l.p0.x - 50.0).abs() < 0.001);
            assert!((l.p1.x - 50.0).abs() < 0.001);
            assert!((l.p1.y - 50.0).abs() < 0.001);
        } else {
            panic!("Expected LineSegment");
        }
    }

    // =========================================================================
    // GeneratedSdfGlyph Tests
    // =========================================================================

    #[test]
    fn generated_sdf_glyph_struct_fields() {
        let glyph = GeneratedSdfGlyph {
            data: vec![0, 1, 2, 3],
            width: 32,
            height: 48,
            plane_bounds: fontdf::PlaneBounds::new(0.1, 0.2, 0.9, 0.8),
        };

        assert_eq!(glyph.data.len(), 4);
        assert_eq!(glyph.width, 32);
        assert_eq!(glyph.height, 48);
    }

    #[test]
    fn generated_sdf_glyph_plane_bounds() {
        let bounds = fontdf::PlaneBounds::new(0.1, 0.2, 0.9, 0.8);
        let glyph = GeneratedSdfGlyph {
            data: Vec::new(),
            width: 48,
            height: 64,
            plane_bounds: bounds,
        };

        assert!((glyph.plane_bounds.left - 0.1).abs() < 0.001);
        assert!((glyph.plane_bounds.bottom - 0.2).abs() < 0.001);
        assert!((glyph.plane_bounds.right - 0.9).abs() < 0.001);
        assert!((glyph.plane_bounds.top - 0.8).abs() < 0.001);
    }
}
