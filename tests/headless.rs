//! Headless rendering tests for CI/CD golden image comparison.
//!
//! These tests require a GPU backend (hardware or software).
//! Run with `cargo test --ignored` to execute GPU tests.

mod common;

use common::save_png;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::{HeadlessAdapter, HeadlessConfig, HeadlessContext, HeadlessError};
use lumina::math::calculate_gaussian_weights;

/// Directory for inspection dumps of rendered output (gitignored build artifact).
const DEBUG_DIR: &str = "target/golden-debug/headless";

/// Test that blur weights are computed correctly
#[test]
fn blur_weights_conservation_of_energy() {
    // Conservation of energy: weights should sum to 1.0
    for sigma in [0.5, 1.0, 2.0, 5.0, 10.0, 20.0] {
        let weights = calculate_gaussian_weights(sigma);
        let sum: f32 = weights.iter().sum();

        assert!(
            (sum - 1.0).abs() < 0.001,
            "Blur weights for sigma={} sum to {}, expected ~1.0",
            sigma,
            sum
        );
    }
}

/// Test that HeadlessContext can be created with software backend
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn headless_context_creation() {
    let config = HeadlessConfig::new(100, 100).software();

    let ctx = pollster::block_on(HeadlessContext::new(config));
    assert!(
        ctx.is_ok(),
        "Failed to create HeadlessContext: {:?}",
        ctx.err()
    );

    let ctx = ctx.unwrap();
    assert_eq!(ctx.dimensions(), (100, 100));
}

/// Test rendering a simple colored quad
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn render_simple_quad() {
    let config = HeadlessConfig::new(200, 200).software();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Create a simple red quad
    let instances = vec![QuadInstance {
        position: [50.0, 50.0, 0.0],
        size: [100.0, 100.0],
        color: Color::srgb(1.0, 0.0, 0.0), // Red
        ..QuadInstance::new()
    }];

    ctx.render(&instances, wgpu::Color::WHITE)
        .expect("frame renders");
    let pixels = ctx.read_pixels().unwrap();

    // Check that we got the expected number of pixels
    assert_eq!(pixels.len(), 200 * 200 * 4);

    // Check center pixel is red (approximately)
    let center_x = 100;
    let center_y = 100;
    let idx = (center_y * 200 + center_x) * 4;
    assert!(pixels[idx] > 200, "Red channel should be high");
    assert!(pixels[idx + 1] < 50, "Green channel should be low");
    assert!(pixels[idx + 2] < 50, "Blue channel should be low");
}

/// Test rendering a rounded rectangle
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn render_rounded_rect() {
    let config = HeadlessConfig::new(400, 300).software();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Blue rounded rectangle
    let instances = vec![QuadInstance {
        position: [50.0, 50.0, 0.0],
        size: [300.0, 200.0],
        color: Color::srgb(0.2, 0.4, 0.8), // Blue
        radii: [16.0, 16.0, 16.0, 16.0],
        ..QuadInstance::new()
    }];

    ctx.render(&instances, wgpu::Color::WHITE)
        .expect("frame renders");
    let pixels = ctx.read_pixels().unwrap();

    // Basic sanity check - center should be blue
    let center_x = 200;
    let center_y = 150;
    let idx = (center_y * 400 + center_x) * 4;

    // Check blue channel is dominant
    assert!(
        pixels[idx + 2] > pixels[idx] && pixels[idx + 2] > pixels[idx + 1],
        "Center should be blue-ish"
    );

    // Save for visual inspection
    save_png(&format!("{DEBUG_DIR}/rounded_rect.png"), &pixels, 400, 300);
}

/// Test rendering multiple overlapping quads
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn render_multiple_quads() {
    let config = HeadlessConfig::new(400, 300).software();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Three overlapping colored rectangles
    let instances = vec![
        QuadInstance {
            position: [50.0, 50.0, 0.0],
            size: [150.0, 150.0],
            color: Color::srgba(1.0, 0.0, 0.0, 0.8), // Red, semi-transparent
            ..QuadInstance::new()
        },
        QuadInstance {
            position: [100.0, 75.0, 0.0],
            size: [150.0, 150.0],
            color: Color::srgba(0.0, 1.0, 0.0, 0.8), // Green, semi-transparent
            ..QuadInstance::new()
        },
        QuadInstance {
            position: [150.0, 100.0, 0.0],
            size: [150.0, 150.0],
            color: Color::srgba(0.0, 0.0, 1.0, 0.8), // Blue, semi-transparent
            ..QuadInstance::new()
        },
    ];

    ctx.render(&instances, wgpu::Color::WHITE)
        .expect("frame renders");
    let pixels = ctx.read_pixels().unwrap();

    assert_eq!(pixels.len(), 400 * 300 * 4);

    // Save for visual inspection
    save_png(
        &format!("{DEBUG_DIR}/multiple_quads.png"),
        &pixels,
        400,
        300,
    );
}

