//! Persona 5-style RPG Main Menu Demo
//!
//! This example recreates a stylized JRPG menu inspired by Persona 5 / Metaphor: ReFantazio.
//! It showcases Lumina's capabilities:
//! - Heavy skewed typography
//! - Layered composition with paint splashes
//! - SDF distortion for organic edges
//! - Spring physics animations
//! - Text transforms (italic, rotation, scale)
//!
//! Controls:
//! - Up/Down or W/S: Navigate menu
//! - Enter/Space: Select item
//! - Mouse: Hover to highlight
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::{PresentationMode, RenderError};
use lumina::compositor::{Compositor, RenderRequest};
use lumina::text::{GlyphAtlas, TextRenderer, TextTransform};
use lumina::{Color, QuadInstance, TextInstance};

// =============================================================================
// Simple 1D Spring Helper
// =============================================================================

/// Simple 1D spring physics helper
fn spring_step(current: f32, velocity: f32, target: f32, stiffness: f32, damping: f32, dt: f32) -> (f32, f32) {
    let delta = target - current;
    let critical_damping = 2.0 * stiffness.sqrt();
    let damping_force = critical_damping * damping;

    let spring_force = delta * stiffness;
    let damp = velocity * damping_force;
    let acceleration = spring_force - damp;

    let new_velocity = velocity + acceleration * dt;
    let new_position = current + new_velocity * dt;

    (new_position, new_velocity)
}
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// =============================================================================
// Menu Configuration
// =============================================================================

/// A menu item with its styling
struct MenuItem {
    label: &'static str,
    /// Japanese subtitle shown when selected
    subtitle_jp: Option<&'static str>,
    highlight_color: [f32; 4],
}

const MENU_ITEMS: &[MenuItem] = &[
    MenuItem {
        label: "SKILL",
        subtitle_jp: Some("スキルの使用"),
        highlight_color: [0.85, 0.15, 0.55, 1.0], // Magenta
    },
    MenuItem {
        label: "ITEM",
        subtitle_jp: Some("アイテム"),
        highlight_color: [0.95, 0.35, 0.25, 1.0], // Red
    },
    MenuItem {
        label: "EQUIPMENT",
        subtitle_jp: Some("装備"),
        highlight_color: [0.25, 0.75, 0.95, 1.0], // Cyan
    },
    MenuItem {
        label: "PARTY",
        subtitle_jp: Some("パーティー"),
        highlight_color: [0.95, 0.75, 0.15, 1.0], // Gold
    },
    MenuItem {
        label: "FOLLOWER",
        subtitle_jp: Some("フォロワー"),
        highlight_color: [0.35, 0.85, 0.45, 1.0], // Green
    },
    MenuItem {
        label: "CALENDAR",
        subtitle_jp: Some("カレンダー"),
        highlight_color: [0.95, 0.55, 0.15, 1.0], // Orange
    },
    MenuItem {
        label: "JOURNAL",
        subtitle_jp: Some("日誌"),
        highlight_color: [0.45, 0.65, 0.85, 1.0], // Light blue
    },
    MenuItem {
        label: "SYSTEM",
        subtitle_jp: Some("システム"),
        highlight_color: [0.55, 0.55, 0.65, 1.0], // Gray
    },
];

// =============================================================================
// Arc Layout Configuration
// =============================================================================
// The menu follows an invisible arc (left edge of a large circle)
// Circle center is off to the right side of the screen

/// Base font size for menu items (shared glyph cache)
const MENU_FONT_SIZE: f32 = 52.0;
/// Selected item is significantly larger (1.5x-2x)
const SELECTED_SCALE: f32 = 1.6;
/// Line height multiplier for tight packing (0.8-0.9 creates overlap)
const LINE_HEIGHT_FACTOR: f32 = 0.82;

/// Arc geometry: radius of the invisible circle (smaller = tighter curve)
const ARC_RADIUS: f32 = 380.0;
/// Arc center X: with right-aligned text, arc.x is where text RIGHT edge aligns
/// arc.x ≈ center_x - radius, so center=780, radius=380 gives arc.x ≈ 400
const ARC_CENTER_X_OFFSET: f32 = 780.0;
/// Arc center Y position as ratio of screen height
const ARC_CENTER_Y_RATIO: f32 = 0.50;

