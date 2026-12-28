//! Supporting types for [`View`](super::View): animations, interactive styles, and event handlers.

use crate::api::events::{
    Event, EventResult, FilterResult, KeyEvent, MagnifyEvent, PointerEvent, ScrollEvent,
};
use crate::api::ime::ImeEvent;
use crate::api::style::StyleOverride;
use crate::api::transition::{StateTransitions, Transition};

/// How a shared element's subtree content behaves during a hero morph.
///
/// The element's *own quad* (background, corner radii, border, shadow) always
/// morphs geometrically. This chooses what happens to what is *inside* it —
/// text and children — as the box travels between its two laid-out geometries.
///
/// Declared per endpoint with [`View::transition_content`](crate::View::transition_content); the two endpoints
/// of one morph may differ (see the variants). Default: [`CrossFade`](Self::CrossFade).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransitionContent {
    /// Freeze the endpoint's content and rect-map it onto the interpolated box
    /// (anisotropic scale), cross-fading against the other endpoint. Honest
    /// for images and any content whose in-between has no layout meaning; the
    /// cross-fade masks the stretch because a fragment is only strongly
    /// visible near its own endpoint. This is the default and the cheapest
    /// path — no per-frame layout.
    #[default]
    CrossFade,
    /// Re-lay the endpoint's subtree out at the interpolated box every frame,
    /// so text reflows and children track the box (the Flutter hero model).
    /// The reflowed fragment is placed at unit scale — no anisotropic
    /// stretch — and still cross-fades against the other endpoint, so a
    /// residual font-size or colour delta between the two endpoints resolves
    /// smoothly. Opt in only where cross-fade visibly fails: a paragraph that
    /// is three lines in the card and one in the header should reflow, not
    /// double-expose two frozen copies.
    ///
    /// Each endpoint reflows inside the same box but keeps its own padding, so
    /// endpoints whose insets differ can break a line at different words, and
    /// the cross-fade then shows both wrappings at once. Give the two
    /// endpoints the same insets where their text should reflow as one.
    ///
    /// Cost is real — layout plus text shaping for the hero subtree, per opted
    /// endpoint, per frame — so it is never the default. Font size does not
    /// interpolate (that would thrash the raster glyph atlas); reflow buys
    /// line-breaking and child layout tracking the box.
    ///
    /// Reflow runs at the text-layout tail. On the text-free layout path there
    /// is no measurer and no text to reflow, so an opted endpoint degrades to
    /// [`CrossFade`](Self::CrossFade) for that layout.
    Relayout,
}

