//! The fundamental building block of UI composition.

use std::any::Any;
use std::borrow::Cow;

use crate::a11y::{AccessibilityAttrs, Live, Role};
use crate::api::events::{
    Event, EventResult, FilterResult, KeyEvent, MagnifyEvent, PointerEvent, ScrollEvent,
};
use crate::api::ime::ImeEvent;
use crate::api::scroll_timeline::{ScrollKeyframes, ScrollTimeline};
use crate::api::style::StyleOverride;
use crate::api::text_content::{
    FontFeatures, FontStyle, FontWeight, RichText, StyledSpan, TextAlign, TextContent, TextOutline,
    TextOverflow, TextShadow, TextValign, VibrantTextConfig,
};
use crate::api::transition::{StateTransitions, Transition};
use crate::api::{
    ChildAnimation, Color, ForeignTextureId, PanGesture, PanPhase, Shape, SizeTransition, Style,
    TextureId, ViewPresence, ViewTransition,
};

/// How a shared element's subtree content behaves during a hero morph.
///
/// The element's *own quad* (background, corner radii, border, shadow) always
/// morphs geometrically. This chooses what happens to what is *inside* it —
/// text and children — as the box travels between its two laid-out geometries.
///
/// Declared per endpoint with [`View::transition_content`]; the two endpoints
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
    /// Style override when mouse is hovering.
    pub hover: Option<StyleOverride>,
    /// Style override when view has focus.
    pub focused: Option<StyleOverride>,
    /// Style override when view is selected.
    pub selected: Option<StyleOverride>,
    /// Style override when view is pressed.
    pub pressed: Option<StyleOverride>,
    /// Style override when view is disabled.
    pub disabled: Option<StyleOverride>,

    /// Transition for every state without its own override.
    ///
    /// `None` defers to the ambient default the renderer resolves at layout
    /// (the design language's motion profile), so a view only carries a
    /// transition when it deliberately departs from it.
    pub transition: Option<Transition>,

    /// Override transition for hover state (None = use default).
    pub hover_transition: Option<Transition>,
    /// Override transition for focus state (None = use default).
    pub focused_transition: Option<Transition>,
    /// Override transition for selected state (None = use default).
    pub selected_transition: Option<Transition>,
    /// Override transition for pressed state (None = use default).
    pub pressed_transition: Option<Transition>,
    /// Override transition for disabled state (None = use default).
    pub disabled_transition: Option<Transition>,

    /// Style override interpolated by the generic animated value (0.0–1.0).
    ///
    /// Used for continuous-range widgets like progress bars where the visual
    /// state is a proportion, not a binary on/off.
    pub value: Option<StyleOverride>,
    /// Override transition for the value spring (None = use default).
    pub value_transition: Option<Transition>,

    /// The states this view takes from its interaction group instead of from
    /// itself. Added to by [`View::follow_group`].
    pub group_states: InteractionStateSet,
}

impl InteractiveStyles {
    /// Resolves every state override's design-token steps against `tokens`.
    fn resolve_design_tokens(&mut self, tokens: &crate::api::design::DesignTokens) {
        for state in [
            &mut self.hover,
            &mut self.focused,
            &mut self.selected,
            &mut self.pressed,
            &mut self.disabled,
            &mut self.value,
        ]
        .into_iter()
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
        StateTransitions {
            hover: self.hover_transition.unwrap_or(base),
            focused: self.focused_transition.unwrap_or(base),
            selected: self.selected_transition.unwrap_or(base),
            pressed: self.pressed_transition.unwrap_or(base),
            disabled: self.disabled_transition.unwrap_or(base),
            value: self.value_transition.unwrap_or(base),
        }
    }

    /// The transition a single state resolves to; see
    /// [`state_transitions`](Self::state_transitions).
    #[inline]
    pub fn transition_for_state(&self, state: InteractionState, ambient: Transition) -> Transition {
        let all = self.state_transitions(ambient);
        match state {
            InteractionState::Hover => all.hover,
            InteractionState::Focused => all.focused,
            InteractionState::Selected => all.selected,
            InteractionState::Pressed => all.pressed,
            InteractionState::Disabled => all.disabled,
        }
    }

    /// Returns the style override for a specific state, if any.
    #[inline]
    pub fn style_for_state(&self, state: InteractionState) -> Option<&StyleOverride> {
        match state {
            InteractionState::Hover => self.hover.as_ref(),
            InteractionState::Focused => self.focused.as_ref(),
            InteractionState::Selected => self.selected.as_ref(),
            InteractionState::Pressed => self.pressed.as_ref(),
            InteractionState::Disabled => self.disabled.as_ref(),
        }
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

/// Type alias for event filter callbacks.
///
/// Runs before any handler on the view. Return [`FilterResult::Consume`]
/// to prevent the handler from firing.
pub type EventFilterHandler = Box<dyn for<'a> Fn(&Event<'a>) -> FilterResult>;

/// Event handlers for interactive views.
///
/// Handlers return [`EventResult`] to control propagation and capture.
/// This struct is boxed and optional in [`View`] to minimize memory overhead
/// for non-interactive views.
///
/// # Example
///
/// Most users won't create `EventHandlers` directly. Instead, use the builder
/// methods on [`View`]:
///
/// ```ignore
/// View::new()
///     .on_click(|| println!("Clicked!"))
///     .on_mouse_enter(|_| { is_hovered.set(true); EventResult::Propagate })
/// ```
#[derive(Default)]
pub struct EventHandlers {
    // Pointer events
    /// Handler called when a press this view owns is released inside it, or a
    /// descendant's click propagates to it. See [`EventResult`] for ownership.
    pub on_click: Option<PointerHandler>,
    /// Handler called on double-click (when click_count >= 2).
    pub on_double_click: Option<PointerHandler>,
    /// Handler called on right-click or Ctrl+click on macOS.
    pub on_context_menu: Option<PointerHandler>,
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

/// A view in the UI hierarchy.
///
/// Views are the fundamental building blocks for composing user interfaces.
/// Each view can have styling, children, and event handlers.
///
/// # Stylized Effects Example
/// ```ignore
/// // Slanted menu item (dynamic UI style)
/// View::new()
///     .style(Style::new()
///         .background(Color::linear_rgb(0.9, 0.1, 0.1))
///         .skew(0.3)
///         .corner_radius(Radius::Sm))
///
/// // Aged parchment panel (ornate/weathered style)
/// View::new()
///     .style(Style::new()
///         .background(Color::linear_rgb(0.95, 0.9, 0.8))
///         .grunge_texture(TextureId(1), 0.4)
///         .wobbly_edges(1.5))
/// ```
///
/// # Event Handling
/// ```ignore
/// View::new()
///     .on_click_event(|e| {
///         println!("Clicked at ({}, {})", e.x, e.y);
///         EventResult::Consume
///     })
///     .on_pointer_down(|_| EventResult::ConsumeAndCapture)
///     .on_pointer_up(|_| EventResult::Release)
/// ```
pub struct View {
    /// Unique identifier for this view (ephemeral, changes on rebuild)
    pub(crate) id: ViewId,
    /// Stable key for identity across rebuilds (user-provided)
    ///
    /// Unlike `id`, keys are stable across tree rebuilds. ViewTree uses keys to:
    /// - Transfer interaction state (hover, focus, pressed) to rebuilt views
    /// - Enable O(1) lookup via `ViewTree::view_by_key()`
    /// - Support external maps that persist across rebuilds
    pub(crate) key: Option<Cow<'static, str>>,
    /// Shared-element identity for hero morphs: views carrying the same id in
    /// the old and new tree of an armed rebuild (or across a screen
    /// transition) morph from one to the other.
    pub(crate) transition_id: Option<Cow<'static, str>>,
    /// How this endpoint's subtree content behaves during a hero morph
    /// (cross-fade vs per-frame relayout). Only consulted on a view that also
    /// carries a [`transition_id`](Self::transition_id). Default:
    /// [`CrossFade`](TransitionContent::CrossFade).
    pub(crate) transition_content: TransitionContent,
    /// Style properties
    pub(crate) style: Style,
    /// Child views
    pub(crate) children: Vec<View>,
    /// Text content for this view (used for layout intrinsic sizing and rendering).
    /// Boxed so views without text do not pay for `TextContent` inline on the stack.
    pub(crate) text_content: Option<Box<TextContent>>,
    /// Accessibility attributes for screen readers (requires `a11y` feature).
    /// Boxed and lazily allocated so plain container views carry a single pointer.
    pub(crate) a11y: Option<Box<AccessibilityAttrs>>,
    /// Optional event handlers (None for most views to save memory)
    pub(crate) handlers: Option<Box<EventHandlers>>,
    /// Interactive state styles (None for non-interactive views to save memory)
    ///
    /// NOTE: The actual interaction state (hovered, focused, pressed, selected, disabled)
    /// is NOT stored here. ViewTree owns all interaction state for consistency and to
    /// allow runtime mutation without tree rebuild.
    pub(crate) interactive: Option<Box<InteractiveStyles>>,

    // === Focus Navigation ===
    /// Tab index for keyboard navigation order.
    /// - None: Use tree traversal order (default)
    /// - Some(n) where n >= 0: Custom order (lower numbers first)
    /// - Some(-1): Excluded from tab order but still focusable programmatically
    pub(crate) tab_index: Option<i32>,
    /// Focus group for spatial navigation (path-based hierarchy).
    /// Examples: "toolbar", "toolbar/formatting", "sidebar/nav"
    pub(crate) focus_group: Option<String>,
    /// Explicit focusability override.
    /// - None: Infer from handlers/role (default)
    /// - Some(true): Force focusable
    /// - Some(false): Never focusable (decorative elements)
    pub(crate) focusable: Option<bool>,

    /// Content type declared for platform text input (None for views that
    /// aren't editable text). Read from the focused view into
    /// [`PlatformOutput`](crate::api::PlatformOutput) so platform drivers can
    /// configure keyboards, assistive typing, and password isolation.
    pub(crate) ime_content: Option<crate::api::ime::ImeContentType>,

    /// User-defined extension data, one entry per type. Lumina does not
    /// interpret this. Libraries like lumina-ui use it to attach
    /// component-specific registrations; independent subsystems (a tooltip,
    /// a back handler) can coexist on one view because entries are keyed by
    /// type. Boxed Vec so the common no-data view pays one pointer
    /// (`Option<Vec>` would cost three words per view).
    #[expect(clippy::box_collection)]
    pub(crate) user_data: Option<Box<Vec<Box<dyn Any>>>>,

    // === Drag and Drop ===
    /// Drag-and-drop configuration (None for most views to save memory).
    /// Contains drag source and/or drop target registrations.
    pub(crate) drag: Option<Box<crate::api::drag::DragConfig>>,

    /// Pan-gesture registration (None for most views to save memory). Read by
    /// the engine recognizer, which arms on pointer-down via ancestor scan.
    pub(crate) pan: Option<Box<crate::api::gesture::PanConfig>>,

    /// Explicit hit-test opt-in. Marks this view as an interaction target even
    /// when it declares no interactive styles, handlers, user data, or drag —
    /// for views that drive their own interaction (e.g. ripples resolved
    /// through [`InteractionContext`](crate::layout::InteractionContext) by
    /// key) and would otherwise be invisible to `is_interactive()` hit-test
    /// bubbling. Set by [`hit_testable`](Self::hit_testable).
    pub(crate) hit_testable: bool,

    /// Whether descendants that [`follow_group`](Self::follow_group) take
    /// their state from this view. Set by
    /// [`interaction_group`](Self::interaction_group).
    pub(crate) interaction_group: bool,

    /// Scroll progress source, evaluated by the tree after layout each frame.
    /// Boxed: most views carry none.
    pub(crate) scroll_timeline: Option<Box<ScrollTimeline>>,

    /// Style stops interpolated by this view's scroll progress. Set without a
    /// timeline, they follow [`ScrollTimeline::scroll`].
    pub(crate) scroll_keyframes: Option<Box<ScrollKeyframes>>,

    /// Continuous animation for this view (None for most views to save memory).
    /// Evaluated during quad generation each frame without view rebuilds.
    pub(crate) animation: Option<ContinuousAnimation>,

    /// The foreign texture this view shows. Its image is already in `style`;
    /// this marks the view as content that changes without a rebuild, so the
    /// tree never serves it from a content cache.
    pub(crate) foreign_texture_id: Option<ForeignTextureId>,

    /// SVG source rasterized at the laid-out size by the post-layout resolve
    /// pass (None for most views to save memory).
    pub(crate) svg_image: Option<SvgImageSource>,

    /// Encoded raster image decoded by the post-layout resolve pass (None for
    /// most views to save memory).
    pub(crate) raster_image: Option<RasterImageSource>,

    /// Presence/layout animation configuration (boxed; `None` for the vast
    /// majority of views). Set by [`animate_children`](Self::animate_children)
    /// on a container, or by the per-child override builders. The engine reads
    /// it during presence reconciliation.
    pub(crate) presence: Option<Box<ViewPresence>>,
}

/// Unique identifier for a view in the view graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ViewId(pub u64);

/// An SVG source rasterized at the view's laid-out size.
///
/// Set by [`View::svg_image`]. After layout, the image resolve pass
/// (`Renderer::resolve_images` / `HeadlessContext::resolve_images`)
/// rasterizes the SVG at the node's physical pixel size, caches the result by
/// content and size, and writes the texture into the view's style — so the
/// image is crisp at any display size and DPI.
#[derive(Debug, Clone)]
pub struct SvgImageSource {
    /// Raw SVG bytes (UTF-8 XML).
    pub data: std::sync::Arc<[u8]>,
    /// Hash of `data`, computed once at construction. The rasterization cache
    /// key, so equal content shares textures regardless of allocation.
    pub hash: u64,
    /// Monochrome template: the SVG's alpha acts as a stencil and the tint
    /// comes from the view's `background` color (pass white-filled bytes).
    pub template: bool,
}

/// Encoded raster image bytes (PNG, JPEG, WebP, GIF, BMP, TIFF, ...) shown
/// by a view.
///
/// Set by [`View::raster_image`]. After layout, the image resolve pass
/// (`Renderer::resolve_images` / `HeadlessContext::resolve_images`) decodes
/// and uploads the bytes once, caches the texture by content, and writes it
/// into the view's style. Unlike an SVG, a decoded bitmap is size-independent,
/// so the cache key is the content alone and the texture carries mipmaps for
/// display at any size.
#[derive(Debug, Clone)]
pub struct RasterImageSource {
    /// The encoded image file contents.
    pub data: std::sync::Arc<[u8]>,
    /// Hash of `data`, computed once at construction. The texture cache key,
    /// so equal content shares a texture regardless of allocation.
    pub hash: u64,
}

/// Content hash of an image source's bytes: the cache key for the texture the
/// resolve pass produces from them.
fn content_hash(data: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = crate::hash::FastHasher::default();
    data.hash(&mut hasher);
    hasher.finish()
}

impl View {
    /// Resolves this view's design-token steps against `tokens`: its text
    /// tier, its style's spacing and radii, and every override that can
    /// replace them. Descendants are the caller's walk.
    pub(crate) fn resolve_design_tokens(&mut self, tokens: &crate::api::design::DesignTokens) {
        if let Some(tc) = self.text_content.as_mut() {
            tc.resolve(tokens);
        }
        self.style.resolve_design_tokens(tokens);
        if let Some(interactive) = self.interactive.as_mut() {
            interactive.resolve_design_tokens(tokens);
        }
        if let Some(keyframes) = self.scroll_keyframes.as_mut() {
            keyframes.resolve_design_tokens(tokens);
        }
        if let Some(over) = self.drag.as_mut().and_then(|d| d.drag_over_style.as_mut()) {
            over.resolve_design_tokens(tokens);
        }
    }

    /// Creates a new empty view.
    pub fn new() -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self {
            id: ViewId(NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)),
            key: None,
            transition_id: None,
            transition_content: TransitionContent::default(),
            style: Style::new(),
            children: Vec::new(),
            text_content: None,
            a11y: None,
            handlers: None,
            interactive: None,
            tab_index: None,
            focus_group: None,
            focusable: None,
            ime_content: None,
            user_data: None,
            drag: None,
            pan: None,
            animation: None,
            foreign_texture_id: None,
            svg_image: None,
            raster_image: None,
            presence: None,
            hit_testable: false,
            interaction_group: false,
            scroll_timeline: None,
            scroll_keyframes: None,
        }
    }

    /// Sets the style for this view.
    #[inline]
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Modifies the style using a closure (fluent pattern).
    ///
    /// # Example
    /// ```ignore
    /// View::new()
    ///     .with_style(|s| s
    ///         .background(Color::RED)
    ///         .skew(0.2)
    ///         .grunge_texture(TextureId(1), 0.3))
    /// ```
    #[inline]
    pub fn with_style<F>(mut self, f: F) -> Self
    where
        F: FnOnce(Style) -> Style,
    {
        self.style = f(self.style);
        self
    }

    // === View Recycling ===

    /// Resets this view to a fresh state without deallocating backing storage.
    ///
    /// This is the core of view recycling: heap allocations for `children` (Vec),
    /// `handlers` (Box), `interactive` (Box), and other optional fields retain
    /// their capacity so that subsequent builder calls avoid the allocator entirely.
    ///
    /// After reset, the view is equivalent to `View::new()` for all observable
    /// behavior, but reuses existing heap allocations.
    pub fn reset(&mut self) {
        // Assign a fresh unique ID
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        self.id = ViewId(NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed));

        self.key = None;
        self.style = Style::new();
        self.children.clear(); // Retains Vec capacity
        self.text_content = None;
        self.a11y = None;

        // These must be set to None (not cleared-in-place) because
        // is_interactive() checks is_some(), and a recycled view must
        // not appear interactive until handlers are explicitly re-added.
        // The Box allocations are lost, but ensure_handlers()/ensure_interactive()
        // will allocate fresh ones when needed. The primary allocation savings
        // come from the children Vec capacity and the View struct itself.
        self.handlers = None;
        self.interactive = None;

