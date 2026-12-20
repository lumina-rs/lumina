//! Style-related enums and small types.

/// Texture identifier for material system.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextureId(pub u32);

impl TextureId {
    /// No texture (pure vector rendering).
    pub const NONE: Self = Self(0);
}

/// Blend mode for compositing layers.
///
/// Blend modes control how a shape's color combines with the background.
/// These map to wgpu blend states for hardware-accelerated blending.
///
/// # Usage
///
/// Convert to a `wgpu::BlendState` with [`BlendMode::to_wgpu_blend_state`].
/// Quads with different blend modes must be rendered in separate batches.
///
/// # Example
/// ```ignore
/// // Additive glow effect
/// let glow = QuadInstance::new()
///     .color(1.0, 0.5, 0.0, 0.8)
///     .blend_mode(BlendMode::Additive);
///
/// // Darkening shadow overlay
/// let shadow = QuadInstance::new()
///     .color(0.0, 0.0, 0.0, 0.5)
///     .blend_mode(BlendMode::Multiply);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum BlendMode {
    /// Standard alpha blending (src over dst).
    /// Output = src * src_alpha + dst * (1 - src_alpha)
    #[default]
    Normal,

    /// Additive blending for light/glow effects.
    /// Output = src * src_alpha + dst
    /// Colors add together, brightening the result.
    Additive,

    /// Multiplicative blending for shadows/tinting.
    /// Output = src * dst
    /// Colors multiply, darkening the result.
    Multiply,

    /// Screen blending for soft highlights.
    /// Output = 1 - (1 - src) * (1 - dst)
    /// Inverted multiply - lightens without blowing out.
    Screen,
}

impl BlendMode {
    /// Converts to wgpu blend state.
    pub fn to_wgpu_blend_state(&self) -> wgpu::BlendState {
        match self {
            BlendMode::Normal => wgpu::BlendState::ALPHA_BLENDING,
            BlendMode::Additive => wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::SrcAlpha,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            },
            BlendMode::Multiply => wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Dst,
                    dst_factor: wgpu::BlendFactor::Zero,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::DstAlpha,
                    dst_factor: wgpu::BlendFactor::Zero,
                    operation: wgpu::BlendOperation::Add,
                },
            },
            BlendMode::Screen => wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrc,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
            },
        }
    }
}

/// Controls how content that overflows a View's bounds is handled.
///
/// This affects both layout and rendering. For layout, `Hidden` and `Scroll`
/// create scroll containers whose children don't force the parent to grow.
/// For rendering, both clip children to the container's bounds.
///
/// # Example
/// ```ignore
/// // Create a scrollable container
/// View::new()
///     .width(200.0)
///     .height(100.0)
///     .overflow(Overflow::Scroll)
///     .children(vec![
///         // This large child will be clipped and scrollable
///         View::new().width(400.0).height(200.0)
///     ]);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Overflow {
    /// Content that overflows the View bounds is visible (default).
    /// No clipping is applied. Children contribute to parent sizing.
    #[default]
    Visible,
    /// Content that overflows the View bounds is clipped/hidden.
    /// Children don't force the container to grow (auto min size is 0).
    Hidden,
    /// Content that overflows the View bounds is clipped and scrollable.
    /// Like `Hidden`, children don't force the container to grow.
    /// After layout, use [`ViewTree::content_size()`](crate::ViewTree::content_size) to read the content
    /// extent for scroll physics.
    Scroll,
}

impl Overflow {
    /// Returns `true` if this overflow mode clips children to the container bounds.
    pub fn clips(self) -> bool {
        matches!(self, Self::Hidden | Self::Scroll)
    }
}

/// Layout algorithm for a view's children.
///
/// Grid container builders on [`Style`](super::Style)
/// ([`grid_columns`](super::Style::grid_columns) and friends) set this to
/// `Grid` automatically; [`Style::grid`](super::Style::grid) exists for grids
/// with only implicit tracks. As in CSS, flex properties are inert on a grid
/// container and grid placement properties are inert on a flex child.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Display {
    /// Flexbox layout (default).
    #[default]
    Flex,
    /// CSS Grid layout — children are placed into tracks defined by the
    /// `grid_template_*` and `grid_auto_*` style properties.
    Grid,
}

/// Concrete inline layout and text direction after inheritance and
/// [`Direction::Auto`] resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ResolvedDirection {
    /// Left-to-right (default).
    #[default]
    Ltr,
    /// Right-to-left.
    Rtl,
}

impl ResolvedDirection {
    /// Returns `true` when this direction is right-to-left.
    #[inline]
    pub const fn is_rtl(self) -> bool {
        matches!(self, Self::Rtl)
    }

