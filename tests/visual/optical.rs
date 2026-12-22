//! Optical materials: the specular highlight, the bevel, the surface effects
//! and smoothed corners, all drawn by the SDF pass.
//!
//! Each test checks what an effect is documented to do against the render:
//! where it lands and where it leaves the fill alone, how a parameter moves
//! it, what holds still over time. Colours are compared in linear light,
//! where white laid over a colour `c` at alpha `a` gives `c + a(1 - c)`, so
//! an overlay's alpha reads straight back off the frame. Every scene also
//! goes to review (`lumina::testing::capture`), which is where a change to how
//! an effect looks shows up.

use crate::common::area::CLEAR_OF_EDGE;
use crate::common::frame::{Frame, linear_rgb, over, stores};
use lumina::api::{Color, Quad};
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext, HeadlessError};
use lumina::math::sdf::sd_rounded_box_smooth;
use lumina::testing::{CompositorHarnessError, CompositorTestHarness, Fuzz, compare_renders};
use lumina::{ColorScheme, Dropped, GlassVariant, LightingMode, Material, SurfaceEffect};

/// One headless target and the materials registered on it.
struct Scene {
    ctx: HeadlessContext,
}

impl Scene {
    fn new(width: u32, height: u32) -> Self {
        let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(width, height)))
            .expect("headless context");
        Self { ctx }
    }

    fn material(&mut self, material: impl Into<Material>) -> u32 {
        self.ctx
            .compositor_mut()
            .materials_mut()
            .expect("compositor initialized")
            .get_or_insert(material)
    }

    /// Draws `quads` over `clear`, a linear-light colour, at `time` seconds.
    fn render(&mut self, quads: &[QuadInstance], clear: [f32; 3], time: f64) -> Frame {
        let [r, g, b] = clear.map(f64::from);
        self.ctx
            .render_at_time(quads, wgpu::Color { r, g, b, a: 1.0 }, time)
            .expect("frame renders");
        let (width, height) = self.ctx.dimensions();
        Frame::new(self.ctx.read_pixels().expect("read pixels"), width, height)
    }
}

/// The alpha, per channel, at which `overlay` laid over `base` gives `pixel`.
fn alpha_over(pixel: [f32; 3], base: [f32; 3], overlay: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| (pixel[i] - base[i]) / (overlay[i] - base[i]))
}

/// The alpha of white over `base` that gives `pixel`, averaged over the channels.
fn white_alpha(pixel: [f32; 3], base: [f32; 3]) -> f32 {
    alpha_over(pixel, base, [1.0; 3]).iter().sum::<f32>() / 3.0
}

/// A card's rect and corner shape: the quad is drawn from it and the CPU
/// distance field is evaluated from it, so the two cannot disagree on where
/// the card is.
#[derive(Debug, Clone, Copy)]
struct Card {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radii: [f32; 4],
    smoothing: f32,
}

impl Card {
    /// The 300 × 200 card at (50, 50) that most scenes here draw in a 400 × 300 frame.
    const fn standard(radius: f32) -> Self {
        Self::at(50.0, 50.0, 300.0, 200.0, radius)
    }

    const fn at(x: f32, y: f32, width: f32, height: f32, radius: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
            radii: [radius; 4],
            smoothing: 0.0,
        }
    }

    fn quad(self, color: Color, material: u32) -> QuadInstance {
        QuadInstance::new()
            .at(self.x, self.y)
            .size(self.width, self.height)
            .color(color)
            .material(material)
            .corner_radii(self.radii)
    }

    /// Signed distance from pixel `(x, y)`'s centre to the card's edge,
    /// negative inside.
    fn distance(self, x: u32, y: u32) -> f32 {
        let p = [
            x as f32 + 0.5 - (self.x + self.width / 2.0),
            y as f32 + 0.5 - (self.y + self.height / 2.0),
        ];
        sd_rounded_box_smooth(
            p,
            [self.width / 2.0, self.height / 2.0],
            self.radii,
            self.smoothing,
        )
    }

    /// Where the card-normalised position `(u, v)` falls, in pixels: `(0, 0)`
    /// is the card's top-left corner and `(1, 1)` its bottom-right, the space
    /// a material's light position is given in.
    fn point(self, u: f32, v: f32) -> [f32; 2] {
        [self.x + u * self.width, self.y + v * self.height]
    }

    /// The card-normalised position of `point`, in pixels.
    fn normalised(self, point: [f32; 2]) -> [f32; 2] {
        [
            (point[0] - self.x) / self.width,
            (point[1] - self.y) / self.height,
        ]
    }
}

/// Asserts that every pixel outside every card stores the frame's clear
/// colour, `background`, and that they all store the same bytes.
fn assert_nothing_outside(frame: &Frame, cards: &[Card], background: [f32; 3], what: &str) {
    let corner = frame.at(0, 0);
    assert!(
        stores(corner, background),
        "{what}: the background reads {corner:?}, not the clear colour"
    );
    let strays: Vec<(u32, u32)> = frame
        .coordinates()
        .filter(|&(x, y)| cards.iter().all(|c| c.distance(x, y) > CLEAR_OF_EDGE))
        .filter(|&(x, y)| frame.at(x, y) != corner)
        .collect();
    assert!(
        strays.is_empty(),
        "{what}: {} pixels outside the card differ from the background, first {:?} reading {:?}",
        strays.len(),
        strays[0],
        frame.at(strays[0].0, strays[0].1)
    );
}

/// A card as drawn: its fill, inside a border of `border_width` px.
struct Bordered {
    card: Card,
    fill: Color,
    border_width: f32,
    border: Color,
}

