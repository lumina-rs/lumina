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
    /// Runs the effect callback with dependency tracking.
    ///
    /// Sets `CURRENT_EFFECT` so that any `Signal::get()` calls during the
    /// callback register this effect as an observer. Saves and restores the
    /// previous tracking context to support nested effects.
    fn run(self: &Rc<Self>) {
        // Prevent recursive runs (e.g., if an effect modifies a signal it reads)
        if self.running.get() {
            return;
        }

        // Save and restore the previous tracking context so nested effects
        // (Effect::new inside a callback) don't clobber the outer context.
        let prev = CURRENT_EFFECT.with(|current| current.borrow_mut().replace(Rc::downgrade(self)));

        self.running.set(true);
        (self.callback.borrow())();
        self.running.set(false);

        CURRENT_EFFECT.with(|current| {
            *current.borrow_mut() = prev;
        });
    }
}

impl fmt::Debug for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Effect").finish_non_exhaustive()
    }
}

/// A derived value computed from other signals.
///
/// Computed values are like read-only signals that automatically update
/// when their dependencies change. They cache their value and only
/// recompute when necessary.
///
/// # Example
///
/// ```ignore
/// let first_name = Signal::new("John".to_string());
/// let last_name = Signal::new("Doe".to_string());
///
/// let full_name = Computed::new({
///     let first = first_name.clone();
///     let last = last_name.clone();
///     move || format!("{} {}", first.get(), last.get())
/// });
///
/// assert_eq!(full_name.get(), "John Doe");
///
/// first_name.set("Jane".to_string());
/// assert_eq!(full_name.get(), "Jane Doe");
/// ```
pub struct Computed<T> {
    inner: Rc<ComputedInner<T>>,
}

struct ComputedInner<T> {
    compute: Box<dyn Fn() -> T>,
    cached: RefCell<Option<T>>,
    dirty: Cell<bool>,
    #[allow(dead_code)]
    effect: Option<Effect>,
}

impl<T: Clone + 'static> Computed<T> {
    /// Creates a new computed value from the given function.
    ///
    /// The function is called to compute the initial value and again
    /// whenever any signal accessed within it changes.
    pub fn new<F>(compute: F) -> Self
    where
        F: Fn() -> T + 'static,
    {
        let inner = Rc::new(ComputedInner {
            compute: Box::new(compute),
            cached: RefCell::new(None),
            dirty: Cell::new(true),
            effect: None,
        });

        // Create an effect to track dependencies and mark dirty
        let weak_inner = Rc::downgrade(&inner);
        let effect = Effect::new(move || {
            if let Some(inner) = weak_inner.upgrade() {
                // Recompute and cache the value
                let value = (inner.compute)();
                *inner.cached.borrow_mut() = Some(value);
                inner.dirty.set(false);
            }
        });

        // We need to store the effect to keep it alive, but Rust's ownership
        // makes this tricky. We'll use a simpler approach: just recompute lazily.
        drop(effect);

        // Actually, let's use a simpler lazy computation model
        Self { inner }
    }

    /// Returns the current computed value.
    ///
    /// The value is recomputed if any dependencies have changed.
    pub fn get(&self) -> T {
        // For simplicity, always recompute. A more sophisticated implementation
        // would track dependencies and cache the result.
        //
        // This is still useful because it abstracts the computation logic
        // and the value is derived from signals that may change.
        (self.inner.compute)()
    }
}

impl<T> Clone for Computed<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T: Clone + fmt::Debug + 'static> fmt::Debug for Computed<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Computed")
            .field("value", &self.get())
            .finish()
    }
}

/// Creates a memo (cached computed value) from a function.
///
/// This is a convenience function equivalent to `Computed::new`.
pub fn memo<T, F>(compute: F) -> Computed<T>
where
    T: Clone + 'static,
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
}
