//! Content sized by the scene draws on a device whose textures are smaller
//! than the scene asks for: a Raspberry Pi's 4096 texels, a browser's 8192.
//!
//! Each scene renders on a device capped at [`SIDE`] texels a side and on the
//! adapter's own limits, and the two frames must match pixel for pixel: what
//! a fit leaves out of a texture is what no frame shows. wgpu enforces the cap,
//! so a texture sized past it fails the test before any pixel is compared.

use lumina::api::{Color, Overflow, View};
use lumina::layout::{
    InteractionContext, NavDirection, RenderTransform, ScreenTransition, ScreenTransitionStyle,
    ViewTree,
};
use lumina::testing::CompositorTestHarness;
use lumina::{Degraded, HeadlessConfig, HeadlessContext, Radius, Space, Transition};

const W: u32 = 400;
const H: u32 = 300;
/// The capped device's texture side: past the window, short of three screens
/// of a full-height scroll cache.
const SIDE: u32 = 512;
const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.1,
    g: 0.1,
    b: 0.1,
    a: 1.0,
};

fn config(side: Option<u32>) -> HeadlessConfig {
    let config = HeadlessConfig::new(W, H).with_text();
    match side {
        Some(side) => config.max_texture_side(side),
        None => config,
    }
}

fn harness(side: Option<u32>) -> CompositorTestHarness {
    pollster::block_on(CompositorTestHarness::with_config_and_text(config(side))).expect("harness")
}

/// Rows of labelled stripes, 25 px each, in a cached scroller `height` tall.
fn list(rows: usize, height: f32) -> View {
    let palette = [
        Color::srgb(0.9, 0.2, 0.2),
        Color::srgb(0.2, 0.8, 0.3),
        Color::srgb(0.2, 0.4, 0.9),
        Color::srgb(0.9, 0.8, 0.1),
    ];
    let rows = (0..rows).map(|i| {
        View::new()
            .text(format!("Row {i}"))
            .font_size(14.0)
            .with_style(|s| {
                s.width_percent(100.0)
                    .height(25.0)
                    .background(palette[i % palette.len()])
                    .text_color(Color::WHITE)
            })
    });
    View::new()
        .key("list")
        .with_style(|s| {
            s.width(W as f32)
                .height(height)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true)
        })
        .children(rows.collect::<Vec<_>>())
}

fn laid_out(root: View) -> ViewTree {
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    tree
}

/// Draws `tree` on the clipped path, serving cached containers from their
/// textures where the cache allows; returns the pixels and the containers
/// served.
fn draw(
    harness: &mut CompositorTestHarness,
    tree: &mut ViewTree,
) -> (Vec<u8>, std::collections::HashSet<String>) {
    let served = harness
        .compositor()
        .valid_content_layer_keys_for_frame(tree, 1.0, 1);
    let scene = tree.generate_clipped_scene_with_cache(&InteractionContext::new(), 1.0, &served);
    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    let pixels = harness
        .render_clipped_groups_cached(&scene.quad_groups, CLEAR, 1, &scene.scroll_containers, true)
        .expect("the frame draws");
    (pixels, served)
}

/// Pixels whose channels differ between two frames.
fn differing(a: &[u8], b: &[u8]) -> usize {
    assert_eq!(a.len(), b.len());
    let (a, b) = (a.as_chunks::<4>().0, b.as_chunks::<4>().0);
    a.iter().zip(b).filter(|(a, b)| a != b).count()
}

