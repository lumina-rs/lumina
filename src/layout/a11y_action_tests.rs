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

#[test]
fn a_new_value_for_a_view_that_is_not_editable_does_nothing() {
    let label = View::new().key("label").on_ime(|_| EventResult::Consume);
    let mut tree = laid_out(label);
    let mut state = InteractionContext::new();
    let view = tree.find_view_by_key("label").expect("label");

    let set = AccessibilityAction::SetValue {
        view,
        value: "x".into(),
    };
    assert!(!tree.perform_accessibility_action(&mut state, set));
}
