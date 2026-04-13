//! Liquid Glass Interactive Demo
//!
//! Interactive demo for testing and verifying liquid glass lens effects.
//! Drag the glass shape around to observe distortion behavior in real-time.
//!
//! Controls:
//! - **Mouse drag**: Move the glass shape
//! - **1**: Circle
//! - **2**: Squircle (iOS-style)
//! - **3**: Horizontal squircle (3:1 ratio)
//! - **4**: Pentagon
//! - **5**: Vertical capsule (thick line with rounded ends)
//! - **R**: Cycle Regular / Regular (Dark) / Clear glass variant
//! - **T**: Toggle green tint on/off
//! - **+/-**: Increase/decrease displacement strength
//! - **e/E**: Increase/decrease edge refraction strength
//! - **C**: Toggle convex/concave lens
//! - **P**: Toggle profiler overlay (requires `profiler` feature)
//! - **Q/Escape**: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::{
    AlignItems, Color, Dimension, DisplacementShape, FlexDirection, JustifyContent, Material, Quad,
    Renderer, Shape, Style, View, ViewTree,
};

use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const WINDOW_WIDTH: u32 = 1000;
const WINDOW_HEIGHT: u32 = 700;

// ============================================================================
// Shape Types
// ============================================================================

#[derive(Clone, Copy, PartialEq, Debug)]
enum GlassShape {
    Circle,
    Squircle,
    HorizontalSquircle,
    Pentagon,
    Capsule,
}

impl GlassShape {
    fn name(&self) -> &'static str {
        match self {
            GlassShape::Circle => "Circle",
            GlassShape::Squircle => "Squircle",
            GlassShape::HorizontalSquircle => "Horizontal (3:1)",
            GlassShape::Pentagon => "Pentagon",
            GlassShape::Capsule => "Capsule",
        }
    }

    fn size(&self) -> (f32, f32) {
        match self {
            GlassShape::Circle => (200.0, 200.0),
            GlassShape::Squircle => (200.0, 200.0),
            GlassShape::HorizontalSquircle => (300.0, 100.0),
            GlassShape::Pentagon => (220.0, 220.0),
            GlassShape::Capsule => (60.0, 200.0),
        }
    }
}

// ============================================================================
// Application State
// ============================================================================

