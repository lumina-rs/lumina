//! Colour stage: fits the interior colour transform.
//!
//! Samples are the centre of each P4 uniform field and the centre of every
//! P1 patch that lies well inside the element, taken from the largest
//! geometry so blur support stays clear of the element edge. Two results
//! come out per preset: the floor a general affine map reaches in encoded
//! and in linear space (which space fits better is the reference's filter
//! space), and the best lumina can do with its own parameters, found by
//! coordinate descent through the mirror renderer.

use std::collections::BTreeMap;
use std::path::Path;

use lumina::Material;
use lumina::api::Color;
use lumina::backend::BlendSpace;
use lumina::compositor::BackdropConfig;
use lumina::math::{Lab, ciede2000};
use lumina::testing::{Frame, Probe, ProbeImage, ProbeRenderer};

use super::{Capture, load_reference};

/// Half-width of the box averaged around each sample point.
const BOX: u32 = 3;
/// Physical pixels a P1 patch centre must keep from the element edge.
const EDGE_MARGIN: f32 = 100.0;

struct Sample {
    probe: Probe,
    x: u32,
    y: u32,
    reference: [f32; 3],
    input: [f32; 3],
}

fn box_mean(frame: &Frame, x: u32, y: u32) -> [f32; 3] {
    let mut sum = [0.0f32; 3];
    let mut n = 0.0;
    for yy in y - BOX..=y + BOX {
        for xx in x - BOX..=x + BOX {
            let p = frame.rgb[(yy * frame.width + xx) as usize];
            for c in 0..3 {
                sum[c] += p[c];
            }
            n += 1.0;
        }
    }
    sum.map(|s| s / n)
}

fn lab(c: [f32; 3]) -> Lab {
    Lab::from_srgb(c[0], c[1], c[2])
}

/// Collects the colour samples of one preset from its P4 and P1 captures.
fn collect(dir: &Path, captures: &[&Capture]) -> Vec<Sample> {
    let mut samples = Vec::new();
    for capture in captures {
        let g = capture.geometry;
        let (pw, ph) = g.physical_size();
        let probe_img = capture.probe.render(pw, ph);
        let probe = Frame::from(&probe_img);
        let reference = load_reference(&dir.join(&capture.file)).expect("reference");
        let e = g.element_physical();
        let points: Vec<(u32, u32)> = match capture.probe {
            Probe::UniformField { .. } => {
                let band = capture
                    .clean_row_band(2 * BOX + 1)
                    .expect("an ink-free band inside the element");
                vec![(e.x + e.width / 2, band.start + BOX)]
            }
            Probe::ColorGrid { .. } => {
                let (cols, rows) = (10u32, 8u32);
                let mut pts = Vec::new();
                for row in 0..rows {
                    for col in 0..cols {
                        let x = (col * pw + pw / 2) / cols;
                        let y = (row * ph + ph / 2) / rows;
                        let inside = |v: u32, lo: u32, len: u32| {
                            (v as f32) > lo as f32 + EDGE_MARGIN
                                && (v as f32) < (lo + len) as f32 - EDGE_MARGIN
                        };
                        if inside(x, e.x, e.width) && inside(y, e.y, e.height) {
                            pts.push((x, y));
                        }
                    }
                }
                pts
            }
            _ => continue,
        };
        for (x, y) in points {
            samples.push(Sample {
                probe: capture.probe,
                x,
                y,
                reference: box_mean(&reference, x, y),
                input: box_mean(&probe, x, y),
            });
        }
    }
    samples
}

/// Solves `A x = b` for a 4×4 system by Gaussian elimination with pivoting.
fn solve4(mut a: [[f64; 4]; 4], mut b: [f64; 4]) -> Option<[f64; 4]> {
    for i in 0..4 {
        let pivot = (i..4).max_by(|&p, &q| a[p][i].abs().total_cmp(&a[q][i].abs()))?;
        a.swap(i, pivot);
        b.swap(i, pivot);
        if a[i][i].abs() < 1e-12 {
            return None;
        }
        for r in i + 1..4 {
            let f = a[r][i] / a[i][i];
            let pivot_row = a[i];
            for (cell, p) in a[r].iter_mut().zip(pivot_row).skip(i) {
                *cell -= f * p;
            }
            b[r] -= f * b[i];
        }
    }
    let mut x = [0.0; 4];
    for i in (0..4).rev() {
        let s: f64 = (i + 1..4).map(|c| a[i][c] * x[c]).sum();
        x[i] = (b[i] - s) / a[i][i];
    }
    Some(x)
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.max(0.0).powf(1.0 / 2.4) - 0.055
    }
}

