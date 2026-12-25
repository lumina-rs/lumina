//! Starter — the file to copy when beginning an app on lumina.
//!
//! It is deliberately small and contains no measured value. Spacing comes
//! from the spacing scale, type from the ramp, corners from the radius
//! scale, motion from the default spring, and the stacks that want the
//! ordinary gap do not mention one. Colour alone is written out, because
//! the engine ships no palette; a framework's theme supplies one. Install
//! other tokens with `Renderer::set_design_tokens` and the whole screen
//! re-proportions itself without a line of `screen` changing.
//!
//! ```bash
//! cargo run --example starter
//! ```
//!
//! Controls:
//! - Click or Tab + Space/Enter: Activate Cancel or Save
//! - Q/Escape: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::Cell;
use std::rc::Rc;

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{
    AlignItems, Color, JustifyContent, Radius, Role, Space, Style, StyleOverride, TextTier, View,
    ViewTree,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

type Status = Rc<Cell<&'static str>>;

// Three neutral surfaces, two text colours, and one accent that marks the
// primary action and nothing else. Hierarchy is tonal: no borders, no
// shadows, so nothing competes with the step from ground to card to field.
const BACKGROUND: Color = Color::rgb(236, 237, 242);
const SURFACE: Color = Color::WHITE;
const FIELD: Color = Color::rgb(241, 242, 247);
const FIELD_BORDER: Color = Color::rgb(214, 217, 226);
const TEXT: Color = Color::rgb(26, 26, 31);
const TEXT_SECONDARY: Color = Color::rgb(115, 117, 128);
const ACCENT: Color = Color::rgb(36, 100, 232);
const ACCENT_HOVER: Color = Color::rgb(30, 86, 204);
const ACCENT_PRESSED: Color = Color::rgb(24, 72, 178);
const ON_ACCENT: Color = Color::WHITE;
const GHOST_HOVER: Color = Color::rgb(233, 233, 238);
const GHOST_PRESSED: Color = Color::rgb(220, 221, 229);

/// The whole screen, as a pure function of its size and action status.
fn screen(width: f32, height: f32, status: &Status, status_text: &'static str) -> View {
    let heading = View::new()
        .style(Style::new().column().gap(Space::Sm))
        .children([
            View::new()
                .text("Backup settings")
                .text_tier(TextTier::Title),
            View::new()
                .text("Where this machine copies its data, and how often.")
                .text_tier(TextTier::Caption)
                .text_color(TEXT_SECONDARY),
        ]);

    let fields = View::new().style(Style::new().column()).children([
        field("Name", "Nightly archive"),
        field("Destination", "/srv/backups"),
        field("Schedule", "Daily at 02:00"),
    ]);

    // The primary action sits at the trailing edge, the way a confirmation
    // row reads on every desktop platform, with action feedback on the left.
    let buttons = View::new()
        .style(Style::new().row().gap(Space::Sm))
        .children([
            button("Cancel", "cancel", ButtonKind::Ghost).on_click({
                let status = status.clone();
                move || status.set("Changes discarded")
            }),
            button("Save", "save", ButtonKind::Primary).on_click({
                let status = status.clone();
                move || status.set("Backup settings saved")
            }),
        ]);

    let actions = View::new()
        .style(
            Style::new()
                .row()
                .align(AlignItems::Center)
                .justify(JustifyContent::SpaceBetween),
        )
        .children([
            View::new()
                .key("status")
                .text(status_text)
                .text_tier(TextTier::Caption)
                .text_color(TEXT_SECONDARY),
            buttons,
        ]);

    // Xl between the card's regions, the ordinary gap inside them: the step
    // up is what makes them read as separate groups.
    let card = View::new()
        .style(
            Style::new()
                .column()
                .gap(Space::Xl)
                .padding(Space::Lg)
                .background(SURFACE)
                .corner_radius(Radius::Lg),
        )
        .children([heading, fields, actions]);

    View::new()
        .style(
            Style::new()
                .column()
                .width(width)
                .height(height)
                .padding(Space::Xl)
                .background(BACKGROUND)
                .text_color(TEXT),
        )
        .child(card)
}

/// A label above its value: the form reads top to bottom, and a long label
/// costs nothing.
fn field(label: &str, value: &str) -> View {
    View::new()
        .style(Style::new().column().gap(Space::Xs))
        .children([
            View::new().text(label).text_tier(TextTier::Subheading),
            View::new()
                .style(
                    Style::new()
                        .padding_vh(Space::Sm, Space::Md)
                        .background(FIELD)
                        .border(1.0, FIELD_BORDER)
                        .corner_radius(Radius::Md),
                )
                .child(View::new().text(value).text_tier(TextTier::Control)),
        ])
}

enum ButtonKind {
    Ghost,
    Primary,
}

/// A button: a control-tier label on the Md radius, its hover, focus and press
/// states moving on the ambient spring because nothing here says otherwise.
fn button(label: &str, key: &'static str, kind: ButtonKind) -> View {
    let (fill, hover, pressed, ink) = match kind {
        ButtonKind::Ghost => (Color::TRANSPARENT, GHOST_HOVER, GHOST_PRESSED, TEXT),
        ButtonKind::Primary => (ACCENT, ACCENT_HOVER, ACCENT_PRESSED, ON_ACCENT),
    };
    View::new()
        .key(key)
        .role(Role::Button)
        .label(label)
        .focusable(true)
        .style(
            Style::new()
                .padding_vh(Space::Sm, Space::Lg)
                .background(fill)
                .corner_radius(Radius::Md)
                .text_color(ink),
        )
        .hover_style(StyleOverride::new().background(hover))
        .focused_style(
            StyleOverride::new()
                .outline(2.0, ACCENT)
                .outline_offset(2.0),
        )
        .pressed_style(StyleOverride::new().background(pressed).scale(0.98))
        .child(View::new().text(label).text_tier(TextTier::Control))
}

struct StarterApp {
    tree: Option<ViewTree>,
    status: Status,
    shown_status: &'static str,
    /// Whether an interaction spring is still settling, so the runner keeps
    /// drawing until it has.
    animating: bool,
}

impl Default for StarterApp {
    fn default() -> Self {
        let initial = "Tab to focus · Esc/Q to quit";
        Self {
            tree: None,
            status: Rc::new(Cell::new(initial)),
            shown_status: initial,
            animating: false,
        }
    }
}

impl StarterApp {
    fn sync_screen(&mut self, width: f32, height: f32) {
        self.shown_status = self.status.get();
        let root = screen(width, height, &self.status, self.shown_status);
        match &mut self.tree {
            Some(tree) => {
                if let Err(e) = tree.set_root(root) {
                    eprintln!("could not update the screen: {e}");
                }
            }
            None => match ViewTree::new(root) {
                Ok(tree) => self.tree = Some(tree),
                Err(e) => eprintln!("could not build the screen: {e}"),
            },
        }
    }
}

impl App for StarterApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        let (width, height) = renderer.size();
        self.sync_screen(width, height);
        Ok(())
    }

    fn is_animating(&self) -> bool {
        self.animating || self.status.get() != self.shown_status
    }

    fn view_tree(&self) -> Option<&ViewTree> {
        self.tree.as_ref()
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let Some(tree) = &mut self.tree {
            cx.renderer.dispatch_to_tree(tree, event);
        }

        match event {
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed()
                    && let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key
                {
                    cx.exit();
                }
            }
            WindowEvent::Resized(_) => {
                let (width, height) = cx.renderer.size();
                self.sync_screen(width, height);
            }
            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        if self.status.get() != self.shown_status {
            self.sync_screen(frame.width, frame.height);
        }
        self.animating = frame
            .renderer
            .interaction_state_mut()
            .update_animations(frame.dt.min(0.1));
        let Some(tree) = &mut self.tree else {
            return Ok(());
        };
        frame
            .renderer
            .frame(wgpu::Color::BLACK, frame.time)?
            .animated_view_tree(tree)
            .present()?;
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    AppLoop::new("Backup Settings")
        .size(640, 440)
        .run(StarterApp::default())
        .expect("event loop failed");
}
