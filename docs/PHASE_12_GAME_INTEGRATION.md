# Phase 12: Game Engine Integration

**Goal:** First-class Bevy/game engine support for User Story 4 (Game UI Integrator).

**New Crates:** `lumina-bevy` (optional integration crate)

---

## 12.1: Document Shared WGPU Context Pattern

The key insight: Lumina and Bevy both use `wgpu`. When sharing a context, there's zero overhead.

**New File: `docs/GAME_INTEGRATION.md`**

```markdown
# Game Engine Integration Guide

## Shared WGPU Context

Lumina is designed to share a `wgpu::Device` and `wgpu::Queue` with your game engine.
This enables zero-copy, zero-context-switch UI rendering.

### Key Concepts

1. **Lumina doesn't own the window** - Your game engine handles windowing
2. **Lumina renders to a texture** - You composite this over your 3D scene
3. **Lumina shares GPU resources** - Same device, queue, and command encoders

### Basic Pattern

```rust
// Your game engine creates the device
let (device, queue) = /* game engine device */;

// Create Lumina compositor with shared device
let compositor = Compositor::from_device(device.clone(), queue.clone());

// In render loop:
// 1. Game renders 3D scene to texture_a
// 2. Lumina renders UI to texture_b (transparent background)
// 3. Compositor blends texture_b over texture_a
```

## Render-to-Texture API

Lumina provides explicit render target control:

```rust
// Create a render target texture
let ui_texture = device.create_texture(&wgpu::TextureDescriptor {
    label: Some("lumina_ui"),
    size: wgpu::Extent3d { width: 1920, height: 1080, depth_or_array_layers: 1 },
    format: wgpu::TextureFormat::Rgba8UnormSrgb,
    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    // ...
});

// Render UI to this texture
compositor.render_to_texture(
    &mut encoder,
    &ui_texture.create_view(&Default::default()),
    &quads,
)?;
```
```

---

## 12.2: Create Explicit Render-to-Texture API

**Additions to `src/compositor/mod.rs`:**

```rust
impl Compositor {
    /// Create a compositor from an existing wgpu device and queue
    /// Use this when integrating with a game engine that owns the GPU context
    pub fn from_device(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        width: u32,
        height: u32,
    ) -> Self {
        // Initialize pipelines with existing device
        let sdf_pipeline = SdfPipeline::new(&device, wgpu::TextureFormat::Rgba8UnormSrgb);
        let blur_pipeline = BlurPipeline::new(&device, wgpu::TextureFormat::Rgba8UnormSrgb);
        let blit_pipeline = BlitPipeline::new(&device, wgpu::TextureFormat::Rgba8UnormSrgb);

        Self {
            device,
            queue,
            width,
            height,
            sdf_pipeline,
            blur_pipeline,
            blit_pipeline,
            // No surface - we're rendering to textures
            surface: None,
            surface_texture: None,
            // ...
        }
    }

    /// Render quads to an external texture view
    /// The texture must have RENDER_ATTACHMENT usage
    pub fn render_to_view(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        quads: &[QuadInstance],
        clear_color: Option<Color>,
    ) -> Result<(), CompositorError> {
        // Update instance buffer
        self.sdf_pipeline.update_instances(&self.device, &self.queue, quads);

        // Create render pass
        let load_op = match clear_color {
            Some(color) => wgpu::LoadOp::Clear(wgpu::Color {
                r: color.r as f64,
                g: color.g as f64,
                b: color.b as f64,
                a: color.a as f64,
            }),
            None => wgpu::LoadOp::Load,  // Preserve existing content
        };

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("lumina_overlay"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });

        self.sdf_pipeline.render(&mut pass, quads.len() as u32);

        Ok(())
    }

    /// Render with backdrop blur effects to an external texture
    pub fn render_backdrop_to_view(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        background_texture: &wgpu::TextureView,  // Scene behind UI
        backdrop_quads: &[QuadInstance],
        overlay_quads: &[QuadInstance],
        config: &BackdropConfig,
    ) -> Result<(), CompositorError> {
        // 1. Blur the background where backdrop panels are
        // 2. Render backdrop panels with blurred background
        // 3. Render overlay quads on top
        // ...
        Ok(())
    }
}
```

---

## 12.3: Implement Overlay Compositor Mode

