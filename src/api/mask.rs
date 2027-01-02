//! Texture-based alpha and luminance masking configuration.
//!
//! [`TextureMaskConfig`] masks a [`View`](crate::View) and its entire subtree
//! (backgrounds, images, gradients, borders, backdrop blur, text, and child
//! views) using any [`TextureId`] — including loaded PNG/WebP/SVG images,
//! procedural RGBA8 textures, animated textures, [`GpuCanvas`](crate::GpuCanvas),
//! and foreign textures.
//!
//! For hard-edge geometric clipping, see [`Style::clip_shape`](crate::Style::clip_shape).
//! For feathered SDF shape masking, see [`Style::alpha_mask`](crate::Style::alpha_mask).

use std::hash::{Hash, Hasher};

use super::TextureId;

/// Maximum blur radius (in logical pixels) accepted by
/// [`TextureMaskConfig::blur`] and [`ViewMaskConfig::blur`]. Larger radii clamp
/// here to bound GPU blur work.
pub const MAX_MASK_BLUR_RADIUS: f32 = 64.0;

/// Maximum nesting depth for stencil-based [`Style::clip_shape`](crate::Style::clip_shape)
/// masks.
///
/// Matches the 8-bit hardware stencil range (`1..=255` in `TextureFormat::Stencil8`,
/// with `0` reserved for cleared pixels outside the clip). Any clip shape nested
/// deeper than this limit is dropped (content still draws clipped to the first
/// 255 ancestor shapes) and reported as [`Dropped::StencilMaskDepth`](crate::compositor::Dropped::StencilMaskDepth).
pub const MAX_STENCIL_MASK_DEPTH: u8 = u8::MAX;

/// How a mask texture maps onto the masked element's layout box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum MaskFit {
    /// Stretch the mask texture to fill the element's bounds exactly.
    #[default]
    Fill,
    /// Scale uniformly to cover the element, cropping excess while preserving
    /// aspect ratio.
    Cover,
    /// Scale uniformly to fit inside the element, preserving aspect ratio.
    /// Pixels outside the fitted mask evaluate to `0.0` (or `1.0` when inverted).
    Contain,
    /// Place the mask at its natural size (1 texel = 1 logical pixel) starting
    /// at the element's top-left corner plus [`TextureMaskConfig::offset`].
    /// Pixels outside the mask evaluate to `0.0` (or `1.0` when inverted).
    None,
}

impl MaskFit {
    /// Stable shader integer discriminant (`0=Fill, 1=Cover, 2=Contain, 3=None`).
    #[inline]
    pub(crate) const fn to_u32(self) -> u32 {
        match self {
            Self::Fill => 0,
            Self::Cover => 1,
            Self::Contain => 2,
            Self::None => 3,
        }
    }
}

/// Which channel(s) of the mask texture determine element visibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum MaskMode {
    /// Use the mask texture's alpha channel (`sample.a`).
    #[default]
    Alpha,
    /// Use the mask texture's linear Rec. 709 luminance weighted by alpha:
    /// `(0.2126 * R + 0.7152 * G + 0.0722 * B) * A` (CSS Masking Level 1).
    Luminance,
}

impl MaskMode {
    /// Stable shader integer discriminant (`0=Alpha, 1=Luminance`).
    #[inline]
    pub(crate) const fn to_u32(self) -> u32 {
        match self {
            Self::Alpha => 0,
            Self::Luminance => 1,
        }
    }
}

/// Configuration for texture-based alpha or luminance masking.
///
/// Controls how a [`TextureId`] modulates the opacity of a view and its
/// descendants. Where the evaluated mask is `1.0`, content is fully visible;
/// where it is `0.0`, content is hidden.
///
/// # Example
///
/// ```ignore
/// use lumina::{MaskFit, Style, TextureMaskConfig, View};
///
/// let view = View::new()
///     .style(Style::new().size(200.0, 200.0))
///     .texture_mask_config(
///         TextureMaskConfig::new(mask_tex)
///             .fit(MaskFit::Contain)
///             .luminance()
///             .blur(8.0),
///     )
///     .child(content);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct TextureMaskConfig {
    /// Mask texture ID. [`TextureId::NONE`] disables masking.
    pub texture: TextureId,
    /// How the mask fits within the element's bounds (default: [`MaskFit::Fill`]).
    pub fit: MaskFit,
    /// Offset from the element's top-left corner, in logical pixels.
    pub offset: (f32, f32),
    /// Invert the evaluated mask (`1.0 - mask`), rendering where the mask is
    /// transparent (punching a hole).
    pub invert: bool,
    /// Gaussian blur radius applied to the evaluated mask before compositing,
    /// in logical pixels (`0.0` = sharp, clamped to `0.0..=MAX_MASK_BLUR_RADIUS`).
    pub blur_radius: f32,
    /// How to interpret the mask texture (default: [`MaskMode::Alpha`]).
    pub mode: MaskMode,
}

