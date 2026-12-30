//! Idle frame suppression via activity tracking.
//!
//! A Lumina app should consume zero CPU when idle — no rendering, no GPU
//! submissions, no wasted battery. This module tracks the sources of activity
//! that require a new frame and provides a single [`ActivityState::needs_frame`]
//! query that the event loop uses to decide whether to call `request_redraw()`.
//!
//! # Activity Sources
//!
//! A frame is needed when **any** of these are true:
//!
//! - Spring animations are active (not yet converged)
//! - Timers are pending (scheduled callbacks haven't fired)
//! - Continuous animations exist (rotate, pulse, breathe)
//! - An input event arrived since the last frame
//! - A signal value changed since the last frame
//! - The application explicitly requested a frame
//!
//! # Usage
//!
//! ```ignore
//! use lumina::{Engine, ActivityState};
//!
//! let engine = Engine::new(240);
//! let activity = ActivityState::new();
//!
//! // In your event handler:
//! // WindowEvent::CursorMoved | KeyboardInput | ... =>
//! activity.mark_input();
//!
//! // In your frame loop (e.g., RedrawRequested or about_to_wait):
//! let animations_active = engine.tick_animations(&mut state);
//! let has_continuous = view_tree.has_continuous_animations();
//!
//! if activity.needs_frame(animations_active, has_continuous) {
//!     window.request_redraw();
//! }
//! ```
//!
//! When `needs_frame()` returns `false`, the app enters idle: no rendering
//! occurs, CPU usage drops to ~0%, and the GPU can power down. The next input
//! event or signal change will wake the loop.

use std::cell::Cell;

/// Thread-local flag set by [`Signal::set()`](crate::api::Signal::set) when
/// any signal value changes. Consumed by [`ActivityState::needs_frame()`].
///
/// This is a thread-local rather than a field on `ActivityState` because signals
/// are `Rc`-based and don't hold a reference to the engine. The thread-local
/// provides a zero-cost communication channel between the signal system and the
/// frame scheduler without requiring any coupling.
pub(crate) fn mark_signals_dirty() {
    let _ = SIGNALS_DIRTY.try_with(|d| d.set(true));
}

/// Returns and clears the signals-dirty flag.
pub(crate) fn take_signals_dirty() -> bool {
    SIGNALS_DIRTY
        .try_with(|d| d.replace(false))
        .unwrap_or(false)
}

thread_local! {
    static SIGNALS_DIRTY: Cell<bool> = const { Cell::new(false) };
}

/// Tracks whether the application needs to render a new frame.
///
/// When all activity sources are quiet, the event loop can skip rendering
/// entirely — no `request_redraw()`, no GPU submission, no battery drain.
///
/// `ActivityState` tracks the "external" activity sources (input events,
/// signal changes, explicit frame requests). Animation and timer state is
/// passed in via [`needs_frame()`](Self::needs_frame) since that information
/// is already computed by [`Engine::tick_animations()`](crate::Engine::tick_animations).
///
/// # Thread Safety
///
/// `ActivityState` uses `Cell<bool>` and is not `Send`/`Sync`. This is
/// intentional — it lives on the event loop thread alongside the signal
/// system and winit event loop.
pub struct ActivityState {
    /// Set by the event loop when any input event arrives (mouse, keyboard, touch).
    input_pending: Cell<bool>,
    /// Set by application code to force a frame (e.g., after a resize or initial paint).
    frame_requested: Cell<bool>,
    /// Whether the previous frame was idle (no rendering occurred).
    was_idle: Cell<bool>,
    /// Count of consecutive idle frames, for diagnostics.
    idle_frames: Cell<u64>,
}

impl ActivityState {
    /// Creates a new activity state.
    ///
    /// Starts with `frame_requested = true` so the first frame always renders.
    pub fn new() -> Self {
        Self {
            input_pending: Cell::new(false),
            frame_requested: Cell::new(true),
            was_idle: Cell::new(false),
            idle_frames: Cell::new(0),
        }
    }

    /// Marks that an input event was received.
    ///
    /// Call this from your event loop for any `WindowEvent` that should wake
    /// rendering: `CursorMoved`, `MouseInput`, `KeyboardInput`, `Touch`,
    /// `MouseWheel`, etc.
    ///
    /// You do **not** need to call this for non-interactive events like
    /// `ScaleFactorChanged` or `CloseRequested` — those are handled separately.
    #[inline]
    pub fn mark_input(&self) {
        self.input_pending.set(true);
    }

    /// Explicitly requests a frame.
    ///
    /// Use this for events that aren't input and aren't signal changes but
    /// still require a redraw: window resize, initial paint, external data
    /// arrival, etc.
    #[inline]
    pub fn request_frame(&self) {
        self.frame_requested.set(true);
    }

    /// Clears pending pre-render activity latches (`input_pending`,
    /// `frame_requested`, and dirty signals) when a caller renders a frame
    /// synchronously outside the normal `about_to_wait` → `RedrawRequested`
    /// cycle (for example, inside `WindowEvent::Resized` during live resize).
    ///
    /// Call this immediately *before* rendering the synchronous frame so any
    /// signals or redraws dirtied *during* that frame still wake the next
    /// cycle, while the already-satisfied resize request does not trigger a
    /// redundant follow-up redraw.
    #[inline]
    pub fn clear_pending(&self) {
        self.input_pending.set(false);
        self.frame_requested.set(false);
        let _ = take_signals_dirty();
        self.was_idle.set(false);
        self.idle_frames.set(0);
    }

