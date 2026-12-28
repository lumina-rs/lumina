//! Host-embedded rendering tests (Parts A & B):
//! - Part A: [`PlatformBackend`] + `WindowDriver` routing for cursor, IME,
//!   resize negotiation, screen origin, and redraw wakeups through [`Renderer`].
//! - Part B: [`SharedGpuResources`] pipeline and glyph-atlas sharing across
//!   16 compositors on one device, byte-identical output vs. independent
//!   compositors, single-encoder multi-compositor batching (mixed sizes and
//!   HiDPI scales), format-mismatch rejection, and synchronized dynamic font
//!   loading.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use lumina::api::{Color, CursorStyle, EventResult, PlatformOutput, Position, Style, View};
use lumina::backend::{
    PlatformBackend, PlatformCapabilities, PlatformOutputReport, RedrawWaker, RenderTarget,
    TextureReadback,
};
use lumina::compositor::{Compositor, CompositorError, SharedGpuResources};
use lumina::layout::{InteractionContext, Rect, ViewTree};
use lumina::{
    HeadlessConfig, HeadlessContext, Pipeline, PipelineSet, Radius, Renderer, RendererConfig,
};

const CLEAR: Color = Color::rgb(15, 20, 31);

// ============================================================================
// Part A: PlatformBackend + Renderer integration tests
// ============================================================================

#[derive(Default)]
struct MockHostState {
    redraws: AtomicU32,
    waker_calls: AtomicU32,
    resize_requests: Mutex<Vec<(f32, f32)>>,
    applied_outputs: Mutex<Vec<PlatformOutput>>,
}

struct MockHostBackend {
    size: (u32, u32),
    scale: f64,
    position: Option<(i32, i32)>,
    accept_resize: bool,
    report: PlatformOutputReport,
    capabilities: PlatformCapabilities,
    state: Arc<MockHostState>,
}

impl MockHostBackend {
    fn new(state: Arc<MockHostState>) -> Self {
        Self {
            size: (800, 600),
            scale: 2.0,
            position: Some((120, 80)),
            accept_resize: true,
            report: PlatformOutputReport::FULL,
            capabilities: PlatformCapabilities::all().with_accessibility(false),
            state,
        }
    }
}

impl PlatformBackend for MockHostBackend {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn scale_factor(&self) -> f64 {
        self.scale
    }

    fn request_redraw(&self) {
        self.state.redraws.fetch_add(1, Ordering::Relaxed);
    }

    fn position(&self) -> Option<(i32, i32)> {
        self.position
    }

    fn request_inner_size(&self, width: f32, height: f32) -> bool {
        self.state
            .resize_requests
            .lock()
            .unwrap()
            .push((width, height));
        self.accept_resize
    }

    fn apply_platform_output(&mut self, output: &PlatformOutput) -> PlatformOutputReport {
        self.state
            .applied_outputs
            .lock()
            .unwrap()
            .push(output.clone());
        self.report
    }

    fn redraw_waker(&self) -> Option<RedrawWaker> {
        let state = Arc::clone(&self.state);
        Some(Arc::new(move || {
            state.waker_calls.fetch_add(1, Ordering::Relaxed);
        }))
    }

