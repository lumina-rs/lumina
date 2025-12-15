# Handover: Extend Headless Renderer for Text

## Goal

Extend the headless rendering infrastructure to support text rendering (both raster and SDF), enabling:
1. Automated visual debugging without manual screenshots
2. Golden image tests for text rendering
3. CI pipeline validation of text output

## Current State

### What Exists

`src/backend/headless.rs` provides `HeadlessContext` that:
- Creates a GPU context without a window
- Renders `QuadInstance` via `SdfPipeline`
- Reads pixels back from GPU
- Can save to PNG via the `image` crate

`examples/render_to_png.rs` demonstrates usage:
```rust
let config = HeadlessConfig::new(400, 300);
let mut ctx = HeadlessContext::new(config).await?;
ctx.render(&quad_instances, wgpu::Color::WHITE);
let pixels = ctx.read_pixels();
// Save with image crate
```

### What's Missing

1. **Text pipeline support** - No `TextPipeline`, `StyledTextPipeline`, or `SdfTextPipeline`
2. **Glyph atlas management** - Need to create and populate atlases in headless mode
3. **Text renderer integration** - Need `TextRenderer` with font system

## Implementation Plan

### Phase 1: Add Raster Text Support

#### Step 1.1: Add text pipelines to HeadlessContext

```rust
// In src/backend/headless.rs
pub struct HeadlessContext {
    // Existing fields...
    device: wgpu::Device,
    queue: wgpu::Queue,
    render_target: RenderTarget,
    sdf_pipeline: SdfPipeline,
    instance_buffer: wgpu::Buffer,

    // New fields for text
    text_pipeline: Option<TextPipeline>,
    styled_text_pipeline: Option<StyledTextPipeline>,
    text_instance_buffer: Option<wgpu::Buffer>,
}
```

#### Step 1.2: Add text rendering method

```rust
impl HeadlessContext {
    /// Renders text instances to the render target.
    pub fn render_text(
        &mut self,
        instances: &[TextInstance],
        atlas_bind_group: &wgpu::BindGroup,
        clear: bool,
    ) {
        // Similar to render() but uses TextPipeline
    }

    /// Renders styled text instances.
    pub fn render_styled_text(
        &mut self,
        instances: &[StyledTextInstance],
        atlas_bind_group: &wgpu::BindGroup,
        clear: bool,
    ) {
        // Uses StyledTextPipeline
    }
}
```

#### Step 1.3: Create helper for atlas bind group

```rust
impl HeadlessContext {
    /// Creates a bind group for a glyph atlas texture.
    pub fn create_text_atlas_bind_group(&self, atlas: &GlyphAtlas) -> wgpu::BindGroup {
        self.text_pipeline
            .as_ref()
            .expect("text pipeline not initialized")
            .create_atlas_bind_group(&self.device, atlas.texture_view())
    }
}
```

### Phase 2: Add SDF Text Support

#### Step 2.1: Add SDF text pipeline (feature-gated)

```rust
// In src/backend/headless.rs
#[cfg(feature = "text-sdf")]
use crate::backend::pipelines::SdfTextPipeline;
#[cfg(feature = "text-sdf")]
use crate::text::SdfAtlas;

pub struct HeadlessContext {
    // ... existing fields ...

    #[cfg(feature = "text-sdf")]
    sdf_text_pipeline: Option<SdfTextPipeline>,
}
```

#### Step 2.2: Add SDF text rendering method

```rust
#[cfg(feature = "text-sdf")]
impl HeadlessContext {
    /// Renders SDF text instances.
    pub fn render_sdf_text(
        &mut self,
        instances: &[SdfTextInstance],
        atlas_bind_group: &wgpu::BindGroup,
        atlas_size: u32,
        sdf_range: f32,
        clear: bool,
    ) {
        let pipeline = self.sdf_text_pipeline
            .as_ref()
            .expect("SDF text pipeline not initialized");

        // Update uniforms
        let uniforms = SdfTextUniforms::new(
            [self.width as f32, self.height as f32],
            [atlas_size as f32, atlas_size as f32],
            sdf_range,
        );
        pipeline.update_uniforms(&self.queue, &uniforms);

        // Render similar to other render methods
    }

    /// Creates a bind group for an SDF atlas texture.
    pub fn create_sdf_atlas_bind_group(&self, atlas: &SdfAtlas) -> wgpu::BindGroup {
        self.sdf_text_pipeline
            .as_ref()
            .expect("SDF text pipeline not initialized")
            .create_atlas_bind_group(&self.device, atlas.texture_view())
    }
}
```

### Phase 3: Create Convenience API

#### Step 3.1: High-level text rendering helper

