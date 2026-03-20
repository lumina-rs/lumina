# Keyed List Diffing & Collection Primitives

> **Status:** NOT STARTED
>
> **Motivation:** lumina-builder's repeater feature (§1.13) needs efficient rendering of data-driven lists — settings screens with N sliders, chat message lists, dashboard metric cards. The engine needs primitives that make dynamic collections performant and state-preserving.
>
> **Depends on:** Nothing — this can proceed independently.
>
> **Consumers:** lumina-builder repeater export, lumina-ui `list_view`, any app rendering collections.

---

## Problem

lumina rebuilds the entire `ViewTree` on every frame via `set_root()`. Keys preserve interaction state (hover, focus, pointer capture, scroll offsets) across rebuilds, but there is no structural diffing — every view node and its corresponding Taffy layout node is destroyed and recreated unconditionally.

For a static UI with 50 widgets this is fine. For a list of 200 chat messages where one new message arrives, rebuilding all 200 view subtrees, their layout nodes, and their text measurements is wasteful. The cost scales linearly with total list size rather than with the size of the change.

The current `list_view` widget mitigates this through virtualization (only building visible items), but:

- Non-scrollable repeated content (e.g., a settings form with N sliders) doesn't use `list_view` and has no virtualization
- Even within `list_view`, inserting an item at the top rebuilds every visible item's subtree
- Per-item signals and user state (slider drag position, text input cursor, animation progress) that live outside `InteractionContext` are not automatically keyed — they must be manually managed by the application

## Prior Art

Every major UI framework that handles dynamic lists has solved this problem. The approaches cluster into two families:

### Virtual DOM diffing (React, Iced, Xilem)

Rebuild the full declarative tree, then diff old vs new to compute minimal mutations.

- **React:** Keyed reconciliation — `key` prop lets the reconciler match old and new elements. Unkeyed children diff positionally. The diff produces a minimal set of DOM operations (insert, remove, move, update props).
- **Iced:** Full rebuild, no keyed diffing. Every frame constructs the entire `Element` tree. Runtime applies it wholesale. Works because the widget tree is cheap to construct and the renderer diffs at the GPU primitive level.
- **Xilem:** Exploring keyed diffing with a "memoize by key" primitive. The view tree is diffed against the previous tree, and unchanged subtrees are skipped entirely.

### Reactive fine-grained (Leptos, Solid, QML)

Track which data each view depends on, only rebuild the views whose data changed.

- **Leptos `<For>`:** Each item is a reactive scope. When the collection signal fires, Leptos diffs by key, creates/destroys scopes for added/removed items, and moves DOM nodes for reordered items. Unchanged items are not re-rendered at all.
- **Solid `<For>`:** Same approach — keyed diffing with per-item reactive scopes. Uses the longest-increasing-subsequence algorithm to minimize DOM moves.
- **QML `Repeater`/`ListView`:** Model emits granular change signals (`rowsInserted`, `rowsRemoved`, `dataChanged`). The view layer responds to each signal by creating, destroying, or updating individual delegates. No full-tree diff needed.

### What lumina has today

lumina sits between these: it has a declarative `View` tree (like React) with a full-rebuild cycle (like Iced), plus a signal system for reactive state. The key infrastructure exists (`view.key()`, `key_to_id` map, `InteractionContext` keyed by string) but is only used for interaction state restoration, not for structural reuse.

## Design

### Tier 1: Keyed subtree reuse in ViewTree (core engine)

The highest-impact change with the smallest API surface. When `ViewTree::set_root()` rebuilds the tree, children with stable keys reuse their existing Taffy layout nodes and text measurements instead of creating new ones.

#### Mechanism

During `build_node_recursive()`, before creating a new Taffy node for a child view:

1. Check if the child has a key
2. Look up that key in the previous frame's `key_to_id` map
3. If found, compare the view's style against the cached style for that node
4. If the style is unchanged, **reuse** the existing Taffy node (skip layout recomputation) and recurse into children with the same logic
5. If the style changed, update the existing Taffy node's style in-place (cheaper than destroy + create)
6. If not found (new item), create a new node as today

