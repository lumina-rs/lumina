//! Hover along the hit path: enter and leave per subtree, hover state on every
//! hovered view, reveal highlights, cursor inheritance, and a path handed
//! between trees.

use std::cell::RefCell;
use std::rc::Rc;

use crate::api::events::{EventResult, PointerEvent, PointerEventKind};
use crate::api::{Color, CursorStyle, Style, StyleOverride, View};
use crate::layout::{InteractionContext, OverlayLayer, ViewAnimationState, ViewTree};

/// Records enter and leave calls in order.
#[derive(Clone, Default)]
struct Log(Rc<RefCell<Vec<String>>>);

impl Log {
    fn entries(&self) -> Vec<String> {
        self.0.borrow().clone()
    }

    fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}

/// Keys `view` and logs its enters and leaves as `enter <key>` / `leave <key>`.
fn tracked(key: &'static str, log: &Log, view: View) -> View {
    let enter_log = log.clone();
    let leave_log = log.clone();
    view.key(key)
        .on_mouse_enter(move |_| {
            enter_log.0.borrow_mut().push(format!("enter {key}"));
            EventResult::Propagate
        })
        .on_mouse_leave(move |_| {
            leave_log.0.borrow_mut().push(format!("leave {key}"));
            EventResult::Propagate
        })
}

fn sized(width: f32, height: f32) -> Style {
    Style::new().width(width).height(height)
}

/// A 200×100 `row` at the origin holding two 50×50 buttons, `a` at x 0..50
/// and `b` at x 50..100; the rest of the row is its own padding.
fn row_with_buttons(log: &Log) -> ViewTree {
    let row = tracked("row", log, View::new().style(sized(200.0, 100.0)))
        .child(tracked("a", log, View::new().style(sized(50.0, 50.0))))
        .child(tracked("b", log, View::new().style(sized(50.0, 50.0))));
    let root = View::new().style(sized(400.0, 300.0)).child(row);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    tree
}

fn move_to(tree: &mut ViewTree, state: &mut InteractionContext, x: f32, y: f32) {
    tree.handle_pointer_event(state, PointerEvent::new(x, y), PointerEventKind::Move);
}

#[test]
fn entering_a_child_from_its_container_leaves_nothing() {
    let log = Log::default();
    let mut tree = row_with_buttons(&log);
    let mut state = InteractionContext::new();

    move_to(&mut tree, &mut state, 150.0, 80.0);
    assert_eq!(log.entries(), ["enter row"]);
    log.clear();

    move_to(&mut tree, &mut state, 25.0, 25.0);

    assert_eq!(log.entries(), ["enter a"]);
    assert_eq!(state.hovered(), Some("a"));
    assert!(
        state.is_hovered("row"),
        "the row stays hovered under its child"
    );
}

#[test]
fn returning_to_the_container_leaves_only_the_child() {
    let log = Log::default();
    let mut tree = row_with_buttons(&log);
    let mut state = InteractionContext::new();
    move_to(&mut tree, &mut state, 25.0, 25.0);
    log.clear();

    move_to(&mut tree, &mut state, 150.0, 80.0);

    assert_eq!(log.entries(), ["leave a"]);
    assert_eq!(state.hovered(), Some("row"));
}

#[test]
fn entering_from_outside_enters_outermost_first() {
    let log = Log::default();
    let mut tree = row_with_buttons(&log);
    let mut state = InteractionContext::new();

    move_to(&mut tree, &mut state, 25.0, 25.0);

    assert_eq!(log.entries(), ["enter row", "enter a"]);
}

#[test]
fn leaving_to_nothing_leaves_deepest_first() {
    let log = Log::default();
    let mut tree = row_with_buttons(&log);
    let mut state = InteractionContext::new();
    move_to(&mut tree, &mut state, 25.0, 25.0);
    log.clear();

    move_to(&mut tree, &mut state, 300.0, 250.0);

    assert_eq!(log.entries(), ["leave a", "leave row"]);
    assert_eq!(state.hovered(), None);
}

