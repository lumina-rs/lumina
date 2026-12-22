//! Light stage: reads the rim, outline and shadow off the P4 and P6 edges.
//!
//! P4 is a uniform field, so across the element's edge every pixel is one
//! of four things: the untouched field outside, whatever the material adds
//! outside it (an outline, a shadow), whatever it adds inside the edge (a
//! rim) and the flat interior. The profile across the edge, sampled at
//! whole device pixels and averaged over the middle half of all four
//! sides, separates them by distance alone. The same readout runs on the
//! reference and on lumina's render, so a rim candidate is scored on the
//! inside pixels in 8-bit levels, and anything the reference leaves
//! outside the element shows up as an outside residual against the probe
//! (P6 as well, whose fields tell a solid shadow from a caustic one).
//!
//! Two rim models are fitted: a flat white `border` blended over the
//! result, and the colour stage's rim band (`BackdropConfig::rim`), a
//! second fill and brightness inside a width, found by coordinate descent
//! from the interior's own values. The band can brighten with the backdrop
//! faster than the interior does, which a blend cannot.

use std::path::Path;

use lumina::Material;
use lumina::api::Color;
use lumina::compositor::BackdropConfig;
use lumina::testing::{Frame, Probe, ProbeRenderer};

use super::{Capture, SCORE_MARGIN, load_reference};

/// Device pixels inward from the outermost pixel of the element at which
/// the inside profile is reported and scored.
const INSIDE: [u32; 8] = [0, 1, 2, 3, 4, 6, 8, 12];
/// Device pixels outward from the element at which the outside profile is
/// reported.
const OUTSIDE: [u32; 8] = [1, 2, 4, 8, 16, 32, 48, 64];

/// Border widths tried for the rim, logical px. The shader rounds a border
/// of a device pixel or more to whole device pixels, so at 2× only the
/// half-pixel steps are distinct.
const WIDTHS: [f32; 4] = [0.25, 0.5, 1.0, 1.5];

/// The preset with its rim removed, both models: the surface the rim is
/// fitted on.
fn without_rim(preset: Material) -> Material {
    let cfg = BackdropConfig::from_material(preset.quad()).rim(0.0, Color::TRANSPARENT, 0.0);
    preset.backdrop_blur(cfg).border(0.0, Color::TRANSPARENT)
}

/// A black drop shadow with no offset: what the descent on the outside
/// profile walks, CSS softness (`2σ`) in logical px.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ShadowParams {
    softness: f32,
    alpha: f32,
}

impl ShadowParams {
    fn apply(&self, base: &Material) -> Material {
        base.clone().clear_shadows().shadow(
            self.softness,
            Color::BLACK.with_alpha(self.alpha),
            [0.0, 0.0],
        )
    }
}

/// Coordinate descent on the shadow, scored on the outside profile.
fn descend_shadow(score: &mut dyn FnMut(&Material) -> f32, base: &Material) -> (ShadowParams, f32) {
    let mut best = ShadowParams {
        softness: 8.0,
        alpha: 0.05,
    };
    let mut best_score = score(&best.apply(base));
    let mut steps = [4.0f32, 0.04];
    for _round in 0..8 {
        for i in 0..2 {
            let mut improved = false;
            for dir in [1.0, -1.0] {
                let mut candidate = best;
                if i == 0 {
                    candidate.softness = (best.softness + dir * steps[0]).clamp(0.5, 60.0);
                } else {
                    candidate.alpha = (best.alpha + dir * steps[1]).clamp(0.0, 1.0);
                }
                if candidate == best {
                    continue;
                }
                let s = score(&candidate.apply(base));
                if s < best_score - 1e-3 {
                    best = candidate;
                    best_score = s;
                    improved = true;
                    break;
                }
            }
            if !improved {
                steps[i] /= 2.0;
            }
        }
    }
    (best, best_score)
}

