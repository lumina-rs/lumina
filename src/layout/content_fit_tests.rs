//! Unit and composition tests for [`Style::content_fit`] and [`PointerEvent::scale`].

use std::cell::Cell;
use std::rc::Rc;

use crate::api::design::Space;
use crate::api::{
    Color, ContentFit, EventResult, Overflow, PointerEvent, PointerEventKind, Style, Transition,
    View,
};
use crate::layout::{
    InteractionContext, NodeTransform, Rect, RenderTransform, TextMeasurer, ViewTree,
};

struct FixedMeasurer;

impl TextMeasurer for FixedMeasurer {
    fn measure_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        _max_width: Option<f32>,
        _font_weight: Option<u16>,
        _font_family: Option<&str>,
    ) -> (f32, f32) {
        (text.len() as f32 * font_size * 0.6, line_height)
    }
}

fn assert_approx(actual: f32, expected: f32, what: &str) {
    assert!(
        (actual - expected).abs() < 1e-3,
        "{what}: expected {expected}, got {actual}"
    );
}

fn assert_rect_approx(actual: Rect, expected: Rect, what: &str) {
    assert_approx(actual.x, expected.x, &format!("{what}.x"));
    assert_approx(actual.y, expected.y, &format!("{what}.y"));
    assert_approx(actual.width, expected.width, &format!("{what}.width"));
    assert_approx(actual.height, expected.height, &format!("{what}.height"));
}

#[test]
fn contain_scales_and_centers_wide_and_tall_containers() {
    let build = |fit| {
        View::new()
            .key("container")
            .style(Style::new().fill().content_fit(fit))
            .child(
                View::new()
                    .key("child")
                    .style(Style::new().size(400.0, 300.0).background(Color::RED)),
            )
    };

    // Wide container: height-constrained (scale = 600/300 = 2.0, width = 800, x = (1000-800)/2 = 100).
    let mut tree = ViewTree::new(build(ContentFit::Contain)).unwrap();
    tree.compute_layout(1000.0, 600.0).unwrap();
    let child_id = tree.find_view_by_key("child").unwrap();
    let expected = Rect::new(100.0, 0.0, 800.0, 600.0);
    assert_rect_approx(
        tree.get_rendered_bounds(child_id).unwrap(),
        expected,
        "wide contain rendered bounds",
    );
    assert_approx(
        tree.get_rendered_scale(child_id).unwrap(),
        2.0,
        "wide contain rendered scale",
    );

    // Painted regions agree with rendered bounds.
    let regions = tree.painted_regions();
    let region = regions
        .iter()
        .find(|r| r.key == "child")
        .expect("child region");
    assert_rect_approx(region.rect, expected, "wide contain painted_regions");

    // Flat quads and clipped scene quads agree with rendered bounds.
    let quads = tree.generate_quads();
    let child_quad = quads
        .iter()
        .find(|q| q.style.background == Color::RED)
        .unwrap();
    assert_approx(child_quad.position[0], 100.0, "quad x");
    assert_approx(child_quad.position[1], 0.0, "quad y");
    assert_approx(child_quad.size[0], 800.0, "quad w");
    assert_approx(child_quad.size[1], 600.0, "quad h");

    // Tall container: width-constrained (scale = 200/400 = 0.5, height = 150, y = (600-150)/2 = 225).
    tree.compute_layout(200.0, 600.0).unwrap();
    let expected_tall = Rect::new(0.0, 225.0, 200.0, 150.0);
    assert_rect_approx(
        tree.get_rendered_bounds(child_id).unwrap(),
        expected_tall,
        "tall contain rendered bounds",
    );
    assert_approx(
        tree.get_rendered_scale(child_id).unwrap(),
        0.5,
        "tall contain rendered scale",
    );
    let regions = tree.painted_regions();
    assert_rect_approx(
        regions.iter().find(|r| r.key == "child").unwrap().rect,
        expected_tall,
        "tall contain painted_regions",
    );
}