/// A window-high list scrolled to its middle wants a screen of cache above
/// and below: 900 texels, past the device's 512. The overscan shrinks to fit,
/// the frame matches, and a scroll within what the texture still covers is
/// served from it.
#[test]
#[ignore = "requires GPU backend"]
fn a_scroll_cache_past_the_device_side_draws_and_serves_scrolling() {
    let (mut capped, mut full) = (harness(Some(SIDE)), harness(None));
    let mut on_capped = laid_out(list(120, H as f32));
    let mut on_full = laid_out(list(120, H as f32));
    for tree in [&mut on_capped, &mut on_full] {
        tree.set_scroll_offset_by_key("list", 0.0, -1000.0);
    }
    let (capped_frame, _) = draw(&mut capped, &mut on_capped);
    let (full_frame, _) = draw(&mut full, &mut on_full);
    assert!(!full_frame.is_empty());
    assert_eq!(differing(&capped_frame, &full_frame), 0, "the first frame");

    for tree in [&mut on_capped, &mut on_full] {
        tree.set_scroll_offset_by_key("list", 0.0, -1080.0);
    }
    let (capped_frame, served) = draw(&mut capped, &mut on_capped);
    assert!(
        served.contains("list"),
        "80 px of scroll is within the fitted cache's reach"
    );
    let (full_frame, _) = draw(&mut full, &mut on_full);
    assert_eq!(
        differing(&capped_frame, &full_frame),
        0,
        "the scrolled frame"
    );
}

/// A cached list 700 px tall, inside a window-high scroller of its own: its
/// viewport alone is past the device's side. It renders what shows, the part
/// the outer scroller lets through, and renders it afresh each frame.
#[test]
#[ignore = "requires GPU backend"]
fn a_scroller_longer_than_the_device_side_draws_what_shows() {
    let tree = || {
        laid_out(
            View::new()
                .key("outer")
                .with_style(|s| {
                    s.width(W as f32)
                        .height(H as f32)
                        .overflow(Overflow::Scroll)
                })
                .child(list(120, 700.0)),
        )
    };
    let (mut capped, mut full) = (harness(Some(SIDE)), harness(None));
    let (mut on_capped, mut on_full) = (tree(), tree());
    for frame in 1..=2 {
        let (capped_frame, served) = draw(&mut capped, &mut on_capped);
        let (full_frame, _) = draw(&mut full, &mut on_full);
        assert_eq!(differing(&capped_frame, &full_frame), 0, "frame {frame}");
        assert!(
            !served.contains("list"),
            "frame {frame}: a texture cut to what shows serves no later frame"
        );
    }
}

/// A screen 700 px tall sliding out: what shows of it renders, and lands on
/// the window pixels the whole screen's texture would.
#[test]
#[ignore = "requires GPU backend"]
fn a_transition_screen_past_the_device_side_draws_what_shows() {
    let screen = |color: Color| {
        laid_out(
            View::new()
                .with_style(|s| s.width(W as f32).height(700.0).column())
                .children(
                    (0..28)
                        .map(|i| {
                            View::new()
                                .text(format!("Line {i}"))
                                .font_size(14.0)
                                .with_style(|s| {
                                    s.width_percent(100.0)
                                        .height(25.0)
                                        .background(if i % 2 == 0 { color } else { Color::WHITE })
                                        .text_color(Color::BLACK)
                                })
                        })
                        .collect::<Vec<_>>(),
                ),
        )
    };
    let frame = |side: Option<u32>, progress: f32| -> Vec<u8> {
        let mut ctx = pollster::block_on(HeadlessContext::new(config(side))).expect("context");
        let mut main = laid_out(View::new().with_style(|s| s.width(W as f32).height(H as f32)));
        let mut transition = ScreenTransition::new(
            screen(Color::srgb(0.9, 0.3, 0.2)),
            screen(Color::srgb(0.2, 0.5, 0.9)),
            ScreenTransitionStyle::slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );
        transition.progress = progress;
        main.begin_screen_transition(transition);
        ctx.render_view_tree(&main, CLEAR).expect("the frame draws")
    };
    for progress in [0.0, 0.37, 0.5] {
        assert_eq!(
            differing(&frame(Some(SIDE), progress), &frame(None, progress)),
            0,
            "progress {progress}"
        );
    }
}

fn context(side: Option<u32>) -> HeadlessContext {
    pollster::block_on(HeadlessContext::new(config(side))).expect("context")
}

