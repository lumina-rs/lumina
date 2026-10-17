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

use lumina::api::{Color, Quad, srgb_u8_to_linear};
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext, HeadlessError};
use lumina::math::sdf::sd_rounded_box_smooth;
use lumina::testing::{
    CompositorHarnessError, CompositorTestHarness, Fuzz, capture, compare_renders,
};
use lumina::{ColorScheme, Dropped, GlassVariant, LightingMode, Material, SurfaceEffect};

/// How far a pixel centre must sit from an edge for its coverage to be all or
/// nothing. The coverage estimator's 3×3 cells lie within √2/3 px of the
/// centre and each ramps over a sixth of a pixel, so coverage is exact past
/// 0.64 px; the rest is room for the GPU's distance to differ from the CPU's.
const CLEAR_OF_EDGE: f32 = 0.75;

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
        Frame {
            pixels: self.ctx.read_pixels().expect("read pixels"),
            width,
            height,
        }
    }
}

/// A frame read back from an sRGB target.
struct Frame {
    pixels: Vec<u8>,
    width: u32,
    height: u32,
}

impl Frame {
    fn at(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        [
            self.pixels[i],
            self.pixels[i + 1],
            self.pixels[i + 2],
            self.pixels[i + 3],
        ]
    }

    fn linear(&self, x: u32, y: u32) -> [f32; 3] {
        let [r, g, b, _] = self.at(x, y);
        [r, g, b].map(srgb_u8_to_linear)
    }

    fn coordinates(&self) -> impl Iterator<Item = (u32, u32)> + use<> {
        let (width, height) = (self.width, self.height);
        (0..height).flat_map(move |y| (0..width).map(move |x| (x, y)))
    }

    fn capture(&self, name: &str) {
        capture(name, &self.pixels, self.width, self.height).expect("capture");
    }
}

/// The 8-bit sRGB encoding of a linear-light value, as an sRGB target stores it.
fn srgb_byte(linear: f32) -> u8 {
    let c = linear.clamp(0.0, 1.0);
    let encoded = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round() as u8
}

/// Whether `pixel` stores the linear colour `expected`, to within a level of
/// rounding per channel.
fn stores(pixel: [u8; 4], expected: [f32; 3]) -> bool {
    pixel
        .iter()
        .zip(expected)
        .all(|(&got, want)| got.abs_diff(srgb_byte(want)) <= 1)
}

fn linear_rgb(color: Color) -> [f32; 3] {
    [color.r, color.g, color.b]
}

