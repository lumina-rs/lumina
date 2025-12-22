//! Text transform demonstration.
//!
//! This example showcases Lumina's text transform capabilities including:
//! - Italic/skew transforms (synthetic italics without italic fonts)
//! - Rotation transforms
//! - Scale transforms
//! - Animated transforms
//!
//! Uses ViewTree for layout structure and TextRenderer for transformed text.
//!
//! Controls:
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::{PresentationMode, RenderError};
use lumina::compositor::{Compositor, RenderRequest};
use lumina::text::{GlyphAtlas, TextRenderer, TextTransform};
use lumina::{Color, TextInstance, View, ViewTree};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// Layout Constants
// ============================================================================

const PADDING: f32 = 30.0;
const SECTION_GAP: f32 = 16.0;
const INNER_PADDING: f32 = 20.0;

// ============================================================================
// Theme
// ============================================================================

struct Theme {
    bg: Color,
    section_bg: Color,
    border: Color,
    title: [f32; 4],
    label: [f32; 4],
    text: [f32; 4],
}

impl Theme {
    fn dark() -> Self {
        Self {
            bg: Color::new(0.05, 0.05, 0.07, 1.0),
            section_bg: Color::new(0.12, 0.12, 0.15, 1.0),
            border: Color::new(0.25, 0.25, 0.3, 1.0),
            title: [1.0, 1.0, 1.0, 1.0],
            label: [0.6, 0.6, 0.7, 1.0],
            text: [0.9, 0.9, 1.0, 1.0],
        }
    }
}

// ============================================================================
// View Builders - Using ViewTree for layout
// ============================================================================

/// Build section container with title
fn build_section(w: f32, h: f32, theme: &Theme) -> View {
    View::new().with_style(|s| {
        s.width(w)
            .height(h)
            .background(theme.section_bg)
            .corner_radius(12.0)
            .border(1.0, theme.border)
    })
}

