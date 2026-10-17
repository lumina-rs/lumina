//! Displacement shapes: where each one makes its region sample the scene.
//!
//! The scene behind the region is a ramp that names its own coordinates: a
//! gradient in encoded sRGB whose red byte counts the columns from 72 on, so
//! each pixel centre stores a whole byte, and in a second render the green
//! byte counts the rows from 22 on. The colour a region pixel shows then
//! reads back as the scene position it sampled, to within the blur's
//! softening of the ramp (under half a pixel here), and each
//! shape's documented geometry is checked against that: the lenses magnify or
//! minify about the centre and refract at the edge, the ripple pushes along
//! the radius in waves, the swirl turns about the centre. The striped scenes
//! the shapes used to be judged by still go to review under their old names.

use super::{Frame, Panel, harness, render, render_plain};
use lumina::Gradient;
use lumina::api::{Color, Quad, Style};
use lumina::backend::buffers::QuadInstance;
use lumina::compositor::BackdropConfig;
use lumina::testing::CompositorTestHarness;

const W: u32 = super::W;
const H: u32 = super::H;

/// The region every shape is drawn in: 160 × 140 with 20 px corners.
const PANEL: Panel = Panel::new(120.0, 80.0, 160.0, 140.0, 20.0);
/// The centres of the ramps' first column and row, which store byte 0: 48 px
/// left of and 58 px above the region, so 256 bytes span it with room on both
/// sides.
const RAMP_X: f32 = 72.5;
const RAMP_Y: f32 = 22.5;

const CENTRE: [f32; 2] = [PANEL.x + PANEL.width / 2.0, PANEL.y + PANEL.height / 2.0];
const HALF: [f32; 2] = [PANEL.width / 2.0, PANEL.height / 2.0];

/// The frame filled with one gradient, black to full red (`horizontal`) or
/// green, a byte per pixel from `RAMP_X` or `RAMP_Y` on and clamped past the
/// ends. One quad has no seams for its edges' antialiasing to show through.
fn ramp(harness: &mut CompositorTestHarness, horizontal: bool) -> Vec<QuadInstance> {
    let (start, length, angle, end) = if horizontal {
        (RAMP_X, W as f32, 0.0, Color::rgb(255, 0, 0))
    } else {
        (RAMP_Y, H as f32, 90.0, Color::rgb(0, 255, 0))
    };
    let gradient = Gradient::linear(angle)
        .stop(Color::BLACK, start / length)
        .stop(end, (start + 255.0) / length)
        .in_srgb()
        .build();
    vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .with_style(Style::new().inline_gradient(gradient))
            .to_instance(harness.compositor_mut()),
    ]
}

/// Where each region pixel sampled the scene, read off the two ramps.
struct Sampled {
    x: Frame,
    y: Frame,
    /// How far a reading runs past the true position, by column and by row.
    /// The blur averages the ramp in linear light, where its bytes are not
    /// evenly spaced, so a blurred reading runs high: by half a pixel at the
    /// ramp's dark end, a fifth at its bright end.
    offset: [Vec<f32>; 2],
}

impl Sampled {
    /// The readings as the region leaves them. The capture runs at full
    /// density: at half density its texels straddle pairs of the ramp's
    /// pixels, and which pairs depends on where the capture starts, so a
    /// reading could step a pixel with the capture's padding alone.
    fn raw(config: &BackdropConfig) -> Self {
        let mut harness = harness(W, H);
        let region = [PANEL.region(BackdropConfig {
            capture_scale: 1.0,
            ..*config
        })];
        let columns = ramp(&mut harness, true);
        let x = render(&mut harness, &columns, &region, &[]);
        let rows = ramp(&mut harness, false);
        let y = render(&mut harness, &rows, &region, &[]);
        Self {
            x,
            y,
            offset: [vec![0.0; W as usize], vec![0.0; H as usize]],
        }
    }