    /// Sign of the trailing inline edge along the physical X axis:
    /// `+1.0` in LTR (right) and `-1.0` in RTL (left).
    #[inline]
    pub const fn trailing_sign(self) -> f32 {
        match self {
            Self::Ltr => 1.0,
            Self::Rtl => -1.0,
        }
    }
}

/// Declared layout and text direction on a [`Style`](super::Style).
///
/// Leaving a style's direction unset (`None`) inherits the parent's
/// [`ResolvedDirection`] (defaulting to [`ResolvedDirection::Ltr`] at the
/// root). Setting [`Direction::Auto`] resolves from the first strong
/// directional character in the view's text content (UAX #9 P2/P3), falling
/// back to the inherited direction when none is found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Direction {
    /// Explicit left-to-right direction.
    Ltr,
    /// Explicit right-to-left direction.
    Rtl,
    /// Detect direction from the first strong directional character in text
    /// content (UAX #9), falling back to the inherited direction.
    Auto,
}

impl Direction {
    /// Resolves this declared direction given an `inherited` parent direction
    /// and optional text content (consulted only for [`Direction::Auto`]).
    #[inline]
    pub fn resolve(self, inherited: ResolvedDirection, text: Option<&str>) -> ResolvedDirection {
        match self {
            Self::Ltr => ResolvedDirection::Ltr,
            Self::Rtl => ResolvedDirection::Rtl,
            Self::Auto => text
                .and_then(detect_first_strong_direction)
                .unwrap_or(inherited),
        }
    }
}

/// Detects base direction from the first strong directional character in `text`
/// following UAX #9 rules P2/P3 (skipping directional isolate sequences
/// `LRI`/`RLI`/`FSI`…`PDI`).
///
/// Returns `None` when `text` contains no strong directional characters (empty,
/// numeric, punctuation, or whitespace only).
pub(crate) fn detect_first_strong_direction(text: &str) -> Option<ResolvedDirection> {
    use unicode_bidi::{BidiClass, bidi_class};

    let mut isolate_depth: usize = 0;
    for ch in text.chars() {
        match bidi_class(ch) {
            BidiClass::LRI | BidiClass::RLI | BidiClass::FSI => {
                isolate_depth = isolate_depth.saturating_add(1);
            }
            BidiClass::PDI => {
                isolate_depth = isolate_depth.saturating_sub(1);
            }
            BidiClass::L if isolate_depth == 0 => return Some(ResolvedDirection::Ltr),
            BidiClass::R | BidiClass::AL if isolate_depth == 0 => {
                return Some(ResolvedDirection::Rtl);
            }
            _ => {}
        }
    }
    None
}

/// Flex direction for layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum FlexDirection {
    /// Items are placed in a row (left to right).
    #[default]
    Row,
    /// Items are placed in a column (top to bottom).
    Column,
    /// Items are placed in a row, reversed (right to left).
    RowReverse,
    /// Items are placed in a column, reversed (bottom to top).
    ColumnReverse,
}

/// Alignment along the main axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum JustifyContent {
    /// Items are packed at the start.
    #[default]
    Start,
    /// Items are packed at the end.
    End,
    /// Items are centered.
    Center,
    /// Items are evenly distributed with space between them.
    SpaceBetween,
    /// Items are evenly distributed with space around them.
    SpaceAround,
    /// Items are evenly distributed with equal space.
    SpaceEvenly,
}

/// Alignment along the cross axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum AlignItems {
    /// Items are stretched to fill the container.
    #[default]
    Stretch,
    /// Items are packed at the start.
    Start,
    /// Items are packed at the end.
    End,
    /// Items are centered.
    Center,
}

/// How a container distributes free cross-axis space among its lines: a
/// grid's rows, or a wrapping flex container's lines (CSS `align-content`).
///
/// Only free space is distributed, so it shows when the container is taller
/// than its content needs, as when it fills a window or grows in a flex row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum AlignContent {
    /// Auto-sized lines grow to share the free space (CSS `normal`).
    #[default]
    Stretch,
    /// Lines keep their size and pack at the start.
    Start,
    /// Lines keep their size and pack at the end.
    End,
    /// Lines keep their size and are centered.
    Center,
    /// Lines keep their size; the free space goes between them.
    SpaceBetween,
    /// Lines keep their size; each gets equal space on either side.
    SpaceAround,
    /// Lines keep their size; every gap, edges included, is equal.
    SpaceEvenly,
}

/// Dimension value (fixed, percentage, or auto).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum Dimension {
    /// Automatic sizing based on content.
    #[default]
    Auto,
    /// Fixed size in pixels.
    Px(f32),
    /// Percentage of parent size.
    Percent(f32),
}

