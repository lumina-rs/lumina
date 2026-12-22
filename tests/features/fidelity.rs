//! Every way a frame draws less than its scene asked for is counted in its
//! fidelity report, and a headless frame that drops content is an error
//! unless the test allows that kind.
//!
//! One scene per kind drives the drop through the path an app takes and
//! checks three things: the default policy refuses the frame and names the
//! kind, an allowance lets the frame through, and the report counts what was
//! lost. When a fix removes a drop, its scene here turns into one that
//! asserts everything draws.

use lumina::api::{Color, Filter, Style, View};
use lumina::compositor::{BackdropConfig, BackdropRegion, BlurAlgorithm};
use lumina::layout::{
    InteractionContext, NavDirection, OverlayLayer, RenderTransform, ScreenTransition,
    ScreenTransitionStyle, ViewTree,
};
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};
use lumina::{
    Degraded, Dropped, FidelityReport, HeadlessConfig, HeadlessContext, HeadlessError, Overflow,
    Radius, Transition,
};

const W: u32 = 400;
const H: u32 = 300;
const CLEAR: wgpu::Color = wgpu::Color::BLACK;

fn context(config: HeadlessConfig) -> HeadlessContext {
    pollster::block_on(HeadlessContext::new(config)).expect("headless context")
}

fn text_context() -> HeadlessContext {
    context(HeadlessConfig::new(W, H).with_text())
}

/// `root` laid out in the window.
fn laid_out(ctx: &mut HeadlessContext, root: View) -> ViewTree {
    let mut tree = ViewTree::new(root).expect("tree");
    lay_out(ctx, &mut tree);
    tree
}

fn lay_out(ctx: &mut HeadlessContext, tree: &mut ViewTree) {
    let measurer = ctx.compositor_mut().text_renderer_mut().expect("text");
    tree.compute_layout_with_text(W as f32, H as f32, measurer)
        .expect("layout");
}

/// A window-sized clipping root holding `children`.
fn window(children: Vec<View>) -> View {
    View::new()
        .style(
            Style::new()
                .width(W as f32)
                .height(H as f32)
                .overflow(Overflow::Hidden),
        )
        .children(children)
}

/// A box at `(left, top)`, blurred when `sigma` is given.
fn boxed(left: f32, top: f32, color: Color, sigma: Option<f32>) -> View {
    let style = Style::new()
        .absolute()
        .left(left)
        .top(top)
        .width(80.0)
        .height(60.0)
        .background(color);
    View::new().style(match sigma {
        Some(sigma) => style.filter(Filter::Blur(sigma)),
        None => style,
    })
}

/// The report a refused frame carries.
fn refused(frame: Result<Vec<u8>, HeadlessError>) -> FidelityReport {
    match frame {
        Err(HeadlessError::ContentDropped(report)) => report,
        Err(other) => panic!("expected the frame to be refused for dropped content, got {other}"),
        Ok(_) => panic!("a frame that dropped content returned its pixels"),
    }
}

/// `tree` drawn as one image, moved by `offset`: a tree's root ignores its
/// own insets, so the transform places it.
fn as_image(mut tree: ViewTree, (x, y): (f32, f32)) -> ViewTree {
    tree.set_transform(RenderTransform::with_offset(x, y).force_rtt(true));
    tree
}

/// Draws `trees` in one frame.
fn draw_trees(ctx: &mut HeadlessContext, trees: &[ViewTree]) -> Result<Vec<u8>, HeadlessError> {
    trees
        .iter()
        .fold(ctx.frame(CLEAR), |frame, tree| frame.view_tree(tree))
        .render()
}

/// The indices of `boxes` (their top-left corners) whose centre is not red.
fn unred(pixels: &[u8], boxes: &[(f32, f32)]) -> Vec<usize> {
    boxes
        .iter()
        .enumerate()
        .filter(|(_, (left, top))| {
            let (x, y) = (*left as u32 + 40, *top as u32 + 30);
            let at = ((y * W + x) * 4) as usize;
            !(pixels[at] > 240 && pixels[at + 1] < 16 && pixels[at + 2] < 16)
        })
        .map(|(i, _)| i)
        .collect()
}

