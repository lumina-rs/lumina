# Stratum Boundaries Unification Plan

**Status: COMPLETE — merged to main 7a4ee4d (2026-07-17).** All completion criteria met: 3,556 unit tests and 275 visual goldens pass unchanged, CI-exact clippy clean, benchmark within noise (14–20 FPS at 2,000 quads on both branches; the stock 10,000-quad run is blocked by a pre-existing material-path bug unrelated to this refactor).

## Context

`src/compositor/compositor.rs` currently contains two copies of the stratum-boundary accumulator used by the clipped-backdrop blur pipeline:

- **Production** (`render_clipped_quads`, around `compositor.rs:5046`) — an inline loop that walks `instances`, classifies each quad as backdrop-or-not, z-normalizes it, pushes it to `self.state.scaled_quad_buffer`, and accumulates `Vec<Stratum>` boundaries with GPU-bound `BackdropRegion` metadata attached.
- **Test mirror** (`compute_stratum_boundaries`, `compositor.rs:298`, `#[cfg(test)]`) — a pure function over `&[QuadBackdropInfo]` that returns `Vec<(start, count, region_count)>`. Exercised by 8 unit tests in `compositor_tests.rs:854+` covering empty/single/multi-backdrop, same-z merging, and edge cases.

The mirror exists specifically because the production loop is GPU-entangled and cannot be unit-tested directly. The two implementations share only doc comments and a splitting rule — no code.

### The drift risk

If the production loop's splitting rule changes (e.g., a new boundary trigger is added, or the "same z merges" rule is relaxed), the pure function stays correct against the *old* rule and its tests keep passing. Production can silently diverge from the test coverage. This has not happened yet — but it is a latent failure mode that the structure invites.

### The mirror's contract is already too weak

The mirror's `(start, count, region_count)` return type is lossy in one case that production handles correctly: **merged same-z backdrops are not guaranteed to be consecutive in `instances`.** The merge rule fires whenever a backdrop's z is not strictly greater than the last backdrop's z — and since instances are only z-sorted, a plain content quad tied at that same z can legally sit *between* two merged backdrops. Production builds each `BackdropRegion` from the actual backdrop quad it is visiting, so interleaving is harmless there. But the mirror only *counts* merged regions; it discards which quads they came from. Any reconstruction of region sources from the count alone (e.g., "the first `region_count` quads of the next stratum") builds a region from a content quad in the interleaved layout.

Whether that layout is reachable from `view_tree_scene`'s current emission order is unverified — but the unified function must not encode a weaker invariant than the code it replaces, and no golden exercises the layout, so a regression here would pass the golden suite silently.

**Consequence:** the pure function's return type changes as part of this plan. It returns region-source *indices*, not counts (see Design). "Which backdrop quads' regions attach to which stratum" is part of the splitting rule and belongs under the tests.

### Why this wasn't done originally

The production loop interleaves four concerns that make a naive extraction hard:

1. **Classification.** `resources.materials.get(scaled.material_id)` + `scaled.has_backdrop()` — needs the materials store.
2. **Boundary accumulation.** The only concern the pure function covers today.
3. **BackdropRegion construction.** Needs the *unscaled* quad (position/size/radii/rotation/polygon_id/shape_type) and the material's `BackdropConfig`.
4. **Scaled quad push.** `self.state.scaled_quad_buffer.push(scaled)` — needs `&mut self.state`.

Concerns (1) and (4) need per-quad work ordered with respect to `scaled_quad_buffer`'s length (which is how `Stratum::start` indices are derived). Concern (3) needs material + geometry lookups for a *subset* of quads — the backdrop ones. Any refactor must preserve the invariant that `Stratum::start + count` equals the global `scaled_quad_buffer` position of the stratum's last quad + 1.

## Goal

Production calls the pure function. Classification, scaled-quad push, and region construction live in production; boundary math — including region-source assignment — lives in one place the tests can reach.

## Non-goals

- Not changing the splitting rule. Boundaries, same-z merging, region assignment — all stay identical. This is a refactor; outputs must be bit-identical.
- Not changing the `Stratum` shape or the `ClippedGroupRange` downstream.
- Not moving to a generic "pluggable boundary rule" abstraction. One consumer, one rule. If a second consumer appears, revisit.

---

## Design: two-pass with a shared info vector

The cleanest split is a two-pass walk over `instances`, with `compute_stratum_boundaries` sandwiched between:

### Pure function signature

The bare tuple is replaced by a small named struct so region sources travel as indices:

```rust
/// One stratum in local (0..instances.len()) index space, as computed by
/// [`compute_stratum_boundaries`]. `region_sources` holds the local indices
/// of the backdrop quads whose regions attach to this stratum — indices, not
/// a count, because merged same-z backdrops need not be consecutive.
struct StratumBounds {
    start: u32,
    count: u32,
    region_sources: Vec<u32>,
}

fn compute_stratum_boundaries(quads: &[QuadBackdropInfo]) -> Vec<StratumBounds>
```

