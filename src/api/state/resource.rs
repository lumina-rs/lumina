//! [`Resource`]: async derived reactive state with generation-stamped stale
//! cancellation, previous-value retention while reloading, and cross-platform
//! execution (native + WASM).

use std::cell::Cell;
#[cfg(not(target_arch = "wasm32"))]
use std::cell::RefCell;
use std::fmt;
use std::future::Future;
use std::rc::Rc;

#[cfg(not(target_arch = "wasm32"))]
use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::pin::Pin;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Mutex, mpsc};

use super::effect::Effect;
use super::owner::on_cleanup;
use super::signal::Signal;

#[cfg(not(target_arch = "wasm32"))]
use super::batch;

/// Boxed `Send` future accepted by custom native task spawners.
#[cfg(not(target_arch = "wasm32"))]
pub type BoxFuture = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// Lifecycle state of an async [`Resource`].
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceState<T, E = String> {
    /// Initial fetch is in flight and no previous value is available yet.
    Loading,
    /// Latest fetch completed successfully.
    Ready(T),
    /// A new fetch is in flight while retaining the last settled value so UIs
    /// avoid flashing blank during refetches.
    Reloading(T),
    /// Latest fetch failed.
    Error(E),
}

impl<T, E> ResourceState<T, E> {
    /// Returns `true` while an initial load or reload is in flight.
    pub fn is_loading(&self) -> bool {
        matches!(self, Self::Loading | Self::Reloading(_))
    }

