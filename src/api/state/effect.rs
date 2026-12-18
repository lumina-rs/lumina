//! [`Effect`]: the sink node of the reactive graph.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};

use super::node::{
    NodeState, ReactiveNode, SourceEdge, any_source_changed, enqueue_effect, resolve_stale_sources,
    retrack, run_tracked,
};
use super::owner::{Disposable, OwnerNode, attach_disposable, run_with_owner};

/// A side effect that automatically re-runs when its dependencies change.
///
/// Effects track which signals are accessed during their execution and
/// automatically re-run when any of those signals change — at most once per
/// transaction, after all values have settled, and only if something they
/// read actually changed value.
///
/// # Lifecycle
///
/// Effects run immediately when created and again whenever a dependency
/// changes:
///
/// - Created **outside** any reactive owner, the returned `Effect` handle owns
///   the effect: dropping it disposes any child effects and cleanups and
///   unsubscribes it everywhere.
/// - Created **inside** an active owner ([`create_root`](super::create_root),
///   an enclosing `Effect`, or a [`Computed`](super::Computed)), the enclosing
///   owner keeps the effect alive even if the returned handle is ignored, and
///   disposes it automatically before re-running or when the owner is disposed.
///   Call [`dispose`](Self::dispose) to stop an owned effect early.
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
    /// Keeps the node alive; the graph holds only weak references to it, so
    /// dropping a standalone handle (or disposing its owner) unsubscribes the
    /// effect everywhere.
    inner: Rc<EffectInner>,
    /// True when attached to an enclosing `OwnerNode` at construction time.
    /// Owned effects are disposed by their parent owner (or via `dispose()`),
    /// not when the returned temporary handle is dropped.
    owned_by_parent: bool,
}

pub(super) struct EffectInner {
    callback: Box<dyn Fn()>,
    state: Cell<NodeState>,
    /// What the last run read, in read order (strong downward edges).
    sources: RefCell<Vec<SourceEdge>>,
    /// Ownership scope for child effects and `on_cleanup` callbacks registered
    /// during this effect's runs.
    owner: Rc<OwnerNode>,
    /// Set once disposed; prevents queued or future resolves from running.
    disposed: Cell<bool>,
}

impl Effect {
    /// Creates a new effect that runs the given callback.
    ///
    /// The callback is run immediately (even inside a [`batch`](super::batch))
    /// and again whenever any signal accessed within it changes.
    pub fn new<F>(callback: F) -> Self
    where
        F: Fn() + 'static,
    {
        let inner = Rc::new(EffectInner {
            callback: Box::new(callback),
            state: Cell::new(NodeState::Dirty),
            sources: RefCell::new(Vec::new()),
            owner: OwnerNode::new(),
            disposed: Cell::new(false),
        });

        let owned_by_parent = attach_disposable(Box::new(Rc::clone(&inner)));

        // First run happens now, tracking dependencies under this effect's owner.
        Rc::clone(&inner).resolve();

        Self {
            inner,
            owned_by_parent,
        }
    }

    /// Immediately stops this effect, disposes any child effects depth-first,
    /// runs its registered [`on_cleanup`](super::on_cleanup) callbacks, and
    /// unsubscribes from all sources. Idempotent.
    pub fn dispose(&self) {
        self.inner.dispose();
    }

    /// Returns `true` if this effect has been disposed.
    pub fn is_disposed(&self) -> bool {
        self.inner.disposed.get()
    }
}

impl Drop for Effect {
    fn drop(&mut self) {
        if !self.owned_by_parent {
            self.inner.dispose();
        }
    }
}

impl EffectInner {
    /// Disposes this effect and its child ownership tree, detaching all source
    /// subscriptions. Safe to call multiple times or from inside a cleanup.
    pub(super) fn dispose(self: &Rc<Self>) {
        if self.disposed.replace(true) {
            return;
        }
        self.owner.dispose();
        let old_sources = std::mem::take(&mut *self.sources.borrow_mut());
        let self_dyn: Rc<dyn ReactiveNode> = Rc::clone(self) as Rc<dyn ReactiveNode>;
        retrack(&Rc::downgrade(&self_dyn), &old_sources, &[]);
        self.state.set(NodeState::Clean);
    }

    /// Runs the callback under tracking and re-tracks dependency edges.
    fn run(self: &Rc<Self>) {
        if self.disposed.get() {
            return;
        }
        // `Computing` doubles as the self-write guard: a callback (or cleanup)
        // writing a signal it also reads must not reschedule itself. The guard
        // resets `state` to `Clean` on panic unwind (e.g. inside an
        // `error_boundary`) so the effect is never left permanently wedged.
        struct ComputingGuard<'a>(&'a Cell<NodeState>);
        impl Drop for ComputingGuard<'_> {
            fn drop(&mut self) {
                self.0.set(NodeState::Clean);
            }
        }
        self.state.set(NodeState::Computing);
        let _computing_guard = ComputingGuard(&self.state);

        // Dispose child effects and run cleanups from the previous run before
        // executing the callback again.
        self.owner.clear_for_rerun();
        if self.disposed.get() {
            return;
        }

        let ((), new_sources) = run_with_owner(Some(Rc::clone(&self.owner)), || {
            run_tracked(|| (self.callback)())
        });

        // If the callback disposed this effect (or an ancestor disposed it),
        // do not attach fresh subscriptions.
        if self.disposed.get() {
            return;
        }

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
    }
}

impl Disposable for Rc<EffectInner> {
    fn dispose_owned(&self) {
        self.dispose();
    }
}

impl ReactiveNode for EffectInner {
    fn resolve(self: Rc<Self>) {
        if self.disposed.get() {
            return;
        }
        match self.state.get() {
            NodeState::Clean => return,
            // Re-entrant resolve of a running effect is only reachable
            // through a dependency cycle; the mark phase never re-queues a
            // `Computing` node. Skipping matches the old `running` guard.
            NodeState::Computing => return,
            NodeState::Check => {
                if !any_source_changed(&self.sources) {
                    // Every dependency settled to an unchanged value: skip
                    // the callback entirely. This is what keeps "observers
                    // re-run only on value change" true at zero recomputes.
                    self.state.set(NodeState::Clean);
                    return;
                }
            }
            NodeState::Dirty => {}
        }
        self.run();
    }

    /// Effects are sinks: nothing depends on them, so their version is
    /// never consulted.
    fn version(&self) -> u64 {
        0
    }

    fn state(&self) -> NodeState {
        self.state.get()
    }

    fn set_state(&self, state: NodeState) {
        self.state.set(state);
    }

    /// Effects have no observers.
    fn for_each_observer(&self, _f: &mut dyn FnMut(Rc<dyn ReactiveNode>)) {}

    /// Effects are unreadable, so nothing can subscribe to them; no read
    /// path ever records an effect as a source.
    fn add_observer(&self, _observer: Weak<dyn ReactiveNode>) {}

    fn remove_observer(&self, _observer: &Weak<dyn ReactiveNode>) {}

    fn enqueue_if_effect(self: Rc<Self>) {
        let node: Rc<dyn ReactiveNode> = self;
        enqueue_effect(Rc::downgrade(&node));
    }
}

impl fmt::Debug for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Effect").finish_non_exhaustive()
    }
}
