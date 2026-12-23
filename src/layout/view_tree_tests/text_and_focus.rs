use super::*;

// === Text Layout Tests ===

#[test]
fn view_tree_text_min_size_prevents_shrinking() {
    // Simulates button with text that should not wrap
    // Text "Secondary" at font_size 14 = 9 chars * 14 * 0.6 = 75.6px
    // With padding 16px on each side = 75.6 + 32 = 107.6px min width
    let button = View::new()
        .style(
            Style::new()
                .height(36.0)
                .padding_edges(
                    Space::Px(8.0),
                    Space::Px(16.0),
                    Space::Px(8.0),
                    Space::Px(16.0),
                )
                .flex_shrink(0.0)
                .background(Color::WHITE),
        )
        .text("Secondary")
        .font_size(14.0);

    let button_id = button.id();

    // Put button in a narrow container (50px) that would force shrinking
    let root = View::new()
        .style(Style::new().width(50.0).height(100.0))
        .child(button);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(50.0, 100.0, &mut measurer)
        .unwrap();

    // Get button bounds - should NOT be shrunk below text width + padding
    let bounds = tree
        .get_bounds(button_id)
        .expect("button should have bounds");
    let expected_min_width = 9.0 * 14.0 * 0.6 + 32.0; // text_width + padding

    assert!(
        bounds.width >= expected_min_width,
        "Button width {} should be >= min_size {} (text_width + padding). \
         min_size from text measurement should prevent shrinking below text width.",
        bounds.width,
        expected_min_width
    );
}

/// Lays `label` out as the second child of a row of `row_width`, after a
/// fixed 100 px sibling, and returns the label's width.
fn truncating_label_width_in_row(label: View, row_width: f32) -> f32 {
    let id = label.id();
    let root = View::new()
        .style(
            Style::new()
                .row()
                .gap(Space::Px(0.0))
                .width(row_width)
                .height(40.0),
        )
        .child(View::new().style(Style::new().width(100.0).flex_shrink(0.0)))
        .child(label);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout_with_text(row_width, 40.0, &mut MockMeasurer)
        .expect("layout");
    tree.get_bounds(id).expect("bounds").width
}

#[test]
fn truncating_label_takes_its_explicit_width() {
    // 10 chars * 24 * 0.6 = 144 px of text in a 100 px label.
    let label = View::new()
        .style(Style::new().width(100.0).height(40.0))
        .text("abcdefghij")
        .font_size(24.0)
        .truncate();
    let id = label.id();
    let mut tree = ViewTree::new(View::new().child(label)).expect("tree");
    tree.compute_layout_with_text(800.0, 600.0, &mut MockMeasurer)
        .expect("layout");
    assert_eq!(tree.get_bounds(id).expect("bounds").width, 100.0);
}

#[test]
fn truncating_label_shrinks_in_a_row_and_hugs_with_room() {
    // 10 chars * 10 * 0.6 = 60 px of text.
    let label = || View::new().text("abcdefghij").font_size(10.0).truncate();
    assert_eq!(truncating_label_width_in_row(label(), 150.0), 50.0);
    assert_eq!(truncating_label_width_in_row(label(), 400.0), 60.0);
    assert_eq!(
        truncating_label_width_in_row(label().style(Style::new().flex_shrink(0.0)), 150.0),
        60.0,
        "flex_shrink(0) keeps a truncating label at its text"
    );
}

#[test]
fn truncating_label_emptied_on_rebuild_drops_its_measured_width() {
    let row = |text: &str| {
        View::new().style(Style::new().row().height(40.0)).child(
            View::new()
                .key("label")
                .text(text)
                .font_size(10.0)
                .truncate(),
        )
    };
    let mut tree = ViewTree::new(row("abcdefghij")).expect("tree");
    tree.compute_layout_with_text(400.0, 40.0, &mut MockMeasurer)
        .expect("layout");
    let width = |tree: &ViewTree| {
        let id = tree.root().children[0].id();
        tree.get_bounds(id).expect("bounds").width
    };
    assert_eq!(width(&tree), 60.0);

    tree.set_root(row("")).expect("set root");
    tree.compute_layout_with_text(400.0, 40.0, &mut MockMeasurer)
        .expect("layout");
    assert_eq!(width(&tree), 0.0);
}

#[test]
fn view_tree_text_positioned_width_matches_content_area() {
    // When min_size is honored, content_width should be >= text_width
    // Therefore positioned text width should equal text_width (not clamped)
    let button = View::new()
        .style(
            Style::new()
                .height(36.0)
                .padding_edges(
                    Space::Px(8.0),
                    Space::Px(16.0),
                    Space::Px(8.0),
                    Space::Px(16.0),
                )
                .background(Color::WHITE),
        )
        .text("Secondary")
        .text_overflow(crate::api::TextOverflow::Clip)
        .font_size(14.0);

    let button_id = button.id();

    // Container large enough to fit the button
    let root = View::new()
        .style(Style::new().width(200.0).height(100.0))
        .child(button);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(200.0, 100.0, &mut measurer)
        .unwrap();

    let text_items = tree.generate_positioned_text(None);
    let positioned = text_items.iter().find(|t| t.view_id == button_id);
    assert!(
        positioned.is_some(),
        "should have positioned text for button"
    );

    let positioned = positioned.unwrap();
    let expected_text_width = 9.0 * 14.0 * 0.6; // "Secondary" = 9 chars

    assert_eq!(
        positioned.width, expected_text_width,
        "Positioned text width should equal measured text width, not clamped to content_width"
    );
}

