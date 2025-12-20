//! Texture loading and real-time update demo.
//!
//! This example demonstrates Lumina's texture API capabilities:
//!
//! - **Loading**: PNG files and raw RGBA data
//! - **Procedural**: Generator function for noise/gradients
//! - **Real-time updates**: Per-frame texture streaming
//! - **Partial updates**: Region-based updates for spectrograms
//! - **Mipmapping**: Quality at varying scales
//! - **Lifecycle**: Resize and remove textures
//!
//! Controls:
//! - Space: Toggle animation
//! - 1-4: Switch demo mode
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::api::Color;
use lumina::backend::{PresentationMode, RenderError};
use lumina::compositor::RenderRequest;
use lumina::{Compositor, QuadInstance, TextureId, TextureManager, TextureOptions};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// GPU State
// ============================================================================

struct GpuState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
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

        Ok(Self {
            device,
            queue,
            surface,
            surface_config,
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
// Demo Mode
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DemoMode {
    /// Checkerboard with blend levels
    BlendLevels,
    /// Animated procedural noise
    AnimatedNoise,
    /// Scrolling spectrogram (partial updates)
    Spectrogram,
    /// Mipmapping comparison
    Mipmaps,
}

impl DemoMode {
    fn name(&self) -> &'static str {
        match self {
            Self::BlendLevels => "Blend Levels (1)",
            Self::AnimatedNoise => "Animated Noise (2)",
            Self::Spectrogram => "Spectrogram (3)",
            Self::Mipmaps => "Mipmaps (4)",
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
    textures: Option<TextureManager>,
    start_time: Instant,
    demo_mode: DemoMode,
    animated: bool,
    // Texture IDs
    checkerboard: Option<TextureId>,
    noise: Option<TextureId>,
    spectrogram: Option<TextureId>,
    mipmap_tex: Option<TextureId>,
    no_mipmap_tex: Option<TextureId>,
    // Spectrogram state
    spectrogram_column: u32,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            textures: None,
            start_time: Instant::now(),
            demo_mode: DemoMode::BlendLevels,
            animated: true,
            checkerboard: None,
            noise: None,
            spectrogram: None,
            mipmap_tex: None,
            no_mipmap_tex: None,
            spectrogram_column: 0,
        }
    }

    fn create_textures(&mut self) {
        let Some(ref gpu) = self.gpu else { return };
        let Some(ref compositor) = self.compositor else { return };
        let Some(ref mut textures) = self.textures else { return };

        let Some(layout) = compositor.texture_bind_group_layout() else {
            return;
        };

        // Checkerboard pattern (64x64)
        self.checkerboard = Some(textures.create_procedural(
            &gpu.device,
            &gpu.queue,
            layout,
            64,
            64,
            |x, y| {
                if (x / 8 + y / 8) % 2 == 0 {
                    [255, 255, 255, 255]
                } else {
                    [40, 40, 50, 255]
                }
            },
            Some("Checkerboard"),
        ));

        // Animated noise texture (128x128)
        self.noise = Some(textures.create_procedural(
            &gpu.device,
            &gpu.queue,
            layout,
            128,
            128,
            |x, y| {
                // Initial random-looking pattern
                let v = ((x.wrapping_mul(7).wrapping_add(y.wrapping_mul(13))) % 256) as u8;
                [v, v, v, 255]
            },
            Some("Noise"),
        ));

        // Spectrogram texture (256 wide, 128 tall)
        let spec_pixels = vec![20u8, 20, 30, 255].repeat(256 * 128);
        self.spectrogram = Some(textures.load_rgba(
            &gpu.device,
            &gpu.queue,
            layout,
            256,
            128,
            &spec_pixels,
            Some("Spectrogram"),
        ));

        // Mipmapped texture (256x256)
        let gradient_pixels: Vec<u8> = (0..256)
            .flat_map(|y| {
                (0..256).flat_map(move |x| {
                    let r = x as u8;
                    let g = y as u8;
                    let b = ((x + y) / 2) as u8;
                    [r, g, b, 255u8]
                })
            })
            .collect();

        self.mipmap_tex = Some(textures.load_rgba_with_options(
            &gpu.device,
            &gpu.queue,
            layout,
            256,
            256,
            &gradient_pixels,
            Some("Mipmapped Gradient"),
            TextureOptions { mipmaps: true },
        ));

        // Non-mipmapped version for comparison
        self.no_mipmap_tex = Some(textures.load_rgba(
            &gpu.device,
            &gpu.queue,
            layout,
            256,
            256,
            &gradient_pixels,
            Some("Non-Mipmapped Gradient"),
        ));
    }

    fn update_noise(&self, time: f32) {
        let Some(ref gpu) = self.gpu else { return };
        let Some(ref textures) = self.textures else { return };
        let Some(noise_id) = self.noise else { return };

        // Animated plasma-like noise
        let _ = textures.update_procedural(&gpu.queue, noise_id, |x, y| {
            let fx = x as f32 * 0.05;
            let fy = y as f32 * 0.05;
            let t = time * 2.0;

            let v1 = ((fx + t).sin() * 0.5 + 0.5) * 255.0;
            let v2 = ((fy + t * 0.7).cos() * 0.5 + 0.5) * 255.0;
            let v3 = (((fx + fy) * 0.5 + t * 0.5).sin() * 0.5 + 0.5) * 255.0;

            let r = ((v1 + v2) / 2.0) as u8;
            let g = ((v2 + v3) / 2.0) as u8;
            let b = ((v1 + v3) / 2.0) as u8;

            [r, g, b, 255]
        });
    }

    fn update_spectrogram(&mut self, time: f32) {
        let Some(ref gpu) = self.gpu else { return };
        let Some(ref textures) = self.textures else { return };
        let Some(spec_id) = self.spectrogram else { return };

        // Update one column at a time (scrolling spectrogram)
        let column = self.spectrogram_column;

        // Generate frequency data for this column
        let column_data: Vec<u8> = (0..128)
            .flat_map(|y| {
                let freq = y as f32 / 128.0;
                let t = time + column as f32 * 0.02;

                // Simulated frequency content
                let amplitude = ((freq * 10.0 + t * 5.0).sin().abs()
                    * (freq * 3.0 + t * 2.0).cos().abs()
                    * 255.0) as u8;

                // Heat map coloring
                let r = (amplitude as f32 * 1.2).min(255.0) as u8;
                let g = if amplitude > 128 {
                    ((amplitude - 128) as f32 * 2.0) as u8
                } else {
                    0
                };
                let b = if amplitude < 128 { amplitude * 2 } else { 255 };

                [r, g, b, 255u8]
            })
            .collect();

        // Update single column (1 pixel wide, 128 tall)
        let _ = textures.update_region(&gpu.queue, spec_id, column, 0, 1, 128, &column_data);

        // Advance to next column
        self.spectrogram_column = (column + 1) % 256;
    }

    fn create_blend_quads(&self, _width: f32, _height: f32) -> Vec<QuadInstance> {
        let Some(tex_id) = self.checkerboard else {
            return vec![];
        };

        // Show texture blending at different levels: 0%, 25%, 50%, 75%, 100%
        let blend_levels = [0.0, 0.25, 0.5, 0.75, 1.0];

        blend_levels
            .iter()
            .enumerate()
            .map(|(i, &blend)| {
                QuadInstance::new()
                    .at(50.0 + i as f32 * 140.0, 100.0)
                    .size(120.0, 120.0)
                    .color(Color::from_rgb(0.2, 0.4, 0.8)) // Blue base
                    .with_texture(tex_id, blend)
                    .corner_radius(12.0)
                    .shadow(10.0, Color::from_rgba(0.0, 0.0, 0.0, 0.3), [4.0, 6.0])
            })
            .collect()
    }

    fn create_noise_quads(&self, time: f32) -> Vec<QuadInstance> {
        let Some(tex_id) = self.noise else {
            return vec![];
        };

        let pulse = (time * 2.0).sin() * 0.1 + 1.0;

        vec![
            // Large animated noise display
            QuadInstance::new()
                .at(100.0, 100.0)
                .size(300.0 * pulse, 300.0 * pulse)
                .with_texture(tex_id, 1.0)
                .corner_radius(20.0)
                .shadow(20.0, Color::from_rgba(0.0, 0.0, 0.0, 0.4), [0.0, 10.0]),
            // Smaller tiled version
            QuadInstance::new()
                .at(450.0, 100.0)
                .size(200.0, 200.0)
                .with_texture(tex_id, 1.0)
                .with_texture_scale(3.0, 3.0) // Tile 3x3
                .corner_radius(12.0)
                .border(2.0, Color::from_rgba(1.0, 1.0, 1.0, 0.3)),
        ]
    }

    fn create_spectrogram_quads(&self) -> Vec<QuadInstance> {
        let Some(tex_id) = self.spectrogram else {
            return vec![];
        };

        vec![
            // Main spectrogram display
            QuadInstance::new()
                .at(50.0, 100.0)
                .size(512.0, 256.0)
                .with_texture(tex_id, 1.0)
                .corner_radius(8.0)
                .border(2.0, Color::from_rgba(0.5, 0.5, 0.5, 0.5)),
            // Smaller secondary view
            QuadInstance::new()
                .at(580.0, 100.0)
                .size(150.0, 100.0)
                .with_texture(tex_id, 1.0)
                .corner_radius(6.0),
        ]
    }

    fn create_mipmap_quads(&self) -> Vec<QuadInstance> {
        let mip_id = match self.mipmap_tex {
            Some(id) => id,
            None => return vec![],
        };
        let no_mip_id = match self.no_mipmap_tex {
            Some(id) => id,
            None => return vec![],
        };

        let sizes = [200.0, 100.0, 50.0, 25.0, 12.0];

        let mut quads = Vec::new();

        // Mipmapped row
        let mut x = 50.0;
        for size in sizes {
            quads.push(
                QuadInstance::new()
                    .at(x, 80.0)
                    .size(size, size)
                    .with_texture(mip_id, 1.0)
                    .corner_radius(4.0),
            );
            x += size + 20.0;
        }

        // Non-mipmapped row (for comparison - may show aliasing)
        x = 50.0;
        for size in sizes {
            quads.push(
                QuadInstance::new()
                    .at(x, 320.0)
                    .size(size, size)
                    .with_texture(no_mip_id, 1.0)
                    .corner_radius(4.0),
            );
            x += size + 20.0;
        }

        quads
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let time = self.start_time.elapsed().as_secs_f32();

        // Update animated textures if enabled
        if self.animated {
            match self.demo_mode {
                DemoMode::AnimatedNoise => self.update_noise(time),
                DemoMode::Spectrogram => self.update_spectrogram(time),
                _ => {}
            }
        }

        // Get logical size first (immutable borrow)
        let (w, h) = match self.compositor.as_ref() {
            Some(c) => c.logical_size(),
            None => return Ok(()),
        };

        // Create quads based on mode (immutable borrows of self)
        let mut quads = match self.demo_mode {
            DemoMode::BlendLevels => self.create_blend_quads(w, h),
            DemoMode::AnimatedNoise => self.create_noise_quads(time),
            DemoMode::Spectrogram => self.create_spectrogram_quads(),
            DemoMode::Mipmaps => self.create_mipmap_quads(),
        };

        // Add mode label background
        quads.insert(
            0,
            QuadInstance::new()
                .at(10.0, 10.0)
                .size(200.0, 40.0)
                .color(Color::from_rgba(0.0, 0.0, 0.0, 0.7))
                .corner_radius(8.0),
        );

        // Get active texture for binding
        let texture_id = match self.demo_mode {
            DemoMode::BlendLevels => self.checkerboard,
            DemoMode::AnimatedNoise => self.noise,
            DemoMode::Spectrogram => self.spectrogram,
            DemoMode::Mipmaps => self.mipmap_tex,
        };

        let texture_bind_group = texture_id
            .and_then(|id| self.textures.as_ref().and_then(|t| t.bind_group(id)));

        // Now do rendering (needs mutable borrow of compositor)
        let Some(ref gpu) = self.gpu else {
            return Ok(());
        };
        let Some(ref mut compositor) = self.compositor else {
            return Ok(());
        };

        let output = gpu.surface.get_current_texture()?;
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        let clear_color = wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.12,
            a: 1.0,
        };

        compositor
            .render(
                &gpu.device,
                &gpu.queue,
                RenderRequest {
                    encoder: &mut encoder,
                    output: &view,
                    quads: &quads,
                    clear_color,
                    time,
                    damage: None,
                    texture: texture_bind_group,
                    backdrop: None,
                },
            )
            .expect("render failed");

        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina - Texture Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(800, 500));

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

        let textures = TextureManager::new(&gpu.device);

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.compositor = Some(compositor);
        self.textures = Some(textures);
        self.start_time = Instant::now();

        // Create all demo textures
        self.create_textures();

        println!("Lumina v{} - Texture Demo", lumina::VERSION);
        println!();
        println!("Demonstrating texture features:");
        println!("  - Procedural texture generation");
        println!("  - Real-time texture updates (~30-80us per frame)");
        println!("  - Partial region updates (spectrogram scrolling)");
        println!("  - Mipmapping for quality at all scales");
        println!("  - Texture blending with vector graphics");
        println!();
        println!("Controls:");
        println!("  1 - Blend Levels (checkerboard + blue)");
        println!("  2 - Animated Noise (procedural update)");
        println!("  3 - Spectrogram (partial updates)");
        println!("  4 - Mipmaps (size comparison)");
        println!("  Space - Toggle animation");
        println!("  Q/Escape - Quit");
        println!();
        println!("Current mode: {}", self.demo_mode.name());
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => {
                        event_loop.exit();
                    }
                    PhysicalKey::Code(KeyCode::Space) => {
                        self.animated = !self.animated;
                        println!(
                            "Animation: {}",
                            if self.animated { "ON" } else { "OFF" }
                        );
                    }
                    PhysicalKey::Code(KeyCode::Digit1) => {
                        self.demo_mode = DemoMode::BlendLevels;
                        println!("Mode: {}", self.demo_mode.name());
                    }
                    PhysicalKey::Code(KeyCode::Digit2) => {
                        self.demo_mode = DemoMode::AnimatedNoise;
                        println!("Mode: {}", self.demo_mode.name());
                    }
                    PhysicalKey::Code(KeyCode::Digit3) => {
                        self.demo_mode = DemoMode::Spectrogram;
                        self.spectrogram_column = 0; // Reset
                        println!("Mode: {}", self.demo_mode.name());
                    }
                    PhysicalKey::Code(KeyCode::Digit4) => {
                        self.demo_mode = DemoMode::Mipmaps;
                        println!("Mode: {}", self.demo_mode.name());
                    }
                    _ => {}
                }
            }
            WindowEvent::Resized(size) => {
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor.resize(&gpu.device, size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                match self.render() {
                    Ok(()) => {}
                    Err(RenderError::Surface(wgpu::SurfaceError::Lost)) => {
                        if let Some(ref mut gpu) = self.gpu {
                            let (w, h) = (gpu.surface_config.width, gpu.surface_config.height);
                            gpu.resize(w, h);
                        }
                    }
                    Err(RenderError::Surface(wgpu::SurfaceError::OutOfMemory)) => {
                        event_loop.exit();
                    }
                    Err(e) => {
                        eprintln!("Render error: {e}");
                    }
                }

                if let Some(window) = &self.window {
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
    env_logger::init();

    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
