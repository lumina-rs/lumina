//! Tests for overflow:hidden + corner_radius clipping.
//!
//! Verifies that children of a container with `overflow: Hidden` and non-zero
//! `corner_radii` are clipped to the parent's rounded rectangle boundary,
//! through both the headless path (`render_view_tree`) and the live
//! path (`generate_clipped_scene_with_cache` → `render_clipped_quads`),
//! including at scale 2.0 (the Retina renderer conditions where the live
//! path once rejected every stencil-clipped pixel).
//!
//! The fixtures carry text so the glyph route through the clip groups is
//! exercised alongside the quads — quad-only fixtures let two builder
//! regressions ship while this suite stayed green.

use lumina::Radius;
use lumina::api::{AlignItems, Color, JustifyContent, Overflow, TextAlign, TextValign, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::ViewTree;

const W: u32 = 200;
const H: u32 = 100;
const BG: wgpu::Color = wgpu::Color::BLACK;

/// Build a container with overflow:hidden + corner_radius, containing a red
/// child that fills it entirely plus a text label. The child should be
/// clipped to the rounded rect; the label rides through the same clip group
/// as the quads. Its position (container-local 60,48) keeps the glyphs away
/// from every pixel the tests sample for quad colors.
fn rounded_clip_container() -> View {
    let child = View::new().with_style(|s| {
        s.width_percent(100.0)
            .height_percent(100.0)
            .background(Color::RED)
    });

    let label = View::new().text("Clip").font_size(16.0).with_style(|s| {
        s.absolute()
            .top(48.0)
            .left(60.0)
            .width(80.0)
            .height(24.0)
            .text_color(Color::WHITE)
    });

    View::new()
        .with_style(|s| {
            s.width(180.0)
                .height(80.0)
                .overflow(Overflow::Hidden)
                .corner_radius(Radius::Px(16.0))
        })
        .child(child)
        .child(label)
}

/// Counts pixels whose channels are all above 200 — white glyph ink; the
/// fixtures' quads (red/green/blue fills, gray border) never reach that.
fn white_pixel_count(pixels: &[u8]) -> usize {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] > 200)
        .count()
}

/// Wraps the test content in a full-viewport container for layout.
fn test_scene() -> View {
    View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .center()
                .background(Color::BLACK)
        })
        .child(rounded_clip_container())
}

// =============================================================================
// Scene generation: verify groups have correct alpha mask (not stencil)
// =============================================================================