#[test]
fn own_style_text_color_applies_without_interaction_state() {
    // A view's own Style::text_color must color its own text in the
    // stateless walk (Frame::view_tree → generate_positioned_text(None)),
    // exactly as it does in the animated and clipped-scene walks. It ranks
    // above TextContent::color, matching the effective-style precedence.
    let styled_only = View::new()
        .text("styled")
        .font_size(14.0)
        .with_style(|s| s.text_color(Color::WHITE));
    let styled_and_tc = View::new()
        .text("both")
        .font_size(14.0)
        .text_color(Color::srgb(1.0, 0.0, 0.0))
        .with_style(|s| s.text_color(Color::WHITE));
    let tc_only = View::new()
        .text("tc")
        .font_size(14.0)
        .text_color(Color::srgb(0.0, 1.0, 0.0));
    let styled_id = styled_only.id();
    let both_id = styled_and_tc.id();
    let tc_id = tc_only.id();

    let root = View::new()
        .style(Style::new().width(300.0).height(120.0))
        .child(styled_only)
        .child(styled_and_tc)
        .child(tc_only);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(300.0, 120.0, &mut measurer)
        .unwrap();

    let find = |items: &[PositionedText], id| {
        items
            .iter()
            .find(|t| t.view_id == id)
            .expect("positioned text")
            .color
    };

    let stateless = tree.generate_positioned_text(None);
    assert_eq!(find(&stateless, styled_id), [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(find(&stateless, both_id), [1.0, 1.0, 1.0, 1.0]);
    let tc_color = find(&stateless, tc_id);
    assert!(tc_color[1] > 0.9 && tc_color[0] < 0.1);

    // Parity: the animated walk resolves the same colors.
    let state = InteractionContext::new();
    let animated = tree.generate_positioned_text(Some(&state));
    assert_eq!(find(&animated, styled_id), find(&stateless, styled_id));
    assert_eq!(find(&animated, both_id), find(&stateless, both_id));
    assert_eq!(find(&animated, tc_id), find(&stateless, tc_id));
}

#[test]
fn view_text_color_inherits_css_style_to_descendants() {
    let inherited_child = View::new().text("inherited").font_size(14.0);
    let override_child = View::new()
        .text("overridden")
        .font_size(14.0)
        .text_color(Color::BLUE);
    let inherited_id = inherited_child.id();
    let override_id = override_child.id();

    let parent = View::new()
        .text_color(Color::GREEN)
        .style(Style::new().width(300.0).height(120.0))
        .child(inherited_child)
        .child(override_child);
    assert!(parent.text_content().is_none());

    let mut tree = ViewTree::new(parent).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(300.0, 120.0, &mut measurer)
        .unwrap();

    let items = tree.generate_positioned_text(None);
    let find = |id| {
        items
            .iter()
            .find(|t| t.view_id == id)
            .expect("positioned text")
            .color
    };
    assert_eq!(find(inherited_id), Color::GREEN.to_linear_rgba());
    assert_eq!(find(override_id), Color::BLUE.to_linear_rgba());
}

#[test]
fn text_scalable_flag_reaches_positioned_text() {
    // View::text_scalable() must survive layout and land on PositionedText —
    // the compositor partitions its SDF lane on exactly this field.
    let scalable_label = View::new().text("Sharp").font_size(20.0).text_scalable();
    let raster_label = View::new().text("Soft").font_size(20.0);
    let scalable_id = scalable_label.id();
    let raster_id = raster_label.id();

    let root = View::new()
        .style(Style::new().width(300.0).height(100.0))
        .child(scalable_label)
        .child(raster_label);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(300.0, 100.0, &mut measurer)
        .unwrap();

    let text_items = tree.generate_positioned_text(None);
    let scalable = text_items
        .iter()
        .find(|t| t.view_id == scalable_id)
        .expect("scalable label should produce positioned text");
    let raster = text_items
        .iter()
        .find(|t| t.view_id == raster_id)
        .expect("raster label should produce positioned text");

    assert!(scalable.scalable);
    assert!(!raster.scalable);
}

#[test]
fn view_tree_multiple_buttons_in_row_respect_min_size() {
    // Simulates multiple buttons in an hstack where total min_size exceeds container
    // This is the exact scenario from the bug report

    // Create buttons with different text lengths
    let btn1 = View::new()
        .style(
            Style::new()
                .height(36.0)
                .padding_edges(
                    Space::Px(8.0),
                    Space::Px(16.0),
                    Space::Px(8.0),
                    Space::Px(16.0),
                )
                .background(Color::WHITE),
        )
        .text("Secondary")
        .font_size(14.0);
    let btn1_id = btn1.id();

    let btn2 = View::new()
        .style(
            Style::new()
                .height(36.0)
                .padding_edges(
                    Space::Px(8.0),
                    Space::Px(16.0),
                    Space::Px(8.0),
                    Space::Px(16.0),
                )
                .background(Color::WHITE),
        )
        .text("Danger")
        .font_size(14.0);
    let btn2_id = btn2.id();

    // HStack with gap
    let hstack = View::new()
        .style(Style::new().row().gap(Space::Px(12.0)))
        .child(btn1)
        .child(btn2);

    // VStack container with padding
    let vstack = View::new()
        .style(
            Style::new()
                .column()
                .padding(Space::Px(32.0))
                .width(800.0)
                .height(600.0),
        )
        .child(hstack);

    let mut tree = ViewTree::new(vstack).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
        .unwrap();

    // Calculate expected widths
    let btn1_text_width = 9.0 * 14.0 * 0.6; // "Secondary"
    let btn2_text_width = 6.0 * 14.0 * 0.6; // "Danger"
    let padding_h = 32.0; // 16px each side

    let btn1_min_width = btn1_text_width + padding_h;
    let btn2_min_width = btn2_text_width + padding_h;

    // Check that buttons are at least min_size
    let bounds1 = tree.get_bounds(btn1_id).expect("btn1 should have bounds");
    let bounds2 = tree.get_bounds(btn2_id).expect("btn2 should have bounds");

    assert!(
        bounds1.width >= btn1_min_width - 0.5, // Allow small float rounding
        "Button 1 width {} should be >= min_size {} (text_width + padding)",
        bounds1.width,
        btn1_min_width
    );

    assert!(
        bounds2.width >= btn2_min_width - 0.5,
        "Button 2 width {} should be >= min_size {} (text_width + padding)",
        bounds2.width,
        btn2_min_width
    );

    // Check positioned text widths - the key bug was that positioned.width was
    // being clamped to content_width, which caused text to wrap unexpectedly
    let text_items = tree.generate_positioned_text(None);
    let pos1 = text_items.iter().find(|t| t.view_id == btn1_id).unwrap();
    let pos2 = text_items.iter().find(|t| t.view_id == btn2_id).unwrap();

    // positioned.width should NOT be smaller than text_width
    // If content_width < text_width due to layout issues, the text would wrap
    assert!(
        pos1.width >= btn1_text_width - 0.5,
        "Positioned text 1 width {} should be >= text_width {}. \
         If smaller, text will wrap unexpectedly.",
        pos1.width,
        btn1_text_width
    );

    assert!(
        pos2.width >= btn2_text_width - 0.5,
        "Positioned text 2 width {} should be >= text_width {}. \
         If smaller, text will wrap unexpectedly.",
        pos2.width,
        btn2_text_width
    );
}

#[test]
fn view_tree_constrained_container_with_text_buttons() {
    // Test with a very narrow container that CANNOT fit buttons
    // This tests what happens when min_size exceeds available space

    let button = View::new()
        .style(
            Style::new()
                .height(36.0)
                .padding_edges(
                    Space::Px(8.0),
                    Space::Px(16.0),
                    Space::Px(8.0),
                    Space::Px(16.0),
                )
                .flex_shrink(0.0) // Explicitly prevent shrinking
                .background(Color::WHITE),
        )
        .text("VeryLongButtonText")
        .font_size(14.0);
    let button_id = button.id();

    // Container that's smaller than button's min_size
    // text_width = 18 chars * 14 * 0.6 = 151.2px
    // min_width = 151.2 + 32 = 183.2px
    // But container is only 100px
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(button);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(100.0, 100.0, &mut measurer)
        .unwrap();

    let bounds = tree
        .get_bounds(button_id)
        .expect("button should have bounds");
    let text_width = 18.0 * 14.0 * 0.6;
    let expected_min_width = text_width + 32.0;

    // With flex_shrink(0.0) and min_size set, button should overflow container
    // rather than shrink below min_size
    // Allow 0.5px tolerance for Taffy's internal rounding
    assert!(
        bounds.width >= expected_min_width - 0.5,
        "Button with flex_shrink(0) and min_size should overflow container, \
         not shrink. Width {} should be >= min_size {}",
        bounds.width,
        expected_min_width
    );
}

// === Focus Navigation Tests ===

#[test]
fn focus_next_returns_none_without_focusable() {
    let root = View::new().style(Style::new().width(100.0).height(100.0));

    let tree = ViewTree::new(root).expect("failed to create view tree");
    let state = InteractionContext::new();

    let result = tree.focus_next(&state, false);
    assert!(result.is_none());
}

#[test]
fn focus_next_finds_focusable_view() {
    let btn = View::new()
        .style(Style::new().width(100.0).height(50.0))
        .on_click(|| {});
    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .child(btn);

    let tree = ViewTree::new(root).expect("failed to create view tree");
    let state = InteractionContext::new();

    let result = tree.focus_next(&state, false);
    assert_eq!(result, Some(btn_id));
}

#[test]
fn focus_next_respects_tab_index_order() {
    let btn3 = View::new().key("btn3").tab_index(3).on_click(|| {});
    let btn1 = View::new().key("btn1").tab_index(1).on_click(|| {});
    let btn2 = View::new().key("btn2").tab_index(2).on_click(|| {});

    let btn1_id = btn1.id();
    let btn2_id = btn2.id();
    let btn3_id = btn3.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .children(vec![btn3, btn1, btn2]); // Tree order: 3, 1, 2

    let tree = ViewTree::new(root).expect("failed to create view tree");
    let mut state = InteractionContext::new();

    // First focus should go to tab_index(1)
    let first = tree.focus_next(&state, false);
    assert_eq!(first, Some(btn1_id));
    state.set_focused(Some("btn1"));

    // Second should go to tab_index(2)
    let second = tree.focus_next(&state, false);
    assert_eq!(second, Some(btn2_id));
    state.set_focused(Some("btn2"));

    // Third should go to tab_index(3)
    let third = tree.focus_next(&state, false);
    assert_eq!(third, Some(btn3_id));
}

/// The keys of the views Tab lands on, in order, when it is pressed once
/// for every view in `views` and once more: a full lap and the wrap.
fn tab_lap(views: Vec<View>) -> Vec<String> {
    use crate::api::events::KeyEvent;
    use crate::api::shortcuts::Key;

    let presses = views.len() + 1;
    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .children(views);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 100.0).expect("layout");
    let mut state = InteractionContext::new();
    (0..presses)
        .map(|_| {
            tree.handle_key_event(&mut state, KeyEvent::down(Key::Tab, Modifiers::default()));
            state.focused().expect("Tab focuses a view").to_owned()
        })
        .collect()
}

/// A view Tab can land on, keyed `key`.
fn tab_stop(key: &'static str) -> View {
    View::new().key(key).on_click(|| {})
}

/// A tab index of zero places a view where it sits in the tree, as leaving
/// the index unset does: it does not move the view ahead of its neighbours.
#[test]
fn tab_reaches_a_zero_index_in_tree_order() {
    let lap = tab_lap(vec![
        tab_stop("first"),
        tab_stop("zero").tab_index(0),
        tab_stop("last"),
    ]);
    assert_eq!(lap, ["first", "zero", "last", "first"]);
}

/// Positive tab indexes come first, lowest first, and every other view
/// follows in tree order.
#[test]
fn tab_reaches_positive_indexes_before_the_rest() {
    let lap = tab_lap(vec![
        tab_stop("unset"),
        tab_stop("two").tab_index(2),
        tab_stop("zero").tab_index(0),
        tab_stop("one").tab_index(1),
    ]);
    assert_eq!(lap, ["one", "two", "unset", "zero", "one"]);
}

/// Any negative tab index takes a view out of the Tab order, not only -1.
#[test]
fn tab_skips_every_negative_index() {
    let lap = tab_lap(vec![
        tab_stop("first"),
        tab_stop("minus one").tab_index(-1),
        tab_stop("minus two").tab_index(-2),
        tab_stop("last"),
    ]);
    assert_eq!(lap[..3], ["first", "last", "first"]);
}

#[test]
fn focus_next_skips_negative_tab_index() {
    let btn1 = View::new().key("btn1").tab_index(1).on_click(|| {});
    let skipped = View::new().key("skipped").tab_index(-1).on_click(|| {});
    let btn2 = View::new().key("btn2").tab_index(2).on_click(|| {});

    let btn1_id = btn1.id();
    let btn2_id = btn2.id();
    let skipped_id = skipped.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .children(vec![btn1, skipped, btn2]);

    let tree = ViewTree::new(root).expect("failed to create view tree");
    let mut state = InteractionContext::new();

    // First tab should go to btn1 (tab_index 1)
    let f1 = tree.focus_next(&state, false);
    assert_eq!(f1, Some(btn1_id));
    assert_ne!(f1, Some(skipped_id));
    state.set_focused(Some("btn1"));

    // Second tab should go to btn2 (tab_index 2), skipping negative
    let f2 = tree.focus_next(&state, false);
    assert_eq!(f2, Some(btn2_id));
    assert_ne!(f2, Some(skipped_id));
}

#[test]
fn focus_next_reverse_navigates_backward() {
    let btn1 = View::new().key("btn1").tab_index(1).on_click(|| {});
    let btn2 = View::new().key("btn2").tab_index(2).on_click(|| {});

    let btn1_id = btn1.id();
    let btn2_id = btn2.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .children(vec![btn1, btn2]);

    let tree = ViewTree::new(root).expect("failed to create view tree");
    let mut state = InteractionContext::new();

    // Forward: btn1
    let first = tree.focus_next(&state, false);
    assert_eq!(first, Some(btn1_id));
    state.set_focused(Some("btn1"));

    // Forward: btn2
    let second = tree.focus_next(&state, false);
    assert_eq!(second, Some(btn2_id));
    state.set_focused(Some("btn2"));

    // Reverse: btn1
    let back = tree.focus_next(&state, true);
    assert_eq!(back, Some(btn1_id));
}

#[test]
fn focusable_false_excludes_from_navigation() {
    let btn1 = View::new().key("btn1").tab_index(1).on_click(|| {});
    let not_focusable = View::new()
        .key("not_focusable")
        .tab_index(2)
        .focusable(false)
        .on_click(|| {});
    let btn3 = View::new().key("btn3").tab_index(3).on_click(|| {});

    let btn1_id = btn1.id();
    let btn3_id = btn3.id();
    let not_focusable_id = not_focusable.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .children(vec![btn1, not_focusable, btn3]);

    let tree = ViewTree::new(root).expect("failed to create view tree");
    let mut state = InteractionContext::new();

    // Focus btn1
    let first = tree.focus_next(&state, false);
    assert_eq!(first, Some(btn1_id));
    state.set_focused(Some("btn1"));

    // Next should skip not_focusable and go to btn3
    let second = tree.focus_next(&state, false);
    assert_eq!(second, Some(btn3_id));
    assert_ne!(second, Some(not_focusable_id));
}

#[test]
fn focusable_true_makes_view_focusable() {
    let btn = View::new()
        .style(Style::new().width(100.0).height(50.0))
        .focusable(true); // No handlers, but explicitly focusable

    let btn_id = btn.id();

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .child(btn);

    let tree = ViewTree::new(root).expect("failed to create view tree");
    let state = InteractionContext::new();

    let result = tree.focus_next(&state, false);
    assert_eq!(result, Some(btn_id));
}

#[test]
fn focus_visible_tracks_keyboard_navigation() {
    // focus_visible is now tracked in InteractionContext, not ViewTree
    // This test verifies handle_key_event sets it properly
    use crate::api::Key;
    use crate::api::events::KeyEvent;

    let btn = View::new().key("btn").on_click(|| {});

    let root = View::new()
        .style(Style::new().width(400.0).height(100.0))
        .child(btn);

    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    tree.compute_layout(400.0, 100.0).unwrap();
    let mut state = InteractionContext::new();

    assert!(!state.is_focus_visible());

    // Simulate Tab key press
    let tab_event = KeyEvent::down(Key::Tab, Default::default());
    tree.handle_key_event(&mut state, tab_event);

    assert!(state.is_focus_visible());
}

// navigate_in_group was removed - focus navigation now uses external InteractionContext.
// The navigate_in_group_from helper is used internally by handle_key_event.

// === Merge Render Data Tests ===

#[test]
fn view_tree_merge_render_data_combines_quads() {
    let tree1 = ViewTree::new(
        View::new().style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::RED),
        ),
    )
    .unwrap();

    let tree2 = ViewTree::new(
        View::new().style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::BLUE),
        ),
    )
    .unwrap();

    let (quads, _text) = ViewTree::merge_render_data(&[&tree1, &tree2]);

    // Should have 2 quads (one from each tree)
    assert_eq!(quads.len(), 2);
}