/// A rounded, clipping card `height` tall: red, with white bands every 100 px
/// so a misplaced texel shows.
fn rounded_card(height: f32) -> View {
    let bands = (0..(height / 100.0) as usize).map(|i| {
        View::new().with_style(move |s| {
            s.absolute()
                .left(0.0)
                .top(i as f32 * 100.0)
                .width_percent(100.0)
                .height(10.0)
                .background(Color::WHITE)
        })
    });
    View::new()
        .with_style(move |s| {
            s.width(360.0)
                .height(height)
                .flex_shrink(0.0)
                .corner_radius(Radius::Px(24.0))
                .overflow(Overflow::Hidden)
                .background(Color::RED)
        })
        .children(bands.collect::<Vec<_>>())
}

/// A 2000 px rounded card in a scroller scrolled to its middle: its mask box
/// is four times the device's side. It renders what shows, on the main
/// target and inside a cached scroller's texture alike.
#[test]
#[ignore = "requires GPU backend"]
fn a_rounded_clip_longer_than_the_device_side_draws_what_shows() {
    for cached in [false, true] {
        let mut tree = laid_out(
            View::new()
                .key("list")
                .with_style(move |s| {
                    s.width(W as f32)
                        .height(H as f32)
                        .column()
                        .overflow(Overflow::Scroll)
                        .cache_scroll_content(cached)
                })
                .child(rounded_card(2000.0)),
        );
        tree.set_scroll_offset_by_key("list", 0.0, -850.0);
        let draw = |side| {
            context(side)
                .render_view_tree(&tree, CLEAR)
                .expect("the frame draws")
        };
        assert_eq!(
            differing(&draw(Some(SIDE)), &draw(None)),
            0,
            "cached scroller: {cached}"
        );
    }
}

/// A transformed tree wider than the device's side cannot be one image, so
/// it draws primitive by primitive, as a tree past the frame's image budget
/// does.
#[test]
#[ignore = "requires GPU backend"]
fn a_transformed_tree_wider_than_the_device_draws_primitive_by_primitive() {
    let tree = || {
        let mut tree = laid_out(
            View::new().with_style(|s| s.width(600.0).height(100.0).background(Color::RED)),
        );
        tree.set_transform(RenderTransform::with_offset(10.0, 20.0).force_rtt(true));
        tree
    };
    for (side, degraded) in [(Some(SIDE), 1), (None, 0)] {
        let mut ctx = context(side);
        let pixels = ctx
            .frame(CLEAR)
            .view_tree(&tree())
            .render()
            .expect("the frame draws");
        assert_eq!(
            ctx.last_fidelity_report()
                .degraded(Degraded::TransformedTree),
            degraded,
            "device side {side:?}"
        );
        let at = ((70 * W + 200) * 4) as usize;
        assert!(pixels[at] > 240 && pixels[at + 1] < 16, "the tree draws");
    }
}

/// A hero morphing from 600 to 800 px tall, its corner fixed at the window's:
/// its isolation layer is past the device's side mid-flight, renders what
/// shows, and composites through its whole rounded rect.
#[test]
#[ignore = "requires GPU backend"]
fn a_morph_taller_than_the_device_draws_what_shows() {
    let route = |height: f32| {
        View::new()
            .with_style(|s| s.width(W as f32).height(H as f32))
            .child(rounded_card(height).transition_id("hero"))
    };
    let mut tree = laid_out(route(600.0));
    let _ = tree.generate_clipped_scene_with_cache(
        &InteractionContext::new(),
        1.0,
        &std::collections::HashSet::new(),
    );
    tree.begin_shared_transition(Transition::SNAPPY);
    tree.set_root(route(800.0)).expect("rebuild");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    let _ = tree.generate_clipped_scene_with_cache(
        &InteractionContext::new(),
        1.0,
        &std::collections::HashSet::new(),
    );
    for _ in 0..240 {
        if tree.shared_transition().expect("morphing").progress >= 0.5 {
            break;
        }
        tree.update_shared_transition(1.0 / 120.0);
    }
    let draw = |side| {
        context(side)
            .render_view_tree(&tree, CLEAR)
            .expect("the frame draws")
    };
    assert_eq!(differing(&draw(Some(SIDE)), &draw(None)), 0);
}

