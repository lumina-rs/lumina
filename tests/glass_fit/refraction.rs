//! Refraction stage: reads the displacement field out of P3.
//!
//! P3's red channel is a linear ramp in x, so once the interior colour map
//! (fitted per frame from a band well inside the element, where the field
//! is flat) is inverted, every pixel reports which source column it shows.
//! The difference from its own column is the horizontal displacement, and
//! its profile against distance from the left and right edges is what the
//! lens model has to reproduce. The same readout runs on the reference and
//! on lumina's render, so the two profiles compare directly in pixels.

use std::path::Path;

use lumina::Material;
use lumina::compositor::BackdropConfig;
use lumina::testing::{Frame, Probe, ProbeRenderer};

use super::{Capture, load_reference};

/// Distances from the edge, physical px, at which the profile is reported.
const DISTANCES: [u32; 10] = [0, 4, 8, 12, 16, 24, 32, 48, 64, 96];
/// Physical px in from each edge where the field is taken as flat, for the
/// colour-map calibration.
const FLAT_MARGIN: u32 = 120;
/// Rows either side of the element's centre row averaged per column.
const ROWS: u32 = 10;

/// Mean displacement (source column minus own column) at each of
/// [`DISTANCES`] from the edge, averaged over the left and right edges
/// with the sign taken as positive inward.
pub fn profile(frame: &Frame, probe: &Frame, capture: &Capture) -> Vec<f32> {
    let e = capture.geometry.element_physical();
    let band = capture
        .clean_row_band(2 * ROWS)
        .expect("an ink-free band inside the element");
    let column = |f: &Frame, x: u32| {
        band.clone()
            .map(|y| f.rgb[(y * f.width + x) as usize][0])
            .sum::<f32>()
            / band.len() as f32
    };
    // Least-squares R_out = a·R_in + b over the flat interior band: a
    // quarter of the width in from each edge when the element is narrower
    // than the usual margin allows.
    let flat_margin = FLAT_MARGIN.min(e.width / 4);
    let (mut sx, mut sy, mut sxx, mut sxy, mut n) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for x in e.x + flat_margin..e.x + e.width - flat_margin {
        let (i, o) = (f64::from(column(probe, x)), f64::from(column(frame, x)));
        sx += i;
        sy += o;
        sxx += i * i;
        sxy += i * o;
        n += 1.0;
    }
    let a = (n * sxy - sx * sy) / (n * sxx - sx * sx);
    let b = (sy - a * sx) / n;
    let width = f64::from(frame.width - 1);
    let dx = |x: u32| {
        let r_in = (f64::from(column(frame, x)) - b) / a;
        (r_in * width - f64::from(x)) as f32
    };
    DISTANCES
        .iter()
        .map(|&d| {
            let left = (d..d + 2).map(|k| dx(e.x + k)).sum::<f32>() / 2.0;
            let right = (d..d + 2).map(|k| -dx(e.x + e.width - 1 - k)).sum::<f32>() / 2.0;
            (left + right) / 2.0
        })
        .collect()
}

/// The material reduced to its geometry: blur and displacement only.
///
/// The readout inverts a linear colour map, so anything nonlinear in the
/// channel it reads corrupts it: vibrancy bends the ramp, and bevel,
/// specular, fresnel and border brighten the edge, all of which it would
/// take for a shift. Those stages are fitted on their own probes; here the
/// colour stage is identity and the light stage is off.
fn geometry_only(base: &Material) -> Material {
    let mut cfg = BackdropConfig::from_material(base.quad());
    cfg.vibrancy = 1.0;
    cfg.brightness = 0.0;
    cfg.effect_strength = 1.0;
    cfg.glass_fill_color = lumina::api::Color::TRANSPARENT;
    cfg.tint = lumina::api::Color::TRANSPARENT;
    base.clone()
        .backdrop_blur(cfg)
        .specular(0.0, 1.0)
        .fresnel(0.0)
        .bevel(0.0, 1.0)
        .dynamic_lighting(lumina::backend::materials::LightingMode::Static, 0.0)
        .border(0.0, lumina::api::Color::TRANSPARENT)
}

fn with_band(base: &Material, pull: f32, width: f32) -> Material {
    let cfg = BackdropConfig::from_material(base.quad()).edge_band(pull, width);
    base.clone().backdrop_blur(cfg)
}

/// Root-mean-square difference between two profiles, physical px.
fn rms(a: &[f32], b: &[f32]) -> f32 {
    (a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>() / a.len() as f32).sqrt()
}

