# CSS Grid Exposure — `display: grid` on `lumina::Style`

**Status:** ✅ COMPLETE. Phases 1–3 merged to `main` (ca90047, 2026-07-17). Phase 4: lumina-ui `responsive_grid()` + RESPONSIVE_DESIGN.md landed as lumina-ui `a3d4f0e` (2026-07-18); theme-format grid support (CSS grid-template strings in `style_format.rs`, with `Display` impls on the grid types emitting the same syntax) and inspector grid display landed 2026-07-18. Remaining scope cut, not debt: §6 alignment properties, exposed when a consumer appears.
**Date:** 2026-07-17
**Repos touched:** `lumina` (the primitive), `lumina-ui` (`responsive_grid()` becomes sugar; `RESPONSIVE_DESIGN.md` Phase 3 update)

> **Implementation notes beyond the plan.** Taffy 0.12.1's grid algorithm
> computes each item's content-size contribution relative to the item's own
> grid area, not the container, so scrollable grids under-report their
> extent; `ViewTree::content_size` derives grid containers' extent from
> child bounds instead, pinned by
> `taffy_grid_content_size_underreports_implicit_tracks` (remove the
> correction when a taffy upgrade makes the pin fail). Also pinned:
> `repeat(auto-fill, [1fr])` with no definite track size collapses to a
> single zero-width column in taffy.

## Summary

Taffy's full CSS Grid implementation — `repeat(auto-fill, minmax(280px, 1fr))`
and all — is compiled into every lumina binary today and unreachable. Lumina
depends on `taffy = { version = "0.12.1", features = ["content_size"] }`
without `default-features = false` (`Cargo.toml:31`), and taffy's default
features include `grid`. Meanwhile `style_convert.rs:30` hardcodes
`display: Display::Flex` and `lumina::Style` has no grid property.

This plan exposes grid through `Style`: a `GridTrack` vocabulary for track
sizing, explicit `display` switching with builder auto-promotion, line/span
child placement, per-axis gaps, and the conversion + test work in
`style_convert.rs`. No new dependencies, no new features, no wasm impact —
the layout engine is already there; we are adding the steering wheel.

### Why it matters

lumina-ui's responsive design proposal (`<workspace>/lumina-ui/docs/RESPONSIVE_DESIGN.md`,
revalidated in lumina-ui 627d4c2) specifies `responsive_grid()`, which computes
a column count from the **viewport** width at build time, chunks children into
`hstack` rows, and pads partial rows with phantom cells. Because it can only
see the viewport, it needs an `available_width()` override footgun for any grid
that doesn't span the window (sidebar layouts, split panes) — and it goes stale
the moment the container resizes without a rebuild.

A native grid computes columns from the **container's** laid-out width at
layout time, every layout pass. The entire problem class — override footgun,
phantom cells, stale column counts — dissolves without container queries.
`responsive_grid()` then reduces to thin sugar (§9).

## 1. Verified ground truth

Claims this design builds on, checked 2026-07-17:

