# GPU Buffer Ownership — Ending the Overwrite Bug Class

**Status:** Proposed
**Author:** fenwyk
**Last revised:** 2026-05-29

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

**Side effect.** `InstanceBuffer::raw_buffer()` either disappears or is
renamed `raw_buffer_unchecked()` and gated to a documented set of blessed
call sites (the slice goes to `set_vertex_buffer`, etc.). Greppability
goes way up.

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
                         docs/GPU_BUFFER_OWNERSHIP.md.",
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

### Phase 2 — `TrackedBuffer` wrapper, deployed to all shared buffers (half day)

The debug-time trip-wire. Cheap to land, immediately defends against
future regressions of bugs we haven't found yet. Acceptance: every shared
buffer in `CompositorResources` is wrapped; all `tests/visual/*` pass in
debug mode; CI runs the visual suite in debug mode at least nightly so
the trip-wire actually fires.

### Phase 3 — `AppendWriter`, replace `mask_frame_offset` (half day)

Generalise the `mask_frame_offset` mechanism from `ce9fdf1` into
`InstanceBuffer::append_writer`. Migrate the foreground_buffer call
sites. Delete `CompositorState::mask_frame_offset`. The existing
regression test
(`alpha_mask_main_and_overlay_dont_clobber_each_other`) is the
acceptance test for this phase.

### Phase 4 — Migrate ambiguous buffers (sized per buffer)

For each buffer flagged ambiguous in Phase 1:

- Decide: frame-upfront, AppendWriter, or per-call-private?
- Refactor accordingly.
- Add one regression test per buffer covering the multi-call /
  multi-phase shape (the test should fail without the refactor).

This is where the bulk of the work lives, but each ticket is small and
independent.

### Phase 5 — Lock the door (~1 hr)

- Rename `InstanceBuffer::raw_buffer()` → `raw_buffer_unchecked()` with
  a doc comment listing the blessed call sites (`set_vertex_buffer` and
  similar). Add a `#[deprecated]` shim if needed for in-flight branches.
- Add a one-paragraph note to CLAUDE.md's wgpu section pointing at this
  doc and at `AppendWriter` as the default.
- Consider a custom `clippy::disallowed_methods` entry that flags
  `queue.write_buffer` outside `TrackedBuffer`'s implementation.

---

## Acceptance Criteria

The bug class is retired when *all* of the following hold:

1. **Inventory.** Every shared GPU buffer in `CompositorResources` is
   classified and documented in the Buffer Inventory section.
2. **Wrapped.** Every shared buffer routes its writes through
   `TrackedBuffer`. Debug-build CI exercises the visual test suite and
   would panic on a regression of any historical overwrite bug.
3. **APIs make the bug unrepresentable.** Append-pattern buffers expose
   only `AppendWriter`; frame-upfront buffers expose only a single
   `prepare_*` entry point. `raw_buffer()` (renamed) is called only from
   a documented allowlist.
4. **Coverage.** One regression test per shared buffer that fails when
   the buffer is written from multiple sites without coordination.
5. **Discoverability.** A future contributor who reaches for
   `queue.write_buffer` finds CLAUDE.md → this doc → `AppendWriter`
   within one search.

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
  treatment. Adjacent bug class, separate doc when we get there.

---

## Buffer Inventory

*To be filled in during Phase 1.*

| Buffer field                  | Writers | Owner module      | Classification     | `raw_buffer` exposed? | Notes |
| ----------------------------- | ------- | ----------------- | ------------------ | --------------------- | ----- |
| `background_buffer`           | TBD     | `compositor.rs`   | TBD                | TBD                   | TBD   |
| `foreground_buffer`           | 1 site, multi-call | `compositor.rs` | append-pattern    | yes                   | currently uses `mask_frame_offset` |
| `styles.gpu_buffer`           | TBD     | `style_buffer.rs` | TBD                | TBD                   | TBD   |
| `materials.gpu_buffer`        | TBD     | `materials.rs`    | TBD                | TBD                   | TBD   |
| `gradients.gpu_buffer`        | TBD     | `gradients.rs`    | TBD                | TBD                   | TBD   |
| `polygons.gpu_buffer`         | TBD     | `polygon_buffer.rs` | TBD              | TBD                   | TBD   |
| `dynamic_uniform_buffer` (material pipeline) | TBD | `pipelines/material.rs` | frame-upfront | n/a (typed entry point) | gold-standard example |
| (extend as found)             |         |                   |                    |                       |       |

---

## See Also

- `docs/SCROLL_RTT_CACHE_BUGS.md` — adjacent bug class around cache
  invalidation, not buffer ownership per se, but similar "we keep
  rediscovering the same shape" energy.
- CLAUDE.md → **wgpu Execution Model** — the existing advisory note this
  doc supersedes.
- `compositor.rs::render_clipped_quads` — the upfront-preparation
  pattern is implemented for backdrop regions; read it before touching
  Phase 3.
