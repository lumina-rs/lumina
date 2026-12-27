//! 3D Perspective & `preserve-3d` Layers Demo
//!
//! Showcases Lumina's CSS Transforms Level 2 3D rendering stack:
//! - Nested `TransformStyle::Preserve3d` hierarchies with exact Newell painter's
//!   depth sorting (back-to-front swapping as the 3D stage orbits),
//! - True perspective-projected text (both raster and scalable MTSDF) riding
//!   3D-tilted surfaces without floating flat,
//! - 3D-projected frosted glass (`BackdropConfig::frosted_glass()`) whose blur
//!   capture AABB and SDF mask follow the tilted trapezoid in perspective,
//! - Double-sided flip card with `BackfaceVisibility::Hidden`.
//!
//! Controls:
//! - **Move pointer horizontally/vertically**: Orbit the 3D stage
//! - **Space**: Pause / resume gentle automatic orbit
//! - **R**: Toggle 180° flip on the double-sided card
//! - **Q / Escape**: Quit

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{
    AlignItems, BackfaceVisibility, Color, JustifyContent, Position, Radius, Rotation3D, Space,
    Style, TextTier, TransformStyle, View, ViewTree,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const WINDOW_WIDTH: u32 = 960;
const WINDOW_HEIGHT: u32 = 620;

const BG_COLOR: Color = Color::rgb(13, 17, 29);

fn build_scene(yaw_deg: f32, pitch_deg: f32, flip_deg: f32) -> View {
    // Vivid background stripes / orbs behind the 3D stage so the tilted frosted
    // glass panel shows unmistakable perspective-aligned backdrop blur.
    let backdrop_decor = View::new()
        .style(
            Style::new()
                .position(Position::Absolute)
                .left(0.0)
                .top(0.0)
                .width(WINDOW_WIDTH as f32)
                .height(WINDOW_HEIGHT as f32),
        )
        .child(
            View::new().style(
                Style::new()
                    .position(Position::Absolute)
                    .left(120.0)
                    .top(135.0)
                    .width(240.0)
                    .height(240.0)
                    .corner_radius(Radius::Px(120.0))
                    .background(Color::rgba(244, 63, 124, 175)),
            ),
        )
        .child(
            View::new().style(
                Style::new()
                    .position(Position::Absolute)
                    .left(340.0)
                    .top(210.0)
                    .width(260.0)
                    .height(260.0)
                    .corner_radius(Radius::Px(130.0))
                    .background(Color::rgba(46, 168, 255, 170)),
            ),
        )
        .child(
            View::new().style(
                Style::new()
                    .position(Position::Absolute)
                    .left(540.0)
                    .top(125.0)
                    .width(220.0)
                    .height(220.0)
                    .corner_radius(Radius::Px(110.0))
                    .background(Color::rgba(250, 184, 52, 165)),
            ),
        )
        .child(
            View::new().style(
                Style::new()
                    .position(Position::Absolute)
                    .left(95.0)
                    .top(315.0)
                    .width(770.0)
                    .height(22.0)
                    .corner_radius(Radius::Px(11.0))
                    .background(Color::rgba(110, 231, 183, 170)),
            ),
        );

    // -------------------------------------------------------------------------
    // Left/center 3D layered stack (nested preserve-3d + projected text + glass)
    // -------------------------------------------------------------------------
    let back_layer = View::new()
        .style(
            Style::new()
                .position(Position::Absolute)
                .left(28.0)
                .top(16.0)
                .width(330.0)
                .height(210.0)
                .corner_radius(Radius::Px(22.0))
                .background(Color::rgba(49, 32, 92, 240))
                .border(1.5, Color::rgba(176, 138, 255, 120))
                .shadow(26.0, Color::rgba(0, 0, 0, 110), [0.0, 14.0])
                .translate_z(-68.0)
                .column()
                .justify(JustifyContent::SpaceBetween)
                .padding(Space::Px(22.0)),
        )
        .child(
            View::new()
                .text("BACK LAYER  •  DEPTH -68")
                .text_tier(TextTier::Caption)
                .text_color(Color::rgba(220, 198, 255, 220)),
        )
        .child(
            View::new()
                .text("Nested 3D Layers")
                .text_tier(TextTier::Subtitle)
                .text_color(Color::WHITE),
        );

    // Middle hero card is itself a `Preserve3d` container so its floating badge
    // lifts cleanly off the card surface in 3D space.
    let mid_layer = View::new()
        .style(
            Style::new()
                .position(Position::Absolute)
                .left(96.0)
                .top(84.0)
                .width(340.0)
                .height(215.0)
                .corner_radius(Radius::Px(22.0))
                .background(Color::rgba(34, 48, 78, 228))
                .border(1.5, Color::rgba(124, 178, 255, 110))
                .shadow(32.0, Color::rgba(0, 0, 0, 120), [0.0, 18.0])
                .preserve_3d()
                .column()
                .justify(JustifyContent::SpaceBetween)
                .padding(Space::Px(24.0)),
        )
        .child(
            View::new()
                .text("HERO SURFACE  •  DEPTH 0")
                .text_tier(TextTier::Caption)
                .text_color(Color::rgba(164, 212, 255, 230)),
        )
        .child(
            View::new()
                .text("Perspective Text")
                .text_tier(TextTier::Display)
                .text_scalable()
                .text_color(Color::WHITE),
        )
        .child(
            View::new()
                .text("Crisp text foreshortens with its tilted surface")
                .text_tier(TextTier::Callout)
                .text_color(Color::rgba(214, 228, 255, 215)),
        )
        .child(
            View::new()
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(212.0)
                        .top(18.0)
                        .width(108.0)
                        .height(30.0)
                        .corner_radius(Radius::Px(15.0))
                        .background(Color::rgb(235, 87, 118))
                        .border(1.0, Color::rgba(255, 210, 220, 160))
                        .shadow(16.0, Color::rgba(0, 0, 0, 110), [0.0, 8.0])
                        .translate_z(34.0)
                        .center(),
                )
                .text("DEPTH +34")
                .text_tier(TextTier::Caption)
                .text_color(Color::WHITE),
        );

    // Front frosted glass panel hovering in 3D with a slight counter-tilt.
    let glass_layer = View::new()
        .style(
            Style::new()
                .position(Position::Absolute)
                .left(172.0)
                .top(212.0)
                .width(310.0)
                .height(172.0)
                .corner_radius(Radius::Px(24.0))
                .backdrop(14.0)
                .background(Color::rgba(255, 255, 255, 36))
                .border(1.5, Color::rgba(255, 255, 255, 88))
                .translate_z(64.0)
                .rotation_3d(Rotation3D::rotate_y(8.0))
                .column()
                .justify(JustifyContent::SpaceBetween)
                .padding(Space::Px(22.0)),
        )
        .child(
            View::new()
                .text("FROSTED GLASS  •  DEPTH +64")
                .text_tier(TextTier::Caption)
                .text_color(Color::rgba(255, 255, 255, 225)),
        )
        .child(
            View::new()
                .text("3D Projected Glass")
                .text_tier(TextTier::Subtitle)
                .text_color(Color::WHITE),
        )
        .child(
            View::new()
                .text("Frosted blur and rounded mask follow the tilted plane")
                .text_tier(TextTier::Caption)
                .text_color(Color::rgba(235, 242, 255, 210)),
        );

    // -------------------------------------------------------------------------
    // Right-side double-sided flip card (`BackfaceVisibility::Hidden`)
    // -------------------------------------------------------------------------
    let flip_card = View::new()
        .style(
            Style::new()
                .position(Position::Absolute)
                .left(540.0)
                .top(110.0)
                .width(210.0)
                .height(230.0)
                .preserve_3d()
                .translate_z(18.0)
                .rotation_3d(Rotation3D::rotate_y(flip_deg)),
        )
        .child(
            View::new()
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(0.0)
                        .top(0.0)
                        .width(210.0)
                        .height(230.0)
                        .corner_radius(Radius::Px(22.0))
                        .background(Color::rgb(18, 126, 118))
                        .border(1.5, Color::rgba(140, 255, 240, 150))
                        .shadow(24.0, Color::rgba(0, 0, 0, 115), [0.0, 14.0])
                        .backface_visibility(BackfaceVisibility::Hidden)
                        .column()
                        .justify(JustifyContent::SpaceBetween)
                        .padding(Space::Px(20.0)),
                )
                .child(
                    View::new()
                        .text("DOUBLE-SIDED CARD")
                        .text_tier(TextTier::Footnote)
                        .text_color(Color::rgba(200, 255, 246, 220)),
                )
                .child(
                    View::new()
                        .text("Front Face")
                        .text_tier(TextTier::Title)
                        .text_color(Color::WHITE),
                )
                .child(
                    View::new()
                        .text("Press R to flip 180°")
                        .text_tier(TextTier::Callout)
                        .text_color(Color::rgba(220, 255, 248, 215)),
                ),
        )
        .child(
            View::new()
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(0.0)
                        .top(0.0)
                        .width(210.0)
                        .height(230.0)
                        .corner_radius(Radius::Px(22.0))
                        .background(Color::rgb(186, 86, 46))
                        .border(1.5, Color::rgba(255, 206, 158, 150))
                        .shadow(24.0, Color::rgba(0, 0, 0, 115), [0.0, 14.0])
                        .rotation_3d(Rotation3D::rotate_y(180.0))
                        .backface_visibility(BackfaceVisibility::Hidden)
                        .column()
                        .justify(JustifyContent::SpaceBetween)
                        .padding(Space::Px(20.0)),
                )
                .child(
                    View::new()
                        .text("FLIPPED 180°")
                        .text_tier(TextTier::Footnote)
                        .text_color(Color::rgba(255, 232, 210, 220)),
                )
                .child(
                    View::new()
                        .text("Back Face")
                        .text_tier(TextTier::Title)
                        .text_color(Color::WHITE),
                )
                .child(
                    View::new()
                        .text("Front face hides when turned away")
                        .text_tier(TextTier::Callout)
                        .text_color(Color::rgba(255, 236, 220, 215)),
                ),
        );

    let stage_rotation = Rotation3D::euler(pitch_deg, yaw_deg, 0.0);

    // Perspective viewport container -> Preserve3d orbiting stage
    let stage = View::new()
        .style(
            Style::new()
                .width(800.0)
                .height(420.0)
                .perspective(950.0)
                .center(),
        )
        .child(
            View::new()
                .style(
                    Style::new()
                        .width(780.0)
                        .height(400.0)
                        .transform_style(TransformStyle::Preserve3d)
                        .rotation_3d(stage_rotation),
                )
                .child(back_layer)
                .child(mid_layer)
                .child(glass_layer)
                .child(flip_card),
        );

    let header = View::new()
        .style(
            Style::new()
                .width(WINDOW_WIDTH as f32)
                .padding_vh(Space::Px(22.0), Space::Px(32.0))
                .column()
                .gap(Space::Px(4.0)),
        )
        .child(
            View::new()
                .text("3D Perspective Layers")
                .text_tier(TextTier::Title)
                .text_color(Color::WHITE),
        )
        .child(
            View::new()
                .text("Depth-sorted 3D hierarchy • Perspective text • Tilted frosted glass • Double-sided flip card")
                .text_tier(TextTier::Callout)
                .text_color(Color::rgba(182, 198, 228, 220)),
        );

    View::new()
        .style(
            Style::new()
                .width(WINDOW_WIDTH as f32)
                .height(WINDOW_HEIGHT as f32)
                .column()
                .align(AlignItems::Center)
                .justify(JustifyContent::SpaceBetween)
                .padding_bottom(Space::Px(24.0)),
        )
        .child(backdrop_decor)
        .child(header)
        .child(stage)
}

