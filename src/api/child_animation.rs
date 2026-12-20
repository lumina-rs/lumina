//! Container-level child animation spec ([`ChildAnimation`]) and the per-view
//! presence configuration it drives.
//!
//! A container opts into automatic enter/exit/layout animation for its keyed
//! direct children with [`View::animate_children`](crate::View::animate_children).
//! The engine reconciles those children across rebuilds and springs each toward
//! identity; this module is the declarative surface that describes *how*.

use super::transition::Transition;
use super::{Edge, ViewTransition};

/// How an exiting child is treated in layout while it animates out.
///
/// Only [`Float`](ExitMode::Float) is implemented in v1; the field reserves the
/// API so adding [`Collapse`](ExitMode::Collapse) later is not a breaking change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExitMode {
    /// The exiting child leaves layout flow immediately — its slot collapses the
    /// same frame, surviving siblings reflow (FLIP) into the gap, and the exit
    /// ghost floats out from its last position. This is the toast/snackbar
    /// behaviour and the natural consequence of ghosts being out-of-tree frozen
    /// primitives.
    #[default]
    Float,
    /// Reserved (not yet implemented): animate the layout *slot* closed — shrink
    /// the item's height/width to zero before it vanishes, so siblings slide up
    /// smoothly rather than snapping. Requires Taffy size animation (a distinct
    /// capability) and is deferred; selecting it currently behaves as
    /// [`Float`](ExitMode::Float).
    Collapse,
}

/// Declares how a container auto-animates its keyed direct children's presence
/// (enter/exit) and layout (FLIP/reflow) across rebuilds.
///
/// Attach with [`View::animate_children`](crate::View::animate_children). Every
/// keyed direct child of the container is then managed: a newly-appearing key
/// animates in from [`enter`](ChildAnimation::enter), a disappearing key leaves
/// a ghost that animates out via [`exit`](ChildAnimation::exit), and a child
/// whose laid-out box moves glides to its new slot when
/// [`layout`](ChildAnimation::layout) is set.
///
/// Individual children may override the enter/exit transition or opt out of FLIP
/// with [`View::transition_in`](crate::View::transition_in),
/// [`View::transition_out`](crate::View::transition_out), and
/// [`View::animate_layout`](crate::View::animate_layout).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ChildAnimation {
    /// Away-state a child animates *from* on enter (and the fallback exit shape).
    pub enter: ViewTransition,
    /// Away-state a child animates *to* on exit. `None` reuses [`enter`](Self::enter)
    /// played backward — the same default-to-entry convention overlays use.
    pub exit: Option<ViewTransition>,
    /// Spring configuration for the enter/exit/move springs.
    pub spring: Transition,
    /// Whether surviving children FLIP to their new laid-out slots when siblings
    /// enter or leave. Default `true`.
    pub layout: bool,
    /// Layout treatment of an exiting child. Default [`ExitMode::Float`].
    pub exit_mode: ExitMode,
    /// Per-index enter delay in seconds — a child at sibling index `i` starts its
    /// enter `i * stagger` seconds late. Default `0.0` (no stagger).
    pub stagger: f32,
}

impl Default for ChildAnimation {
    fn default() -> Self {
        Self::new()
    }
}

impl ChildAnimation {
    /// A fade enter/exit with FLIP enabled and a [`SMOOTH`](Transition::SMOOTH)
    /// spring — the sensible default for animated lists and grids.
    pub fn new() -> Self {
        Self {
            enter: ViewTransition::fade(),
            exit: None,
            spring: Transition::SMOOTH,
            layout: true,
            exit_mode: ExitMode::Float,
            stagger: 0.0,
        }
    }

    /// The toast preset: children slide in and out from `edge` (offset by
    /// `distance` logical pixels) while fading, with FLIP enabled so survivors
    /// glide to fill a dismissed item's gap.
    pub fn slide(edge: Edge, distance: f32) -> Self {
        let away = ViewTransition::slide(edge, distance);
        Self {
            enter: away.clone(),
            exit: Some(away),
            ..Self::new()
        }
    }

    /// Sets the enter away-state.
    ///
    /// Passing [`ViewTransition::identity`] skips the enter spring and stagger
    /// delay so mounted children start settled immediately while still
    /// participating in FLIP layout animations.
    pub fn enter(mut self, transition: ViewTransition) -> Self {
        self.enter = transition;
        self
    }

