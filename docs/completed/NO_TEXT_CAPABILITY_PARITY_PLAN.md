# No-text capability parity (`embedded-minimal`, part 2)

**Status:** COMPLETE on branch `no-text-parity` (2026-07-16). All five phases
implemented; Phase 4 decided as "all three items" (2026-07-16). Both feature
configurations build warning-free and the CI feature-matrix runs the no-text
lib tests with `-D warnings`.

**Found along the way:** the Phase 1 parity fixture exposed a real
frame-lifecycle bug affecting text builds too — `render_clipped_quads`
cleared the material/style registries *after* `prepare_fade_composites` had
recorded deferred RTT passes referencing those slots (immediate buffer
writes vs deferred passes), so fading subtrees rendered with whichever style
landed in their slot. Fixed via `Compositor::prepare_frame_resources()`
(idempotent per-frame begin at the first registering call); three presence
golden baselines had baked in the clobbered colors and were regenerated.
A suspected sibling in the `render_with_auto_backdrop` + RTT-tree ordering
was investigated (2026-07-16) and cleared: the SDF and text pipelines'
uniform-slot cursors deliberately wrap without resetting (their docs name
this exact scenario), RTT quad/text instances go to single-writer append
buffers with no post-recording writer in the frame, and the auto-backdrop
flow never clears the style/material registries — the fade bug's mechanism
was specific to `render_clipped_quads`. All RTT goldens (z-interleaving,
mixed trees, opacity) pass.
**Follows:** `docs/completed/NO_TEXT_BUILD_SUPPORT_PLAN.md` (the no-text build
compiles and is CI-gated as of branch `no-text-build`)
**Blocks:** Nothing. Every phase here is independent of ongoing feature work.

## Why this plan exists

Making the no-text build compile surfaced what that build actually *is*, and
it is not what `Cargo.toml` advertises. The `text` feature description says
text-less builds target "embedded-minimal builds with **pre-rendered text
assets**" — a user who renders their text as image quads but still wants
everything else. What that user gets today:

- **The `Renderer`'s entire ViewTree pipeline is compiled out.** All six
  view-tree entry points (`view_tree`, `animated_view_tree`,
  `animated_clipped_view_tree`, `add_view_tree`, `add_animated_view_tree`,
  `layout_view_tree`) are `#[cfg(feature = "text")]`, and the frame dispatch
  has a `#[cfg(not(feature = "text"))]` branch that always routes raw quads
  through `render_with_auto_backdrop` (`backend/renderer.rs:3341` and
  `:3406`). No layout-driven scenes, no `Overflow::Hidden`, no scroll
  containers, no overlays, no fades, no screen transitions.
