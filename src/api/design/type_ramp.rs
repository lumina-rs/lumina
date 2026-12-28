//! The type ramp: text tiers named for their role, resolved to metrics.

use super::Density;
use crate::api::{FontWeight, View};

/// A role in the type ramp.
///
/// Tiers are named for what the text *is*, not how big it is, so a design can
/// reshape every size while the views that use it keep asking for the same
/// thing. From largest to smallest at the neutral ramp:
///
/// | Tier | Role | Neutral size |
/// |------|------|-------------:|
/// | `Display` | Hero numbers, splash screens | 28 |
/// | `Title` | Page title, one per screen | 22 |
/// | `Subtitle` | Dialog and sheet titles, card leads | 18 |
/// | `Heading` | Section heading | 16 |
/// | `Subheading` | Emphasized body: row titles, form group labels | 14 |
/// | `Body` | Reading text | 14 |
/// | `Control` | Text inside controls: buttons, fields, tabs | 14 |
/// | `Callout` | Chrome one step under body: toolbars, table headers, chips | 13 |
/// | `Caption` | Secondary description, tooltips, status text | 12 |
/// | `Footnote` | Smallest legible label: badges, menu section headers | 11 |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum TextTier {
    /// Hero numbers, splash screens.
    Display,
    /// Page title, one per screen.
    Title,
    /// Dialog and sheet titles, card leads.
    Subtitle,
    /// Section heading.
    Heading,
    /// Emphasized body: row titles, form group labels.
    Subheading,
    /// Reading text.
    Body,
    /// Text inside controls: buttons, fields, tabs.
    Control,
    /// Chrome one step under body: toolbars, table headers, chips.
    Callout,
    /// Secondary description, tooltips, status text.
    Caption,
    /// Smallest legible label: badges, menu section headers.
    Footnote,
}

impl TextTier {
    /// Every tier, largest first.
    pub const ALL: [TextTier; 10] = [
        TextTier::Display,
        TextTier::Title,
        TextTier::Subtitle,
        TextTier::Heading,
        TextTier::Subheading,
        TextTier::Body,
        TextTier::Control,
        TextTier::Callout,
        TextTier::Caption,
        TextTier::Footnote,
    ];

    /// The tier's name in lowercase, as used in docs and demos.
    pub fn name(self) -> &'static str {
        match self {
            TextTier::Display => "display",
            TextTier::Title => "title",
            TextTier::Subtitle => "subtitle",
            TextTier::Heading => "heading",
            TextTier::Subheading => "subheading",
            TextTier::Body => "body",
            TextTier::Control => "control",
            TextTier::Callout => "callout",
            TextTier::Caption => "caption",
            TextTier::Footnote => "footnote",
        }
    }
}

/// Which of a type scale's three weights a tier uses.
///
/// Tiers name a role rather than a number so a scale that only changes
/// `heading_weight` still gets every heading tier it expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum TextWeightRole {
    /// [`TypeScale::body_weight`].
    Body,
    /// [`TypeScale::heading_weight`].
    Heading,
    /// [`TypeScale::label_weight`].
    Label,
}

/// One tier of the ramp as a design writes it, before density is applied.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct TextTierStyle {
    /// Font size in logical pixels at standard text density.
    pub size: f32,
    /// Which of the scale's weights the tier uses.
    pub weight: TextWeightRole,
    /// Line height as a multiple of the font size.
    pub line_height: f32,
    /// Letter spacing in logical pixels (negative tightens).
    pub letter_spacing: f32,
    /// Pixels the size moves per step of [`TextDensity`](super::TextDensity). `0.0` pins the
    /// tier: large text has no reason to follow control density, and the
    /// smallest tier is already at the legibility floor.
    pub density_step: f32,
}

impl TextTierStyle {
    /// A tier at `size` with the given weight role, 1.2 line height, no
    /// tracking, and a 1px density step.
    pub const fn new(size: f32, weight: TextWeightRole) -> Self {
        Self {
            size,
            weight,
            line_height: 1.2,
            letter_spacing: 0.0,
            density_step: 1.0,
        }
    }

