//! Ripple & Reveal Effects Demo
//!
//! Showcases Lumina's interactive ripple and reveal highlight effects:
//!
//! - **Ripple**: Material Design-style ink ripple on click, expanding from
//!   the pointer position and fading on release
//! - **Reveal Highlight**: Windows Fluent-style radial glow that follows
//!   the pointer on hover
//! - **Combined**: Both effects layered on the same element
//!
//! ## API Usage
//!
//! ```ignore
//! use lumina::{View, InteractionContext, Color};
//!
//! // Declare effects on views with stable keys
//! View::new()
//!     .key("card-1")
//!     .ripple(Color::WHITE.with_alpha(0.12))
//!     .reveal_highlight(Color::WHITE.with_alpha(0.08));
//!
//! // Manage state externally
//! let mut state = InteractionContext::new();
//! state.add_ripple("card-1", [0.5, 0.5], color);
//! state.release_ripples("card-1");
//! state.update_ripples_and_reveals(dt);
//!
//! // Generate quads with animation state
//! let quads = tree.generate_animated_quads(&state);
//! ```
//!
//! Controls:
//! - **Click**: Trigger ripple on cards
//! - **Hover**: See reveal highlight follow the pointer
//! - **Q/Escape**: Quit

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use lumina::{
    AlignItems, Color, InteractionContext, JustifyContent, Renderer, StyleOverride, View, ViewTree,
};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const WINDOW_WIDTH: u32 = 1000;
const WINDOW_HEIGHT: u32 = 750;

// ============================================================================
// Theme
// ============================================================================

struct Theme {
    bg: Color,
    text: Color,
    text_dim: Color,
    accent: Color,
}

impl Theme {
    fn dark() -> Self {
        Self {
            bg: Color::srgba(0.06, 0.06, 0.09, 1.0),
            text: Color::srgba(0.95, 0.95, 0.97, 1.0),
            text_dim: Color::srgba(0.55, 0.58, 0.65, 1.0),
            accent: Color::srgba(0.4, 0.7, 1.0, 1.0),
        }
    }
}

// ============================================================================
// Card Configurations
// ============================================================================

struct CardConfig {
    key: &'static str,
    title: &'static str,
    subtitle: &'static str,
    bg: Color,
    ripple_color: Option<Color>,
    reveal_color: Option<Color>,
}

fn ripple_cards() -> Vec<CardConfig> {
    vec![
        CardConfig {
            key: "ripple-white",
            title: "White Ripple",
            subtitle: "Classic Material Design",
            bg: Color::srgba(0.20, 0.40, 0.80, 1.0),
            ripple_color: Some(Color::WHITE.with_alpha(0.20)),
            reveal_color: None,
        },
        CardConfig {
            key: "ripple-cyan",
            title: "Cyan Ripple",
            subtitle: "Neon accent",
            bg: Color::srgba(0.10, 0.15, 0.25, 1.0),
            ripple_color: Some(Color::srgba(0.0, 0.9, 1.0, 0.25)),
            reveal_color: None,
        },
        CardConfig {
            key: "ripple-pink",
            title: "Pink Ripple",
            subtitle: "Warm highlight",
            bg: Color::srgba(0.25, 0.10, 0.18, 1.0),
            ripple_color: Some(Color::srgba(1.0, 0.4, 0.7, 0.22)),
            reveal_color: None,
        },
        CardConfig {
            key: "ripple-gold",
            title: "Gold Ripple",
            subtitle: "Premium feel",
            bg: Color::srgba(0.18, 0.15, 0.08, 1.0),
            ripple_color: Some(Color::srgba(1.0, 0.85, 0.3, 0.20)),
            reveal_color: None,
        },
    ]
}

fn reveal_cards() -> Vec<CardConfig> {
    vec![
        CardConfig {
            key: "reveal-subtle",
            title: "Subtle Reveal",
            subtitle: "Low intensity glow",
            bg: Color::srgba(0.12, 0.12, 0.16, 1.0),
            ripple_color: None,
            reveal_color: Some(Color::WHITE.with_alpha(0.06)),
        },
        CardConfig {
            key: "reveal-blue",
            title: "Blue Reveal",
            subtitle: "Cool radiance",
            bg: Color::srgba(0.08, 0.10, 0.18, 1.0),
            ripple_color: None,
            reveal_color: Some(Color::srgba(0.3, 0.6, 1.0, 0.10)),
        },
        CardConfig {
            key: "reveal-green",
            title: "Green Reveal",
            subtitle: "Nature glow",
            bg: Color::srgba(0.08, 0.14, 0.10, 1.0),
            ripple_color: None,
            reveal_color: Some(Color::srgba(0.3, 1.0, 0.5, 0.10)),
        },
        CardConfig {
            key: "reveal-purple",
            title: "Purple Reveal",
            subtitle: "Mystic highlight",
            bg: Color::srgba(0.14, 0.08, 0.18, 1.0),
            ripple_color: None,
            reveal_color: Some(Color::srgba(0.7, 0.3, 1.0, 0.10)),
        },
    ]
}

