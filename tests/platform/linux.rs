//! Linux platform integration tests: evdev input, from raw kernel events
//! through to `ViewTree` dispatch. No hardware is needed; the DRM side's
//! hardware tests live beside the code and run with `--ignored`.

#![cfg(target_os = "linux")]

use lumina::platform::input::{InputEvent, TouchEventType};

// ============================================================================
// evdev decoding
//
// Every sequence below is what the kernel writes to /dev/input/eventN for the
// described hardware, SYN_REPORT framing included, fed through the same
// decoder `InputProcessor` runs.
// ============================================================================

use lumina::platform::input::evdev::{
    self, AbsInfo, AbsoluteAxisCode as Abs, EventType, KeyCode, RelativeAxisCode as Rel,
};
use lumina::platform::input::{AbsoluteRole, EvdevDecoder, buttons, keys};

const SCREEN: (u32, u32) = (800, 480);

fn abs(axis: Abs, value: i32) -> evdev::InputEvent {
    evdev::InputEvent::new(EventType::ABSOLUTE.0, axis.0, value)
}

fn rel(axis: Rel, value: i32) -> evdev::InputEvent {
    evdev::InputEvent::new(EventType::RELATIVE.0, axis.0, value)
}

fn key(code: KeyCode, value: i32) -> evdev::InputEvent {
    evdev::InputEvent::new(EventType::KEY.0, code.code(), value)
}

fn syn() -> evdev::InputEvent {
    evdev::InputEvent::new(EventType::SYNCHRONIZATION.0, 0, 0)
}

fn range(max: i32) -> AbsInfo {
    AbsInfo::new(0, 0, max, 0, 0, 0)
}

/// A capacitive panel whose sensor grid is finer than the screen: 0..=4095
/// on both axes, mapped onto 800x480.
fn touchscreen() -> EvdevDecoder {
    let role = AbsoluteRole::classify(
        [
            (Abs::ABS_X, range(4095)),
            (Abs::ABS_Y, range(4095)),
            (Abs::ABS_MT_SLOT, range(9)),
            (Abs::ABS_MT_POSITION_X, range(4095)),
            (Abs::ABS_MT_POSITION_Y, range(4095)),
            (Abs::ABS_MT_TRACKING_ID, range(65535)),
        ],
        true,
        true,
    );
    assert!(matches!(role, AbsoluteRole::MultiTouch { .. }));
    EvdevDecoder::new(role, SCREEN)
}

fn mouse() -> EvdevDecoder {
    EvdevDecoder::new(AbsoluteRole::classify([], false, false), SCREEN)
}

fn decode(decoder: &mut EvdevDecoder, raw: &[evdev::InputEvent]) -> Vec<InputEvent> {
    let mut cursor = (0.0, 0.0);
    decode_with_cursor(decoder, &mut cursor, raw)
}

fn decode_with_cursor(
    decoder: &mut EvdevDecoder,
    cursor: &mut (f64, f64),
    raw: &[evdev::InputEvent],
) -> Vec<InputEvent> {
    let mut out = Vec::new();
    for event in raw {
        decoder.push(*event, cursor, &mut out);
    }
    out
}

fn touches(events: &[InputEvent]) -> Vec<(u32, TouchEventType, i64, i64)> {
    events
        .iter()
        .filter_map(|event| match event {
            InputEvent::Touch { slot, state, x, y } => {
                Some((*slot, *state, x.round() as i64, y.round() as i64))
            }
            _ => None,
        })
        .collect()
}

/// The first finger on a panel: the kernel omits ABS_MT_SLOT because slot 0
/// is already current, and mirrors the contact onto BTN_TOUCH/ABS_X/ABS_Y.
fn first_finger_down(x: i32, y: i32) -> Vec<evdev::InputEvent> {
    vec![
        abs(Abs::ABS_MT_TRACKING_ID, 41),
        abs(Abs::ABS_MT_POSITION_X, x),
        abs(Abs::ABS_MT_POSITION_Y, y),
        key(KeyCode::BTN_TOUCH, 1),
        abs(Abs::ABS_X, x),
        abs(Abs::ABS_Y, y),
        syn(),
    ]
}

#[test]
fn nothing_is_emitted_before_the_frame_closes() {
    let mut panel = touchscreen();
    let mut frame = first_finger_down(2048, 2048);
    frame.pop();
    assert!(decode(&mut panel, &frame).is_empty());
    assert_eq!(decode(&mut panel, &[syn()]).len(), 1);
}

