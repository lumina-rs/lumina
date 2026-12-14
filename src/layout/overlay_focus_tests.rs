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

/// Dismissing a trapped overlay via Escape restores focus to the control that
/// held it before the overlay opened, firing blur on the overlay control and
/// focus on the restored control, and immediately releases the Tab trap while
/// the exit animation runs.
#[test]
fn escape_dismiss_restores_focus_and_releases_trap_while_closing() {
    use super::OverlayResolver;

    struct AlwaysDismiss;
    impl OverlayResolver for AlwaysDismiss {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _text_measurer: &mut dyn crate::layout::TextMeasurer,
            _viewport: (f32, f32),
        ) -> Vec<OverlayLayer> {
            Vec::new()
        }

        fn handle_escape(&self, _tree: &ViewTree, _overlay_key: &str) -> bool {
            true
        }
    }

    let seen = Rc::new(RefCell::new(Vec::new()));
    let sees = |what: &'static str| {
        let seen = seen.clone();
        move || {
            seen.borrow_mut().push(what);
            EventResult::Consume
        }
    };

    let trigger = stop("trigger")
        .on_focus(sees("trigger focused"))
        .on_blur(sees("trigger blurred"));
    let after = stop("after");
    let mut tree = tree_of(vec![trigger, after]);
    tree.set_overlay_resolver(Some(Box::new(AlwaysDismiss)));

    let mut state = InteractionContext::new();
    assert_eq!(tab(&mut tree, &mut state), "trigger");
    seen.borrow_mut().clear();

    let modal_ok = stop("ok")
        .on_focus(sees("ok focused"))
        .on_blur(sees("ok blurred"));
    tree.set_overlay(layer("modal", OverlayFocus::Trapped, vec![modal_ok]).blocks_pointer(true));

    // Tab enters the modal and records "trigger" as the return target.
    assert_eq!(tab(&mut tree, &mut state), "ok");
    assert!(state.is_focus_visible());

    // Escape dismisses the modal (is_closing = true, still animating out).
    assert!(tree.handle_key_event(
        &mut state,
        KeyEvent::down(Key::Escape, Modifiers::default()),
    ));
    assert_eq!(
        state.focused(),
        Some("trigger"),
        "focus must return to the trigger immediately on Escape"
    );
    assert!(
        state.is_focus_visible(),
        "keyboard dismissal preserves focus-visible on the restored control"
    );
    assert_eq!(
        *seen.borrow(),
        [
            "trigger blurred",
            "ok focused",
            "ok blurred",
            "trigger focused"
        ]
    );

    // While the modal is still closing, Tab navigates the main tree instead of
    // re-entering the closing trap.
    assert_eq!(tab(&mut tree, &mut state), "after");
}

/// Closing an overlay by clearing its visibility (via `layout_frame`) restores
/// focus immediately when the overlay begins closing, and falls back to the
/// overlay's focusable anchor view when nothing was focused before open.
#[test]
fn layout_frame_overlay_close_restores_anchor_and_pre_open_focus() {
    use super::OverlayResolver;
    use std::cell::Cell;

    struct TogglePopover {
        open: Rc<Cell<bool>>,
    }
    impl OverlayResolver for TogglePopover {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _text_measurer: &mut dyn crate::layout::TextMeasurer,
            _viewport: (f32, f32),
        ) -> Vec<OverlayLayer> {
            if !self.open.get() {
                return Vec::new();
            }
            vec![
                layer(
                    "guide-trigger",
                    OverlayFocus::Trapped,
                    vec![stop("guide-close"), stop("guide-next")],
                )
                .blocks_pointer(true),
            ]
        }
    }

    struct DummyMeasurer;
    impl crate::layout::TextMeasurer for DummyMeasurer {
        fn measure_text(
            &mut self,
            _text: &str,
            _font_size: f32,
            line_height: f32,
            _max_width: Option<f32>,
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            (40.0, line_height)
        }
    }

    let open = Rc::new(Cell::new(true));
    let mut tree = tree_of(vec![stop("before"), stop("guide-trigger"), stop("after")]);
    tree.set_overlay_resolver(Some(Box::new(TogglePopover { open: open.clone() })));

    let mut state = InteractionContext::new();
    // Opened with nothing focused (e.g. F1 shortcut): anchor "guide-trigger"
    // becomes the fallback return target.
    state
        .layout_frame(&mut tree, 400.0, 300.0, 0.0, &mut DummyMeasurer)
        .expect("layout open");
    assert_eq!(tab(&mut tree, &mut state), "guide-close");

    // Close programmatically (like clicking Done/Close): layout marks the
    // layer closing and immediately restores focus to the trigger.
    open.set(false);
    state
        .layout_frame(&mut tree, 400.0, 300.0, 0.0, &mut DummyMeasurer)
        .expect("layout close");
    assert_eq!(state.focused(), Some("guide-trigger"));
}