/// Test animation frame dump produces sequentially named PNGs
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn save_animation_frames() {
    let config = HeadlessConfig::new(200, 200).software();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let output_dir = std::env::temp_dir().join("lumina_test_anim");

    let paths = ctx
        .save_animation(
            &output_dir,
            "bounce",
            10,
            30.0,
            wgpu::Color::WHITE,
            |_frame, time| {
                let y = 50.0 + (time * 5.0).sin().abs() * 100.0;
                vec![QuadInstance {
                    position: [75.0, y, 0.0],
                    size: [50.0, 50.0],
                    color: Color::srgb(0.2, 0.6, 1.0),
                    radii: [8.0, 8.0, 8.0, 8.0],
                    ..QuadInstance::new()
                }]
            },
        )
        .expect("Failed to save animation");

    // Verify correct number of frames
    assert_eq!(paths.len(), 10);

    // Verify files exist and have the right names
    for (i, path) in paths.iter().enumerate() {
        assert!(path.exists(), "Frame {} should exist at {:?}", i, path);
        assert_eq!(
            path.file_name().unwrap().to_str().unwrap(),
            format!("bounce_{i:03}.png")
        );
    }

    // Verify frames are different (animation should move the quad)
    let first_frame = image::open(&paths[0]).unwrap().to_rgba8();
    let last_frame = image::open(&paths[9]).unwrap().to_rgba8();
    assert_ne!(
        first_frame.as_raw(),
        last_frame.as_raw(),
        "First and last frames should differ (animation)"
    );

    // Clean up
    let _ = std::fs::remove_dir_all(&output_dir);
}

/// Test font system can be queried for debug info
#[cfg(feature = "text-sdf")]
#[test]
fn debug_font_selection() {
    use lumina::text::TextRenderer;

    let mut renderer = TextRenderer::new();

    // Create a simple buffer
    let buffer = renderer.create_buffer("A", 48.0, 58.0);

    // Get font system to inspect
    let fs = renderer.font_system();

    // Iterate through layout to find the font used
    for run in buffer.layout_runs() {
        if let Some(glyph) = run.glyphs.iter().next() {
            // Access via physical_glyph
            let physical = glyph.physical((0., 0.), 1.0);
            let font_id = physical.cache_key.font_id;
            println!("Selected font_id for 'A': {:?}", font_id);

            if let Some(face) = fs.db().face(font_id) {
                println!("Font families: {:?}", face.families);
                println!("Font post_script_name: {:?}", face.post_script_name);
                println!("Font source: {:?}", face.source);
            }
            // Found it
        }
    }
    println!("No glyph found!");
}

/// Repeated SVG resolves at one size share a texture; a new size rasterizes anew.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
#[cfg(feature = "svg")]
fn svg_cache_shares_textures_by_content_and_size() {
    use lumina::TextureManager;

    let config = HeadlessConfig::new(64, 64).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    const SVG: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='16' height='16'>\
        <rect width='16' height='16' fill='#ffffff'/></svg>";
    const HASH: u64 = 42;

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    let first = textures
        .load_svg_cached(ctx.device(), ctx.queue(), layout, SVG, HASH, 32, 32)
        .expect("rasterize 32px");
    let again = textures
        .load_svg_cached(ctx.device(), ctx.queue(), layout, SVG, HASH, 32, 32)
        .expect("cache hit");
    assert_eq!(first, again, "same content+size must reuse the texture");

    let larger = textures
        .load_svg_cached(ctx.device(), ctx.queue(), layout, SVG, HASH, 64, 64)
        .expect("rasterize 64px");
    assert_ne!(
        first, larger,
        "a new physical size must rasterize its own texture"
    );
}

