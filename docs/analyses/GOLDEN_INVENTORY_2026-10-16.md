# Golden inventory — what each reference image actually checks (2026-10-16)

## Question

Lumina keeps 524 reference images under `tests/golden/`, 479 of which some test compares. The
list of compared goldens comes from a full collection run on 2026-10-15, and the code was read
at main `beed983f`. They are tied to the RTX 5090 that
rendered them (`docs/analyses/GOLDEN_DRIFT_2026-10-15.md`), so a contributor on any other GPU
can't run them. Before choosing how to make baselines portable
(`docs/investigations/LAVAPIPE_CANONICAL_GOLDENS.md`), this inventory asks what oracle each
golden actually needs. A golden whose purpose can be checked without a stored image runs on
any GPU.

## Method

Each golden was traced to the test that renders it. The reviewer read the test, its fixture and
helpers, and looked at baselines where the code left the purpose unclear. It then put the golden
in one primary category:

- **R — reftest.** Two routes to one picture should agree, or a setting at its identity value
  should change nothing: cached vs fresh, flat vs clipped path, one API vs another. Two renders on
  the same GPU replace the stored image.
- **A — assertion.** The purpose is a property of the pixels or of the data before rendering:
  colour at named points, an empty region, coverage summing to an analytic area, an edge at a
  known position, which colour wins an overlap, spring positions, layout sizes.
- **H — human eye.** The purpose is how something looks, with no simpler reference and no
  analytic expectation short of re-implementing the shader.
- **D — redundant.** Another golden guards the same path with the same oracle.
- **X — broken.** The baseline doesn't show what the test says it checks.

Six reviewers worked in parallel by family. The per-golden table (test, the regression it
guards, the concrete replacement, existing assertions) is
`GOLDEN_INVENTORY_2026-10-16.tsv` beside this file. The 45 uncompared baselines are in
`GOLDEN_INVENTORY_2026-10-16_orphans.tsv`. The X cases marked *verified* below were rechecked
against the baseline pixels or the cited code.

## Results

| Family | Goldens | A | R | H | D | X |
|---|--:|--:|--:|--:|--:|--:|
| animations | 196 | 140 | 35 | 0 | 1 | 20 |
| glass (`measured_glass`, `optical`, `gel`, `interior_fill`) | 76 | 68 | 0 | 2 | 5 | 1 |
| backdrop, layer filters, blend, bloom, HDR10 | 58 | 39 | 7 | 6 | 4 | 2 |
| text, z-order, render-to-texture, perspective, frame API | 51 | 30 | 12 | 1 | 7 | 1 |
| shapes, gradients, borders, shadows, clips, grid | 74 | 63 | 4 | 0 | 3 | 4 |
| UI state (`feedback`, `interactive`, `accessibility`, `scroll_timeline`, `starter`) | 24 | 4 | 7 | 1 | 1 | 11 |
| **all** | **479** | **344** | **65** | **10** | **21** | **39** |

**Most goldens don't need a stored image.** 409 of 479 are assertions or reftests. Two caveats on
the A count:

- **Assertions with appearance still worth a look.** 120 of the 344 have H as a secondary: the
  assertions would catch the bug class the test was written for, but the image also shows
  appearance a person might want to see. All 48 `measured_glass` goldens are among them, along
  with 34 animation frames (the shared-element text cross-fade) and 14 `backdrop` goldens.
- **Twelve need a shader ported to the CPU.** The `measured_glass` colour readouts (`*_p1_*`)
  need a CPU copy of the glass colour stage. That is close to H by the definition above.

Only 10 goldens have no oracle short of a picture:
- `gel/gel_button` and `gel/gel_button_srgb`
- six `backdrop` glass and haze scenes (`glass_clear_circle`, `glass_regular_circle`, `heat_haze`,
  `refractive_glass`, `refractive_glass_static`, `refractive_glass_demo_replica`)
- `styled_text/blurred_shadow`
- `starter/screen`

**39 baselines (8%) record wrong output, and nothing caught it.** Each baseline was captured from
the code it tests, and a later comparison only confirms the code still does what it did. Four of
the X cases show how a wrong image becomes the baseline:

- The feedback tests wrote their render over the baseline before comparing until `480e24fc`
  (2026-06-05).
- Bulk regenerations (`efed0485`, `d8909762`) re-blessed broken renders.
- Two fixtures never create the animation state their subject needs, so the "after" frame equals
  the "before".
- A dropped primitive passes because nothing compares it to anything that has it.

### Engine bugs the baselines pinned

1. **Feedback effects have been wrong since `e13b33ee` (2026-01-24).** *Verified.*
   - `plan_feedback` (`src/compositor/render/plans.rs:88`) puts the frame's ping-pong buffer
     indices into the plan, and the plan is cached (`src/compositor/render/mod.rs:1355`). From
     the second frame on, the transform reads a stale buffer while the content step follows the
     live index.
   - Even frames show only the transformed copy, with no current content. Odd frames show the
     content plus one undecayed ghost.
   - `feedback/basic_pipeline.png` is solid black. All 8 feedback goldens pin this; `efed0485`
     re-baselined them the next day.
