# Inspector + Backdrop Demo Integration Handover

## Overview

This document covers the integration of the visual inspector into the `backdrop_demo` example, providing context for debugging and future enhancements.

## Quick Start

```bash
# Run with inspector support
cargo run --features dev-tools --example backdrop_demo

# Controls:
# - F12: Toggle inspector
# - Space: Toggle backdrop blur
# - Up/Down: Adjust blur sigma
# - Click: Select element (logs info to console)
# - Q/Escape: Quit
```

## Architecture

### Component Relationship

```
┌─────────────────────────────────────────────────────────────┐
│                      backdrop_demo                          │
├─────────────────────────────────────────────────────────────┤
│  ┌──────────────┐    ┌──────────────┐    ┌──────────────┐  │
│  │  Background  │    │  Foreground  │    │  Inspector   │  │
│  │  Instances   │    │   Panels     │    │   Overlay    │  │
│  │ (QuadInst)   │    │ (QuadInst)   │    │ (QuadInst)   │  │
│  └──────────────┘    └──────────────┘    └──────────────┘  │
│         │                   │                   │          │
│         │                   │                   │          │
│         ▼                   ▼                   │          │
│  ┌─────────────────────────────────────────┐   │          │
│  │              Compositor                  │   │          │
│  │  render_with_backdrop / render / overlay │◄──┘          │
│  └─────────────────────────────────────────┘               │
│                                                            │
│  ┌──────────────┐    ┌──────────────┐                     │
│  │   ViewTree   │◄───│   Inspector  │                     │
│  │ (hit-testing)│    │   (state)    │                     │
│  └──────────────┘    └──────────────┘                     │
└─────────────────────────────────────────────────────────────┘
```

### Key Files

| File | Purpose |
|------|---------|
| `examples/backdrop_demo.rs` | Main demo with inspector integration |
| `src/tools/inspector.rs` | Inspector state and overlay rendering |
| `src/layout/mod.rs` | `Rect`, `ViewTree` hit-testing methods |

## How It Works

### 1. ViewTree Creation

The demo creates a `ViewTree` that **mirrors** the foreground panel structure:

```rust
// examples/backdrop_demo.rs:323-394
fn create_panel_view_tree(width: f32, height: f32) -> ViewTree {
    // Central panel with 3 inner content panels
    // + Status indicator in top-right
}
```

**Important**: The ViewTree is separate from the QuadInstances used for rendering. They must be kept in sync manually.

### 2. Event Flow

```
Mouse Move → to_logical() → update_hover() → node_at() → hovered ViewId
     │
     ▼
Mouse Click → handle_click() → log_node_info() → console output
     │
     ▼
Render → inspector.render() → overlay QuadInstances → compositor
```

### 3. Coordinate Systems

| System | Description | Used For |
|--------|-------------|----------|
| Physical | Raw window pixels | Surface size, mouse events |
| Logical | HiDPI-adjusted | Layout, hit-testing, QuadInstances |

Conversion: `compositor.to_logical(physical_x, physical_y)`

## Common Issues & Solutions

### Issue: Inspector highlights wrong area

**Cause**: ViewTree structure doesn't match actual rendered panels.

**Solution**: Ensure `create_panel_view_tree()` dimensions/margins match `create_foreground_panels()`:

```rust
// ViewTree (for hit-testing)
let panel_width = 400.0;  // Must match
let panel_height = 300.0; // Must match

// QuadInstances (for rendering) - in create_foreground_panels()
let panel_width = 400.0;  // Must match
let panel_height = 300.0; // Must match
```

### Issue: Hit-testing misses elements

**Cause**: ViewTree not rebuilt after resize.

**Solution**: ViewTree is rebuilt in `WindowEvent::Resized`:
```rust
#[cfg(feature = "dev-tools")]
{
    let (w, h) = self.compositor.logical_size();
    self.view_tree = Some(create_panel_view_tree(w, h));
}
```

### Issue: Inspector overlay not visible

