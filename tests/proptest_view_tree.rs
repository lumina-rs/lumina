//! Stateful property tests for `lumina`'s reactive graph and `ViewTree`.
//!
//! Drives randomized command sequences across `Store`, `LinkedSignal`,
//! `Computed`, `Effect`, `Owner`, `Resource`, caught panics (`catch_unwind`),
//! keyed list churn, conditional branches, and `ViewTree::set_root` /
//! `patch_subtree`, asserting structural integrity, finite bounds, declared-key
//! uniqueness, non-wedged reactive nodes, and zero cleanup/effect leaks after
//! teardown.

#![cfg(not(target_arch = "wasm32"))]

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};

use lumina::layout::{InteractionContext, ViewTree};
use lumina::{
    BoxFuture, Color, Computed, Effect, LinkedSignal, Owner, Resource, Signal, Store, Style, View,
    batch, create_root, drain_async_tasks, on_cleanup, set_task_spawner,
};
use proptest::prelude::*;

fn proptest_config(default_cases: u32) -> ProptestConfig {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(default_cases);
    ProptestConfig {
        cases,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

#[derive(Debug, Clone)]
enum ReactiveOp {
    SetBase(i32),
    OverrideLinked(i32),
    InsertItem { id: u16, height: u8, hue: u8 },
    RemoveItem(usize),
    ReorderItems(usize),
    ToggleBranch,
    SpawnResource { key: u16, succeed: bool },
    ResolveOldestFuture,
    ResolveNewestFuture,
    InjectComputedPanic,
    InjectEffectPanic,
    PatchFirstItem(u8),
    DisposeAndRespawnChildOwner,
}

fn op_strategy() -> impl Strategy<Value = ReactiveOp> {
    prop_oneof![
        4 => (-500i32..500).prop_map(ReactiveOp::SetBase),
        3 => (-500i32..500).prop_map(ReactiveOp::OverrideLinked),
        4 => (0u16..32, 8u8..80, any::<u8>()).prop_map(|(id, height, hue)| {
            ReactiveOp::InsertItem { id, height, hue }
        }),
        3 => (0usize..16).prop_map(ReactiveOp::RemoveItem),
        3 => (0usize..16).prop_map(ReactiveOp::ReorderItems),
        3 => Just(ReactiveOp::ToggleBranch),
        3 => (0u16..16, any::<bool>()).prop_map(|(key, succeed)| {
            ReactiveOp::SpawnResource { key, succeed }
        }),
        3 => Just(ReactiveOp::ResolveOldestFuture),
        3 => Just(ReactiveOp::ResolveNewestFuture),
        2 => Just(ReactiveOp::InjectComputedPanic),
        2 => Just(ReactiveOp::InjectEffectPanic),
        3 => any::<u8>().prop_map(ReactiveOp::PatchFirstItem),
        3 => Just(ReactiveOp::DisposeAndRespawnChildOwner),
    ]
}

#[derive(Clone, Debug, PartialEq)]
struct ItemRow {
    id: u16,
    height: f32,
    hue: u8,
}

#[derive(Clone, Debug, PartialEq)]
struct AppModel {
    base: i32,
    show_banner: bool,
    items: Vec<ItemRow>,
}

/// Manually controlled future queue so property tests can resolve futures
/// out-of-order or abandon them across `Owner` disposal.
struct ManualFuture {
    ready: Arc<AtomicBool>,
    value: i32,
    succeed: bool,
    live_counter: Arc<AtomicUsize>,
}

impl Drop for ManualFuture {
    fn drop(&mut self) {
        self.live_counter.fetch_sub(1, Ordering::Relaxed);
    }
}

impl std::future::Future for ManualFuture {
    type Output = Result<i32, String>;

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        if self.ready.load(Ordering::Relaxed) {
            if self.succeed {
                Poll::Ready(Ok(self.value))
            } else {
                Poll::Ready(Err(format!("err-{}", self.value)))
            }
        } else {
            Poll::Pending
        }
    }
}

fn poll_queue(queue: &Rc<RefCell<Vec<BoxFuture>>>) {
    let mut pending = std::mem::take(&mut *queue.borrow_mut());
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    let mut keep = Vec::new();
    for mut fut in pending.drain(..) {
        if fut.as_mut().poll(&mut cx).is_pending() {
            keep.push(fut);
        }
    }
    queue.borrow_mut().extend(keep);
    let _ = drain_async_tasks();
}

fn build_view_from_model(model: &AppModel, linked_val: i32) -> View {
    let mut root = View::new().key("root").style(
        Style::new()
            .width(640.0)
            .height(480.0)
            .column()
            .background(Color::rgb(24, 26, 32)),
    );
    if model.show_banner {
        root = root.child(
            View::new()
                .key("banner")
                .style(
                    Style::new()
                        .width(600.0)
                        .height(32.0)
                        .background(Color::rgb(40, 80, 140)),
                )
                .text(format!("base={} linked={linked_val}", model.base)),
        );
    }
    let mut list = View::new()
        .key("list")
        .style(Style::new().width(600.0).column());
    for item in &model.items {
        list = list.child(
            View::new().key(format!("item-{}", item.id)).style(
                Style::new()
                    .width(580.0)
                    .height(item.height)
                    .background(Color::rgb(item.hue, 110, 180)),
            ),
        );
    }
    root.child(list)
}

/// Verifies ViewTree structural invariants after every mutation:
/// - Every laid-out node has finite non-negative bounds.
/// - All declared keys are unique across the live tree.
/// - Every key resolves back through `find_view_by_key` to a valid `ViewId`.
fn assert_tree_invariants(tree: &ViewTree) {
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut stack = vec![tree.root()];
    while let Some(view) = stack.pop() {
        let bounds = tree
            .get_bounds(view.id())
            .expect("every view in live tree must have laid-out bounds");
        assert!(
            bounds.x.is_finite()
                && bounds.y.is_finite()
                && bounds.width.is_finite()
                && bounds.height.is_finite()
                && bounds.width >= 0.0
                && bounds.height >= 0.0,
            "non-finite or negative bounds {bounds:?} on view {:?}",
            view.id()
        );
        if let Some(key) = view.get_key() {
            assert!(
                seen_keys.insert(key.to_owned()),
                "duplicate key {key:?} in ViewTree"
            );
            assert_eq!(
                tree.find_view_by_key(key),
                Some(view.id()),
                "key {key:?} failed round-trip lookup"
            );
        }
        for child in view.child_views() {
            stack.push(child);
        }
    }
}

proptest! {
    #![proptest_config(proptest_config(96))]

    #[test]
    fn reactive_graph_and_view_tree_churn_invariants(ops in prop::collection::vec(op_strategy(), 1..45)) {
        let spawned_futures: Rc<RefCell<Vec<BoxFuture>>> = Rc::new(RefCell::new(Vec::new()));
        let queue_for_spawner = Rc::clone(&spawned_futures);
        set_task_spawner(Some(Rc::new(move |fut| {
            queue_for_spawner.borrow_mut().push(fut);
        })));

        let active_cleanups = Rc::new(Cell::new(0usize));
        let live_futures = Arc::new(AtomicUsize::new(0));
        let pending_gates: Rc<RefCell<Vec<Arc<AtomicBool>>>> = Rc::new(RefCell::new(Vec::new()));

        let ((), root_owner) = create_root(|| {
            let store = Store::new(AppModel {
                base: 10,
                show_banner: true,
                items: vec![ItemRow { id: 0, height: 24.0, hue: 90 }],
            });
            let base_sig = Signal::new(10i32);
            let linked = LinkedSignal::from_source(
                {
                    let b = base_sig.clone();
                    move || b.get()
                },
                |v, _prev| v * 2,
            );

            let panic_computed = Signal::new(false);
            let computed_val = Computed::new({
                let base_sig = base_sig.clone();
                let panic_computed = panic_computed.clone();
                move || {
                    if panic_computed.get() {
                        panic!("injected computed panic");
                    }
                    base_sig.get().wrapping_add(1)
                }
            });

            let panic_effect = Signal::new(false);
            let effect_runs = Rc::new(Cell::new(0usize));
            let _effect = Effect::new({
                let base_sig = base_sig.clone();
                let panic_effect = panic_effect.clone();
                let effect_runs = Rc::clone(&effect_runs);
                move || {
                    let _ = base_sig.get();
                    if panic_effect.get() {
                        panic!("injected effect panic");
                    }
                    effect_runs.set(effect_runs.get() + 1);
                }
            });

            let res_key = Signal::new(0u16);
            let res_succeed = Signal::new(true);

            let spawn_child_scope = |cleanups: &Rc<Cell<usize>>,
                                     gates: &Rc<RefCell<Vec<Arc<AtomicBool>>>>,
                                     live: &Arc<AtomicUsize>| -> (Owner, Resource<i32, String>) {
                let (res, child_owner) = create_root(|| {
                    cleanups.set(cleanups.get() + 1);
                    let c = Rc::clone(cleanups);
                    on_cleanup(move || {
                        c.set(c.get().saturating_sub(1));
                    });
                    let gates = Rc::clone(gates);
                    let live = Arc::clone(live);
                    let res_key = res_key.clone();
                    let res_succeed = res_succeed.clone();
                    Resource::new(
                        move || (res_key.get(), res_succeed.get()),
                        move |(k, ok)| {
                            let ready = Arc::new(AtomicBool::new(false));
                            gates.borrow_mut().push(Arc::clone(&ready));
                            live.fetch_add(1, Ordering::Relaxed);
                            ManualFuture {
                                ready,
                                value: i32::from(k),
                                succeed: ok,
                                live_counter: Arc::clone(&live),
                            }
                        },
                    )
                });
                (child_owner, res)
            };

            let (mut child_owner, mut resource) =
                spawn_child_scope(&active_cleanups, &pending_gates, &live_futures);

            let initial_view = build_view_from_model(&store.get(), linked.get());
            let mut tree = ViewTree::new(initial_view).expect("initial ViewTree");
            let mut interaction = InteractionContext::new();
            tree.compute_layout(640.0, 480.0).expect("initial layout");
            let _ = tree.generate_clipped_scene(&interaction, 1.0);
            assert_tree_invariants(&tree);

            for op in ops {
                match op {
                    ReactiveOp::SetBase(v) => {
                        let prev = base_sig.get_untracked();
                        batch(|| {
                            base_sig.set(v);
                            store.update(|m| m.base = v);
                        });
                        // LinkedSignal resets cleanly when its source actually
                        // changes; a no-op `set(same_value)` preserves an
                        // active manual override.
                        if v != prev {
                            assert_eq!(linked.get(), v * 2);
                        }
                    }
                    ReactiveOp::OverrideLinked(v) => {
                        linked.set(v);
                        assert_eq!(linked.get(), v);
                    }
                    ReactiveOp::InsertItem { id, height, hue } => {
                        store.update(|m| {
                            if let Some(existing) = m.items.iter_mut().find(|row| row.id == id) {
                                existing.height = f32::from(height);
                                existing.hue = hue;
                            } else {
                                m.items.push(ItemRow {
                                    id,
                                    height: f32::from(height),
                                    hue,
                                });
                            }
                        });
                    }
                    ReactiveOp::RemoveItem(idx) => {
                        store.update(|m| {
                            if !m.items.is_empty() {
                                let i = idx % m.items.len();
                                m.items.remove(i);
                            }
                        });
                    }
                    ReactiveOp::ReorderItems(shift) => {
                        store.update(|m| {
                            if m.items.len() >= 2 {
                                let k = shift % m.items.len();
                                m.items.rotate_left(k);
                            }
                        });
                    }
                    ReactiveOp::ToggleBranch => {
                        store.update(|m| m.show_banner = !m.show_banner);
                    }
                    ReactiveOp::SpawnResource { key, succeed } => {
                        batch(|| {
                            res_key.set(key);
                            res_succeed.set(succeed);
                        });
                        poll_queue(&spawned_futures);
                    }
                    ReactiveOp::ResolveOldestFuture => {
                        let gate = {
                            let mut g = pending_gates.borrow_mut();
                            if g.is_empty() { None } else { Some(g.remove(0)) }
                        };
                        if let Some(gate) = gate {
                            gate.store(true, Ordering::Relaxed);
                            poll_queue(&spawned_futures);
                        }
                    }
                    ReactiveOp::ResolveNewestFuture => {
                        let gate = pending_gates.borrow_mut().pop();
                        if let Some(gate) = gate {
                            gate.store(true, Ordering::Relaxed);
                            poll_queue(&spawned_futures);
                        }
                    }
                    ReactiveOp::InjectComputedPanic => {
                        panic_computed.set(true);
                        let res = catch_unwind(AssertUnwindSafe(|| computed_val.get()));
                        assert!(res.is_err(), "expected injected computed panic");
                        // Clear panic condition: node MUST NOT remain wedged in Computing.
                        panic_computed.set(false);
                        assert_eq!(computed_val.get(), base_sig.get().wrapping_add(1));
                    }
                    ReactiveOp::InjectEffectPanic => {
                        let _ = catch_unwind(AssertUnwindSafe(|| {
                            panic_effect.set(true);
                        }));
                        // Clear panic flag and confirm subsequent effect updates work.
                        panic_effect.set(false);
                        let runs_before = effect_runs.get();
                        base_sig.set(base_sig.get().wrapping_add(1));
                        assert!(
                            effect_runs.get() > runs_before,
                            "effect remained wedged after caught panic"
                        );
                    }
                    ReactiveOp::PatchFirstItem(new_hue) => {
                        let first_id = store.get().items.first().map(|r| (r.id, r.height));
                        if let Some((id, h)) = first_id {
                            store.update(|m| {
                                if let Some(first) = m.items.first_mut() {
                                    first.hue = new_hue;
                                }
                            });
                            let key = format!("item-{id}");
                            let patched = View::new().key(key.clone()).style(
                                Style::new()
                                    .width(580.0)
                                    .height(h)
                                    .background(Color::rgb(new_hue, 110, 180)),
                            );
                            if tree.find_view_by_key(&key).is_some() {
                                let _ = tree.patch_subtree(&key, patched).expect("patch_subtree");
                                tree.compute_layout(640.0, 480.0).expect("layout after patch");
                                let _ = tree.generate_clipped_scene(&interaction, 1.0);
                                assert_tree_invariants(&tree);
                                continue;
                            }
                        }
                    }
                    ReactiveOp::DisposeAndRespawnChildOwner => {
                        child_owner.dispose();
                        // Release any queued futures so dropped/abandoned tasks drain.
                        for gate in pending_gates.borrow_mut().drain(..) {
                            gate.store(true, Ordering::Relaxed);
                        }
                        poll_queue(&spawned_futures);
                        assert_eq!(
                            active_cleanups.get(),
                            0,
                            "child owner cleanups leaked after dispose"
                        );
                        let (next_owner, next_res) =
                            spawn_child_scope(&active_cleanups, &pending_gates, &live_futures);
                        child_owner = next_owner;
                        resource = next_res;
                    }
                }

                // Rebuild ViewTree, run layout + cached scene generation, and verify invariants.
                let _ = resource.state();
                let next_view = build_view_from_model(&store.get(), linked.get());
                tree.set_root(next_view).expect("set_root");
                tree.compute_layout(640.0, 480.0).expect("layout");
                let _ = interaction.update_animations(1.0 / 60.0);
                let _ = tree.generate_clipped_scene(&interaction, 1.0);
                assert_tree_invariants(&tree);
            }

            // Explicit teardown of child owner before root owner exits.
            child_owner.dispose();
            for gate in pending_gates.borrow_mut().drain(..) {
                gate.store(true, Ordering::Relaxed);
            }
            poll_queue(&spawned_futures);
        });

        root_owner.dispose();
        for gate in pending_gates.borrow_mut().drain(..) {
            gate.store(true, Ordering::Relaxed);
        }
        poll_queue(&spawned_futures);
        set_task_spawner(None);
        let _ = drain_async_tasks();

        prop_assert_eq!(active_cleanups.get(), 0, "cleanup leaked after root dispose");
        prop_assert_eq!(
            live_futures.load(Ordering::Relaxed),
            0,
            "abandoned Resource future leaked"
        );
        prop_assert!(
            spawned_futures.borrow().is_empty(),
            "pending future queue not empty after drain"
        );
    }
}
