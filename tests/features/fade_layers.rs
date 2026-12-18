//! A fading subtree composites as one layer wherever an app puts it.
//!
//! Every test here makes the same exact claim: a view faded to `p` renders as
//! the linear blend `p·with + (1−p)·without` of the frame with the view
//! opaque and the frame with the view removed from the tree — group opacity,
//! pixel for pixel. The claim fails if the layer paints above content drawn
//! after it, loses a backdrop, shifts by a sub-pixel, leaks past a clip or
//! cuts differently from the quad shader, so each scene below aims it at one
//! of those.
//!
//! Each fading view paints something over its own surface, which a
//! per-primitive fade blends twice: the claim then also fails if the view
//! took the fallback, and each test states which route it expects.
//!
//! Every scene runs at 1×, 1.5× and 2×: the layer converts between logical
//! and device pixels on its way in and out, which scale 1 cannot catch.

use lumina::Space;
use lumina::api::{Color, Position, Style, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::backend::materials::Material;
use lumina::layout::{InteractionContext, NodeTransform, ViewTree};
use lumina::{ColorScheme, GlassVariant, Overflow, Radius, TextOverflow};

const WIDTH: u32 = 400;
const HEIGHT: u32 = 300;
const SCALES: [f32; 3] = [1.0, 1.5, 2.0];
const FADE: f32 = 0.5;
const DEBUG_DIR: &str = "target/golden-debug/fade_layers";
/// The key of the view under test in every scene.
const KEY: &str = "fading";

const BG: wgpu::Color = wgpu::Color {
    r: 0.15,
    g: 0.30,
    b: 0.05,
    a: 1.0,
};

fn srgb_to_linear(byte: u8) -> f32 {
    let s = byte as f32 / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// How a fading view reaches the frame.
#[derive(Debug, PartialEq)]
enum Route {
    /// Tagged with a fade region and composited as one layer.
    Layer,
    /// Premultiplied into its primitives.
    PerPrimitive,
}

/// A context for the `WIDTH`×`HEIGHT` logical window at `scale`.
fn context_at(scale: f32, text: bool) -> HeadlessContext {
    let physical = |logical: u32| (logical as f32 * scale).ceil() as u32;
    let config = HeadlessConfig::new(physical(WIDTH), physical(HEIGHT));
    let config = if text { config.with_text() } else { config };
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");
    ctx.compositor_mut().set_scale_factor(scale);
    ctx
}

/// `root` laid out in `ctx`'s logical window at `scale`.
fn laid_out(ctx: &mut HeadlessContext, scale: f32, root: View) -> ViewTree {
    let mut tree = ViewTree::new(root).expect("tree");
    tree.set_scale_factor(scale);
    match ctx.compositor_mut().text_renderer_mut() {
        Some(measurer) => tree.compute_layout_with_text(WIDTH as f32, HEIGHT as f32, measurer),
        None => tree.compute_layout(WIDTH as f32, HEIGHT as f32),
    }
    .expect("layout");
    tree
}

/// Asserts `faded` is the group blend `p·with + (1−p)·without` at every pixel,
/// in linear light. When it is not, the three frames are saved under
/// [`DEBUG_DIR`], named after `what`.
fn assert_group_blend(what: &str, (width, height): (u32, u32), frames: [&[u8]; 3], p: f32) {
    let [with, without, faded] = frames;
    let mut worst = (0.0f32, 0, 0, 0);
    for y in 0..height {
        for x in 0..width {
            let i = ((y * width + x) * 4) as usize;
            for ch in 0..3 {
                let expected =
                    p * srgb_to_linear(with[i + ch]) + (1.0 - p) * srgb_to_linear(without[i + ch]);
                let error = (srgb_to_linear(faded[i + ch]) - expected).abs();
                if error > worst.0 {
                    worst = (error, x, y, ch);
                }
            }
        }
    }
    let (error, x, y, ch) = worst;
    if error < 0.015 {
        return;
    }
    let _ = std::fs::create_dir_all(DEBUG_DIR);
    let stem = what.replace(' ', "_");
    for (frame, pixels) in [("with", with), ("without", without), ("faded", faded)] {
        let path = format!("{DEBUG_DIR}/{stem}_{frame}.png");
        let _ = image::save_buffer(path, pixels, width, height, image::ColorType::Rgba8);
    }
    panic!(
        "{what} does not fade as one layer: pixel ({x}, {y}) channel {ch} is off by {error} \
         in linear light; frames saved under {DEBUG_DIR}"
    );
}

/// Renders `scene(true)` with [`KEY`] opaque and faded to [`FADE`], both at
/// `offset`, and `scene(false)` — the same scene without that view — then
/// asserts the fade took `route` and is the group blend of the other two at
/// every pixel, at every scale.
fn assert_fades_as_one_layer(
    what: &str,
    text: bool,
    scene: impl Fn(bool) -> View,
    offset: (f32, f32),
    route: Route,
) {
    assert_fades_as_one_layer_at(&SCALES, what, text, scene, offset, route);
}

/// [`assert_fades_as_one_layer`] at `scales`.
fn assert_fades_as_one_layer_at(
    scales: &[f32],
    what: &str,
    text: bool,
    scene: impl Fn(bool) -> View,
    offset: (f32, f32),
    route: Route,
) {
    for &scale in scales {
        let mut ctx = context_at(scale, text);
        let without_tree = laid_out(&mut ctx, scale, scene(false));
        let mut tree = laid_out(&mut ctx, scale, scene(true));

        let without = ctx
            .render_clipped_view_tree(&without_tree, BG)
            .expect("render");
        let mut frame = |opacity: f32| {
            assert!(tree.set_node_transform_by_key(
                KEY,
                NodeTransform {
                    offset,
                    opacity,
                    ..Default::default()
                },
            ));
            ctx.render_clipped_view_tree(&tree, BG).expect("render")
        };
        let with = frame(1.0);
        let faded = frame(FADE);
        assert_ne!(with, without, "the view under test must paint something");

        let layered = tree
            .generate_clipped_scene(&InteractionContext::new(), 0.0)
            .quad_groups
            .iter()
            .filter_map(|g| g.filter.as_ref())
            .any(|f| f.is_fade() && f.opacity == FADE);
        let taken = if layered {
            Route::Layer
        } else {
            Route::PerPrimitive
        };
        assert_eq!(taken, route, "the fade took the wrong route at {scale}x");

        assert_group_blend(
            &format!("{what} at {scale}x"),
            ctx.dimensions(),
            [&with, &without, &faded],
            FADE,
        );
    }
}

/// A window-sized root that clips, as every app's scroll viewport does.
fn clipping_root() -> View {
    View::new().style(
        Style::new()
            .width(WIDTH as f32)
            .height(HEIGHT as f32)
            .overflow(Overflow::Hidden),
    )
}

/// `before`, then `fading` when `with` is set, then `after`.
fn scene_children(with: bool, before: Vec<View>, fading: View, after: Vec<View>) -> Vec<View> {
    before
        .into_iter()
        .chain(with.then_some(fading))
        .chain(after)
        .collect()
}

/// A label-sized square painted over its parent's surface.
fn inset() -> View {
    View::new().style(
        Style::new()
            .position(Position::Absolute)
            .left(20.0)
            .top(20.0)
            .width(60.0)
            .height(40.0)
            .background(Color::WHITE),
    )
}

/// The view under test: a rounded red card with an [`inset`].
fn card() -> View {
    View::new()
        .key(KEY)
        .style(
            Style::new()
                .position(Position::Absolute)
                .left(40.0)
                .top(40.0)
                .width(160.0)
                .height(100.0)
                .corner_radius(Radius::Px(12.0))
                .background(Color::srgb(0.85, 0.10, 0.10)),
        )
        .child(inset())
}

/// Two overlapping translucent children: the scene where group opacity and
/// per-primitive fading provably differ.
#[test]
#[ignore = "requires GPU backend"]
fn overlapping_translucency_fades_as_one_layer_under_a_clip() {
    let child = |left: f32| {
        View::new().style(
            Style::new()
                .position(Position::Absolute)
                .left(left)
                .top(0.0)
                .width(120.0)
                .height(80.0)
                .background(Color::linear(0.85, 0.10, 0.10, 0.5)),
        )
    };
    let pair = || {
        View::new()
            .key(KEY)
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .left(40.0)
                    .top(40.0)
                    .width(200.0)
                    .height(80.0),
            )
            .children([child(0.0), child(80.0)])
    };
    assert_fades_as_one_layer(
        "the translucent pair",
        false,
        |with| clipping_root().children(scene_children(with, vec![], pair(), vec![])),
        (0.0, 0.0),
        Route::Layer,
    );
}

/// A later sibling at the same z covers the fading card; the layer must stay
/// beneath it, where the card paints in tree order.
#[test]
#[ignore = "requires GPU backend"]
fn a_fade_layer_stays_beneath_what_paints_after_it() {
    let cover = || {
        View::new().style(
            Style::new()
                .position(Position::Absolute)
                .left(120.0)
                .top(80.0)
                .width(160.0)
                .height(100.0)
                .background(Color::srgb(0.20, 0.40, 0.90)),
        )
    };
    assert_fades_as_one_layer(
        "the covered card",
        false,
        |with| clipping_root().children(scene_children(with, vec![], card(), vec![cover()])),
        (0.0, 0.0),
        Route::Layer,
    );
}

/// A fading glass card frosts what is behind it the whole way through the
/// fade: the layer resolves its backdrop against the stripes beneath it.
#[test]
#[ignore = "requires GPU backend"]
fn fading_glass_keeps_its_frost() {
    let stripes = || {
        (0..40)
            .map(|i| {
                View::new().style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(i as f32 * 10.0)
                        .top(0.0)
                        .width(10.0)
                        .height(HEIGHT as f32)
                        .background(if i % 2 == 0 {
                            Color::srgb(0.05, 0.05, 0.15)
                        } else {
                            Color::srgb(0.95, 0.85, 0.20)
                        }),
                )
            })
            .collect()
    };
    let glass = || {
        View::new()
            .key(KEY)
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .left(60.0)
                    .top(60.0)
                    .width(240.0)
                    .height(160.0)
                    .corner_radius(Radius::Px(16.0))
                    .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Light)),
            )
            .child(inset())
    };
    assert_fades_as_one_layer(
        "the glass card",
        false,
        |with| clipping_root().children(scene_children(with, stripes(), glass(), vec![])),
        (0.0, 0.0),
        Route::Layer,
    );
}

