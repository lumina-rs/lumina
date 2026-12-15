//! Size transitions driven through [`InteractionContext::layout_frame`], as
//! the app runner and the headless context drive them.

use super::*;
use crate::api::{ChildAnimation, Color, MotionPreference, Space, Style, View};

const DT: f32 = 1.0 / 120.0;
const WIDTH: f32 = 300.0;
const HEIGHT: f32 = 200.0;

/// Measures every run as nothing: these trees hold no text.
struct NoText;

impl TextMeasurer for NoText {
    fn measure_text(
        &mut self,
        _text: &str,
        _font_size: f32,
        _line_height: f32,
        _max_width: Option<f32>,
        _font_weight: Option<u16>,
        _font_family: Option<&str>,
    ) -> (f32, f32) {
        (0.0, 0.0)
    }
}

/// A 20px-tall row as wide as the window: `a`, sized by `a_style` and
/// animating its size, then `b`, which flexes into the rest.
fn row(a_style: Style) -> View {
    View::new()
        .style(
            Style::new()
                .row()
                .gap(Space::Px(0.0))
                .width_percent(100.0)
                .height(20.0),
        )
        .children(vec![
            View::new()
                .key("a")
                .style(a_style.height(20.0).background(Color::RED))
                .animate_size(),
            View::new().key("b").style(
                Style::new()
                    .flex_grow(1.0)
                    .height(20.0)
                    .background(Color::BLUE),
            ),
        ])
}

fn frame_at(ctx: &mut InteractionContext, tree: &mut ViewTree, width: f32) {
    ctx.layout_frame(tree, width, HEIGHT, DT, &mut NoText)
        .expect("layout");
}

fn frame(ctx: &mut InteractionContext, tree: &mut ViewTree) {
    frame_at(ctx, tree, WIDTH);
}

fn bounds(tree: &ViewTree, key: &str) -> Rect {
    tree.get_bounds(tree.find_view_by_key(key).expect("key"))
        .expect("bounds")
}

/// Lays out frames until no size moves, returning how many it took.
fn settle(ctx: &mut InteractionContext, tree: &mut ViewTree, width: f32) -> usize {
    for n in 1..=600 {
        frame_at(ctx, tree, width);
        if !tree.has_animating_sizes() {
            return n;
        }
    }
    panic!("the size spring never landed");
}

#[test]
fn a_spring_from_a_percentage_to_pixels_lands_on_the_natural_layout() {
    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(row(Style::new().width_percent(60.0))).expect("tree");
    frame(&mut ctx, &mut tree);
    assert_eq!(bounds(&tree, "a").width, 180.0);

    tree.set_root(row(Style::new().width(40.0)))
        .expect("rebuild");
    frame(&mut ctx, &mut tree);
    let first = bounds(&tree, "a").width;
    assert!(
        first < 180.0 && first > 150.0,
        "the first frame starts from the painted size, got {first}"
    );
    assert!(tree.has_animating_sizes());

    settle(&mut ctx, &mut tree, WIDTH);
    let mut natural = ViewTree::new(row(Style::new().width(40.0))).expect("tree");
    natural.compute_layout(WIDTH, HEIGHT).expect("layout");
    assert_eq!(bounds(&tree, "a"), bounds(&natural, "a"));
    assert_eq!(bounds(&tree, "b"), bounds(&natural, "b"));
}

#[test]
fn a_settled_spring_leaves_the_styles_as_written() {
    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(row(Style::new().width_percent(60.0))).expect("tree");
    frame(&mut ctx, &mut tree);
    tree.set_root(row(Style::new().width_percent(10.0)))
        .expect("rebuild");
    frame(&mut ctx, &mut tree);

    let node = tree
        .get_node_for_view(tree.find_view_by_key("a").expect("a"))
        .expect("node");
    assert_eq!(
        tree.layout.style(node).expect("style").size.width,
        taffy::style::Dimension::percent(0.1),
        "a pin lasts one pass"
    );

    settle(&mut ctx, &mut tree, WIDTH);
    let node = tree
        .get_node_for_view(tree.find_view_by_key("a").expect("a"))
        .expect("node");
    assert_eq!(
        tree.layout.style(node).expect("style").size.width,
        taffy::style::Dimension::percent(0.1)
    );
}

#[test]
fn a_window_resize_tracks_the_edge() {
    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(row(Style::new().width_percent(50.0))).expect("tree");
    frame(&mut ctx, &mut tree);
    frame_at(&mut ctx, &mut tree, WIDTH + 100.0);
    assert!(!tree.has_animating_sizes(), "the window is being dragged");
    assert_eq!(bounds(&tree, "a").width, 200.0);
    assert_eq!(bounds(&tree, "b").width, 200.0);

    // A rebuild at the new size still animates.
    tree.set_root(row(Style::new().width_percent(25.0)))
        .expect("rebuild");
    frame_at(&mut ctx, &mut tree, WIDTH + 100.0);
    assert!(tree.has_animating_sizes());
}

