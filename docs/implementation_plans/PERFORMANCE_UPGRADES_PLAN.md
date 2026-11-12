# Performance Upgrades Plan

> **Status:** Phases 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 15, and 16 complete. Phases 12–14 (frontier) not started. Phases 17–23 (experiential quality) not started.
>
> **Goal:** Close the remaining performance gaps between Lumina and production toolkits (Flutter, Qt, Chrome compositor), then push past the frontier with SDF-specific optimizations (Phases 10–15), and finally address the perceptual and systemic properties that determine how Lumina apps *feel* in sustained use (Phases 16–23). This plan addresses architectural gaps across layout, scene generation, GPU uploads, render pipeline efficiency, power management, jank elimination, and animation quality.

---

## Current State

### What We Have (Strong)

| Capability | Mechanism | Comparison |
|---|---|---|
| Scroll caching | RTT with overscan, opt-in `cache_scroll_content` | On par with Chrome compositor, better granularity than Flutter |
| List virtualization | Visible-range rendering, absolute positioning | On par with Flutter `ListView.builder`, React `react-window` |
| Table virtualization | Viewport-based row culling | On par with Qt `QTableView` |
| Quad batching | Single buffer, material-grouped, hash-deduplicated | Better than Iced, comparable to Skia |
| Alpha mask coalescing | Consecutive groups sharing a mask → single RTT + mask + blit | On par with Core Animation, Skia, WebRender (single offscreen layer per container) |
| Text shaping cache | 512-entry LRU shaped buffer cache | Adequate for most UIs |
| Scene generation | Single-pass combined quad+text traversal | Good — eliminated prior 2-pass redundancy |
| Scroll offset decoupling | Applied at render time, no ViewTree rebuild | Same approach as Chrome |

### What We're Missing (The Gaps)

| Gap | Impact | Who Has It |
|---|---|---|
| **Incremental layout** | Full Taffy rebuild on every signal change; O(N) for all views | Flutter (dirty subtree), Qt (per-widget), Chrome (style+layout invalidation) |
| **View recycling** | ~500-900 bytes allocated per View per frame; list items rebuilt from scratch | Flutter (Element tree), Android (RecyclerView), Qt (delegate recycling) |
| ~~**Tree view virtualization**~~ | ~~All expanded nodes rendered regardless of viewport~~ | ~~Qt `QTreeView`, VS Code tree, Flutter `TreeView`~~ **→ Fixed in Phase 3** |
| ~~**Fine-grained dirty tracking**~~ | ~~Any change triggers full scene regeneration~~ | ~~Flutter (layer tree), Chrome (composited layers), Qt (update regions)~~ **→ Fixed in Phase 4** |
| ~~**GPU text instance caching**~~ | ~~Text instances regenerated and re-uploaded every frame~~ | ~~Flutter (paragraph caching), Chrome (text layer caching)~~ **→ Fixed in Phase 5** |
| ~~**Alpha mask per-group RTT**~~ | ~~N identical RTT+mask+blit cycles per rounded container~~ | ~~Core Animation, Skia, WebRender (single offscreen layer)~~ **→ Fixed in Phase 6** |
| **Full quad buffer re-upload** | Entire quad buffer (176KB+) re-uploaded every frame regardless of changes | Chrome (partial buffer updates), Flutter (dirty layer textures) |
| ~~**Blur recomputed every frame**~~ | ~~Backdrop blur re-executed even when content/geometry unchanged~~ | ~~Chrome (cached composited layer textures), Skia (cached image filters)~~ **→ Fixed in Phase 8** |
| **Damage doesn't prevent uploads** | Damage tracking produces scissor rects only; CPU quad collection and GPU buffer writes still happen unconditionally | Chrome (damage skips quad generation + upload), Flutter (dirty layers skip repaint) |
| ~~**Occlusion culling unwired**~~ | ~~`OcclusionTracker` built but never referenced during rendering; occluded content still drawn~~ | ~~Chrome (composited layer culling), Qt (QWidget occlusion events), macOS (CALayer occlusion)~~ **→ Fixed in Phase 9** |
| ~~**Interior fill waste**~~ | ~~Fragment shader runs full SDF + effects branch tree for every pixel; ~95% of a large shape's pixels are interior and produce identical results~~ | ~~*Nobody* — path renderers (Skia, Vello) tessellate edges separately by construction; SDF renderers haven't addressed this~~ **→ Fixed in Phase 10** |
| ~~**Full instance buffer rewrite**~~ | ~~112 bytes × N instances uploaded from scratch every frame; no stable GPU-side buffer identity across frames~~ | ~~*Nobody at instance level* — Chrome caches layer textures, not individual quad slots~~ **→ Fixed in Phase 11** |
| **Animation frames computed on demand** | Spring animations are deterministic pure functions, but each frame is computed reactively at vsync time | *Nobody* — Flutter/CSS animations depend on layout state; Lumina's springs are hermetic |
| **Tile-level content caching** | Damage produces scissor rects (pixel-level savings only); draw calls still set up for the entire scene | WebRender (tile-based picture caching); no other UI toolkit |
| **No predictive damage** | Damage computed reactively after state changes; no lookahead from animation velocity | *Nobody* — requires deterministic animation (springs provide this) |
| **Redundant style data per instance** | 112 bytes per QuadInstance includes ~60 bytes of appearance data repeated across instances sharing the same visual style | *Nobody* — most renderers don't have uniform per-element instance data to deduplicate |
| **Layout traversal on every frame** | `build_layout_tree()` walks all N nodes every frame to hash styles and compare keys, even when no layout inputs changed; O(N) per frame during visual-only animations | SwiftUI (proposal/response only on dirty nodes), Flutter (dirty subtree walk only), Chrome (layout invalidation from changed nodes up) |

### Quantified Cost of Each Gap

Measured against a representative dashboard: 500 views, 200 text items, 50-row visible table, tree with 5K expanded nodes.

| Gap | Per-Frame Cost | Annual Wasted Cycles (60 FPS) |
|---|---|---|
| Full layout rebuild | ~2ms for 500 views (Taffy tree rebuild + flexbox solve) | Proportional to total view count, not change size |
| View allocation churn | ~193 KB/frame for 250-cell table (50 rows × 5 cols) | 11.6 MB/sec sustained allocation pressure |
| Unvirtualized tree view | 5K views laid out + scene-generated | Dominates frame time; unusable above ~2K nodes |
| Full scene regeneration | ~1.5ms traversal for 500 views | Wastes ~1ms when only 1 widget changed |
| ~~Text re-upload~~ | ~~\~0.8ms for 200 text items (shape lookup + instance gen + GPU write)~~ | ~~Constant overhead even when no text changed~~ **→ Fixed in Phase 5** |
| Quad buffer re-upload | ~176KB write_buffer() per frame (1024 quads × 176 bytes) | Bandwidth wasted when 0 quads changed; scales with view count |
| ~~Blur recomputation~~ | ~~~0.5-2ms per backdrop blur region (multi-pass GPU)~~ | ~~Constant GPU cost per blur region even when static~~ **→ Fixed in Phase 8** |
| Undamaged buffer uploads | Full quad+text collection and upload despite partial damage | CPU and bandwidth overhead proportional to total scene, not damage area |
| ~~Occlusion overdraw~~ | ~~GPU renders fully occluded content (including blur passes)~~ | ~~Wasted GPU fill rate; wasted blur passes for invisible regions~~ **→ Fixed in Phase 9** |
| ~~Interior fragment waste~~ | ~~~95% of pixels in a 200×200 rounded rect evaluate full SDF+effects for a result of solid fill~~ | ~~Fragment shader ALU cycles proportional to total filled area, not edge length~~ **→ Fixed in Phase 10** |
| ~~Instance buffer churn~~ | ~~56KB upload (500 instances × 112 bytes) even when 1 instance changed~~ | ~~PCIe/bus bandwidth wasted; CPU memcpy of unchanged data~~ **→ Fixed in Phase 11** |
| Reactive animation rendering | Each spring frame computed at vsync; ~0.5ms layout+scene+upload even when result is predictable | Latency floor = full pipeline time; no opportunity for vsync-gap pre-rendering |
| Draw call waste on clean regions | All draw calls set up even for scissor-clipped (undamaged) regions | GPU command processor overhead; vertex shader invocations for clipped instances |
| Reactive damage computation | Damage computed after state change, not predicted from velocity | 1-frame latency in damage propagation; no pre-scheduling of GPU work |
| Style data duplication | 100-item list uploads 11.2KB of instance data; ~6KB is identical appearance data | 53% upload bandwidth wasted for repeated-style UIs (lists, tables, grids) |
| Layout traversal during animations | O(N) `build_layout_tree` + `compute_layout` per frame even when only visual springs are active | CPU time scales linearly with tree size during animations that don't affect layout; 10K nodes = 10K hash computations + key lookups per frame to confirm nothing changed |

---

## Architecture Overview

The phases are ordered by dependency and impact. Each is independently shippable — later phases build on earlier ones but don't block on them.

**Phases 1–9** close the gap with production compositors (Chrome, Flutter, Skia, Core Animation). **Phases 10–15** push past the current efficiency frontier — optimizations enabled by Lumina's unique SDF instanced-quad architecture that no production compositor has implemented. **Phases 16–23** address experiential quality — the perceptual and systemic properties that determine how a Lumina app *feels* in sustained use.

```
── Parity with production compositors ──────────────────────────────────

Phase 1:  Incremental Layout          ← highest impact, no dependencies           ✅
Phase 2:  View Recycling              ← builds on Phase 1's stable keying    ✅
Phase 3:  Tree View Virtualization    ← independent, high-value for specific apps  ✅
Phase 4:  Fine-Grained Dirty Tracking ← builds on Phase 1's dirty flags      ✅
Phase 5:  GPU Text Caching            ← builds on Phase 4's change detection ✅
Phase 6:  Alpha Mask Coalescing       ← independent                               ✅
Phase 7:  Damage-Gated Buffer Uploads ← builds on Phase 4's change detection
Phase 8:  Blur Result Caching         ← independent                               ✅
Phase 9:  Occlusion Culling           ← independent, infrastructure already exists ✅

── Beyond the frontier (SDF-specific) ──────────────────────────────────

Phase 10: Interior Fill Elision       ← independent, fragment shader optimization    ✅
Phase 11: Persistent Instance Buffer  ← independent, builds toward Phase 13       ✅
Phase 12: Speculative Frame Rendering ← builds on Phase 11 for buffer identity
Phase 13: Tile-Based Content Caching  ← builds on Phase 11 for per-tile tracking
Phase 14: Predictive Damage           ← builds on Phase 13 for tile invalidation
Phase 15: Style-Indexed Instancing    ← independent, bandwidth optimization    ✅

── Experiential quality (user-perceptible) ─────────────────────────────

Phase 16: Idle Frame Suppression      ← independent, highest battery impact    ✅
Phase 17: GPU Timestamp Profiling     ← independent, enables measurement for all phases ✅
Phase 18: Shader Pipeline Warmup      ← independent, eliminates first-interaction jank
Phase 19: Frame Budget Management     ← builds on Phase 17 for GPU timing
Phase 20: Predictive Scroll Warming   ← independent, composes with Phase 12
Phase 21: Memory-Mapped Buffers       ← builds on Phase 11 for persistent buffers
Phase 22: Progressive Content Render  ← builds on Phase 4 for subtree prioritization
Phase 23: Temporal Animation Smoothing ← independent, fragment shader enhancement
Phase 24: Layout Pass Elision          ← builds on Phase 1's keyed reuse + Phase 16's activity tracking
```

---

## Phase 1: Incremental Layout

**Problem:** Every signal change triggers a full `set_root()` → `build_layout_tree()` → `compute_layout_with_text()` cycle. The entire Taffy tree is torn down and rebuilt. For a 500-view UI where one button's hover state changes, this means 500 nodes rebuilt, 500 styles set, 500 parent-child relationships re-established, and a full flexbox solve — when only 1 node's style actually changed.

**How Flutter does it:** Flutter's `RenderObject` tree persists across frames. When a widget rebuilds, the Element tree diffs against the prior frame. Only RenderObjects with changed layout constraints are marked dirty. Layout runs top-down but skips clean subtrees — a hover state change on a leaf node doesn't re-layout the root.

**How Qt does it:** Each QWidget has a `updateGeometry()` that propagates up to the nearest layout ancestor. The layout manager only re-solves from that ancestor down. Siblings with unchanged constraints keep their prior geometry.

### Design

#### 1.1 Persistent ViewTree with Diff-Based Updates

Instead of rebuilding the Taffy tree from scratch on every `set_root()`, diff the new View tree against the previous one using stable keys.

**New data structure:**

```rust
// In view_tree.rs
struct PersistentNode {
    key: Cow<'static, str>,
    taffy_node: NodeId,
    style_hash: u64,           // Hash of the Style that produced this Taffy style
    children_keys: Vec<Cow<'static, str>>,  // Ordered child keys for diffing
    text_hash: Option<u64>,    // Hash of text content + font params
    layout_dirty: bool,        // Needs re-layout
}

struct ViewTreeState {
    nodes: HashMap<Cow<'static, str>, PersistentNode>,
    root_key: Cow<'static, str>,
}
```

**Diff algorithm (on `set_root()`):**

```
For each view in the new tree (keyed):
  IF key exists in ViewTreeState:
    Compare style_hash:
      SAME  → skip Taffy set_style(), mark layout_dirty = false
      DIFF  → call set_style(), mark layout_dirty = true, propagate up
    Compare children_keys:
      SAME order → recurse into children
      DIFF order → LIS-based reorder (existing infra in tree_helpers.rs)
    Compare text_hash:
      SAME  → reuse cached measurement
      DIFF  → mark needs_measure = true
  ELSE:
    Insert new node (create_node + set_style + set_children)
    Mark layout_dirty = true, propagate up

For each key in ViewTreeState NOT in new tree:
  Remove node (remove from Taffy + drop PersistentNode)
  Mark parent layout_dirty = true
```

**Style hashing:** Hash the fields that affect Taffy layout (width, height, padding, margin, gap, flex_direction, flex_grow, etc.). Exclude purely visual fields (background_color, border_color, shadow) — these don't affect layout. This distinction is critical: a hover color change should not trigger layout.

#### 1.2 Partial Layout Solve

Taffy supports `compute_layout()` on the root, which re-solves the entire tree. But Taffy nodes whose inputs haven't changed will produce the same outputs (Taffy caches internally via `Cache` on each node). The key optimization is:

1. **Only call `set_style()` on dirty nodes.** Currently we call it on every node every frame.
2. **Only call `set_children()` when child order changes.** Currently we call it on every parent every frame.

These two changes alone should reduce Taffy's work dramatically, because Taffy's internal cache invalidation is triggered by `set_style()` and `set_children()`. If we stop calling them unnecessarily, Taffy's own caching kicks in and most of the tree is skipped during `compute_layout()`.

#### 1.3 Implementation Steps

1. **Add `style_hash()` to Style.** Hash the layout-affecting fields. Unit test that purely visual changes produce the same hash.
2. **Add `ViewTreeState` to ViewTree.** Populated during `build_layout_tree()`, persisted across `set_root()` calls.
3. **Implement key-based diff in `build_layout_tree()`.** Replace the current "clear everything, rebuild everything" with "walk new tree, diff against persistent state, update only changes."
4. **Propagate `layout_dirty` upward.** When a node is dirty, mark all ancestors to the root as dirty. Taffy's `compute_layout()` will then re-solve those paths.
5. **Benchmark:** Measure time in `set_root()` and `compute_layout()` before and after, on a 500-view test scene with single-widget changes.

#### 1.4 Risk: Key Coverage

This approach requires stable keys on views that should persist. Currently, auto-keys (`__0/2/1`) are path-based and stable across rebuilds as long as the tree structure doesn't change. But if a sibling is added/removed, downstream auto-keys shift. This is acceptable — the shifted nodes get fresh Taffy nodes, which is correct (their position in the tree changed, so layout may differ).

User-provided keys remain the gold standard for stable identity. Widgets in lumina-ui already key their critical views.

#### 1.5 Expected Impact

| Scenario | Before | After |
|---|---|---|
| Hover state change (1 view) | Full rebuild: ~2ms | Style hash match: ~0.1ms |
| Text input keystroke | Full rebuild: ~2ms | 1 node text change + ancestors: ~0.3ms |
| Window resize | Full rebuild: ~2ms | All nodes dirty (root constraint changed): ~2ms (no improvement) |
| Scroll offset change | No rebuild (already optimized) | No change |

**Worst case:** Same as today (full dirty propagation on structural changes). **Best case:** 10-20x faster for localized interactions.

---

## Phase 2: View Recycling ✅ (2026-03-28)

> **Implemented in lumina** (`src/api/view_pool.rs`). `ViewPool` and `SharedViewPool` provide arena-based view recycling. `View::reset()` clears all fields without deallocating `children` Vec capacity. lumina-ui widgets (`ListView`, `Table`, `TreeView`) accept an optional `.pool()` for zero-allocation steady-state rendering. 11 unit tests covering reset correctness, capacity bounds, shared pool behavior, and metrics.

**Problem:** Every frame, virtualized list/table widgets create fresh View objects for each visible item. A 50-row × 5-column table allocates ~250 Views per frame. Each View is 500-900 bytes (stack + heap for key, event handlers, interactive styles). At 60 FPS, that's 11.6 MB/sec of allocation churn for one table.

**How Flutter does it:** The Element tree persists across frames. When `ListView.builder` rebuilds, Flutter's `updateChildren()` matches new widgets to existing elements by key. Matched elements are updated in-place; only truly new items allocate fresh elements. Old elements are deactivated and returned to an inactive pool.

