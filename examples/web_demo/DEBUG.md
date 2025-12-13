# Web Demo Debugging Guide

## Architecture Overview

This demo uses a **hybrid HTML+Canvas architecture**:
- **Canvas (`#lumina-canvas`)**: Renders at z-index 0, behind HTML. Draws backgrounds, charts, GPU effects.
- **HTML (`#app`)**: Renders at z-index 1, on top. Handles all text, accessibility, and interactive elements.

The chart panel has a **transparent chart area** so the canvas-rendered chart shows through the HTML layer.

## Key Files

| File | Purpose |
|------|---------|
| `src/lib.rs` | Rust/WASM entry point, chart rendering logic |
| `index.html` | HTML structure with text labels |
| `style.css` | Styling, transparency for chart passthrough |
| `Cargo.toml` | Dependencies (needs `DomRect` in web-sys features) |

## Common Issues

### Chart not visible / rendering in wrong position
1. Check `get_chart_area_bounds()` in `src/lib.rs` - it queries `#chart-area` element via `getBoundingClientRect()`
2. Verify `#chart-area` element exists in HTML
3. Check CSS hasn't changed the chart-area positioning
4. Canvas coordinates are in **logical pixels** (CSS pixels), not physical pixels

### Chart rendering behind HTML panels
1. The `.chart-panel` must have `background: transparent` on the chart area
2. The `.chart-area` CSS must have `background: transparent`
3. Panel border should remain visible; only the interior is transparent

### Chart has wrong dimensions
The chart queries DOM for bounds:
```rust
let rect = element.get_bounding_client_rect();
// Returns CSS pixels which match Lumina's logical coordinates
```
If bounds are wrong, inspect the `#chart-area` element in browser DevTools.

### Build errors
```bash
# Check WASM target compiles
cargo check --target wasm32-unknown-unknown

# Run locally with hot reload
trunk serve
```

### FPS counter not updating
Check that `#fps-value` element exists in HTML and the Rust code updates it:
```rust
if let Some(el) = document.get_element_by_id("fps-value") {
    el.set_text_content(Some(&fps.to_string()));
}
```

## Testing Changes

```bash
cd examples/web_demo
trunk serve
# Opens at http://127.0.0.1:8080
```

## Key Coordinates

- Sidebar width: 240px (CSS `--sidebar-width`), queried dynamically from DOM
- Header height: 56px (CSS `--header-height`)
- Chart position: Queried from DOM via `getBoundingClientRect()` on `#chart-area`

## Responsive Breakpoints

| Breakpoint | Changes |
|------------|---------|
| ≤1024px | Content grid stacks to single column |
| ≤768px | Sidebar hidden, stats grid 2 columns |
| ≤600px | Stats grid 1 column, search hidden, scrollable content |
| ≤400px | Compact padding, full page scrolling |

## Resize Handling

The canvas resizes automatically via `window.luminaResize()`:
1. HTML `resize` event calls `window.luminaResize()`
2. Rust `resize_canvas()` updates canvas dimensions
3. `LuminaApp::handle_resize()` reconfigures the GPU surface
4. Chart bounds are re-queried from DOM each frame