        self.tab_index = None;
        self.focus_group = None;
        self.focusable = None;
        self.user_data = None;
        self.drag = None;
        self.animation = None;
        self.foreign_texture_id = None;
        self.svg_image = None;
        self.raster_image = None;
        self.presence = None;
        self.scroll_timeline = None;
        self.scroll_keyframes = None;
    }

    // === Direct Style Shortcuts ===

    /// Sets the background color directly.
    #[inline]
    pub fn background(mut self, color: Color) -> Self {
        self.style.background = color;
        self
    }

    /// Sets horizontal skew for slanted geometry.
    #[inline]
    pub fn skew(mut self, skew_x: f32) -> Self {
        self.style.skew_x = skew_x;
        self
    }

    /// Sets rotation in radians.
    #[inline]
    pub fn rotate(mut self, radians: f32) -> Self {
        self.style.rotation = radians;
        self
    }

    /// Sets a continuous animation for this view.
    ///
    /// Continuous animations are evaluated during quad generation each frame,
    /// modifying style properties (rotation, opacity, scale) without rebuilding
    /// the view tree.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Spinning loading indicator
    /// View::new()
    ///     .animate(ContinuousAnimation::Rotate(1.0))
    ///
    /// // Pulsing notification dot
    /// View::new()
    ///     .animate(ContinuousAnimation::Pulse {
    ///         frequency: 1.5, min: 0.3, max: 1.0,
    ///     })
    /// ```
    #[inline]
    pub fn animate(mut self, animation: ContinuousAnimation) -> Self {
        self.animation = Some(animation);
        self
    }

    // === Presence & Layout Animation ===

    /// Lazily allocates and returns this view's mutable presence config.
    fn presence_mut(&mut self) -> &mut ViewPresence {
        self.presence.get_or_insert_with(Box::default)
    }

    /// Auto-animates enter, exit, and layout-move for all keyed direct children.
    ///
    /// Each keyed direct child of this container becomes presence-managed across
    /// rebuilds: a newly-appearing key animates in from [`spec.enter`](ChildAnimation::enter),
    /// a disappearing key leaves a ghost that animates out via
    /// [`spec.exit`](ChildAnimation::exit), and — when
    /// [`spec.layout`](ChildAnimation::layout) is set — survivors glide (FLIP) to
    /// their new laid-out slots. Children opt out or override individually with
    /// [`transition_in`](Self::transition_in) / [`transition_out`](Self::transition_out)
    /// / [`animate_layout`](Self::animate_layout).
    pub fn animate_children(mut self, spec: ChildAnimation) -> Self {
        self.presence_mut().child_animation = Some(spec);
        self
    }

    /// Overrides the container's enter transition for this child.
    pub fn transition_in(mut self, transition: ViewTransition) -> Self {
        self.presence_mut().transition_in = Some(transition);
        self
    }

    /// Overrides the container's exit transition for this child.
    pub fn transition_out(mut self, transition: ViewTransition) -> Self {
        self.presence_mut().transition_out = Some(transition);
        self
    }

    /// Opts this child into or out of FLIP layout animation, overriding the
    /// container's [`ChildAnimation::layout`] setting.
    pub fn animate_layout(mut self, on: bool) -> Self {
        self.presence_mut().animate_layout = Some(on);
        self
    }

    /// This view's laid-out size moves to each new value on a spring instead
    /// of jumping, and the views that reflow around it move with it. Uses the
    /// ambient motion profile's spring.
    ///
    /// What springs is the resolved size in pixels, so the old and new sizes
    /// may come from different units: a pane going from `width_percent(60.0)`
    /// to `width(0.0)` moves between the two pixel widths they resolve to.
    /// While the spring runs, the view is laid out at the spring's size and
    /// the tree is laid out again around it every frame.
    ///
    /// The spring is kept by the view's key, so give it a declared
    /// [`key`](Self::key) if a rebuild can move it in the tree. A view's first
    /// frame is at its natural size: arriving is
    /// [`animate_children`](Self::animate_children)'s job. Reduced motion
    /// lands every size at once. Applies to the main tree; overlay content
    /// lays out as written.
    ///
    /// Direct manipulation is tracked, not chased. A size the window's own
    /// resize changes lands at once; leave the transition off while the user
    /// drags a size directly (a divider, a resize handle), so the edge stays
    /// under the pointer.
    pub fn animate_size(mut self) -> Self {
        self.presence_mut().size_transition = Some(SizeTransition {
            kind: super::child_animation::SizeSpringKind::Ambient,
            axes: super::child_animation::SizeAxes::BOTH,
        });
        self
    }

    /// As [`animate_size`](Self::animate_size), on a spring of its own.
    pub fn size_transition(mut self, transition: Transition) -> Self {
        self.presence_mut().size_transition = Some(SizeTransition {
            kind: super::child_animation::SizeSpringKind::Spring(transition),
            axes: super::child_animation::SizeAxes::BOTH,
        });
        self
    }

    /// As [`animate_size`](Self::animate_size), springing height only while
    /// width tracks layout changes (e.g. a split-view divider drag) at once.
    pub fn animate_height(mut self) -> Self {
        self.presence_mut().size_transition = Some(SizeTransition {
            kind: super::child_animation::SizeSpringKind::Ambient,
            axes: super::child_animation::SizeAxes::HEIGHT,
        });
        self
    }

    /// As [`animate_height`](Self::animate_height), on a spring of its own.
    pub fn height_transition(mut self, transition: Transition) -> Self {
        self.presence_mut().size_transition = Some(SizeTransition {
            kind: super::child_animation::SizeSpringKind::Spring(transition),
            axes: super::child_animation::SizeAxes::HEIGHT,
        });
        self
    }

    /// As [`animate_size`](Self::animate_size), springing width only while
    /// height tracks layout changes at once.
    pub fn animate_width(mut self) -> Self {
        self.presence_mut().size_transition = Some(SizeTransition {
            kind: super::child_animation::SizeSpringKind::Ambient,
            axes: super::child_animation::SizeAxes::WIDTH,
        });
        self
    }

    /// As [`animate_width`](Self::animate_width), on a spring of its own.
    pub fn width_transition(mut self, transition: Transition) -> Self {
        self.presence_mut().size_transition = Some(SizeTransition {
            kind: super::child_animation::SizeSpringKind::Spring(transition),
            axes: super::child_animation::SizeAxes::WIDTH,
        });
        self
    }

    /// The spring and axes this view's size moves on, if it opted in, with
    /// `ambient` standing in for the motion profile.
    pub(crate) fn size_spring(
        &self,
        ambient: Transition,
    ) -> Option<(Transition, super::child_animation::SizeAxes)> {
        let st = self.presence.as_ref()?.size_transition?;
        let transition = match st.kind {
            super::child_animation::SizeSpringKind::Ambient => ambient,
            super::child_animation::SizeSpringKind::Spring(transition) => transition,
        };
        Some((transition, st.axes))
    }

    /// The container child-animation spec, if this view opted in via
    /// [`animate_children`](Self::animate_children).
    pub(crate) fn child_animation(&self) -> Option<&ChildAnimation> {
        self.presence
            .as_ref()
            .and_then(|p| p.child_animation.as_ref())
    }

    /// This child's enter-transition override, if any.
    pub(crate) fn transition_in_override(&self) -> Option<&ViewTransition> {
        self.presence
            .as_ref()
            .and_then(|p| p.transition_in.as_ref())
    }

    /// This child's exit-transition override, if any.
    pub(crate) fn transition_out_override(&self) -> Option<&ViewTransition> {
        self.presence
            .as_ref()
            .and_then(|p| p.transition_out.as_ref())
    }

    /// This child's FLIP override, if any.
    pub(crate) fn animate_layout_override(&self) -> Option<bool> {
        self.presence.as_ref().and_then(|p| p.animate_layout)
    }

    /// Shows a foreign texture — content another renderer draws — as this
    /// view's image, stretched to its layout box.
    ///
    /// It is drawn like [`image`](Self::image): clipped, rounded, faded and
    /// ordered with everything around it. Unlike an image, its pixels change
    /// whenever its producer renders, so no content cache holds this view.
    /// Size the texture to the box's physical pixels for a 1:1 copy. Like
    /// `image`, a later [`style`](Self::style) call replaces it.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let viewport = renderer.register_foreign_texture(engine_view)?;
    /// View::new()
    ///     .foreign_texture(viewport)
    ///     .flex(1.0)
    /// ```
    #[inline]
    pub fn foreign_texture(mut self, id: ForeignTextureId) -> Self {
        self.style = self
            .style
            .texture(id.texture(), 1.0)
            .image_fit(crate::api::ImageFit::Fill);
        self.foreign_texture_id = Some(id);
        self
    }

    /// Sets a grunge/overlay texture.
    #[inline]
    pub fn grunge_texture(mut self, texture: TextureId, intensity: f32) -> Self {
        self.style.texture = texture;
        self.style.texture_mix = intensity;
        self
    }

    /// Displays an image texture as the primary content of this view.
    ///
    /// Sets the texture to full blend (1.0) so the image is the only content.
    /// Use `.image_fit()` to control aspect ratio behavior.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let icon = textures.load_svg(&device, &queue, layout,
    ///     include_bytes!("icon.svg"), 24, 24, 2.0, Some("Icon"))?;
    ///
    /// View::new()
    ///     .image(icon)
    ///     .width(24.0)
    ///     .height(24.0)
    /// ```
    #[inline]
    pub fn image(mut self, texture: TextureId) -> Self {
        self.style.texture = texture;
        self.style.texture_mix = 1.0;
        self
    }

    /// Displays a template image texture for icon tinting.
    ///
    /// The texture's alpha channel acts as a stencil — opaque pixels show the
    /// view's background color, transparent pixels stay transparent. Set the
    /// tint color via `background()` or `with_style(|s| s.background(color))`.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Icon rasterized as white strokes on transparent background
    /// let icon = textures.load_svg(&device, &queue, layout,
    ///     include_bytes!("icon.svg"), 24, 24, 2.0, Some("Icon"))?;
    ///
    /// View::new()
    ///     .image_template(icon)
    ///     .with_style(|s| s.background(Color::RED).width(24.0).height(24.0))
    /// // Result: red icon shape on transparent background
    /// ```
    #[inline]
    pub fn image_template(mut self, texture: TextureId) -> Self {
        self.style.texture = texture;
        self.style.texture_mix = 1.0;
        self.style.texture_is_template = true;
        self
    }

    /// Displays an SVG rasterized at this view's laid-out size.
    ///
    /// Unlike [`image`](Self::image) with a pre-rasterized texture, the SVG
    /// is rasterized after layout at the node's physical pixel size (laid-out
    /// size × DPI scale) and cached by content and size — so it is crisp at
    /// any display size instead of upscaling a fixed bake.
    ///
    /// When `template` is true the SVG is treated as a monochrome stencil
    /// (pass white-filled bytes) tinted by the view's `background` color,
    /// exactly like [`image_template`](Self::image_template).
    ///
    /// Requires the post-layout image resolve pass: `Renderer::resolve_images`
    /// in windowed apps, `HeadlessContext::resolve_images` in headless
    /// rendering. Without it the view renders no image. A view shows one
    /// image source: this replaces any [`raster_image`](Self::raster_image).
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .svg_image(include_bytes!("icon.svg").as_slice(), true)
    ///     .with_style(|s| s.width(48.0).height(48.0).background(Color::RED))
    /// ```
    pub fn svg_image(mut self, data: impl Into<std::sync::Arc<[u8]>>, template: bool) -> Self {
        let data: std::sync::Arc<[u8]> = data.into();
        self.svg_image = Some(SvgImageSource {
            hash: content_hash(&data),
            data,
            template,
        });
        self.raster_image = None;
        self
    }

    /// Displays an encoded raster image (PNG, JPEG, WebP, GIF, BMP, TIFF, ...).
    ///
    /// Unlike [`image`](Self::image), which needs a [`TextureId`] minted by
    /// the renderer, the view carries the bytes and the engine owns the
    /// texture: the image resolve pass decodes and uploads them once, cached
    /// by content and size, so rebuilding a view with the same bytes never
    /// re-decodes. The texture carries mipmaps and is placed by `image_fit`,
    /// so a photo far larger than its box renders without shimmer.
    ///
    /// The decode is sized to the laid-out box, rounded up to a coarse ladder
    /// — 256, 512, 1024, 2048, native, by longest edge — so a 12 MP photo in a
    /// thumbnail grid costs a thumbnail's memory, and growing the box a little
    /// does not decode it again. EXIF orientation is applied, so a photo shot
    /// in portrait renders upright.
    ///
    /// Requires the post-layout image resolve pass: `Renderer::resolve_images`
    /// in windowed apps, `HeadlessContext::resolve_images` in headless
    /// rendering. Without it the view renders no image. Bytes that fail to
    /// decode are logged and the view renders only its background. A view
    /// shows one image source: this replaces any [`svg_image`](Self::svg_image),
    /// and the resolved texture overwrites one set by [`image`](Self::image).
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .raster_image(std::fs::read("photo.jpg")?)
    ///     .image_fit(ImageFit::Cover)
    ///     .with_style(|s| s.width(400.0).height(300.0))
    /// ```
    pub fn raster_image(mut self, data: impl Into<std::sync::Arc<[u8]>>) -> Self {
        let data: std::sync::Arc<[u8]> = data.into();
        self.raster_image = Some(RasterImageSource {
            hash: content_hash(&data),
            data,
        });
        self.svg_image = None;
        self
    }

    /// Sets how an image texture maps to this view's layout box.
    ///
    /// Only relevant when a texture is applied (via `.image()` or `.grunge_texture()`).
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::ImageFit;
    ///
    /// View::new()
    ///     .image(photo_texture)
    ///     .image_fit(ImageFit::Contain)
    ///     .width(200.0)
    ///     .height(150.0)
    /// ```
    #[inline]
    pub fn image_fit(mut self, fit: crate::api::ImageFit) -> Self {
        self.style.image_fit = fit;
        self
    }

    /// Sets SDF distortion for wobbly edges.
    #[inline]
    pub fn distortion(mut self, strength: f32) -> Self {
        self.style.distortion = strength;
        self
    }

    /// Clips children to the specified shape using GPU stencil operations.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Circular avatar with clipped image
    /// View::new()
    ///     .clip_shape(Shape::Ellipse)
    ///     .size(96.0, 96.0)
    ///     .child(avatar_image)
    /// ```
    #[inline]
    pub fn clip_shape(mut self, shape: Shape) -> Self {
        self.style.clip_shape = Some(shape);
        self
    }

    /// Sets an alpha mask shape for feathered/gradient clipping of children.
    ///
    /// Children fade at the mask boundary instead of being sharply cut.
    /// Use `.alpha_mask_feather(px)` to control edge softness (default 1.0px).
    ///
    /// For hard-edge clipping, prefer [`clip_shape`](Self::clip_shape) instead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .alpha_mask(Shape::Ellipse)
    ///     .alpha_mask_feather(12.0)
    ///     .size(200.0, 200.0)
    ///     .child(content)
    /// ```
    #[inline]
    pub fn alpha_mask(mut self, shape: Shape) -> Self {
        self.style.alpha_mask = Some(shape);
        self
    }

    /// Sets the feather width for the alpha mask edge in logical pixels.
    ///
    /// Default is 1.0 (anti-aliased edge). Higher values create softer fades.
    #[inline]
    pub fn alpha_mask_feather(mut self, pixels: f32) -> Self {
        self.style.alpha_mask_feather = pixels;
        self
    }

    /// Marks this view as containing HDR content.
    ///
    /// The compositor will preserve values > 1.0 and apply tone mapping
    /// at the final output stage rather than clamping.
    #[inline]
    pub fn hdr_content(mut self, enabled: bool) -> Self {
        self.style.hdr_content = enabled;
        self
    }

    /// Per-view exposure adjustment in EV stops, applied as a pre-multiply
    /// before the global tone-map pass. 0.0 = no change.
    ///
    /// This is a creative offset — the global `HdrConfig::exposure_ev` sets
    /// the baseline, and this shifts relative to it.
    #[inline]
    pub fn exposure(mut self, ev: f32) -> Self {
        self.style.exposure = ev;
        self
    }

    /// Enables a Material Design-style ripple effect on pointer interaction.
    ///
    /// The ripple originates from the click/touch point and expands to fill
    /// the view's bounds. Color is typically `theme.text.with_alpha(0.12)`.
    #[inline]
    pub fn ripple(mut self, color: Color) -> Self {
        self.style.ripple_color = Some(color);
        self
    }

    /// Enables a Windows Fluent-style reveal highlight on hover.
    ///
    /// A soft radial gradient follows the pointer position continuously,
    /// creating interactive, touch-responsive surfaces.
    /// Color is typically `theme.text.with_alpha(0.08)`.
    #[inline]
    pub fn reveal_highlight(mut self, color: Color) -> Self {
        self.style.reveal_color = Some(color);
        self
    }

    /// Adds a child view.
    #[inline]
    pub fn child(mut self, child: View) -> Self {
        self.children.push(child);
        self
    }

    /// Adds multiple child views.
    #[inline]
    pub fn children(mut self, children: impl IntoIterator<Item = View>) -> Self {
        self.children.extend(children);
        self
    }

    /// Builds keyed children from a collection.
    ///
    /// Each item produces a keyed child view, and a rebuild matches children by
    /// key, so an item keeps its layout node when the collection reorders. The
    /// key extractor returns any `Display` type — `u64`, `String`, `Uuid`, etc.
    /// Keys are prefixed with `"fe-"` internally to namespace them.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .flex_direction(FlexDirection::Column)
    ///     .gap(Space::Md)
    ///     .for_each(&state.messages, |msg| msg.id, |msg| {
    ///         message_bubble(msg)
    ///     })
    /// ```
    pub fn for_each<T, K, F>(mut self, items: &[T], key_fn: impl Fn(&T) -> K, view_fn: F) -> Self
    where
        K: std::fmt::Display,
        F: Fn(&T) -> View,
    {
        self.children = items
            .iter()
            .map(|item| {
                let key = format!("fe-{}", key_fn(item));
                view_fn(item).key(key)
            })
            .collect();
        self
    }

    /// Builds keyed children by repeating a template N times.
    ///
    /// Children are keyed as `"fc-0"`, `"fc-1"`, etc.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .for_count(5, |index| {
    ///         placeholder_card(index)
    ///     })
    /// ```
    pub fn for_count(mut self, count: usize, view_fn: impl Fn(usize) -> View) -> Self {
        self.children = (0..count)
            .map(|i| {
                let key = format!("fc-{i}");
                view_fn(i).key(key)
            })
            .collect();
        self
    }

    /// Returns the view's unique ID.
    #[inline]
    pub fn id(&self) -> ViewId {
        self.id
    }

    /// Returns a reference to the child views.
    #[inline]
    pub fn child_views(&self) -> &[View] {
        &self.children
    }

    /// Sets a stable key for this view.
    ///
    /// Keys provide stable identity across tree rebuilds. Unlike [`ViewId`],
    /// which changes every time a view is created, keys are user-defined and
    /// persist across rebuilds.
    ///
    /// # Use Cases
    ///
    /// - **State preservation**: ViewTree transfers hover/focus/pressed state
    ///   to the new view with the same key after `set_root()`
    /// - **External references**: Libraries can maintain `HashMap<Key, Data>`
    ///   that remains valid across rebuilds
    /// - **Direct lookup**: Use `ViewTree::view_by_key()` for O(1) access
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Static key (recommended for most cases)
    /// View::new()
    ///     .key("settings-modal-trigger")
    ///     .on_click(|| {})
    ///
    /// // Dynamic key (for lists)
    /// View::new()
    ///     .key(format!("item-{}", item.id))
    ///     .text(&item.name)
    /// ```
    #[inline]
    pub fn key(mut self, key: impl Into<Cow<'static, str>>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Returns the view's stable key, if set.
    #[inline]
    pub fn get_key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// Tags this view as a shared element for hero morphs.
    ///
    /// Views carrying the same id in the old and new tree of an armed rebuild
    /// ([`ViewTree::begin_shared_transition`](crate::layout::ViewTree::begin_shared_transition)
    /// then `set_root`), or in the outgoing and incoming screens of a screen
    /// transition, morph from one laid-out geometry to the other.
    ///
    /// A transition id must be unique within its tree; a duplicated id is
    /// skipped for that rebuild (logged, never guessed). An id present in
    /// only one tree does not morph — the element enters or exits through
    /// whatever presence animation its container declares.
    ///
    /// If the view has no [`key`](Self::key), the id becomes its key: shared
    /// elements ride the engine's one identity system (the scene-fragment
    /// cache, interaction state, and node transforms are all key-addressed).
    /// With the id doubling as the key on both sides, key-addressed state
    /// (scroll offsets, interaction springs) carries from the old element to
    /// the new — the standing key-continuity contract. Give the two views
    /// distinct explicit keys to share only the transition id.
    #[inline]
    pub fn transition_id(mut self, id: impl Into<Cow<'static, str>>) -> Self {
        let id = id.into();
        if self.key.is_none() {
            self.key = Some(id.clone());
        }
        self.transition_id = Some(id);
        self
    }

    /// Returns the view's shared-element transition id, if set.
    #[inline]
    pub fn get_transition_id(&self) -> Option<&str> {
        self.transition_id.as_deref()
    }

    /// Chooses how this endpoint's content behaves during a hero morph
    /// ([`TransitionContent`]). Only meaningful on a view that also carries a
    /// [`transition_id`](Self::transition_id). Defaults to
    /// [`CrossFade`](TransitionContent::CrossFade); pass
    /// [`Relayout`](TransitionContent::Relayout) to reflow the subtree at the
    /// interpolated box each frame (text-heavy heroes whose line count changes
    /// between endpoints). The two endpoints of one morph may differ — a
    /// relaid destination cross-fades against a frozen source.
    #[inline]
    pub fn transition_content(mut self, content: TransitionContent) -> Self {
        self.transition_content = content;
        self
    }

    /// Returns how this view's content morphs (defaults to
    /// [`CrossFade`](TransitionContent::CrossFade)).
    #[inline]
    pub fn get_transition_content(&self) -> TransitionContent {
        self.transition_content
    }

    /// A render- and layout-faithful deep copy that drops everything
    /// interactive.
    ///
    /// [`View`] is not [`Clone`] — its event handlers are boxed closures and
    /// its `user_data` is `Box<dyn Any>`, neither cloneable. This copies the
    /// fields that determine *layout and appearance* (style, text, children,
    /// animation, images, a11y, focus/keying) and drops the fields that carry
    /// *behaviour and identity into a live tree* (handlers, interactive style
    /// overrides, drag/pan configs, user-data registrations, the explicit
    /// hit-test opt-in). Each copied node gets a fresh [`id`](Self::id).
    ///
    /// This is exactly the shape a shared-element relayout scratch subtree
    /// needs: a standalone tree that lays out and renders identically to the
    /// destination hero but cannot leak interaction state or component
    /// registrations back into the live tree, because it carries none. The
    /// scratch tree is the isolation boundary — nothing to namespace away.
    pub(crate) fn clone_structural(&self) -> View {
        let mut view = View::new();
        view.key = self.key.clone();
        view.transition_id = self.transition_id.clone();
        view.transition_content = self.transition_content;
        view.style = self.style.clone();
        view.text_content = self.text_content.clone();
        view.a11y = self.a11y.clone();
        view.tab_index = self.tab_index;
        view.focus_group = self.focus_group.clone();
        view.focusable = self.focusable;
        view.ime_content = self.ime_content;
        view.animation = self.animation.clone();
        view.foreign_texture_id = self.foreign_texture_id;
        view.svg_image = self.svg_image.clone();
        view.raster_image = self.raster_image.clone();
        view.presence = self.presence.clone();
        view.children = self.children.iter().map(View::clone_structural).collect();
        view
    }

    /// Returns true if this view should be tracked for interactive states.
    ///
    /// A view is interactive if it has:
    /// - Interactive styles (hover_style, pressed_style, etc.), OR
    /// - Event handlers or drag configuration, OR
    /// - User data (e.g., tooltip/dropdown registrations that need hover tracking), OR
    /// - An explicit [`hit_testable`](Self::hit_testable) opt-in, OR
    /// - The [`interaction_group`](Self::interaction_group) mark, whose hover
    ///   its followers read.
    ///
    /// This decides hover tracking: a label inside a button hovers the button.
    /// It does not decide where a press or a click goes — those walk from the
    /// view under the pointer up to the one that handles them, so a view that
    /// is interactive only for hover never takes a click from its row.
    #[inline]
    pub fn is_interactive(&self) -> bool {
        self.interactive.is_some()
            || self.handlers.is_some()
            || self.user_data.is_some()
            || self.drag.is_some()
            || self.pan.is_some()
            || self.hit_testable
            || self.interaction_group
    }

    /// Marks this view as a hit-test target for the app's own interaction logic,
    /// without attaching any interactive style, handler, user data, or drag.
    ///
    /// A view participates in hit-test bubbling (so the hit-test layer's
    /// `interactive_key_at` can resolve to its key) only when
    /// [`is_interactive`](Self::is_interactive) is true.
    /// Use this when a keyed view drives its own interaction — e.g. a ripple
    /// surface fed through [`InteractionContext`](crate::layout::InteractionContext)
    /// — instead of the no-op `hover_style(StyleOverride::new())` that would
    /// otherwise be needed to flip that flag.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new().key("card").hit_testable() // clicks here resolve to "card"
    /// ```
    #[inline]
    pub fn hit_testable(mut self) -> Self {
        self.hit_testable = true;
        self
    }

    /// Drives this view's style from scroll position instead of time.
    ///
    /// The tree evaluates the timeline once per frame after layout and
    /// interpolates the view's [`scroll_keyframes`](Self::scroll_keyframes)
    /// by the result; no rebuild runs while the page scrolls. The progress
    /// is also readable through
    /// [`InteractionContext::scroll_progress`](crate::layout::InteractionContext::scroll_progress)
    /// by this view's key, for chrome such as a dot navigation that mirrors
    /// page progress.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // A hero that recedes and blurs over the first quarter of the page.
    /// View::new()
    ///     .raster_image(hero)
    ///     .scroll_timeline(ScrollTimeline::scroll().source(ScrollSource::Root).range(0.0, 0.25))
    ///     .scroll_style(StyleOverride::new().subtree_scale(0.85))
    /// ```
    pub fn scroll_timeline(mut self, timeline: ScrollTimeline) -> Self {
        self.scroll_timeline = Some(Box::new(timeline));
        self
    }

    /// Style stops interpolated by this view's scroll progress; see
    /// [`ScrollKeyframes`] for the interpolation rule. Without a
    /// [`scroll_timeline`](Self::scroll_timeline) the stops follow the nearest
    /// scroll ancestor's vertical progress.
    pub fn scroll_keyframes(
        mut self,
        frames: impl IntoIterator<Item = (f32, StyleOverride)>,
    ) -> Self {
        self.scroll_keyframes = Some(Box::new(ScrollKeyframes::new(frames)));
        self
    }

    /// Two-stop sugar for [`scroll_keyframes`](Self::scroll_keyframes): the
    /// built style at progress 0, `at_end` at progress 1.
    pub fn scroll_style(mut self, at_end: StyleOverride) -> Self {
        self.scroll_keyframes = Some(Box::new(ScrollKeyframes::to(at_end)));
        self
    }

    /// True when the tree must evaluate scroll progress for this view.
    #[inline]
    pub(crate) fn has_scroll_timeline(&self) -> bool {
        self.scroll_timeline.is_some() || self.scroll_keyframes.is_some()
    }

    /// Returns true if this view has a scroll handler.
    ///
    /// This is used for scroll event bubbling - when a scroll event lands on
    /// a child view, it bubbles up to the nearest scrollable ancestor.
    #[inline]
    pub fn has_scroll_handler(&self) -> bool {
        self.handlers
            .as_ref()
            .is_some_and(|h| h.on_scroll.is_some())
    }

    /// Returns true if this view has a magnify (pinch-to-zoom) handler.
    ///
    /// This is used for magnify event bubbling - when a pinch gesture lands on
    /// a child view, it bubbles up to the nearest ancestor with a magnify handler.
    #[inline]
    pub fn has_magnify_handler(&self) -> bool {
        self.handlers
            .as_ref()
            .is_some_and(|h| h.on_magnify.is_some())
    }

    // === Text Content Methods ===

    #[inline]
    fn text_content_mut(&mut self) -> &mut TextContent {
        self.text_content
            .get_or_insert_with(|| Box::new(TextContent::default()))
    }

    #[inline]
    pub(crate) fn a11y_mut(&mut self) -> &mut AccessibilityAttrs {
        self.a11y
            .get_or_insert_with(|| Box::new(AccessibilityAttrs::new()))
    }

    /// Sets text content for this View.
    ///
    /// The View's intrinsic size will be computed based on text
    /// dimensions during layout when using [`ViewTree::compute_layout_with_text`].
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Click me")
    ///     .font_size(16.0)
    ///     .text_color(Color::WHITE)
    /// ```
    #[inline]
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text_content = Some(Box::new(TextContent::new(text)));
        self
    }

    /// Sets rich text content composed of styled spans on this View.
    ///
    /// Flattens `rich` into [`TextContent::text`] and [`TextContent::spans`],
    /// preserving any text metrics, alignment, overflow, or edit state already
    /// set on the View.
    #[inline]
    pub fn rich_text(mut self, rich: RichText) -> Self {
        let (text, spans) = rich.into_text_and_spans();
        let tc = self.text_content_mut();
        tc.text = text;
        tc.spans = spans;
        self
    }

    /// Sets per-range style overrides over UTF-8 byte ranges of this View's
    /// text.
    ///
    /// Use this for syntax highlighting, mentions, search highlights, or inline
    /// rich formatting in both static labels and editable text fields (alongside
    /// [`text_edit_info`](Self::text_edit_info)).
    #[inline]
    pub fn text_spans(mut self, spans: impl IntoIterator<Item = StyledSpan>) -> Self {
        let tc = self.text_content_mut();
        tc.spans = spans.into_iter().collect();
        self
    }

    /// Sets the text's role in the type ramp.
    ///
    /// Size, line height, weight and letter spacing come from the tier,
    /// resolved against the view tree's [`DesignTokens`](crate::DesignTokens)
    /// at layout, so a theme or density change restyles the text without a
    /// rebuild. Text without a tier is [`TextTier::Body`](crate::TextTier::Body).
    /// Metrics set before this call are dropped; set them after it to
    /// override the tier.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Settings")
    ///     .text_tier(TextTier::Title)
    /// ```
    #[inline]
    pub fn text_tier(mut self, tier: crate::api::design::TextTier) -> Self {
        let tc = self.text_content_mut();
        *tc = std::mem::take(tc).tier(tier);
        self
    }

    /// Sets the font size in logical pixels, keeping the tier.
    ///
    /// Line height follows at the tier's leading ratio; a line height set
    /// before this call is dropped. Prefer [`text_tier`](Self::text_tier):
    /// a size is the override, for the value the ramp has no tier for.
    /// If no text content exists, creates one with an empty string.
    ///
    /// A size below zero, an infinite one, or one that is not a number
    /// counts as zero, and text of no size draws nothing and takes no width.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Large text")
    ///     .font_size(24.0)
    /// ```
    #[inline]
    pub fn font_size(mut self, size: f32) -> Self {
        let tc = self.text_content_mut();
        *tc = std::mem::take(tc).font_size(size);
        self
    }

    /// Sets the line height in logical pixels.
    ///
    /// Use this to override the tier's leading.
    /// If no text content exists, creates one with an empty string.
    ///
    /// A height below zero, an infinite one, or one that is not a number
    /// counts as zero: the text draws about its line and takes no height.
    #[inline]
    pub fn line_height(mut self, height: f32) -> Self {
        let tc = self.text_content_mut();
        *tc = std::mem::take(tc).line_height(height);
        self
    }

    /// Sets the font family name.
    ///
    /// The name is passed to cosmic-text's fontdb for lookup. If the font is
    /// not found, the system default font is used as a fallback.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Hello")
    ///     .font_family("Inter")
    /// ```
    #[inline]
    pub fn font_family(mut self, family: impl Into<String>) -> Self {
        let tc = self.text_content_mut();
        tc.font_family = Some(family.into());
        self
    }

    /// Sets the letter spacing (tracking) in logical pixels.
    ///
    /// Positive values spread characters apart, negative values tighten them.
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("HEADING")
    ///     .font_size(24.0)
    ///     .letter_spacing(1.5)  // Loose tracking for headings
    /// ```
    #[inline]
    pub fn letter_spacing(mut self, spacing: f32) -> Self {
        let tc = self.text_content_mut();
        *tc = std::mem::take(tc).letter_spacing(spacing);
        self
    }

    /// Sets the font weight for this view's text content.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Bold heading")
    ///     .text_weight(FontWeight::Bold)
    /// ```
    #[inline]
    pub fn text_weight(mut self, weight: FontWeight) -> Self {
        let tc = self.text_content_mut();
        *tc = std::mem::take(tc).weight(weight);
        self
    }

    /// Sets the font weight to bold (700).
    ///
    /// Shorthand for `.text_weight(FontWeight::Bold)`.
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Important")
    ///     .text_bold()
    /// ```
    #[inline]
    pub fn text_bold(self) -> Self {
        self.text_weight(FontWeight::Bold)
    }

    /// Sets the font style for this view's text content.
    ///
    /// Uses cosmic-text to resolve the actual italic/oblique typeface from
    /// the font family, providing true italic letterforms (not geometric skew).
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Emphasized text")
    ///     .text_style(FontStyle::Italic)
    /// ```
    #[inline]
    pub fn text_style(mut self, style: FontStyle) -> Self {
        let tc = self.text_content_mut();
        tc.style = Some(style);
        self
    }

    /// Sets the font style to italic.
    ///
    /// Shorthand for `.text_style(FontStyle::Italic)`.
    /// Resolves the actual italic typeface from the font family via cosmic-text,
    /// providing true italic letterforms (e.g., different 'a', 'g' shapes).
    ///
    /// For geometric skew (faux italic), use the `TextTransform::italic()` API instead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Italic text")
    ///     .text_italic()
    /// ```
    #[inline]
    pub fn text_italic(mut self) -> Self {
        let tc = self.text_content_mut();
        tc.style = Some(FontStyle::Italic);
        self
    }

    /// Enables resolution-independent SDF rendering for this view's text.
    ///
    /// When enabled, glyphs are rendered from a Multi-channel Signed Distance
    /// Field (MTSDF) atlas and stay sharp at any size. Each glyph is cached
    /// once regardless of size, so this is the right choice for:
    ///
    /// - **Animated font sizes** — a pulsing label rasterizes a fresh bitmap
    ///   set per unique size without this flag, eventually churning the
    ///   raster atlas; with it, every size reuses the same distance field
    /// - **Zoom features** for accessibility
    /// - **Headlines** that appear at many sizes across the app
    ///
    /// Leave it off (the default) for static body text: the raster atlas is
    /// more memory-efficient (~1 MB vs ~16 MB for the SDF atlas) and slightly
    /// crisper at small fixed sizes it was rasterized for.
    ///
    /// # Interactions
    ///
    /// - **Vibrant text wins.** Backdrop-adaptive (vibrant) text has no SDF
    ///   variant; text that is both vibrant and scalable renders through the
    ///   vibrant raster pipeline and this flag is ignored.
    /// - **Shadows and outlines stay scalable.** A styled scalable label
    ///   draws its shadow (hard or blurred) and outline from the same
    ///   distance field as its fill, so they stay sharp as it scales.
    ///
    /// # Feature Requirement
    ///
    /// Requires the `text-sdf` feature. Without it (or when SDF resources are
    /// unavailable at runtime) this method still compiles and the text
    /// gracefully falls back to raster rendering.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Pulsing headline")
    ///     .text_size(animated_size.get())
    ///     .text_scalable()
    /// ```
    #[inline]
    pub fn text_scalable(mut self) -> Self {
        let tc = self.text_content_mut();
        tc.scalable = true;
        self
    }

    /// Sets OpenType font features for this view's text content.
    ///
    /// Features are applied during text shaping. The font must support
    /// the requested features for them to have any visible effect.
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::FontFeatures;
    ///
    /// View::new()
    ///     .text("0123456789")
    ///     .font_features(FontFeatures::new().tabular_figures().slashed_zero())
    /// ```
    #[inline]
    pub fn font_features(mut self, features: FontFeatures) -> Self {
        let tc = self.text_content_mut();
        tc.font_features = Some(features);
        self
    }

    /// Sets text editing decorations (caret, selection).
    ///
    /// The compositor computes geometry from the shaped text buffer.
    /// Requires `.text()` to have been called first.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{View, TextEditInfo, CaretInfo, Color};
    ///
    /// View::new()
    ///     .text("hello world")
    ///     .text_edit_info(Some(TextEditInfo {
    ///         caret: Some(CaretInfo {
    ///             byte_offset: 5,
    ///             color: Color::WHITE,
    ///             width: 2.0,
    ///             corner_radius: 1.0,
    ///             height_padding: 2.0,
    ///         }),
    ///         selection: None,
    ///     }))
    /// ```
    #[inline]
    pub fn text_edit_info(mut self, info: Option<crate::api::text_content::TextEditInfo>) -> Self {
        let tc = self.text_content_mut();
        tc.edit_info = info;
        self
    }

    /// Sets the text color.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Warning!")
    ///     .text_color(Color::linear_rgb(1.0, 0.0, 0.0))
    /// ```
    #[inline]
    pub fn text_color(mut self, color: Color) -> Self {
        let tc = self.text_content_mut();
        tc.color = Some(color);
        self
    }

    /// Sets horizontal text alignment within the View.
    ///
    /// If no text content exists, creates one with an empty string.
    #[inline]
    pub fn text_align(mut self, align: TextAlign) -> Self {
        let tc = self.text_content_mut();
        tc.align = align;
        self
    }

    /// Sets vertical text alignment within the View.
    ///
    /// If no text content exists, creates one with an empty string.
    #[inline]
    pub fn text_valign(mut self, valign: TextValign) -> Self {
        let tc = self.text_content_mut();
        tc.valign = valign;
        self
    }

    /// Centers text horizontally and vertically within the View.
    ///
    /// Shorthand for `.text_align(TextAlign::Center).text_valign(TextValign::Center)`.
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Centered")
    ///     .text_centered()
    /// ```
    #[inline]
    pub fn text_centered(mut self) -> Self {
        let tc = self.text_content_mut();
        tc.align = TextAlign::Center;
        tc.valign = TextValign::Center;
        self
    }

    /// Sets the text overflow behavior.
    ///
    /// Controls what happens when text is wider than the View's bounds.
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("This text might be truncated...")
    ///     .text_overflow(TextOverflow::Ellipsis)
    /// ```
    #[inline]
    pub fn text_overflow(mut self, overflow: TextOverflow) -> Self {
        let tc = self.text_content_mut();
        tc.overflow = overflow;
        self
    }

    /// Wraps the text onto as many lines as its width needs — the default,
    /// restated after a [`truncate`](Self::truncate).
    ///
    /// If no text content exists, creates one with an empty string.
    #[inline]
    pub fn wrap(mut self) -> Self {
        let tc = self.text_content_mut();
        tc.overflow = TextOverflow::Wrap { max_lines: None };
        self
    }

    /// Wraps the text onto at most `lines` lines, truncating the last with
    /// an ellipsis.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("This is a long paragraph that will wrap to multiple lines...")
    ///     .max_lines(3)
    /// ```
    #[inline]
    pub fn max_lines(mut self, lines: u32) -> Self {
        let tc = self.text_content_mut();
        tc.overflow = TextOverflow::Wrap {
            max_lines: Some(lines),
        };
        self
    }

    /// Keeps the text on one line, truncated with an ellipsis where it
    /// overflows its width: the mode for chrome in a constrained row — a
    /// tab, a table cell, a menu item. Shorthand for
    /// `.text_overflow(TextOverflow::Ellipsis)`.
    ///
    /// If no text content exists, creates one with an empty string.
    #[inline]
    pub fn truncate(mut self) -> Self {
        let tc = self.text_content_mut();
        tc.overflow = TextOverflow::Ellipsis;
        self
    }

    /// Returns a reference to the text content, if any.
    #[inline]
    pub fn text_content(&self) -> Option<&TextContent> {
        self.text_content.as_deref()
    }

    // === Text Styling Methods ===

    /// Adds a hard drop shadow to the text.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Shadowed Text")
    ///     .text_shadow(Color::BLACK.with_alpha(0.6), [2.0, 2.0])
    /// ```
    #[inline]
    pub fn text_shadow(mut self, color: Color, offset: [f32; 2]) -> Self {
        let tc = self.text_content_mut();
        tc.shadow = Some(TextShadow::new(color, offset));
        self
    }

    /// Adds a blurred drop shadow to the text.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Soft Shadow")
    ///     .text_blur_shadow(Color::BLACK.with_alpha(0.4), [3.0, 3.0], 4.0)
    /// ```
    #[inline]
    pub fn text_blur_shadow(mut self, color: Color, offset: [f32; 2], blur: f32) -> Self {
        let tc = self.text_content_mut();
        tc.shadow = Some(TextShadow::new(color, offset).blur(blur));
        self
    }

    /// Adds an outline/stroke to the text.
    ///
    /// The outline grows outward from the glyph edge and renders under the
    /// fill; to match CSS `-webkit-text-stroke` (a centered stroke), use half
    /// the CSS width.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Outlined Text")
    ///     .text_outline(Color::BLACK, 1.5)
    /// ```
    #[inline]
    pub fn text_outline(mut self, color: Color, width: f32) -> Self {
        let tc = self.text_content_mut();
        tc.outline = Some(TextOutline::new(color, width));
        self
    }

    /// Makes the text backdrop-adaptive with a custom [`VibrantTextConfig`]:
    /// its color is chosen per pixel from the luminance behind it.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Overlay")
    ///     .text_vibrant(VibrantTextConfig::with_colors(
    ///         [0.9, 0.95, 1.0, 1.0],
    ///         [0.05, 0.1, 0.15, 1.0],
    ///     ))
    /// ```
    #[inline]
    pub fn text_vibrant(mut self, config: VibrantTextConfig) -> Self {
        let tc = self.text_content_mut();
        tc.vibrant = Some(config);
        self
    }

    /// Makes the text backdrop-adaptive with the default palette: white over
    /// dark backdrops, near-black over light ones.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Menu Item")
    ///     .text_vibrant_auto()
    /// ```
    #[inline]
    pub fn text_vibrant_auto(self) -> Self {
        self.text_vibrant(VibrantTextConfig::default())
    }

    // === Accessibility Methods ===
    //
    // Declaring semantics is plain data and always available; the `a11y`
    // feature gates only the AccessKit backend that consumes it.

    /// Sets full accessibility attributes for this view.
    #[inline]
    pub fn accessibility(mut self, attrs: AccessibilityAttrs) -> Self {
        self.a11y = Some(Box::new(attrs));
        self
    }

    /// Sets the accessible label (name) for screen readers.
    ///
    /// This is the primary text that assistive technologies will announce.
    #[inline]
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.a11y_mut().label = Some(label.into());
        self
    }

    /// Sets the accessible description for additional context.
    #[inline]
    pub fn a11y_description(mut self, desc: impl Into<String>) -> Self {
        self.a11y_mut().description = Some(desc.into());
        self
    }

    /// Sets the semantic role for accessibility.
    #[inline]
    pub fn role(mut self, role: Role) -> Self {
        self.a11y_mut().role = role;
        self
    }

    /// Marks this view as disabled for accessibility.
    #[inline]
    pub fn a11y_disabled(mut self, disabled: bool) -> Self {
        self.a11y_mut().disabled = disabled;
        self
    }

    /// Hides this view from the accessibility tree.
    ///
    /// Use for decorative elements that don't convey meaningful information.
    #[inline]
    pub fn a11y_hidden(mut self, hidden: bool) -> Self {
        self.a11y_mut().hidden = hidden;
        self
    }

    /// Reports whether this view's controlled section is currently shown
    /// (maps to AccessKit's expanded property and `aria-expanded` on web).
    ///
    /// Use on disclosure triangles, collapsible group headers, and menu
    /// triggers so assistive technologies announce "expanded" or
    /// "collapsed" alongside the label.
    #[inline]
    pub fn a11y_expanded(mut self, expanded: bool) -> Self {
        self.a11y_mut().expanded = Some(expanded);
        self
    }

    /// Reports whether this control is checked (maps to AccessKit's toggled
    /// property and `aria-checked` on web).
    ///
    /// Use on checkboxes, toggles and checkable menu items, so assistive
    /// technologies announce the state alongside the label.
    #[inline]
    pub fn a11y_checked(mut self, checked: bool) -> Self {
        self.a11y_mut().checked = Some(checked);
        self
    }

    /// Reports whether this control is selected (maps to AccessKit's selected
    /// property and `aria-selected` on web).
    ///
    /// Use on tabs, list rows, tree items and option rows — the one of a set
    /// that is current, as distinct from a checkbox's independent state.
    #[inline]
    pub fn a11y_selected(mut self, selected: bool) -> Self {
        self.a11y_mut().selected = Some(selected);
        self
    }

    /// Reports the value this control holds: a field's text, a slider's
    /// position, a select's chosen option.
    ///
    /// A screen reader reads it after the label, so it is what tells the
    /// reader what the control currently says. An editable view — one with an
    /// [`on_ime`](Self::on_ime) handler — also has this value replaced when
    /// assistive technology sets a new one.
    #[inline]
    pub fn a11y_value(mut self, value: impl Into<String>) -> Self {
        self.a11y_mut().value = Some(value.into());
        self
    }

    /// Reports where a numeric control stands and the range it moves in: a
    /// slider's position, a progress bar's completion, a spin button's number.
    ///
    /// Both travel together — a position without its range cannot be
    /// announced as a proportion, and a range without a position reads as
    /// indeterminate. This is what platforms read from a slider or a progress
    /// bar; [`a11y_value`](Self::a11y_value) is for controls whose value is
    /// text.
    #[inline]
    pub fn a11y_number(mut self, value: f64, range: std::ops::RangeInclusive<f64>) -> Self {
        let a11y = self.a11y_mut();
        a11y.numeric_value = Some(value);
        a11y.value_min = Some(*range.start());
        a11y.value_max = Some(*range.end());
        self
    }

    /// Reports how many items a list holds, so a screen reader can announce
    /// a row as "3 of 40" rather than merely "3".
    ///
    /// Belongs on the list, and on each of its items through
    /// [`a11y_in_set`](Self::a11y_in_set): AccessKit reads the total from the
    /// nearest ancestor that declares one, ARIA reads it from the item.
    #[inline]
    pub fn a11y_set_size(mut self, size: usize) -> Self {
        self.a11y_mut().set_size = Some(size);
        self
    }

    /// Reports where an item stands within a set of `total`, counted from
    /// zero and announced from one.
    ///
    /// Both travel together for the same reason a number carries its range.
    /// State it rather than leaving it to be counted: a virtual list publishes
    /// only the rows on screen, and the first of those is rarely the first of
    /// the set.
    #[inline]
    pub fn a11y_in_set(mut self, position: usize, total: usize) -> Self {
        let a11y = self.a11y_mut();
        a11y.position_in_set = Some(position);
        a11y.set_size = Some(total);
        self
    }

    /// Reports the scroll position of the view keyed `key`, along `axis` — a
    /// scrollbar saying where its container stands.
    ///
    /// Resolved when the tree is published, against the live scroll offsets,
    /// so the number is where the content is now and not where it was when the
    /// bar was last built. Pair it with
    /// [`a11y_number`](Self::a11y_number) or the range alone: the position
    /// comes from here, the range from the content and viewport sizes.
    #[inline]
    pub fn a11y_scroll_position(
        mut self,
        key: impl Into<String>,
        axis: crate::a11y::ScrollAxis,
    ) -> Self {
        self.a11y_mut().scroll_position = Some(crate::a11y::ScrollPositionSource {
            key: key.into(),
            axis,
        });
        self
    }

    /// Reports which way a sortable column is currently sorted.
    ///
    /// A column that can be sorted but is not carries no direction — the
    /// absence is what says "sortable, unsorted".
    #[inline]
    pub fn a11y_sort_direction(mut self, direction: crate::a11y::SortDirection) -> Self {
        self.a11y_mut().sort_direction = Some(direction);
        self
    }

    /// Reports that an editable view takes line breaks, so a screen reader
    /// navigates it by line.
    ///
    /// Derived from an [`ime_content`](Self::ime_content) declaration that
    /// accepts them; set it directly on a view that takes no IME declaration,
    /// such as a disabled field that still reads as multiline.
    #[inline]
    pub fn a11y_multiline(mut self, multiline: bool) -> Self {
        self.a11y_mut().multiline = multiline;
        self
    }

    /// Sets the placeholder a screen reader announces while an editable view
    /// is empty.
    #[inline]
    pub fn a11y_placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.a11y_mut().placeholder = Some(placeholder.into());
        self
    }

    /// Declares what opens when this control is activated — a menu button or
    /// a select trigger opens a [`Menu`](crate::a11y::HasPopup::Menu).
    ///
    /// Maps to AccessKit's has-popup property and `aria-haspopup` on web.
    /// Without it a screen reader announces a menu button as a plain button,
    /// so a reader cannot tell an action from a list of choices.
    #[inline]
    pub fn a11y_has_popup(mut self, popup: crate::a11y::HasPopup) -> Self {
        self.a11y_mut().has_popup = Some(popup);
        self
    }

    /// Reports the keyboard shortcut that performs this control's action, so
    /// assistive technologies can announce it with the label.
    #[inline]
    pub fn a11y_keyboard_shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.a11y_mut().keyboard_shortcut = Some(shortcut.into());
        self
    }

    /// Names this control by the text of the view keyed `caption_key` — the
    /// caption of a form field naming the input beneath it.
    ///
    /// The caption keeps its text and the control keeps none: assistive
    /// technology follows the relation, so editing the caption renames the
    /// control with it. Use it wherever the name a reader needs is already on
    /// screen; [`label`](Self::label) is for a name that is not.
    ///
    /// The relation lands on whichever view carries the accessible role —
    /// this one if it has a role of its own, otherwise the first view within
    /// it that does. A composed widget is often a plain container around its
    /// control (a text input packed with its validation message), and a name
    /// on the container is a name the control does not have.
    ///
    /// The caption replaces whatever name the control gave itself, in either
    /// order of declaration: assistive technology takes a node's own label
    /// first and never follows the relation, so the bridge drops the label
    /// when it publishes the relation. A [`label`](Self::label) is still worth
    /// setting as the fallback.
    ///
    /// The key must belong to the same tree; an overlay layer names its own
    /// captions. A key that resolves to nothing is dropped when publishing,
    /// and the control keeps the name it gave itself.
    #[inline]
    pub fn a11y_labelled_by(mut self, caption_key: impl Into<String>) -> Self {
        let key = caption_key.into();
        if !self.name_role_bearing(&key) {
            self.a11y_mut().labelled_by = Some(key);
        }
        self
    }

    /// Records `caption_key` on the first view carrying a role — depth first,
    /// this view before its children, skipping what is hidden from the
    /// accessibility tree since nothing there is published. Reports whether
    /// one was found.
    fn name_role_bearing(&mut self, caption_key: &str) -> bool {
        if let Some(a11y) = self.a11y.as_deref_mut() {
            if a11y.hidden {
                return false;
            }
            if a11y.role != Role::GenericContainer {
                a11y.labelled_by = Some(caption_key.to_owned());
                return true;
            }
        }
        self.children
            .iter_mut()
            .any(|child| child.name_role_bearing(caption_key))
    }

    /// Sets live-region behavior, so assistive technologies announce changes
    /// to this view's content (maps to AccessKit's live property and
    /// `aria-live` on web).
    ///
    /// Use [`Live::Polite`] for status updates that can wait for a pause
    /// (toasts, progress) and [`Live::Assertive`] for updates the user must
    /// hear immediately (errors).
    #[inline]
    pub fn live(mut self, live: Live) -> Self {
        self.a11y_mut().live = live;
        self
    }

    /// Returns a reference to the accessibility attributes.
    #[inline]
    pub fn a11y(&self) -> &AccessibilityAttrs {
        static DEFAULT_A11Y: AccessibilityAttrs = AccessibilityAttrs::new();
        self.a11y.as_deref().unwrap_or(&DEFAULT_A11Y)
    }

    // === Event Handlers ===

    /// Registers a click handler.
    ///
    /// The handler takes no arguments and the event is always consumed.
    /// For access to the [`PointerEvent`], use [`on_click_event`](Self::on_click_event).
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_click(|| println!("Clicked!"))
    /// ```
    #[inline]
    pub fn on_click<F: Fn() + 'static>(self, handler: F) -> Self {
        self.on_click_event(move |_| {
            handler();
            EventResult::Consume
        })
    }

    /// Registers a click handler with access to the [`PointerEvent`].
    ///
    /// Click events fire when a primary-button press this view owns is released
    /// inside it, and when a descendant's click propagates to it. The handler
    /// receives position, button, click count, and modifier information.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_click_event(|e| {
    ///         println!("Clicked at ({}, {})", e.x, e.y);
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn on_click_event<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_click = Some(Box::new(handler));
        self
    }

    /// Registers a double-click handler.
    ///
    /// Fires when `click_count >= 2`. Useful for resetting values to defaults
    /// or selecting entire words/lines.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_double_click(|e| {
    ///         knob_value.set(default_value);  // Reset to default
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn on_double_click<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_double_click = Some(Box::new(handler));
        self
    }

    /// Registers a context menu handler.
    ///
    /// Fires on right-click or Ctrl+click on macOS. Position is included
    /// for menu placement.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_context_menu(|e| {
    ///         show_context_menu(e.x, e.y);
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn on_context_menu<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_context_menu = Some(Box::new(handler));
        self
    }

    /// Registers a pointer down handler.
    ///
    /// Returning anything but `Propagate` makes this view the press's owner, so
    /// the release and the click stay with it — a text field consumes its
    /// press so a click never reaches the row around it. Return
    /// `EventResult::ConsumeAndCapture` to capture all future pointer events to
    /// this view (for drag operations).
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_pointer_down(|_| {
    ///         dragging.set(true);
    ///         EventResult::ConsumeAndCapture
    ///     })
    /// ```
    #[inline]
    pub fn on_pointer_down<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_pointer_down = Some(Box::new(handler));
        self
    }

    /// Registers a pointer up handler.
    ///
    /// Return `EventResult::Release` to release pointer capture.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_pointer_up(|_| {
    ///         dragging.set(false);
    ///         EventResult::Release
    ///     })
    /// ```
    #[inline]
    pub fn on_pointer_up<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_pointer_up = Some(Box::new(handler));
        self
    }

    /// Registers a pointer move handler.
    ///
    /// When pointer is captured, this handler receives events even when
    /// the pointer is outside the view's bounds.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_pointer_move(|e| {
    ///         if dragging.get() {
    ///             value.update(|v| *v += e.y * 0.01);
    ///         }
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn on_pointer_move<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_pointer_move = Some(Box::new(handler));
        self
    }

    /// Registers a mouse enter handler.
    ///
    /// Fires when the pointer enters this view or any descendant from outside
    /// it; moving between its children does not fire it again. Position is the
    /// entry point, useful for directional effects.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_mouse_enter(|e| {
    ///         hovered.set(true);
    ///         light_direction.set((e.x, e.y));
    ///         EventResult::Propagate
    ///     })
    /// ```
    #[inline]
    pub fn on_mouse_enter<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_mouse_enter = Some(Box::new(handler));
        self
    }

    /// Registers a mouse leave handler.
    ///
    /// Fires when the pointer leaves this view and all of its descendants.
    /// Position is the exit point.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_mouse_leave(|_| {
    ///         hovered.set(false);
    ///         EventResult::Propagate
    ///     })
    /// ```
    #[inline]
    pub fn on_mouse_leave<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_mouse_leave = Some(Box::new(handler));
        self
    }

    /// Registers a scroll handler.
    ///
    /// Receives scroll/wheel events with delta information.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_scroll(|e| {
    ///         scroll_offset.update(|v| *v = (*v + e.delta_y).max(0.0));
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn on_scroll<F: Fn(&ScrollEvent) -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_scroll = Some(Box::new(handler));
        self
    }

    /// Registers a magnify (pinch-to-zoom) handler.
    ///
    /// Receives trackpad pinch gesture events with incremental scale deltas.
    /// The handler bubbles up to the nearest ancestor, similar to scroll events.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let zoom = Signal::new(1.0_f32);
    ///
    /// View::new()
    ///     .on_magnify({
    ///         let z = zoom.clone();
    ///         move |e| {
    ///             z.update(|v| *v = (*v * (1.0 + e.delta)).clamp(0.1, 10.0));
    ///             EventResult::Consume
    ///         }
    ///     })
    /// ```
    #[inline]
    pub fn on_magnify<F: Fn(&MagnifyEvent) -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_magnify = Some(Box::new(handler));
        self
    }

    /// Registers an event filter that runs before any handler on this view.
    ///
    /// The filter receives every event dispatched to this view. If it returns
    /// [`FilterResult::Consume`], the corresponding handler is skipped entirely.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Intercept Cmd+scroll for zoom, let other scroll events through
    /// View::new()
    ///     .event_filter(|event| {
    ///         if let Event::Scroll(e) = event {
    ///             if e.modifiers.meta {
    ///                 return FilterResult::Consume;
    ///             }
    ///         }
    ///         FilterResult::Pass
    ///     })
    ///     .on_scroll(|e| { /* only fires for non-Cmd scroll */ })
    /// ```
    #[inline]
    pub fn event_filter<F: for<'a> Fn(&Event<'a>) -> FilterResult + 'static>(
        mut self,
        filter: F,
    ) -> Self {
        self.ensure_handlers().event_filter = Some(Box::new(filter));
        self
    }

    /// Registers a focus gained handler.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_focus(|| {
    ///         focused.set(true);
    ///         EventResult::Propagate
    ///     })
    /// ```
    #[inline]
    pub fn on_focus<F: Fn() -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_focus = Some(Box::new(handler));
        self
    }

    /// Registers a focus lost handler.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_blur(|| {
    ///         focused.set(false);
    ///         EventResult::Propagate
    ///     })
    /// ```
    #[inline]
    pub fn on_blur<F: Fn() -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_blur = Some(Box::new(handler));
        self
    }

    /// Registers a key down handler.
    ///
    /// Receives keys, and typed characters, while this view or a descendant is
    /// focused and nothing nearer the focus consumed them. Return `Propagate`
    /// for a key this view gives no meaning, so its ancestors and the app get
    /// it.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::Key;
    ///
    /// View::new()
    ///     .on_key_down(|e| {
    ///         if let Some(Key::Escape) = e.key() {
    ///             close_dialog();
    ///             return EventResult::Consume;
    ///         }
    ///         EventResult::Propagate
    ///     })
    /// ```
    #[inline]
    pub fn on_key_down<F: Fn(&KeyEvent) -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_key_down = Some(Box::new(handler));
        self
    }

    /// Registers a key up handler.
    ///
    /// Receives releases while this view or a descendant is focused and nothing
    /// nearer the focus consumed them.
    #[inline]
    pub fn on_key_up<F: Fn(&KeyEvent) -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_key_up = Some(Box::new(handler));
        self
    }

    /// Registers an IME event handler.
    ///
    /// IME (Input Method Editor) events are used for international text input,
    /// particularly for languages like Japanese, Chinese, and Korean that
    /// require composition before final text is committed.
    ///
    /// Only receives events when this view is focused. The handler receives
    /// [`ImeEvent`] variants for the different stages of IME composition.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{View, ImeEvent, EventResult};
    ///
    /// View::new()
    ///     .on_ime(|event| {
    ///         match event {
    ///             ImeEvent::Enabled => {
    ///                 println!("IME activated");
    ///             }
    ///             ImeEvent::Preedit { text, cursor } => {
    ///                 // Display composition preview with underline
    ///                 preedit.set(text.clone());
    ///             }
    ///             ImeEvent::Commit(text) => {
    ///                 // Insert final text into buffer
    ///                 buffer.push_str(text);
    ///             }
    ///             ImeEvent::Disabled => {
    ///                 // Clear any composition state
    ///                 preedit.set(String::new());
    ///             }
    ///         }
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn on_ime<F: Fn(&ImeEvent) -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_ime = Some(Box::new(handler));
        // The handler is the channel platform text edits and a screen
        // reader's SetValue arrive on, so having one is what makes the view
        // editable — there is no second way to say it, and no way for the two
        // to disagree.
        self.a11y_mut().editable = true;
        self
    }

    /// Returns a reference to the event handlers, if any.
    #[inline]
    pub fn handlers(&self) -> Option<&EventHandlers> {
        self.handlers.as_deref()
    }

    /// Returns a mutable reference to the event handlers, if any.
    ///
    /// Pairs with [`handlers()`](Self::handlers) to enable higher-level
    /// widget wrappers (e.g. gesture primitives that compose on top of an
    /// already-configured view) to capture, chain, or replace the existing
    /// pointer / key / focus handlers instead of only being able to set
    /// new ones.
    #[inline]
    pub fn handlers_mut(&mut self) -> Option<&mut EventHandlers> {
        self.handlers.as_deref_mut()
    }

    /// Ensures the handlers struct exists and returns a mutable reference.
    fn ensure_handlers(&mut self) -> &mut EventHandlers {
        self.handlers.get_or_insert_with(Box::default)
    }

    // === Interactive Styles ===

    /// Sets the style to apply when the view is hovered.
    ///
    /// The hover style is interpolated based on the current animation progress.
    /// ViewTree tracks hover state automatically based on pointer position.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .style(Style::new().background(Color::hex(0x3B82F6)))
    ///     .hover_style(StyleOverride::new()
    ///         .background(Color::hex(0x60A5FA)))
    ///     .transition(Transition::SNAPPY)
    /// ```
    #[inline]
    pub fn hover_style(mut self, style: StyleOverride) -> Self {
        self.ensure_interactive().hover = Some(style);
        self
    }

    /// Sets the style to apply when the view has keyboard focus.
    ///
    /// Focus styles typically include an outline (focus ring) for accessibility.
    /// ViewTree tracks focus state, and the style applies only to focus that
    /// arrived by keyboard, as CSS `:focus-visible` does: a click focuses a
    /// view without ringing it.
    ///
    /// The style follows the view's own focus. A part of a larger control (a
    /// checkbox's box, when the whole row takes Tab) never has focus itself:
    /// have it [`follow_group`](Self::follow_group) instead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .focused_style(StyleOverride::new()
    ///         .outline(2.0, Color::hex(0x93C5FD)))
    /// ```
    #[inline]
    pub fn focused_style(mut self, style: StyleOverride) -> Self {
        self.ensure_interactive().focused = Some(style);
        self
    }

    /// Sets the style to apply when the view is selected.
    ///
    /// Selection state is managed via `ViewTree::set_selected()`.
    /// Common for list items, toggles, and other selectable elements.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .selected_style(StyleOverride::new()
    ///         .background(Color::hex(0xDBEAFE)))
    /// ```
    #[inline]
    pub fn selected_style(mut self, style: StyleOverride) -> Self {
        self.ensure_interactive().selected = Some(style);
        self
    }

    /// Sets the style to apply when the view is being pressed.
    ///
    /// Pressed state is tracked automatically from pointer down to pointer up.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .pressed_style(StyleOverride::new()
    ///         .background(Color::hex(0x2563EB))
    ///         .scale(0.98))
    ///     .pressed_transition(Transition::INSTANT)  // Immediate feedback
    /// ```
    #[inline]
    pub fn pressed_style(mut self, style: StyleOverride) -> Self {
        self.ensure_interactive().pressed = Some(style);
        self
    }

    /// Sets the style to apply when the view is disabled.
    ///
    /// Disabled state is managed via `ViewTree::set_disabled()`.
    /// When disabled, hover/focus/pressed visuals are suppressed.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .disabled_style(StyleOverride::new()
    ///         .opacity(0.5))
    /// ```
    #[inline]
    pub fn disabled_style(mut self, style: StyleOverride) -> Self {
        self.ensure_interactive().disabled = Some(style);
        self
    }

    // === Interaction Groups ===

    /// Marks this view as an interaction group: a control whose hover, focus,
    /// press, selection and disabled state its parts can follow.
    ///
    /// A control is often one view that takes the input and other views that
    /// show it: a checkbox row takes Tab and the click, and the box inside it
    /// draws the focus ring. A state style reads the state of the view it is
    /// set on, so the box's `focused_style` alone would never apply. Marking
    /// the row a group lets any descendant take a state from the row with
    /// [`follow_group`](Self::follow_group), which is what CSS writes as
    /// `.row:focus-visible .box`.
    ///
    /// A group is tracked for hover like any interactive view, so its
    /// followers have a hover to read; the mark changes nothing else about
    /// the view, and which view takes Tab or a click is decided as before.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Color, InteractionState, Style, StyleOverride, View};
    ///
    /// let checkbox_box = View::new()
    ///     .style(Style::new().size(18.0, 18.0))
    ///     .focused_style(StyleOverride::new().outline(2.0, Color::hex(0x93C5FD)))
    ///     .follow_group(InteractionState::Focused);
    ///
    /// // Tab lands on the row; the ring draws on the box.
    /// View::new()
    ///     .interaction_group()
    ///     .focusable(true)
    ///     .child(checkbox_box)
    ///     .child(View::new().text("Remember me"))
    /// ```
    #[inline]
    pub fn interaction_group(mut self) -> Self {
        self.interaction_group = true;
        self
    }

    /// Takes `state` from this view's interaction group instead of from the
    /// view itself.
    ///
    /// The group is the nearest ancestor marked
    /// [`interaction_group`](Self::interaction_group). This view's style for
    /// `state` ([`hover_style`](Self::hover_style),
    /// [`focused_style`](Self::focused_style),
    /// [`selected_style`](Self::selected_style),
    /// [`pressed_style`](Self::pressed_style) or
    /// [`disabled_style`](Self::disabled_style)) then applies while the group
    /// is in that state, on this view's own transition, and the view's own
    /// state no longer drives it. States not followed stay the view's own, so
    /// a part can keep its own hover and still ring with its group's focus.
    /// Call once per state to follow several.
    ///
    /// With no group among its ancestors the followed state never applies,
    /// and a warning is logged.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // A caption that brightens while its row is selected or hovered.
    /// View::new()
    ///     .text("Edited yesterday")
    ///     .selected_style(StyleOverride::new().text_color(Color::WHITE))
    ///     .hover_style(StyleOverride::new().text_color(Color::WHITE))
    ///     .follow_group(InteractionState::Selected)
    ///     .follow_group(InteractionState::Hover)
    ///
    /// // A slider's thumb: the container takes the press and the capture
    /// // wherever on the slider it lands, and the thumb shows it.
    /// View::new()
    ///     .style(Style::new().pointer_events(false))
    ///     .pressed_style(StyleOverride::new().scale(1.2))
    ///     .follow_group(InteractionState::Pressed)
    /// ```
    #[inline]
    pub fn follow_group(mut self, state: InteractionState) -> Self {
        let interactive = self.ensure_interactive();
        interactive.group_states = interactive.group_states.with(state);
        self
    }

    // === Transitions ===

    /// Sets this view's transition for every state without its own override.
    ///
    /// Views that don't call this animate with the renderer's ambient default,
    /// the motion profile of its
    /// [`DesignTokens`](crate::Renderer::set_design_tokens), which is how a
    /// design language sets motion once for the whole app.
    /// Call this only where a view deliberately departs from that default.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .hover_style(hover_override)
    ///     .pressed_style(pressed_override)
    ///     .transition(Transition::SNAPPY)  // Both states use SNAPPY
    /// ```
    #[inline]
    pub fn transition(mut self, transition: Transition) -> Self {
        self.ensure_interactive().transition = Some(transition);
        self
    }

    /// Sets the transition for hover state (overrides default).
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .hover_style(hover_override)
    ///     .hover_transition(Transition::SMOOTH)  // Slow hover fade
    ///     .pressed_style(pressed_override)
    ///     .pressed_transition(Transition::INSTANT)  // Immediate press
    /// ```
    #[inline]
    pub fn hover_transition(mut self, transition: Transition) -> Self {
        self.ensure_interactive().hover_transition = Some(transition);
        self
    }

    /// Sets the transition for focus state (overrides default).
    #[inline]
    pub fn focus_transition(mut self, transition: Transition) -> Self {
        self.ensure_interactive().focused_transition = Some(transition);
        self
    }

    /// Sets the transition for selected state (overrides default).
    #[inline]
    pub fn selected_transition(mut self, transition: Transition) -> Self {
        self.ensure_interactive().selected_transition = Some(transition);
        self
    }

    /// Sets the transition for pressed state (overrides default).
    #[inline]
    pub fn pressed_transition(mut self, transition: Transition) -> Self {
        self.ensure_interactive().pressed_transition = Some(transition);
        self
    }

    /// Sets the transition for disabled state (overrides default).
    #[inline]
    pub fn disabled_transition(mut self, transition: Transition) -> Self {
        self.ensure_interactive().disabled_transition = Some(transition);
        self
    }

    /// Sets the style override driven by an animated value (0.0–1.0).
    ///
    /// The value spring target is set via
    /// [`InteractionContext::set_value()`](crate::layout::InteractionContext::set_value).
    /// The override is interpolated at `t = value_spring.position()`. It is
    /// visual and never reaches layout; a laid-out size that should move on a
    /// spring is [`animate_size`](Self::animate_size)'s job.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // A meter's fill: full-width in layout, scaled by value spring.
    /// // scaleX=0 at spring=0, scaleX=1 at spring=1. transform_origin at
    /// // the left edge so the fill grows left-to-right.
    /// View::new()
    ///     .key("progress-fill")
    ///     .style(Style::new()
    ///         .width_percent(100.0).height_percent(100.0)
    ///         .scale_3d(0.0, 1.0, 1.0)
    ///         .transform_origin(0.0, 0.5))
    ///     .value_style(StyleOverride::new().scale_3d(1.0, 1.0, 1.0))
    ///     .value_transition(Transition::SMOOTH)
    /// ```
    #[inline]
    pub fn value_style(mut self, style: StyleOverride) -> Self {
        self.ensure_interactive().value = Some(style);
        self
    }

    /// Sets the transition for the value spring (overrides default).
    #[inline]
    pub fn value_transition(mut self, transition: Transition) -> Self {
        self.ensure_interactive().value_transition = Some(transition);
        self
    }

    /// Returns a reference to the interactive styles, if any.
    #[inline]
    pub fn interactive_styles(&self) -> Option<&InteractiveStyles> {
        self.interactive.as_deref()
    }

    /// Ensures the interactive styles struct exists and returns a mutable reference.
    fn ensure_interactive(&mut self) -> &mut InteractiveStyles {
        self.interactive.get_or_insert_with(Box::default)
    }

    // === Focus Navigation ===

    /// Sets where Tab and Shift+Tab reach this view, with the meaning of the
    /// web's `tabindex`.
    ///
    /// - Positive: ahead of every view without a positive index, lowest
    ///   first; views that share an index keep their tree order.
    /// - Zero: in tree order, where a view with no index sits. This is the
    ///   default, so zero only undoes another index.
    /// - Negative: out of the Tab order. The view can still be focused by a
    ///   click or from code.
    ///
    /// The index orders views and does not make one focusable: that is
    /// [`focusable`](Self::focusable).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Tab reaches the search field before anything else in the window.
    /// View::new()
    ///     .tab_index(1)
    ///     .on_click(|| {})
    /// ```
    #[inline]
    pub fn tab_index(mut self, index: i32) -> Self {
        self.tab_index = Some(index);
        self
    }

    /// Assigns this view to a focus group for spatial navigation.
    ///
    /// Within a focus group, arrow keys move focus based on visual position
    /// rather than tab order. Use path syntax for nested groups.
    ///
    /// # Path Syntax
    ///
    /// - `"toolbar"` - Flat group
    /// - `"toolbar/formatting"` - Nested group (formatting is inside toolbar)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Horizontal toolbar with arrow key navigation
    /// View::new()
    ///     .focus_group("toolbar")
    ///     .children(vec![
    ///         button("Bold"),    // ← → moves between these
    ///         button("Italic"),
    ///         button("Underline"),
    ///     ])
    /// ```
    #[inline]
    pub fn focus_group(mut self, group: impl Into<String>) -> Self {
        self.focus_group = Some(group.into());
        self
    }

    /// Sets explicit focusability for this view.
    ///
    /// By default, focusability is inferred from handlers and role:
    /// - Views with `on_click`, `on_focus`, or `on_key_down` are focusable
    /// - Views with interactive roles (Button, TextField, etc.) are focusable
    ///
    /// Use this to override the default behavior:
    /// - `true`: Force focusable even without handlers
    /// - `false`: Never focusable (for decorative elements)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Make a decorative view non-focusable
    /// View::new()
    ///     .focusable(false)
    ///     .on_click(|| {})  // Still clickable, but not via Tab
    ///
    /// // Make a container focusable for keyboard navigation
    /// View::new()
    ///     .focusable(true)  // Can receive focus without handlers
    /// ```
    #[inline]
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = Some(focusable);
        self
    }

    /// Declares the content type of this editable view for platform text
    /// input.
    ///
    /// Platform drivers use the declaration to configure the on-screen
    /// keyboard (numeric, email, …), assistive typing (autocorrect,
    /// autocapitalize), the enter key's label, and password isolation.
    /// Only meaningful on views that also have an [`on_ime`](Self::on_ime)
    /// handler.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::api::View;
    /// use lumina::api::ime::{ImeAction, ImeContentKind, ImeContentType};
    ///
    /// let view = View::new()
    ///     .ime_content(ImeContentType::new(ImeContentKind::Email).with_action(ImeAction::Next));
    /// ```
    #[inline]
    pub fn ime_content(mut self, content: crate::api::ime::ImeContentType) -> Self {
        // What the field accepts is also how it reads: one that takes line
        // breaks is announced as multiline, and a password is announced as
        // obscured and never publishes its text.
        let password = content.kind == crate::api::ime::ImeContentKind::Password;
        if content.multiline || password || self.a11y.is_some() {
            let a11y = self.a11y_mut();
            a11y.multiline = content.multiline;
            a11y.password = password;
        }
        self.ime_content = Some(content);
        self
    }

    // === User Data Extension ===

    /// Attaches arbitrary typed data to this view.
    ///
    /// The data can be retrieved via [`ViewTree::query_user_data`] during
    /// rendering. Entries are keyed by type: attaching a value of a type
    /// already present replaces that entry, while values of different types
    /// coexist — independent subsystems can each attach their own
    /// registration to the same view.
    ///
    /// This accepts any `'static` type, including `Signal<T>` and other
    /// non-thread-safe types (View itself is not thread-safe due to closures).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // In lumina-ui
    /// struct TooltipRegistration {
    ///     content: String,
    ///     placement: Placement,
    /// }
    ///
    /// button("Hover me")
    ///     .user_data(TooltipRegistration {
    ///         content: "Help text".into(),
    ///         placement: Placement::Top,
    ///     })
    /// ```
    #[inline]
    pub fn user_data<T: Any + 'static>(mut self, data: T) -> Self {
        let entries = self.user_data.get_or_insert_with(Default::default);
        match entries.iter_mut().find(|e| e.as_ref().is::<T>()) {
            Some(entry) => *entry = Box::new(data),
            None => entries.push(Box::new(data)),
        }
        self
    }

    /// Returns a reference to the attached user data entry of type T, if any.
    #[inline]
    pub fn get_user_data<T: 'static>(&self) -> Option<&T> {
        self.user_data
            .as_ref()?
            .iter()
            .find_map(|e| e.downcast_ref())
    }

    // === Drag and Drop ===

    /// Lazily initializes and returns a mutable reference to the drag config.
    fn ensure_drag_config(&mut self) -> &mut crate::api::drag::DragConfig {
        self.drag
            .get_or_insert_with(|| Box::new(crate::api::drag::DragConfig::new()))
    }

    /// Marks this view as a drag source with the given payload.
    ///
    /// When the user presses and drags on this view (past a 5px threshold),
    /// a drag operation starts carrying the provided [`DragData`].
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{View, DragData};
    ///
    /// View::new()
    ///     .text("Drag me")
    ///     .draggable(DragData::new(WidgetId(42)))
    /// ```
    #[inline]
    pub fn draggable(mut self, data: crate::api::drag::DragData) -> Self {
        self.ensure_drag_config().source = Some(crate::api::drag::DragSource {
            data,
            threshold: crate::api::drag::DEFAULT_DRAG_THRESHOLD,
        });
        self
    }

    /// Sets a custom drag threshold in logical pixels (default: 5.0).
    ///
    /// The pointer must move at least this far from the press point before
    /// the drag activates. Higher values prevent accidental drags; lower
    /// values make drags more responsive.
    ///
    /// Only meaningful on views that also have [`draggable()`](Self::draggable).
    #[inline]
    pub fn drag_threshold(mut self, pixels: f32) -> Self {
        if let Some(source) = self.ensure_drag_config().source.as_mut() {
            source.threshold = pixels;
        }
        self
    }

    /// Marks this view as a drop target that accepts drags matching the predicate.
    ///
    /// Use [`accepts::<T>()`](crate::api::drag::accepts) for simple type-based filtering,
    /// or provide a custom closure for advanced acceptance logic.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{View, EventResult};
    /// use lumina::drag::accepts;
    ///
    /// View::new()
    ///     .text("Drop here")
    ///     .drop_target(accepts::<WidgetId>())
    ///     .on_drop(|data, x, y| {
    ///         println!("Dropped at ({}, {})", x, y);
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn drop_target<F: Fn(&crate::api::drag::DragData) -> bool + 'static>(
        mut self,
        accepts: F,
    ) -> Self {
        self.ensure_drag_config().target = Some(crate::api::drag::DropTarget {
            accepts: Box::new(accepts),
        });
        self
    }

    /// Sets the style override applied when a valid drag hovers over this drop target.
    ///
    /// Works like [`hover_style()`](Self::hover_style) but only activates during
    /// a drag-and-drop operation when the cursor is over this drop target and
    /// the payload passes the acceptance predicate.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{View, StyleOverride, Color};
    /// use lumina::drag::accepts;
    ///
    /// View::new()
    ///     .drop_target(accepts::<WidgetId>())
    ///     .drag_over_style(StyleOverride::new()
    ///         .border_color(Color::hex(0x3B82F6))
    ///         .background(Color::hex(0x3B82F6).with_alpha(0.1)))
    /// ```
    #[inline]
    pub fn drag_over_style(mut self, style: StyleOverride) -> Self {
        self.ensure_drag_config().drag_over_style = Some(style);
        self
    }

    /// Callback invoked when a drag operation starts from this source.
    ///
    /// Called after the pointer moves past the drag threshold.
    /// Return [`EventResult::Consume`] to proceed or
    /// [`EventResult::Propagate`] to cancel the drag.
    #[inline]
    pub fn on_drag_start<F: Fn(&crate::api::drag::DragData) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_drag_config().on_drag_start = Some(Box::new(handler));
        self
    }

    /// Callback invoked when a payload is dropped on this target.
    ///
    /// Receives the [`DragData`] payload and the drop position in window coordinates.
    /// Return [`EventResult::Consume`] to accept the drop.
    #[inline]
    pub fn on_drop<F: Fn(crate::api::drag::DragData, f32, f32) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_drag_config().on_drop = Some(Box::new(handler));
        self
    }

    /// Callback invoked when a drag enters this drop target's bounds.
    ///
    /// Use this for custom enter effects beyond what
    /// [`drag_over_style()`](Self::drag_over_style) provides.
    #[inline]
    pub fn on_drag_enter<F: Fn(&crate::api::drag::DragData) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_drag_config().on_drag_enter = Some(Box::new(handler));
        self
    }

    /// Callback invoked when a drag leaves this drop target's bounds.
    ///
    /// Pair with [`on_drag_enter()`](Self::on_drag_enter) to clean up
    /// custom enter effects.
    #[inline]
    pub fn on_drag_leave<F: Fn() -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_drag_config().on_drag_leave = Some(Box::new(handler));
        self
    }

    /// Returns the drag configuration, if any.
    #[inline]
    pub(crate) fn drag_config(&self) -> Option<&crate::api::drag::DragConfig> {
        self.drag.as_deref()
    }

    // === Pan Gesture ===

    /// Recognizes a pan on this view, delivering [`PanPhase`]s to `handler`.
    ///
    /// The engine owns arming, capture, and velocity estimation; the handler
    /// only drives a transition or overlay. A press anywhere in this view's
    /// subtree can start the pan — interactive children keep working, because
    /// the gesture begins only after movement on the pan axis crosses the
    /// threshold, and only then steals the sequence (cancelling the child's
    /// in-flight press so no click fires). Return
    /// [`EventResult::Propagate`] from [`PanPhase::Begin`] to decline the
    /// gesture — the recognizer disarms and the child press continues
    /// undisturbed.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{PanAxis, PanEdge, PanGesture, PanPhase, View};
    ///
    /// // Edge back-swipe strip on a screen container.
    /// View::new().on_pan(
    ///     PanGesture::new(PanAxis::Horizontal).from_edge(PanEdge::Leading),
    ///     |phase| match phase {
    ///         PanPhase::Begin { .. } => EventResult::Consume,
    ///         PanPhase::Update { translation_x, .. } => {
    ///             // drive transition progress from translation_x
    ///             EventResult::Consume
    ///         }
    ///         PanPhase::End { velocity_x, .. } => {
    ///             // release with velocity_x
    ///             EventResult::Release
    ///         }
    ///         PanPhase::Cancel => EventResult::Release,
    ///     },
    /// )
    /// ```
    pub fn on_pan<F: Fn(PanPhase) -> EventResult + 'static>(
        mut self,
        gesture: PanGesture,
        handler: F,
    ) -> Self {
        self.pan = Some(Box::new(crate::api::gesture::PanConfig {
            gesture,
            handler: Box::new(handler),
        }));
        self
    }

    /// Returns the pan configuration, if any.
    #[inline]
    pub(crate) fn pan_config(&self) -> Option<&crate::api::gesture::PanConfig> {
        self.pan.as_deref()
    }
}

