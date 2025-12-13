# Stylized Menu Demo Implementation Plan

This document outlines the implementation of a JRPG-style cascading menu demo inspired by Atlus games (Persona, Metaphor: ReFantazio). The demo showcases Lumina's stylized rendering capabilities: skewed transforms, layered effects, texture masks, distortion, and spring animations.

## Visual Design

### Reference Analysis

The reference image shows:
- **Cascading layout**: Menu items arranged diagonally with increasing X offset
- **Selected item**: Black/dark text with bold styling
- **Paint splash highlight**: Organic splatter shape behind selected item, color varies per item
- **Deselected items**: White/gray text, italicized
- **Typography**: Heavy skew/italic, bold weight, varying sizes
- **Layered composition**: Splash behind text, subtle depth

### Our Interpretation

```
┌─────────────────────────────────────────────────┐
│                                                 │
│   ████████████████                              │
│   █ INVENTORY ███  ← Selected (black + splash) │
│   ████████████████                              │
│       SKILLS       ← Deselected (white, skewed)│
│          PARTY                                  │
│             QUEST                               │
│                MAP                              │
│                   SYSTEM                        │
│                                                 │
└─────────────────────────────────────────────────┘
```

---

## Menu Configuration

```rust
/// A menu item with its styling
struct MenuItem {
    label: &'static str,
    highlight_color: [f32; 4],  // Paint splash color when selected
}

const MENU_ITEMS: &[MenuItem] = &[
    MenuItem { label: "INVENTORY", highlight_color: [0.75, 0.25, 0.85, 1.0] },  // Purple
    MenuItem { label: "SKILLS",    highlight_color: [0.95, 0.35, 0.25, 1.0] },  // Red
    MenuItem { label: "PARTY",     highlight_color: [0.25, 0.75, 0.95, 1.0] },  // Cyan
    MenuItem { label: "QUEST",     highlight_color: [0.95, 0.75, 0.15, 1.0] },  // Gold
    MenuItem { label: "MAP",       highlight_color: [0.35, 0.85, 0.45, 1.0] },  // Green
    MenuItem { label: "SYSTEM",    highlight_color: [0.55, 0.55, 0.65, 1.0] },  // Gray
];
```

---

## State Management

```rust
/// Animated menu state
struct MenuState {
    /// Currently selected index (0-based)
    selected: usize,
    /// Target index (for animation)
    target: usize,
    /// Animation progress (0.0 = at previous, 1.0 = at target)
    transition: f32,
    /// Per-item animation states
    items: Vec<ItemState>,
}

struct ItemState {
    /// Current Y offset from base position (for bounce effects)
    y_offset: f32,
    /// Y velocity for spring physics
    y_velocity: f32,
    /// Current scale (1.0 = normal, grows when selected)
    scale: f32,
    /// Scale velocity for spring physics
    scale_velocity: f32,
    /// Opacity (1.0 = fully visible)
    opacity: f32,
}

/// Spring physics for smooth animations
struct Spring {
    stiffness: f32,   // ~180.0 for snappy
    damping: f32,     // ~12.0 for slight overshoot
}
```

---

## Layout System

### Cascading Diagonal Layout

```rust
/// Calculate position for each menu item
fn layout_item(index: usize, total: usize, viewport: (f32, f32)) -> (f32, f32) {
    let (w, h) = viewport;

    // Base position - left side, vertical center
    let base_x = 60.0;
    let base_y = h * 0.3;

    // Each item offset diagonally
    let x_offset_per_item = 45.0;
    let y_offset_per_item = 55.0;

    let x = base_x + index as f32 * x_offset_per_item;
    let y = base_y + index as f32 * y_offset_per_item;

    (x, y)
}
```

### Item Dimensions

```rust
const ITEM_WIDTH: f32 = 280.0;   // Quad width for hit testing
const ITEM_HEIGHT: f32 = 50.0;   // Quad height
const TEXT_SIZE_SELECTED: f32 = 36.0;
const TEXT_SIZE_NORMAL: f32 = 28.0;
const SKEW_ANGLE: f32 = -0.15;   // Italic skew (radians)
```

---

## Rendering Layers

Render order (back to front):

1. **Background** - Dark gradient or solid
2. **Paint splash** - Behind selected item only, uses texture mask
3. **Deselected items** - White/gray skewed text quads
4. **Selected item** - Black text, larger, no skew
5. **Decorative elements** - Lines, shapes (optional)

### Layer 1: Background

```rust
// Simple dark background
quads.push(QuadInstance::new()
    .at(0.0, 0.0)
    .size(w, h)
    .color([0.08, 0.08, 0.12, 1.0]));
```

### Layer 2: Paint Splash Highlight

This is the key visual effect. Implementation options:

