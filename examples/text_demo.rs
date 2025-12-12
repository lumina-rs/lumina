//! Text rendering demonstration.
//!
//! This example demonstrates Lumina's text rendering capabilities
//! using cosmic-text for shaping and a GPU texture atlas for glyph caching.
//!
//! Controls:
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::buffers::{QuadInstance, TextInstance};
use lumina::backend::pipelines::SdfPipeline;
use lumina::backend::RenderError;
use lumina::compositor::Compositor;
use lumina::text::{GlyphAtlas, TextRenderer};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

/// GPU state for rendering.
struct GpuState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    sdf_pipeline: SdfPipeline,
    sdf_instance_buffer: wgpu::Buffer,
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
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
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
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: surface_caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &surface_config);

        let sdf_pipeline = SdfPipeline::new(&device, &queue, surface_format);

        // Buffer for SDF quads (background panels)
        let sdf_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("SDF Instance Buffer"),
            size: (1024 * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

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
            sdf_pipeline,
            sdf_instance_buffer,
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

    fn size(&self) -> (u32, u32) {
        (self.surface_config.width, self.surface_config.height)
    }
}

/// Application state.
struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Compositor,
    text_renderer: TextRenderer,
    glyph_atlas: Option<GlyphAtlas>,
    start_time: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: Compositor::new(),
            text_renderer: TextRenderer::new(),
            glyph_atlas: None,
            start_time: Instant::now(),
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(ref gpu) = self.gpu else {
            return Ok(());
        };
        if self.glyph_atlas.is_none() {
            return Ok(());
        }

        // Use logical size for layout - compositor will scale to physical
        let (width, height) = self.compositor.logical_size();
        let time = self.start_time.elapsed().as_secs_f32();

        // Create background panels
        let bg_instances = vec![
            // Main background panel
            QuadInstance {
                position: [40.0, 40.0],
                size: [width - 80.0, height - 80.0],
                color: [0.15, 0.15, 0.2, 1.0],
                radii: [16.0; 4],
                border_width: 2.0,
                border_color: [0.3, 0.3, 0.4, 1.0],
                shadow_softness: 20.0,
                shadow_color: [0.0, 0.0, 0.0, 0.5],
                shadow_offset: [4.0, 4.0],
                ..QuadInstance::new()
            },
            // Accent bar
            QuadInstance {
                position: [60.0, 60.0],
                size: [width - 120.0, 6.0],
                color: [0.4, 0.6, 1.0, 1.0],
                radii: [3.0; 4],
                ..QuadInstance::new()
            },
        ];

        // Create text content
        let mut all_text_instances = Vec::new();
        let text_width = width - 160.0; // Padding on both sides

        // Title (with width constraint for wrapping)
        let title_buffer = self.text_renderer.create_buffer_with_width(
            "Lumina Text Rendering",
            48.0,
            56.0,
            text_width,
        );
        let title_instances = self.text_renderer.prepare_buffer(
            &title_buffer,
            &mut self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, 90.0],
            [1.0, 1.0, 1.0, 1.0],
        );
        let title_height = self.text_renderer.measure(&title_buffer).1;
        all_text_instances.extend(title_instances);

        // Subtitle
        let subtitle_y = 90.0 + title_height + 10.0;
        let subtitle_buffer = self.text_renderer.create_buffer_with_width(
            "High-performance GPU-accelerated text with cosmic-text",
            20.0,
            28.0,
            text_width,
        );
        let subtitle_instances = self.text_renderer.prepare_buffer(
            &subtitle_buffer,
            &mut self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, subtitle_y],
            [0.7, 0.7, 0.8, 1.0],
        );
        let subtitle_height = self.text_renderer.measure(&subtitle_buffer).1;
        all_text_instances.extend(subtitle_instances);

        // Body text
        let body_y = subtitle_y + subtitle_height + 20.0;
        let body_text = "Lumina uses a GPU texture atlas to cache rasterized glyphs.\n\
            This enables efficient rendering of thousands of characters\n\
            in a single draw call using instanced rendering.\n\n\
            Features:\n\
            - Signed Distance Field (SDF) shapes with smooth edges\n\
            - Real-time Gaussian blur for glass effects\n\
            - Native text shaping via cosmic-text\n\
            - Per-glyph positioning for complex scripts\n\
            - Subpixel anti-aliasing";

        let body_buffer = self.text_renderer.create_buffer_with_width(
            body_text,
            18.0,
            26.0,
            text_width,
        );
        let body_instances = self.text_renderer.prepare_buffer(
            &body_buffer,
            &mut self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, body_y],
            [0.85, 0.85, 0.9, 1.0],
        );
        all_text_instances.extend(body_instances);

        // Animated text
        let animated_hue = (time * 0.5).sin() * 0.5 + 0.5;
        let animated_color = hsv_to_rgb(animated_hue, 0.7, 1.0);

        let anim_buffer = self.text_renderer.create_buffer(
            &format!("Frame time: {:.1}ms", time * 1000.0 % 1000.0),
            16.0,
            24.0,
        );
        let anim_instances = self.text_renderer.prepare_buffer(
            &anim_buffer,
            &mut self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, height - 80.0],
            [animated_color.0, animated_color.1, animated_color.2, 1.0],
        );
        all_text_instances.extend(anim_instances);

        // Glyph cache stats
        let atlas = self.glyph_atlas.as_ref().unwrap();
        let stats_buffer = self.text_renderer.create_buffer(
            &format!("Glyphs cached: {}", atlas.glyph_count()),
            14.0,
            20.0,
        );
        let stats_instances = self.text_renderer.prepare_buffer(
            &stats_buffer,
            &mut self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [width - 200.0, height - 80.0],
            [0.5, 0.5, 0.6, 1.0],
        );
        all_text_instances.extend(stats_instances);

        // Get surface texture
        let output = gpu.surface.get_current_texture()?;
        let view = output.texture.create_view(&wgpu::TextureViewDescriptor::default());

        // Create command encoder
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Render Encoder"),
        });

        // Render background panels
        self.compositor.render_simple(
            &mut encoder,
            &gpu.queue,
            &view,
            &gpu.sdf_pipeline,
            &gpu.sdf_instance_buffer,
            &bg_instances,
            wgpu::Color {
                r: 0.05,
                g: 0.05,
                b: 0.08,
                a: 1.0,
            },
            time,
            None, // texture bind group
        );

        // Render text on top
        let atlas = self.glyph_atlas.as_ref().unwrap();
        self.compositor.render_text(
            &mut encoder,
            &gpu.device,
            &gpu.queue,
            &view,
            atlas.texture_view(),
            &gpu.text_instance_buffer,
            &all_text_instances,
        );

        // Submit and present
        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        Ok(())
    }
}

/// Convert HSV to RGB (h: 0-1, s: 0-1, v: 0-1)
fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let c = v * s;
    let h_prime = h * 6.0;
    let x = c * (1.0 - ((h_prime % 2.0) - 1.0).abs());
    let m = v - c;

    let (r, g, b) = match h_prime as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    (r + m, g + m, b + m)
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Text Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(900, 700));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        // Initialize compositor and set scale factor for HiDPI
        self.compositor.initialize(
            &gpu.device,
            &gpu.queue,
            size.width,
            size.height,
            gpu.surface_config.format,
        );
        self.compositor.set_scale_factor(scale_factor);
        self.text_renderer.set_scale_factor(scale_factor);

        // Create glyph atlas
        self.glyph_atlas = Some(GlyphAtlas::with_default_size(&gpu.device));

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.start_time = Instant::now();

        println!("Lumina Text Rendering Demo");
        println!("Press Q or Escape to quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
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
                        _ => {}
                    }
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(ref mut gpu) = self.gpu {
                    gpu.resize(size.width, size.height);
                    self.compositor.resize(&gpu.device, size.width, size.height);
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