/// Least-squares `out = M·in + b` over the samples in the given space; the
/// mean ΔE₀₀ of its predictions is the floor any per-channel-affine model
/// can reach on these points.
fn affine_floor(samples: &[Sample], linear: bool) -> f32 {
    let enc = |c: [f32; 3]| if linear { c.map(srgb_to_linear) } else { c };
    let dec = |c: [f32; 3]| if linear { c.map(linear_to_srgb) } else { c };
    let mut rows = [[0.0f64; 4]; 3];
    // Normal equations: (Xᵀ X) w = Xᵀ y per output channel.
    let mut xtx = [[0.0f64; 4]; 4];
    let mut xty = [[0.0f64; 4]; 3];
    for s in samples {
        let i = enc(s.input);
        let x = [f64::from(i[0]), f64::from(i[1]), f64::from(i[2]), 1.0];
        let y = enc(s.reference);
        for r in 0..4 {
            for c in 0..4 {
                xtx[r][c] += x[r] * x[c];
            }
            for ch in 0..3 {
                xty[ch][r] += x[r] * f64::from(y[ch]);
            }
        }
    }
    for ch in 0..3 {
        rows[ch] = solve4(xtx, xty[ch]).unwrap_or([0.0; 4]);
    }
    let mut total = 0.0;
    for s in samples {
        let i = enc(s.input);
        let mut out = [0.0f32; 3];
        for ch in 0..3 {
            let w = rows[ch];
            out[ch] =
                (w[0] * f64::from(i[0]) + w[1] * f64::from(i[1]) + w[2] * f64::from(i[2]) + w[3])
                    as f32;
        }
        total += ciede2000(lab(dec(out)), lab(s.reference));
    }
    total / samples.len().max(1) as f32
}

/// The five interior colour parameters under fit, in builder order.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ColourParams {
    fill_gray: f32,
    fill_alpha: f32,
    vibrancy: f32,
    brightness: f32,
    effect_strength: f32,
    filter_space: BlendSpace,
}

impl ColourParams {
    fn from_material(material: &Material) -> Self {
        let cfg = BackdropConfig::from_material(material.quad());
        let f = cfg.glass_fill_color;
        Self {
            fill_gray: linear_to_srgb((f.linear_r() + f.linear_g() + f.linear_b()) / 3.0),
            fill_alpha: f.alpha(),
            vibrancy: cfg.vibrancy,
            brightness: cfg.brightness,
            effect_strength: cfg.effect_strength,
            filter_space: cfg.filter_space,
        }
    }

    fn apply(&self, base: &Material) -> Material {
        let mut cfg = BackdropConfig::from_material(base.quad());
        cfg.glass_fill_color =
            Color::srgb(self.fill_gray, self.fill_gray, self.fill_gray).with_alpha(self.fill_alpha);
        cfg.vibrancy = self.vibrancy;
        cfg.brightness = self.brightness;
        cfg.effect_strength = self.effect_strength;
        cfg.filter_space = self.filter_space;
        base.clone().backdrop_blur(cfg)
    }

    fn get(&self, i: usize) -> f32 {
        [
            self.fill_gray,
            self.fill_alpha,
            self.vibrancy,
            self.brightness,
            self.effect_strength,
        ][i]
    }

    fn set(&mut self, i: usize, v: f32) {
        let bounds = [(0.0, 1.0), (0.0, 1.0), (0.0, 4.0), (-1.0, 1.0), (0.0, 1.0)];
        let v = v.clamp(bounds[i].0, bounds[i].1);
        match i {
            0 => self.fill_gray = v,
            1 => self.fill_alpha = v,
            2 => self.vibrancy = v,
            3 => self.brightness = v,
            _ => self.effect_strength = v,
        }
    }
}