/// Asserts that every pixel clear of an edge shows what the CPU distance field
/// says lies there: the background outside every card, the border colour
/// laid over the fill within a card's border, and the fill inside it, the
/// same bytes across the card.
fn assert_follows_distance_field(frame: &Frame, cards: &[Bordered], background: [f32; 3]) {
    assert_nothing_outside(
        frame,
        &cards.iter().map(|c| c.card).collect::<Vec<_>>(),
        background,
        "outside",
    );
    for (index, drawn) in cards.iter().enumerate() {
        let fill = linear_rgb(drawn.fill);
        let border = over(fill, linear_rgb(drawn.border), drawn.border.alpha());
        let (mut fill_bytes, mut border_pixels, mut wrong) = (None, 0usize, Vec::new());
        for (x, y) in frame.coordinates() {
            let d = drawn.card.distance(x, y);
            let pixel = frame.at(x, y);
            if d < -drawn.border_width - CLEAR_OF_EDGE {
                let first = *fill_bytes.get_or_insert(pixel);
                if pixel != first || !stores(pixel, fill) {
                    wrong.push((x, y, d, pixel, "fill"));
                }
            } else if d > -drawn.border_width + CLEAR_OF_EDGE && d < -CLEAR_OF_EDGE {
                border_pixels += 1;
                if !stores(pixel, border) {
                    wrong.push((x, y, d, pixel, "border"));
                }
            }
        }
        assert!(
            fill_bytes.is_some() && border_pixels > 20,
            "card {index}: the scene leaves too little fill or border to check ({border_pixels} \
             border pixels)"
        );
        if let Some(&(x, y, d, pixel, belongs)) = wrong.first() {
            panic!(
                "card {index} ({:?}): {} pixels disagree with the distance field, first ({x}, {y}) \
                 at {d:.2} px reads {pixel:?} where the {belongs} belongs",
                drawn.card,
                wrong.len()
            );
        }
    }
}

/// Where a highlight of white over `base` is centred inside `card`, and its
/// peak alpha. A highlight's top is flat to within a byte, so its brightest
/// pixel can sit a pixel or two off centre. The centre is instead the
/// centroid of the pixels at half the peak or more that join the brightest
/// one: a region symmetric about the highlight that a rim lit elsewhere on
/// the card does not reach.
fn highlight(frame: &Frame, card: Card, base: [f32; 3]) -> ([f32; 2], f32) {
    let alpha = |(x, y): (u32, u32)| white_alpha(frame.linear(x, y), base);
    let inside = |(x, y): (u32, u32)| card.distance(x, y) < -CLEAR_OF_EDGE;
    let (brightest, peak) = frame
        .coordinates()
        .filter(|&p| inside(p))
        .map(|p| (p, alpha(p)))
        .fold(((0, 0), f32::MIN), |best, next| {
            if next.1 > best.1 { next } else { best }
        });
    let mut seen = std::collections::HashSet::from([brightest]);
    let mut pending = vec![brightest];
    let (mut sum, mut count) = ([0.0_f32; 2], 0.0_f32);
    while let Some((x, y)) = pending.pop() {
        sum = [sum[0] + x as f32 + 0.5, sum[1] + y as f32 + 0.5];
        count += 1.0;
        for next in [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ] {
            if next.0 < frame.width
                && next.1 < frame.height
                && inside(next)
                && alpha(next) >= peak / 2.0
                && seen.insert(next)
            {
                pending.push(next);
            }
        }
    }
    ([sum[0] / count, sum[1] / count], peak)
}

/// Asserts that `found` lies within half a pixel of `expected` on each axis.
fn assert_near(found: [f32; 2], expected: [f32; 2], what: &str) {
    assert!(
        (found[0] - expected[0]).abs() <= 0.5 && (found[1] - expected[1]).abs() <= 0.5,
        "{what}: found at {found:?}, expected at {expected:?}"
    );
}

/// Asserts that the frame is its own mirror image about its vertical centre
/// line, to within a level per channel.
fn assert_mirror_symmetric(frame: &Frame, what: &str) {
    let asymmetric = frame
        .coordinates()
        .filter(|&(x, y)| {
            let (a, b) = (frame.at(x, y), frame.at(frame.width - 1 - x, y));
            a.iter().zip(b).any(|(a, b)| a.abs_diff(b) > 1)
        })
        .count();
    assert_eq!(
        asymmetric, 0,
        "{what}: pixels differ from their mirror image"
    );
}

// =============================================================================
// Specular highlight
// =============================================================================

