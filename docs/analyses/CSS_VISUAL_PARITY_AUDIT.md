# CSS Visual-Feature Parity Audit

**Status:** Audit / reference. Snapshot of the engine as of this date.
**Date:** 2026-06-01
**Scope:** *Visual* parity — painting, compositing, effects, text appearance. **Layout
is out of scope** (Taffy already covers flex/grid/block). Companion to
`LAYER_FILTER_BLUR_AND_STACKED_SHADOWS_PLAN.md` and `POST_PROCESSING_FILTERS_PLAN.md`.
**Method:** five parallel codebase sweeps, each finding cross-checked against source;
contested claims re-verified by hand (see §9). "Implemented" means *in code today*, not
planned. Legend: ✅ full · ⚠️ partial/buggy · ❌ missing · ➕ superset (Lumina ⊃ CSS).

---

## 1. Headline — one primitive unlocks a whole cluster

The single highest-leverage thing Lumina can build is the **per-element render-layer
pipeline** (render a subtree to its own texture → post-process → composite) — exactly
the pipeline specified in `LAYER_FILTER_BLUR_AND_STACKED_SHADOWS_PLAN.md §5`. It is the
*keystone*: building it once turns a cluster of red gaps green at once —

- `filter: blur()` (content blur) · `filter: drop-shadow()`
- **per-element** color filters (`brightness/contrast/…` applied to one element, not the whole scene)
- **group / subtree opacity** (`opacity` on a container as one composited layer)
- `isolation: isolate` / a real stacking-context model
- correct group `mix-blend-mode` (blend an isolated group against its backdrop)
- adjacency to gradient/`background-clip: text` (render-then-mask)

Everything else sorts into two piles: **cheap wins** (a shader branch or an enum arm —
no new architecture) and **genuinely architectural** (3D, wide-gamut pipeline, SVG
paths). §6 lays out the three piles; §7 prioritizes.

The good news from the sweep: Lumina's *foundations* are strong and in several places
**ahead of CSS** — gradients, squircle corners, spring motion, HDR tone-mapping,
linear-light + premultiplied compositing, blue-noise dithering, vibrancy, and a rich
text-appearance stack (§5). The gaps are concentrated, not diffuse.

## 2. Backgrounds, gradients, borders

| Feature | Status | Evidence | Notes |
|---|---|---|---|
| Solid fill (+alpha) | ✅ | `style.rs:135` | |
| Linear / radial / conic gradient, multi-stop (≤8) | ✅ | `gradients.rs` (`GradientType`) | builder + `inline_gradient` |
| Repeating gradients (repeat/mirror tile) | ✅ | `gradients.rs` `.repeating()/.mirrored()` | |
| Per-stop position **and easing** | ✅➕ | `gradients.rs` `.stop_eased()` | CSS has no per-stop easing |
| Oklab gradient interpolation | ✅➕ | `gradients.rs` `ColorSpace::Oklab` | oklch not offered |
| Focal-point radial | ✅➕ | `gradients.rs` `.focal()` | CSS single-center only |
| `background-image` (texture), fit modes | ⚠️ | `style.rs:294,315` (`texture`, `image_fit`) | no arbitrary position/repeat-x/y |
| **Multiple/layered backgrounds** | ❌ | — | one gradient + one texture |
| `background-blend-mode` | ❌ | — | |
| `background-clip: text` (gradient text) | ❌ | — | see Text (§8) |
| Border width/color **per-side** | ✅ | `style.rs:139–145` | |
| `border-radius` per-corner | ✅ | `corner_radii` `style.rs:137` | uniform x=y radii per corner |
| **Elliptical** corner radius (x≠y) | ❌ | — | |
| Border style dashed/dotted | ✅ | `shape.rs` `StrokePattern` | |
| Border style double/groove/ridge | ❌ | — | |
| **Gradient borders** | ❌ | — | solid colors only |
| `border-image` | ❌ | — | |
| `outline` (offset, distinct from border) | ✅ | `style.rs:360`, `.outline()` | |
| **Corner smoothing / squircle** | ✅➕ | `materials.rs` `corner_smoothing`, `math/sdf.rs` `sd_rounded_box_smooth` | iOS `.continuous` / superellipse; CSS can't |

