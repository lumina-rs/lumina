//! Timer system for deferred callbacks.
//!
//! Provides a mechanism for scheduling callbacks to fire after a delay,
//! designed to work with event handlers that can't directly mutate ViewTree
//! or InteractionContext.
//!
//! # Architecture
//!
//! Event handlers (`on_mouse_enter`, `on_click`, etc.) receive `&PointerEvent`
//! and return `EventResult` — they can't schedule future work directly.
//! The timer system solves this with a shared request queue:
//!
//! 1. [`TimerHandle`] is a cheap, cloneable handle that closures capture
//! 2. Handlers push [`TimerRequest`]s into the handle's internal queue
//! 3. [`InteractionContext::tick_timers()`] drains the queue and manages timers
//! 4. Expired timers fire their callbacks
//!
//! # Example
//!
//! ```ignore
//! use lumina::TimerHandle;
//! use std::time::Duration;
//!
//! let timer = state.timer_handle();
//! let submenu_open = Signal::new(false);
//!
//! View::new()
//!     .on_mouse_enter({
//!         let timer = timer.clone();
//!         let open = submenu_open.clone();
//!         move |_| {
//!             timer.cancel("close-submenu");
//!             timer.schedule("open-submenu", Duration::from_millis(200), {
//!                 let open = open.clone();
//!                 move || open.set(true)
//!             });
//!             EventResult::Propagate
//!         }
//!     })
//!     .on_mouse_leave({
//!         let timer = timer.clone();
//!         let open = submenu_open.clone();
//!         move |_| {
//!             timer.cancel("open-submenu");
//!             timer.schedule("close-submenu", Duration::from_millis(300), {
//!                 let open = open.clone();
//!                 move || open.set(false)
//!             });
//!             EventResult::Propagate
//!         }
//!     })
//! ```

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

// ==========================================================================
// Timer Handle (public, cloneable, captured by closures)
// ==========================================================================

/// A handle for scheduling timers from event handlers.
///
/// `TimerHandle` is cheaply cloneable and designed to be captured by event
/// handler closures. Timer requests are buffered internally and processed
/// during the next [`InteractionContext::tick_timers()`](super::InteractionContext::tick_timers) call.
///
/// # Thread Safety
///
/// `TimerHandle` uses `Rc<RefCell<...>>` and is not `Send` or `Sync`.
/// This is intentional — UI event handlers run on a single thread.
#[derive(Clone)]
pub struct TimerHandle {
    requests: Rc<RefCell<Vec<TimerRequest>>>,
}

impl TimerHandle {
    /// Schedule a callback to fire after `delay`.
    ///
    /// If a timer with this key already exists, it is replaced.
    /// Keys should be descriptive (e.g., `"open-submenu"`, `"toast-dismiss"`).
    pub fn schedule(
        &self,
        key: impl Into<Cow<'static, str>>,
        delay: Duration,
        callback: impl FnOnce() + 'static,
    ) {
        self.requests.borrow_mut().push(TimerRequest::Schedule {
            key: key.into(),
            delay_secs: delay.as_secs_f32(),
            callback: Box::new(callback),
        });
    }

    /// Cancel a pending timer by key.
    ///
    /// If no timer with this key exists, this is a no-op.
    pub fn cancel(&self, key: impl Into<Cow<'static, str>>) {
        self.requests
            .borrow_mut()
            .push(TimerRequest::Cancel { key: key.into() });
    }

    /// Pauses a pending timer by key: its remaining time stops running down
    /// until [`resume`](Self::resume).
    ///
    /// If no timer with this key exists, this is a no-op. Scheduling the key
    /// again replaces the timer with one that runs.
    pub fn pause(&self, key: impl Into<Cow<'static, str>>) {
        self.requests
            .borrow_mut()
            .push(TimerRequest::Pause { key: key.into() });
    }

    /// Resumes a timer paused by [`pause`](Self::pause), with the time it
    /// had left.
    ///
    /// If no timer with this key exists, or it is not paused, this is a
    /// no-op.
    pub fn resume(&self, key: impl Into<Cow<'static, str>>) {
        self.requests
            .borrow_mut()
            .push(TimerRequest::Resume { key: key.into() });
    }

    /// Returns the number of pending (not yet processed) requests.
    ///
    /// This counts requests that have been pushed but not yet drained
    /// by `tick_timers()`. Useful for testing.
    #[must_use]
    pub fn pending_request_count(&self) -> usize {
        self.requests.borrow().len()
    }
}

