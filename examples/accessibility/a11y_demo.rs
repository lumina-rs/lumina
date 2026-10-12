//! Accessibility demo — screen readers see the full view tree.
//!
//! Accessibility takes no setup of its own. `AppLoop` creates the window the
//! way AccessKit needs it, hidden until the adapter is attached, and an app
//! that hands every event to its tree (`dispatch_to_tree`) and draws it with
//! `animated_view_tree` publishes that tree to the OS each frame.
//!
//! Screen readers (VoiceOver, NVDA, Orca) will see labeled buttons and text,
//! including those of the overlay layer the Preferences button opens: a layer
//! is published beside the main tree, and while it traps focus the tree
//! beneath it is out of reach for the screen reader as it is for the keyboard.
//!
//! Controls:
//! - Tab: Move focus between buttons
//! - Space/Enter, or a screen reader's activation: press the focused button
//! - Q/Escape: Quit

use std::cell::Cell;
use std::rc::Rc;

use lumina::api::Color;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::layout::{OverlayLayer, RenderTransform};
use lumina::{Radius, Role, Space, Style, TextTier, View, ViewTree};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

/// Whether the preferences dialog is open. The buttons write it; the frame
/// loop turns it into an overlay layer.
type DialogOpen = Rc<Cell<bool>>;

fn button(label: &'static str, key: &'static str, background: Color) -> View {
    View::new()
        .text(label)
        .text_tier(TextTier::Control)
        .text_color(Color::WHITE)
        .label(label)
        .role(Role::Button)
        .key(key)
        .focusable(true)
        .style(
            Style::new()
                .width(200.0)
                .height(44.0)
                // 44 - 2 × 12 leaves exactly one 16px line of text.
                .padding(Space::Px(12.0))
                .background(background)
                .corner_radius(Radius::Lg),
        )
}

fn build_ui(dialog: &DialogOpen) -> View {
    View::new()
        .label("Accessibility Demo")
        .role(Role::Main)
        .style(
            Style::new()
                .width_fraction(1.0)
                .height_fraction(1.0)
                .padding(Space::Xl)
                .gap(Space::Lg)
                .column()
                .background(Color::srgba(0.1, 0.1, 0.15, 1.0)),
        )
        .child(
            View::new()
                .text("Welcome to Lumina")
                .text_tier(TextTier::Title)
                .text_color(Color::WHITE)
                .label("Welcome to Lumina")
                .role(Role::Heading { level: 1 })
                .key("heading")
                .style(
                    Style::new()
                        .height(48.0)
                        .padding(Space::Md)
                        .background(Color::srgba(0.2, 0.2, 0.3, 1.0))
                        .corner_radius(Radius::Lg),
                ),
        )
        .child(button(
            "Submit Form",
            "submit-btn",
            Color::srgba(0.3, 0.6, 0.9, 1.0),
        ))
        .child(button(
            "Cancel",
            "cancel-btn",
            Color::srgba(0.5, 0.5, 0.5, 1.0),
        ))
        .child(
            button(
                "Preferences",
                "preferences-btn",
                Color::srgba(0.35, 0.35, 0.45, 1.0),
            )
            .on_click({
                let dialog = dialog.clone();
                move || dialog.set(true)
            }),
        )
        .child(
            View::new()
                .text("Status: Ready")
                .text_tier(TextTier::Body)
                .text_color(Color::srgba(0.7, 0.7, 0.7, 1.0))
                .label("Status: Ready")
                .role(Role::Label)
                .key("status")
                .style(
                    Style::new()
                        .height(32.0)
                        .padding(Space::Md)
                        .background(Color::srgba(0.15, 0.15, 0.2, 1.0))
                        .corner_radius(Radius::Sm),
                ),
        )
}