/// A continuous animation evaluated each frame during quad generation.
///
/// Unlike spring-based [`Transition`]s that animate between discrete interaction
/// states, continuous animations run indefinitely based on wall-clock time.
/// They modify style properties during quad emission, requiring no view rebuilds.
///
/// # Example
///
/// ```ignore
/// // Spinning loading indicator
/// View::new()
///     .style(Style::new().size(24.0, 24.0).shape(Shape::arc(0.0, TAU * 0.75, 0.7, 1.0)))
///     .animate(ContinuousAnimation::Rotate(1.0))
///
/// // Pulsing notification dot
/// View::new()
///     .style(Style::new().size(8.0, 8.0).corner_radius(Radius::Full).background(Color::GREEN))
///     .animate(ContinuousAnimation::Pulse { frequency: 1.5, min: 0.3, max: 1.0 })
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ContinuousAnimation {
    /// Continuous rotation at the given speed in revolutions per second.
    /// Positive values rotate clockwise.
    Rotate(f32),

    /// Opacity oscillation between `min` and `max` at the given frequency (Hz).
    Pulse {
        /// Oscillation frequency in Hz.
        frequency: f32,
        /// Minimum opacity (0.0–1.0).
        min: f32,
        /// Maximum opacity (0.0–1.0).
        max: f32,
    },

    /// Scale oscillation between `min` and `max` at the given frequency (Hz).
    /// Modifies scale uniformly on X and Y axes.
    Breathe {
        /// Oscillation frequency in Hz.
        frequency: f32,
        /// Minimum scale factor.
        min: f32,
        /// Maximum scale factor.
        max: f32,
    },

    /// Oscillating shake for "needs attention" and edit-mode "jiggle" states.
    ///
    /// Translation and rotation oscillate a quarter-cycle apart, so a shake
    /// with both components traces a subtle wobble rather than a flat 1-D
    /// slide. Give sibling elements distinct `phase` offsets (e.g. by index)
    /// to break the mechanical lockstep of a whole row or grid shaking in
    /// unison — the desync is what makes a jiggling grid read as alive.
    ///
    /// This loops until removed. For a one-shot error shake that decays to
    /// rest (e.g. a rejected password field), drive a kicked spring instead —
    /// a continuous animation never settles.
    ///
    /// ```
    /// use lumina::ContinuousAnimation;
    ///
    /// // Horizontal "wrong password" attention shake.
    /// let attention = ContinuousAnimation::Shake {
    ///     frequency: 3.0,
    ///     amplitude: 6.0,
    ///     angle: 0.0,
    ///     phase: 0.0,
    /// };
    ///
    /// // Edit-mode jiggle, desynced for the nth icon in a row.
    /// let n = 2;
    /// let jiggle = ContinuousAnimation::Shake {
    ///     frequency: 5.0,
    ///     amplitude: 1.0,
    ///     angle: 3.0,
    ///     phase: n as f32 * 0.27,
    /// };
    /// ```
    Shake {
        /// Oscillations per second. ~2–3 Hz reads as an urgent attention
        /// shake; ~4–6 Hz as a lively edit-mode jiggle.
        frequency: f32,
        /// Peak horizontal translation in logical pixels. Set `0.0` for a
        /// pure rotational jiggle.
        amplitude: f32,
        /// Peak rotation in degrees. ~2–4° gives the organic edit-mode
        /// jiggle; `0.0` for a pure side-to-side shake.
        angle: f32,
        /// Phase offset in turns (`1.0` = one full cycle) so siblings can
        /// desync. Use `0.0` when a single element shakes alone.
        phase: f32,
    },
}

/// Interaction states for views.
///
/// These states are used to determine which style overrides to apply
/// during rendering. Multiple states can be active simultaneously
/// (e.g., a view can be both focused and hovered).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum InteractionState {
    /// Mouse cursor is over the view.
    Hover,
    /// View has keyboard focus.
    Focused,
    /// View is selected (e.g., in a list).
    Selected,
    /// View is being pressed (pointer down).
    Pressed,
    /// View is disabled and non-interactive.
    Disabled,
}

impl InteractionState {
    /// Every state, in declaration order.
    pub const ALL: [Self; 5] = [
        Self::Hover,
        Self::Focused,
        Self::Selected,
        Self::Pressed,
        Self::Disabled,
    ];

    /// Dense `0..5` slot index matching [`Self::ALL`].
    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// A set of [`InteractionState`]s.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct InteractionStateSet(u8);

impl InteractionStateSet {
    /// The set with `state` added.
    #[inline]
    #[must_use]
    pub const fn with(self, state: InteractionState) -> Self {
        Self(self.0 | Self::bit(state))
    }

    /// Whether `state` is in the set.
    #[inline]
    #[must_use]
    pub const fn contains(self, state: InteractionState) -> bool {
        self.0 & Self::bit(state) != 0
    }

    /// Whether the set holds no state.
    #[inline]
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    const fn bit(state: InteractionState) -> u8 {
        1 << state as u8
    }
}

impl std::fmt::Debug for InteractionStateSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set()
            .entries(
                InteractionState::ALL
                    .into_iter()
                    .filter(|&state| self.contains(state)),
            )
            .finish()
    }
}

