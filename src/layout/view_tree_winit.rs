//! Winit integration methods for ViewTree.
//!
//! This module contains methods for handling winit window events,
//! extracted from view_tree.rs for maintainability.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use web_time::Instant;

use crate::api::PlatformOutput;
use crate::api::events::{
    GesturePhase, KeyEvent, MagnifyEvent, Modifiers, PointerEvent, PointerEventKind, PointerType,
    ScrollEvent, ScrollPhase,
};
use crate::api::shortcuts::Key;

use super::view_tree::ViewTree;
use super::view_tree_events::ScrollDelivery;

/// Max gap between a finger-lift `Ended` and the momentum-begin `Started` for the
/// latter to be classified as OS momentum rather than a fresh touch.
///
/// macOS emits the momentum-begin in the same burst as the lift (observed ≤8ms),
/// so this is generous; the [delta gate](MOMENTUM_BEGIN_MIN_DELTA) is the real
/// discriminator. See [`ScrollEvent::momentum`].
const MOMENTUM_BEGIN_GAP: f32 = 0.1; // 100ms

/// Minimum first-event delta (logical px) for a post-lift `Started` to count as
/// momentum-begin rather than a finger touch-down.
///
/// This is the signal that separates OS momentum from a reversal / re-touch: a
/// finger touch-down reports ~0 movement on its first event (you've placed
/// fingers, not moved them), while OS momentum begins at the flick's velocity.
/// Ground-truthed on a macOS trackpad: touch-down `Started` carried ≤4px,
/// momentum-begin `Started` carried ≥60px. Without this gate the gap heuristic
/// latches `momentum=true` across a reversing scrub (each re-touch lands within
/// the gap of the previous glide's `Ended`), and the misflagged active drag gets
/// dropped at an overscrolled edge — a tangible scroll halt.
const MOMENTUM_BEGIN_MIN_DELTA: f32 = 8.0;

/// Byte radius of the surrounding-text window published to platform text
/// services, each side of the caret. Generous enough for sentence-level
/// autocorrect context, small enough that huge documents aren't cloned into
/// [`PlatformOutput`] on every input event.
const IME_SURROUNDING_RADIUS: usize = 512;

/// Movement (logical px) a touch may drift from its touch-down point before it
/// stops being a tap and the drag arbitration in
/// [`ViewTree::handle_touch`] runs. Matches Android's `ViewConfiguration`
/// touch slop (8dp); iOS uses a similar ~10pt allowance.
pub(super) const TOUCH_SLOP: f32 = 8.0;

/// Hold duration before a stationary touch within `TOUCH_SLOP` fires
/// [`View::on_long_press`](crate::api::View::on_long_press). Matches the
/// evdev touch recognizer's default (`500 ms`) and Android/iOS conventions.
pub const LONG_PRESS_DURATION: Duration = Duration::from_millis(500);

/// Internal `InteractionContext` timer key for the active touch long-press.
const TOUCH_LONG_PRESS_TIMER_KEY: &str = "__lumina_touch_long_press";

/// Which axis a drag from the touch-down point is travelling along, used to
/// tell a pan recognizer and a scroller apart when both want the sequence.
/// Ties go to the cross axis of nothing in particular — a perfectly diagonal
/// drag reports [`PanAxis::Vertical`], matching the recognizer's own race,
/// which requires the tracked axis to be the strictly larger one.
fn drag_axis(dx: f32, dy: f32) -> crate::api::PanAxis {
    if dx.abs() > dy.abs() {
        crate::api::PanAxis::Horizontal
    } else {
        crate::api::PanAxis::Vertical
    }
}

/// The in-flight touch sequence for the single-pointer touch model.
///
/// The first finger down owns the pointer stream; additional fingers are
/// ignored until it lifts. Multi-touch gestures (pinch zoom) are a future
/// primitive.
#[derive(Debug, Clone)]
pub(super) struct TouchSequence {
    /// Platform finger id that owns the pointer stream.
    id: u64,
    /// Touch-down position (logical px); [`TOUCH_SLOP`] is measured from here.
    start: (f32, f32),
    /// Previous event position; scroll deltas are the movement between events.
    last: (f32, f32),
    /// What the sequence has resolved into.
    mode: TouchMode,
    /// Flipped to `true` when the `InteractionContext` long-press timer matures.
    long_press_due: Rc<Cell<bool>>,
    /// Guard ensuring long press fires at most once per touch sequence.
    long_press_fired: bool,
}

/// How a touch sequence is currently interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TouchMode {
    /// Within slop of the touch-down: releasing here is a tap (click).
    Tap,
    /// A widget owns the gesture (pointer capture or drag-and-drop): pointer
    /// events keep flowing to it and the sequence is never stolen for
    /// scrolling.
    Owned,
    /// A scroll container stole the gesture: finger movement drives
    /// [`ScrollEvent`]s and the pressed child's click was cancelled.
    Scrolling,
}

/// Outcome of [`ViewTree::handle_window_event`]: whether the tree consumed
/// the event, plus any platform feedback to apply to the window.
///
/// `consumed` surfaces what the inner dispatches already report
/// individually (`handle_key_event`, `handle_pointer_event`,
/// `handle_scroll_event`, `handle_magnify_event`): a focused view, an
/// overlay, or an engine interaction (drag cancel, focus trap) took the
/// event. Embedders use it to decide whether app-level fallbacks — global
/// shortcuts, system back — should still run; without it they would fire
/// on top of whatever the tree just did with the same event. Dispatches
/// that do not report consumption (IME, touch) leave it `false`.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct EventResponse {
    /// Whether a view or engine interaction consumed the event.
    pub consumed: bool,
    /// Platform feedback (cursor, IME state) to apply to the window, when
    /// the event is one the tree handles at all.
    pub output: Option<PlatformOutput>,
}

/// Platform text-input state of the focused view.
///
/// Produced by [`ViewTree::focused_ime`]; `Some` means the focused view
/// accepts IME input (it has an `on_ime` handler).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FocusedIme {
    /// Content type the view declared via
    /// [`View::ime_content`](crate::api::View::ime_content), if any.
    pub content_type: Option<crate::api::ime::ImeContentType>,
    /// Window of the field's text around the caret. `None` for password
    /// fields and views that render no caret/selection.
    pub surrounding_text: Option<crate::api::ime::ImeSurroundingText>,
}

/// Builds the surrounding-text window from a view's rendered text content.
///
/// Searches the view's subtree for the text node carrying edit state
/// (widgets attach [`TextEditInfo`](crate::api::text_content::TextEditInfo)
/// to the text they render). The window anchors at the caret; the text is
/// the *display* text, so drivers must not sync it mid-composition (it
/// would contain the preedit).
fn surrounding_text_of_view(
    view: &crate::api::View,
) -> Option<crate::api::ime::ImeSurroundingText> {
    let (text, edit) = find_edit_text(view)?;

    let selection = edit
        .selection
        .as_ref()
        .map(|s| (s.anchor.min(s.active), s.anchor.max(s.active)))
        .or_else(|| edit.caret.as_ref().map(|c| (c.byte_offset, c.byte_offset)))?;

    let (offset, window) =
        crate::api::ime_driver::window_around(text, selection.1, IME_SURROUNDING_RADIUS);
    // A selection larger than the window can't be represented in a platform
    // mirror; clamp it to what the window covers.
    let window_end = offset + window.len();
    let selection = (
        selection.0.clamp(offset, window_end),
        selection.1.clamp(offset, window_end),
    );

    Some(crate::api::ime::ImeSurroundingText {
        offset,
        text: window.to_string(),
        selection,
    })
}

/// Depth-first search for the text content carrying edit state, prioritizing
/// the view with an active caret (for multi-line virtualized editors where
/// sibling lines carry `TextEditInfo { caret: None, .. }` for hit-testing),
/// then a selection, then any edit info.
fn find_edit_text(
    view: &crate::api::View,
) -> Option<(&str, &crate::api::text_content::TextEditInfo)> {
    fn search<'a>(
        view: &'a crate::api::View,
        best: &mut Option<(u8, &'a str, &'a crate::api::text_content::TextEditInfo)>,
    ) {
        if let Some(tc) = view.text_content.as_ref()
            && let Some(edit) = tc.edit_info.as_ref()
        {
            let rank = if edit.caret.is_some() {
                3
            } else if edit.selection.is_some() {
                2
            } else {
                1
            };
            if best.as_ref().is_none_or(|(r, _, _)| rank > *r) {
                *best = Some((rank, &tc.text, edit));
                if rank == 3 {
                    return;
                }
            }
        }
        for child in &view.children {
            search(child, best);
            if best.as_ref().is_some_and(|(r, _, _)| *r == 3) {
                return;
            }
        }
    }

    let mut best = None;
    search(view, &mut best);
    best.map(|(_, text, edit)| (text, edit))
}

impl ViewTree {
    // ==========================================================================
    // Winit Integration
    // ==========================================================================

    /// Sets the scale factor for physical-to-logical coordinate conversion.
    ///
    /// This is automatically called by [`handle_window_event`](Self::handle_window_event)
    /// when receiving `ScaleFactorChanged` events, but can be set manually if needed.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Set scale factor manually (e.g., from window creation)
    /// view_tree.set_scale_factor(2.0);
    /// ```
    #[inline]
    pub fn set_scale_factor(&mut self, scale: f32) {
        let changed = (self.scale_factor - scale).abs() > f32::EPSILON;
        self.scale_factor = scale;
        self.layout.set_scale_factor(scale);
        if changed && let Some(root) = self.root_node {
            self.layout.reround(root);
            self.update_cached_bounds();
        }
        // Overlay trees share this tree's framebuffer and therefore its
        // device pixel grid; keep already-attached overlays in step (newly
        // attached ones are stamped in `set_overlay`).
        for overlay in &mut self.overlays {
            overlay.tree.set_scale_factor(scale);
        }
        for mask_tree in self.mask_trees.values_mut() {
            mask_tree.set_scale_factor(scale);
        }
        if let Some(st) = self.screen_transition.as_deref_mut() {
            st.outgoing.set_scale_factor(scale);
            st.incoming.set_scale_factor(scale);
        }
    }

    /// Returns the current scale factor.
    #[inline]
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Sets the pixels-per-line multiplier for mouse wheel `LineDelta` conversion.
    ///
    /// Mouse wheels report scroll in discrete "lines." This multiplier converts
    /// lines to pixel deltas before dispatching as `ScrollEvent`. The default
    /// is platform-specific:
    /// - macOS: 36.0
    /// - Windows: 60.0
    /// - Linux: 48.0
    /// - WASM: 100.0
    ///
    /// Override this if your app has a specific line height or if you want to
    /// match a particular native application's scroll speed.
    #[inline]
    pub fn set_line_delta_multiplier(&mut self, multiplier: f32) {
        self.line_delta_multiplier = multiplier;
    }

    /// Returns the current pixels-per-line multiplier for mouse wheel conversion.
    #[inline]
    pub fn line_delta_multiplier(&self) -> f32 {
        self.line_delta_multiplier
    }