    /// Sets the line-height multiplier.
    pub const fn line_height(mut self, multiplier: f32) -> Self {
        self.line_height = multiplier;
        self
    }

    /// Sets the letter spacing in logical pixels.
    pub const fn letter_spacing(mut self, px: f32) -> Self {
        self.letter_spacing = px;
        self
    }

    /// Sets the pixels moved per density step; `0.0` pins the tier.
    pub const fn density_step(mut self, px: f32) -> Self {
        self.density_step = px;
        self
    }

    /// Pins the tier so density leaves it alone.
    pub const fn fixed(self) -> Self {
        self.density_step(0.0)
    }

    /// Returns a modified copy of this tier style by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Returns this tier with its pixel metrics (`size`, `letter_spacing`, and
    /// `density_step`) multiplied by `factor`.
    ///
    /// `line_height` is a ratio of `size` and stays unchanged so resolved
    /// leading (`size * line_height`) scales proportionally. Non-finite or
    /// non-positive factors fall back to `1.0`, and finite positive factors
    /// are clamped to `[MIN_TEXT_SCALE, MAX_TEXT_SCALE]`. When `factor == 1.0`,
    /// the tier is returned untouched.
    #[must_use]
    pub const fn scaled(mut self, factor: f32) -> Self {
        let factor = crate::api::sanitize_text_scale(factor);
        if factor == 1.0 {
            return self;
        }
        self.size *= factor;
        self.letter_spacing *= factor;
        self.density_step *= factor;
        self
    }
}

/// A tier resolved against a type scale's weights and a density: the values
/// a text [`View`] is given.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct TextMetrics {
    /// Font size in logical pixels.
    pub size: f32,
    /// Font weight.
    pub weight: FontWeight,
    /// Line height in logical pixels.
    pub line_height: f32,
    /// Letter spacing in logical pixels.
    pub letter_spacing: f32,
}

impl TextMetrics {
    /// Applies size, line height, weight, and letter spacing to a text view,
    /// as explicit metrics its tier does not replace.
    pub fn apply(&self, view: View) -> View {
        view.font_size(self.size)
            .line_height(self.line_height)
            .text_weight(self.weight)
            .letter_spacing(self.letter_spacing)
    }

    /// The same style at another size, leading scaled to match.
    ///
    /// This is what a `.font_size()` override on a tiered view resolves
    /// through, so asking for a 12px button label keeps the control tier's
    /// rhythm rather than a bare size.
    pub fn with_size(self, size: f32) -> Self {
        let ratio = if self.size > 0.0 {
            self.line_height / self.size
        } else {
            1.2
        };
        Self {
            size,
            line_height: size * ratio,
            ..self
        }
    }

    /// Returns a modified copy of these text metrics by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

/// The ten tiers of a ramp, indexed by [`TextTier`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(from = "TypeRampSerde", into = "TypeRampSerde")
)]
pub struct TypeRamp([TextTierStyle; 10]);

#[cfg(feature = "serde")]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct TypeRampSerde {
    display: TextTierStyle,
    title: TextTierStyle,
    subtitle: TextTierStyle,
    heading: TextTierStyle,
    subheading: TextTierStyle,
    body: TextTierStyle,
    control: TextTierStyle,
    callout: TextTierStyle,
    caption: TextTierStyle,
    footnote: TextTierStyle,
}

#[cfg(feature = "serde")]
impl Default for TypeRampSerde {
    fn default() -> Self {
        Self::from(TypeRamp::neutral())
    }
}

