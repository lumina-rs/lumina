//! Text rendering with cosmic-text.
//!
//! This module handles:
//! - Font loading and fallback
//! - Text shaping and layout
//! - GPU texture atlas for glyph caching
//! - Automatic HiDPI scaling for crisp text on Retina displays
//!
//! # HiDPI Support
//!
//! The TextRenderer supports HiDPI displays transparently. Set the scale factor
//! once via [`TextRenderer::set_scale_factor`], and text will be rendered at the
//! appropriate resolution while all coordinates remain in logical pixels.
//!
//! ## Important: Both TextRenderer and Compositor Need Scale Factor
//!
//! If you're using text with the compositor, you must set the scale factor on
//! **both** components to ensure consistent scaling:
//!
//! ```ignore
//! // Setup (once, when creating renderers)
//! let scale = window.scale_factor() as f32;
//!
//! // IMPORTANT: Set scale factor on BOTH text renderer and compositor
//! text_renderer.set_scale_factor(scale);
//! compositor.set_scale_factor(scale);
//!
//! // In render loop - work entirely in logical coordinates
//! let buffer = text_renderer.create_buffer("Hello", 16.0, 24.0);  // logical font size
//! let instances = text_renderer.prepare_buffer(&buffer, ..., [24.0, 50.0], ...);  // logical position
//! // instances are in logical coordinates, compositor handles scaling
//! ```
//!
//! If you forget to set the scale factor on either component, text or shapes
//! will appear at the wrong size on HiDPI displays.

mod atlas;

pub use atlas::{GlyphAtlas, GlyphLocation, GlyphUv};

use cosmic_text::{Attrs, Buffer, FontSystem, Metrics, Shaping, SwashCache};

use crate::backend::buffers::TextInstance;

/// Text rendering context.
///
/// Handles text shaping, glyph rasterization, and atlas management. Supports
/// HiDPI displays by internally scaling font metrics for crisp rendering while
/// keeping all API coordinates in logical pixels.
pub struct TextRenderer {
    font_system: FontSystem,
    swash_cache: SwashCache,
    /// Display scale factor (1.0 = standard, 2.0 = Retina)
    scale_factor: f32,
}

impl TextRenderer {
    /// Creates a new text renderer with system fonts.
    pub fn new() -> Self {
        Self {
            font_system: FontSystem::new(),
            swash_cache: SwashCache::new(),
            scale_factor: 1.0,
        }
    }

    /// Sets the display scale factor for HiDPI rendering.
    ///
    /// On HiDPI/Retina displays, this is typically 2.0. Get this value from
    /// `window.scale_factor()`.
    ///
    /// Once set, font sizes will be internally scaled for crisp rendering,
    /// while all API coordinates remain in logical pixels.
    ///
    /// # Example
    /// ```ignore
    /// let scale = window.scale_factor() as f32;
    /// text_renderer.set_scale_factor(scale);
    /// ```
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.scale_factor = scale.max(0.001);
    }

    /// Returns the current display scale factor.
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Creates a new text buffer for rendering.
    ///
    /// Font size and line height are in **logical pixels**. They will be
    /// internally scaled for crisp rendering on HiDPI displays.
    ///
    /// # Arguments
    /// * `text` - The text content to render
    /// * `font_size` - Font size in logical pixels (e.g., 16.0 for body text)
    /// * `line_height` - Line height in logical pixels
    pub fn create_buffer(&mut self, text: &str, font_size: f32, line_height: f32) -> Buffer {
        // Scale font metrics for HiDPI (internal physical resolution)
        let scale = self.scale_factor;
        let metrics = Metrics::new(font_size * scale, line_height * scale);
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
    ///
    /// All dimensions are in **logical pixels**.
    ///
    /// # Arguments
    /// * `text` - The text content to render
    /// * `font_size` - Font size in logical pixels
    /// * `line_height` - Line height in logical pixels
    /// * `width` - Maximum width for text wrapping, in logical pixels
    pub fn create_buffer_with_width(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        width: f32,
    ) -> Buffer {
        // Scale font metrics for HiDPI (internal physical resolution)
        let scale = self.scale_factor;
        let metrics = Metrics::new(font_size * scale, line_height * scale);
        let mut buffer = Buffer::new(&mut self.font_system, metrics);

        // Scale width to physical pixels for proper wrapping
        buffer.set_size(&mut self.font_system, Some(width * scale), None);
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
    /// Returns a list of TextInstance quads ready for GPU rendering. All coordinates
    /// in the returned instances are in **logical pixels**, matching the position
    /// parameter. The compositor will handle scaling to physical pixels.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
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
        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;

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

                // Calculate glyph position in physical pixels (internal calculation)
                // - run.line_y is in physical pixels (from scaled font metrics)
                // - physical_glyph.x/y are subpixel offsets in physical pixels
                // - placement.left/top are in physical pixels
                let phys_glyph_x = physical_glyph.x as f32 + placement.left as f32;
                let phys_glyph_y = run.line_y + physical_glyph.y as f32 - placement.top as f32;

                // Convert to logical coordinates for output
                // position is already in logical coords, glyph offsets need conversion
                let glyph_x = position[0] + phys_glyph_x * inv_scale;
                let glyph_y = position[1] + phys_glyph_y * inv_scale;

                // Glyph size also converted to logical for consistent scaling
                let glyph_w = width as f32 * inv_scale;
                let glyph_h = height as f32 * inv_scale;

                instances.push(TextInstance::new(
                    [glyph_x, glyph_y],
                    [glyph_w, glyph_h],
                    [uv.u0, uv.v0, uv.u1, uv.v1],
                    color,
                ));
            }
        }

        instances
    }

    /// Measures the size of text without rendering.
    ///
    /// Returns (width, height) in **logical pixels**.
    pub fn measure(&mut self, buffer: &Buffer) -> (f32, f32) {
        let mut width: f32 = 0.0;
        let mut height: f32 = 0.0;
        let inv_scale = 1.0 / self.scale_factor;

        for run in buffer.layout_runs() {
            let run_width = run.line_w;
            width = width.max(run_width);
            height = height.max(run.line_y + buffer.metrics().line_height);
        }

        // Convert from physical to logical
        (width * inv_scale, height * inv_scale)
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
