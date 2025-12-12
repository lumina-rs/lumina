//! Text rendering with cosmic-text.
//!
//! This module handles:
//! - Font loading and fallback
//! - Text shaping and layout
//! - GPU texture atlas for glyph caching

mod atlas;

pub use atlas::{GlyphAtlas, GlyphLocation, GlyphUv};

use cosmic_text::{Attrs, Buffer, FontSystem, Metrics, Shaping, SwashCache};

use crate::backend::buffers::TextInstance;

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

    /// Creates a text buffer with specified width for wrapping.
    pub fn create_buffer_with_width(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        width: f32,
    ) -> Buffer {
        let metrics = Metrics::new(font_size, line_height);
        let mut buffer = Buffer::new(&mut self.font_system, metrics);

        buffer.set_size(&mut self.font_system, Some(width), None);
        buffer.set_text(
            &mut self.font_system,
            text,
            &Attrs::new(),
            Shaping::Advanced,
            None,
        );

        buffer
    }

    /// Prepares text for rendering by rasterizing glyphs and uploading to the atlas.
    ///
    /// Returns a list of TextInstance quads ready for GPU rendering.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] for the text
    /// * `color` - Text color [r, g, b, a]
    pub fn prepare_buffer(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
    ) -> Vec<TextInstance> {
        let mut instances = Vec::new();

        for run in buffer.layout_runs() {
            for glyph in run.glyphs.iter() {
                // Get physical glyph with subpixel positioning
                let physical_glyph = glyph.physical((0., 0.), 1.0);
                let cache_key = physical_glyph.cache_key;

                // Rasterize and cache glyph if needed
                let image = match self.swash_cache.get_image(&mut self.font_system, cache_key) {
                    Some(img) => img,
                    None => continue,
                };

                let placement = &image.placement;
                let width = placement.width;
                let height = placement.height;

                // Skip empty glyphs (spaces, etc.)
                if width == 0 || height == 0 {
                    continue;
                }

                // Get or insert glyph into atlas
                let uv = if let Some(uv) = atlas.get_uv(&cache_key) {
                    uv
                } else {
                    // Convert to grayscale if needed
                    let data: Vec<u8> = match image.content {
                        cosmic_text::SwashContent::Mask => image.data.clone(),
                        cosmic_text::SwashContent::Color => {
                            // Use alpha channel from RGBA
                            image.data.chunks(4).map(|rgba| rgba[3]).collect()
                        }
                        cosmic_text::SwashContent::SubpixelMask => {
                            // Average RGB channels
                            image.data.chunks(3).map(|rgb| {
                                ((rgb[0] as u16 + rgb[1] as u16 + rgb[2] as u16) / 3) as u8
                            }).collect()
                        }
                    };

                    match atlas.insert(queue, cache_key, width, height, &data) {
                        Some(uv) => uv,
                        None => continue, // Atlas full
                    }
                };

                // Calculate glyph position:
                // - position[0/1] is the base position
                // - run.line_y is the baseline Y for this line
                // - physical_glyph.x/y are subpixel offsets
                // - placement.left is X offset from pen to glyph image left edge
                // - placement.top is Y offset from baseline to glyph image top (positive = above baseline)
                //   In screen coords (Y down), we SUBTRACT to move up
                let glyph_x = position[0] + physical_glyph.x as f32 + placement.left as f32;
                let glyph_y = position[1] + run.line_y + physical_glyph.y as f32 - placement.top as f32;

                instances.push(TextInstance::new(
                    [glyph_x, glyph_y],
                    [width as f32, height as f32],
                    [uv.u0, uv.v0, uv.u1, uv.v1],
                    color,
                ));
            }
        }

        instances
    }

    /// Measures the size of text without rendering.
    ///
    /// Returns (width, height) in pixels.
    pub fn measure(&mut self, buffer: &Buffer) -> (f32, f32) {
        let mut width: f32 = 0.0;
        let mut height: f32 = 0.0;

        for run in buffer.layout_runs() {
            let run_width = run.line_w;
            width = width.max(run_width);
            height = height.max(run.line_y + buffer.metrics().line_height);
        }

        (width, height)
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
