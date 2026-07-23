# Bind Group Cache Identity — Ending the Pointer-Key Bug Class

**Status:** Proposed — Phase 4 done (blur caches retired); Phases 2, 3, 5 open
**Author:** fenwyk
**Last revised:** 2026-05-30

---

## Problem

We cache `wgpu::BindGroup`s to avoid recreating them every frame, and we key
those caches on the *memory address* of the texture view they bind:

```rust
let key = texture_view as *const _ as usize;
```

A pointer is not an identity. The address of a `&wgpu::TextureView` says
nothing durable about *which GPU texture* it refers to. Two unrelated views
can occupy the same address at different moments (stack-local clones in a
loop; a freed view's slot reused by a new allocation), and one logical
resource can move between addresses (a pool target recreated on resize, an
atlas reallocated on growth). When that happens the cache returns a bind group
that points at the **wrong texture**, and a render pass silently samples stale
or unrelated pixels.

This is the sibling of the buffer-overwrite bug class documented in
[`GPU_BUFFER_OWNERSHIP.md`](completed/GPU_BUFFER_OWNERSHIP.md). That doc explicitly
deferred this one:

> *What this does not fix: bind-group cache pointer reuse (`2fac84d`'s root
> cause) is a different mechanism and needs its own treatment. Adjacent bug
> class, separate doc when we get there.*

This is that doc.

The incidents, in commit order:

| Commit    | Date       | Cache / context                                                          |
| --------- | ---------- | ------------------------------------------------------------------------ |
| `2fac84d` | 2026-04-12 | Kawase + Gaussian blur cached bind groups by view pointer; consecutive per-region calls reused the same stack address, so region 1 blurred region 0's texture layer |

One *confirmed, root-caused* incident — but the pattern that produced it was
present in **eleven** caches across the pipeline layer (see Cache Inventory).
The two dead blur caches (`kawase`, `dual_filter`) have since been retired in
Phase 4, leaving **nine**; the rest still key on addresses. The `2fac84d` fix
was applied locally (the *isolated* blur encode paths now create fresh bind
groups); the keying pattern itself was never retired. We fixed the fire, not
the wiring.

---

## The Pattern

Three ingredients, all common, jointly fatal:

1. **A bind-group cache keyed by `view as *const _ as usize`.** The key is the
   address of a borrowed reference, not the identity of the GPU resource.
2. **Address instability or reuse within the cache's lifetime.** Either the
   same address is handed to the cache for *different* resources (stack-local
   `TextureView` clones in a per-region loop — the `2fac84d` mechanism), or the
   *same* logical resource is handed in at a *new* address after a
   recreate/grow without the cache being cleared.
3. **A silent stale hit.** `cache.get(&key)` returns `Some(bind_group)`. The
   render pass binds it and draws. There is no validation that the cached bind
   group still refers to the texture the caller meant — `wgpu` has no reason to
   complain, because the bind group is perfectly valid; it just points at the
   wrong (still-alive) texture.

The bug surfaces as *wrong pixels*, not a crash or a validation error, which is
why it survives unit tests and only shows up in multi-region / multi-stratum /
post-growth golden images.

### When a pointer key is "correct" — and why that's a trap

A pointer key is accidentally correct exactly when **both** hold:

- the keyed view lives at a **stable address** for the whole life of the cache
  (it's owned in a fixed location, never a stack clone), **and**
- the cache is **manually cleared** every time that view is recreated.

Several of our caches satisfy this *today* (the glyph-atlas caches; see
Inventory). But "correct only while two unwritten invariants both hold" is the
same fragility the buffer doc set out to kill. Nothing in the type system ties
the cache's validity to the resource's lifetime. The invariant is enforced by
a `clear_text_bind_group_caches()` call sitting in a different module from the
cache, fired from an `if atlas_grew` branch that a future refactor can move,
miss, or reorder. The `2fac84d` author believed the blur invariant held too.

---

## Why our existing safeguards haven't been enough

- **The `2fac84d` local fix.** It converted the *isolated* blur/blit encode
  methods to fresh `create_bind_group` calls, which is exactly right — but it
  treated three call sites, not the pattern. The pointer-keyed
  `get_or_create_bind_group` helpers still exist and are still called from live
  paths (`blit::encode_copy`, `blit::encode_positioned`,
  `material::encode_*`, `feedback::encode`). One method literally named
  `encode_copy_opaque_isolated` still routes through the shared pointer cache
  (`blit.rs:695`) despite the "isolated" in its name.
- **A prose warning in a plan doc.** `POST_PROCESSING_FILTERS_PLAN.md` carries
  a clear "Do NOT use pointer-based bind group caching" warning. It lives on
  one struct (`FilterPipeline`) in one plan document. Nine caches in shipping
  pipeline code never got the memo. Documentation scales poorly across
  contributors and time — the same conclusion the buffer doc reached.
- **Manual cache invalidation.** `clear_bind_group_cache()` /
  `clear_text_bind_group_caches()` exist and are wired to resize and
  atlas-growth. They work — until the day a new recreate path forgets to call
  them. They are a standing invariant maintained by hand, not a structural
  guarantee.

---

## The Structural Answer

The fix is to stop using addresses as identities. Two complementary moves cover
every case we have; a third locks the door. Ordered by leverage.

### Layer 1 — Own the binding beside its resource (highest leverage)

For a **stable, long-lived, high-frequency** resource — the glyph atlas is the
only one we have — the bind group should be **owned by the resource and rebuilt
when the resource changes.** The atlas already knows when it grew
(`GlyphAtlas::begin_frame` returns a `bool`). That is the exact, only moment the
bind group becomes stale. Rebuild it there:

```rust
impl GlyphAtlas {
    /// Returns the atlas bind group, valid for the current texture.
    /// Rebuilt internally whenever the atlas texture is (re)created, so the
    /// returned group can never point at a freed texture.
    pub fn bind_group(&self, device: &wgpu::Device, layout: &wgpu::BindGroupLayout)
        -> &wgpu::BindGroup;
}
```

Identity becomes structural: there is no key, no map, no separate
invalidation. When the texture changes, the same code path that changes it
replaces the binding. The "clear the cache on growth" invariant
(`clear_text_bind_group_caches`, fired from three different `if atlas_grew`
sites) disappears because it can no longer be violated — there is nothing to
forget to clear. This retires the four atlas caches (`text` ×2, `vibrant_text`
atlas, `sdf_text`) and the cross-module clearing dance in one move.

### Layer 2 — Fresh-per-use for transient views

For **transient or pooled** views — composite/blit sources, per-region blur
inputs, the feedback ping-pong textures, the temporal `previous_frame` — there
is no stable identity to key on and no benefit to caching across frames. These
paths run a handful of times per frame, and `create_bind_group` is a small
descriptor-struct allocation. **Create the bind group inline at the encode site
and let it drop with the encoder**, exactly as `blit::encode_copy_isolated`
(`blit.rs:573`) and the post-`2fac84d` blur paths already do.

This is not a new primitive — it's making the *already-correct* isolated
pattern the *only* pattern. Delete `get_or_create_bind_group` from
`blit`, `material`, `feedback` and inline a fresh `create_bind_group` at each
call site. (The dead `kawase` / `dual_filter` copies are already gone — Phase 4.)

> If profiling ever shows a transient path that is genuinely hot enough to need
> a cache, the correct key is a **stable generation id**, not an address: mint a
> `u64` on each pool slot at creation, bump it on recreate, key the cache on
> `(slot_id, generation)`. The pools (`ViewTreeTargetPool`,
> `AlphaMaskTargetPool`, `RegionBlurPool`) are the natural home for the
> counter. We do **not** need this today — fresh-per-use covers every current
> path — but it's the sanctioned escape valve so nobody reaches back for a
> pointer.

### Layer 3 — Make the pointer key unrepresentable

With Layers 1–2 done, no live code keys a cache on an address. Lock it:

- **Delete the pointer-keyed helpers** (`get_or_create_bind_group(&TextureView)`
  and friends). A deleted method can't be called from a future branch.
- **Grep/lint gate.** Add a `clippy::disallowed_methods` or a CI grep that
  fails on `as *const _ as usize` anywhere under `src/backend/pipelines/`. The
  expression is distinctive and greps cleanly.
- **Debug-build identity assertion (optional belt-and-braces).** If any
  generation-keyed cache (Layer 2 escape valve) is ever introduced, have it
  store the expected resource id alongside the bind group and
  `debug_assert!` on lookup that the caller's id matches — the runtime
  trip-wire analogue of `TrackedBuffer`.

---

## Implementation Plan

Ordered to retire confirmed-live risk first. Each step is its own commit.

### Phase 1 — Inventory and triage (done; see Cache Inventory below)

Every `view as *const _ as usize` cache mapped to: keyed resource, lifetime of
that resource, whether the consumer is on a live path, current invalidation
strategy, and a classification (safe-by-invariant / latent / dead).

### Phase 2 — Resource-owned atlas binding (half day)

Move the bind group into `GlyphAtlas` and `SdfAtlas`; rebuild on growth. Delete
the four atlas caches and `clear_text_bind_group_caches`. **Acceptance:** all
`tests/visual` text goldens pass, plus a new regression test that forces atlas
growth mid-sequence (render past the atlas capacity, then render a previously
cached glyph) and asserts the glyph still rasterizes correctly rather than
sampling a freed texture.

### Phase 3 — Fresh-per-use for transient composite/blur views (half day)

Inline `create_bind_group` at every `blit` / `material` / `feedback` encode
site; delete their `get_or_create_bind_group` helpers. Fixes the live
`encode_copy_opaque_isolated` / `encode_positioned` / `encode_copy`
inconsistency. **Acceptance:** the existing `2fac84d` multi-stratum goldens
(`clipped_backdrop_cascade_groups`, `clipped_backdrop_nested`,
`clipped_backdrop_overlay`) pass, plus a new "two regions, two distinct sources,
one command encoder" test that fails against a pointer-keyed cache.

### Phase 4 — Delete dead blur caches ✅ done

Both blur pointer caches are gone.

- **`kawase`** kept a pointer-keyed cache that only the *dead* `encode_iteration`
  consumed. Deleting `encode_blur`/`encode_iteration` orphaned the cache (and the
  shared uniform buffer); both were removed. The live path was already
  `encode_blur_isolated` (fresh bind group per iteration).
- **`dual_filter`** was *not* simply deleted — `DualFilter` was a public blur
  algorithm that had been silently falling back to Kawase. It was rebuilt in
  per-region isolated mode (`encode_blur_isolated`, one `MipPyramid` + fresh
  uniform/source bind groups per region), and its shared `encode_blur` + pointer
  cache were removed. So `dual_filter` is now Layer-2-compliant (fresh-per-use),
  not merely dead-code-deleted. See `GPU_BUFFER_OWNERSHIP.md` Phase 4 for the
  blur side of this change.

Both `clear_bind_group_cache()` methods and the `kawase`/`dual_filter` calls in
`Compositor::clear_bind_group_caches` were removed with them.

### Phase 5 — Lock the door (~1 hr)

- Add the grep/clippy gate against `as *const _ as usize` in pipeline code.
- Fold the scattered `POST_PROCESSING_FILTERS_PLAN.md` warning into a one-line
  CLAUDE.md note pointing here.
- Delete the now-orphaned `clear_bind_group_cache` methods that no longer guard
  anything.

---

## Acceptance Criteria

The bug class is retired when *all* of the following hold:

1. **Inventory.** Every bind-group cache is classified and documented here.
2. **No address keys on live paths.** `grep -r 'as \*const _ as usize'
   src/backend/pipelines/` returns nothing (or only generation-key escape-valve
   code that also stores+asserts a resource id).
3. **Identity is structural or absent.** Stable resources own their bindings and
   rebuild them on recreate; transient resources create fresh per use. No cache
   depends on an unwritten "remember to clear it" invariant.
4. **Coverage.** A multi-region/one-encoder golden test (the `2fac84d` shape)
   and an atlas-growth regression test, both of which fail against the old
   pointer-keyed code.
5. **Discoverability.** A contributor who reaches for a bind-group cache finds
   CLAUDE.md → this doc → "own it or create it fresh" within one search.

---

## Cache Inventory

*Filled in during Phase 1 (2026-05-29). Every `view as *const _ as usize` cache
in the pipeline layer. "Live?" means a non-dead code path consumes it.*

| Cache (file:line)                              | Keyed on                       | Keyed-resource lifetime           | Live? | Invalidation today                          | Classification |
| ---------------------------------------------- | ------------------------------ | --------------------------------- | ----- | ------------------------------------------- | -------------- |
| `text.rs:271` (`TextPipeline` atlas)           | `glyph_atlas.texture_view()`   | long-lived, stable address        | yes   | `clear_text_bind_group_caches` on `atlas_grew` + resize | **safe-by-invariant** → Layer 1 |
| `text.rs:555` (styled-text atlas)              | `glyph_atlas.texture_view()`   | long-lived, stable                | yes   | same                                        | **safe-by-invariant** → Layer 1 |
| `vibrant_text.rs:349` (atlas)                  | `glyph_atlas.texture_view()`   | long-lived, stable                | yes   | same                                        | **safe-by-invariant** → Layer 1 |
| `sdf_text.rs:262` (SDF atlas)                  | `sdf_atlas.texture_view()`     | long-lived, stable                | dead* | same (on `sdf_atlas` grow)                  | **safe-by-invariant** → Layer 1 |
| `vibrant_text.rs:376` (backdrop)               | `scene_view`                   | per-frame scene/backdrop view     | yes   | `clear_bind_group_cache` on resize          | **latent** → Layer 2 |
| `blit.rs:365`                                  | `params.source`                | scene / RTT / overlay views       | yes   | `clear_bind_group_cache` on resize          | **latent** (+ naming bug: `encode_copy_opaque_isolated` caches) → Layer 2 |
| `material.rs:950` (source)                     | `params.source`                | composite source views            | yes   | `clear_bind_group_cache` on resize          | **latent** → Layer 2 |
| `material.rs:1022` (temporal)                  | `params.previous_frame`        | feedback ping-pong (A/B, recurring addresses) | yes | `clear_bind_group_cache` on resize | **latent** → Layer 2 |
| `feedback.rs:332`                              | `params.source`                | feedback ping-pong (owned, stable)| yes   | `clear_bind_group_cache` on resize          | **latent** → Layer 2 |
| ~~`kawase.rs:266`~~                            | `texture_view`                 | per-region blur input             | —     | —                                           | ✅ **removed** (Phase 4): cache + `encode_iteration` deleted; live path is `encode_blur_isolated` |
| ~~`dual_filter.rs:424`~~                       | `texture_view`                 | per-mip blur input                | —     | —                                           | ✅ **removed** (Phase 4): DualFilter rebuilt fresh-per-use (`encode_pass_isolated`); shared `encode_blur` + cache deleted |

\* `sdf_text` is reachable only through the `render/text.rs` module, which is
currently `#![allow(dead_code)]`. Treated as live for the migration since it
will be re-enabled.

**Triage summary:** zero *confirmed* live overwrite today — the four atlas
caches are correct as long as their growth-invalidation holds, and the latent
composite/blur caches are correct as long as their keyed views never alias.
But every row is "correct only while an unenforced invariant holds," which is
precisely the condition that produced `2fac84d`. The `blit`
`encode_copy_opaque_isolated` naming inconsistency (a method advertising
isolation while sharing the pointer cache) is the most likely site for the next
regression.

---

## Tradeoffs and Risks

- **Fresh-per-use has a cost.** `create_bind_group` allocates a small
  descriptor each call. For our transient paths (single-digit blits/blurs per
  frame) this is negligible and already how the isolated paths work. The atlas —
  the one genuinely hot path — is handled by Layer 1 (owned binding, rebuilt
  only on growth), so it keeps its cache benefit without a key. If a future
  transient path turns hot, Layer 2's generation-key escape valve applies; do
  not reach back for an address.
- **Layer 1 couples the atlas to a bind-group layout.** The atlas must be
  handed the `BindGroupLayout` (owned by the pipeline) to build its group. The
  layout is stable for the app's lifetime, so this is a constructor/parameter
  thread, not a lifecycle hazard.
- **WASM/WebGPU.** No concern — `create_bind_group` is a first-class WebGPU
  operation; nothing here uses native-only paths.
- **What this does *not* fix.** The deferred-write buffer-overwrite class
  (shared `queue.write_buffer` offsets) is a different mechanism — see
  [`GPU_BUFFER_OWNERSHIP.md`](completed/GPU_BUFFER_OWNERSHIP.md). The two docs share a
  philosophy (make the bug unrepresentable, don't rely on remembered
  invariants) but no code.

---

## See Also

- [`GPU_BUFFER_OWNERSHIP.md`](completed/GPU_BUFFER_OWNERSHIP.md) — the sibling bug class
  (shared GPU buffers written from multiple sites per frame). Same "we keep
  rediscovering the same shape" energy; read it for the layered-fix template
  this doc follows.
- `docs/implementation_plans/POST_PROCESSING_FILTERS_PLAN.md` — carries the
  original prose warning against pointer-based caching (on `FilterPipeline`).
  This doc supersedes and generalises it.
- `docs/SCROLL_RTT_CACHE_BUGS.md` — adjacent cache-invalidation bug class.
- Commit `2fac84d` — the confirmed incident and its local fix; read its diff
  before touching the blur/blit isolated paths.