/// A view's SVG source resolves after layout and renders tinted by its background.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
#[cfg(all(feature = "svg", feature = "text"))]
fn svg_image_view_resolves_and_renders_tinted() {
    use lumina::{View, ViewTree};

    let config = HeadlessConfig::new(100, 100).software();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // White-filled square: the template stencil, tinted red via background.
    const SVG: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='16' height='16'>\
        <rect width='16' height='16' fill='#ffffff'/></svg>";

    let root = View::new()
        .with_style(|s| s.width(100.0).height(100.0))
        .child(View::new().svg_image(SVG, true).with_style(|s| {
            s.width(48.0)
                .height(48.0)
                .background(Color::srgb(1.0, 0.0, 0.0))
        }));
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(100.0, 100.0).expect("layout");

    ctx.resolve_images(&mut tree, 1.0);

    let pixels = ctx
        .render_clipped_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render");

    // Icon occupies (0,0)-(48,48); its center must be the tint color.
    let idx = (24 * 100 + 24) * 4;
    assert!(
        pixels[idx] > 200,
        "Red channel should be high at icon center, got {}",
        pixels[idx]
    );
    assert!(
        pixels[idx + 1] < 50 && pixels[idx + 2] < 50,
        "Green/blue should be low at icon center, got {}/{}",
        pixels[idx + 1],
        pixels[idx + 2]
    );

    // Outside the icon the clear color shows through.
    let outside = (80 * 100 + 80) * 4;
    assert!(
        pixels[outside] < 30,
        "Outside the icon should be the black clear color, got {}",
        pixels[outside]
    );
}

/// Stale SVG cache entries are held to the byte budget, evicted LRU-first;
/// entries used in the current pass survive even over budget.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
#[cfg(feature = "svg")]
fn svg_cache_evicts_stale_lru_within_budget() {
    use lumina::TextureManager;

    let config = HeadlessConfig::new(64, 64).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    const SVG: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='16' height='16'>\
        <rect width='16' height='16' fill='#ffffff'/></svg>";
    const HASH: u64 = 7;

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");
    // Room for a stale 40x40 (6400B) or 32x32 (4096B), not both.
    textures.set_svg_cache_budget(10_000);

    let load = |t: &mut TextureManager, px: u32| {
        t.load_svg_cached(ctx.device(), ctx.queue(), layout, SVG, HASH, px, px)
            .expect("rasterize")
    };

    // Passes 1 and 2: the 32px entry goes stale, under budget.
    let small = load(&mut textures, 32);
    textures.finish_image_resolve();
    let medium = load(&mut textures, 40);
    textures.finish_image_resolve();
    assert!(textures.dimensions(small).is_some());

    // Pass 3: with the 40px entry stale too, stale bytes reach 10496B — the
    // least recently used, the 32px entry, is evicted.
    let large = load(&mut textures, 48);
    textures.finish_image_resolve();
    assert!(
        textures.dimensions(small).is_none(),
        "the least recently used stale entry must be evicted and its GPU texture freed"
    );
    assert!(textures.dimensions(medium).is_some(), "stale within budget");
    assert!(textures.dimensions(large).is_some(), "used this pass");

    // Pass 4: every size requested in one pass — none may be evicted.
    let resmall = load(&mut textures, 32);
    let remedium = load(&mut textures, 40);
    let relarge = load(&mut textures, 48);
    textures.finish_image_resolve();
    assert_ne!(
        resmall, small,
        "an evicted size re-rasterizes to a fresh texture"
    );
    assert_eq!(
        (remedium, relarge),
        (medium, large),
        "resident sizes are cache hits"
    );
    for id in [resmall, remedium, relarge] {
        assert!(textures.dimensions(id).is_some());
    }
}

/// The budget counts only stale entries: a pass that uses more than the
/// budget still leaves stale entries the whole of it.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
#[cfg(feature = "svg")]
fn svg_cache_keeps_stale_entries_however_much_is_in_use() {
    use lumina::TextureManager;

    let config = HeadlessConfig::new(64, 64).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    const SVG: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='16' height='16'>\
        <rect width='16' height='16' fill='#ffffff'/></svg>";
    const HASH: u64 = 7;

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");
    // Room for the stale 32x32 (4096B).
    textures.set_svg_cache_budget(5_000);

    let load = |t: &mut TextureManager, px: u32| {
        t.load_svg_cached(ctx.device(), ctx.queue(), layout, SVG, HASH, px, px)
            .expect("rasterize")
    };

    let small = load(&mut textures, 32);
    textures.finish_image_resolve();
    // 15,616B in use, three times the budget.
    load(&mut textures, 40);
    load(&mut textures, 48);
    textures.finish_image_resolve();

    assert!(
        textures.dimensions(small).is_some(),
        "a stale entry within the budget must survive a pass that uses more than it"
    );
    assert_eq!(
        load(&mut textures, 32),
        small,
        "and come back as a cache hit"
    );
}

