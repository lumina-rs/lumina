# Visual Inspector Redesign

> **Status:** COMPLETE — Tier 1 (`lumina::tools::Inspector` in `src/tools/inspector.rs`) and Tier 2 (`lumina_ui::tools::InspectorPanel` in `lumina-ui/src/tools/inspector_panel.rs`) landed on `main`.
>
> **Scope:** Two-tier inspector — a genuinely useful core inspector in `lumina` for compositor users, extended by a rich panel in `lumina-ui` for framework users.
>
> **Principle:** Lumina is the shared foundation. Game engines, OS shells, and custom frameworks use lumina directly — they don't get lumina-ui widgets. The core inspector must be a real tool, not a stub.

---

## Problem

The current inspector (`src/tools/inspector.rs`) is a proof-of-concept:

- **One element at a time** — hover to inspect, no tree navigation
- **Minimal data** — position, size, padding, margin. No style, no text, no a11y, no render info
- **Broken borders** — `outline_quad` ignores its `_border` parameter; "outlines" are filled quads
- **Fixed layout** — info panel always top-right, no scrolling, no resizing, no collapsing
- **No GPU debug integration** — `DebugOverlayMode` exists separately with no UI to control it
- **No compositor stats** — quad count, draw calls, frame time are invisible
- **No animation/signal visibility** — can't see spring state or reactive dependencies

This makes it nearly useless for real debugging. Developers resort to `tracing::info!` and guesswork.

---

## Design: Two Tiers

```
┌─────────────────────────────────────────────────────┐
│  Tier 2: lumina-ui InspectorPanel                   │
│  Interactive tree_view, tabs, search, live editing,  │
│  color picker, scroll views                          │
│  (extends Tier 1, does not replace it)               │
└────────────────────────┬────────────────────────────┘
                         │ uses
┌────────────────────────▼────────────────────────────┐
│  Tier 1: lumina core Inspector                       │
│  Canvas overlay, box model, property groups,         │
│  GPU debug modes, compositor stats, keyboard nav     │
│  (fully functional standalone)                       │
└─────────────────────────────────────────────────────┘
```

### Tier 1 — Core Inspector (lumina)

For: game engine integrators, OS shell developers, anyone using the compositor directly.

| Feature | Description |
|---------|-------------|
| Canvas overlay | Bounds/padding/margin highlighting with working borders |
| Measurement guides | Dotted lines to viewport edges with pixel distances |
| Element tooltip | Floating label near hovered element: type + dimensions |
| Box model diagram | Nested rectangles (margin → padding → content) with dimension labels |
| Property groups | Collapsible sections showing layout, appearance, and render data |
| GPU debug modes | Z-index heatmap, wireframe, layer view, material view — toggled via keys |
| Compositor stats | Quad count, draw calls, buffer usage, frame time |
| Keyboard navigation | Arrow keys to cycle elements, number keys for debug modes |

All rendered with raw `Quad` + `PositionedText` — no widget dependencies.

### Tier 2 — Inspector Panel (lumina-ui)

For: application developers using the lumina-ui widget framework.

| Feature | Description |
|---------|-------------|
| Element tree | Full hierarchy with expand/collapse, bidirectional hover linking |
| Search bar | Filter by label, role, or ViewId |
| Tabbed properties | Layout / Style / State tabs with scroll views |
| Live editing | Double-click values to edit, color picker for colors, sliders for numerics |
| Dockable panel | Right-docked by default, resizable, collapsible to badge |

Built as a self-contained `ViewTree` overlay using lumina-ui widgets.

---

## Tier 1: Core Inspector

### Step 1: Fix Border Rendering and Element Highlights

**Problem:** `outline_quad` ignores its border parameter. Canvas highlights are crude filled quads.

**Changes:**

