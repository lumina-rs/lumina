//! Keys along the focus path: a key the focused view does not consume reaches
//! its ancestors, activation follows the key handlers, and IME stays with the
//! focused view.
//!
//! Focus is given the way a user gives it, by pressing the focusable child;
//! the ancestors here are the panes and rows that used to lose every key the
//! moment focus landed inside them.

use std::cell::RefCell;
use std::rc::Rc;

use crate::api::events::{EventResult, KeyEvent, Modifiers, PointerEvent, PointerEventKind};
use crate::api::ime::ImeEvent;
use crate::api::shortcuts::Key;
use crate::api::{Style, View};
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
}

fn sized(width: f32, height: f32) -> Style {
    Style::new().width(width).height(height)
}

/// A 300×200 `pane` holding a focusable 100×50 `tile` at its origin, laid out
/// in a 400×300 root, with the tile focused by a press.
fn focused_tile(pane: View, tile: View) -> (ViewTree, InteractionContext) {
    let pane = pane
        .key("pane")
        .style(sized(300.0, 200.0))
        .child(tile.key("tile").style(sized(100.0, 50.0)).focusable(true));
    let root = View::new().style(sized(400.0, 300.0)).child(pane);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    let mut state = InteractionContext::new();
    let press = PointerEvent::new(10.0, 10.0);
    tree.handle_pointer_event(&mut state, press, PointerEventKind::Down);
    tree.handle_pointer_event(&mut state, press, PointerEventKind::Up);
    assert_eq!(state.focused(), Some("tile"), "the press focuses the tile");
    (tree, state)
}

fn logging_keys(
    name: &'static str,
    log: &Log,
    result: EventResult,
) -> impl Fn(&KeyEvent) -> EventResult + use<> {
    let log = log.clone();
    move |_| {
        log.push(name);
        result
    }
}

fn down(key: Key) -> KeyEvent {
    KeyEvent::down(key, Modifiers::default())
}

#[test]
fn a_key_the_focused_view_propagates_reaches_its_ancestor() {
    let log = Log::default();
    let (mut tree, mut state) = focused_tile(
        View::new().on_key_down(logging_keys("pane", &log, EventResult::Consume)),
        View::new().on_key_down(logging_keys("tile", &log, EventResult::Propagate)),
    );

    assert!(tree.handle_key_event(&mut state, down(Key::Right)));

    assert_eq!(log.entries(), ["tile", "pane"]);
}

#[test]
fn a_consumed_key_goes_no_further() {
    let log = Log::default();
    let (mut tree, mut state) = focused_tile(
        View::new().on_key_down(logging_keys("pane", &log, EventResult::Consume)),
        View::new().on_key_down(logging_keys("tile", &log, EventResult::Consume)),
    );

    tree.handle_key_event(&mut state, down(Key::Right));

    assert_eq!(log.entries(), ["tile"]);
}

#[test]
fn key_ups_and_characters_bubble_too() {
    let log = Log::default();
    let up_log = log.clone();
    let (mut tree, mut state) = focused_tile(
        View::new()
            .on_key_down(logging_keys("pane down", &log, EventResult::Consume))
            .on_key_up(move |_| {
                up_log.push("pane up");
                EventResult::Consume
            }),
        View::new(),
    );

    tree.handle_key_event(&mut state, KeyEvent::up(Key::A, Modifiers::default()));
    tree.handle_key_event(&mut state, KeyEvent::char('a', Modifiers::default()));

    assert_eq!(log.entries(), ["pane up", "pane down"]);
}

#[test]
fn nothing_consumes_a_key_with_no_handler_on_the_path() {
    let (mut tree, mut state) = focused_tile(View::new(), View::new());

    assert!(!tree.handle_key_event(&mut state, down(Key::Right)));
}

#[test]
fn an_ancestor_that_gives_enter_a_meaning_pre_empts_the_focused_click() {
    // The image viewer's library: the tile clicks to select, the pane opens
    // the selection on Enter.
    let log = Log::default();
    let click_log = log.clone();
    let (mut tree, mut state) = focused_tile(
        View::new().on_key_down(logging_keys("pane opens", &log, EventResult::Consume)),
        View::new().on_click(move || click_log.push("tile selects")),
    );
    // The press that focused the tile also clicked it.
    let before = log.entries().len();

    tree.handle_key_event(&mut state, down(Key::Enter));

    assert_eq!(log.entries()[before..], ["pane opens"]);
}

#[test]
fn an_unconsumed_enter_activates_the_focused_view() {
    let log = Log::default();
    let click_log = log.clone();
    let (mut tree, mut state) = focused_tile(
        View::new().on_key_down(logging_keys("pane", &log, EventResult::Propagate)),
        View::new().on_click(move || click_log.push("tile")),
    );
    let before = log.entries().len();

    assert!(tree.handle_key_event(&mut state, down(Key::Space)));

    assert_eq!(log.entries()[before..], ["pane", "tile"]);
}