**New struct for overlay-specific configuration:**

```rust
/// Configuration for overlay/game UI mode
pub struct OverlayConfig {
    /// Texture format to use (must match game's format)
    pub format: wgpu::TextureFormat,
    /// Whether to use premultiplied alpha
    pub premultiplied_alpha: bool,
    /// Enable backdrop blur effects (requires background texture access)
    pub backdrop_enabled: bool,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            premultiplied_alpha: true,
            backdrop_enabled: false,
        }
    }
}

/// Overlay compositor for game engine integration
pub struct OverlayCompositor {
    inner: Compositor,
    config: OverlayConfig,
    // Cached render target
    ui_texture: Option<wgpu::Texture>,
    ui_view: Option<wgpu::TextureView>,
}

impl OverlayCompositor {
    pub fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        width: u32,
        height: u32,
        config: OverlayConfig,
    ) -> Self {
        let inner = Compositor::from_device(device.clone(), queue.clone(), width, height);

        // Create UI render target
        let ui_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lumina_overlay_target"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                 | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });

        let ui_view = ui_texture.create_view(&Default::default());

        Self {
            inner,
            config,
            ui_texture: Some(ui_texture),
            ui_view: Some(ui_view),
        }
    }

    /// Render UI and return the texture view for compositing
    pub fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        quads: &[QuadInstance],
    ) -> Result<&wgpu::TextureView, CompositorError> {
        let view = self.ui_view.as_ref().ok_or(CompositorError::NotInitialized)?;

        // Clear with transparent
        self.inner.render_to_view(
            encoder,
            view,
            quads,
            Some(Color::TRANSPARENT),
        )?;

        Ok(view)
    }

    /// Get the UI texture for use in game's compositor
    pub fn ui_texture_view(&self) -> Option<&wgpu::TextureView> {
        self.ui_view.as_ref()
    }

    /// Resize the overlay
    pub fn resize(&mut self, width: u32, height: u32) {
        // Recreate texture at new size
        // ...
    }
}
```

---

## 12.4: Input Event Passthrough API

**New File: `src/input/overlay.rs`**

```rust
//! Input handling for overlay UI
//!
//! In overlay mode, Lumina doesn't receive input directly.
//! The game engine processes input and forwards relevant events.

/// Input event for overlay UI
#[derive(Debug, Clone)]
pub enum OverlayInputEvent {
    /// Pointer moved to position (in UI coordinates)
    PointerMove { x: f32, y: f32 },
    /// Pointer button pressed
    PointerDown { x: f32, y: f32, button: PointerButton },
    /// Pointer button released
    PointerUp { x: f32, y: f32, button: PointerButton },
    /// Key pressed
    KeyDown { key: KeyCode, modifiers: Modifiers },
    /// Key released
    KeyUp { key: KeyCode, modifiers: Modifiers },
    /// Text input
    TextInput { text: String },
    /// Scroll wheel
    Scroll { x: f32, y: f32, delta_x: f32, delta_y: f32 },
}

#[derive(Debug, Clone, Copy)]
pub enum PointerButton {
    Primary,
    Secondary,
    Middle,
}

/// Input state for overlay
pub struct OverlayInputState {
    pointer_pos: (f32, f32),
    buttons_down: [bool; 3],
    hovered_element: Option<NodeId>,
    focused_element: Option<NodeId>,
}

impl OverlayInputState {
    pub fn new() -> Self {
        Self {
            pointer_pos: (0.0, 0.0),
            buttons_down: [false; 3],
            hovered_element: None,
            focused_element: None,
        }
    }

    /// Process an input event and return whether UI consumed it
    pub fn handle_event(
        &mut self,
        event: OverlayInputEvent,
        layout: &Layout,
    ) -> InputResult {
        match event {
            OverlayInputEvent::PointerMove { x, y } => {
                self.pointer_pos = (x, y);
                self.hovered_element = layout.node_at(x, y);

                if self.hovered_element.is_some() {
                    InputResult::Consumed
                } else {
                    InputResult::PassThrough
                }
            }
            OverlayInputEvent::PointerDown { x, y, button } => {
                if let Some(node) = layout.node_at(x, y) {
                    self.focused_element = Some(node);
                    InputResult::Consumed
                } else {
                    InputResult::PassThrough
                }
            }
            _ => InputResult::PassThrough,
        }
    }

    /// Check if pointer is over UI
    pub fn is_pointer_over_ui(&self) -> bool {
        self.hovered_element.is_some()
    }
}

/// Result of input processing
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputResult {
    /// UI consumed the input
    Consumed,
    /// Input should pass through to game
    PassThrough,
}
```

