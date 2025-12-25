//! Multiple ViewTree Demo - Modal Dialog with Layered UI
//!
//! This example demonstrates Lumina's multiple ViewTree support for layered UIs:
//!
//! - **Multiple ViewTrees**: Separate trees for main UI and modal overlay
//! - **Accumulating API**: `add_animated_view_tree()` for layer composition
//! - **Z-Index Ordering**: Modal renders on top via explicit z-index
//! - **Focus Routing**: Independent focus tracking per tree
//! - **Scrim Overlay**: Semi-transparent backdrop between layers
//!
//! ## Key API Pattern
//!
//! ```ignore
//! // Build separate ViewTrees for each layer
//! let main_tree = ViewTree::new(build_main_ui())?;
//! let modal_tree = ViewTree::new(build_modal())?;
//!
//! // Scrim quad between layers
//! let scrim = Quad::new()
//!     .at(0.0, 0.0).z(500.0)
//!     .size(w, h)
//!     .background(Color::rgba(0.0, 0.0, 0.0, 0.5));
//!
//! // Render all layers with accumulating API
//! renderer.frame(clear, time)?
//!     .add_animated_view_tree(&main_tree)  // z: 0 (background)
//!     .quads(&[scrim])                      // z: 500 (scrim)
//!     .add_animated_view_tree(&modal_tree)  // z: 1000+ (overlay)
//!     .present()?;
//! ```
//!
//! Controls:
//! - Press M to toggle modal
//! - Press Escape to close modal
//! - Click buttons to see interactions
//! - Press Q to quit

use std::sync::Arc;
use std::time::Instant;

use lumina::{
    AlignItems, Color, JustifyContent, Quad, Renderer, Style, StyleOverride, Transition, View,
    ViewId, ViewTree,
};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// Colors
// ============================================================================

const BG: Color = Color::new(0.08, 0.08, 0.12, 1.0);
const CARD: Color = Color::new(0.14, 0.14, 0.18, 1.0);
const CARD_HOVER: Color = Color::new(0.18, 0.18, 0.22, 1.0);
const TEXT: Color = Color::new(0.95, 0.95, 0.97, 1.0);
const TEXT_DIM: Color = Color::new(0.55, 0.55, 0.62, 1.0);
const ACCENT: Color = Color::new(0.35, 0.55, 0.95, 1.0);
const ACCENT_HOVER: Color = Color::new(0.45, 0.65, 0.98, 1.0);
const MODAL_BG: Color = Color::new(0.16, 0.16, 0.20, 1.0);
const SCRIM: Color = Color::new(0.0, 0.0, 0.0, 0.6);

// ============================================================================
// UI Builders
// ============================================================================

/// Builds a simple button view.
fn build_button(label: &str) -> View {
    View::new()
        .style(
            Style::new()
                .background(CARD)
                .padding(12.0)
                .corner_radius(8.0)
                .border(1.0, ACCENT.with_alpha(0.3)),
        )
        .hover_style(StyleOverride::new().background(CARD_HOVER))
        .transition(Transition::SNAPPY)
        .child(View::new().text(label).font_size(14.0).text_color(TEXT))
}

/// Builds the main application UI tree.
fn build_main_ui(
    w: f32,
    h: f32,
) -> (View, ViewId, ViewId, ViewId) {
    let btn1 = build_button("Action 1");
    let btn2 = build_button("Action 2");
    let btn_modal = build_button("Open Modal (M)");

    let id1 = btn1.id();
    let id2 = btn2.id();
    let id_modal = btn_modal.id();

    let root = View::new()
        .style(
            Style::new()
                .width(w)
                .height(h)
                .background(BG)
                .column()
                .align(AlignItems::Center)
                .justify(JustifyContent::Center)
                .gap(24.0),
        )
        // Title
        .child(
            View::new()
                .text("Multiple ViewTree Demo")
                .font_size(28.0)
                .text_color(TEXT),
        )
        // Description
        .child(
            View::new()
                .text("Press M to open modal, Escape to close")
                .font_size(16.0)
                .text_color(TEXT_DIM),
        )
        // Action buttons row
        .child(
            View::new()
                .style(Style::new().row().gap(16.0))
                .children([btn1, btn2, btn_modal]),
        );

    (root, id1, id2, id_modal)
}