#[test]
fn overflow_hidden_corner_radius_generates_alpha_mask_groups() {
    let ui = test_scene();
    let mut tree = ViewTree::new(ui).expect("tree");
    tree.compute_layout(W as f32, H as f32).unwrap();

    // Test the uncached scene generation path (same producer the headless
    // overlay/transition compositing uses for immutably-borrowed trees).
    let interaction = lumina::layout::InteractionContext::new();
    let groups_headless = tree
        .generate_clipped_scene_uncached(&interaction, 0.0)
        .quad_groups;

    let mask_groups: Vec<_> = groups_headless
        .iter()
        .filter(|g| g.alpha_mask.is_some())
        .collect();

    assert!(
        !mask_groups.is_empty(),
        "Headless path: overflow:hidden + corner_radius should produce alpha mask groups"
    );

    // The mask group should contain the child quad (red)
    let child_group = &mask_groups[0];
    assert!(
        !child_group.quads.is_empty(),
        "Alpha mask group should contain child quads"
    );
    let mask = child_group.alpha_mask.as_ref().unwrap();
    assert_eq!(
        mask.corner_radii,
        [16.0, 16.0, 16.0, 16.0],
        "Alpha mask should have 16px corner radii"
    );
    assert_eq!(
        mask.feather, 0.0,
        "Auto-promoted mask should use 0.0 feather"
    );

    // Should NOT have stencil clips (auto-promotion goes to alpha mask now)
    assert!(
        child_group.clip_shapes.is_empty(),
        "Auto-promoted overflow:hidden should not produce stencil clips"
    );

    // The mask group should also have a clip_rect (from overflow:hidden)
    assert!(
        child_group.clip_rect.is_some(),
        "overflow:hidden + corner_radius group should have BOTH clip_rect AND alpha_mask"
    );

    // Test the live generation path (generate_clipped_scene_with_cache)
    let cached_keys = std::collections::HashSet::new();
    let scene = tree.generate_clipped_scene_with_cache(&interaction, 0.0, &cached_keys);

    let mask_groups_live: Vec<_> = scene
        .quad_groups
        .iter()
        .filter(|g| g.alpha_mask.is_some())
        .collect();

    assert!(
        !mask_groups_live.is_empty(),
        "Live path: overflow:hidden + corner_radius should produce alpha mask groups"
    );

    // Compare: both paths should produce equivalent mask groups
    assert_eq!(
        mask_groups.len(),
        mask_groups_live.len(),
        "Both paths should produce the same number of alpha mask groups"
    );

    let headless_group = &mask_groups[0];
    let live_group = &mask_groups_live[0];

    assert_eq!(
        headless_group.clip_rect, live_group.clip_rect,
        "clip_rect should match between paths"
    );

    let headless_mask = headless_group.alpha_mask.as_ref().unwrap();
    let live_mask = live_group.alpha_mask.as_ref().unwrap();

    assert_eq!(
        headless_mask.bounds, live_mask.bounds,
        "alpha_mask bounds should match"
    );
    assert_eq!(
        headless_mask.corner_radii, live_mask.corner_radii,
        "alpha_mask corner_radii should match"
    );
    assert_eq!(
        headless_group.quads.len(),
        live_group.quads.len(),
        "quad count should match between paths"
    );
}

// =============================================================================
// Live path at scale 2.0 — reproduces Retina renderer conditions (shared 400×200)
// =============================================================================

/// Mimics the lumina-ui number input structure:
/// Container (overflow:hidden, corner_radius, border, background)
///   ├── Left button (green background)
///   ├── Value area (flex-grow, transparent bg)
///   └── Right button (blue background)
fn number_input_like() -> View {
    let left_btn = View::new().with_style(|s| {
        s.width(40.0)
            .height_percent(100.0)
            .background(Color::GREEN)
            .justify(JustifyContent::Center)
            .align(AlignItems::Center)
    });

    // The value text rides through the same clip group as the button quads.
    // White on the dark value background; the color-sample assertions only
    // check floors ("not pure black") there, so glyphs can't disturb them.
    let value_area = View::new()
        .text("42")
        .font_size(18.0)
        .text_align(TextAlign::Center)
        .text_valign(TextValign::Center)
        .with_style(|s| {
            s.flex_grow(1.0)
                .height_percent(100.0)
                .background(Color::srgb(0.15, 0.15, 0.2))
                .text_color(Color::WHITE)
        });

    let right_btn = View::new().with_style(|s| {
        s.width(40.0)
            .height_percent(100.0)
            .background(Color::BLUE)
            .justify(JustifyContent::Center)
            .align(AlignItems::Center)
    });

    View::new()
        .with_style(|s| {
            s.width(180.0)
                .height(40.0)
                .row()
                .align(AlignItems::Center)
                .overflow(Overflow::Hidden)
                .background(Color::srgb(0.1, 0.1, 0.15))
                .border(1.0, Color::srgb(0.3, 0.3, 0.35))
                .corner_radius(Radius::Px(8.0))
        })
        .children(vec![left_btn, value_area, right_btn])
}

