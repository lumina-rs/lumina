# Add Polygon SDF Masking to Material Shader (Star Shape Fix)

## Context

The star shape (shape_type=2, Polygon) shows a rectangular backdrop blur region because the material shader can't compute polygon SDFs — it has no access to vertex data.

## Approach

Add the polygon storage buffer as a new binding in the material pipeline. Rename the current `blue_noise_bind_group` (Group 2) to `auxiliary_bind_group` — it becomes "auxiliary compositing data" containing both blue noise (dithering) and polygon shape data (masking). Zero uniform bloat, efficient shared GPU access.

**Data flow:**
- `QuadInstance.polygon_id` → `BackdropRegion.polygon_id` → `MaterialUniforms.polygon_id` → shader reads `polygons[polygon_id]`
- `QuadInstance.vertex_count` → `BackdropRegion.vertex_count` → `MaterialUniforms.vertex_count` → shader passes to `sd_polygon_general()`

## Changes

### 1. `src/backend/pipelines/material.rs` — MaterialUniforms

- Replace `_reserved: f32` (offset 60) with `polygon_id: f32`
- Add `vertex_count: f32` + `_pad2: [f32; 2]` at end (struct: 144 → 160 bytes, still under 256 alignment)
- Update `ALIGNED_UNIFORM_SIZE` comment (no actual value change — 160 rounds to 256)
- Update `Default` impl and `from_config()`

### 2. `src/backend/pipelines/material.rs` — MaterialPipeline (bind group rename + polygon binding)

**Rename fields:**
- `blue_noise_bind_group_layout` → `auxiliary_bind_group_layout`
- `blue_noise_bind_group` → `auxiliary_bind_group`
- `blue_noise_texture` → `blue_noise_texture` (keep — it's specifically the blue noise texture)
- Add field: `blue_noise_sampler: wgpu::Sampler` (store for bind group recreation)
- Add field: `default_polygon_buffer: wgpu::Buffer` (144-byte empty buffer for initialization)

**Update `auxiliary_bind_group_layout`** (was `blue_noise_bind_group_layout`):
- binding 0: blue_noise_texture (unchanged)
- binding 1: blue_noise_sampler (unchanged)
- binding 2: polygon storage buffer (NEW — `BufferBindingType::Storage { read_only: true }`)

**Update `new()`:**
- Create `default_polygon_buffer` (144 bytes, `PolygonData::DEFAULT`)
- Create initial `auxiliary_bind_group` with default polygon buffer at binding 2
- Store `blue_noise_sampler` and `auxiliary_bind_group_layout` for later rebuild

**Add method:**
```rust
pub fn update_polygon_buffer(&mut self, device: &wgpu::Device, polygon_buffer: &wgpu::Buffer)
```
Recreates `auxiliary_bind_group` with the actual polygon buffer (bindings 0+1 from stored blue noise, binding 2 from provided buffer).

**Update all `set_bind_group(2, ...)` calls** — reference `self.auxiliary_bind_group` instead of `self.blue_noise_bind_group`.

### 3. `src/compositor/backdrop.rs` — BackdropRegion

- Add `pub polygon_id: u32` and `pub vertex_count: u8`
- Default to 0 in all constructors
- `from_quad()` captures `quad.polygon_id` and `quad.vertex_count()`

### 4. `src/compositor/render/mod.rs` — Auto-backdrop + uniform upload

- Auto-backdrop: set polygon_id/vertex_count on BackdropRegion from quad
- Uniform upload: set `uniform.polygon_id = region.polygon_id as f32` and `uniform.vertex_count = region.vertex_count as f32`

### 5. `src/compositor/compositor.rs` — Polygon buffer sync

After existing polygon sync in `render()`, also update material pipeline:
```rust
if poly_sync.needs_bind_group_rebuild() {
    if let Some(ref mut material_pipeline) = resources.material_pipeline {
        material_pipeline.update_polygon_buffer(&device, resources.polygons.gpu_buffer());
    }
}
```

### 6. `src/backend/shaders/material.wgsl` — Shader

**MaterialUniforms struct update:**
- `_reserved` → `polygon_id: f32`
- Add: `vertex_count: f32, _pad2a: f32, _pad2b: f32, _pad2c: f32`

**Add polygon storage buffer declaration:**
```wgsl
struct PolygonData {
    verts_01: vec4<f32>, verts_23: vec4<f32>, verts_45: vec4<f32>,
    verts_67: vec4<f32>, verts_89: vec4<f32>, verts_ab: vec4<f32>,
    radii_0: vec4<f32>, radii_1: vec4<f32>, radii_2: vec4<f32>,
}
@group(2) @binding(2)
var<storage, read> polygons: array<PolygonData>;
```

**Copy from `sdf.wgsl`:**
- `get_polygon_vertices()` (adapted to read from storage buffer)
- `get_polygon_radii()` (adapted)
- `sd_polygon_general()` (Inigo Quilez winding-number SDF)
- `sd_polygon_rounded()` (with per-vertex corner rounding)

**Update `sdf_for_shape()`:**
- Add shape_type==2 branch: read polygon_id/vertex_count from uniforms, fetch vertices from storage buffer, call `sd_polygon_rounded()`

### 7. Test updates

- Add `polygon_id: 0, vertex_count: 0` to all `BackdropRegion` struct literals in `plans.rs` and `backdrop.rs` tests

## Files Modified

| File | Change |
|------|--------|
| `src/backend/pipelines/material.rs` | Rename blue_noise→auxiliary; add polygon buffer binding; add polygon_id/vertex_count to uniforms; add update_polygon_buffer() |
| `src/backend/shaders/material.wgsl` | Add PolygonData + storage buffer; add polygon SDF functions; update sdf_for_shape() |
| `src/compositor/backdrop.rs` | Add polygon_id + vertex_count to BackdropRegion |
| `src/compositor/render/mod.rs` | Thread polygon_id + vertex_count |
| `src/compositor/compositor.rs` | Update material pipeline on polygon sync |
| `src/compositor/render/plans.rs` | Update test literals |

## Verification

1. `cargo test --features testing --lib` — all tests pass
2. `cargo run --release --example liquid_glass_demo` — press 4 (Star):
   - Star should show star-shaped blur region
   - Squircle, circle, capsule unaffected