---

## 12.5: Create lumina-bevy Integration Crate

**New Crate: `crates/lumina-bevy/`**

**`crates/lumina-bevy/Cargo.toml`:**
```toml
[package]
name = "lumina-bevy"
version = "0.1.0"
edition = "2021"
description = "Bevy integration for Lumina UI compositor"

[dependencies]
lumina = { path = "../..", features = ["desktop"] }
bevy = { version = "0.15", default-features = false, features = [
    "bevy_render",
    "bevy_core_pipeline",
    "bevy_asset",
] }
```

**`crates/lumina-bevy/src/lib.rs`:**
```rust
//! Bevy integration for Lumina UI compositor
//!
//! # Usage
//!
//! ```rust
//! use bevy::prelude::*;
//! use lumina_bevy::LuminaPlugin;
//!
//! fn main() {
//!     App::new()
//!         .add_plugins(DefaultPlugins)
//!         .add_plugins(LuminaPlugin)
//!         .add_systems(Update, update_ui)
//!         .run();
//! }
//!
//! fn update_ui(mut lumina: ResMut<LuminaUI>) {
//!     lumina.clear();
//!     lumina.quad(100.0, 100.0, 200.0, 150.0)
//!         .color(Color::srgb(0.2, 0.6, 1.0))
//!         .corner_radius(12.0);
//! }
//! ```

use bevy::prelude::*;
use bevy::render::{
    render_graph::{RenderGraph, RenderLabel},
    render_resource::*,
    renderer::{RenderDevice, RenderQueue},
    Extract, Render, RenderApp, RenderSet,
};
use lumina::{Compositor, QuadInstance, Color as LuminaColor};
use std::sync::Arc;

/// Plugin that adds Lumina UI rendering to Bevy
pub struct LuminaPlugin;

impl Plugin for LuminaPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LuminaUI>();

        let render_app = app.sub_app_mut(RenderApp);
        render_app
            .init_resource::<LuminaRenderResources>()
            .add_systems(ExtractSchedule, extract_lumina_ui)
            .add_systems(Render, render_lumina_ui.in_set(RenderSet::Render));
    }
}

/// Resource for building UI from game systems
#[derive(Resource, Default)]
pub struct LuminaUI {
    quads: Vec<QuadInstance>,
}

impl LuminaUI {
    /// Clear all quads
    pub fn clear(&mut self) {
        self.quads.clear();
    }

    /// Add a quad and return a builder for configuration
    pub fn quad(&mut self, x: f32, y: f32, width: f32, height: f32) -> QuadBuilder<'_> {
        self.quads.push(QuadInstance::new(x, y, width, height));
        QuadBuilder { quad: self.quads.last_mut().unwrap() }
    }
}

/// Builder for configuring a quad
pub struct QuadBuilder<'a> {
    quad: &'a mut QuadInstance,
}

impl<'a> QuadBuilder<'a> {
    pub fn color(self, color: bevy::prelude::Color) -> Self {
        let [r, g, b, a] = color.to_srgba().to_f32_array();
        self.quad.color = [r, g, b, a];
        self
    }

    pub fn corner_radius(self, radius: f32) -> Self {
        self.quad.radii = [radius; 4];
        self
    }

    pub fn shadow(self, blur: f32, color: bevy::prelude::Color, offset_x: f32, offset_y: f32) -> Self {
        let [r, g, b, a] = color.to_srgba().to_f32_array();
        self.quad.shadow_softness = blur;
        self.quad.shadow_color = [r, g, b, a];
        self.quad.shadow_offset = [offset_x, offset_y];
        self
    }
}

/// Render resources for Lumina
#[derive(Resource)]
struct LuminaRenderResources {
    compositor: Option<lumina::OverlayCompositor>,
}

impl Default for LuminaRenderResources {
    fn default() -> Self {
        Self { compositor: None }
    }
}