#[test]
fn cover_fills_container_and_centers_overflow() {
    let root = View::new()
        .key("container")
        .style(
            Style::new()
                .fill()
                .overflow(Overflow::Hidden)
                .content_fit(ContentFit::Cover),
        )
        .child(
            View::new()
                .key("child")
                .style(Style::new().size(400.0, 300.0).background(Color::BLUE)),
        );
    let mut tree = ViewTree::new(root).unwrap();
    // 1000×600: fx = 2.5, fy = 2.0 => cover scale = 2.5 => 1000×750, y = (600-750)/2 = -75.
    tree.compute_layout(1000.0, 600.0).unwrap();
    let child_id = tree.find_view_by_key("child").unwrap();
    assert_rect_approx(
        tree.get_rendered_bounds(child_id).unwrap(),
        Rect::new(0.0, -75.0, 1000.0, 750.0),
        "cover rendered bounds",
    );
    assert_approx(
        tree.get_rendered_scale(child_id).unwrap(),
        2.5,
        "cover scale",
    );

    // Clipped scene clips the overflow to the container's bounds (1000×600).
    let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 1.0);
    let child_group = scene
        .quad_groups
        .iter()
        .find(|g| g.quads.iter().any(|q| q.style.background == Color::BLUE))
        .expect("child group");
    assert_eq!(child_group.clip_rect, Some([0.0, 0.0, 1000.0, 600.0]));
}

#[test]
fn scale_down_never_upscales_above_one() {
    let root = View::new()
        .style(Style::new().fill().content_fit(ContentFit::ScaleDown))
        .child(
            View::new()
                .key("child")
                .style(Style::new().size(200.0, 100.0)),
        );
    let mut tree = ViewTree::new(root).unwrap();
    let child_id = tree.find_view_by_key("child").unwrap();

    // Larger container: stays at 1.0× centered.
    tree.compute_layout(800.0, 600.0).unwrap();
    assert_approx(
        tree.get_rendered_scale(child_id).unwrap(),
        1.0,
        "scale_down large",
    );
    assert_rect_approx(
        tree.get_rendered_bounds(child_id).unwrap(),
        Rect::new(300.0, 250.0, 200.0, 100.0),
        "scale_down large bounds",
    );

    // Smaller container: scales down to 0.5× centered.
    tree.compute_layout(100.0, 100.0).unwrap();
    assert_approx(
        tree.get_rendered_scale(child_id).unwrap(),
        0.5,
        "scale_down small",
    );
    assert_rect_approx(
        tree.get_rendered_bounds(child_id).unwrap(),
        Rect::new(0.0, 25.0, 100.0, 50.0),
        "scale_down small bounds",
    );
}

#[test]
fn fixed_scale_and_scale_bounds_clamp_cleanly() {
    let root = View::new()
        .style(
            Style::new()
                .fill()
                .content_fit(ContentFit::Contain)
                .content_fit_scale_bounds(0.25, 2.0),
        )
        .child(
            View::new()
                .key("child")
                .style(Style::new().size(400.0, 300.0)),
        );
    let mut tree = ViewTree::new(root).unwrap();
    let child_id = tree.find_view_by_key("child").unwrap();

    // Very small container (40×30 -> raw 0.1) clamps to min 0.25.
    tree.compute_layout(40.0, 30.0).unwrap();
    assert_approx(
        tree.get_rendered_scale(child_id).unwrap(),
        0.25,
        "min clamp",
    );
    assert_rect_approx(
        tree.get_rendered_bounds(child_id).unwrap(),
        Rect::new(-30.0, -22.5, 100.0, 75.0),
        "min clamped bounds",
    );

    // Very large container (2000×1500 -> raw 5.0) clamps to max 2.0.
    tree.compute_layout(2000.0, 1500.0).unwrap();
    assert_approx(tree.get_rendered_scale(child_id).unwrap(), 2.0, "max clamp");
    assert_rect_approx(
        tree.get_rendered_bounds(child_id).unwrap(),
        Rect::new(600.0, 450.0, 800.0, 600.0),
        "max clamped bounds",
    );

    // Fixed Scale(1.5) centers at 1.5×.
    let fixed = View::new()
        .style(Style::new().fill().content_fit(ContentFit::Scale(1.5)))
        .child(
            View::new()
                .key("child")
                .style(Style::new().size(200.0, 100.0)),
        );
    let mut fixed_tree = ViewTree::new(fixed).unwrap();
    fixed_tree.compute_layout(500.0, 400.0).unwrap();
    let cid = fixed_tree.find_view_by_key("child").unwrap();
    assert_approx(
        fixed_tree.get_rendered_scale(cid).unwrap(),
        1.5,
        "fixed scale",
    );
    assert_rect_approx(
        fixed_tree.get_rendered_bounds(cid).unwrap(),
        Rect::new(100.0, 125.0, 300.0, 150.0),
        "fixed scale bounds",
    );
}

