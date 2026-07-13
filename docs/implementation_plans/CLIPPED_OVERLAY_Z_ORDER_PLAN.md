# Clipped Pipeline: Overlay Z-Order Fix

**Status:** IMPLEMENTED — the per-overlay phase design below shipped
(`overlay_index` on `ClippedQuadGroup`, per-overlay quad/text phases in
`render_clipped_quads`); the status line was never updated. The remaining
*intra-phase* gap (a quad lifted above text within one phase) was closed by
z-band cuts — see `docs/completed/CLIPPED_TEXT_Z_BANDING_PLAN.md`, which
generalizes this plan's phase splitting to every phase.

**Problem:** In the clipped rendering path (`animated_clipped_view_tree` → `render_clipped_quads`), main-tree text renders on top of overlay quad backgrounds (e.g., menu dropdown backgrounds). The non-clipped path (`animated_view_tree` → `render_with_auto_backdrop` → `render_simple`) does not have this issue.

## Root Cause

Two bugs combine to produce the issue:

### Bug 1: No quad/text interleaving

`render_clipped_quads` (compositor.rs:2607) renders ALL quads (main + overlay) in quad-only passes, then calls `render_queued_text()` (compositor.rs:3266) which renders ALL text (main + overlay) in a single pass on top. Neither pass uses depth testing (`depth_stencil_attachment: None`), so painter's algorithm determines visibility: text always appears on top of quads.

The non-clipped path avoids this via `SortedRenderData::from_items()` (state.rs:226), which interleaves quads and text into z-sorted batches. The executor draws `Quads → Text → Quads → Text → ...` in z-order, so overlay quads at z=1000 are drawn after main-tree text at z=50, occluding it.

### Bug 2: `current_max_z` not set

`render_clipped_quads` computes `max_z` across all quad groups (compositor.rs:2731-2735) but never stores it in `state.current_max_z`. When `render_queued_text` runs, text.rs:228 falls back to computing max_z from text-only z-values. This means quad and text z-normalization use different scales — even with depth testing, z-values wouldn't be comparable.

Additionally, `render_overlays()` (renderer.rs:2024-2050) never sets `render_layer = Overlay` on overlay text — it inherits `RenderLayer::Background` (the default from `generate_render_data()`). And `generate_clipped_positioned_text()` (view_tree_text.rs:519) also defaults all text to `RenderLayer::Background`. There is no mechanism to distinguish main-tree text from overlay text at render time.

## Design

### Approach: Per-overlay phased rendering (2 + 2N phases)

The clipped path cannot use `SortedRenderData` interleaving because it needs per-group scissor rects for `Overflow::Hidden` support. Instead, split rendering into explicit phases that reproduce the same visual ordering.

A naive four-phase split (main quads → main text → all overlay quads → all overlay text) breaks with multiple stacked overlays: overlay 1's text would draw after overlay 2's background, bleeding through. The non-clipped path handles this automatically because everything is one z-sorted stream. We need per-overlay phases to match:

```
1.  Main quads          (clipped groups, overlay_index == None)
2.  Main text           (z < OVERLAY_Z_OFFSET)
3.  Overlay 0 quads     (overlay_index == 0)
4.  Overlay 0 text      (OVERLAY_Z_OFFSET * 1 <= z < OVERLAY_Z_OFFSET * 2)
5.  Overlay 1 quads     (overlay_index == 1)
6.  Overlay 1 text      (OVERLAY_Z_OFFSET * 2 <= z < OVERLAY_Z_OFFSET * 3)
...
```

Text is partitioned by z-range using the existing `OVERLAY_Z_OFFSET` constant (1000.0, renderer.rs:1924). Each overlay's text has z in `[1000*(i+1), 1000*(i+2))`, which is already guaranteed by `render_overlays()`.

### Why not depth testing?

Neither the quad nor text render passes currently use depth buffers. Adding depth testing would require:
- Creating/managing a depth buffer alongside the stencil buffer
- Ensuring both quad and text shaders write depth correctly
- Handling the interaction between depth and stencil passes

This is far more invasive than phase splitting, and no other render path uses depth testing. The phased approach achieves the same result with the existing painter's algorithm.

