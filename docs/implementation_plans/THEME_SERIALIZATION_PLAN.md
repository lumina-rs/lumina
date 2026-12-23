# Theme Serialization & the Plaintext-Glass Gap

**Status:** Partially superseded — `lumina-ui` shipped `ThemeConfig` TOML/JSON serialization with `[materials.*]` and `"$material"` references in `lumina-ui/src/theme/config.rs` (covering Scope B for widget themes + `lumina-builder`'s Theme Editor). `lumina/src/tools/style_format.rs` (`MaterialDef` for raw engine `Style` TOML) remains unbuilt.
**Date:** 2026-06-03
**Repos:** `lumina` (the TOML `style_format` + `Style`/`Material`), `lumina-ui` (the `Theme` trait)

> The goal is **shareable plaintext themes**: a theme written in a text file that
> anyone can drop in and apply — including the full refractive glass look,
> not just colors and spacing. We have the *foundation* (a TOML format) but it
> reaches only part of the way. This doc states exactly where the wall is, why
> it's architectural rather than a missing line of code, and the three paths
> across it.

---

## 1. What works today

Two **separate, unconnected** theming systems exist:

| System | Where | Form | Themes… | Serializable? | Documented? |
|---|---|---|---|---|---|
| **`style_format` TOML** | `lumina/src/tools/style_format.rs` (`devtools`) | plaintext TOML, hot-reload | individual **`Style`** values (per element) | **yes** | **no** (this doc is the first) |
| **`Theme` trait** | `lumina-ui/src/theme/mod.rs` | Rust (`pub trait Theme`, ~3000 lines, 3 impls) | **widgets** semantically (button, slider, …) via per-widget sub-themes + platform abstractions | **no** | `THEME_SPECIFICATION.md`, `THEME_PLATFORM_PLAN.md` |

The TOML system (`ThemeFile` = a `[colors]` palette + named `[styles.*]`) maps a
`StyleDef` (34 optional fields) to a `Style`. It's the "plaintext theme" substrate.
The box-shadow work (LAYER_FILTER plan, Phase A) just extended it with a CSS-style
`box_shadow` list in both directions — proof the pattern works for rich, stacked,
declarative data.

The `Theme` trait is a different animal: it themes *widget types* (ButtonTheme,
SliderTheme, …) and carries behavioral/platform abstractions (`InteractionFeedback`,
`ControlShape`, `ElevationStyle`, `MotionProfile`, …). It is plain Rust — `pub trait
Theme` with no `Serialize`/`Deserialize` — so it cannot be written to or loaded from
a file as it stands.

## 2. The wall: rich optics live only on `Material`, which isn't serializable

`Style` — the thing the TOML format serializes — carries almost no surface optics.
Its *only* material-optic fields are:

```rust
pub backdrop_blur: f32,                 // style.rs:195  — basic frosted blur radius
pub inline_material: Option<Material>,  // style.rs:258  — an escape hatch (see below)
```

Everything that makes "refractive glass" actually glassy lives on **`QuadMaterial`**, and
nowhere on `Style`:

| Optic (on `QuadMaterial`) | On `Style`? | In TOML (`StyleDef`)? |
|---|---|---|
| `backdrop_blur` radius | ✅ | ✅ |
| `backdrop` on/off | ✅ | ✅ |
| `backdrop_vibrancy` / `backdrop_brightness` / `backdrop_noise` / `backdrop_tint` | ❌ (uses `BackdropConfig::default`) | ❌ |
| `backdrop_glass_fill_color` / `backdrop_glass_tint_color` | ❌ | ❌ |
| `bevel_intensity` / `bevel_spread` / `bevel_color` | ❌ | ❌ |
| `specular_intensity` / `specular_power` / `light_position_*` | ❌ | ❌ |
| `fresnel_intensity` | ❌ | ❌ |
| `surface_effect` (+ `_intensity` / `_chromatic` / `_speed`) | ❌ | ❌ |
| `lighting_mode` / `lighting_strength` | ❌ | ❌ |
| `corner_smoothing` (squircle) | ❌ | ❌ |
| `displacement_*` (lens refraction) | ❌ | ❌ |
| `gradient` (advanced) / `texture` | partial (`Style` gradient fields) | partial |

So a **blur-only** frosted panel round-trips through TOML today. A **rich liquid
glass** surface (vibrancy + bevel + specular + tint + squircle) **cannot be expressed
in a theme file at all** — and not because the TOML parser is behind, but because the
values aren't on `Style`, and `StyleDef` can only mirror `Style`.

### Why `inline_material` doesn't rescue it

The escape hatch is `Style::inline_material: Option<Material>` — you can hand an
element a fully-built glass `Material`. But:

1. A `Material`/`QuadMaterial` is **not serializable as a theme value**. `QuadMaterial`
   is a fixed-size `Pod` GPU struct whose variable-length parts (gradients, shadows)
   are **buffer handles** (`gradient_id`, `shadow_offset/count`) — process-local indices,
   meaningless in a text file or on another machine. (This is the same Style/Material
   boundary the box-shadow work leaned on: `Style.box_shadows: Vec<Shadow>` is portable
   plain data; the interned `(offset, count)` handle on the material is not.)
2. `StyleDef` has **no field for `inline_material`** anyway.
3. Gotcha (verified `view_tree_render.rs:1532`): when `inline_material` *is* set, the
   render path uses it verbatim and **skips `style.box_shadows`** — so the two don't
   compose. An element's shadow has exactly one home: the Style (if optics come from
   Style) or the inline Material (if optics come from a preset).

### Conclusion

