//! Interactive States Demo
//!
//! Demonstrates Lumina's declarative interactive states system with automatic
//! style transitions. Shows hover, focus, pressed, selected, and disabled states
//! with smooth animations.
//!
//! This is the recommended pattern for interactive UIs:
//! 1. Define base styles with `View::style()`
//! 2. Add state overrides with `hover_style()`, `focused_style()`, etc.
//! 3. Where one view takes the input and another shows it (a checkbox's row
//!    and its box), mark the first `interaction_group()` and have the second
//!    `follow_group()` the states it shows
//! 4. Hand every event to the tree; the renderer handles state management
//!    and animation, and every change moves on the ambient spring from the
//!    design tokens, so no view here names a transition
//!
//! Controls:
//! - Mouse: Hover and click buttons, cards and option rows
//! - Tab / Shift+Tab: Move keyboard focus
//! - Q/Escape: Quit

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{
    AlignItems, Color, FlexDirection, InteractionState, JustifyContent, LayoutError, Radius, Space,
    Style, StyleOverride, TextTier, View, ViewTree,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

// Color palette (sRGB u8 values — const-compatible)
const BG_DARK: Color = Color::rgb(20, 20, 31);
const CARD_BG: Color = Color::rgb(31, 31, 46);

const BLUE: Color = Color::rgb(59, 130, 245);
const BLUE_LIGHT: Color = Color::rgb(97, 163, 250);
const BLUE_DARK: Color = Color::rgb(38, 102, 217);

const GREEN: Color = Color::rgb(56, 199, 115);
const GREEN_LIGHT: Color = Color::rgb(87, 217, 143);
const GREEN_DARK: Color = Color::rgb(38, 166, 89);

const PURPLE: Color = Color::rgb(148, 89, 237);
const PURPLE_LIGHT: Color = Color::rgb(179, 128, 245);
const PURPLE_DARK: Color = Color::rgb(115, 64, 204);

const ORANGE: Color = Color::rgb(245, 133, 51);
const ORANGE_LIGHT: Color = Color::rgb(250, 166, 97);
const ORANGE_DARK: Color = Color::rgb(217, 102, 31);

const FOCUS_RING: Color = Color::rgb(102, 179, 255);
const TEXT_WHITE: Color = Color::WHITE;
const TEXT_MUTED: Color = Color::rgb(153, 153, 179);

/// Creates an interactive button with hover/focus/pressed/selected/disabled states.
fn create_button(label: &str, base_color: Color, hover_color: Color, pressed_color: Color) -> View {
    View::new()
        .style(
            Style::new()
                .width(140.0)
                .height(48.0)
                .background(base_color)
                .corner_radius(Radius::Lg)
                .shadow(8.0, Color::srgba(0.0, 0.0, 0.0, 0.3), [0.0, 4.0])
                .center(),
        )
        .focusable(true)
        // Hover: lighten and lift
        .hover_style(
            StyleOverride::new()
                .background(hover_color)
                .shadow(12.0, Color::srgba(0.0, 0.0, 0.0, 0.4), [0.0, 6.0])
                .translation(0.0, -2.0),
        )
        // Focus: add focus ring
        .focused_style(StyleOverride::new().outline(2.0, FOCUS_RING))
        // Pressed: darken and push down
        .pressed_style(
            StyleOverride::new()
                .background(pressed_color)
                .shadow(4.0, Color::srgba(0.0, 0.0, 0.0, 0.2), [0.0, 2.0])
                .translation(0.0, 1.0)
                .scale(0.98),
        )
        // Selected: add border indicator
        .selected_style(StyleOverride::new().border(3.0, TEXT_WHITE).shadow(
            12.0,
            base_color.with_alpha(0.5),
            [0.0, 0.0],
        ))
        // Disabled: reduce opacity and desaturate
        .disabled_style(StyleOverride::new().opacity(0.5).saturation(0.3))
        // Add text label as child
        .child(
            View::new()
                .text(label)
                .text_tier(TextTier::Control)
                .text_color(TEXT_WHITE),
        )
}

/// Creates a card with hover effect.
fn create_hover_card(title: &str, description: &str) -> View {
    View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(120.0)
                .background(CARD_BG)
                .corner_radius(Radius::Xl)
                .padding(Space::Lg)
                .column()
                .gap(Space::Md)
                .shadow(4.0, Color::srgba(0.0, 0.0, 0.0, 0.2), [0.0, 2.0]),
        )
        .hover_style(
            StyleOverride::new()
                .background(Color::srgba(0.16, 0.16, 0.22, 1.0))
                .shadow(16.0, Color::srgba(0.0, 0.0, 0.0, 0.4), [0.0, 8.0])
                .translation(0.0, -4.0),
        )
        .children([
            View::new()
                .text(title)
                .text_tier(TextTier::Subtitle)
                .text_color(TEXT_WHITE),
            View::new()
                .text(description)
                .text_tier(TextTier::Caption)
                .text_color(TEXT_MUTED),
        ])
}

