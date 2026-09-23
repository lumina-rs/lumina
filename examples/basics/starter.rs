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

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{
    Color, JustifyContent, Radius, Role, Space, Style, StyleOverride, TextTier, View, ViewTree,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

// Three neutral surfaces, two text colours, and one accent that marks the
// primary action and nothing else. Hierarchy is tonal: no borders, no
// shadows, so nothing competes with the step from ground to card to field.
const BACKGROUND: Color = Color::rgb(240, 240, 243);
const SURFACE: Color = Color::WHITE;
const FIELD: Color = Color::rgb(246, 246, 249);
const TEXT: Color = Color::rgb(26, 26, 31);
const TEXT_SECONDARY: Color = Color::rgb(115, 117, 128);
const ACCENT: Color = Color::rgb(36, 100, 232);
const ACCENT_HOVER: Color = Color::rgb(30, 86, 204);
const ON_ACCENT: Color = Color::WHITE;
const GHOST_HOVER: Color = Color::rgb(233, 233, 238);

/// The whole screen, as a pure function of its size.
pub fn screen(width: f32, height: f32) -> View {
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
    // row reads on every desktop platform.
    let actions = View::new()
        .style(Style::new().row().justify(JustifyContent::End))
        .children([
            button("Cancel", "cancel", ButtonKind::Ghost),
            button("Save", "save", ButtonKind::Primary),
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
                        .corner_radius(Radius::Md),
                )
                .child(View::new().text(value).text_tier(TextTier::Control)),
        ])
}

enum ButtonKind {
    Ghost,
    Primary,
}

/// A button: a control-tier label on the Md radius, its hover tint moving
/// on the ambient spring because nothing here says otherwise.
fn button(label: &str, key: &'static str, kind: ButtonKind) -> View {
    let (fill, hover, ink) = match kind {
        ButtonKind::Ghost => (Color::TRANSPARENT, GHOST_HOVER, TEXT),
        ButtonKind::Primary => (ACCENT, ACCENT_HOVER, ON_ACCENT),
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
        .child(View::new().text(label).text_tier(TextTier::Control))
}

#[derive(Default)]
struct StarterApp {
    tree: Option<ViewTree>,
    pointer: (f32, f32),
    /// Whether a hover spring is still settling, so the runner keeps
    /// drawing until it has.
    animating: bool,
}

impl StarterApp {
    fn rebuild(&mut self, renderer: &mut lumina::Renderer) {
        let (width, height) = renderer.size();
        match ViewTree::new(screen(width, height)) {
            Ok(tree) => self.tree = Some(tree),
            Err(e) => eprintln!("could not build the screen: {e}"),
        }
    }

    fn update_hover(&self, renderer: &mut lumina::Renderer) {
        let Some(tree) = &self.tree else {
            return;
        };
        let key = tree
            .interactive_key_at(self.pointer.0, self.pointer.1)
            .map(str::to_owned);
        renderer.interaction_state_mut().set_hovered(key);
    }
}

impl App for StarterApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        self.rebuild(renderer);
        Ok(())
    }

    fn is_animating(&self) -> bool {
        self.animating
    }

    fn view_tree(&self) -> Option<&ViewTree> {
        self.tree.as_ref()
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed()
                    && let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key
                {
                    cx.exit();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer = cx.renderer.to_logical(position.x as f32, position.y as f32);
                self.update_hover(cx.renderer);
                cx.request_frame();
            }
            WindowEvent::Resized(_) => self.rebuild(cx.renderer),
            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        self.animating = frame
            .renderer
            .interaction_state_mut()
            .update_animations(frame.dt);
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
