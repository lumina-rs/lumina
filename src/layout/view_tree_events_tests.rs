//! Unit tests for `ViewTree` event dispatch, focus, scrolling, and gestures.

use super::*;
use crate::api::design::Space;
use crate::api::events::{
    EventResult, KeyEvent, MagnifyEvent, Modifiers, PointerEvent, PointerEventKind, PointerType,
    ScrollEvent, ScrollPhase,
};
use crate::api::shortcuts::Key;
use crate::api::{Style, View};
use crate::layout::{InteractionContext, RenderTransform};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

/// Helper to create a PointerEvent at (x, y) with button 0.
fn pointer_event(x: f32, y: f32) -> PointerEvent {
    PointerEvent {
        x,
        y,
        local_x: 0.0,
        local_y: 0.0,
        button: 0,
        click_count: 1,
        pointer_type: PointerType::Mouse,
        modifiers: Modifiers::default(),
        buttons_down: 0,
        view_width: 0.0,
        view_height: 0.0,
        parent_width: 0.0,
        parent_height: 0.0,
        scale: 1.0,
    }
}

/// Helper to create a PointerEvent with a specific button.
fn pointer_event_button(x: f32, y: f32, button: u8) -> PointerEvent {
    PointerEvent {
        button,
        ..pointer_event(x, y)
    }
}

/// Build a simple tree with a single interactive child centered at known coords.
fn tree_with_button(key: &'static str) -> (super::ViewTree, crate::api::ViewId) {
    let btn = View::new()
        .key(key)
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});
    let btn_id = btn.id();
    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);
    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    (tree, btn_id)
}

// ======================================================================
// dispatch_click
// ======================================================================

#[test]
fn dispatch_click_calls_on_click_handler() {
    let clicked = Arc::new(AtomicBool::new(false));
    let clicked_clone = clicked.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(move || {
            clicked_clone.store(true, Ordering::SeqCst);
        });
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();

    let consumed = tree.dispatch_click(btn_id);
    assert!(consumed);
    assert!(clicked.load(Ordering::SeqCst));
}

#[test]
fn dispatch_click_returns_false_without_handler() {
    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0));
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();

    let consumed = tree.dispatch_click(btn_id);
    assert!(!consumed);
}

#[test]
fn dispatch_click_uses_keyboard_pointer_type() {
    let was_keyboard = Arc::new(AtomicBool::new(false));
    let was_keyboard_clone = was_keyboard.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click_event(move |e| {
            was_keyboard_clone.store(
                matches!(e.pointer_type, PointerType::Keyboard),
                Ordering::SeqCst,
            );
            EventResult::Consume
        });
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();

    tree.dispatch_click(btn_id);
    assert!(was_keyboard.load(Ordering::SeqCst));
}

// ======================================================================
// update_click_count
// ======================================================================

#[test]
fn update_click_count_single_click() {
    let (mut tree, _) = tree_with_button("btn");
    let count = tree.update_click_count(0, 50.0, 25.0);
    assert_eq!(count, 1);
}

#[test]
fn update_click_count_double_click() {
    let (mut tree, _) = tree_with_button("btn");
    tree.set_double_click_interval(Duration::from_secs(1));
    tree.set_double_click_distance(10.0);

    let _first = tree.update_click_count(0, 50.0, 25.0);
    let second = tree.update_click_count(0, 50.0, 25.0);
    assert_eq!(second, 2);
}

#[test]
fn update_click_count_triple_click() {
    let (mut tree, _) = tree_with_button("btn");
    tree.set_double_click_interval(Duration::from_secs(1));
    tree.set_double_click_distance(10.0);

    tree.update_click_count(0, 50.0, 25.0);
    tree.update_click_count(0, 50.0, 25.0);
    let third = tree.update_click_count(0, 50.0, 25.0);
    assert_eq!(third, 3);
}

#[test]
fn update_click_count_caps_at_three() {
    let (mut tree, _) = tree_with_button("btn");
    tree.set_double_click_interval(Duration::from_secs(1));
    tree.set_double_click_distance(10.0);

    tree.update_click_count(0, 50.0, 25.0);
    tree.update_click_count(0, 50.0, 25.0);
    tree.update_click_count(0, 50.0, 25.0);
    let fourth = tree.update_click_count(0, 50.0, 25.0);
    assert_eq!(fourth, 3); // capped at 3
}

#[test]
fn update_click_count_resets_on_distance() {
    let (mut tree, _) = tree_with_button("btn");
    tree.set_double_click_interval(Duration::from_secs(1));
    tree.set_double_click_distance(4.0);

    tree.update_click_count(0, 50.0, 25.0);
    // Far away — should reset
    let second = tree.update_click_count(0, 100.0, 100.0);
    assert_eq!(second, 1);
}

// ======================================================================
// handle_result
// ======================================================================

#[test]
fn handle_result_propagate_returns_false() {
    let (mut tree, btn_id) = tree_with_button("btn");
    let result = tree.handle_result(EventResult::Propagate, btn_id);
    assert!(!result);
    assert!(tree.captured().is_none());
}

#[test]
fn handle_result_consume_returns_true() {
    let (mut tree, btn_id) = tree_with_button("btn");
    let result = tree.handle_result(EventResult::Consume, btn_id);
    assert!(result);
    assert!(tree.captured().is_none());
}

#[test]
fn handle_result_consume_and_capture_captures_view() {
    let (mut tree, btn_id) = tree_with_button("btn");
    let result = tree.handle_result(EventResult::ConsumeAndCapture, btn_id);
    assert!(result);
    assert_eq!(tree.captured(), Some(btn_id));
}

#[test]
fn handle_result_release_clears_capture() {
    let (mut tree, btn_id) = tree_with_button("btn");
    tree.capture_pointer(btn_id);
    assert_eq!(tree.captured(), Some(btn_id));

    let result = tree.handle_result(EventResult::Release, btn_id);
    assert!(result);
    assert!(tree.captured().is_none());
}

// ======================================================================
// handle_pointer_event — pointer routing
// ======================================================================

#[test]
fn pointer_down_sets_pressed_state() {
    let (mut tree, _) = tree_with_button("btn");
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    assert!(state.is_pressed("btn"));
}

#[test]
fn pointer_up_clears_pressed_state() {
    let (mut tree, _) = tree_with_button("btn");
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    assert!(state.is_pressed("btn"));

    tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
    assert!(!state.is_pressed("btn"));
}

#[test]
fn pointer_down_sets_focus() {
    let (mut tree, _) = tree_with_button("btn");
    let mut state = InteractionContext::new();

    assert!(state.focused().is_none());
    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    assert_eq!(state.focused(), Some("btn"));
}

#[test]
fn pointer_down_clears_focus_visible() {
    let (mut tree, _) = tree_with_button("btn");
    let mut state = InteractionContext::new();
    state.set_focus_visible(true);

    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    assert!(!state.is_focus_visible());
}

#[test]
fn pointer_event_routes_to_captured_view() {
    let captured_flag = Arc::new(AtomicBool::new(false));
    let flag = captured_flag.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_pointer_move(move |_| {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();

    // Capture to btn, then move outside its bounds
    tree.capture_pointer(btn_id);
    let mut state = InteractionContext::new();
    tree.handle_pointer_event(
        &mut state,
        pointer_event(350.0, 250.0),
        PointerEventKind::Move,
    );

    assert!(captured_flag.load(Ordering::SeqCst));
}

#[test]
fn pointer_miss_returns_false() {
    let (mut tree, _) = tree_with_button("btn");
    let mut state = InteractionContext::new();

    // Click far outside any view
    let handled = tree.handle_pointer_event(
        &mut state,
        pointer_event(399.0, 299.0),
        PointerEventKind::Down,
    );
    // The root is 400x300, so (399, 299) hits root but root has no handler
    // so we get false
    assert!(!handled);
}

// ======================================================================
// hover / mouse enter / mouse leave
// ======================================================================

#[test]
fn pointer_move_sets_hover() {
    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    assert!(state.hovered().is_none());
    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Move,
    );
    assert_eq!(state.hovered(), Some("btn"));
}

#[test]
fn pointer_move_clears_hover_on_leave() {
    let (mut tree, _) = tree_with_button("btn");
    let mut state = InteractionContext::new();

    // Move over the button
    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Move,
    );
    assert_eq!(state.hovered(), Some("btn"));

    // Move away from the button (but still within root)
    tree.handle_pointer_event(
        &mut state,
        pointer_event(350.0, 250.0),
        PointerEventKind::Move,
    );
    assert!(state.hovered().is_none());
}

#[test]
fn mouse_enter_handler_fires_on_hover() {
    let entered = Arc::new(AtomicBool::new(false));
    let entered_clone = entered.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {})
        .on_mouse_enter(move |_| {
            entered_clone.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Move,
    );
    assert!(entered.load(Ordering::SeqCst));
}

/// Hover is one key on the shared `InteractionContext`, but each tree
/// resolves keys only within itself. A pointer crossing into an overlay
/// above the hovered view used to strand it hovered: the overlay could not
/// find it to fire the leave, and its own tree never saw the move. That is
/// how a menu row whose submenu the pointer entered kept its highlight and
/// never scheduled its close.
#[test]
fn mouse_leave_fires_when_the_pointer_crosses_into_an_overlay() {
    let left = Arc::new(AtomicBool::new(false));
    let left_clone = left.clone();

    let row = View::new()
        .key("row")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {})
        .on_mouse_leave(move |_| {
            left_clone.store(true, Ordering::SeqCst);
            EventResult::Consume
        });
    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(row);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();

    // A layer of the same size as the row, offset clear of it.
    let panel = View::new()
        .key("panel")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});
    let mut overlay_tree = super::ViewTree::new(panel).expect("overlay tree");
    overlay_tree.compute_layout(400.0, 300.0).unwrap();
    overlay_tree.set_transform(crate::layout::RenderTransform::with_offset(200.0, 0.0));
    tree.set_overlay(crate::layout::OverlayLayer::new("panel", overlay_tree).blocks_pointer(false));

    let mut state = InteractionContext::new();

    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Move,
    );
    assert_eq!(state.hovered(), Some("row"));
    assert!(!left.load(Ordering::SeqCst));

    // Into the overlay, which owns neither the row nor its handler.
    tree.handle_pointer_event(
        &mut state,
        pointer_event(250.0, 25.0),
        PointerEventKind::Move,
    );

    assert!(
        left.load(Ordering::SeqCst),
        "the row's tree must fire its leave when an overlay takes the pointer"
    );
    assert_eq!(state.hovered(), Some("panel"));
}

#[test]
fn mouse_leave_handler_fires_on_unhover() {
    let left = Arc::new(AtomicBool::new(false));
    let left_clone = left.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {})
        .on_mouse_leave(move |_| {
            left_clone.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Hover the button
    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Move,
    );
    assert!(!left.load(Ordering::SeqCst));

    // Leave the button
    tree.handle_pointer_event(
        &mut state,
        pointer_event(350.0, 250.0),
        PointerEventKind::Move,
    );
    assert!(left.load(Ordering::SeqCst));
}

// ======================================================================
// on_click with pointer up after pointer down
// ======================================================================