impl Default for View {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::text_content::{TextAlign, TextOverflow, TextValign};

    // === View Creation Tests ===

    #[test]
    fn view_new_creates_unique_ids() {
        let v1 = View::new();
        let v2 = View::new();
        let v3 = View::new();

        assert_ne!(v1.id(), v2.id());
        assert_ne!(v2.id(), v3.id());
        assert_ne!(v1.id(), v3.id());
    }

    #[test]
    fn view_new_has_default_style() {
        let view = View::new();
        assert_eq!(view.style.background, Color::TRANSPARENT);
        assert_eq!(view.style.skew_x, 0.0);
        assert_eq!(view.style.rotation, 0.0);
    }

    #[test]
    fn view_new_has_no_children() {
        let view = View::new();
        assert!(view.children.is_empty());
    }

    #[test]
    fn view_new_has_no_text_content() {
        let view = View::new();
        assert!(view.text_content().is_none());
    }

    #[test]
    fn view_new_has_no_handlers() {
        let view = View::new();
        assert!(view.handlers().is_none());
    }

    #[test]
    fn view_default_equals_new() {
        let v1 = View::default();
        let v2 = View::new();

        // Both should have unique IDs (not equal)
        assert_ne!(v1.id(), v2.id());
        // But same default properties
        assert!(v1.children.is_empty());
        assert!(v2.children.is_empty());
    }

