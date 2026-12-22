//! Stress test rendering 10,000+ quads at high framerates.
//!
//! Two ways in, because they cost differently and the README quotes both:
//!
//! - **`instances`** — the caller builds [`QuadInstance`]s and hands them to
//!   [`Compositor::render_instances`]. This is the zero-copy path: what the
//!   app writes is what the GPU reads, less a per-frame style split. It is
//!   the path for anything that draws tens of thousands of shapes a frame —
//!   a plot, a particle overlay, a HUD.
//! - **`quads`** (default) — the caller builds [`Quad`]s with a [`Style`] each
//!   and the compositor converts them, registering materials for borders and
//!   shadows as it goes. This is what a `ViewTree` app or an immediate-mode
//!   caller using the styled API pays per visible quad, and it is a CPU cost
//!   of a few hundred nanoseconds per quad on top of the instance path.
//!
//! Every frame regenerates its shapes from the clock, so the numbers include
//! the caller's own animation work, as a real frame would.
//!
//! Usage: `cargo run --release --example benchmark -- [quad_count] [shape] [quads|instances]`
//! - `quad_count`: 1 to 100,000 (default 10,000)
//! - `shape`: rounded-rect | ellipse | triangle | hexagon | star | mixed
//! - `quads` | `instances`: which entry point to drive (default `quads`)
//!
//! Controls:
//! - Space: Pause/Resume animation
//! - Up/Down: Adjust quad count
//! - 1-6: Switch shape mode (RoundedRect, Ellipse, Triangle, Hexagon, Star, Mixed)
//! - Q/Escape: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use lumina::api::Color;
use lumina::backend::{PresentationMode, RenderError, SurfaceFailure};
use lumina::compositor::{InstanceRenderRequest, RenderRequest};
use lumina::{
    CLASSIC_STAR_RATIO, Compositor, Quad, QuadInstance, Radius, Shape, Style, TriangleDirection,
};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const DEFAULT_QUAD_COUNT: usize = 10_000;
/// Matches the compositor's `buffer_capacity` — more quads would not fit.
const MAX_QUAD_COUNT: usize = 100_000;
const FPS_SAMPLE_COUNT: usize = 120;
/// Consecutive surface-acquisition failures tolerated (reconfiguring between
/// attempts) before concluding the surface is dead and exiting.
const MAX_ACQUIRE_FAILURES: u32 = 3;

/// Shape rendering mode for benchmarking different primitive types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShapeMode {
    RoundedRect,
    Ellipse,
    Triangle,
    Hexagon,
    Star,
    Mixed,
}

impl ShapeMode {
    fn name(&self) -> &'static str {
        match self {
            Self::RoundedRect => "RoundedRect",
            Self::Ellipse => "Ellipse",
            Self::Triangle => "Triangle",
            Self::Hexagon => "Hexagon",
            Self::Star => "Star",
            Self::Mixed => "Mixed",
        }
    }

    fn parse(arg: &str) -> Option<Self> {
        match arg.to_ascii_lowercase().replace(['-', '_'], "").as_str() {
            "roundedrect" => Some(Self::RoundedRect),
            "ellipse" => Some(Self::Ellipse),
            "triangle" => Some(Self::Triangle),
            "hexagon" => Some(Self::Hexagon),
            "star" => Some(Self::Star),
            "mixed" => Some(Self::Mixed),
            _ => None,
        }
    }
}

// ============================================================================
// GPU State
// ============================================================================

/// Which compositor entry point the frame goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Path {
    /// Styled [`Quad`]s, converted by the compositor every frame.
    Quads,
    /// Prebuilt [`QuadInstance`]s, uploaded as written.
    Instances,
}

impl Path {
    fn name(&self) -> &'static str {
        match self {
            Self::Quads => "quads",
            Self::Instances => "instances",
        }
    }

    fn parse(arg: &str) -> Option<Self> {
        match arg.to_ascii_lowercase().as_str() {
            "quads" | "quad" => Some(Self::Quads),
            "instances" | "instance" => Some(Self::Instances),
            _ => None,
        }
    }
}

struct GpuState {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
}