| Fact | Where |
|---|---|
| taffy 0.12.1 with default features (grid included, plus `content_size`) | `Cargo.toml:31` |
| `display: Display::Flex` hardcoded; no grid fields converted | `src/layout/style_convert.rs:30` |
| No grid property on `Style`; flat struct, pub fields, `const fn new()` | `src/api/style/style.rs:26-594` |
| Builders are `const fn` except where allocation or `debug_assert!` formatting intrudes (`box_shadow`, `filter`, `inline_gradient`, `width_fraction`) | `style.rs:693,1254,1263` |
| `Style` also derives `Default`; new fields must default identically in `new()` and the derive | `style.rs:26` |
| `layout_hash()` enumerates every field that flows into `convert_style_to_taffy` — drives incremental `set_style()` skipping | `style.rs:2731`, `tree_helpers.rs:409` |
| `visual_hash()` is a superset used by scene-fragment caching | `style.rs:2547` |
| Conversion is per-view: each child converts its own style, so child placement fields map naturally | `tree_helpers.rs:75,114` |
| The `parent_overflow` → `flex_shrink: 0` scroll hack is flex-only; taffy ignores `flex_shrink` on grid items | `style_convert.rs:23` |
| Wrapped text measures lazily via taffy's measure closure; re-measured at final width after layout | `tree_helpers.rs:116-164`, `view_tree.rs:1521` |
| Value-spring overrides re-convert the full effective style, so grid fields flow through with no extra work | `view_tree.rs:1262-1269` |
| Taffy's `MinTrackSizingFunction` cannot hold `fr` — taffy itself coerces fr/fit-content minimums to `auto` | `taffy-0.12.1/src/style/grid.rs` (`From<MaxTrackSizingFunction>`) |
| Taffy's `gap: Size<LengthPercentage>` — `width` is column-gap, `height` is row-gap; lumina currently writes one value to both | `style_convert.rs:55-58` |
| Team convention: layout-engine behavior is documented with tests | `style_convert.rs` (`taffy_width_percent_with_max_width_redistribution`) |

Taffy's grid style surface (all behind the already-enabled `grid` feature):
`grid_template_columns`/`grid_template_rows: GridTrackVec<GridTemplateComponent<S>>`,
`grid_auto_rows`/`grid_auto_columns: GridTrackVec<TrackSizingFunction>`,
`grid_auto_flow: GridAutoFlow`, `grid_row`/`grid_column: Line<GridPlacement<S>>`,
plus `align_content`/`justify_items` we choose not to expose (§6).
`TrackSizingFunction` is a `{min, max}` pair; single values set both;
`fr` sets `{auto, fr}`.

## 2. API shape: the track vocabulary

### Options considered

**Shape A — mirror taffy's type structure exactly.**

```rust
pub struct GridTrack { min: MinBound, max: MaxBound }     // MinBound has no Fr
pub enum MinBound  { Auto, Px(f32), Percent(f32), MinContent, MaxContent }
pub enum MaxBound  { Auto, Px(f32), Percent(f32), Fr(f32), MinContent, MaxContent, FitContent(f32) }
pub enum GridTemplateItem { Track(GridTrack), Repeat(RepeatCount, Vec<GridTrack>) }
pub enum RepeatCount { Count(u16), AutoFill, AutoFit }

// usage:
.grid_columns([GridTemplateItem::Repeat(
    RepeatCount::AutoFill,
    vec![GridTrack { min: MinBound::Px(280.0), max: MaxBound::Fr(1.0) }],
)])
```

Five public types. Every invalid state (fr-as-min, nested repeat) is
unrepresentable, but users must learn the min/max pair model before writing
their first plain `1fr` column, and the common case reads like plumbing.

**Shape B — one recursive enum + two small helpers.**

```rust
pub enum GridTrack {
    Auto, Px(f32), Percent(f32), Fr(f32), MinContent, MaxContent, FitContent(f32),
    MinMax { min: TrackBound, max: TrackBound },
    Repeat { count: RepeatCount, tracks: Vec<GridTrack> },
}
pub enum TrackBound  { Auto, Px(f32), Percent(f32), Fr(f32), MinContent, MaxContent }  // Copy
pub enum RepeatCount { Count(u16), AutoFill, AutoFit }                                  // Copy

// usage:
.grid_columns([GridTrack::Px(240.0), GridTrack::Fr(1.0), GridTrack::Fr(2.0)])
.grid_columns([GridTrack::repeat(RepeatCount::AutoFill,
    vec![GridTrack::minmax(TrackBound::Px(280.0), TrackBound::Fr(1.0))])])
```

Three public types. Two invalid states remain representable and are handled at
conversion exactly the way taffy and CSS handle them (§2 "Invalid states").

**Shape C — CSS strings via taffy's `parse` feature.**

```rust
.grid_columns_css("repeat(auto-fill, minmax(280px, 1fr))")
```

