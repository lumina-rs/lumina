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

        let ime_allowed = self.focused_view_wants_ime(state);

        PlatformOutput {
            cursor: Some(cursor),
            ime_allowed,
            // Caret geometry comes from text shaping in the compositor's
            // render path; the Renderer joins it in (`attach_ime_caret`).
            ime_cursor_rect: None,
        }
    }

    /// Returns whether the currently focused view has an IME handler.
    ///
    /// This checks both overlay trees and the main tree. When `true`,
    /// the window should enable IME input via `window.set_ime_allowed(true)`.
    pub fn focused_view_wants_ime(&self, state: &super::InteractionContext) -> bool {
        let Some(focused_key) = state.focused() else {
            return false;
        };

        // Check overlay trees first (front-to-back)
        for overlay in self.overlays.iter().rev() {
            if let Some(id) = overlay.tree.find_view_by_key(focused_key) {
                return overlay.tree.view_has_ime_handler(id);
            }
        }

        // Fall back to main tree
        self.find_view_by_key(focused_key)
            .is_some_and(|id| self.view_has_ime_handler(id))
    }

    /// Returns whether a specific view has an IME handler attached.
    fn view_has_ime_handler(&self, view_id: crate::api::ViewId) -> bool {
        self.view_at(view_id)
            .and_then(|view| view.handlers.as_ref())
            .is_some_and(|h| h.on_ime.is_some())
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
                Some(PlatformOutput::default())
            }

            WindowEvent::ModifiersChanged(modifiers) => {
                let state = modifiers.state();
                self.modifiers = Modifiers {
                    shift: state.shift_key(),
                    ctrl: state.control_key(),
                    alt: state.alt_key(),
                    meta: state.super_key(),
                };
                Some(PlatformOutput::default())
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
                Some(PlatformOutput::default())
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
                Some(PlatformOutput::default())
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
                Some(PlatformOutput::default())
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
