//! Glass materials through the auto-backdrop path (`render_auto_backdrop`):
//! a quad whose material blurs its backdrop becomes a region by itself.
//!
//! What a material is documented to do is checked against a simpler render
//! of the same scene: its tint against the untinted glass, an ellipse against
//! the rounded rect that draws the same circle, a neutral material against an
//! explicit region, and every glass against the bare scene outside its halo.
//! Shadows are predicted from the CPU's copy of the shader's shadow integral
//! (`math::sdf::rounded_box_shadow`). How the composed glass looks is the
//! review's to judge.

use super::{Frame, Panel, harness, render};
use crate::common::area::CLEAR_OF_EDGE;
use crate::common::frame::{linear_rgb, over, srgb_byte, stores};
use lumina::api::{Color, Quad, Shape, Style};
use lumina::backend::buffers::QuadInstance;
use lumina::compositor::BackdropConfig;
use lumina::math::sdf::{rounded_box_shadow, sd_rounded_box};
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};
use lumina::{ColorScheme, GlassVariant, Material, Radius, ShadowMode};

const W: u32 = super::W;
const H: u32 = super::H;

fn render_auto(harness: &mut CompositorTestHarness, quads: &[Quad], clear: wgpu::Color) -> Frame {
    let pixels = harness
        .render_auto_backdrop(quads, clear, 0.0)
        .expect("frame renders");
    Frame::new(pixels, W, H)
}

fn register(harness: &mut CompositorTestHarness, material: impl Into<Material>) -> u32 {
    harness
        .materials_mut()
        .expect("compositor initialized")
        .get_or_insert(material)
}

/// How far past its edge a material's shadows can darken anything: every
/// shadow's offset and spread plus four of its σ, where its coverage is under
/// a three-thousandth.
fn shadow_reach(material: &Material) -> f32 {
    material
        .shadows()
        .iter()
        .map(|s| s.offset[0].hypot(s.offset[1]) + s.spread + 4.0 * s.blur / 2.0)
        .fold(0.0, f32::max)
}

/// Asserts that every pixel further than `reach` px outside the glass (by
/// `distance`, negative inside) stores what `plain` does.
fn assert_unchanged_beyond(
    frame: &Frame,
    plain: &Frame,
    distance: impl Fn(u32, u32) -> f32,
    reach: f32,
    what: &str,
) {
    let changed: Vec<(u32, u32)> = frame
        .coordinates()
        .filter(|&(x, y)| distance(x, y) > reach + CLEAR_OF_EDGE)
        .filter(|&(x, y)| frame.at(x, y) != plain.at(x, y))
        .collect();
    if let Some(&(x, y)) = changed.first() {
        panic!(
            "{what}: {} pixels beyond the glass and its shadows changed, first ({x}, {y}): {:?} \
             where the bare scene has {:?}",
            changed.len(),
            frame.at(x, y),
            plain.at(x, y)
        );
    }
}

// =============================================================================
// Measured glass
// =============================================================================

/// The 250 × 200 glass panel with 24 px corners over three coloured squares.
const PANEL: Panel = Panel::new(75.0, 50.0, 250.0, 200.0, 24.0);

fn squares() -> Vec<Quad> {
    vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(Color::WHITE),
        Quad::new()
            .at(50.0, 80.0)
            .size(80.0, 80.0)
            .color(Color::rgb(255, 0, 0)),
        Quad::new()
            .at(160.0, 100.0)
            .size(80.0, 80.0)
            .color(Color::rgb(0, 153, 0)),
        Quad::new()
            .at(270.0, 80.0)
            .size(80.0, 80.0)
            .color(Color::rgb(0, 0, 255)),
    ]
}