/// `width` × `height` of opaque blue, encoded as a PNG.
fn png(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba([40, 90, 220, 255]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("encodes");
    bytes.into_inner()
}

/// An image view 1000 px wide filled from a 2000 px source: its box needs
/// more than the device's 512, so the decode stops at 512, the view draws,
/// and the frame reports the image as approximated.
#[test]
#[ignore = "requires GPU backend"]
fn an_image_view_past_the_device_side_draws_at_the_devices_side() {
    let mut ctx = context(Some(SIDE));
    let mut tree = laid_out(
        View::new()
            .with_style(|s| s.width(W as f32).height(H as f32))
            .child(
                View::new()
                    .raster_image(png(2000, 100))
                    .image_fit(lumina::api::ImageFit::Fill)
                    .with_style(|s| s.width(1000.0).height(100.0).flex_shrink(0.0)),
            ),
    );
    ctx.resolve_images(&mut tree, 1.0);
    let pixels = ctx.render_view_tree(&tree, CLEAR).expect("the frame draws");
    assert!(
        ctx.last_fidelity_report().degraded(Degraded::Image) > 0,
        "{}",
        ctx.last_fidelity_report()
    );
    let at = ((50 * W + 200) * 4) as usize;
    assert!(pixels[at + 2] > 200 && pixels[at] < 80, "the image draws");
}

/// The limit a refused texture would pass.
fn refused<T>(result: Result<T, lumina::TextureError>) -> lumina::DeviceLimit {
    match result {
        Err(lumina::TextureError::TooLarge(over)) => over.limit,
        Err(other) => panic!("refused for the wrong reason: {other}"),
        Ok(_) => panic!("a size past the device was accepted"),
    }
}

/// What a caller loads from an encoded image fits the device, shrunk to its
/// side with its shape kept; what a caller sizes itself is refused past it,
/// before any pixel is built.
#[test]
#[ignore = "requires GPU backend"]
fn textures_past_the_device_side_shrink_or_are_refused() {
    use lumina::{
        DeviceLimit, StreamingTexture, TextureArray, TextureError, TextureManager,
        TextureStagingBuffer,
    };
    let ctx = context(Some(SIDE));
    let (device, queue) = (ctx.device(), ctx.queue());
    let layout = ctx.texture_bind_group_layout().expect("layout");
    let mut textures = TextureManager::new(device);

    let decoded = textures
        .load_png(device, queue, layout, &png(600, 300), None)
        .expect("a decoded image shrinks to fit");
    assert_eq!(textures.dimensions(decoded), Some((512, 256)));

    let pixels = vec![0u8; 600 * 10 * 4];
    assert_eq!(
        refused(textures.load_rgba(device, queue, layout, 600, 10, &pixels, None)),
        DeviceLimit::TextureSide
    );
    let generated = std::cell::Cell::new(0u32);
    let procedural = textures.create_procedural(
        device,
        queue,
        layout,
        600,
        10,
        |_, _| {
            generated.set(generated.get() + 1);
            [0; 4]
        },
        None,
    );
    assert_eq!(refused(procedural), DeviceLimit::TextureSide);
    assert_eq!(generated.get(), 0, "refused before a pixel was built");
    assert_eq!(
        refused(StreamingTexture::new(device, layout, 600, 10, None)),
        DeviceLimit::TextureSide
    );
    let layers = device.limits().max_texture_array_layers + 1;
    assert_eq!(
        refused(TextureArray::new(device, layout, 16, 16, layers, None)),
        DeviceLimit::TextureLayers
    );
    assert_eq!(
        refused(TextureStagingBuffer::new(device, 16384, 16384, None)),
        DeviceLimit::BufferSize
    );

    assert!(matches!(
        textures.load_rgba(device, queue, layout, 4, 4, &[0; 12], None),
        Err(TextureError::SizeMismatch {
            expected: 64,
            actual: 12
        })
    ));
}

/// A frame the device cannot hold is refused before anything is built: a
/// headless context sized past the device, a compositor resized past it, and
/// an overlay a host sizes past it. The compositor and the overlay keep their
/// size, and the compositor still draws its frame.
#[test]
#[ignore = "requires GPU backend"]
fn frames_past_the_device_side_are_refused() {
    use lumina::compositor::OverlayCompositor;
    use lumina::{DeviceLimit, HeadlessError, OverlayConfig};
    let past = |over: lumina::OverDeviceLimit| {
        assert_eq!(over.limit, DeviceLimit::TextureSide);
        assert_eq!((over.requested, over.allowed), (513, 512));
    };

    match pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(SIDE + 1, H).max_texture_side(SIDE),
    )) {
        Err(HeadlessError::OverDeviceLimit(over)) => past(over),
        Err(other) => panic!("refused for the wrong reason: {other}"),
        Ok(_) => panic!("a context past the device was made"),
    }

    let mut capped = harness(Some(SIDE));
    let mut tree = laid_out(list(10, H as f32));
    let (before, _) = draw(&mut capped, &mut tree);
    past(capped.resize(W, SIDE + 1).expect_err("past the device"));
    assert_eq!(capped.compositor().physical_size(), (W, H));
    let (after, _) = draw(&mut capped, &mut tree);
    assert_eq!(differing(&before, &after), 0, "the frame after the refusal");

    let ctx = context(Some(SIDE));
    let mut overlay = OverlayCompositor::new(
        ctx.device_arc(),
        ctx.queue_arc(),
        W,
        H,
        OverlayConfig::default(),
    )
    .expect("an overlay within the device");
    past(overlay.resize(SIDE + 1, H).expect_err("past the device"));
    assert_eq!(overlay.size(), (W, H));
    assert_eq!(overlay.texture().width(), W);
    assert!(
        OverlayCompositor::new(
            ctx.device_arc(),
            ctx.queue_arc(),
            SIDE + 1,
            H,
            OverlayConfig::default()
        )
        .is_err()
    );
}

