//! Reactive state management with Signal/Observer pattern.
//!
//! This module provides a simple but powerful reactive system for building
//! dynamic UIs. The core primitives are:
//!
//! - [`Signal<T>`]: A reactive value that notifies observers when changed
//! - [`Effect`]: A side effect that runs when its dependencies change
//! - [`Computed<T>`]: A derived value computed from other signals
//!
//! # Example
//!
//! ```ignore
//! use lumina::state::{Signal, Effect, Computed};
//!
//! // Create a reactive counter
//! let count = Signal::new(0);
//!
//! // Create an effect that prints when count changes
//! let _effect = Effect::new({
//!     let count = count.clone();
//!     move || {
//!         println!("Count is now: {}", count.get());
//!     }
//! });
//!
//! // Create a computed value that doubles the count
//! let doubled = Computed::new({
//!     let count = count.clone();
//!     move || count.get() * 2
//! });
//!
//! count.set(5);  // Effect runs, prints "Count is now: 5"
//! assert_eq!(doubled.get(), 10);
//! ```

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};

// Thread-local storage for tracking the current effect being executed
thread_local! {
    static CURRENT_EFFECT: RefCell<Option<Weak<EffectInner>>> = const { RefCell::new(None) };
}

// Thread-local storage for batching: defers effect execution until outermost batch completes
thread_local! {
    /// Nesting depth of batch() calls. When > 0, effects are queued instead of run immediately.
    static BATCH_DEPTH: Cell<usize> = const { Cell::new(0) };
    /// Queue of effects to run when the outermost batch completes.
    static PENDING_EFFECTS: RefCell<Vec<Weak<EffectInner>>> = const { RefCell::new(Vec::new()) };
}

/// Unique identifier for signals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SignalId(u64);