**Cause**: Using `render()` which clears the framebuffer.

**Solution**: Use `render_overlay()` for overlay content - it preserves existing framebuffer content:
```rust
self.compositor.render_overlay(
    &mut encoder,
    &gpu.queue,
    &view,
    &gpu.sdf_pipeline,
    &gpu.instance_buffer,
    &inspector_quads,
    time,
    None,
)
```

**Note**: `render()` always clears the framebuffer, even with `wgpu::Color::TRANSPARENT`.
Use `render_overlay()` for any content that should blend on top of existing renders.

### Issue: Click doesn't select element

**Cause**: Inspector not enabled or no element under cursor.

**Debug**:
```rust
// Add debug logging
println!("Inspector enabled: {}", self.inspector.is_enabled());
println!("Mouse pos: {:?}", self.mouse_pos);
println!("Hovered: {:?}", self.inspector.hovered());
```

### Issue: No console output on click

**Cause**: `env_logger` not initialized or log level too high.

**Solution**: Ensure `env_logger::init()` is called in `main()` and run with:
```bash
RUST_LOG=info cargo run --features dev-tools --example backdrop_demo
```

## Testing the Integration

### Manual Test Checklist

1. **Toggle test**: Press F12, verify "Inspector enabled" in console
2. **Hover test**: Move mouse over central panel, verify blue highlight
3. **Nested test**: Hover over inner panels, verify deepest element highlighted
4. **Click test**: Click on element, verify info logged to console
5. **Resize test**: Resize window, verify inspector still works
6. **Blur test**: Toggle blur with Space, verify inspector renders on top

### Automated Tests

```bash
# Run inspector unit tests
cargo test --features dev-tools inspector::

# Run layout hit-testing tests
cargo test --features dev-tools layout::tests::view_tree_node_at

# Run all dev-tools tests
cargo test --features dev-tools tools::
```

## Extending the Integration

### Adding More Inspectable Elements

To add new panels to inspector hit-testing:

1. Add the View to `create_panel_view_tree()`:
```rust
let new_panel = View::new()
    .with_style(|mut s| {
        s.width = Dimension::Px(100.0);
        s.height = Dimension::Px(50.0);
        s.margin = [y_offset, 0.0, 0.0, x_offset];
        s
    })
    .label("New Panel");

root.child(new_panel)
```

2. Add matching QuadInstance to `create_foreground_panels()`:
```rust
instances.push(QuadInstance {
    position: [x_offset, y_offset],
    size: [100.0, 50.0],
    // ...
});
```

### Custom Inspector Colors

Modify `InspectorConfig` in `create_panel_view_tree()` setup:
```rust
use lumina::InspectorConfig;

let config = InspectorConfig {
    bounds_color: [1.0, 0.0, 0.0, 0.3],  // Red instead of blue
    padding_color: [1.0, 1.0, 0.0, 0.2], // Yellow instead of green
    ..Default::default()
};
let mut inspector = Inspector::with_config(config);
```

### Adding Element Names to Log Output

Views with `.label()` will show in accessibility info. To display in inspector:

```rust
// In inspector.rs, modify log_node_info():
if let Some(view) = view_tree.find_view_recursive(view_id) {
    if let Some(label) = &view.a11y().label {
        info!("  Label: {}", label);
    }
}
```

## Performance Notes

- Inspector overlay adds one extra render pass when enabled
- Hit-testing uses depth-first tree traversal (O(n) where n = view count)
- ViewTree is only rebuilt on resize, not every frame
- Overlay quads are minimal (typically 3-5 quads for bounds/padding/margin)

## Related Documentation

- `docs/PHASE_11_HANDOVER.md` - Full Phase 11 implementation details
- `docs/PHASE_11_DEV_TOOLING.md` - Original inspector design spec
- `src/tools/inspector.rs` - Inspector API documentation (rustdoc)

## Commit Reference

```
0375295 Add visual inspector for layout debugging (Phase 11.4-11.6)
```
