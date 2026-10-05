# Right-to-Left (RTL) Support

This document specifies how Lumina will support right-to-left languages (Arabic, Hebrew, Persian, Urdu, etc.) across layout, text, rendering, accessibility, and input. RTL is a compositor-level primitive — it affects how pixels get to the screen, not what the user interacts with.

**Status:** Not yet implemented. This is a design document.

---

## Current State

| Component | RTL Status | Notes |
|-----------|------------|-------|
| Layout direction | Not exposed | Taffy 0.10.1 reverses box flow for `Direction::Rtl` but Lumina doesn't pass it |
| Logical properties | None | Only physical `left`/`right`/`top`/`bottom` |
| Text bidi | Automatic | cosmic-text + HarfBuzz handle bidi natively per Unicode Bidi Algorithm |
| Text direction API | Not exposed | No way to force LTR/RTL — direction inferred from content |
| Accessibility | No direction attrs | No `dir` in ARIA, no direction in AccessKit nodes |
| Focus traversal | Physical only | `FocusDirection::Left`/`Right`, no `Start`/`End` |
| Rendering | Physical only | Quad positions computed from physical Taffy output |

The one thing that works today: if you put Arabic text in a `Label`, cosmic-text will shape and render it right-to-left within the text buffer. But the label itself is positioned by LTR layout rules, and the UI around it has no awareness of text direction.

---

## Design Principles

1. **Direction is inherited, not repeated.** Set direction once on a root container; it cascades to all descendants. Individual widgets can override.

2. **Logical over physical.** APIs prefer `start`/`end` over `left`/`right`. Physical properties remain available for cases that genuinely need them (e.g., a fixed-position HUD element).

3. **Taffy reverses box flow; Lumina resolves logical properties.** When `style.direction` is `Rtl`, Taffy lays children out right-to-left across Flexbox, CSS Grid, and Block (reversed box flow, grid column placement, horizontal overflow and scrollbar side). It does **not** expose logical (`start`/`end`) margin/padding/inset — those stay physical `left`/`right`/`top`/`bottom` — and it does **not** inherit `direction` across nesting levels. Resolving Lumina's logical properties to physical edges, and cascading the resolved direction to descendants, is Lumina's job.

4. **Bidi text is free.** cosmic-text handles it. Lumina needs to expose direction *control* (forcing a direction, embedding overrides), not implement bidi shaping.

5. **One primitive, not RTL-specific hacks.** The `Direction` property works for LTR apps too — it's just default. No code paths should check "are we in RTL mode." Layout math is direction-agnostic when using logical properties.

---

## Architecture

### Layer 1: Style API

#### Direction Property

Add a `direction` field to `Style`:

```rust
/// Text and layout direction for this view and its descendants.
///
/// `Auto` resolves from the first strong directional character in the view's
/// text content (per Unicode Bidi Algorithm). For containers without text,
/// `Auto` inherits from the parent — the root defaults to `Ltr`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Direction {
    #[default]
    Ltr,
    Rtl,
    Auto,
}
```

Builder method on `Style`:

```rust
impl Style {
    /// Set the layout and text direction for this view subtree.
    pub fn direction(mut self, dir: Direction) -> Self {
        self.direction = dir;
        self
    }
}
```

Typical usage — set once at the root:

```rust
View::vstack()
    .direction(Direction::Rtl)  // entire app is RTL
    .child(header())
    .child(content())
    .child(footer())
```

#### Logical Layout Properties

Add logical property setters alongside existing physical ones. These resolve to physical values based on the inherited direction:

```rust
impl Style {
    // --- Logical margin ---

    /// Margin on the inline-start side (left in LTR, right in RTL).
    pub fn margin_inline_start(mut self, v: f32) -> Self { ... }

    /// Margin on the inline-end side (right in LTR, left in RTL).
    pub fn margin_inline_end(mut self, v: f32) -> Self { ... }

    /// Margin on both inline sides.
    pub fn margin_inline(mut self, v: f32) -> Self { ... }

    /// Margin on both block sides (top and bottom in horizontal writing mode).
    pub fn margin_block(mut self, v: f32) -> Self { ... }

    // --- Logical padding (same pattern) ---
    pub fn padding_inline_start(mut self, v: f32) -> Self { ... }
    pub fn padding_inline_end(mut self, v: f32) -> Self { ... }
    pub fn padding_inline(mut self, v: f32) -> Self { ... }
    pub fn padding_block(mut self, v: f32) -> Self { ... }

    // --- Logical insets ---
    /// Inset from inline-start edge (left in LTR, right in RTL).
    pub fn inset_inline_start(mut self, v: f32) -> Self { ... }

    /// Inset from inline-end edge.
    pub fn inset_inline_end(mut self, v: f32) -> Self { ... }

    // --- Logical border radius ---
    /// Set corner radii using logical positions.
    pub fn border_radius_logical(
        mut self,
        block_start_inline_start: f32,
        block_start_inline_end: f32,
        block_end_inline_end: f32,
        block_end_inline_start: f32,
    ) -> Self { ... }
}
```

**Physical properties remain.** `margin_left()`, `padding_right()`, etc. are not deprecated. Some layouts genuinely need physical positioning (a shadow always falls to the right regardless of text direction). But documentation and examples should prefer logical properties.

**Storage:** Logical properties are stored as a separate enum variant in the Style struct — not resolved to physical at Style construction time, because direction isn't known until layout. The resolution happens in `convert_style_to_taffy()`:

```rust
enum LogicalOrPhysical {
    Physical([f32; 4]),           // [top, right, bottom, left]
    Logical {
        inline_start: f32,
        inline_end: f32,
        block_start: f32,
        block_end: f32,
    },
}
```

Taffy's margin/inset/padding are physical `Rect<T>` (`left`/`right`/`top`/`bottom`) — there are no `start`/`end` fields. Lumina resolves these logical properties to physical edges itself (see Layer 2); Taffy then reverses the box flow for `direction: Rtl`.

### Layer 2: Taffy Integration

**File:** `src/layout/style_convert.rs`

The `convert_style_to_taffy()` function needs these changes:

1. **Pass direction to Taffy:**
   ```rust
   taffy_style.direction = match resolved_direction {
       Direction::Ltr => taffy::Direction::Ltr,
       Direction::Rtl => taffy::Direction::Rtl,
   };
   ```
   `taffy::Direction` has only `Ltr`/`Rtl` — `Auto` is resolved by Lumina (from inherited direction, falling back to LTR at the root, or from the first strong directional character) *before* this conversion.

2. **Resolve logical properties to physical edges:**
   Taffy's margin/inset (`Rect<LengthPercentageAuto>`) and padding (`Rect<LengthPercentage>`) are physical — `left`/`right`/`top`/`bottom`, no `start`/`end`. The conversion maps each logical property to a physical edge using the resolved direction: in LTR `inline_start → left`, in RTL `inline_start → right` (and vice-versa for `inline_end`). Taffy will then reverse the box flow, so children with a leading-edge margin sit correctly at the start of the RTL flow.

3. **Direction inheritance is Lumina's job.** Taffy reads `direction` from each node's *own* `Style` and defaults it to `Ltr` per node — it does **not** inherit a parent's direction across nesting levels. Lumina resolves the inherited/`Auto` direction while walking the view tree and writes the resolved value onto every node's Taffy `Style`, so each nested subtree flows correctly.

### Layer 3: Text Direction

**File:** `src/text/renderer.rs`

cosmic-text's `Buffer::set_text()` and `Buffer::set_rich_text()` accept text content and infer direction per paragraph using the Unicode Bidi Algorithm. This is correct default behavior.

For explicit direction control:

1. **Direction override on text buffers:**
   When a `Style` has `direction: Rtl`, pass this to cosmic-text so even text that starts with LTR characters (e.g., a number) uses RTL paragraph direction:
   ```rust
   // cosmic-text uses unicode-bidi internally.
   // Set the default paragraph direction on the buffer's metrics or attrs.
   buffer.set_direction(match resolved_direction {
       Direction::Ltr => cosmic_text::Direction::LeftToRight,
       Direction::Rtl => cosmic_text::Direction::RightToLeft,
       Direction::Auto => cosmic_text::Direction::Auto,
   });
   ```

