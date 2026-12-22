//! Optical Materials Demo
//!
//! Showcases Lumina's advanced optical material effects:
//! - **Specular Highlights**: Bright edge reflections simulating curved surfaces
//! - **Inset Shadows**: Edge darkening for physical depth
//! - **Dynamic Lighting**: Cursor-relative lighting responses
//!
//! Material Presets Demonstrated:
//! - `glass(GlassVariant::Regular, ColorScheme::Light)`: the measured frosted panel
//! - `holographic()`: Sci-fi game HUD elements
//! - `machined_metal()`: Premium hardware controls
//! - `touch_surface()`: Kiosk-style interactive buttons
//! - `chrome_bar()`: Window title bars
//! - `energy_field()`: Force field effects
//!
//! Controls:
//! - **Mouse**: Move cursor to see dynamic lighting response
//! - **1-6 / Up/Down / Click**: Switch between material presets
//! - **Space**: Pause/resume background animation
//! - **Q/Escape**: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::VecDeque;
use std::time::Instant;

#[cfg(feature = "text")]
use lumina::RenderLayer;
use lumina::api::Color;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{ColorScheme, CursorPosition, GlassVariant, Material, Quad};

use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};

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
            name: "Regular Glass",
            create: || Material::glass(GlassVariant::Regular, ColorScheme::Light),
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

struct OpticalMaterialsApp {
    frame_times: VecDeque<f64>,
    frame_count: u64,
    cursor_pos: (f32, f32),
    selected_preset: usize,
    presets: Vec<PresetInfo>,
    animating: bool,
    anim_time: f64,
    // Material IDs for selected versions (with border highlight)
    selected_material_ids: Vec<u32>,
}

impl OpticalMaterialsApp {
    fn new() -> Self {
        Self {
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            cursor_pos: (0.0, 0.0),
            selected_preset: 0,
            presets: create_presets(),
            animating: true,
            anim_time: 0.0,
            selected_material_ids: Vec::new(),
        }
    }

    fn preset_card_rect(index: usize) -> (f32, f32, f32, f32) {
        let start_x = 660.0;
        let start_y = 70.0;
        let card_width = 360.0;
        let card_height = 96.0;
        let spacing = 12.0;
        let y = start_y + (index as f32) * (card_height + spacing);
        (start_x, y, card_width, card_height)
    }

    fn hit_test_preset(&self, x: f32, y: f32) -> Option<usize> {
        for i in 0..self.presets.len() {
            let (cx, cy, cw, ch) = Self::preset_card_rect(i);
            if x >= cx && x <= cx + cw && y >= cy && y <= cy + ch {
                return Some(i);
            }
        }
        None
    }

    fn calculate_fps(&self) -> f64 {
        if self.frame_times.len() < 2 {
            return 0.0;
        }
        let total: f64 = self.frame_times.iter().sum();
        let avg_frame_time = total / self.frame_times.len() as f64;
        1.0 / avg_frame_time
    }

