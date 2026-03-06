//! Partial style overrides for interactive states.

use crate::api::Color;

/// Partial style that only overrides specific properties.
///
/// Used for hover/focus/selected/pressed/disabled states where you only want
/// to change specific properties, not replace the entire style. Properties
/// set to `None` are not changed; properties set to `Some(value)` override
/// the base style.
///
/// # Examples
///
/// ```ignore
/// use lumina::{StyleOverride, Color};
///
/// // Hover effect: lighten background and add outline
/// let hover = StyleOverride::new()
///     .background(Color::from_hex(0x60A5FA))
///     .outline(2.0, Color::from_hex(0x93C5FD));
///
/// // Pressed effect: darken and scale down slightly
/// let pressed = StyleOverride::new()
///     .background(Color::from_hex(0x2563EB))
///     .scale(0.98);
///
/// // Disabled effect: reduce opacity
/// let disabled = StyleOverride::new()
///     .opacity(0.5);
/// ```
#[derive(Debug, Clone, Default)]
pub struct StyleOverride {
    // === Visual Properties ===

    /// Background color override.
    pub background: Option<Color>,
    /// Border width override in pixels.
    pub border_width: Option<f32>,
    /// Border color override.
    pub border_color: Option<Color>,
    /// Shadow blur radius override.
    pub shadow_softness: Option<f32>,
    /// Shadow color override.
    pub shadow_color: Option<Color>,
    /// Shadow offset override [x, y].
    pub shadow_offset: Option<[f32; 2]>,
    /// Corner radii override [top-left, top-right, bottom-right, bottom-left].
    pub corner_radii: Option<[f32; 4]>,

    // === Transform Properties ===

    /// 3D scale override [x, y, z].
    pub scale_3d: Option<[f32; 3]>,
    /// 2D rotation override in radians.
    pub rotation: Option<f32>,
    /// Horizontal skew override.
    pub skew_x: Option<f32>,
    /// Translation offset override [x, y] in pixels.
    /// Useful for hover "lift" or press "push" effects.
    pub translation: Option<[f32; 2]>,

    // === Text Properties ===

    /// Text color override for this view's text content.
    pub text_color: Option<Color>,

    // === Color Adjustment Properties ===

    /// Brightness adjustment (-1.0 to 1.0).
    /// Positive values lighten, negative values darken.
    /// Applied to background color. 0.0 = no change.
    pub brightness: Option<f32>,
    /// Saturation adjustment (0.0 to 1.0+).
    /// 0.0 = grayscale, 1.0 = normal, >1.0 = oversaturated.
    /// Applied to background color.
    pub saturation: Option<f32>,

    // === Opacity ===

    /// Opacity multiplier (0.0 = transparent, 1.0 = opaque).
    /// Applied to the background color's alpha.
    pub opacity: Option<f32>,

    // === Backdrop Properties ===

    /// Backdrop blur radius override.
    /// Animates from the base style's blur (or 0.0) to this value.
    /// When the interpolated blur is > 0, backdrop is automatically enabled.
    pub backdrop_blur: Option<f32>,

    // === Outline (Focus Ring) Properties ===

    /// Outline width in pixels (for focus rings).
    pub outline_width: Option<f32>,
    /// Outline color.
    pub outline_color: Option<Color>,
    /// Gap between element border and outline.
    pub outline_offset: Option<f32>,
}

impl StyleOverride {
    /// Creates a new empty style override.
    #[inline]
    pub const fn new() -> Self {
        Self {
            background: None,
            border_width: None,
            border_color: None,
            shadow_softness: None,
            shadow_color: None,
            shadow_offset: None,
            corner_radii: None,
            scale_3d: None,
            rotation: None,
            skew_x: None,
            translation: None,
            text_color: None,
            brightness: None,
            saturation: None,
            opacity: None,
            backdrop_blur: None,
            outline_width: None,
            outline_color: None,
            outline_offset: None,
        }
    }

    /// Sets the background color override.
    #[inline]
    pub const fn background(mut self, color: Color) -> Self {
        self.background = Some(color);
        self
    }

    /// Sets the border override.
    #[inline]
    pub const fn border(mut self, width: f32, color: Color) -> Self {
        self.border_width = Some(width);
        self.border_color = Some(color);
        self
    }

    /// Sets the border width override.
    #[inline]
    pub const fn border_width(mut self, width: f32) -> Self {
        self.border_width = Some(width);
        self
    }

    /// Sets the border color override.
    #[inline]
    pub const fn border_color(mut self, color: Color) -> Self {
        self.border_color = Some(color);
        self
    }

    /// Sets the shadow override.
    #[inline]
    pub const fn shadow(mut self, softness: f32, color: Color, offset: [f32; 2]) -> Self {
        self.shadow_softness = Some(softness);
        self.shadow_color = Some(color);
        self.shadow_offset = Some(offset);
        self
    }

    /// Sets the shadow softness override.
    #[inline]
    pub const fn shadow_softness(mut self, softness: f32) -> Self {
        self.shadow_softness = Some(softness);
        self
    }

    /// Sets the shadow color override.
    #[inline]
    pub const fn shadow_color(mut self, color: Color) -> Self {
        self.shadow_color = Some(color);
        self
    }

    /// Sets the shadow offset override.
    #[inline]
    pub const fn shadow_offset(mut self, offset: [f32; 2]) -> Self {
        self.shadow_offset = Some(offset);
        self
    }

    /// Sets the corner radii override.
    #[inline]
    pub const fn corner_radii(mut self, radii: [f32; 4]) -> Self {
        self.corner_radii = Some(radii);
        self
    }

