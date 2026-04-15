# Tree-Walk Mechanical Sympathy Audit

**Scope:** Lumina rendering engine (`src/layout/`), with cross-references to lumina-ui usage patterns.
**Goal:** Identify per-frame traversals of the View / ViewTree, quantify redundancy, and rank reductions by likely impact on frame time.
**Status:** Analysis — recommendations are not yet implemented. All anchors verified against tree at this commit.

---

## 1. Inventory of per-frame tree walks

The hot path for a steady-state frame walks the view tree at the following sites. Frequencies are per render frame unless noted.

| # | Walk | Anchor | Trigger | Frequency | Output |
|---|------|--------|---------|-----------|--------|
| 1 | `collect_text_info_with_keys_recursive` | `src/layout/tree_helpers.rs:245` | `compute_layout_with_text_internal` (`view_tree.rs:1177`) | Every layout pass | `Vec<TextMeasureInfoWithKey>` for cache-keyed measurement |
| 2 | `build_node_recursive_with_reuse` | `src/layout/tree_helpers.rs:322` | `build_layout_tree` (`view_tree.rs:379`, rebuild path at `:796`) | Only on dirty rebuild (Signal-driven) | Taffy node tree, with style/children memoization |
| 3 | `record_visual_hashes` | `src/layout/tree_helpers.rs:845` | After rebuild (`view_tree.rs:454`) | On rebuild only | Per-key visual hashes → dirty markers in `SceneCache` |
| 4 | `propagate_rebuild_dirty` | `src/layout/scene_cache.rs:336` | After rebuild | On rebuild only | Bottom-up dirty propagation to ancestor keys |
| 5 | `generate_clipped_scene_recursive` | `src/layout/view_tree_scene.rs:116` | `generate_clipped_scene_with_cache` (`view_tree.rs:2597`) | **Every frame** (mandatory) | Quads, text, scroll containers — with subtree skipping via fragment cache |
| 6 | `force_dirty_animated` | `src/layout/scene_cache.rs:204` | Pre scene gen (`view_tree.rs:2608`) | Every frame | Marks animated keys dirty so #5 regenerates them |
| 7 | `node_at_recursive` | `src/layout/view_tree_hit_test.rs:40` | `dispatch_event` on pointer input | Per-event (not per-frame) | Hit ViewId at point; reverse-z DFS with bounds early-exit on clipping parents |
| 8 | `for_each_view_recursive` | `src/layout/view_tree_hit_test.rs:359` | App-driven (`view_tree.rs:2039`) | App-driven | Generic visitor |

**Summary:** A clean steady-state frame (no Signal change) executes walks #5 + #6 only. Dirty rebuild adds #1–#4. Pointer events add #7. The fragment cache (#5 emits cached quads/text without descending clean keyed subtrees) is the dominant existing optimization; everything else compounds against frames where it misses.

---

## 2. Already-landed optimizations (do not re-recommend)

Verified in tree:

- **Scene fragment cache** (`scene_cache.rs`, `view_tree_scene.rs:164–200`) — keyed subtrees emit cached quads/text/scroll-containers and skip descent. Cache key composes (style hash, position, size, incoming clip chain hash, accumulated scale, alpha mask, interaction state). Recent fix: `9973343 Invalidate cached scene fragments when size or clip chain changes`.
- **Content-layer RTT cache** (opt-in via `Style::cache_content`) — scroll subtree rendered once, blitted at new offsets. Decoupled from `Overflow::Scroll` in `bd382fb`.
- **Auto-key path strings** (`__t<path>`) — synthesized in `collect_text_info_with_keys_inner` (`tree_helpers.rs:265–272`) so non-keyed text views still hit the measurement cache across frames.
- **PersistentNode style/children memoization** (`tree_helpers.rs:31–40`) — skips `set_style()` / `set_children()` on Taffy when style hash and child NodeId list match prior frame.
- **LIS-based collection diffing** (`tree_helpers.rs:670` `build_collection_children`, `lis.rs`) — minimal Taffy mutation on reorder.
- **Hot-path layout lookup deduplication** (`view_tree_scene.rs:147–159`, comment "ONCE, was 2x") — single `get_node_for_view` + `get_layout` per node per scene gen.
- **Hit-test early-exit on clipping parents** (`view_tree_hit_test.rs:65–67`) — DFS prunes when `parent_clips && !inside_bounds`.

---

## 3. Findings — redundancy, locality, dirty tracking

### Finding A — Walk #1 and walk #2 visit the same nodes back-to-back on every rebuild

