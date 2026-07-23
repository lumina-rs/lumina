# GPU Buffer Ownership — Ending the Overwrite Bug Class

**Status:** ✅ Complete — all five phases implemented; bug class structurally retired. One optional hardening item (debug-mode visual CI) deferred; see Acceptance Criteria.
**Author:** fenwyk
**Last revised:** 2026-05-30

---

## Problem

We keep shipping the same shape of bug. A shared GPU buffer gets written from
multiple sites in a single frame; wgpu defers `queue.write_buffer` until
submit; the last write at a given offset wins; previously-encoded render
passes that addressed that offset now read corrupted data. The fix is always
some flavour of "give it its own buffer" or "track an offset cursor here" —
never a structural change that makes the bug unrepresentable.

The incidents, in commit order:

| Commit    | Date       | Buffer / context                                                       |
| --------- | ---------- | ---------------------------------------------------------------------- |
| `ed29b00` | 2025-12-16 | Gaussian blur horizontal+vertical passes shared one uniform buffer     |
| `424404a` | 2025-12-20 | Background+foreground sharing one instance buffer (split into two)     |
| `b0cb6eb` | 2025-12-23 | ScrollView text clipping: multiple batches wrote same buffer offset    |
| `7df586d` | (Dec 2025) | RTT modal needed a dedicated uniform buffer + auto-release             |
| `2fac84d` | 2026-04-12 | Multi-stratum backdrop blur read stale data via Arc address reuse      |
| `ce9fdf1` | 2026-05-28 | `foreground_buffer` mask writes across main + per-overlay phases       |

CLAUDE.md already warns about this in its **wgpu Execution Model** section.
The warning was added in `2ee2574` *on the same day* as `b0cb6eb`. We have
not had a frequency reduction since. Awareness is not enough; the API lets
the bug be written and tests don't reliably catch it because the bug usually
needs an unusual multi-phase / multi-call shape to manifest.

This document proposes the structural fix.

---

## The Pattern

Three ingredients, all common, jointly fatal:

1. **A shared mutable GPU buffer.** Something in `CompositorResources` that
   anyone with `&resources` can get a `&wgpu::Buffer` reference to.
2. **Multiple write sites within one frame.** Either multiple call sites
   that look independent (per-overlay loops, per-stratum loops, per-pass
   helpers) or a single function called multiple times per frame.
3. **`queue.write_buffer` looks immediate but is deferred.** Each call to
   `queue.write_buffer(buf, OFFSET, data)` is a queued command. At
   `queue.submit()`, the commands replay in order; two writes to the same
   `(buffer, offset, len)` range collapse to *last write wins, visible to
   every encoded render pass at once.*

The bug surfaces when a render pass encoded between write A and write B
believes it's reading A's data, but the GPU sees only B by the time the
pass executes.

### Why our existing safeguards haven't been enough

- **`InstanceBuffer::upload`/`upload_delta`** correctly track capacity and
  always write the whole buffer from offset 0. They're safe for
  single-producer scenarios. The trapdoor is `raw_buffer()`, which returns
  `&wgpu::Buffer` and lets any caller write anywhere. Once that escape hatch
  is in hand, the type system is out of the conversation.
- **CLAUDE.md notes.** Authors who have internalised the deferred-queue
  semantics avoid the bug; authors who haven't, don't. Documentation
  scales poorly across contributors and time.
- **Single-shape tests.** Most alpha-mask / blur / text tests render a
  single phase. The bugs above all needed *multi-call* or
  *multi-instance-of-same-pipeline* shapes to surface. Coverage gaps line
  up exactly with where the bug lives.

---

## The Structural Answer

Three layers, ordered by leverage. Each is independently valuable; doing all
three retires the bug class.

### Layer 1 — Frame-Upfront Preparation (highest leverage)

For any resource written from more than one call site in a frame, **collect
all data at the top of the frame, write once, hand indices down to the
phases.** This pattern already exists for backdrop regions: see the
"Upfront backdrop uniform preparation" block in
`compositor.rs::render_clipped_quads`. The relevant comment reads:

> *Why upfront: `prepare_region_uniforms` resets the dynamic uniform buffer
> on every call. Calling it more than once per frame would invalidate
> earlier sub-passes' indices.*

