# Design Tokens in the Engine

**Status:** Plan of record. Phases 0–3 done, every moved baseline recorded on the RTX 5090 (2026-09-23). Phase 4 built (2026-09-23); the one new baseline, lumina's `starter/screen`, is still to be recorded on the 5090, after which this plan moves to `docs/completed/`.
**Date:** 2026-09-15
**Repos:** `lumina` (new `api/design` module, `Style`/`View`/`Renderer` changes, examples), `lumina-ui` (becomes a consumer of the moved types), `lumina-builder` (generated code must still compile)

---

## 1. The problem

lumina-ui's `DESIGN_GUIDE.md` closes with the test that falsifies a design
system: *write the shortest program that puts a screen up, and look at it.*
Its `examples/starter.rs` is that program, covered by a golden.

Lumina's own examples are the same test for the engine, and they fail it. A
survey of `examples/**/*.rs` (53 files):

| Literal | Distinct values | Range |
|---|---:|---|
| `font_size(..)` | 12 | 11 – 28 |
| `corner_radius(..)` | 8 | 4 – 30 |
| `.padding(..)` / `.gap(..)` | 15 | 4 – 40 |

None of the font sizes carry leading, weight, or tracking; each is "a size
with no theme", which is the exact thing the guide forbids. And in lumina it
is the *convenient* path: `font_size(12.0)` is the only way to size text on
a `View`, `gap` and `padding` take a bare `f32`, and there is nothing to
resolve a step against. The guide's own rule applies to the engine: **where
the API makes a rule inconvenient to follow, the API is the bug.**

The second half of the problem is who this hurts. Every consumer of raw
lumina is a framework author or a shell/game integrator, and their choices
become defaults for every app downstream of them. Today each of them must
reinvent a type ramp, a spacing scale, and a motion profile, which is the
same "layer nobody could reuse" failure the README says lumina exists to
end. The vault's [aesthetic-defaults] decision (2026-09-10) states the
mechanism: taste lives in defaults and ergonomics, not in documentation, and
the lazy call is the measure. It was applied to lumina-ui; this plan applies
it one layer down.

[aesthetic-defaults]: the `~/Notes/decisions/aesthetic-defaults.md` decision; not a repo file

## 2. What moves, what stays

The design guide mixes two kinds of content. The split is the plan.

**Language-neutral mechanics move into lumina.** They describe *how* text,
motion, and rhythm reach the screen, and every framework needs them:

| lumina-ui today (`src/theme/mod.rs`) | lumina tomorrow |
|---|---|
| `TextTier`, `TextTierStyle`, `TypeRamp`, `TypeScale`, `TextWeightRole`, `font_weight_from_u16` | `api::design::type_ramp` |
| `TextStyle { size, weight, line_height, letter_spacing }` | `api::design::TextMetrics` (renamed; see §4.1) |
| `Density`, `TextDensity` | `api::design::Density` |
| `Space` (`Xs`…`Xxl`, `Px`) and `ThemeSpacing` | `api::design::{Space, SpacingScale}` |
| `ThemeRadii` | `api::design::{Radius, RadiusScale}` (`Radius` is new; see §4.3) |
| `MotionProfile { spring_response, spring_damping }` | `api::design::MotionProfile`, beside `MotionPreference` |
| *(none)* | `api::design::DesignTokens` — the bundle the renderer holds |

Everything in that table depends on nothing from lumina-ui: `TypeScale` uses
`lumina::FontWeight`, `MotionProfile::transition()` builds a
`lumina::Transition`, `Space::resolve` reads two `f32`s. The move is a
copy-paste plus a re-export.

**Opinionated values stay in lumina-ui.** `ThemeColors` and its semantic
roles, every per-widget theme, `ElevationStyle`, `ControlShape`,
`InteractionFeedback`, `with_accent()`, and the named personalities
(Frosted, Obsidian, Vista, Aqua, Solstice, Ember). lumina-ui's `Theme` gains
one method, `fn tokens(&self) -> DesignTokens`, which assembles the engine
bundle from its scale, ramp, density, and motion profile; the runner installs
it once per frame exactly where it installs the motion profile today
(`app.rs`, the `set_default_transition` call before `layout_view_tree`).