impl SignalId {
    fn next() -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self(NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

/// A reactive value that notifies observers when changed.
///
/// Signals are the fundamental primitive for reactive state. When a signal's
/// value changes, all registered effects that depend on it will be re-run.
///
/// # Clone Semantics
///
/// `Signal<T>` uses reference counting internally. Cloning a signal creates
/// a new handle to the same underlying value - changes through one handle
/// are visible through all handles.
///
/// # Example
///
/// ```ignore
/// let name = Signal::new("Alice".to_string());
/// let name2 = name.clone();  // Same underlying signal
///
/// name.set("Bob".to_string());
/// assert_eq!(name2.get(), "Bob");
/// ```
pub struct Signal<T> {
    inner: Rc<SignalInner<T>>,
}

struct SignalInner<T> {
    id: SignalId,
    value: RefCell<T>,
    observers: RefCell<Vec<Weak<EffectInner>>>,
}

impl<T: Clone> Signal<T> {
    /// Creates a new signal with the given initial value.
    pub fn new(value: T) -> Self {
        Self {
            inner: Rc::new(SignalInner {
                id: SignalId::next(),
                value: RefCell::new(value),
                observers: RefCell::new(Vec::new()),
            }),
        }
    }

    /// Returns the current value, tracking this access for reactive updates.
    ///
    /// If called within an [`Effect`], the effect will be registered as a
    /// dependency of this signal and re-run when the signal changes.
    pub fn get(&self) -> T {
        // Track dependency if inside an effect
        CURRENT_EFFECT.with(|current| {
            if let Some(weak_effect) = current.borrow().as_ref() {
                let mut observers = self.inner.observers.borrow_mut();
                // Check if already tracking (avoid duplicates)
                let already_tracked =
                    observers
                        .iter()
                        .any(|w| match (w.upgrade(), weak_effect.upgrade()) {
                            (Some(existing), Some(current)) => Rc::ptr_eq(&existing, &current),
                            _ => false,
                        });
                if !already_tracked {
                    observers.push(weak_effect.clone());
                }
            }
        });

        self.inner.value.borrow().clone()
    }

    /// Returns the current value without tracking dependencies.
    ///
    /// Use this when you need to read a signal's value without creating
    /// a reactive dependency (e.g., in event handlers).
    pub fn get_untracked(&self) -> T {
        self.inner.value.borrow().clone()
    }

    /// Sets a new value, notifying all observers if the value changed.
    ///
    /// Also marks the frame as needing a redraw via the activity tracking
    /// system, so idle frame suppression wakes automatically.
    pub fn set(&self, value: T)
    where
        T: PartialEq,
    {
        let changed = {
            let current = self.inner.value.borrow();
            *current != value
        };

        if changed {
            *self.inner.value.borrow_mut() = value;
            crate::engine::activity::mark_signals_dirty();
            self.notify_observers();
        }
    }

    /// Sets a new value unconditionally, always notifying observers.
    ///
    /// Use this when the value doesn't implement `PartialEq` or when you
    /// want to force a notification even if the value is the same.
    ///
    /// Also marks the frame as needing a redraw via the activity tracking
    /// system.
    pub fn set_unchecked(&self, value: T) {
        *self.inner.value.borrow_mut() = value;
        crate::engine::activity::mark_signals_dirty();
        self.notify_observers();
    }

    /// Writes a new value without notifying observers.
    ///
    /// Use this when you need to update internal state (e.g., scroll bounds)
    /// that should be visible to future `get()` callers but must not trigger
    /// reactive rebuilds.
    pub fn set_quiet(&self, value: T) {
        *self.inner.value.borrow_mut() = value;
    }

    /// Updates the value using a function, notifying observers if changed.
    ///
    /// Also marks the frame as needing a redraw if the value changed.
    pub fn update<F>(&self, f: F)
    where
        F: FnOnce(&mut T),
        T: PartialEq,
    {
        let mut value = self.inner.value.borrow_mut();
        let old = value.clone();
        f(&mut value);
        let changed = *value != old;
        drop(value);

        if changed {
            crate::engine::activity::mark_signals_dirty();
            self.notify_observers();
        }
    }

    /// Returns the signal's unique identifier.
    pub fn id(&self) -> SignalId {
        self.inner.id
    }

    fn notify_observers(&self) {
        // Clean up dead weak references and collect live weak refs
        let weak_effects: Vec<Weak<EffectInner>> = {
            let mut observers = self.inner.observers.borrow_mut();
            observers.retain(|weak| weak.strong_count() > 0);
            observers.clone()
        };

        // Check if we're inside a batch
        let batching = BATCH_DEPTH.with(|depth| depth.get() > 0);

        if batching {
            // Queue effects for later execution
            PENDING_EFFECTS.with(|pending| {
                let mut pending = pending.borrow_mut();
                for weak in weak_effects {
                    // Only add if not already queued (deduplicate by pointer equality)
                    let dominated_already_queued =
                        pending
                            .iter()
                            .any(|queued| match (queued.upgrade(), weak.upgrade()) {
                                (Some(a), Some(b)) => Rc::ptr_eq(&a, &b),
                                _ => false,
                            });
                    if !dominated_already_queued {
                        pending.push(weak);
                    }
                }
            });
        } else {
            // Run effects immediately (with tracking so new dependencies are captured)
            for weak in weak_effects {
                if let Some(effect) = weak.upgrade() {
                    effect.run();
                }
            }
        }
    }
}

impl<T> Clone for Signal<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T: fmt::Debug + Clone> fmt::Debug for Signal<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signal")
            .field("id", &self.inner.id)
            .field("value", &*self.inner.value.borrow())
            .finish()
    }
}

/// A side effect that automatically re-runs when its dependencies change.
///
/// Effects track which signals are accessed during their execution and
/// automatically re-run when any of those signals change.
///
/// # Lifecycle
///
/// Effects run immediately when created and again whenever a dependency
/// changes. When an `Effect` is dropped, it stops running.
///
/// # Example
///
/// ```ignore
/// let count = Signal::new(0);
/// let messages = Rc::new(RefCell::new(Vec::new()));
///
/// let _effect = Effect::new({
///     let count = count.clone();
///     let messages = messages.clone();
///     move || {
///         messages.borrow_mut().push(format!("Count: {}", count.get()));
///     }
/// });
///
/// count.set(1);
/// count.set(2);
///
/// assert_eq!(messages.borrow().len(), 3); // Initial run + 2 updates
/// ```
pub struct Effect {
    #[allow(dead_code)]
    inner: Rc<EffectInner>,
}

