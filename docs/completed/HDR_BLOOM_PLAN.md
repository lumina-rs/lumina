# HDR Threshold Bloom

> **Status:** COMPLETE — landed on `main` 2026-09-08 (branch `hdr-bloom`).
> Built as planned except for three as-built decisions, recorded here because
> the plan below is the historical record and is otherwise unchanged:
>
> 1. **The composite happens in the tonemap pass, not in place.** The plan
>    had the last upsample add bloom back into `hdr_intermediate`. As built,
>    the chain's mip 0 *is* the bloom texture and `tonemap.wgsl` samples it
>    (`bloom_intensity` uniform, binding 3, a 1x1 black texture when bloom is
>    off). Reason: the headless harness renders to the scene target from many
>    call sites and reads it back on demand; an in-place composite would
>    double-bloom every second readback, whereas a resolve-time add is
>    idempotent. It is also cheaper (no full-resolution additive pass) and
>    what UE/Unity do.
> 2. **Brightness is the largest channel, not luminance.** A saturated 3x red
>    has luminance 0.64 and would never bloom at the default threshold, which
>    contradicts "only > 1.0 energy blooms" for any coloured emitter. The knee
>    curve is exactly the one specified.
> 3. **One `HdrResolve` stage drives both the `Renderer` and a new headless
>    HDR mode** (`HeadlessConfig::hdr()`): the scene composes to
>    `Rgba16Float` and `read_pixels` resolves it — bloom then tone mapping —
>    to sRGB. Goldens therefore exercise the exact present path; the tonemap
>    pass gained its first GPU coverage in the process.
>
> Slices 1–5 all landed; see `tests/visual/bloom.rs`, `tests/golden/bloom/`,
> and `hdr_demo` (**B** toggles bloom).
>
> **Created:** 2026-07-21
> **Repos touched:** `lumina` only
> **Feature gate:** `hdr` (bloom is meaningless without the `Rgba16Float`
> intermediate — no gate of its own)
> **Unblocks:** `EMISSIVE_TEXT_PLAN.md` (explicitly "blocked on HDR/bloom"),
> the tidepool ecosystem demo (light shafts, sun glow, bright fish), any
> light-heavy scene that today fakes glow with additive quads + blur layers.

## Problem

Lumina renders HDR (`Rgba16Float` intermediate, ACES/Reinhard/Passthrough
tone mapping) but has **no bloom**: colors above 1.0 tone-map to bright pixels
with hard edges instead of blooming into their surroundings. Every glow in
the codebase today is faked — additive quads, blurred gradient lozenges, SDF
outline halos. A real threshold bloom is the missing primitive: extract
above-threshold energy, blur it across a progressively downsampled chain,
and add it back before tone mapping. `grep` confirms no emissive/bloom
concept exists anywhere in `src/` — nothing marks emitters, so a luminance
bright-pass is the correct extraction mechanism.

## Where it slots (as-built frame flow)

Everything happens in `Frame::present()` (`src/backend/renderer.rs:3569`).
Under the `hdr` feature the whole frame — both render paths, all z-bands,
backdrop effects, text, IME overlay — is composed into
`renderer.hdr_intermediate` (`Rgba16Float`, created at `renderer.rs:756`,
resized at `renderer.rs:946–955`) before the tonemap pass
(`renderer.rs:3850–3868`) resolves it to the swapchain.

```
compose scene → hdr_intermediate            (renderer.rs:3754–3845)
★ BLOOM: hdr_intermediate → bright pass → down/up chain
         → additive composite back into hdr_intermediate
tonemap: hdr_intermediate → swapchain       (renderer.rs:3850–3868, unchanged)
```

Insertion point: `renderer.rs:3846`, between the IME text pass and the
`#[cfg(feature = "hdr")]` tonemap block. This works identically for the
SDR-tonemapped case and the HDR-surface Passthrough case — the tonemap pass
runs in both, so bloom always lands before it. `hdr_intermediate` is
sampleable (`RENDER_ATTACHMENT | TEXTURE_BINDING`, `render_targets.rs:507`,
`525–526`), and every pipeline already targets it, so the write-back
composite needs no usage or format changes.

Tone mapping itself is untouched. Bloom is a scene-space effect; the
existing operators consume the bloomed intermediate exactly as they consume
it today.

## Architecture decisions

