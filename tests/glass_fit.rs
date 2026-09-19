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
    compare_region,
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
    let manifest = std::fs::read_to_string(dir.join("manifest.json")).expect("manifest.json");
    let (_, captures) = parse_manifest(&manifest).expect("manifest");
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
    let manifest = std::fs::read_to_string(dir.join("manifest.json")).expect("manifest.json");
    let (_, captures) = parse_manifest(&manifest).expect("manifest");
    colour::run(&dir, &captures);
}

/// Blur stage; see `blur.rs`.
#[test]
#[ignore = "needs GLASS_REFERENCE_DIR pointing at a reference set"]
fn glass_fit_blur() {
    let dir = PathBuf::from(
        std::env::var_os("GLASS_REFERENCE_DIR").expect("GLASS_REFERENCE_DIR is not set"),
    );
    let manifest = std::fs::read_to_string(dir.join("manifest.json")).expect("manifest.json");
    let (_, captures) = parse_manifest(&manifest).expect("manifest");
    blur::run(&dir, &captures);
}

/// Light stage; see `light.rs`.
#[test]
#[ignore = "needs GLASS_REFERENCE_DIR pointing at a reference set"]
fn glass_fit_light() {
    let dir = PathBuf::from(
        std::env::var_os("GLASS_REFERENCE_DIR").expect("GLASS_REFERENCE_DIR is not set"),
    );
    let manifest = std::fs::read_to_string(dir.join("manifest.json")).expect("manifest.json");
    let (_, captures) = parse_manifest(&manifest).expect("manifest");
    light::run(&dir, &captures);
}

/// Refraction stage; see `refraction.rs`.
#[test]
#[ignore = "needs GLASS_REFERENCE_DIR pointing at a reference set"]
fn glass_fit_refraction() {
    let dir = PathBuf::from(
        std::env::var_os("GLASS_REFERENCE_DIR").expect("GLASS_REFERENCE_DIR is not set"),
    );
    let manifest = std::fs::read_to_string(dir.join("manifest.json")).expect("manifest.json");
    let (_, captures) = parse_manifest(&manifest).expect("manifest");
    refraction::run(&dir, &captures);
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
}

impl Capture {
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
    })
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
                .chunks_exact(3)
                .flat_map(|p| [p[0], p[1], p[2], u16::MAX])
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
    let manifest = std::fs::read_to_string(dir.join("manifest.json")).expect("manifest.json");
    let (header, captures) = parse_manifest(&manifest).expect("manifest");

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
            compare_region(&reference, &Frame::from(&frame), region).map_err(|e| e.to_string())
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
