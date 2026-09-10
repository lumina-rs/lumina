# Per-Operation Color Space

**Status:** ✅ ALL PHASES DONE on `color-space` branch (2026-07-13, `ac07f7c` → `0086845`, unmerged)
**Closes:** filter plan §7.3 items 7 (`color-interpolation-filters` override — ✅ built in 4.3) and 11 (gamma-sRGB compositing/interpolation option — gradients done, blend space pending 4.2)
**Prereq reading:** `LAYER_FILTER_BLUR_AND_STACKED_SHADOWS_PLAN.md` §7.3, `CSS_VISUAL_PARITY_AUDIT.md`

**As-built notes (read before starting 4.2):**

1. **4.1 shipped as planned** plus one extra decision: `Style::gradient_color_space`
   promotes simple gradients via the inline path (zero GPU layout change); conic
   promotion shifts the start angle a quarter turn (the simple and multi-stop conic
   samplers measure angles differently — pinned by unit test).
2. **4.3 uncovered and fixed a long-standing inversion.** The blur working textures
   are sRGB-*format* — hardware sampling already returns linear values — but the
   kawase/dual_filter "linear" shader variants decoded those samples again, blurring
   in a super-linear ~γ4.8 space (measured 222 at a black/white edge vs. true
   linear's 188; the mode named "not linear" was the actually-linear one). Same
   double conversion around the composite pass's vibrancy. Fixed: `Linear` = plain
   shaders, `Srgb` = encode-per-tap/decode-result (conversions inverted from the old
   `_linear` variants). All 35 backdrop-family goldens regenerated — new renders keep
   blurred color saturated where old ones washed toward white.
3. **Internal plumbing carries `BlendSpace` end-to-end**, not a bool (revised from
   the original 4.3 sketch): the inversion bug came precisely from bool-meaning
   flips between layers, so `is_linear()` is evaluated only at pipeline-selection /
   uniform-packing sites.
4. **New follow-up (backdrop gamma dilution):** backdrop blur copies the scene into
   globally half-res buffers through the hardware sampler, which mixes texels in
   linear light before the gamma blur runs. `Srgb` backdrop therefore reads ~147 on
   a 50% stripe field instead of pure gamma 128 (layer filters run full-res and hit
   133 ≈ pure). Full-fidelity backdrop gamma needs a gamma-aware downsample blit or
   full-res buffers. Also: per-region `downsample_factor` does not re-size the
   globally allocated blur targets — pre-existing, discovered while measuring.
   *Resolved by `BACKDROP_CONFIG_SEMANTICS_PLAN.md`:* the field is `capture_scale`, it
   sizes the region pool per frame, and `capture_scale(1.0)` is the full-fidelity route
   (a ramped backdrop sets it). At scales below 1 the capture blit still minifies through
   the hardware sampler in linear light.
5. **Verification instrument that works:** 50%-coverage stripe fields (16px stripes,
   σ ≫ period) give position-independent space readouts (linear 188 / gamma 128
   encoded). Edge-midpoint probes don't — the blurred profile sits ~2px off the
   geometric edge (unexplained pre-existing offset), and 1px stripes rasterise to
   flat grey through SDF AA. See `tests/visual/filter_space.rs` module docs.
6. **4.2 shipped derived, not stored.** The blend space is `BlendSpace::of_format(render
   format)` everywhere — `RendererConfig::blend_space` only picks the format strategy
   (`remove_srgb_suffix` vs `add`); compositor, pipelines, and tests derive. Fragments
   gamma-encode output on raw targets via per-pipeline uniform flags (sdf wraps its
   shading in an encoding `fs_main`; text/sdf_text/material carry flags). Filter
   pipelines clamp their conversion requests **internally against their own stored
   target format** (`effective_filter_space`) — under gamma compositing pass-through IS
   gamma filtering, and no call site can get the direction wrong. The mixed-content
   golden's opaque-pixel invariants caught nine missed `SdfFrameUniforms::without_cursor`
   sites the `::new`-only audit overlooked — keep those invariants when adding writers.
7. **4.4 collapsed into one call:** `RendererConfig::css_compat_colors()` =
   `with_blend_space(Srgb)`; filters and simple-gradient defaults follow by derivation
   (browsers interpolate default gradients on encoded values). Explicit spaces on
   inline/advanced gradients are respected in every mode — the authored-linear escape
   hatch under gamma compositing. Capstone: `gel/gel_button_srgb.png` matches the
   browser reference's saturated body and tinted shine; `tests/visual/blend_space.rs`
   computes the gel numbers from the transfer functions ((96,136,211) browser triple,
   (137,165,219) shine stack, integer-exact).
8. **Known v1 gaps under gamma compositing:** backdrop tint/fill colors reach the
   composite shader as linear values (exact for the neutral default tint; colored
   glass tints deviate); vibrant text samples the live backdrop assuming linear
   values. Both need per-shader encode plumbing if a consumer demands them.

## 1. Motivation

Faithful CSS recreations render lighter and less saturated in Lumina than in a browser.
Verified numerically on the gel button: `rgba(0,65,184,.625)` over white produces
`(96,136,211)` in a browser and `(168,174,215)` here. The mechanism is not a bug —
Lumina blends translucent layers and interpolates gradients in linear light (physically
correct, HDR-consistent) while browsers do both on gamma-encoded sRGB values.

Research into how the industry resolved this (sources in §9) yields three conclusions
that shape this plan:

1. **Neither space is "right."** Linear light is physically correct (blur, coverage,
   energy) but perceptually too light on the black↔white axis; gamma-space math is
   physically wrong but accidentally near-perceptual for lightness, because γ≈2.2
   approximates CIE L\*. The industry's fix is neither: CSS Color 4 and Photoshop made
   the space **selectable per operation**, with a perceptual space (Oklab) as the
   quality option and sRGB kept as the compatibility default.
2. **The correct primitive is per-operation choice, not a global toggle.** CSS
   distinguishes *interpolation* space (`linear-gradient(in oklab, …)`,
   `color-mix(in srgb-linear, …)`) from *compositing/filter* space
   (`color-interpolation-filters: linearRGB | sRGB`). Lumina should mirror that split.
3. **Lumina's linear default is the defensible one** — especially for filters, where
   gamma-space blur produces dark fringes. Browser parity is an explicit opt-in, never
   a silent default change, and never per-demo color tuning.

Text is a known sharp edge: with linear blending, black-on-white glyphs render lighter
than on every mainstream platform, which is why macOS/ClearType stem-darken and Skia
warps coverage toward the gamma result. Gamma-space blending will make text *match*
browsers; a contrast/stem-darkening knob for the linear path is out of scope (§8).

## 2. As-built survey

What exists today, verified 2026-07-13:

| Piece | State | Where |
|---|---|---|
| `Color` storage | linear f32, straight alpha; sRGB→linear at construction (LUT / transfer fn) | `src/api/color.rs:317-460` |
| `ColorSpace` enum | `{ LinearSrgb = 0, Oklab = 1 }`, **gradients only**, re-exported at crate root | `src/backend/gradients.rs:93-112`, `src/lib.rs:232` |
| Advanced gradient interpolation | GPU-side in `gradient_sample()`; space read from `GradientDefinition.config[2]` | `gradient_utils.wgsl:177-247`, duplicated in `sdf.wgsl:~1370-1450` |
| Simple 2-color gradient | raw `mix` of `mat.gradient_start/end`, **no space option** | `sdf.wgsl:1854-1863` |
| `Style.inline_gradient` | `Option<Box<GradientDefinition>>` — full gradient without buffer registration | `src/api/style/style.rs:310-317` |
| Blend space | implicit: render through an sRGB-view (`add_srgb_suffix` + `view_formats`) → hardware `ALPHA_BLENDING` decodes/encodes around the blend = **linear blending** | `src/backend/renderer.rs:528-561` |
| HDR path | `Rgba16Float` intermediates, linear by definition, tonemap blit at the end | `render_targets.rs:435-489` |
| Filter space | `BackdropConfig.linear_space: bool` (default `true`), gates decode/encode helpers in blur shaders | `src/compositor/config.rs:339-342`, `kawase.wgsl:86-99`, `dual_filter.wgsl:132-148` |
| Layer-filter chain | always linear; per-op override design-mentioned, unbuilt (§7.3 item 7) | `compositor.rs:6749-7229` |
| Frame uniforms | `SdfFrameUniforms` (48 B) has 3 unused pad words after `debug_mode` | `src/backend/pipelines/sdf.rs:35-53` |
| Naming trap | `Gradient::srgb()` sets `LinearSrgb` — collides head-on with CSS vocabulary, where `srgb` *means* the gamma-encoded space | `gradients.rs:486-489` |

Key mechanical insight: blend space is not a shader concern today — it is a
**texture-view format concern**. Rendering through a non-sRGB view of the same surface
(`remove_srgb_suffix`) makes the hardware blend operate on encoded values, which is
exactly what browsers do. The `view_formats` plumbing for view-format reinterpretation
already exists for the web path (`renderer.rs:554-558`).

## 3. Design

Two enums, matching the two distinct CSS concepts. One exists and gains a variant; one
is new and binary.

```rust
/// Where color *interpolation* happens (gradients; later color-mix and animation).
/// Mirrors CSS Color 4 `<color-interpolation-method>` identifiers.
#[repr(u32)]
pub enum ColorSpace {
    /// CSS `in srgb-linear`. Physically linear light. Lumina's default.
    #[default]
    LinearSrgb = 0,
    /// CSS `in oklab`. Perceptually uniform; best multi-hue gradients.
    Oklab = 1,
    /// CSS `in srgb` — gamma-encoded, the browser-legacy default.
    /// Use for pixel parity with CSS gradients that don't specify a space.
    Srgb = 2,
}

/// Where alpha compositing and filter arithmetic happen.
/// Mirrors SVG `color-interpolation-filters: linearRGB | sRGB`, extended to blending.
#[repr(u32)]
pub enum BlendSpace {
    /// Blend on linear-light values (hardware sRGB views / float targets).
    /// Physically correct; HDR-consistent. Lumina's default.
    #[default]
    Linear = 0,
    /// Blend on gamma-encoded values, as browsers composite SDR content.
    /// SDR-only; mutually exclusive with the `hdr` feature path.
    Srgb = 1,
}
```

`ColorSpace` variants are shader ABI (`config[2]`, WGSL constants) — **append-only,
never reorder**.

Defaults do not change. Lumina stays linear everywhere unless asked; browser parity is
`BlendSpace::Srgb` plus `ColorSpace::Srgb` gradients, packaged as one preset (§4.4).

| Operation | CSS behavior | Lumina today | After this plan |
|---|---|---|---|
| Gradient interpolation | `srgb` unless `in <space>` given | linear only (Oklab opt-in, advanced path only) | per-gradient `ColorSpace`, simple path included |
| Alpha compositing | gamma sRGB (SDR) | linear, implicit in view format | per-renderer `BlendSpace` |
| Backdrop blur | vendor-varying; spec default linearRGB | `linear_space: bool` | `BlendSpace`, same field everywhere |
| Layer filters (blur/matrix/shadow) | `color-interpolation-filters`, default linearRGB | linear, no override | per-chain `BlendSpace` (closes §7.3 item 7) |

## 4. Phases

### Phase 4.1 — Interpolation: `ColorSpace::Srgb` for gradients

The easy half, CPU + WGSL, no format changes.

1. **Enum:** add `Srgb = 2` (`gradients.rs`); update the enum's doc comparison table.
2. **Builders:** replace `Gradient::srgb()` / `Gradient::oklab()` with
   `in_srgb()`, `in_srgb_linear()`, `in_oklab()`, mirroring CSS `in <space>` syntax.
   Delete the old names — pre-1.0, no shims, and keeping `srgb()` while its meaning
   flips from linear to gamma would be a silent behavior change for existing call
   sites. Grep and migrate all callers in the same commit.
3. **WGSL:** `COLORSPACE_SRGB = 2u` and a branch in `gradient_sample()`:
   encode both endpoints (`linear_to_srgb`), `mix`, decode the result. Interpolate
   **rgb only** in encoded space — alpha is never gamma-encoded, mix it linearly.
   Add the transfer-function helpers to `gradient_utils.wgsl` (they exist in
   `material.wgsl:220-236` to copy from). Apply to **both** copies of the sampler:
   `gradient_utils.wgsl` and the duplicate in `sdf.wgsl`. Note the duplication hazard
   in a comment at both sites; shader-source composition to eliminate it is a separate
   concern (§8).
4. **Simple gradient path:** add `Style::gradient_color_space: ColorSpace`
   (default `LinearSrgb`). At scene build, a non-default space upgrades the simple
   2-stop gradient into `Style.inline_gradient` — the existing inline path carries
   `ColorSpace` already, so this is ~20 CPU-side lines and **zero GPU layout change**.
   (Rejected alternative: a `color_space` field on `QuadMaterial` — MaterialBuffer
   layout change, two WGSL struct edits, a new branch in the simple-mix path; ~60
   lines and new ABI for no capability the inline upgrade doesn't give.)
5. **Tests:**
   - Unit: `GradientDefinition.config[2]` packs `2.0` for `Srgb`; builder methods set
     the right variant; simple-path upgrade produces the expected 2-stop inline def.
   - Behavioral (headless readback, assumption-validating): black→white gradient
     midpoint reads ≈`128` encoded in `Srgb` space vs ≈`188` in `LinearSrgb`.
   - Golden: one fixture, three horizontal strips of the same stops
     (`in srgb-linear` / `in srgb` / `in oklab`) — the visual contract for all three
     spaces at once. Include text in the fixture (render-fixture convention).

### Phase 4.2 — Blend space: gamma-sRGB compositing opt-in

The real decision flagged in §7.3 item 11. SDR only.

1. **Config:** `BlendSpace` enum in `backend/`, re-exported at root.
   `CompositorBuilder::blend_space(BlendSpace)` and the matching `Renderer` option.
   Fixed at init — not animatable, not per-frame.
2. **View formats:** in `Srgb` mode, `render_format = surface_format.remove_srgb_suffix()`;
   list it in `view_formats` when it differs from the surface format (the exact inverse
   of today's `add_srgb_suffix` dance at `renderer.rs:528-561`). Same rule for
   `compositor_format()` and every intermediate RTT/pool texture, so layer composites
   blend encoded too. On web (native `Bgra8Unorm` surface) this mode renders straight
   to the surface format with no extra view.
3. **Shader output encode:** with a non-sRGB target, fragment shaders must write
   encoded values themselves. Convert one `SdfFrameUniforms` pad word into a named
   `blend_space: u32` field (size stays 48) and gate a final
   `linear_to_srgb(color.rgb)` on it. Straight branch on a uniform — uniform control
   flow, WebGPU-safe, no pipeline duplication. **Audit every pipeline that writes to
   the render target or an intermediate** and give each the flag through its own
   uniforms: `sdf.wgsl`, `material.wgsl`, `text.wgsl`, `sdf_text.wgsl`, blit
   composite, color-matrix. Alpha is never encoded.
4. **Premultiplied arms:** the compositor's premultiplied blits and the premult
   color-matrix variant premultiply whatever is in the buffer; in `Srgb` mode that is
   encoded rgb — which is exactly how browsers premultiply SDR content. No special
   casing, but assert the round-trip in the layer-composite test below.
5. **Interactions to verify, each with a test or an explicit logged decision:**
   - **HDR:** mutually exclusive. `Srgb` + `hdr` negotiation → `tracing::warn!`, fall
     back to `Linear`. (`Rgba16Float` is linear by definition; browsers also drop
     gamma-space compositing for HDR.)
   - **Texture sampling:** atlas/image textures keep their sRGB views (auto-decode to
     linear), and the output encode restores them — identity modulo the sampler's
     bilinear filtering happening on linear values, where browsers filter encoded.
     Accepted divergence; note in the doc comment, revisit only if a parity fixture
     shows it.
   - **Bind-group caches:** new views mean new bind groups. The
     `get_or_create_bind_group` stack-address aliasing hazard applies — build bind
     groups beside their owned views, never keyed on view addresses.
   - **Scroll cache / damage blits:** raw texel copies, space-agnostic; only the
     cache-texture format must follow the same suffix rule.
   - **Text:** encoded-space coverage blending renders black-on-white glyphs heavier —
     that is the browser look and the point of the mode. Pin it with a text golden in
     both modes.
6. **Tests:**
   - **The gel number, as a unit test:** headless, `rgba(0,65,184,0.625)` over white →
     readback `(96,136,211) ±1` in `Srgb` mode, `(168,174,215) ±1` in `Linear` mode.
     The second assertion pins today's behavior against regression.
   - **The shine-bottom pixel, as a stacked-blend test:** the gel shine is 30%-alpha
     white over the translucent body — two linear blends compound (the body is already
     lighter over the page, then white lifts it further), and linear 30% white reads
     like ~44% gamma white. Sample the shine's bottom edge in the gel fixture:
     `(207,210,227) ±1` in `Linear` mode (measured from the current golden — the red
     channel is the tell, hoisted ~60 above the browser's while blue barely moves,
     which is what kills the blue tint and makes the shine read solid), and the
     browser-matched value in `Srgb` mode (capture from the reference render when the
     mode exists). This pins the *stacked* translucent-over-translucent case the
     single-blend gel number can't.
   - Golden pair (same translucent-stack fixture, both modes) carrying text, a simple
     gradient, an inline gradient, and a premultiplied layer composite.
   - Web-path smoke: `Srgb` mode over a non-sRGB surface compiles and renders on
     `wasm32-unknown-unknown`.

### Phase 4.3 — Filter space (closes §7.3 item 7)

1. Replace `BackdropConfig.linear_space: bool` with `filter_space: BlendSpace`
   (pre-1.0 rename; the builder keeps one method, `filter_space(...)`). The blur
   shaders' gated decode/encode helpers already implement both behaviors — this is
   type unification, not new shader work (~30 lines of config plumbing).
2. Add the same `filter_space: BlendSpace` to the layer-filter chain config. In `Srgb`
   mode the chain skips linear conversion: blur, color-matrix, and drop-shadow tint
   run on encoded values (drop-shadow's alpha blur is space-agnostic; only the tint
   composite changes). This is the SVG `color-interpolation-filters: sRGB` escape
   hatch — spec default stays linear.
3. Golden: one blurred-edge fixture in both spaces; the `Srgb` variant shows the
   characteristic dark fringe (that fringe is *why* linear stays default — pin it as
   the documented trade-off, not a bug).

### Phase 4.4 — Browser-parity preset + validation

1. `CompositorBuilder::css_compat_colors()`: sets `BlendSpace::Srgb` for compositing
   and filters, and flips the *default* `Style::gradient_color_space` to
   `ColorSpace::Srgb`. One call = "make verbatim CSS colors match the browser."
2. Re-render the gel capstone under the preset against the browser reference; update
   the affected `CSS_VISUAL_PARITY_AUDIT.md` rows and strike §7.3 items 7 and 11.
3. Doc pass: `ColorSpace`/`BlendSpace` rustdoc carries the one-paragraph version of §1
   so the "why isn't linear matching Chrome" question answers itself at the API.

## 5. Sizing

| Phase | Scope | Estimate |
|---|---|---|
| 4.1 | enum + builders + 2 WGSL sites + inline upgrade + tests | 1 session |
| 4.2 | view formats, uniform flag across ~6 pipelines, audit list, tests | 2–3 sessions |
| 4.3 | config unification + layer-chain override + golden | 1 session |
| 4.4 | preset + parity re-run + docs | 1 session |

4.1 and 4.3 are independent of 4.2 and can land first.

## 6. Decisions (resolved with project lead, 2026-07-13)

1. **Builder vocabulary: `in_srgb()` / `in_srgb_linear()` / `in_oklab()`.** CSS-aligned
   so ports transliterate (`linear-gradient(in srgb, …)` → `.in_srgb()`). The old
   `srgb()`/`oklab()` are deleted, not shimmed.
2. **Preset ships in 4.4.** `css_compat_colors()` lands with the parity-audit re-run;
   CSS demo recreations use it from then on instead of ad-hoc per-op settings.
3. **Blend space is per-renderer in v1.** Fixed at init, whole frame. Per-*layer*
   space mixing (gamma UI + linear content in one frame) is a named possible-future
   primitive — not designed for now; nothing in 4.2 may preclude it, but nothing is
   built for it either.

## 7. Risks

- ~~**The WGSL duplication** (`gradient_utils.wgsl` vs `sdf.wgsl` copy) is the most
  likely divergence point; both edits must land in one commit with the golden as the
  tripwire.~~ **Gone 2026-07-23:** `gradient_utils.wgsl` was never compiled — no
  Rust included it — so it was deleted rather than synchronised. See
  [`PX_PERIOD_GRADIENT_TILING_PLAN.md`](PX_PERIOD_GRADIENT_TILING_PLAN.md) §7.
- **Missed writer pipeline in 4.2** shows up as one element rendering at the wrong
  brightness in `Srgb` mode. The mixed-content golden (quad + text + gradient + layer
  composite) is designed to catch exactly this; extend it before adding any new
  writer pipeline.
- **wgpu surface `view_formats` support** for the Unorm reinterpretation should hold
  everywhere the sRGB direction already works, but Vulkan/Android surface quirks exist;
  fall back to `Linear` with a warning if the format set is rejected.

## 8. Explicitly out of scope

- **Oklab blending/filters** — perceptual spaces are for interpolation; compositing in
  Oklab has no CSS analogue and no consumer.
- **Color animation interpolation space** — springs lerp `Color` in linear today; CSS
  Color 4 nominally interpolates in Oklab. Real work, own plan, shares `ColorSpace`.
- **Stem darkening / Skia-style contrast compensation** for linear-space text — the
  research says this is the price of linear text blending; design it when text parity
  in *linear* mode matters, not here.
- **HDR gamma compositing** — contradiction in terms.
- **Shader-source composition** to eliminate the gradient WGSL duplication — worth
  doing, not load-bearing for this plan.

## 9. Sources

Research trail behind §1 (read 2026-07-13):

- [Skia — The Raster Tragedy](https://skia.org/docs/dev/design/raster_tragedy/) —
  Skia's "gamma hack" (blend in destination space, warp coverage toward the linear
  result) and "contrast hack"; why full-pixel AA keeps the legacy look deliberately.
- [FreeType — Text rendering, stem darkening, LCD filters](https://freetype.org/freetype2/docs/hinting/text-rendering-general.html) —
  why linear-correct blending thins black-on-white text; stem darkening on
  macOS/ClearType; why FreeType ships it off on X11.
- [Erik McClure — Everyone Does sRGB Wrong Because Everyone Else Does sRGB Wrong](https://erikmcclure.com/blog/everyone-does-srgb-wrong-because/) —
  the compatibility lock-in; W3C standardized gamma-space gradients knowingly.
- [John Novak — What Every Coder Should Know About Gamma](https://blog.johnnovak.net/2016/09/21/what-every-coder-should-know-about-gamma/) —
  the CRT/perception coincidence; Photoshop's empirical γ≈1.42 text AA.
- [Raph Levien — An interactive review of Oklab](https://raphlinus.github.io/color/2021/01/18/oklab-critique.html) —
  linear mixing is "perceptually way too light in the white-black ramp"; why the
  quality answer is a perceptual space, not linear.
- [MDN — `<color-interpolation-method>`](https://developer.mozilla.org/en-US/docs/Web/CSS/Reference/Values/color-interpolation-method) —
  CSS Color 4's `in <space>` syntax and per-function interpolation defaults.