#[test]
fn a_retarget_mid_flight_continues_from_the_current_size() {
    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(row(Style::new().width(40.0))).expect("tree");
    frame(&mut ctx, &mut tree);
    tree.set_root(row(Style::new().width_percent(50.0)))
        .expect("rebuild");
    for _ in 0..6 {
        frame(&mut ctx, &mut tree);
    }
    let before = bounds(&tree, "a").width;
    let step = before - {
        frame(&mut ctx, &mut tree);
        bounds(&tree, "a").width
    };
    let before = before - step;

    // The window widens by 100px: the natural width jumps by 50.
    frame_at(&mut ctx, &mut tree, WIDTH + 100.0);
    let after = bounds(&tree, "a").width;
    assert!(
        after > before && after - before < 2.0 * step.abs() + 1.0,
        "the resize frame moves on from {before} by about a frame's step ({step}), got {after}"
    );

    settle(&mut ctx, &mut tree, WIDTH + 100.0);
    assert_eq!(bounds(&tree, "a").width, 200.0);
}

#[test]
fn siblings_that_flex_reflow_on_every_frame() {
    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(row(Style::new().width(200.0))).expect("tree");
    frame(&mut ctx, &mut tree);
    tree.set_root(row(Style::new().width(0.0)))
        .expect("rebuild");

    let mut widths = Vec::new();
    loop {
        frame(&mut ctx, &mut tree);
        let a = bounds(&tree, "a");
        let b = bounds(&tree, "b");
        assert_eq!(b.x, a.width, "b starts where a ends");
        assert_eq!(b.width, WIDTH - a.width, "b fills the rest");
        widths.push(a.width);
        if !tree.has_animating_sizes() {
            break;
        }
    }
    assert!(widths.len() > 10, "the collapse takes frames, not one");
    // Layout rounds to whole pixels, so the slow tail holds a width for a
    // frame here and there; it never widens.
    assert!(
        widths.windows(2).all(|w| w[1] <= w[0]),
        "a only narrows until it lands: {widths:?}"
    );
    assert_eq!(widths.last(), Some(&0.0));
}

/// A column whose children FLIP: `a` (height animating) above `c`, with an
/// optional `x` between them.
fn flip_column(a_height: f32, with_x: bool) -> View {
    let mut children = vec![
        View::new()
            .key("a")
            .style(Style::new().width(100.0).height(a_height))
            .animate_size(),
    ];
    if with_x {
        children.push(
            View::new()
                .key("x")
                .style(Style::new().width(100.0).height(30.0)),
        );
    }
    children.push(
        View::new()
            .key("c")
            .style(Style::new().width(100.0).height(20.0)),
    );
    View::new()
        .style(
            Style::new()
                .column()
                .gap(Space::Px(0.0))
                .width(WIDTH)
                .height(HEIGHT),
        )
        .animate_children(ChildAnimation::new())
        .children(children)
}

/// Where `key` is painted: its laid-out box plus its presence offset.
fn painted_y(tree: &ViewTree, key: &str) -> f32 {
    let id = tree.find_view_by_key(key).expect("key");
    let offset = tree.get_node_transform(id).map_or(0.0, |nt| nt.offset.1);
    tree.get_bounds(id).expect("bounds").y + offset
}

#[test]
fn a_flipped_child_is_not_chased_by_the_reflow() {
    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(flip_column(20.0, false)).expect("tree");
    frame(&mut ctx, &mut tree);
    ctx.update_presence_animations(&mut tree, DT);
    for _ in 0..120 {
        frame(&mut ctx, &mut tree);
        ctx.update_presence_animations(&mut tree, DT);
    }
    assert_eq!(painted_y(&tree, "c"), 20.0);

    tree.set_root(flip_column(60.0, false)).expect("rebuild");
    let mut inserted = false;
    loop {
        frame(&mut ctx, &mut tree);
        ctx.update_presence_animations(&mut tree, DT);
        let a = bounds(&tree, "a");
        if !inserted {
            assert_eq!(
                painted_y(&tree, "c"),
                a.height,
                "c sits on a's painted edge, with no glide of its own"
            );
        }
        if !inserted && a.height > 40.0 {
            // A genuine move mid-flight still glides: `x` arrives above `c`.
            let before = painted_y(&tree, "c");
            tree.set_root(flip_column(60.0, true)).expect("rebuild");
            frame(&mut ctx, &mut tree);
            ctx.update_presence_animations(&mut tree, DT);
            let reflow = bounds(&tree, "a").height - a.height;
            let glide = painted_y(&tree, "c") - before - reflow;
            assert!(
                glide.abs() < 2.0,
                "c moves by a's reflow ({reflow}) and one tick of its glide, not 30px: {glide}"
            );
            let c = tree.find_view_by_key("c").expect("c");
            let offset = tree.get_node_transform(c).map_or(0.0, |nt| nt.offset.1);
            assert!(
                offset < -25.0,
                "c glides down to make room, offset {offset}"
            );
            inserted = true;
        }
        if !tree.has_animating_sizes() {
            break;
        }
    }
    assert!(inserted);
}

