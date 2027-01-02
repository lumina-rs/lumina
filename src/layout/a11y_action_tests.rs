//! Performing actions an assistive technology requested: activation bubbles
//! like a keyboard click, focus lands only where it may, and a new value
//! reaches an editable view as a platform text edit.

use std::cell::RefCell;
use std::rc::Rc;

use crate::a11y::{AccessibilityAction, Role};
use crate::api::events::EventResult;
use crate::api::{ImeEvent, Style, View};
use crate::layout::{InteractionContext, ViewTree};

fn laid_out(root: View) -> ViewTree {
    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(root);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    tree
}

#[test]
fn activation_clicks_the_view_and_bubbles_from_it() {
    let clicks = Rc::new(RefCell::new(0));
    let row = View::new()
        .key("row")
        .on_click({
            let clicks = clicks.clone();
            move || *clicks.borrow_mut() += 1
        })
        .child(View::new().key("label").role(Role::Button));
    let mut tree = laid_out(row);
    let mut state = InteractionContext::new();

    for key in ["row", "label"] {
        let view = tree.find_view_by_key(key).expect("view");
        assert!(tree.perform_accessibility_action(&mut state, AccessibilityAction::Click(view)));
    }

    assert_eq!(*clicks.borrow(), 2);
}

#[test]
fn focus_lands_only_on_a_view_that_takes_it_and_shows_the_ring() {
    let pane = View::new()
        .key("pane")
        .focusable(true)
        .child(View::new().key("caption"));
    let mut tree = laid_out(pane);
    let mut state = InteractionContext::new();

    let caption = tree.find_view_by_key("caption").expect("caption");
    assert!(!tree.perform_accessibility_action(&mut state, AccessibilityAction::Focus(caption)));
    assert_eq!(state.focused(), None);

    let pane = tree.find_view_by_key("pane").expect("pane");
    assert!(tree.perform_accessibility_action(&mut state, AccessibilityAction::Focus(pane)));
    assert_eq!(state.focused(), Some("pane"));
    assert!(
        state.is_focus_visible(),
        "focus from assistive technology is keyboard focus"
    );
}

#[test]
fn a_new_value_replaces_an_editable_views_text() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let field = View::new()
        .key("name")
        .accessibility(
            crate::a11y::AccessibilityAttrs::new()
                .role(Role::TextField)
                .editable(true)
                .value("Grace"),
        )
        .on_ime({
            let seen = seen.clone();
            move |event| {
                seen.borrow_mut().push(event.clone());
                EventResult::Consume
            }
        });
    let mut tree = laid_out(field);
    let mut state = InteractionContext::new();
    let name = tree.find_view_by_key("name").expect("name");

    let set = AccessibilityAction::SetValue {
        view: name,
        value: "Ada".into(),
    };
    assert!(tree.perform_accessibility_action(&mut state, set));

    assert_eq!(
        *seen.borrow(),
        [ImeEvent::ReplaceRange {
            range: (0, "Grace".len()),
            text: "Ada".into()
        }]
    );
}

/// A view with no IME handler has no channel a new value could arrive on, so
/// it is not editable and a screen reader is never offered SetValue for it.
#[test]
fn a_new_value_for_a_view_that_takes_none_does_nothing() {
    let label = View::new().key("label").on_click(|| {});
    let mut tree = laid_out(label);
    let mut state = InteractionContext::new();
    let view = tree.find_view_by_key("label").expect("label");
    assert!(!tree.view_at(view).expect("view").a11y().editable);

    let set = AccessibilityAction::SetValue {
        view,
        value: "x".into(),
    };
    assert!(!tree.perform_accessibility_action(&mut state, set));
}

/// A field that declares itself not editable keeps its handler for the
/// platform's own edits but refuses a value from assistive technology: what
/// the tree publishes is what governs.
#[test]
fn a_field_that_publishes_itself_uneditable_refuses_a_new_value() {
    let seen = Rc::new(RefCell::new(0));
    let field = View::new()
        .key("name")
        .on_ime({
            let seen = seen.clone();
            move |_| {
                *seen.borrow_mut() += 1;
                EventResult::Consume
            }
        })
        .accessibility(
            crate::a11y::AccessibilityAttrs::new()
                .role(Role::TextField)
                .editable(false),
        );
    let mut tree = laid_out(field);
    let mut state = InteractionContext::new();
    let view = tree.find_view_by_key("name").expect("name");

    let set = AccessibilityAction::SetValue {
        view,
        value: "x".into(),
    };
    assert!(!tree.perform_accessibility_action(&mut state, set));
    assert_eq!(*seen.borrow(), 0);
}