/// Rotation angles for fan effect (radians) - MORE DRAMATIC
/// Top items rotate CCW (negative), bottom items rotate CW (positive)
const ARC_ROTATION_START: f32 = -0.22; // Top item rotation (~-12 degrees, pointing up-right)
const ARC_ROTATION_END: f32 = 0.35;    // Bottom item rotation (~20 degrees, pointing down-right)

/// Perspective scale: top items appear slightly larger
const PERSPECTIVE_SCALE_TOP: f32 = 1.05;
const PERSPECTIVE_SCALE_BOTTOM: f32 = 0.88;

// =============================================================================
// Animation State
// =============================================================================

/// Per-item animation state
struct ItemState {
    y_offset: f32,
    y_velocity: f32,
    scale: f32,
    scale_velocity: f32,
    opacity: f32,
}

impl Default for ItemState {
    fn default() -> Self {
        Self {
            y_offset: 0.0,
            y_velocity: 0.0,
            scale: 0.9,
            scale_velocity: 0.0,
            opacity: 0.7,
        }
    }
}

/// Paint splash animation state
struct SplashState {
    x: f32,
    y: f32,
    x_velocity: f32,
    y_velocity: f32,
    color: [f32; 4],
    scale: f32,
    scale_velocity: f32,
}

impl SplashState {
    fn new(x: f32, y: f32, color: [f32; 4]) -> Self {
        Self {
            x,
            y,
            x_velocity: 0.0,
            y_velocity: 0.0,
            color,
            scale: 1.0,
            scale_velocity: 0.0,
        }
    }

    fn update(&mut self, target_x: f32, target_y: f32, target_color: [f32; 4], dt: f32) {
        let stiffness = 120.0;
        let damping = 1.0;

        // Position spring
        let (new_x, new_vx) = spring_step(self.x, self.x_velocity, target_x, stiffness, damping, dt);
        let (new_y, new_vy) = spring_step(self.y, self.y_velocity, target_y, stiffness, damping, dt);
        self.x = new_x;
        self.y = new_y;
        self.x_velocity = new_vx;
        self.y_velocity = new_vy;

        // Scale spring for "pop" effect
        let (new_scale, new_sv) = spring_step(self.scale, self.scale_velocity, 1.0, stiffness, damping, dt);
        self.scale = new_scale;
        self.scale_velocity = new_sv;

        // Color lerp
        for i in 0..4 {
            self.color[i] += (target_color[i] - self.color[i]) * 8.0 * dt;
        }
    }

    fn trigger_pop(&mut self) {
        self.scale = 0.7;
        self.scale_velocity = 8.0;
    }
}

/// Menu state with animations
struct MenuState {
    selected: usize,
    items: Vec<ItemState>,
    splash: SplashState,
}

impl MenuState {
    fn new() -> Self {
        let items: Vec<ItemState> = (0..MENU_ITEMS.len()).map(|_| ItemState::default()).collect();
        let (x, y) = layout_item(0, (800.0, 600.0));
        let color = MENU_ITEMS[0].highlight_color;

        Self {
            selected: 0,
            items,
            splash: SplashState::new(x, y, color),
        }
    }

    fn update(&mut self, dt: f32, viewport: (f32, f32)) {
        let stiffness = 180.0;
        let damping = 1.0;

        for (i, item) in self.items.iter_mut().enumerate() {
            let is_selected = i == self.selected;

            // Target values
            let target_y = 0.0;
            let target_scale = if is_selected { 1.0 } else { 0.9 };
            let target_opacity = if is_selected { 1.0 } else { 0.65 };

            // Spring physics for Y offset
            let (new_y, new_vy) = spring_step(item.y_offset, item.y_velocity, target_y, stiffness, damping, dt);
            item.y_offset = new_y;
            item.y_velocity = new_vy;

            // Spring physics for scale
            let (new_scale, new_sv) = spring_step(item.scale, item.scale_velocity, target_scale, stiffness, damping, dt);
            item.scale = new_scale;
            item.scale_velocity = new_sv;

            // Lerp opacity
            item.opacity += (target_opacity - item.opacity) * 10.0 * dt;
        }

        // Update splash position
        let (target_x, target_y) = layout_item(self.selected, viewport);
        let target_color = MENU_ITEMS[self.selected].highlight_color;
        self.splash.update(target_x, target_y, target_color, dt);
    }

