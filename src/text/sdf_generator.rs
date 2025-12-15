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

    #[test]
    fn test_config_default() {
        let config = SdfGeneratorConfig::default();
        assert_eq!(config.glyph_size, 48);
        assert_eq!(config.range, 4.0);
    }

    #[test]
    fn test_generator_new() {
        let generator = SdfGenerator::new();
        assert_eq!(generator.glyph_size(), 48);
        assert_eq!(generator.range(), 4.0);
    }

    #[test]
    fn test_generator_with_config() {
        let config = SdfGeneratorConfig {
            glyph_size: 64,
            range: 8.0,
        };
        let generator = SdfGenerator::with_config(config);
        assert_eq!(generator.glyph_size(), 64);
        assert_eq!(generator.range(), 8.0);
    }
}