That comment exists because we already paid the bug toll once for backdrop
regions. Every subsequent shared-buffer bug is one we knew how to prevent
and didn't.

**Audit deliverable.** Every shared per-frame GPU buffer in
`CompositorResources` is one of:

- **Frame-upfront** — single write site at the top of `render_*`; all
  consumers get indices.
- **Single-producer** — exactly one call site per frame; writes through
  the typed `InstanceBuffer::upload` family.
- **Per-call private** — buffer is owned by a stack-local helper, not
  shared via `CompositorResources`.

Any buffer that doesn't fit one of these three needs to migrate to one
that does, or grow a Layer 2 / 3 contract.

### Layer 2 — `AppendWriter` API

Some buffers really are append-only across a frame and can't reasonably
be precomputed upfront (`foreground_buffer` is borderline). For those,
replace the `raw_buffer() -> &wgpu::Buffer` escape hatch with a typed
writer that owns the offset cursor:

```rust
impl InstanceBuffer {
    /// Begins an append-only writing session for this frame.
    ///
    /// The returned writer owns the offset cursor. All writes through it
    /// land at non-overlapping offsets in the order they're made. Drop
    /// the writer at the end of the frame (or call `reset` explicitly)
    /// to release the cursor back to 0.
    pub fn append_writer<'a>(&'a mut self, device: &'a wgpu::Device)
        -> AppendWriter<'a>;
}

impl<'a> AppendWriter<'a> {
    /// Appends `instances` to the buffer, growing it if needed.
    /// Returns the absolute start index of this write.
    pub fn write(&mut self, queue: &wgpu::Queue, instances: &[CompactInstance])
        -> u32;

    /// Resets the cursor to 0 (call once per frame, e.g. at start of
    /// `render_clipped_quads`).
    pub fn reset(&mut self);
}
```

No `write_at_offset(0, …)` exists on the writer. The "two callers
silently overwrite each other" bug is unrepresentable. The current
`mask_frame_offset` field on `CompositorState` is a special-case
hand-rolled version of this; generalise it and delete the special case.

**Side effect.** `InstanceBuffer::raw_buffer()` **disappears entirely.** The
Phase 1 inventory found it has no irreplaceable use: every read site is a
`set_vertex_buffer` that `slice()` already serves, and every write site is a
full-buffer offset-0 write that `upload()` already does (or the foreground
append, which is what `AppendWriter` is for). A method that no longer exists
can't be called from a future branch — a stronger guarantee than a renamed
`_unchecked` hatch behind a documented allowlist. See Phase 5.

### Layer 3 — Debug-Build Overlap Detection

For everything that *can't* be migrated immediately, a runtime trip-wire:

```rust
#[cfg(debug_assertions)]
pub struct TrackedBuffer {
    inner: wgpu::Buffer,
    writes_this_frame: RefCell<Vec<Range<u64>>>,
    label: &'static str,
}

impl TrackedBuffer {
    pub fn write(&self, queue: &wgpu::Queue, offset: u64, data: &[u8]) {
        #[cfg(debug_assertions)]
        {
            let new_range = offset..offset + data.len() as u64;
            let mut writes = self.writes_this_frame.borrow_mut();
            for prior in writes.iter() {
                if ranges_overlap(prior, &new_range) {
                    panic!(
                        "TrackedBuffer({}): overlapping writes in one frame — \
                         {:?} then {:?}. The later write will clobber the \
                         earlier one at submit time. See \
                         docs/completed/GPU_BUFFER_OWNERSHIP.md.",
                        self.label, prior, new_range,
                    );
                }
            }
            writes.push(new_range);
        }
        queue.write_buffer(&self.inner, offset, data);
    }

    pub fn reset_frame_tracking(&self) {
        #[cfg(debug_assertions)]
        self.writes_this_frame.borrow_mut().clear();
    }
}
```

In release builds it compiles to a thin wrapper around
`queue.write_buffer`. In debug builds the first frame of a future
regression panics with a pointer to this doc.

`background_buffer`, `foreground_buffer`, the styles GPU buffer, the
dynamic-uniform buffer behind `prepare_region_uniforms`, the per-pass
uniform buffers for blur — all candidates.

---

## Implementation Plan

Ordered to deliver value early and limit blast radius. Each step is its
own commit (or small series).

### Phase 1 — Inventory and triage (1–2 hrs)

