# Clipped Path Backdrop Blur Plan

**Status:** COMPLETE — Slices 1–11 merged to `main` (`d6acaa3`). Slice 12 was a
manual visual check of the Glass theme in `widgets_demo`, not code; the SSIM
parity test from Slice 11 is the standing regression gate.
**Worktree:** `<workspace>/lumina-clipped-backdrop-blur` (branch `clipped-backdrop-blur`)

## Slices

The implementation is broken into small, independently-verifiable slices. Each slice lands as one commit with the existing golden suite passing (the 11 pre-existing failures on `main` — 8 text/font from Inter bundling, 3 unrelated — are tracked as baseline; no slice should introduce or resolve them). Update this section on every commit: move the slice to "Complete" with its hash, and move the next one to "In Progress".

### Complete

- [x] **Slice 1** — Render clipped path into a sample-able scene target. New `CompositorResources.clipped_scene_target` (exact-size, lazy). New `BlitPipeline::opaque_copy_pipeline` (`BlendState::REPLACE`) for the final scene→target blit. Side-effect: fixes latent vibrant-text-in-clipped-path crash at `compositor.rs:4933`. → **`1088da0`**
- [x] **Slice 2** — Phase reorder: scroll RTT rendering now happens *after* main tree rendering. Prerequisite for scroll-internal backdrop quads sampling scene_tex with main tree content drawn. → **`6e1383e`**
- [x] **Slice 3** — Multi-stratum data model. `ClippedGroupRange.content_start/content_count` → `strata: Vec<Stratum>`. Default behavior unchanged (single stratum per group, empty `backdrop_regions`). `content_start()` / `content_count()` / `has_backdrop()` accessors. → **`ba1e489`**
- [x] **Slice 4** — `run_backdrop_sub_pass` primitive + `BackdropCompositeTarget` enum in `compositor/render/backdrop_subpass.rs`. Orchestrates blit-to-blur-pool → blur ping-pong → composite-to-target for one stratum's worth of backdrop regions. Supports three target variants today: `Scene` (plain + scissor-clipped, with intersect logic), `AlphaMaskRtt` (with screen→RTT coordinate translation), `ScrollRtt` (full-screen-sized, no translation). Stencil-tested `Scene` is a recognized variant but returns an explicit error until Slice 6 wires the stencil composite pipeline. Dead code at this stage — caller is added in Slice 5. Includes 6 unit tests for the coordinate-translation helpers (`subtract_origin`, `intersect_scissor`). → **`b0f5af5`**
- [x] **Slice 5** — Per-stratum rendering for plain (non-stencil, non-mask) groups. Stratum accumulation splits `scaled_quad_buffer` at backdrop-quad z-boundaries (corrected from plan pseudocode: first backdrop always creates a boundary; regions assigned to the just-closed stratum via `last_mut`, no post-loop fixup needed). `build_material_uniforms` helper in `backdrop_subpass.rs` for upfront uniform preparation. Cross-group batching breaks on `has_backdrop()`. `clipped_backdrop.rs` golden: checkerboard behind `glass_clear()`, auto-path control + clipped-path under test. 9 unit tests for `compute_stratum_boundaries`. → **`a5eaa07`**
- [x] **Slice 6** — Stencil-test composite variant. `OnceCell`-based lazy `dynamic_material_pipeline_stencil` + `dynamic_copy_pipeline_stencil` on `MaterialPipeline`, created via `ensure_stencil_variants`. `encode_composite_with_region_index_stencil` mirrors the non-stencil encode with `depth_stencil_attachment` and `set_stencil_reference`. `StencilCompositeParams` struct. `composite_region_standard_stencil` in `composite.rs`. `run_backdrop_sub_pass` now dispatches to the stencil path when `BackdropCompositeTarget::Scene { stencil_test: Some(..) }` and calls `ensure_stencil_variants` upfront. Dead code at this stage — wired in Slice 7. → **`e5c7834`**
- [x] **Slice 7** — Wire stencil-clipped groups to walk strata and call `run_backdrop_sub_pass` with `Scene { stencil_test: Some(..) }`. Restructured stencil-clipped content pass: resource borrows scoped per-pass so immutable content draws and mutable backdrop sub-passes alternate cleanly. Stencil buffer persists across all strata (never cleared between stratum boundaries). `clipped_backdrop_stencil.rs` golden: checkerboard + `glass_clear()` panel inside ellipse stencil clip. → **`88d5ce2`**

- [x] **Slice 8** — Wire alpha-mask coalesced loop to walk strata per group and call `run_backdrop_sub_pass` with `AlphaMaskRtt` target. Restructured coalesced RTT pass: when any group has backdrop regions, per-stratum rendering drops and recreates the RTT pass around backdrop sub-passes (encoder must be free for the sub-pass). Non-backdrop groups retain the single-pass fast path. RTT views cloned upfront so immutable resources borrow releases before `&mut` for sub-passes. `clipped_backdrop_alpha_mask.rs` golden: checkerboard + `glass_clear()` panel inside rounded-rect alpha mask. → **`b14cf43`**