## 3. Shadows

| Feature | Status | Evidence | Notes |
|---|---|---|---|
| `box-shadow` (single, outer) | ⚠️ | `materials.rs:232–240`, `sdf.wgsl:1674` | smoothstep ramp, **not** Gaussian; baked into the shape quad |
| `box-shadow` **stacked** (comma list) | ❌ | — | one per element — see plan §4 |
| `box-shadow` **spread** | ❌ | — | plan §4 |
| `box-shadow` **inset** (CSS offset+blur) | ❌ | `sdf.wgsl:1337` is a *light bevel*, not an inset shadow | plan §4; rename the bevel |
| `text-shadow` (single, blurred) | ✅ | `text_content.rs:193`, `sdf_text.wgsl` | |
| `text-shadow` multiple | ❌ | `text_content.rs` single `Option` | |
| `filter: drop-shadow()` (alpha-following) | ❌ | — | plan §5 (rides the layer pipeline) |

## 4. Filters, color-adjust, backdrop

| Feature | Status | Evidence | Notes |
|---|---|---|---|
| **`filter: blur()` (content)** | ❌ | — | only *backdrop* blur exists; plan §5 |
| `filter: brightness/contrast/saturate/grayscale/sepia/hue-rotate/invert` | ❌ | — | designed not built (`POST_PROCESSING_FILTERS_PLAN`, Phase 1) |
| `Style::filter()` per-element | ❌ | — | needs the keystone layer (§1) |
| `backdrop-filter: blur` | ✅ | `compositor/config.rs`, `backdrop_subpass.rs`, `pipelines/blur_plan.rs` | `blur_radius` is the Gaussian-equivalent σ for every algorithm (Kawase/DualFilter planned to it, calibrated); viewport edge duplicated like `edgeMode`; `docs/reference/BACKDROP.md` |
| Backdrop vibrancy / adaptive / displacement / glass | ✅➕ | `config.rs` `AdaptiveVibrancyConfig`, presets | beyond CSS `backdrop-filter` |
| Multiple blur algorithms + selectable filter space | ✅➕ | `pipelines/{blur,kawase,dual_filter}.rs`, `config.filter_space` (`BlendSpace`) | gamma mode = browser blur |
| Gamma-sRGB compositing opt-in (browser parity) | ✅➕ | `RendererConfig::css_compat_colors()`, `BlendSpace::of_format` | gel body reads browser (96,136,211) |
| **Specular / Fresnel / dynamic lighting / surface FX** | ✅➕ | `materials.rs:1018,1040,1053,1080,1180` | PBR-ish optics; **not in CSS** |
| **Progressive (variable-radius) blur**, content and backdrop | ✅➕ | `Filter::ProgressiveBlur`, `Style::backdrop_ramp`, `pipelines/mip_pyramid.rs` | mip pyramid + per-pixel LOD; CSS has none, Core Animation only a private filter; `docs/completed/PROGRESSIVE_BLUR_PLAN.md` |

## 5. Blend, compositing, color, motion

| Feature | Status | Evidence | Notes |
|---|---|---|---|
| `mix-blend-mode` Normal/Add/Multiply/Screen | ✅ | `style/enums.rs:39–54` | 4 of ~16 modes |
| Other blend modes (overlay, darken, lighten, dodge/burn, hue/sat/…) | ❌ | — | ~5 LOC each (blend state) — cheap |
| Per-element opacity | ✅ | `style.rs:158` | |
| **Group / subtree opacity** (composite as one layer) | ❌ | only `subtree_scale` (paint-zoom) `style.rs:231` | keystone (§1) |
| `isolation` / stacking context | ❌ | — | keystone (§1) |
| z-index / paint order | ✅ | `style.rs` `z_index` | |
| `will-change` / layer promotion | ❌ | — | scene cache covers some of this implicitly |
| Premultiplied + linear-light compositing | ✅➕ | `color.rs` premultiplied lerp (+regression test); linear storage | correctness many libs get wrong |
| HDR output / tone mapping (ACES/Reinhard) | ✅➕ | `hdr.rs` | 80–1000+ nits |
| **Wide-gamut (Display-P3 / Rec.2020), `color()`/oklch values** | ❌ | no constructors in `color.rs` | oklab exists *only* as gradient interp |
| Blue-noise dithering / anti-banding | ✅➕ | `blue_noise.rs`, `config.noise_intensity` | CSS has none |
| Transitions / springs / keyframes / cubic-bezier | ✅➕ | `transition.rs`, `math/{spring,keyframe,timing}.rs` | spring-native, interruptible — beyond CSS easing |
| `subtree_scale` (zoomable canvas) | ✅➕ | `style.rs:231` | no CSS equivalent |