/// The checked-in raster fixtures: one image encoded twice. Both decode to
/// 96×64 with a white disc on the left, a green block on the right, and a
/// dark band along the bottom edge.
const FIXTURE_PNG: &[u8] = include_bytes!("fixtures/images/gradient_shapes.png");
const FIXTURE_WEBP: &[u8] = include_bytes!("fixtures/images/gradient_shapes.webp");

/// Equal content shares one raster texture; different content does not.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn raster_cache_reuses_texture_for_equal_content() {
    use lumina::TextureManager;

    let config = HeadlessConfig::new(64, 64).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    let box_native = ((96, 64), lumina::ImageFit::Cover);
    let first = textures
        .load_raster_cached(
            ctx.device(),
            ctx.queue(),
            layout,
            FIXTURE_PNG,
            1,
            box_native.0,
            box_native.1,
        )
        .expect("decode png");
    let again = textures
        .load_raster_cached(
            ctx.device(),
            ctx.queue(),
            layout,
            FIXTURE_PNG,
            1,
            box_native.0,
            box_native.1,
        )
        .expect("cache hit");
    assert_eq!(first, again, "same content hash must reuse the texture");
    assert_eq!(textures.len(), 1, "a cache hit uploads nothing");
    assert_eq!(
        textures.dimensions(first),
        Some((96, 64)),
        "decoded at native size"
    );

    let other = textures
        .load_raster_cached(
            ctx.device(),
            ctx.queue(),
            layout,
            FIXTURE_WEBP,
            2,
            box_native.0,
            box_native.1,
        )
        .expect("decode webp — the explicit decoder list must include it");
    assert_ne!(first, other, "different content decodes its own texture");
    assert_eq!(textures.dimensions(other), Some((96, 64)));
}

/// A photograph far larger than its box uploads a texture sized to the box,
/// not to the photograph — and a second, larger box gets its own texture
/// rather than replacing the first.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn raster_cache_sizes_the_decode_to_the_box() {
    use lumina::{ImageFit, TextureManager};

    let config = HeadlessConfig::new(64, 64).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    // 1024×768 is large enough to sit above the ladder's first two steps.
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::new(1024, 768))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("encode png");

    let thumbnail = textures
        .load_raster_cached(
            ctx.device(),
            ctx.queue(),
            layout,
            &png,
            7,
            (180, 180),
            ImageFit::Cover,
        )
        .expect("decode at thumbnail size");
    assert_eq!(
        textures.dimensions(thumbnail),
        Some((256, 192)),
        "a 1024px image in a 180px box decodes at the 256 step"
    );

    let again = textures
        .load_raster_cached(
            ctx.device(),
            ctx.queue(),
            layout,
            &png,
            7,
            (190, 190),
            ImageFit::Cover,
        )
        .expect("cache hit");
    assert_eq!(
        thumbnail, again,
        "a box that grows within a step reuses the texture"
    );
    assert_eq!(textures.len(), 1, "a cache hit uploads nothing");

    let full = textures
        .load_raster_cached(
            ctx.device(),
            ctx.queue(),
            layout,
            &png,
            7,
            (1024, 768),
            ImageFit::Cover,
        )
        .expect("decode at native size");
    assert_eq!(
        textures.dimensions(full),
        Some((1024, 768)),
        "a box at native size gets the whole image"
    );
    assert_ne!(thumbnail, full, "each step is its own texture");
    assert!(
        textures.dimensions(thumbnail).is_some(),
        "the coarse texture survives so a zoom can refine progressively"
    );
}

/// With a redraw waker installed, a decode leaves the frame: the first pass
/// resolves nothing and queues the work, the waker asks for a frame, and the
/// pass after that has the texture.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn raster_decode_defers_when_the_host_can_be_woken() {
    use lumina::{ImageFit, TextureManager};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    let config = HeadlessConfig::new(64, 64).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    let (woke_tx, woke_rx) = channel();
    textures.set_redraw_waker(std::sync::Arc::new(move || {
        let _ = woke_tx.send(());
    }));

    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::new(1024, 768))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("encode png");
    let data: std::sync::Arc<[u8]> = png.into();

    let deferred = textures.request_raster(
        ctx.device(),
        ctx.queue(),
        layout,
        &data,
        11,
        (180, 180),
        ImageFit::Cover,
    );
    assert_eq!(
        deferred, None,
        "the first sight of an image queues it rather than decoding in-frame"
    );
    assert_eq!(textures.len(), 0, "nothing is uploaded yet");

    woke_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the finished decode must wake the host");

    textures.apply_finished_decodes(ctx.device(), ctx.queue(), layout);
    let resolved = textures
        .request_raster(
            ctx.device(),
            ctx.queue(),
            layout,
            &data,
            11,
            (180, 180),
            ImageFit::Cover,
        )
        .expect("the pass after the wake has the texture");
    assert_eq!(
        textures.dimensions(resolved),
        Some((256, 192)),
        "the worker sized the decode to the box"
    );
}

