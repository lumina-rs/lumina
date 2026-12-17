//! Backdrop blur: explicit regions through `render_with_backdrop`, the
//! algorithms, the material colour stage, and foreground drawn over the frost.
//!
//! A region's blur is a Gaussian of the scene behind it, so each test predicts
//! it: the scene is drawn from opaque rects on whole pixels, rasterised on the
//! CPU, and blurred there with the region's σ in linear light. The render must
//! match that inside the region's rounded rect and leave every pixel outside it
//! as the plain scene draws it. The colour stage (vibrancy, brightness, tint)
//! is predicted from a pure blur of the same scene, noise from a noise-free
//! render. Each scene also goes to review (`lumina::testing::capture`), which
//! is where a change in how a blur looks shows up.
//!
//! The displacement shapes are in `backdrop/displacement.rs`, the glass
//! materials of the auto-backdrop path in `backdrop/glass.rs`.

use crate::common::area::CLEAR_OF_EDGE;
use crate::common::frame::{Frame, linear_rgb, over, srgb_byte, stores};
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::compositor::{BackdropConfig, BackdropRegion, BlurAlgorithm};
use lumina::math::sdf::{sd_rounded_box, sd_rounded_box_smooth};
use lumina::testing::CompositorTestHarness;

#[path = "backdrop/displacement.rs"]
mod displacement;
#[path = "backdrop/glass.rs"]
mod glass;

const W: u32 = 400;
const H: u32 = 300;

/// An opaque rect of the scene on whole pixels, so the CPU rasterises exactly
/// what the GPU draws.
#[derive(Debug, Clone, Copy)]
struct Fill {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    color: Color,
}

impl Fill {
    const fn new(x: u32, y: u32, width: u32, height: u32, color: Color) -> Self {
        Self {
            x,
            y,
            width,
            height,
            color,
        }
    }
}

/// Two halves and two squares: edges of several contrasts for a blur to
/// spread. Colours are sRGB bytes so a prediction never lands on half a level.
const SCENE: [Fill; 4] = [
    Fill::new(0, 0, 200, 300, Color::rgb(51, 102, 204)),
    Fill::new(200, 0, 200, 300, Color::rgb(204, 77, 128)),
    Fill::new(50, 50, 100, 100, Color::rgb(255, 204, 51)),
    Fill::new(250, 150, 80, 80, Color::rgb(51, 204, 102)),
];

fn quads(fills: &[Fill]) -> Vec<QuadInstance> {
    fills
        .iter()
        .map(|f| {
            QuadInstance::new()
                .at(f.x as f32, f.y as f32)
                .size(f.width as f32, f.height as f32)
                .color(f.color)
        })
        .collect()
}

/// The scene in linear light, one colour per pixel, over a white clear.
fn raster(fills: &[Fill], width: u32, height: u32) -> Vec<[f32; 3]> {
    let mut image = vec![[1.0; 3]; (width * height) as usize];
    for f in fills {
        for y in f.y..(f.y + f.height).min(height) {
            for x in f.x..(f.x + f.width).min(width) {
                image[(y * width + x) as usize] = linear_rgb(f.color);
            }
        }
    }
    image
}

/// `line` blurred by a Gaussian of `sigma` samples, its end samples repeated
/// beyond it as the GPU's clamp-to-edge sampling repeats a frame's edge.
fn blur_line(line: &[f32], sigma: f32) -> Vec<f32> {
    let reach = (4.0 * sigma).ceil() as i32;
    let weights: Vec<f32> = (-reach..=reach)
        .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let total: f32 = weights.iter().sum();
    let last = line.len() as i32 - 1;
    (0..=last)
        .map(|x| {
            let sum: f32 = weights
                .iter()
                .zip(-reach..)
                .map(|(weight, o)| line[(x + o).clamp(0, last) as usize] * weight)
                .sum();
            sum / total
        })
        .collect()
}

/// `image` blurred by a Gaussian of `sigma` px, separably, row by row and
/// then column by column.
fn gaussian_blur(image: &[[f32; 3]], width: u32, height: u32, sigma: f32) -> Vec<[f32; 3]> {
    let (width, height) = (width as usize, height as usize);
    let blur = |line: &[[f32; 3]]| -> Vec<[f32; 3]> {
        let [r, g, b] =
            [0, 1, 2].map(|c| blur_line(&line.iter().map(|p| p[c]).collect::<Vec<_>>(), sigma));
        (0..line.len()).map(|i| [r[i], g[i], b[i]]).collect()
    };
    let mut out = image.to_vec();
    for row in out.chunks_mut(width) {
        let blurred = blur(row);
        row.copy_from_slice(&blurred);
    }
    for x in 0..width {
        let column: Vec<[f32; 3]> = (0..height).map(|y| out[y * width + x]).collect();
        for (y, v) in blur(&column).into_iter().enumerate() {
            out[y * width + x] = v;
        }
    }
    out
}