#[test]
fn view_tree_merge_render_data_sorts_by_z_index() {
    // Tree1 has z_index 100
    let tree1 = ViewTree::new(
        View::new().style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::RED)
                .z_index(100.0),
        ),
    )
    .unwrap();

    // Tree2 has z_index 50 (lower, should come first after sorting)
    let tree2 = ViewTree::new(
        View::new().style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::BLUE)
                .z_index(50.0),
        ),
    )
    .unwrap();

    let (quads, _text) = ViewTree::merge_render_data(&[&tree1, &tree2]);

    assert_eq!(quads.len(), 2);
    // After sorting, tree2's quad (z=50) should come before tree1's quad (z=100)
    assert_eq!(quads[0].position[2], 50.0);
    assert_eq!(quads[1].position[2], 100.0);
}

#[test]
fn view_tree_merge_render_data_empty_trees() {
    // Tree with transparent background generates no quads
    let tree1 = ViewTree::new(View::new().style(Style::new().width(100.0).height(100.0))).unwrap();

    let tree2 = ViewTree::new(View::new().style(Style::new().width(100.0).height(100.0))).unwrap();

    let (quads, text) = ViewTree::merge_render_data(&[&tree1, &tree2]);

    assert!(quads.is_empty());
    assert!(text.is_empty());
}

