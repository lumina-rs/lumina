//! Reactive State UI Demo
//!
//! Demonstrates Lumina's reactive state management integrated with the rendering system.
//! This example shows how Signal/Effect/Computed can drive a live UI.
//!
//! Uses the high-level `Renderer` API for simplified GPU setup and rendering.
//!
//! Controls:
//! - Up/Down: Adjust counter
//! - Left/Right: Adjust temperature
//! - Space: Toggle dark/light mode
//! - R: Reset all values
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::RenderError;
use lumina::{Color, Computed, Quad, Renderer, Signal};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

/// Reactive application state using Signals.
struct ReactiveState {
    // Primary signals (user-controlled)
    counter: Signal<i32>,
    temperature: Signal<f32>,
    dark_mode: Signal<bool>,

    // Computed values (derived from signals)
    counter_doubled: Computed<i32>,
    temp_status: Computed<String>,
}

impl ReactiveState {
    fn new() -> Self {
        let counter = Signal::new(0);
        let temperature = Signal::new(22.0_f32);
        let dark_mode = Signal::new(true);

        // Computed: counter doubled
        let counter_doubled = Computed::new({
            let c = counter.clone();
            move || c.get() * 2
        });

        // Computed: temperature status
        let temp_status = Computed::new({
            let t = temperature.clone();
            move || {
                let temp = t.get();
                if temp < 10.0 {
                    "Freezing".to_string()
                } else if temp < 18.0 {
                    "Cold".to_string()
                } else if temp < 24.0 {
                    "Comfortable".to_string()
                } else if temp < 30.0 {
                    "Warm".to_string()
                } else {
                    "Hot!".to_string()
                }
            }
        });

        Self {
            counter,
            temperature,
            dark_mode,
            counter_doubled,
            temp_status,
        }
    }

    fn reset(&self) {
        self.counter.set(0);
        self.temperature.set(22.0);
        self.dark_mode.set(true);
    }
}

