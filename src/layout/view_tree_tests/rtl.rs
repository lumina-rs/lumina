//! Unit tests for Phase 1 RTL support: direction inheritance, `Direction::Auto`,
//! logical edge resolution in Taffy & quad lowering, cache invalidation,
//! `patch_subtree`, `ScreenTransition::trailing_sign`, and `PanEdge` resolution.

use super::*;
use crate::api::{Direction, GridTrack, PanAxis, PanEdge, PanGesture, PanPhase, ResolvedDirection};
use crate::layout::{NavDirection, ScreenTransition, ScreenTransitionStyle};

fn assert_approx(actual: f32, expected: f32, label: &str) {
    assert!(
        (actual - expected).abs() < 0.5,
        "{label}: expected {expected}, got {actual}"
    );
}

#[test]
fn rtl_flexbox_row_reverses_children_and_resolves_logical_edges() {
    let root = View::new()
        .key("root")
        .direction(Direction::Rtl)
        .with_style(|s| {
            s.width(300.0)
                .height(100.0)
                .row()
                .padding_inline_start(Space::Px(20.0))
                .padding_inline_end(Space::Px(10.0))
        })
        .children(vec![
            View::new().key("first").with_style(|s| {
                s.width(50.0)
                    .height(40.0)
                    .margin_inline_start(10.0)
                    .border_inline_start(4.0, Color::RED)
            }),
            View::new()
                .key("second")
                .with_style(|s| s.width(60.0).height(40.0)),
            View::new().key("badge").with_style(|s| {
                s.absolute()
                    .inset_block_start(5.0)
                    .inset_inline_start(15.0)
                    .size(20.0, 20.0)
            }),
        ]);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(300.0, 100.0).expect("layout");

    assert_eq!(tree.root_direction(), ResolvedDirection::Rtl);
    let (first_id, first) = tree.view_by_key("first").expect("first");
    let (_, second) = tree.view_by_key("second").expect("second");
    let (_, badge) = tree.view_by_key("badge").expect("badge");

    assert_eq!(tree.resolved_direction(first_id), ResolvedDirection::Rtl);

    // RTL row starts from right edge (300) minus padding_inline_start (20)
    // minus first.margin_inline_start (10) minus first.width (50) = 220.
    assert_approx(first.x, 220.0, "first.x");
    assert_approx(first.width, 50.0, "first.width");
    // Second sits to the left of first: 220 - 60 = 160.
    assert_approx(second.x, 160.0, "second.x");
    // Absolute badge with inset_inline_start(15) sits 15 px from right edge: 300 - 15 - 20 = 265.
    assert_approx(badge.x, 265.0, "badge.x");
    assert_approx(badge.y, 5.0, "badge.y");

    // Emitted quad for `first` carries its resolved physical right border.
    let quads = tree.generate_quads();
    let first_quad = quads
        .iter()
        .find(|q| (q.position[0] - first.x).abs() < 0.5 && (q.size[0] - 50.0).abs() < 0.5)
        .expect("first quad");
    assert_eq!(
        first_quad.style.border_edges(),
        [None, Some((4.0, Color::RED)), None, None]
    );
}

#[test]
fn rtl_grid_places_columns_right_to_left() {
    let root = View::new()
        .direction(Direction::Rtl)
        .with_style(|s| {
            s.width(300.0).height(100.0).grid_columns([
                GridTrack::Px(80.0),
                GridTrack::Px(100.0),
                GridTrack::Px(120.0),
            ])
        })
        .children(vec![
            View::new().key("c1").with_style(|s| s.height(50.0)),
            View::new().key("c2").with_style(|s| s.height(50.0)),
            View::new().key("c3").with_style(|s| s.height(50.0)),
        ]);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(300.0, 100.0).expect("layout");

    let (_, c1) = tree.view_by_key("c1").expect("c1");
    let (_, c2) = tree.view_by_key("c2").expect("c2");
    let (_, c3) = tree.view_by_key("c3").expect("c3");

    // Track 1 (80px) at right: [220..300], Track 2 (100px): [120..220], Track 3 (120px): [0..120].
    assert_approx(c1.x, 220.0, "c1.x");
    assert_approx(c2.x, 120.0, "c2.x");
    assert_approx(c3.x, 0.0, "c3.x");
}

