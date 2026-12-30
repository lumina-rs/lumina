//! Hierarchical ownership scopes ([`Owner`], [`create_root`], [`on_cleanup`]).
//!
//! Ownership scopes manage the lifetime of dynamically created [`Effect`](super::Effect)s
//! and teardown callbacks without moving [`Signal`](super::Signal) storage into
//! a disposable arena:
//!
//! - An `Effect` created while an `Owner` is active attaches to that owner and
//!   stays alive even if the caller ignores the returned `Effect` handle.
//! - Before an `Effect` or `Computed` re-runs — and when an `Owner` or
//!   `Effect` is dropped or disposed — its child owners dispose **depth-first**,
//!   child effects detach from all sources, and registered [`on_cleanup`]
//!   callbacks execute in **reverse registration order**.
//! - [`Signal`](super::Signal) handles remain `Rc`-owned, so an event closure
//!   that outlives an owner can never panic on a stale handle.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use super::node::run_untracked;

/// An owned reactive resource (such as a child `Effect`) that must be detached
/// when its enclosing `OwnerNode` clears or disposes.
pub(super) trait Disposable {
    fn dispose_owned(&self);
}

pub(super) struct OwnerNode {
    disposed: Cell<bool>,
    disposables: RefCell<Vec<Box<dyn Disposable>>>,
    cleanups: RefCell<Vec<Box<dyn FnOnce()>>>,
}

thread_local! {
    /// Currently active ownership scope, if any.
    static CURRENT_OWNER: RefCell<Option<Rc<OwnerNode>>> = const { RefCell::new(None) };
}

impl OwnerNode {
    pub(super) fn new() -> Rc<Self> {
        Rc::new(Self {
            disposed: Cell::new(false),
            disposables: RefCell::new(Vec::new()),
            cleanups: RefCell::new(Vec::new()),
        })
    }

    pub(super) fn is_disposed(&self) -> bool {
        self.disposed.get()
    }

    /// Disposes all owned child effects/resources depth-first and runs
    /// registered cleanups in reverse order, leaving this `OwnerNode` ready
    /// for a fresh computation run.
    ///
    /// All internal `RefCell` borrows are dropped before invoking any child
    /// disposal or user cleanup callback so cleanups can safely touch signals
    /// or trigger disposal without borrow conflicts.
    pub(super) fn clear_for_rerun(&self) {
        let disposables = std::mem::take(&mut *self.disposables.borrow_mut());
        let cleanups = std::mem::take(&mut *self.cleanups.borrow_mut());

        // Depth-first child disposal first (each child effect disposes its own
        // subtree before returning).
        for disp in disposables {
            disp.dispose_owned();
        }
        // Run cleanups in reverse registration order, untracked and outside
        // any active owner so teardown cannot subscribe or attach to a dying scope.
        if !cleanups.is_empty() {
            run_with_owner(None, || {
                run_untracked(|| {
                    for cleanup in cleanups.into_iter().rev() {
                        cleanup();
                    }
                });
            });
        }
    }

    /// Permanently disposes this owner and its entire subtree. Idempotent.
    pub(super) fn dispose(&self) {
        if self.disposed.replace(true) {
            return;
        }
        self.clear_for_rerun();
    }
}

/// Unwind-safe guard that installs an active `OwnerNode` for the duration of a
/// scope and restores the previous owner on drop.
struct OwnerScope {
    prev: Option<Rc<OwnerNode>>,
}

impl Drop for OwnerScope {
    fn drop(&mut self) {
        let _ = CURRENT_OWNER.try_with(|slot| {
            *slot.borrow_mut() = self.prev.take();
        });
    }
}

/// Runs `f` with `owner` installed as the current ownership scope, restoring
/// the previous scope on return or unwind.
///
/// Falls back to running `f` directly without an active owner if thread-local
/// storage is already tearing down (for example when an `Owner` or `Effect`
/// held inside another `thread_local!` drops at thread exit).
pub(super) fn run_with_owner<R>(owner: Option<Rc<OwnerNode>>, f: impl FnOnce() -> R) -> R {
    let installed =
        CURRENT_OWNER.try_with(|slot| std::mem::replace(&mut *slot.borrow_mut(), owner));
    match installed {
        Ok(prev) => {
            let _guard = OwnerScope { prev };
            f()
        }
        Err(_) => f(),
    }
}