/// Extract UI data from main world to render world
fn extract_lumina_ui(
    ui: Extract<Res<LuminaUI>>,
    mut extracted: ResMut<ExtractedLuminaUI>,
) {
    extracted.quads = ui.quads.clone();
}

#[derive(Resource, Default)]
struct ExtractedLuminaUI {
    quads: Vec<QuadInstance>,
}

/// Render Lumina UI as overlay
fn render_lumina_ui(
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    mut resources: ResMut<LuminaRenderResources>,
    extracted: Res<ExtractedLuminaUI>,
    // ... camera query for getting render target
) {
    // Initialize compositor if needed
    if resources.compositor.is_none() {
        // Get device/queue from Bevy and create compositor
        // ...
    }

    // Render UI
    if let Some(compositor) = &mut resources.compositor {
        // ...
    }
}
```

---

## 12.6: World-Space UI Projection Helpers

**New File: `src/math/projection.rs`**

```rust
//! Helpers for projecting 3D positions to 2D screen space

use glam::{Mat4, Vec3, Vec4};

/// Project a 3D world position to 2D screen coordinates
pub fn world_to_screen(
    world_pos: Vec3,
    view_matrix: Mat4,
    projection_matrix: Mat4,
    viewport_size: (f32, f32),
) -> Option<(f32, f32)> {
    let clip_pos = projection_matrix * view_matrix * Vec4::new(
        world_pos.x, world_pos.y, world_pos.z, 1.0
    );

    // Check if behind camera
    if clip_pos.w <= 0.0 {
        return None;
    }

    // Perspective divide
    let ndc = Vec3::new(
        clip_pos.x / clip_pos.w,
        clip_pos.y / clip_pos.w,
        clip_pos.z / clip_pos.w,
    );

    // Check if outside clip volume
    if ndc.x < -1.0 || ndc.x > 1.0 || ndc.y < -1.0 || ndc.y > 1.0 {
        return None;
    }

    // Convert to screen coordinates
    let screen_x = (ndc.x + 1.0) * 0.5 * viewport_size.0;
    let screen_y = (1.0 - ndc.y) * 0.5 * viewport_size.1;  // Flip Y

    Some((screen_x, screen_y))
}

/// Calculate UI scale based on distance from camera
pub fn distance_scale(
    world_pos: Vec3,
    camera_pos: Vec3,
    base_scale: f32,
    min_scale: f32,
    max_scale: f32,
) -> f32 {
    let distance = (world_pos - camera_pos).length();
    let scale = base_scale / distance.max(0.1);
    scale.clamp(min_scale, max_scale)
}
```

---

## 12.7: Bevy Overlay Example

**New File: `examples/bevy_overlay/main.rs`**

```rust
//! Example: Lumina UI overlay in a Bevy game
//!
//! Run with: cargo run --example bevy_overlay --features bevy

use bevy::prelude::*;
use lumina_bevy::{LuminaPlugin, LuminaUI};

fn main() {
    App::new()
        .add_plugins(DefaultPlugins)
        .add_plugins(LuminaPlugin)
        .add_systems(Startup, setup)
        .add_systems(Update, update_ui)
        .run();
}

fn setup(mut commands: Commands) {
    // Camera
    commands.spawn(Camera3dBundle {
        transform: Transform::from_xyz(0.0, 5.0, 10.0)
            .looking_at(Vec3::ZERO, Vec3::Y),
        ..default()
    });

    // Some 3D content
    commands.spawn(PbrBundle {
        mesh: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
        material: materials.add(StandardMaterial::default()),
        ..default()
    });
}

fn update_ui(
    mut lumina: ResMut<LuminaUI>,
    time: Res<Time>,
) {
    lumina.clear();

    // Health bar
    let health = 0.75;
    lumina.quad(20.0, 20.0, 200.0, 24.0)
        .color(Color::srgba(0.2, 0.2, 0.2, 0.8))
        .corner_radius(4.0);

    lumina.quad(22.0, 22.0, 196.0 * health, 20.0)
        .color(Color::srgb(0.2, 0.8, 0.2))
        .corner_radius(3.0);

    // Crosshair
    let center_x = 640.0;  // Would use window size
    let center_y = 360.0;
    lumina.quad(center_x - 10.0, center_y - 1.0, 20.0, 2.0)
        .color(Color::WHITE);
    lumina.quad(center_x - 1.0, center_y - 10.0, 2.0, 20.0)
        .color(Color::WHITE);
}
```

---

## Testing Requirements

**Target: 100% coverage for all new code. Minimum 25 new tests.**

Game integration testing ensures Lumina works reliably as a library within game engines—developers should never have to debug UI rendering issues when building their games.

### 12.1 Tests: Shared WGPU Context

```rust
// src/compositor/mod.rs (inline tests for from_device)

