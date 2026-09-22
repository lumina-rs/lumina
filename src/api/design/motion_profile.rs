//! The spring a design moves with.

use crate::api::Transition;

/// Animation personality — how motion feels across a design.
///
/// iOS uses responsive springs, Material uses emphasized easing,
/// and some UIs need snappier or more restrained motion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionProfile {
    /// Spring response time in seconds (lower = snappier).
    pub spring_response: f32,
    /// Spring damping ratio (0–1, where 1.0 = critically damped).
    pub spring_damping: f32,
}

impl Default for MotionProfile {
    fn default() -> Self {
        Self {
            spring_response: 0.3,
            spring_damping: 1.0,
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
        Transition::response(self.spring_response, self.spring_damping)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_transition_is_the_profile_spring() {
        assert_eq!(
            MotionProfile::default().transition(),
            Transition::response(0.3, 1.0)
        );
    }
}
