//! Physics Recorder Demo
//!
//! Demonstrates the physics timeline recorder and scrubber overlay for spring animations.
//!
//! Workflow:
//! 1. Press `R` to start recording.
//! 2. Click boxes or press `Space` to trigger spring bounces.
//! 3. Press `R` again to stop recording (the timeline bar opens automatically).
//! 4. Press `P` (or click the Play button) to play back the recording, or drag
//!    the scrubber / press `Left`/`Right` to inspect individual frames.
//!
//! Controls:
//! - R: Start / stop recording
//! - P: Play / pause recorded playback
//! - Space: Trigger all boxes (returns to live mode if in playback)
//! - Click box: Trigger that box (returns to live mode if in playback)
//! - Left / Right: Scrub backward / forward through recording
//! - T: Toggle timeline overlay visibility
//! - S: Save recording to JSON file (`.lumina/recordings/physics_recording.json`)
//! - L: Load recording from JSON file
//! - Q / Escape: Quit
//!
//! Recordings are saved to `.lumina/recordings/` which is gitignored by default.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::math::Spring1D;
use lumina::tools::{PhysicsRecorder, SpringSnapshot, TimelineHit, TimelineOverlay};
use lumina::{Color, Quad, Shape, Style, Transition};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};

/// The spring a box's hover scale rides: a little bounce.
const SCALE_SPRING: Transition = Transition::spring(Duration::from_millis(470), 0.2);
/// The spring a box's press offset rides.
const OFFSET_SPRING: Transition = Transition::spring(Duration::from_millis(440), 0.0);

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
            scale_spring: Spring1D::new(1.0).configure(SCALE_SPRING),
            offset_spring: Spring1D::new(0.0).configure(OFFSET_SPRING),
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

    fn apply_snapshot(&mut self, scale: &SpringSnapshot, offset: &SpringSnapshot) {
        self.scale_spring.current = scale.position_1d();
        self.scale_spring.velocity = scale.velocity_1d();
        self.scale_spring.target = scale.target_1d();
        self.offset_spring.current = offset.position_1d();
        self.offset_spring.velocity = offset.velocity_1d();
        self.offset_spring.target = offset.target_1d();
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
            .border(2.0, Color::srgba(1.0, 1.0, 1.0, 0.5))
            .shadow(
                12.0 * scale,
                Color::srgba(0.0, 0.0, 0.0, 0.4),
                [4.0 * scale, 6.0 * scale],
            )
    }
}

// ============================================================================
// Application
// ============================================================================

struct RecorderApp {
    // Animated elements
    boxes: Vec<AnimatedBox>,

    // Physics recorder and timeline
    recorder: PhysicsRecorder,
    timeline: TimelineOverlay,

    // Transient HUD feedback (save/load/empty-play hints)
    status_message: Option<String>,

    // Mouse state
    mouse_pos: (f32, f32),
    mouse_down: bool,
}

impl RecorderApp {
    fn new() -> Self {
        let mut recorder = PhysicsRecorder::new();

        // Register springs for tracking (6 boxes * 2 springs each)
        for i in 0..6 {
            recorder.register_1d(format!("box{}_scale", i), SCALE_SPRING);
            recorder.register_1d(format!("box{}_offset", i), OFFSET_SPRING);
        }

        let mut timeline = TimelineOverlay::new();
        timeline.set_visible(true);

        Self {
            boxes: Vec::new(),
            recorder,
            timeline,
            status_message: None,
            mouse_pos: (0.0, 0.0),
            mouse_down: false,
        }
    }