/// A static specular highlight is a Gaussian of white centred on the light
/// position: its peak lands where `light_position` puts it, its strength
/// follows `intensity`, and its width narrows with `power` as 1/√power. A
/// highlight that reaches a fill's deep interior must also keep the interior
/// fill fast path from drawing it away.
///
/// Fresnel also brightens a card's rim, most where the rim faces the light:
/// checked directly on the first highlight's frame (same card, fill, light,
/// and specular parameters — zero extra renders).
fn check_specular_and_fresnel(scene: &mut Scene) {
    struct Highlight {
        name: &'static str,
        intensity: f32,
        power: f32,
        light: [f32; 2],
        fill: Color,
        radius: f32,
        clear: [f32; 3],
    }
    let highlights = [
        Highlight {
            name: "optical/specular_static",
            intensity: 0.8,
            power: 32.0,
            light: [0.3, 0.3],
            fill: Color::srgb(0.3, 0.5, 0.7),
            radius: 24.0,
            clear: [1.0; 3],
        },
        Highlight {
            name: "optical/specular_high_intensity",
            intensity: 1.0,
            power: 64.0,
            light: [0.5, 0.2],
            fill: Color::srgb(0.2, 0.2, 0.25),
            radius: 16.0,
            clear: [0.0; 3],
        },
    ];

    let [
        (first_frame, soft_peak, soft_width),
        (_, sharp_peak, sharp_width),
    ] = highlights.each_ref().map(|h| {
        let card = Card::standard(h.radius);
        let material = scene.material(
            Material::new()
                .specular(h.intensity, h.power)
                .light_position(h.light[0], h.light[1])
                .build()
                .expect("material"),
        );
        let frame = scene.render(&[card.quad(h.fill, material)], h.clear, 0.0);
        frame.capture(h.name);
        assert_nothing_outside(&frame, &[card], h.clear, h.name);

        let base = linear_rgb(h.fill);
        let light = card.point(h.light[0], h.light[1]);
        let (centre, peak_alpha) = highlight(&frame, card, base);
        assert_near(centre, light, &format!("{}: the highlight", h.name));

        // Half the peak's alpha, walking right from the light along its row.
        let row = light[1] as u32;
        let alpha = |x: u32| white_alpha(frame.linear(x, row), base);
        let first = light[0] as u32 + 1;
        let x = (first..card.x as u32 + card.width as u32)
            .find(|&x| alpha(x) < peak_alpha / 2.0)
            .expect("the highlight falls below half its peak inside the card");
        let (before, after) = (alpha(x - 1), alpha(x));
        let half_width = x as f32 - 0.5 + (before - peak_alpha / 2.0) / (before - after) - light[0];
        (frame, peak_alpha, half_width)
    });

    let peaks = sharp_peak / soft_peak;
    let intensities = highlights[1].intensity / highlights[0].intensity;
    assert!(
        (peaks / intensities - 1.0).abs() < 0.03,
        "peak alphas {soft_peak:.3} and {sharp_peak:.3} should stand as the intensities do, \
         {intensities:.3}"
    );
    let widths = soft_width / sharp_width;
    let expected = (highlights[1].power / highlights[0].power).sqrt();
    assert!(
        (widths / expected - 1.0).abs() < 0.05,
        "half widths {soft_width:.2} and {sharp_width:.2} px should stand as √(power) does, \
         {expected:.3}"
    );

    // Fresnel rim on `highlights[0]`: two and a half pixels inside each edge
    // at mid-height, far below the highlight's reach, inside the rim.
    let base = linear_rgb(highlights[0].fill);
    let left = white_alpha(first_frame.linear(52, 150), base);
    let right = white_alpha(first_frame.linear(347, 150), base);
    assert!(
        right > 0.03 && left > 1.5 * right,
        "rim alpha {left:.3} on the lit left edge, {right:.3} on the right"
    );
    let interior = first_frame.at(250, 180);
    assert!(
        stores(interior, base),
        "the interior away from rim and light reads {interior:?}, not the fill"
    );
}

/// A specular highlight and a bevel on a translucent card: the interior away
/// from both is the fill laid over the background, the highlight still peaks
/// on the light, and the bevel darkens the edge facing away from it.
fn check_specular_and_bevel(scene: &mut Scene) {
    let card = Card::standard(20.0);
    let fill = Color::srgba(0.85, 0.9, 0.95, 0.9);
    let clear = [0.1, 0.12, 0.15];
    let material = scene.material(
        Material::new()
            .specular(0.6, 48.0)
            .light_position(0.4, 0.25)
            .bevel(0.3, 6.0)
            .build()
            .expect("material"),
    );
    let frame = scene.render(&[card.quad(fill, material)], clear, 0.0);
    frame.capture("optical/specular_and_inset");
    assert_nothing_outside(&frame, &[card], clear, "specular and bevel");

    let base = over(clear, linear_rgb(fill), fill.alpha());
    let interior = frame.at(300, 200);
    assert!(
        stores(interior, base),
        "the interior reads {interior:?}, not the fill over the background"
    );
    let (centre, _) = highlight(&frame, card, base);
    assert_near(centre, card.point(0.4, 0.25), "the highlight");
    let shaded = frame.linear(200, 247);
    assert!(
        shaded[1] < base[1] * 0.9,
        "the bevel leaves the bottom edge at {shaded:?}, no darker than the interior {base:?}"
    );
}

/// With the light at top centre, the bevel lightens the band along the top
/// edge and darkens the one along the bottom, both within `spread` of the
/// edge; deeper in, the fill is untouched, and the whole card mirrors about
/// its vertical centre line as the light does.
fn check_bevel_band(scene: &mut Scene) {
    let card = Card::standard(12.0);
    let fill = Color::srgb(0.9, 0.9, 0.9);
    let spread = 8.0;
    let material = scene.material(
        Material::new()
            .bevel(0.6, spread)
            .build()
            .expect("material"),
    );
    let frame = scene.render(&[card.quad(fill, material)], [1.0; 3], 0.0);
    frame.capture("optical/inset_shadow");

    assert_nothing_outside(&frame, &[card], [1.0; 3], "bevel");
    assert_mirror_symmetric(&frame, "bevel lit from top centre");
    let base = linear_rgb(fill);
    let untouched = frame
        .coordinates()
        .filter(|&(x, y)| card.distance(x, y) < -spread - CLEAR_OF_EDGE)
        .find(|&(x, y)| !stores(frame.at(x, y), base));
    assert_eq!(
        untouched, None,
        "a pixel deeper than the bevel's spread differs from the fill"
    );

    let (top, bottom) = (frame.linear(200, 52), frame.linear(200, 247));
    assert!(
        top[1] > base[1] * 1.02 && bottom[1] < base[1] * 0.8,
        "top band {top:?} should be lighter and bottom band {bottom:?} darker than the fill \
         {base:?}"
    );
}