#[test]
#[ignore = "requires GPU backend"]
fn twelve_small_transformed_trees_all_draw_as_images() {
    let mut ctx = text_context();
    let boxes: Vec<(f32, f32)> = (0..12)
        .map(|i| (10.0 + 76.0 * (i % 5) as f32, 10.0 + 90.0 * (i / 5) as f32))
        .collect();
    let trees: Vec<ViewTree> = boxes
        .iter()
        .map(|&offset| {
            as_image(
                laid_out(&mut ctx, boxed(0.0, 0.0, Color::RED, None)),
                offset,
            )
        })
        .collect();

    let pixels = draw_trees(&mut ctx, &trees).expect("every tree draws");
    assert_eq!(
        ctx.last_fidelity_report()
            .degraded(Degraded::TransformedTree),
        0,
        "twelve small images fit the frame's budget"
    );
    assert_eq!(unred(&pixels, &boxes), Vec::<usize>::new());
}

#[test]
#[ignore = "requires GPU backend"]
fn a_transformed_tree_past_the_image_budget_draws_primitive_by_primitive() {
    let mut ctx = text_context();
    // Window-sized trees: the budget holds four screens of images.
    let boxes: Vec<(f32, f32)> = (0..5).map(|i| (10.0 + 76.0 * i as f32, 20.0)).collect();
    let trees: Vec<ViewTree> = boxes
        .iter()
        .map(|&(left, top)| {
            as_image(
                laid_out(&mut ctx, window(vec![boxed(left, top, Color::RED, None)])),
                (0.0, 0.0),
            )
        })
        .collect();

    let pixels = draw_trees(&mut ctx, &trees).expect("an approximated tree still draws");
    assert_eq!(
        ctx.last_fidelity_report()
            .degraded(Degraded::TransformedTree),
        1,
        "{}",
        ctx.last_fidelity_report()
    );
    assert_eq!(unred(&pixels, &boxes), Vec::<usize>::new());
}

#[test]
#[ignore = "requires GPU backend"]
fn a_transformed_trees_overlays_and_transitions_draw() {
    let mut ctx = text_context();
    let mut tree = ViewTree::new(window(vec![boxed(20.0, 20.0, Color::RED, None)])).expect("tree");
    let card = ViewTree::new(window(vec![
        boxed(150.0, 100.0, Color::BLUE, None).child(
            View::new()
                .text("Hi")
                .font_size(24.0)
                .text_color(Color::WHITE),
        ),
    ]))
    .expect("card");
    let mut layer = OverlayLayer::new("card", card);
    layer.animation_progress = 1.0;
    tree.set_overlay(layer);
    lay_out(&mut ctx, &mut tree);
    tree.set_transform(RenderTransform::new().scale(0.9));

    let pixels = ctx
        .frame(CLEAR)
        .view_tree(&tree)
        .render()
        .expect("transformed tree with overlay must draw without dropping");
    assert_eq!(
        ctx.last_fidelity_report()
            .dropped(Dropped::TransformedTreeOverlays),
        0,
        "{}",
        ctx.last_fidelity_report()
    );

    // Main content's red box (scaled 0.9 around tree center (200, 150) ->
    // (20, 20) moves toward center to ~(38, 33), center around (74, 60)).
    let red_idx = ((60 * W + 74) * 4) as usize;
    assert!(
        pixels[red_idx] > 200 && pixels[red_idx + 1] < 32 && pixels[red_idx + 2] < 32,
        "transformed tree's main content must draw, got {:?}",
        &pixels[red_idx..red_idx + 4]
    );
    // Overlay's blue card at (150..230, 100..160) must draw above the tree.
    let blue_idx = ((150 * W + 215) * 4) as usize;
    assert!(
        pixels[blue_idx] < 32 && pixels[blue_idx + 1] < 32 && pixels[blue_idx + 2] > 200,
        "transformed tree's overlay quad must draw, got {:?}",
        &pixels[blue_idx..blue_idx + 4]
    );
    // Overlay's white text inside (150..230, 100..160) must draw.
    let white_glyph_pixels = (100..160)
        .flat_map(|y| (150..230).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let at = ((y * W + x) * 4) as usize;
            pixels[at] > 180 && pixels[at + 1] > 180 && pixels[at + 2] > 180
        })
        .count();
    assert!(
        white_glyph_pixels > 10,
        "transformed tree's overlay text must draw, got {white_glyph_pixels} bright pixels"
    );

    // Also verify a transformed tree with an active screen transition draws
    // the transition cleanly with zero drops.
    let outgoing = laid_out(&mut ctx, window(vec![boxed(40.0, 40.0, Color::RED, None)]));
    let incoming = laid_out(
        &mut ctx,
        window(vec![boxed(260.0, 180.0, Color::GREEN, None)]),
    );
    let mut transition = ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::Fade,
        NavDirection::Push,
        Transition::SMOOTH,
    );
    transition.progress = 1.0;
    let mut trans_tree =
        ViewTree::new(window(vec![boxed(20.0, 20.0, Color::RED, None)])).expect("tree");
    lay_out(&mut ctx, &mut trans_tree);
    trans_tree.begin_screen_transition(transition);
    trans_tree.set_transform(RenderTransform::new().scale(0.9));

    let trans_pixels = ctx
        .frame(CLEAR)
        .view_tree(&trans_tree)
        .render()
        .expect("transformed tree with screen transition must draw without dropping");
    assert_eq!(
        ctx.last_fidelity_report()
            .dropped(Dropped::TransformedTreeOverlays),
        0,
        "{}",
        ctx.last_fidelity_report()
    );
    let green_idx = ((210 * W + 300) * 4) as usize;
    assert!(
        trans_pixels[green_idx] < 32
            && trans_pixels[green_idx + 1] > 200
            && trans_pixels[green_idx + 2] < 32,
        "transformed tree's screen transition must draw, got {:?}",
        &trans_pixels[green_idx..green_idx + 4]
    );
}

