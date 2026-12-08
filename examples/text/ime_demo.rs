//! IME (Input Method Editor) Demo
//!
//! Demonstrates international text input with Japanese, Chinese, Korean,
//! and other IME-based input methods using the modern TextField API.
//!
//! # How to Test
//!
//! 1. **Windows**: Enable Microsoft Japanese IME in Settings > Time & Language > Language
//!    - Press Alt+Shift to switch input methods
//!    - Type "toukyou" and select 東京 from candidates
//!
//! 2. **macOS**: System Preferences > Keyboard > Input Sources > Add Japanese
//!    - Press Ctrl+Space to switch input methods
//!    - Type "toukyou" in Romaji mode
//!
//! 3. **Linux**: Install IBus or Fcitx with Japanese support
//!    - Use Super+Space or your configured shortcut
//!    - Type "toukyou" and convert
//!
//! # Controls
//!
//! - Type characters to test IME input
//! - Backspace: Delete last character
//! - Enter: Clear text buffer (when not composing)
//! - Escape (when not composing) or Cmd/Ctrl+Q: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::RenderError;
use lumina::text::TextField;
use lumina::{Color, ImeEvent, Quad, Renderer};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// Constants
// ============================================================================

const WINDOW_WIDTH: u32 = 800;
const WINDOW_HEIGHT: u32 = 500;
const PADDING: f32 = 20.0;
const FONT_SIZE: f32 = 28.0;
const LINE_HEIGHT: f32 = 36.0;

// ============================================================================
// Create Visual Elements
// ============================================================================

fn create_background_quads(width: f32, height: f32, ime_enabled: bool) -> Vec<Quad> {
    let mut quads = Vec::new();

    // Background
    quads.push(
        Quad::new()
            .at(0.0, 0.0)
            .size(width, height)
            .color(Color::srgba(0.08, 0.08, 0.10, 1.0)),
    );

    // Title bar
    quads.push(
        Quad::new()
            .at(PADDING, PADDING)
            .size(width - PADDING * 2.0, 50.0)
            .color(Color::srgba(0.15, 0.2, 0.35, 1.0))
            .corner_radii([12.0, 12.0, 0.0, 0.0]),
    );

    // Text input area background
    quads.push(
        Quad::new()
            .at(PADDING, PADDING + 50.0)
            .size(width - PADDING * 2.0, 120.0)
            .color(Color::srgba(0.12, 0.12, 0.15, 1.0))
            .corner_radii([0.0, 0.0, 12.0, 12.0])
            .border(2.0, Color::srgba(0.25, 0.25, 0.35, 1.0)),
    );

    // IME status indicator
    let status_color = if ime_enabled {
        Color::srgba(0.2, 0.8, 0.4, 1.0) // Green when IME active
    } else {
        Color::srgba(0.5, 0.5, 0.5, 1.0) // Gray when direct input
    };
    quads.push(
        Quad::new()
            .at(PADDING + 12.0, PADDING + 19.0)
            .size(12.0, 12.0)
            .color(status_color)
            .corner_radii([6.0, 6.0, 6.0, 6.0]),
    );

    // Instructions panel
    let instructions_y = height - 180.0;
    quads.push(
        Quad::new()
            .at(PADDING, instructions_y)
            .size(width - PADDING * 2.0, 160.0)
            .color(Color::srgba(0.1, 0.1, 0.12, 1.0))
            .corner_radii([8.0, 8.0, 8.0, 8.0])
            .border(1.0, Color::srgba(0.2, 0.2, 0.25, 1.0)),
    );

    quads
}

