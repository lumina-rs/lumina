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

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::Cell;
use std::rc::Rc;

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{
    AlignItems, Color, CursorStyle, JustifyContent, Quad, Radius, Renderer, Space, Style,
    StyleOverride, TextTier, View, ViewTree,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

#[derive(Clone, Copy)]
enum UiAction {
    Action1,
    Action2,
    OpenModal,
    CancelModal,
    ConfirmModal,
}

type PendingAction = Rc<Cell<Option<UiAction>>>;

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

/// Builds a focusable, pressable button view routed through `dispatch_to_tree`.
fn build_button(key: &'static str, label: &str, action: UiAction, pending: &PendingAction) -> View {
    let slot = Rc::clone(pending);
    View::new()
        .key(key)
        .focusable(true)
        .on_click(move || slot.set(Some(action)))
        .style(
            Style::new()
                .background(CARD)
                .padding(Space::Lg)
                .corner_radius(Radius::Lg)
                .border(1.0, ACCENT.with_alpha(0.3))
                .cursor(CursorStyle::Pointer),
        )
        .hover_style(StyleOverride::new().background(CARD_HOVER))
        .focused_style(StyleOverride::new().outline(2.0, ACCENT))
        .pressed_style(StyleOverride::new().scale(0.96).background(CARD_HOVER))
        .child(
            View::new()
                .text(label)
                .text_tier(TextTier::Control)
                .text_color(TEXT),
        )
}

/// Builds the main application UI tree.
fn build_main_ui(w: f32, h: f32, last_action: &str, pending: &PendingAction) -> View {
    let btn1 = build_button("main-action-1", "Action 1", UiAction::Action1, pending);
    let btn2 = build_button("main-action-2", "Action 2", UiAction::Action2, pending);
    let btn_modal = build_button(
        "main-open-modal",
        "Open Modal (M)",
        UiAction::OpenModal,
        pending,
    );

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

    View::new()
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
        .child(
            View::new()
                .text("Multiple ViewTree Demo")
                .text_tier(TextTier::Title)
                .text_color(TEXT),
        )
        .child(
            View::new()
                .text("M: Toggle modal | Tab / Enter / Click buttons | Q: Quit")
                .text_tier(TextTier::Caption)
                .text_color(TEXT_DIM),
        )
        .child(
            View::new()
                .style(Style::new().row().gap(Space::Lg))
                .children([btn1, btn2, btn_modal]),
        )
        .child(status_pill)
}

/// Builds a modal dialog.
/// The modal tree uses a full-viewport root that centers the dialog.
fn build_modal(w: f32, h: f32, pending: &PendingAction) -> View {
    let cancel_slot = Rc::clone(pending);
    let cancel_btn = View::new()
        .key("modal-cancel")
        .focusable(true)
        .on_click(move || cancel_slot.set(Some(UiAction::CancelModal)))
        .style(
            Style::new()
                .background(CARD)
                .padding_vh(Space::Lg, Space::Xl)
                .corner_radius(Radius::Lg)
                .border(1.0, TEXT_DIM.with_alpha(0.3))
                .cursor(CursorStyle::Pointer),
        )
        .hover_style(StyleOverride::new().background(CARD_HOVER))
        .focused_style(StyleOverride::new().outline(2.0, ACCENT))
        .pressed_style(StyleOverride::new().scale(0.96))
        .child(
            View::new()
                .text("Cancel")
                .text_tier(TextTier::Control)
                .text_color(TEXT),
        );

    let confirm_slot = Rc::clone(pending);
    let confirm_btn = View::new()
        .key("modal-confirm")
        .focusable(true)
        .on_click(move || confirm_slot.set(Some(UiAction::ConfirmModal)))
        .style(
            Style::new()
                .background(ACCENT)
                .padding_vh(Space::Lg, Space::Xl)
                .corner_radius(Radius::Lg)
                .cursor(CursorStyle::Pointer),
        )
        .hover_style(StyleOverride::new().background(ACCENT_HOVER))
        .focused_style(StyleOverride::new().outline(2.0, Color::WHITE))
        .pressed_style(StyleOverride::new().scale(0.96))
        .child(
            View::new()
                .text("Confirm")
                .text_tier(TextTier::Control)
                .text_color(Color::WHITE),
        );

    let dialog = View::new()
        .style(
            Style::new()
                .width(420.0)
                .height(250.0)
                .z_index(1000.0)
                .background(MODAL_BG)
                .corner_radius(Radius::Xl)
                .shadow(24.0, Color::srgba(0.0, 0.0, 0.0, 0.4), [0.0, 8.0])
                .border(1.0, ACCENT.with_alpha(0.2))
                .column()
                .align(AlignItems::Center)
                .justify(JustifyContent::SpaceBetween)
                .padding(Space::Xl),
        )
        .child(
            View::new()
                .text("Modal Dialog")
                .text_tier(TextTier::Subtitle)
                .text_color(TEXT),
        )
        .child(
            View::new()
                .text("This modal is rendered in a separate ViewTree.\nClick Confirm/Cancel, press Tab + Enter, or Escape / M to dismiss.")
                .text_tier(TextTier::Body)
                .text_color(TEXT_DIM),
        )
        .child(
            View::new()
                .style(Style::new().row().gap(Space::Lg))
                .children([cancel_btn, confirm_btn]),
        );

    View::new()
        .style(Style::new().width(w).height(h).center())
        .child(dialog)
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

struct MultiViewTreeDemo {
    main_tree: Option<ViewTree>,
    modal_tree: Option<ViewTree>,
    pending_action: PendingAction,
    modal_open: bool,
    active_tree: ActiveTree,
    last_action: String,
    action_count: u32,
}

impl MultiViewTreeDemo {
    fn new() -> Self {
        Self {
            main_tree: None,
            modal_tree: None,
            pending_action: Rc::new(Cell::new(None)),
            modal_open: false,
            active_tree: ActiveTree::Main,
            last_action: "None yet".to_string(),
            action_count: 0,
        }
    }

    fn record_action(&mut self, action: &str, renderer: &mut Renderer) {
        self.action_count += 1;
        self.last_action = format!("{action} (#{})", self.action_count);
        self.rebuild_main(renderer);
    }

    fn open_modal(&mut self, renderer: &mut Renderer) {
        if !self.modal_open {
            self.modal_open = true;
            self.active_tree = ActiveTree::Modal;
            renderer.interaction_state_mut().set_hovered(None::<&str>);
            self.rebuild_modal(renderer);
        }
    }

    fn close_modal(&mut self, renderer: &mut Renderer) {
        if self.modal_open {
            self.modal_open = false;
            self.active_tree = ActiveTree::Main;
            self.modal_tree = None;
            renderer.interaction_state_mut().set_hovered(None::<&str>);
        }
    }

    fn rebuild_main(&mut self, renderer: &mut Renderer) {
        let (w, h) = renderer.size();
        let scale = renderer.scale_factor();
        let view = build_main_ui(w, h, &self.last_action, &self.pending_action);

        if let Some(tree) = &mut self.main_tree {
            let _ = tree.set_root(view);
            tree.set_scale_factor(scale);
            layout_tree(renderer, tree, w, h);
        } else if let Ok(mut tree) = ViewTree::new(view) {
            tree.set_scale_factor(scale);
            layout_tree(renderer, &mut tree, w, h);
            self.main_tree = Some(tree);
        }
    }

    fn rebuild_modal(&mut self, renderer: &mut Renderer) {
        if !self.modal_open {
            return;
        }
        let (w, h) = renderer.size();
        let scale = renderer.scale_factor();
        let view = build_modal(w, h, &self.pending_action);

        if let Some(tree) = &mut self.modal_tree {
            let _ = tree.set_root(view);
            tree.set_scale_factor(scale);
            layout_tree(renderer, tree, w, h);
        } else if let Ok(mut tree) = ViewTree::new(view) {
            tree.set_scale_factor(scale);
            layout_tree(renderer, &mut tree, w, h);
            self.modal_tree = Some(tree);
        }
    }
}

impl App for MultiViewTreeDemo {
    fn on_ready(&mut self, renderer: &mut Renderer) -> Result<(), RenderError> {
        self.rebuild_main(renderer);

        println!("Multiple ViewTree Demo");
        println!("  M                         - Toggle modal");
        println!("  Confirm / Cancel / Escape - Dismiss modal");
        println!("  Q                         - Quit");
        Ok(())
    }

    fn view_tree(&self) -> Option<&ViewTree> {
        if self.modal_open {
            self.modal_tree.as_ref()
        } else {
            self.main_tree.as_ref()
        }
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::Resized(_) => {
                self.rebuild_main(cx.renderer);
                if self.modal_open {
                    self.rebuild_modal(cx.renderer);
                }
            }
            WindowEvent::CursorLeft { .. } => {
                cx.renderer
                    .interaction_state_mut()
                    .set_hovered(None::<&str>);
                cx.request_frame();
            }
            WindowEvent::KeyboardInput { event: key, .. } if key.state.is_pressed() => {
                match key.physical_key {
                    PhysicalKey::Code(KeyCode::KeyQ) => {
                        cx.exit();
                        return;
                    }
                    PhysicalKey::Code(KeyCode::Escape) if self.modal_open => {
                        self.close_modal(cx.renderer);
                        self.record_action("Modal dismissed (Escape)", cx.renderer);
                        cx.request_frame();
                        return;
                    }
                    PhysicalKey::Code(KeyCode::KeyM) => {
                        if self.modal_open {
                            self.close_modal(cx.renderer);
                            self.record_action("Modal closed (M)", cx.renderer);
                        } else {
                            self.open_modal(cx.renderer);
                        }
                        cx.request_frame();
                        return;
                    }
                    _ => {}
                }
            }
            _ => {}
        }

        let active = match self.active_tree {
            ActiveTree::Modal => self.modal_tree.as_mut(),
            ActiveTree::Main => self.main_tree.as_mut(),
        };
        if let Some(tree) = active
            && cx.renderer.dispatch_to_tree(tree, event)
        {
            cx.request_frame();
        }

        if let Some(action) = self.pending_action.take() {
            match action {
                UiAction::Action1 => {
                    println!("Action 1 triggered");
                    self.record_action("Action 1", cx.renderer);
                }
                UiAction::Action2 => {
                    println!("Action 2 triggered");
                    self.record_action("Action 2", cx.renderer);
                }
                UiAction::OpenModal => {
                    println!("Open modal triggered");
                    self.open_modal(cx.renderer);
                }
                UiAction::CancelModal => {
                    println!("Modal: Cancel triggered");
                    self.close_modal(cx.renderer);
                    self.record_action("Modal canceled", cx.renderer);
                }
                UiAction::ConfirmModal => {
                    println!("Modal: Confirm triggered");
                    self.close_modal(cx.renderer);
                    self.record_action("Modal confirmed", cx.renderer);
                }
            }
            cx.request_frame();
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let Some(main_tree) = &mut self.main_tree else {
            return Ok(());
        };

        let clear = wgpu::Color {
            r: BG.linear_r() as f64,
            g: BG.linear_g() as f64,
            b: BG.linear_b() as f64,
            a: 1.0,
        };

        if self.modal_open {
            // Create scrim quad at z=500 (between main tree z=0 and modal z=1000)
            let scrim = Quad::new()
                .at(0.0, 0.0)
                .z(500.0)
                .size(frame.width, frame.height)
                .background(SCRIM);

            if let Some(modal_tree) = &mut self.modal_tree {
                // Layered rendering: each call accumulates one tree
                frame
                    .renderer
                    .frame(clear, frame.time)?
                    .animated_view_tree(main_tree) // Layer 0: main UI
                    .quads(&[scrim]) // Layer 500: scrim
                    .animated_view_tree(modal_tree) // Layer 1000+: modal
                    .present()?;
            } else {
                frame
                    .renderer
                    .frame(clear, frame.time)?
                    .animated_view_tree(main_tree)
                    .present()?;
            }
        } else {
            // Single tree - same verb, one call
            frame
                .renderer
                .frame(clear, frame.time)?
                .animated_view_tree(main_tree)
                .present()?;
        }

        Ok(())
    }
}

fn main() {
    AppLoop::new("Multi-ViewTree Demo")
        .size(900, 600)
        .run(MultiViewTreeDemo::new())
        .expect("Event loop failed");
}