#[cfg(test)]
mod shared_context_tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn compositor_from_device_accepts_external_device() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::default());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default(), None)).unwrap();

        let device = Arc::new(device);
        let queue = Arc::new(queue);

        let compositor = Compositor::from_device(device.clone(), queue.clone(), 800, 600);

        // Should use the same device
        assert!(Arc::ptr_eq(&device, &compositor.device()));
    }

    #[test]
    fn compositor_from_device_initializes_pipelines() {
        let (device, queue) = create_test_device();
        let compositor = Compositor::from_device(device, queue, 800, 600);

        // Pipelines should be ready
        assert!(compositor.sdf_pipeline_ready());
    }

    #[test]
    fn compositor_device_and_queue_accessible() {
        let (device, queue) = create_test_device();
        let compositor = Compositor::from_device(device, queue, 800, 600);

        // Game engine can access these for shared operations
        let _dev = compositor.device();
        let _q = compositor.queue();
    }

    fn create_test_device() -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::default());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default(), None)).unwrap();
        (Arc::new(device), Arc::new(queue))
    }
}
```

### 12.2 Tests: Render-to-Texture API

```rust
// src/compositor/mod.rs (inline tests for render_to_view)

#[cfg(test)]
mod render_to_view_tests {
    use super::*;

    #[test]
    #[ignore = "requires GPU backend"]
    fn render_to_view_with_clear_color() {
        let (device, queue) = create_test_device();
        let mut compositor = Compositor::from_device(device.clone(), queue.clone(), 800, 600);

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test_target"),
            size: wgpu::Extent3d { width: 800, height: 600, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());

        let mut encoder = device.create_command_encoder(&Default::default());
        let quads = vec![QuadInstance::new(0.0, 0.0, 100.0, 100.0)];

        let result = compositor.render_to_view(
            &mut encoder,
            &view,
            &quads,
            Some(Color::TRANSPARENT),
        );

        assert!(result.is_ok());
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn render_to_view_preserves_existing_content() {
        let (device, queue) = create_test_device();
        let mut compositor = Compositor::from_device(device.clone(), queue.clone(), 800, 600);

        let texture = create_test_texture(&device, 800, 600);
        let view = texture.create_view(&Default::default());

        let mut encoder = device.create_command_encoder(&Default::default());

        // Render without clear (preserves existing content)
        let result = compositor.render_to_view(
            &mut encoder,
            &view,
            &[],
            None, // No clear
        );

        assert!(result.is_ok());
    }

    #[test]
    fn render_to_view_empty_quads_succeeds() {
        let (device, queue) = create_test_device();
        let mut compositor = Compositor::from_device(device.clone(), queue.clone(), 800, 600);

        let texture = create_test_texture(&device, 800, 600);
        let view = texture.create_view(&Default::default());

        let mut encoder = device.create_command_encoder(&Default::default());

        let result = compositor.render_to_view(&mut encoder, &view, &[], Some(Color::BLACK));
        assert!(result.is_ok());
    }
}
```

### 12.3 Tests: Overlay Compositor

```rust
// src/compositor/mod.rs (OverlayCompositor tests)

#[cfg(test)]
mod overlay_compositor_tests {
    use super::*;

    #[test]
    fn overlay_config_default_values() {
        let config = OverlayConfig::default();
        assert_eq!(config.format, wgpu::TextureFormat::Rgba8UnormSrgb);
        assert!(config.premultiplied_alpha);
        assert!(!config.backdrop_enabled);
    }