#[test]
fn click_fires_on_pointer_up_at_same_view() {
    let clicked = Arc::new(AtomicBool::new(false));
    let flag = clicked.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(move || {
            flag.store(true, Ordering::SeqCst);
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
    assert!(clicked.load(Ordering::SeqCst));
}

#[test]
fn click_does_not_fire_if_pointer_up_on_different_view() {
    let clicked = Arc::new(AtomicBool::new(false));
    let flag = clicked.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(move || {
            flag.store(true, Ordering::SeqCst);
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Down on button
    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    // Up on root (outside button)
    tree.handle_pointer_event(
        &mut state,
        pointer_event(350.0, 250.0),
        PointerEventKind::Up,
    );
    assert!(!clicked.load(Ordering::SeqCst));
}

// ======================================================================
// on_double_click
// ======================================================================

#[test]
fn double_click_handler_fires_on_double_click() {
    let double_clicked = Arc::new(AtomicBool::new(false));
    let flag = double_clicked.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {})
        .on_double_click(move |_| {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    tree.set_double_click_interval(Duration::from_secs(1));
    let mut state = InteractionContext::new();

    // First click
    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);

    // Second click (double)
    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);

    assert!(double_clicked.load(Ordering::SeqCst));
}

// ======================================================================
// on_context_menu
// ======================================================================

#[test]
fn context_menu_fires_on_right_click() {
    let ctx_fired = Arc::new(AtomicBool::new(false));
    let flag = ctx_fired.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {})
        .on_context_menu(move |_| {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Right-click: down and up with button 1
    tree.handle_pointer_event(
        &mut state,
        pointer_event_button(50.0, 25.0, 1),
        PointerEventKind::Down,
    );
    tree.handle_pointer_event(
        &mut state,
        pointer_event_button(50.0, 25.0, 1),
        PointerEventKind::Up,
    );

    assert!(ctx_fired.load(Ordering::SeqCst));
}

// ======================================================================
// on_pointer_down / on_pointer_up
// ======================================================================

#[test]
fn pointer_down_handler_called() {
    let down_fired = Arc::new(AtomicBool::new(false));
    let flag = down_fired.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_pointer_down(move |_| {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    assert!(down_fired.load(Ordering::SeqCst));
}

#[test]
fn pointer_up_handler_called() {
    let up_fired = Arc::new(AtomicBool::new(false));
    let flag = up_fired.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_pointer_up(move |_| {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
    assert!(up_fired.load(Ordering::SeqCst));
}

// ======================================================================
// Draggable views: click-through when threshold not crossed
// ======================================================================

#[test]
fn draggable_view_fires_on_pointer_down() {
    use crate::api::drag::DragData;

    let down_fired = Arc::new(AtomicBool::new(false));
    let flag = down_fired.clone();

    let btn = View::new()
        .key("drag-btn")
        .style(Style::new().width(100.0).height(50.0))
        .draggable(DragData::new("payload"))
        .on_pointer_down(move |_| {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    assert!(
        down_fired.load(Ordering::SeqCst),
        "on_pointer_down should fire even on draggable views"
    );
}

#[test]
fn draggable_view_fires_on_click_when_threshold_not_crossed() {
    use crate::api::drag::DragData;

    let click_fired = Arc::new(AtomicBool::new(false));
    let flag = click_fired.clone();

    let btn = View::new()
        .key("drag-btn")
        .style(Style::new().width(100.0).height(50.0))
        .draggable(DragData::new("payload"))
        .on_click(move || {
            flag.store(true, Ordering::SeqCst);
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Click: down then up at same position (no drag threshold crossed)
    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
    assert!(
        click_fired.load(Ordering::SeqCst),
        "on_click should fire on draggable views when drag threshold is not crossed"
    );
}

#[test]
fn draggable_view_does_not_fire_click_when_drag_activates() {
    use crate::api::drag::DragData;

    let click_fired = Arc::new(AtomicBool::new(false));
    let flag = click_fired.clone();

    let btn = View::new()
        .key("drag-btn")
        .style(Style::new().width(100.0).height(50.0))
        .draggable(DragData::new("payload"))
        .on_click(move || {
            flag.store(true, Ordering::SeqCst);
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Down, then move far past threshold (default 5px), then up
    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    tree.handle_pointer_event(
        &mut state,
        pointer_event(70.0, 25.0),
        PointerEventKind::Move,
    );
    tree.handle_pointer_event(&mut state, pointer_event(70.0, 25.0), PointerEventKind::Up);
    assert!(
        !click_fired.load(Ordering::SeqCst),
        "on_click should NOT fire when drag threshold was crossed"
    );
}

// ======================================================================
// change_focus / on_focus / on_blur callbacks
// ======================================================================

#[test]
fn focus_change_fires_on_focus_callback() {
    let focused = Arc::new(AtomicBool::new(false));
    let flag = focused.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {})
        .on_focus(move || {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Click to focus
    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    assert!(focused.load(Ordering::SeqCst));
}

#[test]
fn focus_change_fires_on_blur_callback() {
    let blurred = Arc::new(AtomicBool::new(false));
    let blur_flag = blurred.clone();

    let btn1 = View::new()
        .key("btn1")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {})
        .on_blur(move || {
            blur_flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let btn2 = View::new()
        .key("btn2")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .children(vec![btn1, btn2]);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Focus btn1 (at x=0..100)
    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
    assert!(!blurred.load(Ordering::SeqCst));

    // Focus btn2 (at x=100..200) — should blur btn1
    tree.handle_pointer_event(
        &mut state,
        pointer_event(150.0, 25.0),
        PointerEventKind::Down,
    );
    assert!(blurred.load(Ordering::SeqCst));
}

// ======================================================================
// handle_scroll_event
// ======================================================================

#[test]
fn scroll_event_dispatched_to_handler() {
    let scrolled = Arc::new(AtomicBool::new(false));
    let flag = scrolled.clone();

    let scroller = View::new()
        .key("scroller")
        .style(Style::new().width(200.0).height(200.0))
        .on_scroll(move |_| {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(scroller);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    let scroll = ScrollEvent {
        x: 100.0,
        y: 100.0,
        delta_x: 0.0,
        delta_y: 10.0,
        precise: false,
        phase: ScrollPhase::Unknown,
        momentum: false,
        modifiers: Modifiers::default(),
    };

    let handled = tree.handle_scroll_event(&mut state, scroll);
    assert!(handled);
    assert!(scrolled.load(Ordering::SeqCst));
}

#[test]
fn scroll_event_bubbles_to_scrollable_parent() {
    let scrolled = Arc::new(AtomicBool::new(false));
    let flag = scrolled.clone();

    let child = View::new()
        .key("child")
        .style(Style::new().width(100.0).height(100.0))
        .on_click(|| {});

    let parent = View::new()
        .key("parent")
        .style(Style::new().width(200.0).height(200.0))
        .on_scroll(move |_| {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        })
        .child(child);

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(parent);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Scroll over child — should bubble to parent
    let scroll = ScrollEvent {
        x: 50.0,
        y: 50.0,
        delta_x: 0.0,
        delta_y: 10.0,
        precise: false,
        phase: ScrollPhase::Unknown,
        momentum: false,
        modifiers: Modifiers::default(),
    };
    let handled = tree.handle_scroll_event(&mut state, scroll);
    assert!(handled);
    assert!(scrolled.load(Ordering::SeqCst));
}

// ======================================================================
// handle_magnify_event
// ======================================================================

#[test]
fn magnify_event_dispatched_to_handler() {
    use crate::api::events::GesturePhase;

    let magnified = Arc::new(AtomicBool::new(false));
    let flag = magnified.clone();
    let received_delta = Arc::new(std::sync::Mutex::new(0.0_f32));
    let delta_out = received_delta.clone();

    let zoom_view = View::new()
        .key("zoomable")
        .style(Style::new().width(200.0).height(200.0))
        .on_magnify(move |e| {
            flag.store(true, Ordering::SeqCst);
            *delta_out.lock().unwrap() = e.delta;
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(zoom_view);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    let magnify = MagnifyEvent {
        x: 100.0,
        y: 100.0,
        delta: 0.05,
        phase: GesturePhase::Changed,
        modifiers: Modifiers::default(),
    };

    let handled = tree.handle_magnify_event(&mut state, magnify);
    assert!(handled);
    assert!(magnified.load(Ordering::SeqCst));
    assert!(((*received_delta.lock().unwrap()) - 0.05).abs() < f32::EPSILON);
}

#[test]
fn magnify_event_bubbles_to_magnifiable_parent() {
    use crate::api::events::GesturePhase;

    let magnified = Arc::new(AtomicBool::new(false));
    let flag = magnified.clone();

    let child = View::new()
        .key("child")
        .style(Style::new().width(100.0).height(100.0))
        .on_click(|| {});

    let parent = View::new()
        .key("parent")
        .style(Style::new().width(200.0).height(200.0))
        .on_magnify(move |_| {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        })
        .child(child);

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(parent);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Magnify over child — should bubble to parent
    let magnify = MagnifyEvent {
        x: 50.0,
        y: 50.0,
        delta: -0.1,
        phase: GesturePhase::Changed,
        modifiers: Modifiers::default(),
    };
    let handled = tree.handle_magnify_event(&mut state, magnify);
    assert!(handled);
    assert!(magnified.load(Ordering::SeqCst));
}

#[test]
fn magnify_event_not_handled_without_handler() {
    use crate::api::events::GesturePhase;

    let child = View::new()
        .key("child")
        .style(Style::new().width(100.0).height(100.0));

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(child);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    let magnify = MagnifyEvent {
        x: 50.0,
        y: 50.0,
        delta: 0.1,
        phase: GesturePhase::Started,
        modifiers: Modifiers::default(),
    };
    let handled = tree.handle_magnify_event(&mut state, magnify);
    assert!(!handled);
}

// ======================================================================
// handle_key_event — Tab navigation
// ======================================================================

#[test]
fn tab_key_moves_focus_forward() {
    let btn1 = View::new()
        .key("btn1")
        .tab_index(1)
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});
    let btn2 = View::new()
        .key("btn2")
        .tab_index(2)
        .style(Style::new().width(100.0).height(50.0).margin_left(100.0))
        .on_click(|| {});

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .children(vec![btn1, btn2]);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Tab should focus btn1
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
    assert_eq!(state.focused(), Some("btn1"));

    // Tab again should focus btn2
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
    assert_eq!(state.focused(), Some("btn2"));
}

#[test]
fn shift_tab_moves_focus_backward() {
    let btn1 = View::new()
        .key("btn1")
        .tab_index(1)
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});
    let btn2 = View::new()
        .key("btn2")
        .tab_index(2)
        .style(Style::new().width(100.0).height(50.0).margin_left(100.0))
        .on_click(|| {});

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .children(vec![btn1, btn2]);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Tab to btn1
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
    assert_eq!(state.focused(), Some("btn1"));

    // Tab to btn2
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
    assert_eq!(state.focused(), Some("btn2"));

    // Shift+Tab back to btn1
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, shift));
    assert_eq!(state.focused(), Some("btn1"));
}

#[test]
fn tab_sets_focus_visible() {
    let (mut tree, _) = tree_with_button("btn");
    let mut state = InteractionContext::new();

    assert!(!state.is_focus_visible());
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
    assert!(state.is_focus_visible());
}

// ======================================================================
// handle_key_event — Space/Enter activation
// ======================================================================

#[test]
fn space_on_focused_triggers_click() {
    let clicked = Arc::new(AtomicBool::new(false));
    let flag = clicked.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(move || {
            flag.store(true, Ordering::SeqCst);
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Tab to focus btn
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
    assert_eq!(state.focused(), Some("btn"));

    // Space activates
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Space, Modifiers::default()));
    assert!(clicked.load(Ordering::SeqCst));
}

#[test]
fn enter_on_focused_triggers_click() {
    let clicked = Arc::new(AtomicBool::new(false));
    let flag = clicked.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(move || {
            flag.store(true, Ordering::SeqCst);
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Tab to focus btn
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));

    // Enter activates
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Enter, Modifiers::default()));
    assert!(clicked.load(Ordering::SeqCst));
}

// ======================================================================
// handle_key_event — key_down / key_up dispatch
// ======================================================================

#[test]
fn key_down_dispatched_to_focused_view() {
    let key_count = Arc::new(AtomicU32::new(0));
    let counter = key_count.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {})
        .on_key_down(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Tab to focus, then press a key
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
    tree.handle_key_event(&mut state, KeyEvent::down(Key::A, Modifiers::default()));

    assert_eq!(key_count.load(Ordering::SeqCst), 1);
}

#[test]
fn key_up_dispatched_to_focused_view() {
    let key_up_fired = Arc::new(AtomicBool::new(false));
    let flag = key_up_fired.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {})
        .on_key_up(move |_| {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Tab to focus, then key up
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
    tree.handle_key_event(&mut state, KeyEvent::up(Key::A, Modifiers::default()));

    assert!(key_up_fired.load(Ordering::SeqCst));
}

#[test]
fn key_event_not_handled_without_focus() {
    let (mut tree, _) = tree_with_button("btn");
    let mut state = InteractionContext::new();

    // No focus — key event should not be handled
    let handled = tree.handle_key_event(&mut state, KeyEvent::down(Key::A, Modifiers::default()));
    assert!(!handled);
}

// ======================================================================
// handle_key_event — Arrow key navigation in focus groups
// ======================================================================

#[test]
fn arrow_keys_navigate_within_focus_group() {
    let btn1 = View::new()
        .key("btn1")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {})
        .focus_group("nav");
    let btn2 = View::new()
        .key("btn2")
        .style(Style::new().width(100.0).height(50.0).margin_left(100.0))
        .on_click(|| {})
        .focus_group("nav");

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .children(vec![btn1, btn2]);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Tab to focus btn1
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
    assert_eq!(state.focused(), Some("btn1"));

    // Right arrow should move to btn2 (btn2 is to the right)
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Right, Modifiers::default()));
    assert_eq!(state.focused(), Some("btn2"));

    // Left arrow should move back to btn1
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Left, Modifiers::default()));
    assert_eq!(state.focused(), Some("btn1"));
}

#[test]
fn arrow_keys_do_nothing_without_focus_group() {
    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Tab to focus btn
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
    assert_eq!(state.focused(), Some("btn"));

    // Arrow key shouldn't change focus (no focus group)
    let handled =
        tree.handle_key_event(&mut state, KeyEvent::down(Key::Right, Modifiers::default()));
    assert!(!handled);
    assert_eq!(state.focused(), Some("btn"));
}

// ======================================================================
// is_view_focusable
// ======================================================================

#[test]
fn view_with_on_click_is_focusable() {
    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);
    let tree = super::ViewTree::new(root).expect("tree");

    assert!(tree.is_focusable(btn_id));
}

#[test]
fn view_with_on_focus_is_focusable() {
    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_focus(|| EventResult::Consume);
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);
    let tree = super::ViewTree::new(root).expect("tree");

    assert!(tree.is_focusable(btn_id));
}

#[test]
fn view_with_on_key_down_is_focusable() {
    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_key_down(|_| EventResult::Consume);
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);
    let tree = super::ViewTree::new(root).expect("tree");

    assert!(tree.is_focusable(btn_id));
}

#[test]
fn plain_view_is_not_focusable() {
    let plain = View::new().style(Style::new().width(100.0).height(50.0));
    let plain_id = plain.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(plain);
    let tree = super::ViewTree::new(root).expect("tree");

    assert!(!tree.is_focusable(plain_id));
}

#[test]
fn disabled_interactive_view_is_not_focusable() {
    let disabled_role = View::new()
        .key("disabled-role")
        .role(crate::a11y::Role::Button)
        .a11y_disabled(true)
        .style(Style::new().width(100.0).height(40.0));
    let disabled_role_id = disabled_role.id();

    let disabled_explicit = View::new()
        .key("disabled-explicit")
        .role(crate::a11y::Role::Button)
        .focusable(true)
        .a11y_disabled(true)
        .style(Style::new().width(100.0).height(40.0));
    let disabled_explicit_id = disabled_explicit.id();

    let enabled = View::new()
        .key("enabled")
        .role(crate::a11y::Role::Button)
        .style(Style::new().width(100.0).height(40.0));
    let enabled_id = enabled.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(disabled_role)
        .child(disabled_explicit)
        .child(enabled);
    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");

    assert!(!tree.is_focusable(disabled_role_id));
    assert!(!tree.is_focusable(disabled_explicit_id));
    assert!(tree.is_focusable(enabled_id));

    let ctx = crate::InteractionContext::new();
    assert_eq!(tree.focus_next(&ctx, false), Some(enabled_id));
}

#[test]
fn focusable_false_overrides_handlers() {
    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {})
        .focusable(false);
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);
    let tree = super::ViewTree::new(root).expect("tree");

    assert!(!tree.is_focusable(btn_id));
}

#[test]
fn focusable_true_overrides_no_handlers() {
    let btn = View::new()
        .style(Style::new().width(100.0).height(50.0))
        .focusable(true);
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);
    let tree = super::ViewTree::new(root).expect("tree");

    assert!(tree.is_focusable(btn_id));
}

// ======================================================================
// cursor_for_view
// ======================================================================

#[test]
fn cursor_for_view_returns_default() {
    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0));
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);
    let tree = super::ViewTree::new(root).expect("tree");

    let cursor = tree.cursor_for_view(btn_id);
    assert_eq!(cursor, crate::api::CursorStyle::Default);
}