/// The bevel's shadow side shades toward `bevel_color`, at its alpha times the
/// bevel's intensity where the band is deepest: the darkest pixel along the
/// bottom edge lies on the line from the fill to that colour, the same
/// distance along it in every channel.
fn check_bevel_color(scene: &mut Scene) {
    let card = Card::standard(16.0);
    let fill = Color::srgb(0.7, 0.75, 0.85);
    let shade = Color::srgba(0.1, 0.2, 0.4, 0.8);
    let (intensity, spread) = (0.5, 12.0);
    let material = scene.material(
        Material::new()
            .bevel(intensity, spread)
            .bevel_color(shade)
            .build()
            .expect("material"),
    );
    let frame = scene.render(&[card.quad(fill, material)], [1.0; 3], 0.0);
    frame.capture("optical/bevel_colored");
    assert_nothing_outside(&frame, &[card], [1.0; 3], "coloured bevel");

    let base = linear_rgb(fill);
    let bottom = (card.y + card.height) as u32;
    let darkest = (bottom - spread as u32..bottom)
        .min_by(|&a, &b| frame.linear(200, a)[1].total_cmp(&frame.linear(200, b)[1]))
        .expect("a band");
    let alphas = alpha_over(frame.linear(200, darkest), base, linear_rgb(shade));
    let expected = intensity * shade.alpha();
    assert!(
        alphas.iter().all(|a| (a - expected).abs() < 0.03),
        "the band's darkest pixel, row {darkest}, sits {alphas:?} of the way from the fill to \
         the bevel colour; expected {expected} in every channel"
    );
}

// =============================================================================
// Dynamic lighting
// =============================================================================

/// Animated lighting moves the highlight round a circle centred on the light
/// position, its radius set by the lighting strength: the peak seen at four
/// moments sits at one distance from the light every time, and half the
/// strength draws half the circle.
fn check_animated_lighting(scene: &mut Scene) {
    let card = Card::standard(24.0);
    let fill = Color::srgb(0.3, 0.5, 0.7);
    let base = linear_rgb(fill);
    // Off the card's centre, so a circle about the centre would not pass.
    let light = [0.4, 0.4];
    let lit = |scene: &mut Scene, name: &str, strength: f32, time: f64| {
        let material = scene.material(
            Material::new()
                .specular(0.8, 32.0)
                .light_position(light[0], light[1])
                .dynamic_lighting(LightingMode::Animated, strength)
                .build()
                .expect("material"),
        );
        let frame = scene.render(&[card.quad(fill, material)], [1.0; 3], time);
        frame.capture(name);
        let (centre, _) = highlight(&frame, card, base);
        let at = card.normalised(centre);
        (at, (at[0] - light[0]).hypot(at[1] - light[1]))
    };

    // The light turns at half a radian a second, so these are quarter turns.
    let peaks = [0, 1, 2, 3].map(|turn| {
        let name = format!("optical/animated_lighting_turn_{turn}");
        lit(
            &mut *scene,
            &name,
            1.0,
            f64::from(turn) * std::f64::consts::PI,
        )
    });
    // A pixel of the card's height, in card-normalised units.
    let pixel = 1.0 / card.height;
    let radius = peaks[0].1;
    assert!(radius > 10.0 * pixel, "the highlight stays at the light");
    for (at, distance) in peaks {
        assert!(
            (distance - radius).abs() <= pixel,
            "the peak at {at:?} lies {distance:.4} from the light, off the circle of radius \
             {radius:.4} through {:?}",
            peaks[0].0
        );
    }
    assert!(
        peaks.windows(2).all(|w| w[0].0 != w[1].0),
        "the highlight does not move: {peaks:?}"
    );

    let (_, half) = lit(scene, "optical/animated_lighting_half_strength", 0.5, 0.0);
    assert!(
        (half - radius / 2.0).abs() <= pixel,
        "half the strength puts the peak {half:.4} from the light, not {:.4}",
        radius / 2.0
    );
}