struct EffectInner {
    callback: RefCell<Box<dyn Fn()>>,
    running: Cell<bool>,
}

impl Effect {
    /// Creates a new effect that runs the given callback.
    ///
    /// The callback is run immediately and again whenever any signal
    /// accessed within it changes.
    pub fn new<F>(callback: F) -> Self
    where
        F: Fn() + 'static,
    {
        let inner = Rc::new(EffectInner {
            callback: RefCell::new(Box::new(callback)),
            running: Cell::new(false),
        });

        // Run the effect immediately to track dependencies
        inner.run();

        Self { inner }
    }
}

impl EffectInner {
    /// Runs `f` with this effect installed as the current tracking context,
    /// so any `Signal::get()` calls during `f` register this effect as an
    /// observer. Saves and restores the previous context to support nesting.
    fn with_tracking<R>(self: &Rc<Self>, f: impl FnOnce() -> R) -> R {
        let prev = CURRENT_EFFECT.with(|current| current.borrow_mut().replace(Rc::downgrade(self)));

        let result = f();

        CURRENT_EFFECT.with(|current| {
            *current.borrow_mut() = prev;
        });

        result
    }

    /// Runs the effect callback with dependency tracking.
    fn run(self: &Rc<Self>) {
        // Prevent recursive runs (e.g., if an effect modifies a signal it reads)
        if self.running.get() {
            return;
        }

        self.running.set(true);
        self.with_tracking(|| (self.callback.borrow())());
        self.running.set(false);
    }
}

impl fmt::Debug for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Effect").finish_non_exhaustive()
    }
}

/// A change-only derived signal (a memo).
///
/// A `Computed` caches the result of its compute function and recomputes it
/// eagerly whenever a signal read during the last run changes (dependencies
/// are re-tracked dynamically on every run, like [`Effect`]). Downstream
/// observers — effects that call [`get`](Self::get) — subscribe to the
/// *derived* value and are notified only when a recompute produces a value
/// that differs per `PartialEq`. Source changes that leave the derived value
/// identical are absorbed silently.
///
/// This is the primitive for coarse-grained derivation: a size class over a
/// viewport width, a validity flag over a form, a page count over a list —
/// anywhere many upstream changes collapse into few downstream ones.
///
/// # Eager evaluation
///
/// The compute function runs once per source change even if nobody reads the
/// result — that recompute is what determines whether observers need to be
/// notified, so it cannot be deferred. This is the standard memo trade-off:
/// pay a (cheap, pure) recompute per upstream change to suppress (expensive)
/// downstream work.
///
/// # Glitches
///
/// Updates propagate in subscription order, not topological order. If an
/// effect reads both a signal and a `Computed` derived from it (a diamond),
/// the effect may run twice per change or observe one value updated before
/// the other. Wrap multi-signal updates in [`batch`] to reduce intermediate
/// runs; full glitch-freedom is out of scope.
///
/// # Example
///
/// ```ignore
/// #[derive(Clone, Copy, PartialEq, Debug)]
/// enum SizeClass { Compact, Regular }
///
/// let width = Signal::new(390.0_f32);
///
/// let class = Computed::new({
///     let width = width.clone();
///     move || if width.get() < 600.0 { SizeClass::Compact } else { SizeClass::Regular }
/// });
///
/// // An effect reading `class.get()` re-runs only when the class itself
/// // changes, not on every resize pixel:
/// width.set(500.0);  // still Compact — observers not notified
/// width.set(800.0);  // crosses the breakpoint — observers re-run
/// assert_eq!(class.get(), SizeClass::Regular);
/// ```
pub struct Computed<T> {
    inner: Rc<ComputedInner<T>>,
}

struct ComputedInner<T> {
    /// The derived value. `Signal::set`'s `PartialEq` skip provides the
    /// notify-only-on-change gating; its observer list gives downstream
    /// effects something to subscribe to.
    value: Signal<T>,
    /// Keeps the recompute effect alive for as long as any handle exists.
    /// Sources hold only `Weak` references to it, so this is not a cycle:
    /// dropping the last `Computed` handle drops the effect and its
    /// subscriptions die with it.
    _effect: Effect,
}

