//! Drag and Drop Demo
//!
//! Demonstrates Lumina's internal view-to-view drag and drop system.
//!
//! - **Drag sources**: Colored cards on the left that can be dragged
//! - **Drop targets**: Slots on the right that accept drops with visual feedback
//! - **Type safety**: Each slot only accepts specific item types
//! - **Visual feedback**: Drop targets highlight when a valid drag hovers over them
//! - **Escape to cancel**: Press Escape during a drag to cancel it
//!
//! Controls:
//! - Mouse drag: Drag colored cards from left to right slots
//! - Escape: Cancel active drag
//! - Q: Quit

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use lumina::{
    AlignItems, Color, CursorStyle, DragData, EventResult, FlexDirection,
    JustifyContent, Renderer, Style, StyleOverride, Transition, View, ViewTree,
};
use lumina::api::drag::accepts;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// Payload types
// ============================================================================

/// A color card that can be dragged.
#[derive(Debug, Clone)]
struct ColorCard {
    name: &'static str,
    color: Color,
}

// ============================================================================
// Colors
// ============================================================================

// All colors in sRGB via from_hex (Lumina's pipeline is linear internally)
const BG: Color = Color::from_hex(0x111118);
const CARD_BG: Color = Color::from_hex(0x1E1E2A);
const SLOT_BG: Color = Color::from_hex(0x1A1A24);
const SLOT_BORDER: Color = Color::from_hex(0x3A3A50);
const TEXT: Color = Color::from_hex(0xFFFFFF);
const TEXT_DIM: Color = Color::from_hex(0x888899);
const DROP_HIGHLIGHT: Color = Color::from_hex(0x4DA6FF);

const RED: Color = Color::from_hex(0xEF4444);
const GREEN: Color = Color::from_hex(0x22C55E);
const BLUE: Color = Color::from_hex(0x3B82F6);
const PURPLE: Color = Color::from_hex(0xA855F7);
const ORANGE: Color = Color::from_hex(0xF97316);

// ============================================================================
// UI Building
// ============================================================================

fn make_drag_card(card: &ColorCard) -> View {
    let name = card.name;
    View::new()
        .key(format!("card-{}", card.name))
        .draggable(DragData::new(card.clone()))
        .on_drag_start(move |_data| {
            println!("[drag] Started dragging: {name}");
            EventResult::Consume
        })
        .style(
            Style::new()
                .width(120.0)
                .height(80.0)
                .background(card.color)
                .corner_radius(12.0)
                .shadow(6.0, Color::BLACK.with_alpha(0.4), [0.0, 3.0])
                .center()
                .cursor(CursorStyle::Grab),
        )
        .hover_style(
            StyleOverride::new()
                .shadow(12.0, card.color.with_alpha(0.4), [0.0, 6.0])
                .translation(0.0, -2.0),
        )
        .pressed_style(
            StyleOverride::new()
                .shadow(4.0, Color::BLACK.with_alpha(0.3), [0.0, 1.0])
                .scale(0.95),
        )
        .transition(Transition::SNAPPY)
        .child(
            View::new()
                .text(card.name)
                .font_size(15.0)
                .text_color(TEXT),
        )
}

fn make_drop_slot(index: usize, filled: &Rc<Cell<Option<Color>>>) -> View {
    let fill_color = filled.get();

    let (bg, label) = if let Some(color) = fill_color {
        (color, "Filled!")
    } else {
        (SLOT_BG, "Drop here")
    };

    let filled = filled.clone();

    View::new()
        .key(format!("slot-{}", index))
        .drop_target(accepts::<ColorCard>())
        .on_drag_enter(move |data| {
            if let Some(card) = data.get::<ColorCard>() {
                println!("[drag] Entered slot {index} with: {}", card.name);
            }
            EventResult::Consume
        })
        .on_drag_leave({
            let idx = index;
            move || {
                println!("[drag] Left slot {idx}");
                EventResult::Consume
            }
        })
        .on_drop(move |data, _x, _y| {
            if let Some(card) = data.get::<ColorCard>() {
                println!("[drag] Dropped {} into slot {index}", card.name);
                filled.set(Some(card.color));
            }
            EventResult::Consume
        })
        .drag_over_style(
            StyleOverride::new()
                .border(2.0, DROP_HIGHLIGHT)
                .background(DROP_HIGHLIGHT.with_alpha(0.15))
                .shadow(12.0, DROP_HIGHLIGHT.with_alpha(0.3), [0.0, 0.0]),
        )
        .style(
            Style::new()
                .width(120.0)
                .height(80.0)
                .background(bg)
                .corner_radius(12.0)
                .border(1.0, SLOT_BORDER)
                .center(),
        )
        .hover_style(
            StyleOverride::new()
                .border_color(Color::from_hex(0x505068)),
        )
        .transition(Transition::SNAPPY)
        .child(
            View::new()
                .text(label)
                .font_size(13.0)
                .text_color(if fill_color.is_some() { TEXT } else { TEXT_DIM }),
        )
}

