//! Physics Recorder Demo
//!
//! Demonstrates the physics timeline recorder and debug overlay for spring animations.
//!
//! Controls:
//! - R: Toggle recording on/off
//! - T: Toggle timeline overlay visibility
//! - Space: Click on boxes to trigger spring animations
//! - Left/Right: Scrub through recording (when timeline visible)
//! - S: Save recording to JSON file
//! - L: Load recording from JSON file
//! - Q/Escape: Quit
//!
//! The timeline bar at the bottom allows scrubbing through recorded spring states.
//!
//! Recordings are saved to `.lumina/recordings/` which is gitignored by default.

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::RenderError;
use lumina::math::Spring1D;
use lumina::tools::{PhysicsRecorder, SpringSnapshot, TimelineHit, TimelineOverlay};
use lumina::{Color, Quad, Renderer};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// Animated Box
// ============================================================================

/// A box with spring-animated scale and position offset.
struct AnimatedBox {
    base_x: f32,
    base_y: f32,
    size: f32,
    color: Color,
    scale_spring: Spring1D,
    offset_spring: Spring1D,
}

impl AnimatedBox {
    fn new(x: f32, y: f32, size: f32, color: Color) -> Self {
        Self {
            base_x: x,
            base_y: y,
            size,
            color,
            scale_spring: Spring1D::new(1.0).configure(180.0, 0.8),
            offset_spring: Spring1D::new(0.0).configure(200.0, 1.0),
        }
    }

    fn trigger(&mut self) {
        // Bounce scale up then back to 1.0
        self.scale_spring.set_target(1.3);
        self.offset_spring.set_target(-20.0);
    }

    fn update(&mut self, dt: f32) {
        self.scale_spring.update(dt);
        self.offset_spring.update(dt);

        // Return scale to 1.0 after bounce
        if self.scale_spring.position() > 1.25 && self.scale_spring.target == 1.3 {
            self.scale_spring.set_target(1.0);
            self.offset_spring.set_target(0.0);
        }
    }

    fn contains(&self, x: f32, y: f32) -> bool {
        let scale = self.scale_spring.position();
        let offset = self.offset_spring.position();
        let scaled_size = self.size * scale;
        let cx = self.base_x + offset - (scaled_size - self.size) / 2.0;
        let cy = self.base_y + offset - (scaled_size - self.size) / 2.0;
        x >= cx && x <= cx + scaled_size && y >= cy && y <= cy + scaled_size
    }

    fn to_quad(&self) -> Quad {
        let scale = self.scale_spring.position();
        let offset = self.offset_spring.position();
        let scaled_size = self.size * scale;
        let x = self.base_x + offset - (scaled_size - self.size) / 2.0;
        let y = self.base_y + offset - (scaled_size - self.size) / 2.0;

        Quad::new()
            .at(x, y)
            .size(scaled_size, scaled_size)
            .color(self.color)
            .corner_radii([12.0 * scale; 4])
            .border(2.0, Color::new(1.0, 1.0, 1.0, 0.5))
            .shadow(
                12.0 * scale,
                Color::new(0.0, 0.0, 0.0, 0.4),
                [4.0 * scale, 6.0 * scale],
            )
    }
}

// ============================================================================
// Application
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,

    // Animated elements
    boxes: Vec<AnimatedBox>,

    // Physics recorder and timeline
    recorder: PhysicsRecorder,
    timeline: TimelineOverlay,

    // Mouse state
    mouse_pos: (f32, f32),
    mouse_down: bool,

    // Timing
    last_frame: Instant,
}

impl App {
    fn new() -> Self {
        let mut recorder = PhysicsRecorder::new();

        // Register springs for tracking (6 boxes * 2 springs each)
        for i in 0..6 {
            recorder.register_1d(format!("box{}_scale", i), 180.0, 0.8);
            recorder.register_1d(format!("box{}_offset", i), 200.0, 1.0);
        }

        Self {
            window: None,
            renderer: None,
            boxes: Vec::new(),
            recorder,
            timeline: TimelineOverlay::new(),
            mouse_pos: (0.0, 0.0),
            mouse_down: false,
            last_frame: Instant::now(),
        }
    }

    fn init_boxes(&mut self, width: f32, height: f32) {
        self.boxes.clear();

        let colors = [
            Color::from_linear_rgb(0.9, 0.3, 0.3), // Red
            Color::from_linear_rgb(0.3, 0.9, 0.3), // Green
            Color::from_linear_rgb(0.3, 0.3, 0.9), // Blue
            Color::from_linear_rgb(0.9, 0.9, 0.3), // Yellow
            Color::from_linear_rgb(0.9, 0.3, 0.9), // Magenta
            Color::from_linear_rgb(0.3, 0.9, 0.9), // Cyan
        ];

        let box_size = 100.0;
        let spacing = 40.0;
        let total_width = 3.0 * box_size + 2.0 * spacing;
        let total_height = 2.0 * box_size + spacing;
        let start_x = (width - total_width) / 2.0;
        let start_y = (height - total_height) / 2.0 - 40.0; // Offset up for timeline

        for row in 0..2 {
            for col in 0..3 {
                let idx = row * 3 + col;
                let x = start_x + col as f32 * (box_size + spacing);
                let y = start_y + row as f32 * (box_size + spacing);
                self.boxes.push(AnimatedBox::new(x, y, box_size, colors[idx]));
            }
        }
    }

