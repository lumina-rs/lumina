# Automatic Scene Caching & Granular Rebuild Plan

> **Status:** Complete (Phases 1–5 shipped, 2026-12-23). Phases 1–4 shipped universal auto-keying, `ViewTree::patch_subtree`, `lumina_ui::component()`, app-runner integration, and the §4d OS shell benchmark (`2–4 µs` clock patch). Phase 5a shipped `examples/component_clock.rs`; Phase 5b (devtools dogfood) was rejected on architectural grounds; Phases 5c–5e shipped in `lumina-builder` (route screens isolated by `NavigationStack`'s per-entry `component("nav-entry-{id}", ...)`, overlay screens isolated by `StandardResolver`'s per-presentation `Effect`, reactive App Shell chrome wrapped in `component("shell.<name>", ...)`, repeater items wrapped in `component("<screen>.<item>.<key>", ...)`, and end-to-end exported-crate runtime benchmark `exported_granular_rebuild_runtime_and_benchmark`: `19.7 µs` at 5 rows → `35.2 µs` at 50 rows with 0 root/screen/shell rebuilds).
>
> **Goal:** Make scene fragment caching automatic for all views (not just explicitly keyed ones), and introduce sub-tree rebuild granularity so that a signal change doesn't reconstruct the entire view tree.

---

## Problem Statement

Two default behaviors penalize the typical lumina-ui user:

1. **Scene caching is opt-in.** Only views with explicit `.key("...")` get fragment caching. The auto-key system (`__0/2/1`) assigns keys to *interactive* views for hover/focus/pressed state, but non-interactive views (layout containers, decorative elements, static text) get no key and therefore no caching. A 500-view dashboard with 50 keyed interactive widgets still regenerates 450 views' quads every frame.

2. **Rebuild granularity is whole-tree.** A single signal change re-runs the entire build closure, reconstructing every View object. The scene cache mitigates the *rendering* cost for keyed views, but the *allocation* cost (500–900 bytes per View) and the *build function* cost (closure execution, string formatting, style construction) are paid in full.

These interact multiplicatively: coarse rebuilds produce many views, and most of those views lack caching. The result is that the default lumina-ui experience does more work per frame than necessary.

### Comparison with Peers

| | Rebuild granularity | Scene caching default |
|---|---|---|
| **lumina-ui (current)** | Entire build closure | Keyed views only (opt-in) |
| **Flutter** | Per-widget (`setState`) | Automatic (layer tree) |
| **SwiftUI** | Per-body (value type diffing) | Automatic (CA layers) |
| **GTK4** | Per-widget (`queue_draw`) | Automatic (render nodes) |
| **Iced** | Per-widget (message-driven) | Automatic (damage tracking) |

---

## Part 1: Automatic Scene Caching

### 1.1 The Insight: Auto-Keys Already Exist

The auto-key system assigns path-based keys (`__0/2/1`) to interactive views. This infrastructure can be extended to assign keys to *all* views, making every view cacheable.

Currently in `assign_auto_keys`:
```rust
fn assign_auto_keys(view: &mut View, path: &mut String) {
    if view.key.is_none() && view.is_interactive() {  // ← only interactive
        view.key = Some(Cow::Owned(format!("__{}", path)));
    }
    // recurse into children...
}
```

The proposed change is conceptually just removing the `is_interactive()` guard — but the implications require care.

### 1.2 Design: Universal Auto-Keying

**Change `assign_auto_keys` to key all views:**

```rust
fn assign_auto_keys(view: &mut View, path: &mut String) {
    if view.key.is_none() {
        view.key = Some(Cow::Owned(format!("__{}", path)));
    }
    // recurse into children (unchanged)
}
```

**What this enables:**
- Every view gets a stable (across rebuilds) identity
- The scene cache can cache fragments for every subtree root
- `build_layout_tree` Phase 3 (Taffy reuse) can reuse nodes for all views, not just interactive ones
- Visual hash tracking covers the full tree

**What this costs:**
- More entries in `key_to_id` map (one per view, not one per interactive view)
- More entries in `scene_cache.fragments` (one per keyed subtree)
- More entries in `persistent_nodes` (for Taffy reuse)
- String allocation for each auto-key (mitigated by the path buffer reuse already in place)

### 1.3 Memory Budget Analysis

For a 500-view tree:

| Data structure | Per-entry cost | Current (50 interactive) | Proposed (500 total) | Delta |
|---|---|---|---|---|
| `key_to_id` | ~80 bytes (key string + ViewId) | 4 KB | 40 KB | +36 KB |
| `scene_cache.fragments` | ~200 bytes (key + vecs + hash + position) | 10 KB | 100 KB | +90 KB |
| `persistent_nodes` | ~120 bytes (key + NodeId + hash + children) | 6 KB | 60 KB | +54 KB |
| `visual_hashes` | ~90 bytes (key + u64 × 2) | 4.5 KB | 45 KB | +40.5 KB |

**Total additional memory: ~220 KB for 500 views.** This is well within budget — a single 1024×1024 RGBA texture is 4 MB.

The cached quad data (`CachedSceneFragment.raw_quads`) is the larger concern. Each cached quad is ~160 bytes (the full `CachedRawQuad` tuple). A 500-view tree where each view produces 1-2 quads would cache ~800 quads × 160 bytes = ~128 KB. Including text items, total cache payload is ~200-300 KB. Still well within budget.

### 1.4 Cache Granularity: Every View vs. Subtree Roots Only

Two options for where to place cache boundaries:

**Option A: Cache every view individually.**
- Pro: Maximum granularity — one view changes, only one view regenerates.
- Con: Cache overhead per view. Leaf views (a colored rectangle, a single text label) are cheaper to regenerate than to cache-check. The hash comparison + position delta check costs ~50ns; generating a single quad costs ~30ns. Caching is a net loss for trivial views.

**Option B: Cache at "natural boundary" views — containers with children.**
- Pro: Subtree caching is where the wins are. Caching a 20-view panel means skipping 20 layout lookups + coordinate transforms + quad generations.
- Con: Need a heuristic. Leaf views without children don't benefit from subtree skipping.

**Decision: Option A (cache every view), but with a fast path for leaf views.**

The cache check is cheap enough (~50ns) that even leaf views benefit when the tree is large — the hash comparison replaces the full `generate_quads_for_view` call which includes effective style resolution, interaction spring interpolation, material lookups, and border decomposition. The key insight is that the cache check replaces *all downstream work*, not just quad construction.

Additionally, Option A is simpler — no heuristic to tune, no "is this view worth caching?" decision. Every view is cached, every unchanged view is skipped. The implementation is uniform.

### 1.5 Auto-Key Stability

Path-based auto-keys are stable across rebuilds **as long as the tree structure doesn't change**. When a sibling is inserted or removed, downstream keys shift. This is correct behavior — a view at a different position may have different layout, so its cache should be invalidated.

However, there's a subtlety: **if a list grows by one item, every item after the insertion point gets a new key, invalidating all their caches.** This is the same problem Flutter's `Key` system solves — user-provided keys for list items provide stable identity independent of position.

This is acceptable because:
1. Lists should use `ListView` with explicit item keys (already the recommended pattern)
2. Static UIs (the common case for non-list content) have stable structure
3. The cost of cache invalidation is "regenerate quads" — the same cost as today without caching

