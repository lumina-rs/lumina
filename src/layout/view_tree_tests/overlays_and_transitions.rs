use super::*;

// === Overlay System Tests ===

#[test]
fn overlay_initially_empty() {
    let tree = ViewTree::new(View::new()).unwrap();
    assert_eq!(tree.overlay_count(), 0);
    assert!(tree.overlays().next().is_none());
}

#[test]
fn overlay_set_adds_overlay() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new().background(Color::RED)).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));

    assert_eq!(tree.overlay_count(), 1);
    assert!(tree.overlay("modal").is_some());
}

#[test]
fn overlay_set_replaces_existing() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();

    let overlay1 = ViewTree::new(View::new().background(Color::RED)).unwrap();
    tree.set_overlay(OverlayLayer::new("modal", overlay1).blocks_pointer(true));

    let overlay2 = ViewTree::new(View::new().background(Color::BLUE)).unwrap();
    tree.set_overlay(OverlayLayer::new("modal", overlay2).blocks_pointer(false));

    // Should still be 1 overlay, not 2
    assert_eq!(tree.overlay_count(), 1);

    // Should have the new settings
    let overlay = tree.overlay("modal").unwrap();
    assert!(!overlay.blocks_pointer);
}

#[test]
fn overlay_remove_works() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));
    assert_eq!(tree.overlay_count(), 1);

    let removed = tree.remove_overlay("modal");
    assert!(removed.is_some());
    assert_eq!(removed.unwrap().key, "modal");
    assert_eq!(tree.overlay_count(), 0);
}

#[test]
fn overlay_remove_nonexistent_returns_none() {
    let mut tree = ViewTree::new(View::new()).unwrap();
    assert!(tree.remove_overlay("nonexistent").is_none());
}

#[test]
fn overlay_mut_provides_mutable_access() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));

    // Should be able to get mutable access
    let overlay_tree_mut = tree.overlay_mut("modal");
    assert!(overlay_tree_mut.is_some());
}

#[test]
fn overlay_clear_removes_all() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new(
        "modal1",
        ViewTree::new(View::new()).unwrap(),
    ));
    tree.set_overlay(OverlayLayer::new(
        "modal2",
        ViewTree::new(View::new()).unwrap(),
    ));
    tree.set_overlay(OverlayLayer::new(
        "tooltip",
        ViewTree::new(View::new()).unwrap(),
    ));

    assert_eq!(tree.overlay_count(), 3);

    tree.clear_overlays();
    assert_eq!(tree.overlay_count(), 0);
}

#[test]
fn overlay_iterator_returns_in_order() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new(
        "first",
        ViewTree::new(View::new()).unwrap(),
    ));
    tree.set_overlay(OverlayLayer::new(
        "second",
        ViewTree::new(View::new()).unwrap(),
    ));
    tree.set_overlay(OverlayLayer::new(
        "third",
        ViewTree::new(View::new()).unwrap(),
    ));

    let keys: Vec<_> = tree.overlays().map(|o| o.key.as_str()).collect();
    assert_eq!(keys, vec!["first", "second", "third"]);
}

#[test]
fn child_overlay_sits_directly_above_its_parent() {
    use crate::layout::OverlayLayer;

    let layer = |key: &str| OverlayLayer::new(key, ViewTree::new(View::new()).unwrap());
    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay(layer("modal"));
    tree.set_overlay(layer("toast"));
    tree.set_overlay(layer("dd").parent("modal"));
    tree.set_overlay(layer("dd2").parent("modal"));
    tree.set_overlay(layer("sub").parent("dd"));

    let keys: Vec<_> = tree.overlays().map(|o| o.key.as_str()).collect();
    assert_eq!(
        keys,
        vec!["modal", "dd", "sub", "dd2", "toast"],
        "children paint over their parent and under layers opened later"
    );
}

#[test]
fn removing_a_parent_overlay_drops_its_children() {
    use crate::layout::OverlayLayer;

    let layer = |key: &str| OverlayLayer::new(key, ViewTree::new(View::new()).unwrap());
    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay(layer("modal"));
    tree.set_overlay(layer("dd").parent("modal"));
    tree.set_overlay(layer("sub").parent("dd"));
    tree.set_overlay(layer("toast"));

    tree.remove_overlay("modal");
    let keys: Vec<_> = tree.overlays().map(|o| o.key.as_str()).collect();
    assert_eq!(keys, vec!["toast"], "a child does not outlive its parent");
}

#[test]
fn child_overlay_closes_and_leaves_with_its_parent() {
    use crate::layout::{OverlayLayer, OverlayResolver};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Declares exactly the keys it is told to, `dd` as a child of `modal`.
    struct Declaring(Rc<RefCell<Vec<&'static str>>>);
    impl OverlayResolver for Declaring {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _measurer: &mut dyn TextMeasurer,
            _viewport: (f32, f32),
        ) -> Vec<OverlayLayer> {
            self.0
                .borrow()
                .iter()
                .map(|key| {
                    let layer = OverlayLayer::new(*key, ViewTree::new(View::new()).unwrap());
                    if *key == "dd" {
                        layer.parent("modal")
                    } else {
                        layer
                    }
                })
                .collect()
        }
    }

    let declared = Rc::new(RefCell::new(vec!["modal", "dd"]));
    let mut tree =
        ViewTree::new(View::new().style(Style::new().width(800.0).height(600.0))).unwrap();
    tree.set_overlay_resolver(Some(Box::new(Declaring(declared.clone()))));
    let mut m = MockMeasurer;
    tree.compute_layout_with_text(800.0, 600.0, &mut m).unwrap();
    let keys: Vec<_> = tree.overlays().map(|o| o.key.as_str()).collect();
    assert_eq!(keys, vec!["modal", "dd"]);

    // The modal's content is gone, but its dropdown's registration — as a
    // stale one would — still declares the child.
    *declared.borrow_mut() = vec!["dd"];
    tree.compute_layout_with_text(800.0, 600.0, &mut m).unwrap();
    let closing: Vec<_> = tree
        .overlays()
        .map(|o| (o.key.as_str(), o.is_closing))
        .collect();
    assert_eq!(
        closing,
        vec![("modal", true), ("dd", true)],
        "the child exits with its parent although it is still declared"
    );

    // The parent's exit completes and takes the child with it, and the stale
    // declaration must not bring the child back on a later frame.
    for _ in 0..600 {
        tree.update_overlay_animations(1.0 / 60.0);
        if tree.overlays().next().is_none() {
            break;
        }
    }
    assert!(tree.overlays().next().is_none(), "both layers are gone");
    tree.compute_layout_with_text(800.0, 600.0, &mut m).unwrap();
    assert!(
        tree.overlays().next().is_none(),
        "a child declared without its parent is not a layer"
    );
}

#[test]
fn backdrop_dim_creates_correct_config() {
    use crate::layout::Backdrop;

    let backdrop = Backdrop::dim(0.5);

    assert!(backdrop.color.is_some());
    let color = backdrop.color.unwrap();
    assert_eq!(color.linear_r(), 0.0);
    assert_eq!(color.linear_g(), 0.0);
    assert_eq!(color.linear_b(), 0.0);
    assert_eq!(color.alpha(), 0.5);
    assert_eq!(backdrop.blur_radius, 0.0);
}

#[test]
fn backdrop_blur_creates_correct_config() {
    use crate::layout::Backdrop;

    let backdrop = Backdrop::blur(20.0);

    assert!(backdrop.color.is_none());
    assert_eq!(backdrop.blur_radius, 20.0);
}

#[test]
fn backdrop_dim_blur_creates_combined_config() {
    use crate::layout::Backdrop;

    let backdrop = Backdrop::dim_blur(0.3, 16.0);

    assert!(backdrop.color.is_some());
    assert_eq!(backdrop.color.unwrap().alpha(), 0.3);
    assert_eq!(backdrop.blur_radius, 16.0);
}

#[test]
fn backdrop_is_empty_correctly_identifies() {
    use crate::layout::Backdrop;

    assert!(Backdrop::default().is_empty());
    assert!(!Backdrop::dim(0.5).is_empty());
    assert!(!Backdrop::blur(10.0).is_empty());
    assert!(!Backdrop::dim_blur(0.3, 16.0).is_empty());
}

#[test]
fn overlay_layer_builder_methods() {
    use crate::layout::{Backdrop, OverlayLayer};

    let overlay_tree = ViewTree::new(View::new()).unwrap();

    let layer = OverlayLayer::new("test", overlay_tree)
        .backdrop(Backdrop::dim(0.5))
        .blocks_pointer(true)
        .focus(OverlayFocus::Trapped);

    assert_eq!(layer.key, "test");
    assert!(layer.backdrop.is_some());
    assert!(layer.blocks_pointer);
    assert_eq!(layer.focus, OverlayFocus::Trapped);
}

#[test]
fn overlay_layer_as_modal_convenience() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();

    let layer = OverlayLayer::new("modal", overlay_tree).as_modal(0.5);

    assert!(layer.backdrop.is_some());
    assert_eq!(layer.backdrop.as_ref().unwrap().color.unwrap().alpha(), 0.5);
    assert!(layer.blocks_pointer);
    assert_eq!(layer.focus, OverlayFocus::Trapped);
}

#[test]
fn overlay_layer_as_tooltip_convenience() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();

    let layer = OverlayLayer::new("tooltip", overlay_tree).as_tooltip();

    assert!(!layer.blocks_pointer);
    assert_eq!(layer.focus, OverlayFocus::Unreachable);
}