#[test]
fn cursor_for_view_returns_custom() {
    let btn = View::new().key("btn").style(
        Style::new()
            .width(100.0)
            .height(50.0)
            .cursor(crate::api::CursorStyle::Pointer),
    );
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);
    let tree = super::ViewTree::new(root).expect("tree");

    let cursor = tree.cursor_for_view(btn_id);
    assert_eq!(cursor, crate::api::CursorStyle::Pointer);
}

#[test]
fn cursor_for_unknown_view_returns_default() {
    let root = View::new().style(Style::new().width(400.0).height(300.0));
    let tree = super::ViewTree::new(root).expect("tree");

    let cursor = tree.cursor_for_view(ViewId(999999));
    assert_eq!(cursor, crate::api::CursorStyle::Default);
}

// ======================================================================
// capture / release pointer
// ======================================================================

#[test]
fn capture_and_release_pointer() {
    let (mut tree, btn_id) = tree_with_button("btn");

    assert!(tree.captured().is_none());

    tree.capture_pointer(btn_id);
    assert_eq!(tree.captured(), Some(btn_id));

    tree.release_pointer();
    assert!(tree.captured().is_none());
}

// ======================================================================
// set_double_click_interval / set_double_click_distance
// ======================================================================

#[test]
fn set_double_click_interval_changes_detection() {
    let (mut tree, _) = tree_with_button("btn");
    tree.set_double_click_interval(Duration::from_millis(50));

    tree.update_click_count(0, 50.0, 25.0);
    std::thread::sleep(Duration::from_millis(60));
    // Should reset because interval expired
    let count = tree.update_click_count(0, 50.0, 25.0);
    assert_eq!(count, 1);
}

#[test]
fn set_double_click_distance_changes_detection() {
    let (mut tree, _) = tree_with_button("btn");
    tree.set_double_click_interval(Duration::from_secs(1));
    tree.set_double_click_distance(2.0); // Very tight

    tree.update_click_count(0, 50.0, 25.0);
    // 3px away — should reset with distance=2.0
    let count = tree.update_click_count(0, 53.0, 25.0);
    assert_eq!(count, 1);
}

// ======================================================================
// focus_next wrapping
// ======================================================================

#[test]
fn focus_next_wraps_around() {
    let btn1 = View::new()
        .key("btn1")
        .tab_index(1)
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});
    let btn2 = View::new()
        .key("btn2")
        .tab_index(2)
        .style(Style::new().width(100.0).height(50.0).margin_left(100.0))
        .on_click(|| {});

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .children(vec![btn1, btn2]);

    let tree = super::ViewTree::new(root).expect("tree");
    let mut state = InteractionContext::new();

    // Focus btn2
    state.set_focused(Some("btn2"));

    // Next should wrap to btn1
    let next = tree.focus_next(&state, false);
    assert!(next.is_some());

    // Verify it wrapped — get the view and check its key
    let next_id = next.unwrap();
    let next_view = tree.view_at(next_id);
    assert!(next_view.is_some());
    assert_eq!(next_view.unwrap().get_key(), Some("btn1"));
}

#[test]
fn focus_next_reverse_wraps_around() {
    let btn1 = View::new()
        .key("btn1")
        .tab_index(1)
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});
    let btn2 = View::new()
        .key("btn2")
        .tab_index(2)
        .style(Style::new().width(100.0).height(50.0).margin_left(100.0))
        .on_click(|| {});

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .children(vec![btn1, btn2]);

    let tree = super::ViewTree::new(root).expect("tree");
    let mut state = InteractionContext::new();

    // Focus btn1, then reverse — should wrap to btn2
    state.set_focused(Some("btn1"));
    let prev = tree.focus_next(&state, true);
    assert!(prev.is_some());
    let prev_id = prev.unwrap();
    let prev_view = tree.view_at(prev_id);
    assert!(prev_view.is_some());
    assert_eq!(prev_view.unwrap().get_key(), Some("btn2"));
}

// ======================================================================
// inert skips focus traversal
// ======================================================================

#[test]
fn inert_subtree_excluded_from_focus_traversal() {
    let btn1 = View::new()
        .key("btn1")
        .tab_index(1)
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});

    // btn2 is inside an inert container — should not be focusable
    let btn2 = View::new()
        .key("btn2")
        .tab_index(2)
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});
    let inert_container = View::new()
        .style(Style::new().width(200.0).height(100.0).inert())
        .child(btn2);

    let btn3 = View::new()
        .key("btn3")
        .tab_index(3)
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .children(vec![btn1, inert_container, btn3]);

    let tree = super::ViewTree::new(root).expect("tree");
    let mut state = InteractionContext::new();

    // Focus btn1, then tab forward — should skip btn2 and land on btn3
    state.set_focused(Some("btn1"));
    let next = tree.focus_next(&state, false);
    assert!(next.is_some());
    let next_view = tree.view_at(next.unwrap());
    assert_eq!(next_view.unwrap().get_key(), Some("btn3"));
}

// ======================================================================
// local coordinates in handler
// ======================================================================

#[test]
fn handler_receives_correct_local_coordinates() {
    let local = Arc::new(std::sync::Mutex::new((0.0f32, 0.0f32)));
    let local_clone = local.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_click_event(move |e| {
            *local_clone.lock().unwrap() = (e.local_x, e.local_y);
            EventResult::Consume
        });

    let root = View::new()
        .style(
            Style::new()
                .width(400.0)
                .height(300.0)
                .padding(Space::Px(20.0)),
        )
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Button is at (20, 20) due to padding. Click at (50, 35).
    // local_x should be 50-20=30, local_y should be 35-20=15
    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 35.0),
        PointerEventKind::Down,
    );
    tree.handle_pointer_event(&mut state, pointer_event(50.0, 35.0), PointerEventKind::Up);

    let (lx, ly) = *local.lock().unwrap();
    assert!((lx - 30.0).abs() < 0.1, "local_x should be ~30.0, got {lx}");
    assert!((ly - 15.0).abs() < 0.1, "local_y should be ~15.0, got {ly}");
}

#[test]
fn handler_local_coordinates_undo_tree_render_transform() {
    let seen = Arc::new(std::sync::Mutex::new((0.0f32, 0.0f32, 0.0f32, 0.0f32)));
    let seen_clone = seen.clone();

    // An overlay layer (a popover) is a tree painted at an offset. Its
    // handlers receive window-space pointer positions but tree-local
    // bounds; local coordinates must reconcile the two, or a control
    // inside the popover reads every press as far outside itself.
    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_pointer_down(move |e: &PointerEvent| {
            *seen_clone.lock().unwrap() = (e.x, e.y, e.local_x, e.local_y);
            EventResult::Consume
        });
    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .padding(Space::Px(20.0)),
        )
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 100.0).unwrap();
    tree.set_transform(RenderTransform::with_offset(300.0, 200.0));
    let mut state = InteractionContext::new();

    // The button paints at (320, 220); press 30×15 inside it.
    tree.handle_pointer_event(
        &mut state,
        pointer_event(350.0, 235.0),
        PointerEventKind::Down,
    );

    let (x, y, lx, ly) = *seen.lock().unwrap();
    assert_eq!((x, y), (350.0, 235.0), "x/y stay window-space");
    assert!((lx - 30.0).abs() < 0.1, "local_x should be 30, got {lx}");
    assert!((ly - 15.0).abs() < 0.1, "local_y should be 15, got {ly}");
}

