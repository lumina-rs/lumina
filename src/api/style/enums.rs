//! Style-related enums and small types.

/// Texture identifier for material system.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextureId(pub u32);

impl TextureId {
    /// No texture (pure vector rendering).
    pub const NONE: Self = Self(0);
}

/// Blend mode for compositing layers (full W3C Compositing & Blending Level 1
/// parity plus [`BlendMode::Additive`]).
///
/// Blend modes control how an element's color combines with the pixels already
/// drawn behind it (its backdrop), matching CSS `mix-blend-mode`.
///
/// # Hardware vs. Shader-Composited Modes
///
/// - **Hardware fast paths** ([`Normal`](Self::Normal), [`Additive`](Self::Additive),
///   [`Multiply`](Self::Multiply) on opaque targets, and [`Screen`](Self::Screen))
///   run directly on fixed-function GPU blend states with zero backdrop copy.
/// - **Shader-composited modes** (all remaining CSS separable and non-separable
///   HSL modes, plus [`Multiply`](Self::Multiply) over transparent/offscreen
///   targets where `(1 - α_b) · c_s` must be preserved) copy the affected
///   backdrop region and evaluate the exact W3C Compositing & Blending Level 1
///   formula in `sdf.wgsl`.
///
/// # Color Space
///
/// Blend arithmetic runs in the target's active [`BlendSpace`](crate::BlendSpace):
/// linear light on sRGB-view and HDR targets (Lumina's default), or
/// gamma-encoded sRGB on raw UNORM targets (`BlendSpace::Srgb` /
/// `RendererConfig::css_compat_colors()`) for pixel-exact browser parity.
///
/// # Example
/// ```ignore
/// use lumina::{BlendMode, Color, Quad, Style, View};
///
/// // Additive glow effect
/// let glow = Quad::new()
///     .background(Color::linear(1.0, 0.5, 0.0, 0.8))
///     .blend_mode(BlendMode::Additive);
///
/// // CSS `mix-blend-mode: overlay` on a view
/// let badge = View::new()
///     .background(Color::rgb(240, 120, 40))
///     .blend_mode(BlendMode::Overlay);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum BlendMode {
    /// Standard alpha blending (`source-over`, CSS `normal`).
    ///
    /// `B(Cb, Cs) = Cs`
    #[default]
    Normal,

    /// Additive blending for light and glow effects (Lumina extension).
    ///
    /// Adds premultiplied source light directly onto the backdrop:
    /// `co = cs + cb`, `αo = αs + αb`.
    Additive,

    /// Multiplicative blending (CSS `multiply`).
    ///
    /// `B(Cb, Cs) = Cb * Cs` — darkens the backdrop by the source color.
    Multiply,

    /// Screen blending (CSS `screen`).
    ///
    /// `B(Cb, Cs) = Cb + Cs - Cb * Cs` — inverted multiply that lightens
    /// without clipping harshly.
    Screen,

    /// Darken blending (CSS `darken`).
    ///
    /// `B(Cb, Cs) = min(Cb, Cs)` — keeps the darker value per channel.
    Darken,

    /// Lighten blending (CSS `lighten`).
    ///
    /// `B(Cb, Cs) = max(Cb, Cs)` — keeps the lighter value per channel.
    Lighten,

    /// Color dodge blending (CSS `color-dodge`).
    ///
    /// Brightens the backdrop to reflect the source color:
    /// `0` if `Cb == 0`, `1` if `Cs == 1`, else `min(1, Cb / (1 - Cs))`.
    ColorDodge,

    /// Color burn blending (CSS `color-burn`).
    ///
    /// Darkens the backdrop to reflect the source color:
    /// `1` if `Cb == 1`, `0` if `Cs == 0`, else `1 - min(1, (1 - Cb) / Cs)`.
    ColorBurn,

    /// Hard light blending (CSS `hard-light`).
    ///
    /// Multiplies when `Cs <= 0.5` and screens when `Cs > 0.5`.
    HardLight,

    /// Overlay blending (CSS `overlay`).
    ///
    /// Equivalent to `HardLight(Cs, Cb)`: multiplies when `Cb <= 0.5` and
    /// screens when `Cb > 0.5`, preserving backdrop highlights and shadows.
    Overlay,

    /// Soft light blending (CSS `soft-light`).
    ///
    /// W3C Compositing & Blending Level 1 soft-light curve — a gentler
    /// dodge/burn controlled by the source color.
    SoftLight,

    /// Difference blending (CSS `difference`).
    ///
    /// `B(Cb, Cs) = |Cb - Cs|` — subtracts the darker of the two colors from
    /// the lighter one.
    Difference,

    /// Exclusion blending (CSS `exclusion`).
    ///
    /// `B(Cb, Cs) = Cb + Cs - 2 * Cb * Cs` — lower-contrast difference.
    Exclusion,

    /// Non-separable HSL hue blending (CSS `hue`).
    ///
    /// Takes the hue of the source color with the saturation and luminosity
    /// of the backdrop color: `SetLum(SetSat(Cs, Sat(Cb)), Lum(Cb))`.
    Hue,

    /// Non-separable HSL saturation blending (CSS `saturation`).
    ///
    /// Takes the saturation of the source color with the hue and luminosity
    /// of the backdrop color: `SetLum(SetSat(Cb, Sat(Cs)), Lum(Cb))`.
    Saturation,

    /// Non-separable HSL color blending (CSS `color`).
    ///
    /// Takes the hue and saturation of the source color with the luminosity
    /// of the backdrop color: `SetLum(Cs, Lum(Cb))`.
    Color,

    /// Non-separable HSL luminosity blending (CSS `luminosity`).
    ///
    /// Takes the luminosity of the source color with the hue and saturation
    /// of the backdrop color: `SetLum(Cb, Lum(Cs))`.
    Luminosity,
}

