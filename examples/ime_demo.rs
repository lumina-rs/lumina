//! IME (Input Method Editor) Demo
//!
//! Demonstrates international text input with Japanese, Chinese, Korean,
//! and other IME-based input methods.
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
//! - Escape/Q: Quit
//! - Enter: Clear text buffer

use std::io::Write;
use std::sync::Arc;
use std::time::Instant;

use lumina::backend::{PresentationMode, RenderError};
use lumina::compositor::RenderRequest;
use lumina::text::{GlyphAtlas, TextRenderer};
use lumina::{Color, Compositor, ImeEvent, Quad, TextInstance};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// Constants
// ============================================================================

const WINDOW_WIDTH: u32 = 800;
const WINDOW_HEIGHT: u32 = 500;
const PADDING: f32 = 20.0;

// ============================================================================
// GPU State
// ============================================================================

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
                required_features: wgpu::Features::PUSH_CONSTANTS,
                required_limits: wgpu::Limits { max_push_constant_size: 128, ..wgpu::Limits::default() },
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            })
            .await?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .find(|f| f.is_srgb())
            .copied()
            .unwrap_or(caps.formats[0]);

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width,
            height,
            present_mode: PresentationMode::default().select_best(&caps),
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &surface_config);

        // Buffer for text instances
        let text_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Text Instance Buffer"),
            size: (4096 * std::mem::size_of::<TextInstance>()) as u64,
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

// ============================================================================
// IME State
// ============================================================================

struct ImeTextState {
    /// Committed text buffer
    buffer: String,
    /// Current preedit (composition) text
    preedit: String,
    /// Cursor position in preedit
    preedit_cursor: Option<(usize, usize)>,
    /// Whether IME is currently enabled
    ime_enabled: bool,
}

impl Default for ImeTextState {
    fn default() -> Self {
        Self {
            buffer: String::new(),
            preedit: String::new(),
            preedit_cursor: None,
            ime_enabled: false,
        }
    }
}

impl ImeTextState {
    fn handle_ime_event(&mut self, event: &ImeEvent) {
        match event {
            ImeEvent::Enabled => {
                self.ime_enabled = true;
                println!("[IME] Enabled");
            }
            ImeEvent::Preedit { text, cursor } => {
                self.preedit = text.clone();
                self.preedit_cursor = *cursor;
                println!("[IME] Preedit: '{}' cursor: {:?}", text, cursor);
            }
            ImeEvent::Commit(text) => {
                self.buffer.push_str(text);
                self.preedit.clear();
                self.preedit_cursor = None;
                println!("[IME] Commit: '{}'", text);
            }
            ImeEvent::Disabled => {
                self.ime_enabled = false;
                self.preedit.clear();
                self.preedit_cursor = None;
                println!("[IME] Disabled");
            }
        }
    }

    fn handle_char(&mut self, ch: char) {
        // If we have active preedit, IME is handling input
        if !self.preedit.is_empty() {
            return;
        }

        // Direct character input (when IME is disabled or not composing)
        self.buffer.push(ch);
        println!("[Direct] Char: '{}'", ch);
    }

    fn handle_backspace(&mut self) {
        // Don't delete from buffer while composing
        if !self.preedit.is_empty() {
            return;
        }
        self.buffer.pop();
    }

    fn clear(&mut self) {
        self.buffer.clear();
        self.preedit.clear();
        self.preedit_cursor = None;
    }

    /// Returns the display text (buffer + preedit indicator)
    fn display_text(&self) -> String {
        if self.preedit.is_empty() {
            if self.buffer.is_empty() {
                "Type here...".to_string()
            } else {
                self.buffer.clone()
            }
        } else {
            format!("{}{}", self.buffer, self.preedit)
        }
    }
}

// ============================================================================
// Create Visual Elements
// ============================================================================