/// A route of `count` heroes in a grid, each `size` across and labelled
/// `label`, so a change of route morphs every one.
fn hero_route(count: usize, size: f32, label: &str) -> View {
    window(
        (0..count)
            .map(|i| {
                View::new()
                    .transition_id(format!("hero-{i}"))
                    .style(
                        Style::new()
                            .absolute()
                            .left(10.0 + (i % 6) as f32 * 64.0)
                            .top(10.0 + (i / 6) as f32 * 64.0)
                            .width(size)
                            .height(size)
                            .background(Color::srgb(0.2 + 0.04 * i as f32, 0.3, 0.8)),
                    )
                    .child(
                        View::new().style(
                            Style::new()
                                .width(size / 2.0)
                                .height(size / 2.0)
                                .background(Color::WHITE),
                        ),
                    )
                    .child(
                        View::new()
                            .text(label)
                            .font_size(10.0)
                            .text_color(Color::WHITE),
                    )
            })
            .collect(),
    )
}

#[test]
#[ignore = "requires GPU backend"]
fn every_morph_fragment_draws_however_many_morphs() {
    const HEROES: usize = 16;
    let mut ctx = text_context();
    let mut tree = laid_out(&mut ctx, hero_route(HEROES, 30.0, "a"));
    let _ = tree.generate_clipped_scene_with_cache(
        &InteractionContext::new(),
        1.0,
        &std::collections::HashSet::new(),
    );
    tree.begin_shared_transition(Transition::SNAPPY);
    tree.set_root(hero_route(HEROES, 56.0, "b"))
        .expect("rebuild");
    lay_out(&mut ctx, &mut tree);
    // A headless frame walks uncached, and the destination's fragments are
    // captured by a cached walk: run one, as a window's frame would.
    let _ = tree.generate_clipped_scene_with_cache(
        &InteractionContext::new(),
        1.0,
        &std::collections::HashSet::new(),
    );
    // Mid-flight both endpoints show, and each morph's sum flattens them
    // through a scratch and an accumulation target.
    for _ in 0..240 {
        if tree.shared_transition().expect("morphing").progress >= 0.5 {
            break;
        }
        tree.update_shared_transition(1.0 / 120.0);
    }
    assert_eq!(
        tree.shared_transition().expect("morphing").morphs.len(),
        HEROES
    );

    // A sum's targets are the next sum's once its composite is recorded, so
    // sixteen sums need no more targets than one.
    let pixels = ctx
        .render_clipped_view_tree(&tree, CLEAR)
        .expect("every fragment draws");
    // Each hero's white corner is fragment content; the interpolated
    // container beneath it is blue.
    let undrawn: Vec<usize> = (0..HEROES)
        .filter(|i| {
            let x = 15 + (i % 6) as u32 * 64;
            let y = 15 + (i / 6) as u32 * 64;
            let at = ((y * W + x) * 4) as usize;
            pixels[at..at + 3].iter().any(|&channel| channel < 240)
        })
        .collect();
    assert!(
        undrawn.is_empty(),
        "heroes drawn without their fragments: {undrawn:?}"
    );
}

/// The top-left corners of a grid of 78 cells, 26 × 40 px, filling the window.
fn cell_origins() -> Vec<(u32, u32)> {
    (0..78)
        .map(|i| (2 + 30 * (i % 13), 5 + 50 * (i / 13)))
        .collect()
}

