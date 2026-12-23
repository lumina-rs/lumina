# Right-to-Left (RTL) Support

This document specifies how Lumina will support right-to-left languages (Arabic, Hebrew, Persian, Urdu, etc.) across layout, text, editing, scrolling, rendering, accessibility, and widgets. RTL is a compositor-level primitive — it affects how pixels get to the screen, not what the user interacts with.

**Status:** COMPLETE (Phases 1–4 landed across `lumina` `beb0686e`/`0a0000ce`/`479a75c4` and `lumina-ui`: direction inheritance, logical `Style` edges, bidi editing/alignment, RTL horizontal scrolling, accessibility, and RTL-aware widgets). *Remaining dependency note:* explicit paragraph base-direction override on neutral-only strings awaits `0.4.0`'s `parley` migration (`cosmic-text 0.19` hardcodes auto-detection).

---

## Current State

| Component | RTL Status | Notes |
|-----------|------------|-------|
| Layout direction | Not exposed | `taffy 0.14.0` implements `Direction::Rtl` across Flexbox, Grid, Block, overflow, and scrollbar gutter, but Lumina does not pass it |
| Logical properties | None | Physical edge fields on `Style` are private behind getters/builders (`margin_px`, `insets`, `border_edges`, `padding_px`, `corner_radii_px`), ready for internal logical storage |
| Text bidi shaping | Automatic | `cosmic-text 0.19` + HarfBuzz handle bidi per paragraph via `unicode_bidi::BidiInfo::new(line, None)` |
| Text direction override | Blocked / not wired | **`cosmic-text 0.19` has no `Buffer::set_direction` API** — `ShapeLine::build` hardcodes `BidiInfo::new(line, None)` (auto-detect only) |
| Text alignment | Enum logical, layout LTR-only | `TextAlign::{Start, Center, End}` exists (`src/api/text_content.rs`), but `src/layout/view_tree_scene.rs` maps `Start => content_x` unconditionally |
| Text editing (caret, selection, keys) | LTR-only | Lumina owns `TextField`/`EditableText` + `TextRenderer` geometry (does not use `cosmic_text::Editor`): `get_cursor_pos` ignores `glyph.level.is_rtl()`, `get_selection_rects` merges each line to one rect (breaking disjoint mixed-bidi selections), and `Key::Left`/`Key::Right` step logically by grapheme |
| Horizontal scrolling | LTR-only | `src/layout/scroll.rs` clamps horizontal scroll to `[0.0 .. content_width - viewport_width]` from the left edge; no RTL right-origin scroll or inline-end scrollbar |
| Compositor directional hooks | APIs logical, LTR-mapped | `ScreenTransition` accepts `trailing_sign`, `PanEdge::{Leading, Trailing, Top, Bottom}` exists (`src/api/gesture.rs`, LTR-mapped in `view_tree_events.rs`), and `lumina-ui` `DrawerEdge::{Leading, Trailing, Top, Bottom}` exists |
| Focus traversal | Spatial physical; linear LTR-only | `lumina::FocusDirection::{Left, Right, Up, Down}` is 2D spatial (`c_center_x`) and should stay physical; 1D linear stepping in `lumina-ui` (`FocusManager`, `Tabs`, `Slider`, `TreeView`, etc.) is LTR-only |
| Accessibility | Per-run text done; container `dir` missing | `src/a11y/text_layout.rs` + `src/a11y/text_runs.rs` already emit per-run `accesskit::TextDirection::RightToLeft`; container-level direction on `AccessibilityAttrs` and ARIA `dir` in `src/a11y/web.rs` are not wired |

The one thing that works today: if you put Arabic or Hebrew text in a `Label`, `cosmic-text` shapes and reorders it right-to-left within the shaped line, and AccessKit text runs mark RTL runs as `TextDirection::RightToLeft`. Layout, alignment, text editing, scrolling, overlays, and widgets all assume LTR.

---

## Design Principles

1. **Direction is inherited, not repeated.** Set direction once on a root container; it cascades to all descendants. Individual views can override.

2. **Logical over physical.** APIs prefer `inline_start`/`inline_end` (`start`/`end`) over `left`/`right`. Physical properties remain available for cases that genuinely need them (e.g., fixed physical offsets or shadows).