Nodes present in the old tree but absent in the new tree are removed.

This is opt-in by key — views without keys rebuild unconditionally as today. The cost is one hash lookup per keyed view per frame.

#### What this preserves

- Taffy layout nodes (avoid allocation + deallocation churn)
- Text measurements (avoid re-shaping text that hasn't changed)
- Interaction state (already preserved by key today)
- Scroll offsets (already preserved by key today)

#### What this does NOT preserve

- Application-level signals and state — those are external to ViewTree
- Handler closures — these are always fresh (captured from the current frame's data)

#### API

No new public API. Existing `view.key("my-key")` is sufficient. The optimization is internal to `ViewTree::set_root()`.

Optional: a `View::memo()` hint that tells ViewTree "skip diffing children entirely if my key and style match." This is the Xilem memoization approach — useful for expensive subtrees that rarely change.

```rust
// Existing API, now with reuse semantics:
View::new()
    .key(format!("msg-{}", message.id))
    .child(message_bubble(message))

// Optional memoization hint:
View::new()
    .key(format!("msg-{}", message.id))
    .memo(true)  // skip child rebuild if key + style unchanged
    .child(message_bubble(message))
```

### Tier 2: `for_each` layout primitive (API layer)

A dedicated collection primitive that communicates list semantics to the engine, enabling smarter diffing and future virtualization.

#### Why a primitive instead of just `.map()`

When the application writes `vstack(items.iter().map(...).collect())`, the engine sees N child views inside a VStack. It has no idea these children form a collection — it can't distinguish "list of messages" from "a form with N fields that happen to be siblings." The `for_each` primitive makes the intent explicit:

- The engine knows these children are a **keyed collection** and can apply the LIS (longest increasing subsequence) algorithm for minimal reorder operations
- Virtualization can be applied automatically when inside a `scroll_view`
- The builder's repeater maps directly to this primitive in generated code

#### API

```rust
use lumina::ForEach;

// Basic: iterate a slice, extract key, produce a View per item
ForEach::new(&state.messages, |msg| msg.id, |msg| {
    message_bubble(msg)
})

// With layout container (default is VStack):
ForEach::new(&state.messages, |msg| msg.id, |msg| {
    message_bubble(msg)
})
.layout(HStack)
.gap(8.0)

// Static count (no data, just N copies of a template):
ForEach::count(5, |index| {
    placeholder_card(index)
})
```

`ForEach` produces a `View` (it's a builder that emits a container view with keyed children). Internally, each child gets `key(format!("{key_prefix}-{item_key}"))` automatically.

#### Diffing

When the engine encounters a `ForEach`-produced container on rebuild, it matches old and new children by key and computes the minimal edit sequence:

1. **Unchanged items** (same key, same position): reuse subtree (Tier 1)
2. **Moved items** (same key, different position): reuse subtree, update Taffy child order
3. **New items** (key not in old set): create subtree
4. **Removed items** (key not in new set): destroy subtree

The LIS algorithm (same one used by Leptos and Solid) finds the longest subsequence of items that didn't move, and only moves the rest. For a 100-item list where one item was inserted at the top, this means 1 create + 1 Taffy reorder, not 100 rebuilds.

### Tier 3: Automatic virtualization for `ForEach` in scroll contexts

When a `ForEach` is the direct child of a `scroll_view`, the engine can virtualize automatically:

- Only build views for items in the visible range (plus a configurable buffer)
- As the user scrolls, create views entering the viewport and destroy views leaving it
- Item height can be uniform (fast: `item_count * item_height` gives total size) or variable (requires a height-estimation pass or measured-then-cached approach)

This subsumes `list_view`'s current virtualization with a more general mechanism. `list_view` would become a styled wrapper around `ForEach` inside a `scroll_view`, adding selection behavior and keyboard navigation.

#### Relationship to existing `list_view`

`list_view` currently handles its own virtualization internally. With Tier 3:

- `list_view` delegates virtualization to the engine (via `ForEach` + `scroll_view`)
- `list_view` keeps its selection model, keyboard navigation, and accessibility role
- The virtualization logic moves from lumina-ui into lumina, making it available to any scrollable collection

This is a refactor, not a breaking change — `list_view`'s public API stays the same.

### Tier 4: Signal-level per-item state (future)

The most ambitious tier. Instead of rebuilding the closure for every item every frame, create persistent reactive scopes per item:

- Each item in a `ForEach` gets a signal scope tied to its key
- Signals created inside the scope (`Signal::new()` within the item builder) are preserved across rebuilds as long as the key persists
- When an item is removed, its scope and signals are dropped

This is the Leptos/Solid model. It would allow per-item fine-grained reactivity: changing one slider's value only rebuilds that slider's subtree, not the entire list.

This tier is the largest architectural change and should only be pursued if profiling shows that per-frame full rebuilds are a bottleneck for realistic workloads. The first three tiers solve the allocation/layout cost; this tier solves the rebuild cost.

## Priority

| Tier | Impact | Effort | When |
|------|--------|--------|------|
| 1: Keyed subtree reuse | High — eliminates redundant layout/text work for all keyed views | Medium — contained to `build_node_recursive()` | Soon — benefits every app with dynamic content |
| 2: `ForEach` primitive | High — clean API, enables LIS diffing, builder export target | Medium — new API type + diffing algorithm | After Tier 1 — builds on reuse infrastructure |
| 3: Auto-virtualization | Medium — matters for long lists (100+ items) | Medium — scroll integration, height estimation | After Tier 2 — `list_view` works today for the common case |
| 4: Per-item signal scopes | Low until profiled — full rebuilds may be fast enough | High — signal system changes, scope lifetime management | Only if profiling demands it |

## Builder Integration

lumina-builder's repeater (§1.13 in the builder's implementation plan) exports generated code. The export target depends on which tiers are available:

| Engine tier available | Builder repeater exports as |
|---|---|
| None (today) | `vstack(items.iter().map(\|item\| { ... }).collect())` — works, no keyed diffing |
| Tier 1 | Same, but with `.key(format!("item-{}", item.id))` on each child — gets subtree reuse |
| Tier 2+ | `ForEach::new(&state.items, \|item\| item.id, \|item\| { ... })` — gets keyed diffing + optional virtualization |

The builder's design-time repeater (sample data preview on canvas) doesn't need any of these tiers — it renders a small fixed number of template copies. These primitives are for the exported runtime app.

## Implementation Notes

### Keyed subtree reuse (Tier 1)

The main change is in `ViewTree::set_root()` / `build_node_recursive()` in `src/layout/view_tree.rs`. Currently:

```
set_root(new_view):
    save old key→id map
    clear all internal maps
    build_node_recursive(new_view)  // creates fresh Taffy nodes for everything
    restore interaction state by key
```

With Tier 1:

```
set_root(new_view):
    save old key→id map AND old node→style cache
    build_node_recursive(new_view, old_key_map, old_style_cache)
        for each child:
            if child has key AND key exists in old map:
                old_node = lookup old Taffy node
                if style unchanged: reuse old_node, recurse children
                if style changed: update old_node style in-place, recurse children
            else:
                create new Taffy node as today
    remove Taffy nodes for keys in old map but not in new map
```

The style comparison can use a hash or direct equality — `Style` already derives `PartialEq`.

### `ForEach` diffing (Tier 2)

The LIS-based diffing algorithm for keyed lists is well-documented:

1. Build a map of `key → old_index` from the previous frame's children
2. For each child in the new list, look up its old index
3. Compute the longest increasing subsequence of old indices — these items don't need to move
4. Items not in the LIS are moved to their correct position
5. Items with no old index are inserted
6. Old items with no new match are removed

Reference implementations: Leptos `reconcile.rs`, Solid `reconcileArrays`, ivi `longest_increasing_subsequence`.