fn create_background_quads(
    compositor: &mut Compositor,
    width: f32,
    height: f32,
    ime_enabled: bool,
) -> Vec<Quad> {
    let mut instances = Vec::new();

    // Background
    instances.push(
        Quad::new()
            .at(0.0, 0.0)
            .size(width, height)
            .color(Color::new(0.08, 0.08, 0.10, 1.0)),
    );

    // Title bar
    instances.push(
        Quad::new()
            .at(PADDING, PADDING)
            .size(width - PADDING * 2.0, 50.0)
            .color(Color::new(0.15, 0.2, 0.35, 1.0))
            .corner_radii([12.0, 12.0, 0.0, 0.0]),
    );

    // Text input area background
    instances.push(
        Quad::new()
            .at(PADDING, PADDING + 50.0)
            .size(width - PADDING * 2.0, 120.0)
            .color(Color::new(0.12, 0.12, 0.15, 1.0))
            .corner_radii([0.0, 0.0, 12.0, 12.0])
            .border(2.0, Color::new(0.25, 0.25, 0.35, 1.0))
,
    );

    // IME status indicator
    let status_color = if ime_enabled {
        Color::new(0.2, 0.8, 0.4, 1.0) // Green when IME active
    } else {
        Color::new(0.5, 0.5, 0.5, 1.0) // Gray when direct input
    };
    instances.push(
        Quad::new()
            .at(PADDING + 12.0, PADDING + 19.0)
            .size(12.0, 12.0)
            .color(status_color)
            .corner_radii([6.0, 6.0, 6.0, 6.0]),
    );

    // Instructions panel
    let instructions_y = height - 180.0;
    instances.push(
        Quad::new()
            .at(PADDING, instructions_y)
            .size(width - PADDING * 2.0, 160.0)
            .color(Color::new(0.1, 0.1, 0.12, 1.0))
            .corner_radii([8.0, 8.0, 8.0, 8.0])
            .border(1.0, Color::new(0.2, 0.2, 0.25, 1.0))
,
    );

    instances
}