    fn create_background_quads(&self, width: f32, height: f32, time: f64) -> Vec<Quad> {
        let mut quads = Vec::new();

        // Animated background driven by accumulated anim_time so pausing freezes smoothly in place.
        let base_hue = time * 0.1;

        for i in 0..12 {
            let angle = f64::from(i) / 12.0 * std::f64::consts::TAU + base_hue;
            let radius = 200.0 + (time * 0.5 + f64::from(i)).sin() as f32 * 50.0;

            let cx = width / 2.0 + angle.cos() as f32 * radius;
            let cy = height / 2.0 + angle.sin() as f32 * radius;

            let hue = ((f64::from(i) / 12.0 + base_hue * 0.1) % 1.0) as f32;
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
            let t = time * 0.3 + f64::from(i) * 0.8;
            let x = (t.sin() * 0.4 + 0.5) as f32 * width;
            let y = (t.cos() * 0.3 + 0.5) as f32 * height;

            let hue = ((f64::from(i) / 8.0 + base_hue * 0.15) % 1.0) as f32;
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
            .at(80.0, 120.0)
            .size(520.0, 480.0)
            .corner_radii([24.0; 4])
            .color(preset.fill_color)
            .material(preset.material_id)
    }

    fn create_small_samples(&self) -> Vec<Quad> {
        let mut quads = Vec::new();

        for (i, preset) in self.presets.iter().enumerate() {
            let (start_x, y, card_width, card_height) = Self::preset_card_rect(i);
            let is_selected = i == self.selected_preset;

            let base_color = if is_selected {
                Color::srgba(
                    (preset.fill_color.linear_r() * 1.1).min(1.0),
                    (preset.fill_color.linear_g() * 1.1).min(1.0),
                    (preset.fill_color.linear_b() * 1.1).min(1.0),
                    preset.fill_color.alpha(),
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

impl App for OpticalMaterialsApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        // Register material presets with the renderer's internal compositor
        for preset in &mut self.presets {
            let material = (preset.create)().build().unwrap();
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
                .build()
                .unwrap();
            let id = renderer
                .compositor_mut()
                .materials_mut()
                .expect("compositor initialized")
                .get_or_insert(selected_material);
            self.selected_material_ids.push(id);
        }

        println!("Lumina v{} - Optical Materials Demo", lumina::VERSION);
        Ok(())
    }

    // Animate continuously while unpaused; idle when paused (cursor movement
    // and clicks still trigger redraws via AppLoop).
    fn is_animating(&self) -> bool {
        self.animating
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::KeyboardInput { event, .. }
                if event.state == winit::event::ElementState::Pressed =>
            {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                        cx.exit();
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
                    PhysicalKey::Code(KeyCode::ArrowUp) if self.selected_preset > 0 => {
                        self.selected_preset -= 1;
                    }
                    PhysicalKey::Code(KeyCode::ArrowDown)
                        if self.selected_preset < self.presets.len() - 1 =>
                    {
                        self.selected_preset += 1;
                    }
                    _ => {}
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = cx.renderer.to_logical(position.x as f32, position.y as f32);
            }

            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                if let Some(idx) = self.hit_test_preset(self.cursor_pos.0, self.cursor_pos.1) {
                    self.selected_preset = idx;
                }
            }

            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let frame_start = Instant::now();

        if self.animating {
            self.anim_time += f64::from(frame.dt);
        }
        let time = self.anim_time;
        let (width, height) = (frame.width, frame.height);

        // Build all quads first (immutable borrows of self)
        let mut quads = self.create_background_quads(width, height, time);
        quads.push(self.create_main_panel_quad());
        quads.extend(self.create_small_samples());

        #[cfg(feature = "text")]
        {
            let selected = &self.presets[self.selected_preset];

            // Legible dark label pill on main showcase panel
            quads.push(
                Quad::new()
                    .at(100.0, 140.0)
                    .size(310.0, 56.0)
                    .color(Color::srgba(0.05, 0.07, 0.12, 0.78))
                    .corner_radius(10.0)
                    .layer(RenderLayer::Overlay),
            );
            frame
                .renderer
                .text(selected.name)
                .at(116.0, 149.0)
                .size(18.0)
                .color(Color::WHITE)
                .layer(RenderLayer::Overlay)
                .queue();
            frame
                .renderer
                .text("Move cursor across surface for dynamic lighting")
                .at(116.0, 173.0)
                .size(12.0)
                .color(Color::srgba(0.78, 0.84, 0.94, 0.9))
                .layer(RenderLayer::Overlay)
                .queue();

            // Labels on all 6 preset cards
            for (i, preset) in self.presets.iter().enumerate() {
                let (cx, cy, cw, ch) = Self::preset_card_rect(i);
                let is_selected = i == self.selected_preset;
                quads.push(
                    Quad::new()
                        .at(cx + 12.0, cy + ch - 36.0)
                        .size(cw - 24.0, 26.0)
                        .color(Color::srgba(0.04, 0.06, 0.10, 0.75))
                        .corner_radius(6.0)
                        .layer(RenderLayer::Overlay),
                );
                let label = if is_selected {
                    format!("{}. {}  (active)", i + 1, preset.name)
                } else {
                    format!("{}. {}", i + 1, preset.name)
                };
                frame
                    .renderer
                    .text(&label)
                    .at(cx + 22.0, cy + ch - 30.0)
                    .size(13.0)
                    .color(if is_selected {
                        Color::srgb(0.55, 0.9, 1.0)
                    } else {
                        Color::WHITE
                    })
                    .layer(RenderLayer::Overlay)
                    .queue();
            }

            // Bottom HUD controls bar
            let hud_h = 38.0;
            let hud_y = (height - hud_h - 16.0).max(16.0);
            quads.push(
                Quad::new()
                    .at(80.0, hud_y)
                    .size((width - 160.0).max(400.0), hud_h)
                    .color(Color::srgba(0.05, 0.07, 0.12, 0.84))
                    .corner_radius(8.0)
                    .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.14))
                    .layer(RenderLayer::Overlay),
            );
            let hud_text = format!(
                "1-6 / Up/Down / Click: Preset | Mouse: Light | Space: {} | Q/Esc: Quit",
                if self.animating {
                    "Pause"
                } else {
                    "Resume (Paused)"
                }
            );
            frame
                .renderer
                .text(&hud_text)
                .at(96.0, hud_y + 11.0)
                .size(13.0)
                .color(Color::srgba(0.86, 0.90, 0.98, 0.95))
                .layer(RenderLayer::Overlay)
                .queue();
        }

        // Cursor position for dynamic lighting
        let cursor = CursorPosition::at(self.cursor_pos.0, self.cursor_pos.1);

        let clear_color = wgpu::Color {
            r: 0.02,
            g: 0.06,
            b: 0.12,
            a: 1.0,
        };

        // Simple high-level render call!
        frame
            .renderer
            .frame(clear_color, time)?
            .cursor(&cursor)
            .quads(&quads)
            .present()?;

        // Track frame time and report FPS periodically (the window title is
        // owned by the runner, so stats go to stdout).
        let frame_time = frame_start.elapsed().as_secs_f64();
        self.frame_times.push_back(frame_time);
        if self.frame_times.len() > FPS_SAMPLE_COUNT {
            self.frame_times.pop_front();
        }
        self.frame_count += 1;
        if self.frame_count.is_multiple_of(180) {
            let preset = &self.presets[self.selected_preset];
            println!(
                "Optical Materials - {} | {:.0} FPS | Move cursor for lighting",
                preset.name,
                self.calculate_fps()
            );
        }

        Ok(())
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
    println!("  1-6/Click  - Select material preset");
    println!("  Up/Down    - Navigate presets");
    println!("  Space      - Pause/resume background animation");
    println!("  Q/Escape   - Quit");
    println!();

    AppLoop::new("Optical Materials Demo - Lumina")
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .run(OpticalMaterialsApp::new())
        .expect("event loop failed");
}