/// A view that asks for a bigger decode than the one already resident draws
/// the resident one until the better arrives, rather than nothing.
///
/// This is the gallery-to-detail transition: a tile decodes a photograph to
/// thumbnail size, opening it asks for a screen-sized decode of the same
/// bytes, and a full-resolution decode takes as long as it takes. An empty
/// frame for that whole time reads as a broken application.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn a_bigger_decode_falls_back_to_the_one_already_resident() {
    use lumina::{ImageFit, TextureManager};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    let config = HeadlessConfig::new(64, 64).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");

    let (woke_tx, woke_rx) = channel();
    textures.set_redraw_waker(std::sync::Arc::new(move || {
        let _ = woke_tx.send(());
    }));

    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::new(2048, 1536))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("encode png");
    let data: std::sync::Arc<[u8]> = png.into();

    let thumbnail = |textures: &mut TextureManager| {
        textures.request_raster(
            ctx.device(),
            ctx.queue(),
            layout,
            &data,
            12,
            (180, 180),
            ImageFit::Cover,
        )
    };
    let full = |textures: &mut TextureManager| {
        textures.request_raster(
            ctx.device(),
            ctx.queue(),
            layout,
            &data,
            12,
            (1600, 1200),
            ImageFit::Contain,
        )
    };

    assert_eq!(thumbnail(&mut textures), None, "nothing is resident yet");
    woke_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the thumbnail decode wakes the host");
    textures.apply_finished_decodes(ctx.device(), ctx.queue(), layout);

    let small = thumbnail(&mut textures).expect("the thumbnail is resident");
    let standing_in = full(&mut textures).expect("the bigger box draws something meanwhile");
    assert_eq!(
        standing_in, small,
        "the resident thumbnail stands in while the bigger step decodes"
    );

    woke_rx
        .recv_timeout(Duration::from_secs(20))
        .expect("the bigger decode wakes the host too");
    textures.apply_finished_decodes(ctx.device(), ctx.queue(), layout);

    let sharp = full(&mut textures).expect("the bigger step is resident now");
    assert_ne!(sharp, small, "and is replaced once it lands");
    assert_eq!(
        textures.dimensions(sharp),
        Some((2048, 1536)),
        "at the step the bigger box asked for"
    );
}

/// Without a waker there is no frame to wake for, so decoding stays inline
/// and one pass is enough — which is what keeps goldens deterministic.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn raster_decode_stays_inline_without_a_waker() {
    use lumina::{ImageFit, TextureManager};

    let config = HeadlessConfig::new(64, 64).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");
    let data: std::sync::Arc<[u8]> = FIXTURE_PNG.into();

    let resolved = textures.request_raster(
        ctx.device(),
        ctx.queue(),
        layout,
        &data,
        12,
        (96, 64),
        ImageFit::Cover,
    );
    assert!(
        resolved.is_some(),
        "with nothing to wake, the first pass must resolve"
    );
}

/// Stale raster entries are held to the byte budget, evicted LRU-first;
/// entries used in the current pass survive even over budget.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn raster_cache_evicts_stale_lru_within_budget() {
    use lumina::TextureManager;

    let config = HeadlessConfig::new(64, 64).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");
    // Each 96×64 fixture costs 32,764 B with its seven mip levels: room for
    // one stale image, not two. A content hash is an image to the cache, so
    // the PNG under a second hash is a third.
    textures.set_raster_cache_budget(40_000);

    let load = |t: &mut TextureManager, bytes: &[u8], hash: u64| {
        t.load_raster_cached(
            ctx.device(),
            ctx.queue(),
            layout,
            bytes,
            hash,
            (96, 64),
            lumina::ImageFit::Cover,
        )
        .expect("decode")
    };

    // Passes 1 and 2: the PNG goes stale, under budget.
    let png = load(&mut textures, FIXTURE_PNG, 1);
    textures.finish_image_resolve();
    let webp = load(&mut textures, FIXTURE_WEBP, 2);
    textures.finish_image_resolve();
    assert!(textures.dimensions(png).is_some());

    // Pass 3: with the WebP stale too, stale bytes pass the budget — the
    // least recently used, the PNG, is evicted.
    let third = load(&mut textures, FIXTURE_PNG, 3);
    textures.finish_image_resolve();
    assert!(
        textures.dimensions(png).is_none(),
        "the least recently used stale entry must be evicted and its GPU texture freed"
    );
    assert!(textures.dimensions(webp).is_some(), "stale within budget");
    assert!(textures.dimensions(third).is_some(), "used this pass");

    // Pass 4: all three requested in one pass — none may be evicted.
    let repng = load(&mut textures, FIXTURE_PNG, 1);
    let rewebp = load(&mut textures, FIXTURE_WEBP, 2);
    let rethird = load(&mut textures, FIXTURE_PNG, 3);
    textures.finish_image_resolve();
    assert_ne!(repng, png, "an evicted image re-decodes to a fresh texture");
    assert_eq!(
        (rewebp, rethird),
        (webp, third),
        "resident images are cache hits"
    );
    for id in [repng, rewebp, rethird] {
        assert!(textures.dimensions(id).is_some());
    }
}