`compute_layout_with_text_internal` calls `collect_text_info_with_keys_recursive` (`view_tree.rs:1177`) to materialize a `Vec` of every text node, then immediately calls `build_node_recursive_with_reuse` (`view_tree.rs:379`/`:796`) which descends the same tree. The collection walk allocates one tuple per text view plus a `String` path buffer that reformats per descent. On rebuild frames, this is two full DFS passes where one would do.

The intermediate `Vec` exists so the measurement cache can be probed before nodes are built. Threading the measurer (or pre-resolved measurements) into the builder allows a single fused walk: each text node looks up its cached measurement inline at the moment its Taffy node is created.

### Finding B — Per-node HashMap probes during walk #5 are the dominant lookup cost

`ViewTree` stores hot-path lookups in five separate `HashMap`s (`view_tree.rs:160–219`):

- `view_to_node: HashMap<ViewId, NodeId>` (`:160`)
- `key_to_id: HashMap<Cow<'static, str>, ViewId>` (`:162`)
- `view_paths: HashMap<ViewId, Vec<usize>>` (`:174`)
- `text_measurements: HashMap<ViewId, (f32, f32)>` (`:178`)
- `scroll_offsets: HashMap<ViewId, InterpolatedOffset>` (`:219`)

Per node visited in `generate_clipped_scene_recursive`, scene gen does:

1. `tree.get_node_for_view(view.id())` — HashMap probe (`view_tree_scene.rs:148`)
2. `tree.get_layout(node)` — Taffy internal lookup (`:151`)
3. `tree.get_scroll_offset_current(view.id())` — HashMap probe (when scrolled, `view_tree_scene.rs:77` and elsewhere)

`ViewId` is allocated by an atomic counter (dense, monotonic), so a `Vec<Option<…>>` (or `SlotMap`) indexed by `ViewId` gives O(1) array indexing with cache-line locality and no hashing. The first lookup (`view_to_node`) is the highest-frequency one — it runs once per visited node in scene gen, hit-test, `for_each_view`, and several event paths.

### Finding C — Animated subtrees miss the scene cache by design, but pure-transform animations could be cheaper

`force_dirty_animated` (`scene_cache.rs:204`, called from `view_tree.rs:2608`) marks every animated key dirty before scene gen. This is correct: a `Rotate`/`Pulse`/`Breathe` animation's quads genuinely change every frame.

However: those animations are *transform-only* — they do not change layout, do not change clip chains, and do not change which quads or text items the subtree emits. They only change a transform applied at composition. Re-running scene-gen for the entire subtree to produce visually identical primitive lists (modulo a transform) is wasted work. A separate cache tier — "cached primitives + animated transform applied at compositor" — would let animated subtrees stay scene-cached.

This is narrower than the original audit suggested: Taffy layout is *not* invalidated by animation (verified — `force_dirty_animated` only touches `SceneCache::dirty_keys` and the animated-key set; it never calls into Taffy or `PersistentNode`). So the win is bounded to scene-gen cost for animated subtrees, not layout cost.

### Finding D — `record_visual_hashes` is a separate full walk after rebuild

After `build_layout_tree` returns, `view_tree.rs:454` calls `record_visual_hashes(&self.root, &mut self.scene_cache, None)` — another full DFS. The builder already visits every node and knows each view's style; threading a `&mut SceneCache` into the builder (or returning per-node hashes from the build) collapses this into the build walk. Lower magnitude than Finding A because rebuilds are not every-frame, but the win is free once the builder signature is touched for Finding A.

### Finding E — `for_each_view` does a generic recursive descent with no fast path

`for_each_view_recursive` (`view_tree_hit_test.rs:359`) is plain DFS over `view.children`. Several callers in lumina-ui use it for cross-cutting queries (focus traversal, accessibility snapshot enumeration). If `view_paths` (already maintained, `view_tree.rs:174`) were paired with a flat `Vec<&View>` materialized lazily on tree change, callers could iterate a contiguous slice. Low priority — only worth doing if profiling shows `for_each_view` callers in the top of the flame graph.

### Finding F — Hit-test bounds early-exit only triggers on clipping parents

`node_at_recursive` (`view_tree_hit_test.rs:65-67`) prunes a subtree only when `parent_clips && !inside_bounds`. This is correct: with `Overflow::Visible`, children may render outside parent bounds. But for typical app trees (where the majority of nodes are inside scroll containers, panels, or roots that *do* clip), the existing prune is already most of the win. No recommendation here — flagged because the original audit overstated the opportunity.

---

## 4. Recommendations, ranked by estimated impact

