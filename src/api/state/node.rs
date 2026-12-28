//! The reactive graph's node model and propagation runtime.
//!
//! Propagation is **push-pull mark-and-sweep**, in two phases per
//! transaction (one [`Signal::set`](super::Signal::set) outside a batch, or
//! one outermost [`batch`](super::batch)):
//!
//! - **Push (mark)**: a signal write runs no user code. It marks direct
//!   observers [`NodeState::Dirty`], transitively marks *their* observers
//!   [`NodeState::Check`] (stopping at already-marked nodes), and appends
//!   encountered effects to a flush queue. O(edges) flag flips.
//! - **Pull (sweep)**: when an effect flushes — or anyone reads a
//!   `Computed` — the node resolves itself: a `Check` node resolves each
//!   dependency in read order and recomputes only if some dependency's value
//!   version actually bumped; a recompute bumps the node's own version only
//!   when the new value differs per `PartialEq`. A node whose sources all
//!   resolve clean settles without running user code.
//!
//! The resulting invariants, per transaction:
//!
//! 1. Every effect callback runs at most once.
//! 2. Every value an effect reads is the transaction's settled value
//!    (glitch-freedom).
//! 3. A node recomputes at most once, and only if reachable from a live
//!    effect or an explicit read (laziness).
//! 4. Equality cuts propagate transitively: a recompute that produces an
//!    equal value stops the wave.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// Propagation state of a node in the reactive graph.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum NodeState {
    /// Settled for the current transaction; the cached value is valid.
    Clean,
    /// A transitive dependency may have changed; sources must be checked
    /// before the cached value can be trusted.
    Check,
    /// A direct dependency definitely changed; the node must recompute.
    Dirty,
    /// The node's compute/callback is on the call stack right now. Doubles
    /// as the cycle guard: resolving a `Computing` node returns its cached
    /// value instead of recursing, and marking one is a no-op (a node
    /// writing its own source must not reschedule itself).
    Computing,
}

/// A participant in the reactive graph: a signal (source), a computed
/// (derived), or an effect (sink).
///
/// Object safety matters here — edges are stored type-erased so a single
/// graph can connect nodes of arbitrary value types.
pub(super) trait ReactiveNode {
    /// Brings the node up to date with the current transaction: checks or
    /// recomputes as its state demands. Signals are always settled, so their
    /// resolve is a no-op.
    fn resolve(self: Rc<Self>);

    /// Monotonic value version, bumped only when the value actually changes
    /// per `PartialEq`. Dependents compare this against the version they
    /// recorded at read time to decide whether to recompute.
    fn version(&self) -> u64;

    /// Current propagation state.
    fn state(&self) -> NodeState;

    /// Sets the propagation state (mark-phase entry point).
    fn set_state(&self, state: NodeState);

    /// Visits every live observer (upward weak edge). Dead weaks are
    /// skipped; they are pruned when the owning node next notifies.
    fn for_each_observer(&self, f: &mut dyn FnMut(Rc<dyn ReactiveNode>));

    /// Adds an observer back-edge. No-op on effects (sinks are unreadable).
    fn add_observer(&self, observer: Weak<dyn ReactiveNode>);

    /// Removes an observer back-edge, if present.
    fn remove_observer(&self, observer: &Weak<dyn ReactiveNode>);

    /// Appends this node to the flush queue if it is an effect. Derived and
    /// source nodes are pulled on demand instead of scheduled.
    fn enqueue_if_effect(self: Rc<Self>);
}

/// A downward dependency edge: the source node plus the value version
/// observed when it was read. A later resolve recomputes the owner only if
/// some source's current version differs from the recorded one.
#[derive(Clone)]
pub(super) struct SourceEdge {
    pub(super) node: Rc<dyn ReactiveNode>,
    pub(super) seen_version: u64,
}