#[test]
fn reduced_motion_lands_at_once() {
    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(row(Style::new().width(200.0))).expect("tree");
    tree.set_motion_preference(MotionPreference::Reduce);
    frame(&mut ctx, &mut tree);
    tree.set_root(row(Style::new().width(10.0)))
        .expect("rebuild");
    frame(&mut ctx, &mut tree);
    assert!(!tree.has_animating_sizes());
    assert_eq!(bounds(&tree, "a").width, 10.0);
    assert_eq!(bounds(&tree, "b").x, 10.0);
}

#[test]
fn a_views_first_frame_is_at_its_natural_size() {
    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().row().width(WIDTH).height(20.0))
            .child(View::new().key("b").style(Style::new().flex_grow(1.0))),
    )
    .expect("tree");
    frame(&mut ctx, &mut tree);
    tree.set_root(row(Style::new().width(120.0)))
        .expect("rebuild");
    frame(&mut ctx, &mut tree);
    assert!(!tree.has_animating_sizes());
    assert_eq!(bounds(&tree, "a").width, 120.0);
}

#[test]
fn opting_out_lands_at_once_and_opting_back_in_moves_from_there() {
    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(row(Style::new().width(200.0))).expect("tree");
    frame(&mut ctx, &mut tree);
    tree.set_root(row(Style::new().width(20.0)))
        .expect("rebuild");
    frame(&mut ctx, &mut tree);
    assert!(tree.has_animating_sizes());

    // A divider drag rebuilds its pane without the transition, so the edge
    // tracks the pointer.
    tree.set_root(
        View::new()
            .style(Style::new().row().width(WIDTH).height(20.0))
            .children(vec![
                View::new()
                    .key("a")
                    .style(Style::new().width(90.0).height(20.0)),
                View::new()
                    .key("b")
                    .style(Style::new().flex_grow(1.0).height(20.0)),
            ]),
    )
    .expect("rebuild");
    frame(&mut ctx, &mut tree);
    assert!(!tree.has_animating_sizes());
    assert_eq!(bounds(&tree, "a").width, 90.0);

    // Released, the next change moves from where the drag left it.
    tree.set_root(row(Style::new().width(250.0)))
        .expect("rebuild");
    frame(&mut ctx, &mut tree);
    let width = bounds(&tree, "a").width;
    assert!(
        width > 90.0 && width < 120.0,
        "a starts from 90 toward 250, got {width}"
    );
}

#[test]
fn a_view_that_leaves_the_tree_takes_its_record_with_it() {
    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(row(Style::new().width(200.0))).expect("tree");
    frame(&mut ctx, &mut tree);
    tree.set_root(row(Style::new().width(20.0)))
        .expect("rebuild");
    frame(&mut ctx, &mut tree);
    assert!(tree.size_springs.contains_key("a"));

    tree.set_root(View::new().style(Style::new().width(WIDTH).height(20.0)))
        .expect("rebuild");
    frame(&mut ctx, &mut tree);
    assert!(tree.size_springs.is_empty());
    assert!(!tree.has_animating_sizes());
}

#[test]
fn animate_height_springs_y_while_width_tracks_immediately() {
    let build = |w: f32, h: f32| {
        View::new()
            .style(
                Style::new()
                    .column()
                    .gap(Space::Px(0.0))
                    .width(WIDTH)
                    .height(HEIGHT),
            )
            .children(vec![
                View::new()
                    .key("box")
                    .style(Style::new().width(w).height(h))
                    .animate_height(),
                View::new()
                    .key("below")
                    .style(Style::new().width(w).height(20.0)),
            ])
    };

    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(build(120.0, 0.0)).expect("tree");
    frame(&mut ctx, &mut tree);
    assert_eq!(bounds(&tree, "box").width, 120.0);
    assert_eq!(bounds(&tree, "box").height, 0.0);
    assert_eq!(bounds(&tree, "below").y, 0.0);

    // Change BOTH width and height: width must snap at once while height springs.
    tree.set_root(build(240.0, 100.0)).expect("rebuild");
    frame(&mut ctx, &mut tree);
    assert!(tree.has_animating_sizes());
    assert_eq!(
        bounds(&tree, "box").width,
        240.0,
        "width is not animated by animate_height"
    );
    let mid_h = bounds(&tree, "box").height;
    assert!(
        mid_h > 0.0 && mid_h < 100.0,
        "height springs from 0 toward 100, got {mid_h}"
    );
    assert!((bounds(&tree, "below").y - mid_h).abs() < 0.01);

    settle(&mut ctx, &mut tree, WIDTH);
    assert_eq!(bounds(&tree, "box").height, 100.0);
    assert_eq!(bounds(&tree, "below").y, 100.0);
}