3. **Taffy reverses box flow; Lumina cascades direction and resolves logical edges.** When `style.direction` is `taffy::Direction::Rtl`, `taffy 0.14.0` lays children out right-to-left across Flexbox, CSS Grid, and Block (reversed box flow, grid column placement, horizontal overflow, and left-side scrollbar gutter). It does **not** expose logical margin/padding/border/inset — those stay physical `left`/`right`/`top`/`bottom` — and it does **not** inherit `direction` across nesting levels. Resolving Lumina's logical edges to physical sides, and cascading resolved direction to every node, is Lumina's job.

4. **Bidi shaping is handled by `cosmic-text`; direction override and editing geometry are Lumina's job.** `cosmic-text` runs UAX #9 bidi reordering via `unicode-bidi` and HarfBuzz, but `0.19` exposes no paragraph base-direction override, and Lumina owns caret placement, selection rectangles, and keyboard navigation in `TextRenderer` and `src/text/shortcuts.rs`.

5. **Distinguish 2D spatial from 1D logical navigation.** Arrow keys in 2D spatial focus navigation always move visually in the direction of the arrow. Arrow keys in 1D linear controls (`Tabs`, `RadioGroup`, `Slider`, `MenuBar`, `TreeView`) map visual Left/Right to logical next/previous according to resolved direction.

---

## Architecture

### Layer 1: Style API (`src/api/style/`)

#### Direction Property

Separate *declared* direction (on `Style`) from *resolved* direction (after inheritance and `Auto` resolution):

```rust
/// Concrete inline layout and text direction after inheritance and `Auto` resolution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ResolvedDirection {
    #[default]
    Ltr,
    Rtl,
}

/// Declared direction on a [`Style`].
///
/// Leaving `Style`'s direction unset (`None`) inherits from the parent
/// (defaulting to `Ltr` at the root). Setting `Some(Direction::Auto)` resolves
/// from the first strong directional character in the view's text content
/// (UAX #9), falling back to the inherited direction if none is found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Ltr,
    Rtl,
    Auto,
}
```

Storing `direction: Option<Direction>` on `Style` keeps "inherit from parent" (`None`, the default) distinct from "explicitly detect from text content" (`Some(Direction::Auto)`), matching CSS `direction` inheritance vs HTML `dir="auto"`.

Builder method on `Style` (and forwarded on `View`):

```rust
impl Style {
    /// Set the layout and text direction for this view subtree.
    pub const fn direction(mut self, dir: Direction) -> Self {
        self.direction = Some(dir);
        self
    }
}
```

#### Logical Layout & Visual Properties

Add logical property setters alongside existing physical ones on `Style` (and forward on `View` where physical setters are forwarded):

```rust
impl Style {
    // --- Logical margin ---
    pub const fn margin_inline_start(mut self, v: f32) -> Self { ... }
    pub const fn margin_inline_end(mut self, v: f32) -> Self { ... }
    pub const fn margin_inline(mut self, v: f32) -> Self { ... }
    pub const fn margin_block_start(mut self, v: f32) -> Self { ... }
    pub const fn margin_block_end(mut self, v: f32) -> Self { ... }
    pub const fn margin_block(mut self, v: f32) -> Self { ... }

    // --- Logical padding (Space tokens, matching padding_left/right) ---
    pub const fn padding_inline_start(mut self, p: Space) -> Self { ... }
    pub const fn padding_inline_end(mut self, p: Space) -> Self { ... }
    pub const fn padding_inline(mut self, p: Space) -> Self { ... }
    pub const fn padding_block_start(mut self, p: Space) -> Self { ... }
    pub const fn padding_block_end(mut self, p: Space) -> Self { ... }
    pub const fn padding_block(mut self, p: Space) -> Self { ... }

    // --- Logical insets (Px and Percent) ---
    pub const fn inset_inline_start(mut self, px: f32) -> Self { ... }
    pub const fn inset_inline_end(mut self, px: f32) -> Self { ... }
    pub const fn inset_inline_start_percent(mut self, percent: f32) -> Self { ... }
    pub const fn inset_inline_end_percent(mut self, percent: f32) -> Self { ... }

    // --- Logical per-edge borders ---
    pub const fn border_inline_start(mut self, width: f32, color: Color) -> Self { ... }
    pub const fn border_inline_end(mut self, width: f32, color: Color) -> Self { ... }
    pub const fn border_block_start(mut self, width: f32, color: Color) -> Self { ... }
    pub const fn border_block_end(mut self, width: f32, color: Color) -> Self { ... }

    // --- Logical border radius (Radius tokens, matching corner_radii) ---
    pub const fn corner_radii_logical(
        mut self,
        block_start_inline_start: Radius,
        block_start_inline_end: Radius,
        block_end_inline_end: Radius,
        block_end_inline_start: Radius,
    ) -> Self { ... }
}
```