/// Cursor-driven specular lighting (`LightingMode::Cursor`) tracks the pointer
/// across the card on both the clipped (`render_clipped_quads` + damage
/// tracker) and non-clipped paths, handles the card center without NaN, scales
/// accurately at 2× HiDPI, and updates inside cached scroll containers.
#[test]
#[ignore = "requires GPU backend"]
fn cursor_lighting_tracks_pointer_across_paths() {
    use lumina::Style;
    use lumina::backend::CursorPosition;
    use lumina::layout::{ClippedQuadGroup, ScrollContainerInfo};

    let card = Card::standard(24.0);
    let fill = Color::srgb(0.3, 0.5, 0.7);
    let base = linear_rgb(fill);

    let make_quad = |strength: f32| {
        let mat = Material::new()
            .specular(0.8, 32.0)
            .light_position(0.5, 0.0)
            .bevel(0.2, 12.0)
            .dynamic_lighting(LightingMode::Cursor, strength);
        Quad::new()
            .at(card.x, card.y)
            .size(card.width, card.height)
            .with_style(
                Style::new()
                    .background(fill)
                    .corner_radius(lumina::Radius::Px(card.radii[0]))
                    .with_material(mat),
            )
    };
    let unclipped_group = |quad: Quad| {
        let mut g = ClippedQuadGroup::default();
        g.quads = vec![quad];
        g
    };

    // 1. Clipped path across consecutive frames on one context (exercises
    //    `render_clipped_quads` + `plan_clipped_damage` cursor invalidation).
    let mut clipped_ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(400, 300)))
        .expect("headless context");
    let full_quad = make_quad(1.0);
    let cases = [
        ("optical/cursor_lighting_left", [110.0, 90.0], [0.2, 0.2]),
        ("optical/cursor_lighting_center", [200.0, 150.0], [0.5, 0.5]),
        ("optical/cursor_lighting_right", [290.0, 210.0], [0.8, 0.8]),
    ];
    for (name, [cx, cy], expected_norm) in cases {
        let cursor = CursorPosition::at(cx, cy);
        let pixels = clipped_ctx
            .frame(wgpu::Color::WHITE)
            .clipped_groups(vec![unclipped_group(full_quad.clone())])
            .cursor(&cursor)
            .render()
            .expect("clipped cursor render");
        let frame = Frame::new(pixels, 400, 300);
        frame.capture(name);

        let (centre, peak) = highlight(&frame, card, base);
        let got = card.normalised(centre);
        assert!(
            peak > 0.35,
            "{name}: highlight peak too faint ({peak:.3}) at {got:?}"
        );
        assert!(
            (got[0] - expected_norm[0]).abs() < 0.03 && (got[1] - expected_norm[1]).abs() < 0.03,
            "{name}: clipped highlight landed at {got:?}, expected {expected_norm:?}"
        );
    }

    // Half-strength blends halfway between base light (0.5, 0.0) and cursor (0.2, 0.8) → (0.35, 0.40).
    let half_cursor = CursorPosition::at(110.0, 210.0);
    let half_pixels = clipped_ctx
        .frame(wgpu::Color::WHITE)
        .clipped_groups(vec![unclipped_group(make_quad(0.5))])
        .cursor(&half_cursor)
        .render()
        .expect("half strength render");
    let half_frame = Frame::new(half_pixels, 400, 300);
    let (half_centre, _) = highlight(&half_frame, card, base);
    let half_norm = card.normalised(half_centre);
    assert!(
        (half_norm[0] - 0.35).abs() < 0.03 && (half_norm[1] - 0.40).abs() < 0.03,
        "half strength landed at {half_norm:?}, expected [0.35, 0.40]"
    );

    // 2. Non-clipped path (`render_with_auto_backdrop`) agrees with the clipped path.
    let mut flat_ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(400, 300)))
        .expect("headless context");
    let right_cursor = CursorPosition::at(290.0, 210.0);
    let flat_pixels = flat_ctx
        .frame(wgpu::Color::WHITE)
        .quads(std::slice::from_ref(&full_quad))
        .cursor(&right_cursor)
        .render()
        .expect("non-clipped cursor render");
    let flat_frame = Frame::new(flat_pixels, 400, 300);
    let (flat_centre, _) = highlight(&flat_frame, card, base);
    let flat_norm = card.normalised(flat_centre);
    assert!(
        (flat_norm[0] - 0.8).abs() < 0.03 && (flat_norm[1] - 0.8).abs() < 0.03,
        "non-clipped highlight landed at {flat_norm:?}, expected [0.8, 0.8]"
    );

    // 3. 2× HiDPI: logical cursor (290, 210) lands at physical (580, 420), not (290, 210).
    let mut hidpi_ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(800, 600)))
        .expect("hidpi headless context");
    hidpi_ctx.compositor_mut().set_scale_factor(2.0);
    let hidpi_pixels = hidpi_ctx
        .frame(wgpu::Color::WHITE)
        .clipped_groups(vec![unclipped_group(full_quad.clone())])
        .cursor(&right_cursor)
        .render()
        .expect("hidpi cursor render");
    let hidpi_frame = Frame::new(hidpi_pixels, 800, 600);
    let card_2x = Card::at(
        card.x * 2.0,
        card.y * 2.0,
        card.width * 2.0,
        card.height * 2.0,
        card.radii[0] * 2.0,
    );
    let (hidpi_centre, _) = highlight(&hidpi_frame, card_2x, base);
    let hidpi_norm = card_2x.normalised(hidpi_centre);
    assert!(
        (hidpi_norm[0] - 0.8).abs() < 0.03 && (hidpi_norm[1] - 0.8).abs() < 0.03,
        "2× HiDPI highlight landed at {hidpi_norm:?}, expected [0.8, 0.8]"
    );

    // 4. Cached scroll container RTT (`content_layer_cache`): a scroll container
    //    holding a cursor-lit card must stay non-quiescent and update its RTT
    //    when the cursor moves.
    let mut scroll_ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(400, 300)))
        .expect("scroll headless context");
    let mut scroll_group = ClippedQuadGroup::default();
    scroll_group.clip_rect = Some([0.0, 0.0, 400.0, 300.0]);
    scroll_group.quads = vec![full_quad];
    scroll_group.scroll_container_key = Some("scroller".into());
    let mut scroll_info = ScrollContainerInfo::default();
    scroll_info.key = "scroller".into();
    scroll_info.bounds = [0.0, 0.0, 400.0, 300.0];
    scroll_info.clip = [0.0, 0.0, 400.0, 300.0];
    let render_scroll = |ctx: &mut HeadlessContext, cursor: &CursorPosition| {
        let device = ctx.device().clone();
        let queue = ctx.queue().clone();
        let view = ctx.render_target().view.clone();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("cursor scroll test"),
        });
        ctx.compositor_mut()
            .render_clipped_quads(
                &mut encoder,
                &view,
                std::slice::from_ref(&scroll_group),
                Some(Color::WHITE),
                0.0,
                None,
                1,
                std::slice::from_ref(&scroll_info),
                &[],
                true,
                Some(cursor),
            )
            .expect("scroll cursor render");
        queue.submit(std::iter::once(encoder.finish()));
        Frame::new(ctx.read_pixels().expect("read pixels"), 400, 300)
    };
    let s1 = render_scroll(&mut scroll_ctx, &CursorPosition::at(110.0, 90.0));
    assert!(
        !scroll_ctx
            .compositor()
            .valid_content_layer_keys(1)
            .contains("scroller"),
        "scroll container with a cursor-lit card must not mark itself reusable"
    );
    let s2 = render_scroll(&mut scroll_ctx, &CursorPosition::at(290.0, 210.0));
    let (c1, _) = highlight(&s1, card, base);
    let (c2, _) = highlight(&s2, card, base);
    let n1 = card.normalised(c1);
    let n2 = card.normalised(c2);
    assert!(
        (n1[0] - 0.2).abs() < 0.03 && (n2[0] - 0.8).abs() < 0.03,
        "scroll RTT cursor lighting did not track: frame1={n1:?}, frame2={n2:?}"
    );

    // 5. No active cursor (`None` or untouched `CursorPosition::new()`) keeps
    //    the material's resting base light position instead of pulling
    //    highlights toward (0, 0), matching `LightingMode::Static` exactly.
    let static_mat = Material::new()
        .specular(0.8, 32.0)
        .light_position(0.5, 0.0)
        .bevel(0.2, 12.0)
        .dynamic_lighting(LightingMode::Static, 1.0);
    let static_quad = Quad::new()
        .at(card.x, card.y)
        .size(card.width, card.height)
        .with_style(
            Style::new()
                .background(fill)
                .corner_radius(lumina::Radius::Px(card.radii[0]))
                .with_material(static_mat),
        );
    let static_pixels = flat_ctx
        .frame(wgpu::Color::WHITE)
        .quads(std::slice::from_ref(&static_quad))
        .render()
        .expect("static light render");
    let no_cursor_quad = make_quad(1.0);
    let no_cursor_pixels = flat_ctx
        .frame(wgpu::Color::WHITE)
        .quads(std::slice::from_ref(&no_cursor_quad))
        .render()
        .expect("no cursor render");
    let untouched = CursorPosition::new();
    let untouched_pixels = flat_ctx
        .frame(wgpu::Color::WHITE)
        .quads(std::slice::from_ref(&no_cursor_quad))
        .cursor(&untouched)
        .render()
        .expect("untouched cursor render");
    assert_eq!(
        no_cursor_pixels, static_pixels,
        "LightingMode::Cursor with no cursor must match LightingMode::Static"
    );
    assert_eq!(
        untouched_pixels, static_pixels,
        "LightingMode::Cursor with untouched CursorPosition::new() must match LightingMode::Static"
    );
}