#[test]
#[ignore = "requires GPU backend"]
fn overflow_hidden_corner_radius_live_at_scale_2() {
    // Physical size is 2x logical to simulate Retina (400 × 200).
    let phys_w = W * 2;
    let phys_h = H * 2;

    let config = HeadlessConfig::new(phys_w, phys_h)
        .with_text()
        .bundled_fonts_only();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");
    ctx.compositor_mut().set_scale_factor(2.0);

    // 1. Rounded clip container with text label at scale 2.0.
    {
        let ui = test_scene();
        let mut tree = ViewTree::new(ui).expect("tree");
        tree.compute_layout(W as f32, H as f32).unwrap();

        let interaction = lumina::layout::InteractionContext::new();
        let cached_keys = std::collections::HashSet::new();
        let scene = tree.generate_clipped_scene_with_cache(&interaction, 0.0, &cached_keys);

        assert!(
            !scene.text.is_empty(),
            "fixture must produce text through scene generation"
        );
        ctx.compositor_mut()
            .queue_positioned_text(scene.text.to_vec());

        let device = ctx.device().clone();
        let queue = ctx.queue().clone();
        let target_view = ctx.render_target().view.clone();

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Scale 2x test"),
        });

        ctx.compositor_mut()
            .render_clipped_quads(
                &mut encoder,
                &target_view,
                &scene.quad_groups,
                Some(Color::BLACK),
                0.0,
                None,
                0,
                &scene.scroll_containers,
                &[],
                false,
                None,
            )
            .expect("render_clipped_quads at scale 2.0");

        queue.submit(std::iter::once(encoder.finish()));
        let pixels = ctx.read_pixels().expect("read_pixels");
        lumina::testing::capture(
            "overflow_clip_corner_radius/clips_child_2x",
            &pixels,
            phys_w,
            phys_h,
        )
        .expect("capture");

        let pixel_at = |x: u32, y: u32| -> (u8, u8, u8, u8) {
            let idx = ((y * phys_w + x) * 4) as usize;
            (
                pixels[idx],
                pixels[idx + 1],
                pixels[idx + 2],
                pixels[idx + 3],
            )
        };

        let (r, g, b, _) = pixel_at(phys_w / 2, phys_h / 2);
        assert!(
            r > 200 && g < 50 && b < 50,
            "Center should be red at scale 2.0, got ({r}, {g}, {b}). \
             If black, the stencil is rejecting all pixels (the live renderer bug)."
        );

        let (r, g, b, _) = pixel_at(60, 100);
        assert!(
            r > 200 && g < 50 && b < 50,
            "Interior should be red at scale 2.0, got ({r}, {g}, {b})"
        );

        let glyphs = white_pixel_count(&pixels);
        assert!(
            glyphs > 20,
            "text inside the clipped container must render at scale 2.0: {glyphs} white pixels"
        );
    }

    // 2. Number-input-like container with child buttons and value text at scale 2.0.
    {
        let w = 200u32;
        let h = 60u32;

        let ui = View::new()
            .with_style(|s| {
                s.width_percent(100.0)
                    .height_percent(100.0)
                    .center()
                    .background(Color::BLACK)
            })
            .child(number_input_like());

        let mut tree = ViewTree::new(ui).expect("tree");
        tree.compute_layout(w as f32, h as f32).unwrap();

        let interaction = lumina::layout::InteractionContext::new();
        let cached_keys = std::collections::HashSet::new();
        let scene = tree.generate_clipped_scene_with_cache(&interaction, 0.0, &cached_keys);

        assert!(
            !scene.text.is_empty(),
            "fixture must produce text through scene generation"
        );
        ctx.compositor_mut()
            .queue_positioned_text(scene.text.to_vec());

        let device = ctx.device().clone();
        let queue = ctx.queue().clone();
        let target_view = ctx.render_target().view.clone();

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Number input scale 2x"),
        });

        ctx.compositor_mut()
            .render_clipped_quads(
                &mut encoder,
                &target_view,
                &scene.quad_groups,
                Some(Color::BLACK),
                0.0,
                None,
                0,
                &scene.scroll_containers,
                &[],
                false,
                None,
            )
            .expect("render_clipped_quads");

        queue.submit(std::iter::once(encoder.finish()));
        let pixels = ctx.read_pixels().expect("read_pixels");
        let crop_h = h * 2;
        lumina::testing::capture(
            "overflow_clip_corner_radius/number_input_2x",
            &pixels[..(phys_w * crop_h * 4) as usize],
            phys_w,
            crop_h,
        )
        .expect("capture");

        let pixel_at = |x: u32, y: u32| -> (u8, u8, u8, u8) {
            let idx = ((y * phys_w + x) * 4) as usize;
            (
                pixels[idx],
                pixels[idx + 1],
                pixels[idx + 2],
                pixels[idx + 3],
            )
        };

        // At 2x scale, logical (25, 30) → physical (50, 60)
        let (r, g, b, _) = pixel_at(50, 60);
        assert!(
            g > 100,
            "Left button should be green at scale 2.0, got ({r}, {g}, {b}). \
             If black, the stencil is rejecting all pixels."
        );

        // At 2x scale, logical (175, 30) → physical (350, 60)
        let (r, g, b, _) = pixel_at(350, 60);
        assert!(
            b > 100,
            "Right button should be blue at scale 2.0, got ({r}, {g}, {b})"
        );

        let glyphs = white_pixel_count(&pixels);
        assert!(
            glyphs > 10,
            "value text inside the clipped input must render at scale 2.0: {glyphs} white pixels"
        );
    }
}

