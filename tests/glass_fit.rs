//! The glass probe mirror and its fit report.
//!
//! `probe_renderer_maps_one_texel_per_device_pixel` runs on every GPU test
//! pass. `glass_fit_report` is `--ignored`: it needs a reference set, a
//! directory named by `GLASS_REFERENCE_DIR` holding 16-bit PNG captures and
//! a `manifest.json`, and writes `fit_report.md` beside them:
//!
//! ```text
//! GLASS_REFERENCE_DIR=/path/to/set cargo test --features testing --test glass_fit -- --ignored --nocapture
//! ```
//!
//! `export_probe_suite` is also `--ignored`: it writes every probe of the
//! suite as a PNG into `GLASS_PROBE_DIR` at `GLASS_PROBE_SIZE` (physical,
//! default `1600x1200`), named by `Probe::file_stem`, so a capture tool can
//! show exactly the pixels the mirror will render under.
//!
//! Manifest shape (all sizes logical, `scale` device pixels per logical
//! pixel, colours sRGB-encoded `0.0..=1.0`):
//!
//! ```json
//! {
//!   "color_space": "srgb",
//!   "source": "free-form provenance of the captures",
//!   "captures": [{
//!     "file": "p1_regular_light_medium.png",
//!     "probe": "p1", "seed": 1, "level": 0.5,
//!     "width": 800, "height": 600, "scale": 2.0,
//!     "element": { "x": 300, "y": 225, "width": 200, "height": 150, "radius": 16 },
//!     "variant": "regular", "appearance": "light",
//!     "tint": [0.2, 0.4, 0.9, 0.3],
//!     "opacity_preference": "clear", "reduce_transparency": false,
//!     "increase_contrast": false, "window_state": "key"
//!   }]
//! }
//! ```
//!
//! With `GLASS_FIT_DUMP=1` the report job also writes lumina's frame for
//! each capture beside it as `<file>.lumina.png`, for side-by-side
//! inspection of a stage.
//!
//! `seed`, `level` and `tint` are optional. Captures with an accessibility
//! preference on, an inactive window or a non-default opacity preference
//! are scored too, labelled by those axes, since the presets today have no
//! state for them.

use std::path::{Path, PathBuf};

#[path = "glass_fit/blur.rs"]
mod blur;
#[path = "glass_fit/colour.rs"]
mod colour;
#[path = "glass_fit/light.rs"]
mod light;
#[path = "glass_fit/refraction.rs"]
mod refraction;

use lumina::Material;
use lumina::api::Color;
use lumina::testing::{
    ElementRect, FitReport, FitRow, Frame, PixelRect, Probe, ProbeGeometry, ProbeRenderer,
    compare_region_excluding,
};
use lumina::{ColorScheme, GlassVariant};

/// Logical pixels around the element scored with it, so the shadow counts.
const SCORE_MARGIN: f32 = 32.0;

fn centred(width: u32, height: u32, scale: f32, w: f32, h: f32, radius: f32) -> ProbeGeometry {
    ProbeGeometry {
        width,
        height,
        scale,
        element: ElementRect {
            x: (width as f32 - w) / 2.0,
            y: (height as f32 - h) / 2.0,
            width: w,
            height: h,
            radius,
        },
    }
}

