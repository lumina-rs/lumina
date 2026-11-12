//! The spring a design moves with.

use crate::api::Transition;

/// Animation personality — how motion feels across a design.
///
/// iOS uses responsive springs, Material uses emphasized easing,
/// and some UIs need snappier or more restrained motion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionProfile {
    /// Spring duration in seconds (lower = snappier).
    pub spring_duration: f32,
    /// Spring bounce (0 = none, toward 1 = more overshoot).
    pub spring_bounce: f32,
}

impl Default for MotionProfile {
    fn default() -> Self {
        Self {
            spring_duration: 0.3,
            spring_bounce: 0.0,
        }
    }
}

impl MotionProfile {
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
            Transition::spring(0.3, 0.0)
        );
    }
}