#[test]
fn translating_an_ancestor_by_fractional_pixels_does_not_start_a_size_spring() {
    // A percentage-width animating child (e.g. a ProgressBar fill) inside a
    // fractional-width container shifts its cumulative pixel-rounded width by
    // ±1 px as an ancestor translates by sub-pixel pan offsets, even though its
    // unrounded layout size is invariant.
    let build = |pan_x: f32| {
        let card = |key: &'static str, content_w: f32, pct: f32| {
            View::new()
                .key(key)
                .style(
                    Style::new()
                        .column()
                        .flex_grow(1.0)
                        .min_width(0.0)
                        .gap(Space::Px(0.0)),
                )
                .children(vec![
                    View::new().style(Style::new().width(content_w).height(16.0)),
                    View::new()
                        .style(Style::new().width_percent(100.0).height(6.0))
                        .child(
                            View::new()
                                .key(format!("{key}-fill"))
                                .style(Style::new().width_percent(pct).height_percent(100.0))
                                .animate_size(),
                        ),
                ])
        };

        let surface = View::new()
            .key("surface")
            .style(Style::new().absolute().left(pan_x).top(0.0))
            .child(
                View::new()
                    .style(
                        Style::new()
                            .row()
                            .width(800.0)
                            .height(100.0)
                            .gap(Space::Px(12.0)),
                    )
                    .children(vec![
                        card("c1", 110.0, 67.0),
                        card("c2", 99.0, 73.0),
                        card("c3", 63.0, 83.0),
                    ]),
            );

        View::new()
            .style(Style::new().width(1000.0).height(200.0))
            .child(surface)
    };

    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(build(0.0)).expect("tree");
    ctx.layout_frame(&mut tree, 1000.0, 200.0, DT, &mut NoText)
        .expect("layout");
    let baseline = [
        bounds(&tree, "c1").width,
        bounds(&tree, "c2").width,
        bounds(&tree, "c3").width,
    ];

    // Pan across sub-pixel offsets covering the full fractional cycle.
    for step in 1..=25 {
        let pan_x = step as f32 * 0.37;
        tree.set_root(build(pan_x)).expect("rebuild");
        ctx.layout_frame(&mut tree, 1000.0, 200.0, DT, &mut NoText)
            .expect("layout");
        assert!(
            !tree.has_animating_sizes(),
            "pan_x={pan_x} must not start a spurious size spring"
        );
        let widths = [
            bounds(&tree, "c1").width,
            bounds(&tree, "c2").width,
            bounds(&tree, "c3").width,
        ];
        for (i, (w, base)) in widths.iter().zip(baseline.iter()).enumerate() {
            assert!(
                (*w - *base).abs() <= 1.0,
                "card {i} width jumped from {base} to {w} at pan_x={pan_x}"
            );
        }
    }
}

#[test]
fn percentage_sized_animating_child_does_not_inflate_auto_basis_flex_ancestor() {
    // When a percentage-sized animating child (e.g. a ProgressBar fill) changes
    // value inside a `flex_grow: 1` (auto-basis) sibling card, pinning it
    // during its spring must not turn it into an intrinsic pixel width that
    // expands its card and shrinks its siblings until the spring lands.
    let build = |pct2: f32| {
        let card = |key: &'static str, content_w: f32, pct: f32| {
            View::new()
                .key(key)
                .style(
                    Style::new()
                        .column()
                        .flex_grow(1.0)
                        .min_width(0.0)
                        .gap(Space::Px(0.0)),
                )
                .children(vec![
                    View::new().style(Style::new().width(content_w).height(16.0)),
                    View::new()
                        .style(Style::new().width_percent(100.0).height(6.0))
                        .child(
                            View::new()
                                .key(format!("{key}-fill"))
                                .style(Style::new().width_percent(pct).height_percent(100.0))
                                .animate_size(),
                        ),
                ])
        };

        View::new()
            .style(
                Style::new()
                    .row()
                    .width(800.0)
                    .height(100.0)
                    .gap(Space::Px(12.0)),
            )
            .children(vec![
                card("c1", 110.0, 67.0),
                card("c2", 99.0, pct2),
                card("c3", 63.0, 83.0),
            ])
    };

    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(build(73.0)).expect("tree");
    ctx.layout_frame(&mut tree, 800.0, 100.0, DT, &mut NoText)
        .expect("layout");
    let baseline = [
        bounds(&tree, "c1").width,
        bounds(&tree, "c2").width,
        bounds(&tree, "c3").width,
    ];
    let start_fill = bounds(&tree, "c2-fill").width;

    tree.set_root(build(40.0)).expect("rebuild");
    ctx.layout_frame(&mut tree, 800.0, 100.0, DT, &mut NoText)
        .expect("layout");
    assert!(
        tree.has_animating_sizes(),
        "fill must animate on value change"
    );
    let mid_fill = bounds(&tree, "c2-fill").width;
    assert!(
        mid_fill < start_fill && mid_fill > baseline[1] * 0.4,
        "fill should be mid-spring between {start_fill} and {}, got {mid_fill}",
        baseline[1] * 0.4
    );

    // Every card width must remain unchanged throughout the fill spring.
    loop {
        let widths = [
            bounds(&tree, "c1").width,
            bounds(&tree, "c2").width,
            bounds(&tree, "c3").width,
        ];
        assert_eq!(
            widths, baseline,
            "animating a percentage fill must not reflow sibling flex cards"
        );
        if !tree.has_animating_sizes() {
            break;
        }
        ctx.layout_frame(&mut tree, 800.0, 100.0, DT, &mut NoText)
            .expect("layout");
    }
}

