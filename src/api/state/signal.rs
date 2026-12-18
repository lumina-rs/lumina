//! [`Signal`]: the source node of the reactive graph.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};

use super::node::{NodeState, ReactiveNode, mark_dirty, maybe_flush, track_read};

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
/// Signals are the fundamental primitive for reactive state. When a
/// signal's value changes, every effect that read it re-runs — exactly
/// once per transaction, after all values have settled.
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
    pub(super) inner: Rc<SignalInner<T>>,
}

pub(super) struct SignalInner<T> {
    id: SignalId,
    value: RefCell<T>,
    /// Bumped on every value change; dependents compare against the version
    /// they recorded at read time to decide whether they must recompute.
    version: Cell<u64>,
    observers: RefCell<Vec<Weak<dyn ReactiveNode>>>,
}

impl<T: Clone + 'static> Signal<T> {
    /// Creates a new signal with the given initial value.
    pub fn new(value: T) -> Self {
        Self {
            inner: Rc::new(SignalInner {
                id: SignalId::next(),
                value: RefCell::new(value),
                version: Cell::new(0),
                observers: RefCell::new(Vec::new()),
            }),
        }
    }

    /// Returns the current value, tracking this access for reactive updates.
    ///
    /// If called within an [`Effect`](super::Effect) or a
    /// [`Computed`](super::Computed)'s compute function, the reader is
    /// registered as a dependency and re-evaluated when the signal changes.
    pub fn get(&self) -> T {
        track_read(Rc::clone(&self.inner) as Rc<dyn ReactiveNode>);
        self.inner.value.borrow().clone()
    }

    /// Returns the current value without tracking dependencies.
    ///
    /// Use this when you need to read a signal's value without creating
    /// a reactive dependency (e.g., in event handlers).
    pub fn get_untracked(&self) -> T {
        self.inner.value.borrow().clone()
    }

    /// Borrows the current value without cloning, tracking this access for
    /// reactive updates.
    ///
    /// Prefer this over [`get`](Self::get) when reading large values (such as
    /// document or project trees) inside reactive builds or computed signals.
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        track_read(Rc::clone(&self.inner) as Rc<dyn ReactiveNode>);
        let value = self.inner.value.borrow();
        f(&value)
    }

    /// Borrows the current value without cloning or tracking dependencies.
    ///
    /// Prefer this over [`get_untracked`](Self::get_untracked) when reading
    /// large values (such as document or project trees) in per-frame hooks or
    /// event handlers to avoid deep clones.
    pub fn with_untracked<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        let value = self.inner.value.borrow();
        f(&value)
    }

    /// Returns the signal's monotonic write version.
    ///
    /// Incremented on every notifying write (`set`, `set_unchecked`, `update`)
    /// and unchanged across reads or quiet writes. Useful for O(1) cache
    /// validation alongside [`with_untracked`](Self::with_untracked).
    pub fn version(&self) -> u64 {
        self.inner.version.get()
    }

    /// Sets a new value, notifying all observers if the value changed.
    ///
    /// When not inside a [`batch`](super::batch), every dependent effect has
    /// run (at most once, seeing fully settled values) by the time this
    /// returns. Also marks the frame as needing a redraw via the activity
    /// tracking system, so idle frame suppression wakes automatically.
    ///
    /// For types that do not implement `PartialEq`, use
    /// [`set_unchecked`](Self::set_unchecked) (or [`mutate`](Self::mutate) /
    /// [`update_unchecked`](Self::update_unchecked) for in-place edits).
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
            self.inner.notify();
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
        self.inner.notify();
    }

    /// Writes a new value without notifying observers.
    ///
    /// Use this when you need to update internal state (e.g., scroll bounds)
    /// that should be visible to future `get()` callers but must not trigger
    /// reactive rebuilds.
    ///
    /// A quiet write does not bump the signal's change version: dependents
    /// will not consider the signal changed until the next loud write, and a
    /// later [`set`](Self::set) compares against the quietly-written value
    /// (so `set_quiet(x)` followed by `set(x)` notifies nobody).
    pub fn set_quiet(&self, value: T) {
        *self.inner.value.borrow_mut() = value;
    }

    /// Updates the value using a function, notifying observers if changed.
    ///
    /// Also marks the frame as needing a redraw if the value changed.
    ///
    /// Note: this clones the previous value to check `PartialEq`. For large
    /// values (such as document trees or collections), prefer [`mutate`](Self::mutate)
    /// or [`update_unchecked`](Self::update_unchecked) to mutate in place
    /// without cloning.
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
            self.inner.notify();
        }
    }

    /// Mutates the value in place without cloning, unconditionally notifying
    /// observers afterward.
    ///
    /// Use this for large values or types that do not implement `PartialEq`
    /// when you know the mutation changes the value. The internal borrow is
    /// released before notifying observers so downstream effects can safely
    /// read this signal.
    pub fn update_unchecked<F>(&self, f: F)
    where
        F: FnOnce(&mut T),
    {
        {
            let mut value = self.inner.value.borrow_mut();
            f(&mut value);
        }
        crate::engine::activity::mark_signals_dirty();
        self.inner.notify();
    }

    /// Mutates the value in place without cloning, notifying observers only
    /// when `f` returns `true`.
    ///
    /// Returns the `bool` produced by `f`. Prefer this over [`update`](Self::update)
    /// when mutating large values where cloning `T` for equality comparison is
    /// undesirable.
    pub fn mutate<F>(&self, f: F) -> bool
    where
        F: FnOnce(&mut T) -> bool,
    {
        let changed = {
            let mut value = self.inner.value.borrow_mut();
            f(&mut value)
        };
        if changed {
            crate::engine::activity::mark_signals_dirty();
            self.inner.notify();
        }
        changed
    }

    /// Returns the signal's unique identifier.
    pub fn id(&self) -> SignalId {
        self.inner.id
    }

    /// Number of live observer edges — test-only introspection for
    /// asserting that re-tracking and drops actually remove edges.
    #[cfg(test)]
    pub(super) fn observer_count(&self) -> usize {
        self.inner
            .observers
            .borrow()
            .iter()
            .filter(|w| w.strong_count() > 0)
            .count()
    }
}