    fn capabilities(&self) -> PlatformCapabilities {
        self.capabilities
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn platform_backend_routes_cursor_ime_resize_origin_and_redraw() {
    let mut renderer = pollster::block_on(Renderer::new_headless(
        400,
        300,
        1.0,
        RendererConfig::default(),
    ))
    .expect("headless renderer");

    // Before attaching a backend or winit window, capabilities and window
    // queries report non-support honestly.
    assert_eq!(
        renderer.platform_capabilities(),
        PlatformCapabilities::none()
    );
    assert_eq!(renderer.window_content_origin(), None);
    assert!(!renderer.request_inner_size(640.0, 480.0));
    assert!(!renderer.is_in_live_resize());
    assert!(!renderer.is_transactional_present());
    assert!(!renderer.set_transactional_present(true));
    assert!(!renderer.sync_live_resize());
    assert!(renderer.platform_backend().is_none());

    let state = Arc::new(MockHostState::default());
    renderer.set_platform_backend(Box::new(MockHostBackend::new(Arc::clone(&state))));

    assert!(renderer.platform_backend().is_some());
    assert_eq!(renderer.scale_factor(), 2.0);
    assert_eq!(
        renderer.platform_capabilities(),
        PlatformCapabilities::all().with_accessibility(false)
    );
    assert_eq!(
        renderer.window_content_origin(),
        Some((120, 80, 800, 600, 2.0))
    );

    // Resize negotiation forwards valid finite sizes and rejects invalid ones.
    assert!(renderer.request_inner_size(640.0, 480.0));
    assert!(!renderer.request_inner_size(0.0, 480.0));
    assert!(!renderer.request_inner_size(-10.0, 480.0));
    assert!(!renderer.request_inner_size(f32::NAN, 480.0));
    assert_eq!(*state.resize_requests.lock().unwrap(), vec![(640.0, 480.0)]);

    // Screenshot requests wake the host loop via PlatformBackend::request_redraw.
    let redraws_before = state.redraws.load(Ordering::Relaxed);
    renderer.request_screenshot();
    assert_eq!(
        state.redraws.load(Ordering::Relaxed),
        redraws_before + 1,
        "request_screenshot must wake the attached PlatformBackend"
    );

    // Cursor + IME output reaches the backend with edge detection.
    let mut pointer_out = PlatformOutput::default();
    pointer_out.cursor = Some(CursorStyle::Pointer);
    pointer_out.ime_allowed = false;
    renderer.apply_platform_output(&pointer_out);
    renderer.apply_platform_output(&pointer_out);
    assert_eq!(
        state.applied_outputs.lock().unwrap().len(),
        1,
        "duplicate unchanged PlatformOutput must be edge-detected"
    );

    let mut ime_out = PlatformOutput::default();
    ime_out.cursor = Some(CursorStyle::Text);
    ime_out.ime_allowed = true;
    ime_out.ime_cursor_rect = Some(Rect::new(42.0, 18.0, 2.0, 16.0));
    renderer.apply_platform_output(&ime_out);
    renderer.apply_platform_output(&ime_out);
    {
        let recorded = state.applied_outputs.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0].cursor, Some(CursorStyle::Pointer));
        assert_eq!(recorded[1].cursor, Some(CursorStyle::Text));
        assert!(recorded[1].ime_allowed);
        assert_eq!(
            recorded[1].ime_cursor_rect,
            Some(Rect::new(42.0, 18.0, 2.0, 16.0))
        );
    }

    // Driving a real ViewTree via sync_platform_output forwards focused IME state.
    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(
            View::new()
                .key("host-input")
                .style(
                    Style::new()
                        .width(200.0)
                        .height(36.0)
                        .cursor(CursorStyle::Text),
                )
                .focusable(true)
                .on_ime(|_| EventResult::Consume),
        );
    let mut tree = ViewTree::new(root).expect("view tree");
    renderer
        .layout_view_tree(&mut tree, 400.0, 300.0, 0.0)
        .expect("layout view tree");
    renderer
        .interaction_state_mut()
        .set_focused(Some("host-input"));
    renderer.sync_platform_output(&tree);
    let last = state
        .applied_outputs
        .lock()
        .unwrap()
        .last()
        .cloned()
        .expect("output applied");
    assert!(
        last.ime_allowed,
        "focused IME view should enable IME on the attached PlatformBackend"
    );
}

// ============================================================================
// Part B: SharedGpuResources tests
// ============================================================================

