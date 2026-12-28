//! The corner-radius scale and the named steps on it.

/// A corner-radius scale in logical pixels, one value per [`Radius`] step.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct RadiusScale {
    /// No rounding.
    pub none: f32,
    /// Small rounding (4px).
    pub sm: f32,
    /// Medium rounding (6px).
    pub md: f32,
    /// Large rounding (8px).
    pub lg: f32,
    /// Extra large rounding (12px).
    pub xl: f32,
    /// Full/pill rounding (9999px).
    pub full: f32,
}

impl RadiusScale {
    /// The radii of [`DesignTokens::default`](super::DesignTokens): what a
    /// style's steps resolve to before a view tree resolves them against its
    /// own tokens.
    pub(crate) const NEUTRAL: Self = Self {
        none: 0.0,
        sm: 4.0,
        md: 6.0,
        lg: 8.0,
        xl: 12.0,
        full: 9999.0,
    };

    /// Builds a corner-radius scale by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this corner-radius scale by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

impl Default for RadiusScale {
    fn default() -> Self {
        Self::NEUTRAL
    }
}

/// A step on the radius scale, named rather than measured.
///
/// Like [`Space`](super::Space), there is no `From<f32>`: a measured radius
/// is spelled `Radius::Px(30.0)` and greps as the exception it is.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum Radius {
    /// Square corners.
    None,
    /// The `sm` step.
    Sm,
    /// The `md` step.
    Md,
    /// The `lg` step.
    Lg,
    /// The `xl` step.
    Xl,
    /// A pill: the scale's `full` value, large enough to round any side
    /// into a semicircle.
    Full,
    /// An exact radius in logical pixels.
    Px(f32),
}

impl Radius {
    /// Resolves the step against a scale.
    ///
    /// Radii do not follow density: a compact control is smaller, but its
    /// corners keep the design's shape.
    pub const fn resolve(self, scale: &RadiusScale) -> f32 {
        match self {
            Radius::None => scale.none,
            Radius::Sm => scale.sm,
            Radius::Md => scale.md,
            Radius::Lg => scale.lg,
            Radius::Xl => scale.xl,
            Radius::Full => scale.full,
            Radius::Px(px) => px,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_read_their_scale_value() {
        let scale = RadiusScale::default();
        assert_eq!(Radius::None.resolve(&scale), 0.0);
        assert_eq!(Radius::Lg.resolve(&scale), scale.lg);
        assert_eq!(Radius::Full.resolve(&scale), scale.full);
        assert_eq!(Radius::Px(30.0).resolve(&scale), 30.0);
    }
}
