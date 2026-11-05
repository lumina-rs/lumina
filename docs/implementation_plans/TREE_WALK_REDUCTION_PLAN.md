# Tree-Walk Reduction Implementation Plan

**Companion to:** `docs/analyses/TREE_WALK_MECHANICAL_SYMPATHY.md`
**Goal:** Land R1–R5 from the audit as three sequenced PRs, with measurement gates between them.
**Non-goal:** Pre-committing to PR3 before PR1+PR2 measurements justify the surface area.

---

## Sequencing rationale

```
PR1 (R1+R3)  ──┐
               ├──▶  PR2 (R2+R5)  ──▶  measure  ──▶  PR3 (R4) [conditional]
PR2 (R2+R5) ───┘
```

- **R1 + R3** share the builder's signature change. Folding R3 in costs near-zero extra work; doing them separately means touching `build_node_recursive_with_reuse` twice.
- **R2 + R5** share the lookup-locality concern. R5 is a one-line consequence of R2 step 2b; if 2b doesn't ship, R5 is not worth doing alone.
- **PR3 (R4)** is gated on profiling. The audit's frame-time estimates are guesses. If PR1+PR2 already deliver the expected wins, R4's surface area may not be worth the risk.

---

## PR1 — Fuse text collection and visual-hash recording into the builder

**Files touched (primary):**
- `src/layout/tree_helpers.rs` — extend `build_node_recursive_with_reuse` signature; remove `collect_text_info_with_keys_recursive` from public API.
- `src/layout/view_tree.rs` — remove walks at `:1177` and `:454`; fold their work into the build call.
- `src/layout/scene_cache.rs` — make `record_visual_hash` callable from inside the builder (already pub(super), confirm path).

### Signature change

```rust
// Before
pub fn build_node_recursive_with_reuse(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    old_key_to_node: &mut HashMap<Cow<'static, str>, NodeId>,
    old_persistent: &HashMap<Cow<'static, str>, PersistentNode>,
    new_persistent: &mut HashMap<Cow<'static, str>, PersistentNode>,
    stats: &mut DiffStats,
    parent_overflow: Overflow,
) -> Result<NodeId, LayoutError>

// After
pub fn build_node_recursive_with_reuse(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    old_key_to_node: &mut HashMap<Cow<'static, str>, NodeId>,
    old_persistent: &HashMap<Cow<'static, str>, PersistentNode>,
    new_persistent: &mut HashMap<Cow<'static, str>, PersistentNode>,
    stats: &mut DiffStats,
    parent_overflow: Overflow,
    // --- new ---
    text_ctx: &mut TextBuildContext<'_>,
    scene_cache: &mut SceneCache,
    path: &mut String,
) -> Result<NodeId, LayoutError>
```

Where:

```rust
pub struct TextBuildContext<'a> {
    pub measurer: &'a mut TextMeasurer,
    pub measurement_cache: &'a mut HashMap<Cow<'static, str>, CachedTextMeasurement>,
    pub measurements_out: &'a mut HashMap<ViewId, (f32, f32)>,
    pub live_text_keys: &'a mut HashSet<Cow<'static, str>>,
}
```

### Per-node flow inside the builder

For each visited view:

1. **Path bookkeeping** — push child index onto `path` (mirror `tree_helpers.rs:289–299`); restore on exit.
2. **Text node fast path** — if `view.text_content.is_some()` and non-empty:
   - Synthesize key: `view.get_key()` if present, else `format!("__t{path}")`.
   - Probe `text_ctx.measurement_cache`; on hit, record `(view_id, size)` into `measurements_out`. On miss, measure via `text_ctx.measurer`, populate cache, then record.
   - Insert key into `text_ctx.live_text_keys`.
   - Apply size to Taffy style (existing `apply_text_min_size` logic).
3. **Visual hash** — if `view.key.is_some()`:
   - Compute style hash (existing `hash_layout_affecting_style` or whatever name it carries).
   - `scene_cache.record_visual_hash(key.clone(), hash)`.
4. **Recurse children** — pass everything down.

### Call site changes in `view_tree.rs`

```rust
// Delete: view_tree.rs:1177-1230 (text_info collection + cache probe loop)
// Delete: view_tree.rs:454 (record_visual_hashes call)
// Modify: view_tree.rs:379 and view_tree.rs:796 (build_node_recursive_with_reuse calls)
//         to pass the new TextBuildContext, &mut scene_cache, &mut path.
```

