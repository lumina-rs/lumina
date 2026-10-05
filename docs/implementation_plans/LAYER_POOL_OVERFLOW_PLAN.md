# Layer pool overflow: filter layers past the per-frame cap vanish

**Status:** not started. Found and measured 2026-10-05; nothing below is
implemented. This is a handover: the facts are verified as marked, the design
is a recommendation, not a decision.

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
directly). The same golden lost its shine when an unrelated change gave equal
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

## Related, found on the way (verified)

- **The layer cache key changes with layout fields that do not change the
  texels.** `layer_filter_cache_key` (`src/compositor/clip_planning.rs`)
  hashes each quad's position relative to the layer origin — translation
  already cancels — and its `Style::visual_hash`, which includes width,
  margins and insets (`inset_left` and friends). The probe's eight identical
  boxes, placed by different `left` values, have eight different keys and
  never share a render. A key built from the drawn appearance only would let
  translated copies share. Independent of A; worth doing with it.
- **The alpha-mask arm fails the whole frame when its pool runs out:**
  `alpha mask target pool exhausted` is returned as `CompositorError`, twice
  (scene arm and layer-target arm). Its cap is 64
  (`DEFAULT_MAX_ALPHA_MASK_TARGETS`), so it is far off, but the policy is the
  opposite of B.
- **The isolation pool** (shared-element sums, `POOL_CAPACITY` 24) skips a
  morph fragment when exhausted — the same hold-to-frame-end shape as the
  layer pool.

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