#[test]
fn padding_and_border_define_the_fit_content_box() {
    // Container 460×380 with border 10 all around and padding (top=20, right=20, bottom=60, left=20):
    // content box = x: 30, y: 30, w: 460 - 20 - 40 = 400, h: 380 - 20 - 80 = 280.
    // Child 200×140 -> scale = min(400/200, 280/140) = 2.0 -> 400×280 at (30, 30).
    let root = View::new()
        .style(
            Style::new()
                .size(460.0, 380.0)
                .border(10.0, Color::WHITE)
                .padding_edges(
                    Space::Px(20.0),
                    Space::Px(20.0),
                    Space::Px(60.0),
                    Space::Px(20.0),
                )
                .content_fit(ContentFit::Contain),
        )
        .child(
            View::new()
                .key("child")
                .style(Style::new().size(200.0, 140.0)),
        );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(460.0, 380.0).unwrap();
    let child_id = tree.find_view_by_key("child").unwrap();
    assert_approx(
        tree.get_rendered_scale(child_id).unwrap(),
        2.0,
        "padded scale",
    );
    assert_rect_approx(
        tree.get_rendered_bounds(child_id).unwrap(),
        Rect::new(30.0, 30.0, 400.0, 280.0),
        "padded content box bounds",
    );
}

#[test]
fn fit_updates_in_same_layout_pass_and_invalidates_scene_cache() {
    let root = View::new()
        .key("container")
        .style(Style::new().fill().content_fit(ContentFit::Contain))
        .child(
            View::new()
                .key("child")
                .style(Style::new().size(400.0, 300.0).background(Color::GREEN)),
        );
    let mut tree = ViewTree::new(root).unwrap();
    let state = InteractionContext::new();
    let mut measurer = FixedMeasurer;

    let empty = std::collections::HashSet::new();
    tree.compute_layout_with_text(600.0, 600.0, &mut measurer)
        .unwrap();
    let scene1 = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    let q1 = scene1
        .quad_groups
        .iter()
        .flat_map(|g| g.quads.iter())
        .find(|q| q.style.background == Color::GREEN)
        .unwrap();
    assert_approx(q1.size[0], 600.0, "first frame width");
    assert_approx(q1.size[1], 450.0, "first frame height");
    assert_approx(q1.position[1], 75.0, "first frame y");

    // Resize without rebuild: the cached scene must immediately paint the new fit.
    tree.compute_layout_with_text(1000.0, 600.0, &mut measurer)
        .unwrap();
    let scene2 = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
    let q2 = scene2
        .quad_groups
        .iter()
        .flat_map(|g| g.quads.iter())
        .find(|q| q.style.background == Color::GREEN)
        .unwrap();
    assert_approx(q2.size[0], 800.0, "second frame width");
    assert_approx(q2.size[1], 600.0, "second frame height");
    assert_approx(q2.position[0], 100.0, "second frame x");
    assert_approx(q2.position[1], 0.0, "second frame y");
}