#[test]
fn size_spring_invalidates_cached_ancestor_scene_fragments_until_landing() {
    // Mirrors an artboard shrinking from Desktop (800px) to Mobile (390px)
    // with a ProgressBar fill inside a fixed-height track. On frame 1 after
    // the artboard shrinks, the fill's size spring is still near the old width
    // and the ancestor fragment caches that intermediate quad. Subsequent
    // spring ticks happen with no rebuild and no change to the ancestor's own
    // bounds, so `animate_sizes` must invalidate the scene cache for the
    // moving view — otherwise the cached ancestor replays the stale wide quad
    // forever until something else moves it (like panning the canvas).
    let build_canvas = |artboard_w: f32| {
        View::new()
            .key("canvas")
            .style(Style::new().width(1000.0).height(200.0))
            .child(
                View::new()
                    .key("artboard")
                    .style(
                        Style::new()
                            .width(artboard_w)
                            .height(100.0)
                            .background(Color::WHITE),
                    )
                    .child(
                        View::new()
                            .style(
                                Style::new()
                                    .width_percent(100.0)
                                    .height(8.0)
                                    .background(Color::BLACK),
                            )
                            .child(
                                View::new()
                                    .style(
                                        Style::new()
                                            .width_percent(67.0)
                                            .height_percent(100.0)
                                            .background(Color::BLUE),
                                    )
                                    .animate_size(),
                            ),
                    ),
            )
    };

    let blue_quad_width = |scene: &crate::layout::SceneOutput| -> f32 {
        scene
            .quad_groups
            .iter()
            .flat_map(|g| g.quads.iter())
            .find(|q| q.style.background == Color::BLUE)
            .expect("fill quad present in scene")
            .size[0]
    };

    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(1000.0).height(200.0))
            .child(build_canvas(800.0)),
    )
    .expect("tree");
    // Prime the component subtree via patch_subtree so auto-keys stabilize
    // under the component's key prefix, just as `component("canvas", ...)` does.
    tree.patch_subtree("canvas", build_canvas(800.0))
        .expect("prime patch");
    ctx.layout_frame(&mut tree, 1000.0, 200.0, DT, &mut NoText)
        .expect("layout");
    let initial_scene = tree.generate_clipped_scene(&ctx, 1.0);
    assert!(
        (blue_quad_width(&initial_scene) - 536.0).abs() < 1.0,
        "initial fill quad should be 67% of 800 = 536, got {}",
        blue_quad_width(&initial_scene)
    );

    // Shrink the artboard to Mobile width (390px) via patch_subtree, matching
    // how lumina-builder updates the canvas component.
    tree.patch_subtree("canvas", build_canvas(390.0))
        .expect("patch");
    ctx.layout_frame(&mut tree, 1000.0, 200.0, DT, &mut NoText)
        .expect("layout");
    assert!(
        tree.has_animating_sizes(),
        "fill should spring from 536px toward 261.3px"
    );
    let _frame1_scene = tree.generate_clipped_scene(&ctx, 1.0);

    // Drive the spring to rest with no rebuilds and no ancestor movement.
    let mut steps = 0;
    let mut last_scene = _frame1_scene;
    while tree.has_animating_sizes() {
        ctx.layout_frame(&mut tree, 1000.0, 200.0, DT, &mut NoText)
            .expect("layout");
        last_scene = tree.generate_clipped_scene(&ctx, 1.0);
        steps += 1;
        assert!(steps < 600, "size spring never settled");
    }

    let expected = 390.0 * 0.67;
    let rendered = blue_quad_width(&last_scene);
    assert!(
        (rendered - expected).abs() < 1.0,
        "settled fill quad must match Mobile width ({expected}), got {rendered} (stale cached fragment!)"
    );
}

