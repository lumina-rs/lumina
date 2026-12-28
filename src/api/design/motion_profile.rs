//! The spring a design moves with.

use std::time::Duration;

use crate::api::Transition;

/// Animation personality — how motion feels across a design.
///
/// iOS uses responsive springs, Material uses emphasized easing,
/// and some UIs need snappier or more restrained motion.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct MotionProfile {
    /// Spring duration (shorter = snappier).
    pub spring_duration: Duration,
    /// Spring bounce (0 = none, toward 1 = more overshoot).
    pub spring_bounce: f32,
}

impl Default for MotionProfile {
    fn default() -> Self {
        Self {
            spring_duration: Duration::from_millis(300),
            spring_bounce: 0.0,
        }
    }
}

impl MotionProfile {
    /// Builds a motion profile by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this motion profile by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// The spring every interactive view animates with unless it sets its own.
    ///
    /// Installed as the renderer's default transition, so views never thread
    /// motion by hand; a view calls `.transition()` only to depart from the
    /// design language.
    pub fn transition(&self) -> Transition {
        Transition::spring(self.spring_duration, self.spring_bounce)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_transition_is_the_profile_spring() {
        assert_eq!(
            MotionProfile::default().transition(),
            Transition::spring(Duration::from_millis(300), 0.0)
        );
    }
}
