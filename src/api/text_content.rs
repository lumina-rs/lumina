//! Text content for Views.
//!
//! This module provides types for associating text content with Views,
//! enabling automatic text measurement during layout and text rendering
//! as part of the View tree.
//!
//! # Example
//!
//! ```ignore
//! use lumina::{View, Color, TextAlign};
//!
//! let button = View::new()
//!     .text("Click me")
//!     .font_size(14.0)
//!     .text_color(Color::WHITE)
//!     .text_centered();
//! ```

use std::hash::{Hash, Hasher};
use std::ops::Range;

use crate::api::Color;
use crate::api::design::{DesignTokens, TextTier};

// =============================================================================
// OpenType Font Features
// =============================================================================

/// An OpenType feature tag — a 4-byte ASCII identifier.
///
/// Tags follow the [OpenType specification](https://learn.microsoft.com/en-us/typography/opentype/spec/featuretags).
/// Common examples: `"liga"` (ligatures), `"smcp"` (small caps), `"ss01"` (stylistic set 1).
pub type FeatureTag = [u8; 4];

/// A single OpenType feature setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FontFeature {
    /// The 4-byte OpenType feature tag.
    pub tag: FeatureTag,
    /// The feature value. `1` = enabled, `0` = disabled, other values for
    /// alternates/stylistic sets.
    pub value: u32,
}

/// OpenType font feature settings.
///
/// Controls typographic features like ligatures, small caps, stylistic alternates,
/// and tabular figures. These are applied during text shaping (via HarfBuzz) and
/// require fonts that support the requested features.
///
/// # Example
///
/// ```rust
/// use lumina::FontFeatures;
///
/// let features = FontFeatures::new()
///     .small_caps()
///     .disable_ligatures()
///     .stylistic_set(1);
///
/// // Or with explicit tags:
/// let features = FontFeatures::new()
///     .enable(b"smcp")
///     .set(b"ss03", 1);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct FontFeatures {
    features: Vec<FontFeature>,
}

/// The highest stylistic set OpenType defines: `ss01` through `ss20`.
const MAX_STYLISTIC_SET: u8 = 20;

impl FontFeatures {
    /// Creates an empty feature set (all features at font defaults).
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets a feature tag to a specific value.
    ///
    /// The tag must be exactly 4 ASCII bytes (e.g. `b"liga"`).
    #[inline]
    pub fn set(mut self, tag: &[u8; 4], value: u32) -> Self {
        self.features.push(FontFeature { tag: *tag, value });
        self
    }

    /// Enables a feature (sets value to 1).
    #[inline]
    pub fn enable(self, tag: &[u8; 4]) -> Self {
        self.set(tag, 1)
    }

    /// Disables a feature (sets value to 0).
    #[inline]
    pub fn disable(self, tag: &[u8; 4]) -> Self {
        self.set(tag, 0)
    }

    // -- Convenience methods for common features --

    /// Enables small capitals (`smcp`).
    #[inline]
    pub fn small_caps(self) -> Self {
        self.enable(b"smcp")
    }

    /// Enables small capitals for uppercase letters too (`c2sc` + `smcp`).
    #[inline]
    pub fn all_small_caps(self) -> Self {
        self.enable(b"smcp").enable(b"c2sc")
    }

    /// Disables standard ligatures (`liga`).
    #[inline]
    pub fn disable_ligatures(self) -> Self {
        self.disable(b"liga")
    }

    /// Enables discretionary ligatures (`dlig`).
    #[inline]
    pub fn discretionary_ligatures(self) -> Self {
        self.enable(b"dlig")
    }

    /// Enables a stylistic set (1–20).
    ///
    /// Stylistic sets are font-specific alternate glyph collections.
    /// The `set` parameter is clamped to 1–20.
    #[inline]
    pub fn stylistic_set(self, set: u8) -> Self {
        let set = set.clamp(1, MAX_STYLISTIC_SET);
        let tag = [b's', b's', b'0' + set / 10, b'0' + set % 10];
        self.enable(&tag)
    }

    /// Enables tabular (monospaced) figures (`tnum`).
    #[inline]
    pub fn tabular_figures(self) -> Self {
        self.enable(b"tnum")
    }

    /// Enables proportional figures (`pnum`).
    #[inline]
    pub fn proportional_figures(self) -> Self {
        self.enable(b"pnum")
    }

    /// Enables oldstyle (lowercase) figures (`onum`).
    #[inline]
    pub fn oldstyle_figures(self) -> Self {
        self.enable(b"onum")
    }

    /// Enables lining (uppercase-height) figures (`lnum`).
    #[inline]
    pub fn lining_figures(self) -> Self {
        self.enable(b"lnum")
    }

    /// Enables swash alternates (`swsh`).
    #[inline]
    pub fn swash(self) -> Self {
        self.enable(b"swsh")
    }

    /// Enables ordinals (`ordn`).
    #[inline]
    pub fn ordinals(self) -> Self {
        self.enable(b"ordn")
    }

    /// Enables fractions (`frac`).
    #[inline]
    pub fn fractions(self) -> Self {
        self.enable(b"frac")
    }

    /// Enables slashed zero (`zero`).
    #[inline]
    pub fn slashed_zero(self) -> Self {
        self.enable(b"zero")
    }

    /// Returns the feature settings as a slice.
    pub fn as_slice(&self) -> &[FontFeature] {
        &self.features
    }

    /// Returns true if no features are set.
    pub fn is_empty(&self) -> bool {
        self.features.is_empty()
    }

    /// Merges `overrides` on top of `self` tag-by-tag.
    ///
    /// Tags present in `self` are preserved unless `overrides` sets the same
    /// tag, in which case `overrides`'s value wins. Duplicate tags within
    /// either list resolve last-writer-wins.
    pub fn merged_with(&self, overrides: &FontFeatures) -> FontFeatures {
        let mut merged: Vec<FontFeature> =
            Vec::with_capacity(self.features.len() + overrides.features.len());
        for &feat in self.features.iter().chain(overrides.features.iter()) {
            if let Some(existing) = merged.iter_mut().find(|f| f.tag == feat.tag) {
                existing.value = feat.value;
            } else {
                merged.push(feat);
            }
        }
        FontFeatures { features: merged }
    }
}

/// Resolves an inherited + local pair of optional [`FontFeatures`] without
/// allocating unless both sides specify non-empty features.
pub(crate) fn merge_font_features<'a>(
    base: Option<&'a FontFeatures>,
    overrides: Option<&'a FontFeatures>,
) -> Option<std::borrow::Cow<'a, FontFeatures>> {
    let base = base.filter(|f| !f.is_empty());
    let overrides = overrides.filter(|f| !f.is_empty());
    match (base, overrides) {
        (None, None) => None,
        (Some(b), None) => Some(std::borrow::Cow::Borrowed(b)),
        (None, Some(o)) => Some(std::borrow::Cow::Borrowed(o)),
        (Some(b), Some(o)) => Some(std::borrow::Cow::Owned(b.merged_with(o))),
    }
}

// =============================================================================
// Variable Font Variations
// =============================================================================

/// An OpenType variable-font axis tag — a 4-byte ASCII identifier.
///
/// Standard registered axes include `b"wght"` (weight), `b"opsz"` (optical
/// size), `b"wdth"` (width), `b"slnt"` (slant), and `b"ital"` (italic),
/// alongside custom uppercase tags such as `b"GRAD"` (grade).
pub type VariationTag = [u8; 4];

/// A single OpenType variable-font axis setting.
#[derive(Debug, Clone, Copy)]
pub struct FontVariation {
    /// The 4-byte OpenType axis tag (e.g. `*b"wght"`, `*b"opsz"`, `*b"GRAD"`).
    pub tag: VariationTag,
    /// The axis value in user-space design coordinates.
    pub value: f32,
}

impl FontVariation {
    /// Creates a new variation axis setting.
    #[inline]
    pub const fn new(tag: VariationTag, value: f32) -> Self {
        Self { tag, value }
    }

    #[inline]
    fn canonical_value_bits(self) -> u32 {
        if self.value == 0.0 {
            0.0f32.to_bits()
        } else {
            self.value.to_bits()
        }
    }
}

impl PartialEq for FontVariation {
    fn eq(&self, other: &Self) -> bool {
        self.tag == other.tag && self.canonical_value_bits() == other.canonical_value_bits()
    }
}

impl Eq for FontVariation {}

impl Hash for FontVariation {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.tag.hash(state);
        self.canonical_value_bits().hash(state);
    }
}

/// OpenType variable-font axis settings.
///
/// Controls continuous variation axes (`wght`, `opsz`, `wdth`, `slnt`, `GRAD`,
/// or custom 4-byte tags) during text shaping and glyph rasterization.
///
/// By default (when no explicit `opsz` setting is present), Lumina applies
/// automatic optical sizing (`opsz = font_size`) to variable fonts that define
/// an `opsz` axis. Setting [`optical_size`](Self::optical_size) explicitly
/// overrides that automatic value.
///
/// # Example
///
/// ```rust
/// use lumina::FontVariations;
///
/// let variations = FontVariations::new()
///     .weight(550.0)
///     .optical_size(14.0)
///     .grade(-25.0);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct FontVariations {
    variations: Vec<FontVariation>,
}

impl FontVariations {
    /// Creates an empty variation set (uses font defaults + automatic `opsz`).
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets an axis tag to a specific design-space value.
    ///
    /// Non-finite values are ignored. If the same tag is set more than once,
    /// the last setting wins during shaping.
    #[inline]
    pub fn set(mut self, tag: &[u8; 4], value: f32) -> Self {
        if value.is_finite() {
            if let Some(existing) = self.variations.iter_mut().find(|v| &v.tag == tag) {
                existing.value = value;
            } else {
                self.variations.push(FontVariation { tag: *tag, value });
            }
        }
        self
    }

    /// Sets the weight axis (`wght`, typically `100.0..=900.0`).
    #[inline]
    pub fn weight(self, weight: f32) -> Self {
        self.set(b"wght", weight)
    }

    /// Sets the optical size axis (`opsz`, in points / logical pixels).
    ///
    /// Overrides Lumina's automatic optical sizing (`opsz = font_size`).
    #[inline]
    pub fn optical_size(self, opsz: f32) -> Self {
        self.set(b"opsz", opsz)
    }

    /// Sets the width axis (`wdth`, typically percentage around `100.0`).
    #[inline]
    pub fn width(self, width: f32) -> Self {
        self.set(b"wdth", width)
    }

    /// Sets the slant axis (`slnt`, degrees).
    #[inline]
    pub fn slant(self, slant: f32) -> Self {
        self.set(b"slnt", slant)
    }

    /// Sets the grade axis (`GRAD`).
    #[inline]
    pub fn grade(self, grade: f32) -> Self {
        self.set(b"GRAD", grade)
    }

    /// Returns the axis settings as a slice.
    #[inline]
    pub fn as_slice(&self) -> &[FontVariation] {
        &self.variations
    }

    /// Returns `true` if no explicit axis settings are present.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.variations.is_empty()
    }

    /// Returns `true` if an explicit setting for `tag` is present.
    #[inline]
    pub fn contains_tag(&self, tag: &[u8; 4]) -> bool {
        self.variations.iter().any(|v| &v.tag == tag)
    }

    /// Merges `overrides` on top of `self` tag-by-tag.
    pub fn merged_with(&self, overrides: &FontVariations) -> FontVariations {
        let mut merged = self.variations.clone();
        for &var in &overrides.variations {
            if let Some(existing) = merged.iter_mut().find(|v| v.tag == var.tag) {
                existing.value = var.value;
            } else {
                merged.push(var);
            }
        }
        FontVariations { variations: merged }
    }
}

/// Resolves an inherited + local pair of optional [`FontVariations`] without
/// allocating unless both sides specify non-empty variations.
#[cfg(feature = "text")]
pub(crate) fn merge_font_variations<'a>(
    base: Option<&'a FontVariations>,
    overrides: Option<&'a FontVariations>,
) -> Option<std::borrow::Cow<'a, FontVariations>> {
    let base = base.filter(|v| !v.is_empty());
    let overrides = overrides.filter(|v| !v.is_empty());
    match (base, overrides) {
        (None, None) => None,
        (Some(b), None) => Some(std::borrow::Cow::Borrowed(b)),
        (None, Some(o)) => Some(std::borrow::Cow::Borrowed(o)),
        (Some(b), Some(o)) => Some(std::borrow::Cow::Owned(b.merged_with(o))),
    }
}

#[cfg(feature = "serde")]
mod font_features_serde {
    use std::collections::BTreeMap;
    use std::fmt;

