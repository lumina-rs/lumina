//! Presence: children entering, leaving and moving (`animate_children`).
//!
//! These render through `HeadlessFrame::animated_view_tree`, the path
//! that renders exit ghosts and group-opacity fades, while
//! `update_presence_animations` drives the springs as the frame loop does.
//!
//! The rows are flat, so a frame is predictable from how far its springs have
//! run: each row is a rectangle at its slot, offset and faded by that
//! progress, and ghosts paint above live rows. The progress is read off the
//! frame at a pixel where one fading row lies over bare ground, and every
//! pixel more than a pixel from a row's edge must then be what the
//! rectangles composite to.

use lumina::Space;
use lumina::api::{ChildAnimation, Edge};

use super::*;

const PRESENCE_W: u32 = 240;
const PRESENCE_H: u32 = 220;
const PRESENCE_CLEAR: wgpu::Color = wgpu::Color {
    r: 0.08,
    g: 0.09,
    b: 0.11,
    a: 1.0,
};

fn presence_ground() -> Color {
    Color::linear(
        PRESENCE_CLEAR.r as f32,
        PRESENCE_CLEAR.g as f32,
        PRESENCE_CLEAR.b as f32,
        1.0,
    )
}

/// Each row's colour by identity, so a row stays recognizable across
/// enters, exits and reorders.
fn row_color(key: &str) -> Color {
    match key {
        "a" => Color::srgb(0.85, 0.25, 0.25),
        "b" => Color::srgb(0.25, 0.45, 0.85),
        "c" => Color::rgb(64, 179, 102),
        _ => Color::rgb(230, 166, 51),
    }
}

/// Corner radius of every row.
const ROW_RADIUS: f32 = 8.0;

/// Row `i`'s slot: rows are 36 tall, 8 apart, inside 16 px of padding, and
/// span x 16–224.
fn slot(i: usize) -> [f32; 4] {
    let top = 16.0 + 44.0 * i as f32;
    [16.0, top, 224.0, top + 36.0]
}

/// The row's slot moved by `(dx, dy)`.
fn shifted([x0, y0, x1, y1]: [f32; 4], dx: f32, dy: f32) -> [f32; 4] {
    [x0 + dx, y0 + dy, x1 + dx, y1 + dy]
}

/// A vertical "toast stack": one solid, rounded row per key. With `spec`
/// the stack animates its children and each row carries its key; without,
/// it is the same stack drawn still, unkeyed so it shares no presence state.
fn presence_stack(spec: Option<ChildAnimation>, keys: &[&str]) -> View {
    let style = Style::new()
        .width(PRESENCE_W as f32)
        .height(PRESENCE_H as f32)
        .column()
        .gap(Space::Px(8.0))
        .padding(Space::Px(16.0));
    let stack = match &spec {
        Some(spec) => View::new()
            .key("stack")
            .animate_children(spec.clone())
            .style(style),
        None => View::new().style(style),
    };
    stack.children(keys.iter().map(|&key| {
        let row = View::new().style(
            Style::new()
                .height(36.0)
                .background(row_color(key))
                .corner_radius(Radius::Px(ROW_RADIUS)),
        );
        if spec.is_some() {
            row.key(key.to_owned())
        } else {
            row
        }
    }))
}

fn presence_tree(spec: Option<ChildAnimation>, keys: &[&str]) -> ViewTree {
    let mut tree = ViewTree::new(presence_stack(spec, keys)).expect("tree");
    tree.compute_layout(PRESENCE_W as f32, PRESENCE_H as f32)
        .expect("layout");
    tree
}

fn presence_context() -> HeadlessContext {
    pollster::block_on(HeadlessContext::new(HeadlessConfig::new(
        PRESENCE_W, PRESENCE_H,
    )))
    .expect("context")
}

/// Drives the presence pipeline until it settles, then warms the
/// scene-fragment cache so a later removal has fragments to freeze its exit
/// ghost from.
fn settle_and_warm(ctx: &mut HeadlessContext, tree: &mut ViewTree) {
    settle(ctx, tree);
    let _ = tree.generate_clipped_scene(ctx.interaction_state(), 0.0);
}

/// Ticks presence until nothing is in flight.
fn settle(ctx: &mut HeadlessContext, tree: &mut ViewTree) {
    let dt = 1.0 / FPS;
    let settled = (0..600).any(|_| {
        !ctx.interaction_state_mut()
            .update_presence_animations(tree, dt)
    });
    assert!(settled, "presence settles within 30 s of simulated time");
}