#[test]
fn probe_renderer_maps_one_texel_per_device_pixel() {
    let geometry = centred(160, 120, 2.0, 80.0, 60.0, 12.0);
    let mut renderer = pollster::block_on(ProbeRenderer::new(geometry)).expect("renderer");
    let (pw, ph) = geometry.physical_size();
    assert_eq!((pw, ph), (320, 240));

    let probe = Probe::CoordinateRamp.render(pw, ph);
    let frame = renderer
        .render(
            &probe,
            &Material::glass(GlassVariant::Regular, ColorScheme::Light),
        )
        .expect("render");
    assert_eq!((frame.width, frame.height), (pw, ph));

    let element = geometry.element_physical();
    let shadow = element.expanded((SCORE_MARGIN * geometry.scale) as u32, pw, ph);
    let mut outside_exact = 0usize;
    let mut outside = 0usize;
    let mut inside_changed = 0usize;
    for y in 0..ph {
        for x in 0..pw {
            let src = probe.pixel(x, y).unwrap();
            let out = frame.pixel(x, y).unwrap();
            let in_shadow = x >= shadow.x
                && x < shadow.x + shadow.width
                && y >= shadow.y
                && y < shadow.y + shadow.height;
            let in_element = x >= element.x + 8
                && x < element.x + element.width - 8
                && y >= element.y + 8
                && y < element.y + element.height - 8;
            if !in_shadow {
                outside += 1;
                if (0..3).all(|c| src[c].abs_diff(out[c]) <= 1) {
                    outside_exact += 1;
                }
            } else if in_element && (0..3).any(|c| src[c].abs_diff(out[c]) > 8) {
                inside_changed += 1;
            }
        }
    }
    assert!(outside > 0);
    assert_eq!(
        outside_exact, outside,
        "the backdrop outside the element and its shadow must reproduce the probe texel for texel"
    );
    assert!(
        inside_changed > 0,
        "frosted glass over a ramp must change the pixels under it"
    );

    let wrong_size = Probe::Impulse.render(pw / 2, ph);
    assert!(
        renderer
            .render(
                &wrong_size,
                &Material::glass(GlassVariant::Clear, ColorScheme::Light)
            )
            .is_err()
    );
}

#[test]
#[ignore = "writes probe PNGs into GLASS_PROBE_DIR"]
fn export_probe_suite() {
    let dir =
        PathBuf::from(std::env::var_os("GLASS_PROBE_DIR").expect("GLASS_PROBE_DIR is not set"));
    let size = std::env::var("GLASS_PROBE_SIZE").unwrap_or_else(|_| "1600x1200".into());
    let (w, h) = size
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
        .expect("GLASS_PROBE_SIZE is WIDTHxHEIGHT");
    std::fs::create_dir_all(&dir).expect("create GLASS_PROBE_DIR");
    for probe in Probe::suite() {
        let image = probe.render(w, h);
        let path = dir.join(format!("{}_{w}x{h}.png", probe.file_stem()));
        image::RgbaImage::from_raw(w, h, image.rgba)
            .expect("probe buffer is width * height * 4")
            .save(&path)
            .expect("write probe PNG");
        println!("wrote {}", path.display());
    }
}

/// Where a frame differs from the probe by more than `threshold` in any
/// channel, over `region`: the glass silhouette plus whatever the material
/// adds outside it (shadow, rim).
fn silhouette_mask(frame: &Frame, probe: &Frame, region: PixelRect, threshold: f32) -> Vec<bool> {
    let mut mask = Vec::with_capacity((region.width * region.height) as usize);
    for y in region.y..region.y + region.height {
        for x in region.x..region.x + region.width {
            let i = (y * frame.width + x) as usize;
            let (a, b) = (frame.rgb[i], probe.rgb[i]);
            mask.push((0..3).any(|c| (a[c] - b[c]).abs() > threshold));
        }
    }
    mask
}

