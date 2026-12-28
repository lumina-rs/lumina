//! Spacing and text density.

/// Spacing density and minimum touch/click target sizing.
///
/// - **`scale`** multiplies every named [`Space`](super::Space) step. A
///   framework may also apply it selectively to padding and min-height; not
///   every dimension should scale uniformly, and compact menus differ from
///   dialog buttons.
/// - **`min_target_size`** is an accessibility requirement (WCAG 2.5.8 Target
///   Size (Minimum)). An interactive control should floor the view that
///   carries its click at this size in both dimensions, so an 18px checkbox
///   still draws at 18px inside a 24px target.
///
/// iOS requires 44pt touch targets, Android 48dp, macOS is comfortable at 24px,
/// and Windows has compact/normal/expanded modes.
///
/// Text has its own axis, [`text`](Self::text), because spacing and type
/// density are independent decisions: a design can pack controls tighter
/// without shrinking type, or shrink control text without changing spacing.
/// Each [`TextTier`](super::TextTier) declares how far it moves per step, so
/// compact takes body 14 → 13 while a page title stays at 22.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct Density {
    /// Multiplier applied to padding, gap, and min-height (1.0 = default).
    pub scale: f32,
    /// Minimum interactive target size in logical pixels.
    pub min_target_size: f32,
    /// How the type ramp steps.
    pub text: TextDensity,
}

impl Density {
    /// The density of [`DesignTokens::default`](super::DesignTokens).
    pub(crate) const STANDARD: Self = Self {
        scale: 1.0,
        min_target_size: 24.0,
        text: TextDensity::Standard,
    };

    /// Builds a density configuration by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this density configuration by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

impl Default for Density {
    fn default() -> Self {
        Self::STANDARD
    }
}

/// How far the type ramp steps from its authored sizes.
///
/// A tier moves by its [`density_step`](super::TextTierStyle::density_step)
/// per step, in the direction named here; pinned tiers do not move at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum TextDensity {
    /// One step smaller: dense tables, tool palettes, inspector panels.
    Compact,
    /// The sizes as the design wrote them.
    #[default]
    Standard,
    /// One step larger: reading-heavy or touch-first surfaces.
    Comfortable,
}

impl TextDensity {
    /// The signed step count: −1, 0, or +1.
    pub fn step(self) -> f32 {
        match self {
            TextDensity::Compact => -1.0,
            TextDensity::Standard => 0.0,
            TextDensity::Comfortable => 1.0,
        }
    }
}
