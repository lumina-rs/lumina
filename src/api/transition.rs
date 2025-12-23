//! Configuration for style transitions between interaction states.

/// Configuration for style transitions between states.
///
/// Transitions define how visual properties animate when interaction state changes
/// (hover, focus, press, etc.). Lumina uses spring physics for natural-feeling
/// animations rather than fixed-duration easing curves.
///
/// # Spring Physics
///
/// - **Stiffness** controls how quickly the spring reaches its target. Higher values
///   mean faster transitions.
/// - **Damping** controls overshoot. A value of 1.0 is "critically damped" (no overshoot),
///   values below 1.0 allow bounce, values above 1.0 are overdamped (sluggish).
///
/// # Examples
///
/// ```ignore
/// use lumina::Transition;
///
/// // Use a preset
/// let snappy = Transition::SNAPPY;
///
/// // Custom spring parameters
/// let custom = Transition::spring(250.0, 0.8); // Fast with slight bounce
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    /// Spring stiffness (higher = faster). Typical range: 100-500.
    pub stiffness: f32,
    /// Spring damping ratio. 1.0 = critically damped (no overshoot),
    /// <1.0 = underdamped (bouncy), >1.0 = overdamped (sluggish).
    pub damping: f32,
}

impl Transition {
    /// Creates a spring-based transition with custom parameters.
    ///
    /// # Arguments
    ///
    /// * `stiffness` - Spring stiffness (higher = faster). Typical range: 100-500.
    /// * `damping` - Damping ratio. 1.0 = no overshoot, <1.0 = bouncy.
    #[inline]
    pub const fn spring(stiffness: f32, damping: f32) -> Self {
        Self { stiffness, damping }
    }

    /// Quick, snappy transition with no overshoot.
    ///
    /// Good for: Button presses, hover states, quick feedback.
    /// Parameters: stiffness=300, damping=1.0
    pub const SNAPPY: Self = Self::spring(300.0, 1.0);

    /// Smooth, relaxed transition with no overshoot.
    ///
    /// Good for: Hover fades, subtle state changes.
    /// Parameters: stiffness=180, damping=1.0
    pub const SMOOTH: Self = Self::spring(180.0, 1.0);

    /// Bouncy transition with slight overshoot.
    ///
    /// Good for: Playful UI, attention-grabbing elements.
    /// Parameters: stiffness=200, damping=0.7
    pub const BOUNCY: Self = Self::spring(200.0, 0.7);

    /// Instant transition (effectively no animation).
    ///
    /// Good for: Immediate feedback, disabled states.
    /// Parameters: stiffness=10000, damping=1.0
    pub const INSTANT: Self = Self::spring(10000.0, 1.0);

    /// Gentle, slow transition.
    ///
    /// Good for: Background color changes, ambient effects.
    /// Parameters: stiffness=100, damping=1.0
    pub const GENTLE: Self = Self::spring(100.0, 1.0);
}

impl Default for Transition {
    fn default() -> Self {
        Self::SMOOTH
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_have_expected_values() {
        assert_eq!(Transition::SNAPPY.stiffness, 300.0);
        assert_eq!(Transition::SNAPPY.damping, 1.0);

        assert_eq!(Transition::SMOOTH.stiffness, 180.0);
        assert_eq!(Transition::SMOOTH.damping, 1.0);

        assert_eq!(Transition::BOUNCY.stiffness, 200.0);
        assert_eq!(Transition::BOUNCY.damping, 0.7);

        assert_eq!(Transition::INSTANT.stiffness, 10000.0);
        assert_eq!(Transition::INSTANT.damping, 1.0);
    }

    #[test]
    fn default_is_smooth() {
        assert_eq!(Transition::default(), Transition::SMOOTH);
    }

    #[test]
    fn spring_constructor_works() {
        let t = Transition::spring(250.0, 0.8);
        assert_eq!(t.stiffness, 250.0);
        assert_eq!(t.damping, 0.8);
    }
}
