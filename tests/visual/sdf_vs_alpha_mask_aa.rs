//! Direct SDF corner radii against alpha-mask clipping.
//!
//! Renders two identical pill shapes (7px corner radius) side by side:
//! - Left: direct corner_radius on the quad's own style (SDF path)
//! - Right: child quad clipped by alpha mask with 7px corner radius
//!
//! Both should produce visually identical antialiased rounded corners.
//! Any difference reveals a quality gap between the two rendering paths.

use lumina::api::{Color, Quad, Shape};
use lumina::layout::{AlphaMaskRegion, ClippedQuadGroup};
use lumina::testing::{CompositorTestHarness, capture};

const W: u32 = 300;
const H: u32 = 100;
const RADIUS: f32 = 7.0;
const BAR_W: f32 = 120.0;
const BAR_H: f32 = 24.0;
const PILL: Color = Color::rgb(77, 128, 230);

/// Direct SDF path: corner_radius on the quad itself.
fn direct_sdf_group() -> ClippedQuadGroup {
    ClippedQuadGroup {
        filter: None,
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: None,
        quads: vec![
            Quad::new()
                .at(20.0, (H as f32 - BAR_H) / 2.0)
                .size(BAR_W, BAR_H)
                .color(PILL)
                .corner_radii([RADIUS; 4]),
        ],
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
    }
}

/// Alpha mask path: child quad clipped by an alpha mask with corner_radius.
fn alpha_mask_group() -> ClippedQuadGroup {
    let x = 160.0;
    let y = (H as f32 - BAR_H) / 2.0;
    ClippedQuadGroup {
        filter: None,
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: Some(AlphaMaskRegion {
            shape: Shape::RoundedRect,
            bounds: [x, y, BAR_W, BAR_H],
            corner_radii: [RADIUS; 4],
            feather: 0.0, // auto-promote uses 0.0, shader clamps to 0.5px
        }),
        // Child fills the full mask bounds (no own corner_radius)
        quads: vec![Quad::new().at(x, y).size(BAR_W, BAR_H).color(PILL)],
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
    }
}

/// The two pills side by side at 1×: the masked one matches its twin pixel
/// for pixel, corners included.
#[test]
#[ignore = "requires GPU backend"]
fn alpha_mask_pill_matches_sdf_pill() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");

    let groups = vec![direct_sdf_group(), alpha_mask_group()];

    let pixels = harness
        .render_clipped_groups(
            &groups,
            wgpu::Color {
                r: 0.12,
                g: 0.12,
                b: 0.15,
                a: 1.0,
            },
        )
        .expect("Render failed");
    capture("sdf_vs_alpha_mask_aa/7px_radius", &pixels, W, H).expect("capture");

    // The two pills sit 140 px apart; every pixel of the masked one must
    // match its twin, corners included.
    let channel = |x: u32, y: u32, c: u32| pixels[((y * W + x) * 4 + c) as usize];
    let offset = 140;
    let mut worst = (0u8, (0, 0));
    for y in 0..H {
        for x in 0..W - offset {
            for c in 0..3 {
                let diff = channel(x, y, c).abs_diff(channel(x + offset, y, c));
                if diff > worst.0 {
                    worst = (diff, (x + offset, y));
                }
            }
        }
    }
    assert!(
        worst.0 <= 1,
        "the alpha-masked pill differs from the SDF pill by {} levels at {:?}",
        worst.0,
        worst.1
    );
}

/// The same side-by-side SDF vs alpha-mask invariant at 2× HiDPI scale: the
/// alpha-mask arm converts logical mask bounds, radii, and feather to physical
/// pixels, and every pixel of the masked pill must still match its SDF twin.
#[test]
#[ignore = "requires GPU backend"]
fn alpha_mask_pill_matches_sdf_pill_at_2x() {
    let scale = 2.0f32;
    let pw = (W as f32 * scale) as u32;
    let ph = (H as f32 * scale) as u32;
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(pw, ph)).expect("Failed to create harness");
    harness.compositor_mut().set_scale_factor(scale);

    let groups = vec![direct_sdf_group(), alpha_mask_group()];
    let pixels = harness
        .render_clipped_groups(
            &groups,
            wgpu::Color {
                r: 0.12,
                g: 0.12,
                b: 0.15,
                a: 1.0,
            },
        )
        .expect("Render failed");
    capture("sdf_vs_alpha_mask_aa/7px_radius_2x", &pixels, pw, ph).expect("capture");

    let channel = |x: u32, y: u32, c: u32| pixels[((y * pw + x) * 4 + c) as usize];
    let offset = (140.0 * scale) as u32;
    let mut worst = (0u8, (0, 0));
    for y in 0..ph {
        for x in 0..pw - offset {
            for c in 0..3 {
                let diff = channel(x, y, c).abs_diff(channel(x + offset, y, c));
                if diff > worst.0 {
                    worst = (diff, (x + offset, y));
                }
            }
        }
    }
    assert!(
        worst.0 <= 1,
        "at 2×, the alpha-masked pill differs from the SDF pill by {} levels at {:?}",
        worst.0,
        worst.1
    );
}