/// Glass variant: Regular, Regular (Dark), or Clear.
#[derive(Clone, Copy, PartialEq, Debug)]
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

    // Glass shape state
    glass_shape: GlassShape,
    glass_variant: GlassVariant,
    glass_tinted: bool,
    glass_pos: (f32, f32),
    lens_strength: f32,    // displacement strength from preset
    edge_strength: f32,    // edge refraction strength from preset
    ior: f32,              // index of refraction from preset
    is_convex: bool,       // convex vs concave lens
    rotation_degrees: f32, // rotation angle in degrees

    // Drag state
    dragging: bool,
    drag_offset: (f32, f32),
    mouse_pos: (f32, f32),

    // Background ViewTree (text content to be distorted)
    background_tree: Option<ViewTree>,

    // FPS tracking
    frame_count: u32,
    fps_timer: Instant,
    current_fps: f32,

    // Profiler overlay
    #[cfg(feature = "profiler")]
    show_profiler: bool,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            start_time: Instant::now(),

            glass_shape: GlassShape::Squircle,
            glass_variant: GlassVariant::Regular,
            glass_tinted: false,
            glass_pos: (400.0, 250.0),
            // Match glass_regular() preset defaults
            lens_strength: 0.55,
            edge_strength: 0.35,
            ior: 1.45,
            is_convex: true,
            rotation_degrees: 0.0,

            dragging: false,
            drag_offset: (0.0, 0.0),
            mouse_pos: (0.0, 0.0),

            background_tree: None,

            frame_count: 0,
            fps_timer: Instant::now(),
            current_fps: 0.0,

            #[cfg(feature = "profiler")]
            show_profiler: false,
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
        let (gw, gh) = self.glass_shape.size();
        x >= gx && x <= gx + gw && y >= gy && y <= gy + gh
    }

    fn rebuild_background_tree(&mut self) {
        if let Some(renderer) = &mut self.renderer {
            let (w, h) = renderer.size();
            let tree = create_background_view_tree(w, h);
            self.background_tree = Some(tree);
        }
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

        let Some(renderer) = &mut self.renderer else {
            return;
        };

        let time = self.start_time.elapsed().as_secs_f32();
        let (w, h) = renderer.size();

        // === Glass shape quad with material ===
        let (gx, gy) = self.glass_pos;
        let (gw, gh) = self.glass_shape.size();

        // Create material with adjustable lens strength
        let displacement = if self.is_convex {
            DisplacementShape::ConvexLens
        } else {
            DisplacementShape::ConcaveLens
        };

        // Use glass variant preset with configurable displacement and blur
        let base_material = match self.glass_variant {
            GlassVariant::Regular => Material::glass_regular(),
            GlassVariant::RegularDark => Material::glass_regular_dark(),
            GlassVariant::Clear => Material::glass_clear(),
        };
        let glass_material = if self.glass_tinted {
            base_material.glass_tint(Color::srgba(0.2, 0.7, 0.3, 0.25))
        } else {
            base_material
        }
        .displacement(
            displacement,
            self.lens_strength,
            self.edge_strength,
            self.ior,
        );

        // Build the glass quad based on shape with z=1.0 (above background)
        // Note: with_material() expects Material (builder), not QuadMaterial
        let rot = self.rotation_degrees;
        let glass_quad = match self.glass_shape {
            GlassShape::Circle => Quad::new().at(gx, gy).size(gw, gh).z(1.0).with_style(
                Style::new()
                    .shape(Shape::Ellipse)
                    .background(Color::WHITE.with_alpha(0.1))
                    .rotate_degrees(rot)
                    .with_material(glass_material),
            ),

            GlassShape::Squircle => Quad::new().at(gx, gy).size(gw, gh).z(1.0).with_style(
                Style::new()
                    .background(Color::WHITE.with_alpha(0.1))
                    .corner_radius(40.0)
                    .rotate_degrees(rot)
                    .with_material(glass_material),
            ),

            GlassShape::HorizontalSquircle => {
                Quad::new().at(gx, gy).size(gw, gh).z(1.0).with_style(
                    Style::new()
                        .background(Color::WHITE.with_alpha(0.1))
                        .corner_radius(30.0)
                        .rotate_degrees(rot)
                        .with_material(glass_material),
                )
            }

            GlassShape::Pentagon => Quad::new().at(gx, gy).size(gw, gh).z(1.0).with_style(
                Style::new()
                    .shape(Shape::regular_polygon(5))
                    .background(Color::WHITE.with_alpha(0.1))
                    .rotate_degrees(rot)
                    .with_material(glass_material),
            ),

            GlassShape::Capsule => Quad::new().at(gx, gy).size(gw, gh).z(1.0).with_style(
                Style::new()
                    .background(Color::WHITE.with_alpha(0.1))
                    .corner_radius(30.0)
                    .rotate_degrees(rot)
                    .with_material(glass_material),
            ),
        };

        // === UI overlay (header/footer - not distorted, z=2.0) ===
        let ui_quads = vec![
            // Header bar
            Quad::new()
                .at(0.0, 0.0)
                .size(w, 45.0)
                .z(2.0)
                .color(Color::srgba(0.0, 0.0, 0.0, 0.85)),
            // Footer bar
            Quad::new()
                .at(0.0, h - 35.0)
                .size(w, 35.0)
                .z(2.0)
                .color(Color::srgba(0.0, 0.0, 0.0, 0.85)),
        ];

        // Combine glass + UI quads (background comes from ViewTree)
        let mut extra_quads = vec![glass_quad];
        extra_quads.extend(ui_quads);

        // === Profiler overlay (requires `profiler` feature) ===
        #[cfg(feature = "profiler")]
        if self.show_profiler {
            use lumina::compositor::profiler::overlay;

            let profiler = renderer.compositor().profiler();
            let overlay_w = overlay::overlay_width(profiler.history().capacity());
            let origin = [w - overlay_w - 10.0, 50.0];
            let z = 4.0;

            extra_quads.extend(overlay::render_quads(profiler, origin, 60.0, z));

            if let Some((fps_line, detail_line)) = overlay::text_lines(profiler) {
                let tl = overlay::text_layout(origin, z);
                renderer
                    .text(&fps_line)
                    .at(tl.fps_origin[0], tl.fps_origin[1])
                    .z(tl.z_index)
                    .size(tl.font_size)
                    .color(tl.color)
                    .layer(tl.layer)
                    .queue();
                renderer
                    .text(&detail_line)
                    .at(tl.detail_origin[0], tl.detail_origin[1])
                    .z(tl.z_index)
                    .size(tl.font_size)
                    .color(tl.color)
                    .layer(tl.layer)
                    .queue();
            }
        }

        // === Render ===
        let clear_color = wgpu::Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };

        // Queue UI text with z=3.0 (on top of everything)
        let lens_type = if self.is_convex { "convex" } else { "concave" };
        let tint_str = if self.glass_tinted { "ON" } else { "off" };
        renderer
            .text(&format!(
                "Liquid Glass Demo — {} variant",
                self.glass_variant.name()
            ))
            .at(15.0, 15.0)
            .size(18.0)
            .color(Color::WHITE)
            .z(3.0)
            .queue();

        renderer
            .text(&format!("{:.0} fps", self.current_fps))
            .at(w - 70.0, 15.0)
            .size(14.0)
            .color(Color::WHITE.with_alpha(0.7))
            .z(3.0)
            .queue();

        renderer
            .text(&format!(
                "[1-5] {}  [R] {}  [T] tint={}  [C] {}  [+/-] {:.2}  [e/E] {:.2}  [←/→] {:.0}°",
                self.glass_shape.name(),
                self.glass_variant.name(),
                tint_str,
                lens_type,
                self.lens_strength,
                self.edge_strength,
                self.rotation_degrees,
            ))
            .at(15.0, h - 24.0)
            .size(13.0)
            .color(Color::WHITE.with_alpha(0.9))
            .z(3.0)
            .queue();

        // Use add_view_tree for background (includes text from ViewTree)
        // Then add glass and UI quads on top
        let result = renderer.frame(clear_color, time).map(|frame| {
            let frame = if let Some(ref mut tree) = self.background_tree {
                frame.add_view_tree(tree)
            } else {
                frame
            };
            frame.quads(&extra_quads).present()
        });

        match result {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => eprintln!("Render error: {e}"),
            Err(e) => eprintln!("Frame error: {e}"),
        }
    }
}

