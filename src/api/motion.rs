//! Motion accessibility preference.

use std::fmt;

/// Whether the user prefers reduced motion.
///
/// The canonical, platform-agnostic motion preference consumed by the engine
/// (presence/layout animation, screen transitions). Platform integrations read
/// the OS setting into this type — desktop via
/// [`MotionPreference::detect`](Self::detect) (requires the `desktop` feature),
/// web via the `prefers-reduced-motion` media query.
///
/// Defaults to [`NoPreference`](MotionPreference::NoPreference); an app that
/// never wires up detection animates normally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MotionPreference {
    /// No preference specified (default) — use normal animations and transitions.
    #[default]
    NoPreference,
    /// User prefers reduced motion — minimize or eliminate non-essential motion.
    Reduce,
}

impl MotionPreference {
    /// Returns `true` if the user prefers reduced motion.
    pub fn prefers_reduced(self) -> bool {
        matches!(self, Self::Reduce)
    }
}

impl fmt::Display for MotionPreference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPreference => write!(f, "no-preference"),
            Self::Reduce => write!(f, "reduce"),
        }
    }
}