#[test]
fn view_tree_merge_render_data_preserves_tree_order_for_equal_z() {
    // Both trees have z_index 0 (default)
    let tree1 = ViewTree::new(
        View::new().style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::RED),
        ),
    )
    .unwrap();

    let tree2 = ViewTree::new(
        View::new().style(
            Style::new()
                .width(100.0)
                .height(100.0)
                .background(Color::BLUE),
        ),
    )
    .unwrap();

    let (quads, _text) = ViewTree::merge_render_data(&[&tree1, &tree2]);

    assert_eq!(quads.len(), 2);
    // Stable sort should preserve input order for equal z values
    // tree1 (RED) should come before tree2 (BLUE)
    assert_eq!(quads[0].style.background, Color::RED);
    assert_eq!(quads[1].style.background, Color::BLUE);
}

// ==========================================================================
// RenderTransform Integration Tests
// ==========================================================================

#[test]
fn view_tree_transform_initially_none() {
    let tree = ViewTree::new(View::new()).unwrap();
    assert!(tree.transform().is_none());
}

#[test]
fn view_tree_set_transform() {
    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_transform(RenderTransform::with_offset(100.0, 200.0));

    let transform = tree.transform().unwrap();
    assert_eq!(transform.offset, (100.0, 200.0));
}

#[test]
fn view_tree_clear_transform() {
    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.set_transform(RenderTransform::with_offset(100.0, 200.0));
    assert!(tree.transform().is_some());

    tree.clear_transform();
    assert!(tree.transform().is_none());
}

