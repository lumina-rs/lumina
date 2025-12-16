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

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::buffers::{QuadInstance, TextInstance};
use lumina::backend::pipelines::SdfPipeline;
use lumina::backend::RenderError;
use lumina::compositor::Compositor;
use lumina::math::Spring1D;
use lumina::text::{GlyphAtlas, TextRenderer};
use lumina::tools::{PhysicsRecorder, SpringSnapshot, TimelineHit, TimelineOverlay};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

/// A box with spring-animated scale and position offset.
struct AnimatedBox {
    base_x: f32,
    base_y: f32,
    size: f32,
    color: [f32; 4],
    scale_spring: Spring1D,
    offset_spring: Spring1D,
}

impl AnimatedBox {
    fn new(x: f32, y: f32, size: f32, color: [f32; 4]) -> Self {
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

    fn to_quad(&self) -> QuadInstance {
        let scale = self.scale_spring.position();
        let offset = self.offset_spring.position();
        let scaled_size = self.size * scale;
        let x = self.base_x + offset - (scaled_size - self.size) / 2.0;
        let y = self.base_y + offset - (scaled_size - self.size) / 2.0;

        QuadInstance {
            position: [x, y],
            size: [scaled_size, scaled_size],
            color: self.color,
            radii: [12.0 * scale; 4],
            border_width: 2.0,
            border_color: [1.0, 1.0, 1.0, 0.5],
            shadow_softness: 12.0 * scale,
            shadow_color: [0.0, 0.0, 0.0, 0.4],
            shadow_offset: [4.0 * scale, 6.0 * scale],
            ..QuadInstance::new()
        }
    }
}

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
                ..Default::default()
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

struct PhysicsRecorderApp {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Compositor,
    text_renderer: TextRenderer,
    glyph_atlas: Option<GlyphAtlas>,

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

impl PhysicsRecorderApp {
    fn new() -> Self {
        let mut recorder = PhysicsRecorder::new();

        // Register springs for tracking (6 boxes * 2 springs each)
        for i in 0..6 {
            recorder.register_1d(&format!("box{}_scale", i), 180.0, 0.8);
            recorder.register_1d(&format!("box{}_offset", i), 200.0, 1.0);
        }

        Self {
            window: None,
            gpu: None,
            compositor: Compositor::new(),
            text_renderer: TextRenderer::new(),
            glyph_atlas: None,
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
            [0.9, 0.3, 0.3, 1.0], // Red
            [0.3, 0.9, 0.3, 1.0], // Green
            [0.3, 0.3, 0.9, 1.0], // Blue
            [0.9, 0.9, 0.3, 1.0], // Yellow
            [0.9, 0.3, 0.9, 1.0], // Magenta
            [0.3, 0.9, 0.9, 1.0], // Cyan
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
        let gpu = match &self.gpu {
            Some(g) => g,
            None => return Ok(()),
        };
        let glyph_atlas = match &mut self.glyph_atlas {
            Some(a) => a,
            None => return Ok(()),
        };

        let (_width, _height) = self.compositor.logical_size();

        // Build quad instances
        let mut quads: Vec<QuadInstance> = Vec::new();

        // Add animated boxes
        for b in &self.boxes {
            quads.push(b.to_quad());
        }

        // Add HUD background
        quads.push(QuadInstance {
            position: [10.0, 10.0],
            size: [280.0, 130.0],
            color: [0.0, 0.0, 0.0, 0.8],
            radii: [8.0; 4],
            border_width: 1.0,
            border_color: [0.4, 0.4, 0.5, 0.8],
            ..QuadInstance::new()
        });

        // Add timeline overlay quads
        quads.extend(self.timeline.render(&self.recorder));

        // Build text
        let mut text_instances: Vec<TextInstance> = Vec::new();
        let text_x = 20.0;
        let mut text_y = 24.0;
        let line_height = 18.0;

        // Title
        let title = self.text_renderer.create_buffer("Physics Recorder Demo", 16.0, 20.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &title,
            glyph_atlas,
            &gpu.queue,
            [text_x, text_y],
            [1.0, 1.0, 1.0, 1.0],
        ));
        text_y += line_height + 6.0;

        // Recording status
        let rec_status = if self.recorder.is_recording() {
            format!("[R] Recording: {} frames", self.recorder.frame_count())
        } else {
            format!("[R] Stopped: {} frames", self.recorder.frame_count())
        };
        let rec_color = if self.recorder.is_recording() {
            [1.0, 0.3, 0.3, 1.0]
        } else {
            [0.6, 0.6, 0.6, 1.0]
        };
        let rec_buf = self.text_renderer.create_buffer(&rec_status, 14.0, 18.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &rec_buf,
            glyph_atlas,
            &gpu.queue,
            [text_x, text_y],
            rec_color,
        ));
        text_y += line_height;