## 6. Masking, clipping, transforms

| Feature | Status | Evidence | Notes |
|---|---|---|---|
| `overflow: hidden` (axis-aligned) | ✅ | `view_tree_render.rs:582` | |
| **Rounded-rect clip of children** | ⚠️ | alpha-mask auto-promo `view_tree_render.rs:625`; **but** live stencil path bug | `tests/visual/overflow_clip_corner_radius.rs:6–8`: live `render_clipped_quads` drops children; headless works — **fix this** |
| `clip-path` inset/circle/ellipse/polygon | ✅ | `clip_shape: Option<Shape>` `style.rs:366`; `shape.rs` | |
| Arbitrary SDF / per-corner clip | ✅➕ | `sdf.wgsl` | richer than `clip-path` |
| `clip-path: path()` (SVG path) | ❌ | — | only predefined shapes |
| `mask-image` (alpha texture) + feathered/gradient mask | ✅➕ | `alpha_mask` `style.rs:398`, `AlphaMaskRegion` | feathering beyond CSS binary masks |
| `mask-mode: luminance`, `mask-composite`, multi-mask | ❌ | — | one alpha mask/elem |
| 2D translate / scale / rotate / origin | ✅ | `style.rs:209–217`, `types.rs` | |
| 2D skew | ⚠️ | `skew_x` only (`skew_y` internal, unexposed) | |
| `transform: matrix()` | ❌ | — | composed internally, not exposed |
| 3D rotate X/Y/Z (quaternion/Euler), per-axis 3D scale | ✅ | `rotation3d.rs`, `style.rs:243` | per-element only |
| **`perspective` + `perspective-origin`** | ✅ | `Style::perspective` (`style.rs`), `PerspectiveCamera`, `sdf.wgsl` projective w | container declares camera; subtree shares one vanishing point; exact under perspective-correct interpolation (`PERSPECTIVE_TRANSFORM_PLAN`) |
| **`transform-style: preserve-3d` / child 3D composition** | ✅ | `TransformStyle::Preserve3d`, `Style::translate_z`, `transform3d.rs`, `view_tree_scene.rs`, `text*.wgsl`, `material.wgsl` | nested 3D composition, Newell 3D depth sorting, projected text (all 5 glyph shaders), and inverse-homography projected backdrop blur |
| `backface-visibility` | ✅ | `BackfaceVisibility::{Visible, Hidden}`, `Style::backface_hidden`, `sdf.wgsl` | flat subtrees cull whole subtree; `preserve-3d` containers skip own face and still descend to counter-rotated children |

## 7. Text appearance

| Feature | Status | Evidence | Notes |
|---|---|---|---|
| Color, per-span color, rich text | ✅➕ | `text_content.rs` (per-span size/weight/features) | per-span beyond CSS inheritance |
| `-webkit-text-stroke` (outline) | ✅ | `text_content.rs:237` `TextOutline` | |
| Underline / line-through (+color, offset, thickness) | ✅ | `text_decoration.rs` | |
| Overline; decoration-style wavy/dotted/dashed/double | ❌ | — | solid only |
| **Gradient text / `background-clip: text`** | ❌ | gradients are quad-only | render-then-mask (keystone-adjacent) |
| letter-spacing | ✅ | `text_content.rs:847` | word-spacing ❌ |
| font-weight/style, OpenType features, ligatures, kerning | ✅➕ | `text_content.rs:25–337`; cosmic-text HarfBuzz | per-span features beyond CSS |
| Variable-font **custom axes** (wdth/opsz/GRAD) | ⚠️ | weight axis only | no general axis API |
| **Color fonts / emoji (COLR/CBDT)** | ⚠️ | rasterized grayscale in atlas | verify color path |
| RTL / bidi (Arabic/Hebrew/mixed) | ✅ | cosmic-text `Shaping::Advanced` | automatic |
| `writing-mode` vertical | ❌ | — | |
| text-align start/center/end; ellipsis (end/mid), line-clamp | ✅ | `text_content.rs:757,787` | `justify` ❌ |
| `text-transform` (case) | ❌ | — | pre-convert strings |
| Vibrant (backdrop-adaptive) text, SDF text, synthetic glyph transforms | ✅➕ | `vibrant_text.wgsl`, `sdf_text.wgsl`, `text/transform.rs` | not in CSS |