    /// Sets uniform corner radius override.
    #[inline]
    pub const fn corner_radius(mut self, radius: f32) -> Self {
        self.corner_radii = Some([radius; 4]);
        self
    }

    /// Sets uniform 3D scale override.
    #[inline]
    pub const fn scale(mut self, scale: f32) -> Self {
        self.scale_3d = Some([scale, scale, scale]);
        self
    }

    /// Sets 3D scale override.
    #[inline]
    pub const fn scale_3d(mut self, x: f32, y: f32, z: f32) -> Self {
        self.scale_3d = Some([x, y, z]);
        self
    }

    /// Sets rotation override in radians.
    #[inline]
    pub const fn rotation(mut self, radians: f32) -> Self {
        self.rotation = Some(radians);
        self
    }

    /// Sets rotation override in degrees.
    #[inline]
    pub fn rotation_degrees(mut self, degrees: f32) -> Self {
        self.rotation = Some(degrees * std::f32::consts::PI / 180.0);
        self
    }

    /// Sets horizontal skew override.
    #[inline]
    pub const fn skew(mut self, skew_x: f32) -> Self {
        self.skew_x = Some(skew_x);
        self
    }

    /// Sets translation offset override.
    ///
    /// Translation shifts the rendered element without affecting layout.
    /// Useful for hover "lift" or press "push" effects.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Lift element up on hover
    /// StyleOverride::new().translation(0.0, -4.0)
    /// ```
    #[inline]
    pub const fn translation(mut self, x: f32, y: f32) -> Self {
        self.translation = Some([x, y]);
        self
    }

    /// Sets text color override.
    ///
    /// Changes the text color for this view's text content during
    /// interactive states.
    #[inline]
    pub const fn text_color(mut self, color: Color) -> Self {
        self.text_color = Some(color);
        self
    }

    /// Sets brightness adjustment.
    ///
    /// Adjusts the brightness of the background color.
    /// - Positive values (0.0 to 1.0) lighten the color
    /// - Negative values (-1.0 to 0.0) darken the color
    /// - 0.0 = no change
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Lighten on hover
    /// StyleOverride::new().brightness(0.1)
    ///
    /// // Darken on press
    /// StyleOverride::new().brightness(-0.1)
    /// ```
    #[inline]
    pub const fn brightness(mut self, brightness: f32) -> Self {
        self.brightness = Some(brightness);
        self
    }

    /// Sets saturation adjustment.
    ///
    /// Adjusts the saturation of the background color.
    /// - 0.0 = grayscale
    /// - 1.0 = normal saturation
    /// - >1.0 = oversaturated
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Desaturate on disabled
    /// StyleOverride::new().saturation(0.3)
    /// ```
    #[inline]
    pub const fn saturation(mut self, saturation: f32) -> Self {
        self.saturation = Some(saturation);
        self
    }

    /// Sets opacity override.
    ///
    /// This multiplies with the background color's alpha. A value of 0.5
    /// makes the element 50% transparent.
    #[inline]
    pub const fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = Some(opacity);
        self
    }

    /// Sets the backdrop blur radius override.
    ///
    /// When animated, the blur radius smoothly interpolates from the base
    /// style's blur (or 0.0 if backdrop is disabled) to the target value.
    /// The backdrop effect is automatically enabled when blur > 0.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Add glass blur on press
    /// StyleOverride::new().backdrop_blur(10.0)
    /// ```
    #[inline]
    pub const fn backdrop_blur(mut self, blur: f32) -> Self {
        self.backdrop_blur = Some(blur);
        self
    }

    /// Sets the outline (focus ring) properties.
    ///
    /// Outlines render outside the element bounds, similar to CSS `outline`.
    #[inline]
    pub const fn outline(mut self, width: f32, color: Color) -> Self {
        self.outline_width = Some(width);
        self.outline_color = Some(color);
        self
    }

    /// Sets the outline width override.
    #[inline]
    pub const fn outline_width(mut self, width: f32) -> Self {
        self.outline_width = Some(width);
        self
    }

    /// Sets the outline color override.
    #[inline]
    pub const fn outline_color(mut self, color: Color) -> Self {
        self.outline_color = Some(color);
        self
    }

    /// Sets the gap between element border and outline.
    #[inline]
    pub const fn outline_offset(mut self, offset: f32) -> Self {
        self.outline_offset = Some(offset);
        self
    }

    /// Returns whether any property is set.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.background.is_none()
            && self.border_width.is_none()
            && self.border_color.is_none()
            && self.shadow_softness.is_none()
            && self.shadow_color.is_none()
            && self.shadow_offset.is_none()
            && self.corner_radii.is_none()
            && self.scale_3d.is_none()
            && self.rotation.is_none()
            && self.skew_x.is_none()
            && self.translation.is_none()
            && self.text_color.is_none()
            && self.brightness.is_none()
            && self.saturation.is_none()
            && self.opacity.is_none()
            && self.backdrop_blur.is_none()
            && self.outline_width.is_none()
            && self.outline_color.is_none()
            && self.outline_offset.is_none()
    }
}

// === Interpolation Helpers ===

/// Linear interpolation between two f32 values.
#[inline]
pub fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Linear interpolation between two fixed-size arrays.
#[inline]
pub fn lerp_array<const N: usize>(a: [f32; N], b: [f32; N], t: f32) -> [f32; N] {
    let mut result = a;
    for i in 0..N {
        result[i] = lerp_f32(a[i], b[i], t);
    }
    result
}
