//! Glass Comparison Demo — Debug Mode
//!
//! Side-by-side comparison of glass_regular() and glass_clear() presets
//! over Apple-style background content (colored cards, circles, text, stripes).
//!
//! Controls:
//! - **Mouse drag**: Move the glass panel
//! - **R**: Cycle Regular / Regular (Dark) / Clear glass variant
//! - **T**: Toggle green tint on/off
//! - **1**: Toggle blur (backdrop blur pass)
//! - **2**: Toggle displacement (lens refraction)
//! - **3**: Toggle glass fill color
//! - **4**: Toggle tint overlay
//! - **5**: Toggle vibrancy
//! - **6**: Toggle brightness
//! - **7**: Toggle specular highlight
//! - **8**: Toggle fresnel rim
//! - **9**: Toggle inset shadow
//! - **0**: Toggle drop shadow
//! - **B**: Toggle border
//! - **Q/Escape**: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::materials::{DisplacementShape, LightingMode};
use lumina::compositor::BackdropConfig;
use lumina::{Color, Material, Quad, Renderer, Style};

use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const W: u32 = 600;
const H: u32 = 800;

#[derive(Clone, Copy, PartialEq)]
enum GlassVariant {
    Regular,
    RegularDark,
    Clear,
}

impl GlassVariant {
    fn name(&self) -> &'static str {
        match self {
            GlassVariant::Regular => "Regular",
            GlassVariant::RegularDark => "Regular (Dark)",
            GlassVariant::Clear => "Clear",
        }
    }

    fn next(self) -> Self {
        match self {
            GlassVariant::Regular => GlassVariant::RegularDark,
            GlassVariant::RegularDark => GlassVariant::Clear,
            GlassVariant::Clear => GlassVariant::Regular,
        }
    }
}

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    start_time: Instant,

    variant: GlassVariant,
    tinted: bool,
    glass_pos: (f32, f32),

    dragging: bool,
    drag_offset: (f32, f32),
    mouse_pos: (f32, f32),

    // FPS tracking
    frame_count: u32,
    fps_timer: Instant,
    current_fps: f32,

    // Debug toggles
    enable_blur: bool,
    enable_displacement: bool,
    enable_glass_fill: bool,
    enable_tint: bool,
    enable_vibrancy: bool,
    enable_brightness: bool,
    enable_specular: bool,
    enable_fresnel: bool,
    enable_inset: bool,
    enable_shadow: bool,
    enable_border: bool,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            start_time: Instant::now(),
            variant: GlassVariant::Clear,
            tinted: false,
            glass_pos: (100.0, 150.0),
            dragging: false,
            drag_offset: (0.0, 0.0),
            mouse_pos: (0.0, 0.0),

            frame_count: 0,
            fps_timer: Instant::now(),
            current_fps: 0.0,

            enable_blur: true,
            enable_displacement: true,
            enable_glass_fill: true,
            enable_tint: true,
            enable_vibrancy: true,
            enable_brightness: true,
            enable_specular: true,
            enable_fresnel: true,
            enable_inset: true,
            enable_shadow: true,
            enable_border: true,
        }
    }

    fn logical_pos(&self, x: f32, y: f32) -> (f32, f32) {
        if let Some(renderer) = &self.renderer {
            renderer.to_logical(x, y)
        } else {
            (x, y)
        }
    }

    fn is_point_in_glass(&self, x: f32, y: f32) -> bool {
        let (gx, gy) = self.glass_pos;
        x >= gx && x <= gx + 200.0 && y >= gy && y <= gy + 120.0
    }

    fn build_material(&self) -> Material {
        let v = self.variant;

        // Per-variant values: (blur, vibrancy, brightness)
        let (blur_r, vib, brt) = match v {
            GlassVariant::Regular => (48.0, 1.05, 0.02),
            GlassVariant::RegularDark => (48.0, 1.0, -0.30),
            GlassVariant::Clear => (4.0, 1.05, 0.02),
        };

        let blur_radius = if self.enable_blur { blur_r } else { 0.001 };
        let vibrancy = if self.enable_vibrancy { vib } else { 1.0 };
        let brightness = if self.enable_brightness { brt } else { 0.0 };

        let mut backdrop = BackdropConfig::default()
            .blur_radius(blur_radius)
            .vibrancy(vibrancy)
            .brightness(brightness);

        if self.enable_displacement {
            backdrop.displacement_shape = DisplacementShape::ConvexLens as u32;
            let (ds, des, ior) = match v {
                GlassVariant::Regular | GlassVariant::RegularDark => (0.55, 0.35, 1.45),
                GlassVariant::Clear => (0.65, 0.40, 1.50),
            };
            backdrop.displacement_strength = ds;
            backdrop.displacement_edge_strength = des;
            backdrop.displacement_ior = ior;
        }

        if self.enable_glass_fill {
            backdrop.glass_fill_color = match v {
                GlassVariant::Regular => Color::srgba(1.0, 1.0, 1.0, 0.72),
                GlassVariant::RegularDark => Color::srgba(0.18, 0.18, 0.20, 0.82),
                GlassVariant::Clear => Color::srgba(1.0, 1.0, 1.0, 0.06),
            };
        }

        if self.enable_tint {
            backdrop.tint = match v {
                GlassVariant::Regular | GlassVariant::RegularDark => Color::WHITE.with_alpha(0.85),
                GlassVariant::Clear => Color::WHITE.with_alpha(0.25),
            };
        }

        let mut mat = Material::new().backdrop_blur(backdrop);

        if self.enable_specular {
            let (si, ss) = match v {
                GlassVariant::Regular | GlassVariant::RegularDark => (0.25, 20.0),
                GlassVariant::Clear => (0.15, 24.0),
            };
            mat = mat.specular(si, ss);
        }

        if self.enable_fresnel {
            mat = mat.fresnel(match v {
                GlassVariant::Regular | GlassVariant::RegularDark => 0.3,
                GlassVariant::Clear => 0.5,
            });
        }

        mat = mat
            .light_position(0.5, -0.3)
            .dynamic_lighting(LightingMode::Cursor, 0.2);

        if self.enable_inset {
            let (ii, is) = match v {
                GlassVariant::Regular | GlassVariant::RegularDark => (0.08, 20.0),
                GlassVariant::Clear => (0.06, 20.0),
            };
            mat = mat.inset(ii, is);
        }

        if self.enable_shadow {
            let (sr, sa, so) = match v {
                GlassVariant::Regular => (20.0, 0.25, 4.0),
                GlassVariant::RegularDark => (20.0, 0.35, 4.0),
                GlassVariant::Clear => (16.0, 0.25, 3.0),
            };
            mat = mat.shadow(sr, Color::BLACK.with_alpha(sa), [0.0, so]);
        }

        if self.enable_border {
            let (bw, ba) = match v {
                GlassVariant::Regular => (1.0, 0.18),
                GlassVariant::RegularDark => (1.0, 0.12),
                GlassVariant::Clear => (0.8, 0.20),
            };
            mat = mat.border(bw, Color::WHITE.with_alpha(ba));
        }

        if self.tinted {
            mat = mat.glass_tint(Color::srgba(0.2, 0.7, 0.3, 0.25));
        }

        mat
    }

    fn on_off(enabled: bool) -> &'static str {
        if enabled { "ON" } else { "off" }
    }

    fn render(&mut self) {
        // FPS tracking
        self.frame_count += 1;
        let elapsed = self.fps_timer.elapsed().as_secs_f32();
        if elapsed >= 0.5 {
            self.current_fps = self.frame_count as f32 / elapsed;
            self.frame_count = 0;
            self.fps_timer = Instant::now();
        }

        let material = self.build_material();
        let glass_pos = self.glass_pos;
        let hud = format!(
            "[R]{} [T]tint={} | [1]blur={} [2]disp={} [3]fill={} [4]tint={} [5]vib={} [6]brt={} [7]spec={} [8]fres={} [9]inset={} [0]shad={} [B]bord={}",
            self.variant.name(),
            Self::on_off(self.tinted),
            Self::on_off(self.enable_blur),
            Self::on_off(self.enable_displacement),
            Self::on_off(self.enable_glass_fill),
            Self::on_off(self.enable_tint),
            Self::on_off(self.enable_vibrancy),
            Self::on_off(self.enable_brightness),
            Self::on_off(self.enable_specular),
            Self::on_off(self.enable_fresnel),
            Self::on_off(self.enable_inset),
            Self::on_off(self.enable_shadow),
            Self::on_off(self.enable_border),
        );

        let Some(renderer) = &mut self.renderer else {
            return;
        };
        let time = self.start_time.elapsed().as_secs_f32();
        let (w, h): (f32, f32) = renderer.size();

        // === Background quads ===
        // Layout matches Apple's LiquidGlassPlayground DraggableLab exactly.
        // VStack(spacing: 24), centered horizontally.
        let mut quads: Vec<Quad> = Vec::new();
        let spacing = 24.0;

        // Row positions (VStack layout, top-down)
        // Title: ~y=40, height ~48
        // Description: ~y=100, height ~40
        // App labels: ~y=164, height ~22
        // Cards: ~y=210
        // Circles: y after cards + spacing
        // Lorem ipsum: y after circles + spacing
        // Icons: y after lorem + spacing
        // Stripes: y after icons + spacing

        // === Cards A-E: 60x60, cornerRadius 8, spacing 12 ===
        // SwiftUI system colors (light mode)
        let card_colors = [
            Color::srgb(1.0, 0.23, 0.19),  // .red
            Color::srgb(0.20, 0.78, 0.35), // .green
            Color::srgb(0.0, 0.48, 1.0),   // .blue
            Color::srgb(1.0, 0.58, 0.0),   // .orange
            Color::srgb(0.69, 0.32, 0.87), // .purple
        ];
        let card_w = 60.0;
        let card_gap = 12.0;
        let total_cards = 5.0 * card_w + 4.0 * card_gap;
        let card_x0 = (w - total_cards) / 2.0;
        let card_y = 250.0;
        for (i, color) in card_colors.iter().enumerate() {
            quads.push(
                Quad::new()
                    .at(card_x0 + i as f32 * (card_w + card_gap), card_y)
                    .size(card_w, card_w)
                    .color(*color)
                    .corner_radius(8.0),
            );
        }

        // === Four colored circles: 40x40, spacing 20 ===
        let circle_colors = [
            Color::srgb(1.0, 0.80, 0.0),   // .yellow
            Color::srgb(0.0, 0.78, 0.75),  // .mint
            Color::srgb(0.20, 0.68, 0.90), // .cyan
            Color::srgb(0.19, 0.69, 0.78), // .teal
        ];
        let cd = 40.0;
        let cg = 20.0;
        let tc = 4.0 * cd + 3.0 * cg;
        let cx0 = (w - tc) / 2.0;
        let cy = card_y + card_w + spacing;
        for (i, color) in circle_colors.iter().enumerate() {
            quads.push(
                Quad::new()
                    .at(cx0 + i as f32 * (cd + cg), cy)
                    .size(cd, cd)
                    .color(*color)
                    .corner_radius(cd / 2.0),
            );
        }

        // === Icon circles (proxy for SF Symbols): ~28x28, spacing 16 ===
        let icon_colors = [
            Color::srgb(1.0, 0.80, 0.0),   // star - .yellow
            Color::srgb(1.0, 0.23, 0.19),  // heart - .red
            Color::srgb(1.0, 0.58, 0.0),   // bolt - .orange
            Color::srgb(0.20, 0.78, 0.35), // leaf - .green
            Color::srgb(0.0, 0.48, 1.0),   // drop - .blue
        ];
        let icon_size = 28.0;
        let icon_gap = 16.0;
        let ti = 5.0 * icon_size + 4.0 * icon_gap;
        let ix0 = (w - ti) / 2.0;
        // lorem ipsum text takes ~2 lines, roughly 44px
        let lorem_y = cy + cd + spacing;
        let iy = lorem_y + 44.0 + spacing;
        for (i, color) in icon_colors.iter().enumerate() {
            quads.push(
                Quad::new()
                    .at(ix0 + i as f32 * (icon_size + icon_gap), iy)
                    .size(icon_size, icon_size)
                    .color(*color)
                    .corner_radius(icon_size / 2.0),
            );
        }

        // === Striped pattern: 20 alternating black/white, 8px wide, 4px gap, 80px tall ===
        let sw = 8.0;
        let sg = 4.0;
        let ns = 20;
        let ts = ns as f32 * sw + (ns - 1) as f32 * sg;
        let sx0 = (w - ts) / 2.0;
        let sy = iy + icon_size + spacing;
        for i in 0..ns {
            let stripe_color = if i % 2 == 0 {
                Color::BLACK
            } else {
                Color::WHITE
            };
            quads.push(
                Quad::new()
                    .at(sx0 + i as f32 * (sw + sg), sy)
                    .size(sw, 80.0)
                    .color(stripe_color),
            );
        }

        // === Glass panel ===
        let (gx, gy) = glass_pos;
        let gw = 200.0;
        let gh = 120.0;

        quads.push(
            Quad::new().at(gx, gy).size(gw, gh).z(1.0).with_style(
                Style::new()
                    .background(Color::TRANSPARENT)
                    .corner_radius(60.0)
                    .with_material(material),
            ),
        );

        // === Text (matches Apple DraggableLab layout) ===
        // Title: .largeTitle.bold(), centered
        renderer
            .text("Background Content")
            .at(120.0, 40.0)
            .size(36.0)
            .color(Color::BLACK)
            .z(0.0)
            .queue();

        // Description: .body, .secondary, centered, maxWidth 400
        renderer
            .text("Drag the glass panel across this area to observe how")
            .at(70.0, 100.0)
            .size(15.0)
            .color(Color::srgb(0.55, 0.55, 0.58))
            .z(0.0)
            .queue();
        renderer
            .text("different glass settings affect the content underneath.")
            .at(75.0, 120.0)
            .size(15.0)
            .color(Color::srgb(0.55, 0.55, 0.58))
            .z(0.0)
            .queue();

        // App labels: .title3, with icon colors
        renderer
            .text("Photos")
            .at(155.0, 168.0)
            .size(20.0)
            .color(Color::srgb(0.0, 0.48, 1.0))
            .z(0.0)
            .queue();
        renderer
            .text("Music")
            .at(265.0, 168.0)
            .size(20.0)
            .color(Color::srgb(1.0, 0.18, 0.33))
            .z(0.0)
            .queue();
        renderer
            .text("Mail")
            .at(370.0, 168.0)
            .size(20.0)
            .color(Color::srgb(0.35, 0.34, 0.84))
            .z(0.0)
            .queue();

        // Card labels A-E: .title2.bold(), white, centered on each card
        let labels = ["A", "B", "C", "D", "E"];
        for (i, label) in labels.iter().enumerate() {
            let x = card_x0 + i as f32 * (card_w + card_gap) + card_w / 2.0 - 8.0;
            renderer
                .text(label)
                .at(x, card_y + 18.0)
                .size(22.0)
                .color(Color::WHITE)
                .z(0.5)
                .queue();
        }

        // Lorem ipsum: .callout, .black, centered, maxWidth 400
        renderer
            .text("Lorem ipsum dolor sit amet, consectetur adipiscing elit. Sed do")
            .at(60.0, lorem_y)
            .size(14.0)
            .color(Color::BLACK)
            .z(0.0)
            .queue();
        renderer
            .text("eiusmod tempor incididunt ut labore et dolore magna aliqua.")
            .at(68.0, lorem_y + 20.0)
            .size(14.0)
            .color(Color::BLACK)
            .z(0.0)
            .queue();

        // Test label on glass (z=2, above glass)
        let text_color = if self.variant == GlassVariant::RegularDark {
            Color::WHITE
        } else {
            Color::BLACK
        };
        renderer
            .text("Test 123")
            .at(gx + (gw - 130.0) / 2.0, gy + (gh - 26.0) / 2.0)
            .size(36.0)
            .color(text_color)
            .z(2.0)
            .queue();

        // FPS counter (top right)
        let fps_text = format!("{:.0} fps", self.current_fps);
        renderer
            .text(&fps_text)
            .at(w - 70.0, 10.0)
            .size(14.0)
            .color(Color::srgb(0.4, 0.4, 0.4))
            .z(3.0)
            .queue();

        renderer
            .text(&hud)
            .at(10.0, h - 20.0)
            .size(11.0)
            .color(Color::srgb(0.3, 0.3, 0.3))
            .z(3.0)
            .queue();

        let result = renderer
            .frame(wgpu::Color::WHITE, time)
            .map(|frame| frame.quads(&quads).present());

        match result {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => eprintln!("Render error: {e}"),
            Err(e) => eprintln!("Frame error: {e}"),
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window = Arc::new(
            event_loop
                .create_window(
                    WindowAttributes::default()
                        .with_title("Lumina — Glass Comparison (Debug)")
                        .with_inner_size(winit::dpi::LogicalSize::new(W, H)),
                )
                .unwrap(),
        );
        let size = window.inner_size();
        let renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        ))
        .expect("Failed to create renderer");

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();

        println!("Glass Comparison Demo (Debug)");
        println!("  R — Cycle Regular / Regular (Dark) / Clear");
        println!("  T — Toggle green tint");
        println!("  1 — Toggle blur");
        println!("  2 — Toggle displacement (refraction)");
        println!("  3 — Toggle glass fill color");
        println!("  4 — Toggle tint overlay");
        println!("  5 — Toggle vibrancy");
        println!("  6 — Toggle brightness");
        println!("  7 — Toggle specular highlight");
        println!("  8 — Toggle fresnel rim");
        println!("  9 — Toggle inset shadow");
        println!("  0 — Toggle drop shadow");
        println!("  B — Toggle border");
        println!("  Q — Quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if let Some(renderer) = &mut self.renderer {
            renderer.handle_window_event(&event);
        }

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => event_loop.exit(),
                    PhysicalKey::Code(KeyCode::KeyR) => {
                        self.variant = self.variant.next();
                        println!("Variant: {}", self.variant.name());
                    }
                    PhysicalKey::Code(KeyCode::KeyT) => {
                        self.tinted = !self.tinted;
                        println!("Tint: {}", Self::on_off(self.tinted));
                    }
                    PhysicalKey::Code(KeyCode::Digit1) => {
                        self.enable_blur = !self.enable_blur;
                        println!("Blur: {}", Self::on_off(self.enable_blur));
                    }
                    PhysicalKey::Code(KeyCode::Digit2) => {
                        self.enable_displacement = !self.enable_displacement;
                        println!("Displacement: {}", Self::on_off(self.enable_displacement));
                    }
                    PhysicalKey::Code(KeyCode::Digit3) => {
                        self.enable_glass_fill = !self.enable_glass_fill;
                        println!("Glass fill: {}", Self::on_off(self.enable_glass_fill));
                    }
                    PhysicalKey::Code(KeyCode::Digit4) => {
                        self.enable_tint = !self.enable_tint;
                        println!("Tint overlay: {}", Self::on_off(self.enable_tint));
                    }
                    PhysicalKey::Code(KeyCode::Digit5) => {
                        self.enable_vibrancy = !self.enable_vibrancy;
                        println!("Vibrancy: {}", Self::on_off(self.enable_vibrancy));
                    }
                    PhysicalKey::Code(KeyCode::Digit6) => {
                        self.enable_brightness = !self.enable_brightness;
                        println!("Brightness: {}", Self::on_off(self.enable_brightness));
                    }
                    PhysicalKey::Code(KeyCode::Digit7) => {
                        self.enable_specular = !self.enable_specular;
                        println!("Specular: {}", Self::on_off(self.enable_specular));
                    }
                    PhysicalKey::Code(KeyCode::Digit8) => {
                        self.enable_fresnel = !self.enable_fresnel;
                        println!("Fresnel: {}", Self::on_off(self.enable_fresnel));
                    }
                    PhysicalKey::Code(KeyCode::Digit9) => {
                        self.enable_inset = !self.enable_inset;
                        println!("Inset: {}", Self::on_off(self.enable_inset));
                    }
                    PhysicalKey::Code(KeyCode::Digit0) => {
                        self.enable_shadow = !self.enable_shadow;
                        println!("Shadow: {}", Self::on_off(self.enable_shadow));
                    }
                    PhysicalKey::Code(KeyCode::KeyB) => {
                        self.enable_border = !self.enable_border;
                        println!("Border: {}", Self::on_off(self.enable_border));
                    }
                    _ => {}
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = self.logical_pos(position.x as f32, position.y as f32);
                self.mouse_pos = (x, y);
                if self.dragging {
                    self.glass_pos = (x - self.drag_offset.0, y - self.drag_offset.1);
                }
            }

            WindowEvent::MouseInput { state, button, .. } => {
                if button == winit::event::MouseButton::Left {
                    match state {
                        ElementState::Pressed => {
                            let (mx, my) = self.mouse_pos;
                            if self.is_point_in_glass(mx, my) {
                                self.dragging = true;
                                self.drag_offset = (mx - self.glass_pos.0, my - self.glass_pos.1);
                            }
                        }
                        ElementState::Released => self.dragging = false,
                    }
                }
            }

            WindowEvent::RedrawRequested => {
                self.render();
                if let Some(window) = &self.window {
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
    tracing_subscriber::fmt::init();
    let event_loop = EventLoop::new().expect("Failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new();
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("Event loop error: {e}");
    }
}