/// Attaches a disposable resource (such as a child `Effect`) to the currently
/// active owner, if one exists and is not yet disposed. Returns `true` if
/// attached to an active parent.
pub(super) fn attach_disposable(disposable: Box<dyn Disposable>) -> bool {
    CURRENT_OWNER
        .try_with(|slot| {
            if let Some(parent) = slot.borrow().as_ref()
                && !parent.is_disposed()
            {
                parent.disposables.borrow_mut().push(disposable);
                return true;
            }
            false
        })
        .unwrap_or(false)
}

/// RAII handle to a reactive ownership scope created by [`create_root`].
///
/// Dropping an `Owner` (or calling [`dispose`](Self::dispose)) disposes all
/// child effects depth-first and runs registered [`on_cleanup`] callbacks in
/// reverse registration order.
pub struct Owner {
    node: Rc<OwnerNode>,
}

impl Owner {
    /// Creates a new empty, detached ownership scope.
    ///
    /// Use [`run`](Self::run) to execute code under this owner. Prefer
    /// [`create_root`] when you want to run a setup closure immediately.
    pub fn new() -> Self {
        Self {
            node: OwnerNode::new(),
        }
    }

    /// Executes `f` with this `Owner` as the active ownership scope.
    ///
    /// Any `Effect`s created or [`on_cleanup`] callbacks registered during `f`
    /// are attached to this owner and disposed when it drops or is disposed.
    /// If this owner has already been disposed, `f` still runs without an
    /// active owner (never panics).
    pub fn run<R>(&self, f: impl FnOnce() -> R) -> R {
        if self.node.is_disposed() {
            run_with_owner(None, f)
        } else {
            run_with_owner(Some(Rc::clone(&self.node)), f)
        }
    }

    /// Returns `true` if this owner has already been disposed.
    pub fn is_disposed(&self) -> bool {
        self.node.is_disposed()
    }

    /// Explicitly disposes this owner, its child effects, and its cleanups.
    pub fn dispose(self) {
        self.node.dispose();
    }
}

impl Default for Owner {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.node.dispose();
    }
}

impl fmt::Debug for Owner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Owner")
            .field("disposed", &self.node.is_disposed())
            .finish()
    }
}

/// Creates a detached root ownership scope, runs `f` inside it, and returns
/// `(result, owner)`.
///
/// Effects created inside `f` stay alive until the returned [`Owner`] is
/// dropped or disposed, even if their return values are ignored. Because a root
/// is detached from any enclosing owner, `create_root` also serves as the
/// escape hatch when a computation must spawn an effect that outlives its
/// parent re-run.
///
/// # Example
///
/// ```ignore
/// use lumina::{Effect, Signal, create_root, on_cleanup};
///
/// let count = Signal::new(0);
/// let ((), root) = create_root({
///     let count = count.clone();
///     move || {
///         Effect::new(move || {
///             let _ = count.get();
///         });
///         on_cleanup(|| {
///             // Runs when `root` is dropped or disposed.
///         });
///     }
/// });
///
/// root.dispose();
/// ```
pub fn create_root<R>(f: impl FnOnce() -> R) -> (R, Owner) {
    let owner = Owner::new();
    let result = owner.run(f);
    (result, owner)
}

/// Registers a cleanup callback on the currently active reactive owner
/// ([`Effect`](super::Effect), [`Computed`](super::Computed), or [`create_root`]).
///
/// Cleanups run in **reverse registration order** right before the enclosing
/// computation re-runs, and when the enclosing owner is disposed or dropped.
///
/// Calling `on_cleanup` outside any active owner triggers a `debug_assert!` in
/// debug builds and is a silent no-op in release builds.
pub fn on_cleanup<F>(f: F)
where
    F: FnOnce() + 'static,
{
    // Skip registration and avoid tripping the debug assert if thread-local
    // storage is already tearing down inside a TLS destructor.
    if let Ok(registered) = CURRENT_OWNER.try_with(|slot| {
        if let Some(owner) = slot.borrow().as_ref()
            && !owner.is_disposed()
        {
            owner.cleanups.borrow_mut().push(Box::new(f));
            return true;
        }
        false
    }) {
        debug_assert!(
            registered,
            "on_cleanup() called outside any reactive owner (Effect, Computed, or create_root)"
        );
    }
}