**Option A: Texture Mask (Recommended)**
```rust
// Load paint splash texture (alpha = splash shape)
let splash_tex = texture_manager.load_png(..., "paint_splash.png")?;

// Position splash behind selected item
let (sel_x, sel_y) = layout_item(selected_index, ...);
let splash_color = MENU_ITEMS[selected_index].highlight_color;

quads.push(QuadInstance::new()
    .at(sel_x - 40.0, sel_y - 30.0)  // Offset to center splash
    .size(360.0, 120.0)
    .color(splash_color)
    .with_grunge(splash_tex, 1.0)  // Full texture alpha mask
    .distortion(0.02));            // Subtle edge wobble
```

**Option B: SDF Distortion Only (Fallback)**
```rust
// Organic blob using high distortion
quads.push(QuadInstance::new()
    .at(sel_x - 30.0, sel_y - 20.0)
    .size(320.0, 90.0)
    .color(splash_color)
    .radii([30.0, 50.0, 35.0, 45.0])  // Asymmetric corners
    .distortion(0.25));               // Heavy wobble
```

### Layer 3: Menu Items

```rust
for (i, item) in MENU_ITEMS.iter().enumerate() {
    let (x, y) = layout_item(i, MENU_ITEMS.len(), (w, h));
    let state = &menu_state.items[i];
    let is_selected = i == menu_state.selected;

    // Apply spring animation offsets
    let anim_y = y + state.y_offset;
    let scale = state.scale;

    if is_selected {
        // Selected: Large, black, no skew
        // (Text rendering - or quad placeholder)
        text_quads.push(create_text_quad(
            item.label,
            x, anim_y,
            TEXT_SIZE_SELECTED * scale,
            [0.0, 0.0, 0.0, 1.0],  // Black
            0.0,                    // No skew
        ));
    } else {
        // Deselected: Smaller, white, skewed
        let distance = (i as i32 - menu_state.selected as i32).abs() as f32;
        let dim_factor = 1.0 - (distance * 0.15).min(0.5);

        text_quads.push(create_text_quad(
            item.label,
            x, anim_y,
            TEXT_SIZE_NORMAL * scale,
            [dim_factor, dim_factor, dim_factor, state.opacity],
            SKEW_ANGLE,
        ));
    }
}
```

---

## Animation System

### Spring Physics Update

```rust
impl MenuState {
    fn update(&mut self, dt: f32) {
        let spring = Spring { stiffness: 180.0, damping: 12.0 };

        for (i, item) in self.items.iter_mut().enumerate() {
            let is_selected = i == self.selected;

            // Target values
            let target_y = 0.0;  // Return to base position
            let target_scale = if is_selected { 1.0 } else { 0.85 };
            let target_opacity = if is_selected { 1.0 } else { 0.7 };

            // Spring physics for Y offset
            let y_force = -spring.stiffness * item.y_offset
                         - spring.damping * item.y_velocity;
            item.y_velocity += y_force * dt;
            item.y_offset += item.y_velocity * dt;

            // Spring physics for scale
            let scale_force = -spring.stiffness * (item.scale - target_scale)
                             - spring.damping * item.scale_velocity;
            item.scale_velocity += scale_force * dt;
            item.scale += item.scale_velocity * dt;

            // Lerp opacity (no spring needed)
            item.opacity += (target_opacity - item.opacity) * 10.0 * dt;
        }
    }

    fn select(&mut self, new_index: usize) {
        if new_index != self.selected && new_index < MENU_ITEMS.len() {
            // Apply impulse to items for "bounce" effect
            let direction = if new_index > self.selected { 1.0 } else { -1.0 };

            // Old selection bounces out
            self.items[self.selected].y_velocity = direction * 200.0;

            // New selection bounces in from opposite direction
            self.items[new_index].y_offset = -direction * 15.0;

            self.selected = new_index;
        }
    }
}
```

### Splash Transition Animation

```rust
struct SplashState {
    /// Current interpolated position
    x: f32,
    y: f32,
    /// Current interpolated color
    color: [f32; 4],
    /// Velocities for spring physics
    x_velocity: f32,
    y_velocity: f32,
    color_velocity: [f32; 4],
}

impl SplashState {
    fn update(&mut self, target_x: f32, target_y: f32, target_color: [f32; 4], dt: f32) {
        let spring = Spring { stiffness: 120.0, damping: 14.0 };

        // Position spring
        let fx = -spring.stiffness * (self.x - target_x) - spring.damping * self.x_velocity;
        let fy = -spring.stiffness * (self.y - target_y) - spring.damping * self.y_velocity;
        self.x_velocity += fx * dt;
        self.y_velocity += fy * dt;
        self.x += self.x_velocity * dt;
        self.y += self.y_velocity * dt;

        // Color lerp
        for i in 0..4 {
            self.color[i] += (target_color[i] - self.color[i]) * 8.0 * dt;
        }
    }
}
```