#[test]
fn touch_down_is_one_event_scaled_by_the_axis_range() {
    let mut panel = touchscreen();
    let events = decode(&mut panel, &first_finger_down(2048, 1024));
    // 2048/4096 of 800 and 1024/4096 of 480; the ABS_X/BTN_TOUCH mirror
    // must not add a pointer event or a button press.
    assert_eq!(events.len(), 1);
    assert_eq!(touches(&events), [(0, TouchEventType::Down, 400, 120)]);
}

#[test]
fn a_diagonal_move_is_one_event_not_one_per_axis() {
    let mut panel = touchscreen();
    decode(&mut panel, &first_finger_down(0, 0));
    let events = decode(
        &mut panel,
        &[
            abs(Abs::ABS_MT_POSITION_X, 4095),
            abs(Abs::ABS_MT_POSITION_Y, 4095),
            abs(Abs::ABS_X, 4095),
            abs(Abs::ABS_Y, 4095),
            syn(),
        ],
    );
    let [(0, TouchEventType::Move, x, y)] = touches(&events)[..] else {
        panic!("expected one move, got {events:?}");
    };
    assert!((799..=800).contains(&x) && (479..=480).contains(&y));
}

#[test]
fn lift_reports_up_at_the_last_position() {
    let mut panel = touchscreen();
    decode(&mut panel, &first_finger_down(2048, 2048));
    let events = decode(
        &mut panel,
        &[
            abs(Abs::ABS_MT_TRACKING_ID, -1),
            key(KeyCode::BTN_TOUCH, 0),
            syn(),
        ],
    );
    assert_eq!(touches(&events), [(0, TouchEventType::Up, 400, 240)]);
    assert_eq!(panel.contacts().count(), 0);
}

#[test]
fn two_fingers_keep_their_slots() {
    let mut panel = touchscreen();
    decode(&mut panel, &first_finger_down(1024, 1024));

    let second_down = decode(
        &mut panel,
        &[
            abs(Abs::ABS_MT_SLOT, 1),
            abs(Abs::ABS_MT_TRACKING_ID, 42),
            abs(Abs::ABS_MT_POSITION_X, 3072),
            abs(Abs::ABS_MT_POSITION_Y, 3072),
            syn(),
        ],
    );
    assert_eq!(touches(&second_down), [(1, TouchEventType::Down, 600, 360)]);
    assert_eq!(panel.contacts().count(), 2);

    // Both move in one frame; the kernel switches slot between them.
    let both_move = decode(
        &mut panel,
        &[
            abs(Abs::ABS_MT_SLOT, 0),
            abs(Abs::ABS_MT_POSITION_X, 2048),
            abs(Abs::ABS_MT_SLOT, 1),
            abs(Abs::ABS_MT_POSITION_Y, 2048),
            syn(),
        ],
    );
    assert_eq!(
        touches(&both_move),
        [
            (0, TouchEventType::Move, 400, 120),
            (1, TouchEventType::Move, 600, 240),
        ]
    );

    // The first finger lifts; the second stays down in slot 1.
    let first_up = decode(
        &mut panel,
        &[
            abs(Abs::ABS_MT_SLOT, 0),
            abs(Abs::ABS_MT_TRACKING_ID, -1),
            syn(),
        ],
    );
    assert_eq!(touches(&first_up), [(0, TouchEventType::Up, 400, 120)]);
    assert_eq!(panel.contacts().collect::<Vec<_>>(), [(600.0, 240.0)]);
}

#[test]
fn a_frame_that_changes_nothing_emits_nothing() {
    let mut panel = touchscreen();
    decode(&mut panel, &first_finger_down(100, 100));
    assert!(decode(&mut panel, &[syn()]).is_empty());
}

#[test]
fn a_touchpad_is_not_a_touchscreen() {
    // Same axes as the panel, but not INPUT_PROP_DIRECT.
    let role = AbsoluteRole::classify(
        [
            (Abs::ABS_MT_POSITION_X, range(1216)),
            (Abs::ABS_MT_POSITION_Y, range(680)),
        ],
        true,
        false,
    );
    assert_eq!(role, AbsoluteRole::None);
}