/// State-based style overrides for interactive views.
///
/// This struct holds style overrides for different interaction states
/// (hover, focus, selected, pressed, disabled) and the transitions
/// that should be used when animating between states.
///
/// # Example
///
/// ```ignore
/// use lumina::{View, StyleOverride, Transition, Color};
///
/// View::new()
///     .hover_style(StyleOverride::new()
///         .background(Color::hex(0x60A5FA)))
///     .pressed_style(StyleOverride::new()
///         .background(Color::hex(0x2563EB)))
///     .transition(Transition::SNAPPY)
/// ```
#[derive(Debug, Clone, Default)]
pub struct InteractiveStyles {
    /// Per-state style overrides, indexed by [`InteractionState::index`].
    styles: [Option<StyleOverride>; 5],

    /// Transition for every state without its own override.
    ///
    /// `None` defers to the ambient default the renderer resolves at layout
    /// (the design language's motion profile), so a view only carries a
    /// transition when it deliberately departs from it.
    pub transition: Option<Transition>,

    /// Per-state transition overrides (`None` = use default), indexed by
    /// [`InteractionState::index`].
    transitions: [Option<Transition>; 5],

    /// Style override interpolated by the generic animated value (0.0–1.0).
    ///
    /// Used for continuous-range widgets like progress bars where the visual
    /// state is a proportion, not a binary on/off.
    pub value: Option<StyleOverride>,
    /// Override transition for the value spring (None = use default).
    pub value_transition: Option<Transition>,

    /// The states this view takes from its interaction group instead of from
    /// itself. Added to by [`View::follow_group`](crate::View::follow_group).
    pub group_states: InteractionStateSet,
}

impl InteractiveStyles {
    /// Resolves every state override's design-token steps against `tokens`.
    pub(super) fn resolve_design_tokens(&mut self, tokens: &crate::api::design::DesignTokens) {
        for state in self
            .styles
            .iter_mut()
            .chain(std::iter::once(&mut self.value))
            .flatten()
        {
            state.resolve_design_tokens(tokens);
        }
    }

    /// Resolves every spring's transition: the per-state override, else the
    /// view's own default, else `ambient`.
    #[inline]
    pub fn state_transitions(&self, ambient: Transition) -> StateTransitions {
        let base = self.transition.unwrap_or(ambient);
        let for_state = |s: InteractionState| self.transitions[s.index()].unwrap_or(base);
        StateTransitions {
            hover: for_state(InteractionState::Hover),
            focused: for_state(InteractionState::Focused),
            selected: for_state(InteractionState::Selected),
            pressed: for_state(InteractionState::Pressed),
            disabled: for_state(InteractionState::Disabled),
            value: self.value_transition.unwrap_or(base),
        }
    }

    /// The transition a single state resolves to; see
    /// [`state_transitions`](Self::state_transitions).
    #[inline]
    pub fn transition_for_state(&self, state: InteractionState, ambient: Transition) -> Transition {
        let base = self.transition.unwrap_or(ambient);
        self.transitions[state.index()].unwrap_or(base)
    }

    /// Returns the explicit transition override for `state`, if any.
    #[inline]
    pub fn transition_override(&self, state: InteractionState) -> Option<Transition> {
        self.transitions[state.index()]
    }

    /// Sets or clears the explicit transition override for `state`.
    #[inline]
    pub fn set_transition_override(
        &mut self,
        state: InteractionState,
        transition: Option<Transition>,
    ) {
        self.transitions[state.index()] = transition;
    }

    /// Returns the style override for a specific state, if any.
    #[inline]
    pub fn style_for_state(&self, state: InteractionState) -> Option<&StyleOverride> {
        self.styles[state.index()].as_ref()
    }

    /// Sets the style override for `state`.
    #[inline]
    pub fn set_style(&mut self, state: InteractionState, style: StyleOverride) {
        self.styles[state.index()] = Some(style);
    }

