//! How the keyboard reaches an overlay layer: [`OverlayFocus`], through the
//! keys a keyboard sends.

use std::cell::RefCell;
use std::rc::Rc;

use super::{OverlayFocus, OverlayLayer};
use crate::api::events::{EventResult, KeyEvent, Modifiers};
use crate::api::shortcuts::Key;
use crate::api::{Style, View};
use crate::layout::{InteractionContext, ViewTree};

/// A view Tab can land on, keyed `key`.
fn stop(key: &'static str) -> View {
    View::new().key(key).on_click(|| {})
}

/// A laid-out tree of `views` in a column.
fn tree_of(views: Vec<View>) -> ViewTree {
    let root = View::new()
        .style(Style::new().width(400.0).height(300.0).column())
        .children(views);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    tree
}

/// A layer keyed `key` holding `views`.
fn layer(key: &str, focus: OverlayFocus, views: Vec<View>) -> OverlayLayer {
    OverlayLayer::new(key, tree_of(views)).focus(focus)
}

fn press(tree: &mut ViewTree, state: &mut InteractionContext, key: Key, modifiers: Modifiers) {
    tree.handle_key_event(state, KeyEvent::down(key, modifiers));
}

/// Presses Tab and returns the key of the view it lands on.
fn tab(tree: &mut ViewTree, state: &mut InteractionContext) -> String {
    press(tree, state, Key::Tab, Modifiers::default());
    state.focused().expect("Tab focuses a view").to_owned()
}

/// The views `presses` Tabs land on from nothing focused, in order.
fn lap(tree: &mut ViewTree, presses: usize) -> Vec<String> {
    let mut state = InteractionContext::new();
    (0..presses).map(|_| tab(tree, &mut state)).collect()
}

/// A layer in the Tab order is entered where the view that registered it
/// sits: after the stops before that view and ahead of the ones after it.
#[test]
fn tab_enters_a_layer_where_its_view_registered_it() {
    let mut tree = tree_of(vec![
        stop("before"),
        View::new().key("popover"),
        stop("after"),
    ]);
    tree.set_overlay(layer(
        "popover",
        OverlayFocus::InTabOrder,
        vec![stop("first field"), stop("second field")],
    ));

    assert_eq!(
        lap(&mut tree, 5),
        ["before", "first field", "second field", "after", "before"]
    );
}

/// The view that registered a layer may be a stop itself: its layer follows
/// it.
#[test]
fn a_layer_follows_the_stop_that_registered_it() {
    let mut tree = tree_of(vec![stop("trigger"), stop("after")]);
    tree.set_overlay(layer(
        "trigger",
        OverlayFocus::InTabOrder,
        vec![stop("in the layer")],
    ));

    assert_eq!(
        lap(&mut tree, 4),
        ["trigger", "in the layer", "after", "trigger"]
    );
}

/// A layer no view registered comes after every stop of the tree, and
/// Shift+Tab from the first stop steps back into it.
#[test]
fn a_layer_no_view_registered_comes_last() {
    let mut tree = tree_of(vec![stop("first"), stop("second")]);
    tree.set_overlay(layer(
        "toasts",
        OverlayFocus::InTabOrder,
        vec![stop("undo"), stop("dismiss")],
    ));

    assert_eq!(
        lap(&mut tree, 5),
        ["first", "second", "undo", "dismiss", "first"]
    );

    let mut state = InteractionContext::new();
    assert_eq!(tab(&mut tree, &mut state), "first");
    press(&mut tree, &mut state, Key::Tab, Modifiers::shift());
    assert_eq!(state.focused(), Some("dismiss"));
}

/// A positive tab index still comes ahead of everything, a layer's stops
/// included.
#[test]
fn positive_tab_indexes_come_before_a_layer() {
    let mut tree = tree_of(vec![
        stop("unset"),
        View::new().key("popover"),
        stop("one").tab_index(1),
    ]);
    tree.set_overlay(layer(
        "popover",
        OverlayFocus::InTabOrder,
        vec![stop("in the layer")],
    ));

    assert_eq!(lap(&mut tree, 4), ["one", "unset", "in the layer", "one"]);
}

/// Tab never enters a layer out of the keyboard's reach, nor one that is
/// closing.
#[test]
fn tab_passes_over_an_unreachable_or_closing_layer() {
    let mut tree = tree_of(vec![stop("first"), stop("second")]);
    tree.set_overlay(layer(
        "tooltip",
        OverlayFocus::Unreachable,
        vec![stop("in the tooltip")],
    ));
    tree.set_overlay(layer(
        "toasts",
        OverlayFocus::InTabOrder,
        vec![stop("undo")],
    ));
    assert_eq!(lap(&mut tree, 4), ["first", "second", "undo", "first"]);

    assert!(tree.close_overlay("toasts"));
    assert_eq!(lap(&mut tree, 3), ["first", "second", "first"]);
}