    fn init_boxes(&mut self, width: f32, height: f32) {
        self.boxes.clear();

        let colors = [
            Color::srgb(0.9, 0.3, 0.3), // Red
            Color::srgb(0.3, 0.9, 0.3), // Green
            Color::srgb(0.3, 0.3, 0.9), // Blue
            Color::srgb(0.9, 0.9, 0.3), // Yellow
            Color::srgb(0.9, 0.3, 0.9), // Magenta
            Color::srgb(0.3, 0.9, 0.9), // Cyan
        ];

        let box_size = 100.0;
        let spacing = 40.0;
        let total_width = 3.0 * box_size + 2.0 * spacing;
        let total_height = 2.0 * box_size + spacing;
        let start_x = (width - total_width) / 2.0;
        let start_y = (height - total_height) / 2.0;

        for row in 0..2 {
            for col in 0..3 {
                let idx = row * 3 + col;
                let x = start_x + col as f32 * (box_size + spacing);
                let y = start_y + row as f32 * (box_size + spacing);
                self.boxes
                    .push(AnimatedBox::new(x, y, box_size, colors[idx]));
            }
        }
    }

    fn update_live(&mut self, dt: f32) {
        for b in &mut self.boxes {
            b.update(dt);
        }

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

    fn mode_display(&self) -> (Color, String, &'static str) {
        let frames = self.recorder.frame_count();
        let duration = self.recorder.duration_ms() as f32 / 1000.0;

        if self.recorder.is_recording() {
            (
                Color::srgb(1.0, 0.35, 0.35),
                format!("RECORDING  {frames} frames ({duration:.1}s)"),
                "Click boxes or press Space, then R to stop",
            )
        } else if self.recorder.is_playing() {
            let pos = self.recorder.playback_elapsed_ms().unwrap_or(0) as f32 / 1000.0;
            (
                Color::srgb(0.4, 0.78, 1.0),
                format!("PLAYING  {pos:.1}s / {duration:.1}s ({frames} frames)"),
                "P: Pause  |  Drag timeline or Left/Right: Scrub",
            )
        } else if self.recorder.is_playing_back() {
            let pos = self.recorder.playback_elapsed_ms().unwrap_or(0) as f32 / 1000.0;
            (
                Color::srgb(1.0, 0.8, 0.35),
                format!("PAUSED  {pos:.1}s / {duration:.1}s ({frames} frames)"),
                "P: Resume  |  Left/Right: Scrub  |  Stop: Live",
            )
        } else if frames > 0 {
            (
                Color::srgb(0.45, 0.92, 0.6),
                format!("LIVE  ({frames} frames · {duration:.1}s recorded)"),
                "Press P or click Play to replay  |  Left/Right: Scrub",
            )
        } else {
            (
                Color::srgb(0.7, 0.72, 0.78),
                "LIVE  (no recording yet)".to_string(),
                "1. Press R to record   2. Click boxes or Space",
            )
        }
    }

    fn draw(
        &mut self,
        renderer: &mut lumina::Renderer,
        width: f32,
        height: f32,
    ) -> Result<(), RenderError> {
        let mut quads: Vec<Quad> = self.boxes.iter().map(|b| b.to_quad()).collect();

        let (mode_color, mode_label, hint_text) = self.mode_display();
        let hud_height = if self.status_message.is_some() {
            136.0
        } else {
            116.0
        };

        // HUD background
        quads.push(
            Quad::new()
                .at(16.0, 16.0)
                .size(390.0, hud_height)
                .color(Color::srgba(0.06, 0.06, 0.1, 0.88))
                .corner_radius(10.0)
                .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.14)),
        );

        // Mode indicator dot
        quads.push(
            Quad::new()
                .at(28.0, 56.0)
                .size(10.0, 10.0)
                .with_style(Style::new().shape(Shape::Ellipse).background(mode_color)),
        );

        // Timeline overlay quads
        quads.extend(self.timeline.render(&self.recorder));

        // HUD text
        let text_x = 28.0;
        let mut text_y = 26.0;

        renderer
            .text("Physics Recorder Demo")
            .at(text_x, text_y)
            .size(16.0)
            .color(Color::WHITE)
            .queue();
        text_y += 26.0;

        renderer
            .text(&mode_label)
            .at(text_x + 18.0, text_y)
            .size(14.0)
            .color(mode_color)
            .queue();
        text_y += 22.0;

        renderer
            .text(hint_text)
            .at(text_x, text_y)
            .size(12.5)
            .color(Color::srgb(0.82, 0.84, 0.88))
            .queue();
        text_y += 20.0;