    /// Reconstructs whether a scroll event is OS-provided momentum from the gesture
    /// lifecycle, given `gap` (seconds since the previous scroll event) and
    /// `delta_mag` (the event's movement magnitude in logical px).
    ///
    /// winit collapses macOS `NSEvent.momentumPhase` into plain `TouchPhase`, so the
    /// momentum signal is rebuilt from ordering, timing, and movement: macOS emits
    /// the momentum stream as a `Started` (momentumPhase `Began`) immediately after
    /// the finger-lift `Ended`, then `Moved`s, then a final `Ended`. A *touch-down*
    /// also produces a `Started` right after a prior gesture, so the
    /// [delta gate](MOMENTUM_BEGIN_MIN_DELTA) is what tells them apart: the momentum
    /// `Started` already carries the flick's velocity, while a touch-down reports ~0
    /// movement. This is the only place that sees the full, ordered phase stream.
    ///
    /// This runs on every platform and keys purely on the event *shape* — there is
    /// no OS branch. macOS is simply the source that exhibits this lifecycle today;
    /// any input that emits the same `Started`-after-lift-carrying-velocity shape is
    /// detected identically, and one that doesn't leaves `momentum` false (the
    /// physics then supplies its own momentum from estimated velocity). The bias is
    /// deliberate: it demands positive evidence to call something momentum, so an
    /// unrecognized source degrades to the fallback rather than misreading an active
    /// drag (the expensive failure).
    ///
    /// Returns the raw momentum flag (the caller gates it on `precise`, since momentum
    /// is always precise) and advances `last_scroll_phase`/`scroll_momentum`.
    pub(super) fn track_scroll_momentum(
        &mut self,
        phase: ScrollPhase,
        gap: f32,
        delta_mag: f32,
    ) -> bool {
        let momentum = match phase {
            ScrollPhase::Started => {
                // Momentum-begin: trails a lift within a frame AND already carries the
                // flick's velocity. The delta gate is essential — a reversal/re-touch
                // also trails the previous glide's `Ended` within the gap, but begins
                // at ~0 movement, so it (correctly) stays an active gesture.
                self.scroll_momentum = self.last_scroll_phase == ScrollPhase::Ended
                    && gap < MOMENTUM_BEGIN_GAP
                    && delta_mag >= MOMENTUM_BEGIN_MIN_DELTA;
                self.scroll_momentum
            }
            ScrollPhase::Moved => self.scroll_momentum, // carry
            ScrollPhase::Ended => {
                // The finger-lift `Ended` carries false; a momentum-stream `Ended`
                // carries true. Either way momentum is over after this event.
                let was_momentum = self.scroll_momentum;
                self.scroll_momentum = false;
                was_momentum
            }
            ScrollPhase::Cancelled => {
                self.scroll_momentum = false;
                false
            }
            ScrollPhase::Unknown => false,
        };
        self.last_scroll_phase = phase;
        momentum
    }

    /// Returns `PlatformOutput` with cursor style and IME state based on interaction state.
    ///
    /// This is used internally by [`handle_window_event`](Self::handle_window_event)
    /// to provide cursor and IME feedback after input events.
    /// Checks both the main tree and overlay trees for the hovered/focused view.
    pub fn platform_output(&self, state: &super::InteractionContext) -> PlatformOutput {
        // Cursor override (e.g., during drag operations) takes precedence
        let cursor = if let Some(override_cursor) = state.cursor_override() {
            override_cursor
        } else {
            // The hover path belongs to one tree; overlays are checked first
            // (front to back) since they render on top.
            state
                .hovered()
                .and_then(|key| {
                    self.overlays
                        .iter()
                        .rev()
                        .find(|o| o.tree.find_view_by_key(key).is_some())
                        .map(|o| o.tree.hovered_cursor(state))
                })
                .unwrap_or_else(|| self.hovered_cursor(state))
        };

        let focused_ime_target = self.focused_ime_view(state);
        let ime = focused_ime_target.and_then(|(tree, id)| tree.ime_state_of_view(id));
        let ime_field_identity =
            focused_ime_target.and_then(|(tree, id)| tree.ime_field_identity_of_view(id));

        PlatformOutput {
            cursor: Some(cursor),
            ime_allowed: ime.is_some(),
            // Caret and selection geometry come from text shaping in the
            // compositor's render path; the Renderer joins them in.
            ime_cursor_rect: None,
            ime_selection_rects: None,
            ime_content_type: ime.as_ref().and_then(|i| i.content_type),
            ime_summon: ime.is_some() && state.take_ime_summon(),
            ime_surrounding_text: ime.and_then(|i| i.surrounding_text),
            ime_field_identity,
        }
    }

    /// Returns whether the currently focused view has an IME handler.
    ///
    /// This checks both overlay trees and the main tree. When `true`,
    /// the window should enable IME input via `window.set_ime_allowed(true)`.
    pub fn focused_view_wants_ime(&self, state: &super::InteractionContext) -> bool {
        self.focused_ime(state).is_some()
    }

    /// Returns the platform text-input state of the focused view, or `None`
    /// when the focused view has no IME handler (or nothing is focused).
    ///
    /// This checks both overlay trees and the main tree. Platform drivers
    /// receive the same data through
    /// [`PlatformOutput`](crate::api::PlatformOutput); this accessor exists
    /// for embedders composing the layers manually.
    pub fn focused_ime(&self, state: &super::InteractionContext) -> Option<FocusedIme> {
        let (tree, id) = self.focused_ime_view(state)?;
        tree.ime_state_of_view(id)
    }

    /// Returns the accessibility identity of the focused editable view, or
    /// `None` when no IME-enabled view is focused.
    pub(crate) fn focused_ime_identity(
        &self,
        state: &super::InteractionContext,
    ) -> Option<crate::api::ime::ImeFieldIdentity> {
        let (tree, id) = self.focused_ime_view(state)?;
        tree.ime_field_identity_of_view(id)
    }

    /// Finds the focused view across overlay trees (front-to-back) and the main tree.
    fn focused_ime_view(
        &self,
        state: &super::InteractionContext,
    ) -> Option<(&Self, crate::api::ViewId)> {
        let focused_key = state.focused()?;

        // Check overlay trees first (front-to-back)
        for overlay in self.overlays.iter().rev() {
            if let Some(id) = overlay.tree.find_view_by_key(focused_key) {
                return Some((&overlay.tree, id));
            }
        }

        // Fall back to main tree
        let id = self.find_view_by_key(focused_key)?;
        Some((self, id))
    }

    /// Builds the [`ImeFieldIdentity`](crate::api::ime::ImeFieldIdentity) for a
    /// view with an IME handler, or `None` if it has no IME handler.
    fn ime_field_identity_of_view(
        &self,
        view_id: crate::api::ViewId,
    ) -> Option<crate::api::ime::ImeFieldIdentity> {
        use crate::a11y::{Role, published_attrs};
        use crate::api::ime::ImeFieldIdentity;

        let view = self.view_at(view_id)?;
        let has_handler = view.handlers.as_ref().is_some_and(|h| h.on_ime.is_some());
        if !has_handler {
            return None;
        }

        let attrs = published_attrs(view);
        let label = attrs.label.clone().or_else(|| {
            let caption_key = attrs.labelled_by.as_deref()?;
            let caption_id = self.find_view_by_key(caption_key)?;
            let caption = self.view_at(caption_id)?;
            let caption_attrs = published_attrs(caption);
            caption_attrs
                .published_value()
                .map(std::borrow::Cow::into_owned)
                .or_else(|| caption_attrs.label.clone())
        });
        let role = match attrs.role {
            Role::GenericContainer | Role::TextField => None,
            other => Some(other),
        };
        let direction = Some(
            attrs
                .direction
                .unwrap_or_else(|| self.resolved_direction(view_id)),
        );

        Some(ImeFieldIdentity {
            label,
            description: attrs.description.clone(),
            placeholder: attrs.placeholder.clone(),
            read_only: !attrs.editable,
            required: attrs.required,
            disabled: attrs.disabled,
            role,
            has_popup: attrs.has_popup,
            expanded: attrs.expanded,
            direction,
        })
    }

    /// Builds the [`FocusedIme`] state for a view, or `None` if it has no
    /// IME handler.
    fn ime_state_of_view(&self, view_id: crate::api::ViewId) -> Option<FocusedIme> {
        use crate::api::ime::ImeContentKind;

        let view = self.view_at(view_id)?;
        let has_handler = view.handlers.as_ref().is_some_and(|h| h.on_ime.is_some());
        if !has_handler {
            return None;
        }

        let content_type = view.ime_content;
        // Password text never leaves the widget: no surrounding-text window,
        // so platform text services can't mirror or learn from it.
        let is_password = content_type.is_some_and(|c| c.kind == ImeContentKind::Password);
        let surrounding_text = if is_password {
            None
        } else {
            surrounding_text_of_view(view)
        };

        Some(FocusedIme {
            content_type,
            surrounding_text,
        })
    }

    /// Handles winit window events, converting and dispatching to the appropriate handlers.
    ///
    /// This method eliminates the boilerplate of manually converting winit events to
    /// lumina events. It handles:
    ///
    /// - `ScaleFactorChanged` - updates internal scale factor
    /// - `ModifiersChanged` - tracks modifier key state
    /// - `CursorMoved` - dispatches pointer move events
    /// - `MouseInput` - dispatches pointer down/up events with click counting
    /// - `MouseWheel` - dispatches scroll events
    /// - `PinchGesture` - dispatches magnify (pinch-to-zoom) events
    /// - `KeyboardInput` - dispatches key events
    /// - `Ime` - dispatches IME composition events
    ///
    /// Returns an [`EventResponse`]: `output` is `Some` if the event was one
    /// the tree handles (cursor changes and other platform feedback), and
    /// `consumed` reports whether a view or engine interaction took the
    /// event — the signal that app-level fallbacks should stand down.
    ///
    /// # Example
    ///
    /// ```ignore
    /// fn window_event(&mut self, event: WindowEvent) {
    ///     // Renderer handles its concerns (resize, scale factor, cursor for late-latching)
    ///     if let Some(renderer) = &mut self.renderer {
    ///         renderer.handle_window_event(&event);
    ///     }
    ///
    ///     // ViewTree handles its concerns (input dispatch, interaction state)
    ///     if let Some(tree) = &mut self.view_tree {
    ///         let response = tree.handle_window_event(&mut self.interaction_state, &event);
    ///         if let Some(cursor) = response.output.and_then(|o| o.cursor) {
    ///             window.set_cursor(cursor.to_winit());
    ///         }
    ///     }
    /// }
    /// ```
    pub fn handle_window_event(
        &mut self,
        state: &mut super::InteractionContext,
        event: &winit::event::WindowEvent,
    ) -> EventResponse {
        crate::api::batch(|| self.handle_window_event_batched(state, event))
    }

    fn handle_window_event_batched(
        &mut self,
        state: &mut super::InteractionContext,
        event: &winit::event::WindowEvent,
    ) -> EventResponse {
        let _span = tracing::trace_span!("ViewTree::handle_window_event").entered();
        use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
        use winit::keyboard::PhysicalKey;

        match event {
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.set_scale_factor(*scale_factor as f32);
                self.response(state, false)
            }

            WindowEvent::ModifiersChanged(modifiers) => {
                let mods = modifiers.state();
                self.modifiers = Modifiers {
                    shift: mods.shift_key(),
                    ctrl: mods.control_key(),
                    alt: mods.alt_key(),
                    meta: mods.super_key(),
                };
                self.response(state, false)
            }

            WindowEvent::CursorMoved { position, .. } => {
                // Convert physical to logical coordinates
                let x = position.x as f32 / self.scale_factor;
                let y = position.y as f32 / self.scale_factor;
                self.cursor_position = (x, y);

                let event = self.mouse_pointer_event(0);
                let consumed = self.handle_pointer_event(state, event, PointerEventKind::Move);
                self.response(state, consumed)
            }

            WindowEvent::CursorLeft { .. } => {
                let event = self.mouse_pointer_event(0);
                self.clear_hover(state, &event);
                self.response(state, false)
            }

            WindowEvent::MouseInput {
                state: element_state,
                button,
                ..
            } => {
                let button_num = match button {
                    MouseButton::Left => 0,
                    MouseButton::Right => 1,
                    MouseButton::Middle => 2,
                    MouseButton::Back => 3,
                    MouseButton::Forward => 4,
                    MouseButton::Other(n) => *n as u8,
                };

                // Track button state
                if button_num < 8 {
                    match element_state {
                        ElementState::Pressed => self.buttons_down |= 1 << button_num,
                        ElementState::Released => self.buttons_down &= !(1 << button_num),
                    }
                }

                let kind = match element_state {
                    ElementState::Pressed => PointerEventKind::Down,
                    ElementState::Released => PointerEventKind::Up,
                };

                let event = self.mouse_pointer_event(button_num);
                let consumed = self.handle_pointer_event(state, event, kind);
                self.response(state, consumed)
            }

            WindowEvent::MouseWheel { delta, phase, .. } => {
                use winit::event::TouchPhase;

                let (delta_x, delta_y, precise) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => {
                        let m = self.line_delta_multiplier;
                        (*x * m, *y * m, false)
                    }
                    MouseScrollDelta::PixelDelta(pos) => (pos.x as f32, pos.y as f32, true),
                };

                // winit's `TouchPhase` has no `Unknown` variant: Web, Windows,
                // X11, and mouse-wheel backends report `TouchPhase::Moved` with
                // no preceding `Started` or trailing `Ended`. Only map
                // `Moved`/`Ended` to phased events while a `Started` gesture is
                // open; otherwise emit `ScrollPhase::Unknown` so phaseless
                // wheels never latch permanently onto the first scroller.
                let in_phased_gesture = matches!(
                    self.last_scroll_phase,
                    ScrollPhase::Started | ScrollPhase::Moved
                );
                let scroll_phase = match phase {
                    TouchPhase::Started => ScrollPhase::Started,
                    TouchPhase::Moved if in_phased_gesture => ScrollPhase::Moved,
                    TouchPhase::Ended if in_phased_gesture => ScrollPhase::Ended,
                    TouchPhase::Cancelled => ScrollPhase::Cancelled,
                    TouchPhase::Moved | TouchPhase::Ended => ScrollPhase::Unknown,
                };

                // Reconstruct OS momentum from the event lifecycle (winit collapses
                // macOS `NSEvent.momentumPhase` into plain `TouchPhase`). The time
                // read stays here; the state machine is a pure, testable helper.
                let now = Instant::now();
                let gap = now.duration_since(self.last_scroll_at).as_secs_f32();
                let delta_mag = (delta_x * delta_x + delta_y * delta_y).sqrt();
                let momentum = self.track_scroll_momentum(scroll_phase, gap, delta_mag);
                self.last_scroll_at = now;

                let scroll_event = ScrollEvent {
                    x: self.cursor_position.0,
                    y: self.cursor_position.1,
                    delta_x,
                    delta_y,
                    precise,
                    phase: scroll_phase,
                    // OS momentum is always delivered as precise pixel deltas; gating
                    // on `precise` keeps line-based mouse wheels from ever being
                    // misread as momentum regardless of their phase sequence.
                    momentum: momentum && precise,
                    modifiers: self.modifiers,
                };
                let consumed = self.handle_scroll_event(state, scroll_event);
                self.response(state, consumed)
            }