/// Creates an option row, the shape of a checkbox: the whole row takes the
/// pointer and Tab, and the box inside it shows the row's state.
///
/// A state style reads the state of the view it is set on, and the box is
/// never focused and is hovered only while the pointer is on it. The row is
/// an interaction group, and the box follows the group for all three states.
fn create_option_row(label: &str) -> View {
    let option_box = View::new()
        .style(
            Style::new()
                .width(20.0)
                .height(20.0)
                .background(CARD_BG)
                .border(2.0, TEXT_MUTED)
                .corner_radius(Radius::Sm),
        )
        .hover_style(StyleOverride::new().border_color(BLUE_LIGHT))
        .pressed_style(StyleOverride::new().background(BLUE_DARK).scale(0.92))
        .focused_style(
            StyleOverride::new()
                .outline(2.0, FOCUS_RING)
                .outline_offset(2.0),
        )
        .follow_group(InteractionState::Hover)
        .follow_group(InteractionState::Pressed)
        .follow_group(InteractionState::Focused);

    View::new()
        .style(
            Style::new()
                .flex_direction(FlexDirection::Row)
                .align(AlignItems::Center)
                .gap(Space::Md)
                .padding(Space::Sm),
        )
        .interaction_group()
        .focusable(true)
        .children([
            option_box,
            View::new()
                .text(label)
                .text_tier(TextTier::Control)
                .text_color(TEXT_WHITE),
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
                .gap(Space::Xxl)
                .padding(Space::Xxl),
        )
        .children([
            View::new()
                .text("Interactive States Demo")
                .text_tier(TextTier::Title)
                .text_color(TEXT_WHITE),
            View::new()
                .text("Hover, press, or Tab through the buttons, cards and option rows")
                .text_tier(TextTier::Caption)
                .text_color(TEXT_MUTED),
            View::new()
                .style(
                    Style::new()
                        .flex_direction(FlexDirection::Row)
                        .gap(Space::Lg)
                        .margin_vh(24.0, 0.0),
                )
                .children([button1, button2, button3, button4]),
            View::new()
                .style(
                    Style::new()
                        .flex_direction(FlexDirection::Row)
                        .gap(Space::Lg)
                        .margin_vh(24.0, 0.0),
                )
                .children([
                    create_hover_card("Hover Card 1", "Hover to see the lift effect").key("card-1"),
                    create_hover_card("Hover Card 2", "Smooth shadow animation").key("card-2"),
                    create_hover_card("Hover Card 3", "Spring-based transitions").key("card-3"),
                ]),
            View::new()
                .style(
                    Style::new()
                        .flex_direction(FlexDirection::Row)
                        .gap(Space::Xl),
                )
                .children([
                    create_option_row("The box follows its row").key("option-1"),
                    create_option_row("Tab rings the box").key("option-2"),
                    create_option_row("Press anywhere on the row").key("option-3"),
                ]),
        ]);

    ViewTree::new(root)
}

#[derive(Default)]
struct InteractiveStatesApp {
    view_tree: Option<ViewTree>,
}

impl InteractiveStatesApp {
    /// Rebuilds the UI view tree for the renderer's current logical size.
    fn do_layout(&mut self, renderer: &mut lumina::Renderer) {
        let (w, h) = renderer.size();
        match create_ui(w, h) {
            Ok(tree) => self.view_tree = Some(tree),
            Err(e) => eprintln!("Failed to create UI: {e}"),
        }
    }
}

impl App for InteractiveStatesApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        let (w, h) = renderer.size();
        self.view_tree = Some(create_ui(w, h).expect("Failed to create UI"));

        println!("Lumina v{} - Interactive States Demo", lumina::VERSION);
        println!("Hover, press, or Tab through the controls to see smooth transitions.");
        println!("Press Q or Escape to quit.");
        Ok(())
    }

    // State transitions animate over time; redraw every visible frame.
    fn is_animating(&self) -> bool {
        true
    }

    // Opts into the runner's F12 inspector (with --features devtools).
    fn view_tree(&self) -> Option<&ViewTree> {
        self.view_tree.as_ref()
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

            WindowEvent::Resized(_) => {
                // The runner already forwarded the resize to the renderer;
                // rebuild the view tree for the new dimensions.
                self.do_layout(cx.renderer);
            }

            _ => {}
        }

        // The tree tracks hover, press and focus from the events themselves.
        if let Some(tree) = &mut self.view_tree {
            cx.renderer.dispatch_to_tree(tree, event);
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        frame
            .renderer
            .interaction_state_mut()
            .update_animations(frame.dt);

        let Some(tree) = &mut self.view_tree else {
            return Ok(());
        };

        frame
            .renderer
            .frame(
                wgpu::Color {
                    r: 0.08,
                    g: 0.08,
                    b: 0.12,
                    a: 1.0,
                },
                frame.time,
            )?
            .animated_view_tree(tree)
            .present()?;
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    AppLoop::new("Lumina - Interactive States Demo")
        .size(900, 600)
        .run(InteractiveStatesApp::default())
        .expect("event loop failed");
}