    use serde::de::{self, MapAccess, Visitor};
    use serde::ser::SerializeMap;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{FeatureTag, FontFeature, FontFeatures};

    enum FeatureVal {
        Bool(bool),
        Int(u32),
    }

    impl<'de> Deserialize<'de> for FeatureVal {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct ValVisitor;

            impl Visitor<'_> for ValVisitor {
                type Value = FeatureVal;

                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("a boolean or non-negative integer OpenType feature value")
                }

                fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
                    Ok(FeatureVal::Bool(v))
                }

                fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                    u32::try_from(v).map(FeatureVal::Int).map_err(|_| {
                        E::custom(format!("OpenType feature value out of u32 range: {v}"))
                    })
                }

                fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                    u32::try_from(v).map(FeatureVal::Int).map_err(|_| {
                        E::custom(format!("OpenType feature value must be non-negative: {v}"))
                    })
                }
            }

            deserializer.deserialize_any(ValVisitor)
        }
    }

    fn parse_tag<E: de::Error>(s: &str) -> Result<FeatureTag, E> {
        let bytes = s.as_bytes();
        if bytes.len() != 4 || !bytes.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
            return Err(E::custom(format!(
                "invalid OpenType feature tag {s:?}: expected 4 printable ASCII bytes"
            )));
        }
        Ok([bytes[0], bytes[1], bytes[2], bytes[3]])
    }

    impl Serialize for FontFeatures {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut sorted: BTreeMap<String, u32> = BTreeMap::new();
            for feat in &self.features {
                let tag = String::from_utf8_lossy(&feat.tag).into_owned();
                sorted.insert(tag, feat.value);
            }
            let mut map = serializer.serialize_map(Some(sorted.len()))?;
            for (tag, val) in sorted {
                match val {
                    0 => map.serialize_entry(&tag, &false)?,
                    1 => map.serialize_entry(&tag, &true)?,
                    n => map.serialize_entry(&tag, &n)?,
                }
            }
            map.end()
        }
    }

    impl<'de> Deserialize<'de> for FontFeatures {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct FeaturesVisitor;

            impl<'de> Visitor<'de> for FeaturesVisitor {
                type Value = FontFeatures;

                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str(
                        "a map of 4-character OpenType feature tags to booleans or integers",
                    )
                }

                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                    let mut sorted: BTreeMap<FeatureTag, u32> = BTreeMap::new();
                    while let Some((key, val)) = map.next_entry::<String, FeatureVal>()? {
                        let tag = parse_tag(&key)?;
                        let value = match val {
                            FeatureVal::Bool(false) => 0,
                            FeatureVal::Bool(true) => 1,
                            FeatureVal::Int(n) => n,
                        };
                        sorted.insert(tag, value);
                    }
                    Ok(FontFeatures {
                        features: sorted
                            .into_iter()
                            .map(|(tag, value)| FontFeature { tag, value })
                            .collect(),
                    })
                }
            }

            deserializer.deserialize_map(FeaturesVisitor)
        }
    }

    impl Serialize for super::FontVariations {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut sorted: BTreeMap<String, f32> = BTreeMap::new();
            for var in &self.variations {
                let tag = String::from_utf8_lossy(&var.tag).into_owned();
                sorted.insert(tag, var.value);
            }
            let mut map = serializer.serialize_map(Some(sorted.len()))?;
            for (tag, val) in sorted {
                map.serialize_entry(&tag, &val)?;
            }
            map.end()
        }
    }

    impl<'de> Deserialize<'de> for super::FontVariations {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct VariationsVisitor;

            impl<'de> Visitor<'de> for VariationsVisitor {
                type Value = super::FontVariations;

                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str(
                        "a map of 4-character OpenType variation axis tags to finite numbers",
                    )
                }

                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                    let mut sorted: BTreeMap<super::VariationTag, f32> = BTreeMap::new();
                    while let Some((key, val)) = map.next_entry::<String, f32>()? {
                        let tag = parse_tag(&key)?;
                        if !val.is_finite() {
                            return Err(de::Error::custom(format!(
                                "OpenType variation axis '{key}' value must be finite"
                            )));
                        }
                        sorted.insert(tag, val);
                    }
                    Ok(super::FontVariations {
                        variations: sorted
                            .into_iter()
                            .map(|(tag, value)| super::FontVariation { tag, value })
                            .collect(),
                    })
                }
            }

            deserializer.deserialize_map(VariationsVisitor)
        }
    }
}

/// Text shadow configuration.
///
/// Defines a drop shadow effect for text, with color, offset, and optional blur.
///
/// # Example
///
/// ```ignore
/// // Hard shadow
/// let shadow = TextShadow::new(Color::BLACK.with_alpha(0.6), [2.0, 2.0]);
///
/// // Soft shadow with blur
/// let soft = TextShadow::new(Color::BLACK.with_alpha(0.4), [3.0, 3.0]).blur(4.0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextShadow {
    /// Shadow color (typically semi-transparent black).
    pub color: Color,
    /// Shadow offset [x, y] in logical pixels.
    pub offset: [f32; 2],
    /// Shadow blur radius in logical pixels (0.0 = hard shadow).
    pub blur: f32,
}

impl TextShadow {
    /// Creates a new text shadow with the given color and offset.
    ///
    /// Blur defaults to 0.0 (hard shadow).
    #[inline]
    pub fn new(color: Color, offset: [f32; 2]) -> Self {
        Self {
            color,
            offset,
            blur: 0.0,
        }
    }

    /// Sets the blur radius for a soft shadow effect.
    #[inline]
    pub fn blur(mut self, blur: f32) -> Self {
        self.blur = blur;
        self
    }
}

/// Text outline/stroke configuration.
///
/// Defines an outline effect around text characters. The outline grows
/// **outward only** and renders **under the fill** — the fill's edge never
/// moves. CSS `-webkit-text-stroke` centers its stroke on the glyph edge
/// instead, so to match a CSS stroke use half its width:
/// `width ≈ css_width / 2`.
///
/// # Example
///
/// ```ignore
/// let outline = TextOutline::new(Color::BLACK, 1.5);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextOutline {
    /// Outline color.
    pub color: Color,
    /// Outline width in logical pixels.
    pub width: f32,
}

impl TextOutline {
    /// Creates a new text outline with the given color and width.
    #[inline]
    pub fn new(color: Color, width: f32) -> Self {
        Self { color, width }
    }
}

/// Configuration for vibrant (backdrop-adaptive) text rendering.
///
/// Vibrant text picks its color per pixel from the luminance of whatever is
/// behind it — light on dark, dark on light — so one label stays readable
/// across a photo, a gradient, or a glass panel with adaptive vibrancy
/// effects. The adaptation happens on the GPU every frame from the live
/// backdrop; nothing needs re-layout when the content behind the text
/// moves.
///
/// # Example
///
/// ```ignore
/// View::new()
///     .text("Menu Item")
///     .text_vibrant_auto()
/// ```
///
/// Always available, like [`TextShadow`] and [`TextOutline`]: a plain POD
/// config with no text-engine dependency, referenced from `PositionedText`
/// unconditionally.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct VibrantTextConfig {
    /// Primary linear-RGBA color used over dark backdrops (default: white).
    pub primary_color: [f32; 4],
    /// Secondary linear-RGBA color used over light backdrops (default: near-black `#101010`).
    pub secondary_color: [f32; 4],
    /// Lower linear-luminance threshold (below this, use `primary_color`).
    ///
    /// Defaults to the WCAG 2.1 equal-contrast crossover between
    /// `primary_color` and `secondary_color` (~`0.19` linear, sRGB `#787878`),
    /// equal to `lum_max` so the shader snaps cleanly without a low-contrast
    /// mid-gray dead zone while anti-aliasing across smooth gradients.
    pub lum_min: f32,
    /// Upper linear-luminance threshold (above this, use `secondary_color`).
    ///
    /// Set equal to `lum_min` (the default) for a contrast-preserving switch
    /// with 1-pixel gradient anti-aliasing; widen only if a deliberate soft
    /// blend between the two colors is desired.
    pub lum_max: f32,
    /// Contrast boost factor (0.0-1.0) for improved readability near the crossover.
    /// Default: 0.2
    pub contrast_boost: f32,
}

impl Default for VibrantTextConfig {
    fn default() -> Self {
        // Linear 0.005 ≈ sRGB #101010: crisp dark ink in both Linear and Srgb
        // blend spaces, giving >= 4.37:1 WCAG contrast at every backdrop luminance.
        Self::with_colors([1.0, 1.0, 1.0, 1.0], [0.005, 0.005, 0.005, 1.0])
    }
}

impl VibrantTextConfig {
    /// Returns the Rec. 709 linear luminance at which `primary` and `secondary`
    /// achieve equal WCAG 2.1 contrast ratio against the backdrop:
    /// `sqrt((L_primary + 0.05) * (L_secondary + 0.05)) - 0.05`.
    pub fn equal_contrast_threshold(primary: [f32; 4], secondary: [f32; 4]) -> f32 {
        let linear_lum = |c: [f32; 4]| {
            (0.2126 * c[0].max(0.0) + 0.7152 * c[1].max(0.0) + 0.0722 * c[2].max(0.0))
                .clamp(0.0, 1.0)
        };
        let lp = linear_lum(primary);
        let ls = linear_lum(secondary);
        (((lp + 0.05) * (ls + 0.05)).sqrt() - 0.05).clamp(0.0, 1.0)
    }

    /// Creates a new `VibrantTextConfig` with custom linear-RGBA colors and sets
    /// `lum_min` and `lum_max` to their WCAG equal-contrast crossover so text
    /// never blends into a low-contrast midtone.
    pub fn with_colors(primary: [f32; 4], secondary: [f32; 4]) -> Self {
        let threshold = Self::equal_contrast_threshold(primary, secondary);
        Self {
            primary_color: primary,
            secondary_color: secondary,
            lum_min: threshold,
            lum_max: threshold,
            contrast_boost: 0.2,
        }
    }

    /// Sets the linear-luminance thresholds.
    pub fn with_thresholds(mut self, min: f32, max: f32) -> Self {
        self.lum_min = min;
        self.lum_max = max;
        self
    }

    /// Sets the contrast boost factor.
    pub fn with_contrast_boost(mut self, boost: f32) -> Self {
        self.contrast_boost = boost;
        self
    }
}

// =============================================================================
// Rich Text Support
// =============================================================================

/// Font weight for rich text spans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum FontWeight {
    /// Thin weight (100).
    Thin,
    /// Extra-light weight (200).
    ExtraLight,
    /// Light weight (300).
    Light,
    /// Normal/Regular weight (400).
    #[default]
    Normal,
    /// Medium weight (500).
    Medium,
    /// Semi-bold weight (600).
    SemiBold,
    /// Bold weight (700).
    Bold,
    /// Extra-bold weight (800).
    ExtraBold,
    /// Black/Heavy weight (900).
    Black,
}

impl FontWeight {
    /// Returns the numeric weight value (100-900).
    pub fn to_value(self) -> u16 {
        match self {
            Self::Thin => 100,
            Self::ExtraLight => 200,
            Self::Light => 300,
            Self::Normal => 400,
            Self::Medium => 500,
            Self::SemiBold => 600,
            Self::Bold => 700,
            Self::ExtraBold => 800,
            Self::Black => 900,
        }
    }
}

/// Font style (normal or italic).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FontStyle {
    /// Normal upright text.
    #[default]
    Normal,
    /// Italic text.
    Italic,
    /// Oblique text (slanted but not true italic).
    Oblique,
}

/// Visual stroke pattern for a text span's underline decoration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum UnderlineStyle {
    /// Continuous straight line below the baseline (default).
    #[default]
    Solid,
    /// Evenly spaced circular dots below the baseline (macOS spelling-error style).
    Dotted,
    /// Sinusoidal wavy squiggle below the baseline.
    Wavy,
}

/// Style overrides for a text span within rich text.
///
/// All fields are optional - `None` means inherit from the parent TextContent.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct SpanStyle {
    /// Override font size (in logical pixels).
    pub font_size: Option<f32>,
    /// Override text color.
    pub color: Option<Color>,
    /// Optional background highlight color drawn behind the span's glyphs.
    pub background: Option<Color>,
    /// Override font weight (bold, light, etc.).
    pub weight: Option<FontWeight>,
    /// Override font style (italic, oblique).
    pub style: Option<FontStyle>,
    /// Override font family name.
    pub font_family: Option<String>,
    /// Override letter spacing in logical pixels.
    pub letter_spacing: Option<f32>,
    /// Override OpenType font features.
    pub font_features: Option<FontFeatures>,
    /// Override OpenType variable-font axis settings.
    pub font_variations: Option<FontVariations>,
    /// Underline decoration.
    pub underline: bool,
    /// Optional underline color override (`None` inherits the span's text color).
    pub underline_color: Option<Color>,
    /// Visual pattern used when [`Self::underline`] is `true` (default: [`UnderlineStyle::Solid`]).
    pub underline_style: UnderlineStyle,
    /// Strikethrough decoration.
    pub strikethrough: bool,
    /// Optional strikethrough color override (`None` inherits the span's text color).
    pub strikethrough_color: Option<Color>,
}

