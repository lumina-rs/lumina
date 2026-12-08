//! Multiple ViewTree Demo - Modal Dialog with Layered UI
//!
//! This example demonstrates Lumina's multiple ViewTree support for layered UIs:
//!
//! - **Multiple ViewTrees**: Separate trees for main UI and modal overlay
//! - **Accumulating API**: repeated `animated_view_tree()` calls compose layers
//! - **Z-Index Ordering**: Modal renders on top via explicit z-index
//! - **Active-Tree Input Routing**: Pointer and modal events route to the active tree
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
//!     .animated_view_tree(&main_tree)  // z: 0 (background)
//!     .quads(&[scrim])                      // z: 500 (scrim)
//!     .animated_view_tree(&modal_tree)  // z: 1000+ (overlay)
//!     .present()?;
//! ```
//!
//! Controls:
//! - M: Toggle modal
//! - Confirm / Cancel / Escape: Dismiss modal
//! - Click buttons to trigger actions
//! - Q: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::{
    AlignItems, Color, JustifyContent, Quad, Radius, Renderer, Space, Style, StyleOverride,
    TextTier, View, ViewId, ViewTree,
};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// Colors
// ============================================================================

const BG: Color = Color::rgb(20, 20, 31);
const CARD: Color = Color::rgb(36, 36, 46);
const CARD_HOVER: Color = Color::rgb(46, 46, 56);
const TEXT: Color = Color::rgb(242, 242, 247);
const TEXT_DIM: Color = Color::rgb(140, 140, 158);
const ACCENT: Color = Color::rgb(89, 140, 242);
const ACCENT_HOVER: Color = Color::rgb(115, 166, 250);
const MODAL_BG: Color = Color::rgb(41, 41, 51);
const SCRIM: Color = Color::rgba(0, 0, 0, 153);

// ============================================================================
// UI Builders
// ============================================================================

/// Builds a simple button view.
fn build_button(key: &'static str, label: &str) -> View {
    View::new()
        .key(key)
        .style(
            Style::new()
                .background(CARD)
                .padding(Space::Lg)
                .corner_radius(Radius::Lg)
                .border(1.0, ACCENT.with_alpha(0.3)),
        )
        .hover_style(StyleOverride::new().background(CARD_HOVER))
        .child(
            View::new()
                .text(label)
                .text_tier(TextTier::Control)
                .text_color(TEXT),
        )
}

/// Builds the main application UI tree.
fn build_main_ui(w: f32, h: f32, last_action: &str) -> (View, ViewId, ViewId, ViewId) {
    let btn1 = build_button("main-action-1", "Action 1");
    let btn2 = build_button("main-action-2", "Action 2");
    let btn_modal = build_button("main-open-modal", "Open Modal (M)");

    let id1 = btn1.id();
    let id2 = btn2.id();
    let id_modal = btn_modal.id();

    let status_pill = View::new()
        .style(
            Style::new()
                .background(CARD)
                .padding_vh(Space::Sm, Space::Lg)
                .corner_radius(Radius::Lg)
                .border(1.0, TEXT_DIM.with_alpha(0.25)),
        )
        .child(
            View::new()
                .text(format!("Last action: {last_action}"))
                .text_tier(TextTier::Callout)
                .text_color(TEXT),
        );

    let root = View::new()
        .style(
            Style::new()
                .width(w)
                .height(h)
                .background(BG)
                .column()
                .align(AlignItems::Center)
                .justify(JustifyContent::Center)
                .gap(Space::Xl),
        )
        // Title
        .child(
            View::new()
                .text("Multiple ViewTree Demo")
                .text_tier(TextTier::Title)
                .text_color(TEXT),
        )
        // Description
        .child(
            View::new()
                .text("M: Toggle modal | Click buttons | Q: Quit")
                .text_tier(TextTier::Caption)
                .text_color(TEXT_DIM),
        )
        // Action buttons row
        .child(
            View::new()
                .style(Style::new().row().gap(Space::Lg))
                .children([btn1, btn2, btn_modal]),
        )
        // Live action feedback
        .child(status_pill);

    (root, id1, id2, id_modal)
}