        let tl_state = if self.timeline.is_visible() {
            "Hide"
        } else {
            "Show"
        };
        let keys_line =
            format!("[R] Record  [P] Play/Pause  [T] {tl_state} bar  [S] Save  [L] Load");
        renderer
            .text(&keys_line)
            .at(text_x, text_y)
            .size(11.5)
            .color(Color::srgb(0.55, 0.58, 0.65))
            .queue();
        text_y += 18.0;

        if let Some(status) = &self.status_message {
            renderer
                .text(status)
                .at(text_x, text_y + 2.0)
                .size(11.5)
                .color(Color::srgb(0.55, 0.85, 0.95))
                .queue();
        }

        // Time label on timeline
        if self.timeline.is_visible() {
            let time_label = self.timeline.time_label(&self.recorder);
            let (tx, ty) = self.timeline.time_label_position();
            renderer
                .text(&time_label)
                .at(tx, ty)
                .size(12.0)
                .color(Color::WHITE)
                .font_features(lumina::FontFeatures::new().tabular_figures())
                .queue();
        }

        // Bottom control strip (above timeline when visible)
        let instructions_y = if self.timeline.is_visible() {
            height - 86.0
        } else {
            height - 30.0
        };
        renderer
            .text("Space: Trigger all  |  R: Record  |  P: Play/Pause  |  Left/Right: Scrub  |  T: Timeline  |  S/L: Save/Load")
            .at(((width - 620.0) / 2.0).max(16.0), instructions_y)
            .size(12.0)
            .color(Color::srgba(0.55, 0.58, 0.65, 0.85))
            .queue();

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
        if self.timeline.is_visible() {
            let hit = self.timeline.handle_mouse_down(x, y, &mut self.recorder);
            match hit {
                TimelineHit::Export => {
                    self.save_recording();
                    return;
                }
                TimelineHit::PlayPause => {
                    if self.recorder.frame_count() == 0 {
                        self.status_message =
                            Some("Press R to record some animations first".to_string());
                    } else {
                        self.status_message = None;
                    }
                    return;
                }
                TimelineHit::None => {}
                _ => {
                    self.status_message = None;
                    return;
                }
            }
        }

        // Clicking a box exits playback back to live physics so interaction is immediate
        for b in &mut self.boxes {
            if b.contains(x, y) {
                if self.recorder.is_playing_back() {
                    self.recorder.stop_playback();
                }
                b.trigger();
            }
        }
    }

    fn scrub_by(&mut self, delta: f32) {
        if self.recorder.frame_count() == 0 {
            self.status_message = Some("Press R to record before scrubbing".to_string());
            return;
        }
        self.timeline.set_visible(true);
        self.status_message = None;
        let base = if self.recorder.is_playing_back() {
            self.recorder.playback_progress()
        } else if delta > 0.0 {
            0.0
        } else {
            1.0
        };
        self.recorder.scrub((base + delta).clamp(0.0, 1.0));
    }

    fn save_recording(&mut self) {
        if self.recorder.frame_count() == 0 {
            self.status_message = Some("Nothing to save — press R to record first".to_string());
            return;
        }
        match self.recorder.save_to_file(None) {
            Ok(path) => {
                let msg = format!("Saved to {}", path.display());
                println!("{msg}");
                self.status_message = Some(msg);
            }
            Err(e) => {
                let msg = format!("Save failed: {e}");
                eprintln!("{msg}");
                self.status_message = Some(msg);
            }
        }
    }

    fn load_recording(&mut self) {
        let path = PhysicsRecorder::default_output_path();
        match self.recorder.load_from_file(None) {
            Ok(()) => {
                let frames = self.recorder.frame_count();
                let duration = self.recorder.duration_ms() as f32 / 1000.0;
                println!("Loaded recording from {} ({frames} frames)", path.display());
                self.timeline.set_visible(true);
                self.recorder.scrub(0.0);
                self.status_message = Some(format!(
                    "Loaded {frames} frames ({duration:.1}s) — press P to play"
                ));
            }
            Err(e) => {
                let msg = format!("Load failed: {e}");
                eprintln!("Failed to load from {}: {e}", path.display());
                self.status_message = Some(msg);
            }
        }
    }
}

