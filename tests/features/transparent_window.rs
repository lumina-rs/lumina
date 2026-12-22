//! GPU integration tests for transparent-window compositing (`PreMultiplied`
//! and `PostMultiplied` alpha modes, SDR and HDR tonemap) and direct
//! `wgpu::QuerySet` GPU timestamp profiling.

use lumina::backend::BlendSpace;
use lumina::{Color, HeadlessConfig, HeadlessContext, Quad, Style, View, ViewTree};

fn render_clipped_quad(
    blend_space: BlendSpace,
    alpha_mode: wgpu::CompositeAlphaMode,
    clear: wgpu::Color,
    quad_color: Color,
) -> (Vec<u8>, u32, u32) {
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(64, 64).blend_space(blend_space),
    ))
    .expect("headless GPU context");
    ctx.compositor_mut().set_surface_alpha_mode(alpha_mode);

    let root = View::new().style(Style::new().size(64.0, 64.0)).child(
        View::new().style(
            Style::new()
                .absolute()
                .left(16.0)
                .top(16.0)
                .size(32.0, 32.0)
                .background(quad_color),
        ),
    );
    let mut tree = ViewTree::new(root).expect("view tree");
    tree.compute_layout(64.0, 64.0).expect("layout");

    ctx.frame(clear)
        .animated_clipped_view_tree(&tree, 1.0)
        .submit()
        .expect("submit");
    let pixels = ctx.read_pixels().expect("readback");
    (pixels, 64, 64)
}

fn pixel_at(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]]
}

#[test]
#[ignore = "requires GPU"]
fn premultiplied_and_postmultiplied_translucent_clears_and_quads_srgb() {
    // Semi-transparent white quad (a = 0.5) over transparent clear (0, 0, 0, 0)
    // in gamma (Srgb) blend space.
    let half_white = Color::srgba(1.0, 1.0, 1.0, 0.5);

    let (premult, w, _) = render_clipped_quad(
        BlendSpace::Srgb,
        wgpu::CompositeAlphaMode::PreMultiplied,
        wgpu::Color::TRANSPARENT,
        half_white,
    );
    // Outside quad: exact transparent black.
    assert_eq!(pixel_at(&premult, w, 4, 4), [0, 0, 0, 0]);
    // Inside quad: premultiplied (128, 128, 128, 128) within ±2 rounding.
    let inside_pre = pixel_at(&premult, w, 32, 32);
    for ch in inside_pre {
        assert!(
            (i32::from(ch) - 128).abs() <= 2,
            "expected premultiplied ~128, got {inside_pre:?}"
        );
    }

    // Same scene under PostMultiplied: finalize un-premultiplies to straight
    // white (255, 255, 255, 128) so the OS compositor does not double-darken.
    let (post, w, _) = render_clipped_quad(
        BlendSpace::Srgb,
        wgpu::CompositeAlphaMode::PostMultiplied,
        wgpu::Color::TRANSPARENT,
        half_white,
    );
    assert_eq!(pixel_at(&post, w, 4, 4), [0, 0, 0, 0]);
    let inside_post = pixel_at(&post, w, 32, 32);
    assert!(
        inside_post[0] >= 253 && inside_post[1] >= 253 && inside_post[2] >= 253,
        "expected straight white RGB ~255 under PostMultiplied, got {inside_post:?}"
    );
    assert!(
        (i32::from(inside_post[3]) - 128).abs() <= 2,
        "expected alpha ~128 under PostMultiplied, got {inside_post:?}"
    );
}

#[test]
#[ignore = "requires GPU"]
fn premultiplied_clear_color_scales_translucent_clear_in_linear_space() {
    // Clear to linear white at alpha = 0.5 under PreMultiplied in Linear space:
    // linear 0.5 encodes to sRGB byte ~188, alpha = 128.
    let half_white_clear = wgpu::Color {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 0.5,
    };
    let (premult, w, _) = render_clipped_quad(
        BlendSpace::Linear,
        wgpu::CompositeAlphaMode::PreMultiplied,
        half_white_clear,
        Color::TRANSPARENT,
    );
    let corner = pixel_at(&premult, w, 4, 4);
    for ch in &corner[..3] {
        assert!(
            (i32::from(*ch) - 188).abs() <= 3,
            "expected sRGB(0.5) ~= 188 premultiplied linear clear, got {corner:?}"
        );
    }
    assert!(
        (i32::from(corner[3]) - 128).abs() <= 2,
        "expected alpha ~128, got {corner:?}"
    );
}