/// Renders each probe once and scores every sample; returns (all, P4, P1).
fn objective(
    renderer: &mut ProbeRenderer,
    probes: &BTreeMap<String, (Probe, ProbeImage)>,
    samples: &[Sample],
    material: &Material,
) -> (f32, f32, f32) {
    let mut frames: BTreeMap<String, Frame> = BTreeMap::new();
    for (key, (_, img)) in probes {
        let frame = renderer.render(img, material).expect("render");
        frames.insert(key.clone(), Frame::from(&frame));
    }
    let (mut all, mut p4, mut p1) = ((0.0, 0), (0.0, 0), (0.0, 0));
    for s in samples {
        let frame = &frames[&s.probe.file_stem()];
        let d = ciede2000(lab(box_mean(frame, s.x, s.y)), lab(s.reference));
        all = (all.0 + d, all.1 + 1);
        match s.probe {
            Probe::UniformField { .. } => p4 = (p4.0 + d, p4.1 + 1),
            _ => p1 = (p1.0 + d, p1.1 + 1),
        }
    }
    let mean = |(t, n): (f32, usize)| t / n.max(1) as f32;
    (mean(all), mean(p4), mean(p1))
}

/// Coordinate descent with halving steps; returns the best parameters and
/// their objective.
fn descend(
    renderer: &mut ProbeRenderer,
    probes: &BTreeMap<String, (Probe, ProbeImage)>,
    samples: &[Sample],
    base: &Material,
    start: ColourParams,
) -> (ColourParams, f32) {
    let mut best = start;
    let mut best_score = objective(renderer, probes, samples, &best.apply(base)).0;
    let mut steps = [0.1f32, 0.1, 0.2, 0.1, 0.2];
    for _round in 0..7 {
        for (i, step) in steps.iter_mut().enumerate() {
            let mut improved = false;
            for dir in [1.0, -1.0] {
                let mut candidate = best;
                candidate.set(i, best.get(i) + dir * *step);
                if candidate == best {
                    continue;
                }
                let score = objective(renderer, probes, samples, &candidate.apply(base)).0;
                if score < best_score - 1e-4 {
                    best = candidate;
                    best_score = score;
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

pub fn run(dir: &Path, captures: &[Capture]) {
    let largest = captures
        .iter()
        .map(|c| c.geometry.element.width * c.geometry.element.height)
        .fold(0.0f32, f32::max);
    let mut by_preset: BTreeMap<String, Vec<&Capture>> = BTreeMap::new();
    for c in captures {
        let colour_probe = matches!(
            c.probe,
            Probe::UniformField { .. } | Probe::ColorGrid { .. }
        );
        if colour_probe && c.geometry.element.width * c.geometry.element.height == largest {
            by_preset.entry(c.preset_label()).or_default().push(c);
        }
    }

    println!(
        "| preset | samples | affine floor enc | affine floor lin | lumina start | lumina best | best P4 | best P1 | best params |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|---|");
    for (preset, caps) in &by_preset {
        let Some(base) = caps[0].material() else {
            continue;
        };
        let geometry = caps[0].geometry;
        let (pw, ph) = geometry.physical_size();
        let samples = collect(dir, caps);
        if samples.is_empty() {
            continue;
        }
        let probes: BTreeMap<String, (Probe, ProbeImage)> = caps
            .iter()
            .map(|c| (c.probe.file_stem(), (c.probe, c.probe.render(pw, ph))))
            .collect();
        let floor_enc = affine_floor(&samples, false);
        let floor_lin = affine_floor(&samples, true);

        let mut renderer = pollster::block_on(ProbeRenderer::new(geometry)).expect("renderer");
        let start = ColourParams::from_material(&base);
        let start_score = objective(&mut renderer, &probes, &samples, &base).0;
        let mut best: Option<(ColourParams, f32)> = None;
        for space in [BlendSpace::Linear, BlendSpace::Srgb] {
            let mut s = start;
            s.filter_space = space;
            let (p, score) = descend(&mut renderer, &probes, &samples, &base, s);
            if best.is_none_or(|(_, b)| score < b) {
                best = Some((p, score));
            }
        }
        let Some((p, score)) = best else { continue };
        let (_, p4, p1) = objective(&mut renderer, &probes, &samples, &p.apply(&base));
        println!(
            "| {preset} | {} | {floor_enc:.2} | {floor_lin:.2} | {start_score:.2} | {score:.2} | {p4:.2} | {p1:.2} | fill {:.3}@{:.3} vib {:.2} bri {:.3} eff {:.2} {:?} |",
            samples.len(),
            p.fill_gray,
            p.fill_alpha,
            p.vibrancy,
            p.brightness,
            p.effect_strength,
            p.filter_space
        );
    }
}