#[test]
fn overlay_layer_as_dropdown_convenience() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();

    let layer = OverlayLayer::new("dropdown", overlay_tree).as_dropdown();

    assert!(layer.blocks_pointer);
    assert_eq!(layer.focus, OverlayFocus::Trapped);
}

#[test]
fn overlay_resolver_can_be_set() {
    use crate::layout::OverlayResolver;

    struct TestResolver;
    impl OverlayResolver for TestResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _text_measurer: &mut dyn TextMeasurer,
            _viewport: (f32, f32),
        ) -> Vec<crate::layout::OverlayLayer> {
            Vec::new()
        }
    }

    let mut tree = ViewTree::new(View::new()).unwrap();
    assert!(tree.overlay_resolver().is_none());

    tree.set_overlay_resolver(Some(Box::new(TestResolver)));
    assert!(tree.overlay_resolver().is_some());

    tree.set_overlay_resolver(None);
    assert!(tree.overlay_resolver().is_none());
}

// === Overlay Event Routing Tests ===

#[test]
fn overlay_pointer_event_hits_overlay_content() {
    use crate::api::{Modifiers, PointerEvent, PointerEventKind, PointerType};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .background(Color::WHITE),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Create overlay with size 200x200
    let mut overlay_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(200.0).height(200.0))
            .background(Color::RED),
    )
    .unwrap();
    overlay_tree.compute_layout(200.0, 200.0).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree).blocks_pointer(true));

    // Click inside overlay bounds (150, 150)
    let event = PointerEvent {
        x: 150.0,
        y: 150.0,
        local_x: 150.0,
        local_y: 150.0,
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
    };

    // Should be handled by overlay (returns true)
    let mut state = InteractionContext::new();
    let handled = tree.handle_pointer_event(&mut state, event, PointerEventKind::Down);
    assert!(handled);
}

#[test]
fn overlay_blocking_prevents_main_tree_events() {
    use crate::api::{Modifiers, PointerEvent, PointerEventKind, PointerType};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .background(Color::WHITE),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Create small overlay
    let mut overlay_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(100.0).height(100.0))
            .background(Color::RED),
    )
    .unwrap();
    overlay_tree.compute_layout(100.0, 100.0).unwrap();

    // Add blocking overlay
    tree.set_overlay(OverlayLayer::new("modal", overlay_tree).blocks_pointer(true));

    // Click outside overlay bounds (500, 500) but inside main tree
    let event = PointerEvent {
        x: 500.0,
        y: 500.0,
        local_x: 500.0,
        local_y: 500.0,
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
    };

    // Should be blocked (returns true, but main tree doesn't see it)
    let mut state = InteractionContext::new();
    let handled = tree.handle_pointer_event(&mut state, event, PointerEventKind::Down);
    assert!(handled); // Blocked by overlay
}

#[test]
fn overlay_non_blocking_allows_passthrough() {
    use crate::api::{Modifiers, PointerEvent, PointerEventKind, PointerType};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .background(Color::WHITE),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Create small non-blocking overlay (like a tooltip)
    let mut overlay_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(100.0).height(100.0))
            .background(Color::RED),
    )
    .unwrap();
    overlay_tree.compute_layout(100.0, 100.0).unwrap();

    // Add non-blocking overlay
    tree.set_overlay(OverlayLayer::new("tooltip", overlay_tree).blocks_pointer(false));

    // Click outside overlay bounds (500, 500)
    let event = PointerEvent {
        x: 500.0,
        y: 500.0,
        local_x: 500.0,
        local_y: 500.0,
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
    };

    // Should pass through to main tree (which has no handler, so returns false)
    let mut state = InteractionContext::new();
    let handled = tree.handle_pointer_event(&mut state, event, PointerEventKind::Down);
    assert!(!handled);
}

/// Which tree's `on_scroll` handler saw an event.
#[cfg(test)]
fn scroll_routing_probe() -> (
    ViewTree,
    std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>,
) {
    use crate::api::EventResult;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));

    let main_seen = seen.clone();
    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .on_scroll(move |_| {
                main_seen.lock().unwrap().push("main");
                EventResult::Consume
            }),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let overlay_seen = seen.clone();
    let mut overlay_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(200.0).height(200.0))
            .on_scroll(move |_| {
                overlay_seen.lock().unwrap().push("overlay");
                EventResult::Consume
            }),
    )
    .unwrap();
    overlay_tree.compute_layout(200.0, 200.0).unwrap();
    tree.set_overlay(crate::layout::OverlayLayer::new("modal", overlay_tree).blocks_pointer(true));
    (tree, seen)
}

#[cfg(test)]
fn scroll_at(x: f32, y: f32) -> crate::api::ScrollEvent {
    use crate::api::{Modifiers, ScrollEvent, ScrollPhase};
    ScrollEvent {
        x,
        y,
        delta_x: 0.0,
        delta_y: 10.0,
        precise: false,
        phase: ScrollPhase::Unknown,
        momentum: false,
        modifiers: Modifiers::default(),
    }
}

#[test]
fn overlay_scroll_routes_to_overlay() {
    let (mut tree, seen) = scroll_routing_probe();
    let mut state = InteractionContext::new();

    let consumed = tree.handle_scroll_event(&mut state, scroll_at(100.0, 100.0));

    assert_eq!(*seen.lock().unwrap(), ["overlay"]);
    assert!(consumed, "the overlay's scroll handler consumed it");
}

#[test]
fn overlay_scroll_blocked_outside_blocking_overlay() {
    let (mut tree, seen) = scroll_routing_probe();
    let mut state = InteractionContext::new();

    // On the backdrop, outside the overlay's 200x200 box.
    let consumed = tree.handle_scroll_event(&mut state, scroll_at(500.0, 500.0));

    assert!(
        seen.lock().unwrap().is_empty(),
        "a blocking overlay must keep the scroll off the main tree"
    );
    assert!(
        !consumed,
        "blocked is not consumed: nothing scrolled, and the touch layer needs \
         that apart so a drag here can still reach a pan recognizer"
    );
}

#[test]
fn overlay_key_event_routes_to_focus_trap() {
    use crate::api::{Key, KeyEvent, Modifiers};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .background(Color::WHITE),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let mut overlay_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(200.0).height(200.0))
            .background(Color::RED),
    )
    .unwrap();
    overlay_tree.compute_layout(200.0, 200.0).unwrap();

    // Add focus-trapping overlay
    tree.set_overlay(OverlayLayer::new("modal", overlay_tree).focus(OverlayFocus::Trapped));

    // Tab key should be routed to overlay
    let event = KeyEvent::Down {
        key: Key::Tab,
        modifiers: Modifiers::default(),
    };

    // Will return false (no focusable elements in overlay), but the routing happened
    let mut state = InteractionContext::new();
    let _handled = tree.handle_key_event(&mut state, event);
    // Test passes if no panic - routing is working
}

#[test]
fn overlay_key_event_passes_through_without_focus_trap() {
    use crate::api::{Key, KeyEvent, Modifiers};
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(800.0).height(600.0))
            .background(Color::WHITE),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let mut overlay_tree = ViewTree::new(
        View::new()
            .style(Style::new().width(200.0).height(200.0))
            .background(Color::RED),
    )
    .unwrap();
    overlay_tree.compute_layout(200.0, 200.0).unwrap();

    // Add non-focus-trapping overlay (like a tooltip)
    tree.set_overlay(OverlayLayer::new("tooltip", overlay_tree).focus(OverlayFocus::Unreachable));

    // Tab key should go to main tree
    let event = KeyEvent::Down {
        key: Key::Tab,
        modifiers: Modifiers::default(),
    };

    let mut state = InteractionContext::new();
    let _handled = tree.handle_key_event(&mut state, event);
    // Test passes if no panic - events are reaching main tree
}

// === Overlay Animation Tests ===

#[test]
fn overlay_transition_default_is_fade() {
    use crate::api::ViewTransition;

    let t = ViewTransition::default();
    assert_eq!(t.opacity, 0.0);
    assert_eq!(t.scale, 1.0);
    assert_eq!(t.offset, [0.0, 0.0]);
    assert_eq!(t.scale_anchor, [0.5, 0.5]);
}

#[test]
fn overlay_transition_fade_builder() {
    use crate::api::ViewTransition;

    let t = ViewTransition::fade();
    assert_eq!(t.opacity, 0.0);
    assert_eq!(t.scale, 1.0);
}

#[test]
fn overlay_transition_scale_builder() {
    use crate::api::ViewTransition;

    let t = ViewTransition::scale(0.9);
    assert_eq!(t.opacity, 1.0); // No opacity change
    assert_eq!(t.scale, 0.9);
}

#[test]
fn overlay_transition_scale_and_fade_builder() {
    use crate::api::ViewTransition;

    let t = ViewTransition::scale_and_fade(0.95);
    assert_eq!(t.opacity, 0.0); // Fades from transparent
    assert_eq!(t.scale, 0.95);
}

#[test]
fn overlay_transition_offset_builder() {
    use crate::api::ViewTransition;

    let t = ViewTransition::offset(10.0, -20.0);
    assert_eq!(t.opacity, 1.0); // No opacity change
    assert_eq!(t.offset, [10.0, -20.0]);
}

#[test]
fn overlay_transition_with_offset() {
    use crate::api::ViewTransition;

    let t = ViewTransition::fade().with_offset(0.0, 8.0);
    assert_eq!(t.opacity, 0.0);
    assert_eq!(t.offset, [0.0, 8.0]);
}

