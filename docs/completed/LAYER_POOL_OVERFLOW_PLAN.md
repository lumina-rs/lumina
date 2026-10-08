# Layer pool overflow: filter layers past the per-frame cap vanish

**Status:** COMPLETE on `layer-pool-overflow` (2026-10-05). A landed as
recommended; B landed as a cut to what shows rather than a degrade; the cache
key fix landed with them. See *Outcome* for what was built and what the
handover below did not foresee.

## Outcome

- **A.** A filter layer releases the previous layer's scratch before it
  acquires its own (`ViewTreeTargetPool::release_active`), so the pool bounds
  one layer's three targets and a frame holds any number of layers. The idle
  list, which kept one target per size ever seen, keeps the twelve most
  recently released and drops any unused for `MAX_IDLE_FRAMES` (four) frames
  (`end_frame`, for every `ViewTreeTargetPool`). `fit_fade_regions` and its
  premultiply-past-the-pool fallback are deleted: no fade misses the pool.
- **What A needed that the handover did not list.** Each layer did get its own
  frame-uniform slot, but the SDF and text pipelines hold 64 slots a frame in
  a ring, and the cap had kept the layers inside them; a frame of more would
  wrap and change what earlier passes read. A layer's quad and text passes now
  bind uniforms of their own (`SdfPipeline::isolated_frame_bind_group`,
  `isolated_uniform_bind_group` on the text pipelines), as its chain passes
  already did.
- **B, as a cut.** Once A landed, the only layer without a target was one past
  the device's `max_texture_dimension_2d` — and that was never a skip but a
  wgpu validation panic (a blurred view 40000 px tall under a window clip).
  Rather than drawing it unfiltered, `RttCoordinateTransform::filter_layer`
  cuts such a layer to what shows, grown by how far its chain samples, and
  keeps it within the limit around what shows; the filter is kept. Layers that
  fit are not cut, so their cache keys hold while they scroll. The geometry is
  planned once per group (`FilterLayer`, beside the filter and its cache key)
  and read by the arm, the layer's text and backdrops, and the key. Chosen
  with the project lead, 2026-10-05.
- **The cache key** hashes `Style::paint_hash`: `visual_hash` without the
  layout fields and `translation`, which only place a quad. Eight copies of
  one blurred box render once.

Tests: `tests/features/layer_pool.rs` (tests 1 and 2 below, eighty labelled
layers in one frame, a view taller than any texture, copies sharing a render)
and `fade_layers::thirteen_simultaneous_fades_each_fade_as_one_layer` (test 3).
The presence tests that pinned the fallback now hold a fade to one layer behind
sixteen others. lumina's goldens are unchanged. Two of lumina-ui's had recorded
the bug: `aqua_buttons` lacked the highlights of its hovered and focused
buttons and of Delete — the five layers main skipped there, logged by a probe
— and `aqua_button_truncated` those of its primary buttons. Both were
regenerated with the highlights drawn.

Still open, in the open-gaps ledger: the alpha-mask arm's pool failure (below)
and the odd-origin layer corners (*Interactions*), whose fix now costs only
render time.

The handover as written follows.

## The symptom (verified)

A frame in which more than four filter layers must be rendered (rather than
served from the layer cache) draws only the first four. The rest are skipped
and their content is missing from the frame:

```text
8 blurred boxes, one tree, three consecutive frames (headless, 1x):
frame 0: [Y, Y, Y, Y, n, n, n, n]
frame 1: [Y, Y, Y, Y, Y, Y, Y, Y]
frame 2: [Y, Y, Y, Y, Y, Y, Y, Y]

layer cache (hits, misses): frame 0 (0, 8), frame 1 (4, 4), frame 2 (8, 0)
```

So a static scene fills in four layers a frame — content pops in late — and a
layer that misses the cache every frame (its content animates, it moves by a
sub-pixel amount, its chain animates) never draws while four others ahead of
it miss too. The arm logs `layer filter pool exhausted; skipping filtered
group` at `warn`.

The probe that produced the numbers (put it in `tests/`, run with
`cargo test --test <name> -- --ignored --nocapture`, delete it after):