impl SpanStyle {
    /// Creates a new empty span style (inherits everything).
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the font size.
    #[inline]
    pub fn font_size(mut self, size: f32) -> Self {
        self.font_size = Some(size);
        self
    }

    /// Sets the text color.
    #[inline]
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// Sets a background highlight color drawn behind the span's glyphs.
    #[inline]
    pub fn background(mut self, color: Color) -> Self {
        self.background = Some(color);
        self
    }

    /// Sets the font weight.
    #[inline]
    pub fn weight(mut self, weight: FontWeight) -> Self {
        self.weight = Some(weight);
        self
    }

    /// Sets bold weight.
    #[inline]
    pub fn bold(self) -> Self {
        self.weight(FontWeight::Bold)
    }

    /// Sets the font style.
    #[inline]
    pub fn style(mut self, style: FontStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// Sets italic style.
    #[inline]
    pub fn italic(self) -> Self {
        self.style(FontStyle::Italic)
    }

    /// Sets the font family for this span.
    ///
    /// Accepts a concrete family name or a CSS generic family (`"monospace"`,
    /// `"serif"`, `"sans-serif"`, `"cursive"`, `"fantasy"`, case-insensitive).
    /// Switching families on a span also resets default OpenType features to
    /// the target family rather than inheriting the surrounding sans-serif
    /// defaults.
    #[inline]
    pub fn font_family(mut self, family: impl Into<String>) -> Self {
        self.font_family = Some(family.into());
        self
    }

    /// Sets the letter spacing.
    #[inline]
    pub fn letter_spacing(mut self, spacing: f32) -> Self {
        self.letter_spacing = Some(spacing);
        self
    }

    /// Sets OpenType font features for this span.
    #[inline]
    pub fn font_features(mut self, features: FontFeatures) -> Self {
        self.font_features = Some(features);
        self
    }

    /// Sets OpenType variable-font axis settings for this span.
    #[inline]
    pub fn font_variations(mut self, variations: FontVariations) -> Self {
        self.font_variations = Some(variations);
        self
    }

    /// Enables underline decoration.
    #[inline]
    pub fn underline(mut self) -> Self {
        self.underline = true;
        self
    }

    /// Enables underline decoration with an explicit color.
    #[inline]
    pub fn underline_color(mut self, color: Color) -> Self {
        self.underline = true;
        self.underline_color = Some(color);
        self
    }

    /// Enables underline decoration with the given [`UnderlineStyle`].
    #[inline]
    pub fn underline_style(mut self, style: UnderlineStyle) -> Self {
        self.underline = true;
        self.underline_style = style;
        self
    }

    /// Enables a dotted underline decoration (e.g., macOS spellcheck error).
    #[inline]
    pub fn underline_dotted(self) -> Self {
        self.underline_style(UnderlineStyle::Dotted)
    }

    /// Enables a wavy underline decoration (e.g., spelling/grammar squiggle).
    #[inline]
    pub fn underline_wavy(self) -> Self {
        self.underline_style(UnderlineStyle::Wavy)
    }

    /// Enables strikethrough decoration.
    #[inline]
    pub fn strikethrough(mut self) -> Self {
        self.strikethrough = true;
        self
    }

    /// Enables strikethrough decoration with an explicit color.
    #[inline]
    pub fn strikethrough_color(mut self, color: Color) -> Self {
        self.strikethrough = true;
        self.strikethrough_color = Some(color);
        self
    }

    /// Returns true if any style property is set.
    pub fn has_overrides(&self) -> bool {
        self.font_size.is_some()
            || self.color.is_some()
            || self.background.is_some()
            || self.weight.is_some()
            || self.style.is_some()
            || self.font_family.is_some()
            || self.letter_spacing.is_some()
            || self.font_features.is_some()
            || self.font_variations.is_some()
            || self.underline
            || self.underline_color.is_some()
            || self.underline_style != UnderlineStyle::Solid
            || self.strikethrough
            || self.strikethrough_color.is_some()
    }

    /// Returns true if this span requests any quad-based decoration
    /// (background highlight, underline, or strikethrough).
    pub fn has_decorations(&self) -> bool {
        self.background.is_some() || self.underline || self.strikethrough
    }

    /// Overlays `other` on top of `self`: any set field in `other` replaces
    /// the corresponding field in `self`, and decoration flags OR together.
    #[cfg(feature = "text")]
    pub(crate) fn merge_from(&mut self, other: &Self) {
        if other.font_size.is_some() {
            self.font_size = other.font_size;
        }
        if other.color.is_some() {
            self.color = other.color;
        }
        if other.background.is_some() {
            self.background = other.background;
        }
        if other.weight.is_some() {
            self.weight = other.weight;
        }
        if other.style.is_some() {
            self.style = other.style;
        }
        if other.font_family.is_some() {
            self.font_family = other.font_family.clone();
        }
        if other.letter_spacing.is_some() {
            self.letter_spacing = other.letter_spacing;
        }
        if other.font_features.is_some() {
            self.font_features = other.font_features.clone();
        }
        if other.font_variations.is_some() {
            self.font_variations = other.font_variations.clone();
        }
        if other.underline {
            self.underline = true;
        }
        if other.underline_color.is_some() {
            self.underline_color = other.underline_color;
        }
        if other.underline_style != UnderlineStyle::Solid {
            self.underline_style = other.underline_style;
        }
        if other.strikethrough {
            self.strikethrough = true;
        }
        if other.strikethrough_color.is_some() {
            self.strikethrough_color = other.strikethrough_color;
        }
    }

    /// Hashes all style fields deterministically (using float bit patterns).
    pub(crate) fn hash_into(&self, hasher: &mut impl Hasher) {
        self.font_size.map(f32::to_bits).hash(hasher);
        hash_opt_color(self.color, hasher);
        hash_opt_color(self.background, hasher);
        self.weight.map(FontWeight::to_value).hash(hasher);
        self.style.map(|s| s as u8).hash(hasher);
        self.font_family.hash(hasher);
        self.letter_spacing.map(f32::to_bits).hash(hasher);
        self.font_features.hash(hasher);
        self.font_variations.hash(hasher);
        self.underline.hash(hasher);
        hash_opt_color(self.underline_color, hasher);
        (self.underline_style as u8).hash(hasher);
        self.strikethrough.hash(hasher);
        hash_opt_color(self.strikethrough_color, hasher);
    }

    /// Returns a copy scaled for a view tree's display/transform `scale` and
    /// multiplied by `opacity_mult`.
    pub(crate) fn scaled_and_faded(&self, scale: f32, opacity_mult: f32) -> Self {
        let mut out = self.clone();
        if (scale - 1.0).abs() > f32::EPSILON {
            if let Some(ref mut sz) = out.font_size {
                *sz *= scale;
            }
            if let Some(ref mut ls) = out.letter_spacing {
                *ls *= scale;
            }
        }
        if (opacity_mult - 1.0).abs() > f32::EPSILON {
            if let Some(ref mut c) = out.color {
                *c = c.with_alpha(c.alpha() * opacity_mult);
            }
            if let Some(ref mut c) = out.background {
                *c = c.with_alpha(c.alpha() * opacity_mult);
            }
            if let Some(ref mut c) = out.underline_color {
                *c = c.with_alpha(c.alpha() * opacity_mult);
            }
            if let Some(ref mut c) = out.strikethrough_color {
                *c = c.with_alpha(c.alpha() * opacity_mult);
            }
        }
        out
    }
}

/// A style override applied to a UTF-8 byte range of a text string.
///
/// Endpoints outside `0..text.len()` are clamped, non-character-boundary
/// offsets snap outward to valid UTF-8 boundaries, and empty or reversed
/// ranges are ignored without panicking. When multiple spans overlap, later
/// spans override earlier ones field by field.
#[derive(Debug, Clone, PartialEq)]
pub struct StyledSpan {
    /// UTF-8 byte range into the parent text string (`start..end`).
    pub range: Range<usize>,
    /// Style overrides applied to this range.
    pub style: SpanStyle,
}

impl StyledSpan {
    /// Creates a styled span over `range` with `style`.
    pub fn new(range: Range<usize>, style: SpanStyle) -> Self {
        Self { range, style }
    }

    /// Creates a colored span over `range`.
    pub fn color(range: Range<usize>, color: Color) -> Self {
        Self::new(range, SpanStyle::new().color(color))
    }

    /// Creates a bold span over `range`.
    pub fn bold(range: Range<usize>) -> Self {
        Self::new(range, SpanStyle::new().bold())
    }

    /// Creates an italic span over `range`.
    pub fn italic(range: Range<usize>) -> Self {
        Self::new(range, SpanStyle::new().italic())
    }

    /// Creates an underlined span over `range`.
    pub fn underline(range: Range<usize>) -> Self {
        Self::new(range, SpanStyle::new().underline())
    }

    /// Creates a strikethrough span over `range`.
    pub fn strikethrough(range: Range<usize>) -> Self {
        Self::new(range, SpanStyle::new().strikethrough())
    }

    /// Creates a background-highlighted span over `range`.
    pub fn background(range: Range<usize>, color: Color) -> Self {
        Self::new(range, SpanStyle::new().background(color))
    }

    /// Hashes this span deterministically.
    pub(crate) fn hash_into(&self, hasher: &mut impl Hasher) {
        self.range.start.hash(hasher);
        self.range.end.hash(hasher);
        self.style.hash_into(hasher);
    }
}

fn hash_opt_color(color: Option<Color>, hasher: &mut impl Hasher) {
    color.is_some().hash(hasher);
    if let Some(c) = color {
        for ch in c.to_linear_rgba() {
            ch.to_bits().hash(hasher);
        }
    }
}

/// Hashes a slice of [`StyledSpan`] deterministically.
pub(crate) fn hash_styled_spans(spans: &[StyledSpan], hasher: &mut impl Hasher) {
    spans.len().hash(hasher);
    for span in spans {
        span.hash_into(hasher);
    }
}

/// Returns true if any span requests a quad-based decoration (background,
/// underline, or strikethrough).
#[cfg(feature = "text")]
pub(crate) fn spans_have_decorations(spans: &[StyledSpan]) -> bool {
    spans.iter().any(|s| s.style.has_decorations())
}

/// A span of text with optional style overrides.
///
/// # Example
///
/// ```ignore
/// let span = TextSpan::new("bold text").style(SpanStyle::new().bold());
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct TextSpan {
    /// The text content of this span.
    pub text: String,
    /// Style overrides for this span (None = inherit from parent).
    pub span_style: Option<SpanStyle>,
}

impl TextSpan {
    /// Creates a new text span with no style overrides.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            span_style: None,
        }
    }

    /// Sets the style for this span.
    #[inline]
    pub fn style(mut self, style: SpanStyle) -> Self {
        self.span_style = Some(style);
        self
    }

    /// Creates a bold span.
    pub fn bold(text: impl Into<String>) -> Self {
        Self::new(text).style(SpanStyle::new().bold())
    }

    /// Creates an italic span.
    pub fn italic(text: impl Into<String>) -> Self {
        Self::new(text).style(SpanStyle::new().italic())
    }

    /// Creates a colored span.
    pub fn colored(text: impl Into<String>, color: Color) -> Self {
        Self::new(text).style(SpanStyle::new().color(color))
    }
}

/// Rich text content composed of multiple styled spans.
///
/// # Example
///
/// ```ignore
/// let rich = RichText::new()
///     .push("Hello, ")
///     .push(TextSpan::bold("world"))
///     .push("!");
/// ```
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RichText {
    /// The spans that make up this rich text.
    pub spans: Vec<TextSpan>,
}

impl RichText {
    /// Creates a new empty rich text.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a span to the rich text.
    pub fn push(mut self, span: impl Into<TextSpan>) -> Self {
        self.spans.push(span.into());
        self
    }

    /// Adds a plain text span.
    pub fn text(self, text: impl Into<String>) -> Self {
        self.push(TextSpan::new(text))
    }

    /// Adds a bold text span.
    pub fn bold(self, text: impl Into<String>) -> Self {
        self.push(TextSpan::bold(text))
    }

    /// Adds an italic text span.
    pub fn italic(self, text: impl Into<String>) -> Self {
        self.push(TextSpan::italic(text))
    }