#[test]
fn overlay_transition_with_anchor() {
    use crate::api::ViewTransition;

    let t = ViewTransition::scale(0.9).with_anchor(0.0, 1.0);
    assert_eq!(t.scale_anchor, [0.0, 1.0]); // Bottom-left anchor
}

#[test]
fn overlay_transition_combined() {
    use crate::api::ViewTransition;

    let fade = ViewTransition::fade();
    let offset = ViewTransition::offset(0.0, 8.0);
    let combined = fade.combined(&offset);

    assert_eq!(combined.opacity, 0.0); // 0.0 * 1.0 = 0.0
    assert_eq!(combined.offset, [0.0, 8.0]);
}

#[test]
fn overlay_transition_interpolate_at_zero() {
    use crate::api::ViewTransition;

    let t = ViewTransition::scale_and_fade(0.9);
    let (opacity, scale, offset_x, offset_y) = t.interpolate(0.0);

    assert_eq!(opacity, 0.0); // Fully transparent
    assert_eq!(scale, 0.9); // At start scale
    assert_eq!(offset_x, 0.0);
    assert_eq!(offset_y, 0.0);
}

#[test]
fn overlay_transition_interpolate_at_one() {
    use crate::api::ViewTransition;

    let t = ViewTransition::scale_and_fade(0.9).with_offset(10.0, 20.0);
    let (opacity, scale, offset_x, offset_y) = t.interpolate(1.0);

    assert_eq!(opacity, 1.0); // Fully opaque
    assert_eq!(scale, 1.0); // Identity scale
    assert_eq!(offset_x, 0.0); // No offset at end
    assert_eq!(offset_y, 0.0);
}

#[test]
fn overlay_transition_interpolate_at_halfway() {
    use crate::api::ViewTransition;

    let t = ViewTransition::fade().with_offset(0.0, 20.0);
    let (opacity, scale, offset_x, offset_y) = t.interpolate(0.5);

    assert_eq!(opacity, 0.5);
    assert_eq!(scale, 1.0);
    assert_eq!(offset_x, 0.0);
    assert_eq!(offset_y, 10.0); // Half the offset
}

#[test]
fn overlay_transition_is_identity() {
    use crate::api::ViewTransition;

    // Identity transition (no change at progress=0)
    let identity = ViewTransition {
        opacity: 1.0,
        scale: 1.0,
        scale_anchor: [0.5, 0.5],
        offset: [0.0, 0.0],
    };
    assert!(identity.is_identity());

    // Non-identity
    assert!(!ViewTransition::fade().is_identity());
    assert!(!ViewTransition::scale(0.9).is_identity());
    assert!(!ViewTransition::offset(0.0, 5.0).is_identity());
}

#[test]
fn overlay_layer_animation_fields_default() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();
    let layer = OverlayLayer::new("test", overlay_tree);

    // Should start hidden (progress=0), not closing
    assert_eq!(layer.animation_progress, 0.0);
    assert!(!layer.is_closing);
    assert!(!layer.is_fully_visible());
    assert!(layer.is_animating());
}

#[test]
fn overlay_layer_as_modal_sets_transition() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();
    let layer = OverlayLayer::new("modal", overlay_tree).as_modal(0.5);

    // Should have modal transition (starts at 40% opacity, 97% scale)
    assert_eq!(layer.entry_transition.scale, 0.97);
    assert_eq!(layer.entry_transition.opacity, 0.4);
}

#[test]
fn overlay_layer_as_tooltip_sets_transition() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();
    let layer = OverlayLayer::new("tooltip", overlay_tree).as_tooltip();

    // Should have fade+offset transition
    assert_eq!(layer.entry_transition.opacity, 0.0);
    assert_eq!(layer.entry_transition.offset, [0.0, 4.0]);
}

#[test]
fn overlay_layer_as_dropdown_sets_transition() {
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();
    let layer = OverlayLayer::new("dropdown", overlay_tree).as_dropdown();

    // Should have fade+offset (slide down from above)
    assert_eq!(layer.entry_transition.opacity, 0.0);
    assert_eq!(layer.entry_transition.offset, [0.0, -8.0]);
}

#[test]
fn overlay_layer_custom_entry_exit_transitions() {
    use crate::api::ViewTransition;
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();
    let layer = OverlayLayer::new("custom", overlay_tree)
        .entry(ViewTransition::scale_and_fade(0.8))
        .exit(ViewTransition::offset(0.0, -50.0));

    assert_eq!(layer.entry_transition.scale, 0.8);
    assert!(layer.exit_transition.is_some());
    assert_eq!(layer.exit_transition.as_ref().unwrap().offset, [0.0, -50.0]);
}

#[test]
fn overlay_layer_current_transition_uses_entry_when_not_closing() {
    use crate::api::ViewTransition;
    use crate::layout::OverlayLayer;

    let overlay_tree = ViewTree::new(View::new()).unwrap();
    let layer = OverlayLayer::new("test", overlay_tree)
        .entry(ViewTransition::scale(0.9))
        .exit(ViewTransition::offset(0.0, -20.0));

    // Not closing - should use entry transition
    let t = layer.current_transition();
    assert_eq!(t.scale, 0.9);
}

#[test]
fn close_overlay_starts_exit_animation() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));

    // Should not be closing initially
    assert!(!tree.overlay("modal").unwrap().is_closing);

    // Start close animation
    let started = tree.close_overlay("modal");
    assert!(started);

    // Should now be closing
    assert!(tree.overlay("modal").unwrap().is_closing);
}

#[test]
fn close_overlay_returns_false_if_not_found() {
    let mut tree = ViewTree::new(View::new()).unwrap();

    let started = tree.close_overlay("nonexistent");
    assert!(!started);
}

#[test]
fn close_overlay_returns_false_if_already_closing() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));

    // Close once
    assert!(tree.close_overlay("modal"));

    // Close again - should return false
    assert!(!tree.close_overlay("modal"));
}

#[test]
fn update_overlay_animations_ticks_springs() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new()).unwrap();

    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));

    // Initially at progress 0
    assert_eq!(tree.overlay("modal").unwrap().animation_progress, 0.0);

    // Tick overlay animations (large dt to force progress)
    for _ in 0..100 {
        tree.update_overlay_animations(0.016); // ~60fps
    }

    // Should have progressed toward 1.0
    let progress = tree.overlay("modal").unwrap().animation_progress;
    assert!(
        progress > 0.9,
        "Progress should be near 1.0, got {}",
        progress
    );
}

#[test]
fn update_overlay_animations_removes_closing_overlay_when_done() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    let overlay_tree = ViewTree::new(View::new()).unwrap();

    // Create overlay and animate it in first
    tree.set_overlay(OverlayLayer::new("modal", overlay_tree));
    for _ in 0..100 {
        tree.update_overlay_animations(0.016);
    }

    // Should be fully visible
    assert!(tree.overlay("modal").unwrap().animation_progress > 0.9);

    // Start closing
    tree.close_overlay("modal");
    assert_eq!(tree.overlay_count(), 1);

    // Tick until animation completes
    for _ in 0..200 {
        tree.update_overlay_animations(0.016);
    }

    // Overlay should be removed after animation completes
    assert_eq!(tree.overlay_count(), 0);
}

// === Overlay Interactive Dismiss Tests ===

/// Opens an overlay under `key` and settles its entry animation.
fn open_overlay(tree: &mut ViewTree, key: &str) {
    use crate::layout::OverlayLayer;
    tree.set_overlay(OverlayLayer::new(key, ViewTree::new(View::new()).unwrap()));
    for _ in 0..200 {
        if !tree.update_overlay_animations(0.016) {
            break;
        }
    }
    assert!(tree.overlay(key).unwrap().animation_progress > 0.99);
}

/// Re-declares the overlay with drag state, as a resolver does each frame: a
/// fresh layer whose `interactive_dismiss` comes from the registration while
/// `set_overlay` migrates spring/progress/closing state from the old layer.
fn declare_with_dismiss(
    tree: &mut ViewTree,
    key: &str,
    dismiss: crate::layout::InteractiveDismiss,
) {
    use crate::layout::OverlayLayer;
    let mut layer = OverlayLayer::new(key, ViewTree::new(View::new()).unwrap());
    layer.interactive_dismiss = Some(dismiss);
    tree.set_overlay(layer);
}

fn settle_overlays(tree: &mut ViewTree) {
    for _ in 0..600 {
        if !tree.update_overlay_animations(0.016) {
            return;
        }
    }
    panic!("overlay animations must settle");
}

#[test]
fn interactive_dismiss_pins_overlay_progress_while_held() {
    use crate::layout::InteractiveDismiss;

    let mut tree = ViewTree::new(View::new()).unwrap();
    open_overlay(&mut tree, "sheet");

    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.6,
            released: None,
        },
    );
    // Held: progress pinned to the finger, frames keep flowing.
    for _ in 0..10 {
        assert!(tree.update_overlay_animations(0.016));
        assert_eq!(tree.overlay("sheet").unwrap().animation_progress, 0.6);
    }
    assert!(
        !tree.overlay("sheet").unwrap().is_closing,
        "a held drag is not a close"
    );
}

#[test]
fn interactive_dismiss_release_below_threshold_removes_overlay() {
    use crate::layout::InteractiveDismiss;

    let mut tree = ViewTree::new(View::new()).unwrap();
    open_overlay(&mut tree, "sheet");

    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.3,
            released: None,
        },
    );
    tree.update_overlay_animations(0.016);

    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.3,
            released: Some(0.0),
        },
    );
    settle_overlays(&mut tree);
    assert_eq!(
        tree.overlay_count(),
        0,
        "a slow release below the threshold dismisses and removes the overlay"
    );
}