fn render_compositor_to_rgba(
    compositor: &mut Compositor,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    index: usize,
) -> Vec<u8> {
    let target = RenderTarget::new(device, width, height, format, Some("Shared Test Target"))
        .expect("render target");

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Shared Test Encoder"),
    });
    encode_panel_into(compositor, &mut encoder, &target.view, width, height, index);

    let readback = TextureReadback::new(device, width, height).expect("readback");
    readback.copy_texture_to_buffer(&mut encoder, &target.texture);
    queue.submit([encoder.finish()]);
    readback.read_pixels_blocking(device).expect("read pixels")
}

fn encode_panel_into(
    compositor: &mut Compositor,
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    width: u32,
    height: u32,
    index: usize,
) {
    let scale = compositor.scale_factor();
    let logical_w = width as f32 / scale;
    let logical_h = height as f32 / scale;
    let hue = (index as f32 + 1.0) / 17.0;
    let label = format!("Panel #{index:02} — ABCxyz 0123");

    #[cfg_attr(not(feature = "text-sdf"), allow(unused_mut))]
    let mut root = View::new()
        .style(
            Style::new()
                .width(logical_w)
                .height(logical_h)
                .background(CLEAR),
        )
        .child(
            View::new().style(
                Style::new()
                    .position(Position::Absolute)
                    .left(8.0)
                    .top(8.0)
                    .width((logical_w - 16.0).max(16.0))
                    .height(26.0)
                    .corner_radius(Radius::Px(8.0))
                    .background(Color::srgb(0.15 + 0.5 * hue, 0.25, 0.75 - 0.4 * hue)),
            ),
        )
        .child(
            View::new()
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(12.0)
                        .top(40.0)
                        .width((logical_w - 24.0).max(16.0))
                        .height(28.0)
                        .corner_radius(Radius::Px(6.0))
                        .background(Color::srgb(0.14, 0.17, 0.24))
                        .text_color(Color::WHITE),
                )
                .text(label.clone())
                .font_size(14.0),
        );
    #[cfg(feature = "text-sdf")]
    {
        root = root.child(
            View::new()
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(12.0)
                        .top(72.0)
                        .width((logical_w - 24.0).max(16.0))
                        .height(24.0)
                        .text_color(Color::srgb(0.85, 0.92, 1.0)),
                )
                .text(format!("SDF {label}"))
                .font_size(13.0)
                .text_scalable(),
        );
    }

    let mut tree = ViewTree::new(root).expect("tree");
    if let Some(measurer) = compositor.text_renderer_mut() {
        tree.compute_layout_with_text(logical_w, logical_h, measurer)
            .expect("layout");
    } else {
        tree.compute_layout(logical_w, logical_h).expect("layout");
    }

    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 1.0);
    #[cfg(feature = "text")]
    compositor.queue_positioned_text(scene.text);
    compositor
        .render_clipped_quads(
            encoder,
            view,
            &scene.quad_groups,
            Some(CLEAR),
            0.0,
            None,
            tree.rebuild_counter(),
            &scene.scroll_containers,
            &[],
            false,
            None,
        )
        .expect("render clipped quads");
}

#[test]
#[ignore = "requires GPU backend"]
fn shared_gpu_resources_rejects_mismatched_surface_format() {
    let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(128, 128)))
        .expect("headless context");
    let device = ctx.device_arc();
    let queue = ctx.queue_arc();

    let shared = SharedGpuResources::builder()
        .skip_prewarm()
        .bundled_fonts_only()
        .build(
            device.clone(),
            queue.clone(),
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );

    let err = match Compositor::builder().size(128, 128).shared(&shared).build(
        device,
        queue,
        wgpu::TextureFormat::Bgra8UnormSrgb,
    ) {
        Ok(_) => panic!("mismatched format must return Err"),
        Err(err) => err,
    };
    assert!(
        matches!(
            err,
            CompositorError::IncompatibleSharedFormat {
                shared: wgpu::TextureFormat::Rgba8UnormSrgb,
                requested: wgpu::TextureFormat::Bgra8UnormSrgb,
            }
        ),
        "expected IncompatibleSharedFormat, got {err:?}"
    );
}