impl BlendMode {
    /// Every blend mode variant in canonical order (matching GPU flag codes).
    pub const ALL: &'static [Self] = &[
        Self::Normal,
        Self::Additive,
        Self::Multiply,
        Self::Screen,
        Self::Darken,
        Self::Lighten,
        Self::ColorDodge,
        Self::ColorBurn,
        Self::HardLight,
        Self::Overlay,
        Self::SoftLight,
        Self::Difference,
        Self::Exclusion,
        Self::Hue,
        Self::Saturation,
        Self::Color,
        Self::Luminosity,
    ];

    /// Returns `true` if this mode has a fixed-function GPU blend fast path
    /// ([`Normal`](Self::Normal), [`Additive`](Self::Additive),
    /// [`Multiply`](Self::Multiply), or [`Screen`](Self::Screen)).
    ///
    /// Note that [`Multiply`](Self::Multiply) still uses the backdrop-read
    /// shader path on non-opaque / transparent render targets so the
    /// `(1 - α_b) · c_s` compositing term is preserved exactly.
    #[inline]
    pub const fn is_hardware_blend(self) -> bool {
        matches!(
            self,
            Self::Normal | Self::Additive | Self::Multiply | Self::Screen
        )
    }

    /// Returns `true` if this mode requires reading back the backdrop in a
    /// shader pass (all CSS modes beyond `Normal`, `Multiply`, and `Screen`).
    #[inline]
    pub const fn requires_backdrop_read(self) -> bool {
        !self.is_hardware_blend()
    }

    /// Returns `true` if this mode is one of the four W3C non-separable HSL
    /// blend modes ([`Hue`](Self::Hue), [`Saturation`](Self::Saturation),
    /// [`Color`](Self::Color), [`Luminosity`](Self::Luminosity)).
    #[inline]
    pub const fn is_non_separable(self) -> bool {
        matches!(
            self,
            Self::Hue | Self::Saturation | Self::Color | Self::Luminosity
        )
    }

    /// Returns the standard CSS `mix-blend-mode` keyword for this mode, or
    /// `None` for [`BlendMode::Additive`] (which is a Lumina extension).
    #[inline]
    pub const fn css_name(self) -> Option<&'static str> {
        match self {
            Self::Normal => Some("normal"),
            Self::Additive => None,
            Self::Multiply => Some("multiply"),
            Self::Screen => Some("screen"),
            Self::Darken => Some("darken"),
            Self::Lighten => Some("lighten"),
            Self::ColorDodge => Some("color-dodge"),
            Self::ColorBurn => Some("color-burn"),
            Self::HardLight => Some("hard-light"),
            Self::Overlay => Some("overlay"),
            Self::SoftLight => Some("soft-light"),
            Self::Difference => Some("difference"),
            Self::Exclusion => Some("exclusion"),
            Self::Hue => Some("hue"),
            Self::Saturation => Some("saturation"),
            Self::Color => Some("color"),
            Self::Luminosity => Some("luminosity"),
        }
    }

    /// Converts a hardware-blendable mode to its fixed-function
    /// `wgpu::BlendState`, returning `None` for shader-composited modes that
    /// require a backdrop copy.
    ///
    /// [`Multiply`](Self::Multiply) and [`Screen`](Self::Screen) expect
    /// premultiplied RGB fragment outputs `(C_s * α_s, α_s)`, matching
    /// `sdf.wgsl::fs_main_premultiplied`. [`Normal`](Self::Normal) and
    /// [`Additive`](Self::Additive) expect straight-alpha fragment outputs
    /// `(C_s, α_s)`, matching `sdf.wgsl::fs_main`.
    pub fn try_to_wgpu_blend_state(self) -> Option<wgpu::BlendState> {
        match self {
            Self::Normal => Some(wgpu::BlendState::ALPHA_BLENDING),
            Self::Additive => Some(wgpu::BlendState {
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
            }),
            Self::Multiply => Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Dst,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
            }),
            Self::Screen => Some(wgpu::BlendState {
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
            }),
            _ => None,
        }
    }

    /// Converts to a `wgpu::BlendState`.
    ///
    /// Hardware modes ([`Normal`](Self::Normal), [`Additive`](Self::Additive),
    /// [`Multiply`](Self::Multiply), [`Screen`](Self::Screen)) return their
    /// fixed-function blend state. Shader-composited modes return
    /// [`wgpu::BlendState::REPLACE`] because their fragment shader computes the
    /// full composited premultiplied color from the backdrop copy and
    /// overwrites the destination pixel. Use [`try_to_wgpu_blend_state`](Self::try_to_wgpu_blend_state)
    /// to distinguish hardware modes from shader-composited modes.
    pub fn to_wgpu_blend_state(&self) -> wgpu::BlendState {
        self.try_to_wgpu_blend_state()
            .unwrap_or(wgpu::BlendState::REPLACE)
    }

    /// Compact `u8` code packed into `QuadInstance::flags` bits 24..=31 and
    /// matched by the `BLEND_*` constants in `sdf.wgsl`.
    ///
    /// `Normal` is `0` so zeroed instances default to normal blending.
    #[inline]
    pub(crate) const fn flag_code(self) -> u8 {
        match self {
            Self::Normal => 0,
            Self::Additive => 1,
            Self::Multiply => 2,
            Self::Screen => 3,
            Self::Darken => 4,
            Self::Lighten => 5,
            Self::ColorDodge => 6,
            Self::ColorBurn => 7,
            Self::HardLight => 8,
            Self::Overlay => 9,
            Self::SoftLight => 10,
            Self::Difference => 11,
            Self::Exclusion => 12,
            Self::Hue => 13,
            Self::Saturation => 14,
            Self::Color => 15,
            Self::Luminosity => 16,
        }
    }

    /// Decodes a `u8` code from `QuadInstance::flags` bits 24..=31. Unknown
    /// values fall back to [`BlendMode::Normal`].
    #[inline]
    pub(crate) const fn from_flag_code(code: u8) -> Self {
        match code {
            1 => Self::Additive,
            2 => Self::Multiply,
            3 => Self::Screen,
            4 => Self::Darken,
            5 => Self::Lighten,
            6 => Self::ColorDodge,
            7 => Self::ColorBurn,
            8 => Self::HardLight,
            9 => Self::Overlay,
            10 => Self::SoftLight,
            11 => Self::Difference,
            12 => Self::Exclusion,
            13 => Self::Hue,
            14 => Self::Saturation,
            15 => Self::Color,
            16 => Self::Luminosity,
            _ => Self::Normal,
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
#[non_exhaustive]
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

/// Flex line wrapping mode for children (CSS `flex-wrap`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum FlexWrap {
    /// All items stay on a single line (CSS `nowrap`, default).
    #[default]
    NoWrap,
    /// Items wrap onto multiple lines along the cross axis (CSS `wrap`).
    Wrap,
    /// Items wrap onto multiple lines in reverse cross-axis order (CSS `wrap-reverse`).
    WrapReverse,
    /// Items wrap and are balanced into roughly equal-length lines (CSS `wrap balance`).
    Balance,
    /// Items wrap in reverse cross-axis order and are balanced into roughly equal-length lines.
    BalanceReverse,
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

/// Dimension value (fixed, percentage, intrinsic content-sized, or auto).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum Dimension {
    /// Automatic sizing based on layout context (may stretch on a flex
    /// container's cross axis under [`AlignItems::Stretch`]).
    #[default]
    Auto,
    /// Fixed size in pixels.
    Px(f32),
    /// Percentage of parent size.
    Percent(f32),
    /// Minimum intrinsic size of the element's content (CSS `min-content`).
    MinContent,
    /// Maximum intrinsic size of the element's content (CSS `max-content`).
    MaxContent,
    /// Content-fitted size clamped to the available space (CSS `fit-content`:
    /// `max(min-content, min(max-content, available))`).
    ///
    /// Unlike [`Auto`](Self::Auto), a `FitContent` dimension does not stretch
    /// to fill its flex container's cross axis under [`AlignItems::Stretch`],
    /// so shrink-wrapped views inside a column stack do not need an
    /// `align_self` override that would clobber centering in a row.
    FitContent,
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
            Dimension::MinContent => 3u8.hash(hasher),
            Dimension::MaxContent => 4u8.hash(hasher),
            Dimension::FitContent => 5u8.hash(hasher),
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
#[non_exhaustive]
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

/// How a container scales and centers each child inside its content box in the
/// same layout pass that sizes the container.
///
/// Unlike [`ImageFit`], which maps a single image texture inside one quad,
/// `ContentFit` applies to arbitrary child view subtrees (canvases, artboards,
/// live previews, diagrams). Each child lays out at its own natural size at
/// the container's origin without affecting the container's size; immediately
/// after layout, the engine computes a uniform scale and centering offset for
/// each child from the container's content box (inside borders and padding) and
/// the child's laid-out box.
///
/// The resulting transform composes with any per-node [`NodeTransform`](crate::layout::NodeTransform)
/// (fit outer, app transform inner), so panning, presence fades, hit testing,
/// rendered bounds, clip culling, and [`PointerEvent::scale`](crate::PointerEvent::scale)
/// stay in lockstep on every frame — including while the container's size
/// animates via [`View::animate_size`](crate::View::animate_size).
///
/// Pair with [`Overflow::Hidden`] when children may extend past the container
/// (for example under [`Cover`](Self::Cover) or large [`Scale`](Self::Scale)
/// values).
///
/// # Example
/// ```ignore
/// use lumina::{ContentFit, Overflow, Space, Style, View};
///
/// let viewport = View::new()
///     .style(
///         Style::new()
///             .fill()
///             .padding(Space::Px(24.0))
///             .overflow(Overflow::Hidden)
///             .content_fit(ContentFit::Contain)
///             .content_fit_scale_bounds(0.25, 4.0),
///     )
///     .child(View::new().style(Style::new().size(400.0, 300.0)));
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum ContentFit {
    /// Scale uniformly to the largest factor that fits the child completely
    /// inside the container's content box, centered.
    Contain,

    /// Scale uniformly to the smallest factor that covers the container's
    /// content box, centered.
    Cover,

    /// Like [`Contain`](Self::Contain), but never scales above `1.0`.
    ScaleDown,

    /// Paint at a fixed uniform scale factor, centered inside the container's
    /// content box. Non-finite values fall back to `1.0`; negative values clamp
    /// to `0.0`.
    Scale(f32),
}

impl ContentFit {
    /// Feeds this mode into a layout hash.
    pub(crate) fn layout_hash(self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;

        match self {
            Self::Contain => 1u8.hash(hasher),
            Self::Cover => 2u8.hash(hasher),
            Self::ScaleDown => 3u8.hash(hasher),
            Self::Scale(s) => {
                4u8.hash(hasher);
                // Canonicalize -0.0 and NaN so equal visual fits hash equally.
                let canonical = if s.is_finite() {
                    if s == 0.0 { 0.0_f32 } else { s }
                } else {
                    1.0
                };
                canonical.to_bits().hash(hasher);
            }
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