**Untouched:** the instance API (`QuadInstance`, `Quad`). It is numeric by
design; a HUD or a plot sets pixels and never asks a theme.

## 3. The missing primitive

lumina has no token-resolution context. `Style` is plain data, and lumina-ui
resolves `Space` at *build* time against a thread-local `ThemeContext`. That
thread-local is the wrong shape for the engine: the renderer already owns
exactly one piece of per-app ambient design state, the default transition,
and applies it at layout (`Renderer::set_default_transition`, "applied at the
next `layout_view_tree`"). Tokens follow the same channel.

```
Renderer::set_design_tokens(DesignTokens)      // replaces set_default_transition
        │
        ▼ layout_view_tree
ViewTree::resolve(tokens)                       // Space → px, Radius → px, TextTier → TextMetrics
        │
        ▼
taffy styles / TextContent metrics / QuadInstance radii  (all f32, as today)
```

Resolution happens once per layout, before taffy and before scene generation,
so nothing below the view tree changes. Views are stored with their tokens
unresolved, which is what makes a theme switch a one-call retune rather than
a rebuild, the same property the default transition already has.

`set_default_transition` is deleted rather than kept beside the tokens:
`DesignTokens::motion` is the single source, and `default_transition()`
reads `tokens.motion.transition()`. Two sources of the same spring would be
the kind of ambiguity this plan exists to remove.

## 4. Design decisions

### 4.1 `TextMetrics`, not `TextStyle`

lumina already has `text::TextStyle` and it means fill, outline, shadow, and
transform. lumina-ui's `TextStyle` means size, weight, leading, and tracking.
Moving the second next to the first would give one crate two `TextStyle`s
that differ only in what they mean, which is the failure the
aesthetic-defaults note names as the one that only a type change can catch.
The moved struct is `TextMetrics`; lumina-ui's name goes with it.

### 4.2 A tier is stored, a size is resolved

`TextContent` gains `tier: Option<TextTier>`. `View::text_tier(TextTier)`
sets it; `View::font_size(f32)` after a tier keeps the tier and overrides
the size, rescaling the leading with it (the lumina-ui semantics, which are
the right ones). Resolution at layout fills `font_size`, `line_height`,
`font_weight`, and `letter_spacing` from the ramp for every field the view
did not set explicitly.

**A bare `.text("…")` gets `TextTier::Body`.** Today it gets
`DEFAULT_FONT_SIZE` (14) × `DEFAULT_LINE_HEIGHT_RATIO` (1.2), which is a
size with no weight and a leading that is wrong for reading text. The neutral
ramp's Body tier is 14 / 1.4 / regular, so the default *size* is unchanged
and only the leading moves; goldens with multi-line text will shift by a few
pixels per line and are regenerated by name.

`font_size(f32)` stays. It is the sanctioned override the guide describes,
and glyph geometry (an icon drawn from a font) genuinely needs it. What
changes is that the tier path is shorter.

### 4.3 `Space` and `Radius` replace bare `f32` on `Style`

`Style::gap`, `Style::padding` (and the per-edge variants), and
`Style::corner_radius` (and the per-corner variants) take the enum. There is
deliberately **no `From<f32>`**: lumina-ui's conversion showed that removing
the numeric path is what makes the compiler enumerate every offending site
and verify every fix. The measured value is spelled `Space::Px(3.0)` /
`Radius::Px(30.0)` and greps as the exception it is.

`Radius` is the new one: `None`, `Sm`, `Md`, `Lg`, `Xl`, `Full`, `Px(f32)`,
mirroring `ThemeRadii`'s tiers. `Full` resolves to the theme's pill value.

`StyleOverride::corner_radius` and the TOML `style_format` (`gap = 16.0`,
`corner_radius = 12.0`) take the same enum; TOML spells a step as a string
(`gap = "md"`) and a measure as a number, and `THEME_SERIALIZATION_PLAN.md`
inherits that grammar.

### 4.4 Defaults

- **`gap` defaults to `Space::Md`.** Zero is a design decision and almost
  always the wrong one, so it is not the fallback (aesthetic-defaults,
  mechanism 1). This is the decision with the widest blast radius: 90 flex
  sites in the examples and an unknown number of tests lay out with an
  implicit zero. The lumina-ui conversion found three load-bearing zeros
  (chrome bars flush against content) among ~190 sites and each now says
  `Px(0.0)` and means it. Expect the same ratio here; read each rather than
  suppress. Goldens are regenerated **by exact test name**, never wholesale.
- **`padding` has no default.** A gap is a relationship between siblings and
  composes; padding is a container's inset and would compound at every level.
  Same reasoning as lumina-ui, same answer.
- **`corner_radius` defaults to `Radius::None`.** A rectangle is a real
  shape, not an unstyled one.
- **`DesignTokens::default()`** is the neutral language: the neutral ramp,
  the doubling spacing scale (2/4/8/16/24/32), `ThemeRadii`'s default tiers,
  `Density::default()`, `MotionProfile::default()` (0.3 s, critically
  damped). It is what raw lumina looks like with no theme installed, and it
  is meant to look considered.

### 4.5 Rejected alternatives

- **Document it better, move nothing.** A guide binds only people already
  paying attention; models and 2 a.m. authors copy the examples. Rejected by
  the decision this plan implements.
- **Thread-local tokens in lumina, resolved at build.** Puts a global in the
  engine and forks the ambient-state channel the renderer already has.
  ~40 lines cheaper than layout-time resolution and wrong.
- **Keep `f32` on `Style`, add `tokens.space(Space::Md)` for callers.** The
  literal stays the shorter path, so entropy keeps winning. Rejected by
  mechanism 2.
- **Move the whole `Theme` trait down.** Colours, widget themes, and
  platform behaviour are about *what the user interacts with*, which the
  README's rule of thumb puts in lumina-ui. Moving them would make the
  compositor opinionated about buttons.

## 5. Phases

Each phase compiles and passes on its own; each is one PR.

### Phase 0 — Move the types (behaviour-preserving)

- New module `src/api/design/` (`mod.rs`, `space.rs`, `radius.rs`,
  `type_ramp.rs`, `density.rs`, `motion_profile.rs`, `tokens.rs`), ~550
  lines including the tests that move with the types. Re-exported from the
  crate root.
- lumina-ui re-exports each moved type from `theme` and deletes its copy;
  `TextStyle` becomes `TextMetrics` at every use site (rename, ~40 sites).
- `Theme::tokens()` added with a default implementation over the existing
  accessors. Nothing calls it yet.
- `Space::resolve` takes a `SpacingScale` and a `Density` rather than a
  theme; lumina-ui's callers go through `Theme::space(step)`, and
  `resolve_current` is gone.
- **Gate:** both crates' unit tests unchanged; lumina-ui goldens unchanged;
  `lumina-builder` compiles with its generated code.

### Phase 1 — Motion through tokens

- `Renderer::set_design_tokens`, `design_tokens()`; `set_default_transition`
  deleted; `default_transition()` derived.
- lumina-ui's runner installs `theme.tokens()` where it installed the
  profile's transition.
- **Gate:** the spring-retune-in-place behaviour keeps its existing test;
  `spring_step_converges` unaffected.
- Raw lumina's ambient spring moves from `Transition::SMOOTH` (stiffness
  630) to the neutral profile, `response(0.3, 1.0)` (stiffness ≈ 439), so
  the engine and lumina-ui's neutral themes share one default.