### 1.6 Interaction with Existing Scene Cache

The current scene cache already handles keyed views correctly. Extending auto-keys to all views means the existing cache machinery — dirty tracking, visual hash comparison, interaction hash comparison, position delta validation, ancestor dirty propagation — works without modification.

The one change needed: `hash_unkeyed_children` currently hashes unkeyed descendants into the parent's visual hash. With universal keying, there are no unkeyed descendants. This function becomes a no-op, and each view's visual hash is self-contained.

This is actually a simplification — the complex logic of "hash this view's visual state + recursively hash all unkeyed children" reduces to "hash this view's visual state." The parent-child dirty propagation (already implemented) handles the case where a child changes.

### 1.7 Implementation Steps

1. **Remove `is_interactive()` guard from `assign_auto_keys`.** All views get path-based keys.

2. **Simplify `record_visual_hashes`.** With universal keying, each view's hash is its own `visual_hash()`. Remove the `hash_unkeyed_children` recursive walk. The parent key map + dirty propagation handles ancestor invalidation.

3. **Verify Taffy reuse works for all keyed views.** `build_node_recursive_with_reuse` already checks `old_key_to_node` for reuse. With all views keyed, all views get Taffy node reuse. Verify no regressions in layout correctness.

4. **Benchmark scene generation.** 500-view dashboard, single-widget change:
   - Before: ~450 views regenerate quads every frame
   - After: ~1 view regenerates, ~499 cache hits (subtree skip)
   - Expected: 10-50x reduction in scene generation time for localized changes

5. **Benchmark memory.** Verify cache memory stays within budget (~300-500 KB for 500-view tree).

6. **Test auto-key stability.** Verify that inserting/removing views correctly invalidates affected caches and produces correct rendering.

### 1.8 Risk: Key Explosion in Large Lists

A `ListView` with 10,000 items would generate 10,000 auto-keys. Combined with virtualization (which only renders visible items), this is fine — `assign_auto_keys` only runs on the *built* view tree, which contains only visible items after virtualization. The 10,000 data items exist in user code, but the view tree contains only the ~50 visible rows.

Without virtualization, 10,000 auto-keys would create 10,000 cache entries. At ~400 bytes each (key + cached fragment), that's ~4 MB. Large but not catastrophic. Users rendering 10,000 views without virtualization have bigger problems than cache memory.

---

## Part 2: Granular Rebuild

### 2.1 The Problem in Detail

lumina-ui's build Effect captures the user's build closure and re-runs it entirely when any read signal changes:

```rust
Effect::new(move || {
    let view = (build_fn)(&cx);  // Runs entire build closure
    *pending_view.borrow_mut() = Some(view);
    needs_rebuild.set(true);
});
```

For a complex app:
```rust
lumina_ui::app("Dashboard")
    .build(move |cx| {
        // ALL of this re-runs when ANY signal changes
        let header = build_header(&title.get());           // reads title signal
        let sidebar = build_sidebar(&nav_state.get());     // reads nav_state signal
        let chart = build_chart(&chart_data.get());        // reads chart_data signal
        let table = build_table(&table_data.get());        // reads table_data signal
        let footer = build_footer();                       // reads nothing

        vstack([header, hstack([sidebar, vstack([chart, table])]), footer])
            .build()
            .into()
    })
    .run();
```

When `title` changes, `build_sidebar`, `build_chart`, `build_table`, and `build_footer` all re-run needlessly. The scene cache prevents redundant *rendering*, but the View objects are still allocated and the build functions still execute.

### 2.2 Why Partial Tree Update Is Not Optional

Consider an OS shell built with lumina-ui:

```
Shell (parent build closure)
├─ Taskbar
│  ├─ AppLauncher         ← reads launcher_open signal
│  ├─ WorkspaceSwitcher   ← reads workspace signal
│  ├─ SystemTray          ← reads battery, wifi, bluetooth signals
│  └─ Clock               ← reads time signal (ticks every second)
├─ WindowManager          ← reads window_list, focused_window signals
│  ├─ Window[0..N]        ← each reads its own position, size, title signals
│  └─ ...
├─ NotificationCenter     ← reads notifications signal
├─ ControlCenter          ← reads volume, brightness, dnd signals
└─ LockScreen             ← reads lock_state signal
```

The clock ticks every second. Without partial tree update:

1. Clock's signal changes → parent build closure re-runs
2. Parent iterates over all windows to construct Component wrappers → O(N) where N = open windows
3. Parent evaluates all conditionals (is launcher open? is notification center visible?)
4. Each Component checks its dirty flag → O(1) per component, but there are dozens
5. `set_root()` processes the full view tree (even if most of it is cached)
6. Total cost per clock tick: O(total components) instead of O(1)

At 20 open windows with window chrome, system tray with 8 indicators, and 5 notification cards visible, the parent build alone touches ~40 Component wrappers every second *because the clock ticked*. These subsystems share no state. The coupling is purely architectural.

**With partial tree update:** The clock's Effect fires → rebuilds only the clock's subtree → patches it into the ViewTree at the clock's key → scene cache regenerates one fragment → compositor renders one changed region. The window manager, notification center, and everything else are untouched. Cost: O(1).

This isn't a performance optimization on top of a correct architecture. It's the *correct architecture* for independent subsystems. Without it, every component is coupled to every other component through the parent build closure. That's the wrong primitive for an OS shell, an IDE, or any application where subsystems update at different frequencies.

### 2.3 Design: Components with Independent Update

#### Rejected Approaches

**Automatic fine-grained Effects:** Automatically split the build closure into per-subtree Effects based on signal access patterns (like SolidJS does with JSX transformation). This requires runtime tracking of "which View am I currently building," which is fragile in Rust — closures, helper functions, and conditionals make the build-time call graph unpredictable. SolidJS relies on compile-time JSX transformation that Rust doesn't have. The result would be surprising, hard to debug, and brittle under refactoring.

**Full retained widget tree with diffing:** Replace the "fresh Views each frame" model with a persistent widget tree that diffs against new output (Flutter's Element tree, React's virtual DOM). This introduces key-based reconciliation, lifecycle management, and state persistence outside build scope — a fundamental architectural change to lumina-ui. Components with partial tree update achieve the same performance characteristics for the targeted use case (independent subsystems) without requiring the entire framework to change. A retained tree may still be the right long-term direction, but it's a separate, larger project that Components compose with rather than replace.

#### Data Model

```rust
// In lumina-ui, not lumina (this is a framework concern, not a compositor concern)

/// A Component isolates a subtree behind its own reactive Effect.
/// When the Component's dependencies change, only its subtree rebuilds
/// and patches into the ViewTree — the parent build does not re-run.
struct ComponentState {
    /// Stable key for identity and ViewTree patching
    key: Cow<'static, str>,
    /// The last-built view from this component
    cached_view: RefCell<Option<View>>,
    /// The Effect tracking this component's signal dependencies
    effect: RefCell<Option<Effect>>,
    /// Whether the component needs to rebuild
    dirty: Cell<bool>,
    /// Whether this component's dirty flag should trigger a
    /// partial tree update (true) or a full parent rebuild (false).
    /// Set to true once the component has been installed in the ViewTree
    /// at least once (first build always goes through the parent).
    installed: Cell<bool>,
}
```

