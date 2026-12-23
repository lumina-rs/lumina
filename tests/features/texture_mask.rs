//! GPU integration tests for texture-based alpha and luminance masks
//! (`Style::texture_mask`, `Style::texture_mask_config`, `View::texture_mask*`).

use lumina::{
    Color, Filter, HeadlessConfig, HeadlessContext, MaskFit, MaskMode, Style, TextureId,
    TextureMaskConfig, View, ViewTree,
};

fn pixel_at(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]
}

fn load_rgba_mask(
    ctx: &mut HeadlessContext,
    w: u32,
    h: u32,
    pixels: &[u8],
    label: &str,
) -> TextureId {
    ctx.load_rgba_texture(w, h, pixels, Some(label))
        .expect("headless compositor")
        .expect("upload mask texture")
}

/// Builds a `side × side` RGBA8 texture whose alpha is `255` inside a circle of
/// radius `radius` centered at `(side/2, side/2)` and `0` outside.
fn circle_alpha_pixels(side: u32, radius: f32) -> Vec<u8> {
    let mut pixels = vec![0u8; (side * side * 4) as usize];
    let c = side as f32 * 0.5;
    let r2 = radius * radius;
    for y in 0..side {
        for x in 0..side {
            let dx = x as f32 + 0.5 - c;
            let dy = y as f32 + 0.5 - c;
            let a = if dx * dx + dy * dy <= r2 { 255 } else { 0 };
            let i = ((y * side + x) * 4) as usize;
            pixels[i] = 255;
            pixels[i + 1] = 255;
            pixels[i + 2] = 255;
            pixels[i + 3] = a;
        }
    }
    pixels
}

/// Builds a `w × h` RGBA8 texture whose left half (`x < split_x`) is opaque white
/// and right half is transparent.
fn half_split_alpha_pixels(w: u32, h: u32, split_x: u32) -> Vec<u8> {
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let a = if x < split_x { 255 } else { 0 };
            let i = ((y * w + x) * 4) as usize;
            pixels[i] = 255;
            pixels[i + 1] = 255;
            pixels[i + 2] = 255;
            pixels[i + 3] = a;
        }
    }
    pixels
}