**Physical properties remain.** `margin_left()`, `padding_right()`, `border_left()`, etc. are not deprecated.

**Storage:** Because `Style`'s `margin`, `padding`, `corner_radii`, `inset_*`, and `border_*` fields are all private, internal representation can switch to a logical-aware container (tracking physical vs logical inline edges, or separate logical slots with CSS cascade precedence) without breaking callers. `StyleOverride` (`src/api/style/style_override.rs`) should mirror any logical border/corner-radius overrides it supports for hover/focus/active states.

---

### Layer 2: Taffy Integration & Direction Inheritance (`src/layout/style_convert.rs`, `src/layout/view_tree.rs`)

1. **Cascade resolved direction during tree walk:**
   `taffy 0.14.0` reads `style.direction` per node and defaults to `Ltr` — it does **not** inherit across nesting levels. While building/updating `ViewTree`, compute each view's `ResolvedDirection` from `(parent_dir, style.direction, text_content)` and store it per `ViewId`.

2. **Expose `ResolvedDirection` to render/event consumers:**
   Add `ViewTree::resolved_direction(&self, view_id: ViewId) -> ResolvedDirection` (plus a root convenience) so layout, text placement, scroll, screen transitions, edge pans, overlays, and accessibility all read the same resolved value.

3. **Pass direction and resolved physical edges to Taffy (`convert_style_to_taffy`):**
   - Map `ResolvedDirection` → `taffy::Direction::{Ltr, Rtl}`.
   - Resolve logical margin, padding, inset, and border widths to physical `[top, right, bottom, left]` before constructing `taffy::Style`.
   - Resolve logical border colors and `corner_radii` to physical edges/corners for quad lowering (`Quad::to_material`, `view_tree_render.rs`), and check `callout_padding_offsets` for any logical callout edge.
   - Include resolved direction in style layout/paint hashes so toggling direction invalidates cached layout, quads, and scroll RTT caches.

---

### Layer 3: Text Direction, Alignment & Bidi Editing (`src/text/`, `src/layout/view_tree_scene.rs`)

#### 3.1 Explicit paragraph direction override (`cosmic-text 0.19` constraint)

`cosmic-text 0.19.0` does **not** expose `Buffer::set_direction(...)`; `ShapeLine::build` (`shape.rs:1348`) hardcodes `unicode_bidi::BidiInfo::new(line, None)`, so paragraph base direction is always inferred from the first strong character. That breaks strings like `"42 items"` or `"(123)"` inside an explicit `Direction::Rtl` container.

Two implementation paths (decide before starting Phase 2):
- **Preferred — upstream `cosmic-text` base-direction override:** add an optional base `unicode_bidi::Level` on `BufferLine` / `ShapeLine::build` (passed to `BidiInfo::new(line, base_level)`). Cleanest design with zero string rewriting or byte-offset translation.
- **Fallback — UAX #9 directional isolates:** wrap each paragraph in `U+2067 RLI` / `U+2066 LRI` + `U+2069 PDI` when `direction` is explicitly `Rtl` or `Ltr`, with a single centralized offset translator bridging raw text indices and shaped buffer indices across `hit_test`, `get_cursor_pos`, `get_selection_rects`, `StyledSpan` ranges, IME preedit, and `EditTextLayout`.

#### 3.2 Text alignment (`TextAlign::{Start, Center, End}`)

- `src/layout/view_tree_scene.rs`: resolve `TextAlign::Start` and `TextAlign::End` against `tree.resolved_direction(view.id())` (`Start` → left edge in LTR, right edge in RTL; `End` → opposite).
- Multi-line wrapped buffers in `src/text/renderer.rs`: pass explicit `cosmic_text::Align::Left` / `Center` / `Right` derived from `(TextAlign, ResolvedDirection)` (or `None` when `Direction::Auto`) so wrapped lines align consistently with the box's resolved direction rather than fighting `view_tree_scene.rs`'s box offset.

#### 3.3 Bidi text editing (`TextRenderer`, `TextField`, `shortcuts.rs`, `TextInput`/`TextArea`)

