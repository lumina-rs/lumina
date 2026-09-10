# Scroll Blit Z-Band — Implementation Plan

**Status:** COMPLETE on `scroll-blit-order` (2026-09-10) — built as designed; see the note at the end.
**Consumer:** any fixed chrome drawn over a `cache_scroll_content` container — the scroll
story's dot navigation, a floating action button over a list, a toolbar that overhangs a
page — and, by contract, every consumer of the content-layer cache's master invariant.

## Problem

The clipped path renders in phases: main-tree quads in z-band 0 (Phase 0a), fresh scroll
containers into their RTTs (0b), **every** container's texture blitted over the scene (0c),
then text band 0, then the upper bands (quads lifted above a text z, each followed by its
text). Bands are cut only by text z values that have a quad strictly above them
(`z_band::compute_cuts`). A main-tree quad with a `z_index` above a cached container
therefore paints in band 0, *before* the container's blit, unless some unrelated text cut
happens to lift it — the blit always wins the overlap. Scene order and `z_index` are both
ignored at exactly one seam, and it is the seam the cache plan promised would be invisible
("a frame rendered through the cache must be indistinguishable from the same frame rendered
fresh"). Headless renders the container inline and never shows it.

Observed 2026-09-10: `lumina-ui/examples/scroll_story.rs`'s dot navigation, an absolute
sibling after the page scroller with `z_index(1.0)`, was covered by every section scrolling
under it. `cache_content(false)` on the page is the current workaround.

## Design

A container's blit is an item with a z like any quad: the container view's effective z at
scene-walk time. It joins the band arithmetic on the same terms as text.

1. **`ScrollContainerInfo` gains `z: f32`**, the container's `effective_z` (`parent_z +
   z_index`), set at both emit sites in `view_tree_scene.rs` (the main walk and the
   descendant collector, which gains a `parent_z` parameter). Cached fragments already store
   the infos they replay, so the value survives a skipped subtree.
2. **Container z values are cut candidates** for the main phase: `compute_phase_cuts` takes
   the infos and chains their z into the text-z stream of `compute_cuts`. A cut still needs
   a main quad *strictly above* it, so a scene where nothing is lifted above a container
   keeps its bands (and its byte-identical output).
3. **Each container blits in its band**, `band_of(&cuts.main, info.z)`: after quad band *k*,
   before text band *k*. Band 0 keeps today's structure (0a → blits → text 0); the upper-band
   loop becomes quads *k* → blits *k* → text *k*. The area-descending order among containers
   is kept within a band. Ties go to the blit (a main quad at exactly the container's z
   stays beneath it, as before).

Nothing changes for headless, screen layers, shared elements, or overlays: containers are
main-tree only (their keys are stripped everywhere else).

## Tests

- `z_order.rs`: a main-tree quad at z 1 overlapping a cached container (floor at z 0) is
  visible over the blit; a main-tree quad at z 0 overlapping it is not (tie stays beneath).
  Behavioural pixel assertions through `render_clipped_groups_cached`, like the existing
  banding tests.
- `z_band` / `clip_planning` unit test: a container z with a quad above it produces a cut;
  without one it does not.
- Full lumina visual suite unchanged; `content_layer_cache` feature tests unchanged.
- `scroll_story` runs with `cache_content` back at its default and the dots stay on top.

## As built

Built as designed. The blit loop moved out of `render_clipped_quads` into
`Compositor::blit_scroll_containers`, called once for band 0 after Phase 0a and once per
upper band between that band's quads and its text. Without the `text` feature the main
cuts come from container z values alone (`compute_cuts` is no longer text-gated).
`scroll_story`'s page runs with content caching back at its default; its dot navigation
stays above the sections with `z_index(1.0)`.

Two `features` tests fail on `main` before and after this change, unrelated to it:
`shared_element::hero_rides_above_both_screens_of_a_push` (index out of bounds in the
screen-layer phase, `text_plan.plain[phase]`) and `rtt::golden_rtt_scaled_button` (652 px).