    // === Style Methods Tests ===

    #[test]
    fn view_style_sets_style() {
        let red = Color::linear_rgb(1.0, 0.0, 0.0);
        let style = Style::new().background(red);
        let view = View::new().style(style);

        assert_eq!(view.style.background, red);
    }

    #[test]
    fn view_with_style_modifies_style() {
        let blue = Color::linear_rgb(0.0, 0.0, 1.0);
        let view = View::new().with_style(|s| s.background(blue).skew(0.5));

        assert_eq!(view.style.background, blue);
        assert_eq!(view.style.skew_x, 0.5);
    }

    #[test]
    fn view_background_shortcut() {
        let green = Color::linear_rgb(0.0, 1.0, 0.0);
        let view = View::new().background(green);
        assert_eq!(view.style.background, green);
    }

    #[test]
    fn view_skew_shortcut() {
        let view = View::new().skew(0.3);
        assert_eq!(view.style.skew_x, 0.3);
    }

    #[test]
    fn view_rotate_shortcut() {
        let view = View::new().rotate(1.57);
        assert!((view.style.rotation - 1.57).abs() < 0.001);
    }

    #[test]
    fn view_grunge_texture_shortcut() {
        let view = View::new().grunge_texture(TextureId(42), 0.7);
        assert_eq!(view.style.texture, TextureId(42));
        assert!((view.style.texture_mix - 0.7).abs() < 0.001);
    }