/// Shape stage: sweeps `corner_smoothing` and reports, per P5 capture, the
/// fraction of pixels whose silhouette membership disagrees with the
/// reference inside each corner box. The reference and lumina masks are
/// both taken at half the interior contrast so shadow and rim, which are
/// fainter, fall outside the mask on both sides.
#[test]
#[ignore = "needs GLASS_REFERENCE_DIR pointing at a reference set"]
fn glass_fit_shape() {
    let dir = PathBuf::from(
        std::env::var_os("GLASS_REFERENCE_DIR").expect("GLASS_REFERENCE_DIR is not set"),
    );
    let (_, captures) = load_set(&dir).expect("manifest");
    let candidates = [0.0, 0.2, 0.4, 0.6, 0.8, 1.0];

    println!(
        "| capture | {} |",
        candidates.map(|c| format!("s={c}")).join(" | ")
    );
    let mut renderer: Option<ProbeRenderer> = None;
    let mut totals = vec![0.0f64; candidates.len()];
    let mut count = 0usize;
    for capture in captures
        .iter()
        .filter(|c| c.probe == Probe::ContrastSilhouette)
    {
        let Some(material) = capture.material() else {
            continue;
        };
        if renderer.as_ref().map(|r| r.geometry()) != Some(capture.geometry) {
            renderer =
                Some(pollster::block_on(ProbeRenderer::new(capture.geometry)).expect("renderer"));
        }
        let Some(r) = renderer.as_mut() else { continue };
        let g = capture.geometry;
        let (pw, ph) = g.physical_size();
        let probe_img = capture.probe.render(pw, ph);
        let probe = Frame::from(&probe_img);
        let reference = load_reference(&dir.join(&capture.file)).expect("reference");
        let element = g.element_physical();
        let corner = ((g.element.radius * g.scale).ceil() as u32 + 4).min(element.width / 2);
        let boxes: [PixelRect; 4] = [
            (element.x, element.y),
            (element.x + element.width - corner, element.y),
            (element.x, element.y + element.height - corner),
            (
                element.x + element.width - corner,
                element.y + element.height - corner,
            ),
        ]
        .map(|(x, y)| PixelRect {
            x,
            y,
            width: corner,
            height: corner,
        });
        // Each corner box lies on one uniform checker field, so its own inner
        // corner gives the interior contrast that sets the mask threshold.
        // A box whose field the fill barely changes (dark glass on black)
        // has no silhouette to read and is skipped.
        let inner = |b: PixelRect| {
            let (x, y) = (
                if b.x == element.x {
                    b.x + b.width - 1
                } else {
                    b.x
                },
                if b.y == element.y {
                    b.y + b.height - 1
                } else {
                    b.y
                },
            );
            let i = (y * pw + x) as usize;
            (0..3)
                .map(|c| (reference.rgb[i][c] - probe.rgb[i][c]).abs())
                .fold(0.0f32, f32::max)
        };
        let boxes: Vec<(PixelRect, f32)> = boxes
            .into_iter()
            .map(|b| (b, inner(b) / 2.0))
            .filter(|(_, t)| *t > 0.05)
            .collect();

        let mut row = Vec::new();
        for (i, smoothing) in candidates.iter().enumerate() {
            let frame = r
                .render(&probe_img, &material.clone().corner_smoothing(*smoothing))
                .expect("render");
            if std::env::var_os("GLASS_FIT_DUMP").is_some() {
                let path = dir.join(format!("{}.s{smoothing}.png", capture.file));
                image::RgbaImage::from_raw(pw, ph, frame.rgba.clone())
                    .and_then(|img| img.save(&path).ok())
                    .expect("write candidate frame");
            }
            let frame = Frame::from(&frame);
            let (mut wrong, mut n) = (0usize, 0usize);
            for &(b, threshold) in &boxes {
                let a = silhouette_mask(&reference, &probe, b, threshold);
                let l = silhouette_mask(&frame, &probe, b, threshold);
                wrong += a.iter().zip(&l).filter(|(x, y)| x != y).count();
                n += a.len();
            }
            let pct = 100.0 * wrong as f64 / n.max(1) as f64;
            totals[i] += pct;
            row.push(format!("{pct:.2}%"));
        }
        count += 1;
        println!(
            "| {} ({} corners) | {} |",
            capture.file,
            boxes.len(),
            row.join(" | ")
        );
    }
    let means: Vec<String> = totals
        .iter()
        .map(|t| format!("{:.2}%", t / count.max(1) as f64))
        .collect();
    println!("| mean | {} |", means.join(" | "));
    let best = totals
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.total_cmp(b.1))
        .map(|(i, _)| candidates[i]);
    println!("best corner_smoothing: {best:?}");
}