    /// Returns the settled value if [`Ready`](Self::Ready) or
    /// [`Reloading`](Self::Reloading).
    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Ready(v) | Self::Reloading(v) => Some(v),
            Self::Loading | Self::Error(_) => None,
        }
    }

    /// Returns the error if [`Error`](Self::Error).
    pub fn error(&self) -> Option<&E> {
        match self {
            Self::Error(e) => Some(e),
            Self::Loading | Self::Ready(_) | Self::Reloading(_) => None,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod runtime {
    use super::*;

    struct TaskQueue {
        tx: mpsc::Sender<u64>,
        rx: mpsc::Receiver<u64>,
        next_task_id: u64,
        appliers: HashMap<u64, Box<dyn FnOnce()>>,
        waker: Option<Arc<dyn Fn() + Send + Sync>>,
    }

    impl TaskQueue {
        fn new() -> Self {
            let (tx, rx) = mpsc::channel();
            Self {
                tx,
                rx,
                next_task_id: 1,
                appliers: HashMap::new(),
                waker: None,
            }
        }
    }

    type TaskSpawner = Rc<dyn Fn(BoxFuture)>;

    thread_local! {
        static TASK_QUEUE: RefCell<TaskQueue> = RefCell::new(TaskQueue::new());
        static CUSTOM_SPAWNER: RefCell<Option<TaskSpawner>> = const { RefCell::new(None) };
    }

    pub(super) fn set_spawner(spawner: Option<TaskSpawner>) {
        let _ = CUSTOM_SPAWNER.try_with(|slot| {
            *slot.borrow_mut() = spawner;
        });
    }

    pub(super) fn set_waker(waker: Option<Arc<dyn Fn() + Send + Sync>>) {
        let _ = TASK_QUEUE.try_with(|q| {
            q.borrow_mut().waker = waker;
        });
    }

    pub(super) fn spawn<T, Fut>(fut: Fut, apply: impl FnOnce(T) + 'static) -> u64
    where
        T: Send + 'static,
        Fut: Future<Output = T> + Send + 'static,
    {
        let result_slot: Arc<Mutex<Option<T>>> = Arc::new(Mutex::new(None));
        let slot_for_apply = Arc::clone(&result_slot);

        let Ok((task_id, tx, waker)) = TASK_QUEUE.try_with(|q| {
            let mut q = q.borrow_mut();
            let id = q.next_task_id;
            q.next_task_id = q.next_task_id.wrapping_add(1);
            q.appliers.insert(
                id,
                Box::new(move || {
                    let outcome = slot_for_apply.lock().ok().and_then(|mut g| g.take());
                    if let Some(res) = outcome {
                        apply(res);
                    }
                }),
            );
            (id, q.tx.clone(), q.waker.clone())
        }) else {
            // Thread-local storage is already tearing down; skip spawning a
            // detached task that can never be drained.
            return 0;
        };

        let task: BoxFuture = Box::pin(async move {
            let outcome = fut.await;
            if let Ok(mut guard) = result_slot.lock() {
                *guard = Some(outcome);
            }
            let _ = tx.send(task_id);
            if let Some(wake) = waker {
                wake();
            }
        });

        let custom = CUSTOM_SPAWNER
            .try_with(|slot| slot.borrow().clone())
            .ok()
            .flatten();
        if let Some(spawner) = custom {
            spawner(task);
        } else {
            let _ = std::thread::Builder::new()
                .name("lumina-async".into())
                .spawn(move || {
                    pollster::block_on(task);
                });
        }
        task_id
    }

    /// Removes a superseded or disposed task's applier so abandoned futures
    /// never leak closures in the thread-local queue.
    pub(super) fn cancel(task_id: u64) {
        let _ = TASK_QUEUE.try_with(|q| {
            q.borrow_mut().appliers.remove(&task_id);
        });
    }

    #[cfg(test)]
    pub(super) fn pending_applier_count() -> usize {
        TASK_QUEUE.with(|q| q.borrow().appliers.len())
    }

    pub(super) fn drain() -> usize {
        let Ok(ready_ids) = TASK_QUEUE.try_with(|q| {
            let q = q.borrow();
            let mut ids = Vec::new();
            while let Ok(id) = q.rx.try_recv() {
                ids.push(id);
            }
            ids
        }) else {
            return 0;
        };

        if ready_ids.is_empty() {
            return 0;
        }

        let Ok(appliers) = TASK_QUEUE.try_with(|q| {
            let mut q = q.borrow_mut();
            ready_ids
                .into_iter()
                .filter_map(|id| q.appliers.remove(&id))
                .collect::<Vec<Box<dyn FnOnce()>>>()
        }) else {
            return 0;
        };

        let count = appliers.len();
        if count > 0 {
            batch(|| {
                for apply in appliers {
                    apply();
                }
            });
        }
        count
    }
}

/// Spawns a `Send` future on Lumina's native async task runtime and runs
/// `apply` on the UI thread inside a reactive [`batch`] when it completes.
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
pub(crate) fn spawn_ui_task<T, Fut>(fut: Fut, apply: impl FnOnce(T) + 'static) -> u64
where
    T: Send + 'static,
    Fut: Future<Output = T> + Send + 'static,
{
    runtime::spawn(fut, apply)
}

/// Installs (or clears, with `None`) a custom native task spawner for
/// [`Resource`] and non-blocking platform task futures.
///
/// When no custom spawner is installed, native async tasks run each future on
/// a background thread via `pollster::block_on` and deliver results back to the
/// UI thread via [`drain_async_tasks`]. Applications already running an async
/// executor (such as Tokio or smol) can call this once at startup to spawn
/// futures onto their executor instead.
#[cfg(not(target_arch = "wasm32"))]
pub fn set_task_spawner(spawner: Option<Rc<dyn Fn(BoxFuture)>>) {
    runtime::set_spawner(spawner);
}

/// Installs (or clears, with `None`) a thread-safe wake callback fired whenever
/// a native async task future finishes on a background thread.
///
/// Runners (`AppLoop`, `lumina-ui::AppRunner`) wire this to their
/// `EventLoopProxy` so idle windows wake immediately to drain results.
#[cfg(not(target_arch = "wasm32"))]
pub fn set_task_waker(waker: Option<Arc<dyn Fn() + Send + Sync>>) {
    runtime::set_waker(waker);
}

/// Drains completed native async task results (such as [`Resource`] fetches and
/// non-blocking [`FileDialog`](crate::FileDialog) presentations) onto the UI
/// thread inside a single [`batch`](super::batch), returning the number of
/// completions applied.
///
/// Called automatically every frame by `AppLoop` and `lumina-ui::AppRunner`.
/// On `wasm32`, futures already run on the browser UI thread via `spawn_local`,
/// so this is a no-op returning `0`.
pub fn drain_async_tasks() -> usize {
    #[cfg(not(target_arch = "wasm32"))]
    {
        runtime::drain()
    }
    #[cfg(target_arch = "wasm32")]
    {
        0
    }
}

/// Test-only introspection: number of live pending applier closures in the
/// native thread-local task queue.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn pending_applier_count() -> usize {
    runtime::pending_applier_count()
}

struct ResourceInner<T, E> {
    state: Signal<ResourceState<T, E>>,
    generation: Rc<Cell<u64>>,
    refetch_nonce: Signal<u64>,
    effect: Effect,
}

/// Async derived reactive state that automatically refetches when its tracked
/// source changes and discards stale out-of-order responses.
///
/// - The `source` closure runs synchronously on the UI thread so it can freely
///   read `!Send` [`Signal`]s, [`Computed`](super::Computed)s, and
///   [`Store`](super::Store) fields.
/// - The `fetcher` closure receives the source snapshot and returns a `Future`
///   yielding `Result<T, E>`.
/// - While refetching after a previous success, the state transitions from
///   `Ready(v)` to `Reloading(v)` so UIs keep displaying the prior value
///   instead of flashing blank.
/// - When created inside an active reactive [`Owner`](super::Owner) (such as a
///   `component()` or `create_root`), disposal automatically stops tracking
///   and discards any in-flight responses.
pub struct Resource<T, E = String> {
    inner: Rc<ResourceInner<T, E>>,
}

impl<T, E> Resource<T, E>
where
    T: Clone + PartialEq + 'static,
    E: Clone + PartialEq + 'static,
{
    /// Creates a cross-platform async resource that re-fetches whenever
    /// signals read by `source` change.
    pub fn new<S, SF, FF, Fut>(source: SF, fetcher: FF) -> Self
    where
        S: 'static,
        T: Send,
        E: Send,
        SF: Fn() -> S + 'static,
        FF: Fn(S) -> Fut + 'static,
        Fut: Future<Output = Result<T, E>> + Send + 'static,
    {
        let state = Signal::new(ResourceState::<T, E>::Loading);
        let generation = Rc::new(Cell::new(0_u64));
        let refetch_nonce = Signal::new(0_u64);

        let effect = Effect::new({
            let state = state.clone();
            let generation = Rc::clone(&generation);
            let refetch_nonce = refetch_nonce.clone();
            move || {
                let _ = refetch_nonce.get();
                let src = source();

                let gen_id = generation.get().wrapping_add(1);
                generation.set(gen_id);

                // Transition Ready(v) -> Reloading(v) to avoid blank flashes.
                let next_loading = state.with_untracked(|cur| match cur {
                    ResourceState::Ready(v) | ResourceState::Reloading(v) => {
                        ResourceState::Reloading(v.clone())
                    }
                    ResourceState::Loading | ResourceState::Error(_) => ResourceState::Loading,
                });
                state.set(next_loading);

                let fut = fetcher(src);
                let state_for_done = state.clone();
                let gen_for_done = Rc::clone(&generation);
                let apply = move |outcome: Result<T, E>| {
                    if gen_for_done.get() != gen_id {
                        return;
                    }
                    match outcome {
                        Ok(val) => state_for_done.set(ResourceState::Ready(val)),
                        Err(err) => state_for_done.set(ResourceState::Error(err)),
                    }
                };

                #[cfg(not(target_arch = "wasm32"))]
                let task_id = runtime::spawn(fut, apply);

                // Invalidate this generation (and drop any queued native
                // applier) if the effect re-runs or is disposed before the
                // in-flight future completes.
                let gen_for_cleanup = Rc::clone(&generation);
                on_cleanup(move || {
                    gen_for_cleanup.set(gen_for_cleanup.get().wrapping_add(1));
                    #[cfg(not(target_arch = "wasm32"))]
                    runtime::cancel(task_id);
                });

                #[cfg(target_arch = "wasm32")]
                wasm_bindgen_futures::spawn_local(async move {
                    let outcome = fut.await;
                    apply(outcome);
                });
            }
        });

        Self {
            inner: Rc::new(ResourceInner {
                state,
                generation,
                refetch_nonce,
                effect,
            }),
        }
    }

    /// Creates a `wasm32`-only local async resource accepting `!Send` browser
    /// futures (such as `JsFuture` / `web_sys` fetch promises).
    #[cfg(target_arch = "wasm32")]
    pub fn new_local<S, SF, FF, Fut>(source: SF, fetcher: FF) -> Self
    where
        S: 'static,
        SF: Fn() -> S + 'static,
        FF: Fn(S) -> Fut + 'static,
        Fut: Future<Output = Result<T, E>> + 'static,
    {
        let state = Signal::new(ResourceState::<T, E>::Loading);
        let generation = Rc::new(Cell::new(0_u64));
        let refetch_nonce = Signal::new(0_u64);

        let effect = Effect::new({
            let state = state.clone();
            let generation = Rc::clone(&generation);
            let refetch_nonce = refetch_nonce.clone();
            move || {
                let _ = refetch_nonce.get();
                let src = source();

                let gen_id = generation.get().wrapping_add(1);
                generation.set(gen_id);

                let gen_for_cleanup = Rc::clone(&generation);
                on_cleanup(move || {
                    gen_for_cleanup.set(gen_for_cleanup.get().wrapping_add(1));
                });

                let next_loading = state.with_untracked(|cur| match cur {
                    ResourceState::Ready(v) | ResourceState::Reloading(v) => {
                        ResourceState::Reloading(v.clone())
                    }
                    ResourceState::Loading | ResourceState::Error(_) => ResourceState::Loading,
                });
                state.set(next_loading);

                let fut = fetcher(src);
                let state_for_done = state.clone();
                let gen_for_done = Rc::clone(&generation);
                wasm_bindgen_futures::spawn_local(async move {
                    let outcome = fut.await;
                    if gen_for_done.get() != gen_id {
                        return;
                    }
                    match outcome {
                        Ok(val) => state_for_done.set(ResourceState::Ready(val)),
                        Err(err) => state_for_done.set(ResourceState::Error(err)),
                    }
                });
            }
        });

        Self {
            inner: Rc::new(ResourceInner {
                state,
                generation,
                refetch_nonce,
                effect,
            }),
        }
    }

    /// Returns the current [`ResourceState`], tracking this access.
    pub fn state(&self) -> ResourceState<T, E> {
        self.inner.state.get()
    }

    /// Returns the current [`ResourceState`] without tracking dependencies.
    pub fn state_untracked(&self) -> ResourceState<T, E> {
        self.inner.state.get_untracked()
    }

    /// Borrows the current [`ResourceState`] without cloning, tracking this
    /// access.
    pub fn with<R>(&self, f: impl FnOnce(&ResourceState<T, E>) -> R) -> R {
        self.inner.state.with(f)
    }

    /// Borrows the current [`ResourceState`] without cloning or tracking.
    pub fn with_untracked<R>(&self, f: impl FnOnce(&ResourceState<T, E>) -> R) -> R {
        self.inner.state.with_untracked(f)
    }

    /// Returns the latest settled value (`Ready` or `Reloading`), tracking this
    /// access.
    pub fn value(&self) -> Option<T> {
        self.inner.state.with(|s| s.value().cloned())
    }

    /// Returns the latest error if in [`ResourceState::Error`], tracking this
    /// access.
    pub fn error(&self) -> Option<E> {
        self.inner.state.with(|s| s.error().cloned())
    }

    /// Returns `true` if a load or reload is currently in flight, tracking this
    /// access.
    pub fn is_loading(&self) -> bool {
        self.inner.state.with(ResourceState::is_loading)
    }

    /// Manually triggers a fresh fetch using the current source value.
    pub fn refetch(&self) {
        if self.inner.effect.is_disposed() {
            return;
        }
        let next = self.inner.refetch_nonce.get_untracked().wrapping_add(1);
        self.inner.refetch_nonce.set(next);
    }

    /// Stops tracking source changes and invalidates any in-flight fetch.
    pub fn dispose(&self) {
        self.inner
            .generation
            .set(self.inner.generation.get().wrapping_add(1));
        self.inner.effect.dispose();
    }

    /// Returns `true` if this resource has been disposed.
    pub fn is_disposed(&self) -> bool {
        self.inner.effect.is_disposed()
    }
}

impl<T, E> Clone for Resource<T, E> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T: Clone + fmt::Debug + 'static, E: Clone + fmt::Debug + 'static> fmt::Debug
    for Resource<T, E>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resource")
            .field("state", &self.inner.state)
            .field("disposed", &self.inner.effect.is_disposed())
            .finish()
    }
}