```rust
use lumina::api::{Color, Filter, Position, Style, View};
use lumina::layout::ViewTree;
use lumina::{HeadlessConfig, HeadlessContext};

#[test]
#[ignore = "requires GPU backend"]
fn probe() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(900, 120)))
        .expect("ctx");
    let boxes = (0..8).map(|i| {
        View::new().style(
            Style::new()
                .position(Position::Absolute)
                .left(10.0 + i as f32 * 100.0)
                .top(30.0)
                .width(50.0)
                .height(40.0)
                .background(Color::srgb(0.9, 0.1, 0.1))
                .filter(Filter::Blur(2.0)),
        )
    });
    let root = View::new()
        .style(Style::new().width(900.0).height(120.0))
        .children(boxes.collect::<Vec<_>>());
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(900.0, 120.0).expect("layout");
    for frame in 0..3 {
        let pixels = ctx
            .render_clipped_view_tree(&tree, wgpu::Color::BLACK)
            .expect("render");
        let drawn: Vec<bool> = (0..8)
            .map(|i| pixels[((50 * 900 + 30 + i * 100) * 4) as usize] > 100)
            .collect();
        let stats = ctx.compositor_mut().take_layer_filter_cache_stats();
        println!("frame {frame}: {drawn:?} (hits, misses) = {stats:?}");
    }
}
```