/// Colour stage; see `colour.rs`.
#[test]
#[ignore = "needs GLASS_REFERENCE_DIR pointing at a reference set"]
fn glass_fit_colour() {
    let dir = PathBuf::from(
        std::env::var_os("GLASS_REFERENCE_DIR").expect("GLASS_REFERENCE_DIR is not set"),
    );
    let (_, captures) = load_set(&dir).expect("manifest");
    colour::run(&dir, &captures);
}

/// Blur stage; see `blur.rs`.
#[test]
#[ignore = "needs GLASS_REFERENCE_DIR pointing at a reference set"]
fn glass_fit_blur() {
    let dir = PathBuf::from(
        std::env::var_os("GLASS_REFERENCE_DIR").expect("GLASS_REFERENCE_DIR is not set"),
    );
    let (_, captures) = load_set(&dir).expect("manifest");
    blur::run(&dir, &captures);
}

/// Light stage; see `light.rs`.
#[test]
#[ignore = "needs GLASS_REFERENCE_DIR pointing at a reference set"]
fn glass_fit_light() {
    let dir = PathBuf::from(
        std::env::var_os("GLASS_REFERENCE_DIR").expect("GLASS_REFERENCE_DIR is not set"),
    );
    let (_, captures) = load_set(&dir).expect("manifest");
    light::run(&dir, &captures);
}

/// Refraction stage; see `refraction.rs`.
#[test]
#[ignore = "needs GLASS_REFERENCE_DIR pointing at a reference set"]
fn glass_fit_refraction() {
    let dir = PathBuf::from(
        std::env::var_os("GLASS_REFERENCE_DIR").expect("GLASS_REFERENCE_DIR is not set"),
    );
    let (_, captures) = load_set(&dir).expect("manifest");
    refraction::run(&dir, &captures);
}

/// Pixels of a reference frame that carry ink the mirror does not draw:
/// the text a system label is captured with. Read once per set off the
/// black uniform field, where the label and its text contrast most, and
/// shared by every capture of that label.
pub struct InkMask {
    width: u32,
    ink: Vec<bool>,
}

impl InkMask {
    /// Levels a pixel must differ from the label's interior by to count as
    /// ink, out of 255.
    const THRESHOLD: f32 = 25.0;
    /// Pixels the mask grows by on every side, so anti-aliased ink edges
    /// are covered.
    const DILATE: u32 = 2;

    /// Reads the mask off `frame` inside the element's rounded rectangle
    /// (`element` with corner `radius`, physical px), shrunk by `inset`
    /// pixels so the rim does not count and the corners' background stays
    /// outside.
    pub fn read(frame: &Frame, element: PixelRect, radius: f32, inset: u32) -> Self {
        let grey = |x: u32, y: u32| {
            let p = frame.rgb[(y * frame.width + x) as usize];
            (p[0] + p[1] + p[2]) / 3.0 * 255.0
        };
        let (cx, cy) = (
            element.x as f32 + element.width as f32 / 2.0,
            element.y as f32 + element.height as f32 / 2.0,
        );
        let (hw, hh) = (element.width as f32 / 2.0, element.height as f32 / 2.0);
        let r = radius.min(hw).min(hh);
        let inside = |x: u32, y: u32| {
            let (px, py) = ((x as f32 + 0.5 - cx).abs(), (y as f32 + 0.5 - cy).abs());
            let (qx, qy) = (px - (hw - r), py - (hh - r));
            let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
            d <= -(inset as f32)
        };
        let x0 = element.x;
        let x1 = element.x + element.width;
        let y0 = element.y;
        let y1 = element.y + element.height;
        let mut levels: Vec<f32> = (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| inside(x, y))
            .map(|(x, y)| grey(x, y))
            .collect();
        levels.sort_by(f32::total_cmp);
        let median = levels.get(levels.len() / 2).copied().unwrap_or(0.0);
        let mut raw = vec![false; (frame.width * frame.height) as usize];
        for y in y0..y1 {
            for x in x0..x1 {
                raw[(y * frame.width + x) as usize] =
                    inside(x, y) && (grey(x, y) - median).abs() > Self::THRESHOLD;
            }
        }
        let mut ink = raw.clone();
        let d = Self::DILATE as i64;
        for y in y0..y1 {
            for x in x0..x1 {
                if !raw[(y * frame.width + x) as usize] {
                    continue;
                }
                for dy in -d..=d {
                    for dx in -d..=d {
                        let (xx, yy) = (x as i64 + dx, y as i64 + dy);
                        if xx >= 0
                            && yy >= 0
                            && (xx as u32) < frame.width
                            && (yy as u32) < frame.height
                        {
                            ink[(yy as u32 * frame.width + xx as u32) as usize] = true;
                        }
                    }
                }
            }
        }
        Self {
            width: frame.width,
            ink,
        }
    }