#[test]
fn interactive_dismiss_release_above_threshold_springs_back_open() {
    use crate::layout::InteractiveDismiss;

    let mut tree = ViewTree::new(View::new()).unwrap();
    open_overlay(&mut tree, "sheet");

    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.8,
            released: None,
        },
    );
    tree.update_overlay_animations(0.016);

    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.8,
            released: Some(0.0),
        },
    );
    settle_overlays(&mut tree);
    let overlay = tree
        .overlay("sheet")
        .expect("overlay must survive a cancel");
    assert!(!overlay.is_closing);
    assert!((overlay.animation_progress - 1.0).abs() < 1e-2);
    assert_eq!(
        overlay.interactive_dismiss, None,
        "drag state clears on release"
    );
}

#[test]
fn interactive_dismiss_open_fling_reopens_from_low_progress() {
    use crate::layout::{FLING_DECISIVE, InteractiveDismiss};

    let mut tree = ViewTree::new(View::new()).unwrap();
    open_overlay(&mut tree, "sheet");

    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.1,
            released: None,
        },
    );
    tree.update_overlay_animations(0.016);

    // Nearly dismissed, but flicked decisively back open (positive = toward
    // open): velocity must override position.
    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.1,
            released: Some(FLING_DECISIVE * 2.0),
        },
    );
    settle_overlays(&mut tree);
    let overlay = tree
        .overlay("sheet")
        .expect("a decisive open fling must cancel the dismiss");
    assert!((overlay.animation_progress - 1.0).abs() < 1e-2);
}

#[test]
fn interactive_dismiss_dismiss_fling_removes_from_high_progress() {
    use crate::layout::{FLING_DECISIVE, InteractiveDismiss};

    let mut tree = ViewTree::new(View::new()).unwrap();
    open_overlay(&mut tree, "sheet");

    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.9,
            released: None,
        },
    );
    tree.update_overlay_animations(0.016);

    // Barely dragged, but flicked decisively toward dismiss (negative).
    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 0.9,
            released: Some(-FLING_DECISIVE * 2.0),
        },
    );
    settle_overlays(&mut tree);
    assert_eq!(
        tree.overlay_count(),
        0,
        "a decisive dismiss fling must override position"
    );
}

#[test]
fn overlay_pan_survives_set_overlay_rebuild() {
    use crate::api::{PanAxis, PanGesture};
    use crate::layout::OverlayLayer;

    // A keyed pan surface, as a presentation resolver builds each frame.
    fn sheet_tree() -> ViewTree {
        let surface = View::new()
            .key("surface")
            .style(crate::api::Style::new().width(400.0).height(300.0))
            .on_pan(PanGesture::new(PanAxis::Vertical), |_phase| {
                EventResult::Consume
            });
        let mut tree = ViewTree::new(surface).unwrap();
        tree.compute_layout(400.0, 300.0).unwrap();
        tree
    }

    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.compute_layout(400.0, 300.0).unwrap();
    tree.set_overlay(OverlayLayer::new("sheet", sheet_tree()).blocks_pointer(true));
    let mut state = crate::layout::InteractionContext::new();

    // Press on the overlay arms a pending pan in ITS tree.
    let down = PointerEvent {
        x: 200.0,
        y: 150.0,
        button: 0,
        click_count: 1,
        pointer_type: PointerType::Touch,
        buttons_down: 1,
        ..PointerEvent::default()
    };
    tree.handle_pointer_event(&mut state, down, PointerEventKind::Down);
    assert!(
        tree.overlay("sheet")
            .unwrap()
            .tree
            .pan_interaction
            .is_some(),
        "press arms the overlay pan"
    );

    // The resolver re-declares the overlay next frame: the armed pan must
    // migrate to the fresh tree (by key), exactly like captured_view.
    tree.set_overlay(OverlayLayer::new("sheet", sheet_tree()).blocks_pointer(true));
    assert!(
        tree.overlay("sheet")
            .unwrap()
            .tree
            .pan_interaction
            .is_some(),
        "the armed pan survives the per-frame overlay rebuild"
    );

    // And a rebuild whose tree lost the surface drops the pan cleanly.
    let mut keyless = ViewTree::new(View::new()).unwrap();
    keyless.compute_layout(400.0, 300.0).unwrap();
    tree.set_overlay(OverlayLayer::new("sheet", keyless).blocks_pointer(true));
    assert!(
        tree.overlay("sheet")
            .unwrap()
            .tree
            .pan_interaction
            .is_none(),
        "a pan whose view vanished is dropped, not strand-armed"
    );
}

#[test]
fn held_interactive_dismiss_always_reports_pending_animation() {
    use crate::layout::InteractiveDismiss;

    let mut tree = ViewTree::new(View::new()).unwrap();
    open_overlay(&mut tree, "sheet");
    assert!(!tree.has_pending_overlay_animation(), "settled and open");

    // Finger down at the very start of the drag: progress still at the resting
    // value, but the pin (and later the release decision) is applied by
    // update_overlay_animations — a frame is owed regardless of progress.
    declare_with_dismiss(
        &mut tree,
        "sheet",
        InteractiveDismiss {
            progress: 1.0,
            released: None,
        },
    );
    assert!(
        tree.has_pending_overlay_animation(),
        "a held drag owes frames even at resting progress"
    );
}

// === Screen Transition Slot Tests ===

#[test]
fn screen_transition_begin_clear_roundtrip() {
    use crate::layout::{NavDirection, ScreenTransition, ScreenTransitionStyle};

    let mut tree = ViewTree::new(View::new()).unwrap();
    assert!(tree.screen_transition().is_none());

    let st = ScreenTransition::new(
        ViewTree::new(View::new()).unwrap(),
        ViewTree::new(View::new()).unwrap(),
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        crate::Transition::SMOOTH,
    );
    tree.begin_screen_transition(st);
    assert!(tree.screen_transition().is_some());

    let cleared = tree.clear_screen_transition();
    assert!(cleared.is_some());
    assert!(tree.screen_transition().is_none());
}

#[test]
fn update_screen_transition_advances_and_completes() {
    use crate::layout::{NavDirection, ScreenTransitionStyle, TransitionState};

    let mut tree = ViewTree::new(View::new()).unwrap();
    assert!(
        !tree.update_screen_transition(0.016),
        "no transition → not animating"
    );

    let st = crate::layout::ScreenTransition::new(
        ViewTree::new(View::new()).unwrap(),
        ViewTree::new(View::new()).unwrap(),
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        crate::Transition::SNAPPY,
    );
    tree.begin_screen_transition(st);
    assert_eq!(
        tree.screen_transition().unwrap().state,
        TransitionState::Running
    );

    let mut animating = true;
    for _ in 0..600 {
        animating = tree.update_screen_transition(0.016);
        if !animating {
            break;
        }
    }
    assert!(!animating, "spring should settle");
    let st = tree.screen_transition().unwrap();
    assert_eq!(st.state, TransitionState::Completed);
    assert!((st.progress - 1.0).abs() < 1e-3);
    // Ticking a completed transition is inert.
    assert!(!tree.update_screen_transition(0.016));
}

#[test]
fn begin_screen_transition_replaces_inflight() {
    use crate::layout::{NavDirection, ScreenTransitionStyle};

    let mut tree = ViewTree::new(View::new()).unwrap();

    let first = crate::layout::ScreenTransition::new(
        ViewTree::new(View::new()).unwrap(),
        ViewTree::new(View::new()).unwrap(),
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        crate::Transition::SMOOTH,
    );
    tree.begin_screen_transition(first);
    // Advance the first transition partway.
    tree.update_screen_transition(0.05);
    assert!(tree.screen_transition().unwrap().progress > 0.0);

    // A second begin (e.g. a pop interrupting a push) replaces it from rest —
    // exactly one slot, the new one.
    let second = crate::layout::ScreenTransition::new(
        ViewTree::new(View::new()).unwrap(),
        ViewTree::new(View::new()).unwrap(),
        ScreenTransitionStyle::slide(),
        NavDirection::Pop,
        crate::Transition::SMOOTH,
    );
    tree.begin_screen_transition(second);
    let st = tree.screen_transition().unwrap();
    assert_eq!(st.direction, NavDirection::Pop);
    assert_eq!(st.progress, 0.0, "fresh transition starts from rest");
}

#[test]
fn resolve_screen_transition_defaults_to_clear() {
    use crate::layout::{OverlayResolver, ScreenTransitionResolution};

    struct PlainResolver;
    impl OverlayResolver for PlainResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _m: &mut dyn TextMeasurer,
            _vp: (f32, f32),
        ) -> Vec<crate::layout::OverlayLayer> {
            Vec::new()
        }
    }

    let tree = ViewTree::new(View::new()).unwrap();
    let mut measurer = MockMeasurer;
    let resolution = PlainResolver.resolve_screen_transition(&tree, &mut measurer, (800.0, 600.0));
    assert!(matches!(resolution, ScreenTransitionResolution::Clear));
}

