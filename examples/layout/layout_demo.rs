//! Layout demonstration using View hierarchy and Taffy.
//!
//! This example demonstrates Lumina's flexbox layout system
//! with nested views that automatically position themselves.
//!
//! Controls:
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::Quad;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::pipelines::{SdfPipeline, SdfPushConstants};
use lumina::backend::{PresentationMode, RenderError};
use lumina::{AlignItems, Color, JustifyContent, View, ViewTree};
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
    instance_buffer: wgpu::Buffer,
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

        let sdf_pipeline = SdfPipeline::new(&device, &queue, surface_format);

        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Instance Buffer"),
            size: (1024 * std::mem::size_of::<Quad>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            device,
            queue,
            surface,
            surface_config,
            sdf_pipeline,
            instance_buffer,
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

/// Creates the demo UI hierarchy.
fn create_ui() -> View {
    // Root container - full size, column layout
    View::new()
        .with_style(|s| s
            .width_percent(100.0)
            .height_percent(100.0)
            .column()
            .padding(20.0)
            .gap(20.0)
            .background(Color::from_rgb(0.1, 0.1, 0.15)))
        // Header
        .child(
            View::new()
                .with_style(|s| s
                    .height(60.0)
                    .width_percent(100.0)
                    .row()
                    .align(AlignItems::Center)
                    .justify(JustifyContent::SpaceBetween)
                    .padding(16.0)
                    .corner_radius(12.0)
                    .background(Color::from_rgba(0.2, 0.2, 0.3, 1.0))
                    .shadow(10.0, Color::from_rgba(0.0, 0.0, 0.0, 0.3), [2.0, 2.0]))
                // Logo area
                .child(View::new().with_style(|s| s
                    .size(40.0, 40.0)
                    .corner_radius(8.0)
                    .background(Color::from_rgb(0.4, 0.6, 1.0))))
                // Nav items
                .child(View::new().with_style(|s| s
                    .row()
                    .gap(12.0))
                    .child(View::new().with_style(|s| s
                        .size(80.0, 32.0)
                        .corner_radius(6.0)
                        .background(Color::from_rgba(1.0, 1.0, 1.0, 0.1))))
                    .child(View::new().with_style(|s| s
                        .size(80.0, 32.0)
                        .corner_radius(6.0)
                        .background(Color::from_rgba(1.0, 1.0, 1.0, 0.1))))
                    .child(View::new().with_style(|s| s
                        .size(80.0, 32.0)
                        .corner_radius(6.0)
                        .background(Color::from_rgba(1.0, 1.0, 1.0, 0.1)))))
        )
        // Main content area
        .child(
            View::new()
                .with_style(|s| s
                    .flex_grow(1.0)
                    .row()
                    .gap(20.0))
                // Sidebar
                .child(
                    View::new()
                        .with_style(|s| s
                            .width(200.0)
                            .column()
                            .padding(16.0)
                            .gap(12.0)
                            .corner_radius(12.0)
                            .background(Color::from_rgba(0.15, 0.15, 0.2, 1.0)))
                        // Sidebar items
                        .child(View::new().with_style(|s| s
                            .height(40.0)
                            .corner_radius(8.0)
                            .background(Color::from_rgba(0.4, 0.6, 1.0, 0.8))))
                        .child(View::new().with_style(|s| s
                            .height(40.0)
                            .corner_radius(8.0)
                            .background(Color::from_rgba(1.0, 1.0, 1.0, 0.1))))
                        .child(View::new().with_style(|s| s
                            .height(40.0)
                            .corner_radius(8.0)
                            .background(Color::from_rgba(1.0, 1.0, 1.0, 0.1))))
                        .child(View::new().with_style(|s| s
                            .height(40.0)
                            .corner_radius(8.0)
                            .background(Color::from_rgba(1.0, 1.0, 1.0, 0.1))))
                )
                // Content area
                .child(
                    View::new()
                        .with_style(|s| s
                            .flex_grow(1.0)
                            .column()
                            .padding(24.0)
                            .gap(16.0)
                            .corner_radius(12.0)
                            .background(Color::from_rgba(0.15, 0.15, 0.2, 1.0)))
                        // Content cards in a row
                        .child(
                            View::new()
                                .with_style(|s| s
                                    .row()
                                    .gap(16.0))
                                .child(View::new().with_style(|s| s
                                    .flex_grow(1.0)
                                    .height(120.0)
                                    .corner_radius(8.0)
                                    .background(Color::from_rgba(0.9, 0.4, 0.4, 0.8))))
                                .child(View::new().with_style(|s| s
                                    .flex_grow(1.0)
                                    .height(120.0)
                                    .corner_radius(8.0)
                                    .background(Color::from_rgba(0.4, 0.9, 0.4, 0.8))))
                                .child(View::new().with_style(|s| s
                                    .flex_grow(1.0)
                                    .height(120.0)
                                    .corner_radius(8.0)
                                    .background(Color::from_rgba(0.4, 0.4, 0.9, 0.8))))
                        )
                        // Main content area
                        .child(
                            View::new()
                                .with_style(|s| s
                                    .flex_grow(1.0)
                                    .corner_radius(8.0)
                                    .background(Color::from_rgba(0.1, 0.1, 0.15, 1.0))
                                    .border(1.0, Color::from_rgba(1.0, 1.0, 1.0, 0.1)))
                        )
                )
        )
        // Footer
        .child(
            View::new()
                .with_style(|s| s
                    .height(40.0)
                    .row()
                    .center()
                    .corner_radius(8.0)
                    .background(Color::from_rgba(0.15, 0.15, 0.2, 1.0)))
        )
}

/// Application state.
struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    view_tree: Option<ViewTree>,
    start_time: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            view_tree: None,
            start_time: Instant::now(),
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(ref gpu) = self.gpu else {
            return Ok(());
        };
        let Some(ref mut view_tree) = self.view_tree else {
            return Ok(());
        };

        let (width, height) = gpu.size();
        let time = self.start_time.elapsed().as_secs_f32();

        // Compute layout for current window size
        view_tree.compute_layout(width as f32, height as f32)
            .expect("layout computation failed");

        // Generate quads from the view tree and convert to GPU instances
        let quads = view_tree.generate_quads();
        let instances: Vec<QuadInstance> = quads.iter().map(|q| q.to_instance()).collect();

        // Prepare push constants
        let push_constants = SdfPushConstants::without_cursor(
            [width as f32, height as f32],
            time,
        );

        // Upload instance data
        if !instances.is_empty() {
            gpu.queue
                .write_buffer(&gpu.instance_buffer, 0, bytemuck::cast_slice(&instances));
        }

        // Get surface texture
        let output = gpu.surface.get_current_texture()?;
        let view = output.texture.create_view(&wgpu::TextureViewDescriptor::default());

        // Create command encoder
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Render Encoder"),
        });

        // Render pass
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Layout Demo Render Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.05,
                            g: 0.05,
                            b: 0.08,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            if !instances.is_empty() {
                render_pass.set_pipeline(gpu.sdf_pipeline.pipeline());
                render_pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
                render_pass.set_bind_group(0, gpu.sdf_pipeline.dummy_texture_bind_group(), &[]);
                render_pass.set_bind_group(1, gpu.sdf_pipeline.default_materials_gradients_bind_group(), &[]);
                render_pass.set_vertex_buffer(0, gpu.sdf_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, gpu.instance_buffer.slice(..));
                render_pass.draw(0..6, 0..instances.len() as u32);
            }
        }

        // Submit and present
        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Layout Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(1000, 700));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        // Create the view tree with our UI
        let view_tree = ViewTree::new(create_ui()).expect("failed to create view tree");

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.view_tree = Some(view_tree);
        self.start_time = Instant::now();

        println!("Lumina Layout Demo");
        println!("Demonstrating flexbox layout with nested views");
        println!("Try resizing the window!");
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