    /// The readings corrected by the offsets the same region shows with its
    /// displacement off, averaged down each column and along each row.
    fn take(config: &BackdropConfig) -> Self {
        let still = Self::raw(&BackdropConfig {
            displacement_shape: 0,
            displacement_strength: 0.0,
            ..*config
        });
        let mut sums = [
            vec![(0.0_f32, 0.0_f32); W as usize],
            vec![(0.0, 0.0); H as usize],
        ];
        for (p, s) in still.inside() {
            for axis in 0..2 {
                let line = &mut sums[axis][p[axis] as usize];
                *line = (line.0 + s[axis] - p[axis], line.1 + 1.0);
            }
        }
        let offset = sums.map(|lines| {
            let means: Vec<Option<f32>> = lines
                .iter()
                .map(|&(sum, n)| (n > 0.0).then(|| sum / n))
                .collect();
            // Lines the region does not cross take the nearest line's offset.
            (0..means.len())
                .map(|i| {
                    let nearest = (0..means.len())
                        .filter_map(|j| means[j].map(|m| (i.abs_diff(j), m)))
                        .min_by_key(|&(d, _)| d);
                    nearest.map_or(0.0, |(_, m)| m)
                })
                .collect()
        });
        Self {
            offset,
            ..Self::raw(config)
        }
    }

    /// The scene position pixel `(x, y)` sampled, as a pixel-centre coordinate.
    fn at(&self, x: u32, y: u32) -> [f32; 2] {
        let read = [
            RAMP_X + f32::from(self.x.at(x, y)[0]),
            RAMP_Y + f32::from(self.y.at(x, y)[1]),
        ];
        [0, 1].map(|axis| {
            let lines = &self.offset[axis];
            let line = (read[axis] as usize).min(lines.len() - 1);
            read[axis] - lines[line]
        })
    }

    /// Every region pixel clear of the edge, with its centre and the position
    /// it sampled.
    fn inside(&self) -> impl Iterator<Item = ([f32; 2], [f32; 2])> + '_ {
        self.x
            .coordinates()
            .filter(|&(x, y)| PANEL.inside(x, y))
            .map(|(x, y)| ([x as f32 + 0.5, y as f32 + 0.5], self.at(x, y)))
    }
}

/// A pixel centre in the region's own space: `(0, 0)` at its top-left
/// corner, `(1, 1)` at its bottom-right, where the shapes are defined.
fn to_uv(p: [f32; 2]) -> [f32; 2] {
    [
        (p[0] - PANEL.x) / PANEL.width,
        (p[1] - PANEL.y) / PANEL.height,
    ]
}

