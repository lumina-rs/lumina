//! Reactive batching across engine-dispatched events, assistive actions,
//! animation callbacks, and timers.
//!
//! Every test asserts both the effect run count and the exact tuples observed
//! so a regression that flushes mid-handler (exposing old/new mixes) fails
//! immediately.

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::Duration;

use crate::a11y::AccessibilityAction;
use crate::api::events::{
    EventResult, GesturePhase, KeyEvent, MagnifyEvent, Modifiers, PointerEvent, PointerEventKind,
    PointerType, ScrollEvent, ScrollPhase,
};
use crate::api::ime::ImeEvent;
use crate::api::shortcuts::Key;
use crate::api::{Computed, Effect, Signal, Style, View};
use crate::layout::{InteractionContext, ViewTree};
use crate::math::{AnimationCallbacks, AnimationEvent, animation_signal};

fn pointer(x: f32, y: f32) -> PointerEvent {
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

fn sized(width: f32, height: f32) -> Style {
    Style::new().width(width).height(height)
}

fn tree_of(children: Vec<View>) -> ViewTree {
    let mut root = View::new().style(sized(400.0, 300.0));
    for child in children {
        root = root.child(child);
    }
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    tree
}

type ObservedPairs = Rc<RefCell<Vec<(i32, i32)>>>;

/// Returns `(a, b, observed, _effect)` where `observed` records every `(a, b)`
/// snapshot the effect sees after its initial run.
fn observe_pair() -> (Signal<i32>, Signal<i32>, ObservedPairs, Effect) {
    let a = Signal::new(0);
    let b = Signal::new(0);
    let observed = Rc::new(RefCell::new(Vec::new()));
    let eff = Effect::new({
        let a = a.clone();
        let b = b.clone();
        let observed = Rc::clone(&observed);
        move || {
            observed.borrow_mut().push((a.get(), b.get()));
        }
    });
    observed.borrow_mut().clear();
    (a, b, observed, eff)
}

#[test]
fn click_handler_multiple_signal_writes_flush_once() {
    let (a, b, observed, _eff) = observe_pair();
    let btn = View::new().key("btn").style(sized(100.0, 50.0)).on_click({
        let a = a.clone();
        let b = b.clone();
        move || {
            a.set(1);
            b.set(2);
        }
    });
    let mut tree = tree_of(vec![btn]);
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(&mut state, pointer(10.0, 10.0), PointerEventKind::Down);
    tree.handle_pointer_event(&mut state, pointer(10.0, 10.0), PointerEventKind::Up);

    assert_eq!(*observed.borrow(), vec![(1, 2)]);
}

#[test]
fn pointer_up_and_synthesized_click_coalesce_into_one_flush() {
    let (a, b, observed, _eff) = observe_pair();
    let btn = View::new()
        .key("btn")
        .style(sized(100.0, 50.0))
        .on_pointer_up({
            let a = a.clone();
            move |_| {
                a.set(10);
                EventResult::Consume
            }
        })
        .on_click({
            let b = b.clone();
            move || {
                b.set(20);
            }
        });
    let mut tree = tree_of(vec![btn]);
    let mut state = InteractionContext::new();

    tree.handle_pointer_event(&mut state, pointer(10.0, 10.0), PointerEventKind::Down);
    tree.handle_pointer_event(&mut state, pointer(10.0, 10.0), PointerEventKind::Up);

    assert_eq!(*observed.borrow(), vec![(10, 20)]);
}

#[test]
fn hover_leave_and_enter_coalesce_into_one_flush() {
    let (a, b, observed, _eff) = observe_pair();
    let first = View::new()
        .key("first")
        .style(sized(100.0, 50.0))
        .on_mouse_leave({
            let a = a.clone();
            move |_| {
                a.set(1);
                EventResult::Propagate
            }
        });
    let second = View::new()
        .key("second")
        .style(sized(100.0, 50.0))
        .on_mouse_enter({
            let b = b.clone();
            move |_| {
                b.set(1);
                EventResult::Propagate
            }
        });
    let mut tree = tree_of(vec![first, second]);
    let mut state = InteractionContext::new();

    // Seat hover on the first view, then cross into the second in one move.
    tree.handle_pointer_event(&mut state, pointer(20.0, 20.0), PointerEventKind::Move);
    observed.borrow_mut().clear();

    tree.handle_pointer_event(&mut state, pointer(120.0, 20.0), PointerEventKind::Move);

    assert_eq!(*observed.borrow(), vec![(1, 1)]);
}

#[test]
fn tab_blur_and_focus_coalesce_into_one_flush() {
    let (a, b, observed, _eff) = observe_pair();
    let first = View::new()
        .key("first")
        .focusable(true)
        .style(sized(100.0, 50.0))
        .on_blur({
            let a = a.clone();
            move || {
                a.set(1);
                EventResult::Consume
            }
        });
    let second = View::new()
        .key("second")
        .focusable(true)
        .style(sized(100.0, 50.0))
        .on_focus({
            let b = b.clone();
            move || {
                b.set(1);
                EventResult::Consume
            }
        });
    let mut tree = tree_of(vec![first, second]);
    let mut state = InteractionContext::new();
    state.set_focused(Some("first"));

    tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));

    assert_eq!(*observed.borrow(), vec![(1, 1)]);
}

