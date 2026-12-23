# Text Edit Rendering Plan

> **Status:** COMPLETE (`TextEditInfo`, `CaretInfo`, `SelectionInfo`, compositor caret/selection quad emission, and text hit-test caching landed in `lumina` and are consumed by `lumina-ui`).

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
    /// (e.g., search-bar caret pulse). No separate `visible`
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
    /// (e.g., 2.0 for caret-pulse overshoot).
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

## Phase 4: Text Edit Interaction (Lumina)

**Goal**: Provide a reusable interaction state machine that maps pointer gestures to selection state updates. Any framework built on lumina gets text selection behavior without reimplementing it.

### 4.1 `TextEditInteraction`

**File:** `src/api/text_edit.rs`

The interaction primitive is framework-agnostic. It takes byte offsets (already resolved via hit-test) and manages anchor/active state. The widget toolkit resolves coordinates to byte offsets using the hit-test cache, then delegates to this.

```rust
/// Maps pointer gestures to text selection state.
///
/// Framework-agnostic — any widget system built on lumina uses this
/// instead of reimplementing click-to-place, drag-to-extend, shift-click,
/// and double-click word selection.
#[derive(Debug, Clone, Default)]
pub struct TextEditInteraction {
    /// Whether a drag selection is in progress (pointer captured).
    dragging: bool,
    /// Selection anchor byte offset.
    anchor: usize,
    /// Selection active (cursor) byte offset.
    active: usize,
}

impl TextEditInteraction {
    pub fn new() -> Self { Self::default() }

    /// Pointer down at a resolved byte offset.
    ///
    /// - Plain click: collapses selection (anchor = active = offset).
    /// - Shift-click: extends selection (moves active to offset, anchor unchanged).
    ///
    /// Returns `true` if the caller should capture the pointer.
    pub fn pointer_down(&mut self, byte_offset: usize, shift: bool) -> bool {
        self.dragging = true;
        if shift {
            self.active = byte_offset;
        } else {
            self.anchor = byte_offset;
            self.active = byte_offset;
        }
        true
    }

    /// Pointer moved while dragging. Updates the active end of the selection.
    pub fn pointer_move(&mut self, byte_offset: usize) {
        if self.dragging {
            self.active = byte_offset;
        }
    }

    /// Pointer released. Ends the drag but preserves the selection.
    pub fn pointer_up(&mut self) {
        self.dragging = false;
    }

    /// Double-click: select the word containing `byte_offset`.
    pub fn double_click(&mut self, text: &str, byte_offset: usize) {
        let (start, end) = word_boundary_at(text, byte_offset);
        self.anchor = start;
        self.active = end;
        self.dragging = true; // allow drag-extend from word selection
    }

    /// Triple-click: select the entire line containing `byte_offset`.
    pub fn triple_click(&mut self, text: &str, byte_offset: usize) {
        let (start, end) = line_boundary_at(text, byte_offset);
        self.anchor = start;
        self.active = end;
        self.dragging = true;
    }

    /// Set cursor to a specific position (e.g., from arrow key navigation).
    pub fn set_cursor(&mut self, byte_offset: usize) {
        self.anchor = byte_offset;
        self.active = byte_offset;
        self.dragging = false;
    }

    /// Set selection range explicitly (e.g., Ctrl+A select-all).
    pub fn set_selection(&mut self, anchor: usize, active: usize) {
        self.anchor = anchor;
        self.active = active;
        self.dragging = false;
    }

    pub fn anchor(&self) -> usize { self.anchor }
    pub fn active(&self) -> usize { self.active }
    pub fn is_dragging(&self) -> bool { self.dragging }
    pub fn has_selection(&self) -> bool { self.anchor != self.active }

    /// Ordered selection range: `(start, end)` where `start <= end`.
    pub fn selection_range(&self) -> (usize, usize) {
        let lo = self.anchor.min(self.active);
        let hi = self.anchor.max(self.active);
        (lo, hi)
    }
}
```

### 4.2 Word and Line Boundary Helpers

**File:** `src/api/text_edit.rs`

Pure functions — no shaping or font data needed, just Unicode-aware boundary detection.

```rust
/// Find the word boundaries around `byte_offset`.
///
/// A "word" is a contiguous run of alphanumeric/underscore characters,
/// or a contiguous run of non-whitespace punctuation. Whitespace is
/// its own boundary class.
///
/// Returns `(start, end)` byte offsets. Both are clamped to valid
/// char boundaries in `text`.
pub fn word_boundary_at(text: &str, byte_offset: usize) -> (usize, usize) { ... }

/// Find the line boundaries around `byte_offset`.
///
/// Returns `(start, end)` where `start` is the byte after the
/// preceding newline (or 0) and `end` is the byte of the next
/// newline (or `text.len()`).
pub fn line_boundary_at(text: &str, byte_offset: usize) -> (usize, usize) { ... }
```

### 4.3 Re-exports

**File:** `src/lib.rs`

Re-export `TextEditInteraction`, `word_boundary_at`, `line_boundary_at` alongside the Phase 1 types.

---

## Phase 5: Widget Integration (lumina-ui)

**Goal**: Rewrite `text_input.rs` to use the new lumina primitives. The widget handles event wiring and hit-test resolution; all selection logic delegates to `TextEditInteraction`.

### 5.1 Thread-Local Hit-Test Cache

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

### 5.2 Replace Text Splitting

**File:** `lumina-ui/src/widgets/text_input.rs`