#[test]
fn fit_tracks_animate_size_on_every_frame_without_lag() {
    let build = |sidebar_w: f32| {
        View::new()
            .key("root")
            .style(Style::new().fill().row())
            .child(
                View::new()
                    .key("pane")
                    .style(
                        Style::new()
                            .flex(1.0)
                            .height_percent(100.0)
                            .content_fit(ContentFit::Contain),
                    )
                    .child(
                        View::new()
                            .key("scene")
                            .style(Style::new().size(400.0, 300.0)),
                    ),
            )
            .child(
                View::new()
                    .key("sidebar")
                    .style(Style::new().width(sidebar_w).height_percent(100.0))
                    .size_transition(Transition::spring(
                        std::time::Duration::from_millis(300),
                        0.0,
                    )),
            )
    };

    let mut tree = ViewTree::new(build(400.0)).unwrap();
    let mut state = InteractionContext::new();
    let mut measurer = FixedMeasurer;

    state
        .layout_frame(&mut tree, 1000.0, 600.0, 1.0 / 60.0, &mut measurer)
        .unwrap();
    // Initial pane is 600×600 => scale = 1.5, scene = 600×450 at (0, 75).
    let scene_id = tree.find_view_by_key("scene").unwrap();
    assert_approx(
        tree.get_rendered_scale(scene_id).unwrap(),
        1.5,
        "initial scale",
    );

    // Collapse sidebar to 0: pane widens on a spring every frame.
    tree.set_root(build(0.0)).unwrap();
    let mut saw_intermediate = false;
    for _ in 0..10 {
        state
            .layout_frame(&mut tree, 1000.0, 600.0, 1.0 / 60.0, &mut measurer)
            .unwrap();
        let pane_id = tree.find_view_by_key("pane").unwrap();
        let scene_id = tree.find_view_by_key("scene").unwrap();
        let pane_bounds = tree.get_rendered_bounds(pane_id).unwrap();
        let scene_bounds = tree.get_rendered_bounds(scene_id).unwrap();
        let expected_scale = (pane_bounds.width / 400.0).min(pane_bounds.height / 300.0);
        if pane_bounds.width > 605.0 && pane_bounds.width < 995.0 {
            saw_intermediate = true;
        }
        // Fit must match THIS frame's animated pane width, never the previous frame's.
        assert_approx(
            tree.get_rendered_scale(scene_id).unwrap(),
            expected_scale,
            "same-frame animated scale",
        );
        assert_approx(
            scene_bounds.x,
            (pane_bounds.width - 400.0 * expected_scale) * 0.5,
            "same-frame animated x",
        );
        assert_approx(
            scene_bounds.y,
            (pane_bounds.height - 300.0 * expected_scale) * 0.5,
            "same-frame animated y",
        );
    }
    assert!(saw_intermediate, "expected intermediate spring widths");
}

#[test]
fn hit_test_and_pointer_event_scale_match_fitted_descendants() {
    let seen_scale = Rc::new(Cell::new(0.0_f32));
    let seen_local = Rc::new(Cell::new((0.0_f32, 0.0_f32)));
    let seen_dims = Rc::new(Cell::new((0.0_f32, 0.0_f32)));
    let seen_scale_cb = seen_scale.clone();
    let seen_local_cb = seen_local.clone();
    let seen_dims_cb = seen_dims.clone();

    // Container 1000×600 fits 400×300 at scale 2.0, centered at x=100, y=0.
    // Descendant button is at scene (50, 40) size 100×60 -> painted at (200, 80) size 200×120.
    let root = View::new()
        .key("container")
        .style(Style::new().fill().content_fit(ContentFit::Contain))
        .child(
            View::new()
                .key("scene")
                .style(Style::new().size(400.0, 300.0))
                .child(
                    View::new()
                        .key("item")
                        .style(
                            Style::new()
                                .absolute()
                                .left(50.0)
                                .top(40.0)
                                .size(100.0, 60.0),
                        )
                        .on_pointer_down(move |e: &PointerEvent| {
                            seen_scale_cb.set(e.scale);
                            seen_local_cb.set((e.local_x, e.local_y));
                            seen_dims_cb.set((e.view_width, e.view_height));
                            EventResult::Consume
                        }),
                ),
        );

    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(1000.0, 600.0).unwrap();
    let container_id = tree.find_view_by_key("container").unwrap();
    let item_id = tree.find_view_by_key("item").unwrap();

    // Inside letterbox margin (50, 100) hits container, not scene/item.
    assert_eq!(tree.node_at(50.0, 100.0), Some(container_id));
    // Inside painted item at (250, 110) hits item.
    assert_eq!(tree.node_at(250.0, 110.0), Some(item_id));

    let mut state = InteractionContext::new();
    let handled = tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(250.0, 110.0),
        PointerEventKind::Down,
    );
    assert!(handled);
    assert_approx(seen_scale.get(), 2.0, "PointerEvent::scale");
    assert_approx(seen_local.get().0, 50.0, "local_x in painted px");
    assert_approx(seen_local.get().1, 30.0, "local_y in painted px");
    assert_approx(seen_dims.get().0, 200.0, "view_width in painted px");
    assert_approx(seen_dims.get().1, 120.0, "view_height in painted px");

    // Tree RenderTransform scale also folds into PointerEvent::scale.
    tree.set_transform(RenderTransform {
        scale: 0.5,
        pivot: Some((0.0, 0.0)),
        ..RenderTransform::default()
    });
    // Painted item (200..400, 80..200) scaled 0.5 about (0,0) -> (100..200, 40..100).
    let handled_rt = tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(125.0, 55.0),
        PointerEventKind::Down,
    );
    assert!(handled_rt);
    assert_approx(
        seen_scale.get(),
        1.0,
        "PointerEvent::scale with RenderTransform",
    );
}