#[cfg(feature = "serde")]
impl From<TypeRamp> for TypeRampSerde {
    fn from(ramp: TypeRamp) -> Self {
        Self {
            display: ramp[TextTier::Display],
            title: ramp[TextTier::Title],
            subtitle: ramp[TextTier::Subtitle],
            heading: ramp[TextTier::Heading],
            subheading: ramp[TextTier::Subheading],
            body: ramp[TextTier::Body],
            control: ramp[TextTier::Control],
            callout: ramp[TextTier::Callout],
            caption: ramp[TextTier::Caption],
            footnote: ramp[TextTier::Footnote],
        }
    }
}

#[cfg(feature = "serde")]
impl From<TypeRampSerde> for TypeRamp {
    fn from(s: TypeRampSerde) -> Self {
        Self([
            s.display,
            s.title,
            s.subtitle,
            s.heading,
            s.subheading,
            s.body,
            s.control,
            s.callout,
            s.caption,
            s.footnote,
        ])
    }
}

impl TypeRamp {
    /// The neutral ramp: a design with no platform metrics of its own
    /// starts here.
    ///
    /// Leading loosens as text gets smaller and denser (display 1.15 →
    /// body 1.4) except inside controls, which stay at 1.2 so a label never
    /// pads its button. Large tiers are tracked slightly tight, footnote
    /// slightly loose, following what the eye reads as even spacing at each
    /// size.
    pub const fn neutral() -> Self {
        use TextWeightRole::{Body, Heading, Label};
        Self([
            TextTierStyle::new(28.0, Heading)
                .line_height(1.15)
                .letter_spacing(-0.5)
                .fixed(),
            TextTierStyle::new(22.0, Heading)
                .line_height(1.2)
                .letter_spacing(-0.25)
                .fixed(),
            TextTierStyle::new(18.0, Heading).line_height(1.25).fixed(),
            TextTierStyle::new(16.0, Heading).line_height(1.25),
            TextTierStyle::new(14.0, Label).line_height(1.4),
            TextTierStyle::new(14.0, Body).line_height(1.4),
            TextTierStyle::new(14.0, Body).line_height(1.2),
            TextTierStyle::new(13.0, Body).line_height(1.3),
            TextTierStyle::new(12.0, Body).line_height(1.35),
            TextTierStyle::new(11.0, Label)
                .line_height(1.3)
                .letter_spacing(0.3)
                .fixed(),
        ])
    }

    /// Returns the ramp with one tier replaced.
    pub const fn with(mut self, tier: TextTier, style: TextTierStyle) -> Self {
        self.0[tier as usize] = style;
        self
    }

    /// Returns the ramp with one tier's size replaced, keeping its weight
    /// role, leading, tracking, and density step.
    pub const fn with_size(mut self, tier: TextTier, size: f32) -> Self {
        self.0[tier as usize].size = size;
        self
    }

    /// Returns the ramp with every size multiplied by `factor`: the same
    /// proportions read from further away, as on a kiosk or a television.
    /// Tracking and the density step scale with the size they are measured
    /// against; leading is a ratio and needs nothing.
    ///
    /// Non-finite or non-positive factors fall back to `1.0`, and finite
    /// positive factors are clamped to
    /// `[MIN_TEXT_SCALE, MAX_TEXT_SCALE](crate::MAX_TEXT_SCALE)`. When
    /// `factor == 1.0`, the ramp is returned untouched.
    #[must_use]
    pub const fn scaled(mut self, factor: f32) -> Self {
        let factor = crate::api::sanitize_text_scale(factor);
        if factor == 1.0 {
            return self;
        }
        let mut i = 0;
        while i < self.0.len() {
            self.0[i] = self.0[i].scaled(factor);
            i += 1;
        }
        self
    }
}

impl Default for TypeRamp {
    fn default() -> Self {
        Self::neutral()
    }
}

impl std::ops::Index<TextTier> for TypeRamp {
    type Output = TextTierStyle;

    fn index(&self, tier: TextTier) -> &TextTierStyle {
        &self.0[tier as usize]
    }
}

impl std::ops::IndexMut<TextTier> for TypeRamp {
    fn index_mut(&mut self, tier: TextTier) -> &mut TextTierStyle {
        &mut self.0[tier as usize]
    }
}