    #[test]
    fn view_image_template_sets_texture_mix_and_template() {
        let view = View::new().image_template(TextureId(10));
        assert_eq!(view.style.texture, TextureId(10));
        assert!((view.style.texture_mix - 1.0).abs() < f32::EPSILON);
        assert!(view.style.texture_is_template);
    }

    #[test]
    fn image_sources_are_exclusive_and_hash_by_content() {
        let png: &[u8] = b"not really a png";
        let raster = View::new().raster_image(png);
        let source = raster.raster_image.as_ref().expect("raster source set");
        assert_eq!(&*source.data, png);
        assert_eq!(
            source.hash,
            View::new()
                .raster_image(png.to_vec())
                .raster_image
                .expect("raster source set")
                .hash,
            "equal bytes must share a cache key across allocations"
        );
        assert_ne!(
            source.hash,
            View::new()
                .raster_image(b"other bytes".as_slice())
                .raster_image
                .expect("raster source set")
                .hash
        );

        let replaced = View::new()
            .raster_image(png)
            .svg_image(b"<svg/>".as_slice(), false);
        assert!(replaced.raster_image.is_none() && replaced.svg_image.is_some());
        let replaced = View::new()
            .svg_image(b"<svg/>".as_slice(), false)
            .raster_image(png);
        assert!(replaced.svg_image.is_none() && replaced.raster_image.is_some());
    }