---

## Input Handling

```rust
// Keyboard
WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
    match event.physical_key {
        PhysicalKey::Code(KeyCode::ArrowUp | KeyCode::KeyW) => {
            if menu_state.selected > 0 {
                menu_state.select(menu_state.selected - 1);
            }
        }
        PhysicalKey::Code(KeyCode::ArrowDown | KeyCode::KeyS) => {
            if menu_state.selected < MENU_ITEMS.len() - 1 {
                menu_state.select(menu_state.selected + 1);
            }
        }
        PhysicalKey::Code(KeyCode::Enter | KeyCode::Space) => {
            println!("Selected: {}", MENU_ITEMS[menu_state.selected].label);
        }
        PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => {
            event_loop.exit();
        }
        _ => {}
    }
}

// Mouse hover
WindowEvent::CursorMoved { position, .. } => {
    let (mx, my) = compositor.to_logical(position.x as f32, position.y as f32);

    // Check each item's hit area
    for (i, _) in MENU_ITEMS.iter().enumerate() {
        let (x, y) = layout_item(i, MENU_ITEMS.len(), compositor.logical_size());
        if mx >= x && mx <= x + ITEM_WIDTH && my >= y && my <= y + ITEM_HEIGHT {
            if menu_state.selected != i {
                menu_state.select(i);
            }
            break;
        }
    }
}

// Mouse click
WindowEvent::MouseInput {
    state: ElementState::Pressed,
    button: MouseButton::Left,
    ..
} => {
    if let Some(hovered) = find_hovered_item(&menu_state, mouse_pos) {
        println!("Clicked: {}", MENU_ITEMS[hovered].label);
    }
}
```

---

## Paint Splash Texture Generation

For the demo, generate a procedural "paint splash" texture:

```rust
fn generate_splash_texture(
    texture_manager: &mut TextureManager,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
) -> TextureId {
    let size = 256u32;

    texture_manager.create_procedural(
        device, queue, layout,
        size, size,
        |x, y| {
            // Normalized coordinates centered on texture
            let nx = (x as f32 / size as f32) * 2.0 - 1.0;
            let ny = (y as f32 / size as f32) * 2.0 - 1.0;

            // Base ellipse shape
            let ellipse = (nx * nx * 0.8 + ny * ny * 1.5).sqrt();

            // Add noise for organic edges
            let noise = simple_noise(nx * 3.0, ny * 3.0) * 0.3;
            let splotches = simple_noise(nx * 8.0, ny * 8.0) * 0.15;

            // Combined shape
            let shape = ellipse + noise + splotches;

            // Soft falloff
            let alpha = (1.0 - shape).max(0.0).min(1.0);
            let alpha = (alpha * 2.0).min(1.0);  // Sharper falloff

            // White color, alpha determines shape
            [255, 255, 255, (alpha * 255.0) as u8]
        },
        Some("Procedural Paint Splash"),
    )
}

/// Simple 2D noise function (for edge variation)
fn simple_noise(x: f32, y: f32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - x.floor();
    let fy = y - y.floor();

    // Hash function
    let hash = |i: i32, j: i32| -> f32 {
        let n = i + j * 57;
        let n = (n << 13) ^ n;
        (1.0 - ((n * (n * n * 15731 + 789221) + 1376312589) & 0x7fffffff) as f32
            / 1073741824.0)
    };

    // Bilinear interpolation
    let v00 = hash(ix, iy);
    let v10 = hash(ix + 1, iy);
    let v01 = hash(ix, iy + 1);
    let v11 = hash(ix + 1, iy + 1);

    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);

    v00 * (1.0 - sx) * (1.0 - sy) +
    v10 * sx * (1.0 - sy) +
    v01 * (1.0 - sx) * sy +
    v11 * sx * sy
}
```

Alternatively, include a pre-made PNG asset in `examples/assets/paint_splash.png`.

---

## File Structure

```
examples/
├── stylized_menu/
│   └── main.rs          # The demo application
├── assets/
│   └── paint_splash.png # Optional: pre-made splash texture
```

Or as a single file: `examples/stylized_menu_demo.rs`

---

## Complete Demo Skeleton