            WindowEvent::Touch(touch) => {
                let x = touch.location.x as f32 / self.scale_factor;
                let y = touch.location.y as f32 / self.scale_factor;
                self.handle_touch(state, touch.id, touch.phase, x, y);
                self.response(state, false)
            }

            WindowEvent::KeyboardInput {
                event: key_input, ..
            } => {
                let mut consumed = false;

                // Dispatch physical key event (Down/Up) for shortcuts and navigation
                if let PhysicalKey::Code(code) = key_input.physical_key
                    && let Some(key) = Key::from_winit(code)
                {
                    let key_event = match key_input.state {
                        ElementState::Pressed => KeyEvent::down(key, self.modifiers),
                        ElementState::Released => KeyEvent::up(key, self.modifiers),
                    };
                    consumed |= self.handle_key_event(state, key_event);
                }

                // On key press, also dispatch character input from the produced text.
                // This enables text input without requiring IME to be enabled.
                if key_input.state == ElementState::Pressed
                    && let Some(ref text) = key_input.text
                {
                    for ch in text.chars() {
                        let char_event = KeyEvent::char(ch, self.modifiers);
                        consumed |= self.handle_key_event(state, char_event);
                    }
                }

                // Tab/arrow keys can change focus, which affects IME state
                self.response(state, consumed)
            }

            WindowEvent::PinchGesture { delta, phase, .. } => {
                use winit::event::TouchPhase;

                let gesture_phase = match phase {
                    TouchPhase::Started => GesturePhase::Started,
                    TouchPhase::Moved => GesturePhase::Changed,
                    TouchPhase::Ended => GesturePhase::Ended,
                    TouchPhase::Cancelled => GesturePhase::Cancelled,
                };

                let magnify_event = MagnifyEvent {
                    x: self.cursor_position.0,
                    y: self.cursor_position.1,
                    delta: *delta as f32,
                    phase: gesture_phase,
                    modifiers: self.modifiers,
                };
                let consumed = self.handle_magnify_event(state, magnify_event);
                self.response(state, consumed)
            }

            // On wasm, winit never emits `Ime` events (its web backend has no
            // IME support); text input arrives through the hidden-input driver
            // (`web::WebIme`), which the Renderer drains into
            // `handle_ime_event` from `dispatch_event`.
            #[cfg(not(target_arch = "wasm32"))]
            WindowEvent::Ime(ime) => {
                use crate::api::ime::ImeEvent;
                let ime_event = ImeEvent::from_winit(ime);
                self.handle_ime_event(state, ime_event);
                self.response(state, false)
            }

