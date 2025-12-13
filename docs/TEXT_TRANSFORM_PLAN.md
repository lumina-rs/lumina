# Text Shader Transform Extension Plan

This document outlines the implementation plan for adding affine transforms (skew, rotation, scale) to Lumina's text rendering pipeline, enabling stylized text effects like italic/oblique styling without requiring italic font variants.

## Motivation

The stylized menu demo requires text with heavy italic/skew effects for unselected menu items (similar to Atlus game menus). Currently, the text shader renders glyphs without any transform support, limiting stylistic possibilities.

## Current Architecture

### TextInstance (buffers.rs)
```rust
pub struct TextInstance {
    pub position: [f32; 2],  // Top-left corner
    pub size: [f32; 2],      // Glyph dimensions
    pub uv: [f32; 4],        // Atlas UV coordinates
    pub color: [f32; 4],     // RGBA color
}
// Total: 48 bytes per instance
```

### Text Shader (text.wgsl)
- Simple vertex shader: positions quad at `position + vertex * size`
- No transform support
- Fragment shader samples glyph atlas and applies color

### Reference: SDF Shader Transform Pattern
The SDF shader already implements affine transforms via `transform_style`:
```wgsl
fn build_transform(skew_x: f32, rotation: f32) -> mat2x2<f32> {
    // Rotation + shear matrix composition
}
```

---

## Implementation Plan

### Phase 1: Extend TextInstance

**File:** `src/backend/buffers.rs`

Add transform parameters to TextInstance:

```rust
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct TextInstance {
    /// Position [x, y] in pixels (top-left corner)
    pub position: [f32; 2],
    /// Size [width, height] in pixels
    pub size: [f32; 2],
    /// UV coordinates [u0, v0, u1, v1] for atlas sampling
    pub uv: [f32; 4],
    /// Text color [r, g, b, a]
    pub color: [f32; 4],
    /// Transform parameters [skew_x, rotation, scale_x, scale_y]
    /// - skew_x: Horizontal shear factor (e.g., -0.3 for italic)
    /// - rotation: Rotation in radians
    /// - scale_x: Horizontal scale (1.0 = normal)
    /// - scale_y: Vertical scale (1.0 = normal)
    pub transform: [f32; 4],
    /// Transform origin offset from position [offset_x, offset_y, _, _]
    /// Allows transforms around text baseline or center
    pub origin: [f32; 4],
}
// New total: 80 bytes per instance (was 48)
```

**Vertex Layout Update:**
```rust
impl TextInstance {
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            // position - location 2
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 2,
            },
            // size - location 3
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 8,
                shader_location: 3,
            },
            // uv - location 4
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 4,
            },
            // color - location 5
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 5,
            },
            // transform - location 6 (NEW)
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 48,
                shader_location: 6,
            },
            // origin - location 7 (NEW)
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 64,
                shader_location: 7,
            },
        ],
    };
}
```

**Builder Methods:**
```rust
impl TextInstance {
    /// Sets the skew/shear factor for italic effect.
    /// Negative values skew left (standard italic), positive skew right.
    #[inline]
    pub const fn skew(mut self, skew_x: f32) -> Self {
        self.transform[0] = skew_x;
        self
    }

    /// Sets rotation in radians.
    #[inline]
    pub const fn rotation(mut self, radians: f32) -> Self {
        self.transform[1] = radians;
        self
    }

    /// Sets scale factors.
    #[inline]
    pub const fn scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.transform[2] = scale_x;
        self.transform[3] = scale_y;
        self
    }

    /// Sets the transform origin offset from position.
    /// Use (0, line_height) to transform around baseline.
    #[inline]
    pub const fn transform_origin(mut self, offset_x: f32, offset_y: f32) -> Self {
        self.origin[0] = offset_x;
        self.origin[1] = offset_y;
        self
    }
}
```

---

### Phase 2: Update Text Shader

**File:** `src/backend/shaders/text.wgsl`