/// Creates the background ViewTree with text content that will be distorted by the glass.
fn create_background_view_tree(width: f32, height: f32) -> ViewTree {
    // Create text lines
    let text_lines = [
        (
            "The quick brown fox jumps over the lazy dog.",
            24.0,
            Color::srgb(0.8, 0.2, 0.1),
        ),
        (
            "Pack my box with five dozen liquor jugs.",
            24.0,
            Color::srgb(0.1, 0.4, 0.8),
        ),
        (
            "How vexingly quick daft zebras jump!",
            24.0,
            Color::srgb(0.6, 0.1, 0.6),
        ),
        (
            "The five boxing wizards jump quickly.",
            24.0,
            Color::srgb(0.1, 0.6, 0.2),
        ),
        (
            "Sphinx of black quartz, judge my vow.",
            24.0,
            Color::srgb(0.7, 0.5, 0.1),
        ),
        ("", 20.0, Color::TRANSPARENT),
        (
            "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
            22.0,
            Color::srgb(0.9, 0.3, 0.2),
        ),
        (
            "abcdefghijklmnopqrstuvwxyz",
            22.0,
            Color::srgb(0.2, 0.3, 0.9),
        ),
        (
            "0123456789 !@#$%^&*()_+-=",
            22.0,
            Color::srgb(0.2, 0.7, 0.3),
        ),
        ("", 20.0, Color::TRANSPARENT),
        (
            "Lorem ipsum dolor sit amet, consectetur adipiscing",
            20.0,
            Color::BLACK,
        ),
        (
            "elit. Sed do eiusmod tempor incididunt ut labore",
            20.0,
            Color::BLACK,
        ),
        (
            "et dolore magna aliqua. Ut enim ad minim veniam.",
            20.0,
            Color::BLACK,
        ),
    ];

    let text_views: Vec<View> = text_lines
        .iter()
        .map(|(text, size, color)| View::new().text(*text).font_size(*size).text_color(*color))
        .collect();

    // Root with white background (matches Apple's LiquidGlassPlayground)
    let root = View::new()
        .with_style(|mut s| {
            s.width = Dimension::Px(width);
            s.height = Dimension::Px(height);
            s.flex_direction = FlexDirection::Column;
            s.justify_content = JustifyContent::Center;
            s.align_items = AlignItems::Center;
            s.gap = 8.0;
            s.padding = [60.0, 40.0, 50.0, 40.0]; // Top padding for header
            s.background = Color::WHITE;
            s
        })
        .children(text_views);

    // Note: Layout is computed by rebuild_background_tree using layout_view_tree
    // which properly measures text
    ViewTree::new(root).expect("Failed to create view tree")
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
            .with_title("Lumina - Liquid Glass Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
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

        // Build background tree
        self.rebuild_background_tree();

        // Center the glass shape
        if let Some(renderer) = &self.renderer {
            let (w, h) = renderer.size();
            let (gw, gh) = self.glass_shape.size();
            self.glass_pos = ((w - gw) / 2.0, (h - gh) / 2.0);
        }

        println!("Liquid Glass Interactive Demo");
        println!("==============================");
        println!();
        println!("Drag the glass shape over text to see distortion.");
        println!();
        println!("Controls:");
        println!("  Mouse drag - Move the glass");
        println!("  1-5       - Change shape (Circle/Squircle/Horizontal/Pentagon/Capsule)");
        println!("  R         - Cycle Regular / Regular (Dark) / Clear glass variant");
        println!("  T         - Toggle green tint on/off");
        println!("  +/-       - Adjust displacement strength");
        println!("  C         - Toggle convex/concave");
        println!("  P         - Toggle profiler overlay");
        println!("  Q         - Quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        // Let renderer handle resize
        if let Some(renderer) = &mut self.renderer {
            renderer.handle_window_event(&event);
        }

        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }

            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => {
                        event_loop.exit();
                    }
                    PhysicalKey::Code(KeyCode::Digit1) => {
                        self.glass_shape = GlassShape::Circle;
                        println!("Shape: {}", self.glass_shape.name());
                    }
                    PhysicalKey::Code(KeyCode::Digit2) => {
                        self.glass_shape = GlassShape::Squircle;
                        println!("Shape: {}", self.glass_shape.name());
                    }
                    PhysicalKey::Code(KeyCode::Digit3) => {
                        self.glass_shape = GlassShape::HorizontalSquircle;
                        println!("Shape: {}", self.glass_shape.name());
                    }
                    PhysicalKey::Code(KeyCode::Digit4) => {
                        self.glass_shape = GlassShape::Pentagon;
                        println!("Shape: {}", self.glass_shape.name());
                    }
                    PhysicalKey::Code(KeyCode::Digit5) => {
                        self.glass_shape = GlassShape::Capsule;
                        println!("Shape: {}", self.glass_shape.name());
                    }
                    PhysicalKey::Code(KeyCode::KeyR) => {
                        self.glass_variant = self.glass_variant.next();
                        // Reset displacement params to match new preset
                        match self.glass_variant {
                            GlassVariant::Regular | GlassVariant::RegularDark => {
                                self.lens_strength = 0.55;
                                self.edge_strength = 0.35;
                                self.ior = 1.45;
                            }
                            GlassVariant::Clear => {
                                self.lens_strength = 0.65;
                                self.edge_strength = 0.40;
                                self.ior = 1.50;
                            }
                        }
                        println!("Variant: {}", self.glass_variant.name());
                    }
                    PhysicalKey::Code(KeyCode::KeyT) => {
                        self.glass_tinted = !self.glass_tinted;
                        println!("Tint: {}", if self.glass_tinted { "ON" } else { "off" });
                    }
                    PhysicalKey::Code(KeyCode::ArrowLeft) => {
                        self.rotation_degrees -= 1.0;
                        println!("Rotation: {:.0}°", self.rotation_degrees);
                    }
                    PhysicalKey::Code(KeyCode::ArrowRight) => {
                        self.rotation_degrees += 1.0;
                        println!("Rotation: {:.0}°", self.rotation_degrees);
                    }
                    PhysicalKey::Code(KeyCode::KeyC) => {
                        self.is_convex = !self.is_convex;
                        println!(
                            "Lens: {}",
                            if self.is_convex { "Convex" } else { "Concave" }
                        );
                    }
                    PhysicalKey::Code(KeyCode::Equal | KeyCode::NumpadAdd) => {
                        self.lens_strength = (self.lens_strength + 0.02).min(0.5);
                        println!("Lens strength: {:.2}", self.lens_strength);
                    }
                    PhysicalKey::Code(KeyCode::Minus | KeyCode::NumpadSubtract) => {
                        self.lens_strength = (self.lens_strength - 0.02).max(0.0);
                        println!("Lens strength: {:.2}", self.lens_strength);
                    }
                    PhysicalKey::Code(KeyCode::KeyE) => {
                        if event.text.as_ref().is_some_and(|t| t.as_str() == "E") {
                            // Shift+E = decrease edge strength
                            self.edge_strength = (self.edge_strength - 0.02).max(0.0);
                        } else {
                            // e = increase edge strength
                            self.edge_strength = (self.edge_strength + 0.02).min(0.5);
                        }
                        println!("Edge strength: {:.2}", self.edge_strength);
                    }
                    #[cfg(feature = "profiler")]
                    PhysicalKey::Code(KeyCode::KeyP) => {
                        self.show_profiler = !self.show_profiler;
                        println!(
                            "Profiler: {}",
                            if self.show_profiler { "ON" } else { "off" }
                        );
                    }
                    PhysicalKey::Code(KeyCode::KeyB) => {
                        // Blur radius is now controlled by glass preset (Regular/Clear)
                        println!("Blur radius is set by glass preset. Use [R] to toggle variant.");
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
                if button == MouseButton::Left {
                    match state {
                        ElementState::Pressed => {
                            let (mx, my) = self.mouse_pos;
                            if self.is_point_in_glass(mx, my) {
                                self.dragging = true;
                                self.drag_offset = (mx - self.glass_pos.0, my - self.glass_pos.1);
                            }
                        }
                        ElementState::Released => {
                            self.dragging = false;
                        }
                    }
                }
            }

            WindowEvent::Resized(_) => {
                self.rebuild_background_tree();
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