#[test]
fn view_tree_cached_bounds_after_layout() {
    let view = View::new().style(Style::new().width(200.0).height(150.0));
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let bounds = tree.cached_bounds().unwrap();
    assert_eq!(bounds.width, 200.0);
    assert_eq!(bounds.height, 150.0);
}

#[test]
fn view_tree_generate_quads_with_offset_transform() {
    let view = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Apply offset transform
    tree.set_transform(RenderTransform::with_offset(50.0, 50.0));

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 1);
    // Quad should be offset
    assert_eq!(quads[0].position[0], 50.0);
    assert_eq!(quads[0].position[1], 50.0);
}

#[test]
fn view_tree_generate_quads_with_scale_transform() {
    let view = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::RED),
    );
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Apply scale transform (0.5x around center)
    tree.set_transform(RenderTransform::new().scale(0.5));

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 1);
    // Size should be halved
    assert_eq!(quads[0].size[0], 50.0);
    assert_eq!(quads[0].size[1], 50.0);
}

#[test]
fn view_tree_generate_quads_with_opacity_transform() {
    let view = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::linear(1.0, 0.0, 0.0, 1.0)),
    );
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Apply opacity transform
    tree.set_transform(RenderTransform::new().opacity(0.5));

    let quads = tree.generate_quads();
    assert_eq!(quads.len(), 1);
    // The fade is the quad's opacity; its colour is as authored.
    assert_eq!(quads[0].style.opacity, 0.5);
    assert_eq!(quads[0].style.background.alpha(), 1.0);
}

#[test]
fn view_tree_node_at_with_offset_transform() {
    let view = View::new().style(Style::new().width(100.0).height(100.0));
    let view_id = view.id();
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Without transform, (50, 50) hits the view
    assert_eq!(tree.node_at(50.0, 50.0), Some(view_id));

    // Apply offset of (100, 100)
    tree.set_transform(RenderTransform::with_offset(100.0, 100.0));

    // Now (50, 50) should NOT hit (element is at 100-200)
    assert_eq!(tree.node_at(50.0, 50.0), None);

    // But (150, 150) should hit (inverse transforms to 50, 50)
    assert_eq!(tree.node_at(150.0, 150.0), Some(view_id));
}

#[test]
fn view_tree_node_at_with_zero_scale_returns_none() {
    let view = View::new().style(Style::new().width(100.0).height(100.0));
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Apply zero scale (element is invisible/unhittable)
    tree.set_transform(RenderTransform::new().scale(0.0));

    // Nothing should be hittable
    assert!(tree.node_at(50.0, 50.0).is_none());
}

// === RTT (Render-to-Texture) Tests ===

#[test]
fn view_tree_needs_rtt_false_without_transform() {
    let view = View::new().background(Color::WHITE);
    let tree = ViewTree::new(view).unwrap();

    // No transform means no RTT needed
    assert!(!tree.needs_rtt());
}

#[test]
fn view_tree_needs_rtt_false_for_identity_transform() {
    let view = View::new().background(Color::WHITE);
    let mut tree = ViewTree::new(view).unwrap();

    // Identity transform (scale=1.0, opacity=1.0) doesn't need RTT
    tree.set_transform(RenderTransform::new());
    assert!(!tree.needs_rtt());
}

#[test]
fn view_tree_needs_rtt_true_for_scale() {
    let view = View::new().background(Color::WHITE);
    let mut tree = ViewTree::new(view).unwrap();

    // Scale != 1.0 needs RTT
    tree.set_transform(RenderTransform::new().scale(0.98));
    assert!(tree.needs_rtt());

    tree.set_transform(RenderTransform::new().scale(1.05));
    assert!(tree.needs_rtt());
}

#[test]
fn view_tree_needs_rtt_true_for_opacity() {
    let view = View::new().background(Color::WHITE);
    let mut tree = ViewTree::new(view).unwrap();

    // Opacity < 1.0 needs RTT
    tree.set_transform(RenderTransform::new().opacity(0.8));
    assert!(tree.needs_rtt());
}

#[test]
fn view_tree_needs_rtt_threshold_scale() {
    let view = View::new().background(Color::WHITE);
    let mut tree = ViewTree::new(view).unwrap();

    // Very small scale difference below threshold doesn't need RTT
    tree.set_transform(RenderTransform::new().scale(1.0005));
    assert!(!tree.needs_rtt());

    // Scale difference above threshold needs RTT
    tree.set_transform(RenderTransform::new().scale(1.002));
    assert!(tree.needs_rtt());
}

#[test]
fn view_tree_needs_rtt_threshold_opacity() {
    let view = View::new().background(Color::WHITE);
    let mut tree = ViewTree::new(view).unwrap();

    // Opacity very close to 1.0 doesn't need RTT
    tree.set_transform(RenderTransform::new().opacity(0.9995));
    assert!(!tree.needs_rtt());

    // Opacity below threshold needs RTT
    tree.set_transform(RenderTransform::new().opacity(0.998));
    assert!(tree.needs_rtt());
}

#[test]
fn view_tree_needs_rtt_releases_at_identity() {
    let view = View::new().background(Color::WHITE);
    let mut tree = ViewTree::new(view).unwrap();

    // Start animation with scale that needs RTT
    tree.set_transform(RenderTransform::new().scale(0.95).opacity(0.5));
    assert!(tree.needs_rtt());

    // Verify force_rtt was set
    let force_rtt = tree.transform().unwrap().force_rtt;
    assert!(
        force_rtt,
        "force_rtt should be set when scale/opacity need RTT"
    );

    // Animation progress: scale approaches 1.0, opacity approaches 1.0
    // Still needs RTT because values haven't crossed the threshold yet
    // (threshold: scale within 0.001 of 1.0, opacity >= 0.999)
    tree.set_transform(RenderTransform::new().scale(0.99).opacity(0.99));
    assert!(tree.needs_rtt(), "RTT should stay on while values need it");

    // At identity values, RTT is released automatically
    // This enables sharp direct rendering when animation completes
    tree.set_transform(RenderTransform::new().scale(1.0).opacity(1.0));
    assert!(!tree.needs_rtt(), "RTT should be off at identity values");
    assert!(
        !tree.transform().unwrap().force_rtt,
        "force_rtt should be released"
    );

    // Offset-only transform doesn't need RTT
    tree.set_transform(RenderTransform::new().offset(10.0, 20.0));
    assert!(
        !tree.needs_rtt(),
        "Offset-only transform should not need RTT"
    );

    // Starting a new animation that needs RTT locks it again
    tree.set_transform(RenderTransform::new().scale(0.98).opacity(0.8));
    assert!(tree.needs_rtt(), "RTT should be needed for new animation");
}

