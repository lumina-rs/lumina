//! Pointer dispatch along the hit path: press claiming, click synthesis,
//! pressed chains, focus on press, and drag and drop through ancestors.
//!
//! Every tree here puts the view under the pointer inside the view that
//! handles the event, because that is the shape single-target dispatch got
//! wrong: a tooltip label inside a clickable row, a checkbox box inside the
//! row that toggles it.

use std::cell::RefCell;
use std::rc::Rc;

use crate::api::drag::{DragData, DragState};
use crate::api::events::{EventResult, Modifiers, PointerEvent, PointerEventKind, PointerType};
use crate::api::{Style, StyleOverride, View, ViewId};
use crate::layout::{InteractionContext, ViewTree};

/// Records handler calls in order.
#[derive(Clone, Default)]
struct Log(Rc<RefCell<Vec<&'static str>>>);

impl Log {
    fn push(&self, entry: &'static str) {
        self.0.borrow_mut().push(entry);
    }

    fn entries(&self) -> Vec<&'static str> {
        self.0.borrow().clone()
    }

    fn contains(&self, entry: &str) -> bool {
        self.0.borrow().contains(&entry)
    }
}

fn event(x: f32, y: f32, button: u8) -> PointerEvent {
    PointerEvent {
        x,
        y,
        local_x: 0.0,
        local_y: 0.0,
        button,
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

fn sized(width: f32, height: f32) -> Style {
    Style::new().width(width).height(height)
}

/// Lays `children` out left to right in a 400×300 root.
fn tree_of(children: Vec<View>) -> ViewTree {
    let mut root = View::new().style(sized(400.0, 300.0));
    for child in children {
        root = root.child(child);
    }
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    tree
}

fn press(tree: &mut ViewTree, state: &mut InteractionContext, x: f32, y: f32) -> bool {
    tree.handle_pointer_event(state, event(x, y, 0), PointerEventKind::Down)
}

fn release(tree: &mut ViewTree, state: &mut InteractionContext, x: f32, y: f32) -> bool {
    tree.handle_pointer_event(state, event(x, y, 0), PointerEventKind::Up)
}

fn move_to(tree: &mut ViewTree, state: &mut InteractionContext, x: f32, y: f32) -> bool {
    tree.handle_pointer_event(state, event(x, y, 0), PointerEventKind::Move)
}

fn click(tree: &mut ViewTree, state: &mut InteractionContext, x: f32, y: f32) {
    press(tree, state, x, y);
    release(tree, state, x, y);
}

/// A 200×50 row at the origin whose first child, a 100×30 label, carries
/// `label`'s decorations. The label covers (0..100, 0..30); the rest of the
/// row is the row itself.
fn row_with_label(row: View, label: View) -> View {
    row.key("row")
        .style(sized(200.0, 50.0))
        .child(label.key("label").style(sized(100.0, 30.0)))
}

// ==========================================================================
// Press claiming and click synthesis
// ==========================================================================

#[test]
fn a_click_on_a_tooltip_label_reaches_the_row() {
    let log = Log::default();
    let row_log = log.clone();
    // A tooltip registers user data on its trigger, which makes the label
    // interactive for hover and nothing else.
    let row = row_with_label(
        View::new().on_click(move || row_log.push("row")),
        View::new().user_data("tooltip"),
    );
    let mut tree = tree_of(vec![row]);
    let mut state = InteractionContext::new();

    click(&mut tree, &mut state, 10.0, 10.0);

    assert_eq!(log.entries(), ["row"]);
}

#[test]
fn a_hover_styled_child_passes_the_click_and_both_depress() {
    let log = Log::default();
    let row_log = log.clone();
    let row = row_with_label(
        View::new()
            .pressed_style(StyleOverride::new())
            .on_click(move || row_log.push("row")),
        View::new()
            .hover_style(StyleOverride::new())
            .pressed_style(StyleOverride::new()),
    );
    let mut tree = tree_of(vec![row]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);
    assert!(state.is_pressed("label"));
    assert!(state.is_pressed("row"));
    assert!(log.entries().is_empty());

    release(&mut tree, &mut state, 10.0, 10.0);
    assert!(!state.is_pressed("label"));
    assert!(!state.is_pressed("row"));
    assert_eq!(log.entries(), ["row"]);
}

#[test]
fn pressed_state_stops_at_the_owner() {
    let outer = View::new()
        .key("outer")
        .style(sized(300.0, 100.0))
        .pressed_style(StyleOverride::new())
        .on_click(|| {})
        .child(row_with_label(
            View::new().on_click(|| {}),
            View::new().pressed_style(StyleOverride::new()),
        ));
    let mut tree = tree_of(vec![outer]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);

    assert!(state.is_pressed("label"));
    assert!(state.is_pressed("row"));
    assert!(!state.is_pressed("outer"));
}

#[test]
fn a_field_that_consumes_its_press_keeps_the_click_from_its_row() {
    let log = Log::default();
    let row_log = log.clone();
    let field_log = log.clone();
    let row = row_with_label(
        View::new().on_click(move || row_log.push("row")),
        View::new().on_pointer_down(move |_| {
            field_log.push("field down");
            EventResult::ConsumeAndCapture
        }),
    );
    let mut tree = tree_of(vec![row]);
    let mut state = InteractionContext::new();

    click(&mut tree, &mut state, 10.0, 10.0);

    assert_eq!(log.entries(), ["field down"]);
    assert_eq!(tree.captured(), None, "the release ends the capture");
}

#[test]
fn a_field_that_consumes_its_press_still_gets_its_own_click() {
    let log = Log::default();
    let row_log = log.clone();
    let field_log = log.clone();
    let row = row_with_label(
        View::new().on_click(move || row_log.push("row")),
        View::new()
            .on_pointer_down(|_| EventResult::Consume)
            .on_click(move || field_log.push("field")),
    );
    let mut tree = tree_of(vec![row]);
    let mut state = InteractionContext::new();

    click(&mut tree, &mut state, 10.0, 10.0);

    assert_eq!(log.entries(), ["field"]);
}

#[test]
fn a_consumed_press_stays_with_its_owner_across_a_rebuild() {
    let log = Log::default();
    let row = |log: &Log| {
        let row_log = log.clone();
        row_with_label(
            View::new().on_click(move || row_log.push("row")),
            View::new().on_pointer_down(|_| EventResult::ConsumeAndCapture),
        )
    };
    let mut tree = tree_of(vec![row(&log)]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);
    // A press commonly rebuilds the tree (the field starts editing).
    let root = View::new().style(sized(400.0, 300.0)).child(row(&log));
    tree.set_root(root).expect("rebuild");
    tree.compute_layout(400.0, 300.0).expect("layout");
    release(&mut tree, &mut state, 10.0, 10.0);

    assert!(log.entries().is_empty());
}

#[test]
fn a_button_claims_its_press_before_an_ancestor_press_handler() {
    let log = Log::default();
    let button_log = log.clone();
    let field_log = log.clone();
    // A number field's stepper: the field starts editing and captures on
    // press, the stepper inside it only clicks.
    let field = row_with_label(
        View::new().on_pointer_down(move |_| {
            field_log.push("field down");
            EventResult::ConsumeAndCapture
        }),
        View::new().on_click(move || button_log.push("stepper")),
    );
    let mut tree = tree_of(vec![field]);
    let mut state = InteractionContext::new();

    click(&mut tree, &mut state, 10.0, 10.0);

    assert_eq!(log.entries(), ["stepper"]);
    assert_eq!(tree.captured(), None);
}

#[test]
fn a_propagated_click_reaches_the_parent_after_the_child() {
    let log = Log::default();
    let row_log = log.clone();
    let child_log = log.clone();
    let row = row_with_label(
        View::new().on_click(move || row_log.push("row")),
        View::new().on_click_event(move |_| {
            child_log.push("child");
            EventResult::Propagate
        }),
    );
    let mut tree = tree_of(vec![row]);
    let mut state = InteractionContext::new();

    click(&mut tree, &mut state, 10.0, 10.0);

    assert_eq!(log.entries(), ["child", "row"]);
}

#[test]
fn a_right_click_without_a_context_menu_clicks_nothing() {
    let log = Log::default();
    let row_log = log.clone();
    let button = View::new()
        .key("button")
        .style(sized(100.0, 50.0))
        .on_click(move || row_log.push("click"));
    let mut tree = tree_of(vec![button]);
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(&mut state, event(10.0, 10.0, 1), PointerEventKind::Down);
    tree.handle_pointer_event(&mut state, event(10.0, 10.0, 1), PointerEventKind::Up);

    assert!(log.entries().is_empty());
}

#[test]
fn a_context_menu_bubbles_to_the_row_that_has_one() {
    let log = Log::default();
    let row_log = log.clone();
    let row = row_with_label(
        View::new().on_click(|| {}).on_context_menu(move |_| {
            row_log.push("menu");
            EventResult::Consume
        }),
        View::new().on_click(|| {}),
    );
    let mut tree = tree_of(vec![row]);
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(&mut state, event(10.0, 10.0, 1), PointerEventKind::Down);
    tree.handle_pointer_event(&mut state, event(10.0, 10.0, 1), PointerEventKind::Up);

    assert_eq!(log.entries(), ["menu"]);
}

#[test]
fn a_release_outside_the_owner_clicks_nothing() {
    let log = Log::default();
    let row_log = log.clone();
    let row = row_with_label(
        View::new().on_click(move || row_log.push("row")),
        View::new(),
    );
    let mut tree = tree_of(vec![row]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);
    release(&mut tree, &mut state, 300.0, 200.0);

    assert!(log.entries().is_empty());
}

#[test]
fn a_release_elsewhere_inside_the_owner_clicks() {
    let log = Log::default();
    let row_log = log.clone();
    let row = row_with_label(
        View::new().on_click(move || row_log.push("row")),
        View::new().user_data("tooltip"),
    );
    let mut tree = tree_of(vec![row]);
    let mut state = InteractionContext::new();

    // Pressed on the label, released on the row's own padding.
    press(&mut tree, &mut state, 10.0, 10.0);
    release(&mut tree, &mut state, 150.0, 40.0);

    assert_eq!(log.entries(), ["row"]);
}

#[test]
fn a_release_outside_the_window_still_ends_the_press() {
    let button = View::new()
        .key("button")
        .style(sized(100.0, 50.0))
        .pressed_style(StyleOverride::new())
        .on_click(|| {});
    let mut tree = tree_of(vec![button]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);
    assert!(state.is_pressed("button"));
    release(&mut tree, &mut state, -20.0, -20.0);

    assert!(!state.is_pressed("button"));
    assert_eq!(tree.press_owner, None);
}

#[test]
fn the_release_goes_to_the_owner_and_bubbles_on_propagate() {
    let log = Log::default();
    let outer_log = log.clone();
    let row_log = log.clone();
    let outer = View::new()
        .key("outer")
        .style(sized(300.0, 100.0))
        .on_pointer_up(move |_| {
            outer_log.push("outer up");
            EventResult::Consume
        })
        .child(row_with_label(
            View::new().on_click(|| {}).on_pointer_up(move |_| {
                row_log.push("row up");
                EventResult::Propagate
            }),
            View::new(),
        ));
    let mut tree = tree_of(vec![outer]);
    let mut state = InteractionContext::new();

    click(&mut tree, &mut state, 10.0, 10.0);

    assert_eq!(log.entries(), ["row up", "outer up"]);
}

#[test]
fn a_captured_move_does_not_bubble() {
    let log = Log::default();
    let outer_log = log.clone();
    let handle_log = log.clone();
    let outer = View::new()
        .key("outer")
        .style(sized(300.0, 100.0))
        .on_pointer_move(move |_| {
            outer_log.push("outer move");
            EventResult::Consume
        })
        .child(row_with_label(
            View::new()
                .on_pointer_down(|_| EventResult::ConsumeAndCapture)
                .on_pointer_move(move |_| {
                    handle_log.push("handle move");
                    EventResult::Propagate
                }),
            View::new(),
        ));
    let mut tree = tree_of(vec![outer]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);
    move_to(&mut tree, &mut state, 20.0, 10.0);

    assert_eq!(log.entries(), ["handle move"]);
}

#[test]
fn an_uncaptured_move_bubbles_from_the_deepest_view() {
    let log = Log::default();
    let row_log = log.clone();
    let label_log = log.clone();
    let row = row_with_label(
        View::new().on_pointer_move(move |_| {
            row_log.push("row move");
            EventResult::Consume
        }),
        View::new().on_pointer_move(move |_| {
            label_log.push("label move");
            EventResult::Propagate
        }),
    );
    let mut tree = tree_of(vec![row]);
    let mut state = InteractionContext::new();

    assert!(move_to(&mut tree, &mut state, 10.0, 10.0));

    assert_eq!(log.entries(), ["label move", "row move"]);
}

#[test]
fn dispatch_click_bubbles_from_the_given_view() {
    let log = Log::default();
    let row_log = log.clone();
    let row = View::new()
        .key("row")
        .style(sized(200.0, 50.0))
        .on_click(move || row_log.push("row"));
    let label = View::new().key("label").style(sized(100.0, 30.0));
    let label_id = label.id();
    let mut tree = tree_of(vec![row.child(label)]);

    assert!(tree.dispatch_click(label_id));
    assert_eq!(log.entries(), ["row"]);
}

// ==========================================================================
// Focus on press
// ==========================================================================

#[test]
fn a_press_focuses_the_nearest_focusable_view_on_the_path() {
    let pane = View::new()
        .key("pane")
        .style(sized(300.0, 200.0))
        .focusable(true)
        .child(View::new().key("tile").style(sized(100.0, 100.0)));
    let mut tree = tree_of(vec![pane]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);

    assert_eq!(state.focused(), Some("pane"));
}

#[test]
fn a_press_with_nothing_focusable_clears_focus() {
    let field = View::new()
        .key("field")
        .style(sized(100.0, 50.0))
        .focusable(true);
    let label = View::new().key("label").style(sized(100.0, 50.0));
    let mut tree = tree_of(vec![field, label]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);
    release(&mut tree, &mut state, 10.0, 10.0);
    assert_eq!(state.focused(), Some("field"));

    // The label sits at x 100..200.
    press(&mut tree, &mut state, 150.0, 10.0);
    assert_eq!(state.focused(), None);
}

/// A press on the editable view that already has focus asks the platform
/// for the soft keyboard again, once; a press that focuses it afresh does
/// not, since enabling text input shows the keyboard by itself.
#[test]
fn a_press_on_the_focused_field_summons_the_keyboard_again() {
    let field = View::new()
        .key("field")
        .style(sized(100.0, 50.0))
        .focusable(true)
        .on_ime(|_| EventResult::Consume);
    let mut tree = tree_of(vec![field]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);
    let output = tree.platform_output(&state);
    assert!(output.ime_allowed);
    assert!(!output.ime_summon, "the first press enables text input");

    press(&mut tree, &mut state, 10.0, 10.0);
    assert!(tree.platform_output(&state).ime_summon);
    assert!(!tree.platform_output(&state).ime_summon, "taken once");
}

// ==========================================================================
// Drag and drop
// ==========================================================================

#[test]
fn pressing_a_tooltip_label_drags_its_row() {
    let row = row_with_label(
        View::new().draggable(DragData::new("row")),
        View::new().user_data("tooltip"),
    );
    let row_id = row.id();
    let mut tree = tree_of(vec![row]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);
    move_to(&mut tree, &mut state, 40.0, 10.0);

    assert_eq!(tree.drag_phase(), DragState::Active);
    assert_eq!(tree.captured(), Some(row_id));
}

#[test]
fn a_button_inside_a_draggable_row_clicks_and_does_not_drag() {
    let log = Log::default();
    let button_log = log.clone();
    let row = row_with_label(
        View::new().draggable(DragData::new("row")),
        View::new().on_click(move || button_log.push("button")),
    );
    let mut tree = tree_of(vec![row]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);
    assert_eq!(tree.drag_phase(), DragState::Idle);
    release(&mut tree, &mut state, 10.0, 10.0);

    assert_eq!(log.entries(), ["button"]);
}

#[test]
fn a_drop_on_a_label_reaches_the_zone_around_it() {
    let log = Log::default();
    let drop_log = log.clone();
    let source = View::new()
        .key("source")
        .style(sized(200.0, 50.0))
        .draggable(DragData::new("payload"));
    // The zone sits at x 200..400; its label covers 200..300 × 0..30.
    let zone = row_with_label(
        View::new().drop_target(|_| true).on_drop(move |_, _, _| {
            drop_log.push("zone");
            EventResult::Consume
        }),
        View::new().user_data("tooltip"),
    );
    let mut tree = tree_of(vec![source, zone]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);
    move_to(&mut tree, &mut state, 150.0, 10.0);
    move_to(&mut tree, &mut state, 210.0, 10.0);
    release(&mut tree, &mut state, 210.0, 10.0);

    assert_eq!(log.entries(), ["zone"]);
}

#[test]
fn a_drag_over_its_own_subtree_finds_no_target_in_it() {
    let log = Log::default();
    let drop_log = log.clone();
    // A source that is also a drop zone must not receive itself.
    let source = row_with_label(
        View::new()
            .draggable(DragData::new("payload"))
            .drop_target(|_| true)
            .on_drop(move |_, _, _| {
                drop_log.push("source");
                EventResult::Consume
            }),
        View::new(),
    );
    let mut tree = tree_of(vec![source]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);
    move_to(&mut tree, &mut state, 60.0, 10.0);
    release(&mut tree, &mut state, 60.0, 10.0);

    assert!(!log.contains("source"));
}

/// A source whose `on_drag_start` returns `Propagate` declines the drag at
/// its threshold: nothing is dragged, no zone is entered, and the press goes
/// on as an ordinary press that clicks on release.
#[test]
fn a_declined_drag_start_leaves_an_ordinary_press() {
    let log = Log::default();
    let start_log = log.clone();
    let click_log = log.clone();
    let enter_log = log.clone();
    let move_log = log.clone();
    let source = View::new()
        .key("source")
        .style(sized(200.0, 50.0))
        .draggable(DragData::new("payload"))
        .on_drag_start(move |_| {
            start_log.push("start");
            EventResult::Propagate
        })
        .on_pointer_move(move |_| {
            move_log.push("move");
            EventResult::Propagate
        })
        .on_click(move || click_log.push("click"));
    let zone = View::new()
        .key("zone")
        .style(sized(200.0, 50.0))
        .drop_target(|_| true)
        .on_drag_enter(move |_| {
            enter_log.push("enter");
            EventResult::Consume
        });
    let mut tree = tree_of(vec![source, zone]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);
    move_to(&mut tree, &mut state, 40.0, 10.0);
    assert_eq!(tree.drag_phase(), DragState::Idle);
    assert_eq!(tree.captured(), None, "the drag's capture is released");
    release(&mut tree, &mut state, 40.0, 10.0);

    assert_eq!(log.entries(), ["start", "move", "click"]);
}

/// A source that captured on its own press keeps that capture when it
/// declines the drag: the capture was never the drag's.
#[test]
fn a_declined_drag_start_keeps_a_capture_the_source_took() {
    let source = View::new()
        .key("source")
        .style(sized(200.0, 50.0))
        .draggable(DragData::new("payload"))
        .on_pointer_down(|_| EventResult::ConsumeAndCapture)
        .on_drag_start(|_| EventResult::Propagate);
    let source_id = source.id();
    let mut tree = tree_of(vec![source]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);
    move_to(&mut tree, &mut state, 40.0, 10.0);

    assert_eq!(tree.drag_phase(), DragState::Idle);
    assert_eq!(tree.captured(), Some(source_id));
}

#[test]
fn a_new_press_clears_what_the_last_one_left_pressed() {
    let button = View::new()
        .key("button")
        .style(sized(100.0, 50.0))
        .pressed_style(StyleOverride::new())
        .on_click(|| {});
    let other = View::new()
        .key("other")
        .style(sized(100.0, 50.0))
        .pressed_style(StyleOverride::new())
        .on_click(|| {});
    let other_id: ViewId = other.id();
    let mut tree = tree_of(vec![button, other]);
    let mut state = InteractionContext::new();

    press(&mut tree, &mut state, 10.0, 10.0);
    // A second press arrives with no release between (a lost Up).
    press(&mut tree, &mut state, 150.0, 10.0);

    assert!(!state.is_pressed("button"));
    assert!(state.is_pressed("other"));
    assert_eq!(tree.press_owner.map(|owner| owner.view), Some(other_id));
}