fn from_uv(uv: [f32; 2]) -> [f32; 2] {
    [
        PANEL.x + uv[0] * PANEL.width,
        PANEL.y + uv[1] * PANEL.height,
    ]
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// How far, in px on each axis, a reading may lie from where a sample was
/// predicted: a reading is a whole pixel, so up to half a pixel off; the blur
/// and the half-density capture soften the ramp by up to half a pixel more
/// (0.4 px on average at σ 6, measured without displacement); and the rest
/// is room for the GPU's float arithmetic to differ from the CPU's.
const READING: f32 = 1.25;

/// How far the mean reading may fall short of or overshoot the predicted
/// displacement, along it, in px. The softening above shifts every reading
/// one way, which cancels over a field symmetric about the centre; a shape
/// whose strength is off by a fifth misses by 0.25 px or more.
const MEAN_ALONG: f32 = 0.2;

/// Asserts that every region pixel sampled within `READING` px, on each axis,
/// of where `expected` says, wherever `expected` has an answer that lies
/// inside the region (past it, the capture's padding ends), and that on
/// average the samples move as far as predicted.
fn assert_samples(sampled: &Sampled, expected: impl Fn([f32; 2]) -> Option<[f32; 2]>, what: &str) {
    let mut checked = 0usize;
    // How far the worst sample landed, the pixel, where it sampled and where
    // it should have.
    type Miss = (f32, [f32; 2], [f32; 2], [f32; 2]);
    let mut worst: Option<Miss> = None;
    let (mut along, mut moving) = (0.0_f32, 0usize);
    for (p, s) in sampled.inside() {
        let Some(e) = expected(p) else { continue };
        let uv = to_uv(e);
        if !(0.0..=1.0).contains(&uv[0]) || !(0.0..=1.0).contains(&uv[1]) {
            continue;
        }
        checked += 1;
        let off = (s[0] - e[0]).abs().max((s[1] - e[1]).abs());
        if off > READING && worst.is_none_or(|w| off > w.0) {
            worst = Some((off, p, s, e));
        }
        let shift = distance(e, p);
        if shift > 1.0 {
            moving += 1;
            along += ((s[0] - e[0]) * (e[0] - p[0]) + (s[1] - e[1]) * (e[1] - p[1])) / shift;
        }
    }
    assert!(checked > 1000, "{what}: only {checked} pixels to check");
    if let Some((off, p, s, e)) = worst {
        panic!("{what}: the pixel at {p:?} sampled {s:?}, {off:.2} px from {e:?}");
    }
    if moving > 0 {
        let mean = along / moving as f32;
        assert!(
            mean.abs() <= MEAN_ALONG,
            "{what}: over {moving} displaced pixels the samples land {mean:.2} px beyond where \
             predicted, along the displacement"
        );
    }
}

/// Asserts that the field is its own mirror image about both of the region's
/// centre lines, to within `tolerance` px on each axis.
fn assert_mirror_symmetric(sampled: &Sampled, tolerance: f32, what: &str) {
    for (p, s) in sampled.inside() {
        let mirrored = [2.0 * CENTRE[0] - p[0], 2.0 * CENTRE[1] - p[1]];
        let m = sampled.at(mirrored[0] as u32, mirrored[1] as u32);
        let reflected = [2.0 * CENTRE[0] - m[0], 2.0 * CENTRE[1] - m[1]];
        assert!(
            (s[0] - reflected[0]).abs() <= tolerance && (s[1] - reflected[1]).abs() <= tolerance,
            "{what}: {p:?} sampled {s:?}, but its mirror image {mirrored:?} sampled {m:?}"
        );
    }
}

fn shape(displacement_shape: u32, blur_radius: f32, strength: f32, ior: f32) -> BackdropConfig {
    BackdropConfig {
        blur_radius,
        displacement_shape,
        displacement_strength: strength,
        displacement_ior: ior,
        ..BackdropConfig::default()
    }
}

/// The striped scene each shape was drawn over before, for review: vertical
/// stripes in `a` and `b`, under translucent horizontal ones in `c` and `d`.
fn stripes(a: Color, b: Color, c: Color, d: Color) -> Vec<QuadInstance> {
    let mut quads = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .color(Color::WHITE),
    ];
    quads.extend((0..20).map(|i| {
        QuadInstance::new()
            .at(i as f32 * 20.0, 0.0)
            .size(10.0, H as f32)
            .color(if i % 2 == 0 { a } else { b })
    }));
    quads.extend((0..15).map(|i| {
        QuadInstance::new()
            .at(0.0, i as f32 * 20.0)
            .size(W as f32, 10.0)
            .color(if i % 2 == 0 { c } else { d })
    }));
    quads
}

/// Draws `config`'s region over `scene` for review under `name`, and asserts
/// it leaves everything outside the region as the plain scene draws it.
fn review(name: &str, scene: &[QuadInstance], config: &BackdropConfig) {
    let mut harness = harness(W, H);
    let frame = render(&mut harness, scene, &[PANEL.region(*config)], &[]);
    frame.capture(name);
    let plain = render_plain(&mut harness, scene);
    super::assert_unchanged_outside(&frame, &plain, &[PANEL], name);
}

/// The instrument itself: without displacement every region pixel reads
/// back its own position.
#[test]
#[ignore = "requires GPU backend"]
fn without_displacement_each_pixel_samples_its_own_position() {
    let sampled = Sampled::raw(&shape(0, 6.0, 0.0, 1.5));
    assert_samples(&sampled, Some, "no displacement");
}

/// A displacement strength with no shape moves nothing: the region samples
/// where it lies, as it does with no strength at all.
#[test]
#[ignore = "requires GPU backend"]
fn a_strength_without_a_shape_moves_nothing() {
    let sampled = Sampled::raw(&shape(0, 6.0, 0.8, 2.0));
    assert_samples(&sampled, Some, "no shape at strength 0.8");
}

/// Depth into the region past which a lens is flat: its edge refraction
/// comes from a normal that tilts over the outer `min(half size) / 2` px
/// and points straight out of the screen deeper in.
fn lens_flat_depth() -> f32 {
    HALF[0].min(HALF[1]) / 2.0
}