#[test]
fn key_scroll_magnify_ime_and_direct_dispatch_each_batch() {
    // Key event
    let (a, b, observed, _eff) = observe_pair();
    let view = View::new()
        .key("target")
        .focusable(true)
        .style(sized(200.0, 200.0))
        .on_key_down({
            let a = a.clone();
            let b = b.clone();
            move |_| {
                a.set(1);
                b.set(2);
                EventResult::Consume
            }
        })
        .on_scroll({
            let a = a.clone();
            let b = b.clone();
            move |_| {
                a.set(3);
                b.set(4);
                EventResult::Consume
            }
        })
        .on_magnify({
            let a = a.clone();
            let b = b.clone();
            move |_| {
                a.set(5);
                b.set(6);
                EventResult::Consume
            }
        })
        .on_ime({
            let a = a.clone();
            let b = b.clone();
            move |_| {
                a.set(7);
                b.set(8);
                EventResult::Consume
            }
        })
        .on_click({
            let a = a.clone();
            let b = b.clone();
            move || {
                a.set(9);
                b.set(10);
            }
        });
    let view_id = view.id();
    let mut tree = tree_of(vec![view]);
    let mut state = InteractionContext::new();
    state.set_focused(Some("target"));

    tree.handle_key_event(&mut state, KeyEvent::down(Key::A, Modifiers::default()));
    tree.handle_scroll_event(
        &mut state,
        ScrollEvent {
            x: 10.0,
            y: 10.0,
            delta_x: 0.0,
            delta_y: 12.0,
            precise: false,
            phase: ScrollPhase::Unknown,
            momentum: false,
            modifiers: Modifiers::default(),
        },
    );
    tree.handle_magnify_event(
        &mut state,
        MagnifyEvent {
            x: 10.0,
            y: 10.0,
            delta: 0.1,
            phase: GesturePhase::Changed,
            modifiers: Modifiers::default(),
        },
    );
    tree.handle_ime_event(&state, ImeEvent::Commit("hi".to_string()));
    tree.dispatch_click(view_id);
    tree.dispatch_key(view_id, Key::Up);

    assert_eq!(
        *observed.borrow(),
        vec![(1, 2), (3, 4), (5, 6), (7, 8), (9, 10), (1, 2)]
    );
}

#[test]
fn touch_started_coalesces_synthetic_move_and_press() {
    let (a, b, observed, _eff) = observe_pair();
    let tile = View::new()
        .key("tile")
        .style(sized(100.0, 50.0))
        .on_mouse_enter({
            let a = a.clone();
            move |_| {
                a.set(1);
                EventResult::Propagate
            }
        })
        .on_pointer_down({
            let b = b.clone();
            move |_| {
                b.set(2);
                EventResult::Consume
            }
        });
    let mut tree = tree_of(vec![tile]);
    let mut state = InteractionContext::new();

    tree.handle_touch(&mut state, 1, winit::event::TouchPhase::Started, 20.0, 20.0);

    assert_eq!(*observed.borrow(), vec![(1, 2)]);
}

