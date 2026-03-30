# Text Edit Rendering Plan

> **Status:** NOT STARTED

## Context

The lumina-ui text input widget renders its cursor (caret) by splitting text at the cursor position and inserting a 2px-wide flex child between the segments. This causes visible text displacement when the cursor blinks or moves via arrow keys — behavior that doesn't match any real text input. Click-to-position is also broken (always goes to end) because there's no text measurement available at event handling time.

The fix: make cursor/selection rendering a **declarative property of text content** that the layout/render pipeline handles using real text metrics, rather than a layout hack in the widget.

## Current State

| Component | Status | Notes |
|-----------|--------|-------|
| `TextRenderer::get_cursor_pos()` | Have | Returns `(x, y, height)` for a byte offset in a shaped buffer |
| `TextRenderer::hit_test()` | Have | Maps `(x, y)` click coords to byte position |
| `TextRenderer::get_selection_rects()` | Have | Returns `Vec<(x, y, w, h)>` for a byte range |
| Buffer creation during text shaping | Have | Compositor already creates buffers for every `QueuedText` |
| `SortedRenderData::from_items()` | Have | Interleaves quads and text by z-index |
| TextMeasurer at widget build time | **Missing** | Only available during layout, not in `build()` |
| Caret/selection on TextContent | **Missing** | No way to declare edit decorations on a text view |
| Text hit-test cache | **Missing** | No way for event handlers to map clicks to byte positions |

---

## Design

### New Primitive: `TextEditInfo` on `TextContent`

The widget declares *what* to render (cursor byte position, selection range). The compositor computes *where* using the shaped text buffer it already creates. This follows Lumina's existing pattern: View declares, pipeline renders.

```
Widget layer:   View::new().text("hello").text_edit_info(info)
                    |
TextContent:    edit_info: Some(TextEditInfo { caret: byte 2, ... })
                    |
PositionedText: edit_info propagated through unchanged
                    |
QueuedText:     edit_info propagated through unchanged
                    |
Compositor:     Buffer already shaped -> get_cursor_pos(buffer, 2) -> emit caret quad
                Selection -> get_selection_rects(buffer, ...) -> emit background quads
                Hit-test cache -> store grapheme positions for click-to-position
```

---

## Phase 1: Declarative Edit Info (Lumina)

**Goal**: Add `TextEditInfo` types and propagate them through the rendering pipeline to the compositor.

### 1.1 New Types

**File:** `src/api/text_content.rs`

```rust
/// Editing decorations for a text view (caret, selection).
///
/// Declared by the widget; geometry computed by the compositor using
/// the shaped text buffer.
#[derive(Debug, Clone, PartialEq)]
pub struct TextEditInfo {
    /// Caret (insertion cursor) to render.
    pub caret: Option<CaretInfo>,
    /// Selection highlight range.
    pub selection: Option<SelectionInfo>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CaretInfo {
    /// Byte offset in the text string.
    pub byte_offset: usize,
    /// Caret color. Alpha channel controls visibility — animate it
    /// with a spring or eased signal for smooth fade-in/fade-out
    /// (e.g., Apple Spotlight-style pulse). No separate `visible`
    /// bool; `color.a = 0.0` means invisible.
    pub color: Color,
    /// Caret width in logical pixels (default: 2.0).
    pub width: f32,
    /// Corner radius. `0.0` = sharp rectangle, `width / 2.0` = capsule
    /// (stadium shape with fully rounded ends, like macOS Spotlight).
    pub corner_radius: f32,
    /// Extra logical pixels added above and below the line height.
    /// The caret's total height = line_height + 2 * height_padding.
    /// Use this to make the caret taller than the text glyphs
    /// (e.g., 2.0 for Spotlight-style overshoot).
    pub height_padding: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SelectionInfo {
    /// Selection anchor byte offset.
    pub anchor: usize,
    /// Selection active (cursor) byte offset.
    pub active: usize,
    /// Selection highlight background color.
    pub color: Color,
}
```

Add `pub edit_info: Option<TextEditInfo>` to `TextContent`, default `None`.

### 1.2 View Builder Method

**File:** `src/api/view.rs`

```rust
pub fn text_edit_info(mut self, info: TextEditInfo) -> Self { ... }
```

Sets `text_content.edit_info`. Requires `text_content` to already exist (i.e., `.text()` must be called first).