// =============================================================================
// Backdrop reporting
// =============================================================================

/// Glass is drawn by a backdrop pass, which `render_to_view` and a
/// `render_instances` call given no backdrop regions do not have: there the
/// card draws its own fill alone, and the frame says so.
/// `render_with_auto_backdrop` composites the backdrop, and drops nothing.
#[test]
#[ignore = "requires GPU backend"]
fn glass_without_a_backdrop_pass_is_reported() {
    let glass = Material::glass(GlassVariant::Regular, ColorScheme::Light);
    let card = Card::standard(24.0);
    let fill = Color::srgba(0.1, 0.1, 0.12, 0.7);
    let dropped_once =
        |report: &lumina::FidelityReport| report.dropped(Dropped::SimplePathBackdrop) == 1;

    let mut scene = Scene::new(400, 300);
    let id = scene.material(glass.clone());
    let error = scene
        .ctx
        .render(&[card.quad(fill, id)], wgpu::Color::WHITE)
        .expect_err("render_to_view has no backdrop pass");
    assert!(
        matches!(&error, HeadlessError::ContentDropped(report) if dropped_once(report)),
        "{error}"
    );

    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300)).expect("harness");
    let id = harness
        .compositor_mut()
        .materials_mut()
        .expect("compositor initialized")
        .get_or_insert(glass.clone());
    let error = harness
        .render_simple(&[card.quad(fill, id)], wgpu::Color::WHITE)
        .expect_err("render_instances without regions has no backdrop pass");
    assert!(
        matches!(&error, CompositorHarnessError::ContentDropped(report) if dropped_once(report)),
        "{error}"
    );

    let quad = Quad::new()
        .at(card.x, card.y)
        .size(card.width, card.height)
        .corner_radius(24.0)
        .color(fill)
        .with_material(glass);
    harness
        .render_auto_backdrop(&[quad], wgpu::Color::WHITE, 0.0)
        .expect("the backdrop pass draws the glass");
}

// =============================================================================
// Surface effects
// =============================================================================

/// A surface effect's fixture: the card it draws on and what lies under it.
struct Effect {
    name: &'static str,
    effect: SurfaceEffect,
    intensity: f32,
    chromatic: f32,
    speed: f32,
    specular: (f32, f32),
    /// The card's colour, sRGB with straight alpha.
    fill: [f32; 4],
    clear: [f32; 3],
    time: f64,
}