#[test]
fn set_text_selection_reaches_an_editable_view_and_respects_editability() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let field = View::new()
        .key("bio")
        .accessibility(
            crate::a11y::AccessibilityAttrs::new()
                .role(Role::TextField)
                .editable(true)
                .value("hello world"),
        )
        .on_ime({
            let seen = seen.clone();
            move |event| {
                seen.borrow_mut().push(event.clone());
                EventResult::Consume
            }
        });
    let readonly = View::new()
        .key("readonly")
        .on_ime({
            let seen = seen.clone();
            move |event| {
                seen.borrow_mut().push(event.clone());
                EventResult::Consume
            }
        })
        .accessibility(
            crate::a11y::AccessibilityAttrs::new()
                .role(Role::TextField)
                .editable(false),
        );
    let mut tree = laid_out(View::new().child(field).child(readonly));
    let mut state = InteractionContext::new();

    let bio = tree.find_view_by_key("bio").expect("bio");
    assert!(tree.perform_accessibility_action(
        &mut state,
        AccessibilityAction::SetTextSelection {
            view: bio,
            anchor: 5,
            focus: 1,
        },
    ));
    assert_eq!(
        *seen.borrow(),
        [ImeEvent::SetSelection {
            anchor: 5,
            focus: 1,
        }]
    );

    let readonly = tree.find_view_by_key("readonly").expect("readonly");
    assert!(!tree.perform_accessibility_action(
        &mut state,
        AccessibilityAction::SetTextSelection {
            view: readonly,
            anchor: 0,
            focus: 0,
        },
    ));
    assert_eq!(seen.borrow().len(), 1);
}

/// A main tree with a `save` button, under an overlay layer `key` holding its
/// own button of the same key — keys are scoped to their tree, so a layer can
/// repeat one.
fn with_overlay(clicks: &Rc<RefCell<Vec<&'static str>>>, traps_focus: bool) -> ViewTree {
    let button = |name: &'static str| {
        let clicks = clicks.clone();
        View::new()
            .key("save")
            .role(Role::Button)
            .style(Style::new().width(80.0).height(30.0))
            .on_click(move || clicks.borrow_mut().push(name))
    };
    let mut tree = laid_out(button("main"));
    let mut layer =
        ViewTree::new(View::new().key("sheet").child(button("dialog"))).expect("layer tree");
    layer.set_transform(crate::layout::RenderTransform::with_offset(100.0, 50.0));
    let focus = if traps_focus {
        crate::layout::OverlayFocus::Trapped
    } else {
        crate::layout::OverlayFocus::Unreachable
    };
    tree.set_overlay(crate::layout::OverlayLayer::new("dialog", layer).focus(focus));
    tree.compute_layout(400.0, 300.0).expect("layout");
    tree
}

fn overlay_view(tree: &ViewTree, layer: &str, key: &str) -> crate::api::ViewId {
    tree.overlay(layer)
        .and_then(|layer| layer.tree.find_view_by_key(key))
        .expect("overlay view")
}

#[test]
fn activation_reaches_a_view_inside_an_overlay() {
    let clicks = Rc::new(RefCell::new(Vec::new()));
    let mut tree = with_overlay(&clicks, false);
    let mut state = InteractionContext::new();

    let save = overlay_view(&tree, "dialog", "save");
    assert!(tree.perform_accessibility_action(&mut state, AccessibilityAction::Click(save)));

    assert_eq!(*clicks.borrow(), ["dialog"]);
}