#[test]
#[ignore = "requires GPU backend"]
fn texture_mask_circular_alpha_and_inverted_hole() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(128, 128)))
        .expect("headless context");
    let mask_tex = load_rgba_mask(&mut ctx, 64, 64, &circle_alpha_pixels(64, 24.0), "circle");

    // Normal mode: center visible (red), corners masked out (black).
    let root = View::new()
        .style(Style::new().size(128.0, 128.0).background(Color::RED))
        .texture_mask(mask_tex);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(128.0, 128.0).expect("layout");
    let normal = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render normal");

    let center = pixel_at(&normal, 128, 64, 64);
    let corner = pixel_at(&normal, 128, 8, 8);
    assert!(
        center[0] > 230 && center[1] < 15 && center[2] < 15,
        "center should be bright red, got {center:?}"
    );
    assert!(
        corner[0] < 15 && corner[1] < 15 && corner[2] < 15,
        "corner should be masked to black, got {corner:?}"
    );

    // Inverted mode: center punched out (black), corners visible (red).
    let inv_root = View::new()
        .style(Style::new().size(128.0, 128.0).background(Color::RED))
        .texture_mask_config(TextureMaskConfig::new(mask_tex).invert());
    let mut inv_tree = ViewTree::new(inv_root).expect("inv tree");
    inv_tree.compute_layout(128.0, 128.0).expect("inv layout");
    let inverted = ctx
        .render_view_tree(&inv_tree, wgpu::Color::BLACK)
        .expect("render inverted");

    let inv_center = pixel_at(&inverted, 128, 64, 64);
    let inv_corner = pixel_at(&inverted, 128, 8, 8);
    assert!(
        inv_center[0] < 15 && inv_center[1] < 15 && inv_center[2] < 15,
        "inverted center should be punched out to black, got {inv_center:?}"
    );
    assert!(
        inv_corner[0] > 230 && inv_corner[1] < 15 && inv_corner[2] < 15,
        "inverted corner should be bright red, got {inv_corner:?}"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn texture_mask_luminance_gradient_fade_and_transparent_white() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(128, 64)))
        .expect("headless context");

    // Top half: horizontal black->white ramp with alpha=255.
    // Bottom-right quadrant: white RGB (255,255,255) with alpha=0 (must mask to 0).
    let mut pixels = vec![0u8; 128 * 64 * 4];
    for y in 0..64u32 {
        for x in 0..128u32 {
            let v = ((x as f32 / 127.0) * 255.0).round() as u8;
            let a = if y >= 32 && x >= 64 { 0 } else { 255 };
            let i = ((y * 128 + x) * 4) as usize;
            pixels[i] = v;
            pixels[i + 1] = v;
            pixels[i + 2] = v;
            pixels[i + 3] = a;
        }
    }
    let mask_tex = load_rgba_mask(&mut ctx, 128, 64, &pixels, "lum-ramp");

    let root = View::new()
        .style(Style::new().size(128.0, 64.0).background(Color::WHITE))
        .texture_mask_config(TextureMaskConfig::new(mask_tex).mode(MaskMode::Luminance));
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(128.0, 64.0).expect("layout");
    let frame = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render luminance mask");

    let left = pixel_at(&frame, 128, 2, 16);
    let mid = pixel_at(&frame, 128, 84, 16);
    let right = pixel_at(&frame, 128, 125, 16);
    let transparent_white = pixel_at(&frame, 128, 110, 48);

    assert!(left[0] < 15, "left dark end should be near black: {left:?}");
    assert!(
        right[0] > 235,
        "right bright end should be near white: {right:?}"
    );
    assert!(
        left[0] < mid[0] && mid[0] < right[0],
        "luminance ramp must increase monotonically: left={left:?}, mid={mid:?}, right={right:?}"
    );
    assert!(
        transparent_white[0] < 15,
        "transparent white texels (alpha=0) must evaluate to 0 luminance mask, got {transparent_white:?}"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn texture_mask_blur_softens_sharp_edge() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(128, 128)))
        .expect("headless context");
    let mask_tex = load_rgba_mask(
        &mut ctx,
        128,
        128,
        &half_split_alpha_pixels(128, 128, 64),
        "split",
    );

    // Sharp mask (blur = 0): x=68 is completely black.
    let sharp_root = View::new()
        .style(Style::new().size(128.0, 128.0).background(Color::RED))
        .texture_mask(mask_tex);
    let mut sharp_tree = ViewTree::new(sharp_root).expect("sharp tree");
    sharp_tree.compute_layout(128.0, 128.0).expect("layout");
    let sharp = ctx
        .render_view_tree(&sharp_tree, wgpu::Color::BLACK)
        .expect("render sharp");
    let sharp_right = pixel_at(&sharp, 128, 68, 64);
    assert!(
        sharp_right[0] < 10,
        "sharp mask should be black 4px past edge, got {sharp_right:?}"
    );

    // Blurred mask (blur = 16): smooth red feathering crosses x=64 into x=68.
    let soft_root = View::new()
        .style(Style::new().size(128.0, 128.0).background(Color::RED))
        .texture_mask_config(TextureMaskConfig::new(mask_tex).blur(16.0));
    let mut soft_tree = ViewTree::new(soft_root).expect("soft tree");
    soft_tree.compute_layout(128.0, 128.0).expect("layout");
    let soft = ctx
        .render_view_tree(&soft_tree, wgpu::Color::BLACK)
        .expect("render soft");
    let soft_right = pixel_at(&soft, 128, 68, 64);
    let soft_far_left = pixel_at(&soft, 128, 8, 64);
    let soft_far_right = pixel_at(&soft, 128, 120, 64);
    assert!(
        soft_right[0] > 30 && soft_right[0] < 230,
        "blurred mask should smoothly feather across edge at x=68, got {soft_right:?}"
    );
    assert!(
        soft_far_left[0] > 230 && soft_far_right[0] < 15,
        "far interior/exterior should remain intact: left={soft_far_left:?}, right={soft_far_right:?}"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn texture_mask_fit_modes_and_offset() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(128, 64)))
        .expect("headless context");
    // Solid opaque 32x32 white mask.
    let solid = vec![255u8; 32 * 32 * 4];
    let mask_tex = load_rgba_mask(&mut ctx, 32, 32, &solid, "solid-32");

    // MaskFit::Contain on 128x64: square mask fits to [32..96, 0..64].
    let contain_root = View::new()
        .style(Style::new().size(128.0, 64.0).background(Color::RED))
        .texture_mask_config(TextureMaskConfig::new(mask_tex).fit(MaskFit::Contain));
    let mut contain_tree = ViewTree::new(contain_root).expect("contain tree");
    contain_tree.compute_layout(128.0, 64.0).expect("layout");
    let contain = ctx
        .render_view_tree(&contain_tree, wgpu::Color::BLACK)
        .expect("render contain");
    assert!(pixel_at(&contain, 128, 64, 32)[0] > 230);
    assert!(
        pixel_at(&contain, 128, 12, 32)[0] < 10 && pixel_at(&contain, 128, 116, 32)[0] < 10,
        "Contain must leave horizontal letterbox bands transparent"
    );

    // MaskFit::Cover on 128x64: covers full width.
    let cover_root = View::new()
        .style(Style::new().size(128.0, 64.0).background(Color::RED))
        .texture_mask_config(TextureMaskConfig::new(mask_tex).fit(MaskFit::Cover));
    let mut cover_tree = ViewTree::new(cover_root).expect("cover tree");
    cover_tree.compute_layout(128.0, 64.0).expect("layout");
    let cover = ctx
        .render_view_tree(&cover_tree, wgpu::Color::BLACK)
        .expect("render cover");
    assert!(
        pixel_at(&cover, 128, 12, 32)[0] > 230
            && pixel_at(&cover, 128, 64, 32)[0] > 230
            && pixel_at(&cover, 128, 116, 32)[0] > 230,
        "Cover must fill full width"
    );

    // MaskFit::None + offset(40, 16): natural 32x32 box lands on [40..72, 16..48].
    let none_root = View::new()
        .style(Style::new().size(128.0, 64.0).background(Color::RED))
        .texture_mask_config(
            TextureMaskConfig::new(mask_tex)
                .fit(MaskFit::None)
                .offset(40.0, 16.0),
        );
    let mut none_tree = ViewTree::new(none_root).expect("none tree");
    none_tree.compute_layout(128.0, 64.0).expect("layout");
    let none = ctx
        .render_view_tree(&none_tree, wgpu::Color::BLACK)
        .expect("render none");
    assert!(
        pixel_at(&none, 128, 56, 32)[0] > 230,
        "inside offset None box should be red"
    );
    assert!(
        pixel_at(&none, 128, 16, 32)[0] < 10 && pixel_at(&none, 128, 96, 32)[0] < 10,
        "outside offset None box should be black"
    );
}