/// A rounded `overflow: hidden` box at each of [`cell_origins`], filled red
/// by its child: an alpha mask apiece, none sharing another's shape.
fn rounded_cells() -> Vec<View> {
    cell_origins()
        .into_iter()
        .map(|(left, top)| {
            View::new()
                .style(
                    Style::new()
                        .absolute()
                        .left(left as f32)
                        .top(top as f32)
                        .width(26.0)
                        .height(40.0)
                        .corner_radius(Radius::Px(8.0))
                        .overflow(Overflow::Hidden),
                )
                .child(
                    View::new().style(
                        Style::new()
                            .width_percent(100.0)
                            .height_percent(100.0)
                            .background(Color::RED),
                    ),
                )
        })
        .collect()
}

/// The indices of [`cell_origins`] that did not draw as a masked cell: red
/// at the centre, and the clear colour at the corner the radius cuts away.
fn unmasked_cells(pixels: &[u8]) -> Vec<usize> {
    let red = |x: u32, y: u32| {
        let at = ((y * W + x) * 4) as usize;
        pixels[at] > 240 && pixels[at + 1] < 16 && pixels[at + 2] < 16
    };
    cell_origins()
        .into_iter()
        .enumerate()
        .filter(|&(_, (left, top))| !red(left + 13, top + 20) || red(left, top))
        .map(|(i, _)| i)
        .collect()
}

#[test]
#[ignore = "requires GPU backend"]
fn every_rounded_clip_draws_however_many_a_frame_holds() {
    let mut ctx = text_context();
    let tree = laid_out(&mut ctx, window(rounded_cells()));
    // A mask's targets are the next mask's once its blit is recorded, so 78
    // masks need no more targets than one; the next frame draws them again.
    for frame in 0..2 {
        let pixels = ctx
            .render_clipped_view_tree(&tree, CLEAR)
            .expect("every mask draws");
        assert_eq!(
            unmasked_cells(&pixels),
            Vec::<usize>::new(),
            "frame {frame}"
        );
    }
}