fn combined_cards() -> Vec<CardConfig> {
    vec![
        CardConfig {
            key: "combo-primary",
            title: "Primary Button",
            subtitle: "Ripple + Reveal",
            bg: Color::srgba(0.15, 0.30, 0.65, 1.0),
            ripple_color: Some(Color::WHITE.with_alpha(0.18)),
            reveal_color: Some(Color::WHITE.with_alpha(0.08)),
        },
        CardConfig {
            key: "combo-danger",
            title: "Danger Button",
            subtitle: "Red ripple + glow",
            bg: Color::srgba(0.55, 0.12, 0.15, 1.0),
            ripple_color: Some(Color::srgba(1.0, 0.6, 0.6, 0.22)),
            reveal_color: Some(Color::srgba(1.0, 0.3, 0.3, 0.08)),
        },
        CardConfig {
            key: "combo-glass",
            title: "Glass Card",
            subtitle: "Translucent + effects",
            bg: Color::WHITE.with_alpha(0.08),
            ripple_color: Some(Color::WHITE.with_alpha(0.15)),
            reveal_color: Some(Color::WHITE.with_alpha(0.06)),
        },
        CardConfig {
            key: "combo-neon",
            title: "Neon Card",
            subtitle: "Vibrant interaction",
            bg: Color::srgba(0.05, 0.05, 0.12, 1.0),
            ripple_color: Some(Color::srgba(0.0, 1.0, 0.8, 0.20)),
            reveal_color: Some(Color::srgba(0.0, 1.0, 0.8, 0.10)),
        },
    ]
}

/// Collects all card configs into a single list.
fn all_cards() -> Vec<CardConfig> {
    let mut all = ripple_cards();
    all.extend(reveal_cards());
    all.extend(combined_cards());
    all
}

/// Builds a lookup table from card key to its ripple and reveal colors.
fn build_effect_colors(
    cards: &[CardConfig],
) -> HashMap<&'static str, (Option<Color>, Option<Color>)> {
    cards
        .iter()
        .map(|c| (c.key, (c.ripple_color, c.reveal_color)))
        .collect()
}

// ============================================================================
// View Builders
// ============================================================================

/// Build a single interactive card.
///
/// A no-op `hover_style` is attached so that `interactive_key_at` recognizes
/// this view as interactive for hit testing.
fn build_card(config: &CardConfig, theme: &Theme, width: f32, height: f32) -> View {
    let mut card = View::new()
        .key(config.key)
        .hover_style(StyleOverride::new()) // make view interactive for hit testing
        .with_style(|s| {
            s.width(width)
                .height(height)
                .column()
                .background(config.bg)
                .corner_radius(12.0)
                .padding(16.0)
                .gap(6.0)
                .justify(JustifyContent::Center)
                .align(AlignItems::Center)
        });

    if let Some(color) = config.ripple_color {
        card = card.ripple(color);
    }
    if let Some(color) = config.reveal_color {
        card = card.reveal_highlight(color);
    }

    card.child(
        View::new()
            .text(config.title)
            .font_size(16.0)
            .text_color(theme.text),
    )
    .child(
        View::new()
            .text(config.subtitle)
            .font_size(11.0)
            .text_color(theme.text_dim),
    )
}

/// Build a labeled row of cards.
fn build_section(
    label: &str,
    cards: &[CardConfig],
    theme: &Theme,
    card_width: f32,
    card_height: f32,
) -> View {
    let mut row = View::new().with_style(|s| {
        s.row()
            .gap(16.0)
            .justify(JustifyContent::Center)
    });

    for config in cards {
        row = row.child(build_card(config, theme, card_width, card_height));
    }

    View::new()
        .with_style(|s| s.column().gap(12.0).align(AlignItems::Center))
        .child(
            View::new()
                .text(label)
                .font_size(14.0)
                .text_color(theme.accent),
        )
        .child(row)
}