            _ => EventResponse::default(),
        }
    }

    /// Bundles the dispatch result with the current platform output — every
    /// handled event reports the *current* IME state (see
    /// `modifiers_changed_reports_current_ime_state`).
    pub(super) fn response(
        &self,
        state: &super::InteractionContext,
        consumed: bool,
    ) -> EventResponse {
        EventResponse {
            consumed,
            output: Some(self.platform_output(state)),
        }
    }

    /// Translates one touch contact event into pointer and scroll dispatch.
    ///
    /// This is the single-pointer touch model: the first finger down owns the
    /// pointer stream; additional fingers are ignored until it lifts.
    /// Coordinates are logical pixels.
    ///
    /// - `Started` seats hover/hit state with a synthetic move, then presses
    ///   ([`PointerType::Touch`], button 0) — a tap focuses and clicks exactly
    ///   like a mouse press, and double-taps count like double-clicks.
    /// - `Moved` within `TOUCH_SLOP` keeps delivering pointer moves
    ///   (captured widgets like scrollbar thumbs track the finger). Past slop
    ///   the sequence resolves once: a gesture-owning widget keeps it, else a
    ///   scroll container that consumes the movement steals it — the pressed
    ///   child's click is cancelled and finger movement drives
    ///   [`ScrollEvent`]s with gesture phases, so the scroll physics supply
    ///   velocity estimation and flick momentum.
    /// - `Ended` releases (click synthesis runs through the normal
    ///   press-drag-cancel path) or, when scrolling, ends the scroll gesture
    ///   so momentum begins.
    /// - `Cancelled` aborts the sequence: pressed state clears, no click
    ///   fires.
    ///
    /// [`handle_window_event`](Self::handle_window_event) calls this for
    /// `WindowEvent::Touch`; embedders with their own touch source (e.g.
    /// native Android) can call it directly.
    pub fn handle_touch(
        &mut self,
        state: &mut super::InteractionContext,
        id: u64,
        phase: winit::event::TouchPhase,
        x: f32,
        y: f32,
    ) {
        crate::api::batch(|| self.handle_touch_batched(state, id, phase, x, y));
    }

    /// Dispatches a pending touch long-press if its [`LONG_PRESS_DURATION`]
    /// timer matured while the finger remained within touch slop.
    ///
    /// Called automatically by [`Renderer::layout_view_tree`](crate::Renderer::layout_view_tree)
    /// and on touch moves within slop; standalone `ViewTree` callers that drive
    /// [`InteractionContext::tick_timers`](super::InteractionContext::tick_timers)
    /// can call this directly after ticking timers. Returns `true` if a view
    /// consumed the long-press gesture.
    pub fn poll_touch_long_press(&mut self, state: &mut super::InteractionContext) -> bool {
        let pos = match self.active_touch.as_ref() {
            Some(seq)
                if seq.mode == TouchMode::Tap
                    && !seq.long_press_fired
                    && seq.long_press_due.replace(false) =>
            {
                seq.last
            }
            _ => return false,
        };
        self.fire_touch_long_press(state, pos.0, pos.1)
    }

    /// Delivers a touch long-press at logical `(x, y)` (from either the
    /// winit/web long-press timer or evdev's `TouchGesture::LongPress`).
    pub(super) fn fire_touch_long_press(
        &mut self,
        state: &mut super::InteractionContext,
        x: f32,
        y: f32,
    ) -> bool {
        state.timer_handle().cancel(TOUCH_LONG_PRESS_TIMER_KEY);
        if let Some(seq) = self.active_touch.as_mut() {
            if seq.long_press_fired {
                return false;
            }
            seq.long_press_fired = true;
            seq.long_press_due.set(false);
        }
        let event = self.touch_pointer_event(x, y);
        let result = crate::api::batch(|| self.dispatch_long_press(state, event));
        if let Some(outcome) = result {
            if outcome == crate::api::events::EventResult::ConsumeAndCapture
                && let Some(seq) = self.active_touch.as_mut()
            {
                seq.mode = TouchMode::Owned;
            }
            true
        } else {
            false
        }
    }

    fn handle_touch_batched(
        &mut self,
        state: &mut super::InteractionContext,
        id: u64,
        phase: winit::event::TouchPhase,
        x: f32,
        y: f32,
    ) {
        use winit::event::TouchPhase;

        // Started claims the stream if it's free; every other phase must come
        // from the finger that owns it.
        match phase {
            TouchPhase::Started => {
                if self.active_touch.is_some() {
                    return;
                }
                let long_press_due = Rc::new(Cell::new(false));
                let due_flag = Rc::clone(&long_press_due);
                state.timer_handle().schedule(
                    TOUCH_LONG_PRESS_TIMER_KEY,
                    LONG_PRESS_DURATION,
                    move || due_flag.set(true),
                );
                self.active_touch = Some(TouchSequence {
                    id,
                    start: (x, y),
                    last: (x, y),
                    mode: TouchMode::Tap,
                    long_press_due,
                    long_press_fired: false,
                });
                self.cursor_position = (x, y);
                self.buttons_down |= 1;
                // Touch has no hover: the synthetic move seats hover/hit state
                // at the contact point so the press lands exactly like a mouse
                // press would.
                let move_event = self.touch_pointer_event(x, y);
                self.handle_pointer_event(state, move_event, PointerEventKind::Move);
                let down_event = self.touch_pointer_event(x, y);
                self.handle_pointer_event(state, down_event, PointerEventKind::Down);
            }

            TouchPhase::Moved => {
                let Some(seq) = self.active_touch.as_ref().filter(|s| s.id == id) else {
                    return;
                };
                let (start, last, mode) = (seq.start, seq.last, seq.mode);
                self.cursor_position = (x, y);
                let (dx, dy) = (x - last.0, y - last.1);

                let past_slop = {
                    let (sx, sy) = (x - start.0, y - start.1);
                    // Inclusive: a pan armed on this sequence may not cross
                    // below the slop either, so a drift of exactly the slop
                    // has to reach the arbitration rather than fall through to
                    // a pointer move the recognizer would claim.
                    sx * sx + sy * sy >= TOUCH_SLOP * TOUCH_SLOP
                };

                let mode = match mode {
                    TouchMode::Tap if past_slop => {
                        state.timer_handle().cancel(TOUCH_LONG_PRESS_TIMER_KEY);
                        if let Some(seq) = self.active_touch.as_ref() {
                            seq.long_press_due.set(false);
                        }
                        self.resolve_touch_drag(state, start, x, y, dx, dy)
                    }
                    TouchMode::Tap => {
                        let event = self.touch_pointer_event(x, y);
                        self.handle_pointer_event(state, event, PointerEventKind::Move);
                        if let Some(seq) = self.active_touch.as_mut() {
                            seq.last = (x, y);
                        }
                        self.poll_touch_long_press(state);
                        self.active_touch.as_ref().map_or(mode, |s| s.mode)
                    }
                    TouchMode::Owned => {
                        let event = self.touch_pointer_event(x, y);
                        self.handle_pointer_event(state, event, PointerEventKind::Move);
                        mode
                    }
                    TouchMode::Scrolling => self.drive_touch_scroll(state, last, x, y, dx, dy),
                };

                if let Some(seq) = &mut self.active_touch {
                    seq.last = (x, y);
                    seq.mode = mode;
                }
            }

            TouchPhase::Ended => {
                let Some(seq) = self.active_touch.take_if(|s| s.id == id) else {
                    return;
                };
                state.timer_handle().cancel(TOUCH_LONG_PRESS_TIMER_KEY);
                let mode = seq.mode;
                self.cursor_position = (x, y);
                self.buttons_down &= !1;
                match mode {
                    TouchMode::Scrolling => {
                        // Finger lifted: a zero-delta Ended arms the scroll
                        // physics' momentum from its velocity estimate.
                        self.dispatch_touch_scroll(state, x, y, 0.0, 0.0, ScrollPhase::Ended);
                        // A pan that waited out the scroll never fired a
                        // callback; it must not survive into the next sequence,
                        // where `arm_pan` would see it and refuse to re-arm.
                        self.disarm_pending_pan();
                    }
                    TouchMode::Tap | TouchMode::Owned => {
                        let event = self.touch_pointer_event(x, y);
                        self.handle_pointer_event(state, event, PointerEventKind::Up);
                    }
                }
                // Touch has no hover once the finger lifts; clear the synthetic
                // hover seated on `Started` so the last-tapped widget does not
                // stay visually stuck in its hover state.
                let leave_event = self.touch_pointer_event(x, y);
                self.clear_hover(state, &leave_event);
            }

            TouchPhase::Cancelled => {
                let Some(seq) = self.active_touch.take_if(|s| s.id == id) else {
                    return;
                };
                state.timer_handle().cancel(TOUCH_LONG_PRESS_TIMER_KEY);
                let mode = seq.mode;
                self.buttons_down &= !1;
                match mode {
                    TouchMode::Scrolling => {
                        self.dispatch_touch_scroll(state, x, y, 0.0, 0.0, ScrollPhase::Cancelled);
                        self.disarm_pending_pan();
                    }
                    TouchMode::Tap | TouchMode::Owned => {
                        let event = self.touch_pointer_event(x, y);
                        self.handle_pointer_event(state, event, PointerEventKind::Cancel);
                    }
                }
                let leave_event = self.touch_pointer_event(x, y);
                self.clear_hover(state, &leave_event);
            }
        }
    }

    /// Decides what a touch that moved past [`TOUCH_SLOP`] becomes.
    ///
    /// A widget that captured the pointer (scrollbar thumb, slider) or an
    /// active drag-and-drop owns the gesture: pointer moves keep flowing to it
    /// and the sequence is never stolen. Otherwise the movement is offered to
    /// the scroll pipeline as the start of a drag-scroll — if a scroll
    /// container consumes it, the pressed child's press was a misread of a
    /// scroll, so its click is cancelled and the sequence scrolls from here
    /// on. If nothing under the finger scrolls, the sequence stays with the
    /// pressed view, matching mouse press-drag semantics.
    fn resolve_touch_drag(
        &mut self,
        state: &mut super::InteractionContext,
        start: (f32, f32),
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    ) -> TouchMode {
        let owned = self.captured_view.is_some()
            || self.drag_interaction.is_some()
            || self
                .overlays
                .iter()
                .any(|o| o.tree.captured().is_some() || o.tree.drag_interaction.is_some());
        if owned {
            let event = self.touch_pointer_event(x, y);
            self.handle_pointer_event(state, event, PointerEventKind::Move);
            return TouchMode::Owned;
        }

        // An armed pan recognizer is mid-arbitration. It gets first claim
        // *unless* a scroller under the finger wants the same axis: a sheet's
        // dismiss pan covers its whole surface, so claiming here would mean a
        // list inside the sheet could never be drag-scrolled. Offer that case
        // to the scroll pipeline first and let the pan wait for the list's
        // edge; every other case keeps the pan's priority, because offering
        // first would let a blocking overlay swallow the movement and cancel
        // the very gesture the recognizer was about to claim — a sheet's own
        // swipe-to-dismiss would lose every fast drag.
        if self.any_armed_pan() {
            // An **edge-filtered** pan is never contested. It disambiguated
            // itself by where the press landed — inside a deliberate edge strip
            // the user had to aim for — so a scroller underneath has no claim on
            // the drag. Only a pan that blankets its whole view (a sheet's body,
            // which is what this offer exists for) has to let the scroll
            // pipeline go first and wait for the list's edge. Without the
            // exception the app runner's own scroll wrapper, which consumes
            // whenever content outgrows the window, swallows every edge swipe on
            // touch the moment a page is taller than the screen — a phone.
            let contested = self.armed_pan_axis() == Some(drag_axis(x - start.0, y - start.1))
                && !self.armed_pan_is_edge_filtered();
            if contested
                && self.dispatch_touch_scroll(state, x, y, dx, dy, ScrollPhase::Started)
                    == ScrollDelivery::Consumed
            {
                let cancel = self.touch_pointer_event(x, y);
                self.cancel_press_everywhere(state, &cancel);
                return TouchMode::Scrolling;
            }
            let event = self.touch_pointer_event(x, y);
            self.handle_pointer_event(state, event, PointerEventKind::Move);
            if self.captured_view.is_some()
                || self.overlays.iter().any(|o| o.tree.captured().is_some())
            {
                return TouchMode::Owned;
            }
            if self.any_armed_pan() {
                return TouchMode::Tap;
            }
        }

        // The slop distance itself is consumed by the arbitration (content
        // must not jump); the scroll starts from this event's movement.
        //
        // A scroller that declines still keeps the sequence: it is pinned in
        // *this* direction, not finished, and the finger can come back — while
        // a gesture handed to pointer dispatch never returns. Only a drag with
        // no scroll container under it at all belongs to the pressed view,
        // matching mouse press-drag semantics.
        match self.dispatch_touch_scroll(state, x, y, dx, dy, ScrollPhase::Started) {
            ScrollDelivery::Consumed | ScrollDelivery::Declined => {
                let cancel = self.touch_pointer_event(x, y);
                self.cancel_press_everywhere(state, &cancel);
                TouchMode::Scrolling
            }
            ScrollDelivery::NoTarget => {
                let event = self.touch_pointer_event(x, y);
                self.handle_pointer_event(state, event, PointerEventKind::Move);
                TouchMode::Owned
            }
        }
    }

    /// Advances a drag-scrolling touch, handing the sequence to a waiting pan
    /// recognizer when the scroller runs out of room.
    ///
    /// While the scroller consumes, the pan's origin tracks the finger, so the
    /// scrolled distance never counts toward its threshold. The move the
    /// scroller declines is the first the pan measures: a pull-to-dismiss sheet
    /// picks up the drag exactly where the list stopped, in one continuous
    /// gesture, and starts moving only once the finger travels the pan's
    /// threshold *past* that point. Reversing back into content the scroller
    /// can still show rebases the pan again, so there is no dead zone — the
    /// pan claims only by crossing its threshold at an edge.
    fn drive_touch_scroll(
        &mut self,
        state: &mut super::InteractionContext,
        last: (f32, f32),
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    ) -> TouchMode {
        if self.dispatch_touch_scroll(state, x, y, dx, dy, ScrollPhase::Moved)
            == ScrollDelivery::Consumed
        {
            self.rebase_armed_pan(x, y);
            return TouchMode::Scrolling;
        }
        if !self.any_armed_pan() {
            return TouchMode::Scrolling;
        }

        // The scroller is pinned at the edge this drag pushes toward. Measure
        // from where it stopped following, not from this event's position, or
        // the movement that revealed the edge would be lost.
        self.rebase_armed_pan(last.0, last.1);
        let event = self.touch_pointer_event(x, y);
        if self.drive_armed_pan(state, &event) {
            // The pan took over; the scroll gesture must not be left mid-drag
            // or its physics would fling on the finger's eventual lift.
            self.dispatch_touch_scroll(state, x, y, 0.0, 0.0, ScrollPhase::Ended);
            TouchMode::Owned
        } else {
            TouchMode::Scrolling
        }
    }

    /// Whether any tree — main or overlay — has an armed (pending or active)
    /// pan recognizer for the current pointer sequence.
    fn any_armed_pan(&self) -> bool {
        self.pan_interaction.is_some()
            || self
                .overlays
                .iter()
                .any(|o| o.tree.pan_interaction.is_some())
    }

    /// Dispatches finger movement as a precise scroll event with gesture
    /// phases, reporting what became of it.
    ///
    /// The delta convention follows
    /// [`scroll_up_amount`](crate::api::events::ScrollEvent::scroll_up_amount):
    /// content follows the finger, so the event delta *is* the finger
    /// movement (a finger moving down scrolls up, toward the content's top).
    fn dispatch_touch_scroll(
        &mut self,
        state: &mut super::InteractionContext,
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
        phase: ScrollPhase,
    ) -> ScrollDelivery {
        let event = ScrollEvent {
            x,
            y,
            delta_x: dx,
            delta_y: dy,
            precise: true,
            phase,
            momentum: false,
            modifiers: self.modifiers,
        };
        self.deliver_scroll(state, event)
    }

    /// Builds a mouse [`PointerEvent`] at the cursor. Local coordinates and
    /// view dimensions are computed by `call_handler` at dispatch, and
    /// `click_count` is stamped by pointer dispatch (one press = one count).
    pub(super) fn mouse_pointer_event(&self, button: u8) -> PointerEvent {
        PointerEvent {
            x: self.cursor_position.0,
            y: self.cursor_position.1,
            local_x: 0.0,
            local_y: 0.0,
            button,
            click_count: 0,
            pointer_type: PointerType::Mouse,
            modifiers: self.modifiers,
            buttons_down: self.buttons_down,
            view_width: 0.0,
            view_height: 0.0,
            parent_width: 0.0,
            parent_height: 0.0,
            scale: 1.0,
        }
    }

    /// Builds a [`PointerEvent`] for the active touch at `(x, y)`. Local
    /// coordinates and view dimensions are computed by `call_handler` at
    /// dispatch, like the mouse translation above.
    fn touch_pointer_event(&self, x: f32, y: f32) -> PointerEvent {
        PointerEvent {
            x,
            y,
            local_x: 0.0,
            local_y: 0.0,
            button: 0,
            click_count: 0, // Stamped by pointer dispatch (one press = one count)
            pointer_type: PointerType::Touch,
            modifiers: self.modifiers,
            buttons_down: self.buttons_down,
            view_width: 0.0,
            view_height: 0.0,
            parent_width: 0.0,
            parent_height: 0.0,
            scale: 1.0,
        }
    }

    /// Handles IME (Input Method Editor) events for the focused view.
    ///
    /// Dispatches IME events to the focused view's `on_ime` handler if present.
    /// This is called internally by [`handle_window_event`](Self::handle_window_event).
    pub fn handle_ime_event(
        &mut self,
        state: &super::InteractionContext,
        event: crate::api::ime::ImeEvent,
    ) {
        let Some(focused_key) = state.focused() else {
            return;
        };

        let Some(focused_id) = self.find_view_by_key(focused_key) else {
            return;
        };

        let Some(view) = self.view_at(focused_id) else {
            return;
        };

        if let Some(ref handlers) = view.handlers
            && let Some(ref on_ime) = handlers.on_ime
        {
            crate::api::batch(|| {
                let _ = on_ime(&event);
            });
        }
    }
}

#[cfg(test)]
mod ime_tests {
    use super::super::InteractionContext;
    use super::*;
    use crate::api::ime::{ImeAction, ImeContentKind, ImeContentType};
    use crate::api::text_content::{CaretInfo, SelectionInfo, TextEditInfo};
    use crate::api::{Color, EventResult, View};

    fn edit_info(caret: usize, selection: Option<(usize, usize)>) -> TextEditInfo {
        TextEditInfo {
            caret: Some(CaretInfo {
                byte_offset: caret,
                color: Color::BLACK,
                width: 2.0,
                corner_radius: 0.0,
                height_padding: 0.0,
            }),
            selection: selection.map(|(anchor, active)| SelectionInfo {
                anchor,
                active,
                color: Color::BLACK,
            }),
        }
    }

    fn editable_view(key: &'static str, text: &str, info: TextEditInfo) -> View {
        View::new()
            .key(key)
            .text(text)
            .text_edit_info(Some(info))
            .on_ime(|_| EventResult::Consume)
    }

    fn focused(key: &'static str) -> InteractionContext {
        let mut ctx = InteractionContext::new();
        ctx.set_focused(Some(key));
        ctx
    }

    #[test]
    fn focused_ime_publishes_content_type_and_surrounding_text() {
        let view = editable_view("field", "hello world", edit_info(5, None))
            .ime_content(ImeContentType::new(ImeContentKind::Email).with_action(ImeAction::Next));
        let tree = ViewTree::new(View::new().child(view)).expect("tree");
        let ctx = focused("field");

        let output = tree.platform_output(&ctx);
        assert!(output.ime_allowed);

        let content = output.ime_content_type.expect("content type");
        assert_eq!(content.kind, ImeContentKind::Email);
        assert_eq!(content.action, ImeAction::Next);

        let surrounding = output.ime_surrounding_text.expect("surrounding text");
        assert_eq!(surrounding.offset, 0);
        assert_eq!(surrounding.text, "hello world");
        assert_eq!(surrounding.selection, (5, 5));
    }