#[test]
fn crossing_between_siblings_leaves_then_enters_and_keeps_their_parent() {
    let log = Log::default();
    let mut tree = row_with_buttons(&log);
    let mut state = InteractionContext::new();
    move_to(&mut tree, &mut state, 25.0, 25.0);
    log.clear();

    move_to(&mut tree, &mut state, 75.0, 25.0);

    assert_eq!(log.entries(), ["leave a", "enter b"]);
    assert!(state.is_hovered("row"));
}

#[test]
fn a_container_keeps_its_hover_spring_under_a_hovered_child() {
    let row = View::new()
        .key("row")
        .style(sized(200.0, 100.0))
        .hover_style(StyleOverride::new().background(Color::RED))
        .child(
            View::new()
                .key("button")
                .style(sized(50.0, 50.0))
                .hover_style(StyleOverride::new().background(Color::BLUE)),
        );
    let root = View::new().style(sized(400.0, 300.0)).child(row);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    let mut state = InteractionContext::new();
    for key in ["row", "button"] {
        state.get_or_create_animation(key, ViewAnimationState::default);
    }

    move_to(&mut tree, &mut state, 25.0, 25.0);
    state.update_animations(1.0 / 60.0);

    for key in ["row", "button"] {
        let anim = state.get_animation(key).expect("animation");
        assert_eq!(anim.hover().target, 1.0, "{key} aims at its hover style");
    }
}

#[test]
fn every_hovered_view_with_a_reveal_tracks_the_pointer() {
    let row = View::new()
        .key("row")
        .style(sized(200.0, 100.0))
        .hover_style(StyleOverride::new())
        .reveal_highlight(Color::WHITE)
        .child(
            View::new()
                .key("button")
                .style(sized(50.0, 50.0))
                .hover_style(StyleOverride::new())
                .reveal_highlight(Color::WHITE),
        );
    let root = View::new().style(sized(400.0, 300.0)).child(row);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    let mut state = InteractionContext::new();

    move_to(&mut tree, &mut state, 25.0, 25.0);

    for key in ["row", "button"] {
        assert!(
            state
                .get_reveal_mut(key)
                .is_some_and(|reveal| reveal.active),
            "{key}'s reveal is lit"
        );
    }
}

#[test]
fn the_cursor_inherits_from_the_nearest_ancestor_that_sets_one() {
    let row = View::new()
        .key("row")
        .style(sized(200.0, 100.0).cursor(CursorStyle::Pointer))
        .on_click(|| {})
        .child(
            View::new()
                .key("label")
                .style(sized(50.0, 50.0))
                .hover_style(StyleOverride::new()),
        )
        .child(
            View::new()
                .key("field")
                .style(sized(50.0, 50.0).cursor(CursorStyle::Text))
                .hover_style(StyleOverride::new()),
        );
    let root = View::new().style(sized(400.0, 300.0)).child(row);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    let mut state = InteractionContext::new();

    move_to(&mut tree, &mut state, 25.0, 25.0);
    assert_eq!(tree.hovered_cursor(&state), CursorStyle::Pointer);

    move_to(&mut tree, &mut state, 75.0, 25.0);
    assert_eq!(tree.hovered_cursor(&state), CursorStyle::Text);

    move_to(&mut tree, &mut state, 300.0, 250.0);
    assert_eq!(tree.hovered_cursor(&state), CursorStyle::Default);
}

/// A cursor is part of a view's style, so an interaction state can override
/// it as it overrides any other style property: a grabbable surface shows
/// `Grabbing` while it is held, and a disabled control says so.
#[test]
fn the_cursor_follows_the_state_the_view_is_in() {
    let photo = View::new()
        .key("photo")
        .style(sized(200.0, 100.0).cursor(CursorStyle::Grab))
        .pressed_style(StyleOverride::new().cursor(CursorStyle::Grabbing))
        .on_pointer_down(|_| crate::api::EventResult::ConsumeAndCapture);
    let root = View::new().style(sized(400.0, 300.0)).child(photo);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    let mut state = InteractionContext::new();

    move_to(&mut tree, &mut state, 50.0, 50.0);
    assert_eq!(tree.hovered_cursor(&state), CursorStyle::Grab);

    tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(50.0, 50.0),
        PointerEventKind::Down,
    );
    assert_eq!(
        tree.hovered_cursor(&state),
        CursorStyle::Grabbing,
        "held, not merely hoverable"
    );

    tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(50.0, 50.0),
        PointerEventKind::Up,
    );
    assert_eq!(tree.hovered_cursor(&state), CursorStyle::Grab);
}

