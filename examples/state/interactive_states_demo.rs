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
//! 4. Let ViewTree handle all state management and animation
//!
//! Controls:
//! - Tab/Shift+Tab: Cycle focus between buttons
//! - Space/Enter: Activate focused button (shows pressed state)
//! - 1-4: Toggle selected state on buttons
//! - D: Toggle disabled state on button 4
//! - Mouse: Hover and click buttons
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::{
    AlignItems, Color, Engine, FlexDirection, JustifyContent, LayoutError, Renderer, Style,
    StyleOverride, Transition, View, ViewId, ViewTree,
};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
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
                // Center the text child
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

/// Creates the main UI layout and returns the ViewTree and button IDs.
fn create_ui(width: f32, height: f32) -> Result<(ViewTree, [ViewId; 4]), LayoutError> {
    // Create buttons and capture their IDs
    let button1 = create_button("Primary", BLUE, BLUE_LIGHT, BLUE_DARK);
    let button2 = create_button("Success", GREEN, GREEN_LIGHT, GREEN_DARK);
    let button3 = create_button("Special", PURPLE, PURPLE_LIGHT, PURPLE_DARK);
    let button4 = create_button("Warning", ORANGE, ORANGE_LIGHT, ORANGE_DARK);

    let button_ids = [button1.id(), button2.id(), button3.id(), button4.id()];

    let root = View::new()
        .style(
            Style::new()
                // Root must use explicit pixel sizes, not percentages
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
            // Title
            View::new()
                .text("Interactive States Demo")
                .font_size(28.0)
                .text_color(TEXT_WHITE),
            // Subtitle
            View::new()
                .text("Hover, click, or use keyboard to interact")
                .font_size(14.0)
                .text_color(TEXT_MUTED),
            // Button row
            View::new()
                .style(
                    Style::new()
                        .flex_direction(FlexDirection::Row)
                        .gap(16.0)
                        .margin_vh(24.0, 0.0),
                )
                .children([button1, button2, button3, button4]),
            // Cards row
            View::new()
                .style(
                    Style::new()
                        .flex_direction(FlexDirection::Row)
                        .gap(16.0)
                        .margin_vh(24.0, 0.0),
                )
                .children([
                    create_hover_card("Hover Card 1", "Hover to see the lift effect"),
                    create_hover_card("Hover Card 2", "Smooth shadow animation"),
                    create_hover_card("Hover Card 3", "Spring-based transitions"),
                ]),
            // Instructions
            View::new()
                .text("Tab/Shift+Tab: Focus | Space: Press | 1-4: Select | D: Disable")
                .font_size(12.0)
                .text_color(TEXT_MUTED),
        ]);

    let tree = ViewTree::new(root)?;
    Ok((tree, button_ids))
}

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    engine: Engine,
    view_tree: Option<ViewTree>,
    button_ids: Option<[ViewId; 4]>,
    focus_index: Option<usize>,
    start_time: Instant,
    mouse_pos: (f32, f32), // Logical coordinates
    mouse_pressed: bool,
    modifiers: ModifiersState,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            engine: Engine::new(240), // 240Hz physics for smooth animations
            view_tree: None,
            button_ids: None,
            focus_index: None,
            start_time: Instant::now(),
            mouse_pos: (0.0, 0.0),
            mouse_pressed: false,
            modifiers: ModifiersState::empty(),
        }
    }

    fn update_hover(&mut self) {
        let Some(tree) = &mut self.view_tree else {
            return;
        };
        let Some(button_ids) = &self.button_ids else {
            return;
        };

        // Find the interactive view at mouse position (bubbles up from children to parents)
        let interactive = tree.interactive_view_at(self.mouse_pos.0, self.mouse_pos.1);
        tree.set_hovered(interactive);

        // Update pressed state based on mouse
        for &id in button_ids {
            if self.mouse_pressed && interactive == Some(id) {
                tree.set_pressed(id, true);
            } else {
                tree.set_pressed(id, false);
            }
        }
    }

    fn cycle_focus(&mut self, forward: bool) {
        let Some(tree) = &mut self.view_tree else {
            return;
        };
        let Some(button_ids) = &self.button_ids else {
            return;
        };

        // Find enabled buttons
        let enabled_indices: Vec<usize> = (0..4)
            .filter(|&i| !tree.is_disabled(button_ids[i]))
            .collect();

        if enabled_indices.is_empty() {
            return;
        }

        let new_index = match self.focus_index {
            Some(current) => {
                let current_pos = enabled_indices.iter().position(|&i| i == current);
                match current_pos {
                    Some(pos) => {
                        if forward {
                            enabled_indices[(pos + 1) % enabled_indices.len()]
                        } else {
                            enabled_indices
                                [(pos + enabled_indices.len() - 1) % enabled_indices.len()]
                        }
                    }
                    None => enabled_indices[0],
                }
            }
            None => enabled_indices[0],
        };

        self.focus_index = Some(new_index);
        tree.set_focus(Some(button_ids[new_index]));
        tree.set_focus_visible(true);
    }

    fn toggle_selected(&mut self, index: usize) {
        let Some(tree) = &mut self.view_tree else {
            return;
        };
        let Some(button_ids) = &self.button_ids else {
            return;
        };

        if index < 4 {
            let id = button_ids[index];
            let is_selected = tree.is_selected(id);
            tree.set_selected(id, !is_selected);
        }
    }

    fn toggle_disabled(&mut self) {
        let Some(tree) = &mut self.view_tree else {
            return;
        };
        let Some(button_ids) = &self.button_ids else {
            return;
        };

        // Toggle disabled on button 4
        let id = button_ids[3];
        let is_disabled = tree.is_disabled(id);
        tree.set_disabled(id, !is_disabled);
    }

    fn activate_focused(&mut self) {
        let Some(tree) = &mut self.view_tree else {
            return;
        };
        let Some(button_ids) = &self.button_ids else {
            return;
        };

        if let Some(idx) = self.focus_index {
            let id = button_ids[idx];
            if !tree.is_disabled(id) {
                tree.set_pressed(id, true);
            }
        }
    }

    fn release_focused(&mut self) {
        let Some(tree) = &mut self.view_tree else {
            return;
        };
        let Some(button_ids) = &self.button_ids else {
            return;
        };

        if let Some(idx) = self.focus_index {
            tree.set_pressed(button_ids[idx], false);
        }
    }

    fn do_layout(&mut self) {
        let Some(renderer) = &mut self.renderer else {
            return;
        };

        // Rebuild UI with new size (root uses explicit pixel dimensions)
        let (w, h) = renderer.size();
        match create_ui(w, h) {
            Ok((mut tree, button_ids)) => {
                // Layout with text measurement
                if let Err(e) = renderer.layout_view_tree(&mut tree, w, h) {
                    eprintln!("Layout error: {e}");
                    return;
                }
                self.view_tree = Some(tree);
                self.button_ids = Some(button_ids);
                self.focus_index = None; // Reset focus on resize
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

        // Renderer handles GPU init, scale factor, everything
        let mut renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
        ))
        .expect("Failed to create renderer");

        // Create UI with logical viewport size
        let (w, h) = renderer.size();
        let (mut tree, button_ids) = create_ui(w, h).expect("Failed to create UI");

        // Layout with text measurement
        renderer
            .layout_view_tree(&mut tree, w, h)
            .expect("Failed to layout");

        self.button_ids = Some(button_ids);
        self.view_tree = Some(tree);
        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();

        println!("Lumina v{} - Interactive States Demo", lumina::VERSION);
        println!("Controls:");
        println!("  Tab/Shift+Tab: Cycle focus between buttons");
        println!("  Space/Enter: Activate focused button");
        println!("  1-4: Toggle selected state");
        println!("  D: Toggle disabled on button 4");
        println!("  Q/Escape: Quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state.is_pressed();
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) if pressed => {
                        event_loop.exit();
                    }
                    PhysicalKey::Code(KeyCode::Tab) if pressed => {
                        // Shift+Tab goes backwards
                        self.cycle_focus(!self.modifiers.shift_key());
                    }
                    PhysicalKey::Code(KeyCode::Space | KeyCode::Enter) => {
                        if pressed {
                            self.activate_focused();
                        } else {
                            self.release_focused();
                        }
                    }
                    PhysicalKey::Code(KeyCode::Digit1) if pressed => self.toggle_selected(0),
                    PhysicalKey::Code(KeyCode::Digit2) if pressed => self.toggle_selected(1),
                    PhysicalKey::Code(KeyCode::Digit3) if pressed => self.toggle_selected(2),
                    PhysicalKey::Code(KeyCode::Digit4) if pressed => self.toggle_selected(3),
                    PhysicalKey::Code(KeyCode::KeyD) if pressed => self.toggle_disabled(),
                    _ => {}
                }
            }

            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }

            WindowEvent::CursorMoved { position, .. } => {
                // Convert physical to logical coordinates
                if let Some(renderer) = &self.renderer {
                    self.mouse_pos = renderer.to_logical(position.x as f32, position.y as f32);
                    self.update_hover();
                }
            }

            WindowEvent::MouseInput { state, button, .. } => {
                if button == MouseButton::Left {
                    self.mouse_pressed = state == ElementState::Pressed;
                    self.update_hover();

                    // Click to focus
                    if state == ElementState::Pressed {
                        if let (Some(tree), Some(button_ids)) =
                            (&mut self.view_tree, &self.button_ids)
                        {
                            // Use interactive_view_at to find the button even when clicking on text
                            if let Some(id) =
                                tree.interactive_view_at(self.mouse_pos.0, self.mouse_pos.1)
                            {
                                if let Some(idx) = button_ids.iter().position(|&bid| bid == id) {
                                    self.focus_index = Some(idx);
                                    tree.set_focus(Some(id));
                                    tree.set_focus_visible(false); // Mouse focus doesn't show ring
                                }
                            }
                        }
                    }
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
                let Some(tree) = &mut self.view_tree else {
                    return;
                };

                // Update timing and run animation ticks
                self.engine.update_timing();
                while self.engine.consume_tick() {
                    self.engine.tick_view_tree_animations(tree);
                }

                let time = self.start_time.elapsed().as_secs_f32();

                // Render using high-level API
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
                    Ok(Ok(())) => {}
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