#[cfg(feature = "text")]
#[test]
#[ignore = "requires GPU backend"]
fn texture_mask_masks_entire_subtree_including_children_and_text() {
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(160, 80).with_text(),
    ))
    .expect("headless context");
    let mask_tex = load_rgba_mask(
        &mut ctx,
        160,
        80,
        &half_split_alpha_pixels(160, 80, 80),
        "half",
    );

    let child = View::new()
        .style(Style::new().size(160.0, 80.0).background(Color::GREEN))
        .text("HHHHHHHHHHHHHH")
        .text_color(Color::WHITE)
        .font_size(24.0);
    let root = View::new()
        .style(Style::new().size(160.0, 80.0))
        .texture_mask(mask_tex)
        .child(child);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(160.0, 80.0).expect("layout");
    let frame = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render masked subtree");

    let left_child = pixel_at(&frame, 160, 20, 60);
    assert!(
        left_child[1] > 200,
        "left half child should be visible green, got {left_child:?}"
    );
    // Confirm white text actually rendered inside the visible left half.
    let mut left_text_pixels = 0usize;
    for y in 0..40u32 {
        for x in 0..75u32 {
            let p = pixel_at(&frame, 160, x, y);
            if p[0] > 180 && p[2] > 180 {
                left_text_pixels += 1;
            }
        }
    }
    assert!(
        left_text_pixels > 20,
        "expected visible white text glyphs on left half, found {left_text_pixels}"
    );

    // Every pixel well into the right half (x >= 90) must be completely masked
    // out — neither child background nor child text may leak through.
    let mut max_right_channel = 0u8;
    for y in 0..80u32 {
        for x in 90..160u32 {
            let p = pixel_at(&frame, 160, x, y);
            max_right_channel = max_right_channel.max(p[0]).max(p[1]).max(p[2]);
        }
    }
    assert!(
        max_right_channel < 10,
        "masked right half must hide both child quads and child text, max RGB={max_right_channel}"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn texture_mask_composes_with_gradient_and_drop_shadow() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(160, 160)))
        .expect("headless context");
    // Centered circle of radius 36 inside 120x120 element at (20, 20).
    let mask_tex = load_rgba_mask(
        &mut ctx,
        120,
        120,
        &circle_alpha_pixels(120, 36.0),
        "shadow-circle",
    );

    let masked = View::new()
        .style(
            Style::new()
                .size(120.0, 120.0)
                .gradient(Color::RED, Color::GREEN)
                .filter(Filter::DropShadow {
                    offset: [16.0, 16.0],
                    blur: 2.0,
                    color: Color::BLUE,
                }),
        )
        .texture_mask(mask_tex);
    let root = View::new()
        .style(
            Style::new()
                .size(160.0, 160.0)
                .padding(lumina::Space::Px(20.0)),
        )
        .child(masked);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(160.0, 160.0).expect("layout");
    let frame = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render masked gradient + drop shadow");

    // Element center is (80, 80); shifted circle center is (96, 96) with r=36.
    // Point (112, 112) is distance ~45 from (80, 80) (outside original circle)
    // and distance ~22.6 from (96, 96) (inside shifted circle shadow!).
    let shadow_px = pixel_at(&frame, 160, 112, 112);
    // Top-left corner of element box (24, 24) and shifted box corner (40, 40)
    // are far outside the circular mask and must stay black.
    let corner_px = pixel_at(&frame, 160, 24, 24);
    let shifted_box_corner = pixel_at(&frame, 160, 40, 40);

    assert!(
        shadow_px[2] > 180 && shadow_px[0] < 30,
        "drop shadow must follow masked circle at (112, 112), got {shadow_px:?}"
    );
    assert!(
        corner_px[0] < 10 && corner_px[1] < 10 && corner_px[2] < 10,
        "masked corner must remain black, got {corner_px:?}"
    );
    assert!(
        shifted_box_corner[2] < 10,
        "rectangular element corner must NOT cast a drop shadow, got {shifted_box_corner:?}"
    );
}

