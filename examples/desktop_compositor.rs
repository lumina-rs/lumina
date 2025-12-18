//! Desktop compositor example demonstrating occlusion culling.
//!
//! This example simulates a desktop compositor with:
//! - Wallpaper layer (z=0)
//! - Application windows (z=10-20)
//! - Glass dock panel (z=100)
//!
//! It demonstrates Lumina's P6 occlusion culling optimization:
//! - When a fullscreen window covers the wallpaper, wallpaper rendering is skipped
//! - Performance metrics show the render cost reduction
//!
//! Controls:
//! - Space: Toggle fullscreen window
//! - D: Toggle dock visibility
//! - O: Toggle occlusion culling (to see performance difference)
//! - Q/Escape: Quit

use std::error::Error;
use std::sync::Arc;
use std::time::Instant;

use lumina::backend::pipelines::SdfPipeline;
use lumina::compositor::{BackdropRegion, OpaqueRegion};
use lumina::layout::Rect;
use lumina::{Color, Compositor, QuadInstance};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// Layer System
// ============================================================================

/// Z-index constants for layer ordering
mod z_order {
    pub const WALLPAPER: i32 = 0;
    pub const WINDOW_BASE: i32 = 10;
    pub const DOCK: i32 = 100;
}

/// A renderable layer in the desktop
struct Layer {
    /// Layer bounds in logical pixels
    bounds: Rect,
    /// Z-index for occlusion testing
    z_index: i32,
    /// Whether this layer is opaque (blocks layers behind)
    opaque: bool,
    /// Whether this layer needs backdrop blur
    has_backdrop: bool,
    /// The quad to render
    quad: QuadInstance,
}

impl Layer {
    fn new_opaque(x: f32, y: f32, w: f32, h: f32, z: i32, color: Color) -> Self {
        Self {
            bounds: Rect::new(x, y, w, h),
            z_index: z,
            opaque: true,
            has_backdrop: false,
            quad: QuadInstance::new()
                .at(x, y)
                .size(w, h)
                .color(color)
                .corner_radius(0.0),
        }
    }

    fn new_glass(x: f32, y: f32, w: f32, h: f32, z: i32) -> Self {
        Self {
            bounds: Rect::new(x, y, w, h),
            z_index: z,
            opaque: false, // Glass is not opaque
            has_backdrop: true,
            quad: QuadInstance::new()
                .at(x, y)
                .size(w, h)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.15))
                .corner_radius(16.0),
        }
    }
}

// ============================================================================
// Desktop State
// ============================================================================

struct DesktopState {
    /// Wallpaper layer
    wallpaper: Layer,
    /// Application windows
    windows: Vec<Layer>,
    /// Dock panel (glass)
    dock: Layer,
    /// Whether fullscreen mode is active
    fullscreen: bool,
    /// Whether dock is visible
    dock_visible: bool,
    /// Whether occlusion culling is enabled
    culling_enabled: bool,
    /// Frame counter
    frame_count: u64,
    /// Layers rendered this frame
    layers_rendered: usize,
    /// Layers culled this frame
    layers_culled: usize,
}

impl DesktopState {
    fn new(width: f32, height: f32) -> Self {
        // Create wallpaper - gradient blue
        let wallpaper = Layer::new_opaque(
            0.0,
            0.0,
            width,
            height,
            z_order::WALLPAPER,
            Color::from_rgb(0.1, 0.2, 0.4),
        );

        // Create some windows
        let windows = vec![
            // Terminal window
            Layer::new_opaque(
                50.0,
                50.0,
                400.0,
                300.0,
                z_order::WINDOW_BASE,
                Color::from_rgb(0.15, 0.15, 0.15),
            ),
            // Browser window
            Layer::new_opaque(
                200.0,
                100.0,
                500.0,
                400.0,
                z_order::WINDOW_BASE + 1,
                Color::from_rgb(0.95, 0.95, 0.95),
            ),
        ];

        // Create glass dock at bottom
        let dock_height = 70.0;
        let dock_width = 600.0;
        let dock = Layer::new_glass(
            (width - dock_width) / 2.0,
            height - dock_height - 10.0,
            dock_width,
            dock_height,
            z_order::DOCK,
        );

        Self {
            wallpaper,
            windows,
            dock,
            fullscreen: false,
            dock_visible: false, // Start hidden to test basic rendering first
            culling_enabled: false, // Start disabled for debugging
            frame_count: 0,
            layers_rendered: 0,
            layers_culled: 0,
        }
    }

    fn toggle_fullscreen(&mut self, width: f32, height: f32) {
        self.fullscreen = !self.fullscreen;

        if self.fullscreen {
            // Make browser window fullscreen
            if let Some(window) = self.windows.get_mut(1) {
                window.bounds = Rect::new(0.0, 0.0, width, height);
                window.quad = window.quad.at(0.0, 0.0).size(width, height);
            }
        } else {
            // Restore browser window
            if let Some(window) = self.windows.get_mut(1) {
                window.bounds = Rect::new(200.0, 100.0, 500.0, 400.0);
                window.quad = window.quad.at(200.0, 100.0).size(500.0, 400.0);
            }
        }
    }

