# Lumina Health Analysis

**Status:** Analysis / findings. Snapshot of the tree as of the date below.
**Date:** 2026-07-20
**Commit:** `main` at 61b9fc2
**Scope:** General health sweep — latent correctness risks, costly duplication, API
ergonomics, per-frame performance structure, module hygiene, test-coverage gaps.
Not a feature wishlist and not a style pass. Every finding carries file:line
evidence, a quantified benefit, and a verification that was actually performed.

---

## Baseline facts (measured today)

- `cargo test --features testing --lib` → **3704 passed, 0 failed, 15 ignored**.
- All five feature configs compile clean: `default`, `--no-default-features`,
  no-text (`desktop,a11y,default-fonts`), `testing`, and target
  `wasm32-unknown-unknown`.
- `cargo clippy --all-targets --features testing` → **4 trivial warnings**:
  unused import (`tests/visual/grid.rs:9`), manual `is_multiple_of`
  (`tests/visual/gradients.rs:681`), loop-index (`tests/visual/text_outline.rs:365`),
  `clone_on_copy` in a test (`src/compositor/config.rs:1235`). All in test code.
- The `deny(unwrap_used/expect_used/panic)` lint in `src/lib.rs:25-27` genuinely
  holds — including in wasm-only and feature-gated code clippy doesn't normally
  compile.

This is an unusually healthy codebase. The findings below are the residue, not
the norm.

### Excluded as covered by existing plans

- ~50-example winit harness photocopy and the 12-example `GpuState` / surface-acquire
  boilerplate — absorbed by **FRAME_PACING_PLAN** Piece 2's `app_loop` runner, which
  explicitly plans to delete per-example boilerplate.
- Tree-walk costs — **TREE_WALK_REDUCTION_PLAN**.
- Upload/damage-gating and overdraw topics — **PERFORMANCE_UPGRADES_PLAN** phases
  7/9/11–14.
- Scroll-RTT SDF masking — **RTT_ALPHA_MASK_PLAN**.
- Text-input caret rendering — **TEXT_EDIT_RENDERING_PLAN**.
- Example discovery — **GALLERY_PLAN**.

---

## Ranked findings

### 1. Swallowed `gradients.sync` result skips a mandatory bind-group rebuild — latent wrong-rendering / GPU-crash bug

- **Evidence:** `src/compositor/compositor.rs:7052` does
  `let _ = resources.gradients.sync(&device, &queue);` and the `any_rebuild`
  condition at 7054-7059 checks only materials and polygons — yet the bind group
  rebuilt at 7061-7070 binds `resources.gradients.gpu_buffer()`. All four sibling
  sync sites (compositor.rs:3011, 3773, 4958, 10300) include
  `grad_sync.needs_bind_group_rebuild()` **and** propagate the error; this one both
  drops the rebuild flag and swallows the `Result`. `GradientBuffer::sync` returns
  `Reallocated` when the buffer doubles capacity (`src/backend/gradients.rs:861`,
  whose doc says "bind groups must be rebuilt").
- **Verified:** read all five sync sites side by side.
- **Trigger:** a frame using alpha masks where gradient count crosses a
  power-of-two capacity threshold while materials/polygons don't reallocate → bind
  group points at the old/freed buffer → stale gradients or a wgpu destroyed-buffer
  validation error.
- **Benefit:** eliminates a reachable silent-corruption path in any gradient-heavy
  masked UI.
- **Effort: S** (mirror the sibling sites, ~4 lines + a regression test).
- **Safe inline.**

### 2. `blit.wgsl` clip mask has drifted from `material.wgsl` — flattened/RTT layers inherit ancestor clips with the wrong geometry

- **Evidence:** `material.wgsl:1209`'s `sdf_mask_alpha` handles rotation, shape
  types, and corner smoothing; `blit.wgsl:135`'s same-named function only evaluates
  an axis-aligned `sd_rounded_box`, and `BlitUniforms` has no
  rotation/shape/smoothing fields at all. Both are live (`include_str!` at
  `material.rs` and `blit.rs`).