### Phase 2 — The type ramp

- `TextContent::tier`, `View::text_tier`, resolution in the view tree before
  scene generation; `font_size` after a tier rescales leading.
- Bare text defaults to Body (§4.2).
- lumina-ui's `StyledText::text_tier` / `Label::tier` become thin calls
  over the engine's; its `text_style(tier)` resolves through `tokens()`.
- **Gate:** unit tests asserting the resolved metrics for every tier at all
  three densities; a golden of the ten tiers stacked in the neutral ramp;
  goldens with multi-line body text regenerated by name (leading change).
- As built: `TextContent::tier` is a plain `TextTier` (default Body) with
  `TextMetricOverrides` beside it, since no text is untiered. The view tree
  holds the tokens, resolves views as they enter it (`new`, `set_root`,
  `patch_subtree`, `set_overlay`) and re-resolves everything only when
  `set_design_tokens` receives different tokens. lumina-ui's overlay resolver
  gives each overlay tree the host tree's tokens before its own layout.
  `DEFAULT_FONT_SIZE` and `DEFAULT_LINE_HEIGHT_RATIO` are gone; the ramp is
  the one source of default metrics.
- The leading change reaches further than multi-line text: every auto-sized
  bare text box grows from 1.2 to 1.4 × its size (16.8 → 19.6px for body), so
  any golden with bare text can move, single-line included.