#[test]
fn untransformed_render_data_ignores_the_render_transform_scale() {
    let view = View::new()
        .style(Style::new().width(100.0).height(50.0))
        .background(Color::RED);
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Apply a scale transform
    tree.set_transform(RenderTransform::new().scale(0.5));

    // Transformed quads should have scaled size
    let transformed = tree.generate_quads();
    assert_eq!(transformed.len(), 1);
    assert_eq!(transformed[0].size, [50.0, 25.0]); // 100*0.5, 50*0.5

    // Untransformed quads should have original size
    let (untransformed, _text) = tree.generate_render_data_untransformed(None);
    assert_eq!(untransformed.len(), 1);
    assert_eq!(untransformed[0].size, [100.0, 50.0]); // Original size
}

// =============================================================================
// Stable Key Tests
// =============================================================================

#[test]
fn view_tree_view_by_key_finds_keyed_view() {
    let view = View::new()
        .key("root-button")
        .style(Style::new().width(100.0).height(50.0));
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let result = tree.view_by_key("root-button");
    assert!(result.is_some());

    let (view_id, bounds) = result.unwrap();
    assert_eq!(bounds.width, 100.0);
    assert_eq!(bounds.height, 50.0);

    // id_for_key should return the same ID
    assert_eq!(tree.id_for_key("root-button"), Some(view_id));
}

#[test]
fn view_tree_view_by_key_returns_none_for_missing_key() {
    let view = View::new()
        .key("existing-key")
        .style(Style::new().width(100.0).height(50.0));
    let tree = ViewTree::new(view).unwrap();

    assert!(tree.view_by_key("nonexistent-key").is_none());
    assert!(tree.id_for_key("nonexistent-key").is_none());
}

#[test]
fn view_tree_view_by_key_finds_nested_keyed_view() {
    let view = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(
            View::new()
                .key("nested-button")
                .style(Style::new().width(50.0).height(30.0)),
        );
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let result = tree.view_by_key("nested-button");
    assert!(result.is_some());

    let (_, bounds) = result.unwrap();
    assert_eq!(bounds.width, 50.0);
    assert_eq!(bounds.height, 30.0);
}

// === set_root State Preservation Tests ===
//
// InteractionContext (hover, focus, pressed, selected) is keyed by stable strings
// and lives outside ViewTree, so it survives rebuilds automatically.
//
// But ViewTree owns several ViewId-keyed fields that must be remapped by key
// in set_root(). These tests verify that remapping works correctly.

#[test]
fn captured_view_survives_set_root() {
    // A view capturing pointer events should keep capture across rebuild
    let view = View::new()
        .key("capturer")
        .on_pointer_down(|_| EventResult::ConsumeAndCapture)
        .style(Style::new().width(100.0).height(100.0));
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(view);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(100.0, 100.0).unwrap();
    let mut state = InteractionContext::new();

    // Pointer down captures
    let event = PointerEvent {
        x: 50.0,
        y: 50.0,
        local_x: 50.0,
        local_y: 50.0,
        button: 0,
        click_count: 1,
        pointer_type: PointerType::Mouse,
        modifiers: Modifiers::default(),
        buttons_down: 1,
        view_width: 0.0,
        view_height: 0.0,
        parent_width: 0.0,
        parent_height: 0.0,
        scale: 1.0,
    };
    tree.handle_pointer_event(&mut state, event, PointerEventKind::Down);
    assert!(tree.captured_view.is_some());

    let old_captured = tree.captured_view;

    // Rebuild with same structure
    let view2 = View::new()
        .key("capturer")
        .on_pointer_down(|_| EventResult::ConsumeAndCapture)
        .style(Style::new().width(100.0).height(100.0));
    let root2 = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(view2);
    tree.set_root(root2).unwrap();

    // Capture should be preserved (new ViewId, same key)
    assert!(tree.captured_view.is_some());
    // ViewId changed (new views have new IDs) but capture is still active
    assert_ne!(tree.captured_view, old_captured);
}

#[test]
fn press_owner_survives_set_root() {
    // press_owner tracks which view received the initial press (for click detection)
    let view = View::new()
        .key("button")
        .on_click(|| {})
        .style(Style::new().width(100.0).height(100.0));
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(view);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(100.0, 100.0).unwrap();
    let mut state = InteractionContext::new();

    // Pointer down sets press_owner
    let event = PointerEvent {
        x: 50.0,
        y: 50.0,
        local_x: 50.0,
        local_y: 50.0,
        button: 0,
        click_count: 1,
        pointer_type: PointerType::Mouse,
        modifiers: Modifiers::default(),
        buttons_down: 1,
        view_width: 0.0,
        view_height: 0.0,
        parent_width: 0.0,
        parent_height: 0.0,
        scale: 1.0,
    };
    tree.handle_pointer_event(&mut state, event, PointerEventKind::Down);
    assert!(tree.press_owner.is_some());

    // Rebuild
    let view2 = View::new()
        .key("button")
        .on_click(|| {})
        .style(Style::new().width(100.0).height(100.0));
    let root2 = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(view2);
    tree.set_root(root2).unwrap();

    // press_owner should be preserved
    assert!(tree.press_owner.is_some());
}

#[test]
fn scroll_offsets_survive_set_root() {
    let scrollable = View::new()
        .key("scroller")
        .style(Style::new().width(200.0).height(100.0));
    let root = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(scrollable);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(200.0, 200.0).unwrap();

    // Set a scroll offset on the view
    let scroller_id = tree.find_view_by_key("scroller").unwrap();
    tree.set_scroll_offset(scroller_id, 0.0, 50.0);
    assert_eq!(tree.scroll_offset(scroller_id), Some((0.0, 50.0)));

    // Rebuild
    let scrollable2 = View::new()
        .key("scroller")
        .style(Style::new().width(200.0).height(100.0));
    let root2 = View::new()
        .style(Style::new().width(200.0).height(200.0))
        .child(scrollable2);
    tree.set_root(root2).unwrap();

    // Scroll offset should be preserved under the new ViewId
    let new_scroller_id = tree.find_view_by_key("scroller").unwrap();
    assert_ne!(new_scroller_id, scroller_id); // ViewId changed
    assert_eq!(tree.scroll_offset(new_scroller_id), Some((0.0, 50.0)));
}