1. **Own config type, own uniform struct.** `BloomConfig` in a new
   `src/api/bloom.rs`; `BloomUniforms` in the pipeline. Nothing rides in
   `HdrConfig` or `TonemapUniforms` — `TonemapUniforms.output_color_space`
   and friends are for color, not for smuggling bloom params (semantic
   placement rule). Plumbing follows the `HdrConfig` template exactly:
   `Renderer::set_bloom_config(BloomConfig)` / `clear_bloom_config()` /
   `bloom_config()` (field store beside `hdr_config`, `renderer.rs:977`
   pattern), read at present time. Default: no bloom — `Option<BloomConfig>`
   `None`, zero cost when unset (same contract as `set_output_filter`).

   ```rust
   pub struct BloomConfig {
       /// Linear-luminance threshold, applied to exposure-scaled color.
       pub threshold: f32,      // default 1.0 — only >1.0 (HDR) energy blooms
       /// Soft-knee half-width as a fraction of threshold (0 = hard cutoff).
       pub knee: f32,           // default 0.5
       /// Strength of the additive composite.
       pub intensity: f32,      // default 0.15
       /// Cap on chain depth; actual depth also limited by viewport size.
       pub max_mip_levels: u32, // default 5
   }
   ```

2. **Threshold operates on exposure-scaled linear luminance.** The tonemap
   shader applies `2^exposure_ev` (`tonemap.wgsl:71`); the bright pass must
   apply the *same* scale before thresholding so bloom tracks perceived
   brightness — otherwise changing exposure silently re-tunes every bloom
   threshold in the scene. `BloomUniforms` carries the exposure factor;
   `Frame::present` reads it from the live `HdrConfig`. Linearity is free by
   construction: `BlendSpace::of_format(Rgba16Float) → Linear`
   (`blend_space.rs`), and `BlendSpace::Srgb` is rejected under the `hdr`
   feature (`renderer.rs:655–663`), so bloom can never see gamma-encoded
   values. Soft knee is the standard quadratic:
   `contribution = max(l − t, clamp(l − t + k, 0, 2k)² / 4k) / max(l, ε)`,
   fully branchless.

3. **Dedicated renderer-owned mip chain, not a pool.** Bloom is a
   full-viewport singleton, so the `RegionBlurPool` / `ViewTreeTargetPool`
   machinery is the wrong shape. A `BloomChain` (new, in
   `src/backend/render_targets.rs` beside `RenderTarget`) owns
   `min(max_mip_levels, floor(log2(min_dim)) − 3)` `Rgba16Float` textures at
   ½, ¼, ⅛… viewport resolution (base mip is half-res — bright pass and
   downsample fuse into one pass, standard practice and halves the cost).
   Created lazily on first bloomed frame, rebuilt on resize alongside
   `hdr_intermediate` (`renderer.rs:946–955`), dropped by
   `clear_bloom_config()`. `DualFilterPipeline`'s `MipPyramid`
   (`dual_filter.rs`, `MAX_MIP_LEVELS = 5`, resolution-keyed rebuild) is the
   in-repo prototype for this shape — and its per-region-chain comment
   (`dual_filter.rs:70–79`) documents why **each mip level must be its own
   texture**: ping-ponging one texture through deferred render passes is the
   classic clobber.

4. **New `BloomPipeline`, three entry points, one shader.**
   `src/backend/pipelines/bloom.rs` + `src/backend/shaders/bloom.wgsl`:
   - `fs_bright_downsample` — sample `hdr_intermediate` with the 13-tap
     (Jimenez) or 5-tap downsample filter, apply threshold+knee. Writes mip 0.
   - `fs_downsample` — mip N → N+1.
   - `fs_upsample` — 9-tap tent upsample, **additive blend
     (`ONE`/`ONE`) onto mip N−1**, walking back up the chain.
   - Final upsample targets `hdr_intermediate` itself with
     `src_factor: ONE, dst_factor: ONE`, color scaled by `intensity` — the
     composite is just the last upsample step, no extra pass.
   Fullscreen-triangle vertex shader copied from `tonemap.wgsl:38`; fresh
   per-encode uniform buffer + bind group per pass, exactly the
   `TonemapPipeline::encode` pattern (`tonemap.rs:167,181–205`) — this
   sidesteps both the deferred-write clobber and the bind-group
   stack-address aliasing hazard by construction. Pipeline lives as a lazy
   `Option` on the renderer beside `hdr_tonemap` (it is renderer post-process
   machinery, not compositor scene machinery — `CompositorResources` is the
   wrong home).