/// Masks inside a cached scroller render into its layer, through their own
/// arm of the compositor: a headless frame draws scroll content inline, so
/// the scene goes to the compositor with its scroll containers.
#[test]
#[ignore = "requires GPU backend"]
fn every_rounded_clip_in_a_cached_scroller_draws() {
    // Taller than the window, so the scroller has content to scroll past.
    let spacer = View::new().style(Style::new().width(1.0).height(2.0 * H as f32));
    let scroller = View::new()
        .style(
            Style::new()
                .width(W as f32)
                .height(H as f32)
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .children(std::iter::once(spacer).chain(rounded_cells()));
    let mut tree = ViewTree::new(scroller).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    let scene = tree.generate_clipped_scene_with_cache(
        &InteractionContext::new(),
        1.0,
        &std::collections::HashSet::new(),
    );
    assert_eq!(scene.scroll_containers.len(), 1, "the scroller is cached");

    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");
    let pixels = harness
        .render_clipped_groups_cached(&scene.quad_groups, CLEAR, 1, &scene.scroll_containers, true)
        .expect("every mask in the container's layer draws");
    assert_eq!(unmasked_cells(&pixels), Vec::<usize>::new());
}

#[test]
#[ignore = "requires GPU backend"]
fn text_past_the_starting_buffer_all_draws_on_the_first_frame() {
    let mut ctx = text_context();
    // 1,560 glyphs: past what the text buffers start with.
    let paragraph = "abcdefghijklmnopqrstuvwxyz".repeat(60);
    let tree = laid_out(
        &mut ctx,
        window(vec![
            View::new()
                .text(paragraph)
                .font_size(6.0)
                .text_color(Color::WHITE)
                .style(Style::new().width(W as f32)),
        ]),
    );

    // The buffers grow within the frame that outgrows them, so the first
    // frame draws what every later one does.
    let first = ctx
        .render_clipped_view_tree(&tree, CLEAR)
        .expect("the first frame draws every glyph");
    let second = ctx
        .render_clipped_view_tree(&tree, CLEAR)
        .expect("the second frame draws every glyph");
    assert!(first == second, "the first frame differs from the second");
}

/// Text through [`Compositor::render_text`](lumina::Compositor::render_text)
/// goes into the caller's buffer, which cannot grow: what does not fit is
/// counted.
#[test]
#[ignore = "requires GPU backend"]
fn text_past_a_callers_buffer_is_reported_dropped() {
    let mut ctx = text_context();
    let device = ctx.device().clone();
    let queue = ctx.queue().clone();
    let format = ctx.format();
    let compositor = ctx.compositor_mut();
    let instances = {
        let (renderer, atlas) = compositor.text_resources_mut().expect("text");
        let buffer = renderer.create_buffer("abcdefgh", 16.0, 20.0);
        renderer.prepare_buffer(&buffer, atlas, &queue, [10.0, 10.0], [1.0; 4])
    };
    assert_eq!(instances.len(), 8);
    let five = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("five text instances"),
        size: 5 * std::mem::size_of::<lumina::TextInstance>() as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render_text target"),
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let atlas_view = compositor
        .glyph_atlas_mut()
        .expect("atlas")
        .texture_view()
        .clone();
    let _ = compositor.take_fidelity_report();

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    compositor
        .render_text(
            &mut encoder,
            &device,
            &queue,
            &view,
            &atlas_view,
            &five,
            &instances,
            None,
        )
        .expect("the five that fit draw");
    queue.submit([encoder.finish()]);

    let report = compositor.take_fidelity_report();
    assert_eq!(report.dropped(Dropped::TextInstance), 3, "{report}");
}

#[test]
#[ignore = "requires GPU backend"]
fn a_filtered_element_in_a_filtered_ancestor_is_reported_dropped() {
    let mut ctx = text_context();
    let inner = boxed(10.0, 10.0, Color::BLUE, Some(2.0));
    let outer = boxed(100.0, 80.0, Color::RED, Some(6.0)).child(inner);
    let tree = laid_out(&mut ctx, window(vec![outer]));

    let report = refused(ctx.render_clipped_view_tree(&tree, CLEAR));
    assert_eq!(report.dropped(Dropped::NestedFilter), 1, "{report}");

    ctx.allow_dropped(
        Dropped::NestedFilter,
        "layer-in-layer filters are not composed",
    );
    ctx.render_clipped_view_tree(&tree, CLEAR)
        .expect("an allowed drop returns the frame");
}

#[test]
#[ignore = "requires GPU backend"]
fn a_filter_on_the_flat_path_is_reported_dropped() {
    let mut ctx = text_context();
    let tree = laid_out(
        &mut ctx,
        window(vec![boxed(100.0, 80.0, Color::RED, Some(6.0))]),
    );

    let report = refused(ctx.render_view_tree(&tree, CLEAR));
    assert_eq!(report.dropped(Dropped::FlatPathFilter), 1, "{report}");

    ctx.render_clipped_view_tree(&tree, CLEAR)
        .expect("the clipped verb draws the filter");
    assert!(ctx.last_fidelity_report().is_complete());
}

#[test]
#[ignore = "requires GPU backend"]
fn a_filter_in_a_transition_screen_renders_without_dropping() {
    let mut ctx = text_context();
    let mut main = laid_out(&mut ctx, window(Vec::new()));
    let outgoing = laid_out(&mut ctx, window(vec![boxed(20.0, 20.0, Color::RED, None)]));
    let incoming = laid_out(
        &mut ctx,
        window(vec![boxed(100.0, 80.0, Color::GREEN, Some(6.0))]),
    );
    let mut transition = ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        Transition::SMOOTH,
    );
    transition.progress = 0.5;
    main.begin_screen_transition(transition);

    ctx.render_clipped_view_tree(&main, CLEAR)
        .expect("a filtered element in a transition screen renders without dropping");
    assert!(ctx.last_fidelity_report().is_complete());
}

/// A screen 2000 px tall shrunk to a tenth by its transition: all 200 px of
/// it show, 2000 px of screen, past a device whose textures stop at 512.
#[test]
#[ignore = "requires GPU backend"]
fn a_screen_showing_more_than_the_device_holds_is_reported_dropped() {
    let mut ctx = context(HeadlessConfig::new(W, H).with_text().max_texture_side(512));
    let tall = || {
        View::new().style(
            Style::new()
                .width(W as f32)
                .height(2000.0)
                .background(Color::RED),
        )
    };
    let mut main = laid_out(&mut ctx, window(Vec::new()));
    let outgoing = laid_out(&mut ctx, tall());
    let incoming = laid_out(&mut ctx, tall());
    // Anchored at the top edge, so the shrunk screen lands in the window.
    let shrunk = lumina::ViewTransition::scale(0.1).with_anchor(0.5, 0.0);
    let mut transition = ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::Custom {
            incoming: shrunk.clone(),
            outgoing: shrunk,
        },
        NavDirection::Push,
        Transition::SMOOTH,
    );
    transition.progress = 0.0;
    main.begin_screen_transition(transition);

    let report = refused(ctx.render_clipped_view_tree(&main, CLEAR));
    assert!(report.dropped(Dropped::OverDeviceLimit) > 0, "{report}");

    ctx.allow_dropped(
        Dropped::OverDeviceLimit,
        "a screen shrunk to a tenth shows ten times what fits a texture",
    );
    ctx.render_clipped_view_tree(&main, CLEAR)
        .expect("an allowed drop returns the frame");
}