**How Android does it:** `RecyclerView.ViewHolder` objects are pooled by view type. When an item scrolls off-screen, its ViewHolder is returned to the pool. When a new item scrolls in, a pooled ViewHolder is bound with new data instead of inflating a new view from scratch.

### Design

#### 2.1 ViewPool — Arena-Based View Recycling

Lumina already has `ObjectPool<T>` (in `src/memory/pool.rs`) with generational handles and ABA safety. Use this as the basis for a View-specific pool.

**New API:**

```rust
// In view.rs or a new view_pool.rs
pub struct ViewPool {
    pool: Vec<View>,          // Recycled View shells
    max_capacity: usize,      // Prevent unbounded growth
}

impl ViewPool {
    pub fn acquire(&mut self) -> View {
        self.pool.pop().map(|mut v| { v.reset(); v }).unwrap_or_else(View::new)
    }

    pub fn release(&mut self, view: View) {
        if self.pool.len() < self.max_capacity {
            self.pool.push(view);
        }
        // else: drop
    }
}
```

**`View::reset()`** clears all fields to defaults without deallocating backing storage:
- `children.clear()` (keeps Vec capacity)
- `key = None`
- `event_handlers = None`
- `interactive_styles = None`
- `style` reset to default (stack-allocated, no heap)
- Text, role, label cleared

The key insight: the expensive part of View creation is the heap allocations for `Box<EventHandlers>`, `Box<InteractiveStyles>`, and `String` keys. By retaining the View shell and its allocated Boxes, we avoid the allocator entirely for steady-state rendering.

#### 2.2 Integration with Virtualized Widgets

```rust
// In list.rs build() hot path
let pool = &mut self.view_pool;

let items: Vec<View> = visible.map(|i| {
    let mut view = pool.acquire();  // Reuse existing allocation
    view.key(&format!("item-{}", i))
        .style(item_style)
        .on_click(handler)
        .child(render_item(&items[i].data, is_selected));
    view
}).collect();

// After build: return off-screen views to pool
// (handled by ViewTree diff — old keyed views not in new tree are released)
```

#### 2.3 Integration with Phase 1

Phase 1's persistent ViewTree knows which keys disappeared between frames. These views' backing allocations can be returned to the pool automatically:

```rust
// In set_root() diff phase
for key in removed_keys {
    if let Some(old_view) = self.previous_views.remove(&key) {
        self.view_pool.release(old_view);
    }
}
```

#### 2.4 Implementation Steps

1. **Add `View::reset()`.** Clear all fields, retain heap capacity. Unit test that reset + reconfigure produces identical View to fresh construction.
2. **Add `ViewPool` to ViewTree.** Owned by the tree, sized per-application.
3. **Wire into list/table `build()`.** Acquire from pool instead of `View::new()`.
4. **Add pool metrics.** Track acquire/release/drop counts for tuning `max_capacity`.
5. **Benchmark:** Measure allocation rate (via `#[global_allocator]` counting allocator) before and after on a scrolling 1000-item list.

#### 2.5 Expected Impact

| Metric | Before | After |
|---|---|---|
| Allocations per frame (50-row table) | ~250 View + ~250 Box + ~250 String | ~0 (steady state, all recycled) |
| Allocation bytes/sec at 60 FPS | 11.6 MB/sec | ~0 (steady state) |
| GC pressure (wasm32 target) | Significant (wasm allocator is slow) | Near-zero |

---

## Phase 3: Tree View Virtualization ✅ (2026-03-27)

> **Implemented in lumina-ui** (`src/widgets/tree_view.rs`). Two-phase flatten (lightweight `FlatNode` metadata pass + visible-range View building). Opt-in via `.viewport_height()` / `.controller()` on `TreeView` builder. Non-virtualized path preserved for small embedded trees. Includes scrollbar support, tracing instrumentation, and `tree_demo` example (~840 nodes). 30 unit tests.

**Problem:** `tree_view.rs` flattens all expanded nodes into a Vec and renders all of them. A file browser with 5,000 expanded nodes creates 5,000 Views, runs layout on all of them, and generates 5,000 quads — even though only ~30 are visible in the viewport.

**How Qt does it:** `QTreeView` inherits from `QAbstractItemView`, which uses the same viewport-based rendering as `QListView`. The model provides row count and data on demand; the view only asks for visible rows. Expanded state is tracked in a separate `QSet<QPersistentModelIndex>`.

**How VS Code does it:** The tree widget uses a flat virtualized list internally. Expanded tree nodes are flattened into an indexed array, and only the visible slice is rendered. Indentation is computed from depth, not from nested DOM elements.

### Design

#### 3.1 Flatten-and-Virtualize

The tree view already flattens expanded nodes into a `Vec<View>` via `flatten_nodes()`. The missing step is applying the same visible-range culling that list/table use.

**Changes to `tree_view.rs`:**

```rust
struct TreeView {
    // Existing
    nodes: Vec<TreeNode>,
    expanded: HashSet<u64>,
    render_fn: Box<dyn Fn(&T, usize) -> View>,

    // New
    item_height: f32,           // Fixed row height (required for O(1) range calc)
    scroll_offset: Signal<f32>,
    viewport_height: f32,
}

impl TreeView {
    fn build(self) -> View {
        // Step 1: Flatten expanded nodes into (node, depth) pairs
        let flat: Vec<(TreeNode, usize)> = self.flatten_expanded();

        // Step 2: Compute visible range (same as list.rs)
        let offset = self.scroll_offset.get();
        let first = (offset / self.item_height).floor() as usize;
        let last = ((offset + self.viewport_height) / self.item_height)
            .ceil() as usize;
        let last = last.min(flat.len());

        // Step 3: Render only visible items with absolute positioning
        let items: Vec<View> = flat[first..last].iter().enumerate().map(|(vi, (node, depth))| {
            let y = (first + vi) as f32 * self.item_height - offset;
            View::new()
                .key(&format!("tree-{}", node.id))
                .style(Style::new().position(Position::Absolute).top(y))
                .child(self.build_row(node, *depth))
        }).collect();

        // Step 4: Set content height for scrollbar
        let content_height = flat.len() as f32 * self.item_height;

        scroll_view(/* ... */)
            .content_height(content_height)
            .child(View::new().children(items))
            .build()
    }
}
```

#### 3.2 Flatten Cost

The flatten step is O(expanded nodes), not O(all nodes). For a tree with 100K total nodes but only 5K expanded, flatten visits 5K nodes. This runs once per rebuild (signal change), not per frame.

For extremely large trees (100K+ expanded), consider caching the flat list and updating it incrementally when expand/collapse signals change. But this is a secondary optimization — the primary win is viewport culling.

#### 3.3 Variable Row Height (Future)

Fixed row height enables O(1) visible-range calculation. Variable heights require a prefix-sum array or estimation. Defer this — fixed height covers 95% of tree view use cases (file browsers, outlines, debug trees).

#### 3.4 Implementation Steps

1. **Add `item_height` and scroll integration to TreeView.** Wire up `scroll_view` wrapper with offset signal.
2. **Add visible-range calculation.** Port from list.rs — the logic is identical.
3. **Absolute-position visible items.** Same pattern as list/table.
4. **Set total content height.** So the scrollbar thumb sizes correctly.
5. **Benchmark:** 10K expanded nodes, measure frame time before (all rendered) and after (only visible rendered).

#### 3.5 Expected Impact

| Scenario | Before | After |
|---|---|---|
| 5K expanded nodes, 30 visible | 5K Views + layout + quads | 30 Views + layout + quads |
| Frame time (estimated) | ~15ms (unusable at 60 FPS) | ~0.5ms |
| Expand/collapse 1 node | Full flatten + full render | Flatten delta + visible range |

---

## Phase 4: Fine-Grained Dirty Tracking

**Problem:** Any signal change triggers full scene regeneration: the entire view tree is walked, all quads are regenerated, all text is repositioned. For a 500-view dashboard where one widget's value changes, ~499 views produce identical quads to the previous frame.

**How Flutter does it:** Flutter's compositor maintains a `Layer` tree. Each `RenderObject` paints into a `PictureLayer`. When a render object is marked dirty, only its layer is repainted. The compositor composites layers via GPU textures — unchanged layers reuse their cached texture.

**How Chrome does it:** Blink's compositor promotes elements to composited layers based on heuristics (will-change, transform, opacity, scroll). Each composited layer has its own texture. Style changes only repaint the affected layer. The compositor thread handles transforms and opacity changes without touching the main thread at all.

### Design

#### 4.1 Scene Fragment Caching

Instead of caching at the texture level (which requires GPU resources per fragment), cache at the quad/text output level. Each keyed subtree's scene output is cached and reused when the subtree hasn't changed.

**New data structure:**

```rust
// In view_tree_scene.rs
struct CachedSceneFragment {
    key: Cow<'static, str>,
    quads: Vec<Quad>,                    // Pre-generated quads for this subtree
    text: Vec<PositionedText>,           // Pre-generated text for this subtree
    input_hash: u64,                     // Hash of: style + interaction state + children keys
    absolute_offset: (f32, f32),         // Position in parent (for translation-only changes)
}

struct SceneCache {
    fragments: HashMap<Cow<'static, str>, CachedSceneFragment>,
}
```

**During `generate_clipped_scene_recursive()`:**

```
For each keyed view:
  Compute input_hash from:
    - style_hash (from Phase 1)
    - interaction state booleans (hovered, pressed, focused)
    - children count + children keys
    - animation progress (if animating)

  IF cache hit (same input_hash):
    IF position unchanged:
      Emit cached quads/text directly (zero traversal of subtree)
    ELSE:
      Emit cached quads/text with position delta applied
    RETURN (skip subtree)
  ELSE:
    Generate quads/text normally
    Store in cache
    CONTINUE into children
```

#### 4.2 Input Hash Design

The hash must capture everything that affects scene output:

- **Style fields that affect quads:** background, border, shadow, corner_radius, opacity, size (from layout)
- **Interaction state:** hovered, pressed, focused, selected, disabled
- **Animation progress:** Spring positions for each state
- **Text content + color** (for PositionedText)
- **Layout position** (tracked separately as `absolute_offset` for cheap translation)

Fields that DON'T affect scene output: event handlers, accessibility metadata, keys of grandchildren (only direct children matter for the subtree boundary).

#### 4.3 Cache Granularity

Not every view needs caching — only keyed subtree roots. In practice, this means:
- Widget-level components (buttons, panels, list items) — cached per widget
- Layout containers (vstack, hstack) — cached if keyed
- Leaf views (text, icons) — too fine-grained to cache individually

This matches Flutter's `RepaintBoundary` placement: at widget boundaries, not at every render object.

#### 4.4 Interaction with RTT Scroll Caching

Scene fragment caching operates at a higher level than RTT. The pipeline becomes:

```
Signal change
  ↓
ViewTree diff (Phase 1) — identifies dirty nodes
  ↓
Scene generation with fragment cache (Phase 4) — skips clean subtrees
  ↓
RTT cache check — skips rendering for cached scroll containers
  ↓
Compositor — renders only new/changed content
```

RTT caching handles scroll containers. Scene fragment caching handles everything else. They compose naturally: a cached scroll container's RTT is valid as long as no scene fragments inside it changed.

#### 4.5 Implementation Steps