/// The rim band's parameters: what the descent walks.
#[derive(Debug, Clone, Copy, PartialEq)]
struct RimParams {
    width: f32,
    fill_gray: f32,
    fill_alpha: f32,
    brightness: f32,
}

impl RimParams {
    /// The interior's own colour stage inside a band: invisible, the
    /// descent's starting point.
    fn interior(base: &Material) -> Self {
        let cfg = BackdropConfig::from_material(base.quad());
        let f = cfg.glass_fill_color;
        let gray = (f.linear_r() + f.linear_g() + f.linear_b()) / 3.0;
        Self {
            width: 0.8,
            fill_gray: linear_to_srgb(gray),
            fill_alpha: f.alpha(),
            brightness: cfg.brightness,
        }
    }

    fn apply(&self, base: &Material) -> Material {
        let g = self.fill_gray;
        let cfg = BackdropConfig::from_material(base.quad()).rim(
            self.width,
            Color::srgb(g, g, g).with_alpha(self.fill_alpha),
            self.brightness,
        );
        base.clone().backdrop_blur(cfg)
    }

    fn get(&self, i: usize) -> f32 {
        [self.width, self.fill_gray, self.fill_alpha, self.brightness][i]
    }

    fn set(&mut self, i: usize, v: f32) {
        let bounds = [(0.25, 2.0), (0.0, 1.0), (0.0, 1.0), (-1.0, 3.0)];
        let v = v.clamp(bounds[i].0, bounds[i].1);
        match i {
            0 => self.width = v,
            1 => self.fill_gray = v,
            2 => self.fill_alpha = v,
            _ => self.brightness = v,
        }
    }
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// Coordinate descent with halving steps on the rim band; returns the
/// best parameters and their score.
fn descend(
    score: &mut dyn FnMut(&Material) -> f32,
    base: &Material,
    start: RimParams,
) -> (RimParams, f32) {
    let mut best = start;
    let mut best_score = score(&start.apply(base));
    let mut steps = [0.25f32, 0.1, 0.1, 0.2];
    for _round in 0..8 {
        for (i, step) in steps.iter_mut().enumerate() {
            let mut improved = false;
            for dir in [1.0, -1.0] {
                let mut candidate = best;
                candidate.set(i, best.get(i) + dir * *step);
                if candidate == best {
                    continue;
                }
                let s = score(&candidate.apply(base));
                if s < best_score - 1e-3 {
                    best = candidate;
                    best_score = s;
                    improved = true;
                    break;
                }
            }
            if !improved {
                *step /= 2.0;
            }
        }
    }
    (best, best_score)
}

/// Mean grey level (0–255) at `distance` device pixels in from the outer
/// edge (`inside`) or out from it, averaged over the middle half of each
/// of the four sides.
fn level_at(frame: &Frame, capture: &Capture, distance: u32, inside: bool) -> f32 {
    let e = capture.geometry.element_physical();
    let grey = |x: u32, y: u32| {
        let p = frame.rgb[(y * frame.width + x) as usize];
        (p[0] + p[1] + p[2]) / 3.0 * 255.0
    };
    let d = distance as i64;
    let (left, right, top, bottom) = if inside {
        (
            e.x as i64 + d,
            (e.x + e.width) as i64 - 1 - d,
            e.y as i64 + d,
            (e.y + e.height) as i64 - 1 - d,
        )
    } else {
        (
            e.x as i64 - d,
            (e.x + e.width) as i64 - 1 + d,
            e.y as i64 - d,
            (e.y + e.height) as i64 - 1 + d,
        )
    };
    let ys = e.y + e.height / 4..e.y + 3 * e.height / 4;
    let xs = e.x + e.width / 4..e.x + 3 * e.width / 4;
    let mut sum = 0.0;
    let mut n = 0.0;
    let mut add = |x: u32, y: u32| {
        if x < frame.width && y < frame.height && !capture.is_ink(x, y) {
            sum += grey(x, y);
            n += 1.0;
        }
    };
    // Sides that run off the frame (a label captured near its bottom edge)
    // drop out of the average by the bounds check above.
    for y in ys.clone() {
        if left >= 0 {
            add(left as u32, y);
        }
        add(right as u32, y);
    }
    for x in xs {
        if top >= 0 {
            add(x, top as u32);
        }
        add(x, bottom as u32);
    }
    sum / n
}

fn inside_profile(frame: &Frame, capture: &Capture) -> Vec<f32> {
    INSIDE
        .iter()
        .map(|&d| level_at(frame, capture, d, true))
        .collect()
}

fn outside_profile(frame: &Frame, capture: &Capture) -> Vec<f32> {
    OUTSIDE
        .iter()
        .map(|&d| level_at(frame, capture, d, false))
        .collect()
}

/// Largest per-channel difference, in levels, between the reference and
/// the probe anywhere in the scored margin outside the element: what the
/// material adds outside its own silhouette.
fn outside_residual(reference: &Frame, probe: &Frame, capture: &Capture) -> f32 {
    let g = capture.geometry;
    let (pw, ph) = g.physical_size();
    let e = g.element_physical();
    let ring = e.expanded((SCORE_MARGIN * g.scale) as u32, pw, ph);
    let mut worst = 0.0f32;
    for y in ring.y..ring.y + ring.height {
        for x in ring.x..ring.x + ring.width {
            if x >= e.x && x < e.x + e.width && y >= e.y && y < e.y + e.height {
                continue;
            }
            let i = (y * pw + x) as usize;
            for c in 0..3 {
                worst = worst.max((reference.rgb[i][c] - probe.rgb[i][c]).abs() * 255.0);
            }
        }
    }
    worst
}

fn rms(a: &[f32], b: &[f32]) -> f32 {
    (a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>() / a.len() as f32).sqrt()
}

fn fmt(p: &[f32]) -> String {
    p.iter()
        .map(|v| format!("{v:5.1}"))
        .collect::<Vec<_>>()
        .join(" ")
}

struct Target<'a> {
    capture: &'a Capture,
    probe_img: lumina::testing::ProbeImage,
    reference: Frame,
    inside: Vec<f32>,
}