/// The budget counts only stale entries: a pass that uses more than the
/// budget still leaves stale entries the whole of it.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn raster_cache_keeps_stale_entries_however_much_is_in_use() {
    use lumina::TextureManager;

    let config = HeadlessConfig::new(64, 64).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let mut textures = TextureManager::new(ctx.device());
    let layout = ctx
        .texture_bind_group_layout()
        .expect("compositor initialized");
    // Room for one stale 32,764 B fixture.
    textures.set_raster_cache_budget(40_000);

    let load = |t: &mut TextureManager, bytes: &[u8], hash: u64| {
        t.load_raster_cached(
            ctx.device(),
            ctx.queue(),
            layout,
            bytes,
            hash,
            (96, 64),
            lumina::ImageFit::Cover,
        )
        .expect("decode")
    };

    let png = load(&mut textures, FIXTURE_PNG, 1);
    textures.finish_image_resolve();
    // 65,528 B in use, past the budget.
    load(&mut textures, FIXTURE_WEBP, 2);
    load(&mut textures, FIXTURE_PNG, 3);
    textures.finish_image_resolve();

    assert!(
        textures.dimensions(png).is_some(),
        "a stale entry within the budget must survive a pass that uses more than it"
    );
    assert_eq!(
        load(&mut textures, FIXTURE_PNG, 1),
        png,
        "and come back as a cache hit"
    );
}

/// A view's raster source resolves after layout and renders its pixels.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
#[cfg(feature = "text")]
fn raster_image_view_resolves_and_renders() {
    use lumina::{View, ViewTree};

    let config = HeadlessConfig::new(100, 100).software();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let root = View::new()
        .with_style(|s| s.width(100.0).height(100.0))
        .child(
            View::new()
                .raster_image(FIXTURE_PNG)
                .with_style(|s| s.width(96.0).height(64.0)),
        );
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(100.0, 100.0).expect("layout");

    ctx.resolve_images(&mut tree, 1.0);

    let pixels = ctx
        .render_clipped_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render");
    let at = |x: u32, y: u32| common::pixel_at(&pixels, x, y, 100).expect("in bounds");

    let disc = at(28, 32);
    assert!(
        disc[0] > 220 && disc[1] > 220 && disc[2] > 220,
        "the fixture's white disc should render at its center, got {disc:?}"
    );
    let block = at(74, 32);
    assert!(
        block[1] > 150 && block[0] < 120 && block[2] < 120,
        "the fixture's green block should render, got {block:?}"
    );
    let outside = at(90, 90);
    assert!(
        outside[0] < 30 && outside[1] < 30 && outside[2] < 30,
        "outside the image the clear color shows through, got {outside:?}"
    );
}

/// Bytes that do not decode leave the view rendering only its background.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
#[cfg(feature = "text")]
fn raster_image_decode_failure_renders_background_only() {
    use lumina::{Dropped, View, ViewTree};

    let config = HeadlessConfig::new(100, 100).software();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let root = View::new()
        .with_style(|s| s.width(100.0).height(100.0))
        .child(
            View::new()
                .raster_image(b"definitely not an image".as_slice())
                .with_style(|s| {
                    s.width(60.0)
                        .height(60.0)
                        .background(Color::srgb(1.0, 0.0, 0.0))
                }),
        );
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(100.0, 100.0).expect("layout");

    let textures_before = ctx.textures().len();
    ctx.resolve_images(&mut tree, 1.0);
    assert_eq!(
        ctx.textures().len(),
        textures_before,
        "a failed decode must not leave a texture behind"
    );

    ctx.allow_dropped(Dropped::Image, "the source bytes are not an image");
    let pixels = ctx
        .render_clipped_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render");
    assert_eq!(
        ctx.last_fidelity_report().dropped(Dropped::Image),
        1,
        "the failed decode is reported"
    );
    let center = common::pixel_at(&pixels, 30, 30, 100).expect("in bounds");
    assert!(
        center[0] > 200 && center[1] < 50 && center[2] < 50,
        "the view's own background should show, got {center:?}"
    );
}

