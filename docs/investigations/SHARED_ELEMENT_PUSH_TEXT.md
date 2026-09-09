# Shared-element push: the incoming hero's text draws as a notdef box

**Status:** open, 2026-09-09. Diagnosis handover; nothing fixed.

## The symptom

In the shared-element screen push, the incoming hero's text ("Detail") renders as a
single box glyph for the first frames of the flight while the outgoing hero's text
("Card") renders correctly in the same frame. The committed baselines carry it:
`tests/golden/animations/shared_element_push_00.png` shows `▯Card` where the incoming
"Detail" should be cross-fading in. The same box appears in `shared_element_live_push`,
`shared_element_morph`, `shared_element_reversal`, and `shared_element_shadow`. It does
not appear in `shared_element_relayout`, whose hero uses `TransitionContent::Relayout`
and re-lays a scratch tree each frame instead of rect-mapping a frozen fragment.

The artefact predates the ergonomics burndown: the baselines at `b3edcc5` (before any text
change) carry the same box, and it survives the change of the raw-text default from
`Clip` to `Wrap`.

## Reproduction

```bash
cargo test --features testing --test visual golden_shared_element_push -- --ignored
```

The test passes against its baseline, so the frames are only written on a mismatch; open
the baseline PNGs in `tests/golden/animations/` to see the box, or temporarily break the
baseline and read the `_actual` files. Frame 0 is the clearest.

## What is verified

The first two frames' morph text, read straight off the clipped-path collector:

```rust
// inside the push test, after begin_screen_transition + one tick
let (_, text) = lumina::layout::collect_shared_element_clipped(main.shared_transition().unwrap());
```

| frame | run | x | y | width | height | font_size | line_height | clip | alpha |
|---|---|---|---|---|---|---|---|---|---|
| 0 | "Detail" | 19.6 | 59.4 | 65.4 | 28.8 | 13.3 | 16.0 | [12.6, 34.1, 150.9, 66.6] | 1.0 |
| 0 | "Card" | 26.3 | 55.8 | 35.0 | 18.0 | 19.2 | 23.1 | same | 1.0 |
| 1 | "Detail" | 18.0 | 84.6 | 65.4 | 28.8 | 16.4 | 19.7 | [8.9, 53.4, 194.5, 82.2] | 1.0 |
| 1 | "Card" | 26.6 | 80.2 | 35.0 | 18.0 | 23.7 | 28.5 | same | 1.0 |

Both runs are inside the clip, both are opaque, both have `overflow: Wrap`, and
`text_scale` is 1.0. "Card" renders; "Detail" renders as one box.

Three facts narrow it:

- **It is sensitive to the queued run's shaping width and overflow mode, not to layout.**
  Between lumina `97b2fcd` and `b8bfd9d` the raw-text default was `Ellipsis` and the fit
  rule shaped a fitting run a pixel wider than its intrinsic width; under that engine
  the same frames showed "Detail" legibly, cross-fading over "Card". Under `Clip` (the
  original) and under `Wrap` (now) the box returns. Layout is identical in all three.
- **The rect-map scales the run's font but not its shaping width.**
  `LayerTransform::apply_text` (`src/layout/layer_transform.rs`) scales `x`, `y`,
  `font_size`, and `line_height` by the map and moves `clip_bounds`; it leaves `width`
  and `height` at the fragment's values. "Detail" is therefore queued at 13.3 px with the
  width and height it had at 24 px. That is not in itself wrong — a 13 px "Detail" fits
  65 px — but it is the only field the working engine states changed.
- **The fragment's text width is the run's measured intrinsic width (65.38), not the
  shaping width the live scene walk assigns.** For a run that fits its box the walk
  (`view_tree_text::shaping_width`) hands the shaper `intrinsic.max(content) + 1`, so a
  freshly generated fragment should carry 66.4 here. It carries 65.4. Whoever builds
  the frozen fragment's text — `FrozenFragment::from_cached` reading a
  `CachedSceneFragment`, or `from_scene` — is not getting the walk's width, or is
  getting one from an older generation. This discrepancy is the first thing to run down.

## The code path

- Frozen endpoint fragments: `src/layout/shared_element.rs`, `FrozenFragment::from_cached`
  (scene-cache fragments) and `from_scene` (scratch-tree fragments).
- Rect-mapping and z-banding of a fragment's primitives: `emit_fragment` in the same file;
  the flat-path collector is `collect_shared_element_render_data`, the clipped-path one
  `collect_shared_element_clipped` (both `pub use`d from `lumina::layout`).
- The per-primitive transform: `LayerTransform::apply_text`.
- Consumption: `HeadlessContext::render_clipped_view_tree` (`src/backend/headless.rs`
  around the `collect_shared_element_clipped` call) hands the text to the compositor,
  which shapes it through `compositor/render/text_helpers.rs::create_buffer_for_overflow`
  with `max_width = Some(width)`.

## Hypotheses, in the order worth testing

1. **The fragment text is a stale generation.** Its width matches the pre-burndown
   convention (measured width), which suggests the fragment was captured by a walk that
   never ran `shaping_width`, or the scene cache handed back an entry generated before
   the incoming tree's layout settled. If so, the fix is in fragment capture, not text.
2. **Shaping at the un-scaled width with a scaled font trips the renderer.** Feed the
   frame-0 "Detail" `PositionedText` (the exact fields above) into a headless render on
   its own. If a lone 13.3 px run with `width: 65.4, height: 28.8, line_height: 16` draws
   a box, the renderer is the problem and the morph is merely the only caller that
   produces such a run. If it draws "Detail", the morph's z-banding or clipping is.
3. **Z-banding hides the glyphs and the box is something else.** `emit_fragment` rebases
   the fragment's z into a sub-band below the container ceiling; check that the text's
   rebased z sits above the interpolated container quad. A box glyph argues against this
   — something is drawn — but it is cheap to rule out.

Also note, separately from the box: at frame 0 both endpoints' text is queued at alpha 1.0.
A cross-fade should have the incoming run near 0 there. Whether that is the sampled
frame's `to_xform.opacity` or a probe artefact of `collect_shared_element_clipped` is
worth a look while in the file.

## Not the cause

- A missing "…" glyph: no ellipsis is requested under `Wrap` and none was under `Clip`.
- Word wrapping: "Detail" is one word and `Wrap::Word` never breaks inside a word.
- Layout: the incoming tree lays "Detail" out at 65.4 × 28.8, one line, in a 272 px box.
