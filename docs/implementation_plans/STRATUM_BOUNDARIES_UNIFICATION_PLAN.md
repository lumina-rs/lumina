# Stratum Boundaries Unification Plan

## Context

`src/compositor/compositor.rs` currently contains two copies of the stratum-boundary accumulator used by the clipped-backdrop blur pipeline:

- **Production** (`render_clipped_quads`, around `compositor.rs:4108`) — an inline loop that walks `instances`, classifies each quad as backdrop-or-not, z-normalizes it, pushes it to `self.state.scaled_quad_buffer`, and accumulates `Vec<Stratum>` boundaries with GPU-bound `BackdropRegion` metadata attached.
- **Test mirror** (`compute_stratum_boundaries`, `compositor.rs:243`, `#[cfg(test)]`) — a pure function over `&[QuadBackdropInfo]` that returns `Vec<(start, count, region_count)>`. Exercised by 8 unit tests in `compositor_tests.rs:795+` covering empty/single/multi-backdrop, same-z merging, and edge cases.

The mirror exists specifically because the production loop is GPU-entangled and cannot be unit-tested directly. The two implementations share only doc comments and a splitting rule — no code.

### The drift risk

If the production loop's splitting rule changes (e.g., a new boundary trigger is added, or the "same z merges" rule is relaxed), the pure function stays correct against the *old* rule and its tests keep passing. Production can silently diverge from the test coverage. This has not happened yet — but it is a latent failure mode that the structure invites.

### Why this wasn't done originally

The production loop interleaves four concerns that make a naive extraction hard:

1. **Classification.** `resources.materials.get(scaled.material_id)` + `scaled.has_backdrop()` — needs the materials store.
2. **Boundary accumulation.** The only concern the pure function covers today.
3. **BackdropRegion construction.** Needs the *unscaled* quad (position/size/radii/rotation/polygon_id/shape_type) and the material's `BackdropConfig`.
4. **Scaled quad push.** `self.state.scaled_quad_buffer.push(scaled)` — needs `&mut self.state`.

Concerns (1) and (4) need per-quad work ordered with respect to `scaled_quad_buffer`'s length (which is how `Stratum::start` indices are derived). Concern (3) needs material + geometry lookups for a *subset* of quads — the backdrop ones. Any refactor must preserve the invariant that `Stratum::start + count` equals the global `scaled_quad_buffer` position of the stratum's last quad + 1.

## Goal

Production calls the pure function. Classification, scaled-quad push, and region construction live in production; boundary math lives in one place the tests can reach.

## Non-goals

- Not changing the splitting rule. Boundaries, same-z merging, region assignment — all stay identical. This is a refactor; outputs must be bit-identical.
- Not changing the `Stratum` shape or the `ClippedGroupRange` downstream.
- Not moving to a generic "pluggable boundary rule" abstraction. One consumer, one rule. If a second consumer appears, revisit.

---

## Design: two-pass with a shared info vector

The cleanest split is a two-pass walk over `instances`, with `compute_stratum_boundaries` sandwiched between:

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

`raw_strata` returns `Vec<(start, count, region_count)>` in *local* indices (0..instances.len()).

### Pass 2 — build regions + assemble Strata

The assignment rule: *stratum N's regions come from the backdrop quad(s) at the start of stratum N+1*. So for each stratum with `region_count > 0`, the region source quads are `instances[next_start .. next_start + region_count]`.

```rust
let mut strata = Vec::with_capacity(raw_strata.len());
for (i, &(local_start, count, region_count)) in raw_strata.iter().enumerate() {
    let mut backdrop_regions = Vec::with_capacity(region_count as usize);
    if region_count > 0 {
        let next_local_start = raw_strata[i + 1].0 as usize;
        for offset in 0..region_count as usize {
            let q = &instances[next_local_start + offset];
            let material = resources_ref.materials.get(q.material_id);
            let config = material
                .map(BackdropConfig::from_material)
                .unwrap_or(self.state.backdrop_config);
            let rotation = 2.0 * q.rotation[2].atan2(q.rotation[3]);
            let region = BackdropRegion::new_rounded_shape(
                q.position[0], q.position[1],
                q.size[0], q.size[1],
                q.radii, config, q.shape_type(),
            )
            .with_polygon(q.polygon_id, q.vertex_count())
            .with_rotation(rotation);
            backdrop_regions.push(region);
        }
    }
    strata.push(Stratum {
        start: group_start + local_start,
        count,
        backdrop_regions,
        region_indices: Vec::new(),
    });
}
```

Note: the final stratum always has `region_count == 0`, so the `raw_strata[i + 1]` index is safe for every stratum that actually uses it.

### Why not a callback?

A callback-driven pure function (`compute_stratum_boundaries_with(infos, |stratum_idx, quad_idx| { build_region(quad_idx) })`) was considered. Rejected: it makes the pure function's signature borrow-sensitive and its tests harder to write (the tests would need a dummy closure). Two passes with an index-only pure function keeps each layer simple.

### Why not merge `QuadBackdropInfo` with `QuadInstance`?

The instance type is GPU-bound and cannot grow. Keeping `QuadBackdropInfo` as a small (8-byte) CPU-side classification vector avoids touching the GPU layout.

---

## Step-by-step