#[test]
fn composes_with_app_node_transform_fit_outer_own_inner() {
    let root = View::new()
        .style(Style::new().fill().content_fit(ContentFit::Contain))
        .child(
            View::new()
                .key("child")
                .style(Style::new().size(400.0, 300.0)),
        );
    let mut tree = ViewTree::new(root).unwrap();
    // 1000×600 => fit.scale = 2.0, fit.offset = (100, 0).
    tree.compute_layout(1000.0, 600.0).unwrap();
    let child_id = tree.find_view_by_key("child").unwrap();

    // App sets its own pan/zoom/opacity on the fitted child.
    let own = NodeTransform {
        offset: (10.0, -5.0),
        scale: 0.5,
        opacity: 0.75,
    };
    assert!(tree.set_node_transform_by_key("child", own));
    // get_node_transform returns ONLY the app's own transform.
    assert_eq!(tree.get_node_transform(child_id), Some(&own));

    // Composed: offset = (100 + 10*2, 0 + -5*2) = (120, -10), scale = 2.0*0.5 = 1.0, opacity = 0.75.
    assert_rect_approx(
        tree.get_rendered_bounds(child_id).unwrap(),
        Rect::new(120.0, -10.0, 400.0, 300.0),
        "composed fit + own bounds",
    );
    assert_approx(
        tree.get_rendered_scale(child_id).unwrap(),
        1.0,
        "composed scale",
    );

    // Container resize updates fit without clobbering `own`.
    tree.compute_layout(200.0, 600.0).unwrap();
    assert_eq!(tree.get_node_transform(child_id), Some(&own));
    // New fit: scale = 0.5, offset = (0, 225). Composed: offset = (5, 222.5), scale = 0.25.
    assert_rect_approx(
        tree.get_rendered_bounds(child_id).unwrap(),
        Rect::new(5.0, 222.5, 100.0, 75.0),
        "composed bounds after resize",
    );
}

#[test]
fn nested_content_fit_containers_compose_multiplicatively() {
    let root = View::new()
        .style(Style::new().fill().content_fit(ContentFit::Contain))
        .child(
            View::new()
                .key("mid")
                .style(
                    Style::new()
                        .size(400.0, 300.0)
                        .content_fit(ContentFit::Scale(0.5)),
                )
                .child(
                    View::new()
                        .key("leaf")
                        .style(Style::new().size(200.0, 100.0)),
                ),
        );
    let mut tree = ViewTree::new(root).unwrap();
    // Outer 1000×600 fits 400×300 at 2.0× -> (100, 0, 800, 600).
    // Inner 400×300 fits 200×100 at 0.5× -> local (150, 125, 100, 50).
    // World leaf: x = 100 + 150*2 = 400, y = 0 + 125*2 = 250, size = 200×100, scale = 1.0.
    tree.compute_layout(1000.0, 600.0).unwrap();
    let leaf_id = tree.find_view_by_key("leaf").unwrap();
    assert_approx(
        tree.get_rendered_scale(leaf_id).unwrap(),
        1.0,
        "nested scale",
    );
    assert_rect_approx(
        tree.get_rendered_bounds(leaf_id).unwrap(),
        Rect::new(400.0, 250.0, 200.0, 100.0),
        "nested leaf bounds",
    );
}