#### API

```rust
/// Create a component with isolated rebuild scope.
///
/// The build function runs inside its own Effect. When signals read
/// by `build_fn` change, only this component's subtree rebuilds and
/// is patched into the ViewTree. The parent build does not re-run.
///
/// The key must be unique among siblings. It provides stable identity
/// for scene caching, layout reuse, interaction state, and tree patching.
pub fn component<F>(key: impl Into<Cow<'static, str>>, build_fn: F) -> View
where
    F: Fn() -> View + 'static,
```

#### User API

```rust
lumina_ui::app("Dashboard")
    .build(move |cx| {
        let header = component("header", {
            let title = title.clone();
            move || build_header(&title.get())
        });
        let sidebar = component("sidebar", {
            let nav = nav_state.clone();
            move || build_sidebar(&nav.get())
        });
        let chart = component("chart", {
            let data = chart_data.clone();
            move || build_chart(&data.get())
        });
        let table = component("table", {
            let data = table_data.clone();
            move || build_table(&data.get())
        });
        let footer = build_footer();

        vstack([header, hstack([sidebar, vstack([chart, table])]), footer])
            .build()
            .into()
    })
    .run();
```

When `chart_data` changes, only the chart component rebuilds. The parent closure does not re-run. The header, sidebar, table, and footer are untouched.

#### Lifecycle

> **Implementation note:** The lifecycle below reflects the landed design. It differs from the plan's original sketch in two places:
>
> 1. **No cached-View fast path on parent rebuild.** `View` is not `Clone` (it holds `Box<dyn Fn>` handlers and `Box<dyn Any>` user data), so a "return the previous View directly" path is not expressible. Instead, every parent rebuild drops the prior `Effect` and creates a fresh one, which runs `build_fn` once synchronously under its own tracking scope. The extra closure invocation per component per parent rebuild is the cost; parent rebuilds are rare by design, so this is acceptable.
> 2. **The Effect *does* re-run `build_fn` on signal changes.** It has to, because lumina's reactive runtime re-subscribes by re-reading signals inside the Effect's callback. The Effect stashes the new `View` in the component's `pending_view` slot; the frame loop takes it via `take_pending_view` and calls `patch_subtree`. The app runner never calls `build_fn` itself.
>
> Tracking isolation for the nested Effect is automatic: `EffectInner::run` saves and restores `CURRENT_EFFECT`, so signals read inside the component's Effect register only on the inner effect, never on the parent's.

**Call to `component(key, build_fn)` (initial build or parent rebuild):**
1. Construct a fresh `Effect` whose callback runs `build_fn()` under a RAII widget-key scope, stashes the resulting `View` in the component's `pending_view` slot, and (on non-first runs) flips the dirty bit + requests a redraw.
2. `Effect::new` runs the callback once synchronously under the new effect's tracking scope. This populates `pending_view` with the initial `View`.
3. Insert a new `ComponentState` into the thread-local registry keyed by the component key, replacing (and dropping) any prior state for the same key. Dropping the prior state drops its `Effect`, releasing all of its signal subscriptions.
4. Take the stashed `View` from `pending_view` and return it with the component's stable key applied.