// ============================================================================
// App Handler
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    text_renderer: TextRenderer,
    glyph_atlas: Option<GlyphAtlas>,
    ime_state: ImeTextState,
    start_time: Instant,
    scale_factor: f64,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            text_renderer: TextRenderer::new(),
            glyph_atlas: None,
            ime_state: ImeTextState::default(),
            start_time: Instant::now(),
            scale_factor: 1.0,
        }
    }

    fn render(&mut self) {
        let Some(gpu) = self.gpu.as_ref() else { return };
        let Some(compositor) = self.compositor.as_mut() else { return };
        let Some(atlas) = self.glyph_atlas.as_mut() else { return };

        let output = match gpu.surface.get_current_texture() {
            Ok(tex) => tex,
            Err(_) => return,
        };

        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        // Use compositor's logical size for layout
        let (width, height) = compositor.logical_size();
        let time = self.start_time.elapsed().as_secs_f32();

        // Create background quads
        let quads = create_background_quads(compositor, width, height, self.ime_state.ime_enabled);

        // Prepare text instances
        let mut all_text_instances = Vec::new();
        let text_area_width = width - PADDING * 2.0 - 40.0;

        // Title text
        let title_buffer = self.text_renderer.create_buffer("IME Demo", 20.0, 28.0);
        let title_instances = self.text_renderer.prepare_buffer(
            &title_buffer,
            atlas,
            &gpu.queue,
            [PADDING + 32.0, PADDING + 12.0],
            [1.0, 1.0, 1.0, 1.0],
        );
        all_text_instances.extend(title_instances);

        // Status text
        let status_text = if self.ime_state.ime_enabled {
            "IME: Active"
        } else {
            "IME: Inactive"
        };
        let status_buffer = self.text_renderer.create_buffer(status_text, 14.0, 20.0);
        let status_instances = self.text_renderer.prepare_buffer(
            &status_buffer,
            atlas,
            &gpu.queue,
            [width - PADDING - 100.0, PADDING + 16.0],
            [0.7, 0.7, 0.8, 1.0],
        );
        all_text_instances.extend(status_instances);

        // Main text display (buffer + preedit)
        let display_text = self.ime_state.display_text();
        let is_placeholder = self.ime_state.buffer.is_empty() && self.ime_state.preedit.is_empty();

        let text_buffer = self
            .text_renderer
            .create_buffer_with_width(&display_text, 28.0, 36.0, text_area_width);
        let text_color = if is_placeholder {
            [0.4, 0.4, 0.5, 1.0]
        } else {
            [1.0, 1.0, 1.0, 1.0]
        };
        let text_instances = self.text_renderer.prepare_buffer(
            &text_buffer,
            atlas,
            &gpu.queue,
            [PADDING + 20.0, PADDING + 70.0],
            text_color,
        );
        all_text_instances.extend(text_instances);

        // Preedit indicator (underline text if composing)
        if !self.ime_state.preedit.is_empty() {
            let preedit_label = self
                .text_renderer
                .create_buffer("[composing]", 12.0, 16.0);
            let preedit_instances = self.text_renderer.prepare_buffer(
                &preedit_label,
                atlas,
                &gpu.queue,
                [PADDING + 20.0, PADDING + 140.0],
                [0.4, 0.6, 1.0, 1.0],
            );
            all_text_instances.extend(preedit_instances);
        }

        // Instructions
        let instructions_y = height - 180.0;
        let instructions = [
            ("How to test:", 16.0, [0.9, 0.9, 1.0, 1.0]),
            ("1. Enable your system IME (Japanese/Chinese/Korean)", 14.0, [0.7, 0.7, 0.8, 1.0]),
            ("2. Type phonetically (e.g., 'toukyou' for Tokyo)", 14.0, [0.7, 0.7, 0.8, 1.0]),
            ("3. Select from candidates to commit", 14.0, [0.7, 0.7, 0.8, 1.0]),
            ("", 14.0, [0.7, 0.7, 0.8, 1.0]),
            ("Controls: Backspace=delete, Enter=clear, Q/Esc=quit", 14.0, [0.5, 0.5, 0.6, 1.0]),
        ];

        let mut y_offset = instructions_y + 15.0;
        for (text, size, color) in instructions {
            if !text.is_empty() {
                let buffer = self.text_renderer.create_buffer(text, size, size + 8.0);
                let instances = self.text_renderer.prepare_buffer(
                    &buffer,
                    atlas,
                    &gpu.queue,
                    [PADDING + 15.0, y_offset],
                    color,
                );
                all_text_instances.extend(instances);
            }
            y_offset += size + 8.0;
        }

        // Create command encoder
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        let clear_color = wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.10,
            a: 1.0,
        };

        // Render quads
        let _ = compositor.render(
            &gpu.device,
            &gpu.queue,
            RenderRequest {
                encoder: &mut encoder,
                output: &view,
                quads: &quads,
                clear_color,
                time,
                damage: None,
                texture: None,
                backdrop: None,
                cursor: None,
            },
        );

        // Render text on top
        let _ = compositor.render_text(
            &mut encoder,
            &gpu.device,
            &gpu.queue,
            &view,
            atlas.texture_view(),
            &gpu.text_instance_buffer,
            &all_text_instances,
            None,
        );

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();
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
        self.scale_factor = window.scale_factor();

        // Enable IME
        window.set_ime_allowed(true);

        let size = window.inner_size();
        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        let compositor = Compositor::new(
            &gpu.device,
            &gpu.queue,
            size.width,
            size.height,
            gpu.surface_config.format,
            self.scale_factor as f32,
        )
        .expect("Failed to create compositor");

        // Create glyph atlas for text rendering
        let glyph_atlas = GlyphAtlas::with_default_size(&gpu.device);

        // Set scale factor on text renderer for HiDPI
        self.text_renderer.set_scale_factor(self.scale_factor as f32);

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.compositor = Some(compositor);
        self.glyph_atlas = Some(glyph_atlas);

        println!("\n=== IME Demo ===");
        println!("Type text to test IME input.");
        println!("Enable your system IME and type in Japanese/Chinese/Korean.");
        println!("Example: Type 'toukyou' with Japanese IME to get 東京\n");
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }

            WindowEvent::Resized(size) => {
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor.resize(&gpu.device, size.width, size.height);
                }
            }

            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale_factor = scale_factor;
            }

            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::Backspace) => {
                            self.ime_state.handle_backspace();
                        }
                        PhysicalKey::Code(KeyCode::Enter) => {
                            println!("\n[Buffer cleared]");
                            self.ime_state.clear();
                        }
                        _ => {
                            // Handle direct character input via KeyEvent.text
                            // (non-IME input, like typing 'a' with English keyboard)
                            if let Some(text) = &event.text {
                                for ch in text.chars() {
                                    if !ch.is_control() {
                                        self.ime_state.handle_char(ch);
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Handle IME events using Lumina's from_winit conversion
            WindowEvent::Ime(ime) => {
                let event = ImeEvent::from_winit(&ime);
                self.ime_state.handle_ime_event(&event);
            }

            WindowEvent::RedrawRequested => {
                self.render();

                // Print current state for debugging
                let display = self.ime_state.display_text();
                if display != "Type here..." {
                    print!("\rText: {}          ", display);
                    let _ = std::io::stdout().flush();
                }
            }

            _ => {}
        }

        // Request redraw
        if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }
}

// ============================================================================
// Main
// ============================================================================

fn main() {
    env_logger::init();

    let event_loop = EventLoop::new().expect("Failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = App::new();
    event_loop.run_app(&mut app).expect("Event loop failed");
}