/// A card sliding in from past its container's edge: the layer is cut to the
/// clip, and nothing of it shows outside.
#[test]
#[ignore = "requires GPU backend"]
fn a_fade_layer_crossing_its_clip_is_cut_by_it() {
    let panel = |with: bool| {
        View::new()
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .left(100.0)
                    .top(50.0)
                    .width(200.0)
                    .height(150.0)
                    .overflow(Overflow::Hidden),
            )
            .children(scene_children(with, vec![], card(), vec![]))
    };
    // The card's box is at (140, 90); the offset puts its right half past
    // the panel's right edge.
    assert_fades_as_one_layer(
        "the sliding card",
        false,
        |with| clipping_root().child(panel(with)),
        (80.0, 0.0),
        Route::Layer,
    );
}

/// A clip whose edges fall between pixels: the layer's composite keeps
/// exactly the pixels the quad shader keeps for the same clip.
///
/// At 1× only. Scaled, the shifted panel starts the layer on an odd device
/// pixel, and the card's inset puts a corner a fraction of a pixel inside
/// it. The shader anti-aliases a corner by the derivative of its distance
/// field, taken over 2×2 pixel blocks; a target starting on an odd pixel
/// groups pixels differently from the window, so that corner pixel lands
/// up to a dozen levels from the same corner drawn directly. Starting layers
/// on even pixels removes it, but equal layers on odd and even pixels then
/// stop sharing a cached render.
#[test]
#[ignore = "requires GPU backend"]
fn a_fractional_clip_edge_cuts_the_layer_where_it_cuts_the_content() {
    for shift in [0.3, 0.7] {
        // Translation moves the panel, and its clip, off the pixel grid; the
        // card overhangs the clip on every side.
        let panel = |with: bool| {
            View::new()
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(100.0)
                        .top(50.0)
                        .width(120.0)
                        .height(80.0)
                        .overflow(Overflow::Hidden)
                        .translation(shift, shift),
                )
                .children(scene_children(with, vec![], card(), vec![]))
        };
        assert_fades_as_one_layer_at(
            &[1.0],
            &format!("the view shifted by {shift}"),
            false,
            |with| clipping_root().child(panel(with)),
            (-60.0, -50.0),
            Route::Layer,
        );
    }
}

