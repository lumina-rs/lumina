//! Glass comparison golden tests with Apple-style background content.
//!
//! Recreates the reference background from Apple's LiquidGlassPlayground:
//! - "Background Content" title
//! - "Photos Music Mail" labels
//! - Five colored rounded-rect cards (A-E)
//! - Four colored circles
//! - Lorem ipsum paragraph
//! - Barcode-like vertical stripes
//!
//! Glass panels overlay this content with "Test123" centered on the glass,
//! allowing direct visual comparison against Apple's implementation.

use lumina::api::Color;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::backend::pipelines::PipelineSet;
use lumina::compositor::Compositor;
use lumina::{ColorScheme, GlassVariant, Radius};
use lumina::{Material, Quad, Style};

use crate::common::save_png;

const W: u32 = 600;
const H: u32 = 800;
/// Directory for inspection dumps of rendered output (gitignored build artifact).
const DEBUG_DIR: &str = "target/golden-debug/glass_comparison";

fn save_image(name: &str, pixels: &[u8]) {
    let path = format!("{}/{}.png", DEBUG_DIR, name);
    save_png(&path, pixels, W, H);
}

/// Build the background quads that match Apple's test_background.png layout.
fn background_quads() -> Vec<Quad> {
    let mut quads = Vec::new();

    // White background
    quads.push(
        Quad::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(Color::WHITE),
    );

    // === Cards A-E: 60x60, cornerRadius 8 (matches Apple DraggableLab) ===
    let card_colors = [
        Color::srgb(1.0, 0.23, 0.19),  // .red
        Color::srgb(0.20, 0.78, 0.35), // .green
        Color::srgb(0.0, 0.48, 1.0),   // .blue
        Color::srgb(1.0, 0.58, 0.0),   // .orange
        Color::srgb(0.69, 0.32, 0.87), // .purple
    ];
    let card_w = 60.0;
    let card_gap = 12.0;
    let total_cards_w = 5.0 * card_w + 4.0 * card_gap;
    let card_start_x = (W as f32 - total_cards_w) / 2.0;
    let card_y = 250.0;

    for (i, color) in card_colors.iter().enumerate() {
        let x = card_start_x + i as f32 * (card_w + card_gap);
        quads.push(
            Quad::new()
                .at(x, card_y)
                .size(card_w, card_w)
                .color(*color)
                .corner_radius(8.0),
        );
    }

    // === Four colored circles: 40x40, spacing 20 ===
    let circle_colors = [
        Color::srgb(1.0, 0.80, 0.0),   // .yellow
        Color::srgb(0.0, 0.78, 0.75),  // .mint
        Color::srgb(0.20, 0.68, 0.90), // .cyan
        Color::srgb(0.19, 0.69, 0.78), // .teal
    ];
    let circle_d = 40.0;
    let circle_gap = 20.0;
    let total_circles_w = 4.0 * circle_d + 3.0 * circle_gap;
    let circle_start_x = (W as f32 - total_circles_w) / 2.0;
    let circle_y = card_y + card_w + 24.0;

    for (i, color) in circle_colors.iter().enumerate() {
        let x = circle_start_x + i as f32 * (circle_d + circle_gap);
        quads.push(
            Quad::new()
                .at(x, circle_y)
                .size(circle_d, circle_d)
                .color(*color)
                .corner_radius(circle_d / 2.0),
        );
    }

    // === Icon circles: 28x28, spacing 16 (proxy for SF Symbols) ===
    let icon_colors = [
        Color::srgb(1.0, 0.80, 0.0),   // star - .yellow
        Color::srgb(1.0, 0.23, 0.19),  // heart - .red
        Color::srgb(1.0, 0.58, 0.0),   // bolt - .orange
        Color::srgb(0.20, 0.78, 0.35), // leaf - .green
        Color::srgb(0.0, 0.48, 1.0),   // drop - .blue
    ];
    let icon_size = 28.0;
    let icon_gap = 16.0;
    let total_icons_w = 5.0 * icon_size + 4.0 * icon_gap;
    let icon_start_x = (W as f32 - total_icons_w) / 2.0;
    // lorem ipsum at circle_y + circle_d + 24, takes ~44px, then +24 to icons
    let lorem_y = circle_y + circle_d + 24.0;
    let icon_y = lorem_y + 44.0 + 24.0;

    for (i, color) in icon_colors.iter().enumerate() {
        let x = icon_start_x + i as f32 * (icon_size + icon_gap);
        quads.push(
            Quad::new()
                .at(x, icon_y)
                .size(icon_size, icon_size)
                .color(*color)
                .corner_radius(icon_size / 2.0),
        );
    }

    // === Striped pattern: 20 alternating black/white, 8px wide, 4px gap, 80px tall ===
    let stripe_w = 8.0;
    let stripe_h = 80.0;
    let stripe_gap = 4.0;
    let num_stripes = 20;
    let total_stripes_w = num_stripes as f32 * stripe_w + (num_stripes - 1) as f32 * stripe_gap;
    let stripe_start_x = (W as f32 - total_stripes_w) / 2.0;
    let stripe_y = icon_y + icon_size + 24.0;

    for i in 0..num_stripes {
        let x = stripe_start_x + i as f32 * (stripe_w + stripe_gap);
        let color = if i % 2 == 0 {
            Color::BLACK
        } else {
            Color::WHITE
        };
        quads.push(
            Quad::new()
                .at(x, stripe_y)
                .size(stripe_w, stripe_h)
                .color(color),
        );
    }

    quads
}

