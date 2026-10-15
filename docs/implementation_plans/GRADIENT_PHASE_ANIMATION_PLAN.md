# Gradient Phase Animation

**Status:** not started. Written as a handover after the design fork was
investigated and `ContinuousAnimation::Drift` was chosen for the near-term
need (the Vista/Win7 progress sheen). This plan is the other branch: true
phase animation, where the pattern scrolls inside a fixed box.

**Premise changed (2026-10-14).** Gradient rows now live only while a render
call draws them or a caller pins them (`GradientBuffer` keeps its rows in
`TableRows`, like the polygon table), and identical stop lists share one run of
the stop table. A phase rewritten every frame therefore interns one 64-byte
`GradientRecord` per animated view per frame and frees the previous frame's,
and its stops are not copied again. The unbounded growth described under "Why
it is not a one-line enum arm" and its hazard section is gone, and
`Gradient::phase_px`'s promise holds. A stable slot would now save only a
hash and a 64-byte upload per view per frame: weigh that against Parts 1–2's
blast radius before starting, since the one-line `ContinuousAnimation` arm may
be enough.

## What this buys

One property on the element you already have:

```rust
View::new().style(
    Style::new()
        .inline_gradient(sheen)
        .animate(ContinuousAnimation::GradientPhase(1.0))  // periods/sec
)
```

instead of a clipping parent plus an oversized child whose width and drift
span must both stay in agreement with the parent's size.

Three things `Drift` cannot do at all, and which are the actual argument for
building this:

1. **Fills that are not a translatable layer.** A gradient *border*
   (`Style::border_gradient`), a gradient on text, a gradient on a
   `Shape::Polygon`. There is no child view to slide.
2. **Node count at scale.** Skeleton shimmer across 200 list rows is 200 extra
   quads, 200 clip rects, and 200 oversized fills rasterised mostly offscreen.
   Phase adds no nodes.
3. **Resize correctness without developer arithmetic.** The loop length *is*
   `period_px`; nothing to recompute when the box changes.

`Drift` remains the better fit for marquees of arbitrary content (text, an
image strip), which phase cannot do. They are complements, not rivals.

## Why it is not a one-line enum arm

`ContinuousAnimation` is evaluated by `apply_continuous_animation`
(`src/layout/view_tree_render.rs`, ~line 44), which mutates a `Style` in place
using absolute frame time. Writing `params0[2]` there is trivially easy and
trivially wrong:

`GradientBuffer::add` (`src/backend/gradients.rs`, ~line 878) interns by
content hash into an uncapped `Vec<GradientDefinition>` plus a
`HashMap<hash, id>`. There is no eviction, and **`GradientBuffer::clear()` is
never called by the compositor** — confirmed by grep across `src/compositor/`.
`grow_buffer` doubles capacity and recreates both the GPU buffer and its bind
group.

A gradient whose phase changes every frame therefore hashes differently every
frame, interning a new 256-byte entry per frame per animated view. At 120fps
that is ~8k entries inside a minute, with a buffer reallocation and bind-group
rebuild at every doubling, and it never stops.

### Pre-existing hazard worth fixing regardless

`Gradient::phase_px`'s own doc (`src/backend/gradients.rs`, ~line 552) says to
"animate this for marquee / barber-pole motion without rebuilding stop lists."
**That promise is unbacked today.** An application that follows it — animating
phase by rebuilding its style each frame — leaks through exactly the same path.
Either this plan lands, or that doc paragraph needs a warning. Do not leave it
as it stands.

`apply_opacity_to_gradients` (`src/layout/view_tree_render.rs`, ~line 1148)
already mutates `style.inline_gradient` per frame for fade animations and has
the same latent leak. It is survivable only because a fade runs ~0.3s and then
stops mutating, interning perhaps 20–40 entries and settling. A *continuous*
animation is qualitatively different. Do not read that code as precedent that
per-frame gradient mutation is safe.

## The actual problem to solve

An animated view needs a **stable gradient slot** that is updated in place
across frames, rather than a fresh interned entry per frame.

`MaterialCache` already has the shape to copy: `add_unique(material) -> u32`
alongside `get_or_insert(material) -> u32`, plus `update(id, material) -> bool`
(`src/backend/materials.rs`). Nothing in `src/layout/` currently calls that
pattern — every quad's material and gradient go through content-hash interning
— so there is no existing per-view GPU-slot mechanism to follow. That mechanism
is the substance of this work.

### Where the seam is awkward

- `Quad` (`src/api/quad.rs`, line 60) carries no identity. It is pure paint
  data: `position`, `size`, `style`, `render_layer`, `perspective`.
- `Quad::to_instance(&self, compositor)` (~line 609) resolves the gradient at
  ~line 620 with `compositor.gradients_mut().map(|g| g.add(**gradient_def))`.
  It has a `&Style` and nothing else.
- `ViewTree::generate_instances(&self, compositor)` (`src/layout/view_tree.rs`,
  ~line 2508) is `&self` — immutable — and maps quads straight to instances.
  Any per-view slot table cannot be mutated from there without a signature
  change or interior mutability.
- Node identity across frames exists (`old_key_to_node: HashMap<Cow<str>,
  NodeId>`, ~line 200) and is maintained through keyed reuse and
  `patch_subtree`, but it is keyed on the *view key*, and unkeyed views do not
  appear in it.

## Suggested shape

Three parts. Part 1 is mechanical; part 2 is the design decision; part 3 is
small once 1 and 2 land.

### Part 1 — `GradientBuffer` gains the `MaterialCache` pattern