/// Font weights and the size ramp that vary by platform.
///
/// macOS favors medium/semibold weights, Windows uses regular/bold,
/// and mobile platforms support dynamic type scaling. The ramp carries a
/// [`TextTierStyle`] per [`TextTier`]; text asks for a tier and receives
/// [`TextMetrics`] resolved against a [`Density`] via [`TypeScale::resolve`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct TypeScale {
    /// Font weight for body text (400 = regular, 500 = medium).
    pub body_weight: u16,
    /// Font weight for headings (600 = semibold, 700 = bold).
    pub heading_weight: u16,
    /// Font weight for labels and captions.
    pub label_weight: u16,
    /// Size, leading, tracking, and density response per tier.
    pub ramp: TypeRamp,
}

impl Default for TypeScale {
    fn default() -> Self {
        Self {
            body_weight: 400,
            heading_weight: 600,
            label_weight: 500,
            ramp: TypeRamp::neutral(),
        }
    }
}

impl TypeScale {
    /// Builds a type scale by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this type scale by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// The numeric weight a role maps to in this scale.
    pub fn weight(&self, role: TextWeightRole) -> u16 {
        match role {
            TextWeightRole::Body => self.body_weight,
            TextWeightRole::Heading => self.heading_weight,
            TextWeightRole::Label => self.label_weight,
        }
    }

    /// Returns this scale with its [`ramp`](Self::ramp) multiplied by `factor`,
    /// keeping its font weights unchanged.
    ///
    /// Non-finite or non-positive factors fall back to `1.0`, and finite
    /// positive factors are clamped to
    /// `[MIN_TEXT_SCALE, MAX_TEXT_SCALE](crate::MAX_TEXT_SCALE)`. When
    /// `factor == 1.0`, the scale is returned untouched.
    #[must_use]
    pub const fn scaled(mut self, factor: f32) -> Self {
        self.ramp = self.ramp.scaled(factor);
        self
    }

    /// Resolves a tier against `density`: size stepped by the tier's
    /// `density_step`, line height in pixels, weight as a [`FontWeight`].
    pub fn resolve(&self, tier: TextTier, density: &Density) -> TextMetrics {
        let t = self.ramp[tier];
        let size = t.size + t.density_step * density.text.step();
        TextMetrics {
            size,
            weight: font_weight_from_u16(self.weight(t.weight)),
            line_height: size * t.line_height,
            letter_spacing: t.letter_spacing,
        }
    }
}

