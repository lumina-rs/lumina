//! Accessibility demo — screen readers see the full view tree.
//!
//! This example shows how Lumina's accessibility integration works with
//! zero extra boilerplate. The key requirements are:
//!
//! 1. Create the window with `.with_visible(false)`
//! 2. Use `Renderer::from_arc_window()` (it creates the adapter and shows the window)
//! 3. Call `renderer.dispatch_event()` and `frame.animated_view_tree()` as usual
//!
//! Screen readers (VoiceOver, NVDA, Orca) will see labeled buttons and text.
//!
//! Controls:
//! - Tab: Move focus between buttons
//! - Q/Escape: Quit

use std::sync::Arc;

use web_time::Instant;

use lumina::api::Color;
use lumina::backend::{RenderError, SurfaceFailure};
use lumina::{DecideInputs, FramePacer, Pace, Renderer, Role, Style, View, ViewTree};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

fn build_ui() -> View {
    View::new()
        .label("Accessibility Demo")
        .role(Role::Main)
        .style(
            Style::new()
                .width_fraction(1.0)
                .height_fraction(1.0)
                .padding(24.0)
                .gap(16.0)
                .column()
                .background(Color::srgba(0.1, 0.1, 0.15, 1.0)),
        )
        .child(
            View::new()
                .text("Welcome to Lumina")
                .font_size(28.0)
                .text_color(Color::WHITE)
                .label("Welcome to Lumina")
                .role(Role::Heading { level: 1 })
                .key("heading")
                .style(
                    Style::new()
                        .height(48.0)
                        .padding(8.0)
                        .background(Color::srgba(0.2, 0.2, 0.3, 1.0))
                        .corner_radius(8.0),
                ),
        )
        .child(
            View::new()
                .text("Submit Form")
                .font_size(16.0)
                .text_color(Color::WHITE)
                .label("Submit Form")
                .role(Role::Button)
                .key("submit-btn")
                .focusable(true)
                .style(
                    Style::new()
                        .width(200.0)
                        .height(44.0)
                        .padding(12.0)
                        .background(Color::srgba(0.3, 0.6, 0.9, 1.0))
                        .corner_radius(8.0),
                ),
        )
        .child(
            View::new()
                .text("Cancel")
                .font_size(16.0)
                .text_color(Color::WHITE)
                .label("Cancel")
                .role(Role::Button)
                .key("cancel-btn")
                .focusable(true)
                .style(
                    Style::new()
                        .width(200.0)
                        .height(44.0)
                        .padding(12.0)
                        .background(Color::srgba(0.5, 0.5, 0.5, 1.0))
                        .corner_radius(8.0),
                ),
        )
        .child(
            View::new()
                .text("Status: Ready")
                .font_size(14.0)
                .text_color(Color::srgba(0.7, 0.7, 0.7, 1.0))
                .label("Status: Ready")
                .role(Role::Label)
                .key("status")
                .style(
                    Style::new()
                        .height(32.0)
                        .padding(8.0)
                        .background(Color::srgba(0.15, 0.15, 0.2, 1.0))
                        .corner_radius(4.0),
                ),
        )
}

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    view_tree: Option<ViewTree>,
    /// Occlusion-aware pacer. This demo keeps its own `ApplicationHandler`
    /// because AccessKit needs the window created invisible (see `resumed`),
    /// which `AppLoop` cannot do — so it drives `FramePacer` directly to get
    /// the same idle suppression and hidden-window gating.
    pacer: Option<FramePacer>,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            view_tree: None,
            pacer: None,
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        // Window MUST be invisible for AccessKit adapter creation
        let window = Arc::new(
            event_loop
                .create_window(
                    WindowAttributes::default()
                        .with_title("Lumina A11y Demo")
                        .with_inner_size(winit::dpi::LogicalSize::new(600, 400))
                        .with_visible(false), // Required for accessibility
                )
                .unwrap(),
        );
        let size = window.inner_size();

        // Renderer creates the AccessKit adapter and shows the window
        let renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        ))
        .expect("Failed to create renderer");

        let view_tree = ViewTree::new(build_ui()).expect("Failed to create ViewTree");

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.view_tree = Some(view_tree);
        self.pacer = Some(FramePacer::new(Instant::now()));

        println!("Lumina A11y Demo");
        println!("Open Accessibility Inspector or a screen reader to see the view tree.");
        println!("Press Tab to move focus, Q/Escape to quit.");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let now = Instant::now();
        let (Some(renderer), Some(tree), Some(pacer)) =
            (&mut self.renderer, &mut self.view_tree, &mut self.pacer)
        else {
            return;
        };

        // Feed the pacer first: it tracks occlusion, latches frames for
        // resizes, and treats input as reveal evidence.
        pacer.observe_window_event(&event, now);

        match &event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event: key, .. } if key.state.is_pressed() => {
                if let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = key.physical_key {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) => {
                renderer.resize(size.width, size.height);
            }
            _ => {}
        }

        // This forwards events to AccessKit and handles input
        renderer.dispatch_event(tree, &event);

        if matches!(event, WindowEvent::RedrawRequested) {
            // Visible-time clock: frozen across any interval the window was
            // hidden, so nothing lurches on reveal.
            let time = pacer.time(now);

            let acquire = renderer.frame(
                wgpu::Color {
                    r: 0.05,
                    g: 0.05,
                    b: 0.08,
                    a: 1.0,
                },
                time,
            );

            // The acquire outcome is how the pacer infers a hidden window on
            // platforms without an occlusion event (macOS reports a timeout).
            pacer.observe_frame_result(&acquire, now);

            match acquire {
                Ok(frame) => {
                    if let Err(e) = frame.animated_view_tree(tree).present() {
                        // `animated_view_tree` pushes the a11y tree automatically.
                        eprintln!("Render error: {e}");
                    }
                }
                // Expected while hidden — the pacer already recorded it; a
                // probe frame retries the acquire. Real failures still print.
                Err(RenderError::SurfaceOccluded)
                | Err(RenderError::SurfaceAcquire(SurfaceFailure::Timeout)) => {}
                Err(e) => eprintln!("Frame error: {e}"),
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(window), Some(pacer)) = (&self.window, &mut self.pacer) else {
            return;
        };
        // Input-driven demo: no continuous animation. The pacer renders on
        // latched input/resize/reveal and otherwise sleeps.
        let pace = pacer.decide(
            Instant::now(),
            DecideInputs {
                animations_active: false,
                has_continuous: false,
                external_deadline: None,
            },
        );
        match pace {
            Pace::Render => window.request_redraw(),
            Pace::WakeAt(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            Pace::Sleep => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
