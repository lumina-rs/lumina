//! [`LinkedSignal`]: a writable derived signal that follows a computation
//! until locally written, and automatically re-derives when its source changes.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use super::computed::Computed;
use super::signal::Signal;

#[derive(Clone, PartialEq)]
struct OverrideState<T> {
    value: Option<T>,
    source_version: u64,
}

impl<T> OverrideState<T> {
    fn none() -> Self {
        Self {
            value: None,
            source_version: 0,
        }
    }
}

struct LinkedSignalInner<T> {
    /// Resolves the upstream source untracked and returns its current version.
    resolve_source_version: Box<dyn Fn() -> u64>,
    /// Local override stamped with the source version active when written.
    override_state: Signal<OverrideState<T>>,
    /// Settled output node participating in the glitch-free reactive graph.
    resolved: Computed<T>,
    /// Most recent settled value, passed as `prev` in `from_source` derivations.
    prev_settled: Rc<RefCell<Option<T>>>,
}

/// A writable derived signal that tracks an upstream derivation until locally
/// overridden, and resets automatically when the upstream source changes.
///
/// `LinkedSignal<T>` solves the common widget and form pattern where state
/// derives a default from upstream data (e.g., selecting the first item in a
/// list, or mirroring a prop in a text field), lets the user edit or override
/// it locally, and cleanly re-derives when the upstream source changes instead
/// of dangling on stale state.
///
/// # Equality-cut preservation
///
/// If an upstream signal changes in a way that leaves the derived source equal
/// per `PartialEq`, the source version does not advance and any local override
/// is preserved. Likewise, if a source change re-derives the same value as the
/// previous override, downstream observers do not re-run.
///
/// # Example
///
/// ```ignore
/// use lumina::{Signal, linked_signal};
///
/// let items = Signal::new(vec!["Alpha", "Beta", "Gamma"]);
/// let selected = linked_signal({
///     let items = items.clone();
///     move || items.get().first().copied()
/// });
///
/// assert_eq!(selected.get(), Some("Alpha"));
///
/// // User picks another item — local override sticks.
/// selected.set(Some("Beta"));
/// assert_eq!(selected.get(), Some("Beta"));
/// assert!(selected.is_overridden());
///
/// // Source list changes — derivation resets automatically.
/// items.set(vec!["Delta", "Epsilon"]);
/// assert_eq!(selected.get(), Some("Delta"));
/// assert!(!selected.is_overridden());
/// ```
pub struct LinkedSignal<T> {
    inner: Rc<LinkedSignalInner<T>>,
}