    /// Adds a colored text span.
    pub fn colored(self, text: impl Into<String>, color: Color) -> Self {
        self.push(TextSpan::colored(text, color))
    }

    /// Returns true if the rich text has no content.
    pub fn is_empty(&self) -> bool {
        self.spans.is_empty() || self.spans.iter().all(|s| s.text.is_empty())
    }

    /// Returns the total text content without styling.
    pub fn plain_text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }

    /// Flattens this rich text into its concatenated plain text and
    /// byte-range [`StyledSpan`] list.
    pub fn into_text_and_spans(self) -> (String, Vec<StyledSpan>) {
        let total_len: usize = self.spans.iter().map(|s| s.text.len()).sum();
        let mut text = String::with_capacity(total_len);
        let mut styled = Vec::new();
        for span in self.spans {
            let start = text.len();
            text.push_str(&span.text);
            let end = text.len();
            if start < end
                && let Some(style) = span.span_style
                && style.has_overrides()
            {
                styled.push(StyledSpan {
                    range: start..end,
                    style,
                });
            }
        }
        (text, styled)
    }

    /// Clones this rich text into its concatenated plain text and
    /// byte-range [`StyledSpan`] list.
    pub fn to_text_and_spans(&self) -> (String, Vec<StyledSpan>) {
        self.clone().into_text_and_spans()
    }

    /// Convert the rich text to HTML markup.
    ///
    /// This generates HTML that can be placed on the clipboard for pasting
    /// into other applications that support rich text.
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::{RichText, Color};
    ///
    /// let rt = RichText::new()
    ///     .text("Hello, ")
    ///     .bold("world")
    ///     .text("!");
    ///
    /// let html = rt.to_html();
    /// assert!(html.contains("<strong>world</strong>"));
    /// ```
    pub fn to_html(&self) -> String {
        let mut html = String::new();

        for span in &self.spans {
            let text = html_escape(&span.text);

            if let Some(ref style) = span.span_style {
                // Build inline style and determine tags
                let mut inline_styles = Vec::new();
                let mut open_tags = Vec::new();
                let mut close_tags = Vec::new();

                // Font size
                if let Some(size) = style.font_size {
                    inline_styles.push(format!("font-size: {size}px"));
                }

                // Color
                if let Some(color) = style.color {
                    let [r, g, b, _] = color.to_linear_rgba();
                    let r = (r * 255.0) as u8;
                    let g = (g * 255.0) as u8;
                    let b = (b * 255.0) as u8;
                    inline_styles.push(format!("color: rgb({r}, {g}, {b})"));
                }

                // Background color
                if let Some(bg) = style.background {
                    let [r, g, b, _] = bg.to_linear_rgba();
                    let r = (r * 255.0) as u8;
                    let g = (g * 255.0) as u8;
                    let b = (b * 255.0) as u8;
                    inline_styles.push(format!("background-color: rgb({r}, {g}, {b})"));
                }

                // Font family
                if let Some(ref family) = style.font_family {
                    inline_styles.push(format!("font-family: {family}"));
                }

                // Bold (use <strong> tag for semantics)
                if matches!(
                    style.weight,
                    Some(FontWeight::Bold | FontWeight::ExtraBold | FontWeight::Black)
                ) {
                    open_tags.push("<strong>");
                    close_tags.push("</strong>");
                } else if let Some(weight) = style.weight {
                    inline_styles.push(format!("font-weight: {}", weight.to_value()));
                }

                // Italic (use <em> tag for semantics)
                if matches!(style.style, Some(FontStyle::Italic)) {
                    open_tags.push("<em>");
                    close_tags.push("</em>");
                } else if matches!(style.style, Some(FontStyle::Oblique)) {
                    inline_styles.push("font-style: oblique".to_string());
                }

                // Underline
                if style.underline {
                    open_tags.push("<u>");
                    close_tags.push("</u>");
                }

                // Strikethrough
                if style.strikethrough {
                    open_tags.push("<s>");
                    close_tags.push("</s>");
                }

                // Font features
                if let Some(ref features) = style.font_features
                    && !features.is_empty()
                {
                    let css_features: Vec<String> = features
                        .as_slice()
                        .iter()
                        .map(|f| {
                            let tag = std::str::from_utf8(&f.tag).unwrap_or("????");
                            format!("\"{tag}\" {}", f.value)
                        })
                        .collect();
                    inline_styles.push(format!(
                        "font-feature-settings: {}",
                        css_features.join(", ")
                    ));
                }

                // Build the HTML for this span
                for tag in &open_tags {
                    html.push_str(tag);
                }

                if !inline_styles.is_empty() {
                    html.push_str("<span style=\"");
                    html.push_str(&inline_styles.join("; "));
                    html.push_str("\">");
                    html.push_str(&text);
                    html.push_str("</span>");
                } else {
                    html.push_str(&text);
                }

                for tag in close_tags.iter().rev() {
                    html.push_str(tag);
                }
            } else {
                // No style, just output the text
                html.push_str(&text);
            }
        }

        html
    }
}

/// Escape HTML special characters.
fn html_escape(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '"' => result.push_str("&quot;"),
            '\'' => result.push_str("&#39;"),
            _ => result.push(c),
        }
    }
    result
}

impl From<&str> for TextSpan {
    fn from(s: &str) -> Self {
        TextSpan::new(s)
    }
}

impl From<String> for TextSpan {
    fn from(s: String) -> Self {
        TextSpan::new(s)
    }
}

/// The body of text content - either plain or rich.
#[derive(Debug, Clone, PartialEq)]
pub enum TextBody {
    /// Plain text without inline styling.
    Plain(String),
    /// Rich text with multiple styled spans.
    Rich(RichText),
}

impl TextBody {
    /// Returns the plain text content (stripping any styling).
    pub fn plain_text(&self) -> String {
        match self {
            Self::Plain(s) => s.clone(),
            Self::Rich(r) => r.plain_text(),
        }
    }

    /// Returns true if the text body is empty.
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Plain(s) => s.is_empty(),
            Self::Rich(r) => r.is_empty(),
        }
    }

    /// Returns true if this is rich text.
    pub fn is_rich(&self) -> bool {
        matches!(self, Self::Rich(_))
    }
}

impl Default for TextBody {
    fn default() -> Self {
        Self::Plain(String::new())
    }
}

impl From<&str> for TextBody {
    fn from(s: &str) -> Self {
        Self::Plain(s.to_string())
    }
}

impl From<String> for TextBody {
    fn from(s: String) -> Self {
        Self::Plain(s)
    }
}

impl From<RichText> for TextBody {
    fn from(r: RichText) -> Self {
        Self::Rich(r)
    }
}

/// Horizontal text alignment within the View's content area.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TextAlign {
    /// Align text to the start (left in LTR, right in RTL).
    #[default]
    Start,
    /// Center text horizontally.
    Center,
    /// Align text to the end (right in LTR, left in RTL).
    End,
}

/// Vertical text alignment within the View's content area.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TextValign {
    /// Align text to the top.
    Top,
    /// Center text vertically.
    #[default]
    Center,
    /// Align text to the bottom.
    Bottom,
}

/// How text overflow is handled when content exceeds View bounds.
///
/// Text wraps by default: a run inside a bounded width breaks onto further
/// lines rather than losing content, and one with no bound stays a single
/// line. Chrome that must stay on one line asks for it with
/// [`View::truncate`](crate::View::truncate). Nothing defaults to clipping,
/// which drops text with no visual indicator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TextOverflow {
    /// Text is clipped at View bounds with no visual indicator. An editor
    /// that scrolls its own text wants this; a label never does.
    Clip,
    /// Text is truncated with "..." at the end when it overflows.
    Ellipsis,
    /// Text is truncated with "..." in the middle, preserving both start and end.
    ///
    /// This is useful for file paths and other content where both the beginning
    /// (directory) and end (filename) are important.
    ///
    /// # Example
    /// `/Users/you/Documents/ImportantFile.txt` → `/Users/.../ImportantFile.txt`
    MiddleEllipsis,
    /// Text wraps to multiple lines (the default).
    Wrap {
        /// Maximum number of lines; the last one is truncated with an
        /// ellipsis. `None` means unlimited.
        max_lines: Option<u32>,
    },
}

impl Default for TextOverflow {
    fn default() -> Self {
        Self::Wrap { max_lines: None }
    }
}

impl TextOverflow {
    /// The line cap a wrapped run carries; `None` for unlimited or
    /// single-line modes.
    pub fn max_lines(self) -> Option<u32> {
        match self {
            Self::Wrap { max_lines } => max_lines,
            _ => None,
        }
    }
}

/// Text content associated with a View.
///
/// Views with text content will have their intrinsic size computed
/// based on text dimensions during layout. This enables proper sizing
/// for buttons, labels, and other text-containing widgets.
///
/// # Example
///
/// ```ignore
/// use lumina::{TextContent, Color, TextAlign, TextOverflow};
///
/// let content = TextContent::new("Hello, World!")
///     .font_size(16.0)
///     .align(TextAlign::Center);
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TextContent {
    /// The text string to display.
    pub text: String,
    /// Per-range style overrides applied to byte ranges of [`text`](Self::text).
    ///
    /// Empty for uniform plain text (zero heap allocation). Overlapping spans
    /// merge in order so later spans override earlier ones per field.
    pub spans: Vec<StyledSpan>,
    /// The role of the text in the type ramp. Size, line height, weight and
    /// letter spacing come from this tier, except where
    /// [`overrides`](Self::overrides) sets them.
    pub tier: TextTier,
    /// The metrics set explicitly, which the tier does not replace.
    pub overrides: TextMetricOverrides,
    /// Font size in logical pixels, resolved from the tier and overrides.
    pub font_size: f32,
    /// Line height in logical pixels, resolved from the tier and overrides.
    pub line_height: f32,
    /// Explicit horizontal alignment within the View.
    ///
    /// When `None` (default), leaf text follows the view's flex alignment on
    /// the horizontal axis (`justify_content` in rows, `align_items` in
    /// columns, including [`Style::center`](crate::api::Style::center)),
    /// falling back to [`TextAlign::Start`].
    pub align: Option<TextAlign>,
    /// Explicit vertical alignment within the View.
    ///
    /// When `None` (default), leaf text follows the view's flex alignment on
    /// the vertical axis (`align_items` in rows, `justify_content` in
    /// columns), falling back to [`TextValign::Center`].
    pub valign: Option<TextValign>,
    /// Overflow behavior when text exceeds bounds.
    pub overflow: TextOverflow,
    /// Optional drop shadow effect.
    pub shadow: Option<TextShadow>,
    /// Optional outline/stroke effect.
    pub outline: Option<TextOutline>,
    /// Optional backdrop-adaptive coloring; overrides `color` per pixel.
    pub vibrant: Option<VibrantTextConfig>,
    /// Font family name (e.g. "Inter", "Segoe UI", "DejaVu Sans").
    ///
    /// When `None`, the system default font is used. The font name is resolved
    /// against Lumina's font collection, which falls back to sans-serif if the
    /// font is not found.
    pub font_family: Option<String>,
    /// Letter spacing (tracking) in logical pixels, resolved from the tier
    /// and overrides.
    ///
    /// Positive values increase spacing between characters,
    /// negative values tighten spacing.
    pub letter_spacing: f32,
    /// Font weight, resolved from the tier and overrides (None = Normal/400).
    ///
    /// Requires the font to have the requested weight variant available;
    /// the shaping engine falls back to the closest available weight or
    /// variable-font axis.
    pub weight: Option<FontWeight>,
    /// Font style (None = Normal/upright).
    ///
    /// When set to `Italic`, the shaping engine resolves the actual italic
    /// typeface from the font family (with designer-crafted italic letterforms).
    /// When set to `Oblique`, it uses an oblique/slanted variant.
    /// Falls back to the closest available style.
    pub style: Option<FontStyle>,
    /// OpenType font features (ligatures, small caps, stylistic sets, etc.).
    ///
    /// When set, these features are passed to the shaping engine (HarfRust)
    /// during text layout. The font must support the requested features for
    /// them to have any visible effect.
    pub font_features: Option<FontFeatures>,
    /// OpenType variable-font axis settings (`wght`, `opsz`, `wdth`, `GRAD`, etc.).
    pub font_variations: Option<FontVariations>,
    /// Editing decorations (caret, selection) for this text.
    ///
    /// When present, the compositor emits caret and selection quads
    /// using the shaped text buffer. Declared by the widget; geometry
    /// computed at render time using real text metrics.
    pub edit_info: Option<TextEditInfo>,
    /// Resolution-independent SDF rendering for this text.
    ///
    /// When `true`, glyphs are rendered from the MTSDF atlas and stay sharp
    /// at any size — each glyph is cached once regardless of how many sizes
    /// it appears at, so animated font sizes cannot exhaust the atlas.
    /// When `false` (the default), glyphs use the raster atlas, which is
    /// more memory-efficient for text at a fixed size.
    ///
    /// Requires the `text-sdf` feature; without it (or when SDF resources
    /// are unavailable at runtime) the text falls back to raster rendering.
    pub scalable: bool,
}

