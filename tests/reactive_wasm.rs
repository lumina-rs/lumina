//! Live-browser `wasm32` integration tests for `Resource::new`,
//! `Resource::new_local` (`!Send` JS futures), `Store` (`#[derive(Store)]`),
//! `LinkedSignal`, and `Owner` cancellation under `wasm_bindgen_futures::spawn_local`.

#![cfg(all(target_arch = "wasm32", feature = "macros"))]

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Function, Promise};
use lumina::{
    LinkedSignal, Resource, ResourceState, Signal, Store, clone, create_root, on_cleanup,
};
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

/// Creates a JS `Promise` together with its `resolve` callback so browser tests
/// can settle in-flight futures deterministically in any order.
fn deferred_promise() -> (Promise, Function) {
    let resolver: Rc<RefCell<Option<Function>>> = Rc::new(RefCell::new(None));
    let resolver_slot = Rc::clone(&resolver);
    let promise = Promise::new(&mut |resolve, _reject| {
        *resolver_slot.borrow_mut() = Some(resolve);
    });
    let resolve = resolver
        .borrow_mut()
        .take()
        .expect("Promise executor runs synchronously");
    (promise, resolve)
}

/// Yields to the browser microtask queue twice so `spawn_local` continuations
/// driven by resolved promises settle before assertions run.
async fn flush_microtasks() {
    let _ = JsFuture::from(Promise::resolve(&JsValue::UNDEFINED)).await;
    let _ = JsFuture::from(Promise::resolve(&JsValue::UNDEFINED)).await;
}

#[derive(Store, Clone, PartialEq, Debug)]
struct WasmItem {
    id: u32,
    done: bool,
}

#[derive(Store, Clone, PartialEq, Debug)]
struct WasmModel {
    items: Vec<WasmItem>,
}

#[wasm_bindgen_test]
async fn resource_new_local_handles_non_send_futures_reloading_and_out_of_order_cancellation() {
    let resolvers: Rc<RefCell<Vec<Function>>> = Rc::new(RefCell::new(Vec::new()));
    let query = Signal::new("alpha".to_string());

    // Capture a `!Send` `Rc<RefCell<Vec<Function>>>` directly inside the
    // `async move` future — only possible with `Resource::new_local`.
    let res: Resource<String, String> = Resource::new_local(
        clone!([query], move || query.get()),
        clone!([resolvers], move |q| {
            let (promise, resolve) = deferred_promise();
            resolvers.borrow_mut().push(resolve);
            let local_tag = Rc::new(format!("local:{q}"));
            async move {
                let _ = JsFuture::from(promise).await;
                Ok((*local_tag).clone())
            }
        }),
    );

    assert_eq!(res.state(), ResourceState::Loading);
    assert_eq!(resolvers.borrow().len(), 1);

    // Resolve initial fetch.
    let r1 = resolvers.borrow_mut().remove(0);
    let _ = r1.call0(&JsValue::UNDEFINED);
    flush_microtasks().await;
    assert_eq!(res.state(), ResourceState::Ready("local:alpha".into()));

    // Trigger two rapid updates: state transitions Ready -> Reloading(prev),
    // then resolve newer before stale — stale MUST be discarded.
    query.set("beta".into());
    assert_eq!(res.state(), ResourceState::Reloading("local:alpha".into()));
    query.set("gamma".into());
    assert_eq!(resolvers.borrow().len(), 2);

    let r_stale = resolvers.borrow_mut().remove(0);
    let r_fresh = resolvers.borrow_mut().remove(0);

    let _ = r_fresh.call0(&JsValue::UNDEFINED);
    flush_microtasks().await;
    assert_eq!(res.state(), ResourceState::Ready("local:gamma".into()));

    let _ = r_stale.call0(&JsValue::UNDEFINED);
    flush_microtasks().await;
    assert_eq!(res.state(), ResourceState::Ready("local:gamma".into()));
}

#[wasm_bindgen_test]
async fn wasm_store_linked_signal_resource_and_owner_disposal_compose() {
    let store = Store::new(WasmModel {
        items: vec![
            WasmItem { id: 1, done: false },
            WasmItem { id: 2, done: false },
        ],
    });

    let selected = LinkedSignal::from_source(
        clone!([store], move || {
            store
                .items()
                .with(|list| list.iter().map(|i| i.id).collect::<Vec<_>>())
        }),
        |ids, prev: Option<&Option<u32>>| {
            if let Some(Some(id)) = prev
                && ids.contains(id)
            {
                return Some(*id);
            }
            ids.first().copied()
        },
    );

    let resolvers: Rc<RefCell<Vec<Function>>> = Rc::new(RefCell::new(Vec::new()));
    let cleaned = Rc::new(RefCell::new(false));

    let (res, root) = create_root(clone!([selected, resolvers, cleaned], move || {
        on_cleanup(move || {
            *cleaned.borrow_mut() = true;
        });
        Resource::new_local(
            clone!([selected], move || selected.get()),
            clone!([resolvers], move |id| {
                let (promise, resolve) = deferred_promise();
                resolvers.borrow_mut().push(resolve);
                async move {
                    let _ = JsFuture::from(promise).await;
                    Ok::<u32, String>(id.unwrap_or(0))
                }
            }),
        )
    }));

    assert_eq!(selected.get(), Some(1));
    assert_eq!(res.state(), ResourceState::Loading);

    // Dispose the Owner before the promise resolves: cleanup runs and the
    // late promise resolution MUST be ignored.
    let in_flight = resolvers.borrow_mut().remove(0);
    root.dispose();
    assert!(*cleaned.borrow());
    assert!(res.is_disposed());

    let _ = in_flight.call0(&JsValue::UNDEFINED);
    flush_microtasks().await;
    assert_eq!(res.state(), ResourceState::Loading);

    // Store and LinkedSignal remain safely readable after owner disposal.
    assert!(store.items().at(0).done().set(true));
    assert_eq!(store.items().at(0).done().get(), Some(true));
    assert_eq!(selected.get(), Some(1));
}