```rust
impl GradientBuffer {
    /// Reserves a slot that is never returned by `add`'s interning lookup.
    /// For gradients whose contents change per frame, where interning would
    /// grow the buffer without bound.
    pub fn add_unique(&mut self, gradient: GradientDefinition) -> u32;

    /// Overwrites a slot in place. Returns false if `id` is out of range.
    pub fn update(&mut self, id: u32, gradient: GradientDefinition) -> bool;

    /// Releases a slot reserved by `add_unique` for reuse.
    pub fn release(&mut self, id: u32);
}
```

`add_unique` must not insert into `lookup`, or a later `add` of matching
content would hand out the animated slot and inherit its per-frame churn.
`release` needs a free list; without it, a view that stops animating or is
removed strands its slot for the process lifetime — a slower leak, but a leak.

Mirror `MaterialBuffer`'s `dirty` handling so `sync` still uploads only when
something changed.

### Part 2 — deciding who owns the slot

This is the fork the implementer has to resolve; it was not settled.

**Option A — the `ViewTree` owns a `HashMap<NodeId, u32>`.** Allocated when a
node with `GradientPhase` is first laid out, released on removal in the same
place taffy nodes are released. Requires threading the slot to
`Quad::to_instance` (add an `Option<u32>` field to `Quad`, resolved at quad
generation) and making the instance-generation path able to mutate the table.
Correct and general; touches `Quad`'s definition, which is a wide blast radius.

**Option B — the compositor owns a small animated-gradient arena keyed by a
caller-supplied token.** `Style` gains an opaque `gradient_slot: Option<u32>`
that the view layer fills in. Narrower change to `Quad`, but puts GPU resource
identity inside `Style`, which is otherwise pure declaration — check this
against the semantic-placement rule in CLAUDE.md before committing to it.

**Option C — do not allocate per view at all.** Quantise phase to N steps per
period so at most N entries intern per pattern, bounded forever. ~15 lines,
no architecture. Rejected for the general case because a 200px sheen period at
64 steps means ~3px jumps, which reads as judder; but for 8px stripes it is
0.125px steps and indistinguishable from continuous. If the only consumers
turn out to be fine-period patterns, this is honestly sufficient and the rest
of this plan is over-engineering. **Measure before dismissing it.**

### Part 3 — the animation variant

```rust
/// Scrolls a repeating gradient's pattern along its own axis, in pattern
/// periods per second — the marquee/barber-pole motion `Gradient::phase_px`
/// was built for, driven by the frame clock.
///
/// Positive values advance along the gradient's angle. Any rate loops
/// seamlessly: the image is identical every `period_px`.
///
/// Requires a linear gradient with a nonzero `period_px` — the pixel period
/// *is* the loop length. A view whose fill is anything else is left alone.
GradientPhase(f32),
```

with, on `GradientDefinition`:

```rust
/// Scrolls a repeating linear pattern along its axis by `periods` of its own
/// pixel period. A no-op on a gradient with no pattern to scroll.
pub fn advance_phase(&mut self, periods: f32) {
    if self.config[0] != GradientType::Linear as u32 as f32 { return; }
    let period_px = self.params0[1];
    if period_px <= 0.0 { return; }
    // Wrap into one period. The evaluator is called with absolute frame time,
    // so an unwrapped phase grows without bound and loses float precision
    // within minutes of animation.
    self.params0[2] = (self.params0[2] + periods * period_px).rem_euclid(period_px);
}
```

The `rem_euclid` wrap is not optional — `apply_continuous_animation` receives
absolute time, not a delta.

## What needs no work

- **Redraw scheduling.** `ViewTree::continuous_animation_count` /
  `count_continuous_animations` are variant-agnostic; a new variant gets
  continuous frames for free.
- **Invalidation.** `Style::visual_hash` hashes the full gradient contents via
  its `Debug` representation, so a changed phase already invalidates.
- **Interpolation.** `GradientDefinition::lerp` already blends `params0`, so a
  phase carried through `StyleOverride::inline_gradient` interpolates
  correctly. (Both landed in `feat(style): animatable gradient overrides`.)
- **Shaders.** `period_px` / `phase_px` are already consumed by the linear
  gradient sampler. No WGSL changes, so no WebGPU uniformity risk.

## Verification

- Unit: `advance_phase` wraps within one period; is a no-op on radial, conic,
  and zero-period linear; is exactly periodic (`advance_phase(1.0)` returns the
  original `params0[2]`).
- **The test that matters:** drive N frames of a `GradientPhase` view through
  quad generation and assert `GradientBuffer::len()` is constant after the
  first frame. Without this the whole plan is unverified — the leak is the
  reason the work exists, and nothing else catches it.
- A second view sharing the same pattern at a different phase must render at
  its own phase, not the last writer's. This is what rules out the
  "exclude phase from the hash" shortcut.
- Golden: a striped bar at t=0 and t=half-period. Use
  `CompositorTestHarness::dump_animation_frames` for the sequence.

## Consumers waiting on this

- The Vista progress bar's travelling sheen — cut deliberately, documented in
  lumina-ui `docs/completed/VISTA_THEME_PLAN.md`. Will be served by `Drift`
  first; revisit whether it should move to phase once this exists.
- Windows 7 Aero's marquee/indeterminate progress bar. Note this *also* needs
  a widget-level gap closed in lumina-ui: `progress_bar()` takes a `0..1` value
  and has no indeterminate mode. The driver alone is not sufficient there.
- Skeleton shimmer, if it ever wants to run across many rows at once.