impl Dimension {
    /// Feeds this dimension's layout-relevant data into the given hasher.
    ///
    /// Uses `f32::to_bits()` for deterministic hashing of floating-point values.
    pub fn layout_hash(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        match self {
            Dimension::Auto => 0u8.hash(hasher),
            Dimension::Px(px) => {
                1u8.hash(hasher);
                px.to_bits().hash(hasher);
            }
            Dimension::Percent(p) => {
                2u8.hash(hasher);
                p.to_bits().hash(hasher);
            }
        }
    }
}

impl From<f32> for Dimension {
    /// Converts a float to a pixel dimension.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::Dimension;
    ///
    /// let dim: Dimension = 16.0.into();
    /// assert_eq!(dim, Dimension::Px(16.0));
    /// ```
    fn from(px: f32) -> Self {
        Self::Px(px)
    }
}

/// Controls how an image texture maps to a view's layout box.
///
/// Similar to CSS `object-fit`. Determines whether the image is stretched,
/// cropped, or letterboxed to fit the view's dimensions.
///
/// # Example
/// ```ignore
/// View::new()
///     .image(icon_texture)
///     .image_fit(ImageFit::Contain)
///     .width(200.0)
///     .height(150.0)
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageFit {
    /// Scale the image to fill the view, preserving aspect ratio.
    /// The image may be cropped on one axis. No letterboxing.
    #[default]
    Cover,

    /// Scale the image to fit entirely within the view, preserving aspect ratio.
    /// May leave empty space (letterboxing) on one axis.
    Contain,

    /// Stretch the image to fill the view exactly. Aspect ratio is not preserved.
    Fill,

    /// Like `Contain`, but never scales the image up beyond its natural size.
    /// If the image is smaller than the view, it's centered at its natural size.
    ScaleDown,
}

impl ImageFit {
    /// The mode's code in `QuadMaterial::image_fit`, matched by the
    /// `IMAGE_FIT_*` constants in `sdf.wgsl`, where the fit is computed from
    /// the quad size and the bound texture's dimensions. `Fill` is zero so a
    /// zeroed material stretches, as a raw texture always did.
    pub const fn material_code(self) -> u32 {
        match self {
            ImageFit::Fill => 0,
            ImageFit::Cover => 1,
            ImageFit::Contain => 2,
            ImageFit::ScaleDown => 3,
        }
    }
}

/// Position mode for layout.
///
/// Controls how an element is positioned within its parent container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Position {
    /// Element participates in normal flexbox/grid flow (default).
    ///
    /// The element is positioned according to the layout algorithm,
    /// and inset values (`top`, `left`, etc.) are ignored.
    #[default]
    Relative,

    /// Element is removed from normal flow and positioned relative to its
    /// nearest positioned ancestor (or the containing block if none).
    ///
    /// Use `top`, `right`, `bottom`, `left` to specify the position.
    /// The element does not affect the layout of siblings.
    Absolute,
}

/// How an element's declared `width` and `height` are measured (CSS `box-sizing`).
///
/// Defaults to [`BorderBox`](Self::BorderBox), matching Taffy and modern CSS
/// resets: explicit dimensions include padding and borders, so a 40×40 button
/// with a 1 px border stays 40×40 while its content box shrinks to 38×38.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BoxSizing {
    /// Declared `width` and `height` include padding and border (default).
    #[default]
    BorderBox,
    /// Declared `width` and `height` size the content box alone; padding and
    /// border are added outside it.
    ContentBox,
}

#[cfg(test)]
mod tests {
    use super::*;

    // ==================== ImageFit Tests ====================

    #[test]
    fn image_fit_default_is_cover() {
        assert_eq!(ImageFit::default(), ImageFit::Cover);
    }

    #[test]
    fn image_fit_material_codes_are_distinct_and_fill_is_zero() {
        let codes = [
            ImageFit::Fill,
            ImageFit::Cover,
            ImageFit::Contain,
            ImageFit::ScaleDown,
        ]
        .map(ImageFit::material_code);
        assert_eq!(codes[0], 0, "a zeroed material must stretch");
        for (i, a) in codes.iter().enumerate() {
            for b in &codes[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn texture_id_none_is_zero() {
        assert_eq!(TextureId::NONE, TextureId(0));
    }

    #[test]
    fn dimension_from_f32() {
        let d: Dimension = 16.0.into();
        assert_eq!(d, Dimension::Px(16.0));
    }

    #[test]
    fn blend_mode_default_is_normal() {
        assert_eq!(BlendMode::default(), BlendMode::Normal);
    }

    #[test]
    fn overflow_default_is_visible() {
        assert_eq!(Overflow::default(), Overflow::Visible);
    }

    #[test]
    fn position_default_is_relative() {
        assert_eq!(Position::default(), Position::Relative);
    }
}