#[test]
fn handler_local_coordinates_fold_subtree_scale() {
    let seen = Arc::new(std::sync::Mutex::new((0.0f32, 0.0f32, 0.0f32, 0.0f32)));
    let seen_clone = seen.clone();

    // 100×50 button on a 2× canvas: painted (and hit-tested) as 200×100
    // at (40, 40). Local coordinates must be made local to that rendered
    // box — a gesture that computes angles or fractions from
    // local/view_width would otherwise mix screen-space pointer positions
    // with layout-space bounds.
    let btn = View::new()
        .key("btn")
        .style(
            Style::new()
                .absolute()
                .left(20.0)
                .top(20.0)
                .width(100.0)
                .height(50.0),
        )
        .on_click_event(move |e| {
            *seen_clone.lock().unwrap() = (e.local_x, e.local_y, e.view_width, e.view_height);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0).subtree_scale(2.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Click at the rendered center (140, 90) = (40 + 200/2, 40 + 100/2).
    tree.handle_pointer_event(
        &mut state,
        pointer_event(140.0, 90.0),
        PointerEventKind::Down,
    );
    tree.handle_pointer_event(&mut state, pointer_event(140.0, 90.0), PointerEventKind::Up);

    let (lx, ly, vw, vh) = *seen.lock().unwrap();
    assert!(
        (vw - 200.0).abs() < 0.1,
        "view_width should be rendered 200, got {vw}"
    );
    assert!(
        (vh - 100.0).abs() < 0.1,
        "view_height should be rendered 100, got {vh}"
    );
    assert!(
        (lx - 100.0).abs() < 0.1,
        "local_x should be rendered-center 100, got {lx}"
    );
    assert!(
        (ly - 50.0).abs() < 0.1,
        "local_y should be rendered-center 50, got {ly}"
    );
}

// ======================================================================
// ConsumeAndCapture from handler
// ======================================================================

#[test]
fn pointer_down_with_consume_and_capture_sets_capture() {
    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_pointer_down(|_| EventResult::ConsumeAndCapture);
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    assert_eq!(tree.captured(), Some(btn_id));
}

#[test]
fn pointer_up_release_clears_capture() {
    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_pointer_down(|_| EventResult::ConsumeAndCapture)
        .on_pointer_up(|_| EventResult::Release);
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    assert_eq!(tree.captured(), Some(btn_id));

    tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
    assert!(tree.captured().is_none());
}

/// Regression: a view that returns ConsumeAndCapture from pointer_down
/// and also has on_pointer_up + on_click handlers must (a) release
/// capture and (b) fire on_pointer_up for cleanup, even when on_click
/// consumes. Before the fix, on_click short-circuited
/// handle_pointer_up before on_pointer_up ran, so capture leaked and
/// gesture state was never reset.
#[test]
fn pointer_up_fires_and_clears_capture_when_on_click_consumes() {
    let up_fired = Arc::new(AtomicBool::new(false));
    let up_flag = up_fired.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_pointer_down(|_| EventResult::ConsumeAndCapture)
        .on_pointer_up(move |_| {
            up_flag.store(true, Ordering::SeqCst);
            EventResult::Release
        })
        .on_click(|| {});
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    assert_eq!(tree.captured(), Some(btn_id));

    tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
    assert!(
        tree.captured().is_none(),
        "capture must clear on pointer_up even when on_click consumes"
    );
    assert!(
        up_fired.load(Ordering::SeqCst),
        "on_pointer_up must fire for cleanup even when on_click consumes"
    );
}

/// A view with only on_pointer_up (no on_click) must have its result
/// determine the return value of handle_pointer_up.
#[test]
fn pointer_up_only_return_value_is_preserved() {
    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_pointer_down(|_| EventResult::ConsumeAndCapture)
        .on_pointer_up(|_| EventResult::Release);

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    let handled =
        tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);
    assert!(
        handled,
        "Release from on_pointer_up should be treated as handled"
    );
    assert!(tree.captured().is_none());
}

/// Both on_click and on_pointer_up fire on the same pointer_up event.
/// on_pointer_up fires first (cleanup), on_click fires second (action).
#[test]
fn both_pointer_up_and_click_fire() {
    let up_order = Arc::new(std::sync::Mutex::new(Vec::<&'static str>::new()));
    let click_order = up_order.clone();
    let up_log = up_order.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .on_pointer_up(move |_| {
            up_log.lock().unwrap().push("pointer_up");
            EventResult::Propagate
        })
        .on_click(move || {
            click_order.lock().unwrap().push("click");
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(
        &mut state,
        pointer_event(50.0, 25.0),
        PointerEventKind::Down,
    );
    tree.handle_pointer_event(&mut state, pointer_event(50.0, 25.0), PointerEventKind::Up);

    let order = up_order.lock().unwrap();
    assert_eq!(
        *order,
        vec!["pointer_up", "click"],
        "pointer_up must fire before click"
    );
}

// ======================================================================
// Char events dispatched as key_down
// ======================================================================

#[test]
fn char_event_dispatched_to_focused_view() {
    let char_received = Arc::new(AtomicBool::new(false));
    let flag = char_received.clone();

    let input = View::new()
        .key("input")
        .style(Style::new().width(200.0).height(30.0))
        .on_click(|| {})
        .on_key_down(move |e| {
            if matches!(e, KeyEvent::Char { .. }) {
                flag.store(true, Ordering::SeqCst);
            }
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(input);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Tab to focus
    tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));

    // Type a character
    tree.handle_key_event(&mut state, KeyEvent::char('x', Modifiers::default()));
    assert!(char_received.load(Ordering::SeqCst));
}

#[test]
fn line_delta_multiplier_default_is_platform_specific() {
    let root = View::new().style(Style::new().width(100.0).height(100.0));
    let tree = super::ViewTree::new(root).expect("tree");
    let m = tree.line_delta_multiplier();
    // Should be a positive, reasonable value on any platform
    assert!(
        m > 0.0,
        "Default line_delta_multiplier should be positive: {}",
        m
    );
    assert!(
        m <= 200.0,
        "Default line_delta_multiplier should be reasonable: {}",
        m
    );
}

#[test]
fn line_delta_multiplier_can_be_overridden() {
    let root = View::new().style(Style::new().width(100.0).height(100.0));
    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.set_line_delta_multiplier(75.0);
    assert!(
        (tree.line_delta_multiplier() - 75.0).abs() < 0.001,
        "Should be overridden to 75.0, got {}",
        tree.line_delta_multiplier()
    );
}

// ======================================================================
// Event filter
// ======================================================================

#[test]
fn event_filter_blocks_click_handler() {
    let clicked = Arc::new(AtomicBool::new(false));
    let flag = clicked.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .event_filter(|event| {
            if let Event::Pointer(_, PointerEventKind::Click) = event {
                FilterResult::Consume
            } else {
                FilterResult::Pass
            }
        })
        .on_click(move || {
            flag.store(true, Ordering::SeqCst);
        });
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();

    let consumed = tree.dispatch_click(btn_id);
    // Filter consumed the event, so dispatch_click returns true...
    assert!(consumed);
    // ...but the on_click handler never fired
    assert!(!clicked.load(Ordering::SeqCst));
}

#[test]
fn event_filter_pass_allows_click_handler() {
    let clicked = Arc::new(AtomicBool::new(false));
    let flag = clicked.clone();

    let btn = View::new()
        .key("btn")
        .style(Style::new().width(100.0).height(50.0))
        .event_filter(|_| FilterResult::Pass)
        .on_click(move || {
            flag.store(true, Ordering::SeqCst);
        });
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(btn);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();

    let consumed = tree.dispatch_click(btn_id);
    assert!(consumed);
    assert!(clicked.load(Ordering::SeqCst));
}

#[test]
fn event_filter_blocks_scroll_handler() {
    let scrolled = Arc::new(AtomicBool::new(false));
    let flag = scrolled.clone();

    let scroller = View::new()
        .key("scroller")
        .style(Style::new().width(200.0).height(200.0))
        .event_filter(|event| {
            if let Event::Scroll(_) = event {
                FilterResult::Consume
            } else {
                FilterResult::Pass
            }
        })
        .on_scroll(move |_| {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(scroller);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    let scroll = ScrollEvent {
        x: 100.0,
        y: 100.0,
        delta_x: 0.0,
        delta_y: 10.0,
        precise: false,
        phase: ScrollPhase::Unknown,
        momentum: false,
        modifiers: Modifiers::default(),
    };

    let handled = tree.handle_scroll_event(&mut state, scroll);
    // Filter consumed, so event is treated as handled
    assert!(handled);
    // But the on_scroll handler never fired
    assert!(!scrolled.load(Ordering::SeqCst));
}

#[test]
fn event_filter_passes_scroll_to_handler() {
    let scrolled = Arc::new(AtomicBool::new(false));
    let flag = scrolled.clone();

    let scroller = View::new()
        .key("scroller")
        .style(Style::new().width(200.0).height(200.0))
        .event_filter(|_| FilterResult::Pass)
        .on_scroll(move |_| {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(scroller);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    let scroll = ScrollEvent {
        x: 100.0,
        y: 100.0,
        delta_x: 0.0,
        delta_y: 10.0,
        precise: false,
        phase: ScrollPhase::Unknown,
        momentum: false,
        modifiers: Modifiers::default(),
    };

    let handled = tree.handle_scroll_event(&mut state, scroll);
    assert!(handled);
    assert!(scrolled.load(Ordering::SeqCst));
}

#[test]
fn event_filter_blocks_magnify_handler() {
    use crate::api::events::GesturePhase;

    let magnified = Arc::new(AtomicBool::new(false));
    let flag = magnified.clone();

    let view = View::new()
        .key("zoomable")
        .style(Style::new().width(200.0).height(200.0))
        .event_filter(|event| {
            if let Event::Magnify(_) = event {
                FilterResult::Consume
            } else {
                FilterResult::Pass
            }
        })
        .on_magnify(move |_| {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(view);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    let magnify = MagnifyEvent {
        x: 100.0,
        y: 100.0,
        delta: 0.05,
        phase: GesturePhase::Changed,
        modifiers: Modifiers::default(),
    };

    let handled = tree.handle_magnify_event(&mut state, magnify);
    assert!(handled);
    assert!(!magnified.load(Ordering::SeqCst));
}

#[test]
fn event_filter_blocks_key_handler() {
    let key_pressed = Arc::new(AtomicBool::new(false));
    let flag = key_pressed.clone();

    let view = View::new()
        .key("input")
        .tab_index(1)
        .style(Style::new().width(200.0).height(50.0))
        .event_filter(|event| {
            if let Event::Key(_) = event {
                FilterResult::Consume
            } else {
                FilterResult::Pass
            }
        })
        .on_key_down(move |_| {
            flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(view);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Focus the view so key events are dispatched to it
    state.set_focused(Some("input"));

    let key_event = KeyEvent::Down {
        key: Key::A,
        modifiers: Modifiers::default(),
    };

    let handled = tree.handle_key_event(&mut state, key_event);
    // Filter consumed, so event loop sees it as handled
    assert!(handled);
    // But the on_key_down handler never fired
    assert!(!key_pressed.load(Ordering::SeqCst));
}

#[test]
fn event_filter_selective_by_event_kind() {
    // Filter that only blocks scroll, passes everything else
    let clicked = Arc::new(AtomicBool::new(false));
    let scrolled = Arc::new(AtomicBool::new(false));
    let click_flag = clicked.clone();
    let scroll_flag = scrolled.clone();

    let view = View::new()
        .key("view")
        .style(Style::new().width(200.0).height(200.0))
        .event_filter(|event| match event {
            Event::Scroll(_) => FilterResult::Consume,
            _ => FilterResult::Pass,
        })
        .on_click(move || {
            click_flag.store(true, Ordering::SeqCst);
        })
        .on_scroll(move |_| {
            scroll_flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });
    let view_id = view.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(view);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Click should pass through the filter
    tree.dispatch_click(view_id);
    assert!(clicked.load(Ordering::SeqCst));

    // Scroll should be blocked by the filter
    let scroll = ScrollEvent {
        x: 100.0,
        y: 100.0,
        delta_x: 0.0,
        delta_y: 10.0,
        precise: false,
        phase: ScrollPhase::Unknown,
        momentum: false,
        modifiers: Modifiers::default(),
    };
    tree.handle_scroll_event(&mut state, scroll);
    assert!(!scrolled.load(Ordering::SeqCst));
}

#[test]
fn event_filter_receives_correct_pointer_event_kind() {
    let received_kind = Arc::new(std::sync::Mutex::new(Vec::<PointerEventKind>::new()));
    let kinds = received_kind.clone();

    let view = View::new()
        .key("view")
        .style(Style::new().width(200.0).height(200.0))
        .event_filter(move |event| {
            if let Event::Pointer(_, kind) = event {
                kinds.lock().unwrap().push(*kind);
            }
            FilterResult::Pass
        })
        .on_pointer_down(|_| EventResult::Consume)
        .on_click(|| {});

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(view);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Pointer down → filter sees Down
    tree.handle_pointer_event(
        &mut state,
        pointer_event(100.0, 25.0),
        PointerEventKind::Down,
    );
    // Pointer up on same view → triggers Click dispatch via on_click
    tree.handle_pointer_event(&mut state, pointer_event(100.0, 25.0), PointerEventKind::Up);

    let kinds = received_kind.lock().unwrap();
    assert!(
        kinds.contains(&PointerEventKind::Down),
        "Expected Down, got {:?}",
        *kinds
    );
    // Click is dispatched when pointer_up lands on the same view as pointer_down
    assert!(
        kinds.contains(&PointerEventKind::Click),
        "Expected Click, got {:?}",
        *kinds
    );
}

#[test]
fn event_filter_modifier_scroll_intercept() {
    // Real-world use case: Cmd+scroll → zoom, plain scroll → pass through
    let zoomed = Arc::new(AtomicBool::new(false));
    let scrolled = Arc::new(AtomicBool::new(false));
    let zoom_flag = zoomed.clone();
    let scroll_flag = scrolled.clone();

    let view = View::new()
        .key("canvas")
        .style(Style::new().width(400.0).height(300.0))
        .event_filter(move |event| {
            if let Event::Scroll(e) = event
                && e.modifiers.meta
            {
                zoom_flag.store(true, Ordering::SeqCst);
                return FilterResult::Consume;
            }
            FilterResult::Pass
        })
        .on_scroll(move |_| {
            scroll_flag.store(true, Ordering::SeqCst);
            EventResult::Consume
        });

    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(view);

    let mut tree = super::ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();

    // Cmd+scroll → filter intercepts, handler does NOT fire
    let cmd_scroll = ScrollEvent {
        x: 200.0,
        y: 150.0,
        delta_x: 0.0,
        delta_y: 10.0,
        precise: false,
        phase: ScrollPhase::Unknown,
        momentum: false,
        modifiers: Modifiers {
            meta: true,
            ..Default::default()
        },
    };
    tree.handle_scroll_event(&mut state, cmd_scroll);
    assert!(zoomed.load(Ordering::SeqCst));
    assert!(!scrolled.load(Ordering::SeqCst));

    // Plain scroll → filter passes, handler fires
    let plain_scroll = ScrollEvent {
        x: 200.0,
        y: 150.0,
        delta_x: 0.0,
        delta_y: 10.0,
        precise: false,
        phase: ScrollPhase::Unknown,
        momentum: false,
        modifiers: Modifiers::default(),
    };
    tree.handle_scroll_event(&mut state, plain_scroll);
    assert!(scrolled.load(Ordering::SeqCst));
}

// ======================================================================
// Escape-to-dismiss overlay dispatch (dismiss_topmost_overlay)
// ======================================================================
mod escape_dismiss {
    use super::*;
    use crate::layout::{OverlayLayer, OverlayResolver, TextMeasurer};
    use std::collections::HashSet;
    use std::sync::Mutex;

    /// Test resolver that records every `handle_escape` call (in order) and
    /// dismisses only the overlay keys it was configured with.
    struct StubResolver {
        dismissible: HashSet<String>,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl StubResolver {
        fn new(dismissible: &[&str], calls: Arc<Mutex<Vec<String>>>) -> Self {
            Self {
                dismissible: dismissible.iter().map(|s| (*s).to_string()).collect(),
                calls,
            }
        }
    }

    impl OverlayResolver for StubResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _measurer: &mut dyn TextMeasurer,
            _viewport: (f32, f32),
        ) -> Vec<OverlayLayer> {
            Vec::new()
        }

        fn handle_escape(&self, _tree: &ViewTree, overlay_key: &str) -> bool {
            self.calls.lock().unwrap().push(overlay_key.to_string());
            self.dismissible.contains(overlay_key)
        }

        fn handle_backdrop_click(&self, _tree: &ViewTree, overlay_key: &str) -> bool {
            self.calls.lock().unwrap().push(overlay_key.to_string());
            self.dismissible.contains(overlay_key)
        }
    }

    fn main_tree() -> ViewTree {
        let root = View::new().style(Style::new().width(400.0).height(300.0));
        let mut tree = ViewTree::new(root).expect("main tree");
        tree.compute_layout(400.0, 300.0).expect("main layout");
        tree
    }

    /// A bare overlay layer with the given blocking/focus-trap behavior.
    fn overlay(key: &str, blocks_pointer: bool, traps_focus: bool) -> OverlayLayer {
        let content = View::new().style(Style::new().width(80.0).height(80.0));
        let mut tree = ViewTree::new(content).expect("overlay tree");
        tree.compute_layout(80.0, 80.0).expect("overlay layout");
        OverlayLayer::new(key, tree)
            .blocks_pointer(blocks_pointer)
            .focus(if traps_focus {
                OverlayFocus::Trapped
            } else {
                OverlayFocus::Unreachable
            })
    }

    fn calls() -> Arc<Mutex<Vec<String>>> {
        Arc::new(Mutex::new(Vec::new()))
    }

    fn escape() -> KeyEvent {
        KeyEvent::down(Key::Escape, Modifiers::default())
    }

    #[test]
    fn escape_dismisses_blocking_overlay() {
        let calls = calls();
        let mut tree = main_tree();
        tree.set_overlay(overlay("modal", true, true));
        tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&["modal"], calls.clone()))));
        let mut state = InteractionContext::new();

        let consumed = tree.handle_key_event(&mut state, escape());

        assert!(consumed, "Escape on a dismissible overlay is consumed");
        assert_eq!(*calls.lock().unwrap(), vec!["modal".to_string()]);
        assert!(
            tree.overlay("modal").is_some_and(|o| o.is_closing),
            "the overlay begins its close animation (removed once it settles)"
        );
    }

    #[test]
    fn backdrop_click_begins_close_animation() {
        // The reported bug: clicking the scrim removed the overlay instantly,
        // skipping its exit transition. It must begin a close animation
        // instead — `update_overlay_animations` drops it once the spring
        // settles, the same as every other dismissal.
        let calls = calls();
        let mut tree = main_tree();
        tree.set_overlay(overlay("modal", true, true)); // 80x80 content at the origin
        tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&["modal"], calls.clone()))));
        let mut state = InteractionContext::new();

        // Click well outside the 80x80 content → on the backdrop.
        let consumed = tree.handle_pointer_event(
            &mut state,
            PointerEvent::new(200.0, 150.0),
            PointerEventKind::Up,
        );

        assert!(consumed, "a blocking overlay consumes the backdrop click");
        assert_eq!(*calls.lock().unwrap(), vec!["modal".to_string()]);
        assert!(
            tree.overlay("modal").is_some_and(|o| o.is_closing),
            "backdrop click begins the close animation, not an instant removal"
        );
    }

    #[test]
    fn capturing_press_outside_non_blocking_overlay_dismisses_it() {
        // Clicking a view that returns ConsumeAndCapture (canvas marquee/pan,
        // slider, split divider) while a non-blocking menu dropdown is open
        // captures the pointer on Down; PointerUp then routes straight to the
        // capturing view, so the overlay must dismiss rather than stay open.
        let calls = calls();
        let canvas = View::new()
            .key("canvas")
            .style(Style::new().width(400.0).height(300.0))
            .on_pointer_down(|_| EventResult::ConsumeAndCapture);
        let mut tree = ViewTree::new(canvas).expect("tree");
        tree.compute_layout(400.0, 300.0).expect("layout");
        tree.set_overlay(overlay("menu", false, false)); // 80x80 at origin, non-blocking
        tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&["menu"], calls.clone()))));
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            PointerEvent::new(200.0, 150.0),
            PointerEventKind::Down,
        );
        assert!(
            tree.overlay("menu").is_some_and(|o| o.is_closing),
            "non-blocking menu must dismiss as soon as an outside press captures the pointer"
        );
        assert_eq!(*calls.lock().unwrap(), vec!["menu".to_string()]);

        tree.handle_pointer_event(
            &mut state,
            PointerEvent::new(200.0, 150.0),
            PointerEventKind::Up,
        );
        assert_eq!(
            *calls.lock().unwrap(),
            vec!["menu".to_string()],
            "release must not double-fire backdrop dismissal"
        );
    }

    #[test]
    fn draggable_widget_click_outside_non_blocking_overlay_dismisses_it() {
        // Draggable views (such as widgets on lumina-builder's canvas) capture
        // the pointer on Down inside handle_pointer_down even when on_pointer_down
        // only returns Consume. Clicking one must still dismiss an open menu.
        let calls = calls();
        let item = View::new()
            .key("widget")
            .style(Style::new().width(400.0).height(300.0))
            .on_pointer_down(|_| EventResult::Consume)
            .draggable(crate::DragData::new("payload"));
        let mut tree = ViewTree::new(item).expect("tree");
        tree.compute_layout(400.0, 300.0).expect("layout");
        tree.set_overlay(overlay("menu", false, false));
        tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&["menu"], calls.clone()))));
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            PointerEvent::new(200.0, 150.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            PointerEvent::new(200.0, 150.0),
            PointerEventKind::Up,
        );

        assert!(
            tree.overlay("menu").is_some_and(|o| o.is_closing),
            "clicking a draggable widget outside a non-blocking menu must dismiss it"
        );
        assert_eq!(*calls.lock().unwrap(), vec!["menu".to_string()]);
    }

    #[test]
    fn capturing_gesture_release_does_not_dismiss_overlay_opened_mid_gesture() {
        // An edge-pan or drag that opens an overlay mid-gesture must not have
        // its own PointerUp dismiss the newly presented overlay.
        let calls = calls();
        let canvas = View::new()
            .key("edge")
            .style(Style::new().width(400.0).height(300.0))
            .on_pointer_down(|_| EventResult::ConsumeAndCapture);
        let mut tree = ViewTree::new(canvas).expect("tree");
        tree.compute_layout(400.0, 300.0).expect("layout");
        tree.set_overlay_resolver(Some(Box::new(StubResolver::new(
            &["drawer"],
            calls.clone(),
        ))));
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            PointerEvent::new(10.0, 150.0),
            PointerEventKind::Down,
        );
        // Gesture presents a drawer overlay while holding capture.
        tree.set_overlay(overlay("drawer", true, true));

        tree.handle_pointer_event(
            &mut state,
            PointerEvent::new(200.0, 150.0),
            PointerEventKind::Up,
        );

        assert!(
            tree.overlay("drawer").is_some_and(|o| !o.is_closing),
            "releasing a capture that opened an overlay must keep the overlay open"
        );
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn escape_without_overlay_falls_through_to_focused_view() {
        let fired = Arc::new(AtomicBool::new(false));
        let flag = fired.clone();
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_key_down(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Propagate
            });
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();
        state.set_focused(Some("btn"));

        let consumed = tree.handle_key_event(&mut state, escape());

        assert!(
            fired.load(Ordering::SeqCst),
            "the focused view receives Escape"
        );
        assert!(
            !consumed,
            "with no overlay and a Propagate handler, Escape is not consumed"
        );
    }

    #[test]
    fn focused_view_consuming_escape_preempts_overlay() {
        // The focused view lives inside the overlay's own subtree. When it
        // consumes Escape, the overlay must NOT be dismissed.
        let fired = Arc::new(AtomicBool::new(false));
        let flag = fired.clone();
        let inner = View::new()
            .key("inner")
            .style(Style::new().width(40.0).height(20.0))
            .on_key_down(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });
        let content = View::new()
            .style(Style::new().width(80.0).height(80.0))
            .child(inner);
        let mut overlay_tree = ViewTree::new(content).expect("overlay tree");
        overlay_tree.compute_layout(80.0, 80.0).unwrap();
        let layer = OverlayLayer::new("modal", overlay_tree)
            .blocks_pointer(true)
            .focus(OverlayFocus::Trapped);

        let calls = calls();
        let mut tree = main_tree();
        tree.set_overlay(layer);
        tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&["modal"], calls.clone()))));
        let mut state = InteractionContext::new();
        state.set_focused(Some("inner"));

        let consumed = tree.handle_key_event(&mut state, escape());

        assert!(
            fired.load(Ordering::SeqCst),
            "the inner view receives Escape first"
        );
        assert!(consumed, "the inner view consumed it");
        assert!(
            calls.lock().unwrap().is_empty(),
            "handle_escape is never reached"
        );
        assert_eq!(tree.overlay_count(), 1, "the overlay survives");
    }

    #[test]
    fn closing_overlay_is_skipped() {
        let calls = calls();
        let mut tree = main_tree();
        tree.set_overlay(overlay("modal", true, true));
        tree.close_overlay("modal"); // marks is_closing
        tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&["modal"], calls.clone()))));
        let mut state = InteractionContext::new();

        let consumed = tree.handle_key_event(&mut state, escape());

        assert!(
            calls.lock().unwrap().is_empty(),
            "a closing overlay is not a candidate"
        );
        assert!(!consumed, "nothing to dismiss → Escape falls through");
        assert_eq!(tree.overlay_count(), 1, "the closing overlay is untouched");
    }

    #[test]
    fn stacked_overlays_dismiss_one_level_per_press() {
        // The engine-level form of "a dropdown inside a modal closes on the
        // first Escape, the modal on the second": each press peels exactly the
        // topmost overlay, in order.
        let calls = calls();
        let mut tree = main_tree();
        tree.set_overlay(overlay("low", true, true));
        tree.set_overlay(overlay("high", true, true)); // inserted later → topmost
        tree.set_overlay_resolver(Some(Box::new(StubResolver::new(
            &["low", "high"],
            calls.clone(),
        ))));
        let mut state = InteractionContext::new();

        let first = tree.handle_key_event(&mut state, escape());
        assert!(first);
        assert_eq!(
            *calls.lock().unwrap(),
            vec!["high".to_string()],
            "first press dismisses only the topmost overlay"
        );
        assert!(
            tree.overlay("high").is_some_and(|o| o.is_closing),
            "first press begins closing the topmost overlay"
        );
        assert!(
            tree.overlay("low").is_some_and(|o| !o.is_closing),
            "lower overlay is untouched by the first press"
        );

        let second = tree.handle_key_event(&mut state, escape());
        assert!(second);
        assert_eq!(
            *calls.lock().unwrap(),
            vec!["high".to_string(), "low".to_string()],
            "second press dismisses the next overlay down"
        );
        assert!(
            tree.overlay("low").is_some_and(|o| o.is_closing),
            "second press begins closing the next overlay down (both now closing)"
        );
    }

    #[test]
    fn blocking_overlay_declining_swallows_escape() {
        let calls = calls();
        let mut tree = main_tree();
        tree.set_overlay(overlay("cover", true, true));
        // Resolver declines (empty dismissible set).
        tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&[], calls.clone()))));
        let mut state = InteractionContext::new();

        let consumed = tree.handle_key_event(&mut state, escape());

        assert_eq!(*calls.lock().unwrap(), vec!["cover".to_string()]);
        assert!(
            consumed,
            "a blocking overlay swallows Escape even when it declines"
        );
        assert_eq!(tree.overlay_count(), 1, "but it is not removed");
    }

    #[test]
    fn non_blocking_overlay_declining_falls_through() {
        let calls = calls();
        let mut tree = main_tree();
        // Traps focus (so it is a candidate and the router delegates to it) but
        // does not block pointer.
        tree.set_overlay(overlay("popover", false, true));
        tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&[], calls.clone()))));
        let mut state = InteractionContext::new();

        let consumed = tree.handle_key_event(&mut state, escape());

        assert_eq!(*calls.lock().unwrap(), vec!["popover".to_string()]);
        assert!(
            !consumed,
            "a non-blocking overlay that declines lets Escape propagate"
        );
        assert_eq!(tree.overlay_count(), 1);
    }

    #[test]
    fn non_focus_trapping_blocker_is_dismissed() {
        // A context-menu-style overlay: blocks pointer but does not trap focus.
        // Reached via the no-focus-trap fall-through path, not delegation.
        let calls = calls();
        let mut tree = main_tree();
        tree.set_overlay(overlay("ctxmenu", true, false));
        tree.set_overlay_resolver(Some(Box::new(StubResolver::new(
            &["ctxmenu"],
            calls.clone(),
        ))));
        let mut state = InteractionContext::new();

        let consumed = tree.handle_key_event(&mut state, escape());

        assert!(consumed);
        assert_eq!(*calls.lock().unwrap(), vec!["ctxmenu".to_string()]);
        assert!(
            tree.overlay("ctxmenu").is_some_and(|o| o.is_closing),
            "the context menu begins its close animation"
        );
    }

    #[test]
    fn non_escape_key_never_triggers_dismiss() {
        let calls = calls();
        let mut tree = main_tree();
        tree.set_overlay(overlay("modal", true, true));
        tree.set_overlay_resolver(Some(Box::new(StubResolver::new(&["modal"], calls.clone()))));
        let mut state = InteractionContext::new();

        let consumed =
            tree.handle_key_event(&mut state, KeyEvent::down(Key::A, Modifiers::default()));

        assert!(
            calls.lock().unwrap().is_empty(),
            "only Escape triggers dismissal"
        );
        assert!(!consumed);
        assert_eq!(tree.overlay_count(), 1);
    }

    #[test]
    fn escape_without_resolver_is_not_consumed() {
        // No resolver wired ⇒ the feature is inert, even with a blocking overlay.
        let mut tree = main_tree();
        tree.set_overlay(overlay("modal", true, true));
        let mut state = InteractionContext::new();

        let consumed = tree.handle_key_event(&mut state, escape());

        assert!(!consumed, "without a resolver Escape behaves as before");
        assert_eq!(tree.overlay_count(), 1);
    }
}

