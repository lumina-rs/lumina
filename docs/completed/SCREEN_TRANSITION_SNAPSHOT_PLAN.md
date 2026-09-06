# RTT-Backed Screen-Transition Snapshots

**Status:** COMPLETE — Phases 1–3 landed. One optimization deliberately left open, in Remaining
work below.
**Worktree:** `<workspace>/lumina-screen-transition-rtt`, branch `screen-transition-rtt`.
Verification worktree `<workspace>/lumina-ui-screen-transition-rtt` (branch
`screen-transition-rtt-verify`) carries a `.cargo/config.toml` `paths` override onto the lumina
worktree; the shared `<workspace>/lumina-ui` checkout is untouched.

## Problem

A `ScreenTransition` owns two whole `ViewTree`s and composites both over the live main tree
every frame. Each frame regenerates each screen's scene from scratch
(`generate_clipped_scene_uncached`) and re-rasterizes it. Under a theme whose surfaces carry
backdrop blur that is three full renders of a blurred UI per frame, and the animation drops
below 60 fps.

Measured on the real `widgets_demo` scene driven to mid-slide, 20 renders each, release,
1024×720 headless (`lumina-ui/tests/bench_transition.rs`; absolute values include a readback a
windowed frame does not pay — the ratios are the signal):

| case | ms/frame | vs settled |
|---|---|---|
| Frosted settled | 3.12 | — |
| Frosted mid-flight | 5.52 | 1.77× |
| Glass settled | 6.93 | — |
| Glass mid-flight | 20.53 | **2.96×** |
| CPU scene walk, both screen trees | 0.275 | — |

Glass mid-flight costs almost exactly three settled renders. The CPU walk is 1.3% of the
mid-flight frame, so tree traversal is not the cost — GPU work proportional to the number of
full UI renders is.

Backdrop blur is the driver. A filter layer's cache key
(`src/compositor/clip_planning.rs:297`) is deliberately translation-invariant, so a sliding
filtered subtree reuses its blur. A backdrop region cannot: it samples the scene *beneath its
own position*, and that position moves every frame of the slide.

**Target:** Glass mid-flight at or near the settled 6.93 ms.

## The fix

Render each screen once into a pooled render target when the transition is installed, then
composite that texture with the screen's `LayerTransform` each frame. A screen's content is
static for the ~250 ms it exists — the same assumption the presence-ghost and shared-element
freezes already make, and here it is close to a theorem rather than an approximation (see
decision 4).

## Master invariant

A frame composited from snapshots must be indistinguishable from the same frame rendered
live, **except** for the three semantic changes named in decisions 1–3, each of which is a
deliberate correction rather than an accepted loss. Every phase adds tests that enforce this.
Web (`wasm32-unknown-unknown`) stays first-class.

## What a screen's backdrop blurs today — the crux

The clipped path renders every phase into one accumulating texture. `scene_view` *is*
`clipped_scene_target` (`compositor.rs:4567`); the screen phases render into it with
`LoadOp::Load` after the main phase (`compositor.rs:5666`); and a stratum's backdrop sub-pass
samples that same accumulating texture (`compositor.rs:8010`, `backdrop_subpass.rs:294`).

So today a frosted surface inside a sliding screen blurs **everything drawn beneath it in the
final composite** — the live main tree, plus the other screen. Rendering a screen alone into
its own target cannot reproduce that: its backdrop can only blur screen-local content.

This is the one real design question, and the answer is that the current behaviour was never
desirable. lumina-ui reached the same conclusion independently yesterday from the visual side
(`lumina-ui@8dd0a37`, "screens paint their own backing"): a screen you can see through
double-exposes the two screens behind it, so every demo screen now paints the theme background,
and under Glass carries its own copy of the wallpaper so its surfaces have something local to
blur. Blur-through-to-the-live-tree and see-through-to-the-live-tree were the same bug wearing
two faces.

## Architecture decisions

Locked in; everything below cascades from these.

1. **A screen in a transition is an isolated layer.** Its backdrop regions sample only that
   screen's own content. This is what CSS containment does for a composited layer, it is what
   the demo already requires of itself, and it is the only version that is cacheable at all —
   a blur that samples the moving live scene is per-frame by construction. Documented on
   `ScreenTransition` as the compositing contract, not as an implementation detail: *a screen
   composites as if it were alone on the display, then the result is transformed.*

