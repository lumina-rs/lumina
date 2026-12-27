//! Partial style overrides for interactive states.

use crate::api::Color;
use crate::api::Rotation3D;
use crate::api::design::{DesignTokens, Radius};
use crate::api::filter::FilterChain;
use crate::backend::gradients::GradientDefinition;
use crate::backend::materials::Shadow;

use super::enums::{BlendMode, ResolvedDirection};
use super::resolved::{Resolved, neutral_radii, px4, steps4};

/// Corner radii stored inside a [`StyleOverride`], tracking whether corners are
/// declared physically (`[tl, tr, br, bl]`) or logically
/// (`[bs_is, bs_ie, be_ie, be_is]`).
#[derive(Debug, Clone, Copy, PartialEq)]
struct CornerRadiiOverride {
    radii: [Resolved<Radius>; 4],
    logical: bool,
}

impl CornerRadiiOverride {
    #[inline]
    const fn resolve(self, dir: ResolvedDirection) -> [Resolved<Radius>; 4] {
        if self.logical && matches!(dir, ResolvedDirection::Rtl) {
            [self.radii[1], self.radii[0], self.radii[3], self.radii[2]]
        } else {
            self.radii
        }
    }
}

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
///     .background(Color::hex(0x60A5FA))
///     .outline(2.0, Color::hex(0x93C5FD));
///
/// // Pressed effect: darken and scale down slightly
/// let pressed = StyleOverride::new()
///     .background(Color::hex(0x2563EB))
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
    ///
    /// Replaces the resting background color by interpolating toward this
    /// target. To layer a semi-transparent tint (such as a hover or press
    /// wash) on top of whatever background the view already has without
    /// dropping opacity mid-transition, use
    /// [`background_overlay`](Self::background_overlay).
    pub background: Option<Color>,
    /// Semi-transparent overlay composited over the resolved background (and
    /// fill gradients) in sRGB space.
    ///
    /// Unlike [`background`](Self::background), this preserves the resting
    /// fill and composites the tint on top: on [`Color::TRANSPARENT`] it
    /// produces the overlay directly, and on opaque or translucent surfaces
    /// it shifts monotonically without losing opacity mid-transition.
    pub background_overlay: Option<Color>,
    /// Border width override in pixels.
    pub border_width: Option<f32>,
    /// Border color override.
    pub border_color: Option<Color>,
    /// Box-shadow list override (whole list; animates element-wise when the
    /// count matches the base, otherwise swaps at the midpoint).
    pub box_shadows: Option<Vec<Shadow>>,
    /// CSS `filter` chain override. Replaces the base chain; during a transition
    /// it swaps at the midpoint (chains have no general element-wise blend).
    pub filter: Option<FilterChain>,
    /// Multi-stop fill gradient override.
    ///
    /// Blends stop-wise against the base style's `inline_gradient` when both
    /// agree on type, tile mode, color space, and stop count; otherwise it
    /// swaps at the midpoint. A base style with no gradient blends from its
    /// flat `background`, so a control can animate from a solid fill into a
    /// gradient one.
    ///
    /// [`brightness`](Self::brightness) and [`saturation`](Self::saturation)
    /// already adjust whatever fill a view has, and cover the common case of a
    /// state that merely lightens. Reach for this when the state changes *hue*
    /// — a neutral control washing blue on hover — which no brightness
    /// adjustment can express.
    pub inline_gradient: Option<Box<GradientDefinition>>,
    /// Corner radii override (physical or logical).
    corner_radii: Option<CornerRadiiOverride>,

    // === Transform Properties ===
    /// 3D scale override [x, y, z].
    pub scale_3d: Option<[f32; 3]>,
    /// 2D rotation override in radians.
    pub rotation: Option<f32>,
    /// 3D rotation override. Interpolates from the base style's rotation
    /// by quaternion slerp — the shortest arc, so a fold driven per-frame
    /// (e.g. launcher icons rolling in and out) stays smooth.
    pub rotation_3d: Option<Rotation3D>,
    /// Horizontal skew override.
    pub skew_x: Option<f32>,
    /// Translation offset override [x, y] in pixels.
    /// Useful for hover "lift" or press "push" effects.
    pub translation: Option<[f32; 2]>,
    /// Z-axis translation override in logical pixels (positive = toward viewer).
    pub translate_z: Option<f32>,
    /// Subtree scale override.
    /// When animated, smoothly interpolates the cascading scale factor.
    pub subtree_scale: Option<f32>,
    /// Subtree opacity override: dims the view, its text, and every
    /// descendant. See [`Style::subtree_opacity`](super::Style::subtree_opacity).
    pub subtree_opacity: Option<f32>,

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
    /// Opacity multiplier (0.0 = transparent, 1.0 = opaque) on everything
    /// the view's own box paints. See [`Style::opacity`](super::Style::opacity).
    pub opacity: Option<f32>,

    // === Pointer ===
    /// The cursor shown while the view is in this state — `Grabbing` on a
    /// surface being dragged, `NotAllowed` on a disabled control. Unlike the
    /// visual properties it does not interpolate: a cursor is one shape or
    /// another. See [`Style::cursor`](super::Style::cursor).
    pub cursor: Option<crate::api::CursorStyle>,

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

    // === Compositing ===
    /// Blend mode override (swaps discretely at the transition midpoint).
    pub blend_mode: Option<BlendMode>,
}