    #[test]
    fn view_distortion_shortcut() {
        let view = View::new().distortion(2.5);
        assert!((view.style.distortion - 2.5).abs() < 0.001);
    }

    // === Child Methods Tests ===

    #[test]
    fn view_child_adds_single_child() {
        let child = View::new();
        let child_id = child.id();
        let parent = View::new().child(child);

        assert_eq!(parent.children.len(), 1);
        assert_eq!(parent.children[0].id(), child_id);
    }

    #[test]
    fn view_child_chaining() {
        let parent = View::new()
            .child(View::new())
            .child(View::new())
            .child(View::new());

        assert_eq!(parent.children.len(), 3);
    }

    #[test]
    fn view_children_adds_multiple() {
        let kids = vec![View::new(), View::new(), View::new()];
        let ids: Vec<_> = kids.iter().map(|v| v.id()).collect();
        let parent = View::new().children(kids);

        assert_eq!(parent.children.len(), 3);
        for (i, id) in ids.iter().enumerate() {
            assert_eq!(parent.children[i].id(), *id);
        }
    }

    #[test]
    fn view_children_with_iterator() {
        let parent = View::new().children((0..5).map(|_| View::new()));
        assert_eq!(parent.children.len(), 5);
    }

    #[test]
    fn view_id_returns_correct_id() {
        let view = View::new();
        let id1 = view.id();
        let id2 = view.id();
        assert_eq!(id1, id2);
    }

    // === Text Content Tests ===

    #[test]
    fn view_text_sets_content() {
        let view = View::new().text("Hello World");
        let tc = view.text_content().expect("should have text content");
        assert_eq!(tc.text, "Hello World");
    }

    #[test]
    fn view_text_from_string() {
        let view = View::new().text(String::from("Dynamic text"));
        let tc = view.text_content().expect("should have text content");
        assert_eq!(tc.text, "Dynamic text");
    }

    #[test]
    fn view_font_size_sets_size_and_line_height() {
        let view = View::new().text("Test").font_size(24.0);
        let tc = view.text_content().expect("should have text content");
        assert!((tc.font_size - 24.0).abs() < 0.001);
        assert!(
            (tc.line_height - 24.0 * 1.4).abs() < 0.001,
            "body leading ratio"
        );
    }

    #[test]
    fn view_font_size_creates_text_content_if_missing() {
        let view = View::new().font_size(16.0);
        assert!(view.text_content().is_some());
    }

    #[test]
    fn view_line_height_sets_height() {
        let view = View::new().text("Test").line_height(30.0);
        let tc = view.text_content().expect("should have text content");
        assert!((tc.line_height - 30.0).abs() < 0.001);
    }

    #[test]
    fn view_line_height_creates_text_content_if_missing() {
        let view = View::new().line_height(20.0);
        assert!(view.text_content().is_some());
    }

    #[test]
    fn view_text_color_sets_color() {
        let red = Color::linear_rgb(1.0, 0.0, 0.0);
        let view = View::new().text("Test").text_color(red);
        let tc = view.text_content().expect("should have text content");
        assert_eq!(tc.color, Some(red));
    }

    #[test]
    fn view_text_color_creates_text_content_if_missing() {
        let blue = Color::linear_rgb(0.0, 0.0, 1.0);
        let view = View::new().text_color(blue);
        assert!(view.text_content().is_some());
    }

    #[test]
    fn view_text_align_sets_alignment() {
        let view = View::new().text("Test").text_align(TextAlign::Center);
        let tc = view.text_content().expect("should have text content");
        assert_eq!(tc.align, TextAlign::Center);
    }

    #[test]
    fn view_text_valign_sets_vertical_alignment() {
        let view = View::new().text("Test").text_valign(TextValign::Bottom);
        let tc = view.text_content().expect("should have text content");
        assert_eq!(tc.valign, TextValign::Bottom);
    }

