//! Anti-aliasing: an edge covers each pixel it crosses by the fraction of the
//! pixel inside the shape, wherever the edge falls and however the quad is
//! transformed.
//!
//! The scenes are white quads on black, read back in linear light, where a
//! pixel's value is its coverage.

use glam::{Quat, Vec2, Vec3};
use lumina::api::{Color, Shape, srgb_u8_to_linear};
use lumina::backend::buffers::QuadInstance;
use lumina::testing::{CompositorTestHarness, capture};

const W: u32 = 256;
const H: u32 = 256;

/// How far a coverage read back can sit from the coverage drawn: one 8-bit
/// sRGB level is at most 0.0045 of linear light (next to white).
const READBACK: f32 = 0.005;

/// Pixel `(x, y)`'s coverage by a white shape drawn over black.
fn coverage(pixels: &[u8], x: u32, y: u32) -> f32 {
    srgb_u8_to_linear(pixels[((y * W + x) * 4) as usize])
}

fn render(harness: &mut CompositorTestHarness, quad: QuadInstance) -> Vec<u8> {
    harness
        .render_simple(&[quad], wgpu::Color::BLACK)
        .expect("render")
}

fn harness() -> CompositorTestHarness {
    pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness")
}

/// Asserts the pixels at `outside`, `edge` and `inside` along one line through
/// an edge read clear, `fraction` covered, and full.
fn assert_edge(pixels: &[u8], [outside, edge, inside]: [(u32, u32); 3], fraction: f32, what: &str) {
    for ((x, y), want) in [(outside, 0.0), (edge, fraction), (inside, 1.0)] {
        let got = coverage(pixels, x, y);
        assert!(
            (got - want).abs() < READBACK,
            "{what}: pixel ({x}, {y}) is {got} covered, the edge covers {want} of it"
        );
    }
}

/// A quad scaled up keeps an edge one pixel wide. However far the quad is
/// magnified, its coverage is measured over one screen pixel, so the pixel the
/// edge crosses is covered by the fraction of it inside and the next one in is
/// full.
fn check_scaled_up_quads_keep_one_pixel_edges(harness: &mut CompositorTestHarness) {
    for scale in [2.0_f32, 4.0, 8.0, 16.0] {
        // 160 px on screen at every scale, its left and top edges a quarter
        // of a pixel into column 40 and row 50.
        let (left, top, side) = (40.25, 50.25, 160.0);
        let size = side / scale;
        let quad = QuadInstance::new()
            .at(left + (side - size) / 2.0, top + (side - size) / 2.0)
            .size(size, size)
            .scale_uniform(scale)
            .color(Color::WHITE);
        let pixels = render(harness, quad);
        let what = format!("scaled {scale}x");
        assert_edge(&pixels, [(39, 120), (40, 120), (41, 120)], 0.75, &what);
        assert_edge(&pixels, [(120, 49), (120, 50), (120, 51)], 0.75, &what);
        capture(
            &format!("antialiasing/scaled_edges_{scale}x"),
            &pixels,
            W,
            H,
        )
        .expect("capture");
    }
}

/// A quad the size of a pixel, on that pixel, covers it fully and nothing
/// round it. So small a shape puts both its sides inside every 2x2 quad near
/// it, where differencing the distance overstates the coverage footprint; at
/// each of the four places a pixel can sit in its 2x2 quad.
fn check_pixel_sized_quads_cover_their_pixel(harness: &mut CompositorTestHarness) {
    for (x, y) in [(100, 100), (101, 100), (100, 101), (101, 101)] {
        let quad = QuadInstance::new()
            .at(x as f32, y as f32)
            .size(1.0, 1.0)
            .color(Color::WHITE);
        let pixels = render(harness, quad);
        for dy in -1..=1 {
            for dx in -1..=1 {
                let (px, py) = ((x + dx) as u32, (y + dy) as u32);
                let want = if (dx, dy) == (0, 0) { 1.0 } else { 0.0 };
                let got = coverage(&pixels, px, py);
                assert!(
                    (got - want).abs() < READBACK,
                    "a 1x1 quad at ({x}, {y}): pixel ({px}, {py}) is {got} covered, not {want}"
                );
            }
        }
        capture(&format!("antialiasing/pixel_quad_{x}_{y}"), &pixels, W, H).expect("capture");
    }
}

/// A line's round caps reach half its thickness past its ends, and a line
/// spanning its quad puts them outside it. The quad's rect cuts them, as an SVG
/// viewport clips what overflows it: the pixel the cut crosses is covered by
/// the fraction of it inside the rect, and nothing past it is drawn.
fn check_overflowing_strokes_are_cut_at_their_quads_edge(harness: &mut CompositorTestHarness) {
    let line = Shape::line_horizontal().thickness(8.0);
    let polygon = harness
        .compositor_mut()
        .polygons_mut()
        .expect("polygon buffer")
        .add_shape(&line);
    // The quad's left edge is 0.3 into column 20 and its right edge 0.6 into
    // column 180; the line runs along row 110, 8 px thick.
    let quad = QuadInstance::new()
        .at(20.3, 100.0)
        .size(160.3, 20.0)
        .color(Color::WHITE)
        .with_shape_type(3)
        .with_polygon(polygon)
        .with_vertex_count(2);
    let pixels = render(harness, quad);
    assert_edge(&pixels, [(19, 110), (20, 110), (21, 110)], 0.7, "left cut");
    assert_edge(
        &pixels,
        [(181, 110), (180, 110), (179, 110)],
        0.6,
        "right cut",
    );
    capture("antialiasing/cut_stroke", &pixels, W, H).expect("capture");
}