The gap is **architectural**, not a stale TODO. The serializable boundary is `Style`;
the rich optics live a layer below it (`Material`) and a layer beside it (the lumina-ui
`Theme` trait). Bridging requires a deliberate choice about *where the optics become
serializable data*, not a parser patch.

## 3. Two scopes of "the dream"

It helps to separate what "shareable refractive-glass theme" can mean:

- **Scope A — shareable per-element *styles*.** "Here's a `card` style / `glassButton`
  style in a file." This is what `style_format` TOML already does for layout/shape/
  shadow; the gap is just the optics. **Tractable.**
- **Scope B — shareable *widget themes*.** "Here's a whole theme where every widget
  (button, slider, tabs, …) adopts the glass look," i.e. a file-loadable `Theme` trait.
  This is a much larger lift (the trait carries closures, enums, per-widget sub-themes,
  platform abstractions) and is a separate project. **Large.**

Most of the value — and the thing the box-shadow work set up — is Scope A. Scope B can
build on whatever Scope A establishes.

## 4. Options (Scope A)

### Option 1 — Lift the optics onto `Style` (+ `StyleDef`)
Add `bevel`, `specular`, `vibrancy`, `tint`, `corner_smoothing`, … as first-class
`Style` fields, then mirror them in `StyleDef`/TOML (as the box-shadow work did for
`Shadow`).
- **+** One layer; everything an element has is on `Style`; trivially serializable.
- **+** The render path already lowers `Style → Material`, so wiring is mechanical.
- **−** Bloats `Style` with ~20 GPU-specific params and **blurs the Style/Material
  boundary** — `Style` stops being "high-level presentation" and becomes a material
  spec. Some optics (`displacement_*`, `surface_effect` modes) really don't belong on a
  general layout `Style`.
- **Scope:** medium (≈20 fields × {Style, StyleDef, parse, lower} + tests).

### Option 2 — A serializable `MaterialDef` referenced by name  *(recommended)*
Introduce a plain-data `MaterialDef` (the mirror of `Material`, exactly as `StyleDef`
mirrors `Style`). A theme file gains a `[materials.*]` section; a style references one
by name, like it already references `$palette` colors:

```toml
[materials.glass]
backdrop_blur = 20.0
vibrancy = 1.4
bevel = { intensity = 0.25, spread = 16.0, color = "#ffffff40" }
tint = "#ffffff14"
corner_smoothing = 0.6

[styles.card]
background = "$surface"
material = "$glass"
box_shadow = "0 6px 12px #0000004d"
```

- **+** Keeps the `Style`/`Material` boundary clean; **extends the existing serialization
  pattern** (`StyleDef` + `ColorPalette` + the `box_shadow` string) rather than warping
  `Style`. Materials become named, reusable, shareable assets — the right granularity for
  "a glass look."
- **+** `Material` already has a public builder; `MaterialDef → Material` is a
  field-for-field lowering, and a `Material`-bundled shadow stays consistent (§2 gotcha
  resolves cleanly: a material reference brings its own optics, a Style brings its own
  shadow).
- **−** More machinery than Option 1 (a `MaterialDef` mirroring ~24 fields + parse/serialize
  + a `material = "$name"` resolution step in `to_style`/`inline_material`).
- **Scope:** medium-large, but self-contained and pattern-consistent.

### Option 3 — Accept and document the split
Declare the boundary intentional: TOML themes cover layout/shape/color/shadow/basic
blur; rich optics require the Rust `Material` presets / `Theme` trait. Just document it.
- **+** Zero engineering; honest.
- **−** Doesn't deliver the dream; "full refractive glass in a shared file" stays impossible.

## 5. Recommendation

**Option 2 (`MaterialDef`).** It's the principled generalization of what already works:
the box-shadow feature proved that rich, declarative appearance data belongs on the
serializable side as plain values referenced from a Style, with interning to GPU handles
happening locally at render. `MaterialDef` does the same for the rest of the optics,
keeps `Style` from becoming a material spec, and yields named, reusable glass materials —
which is the natural unit a designer shares. Option 1 is the faster hack but pays for it
in a muddied `Style`; Option 3 is the honest non-answer.

Scope B (file-loadable `Theme` trait) is explicitly **out of scope here** and deserves
its own plan once Scope A exists.

## 6. Decisions needed before any code

1. **Option 1 vs 2 vs 3.** (Recommendation: 2.)
2. If 2: does `material = "$glass"` set `Style::inline_material`, or a new
   `Style::material_ref` that the lowering resolves? (Resolving at lowering time keeps
   `Style` serializable and avoids embedding a `Material` in `Style`.)
3. Color space / units for optic values in TOML (reuse the `$palette` + hex + px
   conventions from `style_format`).
4. Whether `MaterialDef` round-trips (a `Material → MaterialDef` serializer, mirroring
   `StyleDef::with_box_shadows`) is in v1 or deferred to a theme-editor follow-up.
5. Relationship to the lumina-ui `Theme` trait (Scope B): does a future file-loadable
   `Theme` reference `MaterialDef`s, or is it a parallel track? (Note, don't decide now.)

## Appendix — the box-shadow precedent

The pattern this doc recommends is already proven by Phase A of
`LAYER_FILTER_BLUR_AND_STACKED_SHADOWS_PLAN.md`:

- `Shadow` is plain, serializable data on `Style.box_shadows` (portable).
- It serializes to/from a CSS-style `box_shadow` TOML string (`StyleDef::to_style` /
  `with_box_shadows`).
- It interns to a GPU buffer handle on `QuadMaterial` *locally, at render time*.

`MaterialDef` is the same shape applied to the rest of the surface optics: portable
declarative data in the theme file, GPU realization on the consumer's machine.