#[test]
fn nested_direction_inheritance_and_ltr_island_override() {
    let root = View::new()
        .key("root")
        .direction(Direction::Rtl)
        .with_style(|s| s.width(400.0).height(100.0).row())
        .children(vec![
            View::new()
                .key("rtl_child")
                .with_style(|s| s.width(200.0).height(100.0).row())
                .children(vec![
                    View::new().key("rtl_a").with_style(|s| {
                        s.width(40.0)
                            .height(40.0)
                            .border_inline_start(3.0, Color::RED)
                    }),
                    View::new()
                        .key("rtl_b")
                        .with_style(|s| s.width(40.0).height(40.0)),
                ]),
            View::new()
                .key("ltr_island")
                .direction(Direction::Ltr)
                .with_style(|s| s.width(200.0).height(100.0).row())
                .children(vec![
                    View::new().key("ltr_a").with_style(|s| {
                        s.width(40.0)
                            .height(40.0)
                            .border_inline_start(3.0, Color::BLUE)
                    }),
                    View::new()
                        .key("ltr_b")
                        .with_style(|s| s.width(40.0).height(40.0)),
                ]),
        ]);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 100.0).expect("layout");

    let (rtl_child_id, _) = tree.view_by_key("rtl_child").expect("rtl_child");
    let (rtl_a_id, rtl_a) = tree.view_by_key("rtl_a").expect("rtl_a");
    let (_, rtl_b) = tree.view_by_key("rtl_b").expect("rtl_b");
    let (ltr_island_id, _) = tree.view_by_key("ltr_island").expect("ltr_island");
    let (ltr_a_id, ltr_a) = tree.view_by_key("ltr_a").expect("ltr_a");
    let (_, ltr_b) = tree.view_by_key("ltr_b").expect("ltr_b");

    assert_eq!(
        tree.resolved_direction(rtl_child_id),
        ResolvedDirection::Rtl
    );
    assert_eq!(tree.resolved_direction(rtl_a_id), ResolvedDirection::Rtl);
    assert_eq!(
        tree.resolved_direction(ltr_island_id),
        ResolvedDirection::Ltr
    );
    assert_eq!(tree.resolved_direction(ltr_a_id), ResolvedDirection::Ltr);

    // Inside rtl_child, `rtl_a` sits to the right of `rtl_b`.
    assert!(
        rtl_a.x > rtl_b.x,
        "rtl_a ({}) should be right of rtl_b ({})",
        rtl_a.x,
        rtl_b.x
    );
    // Inside ltr_island, `ltr_a` sits to the left of `ltr_b`.
    assert!(
        ltr_a.x < ltr_b.x,
        "ltr_a ({}) should be left of ltr_b ({})",
        ltr_a.x,
        ltr_b.x
    );

    // Check resolved quad borders on rtl_a (right) vs ltr_a (left).
    let quads = tree.generate_quads();
    let q_rtl = quads
        .iter()
        .find(|q| (q.position[0] - rtl_a.x).abs() < 0.5)
        .expect("rtl_a quad");
    let q_ltr = quads
        .iter()
        .find(|q| (q.position[0] - ltr_a.x).abs() < 0.5)
        .expect("ltr_a quad");
    assert_eq!(
        q_rtl.style.border_edges(),
        [None, Some((3.0, Color::RED)), None, None]
    );
    assert_eq!(
        q_ltr.style.border_edges(),
        [None, None, None, Some((3.0, Color::BLUE))]
    );
}