impl App for RecorderApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        let (lw, lh) = renderer.size();
        self.init_boxes(lw, lh);
        self.timeline.update_layout(lw, lh);

        println!("Physics Recorder Demo");
        println!("=====================");
        println!("1. Press R to start recording");
        println!("2. Click boxes or press Space to trigger spring bounces");
        println!("3. Press R again to stop (opens timeline bar)");
        println!("4. Press P or click Play to replay; drag bar or Left/Right to scrub");
        println!();
        println!("Other keys: T (timeline), S (save), L (load), Q/Esc (quit)");
        Ok(())
    }

    fn is_animating(&self) -> bool {
        self.recorder.is_recording()
            || self.recorder.is_playing_back()
            || self.timeline.is_dragging()
            || self
                .boxes
                .iter()
                .any(|b| b.scale_spring.is_animating() || b.offset_spring.is_animating())
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                            cx.exit();
                        }
                        PhysicalKey::Code(KeyCode::KeyR) => {
                            self.recorder.toggle();
                            if self.recorder.is_recording() {
                                self.status_message = None;
                                println!(
                                    "Recording started — click boxes or Space, then R to stop"
                                );
                            } else {
                                let frames = self.recorder.frame_count();
                                let duration = self.recorder.duration_ms() as f32 / 1000.0;
                                println!("Recording stopped ({frames} frames, {duration:.1}s)");
                                if frames > 0 {
                                    self.timeline.set_visible(true);
                                    self.status_message = Some(format!(
                                        "Recorded {frames} frames ({duration:.1}s) — press P or click Play"
                                    ));
                                }
                            }
                        }
                        PhysicalKey::Code(KeyCode::KeyP) => {
                            if self.recorder.frame_count() == 0 {
                                self.status_message =
                                    Some("Press R to record some animations first".to_string());
                            } else {
                                self.recorder.toggle_playback();
                                self.timeline.set_visible(true);
                                self.status_message = None;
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
                            self.scrub_by(-0.05);
                        }
                        PhysicalKey::Code(KeyCode::ArrowRight) => {
                            self.scrub_by(0.05);
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            if self.recorder.is_playing_back() {
                                self.recorder.stop_playback();
                            }
                            for b in &mut self.boxes {
                                b.trigger();
                            }
                        }
                        _ => {}
                    }
                    cx.request_frame();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse_pos = cx.renderer.to_logical(position.x as f32, position.y as f32);

                if self.mouse_down && self.timeline.is_dragging() {
                    self.timeline.handle_mouse_move(
                        self.mouse_pos.0,
                        self.mouse_pos.1,
                        &mut self.recorder,
                    );
                    cx.request_frame();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if *button == MouseButton::Left {
                    match state {
                        ElementState::Pressed => {
                            self.mouse_down = true;
                            self.handle_click(self.mouse_pos.0, self.mouse_pos.1);
                            cx.request_frame();
                        }
                        ElementState::Released => {
                            self.mouse_down = false;
                            self.timeline.handle_mouse_up();
                            cx.request_frame();
                        }
                    }
                }
            }
            WindowEvent::Resized(_) => {
                let (lw, lh) = cx.renderer.size();
                self.init_boxes(lw, lh);
                self.timeline.update_layout(lw, lh);
            }
            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        if let Some(recorded) = self.recorder.advance_playback(frame.dt) {
            for (i, b) in self.boxes.iter_mut().enumerate() {
                if let (Some(scale), Some(offset)) =
                    (recorded.spring(i * 2), recorded.spring(i * 2 + 1))
                {
                    b.apply_snapshot(scale, offset);
                }
            }
        } else {
            self.update_live(frame.dt);
        }
        self.draw(frame.renderer, frame.width, frame.height)
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    AppLoop::new("Lumina Physics Recorder Demo")
        .size(900, 700)
        .run(RecorderApp::new())
        .expect("event loop failed");
}