/// The preferences dialog, laid out in its own tree as an overlay layer's
/// content. Its own key scope: `close-btn` here is a different node from any
/// key of the main tree.
fn build_dialog(dialog: &DialogOpen) -> View {
    View::new()
        .label("Preferences")
        .role(Role::Dialog)
        .key("preferences-dialog")
        .style(
            Style::new()
                .width_fraction(1.0)
                .height_fraction(1.0)
                .padding(Space::Xl)
                .gap(Space::Lg)
                .column()
                .background(Color::srgba(0.18, 0.18, 0.24, 1.0))
                .corner_radius(Radius::Xl),
        )
        .child(
            View::new()
                .text("Preferences")
                .text_tier(TextTier::Heading)
                .text_color(Color::WHITE)
                .label("Preferences")
                .role(Role::Heading { level: 2 })
                .key("dialog-heading")
                .style(Style::new().height(32.0)),
        )
        .child(
            button("Close", "close-btn", Color::srgba(0.3, 0.6, 0.9, 1.0)).on_click({
                let dialog = dialog.clone();
                move || dialog.set(false)
            }),
        )
}

/// Whether the preferences layer is open or opening.
fn dialog_shown(tree: &ViewTree) -> bool {
    tree.overlay("preferences")
        .is_some_and(|layer| !layer.is_closing)
}

/// Opens or closes the preferences layer to match the flag the buttons write.
///
/// A manually-managed layer: it is laid out at its own box and placed by its
/// tree transform, which is where its published bounds come from too.
fn sync_dialog(tree: &mut ViewTree, dialog: &DialogOpen, viewport: (f32, f32)) {
    const SIZE: (f32, f32) = (320.0, 180.0);
    match (dialog.get(), dialog_shown(tree)) {
        (true, false) => {
            let mut content = match ViewTree::new(build_dialog(dialog)) {
                Ok(content) => content,
                Err(e) => {
                    // Withdrawn: a request left standing keeps `is_animating`
                    // true, rendering every frame for a dialog that never opens.
                    eprintln!("could not build the preferences dialog: {e}");
                    dialog.set(false);
                    return;
                }
            };
            content.set_transform(RenderTransform::with_offset(
                (viewport.0 - SIZE.0) / 2.0,
                (viewport.1 - SIZE.1) / 2.0,
            ));
            tree.set_overlay(
                OverlayLayer::new("preferences", content)
                    .layout_size(SIZE.0, SIZE.1)
                    .as_modal(0.5),
            );
        }
        (false, true) => {
            tree.close_overlay("preferences");
        }
        _ => {}
    }
}

struct A11yDemo {
    tree: ViewTree,
    dialog: DialogOpen,
    /// Whether an overlay's entry or exit spring is still running.
    animating: bool,
}

impl App for A11yDemo {
    /// A dialog the buttons asked for that the tree does not show yet is
    /// owed a frame too: a screen reader's activation is performed inside a
    /// frame, after that frame synced the dialog, and no input follows it.
    fn is_animating(&self) -> bool {
        self.animating || self.dialog.get() != dialog_shown(&self.tree)
    }

    fn view_tree(&self) -> Option<&ViewTree> {
        Some(&self.tree)
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let WindowEvent::KeyboardInput { event: key, .. } = event
            && key.state.is_pressed()
            && let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = key.physical_key
        {
            cx.exit();
        }
        cx.renderer.dispatch_to_tree(&mut self.tree, event);
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        // Buttons only write the flag; the layer opens here, after the pass
        // that wrote it.
        sync_dialog(&mut self.tree, &self.dialog, (frame.width, frame.height));
        // Entry and exit springs: a settled exit drops the layer here. The
        // pacer sleeps between interactions, so the first frame after a pause
        // reports the whole pause as dt; the cap keeps that frame from
        // settling an entry spring in one step.
        self.animating = self.tree.update_overlay_animations(frame.dt.min(0.1));

        let clear = wgpu::Color {
            r: 0.05,
            g: 0.05,
            b: 0.08,
            a: 1.0,
        };
        frame
            .renderer
            .frame(clear, frame.time)?
            .animated_view_tree(&mut self.tree)
            .present()?;
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    println!("Lumina A11y Demo");
    println!("Open Accessibility Inspector or a screen reader to see the view tree.");
    println!("Press Tab to move focus, Space to press, Q/Escape to quit.");
    println!("Preferences opens an overlay layer that traps focus.");

    let dialog: DialogOpen = Rc::new(Cell::new(false));
    let tree = ViewTree::new(build_ui(&dialog)).expect("Failed to create ViewTree");
    AppLoop::new("Lumina A11y Demo")
        .size(600, 400)
        .run(A11yDemo {
            tree,
            dialog,
            animating: false,
        })
        .expect("event loop failed");
}