thread_local! {
    /// Sources read by the innermost tracked computation, in first-read
    /// order. `None` when no tracked computation is running.
    static ACTIVE_SOURCES: RefCell<Option<Vec<SourceEdge>>> = const { RefCell::new(None) };
    /// Nesting depth of `batch()` calls. While > 0, marks accumulate and the
    /// flush runs when the outermost batch exits.
    static BATCH_DEPTH: Cell<usize> = const { Cell::new(0) };
    /// Effects marked during the current transaction, awaiting flush.
    static FLUSH_QUEUE: RefCell<Vec<Weak<dyn ReactiveNode>>> = const { RefCell::new(Vec::new()) };
    /// True while `flush()` drains the queue. A `set()` from inside a
    /// running effect appends to the live queue instead of re-entering.
    static FLUSHING: Cell<bool> = const { Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    /// Mark-phase visit counter for the perf-sanity assertion: the mark
    /// phase must touch each edge at most once per transaction.
    static MARK_VISITS: Cell<usize> = const { Cell::new(0) };
}

/// Records a read of `node` in the innermost tracking scope, if one is
/// active. The recorded version must be the node's *settled* version, so
/// derived nodes resolve before calling this.
pub(super) fn track_read(node: Rc<dyn ReactiveNode>) {
    let _ = ACTIVE_SOURCES.try_with(|active| {
        if let Some(sources) = active.borrow_mut().as_mut() {
            let already = sources.iter().any(|e| Rc::ptr_eq(&e.node, &node));
            if !already {
                let seen_version = node.version();
                sources.push(SourceEdge { node, seen_version });
            }
        }
    });
}

/// Restores the previous tracking scope on drop, so a panicking callback
/// (tests only — panics are banned in production code) cannot corrupt
/// tracking for unrelated code.
struct TrackingScope {
    prev: Option<Vec<SourceEdge>>,
    installed: bool,
}

impl TrackingScope {
    fn push() -> Self {
        match ACTIVE_SOURCES.try_with(|a| a.borrow_mut().replace(Vec::new())) {
            Ok(prev) => Self {
                prev,
                installed: true,
            },
            Err(_) => Self {
                prev: None,
                installed: false,
            },
        }
    }

    /// Ends the scope normally, returning the sources it recorded.
    fn pop(mut self) -> Vec<SourceEdge> {
        let sources = if self.installed {
            ACTIVE_SOURCES
                .try_with(|a| std::mem::replace(&mut *a.borrow_mut(), self.prev.take()))
                .ok()
                .flatten()
        } else {
            None
        };
        // Drop would restore `prev` a second time (it is now None, which
        // would wipe the scope we just reinstated), so skip it.
        std::mem::forget(self);
        sources.unwrap_or_default()
    }
}

impl Drop for TrackingScope {
    fn drop(&mut self) {
        if self.installed {
            let _ = ACTIVE_SOURCES.try_with(|a| {
                *a.borrow_mut() = self.prev.take();
            });
        }
    }
}

/// Runs `f` with a fresh source-recording scope installed and returns its
/// result together with the sources it read, in first-read order.
pub(super) fn run_tracked<R>(f: impl FnOnce() -> R) -> (R, Vec<SourceEdge>) {
    let scope = TrackingScope::push();
    let result = f();
    (result, scope.pop())
}

/// Suspends dependency tracking for the duration of `f`.
///
/// Any tracked reads performed directly inside `f` do not subscribe the
/// enclosing `Effect` or `Computed`. Nested `Computed` resolutions still run
/// under their own fresh tracking scope so stale memos stay subscribed to
/// their own sources without adding an edge to the caller.
pub(super) fn run_untracked<R>(f: impl FnOnce() -> R) -> R {
    struct UntrackScope {
        prev: Option<Vec<SourceEdge>>,
    }

    impl Drop for UntrackScope {
        fn drop(&mut self) {
            let _ = ACTIVE_SOURCES.try_with(|a| {
                *a.borrow_mut() = self.prev.take();
            });
        }
    }

    match ACTIVE_SOURCES.try_with(|a| a.borrow_mut().take()) {
        Ok(prev) => {
            let _guard = UntrackScope { prev };
            f()
        }
        Err(_) => f(),
    }
}

/// Reconciles a node's observer back-edges after a run: newly-read sources
/// gain an edge to `observer`, sources the run no longer read lose theirs.
/// The removal half is what keeps a stale dependency from waking this node
/// forever — dependency lists follow the code's *current* reads, not the
/// union of everything it ever read.
pub(super) fn retrack(observer: &Weak<dyn ReactiveNode>, old: &[SourceEdge], new: &[SourceEdge]) {
    for edge in new {
        if !old.iter().any(|o| Rc::ptr_eq(&o.node, &edge.node)) {
            edge.node.add_observer(observer.clone());
        }
    }
    for edge in old {
        if !new.iter().any(|n| Rc::ptr_eq(&n.node, &edge.node)) {
            edge.node.remove_observer(observer);
        }
    }
}

/// Resolves each recorded source in read order and reports whether any
/// value version advanced past the recorded one, short-circuiting at the
/// first change.
///
/// Read order matters: for `if flag.get() { a.get() } else { b.get() }` the
/// flag was read first, so it resolves first — exactly the order the
/// short-circuit logic needs to stay coherent.
///
/// The list is cloned before iterating because resolving a source re-enters
/// user code, which may read this node again; a live borrow across that
/// recursion would panic the `RefCell`.
pub(super) fn any_source_changed(sources: &RefCell<Vec<SourceEdge>>) -> bool {
    let snapshot: Vec<SourceEdge> = sources.borrow().clone();
    snapshot.into_iter().any(|edge| {
        Rc::clone(&edge.node).resolve();
        edge.node.version() != edge.seen_version
    })
}

/// Resolves any derived source left non-`Clean` when a running node wrote to
/// an upstream signal of its own source (for example, a widget effect reading
/// a `Computed` and then seeding bounds on the underlying `Signal`).
///
/// The mark phase stops at already-`Dirty`/`Check` nodes under the invariant
/// that every live observer of a non-`Clean` node is already marked. A write
/// during `Computing` (or before `retrack` attaches the observer edge) breaks
/// that invariant if the source stays `Dirty`/`Check` once this node returns
/// to `Clean`, stranding all future writes to the source. Resolving here
/// restores `Clean` along the upstream chain without re-queueing this node.
pub(super) fn resolve_stale_sources(sources: &RefCell<Vec<SourceEdge>>) {
    let has_stale = sources
        .borrow()
        .iter()
        .any(|edge| edge.node.state() != NodeState::Clean);
    if !has_stale {
        return;
    }
    let stale: Vec<Rc<dyn ReactiveNode>> = sources
        .borrow()
        .iter()
        .filter(|edge| edge.node.state() != NodeState::Clean)
        .map(|edge| Rc::clone(&edge.node))
        .collect();
    for node in stale {
        node.resolve();
    }
}

/// Mark-phase entry for a node whose direct dependency changed value.
///
/// State transitions happen *before* recursing into observers, so a cyclic
/// observer graph terminates (marks are monotone) and never re-borrows an
/// observer list it is already iterating.
pub(super) fn mark_dirty(node: Rc<dyn ReactiveNode>) {
    #[cfg(test)]
    let _ = MARK_VISITS.try_with(|c| c.set(c.get() + 1));

    match node.state() {
        NodeState::Clean => {
            node.set_state(NodeState::Dirty);
            node.for_each_observer(&mut mark_check);
            node.enqueue_if_effect();
        }
        // Upgrading Check to Dirty; its observers were already marked when
        // the node became Check, and it is already queued if it's an effect.
        NodeState::Check => node.set_state(NodeState::Dirty),
        NodeState::Dirty => {}
        // The node is running right now and wrote one of its own sources.
        // Not rescheduling it preserves the previous core's `running`-guard
        // contract and is what makes self-normalizing effects (an effect
        // clamping a signal it reads) terminate.
        NodeState::Computing => {}
    }
}

/// Mark-phase step for a node whose *transitive* dependency may have
/// changed. Stops at nodes that already carry a mark.
pub(super) fn mark_check(node: Rc<dyn ReactiveNode>) {
    #[cfg(test)]
    let _ = MARK_VISITS.try_with(|c| c.set(c.get() + 1));

    if node.state() == NodeState::Clean {
        node.set_state(NodeState::Check);
        node.for_each_observer(&mut mark_check);
        node.enqueue_if_effect();
    }
}

/// Appends an effect to the flush queue. Called only from
/// [`ReactiveNode::enqueue_if_effect`] implementations.
pub(super) fn enqueue_effect(effect: Weak<dyn ReactiveNode>) {
    let _ = FLUSH_QUEUE.try_with(|q| q.borrow_mut().push(effect));
}

/// Backstop for divergent effect cascades: the most waves one `flush()`
/// call will process before giving up. A convergent cascade of depth `n`
/// settles in `n` waves; real dependency chains are a handful deep, so a
/// flush that reaches 100 waves is effects endlessly re-writing each
/// other's dependencies. (Preact and Vue cap the equivalent loop at 100.)
const MAX_FLUSH_WAVES: usize = 100;

/// Runs queued effects until the queue drains.
///
/// Effects that write signals mid-flush mark and append to the live queue —
/// the next wave picks them up, so a convergent cascade settles within the
/// same flush and still completes before the outermost `set()` returns.
/// Re-entrant calls (a `set()` inside a running effect callback) return
/// immediately; the in-progress flush drains their marks.
///
/// A cascade that never converges — effects writing each other's
/// dependencies with ever-changing values — is cut off after
/// [`MAX_FLUSH_WAVES`] waves. Debug builds assert; release builds stop
/// flushing and return. The unprocessed effects stay marked *and queued*
/// (they must: the mark phase never re-enqueues an already-marked effect),
/// so the next transaction's flush picks them up rather than stranding
/// them. The counter is local to one `flush()` call — separate
/// transactions each get a fresh budget.
pub(super) fn flush() {
    if FLUSHING.try_with(Cell::get).unwrap_or(true) {
        return;
    }
    if FLUSHING.try_with(|f| f.set(true)).is_err() {
        return;
    }

    // Clears the flag even if an effect callback panics (tests only), so
    // one bad callback cannot permanently disable flushing on this thread.
    struct FlushGuard;
    impl Drop for FlushGuard {
        fn drop(&mut self) {
            let _ = FLUSHING.try_with(|f| f.set(false));
        }
    }
    let _guard = FlushGuard;

    let mut waves = 0;
    loop {
        if FLUSH_QUEUE
            .try_with(|q| q.borrow().is_empty())
            .unwrap_or(true)
        {
            break;
        }
        waves += 1;
        debug_assert!(
            waves <= MAX_FLUSH_WAVES,
            "reactive flush aborted after {MAX_FLUSH_WAVES} waves: a cascade of effect \
             writes failed to converge (effects are rewriting each other's dependencies \
             with ever-changing values)"
        );
        if waves > MAX_FLUSH_WAVES {
            break;
        }
        let Ok(wave) = FLUSH_QUEUE.try_with(|q| std::mem::take(&mut *q.borrow_mut())) else {
            break;
        };
        for weak in wave {
            // Effects dropped after being queued simply skip.
            if let Some(node) = weak.upgrade() {
                node.resolve();
            }
        }
    }
}

/// Flushes unless a batch is open (the outermost batch exit flushes) —
/// every unbatched write is its own transaction.
pub(super) fn maybe_flush() {
    let batching = BATCH_DEPTH.try_with(Cell::get).unwrap_or(0) > 0;
    if !batching {
        flush();
    }
}

/// An open `batch()`: the nesting depth stays raised for as long as this
/// lives. Dropping it lowers the depth and does nothing else, so a batch
/// whose closure panics closes on the unwind without running an effect, and
/// does not leave every later write on this thread deferred.
pub(super) struct BatchScope(bool);

impl BatchScope {
    pub(super) fn enter() -> Self {
        let installed = BATCH_DEPTH.try_with(|d| d.set(d.get() + 1)).is_ok();
        Self(installed)
    }
}

impl Drop for BatchScope {
    fn drop(&mut self) {
        if self.0 {
            let _ = BATCH_DEPTH.try_with(|d| d.set(d.get().saturating_sub(1)));
        }
    }
}

/// Test hook: takes and resets the mark-phase visit counter.
#[cfg(test)]
pub(super) fn take_mark_visits() -> usize {
    MARK_VISITS.with(|c| c.replace(0))
}