    #[test]
    fn focused_ime_selection_is_normalized() {
        // Backwards selection (anchor after active) comes out ordered.
        let view = editable_view("field", "hello world", edit_info(2, Some((8, 2))));
        let tree = ViewTree::new(View::new().child(view)).expect("tree");

        let output = tree.platform_output(&focused("field"));
        let surrounding = output.ime_surrounding_text.expect("surrounding text");
        assert_eq!(surrounding.selection, (2, 8));
    }

    #[test]
    fn focused_ime_finds_text_in_subtree() {
        // Widgets often attach on_ime to a container and render text in a
        // child view.
        let text_child = View::new()
            .text("inner")
            .text_edit_info(Some(edit_info(3, None)));
        let container = View::new()
            .key("field")
            .on_ime(|_| EventResult::Consume)
            .child(text_child);
        let tree = ViewTree::new(View::new().child(container)).expect("tree");

        let output = tree.platform_output(&focused("field"));
        let surrounding = output.ime_surrounding_text.expect("surrounding text");
        assert_eq!(surrounding.text, "inner");
        assert_eq!(surrounding.selection, (3, 3));
    }

    #[test]
    fn password_fields_never_publish_surrounding_text() {
        let view = editable_view("pw", "hunter2", edit_info(7, None))
            .ime_content(ImeContentType::new(ImeContentKind::Password));
        let tree = ViewTree::new(View::new().child(view)).expect("tree");

        let output = tree.platform_output(&focused("pw"));
        assert!(output.ime_allowed);
        assert_eq!(
            output.ime_content_type.map(|c| c.kind),
            Some(ImeContentKind::Password)
        );
        assert!(
            output.ime_surrounding_text.is_none(),
            "password text must not leave the widget"
        );
    }

    /// Every handled window event must report the *current* IME state, never
    /// `PlatformOutput::default()`. A `default` output claims `ime_allowed:
    /// false` while a field is focused; edge-detecting consumers then disable
    /// and re-enable IME around every modifier press — on web that blurs the
    /// hidden input mid-keystroke and modifier state never reaches the
    /// widget (no Shift+arrow selection), and on native it calls
    /// `set_ime_allowed(false)` mid-composition.
    #[test]
    fn modifiers_changed_reports_current_ime_state() {
        let view = editable_view("field", "hello", edit_info(3, None));
        let mut tree = ViewTree::new(View::new().child(view)).expect("tree");
        let mut ctx = focused("field");

        let output = tree
            .handle_window_event(
                &mut ctx,
                &winit::event::WindowEvent::ModifiersChanged(
                    winit::keyboard::ModifiersState::SHIFT.into(),
                ),
            )
            .output
            .expect("handled");
        assert!(
            output.ime_allowed,
            "a modifier press must not report IME as unwanted"
        );
    }

    #[test]
    fn multi_line_edit_text_prioritizes_active_caret_line() {
        let inactive = TextEditInfo {
            caret: None,
            selection: None,
        };
        let editor = View::new()
            .key("editor")
            .on_ime(|_| EventResult::Consume)
            .child(
                View::new()
                    .key("line-0")
                    .text("first line")
                    .text_edit_info(Some(inactive.clone())),
            )
            .child(
                View::new()
                    .key("line-1")
                    .text("active line")
                    .text_edit_info(Some(edit_info(6, None))),
            )
            .child(
                View::new()
                    .key("line-2")
                    .text("third line")
                    .text_edit_info(Some(inactive)),
            );
        let tree = ViewTree::new(View::new().child(editor)).expect("tree");
        let ctx = focused("editor");
        let ime = tree.focused_ime(&ctx).expect("focused ime");
        let surrounding = ime.surrounding_text.expect("surrounding text");
        assert_eq!(surrounding.text, "active line");
        assert_eq!(surrounding.selection, (6, 6));
    }

    #[test]
    fn focus_without_ime_handler_publishes_nothing() {
        let view = View::new().key("btn").on_click(|| {});
        let tree = ViewTree::new(View::new().child(view)).expect("tree");

        let output = tree.platform_output(&focused("btn"));
        assert!(!output.ime_allowed);
        assert!(output.ime_content_type.is_none());
        assert!(output.ime_surrounding_text.is_none());
        assert!(output.ime_field_identity.is_none());
        assert!(!tree.focused_view_wants_ime(&focused("btn")));
    }

    #[test]
    fn focused_ime_field_publishes_accessibility_identity_and_states() {
        use crate::a11y::{HasPopup, Role};
        use crate::api::ResolvedDirection;

        let mut field = View::new()
            .key("search")
            .on_ime(|_| crate::api::EventResult::Consume);
        {
            let a11y = field.a11y_mut();
            a11y.role = Role::ComboBox;
            a11y.label = Some("Search issues".to_string());
            a11y.description = Some("Type to filter open issues".to_string());
            a11y.placeholder = Some("Filter...".to_string());
            a11y.required = true;
            a11y.has_popup = Some(HasPopup::Listbox);
            a11y.expanded = Some(true);
            a11y.direction = Some(ResolvedDirection::Rtl);
        }
        let tree = ViewTree::new(View::new().child(field)).expect("tree");

        let output = tree.platform_output(&focused("search"));
        let identity = output.ime_field_identity.expect("field identity");
        assert_eq!(identity.label.as_deref(), Some("Search issues"));
        assert_eq!(
            identity.description.as_deref(),
            Some("Type to filter open issues")
        );
        assert_eq!(identity.placeholder.as_deref(), Some("Filter..."));
        assert!(!identity.read_only);
        assert!(identity.required);
        assert!(!identity.disabled);
        assert_eq!(identity.role, Some(Role::ComboBox));
        assert_eq!(identity.has_popup, Some(HasPopup::Listbox));
        assert_eq!(identity.expanded, Some(true));
        assert_eq!(identity.direction, Some(ResolvedDirection::Rtl));
    }

    #[test]
    fn focused_ime_field_resolves_labelled_by_caption_and_readonly() {
        use crate::a11y::Role;

        let caption = View::new().key("email-caption").text("Email address");
        let mut field = View::new()
            .key("email")
            .role(Role::TextField)
            .a11y_labelled_by("email-caption")
            .on_ime(|_| crate::api::EventResult::Consume);
        field.a11y_mut().editable = false;
        let tree = ViewTree::new(View::new().child(caption).child(field)).expect("tree");

        let output = tree.platform_output(&focused("email"));
        let identity = output.ime_field_identity.expect("field identity");
        assert_eq!(identity.label.as_deref(), Some("Email address"));
        assert!(identity.read_only);
        assert_eq!(
            identity.role, None,
            "plain TextField uses native textbox role"
        );
    }

    #[test]
    fn large_field_windows_around_caret() {
        let long_text = "x".repeat(4096);
        let view = editable_view("field", &long_text, edit_info(2048, None));
        let tree = ViewTree::new(View::new().child(view)).expect("tree");

        let output = tree.platform_output(&focused("field"));
        let surrounding = output.ime_surrounding_text.expect("surrounding text");
        assert!(surrounding.text.len() <= 2 * IME_SURROUNDING_RADIUS);
        assert!(surrounding.offset > 0);
        // The caret stays inside the window.
        assert!(surrounding.selection.1 >= surrounding.offset);
        assert!(surrounding.selection.1 <= surrounding.offset + surrounding.text.len());
    }
}

#[cfg(test)]
mod momentum_tests {
    use super::*;
    use crate::api::View;

    fn tree() -> ViewTree {
        ViewTree::new(View::new()).expect("tree")
    }

    // Gaps: momentum trails the lift within a frame; a deliberate re-engage is
    // human-scale. MOMENTUM_BEGIN_GAP is 100ms.
    const FRAME_GAP: f32 = 0.008; // 8ms
    const HUMAN_GAP: f32 = 0.30; // 300ms

    // First-event deltas, ground-truthed on a macOS trackpad: a finger touch-down
    // reports ~0 movement (observed 0–4px), while a momentum-begin carries the
    // flick velocity (observed ≥62px). MOMENTUM_BEGIN_MIN_DELTA is 8px.
    const TOUCH_DELTA: f32 = 2.0;
    const FLICK_DELTA: f32 = 60.0;

    /// A clean flick: active drag, finger lift, then the OS momentum stream.
    /// Only the post-lift momentum events are flagged.
    #[test]
    fn clean_flick_flags_only_post_lift_stream() {
        let mut t = tree();
        // Active drag (finger down): touch-down Started (~0 px), then Moved.
        assert!(!t.track_scroll_momentum(ScrollPhase::Started, HUMAN_GAP, TOUCH_DELTA));
        assert!(!t.track_scroll_momentum(ScrollPhase::Moved, FRAME_GAP, 88.0));
        assert!(!t.track_scroll_momentum(ScrollPhase::Moved, FRAME_GAP, 210.0));
        // Finger lift: the Ended itself is not momentum.
        assert!(!t.track_scroll_momentum(ScrollPhase::Ended, FRAME_GAP, 0.0));
        // OS momentum begins immediately after the lift, carrying the flick velocity.
        assert!(t.track_scroll_momentum(ScrollPhase::Started, FRAME_GAP, FLICK_DELTA));
        assert!(t.track_scroll_momentum(ScrollPhase::Moved, FRAME_GAP, 400.0));
        assert!(t.track_scroll_momentum(ScrollPhase::Moved, FRAME_GAP, 320.0));
        // The momentum stream's terminating Ended carries true, then clears.
        assert!(t.track_scroll_momentum(ScrollPhase::Ended, FRAME_GAP, 0.0));
        assert!(!t.scroll_momentum);
    }

    /// A slow drag with no flick: a later touch is a fresh gesture, not momentum.
    #[test]
    fn slow_drag_then_pause_is_not_momentum() {
        let mut t = tree();
        t.track_scroll_momentum(ScrollPhase::Started, HUMAN_GAP, TOUCH_DELTA);
        t.track_scroll_momentum(ScrollPhase::Moved, FRAME_GAP, 20.0);
        t.track_scroll_momentum(ScrollPhase::Ended, FRAME_GAP, 0.0);
        // A new touch begins after a human-scale pause → not momentum.
        assert!(!t.track_scroll_momentum(ScrollPhase::Started, HUMAN_GAP, TOUCH_DELTA));
        assert!(!t.track_scroll_momentum(ScrollPhase::Moved, FRAME_GAP, 30.0));
    }

    /// The fix, ground-truthed: a reversal/re-touch arrives within the gap of the
    /// previous glide's `Ended`, but its first event reports ~0 movement, so the
    /// delta gate keeps it an active gesture instead of latching momentum. Without
    /// it, the misflagged drag is dropped at an overscrolled edge — the felt halt.
    #[test]
    fn reversal_within_gap_stays_active() {
        let mut t = tree();
        // A momentum stream just ended.
        t.track_scroll_momentum(ScrollPhase::Started, FRAME_GAP, FLICK_DELTA);
        t.track_scroll_momentum(ScrollPhase::Moved, FRAME_GAP, 200.0);
        t.track_scroll_momentum(ScrollPhase::Ended, FRAME_GAP, 0.0);
        // Reversal: a finger touch-down inside the gap, but ~0 first movement.
        assert!(
            !t.track_scroll_momentum(ScrollPhase::Started, FRAME_GAP, TOUCH_DELTA),
            "a re-touch with ~0 first movement is an active gesture, not momentum"
        );
        // ...and the active drag that follows stays active (no latch).
        assert!(!t.track_scroll_momentum(ScrollPhase::Moved, FRAME_GAP, 40.0));
        assert!(!t.track_scroll_momentum(ScrollPhase::Moved, FRAME_GAP, 62.0));
        assert!(!t.scroll_momentum);
    }