- **The Compositor level is ready.** `render_clipped_quads` and its
  `ClippedTextPlan` machinery work without text (part 1's fix), so all the
  quad-side clipped-path capability exists — the Renderer just never calls it.
- **The layout side is already feature-clean.** `SceneOutput`, `FadeLayer`,
  `PositionedText`, and the whole scene walk have essentially no text gates
  (2 in `screen_transition.rs`, none in `view_tree*.rs` / `types.rs`), and
  `TextMeasurer` is an ungated trait explicitly designed for user-provided
  metrics. The gate lives almost entirely in `backend/renderer.rs` (48 text
  cfgs) at the point where scenes meet the compositor.
- **The no-text *test* target does not compile** — 58 errors, all unit tests
  calling text-gated APIs (`queued_text_count`, `queue_positioned_text`,
  `ContentSelector`, …) without gates. The CI gate added in part 1 checks the
  lib only, so this can still rot.
- **~41 warnings** remain in the no-text lib build. They are the shadow of
  the gaps above: "never constructed" items whose only wiring runs through
  the text-gated path (feedback targets, `RenderBatch::TextureQuad`,
  `sync_foreign_viewports`, plan selectors, pool methods), plus genuinely
  text-only machinery that simply lacks a gate (`z_band::compute_cuts`,
  text-pipeline uniforms), plus unused variables in shared functions whose
  text arm is gated.

The gate is in the wrong place: it keys on *the feature that rasterizes
glyphs* when it should key on *the presence of text items in the scene*. A
scene with zero text needs nothing from cosmic-text.

## The approach (decided 2026-07-14)

**The ViewTree pipeline works without text.** Scenes generate as today; text
items are dropped at the rasterization boundary (they cannot be drawn
without a glyph pipeline); everything quad-side — clipping, scroll caching,
overlays, fades, screen transitions — renders identically. This matches the
advertised purpose and the "capability parity" bar: a compositor primitive
that exists only when an unrelated feature is on is a special-cased hack.
The alternative — declaring embedded-minimal immediate-mode-only — was
considered and rejected: it would make the "pre-rendered text assets" story
a fiction, since that user could not lay out, clip, or scroll anything
without driving the Compositor by hand.

## Phase 1 — ViewTree rendering without text

All in `backend/renderer.rs`. The pattern throughout: ungate the function,
gate the text statements inside it.

1. Ungate the six view-tree builder APIs and the `clipped_groups` frame
   state. Inside them, the ~11 `queue_positioned_text` /
   `queued_text_count` call sites become `#[cfg(feature = "text")]`; in the
   no-text configuration, `scene.text` is dropped with a one-time
   `tracing::debug!` (silent vanishing text is a support ticket; a debug line
   is an answer).
2. Ungate the clipped dispatch branch (`renderer.rs:3341`) so no-text builds
   reach `render_clipped_quads`. Delete the
   `#[cfg(not(feature = "text"))]` always-auto-backdrop fallback block —
   with the dispatch ungated it is dead, and leaving it would silently
   shadow the clipped path.
3. `sync_foreign_viewports` and the `Frame` fields `used_view_tree` /
   `used_add_view_tree` come back to life for free (their only readers are
   the paths ungated above); their part-1 warnings disappear without new
   gates.
4. Layout of `Text` views without a measurer: `compute_layout_with_text`
   already takes the ungated `TextMeasurer` trait. Verify (unit test) that a
   tree containing `Text` views lays out deterministically with a
   user-provided measurer in a no-text build, and document that as *the*
   embedded pattern: measure with your pre-rendered metrics, render your own
   quads.
5. Screen transitions: `collect_screen_transition_clipped` is one of the two
   text gates in `layout/`. Ungate it the same way (text collection inside
   it gated), or transitions won't route in no-text scenes.

Validation: a new no-text golden/behavioral test is impossible (no text to
compare), but quad-only fixtures are exactly what `testing` provides — add a
no-text harness test that renders a clipped scene (scroll container +
overlay + fade) and asserts quad output. Per the render-fixture lesson from
part 1's history: also assert the *text-enabled* build produces identical
quad output for the same tree, pinning that the ungating changed routing for
no-text only.

## Phase 2 — fade layers without text

`prepare_fade_composites` is text-gated only because
`render_quads_and_text_to_texture` (`compositor.rs:9676`) rasterizes the
captured `FadeLayer.text`.

1. Split it: the quad pass ungated, the text pass `#[cfg(feature = "text")]`
   inside. Ungate `prepare_fade_composites` and `draw_fade_composites` and
   their two call sites.
2. Remove the part-1 `debug_assert!(fade_composites.is_empty())` in
   `render_clipped_quads` — its invariant ("no composites can exist without
   text") is exactly what this phase makes false.
3. The `ViewTreeTargetPool` methods (`acquire`, `fits`, …) and
   `content_layer.viewport` warnings disappear as their callers come alive.

## Phase 3 — the no-text test target compiles and runs in CI

58 errors, all mechanical: unit tests exercising text-gated APIs. Gate each
test fn (or whole test module where every test is text-bound) with
`#[cfg(feature = "text")]`. Where a test is *mostly* quad-side with an
incidental text assertion, prefer gating the assertion and keeping the test
— no-text coverage is the point. After Phases 1–2, add:

```yaml
- run: cargo test --no-default-features --features testing --lib
```

to the CI `feature-matrix` job. This is the gate that actually prevents
behavioral rot; the part-1 `cargo check` gate only prevents compile rot.

## Phase 4 — optional capability parity (needs a per-item call)

Each item is real capability a no-text user currently cannot reach; each has
a genuine cost. Decide per item; none block Phases 1–3.

| Item | What's missing | Rough cost |
|---|---|---|
| Feedback trails | `render/feedback`'s quad fn + the executor feedback path are text-coupled; quad-only trails are coherent | Ungate module, split executor path; ~60–100 lines |
| RTT composite z-interleave | `SortedRenderData::from_quads` never emits `RenderBatch::TextureQuad`, so `render_to_view_with_rtt` output can't sort among quads in no-text non-clipped renders (it still composites via the auto-backdrop args) | Teach `from_quads` texture-quad injection + executor arm; ~80–120 lines |
| Plan selectors (`ZBelow`, `BatchRange`, …) | Backdrop z-splitting plans only built on the text path | Comes along with the two above or stays gated |

If an item is declined, its machinery gets an explicit
`#[cfg(feature = "text")]` in Phase 5 instead — either way the warning goes.

## Phase 5 — zero warnings, then ratchet CI

Only after Phases 1–4 have decided which machinery is genuinely text-only:

1. Gate the true tier-A noise: `z_band::compute_cuts` (+ its tests),
   `begin_frame_uniforms` on the text pipelines, `SCREEN_LAYER_Z_EPSILON`,
   `RenderBatch` text-only accessors — whatever Phases 1–4 didn't ungate.
2. Unused variables in shared functions whose text arm is gated: restructure
   where cheap, `#[cfg_attr(not(feature = "text"), allow(unused_variables))]`
   with a comment where not.
3. Flip the CI no-text steps to deny warnings:

```yaml
- run: cargo check --no-default-features --features testing
  env: { RUSTFLAGS: "-D warnings" }
```

Do not do this phase first: gating an item and then ungating it in Phase 4
is churn, and `allow` attributes added early hide exactly the signals
Phases 1–4 navigate by.

## Validation (end state)

```bash
# Everything from part 1 stays green:
cargo check --no-default-features --features "testing"      # now with -D warnings
cargo check --target wasm32-unknown-unknown --features "testing"
cargo hack check --each-feature --no-dev-deps
cargo test --features "testing" --lib
cargo test --features "testing dev-tools a11y" --lib

# New:
cargo test --no-default-features --features "testing" --lib
# + the Phase 1 quad-parity fixture in both feature configurations
```

Golden suite: identical pass/fail sets before and after every phase (the 28
pre-existing failures on main are tracked separately and must not move).

## Scope boundaries

**Out of scope**
- The 5 `expect()`/`unwrap()`-on-`Option` clippy errors on main (No Panics
  violations; separate small fix, no feature interaction).
- The 28 pre-existing golden failures on main (separate investigation).
- Actual glyph rendering on embedded targets (SDF atlas preloading, baked
  fonts) — a different feature, not a gating fix.
- Vibrant text, emissive text, any text-visual work.

**Risks**
- Phase 1 touches the frame dispatch — the highest-traffic path in the
  crate. The quad-parity fixture and the golden suite are the guardrails;
  land it as its own commit with both run before and after.
- `#[cfg]` churn in `renderer.rs` (48 gates today) can drift toward
  unreadable. Where a function body needs more than ~3 text islands, extract
  the text side into a gated helper (the `ClippedTextPlan` pattern from
  part 1) instead of speckling.

---

*Part 1 made the no-text build honest about compiling. This part makes it
honest about what it's for.*