2. **Text alignment follows direction:**
   In LTR, the default text alignment is left. In RTL, the default text alignment is right. When `text_align` is not explicitly set, it should resolve to `Start` (which cosmic-text maps to the paragraph direction).

3. **Cursor and selection in text inputs:**
   Text editing already uses cosmic-text's cursor model, which respects bidi ordering. Arrow key behavior follows visual order (left arrow moves visually left, crossing bidi boundaries as needed). This is the standard behavior and requires no changes.

### Layer 4: Rendering

**File:** `src/layout/view_tree_render.rs`

**No rendering changes needed.** Taffy computes physical `(x, y)` positions after resolving direction. By the time the scene walk (`generate_clipped_scene_recursive()`) reads `layout.location.x`, the direction has already been applied. A view with `margin_inline_start: 16` in an RTL context will have Taffy output a physical `location.x` that accounts for the right-to-left offset.

The SDF shader, quad instance format, and compositing pipeline are direction-agnostic — they operate on physical screen coordinates.

**One exception: gradients.** A `linear-gradient(to right, red, blue)` should arguably mirror to `to left` in RTL contexts. CSS does **not** do this (gradients are physical), and we should follow that convention. If a user wants a direction-aware gradient, they use `to inline-end` — but this is a future enhancement, not a launch requirement.

**A second exception: compositor features that read resolved direction.** A few compositor-level behaviors are direction-aware even though ordinary quad emission is not — they need the *inline direction* of a subtree at render time, not a physical coordinate Taffy has already resolved:

- **Screen transitions.** `NavigationStack`'s `SlidePush` slides the incoming screen in from the *trailing* edge — right in LTR, left in RTL — while the outgoing screen parallaxes toward the leading edge. The screen-transition compositor reads the transition region's resolved direction to pick the slide sign (`trailing_sign`). See [`implementation_plans/SCREEN_TRANSITION_PLAN.md`](implementation_plans/SCREEN_TRANSITION_PLAN.md).
- **Edge-anchored overlays.** A leading/trailing `Drawer` (lumina-ui Presentation) anchors and slides from the inline-start/end edge.

For these, the resolved direction must be **queryable**, not merely written into each node's Taffy style during conversion. Layer 2 already resolves direction while walking the tree; expose it via `ViewTree::resolved_direction(view_id) -> Direction` (with a root-level convenience) so compositor consumers can read the trailing edge without re-deriving inheritance. Until that accessor lands, these consumers take `trailing_sign` as an explicit caller parameter — which is what the screen-transition plan specifies as its interim contract.

### Layer 5: Focus & Navigation

**File:** `src/layout/types.rs`

Replace physical focus directions with logical ones:

```rust
/// Direction for focus traversal.
///
/// `Start`/`End` resolve based on the focused element's inherited direction:
/// - In LTR: Start = Left, End = Right
/// - In RTL: Start = Right, End = Left
/// `Up`/`Down` are always physical (block axis).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FocusDirection {
    /// Toward the inline start (left in LTR, right in RTL).
    Start,
    /// Toward the inline end (right in LTR, left in RTL).
    End,
    /// Toward the block start (up in horizontal writing mode).
    Up,
    /// Toward the block end (down in horizontal writing mode).
    Down,
}
```

**Keyboard mapping:** The Left arrow key maps to `FocusDirection::Start` and Right maps to `FocusDirection::End`. The direction resolution happens at the point of focus movement, using the currently focused element's resolved direction.

**Tab order** is unaffected — it follows DOM/view-tree order, not visual order. This matches web platform behavior.

### Layer 6: Accessibility

**File:** `src/a11y/node.rs`, `src/a11y/web.rs`

1. **AccessKit (desktop):** Add `text_direction` to the accessibility node properties. AccessKit supports `TextDirection::LeftToRight` and `TextDirection::RightToLeft` on text nodes.