impl Effect {
    const STATIC: Self = Self {
        name: "optical/surface_effect_static",
        effect: SurfaceEffect::Static,
        intensity: 0.15,
        chromatic: 1.5,
        speed: 1.0,
        specular: (0.2, 16.0),
        fill: [0.3, 0.6, 0.9, 0.8],
        clear: [0.05, 0.05, 0.08],
        time: 1.0,
    };
    const SHIMMER: Self = Self {
        name: "optical/surface_effect_shimmer",
        effect: SurfaceEffect::Shimmer,
        intensity: 0.2,
        chromatic: 1.3,
        speed: 2.0,
        specular: (0.15, 12.0),
        fill: [1.0, 0.7, 0.4, 0.75],
        clear: [0.05, 0.05, 0.08],
        time: 1.5,
    };
    const PULSE: Self = Self {
        name: "optical/surface_effect_pulse",
        effect: SurfaceEffect::Pulse,
        intensity: 0.25,
        chromatic: 1.6,
        speed: 1.5,
        specular: (0.3, 12.0),
        fill: [0.4, 0.7, 1.0, 0.7],
        clear: [0.02, 0.03, 0.06],
        time: 2.0,
    };
    const RIPPLE: Self = Self {
        name: "optical/surface_effect_ripple",
        effect: SurfaceEffect::Ripple,
        intensity: 0.3,
        chromatic: 1.4,
        speed: 1.0,
        specular: (0.2, 16.0),
        fill: [0.3, 0.8, 0.7, 0.75],
        clear: [0.02, 0.05, 0.08],
        time: 1.0,
    };
    const CARD: Card = Card::standard(16.0);

    /// Renders the effect at `speed` and `time`; `None` draws the card's
    /// specular alone.
    fn render(&self, scene: &mut Scene, effect: Option<(f32, f64)>) -> Frame {
        let specular = Material::new().specular(self.specular.0, self.specular.1);
        let (material, time) = match effect {
            Some((speed, time)) => (
                specular
                    .surface_effect(self.effect, self.intensity)
                    .surface_effect_chromatic(self.chromatic)
                    .surface_effect_speed(speed),
                time,
            ),
            None => (specular, self.time),
        };
        let id = scene.material(material.build().expect("material"));
        let [r, g, b, a] = self.fill;
        scene.render(
            &[Self::CARD.quad(Color::srgba(r, g, b, a), id)],
            self.clear,
            time,
        )
    }
}

/// The static effect lights the card's edges and does not move: the frame at
/// one second equals the frame at none, and the centre is the specular-only
/// card. Its chromatic amount splits the edge light's colour: at 1 the light
/// is white, past it red rises and blue falls.
fn check_static_surface_effect(scene: &mut Scene) {
    let fixture = Effect::STATIC;
    let frame = fixture.render(scene, Some((fixture.speed, fixture.time)));
    frame.capture(fixture.name);
    assert_nothing_outside(&frame, &[Effect::CARD], fixture.clear, fixture.name);
    assert_mirror_symmetric(&frame, fixture.name);

    let still = fixture.render(scene, Some((fixture.speed, 0.0)));
    compare_renders(
        "optical/surface_effect_static_still",
        &still.pixels,
        &frame.pixels,
        frame.width,
        frame.height,
        Fuzz::EXACT,
    )
    .expect("the static effect does not change with time");

    let plain = fixture.render(scene, None);
    let (centre, plain_centre) = (frame.at(200, 150), plain.at(200, 150));
    assert!(
        centre
            .iter()
            .zip(plain_centre)
            .all(|(a, b)| a.abs_diff(b) <= 1),
        "the effect reaches the card's centre: {centre:?} against {plain_centre:?} without it"
    );

    // At full intensity, so the split stands well clear of rounding.
    let mut edge = |chromatic: f32| {
        let strong = Effect {
            intensity: 1.0,
            chromatic,
            ..Effect::STATIC
        };
        strong
            .render(scene, Some((strong.speed, strong.time)))
            .at(54, 150)
    };
    let (white, split) = (edge(1.0), edge(2.0));
    assert!(
        split[0] >= white[0] + 4 && split[2] + 4 <= white[2],
        "chromatic 2 lights the edge {split:?}, against {white:?} at chromatic 1: red should \
         rise and blue fall"
    );
}

/// An animated surface effect runs on its speed times the time and nothing
/// else: twice the speed at half the time draws the same frame, and a quarter
/// second later draws a different one. Pulse and ripple also spread radially
/// from the card's centre, so their frames mirror about the vertical centre
/// line (checked directly on the already-rendered frames — zero extra renders).
fn check_animated_and_radial_surface_effects(scene: &mut Scene) {
    for (fixture, radial) in [
        (Effect::SHIMMER, false),
        (Effect::PULSE, true),
        (Effect::RIPPLE, true),
    ] {
        let frame = fixture.render(scene, Some((fixture.speed, fixture.time)));
        frame.capture(fixture.name);
        assert_nothing_outside(&frame, &[Effect::CARD], fixture.clear, fixture.name);
        if radial {
            assert_mirror_symmetric(&frame, fixture.name);
        }

        let doubled = fixture.render(scene, Some((2.0 * fixture.speed, fixture.time / 2.0)));
        compare_renders(
            &format!("{}_doubled_speed", fixture.name),
            &frame.pixels,
            &doubled.pixels,
            frame.width,
            frame.height,
            Fuzz::EXACT,
        )
        .expect("only speed × time moves the effect");

        let later = fixture.render(scene, Some((fixture.speed, fixture.time + 0.25)));
        let moved = frame
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(later.pixels.as_chunks::<4>().0)
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            moved > 1000,
            "{}: a quarter second moves only {moved} pixels",
            fixture.name
        );
    }
}