    /// Returns the hover style override, if any.
    #[inline]
    pub fn hover(&self) -> Option<&StyleOverride> {
        self.style_for_state(InteractionState::Hover)
    }

    /// Returns the focused style override, if any.
    #[inline]
    pub fn focused(&self) -> Option<&StyleOverride> {
        self.style_for_state(InteractionState::Focused)
    }

    /// Returns the selected style override, if any.
    #[inline]
    pub fn selected(&self) -> Option<&StyleOverride> {
        self.style_for_state(InteractionState::Selected)
    }

    /// Returns the pressed style override, if any.
    #[inline]
    pub fn pressed(&self) -> Option<&StyleOverride> {
        self.style_for_state(InteractionState::Pressed)
    }

    /// Returns the disabled style override, if any.
    #[inline]
    pub fn disabled(&self) -> Option<&StyleOverride> {
        self.style_for_state(InteractionState::Disabled)
    }
}

/// Type alias for pointer event handlers.
pub type PointerHandler = Box<dyn Fn(&PointerEvent) -> EventResult>;

/// Type alias for scroll event handlers.
pub type ScrollHandler = Box<dyn Fn(&ScrollEvent) -> EventResult>;

/// Type alias for key event handlers.
pub type KeyHandler = Box<dyn Fn(&KeyEvent) -> EventResult>;

/// Type alias for focus event handlers.
pub type FocusHandler = Box<dyn Fn() -> EventResult>;

/// Type alias for magnify (pinch-to-zoom) event handlers.
pub type MagnifyHandler = Box<dyn Fn(&MagnifyEvent) -> EventResult>;

/// Type alias for IME event handlers.
pub type ImeHandler = Box<dyn Fn(&ImeEvent) -> EventResult>;

/// Type alias for standard command handlers (responder chain).
pub type CommandHandler = Box<dyn Fn(crate::api::events::StandardCommand) -> EventResult>;

/// Type alias for event filter callbacks.
///
/// Runs before any handler on the view. Return [`FilterResult::Consume`]
/// to prevent the handler from firing.
pub type EventFilterHandler = Box<dyn for<'a> Fn(&Event<'a>) -> FilterResult>;

/// Event handlers for interactive views.
///
/// Handlers return [`EventResult`] to control propagation and capture.
/// This struct is boxed and optional in [`View`](crate::View) to minimize memory overhead
/// for non-interactive views.
///
/// # Example
///
/// Most users won't create `EventHandlers` directly. Instead, use the builder
/// methods on [`View`](crate::View):
///
/// ```ignore
/// View::new()
///     .on_click(|| println!("Clicked!"))
///     .on_mouse_enter(|_| { is_hovered.set(true); EventResult::Propagate })
/// ```
#[derive(Default)]
#[non_exhaustive]
pub struct EventHandlers {
    // Pointer events
    /// Handler called when a press this view owns is released inside it, or a
    /// descendant's click propagates to it. See [`EventResult`] for ownership.
    pub on_click: Option<PointerHandler>,
    /// Handler called on double-click (when click_count >= 2).
    pub on_double_click: Option<PointerHandler>,
    /// Handler called on right-click or Ctrl+click on macOS.
    pub on_context_menu: Option<PointerHandler>,
    /// Handler called when a touch press is held within touch slop past the
    /// long-press threshold (500 ms) or delivered as an evdev
    /// `TouchGesture::LongPress`.
    pub on_long_press: Option<PointerHandler>,
    /// Handler called when pointer button is pressed down.
    pub on_pointer_down: Option<PointerHandler>,
    /// Handler called when a press this view owns (or captured) is released,
    /// or a descendant owner's release propagates to it.
    pub on_pointer_up: Option<PointerHandler>,
    /// Handler called when pointer moves over this view or a descendant that
    /// propagated the move, or anywhere while this view holds capture.
    pub on_pointer_move: Option<PointerHandler>,