/// A checkerboard of 50 × 30 px blocks filling the window: every edge on an
/// even pixel, so halving the resolution keeps each block whole.
fn blocks() -> View {
    let palette = [
        Color::srgb(0.9, 0.2, 0.2),
        Color::srgb(0.2, 0.8, 0.3),
        Color::srgb(0.2, 0.4, 0.9),
    ];
    let rows = (0..10).map(|row| {
        let cells = (0..8).map(move |column| {
            View::new().with_style(move |s| {
                s.width(50.0)
                    .height(30.0)
                    .background(palette[(row + column) % palette.len()])
            })
        });
        View::new()
            .with_style(|s| s.width(W as f32).height(30.0).row().gap(Space::Px(0.0)))
            .children(cells.collect::<Vec<_>>())
    });
    View::new()
        .with_style(|s| {
            s.width(W as f32)
                .height(H as f32)
                .column()
                .gap(Space::Px(0.0))
        })
        .children(rows.collect::<Vec<_>>())
}

/// A window past the device renders the way `Renderer` fits it: a frame of
/// fewer pixels, the compositor's scale cut by the same factor, the layout
/// untouched. It is the same picture at a lower resolution: each pixel of
/// the fitted frame is the colour of the 2 × 2 block of the full one it
/// covers. Where four blocks meet, each frame estimates the corner's coverage
/// on its own pixels, a few levels apart; a block drawn a pixel off would
/// differ by the distance between two palette colours.
#[test]
#[ignore = "requires GPU backend"]
fn a_fitted_frame_is_the_same_picture_at_fewer_pixels() {
    const CORNER_COVERAGE_LEVELS: u8 = 8;
    let tree = laid_out(blocks());
    let mut full = context(None);
    let full_frame = full
        .frame(CLEAR)
        .view_tree(&tree)
        .render()
        .expect("the full frame draws");

    let fit = 0.5;
    let (fw, fh) = (W / 2, H / 2);
    let mut fitted = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(fw, fh)))
        .expect("fitted context");
    fitted.compositor_mut().set_scale_factor(fit);
    assert_eq!(fitted.compositor().logical_size(), (W as f32, H as f32));
    let fitted_frame = fitted
        .frame(CLEAR)
        .view_tree(&tree)
        .render()
        .expect("the fitted frame draws");

    let texel = |frame: &[u8], width: u32, x: u32, y: u32| {
        let at = ((y * width + x) * 4) as usize;
        [frame[at], frame[at + 1], frame[at + 2], frame[at + 3]]
    };
    let apart = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max();
    let worst = (0..fh)
        .flat_map(|y| (0..fw).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let fitted = texel(&fitted_frame, fw, x, y);
            (0..4).map(move |i| (x, y, i, fitted))
        })
        .filter_map(|(x, y, i, fitted)| {
            apart(fitted, texel(&full_frame, W, 2 * x + i % 2, 2 * y + i / 2))
        })
        .max();
    assert!(
        worst.is_some_and(|worst| worst <= CORNER_COVERAGE_LEVELS),
        "the fitted frame is {worst:?} levels from the full one"
    );
}

