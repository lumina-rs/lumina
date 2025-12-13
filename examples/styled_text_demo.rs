//! Styled text rendering demonstration.
//!
//! This example demonstrates Lumina's stylized text capabilities:
//! - Text outlines/strokes
//! - Drop shadows
//! - Italic transforms
//! - Linear gradients on backgrounds
//!
//! Controls:
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::buffers::{QuadInstance, StyledTextInstance};
use lumina::backend::pipelines::{SdfPipeline, StyledTextPipeline, TextUniforms};
use lumina::backend::RenderError;
use lumina::compositor::Compositor;
use lumina::text::{GlyphAtlas, TextRenderer, TextStyle, TextTransform};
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
    styled_text_pipeline: StyledTextPipeline,
    sdf_instance_buffer: wgpu::Buffer,
    styled_text_buffer: wgpu::Buffer,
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
        let styled_text_pipeline = StyledTextPipeline::new(&device, &queue, surface_format);

        let sdf_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("SDF Instance Buffer"),
            size: (1024 * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let styled_text_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Styled Text Buffer"),
            size: (4096 * std::mem::size_of::<StyledTextInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            device,
            queue,
            surface,
            surface_config,
            sdf_pipeline,
            styled_text_pipeline,
            sdf_instance_buffer,
            styled_text_buffer,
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
    atlas_bind_group: Option<wgpu::BindGroup>,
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
            atlas_bind_group: None,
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

        let (width, height) = self.compositor.logical_size();
        let time = self.start_time.elapsed().as_secs_f32();

        // Create background panels with gradients
        let bg_instances = vec![
            // Main background with gradient
            QuadInstance::new()
                .at(40.0, 40.0)
                .size(width - 80.0, height - 80.0)
                .gradient([0.1, 0.1, 0.2, 1.0], [0.2, 0.15, 0.25, 1.0])
                .gradient_angle(std::f32::consts::FRAC_PI_2) // Top to bottom
                .corner_radius(16.0)
                .border(2.0, 0.3, 0.3, 0.4, 1.0)
                .shadow(20.0, [0.0, 0.0, 0.0, 0.5], [4.0, 4.0]),
            // Accent bar with horizontal gradient
            QuadInstance::new()
                .at(60.0, 60.0)
                .size(width - 120.0, 6.0)
                .gradient([0.4, 0.6, 1.0, 1.0], [1.0, 0.4, 0.6, 1.0])
                .gradient_angle(0.0) // Left to right
                .corner_radius(3.0),
            // Animated accent with diagonal gradient
            QuadInstance::new()
                .at(60.0, height - 100.0)
                .size(200.0, 40.0)
                .gradient(
                    [0.2, 0.8, 0.4, 0.8],
                    [0.8, 0.4, 0.2, 0.8],
                )
                .gradient_angle(time * 0.5) // Rotating gradient
                .corner_radius(8.0)
                .skew(-0.15),
        ];

        // Create styled text
        let mut all_styled_text = Vec::new();

        // Title with outline and shadow
        let title_style = TextStyle::new()
            .fill([1.0, 1.0, 1.0, 1.0])
            .outline([0.1, 0.1, 0.3, 1.0], 2.0)
            .shadow([0.0, 0.0, 0.0, 0.6], [3.0, 3.0])
            .italic(-0.15);

        let title_buffer = self.text_renderer.create_buffer(
            "STYLED TEXT",
            56.0,
            64.0,
        );
        let title_instances = self.text_renderer.prepare_buffer_styled(
            &title_buffer,
            self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, 90.0],
            title_style,
        );
        all_styled_text.extend(title_instances);

        // Subtitle with just outline
        let subtitle_style = TextStyle::new()
            .fill([0.8, 0.9, 1.0, 1.0])
            .outline([0.2, 0.3, 0.5, 0.8], 1.0);

        let subtitle_buffer = self.text_renderer.create_buffer(
            "Outlines, Shadows, and Transforms",
            24.0,
            32.0,
        );
        let subtitle_instances = self.text_renderer.prepare_buffer_styled(
            &subtitle_buffer,
            self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, 160.0],
            subtitle_style,
        );
        all_styled_text.extend(subtitle_instances);

        // Example: Text with heavy shadow
        let shadow_style = TextStyle::new()
            .fill([1.0, 0.9, 0.7, 1.0])
            .shadow_blur([0.0, 0.0, 0.0, 0.8], [4.0, 4.0], 2.0);

        let shadow_buffer = self.text_renderer.create_buffer(
            "Heavy Drop Shadow",
            28.0,
            36.0,
        );
        let shadow_instances = self.text_renderer.prepare_buffer_styled(
            &shadow_buffer,
            self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, 220.0],
            shadow_style,
        );
        all_styled_text.extend(shadow_instances);

        // Example: Bold outline text
        let outline_style = TextStyle::new()
            .fill([0.2, 0.2, 0.3, 1.0])
            .outline([1.0, 0.8, 0.2, 1.0], 2.5);

        let outline_buffer = self.text_renderer.create_buffer(
            "BOLD OUTLINE",
            32.0,
            40.0,
        );
        let outline_instances = self.text_renderer.prepare_buffer_styled(
            &outline_buffer,
            self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, 280.0],
            outline_style,
        );
        all_styled_text.extend(outline_instances);

        // Example: Rotated text
        let rotated_style = TextStyle::new()
            .fill([0.7, 0.9, 1.0, 1.0])
            .outline([0.3, 0.5, 0.7, 0.6], 1.0)
            .transform(TextTransform::rotated(-0.1));

        let rotated_buffer = self.text_renderer.create_buffer(
            "Slightly Rotated",
            22.0,
            28.0,
        );
        let rotated_instances = self.text_renderer.prepare_buffer_styled(
            &rotated_buffer,
            self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, 350.0],
            rotated_style,
        );
        all_styled_text.extend(rotated_instances);

        // Animated text with cycling hue
        let hue = (time * 0.3).sin() * 0.5 + 0.5;
        let (r, g, b) = hsv_to_rgb(hue, 0.8, 1.0);

        let animated_style = TextStyle::new()
            .fill([r, g, b, 1.0])
            .outline([0.0, 0.0, 0.0, 0.9], 1.5)
            .shadow([0.0, 0.0, 0.0, 0.5], [2.0, 2.0])
            .italic((time * 2.0).sin() * 0.1);

        let animated_buffer = self.text_renderer.create_buffer(
            "Animated Style",
            36.0,
            44.0,
        );
        let animated_instances = self.text_renderer.prepare_buffer_styled(
            &animated_buffer,
            self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, 420.0],
            animated_style,
        );
        all_styled_text.extend(animated_instances);

        // Stats
        let atlas = self.glyph_atlas.as_ref().unwrap();
        let stats_style = TextStyle::new()
            .fill([0.5, 0.5, 0.6, 1.0]);

        let stats_buffer = self.text_renderer.create_buffer(
            &format!("Glyphs: {} | Time: {:.1}s", atlas.glyph_count(), time),
            14.0,
            20.0,
        );
        let stats_instances = self.text_renderer.prepare_buffer_styled(
            &stats_buffer,
            self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [width - 220.0, height - 80.0],
            stats_style,
        );
        all_styled_text.extend(stats_instances);

        // Get surface texture
        let output = gpu.surface.get_current_texture()?;
        let view = output.texture.create_view(&wgpu::TextureViewDescriptor::default());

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
            None,
        ).expect("render_simple failed");

        // Render styled text
        self.render_styled_text(
            &mut encoder,
            &gpu.queue,
            &view,
            &all_styled_text,
        );

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        Ok(())
    }

    fn render_styled_text(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        instances: &[StyledTextInstance],
    ) {
        let Some(ref gpu) = self.gpu else { return };
        let Some(ref atlas_bind_group) = self.atlas_bind_group else { return };

        if instances.is_empty() {
            return;
        }

        // Scale instances for HiDPI
        let scale = self.compositor.scale_factor();
        let scaled: Vec<StyledTextInstance> = instances.iter().map(|i| i.scaled(scale)).collect();

        // Upload instances
        queue.write_buffer(
            &gpu.styled_text_buffer,
            0,
            bytemuck::cast_slice(&scaled),
        );

        // Update uniforms
        let (phys_w, phys_h) = gpu.size();
        let uniforms = TextUniforms {
            viewport_size: [phys_w as f32, phys_h as f32],
            _padding: [0.0, 0.0],
        };
        gpu.styled_text_pipeline.update_uniforms(queue, &uniforms);

        // Render pass
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Styled Text Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        render_pass.set_pipeline(gpu.styled_text_pipeline.pipeline());
        render_pass.set_bind_group(0, gpu.styled_text_pipeline.uniform_bind_group(), &[]);
        render_pass.set_bind_group(1, atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, gpu.styled_text_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, gpu.styled_text_buffer.slice(..));
        render_pass.draw(0..6, 0..scaled.len() as u32);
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
            .with_title("Lumina Styled Text Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(900, 600));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        self.compositor.initialize(
            &gpu.device,
            &gpu.queue,
            size.width,
            size.height,
            gpu.surface_config.format,
        );
        self.compositor.set_scale_factor(scale_factor);
        self.text_renderer.set_scale_factor(scale_factor);

        // Create glyph atlas and bind group
        let atlas = GlyphAtlas::with_default_size(&gpu.device);
        let atlas_bind_group = gpu.styled_text_pipeline.create_atlas_bind_group(
            &gpu.device,
            atlas.texture_view(),
        );

        self.glyph_atlas = Some(atlas);
        self.atlas_bind_group = Some(atlas_bind_group);
        self.window = Some(window);
        self.gpu = Some(gpu);
        self.start_time = Instant::now();

        println!("Lumina Styled Text Demo");
        println!("Features: Outlines, Shadows, Transforms, Gradients");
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
