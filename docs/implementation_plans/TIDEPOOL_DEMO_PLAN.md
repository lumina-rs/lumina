# Tidepool — Living-World Capability Probe

> **Status:** NOT STARTED
> **Created:** 2026-07-21
> **Repos touched:** `lumina` only
> **Deliverable:** `examples/applications/tidepool.rs` + two engine
> primitives it forces (Phase A below)
> **Depends on:** nothing to start; `HDR_BLOOM_PLAN.md` for the final
> light-quality slice (B6) only
> **Related:** `PATH_GENERALITY.md` (demand-signal row recorded 2026-07-21 —
> this demo's art direction is *constrained* by the curved-fill gap, by
> design, not worked around)

## Purpose

Every existing demo shows Lumina rendering *interfaces* or *effects*. None
shows it rendering a **living, simulated world** — emergent behavior,
physics, and light composed into one interactive scene. That is the
strongest "compositor, not widget toolkit" statement available, and it is a
**capability probe** in the north-star sense: the point is to force real
gaps into the open, not to ship the least demo that renders.

It probes territory the other demos don't: `music_visualizer` is
time/audio-driven particles; `breakout_game` is game-loop mechanics; the
planned `desktop_shell` covers NodeTransform/DropShadow/period_px/scroll
cache. Tidepool covers **simulation feeding the raw-quad path at scale,
springs as world physics, caustic light as scene lighting, and the additive
light lane**.

## The scene

An underwater tidepool, cursor as participant:

- **A school of fish** — 300 boids (separation/alignment/cohesion +
  obstacle avoidance), each 2–3 composed SDF quads (polygon body, ellipse
  eye) with `.rotate()` facing velocity. They school, scatter around the
  cursor, thread between rocks. A held-still cursor becomes a feeding spot
  the school slowly dares to approach.
- **Kelp** — 5–7 anchored chains of capsule `Line` segments, angles driven
  by `spring_step` toward a current field, deflected by passing fish.
  Physics that visibly converges at any framerate.
- **Water light** — the surface as a liquid-glass band (`ShadowMode::
  Caustic` / `Ripple` surface effect) casting dappled light on the floor;
  click spawns a displacement ripple.
- **Depth** — 3 parallax strata; farthest rocks behind a backdrop-blur haze
  quad (the auto path's backdrop machinery, which the raw-quad route
  supports today).
- **Light lane** — god-rays as rotated additive gradient quads, bubbles as
  small additive ellipses wobbling upward; under `--features hdr`, emitters
  exceed 1.0 and bloom (B6) does the rest.
- **Scenery from the shape catalog used as scenery** — `polygon_rounded`
  rocks, `star` starfish, `arc` shells, `pie_slice` anemones.

**Art direction: deliberately stylized-geometric.** Straight-segment
polygons and capsules, flat-shaded with gradients — a considered look, not
a placeholder. The curved-fill version (smooth silhouettes, morphing
contours) is *recorded demand* in `PATH_GENERALITY.md`, not a workaround
here. When that lands, tidepool is its first showcase.

## Architecture

`app_loop::App` implementation (per CLAUDE.md: no hand-rolled
`ApplicationHandler`), raw-quad rendering:

```
impl App for Tidepool {
    is_animating() -> true                    // time-driven world
    on_event(...)                             // cursor, click, keys
    render(cx: FrameCx) {
        self.sim.step(cx.dt);                 // paced visible dt — freezes
                                              // while hidden, resumes in place
        cx.renderer.frame(clear, cx.time)?    // rebuild quads each frame
            .quads(&self.quads)…present()
    }
}
```

- Simulation state lives in plain structs; **all sim math as pure
  functions** (`fn boid_accel(&BoidView, params) -> Vec2`, `fn
  kelp_targets(...)`) with unit tests in the example file, and
  `test = true` on the `[[example]]` entry so `cargo test --examples` runs
  them. Validate-assumptions-first: the kelp spring test asserts
  convergence stepping at 20/30/60/120/240 fps before any visual work.
- **Zero steady-state allocation:** one `Vec<Quad>` cleared and refilled
  per frame; boid/bubble pools are fixed-size arrays with recycling.
  ~1,000 quads/frame — an order of magnitude under the benchmark's 10k.
- Quads auto-register materials and polygons (`Quad::add_to_compositor`,
  `api/quad.rs:589`); the handful of distinct materials (glass band, rock
  gradient, ray gradient) dedupe by identity, so no manual material
  management in the demo.
- **Layer filters (`Style::filter`) are intentionally absent** — they exist
  only on the clipped/ViewTree path, not the raw-quad auto path. The demo
  needs none; haze is backdrop blur, which the auto path owns. (This also
  means `FILTER_OVER_BACKDROP_PLAN.md` is *not* a dependency.)
- Feature shape: default build is the full demo minus HDR extras; a small
  `#[cfg(feature = "hdr")]` block brightens emitters past 1.0 and sets
  `BloomConfig` (B6). One example, two light levels — no separate binary.

## Phase A — engine primitives the probe forces

The probe already earned its keep in planning: these are real gaps, each
landed as engine work with goldens **before** the demo consumes them.

### A1 — Wire `BlendMode::Additive` end-to-end (currently a dormant enum)

`BlendMode` (`api/style/enums.rs:35`, with a finished `to_blend_state()`
and doc examples) is defined, re-exported, and **consumed by nothing**: no
`Style` field, no `QuadInstance` bit, no pipeline variant, no batch split.
A documented enum with zero wiring is a missing primitive wearing a
capability's name — and additive is the lane every glow, god-ray, and
bloom-emitter composite needs. This is also the first concrete cut of
`POST_PROCESSING_FILTERS_PLAN.md` Phase 3 ("blend modes", not started);
that plan's Phase 3 should be annotated when A1 lands.