2. **Opacity becomes group opacity.** `LayerTransform::apply_quad` multiplies each quad's alpha
   individually, so two overlapping translucent elements in the `Slide` style's dimmed beneath
   screen darken twice. A snapshot flattens first and applies opacity once to the finished
   image — the CSS `opacity` semantic, and what "a screen fading out" should mean. Goldens
   carrying the default `dim: 0.08` will move slightly; each such move gets inspected and
   re-baselined, not tolerance-widened.

3. **Scale resamples instead of re-rasterizing.** Compositing a texture under the parallax
   scale samples it rather than re-evaluating SDFs and re-shaping glyphs at the new size. At
   the default parallax this is sub-pixel over ~250 ms, and it is strictly *better* for text:
   `render_quads_and_text_to_texture` already documents this exact tradeoff for scaled view
   trees ("rendered at 100% scale here and composited with the transform applied — avoiding
   font-atlas churn during scale animations"). A `Custom` style with a large scale range is
   where this would show; it is named in the docs and left to the caller.

4. **Staticness is a property, not a hope.** Nothing ticks a screen tree's own animations —
   `update_screen_transition` advances only the shared spring. The per-frame-varying inputs to
   a screen's render are exactly three:
   - the `time` uniform reaching continuous/time-driven materials, ripples and reveals;
   - `InteractionContext`, which the transient screens never receive events for;
   - the SVG resolve pass writing textures into their styles.

   So eligibility is a small, non-arbitrary rule: **a screen is ineligible iff its content
   depends on `time`**, which is exactly `ViewTree::has_continuous_animations()`. The scroll
   cache's `should_bypass_content_caches` also folds in `has_active_ripples_or_reveals()`, but
   that predicate lives on `InteractionContext` (`interaction_state.rs:577`) — a ripple is
   started by a pointer event, and the transient screens receive none, so a ripple inside a
   screen is structurally impossible rather than merely unlikely. An ineligible screen stays on
   the live path; the other may still snapshot. The interaction-state assumption gets a test
   rather than a comment.

5. **Validity is a level check, never an edge.** This is the lesson the scroll content-layer
   cache had to learn twice (`docs/completed/SCROLL_CONTENT_LAYER_CACHE_PLAN.md`, decision 1).
   A snapshot is valid for a frame iff its recorded `(viewport physical size, scale factor,
   screen tree identity, svg-resolve epoch, suppression epoch)` all match this frame's. Nothing
   about progress enters the key — interactive transitions scrub backwards and may settle at 0,
   and a snapshot must not care.

6. **Capture on the renderer side, after the SVG resolve pass.** `Renderer::resolve_svg_images`
   (`renderer.rs:1975`) rasterizes `svg_image` sources at their laid-out size and writes
   textures into both screen trees' styles; it runs after layout, in the renderer. A snapshot
   taken during the layout pass holds unresolved icons. `apply_svg_textures` already returns
   whether it changed anything (`view_tree_render.rs:342`) — that boolean is the svg-resolve
   epoch bump, so a steady-state frame re-applying cached textures costs nothing.

7. **The screen trees stay live.** They are the source for `refresh_screen_morph_fragments`
   (per-tick re-freeze of animated endpoints) and `rebind_screen_morph_fragments` (retake after
   a resolve), both of which read the screen trees' scene caches. Snapshots change where a
   screen's *pixels* come from; they do not let the trees be dropped. Capture happens with each
   endpoint's `suppression_transform()` already applied, so a hero does not double-draw beneath
   its flying morph — and a `rebind` bumps the suppression epoch, invalidating the snapshot.

8. **Reuse the existing offscreen machinery; add no new pipeline.** Three pieces already exist
   and compose into this feature:
   - `CompositorResources::view_tree_targets` — the pooled RTT the fade-composite path uses.
   - `BlitPipeline::encode_positioned` (`compositor.rs:10192`) — source rect, dest rect,
     opacity, corner radii, `source_premultiplied: true`. That is decisions 2 and 3's composite
     in one call, and the premultiplied flag is the one the scroll cache's Slice 4.1 had to
     discover the hard way.
   - `render_scroll_container_content` — the full-fidelity dispatcher that renders a set of
     clipped groups into an offscreen target with per-pass `viewport_offset` uniforms, handling
     stencil groups, alpha masks, backdrop strata and vibrant text.

   The screen-snapshot pass is that third one with a full-screen viewport and the screen's own
   group set. `render_quads_and_text_to_texture` is the flat-path analog but takes flat quads
   and would lose overflow clipping — the demo screens contain a scroll view, so the clipped
   variant is the one that matters and the flat path snapshots via the same helper only once it
   can carry groups.

9. **Never capture what is never composited.** `ScreenTransitionStyle::None` begins already
   `Completed`; a role whose interpolated opacity is below the existing `0.001` cutoff
   contributes nothing; reduced motion resolves on the first tick. All three skip capture
   entirely rather than capturing and discarding.

10. **Headless captures identically.** `HeadlessContext` mirrors the renderer's call sites
    (`headless.rs:1152`); the capture is a compositor-level helper both call, so there is one
    implementation and the goldens cannot diverge from the windowed renderer.

## Slices

Each slice is one commit; the full suite passes after every slice. Record the golden baseline
before slice 1 — any change in the failure count after a slice is a signal.

### Phase 1 — Isolation, re-rendered every frame

Isolation cannot be landed "on the live path": a screen-local blur source *is* an offscreen
target, so Phase 1 already builds the offscreen render and the composite. What it deliberately
does **not** build is the cache — each screen re-renders into its target every frame. Cost stays
where it is (three renders), and the whole golden diff is attributable to the two semantic
changes rather than tangled with validity logic.

- [x] **Slice 1.1** — Render a screen into its own target and composite it. Landed as planned;
      `render_scroll_container_content` became `render_groups_to_layer_target`, taking a group
      predicate. Three things the plan had not anticipated:

      **Text needed a routing tag.** Screen text is now in the screen's own coordinates, so its
      `z_index` no longer lands in the 500–900 band the compositor routed screen text by — it
      fell back into the main phase and vanished under the screens. `PositionedText`/`QueuedText`
      gained `screen_layer`, the sibling of `isolated_layer`, and the partition keys on it.
      `in_screen_transition_band` is gone; the z-band arithmetic it fed was dead once routing
      became a tag.

      **The blit bind-group cache aliases.** Allocating each screen's target inside the loop let
      the first drop and the second land on the same heap address, so both screens composited
      the first's pixels. All targets are now allocated before any renders and outlive the loop,
      and the cache is cleared once. The hazard is the one in the project memory and the scroll
      plan's Risks; it reproduced exactly.

      **The composite snaps to whole physical pixels.** A slide offset is a spring value, so a
      fractional destination resamples the texture and softens every glyph the SDF pipeline had
      just rasterized sharply. Snapping costs ≤0.5 px of position — invisible at ~28 px/frame —
      and makes an unscaled screen an exact 1:1 texel copy. Same tradeoff and reason as the
      scroll cache's decision 7.

      Goldens: `screen_transition_midflight` and `screen_transition_hero_midflight` re-baselined
      (the beneath screen's dim becomes group opacity; the parallax scale resamples), and
      lumina's own `shared_element_push` / `shared_element_live_push` animations, whose whole
      diff was a single 1 px column at the screen seam. Every frame inspected. No other golden
      in either repo moved.
- [x] **Slice 1.2** — Eligibility (decision 4). `ScreenLayerRenderData::content_is_static` is
      `!ViewTree::has_continuous_animations()` — a rotation, pulse or breathe advances with the
      clock rather than with a tree rebuild, and is the one thing reuse would freeze. It reaches
      the compositor as `ScreenComposite::cacheable`.

      **Eligibility gates reuse, not isolation.** An animated screen still renders into a target
      of its own and simply re-renders into it every frame. Isolation is *how a screen
      composites*, not an optimization on top, and the two screens must not composite by
      different rules — a frosted surface cannot blur screen-local content on one screen and the
      live tree on the other. The cost is a per-frame target allocation for that screen, which is
      what Phase 1 paid for both.

      An ineligible screen is never stored, and any existing entry for its layer is dropped, so a
      screen that becomes animated mid-flight cannot fall back on what it looked like before.
      Tested at the collector (`a_screen_with_a_continuous_animation_reports_non_static_content`,
      which also pins the mixed case — one animated screen must not cost the other its reuse) and
      at the cache (`removing_a_layer_drops_only_that_layer`).

### Phase 2 — Capture once

Turn Phase 1's per-frame render into a cached one. No semantic change here at all, which makes
the master invariant exact.

- [x] **Slice 2.1** — `ScreenSnapshot` and its validity key (decision 5). `ScreenTransition`
      carries a process-unique `id` and a `content_generation` that the SVG resolve pass bumps —
      the only thing that mutates a screen mid-flight, since `Relayout` endpoints clone a scratch
      tree (`clone_structural`) rather than re-laying out the screen in place. The key is
      `(id, generation, physical size)`; resize and DPI fold together because both reach a screen
      only by changing how large it renders. Nine unit tests, GPU-free — the cache is generic
      over its payload precisely so the validity model is testable, since a `ViewTreeTarget`
      cannot be built without a device. The suppression bump the plan asked for turned out to be
      unnecessary: `match_screen_shared_elements` sets `suppression_transform()` during the
      layout pass, strictly before the renderer captures anything.
- [x] **Slice 2.2** — Serve the composite from the cached target. Fresh and cached screens share
      one `composite_screen`, so a served frame cannot drift from the frame that captured it.
      **Master invariant test** (`cached_screen_frame_matches_a_freshly_rendered_one`): one
      harness renders at progress(3), advances a tick, and serves from cache; a second ticks
      straight to progress(4) with a different transition id, so nothing it does can hit a cache.
      Byte-identical, with instrumentation used once to confirm both layers really did serve from
      cache rather than the test passing trivially. Every golden stayed pixel-identical, as
      Phase 2 requires.

      **Found and fixed inline:** the per-frame backdrop region budget counted regions belonging
      to screens that serve from cache and never blur, so an over-budget frame could truncate a
      live main-tree blur in favour of a reserved-but-unused one — a bug Phase 1 could not have,
      since every screen rendered. The cache decision is now taken once, before the budget, and
      the render loop looks it up rather than re-deriving it, which also removes any chance of
      the two disagreeing.

### Phase 3 — Close the loop

- [x] **Slice 3.2** — Target lifetime. Landed with 2.2 rather than as its own slice, because the
      release path is three lines and leaving it for later is how the scroll cache's leak
      happened: the cache empties on the first frame with no screen transition, dropping both
      viewport-sized textures, and reports whether it dropped anything so the address-keyed blit
      bind-group cache is invalidated exactly then and not every frame.
- [x] **Slice 3.3** — Benchmark and results, above.
- [x] **Slice 3.1** — Shared-element endpoints under `Relayout`. Reduced to a test, and now
      asserted rather than argued: `a_relayout_hero_does_not_mutate_the_screen_it_flew_from`
      matches two tagged `Relayout` heroes, ticks the morph five times, and requires the screens'
      untransformed quads to be unchanged. `Relayout` reflows a scratch clone
      (`View::clone_structural`), so the screen it was cloned from stays static and its image
      stays valid. The test carries its own anti-vacuity guard — heroes are suppressed in their
      screens while the morph flies, so the screens need ordinary content or there would be
      nothing left to compare; the first version of the test tripped that guard.

### Remaining work

Not a correctness gap, but named so nobody has to rediscover it.

- **The scene walk and text accumulation still run for cached screens.** They are the bulk of the
  remaining ~0.3–0.5× of a settled frame, and pure waste on a hit. Cutting them means the
  renderer asking the compositor whether the snapshot is valid *before* walking the screen trees,
  which inverts the current one-way flow (layout produces, compositor consumes). Worth doing, and
  worth designing rather than bolting on — a wrong answer there shows up as a screen that renders
  nothing.

## Testing strategy

- **Frame-sequence unit tests before any GPU work** (project convention: validate the
  assumption with a unit test first). Validity transitions are pure logic and belong in a test
  that runs in milliseconds.
- **Master invariant test** (Slice 2.2): cache-served vs cache-off, exact.
- **The isolation invariant is an assertion, not a picture**
  (`screen_transition_blur_cannot_reach_the_tree_beneath`). Two opaque screens, each with a
  backdrop-blurred bar, rendered over two completely different main trees: the pixels the
  screens cover must be byte-identical. Verified to fail on the pre-Slice-1.1 path with 56
  bleed-through pixels. The test also asserts the two main trees *do* differ where nothing
  covers them, so it cannot pass by comparing two identical images.
- **Existing goldens are the Phase 1 evidence.** `lumina-ui/tests/screen_transition_golden.rs`
  (mid-flight plain, and tagged plates flying as a hero carrying SVG icons) and
  `shared_transition_golden.rs` (mid-flight and settled morphs) are the regression guard for
  icons and heroes surviving the band. Phase 2 must not move them at all; Phase 1 moves them
  only where decisions 1–2 say it should, and each such move is inspected before commit.
- **Full suites:** `cargo test --features testing` in lumina-ui (1047 unit + 138 goldens),
  `cargo test --lib` in lumina (~3890), plus `cargo test --test wgsl_web_validation -- --ignored`
  if any `.wgsl` changes.

## Results

Absolute milliseconds are only comparable within a single run on an idle machine — a loaded
one moved the *settled* Frosted case, which contains no transition at all, between 3.1 and 10.8
ms. The mid-flight-to-settled **ratio** taken in the same run is the stable figure and the one
to quote.

| case | before | after Phase 1 | after Phase 2 | target |
|---|---|---|---|---|
| Glass, mid-flight ÷ settled | 2.96× | 2.85–2.94× | **1.32–1.51×** | ≈ 1× |
| Frosted, mid-flight ÷ settled | 1.77× | _noisy_ | **1.47–1.49×** | ≈ 1× |

Phase 1 leaving the ratio where it was was the expected result, not a disappointment: it still
rendered both screens every frame and allocated two viewport-sized targets on top of that.

Phase 2 takes Glass from three full renders of a blurred UI per frame to roughly one and a
third. The CPU scene walk reading 0.260 ms in the Phase 2 runs — the same figure as the original
baseline, to three digits — is the check that the machine was comparable; the runs where it read
1.07 ms were discarded.

**What the remaining ~0.3–0.5× is.** A cached screen no longer *renders*, but the frame still
walks both screen trees (0.26 ms), accumulates their text into the shared instance buffers, and
runs two viewport-sized composite blits. The walk and the accumulation are pure waste on a cache
hit and are the obvious next cut — see remaining work.

## Risks / notes for anyone picking this up

- **The semantic change and the cache land in separate phases, deliberately.** Phase 1 pays the
  full render cost on purpose. Fusing it with Phase 2 to "save a step" makes every golden diff
  ambiguous between "the cache is wrong" and "the semantics moved" — the two most expensive
  hours on this branch.
- **`source_premultiplied: true`.** An RTT rendered over a transparent clear holds
  premultiplied alpha. Blitting it as straight alpha squares the alpha on every AA fringe and
  reads as "translucent content looks slightly dark". The scroll cache shipped that bug and had
  to re-capture a baseline that had recorded it.
- **Bind groups are owned beside their resource, never cached by texture-view address.** Pool
  targets are recycled; a bind group keyed on `&view as *const _` goes stale silently (project
  memory, and CLAUDE.md's GPU-buffer-ownership invariant).
- **The deferred-write clobber.** Per-pass uniforms via dynamic offsets already exist for SDF
  and all three text pipelines (scroll cache slices 2.1–2.2). Do not reintroduce a shared
  `queue.write_buffer` for the snapshot pass's `viewport_offset` — writes are immediate, passes
  are deferred, and the symptom appears as a text-positioning bug far from the cause.
- **Interactive transitions scrub backwards.** Nothing in the validity key may reference
  progress, direction, or monotonicity. The scrub-to-zero test in Slice 2.1 is what keeps this
  honest.
- **The eligibility rule is a real limitation.** A screen containing a spinner or a shimmering
  placeholder stays on the live path and keeps the old cost. That is the correct tradeoff for
  now — freezing a spinner for 250 ms is a visible defect, and the demo's screens are static.
  If a future screen needs both, the answer is a partial snapshot (static subtree cached,
  animated subtree live), which is a larger feature and explicitly out of scope here.