/// A region's rounded rect, in logical px: it builds the region and evaluates
/// the CPU distance field, so the two cannot disagree on where the region is.
#[derive(Debug, Clone, Copy)]
struct Panel {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
}

impl Panel {
    const fn new(x: f32, y: f32, width: f32, height: f32, radius: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
            radius,
        }
    }

    fn region(self, config: BackdropConfig) -> BackdropRegion {
        BackdropRegion::new(self.x, self.y, self.width, self.height, config)
            .with_corner_radius(self.radius)
    }

    /// Signed distance from pixel `(x, y)`'s centre to the edge, negative inside.
    fn distance(self, x: u32, y: u32) -> f32 {
        sd_rounded_box(
            [
                x as f32 + 0.5 - (self.x + self.width / 2.0),
                y as f32 + 0.5 - (self.y + self.height / 2.0),
            ],
            [self.width / 2.0, self.height / 2.0],
            [self.radius; 4],
        )
    }

    fn inside(self, x: u32, y: u32) -> bool {
        self.distance(x, y) < -CLEAR_OF_EDGE
    }
}

fn harness(width: u32, height: u32) -> CompositorTestHarness {
    pollster::block_on(CompositorTestHarness::new(width, height)).expect("harness")
}

fn render(
    harness: &mut CompositorTestHarness,
    background: &[QuadInstance],
    regions: &[BackdropRegion],
    foreground: &[QuadInstance],
) -> Frame {
    let (width, height) = harness.dimensions();
    let pixels = harness
        .render_with_backdrop(background, regions, foreground, wgpu::Color::WHITE)
        .expect("frame renders");
    Frame::new(pixels, width, height)
}

fn render_plain(harness: &mut CompositorTestHarness, background: &[QuadInstance]) -> Frame {
    let (width, height) = harness.dimensions();
    let pixels = harness
        .render_simple(background, wgpu::Color::WHITE)
        .expect("frame renders");
    Frame::new(pixels, width, height)
}

/// Asserts that every pixel clear of every panel stores what `plain` does.
fn assert_unchanged_outside(frame: &Frame, plain: &Frame, panels: &[Panel], what: &str) {
    let changed: Vec<(u32, u32)> = frame
        .coordinates()
        .filter(|&(x, y)| panels.iter().all(|p| p.distance(x, y) > CLEAR_OF_EDGE))
        .filter(|&(x, y)| frame.at(x, y) != plain.at(x, y))
        .collect();
    if let Some(&(x, y)) = changed.first() {
        panic!(
            "{what}: {} pixels outside the regions changed, first ({x}, {y}): {:?} where the \
             plain scene has {:?}",
            changed.len(),
            frame.at(x, y),
            plain.at(x, y)
        );
    }
}

/// Asserts that every pixel inside `panel` stores `expected` (linear light,
/// one colour per pixel) to within `tolerance` levels per channel.
fn assert_matches_inside(
    frame: &Frame,
    expected: &[[f32; 3]],
    panel: Panel,
    tolerance: u8,
    what: &str,
) {
    frame.assert_stores(tolerance, what, |x, y| {
        panel
            .inside(x, y)
            .then(|| expected[(y * frame.width + x) as usize])
    });
}

// =============================================================================
// Blur
// =============================================================================

/// A 200 × 150 region with 16 px corners in the middle of the 400 × 300 scene.
const CENTRE_PANEL: Panel = Panel::new(100.0, 75.0, 200.0, 150.0, 16.0);