// =============================================================================
// A rounded clip copies its content 1:1
// =============================================================================
//
// A rounded `overflow: hidden` renders its content offscreen and composites it
// through the rounded mask. The offscreen copy must not resample: away from
// the corners, the content shows exactly as a square clip shows it. One-pixel
// stripes make any resampling plain — stretched over a larger texture and
// sampled back, alternate pixels blend toward grey.

const PANEL: [f32; 4] = [40.0, 20.0, 120.0, 100.0];
const PANEL_RADIUS: f32 = 16.0;
const STRIPED_W: u32 = 200;
const STRIPED_H: u32 = 140;

/// One-pixel white stripes on black filling a `PANEL`-sized clip: vertical
/// ones in the top half, horizontal ones in the bottom.
fn striped_panel(radius: f32) -> View {
    let [_, _, w, h] = PANEL;
    let stripe = |x: f32, y: f32, sw: f32, sh: f32| {
        View::new().with_style(move |s| {
            s.absolute()
                .left(x)
                .top(y)
                .width(sw)
                .height(sh)
                .background(Color::WHITE)
        })
    };
    let mut panel = View::new().with_style(move |s| {
        s.width(w)
            .height(h)
            .background(Color::BLACK)
            .corner_radius(Radius::Px(radius))
            .overflow(Overflow::Hidden)
    });
    for column in (0..w as u32).step_by(2) {
        panel = panel.child(stripe(column as f32, 0.0, 1.0, h / 2.0));
    }
    for row in (h as u32 / 2..h as u32).step_by(2) {
        panel = panel.child(stripe(0.0, row as f32, w, 1.0));
    }
    panel
}

/// The striped panel at `PANEL`'s origin, inside a scroll container that
/// caches its content in a layer of its own when `cached`.
fn striped_scene(radius: f32, cached: bool) -> ViewTree {
    let [x, y, w, h] = PANEL;
    let scroller = View::new().key("scroller").with_style(move |s| {
        s.absolute()
            .left(x)
            .top(y)
            .width(w)
            .height(h)
            .overflow(Overflow::Scroll)
            .cache_scroll_content(cached)
    });
    let root = View::new()
        .with_style(|s| s.width_percent(100.0).height_percent(100.0))
        .child(scroller.child(striped_panel(radius)));
    let mut tree = ViewTree::new(root).expect("striped tree");
    tree.compute_layout(STRIPED_W as f32, STRIPED_H as f32)
        .expect("striped layout");
    tree
}

