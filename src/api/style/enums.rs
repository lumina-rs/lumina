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
/// Blend modes are applied via [`QuadInstance::blend_mode()`](crate::QuadInstance::blend_mode).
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
    /// After layout, use [`ViewTree::content_size()`] to read the content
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

/// Flex direction for layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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

/// Dimension value (fixed, percentage, or auto).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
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
    /// Computes texture scale and offset to apply this fit mode.
    ///
    /// Given a view's dimensions and a texture's native dimensions, returns
    /// `(scale_x, scale_y, offset_x, offset_y)` for UV transformation.
    ///
    /// - `scale` values > 1.0 mean the texture is zoomed in (cropped)
    /// - `offset` values center the texture within the view
    ///
    /// # Arguments
    ///
    /// * `view_w`, `view_h` - The view's layout dimensions
    /// * `tex_w`, `tex_h` - The texture's native pixel dimensions
    pub fn compute_uv_transform(
        self,
        view_w: f32,
        view_h: f32,
        tex_w: f32,
        tex_h: f32,
    ) -> ImageFitTransform {
        if view_w <= 0.0 || view_h <= 0.0 || tex_w <= 0.0 || tex_h <= 0.0 {
            return ImageFitTransform::IDENTITY;
        }

        let view_aspect = view_w / view_h;
        let tex_aspect = tex_w / tex_h;

        match self {
            ImageFit::Fill => ImageFitTransform::IDENTITY,
            ImageFit::Cover => {
                if tex_aspect > view_aspect {
                    // Texture is wider: scale to fill height, crop sides
                    let scale_x = tex_aspect / view_aspect;
                    ImageFitTransform {
                        scale_x,
                        scale_y: 1.0,
                        offset_x: (1.0 - scale_x) * 0.5,
                        offset_y: 0.0,
                    }
                } else {
                    // Texture is taller: scale to fill width, crop top/bottom
                    let scale_y = view_aspect / tex_aspect;
                    ImageFitTransform {
                        scale_x: 1.0,
                        scale_y,
                        offset_x: 0.0,
                        offset_y: (1.0 - scale_y) * 0.5,
                    }
                }
            }
            ImageFit::Contain => {
                if tex_aspect > view_aspect {
                    // Texture is wider: fit width, letterbox top/bottom
                    let scale_y = view_aspect / tex_aspect;
                    ImageFitTransform {
                        scale_x: 1.0,
                        scale_y,
                        offset_x: 0.0,
                        offset_y: (1.0 - scale_y) * 0.5,
                    }
                } else {
                    // Texture is taller: fit height, letterbox sides
                    let scale_x = tex_aspect / view_aspect;
                    ImageFitTransform {
                        scale_x,
                        scale_y: 1.0,
                        offset_x: (1.0 - scale_x) * 0.5,
                        offset_y: 0.0,
                    }
                }
            }
            ImageFit::ScaleDown => {
                // Only scale down, never up
                if tex_w <= view_w && tex_h <= view_h {
                    // Image fits naturally: center without scaling
                    let scale_x = tex_w / view_w;
                    let scale_y = tex_h / view_h;
                    ImageFitTransform {
                        scale_x,
                        scale_y,
                        offset_x: (1.0 - scale_x) * 0.5,
                        offset_y: (1.0 - scale_y) * 0.5,
                    }
                } else {
                    // Image is larger: use Contain behavior
                    ImageFit::Contain.compute_uv_transform(view_w, view_h, tex_w, tex_h)
                }
            }
        }
    }
}

/// UV transform parameters computed by [`ImageFit::compute_uv_transform`].
///
/// Apply to UV coordinates as: `uv_out = uv_in * scale + offset`
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageFitTransform {
    /// Horizontal UV scale (1.0 = no change, >1.0 = zoomed in).
    pub scale_x: f32,
    /// Vertical UV scale (1.0 = no change, >1.0 = zoomed in).
    pub scale_y: f32,
    /// Horizontal UV offset (centering).
    pub offset_x: f32,
    /// Vertical UV offset (centering).
    pub offset_y: f32,
}