Scope (Additive only; Multiply rides free if the mechanism is a batch key,
but is not required — don't gold-plate):

1. `Style.blend_mode: BlendMode` (+ `Quad::blend_mode()` builder).
2. Per-instance routing: a flag bit on `QuadInstance` (flags field —
   per-quad render state affecting batching is exactly what flags are for;
   **not** smuggled into padding elsewhere).
3. SDF pipeline gains an additive-blend variant (same shader module, second
   `RenderPipeline` with `BlendMode::Additive.to_blend_state()`); batching
   splits on blend mode exactly as it splits on layer transitions
   (`PLAIN_RENDER_PATH_SCALING` precedent — mid-batch state change, not a
   new pass).
4. Goldens: additive white-on-gray sums correctly (pixel-sampled),
   additive over text fixture, normal-mode scenes byte-identical before/
   after (the no-regression proof). Blend-space note: additive sums in the
   render format's blend space by construction (`BlendSpace::of_format`);
   document that in the field docs rather than inventing an override.

### A2 — Heightfield water normals on the glass material

The sanctioned mesh-free water: a small height texture drives the glass
material's surface normals per-pixel, so refraction/caustics undulate like
a surface instead of a static pane. Design points, from the 2026-07-21
session:

1. `Material` gains a heightfield reference (texture id + amplitude +
   uv scale) — its **own named fields** in `QuadMaterial`, not padding
   reuse; the struct grows if it grows (140-byte budget applies to
   `QuadInstance`, not materials — `QuadMaterial` is already 480B+ and
   versioned by its own layout asserts, `materials.rs:2792`).
2. Shader: sample the height texture at 3 offsets (unconditional samples,
   uniform control flow), central-difference the normal, feed the existing
   refraction/caustic math. No new pass.
3. Animation route: CPU-written `R8Unorm`/`R16Float` texture, 128²–256²,
   updated per frame through the existing texture upload path — cheap,
   no compute infrastructure invented. The demo animates 3–4 summed
   directional sine octaves CPU-side (pure function, unit-tested).
4. Silhouette undulation (perturbing the SDF distance by sampled height
   within quad padding) is **explicitly deferred** — normals-only covers
   the shallow-angle water read; the silhouette variant is a named
   follow-up if the horizon line ever matters.
5. Goldens: flat heightfield ≡ current glass output (byte-identical —
   the no-regression proof); sine heightfield over a checkerboard +
   text fixture showing displaced refraction.

### A3 — Bloom (external dependency, not built here)

`HDR_BLOOM_PLAN.md`, already written. Tidepool B6 is blocked on it; B1–B5
are not.

## Phase B — the demo

Each slice is a commit; the example runs and is MCP-verified at every
slice boundary (launch → `list_elements`/screenshot → interact →
screenshot; 2–3 screenshots per slice, not per tweak).

- [ ] **B1 — Scaffold + world.** `App` impl, sim clock, parallax strata,
  floor, rocks/shells/starfish from the shape catalog, haze quad. Static
  but composed; capture and inspect.
- [ ] **B2 — Boids.** Pure-function flock math + unit tests (bounded
  accel, neighbor radius, obstacle repulsion), then rendering with
  velocity-aligned rotation. Cursor-flee + feeding-spot behavior.
- [ ] **B3 — Kelp.** Spring-chain segments, current field, fish
  deflection. The 20–240 fps convergence unit test lands *first*.
- [ ] **B4 — Water light.** Caustic glass band + heightfield normals (A2),
  click ripples via the displacement/ripple effect.
- [ ] **B5 — Light lane.** God-rays + bubbles on the additive lane (A1).
- [ ] **B6 — HDR/bloom variant.** `#[cfg(feature = "hdr")]`: >1.0
  emitters + `BloomConfig`; verify with `capture_example.sh` under
  `--features hdr`. *Blocked on `HDR_BLOOM_PLAN.md`; ship B1–B5 without
  waiting.*
- [ ] **B7 — Polish pass.** Timing/palette tuning against the aesthetics
  bar ("roughly right is felt as wrong"), README entry, doc comment
  header with controls, final MCP verification sweep.

## Performance envelope

~1,000 quads (300 boids × ~2.5, ~120 kelp segments, ~80 bubbles/rays,
~40 scenery), one instanced draw per blend-mode batch, sim cost
O(n·neighbors) with a coarse grid if the naive n² pass exceeds ~0.5 ms at
300 boids — measure first, grid only on evidence. No steady-state
allocation. This is comfortably inside the 4 ms/60 Hz architecture budget;
the demo must stay smooth on the benchmark baseline hardware, and B7
includes a `--release` frame-time sanity check.

## Non-goals

- **Curved silhouettes / morphing contours** — recorded in
  `PATH_GENERALITY.md`; the geometric art direction is the design.
- **Mesh/per-vertex deformation** — A2's heightfield is the sanctioned
  route; cloth-class deformation stays out of scope engine-wide.
- **Audio** — `music_visualizer` owns audio-reactivity.
- **WASM target for this example** — native showcase first (`AppLoop` is
  native-only); a web build is a follow-up decision, not a silent promise.
- **Screenshot-parity with any reference** — there is no reference; the
  bar is that every capability shown is a real, reusable primitive.
