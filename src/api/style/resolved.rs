//! A design-token step paired with the pixels it resolved to.

use crate::api::design::{Density, DesignTokens, Radius, RadiusScale, Space, SpacingScale};

/// A [`Space`] or [`Radius`] step and its value in logical pixels.
///
/// The step is what the author declared; the pixels are what layout and
/// rendering read. They are only ever set together: construction resolves
/// against the neutral tokens, so a style is correct before it enters a view
/// tree (and a [`Quad`](crate::Quad), which never does), and the tree
/// re-resolves against its own tokens as the view arrives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Resolved<T> {
    step: T,
    px: f32,
}

impl<T: Copy> Resolved<T> {
    /// The declared step.
    pub(crate) const fn step(&self) -> T {
        self.step
    }

    /// The step in logical pixels.
    pub(crate) const fn px(&self) -> f32 {
        self.px
    }
}

impl Resolved<Space> {
    /// A spacing step, resolved against the neutral tokens.
    pub(crate) const fn neutral(step: Space) -> Self {
        Self {
            step,
            px: step.resolve(&SpacingScale::NEUTRAL, &Density::STANDARD),
        }
    }

    /// Re-resolves the step against `tokens`.
    pub(crate) fn resolve(&mut self, tokens: &DesignTokens) {
        self.px = tokens.space(self.step);
    }
}

impl Resolved<Radius> {
    /// A radius step, resolved against the neutral tokens.
    pub(crate) const fn neutral(step: Radius) -> Self {
        Self {
            step,
            px: step.resolve(&RadiusScale::NEUTRAL),
        }
    }

    /// An exact radius, for values computed rather than declared (an
    /// interpolated transition frame, a morph between two layouts).
    pub(crate) const fn px_value(px: f32) -> Self {
        Self {
            step: Radius::Px(px),
            px,
        }
    }

    /// Re-resolves the step against `tokens`.
    pub(crate) fn resolve(&mut self, tokens: &DesignTokens) {
        self.px = tokens.radius(self.step);
    }
}

/// Four spacing steps, resolved against the neutral tokens.
pub(crate) const fn neutral_spaces(steps: [Space; 4]) -> [Resolved<Space>; 4] {
    [
        Resolved::<Space>::neutral(steps[0]),
        Resolved::<Space>::neutral(steps[1]),
        Resolved::<Space>::neutral(steps[2]),
        Resolved::<Space>::neutral(steps[3]),
    ]
}

/// The four corners' steps, resolved against the neutral tokens.
pub(crate) const fn neutral_radii(steps: [Radius; 4]) -> [Resolved<Radius>; 4] {
    [
        Resolved::<Radius>::neutral(steps[0]),
        Resolved::<Radius>::neutral(steps[1]),
        Resolved::<Radius>::neutral(steps[2]),
        Resolved::<Radius>::neutral(steps[3]),
    ]
}

/// Four exact radii, for values computed rather than declared.
pub(crate) const fn px_radii(px: [f32; 4]) -> [Resolved<Radius>; 4] {
    [
        Resolved::px_value(px[0]),
        Resolved::px_value(px[1]),
        Resolved::px_value(px[2]),
        Resolved::px_value(px[3]),
    ]
}

/// The pixels of four resolved steps.
pub(crate) const fn px4<T: Copy>(values: &[Resolved<T>; 4]) -> [f32; 4] {
    [values[0].px, values[1].px, values[2].px, values[3].px]
}

/// The declared steps of four resolved values.
pub(crate) const fn steps4<T: Copy>(values: &[Resolved<T>; 4]) -> [T; 4] {
    [
        values[0].step,
        values[1].step,
        values[2].step,
        values[3].step,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compact() -> DesignTokens {
        DesignTokens {
            density: Density {
                scale: 0.5,
                ..Density::default()
            },
            ..DesignTokens::default()
        }
    }

    #[test]
    fn neutral_matches_the_default_tokens() {
        let tokens = DesignTokens::default();
        for step in [
            Space::Xs,
            Space::Sm,
            Space::Md,
            Space::Lg,
            Space::Xl,
            Space::Xxl,
            Space::Px(3.0),
        ] {
            assert_eq!(Resolved::<Space>::neutral(step).px(), tokens.space(step));
        }
        for step in [
            Radius::None,
            Radius::Sm,
            Radius::Md,
            Radius::Lg,
            Radius::Xl,
            Radius::Full,
            Radius::Px(30.0),
        ] {
            assert_eq!(Resolved::<Radius>::neutral(step).px(), tokens.radius(step));
        }
    }

    #[test]
    fn resolve_keeps_the_step_and_moves_the_pixels() {
        let mut gap = Resolved::<Space>::neutral(Space::Lg);
        gap.resolve(&compact());
        assert_eq!(gap.step(), Space::Lg);
        assert_eq!(gap.px(), 8.0);

        let mut exact = Resolved::<Space>::neutral(Space::Px(6.0));
        exact.resolve(&compact());
        assert_eq!(exact.px(), 6.0, "a measure ignores density");
    }

    #[test]
    fn a_computed_radius_is_its_own_step() {
        let mut r = Resolved::px_value(7.5);
        assert_eq!(r.step(), Radius::Px(7.5));
        r.resolve(&compact());
        assert_eq!(r.px(), 7.5);
    }

    #[test]
    fn array_helpers_read_each_corner() {
        let radii = neutral_radii([Radius::None, Radius::Sm, Radius::Lg, Radius::Full]);
        assert_eq!(px4(&radii), [0.0, 4.0, 8.0, 9999.0]);
        assert_eq!(
            steps4(&radii),
            [Radius::None, Radius::Sm, Radius::Lg, Radius::Full]
        );
        assert_eq!(px4(&px_radii([1.0, 2.0, 3.0, 4.0])), [1.0, 2.0, 3.0, 4.0]);
        let padding = neutral_spaces([Space::Xs, Space::Md, Space::Px(0.0), Space::Xxl]);
        assert_eq!(px4(&padding), [2.0, 8.0, 0.0, 32.0]);
    }
}
