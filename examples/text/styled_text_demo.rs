//! Styled text rendering demonstration.
//!
//! This example demonstrates Lumina's stylized text capabilities:
//! - Text outlines/strokes
//! - Drop shadows
//! - Italic transforms
//! - Linear gradients on backgrounds
//! - SDF text (resolution-independent, sharp at any scale)
//!
//! Controls:
//! - Q/Escape: Quit
//!
//! Run with SDF text:
//! ```
//! cargo run --example styled_text_demo --features text-sdf
//! ```

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::buffers::StyledTextInstance;
use lumina::backend::pipelines::{StyledTextPipeline, TextUniforms};
use lumina::backend::{PresentationMode, RenderError};
use lumina::compositor::{Compositor, RenderRequest};
use lumina::text::{GlyphAtlas, TextRenderer, TextStyle, TextTransform};
use lumina::{Color, Quad};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// SDF text imports (feature-gated)
#[cfg(feature = "text-sdf")]
use lumina::backend::buffers::SdfTextInstance;
#[cfg(feature = "text-sdf")]
use lumina::backend::pipelines::{SdfTextPipeline, SdfTextUniforms};
#[cfg(feature = "text-sdf")]
use lumina::text::{SdfAtlas, SdfGenerator};

/// GPU state for rendering.
struct GpuState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    styled_text_pipeline: StyledTextPipeline,
    styled_text_buffer: wgpu::Buffer,
    // SDF text pipeline (feature-gated)
    #[cfg(feature = "text-sdf")]
    sdf_text_pipeline: SdfTextPipeline,
    #[cfg(feature = "text-sdf")]
    sdf_text_buffer: wgpu::Buffer,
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

        let styled_text_pipeline = StyledTextPipeline::new(&device, &queue, surface_format);

        let styled_text_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Styled Text Buffer"),
            size: (4096 * std::mem::size_of::<StyledTextInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // SDF text pipeline and buffer (feature-gated)
        #[cfg(feature = "text-sdf")]
        let sdf_text_pipeline = SdfTextPipeline::new(&device, &queue, surface_format);

        #[cfg(feature = "text-sdf")]
        let sdf_text_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("SDF Text Instance Buffer"),
            size: (2048 * std::mem::size_of::<SdfTextInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            device,
            queue,
            surface,
            surface_config,
            styled_text_pipeline,
            styled_text_buffer,
            #[cfg(feature = "text-sdf")]
            sdf_text_pipeline,
            #[cfg(feature = "text-sdf")]
            sdf_text_buffer,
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
    compositor: Option<Compositor>,
    text_renderer: TextRenderer,
    glyph_atlas: Option<GlyphAtlas>,
    atlas_bind_group: Option<wgpu::BindGroup>,
    start_time: Instant,
    // SDF text state (feature-gated)
    #[cfg(feature = "text-sdf")]
    sdf_atlas: Option<SdfAtlas>,
    #[cfg(feature = "text-sdf")]
    sdf_generator: Option<SdfGenerator>,
    #[cfg(feature = "text-sdf")]
    sdf_atlas_bind_group: Option<wgpu::BindGroup>,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            text_renderer: TextRenderer::new(),
            glyph_atlas: None,
            atlas_bind_group: None,
            start_time: Instant::now(),
            #[cfg(feature = "text-sdf")]
            sdf_atlas: None,
            #[cfg(feature = "text-sdf")]
            sdf_generator: None,
            #[cfg(feature = "text-sdf")]
            sdf_atlas_bind_group: None,
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        if self.gpu.is_none() || self.glyph_atlas.is_none() || self.compositor.is_none() {
            return Ok(());
        }

        let (width, height) = self.compositor.as_ref().unwrap().logical_size();
        let time = self.start_time.elapsed().as_secs_f32();

        // Create background panels with gradients
        let bg_instances = vec![
            // Main background with gradient
            Quad::new()
                .at(40.0, 40.0)
                .size(width - 80.0, height - 80.0)
                .gradient(
                    Color::new(0.1, 0.1, 0.2, 1.0),
                    Color::new(0.2, 0.15, 0.25, 1.0),
                )
                .gradient_angle_degrees(std::f32::consts::FRAC_PI_2) // Top to bottom
                .corner_radius(16.0)
                .border(2.0, Color::new(0.3, 0.3, 0.4, 1.0))
                .shadow(20.0, Color::new(0.0, 0.0, 0.0, 0.5), [4.0, 4.0]),
            // Accent bar with horizontal gradient
            Quad::new()
                .at(60.0, 60.0)
                .size(width - 120.0, 6.0)
                .gradient(
                    Color::new(0.4, 0.6, 1.0, 1.0),
                    Color::new(1.0, 0.4, 0.6, 1.0),
                )
                .gradient_angle_degrees(0.0) // Left to right
                .corner_radius(3.0),
            // SDF section divider (if SDF enabled)
            #[cfg(feature = "text-sdf")]
            Quad::new()
                .at(width / 2.0 - 1.0, 80.0)
                .size(2.0, height - 180.0)
                .color(Color::new(0.3, 0.3, 0.4, 0.5)),
            // Animated accent with diagonal gradient
            Quad::new()
                .at(60.0, height - 100.0)
                .size(200.0, 40.0)
                .gradient(
                    Color::new(0.2, 0.8, 0.4, 0.8),
                    Color::new(0.8, 0.4, 0.2, 0.8),
                )
                .gradient_angle_degrees(time * 0.5) // Rotating gradient
                .corner_radius(8.0)
                .skew(-0.15),
        ];

        // Prepare SDF text instances first (before other gpu borrows)
        #[cfg(feature = "text-sdf")]
        let sdf_text_instances = self.prepare_sdf_text(time, width);

        // Now get gpu reference for the rest of the rendering
        let gpu = self.gpu.as_ref().unwrap();

        // Create styled text (raster)
        let mut all_styled_text = Vec::new();

        // Section header
        #[cfg(feature = "text-sdf")]
        let raster_label = "RASTER TEXT";
        #[cfg(not(feature = "text-sdf"))]
        let raster_label = "STYLED TEXT";

        // Title with outline and shadow
        let title_style = TextStyle::new()
            .fill([1.0, 1.0, 1.0, 1.0])
            .outline([0.1, 0.1, 0.3, 1.0], 2.0)
            .shadow([0.0, 0.0, 0.0, 0.6], [3.0, 3.0])
            .italic(-0.15);

        let title_buffer = self.text_renderer.create_buffer(raster_label, 32.0, 40.0);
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

        let subtitle_buffer = self
            .text_renderer
            .create_buffer("Outlines & Shadows", 20.0, 28.0);
        let subtitle_instances = self.text_renderer.prepare_buffer_styled(
            &subtitle_buffer,
            self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, 140.0],
            subtitle_style,
        );
        all_styled_text.extend(subtitle_instances);

        // Example: Text with heavy shadow
        let shadow_style = TextStyle::new()
            .fill([1.0, 0.9, 0.7, 1.0])
            .shadow_blur([0.0, 0.0, 0.0, 0.8], [4.0, 4.0], 2.0);

        let shadow_buffer = self
            .text_renderer
            .create_buffer("Heavy Shadow", 24.0, 32.0);
        let shadow_instances = self.text_renderer.prepare_buffer_styled(
            &shadow_buffer,
            self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, 190.0],
            shadow_style,
        );
        all_styled_text.extend(shadow_instances);

        // Example: Bold outline text
        let outline_style = TextStyle::new()
            .fill([0.2, 0.2, 0.3, 1.0])
            .outline([1.0, 0.8, 0.2, 1.0], 2.5);

        let outline_buffer = self.text_renderer.create_buffer("BOLD OUTLINE", 26.0, 34.0);
        let outline_instances = self.text_renderer.prepare_buffer_styled(
            &outline_buffer,
            self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, 240.0],
            outline_style,
        );
        all_styled_text.extend(outline_instances);

        // Example: Rotated text
        let rotated_style = TextStyle::new()
            .fill([0.7, 0.9, 1.0, 1.0])
            .outline([0.3, 0.5, 0.7, 0.6], 1.0)
            .transform(TextTransform::rotated(-0.1));

        let rotated_buffer = self
            .text_renderer
            .create_buffer("Slightly Rotated", 18.0, 24.0);
        let rotated_instances = self.text_renderer.prepare_buffer_styled(
            &rotated_buffer,
            self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, 300.0],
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

        let animated_buffer = self
            .text_renderer
            .create_buffer("Animated Style", 28.0, 36.0);
        let animated_instances = self.text_renderer.prepare_buffer_styled(
            &animated_buffer,
            self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [80.0, 360.0],
            animated_style,
        );
        all_styled_text.extend(animated_instances);

        // Stats
        let atlas = self.glyph_atlas.as_ref().unwrap();
        let stats_style = TextStyle::new().fill([0.5, 0.5, 0.6, 1.0]);

        #[cfg(feature = "text-sdf")]
        let stats_text = {
            let sdf_glyphs = self.sdf_atlas.as_ref().map(|a| a.glyph_count()).unwrap_or(0);
            format!(
                "Raster: {} | SDF: {} | {:.1}s",
                atlas.glyph_count(),
                sdf_glyphs,
                time
            )
        };
        #[cfg(not(feature = "text-sdf"))]
        let stats_text = format!("Glyphs: {} | Time: {:.1}s", atlas.glyph_count(), time);

        let stats_buffer = self.text_renderer.create_buffer(&stats_text, 14.0, 20.0);
        let stats_instances = self.text_renderer.prepare_buffer_styled(
            &stats_buffer,
            self.glyph_atlas.as_mut().unwrap(),
            &gpu.queue,
            [width - 280.0, height - 80.0],
            stats_style,
        );
        all_styled_text.extend(stats_instances);

        // Get surface texture
        let output = gpu.surface.get_current_texture()?;
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder =
            gpu.device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("Render Encoder"),
                });

        // Render background panels
        self.compositor
            .as_mut()
            .unwrap()
            .render(
                &gpu.device,
                &gpu.queue,
                RenderRequest {
                    encoder: &mut encoder,
                    output: &view,
                    quads: &bg_instances,
                    clear_color: wgpu::Color {
                        r: 0.05,
                        g: 0.05,
                        b: 0.08,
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

        // Render styled text (raster)
        self.render_styled_text(&mut encoder, &gpu.queue, &view, &all_styled_text);

        // Render SDF text (feature-gated)
        #[cfg(feature = "text-sdf")]
        self.render_sdf_text(&mut encoder, &gpu.queue, &view, &sdf_text_instances);

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        Ok(())
    }

    #[cfg(feature = "text-sdf")]
    fn prepare_sdf_text(&mut self, time: f32, width: f32) -> Vec<SdfTextInstance> {
        let Some(ref gpu) = self.gpu else {
            return Vec::new();
        };
        let Some(ref mut sdf_atlas) = self.sdf_atlas else {
            return Vec::new();
        };
        let Some(ref sdf_generator) = self.sdf_generator else {
            return Vec::new();
        };

        let mut instances = Vec::new();
        let x_offset = width / 2.0 + 40.0;

        // SDF section title
        let title_style = TextStyle::new()
            .fill([1.0, 1.0, 1.0, 1.0])
            .outline([0.2, 0.4, 0.8, 1.0], 0.08)
            .shadow([0.0, 0.0, 0.0, 0.6], [2.0, 2.0]);

        let title_buffer = self.text_renderer.create_buffer("SDF TEXT", 24.0, 28.0);
        let title_instances = self.text_renderer.prepare_buffer_sdf_styled(
            &title_buffer,
            sdf_atlas,
            sdf_generator,
            &gpu.queue,
            [x_offset, 90.0],
            title_style,
            32.0, // Render at different size than layout
        );
        instances.extend(title_instances);

        // Subtitle
        let subtitle_buffer = self
            .text_renderer
            .create_buffer("Resolution Independent", 16.0, 20.0);
        let subtitle_instances = self.text_renderer.prepare_buffer_sdf(
            &subtitle_buffer,
            sdf_atlas,
            sdf_generator,
            &gpu.queue,
            [x_offset, 140.0],
            [0.7, 0.8, 1.0, 1.0],
            20.0,
        );
        instances.extend(subtitle_instances);

        // Animated scaling text - demonstrates resolution independence
        let scale = 1.0 + (time * 1.5).sin() * 0.3; // 0.7 to 1.3
        let base_size = 28.0;
        let animated_size = base_size * scale;

        let scale_style = TextStyle::new()
            .fill([1.0, 0.9, 0.5, 1.0])
            .outline([0.0, 0.0, 0.0, 0.8], 0.06);

        let scale_buffer = self
            .text_renderer
            .create_buffer("Smooth Scaling", 20.0, 24.0);
        let scale_instances = self.text_renderer.prepare_buffer_sdf_styled(
            &scale_buffer,
            sdf_atlas,
            sdf_generator,
            &gpu.queue,
            [x_offset, 190.0],
            scale_style,
            animated_size,
        );
        instances.extend(scale_instances);

        // Multiple sizes from same glyph cache
        let sizes = [16.0, 24.0, 36.0, 48.0];
        let mut y = 250.0;
        for (i, &size) in sizes.iter().enumerate() {
            let color = hsv_to_rgb(i as f32 * 0.15, 0.7, 1.0);
            let buffer = self.text_renderer.create_buffer("Abc", 16.0, 20.0);
            let text_instances = self.text_renderer.prepare_buffer_sdf(
                &buffer,
                sdf_atlas,
                sdf_generator,
                &gpu.queue,
                [x_offset + i as f32 * 80.0, y],
                [color.0, color.1, color.2, 1.0],
                size,
            );
            instances.extend(text_instances);
        }
        y += 60.0;

        // Outline demonstration
        let outline_style = TextStyle::new()
            .fill([0.1, 0.1, 0.2, 1.0])
            .outline([1.0, 0.6, 0.2, 1.0], 0.1);

        let outline_buffer = self
            .text_renderer
            .create_buffer("SDF Outline", 20.0, 24.0);
        let outline_instances = self.text_renderer.prepare_buffer_sdf_styled(
            &outline_buffer,
            sdf_atlas,
            sdf_generator,
            &gpu.queue,
            [x_offset, y],
            outline_style,
            32.0,
        );
        instances.extend(outline_instances);
        y += 50.0;

        // Shadow demonstration
        let shadow_style = TextStyle::new()
            .fill([1.0, 1.0, 1.0, 1.0])
            .shadow([0.0, 0.0, 0.0, 0.7], [3.0, 3.0]);

        let shadow_buffer = self.text_renderer.create_buffer("SDF Shadow", 20.0, 24.0);
        let shadow_instances = self.text_renderer.prepare_buffer_sdf_styled(
            &shadow_buffer,
            sdf_atlas,
            sdf_generator,
            &gpu.queue,
            [x_offset, y],
            shadow_style,
            32.0,
        );
        instances.extend(shadow_instances);

        instances
    }

    fn render_styled_text(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        instances: &[StyledTextInstance],
    ) {
        let Some(ref gpu) = self.gpu else {
            return;
        };
        let Some(ref atlas_bind_group) = self.atlas_bind_group else {
            return;
        };

        if instances.is_empty() {
            return;
        }

        // Scale instances for HiDPI
        let scale = self
            .compositor
            .as_ref()
            .map(|c| c.scale_factor())
            .unwrap_or(1.0);
        let scaled: Vec<StyledTextInstance> = instances.iter().map(|i| i.scaled(scale)).collect();

        // Upload instances
        queue.write_buffer(&gpu.styled_text_buffer, 0, bytemuck::cast_slice(&scaled));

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

    #[cfg(feature = "text-sdf")]
    fn render_sdf_text(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        instances: &[SdfTextInstance],
    ) {
        let Some(ref gpu) = self.gpu else {
            return;
        };
        let Some(ref sdf_atlas) = self.sdf_atlas else {
            return;
        };
        let Some(ref sdf_atlas_bind_group) = self.sdf_atlas_bind_group else {
            return;
        };

        if instances.is_empty() {
            return;
        }

        // Scale instances for HiDPI
        let scale = self
            .compositor
            .as_ref()
            .map(|c| c.scale_factor())
            .unwrap_or(1.0);
        let scaled: Vec<SdfTextInstance> = instances.iter().map(|i| i.scaled(scale)).collect();

        // Upload instances
        queue.write_buffer(&gpu.sdf_text_buffer, 0, bytemuck::cast_slice(&scaled));

        // Update uniforms
        let (phys_w, phys_h) = gpu.size();
        let uniforms = SdfTextUniforms::new(
            [phys_w as f32, phys_h as f32],
            [sdf_atlas.size() as f32, sdf_atlas.size() as f32],
            4.0,
        );
        gpu.sdf_text_pipeline.update_uniforms(queue, &uniforms);

        // Render pass
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("SDF Text Pass"),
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

        render_pass.set_pipeline(gpu.sdf_text_pipeline.pipeline());
        render_pass.set_bind_group(0, gpu.sdf_text_pipeline.uniform_bind_group(), &[]);
        render_pass.set_bind_group(1, sdf_atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, gpu.sdf_text_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, gpu.sdf_text_buffer.slice(..));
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
            .with_inner_size(winit::dpi::LogicalSize::new(1000, 600));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        self.compositor = Some(
            Compositor::new(
                &gpu.device,
                &gpu.queue,
                size.width,
                size.height,
                gpu.surface_config.format,
                scale_factor,
            )
            .expect("Failed to create compositor"),
        );
        self.text_renderer.set_scale_factor(scale_factor);

        // Create glyph atlas and bind group
        let atlas = GlyphAtlas::with_default_size(&gpu.device);
        let atlas_bind_group = gpu
            .styled_text_pipeline
            .create_atlas_bind_group(&gpu.device, atlas.texture_view());

        self.glyph_atlas = Some(atlas);
        self.atlas_bind_group = Some(atlas_bind_group);

        // Create SDF atlas and generator (feature-gated)
        #[cfg(feature = "text-sdf")]
        {
            let sdf_atlas = SdfAtlas::with_default_size(&gpu.device);
            let sdf_atlas_bind_group = gpu
                .sdf_text_pipeline
                .create_atlas_bind_group(&gpu.device, sdf_atlas.texture_view());

            self.sdf_atlas = Some(sdf_atlas);
            self.sdf_generator = Some(SdfGenerator::new());
            self.sdf_atlas_bind_group = Some(sdf_atlas_bind_group);
        }

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.start_time = Instant::now();

        println!("Lumina Styled Text Demo");
        #[cfg(feature = "text-sdf")]
        println!("Features: Raster Text (left) | SDF Text (right)");
        #[cfg(not(feature = "text-sdf"))]
        println!("Features: Outlines, Shadows, Transforms, Gradients");
        #[cfg(not(feature = "text-sdf"))]
        println!("Run with --features text-sdf for SDF text comparison");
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
                    if let Some(ref mut compositor) = self.compositor {
                        compositor.resize(&gpu.device, size.width, size.height);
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