/// An edge anywhere inside a pixel covers it by the fraction inside, on all
/// four sides. The geometry reaches a pixel past the shape, so a pixel whose
/// centre lies outside still gets its share.
fn check_fractional_edges_cover_their_fraction(harness: &mut CompositorTestHarness) {
    for step in 0..8 {
        // A 30 px square moved `offset` into column 10 and row 20: its left and
        // top edges leave `1 - offset` of those pixels inside, its right and
        // bottom edges `offset` of columns and rows 40 and 50.
        let offset = (step as f32 + 0.5) / 8.0;
        let quad = QuadInstance::new()
            .at(10.0 + offset, 20.0 + offset)
            .size(30.0, 30.0)
            .color(Color::WHITE);
        let pixels = render(harness, quad);
        let what = format!("offset {offset}");
        assert_edge(&pixels, [(9, 35), (10, 35), (11, 35)], 1.0 - offset, &what);
        assert_edge(&pixels, [(41, 35), (40, 35), (39, 35)], offset, &what);
        assert_edge(&pixels, [(25, 19), (25, 20), (25, 21)], 1.0 - offset, &what);
        assert_edge(&pixels, [(25, 51), (25, 50), (25, 49)], offset, &what);
        capture(
            &format!("antialiasing/fractional_edges_{step}"),
            &pixels,
            W,
            H,
        )
        .expect("capture");
    }
}

/// The area the quad's four corners enclose once projected, in px², by the
/// shoelace formula: the same rotation about the quad's centre and perspective
/// divide the shader applies.
fn projected_area(position: Vec2, size: Vec2, rotation: Quat, camera: Option<(f32, Vec2)>) -> f32 {
    let centre = position + size * 0.5;
    let corners = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y].map(|corner| {
        let local = (corner - 0.5) * size;
        let turned = rotation * Vec3::new(local.x, local.y, 0.0);
        let flat = centre + turned.truncate();
        match camera {
            None => flat,
            Some((distance, vanishing)) => {
                vanishing + (flat - vanishing) / (1.0 - turned.z / distance)
            }
        }
    });
    let twice: f32 = (0..4)
        .map(|i| corners[i].perp_dot(corners[(i + 1) % 4]))
        .sum();
    twice.abs() / 2.0
}

/// However a quad is turned, foreshortened or put in perspective, its pixels'
/// coverage adds up to the area it covers on screen. Every edge pixel's share
/// is there, outer half included: losing that half costs about an eighth of a
/// pixel along the whole perimeter.
fn check_quads_cover_their_own_area(harness: &mut CompositorTestHarness) {
    let (position, size) = (Vec2::new(78.3, 77.6), Vec2::new(100.0, 70.0));
    let scenes = [
        ("turned", Quat::from_rotation_z(30_f32.to_radians()), None),
        (
            "foreshortened",
            Quat::from_rotation_x(60_f32.to_radians()),
            None,
        ),
        (
            "receding",
            Quat::from_rotation_y(50_f32.to_radians()),
            Some((300.0, Vec2::new(128.0, 128.0))),
        ),
        (
            "tilted",
            Quat::from_rotation_x(40_f32.to_radians()),
            Some((250.0, Vec2::new(100.0, 90.0))),
        ),
    ];
    for (name, rotation, camera) in scenes {
        let mut quad = QuadInstance::new()
            .at(position.x, position.y)
            .size(size.x, size.y)
            .rotation_quat(rotation.to_array())
            .color(Color::WHITE);
        if let Some((distance, vanishing)) = camera {
            quad = quad.perspective(distance, vanishing.to_array());
        }
        let pixels = render(harness, quad);
        let covered: f32 = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| srgb_u8_to_linear(pixel[0]))
            .sum();
        let area = projected_area(position, size, rotation, camera);
        // Readback rounding sums to a few tenths over a perimeter of ~300 px.
        assert!(
            (covered - area).abs() < 1.0,
            "{name}: the pixels are covered {covered} px² in all, the quad covers {area} px²"
        );
        capture(&format!("antialiasing/area_{name}"), &pixels, W, H).expect("capture");
    }
}

/// Scaled, pixel-sized, cut-stroke, fractional-edge, and transformed quads all
/// anti-alias by true pixel area coverage on one shared 256 × 256 harness.
#[test]
#[ignore = "requires GPU backend"]
fn edges_and_transformed_quads_anti_alias_by_area() {
    let mut harness = harness();
    check_scaled_up_quads_keep_one_pixel_edges(&mut harness);
    check_pixel_sized_quads_cover_their_pixel(&mut harness);
    check_overflowing_strokes_are_cut_at_their_quads_edge(&mut harness);
    check_fractional_edges_cover_their_fraction(&mut harness);
    check_quads_cover_their_own_area(&mut harness);
}