impl std::fmt::Debug for TimerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TimerHandle")
            .field("pending_requests", &self.requests.borrow().len())
            .finish()
    }
}

// ==========================================================================
// Timer Request (internal, pushed by handle, consumed by manager)
// ==========================================================================

/// A buffered timer operation, created by [`TimerHandle`] and consumed
/// by [`TimerManager`].
enum TimerRequest {
    /// Schedule a new timer (replaces existing timer with same key).
    Schedule {
        key: Cow<'static, str>,
        delay_secs: f32,
        callback: Box<dyn FnOnce()>,
    },
    /// Cancel an existing timer by key.
    Cancel { key: Cow<'static, str> },
    /// Stop an existing timer's remaining time running down.
    Pause { key: Cow<'static, str> },
    /// Let a paused timer's remaining time run down again.
    Resume { key: Cow<'static, str> },
}

// ==========================================================================
// Timer Entry (internal, managed by TimerManager)
// ==========================================================================

/// A single active timer with remaining time and callback.
struct TimerEntry {
    key: Cow<'static, str>,
    remaining: f32,
    /// Paused: `remaining` holds, and the timer neither fires nor asks for a
    /// frame.
    paused: bool,
    callback: Option<Box<dyn FnOnce()>>,
}

// ==========================================================================
// Timer Manager (internal, owned by InteractionContext)
// ==========================================================================

/// Manages active timers and processes requests from [`TimerHandle`]s.
///
/// This is an internal type owned by [`InteractionContext`]. It is not
/// exposed in the public API — users interact with timers exclusively
/// through [`TimerHandle`].
pub(crate) struct TimerManager {
    /// The shared request queue. Clones of this `Rc` are held by
    /// all [`TimerHandle`]s created from this manager.
    requests: Rc<RefCell<Vec<TimerRequest>>>,
    /// Active timers, keyed by name.
    timers: Vec<TimerEntry>,
}

impl TimerManager {
    /// Creates a new empty timer manager.
    pub(crate) fn new() -> Self {
        Self {
            requests: Rc::new(RefCell::new(Vec::new())),
            timers: Vec::new(),
        }
    }

    /// Creates a [`TimerHandle`] that shares this manager's request queue.
    pub(crate) fn handle(&self) -> TimerHandle {
        TimerHandle {
            requests: Rc::clone(&self.requests),
        }
    }

    /// Process pending requests and tick active timers.
    ///
    /// Drains the request queue, applies its operations, then decrements
    /// the remaining time of every timer that is not paused by `dt`. Fires
    /// and removes any timers that have expired.
    ///
    /// Returns `true` if any timers are still running after ticking. A
    /// paused timer is not: nothing about it changes until it is resumed.
    pub(crate) fn tick(&mut self, dt: f32) -> bool {
        // Drain requests from the shared queue
        let requests: Vec<TimerRequest> = {
            let mut queue = self.requests.borrow_mut();
            std::mem::take(&mut *queue)
        };

        for request in requests {
            match request {
                TimerRequest::Schedule {
                    key,
                    delay_secs,
                    callback,
                } => {
                    // Remove existing timer with same key (replace semantics)
                    self.timers.retain(|t| t.key != key);
                    self.timers.push(TimerEntry {
                        key,
                        remaining: delay_secs,
                        paused: false,
                        callback: Some(callback),
                    });
                }
                TimerRequest::Cancel { key } => {
                    self.timers.retain(|t| t.key != key);
                }
                TimerRequest::Pause { key } => self.set_paused(&key, true),
                TimerRequest::Resume { key } => self.set_paused(&key, false),
            }
        }

        // Tick timers and fire expired ones inside one reactive batch so
        // multi-signal callbacks (and co-expiring timers) flush effects once,
        // after fired entries have already been removed.
        crate::api::batch(|| {
            let mut fired_indices = Vec::new();
            for (i, timer) in self.timers.iter_mut().enumerate() {
                if timer.paused {
                    continue;
                }
                timer.remaining -= dt;
                if timer.remaining <= 0.0 {
                    if let Some(callback) = timer.callback.take() {
                        callback();
                    }
                    fired_indices.push(i);
                }
            }

            // Remove fired timers (reverse order to maintain indices)
            for i in fired_indices.into_iter().rev() {
                self.timers.swap_remove(i);
            }
        });

        self.timers.iter().any(|t| !t.paused)
    }

    fn set_paused(&mut self, key: &str, paused: bool) {
        if let Some(timer) = self.timers.iter_mut().find(|t| t.key == key) {
            timer.paused = paused;
        }
    }

    /// Returns the number of active (ticking) timers.
    #[cfg(test)]
    pub(crate) fn active_count(&self) -> usize {
        self.timers.len()
    }

    /// Seconds until the soonest timer is due, across both active timers and
    /// requests not yet drained by [`Self::tick`].
    ///
    /// A frame pacer needs this to schedule a wake-up; without it a scheduled
    /// callback fires only when something else happens to wake the loop.
    /// Queued requests count because a handler running after a frame's tick
    /// (an `on_tick` closure, a main-thread message) leaves its request
    /// undrained until the next tick — the case that would otherwise sleep
    /// indefinitely.
    ///
    /// A queued `Cancel` or `Pause` is not subtracted: it could only make the
    /// answer sooner than necessary, and waking a frame early costs one frame
    /// where waking late is the bug this exists to prevent. A paused timer is
    /// due only once a queued `Resume` names it.
    pub(crate) fn next_deadline(&self) -> Option<f32> {
        let requests = self.requests.borrow();
        let resuming = |key: &str| {
            requests
                .iter()
                .any(|r| matches!(r, TimerRequest::Resume { key: resumed } if resumed == key))
        };
        self.timers
            .iter()
            .filter(|t| !t.paused || resuming(&t.key))
            .map(|t| t.remaining)
            .chain(requests.iter().filter_map(|r| match r {
                TimerRequest::Schedule { delay_secs, .. } => Some(*delay_secs),
                _ => None,
            }))
            .fold(None, |soonest: Option<f32>, d| {
                Some(soonest.map_or(d, |s| s.min(d)))
            })
    }

    /// Clears all active timers and pending requests.
    pub(crate) fn clear(&mut self) {
        self.timers.clear();
        self.requests.borrow_mut().clear();
    }

    /// Returns whether a timer with the given key is active.
    #[must_use]
    pub(crate) fn has_timer(&self, key: &str) -> bool {
        self.timers.iter().any(|t| t.key == key)
    }
}

impl Default for TimerManager {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for TimerManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TimerManager")
            .field("active_timers", &self.timers.len())
            .field("pending_requests", &self.requests.borrow().len())
            .finish()
    }
}

impl Clone for TimerManager {
    /// Clones the timer manager.
    ///
    /// **Note:** Callbacks are not cloneable, so the clone starts with no
    /// active timers but shares the same request queue. This is primarily
    /// useful for `InteractionContext::clone()`.
    fn clone(&self) -> Self {
        Self {
            requests: Rc::clone(&self.requests),
            timers: Vec::new(),
        }
    }
}

// ==========================================================================
// Tests
// ==========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn handle_schedule_and_tick() {
        let mut mgr = TimerManager::new();
        let handle = mgr.handle();

        let fired = Rc::new(Cell::new(false));
        let fired_clone = Rc::clone(&fired);

        handle.schedule("test", Duration::from_millis(100), move || {
            fired_clone.set(true);
        });

        // Should not fire yet (only 50ms elapsed)
        assert!(mgr.tick(0.05));
        assert!(!fired.get());
        assert_eq!(mgr.active_count(), 1);

        // Should fire now (total 150ms > 100ms)
        mgr.tick(0.1);
        assert!(fired.get());
        assert_eq!(mgr.active_count(), 0);
    }