/// A fading view taller than any device's largest texture, under a
/// window-sized clip: its layer is cut to the window, so it still flattens.
#[test]
#[ignore = "requires GPU backend"]
fn a_fade_layer_taller_than_the_device_limit_is_cut_to_the_window() {
    // Past the 32768 of the largest `max_texture_dimension_2d` a GPU reports.
    const TALLER_THAN_ANY_TEXTURE: f32 = 40_000.0;
    let page = || {
        View::new()
            .key(KEY)
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .left(20.0)
                    .top(-500.0)
                    .width(300.0)
                    .height(TALLER_THAN_ANY_TEXTURE)
                    .background(Color::srgb(0.85, 0.10, 0.10)),
            )
            .child(
                View::new().style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(40.0)
                        .top(560.0)
                        .width(60.0)
                        .height(40.0)
                        .background(Color::WHITE),
                ),
            )
    };
    assert_fades_as_one_layer(
        "the tall page",
        false,
        |with| clipping_root().children(scene_children(with, vec![], page(), vec![])),
        (0.0, 0.0),
        Route::Layer,
    );
}

/// A truncated label on a row's surface, fading under a clip. The label
/// keeps its own box inside the layer: its leading `j` hangs a pixel left of
/// that box, and the frame with the row opaque cuts it there.
#[test]
#[ignore = "requires GPU backend"]
fn a_truncated_label_fades_in_its_box() {
    for mode in [TextOverflow::Clip, TextOverflow::Ellipsis] {
        let row = move || {
            let label = View::new()
                .text("jiffy WAVY MOVE WAVY MOVE WAVY MOVE")
                .font_size(24.0)
                .text_color(Color::WHITE)
                .text_overflow(mode)
                .style(Style::new().width(100.0).height(40.0).min_width(0.0));
            View::new()
                .key(KEY)
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(20.0)
                        .top(40.0)
                        .width(300.0)
                        .height(60.0)
                        .padding_left(Space::Px(20.0))
                        .background(Color::srgb(0.20, 0.20, 0.25)),
                )
                .child(label)
        };
        assert_fades_as_one_layer(
            &format!("the {mode:?} label"),
            true,
            |with| clipping_root().children(scene_children(with, vec![], row(), vec![])),
            (0.0, 0.0),
            Route::Layer,
        );
    }
}