impl GpuState {
    async fn new(window: Arc<Window>, width: u32, height: u32) -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());

        let surface = instance.create_surface(window)?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|_| RenderError::AdapterRequest)?;

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Lumina Device"),
                required_features: wgpu::Features::IMMEDIATES,
                required_limits: wgpu::Limits {
                    max_immediate_size: 128,
                    ..wgpu::Limits::default()
                },
                default_queue: wgpu::QueueDescriptor::default(),
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            })
            .await?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .find(|f| f.has_srgb_suffix())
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
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &surface_config);

        Ok(Self {
            device: Arc::new(device),
            queue: Arc::new(queue),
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
// Benchmark Quad Generation
// ============================================================================

fn create_benchmark_instances(
    width: f32,
    height: f32,
    time: f32,
    count: usize,
    mode: ShapeMode,
) -> Vec<Quad> {
    let mut instances = Vec::with_capacity(count);

    // Grid layout with animation
    let cols = (count as f32).sqrt().ceil() as usize;
    let rows = count.div_ceil(cols);

    let padding = 4.0;
    let quad_width = (width - padding * 2.0) / cols as f32 - padding;
    let quad_height = (height - padding * 2.0) / rows as f32 - padding;
    let size = quad_width.min(quad_height).max(4.0);

    for i in 0..count {
        let col = i % cols;
        let row = i / cols;

        // Base position
        let base_x = padding + col as f32 * (size + padding);
        let base_y = padding + row as f32 * (size + padding);

        // Animated offset (wave pattern)
        let phase = (col as f32 * 0.3 + row as f32 * 0.2 + time * 2.0).sin();
        let offset_x = phase * 3.0;
        let offset_y = (phase * 1.5 + time).cos() * 2.0;

        // Color based on position and time (HSL-like)
        let hue = ((i as f32 / count as f32) + time * 0.1) % 1.0;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, 0.8, 0.5);

        // Varying corner radius (for RoundedRect mode)
        let radius = (size * 0.3) * ((i % 5) as f32 / 4.0);

        // Some quads have shadows (every 10th)
        let has_shadow = i % 10 == 0;
        let shadow_softness = if has_shadow { 6.0 } else { 0.0 };
        let shadow_alpha = if has_shadow { 0.3 } else { 0.0 };

        // Some quads have borders (every 7th)
        let has_border = i % 7 == 0;
        let border_width = if has_border { 1.0 } else { 0.0 };

        // Select shape based on mode
        let shape = match mode {
            ShapeMode::RoundedRect => Shape::RoundedRect,
            ShapeMode::Ellipse => Shape::Ellipse,
            ShapeMode::Triangle => {
                let dirs = [
                    TriangleDirection::Up,
                    TriangleDirection::Down,
                    TriangleDirection::Left,
                    TriangleDirection::Right,
                ];
                Shape::triangle(dirs[i % 4])
            }
            ShapeMode::Hexagon => Shape::hexagon(),
            ShapeMode::Star => Shape::star(5, CLASSIC_STAR_RATIO),
            ShapeMode::Mixed => {
                // Cycle through different shapes for realistic UI mix
                match i % 6 {
                    0 => Shape::RoundedRect,
                    1 => Shape::Ellipse,
                    2 => Shape::triangle(TriangleDirection::Down),
                    3 => Shape::hexagon(),
                    4 => Shape::star(5, CLASSIC_STAR_RATIO),
                    _ => Shape::diamond(),
                }
            }
        };

        let style = Style::new()
            .shape(shape)
            .background(Color::srgba(r, g, b, 1.0))
            .corner_radius(Radius::Px(radius)) // Only affects RoundedRect
            .border(border_width, Color::srgba(1.0, 1.0, 1.0, 0.5))
            .shadow(
                shadow_softness,
                Color::srgba(0.0, 0.0, 0.0, shadow_alpha),
                [2.0, 3.0],
            );

        instances.push(
            Quad::new()
                .at(base_x + offset_x, base_y + offset_y)
                .size(size, size)
                .with_style(style),
        );
    }

    instances
}

/// Pre-registered polygon IDs and vertex counts for the zero-copy `instances`
/// path so all 6 shape modes work without per-frame polygon buffer writes.
#[derive(Clone, Copy, Default)]
struct PolygonIds {
    tri_up: (u32, u8),
    tri_down: (u32, u8),
    tri_left: (u32, u8),
    tri_right: (u32, u8),
    hexagon: (u32, u8),
    star: (u32, u8),
    diamond: (u32, u8),
}

impl PolygonIds {
    fn register(compositor: &mut Compositor) -> Self {
        let Some(polygons) = compositor.polygons_mut() else {
            return Self::default();
        };
        let add = |polygons: &mut lumina::backend::polygon_buffer::PolygonBuffer, shape: Shape| {
            let vc = shape.vertex_count() as u8;
            (polygons.add_shape(&shape), vc)
        };
        Self {
            tri_up: add(polygons, Shape::triangle(TriangleDirection::Up)),
            tri_down: add(polygons, Shape::triangle(TriangleDirection::Down)),
            tri_left: add(polygons, Shape::triangle(TriangleDirection::Left)),
            tri_right: add(polygons, Shape::triangle(TriangleDirection::Right)),
            hexagon: add(polygons, Shape::hexagon()),
            star: add(polygons, Shape::star(5, CLASSIC_STAR_RATIO)),
            diamond: add(polygons, Shape::diamond()),
        }
    }
}

/// The instance path's shapes: the same grid, motion, colors, and shape modes
/// as [`create_benchmark_instances`], written straight into [`QuadInstance`]s
/// using pre-registered polygon IDs.
fn create_benchmark_quad_instances(
    width: f32,
    height: f32,
    time: f32,
    count: usize,
    mode: ShapeMode,
    polygons: &PolygonIds,
) -> Vec<QuadInstance> {
    let mut instances = Vec::with_capacity(count);
    let cols = (count as f32).sqrt().ceil() as usize;
    let rows = count.div_ceil(cols);
    let padding = 4.0;
    let quad_width = (width - padding * 2.0) / cols as f32 - padding;
    let quad_height = (height - padding * 2.0) / rows as f32 - padding;
    let size = quad_width.min(quad_height).max(4.0);

    let tris = [
        polygons.tri_up,
        polygons.tri_down,
        polygons.tri_left,
        polygons.tri_right,
    ];

    for i in 0..count {
        let col = i % cols;
        let row = i / cols;
        let base_x = padding + col as f32 * (size + padding);
        let base_y = padding + row as f32 * (size + padding);
        let phase = (col as f32 * 0.3 + row as f32 * 0.2 + time * 2.0).sin();
        let offset_x = phase * 3.0;
        let offset_y = (phase * 1.5 + time).cos() * 2.0;
        let hue = ((i as f32 / count as f32) + time * 0.1) % 1.0;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, 0.8, 0.5);
        let radius = (size * 0.3) * ((i % 5) as f32 / 4.0);

        let base = QuadInstance::new()
            .at(base_x + offset_x, base_y + offset_y)
            .size(size, size)
            .color(Color::srgba(r, g, b, 1.0));

        let inst = match mode {
            ShapeMode::RoundedRect => base.corner_radius(radius),
            ShapeMode::Ellipse => base.with_shape_type(1),
            ShapeMode::Triangle => {
                let (id, vc) = tris[i % 4];
                base.with_shape_type(2)
                    .with_polygon(id)
                    .with_vertex_count(vc)
            }
            ShapeMode::Hexagon => base
                .with_shape_type(2)
                .with_polygon(polygons.hexagon.0)
                .with_vertex_count(polygons.hexagon.1),
            ShapeMode::Star => base
                .with_shape_type(2)
                .with_polygon(polygons.star.0)
                .with_vertex_count(polygons.star.1),
            ShapeMode::Mixed => match i % 6 {
                0 => base.corner_radius(radius),
                1 => base.with_shape_type(1),
                2 => base
                    .with_shape_type(2)
                    .with_polygon(polygons.tri_down.0)
                    .with_vertex_count(polygons.tri_down.1),
                3 => base
                    .with_shape_type(2)
                    .with_polygon(polygons.hexagon.0)
                    .with_vertex_count(polygons.hexagon.1),
                4 => base
                    .with_shape_type(2)
                    .with_polygon(polygons.star.0)
                    .with_vertex_count(polygons.star.1),
                _ => base
                    .with_shape_type(2)
                    .with_polygon(polygons.diamond.0)
                    .with_vertex_count(polygons.diamond.1),
            },
        };

        instances.push(inst);
    }

    instances
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;

    let (r, g, b) = match (h / 60.0) as u32 % 6 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    (r + m, g + m, b + m)
}