#[test]
fn single_touch_panel_reports_through_btn_touch() {
    let role = AbsoluteRole::classify(
        [(Abs::ABS_X, range(1023)), (Abs::ABS_Y, range(1023))],
        true,
        true,
    );
    let mut panel = EvdevDecoder::new(role, SCREEN);
    let down = decode(
        &mut panel,
        &[
            abs(Abs::ABS_X, 512),
            abs(Abs::ABS_Y, 512),
            key(KeyCode::BTN_TOUCH, 1),
            syn(),
        ],
    );
    assert_eq!(touches(&down), [(0, TouchEventType::Down, 400, 240)]);
    let up = decode(&mut panel, &[key(KeyCode::BTN_TOUCH, 0), syn()]);
    assert_eq!(touches(&up), [(0, TouchEventType::Up, 400, 240)]);
}

#[test]
fn mouse_motion_merges_axes_and_clamps_to_the_screen() {
    let mut mouse = mouse();
    let mut cursor = (790.0, 10.0);
    let events = decode_with_cursor(
        &mut mouse,
        &mut cursor,
        &[rel(Rel::REL_X, 25), rel(Rel::REL_Y, -30), syn()],
    );
    assert_eq!(cursor, (800.0, 0.0));
    assert!(matches!(
        events[..],
        [InputEvent::PointerMotion { x, y, dx, dy }]
            if (x, y, dx, dy) == (800.0, 0.0, 25.0, -30.0)
    ));
}

#[test]
fn a_click_that_arrives_with_motion_lands_after_it() {
    let mut mouse = mouse();
    let events = decode(
        &mut mouse,
        &[key(KeyCode::BTN_LEFT, 1), rel(Rel::REL_X, 5), syn()],
    );
    assert!(matches!(
        events[..],
        [
            InputEvent::PointerMotion { .. },
            InputEvent::ButtonPress {
                button: buttons::BTN_LEFT
            }
        ]
    ));
}

#[test]
fn keys_report_press_repeat_and_release() {
    let mut keyboard = mouse();
    let events = decode(
        &mut keyboard,
        &[
            key(KeyCode::KEY_A, 1),
            syn(),
            key(KeyCode::KEY_A, 2),
            syn(),
            key(KeyCode::KEY_A, 0),
            syn(),
        ],
    );
    assert!(matches!(
        events[..],
        [
            InputEvent::KeyPress {
                key: keys::KEY_A,
                repeat: false
            },
            InputEvent::KeyPress {
                key: keys::KEY_A,
                repeat: true
            },
            InputEvent::KeyRelease { key: keys::KEY_A },
        ]
    ));
}

#[test]
fn wheel_clicks_become_scroll() {
    let mut mouse = mouse();
    let events = decode(&mut mouse, &[rel(Rel::REL_WHEEL, -1), syn()]);
    assert!(matches!(
        events[..],
        [InputEvent::Scroll { dx, dy }] if (dx, dy) == (0.0, -1.0)
    ));
}

// ============================================================================
// evdev into the ViewTree
//
// The same raw sequences, decoded and dispatched the way `kiosk_demo` does it.
// ============================================================================

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use lumina::{EventResult, InteractionContext, KeyEvent, Style, View, ViewTree};

/// A full-screen tree with one 200x100 button whose top-left is (300, 190):
/// centred on the 800x480 screen.
fn button_tree(clicks: &Rc<Cell<u32>>) -> ViewTree {
    let clicks = Rc::clone(clicks);
    let root = View::new()
        .style(Style::new().width(800.0).height(480.0).center())
        .child(
            View::new()
                .style(Style::new().width(200.0).height(100.0))
                .on_click(move || clicks.set(clicks.get() + 1)),
        );
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(800.0, 480.0).expect("layout");
    tree
}

fn dispatch(tree: &mut ViewTree, state: &mut InteractionContext, events: &[InputEvent]) {
    for event in events {
        tree.handle_evdev_event(state, event);
    }
}

fn finger_up() -> Vec<evdev::InputEvent> {
    vec![
        abs(Abs::ABS_MT_TRACKING_ID, -1),
        key(KeyCode::BTN_TOUCH, 0),
        syn(),
    ]
}

#[test]
fn a_tap_on_the_panel_clicks_the_button_under_it() {
    let clicks = Rc::new(Cell::new(0));
    let mut tree = button_tree(&clicks);
    let mut state = InteractionContext::new();
    let mut panel = touchscreen();

    // Panel centre is screen centre, inside the button.
    let mut raw = first_finger_down(2048, 2048);
    raw.extend(finger_up());
    dispatch(&mut tree, &mut state, &decode(&mut panel, &raw));

    assert_eq!(clicks.get(), 1);
}