/// Renders the striped scene on `harness` and hands it to review, named by the
/// clip's shape, whether its scroller is cached, and the scale.
fn render_striped(
    harness: &mut lumina::testing::CompositorTestHarness,
    rebuild_counter: &mut u64,
    radius: f32,
    cached: bool,
    scale: f32,
) -> Vec<u8> {
    *rebuild_counter += 1;
    let physical = |logical: u32| (logical as f32 * scale) as u32;
    let mut tree = striped_scene(radius, cached);
    let scene = tree.generate_clipped_scene_with_cache(
        &lumina::layout::InteractionContext::new(),
        1.0,
        &std::collections::HashSet::new(),
    );
    let pixels = harness
        .render_clipped_groups_cached(
            &scene.quad_groups,
            BG,
            *rebuild_counter,
            &scene.scroll_containers,
            true,
        )
        .expect("render");
    let shape = if radius > 0.0 { "rounded" } else { "square" };
    let layer = if cached { "cached" } else { "inline" };
    lumina::testing::capture(
        &format!("overflow_clip_corner_radius/striped_{shape}_{layer}_{scale}x"),
        &pixels,
        physical(STRIPED_W),
        physical(STRIPED_H),
    )
    .expect("capture");
    pixels
}

/// Asserts the rounded panel's interior — clear of the corners — matches the
/// square one's pixel for pixel.
fn assert_rounded_clip_copies_1_to_1(
    harness: &mut lumina::testing::CompositorTestHarness,
    rebuild_counter: &mut u64,
    cached: bool,
    scale: f32,
) {
    let rounded = render_striped(harness, rebuild_counter, PANEL_RADIUS, cached, scale);
    let square = render_striped(harness, rebuild_counter, 0.0, cached, scale);
    let [x, y, w, h] = PANEL.map(|v| v * scale);
    let inset = PANEL_RADIUS * scale;
    let width = (STRIPED_W as f32 * scale) as usize;
    let mut worst = (0u8, (0, 0));
    for py in (y + inset) as usize..(y + h - inset) as usize {
        for px in (x + inset) as usize..(x + w - inset) as usize {
            let i = (py * width + px) * 4;
            let diff = (0..3)
                .map(|c| rounded[i + c].abs_diff(square[i + c]))
                .max()
                .unwrap_or(0);
            if diff > worst.0 {
                worst = (diff, (px, py));
            }
        }
    }
    assert!(
        worst.0 <= 1,
        "rounded clip resamples its content (cached: {cached}, scale {scale}): \
         {} levels off the square clip at {:?}",
        worst.0,
        worst.1
    );
}

/// Inline and cached-layer rounded clips both copy their 1 px stripes 1:1
/// without resampling, at 1× and 2× scale, sharing two plain (no-text)
/// harnesses.
#[test]
#[ignore = "requires GPU backend"]
fn rounded_clips_copy_their_content_1_to_1() {
    let mut harness_1x = pollster::block_on(lumina::testing::CompositorTestHarness::new(
        STRIPED_W, STRIPED_H,
    ))
    .expect("harness 1x");
    let mut rebuild_1x = 0u64;
    assert_rounded_clip_copies_1_to_1(&mut harness_1x, &mut rebuild_1x, false, 1.0);
    assert_rounded_clip_copies_1_to_1(&mut harness_1x, &mut rebuild_1x, true, 1.0);

    let mut harness_2x = pollster::block_on(lumina::testing::CompositorTestHarness::new(
        STRIPED_W * 2,
        STRIPED_H * 2,
    ))
    .expect("harness 2x");
    harness_2x.compositor_mut().set_scale_factor(2.0);
    let mut rebuild_2x = 0u64;
    assert_rounded_clip_copies_1_to_1(&mut harness_2x, &mut rebuild_2x, false, 2.0);
    assert_rounded_clip_copies_1_to_1(&mut harness_2x, &mut rebuild_2x, true, 2.0);
}