#[test]
#[ignore = "requires GPU backend"]
fn vibrant_text_in_a_filter_is_reported_dropped() {
    let mut ctx = context(HeadlessConfig::new(W, H).with_vibrant_text());
    let label = View::new()
        .text("Vibrant")
        .font_size(14.0)
        .text_vibrant_auto();
    let tree = laid_out(
        &mut ctx,
        window(vec![boxed(100.0, 80.0, Color::RED, Some(4.0)).child(label)]),
    );

    let report = refused(ctx.render_clipped_view_tree(&tree, CLEAR));
    assert_eq!(report.dropped(Dropped::VibrantTextFilter), 1, "{report}");

    ctx.allow_dropped(
        Dropped::VibrantTextFilter,
        "vibrant text samples the live backdrop and is not filtered",
    );
    ctx.render_clipped_view_tree(&tree, CLEAR)
        .expect("an allowed drop returns the frame");
}

#[test]
#[ignore = "requires GPU backend"]
fn text_only_overlay_and_high_z_main_text_both_draw() {
    let mut ctx = text_context();

    // 1. A text-only overlay (no backdrop, no background quad) over a dark
    //    main tree must create its own overlay phase and render its glyphs
    //    with zero drops.
    let mut tree =
        ViewTree::new(window(vec![boxed(0.0, 0.0, Color::rgb(20, 20, 40), None)])).expect("tree");
    let overlay_tree = ViewTree::new(window(vec![
        View::new()
            .text("OverlayOnly")
            .font_size(24.0)
            .text_color(Color::WHITE)
            .style(Style::new().absolute().left(20.0).top(20.0)),
    ]))
    .expect("overlay tree");
    let mut layer = OverlayLayer::new("text-only", overlay_tree);
    layer.animation_progress = 1.0;
    tree.set_overlay(layer);
    lay_out(&mut ctx, &mut tree);

    let pixels = ctx
        .render_clipped_view_tree(&tree, CLEAR)
        .expect("text-only overlay must draw without dropping");
    assert_eq!(
        ctx.last_fidelity_report().dropped(Dropped::OverlayText),
        0,
        "{}",
        ctx.last_fidelity_report()
    );
    let bright = (15..60)
        .flat_map(|y| (15..200).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let at = ((y * W + x) * 4) as usize;
            pixels[at] > 180 && pixels[at + 1] > 180 && pixels[at + 2] > 180
        })
        .count();
    assert!(
        bright > 20,
        "text-only overlay glyphs must render on the clipped path, got {bright} bright pixels"
    );

    // 2. A text-only overlay 0 followed by an opaque overlay 1 covering the
    //    same region: overlay 1 must draw *above* overlay 0's text.
    let cover_tree = ViewTree::new(window(vec![
        View::new().style(
            Style::new()
                .absolute()
                .left(0.0)
                .top(0.0)
                .width(240.0)
                .height(80.0)
                .background(Color::BLUE),
        ),
    ]))
    .expect("cover tree");
    let mut cover_layer = OverlayLayer::new("cover", cover_tree);
    cover_layer.animation_progress = 1.0;
    tree.set_overlay(cover_layer);
    lay_out(&mut ctx, &mut tree);
    let covered = ctx
        .render_clipped_view_tree(&tree, CLEAR)
        .expect("stacked overlays must draw without dropping");
    let leaked_white = (15..60)
        .flat_map(|y| (15..200).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let at = ((y * W + x) * 4) as usize;
            covered[at] > 100
        })
        .count();
    assert_eq!(
        leaked_white, 0,
        "overlay 1's opaque cover must occlude text-only overlay 0 beneath it"
    );

    // 3. Main-tree text with z >= 1000 stays in the main phase (no drop and
    //    no bleed above an opaque overlay).
    let high = View::new()
        .text("High")
        .font_size(24.0)
        .text_color(Color::WHITE)
        .style(Style::new().absolute().left(20.0).top(20.0).z_index(1500.0));
    let mut high_tree = ViewTree::new(window(vec![high])).expect("high tree");
    lay_out(&mut ctx, &mut high_tree);

    let high_pixels = ctx
        .render_clipped_view_tree(&high_tree, CLEAR)
        .expect("high-z main-tree text must draw in the main phase");
    assert_eq!(
        ctx.last_fidelity_report().dropped(Dropped::OverlayText),
        0,
        "{}",
        ctx.last_fidelity_report()
    );
    let high_bright = (15..60)
        .flat_map(|y| (15..120).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let at = ((y * W + x) * 4) as usize;
            high_pixels[at] > 180 && high_pixels[at + 1] > 180 && high_pixels[at + 2] > 180
        })
        .count();
    assert!(
        high_bright > 10,
        "high-z main-tree text must render, got {high_bright} bright pixels"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn glyphs_past_the_atlas_are_reported_dropped() {
    let mut ctx = text_context();
    // Eighty sizes of twenty large capitals: far more glyph area than a
    // 4096² atlas holds, all fresh in one frame.
    let runs = (0..80)
        .map(|i| {
            View::new()
                .text("ABCDEFGHKMNOPQRSTUVW")
                .font_size(100.0 + 5.0 * i as f32)
                .text_color(Color::WHITE)
                .style(Style::new().absolute().left(0.0).top(0.0))
        })
        .collect();
    let tree = laid_out(&mut ctx, window(runs));

    // Every frame that draws short says so, not only the one that first
    // found the atlas full, and only that first one rasterizes the glyphs
    // that are missing.
    let mut frames = Vec::new();
    for _ in 0..5 {
        let report = refused(ctx.render_clipped_view_tree(&tree, CLEAR));
        let text = ctx.compositor_mut().text_renderer_mut().expect("text");
        frames.push((report.dropped(Dropped::Glyph), text.glyphs_rasterized()));
    }
    let (dropped, rasterized) = frames[0];
    assert!(dropped > 0, "the scene must outgrow the atlas");
    assert_eq!(
        frames[1..],
        [(dropped, rasterized); 4],
        "(glyphs dropped, glyphs rasterized so far) after each later frame"
    );

    ctx.allow_dropped(Dropped::Glyph, "more glyph area than the atlas's maximum");
    ctx.render_clipped_view_tree(&tree, CLEAR)
        .expect("an allowed drop returns the frame");
}

/// A sentence of 30 glyphs with texels, 27 of them different. Each rasterized
/// at 2048 px per em, they hold several times the texels of a 4096² atlas.
const PANGRAM: &str = "Sphinx of black quartz, judge my vow";
const PANGRAM_GLYPHS: u32 = 30;

/// The pangram at `size`, placed so that its first letter covers the window.
fn pangram(size: f32) -> View {
    View::new()
        .text(PANGRAM)
        .font_size(size)
        .text_color(Color::WHITE)
        .style(Style::new().absolute().left(-0.1 * size).top(-0.5 * size))
}

/// How many of a frame's pixels are white.
fn white_pixels(pixels: &[u8]) -> usize {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[..3].iter().all(|&channel| channel > 240))
        .count()
}