/// Asserts `actual` and `expected` RGBA8 buffers match.
///
/// Quads and rasterized text are byte-identical. When `text-sdf` is enabled,
/// MTSDF bilinear sampling across different shelf positions in a shared vs.
/// fresh 2048×2048 atlas can round a handful of antialiased edge texels by
/// 1 LSB due to 1-ULP float32 texture-coordinate differences; allow at most
/// `max_lsb_1_pixels` pixels differing by `<= 1` per channel, zero pixels
/// differing by `> 1`.
fn assert_renders_match(label: &str, width: u32, height: u32, actual: &[u8], expected: &[u8]) {
    assert_eq!(
        actual.len(),
        expected.len(),
        "{label}: buffer length mismatch"
    );
    let mut diff_count = 0usize;
    let mut max_delta = 0u8;
    let mut first_diffs = Vec::new();
    for p in 0..(width as usize * height as usize) {
        let a = &actual[p * 4..p * 4 + 4];
        let b = &expected[p * 4..p * 4 + 4];
        if a != b {
            diff_count += 1;
            for c in 0..4 {
                max_delta = max_delta.max(a[c].abs_diff(b[c]));
            }
            if first_diffs.len() < 8 {
                first_diffs.push((
                    p % width as usize,
                    p / width as usize,
                    [a[0], a[1], a[2], a[3]],
                    [b[0], b[1], b[2], b[3]],
                ));
            }
        }
    }
    #[cfg(feature = "text-sdf")]
    let (allowed_delta, allowed_pixels) = (1u8, ((width * height) as usize / 500).max(16));
    #[cfg(not(feature = "text-sdf"))]
    let (allowed_delta, allowed_pixels) = (0u8, 0usize);

    assert!(
        max_delta <= allowed_delta && diff_count <= allowed_pixels,
        "{label} drifted: {diff_count} differing pixels (limit {allowed_pixels}), \
         max_delta={max_delta} (limit {allowed_delta}), first_diffs={first_diffs:?}"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn sixteen_shared_compositors_allocate_one_atlas_and_match_independent_renders() {
    let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(256, 128)))
        .expect("headless context");
    let device = ctx.device_arc();
    let queue = ctx.queue_arc();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let width = 220;
    let height = 110;

    // Build ONE SharedGpuResources with text eagerly initialized.
    let shared = SharedGpuResources::builder()
        .prewarm(PipelineSet::core())
        .with_text()
        .bundled_fonts_only()
        .build(device.clone(), queue.clone(), format);

    let stats_before = shared.stats();
    let initial_glyphs = shared
        .with_glyph_atlas(|atlas| atlas.stats().glyph_count)
        .expect("shared glyph atlas initialized");
    assert_eq!(initial_glyphs, 0);

    // Construct 16 compositors sharing the single pool.
    let mut shared_compositors = Vec::with_capacity(16);
    for _ in 0..16 {
        let mut comp = Compositor::builder()
            .size(width, height)
            .scale(1.0)
            .prewarm(PipelineSet::core())
            .with_text()
            .bundled_fonts_only()
            .shared(&shared)
            .build(device.clone(), queue.clone(), format)
            .expect("shared compositor");
        // Shared compositors do not expose exclusive &mut GlyphAtlas.
        assert!(comp.glyph_atlas_mut().is_none());
        shared_compositors.push(comp);
    }

    let stats_after = shared.stats();
    assert_eq!(
        stats_after.compiled_pipelines, stats_before.compiled_pipelines,
        "16 shared compositors must reuse the single compiled pipeline set"
    );
    assert_eq!(
        stats_after.shared_handles, 17,
        "1 caller handle + 16 compositors should reference the shared pool"
    );
    assert!(shared.has_pipeline(Pipeline::Sdf));
    assert!(shared.has_pipeline(Pipeline::Blit));
    assert!(shared.has_pipeline(Pipeline::Text));

    // Render all 16 shared compositors and compare against 16 independent
    // compositors rendering identical scenes.
    let mut glyphs_after_first = 0usize;
    for (i, comp) in shared_compositors.iter_mut().enumerate() {
        let shared_pixels =
            render_compositor_to_rgba(comp, &device, &queue, format, width, height, i);
        if i == 0 {
            glyphs_after_first = shared
                .with_glyph_atlas(|atlas| atlas.stats().glyph_count)
                .expect("shared glyph atlas");
            assert!(
                glyphs_after_first > 10,
                "first panel should populate shared glyph atlas, got {glyphs_after_first}"
            );
        }

        let mut independent = Compositor::builder()
            .size(width, height)
            .scale(1.0)
            .prewarm(PipelineSet::core())
            .with_text()
            .bundled_fonts_only()
            .build(device.clone(), queue.clone(), format)
            .expect("independent compositor");
        let independent_pixels =
            render_compositor_to_rgba(&mut independent, &device, &queue, format, width, height, i);

        assert_renders_match(
            &format!("shared compositor #{i}"),
            width,
            height,
            &shared_pixels,
            &independent_pixels,
        );
    }

    // Confirm panels #1..#15 reused cached glyphs from panel #0 in the single
    // shared atlas (only new digits and subpixel-x bins are added — far below
    // 16 independent atlases' `16 * glyphs_after_first` rasterizations).
    let final_glyphs = shared
        .with_glyph_atlas(|atlas| atlas.stats().glyph_count)
        .expect("shared glyph atlas");
    assert!(
        final_glyphs < glyphs_after_first * 8,
        "expected shared atlas reuse across 16 compositors: first={glyphs_after_first}, final={final_glyphs}"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn batched_multi_compositor_single_encoder_matches_independent_renders() {
    let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(256, 256)))
        .expect("headless context");
    let device = ctx.device_arc();
    let queue = ctx.queue_arc();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;

    // Mix of viewport sizes and HiDPI scales (1x + 2x) sharing one pool.
    let specs: [(u32, u32, f32); 4] = [
        (180, 110, 1.0),
        (320, 220, 2.0),
        (240, 120, 1.0),
        (280, 200, 2.0),
    ];

    let shared = SharedGpuResources::builder()
        .prewarm(PipelineSet::core())
        .with_text()
        .bundled_fonts_only()
        .build(device.clone(), queue.clone(), format);

    let mut compositors: Vec<Compositor> = specs
        .iter()
        .map(|&(w, h, scale)| {
            Compositor::builder()
                .size(w, h)
                .scale(scale)
                .prewarm(PipelineSet::core())
                .with_text()
                .bundled_fonts_only()
                .shared(&shared)
                .build(device.clone(), queue.clone(), format)
                .expect("shared compositor")
        })
        .collect();

    let targets: Vec<RenderTarget> = specs
        .iter()
        .map(|&(w, h, _)| {
            RenderTarget::new(&device, w, h, format, Some("Batch Target")).expect("target")
        })
        .collect();
    let readbacks: Vec<TextureReadback> = specs
        .iter()
        .map(|&(w, h, _)| TextureReadback::new(&device, w, h).expect("readback"))
        .collect();

    // Record ALL 4 compositors into ONE CommandEncoder inside a SharedFrameBatch.
    let batch = shared.begin_batch();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Single-Submission Multi-Compositor Encoder"),
    });
    for (i, (&(w, h, _), (comp, (target, readback)))) in specs
        .iter()
        .zip(
            compositors
                .iter_mut()
                .zip(targets.iter().zip(readbacks.iter())),
        )
        .enumerate()
    {
        encode_panel_into(comp, &mut encoder, &target.view, w, h, i + 20);
        readback.copy_texture_to_buffer(&mut encoder, &target.texture);
    }
    queue.submit([encoder.finish()]);
    drop(batch);

    // Every target must match an independently built & submitted compositor byte-for-byte.
    for (i, (&(w, h, scale), readback)) in specs.iter().zip(readbacks.iter()).enumerate() {
        let batched_pixels = readback.read_pixels_blocking(&device).expect("read pixels");
        let mut independent = Compositor::builder()
            .size(w, h)
            .scale(scale)
            .prewarm(PipelineSet::core())
            .with_text()
            .bundled_fonts_only()
            .build(device.clone(), queue.clone(), format)
            .expect("independent compositor");
        let independent_pixels =
            render_compositor_to_rgba(&mut independent, &device, &queue, format, w, h, i + 20);
        assert_renders_match(
            &format!("batched compositor #{i} ({w}x{h} @ {scale}x)"),
            w,
            h,
            &batched_pixels,
            &independent_pixels,
        );
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn shared_font_loading_stays_synchronized_across_compositors() {
    const INTER_REGULAR: &[u8] = include_bytes!("../../fonts/Inter-Regular.woff2");

    let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(128, 128)))
        .expect("headless context");
    let device = ctx.device_arc();
    let queue = ctx.queue_arc();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;

    let shared = SharedGpuResources::builder()
        .prewarm(PipelineSet::core())
        .with_text()
        .bundled_fonts_only()
        .build(device.clone(), queue.clone(), format);

    let mut c1 = Compositor::builder()
        .size(128, 128)
        .prewarm(PipelineSet::core())
        .with_text()
        .bundled_fonts_only()
        .shared(&shared)
        .build(device.clone(), queue.clone(), format)
        .expect("c1");
    let mut c2 = Compositor::builder()
        .size(128, 128)
        .prewarm(PipelineSet::core())
        .with_text()
        .bundled_fonts_only()
        .shared(&shared)
        .build(device.clone(), queue.clone(), format)
        .expect("c2");

    let faces_before = c1.text_renderer().unwrap().font_face_count();
    assert_eq!(faces_before, c2.text_renderer().unwrap().font_face_count());

    // Loading a font via c1 propagates to c2 on its next text_renderer_mut() / render.
    assert!(c1.load_font(INTER_REGULAR).expect("load via c1"));
    let faces_c1 = c1.text_renderer().unwrap().font_face_count();
    assert!(faces_c1 > faces_before);
    let faces_c2 = c2.text_renderer_mut().unwrap().font_face_count();
    assert_eq!(
        faces_c1, faces_c2,
        "sibling compositor must observe fonts from the shared collection with identical FontIds"
    );

    // Loading via SharedGpuResources::load_font also propagates to both.
    assert!(shared.load_font(INTER_REGULAR));
    let faces_c1_after = c1.text_renderer_mut().unwrap().font_face_count();
    let faces_c2_after = c2.text_renderer_mut().unwrap().font_face_count();
    assert_eq!(faces_c1_after, faces_c2_after);
    assert!(faces_c1_after > faces_c1);
}