### 1.3 Propagation

The `edit_info` field passes through unchanged — no geometry computation until the compositor.

**`PositionedText`** (`src/layout/types.rs`): Add `pub edit_info: Option<TextEditInfo>`.

**`generate_positioned_text_recursive`** (`src/layout/view_tree_text.rs`): Copy `tc.edit_info.clone()` into the `PositionedText` being constructed.

**`QueuedText`** (`src/compositor/state.rs`): Add `pub edit_info: Option<TextEditInfo>`.

**`queue_positioned_text()`** (`src/compositor/compositor.rs`): Copy `item.edit_info.clone()` into the `QueuedText`.

**`src/lib.rs`**: Re-export `TextEditInfo`, `CaretInfo`, `SelectionInfo`.

---

## Phase 2: Compositor Rendering (Lumina)

**Goal**: Emit caret and selection quads using the shaped text buffer.

### 2.1 Caret Quad Emission

**File:** `src/compositor/render/text_helpers.rs`

In `accumulate_text_instances()`, after creating the buffer and generating text instances, check `text.edit_info`:

If `caret.color.a > 0.0` (alpha drives visibility — no boolean flag):
1. Call `text_renderer.get_cursor_pos(&buffer, caret.byte_offset)` — returns `(x, y, height)` in logical pixels relative to text origin
2. Compute final rect:
   - `x` = `text.position[0] + cursor_x`
   - `y` = `text.position[1] + cursor_y - caret.height_padding`
   - `w` = `caret.width`
   - `h` = `cursor_height + 2.0 * caret.height_padding`
3. Emit a **rounded rect SDF quad** (shape ID 0) — not a plain solid quad — with `corner_radius` applied uniformly to all four corners. This uses the existing instanced SDF pipeline; no new shader work. When `corner_radius = width / 2.0` the result is a capsule (stadium shape) matching macOS Spotlight.
4. Set quad `color = caret.color` (including alpha for fade animation)
5. Set `z_index = text.z_index + 0.001` so the caret renders on top of text
6. Apply the same `clip_bounds` as the text (for overflow clipping)

### 2.2 Selection Quad Emission

If `selection` is present:
1. Compute `start = min(anchor, active)`, `end = max(anchor, active)`
2. Call `text_renderer.get_selection_rects(&buffer, start, end)` — returns `Vec<(x, y, w, h)>` relative to text origin
3. Emit solid-color quads at offset positions with `z_index = text.z_index - 0.001` (renders behind text)
4. Apply same `clip_bounds`

### 2.3 Z-Index Layering

`SortedRenderData::from_items()` interleaves quads and text by z-index. The epsilon offsets ensure:
- Selection backgrounds (`z - 0.001`) render before the text batch
- Caret (`z + 0.001`) renders after the text batch
- No new render passes needed

---

## Phase 3: Hit-Test Cache (Lumina)

**Goal**: Enable click-to-position by caching grapheme boundary positions from the shaped buffer.

### 3.1 Cache Structure

**File:** `src/compositor/state.rs`

```rust
/// Cached grapheme positions for text hit testing.
#[derive(Debug, Clone)]
pub struct TextHitCache {
    /// Absolute screen position of text origin.
    pub text_origin: [f32; 2],
    /// Grapheme boundary x-positions (logical px, relative to text origin)
    /// paired with byte offsets. Sorted by x.
    pub grapheme_positions: Vec<(f32, usize)>,
}
```

Add `pub text_hit_caches: HashMap<String, TextHitCache>` to `CompositorState`, keyed by the View's stable key.

### 3.2 Cache Population

In the compositor text rendering path, when `edit_info` is present, walk the buffer's `layout_runs()` to extract grapheme boundary positions:

```rust
let mut positions = Vec::new();
for run in buffer.layout_runs() {
    for glyph in run.glyphs.iter() {
        positions.push((glyph.x / scale_factor, line_byte_offset + glyph.start));
    }
    if let Some(last) = run.glyphs.last() {
        positions.push(((last.x + last.w) / scale_factor, line_byte_offset + last.end));
    }
}
```

Clear the cache at frame start.

### 3.3 Public Hit-Test API

**File:** `src/backend/renderer.rs`

```rust
pub fn text_hit_test(&self, key: &str, window_x: f32, window_y: f32) -> Option<usize>
```

