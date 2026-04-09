# Automatic Scene Caching & Granular Rebuild Plan

> **Status:** Phases 1–2 complete. Phases 3–4 not started.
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

**First call (during initial build):**
1. Run `build_fn()` → get View
2. Create Effect wrapping `build_fn`, tracking dependencies
3. Store ComponentState in thread-local registry keyed by component key
4. Mark `installed = false` (will be set after first `set_root()`)
5. Return the built View with the component's key applied

**After first `set_root()`:**
1. All ComponentState entries whose keys appear in the ViewTree are marked `installed = true`
2. From this point forward, their Effects trigger partial tree updates instead of full rebuilds

**Component signal changes (steady state):**
1. Signal notifies the Component's Effect
2. Effect sets `dirty = true` on the ComponentState
3. Effect does NOT re-run `build_fn` immediately
4. Effect notifies the app runner that component `key` needs a partial update
5. On next frame, the app runner:
   - Runs `build_fn()` for the dirty component → gets new View subtree
   - Calls `ViewTree::patch_subtree(key, new_view)` → replaces only that subtree
   - Scene cache marks the component's key (and descendants) dirty
   - Compositor renders the changed region

**Parent signal changes:**
1. Parent's Effect fires → full build closure re-runs
2. Component calls check their dirty flags:
   - Clean → return cached View (O(1), no closure execution)
   - Dirty → re-run build closure, return fresh View
3. Full `set_root()` processes the complete tree (Components that returned cached Views get Taffy reuse + scene cache hits)

**Component removed (parent restructures):**
1. After `set_root()`, component keys not present in new tree are detected
2. Their Effects are dropped (no more notifications)
3. Their ComponentState entries are cleaned up
4. Scene cache entries for their keys are evicted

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

For an OS shell with 1000 views and a clock that ticks every second, the per-tick cost is O(clock subtree) ≈ O(1 view), not O(1000 views).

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

Phase 3: Component Primitive (Part 2, Phase A — lumina-ui)
  ├── 3a: ComponentState + ComponentRegistry         ← data model
  ├── 3b: component() function                       ← user API
  ├── 3c: Lifecycle cleanup (Effect drop, stale keys)← correctness
  └── 3d: Tests (independent rebuild, nested, mixed) ← validation

Phase 4: App Runner Integration (Part 2, Phase C — lumina-ui)
  ├── 4a: Wire ComponentRegistry into frame loop     ← partial updates before full rebuilds
  ├── 4b: Redraw request on component dirty          ← wake event loop
  ├── 4c: Same-frame full + partial ordering         ← correctness
  └── 4d: OS shell simulation benchmark              ← validation at scale
```

**Why Phase 2 before Phase 3:** `patch_subtree` is a lumina primitive with no lumina-ui dependency. It can be built and tested in isolation against ViewTree directly. The Component primitive in lumina-ui *consumes* `patch_subtree` — building it first means the Component implementation is straightforward wiring rather than co-developing two systems.

Phase 1 is independently valuable and ships alone. Every existing lumina-ui app gets faster without code changes.

Phases 2–4 are a single coherent feature (component isolation with independent update) split across the lumina/lumina-ui boundary. They should be designed together and shipped together.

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
- [ ] `component()` API available in lumina-ui
- [ ] Independent rebuild verified: changing component A's signal doesn't run component B's build or the parent build
- [ ] Cached component returns View in <1 μs
- [ ] Nested components: inner change doesn't touch outer, outer change caches inner
- [ ] Component lifecycle cleanup verified (no leaked Effects or stale state)
- [ ] Components work correctly when parent also rebuilds in the same frame

### Phase 4 (App Runner Integration)
- [ ] Partial updates processed before full rebuilds in frame loop
- [ ] Component dirty events wake the event loop
- [ ] Full rebuild supersedes pending partial updates
- [ ] OS shell benchmark: 1000-view tree, isolated component update <50 μs regardless of tree size
- [ ] lumina-builder benchmark: inspector property change updates only inspector component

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