Produce a one-screen table in this doc, mapping every GPU buffer in
`CompositorResources` to:

- Number of write call sites
- Owner module
- Current classification (frame-upfront / single-producer / per-call-private /
  ambiguous)
- Whether `raw_buffer()` is exposed and called from outside the type

The output goes into a **Buffer Inventory** section appended to this doc.
Anything classified "ambiguous" gets a Phase 4 ticket.

### Phase 2 — `TrackedBuffer` wrapper, deployed to all shared buffers ✅ done

The debug-time trip-wire. `TrackedBuffer` (`resources.rs`) wraps a
`wgpu::Buffer`; in debug builds it records every written byte range for the
current frame and `debug_assert!`s — **not** `panic!`s, per the no-panic rule —
when a new write overlaps a prior one. In release it is a zero-overhead newtype:
the per-frame log and the label don't exist and `write` forwards straight to
`queue.write_buffer`.

Deployment leaned on the Phase 5 outcome that **all** instance-buffer writes
flow through `InstanceBuffer` (no more `raw_buffer()` escape hatch). So rather
than wrap each shared buffer at every call site, `InstanceBuffer`'s inner buffer
*is* a `TrackedBuffer`, and the three write paths (`upload`, `upload_range`,
`AppendWriter::write`) route through it. That covers all four shared
`CompositorResources` instance buffers — `background_buffer`,
`foreground_buffer`, `solid_region_buffer`, `rtt_buffer` — at one chokepoint.
`upload_range` became `&mut self` (its only caller, `upload_delta`, already had
`&mut`); no `RefCell` is needed, so no `Sync` surprises.

**Per-frame reset.** There is no single frame-begin point, so the reset
(`CompositorResources::begin_frame` → `InstanceBuffer::begin_frame`, which also
subsumes the old `reset_append` cursor reset) is wired into the six
driver-reachable terminal render entry points, none of which nest:
`render_to_view`, `render_clipped_quads` (compositor.rs), and `render`,
`render_instances`, `render_with_auto_backdrop` (render/mod.rs).
`render_to_view_immediate` and `render_to_view_with_rtt` delegate to
`render_to_view`; `render_with_solid_backdrop` is internal to
`render_with_auto_backdrop` — so they inherit the reset and adding one would
double-reset.

**The rtt_buffer subtlety.** RTT passes write `rtt_buffer` (offset 0, once per
pass) in the driver's RTT loop *before* the terminal render call. That ordering
is load-bearing: two RTT passes in one frame accumulate overlapping offset-0
writes and trip the wire at the *second* write — the latent multi-RTT bug from
Phase 4 item 4 — before the terminal `begin_frame` clears the log for the next
frame. So the trip-wire defends the rtt_buffer batching hazard without a false
positive on the single-RTT-per-frame scenes that exist today (verified: no
current test renders 2+ RTT trees in one submit).

Acceptance met: every shared instance buffer routes through `TrackedBuffer`; the
full `tests/visual` suite passes in debug with no overlap trip (the only 2
failures are the pre-existing `clipped_backdrop_scroll_single_panel` /
`corner_pixels_match_between_paths` golden diffs); release compiles
warning-clean. Regression coverage: `tracked_buffer_*` unit tests pin that two
offset-0 uploads in one frame and an append overlapping a prior upload both trip
(debug-gated `#[should_panic]`), while a re-upload after `begin_frame` and
disjoint delta ranges stay silent. *Still open:* a CI job running the visual
suite in debug mode at least nightly so the trip-wire fires in CI, not just
locally.

### Phase 3 — `AppendWriter`, replace `mask_frame_offset` ✅ done

