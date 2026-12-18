//! End-to-end integration tests for the full reactive feature ladder from an
//! external crate's perspective (using default `#[derive(lumina::Store)]`
//! hygiene without `#[store(crate = ...)]`).

#![cfg(all(feature = "macros", not(target_arch = "wasm32")))]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use lumina::{
    BoxFuture, Computed, Effect, LinkedSignal, Resource, ResourceState, Store, batch, clone,
    create_root, drain_async_tasks, on_cleanup, set_task_spawner, untrack,
};

#[derive(Store, Clone, PartialEq, Debug)]
struct DocItem {
    id: u32,
    title: String,
    done: bool,
}

#[derive(Store, Clone, PartialEq, Debug)]
struct WorkspaceModel {
    filter: String,
    items: Vec<DocItem>,
}

struct SpawnerGuard;
impl Drop for SpawnerGuard {
    fn drop(&mut self) {
        set_task_spawner(None);
        drain_async_tasks();
    }
}

#[test]
fn full_reactive_ladder_master_detail_composition() {
    let pending: Rc<RefCell<Vec<BoxFuture>>> = Rc::new(RefCell::new(Vec::new()));
    set_task_spawner(Some(Rc::new({
        let pending = Rc::clone(&pending);
        move |fut| pending.borrow_mut().push(fut)
    })));
    let _guard = SpawnerGuard;

    let store = Store::new(WorkspaceModel {
        filter: "all".into(),
        items: vec![
            DocItem {
                id: 10,
                title: "Design".into(),
                done: false,
            },
            DocItem {
                id: 20,
                title: "Build".into(),
                done: false,
            },
            DocItem {
                id: 30,
                title: "Ship".into(),
                done: false,
            },
        ],
    });

    // Summary memo reads `filter` and structural `items().len()`.
    let summary = Computed::new(clone!([store], move || {
        let len = store.items().len();
        store.filter().with(|f| format!("{f}:{len}"))
    }));

    // LinkedSignal derives selected item ID from `items` while preserving the
    // user's choice across list refreshes as long as that ID still exists.
    let selected_id = LinkedSignal::from_source(
        clone!([store], move || {
            store
                .items()
                .with(|items| items.iter().map(|i| i.id).collect::<Vec<_>>())
        }),
        |ids, prev: Option<&Option<u32>>| {
            if let Some(Some(prev_id)) = prev
                && ids.contains(prev_id)
            {
                return Some(*prev_id);
            }
            ids.first().copied()
        },
    );

    let fetch_log: Rc<RefCell<Vec<Option<u32>>>> = Rc::new(RefCell::new(Vec::new()));
    let ui_runs = Rc::new(Cell::new(0));
    let row2_runs = Rc::new(Cell::new(0));
    let cleanups = Rc::new(RefCell::new(Vec::new()));

    // Mount the full reactive graph inside an Owner (simulating a mounted screen).
    let (detail, root) = create_root(clone!(
        [
            store,
            summary,
            selected_id,
            fetch_log,
            ui_runs,
            row2_runs,
            cleanups
        ],
        move || {
            let detail: Resource<String, String> = Resource::new(
                clone!([selected_id], move || selected_id.get()),
                clone!([fetch_log], move |id| {
                    fetch_log.borrow_mut().push(id);
                    async move {
                        match id {
                            Some(n) => Ok(format!("detail-{n}")),
                            None => Ok("empty".into()),
                        }
                    }
                }),
            );

            // Row-2 fine-grained observer.
            let _ = Effect::new(clone!([store, row2_runs], move || {
                let _ = store.items().at(2).done().get();
                row2_runs.set(row2_runs.get() + 1);
            }));

            // Main UI observer reading `detail`, `summary`, and an untracked read.
            let _ = Effect::new(clone!(
                [detail, summary, store, ui_runs, cleanups],
                move || {
                    let _ = detail.state();
                    let _ = summary.with(String::len);
                    let _hidden_first = untrack(|| store.items().at(0).title().get());
                    ui_runs.set(ui_runs.get() + 1);
                    on_cleanup(clone!([cleanups], move || {
                        cleanups.borrow_mut().push("ui-cleanup");
                    }));
                }
            ));

            on_cleanup(clone!([cleanups], move || {
                cleanups.borrow_mut().push("root-cleanup");
            }));

            detail
        }
    ));

    // Initial state: selected = Some(10), one fetch spawned, UI ran once.
    assert_eq!(selected_id.get(), Some(10));
    assert_eq!(*fetch_log.borrow(), vec![Some(10)]);
    assert_eq!(detail.state(), ResourceState::Loading);
    assert_eq!(ui_runs.get(), 1);
    assert_eq!(row2_runs.get(), 1);

    // Complete initial detail fetch.
    let f_init = pending.borrow_mut().remove(0);
    pollster::block_on(f_init);
    assert_eq!(drain_async_tasks(), 1);
    assert_eq!(detail.state(), ResourceState::Ready("detail-10".into()));
    assert_eq!(ui_runs.get(), 2);

    // 1. Editing `filter` updates `summary` & UI, but does NOT reset
    // `selected_id`, does NOT refetch `detail`, and does NOT wake row 2.
    store.filter().set("open".into());
    assert_eq!(summary.get(), "open:3");
    assert_eq!(ui_runs.get(), 3);
    assert_eq!(row2_runs.get(), 1);
    assert_eq!(*fetch_log.borrow(), vec![Some(10)]);

    // 2. Editing row 0's title (read only inside `untrack`) wakes NOBODY.
    assert!(store.items().at(0).title().set("Design v2".into()));
    assert_eq!(ui_runs.get(), 3);
    assert_eq!(row2_runs.get(), 1);
    assert_eq!(*fetch_log.borrow(), vec![Some(10)]);

    // 3. Toggling row 2's `done` wakes ONLY row 2 — not summary, UI, or Resource.
    assert!(store.items().at(2).done().set(true));
    assert_eq!(row2_runs.get(), 2);
    assert_eq!(ui_runs.get(), 3);
    assert_eq!(*fetch_log.borrow(), vec![Some(10)]);

    // 4. User selects item 20 -> `detail` transitions Ready -> Reloading("detail-10")
    // without flashing blank, then resolves Ready("detail-20").
    selected_id.set(Some(20));
    assert_eq!(detail.state(), ResourceState::Reloading("detail-10".into()));
    assert_eq!(detail.value(), Some("detail-10".into()));
    assert_eq!(*fetch_log.borrow(), vec![Some(10), Some(20)]);

    let f_20 = pending.borrow_mut().remove(0);
    pollster::block_on(f_20);
    assert_eq!(drain_async_tasks(), 1);
    assert_eq!(detail.state(), ResourceState::Ready("detail-20".into()));

    // 5. Pushing item 40 updates `summary` ("open:4"), preserves `selected_id == Some(20)`
    // (output equality cut!), and triggers NO redundant Resource refetch and NO row-2 wake.
    store.items().push(DocItem {
        id: 40,
        title: "Celebrate".into(),
        done: false,
    });
    assert_eq!(summary.get(), "open:4");
    assert_eq!(selected_id.get(), Some(20));
    assert_eq!(row2_runs.get(), 2);
    assert_eq!(*fetch_log.borrow(), vec![Some(10), Some(20)]);

    // 6. Removing selected item (index 1, id=20) resets `LinkedSignal` to first
    // remaining item (id=10) and triggers a fresh fetch.
    let removed = store.items().remove(1);
    assert_eq!(removed.map(|d| d.id), Some(20));
    assert_eq!(selected_id.get(), Some(10));
    assert_eq!(*fetch_log.borrow(), vec![Some(10), Some(20), Some(10)]);
    let stale_fetch = pending.borrow_mut().remove(0);

    // 7. Batched mutation (`filter` + `selected_id` change) coalesces cleanly.
    let ui_before_batch = ui_runs.get();
    batch(|| {
        store.filter().set("done".into());
        selected_id.set(Some(30));
    });
    assert_eq!(ui_runs.get(), ui_before_batch + 1);
    let fresh_fetch = pending.borrow_mut().remove(0);

    // Resolve fresh (30) then stale (10) — stale MUST be discarded.
    pollster::block_on(fresh_fetch);
    assert_eq!(drain_async_tasks(), 1);
    assert_eq!(detail.state(), ResourceState::Ready("detail-30".into()));

    pollster::block_on(stale_fetch);
    let _ = drain_async_tasks();
    assert_eq!(detail.state(), ResourceState::Ready("detail-30".into()));

    // 8. Unmount root while a refetch is in flight: cleanups run depth-first
    // (ui-cleanup before root-cleanup), in-flight fetch is discarded, and
    // captured handles (`store`, `selected_id`, `detail`) remain safe to read.
    detail.refetch();
    let in_flight = pending.borrow_mut().remove(0);
    cleanups.borrow_mut().clear();

    root.dispose();
    assert!(detail.is_disposed());
    assert_eq!(*cleanups.borrow(), vec!["ui-cleanup", "root-cleanup"]);

    pollster::block_on(in_flight);
    assert_eq!(drain_async_tasks(), 0);
    // All handles remain valid and never panic after owner disposal.
    assert_eq!(store.filter().get(), "done");
    assert_eq!(selected_id.get(), Some(30));
    assert_eq!(detail.value(), Some("detail-30".into()));
}
