# Visual Inspector Usage Guide

The visual inspector is a developer tool for debugging layout in Lumina applications. It visualizes element bounds, padding, and margin, helping you understand and debug layout issues.

## Quick Start

1. **Enable the feature**: Add `dev-tools` to your Cargo.toml:
   ```toml
   [dependencies]
   lumina = { version = "0.1", features = ["dev-tools"] }
   ```

2. **Create the inspector**:
   ```rust
   use lumina::Inspector;

   let mut inspector = Inspector::new();
   ```

3. **Handle input events**:
   ```rust
   // In your keyboard handler:
   if let Some(key) = convert_keycode(keycode) {
       if inspector.handle_key(key) {
           window.request_redraw();
           return; // Key was consumed
       }
   }

   // In your mouse move handler:
   if inspector.is_enabled() {
       let (x, y) = compositor.to_logical(physical_x, physical_y);
       inspector.update_hover(x, y, &view_tree);
   }

   // In your click handler:
   if inspector.is_enabled() {
       inspector.handle_click(&view_tree);
   }
   ```

4. **Render the overlay**:
   ```rust
   // Option 1: Use the helper method (recommended)
   compositor.render_inspector_overlay(
       &mut encoder, &queue, &view, &sdf_pipeline,
       &instance_buffer, &view_tree, &inspector, time,
   )?;

   // Option 2: Manual rendering
   if inspector.is_enabled() {
       let quads = inspector.render(&view_tree);
       compositor.render_overlay(..., &quads, ...)?;
   }
   ```

## Recommended Architecture: ViewTree-First

The inspector works by inspecting a `ViewTree`. For the best experience, **use ViewTree as your single source of truth** for UI layout:

```rust
// Create your UI using ViewTree
let view_tree = ViewTree::new(
    View::new()
        .label("Root Panel")
        .with_style(|s| s.width(400.0).height(300.0).padding_all(20.0))
        .child(View::new().label("Header").with_style(|s| s.height(50.0)))
        .child(View::new().label("Content").with_style(|s| s.flex_grow(1.0)))
);
view_tree.compute_layout(width, height)?;

// Use ViewTree for BOTH rendering AND inspector
let foreground = view_tree.generate_quads();  // Render from ViewTree
inspector.update_hover(x, y, &view_tree);     // Inspector uses same tree
```

### When to Use Manual QuadInstance Creation

Use manual `QuadInstance` creation only for:
- **Procedural/animated content** that can't be expressed declaratively
- **Performance-critical paths** where ViewTree overhead matters
- **Effects** like particles, trails, or other non-layout content

The `backdrop_demo.rs` example shows this pattern: background animations use manual QuadInstances, while foreground panels use ViewTree.

## Keyboard Controls

| Key | Action |
|-----|--------|
| F12 | Toggle inspector on/off |
| Click | Select hovered element |

## Visual Legend

When the inspector is enabled, it shows:

- **Blue outline**: Content bounds (the actual rendered area)
- **Green fill**: Padding area (space inside the border)
- **Orange fill**: Margin area (space outside the element)
- **Magenta border**: Selected element

## Label Inference

The inspector automatically infers meaningful labels for views:

1. **Explicit label**: If you set `.label("My Button")`, it uses that
2. **Accessibility role**: If you set `.role(Role::Button)`, it shows "Button"
3. **Parent path**: Shows the hierarchy like "Header > child[0]"
4. **Style summary**: Shows size and color like "400×300 #ffffff"

For best results, add labels to important views:

```rust
View::new()
    .label("Main Navigation")  // Explicit label
    .role(Role::Navigation)    // Or use semantic role
    .child(/* ... */)
```

## Help Panel & Badge (Optional)

The inspector can optionally show a badge and help panel, but these are **disabled by default** because they require text rendering to be useful (background quads without text are confusing).

To enable them when you have a `TextRenderer` set up:

```rust
inspector.config_mut().show_badge = true;
inspector.config_mut().show_help_panel = true;
```

Then render the background quads and text:

```rust
// Render badge background
if let Some(badge_quad) = inspector.render_badge(10.0, 10.0) {
    quads.push(badge_quad);
    // Render badge text with your TextRenderer
    text_renderer.draw(inspector.badge_text(), 15.0, 14.0, 12.0);
}

// Render help panel background
let (x, y, w, h) = inspector.help_panel_bounds(viewport_height);
if let Some(panel_quad) = inspector.render_help_panel(x, y, w, h) {
    quads.push(panel_quad);
    // Render help text lines
    let mut text_y = y + 15.0;
    for (line, is_header) in inspector.help_text() {
        let size = if is_header { 14.0 } else { 12.0 };
        text_renderer.draw(line, x + 10.0, text_y, size);
        text_y += size + 4.0;
    }
}
```