> **Estimates are educated guesses, not measurements.** They assume a representative widget-heavy frame (~500–1500 views, modest text density, one or two animated decorations). Measure with `tracing` spans or a real profiler before committing to a change. The point of the ranking is *relative* impact and effort, not absolute numbers.

### R1 — Fuse text collection (#1) into the builder (#2)

**Impact estimate:** ~6–10% reduction in *rebuild* frame cost. Rebuilds are not every frame, so amortized savings depend on Signal change rate. On Signal-heavy interactions (typing, dragging a slider that updates a label) this is felt directly.

**Effort:** Medium. Requires changing `build_node_recursive_with_reuse` to accept either a `&mut TextMeasurer` or a closure that resolves measurements, and removing the `text_info` Vec materialization at `view_tree.rs:1177`. Care needed around the existing measurement-cache hit logic at `view_tree.rs:1192–1209` — that logic must move into the builder, not be duplicated.

**Sketch:**
```rust
// Today (two walks):
let text_info = collect_text_info_with_keys_recursive(&self.root); // walk 1
// ... measure each entry, populate self.text_measurements ...
let root_node = build_node_recursive_with_reuse(&self.root, ...); // walk 2

// Proposed (one walk):
let root_node = build_node_recursive_with_reuse_measuring(
    &self.root,
    &mut self.layout,
    &mut self.text_measurement_cache,
    text_measurer, // looked up inline per text node
    &mut self.text_measurements,
    /* existing args */
);
```

### R2 — Replace `view_to_node` `HashMap` with `Vec<Option<NodeId>>` indexed by `ViewId`

**Impact estimate:** ~3–6% reduction in *every-frame* scene-gen cost on dense trees. Scales with node count. `ViewId` densely allocated by atomic counter (`api/view.rs`), so a `Vec` indexed by `ViewId.0 as usize` is a clean fit. Sparse-ID risk is bounded by the counter's monotonicity within a process.

**Effort:** Medium. Touches every accessor (`get_node_for_view`, `set_node_for_view`, the `clear()` path at `view_tree.rs:368`, etc.). Migration can be one map at a time — start with `view_to_node` (highest probe frequency), measure, then consider `scroll_offsets`.

**Caveat:** `ViewId` is `u64`. A naive `Vec` would over-allocate if the counter grows large across long sessions. Either (a) use `slotmap::SlotMap` which handles this, (b) cap the dense array to the high-water mark and fall back to a `HashMap` overflow (unlikely needed in practice), or (c) compact ID space at rebuild boundaries.

### R3 — Roll `record_visual_hashes` (#3) into the builder (#2)

**Impact estimate:** ~1–3% reduction in rebuild cost. The walk is cheap (just hash + map insert per keyed view) but it's free to fold once R1 has already restructured the builder signature.

**Effort:** Low if done alongside R1. Otherwise medium for the same reason as R1 — touching the builder signature is the bulk of the cost, regardless of what's folded in.

### R4 — Composition-time transform cache for pure-transform animations

**Impact estimate:** ~2–5% reduction on frames containing rotating/pulsing decorations. Highly workload-dependent — zero impact when no animations are active, larger impact on dashboards with many spinners.

**Effort:** High. Needs a new cache tier ("primitives valid, transform stale") and a way for the compositor to apply the time-varying transform without scene-gen re-entry. Worth a dedicated investigation doc before implementation.

### R5 — Cache scroll offsets walk-locally during scene gen

**Impact estimate:** ~1% on scroll-heavy frames. Compounds with R2 (becomes free once `scroll_offsets` is array-indexed). Low standalone priority.

**Effort:** Low if R2 lands first; otherwise not worth doing alone.

---

## 5. Suggested validation approach

Before committing to any of R1–R5:

1. Pick a representative scene. The `widgets_demo` example (lumina-ui) and `gallery` (planned) are reasonable. Animated subtrees should be exercised by `widgets_demo_web` or a spinner-heavy panel.
2. Add `tracing` spans around the named functions in §1. Capture span durations across 1000 frames in steady state and during a Signal-driven interaction (e.g. typing into a text input).
3. Compute the *fraction* of frame time spent in walks #1, #5, and the per-node HashMap lookups — those are the three hypotheses driving R1, R2, and R4. If real numbers disagree with the estimates above, re-rank.
4. Land changes one at a time with golden-test parity (`cargo test --features golden-tests`) and a before/after frame-time comparison on the same scene.

The goal of this document is to surface the structure, not to pre-commit an order. Measurement should drive the priority within R1–R5; the qualitative findings (A–F) are independently true regardless of which optimization is pursued first.