/// Builds a modal dialog.
/// The modal tree uses a full-viewport root that centers the dialog.
fn build_modal(w: f32, h: f32) -> (View, ViewId, ViewId) {
    // Cancel button
    let cancel_btn = View::new()
        .key("modal-cancel")
        .style(
            Style::new()
                .background(CARD)
                .padding_vh(Space::Lg, Space::Xl)
                .corner_radius(Radius::Lg)
                .border(1.0, TEXT_DIM.with_alpha(0.3)),
        )
        .hover_style(StyleOverride::new().background(CARD_HOVER))
        .child(
            View::new()
                .text("Cancel")
                .text_tier(TextTier::Control)
                .text_color(TEXT),
        );

    // Confirm button
    let confirm_btn = View::new()
        .key("modal-confirm")
        .style(
            Style::new()
                .background(ACCENT)
                .padding_vh(Space::Lg, Space::Xl)
                .corner_radius(Radius::Lg),
        )
        .hover_style(StyleOverride::new().background(ACCENT_HOVER))
        .child(
            View::new()
                .text("Confirm")
                .text_tier(TextTier::Control)
                .text_color(Color::WHITE),
        );

    let cancel_id = cancel_btn.id();
    let confirm_id = confirm_btn.id();

    // Modal dialog box
    let dialog = View::new()
        .style(
            Style::new()
                .width(420.0)
                .height(250.0)
                .z_index(1000.0)
                .background(MODAL_BG)
                .corner_radius(Radius::Px(16.0))
                .shadow(24.0, Color::srgba(0.0, 0.0, 0.0, 0.4), [0.0, 8.0])
                .border(1.0, ACCENT.with_alpha(0.2))
                .column()
                .align(AlignItems::Center)
                .justify(JustifyContent::SpaceBetween)
                .padding(Space::Xl),
        )
        // Modal header
        .child(
            View::new()
                .text("Modal Dialog")
                .text_tier(TextTier::Subtitle)
                .text_color(TEXT),
        )
        // Modal content
        .child(
            View::new()
                .text("This modal is rendered in a separate ViewTree.\nClick Confirm/Cancel, or press Escape or M to dismiss.")
                .text_tier(TextTier::Body)
                .text_color(TEXT_DIM),
        )
        // Modal buttons row
        .child(
            View::new()
                .style(Style::new().row().gap(Space::Lg))
                .children([cancel_btn, confirm_btn]),
        );

    // Root container centers the dialog
    let root = View::new()
        .style(
            Style::new().width(w).height(h).center(), // Centers child both horizontally and vertically
        )
        .child(dialog);

    (root, cancel_id, confirm_id)
}

// ============================================================================
// Application
// ============================================================================

/// Lays out `tree`, measuring text when a measurer is available.
#[cfg(feature = "text")]
fn layout_tree(renderer: &mut lumina::Renderer, tree: &mut ViewTree, w: f32, h: f32) {
    if let Some(text_renderer) = renderer.compositor_mut().text_renderer_mut() {
        let _ = tree.compute_layout_with_text(w, h, text_renderer);
    } else {
        let _ = tree.compute_layout(w, h);
    }
}