/// Disabled outranks the rest: a control that cannot be used says so however
/// the pointer is behaving.
#[test]
fn a_disabled_views_cursor_wins() {
    let button = View::new()
        .key("send")
        .style(sized(100.0, 40.0).cursor(CursorStyle::Pointer))
        .hover_style(StyleOverride::new().cursor(CursorStyle::Grab))
        .disabled_style(StyleOverride::new().cursor(CursorStyle::NotAllowed))
        .on_click(|| {});
    let root = View::new().style(sized(400.0, 300.0)).child(button);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    let mut state = InteractionContext::new();

    move_to(&mut tree, &mut state, 50.0, 20.0);
    assert_eq!(tree.hovered_cursor(&state), CursorStyle::Grab, "hovered");

    state.set_disabled("send", true);
    assert_eq!(tree.hovered_cursor(&state), CursorStyle::NotAllowed);
}

/// A modal that blocks the pointer: a small blocking layer, so the point
/// the tests use (inside the row, outside the layer) is swallowed by it.
fn blocking_modal() -> OverlayLayer {
    let content = View::new().style(sized(10.0, 10.0));
    let mut overlay_tree = ViewTree::new(content).expect("overlay tree");
    overlay_tree
        .compute_layout(10.0, 10.0)
        .expect("overlay layout");
    OverlayLayer::new("modal", overlay_tree).blocks_pointer(true)
}

#[test]
fn a_blocking_overlay_leaves_what_was_hovered_under_it() {
    let log = Log::default();
    let mut tree = row_with_buttons(&log);
    let mut state = InteractionContext::new();
    move_to(&mut tree, &mut state, 75.0, 25.0);
    tree.set_overlay(blocking_modal());
    log.clear();

    move_to(&mut tree, &mut state, 80.0, 25.0);

    assert_eq!(log.entries(), ["leave b", "leave row"]);
    assert_eq!(state.hovered(), None);
}

#[test]
fn a_press_on_a_blocking_overlay_leaves_what_was_hovered_without_a_move() {
    let log = Log::default();
    let mut tree = row_with_buttons(&log);
    let mut state = InteractionContext::new();
    move_to(&mut tree, &mut state, 75.0, 25.0);
    tree.set_overlay(blocking_modal());
    log.clear();

    tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(75.0, 25.0),
        PointerEventKind::Down,
    );

    assert_eq!(log.entries(), ["leave b", "leave row"]);
    assert_eq!(state.hovered(), None);
}

#[test]
fn moving_into_an_overlay_leaves_the_whole_path_behind() {
    let log = Log::default();
    let mut tree = row_with_buttons(&log);
    let mut state = InteractionContext::new();

    // A 300×300 popover painted 150 px down, below the row.
    let popover_log = Log::default();
    let content = tracked(
        "popover",
        &popover_log,
        View::new().style(sized(300.0, 300.0)),
    );
    let mut overlay_tree = ViewTree::new(content).expect("overlay tree");
    overlay_tree
        .compute_layout(300.0, 300.0)
        .expect("overlay layout");
    let mut layer = OverlayLayer::new("popover", overlay_tree);
    layer
        .tree
        .set_transform(crate::layout::RenderTransform::new().offset(0.0, 150.0));
    tree.set_overlay(layer);

    move_to(&mut tree, &mut state, 25.0, 25.0);
    log.clear();

    // Into the popover, which sits below the row.
    move_to(&mut tree, &mut state, 25.0, 200.0);

    assert_eq!(log.entries(), ["leave a", "leave row"]);
    assert_eq!(popover_log.entries(), ["enter popover"]);
    assert_eq!(state.hovered(), Some("popover"));
}