## Configuration

Customize the inspector appearance:

```rust
let mut inspector = Inspector::new();
inspector.config_mut().show_margin = false;  // Hide margin visualization
inspector.config_mut().show_help_panel = false;  // Hide help panel
inspector.config_mut().bounds_color = [1.0, 0.0, 0.0, 0.3];  // Red bounds
```

Available options:

| Option | Default | Description |
|--------|---------|-------------|
| `toggle_key` | `Key::F12` | Key to toggle inspector |
| `show_padding` | `true` | Show padding visualization |
| `show_margin` | `true` | Show margin visualization |
| `show_bounds` | `true` | Show content bounds |
| `show_help_panel` | `false` | Show help panel (requires text rendering) |
| `show_badge` | `false` | Show "INSPECTOR" badge (requires text rendering) |
| `border_width` | `2.0` | Outline thickness |
| `bounds_color` | Blue | Content bounds color |
| `padding_color` | Green | Padding area color |
| `margin_color` | Orange | Margin area color |
| `selection_color` | Magenta | Selected element color |

## API Reference

### Inspector Methods

```rust
// State
inspector.enable();
inspector.disable();
inspector.toggle();
inspector.is_enabled() -> bool;

// Input handling
inspector.handle_key(key: Key) -> bool;  // Returns true if consumed
inspector.update_hover(x: f32, y: f32, view_tree: &ViewTree);
inspector.handle_click(view_tree: &ViewTree);

// Selection
inspector.select(view_id: ViewId);
inspector.clear_selection();
inspector.selected() -> Option<ViewId>;
inspector.hovered() -> Option<ViewId>;

// Inspection
inspector.inspect(view_id, view_tree) -> Option<InspectorData>;
inspector.inspect_hovered(view_tree) -> Option<InspectorData>;
inspector.inspect_selected(view_tree) -> Option<InspectorData>;

// Rendering
inspector.render(view_tree) -> Vec<QuadInstance>;
inspector.render_badge(x, y) -> Option<QuadInstance>;
inspector.render_help_panel(x, y, w, h) -> Option<QuadInstance>;

// Text content
inspector.badge_text() -> &'static str;
inspector.help_text() -> Vec<(&'static str, bool)>;

// Layout helpers
inspector.help_panel_bounds(viewport_height) -> (x, y, w, h);
inspector.badge_bounds(badge_x, badge_y) -> (x, y, w, h);
```

### Compositor Helper

```rust
// Renders all inspector elements in one call
compositor.render_inspector_overlay(
    encoder, queue, output_view, sdf_pipeline,
    instance_buffer, view_tree, inspector, time,
) -> Result<usize, CompositorError>;
```

### InspectorData

Information about an inspected element:

```rust
pub struct InspectorData {
    pub view_id: ViewId,
    pub display_label: String,     // Explicit or inferred label
    pub bounds: Rect,              // Content bounds
    pub padding: [f32; 4],         // [top, right, bottom, left]
    pub margin: [f32; 4],          // [top, right, bottom, left]
}

impl InspectorData {
    pub fn padding_box(&self) -> Rect;  // Content + padding
    pub fn margin_box(&self) -> Rect;   // Content + padding + margin
}
```

## Troubleshooting

### Inspector shows nothing when hovering

1. Make sure you're passing the correct ViewTree to `update_hover()`
2. Verify the ViewTree has had `compute_layout()` called
3. Check that mouse coordinates are in logical pixels (use `compositor.to_logical()`)

### Labels show "View(123)" instead of meaningful names

Add explicit labels to your views:
```rust
View::new().label("My Component")
```

Or use semantic accessibility roles:
```rust
View::new().role(Role::Button)
```

### Inspector quads don't appear

1. Ensure `inspector.is_enabled()` returns true
2. Call `render_inspector_overlay()` or `render_overlay()` AFTER your main render pass
3. Check that the instance buffer has enough capacity for inspector quads

### Padding/margin visualization looks wrong

The inspector uses Taffy's computed values, not raw style inputs. If visualization looks unexpected, check:
1. Percentage-based values resolve at layout time
2. Auto margins compute during layout
3. Min/max constraints affect final values