/// `tree` with its children rebuilt as `keys`, mid-flight to them.
fn rebuilt(
    ctx: &mut HeadlessContext,
    spec: ChildAnimation,
    from: &[&str],
    to: &[&str],
) -> ViewTree {
    let mut tree = presence_tree(Some(spec.clone()), from);
    settle_and_warm(ctx, &mut tree);
    tree.set_root(presence_stack(Some(spec), to))
        .expect("set_root");
    tree.compute_layout(PRESENCE_W as f32, PRESENCE_H as f32)
        .expect("layout");
    tree
}

/// Key frames rendered across the 10-frame flight (CPU presence springs still
/// tick every frame). Frame 0 checks initial mid-flight, frame 1 checks
/// staggered entry, frames 3 and 6 check mid/late motion, frame 9 checks
/// settled state.
const PRESENCE_KEY_FRAMES: [usize; 5] = [0, 1, 3, 6, 9];

/// Ticks presence across all `FRAME_COUNT` frames and renders
/// [`PRESENCE_KEY_FRAMES`], collecting each for review under `name`.
fn presence_frames(
    ctx: &mut HeadlessContext,
    tree: &mut ViewTree,
    name: &str,
) -> Vec<(usize, Vec<u8>)> {
    let dt = 1.0 / FPS;
    let mut rendered = Vec::with_capacity(PRESENCE_KEY_FRAMES.len());
    for frame in 0..FRAME_COUNT {
        ctx.interaction_state_mut()
            .update_presence_animations(tree, dt);
        if !PRESENCE_KEY_FRAMES.contains(&frame) {
            continue;
        }
        let pixels = ctx
            .frame(PRESENCE_CLEAR)
            .animated_view_tree(tree)
            .render()
            .expect("render");
        capture(
            &format!("animations/{name}_{frame:02}"),
            &pixels,
            PRESENCE_W,
            PRESENCE_H,
        )
        .expect("capture");
        rendered.push((frame, pixels));
    }
    rendered
}

/// Settles `tree` and checks that it ends as the stack of `keys` drawn
/// still, and that every frame from the first to draw it on draws nothing
/// else: a settled list stays put. Returns that first frame, if one of
/// `frames` reached it.
fn assert_settles_as(
    ctx: &mut HeadlessContext,
    tree: &mut ViewTree,
    frames: &[(usize, Vec<u8>)],
    keys: &[&str],
    name: &str,
) -> Option<usize> {
    settle(ctx, tree);
    let settled = ctx
        .frame(PRESENCE_CLEAR)
        .animated_view_tree(tree)
        .render()
        .expect("render");
    let still = ctx
        .frame(PRESENCE_CLEAR)
        .animated_view_tree(&presence_tree(None, keys))
        .render()
        .expect("render");
    compare_renders(
        &format!("animations/{name}_settled"),
        &still,
        &settled,
        PRESENCE_W,
        PRESENCE_H,
        Fuzz::EXACT,
    )
    .expect("the settled list is the list drawn still");
    let first_idx = frames.iter().position(|(_, pixels)| *pixels == still)?;
    let first_frame = frames[first_idx].0;
    for (frame, pixels) in frames.iter().skip(first_idx) {
        assert!(
            *pixels == still,
            "{name} frame {frame}: the list moves again after settling at frame {first_frame}"
        );
    }
    Some(first_frame)
}

/// A row of a presence frame: a rounded rectangle painted in `color` at
/// `alpha`, in paint order.
struct Paint {
    rect: [f32; 4],
    color: Color,
    alpha: f32,
}

/// Whether the pixel centred on `(px, py)` lies within a pixel of `rect`'s
/// outline or inside one of its rounded corners: where coverage, not the
/// rectangle's colour, decides the pixel.
fn near_outline([x0, y0, x1, y1]: [f32; 4], px: f32, py: f32) -> bool {
    let within_x = px > x0 - 1.0 && px < x1 + 1.0;
    let within_y = py > y0 - 1.0 && py < y1 + 1.0;
    let on_vertical = within_y && ((px - x0).abs() < 1.0 || (px - x1).abs() < 1.0);
    let on_horizontal = within_x && ((py - y0).abs() < 1.0 || (py - y1).abs() < 1.0);
    let in_corner_x = px < x0 + ROW_RADIUS || px > x1 - ROW_RADIUS;
    let in_corner_y = py < y0 + ROW_RADIUS || py > y1 - ROW_RADIUS;
    on_vertical || on_horizontal || (within_x && within_y && in_corner_x && in_corner_y)
}

