//! Basic example demonstrating SDF rendering with rounded rectangles, shadows, and borders.

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::buffers::QuadInstance;
use lumina::backend::{RenderError, Renderer};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowAttributes, WindowId};

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    start_time: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            start_time: Instant::now(),
        }
    }
}

fn create_instances(width: f32, height: f32, time: f32) -> Vec<QuadInstance> {
    let mut instances = Vec::new();

    // Background card with shadow
    instances.push(QuadInstance {
        position: [50.0, 50.0],
        size: [width - 100.0, height - 100.0],
        color: [0.1, 0.1, 0.15, 1.0],
        radii: [24.0, 24.0, 24.0, 24.0],
        border_width: 1.0,
        border_color: [1.0, 1.0, 1.0, 0.1],
        shadow_softness: 30.0,
        shadow_color: [0.0, 0.0, 0.0, 0.5],
        shadow_offset: [0.0, 10.0],
        transform_style: [0.0, 0.0, 0.0, 0.0],
        texture_params: [0.0, 1.0, 1.0, 0.0],
            gradient_start: [0.0, 0.0, 0.0, 0.0],
            gradient_end: [0.0, 0.0, 0.0, 0.0],
            gradient_params: [0.0, 0.0, 0.0, 0.0],
    });

    // Animated floating card
    let bob = (time * 2.0).sin() * 10.0;
    instances.push(QuadInstance {
        position: [100.0, 120.0 + bob],
        size: [200.0, 150.0],
        color: [0.4, 0.2, 0.8, 1.0],
        radii: [16.0, 16.0, 16.0, 16.0],
        border_width: 2.0,
        border_color: [1.0, 1.0, 1.0, 0.3],
        shadow_softness: 20.0,
        shadow_color: [0.2, 0.0, 0.4, 0.4],
        shadow_offset: [5.0, 8.0],
        transform_style: [0.0, 0.0, 0.0, 0.0],
        texture_params: [0.0, 1.0, 1.0, 0.0],
            gradient_start: [0.0, 0.0, 0.0, 0.0],
            gradient_end: [0.0, 0.0, 0.0, 0.0],
            gradient_params: [0.0, 0.0, 0.0, 0.0],
    });

    // Skewed card (slanted geometry)
    instances.push(QuadInstance {
        position: [350.0, 120.0],
        size: [180.0, 140.0],
        color: [0.2, 0.6, 0.4, 1.0],
        radii: [12.0, 12.0, 12.0, 12.0],
        border_width: 0.0,
        border_color: [0.0, 0.0, 0.0, 0.0],
        shadow_softness: 15.0,
        shadow_color: [0.0, 0.2, 0.1, 0.3],
        shadow_offset: [4.0, 6.0],
        transform_style: [0.2, 0.0, 0.0, 0.0], // skew_x = 0.2
        texture_params: [0.0, 1.0, 1.0, 0.0],
            gradient_start: [0.0, 0.0, 0.0, 0.0],
            gradient_end: [0.0, 0.0, 0.0, 0.0],
            gradient_params: [0.0, 0.0, 0.0, 0.0],
    });

    // Rotating card
    let rotation = time * 0.5;
    instances.push(QuadInstance {
        position: [580.0, 140.0],
        size: [120.0, 120.0],
        color: [0.8, 0.4, 0.2, 1.0],
        radii: [8.0, 8.0, 8.0, 8.0],
        border_width: 3.0,
        border_color: [1.0, 0.8, 0.6, 0.5],
        shadow_softness: 12.0,
        shadow_color: [0.3, 0.1, 0.0, 0.3],
        shadow_offset: [3.0, 5.0],
        transform_style: [0.0, rotation, 0.0, 0.0], // rotation
        texture_params: [0.0, 1.0, 1.0, 0.0],
            gradient_start: [0.0, 0.0, 0.0, 0.0],
            gradient_end: [0.0, 0.0, 0.0, 0.0],
            gradient_params: [0.0, 0.0, 0.0, 0.0],
    });

    // Wobbly/distorted card
    instances.push(QuadInstance {
        position: [100.0, 320.0],
        size: [220.0, 160.0],
        color: [0.6, 0.3, 0.5, 1.0],
        radii: [20.0, 20.0, 20.0, 20.0],
        border_width: 2.0,
        border_color: [1.0, 0.6, 0.8, 0.4],
        shadow_softness: 18.0,
        shadow_color: [0.2, 0.0, 0.1, 0.3],
        shadow_offset: [4.0, 7.0],
        transform_style: [0.0, 0.0, 0.0, 5.0], // distortion = 5.0
        texture_params: [0.0, 1.0, 1.0, 0.0],
            gradient_start: [0.0, 0.0, 0.0, 0.0],
            gradient_end: [0.0, 0.0, 0.0, 0.0],
            gradient_params: [0.0, 0.0, 0.0, 0.0],
    });

    // Pills/buttons row
    let colors = [
        [0.9, 0.3, 0.3, 1.0],
        [0.3, 0.9, 0.3, 1.0],
        [0.3, 0.3, 0.9, 1.0],
        [0.9, 0.9, 0.3, 1.0],
    ];
    for (i, color) in colors.iter().enumerate() {
        instances.push(QuadInstance {
            position: [370.0 + (i as f32 * 70.0), 350.0],
            size: [60.0, 36.0],
            color: *color,
            radii: [18.0, 18.0, 18.0, 18.0], // Pill shape
            border_width: 0.0,
            border_color: [0.0, 0.0, 0.0, 0.0],
            shadow_softness: 8.0,
            shadow_color: [0.0, 0.0, 0.0, 0.2],
            shadow_offset: [2.0, 3.0],
            transform_style: [0.0, 0.0, 0.0, 0.0],
            texture_params: [0.0, 1.0, 1.0, 0.0],
            gradient_start: [0.0, 0.0, 0.0, 0.0],
            gradient_end: [0.0, 0.0, 0.0, 0.0],
            gradient_params: [0.0, 0.0, 0.0, 0.0],
        });
    }

    // Mixed corner radii card
    instances.push(QuadInstance {
        position: [370.0, 420.0],
        size: [260.0, 80.0],
        color: [0.15, 0.15, 0.2, 1.0],
        radii: [0.0, 40.0, 0.0, 40.0], // Asymmetric radii
        border_width: 2.0,
        border_color: [0.5, 0.5, 0.6, 0.5],
        shadow_softness: 10.0,
        shadow_color: [0.0, 0.0, 0.0, 0.25],
        shadow_offset: [0.0, 4.0],
        transform_style: [0.0, 0.0, 0.0, 0.0],
        texture_params: [0.0, 1.0, 1.0, 0.0],
            gradient_start: [0.0, 0.0, 0.0, 0.0],
            gradient_end: [0.0, 0.0, 0.0, 0.0],
            gradient_params: [0.0, 0.0, 0.0, 0.0],
    });

    instances
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina - Hello SDF")
            .with_inner_size(winit::dpi::LogicalSize::new(800, 600));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();

        let renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
        ))
        .expect("Failed to create renderer");

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                let Some(renderer) = &mut self.renderer else {
                    return;
                };

                let time = self.start_time.elapsed().as_secs_f32();
                let (width, height) = renderer.size();
                let instances = create_instances(width as f32, height as f32, time);

                let clear_color = wgpu::Color {
                    r: 0.05,
                    g: 0.05,
                    b: 0.08,
                    a: 1.0,
                };

                match renderer.render(&instances, clear_color, time) {
                    Ok(()) => {}
                    Err(RenderError::Surface(wgpu::SurfaceError::Lost)) => {
                        let (w, h) = renderer.size();
                        renderer.resize(w, h);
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
}

fn main() {
    env_logger::init();
    println!("Lumina v{}", lumina::VERSION);
    println!("Hello SDF - Signed Distance Field Rendering Demo");

    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