#[test]
fn default_resolver_clears_manual_transition_on_layout() {
    // A resolver, once set, owns the screen-transition slot (like it owns
    // resolver-managed overlays). A resolver that doesn't drive transitions uses
    // the default `Clear`, so a layout wipes a manually-begun transition. Apps
    // either drive transitions through the resolver or don't set one.
    use crate::layout::{NavDirection, OverlayResolver, ScreenTransitionStyle};

    struct PlainResolver;
    impl OverlayResolver for PlainResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _m: &mut dyn TextMeasurer,
            _vp: (f32, f32),
        ) -> Vec<crate::layout::OverlayLayer> {
            Vec::new()
        }
    }

    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay_resolver(Some(Box::new(PlainResolver)));
    tree.begin_screen_transition(crate::layout::ScreenTransition::new(
        ViewTree::new(View::new()).unwrap(),
        ViewTree::new(View::new()).unwrap(),
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        crate::Transition::SMOOTH,
    ));
    assert!(tree.screen_transition().is_some());

    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert!(
        tree.screen_transition().is_none(),
        "default resolver should clear the slot during layout"
    );
}

#[test]
fn resolver_begin_then_keep_preserves_spring() {
    use crate::layout::{
        NavDirection, OverlayResolver, ScreenTransition, ScreenTransitionResolution,
        ScreenTransitionStyle,
    };
    use std::cell::Cell;

    struct OnceResolver {
        began: Cell<bool>,
    }
    impl OverlayResolver for OnceResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _m: &mut dyn TextMeasurer,
            _vp: (f32, f32),
        ) -> Vec<crate::layout::OverlayLayer> {
            Vec::new()
        }
        fn resolve_screen_transition(
            &self,
            _tree: &ViewTree,
            _m: &mut dyn TextMeasurer,
            _vp: (f32, f32),
        ) -> ScreenTransitionResolution {
            if self.began.get() {
                ScreenTransitionResolution::Keep
            } else {
                self.began.set(true);
                ScreenTransitionResolution::Begin(Box::new(ScreenTransition::new(
                    ViewTree::new(View::new()).unwrap(),
                    ViewTree::new(View::new()).unwrap(),
                    ScreenTransitionStyle::slide(),
                    NavDirection::Push,
                    crate::Transition::SMOOTH,
                )))
            }
        }
    }

    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay_resolver(Some(Box::new(OnceResolver {
        began: Cell::new(false),
    })));
    let mut measurer = MockMeasurer;

    // First layout: Begin installs a transition at rest.
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert!(tree.screen_transition().is_some());
    assert_eq!(tree.screen_transition().unwrap().progress, 0.0);

    // Advance the spring, then a second layout returns Keep.
    for _ in 0..5 {
        tree.update_screen_transition(0.016);
    }
    let advanced = tree.screen_transition().unwrap().progress;
    assert!(advanced > 0.0, "spring should have advanced");

    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    let after_keep = tree.screen_transition().unwrap().progress;
    assert_eq!(
        after_keep, advanced,
        "Keep must preserve the running spring"
    );
}

#[test]
fn interactive_transition_drive_and_release_via_tree() {
    use crate::layout::{NavDirection, ScreenTransitionStyle, TransitionState};

    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.begin_screen_transition(crate::layout::ScreenTransition::new_interactive(
        ViewTree::new(View::new()).unwrap(),
        ViewTree::new(View::new()).unwrap(),
        ScreenTransitionStyle::slide(),
        NavDirection::Pop,
        crate::Transition::SNAPPY,
    ));

    // Held: the finger owns progress; ticking is inert.
    tree.set_screen_transition_progress(0.4);
    assert!(!tree.update_screen_transition(0.016));
    let st = tree.screen_transition().unwrap();
    assert_eq!(st.progress, 0.4);
    assert_eq!(st.state, TransitionState::Running);

    // Released below threshold with no fling: springs back and cancels.
    tree.release_screen_transition(0.0);
    let mut animating = true;
    for _ in 0..600 {
        animating = tree.update_screen_transition(0.016);
        if !animating {
            break;
        }
    }
    assert!(!animating, "spring should settle");
    let st = tree.screen_transition().unwrap();
    assert_eq!(st.state, TransitionState::Cancelled);
    assert!(st.progress.abs() < 1e-3);
    assert!(st.is_cancelled());
}

#[test]
fn resolver_drive_and_release_arms_route_to_transition() {
    use crate::layout::{
        NavDirection, OverlayResolver, ScreenTransition, ScreenTransitionResolution,
        ScreenTransitionStyle, TransitionState,
    };
    use std::cell::Cell;

    // Scripted resolver: Begin an interactive transition, then Drive it, then
    // Release it — one step per layout, like a pan handler feeding signals.
    struct GestureResolver {
        step: Cell<u32>,
    }
    impl OverlayResolver for GestureResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _m: &mut dyn TextMeasurer,
            _vp: (f32, f32),
        ) -> Vec<crate::layout::OverlayLayer> {
            Vec::new()
        }
        fn resolve_screen_transition(
            &self,
            _tree: &ViewTree,
            _m: &mut dyn TextMeasurer,
            _vp: (f32, f32),
        ) -> ScreenTransitionResolution {
            let step = self.step.get();
            self.step.set(step + 1);
            match step {
                0 => {
                    ScreenTransitionResolution::Begin(Box::new(ScreenTransition::new_interactive(
                        ViewTree::new(View::new()).unwrap(),
                        ViewTree::new(View::new()).unwrap(),
                        ScreenTransitionStyle::slide(),
                        NavDirection::Pop,
                        crate::Transition::SNAPPY,
                    )))
                }
                1 => ScreenTransitionResolution::Drive(0.7),
                2 => ScreenTransitionResolution::Release(0.0),
                _ => ScreenTransitionResolution::Keep,
            }
        }
    }

    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay_resolver(Some(Box::new(GestureResolver { step: Cell::new(0) })));
    let mut measurer = MockMeasurer;

    // Layout 1: Begin — installed, held at 0.
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert_eq!(tree.screen_transition().unwrap().progress, 0.0);

    // Layout 2: Drive — progress pinned to the drag.
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert_eq!(tree.screen_transition().unwrap().progress, 0.7);

    // Layout 3: Release — past threshold, so the spring completes.
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    let mut animating = true;
    for _ in 0..600 {
        animating = tree.update_screen_transition(0.016);
        if !animating {
            break;
        }
    }
    assert!(!animating, "spring should settle");
    assert_eq!(
        tree.screen_transition().unwrap().state,
        TransitionState::Completed
    );
}

#[test]
fn has_pending_overlay_animation_reports_freshly_inserted_overlay() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    assert!(!tree.has_pending_overlay_animation(), "empty tree");

    // Freshly inserted overlay starts at progress 0 with no ticks applied —
    // this is exactly the state after the resolver discovers a right-click
    // context menu. The frame scheduler must see it as "pending" so another
    // frame is requested to tick the entry spring.
    tree.set_overlay(OverlayLayer::new(
        "menu",
        ViewTree::new(View::new()).unwrap(),
    ));
    assert!(
        tree.has_pending_overlay_animation(),
        "just-inserted overlay must be reported as pending"
    );

    // After the entry animation settles, no more frames are owed.
    for _ in 0..200 {
        tree.update_overlay_animations(0.016);
    }
    assert!(
        !tree.has_pending_overlay_animation(),
        "settled overlay must not force frames"
    );

    // Dismissing reopens the pending state until the exit animation finishes.
    tree.close_overlay("menu");
    assert!(
        tree.has_pending_overlay_animation(),
        "closing overlay still owes frames"
    );
}

#[test]
fn has_pending_overlay_animation_reports_overlay_closed_before_first_tick() {
    use crate::layout::OverlayLayer;

    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay(OverlayLayer::new(
        "instant-close",
        ViewTree::new(View::new()).unwrap(),
    ));
    // Closing before the first tick leaves `animation_progress == 0.0` with
    // `is_closing == true`. The scheduler must still wake up so
    // `update_overlay_animations` removes it instead of leaking a blocking
    // overlay until an unrelated event arrives.
    tree.close_overlay("instant-close");
    assert!(
        tree.has_pending_overlay_animation(),
        "closing overlay at progress 0.0 must still request removal tick"
    );

    tree.update_overlay_animations(0.016);
    assert_eq!(tree.overlay_count(), 0);
    assert!(!tree.has_pending_overlay_animation());
}

// === Resolver overlay exit animation ===

/// Test resolver that declares a mutable set of overlay keys, so a test can add
/// or remove declarations between layouts and observe the exit-animation
/// reconciliation. Each `resolve` rebuilds a fresh layer per declared key — the
/// real resolvers (sheets/drawers/modals) rebuild every frame too.
struct ToggleResolver {
    declared: std::rc::Rc<std::cell::RefCell<Vec<&'static str>>>,
}
impl crate::layout::OverlayResolver for ToggleResolver {
    fn resolve(
        &self,
        _tree: &ViewTree,
        _measurer: &mut dyn TextMeasurer,
        _viewport: (f32, f32),
    ) -> Vec<crate::layout::OverlayLayer> {
        self.declared
            .borrow()
            .iter()
            .map(|k| crate::layout::OverlayLayer::new(*k, ViewTree::new(View::new()).unwrap()))
            .collect()
    }
}

