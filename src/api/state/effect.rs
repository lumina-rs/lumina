//! [`Effect`]: the sink node of the reactive graph.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};

use super::node::{
    NodeState, ReactiveNode, SourceEdge, any_source_changed, enqueue_effect, resolve_stale_sources,
    retrack, run_tracked,
};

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
    /// Keeps the node alive; the graph holds only weak references to it, so
    /// dropping the last handle unsubscribes the effect everywhere.
    #[allow(dead_code)]
    inner: Rc<EffectInner>,
}

pub(super) struct EffectInner {
    callback: Box<dyn Fn()>,
    state: Cell<NodeState>,
    /// What the last run read, in read order (strong downward edges).
    sources: RefCell<Vec<SourceEdge>>,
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
        });

        // First run happens now, tracking dependencies.
        Rc::clone(&inner).resolve();

        Self { inner }
    }
}

impl EffectInner {
    /// Runs the callback under tracking and re-tracks dependency edges.
    fn run(self: &Rc<Self>) {
        // `Computing` doubles as the self-write guard: a callback writing a
        // signal it also reads must not reschedule itself (the previous
        // core's `running` flag had the same contract).
        self.state.set(NodeState::Computing);

        let ((), new_sources) = run_tracked(|| (self.callback)());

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

        self.state.set(NodeState::Clean);
    }
}

impl ReactiveNode for EffectInner {
    fn resolve(self: Rc<Self>) {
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