### Phase 3 — Spacing and radii

- `Space` / `Radius` on `Style`, `StyleOverride`, and `style_format`; no
  numeric conversion. `gap` defaults to `Space::Md` (§4.4).
- Resolution in the same view-tree pass as Phase 2, with `Density::scale`
  applied to named steps and never to `Px`.
- lumina-ui passes `Space` straight through; `Theme::space` is deleted
  along with the `theme.spacing()` bindings that fed it.
- **This is the phase that touches every consumer.** Convert lumina's
  examples (17 files with `font_size`, ~200 spacing/radius sites), lumina-ui
  (compiler-enumerated), and check lumina-builder's generated output.
- **Gate:** goldens regenerated by name with each diff inspected; the
  load-bearing zeros listed in the PR description.
- As built: `Style` keeps each declared step beside its resolved pixels
  (`Resolved<Space>` / `Resolved<Radius>`, private; `gap_px()`,
  `padding_px()`, `corner_radii_px()` read them, `*_step(s)()` return the
  declaration). Builders resolve against the neutral tokens, so a style is
  correct before it enters a tree and a `Quad` — which never does — stays
  numeric (`Quad::corner_radius(f32)` is unchanged). The view tree
  re-resolves styles and every override (`hover` … `value`, scroll
  keyframes, drag-over) in the Phase 2 walk. A token change marks the
  layout node styles stale; the next layout rebuilds them, reusing nodes,
  and re-records visual hashes on the text path (the no-text rebuild
  records them itself). `Style::default()` is now `Style::new()`.
- `style_format` spells a step as a name and a measure as a number
  (`ScaleValue`); an unknown name warns and leaves the property unset. The
  web bridge's numeric setters map to `Px`.
- lumina-ui: `Theme::space` is gone; stacks pass their `Space` through and
  leave the gap unset to take `Md` from `Style`; arithmetic that needs a
  pixel value reads `theme.tokens().space(step)`. Widget-theme measures
  (`tc.item_padding` and the like) are `Px`: they are the widget theme's
  own pixels, not steps on the scale.
- Load-bearing zeros, found by rendering HEAD and the change on one GPU
  and byte-comparing every golden, then tracing each gapless multi-child
  container to its source line: lumina-ui's menu surface and items, menu
  bar (its theme gap now always applies), table header/rows/cells,
  virtual list rows, slider thumb track, split view, tree, select, text
  input and text area rows, number input, colour-picker grids, rich label
  runs, the sheet's handle column, the devtools panels, and the image
  viewer's chrome column. In lumina's examples: tiled stripes and ramps
  (`clip_shape_demo`, `alpha_mask_demo`, `hdr_demo`, `vibrant_view_demo`)
  and `app_demo`'s header/content/footer column. Every other moved baseline was a test fixture
  placing a view with a spacer; those state their zero. With them, lumina's
  521 baselines and lumina-ui's are byte-identical to HEAD except the
  typography ones below.
- The typography goldens built their scene before the harness reset the
  ambient theme to Frosted, so since Phase 2 every themed specimen rendered
  Frosted's ramp under its own theme's labels, and `typography_ramp_compact`
  never rendered compact. The scene now builds after the harness; seven
  baselines (`typography_{aqua,vista,ember,solstice,breeze,breeze_dark}`,
  `typography_ramp_compact`) move to what they always meant to show.

### Phase 4 — The lazy call, kept honest