    #[test]
    fn overlay_compositor_creates_internal_texture() {
        let (device, queue) = create_test_device();
        let compositor = OverlayCompositor::new(
            device, queue, 800, 600, OverlayConfig::default()
        );

        assert!(compositor.ui_texture_view().is_some());
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn overlay_compositor_render_returns_view() {
        let (device, queue) = create_test_device();
        let mut compositor = OverlayCompositor::new(
            device.clone(), queue.clone(), 800, 600, OverlayConfig::default()
        );

        let mut encoder = device.create_command_encoder(&Default::default());
        let quads = vec![QuadInstance::new(10.0, 10.0, 100.0, 100.0)];

        let view = compositor.render(&mut encoder, &quads);
        assert!(view.is_ok());
    }

    #[test]
    fn overlay_compositor_resize_updates_texture() {
        let (device, queue) = create_test_device();
        let mut compositor = OverlayCompositor::new(
            device, queue, 800, 600, OverlayConfig::default()
        );

        compositor.resize(1920, 1080);

        // Internal texture should be recreated
        assert!(compositor.ui_texture_view().is_some());
    }
}
```

### 12.4 Tests: Input Passthrough

```rust
// src/input/overlay.rs (inline tests)

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_input_state_new_defaults() {
        let state = OverlayInputState::new();
        assert_eq!(state.pointer_pos, (0.0, 0.0));
        assert!(state.hovered_element.is_none());
        assert!(state.focused_element.is_none());
    }

    #[test]
    fn handle_event_pointer_move_over_ui_returns_consumed() {
        let mut state = OverlayInputState::new();
        let mut layout = MockLayout::with_element_at(50.0, 50.0, 100.0, 100.0);

        let event = OverlayInputEvent::PointerMove { x: 75.0, y: 75.0 };
        let result = state.handle_event(event, &layout);

        assert_eq!(result, InputResult::Consumed);
        assert!(state.hovered_element.is_some());
    }

    #[test]
    fn handle_event_pointer_move_outside_ui_returns_passthrough() {
        let mut state = OverlayInputState::new();
        let layout = MockLayout::with_element_at(50.0, 50.0, 100.0, 100.0);

        let event = OverlayInputEvent::PointerMove { x: 200.0, y: 200.0 };
        let result = state.handle_event(event, &layout);

        assert_eq!(result, InputResult::PassThrough);
        assert!(state.hovered_element.is_none());
    }

    #[test]
    fn handle_event_pointer_down_on_ui_sets_focus() {
        let mut state = OverlayInputState::new();
        let mut layout = MockLayout::with_element_at(50.0, 50.0, 100.0, 100.0);

        let event = OverlayInputEvent::PointerDown {
            x: 75.0, y: 75.0, button: PointerButton::Primary
        };
        let result = state.handle_event(event, &layout);

        assert_eq!(result, InputResult::Consumed);
        assert!(state.focused_element.is_some());
    }

    #[test]
    fn handle_event_pointer_down_outside_ui_passes_through() {
        let mut state = OverlayInputState::new();
        let layout = MockLayout::with_element_at(50.0, 50.0, 100.0, 100.0);

        let event = OverlayInputEvent::PointerDown {
            x: 200.0, y: 200.0, button: PointerButton::Primary
        };
        let result = state.handle_event(event, &layout);

        assert_eq!(result, InputResult::PassThrough);
    }

    #[test]
    fn is_pointer_over_ui_reflects_hover_state() {
        let mut state = OverlayInputState::new();
        assert!(!state.is_pointer_over_ui());

        state.hovered_element = Some(NodeId::default());
        assert!(state.is_pointer_over_ui());
    }

    #[test]
    fn input_result_enum_is_copy() {
        let result = InputResult::Consumed;
        let copied = result;
        assert_eq!(result, copied);
    }