```rust
/// Helper struct for headless text rendering.
pub struct HeadlessTextRenderer {
    ctx: HeadlessContext,
    text_renderer: TextRenderer,
    glyph_atlas: GlyphAtlas,
    atlas_bind_group: wgpu::BindGroup,
    #[cfg(feature = "text-sdf")]
    sdf_atlas: SdfAtlas,
    #[cfg(feature = "text-sdf")]
    sdf_generator: SdfGenerator,
    #[cfg(feature = "text-sdf")]
    sdf_atlas_bind_group: wgpu::BindGroup,
}

impl HeadlessTextRenderer {
    pub async fn new(width: u32, height: u32) -> Result<Self, HeadlessError> {
        // Create context and all necessary resources
    }

    /// Renders raster text and returns pixels.
    pub fn render_raster_text(
        &mut self,
        text: &str,
        font_size: f32,
        position: [f32; 2],
        color: [f32; 4],
    ) -> Vec<u8> {
        let buffer = self.text_renderer.create_buffer(text, font_size, font_size * 1.2);
        let instances = self.text_renderer.prepare_buffer(
            &buffer,
            &mut self.glyph_atlas,
            self.ctx.queue(),
            position,
            color,
        );
        self.ctx.render_text(&instances, &self.atlas_bind_group, true);
        self.ctx.read_pixels()
    }

    #[cfg(feature = "text-sdf")]
    /// Renders SDF text and returns pixels.
    pub fn render_sdf_text(
        &mut self,
        text: &str,
        font_size: f32,
        target_size: f32,
        position: [f32; 2],
        color: [f32; 4],
    ) -> Vec<u8> {
        let buffer = self.text_renderer.create_buffer(text, font_size, font_size * 1.2);
        let instances = self.text_renderer.prepare_buffer_sdf(
            &buffer,
            &mut self.sdf_atlas,
            &self.sdf_generator,
            self.ctx.queue(),
            position,
            color,
            target_size,
        );
        self.ctx.render_sdf_text(
            &instances,
            &self.sdf_atlas_bind_group,
            self.sdf_atlas.size(),
            self.sdf_generator.range(),
            true,
        );
        self.ctx.read_pixels()
    }

    /// Saves current render target to PNG.
    pub fn save_png(&self, path: &str) -> Result<(), HeadlessError> {
        let pixels = self.ctx.read_pixels();
        let (w, h) = self.ctx.dimensions();
        image::save_buffer(path, &pixels, w, h, image::ColorType::Rgba8)
            .map_err(|e| HeadlessError::ImageError(e.to_string()))
    }
}
```

### Phase 4: Create Debug Example

#### Step 4.1: Create `examples/sdf_text_debug.rs`

```rust
//! Debug tool for SDF text positioning.
//!
//! Renders both raster and SDF text side-by-side to PNG for comparison.
//!
//! Run: cargo run --example sdf_text_debug --features text-sdf

use lumina::HeadlessTextRenderer;

fn main() {
    pollster::block_on(run());
}

async fn run() {
    let mut renderer = HeadlessTextRenderer::new(800, 400)
        .await
        .expect("Failed to create renderer");

    // Test cases
    let test_strings = [
        "Hello",
        "Resolution Independent",
        "ABCDEFGHIJ",
        "The quick brown fox",
    ];

    for (i, text) in test_strings.iter().enumerate() {
        let y = 50.0 + i as f32 * 80.0;

        // Render raster on left
        renderer.render_raster_text(text, 24.0, [50.0, y], [1.0, 1.0, 1.0, 1.0]);
        renderer.save_png(&format!("debug_raster_{}.png", i));

        // Render SDF on right
        renderer.render_sdf_text(text, 24.0, 24.0, [450.0, y], [1.0, 1.0, 1.0, 1.0]);
        renderer.save_png(&format!("debug_sdf_{}.png", i));

        // Render both side-by-side
        // ... composite both renders
    }

    println!("Debug images saved to current directory");
}
```

## Files to Modify/Create

| File | Action | Description |
|------|--------|-------------|
| `src/backend/headless.rs` | Modify | Add text pipeline support |
| `src/backend/mod.rs` | Modify | Export new types if needed |
| `src/lib.rs` | Modify | Re-export `HeadlessTextRenderer` |
| `examples/sdf_text_debug.rs` | Create | Debug tool for visual comparison |

## Dependencies

Already available in `Cargo.toml`:
- `image` crate for PNG saving
- `pollster` for blocking on async

## Testing Strategy

1. **Unit tests**: Verify pipelines initialize correctly in headless mode
2. **Integration test**: Render known text, compare pixel output
3. **Golden image tests**: Store reference PNGs, compare against new renders

```rust
#[test]
fn test_headless_sdf_text() {
    let mut renderer = pollster::block_on(HeadlessTextRenderer::new(200, 100)).unwrap();
    let pixels = renderer.render_sdf_text("Hi", 32.0, 32.0, [10.0, 50.0], [1.0, 1.0, 1.0, 1.0]);

    // Verify non-empty output
    assert!(pixels.iter().any(|&p| p != 0));

    // Could compare against golden image
    // assert_eq!(pixels, load_golden("test_hi.png"));
}
```

## Estimated Effort

| Phase | Complexity | Notes |
|-------|------------|-------|
| Phase 1 (Raster text) | Low | Mostly copy-paste from existing render() |
| Phase 2 (SDF text) | Low | Similar to Phase 1, feature-gated |
| Phase 3 (Convenience API) | Medium | Need to manage multiple resources |
| Phase 4 (Debug example) | Low | Straightforward usage of API |

## Success Criteria

1. `cargo run --example sdf_text_debug --features text-sdf` produces PNG files
2. PNG files can be read by Claude for visual analysis
3. Raster text in PNG looks correct (baseline validation)
4. SDF text positioning issues are visible in PNG for debugging