struct Perspective3dDemo {
    elapsed: f32,
    paused: bool,
    pointer_orbit: Option<(f32, f32)>,
    flip_target: f32,
    flip_deg: f32,
    tree: Option<ViewTree>,
}

impl Perspective3dDemo {
    fn new() -> Self {
        Self {
            elapsed: 0.0,
            paused: false,
            pointer_orbit: None,
            flip_target: 0.0,
            flip_deg: 0.0,
            tree: None,
        }
    }

    fn current_angles(&self) -> (f32, f32) {
        if let Some((yaw, pitch)) = self.pointer_orbit {
            (yaw, pitch)
        } else {
            // Starts at a clear 3/4 view (-22 deg yaw, +9 deg pitch) at t=0,
            // then orbits smoothly past 0 to +24 deg so depth sorting visibly
            // responds to perspective angle.
            let phase = self.elapsed * 0.9;
            let yaw = -22.0 * phase.cos();
            let pitch = 9.0 + 4.0 * phase.sin();
            (yaw, pitch)
        }
    }
}

impl App for Perspective3dDemo {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        println!(
            "Lumina v{} - Preserve-3D Perspective Layers",
            lumina::VERSION
        );
        println!("Move pointer to orbit • Space: pause • R: flip card • Q/Esc: quit");
        let (yaw, pitch) = self.current_angles();
        if let Ok(mut tree) = ViewTree::new(build_scene(yaw, pitch, self.flip_deg)) {
            let (w, h) = renderer.size();
            let _ = renderer.layout_view_tree(&mut tree, w, h, 0.0);
            self.tree = Some(tree);
        }
        Ok(())
    }

    fn is_animating(&self) -> bool {
        !self.paused || (self.flip_deg - self.flip_target).abs() > 0.1
    }

    fn view_tree(&self) -> Option<&ViewTree> {
        self.tree.as_ref()
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => cx.exit(),
                    PhysicalKey::Code(KeyCode::Space) => {
                        self.paused = !self.paused;
                        self.pointer_orbit = None;
                    }
                    PhysicalKey::Code(KeyCode::KeyR) => {
                        self.flip_target = if self.flip_target < 90.0 { 180.0 } else { 0.0 };
                    }
                    _ => {}
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = cx.renderer.to_logical(position.x as f32, position.y as f32);
                let (w, h) = cx.renderer.size();
                let nx = ((x / w.max(1.0)) * 2.0 - 1.0).clamp(-1.0, 1.0);
                let ny = ((y / h.max(1.0)) * 2.0 - 1.0).clamp(-1.0, 1.0);
                self.pointer_orbit = Some((nx * 38.0, -ny * 20.0));
            }
            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        if !self.paused {
            self.elapsed += frame.dt;
        }
        let step = (frame.dt * 8.0).min(1.0);
        self.flip_deg += (self.flip_target - self.flip_deg) * step;

        let (yaw, pitch) = self.current_angles();
        let ui = build_scene(yaw, pitch, self.flip_deg);
        if let Some(tree) = self.tree.as_mut() {
            let _ = tree.set_root(ui);
        } else if let Ok(tree) = ViewTree::new(ui) {
            self.tree = Some(tree);
        }

        if let Some(tree) = self.tree.as_mut() {
            let _ = frame
                .renderer
                .layout_view_tree(tree, frame.width, frame.height, frame.dt);
            let clear = wgpu::Color {
                r: f64::from(BG_COLOR.linear_r()),
                g: f64::from(BG_COLOR.linear_g()),
                b: f64::from(BG_COLOR.linear_b()),
                a: 1.0,
            };
            frame
                .renderer
                .frame(clear, frame.time)?
                .animated_view_tree(tree)
                .present()?;
        }
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    if let Err(err) = AppLoop::new("Lumina - Preserve-3D Perspective Layers")
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .run(Perspective3dDemo::new())
    {
        eprintln!("Event loop error: {err}");
    }
}