### Acceptance criteria

- `cargo test --features golden-tests` green; no golden image deltas.
- `cargo test --features "golden-tests,example-scenes" --test example_smoke_tests` green.
- `tracing` span around `compute_layout_with_text_internal` shows reduced wall time on a rebuild-heavy scene (typing into a text input). Capture before/after.
- `text_measurement_cache` hit rate unchanged (instrument with debug-level tracing on the probe site).
- The deprecated `collect_text_info_with_keys_recursive` is deleted, not left as a wrapper.

### Risks

| Risk | Mitigation |
|------|------------|
| Path-key drift between old collector and new in-builder synthesis breaks measurement cache hits | Unit test: build the same tree two ways, assert identical `live_text_keys` sets |
| Visual hashes recorded in wrong order vs. existing `record_visual_hashes` | Audit ordering at `tree_helpers.rs:845` — confirm depth-first child iteration matches builder order |
| Borrow conflicts: `&mut self` borrows `text_measurement_cache` while also calling builder | Use existing `std::mem::take` pattern (precedent: `view_tree.rs:2615` takes `scene_cache`) |

### Rollback

Single PR, single revert. No data migrations.

---

## PR2 — Lower per-node lookup cost

Two-step: ship 2a, measure, decide on 2b.

### Step 2a — Replace SipHash with a faster hasher on hot-path maps