1. **Remove `#[cfg(test)]` from `QuadBackdropInfo` and `compute_stratum_boundaries`.** They become production code again. Delete the "test-only" language from their doc comments and the pointer to this plan.

2. **Rewrite the body of the inline loop in `render_clipped_quads`** per the pseudo-code above. Keep the doc comment block at `compositor.rs:4100–4112` — it still describes the splitting rule, just now the code below it calls the pure function instead of re-implementing it.

3. **Extract a small helper for BackdropRegion construction.**
   ```rust
   fn build_backdrop_region(
       q: &QuadInstance,
       material: Option<&QuadMaterial>,
       default_config: BackdropConfig,
   ) -> BackdropRegion { /* … */ }
   ```
   Production calls it in Pass 2. This is optional but makes Pass 2 readable and gives a unit-testable construction function for region geometry (rotation extraction from the quaternion, polygon wiring, etc.).

4. **Verify `Stratum::start` indices are still global.** The pure function returns local offsets; production adds `group_start`. Assert in a new test that stratum start + count sums match `scaled_quad_buffer.len()`.

5. **Run the full golden suite.** This is the real regression guard — any behavior change will show up as pixel diffs in backdrop-heavy goldens (`tests/visual/clipped_backdrop*.rs`, `tests/visual/backdrop.rs`, `tests/visual/glass_comparison.rs`).

## Tests

### New unit tests (in addition to the existing 8)

1. **`pass2_region_source_indices_match_production`** — construct a synthetic `instances: Vec<QuadInstance>` with known backdrop placement, run the new two-pass logic, and assert the `BackdropRegion`s attached to each stratum came from the quads production would have picked (compare against the old inline loop behavior, run once as a fixture).

2. **`stratum_starts_equal_global_buffer_offsets`** — after the refactor, assert `strata[0].start == group_start` and `strata[N].start + strata[N].count == strata[N+1].start` for N < len-1, and the last stratum's end equals `scaled_quad_buffer.len()`.

3. **`build_backdrop_region_rotation_extraction`** (if step 3 is taken) — unit-test the rotation extraction: `2.0 * rotation[2].atan2(rotation[3])` for quaternions representing 0°, 45°, 90°, 180°.

### Existing coverage that must still pass

- All 8 `compute_stratum_boundaries` tests in `compositor_tests.rs`.
- Golden suite: `clipped_backdrop`, `clipped_backdrop_nested`, `clipped_backdrop_scroll`, `clipped_backdrop_stencil`, `clipped_backdrop_cascade_groups`, `clipped_backdrop_overlay`, `clipped_backdrop_alpha_mask`, `backdrop`, `backdrop_text`, `glass_comparison`.

### Performance regression check

One extra pass over `instances` is added (classification is separated from region construction). Both passes are `O(n)` and do no GPU work. Expected impact: negligible. Verify with `cargo run --release --example benchmark` before/after — the clipped-backdrop scene timing should be within noise.

## Risks

- **Off-by-one in the "next stratum's start" lookup.** The final stratum has `region_count == 0`, so `raw_strata[i + 1]` is never indexed when `i == len - 1`. Still, a debug-build bounds-check assertion on the index before the inner loop is cheap insurance during development.
- **Same-z merged backdrops.** The current code merges consecutive backdrop quads at the same z into one boundary but still attaches *all* of them as separate regions on the closed stratum. The pure function already models this via its `region_count` increment inside the `if !is_new_boundary` branch — verify Pass 2 reads the count correctly and pulls *that many* consecutive quads from `instances[next_local_start..]`, not just one.
- **Material store mutation.** `render_clipped_quads` takes `&mut self` elsewhere in the function body. The `resources_ref` immutable borrow held across Pass 1 must be released before any later `&mut self.resources` access. The current refactor holds it only across Pass 1 and Pass 2 — scope the borrow tightly with a block if rustc complains.
- **Test-mirror removal leaves the pure function genuinely used at one production call site.** The existing 8 unit tests remain relevant. No test deletion is needed.

## Completion criteria

- Production `render_clipped_quads` calls `compute_stratum_boundaries` — confirm by removing the function and watching compilation fail at exactly one production site plus the tests.
- `QuadBackdropInfo` and `compute_stratum_boundaries` are no longer `#[cfg(test)]`.
- The doc comment pointing to this plan is removed from the pure function.
- All existing unit tests pass.
- The two new unit tests in the list above pass.
- Full golden suite is bit-identical pre- vs. post-refactor — `cargo test --features testing -- --ignored` with `UPDATE_GOLDEN` *not* set.
- Benchmark timing for clipped-backdrop scenes is within noise of pre-refactor numbers.

## Sequencing

This is a ~1 day refactor. No dependencies on other in-flight plans. Good candidate for a between-features cleanup — small, bounded, high-confidence if goldens pass.

## Open questions

1. **Keep `build_backdrop_region` as a free function or as a method on `BackdropRegion`?** It touches `QuadInstance` and `QuadMaterial` — a free function in `compositor.rs` keeps module coupling local. Recommendation: free function unless a second caller appears.
2. **Should `QuadBackdropInfo` carry the instance index so Pass 2 can avoid the lookup arithmetic?** Adds 4 bytes per quad; removes one subtraction per stratum. Recommendation: no — current arithmetic is trivial and the leaner struct matches the test mirror's minimalism.
