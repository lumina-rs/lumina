//! [`Computed`]: the derived node of the reactive graph — a lazy,
//! change-only memo.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};

use super::node::{
    NodeState, ReactiveNode, SourceEdge, any_source_changed, resolve_stale_sources, retrack,
    run_tracked, track_read,
};

/// A lazy, change-only derived signal (a memo).
///
/// A `Computed` caches the result of its compute function. It recomputes
/// **only when pulled** — by a [`get`](Self::get), or by the flush of an
/// effect that reads it — and only if a dependency's value actually changed
/// since the last run. Dependencies are re-tracked dynamically on every run,
/// like [`Effect`](super::Effect); sources a run no longer reads are
/// unsubscribed. Downstream readers are re-evaluated only when a recompute
/// produces a value that differs per `PartialEq` — source changes that leave
/// the derived value identical are absorbed silently, and the cut propagates
/// transitively through chains of `Computed`.
///
/// This is the primitive for coarse-grained derivation: a size class over a
/// viewport width, a validity flag over a form, a page count over a list —
/// anywhere many upstream changes collapse into few downstream ones.
///
/// # Laziness
///
/// Construction does not run the compute function; the first read does. A
/// `Computed` nobody reads costs one flag write per upstream change and
/// never recomputes.
///
/// # Glitch-freedom
///
/// Reads always return a settled value. If an effect reads both a signal
/// and a `Computed` derived from it (a diamond), the effect runs once per
/// transaction and both reads reflect the same settled state — never a
/// half-propagated mixture, regardless of subscription order or diamond
/// depth. [`batch`](super::batch) is still useful for grouping *multiple
/// writes* into one transaction; it is no longer needed for consistency.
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
/// width.set(500.0);  // still Compact — observers not re-run
/// width.set(800.0);  // crosses the breakpoint — observers re-run
/// assert_eq!(class.get(), SizeClass::Regular);
/// ```
pub struct Computed<T> {
    inner: Rc<ComputedInner<T>>,
}

pub(super) struct ComputedInner<T> {
    compute: Box<dyn Fn() -> T>,
    /// `None` until the first resolve — construction is lazy.
    value: RefCell<Option<T>>,
    /// Bumped only when a recompute produces a different value.
    version: Cell<u64>,
    state: Cell<NodeState>,
    /// What the last run read, in read order (strong downward edges).
    sources: RefCell<Vec<SourceEdge>>,
    /// Who reads this node (weak upward edges).
    observers: RefCell<Vec<Weak<dyn ReactiveNode>>>,
}

impl<T: Clone + PartialEq + 'static> Computed<T> {
    /// Creates a new computed value from the given function.
    ///
    /// The function does not run here — the first [`get`](Self::get) (or the
    /// first flush of an effect that reads this value) computes it, tracking
    /// its signal reads.
    pub fn new<F>(compute: F) -> Self
    where
        F: Fn() -> T + 'static,
    {
        Self {
            inner: Rc::new(ComputedInner {
                compute: Box::new(compute),
                value: RefCell::new(None),
                version: Cell::new(0),
                state: Cell::new(NodeState::Dirty),
                sources: RefCell::new(Vec::new()),
                observers: RefCell::new(Vec::new()),
            }),
        }
    }

    /// Returns the settled derived value, tracking this access.
    ///
    /// Resolves the node first: if a dependency changed since the last run,
    /// the compute function runs (once) before the value is returned. If
    /// called within an [`Effect`](super::Effect), the effect subscribes to
    /// the derived value and re-runs only when it changes — not on every
    /// source change.
    pub fn get(&self) -> T {
        Rc::clone(&self.inner).resolve();
        track_read(Rc::clone(&self.inner) as Rc<dyn ReactiveNode>);
        self.read_settled()
    }

    /// Returns the settled derived value without tracking dependencies.
    ///
    /// Use this to read the value in event handlers or other non-reactive
    /// contexts without subscribing to changes. The value is still resolved
    /// first — untracked never means stale.
    pub fn get_untracked(&self) -> T {
        Rc::clone(&self.inner).resolve();
        self.read_settled()
    }

    /// Clones the cached value after a resolve.
    fn read_settled(&self) -> T {
        if let Some(value) = self.inner.value.borrow().as_ref() {
            return value.clone();
        }
        // Only reachable when a compute cycle re-enters this node before its
        // first value exists (resolve hit the Computing guard with an empty
        // cache). Running the compute directly mirrors the old eager core,
        // which recursed unboundedly on the same programmer error, rather
        // than inventing a panic.
        (self.inner.compute)()
    }

    /// Number of live observer edges — test-only introspection.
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