impl<T: Clone + PartialEq + 'static> Computed<T> {
    /// Creates a new computed value from the given function.
    ///
    /// The function runs once immediately (tracking its signal reads) and
    /// again whenever a tracked signal changes.
    pub fn new<F>(compute: F) -> Self
    where
        F: Fn() -> T + 'static,
    {
        // The recompute effect's callback needs the output signal, but the
        // signal needs an initial value computed under the effect's tracking
        // context (so sources subscribe *this* effect, not an enclosing one —
        // Computed::new may be called from inside a running build effect).
        // Break the ordering knot by creating the effect with a placeholder
        // callback, running the initial compute under its tracking context,
        // then installing the real callback.
        let effect_inner = Rc::new(EffectInner {
            callback: RefCell::new(Box::new(|| {})),
            running: Cell::new(false),
        });

        let value = Signal::new(effect_inner.with_tracking(&compute));

        *effect_inner.callback.borrow_mut() = Box::new({
            let value = value.clone();
            move || value.set(compute())
        });

        Self {
            inner: Rc::new(ComputedInner {
                value,
                _effect: Effect {
                    inner: effect_inner,
                },
            }),
        }
    }

    /// Returns the cached derived value, tracking this access.
    ///
    /// If called within an [`Effect`], the effect subscribes to the derived
    /// value and re-runs only when it changes — not on every source change.
    /// The compute function is never invoked by reads.
    pub fn get(&self) -> T {
        self.inner.value.get()
    }

    /// Returns the cached derived value without tracking dependencies.
    ///
    /// Use this to read the value in event handlers or other non-reactive
    /// contexts without subscribing to changes.
    pub fn get_untracked(&self) -> T {
        self.inner.value.get_untracked()
    }
}

impl<T> Clone for Computed<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T: Clone + fmt::Debug> fmt::Debug for Computed<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Computed")
            .field("value", &self.inner.value.get_untracked())
            .finish()
    }
}

/// Creates a memo (cached, change-only computed value) from a function.
///
/// This is a convenience function equivalent to `Computed::new`.
pub fn memo<T, F>(compute: F) -> Computed<T>
where
    T: Clone + PartialEq + 'static,
    F: Fn() -> T + 'static,
{
    Computed::new(compute)
}

/// Creates an effect that runs when its dependencies change.
///
/// This is a convenience function equivalent to `Effect::new`.
pub fn effect<F>(callback: F) -> Effect
where
    F: Fn() + 'static,
{
    Effect::new(callback)
}