Zero new types, maximal familiarity — and a runtime failure mode on every
typo, invisible to the compiler. Requires enabling taffy's `parse` feature
(pulls `cssparser`). Rejected as the primary API: lumina returns `Result`
instead of panicking precisely because errors should be impossible or
handled, and a stringly-typed layout API manufactures a new error class.
Could be added later as a dev-tool convenience on top of Shape B; nothing in
Shape B precludes it.

### Decision: Shape B

Quantified: A costs 5 types and forces the minmax pair model on the 90% case
(`Fr(1.0)`, `Px(240.0)`) that never needs it; B costs 3 types and two
documented coercions; C costs a runtime error class. B's flat variants match
how CSS authors think (`1fr` is a track, not a `{min: auto, max: 1fr}` pair),
and its names extend the existing `Dimension::{Auto, Px, Percent}` vocabulary
with exactly the grid-specific additions (`Fr`, `MinContent`, `MaxContent`,
`FitContent`, `MinMax`, `Repeat`).

New module `src/api/style/grid.rs` (keeps `enums.rs` under the 1000-line
module budget; it is at 525):

```rust
/// One column or row track in a grid template.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum GridTrack {
    /// Sized by content (`auto`).
    Auto,
    /// Fixed size in pixels.
    Px(f32),
    /// Percentage of the container's content box (100.0 = 100%).
    Percent(f32),
    /// Fraction of the remaining space (`fr`). `Fr(1.0)` ≡ `1fr`.
    Fr(f32),
    /// `min-content` — smallest size that fits the content.
    MinContent,
    /// `max-content` — size the content takes with no wrapping.
    MaxContent,
    /// `fit-content(<px>)` — grows with content up to the given pixel limit.
    FitContent(f32),
    /// `minmax(min, max)` — sized within the given bounds.
    MinMax { min: TrackBound, max: TrackBound },
    /// `repeat(count, tracks)` — repeats the track list. With
    /// [`RepeatCount::AutoFill`]/[`AutoFit`], the count is computed from the
    /// container's laid-out width at layout time.
    Repeat { count: RepeatCount, tracks: Vec<GridTrack> },
}

/// A scalar bound inside `minmax()` — every [`GridTrack`] variant except
/// `FitContent`, `MinMax`, and `Repeat`, which CSS does not allow there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrackBound { Auto, Px(f32), Percent(f32), Fr(f32), MinContent, MaxContent }

/// The count argument of `repeat()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatCount {
    /// Repeat exactly N times.
    Count(u16),
    /// As many tracks as fit; leftover tracks stay (empty tracks keep their size).
    AutoFill,
    /// As many tracks as fit; empty tracks collapse to zero.
    AutoFit,
}

impl GridTrack {
    /// `minmax(min, max)`.
    pub const fn minmax(min: TrackBound, max: TrackBound) -> Self { ... }
    /// `repeat(count, tracks)`. `count` accepts a plain `u16` or a [`RepeatCount`].
    pub fn repeat(count: impl Into<RepeatCount>, tracks: impl Into<Vec<GridTrack>>) -> Self { ... }
    /// Feeds layout-relevant data into a hasher (mirrors `Dimension::layout_hash`).
    pub fn layout_hash(&self, hasher: &mut impl std::hash::Hasher) { ... }
}