```wgsl
// Text rendering shader with transform support.

struct Uniforms {
    viewport_size: vec2<f32>,
    _padding: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;

@group(1) @binding(0)
var glyph_atlas: texture_2d<f32>;

@group(1) @binding(1)
var glyph_sampler: sampler;

struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
}

struct InstanceInput {
    @location(2) inst_position: vec2<f32>,
    @location(3) inst_size: vec2<f32>,
    @location(4) inst_uv: vec4<f32>,
    @location(5) inst_color: vec4<f32>,
    @location(6) inst_transform: vec4<f32>,  // [skew_x, rotation, scale_x, scale_y]
    @location(7) inst_origin: vec4<f32>,     // [origin_x, origin_y, _, _]
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}

// Build 2D affine transform matrix
fn build_transform(skew_x: f32, rotation: f32, scale: vec2<f32>) -> mat2x2<f32> {
    let cos_r = cos(rotation);
    let sin_r = sin(rotation);

    // Scale matrix
    let scale_mat = mat2x2<f32>(
        vec2<f32>(scale.x, 0.0),
        vec2<f32>(0.0, scale.y)
    );

    // Rotation matrix
    let rot = mat2x2<f32>(
        vec2<f32>(cos_r, sin_r),
        vec2<f32>(-sin_r, cos_r)
    );

    // Shear/skew matrix (horizontal shear)
    let shear = mat2x2<f32>(
        vec2<f32>(1.0, 0.0),
        vec2<f32>(skew_x, 1.0)
    );

    // Combined: scale -> shear -> rotate
    return rot * shear * scale_mat;
}

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    var out: VertexOutput;

    // Unpack transform parameters
    let skew_x = instance.inst_transform.x;
    let rotation = instance.inst_transform.y;
    let scale = vec2<f32>(
        select(1.0, instance.inst_transform.z, instance.inst_transform.z != 0.0),
        select(1.0, instance.inst_transform.w, instance.inst_transform.w != 0.0)
    );

    // Transform origin (offset from position)
    let origin = instance.inst_origin.xy;

    // Check if any transform is applied
    let has_transform = abs(skew_x) > 0.001 || abs(rotation) > 0.001 ||
                        abs(scale.x - 1.0) > 0.001 || abs(scale.y - 1.0) > 0.001;

    var pixel_pos: vec2<f32>;

    if has_transform {
        // Build transform matrix
        let transform = build_transform(skew_x, rotation, scale);

        // Local position relative to origin
        let local = vertex.position * instance.inst_size - origin;

        // Apply transform around origin
        let transformed = transform * local + origin;

        // Final position
        pixel_pos = instance.inst_position + transformed;
    } else {
        // Fast path: no transform
        pixel_pos = instance.inst_position + vertex.position * instance.inst_size;
    }

    // Convert to NDC
    let ndc = vec2<f32>(
        (pixel_pos.x / uniforms.viewport_size.x) * 2.0 - 1.0,
        1.0 - (pixel_pos.y / uniforms.viewport_size.y) * 2.0
    );

    out.clip_position = vec4<f32>(ndc, 0.0, 1.0);

    // Interpolate UV coordinates
    out.uv = mix(
        instance.inst_uv.xy,
        instance.inst_uv.zw,
        vertex.uv
    );

    out.color = instance.inst_color;

    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let glyph_alpha = textureSample(glyph_atlas, glyph_sampler, in.uv).r;
    return vec4<f32>(in.color.rgb, in.color.a * glyph_alpha);
}
```

---

### Phase 3: Update TextRenderer API

**File:** `src/text/mod.rs`

Add transform parameters to `prepare_buffer`:

```rust
/// Text transform options for stylized rendering.
#[derive(Debug, Clone, Copy, Default)]
pub struct TextTransform {
    /// Horizontal skew/shear factor (e.g., -0.3 for italic)
    pub skew: f32,
    /// Rotation in radians
    pub rotation: f32,
    /// Scale factors (1.0 = normal)
    pub scale: (f32, f32),
}

impl TextTransform {
    /// Creates a new transform with default values (no transformation).
    pub const fn new() -> Self {
        Self {
            skew: 0.0,
            rotation: 0.0,
            scale: (1.0, 1.0),
        }
    }

    /// Creates an italic/skewed transform.
    pub const fn italic(skew: f32) -> Self {
        Self {
            skew,
            rotation: 0.0,
            scale: (1.0, 1.0),
        }
    }
}

impl TextRenderer {
    /// Prepares text for rendering with optional transforms.
    pub fn prepare_buffer_with_transform(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
        transform: TextTransform,
    ) -> Vec<TextInstance> {
        // ... existing glyph preparation logic ...

        // For each glyph, apply transform parameters:
        instances.push(TextInstance {
            position: [glyph_x, glyph_y],
            size: [glyph_w, glyph_h],
            uv: [uv.u0, uv.v0, uv.u1, uv.v1],
            color,
            transform: [transform.skew, transform.rotation, transform.scale.0, transform.scale.1],
            origin: [0.0, line_height, 0.0, 0.0], // Transform around baseline
        });
    }

    /// Convenience method: prepare buffer with italic skew.
    pub fn prepare_buffer_italic(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
        skew: f32,
    ) -> Vec<TextInstance> {
        self.prepare_buffer_with_transform(
            buffer, atlas, queue, position, color,
            TextTransform::italic(skew),
        )
    }
}
```

---

### Phase 4: Update Compositor

**File:** `src/compositor/mod.rs`

No changes needed if `render_text` uses the same instance buffer pattern. The compositor already handles the TextInstance buffer generically.

---

## Usage Example

```rust
// In stylized menu demo:
for (i, item) in MENU_ITEMS.iter().enumerate() {
    let is_selected = i == menu_state.selected;

    let text_buffer = text_renderer.create_buffer(item.label, font_size, line_height);

    let instances = if is_selected {
        // Selected: no transform, black text
        text_renderer.prepare_buffer(
            &text_buffer, atlas, queue,
            [x, y], [0.0, 0.0, 0.0, 1.0],
        )
    } else {
        // Unselected: italic skew, white text
        text_renderer.prepare_buffer_italic(
            &text_buffer, atlas, queue,
            [x, y], [0.9, 0.9, 0.9, opacity],
            -0.35, // Heavy italic skew
        )
    };

    text_instances.extend(instances);
}
```

---

## Memory Impact

| Version | TextInstance Size | 1000 glyphs |
|---------|------------------|-------------|
| Current | 48 bytes | 48 KB |
| Extended | 80 bytes | 80 KB |

The 67% increase in per-instance memory is acceptable for the added flexibility. For text-heavy applications, consider:
1. Using a separate "simple" text path for non-transformed text
2. Batching transformed and non-transformed text separately

---

## Performance Considerations

1. **Branch in shader**: The `has_transform` check allows fast-path for untransformed text
2. **Matrix multiplication**: Only 2x2 matrix ops, very cheap on GPU
3. **No texture changes**: Still single draw call for all text
4. **Memory bandwidth**: Slight increase from larger instances

---

## Testing Strategy

1. **Unit tests**: Verify TextInstance layout size and alignment
2. **Visual tests**: Compare transformed text against reference images
3. **Performance**: Benchmark with 10,000+ glyphs, transformed vs untransformed

---

## Migration Path

1. Add new fields with default values (no transform)
2. Existing code continues to work unchanged
3. Update demos/examples to showcase new capabilities
4. Document new API in CLAUDE.md

---

## Files to Modify

| File | Changes |
|------|---------|
| `src/backend/buffers.rs` | Extend TextInstance struct and layout |
| `src/backend/shaders/text.wgsl` | Add transform support to vertex shader |
| `src/text/mod.rs` | Add TextTransform struct and new prepare methods |
| `examples/stylized_menu_demo.rs` | Use italic transforms for unselected items |
| `CLAUDE.md` | Document new TextInstance fields |

---

## Future Enhancements

1. **Per-character transforms**: Allow different transforms per glyph for wave/bounce effects
2. **Animation support**: Add time-based transform modulation in shader
3. **Outline/stroke**: Add outline rendering for text (separate implementation)
4. **SDF text**: Render text as SDF for resolution-independent scaling with effects