/// Build the complete UI layout.
fn build_ui(width: f32, height: f32) -> View {
    let theme = Theme::dark();
    let card_width = (width - 128.0) / 4.0;
    let card_height = 100.0;

    let ripple_section = build_section(
        "Ripple Effects (click to trigger)",
        &ripple_cards(),
        &theme,
        card_width,
        card_height,
    );

    let reveal_section = build_section(
        "Reveal Highlights (hover to see)",
        &reveal_cards(),
        &theme,
        card_width,
        card_height,
    );

    let combined_section = build_section(
        "Combined: Ripple + Reveal",
        &combined_cards(),
        &theme,
        card_width,
        card_height,
    );

    View::new()
        .with_style(|s| {
            s.width(width)
                .height(height)
                .background(theme.bg)
                .column()
                .align(AlignItems::Center)
                .padding(24.0)
                .gap(24.0)
        })
        // Header
        .child(
            View::new()
                .with_style(|s| s.column().align(AlignItems::Center).gap(6.0))
                .child(
                    View::new()
                        .text("Ripple & Reveal Effects")
                        .font_size(28.0)
                        .text_color(theme.text),
                )
                .child(
                    View::new()
                        .text("Click cards for ripples, hover for reveal highlights")
                        .font_size(14.0)
                        .text_color(theme.text_dim),
                ),
        )
        // Sections
        .child(ripple_section)
        .child(reveal_section)
        .child(combined_section)
        // Footer
        .child(
            View::new()
                .text("Q: Quit")
                .font_size(12.0)
                .text_color(theme.text_dim),
        )
}

// ============================================================================
// Application
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    interaction: InteractionContext,
    /// Lookup from card key to (ripple_color, reveal_color).
    effect_colors: HashMap<&'static str, (Option<Color>, Option<Color>)>,
    mouse_pos: (f32, f32),
    last_frame: Instant,
    start_time: Instant,
    /// The key of the view that was under the pointer on the last frame,
    /// used to detect hover enter/leave for reveal highlights.
    last_hovered_key: Option<String>,
    /// The key of the view where the current mouse press started,
    /// used so we can release ripples on that same view.
    pressed_key: Option<String>,
}

impl App {
    fn new() -> Self {
        let cards = all_cards();
        let effect_colors = build_effect_colors(&cards);

        Self {
            window: None,
            renderer: None,
            interaction: InteractionContext::new(),
            effect_colors,
            mouse_pos: (0.0, 0.0),
            last_frame: Instant::now(),
            start_time: Instant::now(),
            last_hovered_key: None,
            pressed_key: None,
        }
    }