// ======================================================================
// Content-hit-tested overlays (hit_test_content)
// ======================================================================
mod content_hit_test {
    use super::*;
    use crate::layout::OverlayLayer;

    /// Main tree: a 400×300 root with a full-size click target so any
    /// event that falls through the overlay is observable.
    fn main_tree_with_click(fired: &Arc<AtomicBool>) -> ViewTree {
        let flag = fired.clone();
        let root = View::new()
            .key("main-target")
            .style(Style::new().width(400.0).height(300.0))
            .on_click_event(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });
        let mut tree = ViewTree::new(root).expect("main tree");
        tree.compute_layout(400.0, 300.0).expect("main layout");
        tree
    }

    /// A full-viewport overlay tree whose root passes pointer events and
    /// whose only real content is an 80×80 card at the top-left corner.
    fn sparse_overlay(card_fired: &Arc<AtomicBool>) -> OverlayLayer {
        let flag = card_fired.clone();
        let card = View::new()
            .key("card")
            .style(Style::new().width(80.0).height(80.0))
            .on_click_event(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });
        let root = View::new()
            .style(
                Style::new()
                    .width(400.0)
                    .height(300.0)
                    .pointer_events(false),
            )
            .child(card);
        let mut tree = ViewTree::new(root).expect("overlay tree");
        tree.compute_layout(400.0, 300.0).expect("overlay layout");
        OverlayLayer::new("toasts", tree)
            .blocks_pointer(false)
            .hit_test_content(true)
    }

    fn click(tree: &mut ViewTree, state: &mut InteractionContext, x: f32, y: f32) {
        tree.handle_pointer_event(state, PointerEvent::new(x, y), PointerEventKind::Down);
        tree.handle_pointer_event(state, PointerEvent::new(x, y), PointerEventKind::Up);
    }

    #[test]
    fn empty_regions_pass_through_to_the_main_tree() {
        let main_fired = Arc::new(AtomicBool::new(false));
        let card_fired = Arc::new(AtomicBool::new(false));
        let mut tree = main_tree_with_click(&main_fired);
        tree.set_overlay(sparse_overlay(&card_fired));
        let mut state = InteractionContext::new();

        // Click well outside the 80×80 card but inside the overlay's
        // full-viewport bounds.
        click(&mut tree, &mut state, 300.0, 200.0);

        assert!(
            main_fired.load(Ordering::SeqCst),
            "a click over the overlay's empty region reaches the main tree"
        );
        assert!(!card_fired.load(Ordering::SeqCst));
    }

    #[test]
    fn events_over_content_are_consumed_by_the_overlay() {
        let main_fired = Arc::new(AtomicBool::new(false));
        let card_fired = Arc::new(AtomicBool::new(false));
        let mut tree = main_tree_with_click(&main_fired);
        tree.set_overlay(sparse_overlay(&card_fired));
        let mut state = InteractionContext::new();

        click(&mut tree, &mut state, 40.0, 40.0);

        assert!(
            card_fired.load(Ordering::SeqCst),
            "a click over the card lands on the card"
        );
        assert!(
            !main_fired.load(Ordering::SeqCst),
            "the card click does not leak to the main tree"
        );
    }

    #[test]
    fn without_the_flag_the_bounding_box_still_consumes() {
        // The default (bounds-based) routing is unchanged: a full-viewport
        // non-blocking overlay swallows events over its empty regions.
        let main_fired = Arc::new(AtomicBool::new(false));
        let card_fired = Arc::new(AtomicBool::new(false));
        let mut tree = main_tree_with_click(&main_fired);
        let mut layer = sparse_overlay(&card_fired);
        layer.hit_test_content = false;
        tree.set_overlay(layer);
        let mut state = InteractionContext::new();

        click(&mut tree, &mut state, 300.0, 200.0);

        assert!(
            !main_fired.load(Ordering::SeqCst),
            "bounds-based routing consumes events inside the overlay box"
        );
    }

    #[test]
    fn scroll_over_empty_regions_passes_through() {
        let scrolled = Arc::new(AtomicBool::new(false));
        let flag = scrolled.clone();
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .on_scroll(move |_| {
                flag.store(true, Ordering::SeqCst);
                EventResult::Consume
            });
        let mut tree = ViewTree::new(root).expect("main tree");
        tree.compute_layout(400.0, 300.0).expect("main layout");
        let card_fired = Arc::new(AtomicBool::new(false));
        tree.set_overlay(sparse_overlay(&card_fired));
        let mut state = InteractionContext::new();

        let event = ScrollEvent {
            x: 300.0,
            y: 200.0,
            delta_x: 0.0,
            delta_y: 10.0,
            precise: false,
            phase: ScrollPhase::Unknown,
            momentum: false,
            modifiers: Modifiers::default(),
        };
        tree.handle_scroll_event(&mut state, event);

        assert!(
            scrolled.load(Ordering::SeqCst),
            "a scroll over the overlay's empty region reaches the main tree"
        );
    }
}