/// Nested overlays unwind focus one level at a time, and closing parent and
/// child together unwinds all the way to the first still-live return target.
#[test]
fn nested_overlays_unwind_focus_to_parent_and_then_main_tree() {
    let mut tree = tree_of(vec![stop("open-prefs")]);
    let mut state = InteractionContext::new();
    assert_eq!(tab(&mut tree, &mut state), "open-prefs");

    // Open modal while "open-prefs" has focus.
    tree.set_overlay(layer(
        "prefs-modal",
        OverlayFocus::Trapped,
        vec![stop("theme-select")],
    ));
    assert_eq!(tab(&mut tree, &mut state), "theme-select");

    // Open child dropdown while "theme-select" inside the modal has focus.
    tree.set_overlay(
        layer("prefs-dropdown", OverlayFocus::Trapped, vec![stop("dark")]).parent("prefs-modal"),
    );
    assert_eq!(tab(&mut tree, &mut state), "dark");

    // Closing the dropdown restores focus to "theme-select" inside the modal.
    tree.close_overlay("prefs-dropdown");
    tree.reconcile_overlay_focus(&mut state);
    assert_eq!(state.focused(), Some("theme-select"));

    // Re-open child dropdown, focus inside it, then close parent + child
    // together: focus unwinds past the closing modal back to "open-prefs".
    tree.remove_overlay("prefs-dropdown");
    tree.set_overlay(
        layer("prefs-dropdown", OverlayFocus::Trapped, vec![stop("dark")]).parent("prefs-modal"),
    );
    assert_eq!(tab(&mut tree, &mut state), "dark");

    tree.close_overlay("prefs-dropdown");
    tree.close_overlay("prefs-modal");
    tree.reconcile_overlay_focus(&mut state);
    assert_eq!(state.focused(), Some("open-prefs"));
}

/// When an overlay closes and a replacement overlay opens on the same frame,
/// the replacement captures the restored target rather than the dead interior
/// control from the closing overlay.
#[test]
fn replacing_overlay_captures_restored_focus_not_departing_control() {
    let mut tree = tree_of(vec![stop("guide-trigger")]);
    let mut state = InteractionContext::new();
    assert_eq!(tab(&mut tree, &mut state), "guide-trigger");

    tree.set_overlay(layer(
        "guide",
        OverlayFocus::Trapped,
        vec![stop("shortcuts-btn")],
    ));
    assert_eq!(tab(&mut tree, &mut state), "shortcuts-btn");

    // Close "guide" and open "shortcuts-modal" in the same step.
    tree.close_overlay("guide");
    tree.set_overlay(layer(
        "shortcuts-modal",
        OverlayFocus::Trapped,
        vec![stop("modal-close")],
    ));
    tree.reconcile_overlay_focus(&mut state);
    assert_eq!(state.focused(), Some("guide-trigger"));

    assert_eq!(tab(&mut tree, &mut state), "modal-close");

    // Closing "shortcuts-modal" returns focus cleanly to "guide-trigger".
    tree.close_overlay("shortcuts-modal");
    tree.reconcile_overlay_focus(&mut state);
    assert_eq!(state.focused(), Some("guide-trigger"));
}

/// If the control that opened an overlay was removed before the overlay
/// closes, focus clears cleanly instead of stranding on a dead key.
#[test]
fn overlay_close_clears_focus_when_return_target_is_gone() {
    let mut tree = tree_of(vec![stop("item-delete"), stop("other")]);
    let mut state = InteractionContext::new();
    assert_eq!(tab(&mut tree, &mut state), "item-delete");

    tree.set_overlay(layer(
        "confirm-delete",
        OverlayFocus::Trapped,
        vec![stop("confirm")],
    ));
    assert_eq!(tab(&mut tree, &mut state), "confirm");

    // Item is deleted and modal closes.
    tree.set_root(
        View::new()
            .style(Style::new().width(400.0).height(300.0).column())
            .children(vec![stop("other")]),
    )
    .expect("rebuild");
    tree.close_overlay("confirm-delete");
    tree.reconcile_overlay_focus(&mut state);

    assert_eq!(state.focused(), None);
}