/// Builds a modal dialog.
/// The modal tree uses a full-viewport root that centers the dialog.
fn build_modal(w: f32, h: f32) -> (View, ViewId, ViewId) {
    // Cancel button
    let cancel_btn = View::new()
        .style(
            Style::new()
                .background(CARD)
                .padding_edges(12.0, 24.0, 12.0, 24.0)
                .corner_radius(8.0)
                .border(1.0, TEXT_DIM.with_alpha(0.3)),
        )
        .hover_style(StyleOverride::new().background(CARD_HOVER))
        .transition(Transition::SNAPPY)
        .child(View::new().text("Cancel").font_size(14.0).text_color(TEXT));

    // Confirm button
    let confirm_btn = View::new()
        .style(
            Style::new()
                .background(ACCENT)
                .padding_edges(12.0, 24.0, 12.0, 24.0)
                .corner_radius(8.0),
        )
        .hover_style(StyleOverride::new().background(ACCENT_HOVER))
        .transition(Transition::SNAPPY)
        .child(
            View::new()
                .text("Confirm")
                .font_size(14.0)
                .text_color(Color::WHITE),
        );

    let cancel_id = cancel_btn.id();
    let confirm_id = confirm_btn.id();

    // Modal dialog box
    let dialog = View::new()
        .style(
            Style::new()
                .width(400.0)
                .height(250.0)
                .z_index(1000.0)
                .background(MODAL_BG)
                .corner_radius(16.0)
                .shadow(24.0, Color::new(0.0, 0.0, 0.0, 0.4), [0.0, 8.0])
                .border(1.0, ACCENT.with_alpha(0.2))
                .column()
                .align(AlignItems::Center)
                .justify(JustifyContent::SpaceBetween)
                .padding(24.0),
        )
        // Modal header
        .child(
            View::new()
                .text("Modal Dialog")
                .font_size(22.0)
                .text_color(TEXT),
        )
        // Modal content
        .child(
            View::new()
                .text("This modal is rendered using a separate ViewTree.\nPress Escape or click Cancel to dismiss.")
                .font_size(14.0)
                .text_color(TEXT_DIM),
        )
        // Modal buttons row
        .child(
            View::new()
                .style(Style::new().row().gap(16.0))
                .children([cancel_btn, confirm_btn]),
        );

    // Root container centers the dialog
    let root = View::new()
        .style(
            Style::new()
                .width(w)
                .height(h)
                .center(), // Centers child both horizontally and vertically
        )
        .child(dialog);

    (root, cancel_id, confirm_id)
}

// ============================================================================
// Application
// ============================================================================

