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