/// `top` laid over `bottom` at alpha `alpha`, in linear light.
fn over(bottom: [f32; 3], top: [f32; 3], alpha: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| bottom[i] + (top[i] - bottom[i]) * alpha)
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
        let border = over(fill, linear_rgb(drawn.border), drawn.border.a);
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
#[test]
#[ignore = "requires GPU backend"]
fn specular_peaks_at_the_light_and_narrows_with_power() {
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

    let mut scene = Scene::new(400, 300);
    let [(soft_peak, soft_width), (sharp_peak, sharp_width)] = highlights.each_ref().map(|h| {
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
        (peak_alpha, half_width)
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
}

/// Fresnel brightens a card's rim, most where the rim faces the light: with
/// the light up and left of centre, the left edge outshines the right, and
/// the interior away from both the rim and the light keeps its fill.
#[test]
#[ignore = "requires GPU backend"]
fn fresnel_rim_brightens_the_edge_facing_the_light() {
    let mut scene = Scene::new(400, 300);
    let card = Card::standard(24.0);
    let fill = Color::srgb(0.3, 0.5, 0.7);
    let material = scene.material(
        Material::new()
            .specular(0.8, 32.0)
            .light_position(0.3, 0.3)
            .build()
            .expect("material"),
    );
    let frame = scene.render(&[card.quad(fill, material)], [1.0; 3], 0.0);
    let base = linear_rgb(fill);

    // Two and a half pixels inside each edge at mid-height: far below the
    // highlight's reach, inside the rim.
    let left = white_alpha(frame.linear(52, 150), base);
    let right = white_alpha(frame.linear(347, 150), base);
    assert!(
        right > 0.03 && left > 1.5 * right,
        "rim alpha {left:.3} on the lit left edge, {right:.3} on the right"
    );
    let interior = frame.at(250, 180);
    assert!(
        stores(interior, base),
        "the interior away from rim and light reads {interior:?}, not the fill"
    );
}

/// A specular highlight and a bevel on a translucent card: the interior away
/// from both is the fill laid over the background, the highlight still peaks
/// on the light, and the bevel darkens the edge facing away from it.
#[test]
#[ignore = "requires GPU backend"]
fn specular_and_bevel_compose_over_a_translucent_fill() {
    let mut scene = Scene::new(400, 300);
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

    let base = over(clear, linear_rgb(fill), fill.a);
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
#[test]
#[ignore = "requires GPU backend"]
fn bevel_shades_its_band_and_leaves_the_interior() {
    let mut scene = Scene::new(400, 300);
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
#[test]
#[ignore = "requires GPU backend"]
fn bevel_color_tints_the_shadow_side() {
    let mut scene = Scene::new(400, 300);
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
    let expected = intensity * shade.a;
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
#[test]
#[ignore = "requires GPU backend"]
fn animated_lighting_circles_the_light_position() {
    let mut scene = Scene::new(400, 300);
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
            &mut scene,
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

    let (_, half) = lit(
        &mut scene,
        "optical/animated_lighting_half_strength",
        0.5,
        0.0,
    );
    assert!(
        (half - radius / 2.0).abs() <= pixel,
        "half the strength puts the peak {half:.4} from the light, not {:.4}",
        radius / 2.0
    );
}

// =============================================================================
// Presets
// =============================================================================

/// The SDF-pass presets draw inside their cards and nowhere else. Each is a
/// choice of look whose stages the tests above check one at a time, so the
/// look itself is left to review.
#[test]
#[ignore = "requires GPU backend"]
fn presets_draw_inside_their_cards() {
    let presets: [(&str, Material, Color, f32, [f32; 3]); 5] = [
        (
            "optical/preset_holographic",
            Material::holographic(),
            Color::srgba(0.2, 0.4, 0.6, 0.7),
            16.0,
            [0.02, 0.03, 0.05],
        ),
        (
            "optical/preset_machined_metal",
            Material::machined_metal(),
            Color::srgb(0.7, 0.72, 0.75),
            8.0,
            [1.0; 3],
        ),
        (
            "optical/preset_touch_surface",
            Material::touch_surface(),
            Color::srgb(0.15, 0.18, 0.22),
            12.0,
            [0.08, 0.08, 0.1],
        ),
        (
            "optical/preset_chrome_bar",
            Material::chrome_bar(),
            Color::srgba(0.85, 0.87, 0.9, 0.9),
            16.0,
            [1.0; 3],
        ),
        (
            "optical/preset_energy_field",
            Material::energy_field(),
            Color::srgba(0.2, 0.6, 0.9, 0.6),
            20.0,
            [0.02, 0.04, 0.08],
        ),
    ];
    let mut scene = Scene::new(400, 300);
    scene.ctx.allow_dropped(
        Dropped::SimplePathBackdrop,
        "holographic and chrome_bar blur their backdrop, which this path does not draw; \
         their SDF stages are what is checked here",
    );
    for (name, preset, fill, radius, clear) in presets {
        let card = Card::standard(radius);
        let material = scene.material(preset);
        let frame = scene.render(&[card.quad(fill, material)], clear, 0.0);
        frame.capture(name);
        assert_nothing_outside(&frame, &[card], clear, name);
    }
}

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
#[test]
#[ignore = "requires GPU backend"]
fn static_surface_effect_lights_the_edges_and_holds_still() {
    let mut scene = Scene::new(400, 300);
    let fixture = Effect::STATIC;
    let frame = fixture.render(&mut scene, Some((fixture.speed, fixture.time)));
    frame.capture(fixture.name);
    assert_nothing_outside(&frame, &[Effect::CARD], fixture.clear, fixture.name);
    assert_mirror_symmetric(&frame, fixture.name);

    let still = fixture.render(&mut scene, Some((fixture.speed, 0.0)));
    compare_renders(
        "optical/surface_effect_static_still",
        &still.pixels,
        &frame.pixels,
        frame.width,
        frame.height,
        Fuzz::EXACT,
    )
    .expect("the static effect does not change with time");

    let plain = fixture.render(&mut scene, None);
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
            .render(&mut scene, Some((strong.speed, strong.time)))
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
/// second later draws a different one.
#[test]
#[ignore = "requires GPU backend"]
fn animated_surface_effects_run_on_speed_times_time() {
    let mut scene = Scene::new(400, 300);
    for fixture in [Effect::SHIMMER, Effect::PULSE, Effect::RIPPLE] {
        let frame = fixture.render(&mut scene, Some((fixture.speed, fixture.time)));
        frame.capture(fixture.name);
        assert_nothing_outside(&frame, &[Effect::CARD], fixture.clear, fixture.name);

        let doubled = fixture.render(&mut scene, Some((2.0 * fixture.speed, fixture.time / 2.0)));
        compare_renders(
            &format!("{}_doubled_speed", fixture.name),
            &frame.pixels,
            &doubled.pixels,
            frame.width,
            frame.height,
            Fuzz::EXACT,
        )
        .expect("only speed × time moves the effect");

        let later = fixture.render(&mut scene, Some((fixture.speed, fixture.time + 0.25)));
        let moved = frame
            .pixels
            .chunks_exact(4)
            .zip(later.pixels.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            moved > 1000,
            "{}: a quarter second moves only {moved} pixels",
            fixture.name
        );
    }
}

/// Pulse and ripple spread from the card's centre, so with the light at top
/// centre their frames mirror about the card's vertical centre line.
#[test]
#[ignore = "requires GPU backend"]
fn radial_surface_effects_centre_on_the_card() {
    let mut scene = Scene::new(400, 300);
    for fixture in [Effect::PULSE, Effect::RIPPLE] {
        let frame = fixture.render(&mut scene, Some((fixture.speed, fixture.time)));
        assert_mirror_symmetric(&frame, fixture.name);
    }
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

/// Corner smoothing from a circular arc (0) through Apple's continuous corner
/// (0.6) to the smoothest (1): each render's silhouette and border follow
/// `math::sdf::sd_rounded_box_smooth` at that smoothing.
#[test]
#[ignore = "requires GPU backend"]
fn corner_smoothing_follows_the_distance_field() {
    let mut scene = Scene::new(400, 300);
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
}

/// A smoothed corner keeps its radius: at smoothing 0.6, radius 15 and radius
/// 50 draw different corners, each where the distance field puts it.
#[test]
#[ignore = "requires GPU backend"]
fn smoothed_corners_keep_their_radius() {
    let mut scene = Scene::new(500, 300);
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
}

/// Smoothed corners on wide cards leave the long sides flat: the edge
/// extension caps at half the short side, and the sides between the corners
/// run straight where the distance field puts them.
#[test]
#[ignore = "requires GPU backend"]
fn smoothed_corners_keep_long_sides_flat() {
    let mut scene = Scene::new(500, 350);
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
}

/// Each corner of a smoothed card takes its own radius: one 50 px corner and
/// three 10 px ones, circular and smoothed, all where the distance field puts
/// them.
#[test]
#[ignore = "requires GPU backend"]
fn smoothed_corners_keep_per_corner_radii() {
    let mut scene = Scene::new(500, 300);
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
