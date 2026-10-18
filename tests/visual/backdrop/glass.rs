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
use lumina::compositor::{BackdropConfig, BackdropRegion};
use lumina::math::sdf::{rounded_box_shadow, sd_rounded_box, sd_rounded_box_smooth};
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
#[test]
#[ignore = "requires GPU backend"]
fn glass_tint_lies_over_the_finished_glass() {
    let tint = Color::srgba(0.2, 0.7, 0.3, 0.25);
    for (variant, name) in [
        (GlassVariant::Regular, "backdrop/glass_regular"),
        (GlassVariant::Clear, "backdrop/glass_clear"),
    ] {
        let mut harness = harness(W, H);
        let mut draw = |material: Material| {
            let id = register(&mut harness, material);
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
            render_auto(&mut harness, &quads, wgpu::Color::WHITE)
        };
        let glass = Material::glass(variant, ColorScheme::Light);
        let untinted = draw(glass.clone());
        let tinted = draw(glass.glass_tint(tint));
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
                let expected = over(untinted.linear(x, y), linear_rgb(tint), tint.a);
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
#[test]
#[ignore = "requires GPU backend"]
fn ellipse_glass_is_the_glass_of_its_circle() {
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
    for (variant, name) in [
        (GlassVariant::Regular, "backdrop/glass_regular_circle"),
        (GlassVariant::Clear, "backdrop/glass_clear_circle"),
    ] {
        let glass = Material::glass(variant, ColorScheme::Light);
        let reach = shadow_reach(&glass);
        let mut harness = harness(W, H);
        let mut draw = |shape: Style| {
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
            render_auto(&mut harness, &quads, wgpu::Color::WHITE)
        };
        let ellipse = draw(Style::new().shape(Shape::Ellipse));
        ellipse.capture(name);
        let rounded = draw(Style::new().corner_radius(Radius::Px(DIAMETER / 2.0)));
        let plain = render_auto(&mut harness, &scene(), wgpu::Color::WHITE);
        assert_unchanged_beyond(&ellipse, &plain, distance, reach, name);
        compare_renders(name, &rounded.pixels, &ellipse.pixels, W, H, Fuzz::EXACT)
            .expect("an ellipse's glass is its circle's");
    }
}

/// Glass on a rotated quad frosts the rotated shape: past the turned
/// square and its halo the scene is untouched, including where the unturned
/// square would have reached, and inside it the checkerboard is blurred flat.
#[test]
#[ignore = "requires GPU backend"]
fn rotated_glass_frosts_its_rotated_shape() {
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
    let mut harness = harness(W, H);
    let id = register(&mut harness, glass);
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
    let frame = render_auto(&mut harness, &quads, wgpu::Color::WHITE);
    frame.capture("backdrop/glass_clear_rotated");
    let plain = render_auto(&mut harness, &checkerboard, wgpu::Color::WHITE);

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
#[test]
#[ignore = "requires GPU backend"]
fn glass_shadows_darken_or_light_the_field_by_their_coverage() {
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
    let mut harness = harness(W, H);
    for (material, color, name) in [
        (solid, linear_rgb(shadow), "backdrop/caustic_shadow_solid"),
        (caustic, caustic_rgb, "backdrop/caustic_shadow_tint"),
    ] {
        let id = register(&mut harness, material);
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
        let frame = render_auto(&mut harness, &quads, wgpu::Color::WHITE);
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
                over(field_rgb, color, shadow.a * coverage)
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
#[test]
#[ignore = "requires GPU backend"]
fn a_caustic_shadow_tints_from_the_scene_under_it() {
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

    let mut harness = harness(W, H);
    let id = register(&mut harness, caustic);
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
    let frame = render_auto(&mut harness, &quads, wgpu::Color::WHITE);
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
        let expected = over(field(x), tint, shadow.a * coverage);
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
// Composed glass, judged by eye
// =============================================================================

/// Squares and translucent stripes to refract and tint, over a dark field.
fn colourful_stripes(field: Color) -> Vec<QuadInstance> {
    let mut quads = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(field),
    ];
    quads.extend((0..20).map(|i| {
        QuadInstance::new()
            .at(i as f32 * 20.0, 0.0)
            .size(10.0, H as f32)
            .color(if i % 2 == 0 {
                Color::srgb(0.3, 0.5, 0.8)
            } else {
                Color::srgb(0.8, 0.5, 0.3)
            })
    }));
    quads.extend((0..15).map(|i| {
        QuadInstance::new()
            .at(0.0, i as f32 * 20.0)
            .size(W as f32, 10.0)
            .color(if i % 2 == 0 {
                Color::srgba(0.2, 0.7, 0.4, 0.4)
            } else {
                Color::srgba(0.7, 0.2, 0.5, 0.4)
            })
    }));
    quads
}

/// A hand-built liquid glass on an explicit region (blur 12, a convex lens
/// at 0.25, squircle corners) under a 70% dark panel draws only inside its
/// squircle.
#[test]
#[ignore = "requires GPU backend"]
fn liquid_glass_region_draws_inside_its_squircle() {
    const PANEL: Panel = Panel::new(75.0, 50.0, 250.0, 200.0, 24.0);
    const SMOOTHING: f32 = 0.6;
    let mut config = BackdropConfig::default()
        .blur_radius(12.0)
        .vibrancy(1.05)
        .brightness(-0.05);
    config.displacement_shape = 1;
    config.displacement_strength = 0.25;
    config.displacement_ior = 1.5;
    config.corner_smoothing = SMOOTHING;
    let region = [BackdropRegion::new_rounded(
        PANEL.x,
        PANEL.y,
        PANEL.width,
        PANEL.height,
        [PANEL.radius; 4],
        config,
    )];
    let panel = [QuadInstance::new()
        .at(PANEL.x, PANEL.y)
        .size(PANEL.width, PANEL.height)
        .color(Color::srgba(0.1, 0.1, 0.12, 0.7))
        .corner_radii([PANEL.radius; 4])];

    let field = Color::srgb(0.15, 0.18, 0.22);
    let background = colourful_stripes(field);
    let mut harness = harness(W, H);
    let frame = render(&mut harness, &background, &region, &panel);
    frame.capture("backdrop/liquid_glass");
    let plain = super::render_plain(&mut harness, &background);
    let squircle = |x: u32, y: u32| {
        sd_rounded_box_smooth(
            [
                x as f32 + 0.5 - (PANEL.x + PANEL.width / 2.0),
                y as f32 + 0.5 - (PANEL.y + PANEL.height / 2.0),
            ],
            [PANEL.width / 2.0, PANEL.height / 2.0],
            [PANEL.radius; 4],
            SMOOTHING,
        )
    };
    assert_unchanged_beyond(&frame, &plain, squircle, 0.0, "liquid glass");
}

/// Measured regular glass over circles straddling its edges and corners draws
/// only within its halo.
#[test]
#[ignore = "requires GPU backend"]
fn regular_glass_over_edge_circles_draws_within_its_halo() {
    const PANEL: Panel = Panel::new(50.0, 50.0, 400.0, 300.0, 32.0);
    const WIDE: u32 = 500;
    const TALL: u32 = 400;
    let glass = Material::glass(GlassVariant::Regular, ColorScheme::Light);
    let reach = shadow_reach(&glass);
    let (right, bottom) = (PANEL.x + PANEL.width, PANEL.y + PANEL.height);
    let (cx, cy) = (PANEL.x + PANEL.width / 2.0, PANEL.y + PANEL.height / 2.0);
    let (edge, corner) = (60.0, 45.0);
    let circle = |x: f32, y: f32, r: f32, color: Color| {
        Quad::new()
            .at(x, y)
            .size(r * 2.0, r * 2.0)
            .color(color)
            .corner_radius(r)
    };
    let circles = vec![
        circle(
            PANEL.x - edge,
            cy - edge,
            edge,
            Color::srgba(0.2, 0.8, 0.9, 0.9),
        ),
        circle(
            right - edge,
            cy - edge,
            edge,
            Color::srgba(0.7, 0.3, 0.9, 0.9),
        ),
        circle(
            cx - edge,
            PANEL.y - edge,
            edge,
            Color::srgba(0.3, 0.8, 0.4, 0.9),
        ),
        circle(
            cx - edge,
            bottom - edge,
            edge,
            Color::srgba(0.9, 0.85, 0.2, 0.9),
        ),
        circle(
            PANEL.x - corner * 0.3,
            PANEL.y - corner * 0.3,
            corner,
            Color::srgba(0.9, 0.3, 0.3, 0.9),
        ),
        circle(
            right - corner * 1.7,
            PANEL.y - corner * 0.3,
            corner,
            Color::srgba(0.3, 0.4, 0.9, 0.9),
        ),
        circle(
            PANEL.x - corner * 0.3,
            bottom - corner * 1.7,
            corner,
            Color::srgba(0.95, 0.6, 0.2, 0.9),
        ),
        circle(
            right - corner * 1.7,
            bottom - corner * 1.7,
            corner,
            Color::srgba(0.95, 0.4, 0.7, 0.9),
        ),
    ];
    let clear = wgpu::Color {
        r: 0.05,
        g: 0.08,
        b: 0.15,
        a: 1.0,
    };
    let mut harness = pollster::block_on(CompositorTestHarness::new(WIDE, TALL)).expect("harness");
    let id = register(&mut harness, glass);
    let mut quads = circles.clone();
    quads.push(
        Quad::new()
            .at(PANEL.x, PANEL.y)
            .size(PANEL.width, PANEL.height)
            .color(Color::srgba(0.1, 0.1, 0.12, 0.7))
            .corner_radius(PANEL.radius)
            .material(id),
    );
    let auto = |harness: &mut CompositorTestHarness, quads: &[Quad]| {
        let pixels = harness
            .render_auto_backdrop(quads, clear, 0.0)
            .expect("frame renders");
        Frame::new(pixels, WIDE, TALL)
    };
    let frame = auto(&mut harness, &quads);
    frame.capture("backdrop/liquid_glass_demo_replica");
    let plain = auto(&mut harness, &circles);
    assert_unchanged_beyond(
        &frame,
        &plain,
        |x, y| PANEL.distance(x, y),
        reach,
        "regular glass over edge circles",
    );
}

/// The liquid_glass_v2 preset (squircle, convex lens, blur, specular, a
/// caustic shadow, a hairline border) draws only within its shadow's reach.
#[test]
#[ignore = "requires GPU backend"]
fn liquid_glass_v2_draws_within_its_shadow() {
    const PANEL: Panel = Panel::new(100.0, 70.0, 200.0, 120.0, 24.0);
    let glass = Material::liquid_glass_v2();
    let reach = shadow_reach(&glass);
    let scene = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(Color::srgb(0.95, 0.9, 0.8)),
        Quad::new()
            .at(60.0, 40.0)
            .size(120.0, 220.0)
            .z(0.1)
            .color(Color::srgb(0.9, 0.25, 0.2)),
        Quad::new()
            .at(220.0, 40.0)
            .size(120.0, 220.0)
            .z(0.1)
            .color(Color::srgb(0.15, 0.4, 0.9)),
    ];
    let mut harness = harness(W, H);
    let id = register(&mut harness, glass);
    let mut quads = scene.clone();
    quads.push(
        Quad::new()
            .at(PANEL.x, PANEL.y)
            .size(PANEL.width, PANEL.height)
            .z(1.0)
            .color(Color::TRANSPARENT)
            .corner_radius(PANEL.radius)
            .material(id),
    );
    let frame = render_auto(&mut harness, &quads, wgpu::Color::WHITE);
    frame.capture("backdrop/liquid_glass_v2_static");
    let plain = render_auto(&mut harness, &scene, wgpu::Color::WHITE);
    assert_unchanged_beyond(
        &frame,
        &plain,
        |x, y| PANEL.distance(x, y),
        reach,
        "liquid glass v2",
    );
}

// =============================================================================
// Paths
// =============================================================================

/// A material that only blurs (vibrancy 1, brightness 0) on a transparent
/// quad draws exactly the blur an explicit region of the same config draws.
#[test]
#[ignore = "requires GPU backend"]
fn a_blur_only_material_draws_its_explicit_region() {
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
    let mut harness = harness(W, H);
    let material = Material::new()
        .backdrop_blur(config)
        .build()
        .expect("material builds");
    let id = register(&mut harness, material);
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
    let auto = render_auto(&mut harness, &quads, wgpu::Color::WHITE);
    auto.capture("backdrop/liquid_glass_no_displacement");

    let background: Vec<QuadInstance> = squares
        .iter()
        .map(|&(x, y, w, h, color)| QuadInstance::new().at(x, y).size(w, h).color(color))
        .collect();
    let explicit = render(&mut harness, &background, &[PANEL.region(config)], &[]);
    compare_renders(
        "backdrop/liquid_glass_no_displacement",
        &explicit.pixels,
        &auto.pixels,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("a blur-only material draws its explicit region");
}
