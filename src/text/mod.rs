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

/// Text transform options for stylized rendering.
///
/// Use this to apply affine transforms (skew, rotation, scale) to text
/// for effects like synthetic italics, rotated labels, or stretched text.
#[derive(Debug, Clone, Copy)]
pub struct TextTransform {
    /// Horizontal skew/shear factor (e.g., -0.3 for italic)
    pub skew: f32,
    /// Rotation in radians
    pub rotation: f32,
    /// Scale factors (1.0 = normal)
    pub scale: (f32, f32),
    /// Transform origin offset from glyph position
    pub origin: (f32, f32),
}

impl Default for TextTransform {
    fn default() -> Self {
        Self::new()
    }
}

impl TextTransform {
    /// Creates a new transform with default values (identity - no transformation).
    pub const fn new() -> Self {
        Self {
            skew: 0.0,
            rotation: 0.0,
            scale: (1.0, 1.0),
            origin: (0.0, 0.0),
        }
    }

    /// Creates an italic/skewed transform.
    ///
    /// # Arguments
    /// * `skew` - Skew factor. Negative values skew left (standard italic),
    ///   positive values skew right. Typical values: -0.2 to -0.4 for italic.
    pub const fn italic(skew: f32) -> Self {
        Self {
            skew,
            rotation: 0.0,
            scale: (1.0, 1.0),
            origin: (0.0, 0.0),
        }
    }

    /// Creates a rotated transform.
    ///
    /// # Arguments
    /// * `radians` - Rotation angle in radians (positive = counter-clockwise)
    pub const fn rotated(radians: f32) -> Self {
        Self {
            skew: 0.0,
            rotation: radians,
            scale: (1.0, 1.0),
            origin: (0.0, 0.0),
        }
    }

    /// Creates a scaled transform.
    ///
    /// Use this for animating text size without exhausting the glyph atlas.
    /// Unlike changing font size (which creates new cache entries), scaling
    /// reuses existing cached glyphs and transforms them on the GPU.
    ///
    /// # Arguments
    /// * `scale_x` - Horizontal scale (1.0 = normal)
    /// * `scale_y` - Vertical scale (1.0 = normal)
    ///
    /// # Example: Animated Menu Item
    ///
    /// ```ignore
    /// // Create buffer once at base size
    /// let buffer = text_renderer.create_buffer("Start Game", 24.0, 28.8);
    ///
    /// // In render loop, animate with transform (spring value 0.8 to 1.2)
    /// let scale = spring.position().x;
    /// let instances = text_renderer.prepare_buffer_with_transform(
    ///     &buffer, atlas, queue, position, color,
    ///     TextTransform::scaled(scale, scale),
    /// );
    /// ```
    ///
    /// # Trade-offs
    ///
    /// - **Pro:** No atlas exhaustion, smooth animation
    /// - **Con:** Slight blur at non-1.0 scales (GPU bilinear filtering)
    /// - **Tip:** For best quality at rest, return to scale 1.0
    pub const fn scaled(scale_x: f32, scale_y: f32) -> Self {
        Self {
            skew: 0.0,
            rotation: 0.0,
            scale: (scale_x, scale_y),
            origin: (0.0, 0.0),
        }
    }

    /// Sets the skew factor.
    #[inline]
    pub const fn with_skew(mut self, skew: f32) -> Self {
        self.skew = skew;
        self
    }

    /// Sets the rotation in radians.
    #[inline]
    pub const fn with_rotation(mut self, radians: f32) -> Self {
        self.rotation = radians;
        self
    }