#[test]
fn direction_auto_resolves_from_text_and_falls_back_to_inherited() {
    let root = View::new()
        .direction(Direction::Rtl)
        .with_style(|s| s.width(300.0).height(200.0).column())
        .children(vec![
            View::new()
                .key("arabic")
                .direction(Direction::Auto)
                .text("مرحبا"),
            View::new()
                .key("latin")
                .direction(Direction::Auto)
                .text("Hello"),
            View::new()
                .key("digits")
                .direction(Direction::Auto)
                .text("12345"),
        ]);

    let tree = ViewTree::new(root).expect("tree");
    assert_eq!(
        tree.resolved_direction(tree.find_view_by_key("arabic").unwrap()),
        ResolvedDirection::Rtl
    );
    assert_eq!(
        tree.resolved_direction(tree.find_view_by_key("latin").unwrap()),
        ResolvedDirection::Ltr
    );
    assert_eq!(
        tree.resolved_direction(tree.find_view_by_key("digits").unwrap()),
        ResolvedDirection::Rtl,
        "neutral text falls back to inherited RTL direction"
    );
}

#[test]
fn physical_properties_stay_invariant_under_rtl() {
    let root = View::new()
        .direction(Direction::Rtl)
        .with_style(|s| s.width(200.0).height(100.0).padding_left(Space::Px(30.0)))
        .child(View::new().key("box").with_style(|s| {
            s.absolute()
                .left(12.0)
                .top(8.0)
                .size(40.0, 40.0)
                .border_left(5.0, Color::RED)
                .corner_radii([
                    Radius::Px(1.0),
                    Radius::Px(2.0),
                    Radius::Px(3.0),
                    Radius::Px(4.0),
                ])
        }));

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 100.0).expect("layout");

    assert_eq!(
        tree.get_padding(tree.root().id()),
        Some([0.0, 0.0, 0.0, 30.0])
    );
    let (_, b) = tree.view_by_key("box").expect("box");
    assert_approx(b.x, 12.0, "physical left inset stays at x=12 under RTL");

    let quads = tree.generate_quads();
    let q = quads
        .iter()
        .find(|q| (q.size[0] - 40.0).abs() < 0.5)
        .expect("box quad");
    assert_eq!(
        q.style.border_edges(),
        [None, None, None, Some((5.0, Color::RED))]
    );
    assert_eq!(q.style.corner_radii_px(), [1.0, 2.0, 3.0, 4.0]);
}

#[test]
fn toggling_root_direction_invalidates_layout_and_scene_cache() {
    let build = |dir: Direction| {
        View::new()
            .key("root")
            .direction(dir)
            .with_style(|s| s.width(200.0).height(80.0).row())
            .children(vec![
                View::new().key("a").with_style(|s| {
                    s.width(50.0)
                        .height(40.0)
                        .background(Color::WHITE)
                        .border_inline_start(4.0, Color::RED)
                        .corner_radii_logical(
                            Radius::Px(8.0),
                            Radius::Px(0.0),
                            Radius::Px(0.0),
                            Radius::Px(0.0),
                        )
                }),
                View::new()
                    .key("b")
                    .with_style(|s| s.width(50.0).height(40.0)),
            ])
    };

    let mut tree = ViewTree::new(build(Direction::Ltr)).expect("tree");
    tree.compute_layout(200.0, 80.0).expect("layout");
    let state = InteractionContext::new();
    let scene_ltr = tree.generate_clipped_scene(&state, 0.0);
    let (_, a_ltr) = tree.view_by_key("a").expect("a");
    assert_approx(a_ltr.x, 0.0, "LTR a.x");
    let quad_ltr = scene_ltr
        .quad_groups
        .iter()
        .flat_map(|g| &g.quads)
        .find(|q| (q.size[0] - 50.0).abs() < 0.5)
        .expect("LTR a quad");
    assert_eq!(
        quad_ltr.style.border_edges(),
        [None, None, None, Some((4.0, Color::RED))]
    );
    assert_eq!(quad_ltr.style.corner_radii_px(), [8.0, 0.0, 0.0, 0.0]);

    // Flip only root's direction; keyed child `a` has unchanged style.
    tree.set_root(build(Direction::Rtl)).expect("set_root");
    tree.compute_layout(200.0, 80.0).expect("layout rtl");
    let scene_rtl = tree.generate_clipped_scene(&state, 0.0);
    let (_, a_rtl) = tree.view_by_key("a").expect("a");
    assert_approx(a_rtl.x, 150.0, "RTL a.x must move to right edge");
    let quad_rtl = scene_rtl
        .quad_groups
        .iter()
        .flat_map(|g| &g.quads)
        .find(|q| (q.size[0] - 50.0).abs() < 0.5)
        .expect("RTL a quad");
    assert_eq!(
        quad_rtl.style.border_edges(),
        [None, Some((4.0, Color::RED)), None, None]
    );
    assert_eq!(quad_rtl.style.corner_radii_px(), [0.0, 8.0, 0.0, 0.0]);
}