    /// Regression for the captured reversal scrub (scroll.log lines ~811–841): a
    /// momentum stream ends, then the user re-touches and scrubs — the flag must
    /// not stay latched across the whole sequence.
    #[test]
    fn reversal_scrub_never_latches_momentum() {
        let mut t = tree();
        // Momentum glide, then its Ended.
        t.track_scroll_momentum(ScrollPhase::Started, FRAME_GAP, FLICK_DELTA);
        for d in [400.0, 250.0, 84.0] {
            t.track_scroll_momentum(ScrollPhase::Moved, FRAME_GAP, d);
        }
        t.track_scroll_momentum(ScrollPhase::Ended, FRAME_GAP, 0.0);
        // Re-touch 56ms later (within the 100ms gap), tiny first move, then a scrub
        // reversing direction — every event must be active.
        let scrub = t.track_scroll_momentum(ScrollPhase::Started, 0.056, TOUCH_DELTA);
        assert!(!scrub, "re-touch must be active");
        for d in [40.0, 44.0, 62.0, 34.0, 370.0, 408.0] {
            assert!(
                !t.track_scroll_momentum(ScrollPhase::Moved, FRAME_GAP, d),
                "scrub Moved must stay active, never momentum"
            );
        }
    }

    /// The now-narrow known limitation: a re-touch whose *first* event already moves
    /// fast (≥8px) within the gap is still read as momentum. This requires slamming
    /// the trackpad mid-motion immediately after a glide — far rarer than the
    /// every-reversal misread the gap-only heuristic produced.
    #[test]
    fn fast_first_move_retouch_is_the_remaining_ambiguity() {
        let mut t = tree();
        t.track_scroll_momentum(ScrollPhase::Ended, FRAME_GAP, 0.0);
        assert!(t.track_scroll_momentum(ScrollPhase::Started, FRAME_GAP, FLICK_DELTA));
    }

    /// A cancelled gesture clears momentum tracking.
    #[test]
    fn cancelled_clears_momentum() {
        let mut t = tree();
        t.track_scroll_momentum(ScrollPhase::Ended, FRAME_GAP, 0.0);
        t.track_scroll_momentum(ScrollPhase::Started, FRAME_GAP, FLICK_DELTA); // armed
        assert!(t.scroll_momentum);
        assert!(!t.track_scroll_momentum(ScrollPhase::Cancelled, FRAME_GAP, 0.0));
        assert!(!t.scroll_momentum);
    }
}

#[cfg(test)]
mod touch_tests {
    use super::super::InteractionContext;
    use super::*;
    use crate::api::{EventResult, Style, View};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use winit::event::TouchPhase;

    /// A 400×300 tree with a 100×50 clickable button at the origin.
    /// Returns the tree and the number of clicks received.
    fn tree_with_button() -> (ViewTree, Arc<AtomicU32>) {
        let clicks = Arc::new(AtomicU32::new(0));
        let clicks_in = clicks.clone();
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(move || {
                clicks_in.fetch_add(1, Ordering::SeqCst);
            });
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        (tree, clicks)
    }

    /// Like `tree_with_button`, but the button sits inside a full-size
    /// container with an `on_scroll` handler that consumes and records
    /// every event it sees: `(phase, delta_x, delta_y, precise)`.
    type ScrollLog = Arc<Mutex<Vec<(ScrollPhase, f32, f32, bool)>>>;
    fn tree_with_scrollable_button() -> (ViewTree, Arc<AtomicU32>, ScrollLog) {
        let clicks = Arc::new(AtomicU32::new(0));
        let clicks_in = clicks.clone();
        let log: ScrollLog = Arc::new(Mutex::new(Vec::new()));
        let log_in = log.clone();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(move || {
                clicks_in.fetch_add(1, Ordering::SeqCst);
            });
        let scrollable = View::new()
            .key("scroller")
            .style(Style::new().width(400.0).height(300.0))
            .on_scroll(move |e| {
                log_in
                    .lock()
                    .unwrap()
                    .push((e.phase, e.delta_x, e.delta_y, e.precise));
                EventResult::Consume
            })
            .child(btn);
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(scrollable);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        (tree, clicks, log)
    }

    #[test]
    fn tap_presses_focuses_and_clicks() {
        let (mut tree, clicks) = tree_with_button();
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 25.0);
        assert!(ctx.is_pressed("btn"), "touch-down must press");
        assert!(
            !ctx.is_focused("btn"),
            "touch-down must defer focus until release confirms a tap rather than a scroll"
        );

        // A finger always wobbles a little; within slop it is still a tap.
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 52.0, 27.0);
        assert!(
            !ctx.is_focused("btn"),
            "focus stays deferred while finger is down"
        );
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 52.0, 27.0);
        assert!(!ctx.is_pressed("btn"), "release must clear the press");
        assert!(ctx.is_focused("btn"), "touch lift must commit focus");
        assert!(!ctx.is_hovered("btn"), "touch lift must clear hover");
        assert_eq!(clicks.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn touch_scroll_over_ime_input_never_focuses_or_summons_ime() {
        let input = View::new()
            .key("field")
            .focusable(true)
            .ime_content(crate::ImeContentType::default())
            .on_ime(|_| EventResult::Consume)
            .style(Style::new().width(200.0).height(50.0));
        let scroller = View::new()
            .key("scroller")
            .style(Style::new().width(400.0).height(300.0))
            .on_scroll(|_| EventResult::Consume)
            .child(input);
        let mut tree = ViewTree::new(scroller).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut ctx = InteractionContext::new();

        // Touch down inside the IME field and drag vertically past slop to scroll.
        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 25.0);
        assert!(!ctx.is_focused("field"));
        assert!(!ctx.take_ime_summon());

        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 50.0, 60.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 50.0, 90.0);
        assert!(
            !ctx.is_focused("field"),
            "touch-scroll starting on an input must never focus it"
        );
        assert!(
            !ctx.take_ime_summon(),
            "touch-scroll must never summon the soft keyboard"
        );

        // A clean tap on the same input DOES focus it.
        tree.handle_touch(&mut ctx, 2, TouchPhase::Started, 50.0, 25.0);
        tree.handle_touch(&mut ctx, 2, TouchPhase::Ended, 50.0, 25.0);
        assert!(ctx.is_focused("field"), "clean tap must focus the input");

        // Scrolling over the already-focused field must not re-summon a dismissed keyboard.
        let _ = ctx.take_ime_summon();
        tree.handle_touch(&mut ctx, 3, TouchPhase::Started, 50.0, 25.0);
        tree.handle_touch(&mut ctx, 3, TouchPhase::Moved, 50.0, 65.0);
        tree.handle_touch(&mut ctx, 3, TouchPhase::Ended, 50.0, 95.0);
        assert!(
            !ctx.take_ime_summon(),
            "scrolling over an already-focused field must not re-summon IME"
        );

        // A clean re-tap on the already-focused field DOES re-summon IME.
        tree.handle_touch(&mut ctx, 4, TouchPhase::Started, 50.0, 25.0);
        tree.handle_touch(&mut ctx, 4, TouchPhase::Ended, 50.0, 25.0);
        assert!(
            ctx.take_ime_summon(),
            "clean tap on already-focused IME field must re-summon IME"
        );
    }

    #[test]
    fn touch_scroll_on_background_preserves_focus_while_tap_blurs() {
        let input = View::new()
            .key("field")
            .focusable(true)
            .ime_content(crate::ImeContentType::default())
            .style(Style::new().width(200.0).height(50.0));
        let scroller = View::new()
            .key("scroller")
            .style(Style::new().width(400.0).height(300.0))
            .on_scroll(|_| EventResult::Consume)
            .child(input);
        let mut tree = ViewTree::new(scroller).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut ctx = InteractionContext::new();
        ctx.set_focused(Some("field"));

        // Swipe-scroll starting on blank background below the field keeps focus.
        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 200.0, 180.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 200.0, 120.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 200.0, 90.0);
        assert!(
            ctx.is_focused("field"),
            "scrolling on blank background must not blur the focused field"
        );

        // A clean tap on blank background blurs the focused field.
        tree.handle_touch(&mut ctx, 2, TouchPhase::Started, 200.0, 180.0);
        tree.handle_touch(&mut ctx, 2, TouchPhase::Ended, 200.0, 180.0);
        assert!(
            ctx.focused().is_none(),
            "tapping blank background must blur the focused field"
        );
    }

    #[test]
    fn touch_lift_and_cancel_clear_hover_and_fire_leave() {
        let leaves = Arc::new(AtomicU32::new(0));
        let leaves_in = leaves.clone();
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_mouse_leave(move |_| {
                leaves_in.fetch_add(1, Ordering::SeqCst);
                EventResult::Consume
            });
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 25.0);
        assert!(ctx.is_hovered("btn"), "touch-down seats hover");
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 50.0, 25.0);
        assert!(!ctx.is_hovered("btn"), "touch-up clears hover");
        assert_eq!(leaves.load(Ordering::SeqCst), 1);

        tree.handle_touch(&mut ctx, 2, TouchPhase::Started, 50.0, 25.0);
        assert!(ctx.is_hovered("btn"));
        tree.handle_touch(&mut ctx, 2, TouchPhase::Cancelled, 50.0, 25.0);
        assert!(!ctx.is_hovered("btn"), "touch-cancel clears hover");
        assert_eq!(leaves.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn tap_reports_touch_pointer_type() {
        let saw_touch = Arc::new(AtomicBool::new(false));
        let saw = saw_touch.clone();
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click_event(move |e| {
                saw.store(e.pointer_type == PointerType::Touch, Ordering::SeqCst);
                EventResult::Consume
            });
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 25.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 50.0, 25.0);
        assert!(saw_touch.load(Ordering::SeqCst));
    }

    #[test]
    fn double_tap_counts_like_double_click() {
        let count = Arc::new(AtomicU32::new(0));
        let count_in = count.clone();
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click_event(move |e| {
                count_in.store(e.click_count as u32, Ordering::SeqCst);
                EventResult::Consume
            });
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        tree.set_double_click_interval(Duration::from_secs(10));
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 25.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 50.0, 25.0);
        tree.handle_touch(&mut ctx, 2, TouchPhase::Started, 50.0, 25.0);
        tree.handle_touch(&mut ctx, 2, TouchPhase::Ended, 50.0, 25.0);
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn cancelled_touch_clears_press_without_click() {
        let (mut tree, clicks) = tree_with_button();
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 25.0);
        assert!(ctx.is_pressed("btn"));

        tree.handle_touch(&mut ctx, 1, TouchPhase::Cancelled, 50.0, 25.0);
        assert!(!ctx.is_pressed("btn"), "cancel must clear the press");
        assert_eq!(clicks.load(Ordering::SeqCst), 0, "cancel must not click");

        // The sequence is over: a stray Ended for the same finger is ignored.
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 50.0, 25.0);
        assert_eq!(clicks.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn cancel_delivers_pointer_up_for_cleanup() {
        let cleaned = Arc::new(AtomicBool::new(false));
        let cleaned_in = cleaned.clone();
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_pointer_down(|_| EventResult::ConsumeAndCapture)
            .on_pointer_up(move |_| {
                cleaned_in.store(true, Ordering::SeqCst);
                EventResult::Release
            });
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 25.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Cancelled, 50.0, 25.0);
        assert!(
            cleaned.load(Ordering::SeqCst),
            "a capturing widget must get its on_pointer_up on cancel to reset gesture state"
        );
        assert!(tree.captured().is_none(), "cancel must release capture");
    }

    #[test]
    fn second_finger_is_ignored() {
        let (mut tree, clicks) = tree_with_button();
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 25.0);
        // A second finger lands, drags far, and lifts: all ignored.
        tree.handle_touch(&mut ctx, 2, TouchPhase::Started, 200.0, 200.0);
        tree.handle_touch(&mut ctx, 2, TouchPhase::Moved, 200.0, 100.0);
        tree.handle_touch(&mut ctx, 2, TouchPhase::Ended, 200.0, 100.0);
        assert_eq!(clicks.load(Ordering::SeqCst), 0);
        assert!(ctx.is_pressed("btn"), "owning finger's press survives");

        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 50.0, 25.0);
        assert_eq!(clicks.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn drag_past_slop_steals_for_scrolling() {
        let (mut tree, clicks, log) = tree_with_scrollable_button();
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 25.0);
        assert!(ctx.is_pressed("btn"));

        // 20px vertical drag: past slop, so the scroll container steals.
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 50.0, 45.0);
        assert!(
            !ctx.is_pressed("btn"),
            "steal must cancel the child's press"
        );
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 50.0, 50.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 50.0, 50.0);
        assert_eq!(clicks.load(Ordering::SeqCst), 0, "a scroll is not a tap");

        let log = log.lock().unwrap();
        // Content follows the finger: a downward drag is a scroll toward the
        // content's top, i.e. positive delta_y (the scroll-up convention).
        assert_eq!(log[0].0, ScrollPhase::Started);
        assert_eq!(log[0].2, 20.0);
        assert!(log[0].3, "touch deltas are precise pixels");
        assert_eq!(log[1], (ScrollPhase::Moved, 0.0, 5.0, true));
        // The lift ends the gesture so momentum can begin.
        assert_eq!(log[2], (ScrollPhase::Ended, 0.0, 0.0, true));
    }

    #[test]
    fn drag_within_slop_stays_a_tap() {
        let (mut tree, clicks, log) = tree_with_scrollable_button();
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 25.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 52.0, 28.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 52.0, 28.0);

        assert_eq!(clicks.load(Ordering::SeqCst), 1);
        assert!(log.lock().unwrap().is_empty(), "no scroll within slop");
    }

    #[test]
    fn drag_without_scrollable_keeps_mouse_semantics() {
        // Nothing under the finger scrolls: the sequence stays with the
        // pressed view, and releasing over it clicks — like a mouse drag.
        let (mut tree, clicks) = tree_with_button();
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 25.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 80.0, 40.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 50.0, 25.0);
        assert_eq!(clicks.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn captured_view_owns_the_gesture() {
        // A widget that captures on press (scrollbar thumb, slider) keeps
        // receiving pointer moves; the scroll container must never steal.
        let moves = Arc::new(AtomicU32::new(0));
        let moves_in = moves.clone();
        let log: ScrollLog = Arc::new(Mutex::new(Vec::new()));
        let log_in = log.clone();

        let thumb = View::new()
            .key("thumb")
            .style(Style::new().width(100.0).height(50.0))
            .on_pointer_down(|_| EventResult::ConsumeAndCapture)
            .on_pointer_move(move |_| {
                moves_in.fetch_add(1, Ordering::SeqCst);
                EventResult::Consume
            })
            .on_pointer_up(|_| EventResult::Release);
        let scrollable = View::new()
            .key("scroller")
            .style(Style::new().width(400.0).height(300.0))
            .on_scroll(move |e| {
                log_in
                    .lock()
                    .unwrap()
                    .push((e.phase, e.delta_x, e.delta_y, e.precise));
                EventResult::Consume
            })
            .child(thumb);
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(scrollable);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 25.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 50.0, 60.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 50.0, 90.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 50.0, 90.0);

        assert!(
            log.lock().unwrap().is_empty(),
            "captured gesture is never stolen"
        );
        assert!(
            moves.load(Ordering::SeqCst) >= 2,
            "moves keep flowing to the captor"
        );
        assert!(tree.captured().is_none(), "release ends the capture");
    }

    #[test]
    fn cancelled_scroll_ends_with_cancelled_phase() {
        let (mut tree, clicks, log) = tree_with_scrollable_button();
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 25.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 50.0, 45.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Cancelled, 50.0, 45.0);

        assert_eq!(clicks.load(Ordering::SeqCst), 0);
        let log = log.lock().unwrap();
        assert_eq!(log.last().unwrap().0, ScrollPhase::Cancelled);
    }

    #[test]
    fn scroll_steal_feeds_scroller_momentum() {
        // End-to-end through the physics: the phase stream a stolen touch
        // produces must leave a Scroller with armed momentum after the lift.
        let mut scroller = crate::layout::Scroller::new().with_manual_clock();
        scroller.set_vertical_bounds(2000.0, 300.0);

        let events = [
            (ScrollPhase::Started, -30.0, 0.0),
            (ScrollPhase::Moved, -30.0, 0.016),
            (ScrollPhase::Moved, -30.0, 0.016),
            (ScrollPhase::Ended, 0.0, 0.016),
        ];
        for (phase, dy, dt) in events {
            scroller.advance_time(dt);
            let event = ScrollEvent {
                x: 50.0,
                y: 45.0,
                delta_x: 0.0,
                delta_y: dy,
                precise: true,
                phase,
                momentum: false,
                modifiers: Modifiers::default(),
            };
            scroller.apply_event_vertical(&event);
        }
        assert!(
            scroller.velocity() > 100.0,
            "an upward flick must arm downward-content momentum, got {}",
            scroller.velocity()
        );
        assert!(scroller.offset() > 0.0, "the drag itself scrolled");
    }
}