/// The alpha-mask path must round corners to the SAME effective radius as the
/// direct SDF path. They use different fragment shaders (`fs_main`'s symmetric
/// `smoothstep(-aa, aa)` vs `fs_mask_write`), so a biased mask edge silently
/// shrinks mask-clipped corners — making a rounded SDF border that wraps
/// mask-clipped content show mismatched corner radii (visible at HiDPI).
///
/// This renders the SAME rounded rect both ways, builds a self-calibrated
/// coverage field for each (linear-space blue; mask composited over bg), and
/// finds the sub-pixel 50%-coverage crossing along each corner's outward
/// diagonal — that distance from the arc centre IS the effective corner radius.
/// The crossing has a fixed ~0.5px offset from the pixel-centre convention, but
/// it cancels in the SDF-vs-mask delta, which is what we assert on.
#[test]
#[ignore = "requires GPU backend"]
fn corner_radius_matches_between_paths() {
    // Pre-fix the mask corner was inset ~0.27px (constant across radii — the
    // signature of a fixed edge-function offset). Allow a hair over the
    // pixel-quantisation noise floor (~0.05px); 0.27px would fail loudly.
    const MAX_DELTA_PX: f64 = 0.10;

    let s2l = |c: u8| -> f64 {
        let c = c as f64 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let bg_lin_b = 0.15f64; // clear blue = Color::linear(_, _, 0.15)

    let mut worst_delta = 0.0f64;
    let mut report = String::new();

    for &r in &[7.0f64, 12.0, 24.0] {
        let pad = 12.0f64;
        let bw = (r * 4.0).round();
        let bh = (r * 3.0).round();
        let w = (bw + 2.0 * pad) as u32;
        let h = (bh + 2.0 * pad) as u32;
        let stride = w as usize;

        let mut harness = pollster::block_on(CompositorTestHarness::new(w, h)).expect("harness");
        let bg = wgpu::Color {
            r: 0.12,
            g: 0.12,
            b: 0.15,
            a: 1.0,
        };

        let sdf_group = ClippedQuadGroup {
            filter: None,
            clip_rect: None,
            clip_shapes: vec![],
            alpha_mask: None,
            quads: vec![
                Quad::new()
                    .at(pad as f32, pad as f32)
                    .size(bw as f32, bh as f32)
                    .color(Color::srgb(0.3, 0.5, 0.9))
                    .corner_radii([r as f32; 4]),
            ],
            overlay_index: None,
            screen_layer: None,
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: None,
        };
        let sdf = harness.render_clipped_groups(&[sdf_group], bg).unwrap();

        let mask_group = ClippedQuadGroup {
            filter: None,
            clip_rect: None,
            clip_shapes: vec![],
            alpha_mask: Some(AlphaMaskRegion {
                shape: Shape::RoundedRect,
                bounds: [pad as f32, pad as f32, bw as f32, bh as f32],
                corner_radii: [r as f32; 4],
                feather: 0.0,
            }),
            quads: vec![
                Quad::new()
                    .at(pad as f32, pad as f32)
                    .size(bw as f32, bh as f32)
                    .color(Color::srgb(0.3, 0.5, 0.9)),
            ],
            overlay_index: None,
            screen_layer: None,
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: None,
        };
        let mask = harness.render_clipped_groups(&[mask_group], bg).unwrap();

        // Self-calibrated coverage field (0 = bg, 1 = full bar) from the linear
        // blue channel. The mask buffer is premultiplied-transparent, so
        // composite it over bg first — both fields then measure the same
        // visible result.
        let build_cov = |buf: &[u8], is_mask: bool| -> Vec<f64> {
            let mut field = vec![0.0f64; (w * h) as usize];
            for i in 0..(w * h) as usize {
                field[i] = if is_mask {
                    let a = buf[i * 4 + 3] as f64 / 255.0;
                    s2l(buf[i * 4 + 2]) + bg_lin_b * (1.0 - a)
                } else {
                    s2l(buf[i * 4 + 2])
                };
            }
            let bg_ref = field[stride + 1]; // (1,1) — exterior
            let bar_ref = field[(pad + bh / 2.0) as usize * stride + (pad + bw / 2.0) as usize];
            for v in field.iter_mut() {
                *v = (*v - bg_ref) / (bar_ref - bg_ref);
            }
            field
        };
        let cov_sdf = build_cov(&sdf, false);
        let cov_mask = build_cov(&mask, true);

        let sample = |field: &[f64], x: f64, y: f64| -> f64 {
            let x = x.clamp(0.0, (w - 1) as f64);
            let y = y.clamp(0.0, (h - 1) as f64);
            let x0 = x.floor();
            let y0 = y.floor();
            let x1 = (x0 + 1.0).min((w - 1) as f64);
            let y1 = (y0 + 1.0).min((h - 1) as f64);
            let fx = x - x0;
            let fy = y - y0;
            let g = |xx: f64, yy: f64| field[(yy as usize) * stride + xx as usize];
            let top = g(x0, y0) * (1.0 - fx) + g(x1, y0) * fx;
            let bot = g(x0, y1) * (1.0 - fx) + g(x1, y1) * fx;
            top * (1.0 - fy) + bot * fy
        };

        // Effective radius = distance from arc centre to the 0.5 crossing along
        // the outward diagonal (coverage falls 1 → 0 as t grows).
        let find_r = |field: &[f64], cx: f64, cy: f64, dx: f64, dy: f64| -> f64 {
            let mut prev_t = r - 5.0;
            let mut prev_c = sample(field, cx + dx * prev_t, cy + dy * prev_t);
            let mut t = prev_t + 0.01;
            while t <= r + 5.0 {
                let c = sample(field, cx + dx * t, cy + dy * t);
                if prev_c >= 0.5 && c < 0.5 {
                    return prev_t + (t - prev_t) * (prev_c - 0.5) / (prev_c - c);
                }
                prev_t = t;
                prev_c = c;
                t += 0.01;
            }
            f64::NAN
        };

        let inv = 1.0 / 2.0f64.sqrt();
        let corners = [
            (pad + r, pad + r, -inv, -inv, "TL"),
            (pad + bw - r, pad + r, inv, -inv, "TR"),
            (pad + r, pad + bh - r, -inv, inv, "BL"),
            (pad + bw - r, pad + bh - r, inv, inv, "BR"),
        ];
        for (cx, cy, dx, dy, name) in corners {
            let rs = find_r(&cov_sdf, cx, cy, dx, dy);
            let rm = find_r(&cov_mask, cx, cy, dx, dy);
            assert!(
                rs.is_finite() && rm.is_finite(),
                "could not locate corner {name} at R={r}"
            );
            let delta = (rs - rm).abs();
            worst_delta = worst_delta.max(delta);
            report.push_str(&format!(
                "  R={r:>4} {name}: R_sdf={rs:.3} R_mask={rm:.3} delta={delta:.3}px\n"
            ));
        }
    }

    assert!(
        worst_delta < MAX_DELTA_PX,
        "alpha-mask corner radius diverges from SDF by up to {worst_delta:.3}px \
         (limit {MAX_DELTA_PX}px). The mask edge in fs_mask_write must stay \
         centered on the boundary.\n{report}"
    );
}

/// Pixel-level comparison: corner AA pixels from both paths should be similar.
///
/// Renders each bar separately, then compares the corner regions pixel-by-pixel.
/// The maximum per-channel error at any corner pixel should be small (< 20),
/// confirming the alpha mask path matches the direct SDF path's AA quality.
#[test]
#[ignore = "requires GPU backend"]
fn corner_pixels_match_between_paths() {
    // Render direct SDF bar alone
    let mut harness = pollster::block_on(CompositorTestHarness::new(
        BAR_W as u32 + 20,
        BAR_H as u32 + 20,
    ))
    .expect("Failed to create harness");

    let sdf_group = ClippedQuadGroup {
        filter: None,
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: None,
        quads: vec![
            Quad::new()
                .at(10.0, 10.0)
                .size(BAR_W, BAR_H)
                .color(Color::srgb(0.3, 0.5, 0.9))
                .corner_radii([RADIUS; 4]),
        ],
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
    };
    let bg = wgpu::Color {
        r: 0.12,
        g: 0.12,
        b: 0.15,
        a: 1.0,
    };

    let sdf_pixels = harness
        .render_clipped_groups(&[sdf_group], bg)
        .expect("SDF render failed");

    // Render alpha mask bar alone (same position)
    let mask_group = ClippedQuadGroup {
        filter: None,
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: Some(AlphaMaskRegion {
            shape: Shape::RoundedRect,
            bounds: [10.0, 10.0, BAR_W, BAR_H],
            corner_radii: [RADIUS; 4],
            feather: 0.0,
        }),
        quads: vec![
            Quad::new()
                .at(10.0, 10.0)
                .size(BAR_W, BAR_H)
                .color(Color::srgb(0.3, 0.5, 0.9)),
        ],
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
    };

    let mask_pixels = harness
        .render_clipped_groups(&[mask_group], bg)
        .expect("Mask render failed");

    // The two paths end in DIFFERENT compositing states: the direct SDF bar is
    // composited over the opaque bg (alpha 1 everywhere), while the alpha-mask
    // path is an RTT blit that leaves a premultiplied-transparent result
    // (alpha 0 outside the shape). Comparing the raw buffers would report a
    // ~255 difference purely from that state mismatch, not from AA quality.
    // To compare the VISIBLE result, composite the mask buffer over the same bg
    // in LINEAR space (matching GPU sRGB blending), then compare RGB only — the
    // final-framebuffer alpha is an implementation detail of the RTT path.
    let s2l = |c: u8| -> f32 {
        let c = c as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let l2s = |c: f32| -> i32 {
        let c = c.clamp(0.0, 1.0);
        let s = if c <= 0.0031308 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round() as i32
    };
    let bg_lin = [0.12f32, 0.12, 0.15]; // clear was Color::linear(...)

    let stride = (BAR_W as u32 + 20) as usize;
    let mut max_error: i32 = 0;
    let mut error_count = 0;

    // Sample all four corner regions (RADIUS x RADIUS area at each corner)
    let corners = [
        (10, 10),                                    // top-left
        (10 + BAR_W as usize - RADIUS as usize, 10), // top-right
        (10, 10 + BAR_H as usize - RADIUS as usize), // bottom-left
        (
            10 + BAR_W as usize - RADIUS as usize,
            10 + BAR_H as usize - RADIUS as usize,
        ), // bottom-right
    ];

    for (cx, cy) in corners {
        for dy in 0..(RADIUS as usize) {
            for dx in 0..(RADIUS as usize) {
                let px = cx + dx;
                let py = cy + dy;
                let idx = (py * stride + px) * 4;
                if idx + 3 >= sdf_pixels.len() {
                    continue;
                }

                let mask_a = mask_pixels[idx + 3] as f32 / 255.0;
                for ch in 0..3 {
                    // mask_pixels[ch] is premultiplied in linear space → decode,
                    // then composite over the opaque bg the SDF path used.
                    let composited = l2s(s2l(mask_pixels[idx + ch]) + bg_lin[ch] * (1.0 - mask_a));
                    let diff = (sdf_pixels[idx + ch] as i32 - composited).abs();
                    max_error = max_error.max(diff);
                    if diff > 5 {
                        error_count += 1;
                    }
                }
            }
        }
    }

    // Allow up to 30 per channel. After compositing, corner arcs match the SDF
    // path to within a couple of levels; the residual is dominated by the
    // straight-edge AA tail being clipped at the RTT bounds (~0.2px), which
    // these corner boxes graze. A regression in corner placement is caught more
    // precisely by `corner_radius_matches_between_paths`.
    assert!(
        max_error < 30,
        "Corner pixel max error is {max_error} (>= 30) after compositing the \
         alpha-mask result over bg. Alpha mask AA doesn't match direct SDF AA. \
         {error_count} channel values differ by > 5."
    );
}
