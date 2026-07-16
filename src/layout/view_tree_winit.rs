//! Winit integration methods for ViewTree.
//!
//! This module contains methods for handling winit window events,
//! extracted from view_tree.rs for maintainability.

use web_time::Instant;

use crate::api::PlatformOutput;
use crate::api::events::{
    GesturePhase, KeyEvent, MagnifyEvent, Modifiers, PointerEvent, PointerEventKind, PointerType,
    ScrollEvent, ScrollPhase,
};
use crate::api::shortcuts::Key;

use super::view_tree::ViewTree;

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

/// Platform text-input state of the focused view.
///
/// Produced by [`ViewTree::focused_ime`]; `Some` means the focused view
/// accepts IME input (it has an `on_ime` handler).
#[derive(Debug, Clone, PartialEq)]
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

/// Depth-first search for the first text content carrying edit state.
fn find_edit_text(
    view: &crate::api::View,
) -> Option<(&str, &crate::api::text_content::TextEditInfo)> {
    if let Some(tc) = view.text_content.as_ref()
        && let Some(edit) = tc.edit_info.as_ref()
    {
        return Some((&tc.text, edit));
    }
    view.children.iter().find_map(find_edit_text)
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
        self.scale_factor = scale;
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
            state
                .hovered()
                .and_then(|key| {
                    // Check overlay trees first (front-to-back) since they render on top
                    self.overlays
                        .iter()
                        .rev()
                        .find_map(|o| {
                            o.tree
                                .find_view_by_key(key)
                                .map(|id| o.tree.cursor_for_view(id))
                        })
                        // Fall back to main tree
                        .or_else(|| {
                            self.find_view_by_key(key)
                                .map(|id| self.cursor_for_view(id))
                        })
                })
                .unwrap_or_default()
        };

        let ime = self.focused_ime(state);

        PlatformOutput {
            cursor: Some(cursor),
            ime_allowed: ime.is_some(),
            // Caret geometry comes from text shaping in the compositor's
            // render path; the Renderer joins it in (`attach_ime_caret`).
            ime_cursor_rect: None,
            ime_content_type: ime.as_ref().and_then(|i| i.content_type),
            ime_surrounding_text: ime.and_then(|i| i.surrounding_text),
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
        let focused_key = state.focused()?;

        // Check overlay trees first (front-to-back)
        for overlay in self.overlays.iter().rev() {
            if let Some(id) = overlay.tree.find_view_by_key(focused_key) {
                return overlay.tree.ime_state_of_view(id);
            }
        }

        // Fall back to main tree
        let id = self.find_view_by_key(focused_key)?;
        self.ime_state_of_view(id)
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
    /// Returns `Some(PlatformOutput)` if the event was handled, `None` otherwise.
    /// The `PlatformOutput` contains cursor changes and other platform feedback.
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
    ///         if let Some(output) = tree.handle_window_event(&mut self.interaction_state, &event) {
    ///             if let Some(cursor) = output.cursor {
    ///                 window.set_cursor(cursor.to_winit());
    ///             }
    ///         }
    ///     }
    /// }
    /// ```
    pub fn handle_window_event(
        &mut self,
        state: &mut super::InteractionContext,
        event: &winit::event::WindowEvent,
    ) -> Option<PlatformOutput> {
        let _span = tracing::trace_span!("ViewTree::handle_window_event").entered();
        use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
        use winit::keyboard::PhysicalKey;

        match event {
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.set_scale_factor(*scale_factor as f32);
                Some(self.platform_output(state))
            }

            WindowEvent::ModifiersChanged(modifiers) => {
                let mods = modifiers.state();
                self.modifiers = Modifiers {
                    shift: mods.shift_key(),
                    ctrl: mods.control_key(),
                    alt: mods.alt_key(),
                    meta: mods.super_key(),
                };
                Some(self.platform_output(state))
            }

            WindowEvent::CursorMoved { position, .. } => {
                // Convert physical to logical coordinates
                let x = position.x as f32 / self.scale_factor;
                let y = position.y as f32 / self.scale_factor;
                self.cursor_position = (x, y);

                let event = PointerEvent {
                    x,
                    y,
                    local_x: 0.0, // Computed by call_handler when dispatched
                    local_y: 0.0,
                    button: 0,
                    click_count: 0,
                    pointer_type: PointerType::Mouse,
                    modifiers: self.modifiers,
                    buttons_down: self.buttons_down,
                    view_width: 0.0, // Computed by call_handler when dispatched
                    view_height: 0.0,
                    parent_width: 0.0,
                    parent_height: 0.0,
                };
                self.handle_pointer_event(state, event, PointerEventKind::Move);
                Some(self.platform_output(state))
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

                // Calculate click count for multi-click detection
                let click_count = if *element_state == ElementState::Pressed {
                    self.update_click_count(button_num)
                } else {
                    self.click_count
                };

                let event = PointerEvent {
                    x: self.cursor_position.0,
                    y: self.cursor_position.1,
                    local_x: 0.0, // Computed by call_handler when dispatched
                    local_y: 0.0,
                    button: button_num,
                    click_count,
                    pointer_type: PointerType::Mouse,
                    modifiers: self.modifiers,
                    buttons_down: self.buttons_down,
                    view_width: 0.0, // Computed by call_handler when dispatched
                    view_height: 0.0,
                    parent_width: 0.0,
                    parent_height: 0.0,
                };
                self.handle_pointer_event(state, event, kind);
                Some(self.platform_output(state))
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

                let scroll_phase = match phase {
                    TouchPhase::Started => ScrollPhase::Started,
                    TouchPhase::Moved => ScrollPhase::Moved,
                    TouchPhase::Ended => ScrollPhase::Ended,
                    TouchPhase::Cancelled => ScrollPhase::Cancelled,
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
                self.handle_scroll_event(state, scroll_event);
                Some(self.platform_output(state))
            }

            WindowEvent::KeyboardInput {
                event: key_input, ..
            } => {
                // Dispatch physical key event (Down/Up) for shortcuts and navigation
                if let PhysicalKey::Code(code) = key_input.physical_key
                    && let Some(key) = Key::from_winit(code)
                {
                    let key_event = match key_input.state {
                        ElementState::Pressed => KeyEvent::down(key, self.modifiers),
                        ElementState::Released => KeyEvent::up(key, self.modifiers),
                    };
                    self.handle_key_event(state, key_event);
                }

                // On key press, also dispatch character input from the produced text.
                // This enables text input without requiring IME to be enabled.
                if key_input.state == ElementState::Pressed
                    && let Some(ref text) = key_input.text
                {
                    for ch in text.chars() {
                        let char_event = KeyEvent::char(ch, self.modifiers);
                        self.handle_key_event(state, char_event);
                    }
                }

                // Tab/arrow keys can change focus, which affects IME state
                Some(self.platform_output(state))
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
                self.handle_magnify_event(state, magnify_event);
                Some(self.platform_output(state))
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
                Some(self.platform_output(state))
            }

            _ => None,
        }
    }

    /// Updates click count based on timing, position, and button.
    ///
    /// Returns the new click count (1 for single click, 2 for double, 3 for triple).
    fn update_click_count(&mut self, button: u8) -> u8 {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_click_time);

        let dx = self.cursor_position.0 - self.last_click_pos.0;
        let dy = self.cursor_position.1 - self.last_click_pos.1;
        let distance = (dx * dx + dy * dy).sqrt();

        // Check if this is a continuation of a click sequence
        let is_continuation = button == self.last_click_button
            && elapsed < self.double_click_interval
            && distance < self.double_click_distance;

        self.last_click_time = now;
        self.last_click_pos = self.cursor_position;
        self.last_click_button = button;

        if is_continuation {
            // Cycle through 1, 2, 3, then back to 1
            self.click_count = if self.click_count >= 3 {
                1
            } else {
                self.click_count + 1
            };
        } else {
            self.click_count = 1;
        }

        self.click_count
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
            let _ = on_ime(&event);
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
            .expect("handled");
        assert!(
            output.ime_allowed,
            "a modifier press must not report IME as unwanted"
        );
    }

    #[test]
    fn focus_without_ime_handler_publishes_nothing() {
        let view = View::new().key("btn").on_click(|| {});
        let tree = ViewTree::new(View::new().child(view)).expect("tree");

        let output = tree.platform_output(&focused("btn"));
        assert!(!output.ime_allowed);
        assert!(output.ime_content_type.is_none());
        assert!(output.ime_surrounding_text.is_none());
        assert!(!tree.focused_view_wants_ime(&focused("btn")));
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