Looks up the `TextHitCache` by key, converts window coordinates to text-relative x, binary-searches `grapheme_positions` for the nearest byte index.

---

## Phase 4: Widget Integration (lumina-ui)

**Goal**: Rewrite `text_input.rs` to use the new primitives.

### 4.1 Thread-Local Hit-Test Cache

**File:** `lumina-ui/src/lib.rs`

Thread-local ambient (same pattern as `AMBIENT_TIMER`):

```rust
thread_local! {
    static TEXT_HIT_CACHE: RefCell<Option<HashMap<String, TextHitCache>>> = const { RefCell::new(None) };
}

pub fn set_text_hit_cache(cache: HashMap<String, TextHitCache>) { ... }
pub fn text_hit_test(key: &str, window_x: f32, window_y: f32) -> Option<usize> { ... }
```

**File:** `lumina-ui/src/app.rs`

Before event dispatch, clone the hit-test cache from the compositor and set the thread-local. The cache is small (one entry per focused text input) so cloning is cheap.

### 4.2 Replace Text Splitting

**File:** `lumina-ui/src/widgets/text_input.rs`

Replace lines 598-710 (text splitting + cursor/selection rendering). Instead of splitting text into segments and inserting cursor views:

```rust
let edit_info = if focused && !disabled {
    let sel = state.with_field_ref(|f| f.selection());
    let has_selection = sel.anchor != sel.active;
    // cursor_opacity is a spring-animated f32 (0.0..=1.0) that
    // produces the smooth fade-in/fade-out pulse. The widget drives
    // this with a repeating spring or eased signal — no boolean blink.
    let caret_color = td.cursor_color.with_alpha(cursor_opacity);
    Some(TextEditInfo {
        caret: Some(CaretInfo {
            byte_offset: cursor_pos,
            color: caret_color,
            width: td.cursor_width,
            corner_radius: td.cursor_width / 2.0, // capsule by default
            height_padding: 2.0,
        }),
        selection: if has_selection {
            Some(SelectionInfo {
                anchor: sel.anchor,
                active: sel.active,
                color: td.selection_color,
            })
        } else {
            None
        },
    })
} else {
    None
};

let children = vec![
    View::new()
        .key(format!("{}-text", key))
        .text(if show_placeholder { &placeholder } else { &display_text })
        .font_size(td.font_size)
        .font_family(&td.font_family)
        .text_edit_info(edit_info)
        .style(if show_placeholder {
            Style::new().text_color(td.placeholder_color).pointer_events(false)
        } else {
            text_style
        }),
];
```

~110 lines of text splitting collapses to ~25 lines of declarative specification.

### 4.3 Fix Click-to-Position

Replace the click handler (lines 877-884):

```rust
let text_key = format!("{}-text", key);
input_view = input_view.on_pointer_down({
    let state = state.clone();
    move |e: &PointerEvent| {
        if let Some(byte_idx) = crate::text_hit_test(&text_key, e.x, e.y) {
            state.with_field(|f| f.set_cursor(byte_idx));
        } else {
            let len = state.with_field_ref(|f| f.text().len());
            state.with_field(|f| f.set_cursor(len));
        }
        EventResult::Consume
    }
});
```

---

## Phase 5: Drag-to-Select (lumina-ui)

**Goal**: Click-and-drag to create a text selection using pointer capture and the hit-test cache from Phase 3.

### 5.1 Selection State

The text input widget already tracks selection via `anchor` and `active` byte offsets in its field state. Drag-to-select sets `anchor` on pointer-down and updates `active` on pointer-move.

### 5.2 Pointer Handlers

**File:** `lumina-ui/src/widgets/text_input.rs`

Replace the `on_pointer_down` handler from Phase 4.3 and add `on_pointer_move` / `on_pointer_up`:

```rust
let text_key = format!("{}-text", key);

// Pointer down: place anchor, capture pointer
input_view = input_view.on_pointer_down({
    let state = state.clone();
    let text_key = text_key.clone();
    move |e: &PointerEvent| {
        let byte_idx = crate::text_hit_test(&text_key, e.x, e.y)
            .unwrap_or_else(|| state.with_field_ref(|f| f.text().len()));

        if e.modifiers.shift {
            // Shift+click: extend existing selection
            state.with_field(|f| f.set_selection_active(byte_idx));
        } else {
            // Plain click: set anchor = active (collapsed selection)
            state.with_field(|f| f.set_cursor(byte_idx));
        }
        EventResult::ConsumeAndCapture
    }
});

// Pointer move while captured: extend selection
input_view = input_view.on_pointer_move({
    let state = state.clone();
    let text_key = text_key.clone();
    move |e: &PointerEvent| {
        if e.buttons_down & 1 != 0 {
            // Left button held — update active end of selection
            let byte_idx = crate::text_hit_test(&text_key, e.x, e.y)
                .unwrap_or_else(|| state.with_field_ref(|f| f.text().len()));
            state.with_field(|f| f.set_selection_active(byte_idx));
        }
        EventResult::Consume
    }
});

// Pointer up: release capture
input_view = input_view.on_pointer_up(|_| EventResult::Release);
```

This follows the same capture pattern used by `slider.rs`, `scroll_view.rs`, and `split_view.rs`.

### 5.3 Double-Click Word Selection

**File:** `lumina-ui/src/widgets/text_input.rs`

Use `PointerEvent::click_count` (already tracked by the event system) to select by word or line:

```rust
input_view = input_view.on_double_click({
    let state = state.clone();
    let text_key = text_key.clone();
    move |e: &PointerEvent| {
        if let Some(byte_idx) = crate::text_hit_test(&text_key, e.x, e.y) {
            let text = state.with_field_ref(|f| f.text().to_string());
            let (start, end) = word_boundary_at(&text, byte_idx);
            state.with_field(|f| {
                f.set_selection(start, end);
            });
        }
        EventResult::ConsumeAndCapture
    }
});
```

`word_boundary_at()` is a helper that walks backward/forward from a byte offset to find word boundaries (whitespace or punctuation). Triple-click (select line) can be added later by checking `click_count >= 3`.

---

## Files Modified

| File | Change |
|------|--------|
| `lumina/src/api/text_content.rs` | New `TextEditInfo`, `CaretInfo`, `SelectionInfo` types; new field on `TextContent` |
| `lumina/src/api/view.rs` | `text_edit_info()` builder method |
| `lumina/src/layout/types.rs` | `edit_info` field on `PositionedText` |
| `lumina/src/layout/view_tree_text.rs` | Propagate `edit_info` (~2 lines) |
| `lumina/src/compositor/state.rs` | `edit_info` on `QueuedText`; `TextHitCache` struct; cache on `CompositorState` |
| `lumina/src/compositor/render/text_helpers.rs` | Emit caret/selection quads after text shaping; populate hit-test cache |
| `lumina/src/compositor/compositor.rs` | Propagate `edit_info` in `queue_positioned_text()`; clear hit cache per frame |
| `lumina/src/backend/renderer.rs` | `text_hit_test()` public method |
| `lumina/src/lib.rs` | Re-export new types |
| `lumina-ui/src/lib.rs` | Thread-local text hit-test cache ambient |
| `lumina-ui/src/app.rs` | Set hit-test cache before event dispatch |
| `lumina-ui/src/widgets/text_input.rs` | Replace text splitting with `TextEditInfo`; click-to-position; drag-to-select; double-click word selection |

## Out of Scope (follow-up)

- **Horizontal auto-scroll**: When text is wider than the field and cursor moves offscreen. The infrastructure enables this (we know the cursor x-position from the compositor), but it's a separate concern.
- **IME preedit underline**: Can be added as an optional field on `TextEditInfo` later (`preedit_range: Option<(usize, usize)>`).
- **Triple-click select line**: `click_count >= 3` selects the full line. Same infrastructure as double-click word selection, just different boundary logic.

## Verification

1. `cargo check` in both `<workspace>/lumina` and `<workspace>/lumina-ui`
2. `cargo test` in both repos
3. Launch `form_demo` or `widgets_demo` via MCP, type text, verify:
   - Cursor doesn't displace text when blinking
   - Arrow keys move cursor without shifting text
   - Clicking in text places cursor at correct position
   - Selection highlight renders correctly behind text
   - Click-and-drag creates a selection from anchor to pointer position
   - Selection updates live as pointer moves (while button held)
   - Releasing button ends selection without losing it
   - Shift+click extends existing selection
   - Double-click selects the word under the pointer
4. Golden image tests — update baselines for text_input if needed