/// A fading view whose content is a blurred child: the child renders as its
/// own filter layer, so the fade premultiplies into it — and a single layer
/// scaled by `p` is still the exact group blend. (It paints nothing of its
/// own for the fallback to blend twice.)
#[test]
#[ignore = "requires GPU backend"]
fn a_filtered_child_fades_with_its_parent() {
    let host = || {
        View::new()
            .key(KEY)
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .left(80.0)
                    .top(80.0)
                    .width(160.0)
                    .height(120.0),
            )
            .child(
                View::new().style(
                    Style::new()
                        .width(120.0)
                        .height(80.0)
                        .background(Color::srgb(0.85, 0.10, 0.10))
                        .filter(lumina::api::Filter::Blur(4.0)),
                ),
            )
    };
    assert_fades_as_one_layer(
        "the blurred host",
        false,
        |with| clipping_root().children(scene_children(with, vec![], host(), vec![])),
        (0.0, 0.0),
        Route::PerPrimitive,
    );
}

/// A fading toast, with a label on its surface, in an overlay that is itself
/// mid-slide and mid-fade. The overlay moves the toast's layer and its text
/// together, and its opacity multiplies into the layer's composite: the frame
/// is the group blend at the product of the two fades.
#[test]
#[ignore = "requires GPU backend"]
fn a_fade_layer_in_a_sliding_fading_overlay() {
    use lumina::api::ViewTransition;
    use lumina::layout::OverlayLayer;

    const OVERLAY_START_OPACITY: f32 = 0.2;
    const PROGRESS: f32 = 0.5;
    let overlay_opacity = OVERLAY_START_OPACITY + (1.0 - OVERLAY_START_OPACITY) * PROGRESS;

    for scale in SCALES {
        let mut ctx = context_at(scale, true);
        // The main tree under a toast overlay starting at `start_opacity`,
        // `PROGRESS` of the way through a slide in from the right.
        let mut frame = |start_opacity: f32, toast_opacity: Option<f32>| {
            let toast = View::new()
                .key(KEY)
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(60.0)
                        .top(60.0)
                        .width(220.0)
                        .height(60.0)
                        .padding_left(Space::Px(16.0))
                        .background(Color::srgb(0.20, 0.20, 0.25)),
                )
                .child(
                    View::new()
                        .text("Saved")
                        .font_size(24.0)
                        .text_color(Color::WHITE),
                );
            let overlay_root = View::new()
                .style(Style::new().width(WIDTH as f32).height(HEIGHT as f32))
                .children(toast_opacity.map(|_| toast));
            let mut layer = OverlayLayer::new("toasts", ViewTree::new(overlay_root).expect("tree"))
                .entry(ViewTransition::modal(1.0, start_opacity).with_offset(40.0, 0.0));
            layer.animation_progress = PROGRESS;

            let main = clipping_root().child(
                View::new().style(
                    Style::new()
                        .width(WIDTH as f32)
                        .height(HEIGHT as f32)
                        .background(Color::srgb(0.30, 0.50, 0.30)),
                ),
            );
            let mut tree = ViewTree::new(main).expect("tree");
            tree.set_scale_factor(scale);
            tree.set_overlay(layer);
            let measurer = ctx.compositor_mut().text_renderer_mut().unwrap();
            tree.compute_layout_with_text(WIDTH as f32, HEIGHT as f32, measurer)
                .expect("layout");
            if let Some(opacity) = toast_opacity {
                let overlay = tree.overlay_mut("toasts").expect("the overlay");
                assert!(overlay.set_node_transform_by_key(
                    KEY,
                    NodeTransform {
                        opacity,
                        ..Default::default()
                    },
                ));
            }
            ctx.render_clipped_view_tree(&tree, BG).expect("render")
        };

        let with = frame(1.0, Some(1.0));
        let without = frame(OVERLAY_START_OPACITY, None);
        let faded = frame(OVERLAY_START_OPACITY, Some(FADE));
        assert_group_blend(
            &format!("the toast at {scale}x"),
            ctx.dimensions(),
            [&with, &without, &faded],
            FADE * overlay_opacity,
        );
    }
}