/// Queue the background text labels onto the compositor.
fn queue_background_text(compositor: &mut Compositor) {
    // Title: "Background Content" (large, bold-ish, black)
    compositor
        .text("Background Content")
        .at(100.0, 40.0)
        .size(48.0)
        .color(Color::BLACK)
        .z(0.0)
        .queue();

    // Row 1: App labels "Photos  Music  Mail"
    compositor
        .text("Photos")
        .at(145.0, 155.0)
        .size(22.0)
        .color(Color::srgb(0.20, 0.45, 0.90))
        .z(0.0)
        .queue();
    compositor
        .text("Music")
        .at(265.0, 155.0)
        .size(22.0)
        .color(Color::srgb(0.90, 0.25, 0.40))
        .z(0.0)
        .queue();
    compositor
        .text("Mail")
        .at(380.0, 155.0)
        .size(22.0)
        .color(Color::srgb(0.45, 0.40, 0.85))
        .z(0.0)
        .queue();

    // Card labels (A-E, white, centered on each card)
    let card_w = 60.0;
    let card_gap = 12.0;
    let total_cards_w = 5.0 * card_w + 4.0 * card_gap;
    let card_start_x = (W as f32 - total_cards_w) / 2.0;
    let card_y = 250.0;
    let labels = ["A", "B", "C", "D", "E"];
    for (i, label) in labels.iter().enumerate() {
        let x = card_start_x + i as f32 * (card_w + card_gap) + card_w / 2.0 - 10.0;
        compositor
            .text(label)
            .at(x, card_y + 18.0)
            .size(28.0)
            .color(Color::WHITE)
            .z(0.5)
            .queue();
    }

    // Lorem ipsum paragraph (between circles and icons)
    let circle_y = card_y + card_w + 24.0;
    let circle_d = 40.0;
    let lorem_y = circle_y + circle_d + 24.0;
    compositor
        .text("Lorem ipsum dolor sit amet, consectetur adipiscing elit. Sed do")
        .at(40.0, lorem_y)
        .size(18.0)
        .color(Color::srgb(0.2, 0.2, 0.2))
        .z(0.0)
        .queue();
    compositor
        .text("eiusmod tempor incididunt ut labore et dolore magna aliqua.")
        .at(40.0, lorem_y + 22.0)
        .size(18.0)
        .color(Color::srgb(0.2, 0.2, 0.2))
        .z(0.0)
        .queue();
}

