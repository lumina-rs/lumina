# Golden drift across GPUs — 2026-10-15

How far the same golden renders apart on two GPUs, measured image by image: every golden a test
compares, rendered on an Apple M4 (Metal) at `d8ac4322` and compared with the committed baselines,
which `tests/golden/BASELINE.toml` records as rendered on an NVIDIA GeForce RTX 5090 (Vulkan,
driver 615.78.08). Point-in-time: the numbers describe these two GPUs and this tree, and this file
is not updated as either changes.

## Why

Golden comparison refuses another GPU's render outright (`GoldenTestError::AdapterMismatch`)
unless `GOLDEN_MAX_DIFF_PERCENT` opts into a pixel budget, and the budget everyone uses is 1%.
Neither rested on a per-golden measurement. The 1% came from lumina-ui's CI (`56dccb8`), where
llvmpipe against a developer GPU showed at most 0.83% of pixels moving; lumina adopted it in
`09bc6986` after checking that its goldens then passed under it against RADV, without keeping the
numbers. The one derived budget is `GoldenTest::BLUR_MEAN_ERROR` (3 levels), from Metal-to-Vulkan
drift on seven blur goldens. Whether two GPUs disagree at all, by how much, and where, had not
been written down.

## Method

The goldens were re-rendered on the M4 with `UPDATE_GOLDEN=1 cargo test --features
testing,hdr,text-sdf --no-fail-fast -- --ignored`, in a detached worktree of `d8ac4322` so that
only its copies changed. `hdr` adds image codecs and `text-sdf` changes only `.scalable()` text,
so neither alters how the other goldens render; together they reach the bloom, HDR10 and scalable
view-text goldens.

Each re-rendered PNG was decoded and compared with the committed one, pixel by pixel, in the
harness's own terms (`GoldenTest::compare_pixels`): a pixel differs when any of its four channels
moves by more than the tolerance of 2 levels, and the mean error averages all four channels over
every pixel. Beside those, each comparison recorded whether the images are bit-identical, how many
pixels move at all and by more than 8 and 32 levels, the largest move, and the largest
8-connected patch of pixels past 2 levels — scattered pixels on edges and a region that shifted
as a whole are different kinds of difference.

## Results

The tree holds 522 baseline PNGs. 479 were re-rendered and compared; the other 43 are covered
under *Found on the way*.

| | Goldens |
|---|--:|
| Bit-identical | 215 (45%) |
| Differ, every channel within 2 levels (strict comparison passes) | 220 |
| Some pixel past 2 levels (strict comparison fails) | 44 |
| Past 1% of pixels (the cross-GPU budget) | 8 |

**Within 2 levels, the drift is wide and shallow.** The 220 goldens in that band differ on a
median of 8,808 pixels, 14% of the image (90th percentile 76,174, largest 197,066), by one or two
levels: rounding in blends and dithers across whole surfaces. 47 of the 48 measured-glass goldens
sit there; 107 of the 196 animation frames are bit-identical.

**Past 2 levels, it splits by whether the golden blurs.** The 44 goldens past the tolerance:

| Golden | Pixels > 2 | % | > 8 | > 32 | Max | Mean | Largest patch | Criterion |
|---|--:|--:|--:|--:|--:|--:|--:|---|
| `edge_cases/backdrop_at_edge` | 12439 | 20.732 | 450 | 1 | 34 | 0.98 | 6870 | mean |
| `backdrop_text/text_with_explicit_backdrop` | 40822 | 20.411 | 1351 | 0 | 20 | 0.86 | 34086 | mean |
| `backdrop/multiple_regions` | 9865 | 8.221 | 853 | 0 | 32 | 0.46 | 2377 | mean |
| `backdrop/single_region` | 5181 | 4.317 | 77 | 0 | 17 | 0.35 | 1822 | mean |
| `backdrop/with_foreground` | 4849 | 4.041 | 11 | 0 | 11 | 0.38 | 91 | mean |
| `backdrop/refractive_glass_static` | 3193 | 2.661 | 0 | 0 | 5 | 0.36 | 2257 | pixels |
| `backdrop/vibrant_dark` | 2821 | 2.351 | 37 | 0 | 15 | 0.36 | 348 | mean |
| `bloom/text_over_glow` | 341 | 2.081 | 258 | 49 | 78 | 0.31 | 109 | pixels |
| `backdrop/refractive_glass_no_displacement` | 416 | 0.347 | 0 | 0 | 3 | 0.10 | 97 | pixels |
| `premultiplied_blur/premult_vs_straight` | 232 | 0.295 | 148 | 0 | 13 | 0.01 | 4 | pixels |
| `interactive/outline_over_glass` | 105 | 0.263 | 0 | 0 | 4 | 0.41 | 78 | pixels |
| `gel/gel_button` | 24 | 0.046 | 0 | 0 | 5 | 0.13 | 1 | pixels |
| `gel/gel_button_focus` | 24 | 0.046 | 0 | 0 | 5 | 0.14 | 1 | pixels |
| `animations/shared_element_relayout_07` | 25 | 0.033 | 0 | 0 | 4 | 0.25 | 1 | pixels |
| `gradients/conic_color_wheel` | 40 | 0.025 | 0 | 0 | 6 | 0.01 | 2 | pixels |
| `filter_over_backdrop/layer_strata_interleave` | 7 | 0.023 | 0 | 0 | 5 | 0.10 | 1 | pixels |
| `border_gradient/polygon` | 8 | 0.020 | 0 | 0 | 4 | 0.00 | 1 | pixels |
| `edge_cases/many_overlapping` | 12 | 0.013 | 0 | 0 | 3 | 0.35 | 2 | pixels |
| `alpha_masks/hexagon` | 4 | 0.010 | 0 | 0 | 3 | 0.00 | 1 | pixels |
| `backdrop/blur_dual_filter` | 11 | 0.009 | 0 | 0 | 3 | 0.28 | 7 | pixels |
| `scalable_view_text/scroll_rtt` | 5 | 0.008 | 0 | 0 | 3 | 0.35 | 1 | pixels |
| `alpha_masks/concurrent_shapes` | 6 | 0.007 | 0 | 0 | 3 | 0.00 | 1 | pixels |
| `backdrop/heat_haze` | 9 | 0.007 | 0 | 0 | 3 | 0.32 | 1 | pixels |
| `box_shadow/stacked` | 8 | 0.007 | 0 | 0 | 4 | 0.01 | 1 | pixels |
| `animations/shared_element_shadow_05` | 5 | 0.006 | 0 | 0 | 3 | 0.19 | 4 | pixels |
| `alpha_masks/star` | 2 | 0.005 | 0 | 0 | 3 | 0.00 | 1 | pixels |
| `clipped_backdrop_nested/two_panels` | 6 | 0.005 | 0 | 0 | 6 | 0.17 | 2 | pixels |
| `vibrant_text/alignment` | 2 | 0.005 | 0 | 0 | 3 | 0.72 | 1 | pixels |
| `gradients/radial_centered` | 4 | 0.003 | 0 | 0 | 3 | 0.06 | 1 | pixels |
| `perspective/rotate_x_foreshortened` | 4 | 0.003 | 0 | 0 | 7 | 0.00 | 1 | pixels |
| `rtt/scaled_button` | 4 | 0.003 | 0 | 0 | 4 | 0.02 | 2 | pixels |
| `scalable_view_text/main_phase` | 2 | 0.003 | 0 | 0 | 3 | 0.00 | 1 | pixels |
| `animations/shared_element_reversal_04` | 2 | 0.003 | 0 | 0 | 3 | 0.28 | 2 | pixels |
| `animations/shared_element_shadow_02` | 2 | 0.003 | 0 | 0 | 3 | 0.21 | 1 | pixels |
| `filter_over_backdrop/filtered_dark_glass_card` | 1 | 0.002 | 0 | 0 | 3 | 0.04 | 1 | pixels |
| `gel/gel_button_srgb` | 1 | 0.002 | 0 | 0 | 3 | 0.10 | 1 | pixels |
| `rtt/z_interleaving` | 2 | 0.002 | 0 | 0 | 3 | 0.05 | 1 | pixels |
| `animations/shared_element_relayout_00` | 1 | 0.001 | 0 | 0 | 3 | 0.20 | 1 | pixels |
| `animations/shared_element_relayout_04` | 1 | 0.001 | 0 | 0 | 3 | 0.19 | 1 | pixels |
| `animations/shared_element_relayout_05` | 1 | 0.001 | 0 | 0 | 3 | 0.20 | 1 | pixels |
| `animations/shared_element_relayout_09` | 1 | 0.001 | 0 | 0 | 3 | 0.20 | 1 | pixels |
| `animations/shared_element_shadow_01` | 1 | 0.001 | 0 | 0 | 3 | 0.23 | 1 | pixels |
| `measured_glass/tooltip_light_p3_large` | 1 | 0.001 | 0 | 0 | 3 | 0.07 | 1 | pixels |
| `feedback/additive` | 1 | 0.001 | 0 | 0 | 4 | 0.00 | 1 | pixels |