/// Every algorithm blurs its region into a Gaussian of the scene at
/// `blur_radius`: inside the rounded rect the frame is the CPU's Gaussian,
/// outside it the plain scene.
fn check_each_algorithm_blurs_into_a_gaussian(
    harness: &mut CompositorTestHarness,
    background: &[QuadInstance],
    plain: &Frame,
) {
    struct Case {
        name: &'static str,
        algorithm: BlurAlgorithm,
        sigma: f32,
        /// Levels a pixel may stray from the CPU's Gaussian, and why.
        tolerance: u8,
    }
    let cases = [
        // The Gaussian taps its own weights, over a half-density capture
        // stored in 8 bits: rounding alone.
        Case {
            name: "backdrop/blur_gaussian",
            algorithm: BlurAlgorithm::Gaussian,
            sigma: 15.0,
            tolerance: 3,
        },
        // Kawase's passes reach σ but only approximate the Gaussian's shape,
        // most visibly across the sharpest edges (5 levels measured).
        Case {
            name: "backdrop/blur_kawase",
            algorithm: BlurAlgorithm::Kawase,
            sigma: 20.0,
            tolerance: 6,
        },
        // DualFilter's pyramid likewise (4 levels measured), and it reads an
        // 8-bit intermediate back eleven times: five levels down, five up,
        // and the composite. A decoder that is off carries its error through
        // each read. lavapipe's, a cubic fitted to within a third of a
        // level, can add 3.7 levels at the very most and measures 6 in all
        // (5 on a target it does not decode).
        Case {
            name: "backdrop/blur_dual_filter",
            algorithm: BlurAlgorithm::DualFilter,
            sigma: 25.0,
            tolerance: 7,
        },
    ];

    let scene = raster(&SCENE, W, H);
    for case in cases {
        let config = BackdropConfig {
            blur_radius: case.sigma,
            algorithm: case.algorithm,
            ..BackdropConfig::default()
        };
        let frame = render(harness, background, &[CENTRE_PANEL.region(config)], &[]);
        frame.capture(case.name);
        assert_unchanged_outside(&frame, plain, &[CENTRE_PANEL], case.name);
        assert_matches_inside(
            &frame,
            &gaussian_blur(&scene, W, H, case.sigma),
            CENTRE_PANEL,
            case.tolerance,
            case.name,
        );
    }
}

/// Every algorithm lands on the same σ, and each one actually runs.
///
/// The same scene is rendered with Kawase, DualFilter and Gaussian at a radius
/// inside Kawase's reach: the frames must agree closely (the planners target
/// one σ) yet not be bit-identical (a silent fallback to one pipeline would
/// reproduce it exactly). Past Kawase's reach the plan escalates to DualFilter,
/// so those two frames are the same bytes.
fn check_algorithms_land_on_same_sigma_and_kawase_escalates(
    harness: &mut CompositorTestHarness,
    background: &[QuadInstance],
) {
    let mut render = |algorithm, blur_radius| {
        let config = BackdropConfig {
            blur_radius,
            algorithm,
            ..BackdropConfig::default()
        };
        harness
            .render_with_backdrop(
                background,
                &[CENTRE_PANEL.region(config)],
                &[],
                wgpu::Color::WHITE,
            )
            .expect("render failed")
    };
    let differing = |a: &[u8], b: &[u8], tolerance: i16| {
        assert_eq!(a.len(), b.len(), "frame sizes must match");
        a.as_chunks::<4>()
            .0
            .iter()
            .zip(b.as_chunks::<4>().0)
            .filter(|(k, d)| (0..3).any(|c| (k[c] as i16 - d[c] as i16).abs() > tolerance))
            .count()
    };
    let total = (W * H) as f32;

    let kawase = render(BlurAlgorithm::Kawase, 16.0);
    let dual_filter = render(BlurAlgorithm::DualFilter, 16.0);
    let gaussian = render(BlurAlgorithm::Gaussian, 16.0);
    for (name, other) in [("DualFilter", &dual_filter), ("Gaussian", &gaussian)] {
        assert!(
            differing(&kawase, other, 0) > 0,
            "{name} rendered the same bytes as Kawase; its pipeline did not run"
        );
        let percent = differing(&kawase, other, 8) as f32 / total * 100.0;
        assert!(
            percent < 1.0,
            "{name} differs from Kawase by more than 8/255 on {percent:.2}% of pixels; \
             the planners disagree on σ"
        );
    }

    let kawase = render(BlurAlgorithm::Kawase, 25.0);
    let dual_filter = render(BlurAlgorithm::DualFilter, 25.0);
    assert_eq!(
        differing(&kawase, &dual_filter, 0),
        0,
        "blur(25) is past Kawase's eight iterations at capture 0.5; the plan should escalate"
    );
}