The body is today's mirror with one change: where it incremented `region_count`, it pushes `here` onto `region_sources`. (The mirror's current `strata.last_mut().unwrap()` becomes `if let Some(...)` when it graduates to production code — the no-panics rule applies; the invariant that a stratum exists at that point still holds.)

### Pass 1 — classify + scale + push

```rust
let group_start = self.state.scaled_quad_buffer.len() as u32;
let mut infos: Vec<QuadBackdropInfo> = Vec::with_capacity(instances.len());
let resources_ref = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;

for q in instances.iter() {
    let mut scaled = if needs_scaling { q.scaled(scale) } else { *q };
    scaled.position[2] = if max_z > 0.0 {
        (q.position[2] / max_z) * 0.999 + 0.0005
    } else {
        0.5
    };

    let material = resources_ref.materials.get(scaled.material_id);
    let is_backdrop = material
        .map(|m| m.backdrop_blur_enabled != 0)
        .unwrap_or(false)
        || scaled.has_backdrop();

    infos.push(QuadBackdropInfo { is_backdrop, original_z: q.position[2] });
    self.state.scaled_quad_buffer.push(scaled);
}
```

### Pure step

```rust
let raw_strata = compute_stratum_boundaries(&infos);
```

### Pass 2 — build regions + assemble Strata

Region sources are explicit indices into `instances`, so Pass 2 is a direct lookup — no next-stratum arithmetic, no consecutiveness assumption:

```rust
let mut strata = Vec::with_capacity(raw_strata.len());
for raw in &raw_strata {
    let mut backdrop_regions = Vec::with_capacity(raw.region_sources.len());
    for &idx in &raw.region_sources {
        // Build from the un-scaled quad (logical pixels) — see the HiDPI
        // double-scaling comment in the current production loop, which
        // moves into build_backdrop_region.
        let q = &instances[idx as usize];
        let material = resources_ref.materials.get(q.material_id);
        backdrop_regions.push(build_backdrop_region(
            q, material, self.state.backdrop_config,
        ));
    }
    strata.push(Stratum {
        start: group_start + raw.start,
        count: raw.count,
        backdrop_regions,
        region_indices: Vec::new(),
    });
}
```

where the region-construction helper is:

```rust
fn build_backdrop_region(
    q: &QuadInstance,
    material: Option<&QuadMaterial>,
    default_config: BackdropConfig,
) -> BackdropRegion {
    let config = material
        .map(BackdropConfig::from_material)
        .unwrap_or(default_config);
    let rotation = 2.0 * q.rotation[2].atan2(q.rotation[3]);
    BackdropRegion::new_rounded_shape(
        q.position[0], q.position[1],
        q.size[0], q.size[1],
        q.radii, config, q.shape_type(),
    )
    .with_polygon(q.polygon_id, q.vertex_count())
    .with_rotation(rotation)
}
```

This helper is not optional: it carries the quaternion rotation extraction, which deserves its own unit test, and it keeps Pass 2 readable. A free function in `compositor.rs` — it touches `QuadInstance` and `QuadMaterial`, and a free function keeps module coupling local.

### Why indices instead of counts?

Covered in Context: merged same-z backdrops need not be consecutive, so a count cannot reconstruct the source quads. Returning indices also moves region assignment — the part of the rule most likely to drift — under the unit tests, and eliminates the "next stratum's start" off-by-one class entirely.

### Why not a callback?

A callback-driven pure function (`compute_stratum_boundaries_with(infos, |stratum_idx, quad_idx| { build_region(quad_idx) })`) was considered. Rejected: it makes the pure function's signature borrow-sensitive and its tests harder to write (the tests would need a dummy closure). Two passes with an index-returning pure function keeps each layer simple.

### Why not merge `QuadBackdropInfo` with `QuadInstance`?

The instance type is GPU-bound and cannot grow. Keeping `QuadBackdropInfo` as a small (8-byte) CPU-side classification vector avoids touching the GPU layout. It stays index-free — the pure function returns indices, so the info struct never needs to carry one.

---

## Step-by-step

1. **Introduce `StratumBounds` and change `compute_stratum_boundaries` to return `Vec<StratumBounds>`.** Push `here` onto `region_sources` where the count was incremented; replace the internal `unwrap()` with `if let Some`. Update the 8 existing tests mechanically: `region_count` assertions become `region_sources` index-list assertions (strictly stronger — they now pin *which* quads, not just how many).

2. **Remove `#[cfg(test)]` from `QuadBackdropInfo`, `StratumBounds`, and `compute_stratum_boundaries`.** They become production code. Delete the "test-only" language from their doc comments and the pointer to this plan.