#[test]
fn computed_reads_stay_up_to_date_inside_batched_handler() {
    let (a, b, observed, _eff) = observe_pair();
    let doubled = Computed::new({
        let a = a.clone();
        move || a.get() * 2
    });
    let btn = View::new().key("btn").style(sized(100.0, 50.0)).on_click({
        let a = a.clone();
        let b = b.clone();
        let doubled = doubled.clone();
        move || {
            a.set(7);
            // Push-pull Computed resolves eagerly on read even inside the open batch.
            b.set(doubled.get());
        }
    });
    let view_id = btn.id();
    let mut tree = tree_of(vec![btn]);

    tree.dispatch_click(view_id);

    assert_eq!(*observed.borrow(), vec![(7, 14)]);
}

#[test]
fn accessibility_actions_batch_signal_writes() {
    let (a, b, observed, _eff) = observe_pair();
    let field = View::new().key("field").style(sized(100.0, 50.0)).on_ime({
        let a = a.clone();
        let b = b.clone();
        move |_| {
            a.set(3);
            b.set(4);
            EventResult::Consume
        }
    });
    let id = field.id();
    let mut tree = tree_of(vec![field]);
    let mut state = InteractionContext::new();

    assert!(tree.perform_accessibility_action(
        &mut state,
        AccessibilityAction::SetValue {
            view: id,
            value: "hello".to_string(),
        },
    ));

    assert_eq!(*observed.borrow(), vec![(3, 4)]);
}

#[test]
fn timer_tick_batches_callbacks_and_removes_fired_timers_before_flush() {
    let (a, b, observed, _eff) = observe_pair();
    let mut state = InteractionContext::new();
    let handle = state.timer_handle();

    handle.schedule("first", Duration::from_millis(50), {
        let a = a.clone();
        move || a.set(1)
    });
    handle.schedule("second", Duration::from_millis(50), {
        let b = b.clone();
        move || b.set(2)
    });

    state.tick_timers(0.1);

    assert_eq!(*observed.borrow(), vec![(1, 2)]);
    assert!(!state.has_timer("first"));
    assert!(!state.has_timer("second"));
}

#[test]
fn animation_callback_and_event_signal_flush_together() {
    let a = Signal::new(0);
    let anim_sig = animation_signal();
    let observed = Rc::new(RefCell::new(Vec::new()));
    let _eff = Effect::new({
        let a = a.clone();
        let anim_sig = anim_sig.clone();
        let observed = Rc::clone(&observed);
        move || {
            observed.borrow_mut().push((a.get(), anim_sig.get()));
        }
    });
    observed.borrow_mut().clear();

    let callbacks = AnimationCallbacks::new()
        .on_complete({
            let a = a.clone();
            move || a.set(42)
        })
        .with_signal(anim_sig);
    callbacks.emit_completed();

    assert_eq!(*observed.borrow(), vec![(42, AnimationEvent::Completed)]);
}

#[test]
fn panicking_handler_does_not_flush_partial_writes_or_poison_later_events() {
    let (a, b, observed, _eff) = observe_pair();
    let bad = View::new().key("bad").style(sized(100.0, 50.0)).on_click({
        let a = a.clone();
        move || {
            a.set(1);
            panic!("intentional handler panic");
        }
    });
    let good = View::new().key("good").style(sized(100.0, 50.0)).on_click({
        let b = b.clone();
        move || {
            b.set(2);
        }
    });
    let bad_id = bad.id();
    let good_id = good.id();
    let mut tree = tree_of(vec![bad, good]);

    let result = catch_unwind(AssertUnwindSafe(|| {
        tree.dispatch_click(bad_id);
    }));
    assert!(result.is_err());
    assert!(
        observed.borrow().is_empty(),
        "effects must not run against a panicking handler's partial writes"
    );

    // The batch depth must be restored so the next event flushes cleanly.
    tree.dispatch_click(good_id);
    assert_eq!(*observed.borrow(), vec![(1, 2)]);
}