/// Four regions at σ 5, 15, 30 and 50 over one comb of 30 px stripes each
/// blur by their own σ, whatever the others in the frame ask for: each draws
/// exactly what it draws alone, the comb under the two narrow ones fits a
/// Gaussian of their σ, and the two wide ones flatten it.
#[test]
#[ignore = "requires GPU backend"]
fn each_region_blurs_by_its_own_radius() {
    const WIDE: u32 = 600;
    const TALL: u32 = 200;
    const PERIOD: u32 = 60;
    let mut comb = vec![Fill::new(0, 0, WIDE, TALL, Color::WHITE)];
    comb.extend(
        (0..WIDE)
            .step_by(PERIOD as usize)
            .map(|x| Fill::new(x, 0, PERIOD / 2, TALL, Color::BLACK)),
    );
    let panels: Vec<(f32, Panel)> = [5.0, 15.0, 30.0, 50.0]
        .into_iter()
        .enumerate()
        .map(|(i, sigma)| {
            let x = 20.0 + 140.0 * i as f32;
            (sigma, Panel::new(x, 50.0, 120.0, 100.0, 0.0))
        })
        .collect();

    let mut harness = harness(WIDE, TALL);
    let background = quads(&comb);
    let regions: Vec<BackdropRegion> = panels
        .iter()
        .map(|&(sigma, panel)| panel.region(BackdropConfig::default().blur_radius(sigma)))
        .collect();
    let frame = render(&mut harness, &background, &regions, &[]);
    frame.capture("backdrop/blur_radii");
    let plain = render_plain(&mut harness, &background);
    let only_panels: Vec<Panel> = panels.iter().map(|&(_, p)| p).collect();
    assert_unchanged_outside(&frame, &plain, &only_panels, "blur radii");

    // The comb is the same down every column, so its blur is a blur of one row.
    let row: Vec<f32> = (0..WIDE)
        .map(|x| if x % PERIOD < PERIOD / 2 { 0.0 } else { 1.0 })
        .collect();
    for ((sigma, panel), region) in panels.into_iter().zip(&regions) {
        let alone = render(&mut harness, &background, std::slice::from_ref(region), &[]);
        let differing = frame
            .coordinates()
            .filter(|&(x, y)| panel.inside(x, y) && frame.at(x, y) != alone.at(x, y))
            .count();
        assert_eq!(
            differing, 0,
            "the σ {sigma} region draws differently beside the others than alone"
        );

        let columns = panel.x as usize + 1..(panel.x + panel.width) as usize - 1;
        let rows = panel.y as u32 + 1..(panel.y + panel.height) as u32 - 1;
        let measured: Vec<f32> = columns
            .clone()
            .map(|x| {
                let sum: f32 = rows.clone().map(|y| frame.linear(x as u32, y)[1]).sum();
                sum / rows.len() as f32
            })
            .collect();
        if sigma <= 15.0 {
            let fitted = fitted_sigma(&row, &measured, columns, sigma);
            // Kawase lands within 8% of σ (see blur_plan); 7–9% measured
            // here where the GPU decodes its intermediates exactly. lavapipe's
            // decoder, a fitted cubic, runs a third of a level high in the
            // dark mid-tones and a sixth low in the bright ones, pushing both
            // shoulders of a blurred edge outward: through the three passes'
            // reads and the composite's the σ 5 fit widens to 9.85% (8.75% on
            // a target it does not decode).
            assert!(
                (fitted / sigma - 1.0).abs() < 0.11,
                "the σ {sigma} region blurs the comb like σ {fitted:.2}"
            );
        } else {
            // The comb is nearly flat under σ this wide, so σ cannot be fitted
            // from it; the row must still be the Gaussian's, edge gradient and
            // all (Kawase misses it by 0.005 RMS here).
            let misfit = rms(&blur_line(&row, sigma)[columns], &measured);
            assert!(
                misfit < 0.01,
                "the σ {sigma} region misses a Gaussian of its σ by {misfit:.4} RMS"
            );
        }
    }
}

/// Root-mean-square difference between two equally long profiles.
fn rms(a: &[f32], b: &[f32]) -> f32 {
    let sum: f32 = a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum();
    (sum / a.len() as f32).sqrt()
}

/// The σ whose Gaussian blur of `line` best fits `measured` (least squares)
/// over the samples `span` covers, searched in 0.5% steps from half to twice
/// `near`.
fn fitted_sigma(line: &[f32], measured: &[f32], span: std::ops::Range<usize>, near: f32) -> f32 {
    let misfit = |sigma: f32| rms(&blur_line(line, sigma)[span.clone()], measured);
    (100..=400)
        .map(|step| near * step as f32 * 0.005)
        .min_by(|&a, &b| misfit(a).total_cmp(&misfit(b)))
        .unwrap_or(near)
}