```rust
// Current (broken):
fn outline_quad(&self, x: f32, y: f32, w: f32, h: f32, fill: [f32; 4], _border: [f32; 4]) -> Quad {
    Quad::new().at(x, y).size(w, h).background(Color::from_linear_rgba(...))
}

// Fixed — use actual border:
fn outline_quad(&self, x: f32, y: f32, w: f32, h: f32, fill: [f32; 4], border: [f32; 4]) -> Quad {
    let border_color = Color::from_linear_rgba(border[0], border[1], border[2], border[3]);
    let border_width = self.config.border_width;
    Quad::new()
        .at(x, y)
        .size(w, h)
        .background(Color::from_linear_rgba(fill[0], fill[1], fill[2], fill[3]))
        .border_top(border_width, border_color)
        .border_right(border_width, border_color)
        .border_bottom(border_width, border_color)
        .border_left(border_width, border_color)
        .corner_radii([2.0; 4])
        .layer(RenderLayer::Overlay)
}
```

**Also add:**
- Element tooltip quad + text positioned near hovered element (not in panel)
- Parent container dashed outline when inspecting a child

**Files:** `src/tools/inspector.rs`

---

### Step 2: Expose Full Style Data via InspectorData

**Problem:** `InspectorData` only has bounds, padding, margin. The `Style` struct has 40+ fields.

**Design decision:** Don't clone the entire `Style` into `InspectorData`. Instead, add a method to ViewTree that returns a reference to the View's style, and let the inspector read what it needs when rendering.

**Changes:**

Add to `ViewTree`:
```rust
/// Returns the style for a view.
pub fn get_style(&self, view_id: ViewId) -> Option<&Style> {
    let entry = self.entries.get(view_id.0)?;
    Some(&entry.view.style())
}
```

Extend `InspectorData` with the fields that matter for display:
```rust
pub struct InspectorData {
    // ... existing fields ...

    /// Background color (if non-transparent)
    pub background: Option<Color>,
    /// Corner radii (if non-zero)
    pub corner_radii: Option<[f32; 4]>,
    /// Z-index (if non-zero)
    pub z_index: Option<f32>,
    /// Flex direction
    pub flex_direction: FlexDirection,
    /// Justify content
    pub justify_content: JustifyContent,
    /// Align items
    pub align_items: AlignItems,
    /// Gap (if non-zero)
    pub gap: Option<f32>,
    /// Opacity (if not 1.0)
    pub opacity: Option<f32>,
    /// Overflow mode
    pub overflow: Overflow,
    /// Position type
    pub position: Position,
    /// Shape type
    pub shape_name: String,
    /// Render layer
    pub render_layer: Option<String>,
    /// Material ID (if non-zero)
    pub material_id: Option<u32>,
    /// Text properties (if element has text)
    pub text_info: Option<TextInspectorData>,
    /// Accessibility attributes
    pub a11y: Option<A11yInspectorData>,
}

pub struct TextInspectorData {
    pub content: String,
    pub font_size: f32,
    pub color: Color,
    pub font_family: Option<String>,
    pub font_weight: Option<String>,
    pub line_height: Option<f32>,
    pub letter_spacing: f32,
}

pub struct A11yInspectorData {
    pub role: String,
    pub label: Option<String>,
    pub value: Option<String>,
    pub disabled: bool,
    pub expanded: Option<bool>,
    pub selected: Option<bool>,
    pub checked: Option<bool>,
}
```

**Files:** `src/tools/inspector.rs`, `src/layout/view_tree.rs`

---

### Step 3: Collapsible Property Groups

**Problem:** The info panel is a flat list of label/value pairs. With 20+ properties, it becomes a wall of text.

**Design:** Track expand/collapse state per group. Render group headers as clickable rows. Use a simple state map — no widget framework needed.

```rust
pub struct Inspector {
    // ... existing fields ...
    /// Which property groups are expanded
    expanded_groups: HashMap<&'static str, bool>,
}
```

**Groups:**