#[test]
fn nested_percentage_animating_child_tracks_animating_ancestor_reciprocally() {
    use std::time::Duration;
    let spring = Transition::spring(Duration::from_millis(220), 0.0);
    let build = |sidebar_w: f32| {
        View::new()
            .style(
                Style::new()
                    .row()
                    .gap(Space::Px(0.0))
                    .width(1000.0)
                    .height(200.0),
            )
            .children(vec![
                View::new()
                    .key("sidebar")
                    .style(
                        Style::new()
                            .width(sidebar_w)
                            .height_percent(100.0)
                            .flex_shrink(0.0),
                    )
                    .width_transition(spring),
                View::new()
                    .key("main")
                    .style(
                        Style::new()
                            .row()
                            .gap(Space::Px(0.0))
                            .flex_grow(1.0)
                            .min_width(0.0)
                            .height_percent(100.0),
                    )
                    .children(vec![
                        View::new()
                            .key("inner-first")
                            .style(
                                Style::new()
                                    .width_percent(67.0)
                                    .flex_grow(1.0)
                                    .flex_shrink(1.0)
                                    .height_percent(100.0),
                            )
                            .width_transition(spring)
                            .child(
                                View::new()
                                    .key("track")
                                    .style(Style::new().width_percent(100.0).height(8.0))
                                    .child(
                                        View::new()
                                            .key("fill")
                                            .style(
                                                Style::new()
                                                    .width_percent(65.0)
                                                    .height_percent(100.0),
                                            )
                                            .animate_size(),
                                    ),
                            ),
                        View::new()
                            .key("inner-second")
                            .style(
                                Style::new()
                                    .width_percent(33.0)
                                    .flex_grow(1.0)
                                    .flex_shrink(1.0)
                                    .height_percent(100.0),
                            )
                            .width_transition(spring),
                    ]),
            ])
    };

    let unrounded_w = |tree: &ViewTree, key: &str| -> f32 {
        let id = tree.find_view_by_key(key).expect("key");
        let node = tree.get_node_for_view(id).expect("node");
        tree.layout
            .get_unrounded_layout(node)
            .expect("layout")
            .size
            .width
    };

    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(build(200.0)).expect("tree");
    ctx.layout_frame(&mut tree, 1000.0, 200.0, DT, &mut NoText)
        .expect("initial layout");
    let open_first = unrounded_w(&tree, "inner-first");
    let open_second = unrounded_w(&tree, "inner-second");
    let open_fill = unrounded_w(&tree, "fill");

    // Collapse sidebar 200 -> 0.
    tree.set_root(build(0.0)).expect("collapse");
    let mut collapse_first = Vec::new();
    let mut collapse_fill = Vec::new();
    loop {
        ctx.layout_frame(&mut tree, 1000.0, 200.0, DT, &mut NoText)
            .expect("collapse step");
        let main_w = unrounded_w(&tree, "main");
        let f_w = unrounded_w(&tree, "inner-first");
        let s_w = unrounded_w(&tree, "inner-second");
        let fill_w = unrounded_w(&tree, "fill");
        assert!(
            ((f_w + s_w) - main_w).abs() <= 0.1,
            "inner panes ({f_w} + {s_w}) must fill main ({main_w}) with no gap or overflow"
        );
        collapse_first.push(f_w);
        collapse_fill.push(fill_w);
        if !tree.has_animating_sizes() {
            break;
        }
        assert!(collapse_first.len() < 600, "collapse never settled");
    }
    let closed_first = *collapse_first.last().unwrap();
    let closed_second = unrounded_w(&tree, "inner-second");
    let closed_fill = *collapse_fill.last().unwrap();
    assert!(closed_first > open_first + 100.0);
    assert!(closed_second > open_second + 50.0);
    assert!(
        collapse_first.windows(2).all(|w| w[1] >= w[0] - 1e-4),
        "inner-first must widen monotonically on collapse: {collapse_first:?}"
    );
    assert!(
        collapse_fill.windows(2).all(|w| w[1] >= w[0] - 1e-4),
        "progress fill must widen monotonically on collapse: {collapse_fill:?}"
    );

    // Expand sidebar 0 -> 200.
    tree.set_root(build(200.0)).expect("expand");
    let mut expand_first = Vec::new();
    let mut expand_fill = Vec::new();
    loop {
        ctx.layout_frame(&mut tree, 1000.0, 200.0, DT, &mut NoText)
            .expect("expand step");
        let main_w = unrounded_w(&tree, "main");
        let f_w = unrounded_w(&tree, "inner-first");
        let s_w = unrounded_w(&tree, "inner-second");
        let fill_w = unrounded_w(&tree, "fill");
        assert!(
            ((f_w + s_w) - main_w).abs() <= 0.1,
            "inner panes ({f_w} + {s_w}) must fill main ({main_w}) on expand"
        );
        expand_first.push(f_w);
        expand_fill.push(fill_w);
        if !tree.has_animating_sizes() {
            break;
        }
        assert!(expand_first.len() < 600, "expand never settled");
    }
    assert!(
        expand_first.windows(2).all(|w| w[1] <= w[0] + 1e-4),
        "inner-first must narrow monotonically on expand: {expand_first:?}"
    );
    assert!(
        expand_fill.windows(2).all(|w| w[1] <= w[0] + 1e-4),
        "progress fill must narrow monotonically on expand: {expand_fill:?}"
    );

    // Reciprocity: same frame count and mirror-image trajectory.
    assert_eq!(
        collapse_first.len(),
        expand_first.len(),
        "collapse and expand must take the same number of frames"
    );
    let sum_first = open_first + closed_first;
    for (i, (c, e)) in collapse_first.iter().zip(expand_first.iter()).enumerate() {
        assert!(
            ((c + e) - sum_first).abs() <= 0.1,
            "frame {i}: collapse={c}, expand={e}, expected sum ≈ {sum_first}"
        );
    }
    let sum_fill = open_fill + closed_fill;
    for (i, (c, e)) in collapse_fill.iter().zip(expand_fill.iter()).enumerate() {
        assert!(
            ((c + e) - sum_fill).abs() <= 0.1,
            "frame {i}: fill collapse={c}, expand={e}, expected sum ≈ {sum_fill}"
        );
    }
}