fn fmt(p: &[f32]) -> String {
    p.iter()
        .map(|v| format!("{v:5.1}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One P3 capture with its reference profile and everything needed to
/// render lumina's.
struct Target<'a> {
    capture: &'a Capture,
    probe_img: lumina::testing::ProbeImage,
    probe: Frame,
    reference: Vec<f32>,
    renderer: ProbeRenderer,
}

pub fn run(dir: &Path, captures: &[Capture]) {
    println!(
        "distance from edge (physical px): {}",
        fmt(&DISTANCES.map(|d| d as f32))
    );
    let mut by_preset: std::collections::BTreeMap<String, Vec<Target<'_>>> = Default::default();
    for capture in captures
        .iter()
        .filter(|c| c.probe == Probe::CoordinateRamp && c.geometry.element.width >= 300.0)
    {
        let g = capture.geometry;
        let (pw, ph) = g.physical_size();
        let probe_img = capture.probe.render(pw, ph);
        let probe = Frame::from(&probe_img);
        let reference = load_reference(&dir.join(&capture.file)).expect("reference");
        let reference = profile(&reference, &probe, capture);
        let renderer = pollster::block_on(ProbeRenderer::new(g)).expect("renderer");
        by_preset
            .entry(capture.preset_label())
            .or_default()
            .push(Target {
                capture,
                probe_img,
                probe,
                reference,
                renderer,
            });
    }

    for (preset, targets) in by_preset.iter_mut() {
        let Some(base) = targets[0].capture.material().map(|m| geometry_only(&m)) else {
            continue;
        };
        println!("\n{preset}: inward displacement, physical px");
        for t in targets.iter() {
            println!(
                "  reference {}x{:<4} {}",
                t.capture.geometry.element.width,
                t.capture.geometry.element.height,
                fmt(&t.reference)
            );
        }
        // Score = mean RMS over the preset's captures; coordinate descent
        // on (pull, width) in logical px with halving steps.
        let score = |pull: f32, width: f32, targets: &mut [Target<'_>]| {
            let material = with_band(&base, pull, width);
            let mut total = 0.0;
            for t in targets.iter_mut() {
                let frame = t.renderer.render(&t.probe_img, &material).expect("render");
                total += rms(
                    &profile(&Frame::from(&frame), &t.probe, t.capture),
                    &t.reference,
                );
            }
            total / targets.len() as f32
        };
        // Diagnostics: what the readout shows with no displacement at all,
        // with and without the preset's blur, and the band alone unblurred.
        let variant = |shape: u32, blur: f32, pull: f32, width: f32| {
            let mut cfg = BackdropConfig::from_material(base.quad());
            cfg.displacement_shape = shape;
            cfg.blur_radius = blur;
            if shape == 6 {
                cfg = cfg.edge_band(pull, width);
            }
            base.clone().backdrop_blur(cfg)
        };
        for (label, m) in [
            ("none, blur 0.5     ", variant(0, 0.5, 0.0, 0.0)),
            (
                "none, preset blur  ",
                variant(
                    0,
                    BackdropConfig::from_material(base.quad()).blur_radius,
                    0.0,
                    0.0,
                ),
            ),
            ("band 40/8, blur 0.5", variant(6, 0.5, 40.0, 8.0)),
        ] {
            for t in targets.iter_mut() {
                let frame = t.renderer.render(&t.probe_img, &m).expect("render");
                if std::env::var_os("GLASS_FIT_DUMP").is_some() {
                    let tag: String = label
                        .trim()
                        .chars()
                        .map(|c| if c.is_alphanumeric() { c } else { '_' })
                        .collect();
                    let path = dir.join(format!("{}.{tag}.png", t.capture.file));
                    image::RgbaImage::from_raw(frame.width, frame.height, frame.rgba.clone())
                        .and_then(|img| img.save(&path).ok())
                        .expect("write diagnostic frame");
                }
                println!(
                    "  {label} {}",
                    fmt(&profile(&Frame::from(&frame), &t.probe, t.capture))
                );
            }
        }
        let current = base.clone();
        let mut total = 0.0;
        for t in targets.iter_mut() {
            let frame = t.renderer.render(&t.probe_img, &current).expect("render");
            let p = profile(&Frame::from(&frame), &t.probe, t.capture);
            total += rms(&p, &t.reference);
            println!("  lumina current      {}", fmt(&p));
        }
        println!("  current rms {:.1}", total / targets.len() as f32);

        // Coarse grid first, so the descent starts in the right basin.
        let (mut pull, mut width, mut best) = (0.0f32, 0.0f32, f32::MAX);
        for p in [32.0f32, 40.0, 48.0, 56.0, 64.0] {
            for w in [4.0f32, 6.0, 8.0, 10.0, 12.0] {
                let s = score(p, w, targets);
                if s < best {
                    best = s;
                    pull = p;
                    width = w;
                }
            }
        }
        println!("  grid best rms {best:.1} at pull {pull} width {width}");
        let mut steps = [4.0f32, 1.0f32];
        for _ in 0..8 {
            for (i, step) in steps.iter_mut().enumerate() {
                let mut improved = false;
                for dir in [1.0f32, -1.0] {
                    let (p, w) = if i == 0 {
                        ((pull + dir * *step).max(0.0), width)
                    } else {
                        (pull, (width + dir * *step).max(0.5))
                    };
                    let s = score(p, w, targets);
                    if s < best - 1e-3 {
                        best = s;
                        pull = p;
                        width = w;
                        improved = true;
                        break;
                    }
                }
                if !improved {
                    *step /= 2.0;
                }
            }
        }
        let fitted = with_band(&base, pull, width);
        for t in targets.iter_mut() {
            let frame = t.renderer.render(&t.probe_img, &fitted).expect("render");
            println!(
                "  lumina fitted       {}",
                fmt(&profile(&Frame::from(&frame), &t.probe, t.capture))
            );
        }
        println!("  fitted rms {best:.1}: edge_band(pull {pull:.1}, width {width:.2}) logical px");
    }
}