| Group | Default | Contents |
|-------|---------|----------|
| Dimensions | expanded | width, height, position, insets |
| Spacing | expanded | padding, margin, gap |
| Flex Layout | collapsed | direction, justify, align, grow, shrink |
| Appearance | expanded | background, corner_radii, opacity, shape |
| Borders | collapsed | border-top/right/bottom/left |
| Shadow | collapsed | softness, color, offset |
| Transform | collapsed | z-index, rotation, skew, translation, scale |
| Gradient | collapsed | type, colors, angle |
| Texture | collapsed | id, mix, scale, template |
| Text | collapsed | font-size, color, family, weight |
| Accessibility | collapsed | role, label, value, states |

**Rendering:** Group header is a row with `▼`/`▶` indicator + group name. Click to toggle. Children are only rendered when expanded. All done with raw quads + positioned text.

**Interaction:** The info panel needs its own hit testing for group header clicks. Add `Inspector::handle_panel_click(x, y) -> bool` that checks if the click is within any group header bounds.

**Files:** `src/tools/inspector.rs`

---

### Step 4: Box Model Diagram

**Problem:** Padding and margin are shown as text numbers. Hard to visualize spatial relationships.

**Design:** Render the classic Chrome-style nested box diagram at the top of the info panel.

```
┌───────── margin ─────────┐
│  8         0          8  │   ← margin values at each edge
│   ┌───── padding ─────┐  │
│   │  16       0    16 │  │   ← padding values at each edge
│   │   ┌─ content ──┐  │  │
│   │   │  200 × 50  │  │  │   ← content dimensions
│   │   └────────────┘  │  │
│   └───────────────────┘  │
└──────────────────────────┘
```

**Rendering:** Three nested rounded rectangles with different fill colors:
- Outer (margin): `rgba(245, 165, 65, 0.15)` — amber
- Middle (padding): `rgba(100, 200, 120, 0.15)` — green
- Inner (content): `rgba(80, 140, 255, 0.15)` — blue

Dimension labels positioned at each edge center. Content dimensions centered in the innermost box.

**Size:** Fixed width matching the info panel (~260px). Height proportional to the aspect ratio of the actual element, with a minimum of 80px and maximum of 140px.

**Files:** `src/tools/inspector.rs` (new `render_box_model` method)

---

### Step 5: Measurement Guides

**Problem:** When inspecting an element, there's no spatial context — you can't see distances to edges or siblings.

**Design:** When an element is selected, render:

1. **Edge distance lines** — thin dotted lines from element edges to the nearest parent/viewport edges, with pixel distance labels
2. **Sibling spacing** — if the selected element has adjacent siblings, show the gap between them

```
        ← 120px →
   ┌──────────────────┐
   │                  │ ↑
   │   ┌──────────┐   │ 40px
   │   │ selected │   │ ↓
   │   └──────────┘   │
   │                  │
   └──────────────────┘
```

**Implementation:** Calculate distances from element bounds to parent bounds. Render as thin quads (1px wide, configurable color) with small text labels at midpoints. Use `StrokePattern::Dashed` for the line quads if available, otherwise solid with low opacity.

**Files:** `src/tools/inspector.rs` (new `render_measurement_guides` method)

---

### Step 6: GPU Debug Mode Integration

**Problem:** `DebugOverlayMode` is controlled separately from the inspector via API calls. No keyboard shortcuts, no visual indication of active mode.

**Design:** Add debug mode cycling to the inspector. Display active mode in the badge area.

```rust
impl Inspector {
    /// Cycles through GPU debug overlay modes.
    /// Returns the new mode to apply to the compositor.
    pub fn cycle_debug_mode(&mut self) -> DebugOverlayMode { ... }

    /// Sets a specific debug mode. Returns the mode to apply.
    pub fn set_debug_mode(&mut self, mode: DebugOverlayMode) -> DebugOverlayMode { ... }

    /// Returns the current debug mode.
    pub fn debug_mode(&self) -> DebugOverlayMode { ... }
}
```

**Keyboard shortcuts (when inspector is active):**
- `1` — Z-Index Heatmap
- `2` — Render Layer View
- `3` — Material ID View
- `4` — Wireframe
- `0` — None (normal rendering)