    /// Sets the scale factors.
    #[inline]
    pub const fn with_scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.scale = (scale_x, scale_y);
        self
    }

    /// Sets the transform origin offset.
    ///
    /// The origin is relative to each glyph's position. Use this to transform
    /// around the text baseline or center instead of the top-left corner.
    #[inline]
    pub const fn with_origin(mut self, x: f32, y: f32) -> Self {
        self.origin = (x, y);
        self
    }
}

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
    ///
    /// # Font Size Caching Behavior
    ///
    /// **Important:** Each unique font size creates separate glyph cache entries in
    /// the atlas. This means:
    ///
    /// - `create_buffer("Hello", 16.0, 20.0)` caches glyphs at size 16
    /// - `create_buffer("Hello", 16.5, 20.0)` caches **different** glyphs at size 16.5
    /// - `create_buffer("Hello", 17.0, 20.0)` caches **different** glyphs at size 17
    ///
    /// **Avoid animating font sizes directly** (e.g., `font_size * spring_value`),
    /// as this will rapidly exhaust the glyph atlas with hundreds of cached sizes.
    ///
    /// ## Recommended Pattern for Animated Text
    ///
    /// Use a fixed font size and apply [`TextTransform::scaled()`] for animation:
    ///
    /// ```ignore
    /// // WRONG - exhausts atlas with unique sizes each frame
    /// let animated_size = 24.0 * spring.position().x;
    /// let buffer = text_renderer.create_buffer("Menu", animated_size, animated_size * 1.2);
    ///
    /// // CORRECT - single cached size, GPU-scaled animation
    /// let buffer = text_renderer.create_buffer("Menu", 24.0, 28.8);
    /// let scale = spring.position().x;
    /// let instances = text_renderer.prepare_buffer_with_transform(
    ///     &buffer, atlas, queue, pos, color,
    ///     TextTransform::scaled(scale, scale),
    /// );
    /// ```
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
    ///
    /// # Atlas Exhaustion
    ///
    /// If the glyph atlas is full, glyphs that cannot be cached will be silently
    /// skipped, causing text to appear incomplete. The atlas will log a warning
    /// to stderr when this occurs. To prevent this:
    ///
    /// - Use fixed font sizes (see [`create_buffer`](Self::create_buffer) documentation)
    /// - Monitor atlas usage via [`GlyphAtlas::fill_percentage()`]
    /// - Use [`TextTransform::scaled()`] for size animation instead of changing font size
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

    /// Prepares text for rendering with affine transforms.
    ///
    /// Similar to [`prepare_buffer`](Self::prepare_buffer), but applies skew,
    /// rotation, and/or scale transforms to each glyph for stylized effects.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
    /// * `color` - Text color [r, g, b, a]
    /// * `transform` - Transform parameters (skew, rotation, scale)
    ///
    /// # Example
    /// ```ignore
    /// let transform = TextTransform::italic(-0.3);
    /// let instances = text_renderer.prepare_buffer_with_transform(
    ///     &buffer, atlas, queue, [100.0, 200.0], [1.0, 1.0, 1.0, 1.0], transform,
    /// );
    /// ```
    pub fn prepare_buffer_with_transform(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
        transform: TextTransform,
    ) -> Vec<TextInstance> {
        let mut instances = Vec::new();
        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;

        // Get line height for baseline-relative origin
        let line_height = buffer.metrics().line_height * inv_scale;

        // Extract transform scale - we apply this CPU-side to both positions AND sizes
        // This ensures proper kerning when scaling text
        let (scale_x, scale_y) = transform.scale;

        for run in buffer.layout_runs() {
            for glyph in run.glyphs.iter() {
                let physical_glyph = glyph.physical((0., 0.), 1.0);
                let cache_key = physical_glyph.cache_key;

                let image = match self.swash_cache.get_image(&mut self.font_system, cache_key) {
                    Some(img) => img,
                    None => continue,
                };

                let placement = &image.placement;
                let width = placement.width;
                let height = placement.height;

                if width == 0 || height == 0 {
                    continue;
                }

                let uv = if let Some(uv) = atlas.get_uv(&cache_key) {
                    uv
                } else {
                    let data: Vec<u8> = match image.content {
                        cosmic_text::SwashContent::Mask => image.data.clone(),
                        cosmic_text::SwashContent::Color => {
                            image.data.chunks(4).map(|rgba| rgba[3]).collect()
                        }
                        cosmic_text::SwashContent::SubpixelMask => {
                            image.data.chunks(3).map(|rgb| {
                                ((rgb[0] as u16 + rgb[1] as u16 + rgb[2] as u16) / 3) as u8
                            }).collect()
                        }
                    };

                    match atlas.insert(queue, cache_key, width, height, &data) {
                        Some(uv) => uv,
                        None => continue,
                    }
                };

                // Calculate base offsets from text origin (in logical coords)
                let offset_x = (physical_glyph.x as f32 + placement.left as f32) * inv_scale;
                let offset_y = (run.line_y + physical_glyph.y as f32 - placement.top as f32) * inv_scale;

                // Apply scale to BOTH positions and sizes (CPU-side for proper kerning)
                let glyph_x = position[0] + offset_x * scale_x;
                let glyph_y = position[1] + offset_y * scale_y;
                let glyph_w = width as f32 * inv_scale * scale_x;
                let glyph_h = height as f32 * inv_scale * scale_y;

                // Calculate origin for skew/rotation (scale it too)
                let origin = if transform.origin == (0.0, 0.0) {
                    // Default: transform around bottom-left (near baseline)
                    [0.0, line_height * scale_y]
                } else {
                    [transform.origin.0 * scale_x, transform.origin.1 * scale_y]
                };

                // Pass skew/rotation to shader, but scale is already applied (use 1.0)
                instances.push(TextInstance::with_transform(
                    [glyph_x, glyph_y],
                    [glyph_w, glyph_h],
                    [uv.u0, uv.v0, uv.u1, uv.v1],
                    color,
                    [transform.skew, transform.rotation, 1.0, 1.0], // Scale already applied
                    origin,
                ));
            }
        }

        instances
    }

    /// Convenience method: prepare buffer with italic skew.
    ///
    /// This is a shorthand for `prepare_buffer_with_transform` with just a skew value.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
    /// * `color` - Text color [r, g, b, a]
    /// * `skew` - Skew factor (negative = italic left, e.g., -0.3)
    ///
    /// # Example
    /// ```ignore
    /// // Render italic text
    /// let instances = text_renderer.prepare_buffer_italic(
    ///     &buffer, atlas, queue, [100.0, 200.0], [1.0, 1.0, 1.0, 1.0], -0.35,
    /// );
    /// ```
    pub fn prepare_buffer_italic(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
        skew: f32,
    ) -> Vec<TextInstance> {
        self.prepare_buffer_with_transform(
            buffer,
            atlas,
            queue,
            position,
            color,
            TextTransform::italic(skew),
        )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_transform_default() {
        let t = TextTransform::new();
        assert_eq!(t.skew, 0.0);
        assert_eq!(t.rotation, 0.0);
        assert_eq!(t.scale, (1.0, 1.0));
        assert_eq!(t.origin, (0.0, 0.0));
    }

    #[test]
    fn text_transform_italic() {
        let t = TextTransform::italic(-0.3);
        assert_eq!(t.skew, -0.3);
        assert_eq!(t.rotation, 0.0);
        assert_eq!(t.scale, (1.0, 1.0));
    }

    #[test]
    fn text_transform_rotated() {
        let t = TextTransform::rotated(std::f32::consts::FRAC_PI_4);
        assert_eq!(t.skew, 0.0);
        assert!((t.rotation - std::f32::consts::FRAC_PI_4).abs() < 0.001);
        assert_eq!(t.scale, (1.0, 1.0));
    }

    #[test]
    fn text_transform_scaled() {
        let t = TextTransform::scaled(1.5, 2.0);
        assert_eq!(t.skew, 0.0);
        assert_eq!(t.rotation, 0.0);
        assert_eq!(t.scale, (1.5, 2.0));
    }

    #[test]
    fn text_transform_builder_chain() {
        let t = TextTransform::new()
            .with_skew(-0.2)
            .with_rotation(0.1)
            .with_scale(1.2, 0.8)
            .with_origin(10.0, 20.0);

        assert_eq!(t.skew, -0.2);
        assert!((t.rotation - 0.1).abs() < 0.001);
        assert_eq!(t.scale, (1.2, 0.8));
        assert_eq!(t.origin, (10.0, 20.0));
    }

    #[test]
    fn text_instance_size() {
        // TextInstance should be exactly 80 bytes for GPU alignment
        assert_eq!(std::mem::size_of::<TextInstance>(), 80);
    }

    #[test]
    fn text_instance_new_defaults() {
        let inst = TextInstance::new([10.0, 20.0], [100.0, 50.0], [0.0, 0.0, 1.0, 1.0], [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(inst.position, [10.0, 20.0]);
        assert_eq!(inst.size, [100.0, 50.0]);
        assert_eq!(inst.uv, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(inst.color, [1.0, 1.0, 1.0, 1.0]);
        // Default transform: no skew, no rotation, scale 1:1
        assert_eq!(inst.transform, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(inst.origin, [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn text_instance_with_transform() {
        let inst = TextInstance::with_transform(
            [10.0, 20.0],
            [100.0, 50.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
            [-0.3, 0.5, 1.2, 1.0],
            [5.0, 10.0],
        );
        assert_eq!(inst.transform, [-0.3, 0.5, 1.2, 1.0]);
        assert_eq!(inst.origin, [5.0, 10.0, 0.0, 0.0]);
    }

    #[test]
    fn text_instance_builder_methods() {
        let inst = TextInstance::new([0.0, 0.0], [10.0, 10.0], [0.0, 0.0, 1.0, 1.0], [1.0, 1.0, 1.0, 1.0])
            .skew(-0.25)
            .rotation(0.1)
            .scale(1.5, 2.0)
            .transform_origin(8.0, 16.0);

        assert_eq!(inst.transform[0], -0.25); // skew
        assert!((inst.transform[1] - 0.1).abs() < 0.001); // rotation
        assert_eq!(inst.transform[2], 1.5); // scale_x
        assert_eq!(inst.transform[3], 2.0); // scale_y
        assert_eq!(inst.origin[0], 8.0);
        assert_eq!(inst.origin[1], 16.0);
    }

    #[test]
    fn text_instance_scaled_preserves_transform() {
        let inst = TextInstance::new([100.0, 200.0], [50.0, 25.0], [0.0, 0.0, 1.0, 1.0], [1.0, 0.0, 0.0, 1.0])
            .skew(-0.3)
            .rotation(0.5)
            .transform_origin(10.0, 20.0);

        let scaled = inst.scaled(2.0);

        // Position and size should be scaled
        assert_eq!(scaled.position, [200.0, 400.0]);
        assert_eq!(scaled.size, [100.0, 50.0]);
        // UV and color preserved
        assert_eq!(scaled.uv, inst.uv);
        assert_eq!(scaled.color, inst.color);
        // Transform angles/factors preserved (not scaled)
        assert_eq!(scaled.transform, inst.transform);
        // Origin offset is scaled (it's a dimensional value)
        assert_eq!(scaled.origin[0], 20.0);
        assert_eq!(scaled.origin[1], 40.0);
    }
}