#[cfg(feature = "raster-images")]
#[test]
#[ignore = "requires GPU backend"]
fn texture_mask_declarative_raster_image_and_content_image() {
    use image::{ImageEncoder, codecs::png::PngEncoder};

    let encode_png = |w: u32, h: u32, rgba: &[u8]| -> Vec<u8> {
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(rgba, w, h, image::ExtendedColorType::Rgba8)
            .expect("encode png");
        out
    };

    let mut red_rgba = vec![0u8; 32 * 32 * 4];
    for px in red_rgba.as_chunks_mut::<4>().0 {
        *px = [255, 0, 0, 255];
    }
    let content_png = encode_png(32, 32, &red_rgba);
    let mask_png = encode_png(64, 64, &circle_alpha_pixels(64, 24.0));

    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(64, 64)))
        .expect("headless context");

    let root = View::new()
        .style(Style::new().size(64.0, 64.0))
        .raster_image(content_png)
        .texture_mask_image(mask_png);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(64.0, 64.0).expect("layout");
    ctx.resolve_images(&mut tree, 1.0);

    let frame = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render declarative mask");
    let center = pixel_at(&frame, 64, 32, 32);
    let corner = pixel_at(&frame, 64, 4, 4);
    assert!(
        center[0] > 230 && center[1] < 15,
        "center of declarative raster image + mask should be red, got {center:?}"
    );
    assert!(
        corner[0] < 15 && corner[1] < 15 && corner[2] < 15,
        "corner should be masked out to black, got {corner:?}"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn texture_mask_live_texture_update_invalidates_cache_and_damage() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(64, 64)))
        .expect("headless context");
    let opaque = vec![255u8; 16 * 16 * 4];
    let transparent = vec![0u8; 16 * 16 * 4];
    let mask_tex = load_rgba_mask(&mut ctx, 16, 16, &opaque, "live-mask");

    let root = View::new()
        .style(Style::new().size(64.0, 64.0).background(Color::RED))
        .texture_mask(mask_tex);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(64.0, 64.0).expect("layout");

    let frame1 = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render opaque mask");
    assert!(
        pixel_at(&frame1, 64, 32, 32)[0] > 230,
        "frame 1 center must be red"
    );

    // Update mask texture pixels in place -> must bust LayerFilterCache + DamageTracker.
    ctx.textures()
        .update(ctx.queue(), mask_tex, &transparent)
        .expect("update mask texture");
    let frame2 = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render transparent mask");
    let px2 = pixel_at(&frame2, 64, 32, 32);
    assert!(
        px2[0] < 10 && px2[1] < 10 && px2[2] < 10,
        "frame 2 center must turn black after in-place mask texture update, got {px2:?}"
    );
}
