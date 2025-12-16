//! Effect trigger types for window lifecycle events.
//!
//! This module provides the trigger system that connects window events to effects.
//! It uses a two-type design:
//!
//! - [`EffectTriggerKind`]: Discriminant-only enum for declaring which events an effect responds to
//! - [`EffectTrigger`]: Full event with associated data for dispatch

use glam::Vec2;

/// Event kind for matching - no data, just discriminant.
///
/// Effects declare which kinds they respond to via [`WindowEffect::trigger_kinds()`].
/// This allows efficient matching without pattern-matching on data fields.
///
/// [`WindowEffect::trigger_kinds()`]: super::WindowEffect::trigger_kinds
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectTriggerKind {
    /// Window drag started (user grabbed title bar or drag zone)
    DragStart,
    /// Window drag in progress (mouse moving while dragging)
    DragMove,
    /// Window drag released
    DragEnd,
    /// Window minimize requested
    Minimize,
    /// Window unminimize/restore requested
    Unminimize,
    /// Window close requested
    Close,
    /// Window opened/created
    Open,
    /// Window gained focus
    Focus,
    /// Window lost focus
    Unfocus,
    /// Window resized
    Resize,
}

/// Full event with associated data for dispatch.
///
/// When an event occurs, the compositor creates an `EffectTrigger` with the relevant
/// data and dispatches it to all registered effects whose [`trigger_kinds()`] includes
/// the matching [`EffectTriggerKind`].
///
/// [`trigger_kinds()`]: super::WindowEffect::trigger_kinds
#[derive(Debug, Clone, Copy)]
pub enum EffectTrigger {
    /// Window drag started at the given position.
    DragStart {
        /// Position where drag began (in window-local coordinates)
        position: Vec2,
    },

    /// Window drag in progress.
    DragMove {
        /// Current cursor position (in window-local coordinates)
        position: Vec2,
        /// Current drag velocity (pixels per second)
        velocity: Vec2,
    },

    /// Window drag released.
    DragEnd {
        /// Position where drag ended (in window-local coordinates)
        position: Vec2,
    },

    /// Window minimize requested.
    Minimize {
        /// Target position for minimize animation (e.g., dock icon center)
        target: Vec2,
    },

    /// Window unminimize/restore requested.
    Unminimize {
        /// Position window is restoring from (e.g., dock icon center)
        from: Vec2,
    },

    /// Window close requested.
    Close,

    /// Window opened/created.
    Open,

    /// Window gained focus.
    Focus,

    /// Window lost focus.
    Unfocus,

    /// Window resized.
    Resize {
        /// Size change delta (positive = grew, negative = shrunk)
        delta: Vec2,
    },
}

impl EffectTrigger {
    /// Get the kind discriminant for this trigger.
    ///
    /// Used to match triggers against an effect's declared [`trigger_kinds()`].
    ///
    /// [`trigger_kinds()`]: super::WindowEffect::trigger_kinds
    #[inline]
    pub fn kind(&self) -> EffectTriggerKind {
        match self {
            Self::DragStart { .. } => EffectTriggerKind::DragStart,
            Self::DragMove { .. } => EffectTriggerKind::DragMove,
            Self::DragEnd { .. } => EffectTriggerKind::DragEnd,
            Self::Minimize { .. } => EffectTriggerKind::Minimize,
            Self::Unminimize { .. } => EffectTriggerKind::Unminimize,
            Self::Close => EffectTriggerKind::Close,
            Self::Open => EffectTriggerKind::Open,
            Self::Focus => EffectTriggerKind::Focus,
            Self::Unfocus => EffectTriggerKind::Unfocus,
            Self::Resize { .. } => EffectTriggerKind::Resize,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_kind_matching() {
        let trigger = EffectTrigger::DragMove {
            position: Vec2::new(100.0, 200.0),
            velocity: Vec2::new(50.0, -10.0),
        };
        assert_eq!(trigger.kind(), EffectTriggerKind::DragMove);
    }

    #[test]
    fn all_triggers_have_kinds() {
        let triggers = [
            EffectTrigger::DragStart {
                position: Vec2::ZERO,
            },
            EffectTrigger::DragMove {
                position: Vec2::ZERO,
                velocity: Vec2::ZERO,
            },
            EffectTrigger::DragEnd {
                position: Vec2::ZERO,
            },
            EffectTrigger::Minimize {
                target: Vec2::ZERO,
            },
            EffectTrigger::Unminimize { from: Vec2::ZERO },
            EffectTrigger::Close,
            EffectTrigger::Open,
            EffectTrigger::Focus,
            EffectTrigger::Unfocus,
            EffectTrigger::Resize { delta: Vec2::ZERO },
        ];

        let expected_kinds = [
            EffectTriggerKind::DragStart,
            EffectTriggerKind::DragMove,
            EffectTriggerKind::DragEnd,
            EffectTriggerKind::Minimize,
            EffectTriggerKind::Unminimize,
            EffectTriggerKind::Close,
            EffectTriggerKind::Open,
            EffectTriggerKind::Focus,
            EffectTriggerKind::Unfocus,
            EffectTriggerKind::Resize,
        ];

        for (trigger, expected) in triggers.iter().zip(expected_kinds.iter()) {
            assert_eq!(trigger.kind(), *expected);
        }
    }

    #[test]
    fn trigger_kind_equality() {
        assert_eq!(EffectTriggerKind::DragStart, EffectTriggerKind::DragStart);
        assert_ne!(EffectTriggerKind::DragStart, EffectTriggerKind::DragEnd);
    }

    #[test]
    fn trigger_kind_hash() {
        use std::collections::HashSet;

        let mut set = HashSet::new();
        set.insert(EffectTriggerKind::DragStart);
        set.insert(EffectTriggerKind::DragMove);
        set.insert(EffectTriggerKind::DragEnd);

        assert!(set.contains(&EffectTriggerKind::DragStart));
        assert!(set.contains(&EffectTriggerKind::DragMove));
        assert!(!set.contains(&EffectTriggerKind::Close));
    }
}