#[test]
fn multiple_children_fit_independently_and_do_not_inflate_container() {
    let root = View::new()
        .style(
            Style::new()
                .size(300.0, 200.0)
                .content_fit(ContentFit::Contain),
        )
        .child(
            View::new()
                .key("wide")
                .style(Style::new().size(600.0, 200.0)),
        )
        .child(
            View::new()
                .key("tall")
                .style(Style::new().size(100.0, 400.0)),
        );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let root_bounds = tree.get_bounds(tree.root().id()).unwrap();
    assert_rect_approx(
        root_bounds,
        Rect::new(0.0, 0.0, 300.0, 200.0),
        "container size",
    );

    let wide_id = tree.find_view_by_key("wide").unwrap();
    let tall_id = tree.find_view_by_key("tall").unwrap();
    // wide 600×200 in 300×200 -> 0.5× -> 300×100 at (0, 50)
    assert_rect_approx(
        tree.get_rendered_bounds(wide_id).unwrap(),
        Rect::new(0.0, 50.0, 300.0, 100.0),
        "wide child",
    );
    // tall 100×400 in 300×200 -> 0.5× -> 50×200 at (125, 0)
    assert_rect_approx(
        tree.get_rendered_bounds(tall_id).unwrap(),
        Rect::new(125.0, 0.0, 50.0, 200.0),
        "tall child",
    );
}

#[test]
fn patch_subtree_preserves_fit_on_visual_patch_and_updates_on_mode_change() {
    let child_view = |color: Color| {
        View::new()
            .key("child")
            .style(Style::new().size(400.0, 300.0).background(color))
    };
    let root = View::new()
        .key("container")
        .style(
            Style::new()
                .size(800.0, 600.0)
                .content_fit(ContentFit::Contain),
        )
        .child(child_view(Color::RED));
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Visual-only patch on fitted child: layout_changed is false, fit transform survives!
    let layout_changed = tree
        .patch_subtree("child", child_view(Color::BLUE))
        .unwrap();
    assert!(
        !layout_changed,
        "visual-only patch should not trigger relayout"
    );
    let cid = tree.find_view_by_key("child").unwrap();
    assert_approx(
        tree.get_rendered_scale(cid).unwrap(),
        2.0,
        "fit preserved across visual patch",
    );
    assert_rect_approx(
        tree.get_rendered_bounds(cid).unwrap(),
        Rect::new(0.0, 0.0, 800.0, 600.0),
        "bounds preserved across visual patch",
    );

    // Changing container's content_fit via patch_subtree reports layout_changed = true.
    let updated_container = View::new()
        .key("container")
        .style(
            Style::new()
                .size(800.0, 600.0)
                .content_fit(ContentFit::Scale(0.5)),
        )
        .child(child_view(Color::BLUE));
    let mode_changed = tree.patch_subtree("container", updated_container).unwrap();
    assert!(
        mode_changed,
        "changing content_fit must mark layout changed"
    );
    tree.compute_layout(800.0, 600.0).unwrap();
    let cid = tree.find_view_by_key("child").unwrap();
    assert_approx(
        tree.get_rendered_scale(cid).unwrap(),
        0.5,
        "patched content_fit scale",
    );
    assert_rect_approx(
        tree.get_rendered_bounds(cid).unwrap(),
        Rect::new(300.0, 225.0, 200.0, 150.0),
        "patched content_fit bounds",
    );
}

#[test]
fn clipped_culling_keeps_scaled_down_child_visible() {
    // 1000×1000 child scaled down to 0.2× inside a 200×200 Overflow::Hidden container
    // positioned at (500, 500) — must NOT be culled by is_child_outside_clip.
    let root = View::new().style(Style::new().size(800.0, 800.0)).child(
        View::new()
            .style(
                Style::new()
                    .absolute()
                    .left(500.0)
                    .top(500.0)
                    .size(200.0, 200.0)
                    .overflow(Overflow::Hidden)
                    .content_fit(ContentFit::Contain),
            )
            .child(
                View::new()
                    .key("big")
                    .style(Style::new().size(1000.0, 1000.0).background(Color::RED)),
            ),
    );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 800.0).unwrap();
    let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 1.0);
    let red = scene
        .quad_groups
        .iter()
        .flat_map(|g| g.quads.iter())
        .find(|q| q.style.background == Color::RED)
        .expect("scaled-down child must not be culled");
    assert_approx(red.position[0], 500.0, "culled check x");
    assert_approx(red.position[1], 500.0, "culled check y");
    assert_approx(red.size[0], 200.0, "culled check w");
    assert_approx(red.size[1], 200.0, "culled check h");
}