2. **ARIA (web):** Set `dir="rtl"` on the root ARIA element when the resolved root direction is RTL. Individual elements with overridden direction get their own `dir` attribute:
   ```rust
   // In web.rs ARIA bridge
   if resolved_direction == Direction::Rtl {
       element.set_attribute("dir", "rtl");
   }
   ```

3. **Reading order:** Screen readers use the DOM/tree order combined with `dir` attributes to determine reading order. No explicit reading-order metadata is needed beyond correct `dir` attributes.

---

## What Lumina Does NOT Need to Handle

These are application-level or toolkit-level concerns, not compositor primitives:

| Concern | Where it belongs | Why not lumina |
|---------|-----------------|----------------|
| Locale detection | Application / lumina-ui | Compositor doesn't know about locales |
| Number/date formatting | Application / ICU library | Not a rendering concern |
| Translation / string lookup | Application / fluent-bundle | Not a rendering concern |
| Calendar systems | Application | Not a rendering concern |
| Input method switching | OS / winit | Platform responsibility |
| Mirroring icons | Application / lumina-ui | Semantic decision, not automatic |

**Icon mirroring deserves a note:** Some icons should mirror in RTL (a "forward" arrow becomes a "back" arrow) and some should not (a checkbox checkmark stays the same). This is a semantic decision per icon, not an automatic transform. lumina-ui can provide a `mirror_in_rtl: bool` property on icons; the compositor provides the `direction` context to resolve it.

---

## Implementation Plan

### Phase 1: Direction + Logical Properties (core primitive)

1. Add `Direction` enum to `src/api/style/enums.rs`
2. Add `direction` field to `Style` struct with `.direction()` builder method
3. Add `LogicalOrPhysical` storage for margin, padding, insets
4. Add logical property builder methods (`margin_inline_start`, etc.)
5. Update `convert_style_to_taffy()` to pass direction and resolve logical properties
6. Add direction inheritance tracking in layout computation
7. Expose resolved direction for render-time consumers: `ViewTree::resolved_direction(view_id) -> Direction` plus a root-level convenience, consumed by screen transitions and edge-anchored overlays (see Layer 4)
8. Unit tests: verify that `margin_inline_start(16)` produces physical left margin in LTR, right margin in RTL; verify `resolved_direction()` reports the inherited direction for a nested node

### Phase 2: Text Direction

1. Pass resolved `Direction` to cosmic-text buffer creation
2. Default text alignment follows direction (`Start` = left in LTR, right in RTL)
3. Unit tests: verify RTL text alignment, mixed bidi paragraph rendering

### Phase 3: Focus Navigation

1. Replace `FocusDirection::Left`/`Right` with `Start`/`End`
2. Update keyboard event handlers to map arrow keys to logical directions
3. Update all focus traversal code to resolve logical → physical using the focused element's direction
4. Unit tests: verify Left arrow moves to `Start` in both LTR and RTL contexts

### Phase 4: Accessibility

1. Add `text_direction` to `AccessibilityAttrs`
2. Map to AccessKit `TextDirection` on desktop
3. Map to `dir` attribute in web ARIA bridge
4. Integration tests with screen reader simulation

### Phase 5: lumina-ui Integration (not in lumina core)

This happens in the `lumina-ui` crate, not the compositor, but is listed for completeness:

1. All lumina-ui widgets use logical properties internally (`padding_inline_start` instead of `padding_left`)
2. Widgets that have directional semantics (Breadcrumb separator, SplitView divider position, ScrollView scrollbar position, NavigationStack slide direction, Drawer edge anchoring) respect inherited direction
3. Icon `mirror_in_rtl` property
4. lumina-builder locale preview uses direction to mirror the canvas

---

## Testing Strategy

### Unit Tests

