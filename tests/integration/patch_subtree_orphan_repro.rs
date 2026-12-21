//! Regression: churning a `component()`-scoped subtree via `patch_subtree`
//! must never panic inside taffy.
//!
//! Scrolling a scoped panel (e.g. the builder's inspector) re-renders that
//! component on every frame, and `component()` applies the new body with
//! `ViewTree::patch_subtree`. Under churn (rows inserted/removed/reordered),
//! a stale taffy node id could reach the orphan-cleanup pass, which queries
//! `parent()` on every node it intends to free. Taffy's `parent()` indexes a
//! slotmap directly and panics with "invalid SlotMap key used" on a removed
//! id, taking down the whole app.
//!
//! This stress-test reproduces that churn with *unique* keys (correct usage —
//! no duplicate-key footgun) and asserts the tree stays consistent.

use lumina::{Style, View, ViewTree};

/// Build the inner subtree for the scoped panel from a list of item ids.
///
/// Mirrors how a component rebuilds its body: a keyed container holding a
/// variable set of keyed rows, each with nested content that is a *mix* of
/// keyed and unkeyed children. Unkeyed children get path-based auto-keys that
/// shift whenever rows are reordered — the churniest case for keyed reuse.
fn scope_subtree(items: &[u32]) -> View {
    let mut scope = View::new().key("scope");
    for &v in items {
        let row = View::new()
            .key(format!("row-{v}"))
            // Unkeyed spacer: auto-keyed by tree position, shifts on reorder.
            .child(View::new().style(Style::new().width(10.0).height(10.0)))
            // Keyed label with its own keyed child (depth → parent/child
            // orphan relationships in the cleanup pass).
            .child(
                View::new().key(format!("label-{v}")).child(
                    View::new()
                        .key(format!("glyph-{v}"))
                        .style(Style::new().width(40.0).height(12.0)),
                ),
            );
        scope = scope.child(row);
    }
    scope
}

#[test]
fn patch_subtree_churn_does_not_panic() {
    // Deterministic xorshift RNG — no `rand`/clock dependency, so failures
    // reproduce identically.
    let mut rng: u64 = 0x1234_5678_9abc_def0;
    let mut next = move || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };

    let mut items: Vec<u32> = (0..6).collect();
    // Monotonic counter guarantees every key is unique for all time: this is
    // a correctness test of the engine, not the duplicate-key usage error.
    let mut fresh: u32 = 100;

    let root = View::new().child(scope_subtree(&items));
    let mut tree = ViewTree::new(root).expect("create tree");
    tree.compute_layout(400.0, 600.0).expect("initial layout");

    for iter in 0..3000 {
        match next() % 4 {
            0 => {
                let pos = (next() as usize) % (items.len() + 1);
                items.insert(pos, fresh);
                fresh += 1;
            }
            1 if !items.is_empty() => {
                let pos = (next() as usize) % items.len();
                items.remove(pos);
            }
            2 if items.len() >= 2 => {
                let a = (next() as usize) % items.len();
                let b = (next() as usize) % items.len();
                items.swap(a, b);
            }
            _ => {
                if !items.is_empty() {
                    items.rotate_left(1);
                }
            }
        }

        // Re-render the scoped subtree exactly as `component()` does on a
        // reactive update, then lay out — the per-frame scroll path.
        tree.patch_subtree("scope", scope_subtree(&items))
            .unwrap_or_else(|e| panic!("patch_subtree failed at iter {iter}: {e:?}"));
        tree.compute_layout(400.0, 600.0)
            .unwrap_or_else(|e| panic!("compute_layout failed at iter {iter}: {e:?}"));
    }
}