impl<T: Clone + PartialEq + 'static> ComputedInner<T> {
    /// Runs the compute function under tracking, re-tracks edges, and bumps
    /// the version only if the value actually changed.
    fn recompute(self: &Rc<Self>) {
        // `Computing` is both the re-entrancy guard (a cyclic read returns
        // the cached value instead of recursing) and the self-write guard
        // (marks targeting this node while it runs are dropped).
        self.state.set(NodeState::Computing);

        let (new_value, new_sources) = run_tracked(|| (self.compute)());

        let old_sources = std::mem::replace(&mut *self.sources.borrow_mut(), new_sources);
        let self_dyn: Rc<dyn ReactiveNode> = Rc::clone(self) as Rc<dyn ReactiveNode>;
        // Holding the sources borrow here is safe: retrack touches only the
        // *other* endpoint of each edge, never this node's source list.
        retrack(
            &Rc::downgrade(&self_dyn),
            &old_sources,
            &self.sources.borrow(),
        );
        resolve_stale_sources(&self.sources);

        let changed = {
            let current = self.value.borrow();
            current.as_ref() != Some(&new_value)
        };
        if changed {
            *self.value.borrow_mut() = Some(new_value);
            self.version.set(self.version.get() + 1);
        }

        self.state.set(NodeState::Clean);
    }
}

impl<T: Clone + PartialEq + 'static> ReactiveNode for ComputedInner<T> {
    fn resolve(self: Rc<Self>) {
        match self.state.get() {
            NodeState::Clean => return,
            NodeState::Computing => {
                // A compute cycle: this node is already resolving further up
                // the call stack. Fall back to the cached value rather than
                // recursing forever; debug builds flag the defect, release
                // builds degrade gracefully (panics are banned crate-wide).
                debug_assert_ne!(
                    self.state.get(),
                    NodeState::Computing,
                    "reactive cycle detected: a Computed's compute function \
                     (transitively) reads the Computed itself"
                );
                return;
            }
            NodeState::Check => {
                if !any_source_changed(&self.sources) {
                    // Every dependency settled to an unchanged value; the
                    // cache is valid and the wave stops here.
                    self.state.set(NodeState::Clean);
                    return;
                }
            }
            NodeState::Dirty => {}
        }
        self.recompute();
    }

    fn version(&self) -> u64 {
        self.version.get()
    }

    fn state(&self) -> NodeState {
        self.state.get()
    }

    fn set_state(&self, state: NodeState) {
        self.state.set(state);
    }

    fn for_each_observer(&self, f: &mut dyn FnMut(Rc<dyn ReactiveNode>)) {
        // Snapshot: the walk must not hold this borrow while visiting other
        // nodes (a cyclic graph could otherwise re-enter this list).
        let observers: Vec<Weak<dyn ReactiveNode>> = self.observers.borrow().clone();
        for weak in observers {
            if let Some(node) = weak.upgrade() {
                f(node);
            }
        }
    }

    fn add_observer(&self, observer: Weak<dyn ReactiveNode>) {
        let mut observers = self.observers.borrow_mut();
        observers.retain(|w| w.strong_count() > 0);
        observers.push(observer);
    }

    fn remove_observer(&self, observer: &Weak<dyn ReactiveNode>) {
        self.observers
            .borrow_mut()
            .retain(|w| !Weak::ptr_eq(w, observer));
    }

    /// Derived nodes are pulled, never scheduled.
    fn enqueue_if_effect(self: Rc<Self>) {}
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
        // Reads the cache without resolving: Debug must never run user code,
        // so a never-read Computed honestly shows as not yet computed.
        let value = self.inner.value.borrow();
        let shown: &dyn fmt::Debug = match value.as_ref() {
            Some(v) => v,
            None => &"<not yet computed>",
        };
        f.debug_struct("Computed").field("value", shown).finish()
    }
}