    /// A timer scheduled for `delay` whose manager and handle the caller
    /// drives, and whether it has fired.
    fn timer(delay: Duration) -> (TimerManager, TimerHandle, Rc<Cell<bool>>) {
        let mgr = TimerManager::new();
        let handle = mgr.handle();
        let fired = Rc::new(Cell::new(false));
        handle.schedule("test", delay, {
            let fired = Rc::clone(&fired);
            move || fired.set(true)
        });
        (mgr, handle, fired)
    }

    /// A paused timer holds the time it had left however long the pause,
    /// and runs it down again once resumed.
    #[test]
    fn a_paused_timer_resumes_with_the_time_it_had_left() {
        let (mut mgr, handle, fired) = timer(Duration::from_secs(1));
        mgr.tick(0.4);

        handle.pause("test");
        mgr.tick(60.0);
        assert!(!fired.get(), "a paused timer does not fire");
        assert!(mgr.has_timer("test"));

        handle.resume("test");
        mgr.tick(0.5);
        assert!(!fired.get(), "0.6 s were left and 0.5 s have run");
        mgr.tick(0.2);
        assert!(fired.get());
    }

    /// Nothing about a paused timer changes with time, so it asks for no
    /// frame and no wake-up until a resume is queued.
    #[test]
    fn a_paused_timer_asks_for_no_frame() {
        let (mut mgr, handle, _fired) = timer(Duration::from_secs(1));
        handle.pause("test");

        assert!(!mgr.tick(0.25), "only a paused timer is left");
        assert_eq!(mgr.next_deadline(), None);

        handle.resume("test");
        assert_eq!(mgr.next_deadline(), Some(1.0), "due once it resumes");
        assert!(mgr.tick(0.25));
        assert_eq!(mgr.next_deadline(), Some(0.75));
    }