impl<T: Clone + PartialEq + 'static> LinkedSignal<T> {
    /// Creates a linked signal whose default value is computed by `compute`.
    ///
    /// Local writes via [`set`](Self::set), [`update`](Self::update), or
    /// [`mutate`](Self::mutate) stick until `compute` produces a different
    /// value (per `PartialEq`).
    pub fn new<F>(compute: F) -> Self
    where
        F: Fn() -> T + 'static,
    {
        let source = Computed::new(compute);
        let override_state = Signal::new(OverrideState::none());
        let prev_settled: Rc<RefCell<Option<T>>> = Rc::new(RefCell::new(None));

        let resolved = Computed::new({
            let source = source.clone();
            let override_state = override_state.clone();
            let prev_settled = Rc::clone(&prev_settled);
            move || {
                let src_val = source.get();
                let src_ver = source.version();
                let overridden = override_state.with(|ov| {
                    if ov.source_version == src_ver {
                        ov.value.clone()
                    } else {
                        None
                    }
                });
                let next = match overridden {
                    Some(v) => v,
                    None => {
                        let has_stale = override_state.with_untracked(|ov| ov.value.is_some());
                        if has_stale {
                            override_state.set_quiet(OverrideState::none());
                        }
                        src_val
                    }
                };
                *prev_settled.borrow_mut() = Some(next.clone());
                next
            }
        });

        let resolve_source_version: Box<dyn Fn() -> u64> = Box::new(move || {
            source.with_untracked(|_| ());
            source.version()
        });

        Self {
            inner: Rc::new(LinkedSignalInner {
                resolve_source_version,
                override_state,
                resolved,
                prev_settled,
            }),
        }
    }

    /// Creates a linked signal from a `source` computation and a `compute`
    /// function that also receives the previous settled value.
    ///
    /// Whenever `source` produces a new value (per `PartialEq`), any local
    /// override is cleared and `compute(&source_value, previous_value)` runs
    /// to derive the next value. This is ideal for preserving selection across
    /// list refreshes when the previously selected item is still present.
    pub fn from_source<S, SF, CF>(source_fn: SF, compute: CF) -> Self
    where
        S: Clone + PartialEq + 'static,
        SF: Fn() -> S + 'static,
        CF: Fn(&S, Option<&T>) -> T + 'static,
    {
        let source = Computed::new(source_fn);
        let override_state = Signal::new(OverrideState::none());
        let prev_settled: Rc<RefCell<Option<T>>> = Rc::new(RefCell::new(None));

        let resolved = Computed::new({
            let source = source.clone();
            let override_state = override_state.clone();
            let prev_settled = Rc::clone(&prev_settled);
            move || {
                // Track `source` and check its settled version.
                let src_val = source.get();
                let src_ver = source.version();
                let overridden = override_state.with(|ov| {
                    if ov.source_version == src_ver {
                        ov.value.clone()
                    } else {
                        None
                    }
                });
                let next = match overridden {
                    Some(v) => v,
                    None => {
                        let has_stale = override_state.with_untracked(|ov| ov.value.is_some());
                        if has_stale {
                            override_state.set_quiet(OverrideState::none());
                        }
                        let prev = prev_settled.borrow().clone();
                        compute(&src_val, prev.as_ref())
                    }
                };
                *prev_settled.borrow_mut() = Some(next.clone());
                next
            }
        });

        let resolve_source_version: Box<dyn Fn() -> u64> = Box::new(move || {
            source.with_untracked(|_| ());
            source.version()
        });

        Self {
            inner: Rc::new(LinkedSignalInner {
                resolve_source_version,
                override_state,
                resolved,
                prev_settled,
            }),
        }
    }

    /// Returns the current settled value, tracking this access.
    pub fn get(&self) -> T {
        self.inner.resolved.get()
    }

    /// Returns the current settled value without tracking dependencies.
    pub fn get_untracked(&self) -> T {
        self.inner.resolved.get_untracked()
    }

    /// Borrows the current settled value without cloning, tracking this access.
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.inner.resolved.with(f)
    }

    /// Borrows the current settled value without cloning or tracking.
    pub fn with_untracked<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.inner.resolved.with_untracked(f)
    }

    /// Returns this linked signal's monotonic output version.
    pub fn version(&self) -> u64 {
        self.inner.resolved.version()
    }

    /// Locally overrides the signal to `value` until the upstream source changes.
    ///
    /// Observers are notified only if the effective value changes (per `PartialEq`).
    pub fn set(&self, value: T) {
        let src_ver = (self.inner.resolve_source_version)();
        *self.inner.prev_settled.borrow_mut() = Some(value.clone());
        self.inner.override_state.set(OverrideState {
            value: Some(value),
            source_version: src_ver,
        });
    }

    /// Updates the current value in place via `f` and stores the result as a
    /// local override if it changed (per `PartialEq`).
    pub fn update(&self, f: impl FnOnce(&mut T)) {
        let current = self.get_untracked();
        let mut next = current.clone();
        f(&mut next);
        if next != current {
            self.set(next);
        }
    }

    /// Mutates a clone of the current value via `f`, storing it as a local
    /// override and notifying observers only when `f` returns `true`.
    pub fn mutate(&self, f: impl FnOnce(&mut T) -> bool) -> bool {
        let mut next = self.get_untracked();
        if f(&mut next) {
            self.set(next);
            true
        } else {
            false
        }
    }

    /// Clears any local override so the signal immediately follows its
    /// upstream derivation again.
    pub fn reset(&self) {
        self.inner.override_state.set(OverrideState::none());
    }

    /// Returns `true` if a local override is currently active for the latest
    /// settled source version.
    pub fn is_overridden(&self) -> bool {
        let src_ver = (self.inner.resolve_source_version)();
        self.inner
            .override_state
            .with_untracked(|ov| ov.value.is_some() && ov.source_version == src_ver)
    }
}

impl<T> Clone for LinkedSignal<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T: Clone + fmt::Debug> fmt::Debug for LinkedSignal<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinkedSignal")
            .field("resolved", &self.inner.resolved)
            .finish()
    }
}

/// Creates a [`LinkedSignal`] from a computation function.
///
/// Convenience shorthand for [`LinkedSignal::new`].
pub fn linked_signal<T, F>(compute: F) -> LinkedSignal<T>
where
    T: Clone + PartialEq + 'static,
    F: Fn() -> T + 'static,
{
    LinkedSignal::new(compute)
}