/// Lays out `tree` without text measurement.
#[cfg(not(feature = "text"))]
fn layout_tree(_renderer: &mut lumina::Renderer, tree: &mut ViewTree, w: f32, h: f32) {
    let _ = tree.compute_layout(w, h);
}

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
    last_action: String,
    action_count: u32,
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
            last_action: "None yet".to_string(),
            action_count: 0,
        }
    }

    fn record_action(&mut self, action: &str) {
        self.action_count += 1;
        self.last_action = format!("{action} (#{})", self.action_count);
        self.rebuild_main();
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn open_modal(&mut self) {
        if !self.modal_open {
            self.modal_open = true;
            self.active_tree = ActiveTree::Modal;
            if let Some(renderer) = &mut self.renderer {
                renderer.interaction_state_mut().set_hovered(None::<&str>);
            }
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
            if let Some(renderer) = &mut self.renderer {
                renderer.interaction_state_mut().set_hovered(None::<&str>);
            }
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
        let scale = renderer.scale_factor();
        let (view, id1, id2, id_modal) = build_main_ui(w, h, &self.last_action);
        self.main_btn1 = Some(id1);
        self.main_btn2 = Some(id2);
        self.main_open_modal = Some(id_modal);

        if let Ok(mut tree) = ViewTree::new(view) {
            tree.set_scale_factor(scale);
            layout_tree(renderer, &mut tree, w, h);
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
        let scale = renderer.scale_factor();
        let (view, cancel_id, confirm_id) = build_modal(w, h);
        self.modal_cancel = Some(cancel_id);
        self.modal_confirm = Some(confirm_id);

        if let Ok(mut tree) = ViewTree::new(view) {
            tree.set_scale_factor(scale);
            layout_tree(renderer, &mut tree, w, h);
            self.modal_tree = Some(tree);
        }
    }

    fn render(&mut self) {
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        let Some(main_tree) = &mut self.main_tree else {
            return;
        };

        let time = self.start_time.elapsed().as_secs_f64();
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

            if let Some(modal_tree) = &mut self.modal_tree {
                // Layered rendering: each call accumulates one tree
                renderer.frame(clear, time).map(|frame| {
                    frame
                        .animated_view_tree(main_tree) // Layer 0: main UI
                        .quads(&[scrim]) // Layer 500: scrim
                        .animated_view_tree(modal_tree) // Layer 1000+: modal
                        .present()
                })
            } else {
                renderer
                    .frame(clear, time)
                    .map(|frame| frame.animated_view_tree(main_tree).present())
            }
        } else {
            // Single tree - same verb, one call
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
                        println!("Modal: Cancel clicked");
                        self.close_modal();
                        self.record_action("Modal canceled");
                    } else if hit == self.modal_confirm {
                        println!("Modal: Confirm clicked");
                        self.close_modal();
                        self.record_action("Modal confirmed");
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
                        self.record_action("Action 1 clicked");
                    } else if hit == self.main_btn2 {
                        println!("Action 2 clicked");
                        self.record_action("Action 2 clicked");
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
            Renderer::from_arc_window(window.clone(), size.width, size.height, event_loop)
                .await
                .expect("Failed to create renderer")
        });

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.rebuild_main();

        println!("Multiple ViewTree Demo");
        println!("  M                         - Toggle modal");
        println!("  Confirm / Cancel / Escape - Dismiss modal");
        println!("  Q                         - Quit");
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match &event {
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
                if let Some(renderer) = &mut self.renderer {
                    self.cursor_pos = renderer.to_logical(position.x as f32, position.y as f32);
                    // Route hover updates to the active tree so hover styles stay live.
                    let active = match self.active_tree {
                        ActiveTree::Modal => self.modal_tree.as_mut(),
                        ActiveTree::Main => self.main_tree.as_mut(),
                    };
                    if let Some(tree) = active {
                        renderer.dispatch_event(tree, &event);
                    }
                }

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.interaction_state_mut().set_hovered(None::<&str>);
                }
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
            WindowEvent::KeyboardInput { event: key, .. } => {
                if key.state == ElementState::Pressed {
                    match key.physical_key {
                        PhysicalKey::Code(KeyCode::KeyQ) => event_loop.exit(),
                        PhysicalKey::Code(KeyCode::Escape) => {
                            if self.modal_open {
                                self.close_modal();
                                self.record_action("Modal dismissed (Escape)");
                            }
                        }
                        PhysicalKey::Code(KeyCode::KeyM) => {
                            if self.modal_open {
                                self.close_modal();
                                self.record_action("Modal closed (M)");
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