/// Which tree has focus for event routing.
#[derive(Clone, Copy)]
enum ActiveTree {
    Main,
    Modal,
}

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    main_tree: Option<ViewTree>,
    modal_tree: Option<ViewTree>,
    // Button IDs for hit testing
    main_btn1: Option<ViewId>,
    main_btn2: Option<ViewId>,
    main_open_modal: Option<ViewId>,
    modal_cancel: Option<ViewId>,
    modal_confirm: Option<ViewId>,
    start_time: Instant,
    modal_open: bool,
    active_tree: ActiveTree,
    cursor_pos: (f32, f32),
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            main_tree: None,
            modal_tree: None,
            main_btn1: None,
            main_btn2: None,
            main_open_modal: None,
            modal_cancel: None,
            modal_confirm: None,
            start_time: Instant::now(),
            modal_open: false,
            active_tree: ActiveTree::Main,
            cursor_pos: (0.0, 0.0),
        }
    }

    fn open_modal(&mut self) {
        if !self.modal_open {
            self.modal_open = true;
            self.active_tree = ActiveTree::Modal;
            self.rebuild_modal();
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
    }

    fn close_modal(&mut self) {
        if self.modal_open {
            self.modal_open = false;
            self.active_tree = ActiveTree::Main;
            self.modal_tree = None;
            self.modal_cancel = None;
            self.modal_confirm = None;
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
    }

    fn rebuild_main(&mut self) {
        let Some(renderer) = &mut self.renderer else {
            return;
        };

        // Use logical size from renderer
        let (w, h) = renderer.size();
        let (view, id1, id2, id_modal) = build_main_ui(w, h);
        self.main_btn1 = Some(id1);
        self.main_btn2 = Some(id2);
        self.main_open_modal = Some(id_modal);

        if let Ok(mut tree) = ViewTree::new(view) {
            let text_renderer = renderer.compositor_mut().text_renderer_mut().unwrap();
            let _ = tree.compute_layout_with_text(w, h, text_renderer);
            self.main_tree = Some(tree);
        }
    }

    fn rebuild_modal(&mut self) {
        if !self.modal_open {
            return;
        }
        let Some(renderer) = &mut self.renderer else {
            return;
        };

        // Use logical size from renderer
        let (w, h) = renderer.size();
        let (view, cancel_id, confirm_id) = build_modal(w, h);
        self.modal_cancel = Some(cancel_id);
        self.modal_confirm = Some(confirm_id);

        if let Ok(mut tree) = ViewTree::new(view) {
            let text_renderer = renderer.compositor_mut().text_renderer_mut().unwrap();
            let _ = tree.compute_layout_with_text(w, h, text_renderer);
            self.modal_tree = Some(tree);
        }
    }

    fn update_hover(&mut self) {
        let (x, y) = self.cursor_pos;

        match self.active_tree {
            ActiveTree::Modal => {
                if let Some(tree) = &mut self.modal_tree {
                    let interactive = tree.interactive_view_at(x, y);
                    tree.set_hovered(interactive);
                }
            }
            ActiveTree::Main => {
                if let Some(tree) = &mut self.main_tree {
                    let interactive = tree.interactive_view_at(x, y);
                    tree.set_hovered(interactive);
                }
            }
        }
    }

    fn render(&mut self) {
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        let Some(main_tree) = &self.main_tree else {
            return;
        };

        let time = self.start_time.elapsed().as_secs_f32();
        let clear = wgpu::Color {
            r: BG.r as f64,
            g: BG.g as f64,
            b: BG.b as f64,
            a: 1.0,
        };

        // Use logical size from renderer for the scrim
        let (w, h) = renderer.size();

        let result = if self.modal_open {
            // Create scrim quad at z=500 (between main tree z=0 and modal z=1000)
            let scrim = Quad::new()
                .at(0.0, 0.0)
                .z(500.0)
                .size(w, h)
                .background(SCRIM);

            if let Some(modal_tree) = &self.modal_tree {
                // Use the new accumulating API for layered rendering
                renderer.frame(clear, time).map(|frame| {
                    frame
                        .add_animated_view_tree(main_tree) // Layer 0: main UI
                        .quads(&[scrim])                   // Layer 500: scrim
                        .add_animated_view_tree(modal_tree) // Layer 1000+: modal
                        .present()
                })
            } else {
                renderer
                    .frame(clear, time)
                    .map(|frame| frame.add_animated_view_tree(main_tree).present())
            }
        } else {
            // Single tree - can use either API
            renderer
                .frame(clear, time)
                .map(|frame| frame.animated_view_tree(main_tree).present())
        };

        if let Err(e) = result {
            eprintln!("Render error: {e:?}");
        }
    }

    fn handle_click(&mut self, x: f32, y: f32) {
        match self.active_tree {
            ActiveTree::Modal => {
                if let Some(modal_tree) = &self.modal_tree {
                    let hit = modal_tree.interactive_view_at(x, y);
                    if hit == self.modal_cancel {
                        println!("Cancel clicked");
                        self.close_modal();
                    } else if hit == self.modal_confirm {
                        println!("Confirm clicked");
                        self.close_modal();
                    }
                }
            }
            ActiveTree::Main => {
                if let Some(main_tree) = &self.main_tree {
                    let hit = main_tree.interactive_view_at(x, y);
                    if hit == self.main_open_modal {
                        println!("Open modal clicked");
                        self.open_modal();
                    } else if hit == self.main_btn1 {
                        println!("Action 1 clicked");
                    } else if hit == self.main_btn2 {
                        println!("Action 2 clicked");
                    }
                }
            }
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let attrs = WindowAttributes::default()
            .with_title("Multi-ViewTree Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(900, 600));

        let window = Arc::new(event_loop.create_window(attrs).unwrap());
        let size = window.inner_size();

        let renderer = pollster::block_on(async {
            Renderer::from_arc_window(window.clone(), size.width, size.height)
                .await
                .expect("Failed to create renderer")
        });

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.rebuild_main();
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
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
                self.rebuild_main();
                if self.modal_open {
                    self.rebuild_modal();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                // Use renderer's to_logical() for physical→logical conversion
                if let Some(renderer) = &self.renderer {
                    self.cursor_pos = renderer.to_logical(position.x as f32, position.y as f32);
                }
                self.update_hover();

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                self.handle_click(self.cursor_pos.0, self.cursor_pos.1);
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::KeyQ) => event_loop.exit(),
                        PhysicalKey::Code(KeyCode::Escape) => {
                            if self.modal_open {
                                self.close_modal();
                            }
                        }
                        PhysicalKey::Code(KeyCode::KeyM) => {
                            if self.modal_open {
                                self.close_modal();
                            } else {
                                self.open_modal();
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
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
