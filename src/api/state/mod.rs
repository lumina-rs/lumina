//! Reactive state management: glitch-free signals, effects, and memos.
//!
//! This module provides the reactive system for building dynamic UIs. The
//! core primitives are:
//!
//! - [`Signal<T>`]: A reactive value that notifies observers when changed
//! - [`Effect`]: A side effect that runs when its dependencies change
//! - [`Computed<T>`]: A lazy derived value computed from other signals
//!
//! # Propagation guarantees
//!
//! Updates propagate with **push-pull mark-and-sweep** (see `node.rs` for
//! the mechanics), which yields these invariants per transaction — one `set()`
//! outside a [`batch`], or one outermost `batch`:
//!
//! 1. Every effect callback runs **at most once**, after all values settled.
//! 2. Every value an effect reads is the transaction's **settled** value —
//!    diamonds (an effect reading a signal *and* something derived from it)
//!    cannot expose half-propagated state.
//! 3. A `Computed` recomputes **at most once**, and only when actually read
//!    (directly or by a flushing effect). An unread `Computed` costs one
//!    flag write per upstream change.
//! 4. A recompute that produces an equal value (`PartialEq`) stops the wave:
//!    downstream nodes neither recompute nor re-run.
//!
//! Effects still run synchronously: by the time an unbatched `set()`
//! returns, every dependent effect has run. What no longer happens is
//! *nested* execution — a `set()` inside a running effect callback queues
//! dependents; they run after the current callback finishes, still within
//! the same flush.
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

mod computed;
mod effect;
mod linked;
mod node;
mod owner;
mod resource;
mod signal;
mod store;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod proptests;
#[cfg(test)]
mod tests;

pub use computed::Computed;
pub use effect::Effect;
pub use linked::{LinkedSignal, linked_signal};
pub use owner::{Owner, create_root, on_cleanup};
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use resource::pending_applier_count;
#[cfg(all(
    not(target_arch = "wasm32"),
    any(
        test,
        all(
            not(any(target_os = "android", target_os = "ios")),
            feature = "desktop"
        )
    )
))]
pub(crate) use resource::spawn_ui_task;
#[cfg(not(target_arch = "wasm32"))]
pub use resource::{BoxFuture, set_task_spawner, set_task_waker};
pub use resource::{Resource, ResourceState, drain_async_tasks};
pub use signal::{Signal, SignalId};
pub use store::{OptionField, PathSegment, Store, StoreField, StorePath};

/// Runs `f` with dependency tracking suspended.
///
/// Signals, memos, and stores read directly inside `f` will not subscribe the
/// enclosing [`Effect`] or [`Computed`]. A stale [`Computed`] read inside
/// `untrack` still resolves and tracks *its own* dependencies, without adding
/// an edge to the caller.
pub fn untrack<R>(f: impl FnOnce() -> R) -> R {
    node::run_untracked(f)
}

/// Creates a memo (lazy, cached, change-only computed value) from a function.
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

/// Batch multiple signal updates into a single transaction.
///
/// Each unbatched signal update is its own transaction: dependent effects
/// run (once, against settled values) before `set()` returns. Use `batch`
/// to group multiple updates into one transaction, so effects depending on
/// several of the written signals still run only once, at the end, seeing
/// all final values.
///
/// Note that consistency does not require batching — even unbatched, an
/// effect never observes half-propagated derived state. Batching is about
/// coalescing *separate writes* into one wave of work.
///
/// # Nested Batches
///
/// Batches can be nested. Effects are only flushed when the outermost batch
/// completes.
///
/// # A Closure That Panics
///
/// The batch closes without running an effect: no callback runs while the
/// panic is in flight, against writes that are only part of what the closure
/// meant to make. Those writes stay made, and if the panic is caught and the
/// program carries on, the effects they marked run with the next transaction.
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
    let result = {
        let _scope = node::BatchScope::enter();
        f()
    };
    node::maybe_flush();
    result
}