Lumina does not use `cosmic_text::Editor`; it drives editing through `EditableText`/`TextField` (logical byte offsets) + `TextRenderer` geometry. Three concrete fixes are required:

1. **Caret position (`TextRenderer::get_cursor_pos` in `src/text/renderer.rs`):**
   - For an RTL glyph (`glyph.level.is_rtl()`), logical `start` sits at the **right** edge `(glyph.x + glyph.w)` and logical `end` sits at the **left** edge `glyph.x` (opposite of LTR).
   - Empty lines place the caret at the inline-start edge (`0.0` in LTR, container width in RTL).
   - Carry `CursorAffinity` at bidi run boundaries so visual caret placement is unambiguous.
2. **Selection rectangles (`TextRenderer::get_selection_rects` in `src/text/renderer.rs`):**
   - A contiguous logical byte range spanning mixed LTR and RTL runs is **visually disjoint**. Instead of collapsing a line to one `[first_x .. last_x]` rect, group selected glyphs into contiguous visual spans and emit one rect per contiguous visual span.
3. **Visual arrow navigation (`src/text/shortcuts.rs`, `TextInput`, `TextArea`):**
   - `Key::Left` and `Key::Right` in editable text must step **visually** across glyphs in the shaped `LayoutRun` (crossing bidi run boundaries naturally), rather than incrementing/decrementing logical grapheme offsets blindly.
   - `Home`/`End`, `Backspace`/`Delete`, and word selection remain logical.
   - Single-line `TextInput` horizontal scroll must anchor to the inline-start (right) edge in RTL.

---

### Layer 4: Horizontal Scrolling & Directional Rendering

#### 4.1 Ordinary quad rendering (`src/layout/view_tree_render.rs`)

Ordinary quad positions need no direction branching: Taffy computes physical `(x, y)` coordinates after applying `Direction::Rtl`, and shaders operate in physical coordinates. Linear gradients remain physical (`to right` does not flip), matching CSS.

#### 4.2 Horizontal scrolling (`src/layout/scroll.rs`, `lumina-ui/src/widgets/scroll_view.rs`, `scrollbar.rs`)

Currently `src/layout/scroll.rs` assumes horizontal scroll starts at `0.0` on the left and clamps to `[0.0 .. (content_width - viewport_width).max(0.0)]`.

In an RTL scroll container:
- `taffy 0.14.0` overflows content toward the inline-end (left) edge and reserves the vertical scrollbar gutter on the **left**.
- Scroll origin starts at the inline-start (right) edge (rest offset = `0.0` showing the rightmost content), scrolling toward the inline-end (left) reveals overflowing children, and wheel/drag signs map naturally to visual pan direction.
- `ScrollView` / `Scrollbar` place vertical scrollbars on the inline-end edge (right in LTR, left in RTL) and initialize horizontal scroll thumb position at the inline-start edge.

#### 4.3 Direction-aware compositor features

Wire `ViewTree::resolved_direction(view_id)` into the consumers that already have interim LTR parameters:
- **Screen transitions (`src/layout/screen_transition.rs`):** derive `trailing_sign` (`+1.0` in LTR, `-1.0` in RTL) from the transition region's resolved direction.
- **Edge-pan gestures (`src/layout/view_tree_events.rs`):** resolve `PanEdge::Leading` / `PanEdge::Trailing` against the pan view's resolved direction (`Leading` = left in LTR, right in RTL).
- **Edge-anchored overlays (`lumina-ui/src/overlay/`):** resolve `DrawerEdge::Leading` / `DrawerEdge::Trailing` against the overlay host's resolved direction.

---

### Layer 5: Focus & Keyboard Navigation

- **Keep `lumina::FocusDirection::{Left, Right, Up, Down}` physical** (`src/layout/types.rs`, `src/layout/view_tree_events.rs`). `ViewTree::navigate_in_group` compares physical screen centers (`c_center_x < from_center_x` for `Left`, `>` for `Right`). In an RTL UI, pressing the Left Arrow key must still move focus spatially to the left.
- **Make 1D linear widget stepping direction-aware** in `lumina-ui` (`lumina-ui/src/focus/mod.rs` and horizontal widgets: `Tabs`, `RadioGroup`, `Slider`, `MenuBar`, `Breadcrumb`, `TreeView` expand/collapse). In RTL, `Key::Left` steps to the *next* logical item (visually left) and `Key::Right` steps to the *previous* logical item (visually right).
- **Tab order** stays in view-tree (DOM) order, matching the web platform.