```rust
#[test]
fn direction_resolves_logical_margin() {
    // LTR: inline-start = left
    let style = Style::new()
        .direction(Direction::Ltr)
        .margin_inline_start(16.0);
    let taffy_style = convert_style_to_taffy(&style, Direction::Ltr);
    assert_eq!(taffy_style.margin.left, LengthPercentageAuto::Length(16.0));
    assert_eq!(taffy_style.margin.right, LengthPercentageAuto::Length(0.0));

    // RTL: inline-start = right
    let style = Style::new()
        .direction(Direction::Rtl)
        .margin_inline_start(16.0);
    let taffy_style = convert_style_to_taffy(&style, Direction::Rtl);
    assert_eq!(taffy_style.margin.right, LengthPercentageAuto::Length(16.0));
    assert_eq!(taffy_style.margin.left, LengthPercentageAuto::Length(0.0));
}

#[test]
fn direction_inherits_from_parent() {
    let root = View::vstack()
        .direction(Direction::Rtl)
        .child(View::label("مرحبا")); // child inherits RTL

    // After layout, the label's text should be right-aligned
    // and its inline-start margin should resolve to the right side
}

#[test]
fn auto_direction_detects_rtl_text() {
    let label = View::label("مرحبا بالعالم")
        .direction(Direction::Auto);
    // Should resolve to RTL because first strong character is Arabic
}

#[test]
fn physical_properties_ignore_direction() {
    // margin_left is always physical left, regardless of direction
    let style = Style::new()
        .direction(Direction::Rtl)
        .margin_left(16.0);
    let taffy_style = convert_style_to_taffy(&style, Direction::Rtl);
    assert_eq!(taffy_style.margin.left, LengthPercentageAuto::Length(16.0));
}

#[test]
fn focus_start_maps_to_correct_physical_direction() {
    // In LTR, Start = Left
    assert_eq!(
        resolve_focus_direction(FocusDirection::Start, Direction::Ltr),
        PhysicalDirection::Left
    );
    // In RTL, Start = Right
    assert_eq!(
        resolve_focus_direction(FocusDirection::Start, Direction::Rtl),
        PhysicalDirection::Right
    );
}
```

### Golden Image Tests

1. **RTL flexbox layout:** HStack with three children in RTL — children should appear right-to-left
2. **Mixed direction:** RTL root with an LTR override on one child — only that child's subtree flows LTR
3. **Bidi text:** A label containing mixed Arabic + English text — should render with correct visual ordering
4. **Logical margin/padding:** A card with `padding_inline_start(24)` rendered in both LTR and RTL — padding should appear on opposite sides

### Integration Tests

1. **Accessibility direction:** Verify AccessKit nodes carry correct `TextDirection`
2. **ARIA `dir` attribute:** Verify web ARIA bridge emits `dir="rtl"` on RTL elements
3. **Focus traversal:** Verify Left/Right arrow keys navigate in the correct logical direction under both LTR and RTL

---

## Dependencies

| Crate | Role | Status |
|-------|------|--------|
| `taffy` 0.10.1 | `Direction` enum, RTL box-flow reversal | Already a dependency; box-flow reversal exists but unused. Logical-property resolution is Lumina's job — Taffy's margin/padding/inset are physical |
| `cosmic-text` 0.15.0 | Bidi text shaping via HarfBuzz, buffer direction | Already a dependency; bidi works automatically |
| `accesskit` | `TextDirection` on accessibility nodes | Already a dependency; direction property exists |
| `unicode-bidi` | Resolve `Direction::Auto` from text content | Transitive dependency of cosmic-text |

**No new dependencies required.** All needed functionality exists in current dependencies — it just needs to be wired through Lumina's API and layout pipeline.

---

## References

- [CSS Writing Modes Level 4](https://www.w3.org/TR/css-writing-modes-4/) — spec for `direction`, logical properties
- [CSS Logical Properties Level 1](https://www.w3.org/TR/css-logical-1/) — `margin-inline-start`, `padding-block-end`, etc.
- [Unicode Bidi Algorithm (UAX #9)](https://www.unicode.org/reports/tr9/) — how text direction is determined
- [Taffy `Direction` support](https://docs.rs/taffy/latest/taffy/style/enum.Direction.html)
- [Material Design Bidirectionality](https://m2.material.io/design/usability/bidirectionality.html) — practical guidelines for mirroring UI
- [Apple Human Interface Guidelines: Right to Left](https://developer.apple.com/design/human-interface-guidelines/right-to-left) — platform-specific RTL guidance