/// Batch multiple signal updates to only trigger effects once.
///
/// By default, each signal update immediately triggers dependent effects.
/// Use `batch` to group multiple updates and only run effects at the end,
/// after all updates are complete. This is useful for:
///
/// - **Performance**: Avoid redundant effect executions when updating multiple signals
/// - **Consistency**: Effects see the final state, not intermediate states
/// - **Avoiding glitches**: Computed values based on multiple signals get consistent snapshots
///
/// # Nested Batches
///
/// Batches can be nested. Effects are only flushed when the outermost batch completes.
///
/// # Example
///
/// ```ignore
/// let x = Signal::new(0);
/// let y = Signal::new(0);
/// let run_count = Rc::new(Cell::new(0));
///
/// let _effect = Effect::new({
///     let x = x.clone();
///     let y = y.clone();
///     let run_count = run_count.clone();
///     move || {
///         let _ = x.get() + y.get();
///         run_count.set(run_count.get() + 1);
///     }
/// });
///
/// // Without batch: effect runs twice (once per set)
/// // With batch: effect runs once with final values
/// batch(|| {
///     x.set(1);  // effect deferred
///     y.set(2);  // effect deferred
/// });
/// // Effect runs once here, seeing x=1, y=2
/// ```
pub fn batch<F, R>(f: F) -> R
where
    F: FnOnce() -> R,
{
    // Increment batch depth
    BATCH_DEPTH.with(|depth| depth.set(depth.get() + 1));

    // Run the closure, capturing any panic to ensure we decrement depth
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));

    // Decrement batch depth
    let should_flush = BATCH_DEPTH.with(|depth| {
        let new_depth = depth.get() - 1;
        depth.set(new_depth);
        new_depth == 0
    });

    // If we're exiting the outermost batch, flush pending effects
    if should_flush {
        flush_pending_effects();
    }

    // Re-throw any panic that occurred
    match result {
        Ok(value) => value,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

/// Flushes all pending effects queued during a batch.
///
/// Effects are deduplicated so each effect runs at most once, even if
/// multiple signals it depends on were updated.
fn flush_pending_effects() {
    // Take the pending effects (replacing with empty vec)
    let pending = PENDING_EFFECTS.with(|p| std::mem::take(&mut *p.borrow_mut()));

    // Run each effect that's still alive
    // Note: We already deduplicated when adding to the queue, but effects may have
    // been dropped since then, so we filter for live ones.
    for weak in pending {
        if let Some(effect) = weak.upgrade() {
            effect.run();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn signal_get_set() {
        let signal = Signal::new(42);
        assert_eq!(signal.get(), 42);

        signal.set(100);
        assert_eq!(signal.get(), 100);
    }

    #[test]
    fn signal_update() {
        let signal = Signal::new(10);
        signal.update(|v| *v += 5);
        assert_eq!(signal.get(), 15);
    }

    #[test]
    fn signal_clone_shares_state() {
        let a = Signal::new("hello".to_string());
        let b = a.clone();

        a.set("world".to_string());
        assert_eq!(b.get(), "world");
    }

    #[test]
    fn effect_runs_immediately() {
        let ran = Rc::new(Cell::new(false));
        let _effect = Effect::new({
            let ran = ran.clone();
            move || {
                ran.set(true);
            }
        });
        assert!(ran.get());
    }

    #[test]
    fn effect_runs_on_signal_change() {
        let signal = Signal::new(0);
        let values = Rc::new(RefCell::new(Vec::new()));

        let _effect = Effect::new({
            let signal = signal.clone();
            let values = values.clone();
            move || {
                values.borrow_mut().push(signal.get());
            }
        });

        signal.set(1);
        signal.set(2);
        signal.set(3);

        assert_eq!(*values.borrow(), vec![0, 1, 2, 3]);
    }

    #[test]
    fn effect_does_not_run_on_same_value() {
        let signal = Signal::new(42);
        let run_count = Rc::new(Cell::new(0));

        let _effect = Effect::new({
            let signal = signal.clone();
            let run_count = run_count.clone();
            move || {
                let _ = signal.get();
                run_count.set(run_count.get() + 1);
            }
        });

        assert_eq!(run_count.get(), 1); // Initial run

        signal.set(42); // Same value
        assert_eq!(run_count.get(), 1); // Should not run again

        signal.set(100); // Different value
        assert_eq!(run_count.get(), 2);
    }

    #[test]
    fn computed_derives_from_signals() {
        let a = Signal::new(2);
        let b = Signal::new(3);

        let sum = Computed::new({
            let a = a.clone();
            let b = b.clone();
            move || a.get() + b.get()
        });

        assert_eq!(sum.get(), 5);

        a.set(10);
        assert_eq!(sum.get(), 13);

        b.set(20);
        assert_eq!(sum.get(), 30);
    }

    #[test]
    fn effect_stops_when_dropped() {
        let signal = Signal::new(0);
        let values = Rc::new(RefCell::new(Vec::new()));

        {
            let _effect = Effect::new({
                let signal = signal.clone();
                let values = values.clone();
                move || {
                    values.borrow_mut().push(signal.get());
                }
            });

            signal.set(1);
            assert_eq!(values.borrow().len(), 2); // 0 and 1
        } // Effect dropped here

        signal.set(2);
        signal.set(3);
        assert_eq!(values.borrow().len(), 2); // Still 2, effect no longer running
    }

    #[test]
    fn get_untracked_does_not_create_dependency() {
        let signal = Signal::new(0);
        let run_count = Rc::new(Cell::new(0));

        let _effect = Effect::new({
            let signal = signal.clone();
            let run_count = run_count.clone();
            move || {
                let _ = signal.get_untracked();
                run_count.set(run_count.get() + 1);
            }
        });

        assert_eq!(run_count.get(), 1); // Initial run

        signal.set(1);
        assert_eq!(run_count.get(), 1); // Should not re-run (untracked)
    }

    #[test]
    fn nested_effects_work() {
        let outer_signal = Signal::new(0);
        let inner_signal = Signal::new(0);
        let outer_count = Rc::new(Cell::new(0));
        let inner_count = Rc::new(Cell::new(0));

        let _outer_effect = Effect::new({
            let outer_signal = outer_signal.clone();
            let outer_count = outer_count.clone();
            move || {
                let _ = outer_signal.get();
                outer_count.set(outer_count.get() + 1);
            }
        });

        let _inner_effect = Effect::new({
            let inner_signal = inner_signal.clone();
            let inner_count = inner_count.clone();
            move || {
                let _ = inner_signal.get();
                inner_count.set(inner_count.get() + 1);
            }
        });

        outer_signal.set(1);
        inner_signal.set(1);

        assert_eq!(outer_count.get(), 2);
        assert_eq!(inner_count.get(), 2);
    }

    #[test]
    fn batch_defers_effect_execution() {
        let x = Signal::new(0);
        let y = Signal::new(0);
        let run_count = Rc::new(Cell::new(0));
        let observed_sum = Rc::new(Cell::new(0));

        let _effect = Effect::new({
            let x = x.clone();
            let y = y.clone();
            let run_count = run_count.clone();
            let observed_sum = observed_sum.clone();
            move || {
                observed_sum.set(x.get() + y.get());
                run_count.set(run_count.get() + 1);
            }
        });

        assert_eq!(run_count.get(), 1); // Initial run
        assert_eq!(observed_sum.get(), 0);

        // Without batch: would run twice
        // With batch: runs once with final values
        batch(|| {
            x.set(10);
            y.set(20);
        });

        assert_eq!(run_count.get(), 2); // Only one additional run
        assert_eq!(observed_sum.get(), 30); // Sees final values
    }

    #[test]
    fn batch_returns_value() {
        let result = batch(|| 42);
        assert_eq!(result, 42);

        let signal = Signal::new(0);
        let result = batch(|| {
            signal.set(5);
            signal.get_untracked() * 2
        });
        assert_eq!(result, 10);
    }

    #[test]
    fn nested_batches_only_flush_at_outermost() {
        let signal = Signal::new(0);
        let run_count = Rc::new(Cell::new(0));

        let _effect = Effect::new({
            let signal = signal.clone();
            let run_count = run_count.clone();
            move || {
                let _ = signal.get();
                run_count.set(run_count.get() + 1);
            }
        });

        assert_eq!(run_count.get(), 1); // Initial run

        batch(|| {
            signal.set(1);
            // Effect still deferred

            batch(|| {
                signal.set(2);
                // Still deferred (inner batch)
            });
            // Inner batch ends, but we're still in outer batch - no flush yet

            signal.set(3);
            // Still deferred
        });
        // Outer batch ends, effects flush now

        assert_eq!(run_count.get(), 2); // Only one additional run total
        assert_eq!(signal.get_untracked(), 3); // Final value
    }

    #[test]
    fn batch_deduplicates_effects() {
        let x = Signal::new(0);
        let run_count = Rc::new(Cell::new(0));

        let _effect = Effect::new({
            let x = x.clone();
            let run_count = run_count.clone();
            move || {
                let _ = x.get();
                run_count.set(run_count.get() + 1);
            }
        });

        assert_eq!(run_count.get(), 1); // Initial run

        // Multiple updates to same signal - effect should only run once
        batch(|| {
            x.set(1);
            x.set(2);
            x.set(3);
        });

        assert_eq!(run_count.get(), 2); // Only one additional run
    }

    #[test]
    fn batch_multiple_signals_same_effect() {
        let x = Signal::new(0);
        let y = Signal::new(0);
        let run_count = Rc::new(Cell::new(0));

        // One effect depending on both signals
        let _effect = Effect::new({
            let x = x.clone();
            let y = y.clone();
            let run_count = run_count.clone();
            move || {
                let _ = x.get() + y.get();
                run_count.set(run_count.get() + 1);
            }
        });

        assert_eq!(run_count.get(), 1); // Initial run

        // Update both signals - effect should still only run once
        batch(|| {
            x.set(1);
            y.set(2);
        });

        assert_eq!(run_count.get(), 2); // Only one additional run
    }

    #[test]
    fn batch_with_no_changes() {
        let signal = Signal::new(42);
        let run_count = Rc::new(Cell::new(0));

        let _effect = Effect::new({
            let signal = signal.clone();
            let run_count = run_count.clone();
            move || {
                let _ = signal.get();
                run_count.set(run_count.get() + 1);
            }
        });

        assert_eq!(run_count.get(), 1);

        // Batch with no actual changes
        batch(|| {
            signal.set(42); // Same value, no change
        });

        assert_eq!(run_count.get(), 1); // No additional runs
    }

    #[test]
    fn effect_retracks_dynamic_dependencies() {
        // Simulates a UI where the build function conditionally reads different
        // signals depending on a "branch" signal (like an active tab).
        let branch = Signal::new(0usize);
        let sig_a = Signal::new(10);
        let sig_b = Signal::new(20);
        let output = Rc::new(Cell::new(0));

        let _effect = Effect::new({
            let branch = branch.clone();
            let sig_a = sig_a.clone();
            let sig_b = sig_b.clone();
            let output = output.clone();
            move || {
                let val = if branch.get() == 0 {
                    sig_a.get()
                } else {
                    sig_b.get()
                };
                output.set(val);
            }
        });

        // Initial: branch=0, reads sig_a
        assert_eq!(output.get(), 10);

        // sig_a change triggers re-run (tracked from initial run)
        sig_a.set(11);
        assert_eq!(output.get(), 11);

        // sig_b change does NOT trigger re-run (not tracked yet)
        sig_b.set(21);
        assert_eq!(output.get(), 11);

        // Switch branch — Effect re-runs, now reads sig_b instead of sig_a
        branch.set(1);
        assert_eq!(output.get(), 21);

        // sig_b change NOW triggers re-run (tracked after branch switch)
        sig_b.set(22);
        assert_eq!(output.get(), 22);
    }

    /// Wraps a compute closure so tests can count invocations.
    fn counted<T: Clone>(
        count: &Rc<Cell<usize>>,
        f: impl Fn() -> T + 'static,
    ) -> impl Fn() -> T + 'static {
        let count = count.clone();
        move || {
            count.set(count.get() + 1);
            f()
        }
    }

    #[test]
    fn computed_caches_value_between_reads() {
        let compute_count = Rc::new(Cell::new(0));
        let source = Signal::new(2);

        let doubled = Computed::new(counted(&compute_count, {
            let source = source.clone();
            move || source.get() * 2
        }));

        assert_eq!(compute_count.get(), 1); // Exactly one compute at construction

        assert_eq!(doubled.get(), 4);
        assert_eq!(doubled.get(), 4);
        assert_eq!(compute_count.get(), 1); // Reads never recompute
    }

    #[test]
    fn computed_recomputes_when_source_changes() {
        let compute_count = Rc::new(Cell::new(0));
        let source = Signal::new(2);

        let doubled = Computed::new(counted(&compute_count, {
            let source = source.clone();
            move || source.get() * 2
        }));

        source.set(5);
        assert_eq!(compute_count.get(), 2);
        assert_eq!(doubled.get(), 10);

        // Setting the source to the same value doesn't recompute
        source.set(5);
        assert_eq!(compute_count.get(), 2);
    }

    #[test]
    fn computed_notifies_observers_only_on_value_change() {
        let source = Signal::new(3);
        // Derived value collapses many source values into one: 0..=9 -> 0, 10..=19 -> 1, ...
        let decade = Computed::new({
            let source = source.clone();
            move || source.get() / 10
        });

        let run_count = Rc::new(Cell::new(0));
        let observed = Rc::new(Cell::new(-1));
        let _effect = Effect::new({
            let decade = decade.clone();
            let run_count = run_count.clone();
            let observed = observed.clone();
            move || {
                observed.set(decade.get());
                run_count.set(run_count.get() + 1);
            }
        });

        assert_eq!(run_count.get(), 1);
        assert_eq!(observed.get(), 0);

        // Source changes, derived value identical — observer must not re-run
        source.set(7);
        source.set(9);
        assert_eq!(run_count.get(), 1);

        // Derived value changes — observer re-runs once
        source.set(15);
        assert_eq!(run_count.get(), 2);
        assert_eq!(observed.get(), 1);
    }

    #[test]
    fn computed_retracks_dynamic_dependencies() {
        let compute_count = Rc::new(Cell::new(0));
        let branch = Signal::new(0usize);
        let sig_a = Signal::new(10);
        let sig_b = Signal::new(20);

        let active = Computed::new(counted(&compute_count, {
            let branch = branch.clone();
            let sig_a = sig_a.clone();
            let sig_b = sig_b.clone();
            move || {
                if branch.get() == 0 {
                    sig_a.get()
                } else {
                    sig_b.get()
                }
            }
        }));

        assert_eq!(active.get(), 10);
        assert_eq!(compute_count.get(), 1);

        // sig_a is tracked from the initial run
        sig_a.set(11);
        assert_eq!(active.get(), 11);
        assert_eq!(compute_count.get(), 2);

        // sig_b is not tracked yet — no recompute
        sig_b.set(21);
        assert_eq!(compute_count.get(), 2);
        assert_eq!(active.get(), 11);

        // Switching the branch re-tracks: now sig_b drives recomputes
        branch.set(1);
        assert_eq!(active.get(), 21);

        sig_b.set(22);
        assert_eq!(active.get(), 22);
    }

    #[test]
    fn computed_batches_source_updates() {
        let compute_count = Rc::new(Cell::new(0));
        let a = Signal::new(1);
        let b = Signal::new(2);

        let sum = Computed::new(counted(&compute_count, {
            let a = a.clone();
            let b = b.clone();
            move || a.get() + b.get()
        }));

        let run_count = Rc::new(Cell::new(0));
        let observed = Rc::new(Cell::new(0));
        let _effect = Effect::new({
            let sum = sum.clone();
            let run_count = run_count.clone();
            let observed = observed.clone();
            move || {
                observed.set(sum.get());
                run_count.set(run_count.get() + 1);
            }
        });

        batch(|| {
            a.set(10);
            b.set(20);
        });

        // One recompute for both source updates, one observer run with the
        // final value — no intermediate states observed.
        assert_eq!(compute_count.get(), 2); // construction + one batched recompute
        assert_eq!(run_count.get(), 2); // initial + one batched notification
        assert_eq!(observed.get(), 30);
    }

    #[test]
    fn computed_created_inside_effect_tracks_privately() {
        // A Computed built inside a running effect (e.g. a build closure) must
        // subscribe its *own* effect to the sources, not the enclosing one.
        let source = Signal::new(1);
        let outer_runs = Rc::new(Cell::new(0));
        let created = Rc::new(RefCell::new(Vec::new()));

        let _outer = Effect::new({
            let source = source.clone();
            let outer_runs = outer_runs.clone();
            let created = created.clone();
            move || {
                outer_runs.set(outer_runs.get() + 1);
                let c = Computed::new({
                    let source = source.clone();
                    move || source.get() * 2
                });
                created.borrow_mut().push(c);
            }
        });

        assert_eq!(outer_runs.get(), 1);

        // The source change recomputes the Computed but must not re-run the
        // outer effect (which never read the source directly).
        source.set(5);
        assert_eq!(outer_runs.get(), 1);
        assert_eq!(created.borrow()[0].get(), 10);
    }

    #[test]
    fn computed_stops_and_unsubscribes_on_drop() {
        let compute_count = Rc::new(Cell::new(0));
        let source = Signal::new(1);

        {
            let _derived = Computed::new(counted(&compute_count, {
                let source = source.clone();
                move || source.get() + 1
            }));
            assert_eq!(source.inner.observers.borrow().len(), 1);
        } // Computed dropped: its effect (the source's only observer) dies

        source.set(2);
        assert_eq!(compute_count.get(), 1); // No recompute after drop

        // notify_observers pruned the dead weak reference
        assert!(source.inner.observers.borrow().is_empty());
    }

    #[test]
    fn computed_clone_shares_state() {
        let source = Signal::new(1);
        let a = Computed::new({
            let source = source.clone();
            move || source.get() * 10
        });
        let b = a.clone();

        source.set(3);
        assert_eq!(a.get(), 30);
        assert_eq!(b.get(), 30);
    }
}