    pub fn is_ink(&self, x: u32, y: u32) -> bool {
        self.ink
            .get((y * self.width + x) as usize)
            .copied()
            .unwrap_or(false)
    }
}

/// One entry of the reference manifest.
pub struct Capture {
    pub file: String,
    pub probe: Probe,
    pub geometry: ProbeGeometry,
    variant: String,
    appearance: String,
    tint: Option<Color>,
    axes: Vec<String>,
    /// Ink the capture carries that the mirror does not draw, when the
    /// reference is a system label with text.
    pub ink: Option<std::rc::Rc<InkMask>>,
    /// A callout pointer below the element, (base width, height) in logical
    /// px, which the mirror does not draw either.
    pointer: Option<(f32, f32)>,
}

impl Capture {
    /// Whether pixel `(x, y)` is ink to leave out of every comparison: the
    /// label's text, or its pointer.
    pub fn is_ink(&self, x: u32, y: u32) -> bool {
        self.ink.as_ref().is_some_and(|m| m.is_ink(x, y)) || self.in_pointer(x, y)
    }

    /// Whether `(x, y)` lies in the pointer's box below the element, grown
    /// by 2 px on every side for its anti-aliased edge.
    fn in_pointer(&self, x: u32, y: u32) -> bool {
        let Some((w, h)) = self.pointer else {
            return false;
        };
        let g = self.geometry;
        let e = g.element_physical();
        let (w, h) = ((w * g.scale) as u32 + 4, (h * g.scale) as u32 + 2);
        let cx = e.x + e.width / 2;
        x + w / 2 >= cx && x < cx + w / 2 && y + 2 >= e.y + e.height && y < e.y + e.height + h
    }

    /// Whether the row `y` has ink anywhere across the element.
    pub fn row_has_ink(&self, y: u32) -> bool {
        let e = self.geometry.element_physical();
        (e.x..e.x + e.width).any(|x| self.is_ink(x, y))
    }

    /// `height` consecutive ink-free rows inside the element, at least 3
    /// pixels from its top and bottom edges, nearest its centre row: where
    /// a job that averages rows reads an inked label. Without ink it is
    /// the band around the centre row.
    pub fn clean_row_band(&self, height: u32) -> Option<std::ops::Range<u32>> {
        let e = self.geometry.element_physical();
        let centre = e.y + e.height / 2;
        if self.ink.is_none() {
            return Some(centre - height / 2..centre - height / 2 + height);
        }
        let lo = e.y + 3;
        let hi = (e.y + e.height).saturating_sub(3);
        (lo..hi.saturating_sub(height))
            .filter(|&start| (start..start + height).all(|y| !self.row_has_ink(y)))
            .min_by_key(|&start| (start + height / 2).abs_diff(centre))
            .map(|start| start..start + height)
    }

    pub fn preset_label(&self) -> String {
        let mut label = format!("{}/{}", self.variant, self.appearance);
        if self.tint.is_some() {
            label.push_str("/tinted");
        }
        for axis in &self.axes {
            label.push('/');
            label.push_str(axis);
        }
        label
    }

