//! On-demand font fallback's swap.
//!
//! The web fallback path is: text shapes to `.notdef` tofu → a WOFF2 slice
//! arrives → `load_font` invalidates shaped state → the same text reshapes
//! with real glyphs. These tests check both halves of that swap using the
//! checked-in gstatic slice (`tests/fixtures/fonts/`, OFL) instead of the
//! network — the exact bytes the browser path would fetch — in the shaping
//! the compositor's own text renderer does and in the pixels it draws. The
//! renders go to review (`lumina::testing::capture`).
//!
//! The compositor's font database is reduced to bundled Inter first, so
//! the "before" state is deterministic on any host: native test machines
//! have system CJK fonts that WASM does not.

use crate::common::frame::Frame;
use lumina::api::Color;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::backend::pipelines::PipelineSet;
use lumina::compositor::{Compositor, RenderRequest};

const TEST_WIDTH: u32 = 420;
const TEST_HEIGHT: u32 = 160;
const TEXT: &str = "Fine: 囹圄 100";
const SIZE: f32 = 32.0;
const X: f32 = 24.0;

/// The bytes of `TEXT` the two Han codepoints take.
const HAN: std::ops::Range<usize> = 6..12;

/// A real fonts.gstatic.com WOFF2 slice of Noto Sans SC covering U+56F9
/// '囹' and U+5704 '圄' among ~140 Han codepoints.
const NOTO_SC_SUBSET_WOFF2: &[u8] = include_bytes!("../fixtures/fonts/noto-sans-sc-subset.woff2");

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

fn render(compositor: &mut Compositor, ctx: &HeadlessContext) -> Frame {
    compositor
        .text(TEXT)
        .at(X, 56.0)
        .size(SIZE)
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
        texture_binding_view_dimension: None,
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
            RenderRequest::new(
                &mut encoder,
                &view,
                &[],
                wgpu::Color {
                    r: 0.09,
                    g: 0.10,
                    b: 0.12,
                    a: 1.0,
                },
                0.0,
            ),
        )
        .expect("Render failed");

    let readback =
        lumina::backend::readback::TextureReadback::new(ctx.device(), TEST_WIDTH, TEST_HEIGHT)
            .expect("readback");
    let mut copy_encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Font Fallback Readback Encoder"),
        });
    readback.copy_texture_to_buffer(&mut copy_encoder, &texture);
    ctx.queue()
        .submit([encoder.finish(), copy_encoder.finish()]);

    let pixels = readback
        .read_pixels_blocking(ctx.device())
        .expect("Readback failed");
    Frame::new(pixels, TEST_WIDTH, TEST_HEIGHT)
}

/// One glyph `TEXT` shapes to with the compositor's fonts.
struct Shaped {
    /// The bytes of `TEXT` it draws.
    bytes: std::ops::Range<usize>,
    glyph_id: u16,
    family: String,
    /// Its advance's left edge and width, in px from the text's origin.
    x: f32,
    width: f32,
}

fn shaped(compositor: &mut Compositor) -> Vec<Shaped> {
    let text_renderer = compositor
        .text_renderer_mut()
        .expect("text support enabled");
    let buffer = text_renderer.create_buffer(TEXT, SIZE, SIZE * 1.2);
    let db = text_renderer.font_system_mut().db();
    buffer
        .layout_runs()
        .flat_map(|run| run.glyphs.iter())
        .map(|glyph| Shaped {
            bytes: glyph.start..glyph.end,
            glyph_id: glyph.glyph_id,
            family: db
                .face(glyph.font_id)
                .and_then(|face| face.families.first())
                .map(|(name, _)| name.clone())
                .unwrap_or_default(),
            x: glyph.x,
            width: glyph.w,
        })
        .collect()
}

/// Whether `frame` has ink in the columns `[x, x + width)` from the text's
/// origin, on any row.
fn inked(frame: &Frame, x: f32, width: f32) -> bool {
    let background = frame.at(0, 0);
    let columns = (X + x).floor() as u32..(X + x + width).ceil() as u32;
    columns
        .flat_map(|x| (0..TEST_HEIGHT).map(move |y| (x, y)))
        .any(|(x, y)| frame.at(x, y) != background)
}

/// Before: only Inter is loaded, so the Han codepoints shape to `.notdef`
/// and draw tofu boxes. After: the WOFF2 slice loads through the same
/// `load_font` path the web loader uses, shaped state is invalidated, and the
/// identical queue call shapes them from Noto Sans SC and draws real glyphs,
/// leaving the Latin before them as it was.
#[test]
#[ignore = "requires GPU backend"]
fn fallback_swaps_tofu_for_glyphs() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut compositor = Compositor::builder()
        .size(TEST_WIDTH, TEST_HEIGHT)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .bundled_fonts_only()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");
    reduce_to_bundled_inter(&mut compositor);

    let before = render(&mut compositor, &ctx);
    before.capture("font_fallback/swap_before_tofu");
    let tofu = shaped(&mut compositor);
    let han = |glyphs: &[Shaped]| -> Vec<(u16, String, f32, f32)> {
        glyphs
            .iter()
            .filter(|glyph| HAN.contains(&glyph.bytes.start))
            .map(|glyph| (glyph.glyph_id, glyph.family.clone(), glyph.x, glyph.width))
            .collect()
    };
    let before_han = han(&tofu);
    assert_eq!(before_han.len(), 2, "two Han codepoints, two glyphs");
    for &(glyph_id, ref family, x, width) in &before_han {
        assert_eq!(
            (glyph_id, family.as_str()),
            (0, "Inter"),
            "with only Inter loaded a Han codepoint shapes to Inter's .notdef"
        );
        assert!(inked(&before, x, width), "the .notdef draws a box at {x}");
    }

    let loaded = compositor
        .load_font(NOTO_SC_SUBSET_WOFF2)
        .expect("text enabled");
    assert!(loaded, "the WOFF2 fixture must decompress and load");

    let after = render(&mut compositor, &ctx);
    after.capture("font_fallback/swap_after_glyphs");
    let after_han = han(&shaped(&mut compositor));
    assert_eq!(after_han.len(), 2, "two Han codepoints, two glyphs");
    for &(glyph_id, ref family, x, width) in &after_han {
        assert!(
            glyph_id != 0 && family.starts_with("Noto Sans SC"),
            "after the slice loads a Han codepoint shapes from it: glyph {glyph_id} of {family}"
        );
        assert!(inked(&after, x, width), "the glyph at {x} draws");
    }
    assert_ne!(
        after_han[0].0, after_han[1].0,
        "囹 and 圄 are distinct glyphs"
    );

    // The Latin before the Han keeps its glyphs: every column up to the first
    // Han advance draws as it did, lowered by whole pixels at most, as the
    // CJK face's taller ascent may lower the line's baseline.
    let han_left = (X + before_han[0].2.min(after_han[0].2)).floor() as u32;
    let lowered = (0..8).find(|&dy| {
        (0..TEST_HEIGHT - dy)
            .flat_map(|y| (0..han_left).map(move |x| (x, y)))
            .all(|(x, y)| before.at(x, y) == after.at(x, y + dy))
    });
    assert!(
        lowered.is_some(),
        "\"Fine:\" draws the glyphs it drew before the font loaded"
    );
    let han_right = (X + after_han[1].2 + after_han[1].3).ceil() as u32;
    let swapped = before
        .coordinates()
        .filter(|&(x, _)| (han_left..han_right).contains(&x))
        .any(|(x, y)| before.at(x, y) != after.at(x, y));
    assert!(
        swapped,
        "the Han advances draw differently once their font loads"
    );
}