#[test]
#[ignore = "requires GPU backend"]
fn shared_gpu_resources_shares_multi_page_atlas_across_sibling_compositors() {
    let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(400, 300)))
        .expect("headless context");
    let device = ctx.device_arc();
    let queue = ctx.queue_arc();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let width = 400;
    let height = 300;

    // One shared multi-page atlas capped at 256×256 per page so a single burst
    // spills onto page 1.
    let shared = SharedGpuResources::builder()
        .prewarm(PipelineSet::core())
        .with_text()
        .glyph_atlas_size(256)
        .glyph_atlas_max_size(256)
        .glyph_atlas_max_pages(4)
        .bundled_fonts_only()
        .build(device.clone(), queue.clone(), format);

    let mut comp_a = Compositor::builder()
        .size(width, height)
        .scale(1.0)
        .prewarm(PipelineSet::core())
        .with_text()
        .bundled_fonts_only()
        .shared(&shared)
        .build(device.clone(), queue.clone(), format)
        .expect("comp_a");
    let mut comp_b = Compositor::builder()
        .size(width, height)
        .scale(1.0)
        .prewarm(PipelineSet::core())
        .with_text()
        .bundled_fonts_only()
        .shared(&shared)
        .build(device.clone(), queue.clone(), format)
        .expect("comp_b");
    let mut reference = Compositor::builder()
        .size(width, height)
        .scale(1.0)
        .prewarm(PipelineSet::core())
        .with_text()
        .glyph_atlas_size(1024)
        .glyph_atlas_max_size(1024)
        .glyph_atlas_max_pages(1)
        .bundled_fonts_only()
        .build(device.clone(), queue.clone(), format)
        .expect("reference");

    let render_text = |comp: &mut Compositor, text: &str| -> Vec<u8> {
        let target = RenderTarget::new(&device, width, height, format, Some("Shared Multi-Page"))
            .expect("render target");
        let root = View::new()
            .style(
                Style::new()
                    .width(width as f32)
                    .height(height as f32)
                    .background(CLEAR),
            )
            .child(
                View::new()
                    .text(text)
                    .font_size(84.0)
                    .text_color(Color::WHITE)
                    .style(Style::new().position(Position::Absolute).left(4.0).top(4.0)),
            );
        let mut tree = ViewTree::new(root).expect("tree");
        let measurer = comp.text_renderer_mut().expect("text");
        tree.compute_layout_with_text(width as f32, height as f32, measurer)
            .expect("layout");
        let interaction = InteractionContext::new();
        let scene = tree.generate_clipped_scene_uncached(&interaction, 1.0);
        comp.queue_positioned_text(scene.text);

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Shared Multi-Page Encoder"),
        });
        comp.render_clipped_quads(
            &mut encoder,
            &target.view,
            &scene.quad_groups,
            Some(CLEAR),
            0.0,
            None,
            tree.rebuild_counter(),
            &scene.scroll_containers,
            &[],
            false,
            None,
        )
        .expect("render clipped quads");

        let readback = TextureReadback::new(&device, width, height).expect("readback");
        readback.copy_texture_to_buffer(&mut encoder, &target.texture);
        queue.submit([encoder.finish()]);
        readback.read_pixels_blocking(&device).expect("read pixels")
    };

    let burst = "ABCDEFGH\nIJKLMNOP\nQRSTUVWX";
    let pixels_a = render_text(&mut comp_a, burst);
    let pages_after_a = shared
        .with_glyph_atlas(|a| a.page_count())
        .expect("shared atlas");
    let glyphs_after_a = shared
        .with_glyph_atlas(|a| a.glyph_count())
        .expect("shared atlas");
    assert!(
        pages_after_a >= 2,
        "compositor A must spill shared atlas to >= 2 pages, got {pages_after_a}"
    );

    // Compositor B renders the same multi-page string from the shared atlas
    // (sampling both page 0 and page 1 without allocating more glyphs/pages).
    let pixels_b = render_text(&mut comp_b, burst);
    let pages_after_b = shared
        .with_glyph_atlas(|a| a.page_count())
        .expect("shared atlas");
    let glyphs_after_b = shared
        .with_glyph_atlas(|a| a.glyph_count())
        .expect("shared atlas");
    assert_eq!(pages_after_b, pages_after_a);
    assert_eq!(glyphs_after_b, glyphs_after_a);

    let ref_pixels = render_text(&mut reference, burst);
    assert_renders_match(
        "shared multi-page compositor A vs single-page reference",
        width,
        height,
        &pixels_a,
        &ref_pixels,
    );
    assert_renders_match(
        "shared multi-page compositor B vs single-page reference",
        width,
        height,
        &pixels_b,
        &ref_pixels,
    );
}