/// A layer that traps focus takes every key: Tab stays within it and
/// reaches neither the tree beneath nor a layer in the Tab order above it.
#[test]
fn a_trapped_layer_keeps_tab_from_a_layer_above_it() {
    let mut tree = tree_of(vec![stop("page")]);
    tree.set_overlay(layer(
        "modal",
        OverlayFocus::Trapped,
        vec![stop("ok"), stop("cancel")],
    ));
    tree.set_overlay(layer("toasts", OverlayFocus::InTabOrder, vec![stop("undo")]).z_index(10));

    assert_eq!(lap(&mut tree, 3), ["ok", "cancel", "ok"]);
}

/// A layer within a layer in the Tab order joins through it.
#[test]
fn a_layer_within_a_layer_is_reached_through_it() {
    let mut popover = tree_of(vec![stop("field"), View::new().key("nested")]);
    popover.set_overlay(layer(
        "nested",
        OverlayFocus::InTabOrder,
        vec![stop("in the nested layer")],
    ));
    let mut tree = tree_of(vec![stop("page")]);
    tree.set_overlay(OverlayLayer::new("popover", popover).focus(OverlayFocus::InTabOrder));

    assert_eq!(
        lap(&mut tree, 4),
        ["page", "field", "in the nested layer", "page"]
    );
}

/// A key reaches the focused view in a layer and bubbles through its
/// ancestors there, as it does in the tree.
#[test]
fn a_key_reaches_the_focused_view_in_a_layer() {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let hears = |who: &'static str, result: EventResult| {
        let heard = heard.clone();
        move |_: &KeyEvent| {
            heard.borrow_mut().push(who);
            result
        }
    };
    let card = View::new()
        .key("card")
        .on_key_down(hears("card", EventResult::Consume))
        .focusable(false)
        .child(stop("undo").on_key_down(hears("undo", EventResult::Propagate)));
    let mut tree = tree_of(vec![stop("page")]);
    tree.set_overlay(layer("toasts", OverlayFocus::InTabOrder, vec![card]));
    let mut state = InteractionContext::new();
    tab(&mut tree, &mut state);
    assert_eq!(tab(&mut tree, &mut state), "undo");

    let consumed = tree.handle_key_event(
        &mut state,
        KeyEvent::down(Key::Escape, Modifiers::default()),
    );

    assert!(consumed, "the card took the key");
    assert_eq!(*heard.borrow(), ["undo", "card"]);
}

/// Space activates the focused view in a layer.
#[test]
fn space_activates_the_focused_view_in_a_layer() {
    let clicks = Rc::new(RefCell::new(0));
    let undo = View::new().key("undo").on_click({
        let clicks = clicks.clone();
        move || *clicks.borrow_mut() += 1
    });
    let mut tree = tree_of(vec![stop("page")]);
    tree.set_overlay(layer("toasts", OverlayFocus::InTabOrder, vec![undo]));
    let mut state = InteractionContext::new();
    tab(&mut tree, &mut state);
    assert_eq!(tab(&mut tree, &mut state), "undo");

    press(&mut tree, &mut state, Key::Space, Modifiers::default());

    assert_eq!(*clicks.borrow(), 1);
}

/// Focus that moves between the tree and a layer blurs the view it leaves
/// and focuses the one it lands on, whichever tree each is in.
#[test]
fn focus_crossing_into_a_layer_blurs_and_focuses() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sees = |what: &'static str| {
        let seen = seen.clone();
        move || {
            seen.borrow_mut().push(what);
            EventResult::Consume
        }
    };
    let page = stop("page")
        .on_focus(sees("page focused"))
        .on_blur(sees("page blurred"));
    let undo = stop("undo")
        .on_focus(sees("undo focused"))
        .on_blur(sees("undo blurred"));
    let mut tree = tree_of(vec![page]);
    tree.set_overlay(layer("toasts", OverlayFocus::InTabOrder, vec![undo]));

    assert_eq!(lap(&mut tree, 3), ["page", "undo", "page"]);

    assert_eq!(
        *seen.borrow(),
        [
            "page focused",
            "page blurred",
            "undo focused",
            "undo blurred",
            "page focused"
        ]
    );
}