impl ImageFitTransform {
    /// Identity transform (no change to UVs).
    pub const IDENTITY: Self = Self {
        scale_x: 1.0,
        scale_y: 1.0,
        offset_x: 0.0,
        offset_y: 0.0,
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    // ==================== ImageFit Tests ====================

    #[test]
    fn image_fit_default_is_cover() {
        assert_eq!(ImageFit::default(), ImageFit::Cover);
    }

    #[test]
    fn image_fit_fill_is_identity() {
        let t = ImageFit::Fill.compute_uv_transform(200.0, 100.0, 400.0, 200.0);
        assert_eq!(t, ImageFitTransform::IDENTITY);
    }

    #[test]
    fn image_fit_cover_same_aspect() {
        // Same aspect ratio: no cropping needed
        let t = ImageFit::Cover.compute_uv_transform(200.0, 100.0, 400.0, 200.0);
        assert!((t.scale_x - 1.0).abs() < 0.001);
        assert!((t.scale_y - 1.0).abs() < 0.001);
    }

    #[test]
    fn image_fit_cover_wider_texture() {
        // Texture is wider (4:1) than view (2:1): crop sides
        let t = ImageFit::Cover.compute_uv_transform(200.0, 100.0, 400.0, 100.0);
        assert!(t.scale_x > 1.0, "Should zoom in horizontally");
        assert!((t.scale_y - 1.0).abs() < 0.001, "No vertical change");
        // Offset should center the crop
        assert!(t.offset_x < 0.0, "Offset should shift UV left");
    }

    #[test]
    fn image_fit_cover_taller_texture() {
        // Texture is taller (1:2) than view (2:1): crop top/bottom
        let t = ImageFit::Cover.compute_uv_transform(200.0, 100.0, 100.0, 200.0);
        assert!((t.scale_x - 1.0).abs() < 0.001, "No horizontal change");
        assert!(t.scale_y > 1.0, "Should zoom in vertically");
    }

    #[test]
    fn image_fit_contain_wider_texture() {
        // Texture is wider: letterbox top/bottom
        let t = ImageFit::Contain.compute_uv_transform(200.0, 100.0, 400.0, 100.0);
        assert!((t.scale_x - 1.0).abs() < 0.001, "Width fills view");
        assert!(t.scale_y < 1.0, "Height is letterboxed");
    }

    #[test]
    fn image_fit_contain_taller_texture() {
        // Texture is taller: letterbox sides
        let t = ImageFit::Contain.compute_uv_transform(200.0, 100.0, 100.0, 200.0);
        assert!(t.scale_x < 1.0, "Width is letterboxed");
        assert!((t.scale_y - 1.0).abs() < 0.001, "Height fills view");
    }

    #[test]
    fn image_fit_scale_down_small_image() {
        // Image is smaller than view: center at natural size
        let t = ImageFit::ScaleDown.compute_uv_transform(200.0, 200.0, 50.0, 50.0);
        assert!((t.scale_x - 0.25).abs() < 0.001, "50/200 = 0.25");
        assert!((t.scale_y - 0.25).abs() < 0.001);
        // Should be centered
        assert!((t.offset_x - 0.375).abs() < 0.001, "(1-0.25)/2 = 0.375");
    }

    #[test]
    fn image_fit_scale_down_large_image() {
        // Image is larger: behaves like Contain
        let contain = ImageFit::Contain.compute_uv_transform(100.0, 100.0, 400.0, 200.0);
        let scale_down = ImageFit::ScaleDown.compute_uv_transform(100.0, 100.0, 400.0, 200.0);
        assert_eq!(contain, scale_down);
    }

    #[test]
    fn image_fit_zero_dimensions_returns_identity() {
        let t = ImageFit::Cover.compute_uv_transform(0.0, 100.0, 200.0, 200.0);
        assert_eq!(t, ImageFitTransform::IDENTITY);

        let t = ImageFit::Cover.compute_uv_transform(100.0, 100.0, 0.0, 200.0);
        assert_eq!(t, ImageFitTransform::IDENTITY);
    }

    // ==================== Existing enum tests ====================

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