    // Hover events (include position for directional effects)
    /// Handler called when the pointer enters this view or any descendant from
    /// outside it. Moving onto a child does not leave the parent.
    pub on_mouse_enter: Option<PointerHandler>,
    /// Handler called when the pointer leaves this view and every descendant.
    pub on_mouse_leave: Option<PointerHandler>,

    // Scroll
    /// Handler called when a scroll occurs over this view and no scroller
    /// under the pointer consumed it first; return `Propagate` when the view
    /// cannot move in the event's direction, so the scroll chains outward.
    pub on_scroll: Option<ScrollHandler>,

    // Magnify (pinch-to-zoom)
    /// Handler called when a trackpad pinch gesture occurs over this view.
    ///
    /// The [`MagnifyEvent`] provides an incremental scale delta and gesture phase.
    /// This handler bubbles up to the nearest ancestor with a magnify handler,
    /// similar to scroll event dispatch.
    pub on_magnify: Option<MagnifyHandler>,

    // Focus
    /// Handler called when this view gains focus.
    pub on_focus: Option<FocusHandler>,
    /// Handler called when this view loses focus.
    pub on_blur: Option<FocusHandler>,

    // Keyboard
    /// Handler called when a key is pressed (or a character typed) while this
    /// view or a descendant is focused, and nothing nearer the focus consumed it.
    pub on_key_down: Option<KeyHandler>,
    /// Handler called when a key is released while this view or a descendant
    /// is focused, and nothing nearer the focus consumed it.
    pub on_key_up: Option<KeyHandler>,

    // IME
    /// Handler called for IME composition events while this view is focused.
    ///
    /// IME events include [`ImeEvent::Enabled`], [`ImeEvent::Preedit`],
    /// [`ImeEvent::Commit`], and [`ImeEvent::Disabled`].
    pub on_ime: Option<ImeHandler>,

    // Event filter
    /// Optional filter that runs before any handler on this view.
    ///
    /// If it returns [`FilterResult::Consume`], the corresponding handler
    /// is skipped entirely. Useful for intercepting events before built-in
    /// widget handlers process them (e.g., modifier+scroll → zoom).
    pub event_filter: Option<EventFilterHandler>,
}

impl EventHandlers {
    /// Builds an event handler set by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this event handler set by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

impl std::fmt::Debug for EventHandlers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventHandlers")
            .field("on_click", &self.on_click.as_ref().map(|_| "..."))
            .field(
                "on_double_click",
                &self.on_double_click.as_ref().map(|_| "..."),
            )
            .field(
                "on_context_menu",
                &self.on_context_menu.as_ref().map(|_| "..."),
            )
            .field("on_long_press", &self.on_long_press.as_ref().map(|_| "..."))
            .field(
                "on_pointer_down",
                &self.on_pointer_down.as_ref().map(|_| "..."),
            )
            .field("on_pointer_up", &self.on_pointer_up.as_ref().map(|_| "..."))
            .field(
                "on_pointer_move",
                &self.on_pointer_move.as_ref().map(|_| "..."),
            )
            .field(
                "on_mouse_enter",
                &self.on_mouse_enter.as_ref().map(|_| "..."),
            )
            .field(
                "on_mouse_leave",
                &self.on_mouse_leave.as_ref().map(|_| "..."),
            )
            .field("on_scroll", &self.on_scroll.as_ref().map(|_| "..."))
            .field("on_magnify", &self.on_magnify.as_ref().map(|_| "..."))
            .field("on_focus", &self.on_focus.as_ref().map(|_| "..."))
            .field("on_blur", &self.on_blur.as_ref().map(|_| "..."))
            .field("on_key_down", &self.on_key_down.as_ref().map(|_| "..."))
            .field("on_key_up", &self.on_key_up.as_ref().map(|_| "..."))
            .field("on_ime", &self.on_ime.as_ref().map(|_| "..."))
            .field("event_filter", &self.event_filter.as_ref().map(|_| "..."))
            .finish()
    }
}