/// Rounded clips whose origin sits above/left of the window or above a cached
/// scroller's top keep their own rounded corners, sharing one plain (no-text)
/// 200 × 100 headless context.
#[test]
#[ignore = "requires GPU backend"]
fn negative_origin_rounded_clips_keep_their_own_corners() {
    let mut ctx =
        pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H))).expect("context");

    // 1. Hanging off the window's top-left: spans (-30, -40) to (90, 80).
    {
        let card = View::new()
            .with_style(|s| {
                s.absolute()
                    .left(-30.0)
                    .top(-40.0)
                    .width(120.0)
                    .height(120.0)
                    .corner_radius(Radius::Px(20.0))
                    .overflow(Overflow::Hidden)
            })
            .child(View::new().with_style(|s| {
                s.width_percent(100.0)
                    .height_percent(100.0)
                    .background(Color::RED)
            }));
        let root = View::new()
            .with_style(|s| s.width(W as f32).height(H as f32))
            .child(card);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(W as f32, H as f32).expect("layout");
        let pixels = ctx.render_view_tree(&tree, BG).expect("render");
        lumina::testing::capture(
            "overflow_clip_corner_radius/past_the_windows_edge",
            &pixels,
            W,
            H,
        )
        .expect("capture");
        let red = |x: u32, y: u32| pixels[((y * W + x) * 4) as usize] > 200;

        assert!(
            red(1, 1),
            "the window's corner is inside the card's straight sides"
        );
        assert!(
            red(88, 1),
            "so is the window's top edge, up to the card's right side"
        );
        assert!(red(30, 70), "inside the card");
        assert!(!red(89, 79), "the bottom-right corner is rounded off");
    }

    // 2. Same card in a cached scroller, scrolled 40 px above the scroller's top.
    {
        let card = View::new()
            .with_style(|s| {
                s.width(120.0)
                    .height(120.0)
                    .flex_shrink(0.0)
                    .corner_radius(Radius::Px(20.0))
                    .overflow(Overflow::Hidden)
            })
            .child(View::new().with_style(|s| {
                s.width_percent(100.0)
                    .height_percent(100.0)
                    .background(Color::RED)
            }));
        let spacer = View::new().with_style(|s| s.width(10.0).height(400.0).flex_shrink(0.0));
        let scroller = View::new()
            .key("list")
            .with_style(|s| {
                s.width(W as f32)
                    .height(H as f32)
                    .column()
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true)
            })
            .children(vec![card, spacer]);
        let mut tree = ViewTree::new(scroller).expect("tree");
        tree.compute_layout(W as f32, H as f32).expect("layout");
        tree.set_scroll_offset_by_key("list", 0.0, -40.0);
        let pixels = ctx.render_view_tree(&tree, BG).expect("render");
        lumina::testing::capture(
            "overflow_clip_corner_radius/scrolled_past_a_cached_scrollers_top",
            &pixels,
            W,
            H,
        )
        .expect("capture");
        let red = |x: u32, y: u32| pixels[((y * W + x) * 4) as usize] > 200;

        assert!(
            red(1, 1),
            "the scroller's top crosses the card's straight sides"
        );
        assert!(red(60, 40), "inside the card");
        assert!(
            !red(119, 79),
            "the bottom-right corner, 80 px down, is rounded off"
        );
        assert!(!red(1, 79), "and so is the bottom-left");
    }
}