impl Default for TextureMaskConfig {
    #[inline]
    fn default() -> Self {
        Self::new(TextureId::NONE)
    }
}

impl TextureMaskConfig {
    /// Creates a texture mask configuration using `texture` with default
    /// settings ([`MaskFit::Fill`], [`MaskMode::Alpha`], no offset, no blur,
    /// not inverted).
    #[inline]
    pub const fn new(texture: TextureId) -> Self {
        Self {
            texture,
            fit: MaskFit::Fill,
            offset: (0.0, 0.0),
            invert: false,
            blur_radius: 0.0,
            mode: MaskMode::Alpha,
        }
    }

    /// Sets how the mask texture fits within the element's layout box.
    #[inline]
    pub const fn fit(mut self, fit: MaskFit) -> Self {
        self.fit = fit;
        self
    }

    /// Sets the mask offset in logical pixels relative to the element's
    /// top-left corner.
    #[inline]
    pub const fn offset(mut self, x: f32, y: f32) -> Self {
        self.offset = (x, y);
        self
    }

    /// Inverts the evaluated mask (`1.0 - mask`).
    #[inline]
    pub const fn invert(mut self) -> Self {
        self.invert = true;
        self
    }

    /// Sets whether the evaluated mask is inverted (`1.0 - mask`).
    #[inline]
    pub const fn inverted(mut self, invert: bool) -> Self {
        self.invert = invert;
        self
    }

    /// Sets the mask blur radius in logical pixels, clamped to
    /// `0.0..=MAX_MASK_BLUR_RADIUS` (non-finite values become `0.0`).
    #[inline]
    pub fn blur(mut self, radius: f32) -> Self {
        self.blur_radius = if radius.is_finite() {
            radius.clamp(0.0, MAX_MASK_BLUR_RADIUS)
        } else {
            0.0
        };
        self
    }

    /// Sets how mask channels are interpreted ([`MaskMode::Alpha`] or
    /// [`MaskMode::Luminance`]).
    #[inline]
    pub const fn mode(mut self, mode: MaskMode) -> Self {
        self.mode = mode;
        self
    }

    /// Interprets the mask texture's luminance as alpha ([`MaskMode::Luminance`]).
    #[inline]
    pub const fn luminance(mut self) -> Self {
        self.mode = MaskMode::Luminance;
        self
    }

    /// Interprets the mask texture's alpha channel directly ([`MaskMode::Alpha`]).
    #[inline]
    pub const fn alpha(mut self) -> Self {
        self.mode = MaskMode::Alpha;
        self
    }

    /// Clamped blur radius (`0.0..=MAX_MASK_BLUR_RADIUS`) safe even if a caller
    /// mutated the public `blur_radius` field directly.
    #[inline]
    pub(crate) fn effective_blur_radius(&self) -> f32 {
        if self.blur_radius.is_finite() {
            self.blur_radius.clamp(0.0, MAX_MASK_BLUR_RADIUS)
        } else {
            0.0
        }
    }

    /// Hashes all mask configuration fields deterministically (using bit
    /// patterns for floats).
    #[inline]
    pub(crate) fn hash_params(&self, hasher: &mut impl Hasher) {
        self.texture.0.hash(hasher);
        self.fit.hash(hasher);
        self.offset.0.to_bits().hash(hasher);
        self.offset.1.to_bits().hash(hasher);
        self.invert.hash(hasher);
        self.effective_blur_radius().to_bits().hash(hasher);
        self.mode.hash(hasher);
    }
}

/// Configuration for view-based masking ([`View::mask_with`](crate::View::mask_with)).
///
/// Controls how a mask [`View`](crate::View)'s rendered output modulates the
/// opacity of a target view and its descendants. Where the evaluated mask is
/// `1.0`, content is fully visible; where it is `0.0`, content is hidden.
///
/// # Example
///
/// ```ignore
/// use lumina::{Color, View, ViewMaskConfig};
///
/// let view = View::new()
///     .size(200.0, 100.0)
///     .gradient(Color::RED, Color::BLUE)
///     .mask_with(
///         View::new()
///             .fill_pane()
///             .gradient(Color::WHITE, Color::BLACK),
///         ViewMaskConfig::new().luminance().blur(4.0),
///     );
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ViewMaskConfig {
    /// How to interpret the rendered mask view (default: [`MaskMode::Alpha`]).
    pub mode: MaskMode,
    /// Invert the evaluated mask (`1.0 - mask`), rendering where the mask view
    /// is transparent (punching a hole).
    pub invert: bool,
    /// Gaussian blur radius applied to the evaluated mask before compositing,
    /// in logical pixels (`0.0` = sharp, clamped to `0.0..=MAX_MASK_BLUR_RADIUS`).
    pub blur_radius: f32,
    /// Offset of the mask view's rendered output relative to the masked
    /// element's top-left corner, in logical pixels.
    pub offset: (f32, f32),
}

