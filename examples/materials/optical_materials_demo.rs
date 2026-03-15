//! Optical Materials Demo
//!
//! Showcases Lumina's advanced optical material effects:
//! - **Specular Highlights**: Bright edge reflections simulating curved surfaces
//! - **Inset Shadows**: Edge darkening for physical depth
//! - **Dynamic Lighting**: Cursor-relative lighting responses
//!
//! Material Presets Demonstrated:
//! - `liquid_glass()`: Apple-style translucent panels
//! - `holographic()`: Sci-fi game HUD elements
//! - `machined_metal()`: Premium hardware controls
//! - `touch_surface()`: Kiosk-style interactive buttons
//! - `chrome_bar()`: Window title bars
//! - `energy_field()`: Force field effects
//!
//! Controls:
//! - **Mouse**: Move cursor to see dynamic lighting response
//! - **1-6**: Switch between material presets
//! - **Space**: Toggle animation
//! - **Q/Escape**: Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use lumina::api::Color;
use lumina::{CursorPosition, Material, Quad, Renderer};

use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const WINDOW_WIDTH: u32 = 1200;
const WINDOW_HEIGHT: u32 = 800;
const FPS_SAMPLE_COUNT: usize = 60;

// ============================================================================
// Material Preset Info
// ============================================================================

struct PresetInfo {
    name: &'static str,
    create: fn() -> Material,
    fill_color: Color,
    material_id: u32,
}

fn create_presets() -> Vec<PresetInfo> {
    vec![
        PresetInfo {
            name: "Liquid Glass",
            create: Material::liquid_glass,
            fill_color: Color::srgba(0.1, 0.1, 0.12, 0.7),
            material_id: 0,
        },
        PresetInfo {
            name: "Holographic",
            create: Material::holographic,
            fill_color: Color::srgba(0.2, 0.4, 0.6, 0.7),
            material_id: 0,
        },
        PresetInfo {
            name: "Machined Metal",
            create: Material::machined_metal,
            fill_color: Color::srgba(0.7, 0.72, 0.75, 1.0),
            material_id: 0,
        },
        PresetInfo {
            name: "Touch Surface",
            create: Material::touch_surface,
            fill_color: Color::srgba(0.15, 0.18, 0.22, 1.0),
            material_id: 0,
        },
        PresetInfo {
            name: "Chrome Bar",
            create: Material::chrome_bar,
            fill_color: Color::srgba(0.85, 0.87, 0.9, 0.9),
            material_id: 0,
        },
        PresetInfo {
            name: "Energy Field",
            create: Material::energy_field,
            fill_color: Color::srgba(0.2, 0.6, 0.9, 0.6),
            material_id: 0,
        },
    ]
}

// ============================================================================
// Application State
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    start_time: Instant,
    frame_times: VecDeque<f64>,
    cursor_pos: (f32, f32),
    selected_preset: usize,
    presets: Vec<PresetInfo>,
    animating: bool,
    // Material IDs for selected versions (with border highlight)
    selected_material_ids: Vec<u32>,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            start_time: Instant::now(),
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            cursor_pos: (0.0, 0.0),
            selected_preset: 0,
            presets: create_presets(),
            animating: true,
            selected_material_ids: Vec::new(),
        }
    }

    fn calculate_fps(&self) -> f64 {
        if self.frame_times.len() < 2 {
            return 0.0;
        }
        let total: f64 = self.frame_times.iter().sum();
        let avg_frame_time = total / self.frame_times.len() as f64;
        1.0 / avg_frame_time
    }

    fn create_background_quads(&self, width: f32, height: f32, time: f32) -> Vec<Quad> {
        let mut quads = Vec::new();

        // Animated background with colorful shapes
        let base_hue = if self.animating { time * 0.1 } else { 0.0 };

        for i in 0..12 {
            let angle = (i as f32 / 12.0) * std::f32::consts::TAU + base_hue;
            let radius = 200.0 + (time * 0.5 + i as f32).sin() * 50.0;

            let cx = width / 2.0 + angle.cos() * radius;
            let cy = height / 2.0 + angle.sin() * radius;

            let hue = (i as f32 / 12.0 + base_hue * 0.1) % 1.0;
            let color = hsv_to_rgb(hue, 0.7, 0.9);

            quads.push(
                Quad::new()
                    .at(cx - 60.0, cy - 60.0)
                    .size(120.0, 120.0)
                    .corner_radii([60.0; 4])
                    .color(color),
            );
        }

        // Additional floating shapes
        for i in 0..8 {
            let t = time * 0.3 + i as f32 * 0.8;
            let x = (t.sin() * 0.4 + 0.5) * width;
            let y = (t.cos() * 0.3 + 0.5) * height;

            let hue = (i as f32 / 8.0 + base_hue * 0.15) % 1.0;
            let color = hsv_to_rgb(hue, 0.6, 0.8);

            quads.push(
                Quad::new()
                    .at(x - 40.0, y - 40.0)
                    .size(80.0, 80.0)
                    .corner_radii([16.0; 4])
                    .color(color),
            );
        }

        quads
    }

    fn create_main_panel_quad(&self) -> Quad {
        let preset = &self.presets[self.selected_preset];

        Quad::new()
            .at(100.0, 150.0)
            .size(500.0, 400.0)
            .corner_radii([24.0; 4])
            .color(preset.fill_color)
            .material(preset.material_id)
    }

    fn create_small_samples(&self) -> Vec<Quad> {
        let mut quads = Vec::new();
        let start_x = 650.0;
        let start_y = 150.0;
        let card_width = 240.0;
        let card_height = 100.0;
        let spacing = 10.0;

        for (i, preset) in self.presets.iter().enumerate() {
            let y = start_y + (i as f32) * (card_height + spacing);
            let is_selected = i == self.selected_preset;

            let base_color = if is_selected {
                Color::srgba(
                    (preset.fill_color.r * 1.1).min(1.0),
                    (preset.fill_color.g * 1.1).min(1.0),
                    (preset.fill_color.b * 1.1).min(1.0),
                    preset.fill_color.a,
                )
            } else {
                preset.fill_color
            };

            let material_id = if is_selected {
                self.selected_material_ids[i]
            } else {
                preset.material_id
            };

            quads.push(
                Quad::new()
                    .at(start_x, y)
                    .size(card_width, card_height)
                    .corner_radii([12.0; 4])
                    .color(base_color)
                    .material(material_id),
            );
        }

        quads
    }
}