/// Regression test for RL-4: a `ColorSwatch`-like rounded container
/// (`overflow: Hidden` + `corner_radius`, both with and without `clip_shape`)
/// containing oversized children inside an offset cached `ScrollView`
/// (`cache_scroll_content(true)`) must clip its children strictly inside the
/// container bounds at both 1× and 2× scale.
#[test]
#[ignore = "requires GPU backend"]
fn rounded_clip_inside_offset_cached_scroll_container_clips_oversized_children() {
    use lumina::Space;
    use lumina::api::{Position, Shape};
    use lumina::backend::{BlendSpace, Renderer, RendererConfig};
    use lumina::testing::{Fuzz, compare_renders};

    #[derive(Clone, Copy)]
    enum ClipMode {
        OverflowOnly,
        ClipShape,
        ExplicitAlphaMask,
    }

    let build_tree = |mode: ClipMode,
                      cache_scroll: bool,
                      with_backdrop_sibling: bool,
                      alt_color: bool,
                      w: f32,
                      h: f32| {
        let mut cells = Vec::new();
        for r in 0..5 {
            let mut row = Vec::new();
            for c in 0..5 {
                let col = if (r + c) % 2 == 0 {
                    if alt_color { Color::GREEN } else { Color::RED }
                } else {
                    Color::BLUE
                };
                row.push(View::new().with_style(move |s| {
                    s.width(6.0).height(6.0).flex_shrink(0.0).background(col)
                }));
            }
            cells.push(
                View::new()
                    .with_style(|s| s.row().gap(Space::Px(0.0)).height(6.0))
                    .children(row),
            );
        }
        let grid = View::new()
            .with_style(|s| {
                s.position(Position::Absolute)
                    .inset(0.0, 0.0, 0.0, 0.0)
                    .column()
                    .gap(Space::Px(0.0))
            })
            .children(cells);

        let swatch = View::new()
            .key("swatch")
            .with_style(move |mut s| {
                s = s
                    .width(17.0)
                    .height(17.0)
                    .flex_shrink(0.0)
                    .position(Position::Relative)
                    .corner_radius(Radius::Px(8.5))
                    .overflow(Overflow::Hidden)
                    .border(1.0, Color::WHITE);
                match mode {
                    ClipMode::OverflowOnly => {}
                    ClipMode::ClipShape => s = s.clip_shape(Shape::RoundedRect),
                    ClipMode::ExplicitAlphaMask => s = s.alpha_mask(Shape::RoundedRect),
                }
                s
            })
            .child(grid)
            .child(View::new().with_style(|s| {
                s.position(Position::Absolute)
                    .inset(0.0, 0.0, 0.0, 0.0)
                    .background(Color::rgba(0, 255, 0, 64))
            }));

        let section = View::new()
            .with_style(|s| s.overflow(Overflow::Hidden))
            .child(swatch);

        let mut scroller = View::new()
            .key("scroll_panel")
            .with_style(move |s| {
                s.absolute()
                    .left(80.0)
                    .top(30.0)
                    .width(120.0)
                    .height(80.0)
                    .column()
                    .padding(Space::Px(10.0))
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(cache_scroll)
                    .background(Color::BLACK)
            })
            .child(section);

        if with_backdrop_sibling {
            scroller = scroller.child(View::new().with_style(|s| {
                s.margin_top(20.0)
                    .width(40.0)
                    .height(20.0)
                    .flex_shrink(0.0)
                    .backdrop(8.0)
                    .background(Color::rgba(255, 255, 255, 30))
            }));
        }
        scroller = scroller
            .child(View::new().with_style(|s| s.width(20.0).height(200.0).flex_shrink(0.0)));

        View::new()
            .with_style(move |s| s.width(w).height(h).background(Color::BLACK))
            .child(scroller)
    };

    for scale in [1.0f32, 2.0] {
        let w = 240u32;
        let h = 140u32;
        let pw = (w as f32 * scale) as u32;
        let ph = (h as f32 * scale) as u32;
        let config = RendererConfig::default().with_blend_space(BlendSpace::Srgb);
        let mut renderer =
            pollster::block_on(Renderer::new_headless(pw, ph, scale, config)).expect("renderer");

        for (label, mode) in [
            ("overflow_only", ClipMode::OverflowOnly),
            ("clip_shape", ClipMode::ClipShape),
            ("alpha_mask", ClipMode::ExplicitAlphaMask),
        ] {
            for with_backdrop in [false, true] {
                let mut cached_tree = ViewTree::new(build_tree(
                    mode,
                    true,
                    with_backdrop,
                    false,
                    w as f32,
                    h as f32,
                ))
                .expect("cached tree");
                let mut uncached_tree = ViewTree::new(build_tree(
                    mode,
                    false,
                    with_backdrop,
                    false,
                    w as f32,
                    h as f32,
                ))
                .expect("uncached tree");

                for frame_idx in 1..=4 {
                    if frame_idx == 2 {
                        // Identical rebuild -> cache hit
                        cached_tree
                            .set_root(build_tree(
                                mode,
                                true,
                                with_backdrop,
                                false,
                                w as f32,
                                h as f32,
                            ))
                            .expect("set_root");
                        uncached_tree
                            .set_root(build_tree(
                                mode,
                                false,
                                with_backdrop,
                                false,
                                w as f32,
                                h as f32,
                            ))
                            .expect("set_root");
                    } else if frame_idx == 3 {
                        // Mutate swatch -> in-place RTT partial damage (layer_scissor)
                        cached_tree
                            .set_root(build_tree(
                                mode,
                                true,
                                with_backdrop,
                                true,
                                w as f32,
                                h as f32,
                            ))
                            .expect("set_root");
                        uncached_tree
                            .set_root(build_tree(
                                mode,
                                false,
                                with_backdrop,
                                true,
                                w as f32,
                                h as f32,
                            ))
                            .expect("set_root");
                    } else if frame_idx == 4 {
                        // Scroll by 4px to exercise scroll RTT blit offset
                        cached_tree.set_scroll_offset_by_key("scroll_panel", 0.0, -4.0);
                        uncached_tree.set_scroll_offset_by_key("scroll_panel", 0.0, -4.0);
                    }

                    renderer.request_screenshot();
                    renderer
                        .frame(wgpu::Color::BLACK, frame_idx as f64 * 0.016)
                        .expect("frame")
                        .animated_view_tree(&mut cached_tree)
                        .present()
                        .expect("present");
                    let cached_px = renderer
                        .take_screenshot()
                        .expect("screenshot ok")
                        .expect("screenshot present")
                        .rgba;

                    renderer.request_screenshot();
                    renderer
                        .frame(wgpu::Color::BLACK, frame_idx as f64 * 0.016)
                        .expect("frame")
                        .animated_view_tree(&mut uncached_tree)
                        .present()
                        .expect("present");
                    let uncached_px = renderer
                        .take_screenshot()
                        .expect("screenshot ok")
                        .expect("screenshot present")
                        .rgba;

                    let tag = format!(
                        "overflow_clip_corner_radius/scroll_swatch_{label}_bd{with_backdrop}_{scale}x_f{frame_idx}"
                    );
                    lumina::testing::capture(&tag, &cached_px, pw, ph).expect("capture");

                    compare_renders(
                        &tag,
                        &uncached_px,
                        &cached_px,
                        pw,
                        ph,
                        Fuzz {
                            max_difference: 2,
                            max_pixels: 80,
                        },
                    )
                    .unwrap_or_else(|e| panic!("{e}"));

                    let dy = if frame_idx == 4 { -4 } else { 0 };
                    let sw_y0 = 40 + dy;
                    let sw_y1 = 57 + dy;
                    for ly in 40..72 {
                        for lx in 90..122 {
                            let in_swatch =
                                (90..108).contains(&lx) && (sw_y0..=sw_y1).contains(&ly);
                            if !in_swatch {
                                let ax = ((lx as f32 + 0.5) * scale) as u32;
                                let ay = ((ly as f32 + 0.5) * scale) as u32;
                                let idx = ((ay * pw + ax) * 4) as usize;
                                let (r, g, b) =
                                    (cached_px[idx], cached_px[idx + 1], cached_px[idx + 2]);
                                assert!(
                                    r < 10 && g < 10 && b < 10,
                                    "{tag}: checkerboard spilled outside swatch at logical ({lx}, {ly}): rgb=({r},{g},{b})"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