/// Thirteen translucent pairs fading at once, more than a frame once had
/// layer targets for: every one composites as a layer of its own, so the
/// frame is still the group blend where each pair's children overlap. Every
/// pair starts on an even device pixel at each scale, clear of the odd-origin
/// corners [`a_fractional_clip_edge_cuts_the_layer_where_it_cuts_the_content`]
/// describes.
#[test]
#[ignore = "requires GPU backend"]
fn thirteen_simultaneous_fades_each_fade_as_one_layer() {
    const PAIRS: usize = 13;
    const COLUMNS: usize = 4;
    let key = |i: usize| format!("{KEY}-{i}");
    let pair = |i: usize| {
        let child = |left: f32| {
            View::new().style(
                Style::new()
                    .position(Position::Absolute)
                    .left(left)
                    .top(0.0)
                    .width(40.0)
                    .height(30.0)
                    .background(Color::linear(0.85, 0.10, 0.10, 0.5)),
            )
        };
        View::new()
            .key(key(i))
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .left(20.0 + (i % COLUMNS) as f32 * 96.0)
                    .top(20.0 + (i / COLUMNS) as f32 * 72.0)
                    .width(70.0)
                    .height(30.0),
            )
            .children([child(0.0), child(30.0)])
    };
    for scale in SCALES {
        let mut ctx = context_at(scale, false);
        let without_tree = laid_out(&mut ctx, scale, clipping_root());
        let without = ctx
            .render_clipped_view_tree(&without_tree, BG)
            .expect("render");
        let mut tree = laid_out(
            &mut ctx,
            scale,
            clipping_root().children((0..PAIRS).map(pair).collect::<Vec<_>>()),
        );
        let mut frame = |opacity: f32| {
            for i in 0..PAIRS {
                assert!(tree.set_node_transform_by_key(
                    &key(i),
                    NodeTransform {
                        opacity,
                        ..Default::default()
                    },
                ));
            }
            ctx.render_clipped_view_tree(&tree, BG).expect("render")
        };
        let with = frame(1.0);
        let faded = frame(FADE);
        assert_group_blend(
            &format!("thirteen pairs at {scale}x"),
            ctx.dimensions(),
            [&with, &without, &faded],
            FADE,
        );
    }
}