## 8. Gaps in three piles

**Keystone — build the per-element layer pipeline (plan §5), unlock the cluster:**
content `filter: blur`, `drop-shadow`, per-element color filters, **group/subtree
opacity**, `isolation`/stacking context, correct group `mix-blend-mode`, gradient-text
adjacency. *One build, ~6–7 features.*

**Cheap wins — a branch or an enum arm, no architecture:**
remaining `mix-blend-mode` modes (~5 LOC each), gradient borders, double/groove/ridge
border styles, multiple `text-shadow`, text-decoration styles + overline,
`text-transform`, `text-align: justify`, word-spacing, `skew_y` exposure,
`image-rendering: pixelated` (sampler swap), oklch/`color()` *value* constructors,
elliptical corner radii, multiple/positioned backgrounds (medium).

**Architectural — real projects, real effort:**
full layered-background model; Rec.2020 / extended HDR color pipelines (Display P3 SDR & HDR tone-mapping already exist); `perspective` + `preserve-3d` + `backface-visibility` + projected text/backdrop and `clip-path: path()` are now implemented.

**Bug to fix regardless of features:** rounded-rect child clipping disappears on the
**live** render path (`tests/visual/overflow_clip_corner_radius.rs:6–8`). This is a
parity-table ✅ feature that silently fails in production — highest-priority correctness
item.

## 9. Where Lumina already exceeds CSS (➕)

Squircle/`.continuous` corners · spring-native interruptible motion · per-stop gradient
easing · focal-point radials · Oklab gradient interpolation · backdrop vibrancy
(adaptive/temporal) + displacement/glass · specular/Fresnel/dynamic-lighting/surface
optics · multiple blur algorithms + linear-space blur · HDR tone-mapping ·
premultiplied + linear-light compositing correctness · blue-noise dithering ·
`subtree_scale` zoomable canvas · vibrant/SDF text + synthetic glyph transforms ·
per-span text features/styling · feathered alpha masks · arbitrary SDF clip shapes.

## 10. Recommended order

1. **Fix the live rounded-clip bug** (correctness; small).
2. **`box-shadow` stack** (`LAYER…SHADOWS_PLAN` Phase A) — self-contained, no RTT.
3. **Keystone: per-element layer pipeline + caching** (plan §5) → content blur, then
   `drop-shadow`, then per-element color filters (`POST_PROCESSING` ops as chain stages),
   then **group opacity** + `isolation`.
4. **Cheap-wins batch** (blend modes, gradient borders, text decoration/transform,
   oklch values, pixelated) — high parity-per-line.
5. **Architectural**, as roadmap calls: layered backgrounds and remaining wide-gamut/HDR extensions (`perspective`/`preserve-3d`, Display P3, and `clip-path: path()` are complete).

## 11. Verify before quoting (low-confidence rows)

- **Color fonts/emoji** — confirmed grayscale-in-atlas by one sweep; check for a
  COLR/CBDT path before declaring ❌.
- **Variable-font axes** — weight works; confirm no general fvar-axis API exists.
- **Elliptical corner radii** — `corner_radii` is `[f32;4]` (one radius/corner); confirm
  no separate x/y radius field elsewhere.
- The **rounded-clip live bug** is asserted by the test's own doc comment; reproduce on
  the live path to scope the fix.
