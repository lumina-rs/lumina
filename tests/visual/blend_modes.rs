//! Visual GPU tests for full W3C Compositing & Blending Level 1 blend modes
//! plus `BlendMode::Additive`.
//!
//! Verifies all 17 blend modes against the pure-Rust W3C reference
//! (`lumina::math::blend::composite_premultiplied`) in both `BlendSpace::Srgb`
//! (exact CSS browser parity) and `BlendSpace::Linear` (Lumina's default),
//! overlapping blended shapes (automatic backdrop-copy splitting in painter's
//! order), non-rectangular SDF shapes with fractional alpha (zero black-corner
//! artifacts), clipped `ViewTree` + stencil clipping, and `Multiply` over
//! transparent offscreen RTTs (preserving `(1 - α_b) · c_s`).

use crate::common::pixel_at;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::math::blend::composite_premultiplied;
use lumina::testing::{CompositorTestHarness, capture};
use lumina::{BlendMode, Filter, FilterChain, Overflow, Position, Shape, Style, View, ViewTree};

// IEC 61966-2-1 transfer functions for converting linear expectations to sRGB bytes.
fn srgb_encode(l: f32) -> f32 {
    let l = l.clamp(0.0, 1.0);
    if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

fn to_byte(v: f32) -> i32 {
    (v.clamp(0.0, 1.0) * 255.0).round() as i32
}

fn assert_rgba_tol(actual: [u8; 4], expected_bytes: [i32; 4], tol: i32, what: &str) {
    for i in 0..4 {
        let a = actual[i] as i32;
        let e = expected_bytes[i];
        assert!(
            (a - e).abs() <= tol,
            "{what}: channel {i} expected ~{e}, got {a} (actual={actual:?}, expected={expected_bytes:?})"
        );
    }
}

/// Renders all 17 `BlendMode` variants in a 5×4 swatch grid on a
/// `BlendSpace::Srgb` (`Rgba8Unorm`) target and checks every swatch center
/// pixel against exact W3C Compositing & Blending Level 1 math, plus the
/// `ColorDodge(0, 1) == 0` and `ColorBurn(1, 0) == 1` boundary cells.
#[test]
#[ignore = "requires GPU backend"]
fn all_blend_modes_exact_srgb() {
    const COLS: u32 = 5;
    const ROWS: u32 = 4;
    const CELL: u32 = 40;
    const W: u32 = COLS * CELL;
    const H: u32 = ROWS * CELL;

    let mut harness = pollster::block_on(CompositorTestHarness::with_config(
        HeadlessConfig::new(W, H).format(wgpu::TextureFormat::Rgba8Unorm),
    ))
    .expect("create gamma harness");

    // Distinct non-trivial backdrop & translucent source colors so every single
    // separable and HSL blend mode yields a distinct RGB triple.
    let backdrop_srgb = [64.0_f32 / 255.0, 150.0 / 255.0, 210.0 / 255.0];
    let source_srgb = [220.0_f32 / 255.0, 95.0 / 255.0, 50.0 / 255.0, 0.75];
    let backdrop_color = Color::rgb(64, 150, 210);
    let source_color = Color::srgba(
        source_srgb[0],
        source_srgb[1],
        source_srgb[2],
        source_srgb[3],
    );

    let mut quads = Vec::new();
    for (idx, &mode) in BlendMode::ALL.iter().enumerate() {
        let col = (idx as u32) % COLS;
        let row = (idx as u32) / COLS;
        let x = (col * CELL) as f32;
        let y = (row * CELL) as f32;
        quads.push(
            QuadInstance::new()
                .at_3d(x + 2.0, y + 2.0, 0.0)
                .size((CELL - 4) as f32, (CELL - 4) as f32)
                .color(backdrop_color),
        );
        quads.push(
            QuadInstance::new()
                .at_3d(x + 6.0, y + 6.0, 1.0)
                .size((CELL - 12) as f32, (CELL - 12) as f32)
                .color(source_color)
                .blend_mode(mode),
        );
    }

    // Cell 17: ColorDodge edge case (Cb=0, Cs=1 -> 0, NOT 1)
    let dodge_x = (17 % COLS * CELL) as f32;
    let dodge_y = (17 / COLS * CELL) as f32;
    quads.push(
        QuadInstance::new()
            .at_3d(dodge_x + 2.0, dodge_y + 2.0, 0.0)
            .size((CELL - 4) as f32, (CELL - 4) as f32)
            .color(Color::rgb(0, 0, 0)),
    );
    quads.push(
        QuadInstance::new()
            .at_3d(dodge_x + 6.0, dodge_y + 6.0, 1.0)
            .size((CELL - 12) as f32, (CELL - 12) as f32)
            .color(Color::rgb(255, 255, 255))
            .blend_mode(BlendMode::ColorDodge),
    );

    // Cell 18: ColorBurn edge case (Cb=1, Cs=0 -> 1, NOT 0)
    let burn_x = (18 % COLS * CELL) as f32;
    let burn_y = (18 / COLS * CELL) as f32;
    quads.push(
        QuadInstance::new()
            .at_3d(burn_x + 2.0, burn_y + 2.0, 0.0)
            .size((CELL - 4) as f32, (CELL - 4) as f32)
            .color(Color::rgb(255, 255, 255)),
    );
    quads.push(
        QuadInstance::new()
            .at_3d(burn_x + 6.0, burn_y + 6.0, 1.0)
            .size((CELL - 12) as f32, (CELL - 12) as f32)
            .color(Color::rgb(0, 0, 0))
            .blend_mode(BlendMode::ColorBurn),
    );

    let pixels = harness
        .render_simple(&quads, wgpu::Color::BLACK)
        .expect("render sRGB blend swatch grid");
    capture("blend_modes/all_srgb", &pixels, W, H).expect("capture sRGB swatch grid");

    let bg_premult = [backdrop_srgb[0], backdrop_srgb[1], backdrop_srgb[2], 1.0];
    for (idx, &mode) in BlendMode::ALL.iter().enumerate() {
        let col = (idx as u32) % COLS;
        let row = (idx as u32) / COLS;
        let cx = col * CELL + CELL / 2;
        let cy = row * CELL + CELL / 2;
        let actual = pixel_at(&pixels, cx, cy, W).expect("swatch center");
        let expected = composite_premultiplied(bg_premult, source_srgb, mode);
        let expected_bytes = [
            to_byte(expected[0]),
            to_byte(expected[1]),
            to_byte(expected[2]),
            to_byte(expected[3]),
        ];
        // ±2 levels accommodates 8-bit target quantization + GPU float rounding.
        assert_rgba_tol(actual, expected_bytes, 2, &format!("sRGB {mode:?}"));
    }

    // Verify ColorDodge(0, 1) == 0 and ColorBurn(1, 0) == 1
    let dodge_px = pixel_at(
        &pixels,
        (17 % COLS) * CELL + CELL / 2,
        (17 / COLS) * CELL + CELL / 2,
        W,
    )
    .expect("dodge center");
    assert_rgba_tol(dodge_px, [0, 0, 0, 255], 1, "ColorDodge(0, 1) == 0");

    let burn_px = pixel_at(
        &pixels,
        (18 % COLS) * CELL + CELL / 2,
        (18 / COLS) * CELL + CELL / 2,
        W,
    )
    .expect("burn center");
    assert_rgba_tol(burn_px, [255, 255, 255, 255], 1, "ColorBurn(1, 0) == 1");
}

/// Renders all 17 `BlendMode` variants on Lumina's default `BlendSpace::Linear`
/// (`Rgba8UnormSrgb`) target and verifies each swatch matches linear-light W3C
/// compositing re-encoded to sRGB.
#[test]
#[ignore = "requires GPU backend"]
fn all_blend_modes_exact_linear() {
    const COLS: u32 = 5;
    const ROWS: u32 = 4;
    const CELL: u32 = 40;
    const W: u32 = COLS * CELL;
    const H: u32 = ROWS * CELL;

    let mut harness = pollster::block_on(CompositorTestHarness::with_config(
        HeadlessConfig::new(W, H).format(wgpu::TextureFormat::Rgba8UnormSrgb),
    ))
    .expect("create linear harness");

    let backdrop_color = Color::rgb(90, 165, 220);
    let source_color = Color::rgba(215, 110, 75, 204); // ~0.8 alpha
    let bg_lin = backdrop_color.to_linear_rgba();
    let src_lin = source_color.to_linear_rgba();

    let mut quads = Vec::new();
    for (idx, &mode) in BlendMode::ALL.iter().enumerate() {
        let col = (idx as u32) % COLS;
        let row = (idx as u32) / COLS;
        let x = (col * CELL) as f32;
        let y = (row * CELL) as f32;
        quads.push(
            QuadInstance::new()
                .at_3d(x + 2.0, y + 2.0, 0.0)
                .size((CELL - 4) as f32, (CELL - 4) as f32)
                .color(backdrop_color),
        );
        quads.push(
            QuadInstance::new()
                .at_3d(x + 6.0, y + 6.0, 1.0)
                .size((CELL - 12) as f32, (CELL - 12) as f32)
                .color(source_color)
                .blend_mode(mode),
        );
    }

    let pixels = harness
        .render_simple(&quads, wgpu::Color::BLACK)
        .expect("render linear blend swatch grid");
    capture("blend_modes/all_linear", &pixels, W, H).expect("capture linear swatch grid");

    let bg_premult = [bg_lin[0], bg_lin[1], bg_lin[2], 1.0];
    for (idx, &mode) in BlendMode::ALL.iter().enumerate() {
        let col = (idx as u32) % COLS;
        let row = (idx as u32) / COLS;
        let cx = col * CELL + CELL / 2;
        let cy = row * CELL + CELL / 2;
        let actual = pixel_at(&pixels, cx, cy, W).expect("swatch center");
        let expected_lin = composite_premultiplied(bg_premult, src_lin, mode);
        let expected_bytes = [
            to_byte(srgb_encode(expected_lin[0])),
            to_byte(srgb_encode(expected_lin[1])),
            to_byte(srgb_encode(expected_lin[2])),
            to_byte(expected_lin[3]),
        ];
        // Linear targets decode 8-bit backdrop + re-encode after blend (±2 levels).
        assert_rgba_tol(actual, expected_bytes, 2, &format!("Linear {mode:?}"));
    }
}

/// Overlapping shader-blended and hardware-blended non-rectangular SDF shapes:
/// verifies each overlapping blended element reads the updated pixels painted
/// by earlier blended elements, and rounded-corner / ellipse exterior pixels
/// remain completely untouched (zero black-box artifacts on `Multiply`,
/// `Screen`, or shader modes).
#[test]
#[ignore = "requires GPU backend"]
fn overlapping_blended_shapes_and_rounded_corners() {
    const W: u32 = 200;
    const H: u32 = 160;

    let mut harness = pollster::block_on(CompositorTestHarness::with_config(
        HeadlessConfig::new(W, H).format(wgpu::TextureFormat::Rgba8Unorm),
    ))
    .expect("create gamma harness");

    let bg = Color::rgb(80, 120, 180);
    let c1 = Color::srgba(200.0 / 255.0, 60.0 / 255.0, 40.0 / 255.0, 1.0);
    let c2 = Color::srgba(50.0 / 255.0, 210.0 / 255.0, 100.0 / 255.0, 0.8);
    let c3 = Color::srgba(220.0 / 255.0, 180.0 / 255.0, 40.0 / 255.0, 0.6);

    let quads = [
        // Opaque backdrop
        QuadInstance::new()
            .at_3d(0.0, 0.0, 0.0)
            .size(W as f32, H as f32)
            .color(bg),
        // Shape 1: Rounded rect with Difference at (20, 20, 90, 90), radius 24
        QuadInstance::new()
            .at_3d(20.0, 20.0, 1.0)
            .size(90.0, 90.0)
            .corner_radius(24.0)
            .color(c1)
            .blend_mode(BlendMode::Difference),
        // Shape 2: Overlapping ellipse with Overlay at (60, 40, 90, 90)
        QuadInstance::new()
            .at_3d(60.0, 40.0, 2.0)
            .size(90.0, 90.0)
            .with_shape_type(1) // Ellipse
            .color(c2)
            .blend_mode(BlendMode::Overlay),
        // Shape 3: Rounded rect with hardware Multiply at (120, 20, 60, 60), radius 20
        QuadInstance::new()
            .at_3d(120.0, 20.0, 3.0)
            .size(60.0, 60.0)
            .corner_radius(20.0)
            .color(c3)
            .blend_mode(BlendMode::Multiply),
    ];

    let pixels = harness
        .render_simple(&quads, wgpu::Color::BLACK)
        .expect("render overlapping blend shapes");
    capture("blend_modes/overlapping_shapes", &pixels, W, H)
        .expect("capture overlapping blend shapes");

    let bg_s = [80.0 / 255.0, 120.0 / 255.0, 180.0 / 255.0, 1.0];
    let c1_s = [200.0 / 255.0, 60.0 / 255.0, 40.0 / 255.0, 1.0];
    let c2_s = [50.0 / 255.0, 210.0 / 255.0, 100.0 / 255.0, 0.8];
    let c3_s = [220.0 / 255.0, 180.0 / 255.0, 40.0 / 255.0, 0.6];

    // 1. Exterior of Shape 1's rounded corner at (22, 22) must still be untouched bg.
    let corner1 = pixel_at(&pixels, 22, 22, W).expect("corner1");
    assert_rgba_tol(
        corner1,
        [80, 120, 180, 255],
        1,
        "Difference rounded corner exterior",
    );

    // 2. Exterior of Shape 3's hardware Multiply rounded corner at (122, 22) must be untouched bg.
    let corner3 = pixel_at(&pixels, 122, 22, W).expect("corner3");
    assert_rgba_tol(
        corner3,
        [80, 120, 180, 255],
        1,
        "Multiply rounded corner exterior",
    );

    // 3. Shape 1 alone at (45, 50): Difference(bg, c1)
    let after1 = composite_premultiplied(bg_s, c1_s, BlendMode::Difference);
    let px1 = pixel_at(&pixels, 45, 50, W).expect("shape1 alone");
    assert_rgba_tol(
        px1,
        [
            to_byte(after1[0]),
            to_byte(after1[1]),
            to_byte(after1[2]),
            255,
        ],
        2,
        "Shape 1 alone (Difference)",
    );

    // 4. Overlap of Shape 1 + Shape 2 at (85, 75): Overlay(Difference(bg, c1), c2)
    let after2 = composite_premultiplied(after1, c2_s, BlendMode::Overlay);
    let px12 = pixel_at(&pixels, 85, 75, W).expect("shape1+2 overlap");
    assert_rgba_tol(
        px12,
        [
            to_byte(after2[0]),
            to_byte(after2[1]),
            to_byte(after2[2]),
            255,
        ],
        2,
        "Shape 2 over Shape 1 (Overlay over Difference)",
    );

    // 5. Shape 3 interior at (155, 35) (outside ellipse): Multiply(bg, c3)
    let after3 = composite_premultiplied(bg_s, c3_s, BlendMode::Multiply);
    let px3 = pixel_at(&pixels, 155, 35, W).expect("shape3 interior");
    assert_rgba_tol(
        px3,
        [
            to_byte(after3[0]),
            to_byte(after3[1]),
            to_byte(after3[2]),
            255,
        ],
        2,
        "Hardware Multiply interior with 0.6 alpha",
    );
}

/// Verifies `View::blend_mode` across the clipped `ViewTree` render pipeline:
/// - Main scene views with `Difference` and `Hue`,
/// - Stencil-clipped (`clip_shape(Shape::Ellipse)`) blended child views,
/// - Transparent offscreen `Filter` RTT containing `BlendMode::Multiply` over
///   transparent backdrop (proving `(1 - α_b) · c_s` preserves the element
///   rather than multiplying by 0 into black).
#[test]
#[ignore = "requires GPU backend"]
fn clipped_view_tree_stencil_and_transparent_rtt_blend_modes() {
    const W: u32 = 240;
    const H: u32 = 160;

    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H).format(wgpu::TextureFormat::Rgba8Unorm),
    ))
    .expect("create headless context");

    let bg = Color::rgb(60, 140, 200);
    let red_diff = Color::rgb(200, 80, 60);
    let mul_color = Color::rgb(220, 120, 40);

    let root = View::new()
        .style(Style::new().width(W as f32).height(H as f32).background(bg))
        // 1. Plain clipped ViewTree child with Difference
        .child(
            View::new()
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(16.0)
                        .top(16.0)
                        .width(60.0)
                        .height(60.0)
                        .background(red_diff),
                )
                .blend_mode(BlendMode::Difference),
        )
        // 2. Stencil-clipped circle container with an Exclusion child filling it
        .child(
            View::new()
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(92.0)
                        .top(16.0)
                        .width(60.0)
                        .height(60.0)
                        .overflow(Overflow::Hidden),
                )
                .clip_shape(Shape::Ellipse)
                .child(
                    View::new()
                        .style(Style::new().width(60.0).height(60.0).background(red_diff))
                        .blend_mode(BlendMode::Exclusion),
                ),
        )
        // 3. Transparent offscreen Filter RTT containing a Multiply child:
        //    its RTT clears to TRANSPARENT, so Multiply must preserve (1 - α_b) * c_s!
        .child(
            View::new()
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(168.0)
                        .top(16.0)
                        .width(56.0)
                        .height(56.0)
                        .filter(FilterChain::new(Filter::Brightness(1.0))),
                )
                .child(
                    View::new()
                        .style(Style::new().width(56.0).height(56.0).background(mul_color))
                        .blend_mode(BlendMode::Multiply),
                ),
        );

    let mut tree = ViewTree::new(root).expect("build tree");
    tree.compute_layout(W as f32, H as f32)
        .expect("compute layout");

    let pixels = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render clipped view tree");
    capture("blend_modes/clipped_view_tree", &pixels, W, H).expect("capture clipped view tree");

    let bg_s = [60.0 / 255.0, 140.0 / 255.0, 200.0 / 255.0, 1.0];
    let diff_s = [200.0 / 255.0, 80.0 / 255.0, 60.0 / 255.0, 1.0];

    // 1. Plain clipped ViewTree Difference center (46, 46)
    let exp_diff = composite_premultiplied(bg_s, diff_s, BlendMode::Difference);
    let px_diff = pixel_at(&pixels, 46, 46, W).expect("diff center");
    assert_rgba_tol(
        px_diff,
        [
            to_byte(exp_diff[0]),
            to_byte(exp_diff[1]),
            to_byte(exp_diff[2]),
            255,
        ],
        2,
        "clipped ViewTree Difference",
    );

    // 2. Stencil-clipped Exclusion: center (122, 46) blended; outside circle corner (94, 18) untouched bg
    let exp_excl = composite_premultiplied(bg_s, diff_s, BlendMode::Exclusion);
    let px_excl_in = pixel_at(&pixels, 122, 46, W).expect("stencil center");
    assert_rgba_tol(
        px_excl_in,
        [
            to_byte(exp_excl[0]),
            to_byte(exp_excl[1]),
            to_byte(exp_excl[2]),
            255,
        ],
        2,
        "stencil-clipped Exclusion interior",
    );
    let px_excl_out = pixel_at(&pixels, 94, 18, W).expect("stencil corner");
    assert_rgba_tol(
        px_excl_out,
        [60, 140, 200, 255],
        1,
        "stencil-clipped Exclusion exterior untouched",
    );

    // 3. Multiply inside transparent Filter RTT at (196, 44): must show mul_color (220, 120, 40), NOT black!
    let px_rtt_mul = pixel_at(&pixels, 196, 44, W).expect("filter RTT multiply center");
    assert_rgba_tol(
        px_rtt_mul,
        [220, 120, 40, 255],
        3,
        "Multiply over transparent Filter RTT preserves (1 - α_b) * c_s",
    );
}