#[test]
fn nested_independent_change_animates_alongside_outer_spring() {
    use std::time::Duration;
    let spring = Transition::spring(Duration::from_millis(220), 0.0);
    let build = |sidebar_w: f32, fill_pct: f32| {
        View::new()
            .style(
                Style::new()
                    .row()
                    .gap(Space::Px(0.0))
                    .width(1000.0)
                    .height(100.0),
            )
            .children(vec![
                View::new()
                    .key("sidebar")
                    .style(
                        Style::new()
                            .width(sidebar_w)
                            .height_percent(100.0)
                            .flex_shrink(0.0),
                    )
                    .width_transition(spring),
                View::new()
                    .key("main")
                    .style(
                        Style::new()
                            .flex_grow(1.0)
                            .min_width(0.0)
                            .height_percent(100.0),
                    )
                    .child(
                        View::new()
                            .key("fill")
                            .style(Style::new().width_percent(fill_pct).height(8.0))
                            .width_transition(spring),
                    ),
            ])
    };

    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(build(200.0, 65.0)).expect("tree");
    ctx.layout_frame(&mut tree, 1000.0, 100.0, DT, &mut NoText)
        .expect("initial");
    // 65% of 800 = 520px.
    let start_fill = bounds(&tree, "fill").width;
    assert!((start_fill - 520.0).abs() <= 1.0);

    // Simultaneously collapse sidebar (800 -> 1000) and drop fill (65% -> 25% = 250px).
    tree.set_root(build(0.0, 25.0)).expect("rebuild");
    ctx.layout_frame(&mut tree, 1000.0, 100.0, DT, &mut NoText)
        .expect("frame 1");
    let frame1_fill = bounds(&tree, "fill").width;
    // Must start smoothly from ~520px toward 250px, not jump down to 520 * (800/1000) = 416px.
    assert!(
        frame1_fill > 490.0 && frame1_fill < start_fill,
        "frame 1 fill must step smoothly from {start_fill}, got {frame1_fill}"
    );

    let mut steps = 0;
    while tree.has_animating_sizes() {
        ctx.layout_frame(&mut tree, 1000.0, 100.0, DT, &mut NoText)
            .expect("step");
        steps += 1;
        assert!(steps < 600);
    }
    assert!((bounds(&tree, "fill").width - 250.0).abs() <= 1.0);
}

#[test]
fn overlay_size_transitions_animate_across_per_frame_resolver_rebuilds() {
    use crate::layout::overlay::{OverlayLayer, OverlayResolver};
    use std::cell::Cell;
    use std::rc::Rc;

    struct DrawerResolver {
        open: Rc<Cell<bool>>,
    }

    impl OverlayResolver for DrawerResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _text_measurer: &mut dyn TextMeasurer,
            (vw, vh): (f32, f32),
        ) -> Vec<OverlayLayer> {
            let drawer_h = if self.open.get() { 100.0 } else { 0.0 };
            let root = View::new()
                .style(
                    Style::new()
                        .column()
                        .gap(crate::Space::Px(0.0))
                        .width(vw)
                        .height(vh),
                )
                .children(vec![
                    View::new()
                        .key("overlay-drawer")
                        .style(
                            Style::new()
                                .width(200.0)
                                .height(drawer_h)
                                .overflow(crate::Overflow::Hidden),
                        )
                        .height_transition(Transition::spring(
                            std::time::Duration::from_millis(250),
                            0.0,
                        )),
                    View::new()
                        .key("overlay-below")
                        .style(Style::new().width(200.0).height(30.0)),
                ]);
            let mut overlay_tree = ViewTree::new(root).expect("overlay tree");
            // Mirror StandardResolver, which lays out the fresh overlay tree
            // before handing it to `set_overlay`.
            overlay_tree
                .compute_layout_with_text(vw, vh, &mut NoText)
                .expect("overlay pre-layout");
            vec![OverlayLayer::new("modal", overlay_tree)]
        }
    }

    let open = Rc::new(Cell::new(false));
    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(View::new().style(Style::new().width(400.0).height(300.0)))
        .expect("main tree");
    tree.set_overlay_resolver(Some(Box::new(DrawerResolver {
        open: Rc::clone(&open),
    })));

    ctx.layout_frame(&mut tree, 400.0, 300.0, DT, &mut NoText)
        .expect("initial");
    assert!(!tree.has_animating_sizes());
    let overlay_bounds = |tree: &ViewTree, key: &str| {
        let overlay = &tree.overlays().next().expect("overlay").tree;
        overlay
            .get_bounds(overlay.find_view_by_key(key).expect(key))
            .expect("bounds")
    };
    assert_eq!(overlay_bounds(&tree, "overlay-drawer").height, 0.0);
    assert_eq!(overlay_bounds(&tree, "overlay-below").y, 0.0);

    // Flip open: the resolver builds a brand-new overlay tree on every frame,
    // yet the migrated size spring must animate smoothly rather than snapping.
    open.set(true);
    ctx.layout_frame(&mut tree, 400.0, 300.0, DT, &mut NoText)
        .expect("frame 1");
    assert!(
        tree.has_animating_sizes(),
        "main tree must report animating sizes inside overlays"
    );
    let mid_h = overlay_bounds(&tree, "overlay-drawer").height;
    assert!(
        mid_h > 0.0 && mid_h < 100.0,
        "expected mid-flight overlay height, got {mid_h}"
    );
    assert!(
        (overlay_bounds(&tree, "overlay-below").y - mid_h).abs() < 0.5,
        "sibling inside overlay must stay flush below animating drawer"
    );

    let mut steps = 0;
    while tree.has_animating_sizes() {
        ctx.layout_frame(&mut tree, 400.0, 300.0, DT, &mut NoText)
            .expect("step");
        steps += 1;
        assert!(steps < 600, "overlay size spring must settle");
    }
    assert!((overlay_bounds(&tree, "overlay-drawer").height - 100.0).abs() <= 0.5);
    assert!((overlay_bounds(&tree, "overlay-below").y - 100.0).abs() <= 0.5);
}