/// Specular highlight, Fresnel rim, bevel, dynamic lighting, and static &
/// animated surface effects sharing one 400 × 300 `Scene`.
#[test]
#[ignore = "requires GPU backend"]
fn optical_lighting_bevel_and_surface_effects() {
    let mut scene = Scene::new(400, 300);
    check_specular_and_fresnel(&mut scene);
    check_specular_and_bevel(&mut scene);
    check_bevel_band(&mut scene);
    check_bevel_color(&mut scene);
    check_animated_lighting(&mut scene);
    check_static_surface_effect(&mut scene);
    check_animated_and_radial_surface_effects(&mut scene);
}

// =============================================================================
// Corner smoothing
// =============================================================================

/// The 2 px half-black border every corner scene draws, so the border band's
/// outer and inner edges both show where the distance field puts them.
fn bordered(card: Card, fill: Color, border: Color) -> Bordered {
    Bordered {
        card,
        fill,
        border_width: 2.0,
        border,
    }
}

fn render_bordered(scene: &mut Scene, cards: &[Bordered]) -> Frame {
    let quads: Vec<QuadInstance> = cards
        .iter()
        .map(|drawn| {
            let material = scene.material(
                Material::new()
                    .corner_smoothing(drawn.card.smoothing)
                    .border(drawn.border_width, drawn.border)
                    .build()
                    .expect("material"),
            );
            drawn.card.quad(drawn.fill, material)
        })
        .collect();
    scene.render(&quads, [1.0; 3], 0.0)
}

/// Corner smoothing across smoothing levels (0, 0.6, 1.0), distinct radii,
/// wide aspect ratios, and asymmetric per-corner radii, sharing one 500 × 350
/// `Scene`: each render's silhouette and border follow
/// `math::sdf::sd_rounded_box_smooth`.
#[test]
#[ignore = "requires GPU backend"]
fn corner_smoothing_follows_the_distance_field() {
    let mut scene = Scene::new(500, 350);

    // Smoothing from a circular arc (0) through continuous squircle curvature (0.6)
    // to the smoothest (1).
    for (smoothing, name) in [
        (0.0, "optical/corner_smoothing_0"),
        (0.6, "optical/corner_smoothing_06"),
        (1.0, "optical/corner_smoothing_10"),
    ] {
        let card = Card {
            smoothing,
            ..Card::standard(40.0)
        };
        let drawn = [bordered(
            card,
            Color::srgb(0.9, 0.9, 0.95),
            Color::srgba(0.0, 0.0, 0.0, 0.5),
        )];
        let frame = render_bordered(&mut scene, &drawn);
        frame.capture(name);
        assert_follows_distance_field(&frame, &drawn, [1.0; 3]);
    }

    // A smoothed corner keeps its radius: at smoothing 0.6, radius 15 and
    // radius 50 draw different corners, each where the distance field puts it.
    let drawn = [
        bordered(
            Card {
                smoothing: 0.6,
                ..Card::at(25.0, 50.0, 200.0, 200.0, 15.0)
            },
            Color::srgb(0.95, 0.90, 0.90),
            Color::srgba(0.8, 0.2, 0.2, 0.9),
        ),
        bordered(
            Card {
                smoothing: 0.6,
                ..Card::at(275.0, 50.0, 200.0, 200.0, 50.0)
            },
            Color::srgb(0.90, 0.90, 0.95),
            Color::srgba(0.2, 0.2, 0.8, 0.9),
        ),
    ];
    let frame = render_bordered(&mut scene, &drawn);
    frame.capture("optical/squircle_radius_ignored");
    assert_follows_distance_field(&frame, &drawn, [1.0; 3]);

    // Smoothed corners on wide cards leave the long sides flat: the edge
    // extension caps at half the short side, and the sides between the corners
    // run straight where the distance field puts them.
    let drawn = [
        bordered(
            Card::at(30.0, 25.0, 440.0, 100.0, 40.0),
            Color::srgb(0.85, 0.90, 0.95),
            Color::srgba(0.2, 0.4, 0.8, 0.9),
        ),
        bordered(
            Card {
                smoothing: 0.6,
                ..Card::at(30.0, 150.0, 440.0, 100.0, 40.0)
            },
            Color::srgb(0.95, 0.88, 0.88),
            Color::srgba(0.8, 0.2, 0.3, 0.9),
        ),
        bordered(
            Card {
                smoothing: 0.6,
                ..Card::at(30.0, 275.0, 440.0, 60.0, 25.0)
            },
            Color::srgb(0.95, 0.93, 0.85),
            Color::srgba(0.8, 0.2, 0.3, 0.9),
        ),
    ];
    let frame = render_bordered(&mut scene, &drawn);
    frame.capture("optical/squircle_aspect_ratio");
    assert_follows_distance_field(&frame, &drawn, [1.0; 3]);

    // Each corner of a smoothed card takes its own radius: one 50 px corner
    // and three 10 px ones, circular and smoothed, all where the distance
    // field puts them.
    let radii = [50.0, 10.0, 10.0, 10.0];
    let drawn = [
        bordered(
            Card {
                radii,
                ..Card::at(25.0, 50.0, 200.0, 200.0, 0.0)
            },
            Color::srgb(0.88, 0.95, 0.90),
            Color::srgba(0.2, 0.5, 0.3, 0.9),
        ),
        bordered(
            Card {
                radii,
                smoothing: 0.6,
                ..Card::at(275.0, 50.0, 200.0, 200.0, 0.0)
            },
            Color::srgb(0.93, 0.88, 0.95),
            Color::srgba(0.5, 0.2, 0.5, 0.9),
        ),
    ];
    let frame = render_bordered(&mut scene, &drawn);
    frame.capture("optical/squircle_asymmetric_radii");
    assert_follows_distance_field(&frame, &drawn, [1.0; 3]);
}