/// Styles are rebuilt every frame and hand their gradient to the buffer each
/// time. Without interning, one animated gradient quad appended a fresh
/// 256-byte definition per frame, and because the new id lands in the
/// material's content hash the material cache grew in lockstep — unbounded
/// growth for a static scene, plus a capacity-doubling realloc that
/// invalidates the materials/gradients bind group each time it trips.
#[test]
#[ignore = "requires GPU backend"]
fn repeated_gradient_conversion_interns_instead_of_growing() {
    use lumina::api::{Quad, Style};
    use lumina::backend::gradients::Gradient;
    use lumina::testing::CompositorTestHarness;

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("create harness");

    let fill = Gradient::linear(0.0)
        .stop(Color::srgb(1.0, 0.0, 0.0), 0.0)
        .stop(Color::srgb(0.0, 0.0, 1.0), 1.0)
        .build();
    let border = Gradient::conic()
        .stop(Color::srgb(0.0, 1.0, 0.0), 0.0)
        .stop(Color::srgb(1.0, 0.0, 1.0), 1.0)
        .build();

    let mut counts = Vec::new();
    for _ in 0..8 {
        let quad = Quad::new().at(10.0, 10.0).size(100.0, 100.0).with_style(
            Style::new()
                .inline_gradient(fill.clone())
                .border_gradient(3.0, border.clone()),
        );
        let _ = quad.to_instance(harness.compositor_mut());
        let gradients = harness
            .compositor_mut()
            .gradients_mut()
            .map(|g| g.len())
            .unwrap_or(0);
        let materials = harness
            .compositor_mut()
            .materials_mut()
            .map(|m| m.len())
            .unwrap_or(0);
        counts.push((gradients, materials));
    }

    let first = counts[0];
    assert_eq!(
        first,
        (3, 2),
        "one fill gradient + one border gradient beside the reserved slot 0, \
         and one material beside the default"
    );
    assert!(
        counts.iter().all(|&c| c == first),
        "re-converting an unchanged style must reuse both gradient entries and \
         its material; got {counts:?}"
    );
}

/// The pin is deterministic: two contexts built the same way land on the
/// same adapter, and the choice is reported.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn adapter_pin_is_deterministic_and_reported() {
    let first =
        pollster::block_on(HeadlessContext::new(HeadlessConfig::new(8, 8))).expect("context");
    let second =
        pollster::block_on(HeadlessContext::new(HeadlessConfig::new(8, 8))).expect("context");
    assert!(!first.adapter_info().name.is_empty());
    assert_eq!(first.adapter_info().name, second.adapter_info().name);
    assert_eq!(first.adapter_info().backend, second.adapter_info().backend);
}

/// A name that matches nothing fails loudly and says what was there.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn named_adapter_that_does_not_exist_lists_the_candidates() {
    let config = HeadlessConfig::new(8, 8).adapter(HeadlessAdapter::Named("no such gpu".into()));
    match pollster::block_on(HeadlessContext::new(config)) {
        Err(HeadlessError::AdapterNotFound {
            requested,
            available,
        }) => {
            assert_eq!(requested, "no such gpu");
            assert!(!available.is_empty(), "candidates should be listed");
        }
        other => panic!("expected AdapterNotFound, got {:?}", other.map(|_| ())),
    }
}

/// A device whose 2D texture limit is below what the atlases ask for — as on
/// Raspberry Pi, where V3DV stops at 4096 — gets atlases that fit it, rather
/// than a texture creation that fails validation.
#[cfg(feature = "text")]
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn atlases_fit_a_device_with_a_small_texture_limit() {
    const LIMIT: u32 = 2048;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .expect("adapter");
    let (device, _queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Small texture limit"),
        required_limits: wgpu::Limits {
            max_texture_dimension_2d: LIMIT,
            ..lumina::backend::device_limits(&adapter)
        },
        ..Default::default()
    }))
    .expect("device");

    let atlas = lumina::text::GlyphAtlas::new(&device, 2 * LIMIT, 4 * LIMIT);
    assert_eq!((atlas.size(), atlas.max_size()), (LIMIT, LIMIT));
    #[cfg(feature = "text-sdf")]
    {
        let atlas = lumina::text::SdfAtlas::new(&device, 2 * LIMIT, 4 * LIMIT);
        assert_eq!((atlas.size(), atlas.max_size()), (LIMIT, LIMIT));
    }
}