    #[test]
    fn overlay_input_event_all_variants() {
        // Ensure all variants are constructible
        let _ = OverlayInputEvent::PointerMove { x: 0.0, y: 0.0 };
        let _ = OverlayInputEvent::PointerDown { x: 0.0, y: 0.0, button: PointerButton::Primary };
        let _ = OverlayInputEvent::PointerUp { x: 0.0, y: 0.0, button: PointerButton::Primary };
        let _ = OverlayInputEvent::KeyDown { key: KeyCode::A, modifiers: Modifiers::empty() };
        let _ = OverlayInputEvent::KeyUp { key: KeyCode::A, modifiers: Modifiers::empty() };
        let _ = OverlayInputEvent::TextInput { text: "a".to_string() };
        let _ = OverlayInputEvent::Scroll { x: 0.0, y: 0.0, delta_x: 0.0, delta_y: 0.0 };
    }
}
```

### 12.5 Tests: World-Space Projection

```rust
// src/math/projection.rs (inline tests)

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Mat4, Vec3};

    #[test]
    fn world_to_screen_center_of_viewport() {
        let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y);
        let proj = Mat4::perspective_rh(std::f32::consts::FRAC_PI_4, 16.0/9.0, 0.1, 100.0);

        let result = world_to_screen(Vec3::ZERO, view, proj, (1920.0, 1080.0));

        assert!(result.is_some());
        let (x, y) = result.unwrap();
        // Should be roughly center of screen
        assert!((x - 960.0).abs() < 1.0);
        assert!((y - 540.0).abs() < 1.0);
    }

    #[test]
    fn world_to_screen_behind_camera_returns_none() {
        let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y);
        let proj = Mat4::perspective_rh(std::f32::consts::FRAC_PI_4, 16.0/9.0, 0.1, 100.0);

        // Point behind camera
        let result = world_to_screen(Vec3::new(0.0, 0.0, 20.0), view, proj, (1920.0, 1080.0));

        assert!(result.is_none());
    }

    #[test]
    fn world_to_screen_outside_frustum_returns_none() {
        let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y);
        let proj = Mat4::perspective_rh(std::f32::consts::FRAC_PI_4, 16.0/9.0, 0.1, 100.0);

        // Point far to the side
        let result = world_to_screen(Vec3::new(1000.0, 0.0, 0.0), view, proj, (1920.0, 1080.0));

        assert!(result.is_none());
    }

    #[test]
    fn distance_scale_decreases_with_distance() {
        let camera = Vec3::ZERO;
        let base_scale = 1.0;

        let scale_near = distance_scale(Vec3::new(0.0, 0.0, 5.0), camera, base_scale, 0.1, 10.0);
        let scale_far = distance_scale(Vec3::new(0.0, 0.0, 20.0), camera, base_scale, 0.1, 10.0);

        assert!(scale_near > scale_far);
    }

    #[test]
    fn distance_scale_clamps_to_min_max() {
        let camera = Vec3::ZERO;

        let scale = distance_scale(Vec3::new(0.0, 0.0, 0.1), camera, 1.0, 0.5, 2.0);
        assert!(scale <= 2.0);

        let scale = distance_scale(Vec3::new(0.0, 0.0, 1000.0), camera, 1.0, 0.5, 2.0);
        assert!(scale >= 0.5);
    }
}
```

### 12.6 Tests: Bevy Integration (lumina-bevy crate)

```rust
// crates/lumina-bevy/src/lib.rs (inline tests)

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lumina_ui_default_empty() {
        let ui = LuminaUI::default();
        assert!(ui.quads.is_empty());
    }

    #[test]
    fn lumina_ui_clear_removes_quads() {
        let mut ui = LuminaUI::default();
        ui.quad(0.0, 0.0, 100.0, 100.0);
        assert!(!ui.quads.is_empty());

        ui.clear();
        assert!(ui.quads.is_empty());
    }

    #[test]
    fn lumina_ui_quad_builder_chain() {
        let mut ui = LuminaUI::default();

        ui.quad(10.0, 20.0, 100.0, 50.0)
            .color(bevy::prelude::Color::srgb(1.0, 0.0, 0.0))
            .corner_radius(8.0)
            .shadow(16.0, bevy::prelude::Color::BLACK, 0.0, 4.0);

        assert_eq!(ui.quads.len(), 1);
        assert_eq!(ui.quads[0].position, [10.0, 20.0]);
        assert_eq!(ui.quads[0].radii, [8.0, 8.0, 8.0, 8.0]);
    }

    #[test]
    fn quad_builder_color_converts_correctly() {
        let mut ui = LuminaUI::default();
        ui.quad(0.0, 0.0, 10.0, 10.0)
            .color(bevy::prelude::Color::srgb(1.0, 0.5, 0.0));

        let quad = &ui.quads[0];
        assert!((quad.color[0] - 1.0).abs() < 0.01); // Red
        assert!((quad.color[1] - 0.5).abs() < 0.01); // Green
        assert!((quad.color[2] - 0.0).abs() < 0.01); // Blue
    }
}