/// A scrollable list inside a sheet whose whole surface is a dismiss pan.
///
/// Both want vertical drags. These drive the real [`ViewTree::handle_touch`]
/// entry point against a real [`Scroller`] rather than poking the recognizer,
/// because every part of this that has gone wrong before lived in the gap
/// between the two: the pan crossing its 5 px threshold before the 8 px touch
/// slop, and an overlay reporting "I was hit" as "a scroller consumed it".
#[cfg(test)]
mod sheet_scroll_coordination_tests {
    use super::super::InteractionContext;
    use super::*;
    use crate::api::{EventResult, PanAxis, PanGesture, PanPhase, Style, View};
    use crate::layout::{OverlayLayer, Scroller};
    use std::sync::{Arc, Mutex};
    use winit::event::TouchPhase;

    /// Every pan phase the sheet's handler saw.
    type PanLog = Arc<Mutex<Vec<PanPhase>>>;

    /// The list's scroll state, shared with its `on_scroll` handler.
    type SharedScroller = Arc<Mutex<Scroller>>;

    /// A 400×600 page under a 400×400 sheet overlay.
    ///
    /// An overlay tree lays out from its own origin, so the sheet spans
    /// `y ∈ [0, 400)`: a grabber across `[0, 100)` with nothing scrollable
    /// under it, and below it a 1000 px list in a 300 px viewport — 700 px of
    /// room. The sheet root carries a vertical dismiss pan covering both.
    ///
    /// `scrollable` is false for a sheet whose content cannot scroll at all —
    /// the case that must keep the pre-existing "armed pan claims first"
    /// behaviour.
    fn sheet_over_list(scrollable: bool) -> (ViewTree, PanLog, SharedScroller) {
        let pan_log: PanLog = Arc::new(Mutex::new(Vec::new()));
        let pan_in = pan_log.clone();

        let scroller = Arc::new(Mutex::new(Scroller::new()));
        {
            let mut s = scroller.lock().unwrap();
            s.set_vertical_bounds(if scrollable { 1000.0 } else { 100.0 }, 300.0);
        }
        let scroller_in = scroller.clone();

        let list = View::new()
            .key("list")
            .style(Style::new().width(400.0).height(300.0))
            .on_scroll(move |event| {
                let mut s = scroller_in.lock().unwrap();
                // The contract this whole feature rests on: a scroller pinned
                // at the edge the drag pushes toward does not claim the
                // gesture.
                if !s.can_consume_vertical(event) {
                    return EventResult::Propagate;
                }
                s.apply_event_vertical(event);
                EventResult::Consume
            });

        let grabber = View::new()
            .key("grabber")
            .style(Style::new().width(400.0).height(100.0));

        let sheet = View::new()
            .key("sheet")
            .style(
                Style::new()
                    .width(400.0)
                    .height(400.0)
                    .flex_direction(crate::api::FlexDirection::Column),
            )
            .on_pan(PanGesture::new(PanAxis::Vertical), move |phase| {
                pan_in.lock().unwrap().push(phase);
                EventResult::Consume
            })
            .child(grabber)
            .child(list);

        let mut sheet_tree = ViewTree::new(sheet).expect("sheet tree");
        sheet_tree
            .compute_layout(400.0, 400.0)
            .expect("sheet layout");

        let page = View::new().style(Style::new().width(400.0).height(600.0));
        let mut tree = ViewTree::new(page).expect("page tree");
        tree.compute_layout(400.0, 600.0).expect("page layout");
        tree.set_overlay(
            OverlayLayer::new("sheet", sheet_tree)
                .blocks_pointer(true)
                .hit_test_content(false),
        );
        (tree, pan_log, scroller)
    }

    fn began(log: &PanLog) -> bool {
        log.lock()
            .unwrap()
            .iter()
            .any(|p| matches!(p, PanPhase::Begin { .. }))
    }

    fn last_translation_y(log: &PanLog) -> Option<f32> {
        log.lock().unwrap().iter().rev().find_map(|p| match p {
            PanPhase::Update { translation_y, .. } => Some(*translation_y),
            _ => None,
        })
    }

    /// Drags the finger from `from_y` to `to_y` in `steps`, all inside the
    /// list. Emits the touch-down but not the lift.
    fn drag_over_list(tree: &mut ViewTree, ctx: &mut InteractionContext, path: &[f32]) {
        let (&first, rest) = path.split_first().expect("a path needs a start");
        tree.handle_touch(ctx, 1, TouchPhase::Started, 200.0, first);
        for &y in rest {
            tree.handle_touch(ctx, 1, TouchPhase::Moved, 200.0, y);
        }
    }

    /// An **edge-filtered** pan is the other half of the priority rule: it
    /// aimed at a strip the user had to hit deliberately, so a scroller under
    /// the finger — however hungry — must not preempt it.
    ///
    /// The app runner wraps every root in a scroll viewport that consumes
    /// whenever content outgrows the window, i.e. on any phone-shaped page. With
    /// the sheet-body rule applied blindly, that wrapper swallowed every edge
    /// swipe on touch while a mouse (which never reaches this arbitration) kept
    /// working.
    #[test]
    fn an_edge_pan_outranks_a_hungry_scroller_under_the_finger() {
        let pan_log: PanLog = Arc::new(Mutex::new(Vec::new()));
        let pan_in = pan_log.clone();

        // A scroller that claims everything, like the app wrapper past its
        // viewport height.
        let greedy = View::new()
            .key("greedy-scroll")
            .style(Style::new().width(400.0).height(600.0))
            .on_scroll(|_| EventResult::Consume);

        let page = View::new()
            .key("page")
            .style(Style::new().width(400.0).height(600.0))
            .on_pan(
                PanGesture::new(PanAxis::Horizontal)
                    .from_edge(crate::api::PanEdge::Leading)
                    .edge_width(80.0),
                move |phase| {
                    pan_in.lock().unwrap().push(phase);
                    EventResult::Consume
                },
            )
            .child(greedy);

        let mut tree = ViewTree::new(page).expect("page tree");
        tree.compute_layout(400.0, 600.0).expect("layout");
        let mut ctx = InteractionContext::new();

        // Inside the 80 px strip, dragged inward past the touch slop.
        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 30.0, 400.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 62.0, 404.0);

