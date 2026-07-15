//! Safe-area insets: window regions obscured by platform UI.
//!
//! The canonical producer today is the web driver's visual-viewport watcher
//! (on-screen keyboard occlusion); Android and iOS drivers will publish
//! system bars and their keyboards through the same type. Runners expose it
//! so applications can keep focused content out of the obscured region.

/// Logical-pixel insets from each window edge that platform UI obscures.
///
/// All-zero means the full window is visible. Query it per frame — the
/// dominant producer (an on-screen keyboard) appears and disappears at
/// runtime.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SafeAreaInsets {
    /// Obscured logical pixels at the top edge.
    pub top: f32,
    /// Obscured logical pixels at the right edge.
    pub right: f32,
    /// Obscured logical pixels at the bottom edge (the keyboard, typically).
    pub bottom: f32,
    /// Obscured logical pixels at the left edge.
    pub left: f32,
}

impl SafeAreaInsets {
    /// No obscured region.
    pub const ZERO: Self = Self {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    };

    /// Returns true if nothing is obscured.
    pub fn is_zero(&self) -> bool {
        *self == Self::ZERO
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_zero() {
        assert_eq!(SafeAreaInsets::default(), SafeAreaInsets::ZERO);
        assert!(SafeAreaInsets::ZERO.is_zero());
        assert!(
            !SafeAreaInsets {
                bottom: 320.0,
                ..SafeAreaInsets::ZERO
            }
            .is_zero()
        );
    }
}