// ============================================================================
// Event Handling
// ============================================================================

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Optical Materials Demo - Lumina")
            .with_inner_size(winit::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();

        // Renderer handles ALL GPU initialization automatically
        let mut renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        ))
        .expect("Failed to create renderer");

        // Register material presets with the renderer's internal compositor
        for preset in &mut self.presets {
            let material = (preset.create)().build();
            preset.material_id = renderer
                .compositor_mut()
                .materials_mut()
                .expect("compositor initialized")
                .get_or_insert(material);
        }

        // Register selected versions (with border highlight)
        for preset in &self.presets {
            let selected_material = (preset.create)()
                .border(2.0, Color::WHITE.with_alpha(0.6))
                .build();
            let id = renderer
                .compositor_mut()
                .materials_mut()
                .expect("compositor initialized")
                .get_or_insert(selected_material);
            self.selected_material_ids.push(id);
        }

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();

        println!("Lumina v{} - Optical Materials Demo", lumina::VERSION);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == winit::event::ElementState::Pressed {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            self.animating = !self.animating;
                        }
                        PhysicalKey::Code(KeyCode::Digit1) => self.selected_preset = 0,
                        PhysicalKey::Code(KeyCode::Digit2) => self.selected_preset = 1,
                        PhysicalKey::Code(KeyCode::Digit3) => self.selected_preset = 2,
                        PhysicalKey::Code(KeyCode::Digit4) => self.selected_preset = 3,
                        PhysicalKey::Code(KeyCode::Digit5) => self.selected_preset = 4,
                        PhysicalKey::Code(KeyCode::Digit6) => self.selected_preset = 5,
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            if self.selected_preset > 0 {
                                self.selected_preset -= 1;
                            }
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            if self.selected_preset < self.presets.len() - 1 {
                                self.selected_preset += 1;
                            }
                        }
                        _ => {}
                    }
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = (position.x as f32, position.y as f32);
            }

            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
            }

            WindowEvent::RedrawRequested => {
                let frame_start = Instant::now();

                // Get renderer size before any mutable borrows
                let Some((width, height)) = self.renderer.as_ref().map(|r| r.size()) else {
                    return;
                };
                let time = self.start_time.elapsed().as_secs_f32();

                // Build all quads first (immutable borrows of self)
                let mut quads = self.create_background_quads(width, height, time);
                quads.push(self.create_main_panel_quad());
                quads.extend(self.create_small_samples());

                // Cursor position for dynamic lighting
                let cursor = CursorPosition::at(self.cursor_pos.0, self.cursor_pos.1);

                let clear_color = wgpu::Color {
                    r: 0.02,
                    g: 0.06,
                    b: 0.12,
                    a: 1.0,
                };

                // Now borrow renderer mutably for rendering
                let Some(renderer) = &mut self.renderer else {
                    return;
                };

                // Simple high-level render call!
                let result = renderer
                    .frame(clear_color, time)
                    .map(|frame| frame.cursor(&cursor).quads(&quads).present());

                match result {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => eprintln!("Render error: {e}"),
                    Err(e) => eprintln!("Frame error: {e}"),
                }

                // Track frame time and update FPS
                let frame_time = frame_start.elapsed().as_secs_f64();
                self.frame_times.push_back(frame_time);
                if self.frame_times.len() > FPS_SAMPLE_COUNT {
                    self.frame_times.pop_front();
                }

                if let Some(window) = &self.window {
                    let fps = self.calculate_fps();
                    let preset = &self.presets[self.selected_preset];
                    window.set_title(&format!(
                        "Optical Materials - {} | {:.0} FPS | Move cursor for lighting",
                        preset.name, fps
                    ));
                    window.request_redraw();
                }
            }

            _ => {}
        }
    }
}

// ============================================================================
// Utilities
// ============================================================================

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> Color {
    let h = h * 6.0;
    let i = h.floor() as i32;
    let f = h - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));

    let (r, g, b) = match i % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };

    Color::srgba(r, g, b, 1.0)
}

// ============================================================================
// Main
// ============================================================================

fn main() {
    tracing_subscriber::fmt::init();

    println!("Optical Materials Demo");
    println!("======================");
    println!();
    println!("This demo showcases Lumina's advanced optical material effects:");
    println!("- Specular highlights with Fresnel rim lighting");
    println!("- Inset shadows for physical depth");
    println!("- Dynamic lighting (cursor-relative)");
    println!();
    println!("Controls:");
    println!("  Mouse      - Move cursor to see lighting response");
    println!("  1-6        - Select material preset");
    println!("  Up/Down    - Navigate presets");
    println!("  Space      - Toggle background animation");
    println!("  Q/Escape   - Quit");
    println!();

    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