impl From<u16> for RepeatCount { ... }        // 3u16 → Count(3), matches taffy
impl From<f32> for GridTrack   { ... }        // 240.0 → Px, matches Dimension::from(f32)
impl From<f32> for TrackBound  { ... }        // same convention
```

No blessed shorthand for the auto-fill card template in the engine. The
compositor exposes the general form; `responsive_grid()` in lumina-ui *is*
the sugar (§9). One deliberate omission from the CSS grammar: `Repeat` holds
a track list (CSS allows multi-track repeats like `repeat(3, 100px 1fr)`),
so nothing is lost.

### Invalid states and how they resolve

Two constructions are representable but not valid CSS. Both are handled in
one place (`convert_grid_track`), with a `debug_assert!` to teach during
development and a CSS-consistent coercion in release (the `width_fraction`
precedent — `style.rs:694`):

1. **`Fr` as a `minmax` minimum.** CSS rejects the declaration; taffy's own
   `From<MaxTrackSizingFunction> for MinTrackSizingFunction` coerces fr to
   `auto`. We coerce identically, so lumina and its layout engine agree.
2. **`Repeat` nested inside `Repeat`.** CSS forbids nesting. The inner
   repeat is skipped (debug_assert names the rule).

Making these unrepresentable is exactly Shape A — priced above and rejected.

### Const-ness boundary

Track lists allocate (`Vec<GridTrack>`), so the four track-list builders are
non-`const`, joining `box_shadow`, `filter`, and `inline_gradient` on the
allocating side of the existing boundary. Everything else new — `display`
switching, placement, per-axis gaps, `minmax` — is `const fn`. `Style::new()`
**stays `const`**: `Vec::new()` is const, and the new enum fields have const
default variants. The derived `Default` also stays in agreement with `new()`
for every new field (empty vecs, `Auto`/`Row`/`Flex` defaults, `None` gaps).

## 3. Display switching

### Options considered

**A — explicit `display` field only.** `.grid()` required; grid builders
don't touch it. Footgun: set tracks, forget `.grid()`, get silent flexbox.

**B — implicit from track presence.** No field; conversion checks
`!grid_template_columns.is_empty() || …`. No footgun, but a grid with only
implicit tracks (`display: grid` + auto-placement, no templates) becomes
inexpressible, and "which fields make it a grid" is an invisible rule.

**C — restructure `Style` into `layout: LayoutMode::Flex{…} | Grid{…}`.**
Truly unrepresentable invalid states — at the cost of breaking every flex
builder call site (44 `const fn` layout builders, every consumer in lumina,
lumina-ui, examples, and downstream repos), forking `StyleOverride`, and
ending the flat-pub-field ergonomics. Hundreds of changed lines to prevent a
state that option D makes unreachable through the API anyway. Rejected.

### Decision: explicit field + builder auto-promotion (D = A + auto-set)

```rust
/// Layout algorithm for this view's children.  (enums.rs)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Display {
    /// Flexbox (default) — the existing behavior.
    #[default]
    Flex,
    /// CSS Grid — children are placed into tracks defined by the
    /// `grid_template_*` / `grid_auto_*` properties.
    Grid,
}
```

- `Style` gains `pub display: Display` (default `Flex`; `new()` and the
  `Default` derive agree).
- Every grid *container* builder (`grid_columns`, `grid_rows`,
  `grid_auto_rows`, `grid_auto_columns`, `grid_auto_flow`) sets
  `display = Display::Grid` as a side effect — through the builder API, the
  option-A footgun is unreachable.
- `.grid()` exists for the implicit-tracks case (`display: grid` with
  auto-placement only).
- Child *placement* builders (`grid_column`, `grid_row`, spans) do **not**
  promote — they describe the child, and the parent decides the algorithm,
  exactly as in CSS.

**Precedence with flex properties:** the `display` field is authoritative.
On a grid container, `justify_content` and `align_items` remain meaningful
(taffy applies grid semantics: track distribution on the inline axis, item
alignment within cells on the block axis — same mapping, no new code).
`flex_direction`, `flex_grow`, `flex_shrink`, and the scroll-container
`flex_shrink: 0` override are ignored by taffy in grid mode; we pass them
through unchanged and document it. This matches CSS exactly — `flex-grow` on
a grid item is inert in every browser — so there is no lumina-invented
precedence rule to learn. Placement fields on children of a flex container
are likewise inert (taffy ignores them), mirroring CSS.

## 4. Child placement

In scope: numeric lines and spans. The motivating card grid needs neither,
but "featured card spans 2 columns" is the first thing every real card grid
does, and per the parity bar it must not require a workaround. Priced: one
`Copy` enum, two `Style` fields, four `const` builders, one conversion
function, four hash lines — ~120 lines including tests. Included.

```rust
/// Where a grid item is placed on one axis (column or row).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GridPlacement {
    /// Auto-placement (default).
    #[default]
    Auto,
    /// Span N tracks from wherever auto-placement lands.
    Span(u16),
    /// Start at grid line N (1-based; negative counts from the end).
    Line(i16),
    /// Start at grid line N and span the given number of tracks.
    LineSpan(i16, u16),
    /// Start and end grid lines.
    LineRange(i16, i16),
}
```

Five variants cover taffy's full numeric surface (`Line<GridPlacement>`
start/end pairs) with one concept:

| Lumina | taffy `{start, end}` |
|---|---|
| `Auto` | `{Auto, Auto}` |
| `Span(n)` | `{Span(n), Auto}` |
| `Line(i)` | `{Line(i), Auto}` |
| `LineSpan(i, n)` | `{Line(i), Span(n)}` |
| `LineRange(a, b)` | `{Line(a), Line(b)}` |

`Style` gains `pub grid_column: GridPlacement` and `pub grid_row:
GridPlacement`, with builders `.grid_column(p)`, `.grid_row(p)` and the
high-frequency sugar `.grid_column_span(n)` / `.grid_row_span(n)` (all
`const`). Named lines (`GridPlacement::NamedLine`) are cut with named areas
(§6).

## 5. Alignment and gaps

**Alignment: full reuse, zero new properties.** `justify_content` and
`align_items` convert exactly as today; taffy gives them their grid meanings.
Not exposed in v1: `align_content` (block-axis track distribution),
`justify_items`, `align_self`, `justify_self`. Each is a real CSS property
with real uses, but none is needed by any current consumer, the default
(`stretch`/`start`) behavior is correct for the motivating cases, and each is
a mechanical ~20-line addition (field + builder + conversion + hash) when a
consumer appears. Cut cleanly, listed in §6.

**Gaps: reuse `gap`, add per-axis overrides.** The existing `gap: f32`
already feeds both taffy axes (`style_convert.rs:55-58`) and keeps its
meaning — it is the CSS `gap` shorthand. Two new fields provide the per-axis
form CSS card grids routinely use (`row-gap: 24px; column-gap: 16px`):

```rust
/// Row gap in pixels. `None` (default) falls back to `gap`.
pub row_gap: Option<f32>,
/// Column gap in pixels. `None` (default) falls back to `gap`.
pub column_gap: Option<f32>,
```

with `const` builders `.row_gap(px)` / `.column_gap(px)`. Conversion becomes:

```rust
gap: Size {
    width:  LengthPercentage::length(style.column_gap.unwrap_or(style.gap)),
    height: LengthPercentage::length(style.row_gap.unwrap_or(style.gap)),
},
```

Behavior is bit-identical when the overrides are unset. The overrides apply
to flex containers too (only the main-axis one is observable without wrap),
which is correct CSS behavior, not a grid special case. The alternative —
changing `gap` to `[f32; 2]` — breaks `inspector.rs`, `style_format.rs`
(theme serialization), `web/bridge.rs`, and every `.gap(x)` call for zero
expressive gain over the fallback pair. Rejected.

**Auto flow.** Included: `pub grid_auto_flow: GridAutoFlow` with
`enum GridAutoFlow { #[default] Row, Column }` — column-flow grids
(horizontal scrollers) are a first-class pattern. `RowDense`/`ColumnDense`
are cut (§6).

**Implicit track sizing.** Included: `grid_auto_rows` / `grid_auto_columns:
Vec<GridTrack>` (empty = taffy default `auto`). The motivating auto-fill grid
wants uniform row heights (`grid_auto_rows([GridTrack::Px(180.0)])`); cost is
two fields reusing the existing type, two builders, two conversion lines.

## 6. Scope cuts

Cut whole, not stubbed. Each line names what a future consumer would unlock:

- **Named areas / named lines** (`grid-template-areas`, `NamedLine`,
  `NamedSpan`): needs string plumbing through `CheapCloneStr` and a
  template-area parser. No consumer. The `GridPlacement` enum gains variants
  when one appears; nothing in this design blocks it.
- **Dense packing** (`GridAutoFlow::RowDense`/`ColumnDense`): taffy supports
  it; cut per scope discipline until a masonry-style consumer exists. Two
  enum variants + two match arms when needed.
- **Subgrid**: not implemented in taffy 0.12; nothing to expose.
- **`align_content`, `justify_items`, `align_self`, `justify_self`**: see §5.
- **Grid property animation via `StyleOverride`**: interpolating track lists
  is a design problem of its own (track count changes mid-animation). Items
  inside grids animate exactly as before (transforms, opacity, springs on
  `width_percent` of the item). The value-spring path (`view_tree.rs:1262`)
  re-converts the full effective style, so container grid fields survive an
  item's animated override untouched.
- **Theme serialization** (`style_format.rs`) and **inspector** grid display
  (`tools/inspector.rs`): follow-ups with stated impact — themes cannot
  declare grid templates, and the inspector will show a grid container's
  children with correct bounds but label the container's layout as it does
  today. Neither blocks the primitive; both are listed in §10 Phase 4.
- **CSS-string parsing** (Shape C): possible later dev convenience.

## 7. Conversion and engine integration

### `style_convert.rs`

```rust
Style {
    display: match style.display {
        crate::api::Display::Flex => taffy::Display::Flex,
        crate::api::Display::Grid => taffy::Display::Grid,
    },
    // ...existing fields unchanged...
    gap: /* per-axis fallback, §5 */,
    grid_template_columns: convert_track_list(&style.grid_template_columns),
    grid_template_rows:    convert_track_list(&style.grid_template_rows),
    grid_auto_rows:        convert_auto_tracks(&style.grid_auto_rows),
    grid_auto_columns:     convert_auto_tracks(&style.grid_auto_columns),
    grid_auto_flow:        convert_grid_auto_flow(style.grid_auto_flow),
    grid_column:           convert_grid_placement(style.grid_column),
    grid_row:              convert_grid_placement(style.grid_row),
    ..Default::default()
}
```

New converters, all pure and unit-tested like the existing ones:
- `convert_track_list(&[GridTrack]) -> GridTrackVec<GridTemplateComponent<…>>`
  — maps scalar variants to `Single(TrackSizingFunction)`, `Repeat` to
  `GridTemplateRepetition { count, tracks, line_names: vec![] }`. Applies the
  two coercions from §2 (fr-min → auto, nested repeat skipped) here and only
  here.
- `convert_auto_tracks(&[GridTrack]) -> GridTrackVec<TrackSizingFunction>` —
  same scalar mapping; `Repeat` is not valid in `grid-auto-*` (debug_assert +
  skip, same policy).
- `convert_grid_placement(GridPlacement) -> Line<taffy::GridPlacement>` — the
  §4 table.
- `convert_grid_auto_flow` — two-arm match.

Grid fields always convert (they're empty/`Auto` by default, matching taffy's
defaults), so there is no display-conditional branching to keep consistent.
Note: `style_convert.rs` does `use taffy::prelude::*`, so the new lumina
`Display` must be referenced by path (`crate::api::Display`) to avoid
shadowing taffy's — the pseudocode above already does.

The `parent_overflow` scroll hack (`flex_shrink = 0` for children of scroll
containers) stays as-is: taffy ignores `flex_shrink` on grid items, so a grid
inside a scroll container is unaffected by construction. A regression test
pins this (§8).

### Hashing — scene cache and incremental layout

All new fields join **both** hashes, or grids silently stop relaying:
- `layout_hash()` (`style.rs:2731`): `display` discriminant, the four track
  lists (length + per-track `GridTrack::layout_hash`, recursive through
  `MinMax`/`Repeat`), `grid_auto_flow` discriminant, both placements, both
  gap overrides. This is what lets the keyed-reuse path
  (`tree_helpers.rs:409`) detect a changed template and call `set_style()`.
- `visual_hash()` (`style.rs:2547`): same additions (it embeds the layout
  fields), keeping scene-fragment invalidation correct when a keyed view's
  template changes between rebuilds.

A hash-sensitivity unit test (template change → different `layout_hash`;
identical styles → identical hash) guards both.

### Text measurement and `content_size`

Text nodes are taffy **leaves** with a measure closure
(`taffy_layout.rs:160`); taffy's grid track-sizing algorithm calls the same
closure with the cell's known/available dimensions, so wrapping text inside a
grid cell measures against its track width with no lumina changes. The
post-layout wrapped-text refresh (`view_tree.rs:1521`) is keyed on the node's
final width and is layout-algorithm-agnostic. One interaction needs a pinning
test rather than code: for non-wrapping text, lumina injects the measured
size as `min_size` (`tree_helpers.rs:134`), which becomes the item's
min-content floor inside an `fr`/`minmax` track — CSS-consistent (long
unbreakable content wins over `1fr`), but worth documenting with a test so
nobody "fixes" it into a clipping bug later.

`content_size` (the taffy feature lumina already enables) reports implicit
track growth, so `ViewTree::content_size()` and scroll physics work for
scrollable grids unchanged — covered by a quirk test.

### What needs no changes

Verified no-ops, listed so the diff review knows they were considered:
damage tracking and bounds caching read taffy layout output (algorithm-
agnostic); the value-spring override path re-converts full styles; resize
already re-runs layout with the new definite size, which is precisely what
makes auto-fill respond to container width; a11y tree building consumes
layout bounds, not layout algorithms; WASM builds compile taffy grid today.

## 8. Taffy-quirk regression tests

Convention per `taffy_width_percent_with_max_width_redistribution`: when we
depend on a layout-engine behavior, we pin it with a test against raw taffy
in `style_convert.rs`'s test module. Planned pins:

1. `taffy_auto_fill_column_count` — 1200px container,
   `repeat(auto-fill, minmax(280px, 1fr))`, 16px gap → 4 columns; 600px → 2.
   Asserts the `(available + gap) / (min + gap)` math `responsive_grid()`
   approximates is what the engine natively produces.
2. `taffy_auto_fit_collapses_empty_tracks` — auto-fit vs auto-fill with 2
   items in a 4-track space: auto-fit items stretch, auto-fill leaves ghost
   tracks.
3. `taffy_auto_repeat_with_pure_fr_track` — CSS says auto-repeat requires a
   definite track size; document what taffy does with
   `repeat(auto-fill, [1fr])` rather than assuming.
4. `taffy_percent_track_resolves_against_content_box` — percent tracks +
   container padding.
5. `taffy_min_content_floor_beats_fr` — an unbreakable-content item in a
   `1fr` track forces the track wider (the §7 text-measurement interaction).
6. `taffy_span_creates_implicit_tracks` — `Span(3)` in a 2-column template.
7. `taffy_grid_item_ignores_flex_shrink` — pins the §7 claim that the
   scroll-container `flex_shrink` hack cannot affect grid children.
8. `taffy_grid_content_size_includes_implicit_tracks` — scrollable grid
   reports overflow extent via `content_size`.

Plus conversion unit tests: every `GridTrack` variant → expected taffy value,
both invalid-state coercions, the placement table, display mapping, gap
fallback, and builder auto-promotion (`grid_columns` implies
`display: Grid`).

## 9. Consumer story: lumina-ui

`responsive_grid()` (RESPONSIVE_DESIGN.md, ~60 lines of chunking, phantom
cells, and viewport math) reduces to:

```rust
pub fn build(self) -> View {
    let style = Style::new()
        .grid_columns([GridTrack::repeat(
            RepeatCount::AutoFill,
            vec![GridTrack::minmax(
                TrackBound::Px(self.min_column_width),
                TrackBound::Fr(1.0),
            )],
        )])
        .gap(self.gap)
        .padding(self.padding);
    View::new().style(style).children(self.items)
}
```

Deleted outright: `available_width()` (the container's laid-out width is now
the input, so the override has nothing to override), the row-chunking loop,
phantom cells (partial last rows align natively), and the `width(0) +
flex_grow(1)` cell hack. The helper keeps earning its place as vocabulary —
"a responsive card grid" in one call — which is the right engine/toolkit
split.

**Follow-up in lumina-ui** (after this lands): rewrite `responsive_grid()`
per above; update RESPONSIVE_DESIGN.md — the `responsive_grid` section and
its container-query caveat (the caveat dissolves for grids), and Phase 3,
which currently says "Add `responsive_grid()` (including `available_width`)".
The `SizeClass`/`adaptive()` viewport machinery is unaffected — it solves
navigation-level adaptation, which grid does not.

## 10. Implementation plan

Single lumina branch, phases land as separate commits. ~700–900 lines total
including tests.

**Phase 1 — vocabulary and Style surface** (~450 lines)
- `src/api/style/grid.rs`: `GridTrack`, `TrackBound`, `RepeatCount`,
  `GridPlacement`, `GridAutoFlow`, constructors, `From` impls,
  `layout_hash`, unit tests. Serde derives behind the existing `serde`
  feature, matching `JustifyContent`.
- `enums.rs`: `Display`.
- `style.rs`: 10 new fields (§3–§5) in the struct, `new()`, both hashes;
  builders `grid()`, `grid_columns`, `grid_rows`, `grid_auto_rows`,
  `grid_auto_columns`, `grid_auto_flow`, `grid_column`, `grid_row`,
  `grid_column_span`, `grid_row_span`, `row_gap`, `column_gap`.
- `mod.rs` re-exports; hash-sensitivity tests.
- Gate: `cargo test --features testing --lib`; `Style::new()` still `const`.

**Phase 2 — conversion + quirk pins** (~400 lines)
- `style_convert.rs`: display/gap changes, four converters, coercion
  debug_asserts; conversion unit tests; the eight §8 taffy pins.
- Gate: full `cargo test --features testing`; both feature configs
  (`--no-default-features` parity per CI matrix) compile warning-free.

**Phase 3 — visual proof** (~250 lines + PNGs)
- Golden tests (mandatory for visual features): auto-fill card grid at two
  container widths (2 vs 4 columns from the same tree), a spanning featured
  card, an explicit `[Px, Fr, MinMax]` dashboard template, a scrollable
  grid. Fixtures carry real text and queue `scene.text` — quad-only
  fixtures have shipped regressions before.
- `examples/layout/grid_demo.rs` + Cargo.toml entry; verify via the
  lumina-devtools MCP server (`launch` → `list_elements` → ≤2 screenshots).
- Gate: goldens inspected by eye, not just passing.

**Phase 4 — consumers and follow-ups** (lumina-ui repo + named debts)
- lumina-ui: `responsive_grid()` rewrite + RESPONSIVE_DESIGN.md edits (§9).
- Named follow-ups, tracked not stubbed: theme-format grid support
  (`style_format.rs`), inspector grid panel, and the §6 alignment
  properties when a consumer appears.

### Completion criteria

1. The §9 snippet works in lumina-ui against the new engine API.
2. Auto-fill column count changes when only the container (not viewport)
   width changes — proven by a `ViewTree::compute_layout` unit test at two
   widths and the two-width golden pair.
3. Both hashes cover every new field (test-enforced).
4. All §8 pins committed and green; goldens visually inspected.
5. `wasm32-unknown-unknown` builds; no new deps; no `unsafe`; no panics
   outside tests; `#![warn(missing_docs)]` clean.