pub fn run(dir: &Path, captures: &[Capture]) {
    println!(
        "inside distances (device px): {}",
        fmt(&INSIDE.map(|d| d as f32))
    );
    println!(
        "outside distances (device px): {}",
        fmt(&OUTSIDE.map(|d| d as f32))
    );

    println!("\n## outside the element: reference minus probe, worst channel (levels)\n");
    for capture in captures
        .iter()
        .filter(|c| matches!(c.probe, Probe::UniformField { .. } | Probe::ShadowField))
    {
        let (pw, ph) = capture.geometry.physical_size();
        let probe = Frame::from(&capture.probe.render(pw, ph));
        let reference = load_reference(&dir.join(&capture.file)).expect("reference");
        println!(
            "{:<48} {:5.1}   outside profile {}",
            capture.file,
            outside_residual(&reference, &probe, capture),
            fmt(&outside_profile(&reference, capture))
        );
    }

    for appearance in ["light", "dark"] {
        let mut targets: Vec<Target> = Vec::new();
        let mut renderer: Option<ProbeRenderer> = None;
        let mut base: Option<Material> = None;
        for capture in captures
            .iter()
            .filter(|c| matches!(c.probe, Probe::UniformField { .. }) && c.appearance == appearance)
        {
            let Some(material) = capture.material() else {
                continue;
            };
            let g = capture.geometry;
            if renderer.as_ref().map(|r| r.geometry()) != Some(g) {
                renderer = Some(pollster::block_on(ProbeRenderer::new(g)).expect("renderer"));
            }
            let (pw, ph) = g.physical_size();
            let reference = load_reference(&dir.join(&capture.file)).expect("reference");
            targets.push(Target {
                capture,
                probe_img: capture.probe.render(pw, ph),
                inside: inside_profile(&reference, capture),
                reference,
            });
            base = Some(material);
        }
        let (Some(preset), Some(renderer)) = (base, renderer.as_mut()) else {
            continue;
        };
        let base = without_rim(preset.clone());
        println!("\n## {appearance}: rim fit on the inside profile\n");
        let mut score = |material: &Material, show: bool| -> f32 {
            let mut total = 0.0;
            for t in &targets {
                let frame = Frame::from(&renderer.render(&t.probe_img, material).expect("render"));
                let lum = inside_profile(&frame, t.capture);
                total += rms(&lum, &t.inside);
                if show {
                    println!("  {:<44} ref {}", t.capture.file, fmt(&t.inside));
                    println!("  {:<44} lum {}", "", fmt(&lum));
                    let _ = &t.reference;
                }
            }
            total / targets.len() as f32
        };
        println!("no rim: rms {:.2}", score(&base, true));
        let mut best = (f32::MAX, 0.0f32, 0.0f32);
        println!(
            "\n| width | {} |",
            (0..=20)
                .map(|a| format!("a={:.2}", a as f32 / 20.0))
                .collect::<Vec<_>>()
                .join(" | ")
        );
        for width in WIDTHS {
            let mut row = Vec::new();
            for step in 0..=20 {
                let alpha = step as f32 / 20.0;
                let s = score(
                    &base.clone().border(width, Color::WHITE.with_alpha(alpha)),
                    false,
                );
                if s < best.0 {
                    best = (s, width, alpha);
                }
                row.push(format!("{s:.2}"));
            }
            println!("| {width} | {} |", row.join(" | "));
        }
        let (s, width, alpha) = best;
        println!("\nbest flat border: border({width}, white α {alpha:.2}) rms {s:.2}");
        score(
            &base.clone().border(width, Color::WHITE.with_alpha(alpha)),
            true,
        );

        println!("\n## {appearance}: rim band fit (coordinate descent)\n");
        let mut best_band: Option<(RimParams, f32)> = None;
        for width in [0.5, 0.75, 1.0] {
            let start = RimParams {
                width,
                ..RimParams::interior(&base)
            };
            let (p, s) = descend(&mut |m| score(m, false), &base, start);
            println!(
                "from width {width}: rim({:.3}, gray {:.3} α {:.3}, brightness {:.3}) rms {s:.2}",
                p.width, p.fill_gray, p.fill_alpha, p.brightness
            );
            if best_band.is_none_or(|(_, b)| s < b) {
                best_band = Some((p, s));
            }
        }
        if let Some((p, s)) = best_band {
            println!(
                "\nbest rim band: rim({:.3}, gray {:.3} α {:.3}, brightness {:.3}) rms {s:.2}",
                p.width, p.fill_gray, p.fill_alpha, p.brightness
            );
            score(&p.apply(&base), true);
        }
        println!("\ncurrent preset: rms {:.2}", score(&preset, true));

        println!("\n## {appearance}: shadow fit on the outside profile\n");
        let mut outside_score = |material: &Material, show: bool| -> f32 {
            let mut total = 0.0;
            for t in &targets {
                let frame = Frame::from(&renderer.render(&t.probe_img, material).expect("render"));
                let lum = outside_profile(&frame, t.capture);
                let reference = outside_profile(&t.reference, t.capture);
                total += rms(&lum, &reference);
                if show {
                    println!("  {:<44} ref {}", t.capture.file, fmt(&reference));
                    println!("  {:<44} lum {}", "", fmt(&lum));
                }
            }
            total / targets.len() as f32
        };
        let bare = preset.clone().clear_shadows();
        println!("no shadow: rms {:.2}", outside_score(&bare, true));
        let (p, s) = descend_shadow(&mut |m| outside_score(m, false), &bare);
        println!(
            "\nbest shadow: shadow({:.2}, black α {:.3}, [0, 0]) rms {s:.2}",
            p.softness, p.alpha
        );
        outside_score(&p.apply(&bare), true);
        println!("\ncurrent preset: rms {:.2}", outside_score(&preset, true));
    }
}