// ============================================================================
// App Handler
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    text_field: TextField,
    modifiers: ModifiersState,
    start_time: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            text_field: TextField::empty(),
            modifiers: ModifiersState::empty(),
            start_time: Instant::now(),
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(renderer) = self.renderer.as_mut() else {
            return Ok(());
        };
        let Some(window) = self.window.as_ref() else {
            return Ok(());
        };

        let (width, height) = renderer.size();
        let time = self.start_time.elapsed().as_secs_f64();
        let text_area_width = width - PADDING * 2.0 - 40.0;
        let text_origin = [PADDING + 20.0, PADDING + 70.0];

        // Create background quads
        let mut quads = create_background_quads(width, height, self.text_field.is_ime_enabled());

        // Queue UI text using high-level API
        renderer
            .text("IME Demo")
            .at(PADDING + 32.0, PADDING + 12.0)
            .size(20.0)
            .color(Color::WHITE)
            .queue();

        // Status text
        let status_text = if self.text_field.is_composing() {
            "IME: Composing"
        } else if self.text_field.is_ime_enabled() {
            "IME: Active"
        } else {
            "IME: Inactive"
        };
        renderer
            .text(status_text)
            .at(width - PADDING - 120.0, PADDING + 16.0)
            .size(14.0)
            .color(Color::srgba(0.7, 0.7, 0.8, 1.0))
            .queue();

        // For the main text input, we need TextRenderer for preedit handling
        let is_placeholder = self.text_field.is_empty() && !self.text_field.is_composing();

        // Phase 1: Create buffer and gather all text_renderer-only data in one scope
        let (text_buffer, ime_cursor_info, underline_quads) = {
            let text_renderer = renderer.compositor_mut().text_renderer_mut().unwrap();

            // Create buffer with preedit if composing
            let (buffer, preedit_start, preedit_end) =
                if let Some(preedit) = self.text_field.preedit() {
                    text_renderer.create_buffer_with_preedit_and_width(
                        self.text_field.text(),
                        self.text_field.cursor(),
                        preedit,
                        FONT_SIZE,
                        LINE_HEIGHT,
                        text_area_width,
                    )
                } else {
                    let display = if is_placeholder {
                        "Type here..."
                    } else {
                        self.text_field.text()
                    };
                    let buf = text_renderer.create_buffer_with_width(
                        display,
                        FONT_SIZE,
                        LINE_HEIGHT,
                        text_area_width,
                    );
                    (buf, 0, 0)
                };

            // Get IME cursor position
            let cursor_info = if self.text_field.is_composing() {
                if let Some(preedit_cursor) = self.text_field.preedit_cursor() {
                    text_renderer.get_preedit_cursor_pos(&buffer, preedit_start, preedit_cursor)
                } else {
                    None
                }
            } else {
                let cursor = self.text_field.cursor();
                text_renderer.get_cursor_pos(&buffer, cursor)
            };

            // Get preedit underlines
            let underlines = if self.text_field.is_composing() {
                let style = self.text_field.preedit_style();
                let rects = text_renderer.get_preedit_underline_rects(
                    &buffer,
                    preedit_start,
                    preedit_end,
                    style.underline_offset,
                    style.underline_thickness,
                );
                let color = style
                    .underline_color
                    .unwrap_or(Color::srgba(0.4, 0.6, 1.0, 1.0));
                rects
                    .into_iter()
                    .map(|(x, y, w, h)| {
                        Quad::new()
                            .at(text_origin[0] + x, text_origin[1] + y)
                            .size(w, h)
                            .color(color)
                    })
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };

            (buffer, cursor_info, underlines)
        };
        // text_renderer borrow ends here

        // Update IME cursor area for candidate window placement and draw a
        // visible caret at the insertion point.
        if let Some((x, y, h)) = ime_cursor_info {
            let text_x = text_origin[0] + x;
            let text_y = text_origin[1] + y;
            let scale = renderer.scale_factor();

            window.set_ime_cursor_area(
                PhysicalPosition::new((text_x * scale) as i32, (text_y * scale) as i32),
                winit::dpi::PhysicalSize::new(1, (h * scale) as u32),
            );

            quads.push(
                Quad::new()
                    .at(text_x, text_y)
                    .size(2.0, h)
                    .corner_radius(1.0)
                    .color(Color::srgba(0.4, 0.8, 1.0, 1.0)),
            );
        }

        // Add preedit underlines to quads
        quads.extend(underline_quads);

        // Phase 2: Prepare text instances using queue_arc and text_resources_mut
        let main_text_instances = {
            let queue = renderer.queue_arc();
            let (text_renderer, glyph_atlas) =
                renderer.compositor_mut().text_resources_mut().unwrap();

            let text_color = if is_placeholder {
                [0.4, 0.4, 0.5, 1.0]
            } else {
                [1.0, 1.0, 1.0, 1.0]
            };
            text_renderer.prepare_buffer(&text_buffer, glyph_atlas, &queue, text_origin, text_color)
        };
        // Borrows end here, renderer is free to use

        // Composing indicator
        if self.text_field.is_composing() {
            renderer
                .text("[composing]")
                .at(PADDING + 20.0, PADDING + 140.0)
                .size(12.0)
                .color(Color::srgba(0.4, 0.6, 1.0, 1.0))
                .queue();
        }

        // Instructions
        let instructions_y = height - 180.0;
        let instructions = [
            ("How to test:", 16.0, Color::srgba(0.9, 0.9, 1.0, 1.0)),
            (
                "1. Enable your system IME (Japanese/Chinese/Korean)",
                14.0,
                Color::srgba(0.7, 0.7, 0.8, 1.0),
            ),
            (
                "2. Type phonetically (e.g., 'toukyou' for Tokyo)",
                14.0,
                Color::srgba(0.7, 0.7, 0.8, 1.0),
            ),
            (
                "3. Select from candidates to commit",
                14.0,
                Color::srgba(0.7, 0.7, 0.8, 1.0),
            ),
            ("", 14.0, Color::srgba(0.7, 0.7, 0.8, 1.0)),
            (
                "Controls: Backspace=delete, Enter=clear, Esc/Cmd+Q=quit",
                14.0,
                Color::srgba(0.5, 0.5, 0.6, 1.0),
            ),
        ];

        let mut y_offset = instructions_y + 15.0;
        for (text, size, color) in instructions {
            if !text.is_empty() {
                renderer
                    .text(text)
                    .at(PADDING + 15.0, y_offset)
                    .size(size)
                    .color(color)
                    .queue();
            }
            y_offset += size + 8.0;
        }

        // Render frame with quads and queued text
        let clear_color = wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.10,
            a: 1.0,
        };

        // Render with main text instances added
        renderer
            .frame(clear_color, time)?
            .quads(&quads)
            .text_instances(&main_text_instances)
            .present()?;

        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("IME Demo - International Text Input")
            .with_inner_size(winit::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());

        // Enable IME manually — this demo doesn't use a ViewTree, so automatic
        // IME management via PlatformOutput isn't available.
        window.set_ime_allowed(true);

        let size = window.inner_size();

        // Use high-level Renderer API with automatic scale factor from window
        let renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        ))
        .expect("Failed to create renderer");

        window.request_redraw();
        self.window = Some(window);
        self.renderer = Some(renderer);

        println!("\n=== IME Demo ===");
        println!("Type text to test IME input.");
        println!("Enable your system IME and type in Japanese/Chinese/Korean.");
        println!("Example: Type 'toukyou' with Japanese IME to get 東京");
        println!("Controls: Backspace=delete, Enter=clear, Esc/Cmd+Q=quit\n");
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        // Let renderer handle resize and scale factor changes automatically
        if let Some(renderer) = &mut self.renderer {
            renderer.handle_window_event(&event);
        }

        let mut needs_redraw = false;

        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }

            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }

            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    let primary_mod = self.modifiers.super_key() || self.modifiers.control_key();
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::KeyQ) if primary_mod => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::Escape) if !self.text_field.is_composing() => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::Backspace)
                            if !self.text_field.is_composing() =>
                        {
                            self.text_field.delete_backward();
                            needs_redraw = true;
                        }
                        PhysicalKey::Code(KeyCode::Enter) if !self.text_field.is_composing() => {
                            println!("\n[Buffer cleared]");
                            self.text_field.clear();
                            needs_redraw = true;
                        }
                        _ if !primary_mod => {
                            // Handle direct character input via KeyEvent.text
                            if let Some(text) = &event.text {
                                for ch in text.chars() {
                                    if !ch.is_control() {
                                        self.text_field.insert_char(ch);
                                        needs_redraw = true;
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }

            // Handle IME events using the TextField API
            WindowEvent::Ime(ime) => {
                let event = ImeEvent::from_winit(&ime);
                println!("[IME] {:?}", event);
                self.text_field.handle_ime(&event);
                needs_redraw = true;
            }

            WindowEvent::Resized(_)
            | WindowEvent::ScaleFactorChanged { .. }
            | WindowEvent::Focused(_)
            | WindowEvent::Occluded(false) => {
                needs_redraw = true;
            }

            WindowEvent::RedrawRequested => {
                if let Err(e) = self.render() {
                    eprintln!("Render error: {}", e);
                }
            }

            _ => {}
        }

        if needs_redraw && let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }
}

// ============================================================================
// Main
// ============================================================================

fn main() {
    tracing_subscriber::fmt::init();

    let event_loop = EventLoop::new().expect("Failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = App::new();
    event_loop.run_app(&mut app).expect("Event loop failed");
}