**Badge display:** When a debug mode is active, the badge shows `"INSPECTOR · WIREFRAME"` (or whichever mode).

**Files:** `src/tools/inspector.rs`, update `handle_key`

---

### Step 7: Compositor Stats

**Problem:** No way to see performance-relevant GPU state during development.

**Design:** Add a stats readout to the inspector overlay, shown below the badge.

```rust
/// Runtime compositor statistics for the current frame.
pub struct CompositorStats {
    /// Number of quad instances submitted
    pub quad_count: u32,
    /// Number of draw calls issued
    pub draw_call_count: u32,
    /// Number of texture bind group switches
    pub texture_switches: u32,
    /// Total instance buffer bytes written
    pub buffer_bytes: u32,
    /// Frame render time (last frame, microseconds)
    pub frame_time_us: u64,
}
```

**Display format (compact, below badge):**
```
236 quads · 4 draws · 1.2ms
```

The compositor populates this struct each frame. The inspector reads it and renders a single text line.

**Files:** `src/compositor/mod.rs` (add stats tracking), `src/tools/inspector.rs` (render stats)

---

### Step 8: Info Panel Scrolling and Sizing

**Problem:** With many property groups, the info panel can exceed the viewport height. Currently it just clips.

**Design:** Track scroll offset within the info panel. Render a scroll indicator when content overflows.

```rust
pub struct Inspector {
    // ... existing fields ...
    /// Vertical scroll offset for the info panel
    panel_scroll_y: f32,
    /// Total content height of the info panel (computed during render)
    panel_content_height: f32,
}
```

**Interaction:**
- Mouse wheel over the panel area adjusts `panel_scroll_y`
- A thin scroll track (4px wide, right edge of panel) shows position
- Content is clipped using the existing `clip_bounds` mechanism

**Also:** Dynamic panel height — the panel grows from the top to fit content, up to `viewport_height - 40px`. No fixed 260px height.

**Files:** `src/tools/inspector.rs`

---

### Step 9: Element Navigation Without Tree View

**Problem:** Without a tree widget, core users can only inspect elements by hovering. Need keyboard traversal.

**Design:** Add tree navigation via keyboard when inspector is active.

```rust
impl Inspector {
    /// Navigate to the parent of the currently selected element.
    pub fn select_parent(&mut self, view_tree: &ViewTree) { ... }

    /// Navigate to the first child of the currently selected element.
    pub fn select_first_child(&mut self, view_tree: &ViewTree) { ... }

    /// Navigate to the next sibling.
    pub fn select_next_sibling(&mut self, view_tree: &ViewTree) { ... }

    /// Navigate to the previous sibling.
    pub fn select_prev_sibling(&mut self, view_tree: &ViewTree) { ... }
}
```

**Key bindings (when inspector active and element selected):**
- `↑` / `↓` — Previous/next sibling
- `←` — Parent
- `→` — First child
- `Escape` — Deselect

This gives full tree traversal without any tree view widget.

**Files:** `src/tools/inspector.rs`

---

### Step 10: Visual Polish

**Updated color palette:**

| Element | Color | RGBA |
|---------|-------|------|
| Panel background | Near-black blue | `(12, 12, 18, 0.92)` |
| Section header bg | Slightly lighter | `(20, 20, 30, 1.0)` |
| Text primary | Warm white | `(220, 225, 230, 1.0)` |
| Text secondary | Muted blue-grey | `(130, 140, 155, 1.0)` |
| Accent / selected | Soft blue | `(80, 140, 255, 1.0)` |
| Hover highlight fill | Accent 15% | `(80, 140, 255, 0.15)` |
| Hover highlight border | Accent 100% | `(80, 140, 255, 1.0)` |
| Margin indicator | Warm amber | `(245, 165, 65, 0.25)` |
| Padding indicator | Soft green | `(100, 200, 120, 0.25)` |
| Content indicator | Blue | `(80, 140, 255, 0.2)` |
| Badge background | Deep purple | `(90, 50, 160, 0.9)` |
| Group header text | Uppercase muted | `(160, 165, 175, 1.0)` |
| Value text (numbers) | Monospace tint | `(180, 210, 255, 1.0)` |