    fn select(&mut self, new_index: usize) {
        if new_index != self.selected && new_index < MENU_ITEMS.len() {
            let direction = if new_index > self.selected { 1.0 } else { -1.0 };

            // Bounce effect on old selection
            self.items[self.selected].y_velocity = direction * 200.0;

            // Bounce in new selection from opposite direction
            self.items[new_index].y_offset = -direction * 12.0;

            // Pop effect on splash
            self.splash.trigger_pop();

            self.selected = new_index;
        }
    }
}

/// Arc layout result containing position, rotation, and perspective scale
struct ArcLayoutResult {
    x: f32,
    y: f32,
    /// Rotation in radians (CCW negative, CW positive)
    rotation: f32,
    /// Perspective scale factor (top items larger)
    perspective_scale: f32,
}

/// Calculate position, rotation, and scale for each menu item along the arc
fn layout_item_arc(index: usize, viewport: (f32, f32)) -> ArcLayoutResult {
    let (_width, height) = viewport;
    let total_items = MENU_ITEMS.len() as f32;
    // Reverse t so index 0 is at top, index N-1 is at bottom
    let t = index as f32 / (total_items - 1.0); // 0.0 to 1.0

    // Arc center is off to the right
    let center_x = ARC_CENTER_X_OFFSET;
    let center_y = height * ARC_CENTER_Y_RATIO;

    // Calculate angle along the arc (from top to bottom)
    // Items are on the LEFT side of the circle
    // sin(PI + angle) is negative (above center), sin(PI - angle) is positive (below center)
    // We want index 0 at top, so use (0.5 - t) which gives positive for small t (above center)
    let angle_range = 1.22; // Total arc span in radians (~70 degrees total)
    let base_angle = std::f32::consts::PI; // Left side of circle
    // (0.5 - t): t=0 gives +0.5 (top/above center), t=1 gives -0.5 (bottom/below center)
    let item_angle = base_angle + (0.5 - t) * angle_range;

    // Position on the arc
    let x = center_x + ARC_RADIUS * item_angle.cos();
    let y = center_y + ARC_RADIUS * item_angle.sin();

    // Rotation follows the tangent of the circle (fan effect)
    // Top items: CCW (negative), Bottom items: CW (positive)
    let rotation = ARC_ROTATION_START + t * (ARC_ROTATION_END - ARC_ROTATION_START);

    // Perspective scale: top items appear closer (larger)
    let perspective_scale = PERSPECTIVE_SCALE_TOP + t * (PERSPECTIVE_SCALE_BOTTOM - PERSPECTIVE_SCALE_TOP);

    ArcLayoutResult {
        x,
        y,
        rotation,
        perspective_scale,
    }
}

/// Legacy wrapper for splash positioning (returns just x, y)
fn layout_item(index: usize, viewport: (f32, f32)) -> (f32, f32) {
    let result = layout_item_arc(index, viewport);
    (result.x, result.y)
}

// =============================================================================
// GPU State
// =============================================================================

struct GpuState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    text_instance_buffer: wgpu::Buffer,
}

impl GpuState {
    async fn new(window: Arc<Window>, width: u32, height: u32) -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });

        let surface = instance.create_surface(window)?;

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .map_err(|_| RenderError::AdapterRequest)?;

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Lumina Device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            })
            .await?;

        let surface_caps = surface.get_capabilities(&adapter);
        let surface_format = surface_caps
            .formats
            .iter()
            .find(|f| f.is_srgb())
            .copied()
            .unwrap_or(surface_caps.formats[0]);

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width,
            height,
            present_mode: PresentationMode::default().select_best(&surface_caps),
            alpha_mode: surface_caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &surface_config);

        let text_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Text Instance Buffer"),
            size: (16384 * std::mem::size_of::<TextInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            device,
            queue,
            surface,
            surface_config,
            text_instance_buffer,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.surface_config.width = width;
            self.surface_config.height = height;
            self.surface.configure(&self.device, &self.surface_config);
        }
    }
}