fn build_ui(
    width: f32,
    height: f32,
    slots: &[Rc<Cell<Option<Color>>>],
) -> View {
    let cards = [
        ColorCard { name: "Red", color: RED },
        ColorCard { name: "Green", color: GREEN },
        ColorCard { name: "Blue", color: BLUE },
        ColorCard { name: "Purple", color: PURPLE },
        ColorCard { name: "Orange", color: ORANGE },
    ];

    let source_column = View::new()
        .style(
            Style::new()
                .column()
                .gap(12.0)
                .padding(16.0)
                .background(CARD_BG)
                .corner_radius(16.0),
        )
        .child(
            View::new()
                .text("Drag from here")
                .font_size(14.0)
                .text_color(TEXT_DIM),
        )
        .children(cards.iter().map(make_drag_card));

    let target_column = View::new()
        .style(
            Style::new()
                .column()
                .gap(12.0)
                .padding(16.0)
                .background(CARD_BG)
                .corner_radius(16.0),
        )
        .child(
            View::new()
                .text("Drop here")
                .font_size(14.0)
                .text_color(TEXT_DIM),
        )
        .children(
            slots
                .iter()
                .enumerate()
                .map(|(i, s)| make_drop_slot(i, s)),
        );

    View::new()
        .style(
            Style::new()
                .width(width)
                .height(height)
                .background(BG)
                .column()
                .align(AlignItems::Center)
                .justify(JustifyContent::Center)
                .gap(24.0)
                .padding(32.0),
        )
        .children([
            // Title
            View::new()
                .text("Drag & Drop Demo")
                .font_size(24.0)
                .text_color(TEXT),
            View::new()
                .text("Drag colored cards into the slots")
                .font_size(14.0)
                .text_color(TEXT_DIM),
            // Content row
            View::new()
                .style(
                    Style::new()
                        .flex_direction(FlexDirection::Row)
                        .gap(48.0)
                        .align(AlignItems::Start),
                )
                .children([source_column, target_column]),
        ])
}

// ============================================================================
// Application
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    view_tree: Option<ViewTree>,
    start_time: Instant,
    slots: Vec<Rc<Cell<Option<Color>>>>,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            view_tree: None,
            start_time: Instant::now(),
            slots: (0..5).map(|_| Rc::new(Cell::new(None))).collect(),
        }
    }

    fn rebuild_ui(&mut self) {
        let Some(renderer) = &self.renderer else { return };
        let (w, h) = renderer.size();
        let root = build_ui(w, h, &self.slots);

        if let Some(tree) = &mut self.view_tree {
            // Use set_root to preserve drag state across rebuilds
            if let Err(e) = tree.set_root(root) {
                eprintln!("Failed to rebuild UI: {e}");
            }
        } else {
            match ViewTree::new(root) {
                Ok(tree) => self.view_tree = Some(tree),
                Err(e) => eprintln!("Failed to build UI: {e}"),
            }
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window = Arc::new(
            event_loop
                .create_window(
                    WindowAttributes::default()
                        .with_title("Lumina - Drag & Drop Demo")
                        .with_inner_size(winit::dpi::LogicalSize::new(700, 550)),
                )
                .unwrap(),
        );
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
        self.rebuild_ui();

        println!("Lumina - Drag & Drop Demo");
        println!("Drag colored cards from left to right slots.");
        println!("Press Escape to cancel a drag, Q to quit.");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let (Some(renderer), Some(tree)) = (&mut self.renderer, &mut self.view_tree) else {
            return;
        };

        match &event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event: key, .. } if key.state.is_pressed() => {
                if let PhysicalKey::Code(KeyCode::KeyQ) = key.physical_key {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) => {
                renderer.resize(size.width, size.height);
                // Rebuild will happen below after dispatch
            }
            _ => {}
        }

        // Dispatch all events through the ViewTree (handles drag, hover, keyboard)
        renderer.dispatch_event(tree, &event);

        // Rebuild the UI on every frame so drop state is reflected
        // (In a real app you'd use signals/reactivity instead)
        if matches!(event, WindowEvent::RedrawRequested) {
            // Rebuild to reflect any drops
            self.rebuild_ui();
            let tree = self.view_tree.as_mut().unwrap();
            let renderer = self.renderer.as_mut().unwrap();

            let time = self.start_time.elapsed().as_secs_f32();

            let result = renderer
                .frame(
                    wgpu::Color {
                        r: 0.06,
                        g: 0.06,
                        b: 0.10,
                        a: 1.0,
                    },
                    time,
                )
                .map(|frame| frame.animated_view_tree(tree).present());

            match result {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => eprintln!("Render error: {e}"),
                Err(e) => eprintln!("Frame error: {e}"),
            }

            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(ref window) = self.window {
            window.request_redraw();
        }
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