/// A region masks its effect to its corners' shape, smoothed or not: a region
/// whose material darkens to black (brightness −1) over a white field is
/// black wherever the CPU's smoothed distance field puts the inside, and
/// white wherever it puts the outside.
fn check_region_masks_its_effect_to_its_corners(harness: &mut CompositorTestHarness) {
    const PANEL: Panel = Panel::new(50.0, 50.0, 300.0, 200.0, 80.0);
    let white = quads(&[Fill::new(0, 0, W, H, Color::WHITE)]);
    for smoothing in [0.0, 0.6, 1.0] {
        let mut config = BackdropConfig::default().brightness(-1.0);
        config.corner_smoothing = smoothing;
        let frame = render(harness, &white, &[PANEL.region(config)], &[]);
        frame.capture(&format!(
            "backdrop/region_mask_smoothing_{}",
            (smoothing * 10.0) as u32
        ));
        let mut wrong = Vec::new();
        for (x, y) in frame.coordinates() {
            let d = sd_rounded_box_smooth(
                [
                    x as f32 + 0.5 - (PANEL.x + PANEL.width / 2.0),
                    y as f32 + 0.5 - (PANEL.y + PANEL.height / 2.0),
                ],
                [PANEL.width / 2.0, PANEL.height / 2.0],
                [PANEL.radius; 4],
                smoothing,
            );
            let expected = if d < -CLEAR_OF_EDGE {
                0
            } else if d > CLEAR_OF_EDGE {
                255
            } else {
                continue;
            };
            if frame.at(x, y)[..3] != [expected; 3] {
                wrong.push((x, y, d));
            }
        }
        if let Some(&(x, y, d)) = wrong.first() {
            panic!(
                "smoothing {smoothing}: {} pixels disagree with the distance field, first \
                 ({x}, {y}) at {d:.2} px reads {:?}",
                wrong.len(),
                frame.at(x, y)
            );
        }
    }
}

/// A region's blur is the same in any frame its capture fits: the scene a
/// 240 × 200 frame captures is the one it draws, pixel for pixel, as in a
/// 256 × 256 frame, whatever texture holds the capture.
#[test]
#[ignore = "requires GPU backend"]
fn a_region_blurs_the_same_in_any_frame_it_fits() {
    const PANEL: Panel = Panel::new(60.0, 50.0, 120.0, 100.0, 12.0);
    // Hairlines and a small checker: detail a resampled capture softens.
    let mut detail = vec![Fill::new(0, 0, 256, 256, Color::rgb(40, 40, 48))];
    detail.extend(
        (40..200)
            .step_by(6)
            .map(|x| Fill::new(x, 30, 1, 140, Color::WHITE)),
    );
    detail.extend(
        (30..170)
            .step_by(10)
            .map(|y| Fill::new(40, y, 160, 1, Color::rgb(255, 204, 51))),
    );
    let config = BackdropConfig::default()
        .blur_radius(1.0)
        .capture_scale(1.0);
    let draw = |width, height| {
        let mut harness = harness(width, height);
        render(&mut harness, &quads(&detail), &[PANEL.region(config)], &[])
    };
    let exact = draw(256, 256);
    let cropped = draw(240, 200);
    cropped.capture("backdrop/region_in_a_cropped_frame");
    let differing: Vec<(u32, u32)> = cropped
        .coordinates()
        .filter(|&(x, y)| PANEL.inside(x, y) && cropped.at(x, y) != exact.at(x, y))
        .collect();
    if let Some(&(x, y)) = differing.first() {
        panic!(
            "{} region pixels differ between a 240 × 200 and a 256 × 256 frame, first ({x}, {y}): \
             {:?} against {:?}",
            differing.len(),
            cropped.at(x, y),
            exact.at(x, y)
        );
    }
}

// =============================================================================
// Material colour stage
// =============================================================================

/// What the material shader makes of a blurred sample in linear light, noise
/// aside: vibrancy (saturation raised more where the colour is muted), then
/// brightness as a gain, mixed over the raw blur by `effect_strength`, with
/// the tint laid over the result.
fn processed(blur: [f32; 3], config: &BackdropConfig) -> [f32; 3] {
    let max = blur[0].max(blur[1]).max(blur[2]);
    let min = blur[0].min(blur[1]).min(blur[2]);
    let saturation = if max > 0.001 { (max - min) / max } else { 0.0 };
    let luma = 0.2126 * blur[0] + 0.7152 * blur[1] + 0.0722 * blur[2];
    let boost = 1.0 + (config.vibrancy - 1.0) * (1.0 - saturation);
    let gain = (1.0 + config.brightness).max(0.0);
    let stage = blur.map(|c| (luma + (c - luma) * boost) * gain);
    let mixed = over(blur, stage, config.effect_strength);
    over(mixed, linear_rgb(config.tint), config.tint.a)
}

/// The colour-stage prediction for every pixel of `blur`, a pure blur of the
/// scene the material's region covers.
fn predict(blur: &Frame, config: &BackdropConfig) -> Vec<[f32; 3]> {
    blur.coordinates()
        .map(|(x, y)| processed(blur.linear(x, y), config))
        .collect()
}