The five hot-path `HashMap`s at `view_tree.rs:160–219` use `std::collections::HashMap`'s default SipHash, which is DoS-resistant but ~3–5× slower per probe than non-cryptographic alternatives. None of these maps take untrusted keys (ViewIds are internal counters, keys are author-supplied `&'static str` or path-derived), so DoS resistance is unused overhead.

Three options for swapping the hasher — pick before starting PR2a:

#### Option A — Add `rustc-hash` as a direct dependency

```rust
// Before
use std::collections::HashMap;
pub(super) view_to_node: HashMap<ViewId, NodeId>,
// After
use rustc_hash::FxHashMap;
pub(super) view_to_node: FxHashMap<ViewId, NodeId>,
```

- **Cost:** Zero new crates in the build graph — `rustc-hash` is already pulled in transitively via taffy/wgpu (verified: `cargo tree | grep rustc-hash` shows v1.1.0 and v2.1.2 already present). Cargo dedupes.
- **Unsafe:** None. Verified by inspection of the v2.1.2 source (675 LOC across 3 files, `grep unsafe` returns nothing). `#![no_std]` by default. Compatible with lumina-ui's `#![deny(unsafe_code)]`.
- **Maintenance:** Maintained by the rust-lang org (it's the same hasher rustc uses internally).
- **Tradeoff:** Adds a *direct* dep even though it's already a transitive one. Some shops treat direct vs transitive as meaningfully different for supply-chain auditing.

#### Option B — Vendor FxHash inline

Add `src/util/fx_hasher.rs` (~30 LOC of arithmetic — multiply-rotate-xor on `usize` chunks) plus a `FxBuildHasher: BuildHasher` impl. Then:

```rust
use crate::util::fx_hasher::FxBuildHasher;
pub(super) view_to_node: HashMap<ViewId, NodeId, FxBuildHasher>,
```

- **Cost:** ~30 LOC under our control. Zero supply chain surface.
- **Unsafe:** None required (FxHash is pure integer arithmetic).
- **Maintenance:** We own it. The algorithm is stable — no upstream churn to track.
- **Tradeoff:** Reinventing a wheel that already exists in the build. Slightly more code to test (basic correctness: same input → same hash; collision rate sanity check).
- **Precedent:** `firefox`, `swc`, and several other projects vendor FxHash specifically to avoid the dep.

#### Option C — Skip 2a entirely

Don't change the hasher. Go straight to 2b (per-tree dense IDs) if measurement justifies it, or stop after PR1 if it doesn't.

- **Cost:** Zero.
- **Tradeoff:** Forfeits the 1.5–3% estimated win from a hasher swap. That estimate is a *guess* — actual delta depends on how often `get_node_for_view` shows up in the flame graph. If it's not in the top 10, this option is correct.

**Recommended decision process:** After PR1 lands and instrumentation is in, look at the flame graph. If HashMap probes are visible, pick A or B. If they aren't, pick C. The choice between A and B is a values call, not a performance call — both perform identically.

**Files touched (A or B):**
- `src/layout/view_tree.rs:160–219` — change five `HashMap` types.
- `src/layout/scene_cache.rs` — same for `dirty_keys`, `fragments`, `prev_visual_hashes`, `next_visual_hashes`, `animated_keys` if they're on the hot path (verify via tracing first).
- `Cargo.toml` workspace deps (Option A only) or `src/util/fx_hasher.rs` + `mod` declaration (Option B only).

`FxHashMap` (Option A) and `HashMap<_, _, FxBuildHasher>` (Option B) are `pub(super)`, so the type change is internal and doesn't ripple to the public API.

**Acceptance:** Golden tests green; `tracing` shows ≥ 1.5× speedup on `get_node_for_view` hot calls in scene gen.

### Step 2b — Per-tree dense view IDs (conditional)

**Trigger:** Land 2b only if 2a's measured improvement is < 50% of the audit's R2 estimate (i.e. < ~1.5%).

**Design:**

Add to `ViewTree`:

```rust
pub(super) dense_id_of: FxHashMap<ViewId, u32>,
pub(super) view_to_node_dense: Vec<Option<NodeId>>,
```

During `build_layout_tree`, assign monotonic dense IDs in build order. `get_node_for_view` becomes:

```rust
pub fn get_node_for_view(&self, id: ViewId) -> Option<NodeId> {
    let dense = *self.dense_id_of.get(&id)?;
    self.view_to_node_dense.get(dense as usize).copied().flatten()
}
```

Net cost: one HashMap probe (smaller table, hits L1) + one indexed read. Same probe count as today, but the second probe is now a contiguous array read.

**Risk:** Dense IDs are frame-local. Code that caches `ViewId` across rebuilds must re-resolve. Audit all `ViewId` storage outside `ViewTree` (`view_tree_events.rs`, `drag.rs`, `focus.rs`).

**Acceptance:** Same as 2a, plus: cross-frame `ViewId` references continue to resolve correctly (golden test for drag-across-rebuild).

### R5 — Walk-local scroll-offset slice (folded into 2b if 2b ships)

If 2b ships, also add `scroll_offsets_dense: Vec<Option<InterpolatedOffset>>` indexed by dense ID. Scene-gen reads become array indexing. If 2b does *not* ship, skip R5 — the standalone win is < 1%.

---

## PR3 — Composition-time transform cache for animations

**Gated on:** PR1+PR2 landed and measured. PR3 only proceeds if profiling shows scene-gen time on animated frames is meaningfully above non-animated baseline.

### Scope discipline

**In scope:** Single-quad animated views with `ContinuousAnimation::{Rotate, Pulse, Breathe}`. The spinner case. Roughly, views where `view.children.is_empty()` and the animation modifies only a transform / opacity / color — not layout.

**Out of scope (deferred):** Animated containers with descendants. Cached quads have absolute coordinates baked in; rotating a parent requires re-deriving descendant positions. The full fix is a coordinate-system change (cache in parent-relative space, apply parent transform at emission). Document as known limitation, file as separate plan.

### Design

Add to `scene_cache.rs`:

```rust
pub(super) struct AnimatedFragment {
    /// The base (un-transformed) primitives for this view.
    base_quads: Vec<CachedQuad>,
    base_text: Vec<PositionedText>,
    /// Animation descriptor — evaluated at emission time.
    animation: ContinuousAnimation,
    /// Cached metadata (style hash, size, clip context) for cache validation.
    validation: FragmentValidation,
}

pub(super) animated_fragments: FxHashMap<Cow<'static, str>, AnimatedFragment>,
```

In `view_tree_scene.rs:generate_clipped_scene_recursive`, augment the cache check at `:164`:

```rust
if let Some(ref key) = view.key {
    // Existing fragment cache path...
    if !scene_cache.is_dirty(key) && let Some(cached) = scene_cache.get(key) { ... }

    // NEW: animated fragment path
    if scene_cache.is_animated_only_dirty(key)
        && let Some(animated) = scene_cache.get_animated(key)
        && validate_animated_fragment(animated, current_size, ctx) {
        let transform = evaluate_animation(&animated.animation, frame_time);
        emit_with_transform(animated.base_quads, animated.base_text, transform, quads, text_items);
        return; // skip subtree
    }
}
```

`is_animated_only_dirty(key)` is true iff the *only* reason `key` is dirty is `force_dirty_animated`. This requires tracking dirty source: extend `dirty_keys: FxHashSet<Cow<…>>` to `dirty_keys: FxHashMap<Cow<…>, DirtySource>` where `DirtySource` is a bitflags `STYLE | SIZE | CLIP | ANIMATION_ONLY`.

### Acceptance criteria

- New golden tests: spinner rotates correctly across frames (compare frame N and N+1; transform must visibly differ; quad geometry must match).
- New golden test: animated view with non-animation invalidation (e.g. style change) takes the full-rebuild path correctly.
- Tracing: scene-gen time on a spinner-heavy scene drops to within 5% of non-animated baseline.
- Single-quad-only restriction enforced by an `is_eligible_for_animated_cache(view)` guard; multi-child animated views fall through to the existing path.

### Risks

| Risk | Mitigation |
|------|------------|
| `DirtySource` bitflags change ripples through scene_cache callers | Audit all `dirty_keys.insert` sites at PR-start; there are < 10 |
| Eligibility check misses an edge case (e.g. text content + animation) | Conservative guard: require `view.children.is_empty() && view.text_content.is_none()` initially |
| Animation evaluation logic duplicated between base path and cache path | Extract `evaluate_animation_transform` into a shared function in `view_tree_render.rs` first, as a no-op refactor pre-PR |

### Rollback

Feature-gate behind a `Cargo.toml` feature (`animated_scene_cache`) for one release cycle. Default off; enable in `widgets_demo_web` for soak testing first.

---

## Cross-PR validation plan

### Instrumentation (land before PR1)

Add `tracing` spans to:

- `compute_layout_with_text_internal` (`view_tree.rs:1140-ish`) — overall layout pass
- `collect_text_info_with_keys_recursive` (will be deleted by PR1)
- `build_node_recursive_with_reuse`
- `record_visual_hashes`
- `generate_clipped_scene` (`view_tree_scene.rs:42`)
- `generate_clipped_scene_recursive` — sample only every Nth call to avoid trace flood
- `force_dirty_animated`

Capture:
- 1000 frames steady-state on `widgets_demo` (no input).
- 1000 frames during text-input typing (Signal-driven rebuilds).
- 1000 frames on a spinner-heavy scene (animation-driven cache misses).

### Decision points

| After | Decision |
|-------|----------|
| Instrumentation lands | Confirm baseline numbers match audit assumptions; revise estimates if they don't |
| PR1 lands | Measure rebuild-frame delta. Expected: 6–10%. If < 3%, investigate why before PR2 |
| PR2 step 2a lands | Measure scene-gen delta. Expected: 1.5–3% from FxHashMap alone |
| PR2 step 2a measured | Decide on 2b. Trigger: < 1.5% improvement on hot lookups |
| PR2 fully landed | Decide on PR3. Trigger: animated frames > 1.2× non-animated baseline |

### Golden-image discipline

Every PR must:
1. Run `cargo test --features golden-tests` and `cargo test --features "golden-tests,example-scenes" --test example_smoke_tests`.
2. If any scene moves, run `scripts/review_renders.sh` and judge each moved render before accepting it.
3. Per CLAUDE.md feedback (`feedback_golden_images.md`): regenerate and visually verify after visual-pipeline changes even if no golden file changed.

---

## Out-of-scope explicitly

- Replacing Taffy. Lumina's flex/grid solver is upstream and fast enough.
- Async text measurement on a thread pool. Listed as Finding A's two-phase variant in the audit; deferred until single-threaded measurements show text measurement is the dominant rebuild cost.
- Restructuring `View` storage (currently `Vec<View>` nested — already cache-friendly per Finding §3 in the audit).
- Hit-test optimizations. Audit Finding F documented current early-exit is sufficient.

---

## Summary

| PR | Recommendations | Estimated impact | Effort | Risk | Gating |
|----|-----------------|------------------|--------|------|--------|
| PR1 | R1 + R3 | 6–10% on rebuild frames | Medium | Low | None — ship first |
| PR2a | R2 (FxHashMap) | 1.5–3% on every frame | Low | Very low | After PR1 |
| PR2b | R2 (dense IDs) + R5 | 1.5–4% on every frame | Medium-High | Medium | Conditional on 2a result |
| PR3 | R4 | 2–5% on animated frames | High | Medium-High | Conditional on PR1+PR2 result |

Each PR is independently revertible. The plan trades upfront commitment for a measurement-gated walk through the option tree — no design surface gets touched without evidence it's the next-highest-leverage move.
