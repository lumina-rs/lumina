//! Blur stage: fits `blur_radius` to the reference's edge-spread function.
//!
//! P2's one-pixel impulse is only a couple of levels above the floor in an
//! 8-bit capture, so the kernel width is read from P5 instead: its vertical
//! black/white edge runs through the element centre at full contrast. The
//! edge-spread function across it, in linear light, is differentiated into
//! the line-spread function, whose 16–84 % width is 2σ for a Gaussian. The
//! rows used sit above the horizontal seam and away from the element edge,
//! so refraction (an edge effect) and the seam's own blur stay out of it.
//! Lumina's radius-to-σ map is not linear, so the radius is found by
//! bisection through the mirror renderer on the same measurement.

use std::path::Path;

use lumina::Material;
use lumina::compositor::BackdropConfig;
use lumina::testing::{Frame, Probe, ProbeRenderer};

use super::{Capture, load_reference};

/// Half-width of the profile window either side of the edge, physical px.
const HALF: u32 = 150;

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// σ of the line-spread function across the vertical edge at `x0`, from
/// the 16–84 % crossings of the normalised edge-spread function, averaged
/// over `rows` and read `half` pixels either side of the edge. Physical
/// pixels. `None` when the edge is not resolved.
pub fn edge_sigma(frame: &Frame, x0: u32, half: u32, rows: std::ops::Range<u32>) -> Option<f32> {
    let n = rows.len() as f32;
    let mut profile: Vec<f32> = (x0 - half..x0 + half)
        .map(|x| {
            rows.clone()
                .map(|y| {
                    let p = frame.rgb[(y * frame.width + x) as usize];
                    (srgb_to_linear(p[0]) + srgb_to_linear(p[1]) + srgb_to_linear(p[2])) / 3.0
                })
                .sum::<f32>()
                / n
        })
        .collect();
    let lo = profile[profile.len() - 20..].iter().sum::<f32>() / 20.0;
    let hi = profile[..20].iter().sum::<f32>() / 20.0;
    if (hi - lo).abs() < 0.05 {
        return None;
    }
    // Normalised from the left end's level to the right end's, the profile
    // falls from 1 to 0 whichever side is the bright one, so rows below
    // P5's seam, where the edge runs the other way, read the same.
    for v in &mut profile {
        *v = (*v - lo) / (hi - lo);
    }
    let cross = |level: f32| {
        profile
            .iter()
            .position(|&v| v < level)
            .map(|i| i as f32 - half as f32)
    };
    let (a, b) = (cross(0.84)?, cross(0.16)?);
    Some((b - a) / 2.0)
}

fn with_radius(base: &Material, radius: f32) -> Material {
    let mut cfg = BackdropConfig::from_material(base.quad());
    cfg.blur_radius = radius;
    base.clone().backdrop_blur(cfg)
}

/// Rows well inside the element and above the seam: from a quarter of the
/// way down the element to 30 px above the seam. An element that lies
/// entirely below the seam, or carries ink, reads its clean row band
/// instead, where the edge runs white-over-black.
fn measurement_rows(capture: &Capture) -> std::ops::Range<u32> {
    let e = capture.geometry.element_physical();
    let seam = capture.geometry.physical_size().1 / 2;
    let above_seam = (e.y + e.height / 4)..seam.saturating_sub(30);
    if capture.ink.is_none() && above_seam.len() >= 8 {
        return above_seam;
    }
    capture
        .clean_row_band(6)
        .unwrap_or(e.y + e.height / 2..e.y + e.height / 2 + 1)
}

/// Half-width of the profile window: [`HALF`], or what fits inside the
/// element on every row, clear of its rounded corners and its rim.
fn profile_half(capture: &Capture) -> u32 {
    let g = capture.geometry;
    let e = g.element_physical();
    let corner = (g.element.radius * g.scale).ceil() as u32;
    HALF.min((e.width / 2).saturating_sub(corner + 6))
}

pub fn run(dir: &Path, captures: &[Capture]) {
    let largest = captures
        .iter()
        .map(|c| c.geometry.element.width * c.geometry.element.height)
        .fold(0.0f32, f32::max);
    println!("| preset | reference σ (phys px) | current radius → σ | fitted radius → σ |");
    println!("|---|---:|---:|---:|");
    for capture in captures.iter().filter(|c| {
        c.probe == Probe::ContrastSilhouette
            && c.geometry.element.width * c.geometry.element.height == largest
    }) {
        let Some(base) = capture.material() else {
            continue;
        };
        let g = capture.geometry;
        let (pw, ph) = g.physical_size();
        let x0 = pw / 2;
        let rows = measurement_rows(capture);
        let half = profile_half(capture);
        let reference = load_reference(&dir.join(&capture.file)).expect("reference");
        let Some(target) = edge_sigma(&reference, x0, half, rows.clone()) else {
            println!("| {} | unresolved | | |", capture.preset_label());
            continue;
        };
        let probe = capture.probe.render(pw, ph);
        let mut renderer = pollster::block_on(ProbeRenderer::new(g)).expect("renderer");
        let mut sigma_of = |radius: f32| {
            let frame = renderer
                .render(&probe, &with_radius(&base, radius))
                .expect("render");
            edge_sigma(&Frame::from(&frame), x0, half, rows.clone()).unwrap_or(0.0)
        };
        let current = BackdropConfig::from_material(base.quad()).blur_radius;
        let current_sigma = sigma_of(current);
        // σ grows monotonically with radius; bisect on it.
        let (mut lo, mut hi) = (0.5f32, 160.0f32);
        for _ in 0..14 {
            let mid = (lo + hi) / 2.0;
            if sigma_of(mid) < target {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let fitted = (lo + hi) / 2.0;
        let fitted_sigma = sigma_of(fitted);
        println!(
            "| {} | {target:.1} | {current:.1} → {current_sigma:.1} | {fitted:.1} → {fitted_sigma:.1} |",
            capture.preset_label()
        );
    }
}