    #[test]
    fn view_text_centered_sets_both_alignments() {
        let view = View::new().text("Test").text_centered();
        let tc = view.text_content().expect("should have text content");
        assert_eq!(tc.align, TextAlign::Center);
        assert_eq!(tc.valign, TextValign::Center);
    }

    #[test]
    fn view_text_overflow_sets_overflow() {
        let view = View::new()
            .text("Test")
            .text_overflow(TextOverflow::Ellipsis);
        let tc = view.text_content().expect("should have text content");
        assert_eq!(tc.overflow, TextOverflow::Ellipsis);
    }

    #[test]
    fn view_text_wraps_by_default() {
        let view = View::new().text("Test");
        let tc = view.text_content().expect("should have text content");
        assert_eq!(tc.overflow, TextOverflow::Wrap { max_lines: None });
    }

    #[test]
    fn view_max_lines_caps_a_wrapped_run() {
        let view = View::new().text("Test").max_lines(3);
        let tc = view.text_content().expect("should have text content");
        assert_eq!(tc.overflow, TextOverflow::Wrap { max_lines: Some(3) });
    }

    #[test]
    fn view_wrap_then_truncate_round_trips() {
        let view = View::new().text("Test").wrap();
        let tc = view.text_content().expect("should have text content");
        assert_eq!(tc.overflow, TextOverflow::Wrap { max_lines: None });
        let view = view.truncate();
        let tc = view.text_content().expect("should have text content");
        assert_eq!(tc.overflow, TextOverflow::Ellipsis);
    }

    // === Event Handler Tests ===

    #[test]
    fn view_on_click_sets_handler() {
        let view = View::new().on_click(|| {});
        assert!(view.handlers().is_some());
        assert!(view.handlers().unwrap().on_click.is_some());
    }

    #[test]
    fn view_on_click_simple_form() {
        let view = View::new().on_click(|| {
            // Handler is called but we can't easily test it without a full event system
        });
        assert!(view.handlers().unwrap().on_click.is_some());
    }

    #[test]
    fn view_on_double_click_sets_handler() {
        let view = View::new().on_double_click(|_| EventResult::Consume);
        assert!(view.handlers().unwrap().on_double_click.is_some());
    }

    #[test]
    fn view_on_context_menu_sets_handler() {
        let view = View::new().on_context_menu(|_| EventResult::Consume);
        assert!(view.handlers().unwrap().on_context_menu.is_some());
    }

    #[test]
    fn view_on_pointer_down_sets_handler() {
        let view = View::new().on_pointer_down(|_| EventResult::ConsumeAndCapture);
        assert!(view.handlers().unwrap().on_pointer_down.is_some());
    }

    #[test]
    fn view_on_pointer_up_sets_handler() {
        let view = View::new().on_pointer_up(|_| EventResult::Release);
        assert!(view.handlers().unwrap().on_pointer_up.is_some());
    }

    #[test]
    fn view_on_pointer_move_sets_handler() {
        let view = View::new().on_pointer_move(|_| EventResult::Consume);
        assert!(view.handlers().unwrap().on_pointer_move.is_some());
    }

    #[test]
    fn view_on_mouse_enter_sets_handler() {
        let view = View::new().on_mouse_enter(|_| EventResult::Propagate);
        assert!(view.handlers().unwrap().on_mouse_enter.is_some());
    }

    #[test]
    fn view_on_mouse_leave_sets_handler() {
        let view = View::new().on_mouse_leave(|_| EventResult::Propagate);
        assert!(view.handlers().unwrap().on_mouse_leave.is_some());
    }

    #[test]
    fn view_on_scroll_sets_handler() {
        let view = View::new().on_scroll(|_| EventResult::Consume);
        assert!(view.handlers().unwrap().on_scroll.is_some());
    }

    #[test]
    fn view_on_magnify_sets_handler() {
        let view = View::new().on_magnify(|_| EventResult::Consume);
        assert!(view.handlers().unwrap().on_magnify.is_some());
        assert!(view.has_magnify_handler());
    }

    #[test]
    fn view_has_magnify_handler_false_without_handler() {
        let view = View::new();
        assert!(!view.has_magnify_handler());
    }

    #[test]
    fn view_on_focus_sets_handler() {
        let view = View::new().on_focus(|| EventResult::Propagate);
        assert!(view.handlers().unwrap().on_focus.is_some());
    }

    #[test]
    fn view_on_blur_sets_handler() {
        let view = View::new().on_blur(|| EventResult::Propagate);
        assert!(view.handlers().unwrap().on_blur.is_some());
    }

    #[test]
    fn view_on_key_down_sets_handler() {
        let view = View::new().on_key_down(|_| EventResult::Propagate);
        assert!(view.handlers().unwrap().on_key_down.is_some());
    }

    #[test]
    fn view_on_key_up_sets_handler() {
        let view = View::new().on_key_up(|_| EventResult::Propagate);
        assert!(view.handlers().unwrap().on_key_up.is_some());
    }

    #[test]
    fn view_on_ime_sets_handler() {
        let view = View::new().on_ime(|_| EventResult::Consume);
        assert!(view.handlers().unwrap().on_ime.is_some());
    }

    #[test]
    fn view_multiple_handlers_chain() {
        let view = View::new()
            .on_click(|| {})
            .on_pointer_down(|_| EventResult::ConsumeAndCapture)
            .on_pointer_up(|_| EventResult::Release)
            .on_scroll(|_| EventResult::Consume);

        let handlers = view.handlers().unwrap();
        assert!(handlers.on_click.is_some());
        assert!(handlers.on_pointer_down.is_some());
        assert!(handlers.on_pointer_up.is_some());
        assert!(handlers.on_scroll.is_some());
    }

    #[test]
    fn view_handlers_returns_none_when_no_handlers() {
        let view = View::new();
        assert!(view.handlers().is_none());
    }

    // === EventHandlers Tests ===

    #[test]
    fn event_handlers_default() {
        let handlers = EventHandlers::default();
        assert!(handlers.on_click.is_none());
        assert!(handlers.on_double_click.is_none());
        assert!(handlers.on_context_menu.is_none());
        assert!(handlers.on_pointer_down.is_none());
        assert!(handlers.on_pointer_up.is_none());
        assert!(handlers.on_pointer_move.is_none());
        assert!(handlers.on_mouse_enter.is_none());
        assert!(handlers.on_mouse_leave.is_none());
        assert!(handlers.on_scroll.is_none());
        assert!(handlers.on_magnify.is_none());
        assert!(handlers.on_focus.is_none());
        assert!(handlers.on_blur.is_none());
        assert!(handlers.on_key_down.is_none());
        assert!(handlers.on_key_up.is_none());
        assert!(handlers.on_ime.is_none());
    }

    #[test]
    fn event_handlers_debug_with_none() {
        let handlers = EventHandlers::default();
        let debug_str = format!("{:?}", handlers);
        assert!(debug_str.contains("EventHandlers"));
        assert!(debug_str.contains("on_click: None"));
    }

    #[test]
    fn event_handlers_debug_with_some() {
        let handlers = EventHandlers {
            on_click: Some(Box::new(|_| EventResult::Consume)),
            ..Default::default()
        };
        let debug_str = format!("{:?}", handlers);
        assert!(debug_str.contains("on_click: Some"));
    }

    // === ViewId Tests ===

    #[test]
    fn view_id_equality() {
        let view = View::new();
        let id = view.id();
        assert_eq!(id, id);
    }

    #[test]
    fn view_id_hash() {
        use std::collections::HashSet;

        let mut ids = HashSet::new();
        for _ in 0..100 {
            ids.insert(View::new().id());
        }
        // All IDs should be unique
        assert_eq!(ids.len(), 100);
    }

    #[test]
    fn view_id_clone() {
        let id = View::new().id();
        let cloned = id;
        assert_eq!(id, cloned);
    }

    #[test]
    fn view_id_debug() {
        let id = ViewId(42);
        let debug_str = format!("{:?}", id);
        assert!(debug_str.contains("42"));
    }

    // === Chained Builder Pattern Tests ===

    #[test]
    fn view_full_builder_chain() {
        let view = View::new()
            .background(Color::linear_rgb(0.5, 0.5, 0.5))
            .skew(0.2)
            .rotate(0.1)
            .distortion(1.0)
            .text("Button")
            .font_size(14.0)
            .text_color(Color::WHITE)
            .text_centered()
            .on_click(|| {})
            .child(View::new().text("Icon"))
            .child(View::new().text("Label"));

        // Verify all properties were set
        assert!((view.style.skew_x - 0.2).abs() < 0.001);
        assert!((view.style.rotation - 0.1).abs() < 0.001);
        assert!((view.style.distortion - 1.0).abs() < 0.001);
        assert_eq!(view.children.len(), 2);
        assert!(view.text_content().is_some());
        assert!(view.handlers().is_some());
    }

    // === Interactive Styles Tests ===

    #[test]
    fn view_new_has_no_interactive_styles() {
        let view = View::new();
        assert!(view.interactive_styles().is_none());
    }

    #[test]
    fn view_hover_style_sets_hover() {
        let hover = StyleOverride::new().background(Color::hex(0x60A5FA));
        let view = View::new().hover_style(hover);
        let interactive = view
            .interactive_styles()
            .expect("should have interactive styles");
        assert!(interactive.hover.is_some());
    }

    #[test]
    fn view_focused_style_sets_focused() {
        let focused = StyleOverride::new().outline(2.0, Color::hex(0x93C5FD));
        let view = View::new().focused_style(focused);
        let interactive = view
            .interactive_styles()
            .expect("should have interactive styles");
        assert!(interactive.focused.is_some());
    }

    #[test]
    fn view_selected_style_sets_selected() {
        let selected = StyleOverride::new().background(Color::hex(0xDBEAFE));
        let view = View::new().selected_style(selected);
        let interactive = view
            .interactive_styles()
            .expect("should have interactive styles");
        assert!(interactive.selected.is_some());
    }

    #[test]
    fn view_pressed_style_sets_pressed() {
        let pressed = StyleOverride::new().background(Color::hex(0x2563EB));
        let view = View::new().pressed_style(pressed);
        let interactive = view
            .interactive_styles()
            .expect("should have interactive styles");
        assert!(interactive.pressed.is_some());
    }

    #[test]
    fn view_disabled_style_sets_disabled() {
        let disabled = StyleOverride::new().opacity(0.5);
        let view = View::new().disabled_style(disabled);
        let interactive = view
            .interactive_styles()
            .expect("should have interactive styles");
        assert!(interactive.disabled.is_some());
    }

    #[test]
    fn view_transition_sets_default_transition() {
        let view = View::new().transition(Transition::SNAPPY);
        let interactive = view
            .interactive_styles()
            .expect("should have interactive styles");
        assert_eq!(interactive.transition, Some(Transition::SNAPPY));
    }

    #[test]
    fn view_hover_transition_sets_override() {
        let view = View::new()
            .transition(Transition::SMOOTH)
            .hover_transition(Transition::INSTANT);
        let interactive = view
            .interactive_styles()
            .expect("should have interactive styles");
        assert_eq!(interactive.transition, Some(Transition::SMOOTH));
        assert_eq!(interactive.hover_transition, Some(Transition::INSTANT));
    }

    #[test]
    fn view_focus_transition_sets_override() {
        let view = View::new().focus_transition(Transition::BOUNCY);
        let interactive = view
            .interactive_styles()
            .expect("should have interactive styles");
        assert_eq!(interactive.focused_transition, Some(Transition::BOUNCY));
    }

    #[test]
    fn view_selected_transition_sets_override() {
        let view = View::new().selected_transition(Transition::GENTLE);
        let interactive = view
            .interactive_styles()
            .expect("should have interactive styles");
        assert_eq!(interactive.selected_transition, Some(Transition::GENTLE));
    }

    #[test]
    fn view_pressed_transition_sets_override() {
        let view = View::new().pressed_transition(Transition::INSTANT);
        let interactive = view
            .interactive_styles()
            .expect("should have interactive styles");
        assert_eq!(interactive.pressed_transition, Some(Transition::INSTANT));
    }

    #[test]
    fn view_disabled_transition_sets_override() {
        let view = View::new().disabled_transition(Transition::INSTANT);
        let interactive = view
            .interactive_styles()
            .expect("should have interactive styles");
        assert_eq!(interactive.disabled_transition, Some(Transition::INSTANT));
    }

    #[test]
    fn view_interactive_builder_chain() {
        let view = View::new()
            .style(Style::new().background(Color::hex(0x3B82F6)))
            .hover_style(StyleOverride::new().background(Color::hex(0x60A5FA)))
            .focused_style(StyleOverride::new().outline(2.0, Color::hex(0x93C5FD)))
            .pressed_style(StyleOverride::new().background(Color::hex(0x2563EB)))
            .disabled_style(StyleOverride::new().opacity(0.5))
            .transition(Transition::SNAPPY)
            .hover_transition(Transition::SMOOTH)
            .pressed_transition(Transition::INSTANT)
            .on_click(|| {});

        let interactive = view
            .interactive_styles()
            .expect("should have interactive styles");
        assert!(interactive.hover.is_some());
        assert!(interactive.focused.is_some());
        assert!(interactive.pressed.is_some());
        assert!(interactive.disabled.is_some());
        assert_eq!(interactive.transition, Some(Transition::SNAPPY));
        assert_eq!(interactive.hover_transition, Some(Transition::SMOOTH));
        assert_eq!(interactive.pressed_transition, Some(Transition::INSTANT));
        assert!(view.handlers().is_some());
    }

    // === Interaction Group Tests ===

    #[test]
    fn interaction_states_hold_what_was_added() {
        let none = InteractionStateSet::default();
        assert!(none.is_empty());
        assert!(InteractionState::ALL.into_iter().all(|s| !none.contains(s)));

        let some = none
            .with(InteractionState::Focused)
            .with(InteractionState::Disabled)
            .with(InteractionState::Focused);
        assert!(!some.is_empty());
        for state in InteractionState::ALL {
            let added = matches!(
                state,
                InteractionState::Focused | InteractionState::Disabled
            );
            assert_eq!(some.contains(state), added, "{state:?}");
        }
        assert_eq!(format!("{some:?}"), "{Focused, Disabled}");
    }

    #[test]
    fn follow_group_adds_one_state_per_call() {
        let view = View::new()
            .follow_group(InteractionState::Focused)
            .follow_group(InteractionState::Hover);
        let followed = view
            .interactive_styles()
            .expect("following registers interactive styles")
            .group_states;
        assert_eq!(
            followed,
            InteractionStateSet::default()
                .with(InteractionState::Hover)
                .with(InteractionState::Focused)
        );
    }

    #[test]
    fn an_interaction_group_is_tracked_for_hover() {
        assert!(!View::new().is_interactive());
        assert!(View::new().interaction_group().is_interactive());
    }

    // === InteractiveStyles Tests ===

    #[test]
    fn interactive_styles_default() {
        let styles = InteractiveStyles::default();
        assert!(styles.hover.is_none());
        assert!(styles.focused.is_none());
        assert!(styles.selected.is_none());
        assert!(styles.pressed.is_none());
        assert!(styles.disabled.is_none());
        assert!(styles.transition.is_none());
        assert!(styles.hover_transition.is_none());
        assert!(styles.focused_transition.is_none());
        assert!(styles.selected_transition.is_none());
        assert!(styles.pressed_transition.is_none());
        assert!(styles.disabled_transition.is_none());
    }

    #[test]
    fn state_transitions_prefer_the_per_state_override() {
        let styles = InteractiveStyles {
            transition: Some(Transition::SMOOTH),
            hover_transition: Some(Transition::SNAPPY),
            ..Default::default()
        };

        let all = styles.state_transitions(Transition::GENTLE);
        assert_eq!(all.hover, Transition::SNAPPY);
        assert_eq!(all.focused, Transition::SMOOTH);
        assert_eq!(all.value, Transition::SMOOTH);
        assert_eq!(
            styles.transition_for_state(InteractionState::Hover, Transition::GENTLE),
            Transition::SNAPPY
        );
    }

    #[test]
    fn state_transitions_fall_back_to_the_view_default() {
        let styles = InteractiveStyles {
            transition: Some(Transition::BOUNCY),
            ..Default::default()
        };

        assert_eq!(
            styles.state_transitions(Transition::GENTLE),
            StateTransitions::uniform(Transition::BOUNCY)
        );
    }

    #[test]
    fn state_transitions_fall_back_to_the_ambient_default() {
        let styles = InteractiveStyles {
            pressed_transition: Some(Transition::INSTANT),
            ..Default::default()
        };

        let all = styles.state_transitions(Transition::GENTLE);
        assert_eq!(all.pressed, Transition::INSTANT);
        assert_eq!(all.hover, Transition::GENTLE);
        assert_eq!(all.disabled, Transition::GENTLE);
    }

    #[test]
    fn interactive_styles_style_for_state() {
        let mut styles = InteractiveStyles::default();
        let hover = StyleOverride::new().background(Color::RED);
        styles.hover = Some(hover);

        assert!(styles.style_for_state(InteractionState::Hover).is_some());
        assert!(styles.style_for_state(InteractionState::Focused).is_none());
    }

    // === InteractionState Tests ===

    #[test]
    fn interaction_state_debug() {
        let state = InteractionState::Hover;
        let debug_str = format!("{:?}", state);
        assert!(debug_str.contains("Hover"));
    }

    #[test]
    fn interaction_state_equality() {
        assert_eq!(InteractionState::Hover, InteractionState::Hover);
        assert_ne!(InteractionState::Hover, InteractionState::Focused);
    }

    #[test]
    fn interaction_state_hash() {
        use std::collections::HashSet;
        let mut states = HashSet::new();
        states.insert(InteractionState::Hover);
        states.insert(InteractionState::Focused);
        states.insert(InteractionState::Selected);
        states.insert(InteractionState::Pressed);
        states.insert(InteractionState::Disabled);
        assert_eq!(states.len(), 5);
    }

    // === Text Styling Tests ===