- **Goldens that blur** (backdrop regions, glass, premultiplied blur) move up to 34 levels, in
  patches of up to 34,086 connected pixels: the blurred region shifts as a whole. Their mean error
  stays under one level, a third of `BLUR_MEAN_ERROR`. Blur drift is coherent, so a criterion
  that looks for connected patches would not tell it from a defect; the mean does.
- **Everything else** moves no pixel by more than 7 levels, and at most 40 pixels past 2, each
  patch one to seven pixels across: scattered edge pixels.
- **Under the 1% budget**, six of the eight goldens past it are judged by mean error and pass.
  Two fail. `backdrop/refractive_glass_static` (2.66%, max 5 levels, one 2,257-pixel patch, mean
  0.36) behaves exactly like blur drift but is judged by pixel count. `bloom/text_over_glow` moves
  49 pixels by more than 32 levels and one by 78, past anything else here; its baseline is
  already known to be stale (it renders only with `hdr`), so this run cannot separate staleness
  from drift.

## What it means for the budget

The 1% budget is far looser than the drift it absorbs outside blur. 1% of the common golden sizes
is 400–1,200 pixels (200×200 to 400×300), each free to move by any amount; the worst non-blur
drift measured is 40 pixels by at most 7 levels. A defect of the kind the limits audit kept
finding passes under it: a rounded clip that stops clipping changes about 14 pixels per 8 px
corner, by up to 255 levels — roughly 55 pixels for one element, 0.05% of a 400×300 golden.

On these two GPUs, a criterion of the shape the data suggests separates the two: goldens that
blur judged by mean error as now, the rest by their largest move — no pixel past 8 levels —
rather than a pixel count. Every golden here passes it except `bloom/text_over_glow`, provided two
blur goldens judged by pixel count today, `refractive_glass_static` and `premult_vs_straight`
(148 pixels at up to 13 levels, mean 0.01), move to the mean criterion. A single defective pixel
past 8 levels fails it.

## What this does not settle

- **One pair of GPUs.** A 7-level ceiling seen between an RTX 5090 on Vulkan and an M4 on Metal
  is one sample; a software rasterizer (llvmpipe, WARP) or another vendor may drift further.
- **Staleness is folded in.** The baselines were rendered at many commits on the RTX 5090, not
  all at `d8ac4322`. A golden whose rendering changed since its baseline differs by that change
  as well as by the GPU. With 45% bit-identical it is not widespread, but no single golden's
  number is proven to be drift alone; rendering the tree on the RTX 5090 at the same commit would
  separate them.

## Found on the way

- **42 baselines no test compares** — 8% of the tree: `feedback/` (19: the `*_effect`, `preset_*`
  and `warp_*` sets beside the names the feedback tests use), `styled_text/` (11),
  `gradients/` (5: `conic_gauge`, `oklab_blue_yellow`, `radial_ellipse`, `radial_mirrored`,
  `radial_repeating`), `scalable_text/` (5: those tests write debug images, never comparing) and
  `clipped_backdrop_nested/` (2 controls). Most were last committed between December and April.
- **`raster_image/template_opacity` is not among the ignored tests**, so a golden run with
  `-- --ignored` never reaches it; it runs with the plain suite.
