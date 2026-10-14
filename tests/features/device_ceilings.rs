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
use lumina::{Degraded, HeadlessConfig, HeadlessContext, Radius, Transition};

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
    pollster::block_on(CompositorTestHarness::with_config_and_text(
        config(side),
        "tests/golden",
    ))
    .expect("harness")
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
        ctx.render_clipped_view_tree(&main, CLEAR)
            .expect("the frame draws")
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
                .render_clipped_view_tree(&tree, CLEAR)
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
        tree.set_transform(RenderTransform {
            force_rtt: true,
            ..RenderTransform::with_offset(10.0, 20.0)
        });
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
            .render_clipped_view_tree(&tree, CLEAR)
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