#[test]
fn patch_subtree_inherits_parent_direction_and_detects_auto_flip() {
    let root = View::new()
        .key("root")
        .direction(Direction::Rtl)
        .with_style(|s| s.width(200.0).height(100.0).column())
        .children(vec![
            View::new()
                .key("slot")
                .with_style(|s| s.width(200.0).height(40.0).row())
                .child(
                    View::new()
                        .key("old")
                        .with_style(|s| s.width(30.0).height(40.0)),
                ),
            View::new()
                .key("auto_node")
                .direction(Direction::Auto)
                .text("Hello")
                .with_style(|s| s.width(200.0).height(40.0)),
        ]);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 100.0).expect("layout");
    assert_eq!(
        tree.resolved_direction(tree.find_view_by_key("auto_node").unwrap()),
        ResolvedDirection::Ltr
    );

    // Patch `slot` with a replacement that omits `direction`: must inherit RTL.
    let replacement = View::new()
        .key("slot")
        .with_style(|s| s.width(200.0).height(40.0).row())
        .child(
            View::new()
                .key("new_child")
                .with_style(|s| s.width(40.0).height(40.0)),
        );
    tree.patch_subtree("slot", replacement).expect("patch slot");
    tree.compute_layout(200.0, 100.0).expect("relayout");

    let (new_id, new_bounds) = tree.view_by_key("new_child").expect("new_child");
    assert_eq!(tree.resolved_direction(new_id), ResolvedDirection::Rtl);
    assert_approx(new_bounds.x, 160.0, "patched child lays out at RTL start");

    // Patch `auto_node` from Latin to Arabic: direction flips LTR -> RTL and
    // `patch_subtree` reports layout_changed == true.
    let arabic_node = View::new()
        .key("auto_node")
        .direction(Direction::Auto)
        .text("مرحبا")
        .with_style(|s| s.width(200.0).height(40.0));
    let layout_changed = tree
        .patch_subtree("auto_node", arabic_node)
        .expect("patch auto_node");
    assert!(
        layout_changed,
        "Auto direction flip must report layout_changed"
    );
    assert_eq!(
        tree.resolved_direction(tree.find_view_by_key("auto_node").unwrap()),
        ResolvedDirection::Rtl
    );
}

