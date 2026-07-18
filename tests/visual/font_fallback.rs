//! Golden image tests for on-demand font fallback's swap behavior.
//!
//! The web fallback path is: text shapes to `.notdef` tofu → a WOFF2 slice
//! arrives → `load_font` invalidates shaped state → the same text reshapes
//! with real glyphs. These goldens pin both halves of that swap using the
//! checked-in gstatic slice (`tests/fixtures/fonts/`, OFL) instead of the
//! network — the exact bytes the browser path would fetch.
//!
//! The compositor's font database is reduced to bundled Inter first, so
//! the "before" state is deterministic on any host: native test machines
//! have system CJK fonts that WASM does not.

use lumina::api::Color;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::backend::pipelines::PipelineSet;
use lumina::compositor::{Compositor, RenderRequest};

use lumina::testing::GoldenTest;

const TEST_WIDTH: u32 = 420;
const TEST_HEIGHT: u32 = 160;
const GOLDEN_DIR: &str = "tests/golden/font_fallback";

/// A real fonts.gstatic.com WOFF2 slice of Noto Sans SC covering U+56F9
/// '囹' and U+5704 '圄' among ~140 Han codepoints.
const NOTO_SC_SUBSET_WOFF2: &[u8] = include_bytes!("../fixtures/fonts/noto-sans-sc-subset.woff2");

fn compare_golden(name: &str, pixels: &[u8], width: u32, height: u32) {
    let result = GoldenTest::new(GOLDEN_DIR)
        .with_tolerance(2)
        .with_create_if_missing(std::env::var("UPDATE_GOLDEN").is_ok())
        .compare(name, pixels, width, height)
        .expect("golden comparison failed");
    assert!(
        result.matches,
        "{name}: visual regression — {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// Strips every non-Inter face from the compositor's font database,
/// reproducing the WASM starting state (bundled fonts only) on a native
/// host whose system fonts would otherwise cover CJK.
fn reduce_to_bundled_inter(compositor: &mut Compositor) {
    let text_renderer = compositor
        .text_renderer_mut()
        .expect("text support enabled");
    let db = text_renderer.font_system_mut().db_mut();
    let foreign: Vec<_> = db
        .faces()
        .filter(|face| face.families.iter().all(|(name, _)| name != "Inter"))
        .map(|face| face.id)
        .collect();
    for id in foreign {
        db.remove_face(id);
    }
    text_renderer.rebuild_known_families();
    text_renderer.clear_buffer_cache();
}

fn render(compositor: &mut Compositor, ctx: &HeadlessContext) -> Vec<u8> {
    compositor
        .text("Fine: 囹圄 100")
        .at(24.0, 56.0)
        .size(32.0)
        .color(Color::WHITE)
        .queue();

    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Font Fallback Swap Test"),
        size: wgpu::Extent3d {
            width: TEST_WIDTH,
            height: TEST_HEIGHT,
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
            label: Some("Font Fallback Swap Encoder"),
        });

    compositor
        .render(
            ctx.device(),
            ctx.queue(),
            RenderRequest {
                encoder: &mut encoder,
                output: &view,
                quads: &[],
                clear_color: wgpu::Color {
                    r: 0.09,
                    g: 0.10,
                    b: 0.12,
                    a: 1.0,
                },
                time: 0.0,
                damage: None,
                texture: None,
                textures: None,
                backdrop: None,
                cursor: None,
            },
        )
        .expect("Render failed");

    let readback =
        lumina::backend::readback::TextureReadback::new(ctx.device(), TEST_WIDTH, TEST_HEIGHT);
    let mut copy_encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Font Fallback Readback Encoder"),
        });
    readback.copy_texture_to_buffer(&mut copy_encoder, &texture);
    ctx.queue()
        .submit([encoder.finish(), copy_encoder.finish()]);

    readback
        .read_pixels_blocking(ctx.device())
        .expect("Readback failed")
}

/// Before: only Inter is loaded, so the Han codepoints render as `.notdef`
/// tofu. After: the WOFF2 slice loads through the same `load_font` path the
/// web loader uses, shaped state is invalidated, and the identical queue
/// call renders real glyphs. One test so the two baselines can never drift
/// apart in setup.
#[test]
#[ignore = "requires GPU backend"]
fn golden_fallback_swap_tofu_then_glyphs() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut compositor = Compositor::builder()
        .size(TEST_WIDTH, TEST_HEIGHT)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");
    reduce_to_bundled_inter(&mut compositor);

    let before = render(&mut compositor, &ctx);
    compare_golden("swap_before_tofu", &before, TEST_WIDTH, TEST_HEIGHT);

    let loaded = compositor
        .load_font(NOTO_SC_SUBSET_WOFF2)
        .expect("text enabled");
    assert!(loaded, "the WOFF2 fixture must decompress and load");

    let after = render(&mut compositor, &ctx);
    compare_golden("swap_after_glyphs", &after, TEST_WIDTH, TEST_HEIGHT);

    assert_ne!(
        before, after,
        "loading CJK coverage must visibly change the render"
    );
}