#[test]
fn focus_moves_into_an_overlay_and_is_found_there() {
    let clicks = Rc::new(RefCell::new(Vec::new()));
    let mut tree = with_overlay(&clicks, true);
    let mut state = InteractionContext::new();

    let save = overlay_view(&tree, "dialog", "save");
    assert!(tree.perform_accessibility_action(&mut state, AccessibilityAction::Focus(save)));

    assert_eq!(state.focused(), Some("save"));
    assert_eq!(
        tree.accessibility_focus(&state),
        Some(save),
        "the focused key names the overlay's view, not the main tree's"
    );
}

/// A focus-trapping layer takes every key, so nothing beneath it is reachable
/// by keyboard; a screen reader acting there would reach what the user
/// cannot.
#[test]
fn nothing_beneath_a_focus_trap_can_be_acted_on() {
    let clicks = Rc::new(RefCell::new(Vec::new()));
    let mut tree = with_overlay(&clicks, true);
    let mut state = InteractionContext::new();
    let main_save = tree.find_view_by_key("save").expect("main save");

    assert!(!tree.perform_accessibility_action(&mut state, AccessibilityAction::Click(main_save)));
    assert!(!tree.perform_accessibility_action(&mut state, AccessibilityAction::Focus(main_save)));

    assert!(clicks.borrow().is_empty());
    assert_eq!(state.focused(), None);
}

#[test]
fn without_a_focus_trap_the_main_tree_stays_reachable() {
    let clicks = Rc::new(RefCell::new(Vec::new()));
    let mut tree = with_overlay(&clicks, false);
    let mut state = InteractionContext::new();
    let main_save = tree.find_view_by_key("save").expect("main save");

    assert!(tree.perform_accessibility_action(&mut state, AccessibilityAction::Click(main_save)));
    assert_eq!(*clicks.borrow(), ["main"]);

    state.set_focused(Some(std::borrow::Cow::Borrowed("save")));
    assert_eq!(
        tree.accessibility_focus(&state),
        Some(main_save),
        "keys go to the main tree, so its view is the one focused"
    );
}

/// Focus a press gave a view in a layer that does not trap it is still that
/// view's, when the tree keys go to holds no such key.
#[test]
fn focus_in_a_layer_without_a_trap_is_found_there() {
    let clicks = Rc::new(RefCell::new(Vec::new()));
    let tree = with_overlay(&clicks, false);
    let mut state = InteractionContext::new();

    state.set_focused(Some(std::borrow::Cow::Borrowed("sheet")));

    assert_eq!(
        tree.accessibility_focus(&state),
        Some(overlay_view(&tree, "dialog", "sheet"))
    );
}

// =============================================================================
// Stepping a value, and revealing a view
// =============================================================================

/// Increment and Decrement ride the keys that already move a value control:
/// a screen reader's step is the arrow key a keyboard user presses, so any
/// control that answers the keyboard answers assistive technology too.
#[test]
fn stepping_sends_the_arrow_key_the_control_already_answers() {
    use crate::api::shortcuts::Key;

    let seen = Rc::new(RefCell::new(Vec::new()));
    let slider = View::new()
        .key("volume")
        .role(Role::Slider)
        .a11y_number(50.0, 0.0..=100.0)
        .focusable(true)
        .on_key_down({
            let seen = seen.clone();
            move |event| {
                let crate::api::KeyEvent::Down { key, .. } = event else {
                    return EventResult::Propagate;
                };
                // A horizontal control: the vertical arrows are not its.
                if !matches!(key, Key::Left | Key::Right) {
                    return EventResult::Propagate;
                }
                seen.borrow_mut().push(*key);
                EventResult::Consume
            }
        });
    let mut tree = laid_out(slider);
    let mut state = InteractionContext::new();
    let view = tree.find_view_by_key("volume").expect("slider");

    assert!(tree.perform_accessibility_action(&mut state, AccessibilityAction::Increment(view)));
    assert!(tree.perform_accessibility_action(&mut state, AccessibilityAction::Decrement(view)));

    assert_eq!(*seen.borrow(), [Key::Right, Key::Left]);
}

