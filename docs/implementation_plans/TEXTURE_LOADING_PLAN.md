# Texture Loading Implementation Plan

> **Status:** Core COMPLETE. Advanced features NOT STARTED (GPU mipmaps, animated textures, atlas packing, HDR textures).
>
> **Core Features:** ✅ Complete - see `src/backend/textures.rs`
>
> **This document:** Planned advanced features (4 features, ~28-36 hours total)

---

## Planned Features (Priority Order)

### 1. GPU Mipmap Generation

**Problem:** CPU mipmap generation takes ~2ms for 1024×1024. For dynamic textures updating every frame, this is significant.

**Solution:** Compute shader mipmap generation (~0.2ms for 1024×1024).

**Design Decisions:**

| Decision | Choice | Rationale |
|----------|--------|-----------|
| Filter | Bilinear (hardware sampler) | Industry standard, 10× faster than CPU Lanczos, imperceptible quality difference for UI |
| API | Both auto + explicit | Static textures use `MipmapMode::Gpu` at load; dynamic textures call `regenerate_mipmaps_gpu()` after updates |
| Enum design | Simple 3-variant | No filter configurability needed |

**API:**

```rust
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MipmapMode {
    #[default]
    None,
    /// CPU-side generation (Lanczos3). Higher quality, ~2ms/1024².
    Cpu,
    /// GPU compute shader (bilinear). Fast, ~0.2ms/1024².
    Gpu,
}

// Static: automatic at load
let icon = textures.load_png_with_options(&device, &queue, layout, bytes, label,
    TextureOptions { mipmaps: MipmapMode::Gpu }
)?;

// Dynamic: explicit after update
textures.update(&queue, visualizer_tex, &pixels)?;
textures.regenerate_mipmaps_gpu(&mut encoder, visualizer_tex)?;
```

**Effort:** 4-6 hours

---

### 2. Animated Texture Sequences

**Problem:** Sprite animations require CPU timing and texture switching per animation per frame.

**Solution:** Store frames in TextureArray, let GPU handle timing via shader.

**Design Decisions:**

| Decision | Choice | Rationale |
|----------|--------|-----------|
| Storage | TextureArray layers | Simple indexing, existing infrastructure, frames typically uniform size |
| Timing | Hybrid (shader default + CPU override) | Zero-cost mass animations, with opt-in control for synced/interactive cases |
| Loop modes | 4 modes | All ~same shader cost, covers standard use cases |

**API:**

```rust
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LoopMode {
    #[default]
    Loop,
    PingPong,
    Once,
    OnceAndHold,
}

let animation = AnimatedTexture::new(&device, layout, AnimationConfig {
    frame_size: (64, 64),
    frame_count: 30,
    fps: 24.0,
    loop_mode: LoopMode::PingPong,
});

// Upload frames
animation.load_frames(&queue, &frame_data)?;

// Instance data
struct AnimatedInstance {
    // ... position, size, etc
    animation_id: u32,
    frame_override: i32,  // -1 = shader timing, >=0 = explicit frame
}

// Shader computes: frame = (time * fps) % frame_count
// Unless frame_override >= 0, then uses that directly
```

**Effort:** 6-8 hours

---

### 3. Runtime Atlas Packing

**Problem:** Many small textures (icons, emojis) each require bind group switches.

**Solution:** Automatic bin-packing into atlas textures at runtime.

**Design Decisions:**

| Decision | Choice | Rationale |
|----------|--------|-----------|
| Algorithm | MaxRects | ~95% efficiency, insert time (~15μs/icon) is negligible at load time |
| Growth | Fixed size | Simple, predictable VRAM; auto-grow can be added later if needed |
| Removal | None for v1 | Atlases cheap to recreate; swap entire atlas for theme changes |
| Region reference | Direct UV coordinates | Simple, no indirection; UVs stable since no resize/defrag |

**API:**

```rust
pub struct AtlasRegion {
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
}

let atlas = DynamicAtlas::new(&device, 2048, 2048, Some("Icons"));

let sword = atlas.add(&queue, 32, 32, &sword_pixels)?;
let shield = atlas.add(&queue, 32, 32, &shield_pixels)?;

// Use directly in quad
QuadInstance::new(x, y, 32.0, 32.0)
    .texture_region(atlas.texture_id(), sword)

// On atlas full
match atlas.add(&queue, w, h, &pixels) {
    Ok(region) => { /* use region */ }
    Err(AtlasError::Full) => { /* create new atlas */ }
}

// Theme switch: replace entire atlas
let old = std::mem::replace(&mut self.icons, DynamicAtlas::new(&device, 2048, 2048, None));
drop(old);
```

**Effort:** 8-10 hours

---

### 4. HDR Texture Pipeline

**Problem:** HDR displays are mainstream; UI frameworks still think in 8-bit sRGB.

**Solution:** Full HDR pipeline - loading, tone mapping, and HDR surface output.

**Design Decisions:**

| Decision | Choice | Rationale |
|----------|--------|-----------|
| Surface modes | SDR + HDR10 | Covers ~95% of HDR users; add scRGB/P3 when requested |
| Tone mapping | ACES + None | Industry standard, well-tested; AgX adoption is minimal |
| File formats | HDR + PNG16 | Zero new deps (image crate supports both); add EXR when requested |

**API:**

```rust
pub enum HdrMode {
    /// Standard 8-bit sRGB (default)
    Sdr,
    /// HDR10 (Rec.2020 + PQ). Windows, macOS, Linux Wayland.
    Hdr10,
}

pub enum ToneMapping {
    /// No tone mapping (for HDR output)
    None,
    /// ACES filmic (default for SDR output)
    #[default]
    Aces,
}

// Load HDR texture
let hdr_tex = textures.load_hdr(&device, &queue, layout, hdr_bytes, HdrOptions {
    tone_mapping: ToneMapping::Aces,
})?;

// Configure HDR output
renderer.configure_surface(SurfaceConfig {
    hdr_mode: HdrMode::Hdr10,
});
```

**Effort:** 10-12 hours

---

## Cut Features

### ~~Priority Texture Streaming~~

**Reason:** 12-16 hours for a single persona (Sarah/Web). Users can manage texture loading priorities themselves with existing primitives. If demand emerges, can revisit with simplified scope (budget-only, no async decode).

### ~~Sparse Virtual Textures~~

**Reason:** High complexity (20-30+ hours) for niche use cases. Most "huge image" UI needs (maps, dashboards) are better served by tile-based loading with existing primitives. Users needing true gigapixel viewing typically use specialized libraries (OpenSeadragon, libvips).

---

## Implementation Order

| Priority | Feature | Effort | Cumulative | Personas |
|----------|---------|--------|------------|----------|
| 1 | GPU Mipmap Generation | 4-6h | 4-6h | Alex, Marcus |
| 2 | Animated Texture Sequences | 6-8h | 10-14h | Marcus, Alex, Ravi |
| 3 | Runtime Atlas Packing | 8-10h | 18-24h | Elias, Alex, Ravi |
| 4 | HDR Texture Pipeline | 10-12h | 28-36h | Marcus, Alex |

---

## References

- [wgpu Texture Arrays](https://docs.rs/wgpu/latest/wgpu/struct.TextureDescriptor.html)
- [MaxRects Algorithm](http://pds25.egloos.com/pds/201504/21/98/RectangleBinPack.pdf)
- [ACES Tone Mapping](https://github.com/TheRealMJP/BakingLab/blob/master/BakingLab/ACES.hlsl)
- [HDR10 in wgpu](https://docs.rs/wgpu/latest/wgpu/enum.PresentMode.html)
