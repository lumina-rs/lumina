# Keyed List Diffing & Collection Primitives

> **Status:** TIER 1 + TIER 2 COMPLETE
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

During `build_node_recursive()` / `build_node_with_text_recursive()`, before creating a new Taffy node for a child view:

1. Check if the child has a **user-provided** key (not an auto-assigned `"__"` prefix key)
2. Look up that key in the previous frame's `key_to_node` map
3. If found, compare the view's **layout-affecting style fields** against the cached Taffy style for that node
4. If the layout style is unchanged, **reuse** the existing Taffy node (skip layout recomputation) and recurse into children with the same logic
5. If the layout style changed, **update** the existing Taffy node's style in-place via `Layout::set_style()` (cheaper than destroy + create) and recurse
6. If not found (new item), create a new node as today

Nodes present in the old tree but absent in the new tree are removed via `TaffyTree::remove()`.

This is opt-in by key — views without explicit keys rebuild unconditionally as today. The cost is one hash lookup per keyed view per frame.

#### Auto-key exclusion

Auto-assigned keys (prefix `"__"`, e.g., `"__0/2/1"`) are **excluded from structural reuse**. These path-based keys are positionally unstable — inserting an item shifts all subsequent paths. If the engine attempted reuse on auto-keys, it would match them to wrong nodes after any structural change.

Auto-keys continue to serve their original purpose: preserving interaction state (hover, pressed, focus) in `InteractionContext` across rebuilds of structurally-identical trees. Only user-provided keys participate in Tier 1 Taffy node reuse.

Detection: `key.starts_with("__")` — auto-keys always use this prefix (see `assign_auto_keys()` in `view_tree.rs:245-260`).

#### Style comparison approach

**Compare layout-affecting fields only, via the converted Taffy style.**

The `style_convert::convert_style_to_taffy()` function already extracts exactly the layout-affecting fields from lumina's `Style` into Taffy's `taffy::Style`. Taffy's `Style` struct derives `PartialEq`. The comparison is:

```rust
let new_taffy_style = convert_style_to_taffy(&view.style);
let old_taffy_style = layout.taffy_mut().style(old_node)?;
if new_taffy_style == *old_taffy_style {
    // Reuse: no layout change needed
} else {
    // Update in-place
    layout.set_style(old_node, new_taffy_style)?;
}
```

This avoids needing `PartialEq` on lumina's `Style` entirely — Taffy's `Style` already has it. Visual-only changes (background color, opacity, shadow) don't affect layout and don't need Taffy node updates. They're always re-applied during quad emission, which happens every frame regardless.

**Note on full `Style` PartialEq:** If a future tier needs to compare the full lumina Style (e.g., for memoization that skips quad emission), adding `PartialEq` to `Style` requires only 4 one-line derive changes:

| Type | File | Fields |
|------|------|--------|
| `QuadMaterial` | `src/backend/materials.rs` | All `f32`/`u32` — trivial |
| `Material` | `src/backend/materials.rs` | Wraps `QuadMaterial` — trivial |
| `GradientDefinition` | `src/backend/gradients.rs` | All `f32`/`u32` arrays — trivial |
| `Style` | `src/api/style/style.rs` | Once above three have PartialEq — trivial |

All three blocking types are `#[repr(C)] Pod Zeroable` with only primitive fields. But this is **not needed for Tier 1** — Taffy style comparison is sufficient and simpler.

#### Text measurement caching

Text measurement is a significant cost. The current flow on every `compute_layout_with_text_internal()` call:

1. `text_measurements.clear()` — discard all cached measurements
2. `collect_text_info_recursive()` — walk tree, collect every text view
3. `text_measurer.measure_text()` — call cosmic-text for each one
4. `rebuild_layout_tree_with_text()` — destroy all Taffy nodes, recreate with measurements as `min_size`

For keyed reuse, text measurements should be preserved when the text content hasn't changed. The approach:

1. **Cache text measurements by key** instead of by `ViewId`. Add `text_measurement_cache: HashMap<Cow<'static, str>, CachedTextMeasurement>` to `ViewTree`.

2. **`CachedTextMeasurement`** stores the measurement inputs and outputs:
   ```rust
   struct CachedTextMeasurement {
       text: String,
       font_size: f32,
       line_height: f32,
       letter_spacing: f32,
       font_weight: Option<u16>,
       font_family: Option<String>,
       /// The measured result
       size: (f32, f32),
   }
   ```

3. During `collect_text_info_recursive()`, for keyed views, check the cache. If the key exists and all input fields match, skip measurement and use the cached `size`. If any input changed, re-measure and update the cache.

4. Remove cache entries for keys no longer present in the tree.

This preserves the expensive cosmic-text shaping work across rebuilds. For a 200-message chat where one message arrives, only the new message's text is measured.

**Wrapping text:** Nodes with `TextOverflow::Wrap` use `NodeContext::Text` for lazy measurement during layout. If the Taffy node is reused and the text content is unchanged, the `NodeContext` is also unchanged, so Taffy's internal layout cache handles this automatically — Taffy only re-measures nodes whose parent constraints changed.

