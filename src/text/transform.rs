//! Text transform options for stylized rendering.

/// Text transform options for stylized rendering.
///
/// Use this to apply affine transforms (skew, rotation, scale) to text
/// for effects like synthetic italics, rotated labels, or stretched text.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct TextTransform {
    /// Horizontal skew/shear factor (e.g., -0.3 for italic)
    pub skew: f32,
    /// Rotation in radians
    pub rotation: f32,
    /// Scale factors (1.0 = normal)
    pub scale: (f32, f32),
    /// The pivot for skew and rotation, from each glyph's top-left corner.
    /// `None`, the default, pivots on the glyph's left edge at the baseline,
    /// so a skew leans the run about the line it sits on.
    pub origin: Option<(f32, f32)>,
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
            origin: None,
        }
    }

    /// Builds a text transform by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this text transform by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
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
            origin: None,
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
            origin: None,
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
    /// let instances = text_renderer.prepare_buffer_with_options(
    ///     &buffer, atlas, queue, position, color,
    ///     TextPrepareOptions::new().transform(TextTransform::scaled(scale, scale)),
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
            origin: None,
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

    /// Sets the pivot for skew and rotation, from each glyph's top-left
    /// corner, in place of the baseline (see [`origin`](Self::origin)).
    #[inline]
    pub const fn with_origin(mut self, x: f32, y: f32) -> Self {
        self.origin = Some((x, y));
        self
    }

    /// Returns `true` when this transform has no skew, rotation, non-unit scale,
    /// or custom pivot.
    #[inline]
    pub const fn is_identity(&self) -> bool {
        self.skew == 0.0
            && self.rotation == 0.0
            && self.scale.0 == 1.0
            && self.scale.1 == 1.0
            && self.origin.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // =========================================================================
    // Construction Tests
    // =========================================================================

    #[test]
    fn text_transform_new() {
        let t = TextTransform::new();
        assert_eq!(t.skew, 0.0);
        assert_eq!(t.rotation, 0.0);
        assert_eq!(t.scale, (1.0, 1.0));
        assert_eq!(t.origin, None);
    }

    #[test]
    fn text_transform_default_trait() {
        let t = TextTransform::default();
        assert_eq!(t.skew, 0.0);
        assert_eq!(t.rotation, 0.0);
        assert_eq!(t.scale, (1.0, 1.0));
        assert_eq!(t.origin, None);
    }

    #[test]
    fn text_transform_new_equals_default() {
        let new = TextTransform::new();
        let default = TextTransform::default();
        assert_eq!(new.skew, default.skew);
        assert_eq!(new.rotation, default.rotation);
        assert_eq!(new.scale, default.scale);
        assert_eq!(new.origin, default.origin);
    }

    // =========================================================================
    // Factory Method Tests
    // =========================================================================

    #[test]
    fn text_transform_italic() {
        let t = TextTransform::italic(-0.3);
        assert_eq!(t.skew, -0.3);
        assert_eq!(t.rotation, 0.0);
        assert_eq!(t.scale, (1.0, 1.0));
        assert_eq!(t.origin, None);
    }

    #[test]
    fn text_transform_italic_positive() {
        let t = TextTransform::italic(0.2);
        assert_eq!(t.skew, 0.2);
    }

    #[test]
    fn text_transform_rotated() {
        let t = TextTransform::rotated(std::f32::consts::FRAC_PI_4);
        assert_eq!(t.skew, 0.0);
        assert!((t.rotation - std::f32::consts::FRAC_PI_4).abs() < 0.001);
        assert_eq!(t.scale, (1.0, 1.0));
        assert_eq!(t.origin, None);
    }

    #[test]
    fn text_transform_rotated_negative() {
        let t = TextTransform::rotated(-std::f32::consts::PI);
        assert!((t.rotation + std::f32::consts::PI).abs() < 0.001);
    }

    #[test]
    fn text_transform_scaled() {
        let t = TextTransform::scaled(1.5, 2.0);
        assert_eq!(t.skew, 0.0);
        assert_eq!(t.rotation, 0.0);
        assert_eq!(t.scale, (1.5, 2.0));
        assert_eq!(t.origin, None);
    }

    #[test]
    fn text_transform_scaled_uniform() {
        let t = TextTransform::scaled(2.0, 2.0);
        assert_eq!(t.scale, (2.0, 2.0));
    }

    #[test]
    fn text_transform_scaled_non_uniform() {
        let t = TextTransform::scaled(0.5, 3.0);
        assert_eq!(t.scale, (0.5, 3.0));
    }

    // =========================================================================
    // Builder Method Tests
    // =========================================================================

    #[test]
    fn text_transform_with_skew() {
        let t = TextTransform::new().with_skew(-0.25);
        assert!((t.skew + 0.25).abs() < 0.001);
        assert_eq!(t.rotation, 0.0);
        assert_eq!(t.scale, (1.0, 1.0));
    }

    #[test]
    fn text_transform_with_rotation() {
        let t = TextTransform::new().with_rotation(0.5);
        assert_eq!(t.skew, 0.0);
        assert!((t.rotation - 0.5).abs() < 0.001);
        assert_eq!(t.scale, (1.0, 1.0));
    }

    #[test]
    fn text_transform_with_scale() {
        let t = TextTransform::new().with_scale(1.5, 0.8);
        assert_eq!(t.skew, 0.0);
        assert_eq!(t.rotation, 0.0);
        assert_eq!(t.scale, (1.5, 0.8));
    }

    #[test]
    fn text_transform_with_origin() {
        let t = TextTransform::new().with_origin(10.0, 20.0);
        assert_eq!(t.origin, Some((10.0, 20.0)));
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
        assert_eq!(t.origin, Some((10.0, 20.0)));
    }

    #[test]
    fn text_transform_builder_chain_from_factory() {
        let t = TextTransform::italic(-0.3)
            .with_rotation(0.1)
            .with_origin(5.0, 10.0);

        assert_eq!(t.skew, -0.3);
        assert!((t.rotation - 0.1).abs() < 0.001);
        assert_eq!(t.origin, Some((5.0, 10.0)));
    }

    // =========================================================================
    // Copy/Clone Tests
    // =========================================================================

    #[test]
    fn text_transform_copy() {
        let t = TextTransform::italic(-0.3);
        let copied = t;
        assert_eq!(copied.skew, t.skew);
    }

    #[test]
    fn text_transform_clone() {
        let t = TextTransform::scaled(2.0, 3.0);
        let cloned = t;
        assert_eq!(cloned.scale, t.scale);
    }
}