/// Render a glass comparison test: background content + glass panel + "Test123" on glass.
fn render_glass_test(name: &str, material: Material) {
    let config = HeadlessConfig::new(W, H);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut compositor = Compositor::builder()
        .size(W, H)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .max_backdrop_regions(4)
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    // Queue background text (z=0)
    queue_background_text(&mut compositor);

    // Queue "Test123" centered on the glass panel (z=2, above glass)
    let glass_x = 200.0;
    let glass_y = 340.0;
    let glass_w = 200.0;
    let glass_h = 120.0;
    // Approximate centering: "Test123" at 36px ≈ 130px wide, 26px ascent
    compositor
        .text("Test123")
        .at(
            glass_x + (glass_w - 130.0) / 2.0,
            glass_y + (glass_h - 26.0) / 2.0,
        )
        .size(36.0)
        .color(Color::BLACK)
        .z(2.0)
        .queue();

    // Build quads
    let mut quads = background_quads();

    // Glass panel (z=1, above background content)
    quads.push(
        Quad::new()
            .at(glass_x, glass_y)
            .size(glass_w, glass_h)
            .z(1.0)
            .with_style(
                Style::new()
                    .background(Color::TRANSPARENT)
                    .corner_radius(Radius::Px(60.0))
                    .with_material(material),
            ),
    );

    // Render
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Glass Comparison Test"),
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ctx.format(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Glass Comparison Encoder"),
        });

    compositor
        .render_with_auto_backdrop(
            ctx.device(),
            ctx.queue(),
            lumina::compositor::AutoBackdropRequest {
                encoder: &mut encoder,
                output: &view,
                quads: &quads,
                clear_color: wgpu::Color {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                time: 0.0,
                texture: None,
                textures: None,
                cursor: None,
                rtt_composites: None,
                foreign_composites: None,
            },
        )
        .expect("Render failed");

    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), W, H);
    let mut copy_encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Readback Encoder"),
        });
    readback.copy_texture_to_buffer(&mut copy_encoder, &texture);
    ctx.queue()
        .submit([encoder.finish(), copy_encoder.finish()]);

    let pixels = readback
        .read_pixels_blocking(ctx.device())
        .expect("Readback failed");
    save_image(name, &pixels);
    println!("Saved to {DEBUG_DIR}/{name}.png");
}

/// Glass regular over Apple-style background content with "Test123" label.
#[test]
#[ignore = "requires GPU backend"]
fn golden_glass_comparison_regular() {
    render_glass_test(
        "glass_regular",
        Material::glass(GlassVariant::Regular, ColorScheme::Light),
    );
}

/// Glass clear over Apple-style background content with "Test123" label.
#[test]
#[ignore = "requires GPU backend"]
fn golden_glass_comparison_clear() {
    render_glass_test(
        "glass_clear",
        Material::glass(GlassVariant::Clear, ColorScheme::Light),
    );
}

/// Glass regular with green tint over Apple-style background content.
#[test]
#[ignore = "requires GPU backend"]
fn golden_glass_comparison_regular_tinted() {
    render_glass_test(
        "glass_regular_tinted",
        Material::glass(GlassVariant::Regular, ColorScheme::Light)
            .glass_tint(Color::srgba(0.2, 0.7, 0.3, 0.25)),
    );
}

/// Glass clear with green tint over Apple-style background content.
#[test]
#[ignore = "requires GPU backend"]
fn golden_glass_comparison_clear_tinted() {
    render_glass_test(
        "glass_clear_tinted",
        Material::glass(GlassVariant::Clear, ColorScheme::Light)
            .glass_tint(Color::srgba(0.2, 0.7, 0.3, 0.25)),
    );
}