/// Invokes `$cb!` with the single canonical list of all [`StyleOverride`] fields
/// so `new`, `or`, and `is_empty` cannot drift out of sync.
macro_rules! with_override_fields {
    ($cb:ident) => {
        $cb!(
            background,
            background_overlay,
            border_width,
            border_color,
            box_shadows,
            filter,
            inline_gradient,
            corner_radii,
            scale_3d,
            rotation,
            rotation_3d,
            skew_x,
            translation,
            translate_z,
            subtree_scale,
            subtree_opacity,
            text_color,
            brightness,
            saturation,
            opacity,
            cursor,
            backdrop_blur,
            outline_width,
            outline_color,
            outline_offset,
            blend_mode,
        )
    };
}

impl StyleOverride {
    /// Creates a new empty style override.
    #[inline]
    pub const fn new() -> Self {
        macro_rules! init_none {
            ($($field:ident),* $(,)?) => {
                Self { $($field: None),* }
            };
        }
        with_override_fields!(init_none)
    }

    /// Sets the background color override (replaces the resting background).
    #[inline]
    pub const fn background(mut self, color: Color) -> Self {
        self.background = Some(color);
        self
    }

    /// Sets a semi-transparent overlay composited over the resolved background
    /// (and fill gradients) in sRGB space.
    ///
    /// Prefer this over [`background`](Self::background) for hover/press washes
    /// (`colors.hover_overlay`, `colors.press_overlay`) so opaque and
    /// translucent surfaces stay intact and transition monotonically instead of
    /// lerping alpha down toward the wash.
    #[inline]
    pub const fn background_overlay(mut self, color: Color) -> Self {
        self.background_overlay = Some(color);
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

    /// Sets the cursor shown while the view is in this state.
    #[inline]
    pub const fn cursor(mut self, cursor: crate::api::CursorStyle) -> Self {
        self.cursor = Some(cursor);
        self
    }

    /// Sets a single drop-shadow override, replacing any existing list.
    #[inline]
    pub fn shadow(mut self, softness: f32, color: Color, offset: [f32; 2]) -> Self {
        self.box_shadows = Some(vec![Shadow {
            offset,
            blur: softness,
            spread: 0.0,
            color,
            inset: false,
        }]);
        self
    }

    /// Sets the CSS `box-shadow` list override.
    #[inline]
    pub fn box_shadow(mut self, shadows: impl Into<Vec<Shadow>>) -> Self {
        self.box_shadows = Some(shadows.into());
        self
    }

    /// Sets the multi-stop fill gradient override.
    #[inline]
    pub fn inline_gradient(mut self, gradient: GradientDefinition) -> Self {
        self.inline_gradient = Some(Box::new(gradient));
        self
    }

    /// Sets the CSS `filter` chain override.
    #[inline]
    pub fn filter(mut self, chain: impl Into<FilterChain>) -> Self {
        self.filter = Some(chain.into());
        self
    }

    /// Sets the corner radii override, [top-left, top-right, bottom-right,
    /// bottom-left].
    #[inline]
    pub const fn corner_radii(mut self, radii: [Radius; 4]) -> Self {
        self.corner_radii = Some(CornerRadiiOverride {
            radii: neutral_radii(radii),
            logical: false,
        });
        self
    }

    /// Sets the corner radii override using logical corners:
    /// `[block_start_inline_start, block_start_inline_end, block_end_inline_end, block_end_inline_start]`.
    #[inline]
    pub const fn corner_radii_logical(
        mut self,
        block_start_inline_start: Radius,
        block_start_inline_end: Radius,
        block_end_inline_end: Radius,
        block_end_inline_start: Radius,
    ) -> Self {
        self.corner_radii = Some(CornerRadiiOverride {
            radii: neutral_radii([
                block_start_inline_start,
                block_start_inline_end,
                block_end_inline_end,
                block_end_inline_start,
            ]),
            logical: true,
        });
        self
    }

    /// Sets one corner radius override for all four corners.
    #[inline]
    pub const fn corner_radius(mut self, radius: Radius) -> Self {
        self.corner_radii = Some(CornerRadiiOverride {
            radii: neutral_radii([radius; 4]),
            logical: false,
        });
        self
    }

    /// The corner radii override in logical pixels (resolved in LTR).
    #[inline]
    pub const fn corner_radii_px(&self) -> Option<[f32; 4]> {
        self.corner_radii_px_for(ResolvedDirection::Ltr)
    }

    /// The corner radii override in logical pixels resolved for `dir`.
    #[inline]
    pub const fn corner_radii_px_for(&self, dir: ResolvedDirection) -> Option<[f32; 4]> {
        match &self.corner_radii {
            Some(radii) => {
                let resolved = radii.resolve(dir);
                Some(px4(&resolved))
            }
            None => None,
        }
    }

    /// The declared corner radius steps of the override (resolved in LTR).
    #[inline]
    pub const fn corner_radius_steps(&self) -> Option<[Radius; 4]> {
        self.corner_radius_steps_for(ResolvedDirection::Ltr)
    }

    /// The declared corner radius steps of the override resolved for `dir`.
    #[inline]
    pub const fn corner_radius_steps_for(&self, dir: ResolvedDirection) -> Option<[Radius; 4]> {
        match &self.corner_radii {
            Some(radii) => {
                let resolved = radii.resolve(dir);
                Some(steps4(&resolved))
            }
            None => None,
        }
    }

    /// Resolves the override's radius steps against `tokens`.
    pub(crate) fn resolve_design_tokens(&mut self, tokens: &DesignTokens) {
        if let Some(ref mut cr) = self.corner_radii {
            for corner in &mut cr.radii {
                corner.resolve(tokens);
            }
        }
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

    /// Sets the 3D rotation override.
    ///
    /// Interpolates from the base style's `rotation_3d` by quaternion
    /// slerp, so animated transitions take the shortest arc.
    #[inline]
    pub const fn rotation_3d(mut self, rotation: Rotation3D) -> Self {
        self.rotation_3d = Some(rotation);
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

    /// Sets Z-axis translation override in logical pixels (positive moves
    /// toward the viewer). Interpolates linearly from the base style's
    /// `translate_z`.
    #[inline]
    pub const fn translate_z(mut self, z: f32) -> Self {
        self.translate_z = Some(z);
        self
    }

    /// Sets subtree scale override.
    ///
    /// When animated, smoothly interpolates the cascading scale factor
    /// for all descendants.
    #[inline]
    pub const fn subtree_scale(mut self, scale: f32) -> Self {
        self.subtree_scale = Some(scale);
        self
    }

    /// Sets the subtree opacity override: the whole element fades, text and
    /// descendants included, unlike the background-only
    /// [`opacity`](Self::opacity).
    #[inline]
    pub const fn subtree_opacity(mut self, opacity: f32) -> Self {
        self.subtree_opacity = Some(opacity);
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
    /// Multiplies the base [`Style::opacity`](super::Style::opacity). A value
    /// of 0.5 makes the element's own box 50% transparent, image included.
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

    /// Sets the blend mode override (CSS `mix-blend-mode`).
    ///
    /// Swaps discretely at the transition midpoint (`t >= 0.5`).
    #[inline]
    pub const fn blend_mode(mut self, mode: BlendMode) -> Self {
        self.blend_mode = Some(mode);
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

    /// The absolute animatable fields of `style`, as an override that
    /// reproduces them — the "return to the built style" target for a
    /// keyframe stop that leaves a field out.
    ///
    /// Relative overrides (`opacity`, `brightness`, `saturation`,
    /// `background_overlay`) modify the built value rather than replace it, so
    /// none of those are captured; nor is a gradient or text colour the built
    /// style lacks.
    pub fn from_style(style: &super::Style) -> Self {
        let (border_width, border_color) =
            style.border_edges()[0].unwrap_or((0.0, Color::TRANSPARENT));
        Self {
            // A base style's cursor is not a state's override of it: the
            // cursor a view shows at rest already comes from that style.
            cursor: None,
            background: Some(style.background),
            background_overlay: None,
            border_width: Some(border_width),
            border_color: Some(border_color),
            box_shadows: Some(style.box_shadows().to_vec()),
            filter: Some(style.filter_chain().clone()),
            inline_gradient: style.inline_gradient_ref().map(|g| Box::new(g.clone())),
            corner_radii: Some(CornerRadiiOverride {
                radii: style.corner_radii,
                logical: style.corner_radii_is_logical(),
            }),
            scale_3d: Some(style.scale_3d_val()),
            rotation: Some(style.rotation),
            rotation_3d: Some(style.rotation_3d_val()),
            skew_x: Some(style.skew_x),
            translation: Some(style.translation),
            translate_z: Some(style.translate_z_val()),
            subtree_scale: Some(style.subtree_scale),
            subtree_opacity: Some(style.subtree_opacity),
            text_color: style.text_color,
            brightness: None,
            saturation: None,
            opacity: None,
            backdrop_blur: Some(if style.backdrop {
                style.backdrop_blur
            } else {
                0.0
            }),
            outline_width: Some(style.outline_width_val()),
            outline_color: Some(style.outline_color_val()),
            outline_offset: Some(style.outline_offset_val()),
            blend_mode: Some(style.get_blend_mode()),
        }
    }

    /// This override with every unset field taken from `fallback`.
    pub fn or(mut self, fallback: &Self) -> Self {
        macro_rules! fill {
            ($($field:ident),* $(,)?) => {
                $(if self.$field.is_none() {
                    self.$field = fallback.$field.clone();
                })*
            };
        }
        with_override_fields!(fill);
        self
    }

    /// Returns whether any property is set.
    #[inline]
    pub fn is_empty(&self) -> bool {
        macro_rules! all_none {
            ($($field:ident),* $(,)?) => {
                $(self.$field.is_none())&&*
            };
        }
        with_override_fields!(all_none)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Color, Style};

    // === lerp_f32 tests ===

    #[test]
    fn lerp_f32_at_zero() {
        assert_eq!(lerp_f32(10.0, 20.0, 0.0), 10.0);
    }

    #[test]
    fn lerp_f32_at_one() {
        assert_eq!(lerp_f32(10.0, 20.0, 1.0), 20.0);
    }

    #[test]
    fn lerp_f32_at_half() {
        assert_eq!(lerp_f32(10.0, 20.0, 0.5), 15.0);
    }

    #[test]
    fn lerp_f32_negative_values() {
        assert_eq!(lerp_f32(-10.0, 10.0, 0.5), 0.0);
    }

    #[test]
    fn lerp_f32_same_values() {
        assert_eq!(lerp_f32(5.0, 5.0, 0.7), 5.0);
    }

    // === lerp_array tests ===

    #[test]
    fn lerp_array_2() {
        let result = lerp_array([0.0, 10.0], [10.0, 20.0], 0.5);
        assert_eq!(result, [5.0, 15.0]);
    }

    #[test]
    fn lerp_array_4_at_zero() {
        let a = [1.0, 2.0, 3.0, 4.0];
        let b = [10.0, 20.0, 30.0, 40.0];
        assert_eq!(lerp_array(a, b, 0.0), a);
    }

    #[test]
    fn lerp_array_4_at_one() {
        let a = [1.0, 2.0, 3.0, 4.0];
        let b = [10.0, 20.0, 30.0, 40.0];
        assert_eq!(lerp_array(a, b, 1.0), b);
    }

    #[test]
    fn lerp_array_3() {
        let result = lerp_array([0.0, 0.0, 0.0], [1.0, 1.0, 1.0], 0.25);
        assert_eq!(result, [0.25, 0.25, 0.25]);
    }

    // === Individual builder method tests (uncovered properties) ===

    #[test]
    fn border_width_alone() {
        let so = StyleOverride::new().border_width(3.0);
        assert_eq!(so.border_width, Some(3.0));
        assert!(so.border_color.is_none());
        assert!(!so.is_empty());
    }

    #[test]
    fn border_color_alone() {
        let so = StyleOverride::new().border_color(Color::RED);
        assert_eq!(so.border_color, Some(Color::RED));
        assert!(so.border_width.is_none());
        assert!(!so.is_empty());
    }

    #[test]
    fn single_shadow_override() {
        let so = StyleOverride::new().shadow(8.0, Color::BLACK, [4.0, 4.0]);
        let shadows = so.box_shadows.as_ref().expect("shadow set");
        assert_eq!(shadows.len(), 1);
        assert_eq!(shadows[0].blur, 8.0);
        assert_eq!(shadows[0].offset, [4.0, 4.0]);
        assert!(!shadows[0].inset);
        assert!(!so.is_empty());
    }

    #[test]
    fn box_shadow_list_override() {
        let so = StyleOverride::new().box_shadow(vec![
            Shadow {
                offset: [0.0, 2.0],
                blur: 4.0,
                spread: 0.0,
                color: Color::BLACK,
                inset: false,
            },
            Shadow {
                offset: [0.0, 0.0],
                blur: 6.0,
                spread: 1.0,
                color: Color::BLACK,
                inset: true,
            },
        ]);
        let shadows = so.box_shadows.as_ref().expect("shadows set");
        assert_eq!(shadows.len(), 2);
        assert!(shadows[1].inset);
        assert!(!so.is_empty());
    }

    #[test]
    fn corner_radii_non_uniform() {
        let so = StyleOverride::new().corner_radii([
            Radius::Px(1.0),
            Radius::Px(2.0),
            Radius::Px(3.0),
            Radius::Px(4.0),
        ]);
        assert_eq!(so.corner_radii_px(), Some([1.0, 2.0, 3.0, 4.0]));
        assert!(!so.is_empty());
    }

    #[test]
    fn scale_3d_non_uniform() {
        let so = StyleOverride::new().scale_3d(1.0, 2.0, 0.5);
        assert_eq!(so.scale_3d, Some([1.0, 2.0, 0.5]));
        assert!(!so.is_empty());
    }

    #[test]
    fn rotation_radians() {
        let so = StyleOverride::new().rotation(std::f32::consts::PI);
        assert_eq!(so.rotation, Some(std::f32::consts::PI));
        assert!(!so.is_empty());
    }

    #[test]
    fn backdrop_blur_builder() {
        let so = StyleOverride::new().backdrop_blur(10.0);
        assert_eq!(so.backdrop_blur, Some(10.0));
        assert!(!so.is_empty());
    }

    #[test]
    fn outline_width_alone() {
        let so = StyleOverride::new().outline_width(2.0);
        assert_eq!(so.outline_width, Some(2.0));
        assert!(so.outline_color.is_none());
        assert!(!so.is_empty());
    }

    #[test]
    fn outline_color_alone() {
        let so = StyleOverride::new().outline_color(Color::BLUE);
        assert_eq!(so.outline_color, Some(Color::BLUE));
        assert!(so.outline_width.is_none());
        assert!(!so.is_empty());
    }

    #[test]
    fn outline_offset_builder() {
        let so = StyleOverride::new().outline_offset(4.0);
        assert_eq!(so.outline_offset, Some(4.0));
        assert!(!so.is_empty());
    }

    // === is_empty edge cases ===

    #[test]
    fn is_empty_each_single_property() {
        // Every single field should make is_empty false
        assert!(!StyleOverride::new().background(Color::RED).is_empty());
        assert!(
            !StyleOverride::new()
                .background_overlay(Color::WHITE.with_alpha(0.05))
                .is_empty()
        );
        assert!(!StyleOverride::new().border_width(1.0).is_empty());
        assert!(!StyleOverride::new().border_color(Color::RED).is_empty());
        assert!(
            !StyleOverride::new()
                .shadow(1.0, Color::RED, [1.0, 1.0])
                .is_empty()
        );
        assert!(
            !StyleOverride::new()
                .corner_radius(Radius::Px(1.0))
                .is_empty()
        );
        assert!(!StyleOverride::new().scale(1.0).is_empty());
        assert!(!StyleOverride::new().rotation(1.0).is_empty());
        assert!(
            !StyleOverride::new()
                .rotation_3d(Rotation3D::rotate_x(45.0))
                .is_empty()
        );
        assert!(!StyleOverride::new().skew(1.0).is_empty());
        assert!(!StyleOverride::new().translation(1.0, 1.0).is_empty());
        assert!(!StyleOverride::new().subtree_scale(2.0).is_empty());
        assert!(!StyleOverride::new().text_color(Color::RED).is_empty());
        assert!(!StyleOverride::new().brightness(0.1).is_empty());
        assert!(!StyleOverride::new().saturation(0.5).is_empty());
        assert!(!StyleOverride::new().opacity(0.5).is_empty());
        assert!(!StyleOverride::new().backdrop_blur(5.0).is_empty());
        assert!(!StyleOverride::new().outline_width(1.0).is_empty());
        assert!(!StyleOverride::new().outline_color(Color::RED).is_empty());
        assert!(!StyleOverride::new().outline_offset(1.0).is_empty());
        assert!(
            !StyleOverride::new()
                .filter(crate::api::Filter::Blur(3.0))
                .is_empty()
        );
    }

    // === apply_override tests for uncovered paths ===

    #[test]
    fn apply_override_at_t_zero_matches_base() {
        let base = Style::new()
            .background(Color::RED)
            .corner_radius(Radius::Px(8.0));
        let so = StyleOverride::new()
            .background(Color::BLUE)
            .corner_radius(Radius::Px(16.0))
            .scale(0.5)
            .opacity(0.5);
        let result = base.apply_override(&so, 0.0);
        assert_eq!(result.background, base.background);
        assert_eq!(result.corner_radii, base.corner_radii);
        assert_eq!(result.scale_3d_val(), base.scale_3d_val());
    }

    #[test]
    fn apply_override_at_t_half_is_midpoint() {
        let base = Style::new().corner_radius(Radius::Px(0.0));
        let so = StyleOverride::new().corner_radius(Radius::Px(20.0));
        let result = base.apply_override(&so, 0.5);
        for r in result.corner_radii_px() {
            assert!((r - 10.0).abs() < 0.001);
        }
    }

    #[test]
    fn apply_override_corner_radii_non_uniform() {
        let base = Style::new().corner_radius(Radius::Px(0.0));
        let so = StyleOverride::new().corner_radii([
            Radius::Px(4.0),
            Radius::Px(8.0),
            Radius::Px(12.0),
            Radius::Px(16.0),
        ]);
        let result = base.apply_override(&so, 1.0);
        assert!((result.corner_radii_px()[0] - 4.0).abs() < 0.001);
        assert!((result.corner_radii_px()[1] - 8.0).abs() < 0.001);
        assert!((result.corner_radii_px()[2] - 12.0).abs() < 0.001);
        assert!((result.corner_radii_px()[3] - 16.0).abs() < 0.001);
    }

    #[test]
    fn apply_override_text_color_without_base_keeps_base_at_rest() {
        let base = Style::new();
        let so = StyleOverride::new().text_color(Color::WHITE);
        assert_eq!(base.apply_override(&so, 0.0).text_color, None);
        assert_eq!(base.apply_override(&so, 0.5).text_color, Some(Color::WHITE));
    }

    #[test]
    fn apply_override_opacity() {
        let base = Style::new().background(Color::linear(1.0, 0.0, 0.0, 1.0));
        let so = StyleOverride::new().opacity(0.5);
        let result = base.apply_override(&so, 1.0);
        // The override multiplies the base opacity; the colour is untouched.
        assert!((result.opacity - 0.5).abs() < 0.001);
        assert_eq!(result.background.alpha(), 1.0);
    }

    #[test]
    fn apply_override_opacity_at_half_t() {
        let base = Style::new().background(Color::linear(1.0, 0.0, 0.0, 1.0));
        let so = StyleOverride::new().opacity(0.0);
        // target = 1.0 * 0.0 = 0.0, lerp(1.0, 0.0, 0.5) = 0.5
        let result = base.apply_override(&so, 0.5);
        assert!((result.opacity - 0.5).abs() < 0.001);
    }

    #[test]
    fn apply_override_backdrop_blur_enables_backdrop() {
        let base = Style::new(); // backdrop = false
        let so = StyleOverride::new().backdrop_blur(10.0);
        let result = base.apply_override(&so, 1.0);
        assert!(result.backdrop);
        assert!((result.backdrop_blur - 10.0).abs() < 0.001);
    }

    #[test]
    fn apply_override_backdrop_blur_at_zero_stays_disabled() {
        let base = Style::new();
        let so = StyleOverride::new().backdrop_blur(10.0);
        let result = base.apply_override(&so, 0.0);
        // lerp(0.0, 10.0, 0.0) = 0.0, so backdrop should stay disabled
        assert!(!result.backdrop);
    }

    #[test]
    fn apply_override_outline_properties() {
        let base = Style::new();
        let so = StyleOverride::new()
            .outline_width(3.0)
            .outline_color(Color::BLUE)
            .outline_offset(2.0);
        let result = base.apply_override(&so, 1.0);
        assert!((result.outline_width_val() - 3.0).abs() < 0.001);
        assert!((result.outline_offset_val() - 2.0).abs() < 0.001);
        // Outline color should be Blue (lerp from default transparent)
        assert!((result.outline_color_val().linear_b() - Color::BLUE.linear_b()).abs() < 0.001);
    }

    #[test]
    fn apply_override_border_width_alone() {
        let base = Style::new();
        let so = StyleOverride::new().border_width(4.0);
        let result = base.apply_override(&so, 1.0);
        // All edges should have width 4.0
        for edge in result.border_edges() {
            assert!((edge.unwrap().0 - 4.0).abs() < 0.001);
        }
    }

    #[test]
    fn apply_override_border_color_alone() {
        let base = Style::new().border(2.0, Color::BLACK);
        let so = StyleOverride::new().border_color(Color::RED);
        let result = base.apply_override(&so, 1.0);
        // Width preserved, color changed
        let top = result.border_edges()[0].unwrap();
        assert!((top.0 - 2.0).abs() < 0.001);
        let c = top.1;
        assert!((c.linear_r() - Color::RED.linear_r()).abs() < 0.001);
    }

    #[test]
    fn apply_override_shadow_fully_applied_at_t1() {
        let base = Style::new();
        let so = StyleOverride::new().shadow(12.0, Color::RED, [5.0, 5.0]);
        let result = base.apply_override(&so, 1.0);
        assert_eq!(result.box_shadows().len(), 1);
        assert!((result.box_shadows()[0].blur - 12.0).abs() < 0.001);
        assert_eq!(result.box_shadows()[0].offset, [5.0, 5.0]);
    }

    #[test]
    fn apply_override_shadow_interpolates_when_counts_match() {
        // Base has one shadow; override animates it — element-wise lerp.
        let base = Style::new().shadow(4.0, Color::BLACK, [0.0, 0.0]);
        let so = StyleOverride::new().shadow(12.0, Color::BLACK, [0.0, 8.0]);
        let mid = base.apply_override(&so, 0.5);
        assert_eq!(mid.box_shadows().len(), 1);
        assert!((mid.box_shadows()[0].blur - 8.0).abs() < 0.001);
        assert!((mid.box_shadows()[0].offset[1] - 4.0).abs() < 0.001);
    }

    #[test]
    fn apply_override_filter_swaps_at_midpoint() {
        use crate::api::Filter;
        // Base greyscales; override blurs. There is no element-wise blend across
        // the colour/spatial divide, so the chain swaps discretely at t = 0.5.
        let base = Style::new().filter(Filter::Grayscale(1.0));
        let so = StyleOverride::new().filter(Filter::Blur(5.0));

        let before = base.apply_override(&so, 0.25);
        assert_eq!(
            before.filter_chain().filters().to_vec(),
            vec![Filter::Grayscale(1.0)]
        );

        let after = base.apply_override(&so, 0.75);
        assert_eq!(
            after.filter_chain().filters().to_vec(),
            vec![Filter::Blur(5.0)]
        );
    }

    #[test]
    fn filter_participates_in_visual_hash() {
        use crate::api::Filter;
        // The filter must feed the visual hash, or a filter change would not
        // invalidate the layer cache (Phase B).
        let none = Style::new();
        let blurred = Style::new().filter(Filter::Blur(4.0));
        let blurred_again = Style::new().filter(Filter::Blur(4.0));
        let graded = Style::new().filter(Filter::Grayscale(1.0));

        assert_ne!(none.visual_hash(), blurred.visual_hash());
        assert_ne!(blurred.visual_hash(), graded.visual_hash());
        assert_eq!(blurred.visual_hash(), blurred_again.visual_hash());
    }

    #[test]
    fn box_sizing_participates_in_visual_hash() {
        use crate::api::BoxSizing;
        let border_box = Style::new().box_sizing(BoxSizing::BorderBox);
        let content_box = Style::new().box_sizing(BoxSizing::ContentBox);

        assert_ne!(border_box.layout_hash(), content_box.layout_hash());
        assert_ne!(border_box.visual_hash(), content_box.visual_hash());
    }

    #[test]
    fn apply_override_scale_3d_non_uniform() {
        let base = Style::new();
        let so = StyleOverride::new().scale_3d(2.0, 0.5, 1.0);
        let result = base.apply_override(&so, 1.0);
        assert!((result.scale_3d_val()[0] - 2.0).abs() < 0.001);
        assert!((result.scale_3d_val()[1] - 0.5).abs() < 0.001);
        assert!((result.scale_3d_val()[2] - 1.0).abs() < 0.001);
    }

    #[test]
    fn apply_override_partial_leaves_others_unchanged() {
        let base = Style::new()
            .background(Color::RED)
            .corner_radius(Radius::Px(8.0));
        let so = StyleOverride::new().corner_radius(Radius::Px(16.0));
        let result = base.apply_override(&so, 1.0);
        // Background unchanged
        assert_eq!(result.background, base.background);
        // Corner radii changed
        for r in result.corner_radii_px() {
            assert!((r - 16.0).abs() < 0.001);
        }
    }

    #[test]
    fn apply_override_rotation_radians() {
        let base = Style::new();
        let so = StyleOverride::new().rotation(std::f32::consts::FRAC_PI_2);
        let result = base.apply_override(&so, 1.0);
        assert!((result.rotation - std::f32::consts::FRAC_PI_2).abs() < 0.001);
    }
}