#[test]
fn resolver_overlay_exit_animates_then_removes() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let declared = Rc::new(RefCell::new(vec!["sheet"]));
    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay_resolver(Some(Box::new(ToggleResolver {
        declared: declared.clone(),
    })));
    let mut measurer = MockMeasurer;

    // Declared: present and open.
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert!(tree.overlays().any(|o| o.key == "sheet" && !o.is_closing));

    // Settle the entry so the exit has a real 1 -> 0 to animate.
    for _ in 0..300 {
        tree.update_overlay_animations(0.016);
    }
    assert!(
        tree.overlays()
            .find(|o| o.key == "sheet")
            .unwrap()
            .animation_progress
            > 0.99
    );

    // Undeclare: the next layout marks it closing and KEEPS it (with its frozen
    // tree), rather than dropping it the same frame.
    declared.borrow_mut().clear();
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    {
        let o = tree
            .overlays()
            .find(|o| o.key == "sheet")
            .expect("undeclared resolver overlay is retained for its exit");
        assert!(o.is_closing, "marked closing, not dropped");
        assert!(
            o.animation_progress > 0.5,
            "exit starts from rest, not a jump to 0"
        );
    }

    // It survives further layouts while still undeclared (its key has left
    // resolver_overlay_keys, so the retain must keep it via is_closing).
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert!(tree.overlays().any(|o| o.key == "sheet" && o.is_closing));

    // Ticking the exit to rest removes it.
    for _ in 0..300 {
        tree.update_overlay_animations(0.016);
    }
    assert!(
        tree.overlays().all(|o| o.key != "sheet"),
        "settled exit removes the overlay"
    );
}

#[test]
fn resolver_overlay_reshow_mid_exit_cancels_close() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let declared = Rc::new(RefCell::new(vec!["sheet"]));
    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay_resolver(Some(Box::new(ToggleResolver {
        declared: declared.clone(),
    })));
    let mut measurer = MockMeasurer;

    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    for _ in 0..300 {
        tree.update_overlay_animations(0.016);
    }

    // Begin the exit, then advance it partway.
    declared.borrow_mut().clear();
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    for _ in 0..3 {
        tree.update_overlay_animations(0.016);
    }
    let mid = tree
        .overlays()
        .find(|o| o.key == "sheet")
        .expect("still mid-exit")
        .animation_progress;
    assert!(mid < 1.0, "exit is underway (progress {mid})");

    // Re-declare mid-exit: the next layout cancels the close.
    declared.borrow_mut().push("sheet");
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert!(
        tree.overlays().any(|o| o.key == "sheet" && !o.is_closing),
        "re-declared overlay cancels its close"
    );

    // And springs back to fully open from the mid-exit position.
    for _ in 0..300 {
        tree.update_overlay_animations(0.016);
    }
    assert!(
        tree.overlays()
            .find(|o| o.key == "sheet")
            .unwrap()
            .animation_progress
            > 0.99
    );
}

#[test]
fn resolver_overlays_exit_independently() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let declared = Rc::new(RefCell::new(vec!["sheet", "modal"]));
    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_overlay_resolver(Some(Box::new(ToggleResolver {
        declared: declared.clone(),
    })));
    let mut measurer = MockMeasurer;

    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    for _ in 0..300 {
        tree.update_overlay_animations(0.016);
    }

    // Dismiss only "sheet"; "modal" stays declared.
    declared.borrow_mut().retain(|k| *k == "modal");
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert!(
        tree.overlays().any(|o| o.key == "sheet" && o.is_closing),
        "dismissed overlay closes"
    );
    assert!(
        tree.overlays().any(|o| o.key == "modal" && !o.is_closing),
        "the other overlay is untouched"
    );

    // Only the dismissed one is removed when its exit settles.
    for _ in 0..300 {
        tree.update_overlay_animations(0.016);
    }
    let keys: Vec<_> = tree.overlays().map(|o| o.key.clone()).collect();
    assert_eq!(keys, vec!["modal".to_string()]);
}

#[test]
fn resolved_overlay_keep_preserves_existing_tree_and_still_exits_when_undeclared() {
    use crate::layout::ResolvedOverlay;
    use std::cell::Cell;
    use std::rc::Rc;

    struct KeepingResolver {
        open: Rc<Cell<bool>>,
        builds: Rc<Cell<usize>>,
        built_once: Cell<bool>,
    }

    impl OverlayResolver for KeepingResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _measurer: &mut dyn TextMeasurer,
            _viewport: (f32, f32),
        ) -> Vec<OverlayLayer> {
            Vec::new()
        }

        fn resolve_entries(
            &self,
            tree: &ViewTree,
            _measurer: &mut dyn TextMeasurer,
            _viewport: (f32, f32),
        ) -> Vec<ResolvedOverlay> {
            if !self.open.get() {
                self.built_once.set(false);
                return Vec::new();
            }
            if self.built_once.get() && tree.overlay("modal").is_some_and(|o| !o.is_closing) {
                return vec![ResolvedOverlay::Keep("modal".to_string())];
            }
            self.builds.set(self.builds.get() + 1);
            self.built_once.set(true);
            let mut ov = ViewTree::new(
                View::new()
                    .key("modal-root")
                    .style(Style::new().width(200.0).height(100.0)),
            )
            .unwrap();
            ov.compute_layout(200.0, 100.0).unwrap();
            vec![ResolvedOverlay::replace(OverlayLayer::new("modal", ov))]
        }
    }

    let open = Rc::new(Cell::new(true));
    let builds = Rc::new(Cell::new(0));
    let mut tree =
        ViewTree::new(View::new().style(Style::new().width(800.0).height(600.0))).unwrap();
    tree.set_overlay_resolver(Some(Box::new(KeepingResolver {
        open: Rc::clone(&open),
        builds: Rc::clone(&builds),
        built_once: Cell::new(false),
    })));
    let mut measurer = MockMeasurer;
    let mut ctx = crate::layout::InteractionContext::new();

    ctx.layout_frame(&mut tree, 800.0, 600.0, 0.016, &mut measurer)
        .unwrap();
    assert_eq!(builds.get(), 1);
    let root_id_first = tree.overlay("modal").unwrap().tree.root().id();

    // Subsequent frames keep the exact same overlay tree without rebuilding.
    ctx.layout_frame(&mut tree, 800.0, 600.0, 0.016, &mut measurer)
        .unwrap();
    assert_eq!(builds.get(), 1);
    assert_eq!(
        tree.overlay("modal").unwrap().tree.root().id(),
        root_id_first
    );

    // Undeclaring transitions the kept overlay into exit animation.
    open.set(false);
    ctx.layout_frame(&mut tree, 800.0, 600.0, 0.016, &mut measurer)
        .unwrap();
    assert!(tree.overlay("modal").is_some_and(|o| o.is_closing));
}

#[test]
fn hit_test_overlay_aware_respects_blocking_and_content_hit_test() {
    let main_btn = View::new()
        .key("top-btn")
        .style(Style::new().width(100.0).height(40.0));
    let main_btn_id = main_btn.id();
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(main_btn);
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // No overlays: point on main button hits main tree.
    assert_eq!(
        tree.hit_test_overlay_aware(50.0, 20.0),
        Some((None, main_btn_id))
    );

    // Non-blocking, content-hit-tested overlay (like a toast stack) with content
    // away from (50, 20) passes through to the main button, while its own card hits.
    let toast_card = View::new()
        .key("toast")
        .style(Style::new().width(120.0).height(40.0).margin_left(600.0));
    let toast_card_id = toast_card.id();
    let toast_root = View::new()
        .style(
            Style::new()
                .width(800.0)
                .height(600.0)
                .pointer_events(false),
        )
        .child(toast_card);
    let mut toast_tree = ViewTree::new(toast_root).unwrap();
    toast_tree.compute_layout(800.0, 600.0).unwrap();
    tree.set_overlay(
        OverlayLayer::new("toasts", toast_tree)
            .blocks_pointer(false)
            .hit_test_content(true),
    );
    assert_eq!(
        tree.hit_test_overlay_aware(50.0, 20.0),
        Some((None, main_btn_id)),
        "empty space in a content-hit-tested non-blocking overlay falls through"
    );
    assert_eq!(
        tree.hit_test_overlay_aware(640.0, 20.0),
        Some((Some("toasts"), toast_card_id)),
        "content inside a non-blocking overlay owns hits above the main tree"
    );

    // Blocking modal centered at (300, 200) intercepts the scrim at (50, 20)
    // and routes hits inside (300..500, 200..320) to its own tree.
    let modal_btn = View::new()
        .key("modal-btn")
        .style(Style::new().width(200.0).height(120.0));
    let modal_btn_id = modal_btn.id();
    let mut modal_tree = ViewTree::new(modal_btn).unwrap();
    modal_tree.compute_layout(200.0, 120.0).unwrap();
    modal_tree.set_transform(RenderTransform::with_offset(300.0, 200.0));
    tree.set_overlay(OverlayLayer::new("modal", modal_tree).blocks_pointer(true));

    assert_eq!(
        tree.hit_test_overlay_aware(50.0, 20.0),
        None,
        "blocking modal scrim must occlude main-tree views behind it"
    );
    assert_eq!(
        tree.hit_test_overlay_aware(350.0, 250.0),
        Some((Some("modal"), modal_btn_id)),
        "point inside blocking modal must resolve to the modal's view"
    );
}