#[test]
fn degenerate_sizes_and_non_finite_scales_never_produce_nan() {
    let cases = [
        (0.0, 0.0, 400.0, 300.0, ContentFit::Contain),
        (400.0, 300.0, 0.0, 0.0, ContentFit::Contain),
        (0.0, 0.0, 0.0, 0.0, ContentFit::Cover),
        (400.0, 300.0, 200.0, 100.0, ContentFit::Scale(f32::NAN)),
        (400.0, 300.0, 200.0, 100.0, ContentFit::Scale(f32::INFINITY)),
        (400.0, 300.0, 200.0, 100.0, ContentFit::Scale(-3.0)),
    ];
    for (cw, ch, w, h, fit) in cases {
        let root = View::new()
            .style(
                Style::new()
                    .size(cw, ch)
                    .content_fit(fit)
                    .content_fit_scale_bounds(f32::NAN, -1.0),
            )
            .child(View::new().key("c").style(Style::new().size(w, h)));
        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(cw, ch).unwrap();
        let cid = tree.find_view_by_key("c").unwrap();
        let b = tree.get_rendered_bounds(cid).unwrap();
        let s = tree.get_rendered_scale(cid).unwrap();
        assert!(b.x.is_finite() && b.y.is_finite() && b.width.is_finite() && b.height.is_finite());
        assert!(s.is_finite() && s >= 0.0);
    }
}

#[test]
fn layout_hash_distinguishes_content_fit_and_bounds() {
    let base = Style::new();
    let contain = Style::new().content_fit(ContentFit::Contain);
    let cover = Style::new().content_fit(ContentFit::Cover);
    let scale_down = Style::new().content_fit(ContentFit::ScaleDown);
    let scale_1 = Style::new().content_fit(ContentFit::Scale(1.0));
    let scale_2 = Style::new().content_fit(ContentFit::Scale(2.0));
    let bounded = Style::new()
        .content_fit(ContentFit::Contain)
        .content_fit_scale_bounds(0.25, 4.0);

    assert_ne!(base.layout_hash(), contain.layout_hash());
    assert_ne!(contain.layout_hash(), cover.layout_hash());
    assert_ne!(contain.layout_hash(), scale_down.layout_hash());
    assert_ne!(scale_1.layout_hash(), scale_2.layout_hash());
    assert_ne!(contain.layout_hash(), bounded.layout_hash());
    assert_eq!(
        Style::new()
            .content_fit(ContentFit::Scale(-0.0))
            .layout_hash(),
        Style::new()
            .content_fit(ContentFit::Scale(0.0))
            .layout_hash()
    );
}

#[test]
fn auto_sized_flex_row_child_keeps_natural_width_under_content_fit() {
    // A flex row with three 150×100 items (natural width 450) inside a 225×200
    // ContentFit::Contain container should keep its natural size (450×100) and
    // scale down to 0.5× (225×50 centered at y=75), rather than shrinking its
    // flex items to 225px before fitting.
    let item = || View::new().style(Style::new().size(150.0, 100.0).flex_shrink(0.0));
    let root = View::new()
        .style(
            Style::new()
                .size(225.0, 200.0)
                .content_fit(ContentFit::Contain),
        )
        .child(
            View::new()
                .key("row")
                .style(Style::new().row())
                .children(vec![item(), item(), item()]),
        );
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(225.0, 200.0).unwrap();
    let row_id = tree.find_view_by_key("row").unwrap();
    let natural = tree.get_bounds(row_id).unwrap();
    assert_approx(natural.width, 450.0, "natural row width");
    assert_approx(natural.height, 100.0, "natural row height");
    assert_approx(tree.get_rendered_scale(row_id).unwrap(), 0.5, "scaled row");
    assert_rect_approx(
        tree.get_rendered_bounds(row_id).unwrap(),
        Rect::new(0.0, 75.0, 225.0, 50.0),
        "fitted row bounds",
    );
}