    /// The current preset for this variant and appearance.
    pub fn material(&self) -> Option<Material> {
        let base = match (self.variant.as_str(), self.appearance.as_str()) {
            ("regular", "light") => Material::glass(GlassVariant::Regular, ColorScheme::Light),
            ("regular", "dark") => Material::glass(GlassVariant::Regular, ColorScheme::Dark),
            ("clear", "light") => Material::glass(GlassVariant::Clear, ColorScheme::Light),
            ("clear", "dark") => Material::glass(GlassVariant::Clear, ColorScheme::Dark),
            ("menu", "light") => Material::glass(GlassVariant::Menu, ColorScheme::Light),
            ("menu", "dark") => Material::glass(GlassVariant::Menu, ColorScheme::Dark),
            ("tooltip", "light") => Material::glass(GlassVariant::Tooltip, ColorScheme::Light),
            ("tooltip", "dark") => Material::glass(GlassVariant::Tooltip, ColorScheme::Dark),
            _ => return None,
        };
        Some(match self.tint {
            Some(tint) => base.glass_tint(tint),
            None => base,
        })
    }
}

fn parse_manifest(text: &str) -> Result<(Vec<String>, Vec<Capture>), String> {
    let root: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut header = Vec::new();
    for key in ["source", "color_space"] {
        if let Some(v) = root.get(key).and_then(|v| v.as_str()) {
            header.push(format!("{key}: {v}"));
        }
    }
    let entries = root
        .get("captures")
        .and_then(|v| v.as_array())
        .ok_or("manifest has no `captures` array")?;
    let captures = entries
        .iter()
        .enumerate()
        .map(|(i, e)| parse_capture(e).map_err(|m| format!("captures[{i}]: {m}")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((header, captures))
}

fn parse_capture(e: &serde_json::Value) -> Result<Capture, String> {
    let str_field = |k: &str| {
        e.get(k)
            .and_then(|v| v.as_str())
            .map(str::to_owned)
            .ok_or(format!("missing string `{k}`"))
    };
    let num = |v: &serde_json::Value, k: &str| {
        v.get(k)
            .and_then(|v| v.as_f64())
            .map(|v| v as f32)
            .ok_or(format!("missing number `{k}`"))
    };
    let probe_id = str_field("probe")?;
    let probe = Probe::from_id(
        &probe_id,
        e.get("seed").and_then(|v| v.as_u64()),
        e.get("level").and_then(|v| v.as_f64()).map(|v| v as f32),
    )
    .ok_or(format!("unknown probe `{probe_id}`"))?;
    let element = e.get("element").ok_or("missing `element`")?;
    let geometry = ProbeGeometry {
        width: num(e, "width")? as u32,
        height: num(e, "height")? as u32,
        scale: num(e, "scale")?,
        element: ElementRect {
            x: num(element, "x")?,
            y: num(element, "y")?,
            width: num(element, "width")?,
            height: num(element, "height")?,
            radius: num(element, "radius")?,
        },
    };
    let tint = match e.get("tint").and_then(|v| v.as_array()) {
        Some(c) if c.len() == 4 => {
            let f = |i: usize| c[i].as_f64().unwrap_or(0.0) as f32;
            Some(Color::srgb(f(0), f(1), f(2)).with_alpha(f(3)))
        }
        _ => None,
    };
    let mut axes = Vec::new();
    if let Some(p) = e.get("opacity_preference").and_then(|v| v.as_str())
        && p != "clear"
    {
        axes.push(format!("opacity={p}"));
    }
    for flag in ["reduce_transparency", "increase_contrast"] {
        if e.get(flag).and_then(|v| v.as_bool()) == Some(true) {
            axes.push(flag.to_owned());
        }
    }
    if let Some(s) = e.get("window_state").and_then(|v| v.as_str())
        && s != "key"
    {
        axes.push(format!("window={s}"));
    }
    Ok(Capture {
        file: str_field("file")?,
        probe,
        geometry,
        variant: str_field("variant")?,
        appearance: str_field("appearance")?,
        tint,
        axes,
        ink: None,
        pointer: e.get("pointer").and_then(|p| {
            Some((
                p.get("width")?.as_f64()? as f32,
                p.get("height")?.as_f64()? as f32,
            ))
        }),
    })
}

/// Parses the set's manifest and, for captures of a system label that
/// carries text (`variant == "tooltip"`), attaches the ink mask read off
/// that label's black uniform field.
fn load_set(dir: &Path) -> Result<(Vec<String>, Vec<Capture>), String> {
    let manifest = std::fs::read_to_string(dir.join("manifest.json"))
        .map_err(|e| format!("manifest.json: {e}"))?;
    let (header, mut captures) = parse_manifest(&manifest)?;
    let mut masks: std::collections::BTreeMap<String, std::rc::Rc<InkMask>> = Default::default();
    for appearance in captures
        .iter()
        .filter(|c| c.variant == "tooltip")
        .map(|c| c.appearance.clone())
        .collect::<std::collections::BTreeSet<_>>()
    {
        let black = captures
            .iter()
            .find(|c| {
                c.variant == "tooltip"
                    && c.appearance == appearance
                    && c.probe == (Probe::UniformField { level: 0.0 })
            })
            .ok_or(format!(
                "{appearance} label set has no black uniform field to read ink from"
            ))?;
        let frame = load_reference(&dir.join(&black.file))?;
        let g = black.geometry;
        let inset = (3.0 * g.scale) as u32;
        masks.insert(
            appearance,
            std::rc::Rc::new(InkMask::read(
                &frame,
                g.element_physical(),
                g.element.radius * g.scale,
                inset,
            )),
        );
    }
    for c in &mut captures {
        if c.variant == "tooltip" {
            c.ink = masks.get(&c.appearance).cloned();
        }
    }
    Ok((header, captures))
}

pub fn load_reference(path: &Path) -> Result<Frame, String> {
    let image = image::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (w, h) = (image.width(), image.height());
    let frame = match image {
        image::DynamicImage::ImageRgba16(img) => Frame::from_rgba16(w, h, img.as_raw()),
        image::DynamicImage::ImageRgb16(img) => Frame::from_rgba16(
            w,
            h,
            &img.as_raw()
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|&[r, g, b]| [r, g, b, u16::MAX])
                .collect::<Vec<_>>(),
        ),
        other => Frame::from_rgba8(w, h, other.to_rgba8().as_raw()),
    };
    frame.ok_or_else(|| format!("{}: pixel buffer size mismatch", path.display()))
}

#[test]
#[ignore = "needs GLASS_REFERENCE_DIR pointing at a reference set"]
fn glass_fit_report() {
    let dir = PathBuf::from(
        std::env::var_os("GLASS_REFERENCE_DIR").expect("GLASS_REFERENCE_DIR is not set"),
    );
    let (header, captures) = load_set(&dir).expect("manifest");

    let mut report = FitReport {
        header,
        rows: Vec::new(),
    };
    report
        .header
        .push(format!("reference set: {}", dir.display()));
    report
        .header
        .push(format!("score region: element + {SCORE_MARGIN} logical px"));

    let dump = std::env::var_os("GLASS_FIT_DUMP").is_some();
    let mut renderer: Option<ProbeRenderer> = None;
    for capture in &captures {
        let row = |result| FitRow {
            preset: capture.preset_label(),
            probe: capture.probe.to_string(),
            reference: capture.file.clone(),
            result,
        };
        let Some(material) = capture.material() else {
            report.push(row(Err(format!(
                "no preset for {}/{}",
                capture.variant, capture.appearance
            ))));
            continue;
        };
        if renderer.as_ref().map(|r| r.geometry()) != Some(capture.geometry) {
            renderer =
                Some(pollster::block_on(ProbeRenderer::new(capture.geometry)).expect("renderer"));
        }
        let Some(r) = renderer.as_mut() else { continue };
        if report.header.iter().all(|h| !h.starts_with("gpu:")) {
            report.header.push(format!("gpu: {}", r.adapter_name()));
        }
        let (pw, ph) = capture.geometry.physical_size();
        let result = load_reference(&dir.join(&capture.file)).and_then(|reference| {
            let probe = capture.probe.render(pw, ph);
            let frame = r.render(&probe, &material).map_err(|e| e.to_string())?;
            if dump {
                let path = dir.join(format!("{}.lumina.png", capture.file));
                image::RgbaImage::from_raw(pw, ph, frame.rgba.clone())
                    .and_then(|img| img.save(&path).ok())
                    .ok_or_else(|| format!("could not write {}", path.display()))?;
            }
            let region: PixelRect = capture.geometry.element_physical().expanded(
                (SCORE_MARGIN * capture.geometry.scale) as u32,
                pw,
                ph,
            );
            compare_region_excluding(&reference, &Frame::from(&frame), region, |x, y| {
                capture.is_ink(x, y)
            })
            .map_err(|e| e.to_string())
        });
        report.push(row(result));
    }

    let text = report.to_string();
    println!("{text}");
    std::fs::write(dir.join("fit_report.md"), &text).expect("write fit_report.md");
    assert!(
        report.rows.iter().any(|r| r.result.is_ok()),
        "no capture could be scored"
    );
}

/// The colour stage is a property of the material, not of the render
/// target: a glass panel over a uniform backdrop reads the same whether the
/// compositor blends in linear light (sRGB-format target) or in gamma space
/// (Unorm target, the widget runner's default). Under gamma compositing the
/// blur texture already holds encoded values, and a stage that encoded them
/// again drove the fitted dark preset to black.
#[test]
fn glass_colour_stage_is_independent_of_the_target_format() {
    use lumina::ClippedQuadGroup;
    use lumina::Quad;
    use lumina::backend::headless::HeadlessConfig;
    use lumina::testing::CompositorTestHarness;
    let (w, h) = (400u32, 300u32);
    let bg = Color::srgb(30.0 / 255.0, 27.0 / 255.0, 75.0 / 255.0);
    let quads = || {
        vec![
            Quad::new().at(0.0, 0.0).size(w as f32, h as f32).color(bg),
            Quad::new()
                .at(50.0, 50.0)
                .z(1.0)
                .size(200.0, 120.0)
                .corner_radius(12.0)
                .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Dark)),
        ]
    };
    let at = |px: &[u8], x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        [px[i], px[i + 1], px[i + 2]]
    };
    let mut interiors = Vec::new();
    for format in [
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Rgba8Unorm,
    ] {
        let mut harness = pollster::block_on(CompositorTestHarness::with_config(
            HeadlessConfig::new(w, h).format(format),
            "tests/golden",
        ))
        .expect("harness");
        let auto = harness
            .render_auto_backdrop(&quads(), wgpu::Color::BLACK, 0.0)
            .expect("auto path");
        let groups = vec![ClippedQuadGroup {
            filter: None,
            clip_rect: None,
            clip_shapes: vec![],
            alpha_mask: None,
            quads: quads(),
            overlay_index: None,
            screen_layer: None,
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: None,
        }];
        let clipped = harness
            .render_clipped_groups(&groups, wgpu::Color::BLACK)
            .expect("clipped path");
        assert_eq!(
            at(&auto, 150, 110),
            at(&clipped, 150, 110),
            "{format:?}: paths disagree"
        );
        assert_eq!(
            at(&auto, 20, 20),
            [30, 27, 75],
            "{format:?}: backdrop outside the glass"
        );
        interiors.push(at(&auto, 150, 110));
    }
    let [srgb, unorm] = [interiors[0], interiors[1]];
    assert!(
        (0..3).all(|c| srgb[c].abs_diff(unorm[c]) <= 2),
        "glass interior differs by target format: sRGB {srgb:?} vs Unorm {unorm:?}"
    );
    assert!(
        srgb[2] > 60,
        "the dark preset over a blue backdrop must keep the blue: {srgb:?}"
    );
}