Replace lines 598-710 (text splitting + cursor/selection rendering). Instead of splitting text into segments and inserting cursor views:

```rust
let edit_info = if focused && !disabled {
    let interaction = state.with_field_ref(|f| f.interaction());
    // cursor_opacity is a spring-animated f32 (0.0..=1.0) that
    // produces the smooth fade-in/fade-out pulse. The widget drives
    // this with a repeating spring or eased signal — no boolean blink.
    let caret_color = td.cursor_color.with_alpha(cursor_opacity);
    Some(TextEditInfo {
        caret: Some(CaretInfo {
            byte_offset: interaction.active(),
            color: caret_color,
            width: td.cursor_width,
            corner_radius: td.cursor_width / 2.0, // capsule by default
            height_padding: 2.0,
        }),
        selection: if interaction.has_selection() {
            let (start, end) = interaction.selection_range();
            Some(SelectionInfo {
                anchor: start,
                active: end,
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

### 5.3 Pointer Event Wiring

**File:** `lumina-ui/src/widgets/text_input.rs`

The widget resolves coordinates to byte offsets, then delegates to `TextEditInteraction`. All selection logic lives in lumina — the widget is pure wiring.

```rust
let text_key = format!("{}-text", key);

// Resolve pointer position to byte offset (shared helper)
fn resolve_offset(text_key: &str, e: &PointerEvent, fallback_len: usize) -> usize {
    crate::text_hit_test(text_key, e.x, e.y).unwrap_or(fallback_len)
}

// Pointer down: delegate to TextEditInteraction
input_view = input_view.on_pointer_down({
    let state = state.clone();
    let text_key = text_key.clone();
    move |e: &PointerEvent| {
        let len = state.with_field_ref(|f| f.text().len());
        let byte_idx = resolve_offset(&text_key, e, len);

        state.with_interaction(|i| {
            if e.click_count >= 3 {
                let text = state.with_field_ref(|f| f.text().to_string());
                i.triple_click(&text, byte_idx);
            } else if e.click_count == 2 {
                let text = state.with_field_ref(|f| f.text().to_string());
                i.double_click(&text, byte_idx);
            } else {
                i.pointer_down(byte_idx, e.modifiers.shift);
            }
        });
        EventResult::ConsumeAndCapture
    }
});

// Pointer move: delegate to TextEditInteraction
input_view = input_view.on_pointer_move({
    let state = state.clone();
    let text_key = text_key.clone();
    move |e: &PointerEvent| {
        if e.buttons_down & 1 != 0 {
            let len = state.with_field_ref(|f| f.text().len());
            let byte_idx = resolve_offset(&text_key, e, len);
            state.with_interaction(|i| i.pointer_move(byte_idx));
        }
        EventResult::Consume
    }
});

// Pointer up: delegate to TextEditInteraction
input_view = input_view.on_pointer_up({
    let state = state.clone();
    move |_| {
        state.with_interaction(|i| i.pointer_up());
        EventResult::Release
    }
});
```

This follows the same capture pattern used by `slider.rs`, `scroll_view.rs`, and `split_view.rs`.

---

## Files Modified

| File | Change |
|------|--------|
| `lumina/src/api/text_content.rs` | New `TextEditInfo`, `CaretInfo`, `SelectionInfo` types; new field on `TextContent` |
| `lumina/src/api/text_edit.rs` | **New file.** `TextEditInteraction` state machine; `word_boundary_at`, `line_boundary_at` helpers |
| `lumina/src/api/view.rs` | `text_edit_info()` builder method |
| `lumina/src/layout/types.rs` | `edit_info` field on `PositionedText` |
| `lumina/src/layout/view_tree_text.rs` | Propagate `edit_info` (~2 lines) |
| `lumina/src/compositor/state.rs` | `edit_info` on `QueuedText`; `TextHitCache` struct; cache on `CompositorState` |
| `lumina/src/compositor/render/text_helpers.rs` | Emit caret/selection quads after text shaping; populate hit-test cache |
| `lumina/src/compositor/compositor.rs` | Propagate `edit_info` in `queue_positioned_text()`; clear hit cache per frame |
| `lumina/src/backend/renderer.rs` | `text_hit_test()` public method |
| `lumina/src/lib.rs` | Re-export `TextEditInfo`, `CaretInfo`, `SelectionInfo`, `TextEditInteraction`, `word_boundary_at`, `line_boundary_at` |
| `lumina-ui/src/lib.rs` | Thread-local text hit-test cache ambient |
| `lumina-ui/src/app.rs` | Set hit-test cache before event dispatch |
| `lumina-ui/src/widgets/text_input.rs` | Replace text splitting with `TextEditInfo`; pointer event wiring delegates to `TextEditInteraction` |

## Out of Scope (follow-up)

- **Horizontal auto-scroll**: When text is wider than the field and cursor moves offscreen. The infrastructure enables this (we know the cursor x-position from the compositor), but it's a separate concern.
- **IME preedit underline**: Can be added as an optional field on `TextEditInfo` later (`preedit_range: Option<(usize, usize)>`).

## Verification

1. `cargo check` in both `<workspace>/lumina` and `<workspace>/lumina-ui`
2. `cargo test` in both repos — including unit tests for `word_boundary_at`, `line_boundary_at`, and `TextEditInteraction` state transitions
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
   - Triple-click selects the line under the pointer
4. Golden image tests — update baselines for text_input if needed
