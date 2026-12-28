//! The spacing scale and the named steps on it.

use super::Density;

/// A spacing scale in logical pixels, one value per [`Space`] step.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct SpacingScale {
    /// Extra small spacing (2px).
    pub xs: f32,
    /// Small spacing (4px).
    pub sm: f32,
    /// Medium spacing (8px).
    pub md: f32,
    /// Large spacing (16px).
    pub lg: f32,
    /// Extra large spacing (24px).
    pub xl: f32,
    /// Extra extra large spacing (32px).
    pub xxl: f32,
}

impl SpacingScale {
    /// The doubling scale of [`DesignTokens::default`](super::DesignTokens):
    /// what a style's steps resolve to before a view tree resolves them
    /// against its own tokens.
    pub(crate) const NEUTRAL: Self = Self {
        xs: 2.0,
        sm: 4.0,
        md: 8.0,
        lg: 16.0,
        xl: 24.0,
        xxl: 32.0,
    };

    /// Builds a spacing scale by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this spacing scale by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

impl Default for SpacingScale {
    fn default() -> Self {
        Self::NEUTRAL
    }
}

/// A step on the spacing scale, named rather than measured.
///
/// Every variant but [`Space::None`] and [`Space::Px`] resolves through a
/// [`SpacingScale`], so a layout written in steps re-scales with the scale
/// instead of pinning itself to one design's pixels.
///
/// There is deliberately no `From<f32>`: a measured value is spelled
/// `Space::Px(3.0)`, so it is longer than the step it declines to use and it
/// greps as an exception rather than hiding as ordinary arithmetic.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum Space {
    /// Zero spacing: children or edges touch flush.
    None,
    /// The `xs` step: separation inside a single control.
    Xs,
    /// The `sm` step: a label and the thing it labels.
    Sm,
    /// The `md` step: siblings in a group. The default gap for a stack.
    Md,
    /// The `lg` step: a container's inset, or the gap between groups.
    Lg,
    /// The `xl` step: separation between the regions of a page.
    Xl,
    /// The `xxl` step: the widest separation on the scale.
    Xxl,
    /// An exact measure in logical pixels, for the value the scale has no
    /// step for. Use it where the number is doing something the scale cannot,
    /// such as aligning to a fixed asset.
    Px(f32),
}

impl Space {
    /// Resolves the step against a scale, multiplied by the density's
    /// [`scale`](Density::scale).
    ///
    /// A named step is design identity times the running density, so asking
    /// for a compact layout tightens the space between controls by the same
    /// factor it tightens the controls. [`Space::Px`] is exempt: it means
    /// exactly that many pixels, which is the whole point of the escape hatch.
    pub const fn resolve(self, scale: &SpacingScale, density: &Density) -> f32 {
        let step = match self {
            Space::None => return 0.0,
            Space::Px(px) => return px,
            Space::Xs => scale.xs,
            Space::Sm => scale.sm,
            Space::Md => scale.md,
            Space::Lg => scale.lg,
            Space::Xl => scale.xl,
            Space::Xxl => scale.xxl,
        };
        step * density.scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_steps_scale_with_density() {
        let scale = SpacingScale::default();
        let standard = Density::default();
        assert_eq!(Space::Md.resolve(&scale, &standard), scale.md);

        let compact = Density {
            scale: 0.5,
            ..Density::default()
        };
        assert_eq!(Space::Md.resolve(&scale, &compact), scale.md * 0.5);
    }

    #[test]
    fn px_ignores_density() {
        let compact = Density {
            scale: 0.5,
            ..Density::default()
        };
        assert_eq!(
            Space::Px(6.0).resolve(&SpacingScale::default(), &compact),
            6.0
        );
    }

    #[test]
    fn none_resolves_to_zero_at_any_density() {
        let scale = SpacingScale::default();
        let roomy = Density {
            scale: 2.0,
            ..Density::default()
        };
        assert_eq!(Space::None.resolve(&scale, &Density::STANDARD), 0.0);
        assert_eq!(Space::None.resolve(&scale, &roomy), 0.0);
    }
}