    fn resize(&mut self, width: f32, height: f32) {
        // Resize wallpaper
        self.wallpaper.bounds = Rect::new(0.0, 0.0, width, height);
        self.wallpaper.quad = self.wallpaper.quad.at(0.0, 0.0).size(width, height);

        // Reposition dock
        let dock_height = 70.0;
        let dock_width = 600.0;
        self.dock.bounds = Rect::new(
            (width - dock_width) / 2.0,
            height - dock_height - 10.0,
            dock_width,
            dock_height,
        );
        self.dock.quad = self
            .dock
            .quad
            .at((width - dock_width) / 2.0, height - dock_height - 10.0);

        // Update fullscreen window if active
        if self.fullscreen {
            if let Some(window) = self.windows.get_mut(1) {
                window.bounds = Rect::new(0.0, 0.0, width, height);
                window.quad = window.quad.at(0.0, 0.0).size(width, height);
            }
        }
    }
}

// ============================================================================
// GPU State
// ============================================================================

struct GpuState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    sdf_pipeline: SdfPipeline,
    quad_buffer: wgpu::Buffer,
    compositor: Compositor,
}

impl GpuState {
    async fn new(window: Arc<Window>, width: u32, height: u32) -> Result<Self, Box<dyn Error>> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });

        let surface = instance.create_surface(window.clone())?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await?;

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
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &surface_config);

        let sdf_pipeline = SdfPipeline::new(&device, &queue, format);

        let quad_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Quad Buffer"),
            size: (256 * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let scale = window.scale_factor() as f32;
        let mut compositor = Compositor::new(&device, &queue, width, height, format, scale)?;

        // Disable occlusion culling for debugging - enable later with 'O' key
        // compositor.enable_occlusion_culling();

        Ok(Self {
            device,
            queue,
            surface,
            surface_config,
            sdf_pipeline,
            quad_buffer,
            compositor,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.surface_config.width = width;
            self.surface_config.height = height;
            self.surface.configure(&self.device, &self.surface_config);
            self.compositor.resize(&self.device, width, height);
        }
    }
}