/// A glass tint lies over the finished glass: inside the panel the tinted
/// glass is the untinted glass with the tint laid over it, and outside the
/// panel the two frames are the same bytes.
fn check_glass_tint_lies_over_finished_glass(harness: &mut CompositorTestHarness) {
    let tint = Color::srgba(0.2, 0.7, 0.3, 0.25);
    for (variant, name) in [
        (GlassVariant::Regular, "backdrop/glass_regular"),
        (GlassVariant::Clear, "backdrop/glass_clear"),
    ] {
        let draw = |harness: &mut CompositorTestHarness, material: Material| {
            let id = register(harness, material);
            let mut quads = squares();
            quads.push(
                Quad::new()
                    .at(PANEL.x, PANEL.y)
                    .size(PANEL.width, PANEL.height)
                    .z(1.0)
                    .color(Color::TRANSPARENT)
                    .corner_radius(PANEL.radius)
                    .material(id),
            );
            render_auto(harness, &quads, wgpu::Color::WHITE)
        };
        let glass = Material::glass(variant, ColorScheme::Light);
        let untinted = draw(harness, glass.clone());
        let tinted = draw(harness, glass.glass_tint(tint));
        untinted.capture(name);
        tinted.capture(&format!("{name}_tinted"));

        let mut checked = 0;
        for (x, y) in untinted.coordinates() {
            let d = PANEL.distance(x, y);
            if d > CLEAR_OF_EDGE {
                assert_eq!(
                    tinted.at(x, y),
                    untinted.at(x, y),
                    "{name}: the tint reached ({x}, {y}) outside the panel"
                );
            } else if d < -CLEAR_OF_EDGE {
                // The glass may light a pixel past white, which the target
                // stores clipped; the tint is laid over the unclipped value.
                if untinted.at(x, y)[..3].contains(&255) {
                    continue;
                }
                checked += 1;
                let expected = over(untinted.linear(x, y), linear_rgb(tint), tint.alpha());
                assert!(
                    stores(tinted.at(x, y), expected),
                    "{name}: ({x}, {y}) reads {:?} tinted, where the tint over {:?} gives {:?}",
                    tinted.at(x, y),
                    untinted.at(x, y),
                    expected.map(srgb_byte)
                );
            }
        }
        // The glass lights the white field past white, so the squares under
        // the panel are what is left to check.
        assert!(
            checked > 5_000,
            "{name}: only {checked} unclipped pixels inside the panel"
        );
    }
}

/// Glass on an ellipse is the glass of the rounded rect that draws the same
/// circle, and leaves the scene beyond its halo alone.
fn check_ellipse_glass_is_the_glass_of_its_circle(harness: &mut CompositorTestHarness) {
    const DIAMETER: f32 = 200.0;
    const AT: [f32; 2] = [100.0, 50.0];
    let scene = || {
        vec![
            Quad::new()
                .at(0.0, 0.0)
                .size(W as f32, H as f32)
                .color(Color::WHITE),
            Quad::new()
                .at(80.0, 60.0)
                .size(80.0, 80.0)
                .color(Color::rgb(255, 0, 0)),
            Quad::new()
                .at(200.0, 100.0)
                .size(80.0, 80.0)
                .color(Color::rgb(0, 0, 255)),
        ]
    };
    let distance = |x: u32, y: u32| {
        let r = DIAMETER / 2.0;
        (x as f32 + 0.5 - AT[0] - r).hypot(y as f32 + 0.5 - AT[1] - r) - r
    };
    let plain = render_auto(harness, &scene(), wgpu::Color::WHITE);
    for (variant, name) in [
        (GlassVariant::Regular, "backdrop/glass_regular_circle"),
        (GlassVariant::Clear, "backdrop/glass_clear_circle"),
    ] {
        let glass = Material::glass(variant, ColorScheme::Light);
        let reach = shadow_reach(&glass);
        let draw = |harness: &mut CompositorTestHarness, shape: Style| {
            let mut quads = scene();
            quads.push(
                Quad::new()
                    .at(AT[0], AT[1])
                    .size(DIAMETER, DIAMETER)
                    .z(1.0)
                    .with_style(
                        shape
                            .background(Color::TRANSPARENT)
                            .with_material(glass.clone()),
                    ),
            );
            render_auto(harness, &quads, wgpu::Color::WHITE)
        };
        let ellipse = draw(harness, Style::new().shape(Shape::Ellipse));
        ellipse.capture(name);
        let rounded = draw(
            harness,
            Style::new().corner_radius(Radius::Px(DIAMETER / 2.0)),
        );
        assert_unchanged_beyond(&ellipse, &plain, distance, reach, name);
        compare_renders(name, &rounded.pixels, &ellipse.pixels, W, H, Fuzz::EXACT)
            .expect("an ellipse's glass is its circle's");
    }
}