impl Default for ViewMaskConfig {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl ViewMaskConfig {
    /// Creates a view mask configuration with default settings
    /// ([`MaskMode::Alpha`], not inverted, sharp edges, zero offset).
    #[inline]
    pub const fn new() -> Self {
        Self {
            mode: MaskMode::Alpha,
            invert: false,
            blur_radius: 0.0,
            offset: (0.0, 0.0),
        }
    }

    /// Sets how mask channels are interpreted ([`MaskMode::Alpha`] or
    /// [`MaskMode::Luminance`]).
    #[inline]
    pub const fn mode(mut self, mode: MaskMode) -> Self {
        self.mode = mode;
        self
    }

    /// Interprets the rendered mask view's luminance as alpha ([`MaskMode::Luminance`]).
    #[inline]
    pub const fn luminance(mut self) -> Self {
        self.mode = MaskMode::Luminance;
        self
    }

    /// Interprets the rendered mask view's alpha channel directly ([`MaskMode::Alpha`]).
    #[inline]
    pub const fn alpha(mut self) -> Self {
        self.mode = MaskMode::Alpha;
        self
    }

    /// Inverts the evaluated mask (`1.0 - mask`).
    #[inline]
    pub const fn invert(mut self) -> Self {
        self.invert = true;
        self
    }

    /// Sets whether the evaluated mask is inverted (`1.0 - mask`).
    #[inline]
    pub const fn inverted(mut self, invert: bool) -> Self {
        self.invert = invert;
        self
    }

    /// Sets the mask blur radius in logical pixels, clamped to
    /// `0.0..=MAX_MASK_BLUR_RADIUS` (non-finite values become `0.0`).
    #[inline]
    pub fn blur(mut self, radius: f32) -> Self {
        self.blur_radius = if radius.is_finite() {
            radius.clamp(0.0, MAX_MASK_BLUR_RADIUS)
        } else {
            0.0
        };
        self
    }

    /// Sets the mask offset in logical pixels relative to the masked element's
    /// top-left corner.
    #[inline]
    pub const fn offset(mut self, x: f32, y: f32) -> Self {
        self.offset = (x, y);
        self
    }

    /// Clamped blur radius (`0.0..=MAX_MASK_BLUR_RADIUS`) safe even if a caller
    /// mutated the public `blur_radius` field directly.
    #[inline]
    pub(crate) fn effective_blur_radius(&self) -> f32 {
        if self.blur_radius.is_finite() {
            self.blur_radius.clamp(0.0, MAX_MASK_BLUR_RADIUS)
        } else {
            0.0
        }
    }