#[test]
fn overlay_size_transition_does_not_fire_on_viewport_resize() {
    use crate::layout::overlay::{OverlayLayer, OverlayResolver};

    struct FullWidthResolver;
    impl OverlayResolver for FullWidthResolver {
        fn resolve(
            &self,
            _tree: &ViewTree,
            _text_measurer: &mut dyn TextMeasurer,
            (vw, vh): (f32, f32),
        ) -> Vec<OverlayLayer> {
            let root = View::new().style(Style::new().width(vw).height(vh)).child(
                View::new()
                    .key("overlay-fill")
                    .style(Style::new().width_percent(100.0).height(40.0))
                    .animate_width(),
            );
            vec![OverlayLayer::new(
                "sheet",
                ViewTree::new(root).expect("overlay tree"),
            )]
        }
    }

    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(View::new().style(Style::new().width(400.0).height(300.0)))
        .expect("main tree");
    tree.set_overlay_resolver(Some(Box::new(FullWidthResolver)));

    ctx.layout_frame(&mut tree, 400.0, 300.0, DT, &mut NoText)
        .expect("initial");
    assert!(!tree.has_animating_sizes());

    // Resizing the viewport must land at the new width immediately without springing.
    ctx.layout_frame(&mut tree, 600.0, 300.0, DT, &mut NoText)
        .expect("resized");
    assert!(!tree.has_animating_sizes());
    let overlay = &tree.overlays().next().expect("overlay").tree;
    let w = overlay
        .get_bounds(overlay.find_view_by_key("overlay-fill").expect("key"))
        .expect("bounds")
        .width;
    assert!((w - 600.0).abs() <= 0.5);
}

#[test]
fn collect_animating_size_keys_includes_main_and_overlay_trees() {
    use crate::layout::overlay::OverlayLayer;
    use std::collections::HashSet;

    let build_box = |key: &'static str, h: f32| {
        View::new()
            .style(Style::new().column().width(300.0).height(300.0))
            .child(
                View::new()
                    .key(key)
                    .style(Style::new().width(200.0).height(h))
                    .height_transition(Transition::spring(
                        std::time::Duration::from_millis(250),
                        0.0,
                    )),
            )
    };

    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(build_box("main-drawer", 0.0)).expect("main tree");
    let overlay_tree = ViewTree::new(build_box("overlay-drawer", 0.0)).expect("overlay tree");
    tree.set_overlay(OverlayLayer::new("panel", overlay_tree));

    ctx.layout_frame(&mut tree, 300.0, 300.0, DT, &mut NoText)
        .expect("initial");
    let mut keys = HashSet::new();
    tree.collect_animating_size_keys(&mut keys);
    assert!(keys.is_empty());

    tree.set_root(build_box("main-drawer", 100.0))
        .expect("expand main");
    tree.overlay_mut("panel")
        .expect("overlay")
        .set_root(build_box("overlay-drawer", 80.0))
        .expect("expand overlay");
    ctx.layout_frame(&mut tree, 300.0, 300.0, DT, &mut NoText)
        .expect("animate");

    keys.clear();
    tree.collect_animating_size_keys(&mut keys);
    assert!(keys.contains("main-drawer"));
    assert!(keys.contains("overlay-drawer"));

    for _ in 0..600 {
        ctx.layout_frame(&mut tree, 300.0, 300.0, DT, &mut NoText)
            .expect("settle");
        if !tree.has_animating_sizes() {
            break;
        }
    }
    keys.clear();
    tree.collect_animating_size_keys(&mut keys);
    assert!(keys.is_empty());
}
