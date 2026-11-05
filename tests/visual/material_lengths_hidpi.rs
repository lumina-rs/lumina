//! A material's pixel lengths are logical, like every other length in the
//! API. Materials are shared across instances and are not scaled with them,
//! so the shader converts at the point of use; this pins that a border and a
//! shadow cover twice the device pixels at 2× that they cover at 1×.

use lumina::Material;
use lumina::api::Color;
use lumina::testing::{ElementRect, Probe, ProbeGeometry, ProbeRenderer};

/// Device pixels of border along the element's centre row at `scale`,
/// counted from the left edge inward, and the device pixels outside the
/// element the shadow reaches, counted from the left edge outward.
fn border_and_shadow_extent(scale: f32) -> (u32, u32) {
    let geometry = ProbeGeometry {
        width: 200,
        height: 150,
        scale,
        element: ElementRect {
            x: 60.0,
            y: 45.0,
            width: 80.0,
            height: 60.0,
            radius: 0.0,
        },
    };
    let mut renderer = pollster::block_on(ProbeRenderer::new(geometry)).expect("renderer");
    let (pw, ph) = geometry.physical_size();
    let probe = Probe::UniformField { level: 1.0 }.render(pw, ph);
    let material = Material::new()
        .border(3.0, Color::srgb(1.0, 0.0, 0.0))
        .shadow(8.0, Color::BLACK, [0.0, 0.0]);
    let frame = renderer.render(&probe, &material).expect("render");
    lumina::testing::capture(
        &format!("material_lengths_hidpi/{scale}x"),
        &frame.rgba,
        frame.width,
        frame.height,
    )
    .expect("capture");
    let element = geometry.element_physical();
    let y = element.y + element.height / 2;
    let px = |x: u32| frame.pixel(x, y).expect("in frame");
    let border = (element.x..element.x + element.width)
        .take_while(|&x| {
            let [r, g, b, _] = px(x);
            r > 200 && g < 60 && b < 60
        })
        .count() as u32;
    let shadow = (0..element.x).rev().take_while(|&x| px(x)[0] < 250).count() as u32;
    (border, shadow)
}

#[test]
#[ignore = "requires GPU backend"]
fn material_border_and_shadow_lengths_are_logical() {
    let (border_1x, shadow_1x) = border_and_shadow_extent(1.0);
    let (border_2x, shadow_2x) = border_and_shadow_extent(2.0);
    assert_eq!(border_1x, 3, "3 logical px of border at 1×");
    assert_eq!(border_2x, 6, "3 logical px of border at 2×");
    assert!(
        shadow_1x >= 4,
        "an 8 px blur reaches outside the element at 1×: {shadow_1x}"
    );
    assert!(
        (shadow_2x as f32 / shadow_1x as f32 - 2.0).abs() <= 0.5,
        "the shadow's device reach doubles at 2×: {shadow_1x} vs {shadow_2x}"
    );
}