    fn update(&mut self, dt: f32) {
        // Update all springs
        for b in &mut self.boxes {
            b.update(dt);
        }

        // Record spring states if recording
        let boxes = &self.boxes;
        self.recorder.record(0.0, |idx| {
            let box_idx = idx / 2;
            let is_scale = idx % 2 == 0;

            if box_idx < boxes.len() {
                let b = &boxes[box_idx];
                if is_scale {
                    SpringSnapshot::from_1d(
                        b.scale_spring.position(),
                        b.scale_spring.velocity,
                        b.scale_spring.target,
                        b.scale_spring.is_animating(),
                    )
                } else {
                    SpringSnapshot::from_1d(
                        b.offset_spring.position(),
                        b.offset_spring.velocity,
                        b.offset_spring.target,
                        b.offset_spring.is_animating(),
                    )
                }
            } else {
                SpringSnapshot::default()
            }
        });
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(renderer) = &mut self.renderer else {
            return Ok(());
        };

        let (width, height) = renderer.size();

        // Build quads for animated boxes
        let mut quads: Vec<Quad> = self.boxes.iter().map(|b| b.to_quad()).collect();

        // HUD background
        quads.push(
            Quad::new()
                .at(10.0, 10.0)
                .size(280.0, 130.0)
                .color(Color::new(0.0, 0.0, 0.0, 0.8))
                .corner_radius(8.0)
                .border(1.0, Color::new(0.4, 0.4, 0.5, 0.8)),
        );

        // Add timeline overlay quads
        quads.extend(self.timeline.render(&self.recorder));

        // Build HUD text - queue text before frame()
        let text_x = 20.0;
        let mut text_y = 24.0;
        let line_height = 18.0;

        // Title
        renderer
            .text("Physics Recorder Demo")
            .at(text_x, text_y)
            .size(16.0)
            .color(Color::WHITE)
            .queue();
        text_y += line_height + 6.0;

        // Recording status
        let rec_status = if self.recorder.is_recording() {
            format!("[R] Recording: {} frames", self.recorder.frame_count())
        } else {
            format!("[R] Stopped: {} frames", self.recorder.frame_count())
        };
        let rec_color = if self.recorder.is_recording() {
            Color::from_linear_rgb(1.0, 0.3, 0.3)
        } else {
            Color::from_linear_rgb(0.6, 0.6, 0.6)
        };
        renderer
            .text(&rec_status)
            .at(text_x, text_y)
            .size(14.0)
            .color(rec_color)
            .queue();
        text_y += line_height;

        // Timeline visibility
        let tl_status = format!(
            "[T] Timeline: {}",
            if self.timeline.is_visible() {
                "Visible"
            } else {
                "Hidden"
            }
        );
        let tl_color = if self.timeline.is_visible() {
            Color::from_linear_rgb(0.3, 1.0, 0.3)
        } else {
            Color::from_linear_rgb(0.6, 0.6, 0.6)
        };
        renderer
            .text(&tl_status)
            .at(text_x, text_y)
            .size(14.0)
            .color(tl_color)
            .queue();
        text_y += line_height;

        // Playback status
        if self.recorder.is_playing_back() {
            let pb_status = format!(
                "Playback: {:.1}s / {:.1}s",
                self.recorder.playback_position_ms().unwrap_or(0) as f32 / 1000.0,
                self.recorder.duration_ms() as f32 / 1000.0
            );
            renderer
                .text(&pb_status)
                .at(text_x, text_y)
                .size(14.0)
                .color(Color::from_linear_rgb(0.5, 0.8, 1.0))
                .queue();
            text_y += line_height;
        }

        // Instructions
        renderer
            .text("[S]ave  [L]oad  Click boxes to animate")
            .at(text_x, text_y + 4.0)
            .size(12.0)
            .color(Color::from_linear_rgb(0.5, 0.5, 0.5))
            .queue();

        // Time label on timeline
        if self.timeline.is_visible() {
            let time_label = self.timeline.time_label(&self.recorder);
            let (tx, ty) = self.timeline.time_label_position();
            renderer
                .text(&time_label)
                .at(tx, ty)
                .size(12.0)
                .color(Color::WHITE)
                .queue();
        }

        // Instructions at bottom (above timeline if visible)
        let instructions_y = if self.timeline.is_visible() {
            height - 80.0
        } else {
            height - 30.0
        };
        renderer
            .text("Space: Trigger all | R: Record | T: Timeline | S: Save | L: Load")
            .at((width - 500.0) / 2.0, instructions_y)
            .size(12.0)
            .color(Color::from_linear_rgba(0.5, 0.5, 0.5, 0.8))
            .queue();

        // Render frame
        let clear_color = wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.12,
            a: 1.0,
        };

