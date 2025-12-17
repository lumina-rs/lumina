//! Text transform demonstration.
//!
//! This example showcases Lumina's text transform capabilities including:
//! - Italic/skew transforms (synthetic italics without italic fonts)
//! - Rotation transforms
//! - Scale transforms
//! - Animated transforms
//!
//! Controls:
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::buffers::{QuadInstance, TextInstance};
use lumina::backend::pipelines::SdfPipeline;
use lumina::backend::RenderError;
use lumina::compositor::Compositor;
use lumina::text::{GlyphAtlas, TextRenderer, TextTransform};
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

        let sdf_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("SDF Instance Buffer"),
            size: (1024 * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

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

        let (width, height) = self.compositor.logical_size();
        let time = self.start_time.elapsed().as_secs_f32();

        // Background panels
        let bg_instances = vec![
            // Main background
            QuadInstance::new()
                .at(30.0, 30.0)
                .size(width - 60.0, height - 60.0)
                .color(0.12, 0.12, 0.15, 1.0)
                .corner_radius(12.0)
                .border(1.0, 0.25, 0.25, 0.3, 1.0)
                .shadow(16.0, [0.0, 0.0, 0.0, 0.4], [3.0, 3.0]),
        ];

        let mut all_text_instances = Vec::new();
        let atlas = self.glyph_atlas.as_mut().unwrap();

        // ========================================
        // Title
        // ========================================
        let title_buffer = self.text_renderer.create_buffer("Text Transform Demo", 36.0, 44.0);
        let title_instances = self.text_renderer.prepare_buffer(
            &title_buffer,
            atlas,
            &gpu.queue,
            [60.0, 60.0],
            [1.0, 1.0, 1.0, 1.0],
        );
        all_text_instances.extend(title_instances);

        // ========================================
        // Section 1: Italic/Skew Transforms
        // ========================================
        let section1_y = 130.0;

        let label1 = self.text_renderer.create_buffer("Italic/Skew:", 14.0, 20.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer(
            &label1,
            atlas,
            &gpu.queue,
            [60.0, section1_y],
            [0.6, 0.6, 0.7, 1.0],
        ));

        // Normal text
        let normal = self.text_renderer.create_buffer("Normal", 24.0, 32.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer(
            &normal,
            atlas,
            &gpu.queue,
            [60.0, section1_y + 25.0],
            [0.9, 0.9, 1.0, 1.0],
        ));

        // Light italic (-0.15)
        let light_italic = self.text_renderer.create_buffer("Light Italic", 24.0, 32.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer_italic(
            &light_italic,
            atlas,
            &gpu.queue,
            [180.0, section1_y + 25.0],
            [0.9, 0.9, 1.0, 1.0],
            -0.15,
        ));

        // Medium italic (-0.25)
        let medium_italic = self.text_renderer.create_buffer("Medium Italic", 24.0, 32.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer_italic(
            &medium_italic,
            atlas,
            &gpu.queue,
            [360.0, section1_y + 25.0],
            [0.9, 0.9, 1.0, 1.0],
            -0.25,
        ));

        // Heavy italic (-0.4)
        let heavy_italic = self.text_renderer.create_buffer("Heavy Italic", 24.0, 32.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer_italic(
            &heavy_italic,
            atlas,
            &gpu.queue,
            [560.0, section1_y + 25.0],
            [0.9, 0.9, 1.0, 1.0],
            -0.4,
        ));

        // Reverse skew (+0.3)
        let reverse = self.text_renderer.create_buffer("Reverse Skew", 24.0, 32.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer_italic(
            &reverse,
            atlas,
            &gpu.queue,
            [750.0, section1_y + 25.0],
            [1.0, 0.7, 0.5, 1.0],
            0.3,
        ));

        // ========================================
        // Section 2: Scale Transforms
        // ========================================
        let section2_y = 220.0;

        let label2 = self.text_renderer.create_buffer("Scale:", 14.0, 20.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer(
            &label2,
            atlas,
            &gpu.queue,
            [60.0, section2_y],
            [0.6, 0.6, 0.7, 1.0],
        ));

        // Condensed (scale X: 0.7)
        let condensed = self.text_renderer.create_buffer("Condensed", 24.0, 32.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer_with_transform(
            &condensed,
            atlas,
            &gpu.queue,
            [60.0, section2_y + 25.0],
            [0.9, 0.9, 1.0, 1.0],
            TextTransform::scaled(0.7, 1.0),
        ));

        // Extended (scale X: 1.4)
        let extended = self.text_renderer.create_buffer("Extended", 24.0, 32.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer_with_transform(
            &extended,
            atlas,
            &gpu.queue,
            [200.0, section2_y + 25.0],
            [0.9, 0.9, 1.0, 1.0],
            TextTransform::scaled(1.4, 1.0),
        ));

        // Tall (scale Y: 1.5)
        let tall = self.text_renderer.create_buffer("Tall", 24.0, 32.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer_with_transform(
            &tall,
            atlas,
            &gpu.queue,
            [420.0, section2_y + 25.0],
            [0.9, 0.9, 1.0, 1.0],
            TextTransform::scaled(1.0, 1.5),
        ));

        // Squished (scale Y: 0.6)
        let squished = self.text_renderer.create_buffer("Squished", 24.0, 32.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer_with_transform(
            &squished,
            atlas,
            &gpu.queue,
            [520.0, section2_y + 25.0],
            [0.9, 0.9, 1.0, 1.0],
            TextTransform::scaled(1.0, 0.6),
        ));

        // Combo: condensed + italic
        let combo = self.text_renderer.create_buffer("Italic Condensed", 24.0, 32.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer_with_transform(
            &combo,
            atlas,
            &gpu.queue,
            [680.0, section2_y + 25.0],
            [0.5, 1.0, 0.7, 1.0],
            TextTransform::new().with_skew(-0.2).with_scale(0.75, 1.0),
        ));

        // ========================================
        // Section 3: Rotation
        // ========================================
        let section3_y = 320.0;

        let label3 = self.text_renderer.create_buffer("Rotation:", 14.0, 20.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer(
            &label3,
            atlas,
            &gpu.queue,
            [60.0, section3_y],
            [0.6, 0.6, 0.7, 1.0],
        ));

        // Various rotation angles
        let angles = [-15.0_f32, -5.0, 5.0, 15.0, 30.0];
        let angle_labels = ["-15°", "-5°", "+5°", "+15°", "+30°"];

        for (i, (angle, label)) in angles.iter().zip(angle_labels.iter()).enumerate() {
            let buffer = self.text_renderer.create_buffer(label, 20.0, 28.0);
            all_text_instances.extend(self.text_renderer.prepare_buffer_with_transform(
                &buffer,
                atlas,
                &gpu.queue,
                [80.0 + i as f32 * 140.0, section3_y + 50.0],
                [0.9, 0.9, 1.0, 1.0],
                TextTransform::rotated(angle.to_radians()),
            ));
        }

        // ========================================
        // Section 4: Animated Transforms
        // ========================================
        let section4_y = 440.0;

        let label4 = self.text_renderer.create_buffer("Animated:", 14.0, 20.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer(
            &label4,
            atlas,
            &gpu.queue,
            [60.0, section4_y],
            [0.6, 0.6, 0.7, 1.0],
        ));

        // Oscillating skew
        let skew_amount = (time * 2.0).sin() * 0.3;
        let wave_text = self.text_renderer.create_buffer("Wavering", 28.0, 36.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer_with_transform(
            &wave_text,
            atlas,
            &gpu.queue,
            [60.0, section4_y + 30.0],
            [1.0, 0.8, 0.4, 1.0],
            TextTransform::italic(skew_amount),
        ));

        // Pulsing scale
        let scale = 1.0 + (time * 3.0).sin() * 0.2;
        let pulse_text = self.text_renderer.create_buffer("Pulsing", 28.0, 36.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer_with_transform(
            &pulse_text,
            atlas,
            &gpu.queue,
            [230.0, section4_y + 30.0],
            [0.4, 0.8, 1.0, 1.0],
            TextTransform::scaled(scale, scale),
        ));

        // Spinning rotation
        let rotation = time * 0.5;
        let spin_text = self.text_renderer.create_buffer("Spinning", 28.0, 36.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer_with_transform(
            &spin_text,
            atlas,
            &gpu.queue,
            [420.0, section4_y + 30.0],
            [1.0, 0.5, 0.8, 1.0],
            TextTransform::rotated(rotation),
        ));

        // Combined animation
        let combo_skew = (time * 1.5).sin() * 0.2;
        let combo_scale = 1.0 + (time * 2.0).cos() * 0.15;
        let combo_rot = (time * 0.3).sin() * 0.1;
        let combo_text = self.text_renderer.create_buffer("Combined!", 28.0, 36.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer_with_transform(
            &combo_text,
            atlas,
            &gpu.queue,
            [620.0, section4_y + 30.0],
            [0.6, 1.0, 0.6, 1.0],
            TextTransform::new()
                .with_skew(combo_skew)
                .with_scale(combo_scale, combo_scale)
                .with_rotation(combo_rot),
        ));

        // ========================================
        // Section 5: Stylized Menu Preview
        // ========================================
        let section5_y = 540.0;

        let label5 = self.text_renderer.create_buffer("Stylized Menu Preview:", 14.0, 20.0);
        all_text_instances.extend(self.text_renderer.prepare_buffer(
            &label5,
            atlas,
            &gpu.queue,
            [60.0, section5_y],
            [0.6, 0.6, 0.7, 1.0],
        ));

        // Simulated menu items (like Atlus-style)
        let menu_items = ["NEW GAME", "CONTINUE", "OPTIONS", "EXIT"];
        let selected = ((time * 0.5) as usize) % menu_items.len();

        for (i, item) in menu_items.iter().enumerate() {
            let y_offset = section5_y + 30.0 + i as f32 * 40.0;
            let buffer = self.text_renderer.create_buffer(item, 26.0, 34.0);

            if i == selected {
                // Selected item: normal, bright, with accent
                all_text_instances.extend(self.text_renderer.prepare_buffer(
                    &buffer,
                    atlas,
                    &gpu.queue,
                    [100.0, y_offset],
                    [1.0, 0.2, 0.3, 1.0],
                ));
            } else {
                // Unselected: heavy italic, dimmed
                let fade = 0.4 + 0.1 * (1.0 - (i as f32 - selected as f32).abs() / menu_items.len() as f32);
                all_text_instances.extend(self.text_renderer.prepare_buffer_italic(
                    &buffer,
                    atlas,
                    &gpu.queue,
                    [100.0, y_offset],
                    [0.8, 0.8, 0.9, fade],
                    -0.35,
                ));
            }
        }

        // Footer
        let footer = self.text_renderer.create_buffer(
            "Press Q or Escape to quit",
            12.0,
            18.0,
        );
        all_text_instances.extend(self.text_renderer.prepare_buffer(
            &footer,
            atlas,
            &gpu.queue,
            [60.0, height - 50.0],
            [0.4, 0.4, 0.5, 1.0],
        ));

        // Get surface texture
        let output = gpu.surface.get_current_texture()?;
        let view = output.texture.create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Render Encoder"),
        });

        // Render background
        self.compositor.render(
            &mut encoder,
            &gpu.queue,
            &view,
            &gpu.sdf_pipeline,
            &gpu.sdf_instance_buffer,
            &bg_instances,
            wgpu::Color { r: 0.05, g: 0.05, b: 0.07, a: 1.0 },
            time,
            None, // damage
            None,
        ).expect("render failed");

        // Render text
        let atlas = self.glyph_atlas.as_ref().unwrap();
        self.compositor.render_text(
            &mut encoder,
            &gpu.device,
            &gpu.queue,
            &view,
            atlas.texture_view(),
            &gpu.text_instance_buffer,
            &all_text_instances,
            None, // damage
        ).expect("render_text failed");

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Text Transform Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(1000, 750));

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

        self.glyph_atlas = Some(GlyphAtlas::with_default_size(&gpu.device));

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.start_time = Instant::now();

        println!("Lumina Text Transform Demo");
        println!("Showcasing italic, scale, rotation, and animated text transforms");
        println!("Press Q or Escape to quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    if let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key {
                        event_loop.exit();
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