// =============================================================================
// Application
// =============================================================================

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    text_renderer: TextRenderer,
    glyph_atlas: Option<GlyphAtlas>,
    menu_state: MenuState,
    start_time: Instant,
    last_frame: Instant,
    mouse_pos: (f32, f32),
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            text_renderer: TextRenderer::new(),
            glyph_atlas: None,
            menu_state: MenuState::new(),
            start_time: Instant::now(),
            last_frame: Instant::now(),
            mouse_pos: (0.0, 0.0),
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(ref gpu) = self.gpu else {
            return Ok(());
        };
        let Some(ref mut compositor) = self.compositor else {
            return Ok(());
        };
        let Some(ref mut atlas) = self.glyph_atlas else {
            return Ok(());
        };

        let (width, height) = compositor.logical_size();
        let time = self.start_time.elapsed().as_secs_f32();

        let mut quads = Vec::new();
        let mut text_instances = Vec::new();

        // =====================================================================
        // Layer 1: Background
        // =====================================================================

        // Dark base with subtle red tint
        quads.push(
            QuadInstance::new()
                .at(0.0, 0.0)
                .size(width, height)
                .color(Color::new(0.04, 0.02, 0.04, 1.0)),
        );

        // Grunge texture overlay (simulated with distorted rectangles)
        for i in 0..8 {
            let phase = i as f32 * 0.7 + time * 0.05;
            let x = (phase.sin() * 0.3 + 0.5) * width;
            let y = (phase.cos() * 0.3 + 0.5) * height;
            quads.push(
                QuadInstance::new()
                    .at(x - 150.0, y - 100.0)
                    .size(300.0, 200.0)
                    .color(Color::new(0.08, 0.02, 0.05, 0.3))
                    .corner_radii([30.0, 50.0, 40.0, 60.0])
                    .distortion(0.15),
            );
        }

        // =====================================================================
        // Layer 2: Magenta paint splash behind selected item
        // =====================================================================
        // Jagged paint stroke that follows the arc rotation
        // Positioned to cover right-aligned text

        let splash = &self.menu_state.splash;
        let selected_layout = layout_item_arc(self.menu_state.selected, (width, height));

        // Estimate selected item text width for splash positioning
        let selected_item = &MENU_ITEMS[self.menu_state.selected];
        let selected_buffer = self.text_renderer.create_buffer(
            selected_item.label,
            MENU_FONT_SIZE,
            MENU_FONT_SIZE * LINE_HEIGHT_FACTOR,
        );
        let (selected_text_w, _) = self.text_renderer.measure(&selected_buffer);
        let selected_scale = SELECTED_SCALE * selected_layout.perspective_scale;
        let scaled_text_w = selected_text_w * selected_scale;

        // Main splash - positioned to cover right-aligned text
        let splash_w = scaled_text_w + 80.0;
        let splash_h = 85.0 * splash.scale;
        // splash.x targets arc.x, text starts at arc.x - scaled_text_w
        let splash_x = splash.x - scaled_text_w - 40.0;
        let splash_y = splash.y - 20.0;

        // Splash rotation points TOWARDS arc center (opposite of text rotation)
        let splash_rotation = -selected_layout.rotation * 0.4;

        // Main jagged paint stroke blob
        quads.push(
            QuadInstance::new()
                .at(splash_x, splash_y)
                .size(splash_w, splash_h)
                .color(Color::new(splash.color[0], splash.color[1], splash.color[2], splash.color[3]))
                .corner_radii([25.0, 45.0, 35.0, 15.0]) // Asymmetric for paint stroke look
                .distortion(0.10 + (time * 1.5).sin() * 0.03)
                .rotation(splash_rotation)
                .shadow(18.0, Color::new(0.0, 0.0, 0.0, 0.5), [4.0, 6.0]),
        );

        // Secondary paint drip extending right (past the text)
        quads.push(
            QuadInstance::new()
                .at(splash.x + 10.0, splash_y + splash_h * 0.25)
                .size(60.0 * splash.scale, 40.0 * splash.scale)
                .color(Color::new(splash.color[0], splash.color[1], splash.color[2], 0.75))
                .corner_radii([18.0, 12.0, 22.0, 14.0])
                .distortion(0.15)
                .rotation(splash_rotation * 0.6),
        );

        // Paint splatters around the main stroke
        for i in 0..4 {
            let offset_x = (i as f32 * 127.0 + time * 0.25).sin() * 25.0;
            let offset_y = (i as f32 * 83.0 + time * 0.15).cos() * 12.0;
            let splat_x = splash_x + 30.0 + i as f32 * (splash_w / 4.0) + offset_x;
            let splat_y = splash_y - 15.0 + offset_y + (i as f32 * 0.3).sin() * 20.0;
            quads.push(
                QuadInstance::new()
                    .at(splat_x, splat_y)
                    .size(18.0 + i as f32 * 4.0, 12.0 + i as f32 * 2.5)
                    .color(Color::new(splash.color[0], splash.color[1], splash.color[2], 0.45))
                    .corner_radii([7.0, 5.0, 9.0, 6.0])
                    .distortion(0.22),
            );
        }

        // =====================================================================
        // Layer 3: Menu text items (Arc Layout)
        // =====================================================================
        // Items arranged along a curved arc with rotation and perspective
        // Text is RIGHT-ALIGNED to hug the arc edge
        // IMPORTANT: Render non-selected items first, then selected item LAST
        // so it appears on top of overlapping neighbors

        // First pass: render all NON-SELECTED items
        for (i, item) in MENU_ITEMS.iter().enumerate() {
            if i == self.menu_state.selected {
                continue; // Skip selected item, render it last
            }

            let arc = layout_item_arc(i, (width, height));
            let state = &self.menu_state.items[i];

            // Inactive: white text with subtle drop shadow effect via opacity
            let distance = (i as i32 - self.menu_state.selected as i32).abs() as f32;
            let brightness = (1.0 - distance * 0.06).max(0.65);
            let color = [brightness, brightness, brightness, state.opacity];

            let base_scale = arc.perspective_scale;
            let scale = state.scale * base_scale * 0.9;

            let buffer = self.text_renderer.create_buffer(
                item.label,
                MENU_FONT_SIZE,
                MENU_FONT_SIZE * LINE_HEIGHT_FACTOR,
            );
            let (text_w, _) = self.text_renderer.measure(&buffer);
            let scaled_w = text_w * scale;

            // Right-align: position so right edge is at arc.x
            let x = arc.x - scaled_w;
            let y = arc.y + state.y_offset;

            text_instances.extend(self.text_renderer.prepare_buffer_with_transform(
                &buffer,
                atlas,
                &gpu.queue,
                [x, y],
                color,
                TextTransform::new()
                    .with_rotation(arc.rotation)
                    .with_scale(scale, scale),
            ));
        }

        // Second pass: render SELECTED item last (on top)
        {
            let i = self.menu_state.selected;
            let item = &MENU_ITEMS[i];
            let arc = layout_item_arc(i, (width, height));
            let state = &self.menu_state.items[i];

            let color = [0.0, 0.0, 0.0, 1.0]; // Pure black on splash
            let base_scale = arc.perspective_scale;
            let scale = state.scale * SELECTED_SCALE * base_scale;

            let buffer = self.text_renderer.create_buffer(
                item.label,
                MENU_FONT_SIZE,
                MENU_FONT_SIZE * LINE_HEIGHT_FACTOR,
            );
            let (text_w, _) = self.text_renderer.measure(&buffer);
            let scaled_w = text_w * scale;

            // Right-align: position so right edge is at arc.x
            let x = arc.x - scaled_w;
            let y = arc.y + state.y_offset;

            text_instances.extend(self.text_renderer.prepare_buffer_with_transform(
                &buffer,
                atlas,
                &gpu.queue,
                [x, y],
                color,
                TextTransform::new()
                    .with_rotation(arc.rotation)
                    .with_scale(scale, scale),
            ));

            // Japanese subtitle attached to bottom-right of selected item
            if let Some(subtitle_jp) = item.subtitle_jp {
                let sub_buffer = self.text_renderer.create_buffer(subtitle_jp, 11.0, 14.0);
                let (sub_w, _) = self.text_renderer.measure(&sub_buffer);
                let box_x = arc.x - sub_w - 14.0;
                let box_y = y + MENU_FONT_SIZE * scale * 0.75;

                quads.push(
                    QuadInstance::new()
                        .at(box_x, box_y)
                        .size(sub_w + 14.0, 18.0)
                        .color(Color::new(0.0, 0.0, 0.0, 0.92))
                        .corner_radius(2.0),
                );

                text_instances.extend(self.text_renderer.prepare_buffer(
                    &sub_buffer,
                    atlas,
                    &gpu.queue,
                    [box_x + 7.0, box_y + 2.0],
                    [1.0, 1.0, 1.0, 1.0],
                ));
            }
        }

        // =====================================================================
        // Render
        // =====================================================================

        let output = gpu.surface.get_current_texture()?;
        let view = output.texture.create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Render Encoder"),
        });

        // Render quads using unified RenderRequest API
        compositor
            .render(
                &gpu.device,
                &gpu.queue,
                RenderRequest {
                    encoder: &mut encoder,
                    output: &view,
                    quads: &quads,
                    clear_color: wgpu::Color { r: 0.04, g: 0.02, b: 0.04, a: 1.0 },
                    time,
                    damage: None,
                    texture: None,
                    backdrop: None,
                },
            )
            .expect("render failed");

        // Render text
        compositor
            .render_text(
                &mut encoder,
                &gpu.device,
                &gpu.queue,
                &view,
                atlas.texture_view(),
                &gpu.text_instance_buffer,
                &text_instances,
                None,
            )
            .expect("render_text failed");

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        Ok(())
    }

    fn find_hovered_item(&self, mx: f32, my: f32) -> Option<usize> {
        let (width, height) = self.compositor.as_ref()?.logical_size();

        // For arc layout, find the closest item within a reasonable distance
        let mut best_match: Option<(usize, f32)> = None;

        for i in 0..MENU_ITEMS.len() {
            let arc = layout_item_arc(i, (width, height));

            // Hit box dimensions (accounts for text size and rotation)
            let hit_w = 320.0 * arc.perspective_scale;
            let hit_h = MENU_FONT_SIZE * LINE_HEIGHT_FACTOR * arc.perspective_scale;

            // Simple AABB check (not accounting for rotation, but good enough for menu)
            let in_x = mx >= arc.x - 20.0 && mx <= arc.x + hit_w;
            let in_y = my >= arc.y - 10.0 && my <= arc.y + hit_h + 10.0;

            if in_x && in_y {
                // Calculate distance to item center for tie-breaking
                let center_x = arc.x + hit_w * 0.3;
                let center_y = arc.y + hit_h * 0.5;
                let dist = ((mx - center_x).powi(2) + (my - center_y).powi(2)).sqrt();

                if best_match.map_or(true, |(_, d)| dist < d) {
                    best_match = Some((i, dist));
                }
            }
        }

        best_match.map(|(i, _)| i)
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina - Persona 5 Style Menu Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(1280, 720));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        self.compositor = Some(
            Compositor::new(
                &gpu.device,
                &gpu.queue,
                size.width,
                size.height,
                gpu.surface_config.format,
                scale_factor,
            )
            .expect("Failed to create compositor"),
        );
        self.text_renderer.set_scale_factor(scale_factor);

        self.glyph_atlas = Some(GlyphAtlas::with_default_size(&gpu.device));

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.start_time = Instant::now();
        self.last_frame = Instant::now();

        println!("Lumina - Persona 5 Style Menu Demo");
        println!("===================================");
        println!("Controls:");
        println!("  Up/Down or W/S: Navigate menu");
        println!("  Enter/Space: Select item");
        println!("  Mouse: Hover to highlight");
        println!("  Q/Escape: Quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::ArrowUp | KeyCode::KeyW) => {
                            if self.menu_state.selected > 0 {
                                self.menu_state.select(self.menu_state.selected - 1);
                            }
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown | KeyCode::KeyS) => {
                            if self.menu_state.selected < MENU_ITEMS.len() - 1 {
                                self.menu_state.select(self.menu_state.selected + 1);
                            }
                        }
                        PhysicalKey::Code(KeyCode::Enter | KeyCode::Space) => {
                            let item = &MENU_ITEMS[self.menu_state.selected];
                            println!("Selected: {}", item.label);
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let (mx, my) = if let Some(ref compositor) = self.compositor {
                    compositor.to_logical(position.x as f32, position.y as f32)
                } else {
                    (position.x as f32, position.y as f32)
                };
                self.mouse_pos = (mx, my);

                if let Some(hovered) = self.find_hovered_item(mx, my) {
                    if self.menu_state.selected != hovered {
                        self.menu_state.select(hovered);
                    }
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                if let Some(hovered) = self.find_hovered_item(self.mouse_pos.0, self.mouse_pos.1) {
                    let item = &MENU_ITEMS[hovered];
                    println!("Clicked: {}", item.label);
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(ref mut gpu) = self.gpu {
                    gpu.resize(size.width, size.height);
                    if let Some(ref mut compositor) = self.compositor {
                        compositor.resize(&gpu.device, size.width, size.height);
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                // Update animations
                let now = Instant::now();
                let dt = (now - self.last_frame).as_secs_f32();
                self.last_frame = now;

                let viewport = self
                    .compositor
                    .as_ref()
                    .map(|c| c.logical_size())
                    .unwrap_or((1280.0, 720.0));
                self.menu_state.update(dt, viewport);

                if let Err(e) = self.render() {
                    eprintln!("Render error: {e}");
                }

                if let Some(ref window) = self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(ref window) = self.window {
            window.request_redraw();
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().expect("Failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app).expect("Event loop error");
}