    /// Returns `true` if a new frame should be rendered.
    ///
    /// This consumes (clears) all pending flags. Call it once per frame cycle,
    /// typically in `about_to_wait` or just before deciding whether to call
    /// `window.request_redraw()`.
    ///
    /// # Arguments
    ///
    /// * `animations_active` — `true` if `Engine::tick_animations()` returned `true`
    ///   (springs still moving or timers pending). OR in the other per-frame
    ///   tick results here too: `ViewTree::update_overlay_animations()` and
    ///   `InteractionContext::update_presence_animations()` (enter/exit/FLIP
    ///   springs and exit ghosts still owe frames while they return `true`).
    /// * `has_continuous_animations` — `true` if `ViewTree::has_continuous_animations()`
    ///   returned `true` (time-dependent rotate/pulse/breathe animations).
    pub fn needs_frame(&self, animations_active: bool, has_continuous_animations: bool) -> bool {
        let input = self.input_pending.replace(false);
        let signals = take_signals_dirty();
        let requested = self.frame_requested.replace(false);

        let needs = animations_active || has_continuous_animations || input || signals || requested;

        if needs {
            self.was_idle.set(false);
            self.idle_frames.set(0);
        } else {
            self.was_idle.set(true);
            self.idle_frames
                .set(self.idle_frames.get().saturating_add(1));
        }

        needs
    }

    /// Returns `true` if the previous frame was idle (no rendering occurred).
    ///
    /// Useful for logging or adjusting behavior on the first frame after idle
    /// (e.g., resetting the engine accumulator to avoid a burst of ticks).
    #[inline]
    pub fn was_idle(&self) -> bool {
        self.was_idle.get()
    }

    /// Returns the number of consecutive idle frames.
    ///
    /// Resets to 0 when a frame is rendered. Useful for diagnostics.
    #[inline]
    pub fn idle_frame_count(&self) -> u64 {
        self.idle_frames.get()
    }
}

impl Default for ActivityState {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for ActivityState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActivityState")
            .field("input_pending", &self.input_pending.get())
            .field("frame_requested", &self.frame_requested.get())
            .field("was_idle", &self.was_idle.get())
            .field("idle_frames", &self.idle_frames.get())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_state_requests_first_frame() {
        let state = ActivityState::new();
        // First frame should always render (frame_requested starts true)
        assert!(state.needs_frame(false, false));
        // Second frame with no activity should be idle
        assert!(!state.needs_frame(false, false));
    }

    #[test]
    fn input_triggers_frame() {
        let state = ActivityState::new();
        state.needs_frame(false, false); // consume initial request

        state.mark_input();
        assert!(state.needs_frame(false, false));
        // Input consumed, next frame is idle
        assert!(!state.needs_frame(false, false));
    }

    #[test]
    fn explicit_request_triggers_frame() {
        let state = ActivityState::new();
        state.needs_frame(false, false); // consume initial

        state.request_frame();
        assert!(state.needs_frame(false, false));
        assert!(!state.needs_frame(false, false));
    }

    #[test]
    fn animations_active_triggers_frame() {
        let state = ActivityState::new();
        state.needs_frame(false, false); // consume initial

        assert!(state.needs_frame(true, false));
        // Still active on next check
        assert!(state.needs_frame(true, false));
        // Animations stopped
        assert!(!state.needs_frame(false, false));
    }

    #[test]
    fn continuous_animations_trigger_frame() {
        let state = ActivityState::new();
        state.needs_frame(false, false); // consume initial

        assert!(state.needs_frame(false, true));
        assert!(state.needs_frame(false, true));
        assert!(!state.needs_frame(false, false));
    }

    #[test]
    fn signals_dirty_triggers_frame() {
        let state = ActivityState::new();
        state.needs_frame(false, false); // consume initial

        mark_signals_dirty();
        assert!(state.needs_frame(false, false));
        // Signal consumed
        assert!(!state.needs_frame(false, false));
    }

    #[test]
    fn multiple_sources_combined() {
        let state = ActivityState::new();
        state.needs_frame(false, false); // consume initial

        state.mark_input();
        mark_signals_dirty();
        assert!(state.needs_frame(true, true));
        // All consumed except animations_active (passed as arg)
        assert!(state.needs_frame(true, false));
        assert!(!state.needs_frame(false, false));
    }

    #[test]
    fn idle_frame_counting() {
        let state = ActivityState::new();
        state.needs_frame(false, false); // consume initial, not idle yet

        assert_eq!(state.idle_frame_count(), 0);
        assert!(!state.was_idle());

        // First idle frame
        assert!(!state.needs_frame(false, false));
        assert!(state.was_idle());
        assert_eq!(state.idle_frame_count(), 1);

        // Second idle frame
        assert!(!state.needs_frame(false, false));
        assert_eq!(state.idle_frame_count(), 2);

        // Activity resumes
        state.mark_input();
        assert!(state.needs_frame(false, false));
        assert!(!state.was_idle());
        assert_eq!(state.idle_frame_count(), 0);
    }

    #[test]
    fn take_signals_dirty_clears_flag() {
        mark_signals_dirty();
        assert!(take_signals_dirty());
        assert!(!take_signals_dirty());
    }

    #[test]
    fn clear_pending_consumes_prior_latches_but_preserves_subsequent_writes() {
        let state = ActivityState::new();
        state.mark_input();
        state.request_frame();
        mark_signals_dirty();

        state.clear_pending();
        assert!(!state.was_idle());
        assert_eq!(state.idle_frame_count(), 0);
        assert!(!state.needs_frame(false, false));

        // Writes made after `clear_pending` (e.g., during the synchronous frame)
        // must still schedule a follow-up frame.
        state.clear_pending();
        mark_signals_dirty();
        assert!(state.needs_frame(false, false));
    }
}