**After each `set_root()` (`sync_with_tree`):**
1. For every entry in the registry, check whether its key is present in the new tree via `ViewTree::id_for_key` (a plain HashMap lookup — `view_by_key` is not used here because bounds aren't computed yet).
2. Entries whose keys are present are marked `installed = true`.
3. Entries whose keys are absent are dropped, which drops their `Effect`s and releases all subscriptions.

**Component signal changes (steady state):**
1. Signal fires the component's `Effect`.
2. The callback runs `build_fn()` under the component's widget-key scope, stashes the new `View` in `pending_view`, flips `dirty = true`, and calls the installed redraw requester.
3. On the next `RedrawRequested`, the app runner drains `take_dirty()`:
   - For each dirty installed component, it takes the stashed `View` and calls `tree.patch_subtree(key, new_view)`.
   - Scene cache invalidation and Taffy reuse flow from `patch_subtree` (Phase 2).
   - The main layout pass that follows picks up any size changes.

**Component signal changes before installation:**
- If a signal fires before the component has been observed in the tree (e.g. set from within the parent build closure), `take_dirty` gates on `installed` and returns an empty list. The most recent `View` stays in `pending_view` and is picked up on the first frame after the component is marked installed.

**Parent signal changes:**
1. Parent's build `Effect` fires → full build closure re-runs.
2. Each `component(key, build_fn)` call drops the prior `ComponentState` for that key (dropping its `Effect`) and creates a fresh one. The fresh Effect runs `build_fn` once under its own tracking scope and stashes a new `View`.
3. `component()` returns that `View` (with the component key applied). The parent's tree is built normally around it.
4. `set_root` installs the complete tree. `sync_with_tree` marks all present components as installed again.
5. Any partial updates queued from the component's previous Effect are superseded by the full rebuild.

**Component removed (parent restructures):**
1. After `set_root()`, `sync_with_tree` drops registry entries whose keys are no longer present.
2. Dropping a `ComponentState` drops its `Effect`, which releases all signal subscriptions.
3. Scene cache entries for their keys are evicted via `patch_subtree`/`set_root` on the lumina side.

#### Performance deviation from the plan's original design

The plan originally specified an O(dirty) fast path on parent rebuilds:

> **Parent signal changes:**
> 2. Component calls check their dirty flags:
>    - Clean → return cached View (O(1), no closure execution)
>    - Dirty → re-run build closure, return fresh View

This is unreachable in the Rust type system: `View` holds `Box<dyn Fn>` handlers and `Box<dyn Any>` user data and is therefore not `Clone`. Each call to `set_root` consumes the View, so "return the same View you returned last time" cannot be expressed. The implemented design drops the prior `Effect` and creates a fresh one on every parent rebuild, which runs `build_fn` exactly once per component per parent rebuild.

**Concrete impact.** For an app with N components where each `build_fn` averages T microseconds:

| Scenario | Plan's design | Implementation |
|---|---|---|
| Parent rebuild with 1 dirty component | T + (N−1)·1μs | N · T |
| Signal-driven partial update (1 component) | O(component size) | O(component size) |
| Component creation / removal | O(dropped subscriptions) | O(dropped subscriptions) |

Worked example: 20 components, 20 μs average `build_fn` → plan's design = ~39 μs per parent rebuild, implementation = ~400 μs per parent rebuild. A 10× gap on the parent-rebuild path only.

**Why this is acceptable in practice.** The signal-driven partial update path — the primary value of the component primitive — is identical in both designs. Parent rebuilds are intended to be rare (theme changes, window resizes, major state transitions), and the common case is the steady state where only one or a few components' signals are firing. If a concrete app observes parent-rebuild frequency high enough to matter, the correct fix is structural: hoist the frequently-changing state into its own component, converting the O(total) parent rebuild into an O(1) partial patch. The primitive gives users the escape hatch.

**Paths that would recover the plan's O(dirty) profile**, both out of scope:

1. **Make `View` cloneable.** Wrap handlers in `Arc<dyn Fn>` and user data in `Arc<dyn Any>`. Moderate ergonomic and semantic change across the lumina API surface; handlers would become shareable across tree copies, which is fine for `Fn` but changes mental model.
2. **Add a placeholder-view splice primitive.** Teach `ViewTree::set_root` to recognize a special "inherit child from previous root at key X" marker and splice in the existing subtree. Requires new ViewTree machinery and careful interaction with Taffy reuse + scene cache.

Neither should be pursued without evidence that real apps are bottlenecked on parent rebuilds. Phase 4's OS-shell benchmark will provide that evidence if it exists.

#### ViewTree.patch_subtree (lumina side)

This is the key primitive that makes independent component updates possible. It must:

1. **Find the keyed subtree root** in the current ViewTree
2. **Replace the View subtree** at that location with the new one
3. **Run auto-key assignment** on the new subtree only
4. **Diff Taffy nodes** for the replaced subtree (reuse unchanged nodes, update changed ones)
5. **Recompute layout** — but only from the patched node upward if its size constraints changed, or not at all if the new subtree has identical layout properties
6. **Invalidate scene cache** for the patched key and its descendants
7. **Preserve interaction state** — hover, focus, pressed, animations keyed by stable strings persist automatically (they live in InteractionContext, not the ViewTree)

```rust
impl ViewTree {
    /// Replace the subtree rooted at `key` with a new View.
    ///
    /// Only the affected subtree is processed. The rest of the tree
    /// (Taffy nodes, scene cache, interaction state) is untouched.
    ///
    /// Returns `Ok(true)` if layout changed (caller should recompute),
    /// `Ok(false)` if only visual properties changed (scene cache
    /// invalidation is sufficient), or `Err` if the key doesn't exist.
    pub fn patch_subtree(
        &mut self,
        key: &str,
        new_view: View,
    ) -> Result<bool, ViewTreeError> {
        // 1. Find the parent View that contains the keyed child
        // 2. Replace the child
        // 3. Auto-key the new subtree
        // 4. Diff Taffy nodes for the subtree (reuse via persistent_nodes)
        // 5. Compare layout hash: if unchanged, skip layout solve
        // 6. Invalidate scene cache for key + descendants
        // 7. Update key_to_id for new/changed keys in subtree
    }
}
```

**Layout propagation rules:**
- If the new subtree's root has the same layout style hash as the old one, AND the same number of children with the same layout hashes → no layout recomputation needed. Only scene cache is invalidated.
- If layout properties changed → mark the patched node's Taffy node dirty, propagate up to root, call `compute_layout()`. Taffy's internal caching means only the dirty path is re-solved.
- If the subtree's *size* didn't change (layout solved but dimensions are identical) → no ancestor invalidation needed.

#### The Two Update Paths

After this design, there are exactly two paths through the frame:

**Path A: Full rebuild** (parent signal changed)
```
Parent Effect fires
  → build closure re-runs (Components return cached Views)
  → set_root() processes full tree
  → Taffy reuse for unchanged nodes
  → Scene cache for unchanged fragments
  → Compositor renders
```

**Path B: Partial update** (component signal changed, parent stable)
```
Component Effect fires
  → component build_fn re-runs (only this component)
  → patch_subtree() replaces one subtree
  → Taffy diff for replaced subtree only
  → Scene cache invalidated for component key only
  → Compositor renders changed region only
```

Path B is O(component size), completely independent of total tree size.

> **Implementation note (Phase 4d, corrected 2026-04-10):** validated by the §4d benchmark. After the lumina-side fixes (`view_paths`, `persistent_nodes` in-place, orphan set subtraction, animation counter) and the bench methodology correction, `partial_update/clock` measures 2–4 µs at any tree size (4/16/64 windows). See "§4d Benchmark Findings" below for the full numbers.

#### Nested Components

Components can nest. When an inner component's signal changes:
- Only the inner component patches (the outer component is not involved)
- The parent component's cached View contains a placeholder for the inner component
- `patch_subtree` operates on the ViewTree directly, bypassing all ancestor Components

When an outer component's signal changes:
- The outer component's build_fn re-runs
- Inner components within it check their dirty flags (cached if clean)
- The outer component's subtree is patched as a whole
- Inner components that were cache-hit retain their ViewTree state

### 2.4 Integration with Part 1 (Automatic Scene Caching)

Components and automatic scene caching compose naturally:

1. **Component patches only its subtree** → only that subtree's Views are new
2. **Auto-keying assigns keys to all views** → all views have cache entries
3. **Scene cache invalidated for patched component only** → rest of tree is cache-hit
4. **Taffy reuse for unpatched components** → no layout work outside the patch

The pipeline for a component update:
```
Component signal changes
  ↓
Component build_fn re-runs (O(component size))
  ↓
ViewTree.patch_subtree() — Taffy diff for subtree only
  ↓
Scene generation — cache miss for patched subtree, cache hit for everything else
  ↓
Compositor — render only changed content
```

Each layer is scoped to the changed component:
- **Component isolation** eliminates parent build execution (~100s of μs saved)
- **patch_subtree** eliminates full tree Taffy walk (~10s of μs per unrelated node)
- **Scene caching** eliminates quad generation for untouched views (~1-5 μs per view)
- **Content layer RTT** eliminates GPU rendering for unchanged scroll containers

For an OS shell with 1000 views and a clock that ticks every second, the per-tick cost is O(clock subtree) ≈ O(1 view), not O(1000 views). *(Validated by the §4d benchmark: `partial_update/clock` measures 2–4 µs at 291–3771 views. See "§4d Benchmark Findings" below.)*

### 2.5 App Runner Integration

The app runner (lumina-ui `AppRunner`) needs to handle both update paths:

```rust
// In the RedrawRequested handler:

// Check for partial component updates first
let dirty_components = ComponentRegistry::take_dirty();
if !dirty_components.is_empty() {
    for key in &dirty_components {
        let new_view = ComponentRegistry::rebuild(key);
        let layout_changed = tree.patch_subtree(key, new_view)?;
        if layout_changed {
            renderer.layout_view_tree(tree, w, h);
        }
    }
}

// Then check for full rebuilds (parent signal changed)
if needs_rebuild.get() {
    self.apply_pending_view();
    renderer.layout_view_tree(tree, w, h);
}
```

**Ordering matters:** Partial updates run first. If a full rebuild is also pending (parent signal changed in the same frame), it runs after and supersedes the partial updates (since `set_root` replaces the entire tree). This is correct — the full rebuild will pick up the component's changes via the dirty flag mechanism.

**Frame request:** When a component's Effect fires, it must also request a redraw (call `window.request_redraw()`). The activity tracker should treat component dirty events the same as signal-driven rebuilds.

### 2.6 Implementation Steps

#### Phase A: Component Primitive (lumina-ui)

1. **Define `ComponentState` and `ComponentRegistry` (thread-local).** Registry maps component keys to state. Provides `take_dirty()` to drain dirty components. Tracks `installed` flag per component.

2. **Implement `component()` function.** First call creates state + Effect. Subsequent calls check dirty flag and return cached or fresh View. Effect notification sets dirty flag and requests redraw.

3. **Handle component lifecycle.** After each `set_root()`, mark installed components. After each rebuild, remove stale entries (keys not present in tree). Drop Effects for removed components.

4. **Test: independent rebuild.** Two components reading different signals. Change signal A → verify only component A's build function runs. Change signal B → verify only component B's build function runs.

5. **Test: parent + component interaction.** Parent reads signal P, component reads signal C. Change P → verify parent rebuilds, component returns cached view. Change C → verify component rebuilds without parent re-execution.

6. **Test: nested components.** Inner component changes → outer component untouched. Outer component changes → inner component returns cached.

#### Phase B: Partial Tree Update (lumina)

1. **Add `patch_subtree(key, view)` to ViewTree.** Find keyed subtree, replace View, run auto-key assignment on new subtree, diff Taffy nodes for the subtree, invalidate scene cache for key + descendants, update `key_to_id` for changed keys.

2. **Add layout change detection.** Compare layout-affecting style hash before and after patch. Return `Ok(true)` if layout solve needed, `Ok(false)` if only visual change.

3. **Test: patch correctness.** Patch a keyed subtree, verify Taffy nodes are correctly updated, layout is correct, scene cache is invalidated, interaction state persists.

4. **Test: layout propagation.** Patch a subtree that changes size → verify ancestor layout updates. Patch a subtree that only changes color → verify no layout recomputation.

5. **Test: scene cache interaction.** After patch, verify only the patched subtree's scene fragments are regenerated. Verify siblings and ancestors are cache-hit.

#### Phase C: App Runner Integration (lumina-ui)

1. **Wire `ComponentRegistry::take_dirty()` into the frame loop.** Process partial updates before full rebuilds.

2. **Wire component dirty events to `window.request_redraw()`.** Ensure the event loop wakes when a component's signal changes.

3. **Handle same-frame full + partial updates.** Full rebuild supersedes partial updates.

4. **Benchmark: OS shell simulation.** 1000-view tree, clock ticking every second, 20 window components, 5 panel components. Measure per-tick cost. Target: <50 μs for isolated component update regardless of total tree size.

---

## Part 3: Implementation Order

```
Phase 1: Automatic Scene Caching (Part 1)              ✅ COMPLETE
  ├── 1a: Universal auto-keying                     ✅ done
  ├── 1b: Simplify visual hash computation           ✅ done
  ├── 1c: Extend Taffy reuse to all views            ✅ done
  └── 1d: Benchmark + memory validation              ✅ done

Phase 2: Partial Tree Update (Part 2, Phase B — lumina)  ✅ COMPLETE
  ├── 2a: ViewTree.patch_subtree()                   ✅ done
  ├── 2b: Layout change detection + propagation      ✅ done
  ├── 2c: Scene cache interaction                    ✅ done
  └── 2d: Tests (patch correctness, layout, caching) ✅ done (7 tests)

Phase 3: Component Primitive (Part 2, Phase A — lumina-ui)   ✅ COMPLETE
  ├── 3a: ComponentState + ComponentRegistry         ✅ done
  ├── 3b: component() function                       ✅ done
  ├── 3c: Lifecycle cleanup (Effect drop, stale keys)✅ done
  ├── 3d: Widget-key scoping (per-component RAII)    ✅ done (added during implementation)
  └── 3e: Tests (independent rebuild, nested, mixed) ✅ done (20 tests)

Phase 4: App Runner Integration (Part 2, Phase C — lumina-ui)
  ├── 4a: Wire ComponentRegistry into frame loop     ✅ done (shipped with Phase 3)
  ├── 4b: Redraw request on component dirty          ✅ done (shipped with Phase 3)
  ├── 4c: Same-frame full + partial ordering         ✅ done (shipped with Phase 3)
  └── 4d: OS shell benchmark                          ✅ done — harness shipped + <50µs target met
                                                        for clock-sized components (2–4 µs); window
                                                        (67–71 µs) is O(component), not O(tree)

Phase 5: Adoption (lumina-ui + lumina-builder)                ✅ COMPLETE
  ├── 5a: examples/component_clock.rs                ✅ done — smoke test that ships with the primitive
  ├── 5b: lumina-ui devtools dogfood                 ✗ rejected — see §5b note (architectural mismatch)
  ├── 5c: lumina-builder screen-level wrapping       ✅ done — NavigationStack + StandardResolver + App Shell chrome `component("shell.<name>", ...)`
  ├── 5d: lumina-builder repeater wrapping           ✅ done — `component("<screen>.<item>.<key>", ...)` (keyed, unkeyed `{idx}`, multi-child, nested, responsive, overlays)
  └── 5e: lumina-builder benchmark                   ✅ done — `exported_granular_rebuild_runtime_and_benchmark` (19.7 µs @ 5 rows → 35.2 µs @ 50 rows, 0 root/screen/shell rebuilds)
```

**Why Phase 2 before Phase 3:** `patch_subtree` is a lumina primitive with no lumina-ui dependency. It can be built and tested in isolation against ViewTree directly. The Component primitive in lumina-ui *consumes* `patch_subtree` — building it first means the Component implementation is straightforward wiring rather than co-developing two systems.

Phase 1 is independently valuable and ships alone. Every existing lumina-ui app gets faster without code changes.

Phases 2–4 are a single coherent feature (component isolation with independent update) split across the lumina/lumina-ui boundary. They should be designed together and shipped together.

---

## Adoption

Phases 1–3 shipped the machinery for granular rebuild end to end — universal auto-keying, `ViewTree::patch_subtree`, per-component `Effect` isolation, widget-key scoping, and the app-runner frame-loop wiring. None of it does anything user-visible yet. The primitive is infrastructure waiting for consumers.

### The adoption gap

- **lumina-ui** has exactly one `component()` callsite — `examples/component_clock.rs` (the §5a smoke test). The devtools panels (inspector, profiler) do *not* build under the host app's build `Effect` at all: each manages its own `ViewTree` as an overlay and is rebuilt imperatively from `update()` every frame. They are not natural consumers of `component()` (see §5b). The primitive is exercised by the demo but nothing real in-repo consumes it.
- **lumina-builder** never emits `component()` from its code generator. §1.5 of the builder plan generates per-screen `{name}_view(state: &AppState) -> View` functions called directly from a top-level dispatch closure; every signal read anywhere in the active screen registers on the outer app `Effect`. The clock pathology from §2.2 of this plan is the default behavior of every builder-exported app today.

### Relationship to Phase 4

Phase 4d (the OS shell benchmark) is fully self-contained: it builds its own test subject (`examples/component_os_shell.rs`), runs its own harness, and does not depend on the visual `ProfilerPanel` for measurement (the panel is an interactive debugging UI, not a benchmarking tool). Nothing in Phase 5 blocks Phase 4d.

**5c + 5d + 5e (lumina-builder adoption + benchmark)** is cross-repo adoption work that stands on its own. It's listed here as Phase 5e rather than Phase 4e because the exporter changes live in a different repo and the benchmark measures a different question (does real exported output benefit?). This genuinely follows adoption because the test subject — a builder-exported app — doesn't have a meaningful form until the exporter emits components.

### 5a. `examples/component_clock.rs` (smoke test) ✅ shipped

Two-panel layout: a static description on the left, a `Signal<f32>` advanced by 0.1 every 100 ms via `on_interval` inside `component("clock", ...)` on the right. The clock panel displays the current time plus two on-screen counters — `parent builds` and `clock builds` — so the cache-hit ratio is visible without a separate profiler trace. In the steady state `parent builds` stays at 1 while `clock builds` increments once per tick.

This is the "does the primitive actually work end to end" smoke test that ships with the public API. It is not Phase 4d's benchmark subject — Phase 4d owns `examples/component_os_shell.rs`, which is the realistic topology. The clock example is the minimal demo for documentation purposes and for developers reading the lumina-ui prelude who want to see one working call site.

**Implementation notes worth preserving:**
- Uses `on_interval` rather than `on_tick`. `on_tick` only fires while the event loop is already awake for some other reason; a clock built on it would freeze as soon as no other activity is keeping the loop alive. `on_interval` schedules a `ControlFlow::WaitUntil` from `about_to_wait` so the runner sleeps exactly long enough for the next deadline and wakes itself to fire the callback. Validating this primitive was a side benefit of building the demo.
- The build counters are `Rc<Cell<u32>>`, not `Signal<u32>`. Reading a `Signal` inside the parent build closure would register a dependency and force a full rebuild on every tick — defeating the entire point of the demo. The counters are display-only state, deliberately outside the reactive graph.
- The parent build closure deliberately reads no ticking signals at all. Anything that pulls `time` into the parent's tracking scope would silently break the "parent builds: 1" invariant.

### 5b. lumina-ui devtools dogfood ✗ rejected

The original §5b proposed wrapping the inspector's property panel body in `component("inspector.properties", ...)` and the profiler's timeline bar in `component("profiler.timeline", ...)`. After auditing the actual panel implementations (`src/tools/inspector_panel.rs`, `src/tools/profiler_panel.rs`), this is not feasible without first restructuring either the panels or the component primitive itself.

**Architectural mismatch.** The original §5b assumed both panels are built inside the host app's `.build(|cx| ...)` closure, where `component()` would naturally compose with the build `Effect`. They are not. Each panel:

1. Owns its own `ViewTree` as an overlay on the host tree (`OVERLAY_KEY = "__inspector_panel"` / `"__profiler_panel"`).
2. Is updated imperatively by the runner via `panel.update(tree, ...)` once per frame, *after* the host build/rebuild has completed (`src/app.rs:1535`, `src/app.rs:1542`).
3. Rebuilds its overlay every frame inside `update()` and applies via `overlay_tree.set_root(...)` on its own tree. There is no `Effect` tracking signal dependencies for the overlay build at all.

**Why dropping `component()` into `build_overlay_view()` would silently break.** The component primitive's dirty queue is drained by the app runner against the host `view_tree` only (`src/app.rs:1518`). If `component("inspector.properties", ...)` were called inside `build_overlay_view()`, the component would register in the global registry, the effect would fire on signal changes, dirty would surface, and the runner would call `tree.patch_subtree("inspector.properties", view)` on the *host* tree — which doesn't contain that key, because it lives in the inspector's separate overlay tree. Result: `KeyNotFound` logged every selection change, and the overlay tree (which actually owns the key) is never patched. There is also no parent build `Effect` for the overlay build to be tracking-isolated *from*.

**Paths that would have unblocked this**, all out of scope:

1. *Make the component primitive tree-aware.* Components would register an owning `ViewTree`; the runner would dispatch each dirty key to its registered tree. Smallest change to the panels but largest change to the most load-bearing primitive in lumina-ui — and adds a tree-identity concept for the benefit of two callers.
2. *Move the panels into the host build closure.* They would become normal user-space widgets composed into the user's tree, and `component()` would compose naturally. Would require solving the self-inspection problem the overlay-tree architecture was built to avoid.
3. *Reinvent the component primitive locally inside each panel.* A panel-private effect + dirty list + per-overlay-tree `patch_subtree`. Functionally equivalent to (1) but duplicated for two callers.

None of these is justified by the §5b goal. The devtools panels are not the highest-leverage adoption sites — the lumina-builder exporter changes (§5c–5e) are, because they affect every app exported by the builder. The devtools panels affect only developers debugging their own apps, and they have no bearing on the §4d benchmark, which uses its own harness rather than the visual `ProfilerPanel`.

### 5c. lumina-builder: screen-level & App Shell chrome isolation ✅ shipped

*Implementation note (2026-12-23):* By the time §5c was implemented, `lumina-builder` had already migrated `view()` from a raw `match state.screen.get()` to `NavigationStack::new(&state.nav).destination(...)`, and `NavigationStack::build_screen` already wraps every active route screen in `component("nav-entry-{id}", ...)`. Double-wrapping `destination(...)`'s return value in `component("screen.<name>", ...)` is actively harmful: when `clip_to_bounds == false` (non-shell apps), `NavigationStack` attaches `Role::Navigation`/back-swipe directly to the returned view and `component("nav-entry-{id}", ...)` overwrites the root key, causing `sync_components` to immediately evict `"screen.<name>"` and drop its `Effect`; during animated transitions, `NavigationStack::snapshot_builder` also calls `destination(...)` a second time and would collide on `"screen.<name>"`. Similarly, `StandardResolver::resolve_presentation_entry` already isolates overlay screens inside their own `Effect` and overlay `ViewTree`.

The remaining screen-level gap was **App Shell chrome** (`app_shell_view(state, outlet)`): reactive non-outlet siblings along the `RouteOutlet` spine (sidebars, navigation bars, status bars) ran directly in `pub fn view(state)`. The exporter now wraps each reactive non-outlet shell chrome subtree in `component("shell.<name>", { let state = state.clone(); move || ... })` (leaving static `Spacer`/`Divider`/stateless chrome unwrapped and emitting `let theme = ThemeContext::current_theme();` inside the closure when needed), so live indicators or controls in shell chrome patch in place without rebuilding `NavigationStack` or the active screen.

### 5d. lumina-builder: wrap repeater items in components ✅ shipped

*Implementation note (2026-12-23):* Every repeater lowered outside a reusable `ComponentDef` (route screens, App Shells, and overlays, including responsive repeater containers) now wraps each template child in `component(...)`:

- **Key format & uniqueness:** `<screen_slug>.<item_var>.<key>` when `RepeaterBinding::key` is set (deduplicated per screen if multiple repeaters share `item_var`, e.g. `main.item.` / `main.item2.`), `<screen_slug>.<item_var>.{idx}` (with bare ident inlined for `clippy::uninlined_format_args` and collision-free `idx`/`idx2` naming) when `key` is `None`, `-<child_idx>` suffixes for multi-child `flat_map` templates, and composed outer+inner segments (`main.group.{}.entry.{}`) for nested repeaters.
- **Minimal captures & zero extra cloning:** Single-child `Signal<Vec<Item>>` repeaters use `.get().into_iter()` so `item` moves into `move ||` without a second per-item clone; multi-child and custom-iterable repeaters use `.iter()` and clone `item` only in children that reference it. `let state = state.clone();` and outer repeater items are cloned only when referenced (with `state_is_owned` forwarding `&state` to `ComponentInstance` callees, custom slots, and `constructor_args`), and `let theme = ThemeContext::current_theme();` is emitted inside the component closure rather than the outer screen function.
- **Reusable `ComponentDef` bodies** retain plain `.key(...)` iteration because multiple instances on one screen could collide on global registry keys and may capture borrowed `&str` props.

### 5e. lumina-builder benchmark ✅ shipped

`lumina-builder::export::tests::exported_granular_rebuild_runtime_and_benchmark` exports a real App Shell + `LiveClock` status slot + `Tasks` screen (`Checkbox` + 50-row `Toggle` repeater) via `export::generate` + `write_to_dir`, compiles the untouched generated `src/ui.rs` with `RUSTFLAGS="-D warnings"` in release mode, and drives `ui::view(&state)` through a real `ViewTree`, `Effect`, `sync_components`, and `process_partial_updates`:

- **Repeater row mutation (100 iterations):** `5 rows` median = **19.7 µs**, `50 rows` median = **35.2 µs** (`1.79×` over a `10×` list increase, well under the `50 µs` target); **0** root `view()` rebuilds, **0** screen rebuilds, **0** shell clock rebuilds, **1** partial patch (`tasks.param.p{mid}`) per mutation.
- **App Shell live clock tick:** **1** partial patch (`shell.status_bar`), **0** root rebuilds, **0** screen rebuilds.
- **Screen-level `UiState` change:** **1** partial patch (`nav-entry-0`), **0** root rebuilds, **0** shell chrome rebuilds.

### What's intentionally out of scope

- **Per-widget "reactive boundary" inspector toggles.** The builder's aesthetic is that structural boundaries map to structural features. Screens and repeaters are already structural. Exposing a general-purpose "mark as reactive boundary" toggle on every widget introduces a user-facing concept that requires judgment (when do I use it? what are the tradeoffs?) and encourages ad-hoc performance tuning at design time. If a specific exported app benchmarks poorly at a specific non-structural widget, extend the exporter's rules — don't push the decision onto users.
- **Static analysis of signal/binding graphs to predict rebuild patterns.** The builder sees property bindings, not signal identities. It cannot tell at design time which signals will fire frequently. Static "thundering herd" lints would necessarily overreach or underreach. Runtime profiling (lumina-builder's Phase 5 Live Connect, deferred) is where leftover pathologies get surfaced as *observed* rebuild counts, not predicted ones.
- **Widget-level `component()` wrapping inside lumina-ui's widgets.** Widgets are individual views with their own interaction state; they are not independent rebuild scopes. A slider does not own a signal that fires independently of its parent. `component()` is an application-level primitive, not a widget-composition primitive.

---

## §4d Benchmark Findings (2026-04-09, corrected 2026-04-10)

### Final results

After the full fix cycle — `view_paths` index (`dbdad27`), `find_view_recursive` retirement (`685b885`), persistent_nodes / orphan / animation counter cleanup (`c0a7aa4`), and bench methodology fix (lumina-ui `3440590`) — the partial-update path is **genuinely O(component size)** and independent of total tree size:

| Bench                                | 4 win    | 16 win   | 64 win   | growth 4→64 |
|--------------------------------------|----------|----------|----------|-------------|
| `partial_update/clock` (~4 v)        | 2.4 µs   | 2.8 µs   | 4.1 µs   | 1.7×        |
| `partial_update/window` (~58 v)      | 67 µs    | 67 µs    | 71 µs    | 1.06×       |
| `full_rebuild` (parent + set_root)   | 308 µs   | 1043 µs  | 5087 µs  | 17×         |

*(Release build, M-series Mac, criterion median over 100 samples per cell.)*

The §4d target (<50 µs for an isolated component update regardless of tree size) is met comfortably for clock-sized components (2–4 µs, 12–20× headroom) and slightly missed for window-sized components (67–71 µs, ~1.4× over). The window cost is dominated by legitimate per-component-view patch work (~1.1 µs per view in the patched subtree), not by any tree-wide operation.

### What went wrong along the way

The initial §4d benchmark showed `partial_update/clock/64` at **508 µs** — more than 10× the target. This was attributed to O(tree) DFS walks in `patch_subtree`, which led to the `view_paths` index, the `persistent_nodes` in-place mutation, and the other lumina-side fixes. Those were all correct and useful, but the dominant cost (~270 µs of the 508 µs at 64 windows) turned out to be a **benchmark methodology artifact**, not a real production cost.

**The artifact:** `ViewTree::new` populates the scene cache's `dirty_keys` with every keyed view in the tree (correct — everything is "new" relative to no prior cached state). In production, the renderer's `generate_clipped_scene` clears `dirty_keys` at the end of every frame. The bench never calls render, so `dirty_keys` accumulated ~3771 stale entries and `propagate_rebuild_dirty` walked them all on every subsequent patch — O(total tree) per call that only exists in the headless harness.

Phase-level instrumentation confirmed this: with the stale `dirty_keys`, phase `11d_propagate_dirty` consumed 271 µs at 64 windows (99.4% of the total). With a per-iteration `clear_scene_cache_dirty` call (mirroring what production does), the same phase dropped to 0.3 µs.

**Lesson:** headless benchmarks that skip the render path must mirror the per-frame housekeeping that the render path performs. The fix was a new permanent lumina API (`ViewTree::clear_scene_cache_dirty`, commit `ca9d86f`) that wraps the same `scene_cache.clear_dirty()` the renderer calls. The bench now calls it after every iteration.

### What the lumina fixes actually delivered

The O(tree) operations that the lumina fixes addressed *were real* — they just weren't the dominant cost in the broken bench, so their impact was invisible until the methodology artifact was removed. With the artifact gone:

| Fix | What it removed | Approximate saving at clock/64 |
|---|---|---|
| `view_paths` (`dbdad27`) | 9 DFS walks per patch | ~20–30 µs (cheap, heavily optimized by compiler) |
| `persistent_nodes` in-place (`c0a7aa4`) | Full-map clone per patch | ~150 µs |
| Orphan set subtraction (`c0a7aa4`) | `view_to_node.values().collect()` | ~100 µs |
| Animation counter (`c0a7aa4`) | Full-tree DFS | ~20 µs |
| Bench dirty_keys clear (`3440590`) | Stale `propagate_rebuild_dirty` | ~270 µs |
| **Total** | | ~570 µs → 4.1 µs |

All five were necessary. The first four removed real O(tree) work from `patch_subtree`. The fifth fixed the bench so the measurement was trustworthy.

### Status

- **Harness:** ✅ shipped and **correct** (lumina-ui `benches/component_os_shell.rs`, `examples/component_os_shell.rs`, `src/example_scenes/component_os_shell.rs`).
- **Two public helpers** for headless partial-update driving: `lumina_ui::component::process_partial_updates` and `lumina_ui::component::sync_components`. Plus `lumina::ViewTree::clear_scene_cache_dirty` for headless harnesses that skip the render path.
- **<50 µs target:** ✅ met for clock-sized components (2–4 µs, 12–20× headroom). Window-sized components (67–71 µs) are slightly over but scale constant in tree size — the ~1.1 µs/view is legitimate per-patched-view work, not a tree-wide operation.
- **All lumina fixes shipped:** `view_paths` (`dbdad27`), `find_view_recursive` retirement (`685b885`), `persistent_nodes` / orphans / animation counter (`c0a7aa4`), `clear_scene_cache_dirty` API (`ca9d86f`). No follow-up work needed — the plan's central claim is validated.

---

## Success Criteria

### Phase 1 (Automatic Scene Caching)
- [x] All views receive auto-keys (no `is_interactive()` guard)
- [x] Scene cache hits for unchanged views verified in 377-view benchmark
- [x] Scene generation time — no change: 111µs median (3.6x faster than cold 401µs)
- [x] Scene generation time — single-widget change: 238µs median (1.7x faster than cold)
- [x] Memory overhead: 377 cache entries + 377 key_to_id entries (well within 500KB budget)
- [x] No regression in golden tests
- [x] Auto-key stability verified across structural changes
- [x] `hash_unkeyed_children` removed — each view hashes only its own visual state + children structure
- [x] Taffy node reuse extended to auto-keyed views (removed `!key.starts_with("__")` guards)
- **Note:** Single-widget speedup is 1.7x (not 10-50x) because dirty propagation walks all ancestors to root, requiring O(N) cache lookups for their children. Phase 2's `patch_subtree` will bypass the root-level walk entirely, achieving O(component size) updates.

### Phase 2 (Partial Tree Update)
- [x] `patch_subtree` correctly replaces a keyed subtree without touching siblings
- [x] Taffy nodes for patched subtree are diffed (unchanged nodes reused)
- [x] Layout recomputation skipped when only visual properties change
- [x] Layout propagates correctly when patched subtree changes size
- [x] Scene cache invalidated for patched key + descendants only
- [x] Interaction state (hover, focus, springs) persists across patches (ViewId preserved)
- [x] `key_to_id` map updated correctly for new/changed keys in subtree
- [x] Orphaned Taffy nodes cleaned up after subtree replacement
- [x] User-provided keys preserved on replacement views without explicit `.key()` call

### Phase 3 (Component Primitive)
- [x] `component()` API available in lumina-ui (`lumina_ui::component` + `prelude::component`)
- [x] Independent rebuild verified: changing component A's signal doesn't run component B's build or the parent build (`independent_components_rebuild_independently`)
- [x] Nested components: inner signal change doesn't re-run outer build; outer signal change drops + recreates inner's Effect (`nested_components_isolate_tracking`)
- [x] Component lifecycle cleanup verified: dropped `ComponentState` drops its `Effect`, which releases all subscriptions (`evicted_component_effect_stops_firing`, `re_registering_same_key_drops_prior_effect`)
- [x] Components work correctly when parent also rebuilds in the same frame: partial updates run first in the frame loop, then the full rebuild supersedes via `set_root` (architectural ordering; tested by `end_to_end_patch_subtree_flow`)
- [x] Widget-key scoping: stateful widgets (`slider`, `text_input`, `text_area`, `number_input`) inside a component get keys prefixed with the component key via a RAII `ComponentScopeGuard`. Partial and full rebuild paths produce identical widget keys, so hover/focus/animation state survives `patch_subtree`. (`partial_and_full_rebuild_produce_same_keys`, `widget_keys_inside_component_are_stable_across_partial_rebuild`)
- **Note:** The plan's original "cached component returns View in <1 μs" fast path on parent rebuild is not implemented — `View` is not `Clone` (holds `Box<dyn Fn>` and `Box<dyn Any>`), so the cache-return path is not expressible. Instead, every parent rebuild drops the prior `Effect` and creates a fresh one, running `build_fn` once synchronously. The steady-state signal-change path (the common case) is unaffected: it still patches the subtree independently of the parent.

### Phase 4 (App Runner Integration)
- [x] Partial updates processed before full rebuilds in frame loop (drained from `ComponentRegistry::take_dirty` at the top of `RedrawRequested`, before the `needs_rebuild` branch)
- [x] Component dirty events wake the event loop (`REDRAW_REQUESTER` thread-local installed in `create_build_effect`, pointed at the active window's `request_redraw`)
- [x] Full rebuild supersedes pending partial updates (partial patches hit the current tree; a subsequent full `set_root` replaces it entirely with the fresh parent build, which itself re-runs every `component()` call and produces fresh Effects)
- [x] OS shell benchmark: harness shipped as `examples/component_os_shell.rs` (23 components, ~987 views, independent signals) + `benches/component_os_shell.rs` + scene module shared via `example_scenes`. **<50 µs target met** for clock-sized components (2–4 µs) after the lumina-side fixes + bench methodology correction. Window-sized components (67–71 µs) are slightly over but scale O(component size), not O(tree). See "§4d Benchmark Findings" for the full numbers and the journey.

### Phase 5 (Adoption)
- [x] `examples/component_clock.rs` ships as a minimal smoke test. On-screen `parent builds` / `clock builds` counters make the cache-hit ratio visible without a separate profiler trace; in the steady state `parent builds` stays at 1 while `clock builds` increments once per 100 ms tick (§5a)
- ~~`InspectorPanel` property-panel body wrapped in `component("inspector.properties", ...)`~~ — **rejected**, see §5b note
- ~~`ProfilerPanel` timeline bar wrapped in `component("profiler.timeline", ...)`~~ — **rejected**, see §5b note
- [x] lumina-builder screen-level & App Shell chrome isolation: route screens isolated by `NavigationStack`'s per-entry `component("nav-entry-{id}", ...)`, overlay screens isolated by `StandardResolver`'s per-presentation `Effect`, and reactive App Shell chrome subtrees wrapped in `component("shell.<name>", ...)` (§5c)
- [x] lumina-builder exporter wraps each repeater iteration in `component("<screen>.<item>.<key>", ...)` (falling back to `{idx}` when `RepeaterBinding.key` is `None`, with multi-child `-<n>` suffixes and composed nested repeater keys) (§5d)
- [x] An existing builder-exported app re-exports cleanly after the exporter changes, with stable keys surviving container renames and re-exports (key-stability invariant + `exported_crates_compile_cleanly` / `wasm32`) (§5c + §5d)
- [x] lumina-builder benchmark (`exported_granular_rebuild_runtime_and_benchmark`): real exported crate measured in release mode — 5 rows `19.7 µs` → 50 rows `35.2 µs` (`1.79×`), with 0 root/screen/shell rebuilds on row mutations, 1 partial patch on App Shell `shell.status_bar` clock ticks, and 1 partial patch on screen-level `UiState` mutations (§5e)

---

## Relationship to Existing Performance Plan

This plan intersects with several phases of `PERFORMANCE_UPGRADES_PLAN.md`:

| Existing Phase | Relationship |
|---|---|
| Phase 1 (Incremental Layout) ✅ | **Foundation.** Universal auto-keying extends keyed reuse to all views, amplifying Phase 1's benefit. `patch_subtree` uses Phase 1's persistent node infrastructure for diffing the replaced subtree. |
| Phase 4 (Fine-Grained Dirty Tracking) ✅ | **Extended.** Phase 4 built the scene cache for keyed views. This plan makes it automatic for all views and adds partial invalidation via `patch_subtree`. |
| Phase 7 (Damage-Gated Buffer Uploads) | **Composes.** Component isolation → fewer dirty scene fragments → fewer changed quads → smaller buffer uploads. The tighter the update scope, the more effective damage gating becomes. |
| Phase 24 (Layout Pass Elision) | **Composes.** Universal keying provides the stable identity needed for layout pass elision. `patch_subtree` with layout change detection is a step toward per-subtree layout elision. |

This plan does not duplicate or conflict with existing phases. It fills two gaps:
1. Between "scene caching exists" (Phase 4) and "scene caching works by default"
2. Between "incremental layout exists" (Phase 1) and "independent subsystem updates"

Together, these close the architectural gap between lumina-ui and Flutter/SwiftUI for applications at OS-shell scale.
