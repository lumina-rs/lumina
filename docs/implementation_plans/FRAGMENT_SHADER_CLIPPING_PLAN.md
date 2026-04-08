# Fragment-Shader Clipping: Replacing Hardware Scissor Rects

## Context

Window resize on macOS crashes with wgpu scissor rect validation errors. The root cause: wgpu's Metal backend reports `texture.width()` as the *configured* surface size, but the actual Metal drawable can be smaller during resize transitions (the CAMetalLayer drawable pool takes 2-3 frames to cycle). Every `set_scissor_rect` call using the configured size can exceed the actual render target, triggering a validation crash.

This is unfixable at the Lumina layer — wgpu provides no API to query the actual drawable size. Workarounds (settle counters, safe bounds clamping) either crash when the heuristic fails or render incorrectly by clamping the viewport too small.

The fix: move rectangular clipping from hardware scissor rects to per-instance fragment shader `discard`. The fragment shader checks `clip_position` against a per-instance `clip_rect`. No scissor rects means no validation against the render target size.

## Design

### Data Flow (current)

```
ClippedQuadGroup.clip_rect → physical pixels → set_scissor_rect(x, y, w, h)
                                              → crash if > actual render target
```

### Data Flow (proposed)

```
ClippedQuadGroup.clip_rect → physical pixels → instance.clip_rect field
                                              → fragment shader discard
                                              → no render target dependency
```

### Performance

| Metric | Current (scissor) | Proposed (fragment clip) |
|--------|-------------------|------------------------|
| Unclipped fragment cost | baseline | +4 comparisons (~0.4% of SDF shader) |
| Clipped fragment cost | not rasterized | 4 comparisons + discard |
| CPU per frame | 5-15 scissor state changes | 0 state changes |
| Instance memory | 112 bytes (quad) | 128 bytes (quad, power-of-2 aligned) |
| GPU bandwidth (1k quads) | 112 KB | 128 KB (+14%) |

Net: neutral to slightly positive. The 4 extra ALU per fragment is noise against the 100-500 ALU SDF shader. CPU savings from eliminating scissor management are real.

## Files to Modify

### Instance Structs — `src/backend/buffers.rs`

**QuadInstance** (112 → 128 bytes):
```rust
// Add after `exposure: f32`
pub clip_rect: [f32; 4],  // [x, y, width, height] in physical pixels
```
- New vertex attribute at **location 11**, format `Float32x4`, offset 112
- Locations 2-10 currently used; 11 is next free
- "No clip" sentinel: `[0.0, 0.0, 100_000.0, 100_000.0]`

**TextInstance** (96 → 112 bytes):
```rust
// Add after `z_index: [f32; 4]`
pub clip_rect: [f32; 4],
```
- New vertex attribute at **location 9**, format `Float32x4`, offset 96
- Currently uses locations 2-8

**StyledTextInstance** (176 → 192 bytes):
```rust
// Add after `z_index: [f32; 4]`
pub clip_rect: [f32; 4],
```
- New vertex attribute at **location 14**, format `Float32x4`, offset 176
- Currently uses locations 2-13

### SDF Shader — `src/backend/shaders/sdf.wgsl`

**InstanceInput** — add:
```wgsl
@location(11) inst_clip_rect: vec4<f32>,  // [x, y, w, h] physical pixels
```

**VertexOutput** — add:
```wgsl
@location(11) @interpolate(flat) clip_rect: vec4<f32>,
```

**vs_main** — pass through:
```wgsl
out.clip_rect = instance.inst_clip_rect;
```

**fs_main** — add at the very top, before material lookup and texture sample:
```wgsl
// Fragment-shader clipping — replaces hardware scissor rects.
// clip_position.xy is in framebuffer coordinates (physical pixels).
let frag = in.clip_position.xy;
let cr = in.clip_rect;
if frag.x < cr.x || frag.x >= cr.x + cr.z || frag.y < cr.y || frag.y >= cr.y + cr.w {
    discard;
}
```

This goes BEFORE the `textureSample` call. `discard` does not create non-uniform control flow — the invocation becomes a helper but continues executing. The `textureSample` that follows is still in uniform control flow per the WGSL spec.

### Text Shader — `src/backend/shaders/text.wgsl`

**InstanceInput** — add:
```wgsl
@location(9) inst_clip_rect: vec4<f32>,
```

**VertexOutput** — add:
```wgsl
@location(2) @interpolate(flat) clip_rect: vec4<f32>,
```