**Typography:**
- Section headers: 11px, uppercase, 0.5px letter-spacing
- Property labels: 12px, secondary color
- Property values: 12px, slightly brighter
- Badge: 11px, bold, white

**Panel border:** 1px `rgba(255, 255, 255, 0.1)` on left edge. Rounded corners `[8, 0, 0, 8]` on left side (where it meets content).

**Files:** `src/tools/inspector.rs` (update `InspectorConfig` defaults)

---

## Tier 2: lumina-ui Inspector Panel

> Tier 2 depends on Tier 1 being complete. It wraps and extends the core inspector, it doesn't replace it.

### Step 11: Inspector Overlay ViewTree Architecture

**Problem:** To use lumina-ui widgets (tree_view, tabs, scroll_view), the inspector needs its own ViewTree with its own event dispatch, rendered as an overlay.

**Design:** `InspectorPanel` is a lumina-ui widget that:
1. Owns a `ViewTree` containing the inspector UI (tree, tabs, properties)
2. Reads the application's `ViewTree` for inspection data
3. Renders its ViewTree at `RenderLayer::Overlay`
4. Intercepts input events when the cursor is over the panel

```rust
// lumina-ui/src/tools/inspector_panel.rs

pub struct InspectorPanel {
    /// The core inspector (tier 1)
    inspector: lumina::tools::Inspector,
    /// The panel's own view tree
    panel_tree: ViewTree,
    /// Panel width (resizable)
    width: f32,
    /// Whether the panel is docked or floating
    docked: bool,
    /// Panel visibility
    visible: bool,
}

impl InspectorPanel {
    /// Creates a new inspector panel.
    pub fn new() -> Self { ... }

    /// Updates the panel, rebuilding UI from current app state.
    pub fn update(&mut self, app_tree: &ViewTree, text_measurer: &mut impl TextMeasurer) { ... }

    /// Handles input events. Returns true if consumed.
    pub fn handle_event(&mut self, event: &Event) -> bool { ... }

    /// Renders the panel overlay.
    pub fn render(&self) -> InspectorOverlay { ... }
}
```

**Files:** `lumina-ui/src/tools/inspector_panel.rs`, `lumina-ui/src/tools/mod.rs`

---

### Step 12: Interactive Element Tree

**Problem:** Core inspector navigates by keyboard arrows (Step 9). lumina-ui should have a proper tree view.

**Design:** Adapt `tree_view` widget to display ViewTree hierarchy.

```rust
/// Converts a ViewTree into TreeView data for the inspector.
fn view_tree_to_tree_data(app_tree: &ViewTree) -> TreeData {
    // Walk the ViewTree, creating TreeNode for each View:
    // - label: display_label (role + a11y label or inferred)
    // - icon: shape indicator (rect, ellipse, text, image)
    // - expanded: default true for first 2 levels
    // - on_hover: highlight corresponding element on canvas
    // - on_select: select element and populate property panel
}
```

**Bidirectional linking:**
- Hover tree node → `inspector.set_hover_from_tree(view_id)` → canvas highlight
- Hover canvas element → tree scrolls to and highlights the corresponding node
- Select in either → both update

**Files:** `lumina-ui/src/tools/element_tree.rs`

---

### Step 13: Tabbed Property Panel

**Design:** Three tabs using lumina-ui `tabs` widget:

**Layout tab:**
- Box model diagram (reused from Tier 1 Step 4, but rendered as a widget)
- Dimension properties (width, height, min/max)
- Flex properties (direction, justify, align, grow, shrink)
- Spacing (padding, margin, gap)