        // Timeline visibility
        let tl_status = format!(
            "[T] Timeline: {}",
            if self.timeline.is_visible() { "Visible" } else { "Hidden" }
        );
        let tl_color = if self.timeline.is_visible() {
            [0.3, 1.0, 0.3, 1.0]
        } else {
            [0.6, 0.6, 0.6, 1.0]
        };
        let tl_buf = self.text_renderer.create_buffer(&tl_status, 14.0, 18.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &tl_buf,
            glyph_atlas,
            &gpu.queue,
            [text_x, text_y],
            tl_color,
        ));
        text_y += line_height;

        // Playback status
        if self.recorder.is_playing_back() {
            let pb_status = format!(
                "Playback: {:.1}s / {:.1}s",
                self.recorder.playback_position_ms().unwrap_or(0) as f32 / 1000.0,
                self.recorder.duration_ms() as f32 / 1000.0
            );
            let pb_buf = self.text_renderer.create_buffer(&pb_status, 14.0, 18.0);
            text_instances.extend(self.text_renderer.prepare_buffer(
                &pb_buf,
                glyph_atlas,
                &gpu.queue,
                [text_x, text_y],
                [0.5, 0.8, 1.0, 1.0],
            ));
            text_y += line_height;
        }

        // Instructions
        let inst = "[S]ave  [L]oad  Click boxes to animate";
        let inst_buf = self.text_renderer.create_buffer(inst, 12.0, 16.0);
        text_instances.extend(self.text_renderer.prepare_buffer(
            &inst_buf,
            glyph_atlas,
            &gpu.queue,
            [text_x, text_y + 4.0],
            [0.5, 0.5, 0.5, 1.0],
        ));

        // Time label on timeline
        if self.timeline.is_visible() {
            let time_label = self.timeline.time_label(&self.recorder);
            let (tx, ty) = self.timeline.time_label_position();
            let time_buf = self.text_renderer.create_buffer(&time_label, 12.0, 14.0);
            text_instances.extend(self.text_renderer.prepare_buffer(
                &time_buf,
                glyph_atlas,
                &gpu.queue,
                [tx, ty],
                [1.0, 1.0, 1.0, 1.0],
            ));
        }

        // Render
        let output = gpu.surface.get_current_texture()?;
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        self.compositor.render(
            &mut encoder,
            &gpu.queue,
            &view,
            &gpu.sdf_pipeline,
            &gpu.sdf_instance_buffer,
            &quads,
            wgpu::Color {
                r: 0.08,
                g: 0.08,
                b: 0.12,
                a: 1.0,
            },
            0.0,
            None,
        ).expect("render failed");

        self.compositor.render_text(
            &mut encoder,
            &gpu.device,
            &gpu.queue,
            &view,
            glyph_atlas.texture_view(),
            &gpu.text_instance_buffer,
            &text_instances,
        ).expect("render_text failed");

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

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
        match self.recorder.export_json() {
            Ok(json) => {
                let path = "physics_recording.json";
                if std::fs::write(path, &json).is_ok() {
                    println!("Saved recording to {}", path);
                } else {
                    eprintln!("Failed to write file");
                }
            }
            Err(e) => eprintln!("Failed to export: {}", e),
        }
    }

    fn load_recording(&mut self) {
        let path = "physics_recording.json";
        match std::fs::read_to_string(path) {
            Ok(json) => {
                if self.recorder.import_json(&json).is_ok() {
                    println!("Loaded recording from {} ({} frames)", path, self.recorder.frame_count());
                    self.timeline.set_visible(true);
                    self.recorder.scrub(0.0);
                } else {
                    eprintln!("Failed to parse recording");
                }
            }
            Err(_) => eprintln!("No recording file found at {}", path),
        }
    }
}

impl ApplicationHandler for PhysicsRecorderApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Physics Recorder Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(900, 700));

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

        let (lw, lh) = self.compositor.logical_size();
        self.init_boxes(lw, lh);
        self.timeline.update_layout(lw, lh);

        self.window = Some(window);
        self.gpu = Some(gpu);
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
                let scale = self.compositor.scale_factor();
                self.mouse_pos = (position.x as f32 / scale, position.y as f32 / scale);

                if self.mouse_down && self.timeline.is_dragging() {
                    self.timeline.handle_mouse_move(self.mouse_pos.0, self.mouse_pos.1, &mut self.recorder);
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
            WindowEvent::Resized(size) => {
                if let Some(ref mut gpu) = self.gpu {
                    gpu.resize(size.width, size.height);
                    self.compositor.resize(&gpu.device, size.width, size.height);
                    let (lw, lh) = self.compositor.logical_size();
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
                            if let Some(gpu) = &mut self.gpu {
                                let (w, h) = gpu.size();
                                gpu.resize(w, h);
                            }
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
}

fn main() {
    env_logger::init();

    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = PhysicsRecorderApp::new();
    event_loop.run_app(&mut app).unwrap();
}
