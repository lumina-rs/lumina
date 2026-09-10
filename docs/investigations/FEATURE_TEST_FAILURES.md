# Handover: the two failing `features` tests

**Resolved (2026-09-10).** Both diagnoses below held. The screen-phase count now
unions the composite list with the quad-group derivation, and
`rtt/scaled_button.png` was regenerated — the baseline was stale, not the render.
Each section ends with what was found and done.

**State (2026-09-10):** on `main` (d85ba07), `cargo test --features testing --test features
-- --ignored` fails two of 104 GPU tests. Neither is in CI — `ci.yml` runs only
`cargo test --features testing --lib` — so they fail locally only. Both were verified to fail
identically before and after the scroll-blit z-band change; the z-band work is not their cause.

Run each on its own:

```bash
cargo test --features testing --test features shared_element::hero_rides_above_both_screens_of_a_push -- --ignored
cargo test --features testing --test features rtt::golden_rtt_scaled_button -- --ignored
```

## 1. `shared_element::hero_rides_above_both_screens_of_a_push` — panic

```
panicked at src/compositor/compositor.rs:5937:44: index out of bounds: the len is 2 but the index is 2
```

The test (`tests/features/shared_element.rs:299`) builds a push between `card_route` and
`detail_route` at progress 0.5 with an auto-matched `hero` morph, then renders through both
paths. The flat path passes; the clipped path (`HeadlessContext::render_clipped_view_tree`)
panics in the screen-layer loop of `Compositor::render_clipped_quads`:

```rust
let layer_marker = composite.layer;
let phase = 1 + layer_marker as usize;
let num_bands = text_plan.plain[phase].len();   // compositor.rs:5937
```

**Diagnosis.** The text plan is sized from `num_screen_layers`, which is derived from the
quad groups alone (`compositor.rs:4344`):

```rust
let num_screen_layers = groups.iter()
    .filter(|g| !g.quads.is_empty() || g.filter.is_some())
    .filter_map(|g| g.screen_layer)
    .map(|l| l as usize + 1).max().unwrap_or(0);
```

In this fixture each screen's only quads are its hero card (`card_route`'s red card,
`detail_route`'s blue card); the wrapper views have no background. During the push the hero
quads are lifted into the shared-element phase (`shared_element: true`, no `screen_layer`), so
both screens are left with **text-only** content and `num_screen_layers` is 0. The plan then
holds `[main, shared]` (len 2), but `screen_composites` — the authority on which screens exist —
still lists layers 0 and 1. Layer 0 reads the shared phase's slot (silently wrong); layer 1
indexes past the end and panics.

**Fix direction.** Size the phases from the screens that will composite, not from which of
them happen to own quads: derive `num_screen_layers` as the max over `screen_composites`
(`composite.layer + 1`) unioned with the quad-group derivation, and make the same count feed
`compute_phase_cuts` and the text-plan partition so `text_plan.plain[1 + layer]` exists for
every composited layer. A screen with text and no quads must still get a phase whose quad
bands are empty and whose text band draws. Then re-run the whole `shared_element` module —
the crossfade, reversal, and reduced-motion tests share the fixtures — and the full
`--test features -- --ignored` run.

Verify the fix does not just silence the index: after it, the test's own assertion (the morph
centre blends red and blue above both screens in the clipped path) must pass on its merits.

**Resolved.** `num_screen_layers` now chains `screen_composites`' layers into the
quad-group derivation, so every layer that will composite gets a phase. That one
count already feeds `compute_phase_cuts`, the text-plan partition and the draw
loops, so nothing else had to change. The panic was the loud half of the bug: the
quiet half is that `num_screen_layers == 0` also skipped the screen-text
partition, so a text-only screen's glyphs were dropped instead of drawn.
`screen_transition::clipped_text_only_screens_both_draw_their_text` covers both —
it panics identically on the old code and asserts each screen's label is on
screen. The whole `shared_element` module and the full `--test features --
--ignored` run pass.

## 2. `rtt::golden_rtt_scaled_button` — golden mismatch

```
Golden image mismatch: 652 differing pixels (0.54%)
```

`tests/features/rtt.rs:233`: a 150×40 button labelled "Cancel" rendered through the automatic
RTT path at `RenderTransform::scale(0.98).opacity(0.95)`, compared with
`tests/golden/rtt/scaled_button.png`. The failing run left `scaled_button_actual.png` and
`scaled_button_diff.png` beside it; ImageMagick's absolute-error count between baseline and
actual is 116 pixels (the harness's 652 counts sub-threshold channel differences too).

**What is known.** The baseline dates from 2026-07-23 (`70d6fe8`, "re-baseline
rtt/text-z/frame-api on the shared coverage estimator"). Later RTT and text changes were
re-baselined selectively — `4e1de1e` ("re-baseline RTT/alpha-mask fringes after premult
composite fix") touched other `rtt/` goldens but not this one, and `mixed_trees.png` in the same
directory was regenerated on 2026-09-06 after a mismatch of its own. The likely explanation is a
baseline left behind by a rendering change that was correct, not a regression; it is not proven.

**Fix direction.** Look before deciding, per the golden-curation rule: open baseline, actual, and
diff side by side (`magick ... -compose difference` or the `_diff.png`) and decide whether the
actual frame is *right* — crisp glyphs, fringe alpha consistent with the other RTT goldens that
were re-baselined in `4e1de1e`. If it is, regenerate this one test by exact name
(`UPDATE_GOLDEN=1 cargo test --features testing --test features rtt::golden_rtt_scaled_button
-- --ignored`) and commit only `scaled_button.png`; never a blanket regen. If the actual is
wrong, bisect between `70d6fe8` and `d85ba07` over the RTT/text commits listed by
`git log --oneline -- src/compositor tests/features/rtt.rs`.

Before any regen, check `git worktree list` for the crate: a regen on the shared cargo target can
land in another checkout's golden directory (see the lumina-ui memory on golden regeneration).

**Resolved.** The differing pixels are the button's silhouette, and the geometry
decides it. The button lays out at 150×40 at (125, 130) — `compute_layout` and
`compute_layout_with_text` agree — so under `scale(0.98)` about the 400×300
centre it must span x ∈ [126.5, 273.5], y ∈ [130.4, 169.6]. The actual frame is
exactly that: half coverage on columns 126 and 273, 0.6 coverage on rows 130 and
169. The baseline spans y ∈ [129.42, 170.58] — height 41.16 = 42 × 0.98, i.e. the
same button when it laid out two logical pixels taller than its declared height,
which is what a 18px line in a 10px-padded box comes to. Whatever grew it then no
longer does, and the declared 40 is what CSS gives a flex item's cross size.
Horizontally the two agree, which is why it reads as a fringe difference rather
than a moved button. The interior
also shifted by one level in G and B (124→125, 199→200), and the exact linear
composite of `srgb(0.2, 0.5, 0.8)` at opacity 0.95 over black is 125.3 and 200.1
— the new value, within the harness's tolerance of 2 either way. Regenerated by
exact name; only `rtt/scaled_button.png` changed, and the other checkout's
golden directory was verified untouched.