#### Taffy node lifecycle

**Current behavior:** `build_layout_tree()` calls `view_to_node.clear()` and creates all-new Taffy nodes. Old nodes become orphaned in the `TaffyTree`'s slab allocator — they're never explicitly removed. This is a **pre-existing memory leak**: every `set_root()` call leaks all previous Taffy nodes. For a 50-widget app at 60fps, that's 3000 leaked nodes per second. The slab grows monotonically. (In practice Taffy nodes are small — ~200 bytes each — so this takes minutes to become noticeable, but it's still a leak.)

**Tier 1 fixes this as a side effect.** By explicitly tracking and removing nodes, Tier 1 stops the leak even for unkeyed views. An alternative pre-Tier-1 fix would be to call `TaffyTree::clear()` at the start of each rebuild, but that's wasteful once we have keyed reuse — it would destroy nodes we want to keep.

**With Tier 1:** We explicitly manage Taffy node lifetimes:

1. **Before rebuild:** Save `old_key_to_node: HashMap<Cow<str>, NodeId>` mapping user-provided keys to their Taffy nodes.

2. **During rebuild:** When a keyed view matches an old key, take the `NodeId` from `old_key_to_node` (removing it from the map) and reuse it. Set its children via `TaffyTree::set_children()` after recursing.

3. **After rebuild:** Any entries remaining in `old_key_to_node` are nodes for removed keys. Call `TaffyTree::remove(node)` for each to free memory.

4. **Reparenting:** A keyed view that moves from one container to another reuses the same Taffy node — `set_children()` on the new parent automatically handles the reparenting. Taffy internally detaches the node from its old parent.

**New Layout wrapper methods needed:**

```rust
impl Layout {
    pub fn remove_node(&mut self, node: NodeId) -> Result<(), LayoutError> {
        self.taffy.remove(node).map_err(|e| ...)?;
        Ok(())
    }

    pub fn set_children(&mut self, parent: NodeId, children: &[NodeId]) -> Result<(), LayoutError> {
        self.taffy.set_children(parent, children).map_err(|e| ...)?;
        Ok(())
    }

    pub fn style(&self, node: NodeId) -> Result<&taffy::Style, LayoutError> {
        self.taffy.style(node).map_err(|_| LayoutError::NodeNotFound(node))
    }
}
```

#### What this preserves

- Taffy layout nodes (avoid allocation + deallocation churn)
- Taffy's internal layout cache (unchanged nodes skip recomputation)
- Text measurements for unchanged text (avoid re-shaping)
- Interaction state (already preserved by key today)
- Scroll offsets (already preserved by key today)

#### What this does NOT preserve

