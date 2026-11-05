# Measured Glass Materials

> **Status:** Slices 1–2 done (2026-09-18). Probe suite, mirror and fit report are in
> `src/testing/` (`Probe`, `ProbeRenderer`, `FitReport`) with the runner in
> `tests/glass_fit.rs`. A core reference set exists (key window, untinted, one radius per
> size, all probes). Slice 3: shape, colour and blur fitted (2026-09-18); the colour gap
> was closed by running the colour stage in the filter space, the refraction gap by the
> edge-band primitive; both are fitted. Light and shadow are fitted (to nothing: the
> reference adds no light and casts no shadow at rest). Open: the adaptive stage (P7),
> gap candidate 3 confirmed for small `regular` elements, decision pending.
> **Created:** 2026-09-18
> **Repos touched:** `lumina` (presets, possible primitives, preference detection),
> `lumina-ui` (light/dark glass theme pair)
> **Scope:** static appearance of the glass presets, light and dark. Motion is a later plan.

## Problem

The glass presets in `backend/materials.rs` — `glass_regular()`, `glass_regular_dark()`,
`glass_clear()`, `liquid_glass_v2()` — were tuned by eye. Every number in them (blur σ 48,
a 72 % white fill, IOR 1.45, bevel 0.08, the shadow stack) is a guess that looked right on
one screen on one day, and several are coupled: the fill opacity hides blur error, the
bevel hides refraction error, the border hides shape error. Eye-tuning cannot separate
them, so each correction moves a different mistake somewhere else.

The coverage is uneven too:

- `glass_clear()` has no dark counterpart.
- lumina-ui's `GlassTheme` is dark-only, and `ThemeContext::system()` pairs `FrostedTheme`
  with `ObsidianTheme`, so no light/dark glass pair follows the OS.
- `BackdropConfig` already carries `reduced_transparency`, `solid_fallback_color` and
  `adaptive`, but nothing supplies the system's reduce-transparency or increase-contrast
  preference — `SystemPreferences` (desktop) and `web/preferences.rs` detect colour scheme
  and motion only.

## Goal

Replace hand-set values with **measured** ones: capture a reference glass material under
controlled conditions, decompose it stage by stage, fit Lumina's parameters to it, and
ship the fitted presets as light/dark pairs with the fit error reported, not assumed.