/// Text metrics set explicitly on a [`TextContent`], which its
/// [`tier`](TextContent::tier) does not replace when it resolves.
///
/// Also carried by [`Style`](crate::api::Style) to propagate inheritable
/// typography down to descendant [`TextTier::Body`] text leaves.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextMetricOverrides {
    /// Font size in logical pixels.
    pub size: Option<f32>,
    /// Line height in logical pixels.
    pub line_height: Option<f32>,
    /// Font weight.
    pub weight: Option<FontWeight>,
    /// Letter spacing in logical pixels.
    pub letter_spacing: Option<f32>,
}

impl TextMetricOverrides {
    /// Returns `true` when no metric override is set.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.size.is_none()
            && self.line_height.is_none()
            && self.weight.is_none()
            && self.letter_spacing.is_none()
    }

    /// Creates overrides covering all four fields from a resolved
    /// [`TextMetrics`](crate::api::design::TextMetrics).
    #[inline]
    pub const fn from_metrics(metrics: crate::api::design::TextMetrics) -> Self {
        Self {
            size: Some(metrics.size),
            line_height: Some(metrics.line_height),
            weight: Some(metrics.weight),
            letter_spacing: Some(metrics.letter_spacing),
        }
    }

    /// Combines an ancestor's inherited metrics (`self`) with a descendant's
    /// overrides (`child`).
    ///
    /// Every field set on `child` overrides `self`. When `child` overrides
    /// `size` without specifying `line_height`, any ancestor `line_height` is
    /// cleared so leaf text scales its leading proportionally to the new size
    /// rather than clipping against an ancestor's smaller line height.
    #[inline]
    pub const fn merge(self, child: Self) -> Self {
        let line_height = match (child.size, child.line_height) {
            (Some(_), None) => None,
            (_, Some(lh)) => Some(lh),
            (None, None) => self.line_height,
        };
        Self {
            size: match child.size {
                Some(s) => Some(s),
                None => self.size,
            },
            line_height,
            weight: match child.weight {
                Some(w) => Some(w),
                None => self.weight,
            },
            letter_spacing: match child.letter_spacing {
                Some(ls) => Some(ls),
                None => self.letter_spacing,
            },
        }
    }

    /// Hashes all fields deterministically by bit representation.
    pub(crate) fn hash_fields(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;

        self.size.map(f32::to_bits).hash(hasher);
        self.line_height.map(f32::to_bits).hash(hasher);
        self.weight.map(FontWeight::to_value).hash(hasher);
        self.letter_spacing.map(f32::to_bits).hash(hasher);
    }
}

/// Effective typography metrics for a [`TextContent`] after folding any
/// inherited [`Style`](crate::api::Style) typography overrides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ResolvedTextMetrics {
    pub font_size: f32,
    pub line_height: f32,
    pub weight: Option<FontWeight>,
    pub letter_spacing: f32,
}

// =============================================================================
// Text Edit Decorations
// =============================================================================

/// Editing decorations for a text view (caret, selection).
///
/// Declared by the widget; geometry computed by the compositor using
/// the shaped text buffer.
#[derive(Debug, Clone, PartialEq)]
pub struct TextEditInfo {
    /// Caret (insertion cursor) to render.
    pub caret: Option<CaretInfo>,
    /// Selection highlight range.
    pub selection: Option<SelectionInfo>,
}

/// Caret (insertion cursor) rendering parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct CaretInfo {
    /// Byte offset in the text string.
    pub byte_offset: usize,
    /// Caret color. Alpha channel controls visibility — animate it
    /// with a spring or eased signal for smooth fade-in/fade-out
    /// (e.g., a search-bar caret pulse). No separate `visible`
    /// bool; `color.a = 0.0` means invisible.
    pub color: Color,
    /// Caret width in logical pixels (default: 2.0).
    pub width: f32,
    /// Corner radius. `0.0` = sharp rectangle, `width / 2.0` = capsule
    /// (stadium shape with fully rounded ends, like macOS Spotlight).
    pub corner_radius: f32,
    /// Extra logical pixels added above and below the line height.
    /// The caret's total height = line_height + 2 * height_padding.
    /// Use this to make the caret taller than the text glyphs
    /// (e.g., 2.0 for Spotlight-style overshoot).
    pub height_padding: f32,
}

/// Selection highlight rendering parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectionInfo {
    /// Selection anchor byte offset.
    pub anchor: usize,
    /// Selection active (cursor) byte offset.
    pub active: usize,
    /// Selection highlight background color.
    pub color: Color,
}

impl Default for TextContent {
    fn default() -> Self {
        let body = DesignTokens::default().text(TextTier::Body);
        Self {
            text: String::new(),
            spans: Vec::new(),
            tier: TextTier::Body,
            overrides: TextMetricOverrides::default(),
            font_size: body.size,
            line_height: body.line_height,
            align: None,
            valign: None,
            overflow: TextOverflow::default(),
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: None,
            letter_spacing: body.letter_spacing,
            weight: Some(body.weight),
            style: None,
            font_features: None,
            font_variations: None,
            edit_info: None,
            scalable: false,
        }
    }
}