    #[test]
    fn view_text_shadow_sets_shadow() {
        let view = View::new()
            .text("Test")
            .text_shadow(Color::BLACK, [2.0, 2.0]);

        let tc = view.text_content().expect("should have text content");
        assert!(tc.shadow.is_some());
        let shadow = tc.shadow.unwrap();
        assert_eq!(shadow.color, Color::BLACK);
        assert_eq!(shadow.offset, [2.0, 2.0]);
        assert_eq!(shadow.blur, 0.0);
    }

    #[test]
    fn view_text_shadow_creates_text_content_if_missing() {
        let view = View::new().text_shadow(Color::BLACK, [1.0, 1.0]);
        assert!(view.text_content().is_some());
        assert!(view.text_content().unwrap().shadow.is_some());
    }

    #[test]
    fn view_text_blur_shadow_sets_blurred_shadow() {
        let view = View::new().text("Test").text_blur_shadow(
            Color::BLACK.with_alpha(0.5),
            [3.0, 3.0],
            4.0,
        );

        let tc = view.text_content().expect("should have text content");
        assert!(tc.shadow.is_some());
        let shadow = tc.shadow.unwrap();
        assert_eq!(shadow.offset, [3.0, 3.0]);
        assert!((shadow.blur - 4.0).abs() < 0.001);
        assert!((shadow.color.a - 0.5).abs() < 0.001);
    }

    #[test]
    fn view_text_outline_sets_outline() {
        let view = View::new().text("Test").text_outline(Color::BLACK, 1.5);

        let tc = view.text_content().expect("should have text content");
        assert!(tc.outline.is_some());
        let outline = tc.outline.unwrap();
        assert_eq!(outline.color, Color::BLACK);
        assert!((outline.width - 1.5).abs() < 0.001);
    }

    #[test]
    fn view_text_outline_creates_text_content_if_missing() {
        let view = View::new().text_outline(Color::WHITE, 2.0);
        assert!(view.text_content().is_some());
        assert!(view.text_content().unwrap().outline.is_some());
    }

    #[test]
    fn view_text_styling_full_chain() {
        let view = View::new()
            .text("Styled Button")
            .font_size(22.0)
            .text_color(Color::WHITE)
            .text_centered()
            .text_shadow(Color::BLACK.with_alpha(0.6), [2.0, 2.0])
            .text_outline(Color::BLACK, 1.0);

        let tc = view.text_content().expect("should have text content");
        assert_eq!(tc.text, "Styled Button");
        assert!((tc.font_size - 22.0).abs() < 0.001);
        assert_eq!(tc.color, Some(Color::WHITE));
        assert_eq!(tc.align, TextAlign::Center);
        assert!(tc.shadow.is_some());
        assert!(tc.outline.is_some());
    }

    // === Accessibility Tests (feature-gated) ===

    mod a11y_tests {
        use super::*;
        use crate::a11y::Role;

        /// An IME handler is what makes a view editable: it is the channel a
        /// platform text edit and a screen reader's SetValue arrive on, so a
        /// view that has one can take them and a view without one cannot.
        #[test]
        fn an_ime_handler_makes_a_view_editable() {
            use crate::api::events::EventResult;

            let plain = View::new().role(Role::TextField);
            assert!(!plain.a11y().editable);

            let field = View::new()
                .role(Role::TextField)
                .on_ime(|_| EventResult::Consume);
            assert!(field.a11y().editable);
        }

        /// What the field accepts decides how it reads: a content type that
        /// takes line breaks is a multiline field, and a password is obscured.
        #[test]
        fn a_content_type_declares_multiline_and_password() {
            use crate::api::{ImeContentKind, ImeContentType};

            let area =
                View::new().ime_content(ImeContentType::new(ImeContentKind::Text).multiline());
            assert!(area.a11y().multiline);
            assert!(!area.a11y().password);

            let secret = View::new().ime_content(ImeContentType::new(ImeContentKind::Password));
            assert!(secret.a11y().password);
            assert!(!secret.a11y().multiline);

            let plain = View::new().ime_content(ImeContentType::default());
            assert!(!plain.a11y().multiline);
            assert!(!plain.a11y().password);
        }

        /// The state a control reports, beside its role and label.
        #[test]
        fn view_publishes_the_state_a_control_reports() {
            let checked = View::new().role(Role::Checkbox).a11y_checked(true);
            assert_eq!(checked.a11y().checked, Some(true));

            let tab = View::new().role(Role::Tab).a11y_selected(false);
            assert_eq!(tab.a11y().selected, Some(false));

            let field = View::new()
                .role(Role::TextField)
                .a11y_value("Ada")
                .a11y_placeholder("Your name");
            assert_eq!(field.a11y().value.as_deref(), Some("Ada"));
            assert_eq!(field.a11y().placeholder.as_deref(), Some("Your name"));

            let slider = View::new().role(Role::Slider).a11y_number(3.0, 0.0..=11.0);
            assert_eq!(slider.a11y().numeric_value, Some(3.0));
            assert_eq!(slider.a11y().value_min, Some(0.0));
            assert_eq!(slider.a11y().value_max, Some(11.0));
        }

        #[test]
        fn view_label_sets_a11y_label() {
            let view = View::new().label("Submit Button");
            assert_eq!(view.a11y().label, Some("Submit Button".to_string()));
        }

        #[test]
        fn view_a11y_description_sets_description() {
            let view = View::new().a11y_description("Click to submit the form");
            assert_eq!(
                view.a11y().description,
                Some("Click to submit the form".to_string())
            );
        }

        #[test]
        fn view_role_sets_role() {
            let view = View::new().role(Role::Button);
            assert_eq!(view.a11y().role, Role::Button);
        }

        #[test]
        fn view_a11y_disabled_sets_disabled() {
            let view = View::new().a11y_disabled(true);
            assert!(view.a11y().disabled);
        }

        #[test]
        fn view_a11y_hidden_sets_hidden() {
            let view = View::new().a11y_hidden(true);
            assert!(view.a11y().hidden);
        }

        #[test]
        fn view_live_sets_live_region() {
            assert_eq!(View::new().a11y().live, Live::Off);
            let view = View::new().live(Live::Polite);
            assert_eq!(view.a11y().live, Live::Polite);
            let view = View::new().live(Live::Assertive);
            assert_eq!(view.a11y().live, Live::Assertive);
        }

        #[test]
        fn view_accessibility_sets_full_attrs() {
            use crate::a11y::AccessibilityAttrs;

            let attrs = AccessibilityAttrs::new()
                .label("Test")
                .description("Description")
                .role(Role::Button);
            let view = View::new().accessibility(attrs);
            assert_eq!(view.a11y().label, Some("Test".to_string()));
            assert_eq!(view.a11y().description, Some("Description".to_string()));
            assert_eq!(view.a11y().role, Role::Button);
        }

        #[test]
        fn view_a11y_returns_reference() {
            let view = View::new().label("Test").role(Role::Link);
            let a11y = view.a11y();
            assert_eq!(a11y.label, Some("Test".to_string()));
            assert_eq!(a11y.role, Role::Link);
        }
    }

    // === Focus Navigation Tests ===

    #[test]
    fn view_tab_index_sets_value() {
        let view = View::new().tab_index(5);
        assert_eq!(view.tab_index, Some(5));
    }

    #[test]
    fn view_tab_index_zero() {
        let view = View::new().tab_index(0);
        assert_eq!(view.tab_index, Some(0));
    }

    #[test]
    fn view_tab_index_negative_one() {
        let view = View::new().tab_index(-1);
        assert_eq!(view.tab_index, Some(-1));
    }

    #[test]
    fn view_tab_index_default_none() {
        let view = View::new();
        assert_eq!(view.tab_index, None);
    }

    #[test]
    fn view_focus_group_sets_value() {
        let view = View::new().focus_group("toolbar/formatting");
        assert_eq!(view.focus_group, Some("toolbar/formatting".to_string()));
    }

    #[test]
    fn view_focus_group_simple() {
        let view = View::new().focus_group("toolbar");
        assert_eq!(view.focus_group, Some("toolbar".to_string()));
    }

    #[test]
    fn view_focus_group_default_none() {
        let view = View::new();
        assert_eq!(view.focus_group, None);
    }

    #[test]
    fn view_focusable_explicit_true() {
        let view = View::new().focusable(true);
        assert_eq!(view.focusable, Some(true));
    }

    #[test]
    fn view_focusable_explicit_false() {
        let view = View::new().focusable(false);
        assert_eq!(view.focusable, Some(false));
    }

    #[test]
    fn view_focusable_default_none() {
        let view = View::new();
        assert_eq!(view.focusable, None);
    }

    #[test]
    fn view_focus_navigation_chain() {
        let view = View::new()
            .tab_index(1)
            .focus_group("toolbar")
            .focusable(true)
            .on_click(|| {});

        assert_eq!(view.tab_index, Some(1));
        assert_eq!(view.focus_group, Some("toolbar".to_string()));
        assert_eq!(view.focusable, Some(true));
        assert!(view.handlers().is_some());
    }

    // === Stable Key Tests ===

    #[test]
    fn view_key_sets_static_key() {
        let view = View::new().key("my-button");
        assert_eq!(view.get_key(), Some("my-button"));
    }

    #[test]
    fn view_key_sets_dynamic_key() {
        let id = 42;
        let view = View::new().key(format!("item-{}", id));
        assert_eq!(view.get_key(), Some("item-42"));
    }

    #[test]
    fn view_key_default_none() {
        let view = View::new();
        assert_eq!(view.get_key(), None);
    }

    #[test]
    fn view_key_in_builder_chain() {
        let view = View::new()
            .key("settings-button")
            .text("Settings")
            .on_click(|| {});

        assert_eq!(view.get_key(), Some("settings-button"));
        assert!(view.text_content().is_some());
        assert!(view.handlers().is_some());
    }

    // === User Data Tests ===

    #[derive(Debug, PartialEq)]
    struct TestRegistration {
        content: String,
        priority: u32,
    }

    #[test]
    fn view_user_data_attach_and_retrieve() {
        let view = View::new().user_data(TestRegistration {
            content: "tooltip text".into(),
            priority: 10,
        });

        let data = view.get_user_data::<TestRegistration>();
        assert!(data.is_some());
        let data = data.unwrap();
        assert_eq!(data.content, "tooltip text");
        assert_eq!(data.priority, 10);
    }

    #[test]
    fn view_user_data_wrong_type_returns_none() {
        let view = View::new().user_data(42u32);

        assert!(view.get_user_data::<u32>().is_some());
        assert!(view.get_user_data::<String>().is_none());
        assert!(view.get_user_data::<i32>().is_none());
    }

    #[test]
    fn view_user_data_default_none() {
        let view = View::new();
        assert!(view.get_user_data::<TestRegistration>().is_none());
    }

    #[test]
    fn view_user_data_replaces_previous() {
        let view = View::new()
            .user_data("first".to_string())
            .user_data("second".to_string());

        let data = view.get_user_data::<String>();
        assert_eq!(data, Some(&"second".to_string()));
    }

    #[test]
    fn view_user_data_different_types_coexist() {
        let view = View::new()
            .user_data(42u32)
            .user_data("also a string".to_string());

        assert_eq!(view.get_user_data::<u32>(), Some(&42));
        assert_eq!(
            view.get_user_data::<String>(),
            Some(&"also a string".to_string())
        );
    }

    #[test]
    fn view_user_data_in_builder_chain() {
        let view = View::new()
            .key("tooltip-trigger")
            .user_data(TestRegistration {
                content: "help text".into(),
                priority: 5,
            })
            .text("Hover me")
            .on_click(|| {});

        assert_eq!(view.get_key(), Some("tooltip-trigger"));
        assert!(view.get_user_data::<TestRegistration>().is_some());
        assert!(view.text_content().is_some());
        assert!(view.handlers().is_some());
    }

    // === Interactive Tests ===

    #[test]
    fn view_is_interactive_default_false() {
        let view = View::new();
        assert!(!view.is_interactive());
    }

    #[test]
    fn view_is_interactive_with_hover_style() {
        let view = View::new().hover_style(StyleOverride::new().background(Color::RED));
        assert!(view.is_interactive());
    }

    #[test]
    fn view_is_interactive_with_pressed_style() {
        let view = View::new().pressed_style(StyleOverride::new().background(Color::BLUE));
        assert!(view.is_interactive());
    }

    #[test]
    fn view_is_interactive_with_user_data() {
        let view = View::new().user_data(42u32);
        assert!(view.is_interactive());
    }

    #[test]
    fn view_is_interactive_with_both() {
        let view = View::new()
            .hover_style(StyleOverride::new().background(Color::RED))
            .user_data("tooltip registration");
        assert!(view.is_interactive());
    }

    // === Font Family Tests ===

    #[test]
    fn view_font_family_sets_text_content() {
        let view = View::new().text("Hi").font_family("Inter");
        let tc = view.text_content().expect("should have text content");
        assert_eq!(tc.font_family, Some("Inter".to_string()));
    }

    #[test]
    fn view_font_family_creates_text_content_if_none() {
        let view = View::new().font_family("Inter");
        let tc = view.text_content().expect("should have text content");
        assert_eq!(tc.font_family, Some("Inter".to_string()));
    }

    // === Letter Spacing Tests ===

    #[test]
    fn view_letter_spacing_builder() {
        let view = View::new().text("Test").letter_spacing(2.0);
        let tc = view.text_content().expect("should have text content");
        assert!((tc.letter_spacing - 2.0).abs() < 0.001);
    }

    #[test]
    fn view_negative_letter_spacing() {
        let view = View::new().text("TIGHT").letter_spacing(-0.5);
        let tc = view.text_content().expect("should have text content");
        assert!(tc.letter_spacing < 0.0);
    }

    #[test]
    fn view_letter_spacing_creates_text_content_if_none() {
        let view = View::new().letter_spacing(1.5);
        let tc = view.text_content().expect("should have text content");
        assert!((tc.letter_spacing - 1.5).abs() < 0.001);
    }

    // === Ripple / Reveal Builder Tests ===

    #[test]
    fn view_ripple_sets_style_color() {
        let color = Color::WHITE.with_alpha(0.12);
        let view = View::new().ripple(color);
        assert_eq!(view.style.ripple_color, Some(color));
    }

    #[test]
    fn view_reveal_highlight_sets_style_color() {
        let color = Color::WHITE.with_alpha(0.08);
        let view = View::new().reveal_highlight(color);
        assert_eq!(view.style.reveal_color, Some(color));
    }

    #[test]
    fn view_ripple_and_reveal_chainable() {
        let view = View::new()
            .key("btn")
            .ripple(Color::WHITE.with_alpha(0.12))
            .reveal_highlight(Color::WHITE.with_alpha(0.08));

        assert!(view.style.ripple_color.is_some());
        assert!(view.style.reveal_color.is_some());
    }

    // =========================================================================
    // Font Style Tests
    // =========================================================================

    #[test]
    fn view_text_style_sets_font_style() {
        let view = View::new()
            .text("Italic text")
            .text_style(FontStyle::Italic);
        let tc = view.text_content.as_ref().unwrap();
        assert_eq!(tc.style, Some(FontStyle::Italic));
    }

    #[test]
    fn view_text_style_oblique() {
        let view = View::new().text("Oblique").text_style(FontStyle::Oblique);
        let tc = view.text_content.as_ref().unwrap();
        assert_eq!(tc.style, Some(FontStyle::Oblique));
    }

    #[test]
    fn view_text_italic_shorthand() {
        let view = View::new().text("Italic").text_italic();
        let tc = view.text_content.as_ref().unwrap();
        assert_eq!(tc.style, Some(FontStyle::Italic));
    }

    #[test]
    fn view_text_italic_creates_text_content() {
        // text_italic should create TextContent if none exists
        let view = View::new().text_italic();
        let tc = view.text_content.as_ref().unwrap();
        assert_eq!(tc.style, Some(FontStyle::Italic));
    }

    #[test]
    fn view_text_bold_and_italic_chainable() {
        let view = View::new().text("Bold Italic").text_bold().text_italic();
        let tc = view.text_content.as_ref().unwrap();
        assert_eq!(tc.weight, Some(FontWeight::Bold));
        assert_eq!(tc.style, Some(FontStyle::Italic));
    }

    // HDR tests

    #[test]
    fn view_hdr_content() {
        let view = View::new().hdr_content(true);
        assert!(view.style.hdr_content);
    }

    #[test]
    fn view_exposure() {
        let view = View::new().exposure(1.5);
        assert_eq!(view.style.exposure, 1.5);
    }

    #[test]
    fn view_hdr_content_with_exposure() {
        let view = View::new().hdr_content(true).exposure(2.0);
        assert!(view.style.hdr_content);
        assert_eq!(view.style.exposure, 2.0);
    }

    /// `View` and `Style` are passed by value through fluent builder chains, so
    /// unoptimized debug builds materialize a stack copy at every chained call.
    /// Rare large payloads (`Shape::Polygon`, `Style::inline_material`,
    /// `View::text_content`, `View::a11y`) stay boxed so a builder chain cannot
    /// quietly grow back into multi-kilobyte per-call stack frames (and overflow
    /// Windows' 1 MiB main thread stack).
    #[test]
    fn view_and_style_stay_compact() {
        use std::mem::size_of;

        let shape = size_of::<crate::api::Shape>();
        let style = size_of::<Style>();
        let view = size_of::<View>();
        let quad = size_of::<crate::api::Quad>();

        assert!(
            shape <= 32,
            "Shape grew to {shape} B (budget 32 B); box any large variant payload"
        );
        assert!(
            style <= 1024,
            "Style grew to {style} B (budget 1024 B); box rare large fields instead of inlining them"
        );
        assert!(
            view <= 1344,
            "View grew to {view} B (budget 1344 B); box rare large fields instead of inlining them"
        );
        assert!(
            quad <= 1088,
            "Quad grew to {quad} B (budget 1088 B); keep Style and Quad compact"
        );
    }

    #[test]
    fn default_view_does_not_allocate_a11y_or_text() {
        let view = View::new();
        assert!(view.text_content.is_none());
        assert!(view.a11y.is_none());
        assert_eq!(view.a11y().role, crate::a11y::Role::GenericContainer);
        assert!(view.a11y().label.is_none());
        assert!(!view.a11y().disabled);
        assert!(!view.a11y().hidden);
        assert_eq!(view.a11y().live, crate::a11y::Live::Off);
    }
}