        renderer.frame(clear_color, 0.0)?.quads(&quads).present()?;
        Ok(())
    }

    fn handle_click(&mut self, x: f32, y: f32) {
        // Check timeline first
        if self.timeline.is_visible() {
            let hit = self.timeline.handle_mouse_down(x, y, &mut self.recorder);
            match hit {
                TimelineHit::Export => {
                    self.save_recording();
                    return;
                }
                TimelineHit::None => {}
                _ => return, // Other hits handled by timeline
            }
        }

        // Check boxes
        for b in &mut self.boxes {
            if b.contains(x, y) {
                b.trigger();
            }
        }
    }

    fn save_recording(&self) {
        match self.recorder.save_to_file(None) {
            Ok(path) => println!("Saved recording to {}", path.display()),
            Err(e) => eprintln!("Failed to save: {}", e),
        }
    }

    fn load_recording(&mut self) {
        let path = PhysicsRecorder::default_output_path();
        match self.recorder.load_from_file(None) {
            Ok(()) => {
                println!(
                    "Loaded recording from {} ({} frames)",
                    path.display(),
                    self.recorder.frame_count()
                );
                self.timeline.set_visible(true);
                self.recorder.scrub(0.0);
            }
            Err(e) => eprintln!("Failed to load from {}: {}", path.display(), e),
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
                        .with_title("Lumina Physics Recorder Demo")
                        .with_inner_size(winit::dpi::LogicalSize::new(900, 700)),
                )
                .unwrap(),
        );

        let size = window.inner_size();
        let renderer =
            pollster::block_on(Renderer::from_arc_window(window.clone(), size.width, size.height, event_loop))
                .expect("Failed to create renderer");

        let (lw, lh) = renderer.size();
        self.init_boxes(lw, lh);
        self.timeline.update_layout(lw, lh);

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.last_frame = Instant::now();

        println!("Physics Recorder Demo");
        println!("=====================");
        println!("R - Toggle recording");
        println!("T - Toggle timeline");
        println!("S - Save recording");
        println!("L - Load recording");
        println!("Click boxes to animate them!");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if let Some(renderer) = &mut self.renderer {
            renderer.handle_window_event(&event);
        }

        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::KeyR) => {
                            self.recorder.toggle();
                            if self.recorder.is_recording() {
                                println!("Recording started");
                            } else {
                                println!("Recording stopped ({} frames)", self.recorder.frame_count());
                            }
                        }
                        PhysicalKey::Code(KeyCode::KeyT) => {
                            self.timeline.toggle();
                        }
                        PhysicalKey::Code(KeyCode::KeyS) => {
                            self.save_recording();
                        }
                        PhysicalKey::Code(KeyCode::KeyL) => {
                            self.load_recording();
                        }
                        PhysicalKey::Code(KeyCode::ArrowLeft) => {
                            if self.timeline.is_visible() {
                                let progress = self.recorder.playback_progress();
                                self.recorder.scrub((progress - 0.05).max(0.0));
                            }
                        }
                        PhysicalKey::Code(KeyCode::ArrowRight) => {
                            if self.timeline.is_visible() {
                                let progress = self.recorder.playback_progress();
                                self.recorder.scrub((progress + 0.05).min(1.0));
                            }
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            // Trigger all boxes
                            for b in &mut self.boxes {
                                b.trigger();
                            }
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse_pos = self
                    .renderer
                    .as_ref()
                    .map(|r| r.to_logical(position.x as f32, position.y as f32))
                    .unwrap_or((position.x as f32, position.y as f32));

                if self.mouse_down && self.timeline.is_dragging() {
                    self.timeline
                        .handle_mouse_move(self.mouse_pos.0, self.mouse_pos.1, &mut self.recorder);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if button == MouseButton::Left {
                    match state {
                        ElementState::Pressed => {
                            self.mouse_down = true;
                            self.handle_click(self.mouse_pos.0, self.mouse_pos.1);
                        }
                        ElementState::Released => {
                            self.mouse_down = false;
                            self.timeline.handle_mouse_up();
                        }
                    }
                }
            }
            WindowEvent::Resized(_) => {
                // Renderer handles resize via handle_window_event
                if let Some(renderer) = &self.renderer {
                    let (lw, lh) = renderer.size();
                    self.init_boxes(lw, lh);
                    self.timeline.update_layout(lw, lh);
                }
            }
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let dt = now.duration_since(self.last_frame).as_secs_f32();
                self.last_frame = now;

                // Only update springs if not in playback mode
                if !self.recorder.is_playing_back() {
                    self.update(dt);
                }

                if let Err(e) = self.render() {
                    match e {
                        RenderError::Surface(wgpu::SurfaceError::Lost) => {
                            // Renderer handles surface loss internally
                        }
                        RenderError::Surface(wgpu::SurfaceError::OutOfMemory) => {
                            eprintln!("Out of GPU memory!");
                            event_loop.exit();
                        }
                        _ => eprintln!("Render error: {e}"),
                    }
                }

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}

fn main() {
    tracing_subscriber::fmt::init();

    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