/// Application state.
struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    state: ReactiveState,
    start_time: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            state: ReactiveState::new(),
            start_time: Instant::now(),
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(renderer) = &mut self.renderer else {
            return Ok(());
        };

        let (w, h) = renderer.size();
        let time = self.start_time.elapsed().as_secs_f32();

        // Read reactive state
        let is_dark = self.state.dark_mode.get();
        let counter = self.state.counter.get();
        let counter_doubled = self.state.counter_doubled.get();
        let temperature = self.state.temperature.get();
        let temp_status = self.state.temp_status.get();

        // Theme colors
        let (bg_color, card_color, text_color, muted_color) = if is_dark {
            (
                Color::srgba(0.06, 0.06, 0.09, 1.0),
                Color::srgba(0.12, 0.12, 0.16, 1.0),
                Color::WHITE,
                Color::srgba(0.55, 0.55, 0.6, 1.0),
            )
        } else {
            (
                Color::srgba(0.94, 0.94, 0.96, 1.0),
                Color::srgba(1.0, 1.0, 1.0, 1.0),
                Color::srgba(0.1, 0.1, 0.12, 1.0),
                Color::srgba(0.5, 0.5, 0.55, 1.0),
            )
        };

        // Layout constants
        let margin = 32.0;
        let card_gap = 20.0;
        let card_width = (w - margin * 2.0 - card_gap * 2.0) / 3.0;
        let card_height = 180.0;
        let card_y = (h - card_height) / 2.0;

        let mut quads = Vec::new();

        // === Card 1: Counter ===
        let card1_x = margin;
        quads.push(
            Quad::new()
                .at(card1_x, card_y)
                .size(card_width, card_height)
                .color(card_color)
                .corner_radius(16.0)
                .shadow(
                    20.0,
                    Color::srgba(0.0, 0.0, 0.0, if is_dark { 0.5 } else { 0.12 }),
                    [0.0, 4.0],
                ),
        );

        // Counter text
        renderer
            .text("COUNTER")
            .at(card1_x + 24.0, card_y + 24.0)
            .size(11.0)
            .color(muted_color)
            .queue();

        renderer
            .text(&format!("{}", counter))
            .at(card1_x + 24.0, card_y + 50.0)
            .size(64.0)
            .color(text_color)
            .queue();

        renderer
            .text(&format!("x2 = {}", counter_doubled))
            .at(card1_x + 24.0, card_y + 130.0)
            .size(16.0)
            .color(Color::srgba(0.4, 0.65, 1.0, 1.0))
            .queue();

        renderer
            .text("Up / Down")
            .at(card1_x + 24.0, card_y + 155.0)
            .size(12.0)
            .color(muted_color)
            .queue();

        // === Card 2: Temperature ===
        let card2_x = margin + card_width + card_gap;
        quads.push(
            Quad::new()
                .at(card2_x, card_y)
                .size(card_width, card_height)
                .color(card_color)
                .corner_radius(16.0)
                .shadow(
                    20.0,
                    Color::srgba(0.0, 0.0, 0.0, if is_dark { 0.5 } else { 0.12 }),
                    [0.0, 4.0],
                ),
        );

        // Temperature text
        renderer
            .text("TEMPERATURE")
            .at(card2_x + 24.0, card_y + 24.0)
            .size(11.0)
            .color(muted_color)
            .queue();

        renderer
            .text(&format!("{:.0}°C", temperature))
            .at(card2_x + 24.0, card_y + 50.0)
            .size(64.0)
            .color(text_color)
            .queue();

        // Status (computed) with color
        let status_color = match temp_status.as_str() {
            "Freezing" => Color::srgba(0.4, 0.7, 1.0, 1.0),
            "Cold" => Color::srgba(0.5, 0.8, 0.9, 1.0),
            "Comfortable" => Color::srgba(0.4, 0.85, 0.5, 1.0),
            "Warm" => Color::srgba(1.0, 0.7, 0.3, 1.0),
            _ => Color::srgba(1.0, 0.4, 0.3, 1.0),
        };

        renderer
            .text(&temp_status)
            .at(card2_x + 24.0, card_y + 130.0)
            .size(16.0)
            .color(status_color)
            .queue();

        renderer
            .text("Left / Right")
            .at(card2_x + 24.0, card_y + 155.0)
            .size(12.0)
            .color(muted_color)
            .queue();

        // === Card 3: Theme ===
        let card3_x = margin + (card_width + card_gap) * 2.0;
        quads.push(
            Quad::new()
                .at(card3_x, card_y)
                .size(card_width, card_height)
                .color(card_color)
                .corner_radius(16.0)
                .shadow(
                    20.0,
                    Color::srgba(0.0, 0.0, 0.0, if is_dark { 0.5 } else { 0.12 }),
                    [0.0, 4.0],
                ),
        );

        // Theme text
        renderer
            .text("THEME")
            .at(card3_x + 24.0, card_y + 24.0)
            .size(11.0)
            .color(muted_color)
            .queue();

        // Theme icon/indicator
        let indicator_size = 48.0;
        let indicator_x = card3_x + 24.0;
        let indicator_y = card_y + 60.0;
        quads.push(
            Quad::new()
                .at(indicator_x, indicator_y)
                .size(indicator_size, indicator_size)
                .color(if is_dark {
                    Color::srgba(0.2, 0.2, 0.35, 1.0)
                } else {
                    Color::srgba(1.0, 0.85, 0.3, 1.0)
                })
                .corner_radius(24.0),
        );

        // Theme name
        let theme_text = if is_dark { "Dark" } else { "Light" };
        renderer
            .text(theme_text)
            .at(indicator_x + indicator_size + 16.0, indicator_y + 8.0)
            .size(28.0)
            .color(text_color)
            .queue();

        renderer
            .text("Space")
            .at(card3_x + 24.0, card_y + 155.0)
            .size(12.0)
            .color(muted_color)
            .queue();

        // === Title at top ===
        renderer
            .text("Reactive State Demo")
            .at(margin, margin)
            .size(28.0)
            .color(text_color)
            .queue();

        // === Footer ===
        renderer
            .text("Signal + Computed values update the UI reactively  |  R: Reset  Q: Quit")
            .at(margin, h - margin - 14.0)
            .size(13.0)
            .color(muted_color)
            .queue();

        // === Render ===
        let clear_color = wgpu::Color {
            r: bg_color.r as f64,
            g: bg_color.g as f64,
            b: bg_color.b as f64,
            a: 1.0,
        };

        renderer.frame(clear_color, time)?.quads(&quads).present()?;

        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Reactive State Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(960, 400));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();

        // Create renderer - handles all GPU setup internally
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

        println!("Lumina Reactive State UI Demo");
        println!("==============================");
        println!("Up/Down    - Adjust counter");
        println!("Left/Right - Adjust temperature");
        println!("Space      - Toggle dark/light mode");
        println!("R          - Reset all values");
        println!("Q/Escape   - Quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        // Let renderer handle resize and scale factor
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
                        PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            self.state.counter.update(|v| *v += 1);
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            self.state.counter.update(|v| *v -= 1);
                        }
                        PhysicalKey::Code(KeyCode::ArrowRight) => {
                            self.state.temperature.update(|v| *v += 1.0);
                        }
                        PhysicalKey::Code(KeyCode::ArrowLeft) => {
                            self.state.temperature.update(|v| *v -= 1.0);
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            self.state.dark_mode.update(|v| *v = !*v);
                        }
                        PhysicalKey::Code(KeyCode::KeyR) => {
                            self.state.reset();
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::RedrawRequested => {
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