/// Dismissing a blocking overlay via outside backdrop click restores focus
/// without turning keyboard focus-visible on.
#[test]
fn backdrop_click_dismiss_restores_focus_without_focus_visible() {
    use super::OverlayResolver;
    use crate::api::events::{PointerEvent, PointerEventKind};

    struct BackdropDismiss;
    impl OverlayResolver for BackdropDismiss {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _text_measurer: &mut dyn crate::layout::TextMeasurer,
            _viewport: (f32, f32),
        ) -> Vec<OverlayLayer> {
            Vec::new()
        }

        fn handle_backdrop_click(&self, _tree: &ViewTree, _overlay_key: &str) -> bool {
            true
        }
    }

    let mut tree = tree_of(vec![stop("trigger")]);
    tree.set_overlay_resolver(Some(Box::new(BackdropDismiss)));
    let mut state = InteractionContext::new();
    assert_eq!(tab(&mut tree, &mut state), "trigger");

    let mut pop_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(100.0).height(60.0).column())
            .child(stop("inside")),
    )
    .expect("popover tree");
    pop_tree.compute_layout(100.0, 60.0).expect("layout");
    tree.set_overlay(
        OverlayLayer::new("popover", pop_tree)
            .blocks_pointer(true)
            .focus(OverlayFocus::Trapped),
    );

    assert_eq!(tab(&mut tree, &mut state), "inside");
    assert!(state.is_focus_visible());

    // Click outside the 100x60 popover (at 300, 250).
    tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(300.0, 250.0),
        PointerEventKind::Down,
    );
    tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(300.0, 250.0),
        PointerEventKind::Up,
    );

    assert_eq!(state.focused(), Some("trigger"));
    assert!(
        !state.is_focus_visible(),
        "pointer backdrop dismiss must not show a keyboard focus ring"
    );
}

/// Pressing a control inside an `OverlayFocus::Unreachable` layer (e.g., touch
/// selection handles or a floating Cut/Copy/Paste toolbar) fires the overlay
/// control's pointer handlers without blurring or clearing the underlying
/// focused input.
#[test]
fn clicking_an_unreachable_overlay_preserves_underlying_focus() {
    use crate::api::events::{PointerEvent, PointerEventKind};

    let events = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let record = |label: &'static str| {
        let events = events.clone();
        move || {
            events.borrow_mut().push(label);
            EventResult::Consume
        }
    };

    let input = stop("field")
        .on_focus(record("field-focus"))
        .on_blur(record("field-blur"));
    let mut tree = tree_of(vec![input]);

    let handle_pressed = events.clone();
    let handle = View::new()
        .key("handle")
        .style(Style::new().width(48.0).height(48.0))
        .on_pointer_down(move |_| {
            handle_pressed.borrow_mut().push("handle-down");
            EventResult::ConsumeAndCapture
        })
        .on_pointer_up({
            let events = events.clone();
            move |_| {
                events.borrow_mut().push("handle-up");
                EventResult::Release
            }
        });
    let mut overlay_tree = ViewTree::new(
        View::new()
            .style(
                Style::new()
                    .width(400.0)
                    .height(300.0)
                    .pointer_events(false),
            )
            .child(handle),
    )
    .expect("overlay tree");
    overlay_tree.compute_layout(400.0, 300.0).expect("layout");
    tree.set_overlay(
        OverlayLayer::new("selection-handles", overlay_tree)
            .blocks_pointer(false)
            .hit_test_content(true)
            .focus(OverlayFocus::Unreachable),
    );

    let mut state = InteractionContext::new();
    assert_eq!(tab(&mut tree, &mut state), "field");
    events.borrow_mut().clear();

    tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(20.0, 20.0),
        PointerEventKind::Down,
    );
    tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(20.0, 20.0),
        PointerEventKind::Up,
    );

    assert_eq!(state.focused(), Some("field"));
    assert_eq!(*events.borrow(), ["handle-down", "handle-up"]);
}
