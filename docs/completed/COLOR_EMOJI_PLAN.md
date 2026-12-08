# Color Emoji Plan

> **Status:** COMPLETE (shipped in `33e0c572`: Phase A RGBA color-glyph lane, Phase B COLRv1 sidecar behind `color-fonts`, Phase C `Noto Color Emoji` fallback)
>
> **Problem:** Lumina renders every color emoji as garbage or blank. Two
> independent gaps, verified 2026-07-19 against real bytes and source:
>
> 1. **Ours:** the glyph atlas is `R8Unorm` (`src/text/atlas.rs:244`) and
>    no prepare path inspects `SwashImage.content` — yet cosmic-text's
>    `SwashCache::get_image_uncached`, the call we make on an atlas miss, returns RGBA
>    `Content::Color` images for CBDT/sbix bitmap strikes and COLRv0
>    layered glyphs. We'd upload RGBA bytes as an alpha mask.
> 2. **The stack's:** swash has no COLRv1 (paint graphs, gradients) — and
>    Google's css2 CDN serves Noto Color Emoji to browsers as *pure*
>    COLRv1: measured `COLR version=1, baseGlyphRecords=0` — zero v0
>    fallback layers, so swash produces blank glyphs. This is the same
>    live bug that blanks emoji across COSMIC desktop
>    (pop-os/cosmic-epoch#2546).
>
> **Solution shape:** a color-glyph lane beside the mask lane (RGBA atlas
> + dedicated pipeline, mirroring the existing vibrant-text lane), fed by
> two rasterization sources: swash's existing color output (CBDT/sbix/
> COLRv0) and a COLRv1 sidecar built on ttf-parser's `colr::Painter`
> traversal + tiny-skia raster — both already in or adjacent to the tree.
> Shaping stays cosmic-text; no text-stack migration.
>
> **Relationship to `ON_DEMAND_FONT_FALLBACK_PLAN.md` (completed):** that
> plan excluded emoji "until COLR/CBDT rendering support exists in the
> swash path." The premise was imprecise — CBDT/COLRv0 support already
> exists in the swash path; what's missing is our RGBA plumbing and a
> COLRv1 renderer, neither of which needs to wait on swash. Its fetch
> pipeline already handles the emoji slices end-to-end (the engine plans
> them, wuff decodes them, fontdb accepts them); Phase C here is one
> family-table entry away from emoji auto-resolving like CJK does.

---

## Design Principles

1. **One shaping path.** cosmic-text shapes everything, emoji included
   (ZWJ sequences and skin-tone modifiers are GSUB ligatures the shaper
   already applies when the font provides them). Color enters only at
   rasterization time.
2. **Color glyphs are a lane, not a mode.** The codebase already runs
   plain/styled/vibrant text as parallel instance buffers with per-batch
   ranges and their own pipelines. Color glyphs become the fourth lane —
   same `TextInstance` layout, own buffer, own pipeline, own atlas. No
   flags smuggled into existing structs, no branching in the mask shader.
3. **A color atlas is not the glyph atlas.** Mask glyphs stay `R8Unorm`
   (memory: 4096² = 16 MiB). A separate, smaller RGBA atlas holds color
   bitmaps. Converting the shared atlas to RGBA would 4× every Latin and
   CJK mask for the benefit of a few hundred emoji — rejected.
4. **Verify the renderer before building on it.** Phase B starts with a
   validation gate on ttf-parser's COLRv1 traversal (B.0), per the
   validate-assumptions rule. skrifa is the named fallback if it fails.
5. **Pay only when used.** COLRv1 rasterization is feature-gated
   (`color-fonts`); the RGBA lane itself is part of `text` (it fixes
   CBDT/COLRv0 fonts users already load, and idles at zero cost when no
   color glyph exists).

---

## Current State (verified 2026-07-19)

- `GlyphAtlas` (`src/text/atlas.rs`): single `R8Unorm` square texture,
  shelf-packed, grow + LRU + generation counter.
- Prepare paths (`renderer.rs:1217`, `:1335`, `:1489`) consume
  `image.data` without checking `image.content`; swash `Content` is
  `Mask | SubpixelMask | Color` (RGBA).