/// Glass on a rotated quad frosts the rotated shape: past the turned
/// square and its halo the scene is untouched, including where the unturned
/// square would have reached, and inside it the checkerboard is blurred flat.
fn check_rotated_glass_frosts_its_rotated_shape(harness: &mut CompositorTestHarness) {
    const SIDE: f32 = 200.0;
    const RADIUS: f32 = 24.0;
    const CENTRE: [f32; 2] = [200.0, 150.0];
    const CHECKER: u32 = 20;
    let glass = Material::glass(GlassVariant::Clear, ColorScheme::Light);
    let reach = shadow_reach(&glass);
    let mut checkerboard = Vec::new();
    for row in 0..H / CHECKER {
        for col in 0..W / CHECKER {
            let shade = if (row + col) % 2 == 0 { 77 } else { 230 };
            checkerboard.push(
                Quad::new()
                    .at((col * CHECKER) as f32, (row * CHECKER) as f32)
                    .size(CHECKER as f32, CHECKER as f32)
                    .color(Color::rgb(shade, shade, shade)),
            );
        }
    }
    let id = register(harness, glass);
    let mut quads = checkerboard.clone();
    quads.push(
        Quad::new()
            .at(CENTRE[0] - SIDE / 2.0, CENTRE[1] - SIDE / 2.0)
            .size(SIDE, SIDE)
            .z(1.0)
            .color(Color::TRANSPARENT)
            .corner_radius(RADIUS)
            .rotate_degrees(45.0)
            .material(id),
    );
    let frame = render_auto(harness, &quads, wgpu::Color::WHITE);
    frame.capture("backdrop/glass_clear_rotated");
    let plain = render_auto(harness, &checkerboard, wgpu::Color::WHITE);

    let turned = |x: u32, y: u32| {
        let (sin, cos) = std::f32::consts::FRAC_PI_4.sin_cos();
        let p = [x as f32 + 0.5 - CENTRE[0], y as f32 + 0.5 - CENTRE[1]];
        sd_rounded_box(
            [p[0] * cos + p[1] * sin, -p[0] * sin + p[1] * cos],
            [SIDE / 2.0; 2],
            [RADIUS; 4],
        )
    };
    assert_unchanged_beyond(&frame, &plain, turned, reach, "rotated glass");
    let unturned_corner = (CENTRE[0] - SIDE / 2.0 + 4.0) as u32;
    assert!(
        turned(unturned_corner, unturned_corner - 50) > reach + CLEAR_OF_EDGE,
        "the check above must reach a corner of the unturned square"
    );

    // Within 16 px of the centre and of each tip of the turned square, the
    // squares' 153-level contrast is gone.
    let half_diagonal = SIDE / 2.0 * std::f32::consts::SQRT_2 - 40.0;
    for [cx, cy] in [
        CENTRE,
        [CENTRE[0], CENTRE[1] - half_diagonal],
        [CENTRE[0] + half_diagonal, CENTRE[1]],
    ] {
        let window: Vec<u8> = (0..16)
            .flat_map(|dy| (0..16).map(move |dx| (cx as u32 - 8 + dx, cy as u32 - 8 + dy)))
            .map(|(x, y)| frame.at(x, y)[1])
            .collect();
        let spread = window.iter().max().unwrap_or(&0) - window.iter().min().unwrap_or(&0);
        assert!(
            spread < 30,
            "rotated glass: around ({cx}, {cy}) the checkerboard still spans {spread} levels"
        );
    }
}

// =============================================================================
// Shadows
// =============================================================================

