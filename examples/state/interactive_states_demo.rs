//! Interactive States Demo
//!
//! Demonstrates Lumina's declarative interactive states system with automatic
//! style transitions. Shows hover, focus, pressed, selected, and disabled states
//! with smooth animations.
//!
//! This is the recommended pattern for interactive UIs:
//! 1. Define base styles with `View::style()`
//! 2. Add state overrides with `hover_style()`, `focused_style()`, etc.
//! 3. Configure transitions with `transition()`
//! 4. Renderer handles all state management and animation automatically
//!
//! Controls:
//! - Mouse: Hover and click buttons
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::{
    AlignItems, Color, FlexDirection, JustifyContent, LayoutError, Renderer, Style, StyleOverride,
    Transition, View, ViewTree,
};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// Color palette
const BG_DARK: Color = Color::new(0.08, 0.08, 0.12, 1.0);
const CARD_BG: Color = Color::new(0.12, 0.12, 0.18, 1.0);

const BLUE: Color = Color::new(0.23, 0.51, 0.96, 1.0);
const BLUE_LIGHT: Color = Color::new(0.38, 0.64, 0.98, 1.0);
const BLUE_DARK: Color = Color::new(0.15, 0.40, 0.85, 1.0);

const GREEN: Color = Color::new(0.22, 0.78, 0.45, 1.0);
const GREEN_LIGHT: Color = Color::new(0.34, 0.85, 0.56, 1.0);
const GREEN_DARK: Color = Color::new(0.15, 0.65, 0.35, 1.0);

const PURPLE: Color = Color::new(0.58, 0.35, 0.93, 1.0);
const PURPLE_LIGHT: Color = Color::new(0.70, 0.50, 0.96, 1.0);
const PURPLE_DARK: Color = Color::new(0.45, 0.25, 0.80, 1.0);

const ORANGE: Color = Color::new(0.96, 0.52, 0.20, 1.0);
const ORANGE_LIGHT: Color = Color::new(0.98, 0.65, 0.38, 1.0);
const ORANGE_DARK: Color = Color::new(0.85, 0.40, 0.12, 1.0);

const FOCUS_RING: Color = Color::new(0.40, 0.70, 1.0, 1.0);
const TEXT_WHITE: Color = Color::new(1.0, 1.0, 1.0, 1.0);
const TEXT_MUTED: Color = Color::new(0.6, 0.6, 0.7, 1.0);

/// Creates an interactive button with hover/focus/pressed/selected/disabled states.
fn create_button(label: &str, base_color: Color, hover_color: Color, pressed_color: Color) -> View {
    View::new()
        .style(
            Style::new()
                .width(140.0)
                .height(48.0)
                .background(base_color)
                .corner_radius(8.0)
                .shadow(8.0, Color::new(0.0, 0.0, 0.0, 0.3), [0.0, 4.0])
                .center(),
        )
        // Hover: lighten and lift
        .hover_style(
            StyleOverride::new()
                .background(hover_color)
                .shadow(12.0, Color::new(0.0, 0.0, 0.0, 0.4), [0.0, 6.0])
                .translation(0.0, -2.0),
        )
        // Focus: add focus ring
        .focused_style(StyleOverride::new().outline(2.0, FOCUS_RING))
        // Pressed: darken and push down
        .pressed_style(
            StyleOverride::new()
                .background(pressed_color)
                .shadow(4.0, Color::new(0.0, 0.0, 0.0, 0.2), [0.0, 2.0])
                .translation(0.0, 1.0)
                .scale(0.98),
        )
        // Selected: add border indicator
        .selected_style(
            StyleOverride::new()
                .border(3.0, TEXT_WHITE)
                .shadow(12.0, base_color.with_alpha(0.5), [0.0, 0.0]),
        )
        // Disabled: reduce opacity and desaturate
        .disabled_style(StyleOverride::new().opacity(0.5).saturation(0.3))
        // Smooth transitions for all states
        .transition(Transition::SMOOTH)
        // Add text label as child
        .child(View::new().text(label).font_size(16.0).text_color(TEXT_WHITE))
}

/// Creates a card with hover effect.
fn create_hover_card(title: &str, description: &str) -> View {
    View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(120.0)
                .background(CARD_BG)
                .corner_radius(12.0)
                .padding(16.0)
                .column()
                .gap(8.0)
                .shadow(4.0, Color::new(0.0, 0.0, 0.0, 0.2), [0.0, 2.0]),
        )
        .hover_style(
            StyleOverride::new()
                .background(Color::new(0.16, 0.16, 0.22, 1.0))
                .shadow(16.0, Color::new(0.0, 0.0, 0.0, 0.4), [0.0, 8.0])
                .translation(0.0, -4.0),
        )
        .transition(Transition::SNAPPY)
        .children([
            View::new()
                .text(title)
                .font_size(18.0)
                .text_color(TEXT_WHITE),
            View::new()
                .text(description)
                .font_size(14.0)
                .text_color(TEXT_MUTED),
        ])
}