Who meets it: any screen with five or more `filter()`ed elements whose layers
miss together. lumina-ui's gel/Aqua buttons give every button blurred
highlight layers (`highlight_view` in `src/widgets/button.rs`). The
`aqua_buttons` golden renders a single frame on main without the warning; its
highlight layers have identical styles and sizes on every button, which is
consistent with them sharing one cached render within the frame (not verified
directly). (2026-10-05: wrong. The warning has no subscriber in lumina-ui's
harness; a probe on main showed the scene renders eighteen layers and skips
five, so its baseline lacked those buttons' highlights. See *Outcome*.) The same golden lost its shine when an unrelated change gave equal
layers different cache keys (see "Interactions").

## How it happens (read in code)

- `LAYER_POOL_TARGETS` (12) and `TARGETS_PER_FILTER` (3) in
  `src/compositor/compositor.rs`: the pool holds twelve targets a frame; a
  filter layer takes three (its subtree target and two ping-pongs for the
  chain), a fade layer one.
- `ViewTreeTargetPool::acquire_exact` (`src/compositor/resources.rs`) refuses
  once `active` reaches `max_active`, and nothing returns a target to the pool
  until `reset()` at the end of the frame (the `needs_filter` block after the
  draw loop in `render_clipped_quads`). So the cap counts every layer
  rendered in the frame, not the layers in flight at once.
- The filter arm in `render_clipped_quad_groups` tries
  `layer_filter_cache.get` first; a hit takes no pool target. On a miss it
  acquires, renders the subtree, runs the chain, copies the result into a
  cache-owned texture (`LayerFilterCache::allocate` +
  `encode_copy_opaque_isolated`) when the group has a key, and composites.
  When `acquire_exact` refuses, the group is skipped: the arm's comment says
  this is deliberate ("skipped with a warning rather than rendered wrong").
- Fades have a fallback that filters lack: `fit_fade_regions` counts filters
  at three targets each, gives each fade region one of what remains, and
  premultiplies the surplus — the per-primitive fade — so mass fades degrade
  instead of dropping content.

## Why the scratch can be returned early (read in code, verify before relying)

A layer's three pool targets are scratch. After its composite is recorded,
nothing later in the frame reads them:

- the finished image is either copied into the cache's own texture or
  composited straight from the scratch, both inside the layer's arm
  iteration;
- filtered text is staged up front only as instance ranges (the "Filtered
  text" block that fills `filter_text_plain` / `_styled` / `_sdf`) and drawn
  inside the arm, between the layer's quad pass and its chain;
- the chain passes (`BlurPipeline`, `ColorMatrixPipeline`,
  `DropShadowPipeline`) build their uniforms fresh per encode
  (`create_buffer_init`), so no later `queue.write_buffer` overwrites an
  earlier layer's parameters.

All passes are recorded into one encoder and execute in order, so the next
layer may render into the same textures. Check the per-layer frame uniforms
(`write_frame_uniforms` returns an offset — confirm every layer gets its own
slot) and the filter-over-backdrop sub-pass before relying on this.

## Options

**A. Return a layer's targets as soon as its composite is recorded.** The cap
then bounds scratch in flight — one layer's three targets — and any number of
layers fits a frame. Needs a release call on the pool and an eviction rule for
`available` (it would otherwise keep one target per size ever seen): keep it
bounded by count or bytes, most recently used first. `fit_fade_regions` then
has nothing to fit for pool reasons; its surplus path stays only if B keeps a
real failure case for it.

**B. Degrade instead of skip when a target truly cannot be had** (allocation
refused, a layer past the device's texture limit): draw the subtree inline,
unfiltered, and log once. Content never vanishes; the filter is lost. Mirrors
the backdrop-region budget's rule: over budget degrades, never aborts.

**C. Raise `LAYER_POOL_TARGETS`.** Moves the cliff, does not remove it.
Rejected.

**Recommendation: A, then B.** A removes the cap for every real scene; B is
the floor for the cases A cannot cover.

> 2026-10-05: B was built as a cut, not a degrade — the layer past the texture
> limit keeps its filter, cut to what shows. See *Outcome*.

## Related, found on the way (verified)

- **The layer cache key changes with layout fields that do not change the
  texels.** `layer_filter_cache_key` (`src/compositor/clip_planning.rs`)
  hashes each quad's position relative to the layer origin — translation
  already cancels — and its `Style::visual_hash`, which includes width,
  margins and insets (`inset_left` and friends). The probe's eight identical
  boxes, placed by different `left` values, have eight different keys and
  never share a render. A key built from the drawn appearance only would let
  translated copies share. Independent of A; worth doing with it. (2026-10-05:
  done — the key hashes `Style::paint_hash`.)
- **The alpha-mask arm fails the whole frame when its pool runs out:**
  `alpha mask target pool exhausted` is returned as `CompositorError`, twice
  (scene arm and layer-target arm). Its cap is 64
  (`DEFAULT_MAX_ALPHA_MASK_TARGETS`), so it is far off, but the policy is the
  opposite of B.
- **The isolation pool** (shared-element sums, `POOL_CAPACITY` 24) skips a
  morph fragment when exhausted — the same hold-to-frame-end shape as the
  layer pool. (2026-10-05: its capacity follows a bound upstream — two
  targets for each of the ten concurrent morphs the shared-element band
  allows, plus slack — so it has no open-ended cliff; left as is.)
  (2026-10-08: wrong. The band does not bound morphs: `morph_z_base` clamps
  the index, and morphs past the tenth share the last sub-band and still
  render. Past twelve two-layer sums in a frame the pool skips fragments.
  See `docs/analyses/LIMITS_AUDIT_2026-10-08.md`, L5.)

## Interactions

- **Odd-origin layer corners** (open gap): a layer starting on an odd device
  pixel draws corner pixels up to ~12 levels off, because the SDF shader's AA
  width is a derivative over 2×2 pixel blocks. Placing layers on even pixels
  fixes it exactly, but equal layers on odd and even pixels then get different
  cache keys — tried 2026-10-05, it pushed `aqua_buttons` over this cap and
  the buttons lost their shine, so it was reverted. Once A lands, that fix
  costs only render time; revisit it then. `fade_layers.rs`' fractional-clip
  scene runs at 1× only until it does.

## Tests to write first

All headless, in `tests/features/`, failing on main:

1. Eight filter layers with distinct content all draw on the first frame
   (sample each layer's centre).
2. The same eight with a chain that changes every frame (a blur radius from
   the frame index) all draw on every frame — the never-draws case.
3. Thirteen fade layers all fade as layers, not premultiplied: reuse
   `fade_layers.rs`' group-blend assertion with overlapping translucent
   children, where the two routes differ.

Then: every lumina golden binary, lumina-ui's whole suite against the branch
(the Aqua and gel goldens in particular), and `filter_identity` / `fade_layers`
at all three scales.