/// The noise a material adds, read inside `panel` as the difference between
/// `noisy` and the same material rendered without noise, in linear light.
/// Noise is one value added to all three channels before the effect mix and
/// the tint, so each pixel's difference is that value scaled by `scale`
/// (effect strength times what the tint leaves). Channels within reach of
/// the clamp at 0 or 1 are skipped.
fn noise(noisy: &Frame, quiet: &Frame, panel: Panel, scale: f32) -> Vec<f32> {
    noisy
        .coordinates()
        .filter(|&(x, y)| panel.inside(x, y))
        .filter_map(|(x, y)| {
            let (a, b) = (noisy.linear(x, y), quiet.linear(x, y));
            let usable: Vec<f32> = (0..3)
                .filter(|&c| b[c] > 0.05 && b[c] < 0.9)
                .map(|c| (a[c] - b[c]) / scale)
                .collect();
            (!usable.is_empty()).then(|| usable.iter().sum::<f32>() / usable.len() as f32)
        })
        .collect()
}

/// The frosted_glass preset draws its blur through the colour stage
/// (vibrancy 1.8, brightness 0.05, effect strength 0.72), dithers it with
/// zero-mean noise of its intensity, and a translucent overlay drawn over it
/// composites like any quad.
fn check_frosted_glass_colours_and_dithers_its_blur(
    harness: &mut CompositorTestHarness,
    background: &[QuadInstance],
    plain: &Frame,
) {
    const PANEL: Panel = Panel::new(100.0, 75.0, 200.0, 150.0, 12.0);
    let frosted = BackdropConfig::frosted_glass();
    let quiet = BackdropConfig {
        noise_intensity: 0.0,
        ..frosted
    };
    let overlay = Color::WHITE.with_alpha(0.1);

    let mut draw = |config: &BackdropConfig, foreground: &[QuadInstance]| {
        render(harness, background, &[PANEL.region(*config)], foreground)
    };
    let blur = draw(
        &BackdropConfig::default().blur_radius(frosted.blur_radius),
        &[],
    );
    let quiet_frame = draw(&quiet, &[]);
    let frame = draw(&frosted, &[]);
    let with_overlay = draw(
        &frosted,
        &[QuadInstance::new()
            .at(PANEL.x, PANEL.y)
            .size(PANEL.width, PANEL.height)
            .color(overlay)
            .corner_radii([PANEL.radius; 4])],
    );
    with_overlay.capture("backdrop/single_region");
    for (what, f) in [("frosted", &frame), ("frosted with overlay", &with_overlay)] {
        assert_unchanged_outside(f, plain, &[PANEL], what);
    }

    // The blur is read back in 8 bits before the prediction runs on it, and
    // vibrancy amplifies that rounding by up to 1.8.
    assert_matches_inside(
        &quiet_frame,
        &predict(&blur, &quiet),
        PANEL,
        2,
        "noise-free frosted",
    );

    let samples = noise(&frame, &quiet_frame, PANEL, frosted.effect_strength);
    let n = samples.len() as f32;
    let mean = samples.iter().sum::<f32>() / n;
    let deviation = (samples.iter().map(|s| (s - mean).powi(2)).sum::<f32>() / n).sqrt();
    let peak = samples.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
    // Triangular noise on ±intensity has standard deviation intensity / √6.
    let expected = frosted.noise_intensity / 6.0_f32.sqrt();
    assert!(
        samples.len() > 10_000 && mean.abs() < expected * 0.1,
        "frosted noise should average out: mean {mean:.4} over {} pixels",
        samples.len()
    );
    assert!(
        (deviation / expected - 1.0).abs() < 0.15,
        "frosted noise deviates by {deviation:.4}, where intensity {} gives {expected:.4}",
        frosted.noise_intensity
    );
    // A pixel's rounding adds up to half a level in each render.
    assert!(
        peak < frosted.noise_intensity + 0.01,
        "frosted noise reaches {peak:.4}, past its intensity {}",
        frosted.noise_intensity
    );

    let laid_over: Vec<[f32; 3]> = frame
        .coordinates()
        .map(|(x, y)| over(frame.linear(x, y), linear_rgb(overlay), overlay.a))
        .collect();
    assert_matches_inside(&with_overlay, &laid_over, PANEL, 1, "overlay on the frost");
}