    /// Scheduling a paused timer's key again replaces it with one that runs.
    #[test]
    fn scheduling_again_replaces_a_paused_timer() {
        let (mut mgr, handle, _first) = timer(Duration::from_secs(1));
        handle.pause("test");
        mgr.tick(0.0);

        let fired = Rc::new(Cell::new(false));
        handle.schedule("test", Duration::from_millis(100), {
            let fired = Rc::clone(&fired);
            move || fired.set(true)
        });
        mgr.tick(0.2);

        assert!(fired.get());
    }

    /// Pausing or resuming a key no timer has does nothing.
    #[test]
    fn pausing_an_unknown_key_is_a_no_op() {
        let (mut mgr, handle, fired) = timer(Duration::from_millis(100));
        handle.pause("another");
        handle.resume("another");

        mgr.tick(0.2);

        assert!(fired.get());
    }

    #[test]
    fn handle_cancel_before_fire() {
        let mut mgr = TimerManager::new();
        let handle = mgr.handle();

        let fired = Rc::new(Cell::new(false));
        let fired_clone = Rc::clone(&fired);

        handle.schedule("test", Duration::from_millis(200), move || {
            fired_clone.set(true);
        });

        // Process the schedule
        mgr.tick(0.05);
        assert_eq!(mgr.active_count(), 1);

        // Cancel it
        handle.cancel("test");
        mgr.tick(0.0);
        assert_eq!(mgr.active_count(), 0);

        // Tick past the original delay — should not fire
        mgr.tick(0.3);
        assert!(!fired.get());
    }

    #[test]
    fn schedule_replaces_existing_key() {
        let mut mgr = TimerManager::new();
        let handle = mgr.handle();

        let first_fired = Rc::new(Cell::new(false));
        let second_fired = Rc::new(Cell::new(false));

        let first_clone = Rc::clone(&first_fired);
        handle.schedule("key", Duration::from_millis(100), move || {
            first_clone.set(true);
        });

        let second_clone = Rc::clone(&second_fired);
        handle.schedule("key", Duration::from_millis(200), move || {
            second_clone.set(true);
        });

        // Process both — second should replace first
        mgr.tick(0.0);
        assert_eq!(mgr.active_count(), 1);

        // After 150ms — first would have fired, but it was replaced
        mgr.tick(0.15);
        assert!(!first_fired.get());
        assert!(!second_fired.get());

        // After 250ms total — second fires
        mgr.tick(0.1);
        assert!(!first_fired.get());
        assert!(second_fired.get());
    }

    #[test]
    fn multiple_timers_independent() {
        let mut mgr = TimerManager::new();
        let handle = mgr.handle();

        let a_fired = Rc::new(Cell::new(false));
        let b_fired = Rc::new(Cell::new(false));

        let a = Rc::clone(&a_fired);
        handle.schedule("a", Duration::from_millis(100), move || a.set(true));

        let b = Rc::clone(&b_fired);
        handle.schedule("b", Duration::from_millis(300), move || b.set(true));

        mgr.tick(0.0); // Process requests

        // After 150ms: a fires, b still active
        assert!(mgr.tick(0.15));
        assert!(a_fired.get());
        assert!(!b_fired.get());
        assert_eq!(mgr.active_count(), 1);

        // After 350ms total: b fires
        mgr.tick(0.2);
        assert!(b_fired.get());
        assert_eq!(mgr.active_count(), 0);
    }