- cosmic-text 0.19 `SwashCache` scaler sources: `ColorOutline(0)` (COLRv0,
  palette 0), `ColorBitmap(BestFit)` (CBDT/sbix), then `Outline`. Color
  images arrive as straight-alpha RGBA.
- swash 0.2.10 has COLRv0 + CPAL (`scale/color.rs`) and CBDT/sbix + PNG
  (`scale/bitmap/`); no COLRv1 anywhere.
- ttf-parser 0.25 (already transitive via fontdb) ships a COLRv1
  `colr::Painter` trait with linear/radial/sweep gradients and paint
  traversal (`tables/colr.rs:679`).
- tiny-skia 0.12 (already in-tree behind `svg` via resvg) rasterizes
  paths with linear, radial, **and sweep** gradients, premultiplied.
- Vibrant text shows the full lane pattern to mirror: pipeline
  (`backend/pipelines/vibrant_text.rs`), shader, per-frame buffer,
  `TextBatchRange.vibrant` slot, accumulation fn in
  `compositor/render/text_helpers.rs`.
- Google css2 → Noto Color Emoji: 10 woff2 slices (~700 KB each), tables
  `COLR(v1) CPAL GSUB glyf ...`, no CBDT; wuff decodes them; ttf-parser
  counts 288 color glyphs in slice 0.
- Fallback exemptions already correct for emoji input: VS16 (U+FE0F) and
  ZWJ never report as missing coverage; base emoji codepoints do.

---

## Phase A — RGBA Color-Glyph Lane

Unlocks every CBDT, sbix, and COLRv0 font with no new font technology.
After this phase, `load_font(twemoji_colrv0)` renders emoji.

### A.1 `ColorGlyphAtlas`

`src/text/color_atlas.rs`: structurally a sibling of `GlyphAtlas` —
shelf packing, growth, LRU, generation — with two deliberate differences:

- Format `Rgba8UnormSrgb`; glyph bytes are **premultiplied on upload**
  (swash emits straight alpha; tiny-skia emits premultiplied natively;
  normalize to premultiplied because the text blend states expect it and
  the scroll-cache work already documented the straight-alpha fringe
  failure mode).
- Defaults 512² → max 2048² (4 MiB → 16 MiB RGBA). Emoji glyph counts
  are small; a dedicated builder knob mirrors `glyph_atlas_max_size`.

Shared shelf-packing internals should be extracted rather than copied if
the extraction is clean; if it isn't, duplication of ~100 lines beats a
premature abstraction — decide at implementation with the code open.

### A.2 Content dispatch in prepare

Each prepare path branches on `image.content`:

- `Mask` — today's path, mask atlas, unchanged.
- `Color` — premultiply, upload to the color atlas, emit the instance
  into the **color lane** buffer with the color atlas' UVs.
- `SubpixelMask` — collapse to alpha (extract one channel); subpixel AA
  is not part of our pipeline and no bundled source produces it.

The glyph→lane decision is cached alongside the atlas entry so cache
hits skip the branch.

### A.3 Color text pipeline + lane plumbing

Mirror vibrant text end to end:

- `backend/shaders/color_text.wgsl`: sample RGBA, multiply by instance
  alpha only (`color.a` carries fades/presence animation; `color.rgb` is
  ignored — emoji are not tinted), apply the same clip-rect logic as
  `text.wgsl`.
- `ColorTextPipeline` bound to the color atlas view.
- Per-frame `scaled_color_text_buffer` + GPU instance buffer (same
  capacity policy as the vibrant buffer).