/// The vibrant_dark preset (vibrancy 1.6, brightness −0.15, effect strength
/// 0.85 under a 72% black tint) darkens the blur it draws by exactly that.
fn check_vibrant_dark_darkens_its_blur_through_its_tint(harness: &mut CompositorTestHarness) {
    const PANEL: Panel = Panel::new(80.0, 100.0, 240.0, 120.0, 16.0);
    let light = [
        Fill::new(0, 0, W, H, Color::rgb(230, 217, 204)),
        Fill::new(50, 50, 100, 100, Color::rgb(204, 77, 77)),
        Fill::new(250, 50, 100, 100, Color::rgb(77, 179, 77)),
        Fill::new(150, 150, 100, 100, Color::rgb(77, 77, 204)),
    ];
    let dark = BackdropConfig::vibrant_dark();
    let quiet = BackdropConfig {
        noise_intensity: 0.0,
        ..dark
    };

    let background = quads(&light);
    let draw = |harness: &mut CompositorTestHarness, config: &BackdropConfig| {
        render(harness, &background, &[PANEL.region(*config)], &[])
    };
    let blur = draw(
        harness,
        &BackdropConfig::default().blur_radius(dark.blur_radius),
    );
    let quiet_frame = draw(harness, &quiet);
    let frame = draw(harness, &dark);
    frame.capture("backdrop/vibrant_dark");
    let plain = render_plain(harness, &background);
    assert_unchanged_outside(&frame, &plain, &[PANEL], "vibrant dark");

    assert_matches_inside(
        &quiet_frame,
        &predict(&blur, &quiet),
        PANEL,
        2,
        "noise-free vibrant dark",
    );
    // What the tint leaves of the noise is a fraction of a level on these
    // dark colours, so only its bound is checked.
    let scale = dark.effect_strength * (1.0 - dark.tint.a);
    let peak = noise(&frame, &quiet_frame, PANEL, scale)
        .iter()
        .fold(0.0_f32, |m, s| m.max(s.abs()));
    assert!(
        peak > 0.0 && peak * scale < dark.noise_intensity * scale + 0.006,
        "vibrant dark noise reaches {peak:.4} before the tint, against intensity {}",
        dark.noise_intensity
    );
}

// =============================================================================
// Composition
// =============================================================================

/// Foreground quads draw sharp over the frost: a translucent panel, a title
/// bar and a button each composite over the blurred backdrop exactly as they
/// would over any colour, right up to their edges.
fn check_foreground_draws_sharp_over_the_frost(
    harness: &mut CompositorTestHarness,
    background: &[QuadInstance],
    plain: &Frame,
) {
    const PANEL: Panel = Panel::new(75.0, 50.0, 250.0, 200.0, 20.0);
    let sheet = Color::WHITE.with_alpha(0.3);
    let bar_color = Color::BLACK.with_alpha(0.2);
    let button_color = Color::srgba(0.2, 0.5, 0.9, 0.9);
    let bar = Panel::new(85.0, 60.0, 230.0, 30.0, 0.0);
    let button = Panel::new(150.0, 180.0, 100.0, 40.0, 8.0);
    let foreground = [
        QuadInstance::new()
            .at(PANEL.x, PANEL.y)
            .size(PANEL.width, PANEL.height)
            .color(sheet)
            .corner_radii([PANEL.radius; 4]),
        QuadInstance::new()
            .at(bar.x, bar.y)
            .size(bar.width, bar.height)
            .color(bar_color)
            .corner_radii([8.0, 8.0, 0.0, 0.0]),
        QuadInstance::new()
            .at(button.x, button.y)
            .size(button.width, button.height)
            .color(button_color)
            .corner_radii([button.radius; 4]),
    ];

    let region = [PANEL.region(BackdropConfig::frosted_glass())];
    let frost = render(harness, background, &region, &[]);
    let frame = render(harness, background, &region, &foreground);
    frame.capture("backdrop/with_foreground");
    assert_unchanged_outside(&frame, plain, &[PANEL], "foreground");

    // The bar's top corners are rounded; its straight bottom half is checked.
    let bar_body = Panel::new(85.0, 75.0, 230.0, 15.0, 0.0);
    let expected: Vec<[f32; 3]> = frame
        .coordinates()
        .map(|(x, y)| {
            let under = over(frost.linear(x, y), linear_rgb(sheet), sheet.a);
            if button.inside(x, y) {
                over(under, linear_rgb(button_color), button_color.a)
            } else if bar_body.inside(x, y) {
                over(under, linear_rgb(bar_color), bar_color.a)
            } else {
                under
            }
        })
        .collect();
    let clear_of_foreground = |x, y| {
        [bar, button]
            .iter()
            .all(|p| p.distance(x, y).abs() > CLEAR_OF_EDGE)
    };
    let wrong: Vec<(u32, u32)> = frame
        .coordinates()
        .filter(|&(x, y)| PANEL.inside(x, y) && clear_of_foreground(x, y))
        .filter(|&(x, y)| !bar.inside(x, y) || bar_body.inside(x, y))
        .filter(|&(x, y)| !stores(frame.at(x, y), expected[(y * W + x) as usize]))
        .collect();
    if let Some(&(x, y)) = wrong.first() {
        panic!(
            "{} pixels of the foreground differ from it laid over the frost, first ({x}, {y}): \
             {:?} where {:?} belongs",
            wrong.len(),
            frame.at(x, y),
            expected[(y * W + x) as usize].map(srgb_byte)
        );
    }
}