/// A glass panel's solid shadow darkens a uniform field by exactly its
/// coverage, and a caustic one lays the field's own colour over it instead,
/// saturated and brightened; the panel itself shows the field unchanged.
fn check_glass_shadows_darken_or_light_the_field(harness: &mut CompositorTestHarness) {
    const PANEL: Panel = Panel::new(150.0, 60.0, 100.0, 80.0, 16.0);
    let field = Color::rgb(26, 179, 51);
    let shadow = Color::BLACK.with_alpha(0.5);
    let (softness, offset) = (30.0, [0.0, 40.0]);
    let (saturation_boost, brightness_boost) = (1.2, 0.1);
    let solid = Material::new()
        .backdrop_blur(BackdropConfig::default().blur_radius(16.0))
        .shadow(softness, shadow, offset);
    let caustic = solid.clone().shadow_mode(ShadowMode::Caustic {
        saturation_boost,
        brightness_boost,
    });

    let field_rgb = linear_rgb(field);
    let luma = 0.299 * field_rgb[0] + 0.587 * field_rgb[1] + 0.114 * field_rgb[2];
    let caustic_rgb = field_rgb.map(|c| luma + (c - luma) * saturation_boost + brightness_boost);
    for (material, color, name) in [
        (solid, linear_rgb(shadow), "backdrop/caustic_shadow_solid"),
        (caustic, caustic_rgb, "backdrop/caustic_shadow_tint"),
    ] {
        let id = register(harness, material);
        let quads = [
            Quad::new()
                .at(0.0, 0.0)
                .size(W as f32, H as f32)
                .color(field),
            Quad::new()
                .at(PANEL.x, PANEL.y)
                .size(PANEL.width, PANEL.height)
                .z(1.0)
                .color(Color::TRANSPARENT)
                .corner_radius(PANEL.radius)
                .material(id),
        ];
        let frame = render_auto(harness, &quads, wgpu::Color::WHITE);
        frame.capture(name);

        let half = [PANEL.width / 2.0, PANEL.height / 2.0];
        let centre = [PANEL.x + half[0], PANEL.y + half[1]];
        let mut wrong = Vec::new();
        for (x, y) in frame.coordinates() {
            let d = PANEL.distance(x, y);
            let expected = if d < -CLEAR_OF_EDGE {
                field_rgb
            } else if d > CLEAR_OF_EDGE {
                let p = [
                    x as f32 + 0.5 - centre[0] - offset[0],
                    y as f32 + 0.5 - centre[1] - offset[1],
                ];
                let coverage = rounded_box_shadow(half, p, softness / 2.0, [PANEL.radius; 4]);
                over(field_rgb, color, shadow.alpha() * coverage)
            } else {
                continue;
            };
            if !stores(frame.at(x, y), expected) {
                wrong.push((x, y, expected));
            }
        }
        if let Some(&(x, y, expected)) = wrong.first() {
            panic!(
                "{name}: {} pixels differ from the field under the shadow's coverage, first \
                 ({x}, {y}) reads {:?} where {:?} belongs",
                wrong.len(),
                frame.at(x, y),
                expected.map(srgb_byte)
            );
        }
    }
}

/// A caustic shadow tints from the scene under each fragment: the average of
/// the scene at the fragment and 6 px either side of it on each axis. Over a
/// field split down the middle, the tint changes colour where the cross of
/// samples straddles the split, and nowhere else.
fn check_caustic_shadow_tints_from_scene_under_it(harness: &mut CompositorTestHarness) {
    const PANEL: Panel = Panel::new(150.0, 60.0, 100.0, 80.0, 16.0);
    const SPLIT: u32 = 200;
    const REACH: i32 = 6;
    let (left, right) = (Color::rgb(26, 179, 51), Color::rgb(51, 77, 204));
    let shadow = Color::BLACK.with_alpha(0.5);
    let (softness, offset) = (30.0, [0.0, 40.0]);
    let (saturation_boost, brightness_boost) = (1.2, 0.1);
    let caustic = Material::new()
        .backdrop_blur(BackdropConfig::default().blur_radius(16.0))
        .shadow(softness, shadow, offset)
        .shadow_mode(ShadowMode::Caustic {
            saturation_boost,
            brightness_boost,
        });
    let field = |x: i32| linear_rgb(if x < SPLIT as i32 { left } else { right });

    let id = register(harness, caustic);
    let quads = [
        Quad::new()
            .at(0.0, 0.0)
            .size(SPLIT as f32, H as f32)
            .color(left),
        Quad::new()
            .at(SPLIT as f32, 0.0)
            .size((W - SPLIT) as f32, H as f32)
            .color(right),
        Quad::new()
            .at(PANEL.x, PANEL.y)
            .size(PANEL.width, PANEL.height)
            .z(1.0)
            .color(Color::TRANSPARENT)
            .corner_radius(PANEL.radius)
            .material(id),
    ];
    let frame = render_auto(harness, &quads, wgpu::Color::WHITE);
    frame.capture("backdrop/caustic_shadow_split");

    let half = [PANEL.width / 2.0, PANEL.height / 2.0];
    let centre = [PANEL.x + half[0], PANEL.y + half[1]];
    let mut wrong = Vec::new();
    for (x, y) in frame
        .coordinates()
        .filter(|&(x, y)| PANEL.distance(x, y) > CLEAR_OF_EDGE)
    {
        let x = x as i32;
        let taps = [0, -REACH, REACH, 0, 0].map(|dx| field(x + dx));
        let light = [0, 1, 2].map(|c| taps.iter().map(|t| t[c]).sum::<f32>() / 5.0);
        let luma = 0.299 * light[0] + 0.587 * light[1] + 0.114 * light[2];
        let tint = light.map(|c| luma + (c - luma) * saturation_boost + brightness_boost);
        let p = [
            x as f32 + 0.5 - centre[0] - offset[0],
            y as f32 + 0.5 - centre[1] - offset[1],
        ];
        let coverage = rounded_box_shadow(half, p, softness / 2.0, [PANEL.radius; 4]);
        let expected = over(field(x), tint, shadow.alpha() * coverage);
        if !stores(frame.at(x as u32, y), expected) {
            wrong.push((x as u32, y, expected));
        }
    }
    if let Some(&(x, y, expected)) = wrong.first() {
        panic!(
            "{} shadow pixels differ from the tint of the scene under them, first ({x}, {y}) \
             reads {:?} where {:?} belongs",
            wrong.len(),
            frame.at(x, y),
            expected.map(srgb_byte)
        );
    }
}

