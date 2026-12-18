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
        ..Default::default()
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
        ..Default::default()
    }
}

/// Direct SDF vs alpha-mask AA parity at 1×, sub-pixel corner-radius parity
/// across 7/12/24 px radii (all sharing one 300 × 100 1× harness), and
/// side-by-side parity at 2× HiDPI scale (one 600 × 200 2× harness).
#[test]
#[ignore = "requires GPU backend"]
fn alpha_mask_matches_direct_sdf_aa() {
    let bg = wgpu::Color {
        r: 0.12,
        g: 0.12,
        b: 0.15,
        a: 1.0,
    };

    // 1. 1× harness: side-by-side 7 px pills + sub-pixel corner-radius sweep.
    {
        let mut harness =
            pollster::block_on(CompositorTestHarness::new(W, H)).expect("Failed to create harness");

        // Side-by-side 7 px pills at 1×: the masked one matches its twin pixel
        // for pixel, corners included.
        let groups = vec![direct_sdf_group(), alpha_mask_group()];
        let pixels = harness
            .render_clipped_groups(&groups, bg)
            .expect("Render failed");
        capture("sdf_vs_alpha_mask_aa/7px_radius", &pixels, W, H).expect("capture");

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

        // Sub-pixel 50%-coverage corner radius must match between SDF and
        // alpha-mask paths across radii 7, 12, and 24 px (max box 120 × 96 fits
        // comfortably in the 300 × 100 1× harness).
        const MAX_DELTA_PX: f64 = 0.10;
        let s2l = |c: u8| -> f64 {
            let c = c as f64 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let bg_lin_b = 0.15f64;
        let stride = W as usize;

        let mut worst_delta = 0.0f64;
        let mut report = String::new();

        for &r in &[7.0f64, 12.0, 24.0] {
            let pad = 12.0f64;
            let bw = (r * 4.0).round();
            let bh = (r * 3.0).round();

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
                ..Default::default()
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
                ..Default::default()
            };
            let mask = harness.render_clipped_groups(&[mask_group], bg).unwrap();

            let build_cov = |buf: &[u8], is_mask: bool| -> Vec<f64> {
                let mut field = vec![0.0f64; (W * H) as usize];
                for i in 0..(W * H) as usize {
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
                let x = x.clamp(0.0, (W - 1) as f64);
                let y = y.clamp(0.0, (H - 1) as f64);
                let x0 = x.floor();
                let y0 = y.floor();
                let x1 = (x0 + 1.0).min((W - 1) as f64);
                let y1 = (y0 + 1.0).min((H - 1) as f64);
                let fx = x - x0;
                let fy = y - y0;
                let g = |xx: f64, yy: f64| field[(yy as usize) * stride + xx as usize];
                let top = g(x0, y0) * (1.0 - fx) + g(x1, y0) * fx;
                let bot = g(x0, y1) * (1.0 - fx) + g(x1, y1) * fx;
                top * (1.0 - fy) + bot * fy
            };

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

    // 2. 2× HiDPI harness: side-by-side 7 px pills at 2× scale.
    {
        let scale = 2.0f32;
        let pw = (W as f32 * scale) as u32;
        let ph = (H as f32 * scale) as u32;
        let mut harness = pollster::block_on(CompositorTestHarness::new(pw, ph))
            .expect("Failed to create harness");
        harness.compositor_mut().set_scale_factor(scale);

        let groups = vec![direct_sdf_group(), alpha_mask_group()];
        let pixels = harness
            .render_clipped_groups(&groups, bg)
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
}