#[test]
fn content_size_reports_child_extent_for_scroll_container() {
    // A scroll container (overflow: scroll) whose child is taller than the
    // viewport should report the child's full height via content_size().
    let child = View::new().style(Style::new().width(200.0).height(500.0));
    let viewport = View::new()
        .key("viewport")
        .style(
            Style::new()
                .width(200.0)
                .height(300.0)
                .overflow(Overflow::Scroll),
        )
        .child(child);
    let root = View::new()
        .style(Style::new().width(200.0).height(300.0))
        .child(viewport);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(200.0, 300.0).unwrap();

    let (_, h) = tree.content_size_by_key("viewport").unwrap();
    // content_size should reflect the child's 500px height, not the viewport's 300px
    assert!(
        h > 300.0,
        "content_size height ({h}) should exceed viewport height (300)"
    );
}

#[test]
fn content_size_when_content_fits() {
    // When content fits within the scroll container, content_size should
    // still report the actual content extent (not inflated to viewport size).
    let child = View::new().style(Style::new().width(200.0).height(100.0));
    let viewport = View::new()
        .key("viewport")
        .style(
            Style::new()
                .width(200.0)
                .height(300.0)
                .overflow(Overflow::Scroll),
        )
        .child(child);
    let root = View::new()
        .style(Style::new().width(200.0).height(300.0))
        .child(viewport);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(200.0, 300.0).unwrap();

    let (_, h) = tree.content_size_by_key("viewport").unwrap();
    assert!(
        h <= 300.0,
        "content_size height ({h}) should not exceed viewport when content fits"
    );
}

#[test]
fn scroll_overflow_does_not_grow_parent() {
    // With overflow: scroll, the container should stay at its defined size
    // even when its child is taller.
    let child = View::new().style(Style::new().width(200.0).height(800.0));
    let scroll_container = View::new()
        .key("scroll")
        .style(
            Style::new()
                .width(200.0)
                .height(400.0)
                .overflow(Overflow::Scroll),
        )
        .child(child);
    let root = View::new()
        .style(Style::new().width(200.0).height(400.0))
        .child(scroll_container);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(200.0, 400.0).unwrap();

    // The scroll container itself should be 400px, not stretched to 800px
    let scroll_id = tree.find_view_by_key("scroll").unwrap();
    let node = tree.get_node_for_view(scroll_id).unwrap();
    let layout = tree.get_layout(node).unwrap();
    assert_eq!(layout.size.height, 400.0);
}

#[test]
fn removed_view_state_cleaned_up_on_set_root() {
    // If a keyed view disappears during rebuild, its state should not persist
    let view = View::new()
        .key("ephemeral")
        .on_pointer_down(|_| EventResult::ConsumeAndCapture)
        .style(Style::new().width(100.0).height(100.0));
    let root = View::new()
        .style(Style::new().width(100.0).height(100.0))
        .child(view);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(100.0, 100.0).unwrap();
    let mut state = InteractionContext::new();

    // Capture pointer on the ephemeral view
    let event = PointerEvent {
        x: 50.0,
        y: 50.0,
        local_x: 50.0,
        local_y: 50.0,
        button: 0,
        click_count: 1,
        pointer_type: PointerType::Mouse,
        modifiers: Modifiers::default(),
        buttons_down: 1,
        view_width: 0.0,
        view_height: 0.0,
        parent_width: 0.0,
        parent_height: 0.0,
        scale: 1.0,
    };
    tree.handle_pointer_event(&mut state, event, PointerEventKind::Down);
    assert!(tree.captured_view.is_some());

    // Also set a scroll offset
    let eph_id = tree.find_view_by_key("ephemeral").unwrap();
    tree.set_scroll_offset(eph_id, 10.0, 20.0);

    // Rebuild WITHOUT the ephemeral view
    let root2 = View::new().style(Style::new().width(100.0).height(100.0));
    tree.set_root(root2).unwrap();

    // State should be gone — the view no longer exists
    assert!(tree.captured_view.is_none());
    assert!(tree.press_owner.is_none());
    // Scroll offset for the old ViewId should not exist
    assert!(tree.scroll_offset(eph_id).is_none());
}

#[test]
fn view_tree_multiple_keys_in_hierarchy() {
    let view = View::new()
        .key("container")
        .style(Style::new().width(400.0).height(300.0))
        .child(
            View::new()
                .key("header")
                .style(Style::new().width(400.0).height(50.0)),
        )
        .child(
            View::new()
                .key("content")
                .style(Style::new().width(400.0).height(200.0))
                .child(
                    View::new()
                        .key("button")
                        .style(Style::new().width(100.0).height(40.0)),
                ),
        );
    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // All keys should be findable
    assert!(tree.view_by_key("container").is_some());
    assert!(tree.view_by_key("header").is_some());
    assert!(tree.view_by_key("content").is_some());
    assert!(tree.view_by_key("button").is_some());

    // Verify they're different views
    let container_id = tree.id_for_key("container").unwrap();
    let header_id = tree.id_for_key("header").unwrap();
    let content_id = tree.id_for_key("content").unwrap();
    let button_id = tree.id_for_key("button").unwrap();

    assert_ne!(container_id, header_id);
    assert_ne!(header_id, content_id);
    assert_ne!(content_id, button_id);
}

// =============================================================================
// User Data Query Tests
// =============================================================================

#[derive(Debug, PartialEq)]
struct TooltipRegistration {
    content: String,
    placement: u8,
}

#[derive(Debug, PartialEq)]
struct ModalRegistration {
    visible: bool,
}