/// More instances than one buffer holds: a device whose buffers stop at
/// 64 KiB holds 963 quads and 341 styled glyphs a buffer. A grid of 3000 quads
/// under 64 rows of text draws through several buffers each, and matches the
/// frame of a device that holds them all in one.
#[test]
#[ignore = "requires GPU backend"]
fn a_scene_past_one_instance_buffer_draws_whole() {
    use lumina::api::Quad;
    let palette = [
        Color::srgb(0.9, 0.2, 0.2),
        Color::srgb(0.2, 0.8, 0.3),
        Color::srgb(0.2, 0.4, 0.9),
        Color::srgb(0.9, 0.8, 0.1),
    ];
    let quads: Vec<Quad> = (0..60)
        .flat_map(|row| (0..50).map(move |column| (row, column)))
        .map(|(row, column)| {
            Quad::new()
                .at(column as f32 * 8.0, row as f32 * 5.0)
                .size(7.0, 4.0)
                .color(palette[(row + column) % palette.len()])
        })
        .collect();
    assert_eq!(quads.len(), 3000);
    let text = laid_out(list(64, H as f32));

    let render = |config: HeadlessConfig| {
        let mut ctx =
            pollster::block_on(HeadlessContext::new(config.with_text())).expect("context");
        ctx.frame(CLEAR)
            .quads(&quads)
            .view_tree(&text)
            .render()
            .expect("the frame draws")
    };
    let chunked = render(HeadlessConfig::new(W, H).max_buffer_size(64 * 1024));
    let whole = render(HeadlessConfig::new(W, H));
    assert_eq!(differing(&chunked, &whole), 0);
}