    #[test]
    fn cancel_nonexistent_is_noop() {
        let mut mgr = TimerManager::new();
        let handle = mgr.handle();

        handle.cancel("nonexistent");
        mgr.tick(0.0); // Should not panic
        assert_eq!(mgr.active_count(), 0);
    }

    #[test]
    fn handle_is_cloneable() {
        let mgr = TimerManager::new();
        let handle1 = mgr.handle();
        let handle2 = handle1.clone();

        let fired = Rc::new(Cell::new(false));
        let f = Rc::clone(&fired);

        // Schedule from clone
        handle2.schedule("test", Duration::from_millis(50), move || f.set(true));

        // Cancel from original
        handle1.cancel("test");

        assert_eq!(handle1.pending_request_count(), 2);
        assert_eq!(handle2.pending_request_count(), 2); // Same underlying queue
    }

    #[test]
    fn tick_returns_false_when_empty() {
        let mut mgr = TimerManager::new();
        assert!(!mgr.tick(0.1));
    }

    #[test]
    fn clear_removes_all() {
        let mut mgr = TimerManager::new();
        let handle = mgr.handle();

        handle.schedule("a", Duration::from_secs(1), || {});
        handle.schedule("b", Duration::from_secs(2), || {});
        mgr.tick(0.0); // Process requests

        assert_eq!(mgr.active_count(), 2);
        mgr.clear();
        assert_eq!(mgr.active_count(), 0);
    }

    #[test]
    fn has_timer_query() {
        let mut mgr = TimerManager::new();
        let handle = mgr.handle();

        handle.schedule("hover-delay", Duration::from_millis(200), || {});
        mgr.tick(0.0);

        assert!(mgr.has_timer("hover-delay"));
        assert!(!mgr.has_timer("nonexistent"));
    }

    #[test]
    fn zero_delay_fires_immediately() {
        let mut mgr = TimerManager::new();
        let handle = mgr.handle();

        let fired = Rc::new(Cell::new(false));
        let f = Rc::clone(&fired);

        handle.schedule("instant", Duration::ZERO, move || f.set(true));

        mgr.tick(0.0);
        assert!(fired.get());
    }

    #[test]
    fn callback_can_schedule_new_timer() {
        let mut mgr = TimerManager::new();
        let handle = mgr.handle();

        let second_fired = Rc::new(Cell::new(false));
        let sf = Rc::clone(&second_fired);

        let inner_handle = handle.clone();
        handle.schedule("first", Duration::from_millis(100), move || {
            inner_handle.schedule("second", Duration::from_millis(100), move || {
                sf.set(true);
            });
        });

        // First timer fires
        mgr.tick(0.15);
        assert!(!second_fired.get());

        // Second timer (scheduled by first's callback) fires
        mgr.tick(0.15);
        assert!(second_fired.get());
    }

    #[test]
    fn hover_delay_pattern() {
        // Simulates the menu hover-to-open / hover-to-close pattern
        let mut mgr = TimerManager::new();
        let handle = mgr.handle();

        let submenu_open = Rc::new(Cell::new(false));

        // Mouse enters menu item → schedule open
        {
            let h = handle.clone();
            let open = Rc::clone(&submenu_open);
            // Simulates on_mouse_enter handler
            h.cancel("close-submenu");
            h.schedule("open-submenu", Duration::from_millis(200), move || {
                open.set(true);
            });
        }

        // 100ms later — not yet open
        mgr.tick(0.1);
        assert!(!submenu_open.get());

        // 250ms total — open fires
        mgr.tick(0.15);
        assert!(submenu_open.get());

        // Mouse leaves → schedule close
        {
            let h = handle.clone();
            let open = Rc::clone(&submenu_open);
            h.cancel("open-submenu");
            h.schedule("close-submenu", Duration::from_millis(300), move || {
                open.set(false);
            });
        }

        // 100ms into close delay — mouse re-enters → cancel close, re-open
        mgr.tick(0.1);
        assert!(submenu_open.get()); // Still open

        {
            let h = handle.clone();
            h.cancel("close-submenu");
            // No need to schedule open again — it's already open
        }
        mgr.tick(0.0);

        // 500ms later — nothing fires, submenu stays open
        mgr.tick(0.5);
        assert!(submenu_open.get());
    }
}