/// A vertical control declines the horizontal arrow, so the step falls
/// through to the one it does answer.
#[test]
fn stepping_falls_through_to_the_axis_the_control_answers() {
    use crate::api::shortcuts::Key;

    let seen = Rc::new(RefCell::new(Vec::new()));
    let fader = View::new()
        .key("fader")
        .role(Role::Slider)
        .a11y_number(0.5, 0.0..=1.0)
        .on_key_down({
            let seen = seen.clone();
            move |event| {
                let crate::api::KeyEvent::Down { key, .. } = event else {
                    return EventResult::Propagate;
                };
                if !matches!(key, Key::Up | Key::Down) {
                    return EventResult::Propagate;
                }
                seen.borrow_mut().push(*key);
                EventResult::Consume
            }
        });
    let mut tree = laid_out(fader);
    let mut state = InteractionContext::new();
    let view = tree.find_view_by_key("fader").expect("fader");

    assert!(tree.perform_accessibility_action(&mut state, AccessibilityAction::Increment(view)));
    assert!(tree.perform_accessibility_action(&mut state, AccessibilityAction::Decrement(view)));

    assert_eq!(*seen.borrow(), [Key::Up, Key::Down]);
}

#[test]
fn a_control_that_answers_no_arrow_key_does_not_step() {
    let label = View::new().key("caption").role(Role::Slider);
    let mut tree = laid_out(label);
    let mut state = InteractionContext::new();
    let view = tree.find_view_by_key("caption").expect("caption");

    assert!(!tree.perform_accessibility_action(&mut state, AccessibilityAction::Increment(view)));
}

/// Reveal is a request, not an action the tree can carry out: scroll position
/// belongs to whoever drives it (an app's signals, a runner's registry), so
/// the tree records what was asked and the frame loop performs it.
#[test]
fn reveal_records_a_request_for_the_frame_loop() {
    let field = View::new().key("street").role(Role::TextField);
    let mut tree = laid_out(field);
    let mut state = InteractionContext::new();
    let view = tree.find_view_by_key("street").expect("field");

    assert_eq!(tree.take_reveal_request(), None, "nothing asked for yet");
    assert!(tree.perform_accessibility_action(&mut state, AccessibilityAction::Reveal(view)));
    assert_eq!(tree.take_reveal_request().as_deref(), Some("street"));
    assert_eq!(tree.take_reveal_request(), None, "drained once");
}

#[test]
fn activating_an_editable_field_focuses_it_and_summons_ime() {
    let field = View::new()
        .key("email")
        .focusable(true)
        .on_ime(|_| EventResult::Consume)
        .accessibility(
            crate::a11y::AccessibilityAttrs::new()
                .role(Role::TextField)
                .editable(true)
                .value("ada@example.com"),
        );
    let readonly = View::new().key("readonly").focusable(true).accessibility(
        crate::a11y::AccessibilityAttrs::new()
            .role(Role::TextField)
            .editable(false)
            .value("locked"),
    );
    let mut tree = laid_out(View::new().child(field).child(readonly));
    let mut state = InteractionContext::new();

    let readonly_id = tree.find_view_by_key("readonly").expect("readonly");
    assert!(
        !tree.perform_accessibility_action(&mut state, AccessibilityAction::Click(readonly_id))
    );
    assert_eq!(state.focused(), None);
    assert!(!state.take_ime_summon());

    let email_id = tree.find_view_by_key("email").expect("email");
    assert!(tree.perform_accessibility_action(&mut state, AccessibilityAction::Click(email_id)));
    assert_eq!(state.focused(), Some("email"));
    assert!(state.is_focus_visible());
    assert!(state.take_ime_summon());
}

#[test]
fn scroll_action_dispatches_to_scroll_container() {
    let deltas = Rc::new(RefCell::new(Vec::new()));
    let scroller = View::new()
        .key("page")
        .role(Role::ScrollView)
        .style(Style::new().width(320.0).height(240.0))
        .on_scroll({
            let deltas = deltas.clone();
            move |event| {
                deltas.borrow_mut().push((event.delta_x, event.delta_y));
                EventResult::Consume
            }
        });
    let mut tree = laid_out(scroller);
    let mut state = InteractionContext::new();
    let page_id = tree.find_view_by_key("page").expect("page");

    assert!(tree.perform_accessibility_action(
        &mut state,
        AccessibilityAction::Scroll {
            view: page_id,
            delta_x: 0.0,
            delta_y: -192.0,
        },
    ));
    assert_eq!(*deltas.borrow(), vec![(0.0, -192.0)]);
}