#[test]
fn screen_transition_derives_trailing_sign_from_resolved_direction() {
    let make_screen = || ViewTree::new(View::new().with_style(|s| s.size(200.0, 200.0))).unwrap();

    // 1. RTL root derives trailing_sign = -1.0 automatically.
    let mut rtl_host = ViewTree::new(
        View::new()
            .direction(Direction::Rtl)
            .with_style(|s| s.size(400.0, 200.0)),
    )
    .unwrap();
    rtl_host.compute_layout(400.0, 200.0).unwrap();
    let tr = ScreenTransition::new(
        make_screen(),
        make_screen(),
        ScreenTransitionStyle::Slide {
            parallax: 0.3,
            dim: 0.1,
        },
        NavDirection::Push,
        crate::api::Transition::SNAPPY,
    );
    rtl_host.begin_screen_transition(tr);
    assert_eq!(rtl_host.screen_transition().unwrap().trailing_sign, -1.0);

    // 2. Explicit `.trailing_sign(1.0)` on an RTL host is respected.
    let explicit = ScreenTransition::new(
        make_screen(),
        make_screen(),
        ScreenTransitionStyle::Slide {
            parallax: 0.3,
            dim: 0.1,
        },
        NavDirection::Push,
        crate::api::Transition::SNAPPY,
    )
    .trailing_sign(1.0);
    rtl_host.begin_screen_transition(explicit);
    assert_eq!(rtl_host.screen_transition().unwrap().trailing_sign, 1.0);

    // 3. Pane-scoped transition inside an RTL pane of an LTR host derives -1.0.
    let mut mixed_host = ViewTree::new(
        View::new()
            .direction(Direction::Ltr)
            .with_style(|s| s.size(400.0, 200.0).row())
            .children(vec![
                View::new().key("left").with_style(|s| s.size(200.0, 200.0)),
                View::new()
                    .key("rtl_pane")
                    .direction(Direction::Rtl)
                    .with_style(|s| s.size(200.0, 200.0)),
            ]),
    )
    .unwrap();
    mixed_host.compute_layout(400.0, 200.0).unwrap();
    let (_, pane_rect) = mixed_host.view_by_key("rtl_pane").unwrap();
    let pane_tr = ScreenTransition::new(
        make_screen(),
        make_screen(),
        ScreenTransitionStyle::Slide {
            parallax: 0.3,
            dim: 0.1,
        },
        NavDirection::Push,
        crate::api::Transition::SNAPPY,
    )
    .region(pane_rect);
    mixed_host.begin_screen_transition(pane_tr);
    assert_eq!(mixed_host.screen_transition().unwrap().trailing_sign, -1.0);
}