/// Checks a presence frame against the rows that should be painted in it:
/// every pixel clear of the rows' outlines must be the rows composited over
/// the clear colour in linear light, within `levels`.
fn assert_paints(frame: &[u8], paints: &[Paint], levels: u8, what: &str) {
    for y in 0..PRESENCE_H {
        for x in 0..PRESENCE_W {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            if paints.iter().any(|paint| near_outline(paint.rect, px, py)) {
                continue;
            }
            let expected = paints
                .iter()
                .filter(|paint| {
                    let [x0, y0, x1, y1] = paint.rect;
                    px > x0 && px < x1 && py > y0 && py < y1
                })
                .fold(presence_ground(), |under, paint| {
                    let mix =
                        |top: f32, bottom: f32| top * paint.alpha + bottom * (1.0 - paint.alpha);
                    Color::linear(
                        mix(paint.color.linear_r(), under.linear_r()),
                        mix(paint.color.linear_g(), under.linear_g()),
                        mix(paint.color.linear_b(), under.linear_b()),
                        1.0,
                    )
                });
            let actual = rgb(frame, PRESENCE_W, x, y);
            assert!(
                near(actual, encode(expected), levels),
                "{what}: pixel ({x}, {y}) is {actual:?}, the rows paint {:?}",
                encode(expected)
            );
        }
    }
}

/// How opaque a row of `color` painted over bare ground at `(x, y)` is.
fn opacity_at(frame: &[u8], x: u32, y: u32, color: Color) -> f32 {
    coverage(
        rgb(frame, PRESENCE_W, x, y),
        encode(presence_ground()),
        encode(color),
    )
    .clamp(0.0, 1.0)
}