// ============================================================================
// Application
// ============================================================================

struct BenchmarkApp {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    polygon_ids: PolygonIds,
    anim_time: f32,
    last_tick: Instant,
    frame_times: VecDeque<f64>,
    frame_count: u64,
    quad_count: usize,
    paused: bool,
    shape_mode: ShapeMode,
    path: Path,
    consecutive_acquire_failures: u32,
}

impl BenchmarkApp {
    fn new(quad_count: usize, shape_mode: ShapeMode, path: Path) -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            polygon_ids: PolygonIds::default(),
            anim_time: 0.0,
            last_tick: Instant::now(),
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            quad_count,
            paused: false,
            shape_mode,
            path,
            consecutive_acquire_failures: 0,
        }
    }

    fn update_window_title(&self) {
        if let Some(window) = &self.window {
            let paused_tag = if self.paused { " [PAUSED]" } else { "" };
            window.set_title(&format!(
                "Lumina Benchmark — {} {} ({}) | {:.0} FPS{} | Up/Down: Count | 1-6: Shape | Space: Pause | Q/Esc: Quit",
                self.quad_count,
                self.shape_mode.name(),
                self.path.name(),
                self.avg_fps(),
                paused_tag,
            ));
        }
    }

    fn avg_fps(&self) -> f64 {
        if self.frame_times.is_empty() {
            return 0.0;
        }
        let avg_frame_time: f64 =
            self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64;
        if avg_frame_time > 0.0 {
            1.0 / avg_frame_time
        } else {
            0.0
        }
    }

    fn avg_frame_time_ms(&self) -> f64 {
        if self.frame_times.is_empty() {
            return 0.0;
        }
        (self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64) * 1000.0
    }

    fn min_frame_time_ms(&self) -> f64 {
        self.frame_times
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min)
            * 1000.0
    }

    fn max_frame_time_ms(&self) -> f64 {
        self.frame_times.iter().copied().fold(0.0, f64::max) * 1000.0
    }

    fn print_final_stats(&self) {
        println!();
        println!("Final Statistics");
        println!("================");
        println!("Total frames: {}", self.frame_count);
        println!("Average FPS: {:.1}", self.avg_fps());
        println!("Average frame time: {:.2}ms", self.avg_frame_time_ms());
        println!("Min frame time: {:.2}ms", self.min_frame_time_ms());
        println!("Max frame time: {:.2}ms", self.max_frame_time_ms());
        println!("Quad count: {}", self.quad_count);
        println!(
            "Shape mode: {} | Path: {}",
            self.shape_mode.name(),
            self.path.name()
        );

        let target_met = self.avg_fps() >= 60.0;
        println!();
        if target_met {
            println!("✓ TARGET MET: 60fps with {} quads", self.quad_count);
        } else {
            println!(
                "✗ Target not met (need 60fps, got {:.1}fps)",
                self.avg_fps()
            );
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let frame_start = Instant::now();

        let Some(ref gpu) = self.gpu else {
            return Ok(());
        };
        let Some(ref mut compositor) = self.compositor else {
            return Ok(());
        };

        let dt = frame_start.duration_since(self.last_tick).as_secs_f32();
        self.last_tick = frame_start;
        if !self.paused {
            self.anim_time += dt;
        }
        let time = self.anim_time;

        // Use compositor's logical size for layout (handles HiDPI automatically)
        let (width, height) = compositor.logical_size();
        let quads = match self.path {
            Path::Quads => {
                create_benchmark_instances(width, height, time, self.quad_count, self.shape_mode)
            }
            Path::Instances => Vec::new(),
        };
        let instances = match self.path {
            Path::Instances => create_benchmark_quad_instances(
                width,
                height,
                time,
                self.quad_count,
                self.shape_mode,
                &self.polygon_ids,
            ),
            Path::Quads => Vec::new(),
        };

        // Get surface texture
        let output = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Timeout => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Timeout));
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Outdated));
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Lost));
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                return Err(RenderError::SurfaceOccluded);
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Validation));
            }
        };
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        let clear_color = wgpu::Color {
            r: 0.02,
            g: 0.02,
            b: 0.03,
            a: 1.0,
        };

        match self.path {
            Path::Quads => compositor
                .render(
                    &gpu.device,
                    &gpu.queue,
                    RenderRequest::new(&mut encoder, &view, &quads, clear_color, f64::from(time)),
                )
                .expect("render failed"),
            Path::Instances => compositor
                .render_instances(
                    &gpu.device,
                    &gpu.queue,
                    InstanceRenderRequest {
                        encoder: &mut encoder,
                        output: &view,
                        instances: &instances,
                        clear_color,
                        time: f64::from(time),
                        damage: None,
                        texture: None,
                        textures: None,
                        backdrop: None,
                    },
                )
                .expect("render failed"),
        };

        gpu.queue.submit(std::iter::once(encoder.finish()));
        gpu.queue.present(output);

        // Track frame time
        let frame_time = frame_start.elapsed().as_secs_f64();
        if self.frame_times.len() >= FPS_SAMPLE_COUNT {
            self.frame_times.pop_front();
        }
        self.frame_times.push_back(frame_time);
        self.frame_count += 1;

        // Keep title bar live and print stats periodically
        if self.frame_count.is_multiple_of(60) {
            self.update_window_title();
        }
        if self.frame_count.is_multiple_of(120) {
            println!(
                "FPS: {:.1} | Frame: {:.2}ms (min: {:.2}ms, max: {:.2}ms) | Quads: {} | Shape: {} | Path: {}",
                self.avg_fps(),
                self.avg_frame_time_ms(),
                self.min_frame_time_ms(),
                self.max_frame_time_ms(),
                self.quad_count,
                self.shape_mode.name(),
                self.path.name(),
            );
        }

        Ok(())
    }
}

