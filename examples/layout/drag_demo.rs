//! Drag and Drop Demo
//!
//! Demonstrates Lumina's internal view-to-view drag and drop system.
//!
//! - **Drag sources**: Colored cards on the left that can be dragged
//! - **Drop targets**: Slots on the right that accept `ColorCard` payloads via `accepts::<ColorCard>()`
//! - **Type-checked payloads**: Drop targets validate payloads using `DragData` type matching
//! - **Visual feedback**: Drop targets highlight when a valid drag hovers over them
//! - **Escape to cancel**: Press Escape during a drag to cancel it
//!
//! Controls:
//! - Mouse drag: Drag colored cards from left to right slots
//! - R / Reset button: Clear all filled slots
//! - Escape: Cancel active drag
//! - Q: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::Cell;
use std::rc::Rc;

use lumina::api::drag::accepts;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{
    AlignItems, Color, CursorStyle, DragData, EventResult, FlexDirection, JustifyContent, Radius,
    Space, Style, StyleOverride, TextTier, View, ViewTree,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

// ============================================================================
// Payload types
// ============================================================================

/// A color card that can be dragged.
#[derive(Debug, Clone, Copy)]
struct ColorCard {
    name: &'static str,
    color: Color,
}

// ============================================================================
// Colors
// ============================================================================

// All colors in sRGB via from_hex (Lumina's pipeline is linear internally)
const BG: Color = Color::hex(0x111118);
const CARD_BG: Color = Color::hex(0x1E1E2A);
const SLOT_BG: Color = Color::hex(0x1A1A24);
const SLOT_BORDER: Color = Color::hex(0x3A3A50);
const TEXT: Color = Color::hex(0xFFFFFF);
const TEXT_DIM: Color = Color::hex(0x888899);
const DROP_HIGHLIGHT: Color = Color::hex(0x4DA6FF);

const RED: Color = Color::hex(0xEF4444);
const GREEN: Color = Color::hex(0x22C55E);
const BLUE: Color = Color::hex(0x3B82F6);
const PURPLE: Color = Color::hex(0xA855F7);
const ORANGE: Color = Color::hex(0xF97316);

// ============================================================================
// UI Building
// ============================================================================

fn make_drag_card(card: &ColorCard) -> View {
    let name = card.name;
    View::new()
        .key(format!("card-{}", card.name))
        .draggable(DragData::new(*card))
        .on_drag_start(move |_data| {
            println!("[drag] Started dragging: {name}");
            EventResult::Consume
        })
        .style(
            Style::new()
                .width(130.0)
                .height(64.0)
                .background(card.color)
                .corner_radius(Radius::Xl)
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
        .child(
            View::new()
                .text(card.name)
                .text_tier(TextTier::Subheading)
                .text_color(TEXT),
        )
}

fn make_drop_slot(index: usize, filled: &Rc<Cell<Option<ColorCard>>>) -> View {
    let filled_card = filled.get();

    let (bg, label) = if let Some(card) = filled_card {
        (card.color, card.name)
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
                filled.set(Some(*card));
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
                .width(130.0)
                .height(64.0)
                .background(bg)
                .corner_radius(Radius::Xl)
                .border(1.0, SLOT_BORDER)
                .center(),
        )
        .hover_style(StyleOverride::new().border_color(Color::hex(0x505068)))
        .child(
            View::new()
                .text(label)
                .text_tier(TextTier::Callout)
                .text_color(if filled_card.is_some() {
                    TEXT
                } else {
                    TEXT_DIM
                }),
        )
}

fn build_ui(width: f32, height: f32, slots: &[Rc<Cell<Option<ColorCard>>>]) -> View {
    let cards = [
        ColorCard {
            name: "Red",
            color: RED,
        },
        ColorCard {
            name: "Green",
            color: GREEN,
        },
        ColorCard {
            name: "Blue",
            color: BLUE,
        },
        ColorCard {
            name: "Purple",
            color: PURPLE,
        },
        ColorCard {
            name: "Orange",
            color: ORANGE,
        },
    ];

    let source_column = View::new()
        .style(
            Style::new()
                .column()
                .gap(Space::Md)
                .padding(Space::Lg)
                .background(CARD_BG)
                .corner_radius(Radius::Xl),
        )
        .child(
            View::new()
                .text("Drag from here")
                .text_tier(TextTier::Body)
                .text_color(TEXT_DIM),
        )
        .children(cards.iter().map(make_drag_card));

    let target_column = View::new()
        .style(
            Style::new()
                .column()
                .gap(Space::Md)
                .padding(Space::Lg)
                .background(CARD_BG)
                .corner_radius(Radius::Xl),
        )
        .child(
            View::new()
                .text("Drop here")
                .text_tier(TextTier::Body)
                .text_color(TEXT_DIM),
        )
        .children(slots.iter().enumerate().map(|(i, s)| make_drop_slot(i, s)));

    let slots_for_reset: Vec<_> = slots.to_vec();
    let reset_button = View::new()
        .key("reset-slots")
        .on_click(move || {
            for slot in &slots_for_reset {
                slot.set(None);
            }
            println!("[drag] Reset all slots");
        })
        .style(
            Style::new()
                .background(CARD_BG)
                .padding_vh(Space::Sm, Space::Lg)
                .corner_radius(Radius::Lg)
                .border(1.0, SLOT_BORDER)
                .cursor(CursorStyle::Pointer),
        )
        .hover_style(
            StyleOverride::new()
                .background(Color::hex(0x282838))
                .border_color(DROP_HIGHLIGHT),
        )
        .child(
            View::new()
                .text("Reset Slots (R)")
                .text_tier(TextTier::Control)
                .text_color(TEXT),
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
                .gap(Space::Md)
                .padding(Space::Lg),
        )
        .children([
            // Title
            View::new()
                .text("Drag & Drop Demo")
                .text_tier(TextTier::Title)
                .text_color(TEXT),
            View::new()
                .text("Drag cards to slots | R: Reset | Esc: Cancel drag | Q: Quit")
                .text_tier(TextTier::Caption)
                .text_color(TEXT_DIM),
            // Content row
            View::new()
                .style(
                    Style::new()
                        .flex_direction(FlexDirection::Row)
                        .gap(Space::Xxl)
                        .align(AlignItems::Start),
                )
                .children([source_column, target_column]),
            reset_button,
        ])
}

// ============================================================================
// Application
// ============================================================================

struct DragApp {
    view_tree: Option<ViewTree>,
    slots: Vec<Rc<Cell<Option<ColorCard>>>>,
    needs_rebuild: bool,
    animating: bool,
}

impl DragApp {
    fn new() -> Self {
        Self {
            view_tree: None,
            slots: (0..5).map(|_| Rc::new(Cell::new(None))).collect(),
            needs_rebuild: true,
            animating: false,
        }
    }

    fn reset_slots(&mut self) {
        for slot in &self.slots {
            slot.set(None);
        }
        self.needs_rebuild = true;
        println!("[drag] Reset all slots");
    }

    fn snapshot_slots(&self) -> [Option<&'static str>; 5] {
        [
            self.slots[0].get().map(|c| c.name),
            self.slots[1].get().map(|c| c.name),
            self.slots[2].get().map(|c| c.name),
            self.slots[3].get().map(|c| c.name),
            self.slots[4].get().map(|c| c.name),
        ]
    }

    fn rebuild_ui(&mut self, width: f32, height: f32) {
        let root = build_ui(width, height, &self.slots);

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
        self.needs_rebuild = false;
    }
}

impl App for DragApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        let (w, h) = renderer.size();
        self.rebuild_ui(w, h);

        println!("Lumina - Drag & Drop Demo");
        println!("Drag cards to slots | R: Reset | Esc: Cancel drag | Q: Quit");
        Ok(())
    }

    fn is_animating(&self) -> bool {
        self.animating
            || self
                .view_tree
                .as_ref()
                .is_some_and(|t| t.drag_position().is_some())
    }

    // Opts into the runner's F12 inspector (with --features devtools).
    fn view_tree(&self) -> Option<&ViewTree> {
        self.view_tree.as_ref()
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let WindowEvent::KeyboardInput { event: key, .. } = event
            && key.state.is_pressed()
        {
            match key.physical_key {
                PhysicalKey::Code(KeyCode::KeyQ) => cx.exit(),
                PhysicalKey::Code(KeyCode::KeyR) => {
                    self.reset_slots();
                    cx.request_frame();
                }
                _ => {}
            }
        }

        if matches!(event, WindowEvent::Resized(_)) {
            self.needs_rebuild = true;
        }

        let before = self.snapshot_slots();
        if let Some(tree) = &mut self.view_tree {
            let handled = cx.renderer.dispatch_to_tree(tree, event);
            if handled
                || cx.renderer.interaction_state().is_animating()
                || tree.drag_position().is_some()
            {
                self.animating = true;
                cx.request_frame();
            }
        }
        if self.snapshot_slots() != before {
            self.needs_rebuild = true;
            cx.request_frame();
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        if self.needs_rebuild {
            self.rebuild_ui(frame.width, frame.height);
        }
        let Some(tree) = &mut self.view_tree else {
            return Ok(());
        };
        let dt = frame.clamped_dt();
        frame.renderer.interaction_state_mut().tick_frame(tree, dt);
        self.animating =
            frame.renderer.interaction_state().is_animating() || tree.drag_position().is_some();

        frame
            .renderer
            .frame(
                wgpu::Color {
                    r: 0.06,
                    g: 0.06,
                    b: 0.10,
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
    AppLoop::new("Lumina - Drag & Drop Demo")
        .size(760, 680)
        .run(DragApp::new())
        .expect("event loop failed");
}