#[test]
fn pan_edge_leading_and_trailing_resolve_in_rtl_and_yield_physically() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let leading_fired = Rc::new(RefCell::new(false));
    let trailing_fired = Rc::new(RefCell::new(false));

    let make_edge_tree = |edge: PanEdge, flag: Rc<RefCell<bool>>| {
        let root = View::new()
            .key("root")
            .direction(Direction::Rtl)
            .with_style(|s| s.size(300.0, 200.0))
            .on_pan(
                PanGesture::new(PanAxis::Horizontal)
                    .from_edge(edge)
                    .edge_width(24.0)
                    .threshold(5.0),
                move |phase| {
                    if matches!(phase, PanPhase::Begin { .. }) {
                        *flag.borrow_mut() = true;
                    }
                    EventResult::Consume
                },
            );
        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(300.0, 200.0).unwrap();
        tree
    };

    // RTL Leading: arms on the right edge (x = 290), ignores the left edge (x = 10).
    let mut leading_tree = make_edge_tree(PanEdge::Leading, Rc::clone(&leading_fired));
    let mut state = InteractionContext::new();
    leading_tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(10.0, 100.0),
        PointerEventKind::Down,
    );
    leading_tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(30.0, 100.0),
        PointerEventKind::Move,
    );
    leading_tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(30.0, 100.0),
        PointerEventKind::Up,
    );
    assert!(
        !*leading_fired.borrow(),
        "RTL Leading pan must ignore the left edge"
    );

    leading_tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(290.0, 100.0),
        PointerEventKind::Down,
    );
    leading_tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(270.0, 100.0),
        PointerEventKind::Move,
    );
    leading_tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(270.0, 100.0),
        PointerEventKind::Up,
    );
    assert!(
        *leading_fired.borrow(),
        "RTL Leading pan must arm on the right edge"
    );

    // RTL Trailing: arms on the left edge (x = 10), ignores the right edge (x = 290).
    let mut trailing_tree = make_edge_tree(PanEdge::Trailing, Rc::clone(&trailing_fired));
    let mut state = InteractionContext::new();
    trailing_tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(290.0, 100.0),
        PointerEventKind::Down,
    );
    trailing_tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(270.0, 100.0),
        PointerEventKind::Move,
    );
    trailing_tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(270.0, 100.0),
        PointerEventKind::Up,
    );
    assert!(
        !*trailing_fired.borrow(),
        "RTL Trailing pan must ignore the right edge"
    );

    trailing_tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(10.0, 100.0),
        PointerEventKind::Down,
    );
    trailing_tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(30.0, 100.0),
        PointerEventKind::Move,
    );
    trailing_tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(30.0, 100.0),
        PointerEventKind::Up,
    );
    assert!(
        *trailing_fired.borrow(),
        "RTL Trailing pan must arm on the left edge"
    );

    // Mixed-direction yield: an LTR child declining `Leading` (left edge, wide strip 40px)
    // must NOT exempt an RTL ancestor listening for `Leading` (right edge, narrow strip 10px).
    let ancestor_fired = Rc::new(RefCell::new(false));
    let mixed = View::new()
        .key("rtl_outer")
        .direction(Direction::Rtl)
        .with_style(|s| s.size(300.0, 200.0))
        .on_pan(
            PanGesture::new(PanAxis::Horizontal)
                .from_edge(PanEdge::Leading)
                .edge_width(10.0)
                .threshold(5.0),
            {
                let flag = Rc::clone(&ancestor_fired);
                move |phase| {
                    if matches!(phase, PanPhase::Begin { .. }) {
                        *flag.borrow_mut() = true;
                    }
                    EventResult::Consume
                }
            },
        )
        .child(
            View::new()
                .key("ltr_inner")
                .direction(Direction::Ltr)
                .with_style(|s| s.size(300.0, 200.0))
                .on_pan(
                    PanGesture::new(PanAxis::Horizontal)
                        .from_edge(PanEdge::Leading)
                        .edge_width(40.0)
                        .threshold(5.0),
                    |_| EventResult::Propagate,
                ),
        );
    let mut mixed_tree = ViewTree::new(mixed).unwrap();
    mixed_tree.compute_layout(300.0, 200.0).unwrap();
    let mut mixed_state = InteractionContext::new();
    // Press at x=25 (inside LTR child's left 40px strip, far from RTL ancestor's right edge).
    mixed_tree.handle_pointer_event(
        &mut mixed_state,
        PointerEvent::new(25.0, 100.0),
        PointerEventKind::Down,
    );
    mixed_tree.handle_pointer_event(
        &mut mixed_state,
        PointerEvent::new(45.0, 100.0),
        PointerEventKind::Move,
    );
    mixed_tree.handle_pointer_event(
        &mut mixed_state,
        PointerEvent::new(45.0, 100.0),
        PointerEventKind::Up,
    );
    assert!(
        !*ancestor_fired.borrow(),
        "LTR child declining physical left must not exempt RTL ancestor listening on physical right"
    );
}