**Style tab:**
- Appearance (background with color swatch, corner_radii, opacity, shape)
- Borders (per-edge width + color)
- Shadow (softness, color, offset)
- Transform (z-index, rotation, skew, translation)
- Gradient (type, colors, angle)
- Texture (id, mix, scale)

**State tab:**
- Accessibility attributes
- Active animations (spring target, velocity, settled state)
- Signal bindings (signal name, current value)
- Event listeners (which events have handlers)

Each group is a collapsible section. Properties are rendered as label/value rows. Values are **editable**: double-click to open inline text input, click color swatch to open color picker, drag numeric values to scrub.

**Files:** `lumina-ui/src/tools/property_panel.rs`

---

### Step 14: Search and Filter

**Design:** Text input at the top of the panel. Filters the element tree in real time.

**Search targets:**
- Display label (e.g., "Button", "Header")
- Accessibility role (e.g., "TextField")
- ViewId number
- Style properties (e.g., "background:red", "z-index:5")

**Behavior:**
- Non-matching tree nodes are hidden
- Matching nodes and their ancestors remain visible (to preserve tree context)
- First match is auto-selected
- `Enter` cycles through matches
- `Escape` clears search

**Files:** `lumina-ui/src/tools/search.rs`

---

### Step 15: Live Editing

**Design:** When a property value is edited in the panel, the change is applied to the app's ViewTree immediately.

**Mechanism:**
```rust
impl InspectorPanel {
    /// Applies a property edit to the application ViewTree.
    /// Returns a StylePatch that can be applied or reverted.
    pub fn apply_edit(&self, view_id: ViewId, property: &str, value: &str) -> StylePatch { ... }

    /// Reverts the last edit.
    pub fn revert_last_edit(&mut self, app_tree: &mut ViewTree) { ... }
}
```

**Supported edit types:**
- Numeric fields (dimensions, padding, margin, opacity, z-index) — direct text edit or drag-to-scrub
- Colors — click swatch to open color_picker widget
- Enums (flex_direction, justify_content, etc.) — dropdown select
- Booleans (backdrop, pointer_events) — toggle switch

**Safety:** Edits are non-destructive. `Escape` reverts. The panel tracks edit history for undo.

**Files:** `lumina-ui/src/tools/live_edit.rs`

---

### Step 16: Panel Docking and Resize

**Design:**
- Default: right-docked, 280px wide
- Drag left edge to resize (min 220px, max 50% viewport)
- Drag title bar to undock into floating mode
- Double-click title bar to re-dock
- `F12` toggles visibility
- When docked, app viewport shrinks by panel width (no overlap)
- When floating, panel has full opacity background and drop shadow

**Files:** `lumina-ui/src/tools/inspector_panel.rs`

---

## Keyboard Shortcuts (Complete)

| Key | Context | Action |
|-----|---------|--------|
| F12 | Global | Toggle inspector |
| Escape | Inspector active | Deselect element / close inspector |
| ↑ / ↓ | Element selected | Previous/next sibling |
| ← | Element selected | Select parent |
| → | Element selected | Select first child |
| 0 | Inspector active | Normal rendering |
| 1 | Inspector active | Z-Index Heatmap |
| 2 | Inspector active | Render Layer View |
| 3 | Inspector active | Material ID View |
| 4 | Inspector active | Wireframe |
| Ctrl+Shift+C | Inspector active | Enter pick mode |
| H | Inspector active | Toggle element highlights |
| Ctrl+F | Inspector panel (Tier 2) | Focus search bar |

---

## Visual Design

### Color Palette

All colors in linear RGBA. The palette uses a near-black blue-tinted base with warm accent colors for spatial indicators and a cool blue for selection/interaction.