/// Asserts that the frame `pixels` drew every glyph of the pangram, each
/// stretched from the largest raster, and that its ink shows.
#[track_caller]
fn assert_pangram_drew_stretched(ctx: &HeadlessContext, pixels: &[u8], what: &str) {
    let report = ctx.last_fidelity_report();
    assert_eq!(report.dropped(Dropped::Glyph), 0, "{what}: {report}");
    assert_eq!(
        report.degraded(Degraded::Glyph),
        PANGRAM_GLYPHS,
        "{what}: {report}"
    );
    let inked = white_pixels(pixels);
    assert!(
        inked > (W * H / 8) as usize,
        "{what}: {inked} pixels of a letter that covers the window are inked"
    );
}

/// Text larger than the largest raster a glyph is given keeps every glyph,
/// at any size: each is drawn from that raster, stretched, and the frame says
/// so every time it draws them, from the instance cache as when it prepared
/// them. Rasters of the glyphs' own sizes do not fit the atlas together.
#[test]
#[ignore = "requires GPU backend"]
fn text_past_the_largest_raster_keeps_every_glyph_and_is_reported_approximated() {
    for size in [1024.0, 2048.0, 4096.0] {
        let mut ctx = text_context();
        let tree = laid_out(&mut ctx, window(vec![pangram(size)]));
        let mut rasterized = Vec::new();
        for frame in 0..3 {
            let pixels = ctx
                .render_clipped_view_tree(&tree, CLEAR)
                .expect("no glyph is dropped");
            assert_pangram_drew_stretched(&ctx, &pixels, &format!("{size} px, frame {frame}"));
            let text = ctx.compositor_mut().text_renderer_mut().expect("text");
            rasterized.push(text.glyphs_rasterized());
        }
        assert_eq!(
            rasterized, [rasterized[0]; 3],
            "{size} px: a still frame rasterizes nothing"
        );
    }
}