#[test]
fn rtl_scroll_container_content_size_scroll_range_and_positive_offset_reveal() {
    use crate::api::Overflow;
    use crate::layout::Scroller;

    // 200px RTL horizontal scroll viewport containing three 120px children (360px total).
    // Taffy places child 0 at [80..200], child 1 at [-40..80], child 2 at [-160..-40].
    let root = View::new()
        .key("scroller")
        .direction(Direction::Rtl)
        .with_style(|s| {
            s.size(200.0, 100.0)
                .row()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true)
        })
        .children(vec![
            View::new()
                .key("first")
                .with_style(|s| s.width(120.0).height(100.0).flex_shrink(0.0)),
            View::new()
                .key("second")
                .with_style(|s| s.width(120.0).height(100.0).flex_shrink(0.0)),
            View::new()
                .key("third")
                .with_style(|s| s.width(120.0).height(100.0).flex_shrink(0.0)),
        ]);

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(200.0, 100.0).unwrap();

    let (content_w, _) = tree.content_size_by_key("scroller").unwrap();
    assert_approx(content_w, 360.0, "RTL horizontal scroll content width");
    let (scroll_w, scroll_h) = tree.scroll_range_by_key("scroller").unwrap();
    assert_approx(scroll_w, 160.0, "RTL horizontal reachable scroll range");
    assert_approx(scroll_h, 0.0, "no vertical overflow");

    // At rest (offset 0), first child sits flush right inside [80..200],
    // while third child sits off-screen to the left at [-160..-40].
    let (_, first_bounds) = tree.view_by_key("first").unwrap();
    let (_, third_bounds) = tree.view_by_key("third").unwrap();
    assert_approx(first_bounds.x, 80.0, "first child at RTL right start");
    assert_approx(third_bounds.x, -160.0, "third child overflows left");

    // Cached scroll container overscan at rest must allocate overscan on the
    // LEFT (where hidden RTL content sits), not on the right!
    let scene_rest = tree.generate_clipped_scene(&InteractionContext::new(), 0.0);
    let sc_rest = scene_rest
        .scroll_containers
        .iter()
        .find(|sc| sc.key == "scroller")
        .expect("cached scroll container");
    assert!(
        sc_rest.overscan[0] > 0.0 && sc_rest.overscan[2] == 0.0,
        "at RTL rest, overscan must extend left only: {:?}",
        sc_rest.overscan
    );

    // Scroll to the inline-end (left) edge via Scroller::child_translation_x() == +160.
    let mut scroller = Scroller::new().with_direction(ResolvedDirection::Rtl);
    scroller.set_bounds(content_w, 200.0, 100.0, 100.0);
    scroller.scroll_to_x(160.0, false);
    assert!(tree.set_scroll_offset_by_key("scroller", scroller.child_translation_x(), 0.0));

    // After scrolling by +160, the third child moves into [0..120] and is hit-testable!
    let hit_id = tree.node_at(60.0, 50.0).expect("hit scrolled third child");
    assert_eq!(
        hit_id,
        tree.find_view_by_key("third").unwrap(),
        "scrolling RTL container to inline-end must reveal third child on the left"
    );

    // Overscan at inline-end must now extend RIGHT (where hidden start content sits), not left.
    let scene_end = tree.generate_clipped_scene(&InteractionContext::new(), 0.0);
    let sc_end = scene_end
        .scroll_containers
        .iter()
        .find(|sc| sc.key == "scroller")
        .expect("cached scroll container");
    assert!(
        sc_end.overscan[0] == 0.0 && sc_end.overscan[2] > 0.0,
        "at RTL inline-end, overscan must extend right only: {:?}",
        sc_end.overscan
    );
}

#[test]
fn rtl_scroll_container_when_content_fits_has_zero_scroll_range() {
    use crate::api::Overflow;

    let root = View::new()
        .key("scroller")
        .direction(Direction::Rtl)
        .with_style(|s| s.size(200.0, 100.0).row().overflow(Overflow::Scroll))
        .child(
            View::new()
                .key("item")
                .with_style(|s| s.width(80.0).height(100.0)),
        );

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(200.0, 100.0).unwrap();
    let (content_w, _) = tree.content_size_by_key("scroller").unwrap();
    let (scroll_w, scroll_h) = tree.scroll_range_by_key("scroller").unwrap();
    assert_approx(content_w, 200.0, "fitting RTL container content width");
    assert_approx(
        scroll_w,
        0.0,
        "fitting RTL container horizontal scroll range",
    );
    assert_approx(scroll_h, 0.0, "fitting RTL container vertical scroll range");
    let (_, item_bounds) = tree.view_by_key("item").unwrap();
    assert_approx(
        item_bounds.x,
        120.0,
        "fitting RTL child anchors to right edge",
    );
}