- **Verified:** read both shaders; confirmed `gradient_utils.wgsl` is never
  `include_str!`'d anywhere.
- **Consequence:** a layer composited via blit inside a rotated or non-rect clip
  ancestor clips as an axis-aligned rounded rect while the material path clips
  correctly. This is the drifted tip of a wider iceberg: the SDF primitives
  (`sd_rounded_box`, `sd_rounded_corner`, `sd_ellipse`, polygon SDFs — several
  hundred lines) exist in 3 copies across sdf/material/blit, and
  `srgb_to_linear`/`linear_to_srgb` exist in ~10 copies (currently byte-identical).
  A shared WGSL prelude concatenated at pipeline build time would make this class of
  drift impossible.
- **Benefit:** closes an already-diverged visual-correctness invariant and removes
  ~400+ duplicated shader lines.
- **Effort: M** for prelude + blit parity decision.
- **Needs a lead decision** on whether blit *should* gain full shape/rotation
  clipping (adjacent to, but distinct from, RTT_ALPHA_MASK_PLAN, which covers
  scroll-container RTT, not ancestor-clip blit compositing).

### 3. CLAUDE.md GPU-constraint facts have drifted — the two numbers that exist to guide allocation decisions are both wrong

- **Evidence (verified against source):**
  - CLAUDE.md:119 claims vertex locations "0-9 used, 10-15 free" — actual
    `shader_location` values in `src/backend/buffers.rs` run up to **14**
    (`QuadInstance::LAYOUT` uses 2-11; `StyledTextInstance` uses 2-14); only 15 is
    free.
  - CLAUDE.md:123 claims "2 bind groups used, 2 free" — `material.wgsl` binds
    `@group(0)` through `@group(3)`.
  - In-code doc header at `buffers.rs:622-634` is stale the same way ("9 shader
    locations (2-10)" vs. actual 2-11 including `clip_rect`).
  - The 140-byte QuadInstance claim is still **correct**.
- **Benefit:** these lines exist precisely to prevent a contributor from allocating
  an occupied vertex location or bind group — right now they'd approve a collision.
- **Effort: S** (minutes).
- **Safe inline.**

### 4. `queue_positioned_text` clones every text item's `String` fields every frame despite the source being dropped immediately after

- **Evidence (verified in source):** `src/compositor/compositor.rs:9261-9283`
  clones `text`, `font_family`, `font_features`, `scroll_container_key`, `view_key`,
  `edit_info` per item; call chain `FrameBuilder::animated_clipped_view_tree` →
  `queue_scene_text(&scene.text)` (`renderer.rs:2952`) → here, unconditionally per
  frame — and `scene.text` is a local `Vec` dropped at the end of the builder, so
  ownership could simply move. The clones happen even when glyph instances are later
  served from the Phase 5 cache.
- **Benefit:** drops ~M String allocations plus up to ~5×M `Option<String>` clones
  per frame for M text items (a text-heavy dashboard easily has hundreds).
- **Effort: S/M** (change the queue APIs to take `Vec<PositionedText>` by value).
- **Safe inline.**

### 5. Per-quad `Vec` allocation in quad→instance conversion, plus double-cloned group metadata, in the every-frame clipped path

- **Evidence (verified in source):** `Quad::to_instances` (`src/api/quad.rs:758`)
  allocates `vec![self.to_instance(...)]` per quad; called from `convert_quads`
  (`src/compositor/render/mod.rs:82`) inside the `render_clipped_quads` group loop
  (`compositor.rs:4821-4822`) — N per-quad + M per-group Vec allocations per frame.
  Additionally the group loop clones
  `clip_shapes`/`alpha_mask`/`filter`/`scroll_container_key` at
  `compositor.rs:4881-4904` and clones the same metadata *again* when building
  `group_ranges` at ~5244-5252.
- **Benefit:** removes N+M heap allocations and ~2×M metadata clones from every
  frame of every clipped-path app (the default ViewTree path).
- **Fix shape:** `to_instances_into(&mut Vec)` writing into a compositor-owned
  scratch buffer with `(start, len)` ranges.
- **Effort: M.**
- **Safe inline** (behavior-preserving refactor; existing golden suite is the gate).

### 6. `compute_phase_cuts` collects throwaway `Vec<f32>`s and rescans all text+quads once per phase

- **Evidence:** `compositor.rs:575-657` — the `text_z_where`/`quad_z_where` closures
  `.collect()` then immediately `.into_iter()`, though `z_band::compute_cuts`
  (`z_band.rs:32`) accepts iterators; and the closures re-walk the full
  `queued_text` + all group quads once per phase (main, per-screen, per-overlay,
  per-scroll-key — `compositor.rs:630-649`), called every frame from
  `render_clipped_quads` (`compositor.rs:4794`). With S scroll containers this is
  O(S × items) with ~2 throwaway Vecs per phase.
- **Benefit:** with 20 scroll containers × 500 items, saves ~10k redundant
  iterations and ~40 allocations per frame; the collect-removal alone is a 2-line
  deletion.
- **Effort: S.**
- **Safe inline.**

### 7. `Material::build()` silently discards box-shadows in release builds — a `debug_assert` guarding a data-loss contract

- **Evidence:** `src/backend/materials.rs:1996` —
  `debug_assert!(self.shadows.is_empty(), "Material::build() drops box-shadows...")`
  then returns `self.inner`. In release, a public builder carrying shadows silently
  renders without them. In-tree callers are shadowless today, so it's latent.
- **Benefit:** converts a silent visual-corruption footgun on a public API into a
  compile-time or hard error (pre-1.0: make `build()` return `Result`, or split the
  shadowless builder type).
- **Effort: S.**
- **Safe inline**, though the exact signature is a small API decision.

### 8. `RenderRequest` has no `Default` — every direct-Compositor callsite hand-writes five `None` fields

- **Evidence (verified: no `impl Default for RenderRequest` in
  `src/compositor/request.rs`):** all 7 callsites (`layout_demo.rs:333`,
  `app_demo.rs:665`, `text_demo.rs:374`, `compositor_text_demo.rs:449`,
  `music_visualizer.rs:1475`, `benchmark.rs:434`, `high_refresh_demo.rs:523`) end
  with `damage: None, texture: None, textures: None, backdrop: None, cursor: None`.
- **Benefit:** deletes 5 lines × 7 callsites and stops every future field addition
  from touching all callers. Survives FRAME_PACING_PLAN since direct-Compositor
  embedding is explicitly out of the runner's scope.
- **Effort: S.**
- **Safe inline.**

### 9. A view must attach a no-op `StyleOverride` to become hit-testable

- **Evidence:** `is_interactive()` (`src/api/view.rs:1022-1027`) requires
  handlers/interactive/user_data/drag; `interactive_key_at`
  (`view_tree_hit_test.rs:441`) filters on it. `examples/effects/ripple_demo.rs:228`
  ships `.hover_style(StyleOverride::new()) // make view interactive for hit testing`
  with a doc comment explaining the trick (verified verbatim), and
  `StyleOverride::new` is among lumina-ui's most-used lumina symbols partly for this
  reason.
- **Benefit:** a `.hit_testable()` marker (or `.key()` implying hit-testability)
  deletes the no-op override and its explanatory lore from every consumer.
- **Effort: S/M.**
- **Needs a small lead decision** (which spelling), then inline.

### 10. `gradient_utils.wgsl` is a dead "canonical" file that the live code has already drifted from

- **Evidence (verified):** no `include_str!` anywhere references it — the live
  gradient code is in `sdf.wgsl`, whose comment at :1481 says "Keep this branch in
  sync with gradient_sample in gradient_utils.wgsl" while being the copy that moved
  ahead (last-stop-scaled tile-mode handling exists only in `sdf.wgsl`;
  `gradient_evaluate`'s signature differs).
- **Benefit:** deletes ~300 lines of misleading not-actually-canonical source, or
  wires it in as the real single source via the finding-2 prelude; either ends the
  asymmetric drift.
- **Effort: S** (delete) or folds into finding 2.
- **Safe inline.**

### 11. The format→blend-space derivation is hand-written 14 times, and the feedback render path photocopies the primary paths that contain it

- **Evidence:** `!BlendSpace::of_format(...).is_linear()` appears at
  `compositor.rs:8807, 8902, 11714, 11784, 11947`, `render/text.rs:409, 624`,
  `render/feedback.rs:173, 298`, plus `with_blend_space` variants at 4 more sites;
  `feedback.rs`'s four render functions (~90 lines each) are near-verbatim copies of
  `simple.rs:30` and `text.rs:263/480/886`. No drift yet, but this is exactly the
  invariant class (gamma-correct blending) that the color-space work of 07d2421 made
  load-bearing: a fix applied to the main path but not feedback yields correct
  frames and mis-blended trails.
- **Benefit:** one helper collapses 14 sites; sharing the pass-descriptor
  construction removes ~250 duplicated lines.
- **Effort: M.**
- **Safe inline.**

### 12. Pointer-cancel and horizontal-scroll behavior have zero tests while their siblings are heavily tested

- **Evidence (cancel verified by grep):** no test in the 97-test event suite or
  `tests/` constructs `PointerEventKind::Cancel`, yet `handle_pointer_cancel`
  (`view_tree_events.rs:687`) carries real cleanup logic (route to captured view,
  clear press feedback, convert in-flight drag to escape-without-drop). Similarly
  `ScrollState::apply_event_horizontal` (`scroll.rs:885`), `glow_horizontal`
  (:979), `set_velocity_x` (:823), and the combined `apply_event` dispatcher have
  zero test references while their vertical twins have 13+ — and
  `apply_event_horizontal` contains unique logic (plain vertical wheel falls back to
  scrolling a horizontal container) that nothing asserts.
- **Silent breakage:** stuck pressed visuals / permanent capture after OS-cancelled
  gestures; wheel-over-horizontal-list silently breaking.
- **Benefit:** locks down two user-visible input behaviors whose regressions pass
  today's CI green.
- **Effort: S** each.
- **Safe inline.**

### 13. `OverlayCompositor`'s only unit coverage is `#[ignore]`-gated — including pure-logic tests that don't need a GPU

- **Evidence:** 12 of the 15 ignored lib tests are `overlay.rs` tests marked
  `requires GPU backend`, including logic-only cases like
  `overlay_resize_noop_same_dimensions` and `overlay_set_scale_factor`;
  `resize`/`set_scale_factor`/the resize-noop short-circuit have no non-ignored
  coverage anywhere. (Remaining 3 ignored = clipboard display-server tests.)
- **Benefit:** moving the logic-only assertions off the GPU requirement puts overlay
  resize/scale regressions back inside the default CI gate.
- **Effort: S.**
- **Safe inline.**

### 14. Dead code cluster: ~180 lines of superseded functions kept alive by `#[allow(dead_code)]`

- **Evidence:** `src/layout/tree_helpers.rs` — `build_node_recursive` (:69),
  `build_node_with_text_recursive` (:107), `collect_text_info_recursive` (:194) +
  `TextMeasureInfo` (:178) are only ever called *by themselves*; production uses the
  `_with_reuse` variants (grepped src/, tests/, examples/, and lumina-ui — no
  external callers). Plus `render_queued_text` (`compositor/render/mod.rs:2633`,
  verified: zero callers, `#[allow(dead_code)]`, delegates to the free function
  everyone actually calls), and `subtract_origin` (`backdrop_subpass.rs:802`) which
  is test-only but lives at module scope with a suppression.
- **Benefit:** deletes ~180 lines and removes three `#[allow]`s that mask real rot;
  the remaining ~30 dead_code markers were audited and are legitimate (RAII
  keep-alives, feature gates).
- **Effort: S.**
- **Safe inline.**

### 15. `compositor/compositor.rs` is 12,148 lines — 12× the project's own guideline, with named seams already drawn

- **Evidence:** single `impl Compositor` from line 705 to EOF; the file's own
  `// ====` banners name the seams, and the clip-planning types (`ClippedGroupRange`,
  `Stratum`, `PhaseCuts`, `ClippedTextPlan`, lines 164-703) are a self-contained
  unit. 47 other files also exceed 1000 lines (notably `view_tree_events.rs` at
  4539, of which ~2900 lines are an inline test module that the codebase's own
  `view_tree_tests.rs` pattern says belongs in a sibling file; `renderer.rs` at 4146
  with a clean `Frame` seam at 2576).
- **Benefit:** mechanical, behavior-preserving extractions worth several thousand
  lines of file-size reduction where every current change lands in a 12k-line
  hotspot.
- **Effort: L — plan-worthy**, sequence as pure moves with the test suite as the
  gate.

### Below the line (noted, not ranked)

- Three untested config setters that could become silent no-ops:
  `Spring1D::with_velocity` (verified zero callers anywhere),
  `ScrollState::with_deceleration`, `DamageTracker::set_merge_threshold` — one small
  test-file's worth of S work.
- Depth-stencil resize `.ok()` swallow at `render_targets.rs:731/842` — would
  silently disable z-ordering on an allocation failure.
- `view_tree()` / `add_view_tree()` verb pairing enforced by a runtime assert rather
  than one accumulating API — a genuine API-shape question for the lead, adjacent to
  the text-queueing 3-call ordering incantation that 9 examples repeat
  (`compute_layout_with_text` → `generate_positioned_text` → `queue_positioned_text`
  before `render`, where wrong order = silently vanished text).

---

## Checked, found clean

- **Panics/unwraps:** zero reachable in production paths, verified including
  wasm-only `src/web/**` and feature-gated modules the default clippy run never
  compiles; UTF-8 slicing in IME/text is char-boundary-safe throughout.
- **Feature matrix:** all five configs compile; no inconsistent `#[cfg]`
  combinations found (`default-fonts` nests inside `text`, `half` fully under `hdr`,
  `profiler` implication respected).
- **GPU upload discipline:** the one-upload-plus-ranges rule holds — background
  instance buffer written once per frame, four text buffers written once then
  sub-range-drawn; no raw `write_buffer` bypasses of `InstanceBuffer`; bind groups
  cached, not rebuilt per frame.
- **`missing_docs`:** zero `#[allow]` escapes in the entire crate — the lint is
  honored, not suppressed.
- **`src/math/`:** every public function has value-asserting tests (sdf: 102 tests,
  quaternion/projection/timing/keyframe/spring all covered); signal/effect suite is
  exhaustive (diamond dedup, cycles, drop-mid-flush, random-DAG proptest); no hollow
  assertions found anywhere.
- **Event mapping** centralized in one file; premultiply math localized; OKLab
  matrices identical across copies.

---

## Do these three first

1. **Finding 1 (gradient sync)** — the only finding that is a *bug* rather than a
   liability: four correct sites and one accidental omission, reachable by ordinary
   gradient-heavy UI, fixed by mirroring the adjacent code. Highest severity,
   smallest fix.
2. **Finding 3 (CLAUDE.md GPU constraints)** — minutes of work, and until it's done
   the project's own guidance actively approves vertex-location and bind-group
   collisions; every future GPU change is made against wrong constraints.
3. **Finding 4 (text queue String clones)** — the clearest per-frame win: pure
   ownership plumbing (the source Vec is already dropped), no behavior change,
   measurable on every text-bearing frame, and it clears the path for the finding-5
   conversion-loop cleanup in the same area.