    /// Sets the exit away-state (otherwise the enter shape reversed).
    ///
    /// Passing [`ViewTransition::identity`] snaps exits immediately without
    /// retaining a frozen exit ghost.
    pub fn exit(mut self, transition: ViewTransition) -> Self {
        self.exit = Some(transition);
        self
    }

    /// Sets the spring configuration for all presence/layout springs.
    pub fn spring(mut self, spring: Transition) -> Self {
        self.spring = spring;
        self
    }

    /// Enables or disables FLIP reflow of surviving children.
    pub fn layout(mut self, on: bool) -> Self {
        self.layout = on;
        self
    }

    /// Sets the per-index enter stagger, in seconds.
    pub fn stagger(mut self, seconds: f32) -> Self {
        self.stagger = seconds;
        self
    }

    /// Resolves the exit away-state, falling back to the enter shape (the
    /// overlay convention: an absent exit plays the entry backward).
    pub fn resolved_exit(&self) -> ViewTransition {
        self.exit.clone().unwrap_or_else(|| self.enter.clone())
    }
}

/// Which axes a size transition springs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SizeAxes {
    pub width: bool,
    pub height: bool,
}

impl SizeAxes {
    pub const BOTH: Self = Self {
        width: true,
        height: true,
    };
    pub const WIDTH: Self = Self {
        width: true,
        height: false,
    };
    pub const HEIGHT: Self = Self {
        width: false,
        height: true,
    };
}

/// Which spring drives a [`SizeTransition`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum SizeSpringKind {
    /// The ambient motion profile's spring, read from the tree's design tokens.
    Ambient,
    /// A spring of the view's own.
    Spring(Transition),
}

/// The spring and axes a view's laid-out size moves on, set by
/// [`View::animate_size`](crate::View::animate_size),
/// [`View::animate_height`](crate::View::animate_height),
/// [`View::animate_width`](crate::View::animate_width), or their explicit
/// `*_transition` counterparts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SizeTransition {
    pub kind: SizeSpringKind,
    pub axes: SizeAxes,
}

/// Per-view presence-animation configuration, stored boxed on a [`View`](crate::View)
/// only when one of the presence builders is used (most views carry `None`).
///
/// Holds the container opt-in ([`child_animation`](Self::child_animation)),
/// the per-child overrides, and the view's own size transition, since a
/// single optional box keeps non-animating views lean.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ViewPresence {
    /// Set when this view is a container that auto-animates its children.
    pub child_animation: Option<ChildAnimation>,
    /// Override of the container's enter transition for this child.
    pub transition_in: Option<ViewTransition>,
    /// Override of the container's exit transition for this child.
    pub transition_out: Option<ViewTransition>,
    /// Override of whether this child participates in FLIP.
    pub animate_layout: Option<bool>,
    /// Set when this view's laid-out size springs to each new value.
    pub size_transition: Option<SizeTransition>,
    /// Set when this view's base visual style springs across rebuilds.
    pub style_transition: Option<SizeSpringKind>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_defaults_to_smooth_fade_with_flip() {
        let a = ChildAnimation::new();
        assert_eq!(a.enter, ViewTransition::fade());
        assert!(a.exit.is_none());
        assert_eq!(a.spring, Transition::SMOOTH);
        assert!(a.layout);
        assert_eq!(a.exit_mode, ExitMode::Float);
        assert_eq!(a.stagger, 0.0);
    }

    #[test]
    fn slide_preset_slides_both_ways() {
        let a = ChildAnimation::slide(Edge::Right, 24.0);
        assert_eq!(a.enter.offset, [24.0, 0.0]);
        assert_eq!(a.enter.opacity, 0.0);
        // Exit explicitly mirrors the enter slide (not just the reversed default).
        assert_eq!(a.resolved_exit().offset, [24.0, 0.0]);
    }

    #[test]
    fn resolved_exit_falls_back_to_enter() {
        let a = ChildAnimation::new().enter(ViewTransition::scale(0.8));
        assert_eq!(a.resolved_exit(), ViewTransition::scale(0.8));
    }

    #[test]
    fn builders_compose() {
        let a = ChildAnimation::new()
            .enter(ViewTransition::scale_and_fade(0.9))
            .exit(ViewTransition::fade())
            .spring(Transition::SNAPPY)
            .layout(false)
            .stagger(0.05);
        assert_eq!(a.enter, ViewTransition::scale_and_fade(0.9));
        assert_eq!(a.exit, Some(ViewTransition::fade()));
        assert_eq!(a.spring, Transition::SNAPPY);
        assert!(!a.layout);
        assert_eq!(a.stagger, 0.05);
    }
}