5. **Full-frame damage semantics.** Bloom re-runs whenever a frame presents;
   it sits outside the plan/damage machinery (`executor.rs` blur caches are
   per-region and unaffected). If damage tracking ever gates the final
   present-time composition, bloom must count as full-frame damage — record
   that constraint as a comment at the insertion site.

## WGSL / WebGPU constraints (checked, not assumed)

- **Branchless bright pass.** `textureSample` unconditional, threshold via
  `max`/`clamp` arithmetic — never `if lum > t { sample }` (uniform control
  flow rule; house pattern in `tonemap.wgsl:67` and `blur.wgsl` `tap()`).
- **`Rgba16Float` on WebGPU** is core-spec color-renderable, blendable, and
  filterable (no `float32-filterable` needed). Additive `ONE`/`ONE` blending
  into it and linear-filtered sampling of it (the upsample taps) both work
  on `wasm32` — no gating beyond the existing `hdr` cargo feature.
- Uniforms only (threshold/knee/intensity/exposure/texel_size) — no storage
  buffers, so the `vec2`-in-storage alignment rule is moot; `vec2<f32>
  texel_size` in a uniform matches `BlurUniforms`/`KawaseUniforms` precedent.
- No integer vertex outputs (fullscreen triangle), so no
  `@interpolate(flat)` concerns.

## Slices

Each slice compiles clean, full golden suite passes, one commit. Update this
section per commit (clipped-backdrop-plan workflow: slice N's completion
hash lands in slice N+1's commit).

- [ ] **Slice 1 — API + plumbing, no-op.** `src/api/bloom.rs`
  (`BloomConfig` + defaults + doc examples), re-export, renderer field +
  `set_bloom_config`/`clear_bloom_config`/`bloom_config`, all
  `#[cfg(feature = "hdr")]`. Unit tests: defaults, config round-trip.
  Renders identically with bloom set (nothing consumes it yet).
- [ ] **Slice 2 — Threshold/knee math, CPU-mirrored.** `bloom.wgsl` bright
  -pass function + Rust mirror with unit tests (tonemap.rs:271+ pattern):
  hard-cutoff at knee=0, continuity at `l = t ± k`, monotonicity, zero below
  threshold, exposure-scale invariance (`threshold(c, t, ev)` ≡
  `threshold(c·2^ev, t, 0)`).
- [ ] **Slice 3 — `BloomChain` + `BloomPipeline`, encode wired.** Chain
  construction/resize/teardown; bright-downsample → downsample* → upsample*
  → additive composite encoded in `Frame::present` at `renderer.rs:3846`.
  Behavioral test: chain depth for viewport sizes (128px → shallow, 4K →
  capped at `max_mip_levels`); resize rebuilds; `None` config encodes zero
  passes.
- [ ] **Slice 4 — Goldens.** `tests/visual/bloom.rs`: (a) single >1.0 swatch
  on dark field — halo present, radially decaying, energy centered; (b)
  sub-threshold scene — golden byte-identical with bloom on vs off (the
  zero-leak invariant); (c) bloom over **text** with an HDR-bright element
  behind it (render fixtures must carry text — fixture rule); (d) intensity
  0 ≡ off. Visually inspect the PNGs, don't trust "it runs".
- [ ] **Slice 5 — `hdr_demo` integration + docs.** Bloom toggle + threshold/
  intensity keys in `examples/effects/hdr_demo.rs`; capture via
  `./scripts/capture_example.sh hdr_demo` and inspect. CLAUDE.md
  implementation-status touch-up. Strike the "no bloom pass" line from the
  tidepool demo's missing-primitives list when that plan is written.

## Non-goals

- **Per-element emissive tagging / bloom masks** — the bright pass is
  scene-wide by design; emitters opt in by exceeding threshold. Emissive
  *text* styling is `EMISSIVE_TEXT_PLAN.md`'s scope, riding on this.
- **SDR bloom** (fake bloom below 1.0 via lowered threshold is possible but
  configuring it is the author's choice, not a separate code path).
- **Lens dirt, anamorphic flare, temporal smoothing** — decoration, not the
  primitive. Revisit on demand signal only.