The bar is "tuned to reality with its error known", not pixel identity. A fit report
states, per preset and appearance, the mean and p95 colour difference (CIEDE2000) against
the reference over the probe suite. The first measurement pass sets the budget; a residual
the current parameters cannot close is a finding (see [Gap gate](#gap-gate)), not something
to tune around.

## Non-goals

- **Motion**: press deformation, shape merging, pointer-driven highlights, appearance
  transitions. Static frames only.
- **The older, non-refractive material family** (flat frosted sidebars and menus).
  `FrostedTheme` stays as it is.
- **Exact replication of any product.** The reference is a measurement target for
  plausible, physically coherent parameters; public names and docs describe behaviour.

## Approach

```
reference captures ──► per-stage decomposition ──► parameter fit ──► gap gate ──► presets + themes
        ▲                                                ▲
   probe suite ──────────────────► Lumina renders the same probes headless
```

Each stage of the glass pipeline gets a probe built to isolate it, so parameters are
solved one at a time in closed form where possible, then refined jointly. Solving the
stages separately is what eye-tuning cannot do and what makes the result trustworthy.

## Reference capture

A small native capture app, kept **outside the public repos**, renders the probe suite
full-window and places the reference glass over it through the platform's public API. It
captures at 2× device scale into an explicitly colour-managed buffer. The capture display
is wide-gamut, and an unmanaged capture would put a false gamut shift into every
measurement.

Capture axes:

| Axis | Values |
|---|---|
| Appearance | light, dark — forced per window, not by toggling the system |
| Variant | regular, clear; each with and without a tint colour |
| System opacity preference | the platform's two glass-opacity settings, if present |
| Accessibility | reduce transparency on/off; increase contrast on/off |
| Window state | key, inactive |
| Size | small (control-sized), medium (panel), large (sheet) |
| Corner radius | small, medium, capsule |

Output is PNG (a 16-bit container; the platform's screenshot API delivers 8 bits per
channel, recorded in the manifest) plus a JSON manifest recording every axis value, the probe id, the
capture colour space and the OS build. The reference changes between OS releases, so a
capture without its build is not evidence. The reference set lives with the capture app,
not in this repo.

## Probe suite

Every probe is a deterministic image generated from a seed, so Lumina can render exactly
the same backdrop.

| Probe | Backdrop | Isolates | Solved for |
|---|---|---|---|
| **P1 colour grid** | 64 flat patches spanning the gamut, plus a 16-step gray ramp, each larger than the blur support | Colour transform (interior only) | Least-squares affine map `out = M·in + b`, fitted in both linear and encoded space. The space that fits better is the reference's filter space (sets `filter_space`). A poor affine fit in both means the reference is nonlinear, compared against `vibrancy`. |
| **P2 impulse / line** | Single bright pixel and 1-px line on black | Blur kernel | Line-spread function → σ in logical px and kernel shape. Repeated across sizes to see whether σ scales with element size. |
| **P3 coordinate ramp** | R = x, G = y linear ramps | Refraction | A symmetric blur leaves a linear ramp unchanged, so after inverting P1's colour map each output pixel *reads out its own source coordinate*: a direct displacement field, even under heavy blur. Profiled against edge distance, corner angle, size and radius. |
| **P4 black / white / gray** | Uniform fields | Additive light | Output minus the P1–P3 prediction = rim, specular and edge shading, as a function of edge distance and angle. |
| **P5 contrast silhouette** | Hard-edged high-contrast field | Shape | Corner profile → `corner_smoothing`, and the exact edge position the other probes are registered to. |
| **P6 shadow field** | White and saturated fields outside the element | Shadow | Offset, σ, alpha, spread; whether it takes the backdrop's colour (`ShadowMode::Caustic`). |
| **P7 luminance sweep** | Backdrop luminance stepped 0 → 1 | Adaptive appearance | Whether small glass flips light/dark with its backdrop, the threshold, and any hysteresis. |
| **P8 content on glass** | P1 colour grid under the glass | Foreground ink | Primary/secondary label colours and their blend over glass → `VibrancyBlendMode` and the theme's on-glass text colours. |

## Lumina-side mirror

A `testing/` helper renders any probe with a given `Material` through
`CompositorTestHarness` at the same logical size, scale and element geometry as the
capture, and returns the frame in the same colour space. The fitter compares these
frames with the references and writes the fit report. The helper and the fitter know
nothing about the reference's origin: they take probe images and reference images.

The first fit is the **current presets as-is**, which gives the baseline error every later
step must beat.

## Parameter mapping

| Stage | Probe | Lumina parameters |
|---|---|---|
| Colour | P1 | `vibrancy`, `brightness`, `glass_fill_color`, `effect_strength`, `tint`, `filter_space` |
| Blur | P2 | `blur_radius` (Gaussian-equivalent σ); algorithm unchanged, it is calibrated to σ |
| Refraction | P3 | `displacement_shape`, `displacement_strength`, `displacement_edge_strength`, `displacement_ior` |
| Light | P4 | `specular`, `fresnel`, `light_position`, `bevel`, `border` |
| Shape | P5 | `corner_smoothing` |
| Shadow | P6 | `box_shadow` list, `shadow_mode` |
| Adaptive | P7 | `AdaptiveVibrancyConfig` |
| Ink | P8 | lumina-ui theme text/separator colours, `VibrancyBlendMode` |

`dynamic_lighting(LightingMode::Cursor, …)` is motion and is held at its rest state for
every static capture.

## Gap gate

If a stage's residual stays above budget with its parameters at their best fit, the model
cannot express the reference. **Stop and name the missing primitive**; do not bend other
parameters to hide it. Likely candidates, to be confirmed or dismissed by the data:

1. **General backdrop colour matrix.** Needed if P1 shows an affine transform that
   vibrancy + brightness + fill cannot reach. It would also serve CSS `backdrop-filter`
   parity, which today lacks arbitrary colour matrices.
2. **Measured refraction profile.** Needed if P3's displacement-versus-edge-distance curve
   is not the convex-lens/Snell shape, e.g. a narrow edge band with a flat interior. That
   would call for a profile curve rather than more lens parameters.
3. **Luminance-driven adaptive appearance.** Needed if P7 shows switching that
   `AdaptiveVibrancyConfig` does not model.
4. **Inactive-window material state.** Needed if key and inactive captures differ beyond
   budget.
5. **Backdrop-driven rim.** Confirmed by the menu captures (dark appearance) and closed:
   `BackdropConfig::rim`, the colour stage's rim band; see the menu chrome section.

Each confirmed gap goes to the project lead as a decision before any work on it.

## Shipping shape

**Lumina.** The fitted values replace the preset bodies, and the variant/appearance axes
become explicit instead of a growing list of `_dark()` functions:

```rust
Material::glass(GlassVariant::Regular, ColorScheme::Dark)
Material::glass(GlassVariant::Clear, ColorScheme::Light).glass_tint(accent)
```

`glass_regular()`/`glass_regular_dark()`/`glass_clear()` are deleted, not kept as aliases.
The project is pre-1.0 and callers move to the explicit form. `liquid_glass_v2()` is an
effects showcase, not a measured material, and is left alone.

**Preferences.** `SystemPreferences` and `web/preferences.rs` gain reduce-transparency and
increase-contrast detection beside colour scheme and motion, feeding `reduced_transparency` / `solid_fallback_color`
and the border strength fitted from the increase-contrast captures:

- desktop: the platform preference APIs
- web: the `prefers-reduced-transparency` and `prefers-contrast` media queries
- Linux: the settings portal's contrast key

**lumina-ui.** A light glass theme joins the dark `GlassTheme`. Their surface materials
come from `Material::glass(…, scheme)` and their on-glass text colours from P8.
`ThemeContext` gains a glass-pair constructor that follows the system appearance and the
two accessibility preferences live.

**Docs.** Rustdoc in `materials.rs` describes several items by naming another vendor's
product (the displacement shapes, the presets). Restate each as behaviour.

## Tests

- Unit: each `Material::glass` combination's fitted constants round-trip through
  `QuadMaterial` unchanged. The preference detectors map every platform value.
- Golden: every variant × appearance over P1, P3 and P5 at two sizes, plus reduce
  transparency and increase contrast. These pin Lumina's own output against regression;
  the reference comparison is the fit report, re-run whenever the presets change or the
  reference OS updates.
- The fit report is kept with the reference set, and its headline numbers go in this
  plan's as-built notes when it moves to `completed/`.

## Slices

1. **Probe suite + Lumina mirror + baseline fit report** of the current presets. The report
   alone ranks which stages are furthest off.
2. **Reference capture set**, all axes above.
3. **Per-stage fit** in order: shape → colour → blur → refraction → light → shadow. Each
   stage is registered against the one before it.
4. **Gap gate** decision, if any stage misses budget.
5. **`Material::glass` API**, fitted presets, doc restatement, goldens.
6. **Preference detection** (reduce transparency, increase contrast) on desktop, web and Linux.
7. **lumina-ui glass pair**, `ThemeContext` constructor, on-glass ink colours, goldens.

## Baseline (slice 1 result)

Current presets as-is, scored over the element plus 32 logical px, mean of per-capture
means and worst p95/max over 30 captures each (3 sizes × 10 probes, key window, untinted):

| preset | mean ΔE₀₀ | p95 | max |
|---|---:|---:|---:|
| regular / light | 7.17 | 77.20 | 93.82 |
| clear / light | 4.36 | 48.56 | 97.74 |
| regular / dark | 10.55 | 36.15 | 49.50 |
| clear / dark (scored with the light preset) | 8.15 | 54.18 | 97.13 |

Ranking by probe: P1/P8 (colour) is furthest off on every preset; P3 (refraction) next
for `regular`; P4 white is already within 1.5 mean. The worst maxima sit on P2/P4-black
(`regular`): additive light on black is far brighter in the reference than our fill.
Every later step must beat this table.

## Slice 3 results

**Shape (P5).** The reference corner is a circular arc to within one pixel at every
size; `corner_smoothing` 0 matches it to within two pixels and is now set on all glass
presets. The sweep also showed `sd_rounded_box_smooth` is not monotonic in its parameter:
at 0 it is the circular SDF, at 0.2 it cuts well inside the circle, and the boundary
grows back through the circle near 0.8. Its cubic corner curve is fixed and only its
extent scales with smoothing, so smoothing does not control what its name says. Not
fixed here; it is a separate primitive decision.

**Colour (P1, P4).** Encoded-space affine fits the reference two to three times better
than linear-space affine on every preset, so the reference filters in encoded space. Mean
ΔE₀₀ over the interior samples:

| preset | affine floor (encoded) | before | lumina best fit | fitted P4 | fitted P1 |
|---|---:|---:|---:|---:|---:|
| regular light | 3.00 | 11.58 | 2.35 | 1.67 | 2.44 |
| regular dark | 2.45 | 16.49 | 3.56 | 2.67 | 3.68 |
| clear light | 2.31 | 5.07 | 3.84 | 4.89 | 3.71 |
| clear dark | 2.29 | 9.56 | 3.80 | 2.36 | 3.98 |

The fitted values are in the presets, and `glass_clear_dark()` now exists. Suite means
after the stage (mean / worst p95): regular light 3.74 / 56.9 (was 7.17), regular dark
4.35 / 40.1 (was 10.55), clear dark 4.46 / 50.9 (was 8.15), clear light 5.34 / 48.5
(was 4.36).

**Gap gate, candidate 1: confirmed and closed.** The reference maps black, mid-grey
and white to 71, 158, 244 (encoded, clear light), a straight line in encoded space, and
lumina's fill mixed in linear space regardless of `filter_space`, so it could hit two of
the three but not all. The material composite now runs fill, vibrancy and brightness on
encoded values when `filter_space` is sRGB, and the flag is carried on the material
(`backdrop_flags::FILTER_SRGB`), which it never was before. Re-fitted in that space, the
interior means are 1.1 (regular light), 1.5 (regular dark), 2.4 (clear light) and 3.2
(clear dark), below the per-channel affine floor on three of four, with P4 fields at
0.0–1.6.

**Blur (P5 edge).** P2's one-pixel impulse is two levels above the floor in an 8-bit
capture, so σ is read from the edge-spread function across P5's vertical edge in linear
light (16–84 % width = 2σ), on rows clear of the seam and the element edge. The reference
is the opposite of the eye-tuned guess: `regular` blurs at σ ≈ 8 logical px and `clear`
at σ ≈ 15.5; regular hides content with its fill, not its blur. `blur_radius` is fitted
by bisection through the mirror (regular 8.0 / 7.5, clear 15.5 / 15.7). The mirror had
to prewarm every blur pipeline: with the standard set the planner's escalation to the
dual-filter pyramid silently fell back to Kawase's deepest chain and σ capped near 12
slot texels.

Suite means after shape + colour + blur (baseline in brackets): regular light 3.02
(7.17), clear light 2.69 (4.36), regular dark 3.34 (10.55), clear dark 3.07 (8.15).

**Refraction (P3): gap gate, candidate 2 confirmed and closed.** Reading the
displacement field out of P3 (invert the interior colour map, then each pixel reports
its source column) gives the same profile on all four presets and on both the medium
and large elements: an inward pull of about 95 physical px (47 logical) at the edge,
decaying to nothing by about 40 physical px in, with a flat interior and no centre
magnification. Lumina's convex lens could not express that: its edge band was a
smoothstep over a quarter of the element's smaller side, and its amplitude a UV offset,
so both scaled with the element. `DisplacementShape::EdgeBand` is the new primitive:
`BackdropConfig::edge_band(pull, width)` in logical px, profile
`pull · exp(−distance / width)` along the SDF gradient, size-independent, with its own
uniform (`MaterialUniforms::edge_band`) and its own material field. The three composite
scissor sites now share `BackdropConfig::displacement_padding`. Fitted with lumina's
colour and light stages neutralised (both corrupt the readout: vibrancy bends the ramp,
bevel/specular/fresnel/border and the cursor light's rest state brighten the edge), all
four presets land on the same band, pull 51.5 / width 5.8 logical px, at 2.4–2.8 px RMS
against the reference profile. One reference frame (regular light, large, P3) has a
long tail no other capture shows and is treated as a capture glitch.

Two defects surfaced on the way: the material content hash did not include the new
field, so the material cache returned the first band for every candidate (fixed, with a
test), and the readout needed every non-geometric stage off, which is now what
`glass_fit_refraction` does.

Suite means after shape + colour + blur + refraction (baseline in brackets): regular
light 1.97 (7.17), clear light 1.14 (4.36), regular dark 2.23 (10.55), clear dark 1.46
(8.15).

**Light (P4) and shadow (P6): fitted to zero.** On black, mid-grey and white the
reference's interior value holds to the edge pixel on every side, for all four presets,
and the backdrop outside the element is untouched to 48 px out on P4 and P6 alike, white
and saturated fields included. At rest in a key window the reference adds no rim, no
specular, no bevel, no border and no shadow; what reads as a rim on structured content is
the edge band refracting the surroundings, which is already modelled. Lumina's light
stack (a bright border pixel, a bevel gradient reaching 48 px in, the cursor light's rest
state) and its drop shadow are removed from the four presets. Colour and blur were
re-fitted afterwards, since the bevel had been contaminating the interior samples and the
border widening the edge-spread. Suite means now (baseline in brackets): regular light
1.85 (7.17), clear light 0.76 (4.36), regular dark 1.54 (10.55), clear dark 0.93 (8.15).

**Adaptive (P7): measured, dismissed.** The small (120×44) `regular` element flips with
its backdrop: light appearance over black renders at 30 (dark glass) where the large
element renders at 172, and dark appearance over white renders at 239 where the large
renders at 99; over mid-grey each keeps its appearance, and small dark over grey is 94
against 66 for large, so small glass also carries a thinner fill. `clear` never
switches, and the medium and large `regular` elements do not switch either. It is the
largest residual left in the suite (small regular over black: mean 12.6) and is left
there on purpose: no other platform's system material switches appearance from the
local backdrop's luminance (Android's tonal surfaces, Windows Mica/Acrylic and CSS
`backdrop-filter` all follow the theme, not the pixels), the reference animates the
flip with hysteresis, which is motion and out of scope, and modelling it would put a
per-region luminance readback and a second colour stage into every frame for one
vendor's small-control behaviour. If a control over an unknown backdrop ever needs it,
that is a widget-level choice in lumina-ui, picking the light or dark preset from
context, which is also where the animation belongs. The thresholds were not measured;
they would need heights between 44 and 240 over black and the small element at several
positions over P7.

## Menu chrome (measured)

The reference's menus were expected to carry chrome its plain glass shapes do not, and
lumina-ui's menu and panel widgets took a theme material as the whole look, dropping the
theme's declared border and shadow. The capture tool gained a menu mode: a real system
menu popped over the probe window and captured as a display region (a menu is its own
window), its frame read from the window list, over P1, P4, P5 and P6 in both appearances.

**What a menu is.** Not regular glass under chrome: a surface of its own. Its interior
colour map differs from `regular` in both appearances (light 179/219/250 over black, grey
and white against regular's 163/210/255; dark 15/60/94 against 33/66/99), its blur is
lighter (σ 5.5 logical px against 8) and its corners are circular at 12.75 logical px.
Outside the element every pixel equals the probe on P4 and P6 in both appearances: the
reference draws **no outline and no shadow** around a menu. Inside the edge it draws a rim
two device pixels deep, the same on all four sides. In the light appearance the rim is a
white overlay at a fixed alpha (0.71 on the outer pixel, 0.40 on the inner, over the
interior), which a one-logical-pixel `border` reproduces at α 0.55 (edge-profile RMS 4.6
levels against 12.6 without). In the dark appearance the rim is an affine function of the
interior with a slope above one (outer pixel 31 + 1.32 × interior; 51 over black, 110
over grey, 155 over white), so it brightens with the backdrop; every rim term lumina has
(border, bevel, specular, fresnel) blends white over the result and can only lower the
slope, so the best flat border scores 14.0 against 19.6 with none and is wrong in both
directions (69 over black, 109 over white). The dark preset carries no rim.

**Shipped.** `Material::glass_menu()` / `glass_menu_dark()`: the fitted colour stage
(light fill white @ 0.676, vibrancy 2.31, brightness 0.088, effect 0.40; dark fill 0.239
@ 0.613, vibrancy 2.83, brightness −0.35, effect 0.92), blur radius 6.0 / 5.7, the edge
band, and the light rim. Menu-set means: light 1.31 ΔE₀₀, dark 2.16. The job is
`glass_fit_light`, which prints the edge profiles inside and outside the element and
sweeps the rim. In lumina-ui the menu and panel widgets now layer the theme's declared
border and shadow onto a theme material instead of dropping them, and the dark glass
theme declares zero for both, takes `glass_menu_dark()` for menus and the measured radius.

**Side finding, fixed.** A material's pixel lengths (border width, shadow offset, σ and
spread, bevel spread) were read by the SDF shader in the instance's device-pixel space
without conversion, and the border was then divided back to logical, so at 2× every
material border rendered at half its width and every material shadow at half its size.
The shader now converts at the point of use; `material_lengths_hidpi.rs` pins it. Goldens
rendered at 2× with a material border or shadow move.

**Gap #4, closed: the rim band of the colour stage.** The dark rim is a gain on the
glass result confined to the edge, not a blend over it, so it lives in the colour stage
rather than in the light stack. `BackdropConfig::rim(width, fill, brightness)` runs the
same stage (fill, vibrancy, brightness, effect strength) with its own fill and brightness
inside `width` logical px of the edge; a pixel the band partly covers takes the
coverage-weighted mean of the two results, which is what an anti-aliased band two device
pixels deep is. The band is a fixed depth in device pixels at any scale
(`tests/visual/material_rim.rs`). `glass_fit_light` now fits it by coordinate descent from the
interior's own values beside the flat-border sweep. Edge-profile RMS over the three P4
levels: light 2.55 (flat border 4.62, none 12.6), dark 3.83 (flat border 14.0, none 19.6);
the dark outer pixel lands at 57/107/155 against 51/110/155 and the inner at 44/86/128
against 36/88/128. Fitted: light width 0.78, fill white @ 0.88, brightness +0.10; dark
width 0.74, fill 0.464 @ 0.557, brightness −0.144. Both menu presets now carry the rim
this way and no `border`; menu-set means light 1.31, dark 2.06; the core set is unchanged
to the byte, since regular and clear have no rim.

## Tool tip (measured)

The reference has two things called a tool tip. Its text-view tool tip is a flat,
square-cornered, almost opaque panel (light 203/223/228 and dark 51/57/77 over black, grey
and white; nothing inside the edge, nothing outside it) and is not what the theme wants.
The label that its application dock shows over a hovered icon is, and it is a surface of
its own. The capture tool gained a mode for it: the probe window is parked directly above
the dock, centred on an icon found through the accessibility API, the cursor hovers the
icon, and the label is captured where it floats over the probe. The label is drawn inside
the dock's own full-screen window, so its frame is read off the pixels, once, over the
black field. The dock follows the system appearance, so each appearance is one run.

The label carries the application's name as ink, and its pointer below the pill. Both are
left out of every comparison: an ink mask is read off the black uniform field (pixels
inside the capsule that differ from its median by more than 25 levels, dilated by 2), the
pointer is the box the capture tool measured, and every job that averages interior pixels
reads a clean row band instead of the centre row.

**What the label is.** A capsule 119×26 logical px with circular ends (corner smoothing 0
wins the shape job at 0.22 % against 6.44 %). Its colour map is affine in encoded sRGB like
the others (dark 30/59/89, light 173/213/252 over black, grey and white), fitted to 0.23 and
0.14 mean ΔE₀₀ on the uniform fields. It barely blurs: edge-spread σ 3.0 (dark) and 2.5
(light) device px against the menu's 11; the mirror's blur reaches σ 2.0 at radius 1.2 and
0.9 and cannot land between, which is the largest remaining term. It does not refract: the
coordinate ramp shows through unshifted. Its rim is the colour stage's rim band, fitted at
RMS 0.32 (dark: width 0.734, fill 0.502 @ 0.612, brightness −0.25) and 1.00 (light: width
0.781, fill 0.994 @ 0.814, brightness +0.113). Outside the edge lies a wide, faint darkening
that a black drop shadow with no offset reproduces: dark σ 22 @ 0.07 (RMS 0.27 against
1.33 without), light σ 36 @ 0.25 (0.49 against 4.06); the outside profile is flat to
16 device px and gone by 64, so σ is bounded below more firmly than above. The pointer is
6.5 logical px tall and about 18 wide with a rounded tip; where it meets the pill the join
is filleted, so the base reads wider (28) on the first row. A short label ("Warp") keeps the
same pointer and pads its text by 14 px a side, so the pill is 61 wide.

**Shipped.** `GlassVariant::Tooltip`; the fit gains an edge band and a halo slot so a
variant can carry neither band nor light stack and still a shadow. Set means: dark 0.46
ΔE₀₀, light 0.56, over all ten probes with ink and pointer masked. lumina-ui's tooltip takes
a theme material now (layering the theme's border and shadow onto it like menus and
panels), and the dark glass theme's tooltip is this surface as a 26 px capsule with 14 px
side padding and the measured pointer, 18 wide by 6.5 tall. The callout shape now keeps
its pointer base on the straight run between the corner arcs and bounds the apex radius
by the pointer's height, so a short tooltip with capsule corners stays a capsule with a
tip instead of a hull. The fillet at the pointer's base is not modelled: the callout's
base vertices are sharp.

**Side finding, fixed.** A polygon-shaped backdrop region (a callout, a triangle) rendered
nothing on the clipped render path while the auto-backdrop path drew it. The material
composite reads the polygon table through its own bind group, which starts on an empty
placeholder; only one of the five places that uploaded the table for the SDF pipeline also
rebound it for the material pipeline. The upload and both rebinds are now one routine
every path runs (`CompositorResources::sync_tables`), and `backdrop_polygon_clip.rs` holds
the two paths to the same pixels. Nothing was missing from the primitive.

## Slice 5 results

`Material::glass(GlassVariant, ColorScheme)` is the one entry point; `GlassVariant` is
`Regular`, `Clear` or `Menu`, `ColorScheme` is the crate's existing light/dark type. The
six named constructors and the `liquid_glass()` alias are deleted and every caller in
lumina and lumina-ui moved. The fitted constants sit in one table (`GlassFit`) that the
constructor assembles from, and a unit test round-trips every variant × scheme through
`QuadMaterial` and back into a `BackdropConfig`. The rustdoc in `materials.rs` no longer
names another vendor; `liquid_glass_v2()`, `liquid_glass_lens()` and
`liquid_glass_subtle()` stay as the effects showcase they are. Goldens: `measured_glass`
renders every variant × scheme over P1, P3 and P5 at a small and a large element (36
baselines) through the probe renderer. Their baselines, and the goldens the HiDPI fix
and the sRGB filter path move, are generated on the recorded GPU, not here.

Outside this slice: vendor names remain in the rustdoc of `compositor/config.rs`'s older
`BackdropConfig` presets, in `text_builder.rs`'s vibrancy docs, in `scroll.rs`'s physics
constants and in several test and example comments. They are a separate sweep.

## Open questions

- Budget numbers, set after slice 1–2 data exists.
- Whether the reference's tinted variant is a fill colour or a colour-matrix bias. P1 on
  tinted captures decides it, and the answer decides whether `glass_tint` stays an overlay.