3. **Extract `build_backdrop_region`** per the sketch above, moving the HiDPI logical-pixels comment from the inline loop into it.

4. **Rewrite the body of the inline loop in `render_clipped_quads`** per the Pass 1 / pure step / Pass 2 pseudo-code. Keep the doc comment block above the loop — it still describes the splitting rule, just now the code below it calls the pure function instead of re-implementing it.

5. **Verify `Stratum::start` indices are still global.** The pure function returns local offsets; production adds `group_start`. Assert in a new test that stratum start + count sums match `scaled_quad_buffer.len()`.

6. **Run the full golden suite.** This is the real regression guard — any behavior change will show up as pixel diffs in backdrop-heavy goldens (`tests/visual/clipped_backdrop*.rs`, `tests/visual/backdrop.rs`, `tests/visual/glass_comparison.rs`). Note the interleaved same-z layout is *not* golden-covered; its guard is the unit test below.

## Tests

### New unit tests (in addition to the updated 8)

1. **`interleaved_same_z_backdrops_attach_correct_sources`** — the case that motivated the index-returning signature: `[backdrop(z=5), content(z=5), backdrop(z=5), content(z=6)]`. Assert one merged boundary with `region_sources == [0, 2]` — the content quad at index 1 must not appear. This test fails against any count-based reconstruction.

2. **`stratum_starts_equal_global_buffer_offsets`** — after the refactor, assert `strata[0].start == group_start` and `strata[N].start + strata[N].count == strata[N+1].start` for N < len-1, and the last stratum's end equals `scaled_quad_buffer.len()`.

3. **`build_backdrop_region_rotation_extraction`** — unit-test the rotation extraction: `2.0 * rotation[2].atan2(rotation[3])` for quaternions representing 0°, 45°, 90°, 180°.

### Existing coverage that must still pass

- All 8 `compute_stratum_boundaries` tests in `compositor_tests.rs`, updated to the index-list assertions.
- Golden suite: `clipped_backdrop`, `clipped_backdrop_nested`, `clipped_backdrop_scroll`, `clipped_backdrop_stencil`, `clipped_backdrop_cascade_groups`, `clipped_backdrop_overlay`, `clipped_backdrop_alpha_mask`, `backdrop`, `backdrop_text`, `glass_comparison`.

### Performance regression check

One extra pass over `instances` is added (classification is separated from region construction), plus the `infos` vector and per-stratum `region_sources` allocations. All `O(n)`, no GPU work. Expected impact: negligible. Verify with `cargo run --release --example benchmark` before/after — the clipped-backdrop scene timing should be within noise.

## Risks

- **Behavior change hiding behind green goldens.** The interleaved same-z layout has no golden, so the "bit-identical goldens" criterion cannot catch a regression there. Mitigated by unit test 1, which pins the exact case.
- **Same-z merged backdrops.** The index-returning signature resolves the reconstruction hazard by construction — Pass 2 looks up explicit indices rather than assuming the sources are consecutive at the next stratum's start. The former "off-by-one in the next-stratum lookup" risk disappears with it: there is no next-stratum lookup.
- **Borrow interplay in Pass 1** (`resources_ref` immutable from `self.resources` alongside `self.state.scaled_quad_buffer.push`) is a non-issue: these are disjoint fields, and the current production loop already holds exactly this pair of borrows.
- **Test-mirror graduation leaves the pure function genuinely used at one production call site.** The existing 8 unit tests remain relevant after their mechanical update. No test deletion is needed.

## Completion criteria

- Production `render_clipped_quads` calls `compute_stratum_boundaries` — confirm by removing the function and watching compilation fail at exactly one production site plus the tests.
- `QuadBackdropInfo`, `StratumBounds`, and `compute_stratum_boundaries` are no longer `#[cfg(test)]`, and the pure function contains no `unwrap()`.
- The doc comment pointing to this plan is removed from the pure function.
- All existing unit tests pass (with the region-sources assertion update).
- The three new unit tests in the list above pass.
- Full golden suite is bit-identical pre- vs. post-refactor — `cargo test --features testing -- --ignored` with `UPDATE_GOLDEN` *not* set.
- Benchmark timing for clipped-backdrop scenes is within noise of pre-refactor numbers.

## Sequencing

This is a ~1 day refactor. No dependencies on other in-flight plans. Good candidate for a between-features cleanup — small, bounded, high-confidence if goldens pass.

## Resolved questions

1. **`build_backdrop_region` placement:** free function in `compositor.rs`, non-optional. It touches `QuadInstance` and `QuadMaterial`; a free function keeps module coupling local. Revisit as a method only if a second caller appears.
2. **Should `QuadBackdropInfo` carry the instance index?** No — dissolved by the index-returning signature. The pure function derives indices from iteration position and returns them in `region_sources`; the info struct stays a lean 8-byte classification record.
