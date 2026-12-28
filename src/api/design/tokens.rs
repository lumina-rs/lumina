//! The bundle of tokens one design resolves against.

use super::{
    Density, MotionProfile, Radius, RadiusScale, Space, SpacingScale, TextMetrics, TextTier,
    TypeScale,
};

/// One design's scales, resolved together.
///
/// A framework assembles this from its theme; every named step a view asks
/// for is looked up here.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct DesignTokens {
    /// Weights and the per-tier type ramp.
    pub type_scale: TypeScale,
    /// The spacing scale [`Space`] steps resolve through.
    pub spacing: SpacingScale,
    /// The radius scale [`Radius`] steps resolve through.
    pub radii: RadiusScale,
    /// Spacing and text density.
    pub density: Density,
    /// The default spring.
    pub motion: MotionProfile,
}

impl DesignTokens {
    /// Builds a token bundle by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this token bundle by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// A spacing step in logical pixels, at this density.
    pub fn space(&self, step: Space) -> f32 {
        step.resolve(&self.spacing, &self.density)
    }

    /// A radius step in logical pixels.
    pub fn radius(&self, step: Radius) -> f32 {
        step.resolve(&self.radii)
    }

    /// A tier's metrics at this density.
    pub fn text(&self, tier: TextTier) -> TextMetrics {
        self.type_scale.resolve(tier, &self.density)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::design::TextDensity;

    #[test]
    fn resolves_every_axis_against_its_own_density() {
        let tokens = DesignTokens {
            density: Density {
                scale: 0.5,
                text: TextDensity::Compact,
                ..Density::default()
            },
            ..DesignTokens::default()
        };
        assert_eq!(tokens.space(Space::Lg), 8.0);
        assert_eq!(tokens.radius(Radius::Lg), 8.0, "radii ignore density");
        assert_eq!(tokens.text(TextTier::Body).size, 13.0);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn design_tokens_serde_roundtrip_and_sparse_defaults() {
        let mut tokens = DesignTokens::default();
        tokens.spacing.md = 10.0;
        tokens.radii.lg = 14.0;
        tokens.density.scale = 0.85;
        tokens.density.text = TextDensity::Compact;
        tokens.type_scale.body_weight = 500;
        tokens.type_scale.ramp = tokens.type_scale.ramp.with_size(TextTier::Body, 15.0);
        tokens.motion.spring_bounce = 0.2;

        let json = serde_json::to_string(&tokens).unwrap();
        let restored: DesignTokens = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, tokens);

        // Named tier map allows partial overrides while filling missing tiers from neutral.
        let partial: DesignTokens = serde_json::from_str(
            r#"{"spacing":{"md":12.0},"type_scale":{"ramp":{"body":{"size":16.0,"weight":"body","line_height":1.5,"letter_spacing":0.0,"density_step":1.0}}}}"#,
        )
        .unwrap();
        assert_eq!(partial.spacing.md, 12.0);
        assert_eq!(partial.spacing.lg, SpacingScale::default().lg);
        assert_eq!(partial.type_scale.ramp[TextTier::Body].size, 16.0);
        assert_eq!(
            partial.type_scale.ramp[TextTier::Display],
            crate::api::design::TypeRamp::neutral()[TextTier::Display]
        );
    }
}