    fn render(&mut self) {
        if self.renderer.is_none() {
            return;
        }

        // Compute dt
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;

        // Tick ripple and reveal animations
        self.interaction.update_ripples_and_reveals(dt);

        let time = self.start_time.elapsed().as_secs_f32();
        let (w, h) = self.renderer.as_ref().unwrap().size();

        // Build and layout the UI
        let ui = build_ui(w, h);
        let mut tree = match ViewTree::new(ui) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("ViewTree error: {:?}", e);
                return;
            }
        };

        {
            let text_renderer = self
                .renderer
                .as_mut()
                .unwrap()
                .compositor_mut()
                .text_renderer_mut()
                .expect("compositor should have text support");

            if let Err(e) = tree.compute_layout_with_text(w, h, text_renderer) {
                eprintln!("Layout error: {:?}", e);
                return;
            }
        }

        // Update reveal highlight position based on current hover
        self.update_reveal(&tree);

        // Generate animated quads (includes ripple/reveal overlays)
        let quads = tree.generate_animated_quads(&self.interaction);
        let positioned_text = tree.generate_positioned_text(Some(&self.interaction));

        let renderer = self.renderer.as_mut().unwrap();

        // Queue text
        renderer
            .compositor_mut()
            .queue_positioned_text(&positioned_text);

        // Render
        let theme = Theme::dark();
        let clear_color = wgpu::Color {
            r: theme.bg.r as f64,
            g: theme.bg.g as f64,
            b: theme.bg.b as f64,
            a: 1.0,
        };

        let frame = match renderer.frame(clear_color, time) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("Frame error: {:?}", e);
                return;
            }
        };

        if let Err(e) = frame.quads(&quads).present() {
            eprintln!("Present error: {:?}", e);
        }
    }

    /// Update reveal highlight state based on current mouse position.
    fn update_reveal(&mut self, tree: &ViewTree) {
        let (mx, my) = self.mouse_pos;
        let current_key = tree.interactive_key_at(mx, my).map(String::from);

        // Deactivate reveal on the previously hovered view if it changed
        if let Some(ref old_key) = self.last_hovered_key {
            if current_key.as_deref() != Some(old_key.as_str()) {
                if let Some(reveal) = self.interaction.get_reveal_mut(old_key) {
                    reveal.active = false;
                }
            }
        }

        // Activate or update reveal on the currently hovered view
        if let Some(ref key) = current_key {
            // Look up reveal color from our stored configuration
            let reveal_color = self
                .effect_colors
                .get(key.as_str())
                .and_then(|(_, reveal)| *reveal);

            if let Some(color) = reveal_color {
                if let Some(view_id) = tree.find_view_by_key(key) {
                    if let Some(bounds) = tree.get_bounds(view_id) {
                        // Normalize pointer position within view bounds
                        let norm_x = if bounds.width > 0.0 {
                            (mx - bounds.x) / bounds.width
                        } else {
                            0.5
                        };
                        let norm_y = if bounds.height > 0.0 {
                            (my - bounds.y) / bounds.height
                        } else {
                            0.5
                        };

                        let reveal =
                            self.interaction.get_or_create_reveal(key.clone(), color);
                        reveal.active = true;
                        reveal.position = [norm_x, norm_y];
                    }
                }
            }
        }

        self.last_hovered_key = current_key;
    }

    /// Handle pointer down: add a ripple on the hit view.
    fn on_pointer_down(&mut self, tree: &ViewTree) {
        let (mx, my) = self.mouse_pos;
        let key = match tree.interactive_key_at(mx, my) {
            Some(k) => k.to_owned(),
            None => return,
        };

        // Look up ripple color from our stored configuration
        let ripple_color = self
            .effect_colors
            .get(key.as_str())
            .and_then(|(ripple, _)| *ripple);

        if let Some(color) = ripple_color {
            if let Some(view_id) = tree.find_view_by_key(&key) {
                if let Some(bounds) = tree.get_bounds(view_id) {
                    let origin_x = if bounds.width > 0.0 {
                        (mx - bounds.x) / bounds.width
                    } else {
                        0.5
                    };
                    let origin_y = if bounds.height > 0.0 {
                        (my - bounds.y) / bounds.height
                    } else {
                        0.5
                    };

                    self.interaction
                        .add_ripple(key.clone(), [origin_x, origin_y], color);
                    self.pressed_key = Some(key);
                }
            }
        }
    }

    /// Handle pointer up: release ripples on the pressed view.
    fn on_pointer_up(&mut self) {
        if let Some(ref key) = self.pressed_key.take() {
            self.interaction.release_ripples(key);
        }
    }

    /// Build a temporary tree for hit testing during input events.
    /// This is needed because we rebuild the tree each frame.
    /// Must use text-aware layout so bounds match the rendered tree.
    fn build_hit_test_tree(&mut self) -> Option<ViewTree> {
        let renderer = self.renderer.as_mut()?;
        let (w, h) = renderer.size();

        let ui = build_ui(w, h);
        let mut tree = ViewTree::new(ui).ok()?;

        let text_renderer = renderer.compositor_mut().text_renderer_mut()?;
        tree.compute_layout_with_text(w, h, text_renderer).ok()?;

        Some(tree)
    }
}

// ============================================================================
// Event Handling
// ============================================================================

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina - Ripple & Reveal Effects")
            .with_inner_size(winit::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();

        let renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        ))
        .expect("Failed to create renderer");

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();
        self.last_frame = Instant::now();

        println!("Ripple & Reveal Effects Demo");
        println!("============================");
        println!("Controls:");
        println!("  Click   - Trigger ripple effect on cards");
        println!("  Hover   - See reveal highlight follow the pointer");
        println!("  Q / Esc - Quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }

            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    if let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key
                    {
                        event_loop.exit();
                    }
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                if let Some(renderer) = &self.renderer {
                    self.mouse_pos =
                        renderer.to_logical(position.x as f32, position.y as f32);
                }
                // Reveal updates happen in render() via update_reveal()
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }

            WindowEvent::MouseInput { state, button, .. } => {
                if button == MouseButton::Left {
                    match state {
                        ElementState::Pressed => {
                            if let Some(tree) = self.build_hit_test_tree() {
                                self.on_pointer_down(&tree);
                            }
                        }
                        ElementState::Released => {
                            self.on_pointer_up();
                        }
                    }
                    if let Some(window) = &self.window {
                        window.request_redraw();
                    }
                }
            }

            WindowEvent::Resized(size) => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.resize(size.width, size.height);
                }
            }

            WindowEvent::RedrawRequested => {
                self.render();
                // Request continuous redraws for smooth animation
                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
            }

            _ => {}
        }
    }
}

// ============================================================================
// Entry Point
// ============================================================================

fn main() {
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