        assert!(
            began(&pan_log),
            "the edge pan must claim the drag; a scroller under it has no \
             positional claim on a gesture aimed at the edge"
        );
    }

    /// A scroller with no pan above it must keep the sequence even at an
    /// edge. Declining means "I am pinned in *this* direction", not "I am
    /// done": the finger can always come back, and a gesture handed to
    /// pointer dispatch never returns.
    #[test]
    fn a_standalone_list_at_its_edge_still_scrolls_when_the_drag_reverses() {
        let scroller = Arc::new(Mutex::new(Scroller::new()));
        scroller.lock().unwrap().set_vertical_bounds(1000.0, 300.0);
        let scroller_in = scroller.clone();

        let list = View::new()
            .key("list")
            .style(Style::new().width(400.0).height(300.0))
            .on_scroll(move |event| {
                let mut s = scroller_in.lock().unwrap();
                if !s.can_consume_vertical(event) {
                    return EventResult::Propagate;
                }
                s.apply_event_vertical(event);
                EventResult::Consume
            });
        let mut tree = ViewTree::new(
            View::new()
                .style(Style::new().width(400.0).height(300.0))
                .child(list),
        )
        .expect("tree");
        tree.compute_layout(400.0, 300.0).expect("layout");
        let mut ctx = InteractionContext::new();

        // At the top already: the first past-slop move pushes past the edge.
        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 200.0, 100.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 200.0, 120.0);
        assert_eq!(
            scroller.lock().unwrap().offset(),
            0.0,
            "precondition: nothing above the top to scroll to"
        );

        // Reversing asks for content that does exist.
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 200.0, 90.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 200.0, 50.0);
        assert!(
            scroller.lock().unwrap().offset() > 0.0,
            "the list must still own the gesture and scroll when the finger \
             comes back"
        );
    }

    /// A drag that starts already pinned still becomes a scroll, not an
    /// `Owned` pointer drag: a declined scroll keeps the sequence. The tell is
    /// the phase stream — a scroll ends with `Ended`/`Cancelled`, an owned
    /// pointer drag never sends a scroll phase at all.
    #[test]
    fn a_decline_at_the_start_still_becomes_a_scroll() {
        let phases: Arc<Mutex<Vec<ScrollPhase>>> = Arc::new(Mutex::new(Vec::new()));
        let phases_in = phases.clone();
        let scroller = Arc::new(Mutex::new(Scroller::new()));
        scroller.lock().unwrap().set_vertical_bounds(1000.0, 300.0);
        let scroller_in = scroller.clone();

        let list = View::new()
            .key("list")
            .style(Style::new().width(400.0).height(300.0))
            .on_scroll(move |event| {
                phases_in.lock().unwrap().push(event.phase);
                let mut s = scroller_in.lock().unwrap();
                if !s.can_consume_vertical(event) {
                    return EventResult::Propagate;
                }
                s.apply_event_vertical(event);
                EventResult::Consume
            });
        let mut tree = ViewTree::new(
            View::new()
                .style(Style::new().width(400.0).height(300.0))
                .child(list),
        )
        .expect("tree");
        tree.compute_layout(400.0, 300.0).expect("layout");
        let mut ctx = InteractionContext::new();

        // Pinned at the top; drag down asks for content that isn't there.
        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 200.0, 100.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 200.0, 120.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 200.0, 120.0);

        assert_eq!(
            phases.lock().unwrap().last(),
            Some(&ScrollPhase::Ended),
            "the sequence must run as a scroll and end cleanly, not fall to \
             a dead pointer drag"
        );
    }

    /// The bug this item exists for: the list must be drag-scrollable at all.
    #[test]
    fn a_list_inside_a_sheet_drag_scrolls() {
        let (mut tree, pan, scroller) = sheet_over_list(true);
        let mut ctx = InteractionContext::new();

        // Start mid-list so there is room in both directions, and drag up.
        scroller.lock().unwrap().set_offset(200.0);
        drag_over_list(&mut tree, &mut ctx, &[300.0, 290.0, 270.0, 240.0]);

        assert!(
            scroller.lock().unwrap().offset() > 200.0,
            "the list must scroll, not the sheet"
        );
        assert!(!began(&pan), "the sheet must not steal a scrollable drag");
    }

    /// The other half: at the list's top edge the sheet picks the drag up.
    #[test]
    fn the_sheet_takes_over_at_the_list_edge() {
        let (mut tree, pan, scroller) = sheet_over_list(true);
        let mut ctx = InteractionContext::new();

        // Already at the top; dragging down asks for content that isn't there.
        drag_over_list(&mut tree, &mut ctx, &[150.0, 160.0, 180.0, 210.0]);

        assert_eq!(
            scroller.lock().unwrap().offset(),
            0.0,
            "nothing above the top to scroll to"
        );
        assert!(began(&pan), "the sheet must pick up the drag at the edge");
    }

    /// Hand-off measures from where the list stopped, not from touch-down:
    /// otherwise the sheet jumps by however far the list scrolled first.
    #[test]
    fn hand_off_starts_from_the_edge_not_the_touch_down() {
        let (mut tree, pan, scroller) = sheet_over_list(true);
        let mut ctx = InteractionContext::new();

        // 40 px of real scrolling to consume, then 40 px more past the edge.
        scroller.lock().unwrap().set_offset(40.0);
        drag_over_list(
            &mut tree,
            &mut ctx,
            &[
                150.0, 160.0, 170.0, 180.0, 190.0, 200.0, 210.0, 220.0, 230.0,
            ],
        );

        assert!(began(&pan), "precondition: the sheet took over");
        let translation = last_translation_y(&pan).expect("an accepted pan reports updates");
        assert!(
            translation < 60.0,
            "translation must be measured from the list's edge, not the \
             touch-down 80 px back — got {translation}"
        );
        assert!(
            translation > 0.0,
            "the sheet must follow the finger downward, got {translation}"
        );
    }

    /// Reversing back into content the list can still show keeps scrolling.
    /// A hand-off that latched would leave a dead zone here: the finger moves
    /// and nothing at all happens.
    #[test]
    fn reversing_back_into_content_scrolls_again() {
        let (mut tree, pan, scroller) = sheet_over_list(true);
        let mut ctx = InteractionContext::new();

        // Down to the top edge (list runs out), then back up into content.
        scroller.lock().unwrap().set_offset(20.0);
        drag_over_list(
            &mut tree,
            &mut ctx,
            &[150.0, 160.0, 175.0, 180.0, 170.0, 150.0, 130.0],
        );

        assert!(
            !began(&pan),
            "movement small enough to stay under the pan threshold at the \
             edge must not hand the sequence over"
        );
        assert!(
            scroller.lock().unwrap().offset() > 20.0,
            "reversing into available content must scroll the list again"
        );
    }

    /// The grabber has no scroller under it, so the sheet claims immediately.
    #[test]
    fn the_grabber_always_drags_the_sheet() {
        let (mut tree, pan, scroller) = sheet_over_list(true);
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 200.0, 40.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 200.0, 52.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 200.0, 70.0);

        assert!(began(&pan), "the grabber must drag the sheet");
        assert_eq!(
            scroller.lock().unwrap().offset(),
            0.0,
            "the grabber is not over the list"
        );
    }

    /// Regression guard for the fix that gave an armed pan first claim: a
    /// sheet with nothing scrollable must still win every drag, including the
    /// fast ones that cross slop in a single event.
    #[test]
    fn a_sheet_without_scrollable_content_still_claims_fast_drags() {
        let (mut tree, pan, _) = sheet_over_list(false);
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 200.0, 200.0);
        // One event, well past slop — a flick.
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 200.0, 260.0);

        assert!(began(&pan), "a blocking overlay must not swallow the drag");
    }

    /// A horizontal drag is not the vertical pan's business, so the list's
    /// scroll offer is not consulted and the recognizer rejects on its own
    /// cross-axis rule.
    #[test]
    fn a_cross_axis_drag_reaches_neither() {
        let (mut tree, pan, scroller) = sheet_over_list(true);
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 200.0, 200.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 220.0, 201.0);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 260.0, 202.0);

        assert!(!began(&pan), "a horizontal drag is not a vertical dismiss");
        assert_eq!(
            scroller.lock().unwrap().offset(),
            0.0,
            "and it is not a vertical scroll either"
        );
    }

    /// A pan that waited out a scroll-owned sequence must not survive it —
    /// `arm_pan` refuses to re-arm while one is held, so the next gesture
    /// would find the sheet unresponsive.
    #[test]
    fn a_deferred_pan_does_not_leak_into_the_next_gesture() {
        let (mut tree, pan, scroller) = sheet_over_list(true);
        let mut ctx = InteractionContext::new();

        scroller.lock().unwrap().set_offset(200.0);
        drag_over_list(&mut tree, &mut ctx, &[300.0, 290.0, 270.0]);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 200.0, 270.0);
        assert!(!began(&pan), "precondition: the list owned that gesture");

        // Second gesture, this time on the grabber.
        tree.handle_touch(&mut ctx, 2, TouchPhase::Started, 200.0, 40.0);
        tree.handle_touch(&mut ctx, 2, TouchPhase::Moved, 200.0, 52.0);
        tree.handle_touch(&mut ctx, 2, TouchPhase::Moved, 200.0, 70.0);
        assert!(began(&pan), "the sheet must still respond afterwards");
    }

    #[test]
    fn touch_long_press_fires_after_duration_and_suppresses_click() {
        let long_pressed = Rc::new(Cell::new(0u32));
        let clicked = Rc::new(Cell::new(0u32));
        let lp_pos = Rc::new(Cell::new((0.0f32, 0.0f32)));

        let lp_clone = Rc::clone(&long_pressed);
        let lp_pos_clone = Rc::clone(&lp_pos);
        let clk_clone = Rc::clone(&clicked);

        let root = View::new()
            .with_style(|s| s.width(200.0).height(100.0))
            .on_click(move || clk_clone.set(clk_clone.get() + 1))
            .on_long_press(move |e| {
                lp_clone.set(lp_clone.get() + 1);
                lp_pos_clone.set((e.x, e.y));
                EventResult::Consume
            });
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 100.0).expect("layout");
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 40.0);
        // Before 500 ms: timer is pending, long press has not fired.
        ctx.tick_timers(0.3);
        assert!(!tree.poll_touch_long_press(&mut ctx));
        assert_eq!(long_pressed.get(), 0);

        // At 500 ms: long press fires once at the contact position.
        ctx.tick_timers(0.25);
        assert!(tree.poll_touch_long_press(&mut ctx));
        assert_eq!(long_pressed.get(), 1);
        assert_eq!(lp_pos.get(), (50.0, 40.0));

        // Polling again does not double-fire.
        assert!(!tree.poll_touch_long_press(&mut ctx));
        assert_eq!(long_pressed.get(), 1);

        // Releasing after a consumed long press must not synthesize on_click.
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 50.0, 40.0);
        assert_eq!(clicked.get(), 0);
    }

    #[test]
    fn touch_moving_past_slop_cancels_long_press() {
        let long_pressed = Rc::new(Cell::new(0u32));
        let lp_clone = Rc::clone(&long_pressed);

        let root = View::new()
            .with_style(|s| s.width(200.0).height(100.0))
            .on_long_press(move |_| {
                lp_clone.set(lp_clone.get() + 1);
                EventResult::Consume
            });
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 100.0).expect("layout");
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 40.0);
        // Move past TOUCH_SLOP (8 px) before 500 ms.
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 70.0, 40.0);
        ctx.tick_timers(1.0);
        assert!(!tree.poll_touch_long_press(&mut ctx));
        assert_eq!(long_pressed.get(), 0);
    }

    #[test]
    fn touch_release_before_duration_cancels_long_press_and_clicks() {
        let long_pressed = Rc::new(Cell::new(0u32));
        let clicked = Rc::new(Cell::new(0u32));
        let lp_clone = Rc::clone(&long_pressed);
        let clk_clone = Rc::clone(&clicked);

        let root = View::new()
            .with_style(|s| s.width(200.0).height(100.0))
            .on_click(move || clk_clone.set(clk_clone.get() + 1))
            .on_long_press(move |_| {
                lp_clone.set(lp_clone.get() + 1);
                EventResult::Consume
            });
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 100.0).expect("layout");
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 40.0);
        ctx.tick_timers(0.1);
        tree.handle_touch(&mut ctx, 1, TouchPhase::Ended, 50.0, 40.0);
        ctx.tick_timers(1.0);
        assert!(!tree.poll_touch_long_press(&mut ctx));
        assert_eq!(long_pressed.get(), 0);
        assert_eq!(clicked.get(), 1);
    }

    #[test]
    fn touch_long_press_consume_and_capture_owns_subsequent_drags() {
        let moves = Rc::new(Cell::new(0u32));
        let scrolled = Rc::new(Cell::new(0u32));
        let moves_clone = Rc::clone(&moves);
        let scrolled_clone = Rc::clone(&scrolled);

        let child = View::new()
            .with_style(|s| s.width(200.0).height(100.0))
            .on_long_press(|_| EventResult::ConsumeAndCapture)
            .on_pointer_move(move |_| {
                moves_clone.set(moves_clone.get() + 1);
                EventResult::Consume
            });
        let root = View::new()
            .with_style(|s| s.width(200.0).height(100.0))
            .on_scroll(move |_| {
                scrolled_clone.set(scrolled_clone.get() + 1);
                EventResult::Consume
            })
            .child(child);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 100.0).expect("layout");
        let mut ctx = InteractionContext::new();

        tree.handle_touch(&mut ctx, 1, TouchPhase::Started, 50.0, 40.0);
        ctx.tick_timers(0.6);
        assert!(tree.poll_touch_long_press(&mut ctx));
        moves.set(0);

        // Dragging past slop after ConsumeAndCapture must stay on the capturing
        // view instead of being stolen by the scroll ancestor.
        tree.handle_touch(&mut ctx, 1, TouchPhase::Moved, 50.0, 80.0);
        assert_eq!(scrolled.get(), 0);
        assert_eq!(moves.get(), 1);
    }
}