/// A backdrop request with no regions draws the plain scene, byte for byte.
fn check_frame_without_regions_is_the_plain_scene(
    harness: &mut CompositorTestHarness,
    background: &[QuadInstance],
    plain: &Frame,
) {
    let frame = render(harness, background, &[], &[]);
    frame.capture("backdrop/empty_regions");
    lumina::testing::compare_renders(
        "backdrop/empty_regions",
        &plain.pixels,
        &frame.pixels,
        W,
        H,
        lumina::testing::Fuzz::EXACT,
    )
    .expect("no regions draws the plain scene");
}

/// Fading a backdrop region's opacity blends its blurred glass smoothly toward
/// the sharp scene behind it — at `opacity = 0.0` it matches the plain scene
/// byte-for-byte, and at `opacity = 0.5` every interior pixel lands at the
/// half-alpha blend between plain and full frost (both material and simple-copy
/// backdrop paths).
fn check_region_opacity_fades_backdrop_to_sharp_background(
    harness: &mut CompositorTestHarness,
    background: &[QuadInstance],
    plain: &Frame,
) {
    const PANEL: Panel = Panel::new(75.0, 50.0, 250.0, 200.0, 20.0);
    for (label, config) in [
        ("frosted_glass", BackdropConfig::frosted_glass()),
        ("simple_blur", BackdropConfig::default()),
    ] {
        let full_region = [PANEL.region(config)];
        let half_region = [PANEL.region(config).with_opacity(0.5)];
        let zero_region = [PANEL.region(config).with_opacity(0.0)];

        let full = render(harness, background, &full_region, &[]);
        let half = render(harness, background, &half_region, &[]);
        let zero = render(harness, background, &zero_region, &[]);

        // At opacity 0.0 the backdrop contributes nothing: pixel-identical to plain.
        lumina::testing::compare_renders(
            &format!("backdrop/opacity_zero_{label}"),
            &plain.pixels,
            &zero.pixels,
            W,
            H,
            lumina::testing::Fuzz::EXACT,
        )
        .expect("zero-opacity backdrop region must leave the sharp scene untouched");

        // Outside the panel, half-opacity leaves pixels untouched.
        assert_unchanged_outside(&half, plain, &[PANEL], &format!("opacity_half_{label}"));

        // Inside the panel (away from rounded edges), half-opacity must equal
        // `over(plain, full, 0.5)` within 2 LSBs (dither + quantization).
        let mut wrong = 0usize;
        let mut first_err = None;
        for (x, y) in half.coordinates() {
            if !PANEL.inside(x, y) || PANEL.distance(x, y).abs() <= CLEAR_OF_EDGE {
                continue;
            }
            let expected = over(plain.linear(x, y), full.linear(x, y), 0.5);
            let got = half.at(x, y);
            let exp_u8 = expected.map(srgb_byte);
            let max_diff = (0..3)
                .map(|c| got[c].abs_diff(exp_u8[c]))
                .max()
                .unwrap_or(0);
            if max_diff > 3 {
                wrong += 1;
                if first_err.is_none() {
                    first_err = Some((x, y, got, exp_u8));
                }
            }
        }
        assert!(
            wrong == 0,
            "{label}: {wrong} interior pixels at opacity=0.5 diverged from 50% blend, first={first_err:?}"
        );
    }
}

/// All 400 × 300 backdrop blur, region mask, material colour stage, and
/// composition checks sharing one harness and one plain `SCENE` reference.
#[test]
#[ignore = "requires GPU backend"]
fn backdrop_blur_materials_and_composition() {
    let mut harness = harness(W, H);
    let background = quads(&SCENE);
    let plain = render_plain(&mut harness, &background);

    check_each_algorithm_blurs_into_a_gaussian(&mut harness, &background, &plain);
    check_algorithms_land_on_same_sigma_and_kawase_escalates(&mut harness, &background);
    check_region_masks_its_effect_to_its_corners(&mut harness);
    check_frosted_glass_colours_and_dithers_its_blur(&mut harness, &background, &plain);
    check_vibrant_dark_darkens_its_blur_through_its_tint(&mut harness);
    check_foreground_draws_sharp_over_the_frost(&mut harness, &background, &plain);
    check_frame_without_regions_is_the_plain_scene(&mut harness, &background, &plain);
    check_region_opacity_fades_backdrop_to_sharp_background(&mut harness, &background, &plain);
}