#[test]
fn activation_bubbles_like_a_click() {
    let log = Log::default();
    let click_log = log.clone();
    let (mut tree, mut state) = focused_tile(
        View::new().on_click(move || click_log.push("pane")),
        View::new(),
    );
    let before = log.entries().len();

    assert!(tree.handle_key_event(&mut state, down(Key::Enter)));

    assert_eq!(log.entries()[before..], ["pane"]);
}

#[test]
fn ime_stays_with_the_focused_view() {
    let log = Log::default();
    let ime_log = log.clone();
    let (mut tree, state) = focused_tile(
        View::new().on_ime(move |_| {
            ime_log.push("pane ime");
            EventResult::Consume
        }),
        View::new(),
    );

    tree.handle_ime_event(&state, ImeEvent::Enabled);

    assert!(log.entries().is_empty());
}

#[test]
fn command_bubbles_from_focused_view_to_ancestor_until_consumed() {
    use crate::api::StandardCommand;

    let log = Log::default();
    let pane_log = log.clone();
    let tile_log = log.clone();
    let (mut tree, mut state) = focused_tile(
        View::new().on_command(move |cmd| {
            pane_log.push(match cmd {
                StandardCommand::Undo => "pane undo",
                _ => "pane other",
            });
            if cmd == StandardCommand::Undo {
                EventResult::Consume
            } else {
                EventResult::Propagate
            }
        }),
        View::new().on_command(move |cmd| {
            tile_log.push(match cmd {
                StandardCommand::Copy => "tile copy",
                StandardCommand::Undo => "tile undo",
                _ => "tile other",
            });
            if cmd == StandardCommand::Copy {
                EventResult::Consume
            } else {
                EventResult::Propagate
            }
        }),
    );

    assert!(tree.handle_command(&mut state, StandardCommand::Copy));
    assert!(tree.handle_command(&mut state, StandardCommand::Undo));
    assert!(!tree.handle_command(&mut state, StandardCommand::Paste));

    assert_eq!(
        log.entries(),
        [
            "tile copy",
            "tile undo",
            "pane undo",
            "tile other",
            "pane other"
        ]
    );
}

#[test]
fn command_without_focus_returns_false() {
    use crate::api::StandardCommand;

    let called = Log::default();
    let c = called.clone();
    let root = View::new().on_command(move |_| {
        c.push("root");
        EventResult::Consume
    });
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    let mut state = InteractionContext::new();

    assert!(!tree.handle_command(&mut state, StandardCommand::Copy));
    assert!(called.entries().is_empty());
}

#[test]
fn chained_on_command_handlers_fall_through_on_propagate() {
    use crate::api::StandardCommand;

    let log = Log::default();
    let l1 = log.clone();
    let l2 = log.clone();
    let (mut tree, mut state) = focused_tile(
        View::new(),
        View::new()
            .on_command(move |cmd| {
                l1.push("inner");
                if cmd == StandardCommand::SelectAll {
                    EventResult::Consume
                } else {
                    EventResult::Propagate
                }
            })
            .on_command(move |cmd| {
                l2.push("outer");
                if cmd == StandardCommand::Copy {
                    EventResult::Consume
                } else {
                    EventResult::Propagate
                }
            }),
    );

    assert!(tree.handle_command(&mut state, StandardCommand::Copy));
    assert!(tree.handle_command(&mut state, StandardCommand::SelectAll));
    assert_eq!(log.entries(), ["outer", "outer", "inner"]);
}

#[test]
fn command_respects_focus_trapping_overlay_and_event_filter() {
    use crate::api::{Event, FilterResult, StandardCommand};
    use crate::layout::{OverlayFocus, OverlayLayer};

    let log = Log::default();
    let bg_log = log.clone();
    let modal_log = log.clone();
    let (mut tree, mut state) = focused_tile(
        View::new().on_command(move |_| {
            bg_log.push("background");
            EventResult::Consume
        }),
        View::new(),
    );

    // Push a focus-trapping modal whose field is focused.
    let modal = View::new().key("modal").style(sized(200.0, 100.0)).child(
        View::new()
            .key("modal-field")
            .style(sized(100.0, 40.0))
            .focusable(true)
            .event_filter(|ev| match ev {
                Event::Command(StandardCommand::Cut) => FilterResult::Consume,
                _ => FilterResult::Pass,
            })
            .on_command(move |cmd| {
                if cmd == StandardCommand::Copy {
                    modal_log.push("modal copy");
                    EventResult::Consume
                } else {
                    EventResult::Propagate
                }
            }),
    );
    let mut modal_tree = ViewTree::new(modal).expect("modal tree");
    modal_tree
        .compute_layout(200.0, 100.0)
        .expect("modal layout");
    tree.set_overlay(OverlayLayer::new("modal-layer", modal_tree).focus(OverlayFocus::Trapped));
    state.set_focused(Some("modal-field"));

    // Cut is intercepted by event_filter on modal-field.
    assert!(tree.handle_command(&mut state, StandardCommand::Cut));
    // Copy is consumed by modal-field's on_command.
    assert!(tree.handle_command(&mut state, StandardCommand::Copy));
    // Undo is unhandled in modal and MUST NOT leak into background!
    assert!(!tree.handle_command(&mut state, StandardCommand::Undo));
    assert_eq!(log.entries(), ["modal copy"]);
}