Generalised the `mask_frame_offset` mechanism from `ce9fdf1` into
`InstanceBuffer::append_writer` / `AppendWriter::write` (which owns the
cursor and returns each write's absolute base) plus
`InstanceBuffer::reset_append`. Migrated the foreground_buffer write site
(`compositor.rs:5596`) off the `raw_buffer()` escape hatch and onto the
writer; the reset moved into the per-frame resource-clear block. Deleted
`CompositorState::mask_frame_offset` entirely. The golden regression test
(`alpha_mask_main_and_overlay_dont_clobber_each_other`) passes, alongside
new `AppendWriter` unit tests pinning the non-overlap / cursor-advance /
grow-from-cursor invariants.

### Phase 4 — Migrate ambiguous buffers (sized per buffer)

For each buffer flagged ambiguous in Phase 1:

- Decide: frame-upfront, AppendWriter, or per-call-private?
- Refactor accordingly.
- Add one regression test per buffer covering the multi-call /
  multi-phase shape (the test should fail without the refactor).

This is where the bulk of the work lives, but each ticket is small and
independent.

### Phase 5 — Remove the door ✅ done

Phase 1 established that `InstanceBuffer::raw_buffer()` had no irreplaceable
use, so the goal was **deletion**, not a gated rename. Outcome:

- **Read site → `slice()`.** The lone read (`rtt_buffer.raw_buffer().slice(..)`)
  became `rtt_buffer.slice()`.
- **Clean offset-0 writes → `upload()`.** `render_clipped_quads`
  (`background_buffer`, already `CompactInstance`) now calls `upload()`,
  deleting the manual `grow_to` guard. The `len()` caveat held — that path
  sizes its draw range from group ranges, not `InstanceBuffer::len()`.
- **Foreground append → `AppendWriter`.** Done in Phase 3.
- **Format-bug writes → convert-then-`upload()`.** Two of the "offset-0" sites
  turned out to write the obsolete 128-byte `QuadInstance` into the 68-byte
  `CompactInstance`-layout buffer and never synced the style/material caches —
  broken since the Phase 15 (`a0099b7`) migration, masked by missing coverage.
  `render_quads_and_text_to_texture` (live RTT-transform path) and the
  `render_to_view` non-text branch now route through
  `scale_and_upload_to_buffer{,_with_z_range}` (which converts to
  `CompactInstance` and populates `styles`) plus a material/gradient/polygon/
  style sync. The dead `render_view_tree_to_texture` (the third such site) was
  deleted outright in the preceding commit.
- **Deleted `InstanceBuffer::raw_buffer()`** (and the now-orphaned
  `capacity()`). No `_unchecked` rename, no shim, no allowlist — the method is
  gone. `rg raw_buffer src/` returns nothing.
- **Coverage.** Added `tests/visual/rtt_transform.rs` — a golden over the
  RTT-transform path (`render_view_tree` → `render_quads_and_text_to_texture`)
  that renders garbage against the pre-fix format mismatch. Verified the
  rendered output by eye, not just that it runs.

Follow-ups, now resolved:

- **CLAUDE.md note** — ✅ done. The wgpu Execution Model section now states that
  shared instance buffers go through `InstanceBuffer` (`upload`/`AppendWriter`),
  that their inner `TrackedBuffer` trips on overlapping per-frame writes, and
  that new shared buffers must take the same shape.
- **`clippy::disallowed_methods` gate on `queue.write_buffer`** — *dropped, by
  design.* The deletion of `raw_buffer()` already makes the bypass
  unrepresentable: `InstanceBuffer`'s inner buffer is private, so its vertex data
  can only be written through `upload`/`AppendWriter`. A blanket lint on
  `queue.write_buffer` would false-positive on every *legitimate* call — every
  pipeline's uniform writes, the materials/gradients/styles/polygons `sync`, the
  text instance buffers — none of which TrackedBuffer governs. The structural
  deletion plus the CLAUDE.md note cover the intent without the noise.

---

## Acceptance Criteria

The bug class is retired when *all* of the following hold:

1. ✅ **Inventory.** Every shared GPU buffer in `CompositorResources` is
   classified and documented in the Buffer Inventory section (Phase 1).
2. ✅ **Wrapped.** Every shared instance buffer routes its writes through
   `TrackedBuffer` (Phase 2): `InstanceBuffer`'s inner buffer *is* a
   `TrackedBuffer`, so `upload`/`upload_range`/`AppendWriter::write` all trip on
   an overlapping write. *Optional, deferred:* a debug-build CI job exercising
   the visual suite so the trip-wire fires in CI on a future regression, not
   just locally. (The trip-wire is live and verified locally; this only widens
   where it fires.)
3. ✅ **APIs make the bug unrepresentable.** Append-pattern buffers expose
   only `AppendWriter`; frame-upfront buffers expose only a single
   `prepare_*` entry point. `InstanceBuffer::raw_buffer()` no longer exists —
   reads go through `slice()`, writes through `upload()`/`AppendWriter`.
4. ✅ **Coverage.** The `TrackedBuffer` trip-wire is the per-buffer regression
   guard — `tracked_buffer_*` unit tests pin that two offset-0 uploads and an
   append overlapping a prior upload both trip; the `AppendWriter` tests pin the
   non-overlap cursor invariant; `rtt_transform.rs` covers the RTT format path.
5. ✅ **Discoverability.** The CLAUDE.md wgpu Execution Model section points a
   contributor at `InstanceBuffer`/`AppendWriter`/`TrackedBuffer` directly (code,
   not this doc, so the pointer can't dangle).

**Met:** 1–5. The only deferred item is the *optional* debug-mode CI job in #2,
which broadens an already-working local safety net rather than adding capability.

---

## Tradeoffs and Risks

- **`AppendWriter` introduces a borrow.** `&mut self` on `InstanceBuffer`
  means it can't be cloned around willy-nilly. That's a feature — it
  forces a single-writer-per-scope discipline — but expect to refactor
  some call sites to thread the writer through.
- **`TrackedBuffer` is debug-only by design.** Don't smuggle anything
  load-bearing into the `#[cfg(debug_assertions)]` block. If it doesn't
  work in release, we lose the safety net.
- **Phase 4 is open-ended.** Some ambiguous buffers may turn out to need
  meaningful architectural rework (e.g., the dynamic-uniform buffer
  behind backdrop regions might benefit from being moved to upfront
  preparation more aggressively). Time-box each ticket.
- **What this does *not* fix.** Bind-group cache pointer reuse
  (`2fac84d`'s root cause) is a different mechanism and needs its own
  treatment. Adjacent bug class, documented separately in
  [`BIND_GROUP_CACHE_IDENTITY.md`](../implementation_plans/BIND_GROUP_CACHE_IDENTITY.md).

---

## Buffer Inventory

*Filled in during Phase 1 (2026-05-29). Every per-frame GPU buffer reachable
through `CompositorResources` is catalogued below, grouped by ownership shape.
"Writers / frame" counts how many times the buffer is written on **one live
render path**, not how many call sites exist in the source — most call sites
are mutually-exclusive render strategies (text vs. non-text feature gate,
`render_to_view` vs. `render_clipped_quads` vs. the executor paths in
`render/mod.rs`) of which exactly one runs per frame.*

### Group A — `InstanceBuffer` vertex buffers (direct fields)

| Buffer field          | Writers / frame | Owner module        | Classification        | `raw_buffer()` written externally? | Notes |
| --------------------- | --------------- | ------------------- | --------------------- | ----------------------------------- | ----- |
| `background_buffer`   | 1 (live)        | `compositor.rs`, `render/mod.rs` | **single-producer** | no (Phase 5 done)                   | ✅ All writes now go through `scale_and_upload_to_buffer{,_with_z_range}` / `upload()`. The `render_to_view` text/non-text branches are feature-gated mutually exclusive; the non-text branch was also converted off the obsolete `QuadInstance` raw write. The dead `render_view_tree_to_texture` footgun (wrote `background_buffer` instead of `rtt_buffer`) was deleted. |
| `foreground_buffer`   | 1 + N overlays  | `compositor.rs`     | **append-pattern**    | no (Phase 3 done)                   | ✅ Migrated to `InstanceBuffer::append_writer` (`compositor.rs:5596`); cursor reset via `reset_append` in the per-frame resource block. The hand-rolled `mask_frame_offset` cursor is deleted. Called once for the main tree + once per overlay (loop at `:5251`); the `AppendWriter` owns the cursor so successive calls can't overlap. |
| `solid_region_buffer` | 1 (live)        | `render/mod.rs`     | **single-producer**   | no                                  | Written only in `render_with_solid_backdrop` via `scale_and_upload_to_buffer`; the two sites (`render/mod.rs:2138`, `:2384`) are `#[cfg(feature="text")]` / `#[cfg(not)]` mutually exclusive. Offset 0, typed API only. |
| `rtt_buffer`          | 1 per RTT pass  | `compositor.rs`     | **single-producer** (sequenced) | no (Phase 5 done)               | ✅ `render_quads_and_text_to_texture` now uploads via `scale_and_upload_to_buffer_with_z_range` (converting `QuadInstance`→`CompactInstance` + syncing styles — it previously wrote the wrong format) and binds via `slice()`. Each RTT target fully encodes its pass before the next write; safe by sequencing — fragile if a future refactor batched RTT encodes before submit. Covered by `tests/visual/rtt_transform.rs`. |

### Group B — storage-buffer caches (sub-struct fields, `sync()` once per frame)

| Buffer field           | Writers / frame | Owner module                | Classification      | `raw_buffer()` escape? | Notes |
| ---------------------- | --------------- | --------------------------- | ------------------- | ---------------------- | ----- |
| `materials.gpu_buffer` | ≤1              | `backend/materials.rs`      | **single-producer** | no (read-only `gpu_buffer()` for bind group) | `sync()` writes offset 0 full buffer, dirty-tracked (`materials.rs:1778`). Call sites `compositor.rs:2270`, `:5551` mutually exclusive. |
| `gradients.gpu_buffer` | ≤1              | `backend/gradients.rs`      | **single-producer** | no                     | `sync()` offset 0, dirty-tracked (`gradients.rs:777`). |
| `polygons.gpu_buffer`  | ≤1              | `backend/polygon_buffer.rs` | **single-producer** | no                     | `sync()` offset 0, dirty-tracked (`polygon_buffer.rs:493`). |
| `styles.gpu_buffer`    | ≤1              | `backend/style_buffer.rs`   | **single-producer** | no                     | `sync()` offset 0, dirty-tracked (`style_buffer.rs:149`). Synced *after* quad conversion populates it (`compositor.rs:2426`/`:4325`/`:5631`), not upfront — still one write per live path. |

### Group C — raw `wgpu::Buffer` text fields (`Option`, feature-gated)

| Buffer field                   | Writers / frame | Owner module      | Classification      | Notes |
| ------------------------------ | --------------- | ----------------- | ------------------- | ----- |
| `text_instance_buffer`         | 1 (live)        | `render/mod.rs`   | **single-producer** | Offset 0; 3 mutually-exclusive executor paths (`render/mod.rs:818`/`1300`/`1675`). The `render/text.rs` copy is dead code (`#![allow(dead_code)]`). |
| `styled_text_instance_buffer`  | 1 (live)        | `render/mod.rs`   | **single-producer** | Mirrors plain text (`render/mod.rs:843`/`1323`/`1698`). |
| `vibrant_text_instance_buffer` | 1 (live)        | `render/mod.rs`   | **single-producer** | Mirrors plain text (`render/mod.rs:871`/`1347`/`1724`). |
| `rtt_text_instance_buffer`     | 1 per RTT       | `compositor.rs`   | **single-producer** | `compositor.rs:8308`, offset 0. Deliberately separate from main text buffer — the `7df586d` fix. |
| `rtt_text_uniform_buffer`      | 1 per RTT       | `compositor.rs`   | **single-producer** | `compositor.rs:8319`, offset 0. Separate uniform buffer so RTT viewport size can't clobber the main pass — the `7df586d` fix. |
| `sdf_text_instance_buffer`     | 0–1             | `render/text.rs`  | **single-producer** | Offset 0 (`render/text.rs:847`); separate from raster text to avoid stride overflow. Only reachable through the dead-code `text.rs` module today. |

### Group D — pipeline-internal per-frame uniform buffers

These are not direct `CompositorResources` fields but are written every frame
and belong to the same bug class. Included for completeness.

| Buffer                                        | Writers / frame | Owner module                  | Classification        | Notes |
| --------------------------------------------- | --------------- | ----------------------------- | --------------------- | ----- |
| `MaterialPipeline::dynamic_uniform_buffer`    | 1 (batched)     | `backend/pipelines/material.rs` | **frame-upfront** (gold standard) | All region uniforms written upfront via the single `prepare_region_uniforms` call (`compositor.rs:4412`; writes loop at `material.rs:1542`). Consumers receive dynamic offsets. The pattern Phase 3 generalises. |
| `BlurPipeline::horizontal_uniform_buffer`     | 1               | `backend/pipelines/blur.rs`   | **per-pass private**  | Separate H buffer (`blur.rs:279`). The `ed29b00` fix: split the formerly-shared blur uniform into two buffers + two bind groups. |
| `BlurPipeline::vertical_uniform_buffer`       | 1               | `backend/pipelines/blur.rs`   | **per-pass private**  | Separate V buffer (`blur.rs:343`). |
| ~~`KawasePipeline::uniform_buffer`~~          | —               | `backend/pipelines/kawase.rs` | ✅ **removed** | The shared uniform buffer and pointer-keyed bind-group cache were deleted along with `encode_blur`/`encode_iteration` (Phase 4). Every blur now goes through `encode_blur_isolated`, which builds per-pass temp buffers and fresh bind groups — no shared per-frame uniform state remains. |
| ~~`DualFilterPipeline::uniform_buffer`~~      | —               | `backend/pipelines/dual_filter.rs` | ✅ **removed** | DualFilter was ported to per-region isolated mode (Phase 4): the shared `encode_blur`, its shared uniform buffer, and its pointer cache were deleted. `encode_blur_isolated` builds a temp uniform buffer + fresh source bind group per pass and runs each region through its own `MipPyramid`. |

### Triage outcome

**No live overwrite bug found** — every buffer on a live render path is either
single-producer (offset-0 full write, mutually-exclusive call sites),
frame-upfront, per-pass-private, or the already-coordinated `foreground_buffer`
append cursor. The historical fixes (`ed29b00`, `7df586d`) all hold.

Items flagged for **Phase 4** (latent risk, not live bugs):

1. ~~**`KawasePipeline::encode_blur` / `encode_iteration`**~~ — ✅ deleted. They
   were the superseded predecessors of `encode_blur_isolated` (which fixes both
   the shared-uniform deferred-write race and the pointer-keyed bind-group cache
   that returns a stale group when a pool view's stack address is reused). With
   them gone, Kawase's whole pointer cache and shared uniform buffer were dead
   and were removed too — so `KawasePipeline` no longer carries either footgun.
2. ~~**`DualFilterPipeline::encode_blur`**~~ — ✅ resolved by *building* the
   feature rather than deleting it. DualFilter was never a live blur — both
   dispatch sites silently routed `BlurAlgorithm::DualFilter` to Kawase, while
   the public enum + examples advertised it. It is now ported to a per-region
   isolated encode: each region blurs through its own reusable mip pyramid
   (`MipPyramid`, pooled by region slot) with a fresh uniform buffer and source
   bind group per pass, so any number of regions can blur into one encoder
   without their deferred writes or bind groups aliasing. Both dispatch sites
   (`backdrop_subpass.rs`, `executor.rs`) now run DualFilter, falling back to
   Kawase only when the pipeline is absent. The old shared-pyramid `encode_blur`
   + pointer cache were deleted. The gap that hid this — `PipelineSet::rich()`
   (the test-harness preset) omitting `Pipeline::DualFilter`, so the existing
   `golden_blur_dual_filter` only ever captured the Kawase fallback — is fixed;
   a new `dual_filter_diverges_from_kawase` test renders the same scene with
   each algorithm and asserts they differ, so a silent fallback can't return.
3. ~~**`render_view_tree_to_texture` writing `background_buffer`**~~ — ✅
   resolved: the dead function was deleted in Phase 5.
4. ~~**`rtt_buffer` cross-RTT sequencing**~~ — ✅ now under the `TrackedBuffer`
   trip-wire (Phase 2). It is written offset-0 once per RTT pass in the driver's
   RTT loop, before the terminal render call resets the log, so two RTT passes in
   one frame trip the wire at the second write. Safe today (no scene renders 2+
   RTT trees per submit); the day one does, the debug build says so immediately.

The **escape-hatch surface** is now gone: ✅ `InstanceBuffer::raw_buffer()` is
deleted (Phase 5). All buffer writes go through the typed
`upload`/`upload_delta`/`AppendWriter`/`sync` families, and all binds through
`slice()`. The Phase 5 work also fixed a latent `QuadInstance`→`CompactInstance`
format bug on the RTT and non-text paths uncovered during the migration.

---

## See Also

- `docs/investigations/SCROLL_RTT_CACHE_BUGS.md` — adjacent bug class around cache
  invalidation, not buffer ownership per se, but similar "we keep
  rediscovering the same shape" energy.
- CLAUDE.md → **wgpu Execution Model** — the existing advisory note this
  doc supersedes.
- `compositor.rs::render_clipped_quads` — the upfront-preparation
  pattern is implemented for backdrop regions; read it before touching
  Phase 3.