- `TextBatchRange` gains a `color` slot; every render path that consumes
  batch ranges (simple, feedback, backdrop, RTT — enumerate at
  implementation, completion criterion #1) draws the color lane at the
  same z position as its sibling text draws.
- `CachedInstances` in the text instance cache gains a `Color` variant;
  the content hash needs no change (lane is derived, not styled).

### A.4 Interactions pinned down

- **SDF path (`text-sdf`)**: color glyphs are bitmaps; they bypass SDF
  and always render through the color lane. Document on the SDF API.
- **Styled text (outline/shadow) and vibrant text**: effects do not
  apply to color glyphs; a styled run containing emoji renders its mask
  glyphs styled and its emoji plain. (Browser text-shadow behavior for
  emoji is a named non-goal — see Out of Scope.)
- **Scale factor / text_scale**: color bitmaps rasterize at
  `font_size × scale_factor` like masks; `text_scale` animation scales
  the quad (accepting softness mid-animation, same as masks).

### Phase A tests

- Unit: `Content::Color` image lands in the color atlas, correct UVs,
  premultiplied bytes (probe a pixel with known straight-alpha input).
- Unit: mixed mask+color line produces instances in both lanes with
  matching z and positions.
- Golden (mandatory): a line mixing Latin + emoji from a checked-in
  COLRv0 or CBDT subset fixture (candidates, smallest OFL-compatible
  wins: a nanoemoji-built COLRv0 subset of a few Noto glyphs, or a CBDT
  subset; acquisition is an implementation task — the fixture must stay
  small, tens of KB, license file alongside).
- No-color regression: text-only scenes produce zero color-lane
  instances and never bind the color atlas (assert via upload summary).

---

## Phase B — COLRv1 Sidecar (feature `color-fonts`)

Unlocks the font Google actually serves. Gated because it adds a raster
dependency; without the feature, COLRv1-only fonts degrade to blank
glyphs exactly as today (never garbage — Phase A's dispatch already
routes their empty swash output away from the mask atlas).

Dependencies: `tiny-skia` (direct, default-features off; pure Rust,
already compiled into `svg` builds) and `ttf-parser` promoted from
transitive to direct (it already builds in every text build via fontdb —
zero new code in the tree).

```toml
color-fonts = ["text", "dep:tiny-skia"]  # ttf-parser is unconditional under text
```

### B.0 Validation gate (before any pipeline work)

A standalone unit test rasterizes known glyphs from the checked-in
COLRv1 fixture through `ttf_parser::colr::Painter` + tiny-skia and
asserts non-trivial RGBA output (multiple distinct colors, gradient
present). This proves traversal completeness — composites, clip boxes,
palette resolution, all three gradient types — on the exact font class
we target. If ttf-parser's traversal has gaps, the fallback is skrifa's
`ColorPainter` (Google's own COLRv1 implementation, pure Rust) behind
the same rasterizer trait; the pipeline above B.0 is unaffected either
way. Do not skip this gate: this plan's predecessor was bitten twice by
"the decoder handles the files I sampled."

### B.1 `ColorGlyphRasterizer`

`src/text/colr.rs`: implements `ttf_parser::colr::Painter` over a
`tiny_skia::Pixmap`:

- transform stack → `tiny_skia::Transform`
- solid fills from CPAL palette 0 + alpha
- linear/radial/sweep gradients → the matching tiny-skia shaders,
  honoring extend modes
- composite modes → nearest `tiny_skia::BlendMode` (COLRv1's modes are a
  superset; map the exotic ones to `SourceOver` and log at trace — Noto
  uses src-over overwhelmingly)
- clip box (when present) sizes the pixmap; otherwise the glyf bounding
  box at the target pixel size

Output: premultiplied RGBA at `font_size × scale_factor`, entering the
color atlas through the same upload as Phase A. Rasterization results
cache under the same key discipline as swash images (font id + glyph id
+ size bits), so re-shaping costs nothing.

### B.2 Prepare integration

Order per glyph: swash image first (covers masks, CBDT/sbix, COLRv0).
If swash yields nothing or an empty image **and** `face.is_color_glyph`
reports true, rasterize via B.1. The check is cheap and only runs on the
swash-miss path, so non-emoji text never pays it.

### Phase B tests

- B.0 gate test (above), plus: sweep-gradient glyph renders non-uniform
  angular color (pick a known flag/spiral glyph); composite glyph
  matches reference within tolerance.
- Golden: same mixed line as Phase A's golden but from the COLRv1
  fixture — pins that both sources produce equivalent visual results.
- Fixture: smallest of Google's ten emoji slices that contains the test
  glyphs (real-world bytes, OFL, license alongside; a few hundred KB is
  acceptable for what it buys — it is the exact file class the web
  fallback fetches).

---

## Phase C — Fallback Integration

One table entry plus honesty about gating:

- Add `Noto Color Emoji` to `DEFAULT_FAMILIES` (locale-neutral) covering
  the emoji blocks: U+1F300–1F5FF, 1F600–1F64F, 1F680–1F6FF,
  1F900–1F9FF, 1FA70–1FAFF, 2600–26FF, 2700–27BF, plus the
  regional-indicator pair range U+1F1E6–1F1FF. Compile the entry only
  under `color-fonts` — without a renderer, fetching ~700 KB slices to
  draw blanks is worse than tofu.
- Emoji presentation handling needs no change: VS16 and ZWJ are already
  coverage-exempt; base codepoints report; sequence ligation is the
  font's GSUB doing its normal job post-load.
- End-to-end golden: shape emoji with Inter only (tofu golden), load the
  COLRv1 fixture through `load_font`, reshape (color golden) — the emoji
  twin of the existing `font_fallback` swap pair.
- `docs/reference/FONT_FALLBACK.md`: replace the "no emoji" caveat with
  the `color-fonts` story.

---

## Size & Memory Budget

| Item | Cost | Who pays |
|------|------|----------|
| Color lane (Phase A) | ~0 idle; color atlas allocates lazily on first color glyph (4 MiB start) | apps that load a color font |
| `color-fonts` feature | tiny-skia ~150–250 KiB wasm (already paid by `svg` builds); ttf-parser already in every text build | opt-in |
| Emoji via fallback | one CSS fetch + ~700 KB per used slice, HTTP-cached | users who type emoji |
| Mask atlas | unchanged (`R8Unorm`) | — |

## Rejected Alternatives

- **Convert the main atlas to RGBA:** 4× memory on every mask glyph
  (64 MiB at 4096²) to serve a minority glyph class, and it entangles
  mask and color semantics in one texture. The lane pattern already
  exists; use it.
- **Wait for swash COLRv1:** the gap has been open across the swash
  ecosystem for years (COSMIC's bug is unfixed); nothing suggests it is
  imminent, and the sidecar requires no fork or vendoring.
- **Migrate text stack to Fontations/parley for emoji:** solves a
  glyph-rasterization problem with a shaping-and-layout migration.
  Strategically worth watching (parley/vello/Chrome all run on skrifa;
  ecosystem momentum is real) — but as a separate decision on its own
  merits, recorded in memory, not smuggled in behind emoji.
- **OpenType-SVG glyphs:** third color format, Safari-oriented; resvg
  could in principle rasterize them, but no font we target requires it.
  Named out of scope instead of half-built.

## Out of Scope (named, not stubbed)

- **Emoji in styled text effects** (text-shadow/outline drawing the
  emoji's alpha silhouette, as browsers do). Needs a design decision
  about which effects make sense on color glyphs; the lane split makes
  it addable later without rework.
- **CPAL palette selection / CSS `font-palette` parity.** Palette 0
  only, matching cosmic-text's own default.
- **Subpixel-AA text.** `SubpixelMask` collapses to alpha.
- **sbix-specific Apple quirks** beyond what swash's `BestFit` strike
  selection already handles.

## Phasing Summary

| Phase | Scope | Depends on | Complexity |
|-------|-------|-----------|-----------|
| A | RGBA color atlas + color text lane + content dispatch | — | Medium (the lane touches every render path; the vibrant lane is the map) |
| B | COLRv1 rasterizer via ttf-parser Painter + tiny-skia | A; B.0 gate | Medium |
| C | Emoji entry in fallback family table + e2e golden + docs | A, B | Small |

Phase A is independently shippable and immediately fixes user-loaded
CBDT/COLRv0 fonts. Phase B is where Google-served emoji light up. Phase
C closes the loop: an emoji typed into a wasm form field auto-resolves
from tofu to color, exactly as CJK does today.