/// Creates the main UI layout.
fn create_ui(width: f32, height: f32) -> Result<ViewTree, LayoutError> {
    let button1 = create_button("Primary", BLUE, BLUE_LIGHT, BLUE_DARK).key("btn-1");
    let button2 = create_button("Success", GREEN, GREEN_LIGHT, GREEN_DARK).key("btn-2");
    let button3 = create_button("Special", PURPLE, PURPLE_LIGHT, PURPLE_DARK).key("btn-3");
    let button4 = create_button("Warning", ORANGE, ORANGE_LIGHT, ORANGE_DARK).key("btn-4");

    let root = View::new()
        .style(
            Style::new()
                .width(width)
                .height(height)
                .background(BG_DARK)
                .column()
                .align(AlignItems::Center)
                .justify(JustifyContent::Center)
                .gap(32.0)
                .padding(32.0),
        )
        .children([
            View::new()
                .text("Interactive States Demo")
                .font_size(28.0)
                .text_color(TEXT_WHITE),
            View::new()
                .text("Hover over buttons and cards to see transitions")
                .font_size(14.0)
                .text_color(TEXT_MUTED),
            View::new()
                .style(
                    Style::new()
                        .flex_direction(FlexDirection::Row)
                        .gap(16.0)
                        .margin_vh(24.0, 0.0),
                )
                .children([button1, button2, button3, button4]),
            View::new()
                .style(
                    Style::new()
                        .flex_direction(FlexDirection::Row)
                        .gap(16.0)
                        .margin_vh(24.0, 0.0),
                )
                .children([
                    create_hover_card("Hover Card 1", "Hover to see the lift effect").key("card-1"),
                    create_hover_card("Hover Card 2", "Smooth shadow animation").key("card-2"),
                    create_hover_card("Hover Card 3", "Spring-based transitions").key("card-3"),
                ]),
        ]);

    ViewTree::new(root)
}

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    view_tree: Option<ViewTree>,
    start_time: Instant,
    last_frame: Instant,
    mouse_pos: (f32, f32),
}

impl App {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            window: None,
            renderer: None,
            view_tree: None,
            start_time: now,
            last_frame: now,
            mouse_pos: (0.0, 0.0),
        }
    }

    fn update_hover(&mut self) {
        let (Some(tree), Some(renderer)) = (&self.view_tree, &mut self.renderer) else {
            return;
        };
        // Find interactive view at cursor and update Renderer's interaction state
        let key = tree
            .interactive_key_at(self.mouse_pos.0, self.mouse_pos.1)
            .map(|s| s.to_owned());
        renderer.interaction_state_mut().set_hovered(key);
    }

    fn do_layout(&mut self) {
        let Some(renderer) = &mut self.renderer else {
            return;
        };

        let (w, h) = renderer.size();
        match create_ui(w, h) {
            Ok(mut tree) => {
                if let Err(e) = renderer.layout_view_tree(&mut tree, w, h) {
                    eprintln!("Layout error: {e}");
                    return;
                }
                renderer
                    .interaction_state_mut()
                    .init_animations_from_tree(&tree, Transition::SMOOTH);
                self.view_tree = Some(tree);
            }
            Err(e) => eprintln!("Failed to create UI: {e}"),
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window = Arc::new(
            event_loop
                .create_window(
                    WindowAttributes::default()
                        .with_title("Lumina - Interactive States Demo")
                        .with_inner_size(winit::dpi::LogicalSize::new(900, 600)),
                )
                .unwrap(),
        );
        let size = window.inner_size();

        let mut renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
        ))
        .expect("Failed to create renderer");

        let (w, h) = renderer.size();
        let mut tree = create_ui(w, h).expect("Failed to create UI");
        renderer
            .layout_view_tree(&mut tree, w, h)
            .expect("Failed to layout");

        // Initialize animation states for views with transitions
        renderer
            .interaction_state_mut()
            .init_animations_from_tree(&tree, Transition::SMOOTH);

        self.view_tree = Some(tree);
        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();

        println!("Lumina v{} - Interactive States Demo", lumina::VERSION);
        println!("Hover over buttons and cards to see smooth transitions.");
        println!("Press Q or Escape to quit.");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    if let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key {
                        event_loop.exit();
                    }
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                if let Some(renderer) = &self.renderer {
                    self.mouse_pos = renderer.to_logical(position.x as f32, position.y as f32);
                    self.update_hover();
                }
            }

            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
                self.do_layout();
            }

            WindowEvent::RedrawRequested => {
                let Some(renderer) = &mut self.renderer else {
                    return;
                };
                let Some(tree) = &self.view_tree else {
                    return;
                };

                // Tick animations with actual frame delta
                let now = Instant::now();
                let dt = now.duration_since(self.last_frame).as_secs_f32();
                self.last_frame = now;
                renderer.interaction_state_mut().update_animations(dt);

                let time = self.start_time.elapsed().as_secs_f32();

                let result = renderer
                    .frame(
                        wgpu::Color {
                            r: 0.08,
                            g: 0.08,
                            b: 0.12,
                            a: 1.0,
                        },
                        time,
                    )
                    .map(|frame| frame.animated_view_tree(tree).present());

                match result {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => eprintln!("Render error: {e}"),
                    Err(e) => eprintln!("Frame error: {e}"),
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
