# Stylized Menu UI Implementation Plan

This plan outlines features needed to support JRPG-style menus (e.g., Metaphor: ReFantazio, Persona 5) in Lumina.

## Reference Analysis

The reference UI demonstrates:
- Large italic text with outlines and shadows
- Paint splatter effects (texture brushes)
- Grunge overlays on text and backgrounds
- Layered composition (character + UI elements)
- Geometric shapes (circles, triangles)
- Blend modes (splatter uses screen/multiply)
- Vertical/rotated text
- Dynamic text sizing with artistic kerning

## Phase 1: Text Effects (High Priority)

### 1.1 Text Outlines/Strokes

**Goal:** Add configurable outline rendering to text.

**Implementation:**
- Extend `TextInstance` with outline parameters:
  ```rust
  pub struct TextInstance {
      // existing fields...
      pub outline_color: [f32; 4],
      pub outline_width: f32,
  }
  ```
- Modify `text.wgsl` fragment shader:
  - Sample glyph alpha at multiple offsets (8-tap kernel)
  - Union samples to create outline mask
  - Render outline color first, then fill on top

**API:**
```rust
let instances = text_renderer.prepare_buffer_with_outline(
    &buffer, atlas, queue, position,
    fill_color, outline_color, outline_width,
);
```

**Estimated complexity:** ~2 shader iterations, 1 API addition

### 1.2 Text Shadows

**Goal:** Per-text shadow independent of shape shadows.

**Implementation:**
- Add shadow parameters to `TextInstance`:
  ```rust
  pub shadow_color: [f32; 4],
  pub shadow_offset: [f32; 2],
  pub shadow_blur: f32,
  ```
- Two-pass text rendering in shader:
  1. Render shadow (offset, optional blur via multi-sample)
  2. Render text on top

**API:**
```rust
TextInstance::new(...)
    .shadow([0.0, 0.0, 0.0, 0.5], [2.0, 2.0], 1.0)
```

### 1.3 Per-Character Animation

**Goal:** Enable staggered character transforms for reveal effects.

**Implementation:**
- New `prepare_buffer_per_char()` that returns instances with sequential indices
- Caller applies transforms based on character index + time

**API:**
```rust
let instances = text_renderer.prepare_buffer_per_char(
    &buffer, atlas, queue, position, color,
    |char_index, total_chars| {
        // Return transform for this character
        let delay = char_index as f32 * 0.05;
        let t = (time - delay).max(0.0).min(1.0);
        TextTransform::new()
            .with_scale(t, t)
            .with_rotation((1.0 - t) * 0.1)
    }
);
```

---

## Phase 2: Blend Modes (High Priority)

### 2.1 Core Blend Mode Support

**Goal:** Support common Photoshop-style blend modes.

**Implementation:**
- Add blend mode enum:
  ```rust
  pub enum BlendMode {
      Normal,      // Standard alpha blending
      Multiply,    // Darken (good for shadows)
      Screen,      // Lighten (good for glows)
      Overlay,     // Contrast enhancement
      Additive,    // Light effects
      SoftLight,   // Subtle shading
  }
  ```
- Extend `QuadInstance` with blend mode field
- Modify `sdf.wgsl` to implement blend equations
- Group draw calls by blend mode (requires sorting)

**Complexity:** Medium - need wgpu blend state changes or shader-based blending

### 2.2 Shader-Based Blend Modes

**Alternative:** Full shader implementation without pipeline changes.
- Pass destination color via additional render target
- Compute blend in fragment shader
- More flexible but requires extra texture read

---

## Phase 3: Gradient Fills (High Priority)

### 3.1 Linear Gradients

**Goal:** Support 2-color linear gradients.

**Implementation:**
- Add gradient parameters to `Style`/`QuadInstance`:
  ```rust
  pub gradient_start: Color,
  pub gradient_end: Color,
  pub gradient_angle: f32,  // radians
  pub gradient_enabled: bool,
  ```
- Modify `sdf.wgsl`:
  ```wgsl
  // In fragment shader
  let gradient_t = dot(local_pos, gradient_direction) * 0.5 + 0.5;
  let gradient_color = mix(gradient_start, gradient_end, gradient_t);
  let final_color = mix(solid_color, gradient_color, gradient_enabled);
  ```

**API:**
```rust
Style::new()
    .gradient(Color::RED, Color::ORANGE)
    .gradient_angle(45.0_f32.to_radians())
```