---

### Layer 6: Accessibility (`src/a11y/`)

1. **Per-run text direction (already implemented):** `EditTextLayout::from_buffer` (`src/a11y/text_layout.rs`) and `src/a11y/text_runs.rs` already set `accesskit::TextDirection::RightToLeft` / `LeftToRight` on text runs. Verify they stay accurate once Layer 3's explicit direction override lands.
2. **Container & node direction:**
   - Add `pub direction: Option<ResolvedDirection>` (or derive from `ViewTree::resolved_direction`) when building `AccessibilityAttrs` / AccessKit nodes (`src/a11y/node.rs`, `src/a11y/tree.rs`).
   - Emit `dir="rtl"` (and `dir="ltr"` on LTR overrides inside an RTL subtree) in the web ARIA bridge (`src/a11y/web.rs`).

---

## What Lumina Does NOT Handle

| Concern | Where it belongs | Why not lumina |
|---------|------------------|----------------|
| Locale detection | Application / `lumina-ui` | Compositor does not own locale policy |
| Number/date formatting | Application / ICU library | Not a rendering concern |
| Translation / string lookup | Application / `fluent-bundle` | Not a rendering concern |
| Calendar systems | Application | Not a rendering concern |
| Input method switching | OS / `winit` | Platform responsibility |
| Automatic icon mirroring | Application / `lumina-ui` | Semantic per icon (arrows mirror; checkmarks do not); `lumina-ui` provides `Icon::mirror_in_rtl` using resolved direction |

---

## Implementation Plan

### Phase 1: Direction Inheritance + Logical `Style` Primitives (`lumina`)

1. Add `Direction` and `ResolvedDirection` to `src/api/style/enums.rs`.
2. Add `direction: Option<Direction>` to `Style` + `.direction()` builder on `Style` and `View`.
3. Add logical edge storage and builders (`margin_inline_*`, `padding_inline_*`, `inset_inline_*`, `border_inline_*`, `corner_radii_logical`, plus block equivalents) on `Style` (and `View` / `StyleOverride` where applicable).
4. Cascade `ResolvedDirection` in `ViewTree`, expose `ViewTree::resolved_direction(view_id)`, and include it in layout/paint cache hashes.
5. Update `convert_style_to_taffy()` and quad border/corner lowering to pass `taffy::Direction` and resolve logical edges.
6. Wire `ViewTree::resolved_direction` into `ScreenTransition` (`trailing_sign`) and `PanEdge::Leading`/`Trailing`.
7. Unit tests: logical edge resolution in LTR vs RTL, nested inheritance + overrides, `Direction::Auto` first-strong-character detection, physical property invariance, `PanEdge::Leading` edge hit-testing in RTL.

### Phase 2: Text Direction, Alignment & Bidi Editing (`lumina`)

1. Resolve `cosmic-text` base-direction override (upstream base-level API preferred, or directional isolates with centralized offset translation).
2. Wire `ResolvedDirection` into `TextAlign::Start`/`End` placement (`view_tree_scene.rs`) and wrapped buffer alignment (`text/renderer.rs`).
3. Fix `TextRenderer::get_cursor_pos` for `glyph.level.is_rtl()` and RTL empty-line origin.
4. Fix `TextRenderer::get_selection_rects` to emit disjoint visual rects for mixed-bidi selections.
5. Implement visual Left/Right cursor navigation across bidi runs (`src/text/shortcuts.rs` + `TextRenderer`) and RTL horizontal scrolling in `TextInput`.
6. Unit tests covering RTL/mixed-bidi caret geometry, disjoint selection rects, hit-testing, and visual cursor stepping.

### Phase 3: Horizontal Scrolling & Accessibility (`lumina`)

1. Update `src/layout/scroll.rs` and `ViewTree` scroll bounds/clamping for RTL right-origin horizontal scroll and left-side scrollbar gutter.
2. Wire resolved direction into AccessKit nodes (`src/a11y/node.rs`, `src/a11y/tree.rs`) and web ARIA `dir` attributes (`src/a11y/web.rs`).
3. Integration tests for RTL horizontal scroll math, AccessKit direction, and ARIA `dir` output (including nested LTR-in-RTL overrides).

### Phase 4: `lumina-ui` & `lumina-builder` Integration