```rust
//! Stylized Menu Demo
//!
//! JRPG-style cascading menu with paint splash highlights.
//!
//! Controls:
//! - Up/Down or W/S: Navigate
//! - Enter/Space: Select
//! - Mouse: Hover to highlight, click to select
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::buffers::QuadInstance;
use lumina::backend::pipelines::SdfPipeline;
use lumina::backend::{TextureManager, RenderError};
use lumina::compositor::Compositor;
use lumina::api::TextureId;

// ... imports ...

struct MenuItem { /* ... */ }
const MENU_ITEMS: &[MenuItem] = &[ /* ... */ ];

struct MenuState { /* ... */ }
struct SplashState { /* ... */ }

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Compositor,
    texture_manager: Option<TextureManager>,
    splash_texture: TextureId,
    menu_state: MenuState,
    splash_state: SplashState,
    start_time: Instant,
    last_frame: Instant,
    mouse_pos: (f32, f32),
}

impl App {
    fn new() -> Self { /* ... */ }

    fn update(&mut self, dt: f32) {
        self.menu_state.update(dt);

        let (target_x, target_y) = layout_item(
            self.menu_state.selected,
            MENU_ITEMS.len(),
            self.compositor.logical_size(),
        );
        let target_color = MENU_ITEMS[self.menu_state.selected].highlight_color;
        self.splash_state.update(target_x, target_y, target_color, dt);
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let gpu = self.gpu.as_ref().unwrap();
        let tex_mgr = self.texture_manager.as_ref().unwrap();
        let (w, h) = self.compositor.logical_size();
        let time = self.start_time.elapsed().as_secs_f32();

        let mut quads = Vec::new();

        // Layer 1: Background
        quads.push(QuadInstance::new()
            .at(0.0, 0.0)
            .size(w, h)
            .color([0.06, 0.06, 0.09, 1.0]));

        // Layer 2: Animated paint splash
        quads.push(QuadInstance::new()
            .at(self.splash_state.x - 40.0, self.splash_state.y - 30.0)
            .size(360.0, 120.0)
            .color(self.splash_state.color)
            .with_grunge(self.splash_texture, 1.0)
            .distortion(0.015 + (time * 2.0).sin() * 0.005));

        // Layer 3: Menu items
        for (i, item) in MENU_ITEMS.iter().enumerate() {
            let (base_x, base_y) = layout_item(i, MENU_ITEMS.len(), (w, h));
            let state = &self.menu_state.items[i];
            let is_selected = i == self.menu_state.selected;

            // Animated position
            let x = base_x;
            let y = base_y + state.y_offset;

            // Use quads as text placeholders (or real TextRenderer)
            let (item_w, item_h) = if is_selected {
                (ITEM_WIDTH * state.scale, 44.0 * state.scale)
            } else {
                (ITEM_WIDTH * 0.85 * state.scale, 36.0 * state.scale)
            };

            let color = if is_selected {
                [0.05, 0.05, 0.08, 1.0]  // Near-black
            } else {
                let dim = 0.9 - (i as i32 - self.menu_state.selected as i32).abs() as f32 * 0.1;
                [dim, dim, dim, state.opacity]
            };

            let skew = if is_selected { 0.0 } else { -0.2 };

            quads.push(QuadInstance::new()
                .at(x, y)
                .size(item_w, item_h)
                .color(color)
                .radii([4.0; 4])
                .skew(skew, 0.0));
        }

        // Render with texture
        let output = gpu.surface.get_current_texture()?;
        let view = output.texture.create_view(&Default::default());
        let mut encoder = gpu.device.create_command_encoder(&Default::default());

        self.compositor.render_textured(
            &mut encoder,
            &gpu.queue,
            &view,
            &gpu.sdf_pipeline,
            &gpu.quad_buffer,
            &quads,
            tex_mgr.bind_group(self.splash_texture).unwrap(),
            wgpu::Color { r: 0.06, g: 0.06, b: 0.09, a: 1.0 },
            time,
        );

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        Ok(())
    }
}

// ... ApplicationHandler impl, main() ...
```

---

## Dependencies on Texture Loading

This demo requires the texture loading implementation from `TEXTURE_LOADING_PLAN.md`:

1. `TextureManager` for loading/creating textures
2. `Compositor::render_textured()` for binding custom textures
3. `QuadInstance::with_grunge()` helper method

If texture loading is not yet implemented, the demo can fall back to:
- Using heavy SDF distortion for organic shapes
- Solid colored rectangles with asymmetric corner radii

---

## Visual Polish Ideas

1. **Subtle parallax**: Background elements shift slightly with selection
2. **Particle effects**: Small dots/splatters around splash on selection change
3. **Screen shake**: Tiny camera offset on selection (2-3 pixels)
4. **Sound cues**: Play menu navigation sounds (not in scope for Lumina)
5. **Character portrait**: Slide in character art from right side
6. **Decorative lines**: Diagonal stripes in background

---

## Success Criteria

The demo successfully showcases Lumina's capabilities when:

- [x] Menu items render in cascading diagonal layout
- [x] Selected item has distinct styling (larger, different color)
- [x] Paint splash highlight follows selection with spring animation
- [x] Splash color changes per menu item
- [x] Keyboard navigation works (up/down)
- [x] Mouse hover highlights items
- [x] All transitions are animated (no instant jumps)
- [x] Runs at 60fps+ on integrated graphics
- [x] Works correctly on HiDPI displays