#[test]
fn a_tap_beside_the_button_clicks_nothing() {
    let clicks = Rc::new(Cell::new(0));
    let mut tree = button_tree(&clicks);
    let mut state = InteractionContext::new();
    let mut panel = touchscreen();

    // (100, 100) on the panel is about (20, 12) on screen.
    let mut raw = first_finger_down(100, 100);
    raw.extend(finger_up());
    dispatch(&mut tree, &mut state, &decode(&mut panel, &raw));

    assert_eq!(clicks.get(), 0);
}

#[test]
fn touch_positions_are_divided_by_the_scale_factor() {
    let clicks = Rc::new(Cell::new(0));
    let mut tree = button_tree(&clicks);
    tree.set_scale_factor(2.0);
    let mut state = InteractionContext::new();
    // A 1600x960 display showing the 800x480 logical tree at 2x.
    let mut panel = touchscreen();
    panel.set_screen_size(1600, 960);

    let mut raw = first_finger_down(2048, 2048);
    raw.extend(finger_up());
    dispatch(&mut tree, &mut state, &decode(&mut panel, &raw));

    assert_eq!(clicks.get(), 1);
}

#[test]
fn a_second_finger_does_not_click() {
    let clicks = Rc::new(Cell::new(0));
    let mut tree = button_tree(&clicks);
    let mut state = InteractionContext::new();
    let mut panel = touchscreen();

    // First finger rests off the button; a second taps the button.
    let mut raw = first_finger_down(100, 100);
    raw.extend([
        abs(Abs::ABS_MT_SLOT, 1),
        abs(Abs::ABS_MT_TRACKING_ID, 42),
        abs(Abs::ABS_MT_POSITION_X, 2048),
        abs(Abs::ABS_MT_POSITION_Y, 2048),
        syn(),
        abs(Abs::ABS_MT_TRACKING_ID, -1),
        syn(),
    ]);
    dispatch(&mut tree, &mut state, &decode(&mut panel, &raw));

    assert_eq!(clicks.get(), 0, "the tree's touch model is single-pointer");
}

#[test]
fn a_mouse_click_lands_where_the_cursor_was_moved() {
    let clicks = Rc::new(Cell::new(0));
    let mut tree = button_tree(&clicks);
    let mut state = InteractionContext::new();
    let mut mouse = mouse();

    let raw = [
        rel(Rel::REL_X, 400),
        rel(Rel::REL_Y, 240),
        syn(),
        key(KeyCode::BTN_LEFT, 1),
        syn(),
        key(KeyCode::BTN_LEFT, 0),
        syn(),
    ];
    dispatch(&mut tree, &mut state, &decode(&mut mouse, &raw));

    assert_eq!(clicks.get(), 1);
}

#[test]
fn typing_reaches_the_focused_view_with_shift_applied() {
    let typed = Rc::new(RefCell::new(String::new()));
    let sink = Rc::clone(&typed);
    let root = View::new()
        .style(Style::new().width(800.0).height(480.0))
        .child(
            View::new()
                .style(Style::new().width(200.0).height(100.0))
                .focusable(true)
                .on_key_down(move |event| {
                    if let KeyEvent::Char { ch, .. } = event {
                        sink.borrow_mut().push(*ch);
                    }
                    EventResult::Consume
                }),
        );
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(800.0, 480.0).expect("layout");
    let mut state = InteractionContext::new();
    let mut keyboard = mouse();

    let tap = |code: KeyCode| [key(code, 1), syn(), key(code, 0), syn()];
    let mut raw = Vec::new();
    raw.extend(tap(KeyCode::KEY_TAB));
    raw.extend([key(KeyCode::KEY_LEFTSHIFT, 1), syn()]);
    raw.extend(tap(KeyCode::KEY_H));
    raw.extend([key(KeyCode::KEY_LEFTSHIFT, 0), syn()]);
    raw.extend(tap(KeyCode::KEY_I));
    raw.extend(tap(KeyCode::KEY_1));
    // Ctrl+A is a command, not text.
    raw.extend([key(KeyCode::KEY_LEFTCTRL, 1), syn()]);
    raw.extend(tap(KeyCode::KEY_A));
    raw.extend([key(KeyCode::KEY_LEFTCTRL, 0), syn()]);
    dispatch(&mut tree, &mut state, &decode(&mut keyboard, &raw));

    assert_eq!(*typed.borrow(), "Hi1");
}
