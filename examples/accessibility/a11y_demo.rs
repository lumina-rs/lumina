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
//! - Escape: Close modal dialog (when open) or quit
//! - Q: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::Cell;
use std::rc::Rc;

use lumina::api::Color;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::layout::{OverlayLayer, RenderTransform};
use lumina::{Radius, Role, Space, Style, StyleOverride, TextTier, View, ViewTree};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

/// Whether the preferences dialog is open. The buttons write it; the frame
/// loop turns it into an overlay layer.
type DialogOpen = Rc<Cell<bool>>;
/// Status message updated by button activations and reflected in the tree.
type StatusText = Rc<Cell<&'static str>>;

const FOCUS_RING: Color = Color::rgb(115, 199, 255);

fn button(
    label: &'static str,
    key: &'static str,
    background: Color,
    hover_bg: Color,
    pressed_bg: Color,
) -> View {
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
        .hover_style(StyleOverride::new().background(hover_bg))
        .focused_style(
            StyleOverride::new()
                .outline(3.0, FOCUS_RING)
                .outline_offset(2.0),
        )
        .pressed_style(StyleOverride::new().background(pressed_bg).scale(0.97))
}

fn build_ui(dialog: &DialogOpen, status: &StatusText, status_text: &'static str) -> View {
    View::new()
        .label("Accessibility Demo")
        .role(Role::Main)
        .style(
            Style::new()
                .width_fraction(1.0)
                .height_fraction(1.0)
                .padding(Space::Xl)
                .gap(Space::Md)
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
        .child(
            button(
                "Submit Form",
                "submit-btn",
                Color::srgba(0.25, 0.55, 0.88, 1.0),
                Color::srgba(0.35, 0.65, 0.96, 1.0),
                Color::srgba(0.18, 0.45, 0.78, 1.0),
            )
            .on_click({
                let status = status.clone();
                move || status.set("Status: Form submitted!")
            }),
        )
        .child(
            button(
                "Cancel",
                "cancel-btn",
                Color::srgba(0.45, 0.45, 0.5, 1.0),
                Color::srgba(0.55, 0.55, 0.6, 1.0),
                Color::srgba(0.36, 0.36, 0.42, 1.0),
            )
            .on_click({
                let status = status.clone();
                move || status.set("Status: Cancelled")
            }),
        )
        .child(
            button(
                "Preferences",
                "preferences-btn",
                Color::srgba(0.35, 0.35, 0.48, 1.0),
                Color::srgba(0.44, 0.44, 0.58, 1.0),
                Color::srgba(0.28, 0.28, 0.4, 1.0),
            )
            .on_click({
                let dialog = dialog.clone();
                let status = status.clone();
                move || {
                    dialog.set(true);
                    status.set("Status: Preferences opened");
                }
            }),
        )
        .child(
            View::new()
                .text(status_text)
                .text_tier(TextTier::Body)
                .text_color(Color::srgba(0.8, 0.85, 0.9, 1.0))
                .label(status_text)
                .role(Role::Label)
                .key("status")
                .style(
                    Style::new()
                        .height(36.0)
                        .padding(Space::Md)
                        .background(Color::srgba(0.15, 0.15, 0.22, 1.0))
                        .corner_radius(Radius::Sm),
                ),
        )
        .child(
            View::new()
                .text("Tab: Move focus  |  Space/Enter: Activate  |  Esc/Q: Quit")
                .text_tier(TextTier::Caption)
                .text_color(Color::srgba(0.58, 0.6, 0.7, 1.0))
                .label(
                    "Controls: Tab to move focus, Space or Enter to activate, Escape or Q to quit",
                )
                .role(Role::Label)
                .key("controls-hint"),
        )
}

/// The preferences dialog, laid out in its own tree as an overlay layer's
/// content. Its own key scope: `close-btn` here is a different node from any
/// key of the main tree.
fn build_dialog(dialog: &DialogOpen, status: &StatusText) -> View {
    View::new()
        .label("Preferences")
        .role(Role::Dialog)
        .key("preferences-dialog")
        .style(
            Style::new()
                .width_fraction(1.0)
                .height_fraction(1.0)
                .padding(Space::Xl)
                .gap(Space::Md)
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
            button(
                "Close",
                "close-btn",
                Color::srgba(0.25, 0.55, 0.88, 1.0),
                Color::srgba(0.35, 0.65, 0.96, 1.0),
                Color::srgba(0.18, 0.45, 0.78, 1.0),
            )
            .on_click({
                let dialog = dialog.clone();
                let status = status.clone();
                move || {
                    dialog.set(false);
                    status.set("Status: Preferences closed");
                }
            }),
        )
        .child(
            View::new()
                .text("Esc or Close to return")
                .text_tier(TextTier::Caption)
                .text_color(Color::srgba(0.62, 0.65, 0.75, 1.0))
                .label("Press Escape or activate Close to return")
                .role(Role::Label)
                .key("dialog-hint"),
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
fn sync_dialog(
    tree: &mut ViewTree,
    dialog: &DialogOpen,
    status: &StatusText,
    viewport: (f32, f32),
) {
    const SIZE: (f32, f32) = (320.0, 190.0);
    match (dialog.get(), dialog_shown(tree)) {
        (true, false) => {
            let mut content = match ViewTree::new(build_dialog(dialog, status)) {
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
    status: StatusText,
    shown_status: &'static str,
    /// Whether an overlay or button state spring is still running.
    animating: bool,
}

impl App for A11yDemo {
    /// A dialog or status update the buttons asked for that the tree does not
    /// show yet is owed a frame too: a screen reader's activation is performed
    /// inside a frame, after that frame synced the tree, and no input follows it.
    fn is_animating(&self) -> bool {
        self.animating
            || self.dialog.get() != dialog_shown(&self.tree)
            || self.status.get() != self.shown_status
    }

    fn view_tree(&self) -> Option<&ViewTree> {
        Some(&self.tree)
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        let consumed = cx.renderer.dispatch_to_tree(&mut self.tree, event);

        if !consumed
            && let WindowEvent::KeyboardInput { event: key, .. } = event
            && key.state.is_pressed()
        {
            match key.physical_key {
                PhysicalKey::Code(KeyCode::Escape) => {
                    if self.dialog.get() || dialog_shown(&self.tree) {
                        self.dialog.set(false);
                        self.status.set("Status: Preferences closed");
                        cx.request_frame();
                    } else {
                        cx.exit();
                    }
                }
                PhysicalKey::Code(KeyCode::KeyQ) => cx.exit(),
                _ => {}
            }
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let current_status = self.status.get();
        if current_status != self.shown_status {
            self.shown_status = current_status;
            if let Err(e) =
                self.tree
                    .set_root(build_ui(&self.dialog, &self.status, self.shown_status))
            {
                eprintln!("could not update view tree: {e}");
            }
        }

        // Buttons only write the flag; the layer opens here, after the pass
        // that wrote it.
        sync_dialog(
            &mut self.tree,
            &self.dialog,
            &self.status,
            (frame.width, frame.height),
        );
        // Entry and exit springs: a settled exit drops the layer here. The
        // pacer sleeps between interactions, so the first frame after a pause
        // reports the whole pause as dt; the cap keeps that frame from
        // settling an entry spring in one step.
        let dt = frame.dt.min(0.1);
        let overlay_anim = self.tree.update_overlay_animations(dt);
        let state_anim = frame.renderer.interaction_state_mut().update_animations(dt);
        self.animating = overlay_anim || state_anim;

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
    println!(
        "Press Tab to move focus, Space/Enter to activate, Escape to close modal or quit, Q to quit."
    );
    println!("Preferences opens an overlay layer that traps focus.");

    let dialog: DialogOpen = Rc::new(Cell::new(false));
    let status: StatusText = Rc::new(Cell::new("Status: Ready"));
    let shown_status = status.get();
    let tree =
        ViewTree::new(build_ui(&dialog, &status, shown_status)).expect("Failed to create ViewTree");
    AppLoop::new("Lumina A11y Demo")
        .size(600, 440)
        .run(A11yDemo {
            tree,
            dialog,
            status,
            shown_status,
            animating: false,
        })
        .expect("event loop failed");
}