/// Converts a numeric font weight (100–900) to the nearest [`FontWeight`].
pub fn font_weight_from_u16(w: u16) -> FontWeight {
    match w {
        0..=150 => FontWeight::Thin,
        151..=250 => FontWeight::ExtraLight,
        251..=350 => FontWeight::Light,
        351..=450 => FontWeight::Normal,
        451..=550 => FontWeight::Medium,
        551..=650 => FontWeight::SemiBold,
        651..=750 => FontWeight::Bold,
        751..=850 => FontWeight::ExtraBold,
        _ => FontWeight::Black,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::design::TextDensity;

    fn density_with(text: TextDensity) -> Density {
        Density {
            text,
            ..Density::default()
        }
    }

    #[test]
    fn neutral_ramp_descends_largest_first() {
        let ramp = TypeRamp::neutral();
        for pair in TextTier::ALL.windows(2) {
            assert!(
                ramp[pair[0]].size >= ramp[pair[1]].size,
                "{:?} ({}) should not be smaller than {:?} ({})",
                pair[0],
                ramp[pair[0]].size,
                pair[1],
                ramp[pair[1]].size
            );
        }
        assert_eq!(ramp[TextTier::Body].size, 14.0);
        assert_eq!(ramp[TextTier::Footnote].size, 11.0);
    }

    #[test]
    fn scaled_keeps_every_proportion() {
        let ramp = TypeRamp::neutral();
        let far = ramp.scaled(2.0);
        for tier in TextTier::ALL {
            assert_eq!(far[tier].size, ramp[tier].size * 2.0, "{tier:?} size");
            assert_eq!(
                far[tier].line_height, ramp[tier].line_height,
                "{tier:?} leading"
            );
            assert_eq!(
                far[tier].letter_spacing,
                ramp[tier].letter_spacing * 2.0,
                "{tier:?} tracking"
            );
            assert_eq!(
                far[tier].density_step,
                ramp[tier].density_step * 2.0,
                "{tier:?} density step"
            );
            assert_eq!(far[tier].weight, ramp[tier].weight, "{tier:?} weight");
        }
    }

    #[test]
    fn resolve_uses_the_scale_weight_for_each_role() {
        let scale = TypeScale {
            body_weight: 300,
            heading_weight: 800,
            label_weight: 500,
            ramp: TypeRamp::neutral(),
        };
        let d = Density::default();
        assert_eq!(scale.resolve(TextTier::Body, &d).weight, FontWeight::Light);
        assert_eq!(
            scale.resolve(TextTier::Title, &d).weight,
            FontWeight::ExtraBold
        );
        assert_eq!(
            scale.resolve(TextTier::Subheading, &d).weight,
            FontWeight::Medium
        );
    }

    #[test]
    fn resolve_turns_the_leading_ratio_into_pixels() {
        let scale = TypeScale::default();
        let d = Density::default();
        for tier in TextTier::ALL {
            let t = scale.ramp[tier];
            let r = scale.resolve(tier, &d);
            assert_eq!(r.size, t.size);
            assert!(
                (r.line_height - t.size * t.line_height).abs() < 1e-4,
                "{tier:?}"
            );
            assert_eq!(r.letter_spacing, t.letter_spacing);
        }
    }

    #[test]
    fn compact_steps_only_the_stepped_tiers() {
        let scale = TypeScale::default();
        let compact = density_with(TextDensity::Compact);
        let standard = Density::default();
        for tier in TextTier::ALL {
            let step = scale.ramp[tier].density_step;
            let expected = scale.ramp[tier].size - step;
            assert_eq!(scale.resolve(tier, &compact).size, expected, "{tier:?}");
            assert_eq!(
                scale.resolve(tier, &standard).size,
                scale.ramp[tier].size,
                "{tier:?}"
            );
        }
        assert_eq!(scale.resolve(TextTier::Body, &compact).size, 13.0);
        assert_eq!(scale.resolve(TextTier::Control, &compact).size, 13.0);
        assert_eq!(scale.resolve(TextTier::Title, &compact).size, 22.0);
        assert_eq!(scale.resolve(TextTier::Display, &compact).size, 28.0);
        assert_eq!(scale.resolve(TextTier::Footnote, &compact).size, 11.0);
    }

    #[test]
    fn comfortable_mirrors_compact() {
        let scale = TypeScale::default();
        let up = density_with(TextDensity::Comfortable);
        let down = density_with(TextDensity::Compact);
        for tier in TextTier::ALL {
            let base = scale.ramp[tier].size;
            let above = scale.resolve(tier, &up).size - base;
            let below = base - scale.resolve(tier, &down).size;
            assert_eq!(above, below, "{tier:?}");
        }
    }

    #[test]
    fn stepped_leading_follows_the_stepped_size() {
        let scale = TypeScale::default();
        let compact = density_with(TextDensity::Compact);
        let r = scale.resolve(TextTier::Body, &compact);
        let ratio = scale.ramp[TextTier::Body].line_height;
        assert!((r.line_height - 13.0 * ratio).abs() < 1e-4);
    }

    #[test]
    fn with_size_replaces_one_tier_and_keeps_the_rest() {
        let ramp = TypeRamp::neutral().with_size(TextTier::Control, 12.0);
        let neutral = TypeRamp::neutral();
        for tier in TextTier::ALL {
            if tier == TextTier::Control {
                assert_eq!(ramp[tier].size, 12.0);
                assert_eq!(ramp[tier].line_height, neutral[tier].line_height);
                assert_eq!(ramp[tier].weight, neutral[tier].weight);
            } else {
                assert_eq!(ramp[tier], neutral[tier], "{tier:?}");
            }
        }
    }

    #[test]
    fn with_replaces_the_whole_tier() {
        let style = TextTierStyle::new(30.0, TextWeightRole::Label)
            .line_height(1.1)
            .letter_spacing(-1.0)
            .fixed();
        let ramp = TypeRamp::neutral().with(TextTier::Display, style);
        assert_eq!(ramp[TextTier::Display], style);
        assert_eq!(ramp[TextTier::Title], TypeRamp::neutral()[TextTier::Title]);
    }

    #[test]
    fn text_tier_style_and_type_scale_scaled_preserve_identity_and_sanitize() {
        let tier = TextTierStyle::new(14.0, TextWeightRole::Body)
            .line_height(1.4)
            .letter_spacing(-0.25)
            .density_step(1.0);
        assert_eq!(tier.scaled(1.0), tier);

        let grown = tier.scaled(1.5);
        assert_eq!(grown.size, 21.0);
        assert_eq!(grown.line_height, 1.4);
        assert_eq!(grown.letter_spacing, -0.375);
        assert_eq!(grown.density_step, 1.5);
        assert_eq!(grown.weight, tier.weight);

        let scale = TypeScale {
            body_weight: 400,
            heading_weight: 700,
            label_weight: 500,
            ramp: TypeRamp::neutral(),
        };
        assert_eq!(scale.scaled(1.0), scale);
        let scaled = scale.scaled(1.5);
        assert_eq!(scaled.body_weight, 400);
        assert_eq!(scaled.heading_weight, 700);
        assert_eq!(scaled.label_weight, 500);

        let d = Density::default();
        for t in TextTier::ALL {
            let base = scale.resolve(t, &d);
            let larger = scaled.resolve(t, &d);
            assert!((larger.size - base.size * 1.5).abs() < 1e-4, "{t:?} size");
            assert!(
                (larger.line_height - base.line_height * 1.5).abs() < 1e-4,
                "{t:?} leading"
            );
            assert!(
                (larger.letter_spacing - base.letter_spacing * 1.5).abs() < 1e-4,
                "{t:?} tracking"
            );
            assert_eq!(larger.weight, base.weight, "{t:?} weight");
        }

        // Invalid factors fall back to identity; extreme factors clamp.
        for invalid in [0.0, -2.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(tier.scaled(invalid), tier, "tier {invalid}");
            assert_eq!(scale.scaled(invalid), scale, "scale {invalid}");
        }
        assert_eq!(
            scale.scaled(0.05),
            scale.scaled(crate::api::MIN_TEXT_SCALE),
            "clamps at MIN_TEXT_SCALE"
        );
        assert_eq!(
            scale.scaled(100.0),
            scale.scaled(crate::api::MAX_TEXT_SCALE),
            "clamps at MAX_TEXT_SCALE"
        );
    }

    #[test]
    fn font_weight_from_u16_rounds_to_the_nearest_face() {
        assert_eq!(font_weight_from_u16(100), FontWeight::Thin);
        assert_eq!(font_weight_from_u16(350), FontWeight::Light);
        assert_eq!(font_weight_from_u16(400), FontWeight::Normal);
        assert_eq!(font_weight_from_u16(450), FontWeight::Normal);
        assert_eq!(font_weight_from_u16(500), FontWeight::Medium);
        assert_eq!(font_weight_from_u16(600), FontWeight::SemiBold);
        assert_eq!(font_weight_from_u16(700), FontWeight::Bold);
        assert_eq!(font_weight_from_u16(800), FontWeight::ExtraBold);
        assert_eq!(font_weight_from_u16(900), FontWeight::Black);
    }
}