### 3.2 Radial Gradients (Future)

- Add gradient type enum
- Center point parameter
- More complex but follows same pattern

---

## Phase 4: Layer/Z-Order System (Medium Priority)

### 4.1 Explicit Render Ordering

**Goal:** Control element layering without manual array ordering.

**Implementation:**
- Add `z_order: i32` to `QuadInstance`
- Sort instances before rendering
- Group by blend mode, then sort by z within groups

**API:**
```rust
QuadInstance::new()
    .z_order(10)  // Higher = on top
```

### 4.2 Named Layers (Future)

- Define layer names: `Background`, `Content`, `Overlay`, `HUD`
- Automatic sorting within compositor

---

## Phase 5: Masking/Clipping (Medium Priority)

### 5.1 Rectangle Clipping

**Goal:** Clip rendering to arbitrary rectangles.

**Implementation:**
- Use wgpu scissor rect
- Add to render methods:
  ```rust
  compositor.render_simple_with_clip(
      ...,
      clip_rect: Option<Rect>,
  )
  ```

### 5.2 Shape Masking (Future)

- Stencil buffer approach
- Render mask to stencil, then render content with stencil test
- Enables non-rectangular masks

---

## Phase 6: Arbitrary Shapes (Medium Priority)

### 6.1 Triangle Rendering

**Goal:** Support basic polygon rendering.

**Implementation:**
- New `TriangleInstance` type
- Simple shader (no SDF needed for sharp edges)
- Vertex colors for gradients

### 6.2 Circle Rendering (Optimized)

**Goal:** Dedicated circle primitive.

**Implementation:**
- Modify SDF shader to accept shape type
- Circle SDF: `length(p) - radius`
- More efficient than rounded rect with max radius

---

## Phase 7: Paint/Brush Effects (Low Priority)

### 7.1 Texture-Based Brushes

**Goal:** Paint splatter/brush stroke effects.

**Implementation:**
- Load brush stroke textures (PNG with alpha)
- Render as textured quads with blend modes
- Rotation/scale for variety

**This is achievable with current texture system** - just needs blend modes.

### 7.2 Procedural Brushes (Future)

- Generate brush strokes via noise + thresholding
- More complex, lower priority

---

## Implementation Order

Recommended sequence for maximum impact:

1. **Text outlines** - Most visible improvement for menu text
2. **Text shadows** - Easy win, complements outlines
3. **Linear gradients** - Essential for stylized backgrounds
4. **Blend modes** - Unlocks splatter effects with existing textures
5. **Z-ordering** - Quality of life for complex scenes
6. **Per-character animation** - Polish for menu reveals
7. **Clipping** - Needed for scroll areas, masked content
8. **Arbitrary shapes** - Geometric accents

---

## File Changes Summary

| File | Changes |
|------|---------|
| `src/backend/buffers.rs` | Extend `TextInstance`, add `TriangleInstance` |
| `src/backend/shaders/text.wgsl` | Outline/shadow rendering |
| `src/backend/shaders/sdf.wgsl` | Gradients, blend mode support |
| `src/api/style.rs` | Gradient, blend mode enums |
| `src/text/mod.rs` | New prepare methods with effects |
| `src/compositor/mod.rs` | Clipping, layer sorting |
| `src/backend/pipelines/text.rs` | Updated uniforms |

---

## API Design Goals

1. **Backwards compatible** - Existing code continues to work
2. **Builder pattern** - Chain effects naturally
3. **Zero-cost when unused** - No overhead for disabled features
4. **GPU-efficient** - Batch similar effects, minimize state changes

Example final API:

```rust
// Menu item with full styling
let menu_text = text_renderer.create_buffer("EQUIPMENT", 48.0, 52.0);
let instances = text_renderer.prepare_buffer_styled(
    &menu_text, atlas, queue,
    [100.0, 200.0],
    TextStyle::new()
        .fill(Color::WHITE)
        .outline(Color::rgb(0.1, 0.1, 0.2), 2.0)
        .shadow(Color::rgba(0, 0, 0, 0.5), [3.0, 3.0])
        .transform(TextTransform::italic(-0.2))
);

// Paint splatter overlay
let splatter = QuadInstance::new()
    .at(50.0, 150.0)
    .size(300.0, 100.0)
    .texture(splatter_texture, 1.0)
    .blend_mode(BlendMode::Screen)
    .z_order(5);
```