    /// Hashes all mask configuration fields deterministically (using bit
    /// patterns for floats).
    #[inline]
    pub(crate) fn hash_params(&self, hasher: &mut impl Hasher) {
        self.mode.hash(hasher);
        self.invert.hash(hasher);
        self.effective_blur_radius().to_bits().hash(hasher);
        self.offset.0.to_bits().hash(hasher);
        self.offset.1.to_bits().hash(hasher);
    }
}

/// Owned view-mask payload attached to a [`View`](crate::View) via
/// [`View::mask`](crate::View::mask) or [`View::mask_with`](crate::View::mask_with).
///
/// `view` is moved into [`ViewTree`](crate::layout::ViewTree)'s companion
/// mask-tree map on mount so mask subtrees never clone `View` and remain
/// completely isolated from main-tree layout, hit testing, focus, and a11y.
pub(crate) struct ViewMask {
    pub(crate) view: Option<super::View>,
    pub(crate) config: ViewMaskConfig,
    /// Structural + visual hash of the mask subtree and config computed at
    /// construction, so `SceneCache` invalidates whenever the mask view or
    /// config changes across rebuilds without needing to inspect the mounted
    /// mask tree.
    pub(crate) visual_hash: u64,
}

impl ViewMask {
    pub(crate) fn new(view: super::View, config: ViewMaskConfig) -> Self {
        let mut hasher = crate::hash::FastHasher::default();
        config.hash_params(&mut hasher);
        hash_mask_subtree(&view, &mut hasher);
        let visual_hash = hasher.finish();
        Self {
            view: Some(view),
            config,
            visual_hash,
        }
    }
}

fn hash_mask_subtree(view: &super::View, hasher: &mut impl Hasher) {
    view.style.visual_hash().hash(hasher);
    view.style.layout_hash().hash(hasher);
    if let Some(ref tc) = view.text_content {
        tc.text.hash(hasher);
        crate::api::text_content::hash_styled_spans(&tc.spans, hasher);
        tc.font_size.to_bits().hash(hasher);
        tc.line_height.to_bits().hash(hasher);
        std::mem::discriminant(&tc.overflow).hash(hasher);
        tc.align.hash(hasher);
        tc.valign.hash(hasher);
        tc.font_family.hash(hasher);
        tc.letter_spacing.to_bits().hash(hasher);
        tc.weight.map(|w| w.to_value()).hash(hasher);
        std::mem::discriminant(&tc.style).hash(hasher);
    }
    if let Some(ref vm) = view.view_mask {
        1u8.hash(hasher);
        vm.visual_hash.hash(hasher);
    } else {
        0u8.hash(hasher);
    }
    #[cfg(feature = "raster-images")]
    if let Some(ref r) = view.raster_image {
        r.hash.hash(hasher);
    }
    #[cfg(feature = "svg")]
    if let Some(ref s) = view.svg_image {
        s.hash.hash(hasher);
        s.template.hash(hasher);
    }
    view.children.len().hash(hasher);
    for child in &view.children {
        hash_mask_subtree(child, hasher);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_mask_config_defaults_and_builders() {
        let def = TextureMaskConfig::default();
        assert_eq!(def.texture, TextureId::NONE);
        assert_eq!(def.fit, MaskFit::Fill);
        assert_eq!(def.offset, (0.0, 0.0));
        assert!(!def.invert);
        assert_eq!(def.blur_radius, 0.0);
        assert_eq!(def.mode, MaskMode::Alpha);

        let cfg = TextureMaskConfig::new(TextureId(7))
            .fit(MaskFit::Contain)
            .offset(12.0, -4.0)
            .invert()
            .blur(16.0)
            .luminance();
        assert_eq!(cfg.texture, TextureId(7));
        assert_eq!(cfg.fit, MaskFit::Contain);
        assert_eq!(cfg.offset, (12.0, -4.0));
        assert!(cfg.invert);
        assert_eq!(cfg.blur_radius, 16.0);
        assert_eq!(cfg.mode, MaskMode::Luminance);
    }

    #[test]
    fn texture_mask_blur_radius_clamps_to_max_mask_blur_radius() {
        assert_eq!(
            TextureMaskConfig::new(TextureId(1)).blur(999.0).blur_radius,
            MAX_MASK_BLUR_RADIUS
        );
        assert_eq!(
            TextureMaskConfig::new(TextureId(1)).blur(-5.0).blur_radius,
            0.0
        );
        assert_eq!(
            TextureMaskConfig::new(TextureId(1))
                .blur(f32::NAN)
                .blur_radius,
            0.0
        );
        assert_eq!(
            TextureMaskConfig::new(TextureId(1))
                .blur(f32::INFINITY)
                .blur_radius,
            0.0
        );

        let mut direct = TextureMaskConfig::new(TextureId(1));
        direct.blur_radius = 250.0;
        assert_eq!(direct.effective_blur_radius(), MAX_MASK_BLUR_RADIUS);
    }

    #[test]
    fn view_mask_config_defaults_builders_and_blur_clamping() {
        let def = ViewMaskConfig::default();
        assert_eq!(def.mode, MaskMode::Alpha);
        assert!(!def.invert);
        assert_eq!(def.blur_radius, 0.0);
        assert_eq!(def.offset, (0.0, 0.0));

        let cfg = ViewMaskConfig::new()
            .luminance()
            .invert()
            .blur(12.0)
            .offset(5.0, -3.0);
        assert_eq!(cfg.mode, MaskMode::Luminance);
        assert!(cfg.invert);
        assert_eq!(cfg.blur_radius, 12.0);
        assert_eq!(cfg.offset, (5.0, -3.0));

        assert_eq!(
            ViewMaskConfig::new().blur(999.0).blur_radius,
            MAX_MASK_BLUR_RADIUS
        );
        assert_eq!(ViewMaskConfig::new().blur(-2.0).blur_radius, 0.0);
        assert_eq!(ViewMaskConfig::new().blur(f32::NAN).blur_radius, 0.0);
        assert_eq!(ViewMaskConfig::new().blur(f32::INFINITY).blur_radius, 0.0);

        let mut direct = ViewMaskConfig::new();
        direct.blur_radius = 120.0;
        assert_eq!(direct.effective_blur_radius(), MAX_MASK_BLUR_RADIUS);
    }
}