- `examples/basics/starter.rs`: a complete screen with no measured value in
  it, built on raw lumina (`View`, `Style`, `AppLoop`), under a golden.
- A unit test over `examples/` that fails on any `font_size(` outside an
  allowlist file, so the sanctioned overrides are enumerated and every new
  one is a review decision. Spacing and radius need no lint: they no longer
  typecheck as literals.
- `docs/reference/DESIGN_GUIDE.md` for lumina: the ramp over literals,
  motion as a spring, spacing rhythm, colour restraint, glass only where it
  overlays content, and the starter as the falsifying test. It is the
  engine-level half of lumina-ui's guide, which then links to it instead of
  restating the mechanics.
- README: the "Theming, style presets → lumina-ui" row becomes two rows.
  Tokens, the type ramp, and the motion profile are lumina; themes and
  personalities are lumina-ui.
- As built: the starter (`examples/basics/starter.rs`, golden
  `starter/screen` in `tests/visual/starter.rs`, which includes the example
  by path as lumina-ui's does) is tonal only. A border width or a shadow
  is a measured value the tokens do not carry, so the card, the fields
  and the ground are three surface tones and nothing else; the colours are
  named in the file because the engine has no palette. Hover on its two
  buttons runs on the ambient spring, and the app keeps `is_animating`
  true only while that spring settles.
- The lint is `tests/design_lint.rs` over `tests/font_size_allowlist.txt`.
  It reads comments and doc strings too, since those are what gets copied,
  and it fails on a stale entry as well as a missing one. Three files are
  listed, all specimens: `scalable_text_demo` (the sample's size is what
  animates), `vibrant_view_demo` (graded sizes over two backdrops) and
  `liquid_glass_demo` (pangrams sized for the lens). No glyph-geometry
  case remained once the kiosk was converted.
- The examples' `font_size` literals, which Phase 3 listed and left in
  place, are tiers now (17 files, 89 sites): page title `Title`, page lead
  `Caption`, card title `Subtitle`, row title or group label `Subheading`,
  button label `Control`, chrome label `Callout`, readout or key hint
  `Footnote`. `hdr_demo` dropped its explicit bold, since `Title` carries
  the heading weight.
- The kiosk needed a ramp, not four sizes: `TypeRamp::scaled(factor)` is
  new, and the kiosk installs `neutral().scaled(2.0)` through
  `ViewTree::set_design_tokens` with its buttons on `Display`. Viewing
  distance is the one axis the ramp lacked. The kiosk is Linux-only and
  was type-checked for `aarch64-unknown-linux-musl`.
- `docs/reference/DESIGN_GUIDE.md` holds the tier table, the two
  meanings of a bare size, the gap and padding rules and the spring;
  lumina-ui's guide now defers to it for those and keeps what a theme
  adds.

## 6. Size

| | Added | Removed / moved |
|---|---:|---:|
| lumina `api/design` | ~550 (incl. tests) | — |
| lumina resolution pass + `Style`/`View`/`Renderer` API | ~200 | ~30 |
| lumina examples + starter + guide | ~350 | ~200 literal sites rewritten |
| lumina-ui | ~60 (`tokens()`, runner) | ~600 (moved types, `Space::resolve`, spacing bindings) |

Net: lumina-ui gets smaller, lumina gains one module with one job, and the
type ramp exists once.

## 7. Decided before Phase 3

1. **`gap` defaults to `Md` on `Style` itself** (§4.4), not on a
   stack-shaped builder (decided 2026-09-23). lumina has no stack type — a
   container is `Style::new().row()/.column()/.grid()` — so a builder would
   leave zero on the path everyone uses. The cost accepted: a silent
   behaviour change the compiler cannot enumerate (hence the golden
   byte-compare above), and a departure from CSS's `gap: normal`. SwiftUI's
   stacks and `NSStackView` default to a non-zero gap too.
2. **Golden regeneration discipline.** Phases 2 and 3 each move baselines.
   Regenerate by exact test name on the recorded GPU, verify mtimes, and
   note the GPU in the commit (`tests/golden/BASELINE.toml`).