// ======================================================================
// Pan gesture recognizer
// ======================================================================

mod pan_gesture {
    use super::*;
    use crate::OverlayLayer;
    use crate::api::{PanAxis, PanEdge, PanGesture, PanPhase};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// A recording handler: appends every phase, accepts Begin, releases on
    /// End/Cancel.
    fn recording_handler(
        phases: Rc<RefCell<Vec<PanPhase>>>,
    ) -> impl Fn(PanPhase) -> EventResult + 'static {
        move |phase| {
            phases.borrow_mut().push(phase);
            match phase {
                PanPhase::End { .. } | PanPhase::Cancel => EventResult::Release,
                _ => EventResult::Consume,
            }
        }
    }

    /// A 400×300 screen container with a leading-edge horizontal pan and a
    /// clickable 100×50 button at the top-left corner — the button overlaps
    /// the edge strip, exactly the arbitration case.
    fn edge_pan_tree(
        handler: impl Fn(PanPhase) -> EventResult + 'static,
    ) -> (super::super::ViewTree, Arc<AtomicU32>) {
        let clicks = Arc::new(AtomicU32::new(0));
        let clicks_in = clicks.clone();
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(move || {
                clicks_in.fetch_add(1, Ordering::SeqCst);
            });
        let root = View::new()
            .key("screen")
            .style(Style::new().width(400.0).height(300.0))
            .on_pan(
                PanGesture::new(PanAxis::Horizontal).from_edge(PanEdge::Leading),
                handler,
            )
            .child(btn);
        let mut tree = super::super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        (tree, clicks)
    }

    /// A 400×300 outer container (`outer`) wrapping a screen-filling middle
    /// container (`middle`) that holds a clickable 100×50 button — each
    /// container carries its own pan. Models the collision the drawer
    /// open-pan resolves: the middle is the nearer pan (a navigation
    /// back-swipe on the screen), the outer is the farther one (a drawer's
    /// edge-open behind the whole stack).
    fn nested_pan_tree(
        outer_gesture: PanGesture,
        outer: impl Fn(PanPhase) -> EventResult + 'static,
        middle_gesture: PanGesture,
        middle: impl Fn(PanPhase) -> EventResult + 'static,
    ) -> (super::super::ViewTree, Arc<AtomicU32>) {
        let clicks = Arc::new(AtomicU32::new(0));
        let clicks_in = clicks.clone();
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(move || {
                clicks_in.fetch_add(1, Ordering::SeqCst);
            });
        let middle_view = View::new()
            .key("middle")
            .style(Style::new().width_percent(100.0).height_percent(100.0))
            .on_pan(middle_gesture, middle)
            .child(btn);
        let root = View::new()
            .key("outer")
            .style(Style::new().width(400.0).height(300.0))
            .on_pan(outer_gesture, outer)
            .child(middle_view);
        let mut tree = super::super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        (tree, clicks)
    }

    /// A leading-edge horizontal pan — the gesture both the navigation
    /// back-swipe and the leading drawer register.
    fn leading_pan() -> PanGesture {
        PanGesture::new(PanAxis::Horizontal).from_edge(PanEdge::Leading)
    }

    /// A handler that counts `Begin` offers and returns `result` for them,
    /// recording every phase, releasing on End/Cancel.
    fn counting_handler(
        begins: Rc<RefCell<u32>>,
        phases: Rc<RefCell<Vec<PanPhase>>>,
        result: EventResult,
    ) -> impl Fn(PanPhase) -> EventResult + 'static {
        move |phase| {
            phases.borrow_mut().push(phase);
            match phase {
                PanPhase::Begin { .. } => {
                    *begins.borrow_mut() += 1;
                    result
                }
                PanPhase::End { .. } | PanPhase::Cancel => EventResult::Release,
                PanPhase::Update { .. } => EventResult::Consume,
            }
        }
    }

    #[test]
    fn decline_yields_edge_drag_to_ancestor_pan() {
        let outer_begins = Rc::new(RefCell::new(0));
        let middle_begins = Rc::new(RefCell::new(0));
        let outer_phases = Rc::new(RefCell::new(Vec::new()));
        let middle_phases = Rc::new(RefCell::new(Vec::new()));
        let (mut tree, clicks) = nested_pan_tree(
            leading_pan(),
            counting_handler(
                outer_begins.clone(),
                outer_phases.clone(),
                EventResult::Consume,
            ),
            leading_pan(),
            // The nearer back-swipe refuses (it is at its navigation root).
            counting_handler(
                middle_begins.clone(),
                middle_phases.clone(),
                EventResult::Propagate,
            ),
        );
        let mut state = InteractionContext::new();
        let outer_id = tree.find_view_by_key("outer").unwrap();

        // Press on the button, inside the leading edge strip.
        tree.handle_pointer_event(
            &mut state,
            pointer_event(10.0, 25.0),
            PointerEventKind::Down,
        );
        assert!(
            tree.pan_interaction.is_some(),
            "the nearer (middle) pan arms"
        );

        // Crossing the threshold offers Begin to the middle, which declines;
        // the same drag then falls through to the outer, which takes it.
        tree.handle_pointer_event(
            &mut state,
            pointer_event(30.0, 25.0),
            PointerEventKind::Move,
        );
        assert_eq!(*middle_begins.borrow(), 1, "middle offered Begin once");
        assert_eq!(
            *outer_begins.borrow(),
            1,
            "outer offered Begin after the middle declined"
        );
        assert_eq!(
            tree.captured_view,
            Some(outer_id),
            "the outer pan owns the sequence"
        );
        assert!(
            !state.is_pressed("btn"),
            "the steal cancels the child press"
        );

        // Updates measure translation from the ORIGINAL press point (x=10),
        // not from where the fall-through happened (x=30).
        tree.handle_pointer_event(
            &mut state,
            pointer_event(60.0, 25.0),
            PointerEventKind::Move,
        );
        assert_eq!(
            outer_phases.borrow().last(),
            Some(&PanPhase::Update {
                translation_x: 50.0,
                translation_y: 0.0
            }),
            "the re-armed ancestor measures from the edge press"
        );

        tree.handle_pointer_event(&mut state, pointer_event(80.0, 25.0), PointerEventKind::Up);
        assert_eq!(
            clicks.load(Ordering::SeqCst),
            0,
            "no click after a stolen press"
        );
    }

    #[test]
    fn edge_drag_declined_all_the_way_up_leaves_the_press() {
        let outer_begins = Rc::new(RefCell::new(0));
        let middle_begins = Rc::new(RefCell::new(0));
        let phases = Rc::new(RefCell::new(Vec::new()));
        let (mut tree, clicks) = nested_pan_tree(
            leading_pan(),
            counting_handler(outer_begins.clone(), phases.clone(), EventResult::Propagate),
            leading_pan(),
            counting_handler(
                middle_begins.clone(),
                phases.clone(),
                EventResult::Propagate,
            ),
        );
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(10.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            pointer_event(40.0, 25.0),
            PointerEventKind::Move,
        );
        assert_eq!(*middle_begins.borrow(), 1);
        assert_eq!(
            *outer_begins.borrow(),
            1,
            "the outer was offered the drag after the middle declined"
        );
        assert!(
            tree.pan_interaction.is_none(),
            "both declined — the pan chain is exhausted"
        );
        assert!(
            state.is_pressed("btn"),
            "the child press survives a fully-declined edge drag"
        );

        tree.handle_pointer_event(&mut state, pointer_event(40.0, 25.0), PointerEventKind::Up);
        assert_eq!(clicks.load(Ordering::SeqCst), 1, "the click survives");
    }

    #[test]
    fn capture_outranks_an_overlay_that_appears_mid_gesture() {
        let phases = Rc::new(RefCell::new(Vec::new()));
        let (mut tree, _clicks) = edge_pan_tree(recording_handler(phases.clone()));
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(10.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            pointer_event(30.0, 25.0),
            PointerEventKind::Move,
        );
        assert!(
            matches!(phases.borrow().first(), Some(PanPhase::Begin { .. })),
            "the pan owns the sequence"
        );

        // The gesture presented an overlay — a drawer being dragged open —
        // which now covers the finger and blocks the pointer. The frame
        // loop's resolve produces exactly this between two moves.
        let overlay_tree = {
            let root = View::new().style(Style::new().width(280.0).height(300.0));
            let mut t = super::super::ViewTree::new(root).expect("overlay tree");
            t.compute_layout(280.0, 300.0).unwrap();
            t
        };
        tree.set_overlay(OverlayLayer::new("drawer", overlay_tree).blocks_pointer(true));

        tree.handle_pointer_event(
            &mut state,
            pointer_event(60.0, 28.0),
            PointerEventKind::Move,
        );
        assert_eq!(
            phases.borrow().last(),
            Some(&PanPhase::Update {
                translation_x: 50.0,
                translation_y: 3.0
            }),
            "an overlay the gesture itself presented must not swallow the drag driving it"
        );
    }

    #[test]
    fn yield_to_the_same_edge_ignores_a_narrower_ancestor_strip() {
        let outer_begins = Rc::new(RefCell::new(0));
        let middle_begins = Rc::new(RefCell::new(0));
        let outer_phases = Rc::new(RefCell::new(Vec::new()));
        let phases = Rc::new(RefCell::new(Vec::new()));
        let (mut tree, _clicks) = nested_pan_tree(
            // The drawer's strip is the platform default …
            leading_pan().edge_width(20.0),
            counting_handler(
                outer_begins.clone(),
                outer_phases.clone(),
                EventResult::Consume,
            ),
            // … while the screen widened its back-swipe strip, as an app
            // does where the browser owns the outermost pixels.
            leading_pan().edge_width(80.0),
            counting_handler(
                middle_begins.clone(),
                phases.clone(),
                EventResult::Propagate,
            ),
        );
        let mut state = InteractionContext::new();
        let outer_id = tree.find_view_by_key("outer").unwrap();

        // Press in the band between the two widths: inside the wide strip,
        // outside the narrow one.
        tree.handle_pointer_event(
            &mut state,
            pointer_event(50.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            pointer_event(80.0, 25.0),
            PointerEventKind::Move,
        );

        assert_eq!(
            *middle_begins.borrow(),
            1,
            "the wide strip armed and declined"
        );
        assert_eq!(
            *outer_begins.borrow(),
            1,
            "the same edge takes the drag however narrow its own strip — \
             re-testing width here would strand the press in a dead band"
        );
        assert_eq!(
            tree.captured_view,
            Some(outer_id),
            "the ancestor owns the sequence"
        );
    }

    #[test]
    fn an_edgeless_decline_grants_no_edge_exemption() {
        let outer_begins = Rc::new(RefCell::new(0));
        let middle_begins = Rc::new(RefCell::new(0));
        let phases = Rc::new(RefCell::new(Vec::new()));
        let (mut tree, clicks) = nested_pan_tree(
            leading_pan().edge_width(20.0),
            counting_handler(outer_begins.clone(), phases.clone(), EventResult::Consume),
            // Arms anywhere, so it certifies no side when it declines.
            PanGesture::new(PanAxis::Horizontal),
            counting_handler(
                middle_begins.clone(),
                phases.clone(),
                EventResult::Propagate,
            ),
        );
        let mut state = InteractionContext::new();

        // Mid-screen: nowhere near the outer pan's leading strip.
        tree.handle_pointer_event(
            &mut state,
            pointer_event(200.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            pointer_event(240.0, 25.0),
            PointerEventKind::Move,
        );

        assert_eq!(
            *middle_begins.borrow(),
            1,
            "the edgeless pan was offered it"
        );
        assert_eq!(
            *outer_begins.borrow(),
            0,
            "an edge pan still filters a drag that started nowhere near its edge"
        );
        assert!(tree.pan_interaction.is_none());

        tree.handle_pointer_event(&mut state, pointer_event(240.0, 25.0), PointerEventKind::Up);
        assert_eq!(
            clicks.load(Ordering::SeqCst),
            0,
            "press began off the button"
        );
    }

    #[test]
    fn fall_through_re_checks_the_ancestor_edge_filter() {
        let outer_begins = Rc::new(RefCell::new(0));
        let middle_begins = Rc::new(RefCell::new(0));
        let phases = Rc::new(RefCell::new(Vec::new()));
        let (mut tree, clicks) = nested_pan_tree(
            // The outer tracks the TRAILING edge, so a leading-edge drag
            // must not fall through to it.
            PanGesture::new(PanAxis::Horizontal).from_edge(PanEdge::Trailing),
            counting_handler(outer_begins.clone(), phases.clone(), EventResult::Consume),
            leading_pan(),
            counting_handler(
                middle_begins.clone(),
                phases.clone(),
                EventResult::Propagate,
            ),
        );
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(10.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            pointer_event(40.0, 25.0),
            PointerEventKind::Move,
        );
        assert_eq!(*middle_begins.borrow(), 1, "the leading pan is offered");
        assert_eq!(
            *outer_begins.borrow(),
            0,
            "the trailing-edge outer never sees a leading-edge drag"
        );
        assert!(
            tree.pan_interaction.is_none(),
            "no ancestor matched the edge"
        );
        assert!(state.is_pressed("btn"), "the press survives");

        tree.handle_pointer_event(&mut state, pointer_event(40.0, 25.0), PointerEventKind::Up);
        assert_eq!(clicks.load(Ordering::SeqCst), 1, "the click survives");
    }

    #[test]
    fn edge_swipe_steals_from_child_press_and_suppresses_click() {
        let phases = Rc::new(RefCell::new(Vec::new()));
        let (mut tree, clicks) = edge_pan_tree(recording_handler(phases.clone()));
        let mut state = InteractionContext::new();
        let screen_id = tree.find_view_by_key("screen").unwrap();

        // Press on the button, inside the 20px edge strip.
        tree.handle_pointer_event(
            &mut state,
            pointer_event(10.0, 25.0),
            PointerEventKind::Down,
        );
        assert!(tree.pan_interaction.is_some(), "pan armed on the ancestor");
        assert!(
            state.is_pressed("btn"),
            "child press proceeds while pending"
        );
        assert!(phases.borrow().is_empty(), "no Begin before the threshold");

        // Crossing the threshold fires Begin and steals the sequence.
        tree.handle_pointer_event(
            &mut state,
            pointer_event(30.0, 25.0),
            PointerEventKind::Move,
        );
        assert_eq!(
            phases.borrow().as_slice(),
            &[PanPhase::Begin { x: 10.0, y: 25.0 }]
        );
        assert_eq!(
            tree.captured_view,
            Some(screen_id),
            "capture moves to the pan view"
        );
        assert!(
            !state.is_pressed("btn"),
            "the steal cancels the child press"
        );

        // Subsequent moves update with translation from the press point.
        tree.handle_pointer_event(
            &mut state,
            pointer_event(60.0, 28.0),
            PointerEventKind::Move,
        );
        assert_eq!(
            phases.borrow().last(),
            Some(&PanPhase::Update {
                translation_x: 50.0,
                translation_y: 3.0
            })
        );

        // Lift ends the pan; the button never clicks.
        tree.handle_pointer_event(&mut state, pointer_event(80.0, 25.0), PointerEventKind::Up);
        assert!(matches!(
            phases.borrow().last(),
            Some(&PanPhase::End {
                translation_x: 70.0,
                ..
            })
        ));
        assert_eq!(tree.captured_view, None, "capture released on End");
        assert!(tree.pan_interaction.is_none());
        assert_eq!(
            clicks.load(Ordering::SeqCst),
            0,
            "no click after a stolen press"
        );
    }

    #[test]
    fn sub_threshold_tap_clicks_normally() {
        let phases = Rc::new(RefCell::new(Vec::new()));
        let (mut tree, clicks) = edge_pan_tree(recording_handler(phases.clone()));
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(10.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            pointer_event(12.0, 25.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(&mut state, pointer_event(12.0, 25.0), PointerEventKind::Up);

        assert_eq!(clicks.load(Ordering::SeqCst), 1, "a tap stays a tap");
        assert!(phases.borrow().is_empty(), "no phase ever fired");
        assert!(
            tree.pan_interaction.is_none(),
            "pending pan disarmed on lift"
        );
    }

    #[test]
    fn begin_propagate_declines_and_child_keeps_the_sequence() {
        let begins = Rc::new(RefCell::new(0u32));
        let begins_in = begins.clone();
        let (mut tree, clicks) = edge_pan_tree(move |phase| {
            if matches!(phase, PanPhase::Begin { .. }) {
                *begins_in.borrow_mut() += 1;
            }
            EventResult::Propagate
        });
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(10.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            pointer_event(40.0, 25.0),
            PointerEventKind::Move,
        );
        assert_eq!(*begins.borrow(), 1, "Begin offered exactly once");
        assert!(tree.pan_interaction.is_none(), "declined pan disarms");
        assert!(
            state.is_pressed("btn"),
            "child press undisturbed by a declined pan"
        );

        tree.handle_pointer_event(&mut state, pointer_event(40.0, 25.0), PointerEventKind::Up);
        assert_eq!(clicks.load(Ordering::SeqCst), 1, "the click survives");
    }

    #[test]
    fn press_outside_the_edge_strip_never_arms() {
        let phases = Rc::new(RefCell::new(Vec::new()));
        let (mut tree, _clicks) = edge_pan_tree(recording_handler(phases.clone()));
        let mut state = InteractionContext::new();

        // Press mid-screen, far from the leading edge.
        tree.handle_pointer_event(
            &mut state,
            pointer_event(200.0, 150.0),
            PointerEventKind::Down,
        );
        assert!(
            tree.pan_interaction.is_none(),
            "edge filter rejects the press"
        );

        tree.handle_pointer_event(
            &mut state,
            pointer_event(260.0, 150.0),
            PointerEventKind::Move,
        );
        assert!(phases.borrow().is_empty());
    }

    #[test]
    fn cross_axis_movement_rejects_the_pan() {
        let phases = Rc::new(RefCell::new(Vec::new()));
        let (mut tree, _clicks) = edge_pan_tree(recording_handler(phases.clone()));
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(10.0, 25.0),
            PointerEventKind::Down,
        );
        // Mostly-vertical movement past the threshold: a scroll, not a swipe.
        tree.handle_pointer_event(
            &mut state,
            pointer_event(12.0, 45.0),
            PointerEventKind::Move,
        );
        assert!(tree.pan_interaction.is_none(), "cross axis won the race");
        assert!(phases.borrow().is_empty(), "no Begin for a rejected pan");
    }

    #[test]
    fn escape_cancels_an_active_pan() {
        let phases = Rc::new(RefCell::new(Vec::new()));
        let (mut tree, clicks) = edge_pan_tree(recording_handler(phases.clone()));
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(10.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            pointer_event(40.0, 25.0),
            PointerEventKind::Move,
        );
        assert!(tree.pan_interaction.as_ref().is_some_and(|p| p.is_active()));

        let consumed = tree.handle_key_event(
            &mut state,
            KeyEvent::Down {
                key: Key::Escape,
                modifiers: Modifiers::default(),
            },
        );
        assert!(consumed, "Escape is consumed by the active pan");
        assert_eq!(phases.borrow().last(), Some(&PanPhase::Cancel));
        assert_eq!(tree.captured_view, None, "the steal's capture releases");
        assert!(tree.pan_interaction.is_none());

        // The lift after a cancelled pan is inert — no click, no End.
        tree.handle_pointer_event(&mut state, pointer_event(40.0, 25.0), PointerEventKind::Up);
        assert_eq!(clicks.load(Ordering::SeqCst), 0);
        assert_eq!(phases.borrow().last(), Some(&PanPhase::Cancel));
    }

    #[test]
    fn pointer_cancel_aborts_an_active_pan() {
        let phases = Rc::new(RefCell::new(Vec::new()));
        let (mut tree, _clicks) = edge_pan_tree(recording_handler(phases.clone()));
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(10.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            pointer_event(40.0, 25.0),
            PointerEventKind::Move,
        );

        tree.handle_pointer_event(
            &mut state,
            pointer_event(40.0, 25.0),
            PointerEventKind::Cancel,
        );
        assert_eq!(phases.borrow().last(), Some(&PanPhase::Cancel));
        assert_eq!(tree.captured_view, None);
        assert!(tree.pan_interaction.is_none());
    }

    #[test]
    fn edgeless_pan_arms_anywhere() {
        let phases = Rc::new(RefCell::new(Vec::new()));
        let handler = recording_handler(phases.clone());
        let root = View::new()
            .key("sheet")
            .style(Style::new().width(400.0).height(300.0))
            .on_pan(PanGesture::new(PanAxis::Vertical), handler);
        let mut tree = super::super::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(200.0, 150.0),
            PointerEventKind::Down,
        );
        assert!(
            tree.pan_interaction.is_some(),
            "no edge filter — arms anywhere"
        );

        tree.handle_pointer_event(
            &mut state,
            pointer_event(200.0, 180.0),
            PointerEventKind::Move,
        );
        assert_eq!(
            phases.borrow().first(),
            Some(&PanPhase::Begin { x: 200.0, y: 150.0 })
        );
    }

    #[test]
    fn pan_survives_a_keyed_rebuild() {
        let phases = Rc::new(RefCell::new(Vec::new()));
        let (mut tree, _clicks) = edge_pan_tree(recording_handler(phases.clone()));
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            pointer_event(10.0, 25.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            pointer_event(30.0, 25.0),
            PointerEventKind::Move,
        );
        assert!(tree.pan_interaction.as_ref().is_some_and(|p| p.is_active()));

        // Per-frame rebuild with the same keys, as a live app does.
        let phases_in = phases.clone();
        let root = View::new()
            .key("screen")
            .style(Style::new().width(400.0).height(300.0))
            .on_pan(
                PanGesture::new(PanAxis::Horizontal).from_edge(PanEdge::Leading),
                recording_handler(phases_in),
            )
            .child(
                View::new()
                    .key("btn")
                    .style(Style::new().width(100.0).height(50.0))
                    .on_click(|| {}),
            );
        tree.set_root(root).unwrap();
        tree.compute_layout(400.0, 300.0).unwrap();

        assert!(
            tree.pan_interaction.as_ref().is_some_and(|p| p.is_active()),
            "the pan interaction survives the rebuild by key"
        );

        // And keeps delivering updates against the rebuilt view.
        tree.handle_pointer_event(
            &mut state,
            pointer_event(60.0, 25.0),
            PointerEventKind::Move,
        );
        assert_eq!(
            phases.borrow().last(),
            Some(&PanPhase::Update {
                translation_x: 50.0,
                translation_y: 0.0
            })
        );
    }
}