impl<T> SignalInner<T> {
    /// Push phase: bump the version, mark every live observer, then flush
    /// (unless batching). Runs no user code during marking; effects run
    /// from the flush queue against fully settled values.
    fn notify(&self) {
        self.version.set(self.version.get() + 1);

        // Prune dead observers and snapshot the live ones: marking walks
        // into observer graphs that may (via re-tracking elsewhere) mutate
        // this list, so it must not be borrowed during the walk.
        let observers: Vec<Weak<dyn ReactiveNode>> = {
            let mut observers = self.observers.borrow_mut();
            observers.retain(|weak| weak.strong_count() > 0);
            observers.clone()
        };

        for weak in observers {
            if let Some(node) = weak.upgrade() {
                mark_dirty(node);
            }
        }

        maybe_flush();
    }
}

impl<T> ReactiveNode for SignalInner<T> {
    /// Signals are sources: they are always settled, so there is nothing
    /// to resolve.
    fn resolve(self: Rc<Self>) {}

    fn version(&self) -> u64 {
        self.version.get()
    }

    /// Sources are permanently settled; they carry no propagation mark.
    fn state(&self) -> NodeState {
        NodeState::Clean
    }

    /// Sources are never marked — the mark phase starts at their observers.
    fn set_state(&self, _state: NodeState) {}

    fn for_each_observer(&self, f: &mut dyn FnMut(Rc<dyn ReactiveNode>)) {
        // Snapshot for the same reason as `notify`: the walk must not hold
        // this borrow while visiting other nodes.
        let observers: Vec<Weak<dyn ReactiveNode>> = self.observers.borrow().clone();
        for weak in observers {
            if let Some(node) = weak.upgrade() {
                f(node);
            }
        }
    }

    fn add_observer(&self, observer: Weak<dyn ReactiveNode>) {
        self.observers.borrow_mut().push(observer);
    }

    fn remove_observer(&self, observer: &Weak<dyn ReactiveNode>) {
        self.observers
            .borrow_mut()
            .retain(|w| !Weak::ptr_eq(w, observer));
    }

    /// Signals are sources, never scheduled.
    fn enqueue_if_effect(self: Rc<Self>) {}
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