// =============================================================================
// Paths
// =============================================================================

/// A material that only blurs (vibrancy 1, brightness 0) on a transparent
/// quad draws exactly the blur an explicit region of the same config draws.
fn check_blur_only_material_draws_its_explicit_region(harness: &mut CompositorTestHarness) {
    const PANEL: Panel = Panel::new(100.0, 75.0, 200.0, 150.0, 0.0);
    let config = BackdropConfig::default()
        .blur_radius(40.0)
        .vibrancy(1.0)
        .brightness(0.0);
    let squares = [
        (0.0, 0.0, W as f32, H as f32, Color::WHITE),
        (130.0, 100.0, 60.0, 60.0, Color::rgb(255, 0, 0)),
        (210.0, 120.0, 60.0, 60.0, Color::rgb(0, 0, 255)),
    ];
    let material = Material::new()
        .backdrop_blur(config)
        .build()
        .expect("material builds");
    let id = register(harness, material);
    let mut quads: Vec<Quad> = squares
        .iter()
        .map(|&(x, y, w, h, color)| Quad::new().at(x, y).size(w, h).color(color))
        .collect();
    quads.push(
        Quad::new()
            .at(PANEL.x, PANEL.y)
            .size(PANEL.width, PANEL.height)
            .z(1.0)
            .color(Color::TRANSPARENT)
            .material(id),
    );
    let auto = render_auto(harness, &quads, wgpu::Color::WHITE);
    auto.capture("backdrop/refractive_glass_no_displacement");

    let background: Vec<QuadInstance> = squares
        .iter()
        .map(|&(x, y, w, h, color)| QuadInstance::new().at(x, y).size(w, h).color(color))
        .collect();
    let explicit = render(harness, &background, &[PANEL.region(config)], &[]);
    compare_renders(
        "backdrop/refractive_glass_no_displacement",
        &explicit.pixels,
        &auto.pixels,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("a blur-only material draws its explicit region");
}

/// Measured glass materials, solid & caustic shadows, and the blur-only
/// auto-backdrop parity check sharing one 400 × 300 harness.
#[test]
#[ignore = "requires GPU backend"]
fn glass_materials_shadows_and_auto_backdrop() {
    let mut harness = harness(W, H);
    check_glass_tint_lies_over_finished_glass(&mut harness);
    check_ellipse_glass_is_the_glass_of_its_circle(&mut harness);
    check_rotated_glass_frosts_its_rotated_shape(&mut harness);
    check_glass_shadows_darken_or_light_the_field(&mut harness);
    check_caustic_shadow_tints_from_scene_under_it(&mut harness);
    check_blur_only_material_draws_its_explicit_region(&mut harness);
}
