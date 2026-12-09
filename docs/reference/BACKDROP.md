# Backdrop blur

What a `BackdropConfig` means, field by field, and what the engine guarantees about it.
The config reaches the compositor from `Style::backdrop(σ)` / `Style::backdrop_ramp`,
from a `Material` carrying `backdrop_blur(config)`, or directly as a `BackdropRegion`.

## Radius is sigma

`blur_radius` is the Gaussian-equivalent σ in logical pixels, for every algorithm and at
every capture scale. It matches CSS `backdrop-filter: blur(<σ>)`.

`algorithm` is a performance preference, not a look:

| Preference | Runs | Reach at unit offset |
|---|---|---|
| `Gaussian` | separable H/V pass at σ slot texels | any σ |
| `Kawase` (default) | 1–8 passes, tap offsets scaled to land on σ | σ ≈ 11.7 slot texels, then escalates to DualFilter |
| `DualFilter` | 1–6 pyramid levels, tap offset scaled to land on σ | σ ≈ 38 slot texels, then clamps (warned once) |

Slot texels are logical pixels × `capture_scale`, so at the default capture the Kawase
reach is ≈ 23 logical px and DualFilter's ≈ 76. Kawase and DualFilter plan their passes
from a variance model per algorithm (`src/backend/pipelines/blur_plan.rs`); each model
carries one constant pinned by a calibration test (`tests/visual/blur_plan.rs`), the same
method as the progressive blur's mip pyramid. Offsets never exceed unit — wider taps skip
source texels and the blur turns blocky — which is why reach comes from depth, not stretch.

An app whose pipeline set lacks the preferred algorithm's pipeline (the `standard` and
`rich` sets have no Gaussian pipeline) falls back to Kawase at the same σ.

## Capture

The region's padded box (its rect plus `3σ + 2` on each side) is copied 1:1 into a slot of
the region blur pool at `capture_scale` texels per logical pixel — the same scale whatever
the region's size, so `blur(8)` on a 100-px card and a 1000-px sheet is the same blur.
`capture_scale` defaults to 0.5 (a quarter of the fill); the pool sizes its slots to the
frame's largest request. A ramped backdrop (`ramp`) sets 1.0, because its sharp end shows
the capture resolution.

Where the viewport clamps the padded box, the copy extends past the clamped edge by the
lost padding and the blit's clamp-to-edge sampler duplicates the scene's edge row or
column into that strip (CSS `edgeMode: duplicate`). A region flush with the window edge
blurs like one in the middle; nothing darkens toward the edge.

`filter_space` picks the space the blur averages in: `Linear` (default) averages light,
`Srgb` averages encoded values the way browsers do, with their darker fringe at
bright-dark boundaries.

## Colour and strength

Three colours and one scalar shape the composite, in this order:

1. `glass_fill_color` — the material's own semi-opaque base, mixed *under* the processing
   (`glass_fill()`). Uniform translucent material fill.
2. `vibrancy`, `brightness`, `noise_intensity` — the processing.
3. `effect_strength` — how much of that processing reaches the output: `1.0` fully, `0.0`
   the raw blur. It mixes against the raw blur, never the sharp scene, so a weak effect
   cannot let unblurred content through. Default `1.0`.
4. `tint` — a colour laid *over* the finished blur; its alpha is the overlay's opacity.
   `Color::TRANSPARENT` (default) is no tint. Uniform glass surface tint.

The default config is therefore a pure blur. Presets: `vibrant_dark()` (σ 20, strength
0.85, black overlay at 0.72), `thick()` (σ 40, strength 0.9, faint blue overlay),
`ultra_thin()` (σ 30, strength 0.4); `Material::glass_regular()` (σ 48, fill white 0.72,
strength 0.85, convex lens), `Material::glass_clear()` (σ 4, fill white 0.06, strength
0.25, convex lens). `Material::glass_tint(color)` sets `tint`.

## Guarantees the tests hold

- Planner fits: Kawase σ 1.5–11 slot texels within 1%; DualFilter σ 3–30 within 3.5%.
- End to end through `render_with_backdrop`: `blur(8)` fits σ within 2% for all three
  algorithms at capture 0.5 and 1.0; the same radius fits the same σ on a 120-px and a
  1000-px region; `blur(50)` on a region flush with the viewport edge fits within 2%.
- The three algorithms agree within 8/255 on more than 99% of pixels for the same radius.
- A ramped region at capture 1.0 keeps two-pixel stripes sharp at its sharp end.

## See also

- `docs/completed/BACKDROP_CONFIG_SEMANTICS_PLAN.md` — the design of record for these
  semantics and what moved when they landed.
- `docs/completed/PROGRESSIVE_BLUR_PLAN.md` — the ramp and its mip pyramid.
- `docs/completed/CLIPPED_BACKDROP_BLUR_PLAN.md` — the clipped sub-pass path.