impl ApplicationHandler for BenchmarkApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title(format!("Lumina Benchmark - {} Quads", self.quad_count))
            .with_inner_size(winit::dpi::LogicalSize::new(1280, 720));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        // Initialize compositor with HiDPI support, pre-warmed pipelines,
        // and large buffer capacity for benchmark (up to 100K quads)
        let mut compositor = Compositor::builder()
            .size(size.width, size.height)
            .scale(scale_factor)
            .buffer_capacity(100_000)
            .build(
                gpu.device.clone(),
                gpu.queue.clone(),
                gpu.surface_config.format,
            )
            .expect("Failed to create compositor");

        self.polygon_ids = PolygonIds::register(&mut compositor);
        self.window = Some(window);
        self.gpu = Some(gpu);
        self.compositor = Some(compositor);
        self.anim_time = 0.0;
        self.last_tick = Instant::now();
        self.update_window_title();

        println!("Lumina Benchmark Started");
        println!("========================");
        println!("Scale factor: {:.1}x", scale_factor);
        println!("Quads: {}", self.quad_count);
        println!(
            "Shape mode: {} | Path: {}",
            self.shape_mode.name(),
            self.path.name()
        );
        println!();
        println!("Controls:");
        println!("  Space: Pause/Resume animation");
        println!("  Up/Down: Adjust quad count");
        println!("  1-6: Switch shape mode (RoundedRect, Ellipse, Triangle, Hexagon, Star, Mixed)");
        println!("  Q/Escape: Quit");
        println!();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.print_final_stats();
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                            self.print_final_stats();
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            self.paused = !self.paused;
                            self.update_window_title();
                            println!("{}", if self.paused { "Paused" } else { "Resumed" });
                        }
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            self.quad_count = (self.quad_count + 1000).min(MAX_QUAD_COUNT);
                            self.update_window_title();
                            println!("Quad count: {}", self.quad_count);
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            self.quad_count = self.quad_count.saturating_sub(1000).max(100);
                            self.update_window_title();
                            println!("Quad count: {}", self.quad_count);
                        }
                        PhysicalKey::Code(KeyCode::Digit1) => {
                            self.shape_mode = ShapeMode::RoundedRect;
                            self.update_window_title();
                            println!("Shape mode: {}", self.shape_mode.name());
                        }
                        PhysicalKey::Code(KeyCode::Digit2) => {
                            self.shape_mode = ShapeMode::Ellipse;
                            self.update_window_title();
                            println!("Shape mode: {}", self.shape_mode.name());
                        }
                        PhysicalKey::Code(KeyCode::Digit3) => {
                            self.shape_mode = ShapeMode::Triangle;
                            self.update_window_title();
                            println!("Shape mode: {}", self.shape_mode.name());
                        }
                        PhysicalKey::Code(KeyCode::Digit4) => {
                            self.shape_mode = ShapeMode::Hexagon;
                            self.update_window_title();
                            println!("Shape mode: {}", self.shape_mode.name());
                        }
                        PhysicalKey::Code(KeyCode::Digit5) => {
                            self.shape_mode = ShapeMode::Star;
                            self.update_window_title();
                            println!("Shape mode: {}", self.shape_mode.name());
                        }
                        PhysicalKey::Code(KeyCode::Digit6) => {
                            self.shape_mode = ShapeMode::Mixed;
                            self.update_window_title();
                            println!("Shape mode: {}", self.shape_mode.name());
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::Resized(size) => {
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor
                        .resize(&gpu.device, size.width, size.height)
                        .expect("the window fits the device's textures");
                }
            }
            WindowEvent::RedrawRequested => {
                match self.render() {
                    Ok(()) => {
                        self.consecutive_acquire_failures = 0;
                    }
                    Err(RenderError::SurfaceOccluded)
                    | Err(RenderError::SurfaceAcquire(SurfaceFailure::Timeout)) => {
                        // Transient; skip the frame and try again.
                    }
                    Err(RenderError::SurfaceAcquire(failure)) => {
                        // Outdated / Lost / Validation: reconfigure and retry a
                        // few frames. A healthy surface recovers immediately; a
                        // lost device fails every acquire, so give up loudly
                        // instead of error-spamming a black window at poll rate.
                        self.consecutive_acquire_failures += 1;
                        if self.consecutive_acquire_failures >= MAX_ACQUIRE_FAILURES {
                            eprintln!();
                            eprintln!(
                                "Surface acquisition failed {} times in a row (last: {failure:?}) \
                                 despite reconfiguring — the GPU device is likely lost.",
                                self.consecutive_acquire_failures
                            );
                            eprintln!(
                                "Re-run with RUST_LOG=wgpu_hal=warn to see the underlying cause."
                            );
                            self.print_final_stats();
                            event_loop.exit();
                            return;
                        }
                        if let Some(ref mut gpu) = self.gpu {
                            let (w, h) = (gpu.surface_config.width, gpu.surface_config.height);
                            gpu.resize(w, h);
                        }
                    }
                    Err(e) => eprintln!("Render error: {e}"),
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

/// Parses `[quad_count] [shape] [quads|instances]` in any order: a numeric
/// argument is the quad count, anything else must name a shape mode or a
/// path.
fn parse_args() -> (usize, ShapeMode, Path) {
    let mut quad_count = DEFAULT_QUAD_COUNT;
    let mut shape_mode = ShapeMode::RoundedRect;
    let mut path = Path::Quads;

    for arg in std::env::args().skip(1) {
        if let Ok(count) = arg.parse::<usize>() {
            quad_count = count.clamp(1, MAX_QUAD_COUNT);
            if quad_count != count {
                eprintln!("Quad count {count} out of range, clamped to {quad_count}");
            }
        } else if let Some(mode) = ShapeMode::parse(&arg) {
            shape_mode = mode;
        } else if let Some(p) = Path::parse(&arg) {
            path = p;
        } else {
            eprintln!("Unrecognized argument: {arg}");
            eprintln!("Usage: benchmark [quad_count] [shape] [quads|instances]");
            eprintln!("  quad_count: 1 to {MAX_QUAD_COUNT} (default {DEFAULT_QUAD_COUNT})");
            eprintln!("  shape: rounded-rect | ellipse | triangle | hexagon | star | mixed");
            eprintln!("  quads: styled Quads converted per frame (default)");
            eprintln!("  instances: prebuilt QuadInstances, the zero-copy path");
            std::process::exit(2);
        }
    }

    (quad_count, shape_mode, path)
}

fn main() {
    tracing_subscriber::fmt::init();

    let (quad_count, shape_mode, path) = parse_args();

    let event_loop = EventLoop::new().unwrap();
    // Deliberately exempt from the FramePacer/AppLoop idle-suppression sweep.
    // A benchmark measures sustained throughput, so it must render every
    // possible frame at maximum rate using real wall-clock timing, regardless
    // of window visibility — the exact opposite of idle suppression and the
    // paused-while-hidden clock. It keeps its own device features and drives
    // the Compositor directly, so it also can't use the AppLoop runner. The
    // reactive SurfaceOccluded frame-skip it already has is the only occlusion
    // handling a benchmark should have. Do not "fix" this Poll loop.
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = BenchmarkApp::new(quad_count, shape_mode, path);
    event_loop.run_app(&mut app).unwrap();
}