impl TextContent {
    /// Creates new text content with the given string.
    ///
    /// The text is [`TextTier::Body`], resolved against the default design
    /// tokens (14px, 1.4 leading) until a view tree resolves it against its
    /// own; color is inherited, alignment start/center, overflow wraps.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let content = TextContent::new("Hello");
    /// assert_eq!(content.text, "Hello");
    /// assert_eq!(content.font_size, 14.0);
    /// ```
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }

    /// Creates text content from a [`RichText`], flattening its spans into
    /// [`text`](Self::text) and [`spans`](Self::spans).
    pub fn from_rich(rich: RichText) -> Self {
        let (text, spans) = rich.into_text_and_spans();
        Self {
            text,
            spans,
            ..Default::default()
        }
    }

    /// Sets per-range style overrides over byte ranges of [`text`](Self::text).
    #[inline]
    pub fn spans(mut self, spans: impl IntoIterator<Item = StyledSpan>) -> Self {
        self.spans = spans.into_iter().collect();
        self
    }

    /// Whether this text is measured and rendered at all.
    ///
    /// Empty text takes no space and draws nothing, unless it carries edit
    /// state: an empty field still has a line, and its caret sits on it.
    pub fn is_laid_out(&self) -> bool {
        !self.text.is_empty() || self.edit_info.is_some()
    }

    /// Sets the type-ramp tier in place, dropping any explicitly set metrics.
    #[inline]
    pub fn set_tier(&mut self, tier: TextTier) {
        self.tier = tier;
        self.overrides = TextMetricOverrides::default();
        self.resolve(&DesignTokens::default());
    }

    /// Sets the type-ramp tier, dropping any explicitly set metrics.
    #[inline]
    pub fn tier(mut self, tier: TextTier) -> Self {
        self.set_tier(tier);
        self
    }

    /// Sets the font size in logical pixels in place, keeping the tier.
    #[inline]
    pub fn set_font_size(&mut self, size: f32) {
        self.overrides.size = Some(size);
        self.overrides.line_height = None;
        self.resolve(&DesignTokens::default());
    }

    /// Sets the font size in logical pixels, keeping the tier.
    ///
    /// Line height follows the size at the tier's leading ratio, and any
    /// line height set before this is dropped; set one after it to keep it.
    ///
    /// A size below zero, an infinite one, or one that is not a number
    /// counts as zero, and text of no size draws nothing and takes no width.
    #[inline]
    pub fn font_size(mut self, size: f32) -> Self {
        self.set_font_size(size);
        self
    }

    /// Sets the line height in logical pixels in place.
    #[inline]
    pub fn set_line_height(&mut self, height: f32) {
        self.overrides.line_height = Some(height);
        self.line_height = height;
    }

    /// Sets the line height in logical pixels.
    ///
    /// Use this to override the tier's leading. A height below zero, an
    /// infinite one, or one that is not a number counts as zero: the text
    /// draws about its line and takes no height.
    #[inline]
    pub fn line_height(mut self, height: f32) -> Self {
        self.set_line_height(height);
        self
    }

    /// Fills the resolved metrics from the tier against `tokens`, keeping
    /// every metric in [`overrides`](Self::overrides).
    ///
    /// An overridden size keeps the tier's leading ratio, so a 12px control
    /// label still has the control tier's rhythm.
    pub fn resolve(&mut self, tokens: &DesignTokens) {
        let tier = tokens.text(self.tier);
        let metrics = match self.overrides.size {
            Some(size) => tier.with_size(size),
            None => tier,
        };
        self.font_size = metrics.size;
        self.line_height = self.overrides.line_height.unwrap_or(metrics.line_height);
        self.weight = Some(self.overrides.weight.unwrap_or(metrics.weight));
        self.letter_spacing = self
            .overrides
            .letter_spacing
            .unwrap_or(metrics.letter_spacing);
    }

    /// Resolves effective `(font_size, line_height, weight, letter_spacing)`
    /// against inherited [`Style`](crate::api::Style) typography overrides.
    ///
    /// Precedence (highest to lowest):
    /// 1. Explicit metric overrides on this [`TextContent`] (`self.overrides`).
    /// 2. Explicit non-[`TextTier::Body`] tiers (e.g. `Heading`, `Caption`)
    ///    keep their tier's metrics untouched by container typography.
    /// 3. Inherited [`Style`](crate::api::Style) typography overrides.
    /// 4. This leaf's resolved [`TextTier::Body`] metrics.
    #[inline]
    pub(crate) fn resolved_metrics(&self, inherited: TextMetricOverrides) -> ResolvedTextMetrics {
        if inherited.is_empty() || self.tier != TextTier::Body {
            return ResolvedTextMetrics {
                font_size: self.font_size,
                line_height: self.line_height,
                weight: self.weight,
                letter_spacing: self.letter_spacing,
            };
        }

        let font_size = self
            .overrides
            .size
            .or(inherited.size)
            .unwrap_or(self.font_size);
        let line_height = if let Some(lh) = self.overrides.line_height {
            lh
        } else if self.overrides.size.is_some() {
            self.line_height
        } else if let Some(lh) = inherited.line_height {
            lh
        } else if let Some(sz) = inherited.size {
            if self.font_size > 0.0 {
                self.line_height * (sz / self.font_size)
            } else {
                self.line_height
            }
        } else {
            self.line_height
        };
        let weight = self.overrides.weight.or(inherited.weight).or(self.weight);
        let letter_spacing = self
            .overrides
            .letter_spacing
            .or(inherited.letter_spacing)
            .unwrap_or(self.letter_spacing);

        ResolvedTextMetrics {
            font_size,
            line_height,
            weight,
            letter_spacing,
        }
    }

    /// Sets the horizontal text alignment, overriding flex alignment.
    #[inline]
    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = Some(align);
        self
    }

    /// Sets the vertical text alignment, overriding flex alignment.
    #[inline]
    pub fn valign(mut self, valign: TextValign) -> Self {
        self.valign = Some(valign);
        self
    }

    /// Centers text both horizontally and vertically.
    ///
    /// Shorthand for `.align(TextAlign::Center).valign(TextValign::Center)`.
    #[inline]
    pub fn centered(mut self) -> Self {
        self.align = Some(TextAlign::Center);
        self.valign = Some(TextValign::Center);
        self
    }

    /// Resolves effective horizontal text alignment against the owning view's
    /// flex [`Style`](crate::api::Style).
    ///
    /// Explicit [`align`](Self::align) always wins. When `None`, direct text
    /// on a view behaves like a single anonymous flex item along the
    /// horizontal axis so `.center()`, `.justify(End)`, and `.column().align(Center)`
    /// position leaf text consistently with flex children.
    pub fn resolved_align(&self, style: &crate::api::Style) -> TextAlign {
        use crate::api::style::{AlignItems, FlexDirection, JustifyContent};

        if let Some(align) = self.align {
            return align;
        }
        match style.flex_direction {
            FlexDirection::Row => match style.justify_content {
                JustifyContent::Center
                | JustifyContent::SpaceAround
                | JustifyContent::SpaceEvenly => TextAlign::Center,
                JustifyContent::End => TextAlign::End,
                JustifyContent::Start | JustifyContent::SpaceBetween => TextAlign::Start,
            },
            FlexDirection::RowReverse => match style.justify_content {
                JustifyContent::Center
                | JustifyContent::SpaceAround
                | JustifyContent::SpaceEvenly => TextAlign::Center,
                JustifyContent::Start | JustifyContent::SpaceBetween => TextAlign::End,
                JustifyContent::End => TextAlign::Start,
            },
            FlexDirection::Column | FlexDirection::ColumnReverse => match style.align_items {
                AlignItems::Center => TextAlign::Center,
                AlignItems::End => TextAlign::End,
                AlignItems::Start | AlignItems::Stretch => TextAlign::Start,
            },
        }
    }

    /// Resolves effective vertical text alignment against the owning view's
    /// flex [`Style`](crate::api::Style).
    ///
    /// Explicit [`valign`](Self::valign) always wins. When `None`, explicit
    /// flex alignments on the vertical axis take effect while default flex
    /// values (`AlignItems::Stretch` in rows, `JustifyContent::Start` in
    /// columns) preserve [`TextValign::Center`].
    pub fn resolved_valign(&self, style: &crate::api::Style) -> TextValign {
        use crate::api::style::{AlignItems, FlexDirection, JustifyContent};

        if let Some(valign) = self.valign {
            return valign;
        }
        match style.flex_direction {
            FlexDirection::Row | FlexDirection::RowReverse => match style.align_items {
                AlignItems::Start => TextValign::Top,
                AlignItems::End => TextValign::Bottom,
                AlignItems::Center | AlignItems::Stretch => TextValign::Center,
            },
            FlexDirection::Column => match style.justify_content {
                JustifyContent::End => TextValign::Bottom,
                JustifyContent::Start
                | JustifyContent::Center
                | JustifyContent::SpaceBetween
                | JustifyContent::SpaceAround
                | JustifyContent::SpaceEvenly => TextValign::Center,
            },
            FlexDirection::ColumnReverse => match style.justify_content {
                JustifyContent::End => TextValign::Top,
                JustifyContent::Start
                | JustifyContent::Center
                | JustifyContent::SpaceBetween
                | JustifyContent::SpaceAround
                | JustifyContent::SpaceEvenly => TextValign::Center,
            },
        }
    }

    /// Sets the overflow behavior.
    #[inline]
    pub fn overflow(mut self, overflow: TextOverflow) -> Self {
        self.overflow = overflow;
        self
    }

    /// Enables text wrapping with optional line limit.
    ///
    /// Shorthand for `.overflow(TextOverflow::Wrap { max_lines })`.
    #[inline]
    pub fn wrap(self, max_lines: Option<u32>) -> Self {
        self.overflow(TextOverflow::Wrap { max_lines })
    }

    /// Adds a hard drop shadow to the text.
    ///
    /// # Arguments
    ///
    /// * `color` - Shadow color (typically semi-transparent black)
    /// * `offset` - Shadow displacement [x, y] in pixels
    ///
    /// # Example
    ///
    /// ```ignore
    /// let content = TextContent::new("Shadowed")
    ///     .shadow(Color::BLACK.with_alpha(0.6), [2.0, 2.0]);
    /// ```
    #[inline]
    pub fn shadow(mut self, color: Color, offset: [f32; 2]) -> Self {
        self.shadow = Some(TextShadow::new(color, offset));
        self
    }

    /// Adds a blurred drop shadow to the text.
    ///
    /// # Arguments
    ///
    /// * `color` - Shadow color (typically semi-transparent black)
    /// * `offset` - Shadow displacement [x, y] in pixels
    /// * `blur` - Shadow blur radius in pixels
    ///
    /// # Example
    ///
    /// ```ignore
    /// let content = TextContent::new("Soft Shadow")
    ///     .shadow_blur(Color::BLACK.with_alpha(0.4), [3.0, 3.0], 4.0);
    /// ```
    #[inline]
    pub fn shadow_blur(mut self, color: Color, offset: [f32; 2], blur: f32) -> Self {
        self.shadow = Some(TextShadow::new(color, offset).blur(blur));
        self
    }

    /// Adds an outline/stroke to the text.
    ///
    /// # Arguments
    ///
    /// * `color` - Outline color
    /// * `width` - Outline thickness in pixels
    ///
    /// # Example
    ///
    /// ```ignore
    /// let content = TextContent::new("Outlined")
    ///     .outline(Color::BLACK, 1.5);
    /// ```
    #[inline]
    pub fn outline(mut self, color: Color, width: f32) -> Self {
        self.outline = Some(TextOutline::new(color, width));
        self
    }

    /// Makes the text backdrop-adaptive with a custom [`VibrantTextConfig`].
    ///
    /// The text's `color` is replaced per pixel by the config's primary or
    /// secondary color according to the luminance behind it.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let content = TextContent::new("Overlay")
    ///     .vibrant(VibrantTextConfig::with_colors(
    ///         [0.9, 0.95, 1.0, 1.0],
    ///         [0.05, 0.1, 0.15, 1.0],
    ///     ));
    /// ```
    #[inline]
    pub fn vibrant(mut self, config: VibrantTextConfig) -> Self {
        self.vibrant = Some(config);
        self
    }

    /// Makes the text backdrop-adaptive with the default palette: white over
    /// dark backdrops, near-black over light ones.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let content = TextContent::new("Menu Item").vibrant_auto();
    /// ```
    #[inline]
    pub fn vibrant_auto(self) -> Self {
        self.vibrant(VibrantTextConfig::default())
    }

    /// Sets the font family name.
    ///
    /// Accepts either a concrete installed/loaded family name or a CSS generic
    /// family (`"monospace"`, `"serif"`, `"sans-serif"`, `"cursive"`,
    /// `"fantasy"`, matched case-insensitively). Unknown or unavailable names
    /// fall back to the default sans-serif family.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let content = TextContent::new("Hello")
    ///     .font_family("Inter");
    /// ```
    #[inline]
    pub fn font_family(mut self, family: impl Into<String>) -> Self {
        self.font_family = Some(family.into());
        self
    }

    /// Sets the letter spacing (tracking) in logical pixels in place.
    #[inline]
    pub fn set_letter_spacing(&mut self, spacing: f32) {
        self.overrides.letter_spacing = Some(spacing);
        self.letter_spacing = spacing;
    }

    /// Sets the letter spacing (tracking) in logical pixels.
    ///
    /// Positive values spread characters apart, negative values tighten them.
    #[inline]
    pub fn letter_spacing(mut self, spacing: f32) -> Self {
        self.set_letter_spacing(spacing);
        self
    }

    /// Sets the font weight in place.
    #[inline]
    pub fn set_weight(&mut self, weight: FontWeight) {
        self.overrides.weight = Some(weight);
        self.weight = Some(weight);
    }

    /// Sets the font weight.
    ///
    /// The font must have the requested weight variant available. If not,
    /// the font matcher falls back to the closest available weight.
    #[inline]
    pub fn weight(mut self, weight: FontWeight) -> Self {
        self.set_weight(weight);
        self
    }

    /// Sets the font weight to bold (700).
    ///
    /// Shorthand for `.weight(FontWeight::Bold)`.
    #[inline]
    pub fn bold(self) -> Self {
        self.weight(FontWeight::Bold)
    }

    /// Sets OpenType font features.
    ///
    /// These features are applied during text shaping. The font must support
    /// the requested features for them to have any visible effect.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{TextContent, FontFeatures};
    ///
    /// let content = TextContent::new("0123456789")
    ///     .font_features(FontFeatures::new().tabular_figures().slashed_zero());
    /// ```
    #[inline]
    pub fn font_features(mut self, features: FontFeatures) -> Self {
        self.font_features = Some(features);
        self
    }

    /// Sets OpenType variable-font axis settings (`wght`, `opsz`, `wdth`, `GRAD`, etc.).
    #[inline]
    pub fn font_variations(mut self, variations: FontVariations) -> Self {
        self.font_variations = Some(variations);
        self
    }

    /// Returns true if this text content has any styling effects.
    ///
    /// Returns true if shadow or outline are set.
    #[inline]
    pub fn has_effects(&self) -> bool {
        self.shadow.is_some() || self.outline.is_some()
    }

    /// Returns true if the text content is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Returns true if overflow mode allows multiple lines.
    #[inline]
    pub fn is_multiline(&self) -> bool {
        matches!(self.overflow, TextOverflow::Wrap { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_values() {
        let content = TextContent::default();
        assert!(content.text.is_empty());
        assert_eq!(content.tier, TextTier::Body);
        assert_eq!(content.font_size, 14.0);
        assert!((content.line_height - 14.0 * 1.4).abs() < 1e-4);
        assert_eq!(content.weight, Some(FontWeight::Normal));
        assert_eq!(content.align, None);
        assert_eq!(content.valign, None);
        assert_eq!(content.overflow, TextOverflow::Wrap { max_lines: None });
    }

    #[test]
    fn new_with_text() {
        let content = TextContent::new("Hello");
        assert_eq!(content.text, "Hello");
        assert_eq!(content.font_size, 14.0);
    }

    #[test]
    fn font_size_keeps_the_tier_leading_ratio() {
        let content = TextContent::new("Test").font_size(20.0);
        assert_eq!(content.font_size, 20.0);
        assert!((content.line_height - 20.0 * 1.4).abs() < 1e-4);

        let control = TextContent::new("Test")
            .tier(TextTier::Control)
            .font_size(20.0);
        assert!((control.line_height - 20.0 * 1.2).abs() < 1e-4);
    }

    #[test]
    fn line_height_override() {
        let content = TextContent::new("Test").font_size(20.0).line_height(30.0);
        assert_eq!(content.font_size, 20.0);
        assert_eq!(content.line_height, 30.0);
    }

    #[test]
    fn builder_chain() {
        let content = TextContent::new("Hello")
            .font_size(16.0)
            .align(TextAlign::Center)
            .valign(TextValign::Top)
            .overflow(TextOverflow::Ellipsis);

        assert_eq!(content.text, "Hello");
        assert_eq!(content.font_size, 16.0);
        assert_eq!(content.align, Some(TextAlign::Center));
        assert_eq!(content.valign, Some(TextValign::Top));
        assert_eq!(content.overflow, TextOverflow::Ellipsis);
    }

    #[test]
    fn centered_shorthand() {
        let content = TextContent::new("Test").centered();
        assert_eq!(content.align, Some(TextAlign::Center));
        assert_eq!(content.valign, Some(TextValign::Center));
    }

    #[test]
    fn wrap_shorthand() {
        let content = TextContent::new("Test").wrap(Some(3));
        assert_eq!(content.overflow, TextOverflow::Wrap { max_lines: Some(3) });
    }

    #[test]
    fn wrap_unlimited() {
        let content = TextContent::new("Test").wrap(None);
        assert_eq!(content.overflow, TextOverflow::Wrap { max_lines: None });
    }

    #[test]
    fn is_empty() {
        assert!(TextContent::default().is_empty());
        assert!(TextContent::new("").is_empty());
        assert!(!TextContent::new("Hello").is_empty());
    }

    #[test]
    fn is_multiline() {
        assert!(TextContent::new("Test").is_multiline(), "wraps by default");
        assert!(
            !TextContent::new("Test")
                .overflow(TextOverflow::Clip)
                .is_multiline()
        );
        assert!(
            !TextContent::new("Test")
                .overflow(TextOverflow::Ellipsis)
                .is_multiline()
        );
        assert!(TextContent::new("Test").wrap(None).is_multiline());
        assert!(TextContent::new("Test").wrap(Some(3)).is_multiline());
    }

    #[test]
    fn text_align_default() {
        assert_eq!(TextAlign::default(), TextAlign::Start);
    }

    #[test]
    fn text_valign_default() {
        assert_eq!(TextValign::default(), TextValign::Center);
    }

    #[test]
    fn text_overflow_default() {
        assert_eq!(
            TextOverflow::default(),
            TextOverflow::Wrap { max_lines: None }
        );
    }

    // === TextShadow Tests ===

    #[test]
    fn text_shadow_new() {
        let shadow = TextShadow::new(Color::BLACK, [2.0, 3.0]);
        assert_eq!(shadow.color, Color::BLACK);
        assert_eq!(shadow.offset, [2.0, 3.0]);
        assert_eq!(shadow.blur, 0.0);
    }

    #[test]
    fn text_shadow_with_blur() {
        let shadow = TextShadow::new(Color::BLACK, [2.0, 2.0]).blur(4.0);
        assert_eq!(shadow.offset, [2.0, 2.0]);
        assert!((shadow.blur - 4.0).abs() < 0.001);
    }

    #[test]
    fn text_shadow_custom_color() {
        let color = Color::linear(0.0, 0.0, 0.0, 0.5);
        let shadow = TextShadow::new(color, [1.0, 1.0]);
        assert_eq!(shadow.color.alpha(), 0.5);
    }

    // === TextOutline Tests ===

    #[test]
    fn text_outline_new() {
        let outline = TextOutline::new(Color::BLACK, 1.5);
        assert_eq!(outline.color, Color::BLACK);
        assert!((outline.width - 1.5).abs() < 0.001);
    }

    #[test]
    fn text_outline_custom_color() {
        let outline = TextOutline::new(Color::WHITE, 2.0);
        assert_eq!(outline.color, Color::WHITE);
        assert!((outline.width - 2.0).abs() < 0.001);
    }

    // === TextContent Shadow/Outline Tests ===

    #[test]
    fn text_content_shadow() {
        let content = TextContent::new("Test").shadow(Color::BLACK, [2.0, 2.0]);

        assert!(content.shadow.is_some());
        let shadow = content.shadow.unwrap();
        assert_eq!(shadow.offset, [2.0, 2.0]);
        assert_eq!(shadow.blur, 0.0);
    }

    #[test]
    fn text_content_shadow_blur() {
        let content = TextContent::new("Test").shadow_blur(Color::BLACK, [3.0, 3.0], 4.0);

        assert!(content.shadow.is_some());
        let shadow = content.shadow.unwrap();
        assert_eq!(shadow.offset, [3.0, 3.0]);
        assert!((shadow.blur - 4.0).abs() < 0.001);
    }

    #[test]
    fn text_content_outline() {
        let content = TextContent::new("Test").outline(Color::BLACK, 1.5);

        assert!(content.outline.is_some());
        let outline = content.outline.unwrap();
        assert_eq!(outline.color, Color::BLACK);
        assert!((outline.width - 1.5).abs() < 0.001);
    }

    #[test]
    fn text_content_vibrant() {
        let config = VibrantTextConfig::with_colors([0.9, 0.95, 1.0, 1.0], [0.05, 0.1, 0.15, 1.0])
            .with_thresholds(0.4, 0.6);
        let content = TextContent::new("Test").vibrant(config);
        assert_eq!(content.vibrant, Some(config));
        assert_eq!(TextContent::new("Test").vibrant, None);
    }

    #[test]
    fn vibrant_text_default_maintains_wcag_contrast_across_all_luminances() {
        let cfg = VibrantTextConfig::default();
        assert!((cfg.lum_min - cfg.lum_max).abs() < 1e-6);

        let lp = 0.2126 * cfg.primary_color[0]
            + 0.7152 * cfg.primary_color[1]
            + 0.0722 * cfg.primary_color[2];
        let ls = 0.2126 * cfg.secondary_color[0]
            + 0.7152 * cfg.secondary_color[1]
            + 0.0722 * cfg.secondary_color[2];
        let cr = |a: f32, b: f32| (a.max(b) + 0.05) / (a.min(b) + 0.05);

        // At the crossover itself, primary and secondary have equal contrast.
        let cross = cfg.lum_min;
        assert!((cr(lp, cross) - cr(ls, cross)).abs() < 1e-4);

        // Every flat background luminance in [0, 1] picks the higher-contrast
        // ink and clears >= 4.3:1 (never collapsing into mid-gray).
        for step in 0..=200 {
            let bg = step as f32 / 200.0;
            let chosen = if bg >= cross { ls } else { lp };
            let ratio = cr(chosen, bg);
            assert!(
                ratio >= 4.3,
                "vibrant text contrast dropped to {ratio:.2}:1 at bg luminance {bg:.3}"
            );
        }
    }

    #[test]
    fn text_content_vibrant_auto_is_the_default_palette() {
        let content = TextContent::new("Test").vibrant_auto();
        assert_eq!(content.vibrant, Some(VibrantTextConfig::default()));
    }

    #[test]
    fn text_content_has_effects() {
        let plain = TextContent::new("Test");
        assert!(!plain.has_effects());

        let with_shadow = TextContent::new("Test").shadow(Color::BLACK, [2.0, 2.0]);
        assert!(with_shadow.has_effects());

        let with_outline = TextContent::new("Test").outline(Color::BLACK, 1.0);
        assert!(with_outline.has_effects());

        let with_both = TextContent::new("Test")
            .shadow(Color::BLACK, [2.0, 2.0])
            .outline(Color::WHITE, 1.0);
        assert!(with_both.has_effects());
    }

    #[test]
    fn text_content_default_no_effects() {
        let content = TextContent::default();
        assert!(content.shadow.is_none());
        assert!(content.outline.is_none());
        assert!(!content.has_effects());
    }

    #[test]
    fn text_content_full_builder_chain() {
        let content = TextContent::new("Styled Text")
            .font_size(24.0)
            .centered()
            .shadow(Color::BLACK.with_alpha(0.6), [2.0, 2.0])
            .outline(Color::BLACK, 1.0);

        assert_eq!(content.text, "Styled Text");
        assert_eq!(content.font_size, 24.0);
        assert_eq!(content.align, Some(TextAlign::Center));
        assert!(content.shadow.is_some());
        assert!(content.outline.is_some());
    }

    // === Font Weight Tests ===

    #[test]
    fn font_weight_values() {
        assert_eq!(FontWeight::Thin.to_value(), 100);
        assert_eq!(FontWeight::Normal.to_value(), 400);
        assert_eq!(FontWeight::Bold.to_value(), 700);
        assert_eq!(FontWeight::Black.to_value(), 900);
    }

    #[test]
    fn font_weight_default() {
        assert_eq!(FontWeight::default(), FontWeight::Normal);
    }

    // === Font Style Tests ===

    #[test]
    fn font_style_default() {
        assert_eq!(FontStyle::default(), FontStyle::Normal);
    }

    // === SpanStyle Tests ===

    #[test]
    fn span_style_default() {
        let style = SpanStyle::default();
        assert!(style.font_size.is_none());
        assert!(style.color.is_none());
        assert!(style.weight.is_none());
        assert!(style.style.is_none());
        assert!(!style.has_overrides());
    }

    #[test]
    fn span_style_bold() {
        let style = SpanStyle::new().bold();
        assert_eq!(style.weight, Some(FontWeight::Bold));
        assert!(style.has_overrides());
    }

    #[test]
    fn span_style_italic() {
        let style = SpanStyle::new().italic();
        assert_eq!(style.style, Some(FontStyle::Italic));
    }

    #[test]
    fn span_style_builder_chain() {
        let style = SpanStyle::new()
            .font_size(18.0)
            .color(Color::RED)
            .bold()
            .underline();

        assert_eq!(style.font_size, Some(18.0));
        assert_eq!(style.color, Some(Color::RED));
        assert_eq!(style.weight, Some(FontWeight::Bold));
        assert!(style.underline);
    }

    // === TextSpan Tests ===

    #[test]
    fn text_span_new() {
        let span = TextSpan::new("Hello");
        assert_eq!(span.text, "Hello");
        assert!(span.span_style.is_none());
    }

    #[test]
    fn text_span_bold() {
        let span = TextSpan::bold("World");
        assert_eq!(span.text, "World");
        assert!(span.span_style.is_some());
        assert_eq!(
            span.span_style.as_ref().unwrap().weight,
            Some(FontWeight::Bold)
        );
    }

    #[test]
    fn text_span_italic() {
        let span = TextSpan::italic("Text");
        assert_eq!(
            span.span_style.as_ref().unwrap().style,
            Some(FontStyle::Italic)
        );
    }

    #[test]
    fn text_span_colored() {
        let span = TextSpan::colored("Red", Color::RED);
        assert_eq!(span.span_style.as_ref().unwrap().color, Some(Color::RED));
    }

    // === RichText Tests ===

    #[test]
    fn rich_text_new() {
        let rt = RichText::new();
        assert!(rt.is_empty());
        assert!(rt.spans.is_empty());
    }

    #[test]
    fn rich_text_builder() {
        let rt = RichText::new().text("Hello, ").bold("world").text("!");

        assert_eq!(rt.spans.len(), 3);
        assert_eq!(rt.plain_text(), "Hello, world!");
    }

    #[test]
    fn rich_text_is_empty() {
        assert!(RichText::new().is_empty());
        assert!(!RichText::new().text("Hi").is_empty());
        // Empty spans should also count as empty
        assert!(RichText::new().push(TextSpan::new("")).is_empty());
    }

    #[test]
    fn rich_text_plain_text() {
        let rt = RichText::new().italic("Hello").text(" ").bold("World");

        assert_eq!(rt.plain_text(), "Hello World");
    }

    // === RichText HTML Tests ===

    #[test]
    fn rich_text_to_html_plain() {
        let rt = RichText::new().text("Hello World");
        assert_eq!(rt.to_html(), "Hello World");
    }

    #[test]
    fn rich_text_to_html_bold() {
        let rt = RichText::new().text("Hello, ").bold("world").text("!");
        assert_eq!(rt.to_html(), "Hello, <strong>world</strong>!");
    }

    #[test]
    fn rich_text_to_html_italic() {
        let rt = RichText::new().text("Hello, ").italic("world").text("!");
        assert_eq!(rt.to_html(), "Hello, <em>world</em>!");
    }

    #[test]
    fn rich_text_to_html_underline() {
        let rt =
            RichText::new().push(TextSpan::new("underlined").style(SpanStyle::new().underline()));
        assert_eq!(rt.to_html(), "<u>underlined</u>");
    }

    #[test]
    fn rich_text_to_html_strikethrough() {
        let rt =
            RichText::new().push(TextSpan::new("deleted").style(SpanStyle::new().strikethrough()));
        assert_eq!(rt.to_html(), "<s>deleted</s>");
    }

    #[test]
    fn rich_text_to_html_color() {
        let rt = RichText::new().colored("red text", Color::RED);
        // Color::RED is (1.0, 0.0, 0.0)
        assert!(rt.to_html().contains("color: rgb(255, 0, 0)"));
    }

    #[test]
    fn rich_text_to_html_bold_and_italic() {
        let rt = RichText::new()
            .push(TextSpan::new("emphasized").style(SpanStyle::new().bold().italic()));
        assert_eq!(rt.to_html(), "<strong><em>emphasized</em></strong>");
    }

    #[test]
    fn rich_text_to_html_escapes_html() {
        let rt = RichText::new().text("<script>alert('xss')</script>");
        let html = rt.to_html();
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
    }

    #[test]
    fn rich_text_to_html_font_size() {
        let rt =
            RichText::new().push(TextSpan::new("large").style(SpanStyle::new().font_size(24.0)));
        assert!(rt.to_html().contains("font-size: 24px"));
    }

    #[test]
    fn rich_text_to_html_complex() {
        let rt = RichText::new()
            .text("Normal ")
            .bold("bold ")
            .italic("italic ")
            .colored("colored", Color::linear(0.0, 0.5, 1.0, 1.0));

        let html = rt.to_html();
        assert!(html.contains("Normal "));
        assert!(html.contains("<strong>bold </strong>"));
        assert!(html.contains("<em>italic </em>"));
        assert!(html.contains("color: rgb(0, 127, 255)"));
    }

    // === TextBody Tests ===

    #[test]
    fn text_body_plain() {
        let body = TextBody::Plain("Hello".to_string());
        assert_eq!(body.plain_text(), "Hello");
        assert!(!body.is_rich());
        assert!(!body.is_empty());
    }

    #[test]
    fn text_body_rich() {
        let rt = RichText::new().text("Hello");
        let body = TextBody::Rich(rt);
        assert_eq!(body.plain_text(), "Hello");
        assert!(body.is_rich());
    }

    #[test]
    fn text_body_from_str() {
        let body: TextBody = "Hello".into();
        assert!(matches!(body, TextBody::Plain(_)));
        assert_eq!(body.plain_text(), "Hello");
    }

    #[test]
    fn text_body_from_rich() {
        let rt = RichText::new().bold("Bold");
        let body: TextBody = rt.into();
        assert!(body.is_rich());
    }

    #[test]
    fn text_body_default() {
        let body = TextBody::default();
        assert!(body.is_empty());
        assert!(!body.is_rich());
    }

    // === MiddleEllipsis Tests ===

    #[test]
    fn text_overflow_middle_ellipsis() {
        let overflow = TextOverflow::MiddleEllipsis;
        assert!(matches!(overflow, TextOverflow::MiddleEllipsis));
    }

    // === Font Family Tests ===

    #[test]
    fn font_family_default_is_none() {
        let content = TextContent::default();
        assert_eq!(content.font_family, None);
    }

    #[test]
    fn font_family_builder() {
        let content = TextContent::new("text").font_family("Inter");
        assert_eq!(content.font_family, Some("Inter".to_string()));
    }

    #[test]
    fn font_family_in_builder_chain() {
        let content = TextContent::new("Styled")
            .font_size(18.0)
            .font_family("Inter")
            .centered();

        assert_eq!(content.text, "Styled");
        assert_eq!(content.font_size, 18.0);
        assert_eq!(content.font_family, Some("Inter".to_string()));
        assert_eq!(content.align, Some(TextAlign::Center));
    }

    // === Letter Spacing Tests ===

    #[test]
    fn text_content_letter_spacing_default() {
        let tc = TextContent::new("Hello");
        assert_eq!(tc.letter_spacing, 0.0);
    }

    #[test]
    fn text_content_letter_spacing_builder() {
        let tc = TextContent::new("Test").letter_spacing(2.0);
        assert!((tc.letter_spacing - 2.0).abs() < 0.001);
    }

    #[test]
    fn text_content_negative_letter_spacing() {
        let tc = TextContent::new("TIGHT").letter_spacing(-0.5);
        assert!(tc.letter_spacing < 0.0);
        assert!((tc.letter_spacing - (-0.5)).abs() < 0.001);
    }

    #[test]
    fn span_style_letter_spacing_default() {
        let span = SpanStyle::default();
        assert_eq!(span.letter_spacing, None);
    }

    #[test]
    fn span_style_letter_spacing_override() {
        let span = SpanStyle::default().letter_spacing(1.5);
        assert_eq!(span.letter_spacing, Some(1.5));
    }

    #[test]
    fn letter_spacing_has_overrides() {
        let mut span = SpanStyle::default();
        assert!(!span.has_overrides());
        span.letter_spacing = Some(1.0);
        assert!(span.has_overrides());
    }

    // =========================================================================
    // Font Style Tests
    // =========================================================================

    #[test]
    fn text_content_default_style_is_none() {
        let tc = TextContent::default();
        assert_eq!(tc.style, None);
    }

    #[test]
    fn text_content_style_can_be_set() {
        let mut tc = TextContent::new("Hello");
        tc.style = Some(FontStyle::Italic);
        assert_eq!(tc.style, Some(FontStyle::Italic));
    }

    #[test]
    fn font_style_enum_equality() {
        assert_eq!(FontStyle::Normal, FontStyle::Normal);
        assert_eq!(FontStyle::Italic, FontStyle::Italic);
        assert_eq!(FontStyle::Oblique, FontStyle::Oblique);
        assert_ne!(FontStyle::Normal, FontStyle::Italic);
        assert_ne!(FontStyle::Italic, FontStyle::Oblique);
    }

    #[test]
    fn font_style_default_is_normal() {
        assert_eq!(FontStyle::default(), FontStyle::Normal);
    }

    #[test]
    fn span_style_italic_shorthand() {
        let span = SpanStyle::new().italic();
        assert_eq!(span.style, Some(FontStyle::Italic));
    }

    #[test]
    fn span_style_bold_italic() {
        let span = SpanStyle::new().bold().italic();
        assert_eq!(span.weight, Some(FontWeight::Bold));
        assert_eq!(span.style, Some(FontStyle::Italic));
    }

    // === FontFeatures Tests ===

    #[test]
    fn font_features_new_is_empty() {
        let features = FontFeatures::new();
        assert!(features.is_empty());
        assert_eq!(features.as_slice().len(), 0);
    }

    #[test]
    fn font_features_enable_disable() {
        let features = FontFeatures::new().enable(b"liga").disable(b"kern");
        assert_eq!(features.as_slice().len(), 2);
        assert_eq!(features.as_slice()[0].tag, *b"liga");
        assert_eq!(features.as_slice()[0].value, 1);
        assert_eq!(features.as_slice()[1].tag, *b"kern");
        assert_eq!(features.as_slice()[1].value, 0);
    }

    #[test]
    fn font_features_set_value() {
        let features = FontFeatures::new().set(b"aalt", 3);
        assert_eq!(features.as_slice()[0].tag, *b"aalt");
        assert_eq!(features.as_slice()[0].value, 3);
    }

    #[test]
    fn font_features_small_caps() {
        let features = FontFeatures::new().small_caps();
        assert_eq!(features.as_slice().len(), 1);
        assert_eq!(features.as_slice()[0].tag, *b"smcp");
        assert_eq!(features.as_slice()[0].value, 1);
    }

    #[test]
    fn font_features_all_small_caps() {
        let features = FontFeatures::new().all_small_caps();
        assert_eq!(features.as_slice().len(), 2);
        assert_eq!(features.as_slice()[0].tag, *b"smcp");
        assert_eq!(features.as_slice()[1].tag, *b"c2sc");
    }

    #[test]
    fn font_features_stylistic_set() {
        let f1 = FontFeatures::new().stylistic_set(1);
        assert_eq!(f1.as_slice()[0].tag, *b"ss01");

        let f9 = FontFeatures::new().stylistic_set(9);
        assert_eq!(f9.as_slice()[0].tag, *b"ss09");

        let f12 = FontFeatures::new().stylistic_set(12);
        assert_eq!(f12.as_slice()[0].tag, *b"ss12");

        let f20 = FontFeatures::new().stylistic_set(20);
        assert_eq!(f20.as_slice()[0].tag, *b"ss20");
    }

    #[test]
    fn font_features_stylistic_set_clamped() {
        let f0 = FontFeatures::new().stylistic_set(0);
        assert_eq!(f0.as_slice()[0].tag, *b"ss01");

        let f25 = FontFeatures::new().stylistic_set(25);
        assert_eq!(f25.as_slice()[0].tag, *b"ss20");
    }

    #[test]
    fn font_features_tabular_figures() {
        let features = FontFeatures::new().tabular_figures();
        assert_eq!(features.as_slice()[0].tag, *b"tnum");
    }

    #[test]
    fn font_features_chaining() {
        let features = FontFeatures::new()
            .small_caps()
            .disable_ligatures()
            .tabular_figures()
            .slashed_zero();
        assert_eq!(features.as_slice().len(), 4);
    }

    #[test]
    fn font_features_hash_eq() {
        let f1 = FontFeatures::new().small_caps().tabular_figures();
        let f2 = FontFeatures::new().small_caps().tabular_figures();
        assert_eq!(f1, f2);

        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut h1 = DefaultHasher::new();
        let mut h2 = DefaultHasher::new();
        f1.hash(&mut h1);
        f2.hash(&mut h2);
        assert_eq!(h1.finish(), h2.finish());
    }

    #[test]
    fn font_features_not_empty_after_add() {
        let features = FontFeatures::new().enable(b"liga");
        assert!(!features.is_empty());
    }

    #[test]
    fn span_style_font_features() {
        let features = FontFeatures::new().small_caps();
        let span = SpanStyle::new().font_features(features.clone());
        assert_eq!(span.font_features, Some(features));
        assert!(span.has_overrides());
    }

    #[test]
    fn text_content_font_features() {
        let features = FontFeatures::new().tabular_figures();
        let tc = TextContent::new("123").font_features(features.clone());
        assert_eq!(tc.font_features, Some(features));
    }

    #[test]
    fn font_features_merged_with_overrides_tag_by_tag() {
        let base = FontFeatures::new()
            .slashed_zero()
            .enable(b"cv05")
            .tabular_figures();
        let over = FontFeatures::new().disable(b"cv05").set(b"ss01", 2);
        let merged = base.merged_with(&over);
        let find = |tag: &[u8; 4]| {
            merged
                .as_slice()
                .iter()
                .find(|f| &f.tag == tag)
                .map(|f| f.value)
        };
        assert_eq!(find(b"zero"), Some(1));
        assert_eq!(find(b"cv05"), Some(0));
        assert_eq!(find(b"tnum"), Some(1));
        assert_eq!(find(b"ss01"), Some(2));
        assert_eq!(merged.as_slice().len(), 4);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn font_features_serde_roundtrip_and_validation() {
        let features = FontFeatures::new()
            .tabular_figures()
            .disable_ligatures()
            .set(b"salt", 2);
        let json = serde_json::to_string(&features).expect("serialize");
        // Deterministic sorted keys with bool for 0/1 and integer for >1.
        assert_eq!(json, r#"{"liga":false,"salt":2,"tnum":true}"#);

        let parsed: FontFeatures =
            serde_json::from_str(r#"{"tnum":1,"liga":0,"cv11":true,"salt":2}"#)
                .expect("deserialize mixed bool/int");
        assert_eq!(
            serde_json::to_string(&parsed).expect("re-serialize"),
            r#"{"cv11":true,"liga":false,"salt":2,"tnum":true}"#
        );

        assert!(
            serde_json::from_str::<FontFeatures>(r#"{"too_long":true}"#).is_err(),
            "non-4-byte tag must fail"
        );
        assert!(
            serde_json::from_str::<FontFeatures>(r#"{"tnum":-1}"#).is_err(),
            "negative feature value must fail"
        );
    }

    #[test]
    fn rich_text_to_html_font_features() {
        let features = FontFeatures::new().small_caps().tabular_figures();
        let rt = RichText::new()
            .push(TextSpan::new("Styled").style(SpanStyle::new().font_features(features)));
        let html = rt.to_html();
        assert!(html.contains("font-feature-settings:"));
        assert!(html.contains("\"smcp\" 1"));
        assert!(html.contains("\"tnum\" 1"));
    }

    use crate::api::design::{Density, TextDensity};

    /// The neutral ramp as the design guide writes it, independent of the
    /// type_ramp module: size, density step, leading ratio, weight, tracking.
    const NEUTRAL: [(TextTier, f32, f32, f32, FontWeight, f32); 10] = [
        (
            TextTier::Display,
            28.0,
            0.0,
            1.15,
            FontWeight::SemiBold,
            -0.5,
        ),
        (TextTier::Title, 22.0, 0.0, 1.2, FontWeight::SemiBold, -0.25),
        (
            TextTier::Subtitle,
            18.0,
            0.0,
            1.25,
            FontWeight::SemiBold,
            0.0,
        ),
        (
            TextTier::Heading,
            16.0,
            1.0,
            1.25,
            FontWeight::SemiBold,
            0.0,
        ),
        (
            TextTier::Subheading,
            14.0,
            1.0,
            1.4,
            FontWeight::Medium,
            0.0,
        ),
        (TextTier::Body, 14.0, 1.0, 1.4, FontWeight::Normal, 0.0),
        (TextTier::Control, 14.0, 1.0, 1.2, FontWeight::Normal, 0.0),
        (TextTier::Callout, 13.0, 1.0, 1.3, FontWeight::Normal, 0.0),
        (TextTier::Caption, 12.0, 1.0, 1.35, FontWeight::Normal, 0.0),
        (TextTier::Footnote, 11.0, 0.0, 1.3, FontWeight::Medium, 0.3),
    ];

    #[test]
    fn every_tier_resolves_at_every_text_density() {
        for (density, step) in [
            (TextDensity::Compact, -1.0),
            (TextDensity::Standard, 0.0),
            (TextDensity::Comfortable, 1.0),
        ] {
            let tokens = DesignTokens {
                density: Density {
                    text: density,
                    ..Density::default()
                },
                ..DesignTokens::default()
            };
            for (tier, size, density_step, leading, weight, tracking) in NEUTRAL {
                let mut tc = TextContent::new("x").tier(tier);
                tc.resolve(&tokens);
                let expected = size + density_step * step;
                assert_eq!(tc.font_size, expected, "{tier:?} at {density:?}");
                assert!(
                    (tc.line_height - expected * leading).abs() < 1e-4,
                    "{tier:?} at {density:?}"
                );
                assert_eq!(tc.weight, Some(weight), "{tier:?} at {density:?}");
                assert_eq!(tc.letter_spacing, tracking, "{tier:?} at {density:?}");
            }
        }
    }

    #[test]
    fn a_tier_drops_metrics_set_before_it() {
        let tc = TextContent::new("x")
            .font_size(30.0)
            .weight(FontWeight::Black)
            .tier(TextTier::Caption);
        assert_eq!(tc.overrides, TextMetricOverrides::default());
        assert_eq!(tc.font_size, 12.0);
        assert_eq!(tc.weight, Some(FontWeight::Normal));
    }

    #[test]
    fn font_size_drops_a_line_height_set_before_it() {
        let tc = TextContent::new("x").line_height(40.0).font_size(20.0);
        assert!((tc.line_height - 20.0 * 1.4).abs() < 1e-4);
        let tc = TextContent::new("x").font_size(20.0).line_height(40.0);
        assert_eq!(tc.line_height, 40.0);
    }
}