mod preferences {
    use lumina::api::{ChildAnimation, Color, Edge, Style, View};
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::layout::ViewTree;
    use lumina::{
        ColorScheme, ContrastPreference, MotionPreference, SystemPreferences,
        TransparencyPreference,
    };

    const SIZE: f32 = 200.0;

    const REDUCED: SystemPreferences = SystemPreferences {
        color_scheme: ColorScheme::Dark,
        motion: MotionPreference::Reduce,
        transparency: TransparencyPreference::Reduce,
        contrast: ContrastPreference::More,
    };

    fn context(preferences: Option<SystemPreferences>) -> HeadlessContext {
        let config = HeadlessConfig::new(SIZE as u32, SIZE as u32).with_text();
        let config = match preferences {
            Some(preferences) => config.preferences(preferences),
            None => config,
        };
        pollster::block_on(HeadlessContext::new(config)).expect("context")
    }

    /// A column of keyed rows whose removals animate out.
    fn rows(keys: &[&str]) -> View {
        View::new()
            .key("stack")
            .animate_children(ChildAnimation::slide(Edge::Right, 32.0))
            .style(Style::new().width(SIZE).height(SIZE).column())
            .children(keys.iter().map(|&key| {
                View::new().key(key.to_owned()).style(
                    Style::new()
                        .height(40.0)
                        .background(Color::rgb(200, 80, 80)),
                )
            }))
    }

    #[test]
    #[ignore = "requires GPU backend - run with --ignored"]
    fn a_context_left_alone_renders_under_no_preference() {
        let ctx = context(None);
        assert_eq!(ctx.preferences(), SystemPreferences::default());
        assert_eq!(
            ctx.compositor().transparency_preference(),
            TransparencyPreference::NoPreference
        );
    }

    #[test]
    #[ignore = "requires GPU backend - run with --ignored"]
    fn configured_preferences_reach_the_compositor_and_each_layout() {
        let mut ctx = context(Some(REDUCED));
        assert_eq!(ctx.preferences(), REDUCED);
        assert_eq!(
            ctx.compositor().transparency_preference(),
            TransparencyPreference::Reduce
        );
        let mut tree = ViewTree::new(rows(&["a"])).expect("tree");
        ctx.layout_view_tree(&mut tree, SIZE, SIZE, 0.0)
            .expect("layout");
        assert_eq!(tree.motion_preference(), MotionPreference::Reduce);
    }

    #[test]
    #[ignore = "requires GPU backend - run with --ignored"]
    fn set_preferences_reaches_the_compositor_and_the_next_layout() {
        let mut ctx = context(None);
        let mut tree = ViewTree::new(rows(&["a"])).expect("tree");
        ctx.layout_view_tree(&mut tree, SIZE, SIZE, 0.0)
            .expect("layout");
        assert_eq!(tree.motion_preference(), MotionPreference::NoPreference);

        ctx.set_preferences(REDUCED);
        assert_eq!(
            ctx.compositor().transparency_preference(),
            TransparencyPreference::Reduce
        );
        ctx.layout_view_tree(&mut tree, SIZE, SIZE, 0.0)
            .expect("layout");
        assert_eq!(tree.motion_preference(), MotionPreference::Reduce);
    }

    /// Whether removing row `b` from a settled column leaves it animating out.
    fn removal_animates(ctx: &mut HeadlessContext) -> bool {
        let mut tree = ViewTree::new(rows(&["a", "b"])).expect("tree");
        ctx.layout_view_tree(&mut tree, SIZE, SIZE, 0.0)
            .expect("layout");
        let settled = (0..600).any(|_| {
            !ctx.interaction_state_mut()
                .update_presence_animations(&mut tree, 1.0 / 60.0)
        });
        assert!(settled, "the column settles");
        let _ = tree.generate_clipped_scene(ctx.interaction_state(), 0.0);
        tree.set_root(rows(&["a"])).expect("set_root");
        tree.has_active_presence(ctx.interaction_state())
    }

    /// The context's motion preference reaches presence: a removed row
    /// animates out under no preference and snaps away under reduced motion.
    #[test]
    #[ignore = "requires GPU backend - run with --ignored"]
    fn a_removed_row_snaps_away_under_reduced_motion() {
        assert!(
            removal_animates(&mut context(None)),
            "under no preference the removed row animates out"
        );
        assert!(
            !removal_animates(&mut context(Some(REDUCED))),
            "under reduced motion the removed row snaps away"
        );
    }
}