- Application-level signals and state — those are external to ViewTree
- Handler closures — these are always fresh (captured from the current frame's data)
- Quad emission — visual properties are always re-read from the view's `Style` each frame

#### API

No new public API. Existing `view.key("my-key")` is sufficient. The optimization is internal to `ViewTree::set_root()` and `compute_layout_with_text_internal()`.

`View::memo()` is **deferred** — it introduces a subtle correctness risk (stale children if the user forgets their data changed) and Tier 1's value doesn't depend on it. Revisit after Tier 2 when we have profiling data.

```rust
// Existing API, now with reuse semantics:
View::new()
    .key(format!("msg-{}", message.id))
    .child(message_bubble(message))
```

### Tier 2: `for_each` collection primitive (API layer)

A dedicated collection primitive that communicates list semantics to the engine, enabling LIS-based minimal-move diffing.

#### Why a primitive instead of just `.map()`

When the application writes `vstack(items.iter().map(...).collect())`, the engine sees N child views inside a VStack. It has no idea these children form a collection — it can't distinguish "list of messages" from "a form with N fields that happen to be siblings." The `for_each` primitive makes the intent explicit:

- The engine knows these children are a **keyed collection** and can apply the LIS (longest increasing subsequence) algorithm for minimal reorder operations
- The builder's repeater maps directly to this primitive in generated code

#### Design: `for_each` as a View method

`ForEach` is **not** a standalone type — it's a method on `View` that produces keyed children inside an existing container. This composes naturally with lumina's existing container primitives:

```rust
use lumina::api::View;

// Basic: iterate a slice, extract key, produce a View per item
View::new()
    .flex_direction(FlexDirection::Column)
    .gap(8.0)
    .for_each(&state.messages, |msg| msg.id, |msg| {
        message_bubble(msg)
    })

// Composes with existing layout helpers:
vstack(vec![
    header(),
    View::new()
        .for_each(&state.items, |item| item.id, |item| {
            item_row(item)
        }),
    footer(),
])
```

The `.for_each()` method replaces `.children()` — it builds keyed child views from the collection and tags the view internally so the engine knows to apply collection diffing.

#### Key type

The key extractor returns `impl Display`. Internally, keys are formatted to `Cow<'static, str>` with a prefix to namespace them:

```rust
impl View {
    pub fn for_each<T, K, F>(mut self, items: &[T], key_fn: impl Fn(&T) -> K, view_fn: F) -> Self
    where
        K: std::fmt::Display,
        F: Fn(&T) -> View,
    {
        self.children = items.iter().map(|item| {
            let key = format!("fe-{}", key_fn(item));
            view_fn(item).key(key)
        }).collect();
        self.collection_tag = true;  // internal marker for diffing
        self
    }
}
```

Using `Display` means any key type works — `u64`, `Uuid`, `String`, `&str`, `i32`. The `format!` cost is one allocation per item per frame, but this is negligible compared to the layout/text work saved by Tier 1 reuse.

#### Engine detection

The engine needs to know "this container's children are a keyed collection" to apply LIS diffing instead of positional matching. Two options:

**Option A: Internal flag on View.** Add `pub(crate) collection_tag: bool` to `View`. Simple, zero-cost, but slightly pollutes the View struct.

**Option B: Detect heuristically.** If all children of a container have user-provided keys with the `"fe-"` prefix, treat them as a collection. No struct change needed, but fragile.

**Decision: Option A.** One bool field is cheap and explicit. The engine checks this flag in `build_node_recursive()` to decide between positional matching (default) and keyed LIS matching.

#### Static count variant

For repeating a template N times without data (builder's sample preview):

```rust
View::new()
    .for_count(5, |index| {
        placeholder_card(index)
    })
```

Children are keyed as `"fc-0"`, `"fc-1"`, etc.

#### Diffing algorithm

When the engine encounters a container with `collection_tag == true` on rebuild, it matches old and new children by key and computes the minimal edit sequence:

1. **Build maps:** `old_key → (index, NodeId)` from the previous frame's children, `new_key → index` from the new children
2. **Match:** For each new child, look up its old index
3. **LIS:** Compute the longest increasing subsequence of old indices — these items stay in place
4. **Apply:**
   - Items in the LIS: reuse Taffy node in-place (Tier 1)
   - Items not in the LIS but with an old key: reuse Taffy node, move to correct position
   - Items with no old key: create new Taffy node
   - Old keys with no new match: remove Taffy node via `TaffyTree::remove()`
5. **Update parent:** Call `TaffyTree::set_children(parent, &new_child_nodes)` with the final ordered list

For a 100-item list where one item was inserted at the top: 1 new Taffy node created, 0 nodes moved (the rest form the LIS), 0 nodes removed. Total cost: 1 allocation + 1 `set_children` call.

#### LIS implementation

The algorithm is O(n log n) and well-documented. Reference implementations:

- Leptos `reconcile.rs` (~80 lines)
- Solid `reconcileArrays` (~100 lines)
- ivi `longest_increasing_subsequence` (~50 lines)

We'll implement it as a standalone function in `src/layout/lis.rs` with comprehensive tests (see Testing section).

### Tier 3: Opt-in virtualization for `for_each` in scroll contexts

When a `for_each` container is inside a `scroll_view`, the user can opt into virtualization:

```rust
View::new()
    .for_each(&state.messages, |msg| msg.id, |msg| {
        message_bubble(msg)
    })
    .virtualize(ItemHeight::Uniform(48.0))
```

- Only build views for items in the visible range (plus a configurable overscan buffer)
- As the user scrolls, create views entering the viewport and destroy views leaving it
- `ItemHeight::Uniform(f32)` for fixed height, `ItemHeight::Estimated(f32)` for variable height with measure-then-cache

**Virtualization is explicitly opt-in**, not automatic. Automatic virtualization changes semantics — views outside the viewport don't exist, which breaks assumptions about keyboard navigation, `find_by_key` lookups, and accessibility tree completeness. The user must consciously choose to trade completeness for performance.

#### Relationship to existing `list_view`

`list_view` currently handles its own virtualization internally. With Tier 3:

- `list_view` **keeps its own virtualization logic**. It has selection state, keyboard navigation, and accessibility roles tightly coupled to its viewport management. Ripping this out would be a high-risk refactor for marginal gain.
- `for_each` virtualization is a **separate, simpler mechanism** for plain collections that don't need selection/keyboard/a11y features.
- If `list_view` wants to adopt `for_each` internally later, it can — but that's a `list_view` refactor, not a prerequisite for Tier 3.

### Tier 4: Signal-level per-item state (future)

The most ambitious tier. Instead of rebuilding the closure for every item every frame, create persistent reactive scopes per item:

- Each item in a `for_each` gets a signal scope tied to its key
- Signals created inside the scope (`Signal::new()` within the item builder) are preserved across rebuilds as long as the key persists
- When an item is removed, its scope and signals are dropped

This is the Leptos/Solid model. It would allow per-item fine-grained reactivity: changing one slider's value only rebuilds that slider's subtree, not the entire list.

This tier is the largest architectural change and should only be pursued if profiling shows that per-frame full rebuilds are a bottleneck for realistic workloads. The first three tiers solve the allocation/layout cost; this tier solves the rebuild cost.

## Priority

| Tier | Impact | Effort | When |
|------|--------|--------|------|
| 1: Keyed subtree reuse | High — eliminates redundant layout/text work for all keyed views | Medium — contained to `build_node_recursive()` and `compute_layout_with_text_internal()` | Soon — benefits every app with dynamic content |
| 2: `for_each` primitive | High — clean API, enables LIS diffing, builder export target | Medium — new View method + LIS algorithm + engine integration | After Tier 1 — builds on reuse infrastructure |
| 3: Opt-in virtualization | Medium — matters for long lists (100+ items) | Medium — scroll integration, height estimation | After Tier 2 — `list_view` works today for the common case |
| 4: Per-item signal scopes | Low until profiled — full rebuilds may be fast enough | High — signal system changes, scope lifetime management | Only if profiling demands it |

## Builder Integration

lumina-builder's repeater (§1.13 in the builder's implementation plan) exports generated code. The export target depends on which tiers are available:

| Engine tier available | Builder repeater exports as |
|---|---|
| None (today) | `vstack(items.iter().map(\|item\| { ... }).collect())` — works, no keyed diffing |
| Tier 1 | Same, but with `.key(format!("item-{}", item.id))` on each child — gets subtree reuse |
| Tier 2+ | `View::new().flex_direction(Column).for_each(&state.items, \|item\| item.id, \|item\| { ... })` — gets keyed diffing |

The builder's design-time repeater (sample data preview on canvas) doesn't need any of these tiers — it renders a small fixed number of template copies. These primitives are for the exported runtime app.

## Implementation Notes

### Tier 1: Keyed subtree reuse

#### New data structures on ViewTree

```rust
// Added to ViewTree struct:

/// Maps user-provided keys to their Taffy NodeIds from the previous frame.
/// Used during rebuild to find reusable nodes.
/// Only populated for keys that don't start with "__" (auto-keys excluded).
old_key_to_node: HashMap<Cow<'static, str>, NodeId>,

/// Cached text measurements keyed by stable user keys.
/// Survives across rebuilds — entries are validated against current text content.
text_measurement_cache: HashMap<Cow<'static, str>, CachedTextMeasurement>,
```

#### Modified `build_layout_tree()` flow

```
build_layout_tree():
    // Phase 1: Snapshot old state
    save old_key_to_node (user keys only, not "__" prefix)
    clear view_to_node and key_to_id

    // Phase 2: Auto-key assignment (unchanged)
    assign_auto_keys(&mut root)

    // Phase 3: Build with reuse
    root_node = build_node_recursive_with_reuse(root, &mut old_key_to_node)

    // Phase 4: Cleanup orphaned nodes
    for (_, orphaned_node) in old_key_to_node.drain() {
        layout.remove_node(orphaned_node)
    }

    // Phase 5: Populate key_to_id (unchanged)
    collect_keys_from_view(root)
```

#### Modified `build_node_recursive_with_reuse()` pseudocode

```
build_node_recursive_with_reuse(view, old_key_to_node):
    taffy_style = convert_style_to_taffy(view.style)

    // Recurse children first (need child NodeIds before creating/updating parent)
    child_nodes = []
    for child in view.children:
        child_nodes.push(build_node_recursive_with_reuse(child, old_key_to_node))

    // Check for reusable node
    if view.key is Some(key) AND !key.starts_with("__"):
        if let Some(old_node) = old_key_to_node.remove(key):
            // Reuse path: update style if changed
            old_style = layout.style(old_node)
            if taffy_style != *old_style:
                layout.set_style(old_node, taffy_style)
            // Always update children — handles reorder, add, remove,
            // and the case where a node gained or lost children
            layout.set_children(old_node, &child_nodes)
            view_to_node.insert(view.id(), old_node)
            return old_node

    // Create path: no reusable node found (or unkeyed view)
    node = if child_nodes.is_empty():
        layout.create_node(taffy_style)
    else:
        layout.create_node_with_children(taffy_style, &child_nodes)
    view_to_node.insert(view.id(), node)
    return node
```

#### Modified `compute_layout_with_text_internal()` flow

```
compute_layout_with_text_internal(width, height, text_measurer):
    // Phase 1: Collect text info (unchanged)
    text_info = collect_text_info_recursive(root)

    // Phase 2: Measure with caching
    text_measurements.clear()  // per-ViewId map (ephemeral, for current frame)
    for (view_id, key, text, font_size, ...) in text_info:
        if key is Some(k) AND cache[k] matches (text, font_size, ...):
            text_measurements.insert(view_id, cache[k].size)
        else:
            size = text_measurer.measure_text(...)
            text_measurements.insert(view_id, size)
            if key is Some(k):
                cache.insert(k, CachedTextMeasurement { text, font_size, ..., size })

    // Phase 3: Rebuild layout tree with reuse (modified)
    rebuild_layout_tree_with_text_and_reuse()

    // Phase 4: Compute layout (unchanged)
    layout.compute_with_measure(root, ...)

    // Phase 5: Prune stale cache entries
    live_keys = collect user keys from tree
    cache.retain(|k, _| live_keys.contains(k))
```

Note: `collect_text_info_recursive` needs a small change to also return the view's key (if any) alongside the ViewId, so the caching layer can look up by key.

### Tier 2: `for_each` + LIS diffing

#### LIS algorithm (`src/layout/lis.rs`)

```rust
/// Given a sequence of old indices (one per new-list item that existed in the old list),
/// returns the indices into that sequence that form the longest increasing subsequence.
///
/// Items in the LIS don't need to be moved. Items not in the LIS are moved to their
/// correct position.
pub fn longest_increasing_subsequence(arr: &[usize]) -> Vec<usize> {
    // Standard patience-sorting LIS algorithm, O(n log n)
    // Returns indices into `arr`, not the values themselves
    ...
}
```

#### Integration with `build_node_recursive_with_reuse()`

When `view.collection_tag == true`, the child-processing loop switches from sequential rebuild to keyed collection reconciliation:

```
if view.collection_tag:
    // Collection diffing path
    old_children = get old child keys + NodeIds from old_key_to_node
    new_children = view.children (all keyed with "fe-" prefix)

    old_indices = for each new child, look up its old index (or NONE if new)
    lis = longest_increasing_subsequence(old_indices.filter(SOME))

    child_nodes = []
    for (i, child) in new_children:
        if child.key in old_key_to_node:
            // Existing item — reuse node (Tier 1 handles style update)
            node = build_node_recursive_with_reuse(child, old_key_to_node)
        else:
            // New item — create fresh
            node = build_node_recursive_with_reuse(child, old_key_to_node)
        child_nodes.push(node)

    // set_children handles the final ordering in one call
    layout.set_children(parent_node, &child_nodes)
else:
    // Default sequential path (existing behavior)
    ...
```

The LIS result is used to determine which items need Taffy `insert_child_at_index` operations vs which stay in place. But since we call `set_children` with the complete new ordering, the LIS is primarily an optimization for understanding which subtrees can skip re-layout — Taffy's `set_children` handles the reordering atomically.

## Testing Strategy

### Tier 1 Tests

#### Unit tests (`src/layout/view_tree_tests.rs`)

```
keyed_node_reuse_same_style:
    Build tree with keyed child. Rebuild with same key + same style.
    Assert: same Taffy NodeId returned for that key.

keyed_node_update_changed_style:
    Build tree with keyed child. Rebuild with same key + different padding.
    Assert: same Taffy NodeId, but Taffy style updated.

keyed_node_create_new_key:
    Build tree with key "a". Rebuild with keys "a" and "b".
    Assert: "a" reuses old NodeId, "b" gets new NodeId.

keyed_node_remove_old_key:
    Build tree with keys "a" and "b". Rebuild with only "a".
    Assert: "a" reuses NodeId, "b"'s NodeId is removed from TaffyTree.
    Assert: TaffyTree total_node_count() decreased by expected amount.

auto_key_excluded_from_reuse:
    Build tree with auto-keyed interactive view (no user key).
    Rebuild with same structure.
    Assert: new Taffy NodeId created (auto-keys don't trigger reuse).

keyed_view_reparented:
    Build tree: parent_a > child(key="x"). Rebuild: parent_b > child(key="x").
    Assert: child reuses same Taffy NodeId under new parent.

text_measurement_cached_by_key:
    Build tree with keyed text view "msg-1" containing "Hello".
    Measure text. Rebuild with same key + same text.
    Assert: text_measurer.measure_text() NOT called for this view.

text_measurement_invalidated_on_change:
    Build tree with keyed text view "msg-1" containing "Hello".
    Rebuild with same key but text changed to "World".
    Assert: text_measurer.measure_text() IS called.

taffy_node_leak_prevented:
    Build tree with 100 keyed views. Rebuild with 50.
    Assert: TaffyTree::total_node_count() reflects only live nodes (no leak).

interaction_state_preserved_with_reuse:
    Build tree, set hover on keyed view. Rebuild.
    Assert: hover state still active (existing behavior, just verify no regression).
```

#### Property tests (proptest)

proptest is already a dependency (`proptest = "1.6"`) and is used extensively in `src/math/` for spring convergence, SDF correctness, quaternion properties, etc. The codebase convention is a `mod proptests` block with `use proptest::prelude::*`.

These proptests verify the **fundamental correctness invariant**: keyed reuse must produce identical layout results to a full rebuild. The optimization must be invisible.

```rust
mod proptests {
    use super::*;
    use proptest::prelude::*;

    /// A mutation that can be applied to a keyed list.
    #[derive(Debug, Clone)]
    enum ListMutation {
        Insert { index: usize, id: u64 },
        Remove { index: usize },
        Swap { i: usize, j: usize },
        UpdateText { index: usize, new_text: String },
        UpdateStyle { index: usize, padding: f32 },
    }

    /// Strategy to generate a random ListMutation for a list of given length.
    fn mutation_strategy(len: usize) -> impl Strategy<Value = ListMutation> {
        prop_oneof![
            (0..=len, any::<u64>()).prop_map(|(i, id)| ListMutation::Insert { index: i, id }),
            (0..len.max(1)).prop_map(|i| ListMutation::Remove { index: i }),
            (0..len.max(1), 0..len.max(1)).prop_map(|(i, j)| ListMutation::Swap { i, j }),
            (0..len.max(1), "[a-z]{1,20}").prop_map(|(i, t)| ListMutation::UpdateText { index: i, new_text: t }),
            (0..len.max(1), 0.0_f32..100.0).prop_map(|(i, p)| ListMutation::UpdateStyle { index: i, padding: p }),
        ]
    }
```

##### Property 1: Layout equivalence (the critical invariant)

After any sequence of mutations, the layout produced by keyed reuse must be byte-identical to a from-scratch rebuild. This is the property that proves the optimization is correct.

```rust
    proptest! {
        #[test]
        fn reuse_produces_identical_layout_to_fresh_rebuild(
            initial_len in 0_usize..50,
            mutations in prop::collection::vec(any::<u8>(), 1..20),
            // ^ used as seeds to generate mutations relative to current list length
        ) {
            let mut items: Vec<(u64, String, f32)> = (0..initial_len)
                .map(|i| (i as u64, format!("item-{i}"), 8.0))
                .collect();

            // Build initial tree with keyed reuse enabled
            let mut reuse_tree = build_keyed_tree(&items);

            // Apply random mutations
            for seed in mutations {
                apply_random_mutation(&mut items, seed);

                // Path A: rebuild with reuse (the optimized path)
                reuse_tree.set_root(build_view_from_items(&items));
                reuse_tree.compute_layout(800.0, 600.0);

                // Path B: build from scratch (the reference path)
                let mut fresh_tree = ViewTree::new(build_view_from_items(&items));
                fresh_tree.compute_layout(800.0, 600.0);

                // The layouts must be identical
                for key in all_user_keys(&items) {
                    let reuse_layout = reuse_tree.get_bounds_by_key(&key);
                    let fresh_layout = fresh_tree.get_bounds_by_key(&key);
                    prop_assert_eq!(reuse_layout, fresh_layout,
                        "Layout mismatch for key '{}' after mutation", key);
                }
            }
        }
    }
```

##### Property 2: No Taffy node leaks

After any sequence of mutations, the number of live Taffy nodes must exactly match the number of views in the current tree. No orphaned nodes accumulate over time.

```rust
    proptest! {
        #[test]
        fn no_taffy_node_leaks_across_mutations(
            initial_len in 0_usize..100,
            mutation_count in 1_usize..50,
        ) {
            let mut items = generate_items(initial_len);
            let mut tree = build_keyed_tree(&items);

            for _ in 0..mutation_count {
                apply_random_mutation(&mut items, rng.next());
                tree.set_root(build_view_from_items(&items));

                let expected_nodes = count_views_recursive(tree.root());
                let actual_nodes = tree.layout().taffy_mut().total_node_count();
                prop_assert_eq!(actual_nodes, expected_nodes,
                    "Taffy has {} nodes but tree has {} views — leaked {} nodes",
                    actual_nodes, expected_nodes, actual_nodes - expected_nodes);
            }
        }
    }
```

##### Property 3: Key-to-NodeId mapping is bijective

Every user key maps to exactly one NodeId, and every NodeId with a user key maps back to exactly one key. No duplicates, no dangling references.

```rust
    proptest! {
        #[test]
        fn key_to_node_mapping_is_bijective(
            initial_len in 0_usize..100,
            mutations in prop::collection::vec(any::<u8>(), 1..30),
        ) {
            let mut items = generate_items(initial_len);
            let mut tree = build_keyed_tree(&items);

            for seed in mutations {
                apply_random_mutation(&mut items, seed);
                tree.set_root(build_view_from_items(&items));

                // All keys in the item list must be in key_to_id
                for item in &items {
                    let key = format!("item-{}", item.0);
                    prop_assert!(tree.key_to_id().contains_key(key.as_str()),
                        "Key '{}' missing from key_to_id after rebuild", key);
                }

                // No duplicate NodeIds (two keys pointing to same node)
                let node_ids: Vec<_> = tree.key_to_id().values().collect();
                let unique: HashSet<_> = node_ids.iter().collect();
                prop_assert_eq!(node_ids.len(), unique.len(),
                    "Duplicate NodeIds in key_to_id — {} keys map to {} unique nodes",
                    node_ids.len(), unique.len());
            }
        }
    }
```

##### Property 4: Text measurement cache consistency

If a keyed view's text content and font properties are unchanged across a rebuild, the text measurer must NOT be called for that view. If any text property changed, it MUST be called.

```rust
    proptest! {
        #[test]
        fn text_cache_hits_when_unchanged_misses_when_changed(
            len in 1_usize..50,
            change_indices in prop::collection::hash_set(0_usize..50, 0..10),
        ) {
            let items = generate_text_items(len);
            let mut tree = build_keyed_text_tree(&items);
            let mut measurer = CountingTextMeasurer::new();

            // Initial measurement — all items measured
            tree.compute_layout_with_text(800.0, 600.0, &mut measurer);
            prop_assert_eq!(measurer.call_count(), len);

            // Rebuild: change text only at change_indices
            let mut new_items = items.clone();
            for &i in &change_indices {
                if i < new_items.len() {
                    new_items[i].text = format!("changed-{i}");
                }
            }

            measurer.reset();
            tree.set_root(build_view_from_text_items(&new_items));
            tree.compute_layout_with_text(800.0, 600.0, &mut measurer);

            let expected_remeasures = change_indices.iter()
                .filter(|&&i| i < len)
                .count();
            // Unchanged items should be cache hits (not measured again)
            // Changed items must be re-measured
            prop_assert_eq!(measurer.call_count(), expected_remeasures + (new_items.len() - len),
                "Expected {} remeasures but got {}", expected_remeasures, measurer.call_count());
        }
    }
```

##### Test infrastructure

The proptests need a few helpers that are useful across all four properties:

```rust
/// Builds a View tree from a list of (id, text, padding) items.
/// Each item becomes a keyed child: key = "item-{id}".
fn build_view_from_items(items: &[(u64, String, f32)]) -> View { ... }

/// Applies a deterministic random mutation to the item list.
/// Uses the seed byte to select mutation type and parameters relative
/// to the current list length.
fn apply_random_mutation(items: &mut Vec<(u64, String, f32)>, seed: u8) { ... }

/// Text measurer that counts how many times measure_text() is called,
/// keyed by view key, so tests can assert cache hit/miss behavior.
struct CountingTextMeasurer {
    calls: HashMap<String, usize>,
}
```

### Tier 2 Tests

#### LIS algorithm unit tests (`src/layout/lis.rs`, inline `#[cfg(test)]`)

```
lis_empty:              [] → []
lis_single:             [0] → [0]
lis_sorted:             [0,1,2,3,4] → [0,1,2,3,4]
lis_reversed:           [4,3,2,1,0] → [0] (or any single element)
lis_insert_at_head:     [NONE,0,1,2,3] → [1,2,3,4] (indices of the 0,1,2,3 subsequence)
lis_insert_at_tail:     [0,1,2,3,NONE] → [0,1,2,3]
lis_insert_at_middle:   [0,1,NONE,2,3] → [0,1,3,4]
lis_duplicates:         [0,1,1,2] → handles non-strictly-increasing
```

#### LIS property tests (`src/layout/lis.rs`, inline `mod proptests`)

```rust
mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// The result must be a valid increasing subsequence of the input.
        #[test]
        fn lis_result_is_increasing(
            arr in prop::collection::vec(0_usize..1000, 0..200),
        ) {
            let result = longest_increasing_subsequence(&arr);

            // Result indices must be in bounds
            for &idx in &result {
                prop_assert!(idx < arr.len(), "Index {} out of bounds (len {})", idx, arr.len());
            }

            // Result indices must be strictly increasing (ordered positions)
            for window in result.windows(2) {
                prop_assert!(window[0] < window[1],
                    "Indices not strictly increasing: {} >= {}", window[0], window[1]);
            }

            // Values at result indices must be strictly increasing
            for window in result.windows(2) {
                prop_assert!(arr[window[0]] < arr[window[1]],
                    "Values not strictly increasing: {} >= {}", arr[window[0]], arr[window[1]]);
            }
        }

        /// The result must be maximal — no longer increasing subsequence exists.
        /// Verify by checking against a brute-force O(n²) DP solution.
        #[test]
        fn lis_result_is_maximal(
            arr in prop::collection::vec(0_usize..100, 0..50),
        ) {
            let result = longest_increasing_subsequence(&arr);
            let expected_len = lis_length_dp(&arr); // O(n²) reference implementation
            prop_assert_eq!(result.len(), expected_len,
                "LIS length {} != DP reference length {} for {:?}", result.len(), expected_len, arr);
        }

        /// For a sorted input, the LIS is the entire array.
        #[test]
        fn lis_of_sorted_is_identity(
            len in 0_usize..200,
        ) {
            let arr: Vec<usize> = (0..len).collect();
            let result = longest_increasing_subsequence(&arr);
            prop_assert_eq!(result.len(), len);
        }

        /// Inserting one element into a sorted array produces LIS of length n
        /// (the original sorted subsequence is still there).
        #[test]
        fn lis_insert_into_sorted(
            len in 1_usize..100,
            insert_pos in 0_usize..101,
            insert_val in 0_usize..200,
        ) {
            let mut arr: Vec<usize> = (0..len).collect();
            let pos = insert_pos.min(arr.len());
            arr.insert(pos, insert_val);
            let result = longest_increasing_subsequence(&arr);
            // LIS must be at least len (the original sorted subsequence survives)
            prop_assert!(result.len() >= len,
                "LIS length {} < original sorted length {} after insert", result.len(), len);
        }
    }

    /// O(n²) DP reference implementation for verifying the O(n log n) algorithm.
    fn lis_length_dp(arr: &[usize]) -> usize {
        if arr.is_empty() { return 0; }
        let mut dp = vec![1_usize; arr.len()];
        for i in 1..arr.len() {
            for j in 0..i {
                if arr[j] < arr[i] {
                    dp[i] = dp[i].max(dp[j] + 1);
                }
            }
        }
        *dp.iter().max().unwrap_or(&0)
    }
}
```

#### Collection diffing integration tests

```
for_each_append_item:
    100-item list, append 1. Assert: 1 new node, 100 reused, 0 moved.

for_each_prepend_item:
    100-item list, prepend 1. Assert: 1 new node, 100 reused, 0 removed.
    Verify child ordering is correct.

for_each_remove_item:
    100-item list, remove item at index 50. Assert: 99 reused, 1 removed.

for_each_reorder_items:
    [a,b,c,d,e] → [e,a,b,c,d]. Assert: LIS is [a,b,c,d], only e moves.

for_each_replace_all:
    [a,b,c] → [d,e,f]. Assert: 3 removed, 3 created, 0 reused.
```

#### Collection diffing property tests

```rust
mod proptests {
    proptest! {
        /// The fundamental ForEach invariant: after any permutation, insertion,
        /// or deletion of a keyed collection, layout output matches a from-scratch
        /// rebuild. Same as Tier 1's equivalence property, but exercising the
        /// LIS-based collection diffing path specifically.
        #[test]
        fn for_each_diffing_matches_fresh_rebuild(
            initial_ids in prop::collection::vec(0_u64..10000, 0..100),
            // Operations: (op_type, position, new_id)
            // op_type % 4: 0=insert, 1=remove, 2=move, 3=no-op
            ops in prop::collection::vec((0_u8..4, 0_usize..100, 0_u64..10000), 1..30),
        ) {
            let mut ids: Vec<u64> = initial_ids;
            ids.dedup(); // ensure unique keys

            let mut reuse_tree = build_for_each_tree(&ids);

            for (op_type, pos, new_id) in ops {
                match op_type {
                    0 if !ids.contains(&new_id) => {
                        let pos = pos.min(ids.len());
                        ids.insert(pos, new_id);
                    }
                    1 if !ids.is_empty() => {
                        ids.remove(pos % ids.len());
                    }
                    2 if ids.len() >= 2 => {
                        let from = pos % ids.len();
                        let to = new_id as usize % ids.len();
                        let item = ids.remove(from);
                        ids.insert(to.min(ids.len()), item);
                    }
                    _ => {} // no-op
                }

                // Reuse path
                reuse_tree.set_root(build_for_each_view(&ids));
                reuse_tree.compute_layout(800.0, 600.0);

                // Fresh path
                let mut fresh = ViewTree::new(build_for_each_view(&ids));
                fresh.compute_layout(800.0, 600.0);

                // Compare layouts
                for id in &ids {
                    let key = format!("fe-{id}");
                    prop_assert_eq!(
                        reuse_tree.get_bounds_by_key(&key),
                        fresh.get_bounds_by_key(&key),
                        "Layout mismatch for key '{}' — reuse and fresh diverged", key
                    );
                }

                // Node count must match
                let expected = count_views_recursive(reuse_tree.root());
                let actual = reuse_tree.layout().taffy_mut().total_node_count();
                prop_assert_eq!(actual, expected, "Taffy node leak after ForEach diff");
            }
        }
    }
}
```

### Golden tests

```
golden_dynamic_list_insert:
    Render 5-item list, insert at top, render again.
    Assert: visual output matches baseline (layout correct after reuse).

golden_dynamic_list_remove:
    Render 5-item list, remove from middle, render again.
    Assert: remaining items laid out correctly.
```

### Benchmarks

Add to `examples/benchmark.rs` or a dedicated bench:

```
bench_100_items_1_insert:
    100-item keyed list, insert 1 at head.
    Measure: set_root() + compute_layout() time.
    Compare: with vs without Tier 1 reuse.

bench_1000_items_no_change:
    1000-item keyed list, rebuild with identical data.
    Measure: time saved by skipping all Taffy node creation.

bench_100_items_full_rebuild:
    100-item unkeyed list (baseline, no reuse possible).
    Compare against keyed equivalent to quantify Tier 1 benefit.
```

## Files Modified

### Tier 1

| File | Change |
|------|--------|
| `src/layout/view_tree.rs` | Add `old_key_to_node`, `text_measurement_cache` fields. Modify `build_layout_tree()` and `set_root()` to snapshot/restore/cleanup. Modify `compute_layout_with_text_internal()` for text cache. |
| `src/layout/tree_helpers.rs` | New `build_node_recursive_with_reuse()` and `build_node_with_text_recursive_with_reuse()` functions. Modify `collect_text_info_recursive()` to also return keys. |
| `src/layout/taffy_layout.rs` | Add `remove_node()`, `set_children()`, `style()` wrapper methods on `Layout`. |
| `src/layout/view_tree_tests.rs` | All Tier 1 unit tests. |

### Tier 2

| File | Change |
|------|--------|
| `src/api/view.rs` | Add `collection_tag: bool` field, `for_each()` and `for_count()` methods. |
| `src/layout/lis.rs` | New file: LIS algorithm implementation. |
| `src/layout/tree_helpers.rs` | Collection diffing branch in `build_node_recursive_with_reuse()`. |
| `src/layout/mod.rs` | Add `mod lis;` |
| `src/layout/lis_tests.rs` | LIS algorithm tests. |