1. Migrate direction-sensitive physical edge calls across `lumina-ui` widgets and tools (~140+ call sites) to logical setters.
2. Wire `ViewTree::resolved_direction` into directional widgets: `Drawer` (`DrawerEdge`), `NavigationStack`, `ScrollView`/`Scrollbar`, `Slider`, `Progress`, `Toggle`, `TreeView` (indent, chevron, Left/Right expand/collapse), `DisclosureGroup`, `Breadcrumb`, `SplitView`, `Menu`/`Submenu`, `Select`/`Popover`/`Tooltip`, `Tabs`, `Toast`, `FocusManager`, and `Icon::mirror_in_rtl`.
3. Add optional `direction` to `lumina-builder`'s node/canvas schema (defaulting to inherited/LTR for full JSON backward compatibility), live RTL canvas preview, and logical edge export option.

---

## Testing Strategy

### Unit Tests

- Logical margin, padding, inset, border, and corner-radius resolution in LTR and RTL.
- Direction inheritance across nested containers and mixed RTL-with-LTR-island subtrees.
- `Direction::Auto` detection from first strong directional character (and fallback to inherited direction on neutral/numeric strings).
- Physical properties (`margin_left`, `border_left`, etc.) remain invariant under `Direction::Rtl`.
- Bidi editing: `get_cursor_pos` on pure RTL and mixed LTR/RTL runs, `get_selection_rects` producing disjoint visual rects for cross-run selections, and visual Left/Right arrow stepping.
- Spatial `FocusDirection::Left`/`Right` stays visually left/right in RTL; 1D linear widget stepping reverses logical order in RTL.
- RTL horizontal scroll clamping and initial offset.

### Visual Tests (No Stored Reference Images)

Follow Lumina's visual test rules (pixel/edge assertions, same-run `testing::compare_renders` reftests, and `testing::capture` reviewed via `scripts/review_renders.sh` — no stored golden PNGs):

1. **RTL flexbox & grid equivalence reftest:** HStack/Grid with `Direction::Rtl` + `padding_inline_start` + `border_inline_start` matches an equivalent explicit physical LTR layout via `compare_renders`.
2. **Mixed direction:** RTL root with an LTR child override — pixel assertions verify child order and accent border side in each subtree.
3. **Bidi text & alignment:** Arabic/Hebrew and mixed bidi labels under `TextAlign::Start`/`End` — edge assertions confirm ink sits flush to the expected inline edge.
4. **Bidi selection & caret:** Mixed LTR+RTL text input with cross-run selection — pixel assertions verify disjoint highlight bands and caret placement without highlighting unselected gaps.

### Integration Tests

1. **Accessibility:** Verify AccessKit nodes carry `TextDirection` and web ARIA bridge emits `dir="rtl"` / `dir="ltr"` on root and overridden subtrees.
2. **Gestures & overlays:** Verify `NavigationStack` back-swipe and `DrawerEdge::Leading` open from the right edge in RTL.

---

## Dependencies

| Crate | Version | Role | Status |
|-------|---------|------|--------|
| `taffy` | `0.14.0` | `Direction::{Ltr, Rtl}`, RTL Flexbox/Grid/Block flow, overflow, scrollbar gutter | Already a dependency; ready to wire (logical edges & inheritance are Lumina's job) |
| `cosmic-text` | `0.19.0` | Bidi shaping via HarfBuzz & `unicode-bidi` | Already a dependency; **no `Buffer::set_direction` API** (see Layer 3.1) |
| `accesskit` | `0.24.1` | `TextDirection` on accessibility nodes | Already a dependency; already used for per-run text in `src/a11y/text_runs.rs` |
| `unicode-bidi` | transitive | `Direction::Auto` first-strong-char resolution (or isolate fallback) | Already in dependency tree via `cosmic-text` |

---

## References

- [CSS Writing Modes Level 4](https://www.w3.org/TR/css-writing-modes-4/) — `direction`, writing modes
- [CSS Logical Properties Level 1](https://www.w3.org/TR/css-logical-1/) — `margin-inline-start`, `border-inline-start`, etc.
- [Unicode Bidi Algorithm (UAX #9)](https://www.unicode.org/reports/tr9/) — paragraph direction, isolates, visual reordering
- [Taffy `Direction`](https://docs.rs/taffy/latest/taffy/style/enum.Direction.html)
- [Material Design Bidirectionality](https://m2.material.io/design/usability/bidirectionality.html)
- [Apple Human Interface Guidelines: Right to Left](https://developer.apple.com/design/human-interface-guidelines/right-to-left)