- [x] **Slice 9** — Wire Phase 0b scroll RTT loop to walk strata per group and call `run_backdrop_sub_pass` with `ScrollRtt` target. When any group in a scroll container has backdrop regions, the batched `render_clipped_quad_groups_to_target` path is replaced with per-stratum rendering: each stratum's content draws into the scroll RTT, then its backdrop sub-pass runs sourcing from `scene_tex`. Non-backdrop scroll containers retain the single-pass batch path. `clipped_backdrop_scroll.rs` golden: checkerboard + `glass_clear()` panel inside scroll container. → **`e57a065`**

- [x] **Slice 10** — Nested glass + overlay goldens. Three new golden test files exercising rendering paths wired in Slices 5–9 with no new rendering code: `clipped_backdrop_nested.rs` (multi-stratum within one group — two glass panels at different z values, upper blurs lower's composited result; justifies the multi-stratum architecture), `clipped_backdrop_overlay.rs` (glass panel in overlay group, Phase N rendering with backdrop sub-pass sourcing from scene_tex), `clipped_backdrop_cascade_groups.rs` (glass panels across multiple consecutive plain groups, verifying cross-group batching breaks correctly on `has_backdrop()`). → **`2fac84d`**

- [x] **Slice 11** — SSIM parity test between auto-path and clipped-path. Added `compute_ssim` utility to `src/testing/golden.rs` (8×8 block-based SSIM on Rec. 709 luminance, 5 unit tests). New `glass_parity_auto_vs_clipped` test in `glass_comparison.rs` renders the Apple-style background scene with `Material::glass_regular_dark()` through both `render_with_auto_backdrop` and `render_clipped_quads`, asserts SSIM > 0.97. Measured SSIM = 0.999992 — the two paths are virtually identical.

### In progress
- [ ] **Slice 12** — Manual verification in `<workspace>/lumina-ui-glass-theme`: `cargo run --example widgets_demo`, ⌘D × 5 to Glass theme, visually confirm panels and menus show real Gaussian blur and lens displacement over the indigo→orange wallpaper.

### Notes for anyone picking this up

- The slices are ordered so each one compiles cleanly and the full golden suite still passes before the next one starts. If you land something that breaks existing goldens, you've either (a) introduced a regression or (b) discovered a case the previous slice missed — investigate before moving on.
- The "pre-existing baseline" of failing goldens on `main` is 11 tests. Any count other than 11 after your slice is a signal. The exact names are in `git stash` + test runs early in the PR history; the pattern is: 8 × `text::*` (Inter font bundling) + `overflow_clip::golden_viewtree_overflow_rounded` + 2 × `sdf_vs_alpha_mask_aa::*`.
- `glass_comparison.rs`, `vibrant_text.rs`, and `backdrop_text.rs` are **snapshot generators**, not regression tests — their `save_image(...)` call is unconditional, so every test run will show their goldens as modified. Revert with `git checkout -- tests/golden/{glass_comparison,vibrant_text,backdrop_text}/` before committing.
- **Commit hash workflow**: each slice's commit message should be self-contained, but the plan's "Complete" entry needs the hash *after* the commit lands. Resolve this by writing the plan update for slice N (marking it complete with its hash) into slice N+1's commit, alongside the new code for slice N+1. The current slice's plan entry stays in "In progress" until the next slice ships.

## Problem

`Compositor::render_clipped_quads` (the path every view-tree app flows through via `Renderer::animated_clipped_view_tree`) has zero backdrop blur support. Quads with `FLAG_NEEDS_BACKDROP` set or with materials whose `backdrop_blur_enabled != 0` render with their static surface effects (border, shadow, `glass_fill_color`) but the GPU blur and lens displacement passes never run. The flag plumbing through `Quad::to_instance` (`api/quad.rs:660-668`) is correct; the clipped path simply never reads it.

The non-clipped path (`render_with_auto_backdrop` → `plan_backdrop`, `compositor/render/mod.rs:346` and `compositor/render/plans.rs:161`) handles backdrops correctly via a multi-pass blit/blur/composite pipeline. The clipped path uses none of that machinery.

## Constraint

`animated_clipped_view_tree` is load-bearing for `Overflow::Hidden`, scroll containers, alpha masks, overlays, and stencil clips — every widget in `lumina-ui` flows through it. The fix must add backdrop support to the clipped path, not move callers off it.

No workarounds. Full visual parity with `render_with_auto_backdrop` for the panel/menu/glass cases in `examples/materials/backdrop_demo.rs` and `tests/visual/glass_comparison.rs`.

## Architecture decisions

These are the locked-in choices from scoping. Each one cascades through everything below.

1. **The clipped path renders into `resources.render_targets.scene` instead of directly to the output texture**, with a single final blit from `scene` to the output at the end of `render_clipped_quads`. The scene texture already has `RENDER_ATTACHMENT | TEXTURE_BINDING | COPY_SRC | COPY_DST` (`backend/render_targets.rs:525-528`); the swapchain surface only has `RENDER_ATTACHMENT` (`backend/renderer.rs:536`), which is why the existing path cannot sample what it's rendering. Side effect: this also resolves the latent vibrant-text-in-clipped-path crash at `compositor.rs:4933` where `blit_output_to_scene` attempts to sample the swapchain.

2. **Phase 0a (scroll RTTs) is reordered to run after Phase 0b (main tree quads).** Scroll RTTs cannot run before main tree exists, because scroll-internal backdrop quads sample `scene_tex` (which now contains main tree). The original ordering had no documented rationale; the only consumer of scroll RTTs is the Phase 0c blit, which is order-independent of when the RTTs were filled.

3. **Multi-stratum per group.** A group containing N backdrop quads at distinct z values is split into N+1 strata. Each stratum's content renders, then a backdrop sub-pass runs for that stratum's regions, then the next stratum renders. This provides true z-cascaded backdrop blur within a single clip group: a glass card stacked on top of another glass card in the same parent will blur the lower card's already-composited result, not just the wallpaper. The existing `render_with_auto_backdrop` path is single-threshold globally; this plan exceeds that bar deliberately because building foundational infrastructure with a documented limitation is a debt nobody comes back to pay.

4. **A new stencil-test variant of the material composite pipeline.** Stencil-clipped groups use the stencil buffer for shape clipping; the composite for backdrop quads inside such groups must be stencil-tested in the same pass it draws, otherwise the blurred region spills outside the stencil shape (e.g., a star-shaped clip with a glass quad inside would show a rectangular blur visible outside the star).

5. **Cache eligibility for scroll RTTs containing backdrop quads is unchanged.** With phase reordering, the existing `rebuild_counter`-based invalidation plus `is_animating()` / `has_continuous_animations()` / `scroll_offsets_changed()` bypass conditions cover every case where Signal-driven content changes the backdrop source area. The pathological non-Signal external mutation case (e.g., a foreign texture updated outside the reactive system) is documented as a known limit, not a design constraint — handling it would require either a per-pixel diff or hashing the source area, both wasteful for a case `lumina-ui` doesn't produce.

## Architecture

### Render-target switch

`render_clipped_quads` currently writes everything to its `target: &wgpu::TextureView` parameter. Replace internal uses of `target` with `resources.render_targets.scene.view`. Add a final blit step at the end that copies `scene` to the original `target`. The blit is the same `blit_pipeline.encode_copy_isolated` operation used elsewhere and is essentially free (one full-screen pass).

Outcome: the work-in-progress framebuffer is sample-able from any subsequent pass, which is the precondition for backdrop blur to exist at all in this path.

### Phase order (after change)

```
0a.  Main non-scroll tree quads      → scene_tex
     (per group: multi-stratum loop with backdrop sub-passes)
0b.  Scroll RTTs                     → each scroll RTT
     (per group: multi-stratum loop with backdrop sub-passes
      sourcing from scene_tex which now has main tree)
0c.  Scroll RTT blits                → scene_tex
0d.  Main text + edit decorations    → scene_tex
N.   Per-overlay quads + text        → scene_tex
     (per group: multi-stratum loop with backdrop sub-passes
      sourcing from scene_tex which has main + earlier overlays)
F.   Final blit scene_tex            → output (swapchain or HDR intermediate)
```

The reorder of 0a vs 0b is the load-bearing structural change. Everything else is additive.

### Multi-stratum data model

`ClippedGroupRange` (`compositor.rs:149-161`) currently stores `content_start: u32, content_count: u32` — a single contiguous range. Replace with a strata vector:

```rust
struct ClippedGroupRange {
    clip_rect: Option<[f32; 4]>,
    has_stencil: bool,
    has_alpha_mask: bool,
    alpha_mask: Option<crate::layout::AlphaMaskRegion>,
    stencil_start: u32,
    stencil_count: u32,
    /// Strata for multi-pass backdrop interleaving. A group with no backdrop
    /// quads has exactly one stratum; a group with N backdrop quads at
    /// distinct z values has N+1 strata. Strata are in z-order: stratum[i]
    /// renders first, then its backdrop sub-pass runs (if non-empty), then
    /// stratum[i+1] renders, and so on. The final stratum's backdrop_regions
    /// is always empty.
    strata: SmallVec<[Stratum; 1]>,
    overlay_index: Option<usize>,
    scroll_container_key: Option<String>,
}

struct Stratum {
    /// Range into scaled_quad_buffer for this stratum's quads.
    start: u32,
    count: u32,
    /// Backdrop regions whose composite runs after this stratum's quads
    /// have rendered. Empty for the final stratum of a group, and for
    /// every stratum of a backdrop-free group.
    backdrop_regions: SmallVec<[BackdropRegion; 1]>,
}
```

`SmallVec<[Stratum; 1]>` keeps the no-backdrop case allocation-free.

### Per-stratum accumulation

In `render_clipped_quads` at `compositor.rs:3373-3429`, replace the single `content_start..content_count` accumulation with a stratum walker:

```rust
// For each group, walk its instances in (already z-sorted) order, building
// strata. Each backdrop quad creates a new stratum boundary. The backdrop
// quad itself goes into the *next* stratum so that its border/shadow/fill
// render after its own composite.
let group_start = self.state.scaled_quad_buffer.len() as u32;
let mut current_stratum_start = group_start;
let mut strata = SmallVec::<[Stratum; 1]>::new();
let mut pending_backdrop_regions = SmallVec::<[BackdropRegion; 1]>::new();
let mut last_backdrop_z: Option<f32> = None;

for inst in instances.iter() {
    let scaled = if needs_scaling { inst.scaled(scale) } else { *inst };
    // (z normalization unchanged)

    let material = resources.materials.get(scaled.material_id);
    let has_material_backdrop = material
        .map(|m| m.backdrop_blur_enabled != 0)
        .unwrap_or(false);
    let has_flag_backdrop = scaled.has_backdrop();

    if has_material_backdrop || has_flag_backdrop {
        // Close the previous stratum at this z boundary.
        let here = self.state.scaled_quad_buffer.len() as u32;
        if here > current_stratum_start
            && last_backdrop_z.is_some_and(|z| z < scaled.position[2])
        {
            strata.push(Stratum {
                start: current_stratum_start,
                count: here - current_stratum_start,
                backdrop_regions: std::mem::take(&mut pending_backdrop_regions),
            });
            current_stratum_start = here;
        }
        // Build the BackdropRegion now (geometry comes from this quad,
        // config from its material).
        let config = material
            .map(BackdropConfig::from_material)
            .unwrap_or(self.state.backdrop_config);
        pending_backdrop_regions.push(
            BackdropRegion::new_rounded_shape(
                scaled.position[0], scaled.position[1],
                scaled.size[0], scaled.size[1],
                scaled.radii, config, scaled.shape_type(),
            )
            .with_polygon(scaled.polygon_id, scaled.vertex_count())
        );
        last_backdrop_z = Some(scaled.position[2]);
    }

    self.state.scaled_quad_buffer.push(scaled);
}

// Close the final stratum. backdrop_regions for the final stratum is always
// empty — the regions accumulated above belong *after* the previous z-boundary
// and *before* the current stratum's content starts. Drain them into the
// stratum we're about to close.
let final_end = self.state.scaled_quad_buffer.len() as u32;
strata.push(Stratum {
    start: current_stratum_start,
    count: final_end - current_stratum_start,
    backdrop_regions: SmallVec::new(),
});

// The pending_backdrop_regions belong to the stratum *before* the last one.
// Walk strata in reverse to find where they go.
if !pending_backdrop_regions.is_empty() {
    let last_idx = strata.len() - 1;
    if last_idx > 0 {
        strata[last_idx - 1].backdrop_regions = pending_backdrop_regions;
    } else {
        // Edge case: every quad in the group is a backdrop, no preceding
        // content. The single stratum holds the regions; the sub-pass
        // sources from scene_tex as it stands at this point in the phase.
        strata[0].backdrop_regions = pending_backdrop_regions;
    }
}
```

The accumulation logic is the trickiest part of this plan because the backdrop quad belongs to the stratum *after* the boundary (so it draws on top of its own composite), but its region is owned by the stratum *before* (so the composite runs before the backdrop quad's border/shadow/fill draws). Unit tests for this loop are mandatory; see Testing.

### Per-stratum rendering loop

`render_clipped_quad_groups` (`compositor.rs:4089`) becomes a per-stratum dispatcher. The existing per-group loop structure is preserved; what changes is the inner content rendering.

For non-stencil/non-alpha-mask groups currently batched at `compositor.rs:4657-4737`: a group with one stratum and no backdrop joins the batch as today. A group with multiple strata breaks the batch — render the in-progress batch, then process the multi-stratum group standalone, then start a new batch:

```rust
let run_start = gi;
gi += 1;
while gi < group_ranges.len() {
    let next = &group_ranges[gi];
    if filter(next) && (
        next.has_stencil
        || next.has_alpha_mask
        || next.strata.len() > 1   // NEW: multi-stratum breaks the batch
    ) {
        break;
    }
    gi += 1;
}
// Render single-stratum non-stencil non-mask groups [run_start..gi] in one pass
```

When `gi` lands on a multi-stratum non-stencil non-mask group, process it directly:

```rust
} else if !gr.has_stencil && !gr.has_alpha_mask && gr.strata.len() > 1 {
    self.render_multi_stratum_plain_group(
        encoder, scene_view, gr, frame_uniforms_offset, ...
    )?;
    gi += 1;
}
```

`render_multi_stratum_plain_group` walks the strata: render content into `scene_tex` (with the group's `clip_rect` as scissor), then run the backdrop sub-pass for that stratum's regions targeting `scene_tex`, repeat. The final stratum has empty regions, so it just renders.

### Backdrop sub-pass primitive

A single function, callable from any of the per-group loops, that runs blit/blur/composite for a stratum's regions against a target:

```rust
fn run_backdrop_sub_pass(
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    regions: &[BackdropRegion],
    source_view: &wgpu::TextureView,           // scene_tex
    source_dims: (u32, u32),                   // physical scene_tex size
    target: BackdropCompositeTarget,           // see below
    time: f32,
    scale_factor: f32,
) -> Result<(), CompositorError>
```

`BackdropCompositeTarget` carries everything the composite call needs to land in the right texture at the right coordinates:

```rust
enum BackdropCompositeTarget<'a> {
    /// Composite into scene_tex at screen-space coordinates.
    /// Used for plain, scissor-clipped, and (with stencil_test=true)
    /// stencil-clipped groups.
    Scene {
        view: &'a wgpu::TextureView,
        physical_dims: (u32, u32),
        clip_rect: Option<[f32; 4]>,        // group's scissor, if any
        stencil_test: Option<StencilParams<'a>>,  // for stencil-clipped groups
    },
    /// Composite into an alpha-mask RTT. Coordinates are translated from
    /// screen-space to RTT-local space using rtt_origin.
    AlphaMaskRtt {
        view: &'a wgpu::TextureView,
        rtt_dims: (u32, u32),
        rtt_origin: (u32, u32),             // mask_x, mask_y for offset translation
    },
    /// Composite into a scroll-container RTT. Scroll RTTs are full-screen-sized
    /// and use screen-space coordinates, so no translation is needed.
    ScrollRtt {
        view: &'a wgpu::TextureView,
        physical_dims: (u32, u32),
    },
}
```

Inside the function:

1. **Prepare uniforms** for all regions in this stratum via `material_pipeline.prepare_region_uniforms(queue, &uniforms)` (`material.rs:1419`). Each `MaterialUniforms` is built from the region's `BackdropConfig`, the source UV rect (computed from the region's physical rect divided by `source_dims`), and — crucially for RTT targets — the *target-local* destination rect.

2. **Per region**, in order:
   - Acquire a blur pool slot via `region_blur_pool.acquire(...)`.
   - Blit `source_view` (sub-rect for this region, expanded by blur radius padding using `ExpandedRect::new` from `region_blur_pool.rs`) into `blur_a`. Existing `blit_pipeline.encode_copy_isolated`.
   - Blur `blur_a` ↔ `blur_b` ping-pong using `region_blur_pool.encode_blur_passes(...)`.
   - Compute the composite geometry (`physical_rect`, `scissor_rect` accounting for displacement padding, `corner_radii`). For `AlphaMaskRtt`, subtract `rtt_origin` from x/y components first. For `Scene` with `clip_rect`, intersect the displacement-expanded rect with the clip.
   - Call the appropriate composite function:
     - `composite_region_standard` for non-stencil, non-adaptive
     - `composite_region_adaptive` for adaptive vibrancy (existing path)
     - **NEW** `composite_region_standard_stencil` for stencil-clipped groups (see "Stencil-test composite variant" below)

3. The composite functions already accept `target: &wgpu::TextureView` and `viewport_width/height` (`composite.rs:33, 67-68`), so they handle RTT targets without modification once we pre-translate the geometry. The only new path is the stencil variant.

### Composite target dispatch

| Group context | Target enum | Coordinate translation | Notes |
|---|---|---|---|
| Plain (no clip, no stencil, no mask) | `Scene { clip_rect: None, stencil_test: None }` | none | Equivalent to auto-path |
| Scissor clip (`clip_rect`) | `Scene { clip_rect: Some(rect), stencil_test: None }` | scissor intersected with displacement-expanded rect | Same scissor logic as `plans.rs:243-259` |
| Stencil clip (`clip_shapes`) | `Scene { clip_rect: None, stencil_test: Some(...) }` | none (stencil clips in shader) | Composite runs *between* stencil-write and content-test, see below |
| Alpha-mask group | `AlphaMaskRtt { rtt_origin: (mask_x, mask_y) }` | physical_rect.xy -= rtt_origin | masked_blit applies the shape clip after the fact |
| Scroll container | `ScrollRtt` | none — scroll RTTs are screen-space-sized | Composite goes directly into the scroll RTT |

### Stencil-test composite variant

For stencil-clipped groups, the composite must be stencil-tested in the same pass it draws. Currently `MaterialPipeline` has one composite pipeline (`material.rs:1458`) with no depth-stencil attachment. Add a second pipeline created with `depth_stencil: Some(stencil_test_state)` and a parallel encode function:

```rust
// material.rs additions:

/// Stencil-test variant of the dynamic material composite pipeline.
/// Created lazily on first use; cached on the MaterialPipeline.
dynamic_material_pipeline_stencil: OnceCell<wgpu::RenderPipeline>,
dynamic_copy_pipeline_stencil: OnceCell<wgpu::RenderPipeline>,

pub fn ensure_stencil_variants(
    &self,
    device: &wgpu::Device,
    stencil_format: wgpu::TextureFormat,
);

pub fn encode_composite_with_region_index_stencil(
    &self,
    encoder: &mut wgpu::CommandEncoder,
    device: &wgpu::Device,
    region_index: RegionIndex,
    params: &MaterialCompositeParams<'_>,
    source_rect: [f32; 4],
    stencil: &StencilCompositeParams<'_>,
);

pub struct StencilCompositeParams<'a> {
    pub depth_stencil_view: &'a wgpu::TextureView,
    pub stencil_reference: u32,
}
```

The new pipeline uses the same vertex/fragment shaders as the existing composite — only the `depth_stencil_state` changes (test_equal against the reference, no writes). The encode function is a 30-line copy of `encode_composite_with_region_index` with `depth_stencil_attachment` added to the render pass descriptor and `set_stencil_reference` called on the pass.

Stencil-clipped group rendering order becomes:

```
1. Stencil-write pass         (existing) → writes clip shape to stencil
2. Stratum 0 content pass     (existing stencil-test SDF pipeline) → draws content with z < first backdrop z
3. Backdrop sub-pass for stratum 0 (NEW stencil-test composite variant) → blur + composite, stencil-clipped
4. Stratum 1 content pass     (existing stencil-test SDF pipeline) → draws content including the backdrop quad itself
... repeat for additional strata ...
```

The stencil buffer is preserved across all of these passes because the depth-stencil attachment is the same texture and we never clear it between stratum boundaries. `clip_stencil_buffer` already exists at `compositor.rs:3347`.

### Alpha-mask group handling

The existing alpha-mask path (`compositor.rs:4486-4654`) coalesces consecutive groups sharing the same mask into a single RTT + mask + masked_blit cycle. With multi-stratum, each group's strata are processed sequentially within the coalesced render pass into the alpha-mask RTT:

```
For each coalesced mask set:
    Acquire RTT
    Begin RTT render pass with viewport_offset = (mask_x, mask_y)
    For each group in the set:
        For each stratum in the group:
            Set scissor (RTT-local from group's clip_rect)
            Draw stratum's content range
            // RTT pass is interrupted here for backdrop sub-pass below
        End RTT pass if there are backdrop regions
        For each stratum with non-empty backdrop_regions:
            run_backdrop_sub_pass(
                regions = stratum.backdrop_regions,
                source = scene_tex,
                target = AlphaMaskRtt { view, rtt_dims, rtt_origin: (mask_x, mask_y) },
            )
        Begin RTT render pass again if more strata remain
    Mask write pass     (existing)
    Masked blit         (target = scene_tex)
```

The coalescing logic itself doesn't change — it still coalesces by matching mask shape. What changes is the inner loop: instead of one draw call per group, we walk strata and interleave backdrop sub-passes.

Note: this depends on `RTT_ALPHA_MASK_PLAN.md` only insofar as both share the same target dispatch model. They are independent fixes; the backdrop work uses `BackdropCompositeTarget::AlphaMaskRtt` regardless of whether the alpha-mask path itself has been fixed for scroll RTTs.

### Scroll container RTT handling

`render_clipped_quad_groups_to_target` (`compositor.rs:6290`) is the stripped-down loop used for scroll RTTs. It gets the same multi-stratum treatment as `render_clipped_quad_groups`, with backdrop sub-passes targeting the scroll RTT via `BackdropCompositeTarget::ScrollRtt`.

Scroll RTTs are full-screen-sized and use screen-space coordinates (no `viewport_offset`), so the composite call is identical to the `Scene` case except the target view is the scroll RTT. The `source_view` is still `scene_tex` — which by phase reordering now contains the main tree at the moment scroll RTTs render.

## Concrete file-level changes

### `src/compositor/compositor.rs`

| Location | Change |
|---|---|
| `:149-161` (`struct ClippedGroupRange`) | Replace `content_start/content_count` with `strata: SmallVec<[Stratum; 1]>`. Add new `struct Stratum` definition above. |
| `:3373-3429` (per-group accumulation in `render_clipped_quads`) | Rewrite to walk instances and build strata, identifying backdrop quads via material lookup. ~60 lines. |
| `:3417-3428` (`group_ranges.push(...)`) | Update to push strata. |
| `:3179-4082` (`render_clipped_quads` body) | Switch all internal target references from the parameter `target` to `&resources.render_targets.scene.view`. Add final blit step before `Ok(())`. The original `target` parameter becomes the *destination* of the final blit only. |
| `:3831-3922` (Phase 0a scroll RTT rendering) | Move this block to *after* the main-tree quad rendering at `:3948-3953`. Update the order so main quads → scroll RTTs → scroll blits → main text → overlays. |
| `:4089-4765` (`render_clipped_quad_groups`) | Replace per-group content rendering with per-stratum dispatch. Add multi-stratum standalone path for non-stencil non-mask groups. Update batching window to break on `strata.len() > 1`. |
| `:4322-4742` (the unified rendering loop inside `render_clipped_quad_groups`) | Add `else if gr.strata.len() > 1 && !gr.has_stencil && !gr.has_alpha_mask` branch that calls `render_multi_stratum_plain_group`. |
| `:4486-4654` (alpha-mask path) | Add multi-stratum loop within the coalesced render pass. Insert backdrop sub-pass calls between strata. |
| `:4339-4485` (stencil path) | Add multi-stratum loop. Insert stencil-test backdrop sub-pass calls between strata. |
| `:6290-6351` (`render_clipped_quad_groups_to_target`) | Add per-stratum dispatch and backdrop sub-pass calls targeting the scroll RTT. |

### `src/compositor/render/composite.rs` (new function)

```rust
pub(super) fn composite_region_standard_stencil(
    resources: &CompositorResources,
    physical_size: (u32, u32),
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    region_index: RegionIndex,
    blur_result_in_a: bool,
    config: &BackdropConfig,
    geometry: CompositeGeometry,
    stencil: &StencilCompositeParams<'_>,
) -> Result<(), CompositorError>
```

Mirror of `composite_region_standard` (`composite.rs:27`) that calls `material_pipeline.encode_composite_with_region_index_stencil` instead of `encode_composite_with_region_index`. ~60 lines.

### `src/backend/pipelines/material.rs`

| Location | Change |
|---|---|
| Struct definition (~`:887`) | Add `dynamic_material_pipeline_stencil: OnceCell<wgpu::RenderPipeline>` and `dynamic_copy_pipeline_stencil: OnceCell<wgpu::RenderPipeline>` fields. |
| New method `ensure_stencil_variants(device, stencil_format)` | Lazily creates the stencil-test variants of the existing composite pipelines. Reuses existing shader modules; only `depth_stencil` state differs. ~40 lines. |
| New method `encode_composite_with_region_index_stencil(...)` | Mirror of `encode_composite_with_region_index` (`:1458`) with `depth_stencil_attachment: Some(...)` and `set_stencil_reference(stencil.stencil_reference)`. ~60 lines. |

### `src/compositor/backdrop.rs` (new module function or new submodule)

A new file `src/compositor/backdrop_subpass.rs` or function in `compositor.rs`:

```rust
pub(super) fn run_backdrop_sub_pass(
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    regions: &[BackdropRegion],
    source_view: &wgpu::TextureView,
    source_dims: (u32, u32),
    target: BackdropCompositeTarget,
    time: f32,
    scale_factor: f32,
) -> Result<(), CompositorError>
```

with the `BackdropCompositeTarget` enum defined alongside. ~150 lines including coordinate translation, blit/blur/composite orchestration, and per-target dispatch.

### `src/compositor/render/plans.rs`

No changes. The existing `plan_backdrop` is for the auto-path's offline plan model and remains the reference for what a correct backdrop sequence looks like. The clipped path doesn't go through the plan executor.

### `src/compositor/state.rs`

No structural changes. The `RenderLayer` partitioning is auto-path machinery; the clipped path uses its own group/stratum model.

## Adjacent fixes (in scope)

These are small, bounded, and required for the task to function end-to-end. Doing them inline per CLAUDE.md guidance:

1. **Vibrant text in clipped path** (`compositor.rs:4933`): the existing `blit_output_to_scene(target)` call assumes `target` is sample-able, which is only true in HDR mode. After the render-target switch, `target` in this context becomes `scene_tex` and the call is redundant — the blit becomes a no-op (scene → scene). Either delete the call entirely or let it short-circuit.

2. **Frame tracker phase labels**: the existing `frame_capture::FrameCaptureTracker` records phases by name. The new backdrop sub-passes need labels (`"clipped_backdrop_blit_region"`, `"clipped_backdrop_blur"`, `"clipped_backdrop_composite"`) to keep RenderDoc/profiler output legible.

## Testing

### Unit tests

1. **Stratum accumulation correctness** (`compositor::tests` or new `compositor::stratum_tests`): build a synthetic group with 0/1/2/3 backdrop quads at known z values and assert the resulting `Vec<Stratum>` has the correct boundaries and `backdrop_regions` membership. Cover the edge case where every quad in the group is a backdrop (single stratum, regions on stratum 0) and the case where the first quad is a backdrop (stratum 0 has zero content count).

2. **Coordinate translation for `BackdropCompositeTarget`**: pure-function tests that take screen-space `physical_rect` and an `AlphaMaskRtt` target, assert the translated rect equals `(screen_x - mask_x, screen_y - mask_y, w, h)`.

3. **Scroll RTT phase order**: assert that in `render_clipped_quads`, scroll RTT rendering happens after main quad rendering (e.g., via a recording mock encoder that captures pass labels).

### Golden tests

All under `tests/visual/`:

1. **`clipped_backdrop_panel.rs`** (NEW): single glass panel via `Material::glass_regular_dark()` over a gradient wallpaper, rendered through `animated_clipped_view_tree`. Compare against the equivalent `render_with_auto_backdrop` golden at SSIM > 0.97.

2. **`clipped_backdrop_overlay.rs`** (NEW): glass panel inside an overlay, with the overlay's own dim/blur backdrop quad active. Verify both the overlay dim and the inner panel's blur composite correctly.

3. **`clipped_backdrop_scroll.rs`** (NEW): glass panel inside a scroll container. Verify the panel blurs the main tree behind the scroll container, not the scroll content.

4. **`clipped_backdrop_alpha_mask.rs`** (NEW): glass panel inside an `overflow:hidden` + `corner_radius` view that becomes an alpha-mask group. Verify the blur is shape-clipped by the mask.

5. **`clipped_backdrop_stencil.rs`** (NEW): glass panel inside a stencil-clipped group with a non-rectangular shape. Verify the blur is stencil-clipped (no rectangular spillover).

6. **`clipped_backdrop_nested.rs`** (NEW): two glass cards stacked in the same parent, the upper one over the lower one, no overflow boundary between them. Verify the upper card's blur source includes the lower card's already-composited result. **This is the multi-stratum within a single group test** — without it, the multi-stratum implementation has no coverage.

7. **`clipped_backdrop_cascade_groups.rs`** (NEW): two glass panels in different groups (e.g., flex siblings). Verify each blurs the wallpaper and the second blurs through the first's composite.

8. **`tests/visual/glass_comparison.rs`** (EXTEND): ✅ Done (Slice 11). `glass_parity_auto_vs_clipped` renders through both paths with `Material::glass_regular_dark()` and asserts SSIM > 0.97. Measured SSIM = 0.999992.

### Regression coverage

The existing clipped-path goldens (anything driven by `animated_clipped_view_tree`) must still pass after the render-target switch and phase reorder. Run the full visual test suite before declaring done:

```bash
cargo test --features testing -- --ignored
```

### Manual verification

Per success criteria #1: `cargo run --example widgets_demo` in `<workspace>/lumina-ui-glass-theme`, ⌘D × 5 to Glass theme, screenshot. Panels and menus over the gradient wallpaper must show real Gaussian blur of the indigo→orange backdrop and visible convex-lens displacement at edges.

## Risk register

| Risk | Mitigation |
|---|---|
| Render-target switch breaks an existing clipped-path test that depends on the swapchain being the immediate target | Run the full visual suite before merging. Any failures are real bugs in the existing path that the switch exposes — fix inline. |
| Phase reorder breaks scroll container rendering in some edge case | Verified that nothing in Phase 0a depends on Phase 0c blits. The only consumer of scroll RTT contents is Phase 0c. Reordering scroll-render to happen between main-render and scroll-blit is safe. |
| Multi-stratum accumulation has off-by-one errors at stratum boundaries | Comprehensive unit tests covering edge cases (group is all backdrops, group is no backdrops, group is single backdrop, group is interleaved). |
| Stencil-test composite pipeline state diverges from the existing composite pipeline | Both pipelines share shaders and bind group layout. Only `depth_stencil_state` differs. Keep the two `OnceCell<RenderPipeline>` slots side by side in `MaterialPipeline` so future shader changes touch both. |
| Alpha-mask multi-stratum coalescing produces incorrect results when groups in a coalesced set have different stratum counts | Each group is processed independently within the coalesced RTT pass — strata don't cross group boundaries. The coalesced RTT is just a shared destination for content from multiple groups. |
| Backdrop sub-pass increases pass count significantly for backdrop-heavy frames | Each backdrop region adds 3 passes (blit, blur, composite). For typical UIs (few backdrops per frame), this is bounded. The blur cache (`compositor/render/executor.rs:196`) is auto-path-only and would benefit from being generalized later, but that's out of scope. |
| `SmallVec<[Stratum; 1]>` adds a dependency we don't have | `smallvec` is already in `Cargo.toml` as a transitive dep — verify before relying on it; otherwise use `Vec<Stratum>` (small allocation cost in the no-backdrop case is acceptable). |

## Out of scope

- Damage tracking / blur caching for the clipped path. The auto-path's blur cache (`executor.rs:196`) is plan-based; generalizing it to the clipped path is a separate optimization.
- Fixing `RTT_ALPHA_MASK_PLAN.md` (alpha masks inside scroll containers losing SDF clipping). Independent gap; backdrop blur in this context will be correct relative to whatever the alpha-mask state happens to be.
- Frosted-glass material parameter tuning. The existing materials are correct; this plan only ensures their effects fire in the clipped path.
- The `render_with_auto_backdrop` path. It already works and is the reference.

## Open questions

None at scoping time. All five questions raised in the scoping discussion are resolved:

1. Render-target switch: yes.
2. Phase reorder: yes, no prior reason for the original ordering.
3. Multi-stratum from the start: yes, foundational infrastructure should not ship with documented limits.
4. Stencil composite: stencil-test variant of the composite pipeline, not a documented limit.
5. Scroll cache eligibility: unchanged. Phase reorder + existing invalidation rules cover the typical case.