```rust
pub struct InspectorTheme {
    // Panel
    pub panel_bg: Color,           // (12, 12, 18, 0.92)
    pub panel_border: Color,       // (255, 255, 255, 0.10)
    pub section_header_bg: Color,  // (20, 20, 30, 1.0)

    // Text
    pub text_primary: Color,       // (220, 225, 230, 1.0)
    pub text_secondary: Color,     // (130, 140, 155, 1.0)
    pub text_value: Color,         // (180, 210, 255, 1.0)

    // Accent
    pub accent: Color,             // (80, 140, 255, 1.0)
    pub accent_hover: Color,       // (80, 140, 255, 0.15)

    // Spatial indicators
    pub margin_fill: Color,        // (245, 165, 65, 0.25)
    pub padding_fill: Color,       // (100, 200, 120, 0.25)
    pub content_fill: Color,       // (80, 140, 255, 0.20)

    // Badge
    pub badge_bg: Color,           // (90, 50, 160, 0.90)

    // Measurement guides
    pub guide_line: Color,         // (255, 255, 255, 0.3)
    pub guide_label_bg: Color,     // (0, 0, 0, 0.7)
}
```

### Typography

- Section headers: 11px, uppercase, 0.5px letter-spacing, `text_secondary`
- Property labels: 12px, `text_secondary`
- Property values: 12px, `text_value`
- Element tooltip: 12px, `text_primary` on `guide_label_bg`
- Badge: 11px bold, white on `badge_bg`
- Tree nodes (Tier 2): 13px, 20px line height, `text_primary`

---

## Implementation Order

### Phase A: Core Foundation (Tier 1, Steps 1-5)

| Step | Description | Depends On |
|------|-------------|------------|
| 1 | Fix borders + element highlights | — |
| 2 | Expose full style data | — |
| 3 | Collapsible property groups | 2 |
| 4 | Box model diagram | 2 |
| 5 | Measurement guides | 1 |

Steps 1 and 2 are independent; do them in parallel. Steps 3-5 depend on 2 being done.

### Phase B: Core Interaction (Tier 1, Steps 6-9)

| Step | Description | Depends On |
|------|-------------|------------|
| 6 | GPU debug mode integration | — |
| 7 | Compositor stats | — |
| 8 | Panel scrolling and sizing | 3 |
| 9 | Element navigation (keyboard) | 2 |

Steps 6 and 7 are independent of Phase A. Steps 8-9 need Phase A.

### Phase C: Core Polish (Tier 1, Step 10)

| Step | Description | Depends On |
|------|-------------|------------|
| 10 | Visual polish (colors, typography) | All of Phase A+B |

### Phase D: UI Extension (Tier 2, Steps 11-16)

| Step | Description | Depends On |
|------|-------------|------------|
| 11 | Overlay ViewTree architecture | Phase C |
| 12 | Interactive element tree | 11 |
| 13 | Tabbed property panel | 11 |
| 14 | Search and filter | 12 |
| 15 | Live editing | 13 |
| 16 | Panel docking and resize | 11 |

Steps 12, 13, and 16 can be done in parallel once 11 is complete.

---

## Testing

### Tier 1

- **Unit tests** for all `InspectorData` field extraction (verify style fields are correctly read)
- **Unit tests** for collapsible group state (expand/collapse toggling)
- **Unit tests** for keyboard navigation (parent/child/sibling traversal)
- **Unit tests** for GPU debug mode cycling
- **Golden tests** for box model diagram rendering
- **Golden tests** for measurement guides
- **Golden tests** for the complete overlay with a sample ViewTree

### Tier 2

- **Golden tests** for the panel UI (tree, tabs, properties)
- **Integration tests** for bidirectional hover linking
- **Integration tests** for live editing (apply edit, verify ViewTree changed, revert, verify restored)
- **Integration tests** for search filtering

---

## Non-Goals

- **External devtools protocol changes** — The existing WebSocket/WASM bridge protocol in lumina-devtools is not part of this plan. It can be updated separately to expose the new data.
- **Performance profiling** — Frame timeline, GPU profiling, flame graphs are a separate tool. The compositor stats (Step 7) are a lightweight readout, not a profiler.
- **Theme customization UI** — The inspector has a fixed dark theme. Making it themeable is unnecessary complexity.
- **Network inspector** — Not relevant to a compositor.