/// SSIM parity: auto-path vs clipped-path for regular dark glass.
///
/// Renders the same scene through both `render_with_auto_backdrop` and
/// `render_clipped_quads`, then asserts SSIM > 0.97. This validates that the
/// clipped path's backdrop blur implementation produces visually equivalent
/// output to the established auto-path.
///
/// The scene carries text — a label under the glass (part of the backdrop
/// input) and one on top of it — so the comparison covers the glyph route
/// through both paths, not just quads. A path that drops or mis-orders text
/// diverges structurally and fails the SSIM bound.
#[test]
#[ignore = "requires GPU backend"]
fn glass_parity_auto_vs_clipped() {
    use lumina::layout::ClippedQuadGroup;
    use lumina::testing::{CompositorTestHarness, compute_ssim};

    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(W, H))
        .expect("Failed to create harness");

    // The queue drains on every render, so re-queue before each path.
    fn queue_parity_text(compositor: &mut Compositor) {
        // Under the glass panel (200, 340, 200x120): blurred by the backdrop.
        compositor
            .text("Under glass")
            .at(220.0, 380.0)
            .size(28.0)
            .color(Color::BLACK)
            .z(0.5)
            .queue();
        // On top of the glass: composited after the blur.
        compositor
            .text("Test123")
            .at(235.0, 460.0)
            .size(36.0)
            .color(Color::BLACK)
            .z(2.0)
            .queue();
        // Control label away from the panel: plain main-pass text.
        compositor
            .text("Control")
            .at(40.0, 600.0)
            .size(28.0)
            .color(Color::BLACK)
            .z(0.5)
            .queue();
    }

    // Background content + glass panel with regular dark glass
    let mut quads = background_quads();
    quads.push(
        Quad::new()
            .at(200.0, 340.0)
            .size(200.0, 120.0)
            .z(1.0)
            .with_style(
                Style::new()
                    .background(Color::TRANSPARENT)
                    .corner_radius(Radius::Px(60.0))
                    .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Dark)),
            ),
    );

    // Reference: auto-backdrop path
    queue_parity_text(harness.compositor_mut());
    let auto_pixels = harness
        .render_auto_backdrop(&quads, wgpu::Color::WHITE, 0.0)
        .expect("Auto-backdrop render failed");

    // Under test: clipped path (single unclipped group)
    let groups = vec![ClippedQuadGroup {
        filter: None,
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: None,
        quads,
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
    }];
    queue_parity_text(harness.compositor_mut());
    let clipped_pixels = harness
        .render_clipped_groups(&groups, wgpu::Color::WHITE)
        .expect("Clipped render failed");

    // Save both for visual inspection
    save_image("parity_auto", &auto_pixels);
    save_image("parity_clipped", &clipped_pixels);

    // Fixture self-guard: the parity comparison can't catch text dropped on
    // BOTH sides. The control label at (40, 600) must have left dark glyph
    // pixels on the white background in each render.
    let control_glyph_pixels = |pixels: &[u8]| -> usize {
        let stride = (W * 4) as usize;
        let mut n = 0;
        for y in 595..640usize {
            for x in 35..170usize {
                let o = y * stride + x * 4;
                if pixels[o] < 100 && pixels[o + 1] < 100 && pixels[o + 2] < 100 {
                    n += 1;
                }
            }
        }
        n
    };
    let auto_glyphs = control_glyph_pixels(&auto_pixels);
    let clipped_glyphs = control_glyph_pixels(&clipped_pixels);
    assert!(
        auto_glyphs > 20 && clipped_glyphs > 20,
        "fixture must render text through both paths \
         (auto: {auto_glyphs} glyph px, clipped: {clipped_glyphs} glyph px)"
    );

    let ssim = compute_ssim(&auto_pixels, &clipped_pixels, W, H);
    println!("SSIM(auto, clipped) = {ssim:.6}");

    assert!(
        ssim > 0.97,
        "Auto-path vs clipped-path SSIM {ssim:.4} is below 0.97 threshold"
    );
}