/// Fading glass on the premultiply fallback (under a stencil clip or with a
/// clip inside it) must fade its backdrop frost in lockstep with the quad —
/// never leaving full frost standing at near-zero opacity or half opacity.
#[test]
#[ignore = "requires GPU backend"]
fn fading_glass_on_premultiply_fallback_fades_its_frost() {
    let stripes = || {
        (0..40)
            .map(|i| {
                View::new().style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(i as f32 * 10.0)
                        .top(0.0)
                        .width(10.0)
                        .height(HEIGHT as f32)
                        .background(if i % 2 == 0 {
                            Color::srgb(0.05, 0.05, 0.15)
                        } else {
                            Color::srgb(0.95, 0.85, 0.20)
                        }),
                )
            })
            .collect::<Vec<_>>()
    };

    // Case 1: glass fading under an outer stencil clip (non-rect polygon).
    let under_stencil = |with: bool, glass_opacity: f32| {
        let glass = View::new().key(KEY).style(
            Style::new()
                .position(Position::Absolute)
                .left(60.0)
                .top(60.0)
                .width(240.0)
                .height(160.0)
                .corner_radius(Radius::Px(16.0))
                .opacity(glass_opacity)
                .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Light)),
        );
        let stencil_host = View::new()
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .left(0.0)
                    .top(0.0)
                    .width(WIDTH as f32)
                    .height(HEIGHT as f32)
                    .clip_shape(lumina::api::Shape::hexagon())
                    .overflow(Overflow::Hidden),
            )
            .children(scene_children(with, stripes(), glass, vec![]));
        clipping_root().child(stencil_host)
    };

    // Case 2: glass fading with an inner Overflow::Hidden clip inside it.
    let with_inner_clip = |with: bool, glass_opacity: f32| {
        let inner_clip = View::new()
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .left(10.0)
                    .top(10.0)
                    .width(10.0)
                    .height(10.0)
                    .overflow(Overflow::Hidden),
            )
            .child(
                View::new().style(
                    Style::new()
                        .width(4.0)
                        .height(4.0)
                        .opacity(glass_opacity)
                        .background(Color::WHITE),
                ),
            );
        let glass = View::new()
            .key(KEY)
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .left(60.0)
                    .top(60.0)
                    .width(240.0)
                    .height(160.0)
                    .corner_radius(Radius::Px(16.0))
                    .opacity(glass_opacity)
                    .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Light)),
            )
            .child(inner_clip);
        clipping_root().children(scene_children(with, stripes(), glass, vec![]))
    };

    // Case 3: plain Style::backdrop (fs_copy path) fading under a stencil clip.
    let plain_backdrop_under_stencil = |with: bool, glass_opacity: f32| {
        let glass = View::new().key(KEY).style(
            Style::new()
                .position(Position::Absolute)
                .left(60.0)
                .top(60.0)
                .width(240.0)
                .height(160.0)
                .corner_radius(Radius::Px(16.0))
                .opacity(glass_opacity)
                .backdrop(12.0),
        );
        let stencil_host = View::new()
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .left(0.0)
                    .top(0.0)
                    .width(WIDTH as f32)
                    .height(HEIGHT as f32)
                    .clip_shape(lumina::api::Shape::hexagon())
                    .overflow(Overflow::Hidden),
            )
            .children(scene_children(with, stripes(), glass, vec![]));
        clipping_root().child(stencil_host)
    };

    for (label, build) in [
        ("stencil_clip", &under_stencil as &dyn Fn(bool, f32) -> View),
        ("inner_clip", &with_inner_clip as &dyn Fn(bool, f32) -> View),
        (
            "plain_backdrop_stencil",
            &plain_backdrop_under_stencil as &dyn Fn(bool, f32) -> View,
        ),
    ] {
        for &scale in &[1.0_f32, 2.0_f32] {
            let mut ctx = context_at(scale, false);
            let (pw, ph) = ctx.dimensions();
            let without_tree = laid_out(&mut ctx, scale, build(false, 1.0));
            let without = ctx
                .render_clipped_view_tree(&without_tree, BG)
                .expect("render without");

            // At Style::opacity(0.0), both fill/border and frost must vanish
            // completely (byte-exact match with scene without the glass view).
            let zero_tree = laid_out(&mut ctx, scale, build(true, 0.0));
            let zero = ctx
                .render_clipped_view_tree(&zero_tree, BG)
                .expect("render opacity 0");
            assert_eq!(
                zero, without,
                "{label} at {scale}x: glass at Style::opacity(0.0) must leave zero frost"
            );

            // Drive NodeTransform fades through the premultiply fallback.
            let mut tree = laid_out(&mut ctx, scale, build(true, 1.0));
            let mut render_at = |opacity: f32| {
                assert!(tree.set_node_transform_by_key(
                    KEY,
                    NodeTransform {
                        opacity,
                        ..Default::default()
                    },
                ));
                ctx.render_clipped_view_tree(&tree, BG).expect("render")
            };
            let full = render_at(1.0);
            let near_zero = render_at(0.002);
            let half = render_at(0.5);

            // Confirm the fade actually took the premultiply fallback.
            let layered = tree
                .generate_clipped_scene(&InteractionContext::new(), 0.0)
                .quad_groups
                .iter()
                .filter_map(|g| g.filter.as_ref())
                .any(|f| f.is_fade());
            assert!(
                !layered,
                "{label} at {scale}x: expected premultiply fallback, not layer route"
            );

            // Sample interior pixels of the glass card (well clear of rounded
            // corners and the 10x10 inner clip).
            let mut max_near_zero_err = 0u8;
            let mut half_interior_diffs_from_full = 0usize;
            let mut half_interior_diffs_from_without = 0usize;
            let x0 = (110.0 * scale) as u32;
            let x1 = (260.0 * scale) as u32;
            let y0 = (110.0 * scale) as u32;
            let y1 = (190.0 * scale) as u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = ((y * pw + x) * 4) as usize;
                    for c in 0..3 {
                        max_near_zero_err =
                            max_near_zero_err.max(near_zero[i + c].abs_diff(without[i + c]));
                    }
                    if (0..3).any(|c| half[i + c].abs_diff(full[i + c]) > 15) {
                        half_interior_diffs_from_full += 1;
                    }
                    if (0..3).any(|c| half[i + c].abs_diff(without[i + c]) > 15) {
                        half_interior_diffs_from_without += 1;
                    }
                }
            }
            assert!(
                max_near_zero_err <= 4,
                "{label} at {scale}x: near-zero premultiply fade left glass frost standing \
                 (max channel diff {max_near_zero_err} vs plain scene)"
            );
            assert!(
                half_interior_diffs_from_full > 100 && half_interior_diffs_from_without > 100,
                "{label} at {scale}x: half-opacity premultiply fade must sit between plain \
                 and full frost (diffs from full={half_interior_diffs_from_full}, \
                 from without={half_interior_diffs_from_without})"
            );
            let _ = ph;
        }
    }
}