/// Tables past what the device binds: on 64 KiB buffers the style table holds
/// 409 appearances, the polygon record table 1364 shapes, the polygon vertex
/// table 4096 vertices, the material table 99 materials beside their default
/// rows, and the stop table 2048 stops. Quads past them are not drawn and the
/// frame reports each; the quads with rows draw where they are, and so does
/// everything after the dropped.
#[test]
#[ignore = "requires GPU backend"]
fn quads_past_a_full_table_are_dropped_and_reported() {
    use lumina::api::{Quad, Style};
    use lumina::{Dropped, Gradient, Shape};
    let context = || {
        pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(W, H).max_buffer_size(64 * 1024),
        ))
        .expect("context")
    };
    let at = |pixels: &[u8], x: u32, y: u32| {
        let i = ((y * W + x) * 4) as usize;
        [pixels[i], pixels[i + 1], pixels[i + 2]]
    };

    // 600 cells of 8 × 6 px, each its own colour: 64 KiB / 160 B = 409
    // appearances fit. A quad after them in cell 0's red finds its row in the
    // full table.
    let expected_dropped =
        600 - (64 * 1024) / std::mem::size_of::<lumina::backend::buffers::InstanceStyle>();
    let cells: Vec<Quad> = (0..600u32)
        .map(|i| {
            Quad::new()
                .at((i % 50 * 8) as f32, (i / 50 * 6) as f32)
                .size(8.0, 6.0)
                .color(Color::srgb(
                    1.0,
                    (i % 256) as f32 / 255.0,
                    (i / 256) as f32 / 4.0,
                ))
        })
        .chain(std::iter::once(
            Quad::new()
                .at(0.0, 200.0)
                .size(40.0, 40.0)
                .color(Color::srgb(1.0, 0.0, 0.0)),
        ))
        .collect();
    let mut ctx = context();
    ctx.allow_dropped(Dropped::TableFull, "the test fills the style table");
    let pixels = ctx
        .frame(CLEAR)
        .quads(&cells)
        .render()
        .expect("the frame draws");
    assert_eq!(
        ctx.last_fidelity_report().dropped(Dropped::TableFull),
        expected_dropped as u32
    );
    let clear = at(&pixels, W - 1, H - 1);
    assert_eq!(at(&pixels, 4, 3), [255, 0, 0], "the first cell draws");
    assert_eq!(at(&pixels, 396, 69), clear, "the 600th has no row");
    assert_eq!(
        at(&pixels, 20, 220),
        [255, 0, 0],
        "the quad after them draws"
    );

    // Polygon record table ceiling: a 64 KiB buffer holds 65536 / 48 = 1365
    // rows (default + 1364 distinct). Because `InstanceStyle` (160 B, 409 rows
    // in 64 KiB) is wider than `PolygonRecord` (48 B), fill the record table
    // with pinned arcs so a frame of 14 new arcs overflows the polygon table
    // itself while a pinned arc beside them still draws.
    let mut ctx = context();
    let polygon_rows = (64 * 1024) / 48;
    let first_pinned = Shape::arc(0.0, 0.5, 0.5, 1.0);
    {
        let polygons = ctx.compositor_mut().polygons_mut().expect("polygon table");
        for i in 0..(polygon_rows - 1) {
            let sweep = 0.5 + i as f32 * 0.004;
            let id = polygons.add_shape(&Shape::arc(0.0, sweep, 0.5, 1.0));
            assert_ne!(id, 0, "pinned arc {i} should fit in the record table");
        }
    }
    let mut arcs: Vec<Quad> = (0..14u32)
        .map(|i| {
            let sweep = 0.5 + (polygon_rows + i as usize) as f32 * 0.004;
            Quad::new()
                .at((i * 20) as f32, 0.0)
                .size(20.0, 20.0)
                .with_style(
                    Style::new()
                        .shape(Shape::arc(0.0, sweep, 0.5, 1.0))
                        .background(Color::WHITE),
                )
        })
        .collect();
    arcs.push(
        Quad::new()
            .at(0.0, 100.0)
            .size(100.0, 100.0)
            .with_style(Style::new().shape(first_pinned).background(Color::WHITE)),
    );
    ctx.allow_dropped(Dropped::TableFull, "the test fills the polygon table");
    let pixels = ctx
        .frame(CLEAR)
        .quads(&arcs)
        .render()
        .expect("the frame draws");
    assert_eq!(ctx.last_fidelity_report().dropped(Dropped::TableFull), 14);
    assert_eq!(
        at(&pixels, 10, 10),
        at(&pixels, W - 1, H - 1),
        "new arc past full record table is not drawn"
    );
    assert!(
        (0..100).any(|x| (100..200).any(|y| at(&pixels, x, y) == [255, 255, 255])),
        "pinned arc draws alongside dropped ones"
    );

    // A polygon of 4100 vertices, past the 64 KiB flat vertex table's 4096:
    // it has no row and is dropped, while a hexagon beside it draws.
    let huge_verts: Vec<(f32, f32)> = (0..4100usize)
        .map(|i| {
            let angle = (i as f32 / 4100.0) * std::f32::consts::TAU;
            (0.5 + 0.45 * angle.cos(), 0.5 + 0.45 * angle.sin())
        })
        .collect();
    let polygons = [
        Quad::new().at(0.0, 0.0).size(100.0, 100.0).with_style(
            Style::new()
                .shape(Shape::polygon(&huge_verts).expect("4100-vertex polygon"))
                .background(Color::WHITE),
        ),
        Quad::new().at(200.0, 0.0).size(100.0, 100.0).with_style(
            Style::new()
                .shape(Shape::hexagon())
                .background(Color::WHITE),
        ),
    ];
    let mut ctx = context();
    ctx.allow_dropped(Dropped::TableFull, "the test passes the vertex table");
    let pixels = ctx
        .frame(CLEAR)
        .quads(&polygons)
        .render()
        .expect("the frame draws");
    assert_eq!(ctx.last_fidelity_report().dropped(Dropped::TableFull), 1);
    assert_eq!(
        at(&pixels, 50, 50),
        at(&pixels, W - 1, H - 1),
        "no vertex room, not drawn"
    );
    assert_eq!(at(&pixels, 250, 50), [255, 255, 255], "the hexagon draws");

    // 120 borders of distinct widths: the 64 KiB material table holds the
    // default row plus `(64 KiB / size_of::<QuadMaterial>()) - 1` distinct ones.
    let material_rows =
        (64 * 1024) / std::mem::size_of::<lumina::backend::materials::QuadMaterial>();
    let expected_material_dropped = 120 - (material_rows - 1);
    let bordered: Vec<Quad> = (0..120u32)
        .map(|i| {
            Quad::new()
                .at((i % 20 * 20) as f32, (i / 20 * 20) as f32)
                .size(18.0, 18.0)
                .color(Color::WHITE)
                .border(1.0 + i as f32 / 100.0, Color::BLACK)
        })
        .collect();
    let mut ctx = context();
    ctx.allow_dropped(Dropped::TableFull, "the test fills the material table");
    ctx.frame(CLEAR)
        .quads(&bordered)
        .render()
        .expect("the frame draws");
    assert_eq!(
        ctx.last_fidelity_report().dropped(Dropped::TableFull),
        expected_material_dropped as u32
    );

    // A gradient of 2100 stops, past the stop table's 2048: neither it nor
    // the material reading it has a row. A two-stop gradient beside it draws.
    let stops = |n: usize, color: Color| {
        (0..n)
            .fold(Gradient::linear(0.0), |g, i| {
                g.stop(color, i as f32 / n as f32)
            })
            .build()
    };
    let graded = [
        Quad::new()
            .at(0.0, 0.0)
            .size(100.0, 100.0)
            .with_style(Style::new().inline_gradient(stops(2100, Color::WHITE))),
        Quad::new()
            .at(200.0, 0.0)
            .size(100.0, 100.0)
            .with_style(Style::new().inline_gradient(stops(2, Color::WHITE))),
    ];
    let mut ctx = context();
    ctx.allow_dropped(Dropped::TableFull, "the test passes the stop table");
    let pixels = ctx
        .frame(CLEAR)
        .quads(&graded)
        .render()
        .expect("the frame draws");
    assert_eq!(ctx.last_fidelity_report().dropped(Dropped::TableFull), 1);
    assert_eq!(
        at(&pixels, 50, 50),
        at(&pixels, W - 1, H - 1),
        "no row, not drawn"
    );
    assert_eq!(
        at(&pixels, 250, 50),
        [255, 255, 255],
        "the two-stop one draws"
    );
}