1. **Add `SceneCache` to ViewTree.** Persistent across frames.
2. **Compute `input_hash` during scene generation.** Hash the relevant fields at each keyed view.
3. **Cache hit path in `generate_clipped_scene_recursive()`.** Skip subtree traversal, emit cached fragments.
4. **Handle position changes.** Apply delta to cached quad positions and text positions (cheap vector addition). **Important:** Clip rects, clip shapes, and alpha mask bounds must NOT be shifted — they come from ancestor `overflow:Hidden` containers whose bounds are fixed in viewport space. Only quad positions and text positions move with the keyed view. Shifting clip/mask bounds causes content to render outside the actual clip region.
5. **Invalidation:** Remove cache entries for removed keys (from Phase 1's diff). Invalidate ancestors when children change.
6. **Benchmark:** 500-view dashboard, change one widget's value, measure scene generation time before and after.

#### 4.6 Expected Impact

| Scenario | Before | After |
|---|---|---|
| 500-view dashboard, 1 widget changes | Full traversal: ~1.5ms | 1 subtree + emit cached: ~0.1ms |
| Hover state change | Full traversal: ~1.5ms | 1 widget's fragment invalidated: ~0.05ms |
| Animation (spring in progress) | Full traversal every frame | Only animating subtree regenerated |
| Window resize | Full traversal | All fragments invalidated (layout changed): same as today |

---

## Phase 5: GPU Text Instance Caching

**Problem:** Text instances (`TextInstance` structs — position, UV, color, transform) are regenerated for every `PositionedText` entry every frame, even when the text hasn't changed. For 200 text items, this means:
1. 200 shaped buffer lookups (512-entry LRU, but still HashMap lookups + cosmic-text iteration)
2. 200 × avg_glyphs glyph atlas lookups
3. Full buffer upload to GPU (`write_buffer()` with all instances)

**How Flutter does it:** `Paragraph` objects cache their layout and glyph positions. Only when text, constraints, or style change does the paragraph re-layout. The cached paragraph is drawn directly by Skia, which maintains its own glyph position cache.

**How Chrome does it:** Text is painted into composited layers. A layer's texture is reused across frames until the text content or style changes. Text shaping (HarfBuzz) results are cached aggressively.

### Design

#### 5.1 Persistent Text Instance Buffer

Cache the `Vec<TextInstance>` output per `PositionedText` entry, keyed by content hash.

**New data structure:**

```rust
// In text renderer or scene cache
struct CachedTextInstances {
    content_hash: u64,         // Hash of: text + font_size + weight + color + ...
    instances: Vec<TextInstance>,
    base_position: (f32, f32), // Position when instances were generated
}

struct TextInstanceCache {
    entries: HashMap<Cow<'static, str>, CachedTextInstances>,  // Keyed by view key
}
```

**Per-frame logic:**

```
For each PositionedText item (from scene generation):
  Compute content_hash from text + font params + color

  IF cache hit:
    IF position unchanged:
      Append cached instances to buffer directly
    ELSE:
      Append cached instances with position delta applied
    SKIP prepare_buffer()
  ELSE:
    Call prepare_buffer() as today
    Store instances in cache
    Append to buffer

Upload buffer to GPU (one write_buffer, same as today)
```

#### 5.2 Interaction with Phase 4

Phase 4's scene fragment cache already skips subtrees that haven't changed. For those subtrees, the PositionedText entries are also cached. Phase 5 adds caching at the text-instance level for items that ARE regenerated (e.g., a text item whose position changed but content didn't).

The two caches complement each other:
- Phase 4 skips entire subtrees (including their text)
- Phase 5 skips `prepare_buffer()` for individual text items whose content is stable

#### 5.3 Differential Buffer Upload

Once text instance caching is in place, the final optimization is differential GPU upload. Instead of re-uploading the entire text buffer every frame:

1. Track which buffer regions changed (by index range)
2. Use `queue.write_buffer()` with offset to update only changed regions
3. For stable frames (no text changes at all), skip the upload entirely

This requires stable ordering of text instances across frames — achievable by sorting by view key.

#### 5.4 Implementation Steps

1. **Add `TextInstanceCache` to the text renderer.** Keyed by view key (requires propagating key through PositionedText).
2. **Add `content_hash` to PositionedText.** Computed during scene generation.
3. **Cache hit path in `prepare_buffer()`.** Return cached instances with position adjustment.
4. **Differential upload.** Track dirty ranges in the instance buffer, write only changed regions.
5. **Benchmark:** 200 text items, change 1 item, measure time in text rendering pipeline before and after.

#### 5.5 Expected Impact

| Scenario | Before | After |
|---|---|---|
| 200 text items, none changed | 200 prepare_buffer + full upload | 0 prepare_buffer + skip upload |
| 200 text items, 1 changed | 200 prepare_buffer + full upload | 1 prepare_buffer + partial upload |
| Scrolling list (text moves) | 20 prepare_buffer + full upload | 20 position-adjust + full upload (positions changed) |

---

## Implementation Order and Dependencies

```
Phase 1: Incremental Layout         [no dependencies]
  ├── 1.1 Style hashing
  ├── 1.2 ViewTreeState persistent structure
  ├── 1.3 Key-based diff in set_root()
  └── 1.4 Benchmark

Phase 2: View Recycling             [benefits from Phase 1 key tracking]
  ├── 2.1 View::reset()
  ├── 2.2 ViewPool
  ├── 2.3 Wire into list/table
  └── 2.4 Benchmark

Phase 3: Tree View Virtualization   [DONE — 2026-03-27]
  ├── 3.1 Scroll integration              ✅
  ├── 3.2 Visible-range calculation        ✅
  ├── 3.3 Absolute positioning             ✅
  └── 3.4 Benchmark                        ✅ (criterion 0.8, 28-73x speedup)

Phase 4: Scene Fragment Caching     [requires Phase 1 for style hashing]
  ├── 4.1 SceneCache structure
  ├── 4.2 Input hash computation
  ├── 4.3 Cache hit path in scene generation
  └── 4.4 Benchmark

Phase 5: GPU Text Caching           [DONE — 2026-03-28]
  ├── 5.1 TextInstanceCache              ✅
  ├── 5.2 Content hashing                ✅
  ├── 5.3 Conditional upload skip        ✅
  └── 5.4 Tracing instrumentation        ✅

Phase 6: Alpha Mask Coalescing      [DONE — 2026-03-28]
  └── 6.1 Coalesced RTT + mask + blit     ✅

Phase 7: Damage-Gated Buffer Uploads [requires Phase 4 for change detection]
  ├── 7.1 Partial quad buffer updates
  ├── 7.2 Damage-aware quad collection
  └── 7.3 Benchmark

Phase 8: Blur Result Caching         [independent]                        ✅
  ├── 8.1 Per-region blur texture persistence                              ✅
  ├── 8.2 Damage-gated blur invalidation                                   ✅
  └── 8.3 Benchmark

Phase 9: Occlusion Culling           [independent, infrastructure exists]
  ├── 9.1 Wire OcclusionTracker into render plan
  ├── 9.2 Skip occluded blur passes
  └── 9.3 Benchmark

Phase 10: Interior Fill Elision      [independent]
  ├── 10.1 FLAG_INTERIOR_FILL + inner rect computation
  ├── 10.2 Fragment shader fast path
  ├── 10.3 Size threshold tuning
  └── 10.4 Benchmark

Phase 11: Persistent Instance Buffer [independent]
  ├── 11.1 Stable slot mapping (view key → buffer index)
  ├── 11.2 Delta upload (dirty slots only)
  ├── 11.3 Free-list and compaction
  └── 11.4 Benchmark

Phase 12: Speculative Frame Rendering [requires Phase 11 for buffer identity]
  ├── 12.1 Spring state snapshot + lookahead
  ├── 12.2 Double-buffered instances
  ├── 12.3 Input cancellation
  └── 12.4 Benchmark

Phase 13: Tile-Based Content Caching  [requires Phase 11 for per-tile tracking]
  ├── 13.1 Tile grid + cached textures
  ├── 13.2 Instance-to-tile mapping + invalidation
  ├── 13.3 Tile composition
  └── 13.4 Benchmark

Phase 14: Predictive Damage           [requires Phase 13 for tile invalidation]
  ├── 14.1 Velocity-based damage prediction
  ├── 14.2 Pre-scheduled GPU work
  └── 14.3 Benchmark

Phase 15: Style-Indexed Instancing    [independent, composes with Phase 11] ✅
  ├── 15.1 Style table + CompactInstance struct                             ✅
  ├── 15.2 Style deduplication                                              ✅
  ├── 15.3 Vertex shader storage buffer fetch                               ✅
  └── 15.4 Benchmark                                                        ✅

Phase 16: Idle Frame Suppression      [independent] ✅
  ├── 16.1 Activity detection (springs, input, signals)              ✅
  ├── 16.2 Frame request suppression                                 ✅
  ├── 16.3 Convergence-rate reduction (sub-pixel snap, 2D only)      ✅
  └── 16.4 lumina-ui integration (automatic for all apps)            ✅

Phase 17: GPU Timestamp Profiling     [independent]                    ✅
  ├── 17.1 Timestamp query pool + readback                              ✅
  ├── 17.2 Per-pass instrumentation                                     ✅
  ├── 17.3 Tracing integration                                          ✅
  └── 17.4 Frame timeline visualization (MCP)                           (deferred — downstream in lumina-devtools)

Phase 18: Shader Pipeline Warmup      [independent]
  ├── 18.1 Pipeline variant enumeration
  ├── 18.2 Invisible warmup frame
  ├── 18.3 Async compilation fallback (WebGPU)
  └── 18.4 Benchmark (first-interaction latency)

Phase 19: Frame Budget Management     [requires Phase 17 for GPU timing]
  ├── 19.1 Per-stage budget tracking
  ├── 19.2 Adaptive quality reduction
  ├── 19.3 Graceful frame repetition
  ├── 19.4 Hitch recovery
  └── 19.5 Benchmark (P99 frame time)

Phase 20: Predictive Scroll Warming   [independent, composes with Phase 12]
  ├── 20.1 Velocity-scaled overscan
  ├── 20.2 Directional prefetch
  ├── 20.3 Progressive content priority
  └── 20.4 Benchmark (fast-scroll pop-in)

Phase 21: Memory-Mapped Buffers       [requires Phase 11 for persistent buffers]
  ├── 21.1 Persistent mapping on Vulkan/Metal
  ├── 21.2 Fallback to write_buffer on WebGPU
  ├── 21.3 Unified buffer write abstraction
  └── 21.4 Benchmark (upload latency)

Phase 22: Progressive Content Render  [requires Phase 4 for subtree prioritization]
  ├── 22.1 Viewport-priority ordering
  ├── 22.2 Multi-frame content spreading
  ├── 22.3 Animation-masked deferred render
  └── 22.4 Benchmark (transition frame times)

Phase 23: Temporal Animation Smoothing [independent]
  ├── 23.1 Previous-frame distance texture
  ├── 23.2 Velocity-weighted edge blending
  ├── 23.3 Motion flag propagation
  └── 23.4 Benchmark (edge shimmer measurement)
```

**Parallelism:** Phases 6, 8, 9, and 15 are complete. Phases 10 and 11 are fully independent and can be developed in any order. Phases 4, 5, and 7 form a sequential chain depending on Phase 1. Phases 12, 13, and 14 form a chain building on Phase 11. Phase 9 composes with Phase 8 (skip blur for occluded regions). Phase 15 composes with Phase 11 (smaller per-slot writes). Phases 16, 17, 18, 20, and 23 are fully independent. Phase 19 requires Phase 17. Phase 21 requires Phase 11. Phase 22 requires Phase 4. Phase 20 composes with Phase 12 for vsync-gap pre-rendering of scroll content.

---

## Benchmarking Strategy

Each phase must include before/after measurements on standardized test scenes. Proposed benchmark suite:

| Benchmark | Measures | Target |
|---|---|---|
| `bench_hover_500` | 500-view scene, toggle hover on 1 view, measure `set_root()` + `compute_layout()` | <0.2ms (Phase 1) |
| `bench_scroll_10k_list` | 10K-item list, continuous scroll, measure frame time | <2ms at 60 FPS |
| `bench_tree_5k_expanded` | 5K expanded tree nodes, measure frame time | <2ms (Phase 3) |
| `bench_dashboard_1_change` | 500-view dashboard, 1 widget value change, measure scene gen | <0.2ms (Phase 4) |
| `bench_static_text_200` | 200 text items, no changes, measure text pipeline | <0.1ms (Phase 5) |
| `bench_alloc_table_scroll` | 50×5 table, continuous scroll, measure allocation bytes/frame | <1 KB (Phase 2) |
| `bench_static_frame_upload` | 500-view static scene, measure write_buffer bytes/frame | <1 KB when nothing changed (Phase 7) |
| `bench_static_blur` | 3 backdrop blur regions, no content change, measure GPU time | 0ms blur cost when static (Phase 8) |
| `bench_occluded_content` | Fullscreen opaque overlay, measure render pass count and GPU fill | 0 passes for occluded content (Phase 9) |
| `bench_large_card_fill` | 50 cards (200×150), measure fragment shader time | ~80% reduction for cards above threshold (Phase 10) |
| `bench_persistent_buffer_hover` | 500-view scene, 1 hover, measure write_buffer bytes | 112 bytes per hover (Phase 11) |
| `bench_spring_animation_latency` | 30-frame spring, measure frame-start-to-present latency | <0.5ms for pre-rendered frames (Phase 12) |
| `bench_tile_cache_single_change` | 500-view scene, 1 widget, measure total GPU time | ~90% GPU time reduction vs full redraw (Phase 13) |
| `bench_style_indexed_table` | 1000-row table, measure instance buffer upload size | ~52% bandwidth reduction (Phase 15) |
| `bench_idle_power` | Static 500-view dashboard, measure frame requests over 10 seconds | 0 frames requested when idle (Phase 16) ✅ |
| `bench_gpu_timestamp_overhead` | 500-view scene with timestamp queries enabled vs disabled | <0.1ms overhead from instrumentation (Phase 17) |
| `bench_first_interaction` | Cold start, measure time from init to first hover response | <16ms, no pipeline compilation hitch (Phase 18) |
| `bench_p99_animation` | 30-frame spring with artificial CPU jitter, measure P99 frame time | P99 < 2× P50 (Phase 19) |
| `bench_fast_scroll_popIn` | 10K-item list, 5000px/s scroll velocity, measure blank frames | 0 blank frames at overscan boundary (Phase 20) |
| `bench_mapped_buffer_upload` | 500 instances, 1 dirty slot, measure upload latency | <50% of write_buffer latency (Phase 21) |
| `bench_transition_entry` | 200-widget panel slide-in, measure first 3 frame times | All 3 frames < 16ms (Phase 22) |
| `bench_edge_shimmer` | Slow spring convergence (last 10 frames), measure sub-pixel edge variance | <0.5px edge position variance frame-to-frame (Phase 23) |

Use `criterion` for statistical rigor. Report P50 and P99 to catch variance.

---

## Property Testing

Certain components have input spaces too large for hand-written tests and invariants that must hold across arbitrary inputs. These require `proptest`.

### Phase 1: Style Hashing (High Priority)

The style hash partitions the `Style` space into "layout-affecting" and "visual-only." A wrong partition causes either missed updates (stale layout) or unnecessary invalidation (performance regression). Both are silent bugs.

**Properties:**

```rust
// Two styles differing in any layout field must produce different hashes
proptest! {
    #[test]
    fn layout_field_changes_hash(
        base in arb_style(),
        field in arb_layout_field(),
        value in arb_field_value(),
    ) {
        let modified = base.with_field(field, value);
        prop_assert_ne!(base.layout_hash(), modified.layout_hash());
    }
}

// Two styles differing only in visual fields must produce the same hash
proptest! {
    #[test]
    fn visual_field_preserves_hash(
        base in arb_style(),
        field in arb_visual_field(),
        value in arb_field_value(),
    ) {
        let modified = base.with_field(field, value);
        prop_assert_eq!(base.layout_hash(), modified.layout_hash());
    }
}
```

This catches the subtle cases: "does changing `gap` from 8.0 to 8.5 change the hash?" (must) vs. "does changing `shadow` softness change the hash?" (must not). The field combinatorics are too large for manual coverage.

### Phase 1: Tree Diff Equivalence (Critical)

The most important correctness property in the entire plan. The incremental path must produce identical layout to a full rebuild — for all possible tree transitions.

**Properties:**

```rust
// Incremental layout == full rebuild for arbitrary tree pairs
proptest! {
    #[test]
    fn incremental_matches_full_rebuild(
        old_tree in arb_view_tree(1..200),
        new_tree in arb_view_tree(1..200),
    ) {
        let full = full_rebuild_layout(&new_tree);
        let incremental = incremental_layout(&old_tree, &new_tree);

        // Every node's position and size must match exactly
        for key in new_tree.all_keys() {
            prop_assert_eq!(
                full.get_layout(key),
                incremental.get_layout(key),
                "Layout mismatch for key {:?}", key
            );
        }
    }
}

// Diff operations ≤ actual structural differences (no over-invalidation)
proptest! {
    #[test]
    fn diff_is_minimal(
        old_tree in arb_view_tree(1..200),
        new_tree in arb_view_tree(1..200),
    ) {
        let ops = count_diff_operations(&old_tree, &new_tree);
        let actual_changes = count_actual_differences(&old_tree, &new_tree);
        prop_assert!(ops <= actual_changes + PROPAGATION_OVERHEAD);
    }
}
```

The arbitrary tree generator should produce trees with:
- Random branching factor (1-10 children)
- Mix of keyed and auto-keyed views
- Random styles with varying layout fields
- Insertions, deletions, reorders, and style-only changes between old and new

### Phase 4: Scene Fragment Cache Equivalence (High Priority)

Same correctness invariant as the tree diff — cached output must be identical to fresh generation.

**Properties:**

```rust
// Cached scene fragments == fresh generation
proptest! {
    #[test]
    fn cached_scene_matches_fresh(
        tree in arb_view_tree(1..100),
        interaction in arb_interaction_state(),
    ) {
        let fresh = generate_scene(&tree, &interaction);
        let cached = generate_scene_with_cache(&tree, &interaction, &mut cache);

        prop_assert_eq!(fresh.quads, cached.quads);
        prop_assert_eq!(fresh.text, cached.text);
    }
}

// Position delta applied to cached fragments == regeneration at new position
proptest! {
    #[test]
    fn position_delta_is_correct(
        fragment in arb_scene_fragment(),
        dx in -1000.0f32..1000.0,
        dy in -1000.0f32..1000.0,
    ) {
        let translated = fragment.with_position_delta(dx, dy);
        let regenerated = generate_fragment_at(
            &fragment.source_view,
            fragment.base_x + dx,
            fragment.base_y + dy,
        );

        for (a, b) in translated.quads.iter().zip(regenerated.quads.iter()) {
            prop_assert!((a.x - b.x).abs() < f32::EPSILON);
            prop_assert!((a.y - b.y).abs() < f32::EPSILON);
        }
    }
}
```

### What Doesn't Need Proptests

- **View recycling** (Phase 2): Pool acquire/release has trivial semantics. Unit tests suffice.
- **Tree view virtualization** (Phase 3): Visible-range math is simple arithmetic. Edge cases (boundary alignment, empty viewport, single item) are enumerable.
- **Text instance caching** (Phase 5): Content hash follows the same pattern as style hash but with fewer fields. If the Phase 1 hash proptest infrastructure exists, reuse it; otherwise unit tests are adequate.
- **Differential buffer upload** (Phase 5): Correctness is verifiable by comparing full upload output to partial upload output on a small fixed buffer.

---

## Tracing Instrumentation

Each phase introduces caching and skip-logic that is invisible by default. Without instrumentation, debugging performance regressions or stale-cache bugs requires printf archaeology. Add `tracing` spans and events at decision points — not on every view, but at the granularity where a developer investigating a performance issue would want to see what happened.

### Guiding Principle

Instrument **decisions**, not **data**. Log *why* something was skipped or invalidated, not the full contents of what was cached. A span around "diffed 500 views, 3 dirty" is informative. Logging 500 style hashes is overwhelming.

### Phase 1: Incremental Layout

```rust
// In set_root() — summary span for the entire diff
let _span = tracing::debug_span!("view_tree_diff",
    total_views = new_tree.view_count(),
).entered();

// After diff completes — single event with aggregate stats
tracing::debug!(
    created = stats.nodes_created,
    removed = stats.nodes_removed,
    style_updated = stats.styles_changed,
    unchanged = stats.cache_hits,
    "layout diff complete"
);

// On layout solve — only when dirty count is interesting
if dirty_count > 0 {
    tracing::debug!(dirty_nodes = dirty_count, "partial layout solve");
}
```

**Level guidance:** `debug` for per-frame summaries (filtered out in release builds). `trace` for per-node decisions (only enabled when actively debugging layout).

### Phase 2: View Recycling

```rust
// Pool-level stats, not per-acquire
tracing::debug!(
    pool_size = pool.len(),
    acquired = stats.acquired_this_frame,
    released = stats.released_this_frame,
    "view pool frame summary"
);
```

No per-view tracing — pool operations are too frequent. Only the per-frame summary matters.

### Phase 3: Tree View Virtualization

```rust
tracing::debug!(
    total_expanded = flat.len(),
    visible = last - first,
    first_visible = first,
    "tree view virtualization"
);
```

One event per build. Useful for catching "why is my tree slow?" — if `total_expanded` is 50K, that's the answer.

### Phase 4: Scene Fragment Caching

```rust
// Per-frame summary after scene generation
tracing::debug!(
    cache_hits = stats.fragments_reused,
    cache_misses = stats.fragments_regenerated,
    position_adjustments = stats.position_deltas_applied,
    "scene cache frame summary"
);

// Individual invalidation reasons at trace level
tracing::trace!(
    key = %key,
    reason = %reason,  // "style_changed" | "interaction_changed" | "children_changed"
    "scene fragment invalidated"
);
```

The summary is `debug`; individual invalidation reasons are `trace`. A developer diagnosing "why is scene gen slow this frame?" checks the summary. If the miss count is unexpectedly high, they enable `trace` to see which fragments are churning and why.

### Phase 5: GPU Text Caching

```rust
// Per-frame summary
tracing::debug!(
    text_items = total,
    cache_hits = hits,
    cache_misses = misses,
    upload_bytes = upload_size,
    upload_skipped = skipped,
    "text instance cache frame summary"
);
```

The `upload_skipped = true` event is particularly valuable — it confirms the zero-work fast path is actually firing.

### Integration with Existing Tracing

Lumina already uses `tracing` for frame timing and compositor phases. The new spans should nest under the existing hierarchy:

```
frame
├── view_tree_diff          (Phase 1)
│   └── partial_layout
├── scene_generation        (existing)
│   └── scene_cache         (Phase 4)
├── text_pipeline           (existing)
│   └── text_instance_cache (Phase 5)
└── compositor              (existing)
```

Use `debug_span!` (not `info_span!`) so the overhead is compiled out in release builds unless the subscriber is configured for debug level.

---

## Phase 6: Alpha Mask Coalescing ✅ (2026-03-28)

**Problem:** When a container has `overflow:hidden` + `corner_radius`, all its children inherit the same alpha mask. But because children have different `clip_rect` values (from nested `overflow:hidden`), they land in separate `ClippedQuadGroup`s. Each group gets its own RTT + mask render + blit cycle — identical mask, different content, N times the work.

A number input with 3 children generates 3 alpha-mask groups → 9 render passes. A complex app like lumina-builder with 20 rounded containers averaging 4 children each generates 240 render passes.

This is the architecture Core Animation, Skia, WebRender, and GTK4 all avoid: they render all children into a single offscreen layer, apply the mask once, and blit once.

**How it was missing:** The alpha mask implementation (Phases 7-9 of the compositor plan) was built per-group because groups are the natural unit of clipping. The optimization to coalesce groups sharing the same mask was deferred — but it's not optional, it's what every production compositor does.

### What Was Done

The compositor's `render_clipped_quad_groups` method now:

1. **Detects coalescable groups** in the prep phase: consecutive alpha-mask groups with matching masks (same bounds, corner radii, shape, feather) and no interleaved non-alpha-mask groups between them are merged into a `CoalescedMask` set sharing a single pool target and mask quad.

2. **Renders coalesced sets** as a single RTT pass with per-group scissor rects (the same pattern as non-stencil batching), one mask render, and one blit. Subsequent groups in the set are skipped in the rendering loop.

### Impact

| Metric | Before | After |
|--------|--------|-------|
| RTT renders per container | N (one per child group) | 1 |
| Mask renders per container | N | 1 |
| Blit passes per container | N | 1 |
| Pool targets per container | N | 1 |
| Render passes per container | 3N | 3 |

### Files Changed

- `src/compositor/compositor.rs` — coalescing logic in alpha-mask prep, modified rendering loop
- `src/compositor/compositor_tests.rs` — unit tests for `alpha_masks_match`

---

## Phase 7: Damage-Gated Buffer Uploads ✅ (2026-03-29)

**Problem:** The compositor re-uploads the entire quad buffer (`write_buffer()` at offset 0) every frame, even when nothing changed. For 500 views at 176 bytes per `QuadInstance`, that's ~88KB of unconditional PCIe bandwidth per frame. Text buffers have the same pattern — full re-upload regardless of changes.

The damage tracking system already knows *what* changed, but this information only becomes scissor rects at render time. It never flows back to prevent buffer uploads or quad collection.

**How Chrome does it:** Chrome's compositor tracks damage per composited layer. Undamaged layers skip both repaint and texture upload. The quad list is rebuilt only for damaged regions, and `glBufferSubData()` updates only the changed ranges.

**How Flutter does it:** Flutter's `Layer` tree caches `Picture` objects per `RenderObject`. Only dirty layers regenerate their display list. The GPU upload is implicit in Skia's drawing commands — unchanged layers reuse cached GPU state.

### Design

#### 7.1 Quad Buffer Diffing

After scene generation produces the new quad list, diff against the previous frame's list:

- **No changes:** Skip `write_buffer()` entirely. Reuse the GPU buffer as-is.
- **Localized changes:** Use `write_buffer()` with byte offset to update only the changed range. Requires stable quad ordering (achievable via view key ordering or z-index stability).
- **Structural changes (add/remove quads):** Fall back to full re-upload.

This requires Phase 4's scene fragment caching to be effective — without knowing *which* quads changed, diffing the full list is O(N) and may not be worth the comparison cost.

#### 7.2 Damage-Aware Quad Collection

The deeper optimization: don't collect quads for undamaged regions at all. Phase 4's scene fragment cache provides the mechanism — cached fragments for undamaged subtrees are emitted directly without traversal. Phase 7 extends this to the GPU upload: if the fragment cache emitted identical quads at identical positions, the corresponding buffer region is unchanged and need not be re-written.

#### 7.3 Expected Impact

| Scenario | Before | After |
|---|---|---|
| Static frame (nothing changed) | ~88KB write_buffer | 0 bytes (skip upload) |
| 1 widget hover change | ~88KB write_buffer | ~176 bytes (1 quad range) |
| Window resize | ~88KB write_buffer | ~88KB (full rebuild, same as today) |

---

## Phase 8: Blur Result Caching ✅ (2026-03-28)

**Problem:** Backdrop blur results are recomputed every frame. The `ExecutionContext` clears `blur_results_in_a` at the start of each frame and re-executes all blur passes unconditionally. For each blur region, this means multiple GPU passes (Kawase or dual-filter) producing the same output as the previous frame when neither the blur source content nor the region geometry changed.

A dialog with a backdrop blur costs ~0.5-2ms of GPU time per frame in perpetuity, even when the dialog and its background are completely static.

**How Chrome does it:** Composited layers cache their textures. A backdrop-filter layer stores both the input snapshot and the filtered output. The output is only regenerated when the input layer is damaged.

**How Skia does it:** `SkImageFilter` results are cached by the `SkImageFilterCache` (keyed by filter parameters + source bounds). Unchanged filter+source combinations return the cached GPU texture.

### Design

#### 8.1 Blur Texture Persistence

Instead of clearing blur results each frame, persist them in the `RegionBlurPool`. Each cached result is keyed by:

- Region index and bounds
- Blur parameters (algorithm, radius, linear_space)
- Content hash or damage state of the source region

When the render plan reaches a blur step, check if a valid cached result exists. If so, skip the blur passes and use the cached texture directly.

#### 8.2 Damage-Gated Invalidation

The damage tracking system already propagates damage through blur regions (expanding by blur radius). Use this: if a blur region's source has no damage, its cached result is still valid. If the source is damaged, invalidate and recompute.

This composes naturally with the existing `propagate_damage()` in the render executor — it already identifies which blur regions are affected by content changes.

#### 8.3 Expected Impact

| Scenario | Before | After |
|---|---|---|
| Static dialog with backdrop blur | 2-4 GPU passes per frame | 0 passes (cached) |
| Scrolling behind a blur region | 2-4 GPU passes (correct) | 2-4 GPU passes (source damaged, recompute) |
| 3 blur regions, 1 changes | 6-12 GPU passes | 2-4 GPU passes (only damaged region recomputed) |

---

## Phase 9: Occlusion Culling ✅ (2026-03-28)

**Problem:** `OcclusionTracker` and `OpaqueRegion` exist in `src/compositor/occlusion.rs` with a complete API (`add_opaque()`, `is_fully_occluded()`, `is_layer_visible()`), but the render pipeline never calls them. Fully occluded content — including expensive blur passes behind fullscreen dialogs — is rendered and discarded by the GPU's depth/stencil test or simply overdrawn.

**How Chrome does it:** The compositor marks layers as occluded during the draw quad pass. Occluded layers skip both texture upload and draw calls. This is critical for tabbed browsing — background tabs' composited layers are not drawn.

**How macOS does it:** `CALayer` participates in the system's occlusion notification system. Windows behind fullscreen windows receive `NSWindowDidChangeOcclusionState` and can stop rendering entirely.

**How Qt does it:** `QWidget` receives `QEvent::WindowBlocked` and `Show`/`Hide` events. `QQuickWindow` skips rendering for fully occluded windows.

### Design

#### 9.1 Wire Into Render Plan

During render plan execution, before each content step:

1. Feed opaque regions to the `OcclusionTracker` (front-to-back)
2. Before rendering a content region, check `is_fully_occluded()`
3. If occluded, skip the content render pass entirely

The occlusion check is O(N) where N is the number of opaque regions — typically small (< 10 for most UIs).

#### 9.2 Skip Occluded Blur Passes

The highest-value application: when a fullscreen opaque overlay (dialog, splash screen) covers the viewport, skip all blur passes for regions behind it. Blur is the most expensive per-region operation, and occluded blur is pure waste.

#### 9.3 Expected Impact

| Scenario | Before | After |
|---|---|---|
| Fullscreen dialog over blurred background | Background blur + content + dialog render | Dialog render only |
| Tabbed UI, inactive tab behind active tab | Both tabs rendered | Active tab only |
| Tooltip over complex content | Full content + tooltip | Tooltip + visible content edges |

---

## Phase 10: Interior Fill Elision ✅

**Status:** Complete. Implemented as a fragment shader early-out rather than the originally planned two-instance split, because Lumina uses painter's algorithm (no depth testing) which makes the two-instance approach produce overdraw without savings.

**Problem:** The SDF fragment shader evaluates the full branch tree — SDF distance, shadow, border, specular, inset, ripples, surface effects — for every pixel in the quad. For a 200×200px rounded rect with 8px corner radii, ~95% of pixels are deep interior where `dist << -aa_width`. These pixels produce `smoothstep() → 0.0` for every edge-dependent effect, but the GPU still evaluates every branch. The ALU cycles are wasted — the result is always just the fill color.

Path renderers (Skia, Vello) don't have this problem because they tessellate edges and fill interiors separately by construction. SDF renderers pay a uniform per-pixel cost regardless of distance from the edge. No SDF-based compositor has addressed this.

**Why it matters:** Fragment shader ALU is the primary bottleneck for fill-rate-limited scenes. A fullscreen rounded rect at 1920×1080 evaluates ~2M pixels through the full shader. With interior fill elision, ~1.9M of those pixels run a trivial flat-fill shader instead.

### Design

#### 10.1 Two-Draw Split

For each QuadInstance, compute a conservative **inner rect** — the largest axis-aligned rectangle fully inside the shape, shrunk by the maximum corner radius. This rect is guaranteed to have `dist < -aa_width` for every pixel.

Split each instance into two draws:

1. **Interior draw:** The inner rect, using a trivial shader that outputs `fill_color * material_blend` with no SDF evaluation. This shader is ~5 instructions vs ~50-200 for the full SDF.
2. **Edge draw:** The original quad, using the full SDF shader but with a scissor rect that excludes the inner rect (or equivalently, the edge band shader discards interior pixels via `if dist < -edge_threshold { output fill; return; }`).

**Vertex shader approach (preferred):** Compute the inner rect in the vertex shader. Emit the inner rect as a separate instance with a flag bit (`FLAG_INTERIOR_FILL`) in `material_flags`. The fragment shader branches on this flag:

```wgsl
if (flags & FLAG_INTERIOR_FILL) != 0u {
    return vec4<f32>(fill_color.rgb * fill_color.a, fill_color.a);
}
// ... full SDF evaluation for edge pixels
```

This adds 1 instance per shape but the interior instance's fragment shader is nearly free. The GPU's early-Z and warp occupancy handle the overlap correctly.

#### 10.2 Applicability Threshold

Only split instances larger than a threshold (e.g., 64×64 pixels). For small shapes, the interior rect is tiny and the overhead of the extra draw exceeds the savings. The threshold should be tunable per-platform (mobile GPUs benefit more than desktop discrete GPUs).

#### 10.3 Expected Impact

| Scenario | Before | After |
|---|---|---|
| Fullscreen rounded rect (1920×1080) | ~2M pixels × full shader | ~100K edge pixels × full shader + ~1.9M × trivial shader |
| 50 card components (200×150 each) | 1.5M pixels × full shader | ~200K edge + ~1.3M trivial |
| Small buttons (80×32) | 128K pixels × full shader | No split (below threshold), same as today |

#### 10.4 Implementation Steps

1. **Add `FLAG_INTERIOR_FILL` bit** to the flags field in `QuadInstance`.
2. **Compute inner rect dimensions** in `convert_quads()` — shrink by max corner radius per axis.
3. **Emit two instances** for shapes above the size threshold: original + inner rect with fill flag.
4. **Add fast path** to fragment shader: check flag, return fill color immediately.
5. **Benchmark:** Measure fragment shader time on a fullscreen card grid before/after.

#### 10.5 Implementation (Actual)

The two-instance split (steps 1-3) was not implemented because Lumina uses painter's algorithm with no depth buffer. Without depth testing, the interior instance's pixels would be overdrawn by the edge instance's full shader, producing zero net savings. Instead, the optimization was implemented as a **fragment shader early-out**:

1. **Hoisted `textureSample`** before the SDF computation to maintain WebGPU uniform control flow compliance, allowing early returns after the SDF.
2. **Moved fill color computation** (base + texture + gradient) before the effects pipeline, so the correct fill is available for the early return.
3. **Added interior fill elision check** after SDF + fill_color: for pixels where `dist < -(aa_width * 2.0 + inset_reach + border_width)` and no interior-dependent effects are active (ripple, reveal, surface, specular, fresnel, dynamic lighting), returns the fill color immediately — skipping shadow SDF, border compositing, and all conditional effect evaluations. The threshold includes `border_width` because borders extend inward from the edge; without it, interior pixels in the border zone would be incorrectly elided. The output is non-premultiplied, matching `blend_over`'s output format — premultiplied output would cause semi-transparent fills (e.g. hover overlays) to appear nearly invisible due to double-multiplication by the GPU blend state.
4. **Opaque-fill safety check** ensures semi-transparent fills with shadow are not elided (shadow bleeds through transparency).

**Files changed:**
- `src/backend/shaders/sdf.wgsl` — fragment shader restructuring + interior fill elision block
- `tests/visual/interior_fill.rs` — 5 correctness tests (opaque card, shadow card, transparent+shadow, specular, card grid)
- `tests/performance.rs` — `bench_large_card_fill` benchmark (50 cards at 200×150)

This approach achieves the same goal with simpler implementation: no additional instances, no flag infrastructure, no depth testing requirement. The early-out fires automatically for all qualifying shapes regardless of size.

---

## Phase 11: Persistent Instance Buffer

**Problem:** The compositor writes the entire instance buffer from offset 0 every frame — `queue.write_buffer(buffer, 0, all_instances)`. For 500 views at 112 bytes each, that's 56KB of PCIe bandwidth per frame even when only 1 instance changed (a hover state). The CPU also copies the full buffer into `scaled_quad_buffer` regardless of changes.

No production compositor maintains per-element GPU buffer identity across frames. Chrome caches at the layer texture level. Flutter caches at the picture level. Neither has the concept of "instance slot 42 hasn't changed since last frame."

Lumina's 1:1 mapping between View and QuadInstance makes stable GPU slots natural. Each view has a key; each key maps to a buffer slot. The buffer persists across frames.

### Design

#### 11.1 Stable Slot Mapping

Maintain a `HashMap<ViewKey, SlotIndex>` that maps view keys to GPU buffer slots. The GPU buffer is allocated once and grows as needed (doubling, like a Vec). Slots are reused via a free-list when views are removed.

```rust
struct PersistentInstanceBuffer {
    buffer: wgpu::Buffer,
    slot_map: HashMap<Cow<'static, str>, u32>,  // view key → slot index
    free_list: Vec<u32>,                         // recycled slots
    capacity: u32,                               // total slots
    dirty_slots: Vec<u32>,                       // changed this frame
}
```

#### 11.2 Delta Upload

Each frame, `convert_quads()` produces the new instance list. Compare against slot contents:

- **Unchanged slot:** Skip. The GPU buffer already has the correct data.
- **Changed slot:** Add to `dirty_slots`. Write only that slot's 112 bytes via `queue.write_buffer(buffer, slot * 112, &instance)`.
- **New slot:** Allocate from free-list or grow buffer. Write and add to dirty list.
- **Removed slot:** Return to free-list. No GPU write needed (slot won't be drawn).

For the hover case: 1 dirty slot → 112 bytes uploaded instead of 56KB.

#### 11.3 Draw Range Management

The draw call uses `draw(0..6, 0..instance_count)`. With a persistent buffer and free-list holes, instances may not be contiguous. Options:

- **Compaction:** Periodically compact the buffer (move instances to fill holes). Amortized O(1) per frame.
- **Indirect draw:** Use `draw_indirect` with a compute-shader-maintained instance list. More complex but avoids compaction.
- **Ignore holes:** Small gaps don't matter — the vertex shader can skip instances with a `disabled` flag. Simplest approach, works until fragmentation exceeds ~20%.

#### 11.4 Expected Impact

| Scenario | Before | After |
|---|---|---|
| 500 views, 1 hover change | 56KB write_buffer | 112 bytes write_buffer |
| 500 views, static frame | 56KB write_buffer | 0 bytes (no dirty slots) |
| 500 views, full rebuild | 56KB write_buffer | 56KB (same, all slots dirty) |
| Scrolling list, 20 items change | 56KB write_buffer | 2.2KB write_buffer |

#### 11.5 Implementation Steps

1. **Add `PersistentInstanceBuffer`** to compositor state.
2. **Map view keys to slots** during `convert_quads()`.
3. **Diff against previous frame** and collect dirty slots.
4. **Write only dirty slots** via offset `write_buffer()` calls.
5. **Handle free-list and growth** for view additions/removals.
6. **Benchmark:** Measure write_buffer bytes/frame on a 500-view dashboard with 1 widget changing.

---

## Phase 12: Speculative Frame Pre-Rendering

**Problem:** Spring animations are deterministic pure functions — `spring_step(position, velocity, target, transition, dt)` depends only on its inputs and has no side effects. When a spring animation starts, every future frame until convergence is mathematically determined. Yet the compositor computes each frame reactively at vsync time: wait for vsync → update springs → layout → scene gen → GPU upload → render → present.

The vsync gap (time between presenting a frame and the next vsync) is idle. On a 60Hz display with 4ms render time, there's ~12ms of idle time per frame. This time could be used to pre-compute the next frame.

No production compositor does this because their animation systems aren't pure. CSS transitions depend on layout. Flutter animations can be interrupted by gestures mid-frame. Lumina's springs are hermetic — the only thing that changes them is a new target value from user input.

### Design

#### 12.1 Pre-Compute During Vsync Gap

After presenting frame N:

1. **Predict frame N+1's spring state:** Advance all active springs by `1/display_hz` seconds.
2. **Generate frame N+1's instance data:** Run `convert_quads()` with predicted spring positions.
3. **Upload to GPU:** Write predicted instances to a secondary buffer (double-buffered).
4. **At vsync N+1:** If no input events arrived since frame N, present from the pre-computed buffer (just a blit or draw from the secondary buffer). If input arrived, discard and compute fresh.

#### 12.2 Input Event Cancellation

The pre-computed frame is speculative. If user input arrives between frame N and N+1 (mouse move, key press), the pre-computed state may be wrong. Detection is simple: check an atomic flag set by the event loop. If set, fall back to the normal reactive pipeline.

For pure animations (no user interaction), the pre-computed frame is always correct. For hover animations (cursor-driven), the pre-computed frame is correct as long as the cursor didn't move — which is common during spring convergence (the cursor stopped, the animation is settling).

#### 12.3 Multi-Frame Lookahead

Springs converge over ~20-30 frames. Pre-computing 2-3 frames ahead during a single vsync gap is feasible (instance data generation is ~0.5ms). Store a small queue of pre-computed frames. Present them in sequence, skipping the full pipeline for each one.

This transforms animation rendering from O(N × pipeline_cost) to O(1 × pipeline_cost + N × present_cost), where present_cost is near-zero (buffer swap or blit).

#### 12.4 Expected Impact

| Scenario | Before | After |
|---|---|---|
| 30-frame spring animation, no input | 30 × full pipeline (~4ms each) | 1 × full pipeline + 29 × blit (~0.1ms each) |
| Hover animation, cursor stationary | Full pipeline per frame | Pre-computed, blit per frame |
| Hover animation, cursor moving | Full pipeline per frame | Pre-compute discarded, full pipeline (same as today) |
| Complex dashboard, 5 springs active | 5 × scene gen per frame | 1 × scene gen + pre-computed instances |

#### 12.5 Implementation Steps

1. **Add spring state snapshot** — capture all active spring states after frame N.
2. **Add pre-compute worker** — during vsync gap, advance springs and generate instances.
3. **Double-buffer instances** — pre-computed instances go to a secondary buffer.
4. **Input cancellation flag** — atomic bool set by event loop, checked before presenting pre-computed frame.
5. **Benchmark:** Measure frame time distribution for a 30-frame spring animation before/after.

---

## Phase 13: Tile-Based Content Caching

**Problem:** Damage tracking produces scissor rects that clip fragments, but the GPU still sets up all draw calls, binds all pipeline state, and the vertex shader processes all instances. For a 1920×1080 viewport with one changed button, scissor saves ~95% of fragment work but 100% of draw setup and vertex processing still happens.

WebRender (Mozilla) pioneered tile-based caching for CSS rendering, but no other UI toolkit has adopted it. Lumina's SDF architecture makes it uniquely suited: SDFs evaluate per-pixel relative to shape center, not relative to tile boundaries, so tile edges don't create visual artifacts. Path renderers must handle anti-aliased edges at tile boundaries carefully; SDFs are seamless.

### Design

#### 13.1 Tile Grid

Divide the viewport into fixed-size tiles (e.g., 256×256 pixels). Each tile is backed by a cached texture. Track which instances overlap which tiles — trivial with Phase 11's stable slot mapping.

```rust
struct TileCache {
    tiles: Vec<CachedTile>,       // grid of tiles covering viewport
    tile_size: u32,               // pixels per tile edge (power of 2)
    columns: u32,                 // tiles across viewport
    rows: u32,                    // tiles down viewport
}

struct CachedTile {
    texture: wgpu::Texture,       // cached rendered content
    instance_set: HashSet<u32>,   // slot indices of overlapping instances
    valid: bool,                  // false if any instance changed
}
```

#### 13.2 Per-Tile Invalidation

When an instance changes (from Phase 11's dirty slot tracking), invalidate all tiles it overlaps. The overlap test is an AABB-vs-tile-grid intersection — O(1) per instance.

For unchanged tiles, skip rendering entirely. Don't set up draw calls, don't bind pipeline state, don't invoke the vertex shader. Composite the cached tile texture directly into the final framebuffer.

#### 13.3 Tile Rendering

For invalidated tiles, render only the instances that overlap that tile:

1. Set scissor rect to the tile bounds
2. Set up SDF pipeline once
3. Draw only the instances in the tile's `instance_set`
4. Store result in the tile's cached texture

This requires drawing subsets of the instance buffer — achievable with indirect draws or by maintaining per-tile instance lists.

#### 13.4 Composition

The final frame is composed by blitting cached tile textures. For a mostly-static UI, this is ~30 tile blits (1920×1080 / 256×256 ≈ 32 tiles) instead of 500 SDF instance draws.

#### 13.5 Expected Impact

| Scenario | Before | After |
|---|---|---|
| 1920×1080, 1 button hover | 500 instance draws + scissor | ~2 tile re-renders + 30 tile blits |
| Static dashboard | 500 instance draws | 0 re-renders + 30 tile blits |
| Full scroll | 500 instance draws | ~30 tile re-renders (all invalidated, same as today) |
| Window resize | 500 instance draws + clear | Tile grid rebuilt, all tiles re-rendered |

#### 13.6 Implementation Steps

1. **Add `TileCache`** to compositor resources.
2. **Track instance-to-tile mapping** — update on instance add/move/remove.
3. **Invalidate tiles** when their instance set changes (from Phase 11 dirty slots).
4. **Render invalidated tiles** to cached textures.
5. **Composite tiles** into final framebuffer via blit.
6. **Handle tile grid resize** on viewport size changes.
7. **Benchmark:** Measure total GPU time on a 500-view dashboard with 1 widget changing.

---

## Phase 14: Predictive Damage

**Problem:** Damage is computed reactively — after a state change, the system asks "what changed?" and computes damage regions. This introduces a 1-frame latency in damage propagation and prevents pre-scheduling of GPU work for the damaged regions.

Springs provide velocity. Velocity predicts where an element will be next frame. This makes damage predictable before the state change happens.

No compositor does this because it requires deterministic animation, which most frameworks don't have. CSS transitions depend on layout recalculation. Flutter animations can be interrupted by gestures. Lumina's springs are pure functions of `(position, velocity, target, transition, dt)` — the next state is fully determined by the current state.

### Design

#### 14.1 Velocity-Based Damage Prediction

After frame N renders, for each active spring:

1. Read current `(position, velocity)`.
2. Compute predicted position at `t + dt` via `spring_step()`.
3. Compute the bounding box union of current and predicted position.
4. Mark tiles overlapping this bounding box as "predicted dirty."

At frame N+1, the predicted dirty set is already computed. If no new input arrived, it's exact. If input arrived, augment with additional damage from the input-driven state change.

#### 14.2 Pre-Scheduled GPU Work

With predictive damage, the compositor can pre-schedule GPU work during the vsync gap:

1. Identify predicted dirty tiles (from Phase 13)
2. Pre-allocate command buffer space for those tiles
3. Pre-bind pipeline state for the predicted draw calls
4. At vsync, execute the pre-scheduled work (or discard if input invalidated predictions)

#### 14.3 Composing with Phase 12

Predictive damage tells Phase 12 (speculative frame rendering) exactly which tiles to pre-render. Instead of pre-rendering the entire frame, pre-render only the predicted dirty tiles. This reduces pre-computation cost proportionally.

#### 14.4 Expected Impact

| Scenario | Before | After |
|---|---|---|
| Spring animation, 1 element moving | Damage computed at vsync, then rendered | Damage predicted during previous vsync gap; rendering starts immediately |
| 5 simultaneous spring animations | 5 damage computations at vsync | 5 predictions pre-computed; tile pre-scheduling ready |
| Input event arrives during animation | Damage computed from input + animation | Predicted damage augmented with input damage (no wasted prediction) |

#### 14.5 Implementation Steps

1. **Add `PredictedDamage`** — stores predicted dirty regions/tiles from spring velocities.
2. **Compute predictions** in post-frame phase using `spring_step()` lookahead.
3. **Pre-invalidate tiles** based on predictions.
4. **Integrate with Phase 12** — limit speculative rendering to predicted dirty tiles.
5. **Benchmark:** Measure frame-start-to-first-pixel latency for spring animations before/after.

---

## Phase 15: Style-Indexed Instancing ✅

**Problem:** Each `QuadInstance` is 112 bytes. In a typical list/table UI, many instances share the same visual style (color, corner radii, material flags, exposure) but differ only in position and size. A 100-item list with 5 column styles uploads 11.2KB of instance data, but ~6KB of that is duplicated appearance data.

No production compositor has this specific optimization because most don't use uniform per-element instance data. Path renderers (Skia) encode shapes as paths with shared paint objects. Retained-mode toolkits (Flutter, Qt) cache at the widget/layer level. Lumina's instanced-quad architecture creates a unique opportunity for style indirection.

### Design

#### 15.1 Style Table

Extract appearance-only fields from `QuadInstance` into a shared style table stored in a GPU storage buffer:

```rust
// Per-style (stored in storage buffer, deduplicated)
struct InstanceStyle {          // ~64 bytes
    color: [f32; 4],            // 16 bytes
    radii: [f32; 4],            // 16 bytes
    material_flags: [u32; 4],   // 16 bytes
    exposure: f32,              // 4 bytes
    _padding: [f32; 3],         // 12 bytes (alignment)
}

// Per-instance (stored in vertex buffer, one per quad)
struct CompactInstance {         // ~52 bytes
    position: [f32; 3],         // 12 bytes
    size: [f32; 2],             // 8 bytes
    rotation: [f32; 4],         // 16 bytes
    scale: [f32; 3],            // 12 bytes
    style_id: u32,              // 4 bytes (index into style table)
}
```

#### 15.2 Style Deduplication

During `convert_quads()`, hash the appearance fields. Identical styles share a `style_id`. The style table is typically small (< 100 entries for most UIs) and changes rarely.

The vertex shader fetches the style from the storage buffer using `style_id`:

```wgsl
@group(1) @binding(3) var<storage, read> styles: array<InstanceStyle>;

@vertex fn vs_main(...) -> VertexOutput {
    let style = styles[instance.style_id];
    // ... use style.color, style.radii, etc.
}
```

#### 15.3 Bandwidth Savings

| Scenario | Before (112 bytes/instance) | After (52 bytes/instance + styles) |
|---|---|---|
| 100-item list, 5 styles | 11.2 KB | 5.2 KB + 320 bytes = 5.5 KB (51% reduction) |
| 1000-item table, 20 styles | 112 KB | 52 KB + 1.3 KB = 53.3 KB (52% reduction) |
| 50 unique widgets | 5.6 KB | 2.6 KB + 3.2 KB = 5.8 KB (no improvement) |

The optimization is most effective for repeated-style UIs (lists, tables, grids) and least effective for fully unique layouts. The style table adds a storage buffer fetch in the vertex shader, but this is L1-cached after the first access per style.

#### 15.4 Composing with Phase 11

Phase 11's persistent instance buffer benefits directly: smaller instances mean smaller dirty-slot writes (52 bytes instead of 112) and lower total buffer size. The style table changes rarely and can be uploaded once.

#### 15.5 Implementation Steps

1. **Define `InstanceStyle` and `CompactInstance`** structs with proper WGSL alignment.
2. **Add style deduplication** to `convert_quads()` — hash appearance fields, build style table.
3. **Add style storage buffer** to compositor resources, bind in the SDF pipeline.
4. **Modify vertex shader** to fetch style from storage buffer via `style_id`.
5. **Update `PersistentInstanceBuffer`** (Phase 11) to use `CompactInstance` size.
6. **Benchmark:** Measure write_buffer bytes/frame and vertex shader time on a 1000-row table.

---

## Phase 16: Idle Frame Suppression ✅

> **Status: Complete.** Implemented in lumina (`src/engine/activity.rs`) and integrated into lumina-ui (`src/app.rs`). All lumina-ui apps get idle suppression automatically. A `continuous_redraw()` builder toggle disables it for debugging/benchmarking. Sub-pixel convergence snap is applied to 2D `Spring` only (not `Spring1D`, which also animates normalized 0–1 blend factors where a 0.5px threshold would cause visible jumps). Cursor blink uses `WaitUntil` for 500ms phase scheduling instead of continuous rendering. `MainThreadSender` wakes the event loop via `EventLoopProxy` so background task callbacks are processed during idle.

**Problem:** The render loop runs at the display refresh rate continuously. A static dashboard with no animations, no input events, and no signal changes renders 60–240 identical frames per second. The damage tracker produces empty damage, but the loop still wakes, checks, and submits. On WASM, `requestAnimationFrame` fires continuously, consuming 5–15% CPU even at rest. On laptops and Steam Deck, this is pure battery waste.

No production UI compositor fully solves this. Flutter has a "needs paint" flag but still ticks its animation controller. Qt suppresses updates for static QWidgets but re-renders the entire window on any exposure event. Electron inherits Chromium's compositor, which always runs at refresh rate when the window is visible.

**Why it matters:** Battery life on portable devices. A Lumina app should be indistinguishable from a native app in power consumption when idle. This is the single biggest quality-of-life improvement for portable hardware.

### Design

#### 16.1 Activity Detection

Define a frame as **idle** when all of the following are true:

- No springs are active (all converged — `velocity.abs() < threshold && distance_to_target.abs() < threshold`)
- No input events arrived since the last frame (mouse, keyboard, touch)
- No signals changed since the last frame (no `set()` calls on any `Signal`)
- No pending timers or deferred callbacks
- No active RTT invalidations (scroll content is stable)

Track this with a single `AtomicBool` set by the event loop and signal system, cleared at frame start.

```rust
struct ActivityState {
    active_springs: AtomicU32,      // count of non-converged springs
    input_pending: AtomicBool,      // set by event loop on any input
    signals_dirty: AtomicBool,      // set by Signal::set()
    timers_pending: AtomicBool,     // set by timer system
}

impl ActivityState {
    fn needs_frame(&self) -> bool {
        self.active_springs.load(Ordering::Relaxed) > 0
            || self.input_pending.load(Ordering::Relaxed)
            || self.signals_dirty.load(Ordering::Relaxed)
            || self.timers_pending.load(Ordering::Relaxed)
    }
}
```

#### 16.2 Frame Request Suppression

When `needs_frame()` returns false:

- **Native (winit):** Don't call `window.request_redraw()`. The event loop remains alive for input events — `Event::WindowEvent` wakes it — but no rendering occurs. On the next input event or signal change, call `request_redraw()` to restart rendering.

- **WASM:** Don't call `requestAnimationFrame()`. Set up a one-shot listener that re-registers the animation callback on the next input event. This drops CPU usage to effectively 0% when idle.

- **DRM/KMS:** Stop issuing `page_flip` requests. The last frame remains on-screen (CRTCs hold the last buffer).

#### 16.3 Convergence Rate Reduction

During the final frames of a spring animation, position changes are sub-pixel (< 0.5px per frame). These movements are invisible at the display's pixel grid. Instead of maintaining full refresh rate during convergence:

1. When all active springs have `|velocity| < low_threshold` (e.g., position change < 1px/frame), drop to half refresh rate (e.g., 60Hz → 30Hz).
2. When all springs have `|velocity| < sub_pixel_threshold` (< 0.25px/frame), snap to target and enter idle.

The snap threshold is configurable per-spring via `Transition`. Aggressive snapping (INSTANT, SNAPPY) already converges fast. This primarily helps GENTLE and BOUNCY transitions that overshoot and ring for many frames at sub-pixel amplitudes.

#### 16.4 Expected Impact

| Scenario | Before | After |
|---|---|---|
| Static dashboard, 60Hz display | 60 frames/sec rendered | 0 frames/sec |
| Static dashboard, WASM | ~5-15% CPU at rest | ~0% CPU |
| Spring convergence tail (last 10 frames) | 10 frames at full rate | ~3 frames at half rate, then snap to idle |
| User starts typing after idle | First keystroke frame: ~4ms (already hot) | First keystroke frame: ~6ms (pipeline re-warmed) |
| Battery impact (laptop, dashboard app) | Display-rate GPU submissions | Zero GPU submissions when idle |

**Risk:** The first frame after idle may be slower than steady-state due to GPU power state transitions (the GPU may clock down during idle). Mitigate by accepting one warm-up frame and pre-requesting redraw slightly before it's needed (e.g., on `CursorEntered` before any click/move). Profile the wake-from-idle penalty on target hardware.

#### 16.5 Implementation Steps

1. **Add `ActivityState`** to the engine. Wire `active_springs` count from animation system.
2. **Wire `signals_dirty`** into `Signal::set()`. Clear at frame start.
3. **Gate `request_redraw()`** on `needs_frame()` in the event loop.
4. **WASM path:** Replace continuous `requestAnimationFrame` with event-driven re-registration.
5. **Add convergence rate reduction** to the spring tick loop.
6. **Benchmark:** Measure CPU usage and frame count over 10 seconds of idle on native and WASM.

---

## Phase 17: GPU Timestamp Profiling ✅

**Problem:** All performance measurements in the plan are CPU-side (`Instant::now()` around render calls). CPU-side timing measures *submission* time, not *execution* time. `queue.write_buffer()` returns immediately. `encoder.finish()` records commands but doesn't execute them. `queue.submit()` hands the command buffer to the driver, which may buffer it further. The actual GPU work happens asynchronously, potentially one or more frames later.

This means every benchmark number in Phases 10–15 is measuring the wrong thing. A "2ms frame render" might be 0.5ms of CPU submission + 4ms of GPU execution that doesn't show up until the next frame's present call blocks. Without GPU timestamps, optimizations that shift work from CPU to GPU (like compute shader culling) appear faster while making actual frame delivery slower.

**Why it matters:** You can't optimize what you can't measure. GPU timestamps are the foundation that makes every other optimization's benchmarks trustworthy. This phase should be implemented before measuring any GPU-side optimization.

### Design

#### 17.1 Timestamp Query Pool

wgpu supports `wgpu::Features::TIMESTAMP_QUERY` on Vulkan, Metal, and DX12. WebGPU support is behind a flag but shipping in Chrome.

```rust
struct GpuTimestamps {
    query_set: wgpu::QuerySet,
    resolve_buffer: wgpu::Buffer,    // GPU-side, written by resolve_query_set
    readback_buffer: wgpu::Buffer,   // MAP_READ, copied from resolve_buffer
    capacity: u32,                   // max timestamp pairs
    active_queries: u32,             // used this frame
    labels: Vec<&'static str>,      // human-readable names for each pair
}
```

Each render pass is bracketed by two timestamps (begin/end). The difference, multiplied by `Queue::get_timestamp_period()`, gives nanosecond-precision GPU execution time.

#### 17.2 Per-Pass Instrumentation

Instrument the major pipeline stages:

| Pass | Timestamps | What it measures |
|---|---|---|
| SDF render | begin/end | Shape rasterization cost |
| Blur downsample | begin/end per iteration | Per-iteration blur cost |
| Blur upsample | begin/end per iteration | Per-iteration upsample cost |
| Text render | begin/end | Glyph atlas rendering cost |
| Alpha mask RTT | begin/end | Offscreen rounded-corner render cost |
| Composite blit | begin/end | Final composition cost |
| Total frame | first begin / last end | End-to-end GPU frame time |

Timestamp pairs are written during command encoding. After submission, the resolve buffer is copied to the readback buffer. On the *next* frame (to avoid pipeline stalls), the readback buffer is mapped and the timestamps are read.

```rust
impl GpuTimestamps {
    fn begin_pass(&mut self, encoder: &mut CommandEncoder, label: &'static str) {
        encoder.write_timestamp(&self.query_set, self.active_queries * 2);
        self.labels.push(label);
    }

    fn end_pass(&mut self, encoder: &mut CommandEncoder) {
        encoder.write_timestamp(&self.query_set, self.active_queries * 2 + 1);
        self.active_queries += 1;
    }

    fn resolve(&self, encoder: &mut CommandEncoder) {
        encoder.resolve_query_set(&self.query_set, 0..self.active_queries * 2,
                                  &self.resolve_buffer, 0);
        encoder.copy_buffer_to_buffer(&self.resolve_buffer, 0,
                                      &self.readback_buffer, 0,
                                      (self.active_queries * 2 * 8) as u64);
    }
}
```

#### 17.3 Tracing Integration

Surface GPU timings through the existing `tracing` infrastructure:

```rust
// After readback on the following frame
for (label, begin, end) in previous_frame_timestamps {
    let gpu_us = (end - begin) as f64 * timestamp_period_ns / 1000.0;
    tracing::debug!(gpu_us = gpu_us, "{label}");
}

// Frame-level summary
tracing::debug!(
    gpu_frame_us = total_gpu_us,
    cpu_submit_us = cpu_submit_us,
    gpu_cpu_ratio = total_gpu_us / cpu_submit_us,
    "frame GPU timing"
);
```

The `gpu_cpu_ratio` is particularly diagnostic: a ratio > 2.0 means GPU is the bottleneck and CPU-side optimizations won't help. A ratio < 0.5 means CPU is the bottleneck and fragment shader optimizations (Phase 10) won't help.

#### 17.4 Frame Timeline Visualization

Expose GPU timestamps through the MCP dev server as a structured timeline:

```json
{
  "frame": 1042,
  "cpu_submit_us": 450,
  "gpu_total_us": 2100,
  "passes": [
    {"label": "sdf_render", "gpu_us": 1200, "instances": 500},
    {"label": "blur_down_0", "gpu_us": 180},
    {"label": "blur_down_1", "gpu_us": 90},
    {"label": "blur_up_0", "gpu_us": 95},
    {"label": "blur_up_1", "gpu_us": 185},
    {"label": "text_render", "gpu_us": 250, "glyphs": 1200},
    {"label": "composite", "gpu_us": 100}
  ]
}
```

This enables the MCP `get_frame_stats` tool to report GPU-accurate timing, not CPU-side estimates.

#### 17.5 Graceful Degradation

On platforms where `TIMESTAMP_QUERY` is unavailable (older WebGPU, some mobile GPUs):

- Fall back to CPU-side timing (current behavior).
- Log a warning at init: "GPU timestamps unavailable — performance metrics are CPU-side estimates."
- Feature-gate the timestamp infrastructure behind a `gpu-profiler` feature to avoid query set allocation overhead when not needed.

#### 17.6 Implementation Steps

1. **Add `GpuTimestamps`** to compositor resources. Check `Features::TIMESTAMP_QUERY` at init.
2. **Instrument render passes** in `compositor/render.rs` with begin/end timestamp calls.
3. **Resolve and readback** at end of frame. Read previous frame's timestamps at start of next frame.
4. **Emit tracing events** with GPU timing data.
5. **Add MCP endpoint** for frame timeline data.
6. **Benchmark:** Measure overhead of timestamp queries (query set creation + resolve + readback copy). Target: <0.1ms per frame.

---

## Phase 18: Shader Pipeline Warmup

**Problem:** wgpu pipeline compilation happens lazily on first use. The first frame that exercises a particular pipeline variant (blur, feedback, text-with-effects, specific material flag combinations) pays a driver-side compilation cost of 5–50ms depending on the GPU and driver. This manifests as a visible hitch on first interaction — the first hover, the first blur transition, the first text selection.

Impeller (Flutter) solved this by pre-compiling all shader variants at build time. Chrome pre-warms commonly-used pipeline states during initialization. Most native apps never notice because their shader complexity is low. Lumina's SDF pipeline has enough material flag permutations that cold-path compilation is a real risk.

**Why it matters:** First-interaction latency defines the user's initial impression. A 30ms hitch on the first hover effect makes the app feel unfinished. This is cheap to implement and eliminates an entire category of perceived jank.

### Design

#### 18.1 Pipeline Variant Enumeration

Identify all pipeline variants that can be triggered by user interaction:

| Variant | Trigger |
|---|---|
| SDF pipeline (base) | Any shape rendering |
| SDF + gradient | First gradient-styled element |
| SDF + texture | First image/texture |
| Blur downsample | First backdrop blur |
| Blur upsample | First backdrop blur |
| Text pipeline | First text render |
| Styled text pipeline | First text with effects |
| Feedback pipeline | First feedback transform |
| Alpha mask pipeline | First overflow:hidden with corner_radius |
| Composite pipeline | First multi-pass composition |

Most of these are used on the first frame of any real app. The risk is variants gated by interaction (blur on hover, feedback on scroll) that don't appear until the user acts.

#### 18.2 Invisible Warmup Frame

During `Renderer::new()` or `Compositor::new()`, after GPU resources are initialized but before the window is shown:

1. Create a 1×1 pixel offscreen render target.
2. Render one instance of each pipeline variant to it:
   - One SDF quad with gradient + texture flags set
   - One blur pass (downsample + upsample)
   - One text instance
   - One styled text instance
   - One alpha mask pass
   - One feedback pass
   - One composite blit
3. Submit and wait for completion (`device.poll(Maintain::Wait)`).
4. Discard the render target.

Total cost: ~50–200ms on first init (one-time), but this happens before the window is visible, so the user sees nothing. The alternative is paying this cost spread across the first few interactions, which feels janky.

```rust
impl Compositor {
    fn warmup_pipelines(&self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let target = device.create_texture(&wgpu::TextureDescriptor {
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            format: self.surface_format,
            usage: TextureUsages::RENDER_ATTACHMENT,
            // ...
        });

        let mut encoder = device.create_command_encoder(&Default::default());

        // One draw per pipeline variant, minimal geometry
        self.render_warmup_frame(&mut encoder, &target.create_view(&Default::default()));

        queue.submit(std::iter::once(encoder.finish()));
        device.poll(wgpu::Maintain::Wait);
    }
}
```

#### 18.3 Async Compilation on WebGPU

WebGPU provides `createRenderPipelineAsync()` which compiles shaders without blocking the main thread. Use this proactively during init:

1. Kick off async compilation for all pipeline variants during `Compositor::new()`.
2. Track completion via `Promise`/`JsFuture`.
3. If a pipeline variant is needed before its async compilation finishes, fall back to synchronous `createRenderPipeline()` (same behavior as today, but rare because most variants finish compiling during the init sequence).

```rust
#[cfg(target_arch = "wasm32")]
async fn warmup_pipelines_async(device: &wgpu::Device) {
    let futures: Vec<_> = pipeline_descriptors()
        .map(|desc| device.create_render_pipeline_async(&desc))
        .collect();

    // All compile in parallel
    futures::future::join_all(futures).await;
}
```

#### 18.4 Expected Impact

| Scenario | Before | After |
|---|---|---|
| First hover triggering blur | 5–50ms hitch | Smooth (pipeline pre-compiled) |
| First text render | 2–10ms hitch | Smooth |
| App startup time | Fast (no warmup) | +50–200ms init (before window visible) |
| WASM first paint | Variable compilation hitches | Async compilation during init; smooth first paint |

**Risk:** The warmup adds to initialization time. On fast GPUs (discrete desktop), this is <50ms and imperceptible. On slow GPUs (integrated mobile, WebGPU), it could be 200ms+. Mitigate by running warmup on a background thread (native) or async (WASM), and showing the window as soon as the base SDF pipeline is ready — other variants compile in background.

#### 18.5 Implementation Steps

1. **Enumerate pipeline variants** used by the compositor.
2. **Add `warmup_pipelines()`** to `Compositor::new()`. Render one instance of each variant to a 1×1 target.
3. **Add async path for WASM** using `createRenderPipelineAsync`.
4. **Benchmark:** Measure time-to-first-hover-response with and without warmup. Target: 0ms compilation hitch on first interaction.

---

## Phase 19: Frame Budget Management

**Problem:** P50 frame time is a vanity metric. Users perceive P99. A single 30ms frame during a 60Hz animation is a visible stutter, even if the average is 4ms. The plan optimizes average frame time extensively (Phases 1–15) but has no strategy for *guaranteeing* frame deadlines or recovering gracefully when they're missed.

Game engines have solved this comprehensively — dynamic resolution scaling, quality LODs, frame pacing, and reprojection. UI compositors have not, because most assume the CPU work is fast enough that GPU is never the bottleneck. Lumina's SDF architecture puts real work in the fragment shader, making GPU-side variability a genuine concern.

**Why it matters:** The difference between "fast on average" and "never janks." Users forgive sustained low framerates; they don't forgive inconsistent ones. A 45fps steady animation feels smoother than a 60fps animation with one 30ms hitch every second.

### Design

#### 19.1 Per-Stage Budget Tracking

At the start of each frame, compute the deadline from the display refresh rate:

```rust
struct FrameBudget {
    deadline: Instant,           // vsync timestamp (from platform or estimated)
    stage_budgets: StageBudgets, // allocated time per pipeline stage
    gpu_budget_us: f64,          // from Phase 17's previous-frame GPU timing
}

struct StageBudgets {
    layout_us: f64,       // 15% of budget
    scene_gen_us: f64,    // 20% of budget
    upload_us: f64,       // 10% of budget
    gpu_render_us: f64,   // 45% of budget
    headroom_us: f64,     // 10% of budget (safety margin)
}
```

After each stage completes, check elapsed time against the stage budget. If a stage exceeds its budget, the compositor has information to make quality trade-offs for the remaining stages.

#### 19.2 Adaptive Quality Reduction

When the frame is trending over budget (any stage exceeds its allocation by >50%):

| Quality knob | Normal | Reduced | Savings |
|---|---|---|---|
| Blur iterations | 4 (Balanced) | 2 (Performance) | ~50% blur GPU time |
| Shadow rendering | Full SDF shadow | Skip shadows on non-focused elements | ~20% fragment time |
| Anti-aliasing width | 1.5px edge band | 1.0px edge band | ~15% edge fragment time |
| Text effects | Full styled text | Plain text (skip outline, shadow) | ~30% text GPU time |

Quality reduction lasts for the current frame only. Each frame starts at full quality and reduces only if the budget is threatened. This means quality flickers are invisible — they happen on frames that would have been janky anyway.

```rust
impl Compositor {
    fn quality_for_frame(&self, budget: &FrameBudget) -> MaterialQuality {
        let elapsed = budget.elapsed();
        let remaining = budget.deadline - Instant::now();

        if remaining < budget.gpu_budget_estimate() {
            // Won't make it at current quality — reduce
            MaterialQuality::Performance
        } else {
            self.config.material_quality
        }
    }
}
```

#### 19.3 Graceful Frame Repetition

When a frame will definitely miss its deadline (detected after scene generation exceeds 80% of the total budget):

1. **Abandon the current frame.** Don't submit GPU work.
2. **Present the previous frame again.** The surface still holds the last presented content.
3. **Process the current frame's state changes on the next vsync.** The work isn't lost — it's deferred.

A repeated frame at 60Hz (16.7ms stale) is far less perceptible than a 28ms late frame, because the display expects a new frame every 16.7ms. A late frame causes the next frame to also be late (the pipeline backs up), cascading into a multi-frame stutter. A repeated frame preserves the pipeline's timing cadence.

```rust
// In the render loop
let elapsed_after_scene_gen = frame_start.elapsed();
if elapsed_after_scene_gen > budget.total * 0.8 {
    tracing::warn!(
        elapsed_ms = elapsed_after_scene_gen.as_secs_f64() * 1000.0,
        "frame budget exceeded after scene gen — repeating previous frame"
    );
    // Don't submit new GPU work. Present will re-display the last buffer.
    return FrameResult::Repeated;
}
```

#### 19.4 Hitch Recovery

After a missed frame (GC spike on WASM, OS scheduling hiccup, GPU driver stall):

1. **Keep the tick accumulator.** A missed frame is time the animations owe: the engine simulates a frame's whole time up to `Engine::MAX_FRAME_TIME` (100 ms) and drops only the excess, so after a hitch animations stand where wall-clock time puts them, as CSS and Core Animation do. Resetting the accumulator after a missed frame would slow every animation on a display that misses frames regularly, the defect the old four-tick cap had below 60 Hz (limits audit L20).

2. **Skip one frame of damage propagation.** The damage from the hitched frame may be stale. Produce a full-damage frame (full redraw) for the recovery frame, then resume incremental damage on the following frame.

3. **Log the hitch** with timing data for diagnostics: how long the hitch was, which pipeline stage was active, whether it was CPU or GPU (using Phase 17's timestamps).

#### 19.5 Expected Impact

| Scenario | Before | After |
|---|---|---|
| GC spike on WASM (50ms pause) | 3-frame stutter (50ms late + pipeline cascade) | 1 repeated frame + clean recovery |
| Complex scene exceeds budget | Late frame at 28ms + next frame delayed | Repeated frame at 16.7ms + deferred work next frame |
| GPU driver hiccup | Frame presented late, user sees jank | Previous frame held, seamless to user |
| Sustained heavy load | Quality stays constant, frames drop | Quality reduces to maintain framerate |

#### 19.6 Implementation Steps

1. **Add `FrameBudget`** computed from display refresh rate at frame start.
2. **Instrument stage boundaries** with elapsed checks.
3. **Add quality reduction logic** to compositor. Reduce blur iterations and skip secondary effects when over budget.
4. **Add frame repetition** path in the render loop. Gate GPU submission on budget check after scene gen.
5. **Add hitch recovery** — full-damage frame.
6. **Integrate with Phase 17** — use GPU timestamps from previous frame to estimate GPU budget for current frame.
7. **Benchmark:** Inject artificial CPU stalls during animation, measure P99 frame time with and without budget management.

---

## Phase 20: Predictive Scroll Warming

**Problem:** RTT scroll caching with static overscan handles steady-state scrolling well. But during fast scrolling (flick gestures, rapid scroll wheel), the overscan margin is exhausted before new content can be rendered. The user sees blank space or pop-in as content "catches up" to the scroll position.

Chrome addresses this with compositor-thread scrolling (the compositor thread can scroll cached content independently of the main thread's paint). Flutter uses a combination of viewport-based rebuilds and Skia picture caching. Both rely on rendering content ahead of where the viewport is going — but they do this reactively, not predictively.

Lumina has a unique advantage: scroll containers use spring physics, which are deterministic pure functions. Given the current scroll position and velocity, the position at `t + N*dt` is mathematically determined. This makes scroll content prediction exact, not heuristic.

**Why it matters:** Scroll quality is the most frequently exercised performance axis in any UI. It's where users *feel* performance most viscerally. Blank frames during a fast scroll are the difference between "fluid" and "catching up."

### Design

#### 20.1 Velocity-Scaled Overscan

Replace the fixed 1.0× overscan margin with a dynamic margin scaled by scroll velocity:

```rust
fn compute_overscan(velocity: f32, viewport_height: f32) -> OverscanMargins {
    let speed = velocity.abs();
    let base = viewport_height;

    // Scale overscan with velocity, capped at 3x viewport
    let forward = (base * (1.0 + speed / 1000.0)).min(base * 3.0);
    let backward = base * 0.25;  // minimal backward margin when moving fast

    if velocity > 0.0 {
        // Scrolling down: overscan heavily below
        OverscanMargins { top: backward, bottom: forward }
    } else if velocity < 0.0 {
        // Scrolling up: overscan heavily above
        OverscanMargins { top: forward, bottom: backward }
    } else {
        // Stationary: symmetric
        OverscanMargins { top: base * 0.5, bottom: base * 0.5 }
    }
}
```

This allocates the overscan budget directionally. At rest, the margin is symmetric. During fast downward scroll, most of the margin is below the viewport where new content will appear.

#### 20.2 Directional Prefetch

When velocity exceeds a threshold (e.g., >500px/s), trigger a content pre-render for the predicted visible region 2–3 frames ahead:

1. **Predict position:** `predicted_offset = spring_step(offset, velocity, target, transition, dt * N).0` for N = 2, 3; the step is exact over any interval.
2. **Compute predicted visible range:** `[predicted_offset, predicted_offset + viewport_height]`.
3. **Union with current overscan:** Extend the overscan to cover the predicted range.
4. **Pre-render content** for the extended range during the current frame's vsync gap (composes with Phase 12's speculative rendering).

The pre-rendered content is stored in the RTT scroll cache. When the predicted frame arrives, the content is already cached — the compositor just shifts the blit offset.

#### 20.3 Progressive Content Priority

When the overscan budget is exhausted and new content must be rendered urgently (the viewport has moved past cached content):

1. **Render minimal content first:** Background fill + text only. Skip shadows, blur, borders, hover states.
2. **Fill in detail on subsequent frames:** Add shadows and borders on the next frame, blur effects on the frame after.
3. **Priority ordering:** Render items closest to the viewport edge first (they become visible first during scroll).

This progressive approach ensures the user always sees *something* at the scroll edge, even if it takes 2–3 frames to reach full fidelity. A simplified version of content is always better than blank space.

```rust
enum RenderPriority {
    Immediate,  // background + text (visible now)
    Deferred1,  // borders + shadows (next frame)
    Deferred2,  // blur + effects (frame after)
}

fn priority_for_scroll_distance(distance_from_viewport: f32) -> RenderPriority {
    if distance_from_viewport < 0.0 {
        RenderPriority::Immediate  // already visible
    } else if distance_from_viewport < viewport_height * 0.5 {
        RenderPriority::Immediate  // about to become visible
    } else {
        RenderPriority::Deferred1  // can wait a frame
    }
}
```

#### 20.4 Expected Impact

| Scenario | Before | After |
|---|---|---|
| 10K-item list, 2000px/s scroll | Blank frames at overscan boundary | No blanks (3x directional overscan covers predicted range) |
| Flick gesture (high initial velocity) | Pop-in visible during deceleration | Pre-rendered during vsync gap; smooth deceleration |
| Scroll direction reversal | Full overscan on wrong side | Overscan redistributed on first frame of reversal |
| Scroll to rest | 1.0× overscan maintained | Overscan shrinks to 0.5× (saves texture memory) |

#### 20.5 Implementation Steps

1. **Add velocity-based overscan scaling** to `ContentLayerEntry`. Read scroll spring velocity.
2. **Add directional bias** — compute asymmetric margins based on velocity sign.
3. **Add predictive pre-render** — use `spring_step` lookahead to extend overscan to predicted position.
4. **Add progressive render priority** — when rendering under pressure, emit minimal content first.
5. **Integrate with Phase 12** — pre-render predicted scroll content during vsync gap.
6. **Benchmark:** Fast-scroll a 10K-item list, count frames with blank/incomplete content before and after.

---

## Phase 21: Memory-Mapped Persistent Buffers

**Problem:** Phase 11 introduces persistent instance buffers with delta uploads via `queue.write_buffer(buffer, offset, data)`. This is a major improvement over full-buffer re-upload, but `write_buffer()` still copies data through the wgpu/driver stack: Rust `&[u8]` → wgpu staging buffer → driver copy → GPU-visible memory. For small writes (112 bytes for a hover), the copy overhead dominates the actual data transfer.

On Vulkan, persistently mapped buffers (`VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | HOST_COHERENT_BIT`) allow writing directly to GPU-visible memory. The application gets a raw pointer into the buffer and writes without any intermediate copies. Metal has `MTLStorageModeShared` which provides the same semantics. WebGPU's `getMappedRange()` provides a similar mechanism, though with a map/unmap lifecycle.

**Why it matters individually:** Small. Each `write_buffer` saves one memcpy. But this compounds with every buffer in the plan — quad instances, text instances, style table, material buffer, polygon buffer. It's architectural plumbing that makes Phase 11's delta writes, Phase 15's style table updates, and Phase 7's partial uploads all faster.

### Design

#### 21.1 Persistent Mapping on Vulkan/Metal

Create the instance buffer with `MAP_WRITE` usage and map it once at creation:

```rust
struct MappedInstanceBuffer {
    buffer: wgpu::Buffer,
    mapped_range: *mut u8,        // valid for buffer lifetime
    capacity: usize,              // bytes
    slot_size: usize,             // bytes per instance
}

impl MappedInstanceBuffer {
    fn new(device: &wgpu::Device, capacity: usize, slot_size: usize) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            size: (capacity * slot_size) as u64,
            usage: BufferUsages::VERTEX | BufferUsages::MAP_WRITE,
            mapped_at_creation: true,
            label: Some("persistent_instance_buffer"),
        });

        let mapped_range = buffer.slice(..).get_mapped_range_mut().as_mut_ptr();
        // Note: buffer stays mapped — never call unmap()

        Self { buffer, mapped_range, capacity, slot_size }
    }

    fn write_slot(&mut self, slot: u32, data: &[u8]) {
        debug_assert_eq!(data.len(), self.slot_size);
        let offset = slot as usize * self.slot_size;
        // Direct memory write — no driver roundtrip
        unsafe {
            std::ptr::copy_nonoverlapping(
                data.as_ptr(),
                self.mapped_range.add(offset),
                self.slot_size,
            );
        }
    }
}
```

**Note on `unsafe`:** Lumina's policy is `#![deny(unsafe_code)]`. The mapped buffer write requires `unsafe` for the pointer arithmetic. Options:

1. **Encapsulate in a dedicated crate** (`lumina-gpu-buffers`) with `#![allow(unsafe_code)]` and a safe public API. The main crate stays `deny(unsafe)`.
2. **Use wgpu's `write_buffer_with()`** which provides a safe `&mut [u8]` slice per write. Slightly more overhead (per-call mapping) but no unsafe in Lumina code.
3. **Accept `write_buffer()` with offset** as the implementation, which is safe but one extra copy. The performance difference may be negligible for UI workloads.

Approach 2 is recommended — it preserves the safety guarantee while eliminating the driver-side staging buffer:

```rust
fn write_slot(&self, queue: &wgpu::Queue, slot: u32, data: &[u8]) {
    let offset = slot as u64 * self.slot_size as u64;
    // write_buffer_with provides a staging slice and submits it
    // More efficient than write_buffer for small writes on some drivers
    queue.write_buffer(&self.buffer, offset, data);
}
```

#### 21.2 Fallback for WebGPU

WebGPU's mapping model is async: `mapAsync()` returns a Promise, and the buffer is inaccessible during command submission. Persistent mapping isn't possible. Fall back to `write_buffer()` with offset (Phase 11's approach). The abstraction layer hides this:

```rust
trait InstanceBufferWriter {
    fn write_slot(&self, slot: u32, data: &[u8]);
    fn flush(&self);  // no-op on Vulkan/Metal, triggers submission on WebGPU
}
```

#### 21.3 Expected Impact

| Scenario | write_buffer | Mapped buffer | Savings |
|---|---|---|---|
| 1 slot hover (112 bytes) | ~2µs (staging + copy + submit) | ~0.1µs (direct write) | 95% |
| 20 slots scroll (2.2KB) | ~5µs | ~0.5µs | 90% |
| 500 slots full rebuild (56KB) | ~15µs | ~8µs | 47% |

The savings are largest for small writes (the common case after Phase 11). For full rebuilds, the driver's DMA engine dominates regardless of mapping strategy.

#### 21.4 Implementation Steps

1. **Add `InstanceBufferWriter` trait** with `write_slot()` and `flush()`.
2. **Implement Vulkan/Metal path** using `mapped_at_creation` + `write_buffer_with` or safe mapped range.
3. **Implement WebGPU fallback** using `write_buffer()` with offset.
4. **Wire into Phase 11's `PersistentInstanceBuffer`** as the write backend.
5. **Benchmark:** Measure per-slot write latency for 1, 10, and 100 slot updates on Vulkan and WebGPU.

---

## Phase 22: Progressive Content Rendering

**Problem:** When a complex subtree first appears — a navigation transition revealing a settings panel with 200 widgets, a dialog opening over a dashboard, a tab switch to a data-heavy view — the entire view tree must be laid out, scene-generated, and rendered in one frame. If this exceeds the frame budget (~16ms at 60Hz), the transition animation janks on the first frame.

Phase 4's scene fragment caching helps for subsequent frames (the subtree is cached), but the *first* render of a new subtree is always a full traversal. Phase 19's frame budget management can repeat the previous frame to avoid jank, but that means the transition animation stalls for a frame — visually, the animation freezes and then jumps.

The insight: during a transition animation (slide, fade, scale), the entering view is partially visible. Only the visible portion needs to be rendered. And within the visible portion, text and backgrounds are more important than shadows and blur.

**Why it matters:** Every complex app has heavyweight views behind navigation transitions. The question is whether the compositor helps the framework spread the rendering cost across frames, or forces it to pay the full cost on frame 1.

### Design

#### 22.1 Viewport-Priority Ordering

During scene generation for a newly-appeared subtree, assign priority based on viewport visibility:

```rust
enum ContentPriority {
    /// Above the fold, fully visible. Render this frame.
    Critical,
    /// Partially visible (entering via animation). Render if budget allows.
    Visible,
    /// Below the fold or clipped by animation. Defer to next frame.
    Deferred,
}

fn priority_for_view(
    view_bounds: Rect,
    viewport: Rect,
    animation_clip: Option<Rect>,
) -> ContentPriority {
    let effective_viewport = animation_clip.unwrap_or(viewport);

    if !view_bounds.intersects(&effective_viewport) {
        ContentPriority::Deferred
    } else if effective_viewport.contains(&view_bounds) {
        ContentPriority::Critical
    } else {
        ContentPriority::Visible
    }
}
```

#### 22.2 Multi-Frame Content Spreading

When a new subtree's total scene generation cost would exceed the frame budget (estimated from view count × average cost per view, calibrated from Phase 17's GPU timestamps):

**Frame 1:** Render Critical and Visible priority views. Skip Deferred. The deferred views' regions are filled with the container's background color (visually correct for the animation mask — the user can't see these regions yet).

**Frame 2:** Render previously-Deferred views that are now Visible (the animation has progressed, revealing more). Re-use Critical views from Phase 4's scene cache.

**Frame 3:** All views rendered. Scene cache fully populated. Subsequent frames are steady-state.

```rust
struct ProgressiveRenderState {
    pending_keys: Vec<Cow<'static, str>>,  // views deferred from previous frame
    frame_index: u32,                       // frames since subtree appeared
}

impl ProgressiveRenderState {
    fn should_render(&self, key: &str, priority: ContentPriority) -> bool {
        match priority {
            ContentPriority::Critical => true,
            ContentPriority::Visible => true,
            ContentPriority::Deferred => self.frame_index > 0,  // defer to next frame
        }
    }
}
```

#### 22.3 Animation-Masked Deferred Rendering

During a slide-in transition, the entering panel's visible area grows each frame. Use the animation's clip rect (from the transition's progress) as the effective viewport for prioritization:

```
Frame 1 (panel 20% visible):
  ┌──────────────────────────────────────────┐
  │  Main content (cached)                   │
  │                                ┌─────────┤
  │                                │ Panel   │ ← only 20% visible
  │                                │ ■■■■■■■ │ ← render this region
  │                                │ ░░░░░░░ │ ← defer (not visible yet)
  │                                │ ░░░░░░░ │
  │                                └─────────┤
  └──────────────────────────────────────────┘

Frame 3 (panel 60% visible):
  ┌──────────────────────────────────────────┐
  │  Main content (cached)     ┌─────────────┤
  │                            │ Panel       │
  │                            │ ■■■■■■■■■■■ │ ← cached from frame 1
  │                            │ ■■■■■■■■■■■ │ ← newly rendered
  │                            │ ■■■■■■■■■■■ │ ← newly rendered
  │                            │ ░░░░░░░░░░░ │ ← still deferred
  │                            └─────────────┤
  └──────────────────────────────────────────┘
```

The deferred regions are never visible to the user — they're behind the animation clip. By the time the animation completes, all content is rendered.

#### 22.4 Expected Impact

| Scenario | Before | After |
|---|---|---|
| 200-widget panel slide-in | Frame 1: ~8ms (full subtree), visible hitch | Frame 1: ~3ms (visible region only), smooth |
| Tab switch to heavy view | Frame 1: ~12ms, animation stalls | Frame 1: ~4ms (above-fold), rest spreads over 2 frames |
| Dialog open over dashboard | Frame 1: dialog + full dashboard re-render | Frame 1: dialog only (dashboard cached, Phase 4) |
| Navigation with fade transition | Frame 1: both views rendered | Frame 1: old view cached + new view visible portion |

#### 22.5 Implementation Steps

1. **Add `ContentPriority` classification** to scene generation. Compute per-view based on viewport intersection.
2. **Add `ProgressiveRenderState`** to ViewTree. Track deferred views across frames.
3. **Add animation clip rect** to scene generation context. Transitions provide their current clip.
4. **Defer low-priority views** — emit background-color placeholder quads instead of full subtree traversal.
5. **Render deferred views on subsequent frames** — pull from `pending_keys`, generate scene fragments, insert into cache.
6. **Benchmark:** Measure frame times for the first 3 frames of a 200-widget panel slide-in. Target: all frames < 16ms.

---

## Phase 23: Temporal Animation Smoothing

**Problem:** SDF anti-aliasing is spatial — each frame independently computes edge alpha via `smoothstep()` over the SDF distance field. During animation, the edge of a moving element is anti-aliased from scratch each frame. On low-DPI displays (96 DPI, common on external monitors and Steam Deck's 800p panel), this produces visible shimmer: the edge's sub-pixel position oscillates between integer pixels, causing the anti-aliased fringe to flicker between adjacent pixels.

This is most visible during spring convergence — the last 10–20 frames where the element is settling to its final position with decreasing sub-pixel oscillations. Each frame, the edge moves < 1px, but the AA fringe alternates between two pixel columns, creating a perceptible crawling artifact.

Path renderers (Skia, Vello) experience this too but mitigate it through MSAA (hardware multi-sample anti-aliasing), which averages multiple sub-pixel samples. SDF renderers don't benefit from MSAA because the SDF distance is computed analytically — there's no geometric edge for the hardware to multi-sample.

Game engines solve this with temporal anti-aliasing (TAA): blend the current frame's edge with previous frames using sub-pixel jitter. This effectively turns temporal samples into spatial samples, smoothing the shimmer.

**Why it matters:** Sub-pixel animation quality separates "smooth" from "silky." This artifact is subtle but universally felt — users describe it as the animation looking "digital" or "mechanical" rather than fluid. It's especially noticeable on Steam Deck where the 800p display has large, visible pixels.

### Design

#### 23.1 Motion-Aware Edge Blending

For elements with active spring animations, blend the current frame's SDF edge alpha with the previous frame's value at the same screen position. This requires knowing the previous frame's SDF distance at each pixel.

**Lightweight approach (no history texture):** Instead of storing full-frame history, use the spring's velocity to compute a temporal blend factor:

```wgsl
// In the SDF fragment shader
fn temporal_smooth_edge(
    dist: f32,           // current frame's SDF distance
    aa_width: f32,       // anti-aliasing band width
    velocity_px: f32,    // element velocity in pixels/frame
) -> f32 {
    let base_alpha = smoothstep(aa_width, -aa_width, dist);

    // Widen the AA band proportional to velocity
    // At 0 velocity: standard AA (sharp)
    // At sub-pixel velocity: widened AA (softer edge, no shimmer)
    let temporal_width = aa_width + clamp(velocity_px * 0.5, 0.0, 2.0);
    let smooth_alpha = smoothstep(temporal_width, -temporal_width, dist);

    // Blend: use widened AA only for slow motion
    // Fast motion (>2px/frame) uses standard AA (motion blur handles it perceptually)
    let blend = 1.0 - smoothstep(0.0, 2.0, velocity_px);
    return mix(base_alpha, smooth_alpha, blend);
}
```

This approach widens the anti-aliasing transition band for slowly-moving edges. The wider band spans more pixels, preventing the binary flicker between two pixel columns. As velocity increases (>2px/frame), the band returns to normal — fast-moving edges don't shimmer because the motion itself provides temporal blending perceptually.

#### 23.2 Velocity Propagation

The fragment shader needs per-element velocity. This is already available from the spring system — `Spring::velocity()` returns px/sec. Convert to px/frame by dividing by the display refresh rate.

Pass velocity through the instance data. Two options:

1. **Reuse existing padding/fields:** If Phase 15's `CompactInstance` has spare bytes, add `velocity_px: f32` (4 bytes). Only set for animating elements; 0.0 for static elements (which skips the temporal path).

2. **Per-element flag:** Add a `FLAG_ANIMATING` bit to material flags. When set, the fragment shader reads velocity from a per-element storage buffer entry. When clear, skip the temporal path entirely (no overhead for static content).

```rust
// During convert_quads(), for elements with active springs
if spring.velocity().length() > 0.01 {
    instance.flags |= FLAG_ANIMATING;
    instance.velocity_px = spring.velocity().length() / display_hz;
}
```

#### 23.3 History Texture Approach (Higher Quality, Higher Cost)

For maximum quality, store the previous frame's SDF output in a texture and sample it:

1. After rendering the SDF pass, copy the color attachment to a history texture.
2. On the next frame, bind the history texture in the SDF shader.
3. For each pixel, sample the history at the same screen position (no motion vectors needed for UI — elements move in simple translations).
4. Blend: `output = mix(current, history, temporal_blend_factor)`.

The `temporal_blend_factor` controls ghosting. For UI (where elements snap to final positions), a factor of 0.2–0.3 provides shimmer reduction without visible ghosting. The spring's convergence behavior guarantees the element reaches its target, so any ghosting is temporary.

**Cost:** One texture copy per frame (~0.3ms at 1080p) + one texture sample per fragment. Only worth enabling on low-DPI displays where shimmer is visible.

#### 23.4 Display DPI Gating

Temporal smoothing is unnecessary on HiDPI displays (≥192 DPI / 2× scale). At HiDPI, sub-pixel movements span multiple physical pixels, so the AA fringe doesn't flicker — there are enough pixels to represent the transition smoothly.

Gate the temporal path on display scale factor:

```rust
let temporal_smoothing = display_scale_factor < 1.5;
// Pass as a uniform to the shader
```

This ensures zero overhead on Retina/HiDPI displays while improving quality on the displays that need it most (external monitors, Steam Deck).

#### 23.5 Expected Impact

| Scenario | Before | After |
|---|---|---|
| Spring convergence, 96 DPI display | Visible edge shimmer for last ~15 frames | Smooth edge fade to final position |
| Spring convergence, Retina display | No visible shimmer (sufficient pixel density) | No change (temporal path skipped) |
| Fast animation (>2px/frame) | Standard AA (acceptable) | Standard AA (temporal path fades out) |
| Static content | No overhead | No overhead (FLAG_ANIMATING clear) |
| Sub-pixel text animation | Glyph edges flicker between pixels | Widened AA band smooths transition |

#### 23.6 Implementation Steps

1. **Add `velocity_px` or `FLAG_ANIMATING`** to instance data. Set during `convert_quads()` for elements with active springs.
2. **Add `temporal_smooth_edge()`** to the SDF fragment shader. Gate on flag.
3. **Add display scale uniform** — skip temporal path when scale ≥ 1.5.
4. **Tune AA band widening** — profile on 96 DPI and 800p (Steam Deck) displays. Target: no visible shimmer during convergence, no visible softening at rest.
5. **Optional: Add history texture path** for users who want maximum quality. Gate behind a quality preset (Ultra).
6. **Benchmark:** Capture slow-convergence animation frames, measure per-pixel edge variance across frames before and after.

---

## Phase 24: Layout Pass Elision

**Problem:** Phase 1 made the layout pass incremental — `build_layout_tree()` diffs against the previous frame using keyed subtree reuse, and unchanged nodes skip `set_style()`/`set_children()` calls to preserve Taffy's internal cache. But the pass itself is unconditional. Every frame, `build_layout_tree()` traverses the entire view hierarchy: computing `layout_hash()` per node, looking up keys in `old_key_to_node`, comparing style hashes and child lists, collecting orphans, recording visual hashes, and populating `key_to_id`. Then `compute_layout()` invokes Taffy's solver on the root.

For a tree where nothing layout-affecting changed — the common case during spring animations on visual properties (opacity, translation, color, scale) — this entire pass exists only to confirm that nothing changed. The cost is O(N) in the number of nodes regardless of whether any work was needed.

This is the gap between Lumina's current approach and how production toolkits handle the same scenario:

- **SwiftUI:** Layout uses a proposal/response protocol. A view's `sizeThatFits` is only called when its parent proposes a different size. If no layout inputs change, no layout code runs. The framework knows from the input side (state changes) whether layout is needed — it doesn't traverse the tree to find out.

- **Flutter:** `RenderObject.markNeedsLayout()` is called explicitly when a layout-affecting property changes. This marks the node and its `relayoutBoundary` ancestors as dirty. During the layout phase, only dirty subtrees are walked. If no `markNeedsLayout()` was called, the layout phase is a no-op.

- **Chrome:** Style and layout invalidation propagates from changed nodes upward. The layout pass begins from invalidated nodes, not the root. If no nodes were invalidated, layout doesn't run.

The common pattern: **the system knows layout is needed because something told it so, not because it walked the tree and checked.**

Taffy's internal caching means the `compute_layout()` call is cheap when nothing changed — the root node's cache hits and returns in O(1) without visiting children. But `build_layout_tree()` doesn't benefit from this. It performs a full-tree traversal every time it's called, regardless of whether the inputs changed. For large trees, this traversal dominates the per-frame layout cost during animations.

**Why it matters:** Lumina is a compositor, not a widget toolkit. Applications built on it can have arbitrarily large view trees — complex dashboards, data-dense tables, deeply nested component hierarchies. The cost of layout-pass traversal scales linearly with tree size. During a spring animation on a button's background color, a 10,000-node tree pays for 10,000 hash computations and key lookups per frame to discover that layout is unchanged. This is pure waste.

Phase 16 (Idle Frame Suppression) solves the fully-idle case — when nothing at all is happening, the entire frame is skipped. But Phase 16 doesn't help during animations. A spring animating opacity is "activity" that prevents idle suppression, even though it has no layout implications. The gap is the frames between "fully idle" and "layout actually changed."

### Design

#### 24.1 Layout-Dirty Flag

Add a `layout_dirty: bool` flag to `ViewTree`. When `false`, `layout_view_tree()` skips both `build_layout_tree()` and `compute_layout()`. The previous frame's layout results — node positions, sizes, padding — remain valid and are reused by scene generation and hit testing.

The flag defaults to `true` after construction (initial layout is always needed) and is set `true` only by events that could change layout:

| Event | Sets dirty? | Why |
|---|---|---|
| `set_root()` | Yes | New view hierarchy — tree structure may have changed |
| `ViewTree::new()` | Yes | Initial build, no prior layout exists |
| Window resize (available space changed) | Yes | Root constraint changed — all nodes may shift |
| `apply_value_overrides_to_layout()` returns `true` | Yes | Animated layout property (e.g., `width_percent`) changed a Taffy style |
| Spring tick on visual-only properties | No | Opacity, translation, color, scale don't affect layout |
| Hover/press/focus state change | No | Interaction state affects rendering, not layout |
| Scroll offset change | No | Already decoupled — applied at render time |
| Text content change (via signal) | Yes | Text measurement affects intrinsic sizing |

The flag is cleared at the end of `layout_view_tree()` after layout completes successfully.

#### 24.2 Available-Space Tracking

Layout results depend on the available space (width, height) passed to `compute_layout()`. Even if no view properties changed, a window resize invalidates all layout. Track the last `(width, height)` used for layout and set `layout_dirty = true` if the new values differ.

```rust
// In ViewTree
last_layout_size: Option<(f32, f32)>,

// In layout_view_tree()
if self.last_layout_size != Some((width, height)) {
    self.layout_dirty = true;
}
```

This is the only case where the caller (not the view tree itself) triggers dirtying. All other dirty sources are internal to the view tree.

#### 24.3 Integration with Scene Cache

The scene cache (Phase 4) already tracks dirty keys for rendering. Layout elision is compatible: when layout is skipped, the scene cache still runs `detect_interaction_changes()` to pick up visual-only changes (spring positions, hover states). Scene generation reads cached layout positions — which are valid because layout didn't change — and re-renders only visually-dirty fragments.

The data flow for a visual-only animation frame becomes:

```
Spring tick → visual properties change (opacity, color)
           → layout_dirty remains false
           → build_layout_tree() SKIPPED
           → compute_layout() SKIPPED
           → scene_cache.detect_interaction_changes() finds dirty keys
           → generate_scene() re-renders dirty fragments with cached layout positions
           → GPU upload of changed quads only (Phase 7/11)
```

#### 24.4 Integration with `compute_layout_with_text`

`compute_layout_with_text()` performs text measurement and then calls `rebuild_layout_tree_with_text()` + Taffy's `compute_with_measure()`. The layout-dirty flag gates this entire chain. When layout is clean:

- Text measurements haven't changed (no new text, no font changes)
- The Taffy tree structure hasn't changed
- The layout solve would produce identical results

The `text_measurement_cache` (existing) already preserves measurements across frames. When layout is skipped, the cache persists and remains valid for hit testing and rendering.

#### 24.5 Correctness Invariant

**If `layout_dirty` is false, the current layout results must be identical to what `build_layout_tree()` + `compute_layout()` would produce.** This invariant holds if and only if every event that could change layout sets the flag. Missing a dirty source causes stale layout — a subtle, hard-to-debug rendering bug.

To validate this invariant during development, add a debug-only verification mode:

```rust
#[cfg(debug_assertions)]
fn verify_layout_elision(&mut self, width: f32, height: f32) {
    if !self.layout_dirty {
        // Run layout anyway and compare results
        let before: Vec<_> = self.collect_all_layout_rects();
        self.build_layout_tree().unwrap();
        self.compute_layout(width, height).unwrap();
        let after: Vec<_> = self.collect_all_layout_rects();
        assert_eq!(before, after, "layout_dirty was false but layout changed");
    }
}
```

This runs in debug builds only and catches missed dirty sources during development. It doubles the layout cost in debug but guarantees correctness.

#### 24.6 Implementation Steps

1. **Add `layout_dirty: bool` and `last_layout_size: Option<(f32, f32)>` to `ViewTree`.** Initialize `layout_dirty = true` in `ViewTree::new()`.
2. **Set `layout_dirty = true` in `set_root()`.** This is already the only entry point for view tree changes.
3. **Add available-space comparison** in `layout_view_tree()` / `compute_layout_with_text()`. Dirty if size changed.
4. **Gate `build_layout_tree()` and `compute_layout()` on `layout_dirty`.** When false, skip both and return early. Clear the flag after successful layout.
5. **Gate `compute_layout_with_text()`** similarly — skip text measurement, tree rebuild, and Taffy solve when clean.
6. **Handle `apply_value_overrides_to_layout()`** — if it returns true, it already modifies Taffy styles directly (not through `build_layout_tree`), so `compute_layout()` must still run. Set a secondary flag or call `compute_layout()` unconditionally when overrides are applied.
7. **Add debug verification** (step 24.5) behind `#[cfg(debug_assertions)]`.
8. **Add `DiffStats` tracking** — log when layout is elided so the profiler can report it. Add `layout_elided: bool` to per-frame stats.
9. **Benchmark:** Measure frame time during a spring animation on background color, for tree sizes of 100, 1,000, and 10,000 nodes. Before: O(N) per frame. After: O(1) per frame.

#### 24.7 Expected Impact

| Scenario | Before | After |
|---|---|---|
| Spring animation on visual property (N nodes) | O(N) tree traversal + O(1) Taffy cache hit | O(1) — layout pass skipped entirely |
| Hover state change (visual only) | O(N) tree traversal + O(1) Taffy cache hit | O(1) — layout pass skipped |
| Hover state change (with layout override) | O(N) tree traversal + partial Taffy solve | O(N) — same as before (layout is dirty) |
| `set_root()` with new views | O(N) full rebuild + Taffy solve | O(N) — same as before (layout is dirty) |
| Window resize | O(N) full rebuild + Taffy solve | O(N) — same as before (layout is dirty) |
| Static UI, no interaction | O(1) — Phase 16 skips entire frame | O(1) — no change (Phase 16 handles this) |

The optimization is zero-cost for frames where layout is genuinely needed and eliminates all layout work for frames where it isn't. The frame categories that benefit are exactly those between "fully idle" (handled by Phase 16) and "layout changed" (handled by Phase 1) — which is the common case during animations.

---

## Risks and Mitigations

| Risk | Likelihood | Mitigation |
|---|---|---|
| Style hashing is wrong (false positives) | Medium | Extensive unit tests: every layout-affecting field must change the hash; every visual-only field must not |
| Cache invalidation bugs (stale content) | High | Conservative invalidation: when in doubt, invalidate. Add debug overlay mode that highlights cache hits/misses |
| View recycling breaks event handler lifetimes | Medium | View::reset() must drop all closures. Signal captures in closures are via clone, so no dangling references |
| Performance regression from hashing overhead | Low | Hashing is O(fields), not O(tree). Profile hash cost independently |
| Taffy internal cache not triggered | Low | Verify with Taffy maintainers that skipping `set_style()` preserves cache. Add integration test |
| ~~Stale blur cache (Phase 8)~~ | ~~Medium~~ | ~~Conservative invalidation: any damage in source region invalidates. Content hash as secondary check~~ **→ Implemented: damage overlap + param/rect matching** |
| Quad buffer diff overhead (Phase 7) | Low | Diffing is O(N) but operates on POD data (memcmp-friendly). Skip diff and do full upload if > 50% of quads changed |
| Occlusion false negatives (Phase 9) | Low | Under-culling is safe (wastes GPU but renders correctly). Over-culling causes visible bugs — only cull when `is_fully_occluded()` returns true with margin |
| ~~Blur cache memory pressure (Phase 8)~~ | ~~Medium~~ | ~~Cap cached blur textures to a budget (e.g., 4 regions). LRU eviction for inactive regions. Pool already exists~~ **→ Non-issue: cache is metadata only (no extra textures); reuses existing pool textures** |
| Interior fill flag overhead (Phase 10) | Low | Extra instance per large shape; threshold prevents splitting small shapes. Measure fragment savings vs instance count increase |
| Buffer fragmentation (Phase 11) | Medium | Free-list holes reduce draw efficiency. Periodic compaction or indirect draws. Monitor fragmentation ratio; compact when > 20% |
| Speculative frame waste (Phase 12) | Low | Pre-computed frames discarded on input. Cost is ~0.5ms of vsync-gap work; no visible impact. Track discard rate for tuning |
| Tile cache memory (Phase 13) | High | 32 tiles × 256×256 × 4 bytes = 32MB VRAM. Use smaller tiles (128×128 = 8MB) or lazy allocation. Budget must be tunable |
| Prediction miss rate (Phase 14) | Low | Wrong predictions cause unnecessary tile invalidation (renders that would have been skipped). No correctness risk — just wasted work |
| Style table vertex fetch latency (Phase 15) | Low | One storage buffer fetch per vertex. Style table is tiny (<10KB); fits in L1 cache after first access. Profile on mobile/WebGPU |
| ~~Wake-from-idle GPU latency (Phase 16)~~ | ~~Medium~~ | ~~GPU may clock down during idle. First frame after idle could be slow. Mitigate with pre-emptive wake on `CursorEntered` before click/move. Profile wake penalty on target hardware~~ **→ Mitigated: `Engine::reset_after_idle()` clears the accumulator to prevent tick burst. GPU re-clocking accepted as a one-frame cost — imperceptible in practice** |
| ~~WASM idle re-registration (Phase 16)~~ | ~~Low~~ | ~~Failing to re-register `requestAnimationFrame` after idle would freeze the app. Use redundant wake sources (input listener + signal watcher + timer fallback)~~ **→ Deferred: WASM path not yet updated. Desktop uses `ControlFlow::Wait`; WASM still uses continuous `requestAnimationFrame` via `spawn_app`** |
| Timestamp query unavailability (Phase 17) | Medium | Not all GPUs/drivers support `TIMESTAMP_QUERY`. Graceful fallback to CPU timing. Feature-gate to avoid query set allocation overhead |
| Timestamp readback latency (Phase 17) | Low | Readback is one frame delayed. Use previous frame's GPU timing to estimate current frame's budget (Phase 19). Stable workloads make this estimate reliable |
| Warmup increases startup time (Phase 18) | Medium | 50–200ms added to init. Run on background thread (native) or async (WASM). Show window after base pipeline is ready; other variants compile in parallel |
| Quality reduction visible (Phase 19) | Low | Reduced quality only on frames that would have been janky anyway. Quality flickers are masked by the motion that caused the budget overrun. Log reductions for debugging |
| Frame repetition visible (Phase 19) | Low | A repeated 16.7ms frame is less perceptible than a 28ms late frame. Only triggers when deadline is definitively missed (>80% budget consumed before GPU submission) |
| Overscan memory pressure (Phase 20) | Medium | 3× overscan at high velocity triples RTT texture size. Cap maximum overscan at 3× viewport. Shrink to 0.5× when stationary. Monitor texture pool usage |
| Scroll prediction miss (Phase 20) | Low | Direction reversal invalidates directional overscan. First frame of reversal uses wrong-side cache. Redistribute on first frame of new direction — 1 frame of slightly more work |
| Mapped buffer unsafe code (Phase 21) | Medium | Direct pointer writes require unsafe. Use `write_buffer_with()` for safe path. Alternatively, encapsulate unsafe in a dedicated sub-crate with safe public API |
| WebGPU mapping lifecycle (Phase 21) | Low | WebGPU buffers can't be persistently mapped. Fallback to `write_buffer()` is transparent. Abstraction layer hides platform difference |
| Progressive render visual glitch (Phase 22) | Medium | Deferred views show background-color placeholder. If animation completes before deferred views render, a brief flash of placeholder is visible. Mitigate by always rendering 1 frame ahead of animation clip |
| Temporal smoothing ghosting (Phase 23) | Low | Widened AA band could cause soft edges at rest if velocity doesn't reach exactly 0. Gate on `FLAG_ANIMATING` which is only set when `velocity > 0.01`. Spring snap-to-target ensures clean transition to static |
| Temporal smoothing overhead (Phase 23) | Low | One `clamp` + one `smoothstep` + one `mix` per edge pixel on 96 DPI only. Zero overhead on HiDPI (path skipped). Zero overhead on static content (flag clear) |
| Missed dirty source (Phase 24) | High | If a layout-affecting change doesn't set `layout_dirty`, stale layout persists silently. Mitigate with debug-mode verification that runs layout unconditionally and asserts results match. All dirty sources are internal to `ViewTree` (set_root, value overrides) or the renderer (window resize), limiting the surface area |
| Over-dirtying (Phase 24) | Low | Setting `layout_dirty` too eagerly reduces the optimization to a no-op (same cost as before). Start conservative — dirty on any `set_root()` — and narrow the dirty sources over time as confidence grows. No correctness risk from over-dirtying |

---

## Non-Goals

- **GPU-level compositing layers** (Flutter-style layer tree with per-layer textures). Tile-based content caching (Phase 13) achieves similar benefits with finer granularity and lower memory overhead. GPU layers add texture memory pressure and compositing overhead per layer; tiles share a fixed-size grid.
- **Multi-threaded layout.** Taffy is single-threaded. Parallelizing layout requires a different layout engine or significant Taffy work. Not worth the complexity for current UI sizes.
- **Async rendering / off-main-thread paint.** Chrome does this for scroll; we already handle it with RTT. Speculative frame rendering (Phase 12) achieves a similar latency benefit for animations without the threading complexity.
- **Variable-height tree view rows.** Fixed height covers 95% of use cases. Defer until needed.
- **GPU-side compute shader sorting.** UI requires deterministic paint order — GPU sorting adds complexity without enabling new batching strategies. CPU sort is fast enough for instance counts under 10K.
- **Order-independent transparency.** UI paint order is semantic, not just visual. OIT would break z-order expectations. Not applicable.