#[test]
fn pointer_move_and_cursor_left_drive_overlay_aware_resolver_hover() {
    use crate::api::events::{PointerEvent, PointerEventKind};
    use crate::layout::{InteractionContext, OverlayResolver};
    use std::cell::RefCell;
    use std::rc::Rc;

    type TargetLog = Rc<RefCell<Vec<(Option<String>, Option<crate::api::ViewId>)>>>;

    struct RecordingResolver {
        targets: TargetLog,
    }

    impl OverlayResolver for RecordingResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _measurer: &mut dyn crate::layout::TextMeasurer,
            _viewport: (f32, f32),
        ) -> Vec<OverlayLayer> {
            Vec::new()
        }

        fn set_hovered(&self, overlay_key: Option<&str>, view_id: Option<crate::api::ViewId>) {
            self.targets
                .borrow_mut()
                .push((overlay_key.map(str::to_owned), view_id));
        }
    }

    let targets: TargetLog = Rc::new(RefCell::new(Vec::new()));

    let top_btn = View::new()
        .key("top-btn")
        .style(Style::new().width(100.0).height(40.0));
    let top_btn_id = top_btn.id();
    let root = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(top_btn);
    let mut tree = ViewTree::new(root).unwrap();
    tree.set_overlay_resolver(Some(Box::new(RecordingResolver {
        targets: Rc::clone(&targets),
    })));
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();

    let mut ctx = InteractionContext::new();

    // Moving over the main button sends (None, Some(top_btn_id)).
    tree.handle_pointer_event(
        &mut ctx,
        PointerEvent::new(50.0, 20.0),
        PointerEventKind::Move,
    );
    assert_eq!(targets.borrow().last(), Some(&(None, Some(top_btn_id))));

    // Adding a blocking modal while the cursor stays parked at (50, 20)
    // immediately clears hover during pending overlay layout.
    let modal_btn = View::new()
        .key("modal-btn")
        .style(Style::new().width(200.0).height(120.0));
    let modal_btn_id = modal_btn.id();
    let mut modal_tree = ViewTree::new(modal_btn).unwrap();
    modal_tree.set_transform(RenderTransform::with_offset(300.0, 200.0));
    tree.set_overlay(OverlayLayer::new("modal", modal_tree).blocks_pointer(true));
    tree.layout_pending_overlays_with_text(800.0, 600.0, &mut measurer)
        .unwrap();
    assert_eq!(
        targets.borrow().last(),
        Some(&(None, None)),
        "opening a blocking modal under a stationary cursor must clear resolver hover"
    );

    // Moving over the scrim above the top button keeps hover cleared.
    tree.handle_pointer_event(
        &mut ctx,
        PointerEvent::new(60.0, 20.0),
        PointerEventKind::Move,
    );
    assert_eq!(targets.borrow().last(), Some(&(None, None)));

    // Moving inside the modal reports the modal key and view ID.
    tree.handle_pointer_event(
        &mut ctx,
        PointerEvent::new(350.0, 250.0),
        PointerEventKind::Move,
    );
    assert_eq!(
        targets.borrow().last(),
        Some(&(Some("modal".to_owned()), Some(modal_btn_id)))
    );

    // CursorLeft clears both interaction hover and resolver hover.
    let left_event = winit::event::WindowEvent::CursorLeft {
        device_id: winit::event::DeviceId::dummy(),
    };
    tree.handle_window_event(&mut ctx, &left_event);
    assert_eq!(ctx.hovered(), None);
    assert_eq!(targets.borrow().last(), Some(&(None, None)));

    // Removing the modal restores unoccluded main-tree hover tracking.
    tree.remove_overlay("modal");
    tree.handle_pointer_event(
        &mut ctx,
        PointerEvent::new(50.0, 20.0),
        PointerEventKind::Move,
    );
    assert_eq!(targets.borrow().last(), Some(&(None, Some(top_btn_id))));
}

#[test]
fn layout_frame_resyncs_resolver_hover_before_resolve_across_subtree_rebuilds() {
    use crate::api::events::{PointerEvent, PointerEventKind};
    use crate::layout::{InteractionContext, OverlayResolver};
    use std::cell::RefCell;
    use std::rc::Rc;

    struct HoverTooltipResolver {
        hovered: RefCell<Option<(Option<String>, crate::api::ViewId)>>,
        seen_in_resolve: Rc<RefCell<Vec<Option<crate::api::ViewId>>>>,
    }

    impl OverlayResolver for HoverTooltipResolver {
        fn resolve(
            &self,
            tree: &ViewTree,
            _measurer: &mut dyn crate::layout::TextMeasurer,
            _viewport: (f32, f32),
        ) -> Vec<OverlayLayer> {
            let live_main_id = self
                .hovered
                .borrow()
                .as_ref()
                .and_then(|(ov, id)| ov.is_none().then_some(*id));
            self.seen_in_resolve.borrow_mut().push(live_main_id);

            let hovered_tip = live_main_id.is_some_and(|id| {
                tree.view_at(id)
                    .and_then(View::get_key)
                    .is_some_and(|k| k == "tip-btn")
            });
            if hovered_tip {
                let tip_view = View::new()
                    .key("tip-body")
                    .style(Style::new().width(80.0).height(24.0).inert());
                let tip_tree = ViewTree::new(tip_view).unwrap();
                vec![
                    OverlayLayer::new("tip-btn", tip_tree)
                        .blocks_pointer(false)
                        .hit_test_content(true),
                ]
            } else {
                Vec::new()
            }
        }

        fn set_hovered(&self, overlay_key: Option<&str>, view_id: Option<crate::api::ViewId>) {
            *self.hovered.borrow_mut() = view_id.map(|id| (overlay_key.map(str::to_owned), id));
        }
    }

    let make_host = || {
        let btn = View::new()
            .key("tip-btn")
            .style(Style::new().width(100.0).height(40.0));
        let btn_id = btn.id();
        let host = View::new()
            .key("host")
            .style(Style::new().width(200.0).height(100.0))
            .child(btn);
        (host, btn_id)
    };

    let seen_in_resolve = Rc::new(RefCell::new(Vec::new()));
    let (host0, btn_id0) = make_host();
    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(host0);
    let mut tree = ViewTree::new(root).unwrap();
    tree.set_overlay_resolver(Some(Box::new(HoverTooltipResolver {
        hovered: RefCell::new(None),
        seen_in_resolve: Rc::clone(&seen_in_resolve),
    })));
    let mut ctx = InteractionContext::new();
    let mut measurer = MockMeasurer;

    ctx.layout_frame(&mut tree, 400.0, 300.0, 0.016, &mut measurer)
        .unwrap();
    assert!(tree.overlay("tip-btn").is_none());

    // Park the pointer over `tip-btn` and open its tooltip.
    tree.handle_pointer_event(
        &mut ctx,
        PointerEvent::new(50.0, 20.0),
        PointerEventKind::Move,
    );
    ctx.layout_frame(&mut tree, 400.0, 300.0, 0.016, &mut measurer)
        .unwrap();
    assert_eq!(
        seen_in_resolve.borrow().last().copied(),
        Some(Some(btn_id0))
    );
    assert!(tree.overlay("tip-btn").is_some_and(|o| !o.is_closing));

    // Repeatedly rebuild the hovered subtree (fresh ViewIds each frame) with no
    // further pointer events; the resolver must see each new ViewId before
    // resolving overlays so the tooltip never flickers or resets.
    for _ in 0..3 {
        let (next_host, next_btn_id) = make_host();
        tree.patch_subtree("host", next_host).unwrap();
        ctx.layout_frame(&mut tree, 400.0, 300.0, 0.016, &mut measurer)
            .unwrap();
        assert_eq!(
            seen_in_resolve.borrow().last().copied(),
            Some(Some(next_btn_id)),
            "resolve must see the rebuilt ViewId on the same frame"
        );
        assert!(
            tree.overlay("tip-btn").is_some_and(|o| !o.is_closing),
            "tooltip overlay must stay open across subtree rebuilds"
        );
    }

    // Replacing the entire root via `set_root` and using `compute_layout_with_text`
    // directly must preserve the same pre-resolve hover sync invariant.
    let (final_host, final_btn_id) = make_host();
    let final_root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(final_host);
    tree.set_root(final_root).unwrap();
    tree.compute_layout_with_text(400.0, 300.0, &mut measurer)
        .unwrap();
    assert_eq!(
        seen_in_resolve.borrow().last().copied(),
        Some(Some(final_btn_id)),
        "compute_layout_with_text must sync resolver hover before resolving overlays"
    );
    assert!(tree.overlay("tip-btn").is_some_and(|o| !o.is_closing));
}