2. **Consecutive vibrant texts render with the first one's config.** *Verified.*
   - `src/compositor/state.rs:509` batches consecutive vibrant texts regardless of config, and
     `src/compositor/compositor.rs:2783` applies the first item's config to the whole batch.
   - `vibrant_text/adapts_to_background` row 3 ("Blue Tint Vibrant") renders in the default
     colours.
3. **One reduced-transparency region drops every blur region in the frame, unreported.** It sends
   the whole frame down `render_with_solid_backdrop`. Pinned by
   `accessibility/blur_vs_solid` and `accessibility/multiple_solid_regions`.
4. **Geometry that covers no pixel centre is not drawn, and the drop is not reported.**
   `edge_cases/subpixel_quads`: the 0.5×0.5 quad and the 0.5 px line are missing, and the
   pixel-aligned 1×1 black quad reads 101. `vs_main` never expands the quad for antialiasing.
5. **Mirrored gradients ping-pong at twice the documented rate.** `gradients/linear_mirrored`:
   `gradient_apply_tile_mode` doubles `t`, so blue arrives at 30 px instead of 60.
6. **A clipped backdrop on the scroll path renders flat grey.** *Verified.*
   `clipped_backdrop_scroll/single_panel`'s panel reads a uniform 72, where the same scene drawn
   directly reads 172. The baseline went flat at `d8909762`, a bulk regeneration.
7. **Glass on the plain render path draws as a plain translucent rect, unreported.** *Verified.*
   `optical/preset_refractive_glass` is two flat colours: `Material::glass` carries only backdrop
   settings, and that path has no backdrop pass. The glass card in `optical/material_gallery`
   has the same flaw.

Also reported, not rechecked:
- **sRGB layer blur under linear compositing.** A layer blur in sRGB space decodes premultiplied
  values. Pinned by `filter_space/layer_blur_fringe` and `blend_space/fixture_linear`, where a
  blurred white card dips below its background, which an over-composite can't do. This is near
  the gamma-blur gap already logged.
- **Clear glass in the clipped family.** It has rendered as a flat grey panel since `65108837`.

### Tests that don't exercise their subject

- **`animations/hover_transition_*` (10) and `interactive/focus_ring_visible`.** *Verified:* all
  ten frames are byte-identical, and the focus-visible image equals the hidden one. Neither
  fixture calls `init_animations_from_tree`, so no hover or focus state exists, and
  `focus_ring_hidden` passes vacuously for the same reason.
- **`animations/keyframe_pingpong_*` (10).** The frames end before the reversal the test is named
  for. `keyframe_color_*` likewise stops before its last keyframe.
- **`simple/shadow` and `simple/border`.** No material is attached, so neither has a shadow or a
  border.
- **`clipped_backdrop_alpha_mask/rounded`.** The mask contains the panel, so it clips nothing.
- **`border_gradient`.** Its silhouette assertion compares the alpha channel, which is 255
  everywhere.
- **Weak fixtures:**
  - `multi_viewtree/modal_above_scrim` hides the card under test behind an opaque dialog.
  - `scroll_timeline/scroll_root_quarter` has its subject 90% off-screen.
  - `animations/shared_element_relayout` frame 01 shows two differently wrapped copies of a
    paragraph its fixture says is one line.

### Reftests already hiding in the set

Byte-identical baselines are mostly equal by design. Each pair is a reftest stored as two images
and compared to the past rather than to each other:
- `multi_viewtree`'s three z-order scenes
- `clipped_backdrop_overlay/single_panel` = `clipped_backdrop/single_panel`
- `shared_element_reversal_00` = `shared_element_morph_02`
- the symmetric `continuous_pulse` frames

`sdf_vs_alpha_mask_aa` already compares its two pills within one frame, so its golden adds
nothing.

### Orphans

Of the 45 uncompared baselines:

| Cause | Count |
|---|--:|
| `ecc112a9`'s test consolidation (2025-12-21) dropped or renamed their tests: 19 feedback, 11 styled_text, 5 gradients | 35 |
| `scalable_text` debug dumps that were never compared | 5 |
| Controls no test ever named (`clipped_backdrop_nested`) | 2 |
| Failure artifacts (`*_actual`, `*_diff`), untracked and git-ignored | 2 |
| `raster_image/template_opacity`: compared, but behind the `svg` feature, which the documented golden run doesn't enable | 1 |

Hollow text (`styled_text/outline_only`) lost its only compared golden in the consolidation. Each
orphan's recommendation (delete, restore the test, or rename) is in the orphans table.