#[cfg(feature = "hdr")]
#[test]
#[ignore = "requires GPU"]
fn hdr_tonemap_preserves_alpha_and_chromaticity_on_transparent_targets() {
    use lumina::api::{DisplayTarget, HdrConfig, ToneMapOperator};
    use lumina::backend::{HdrResolve, render_targets::RenderTarget};

    let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(32, 32)))
        .expect("headless GPU context");
    let device = ctx.device();
    let queue = ctx.queue();

    // Build an Rgba16Float scene cleared to transparent, with a 50%-alpha
    // premultiplied linear-white quad (stored as (0.5, 0.5, 0.5, 0.5)).
    let scene = RenderTarget::new(
        device,
        32,
        32,
        wgpu::TextureFormat::Rgba16Float,
        Some("hdr"),
    )
    .expect("hdr scene");
    let target = RenderTarget::new(
        device,
        32,
        32,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        Some("sdr"),
    )
    .expect("sdr target");

    // First verify PreMultiplied vs PostMultiplied with ACES Filmic on a
    // half-alpha pixel: straight linear white (1.0) under ACES maps to ~0.804,
    // so PostMultiplied writes sRGB(0.804) ≈ 232 while PreMultiplied writes
    // sRGB(0.804 * 0.5 = 0.402) ≈ 170 (NOT sRGB(ACES(0.5)) ≈ 187).
    let run_mode = |mode: wgpu::CompositeAlphaMode| -> [u8; 4] {
        let mut resolve = HdrResolve::new(
            device,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            DisplayTarget::sdr(),
            HdrConfig {
                operator: ToneMapOperator::AcesFilmic,
                ..Default::default()
            },
        );
        resolve.set_alpha_mode(mode);

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("hdr transparent test"),
        });
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clear half-white premult"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &scene.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.5,
                            g: 0.5,
                            b: 0.5,
                            a: 0.5,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        resolve
            .encode(&mut encoder, device, &scene, &target.view)
            .expect("hdr resolve");
        queue.submit(std::iter::once(encoder.finish()));

        let readback =
            lumina::backend::readback::TextureReadback::new(device, 32, 32).expect("readback");
        let mut copy_enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("copy sdr"),
        });
        readback.copy_texture_to_buffer(&mut copy_enc, &target.texture);
        queue.submit(std::iter::once(copy_enc.finish()));
        let pixels = readback.read_pixels_blocking(device).expect("pixels");
        pixel_at(&pixels, 32, 16, 16)
    };

    let post = run_mode(wgpu::CompositeAlphaMode::PostMultiplied);
    let premult = run_mode(wgpu::CompositeAlphaMode::PreMultiplied);

    // ACES(1.0) ≈ 0.8038 -> sRGB ≈ 232
    assert!(
        (i32::from(post[0]) - 232).abs() <= 4 && (i32::from(post[3]) - 128).abs() <= 2,
        "PostMultiplied ACES(1.0) at a=0.5 should be ~(232, 232, 232, 128), got {post:?}"
    );
    // ACES(1.0) * 0.5 ≈ 0.4019 -> sRGB ≈ 170
    assert!(
        (i32::from(premult[0]) - 170).abs() <= 4 && (i32::from(premult[3]) - 128).abs() <= 2,
        "PreMultiplied ACES(1.0)*0.5 at a=0.5 should be ~(170, 170, 170, 128), got {premult:?}"
    );
}

#[cfg(feature = "gpu-profiler")]
#[test]
#[ignore = "requires GPU"]
fn direct_queryset_gpu_timestamps_read_back_pass_durations() {
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(64, 64).with_gpu_timestamps(true),
    ))
    .expect("headless GPU context");
    if !ctx.compositor().has_gpu_profiling() {
        // Software adapters without TIMESTAMP_QUERY degrade gracefully.
        return;
    }

    let quad = Quad::new()
        .at(0.0, 0.0)
        .size(64.0, 64.0)
        .background(Color::RED);
    let mut saw_timing = None;
    for _ in 0..8 {
        ctx.frame(wgpu::Color::BLACK)
            .quads(std::slice::from_ref(&quad))
            .submit()
            .expect("submit");
        let _ = ctx.device().poll(wgpu::PollType::wait_indefinitely());
        if let Some(timing) = ctx.compositor().gpu_frame_timing() {
            saw_timing = Some(timing);
            break;
        }
    }

    let timing = saw_timing.expect("expected GPU timestamp readback within 8 frames");
    assert!(
        !timing.passes.is_empty(),
        "expected at least one timed render pass"
    );
    assert!(
        timing.gpu_total_us > 0.0,
        "expected positive GPU duration, got {}",
        timing.gpu_total_us
    );
}
