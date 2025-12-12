//! Text rendering with cosmic-text.
//!
//! This module handles:
//! - Font loading and fallback
//! - Text shaping and layout
//! - GPU texture atlas for glyph caching

use cosmic_text::{Attrs, Buffer, FontSystem, Metrics, Shaping, SwashCache};

/// Text rendering context.
pub struct TextRenderer {
    font_system: FontSystem,
    swash_cache: SwashCache,
}

impl TextRenderer {
    /// Creates a new text renderer with system fonts.
    pub fn new() -> Self {
        Self {
            font_system: FontSystem::new(),
            swash_cache: SwashCache::new(),
        }
    }

    /// Creates a new text buffer for rendering.
    pub fn create_buffer(&mut self, text: &str, font_size: f32, line_height: f32) -> Buffer {
        let metrics = Metrics::new(font_size, line_height);
        let mut buffer = Buffer::new(&mut self.font_system, metrics);

        buffer.set_text(
            &mut self.font_system,
            text,
            &Attrs::new(),
            Shaping::Advanced,
            None, // Use default alignment
        );

        buffer
    }

    /// Returns a mutable reference to the font system.
    pub fn font_system_mut(&mut self) -> &mut FontSystem {
        &mut self.font_system
    }

    /// Returns a mutable reference to the swash cache.
    pub fn swash_cache_mut(&mut self) -> &mut SwashCache {
        &mut self.swash_cache
    }
}

impl Default for TextRenderer {
    fn default() -> Self {
        Self::new()
    }
}