/// Text put further from the window than cosmic-text can place a glyph has
/// its pens held at their reach, still off the window: the frame is the one
/// drawn without it, and nothing is reported missing.
#[test]
#[ignore = "requires GPU backend"]
fn text_placed_past_its_pens_reach_leaves_the_frame_whole() {
    let label = || {
        View::new()
            .text(PANGRAM)
            .font_size(16.0)
            .text_color(Color::WHITE)
    };
    let root = |children: Vec<View>| {
        View::new()
            .style(Style::new().width(W as f32).height(H as f32))
            .children(children)
    };
    let draw = |children: Vec<View>, what: &str| {
        let mut ctx = text_context();
        let tree = laid_out(&mut ctx, root(children));
        let pixels = ctx
            .frame(CLEAR)
            .view_tree(&tree)
            .render()
            .unwrap_or_else(|error| panic!("{what}: {error}"));
        let report = ctx.last_fidelity_report();
        assert!(report.is_complete(), "{what}: {report}");
        pixels
    };

    let alone = draw(vec![label()], "the label alone");
    assert!(white_pixels(&alone) > 100, "the label draws");
    for far in [3e9, -3e9, 1e30, -1e30] {
        let what = format!("with text {far} px away");
        let distant = label().style(Style::new().absolute().left(far).top(far));
        let both = draw(vec![label(), distant], &what);
        compare_renders(
            &format!("fidelity/text_{far}_px_away"),
            &alone,
            &both,
            W,
            H,
            Fuzz::EXACT,
        )
        .unwrap_or_else(|mismatch| panic!("{what}: {mismatch}"));
    }
}

/// Every route a raster glyph takes to the frame draws the large pangram
/// whole and reports it: a tree drawn flat, a tree drawn as one image, and
/// the outlined and vibrant glyph shaders.
#[test]
#[ignore = "requires GPU backend"]
fn text_past_the_largest_raster_draws_on_every_raster_path() {
    const SIZE: f32 = 2048.0;

    let mut ctx = text_context();
    let tree = laid_out(&mut ctx, window(vec![pangram(SIZE)]));
    let pixels = ctx.render_view_tree(&tree, CLEAR).expect("the flat frame");
    assert_pangram_drew_stretched(&ctx, &pixels, "a tree drawn flat");

    let mut ctx = text_context();
    let tree = as_image(laid_out(&mut ctx, window(vec![pangram(SIZE)])), (0.0, 0.0));
    let pixels = draw_trees(&mut ctx, &[tree]).expect("the tree's image");
    assert_pangram_drew_stretched(&ctx, &pixels, "a tree drawn as one image");

    let mut ctx = text_context();
    let outlined = pangram(SIZE).text_outline(Color::WHITE, 2.0);
    let tree = laid_out(&mut ctx, window(vec![outlined]));
    let pixels = ctx
        .render_clipped_view_tree(&tree, CLEAR)
        .expect("the outlined frame");
    assert_pangram_drew_stretched(&ctx, &pixels, "outlined text");

    let mut ctx = context(HeadlessConfig::new(W, H).with_vibrant_text());
    let mut config = lumina::VibrantTextConfig::default();
    config.primary_color = [1.0; 4];
    let tree = laid_out(&mut ctx, window(vec![pangram(SIZE).text_vibrant(config)]));
    let pixels = ctx
        .render_clipped_view_tree(&tree, CLEAR)
        .expect("the vibrant frame");
    assert_pangram_drew_stretched(&ctx, &pixels, "vibrant text");
}

#[test]
#[ignore = "requires GPU backend"]
fn a_blur_past_the_chains_reach_is_reported_approximated() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let region = BackdropRegion::new(
        50.0,
        50.0,
        300.0,
        200.0,
        BackdropConfig::default()
            .blur_radius(400.0)
            .algorithm(BlurAlgorithm::DualFilter),
    );

    harness
        .render_with_backdrop(&[], &[region], &[], CLEAR)
        .expect("an approximated blur still returns the frame");
    let report = harness.last_fidelity_report();
    assert!(report.is_complete(), "{report}");
    assert_eq!(report.degraded(Degraded::BlurReach), 1, "{report}");
}