#[test]
fn layout_frame_syncs_resolver_hover_after_overlay_opens_and_closes() {
    use crate::api::events::{PointerEvent, PointerEventKind};
    use crate::layout::{InteractionContext, OverlayResolver};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    type HoverTarget = (Option<String>, Option<crate::api::ViewId>);

    struct ToggleModalResolver {
        modal_open: Rc<Cell<bool>>,
        modal_btn_id: Rc<Cell<Option<crate::api::ViewId>>>,
        last_hovered: Rc<RefCell<Option<HoverTarget>>>,
    }

    impl OverlayResolver for ToggleModalResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _measurer: &mut dyn crate::layout::TextMeasurer,
            _viewport: (f32, f32),
        ) -> Vec<OverlayLayer> {
            if !self.modal_open.get() {
                self.modal_btn_id.set(None);
                return Vec::new();
            }
            let modal_btn = View::new()
                .key("modal-btn")
                .style(Style::new().width(160.0).height(100.0));
            self.modal_btn_id.set(Some(modal_btn.id()));
            let mut modal_tree = ViewTree::new(modal_btn).unwrap();
            modal_tree.set_transform(RenderTransform::with_offset(200.0, 120.0));
            vec![OverlayLayer::new("modal", modal_tree).blocks_pointer(true)]
        }

        fn set_hovered(&self, overlay_key: Option<&str>, view_id: Option<crate::api::ViewId>) {
            *self.last_hovered.borrow_mut() = Some((overlay_key.map(str::to_owned), view_id));
        }
    }

    let modal_open = Rc::new(Cell::new(false));
    let modal_btn_id = Rc::new(Cell::new(None));
    let last_hovered = Rc::new(RefCell::new(None));

    let bg = View::new()
        .key("bg")
        .style(Style::new().width(400.0).height(300.0));
    let bg_id = bg.id();
    let mut tree = ViewTree::new(bg).unwrap();
    tree.set_overlay_resolver(Some(Box::new(ToggleModalResolver {
        modal_open: Rc::clone(&modal_open),
        modal_btn_id: Rc::clone(&modal_btn_id),
        last_hovered: Rc::clone(&last_hovered),
    })));
    let mut ctx = InteractionContext::new();
    let mut measurer = MockMeasurer;

    ctx.layout_frame(&mut tree, 400.0, 300.0, 0.016, &mut measurer)
        .unwrap();

    // Park pointer inside the future modal's bounds (240, 160).
    tree.handle_pointer_event(
        &mut ctx,
        PointerEvent::new(240.0, 160.0),
        PointerEventKind::Move,
    );
    assert_eq!(*last_hovered.borrow(), Some((None, Some(bg_id))));

    // Open the blocking modal without moving the cursor: post-layout sync must
    // immediately retarget resolver hover to the newly laid-out modal button.
    modal_open.set(true);
    ctx.layout_frame(&mut tree, 400.0, 300.0, 0.016, &mut measurer)
        .unwrap();
    let live_modal_btn = modal_btn_id.get().expect("modal opened");
    assert_eq!(
        *last_hovered.borrow(),
        Some((Some("modal".to_owned()), Some(live_modal_btn))),
        "opening an overlay under a stationary cursor must retarget hover during layout_frame"
    );

    // Close the modal (and settle its exit): once removed, post-layout sync
    // must restore hover to the uncovered main-tree view without a mouse move.
    modal_open.set(false);
    for _ in 0..120 {
        tree.update_overlay_animations(0.016);
        ctx.layout_frame(&mut tree, 400.0, 300.0, 0.016, &mut measurer)
            .unwrap();
        if tree.overlay("modal").is_none() {
            break;
        }
    }
    assert!(tree.overlay("modal").is_none());
    assert_eq!(
        *last_hovered.borrow(),
        Some((None, Some(bg_id))),
        "closing an overlay under a stationary cursor must restore main-tree hover"
    );
}

// === Alpha Mask Tests ===

#[test]
fn alpha_mask_region_created_from_style() {
    use crate::api::Shape;

    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .alpha_mask(Shape::Ellipse)
                .alpha_mask_feather(4.0),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::RED),
            ),
        );

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let groups = tree.generate_clipped_quads();
    // The child quad should be in a group with an alpha mask
    let masked = groups.iter().any(|g| g.alpha_mask.is_some());
    assert!(masked, "Expected at least one group with alpha mask");

    let mask_group = groups.iter().find(|g| g.alpha_mask.is_some()).unwrap();
    let mask = mask_group.alpha_mask.as_ref().unwrap();
    assert_eq!(mask.shape, Shape::Ellipse);
    assert!((mask.feather - 4.0).abs() < f32::EPSILON);
    assert!((mask.bounds[2] - 200.0).abs() < f32::EPSILON); // width
    assert!((mask.bounds[3] - 200.0).abs() < f32::EPSILON); // height
}

#[test]
fn alpha_mask_not_set_when_style_has_no_mask() {
    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .background(Color::WHITE),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::RED),
            ),
        );

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let groups = tree.generate_clipped_quads();
    let masked = groups.iter().any(|g| g.alpha_mask.is_some());
    assert!(
        !masked,
        "No group should have alpha mask when style has none"
    );
}

#[test]
fn alpha_mask_groups_children_separately() {
    use crate::api::Shape;

    // Parent with alpha mask, two children
    let root = View::new()
        .style(
            Style::new()
                .width(300.0)
                .height(300.0)
                .alpha_mask(Shape::Ellipse)
                .column(),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::RED),
            ),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::BLUE),
            ),
        );

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let groups = tree.generate_clipped_quads();
    // Both children should be in the same alpha-masked group
    let mask_group = groups.iter().find(|g| g.alpha_mask.is_some());
    assert!(mask_group.is_some());
    assert_eq!(mask_group.unwrap().quads.len(), 2);
}

#[test]
fn alpha_mask_preserves_corner_radii() {
    use crate::api::Shape;

    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .corner_radii([
                    Radius::Px(10.0),
                    Radius::Px(20.0),
                    Radius::Px(30.0),
                    Radius::Px(40.0),
                ])
                .alpha_mask(Shape::RoundedRect),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::RED),
            ),
        );

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let groups = tree.generate_clipped_quads();
    let mask_group = groups.iter().find(|g| g.alpha_mask.is_some()).unwrap();
    let mask = mask_group.alpha_mask.as_ref().unwrap();
    assert_eq!(mask.corner_radii, [10.0, 20.0, 30.0, 40.0]);
}

/// The overflow:hidden auto-promoted mask carries CSS-normalized radii: on a
/// 100×40 box, [96, 96, 24, 24] oversubscribes the side edges (96 + 24 over
/// 40) and scales by 1/3 to [32, 32, 8, 8] — the same shape the quad fill
/// renders, so the clip hugs the fill exactly.
#[test]
fn alpha_mask_normalizes_over_half_corner_radii() {
    let root = View::new()
        .style(
            Style::new()
                .width(100.0)
                .height(40.0)
                .corner_radii([
                    Radius::Px(96.0),
                    Radius::Px(96.0),
                    Radius::Px(24.0),
                    Radius::Px(24.0),
                ])
                .overflow(crate::api::Overflow::Hidden),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::RED),
            ),
        );

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let groups = tree.generate_clipped_quads();
    let mask_group = groups.iter().find(|g| g.alpha_mask.is_some()).unwrap();
    let mask = mask_group.alpha_mask.as_ref().unwrap();
    for (actual, expected) in mask.corner_radii.iter().zip([32.0, 32.0, 8.0, 8.0]) {
        assert!(
            (actual - expected).abs() < 1e-3,
            "mask radii {:?} should be CSS-normalized to [32, 32, 8, 8]",
            mask.corner_radii
        );
    }
}

#[test]
fn alpha_mask_default_feather() {
    use crate::api::Shape;

    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .alpha_mask(Shape::Ellipse),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::RED),
            ),
        );

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(800.0, 600.0).unwrap();

    let groups = tree.generate_clipped_quads();
    let mask = groups
        .iter()
        .find(|g| g.alpha_mask.is_some())
        .unwrap()
        .alpha_mask
        .as_ref()
        .unwrap();
    // Default feather is 1.0
    assert!((mask.feather - 1.0).abs() < f32::EPSILON);
}

#[test]
fn view_alpha_mask_convenience_method() {
    use crate::api::Shape;

    let view = View::new()
        .alpha_mask(Shape::Ellipse)
        .alpha_mask_feather(6.0);

    assert_eq!(view.style.alpha_mask_ref(), Some(&Shape::Ellipse));
    assert!((view.style.alpha_mask_feather_val() - 6.0).abs() < f32::EPSILON);
}

#[test]
fn overlay_descends_from_handles_deep_nesting_and_cycles() {
    let mut tree = ViewTree::new(View::new()).expect("tree");

    // Build a 20-level deep overlay chain (past the former 16-hop limit).
    let root_overlay = OverlayLayer::new("level-0", ViewTree::new(View::new()).expect("o0"));
    tree.set_overlay(root_overlay);
    for depth in 1..=20 {
        let layer = OverlayLayer::new(
            format!("level-{depth}"),
            ViewTree::new(View::new()).expect("overlay"),
        )
        .parent(format!("level-{}", depth - 1));
        tree.set_overlay(layer);
    }

    // A new sibling attached to level-0 must insert AFTER level-20 (end of
    // level-0's whole descendant subtree), never underneath level-17..level-20.
    let sibling = OverlayLayer::new("level-0-sibling", ViewTree::new(View::new()).expect("sib"))
        .parent("level-0");
    tree.set_overlay(sibling);
    let keys: Vec<&str> = tree.overlays().map(|o| o.key.as_str()).collect();
    let idx_deep = keys
        .iter()
        .position(|&k| k == "level-20")
        .expect("level-20");
    let idx_sib = keys
        .iter()
        .position(|&k| k == "level-0-sibling")
        .expect("sibling");
    assert!(
        idx_sib > idx_deep,
        "sibling attached to level-0 must paint above level-20 (got order {keys:?})"
    );

    // A parent cycle (`a -> b -> a`, formed by reparenting `a` onto its child
    // `b`) must still terminate cleanly without hanging.
    let mut cyc = ViewTree::new(View::new()).expect("cyc");
    cyc.set_overlay(OverlayLayer::new(
        "a",
        ViewTree::new(View::new()).expect("a"),
    ));
    cyc.set_overlay(OverlayLayer::new("b", ViewTree::new(View::new()).expect("b")).parent("a"));
    cyc.set_overlay(OverlayLayer::new("a", ViewTree::new(View::new()).expect("a")).parent("b"));
    cyc.set_overlay(OverlayLayer::new("c", ViewTree::new(View::new()).expect("c")).parent("a"));
    assert_eq!(cyc.overlays().count(), 3);
}