// Integration test requiring Bevy app
#[cfg(test)]
mod bevy_integration {
    use super::*;
    use bevy::prelude::*;

    #[test]
    fn plugin_adds_resource() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.add_plugins(LuminaPlugin);

        app.update();

        assert!(app.world.contains_resource::<LuminaUI>());
    }
}
```

### Test Coverage Checklist

- [ ] `Compositor::from_device()` - accepts external device
- [ ] `Compositor::from_device()` - initializes pipelines
- [ ] `Compositor::device()` and `queue()` - accessible
- [ ] `render_to_view()` - with clear color
- [ ] `render_to_view()` - without clear (preserves content)
- [ ] `render_to_view()` - empty quads succeeds
- [ ] `OverlayConfig` - default values
- [ ] `OverlayCompositor::new()` - creates texture
- [ ] `OverlayCompositor::render()` - returns view
- [ ] `OverlayCompositor::resize()` - updates texture
- [ ] `OverlayInputState::new()` - defaults
- [ ] `handle_event()` - pointer over UI consumed
- [ ] `handle_event()` - pointer outside passes through
- [ ] `handle_event()` - click sets focus
- [ ] `is_pointer_over_ui()` - reflects state
- [ ] `InputResult` - is Copy
- [ ] `OverlayInputEvent` - all variants
- [ ] `world_to_screen()` - center of viewport
- [ ] `world_to_screen()` - behind camera
- [ ] `world_to_screen()` - outside frustum
- [ ] `distance_scale()` - decreases with distance
- [ ] `distance_scale()` - clamps to bounds
- [ ] `LuminaUI` - quad builder chain
- [ ] `LuminaPlugin` - adds resource

---

## Verification Checklist

- [ ] `Compositor::from_device()` works with external device
- [ ] `render_to_view()` renders to external texture
- [ ] Overlay has transparent background
- [ ] Input passthrough correctly routes events
- [ ] `lumina-bevy` crate compiles
- [ ] Bevy example runs at 60fps
- [ ] World-space projection works correctly
- [ ] Documentation covers integration patterns

---

## Phase 7 Review (Required After Completion)

After completing Phase 12, apply the [Phase 7 Review Process](./PHASE_7_API_ERGONOMICS.md#phase-7-review-process) to all new types.

### Types to Review

| Type | File | Review Focus |
|------|------|--------------|
| `OverlayConfig` | `src/compositor/mod.rs` | Builder with `Default` impl |
| `OverlayCompositor` | `src/compositor/mod.rs` | `::new()` mirrors existing Compositor |
| `OverlayInputEvent` | `src/input/overlay.rs` | Enum compatible with winit |
| `OverlayInputState` | `src/input/overlay.rs` | Clear state machine |
| `InputResult` | `src/input/overlay.rs` | Simple enum (Consumed/PassThrough) |
| `LuminaPlugin` (Bevy) | `lumina-bevy/src/lib.rs` | Follows Bevy plugin conventions |
| `LuminaUI` (Bevy) | `lumina-bevy/src/lib.rs` | Resource with clear API |
| `QuadBuilder` (Bevy) | `lumina-bevy/src/lib.rs` | Mirrors `QuadInstance` builder |

### Re-exports Required

Add to `src/lib.rs` (core crate):
```rust
// Overlay types always available (useful even without game engine)
pub use compositor::{OverlayConfig, OverlayCompositor};

pub mod input {
    pub use crate::input::overlay::{
        OverlayInputEvent, OverlayInputState, InputResult,
    };
}
```

The `lumina-bevy` crate has its own public API - ensure it follows Bevy ecosystem conventions.

### Sign-off Checklist

- [ ] `Compositor::from_device()` documented with shared context pattern
- [ ] `render_to_view()` returns Result, documents texture requirements
- [ ] `OverlayInputEvent` variants align with `winit::event::WindowEvent`
- [ ] `InputResult` is a simple enum, not overcomplicated
- [ ] `lumina-bevy` QuadBuilder has same methods as `QuadInstance` builder
- [ ] All Bevy types follow Bevy naming conventions (Resource, Plugin, etc.)