// ============================================================================
// Application
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    desktop: Option<DesktopState>,
    start_time: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            desktop: None,
            start_time: Instant::now(),
        }
    }

    fn render(&mut self) {
        let Some(gpu) = &mut self.gpu else { return };
        let Some(desktop) = &mut self.desktop else {
            return;
        };
        let Some(window) = &self.window else { return };

        desktop.frame_count += 1;
        desktop.layers_rendered = 0;
        desktop.layers_culled = 0;

        // Get surface texture
        let frame = match gpu.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(_) => return,
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        let time = self.start_time.elapsed().as_secs_f32();
        let (_width, _height) = gpu.compositor.logical_size();

        // Clear occlusion tracker for new frame
        gpu.compositor.clear_occlusion();

        // Collect layers to render (front-to-back for occlusion tracking)
        let mut layers_to_render: Vec<&Layer> = Vec::new();

        // Add dock if visible (highest z)
        if desktop.dock_visible {
            layers_to_render.push(&desktop.dock);
        }

        // Add windows (sorted by z-index, descending)
        let mut sorted_windows: Vec<&Layer> = desktop.windows.iter().collect();
        sorted_windows.sort_by(|a, b| b.z_index.cmp(&a.z_index));
        layers_to_render.extend(sorted_windows);

        // Add wallpaper (lowest z)
        layers_to_render.push(&desktop.wallpaper);

        // First pass: Register opaque regions (front-to-back)
        if desktop.culling_enabled {
            for layer in &layers_to_render {
                if layer.opaque {
                    if let Some(tracker) = gpu.compositor.occlusion_tracker_mut() {
                        tracker.add_opaque(OpaqueRegion::from_rect(layer.bounds, layer.z_index));
                    }
                }
            }
        }

        // Second pass: Render visible layers (back-to-front for correct blending)
        layers_to_render.reverse();

        // Collect quads for visible layers
        let mut background_quads: Vec<QuadInstance> = Vec::new();
        let mut backdrop_regions: Vec<BackdropRegion> = Vec::new();
        let mut foreground_quads: Vec<QuadInstance> = Vec::new();

        for layer in &layers_to_render {
            // Check visibility
            let visible = if desktop.culling_enabled {
                gpu.compositor.is_layer_visible(&layer.bounds, layer.z_index)
            } else {
                true
            };

            if visible {
                desktop.layers_rendered += 1;

                if layer.has_backdrop {
                    // Glass layers go to foreground with backdrop
                    foreground_quads.push(layer.quad);
                    backdrop_regions.push(
                        BackdropRegion::frosted_glass(
                            layer.bounds.x,
                            layer.bounds.y,
                            layer.bounds.width,
                            layer.bounds.height,
                        )
                        .with_corner_radius(16.0),
                    );
                } else {
                    // Opaque layers go to background
                    background_quads.push(layer.quad);
                }
            } else {
                desktop.layers_culled += 1;
            }
        }

        // Debug: Print what we're rendering on first few frames
        if desktop.frame_count <= 3 {
            println!(
                "Frame {}: background_quads={}, backdrop_regions={}, foreground_quads={}",
                desktop.frame_count,
                background_quads.len(),
                backdrop_regions.len(),
                foreground_quads.len()
            );
            println!(
                "  compositor initialized: {}, size: {:?}",
                gpu.compositor.is_initialized(),
                gpu.compositor.logical_size()
            );
            // Print first quad details
            if let Some(q) = background_quads.first() {
                println!(
                    "  first quad: pos=({}, {}), size=({}, {}), color={:?}",
                    q.position[0], q.position[1], q.size[0], q.size[1], q.color
                );
            }
        }

        // Render with backdrop blur
        let clear_color = wgpu::Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };

        // Combine all quads for simple rendering
        let all_quads: Vec<_> = background_quads
            .into_iter()
            .chain(foreground_quads.into_iter())
            .collect();

        let result = gpu.compositor.render(
            &mut encoder,
            &gpu.queue,
            &view,
            &gpu.sdf_pipeline,
            &gpu.quad_buffer,
            &all_quads,
            clear_color,
            time,
            None, // damage
            None, // texture_bind_group
        );

        if let Err(e) = &result {
            eprintln!("Render error: {:?}", e);
        }

        gpu.queue.submit(std::iter::once(encoder.finish()));
        frame.present();

        // Print stats periodically
        if desktop.frame_count % 120 == 0 {
            let status = if desktop.culling_enabled {
                "ON"
            } else {
                "OFF"
            };
            let fullscreen_status = if desktop.fullscreen {
                "FULLSCREEN"
            } else {
                "windowed"
            };
            println!(
                "Frame {}: Culling {} | {} | Rendered: {} | Culled: {}",
                desktop.frame_count,
                status,
                fullscreen_status,
                desktop.layers_rendered,
                desktop.layers_culled
            );
        }

        window.request_redraw();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window = Arc::new(
            event_loop
                .create_window(
                    WindowAttributes::default()
                        .with_title("Desktop Compositor - Occlusion Culling Demo")
                        .with_inner_size(winit::dpi::LogicalSize::new(1280, 720)),
                )
                .unwrap(),
        );

        let size = window.inner_size();
        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        let scale = window.scale_factor() as f32;
        let logical_width = size.width as f32 / scale;
        let logical_height = size.height as f32 / scale;
        let desktop = DesktopState::new(logical_width, logical_height);

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.desktop = Some(desktop);

        println!("Desktop Compositor - Occlusion Culling Demo");
        println!("==========================================");
        println!("Controls:");
        println!("  Space  - Toggle fullscreen window");
        println!("  D      - Toggle dock visibility");
        println!("  O      - Toggle occlusion culling");
        println!("  Q/Esc  - Quit");
        println!();
        println!("When fullscreen is active with culling ON, wallpaper is skipped.");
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
                if let (Some(gpu), Some(desktop)) = (&mut self.gpu, &mut self.desktop) {
                    gpu.resize(size.width, size.height);
                    let scale = self.window.as_ref().map(|w| w.scale_factor()).unwrap_or(1.0) as f32;
                    desktop.resize(size.width as f32 / scale, size.height as f32 / scale);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::KeyQ) | PhysicalKey::Code(KeyCode::Escape) => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            if let (Some(gpu), Some(desktop)) = (&mut self.gpu, &mut self.desktop) {
                                let (w, h) = gpu.compositor.logical_size();
                                desktop.toggle_fullscreen(w, h);
                                println!(
                                    "Fullscreen: {}",
                                    if desktop.fullscreen { "ON" } else { "OFF" }
                                );
                            }
                        }
                        PhysicalKey::Code(KeyCode::KeyD) => {
                            if let Some(desktop) = &mut self.desktop {
                                desktop.dock_visible = !desktop.dock_visible;
                                println!(
                                    "Dock: {}",
                                    if desktop.dock_visible {
                                        "visible"
                                    } else {
                                        "hidden"
                                    }
                                );
                            }
                        }
                        PhysicalKey::Code(KeyCode::KeyO) => {
                            if let (Some(gpu), Some(desktop)) = (&mut self.gpu, &mut self.desktop) {
                                desktop.culling_enabled = !desktop.culling_enabled;
                                if desktop.culling_enabled {
                                    gpu.compositor.enable_occlusion_culling();
                                    println!("Occlusion culling: ON");
                                } else {
                                    gpu.compositor.disable_occlusion_culling();
                                    println!("Occlusion culling: OFF");
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                self.render();
            }
            _ => {}
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