### Why not SortedRenderData in the clipped path?

`SortedRenderData` builds a flat list of interleaved batches. The clipped path needs per-group scissor rects, stencil shapes, and alpha masks — each group has its own clipping context. Interleaving quads from different clip regions into a single batch list would lose that per-group context. The phased approach preserves the existing clipping infrastructure.

## Implementation

### Step 1: One ClippedQuadGroup per overlay

**File:** `src/layout/types.rs` — `ClippedQuadGroup` struct, ~line 59

Add a field to identify overlay groups and which overlay they belong to:

```rust
pub struct ClippedQuadGroup {
    pub clip_rect: Option<[f32; 4]>,
    pub clip_shapes: Vec<ClipRegion>,
    pub alpha_mask: Option<AlphaMaskRegion>,
    pub quads: Vec<Quad>,
    pub overlay_index: Option<usize>,  // NEW: None = main tree, Some(i) = overlay i
}
```

Update all existing `ClippedQuadGroup` construction sites to set `overlay_index: None`. Search for `ClippedQuadGroup {` across the codebase — these are in `generate_animated_clipped_quads` and related functions in the layout module.

**File:** `src/backend/renderer.rs` — `animated_clipped_view_tree()`, ~line 1883-1896

Currently all overlay quads are pushed into a single group. Change to push one group per overlay. This requires changing `render_overlays()` to communicate per-overlay boundaries back to the caller, or restructuring the overlay loop to happen inline:

```rust
// Current: one group for all overlays
let mut overlay_quads = Vec::new();
self.render_overlays(tree, &mut overlay_quads, ...);
groups.push(ClippedQuadGroup { quads: overlay_quads, overlay_index: None, ... });

// New: one group per overlay
for (i, overlay) in tree.overlays().enumerate() {
    let mut overlay_quads = Vec::new();
    // ... generate quads for this overlay (backdrop + content)
    // ... queue text for this overlay
    if !overlay_quads.is_empty() {
        groups.push(ClippedQuadGroup {
            clip_rect: None,
            clip_shapes: Vec::new(),
            alpha_mask: None,
            quads: overlay_quads,
            overlay_index: Some(i),
        });
    }
}
```

This may require inlining the per-overlay body of `render_overlays()` or refactoring it to accept a callback/accumulator. The existing `render_overlays()` must continue to work for the non-clipped path (which collects all overlay quads into one flat vec).

### Step 2: Set `current_max_z` in the clipped path

**File:** `src/compositor/compositor.rs` — `render_clipped_quads()`, after line 2735

```rust
let max_z = converted_groups
    .iter()
    .flat_map(|(_, _, _, instances)| instances.iter().map(|q| q.position[2]))
    .fold(1.0_f32, |acc, z| acc.max(z));

self.state.current_max_z = Some(max_z);  // NEW — sync text z-normalization with quads
```

This ensures text z-values are normalized against the same max_z as quads, which is necessary for correct z-ordering even within the text-only passes.

### Step 3: Expose overlay count to the compositor

`render_clipped_quads` needs to know how many overlays exist to iterate phases. Two options:

**Option A:** Count from the groups themselves — `group_ranges.iter().filter_map(|g| g.overlay_index).max()` gives the highest overlay index.

**Option B:** Pass `num_overlays` as a parameter to `render_clipped_quads`. This is cleaner but changes the API.

Option A is simpler. The `GroupRange` struct (internal to `render_clipped_quads`) already needs the `overlay_index` field added:

```rust
struct GroupRange {
    clip_rect: Option<[f32; 4]>,
    has_stencil: bool,
    has_alpha_mask: bool,
    alpha_mask: Option<AlphaMaskRegion>,
    stencil_start: u32,
    stencil_count: u32,
    content_start: u32,
    content_count: u32,
    overlay_index: Option<usize>,  // NEW
}
```

### Step 4: Phased rendering loop

**File:** `src/compositor/compositor.rs` — end of `render_clipped_quads()`, replacing lines ~3263-3268

Replace the single `render_queued_text()` call with a phased structure:

```rust
const OVERLAY_Z_OFFSET: f32 = 1000.0;  // Match renderer.rs:1924

// Take all queued text for partitioning
let all_text = std::mem::take(&mut self.state.queued_text);

// Determine overlay count from group metadata
let num_overlays = group_ranges.iter()
    .filter_map(|g| g.overlay_index)
    .map(|i| i + 1)
    .max()
    .unwrap_or(0);

// --- Phase 1: Main-tree quads (already rendered above, skip overlay groups) ---
// The existing quad rendering loop needs a filter: skip groups where overlay_index.is_some()

// --- Phase 2: Main-tree text ---
let (main_text, overlay_text): (Vec<_>, Vec<_>) = all_text
    .into_iter()
    .partition(|t| t.z_index < OVERLAY_Z_OFFSET);
self.state.queued_text = main_text;
self.render_queued_text(&device, &queue, encoder, target)?;

// --- Phases 3..2+2N: Per-overlay quads then text ---
let mut remaining_text = overlay_text;
for overlay_idx in 0..num_overlays {
    // Overlay quads: render groups with matching overlay_index
    // (same quad rendering logic, LoadOp::Load, filter by overlay_index == Some(overlay_idx))

    // Overlay text: partition by z-range
    let z_lo = OVERLAY_Z_OFFSET * (overlay_idx + 1) as f32;
    let z_hi = OVERLAY_Z_OFFSET * (overlay_idx + 2) as f32;
    let (this_overlay, rest): (Vec<_>, Vec<_>) = remaining_text
        .into_iter()
        .partition(|t| t.z_index >= z_lo && t.z_index < z_hi);
    remaining_text = rest;

    self.state.queued_text = this_overlay;
    self.render_queued_text(&device, &queue, encoder, target)?;
}
```

### Step 5: Extract quad group rendering into a helper

To avoid duplicating the quad rendering logic (non-stencil / stencil / alpha-mask passes), extract it into an internal method:

```rust
fn render_quad_groups(
    &self,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    group_ranges: &[GroupRange],
    load_op: wgpu::LoadOp<wgpu::Color>,
    // ... other params
) -> Result<(), CompositorError>
```

Call it `1 + N` times: once for main groups (`overlay_index == None`, with clear), then once per overlay (`overlay_index == Some(i)`, with load).

**Important detail:** The first quad pass uses `LoadOp::Clear` (line 2826-2834). All subsequent passes (overlay quads and all text) must use `LoadOp::Load` to preserve previously rendered content. This is already the case for `render_queued_text` (text.rs:287: `load: wgpu::LoadOp::Load`).

## Key Files

| File | Changes |
|------|---------|
| `src/layout/types.rs` | Add `overlay_index: Option<usize>` to `ClippedQuadGroup` |
| `src/backend/renderer.rs` | Push one group per overlay; keep `render_overlays()` working for non-clipped path |
| `src/compositor/compositor.rs` | Set `current_max_z`; phased rendering loop; extract quad group helper |
| `src/layout/view_tree.rs` (or wherever `ClippedQuadGroup` is constructed) | Set `overlay_index: None` at all existing construction sites |

## Testing

1. **Visual test:** Run a lumina-ui example with overlays (menu, dialog, select dropdown). Overlay backgrounds must fully occlude main-tree text behind them. Overlay text must remain visible on top of overlay backgrounds.

2. **Regression:** Run `cargo test` in both lumina and lumina-ui. The non-clipped path must not be affected.

3. **Golden images:** Any lumina-ui golden tests using overlays should be re-verified. If overlays were previously broken in goldens, baselines may need updating.

4. **Edge cases:**
   - Multiple stacked overlays (each overlay's quads must occlude the previous overlay's text)
   - Overlay with backdrop blur (frosted glass effect)
   - Clipped content scrolled behind an overlay
   - Empty overlay (no quads, only backdrop dim)

## Non-Goals

- Depth testing infrastructure — not needed, painter's algorithm is sufficient
- Porting `SortedRenderData` to the clipped path — incompatible with per-group scissor rects
- Changing the non-clipped path — it already works correctly
- Backdrop blur in the clipped path — separate issue, not addressed here