#[test]
fn query_user_data_finds_matching_views() {
    let view = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(
            View::new()
                .key("btn1")
                .style(Style::new().width(100.0).height(40.0))
                .user_data(TooltipRegistration {
                    content: "First tooltip".into(),
                    placement: 1,
                }),
        )
        .child(
            View::new()
                .key("btn2")
                .style(Style::new().width(100.0).height(40.0))
                .user_data(TooltipRegistration {
                    content: "Second tooltip".into(),
                    placement: 2,
                }),
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let results: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    assert_eq!(results.len(), 2);

    // Verify content (tuple is now: ViewId, Option<&str>, &T, Rect)
    let contents: Vec<_> = results
        .iter()
        .map(|(_, _, reg, _)| reg.content.as_str())
        .collect();
    assert!(contents.contains(&"First tooltip"));
    assert!(contents.contains(&"Second tooltip"));
}

#[test]
fn query_user_data_returns_empty_when_no_match() {
    let view = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(
            View::new()
                .style(Style::new().width(100.0).height(40.0))
                .user_data(42u32), // Different type
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let results: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    assert_eq!(results.len(), 0);
}

#[test]
fn query_user_data_returns_bounds() {
    let view = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(
            View::new()
                .key("positioned")
                .style(Style::new().width(100.0).height(50.0))
                .user_data(TooltipRegistration {
                    content: "test".into(),
                    placement: 0,
                }),
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let results: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    assert_eq!(results.len(), 1);

    let (_, _, _, bounds) = &results[0];
    assert!((bounds.width - 100.0).abs() < 0.1);
    assert!((bounds.height - 50.0).abs() < 0.1);
}

#[test]
fn query_user_data_multiple_types() {
    let view = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(
            View::new()
                .style(Style::new().width(100.0).height(40.0))
                .user_data(TooltipRegistration {
                    content: "tooltip".into(),
                    placement: 1,
                }),
        )
        .child(
            View::new()
                .style(Style::new().width(100.0).height(40.0))
                .user_data(ModalRegistration { visible: true }),
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Query each type separately
    let tooltips: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    let modals: Vec<_> = tree.query_user_data::<ModalRegistration>().collect();

    assert_eq!(tooltips.len(), 1);
    assert_eq!(modals.len(), 1);

    assert_eq!(tooltips[0].2.content, "tooltip");
    assert!(modals[0].2.visible);
}

#[test]
fn query_user_data_nested_views() {
    let view = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .user_data(TooltipRegistration {
            content: "root".into(),
            placement: 0,
        })
        .child(
            View::new()
                .style(Style::new().width(400.0).height(300.0))
                .child(
                    View::new()
                        .style(Style::new().width(100.0).height(50.0))
                        .user_data(TooltipRegistration {
                            content: "nested".into(),
                            placement: 1,
                        }),
                ),
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let results: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    assert_eq!(results.len(), 2);

    // Should find both root and nested
    let contents: Vec<_> = results
        .iter()
        .map(|(_, _, reg, _)| reg.content.as_str())
        .collect();
    assert!(contents.contains(&"root"));
    assert!(contents.contains(&"nested"));
}

#[test]
fn query_user_data_depth_first_order() {
    // Build a tree:
    //   root (tooltip "root")
    //   ├── child1 (tooltip "child1")
    //   │   └── grandchild (tooltip "grandchild")
    //   └── child2 (tooltip "child2")
    let view = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .user_data(TooltipRegistration {
            content: "root".into(),
            placement: 0,
        })
        .child(
            View::new()
                .style(Style::new().width(200.0).height(100.0))
                .user_data(TooltipRegistration {
                    content: "child1".into(),
                    placement: 1,
                })
                .child(
                    View::new()
                        .style(Style::new().width(50.0).height(50.0))
                        .user_data(TooltipRegistration {
                            content: "grandchild".into(),
                            placement: 2,
                        }),
                ),
        )
        .child(
            View::new()
                .style(Style::new().width(200.0).height(100.0))
                .user_data(TooltipRegistration {
                    content: "child2".into(),
                    placement: 3,
                }),
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let results: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    assert_eq!(results.len(), 4);

    // Verify depth-first order: root, child1, grandchild, child2
    let order: Vec<_> = results
        .iter()
        .map(|(_, _, reg, _)| reg.content.as_str())
        .collect();
    assert_eq!(order, vec!["root", "child1", "grandchild", "child2"]);
}

#[test]
fn query_user_data_returns_view_ids() {
    let view = View::new()
        .style(Style::new().width(800.0).height(600.0))
        .child(
            View::new()
                .key("keyed-btn")
                .style(Style::new().width(100.0).height(40.0))
                .user_data(TooltipRegistration {
                    content: "test".into(),
                    placement: 0,
                }),
        );

    let mut tree = ViewTree::new(view).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let results: Vec<_> = tree.query_user_data::<TooltipRegistration>().collect();
    assert_eq!(results.len(), 1);

    // The ViewId and key should match what we get from view_by_key
    let (view_id, key, _, _) = &results[0];
    let (keyed_id, _) = tree.view_by_key("keyed-btn").unwrap();
    assert_eq!(*view_id, keyed_id);
    assert_eq!(*key, Some("keyed-btn"));
}

#[test]
fn query_user_data_views_tracks_patch_subtree_and_set_root() {
    let initial = View::new()
        .key("root")
        .style(Style::new().column().width(400.0).height(300.0))
        .child(
            View::new()
                .key("first")
                .style(Style::new().width(100.0).height(40.0))
                .user_data(TooltipRegistration {
                    content: "first".into(),
                    placement: 0,
                }),
        )
        .child(
            View::new()
                .key("slot")
                .style(Style::new().width(100.0).height(40.0)),
        )
        .child(
            View::new()
                .key("last")
                .style(Style::new().width(100.0).height(40.0))
                .user_data(TooltipRegistration {
                    content: "last".into(),
                    placement: 0,
                }),
        );

    let mut tree = ViewTree::new(initial).unwrap();
    fn names(t: &ViewTree) -> Vec<&str> {
        t.query_user_data_views::<TooltipRegistration>()
            .map(|(_, _, reg)| reg.content.as_str())
            .collect()
    }
    assert_eq!(names(&tree), vec!["first", "last"]);

    // Patching in a new registration updates the index in depth-first order.
    let patched_with_data = View::new()
        .key("slot")
        .style(Style::new().width(100.0).height(40.0))
        .user_data(TooltipRegistration {
            content: "middle".into(),
            placement: 1,
        });
    tree.patch_subtree("slot", patched_with_data).unwrap();
    assert_eq!(names(&tree), vec!["first", "middle", "last"]);

    // Patching out a registration removes it from the index.
    let patched_without_data = View::new()
        .key("slot")
        .style(Style::new().width(100.0).height(40.0));
    tree.patch_subtree("slot", patched_without_data).unwrap();
    assert_eq!(names(&tree), vec!["first", "last"]);

    // Patching a subtree that neither had nor adds user_data leaves the index intact.
    let patched_still_plain = View::new()
        .key("slot")
        .style(Style::new().width(120.0).height(40.0));
    tree.patch_subtree("slot", patched_still_plain).unwrap();
    assert_eq!(names(&tree), vec!["first", "last"]);

    // set_root replaces the index cleanly.
    tree.set_root(View::new().key("new-root").user_data(TooltipRegistration {
        content: "replaced".into(),
        placement: 2,
    }))
    .unwrap();
    assert_eq!(names(&tree), vec!["replaced"]);
}