/// Where a lens's centre stage sends pixel `p`: along the line from the
/// centre, scaled by `factor` of `p`'s squared normalised radius.
fn lens_sample(p: [f32; 2], factor: impl Fn(f32) -> f32) -> [f32; 2] {
    let n = [(p[0] - CENTRE[0]) / HALF[0], (p[1] - CENTRE[1]) / HALF[1]];
    let f = factor(n[0] * n[0] + n[1] * n[1]);
    [
        CENTRE[0] + (p[0] - CENTRE[0]) * f,
        CENTRE[1] + (p[1] - CENTRE[1]) * f,
    ]
}

/// The convex lens magnifies about the centre, by `1 + (ior − 1) · strength ·
/// (1 − r²) / 2` where `r` is the normalised radius, and its edge refraction
/// only ever pulls samples further in.
#[test]
#[ignore = "requires GPU backend"]
fn convex_lens_magnifies_about_its_centre() {
    let (strength, ior) = (0.35, 1.5);
    let config = shape(1, 6.0, strength, ior);
    review(
        "backdrop/convex_lens",
        &stripes(
            Color::srgb(0.3, 0.5, 0.8),
            Color::srgb(0.8, 0.5, 0.3),
            Color::srgba(0.2, 0.7, 0.2, 0.3),
            Color::srgba(0.7, 0.2, 0.7, 0.3),
        ),
        &config,
    );

    let sampled = Sampled::take(&config);
    let flat = lens_flat_depth();
    assert_samples(
        &sampled,
        |p| {
            let deep = PANEL.distance(p[0] as u32, p[1] as u32) < -flat - 1.0;
            deep.then(|| {
                lens_sample(p, |r2| {
                    1.0 / (1.0 + (ior - 1.0) * strength * (1.0 - r2).max(0.0) * 0.5)
                })
            })
        },
        "convex lens interior",
    );
    assert_mirror_symmetric(&sampled, 2.0 * READING, "convex lens");
    let outward = sampled
        .inside()
        .find(|&(p, s)| distance(s, CENTRE) > distance(p, CENTRE) + 1.0);
    assert!(
        outward.is_none(),
        "convex lens: {outward:?} sampled further from the centre than the pixel lies"
    );
}

/// The concave lens minifies about the centre, by `1 + (ior − 1) · strength ·
/// (1 − r²) · 0.3`, and its edge refraction only ever pushes samples out,
/// alike on every side: past the blur's reach too, the capture holds the
/// scene the lens pulls in.
#[test]
#[ignore = "requires GPU backend"]
fn concave_lens_minifies_about_its_centre() {
    let (strength, ior) = (0.35, 1.5);
    let config = shape(2, 6.0, strength, ior);
    review(
        "backdrop/concave_lens",
        &stripes(
            Color::srgb(0.3, 0.5, 0.8),
            Color::srgb(0.8, 0.5, 0.3),
            Color::srgba(0.2, 0.7, 0.2, 0.3),
            Color::srgba(0.7, 0.2, 0.7, 0.3),
        ),
        &config,
    );

    let sampled = Sampled::take(&config);
    let flat = lens_flat_depth();
    assert_samples(
        &sampled,
        |p| {
            let deep = PANEL.distance(p[0] as u32, p[1] as u32) < -flat - 1.0;
            deep.then(|| {
                lens_sample(p, |r2| {
                    1.0 + (ior - 1.0) * strength * (1.0 - r2).max(0.0) * 0.3
                })
            })
        },
        "concave lens interior",
    );
    assert_mirror_symmetric(&sampled, 2.0 * READING, "concave lens");
    let inward = sampled
        .inside()
        .find(|&(p, s)| distance(s, CENTRE) < distance(p, CENTRE) - 1.0);
    assert!(
        inward.is_none(),
        "concave lens: {inward:?} sampled nearer the centre than the pixel lies"
    );
}