/// All four presence scenarios (staggered enter, middle dismiss with FLIP,
/// filtered fade-in-place with FLIP, and reorder FLIP) share one 240×220
/// `HeadlessContext`, resetting interaction state between scenarios.
#[test]
#[ignore = "requires GPU backend"]
fn presence_animations() {
    let mut ctx = presence_context();

    // 1. Toasts entering: each row slides in from 32 px right of its slot as
    // it fades in, 0.08 s after the row above it.
    {
        let keys = ["a", "b", "c"];
        let spec = ChildAnimation::slide(Edge::Right, 32.0).stagger(0.08);
        let mut tree = presence_tree(Some(spec), &keys);
        let frames = presence_frames(&mut ctx, &mut tree, "presence_toast_enter");

        let mut faded_in = [0.0_f32; 3];
        for (frame, pixels) in &frames {
            let frame = *frame;
            let time = (frame + 1) as f32 / FPS;
            let mut paints = Vec::new();
            for (i, key) in keys.iter().enumerate() {
                let alpha = opacity_at(pixels, 200, slot(i)[1] as u32 + 18, row_color(key));
                if time < 0.08 * i as f32 {
                    assert_eq!(
                        alpha, 0.0,
                        "frame {frame}: row {key} enters before its turn"
                    );
                }
                assert!(
                    alpha >= faded_in[i] - 0.005,
                    "frame {frame}: row {key} fades back out to {alpha}"
                );
                if frame == 0 && i == 0 {
                    assert!(
                        (0.1..0.9).contains(&alpha),
                        "the first row is on its way in, not in or absent: {alpha}"
                    );
                }
                faded_in[i] = alpha;
                paints.push(Paint {
                    rect: shifted(slot(i), 32.0 * (1.0 - alpha), 0.0),
                    color: row_color(key),
                    alpha,
                });
            }
            assert_paints(pixels, &paints, 2, &format!("enter frame {frame}"));
        }
        assert!(
            faded_in.iter().all(|&alpha| alpha > 0.95),
            "every row is nearly in after {FRAME_COUNT} frames: {faded_in:?}"
        );
        assert_settles_as(&mut ctx, &mut tree, &frames, &keys, "presence_toast_enter");
    }

    ctx.reset_interaction_state();

    // 2. The middle toast dismisses: its ghost slides 32 px right as it fades,
    // painted above the row below while that row glides up into the gap.
    {
        let spec = ChildAnimation::slide(Edge::Right, 32.0);
        let mut tree = rebuilt(&mut ctx, spec, &["a", "b", "c"], &["a", "c"]);
        assert!(
            tree.has_active_presence(ctx.interaction_state()),
            "the dismissal leaves an exit ghost in flight"
        );
        let frames = presence_frames(&mut ctx, &mut tree, "presence_middle_dismiss_flip");

        let mut remaining = 1.0;
        for (frame, pixels) in &frames {
            let frame = *frame;
            let alpha = opacity_at(pixels, 232, 78, row_color("b"));
            assert!(alpha <= remaining, "frame {frame}: the ghost fades back in");
            if frame == 0 {
                assert!(alpha > 0.25, "the ghost is mid-exit, not gone: {alpha}");
            }
            remaining = alpha;
            let paints = [
                Paint {
                    rect: slot(0),
                    color: row_color("a"),
                    alpha: 1.0,
                },
                Paint {
                    rect: shifted(slot(1), 0.0, 44.0 * alpha),
                    color: row_color("c"),
                    alpha: 1.0,
                },
                Paint {
                    rect: shifted(slot(1), 32.0 * (1.0 - alpha), 0.0),
                    color: row_color("b"),
                    alpha,
                },
            ];
            assert_paints(pixels, &paints, 2, &format!("dismiss frame {frame}"));
        }
        assert_eq!(
            remaining, 0.0,
            "the ghost is gone after {FRAME_COUNT} frames"
        );
        assert_settles_as(
            &mut ctx,
            &mut tree,
            &frames,
            &["a", "c"],
            "presence_middle_dismiss_flip",
        )
        .expect("the list settles within the frames rendered");
    }

    ctx.reset_interaction_state();

    // 3. Filtering out two rows: their ghosts fade in place above the
    // survivors as those glide up to close the gaps.
    {
        let mut tree = rebuilt(
            &mut ctx,
            ChildAnimation::new(),
            &["a", "b", "c", "d"],
            &["b", "d"],
        );
        assert!(
            tree.has_active_presence(ctx.interaction_state()),
            "the filtered rows leave exit ghosts in flight"
        );
        let frames = presence_frames(&mut ctx, &mut tree, "presence_list_filter");

        let mut remaining = 1.0;
        for (frame, pixels) in &frames {
            let frame = *frame;
            let alpha = coverage(
                rgb(pixels, PRESENCE_W, 120, 50),
                encode(row_color("b")),
                encode(row_color("a")),
            )
            .clamp(0.0, 1.0);
            assert!(alpha <= remaining, "frame {frame}: the ghosts fade back in");
            if frame == 0 {
                assert!(alpha > 0.25, "the ghosts are mid-exit, not gone: {alpha}");
            }
            remaining = alpha;
            let paints = [
                Paint {
                    rect: shifted(slot(0), 0.0, 44.0 * alpha),
                    color: row_color("b"),
                    alpha: 1.0,
                },
                Paint {
                    rect: shifted(slot(1), 0.0, 88.0 * alpha),
                    color: row_color("d"),
                    alpha: 1.0,
                },
                Paint {
                    rect: slot(0),
                    color: row_color("a"),
                    alpha,
                },
                Paint {
                    rect: slot(2),
                    color: row_color("c"),
                    alpha,
                },
            ];
            assert_paints(pixels, &paints, 2, &format!("filter frame {frame}"));
        }
        assert_eq!(
            remaining, 0.0,
            "the ghosts are gone after {FRAME_COUNT} frames"
        );
        assert_settles_as(
            &mut ctx,
            &mut tree,
            &frames,
            &["b", "d"],
            "presence_list_filter",
        )
        .expect("the list settles within the frames rendered");
    }

    ctx.reset_interaction_state();

    // 4. Reordering a, b, c to c, a, b: every row glides to its new slot,
    // opaque throughout, overlapping in the new order.
    {
        let mut tree = rebuilt(
            &mut ctx,
            ChildAnimation::new(),
            &["a", "b", "c"],
            &["c", "a", "b"],
        );
        let frames = presence_frames(&mut ctx, &mut tree, "presence_reorder");

        let blue = encode(row_color("b"));
        let mut remaining = 1.0;
        for (frame, pixels) in &frames {
            let frame = *frame;
            let bottom = (105..PRESENCE_H)
                .map(|y| {
                    coverage(
                        rgb(pixels, PRESENCE_W, 120, y),
                        encode(presence_ground()),
                        blue,
                    )
                })
                .sum::<f32>()
                + 105.0;
            let left = ((slot(2)[3] - bottom) / 44.0).clamp(0.0, 1.0);
            assert!(
                left <= remaining + 0.01,
                "frame {frame}: the rows glide back"
            );
            if frame == 0 {
                assert!(
                    left > 0.25,
                    "the rows glide, not jump: {left} of the way left"
                );
            }
            remaining = left;
            let paints = [
                Paint {
                    rect: shifted(slot(0), 0.0, 88.0 * left),
                    color: row_color("c"),
                    alpha: 1.0,
                },
                Paint {
                    rect: shifted(slot(1), 0.0, -44.0 * left),
                    color: row_color("a"),
                    alpha: 1.0,
                },
                Paint {
                    rect: shifted(slot(2), 0.0, -44.0 * left),
                    color: row_color("b"),
                    alpha: 1.0,
                },
            ];
            assert_paints(pixels, &paints, 0, &format!("reorder frame {frame}"));
        }
        assert_settles_as(
            &mut ctx,
            &mut tree,
            &frames,
            &["c", "a", "b"],
            "presence_reorder",
        )
        .expect("the list settles within the frames rendered");
    }
}
