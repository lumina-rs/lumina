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
    let yc = e.y + e.height / 2;
    let column = |f: &Frame, x: u32| {
        (yc - ROWS..yc + ROWS)
            .map(|y| f.rgb[(y * f.width + x) as usize][0])
            .sum::<f32>()
            / (2 * ROWS) as f32
    };
    // Least-squares R_out = a·R_in + b over the flat interior band.
    let (mut sx, mut sy, mut sxx, mut sxy, mut n) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for x in e.x + FLAT_MARGIN..e.x + e.width - FLAT_MARGIN {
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

fn with_edge(base: &Material, strength: f32, edge: f32, ior: f32) -> Material {
    let mut cfg = BackdropConfig::from_material(base.quad());
    cfg.displacement_strength = strength;
    cfg.displacement_edge_strength = edge;
    cfg.displacement_ior = ior;
    base.clone().backdrop_blur(cfg)
}

fn fmt(p: &[f32]) -> String {
    p.iter()
        .map(|v| format!("{v:5.1}"))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn run(dir: &Path, captures: &[Capture]) {
    println!(
        "distance from edge (physical px): {}",
        fmt(&DISTANCES.map(|d| d as f32))
    );
    for capture in captures
        .iter()
        .filter(|c| c.probe == Probe::CoordinateRamp && c.geometry.element.width >= 300.0)
    {
        let Some(base) = capture.material() else {
            continue;
        };
        let g = capture.geometry;
        let (pw, ph) = g.physical_size();
        let probe_img = capture.probe.render(pw, ph);
        let probe = Frame::from(&probe_img);
        let reference = load_reference(&dir.join(&capture.file)).expect("reference");
        let mut renderer = pollster::block_on(ProbeRenderer::new(g)).expect("renderer");
        println!(
            "\n{} {}x{}: inward displacement, physical px",
            capture.preset_label(),
            g.element.width,
            g.element.height
        );
        println!(
            "  reference        {}",
            fmt(&profile(&reference, &probe, capture))
        );
        let cfg = BackdropConfig::from_material(base.quad());
        let current = renderer.render(&probe_img, &base).expect("render");
        println!(
            "  lumina current   {}   (strength {} edge {} ior {})",
            fmt(&profile(&Frame::from(&current), &probe, capture)),
            cfg.displacement_strength,
            cfg.displacement_edge_strength,
            cfg.displacement_ior
        );
        // A hair of centre strength keeps the displacement path enabled
        // (the scissor expansion gates on it) while the edge band is swept.
        for (strength, edge, ior) in [
            (0.0, 0.0, 1.5),
            (0.01, 0.1, 1.5),
            (0.01, 0.3, 1.5),
            (0.01, 0.6, 1.5),
            (0.01, 0.3, 2.0),
        ] {
            let frame = renderer
                .render(&probe_img, &with_edge(&base, strength, edge, ior))
                .expect("render");
            println!(
                "  lumina s{strength} e{edge} ior{ior} {}",
                fmt(&profile(&Frame::from(&frame), &probe, capture))
            );
        }
    }
}