/// The ripple pushes each sample along the radius (in the region's uv space)
/// by `strength · sin(10 · frequency · d) / (5d + 0.5)` at distance `d` from
/// the centre, fading out between `d` 0.4 and 0.5.
#[test]
#[ignore = "requires GPU backend"]
fn ripple_pushes_along_the_radius_in_waves() {
    let (strength, frequency) = (0.12, 1.5);
    let config = shape(3, 4.0, strength, frequency);
    review(
        "backdrop/ripple",
        &stripes(
            Color::srgb(0.2, 0.4, 0.8),
            Color::srgb(0.8, 0.6, 0.2),
            Color::srgba(0.1, 0.6, 0.3, 0.3),
            Color::srgba(0.6, 0.1, 0.6, 0.3),
        ),
        &config,
    );

    let sampled = Sampled::take(&config);
    assert_samples(
        &sampled,
        |p| {
            let uv = to_uv(p);
            let r = [uv[0] - 0.5, uv[1] - 0.5];
            let d = r[0].hypot(r[1]);
            let fade = 1.0 - smoothstep(0.4, 0.5, d);
            let push = (d * frequency * 10.0).sin() * strength / (d * 5.0 + 0.5) * fade;
            (d > 0.01).then(|| from_uv([uv[0] + r[0] / d * push, uv[1] + r[1] / d * push]))
        },
        "ripple",
    );
}

/// The swirl turns each sample about the centre (in the region's uv space)
/// by `strength · (1 − 2d)^falloff`, which reaches zero at the inscribed
/// circle and stays there.
#[test]
#[ignore = "requires GPU backend"]
fn swirl_turns_samples_about_the_centre() {
    let (strength, falloff) = (0.8, 2.0);
    let config = shape(5, 4.0, strength, falloff);
    review(
        "backdrop/swirl",
        &stripes(
            Color::srgb(0.4, 0.2, 0.7),
            Color::srgb(0.2, 0.7, 0.6),
            Color::srgba(0.5, 0.1, 0.8, 0.3),
            Color::srgba(0.1, 0.5, 0.8, 0.3),
        ),
        &config,
    );

    let sampled = Sampled::take(&config);
    assert_samples(
        &sampled,
        |p| {
            let uv = to_uv(p);
            let r = [uv[0] - 0.5, uv[1] - 0.5];
            let d = r[0].hypot(r[1]);
            let angle = strength * (1.0 - 2.0 * d).max(0.0).powf(falloff);
            let (sin, cos) = angle.sin_cos();
            Some(from_uv([
                0.5 + r[0] * cos - r[1] * sin,
                0.5 + r[0] * sin + r[1] * cos,
            ]))
        },
        "swirl",
    );
}

/// Heat haze jitters samples by blue noise, never further than its strength
/// allows (`0.1 · strength` of the region in uv, under 2 px here), and by an
/// amount that scales with its strength. The jitter is under a pixel, so it
/// is read off the scatter of many samples, not one.
#[test]
#[ignore = "requires GPU backend"]
fn heat_haze_jitters_within_its_strength() {
    let strength = 0.06;
    let config = shape(4, 4.0, strength, 1.2);
    review(
        "backdrop/heat_haze",
        &stripes(
            Color::srgb(0.8, 0.3, 0.2),
            Color::srgb(0.9, 0.7, 0.3),
            Color::srgba(0.9, 0.5, 0.1, 0.3),
            Color::srgba(0.7, 0.2, 0.1, 0.3),
        ),
        &config,
    );

    let scatter = |strength: f32| {
        let sampled = Sampled::take(&shape(4, 4.0, strength, 1.2));
        // Noise in −1..1 weighs at most 1 on x and 1.76 on y.
        let reach = [
            0.1 * strength * PANEL.width,
            0.1 * strength * 1.76 * PANEL.height,
        ];
        let (mut sum, mut n) = ([0.0_f32; 2], 0.0_f32);
        for (p, s) in sampled.inside() {
            let off = [s[0] - p[0], s[1] - p[1]];
            assert!(
                off[0].abs() <= reach[0] + READING && off[1].abs() <= reach[1] + READING,
                "heat haze at {strength}: {p:?} sampled {s:?}, past its reach {reach:?}"
            );
            sum = [sum[0] + off[0] * off[0], sum[1] + off[1] * off[1]];
            n += 1.0;
        }
        sum.map(|v| (v / n).sqrt())
    };
    let (once, twice) = (scatter(strength), scatter(2.0 * strength));
    for axis in 0..2 {
        assert!(
            once[axis] > 0.25,
            "heat haze scatters its samples by only {:.2} px RMS on axis {axis}",
            once[axis]
        );
        // Each reading rounds to a whole pixel, which blurs the ratio a little.
        let ratio = twice[axis] / once[axis];
        assert!(
            (1.6..2.4).contains(&ratio),
            "doubling heat haze's strength scales its scatter by {ratio:.2} on axis {axis}"
        );
    }
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