/// Build the main layout structure
fn build_ui(w: f32, h: f32, theme: &Theme) -> View {
    let content_w = w - PADDING * 2.0;
    let section_h = 90.0;
    let menu_section_h = 180.0;
    let anim_section_h = 80.0;

    View::new()
        .with_style(|s| {
            s.width(w)
                .height(h)
                .background(theme.bg)
                .padding(PADDING)
                .column()
                .gap(SECTION_GAP)
        })
        // Title area
        .child(View::new().with_style(|s| s.width(content_w).height(50.0)))
        // Section 1: Italic/Skew
        .child(build_section(content_w, section_h, theme))
        // Section 2: Scale
        .child(build_section(content_w, section_h, theme))
        // Section 3: Rotation
        .child(build_section(content_w, section_h + 20.0, theme))
        // Section 4: Animated
        .child(build_section(content_w, anim_section_h, theme))
        // Section 5: Menu Preview
        .child(build_section(content_w, menu_section_h, theme))
}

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

        let surface_caps = surface.get_capabilities(&adapter);
        let surface_format = surface_caps
            .formats
            .iter()
            .find(|f| f.is_srgb())
            .copied()
            .unwrap_or(surface_caps.formats[0]);

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width,
            height,
            present_mode: PresentationMode::default().select_best(&surface_caps),
            alpha_mode: surface_caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &surface_config);

        let text_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Text Instance Buffer"),
            size: (8192 * std::mem::size_of::<TextInstance>()) as u64,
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
// Application
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    text_renderer: TextRenderer,
    glyph_atlas: Option<GlyphAtlas>,
    start_time: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            text_renderer: TextRenderer::new(),
            glyph_atlas: None,
            start_time: Instant::now(),
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(ref gpu) = self.gpu else {
            return Ok(());
        };
        let Some(ref mut compositor) = self.compositor else {
            return Ok(());
        };
        let Some(ref mut atlas) = self.glyph_atlas else {
            return Ok(());
        };

        let (width, height) = compositor.logical_size();
        let time = self.start_time.elapsed().as_secs_f32();
        let theme = Theme::dark();

        // Build UI and compute layout
        let ui = build_ui(width, height, &theme);
        let mut tree = ViewTree::new(ui).expect("failed to create view tree");
        tree.compute_layout(width, height)
            .expect("layout computation failed");

        // Generate quads from ViewTree
        let quads = tree.generate_quads();

        // Get section positions from layout (node indices: 0=root, 1=title, 2-6=sections)
        let title_y = PADDING;
        let section1_y = PADDING + 50.0 + SECTION_GAP;
        let section2_y = section1_y + 90.0 + SECTION_GAP;
        let section3_y = section2_y + 90.0 + SECTION_GAP;
        let section4_y = section3_y + 110.0 + SECTION_GAP;
        let section5_y = section4_y + 80.0 + SECTION_GAP;

        let mut all_text = Vec::new();

        // ========================================
        // Title
        // ========================================
        let title_buffer = self
            .text_renderer
            .create_buffer("Text Transform Demo", 36.0, 44.0);
        all_text.extend(self.text_renderer.prepare_buffer(
            &title_buffer,
            atlas,
            &gpu.queue,
            [PADDING, title_y],
            theme.title,
        ));

        // ========================================
        // Section 1: Italic/Skew
        // ========================================
        let s1_x = PADDING + INNER_PADDING;
        let s1_y = section1_y + INNER_PADDING;

        let label1 = self.text_renderer.create_buffer("Italic/Skew:", 13.0, 18.0);
        all_text.extend(self.text_renderer.prepare_buffer(
            &label1,
            atlas,
            &gpu.queue,
            [s1_x, s1_y],
            theme.label,
        ));

        // Text samples in a row
        let row_y = s1_y + 28.0;
        let samples = [
            ("Normal", 0.0, 0),
            ("Light Italic", -0.15, 120),
            ("Medium", -0.25, 280),
            ("Heavy", -0.4, 400),
            ("Reverse", 0.3, 500),
        ];

        for (text, skew, offset) in samples {
            let buf = self.text_renderer.create_buffer(text, 22.0, 30.0);
            if skew == 0.0 {
                all_text.extend(self.text_renderer.prepare_buffer(
                    &buf,
                    atlas,
                    &gpu.queue,
                    [s1_x + offset as f32, row_y],
                    theme.text,
                ));
            } else {
                all_text.extend(self.text_renderer.prepare_buffer_italic(
                    &buf,
                    atlas,
                    &gpu.queue,
                    [s1_x + offset as f32, row_y],
                    if skew > 0.0 {
                        [1.0, 0.7, 0.5, 1.0]
                    } else {
                        theme.text
                    },
                    skew,
                ));
            }
        }

        // ========================================
        // Section 2: Scale
        // ========================================
        let s2_x = PADDING + INNER_PADDING;
        let s2_y = section2_y + INNER_PADDING;

        let label2 = self.text_renderer.create_buffer("Scale:", 13.0, 18.0);
        all_text.extend(self.text_renderer.prepare_buffer(
            &label2,
            atlas,
            &gpu.queue,
            [s2_x, s2_y],
            theme.label,
        ));

        let row_y = s2_y + 28.0;
        let scale_samples = [
            ("Condensed", 0.7, 1.0, 0),
            ("Extended", 1.4, 1.0, 140),
            ("Tall", 1.0, 1.4, 320),
            ("Squished", 1.0, 0.6, 420),
        ];

        for (text, sx, sy, offset) in scale_samples {
            let buf = self.text_renderer.create_buffer(text, 22.0, 30.0);
            all_text.extend(self.text_renderer.prepare_buffer_with_transform(
                &buf,
                atlas,
                &gpu.queue,
                [s2_x + offset as f32, row_y],
                theme.text,
                TextTransform::scaled(sx, sy),
            ));
        }

        // Combo: condensed + italic
        let combo = self
            .text_renderer
            .create_buffer("Italic Condensed", 22.0, 30.0);
        all_text.extend(self.text_renderer.prepare_buffer_with_transform(
            &combo,
            atlas,
            &gpu.queue,
            [s2_x + 550.0, row_y],
            [0.5, 1.0, 0.7, 1.0],
            TextTransform::new().with_skew(-0.2).with_scale(0.75, 1.0),
        ));

        // ========================================
        // Section 3: Rotation
        // ========================================
        let s3_x = PADDING + INNER_PADDING;
        let s3_y = section3_y + INNER_PADDING;

        let label3 = self.text_renderer.create_buffer("Rotation:", 13.0, 18.0);
        all_text.extend(self.text_renderer.prepare_buffer(
            &label3,
            atlas,
            &gpu.queue,
            [s3_x, s3_y],
            theme.label,
        ));

        let angles: [(_, f32); 5] = [("-15°", -15.0), ("-5°", -5.0), ("+5°", 5.0), ("+15°", 15.0), ("+30°", 30.0)];
        for (i, (label, angle)) in angles.iter().enumerate() {
            let buf = self.text_renderer.create_buffer(label, 20.0, 28.0);
            all_text.extend(self.text_renderer.prepare_buffer_with_transform(
                &buf,
                atlas,
                &gpu.queue,
                [s3_x + 20.0 + i as f32 * 130.0, s3_y + 50.0],
                theme.text,
                TextTransform::rotated((*angle).to_radians()),
            ));
        }

        // ========================================
        // Section 4: Animated
        // ========================================
        let s4_x = PADDING + INNER_PADDING;
        let s4_y = section4_y + INNER_PADDING;

        let label4 = self.text_renderer.create_buffer("Animated:", 13.0, 18.0);
        all_text.extend(self.text_renderer.prepare_buffer(
            &label4,
            atlas,
            &gpu.queue,
            [s4_x, s4_y],
            theme.label,
        ));

        // Oscillating skew
        let skew = (time * 2.0).sin() * 0.3;
        let wave = self.text_renderer.create_buffer("Wavering", 26.0, 34.0);
        all_text.extend(self.text_renderer.prepare_buffer_with_transform(
            &wave,
            atlas,
            &gpu.queue,
            [s4_x, s4_y + 28.0],
            [1.0, 0.8, 0.4, 1.0],
            TextTransform::italic(skew),
        ));

        // Pulsing scale
        let scale = 1.0 + (time * 3.0).sin() * 0.2;
        let pulse = self.text_renderer.create_buffer("Pulsing", 26.0, 34.0);
        all_text.extend(self.text_renderer.prepare_buffer_with_transform(
            &pulse,
            atlas,
            &gpu.queue,
            [s4_x + 170.0, s4_y + 28.0],
            [0.4, 0.8, 1.0, 1.0],
            TextTransform::scaled(scale, scale),
        ));

        // Spinning
        let spin = self.text_renderer.create_buffer("Spinning", 26.0, 34.0);
        all_text.extend(self.text_renderer.prepare_buffer_with_transform(
            &spin,
            atlas,
            &gpu.queue,
            [s4_x + 350.0, s4_y + 28.0],
            [1.0, 0.5, 0.8, 1.0],
            TextTransform::rotated(time * 0.5),
        ));

        // Combined
        let combined = self.text_renderer.create_buffer("Combined!", 26.0, 34.0);
        all_text.extend(self.text_renderer.prepare_buffer_with_transform(
            &combined,
            atlas,
            &gpu.queue,
            [s4_x + 530.0, s4_y + 28.0],
            [0.6, 1.0, 0.6, 1.0],
            TextTransform::new()
                .with_skew((time * 1.5).sin() * 0.2)
                .with_scale(
                    1.0 + (time * 2.0).cos() * 0.15,
                    1.0 + (time * 2.0).cos() * 0.15,
                )
                .with_rotation((time * 0.3).sin() * 0.1),
        ));

        // ========================================
        // Section 5: Menu Preview
        // ========================================
        let s5_x = PADDING + INNER_PADDING;
        let s5_y = section5_y + INNER_PADDING;

        let label5 = self
            .text_renderer
            .create_buffer("Stylized Menu Preview:", 13.0, 18.0);
        all_text.extend(self.text_renderer.prepare_buffer(
            &label5,
            atlas,
            &gpu.queue,
            [s5_x, s5_y],
            theme.label,
        ));

        let menu = ["NEW GAME", "CONTINUE", "OPTIONS", "EXIT"];
        let selected = ((time * 0.5) as usize) % menu.len();

        for (i, item) in menu.iter().enumerate() {
            let buf = self.text_renderer.create_buffer(item, 24.0, 32.0);
            let y = s5_y + 28.0 + i as f32 * 36.0;

            if i == selected {
                all_text.extend(self.text_renderer.prepare_buffer(
                    &buf,
                    atlas,
                    &gpu.queue,
                    [s5_x + 40.0, y],
                    [1.0, 0.2, 0.3, 1.0],
                ));
            } else {
                let fade =
                    0.4 + 0.1 * (1.0 - (i as f32 - selected as f32).abs() / menu.len() as f32);
                all_text.extend(self.text_renderer.prepare_buffer_italic(
                    &buf,
                    atlas,
                    &gpu.queue,
                    [s5_x + 40.0, y],
                    [0.8, 0.8, 0.9, fade],
                    -0.35,
                ));
            }
        }

        // Footer
        let footer = self
            .text_renderer
            .create_buffer("Press Q or Escape to quit", 12.0, 16.0);
        all_text.extend(self.text_renderer.prepare_buffer(
            &footer,
            atlas,
            &gpu.queue,
            [PADDING, height - PADDING],
            [0.4, 0.4, 0.5, 1.0],
        ));

        // ========================================
        // Render
        // ========================================
        let output = gpu.surface.get_current_texture()?;
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        // Render quads from ViewTree
        compositor
            .render(
                &gpu.device,
                &gpu.queue,
                RenderRequest {
                    encoder: &mut encoder,
                    output: &view,
                    quads: &quads,
                    clear_color: wgpu::Color {
                        r: theme.bg.r as f64,
                        g: theme.bg.g as f64,
                        b: theme.bg.b as f64,
                        a: 1.0,
                    },
                    time,
                    damage: None,
                    texture: None,
                    backdrop: None,
                cursor: None,
                },
            )
            .expect("render failed");

        // Render text on top
        compositor
            .render_text(
                &mut encoder,
                &gpu.device,
                &gpu.queue,
                &view,
                atlas.texture_view(),
                &gpu.text_instance_buffer,
                &all_text,
                None,
            )
            .expect("render_text failed");

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Text Transform Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(900, 700));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        let compositor = Compositor::new(
            &gpu.device,
            &gpu.queue,
            size.width,
            size.height,
            gpu.surface_config.format,
            scale_factor,
        )
        .expect("Failed to create compositor");

        self.text_renderer.set_scale_factor(scale_factor);
        self.glyph_atlas = Some(GlyphAtlas::with_default_size(&gpu.device));
        self.window = Some(window);
        self.gpu = Some(gpu);
        self.compositor = Some(compositor);
        self.start_time = Instant::now();

        println!("Lumina Text Transform Demo");
        println!("==========================");
        println!("Showcasing italic, scale, rotation, and animated text transforms");
        println!("Press Q or Escape to quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    if let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key {
                        event_loop.exit();
                    }
                }
            }
            WindowEvent::Resized(size) => {
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor.resize(&gpu.device, size.width, size.height);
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
