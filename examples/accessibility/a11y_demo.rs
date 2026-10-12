//! Accessibility demo — screen readers see the full view tree.
//!
//! This example shows how Lumina's accessibility integration works with
//! zero extra boilerplate. The key requirements are:
//!
//! 1. Create the window with `.with_visible(false)`
//! 2. Use `Renderer::from_arc_window()` (it creates the adapter and shows the window)
//! 3. Call `renderer.dispatch_event()` and `frame.animated_view_tree()` as usual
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
use std::sync::Arc;

use web_time::Instant;

use lumina::api::Color;
use lumina::backend::{RenderError, SurfaceFailure};
use lumina::layout::{OverlayLayer, RenderTransform};
use lumina::{
    DecideInputs, FramePacer, Pace, Radius, Renderer, Role, Space, Style, TextTier, View, ViewTree,
};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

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

/// Opens or closes the preferences layer to match the flag the buttons write,
/// returning whether it changed anything.
///
/// A manually-managed layer: it is laid out at its own box and placed by its
/// tree transform, which is where its published bounds come from too.
fn sync_dialog(tree: &mut ViewTree, dialog: &DialogOpen, viewport: (f32, f32)) -> bool {
    const SIZE: (f32, f32) = (320.0, 180.0);
    let live = tree
        .overlay("preferences")
        .is_some_and(|layer| !layer.is_closing);
    match (dialog.get(), live) {
        (true, false) => {
            let Ok(mut content) = ViewTree::new(build_dialog(dialog)) else {
                return false;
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
            true
        }
        (false, true) => {
            tree.close_overlay("preferences");
            true
        }
        _ => false,
    }
}

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    view_tree: Option<ViewTree>,
    /// Occlusion-aware pacer. This demo keeps its own `ApplicationHandler`
    /// because AccessKit needs the window created invisible (see `resumed`),
    /// which `AppLoop` cannot do — so it drives `FramePacer` directly to get
    /// the same idle suppression and hidden-window gating.
    pacer: Option<FramePacer>,
    dialog: DialogOpen,
    /// The visible-time stamp of the last frame, for the overlay spring's dt.
    last_frame: f64,
    /// Whether an overlay's entry or exit spring is still running, so the
    /// pacer keeps frames coming until it settles.
    animating: bool,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            view_tree: None,
            pacer: None,
            dialog: Rc::new(Cell::new(false)),
            last_frame: 0.0,
            animating: false,
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        // Window MUST be invisible for AccessKit adapter creation
        let window = Arc::new(
            event_loop
                .create_window(
                    WindowAttributes::default()
                        .with_title("Lumina A11y Demo")
                        .with_inner_size(winit::dpi::LogicalSize::new(600, 400))
                        .with_visible(false), // Required for accessibility
                )
                .unwrap(),
        );
        let size = window.inner_size();

        // Renderer creates the AccessKit adapter and shows the window
        let renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        ))
        .expect("Failed to create renderer");

        let view_tree = ViewTree::new(build_ui(&self.dialog)).expect("Failed to create ViewTree");

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.view_tree = Some(view_tree);
        self.pacer = Some(FramePacer::new(Instant::now()));

        println!("Lumina A11y Demo");
        println!("Open Accessibility Inspector or a screen reader to see the view tree.");
        println!("Press Tab to move focus, Space to press, Q/Escape to quit.");
        println!("Preferences opens an overlay layer that traps focus.");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let now = Instant::now();
        let (Some(renderer), Some(tree), Some(pacer)) =
            (&mut self.renderer, &mut self.view_tree, &mut self.pacer)
        else {
            return;
        };

        // Feed the pacer first: it tracks occlusion, latches frames for
        // resizes, and treats input as reveal evidence.
        pacer.observe_window_event(&event, now);

        match &event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event: key, .. } if key.state.is_pressed() => {
                if let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = key.physical_key {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) => {
                renderer.resize(size.width, size.height);
            }
            _ => {}
        }

        // This forwards events to AccessKit and handles input
        renderer.dispatch_event(tree, &event);

        if matches!(event, WindowEvent::RedrawRequested) {
            // Visible-time clock: frozen across any interval the window was
            // hidden, so nothing lurches on reveal.
            let time = pacer.time(now);
            let dt = (time - self.last_frame).clamp(0.0, 0.1) as f32;
            self.last_frame = time;
            // Entry and exit springs: a settled exit drops the layer here.
            self.animating = tree.update_overlay_animations(dt);

            let acquire = renderer.frame(
                wgpu::Color {
                    r: 0.05,
                    g: 0.05,
                    b: 0.08,
                    a: 1.0,
                },
                time,
            );

            // The acquire outcome is how the pacer infers a hidden window on
            // platforms without an occlusion event (macOS reports a timeout).
            pacer.observe_frame_result(&acquire, now);

            match acquire {
                Ok(frame) => {
                    if let Err(e) = frame.animated_view_tree(tree).present() {
                        // `animated_view_tree` pushes the a11y tree automatically.
                        eprintln!("Render error: {e}");
                    }
                }
                // Expected while hidden — the pacer already recorded it; a
                // probe frame retries the acquire. Real failures still print.
                Err(RenderError::SurfaceOccluded)
                | Err(RenderError::SurfaceAcquire(SurfaceFailure::Timeout)) => {}
                Err(e) => eprintln!("Frame error: {e}"),
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(window), Some(pacer), Some(renderer), Some(tree)) = (
            &self.window,
            &mut self.pacer,
            &self.renderer,
            &mut self.view_tree,
        ) else {
            return;
        };

        // Buttons only write the flag; the layer is opened here, after the
        // pass that wrote it — whether that was an input event or a screen
        // reader's activation, which is performed inside the frame itself.
        let opened_or_closed = sync_dialog(tree, &self.dialog, renderer.size());

        // Input-driven demo apart from the overlay springs: the pacer renders
        // on latched input/resize/reveal, and while a layer animates, and
        // otherwise sleeps.
        let pace = pacer.decide(
            Instant::now(),
            DecideInputs {
                animations_active: self.animating,
                has_continuous: false,
                external_deadline: None,
            },
        );
        match pace {
            _ if opened_or_closed => window.request_redraw(),
            Pace::Render => window.request_redraw(),
            Pace::WakeAt(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            Pace::Sleep => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