**vs_main** — pass through. **fs_main** — same discard pattern before `textureSample`.

### Styled Text Shader — `src/backend/shaders/styled_text.wgsl`

**InstanceInput** — add:
```wgsl
@location(14) inst_clip_rect: vec4<f32>,
```

**VertexOutput** — add:
```wgsl
@location(9) @interpolate(flat) clip_rect: vec4<f32>,
```

**vs_main** — pass through. **fs_main** — same discard pattern before any `textureSample`.

### Instance Population — `src/compositor/compositor.rs`

In `render_clipped_quads`, where `Quad` → `QuadInstance` conversion happens per group (~line 3389):

```rust
// For groups with clip_rect: convert to physical pixels
let phys_clip = match group.clip_rect {
    Some([x, y, w, h]) => [x * scale, y * scale, w * scale, h * scale],
    None => [0.0, 0.0, 100_000.0, 100_000.0], // no clip sentinel
};

// Set on each instance in the group
for instance in &mut instances {
    instance.clip_rect = phys_clip;
}
```

### Text Instance Population — `src/compositor/render/text.rs` and `src/compositor/compositor.rs`

When creating `TextInstance` / `StyledTextInstance` from `QueuedText`:

```rust
let clip_rect = match queued_text.clip_bounds {
    Some([x, y, w, h]) => [x * scale, y * scale, w * scale, h * scale],
    None => [0.0, 0.0, 100_000.0, 100_000.0],
};
instance.clip_rect = clip_rect;
```

### Scissor Rect Removal — `src/compositor/compositor.rs`, `src/compositor/render/text.rs`

Remove ALL `set_scissor_rect` calls that use `width`/`height` (the surface-derived values). This includes:

- **compositor.rs**: Lines ~3985, 4426, 4696, 4843, 4927, 6360, 6461, 6527 (full-viewport resets) AND the `clamp_scissor_rect` calls at ~4419, 4691, 4838, 4922, 6354, 6455, 6521 (clip-rect scissors)
- **render/text.rs**: Lines ~397, 404, 623, 630

All clipping is now handled by the fragment shader. The render pass default scissor (set by Metal to the actual attachment size) remains — no explicit scissor calls needed.

**Keep** the scissor calls in:
- `render/simple.rs` line 85 (damage-region optimization — uses small rects well within any render target)
- `render/mod.rs` line 845 (same — damage regions)
- RTT passes that use `tex_w`/`tex_h` (RTT textures have known correct sizes)

### Renderer Cleanup — `src/backend/renderer.rs`

Remove all resize workaround machinery:
- Remove `safe_scissor_bound`, `resize_settle`, `needs_reconfigure` fields
- Remove temporary `physical_size` clamping in `present()`
- Remove `safe_render_size` computation in `present()`
- Restore simple `surface.configure()` call in `resize()` (no deferral)
- Remove `render_target_size` parameter from `render_clipped_quads` — no longer needed
- Remove `clamp_scissor_rect` helper from `compositor/mod.rs` if no longer used

### Compositor Signature — `src/compositor/compositor.rs`

`render_clipped_quads` no longer needs `render_target_size` parameter:
```rust
// Before:
fn render_clipped_quads(&mut self, encoder, target, render_target_size: (u32, u32), groups, ...)
// After:
fn render_clipped_quads(&mut self, encoder, target, groups, ...)
```

The `width`/`height` used internally becomes simply `self.state.physical_size` — no clamping needed since it's only used for layout coordinate conversion, not scissor validation.

## Implementation Order

1. Add `clip_rect` field to all three instance structs + update LAYOUT
2. Update all three shaders (InstanceInput, VertexOutput, vs_main passthrough, fs_main discard)
3. Populate `clip_rect` during instance creation (quads and text)
4. Remove scissor rect calls from `render_clipped_quads` and text rendering
5. Remove `render_target_size` parameter and related plumbing
6. Remove resize workaround fields from Renderer
7. Update tests (size assertions, golden tests if instance layout changed)

## Verification

1. `cargo test --features testing --lib` — all unit tests pass
2. `cargo test --features testing` — integration tests pass
3. `cargo check --target wasm32-unknown-unknown` — WASM compiles
4. Manual test: run widgets demo, resize window larger then move cursor back in — no crash
5. Manual test: resize smaller, trigger dropdown overlay — renders correctly, no gray band
6. Manual test: scroll content in root scroll container — clipping works correctly
7. `cargo test --features testing -- --ignored` — golden tests pass (update baselines if instance layout changed)
