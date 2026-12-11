//! OpenType COLRv1 color-glyph rasterizer built on `ttf-parser` + `tiny-skia`.
//!
//! `swash` handles monochrome outlines, CBDT/sbix bitmap strikes, and COLRv0
//! layered glyphs, but has no COLRv1 support — and Google Fonts serves Noto
//! Color Emoji as pure COLRv1 (`baseGlyphRecords = 0`). This module fills that
//! gap by driving `ttf_parser::colr::Painter` over `tiny_skia::Pixmap` and
//! returning premultiplied sRGB RGBA bitmaps for upload into
//! [`ColorGlyphAtlas`](super::ColorGlyphAtlas).

use tiny_skia::{
    BlendMode, Color, FillRule, GradientStop, LinearGradient, Mask, Paint as SkPaint, Path,
    PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode,
    SweepGradient, Transform as SkTransform,
};
use ttf_parser::colr::{
    ClipBox, ColorStop, CompositeMode, GradientExtend, Paint as ColrPaint, Painter as ColrPainter,
};
use ttf_parser::{Face, GlyphId, OutlineBuilder, RgbaColor, Transform as TtfTransform};

use super::ColorGlyphAtlas;

/// Synthetic italic horizontal slant (matches `swash`'s ~14° faux-italic).
const FAKE_ITALIC_SKEW: f32 = 0.25;

/// Degenerate-geometry epsilon matching Skia's `SK_ScalarNearlyZero`.
const NEARLY_ZERO: f32 = 1.0 / 4096.0;

/// Small non-zero start-angle shift (degrees) used to bypass a `tiny-skia`
/// 0.12 sweep-gradient bug where `bias == 0.0` skips `ApplyConcentricScaleBias`
/// even when `scale != 1.0`.
const SWEEP_NONZERO_BIAS_DEG: f32 = 1e-3;

/// Rasterized color glyph ready for upload to [`ColorGlyphAtlas`](super::ColorGlyphAtlas).
pub(crate) struct RasterizedColorGlyph {
    /// Left bearing in pixels from the pen origin (positive = right).
    pub left: i32,
    /// Top bearing in pixels above the pen baseline (positive = up, matching
    /// `swash::scale::Placement::top`).
    pub top: i32,
    /// Bitmap width in pixels (`> 0`).
    pub width: u32,
    /// Bitmap height in pixels (`> 0`).
    pub height: u32,
    /// Premultiplied sRGB RGBA bytes (`width * height * 4`).
    pub data: Vec<u8>,
}

/// Rasterizes a COLR glyph (v1 paint graph or v0 layers) from raw font face
/// bytes at `px_per_em` pixels per em.
///
/// Returns `None` if the face cannot be parsed, the glyph has no COLR
/// definition, the bounding box is empty or exceeds
/// [`ColorGlyphAtlas::DEFAULT_MAX_SIZE`], or the paint graph produces no
/// visible pixels.
pub(crate) fn rasterize_colr_glyph(
    font_data: &[u8],
    face_index: u32,
    glyph_id: u16,
    px_per_em: f32,
    fake_italic: bool,
    foreground: [u8; 4],
) -> Option<RasterizedColorGlyph> {
    if !px_per_em.is_finite() || px_per_em <= 0.0 {
        return None;
    }

    let face = Face::parse(font_data, face_index).ok()?;
    let colr = face.tables().colr?;
    let gid = GlyphId(glyph_id);
    if !colr.contains(gid) {
        return None;
    }

    let upem = f32::from(face.units_per_em());
    if upem <= 0.0 {
        return None;
    }
    let scale = px_per_em / upem;

    let fg = RgbaColor::new(foreground[0], foreground[1], foreground[2], foreground[3]);
    let base_font_ts = if fake_italic {
        SkTransform::from_row(1.0, 0.0, FAKE_ITALIC_SKEW, 1.0, 0.0, 0.0)
    } else {
        SkTransform::identity()
    };

    // Determine glyph bounds in transformed font space (Y-up).
    let (x_min, y_min, x_max, y_max) = compute_glyph_bounds(&face, gid, fg, base_font_ts)?;
    if !x_min.is_finite()
        || !y_min.is_finite()
        || !x_max.is_finite()
        || !y_max.is_finite()
        || x_max <= x_min
        || y_max <= y_min
    {
        return None;
    }

    // Map font-space bounds (Y-up) into screen-space pixels (Y-down, origin at
    // pen baseline): screen_x = x * scale, screen_y = -y * scale.
    let left = (x_min * scale).floor() as i32;
    let right = (x_max * scale).ceil() as i32;
    let top_screen = (-y_max * scale).floor() as i32;
    let bottom_screen = (-y_min * scale).ceil() as i32;

    let width = u32::try_from(right.checked_sub(left)?).ok()?;
    let height = u32::try_from(bottom_screen.checked_sub(top_screen)?).ok()?;
    let max_dim = ColorGlyphAtlas::DEFAULT_MAX_SIZE;
    if width == 0 || height == 0 || width > max_dim || height > max_dim {
        return None;
    }

    // Swash `Placement::top` is the distance *up* from the baseline.
    let placement_top = top_screen.checked_neg()?;

    // Font (Y-up) -> Pixmap (Y-down):
    //   px = font_x * scale - left
    //   py = -font_y * scale + placement_top
    let font_to_pixmap = SkTransform::from_row(
        scale,
        0.0,
        0.0,
        -scale,
        -(left as f32),
        placement_top as f32,
    )
    .pre_concat(base_font_ts);

    let pixmap = Pixmap::new(width, height)?;
    let mut painter = SkiaColrPainter::new(&face, pixmap, font_to_pixmap);
    face.paint_color_glyph(gid, 0, fg, &mut painter)?;
    let pixmap = painter.finish()?;

    // Skip glyphs that painted zero non-transparent pixels.
    if pixmap.pixels().iter().all(|p| p.alpha() == 0) {
        return None;
    }

    Some(RasterizedColorGlyph {
        left,
        top: placement_top,
        width,
        height,
        data: pixmap.take(),
    })
}

/// Computes font-space `(x_min, y_min, x_max, y_max)` bounds for a COLR glyph,
/// preferring the COLRv1 `ClipBox` when present and falling back to traversing
/// the paint graph's transformed glyph outlines.
fn compute_glyph_bounds(
    face: &Face<'_>,
    gid: GlyphId,
    fg: RgbaColor,
    base_ts: SkTransform,
) -> Option<(f32, f32, f32, f32)> {
    if let Some(clip) = face
        .tables()
        .colr
        .and_then(|colr| colr.clip_box(gid, face.variation_coordinates()))
    {
        return transform_rect_bounds(clip.x_min, clip.y_min, clip.x_max, clip.y_max, base_ts);
    }

    let mut bounds_painter = BoundsColrPainter::new(face, base_ts);
    let _ = face.paint_color_glyph(gid, 0, fg, &mut bounds_painter);
    if let Some(bounds) = bounds_painter.bounds {
        return Some(bounds);
    }

    let bb = face.glyph_bounding_box(gid)?;
    transform_rect_bounds(
        f32::from(bb.x_min),
        f32::from(bb.y_min),
        f32::from(bb.x_max),
        f32::from(bb.y_max),
        base_ts,
    )
}

fn transform_rect_bounds(
    x_min: f32,
    y_min: f32,
    x_max: f32,
    y_max: f32,
    ts: SkTransform,
) -> Option<(f32, f32, f32, f32)> {
    let mut corners = [
        Point::from_xy(x_min, y_min),
        Point::from_xy(x_max, y_min),
        Point::from_xy(x_max, y_max),
        Point::from_xy(x_min, y_max),
    ];
    ts.map_points(&mut corners);
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for p in corners {
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
        max_y = max_y.max(p.y);
    }
    (min_x.is_finite() && max_x > min_x && max_y > min_y).then_some((min_x, min_y, max_x, max_y))
}

/// Fast bounds-only painter used when a COLRv1 glyph has no `ClipBox` entry.
struct BoundsColrPainter<'a> {
    face: &'a Face<'a>,
    transforms: Vec<SkTransform>,
    bounds: Option<(f32, f32, f32, f32)>,
}

impl<'a> BoundsColrPainter<'a> {
    fn new(face: &'a Face<'a>, base_ts: SkTransform) -> Self {
        Self {
            face,
            transforms: vec![base_ts],
            bounds: None,
        }
    }

    fn current_transform(&self) -> SkTransform {
        self.transforms
            .last()
            .copied()
            .unwrap_or_else(SkTransform::identity)
    }

    fn expand(&mut self, rect: (f32, f32, f32, f32)) {
        self.bounds = Some(match self.bounds {
            None => rect,
            Some((x0, y0, x1, y1)) => (
                x0.min(rect.0),
                y0.min(rect.1),
                x1.max(rect.2),
                y1.max(rect.3),
            ),
        });
    }
}

impl<'a> ColrPainter<'a> for BoundsColrPainter<'a> {
    fn outline_glyph(&mut self, glyph_id: GlyphId) {
        if let Some(bb) = self.face.glyph_bounding_box(glyph_id)
            && let Some(rect) = transform_rect_bounds(
                f32::from(bb.x_min),
                f32::from(bb.y_min),
                f32::from(bb.x_max),
                f32::from(bb.y_max),
                self.current_transform(),
            )
        {
            self.expand(rect);
        }
    }

    fn paint(&mut self, _paint: ColrPaint<'a>) {}
    fn push_clip(&mut self) {}
    fn push_clip_box(&mut self, clipbox: ClipBox) {
        if let Some(rect) = transform_rect_bounds(
            clipbox.x_min,
            clipbox.y_min,
            clipbox.x_max,
            clipbox.y_max,
            self.current_transform(),
        ) {
            self.expand(rect);
        }
    }
    fn pop_clip(&mut self) {}
    fn push_layer(&mut self, _mode: CompositeMode) {}
    fn pop_layer(&mut self) {}

    fn push_transform(&mut self, transform: TtfTransform) {
        let next = self
            .current_transform()
            .pre_concat(to_skia_transform(transform));
        self.transforms.push(next);
    }

    fn pop_transform(&mut self) {
        if self.transforms.len() > 1 {
            self.transforms.pop();
        }
    }
}

/// Bridges `ttf_parser::OutlineBuilder` to `tiny_skia::PathBuilder`.
struct SkiaOutlineBuilder(PathBuilder);

impl SkiaOutlineBuilder {
    fn new() -> Self {
        Self(PathBuilder::new())
    }

    fn finish(self) -> Option<Path> {
        self.0.finish()
    }
}

impl OutlineBuilder for SkiaOutlineBuilder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.quad_to(x1, y1, x, y);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.cubic_to(x1, y1, x2, y2, x, y);
    }

    fn close(&mut self) {
        self.0.close();
    }
}

struct LayerEntry {
    pixmap: Pixmap,
    mode: BlendMode,
}

/// `ttf_parser::colr::Painter` implementation rendering into a `tiny_skia::Pixmap`.
struct SkiaColrPainter<'a> {
    face: &'a Face<'a>,
    width: u32,
    height: u32,
    /// Active render-target stack. Bottom entry is the root glyph pixmap.
    layers: Vec<LayerEntry>,
    /// Cumulative font-to-pixmap transform stack.
    transforms: Vec<SkTransform>,
    /// Cumulative alpha clip mask stack. Each entry already intersects its
    /// parent mask, so drawing only needs to reference `clips.last()`.
    clips: Vec<Mask>,
    /// Most recent outline from `outline_glyph`, consumed by `push_clip()`
    /// (COLRv1 `PaintGlyph`) or directly by `paint()` (COLRv0 layers).
    pending_outline: Option<Option<Path>>,
}

impl<'a> SkiaColrPainter<'a> {
    fn new(face: &'a Face<'a>, root: Pixmap, font_to_pixmap: SkTransform) -> Self {
        let width = root.width();
        let height = root.height();
        Self {
            face,
            width,
            height,
            layers: vec![LayerEntry {
                pixmap: root,
                mode: BlendMode::SourceOver,
            }],
            transforms: vec![font_to_pixmap],
            clips: Vec::new(),
            pending_outline: None,
        }
    }

    fn finish(mut self) -> Option<Pixmap> {
        while self.layers.len() > 1 {
            self.pop_layer();
        }
        self.layers.pop().map(|entry| entry.pixmap)
    }

    fn current_transform(&self) -> SkTransform {
        self.transforms
            .last()
            .copied()
            .unwrap_or_else(SkTransform::identity)
    }

    fn push_clip_path(&mut self, path: Option<&Path>) {
        let Some(mut mask) = Mask::new(self.width, self.height) else {
            return;
        };
        if let Some(p) = path {
            mask.fill_path(p, FillRule::Winding, true, self.current_transform());
        }
        if let Some(parent) = self.clips.last() {
            for (dst, &src) in mask.data_mut().iter_mut().zip(parent.data().iter()) {
                *dst = ((u16::from(*dst) * u16::from(src) + 127) / 255) as u8;
            }
        }
        self.clips.push(mask);
    }

    fn build_shader(&self, paint: ColrPaint<'a>, ts: SkTransform) -> Option<Shader<'static>> {
        let coords = self.face.variation_coordinates();
        match paint {
            ColrPaint::Solid(c) => Some(Shader::SolidColor(to_skia_color(c))),
            ColrPaint::LinearGradient(lg) => {
                let stops: Vec<ColorStop> = lg.stops(0, coords).collect();
                build_linear_shader(
                    Point::from_xy(lg.x0, lg.y0),
                    Point::from_xy(lg.x1, lg.y1),
                    Point::from_xy(lg.x2, lg.y2),
                    stops,
                    to_spread_mode(lg.extend),
                    ts,
                )
            }
            ColrPaint::RadialGradient(rg) => {
                let stops: Vec<ColorStop> = rg.stops(0, coords).collect();
                build_radial_shader(
                    Point::from_xy(rg.x0, rg.y0),
                    rg.r0,
                    Point::from_xy(rg.x1, rg.y1),
                    rg.r1,
                    stops,
                    to_spread_mode(rg.extend),
                    ts,
                )
            }
            ColrPaint::SweepGradient(sg) => {
                let stops: Vec<ColorStop> = sg.stops(0, coords).collect();
                build_sweep_shader(
                    Point::from_xy(sg.center_x, sg.center_y),
                    sg.start_angle,
                    sg.end_angle,
                    stops,
                    to_spread_mode(sg.extend),
                    ts,
                )
            }
        }
    }
}

impl<'a> ColrPainter<'a> for SkiaColrPainter<'a> {
    fn outline_glyph(&mut self, glyph_id: GlyphId) {
        let mut builder = SkiaOutlineBuilder::new();
        let path = self
            .face
            .outline_glyph(glyph_id, &mut builder)
            .and_then(|_| builder.finish());
        self.pending_outline = Some(path);
    }

    fn paint(&mut self, paint: ColrPaint<'a>) {
        let current_ts = self.current_transform();

        // COLRv0 calls `outline_glyph` then `paint` directly without
        // `push_clip`. COLRv1 `PaintGlyph` consumes `pending_outline` inside
        // `push_clip`, so `pending_outline` is `None` here and we fill the
        // full pixmap clipped by the active mask stack.
        if let Some(maybe_path) = self.pending_outline.take() {
            let Some(path) = maybe_path else {
                return;
            };
            // `fill_path` applies `current_ts` to both the path and the shader,
            // so the shader itself takes identity transform here.
            let Some(shader) = self.build_shader(paint, SkTransform::identity()) else {
                return;
            };
            let sk_paint = SkPaint {
                shader,
                anti_alias: true,
                ..SkPaint::default()
            };
            let mask = self.clips.last();
            if let Some(target) = self.layers.last_mut() {
                target
                    .pixmap
                    .fill_path(&path, &sk_paint, FillRule::Winding, current_ts, mask);
            }
            return;
        }

        let Some(shader) = self.build_shader(paint, current_ts) else {
            return;
        };
        let sk_paint = SkPaint {
            shader,
            anti_alias: true,
            ..SkPaint::default()
        };
        let Some(full_rect) = Rect::from_xywh(0.0, 0.0, self.width as f32, self.height as f32)
        else {
            return;
        };
        let mask = self.clips.last();
        if let Some(target) = self.layers.last_mut() {
            target
                .pixmap
                .fill_rect(full_rect, &sk_paint, SkTransform::identity(), mask);
        }
    }

    fn push_clip(&mut self) {
        let path = self.pending_outline.take().flatten();
        self.push_clip_path(path.as_ref());
    }

    fn push_clip_box(&mut self, clipbox: ClipBox) {
        let path = Rect::from_ltrb(clipbox.x_min, clipbox.y_min, clipbox.x_max, clipbox.y_max)
            .map(PathBuilder::from_rect);
        self.push_clip_path(path.as_ref());
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn push_layer(&mut self, mode: CompositeMode) {
        if let Some(pixmap) = Pixmap::new(self.width, self.height) {
            self.layers.push(LayerEntry {
                pixmap,
                mode: to_blend_mode(mode),
            });
        }
    }

    fn pop_layer(&mut self) {
        if self.layers.len() <= 1 {
            return;
        }
        let Some(top) = self.layers.pop() else {
            return;
        };
        let mask = self.clips.last();
        if let Some(parent) = self.layers.last_mut() {
            let paint = PixmapPaint {
                opacity: 1.0,
                blend_mode: top.mode,
                quality: tiny_skia::FilterQuality::Nearest,
            };
            parent.pixmap.draw_pixmap(
                0,
                0,
                top.pixmap.as_ref(),
                &paint,
                SkTransform::identity(),
                mask,
            );
        }
    }

    fn push_transform(&mut self, transform: TtfTransform) {
        let next = self
            .current_transform()
            .pre_concat(to_skia_transform(transform));
        self.transforms.push(next);
    }

    fn pop_transform(&mut self) {
        if self.transforms.len() > 1 {
            self.transforms.pop();
        }
    }
}

#[inline]
fn to_skia_transform(t: TtfTransform) -> SkTransform {
    SkTransform::from_row(t.a, t.b, t.c, t.d, t.e, t.f)
}

#[inline]
fn to_skia_color(c: RgbaColor) -> Color {
    Color::from_rgba8(c.red, c.green, c.blue, c.alpha)
}

#[inline]
fn to_spread_mode(extend: GradientExtend) -> SpreadMode {
    match extend {
        GradientExtend::Pad => SpreadMode::Pad,
        GradientExtend::Repeat => SpreadMode::Repeat,
        GradientExtend::Reflect => SpreadMode::Reflect,
    }
}

#[inline]
fn to_blend_mode(mode: CompositeMode) -> BlendMode {
    match mode {
        CompositeMode::Clear => BlendMode::Clear,
        CompositeMode::Source => BlendMode::Source,
        CompositeMode::Destination => BlendMode::Destination,
        CompositeMode::SourceOver => BlendMode::SourceOver,
        CompositeMode::DestinationOver => BlendMode::DestinationOver,
        CompositeMode::SourceIn => BlendMode::SourceIn,
        CompositeMode::DestinationIn => BlendMode::DestinationIn,
        CompositeMode::SourceOut => BlendMode::SourceOut,
        CompositeMode::DestinationOut => BlendMode::DestinationOut,
        CompositeMode::SourceAtop => BlendMode::SourceAtop,
        CompositeMode::DestinationAtop => BlendMode::DestinationAtop,
        CompositeMode::Xor => BlendMode::Xor,
        CompositeMode::Plus => BlendMode::Plus,
        CompositeMode::Screen => BlendMode::Screen,
        CompositeMode::Overlay => BlendMode::Overlay,
        CompositeMode::Darken => BlendMode::Darken,
        CompositeMode::Lighten => BlendMode::Lighten,
        CompositeMode::ColorDodge => BlendMode::ColorDodge,
        CompositeMode::ColorBurn => BlendMode::ColorBurn,
        CompositeMode::HardLight => BlendMode::HardLight,
        CompositeMode::SoftLight => BlendMode::SoftLight,
        CompositeMode::Difference => BlendMode::Difference,
        CompositeMode::Exclusion => BlendMode::Exclusion,
        CompositeMode::Multiply => BlendMode::Multiply,
        CompositeMode::Hue => BlendMode::Hue,
        CompositeMode::Saturation => BlendMode::Saturation,
        CompositeMode::Color => BlendMode::Color,
        CompositeMode::Luminosity => BlendMode::Luminosity,
    }
}

/// Normalized COLRv1 color stops with their original `[start, end]` parameter
/// span before remapping to `[0, 1]`.
struct NormalizedStops {
    start: f32,
    end: f32,
    stops: Vec<(f32, Color)>,
}

/// Normalizes a COLRv1 color stop list (stable sort, compute `[start, end]`
/// span, remap stops to `[0, 1]`).
fn normalize_stops(mut stops: Vec<ColorStop>, mode: SpreadMode) -> Option<NormalizedStops> {
    if stops.is_empty() {
        return None;
    }
    stops.sort_by(|a, b| a.stop_offset.total_cmp(&b.stop_offset));

    let first = stops.first()?.stop_offset;
    let last = stops.last()?.stop_offset;
    let range = last - first;

    if range.abs() <= f32::EPSILON {
        if stops.len() == 1 {
            return Some(NormalizedStops {
                start: first,
                end: last,
                stops: vec![(0.0, to_skia_color(stops[0].color))],
            });
        }
        if mode != SpreadMode::Pad {
            return None;
        }
        // Multiple stops at one offset with Pad: preserve the first and last
        // colors as a hard step at `first` by extending the end to `first + 1`.
        let first_color = to_skia_color(stops.first()?.color);
        let last_color = to_skia_color(stops.last()?.color);
        return Some(NormalizedStops {
            start: first,
            end: first + 1.0,
            stops: vec![(0.0, first_color), (0.0, last_color), (1.0, last_color)],
        });
    }

    let inv_range = 1.0 / range;
    let out = stops
        .into_iter()
        .map(|s| {
            let pos = ((s.stop_offset - first) * inv_range).clamp(0.0, 1.0);
            (pos, to_skia_color(s.color))
        })
        .collect();
    Some(NormalizedStops {
        start: first,
        end: last,
        stops: out,
    })
}

fn to_gradient_stops(stops: &[(f32, Color)]) -> Vec<GradientStop> {
    stops
        .iter()
        .map(|&(pos, color)| GradientStop::new(pos, color))
        .collect()
}

/// Builds a COLRv1 3-point linear gradient shader.
///
/// Projects `p1 - p0` orthogonally onto the normal of `p2 - p0` to obtain the
/// effective end point `p3`, then scales `[p0, p3]` by the normalized stop
/// range `[t0, t1]`.
fn build_linear_shader(
    p0: Point,
    p1: Point,
    p2: Point,
    stops: Vec<ColorStop>,
    mode: SpreadMode,
    ts: SkTransform,
) -> Option<Shader<'static>> {
    let NormalizedStops {
        start: t0,
        end: t1,
        stops: norm_stops,
    } = normalize_stops(stops, mode)?;
    if norm_stops.len() == 1 {
        return Some(Shader::SolidColor(norm_stops[0].1));
    }

    // Rotation vector r = p2 - p0; color line normal n = (-r.y, r.x).
    let rx = p2.x - p0.x;
    let ry = p2.y - p0.y;
    let nx = -ry;
    let ny = rx;
    let n_len_sq = nx * nx + ny * ny;
    if n_len_sq <= NEARLY_ZERO * NEARLY_ZERO {
        return None;
    }

    let dx = p1.x - p0.x;
    let dy = p1.y - p0.y;
    let proj = (dx * nx + dy * ny) / n_len_sq;
    let p3x = p0.x + proj * nx;
    let p3y = p0.y + proj * ny;

    let vx = p3x - p0.x;
    let vy = p3y - p0.y;
    let start = Point::from_xy(p0.x + t0 * vx, p0.y + t0 * vy);
    let end = Point::from_xy(p0.x + t1 * vx, p0.y + t1 * vy);

    if (end.x - start.x).hypot(end.y - start.y) <= NEARLY_ZERO {
        return (mode == SpreadMode::Pad)
            .then(|| norm_stops.last().map(|&(_, c)| Shader::SolidColor(c)))
            .flatten();
    }

    LinearGradient::new(start, end, to_gradient_stops(&norm_stops), mode, ts)
}

/// Builds a COLRv1 2-point conical radial gradient shader.
fn build_radial_shader(
    c0: Point,
    r0: f32,
    c1: Point,
    r1: f32,
    stops: Vec<ColorStop>,
    mode: SpreadMode,
    ts: SkTransform,
) -> Option<Shader<'static>> {
    let NormalizedStops {
        start: t0,
        end: t1,
        stops: norm_stops,
    } = normalize_stops(stops, mode)?;
    if norm_stops.len() == 1 {
        return Some(Shader::SolidColor(norm_stops[0].1));
    }

    let dx = c1.x - c0.x;
    let dy = c1.y - c0.y;
    let dr = r1 - r0;

    let start = Point::from_xy(c0.x + t0 * dx, c0.y + t0 * dy);
    let end = Point::from_xy(c0.x + t1 * dx, c0.y + t1 * dy);
    let start_r = (r0 + t0 * dr).max(0.0);
    let end_r = (r0 + t1 * dr).max(0.0);

    if (end.x - start.x).hypot(end.y - start.y) <= NEARLY_ZERO
        && (end_r - start_r).abs() <= NEARLY_ZERO
    {
        return (mode == SpreadMode::Pad)
            .then(|| norm_stops.last().map(|&(_, c)| Shader::SolidColor(c)))
            .flatten();
    }

    RadialGradient::new(
        start,
        start_r,
        end,
        end_r,
        to_gradient_stops(&norm_stops),
        mode,
        ts,
    )
}

/// Builds a COLRv1 sweep gradient shader.
///
/// OpenType 1.9.1 shifts raw `F2DOT14` angles by `+1.0` half-turns:
/// `degrees = raw * 180.0 + 180.0`, measured counter-clockwise from `+X` in
/// font Y-up space. Because `ts` already maps font Y-up to pixmap Y-down,
/// `tiny-skia`'s `XYToUnitAngle` in local font space already progresses
/// counter-clockwise from `+X`.
fn build_sweep_shader(
    center: Point,
    start_raw: f32,
    end_raw: f32,
    stops: Vec<ColorStop>,
    mode: SpreadMode,
    ts: SkTransform,
) -> Option<Shader<'static>> {
    let NormalizedStops {
        start: t0,
        end: t1,
        stops: mut norm_stops,
    } = normalize_stops(stops, mode)?;
    if norm_stops.len() == 1 {
        return Some(Shader::SolidColor(norm_stops[0].1));
    }

    let start_deg = start_raw * 180.0 + 180.0;
    let end_deg = end_raw * 180.0 + 180.0;
    let sector = end_deg - start_deg;

    let mut start = start_deg + sector * t0;
    let mut end = start_deg + sector * t1;

    if start > end {
        std::mem::swap(&mut start, &mut end);
        norm_stops.reverse();
        for (pos, _) in &mut norm_stops {
            *pos = (1.0 - *pos).clamp(0.0, 1.0);
        }
    }

    let span = end - start;
    if span <= NEARLY_ZERO {
        if mode != SpreadMode::Pad {
            return None;
        }
        let first_color = norm_stops.first()?.1;
        let last_color = norm_stops.last()?.1;
        let rot_ts = ts.pre_concat(SkTransform::from_rotate_at(start, center.x, center.y));
        return SweepGradient::new(
            center,
            0.0,
            360.0,
            vec![
                GradientStop::new(0.0, first_color),
                GradientStop::new(0.0, last_color),
                GradientStop::new(1.0, last_color),
            ],
            SpreadMode::Pad,
            rot_ts,
        );
    }

    // Full 360° sweep: rotate by `start` so the sweep spans `[0, 360]` with
    // `scale = 1.0, bias = 0.0`.
    if (span - 360.0).abs() <= NEARLY_ZERO {
        let rot_ts = ts.pre_concat(SkTransform::from_rotate_at(start, center.x, center.y));
        return SweepGradient::new(
            center,
            0.0,
            360.0,
            to_gradient_stops(&norm_stops),
            mode,
            rot_ts,
        );
    }

    // Sub-360° Pad sweep: fold `span / 360.0` into stop positions over
    // `[0, 360]` after rotating by `start`. This places the 0/360 seam
    // exactly at `start` and avoids `tiny-skia` 0.12's `bias == 0.0` skip bug.
    if span < 360.0 && mode == SpreadMode::Pad {
        let frac = (span / 360.0).clamp(0.0, 1.0);
        for (pos, _) in &mut norm_stops {
            *pos = (*pos * frac).clamp(0.0, 1.0);
        }
        let rot_ts = ts.pre_concat(SkTransform::from_rotate_at(start, center.x, center.y));
        return SweepGradient::new(
            center,
            0.0,
            360.0,
            to_gradient_stops(&norm_stops),
            SpreadMode::Pad,
            rot_ts,
        );
    }

    // General Repeat/Reflect or `span > 360°`: shift the local start angle by
    // a tiny positive epsilon so `tiny-skia`'s `bias != 0.0` guard triggers
    // `ApplyConcentricScaleBias`.
    let rot_ts = ts.pre_concat(SkTransform::from_rotate_at(
        start - SWEEP_NONZERO_BIAS_DEG,
        center.x,
        center.y,
    ));
    SweepGradient::new(
        center,
        SWEEP_NONZERO_BIAS_DEG,
        SWEEP_NONZERO_BIAS_DEG + span,
        to_gradient_stops(&norm_stops),
        mode,
        rot_ts,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const NOTO_COLOR_EMOJI_WOFF2: &[u8] =
        include_bytes!("../../tests/fixtures/fonts/noto-color-emoji-subset.woff2");

    fn decode_noto_colrv1() -> Vec<u8> {
        wuff::decompress_woff2(NOTO_COLOR_EMOJI_WOFF2).expect("Noto Color Emoji WOFF2 must decode")
    }

    /// B.0 Validation Gate: proves `ttf-parser` 0.25 + `tiny-skia` 0.12
    /// traverses and rasterizes real Google Fonts Noto Color Emoji COLRv1
    /// glyphs cleanly with multi-color gradients and composites.
    #[test]
    fn b0_gate_noto_color_emoji_colrv1_rasterizes_all_glyphs() {
        let sfnt = decode_noto_colrv1();
        let face = Face::parse(&sfnt, 0).expect("decoded SFNT must parse");
        let colr = face.tables().colr.expect("must have COLR table");
        assert!(
            !colr.is_simple(),
            "fixture must be COLRv1 (pure v1 paint graphs)"
        );

        // Audit which COLRv1 features appear across all glyphs in the slice.
        struct FeatureAudit {
            solid: usize,
            linear: usize,
            radial: usize,
            sweep: usize,
            composites: usize,
            clip_boxes: usize,
        }
        impl<'a> ColrPainter<'a> for FeatureAudit {
            fn outline_glyph(&mut self, _: GlyphId) {}
            fn paint(&mut self, paint: ColrPaint<'a>) {
                match paint {
                    ColrPaint::Solid(_) => self.solid += 1,
                    ColrPaint::LinearGradient(_) => self.linear += 1,
                    ColrPaint::RadialGradient(_) => self.radial += 1,
                    ColrPaint::SweepGradient(_) => self.sweep += 1,
                }
            }
            fn push_clip(&mut self) {}
            fn push_clip_box(&mut self, _: ClipBox) {
                self.clip_boxes += 1;
            }
            fn pop_clip(&mut self) {}
            fn push_layer(&mut self, mode: CompositeMode) {
                if mode != CompositeMode::SourceOver {
                    self.composites += 1;
                }
            }
            fn pop_layer(&mut self) {}
            fn push_transform(&mut self, _: TtfTransform) {}
            fn pop_transform(&mut self) {}
        }

        let mut audit = FeatureAudit {
            solid: 0,
            linear: 0,
            radial: 0,
            sweep: 0,
            composites: 0,
            clip_boxes: 0,
        };
        let mut color_glyphs = 0usize;
        let mut rasterized = 0usize;

        for raw_gid in 0..face.number_of_glyphs() {
            let gid = GlyphId(raw_gid);
            if !face.is_color_glyph(gid) {
                continue;
            }
            color_glyphs += 1;
            let _ = face.paint_color_glyph(gid, 0, RgbaColor::new(0, 0, 0, 255), &mut audit);
            if let Some(glyph) =
                rasterize_colr_glyph(&sfnt, 0, raw_gid, 48.0, false, [0, 0, 0, 255])
            {
                assert!(glyph.width > 0 && glyph.height > 0);
                assert_eq!(glyph.data.len(), (glyph.width * glyph.height * 4) as usize);
                rasterized += 1;
            }
        }

        assert!(
            color_glyphs >= 100,
            "expected >= 100 COLRv1 glyphs in Noto slice, found {color_glyphs}"
        );
        assert_eq!(
            rasterized, color_glyphs,
            "every COLRv1 glyph in Noto slice must rasterize cleanly ({rasterized}/{color_glyphs})"
        );
        assert!(audit.solid > 0, "expected Solid paints");
        assert!(audit.linear > 0, "expected LinearGradient paints");
        assert!(audit.radial > 0, "expected RadialGradient paints");
        assert!(audit.clip_boxes > 0, "expected ClipBox entries");

        // Verify iconic emoji codepoints produce rich multi-color bitmaps
        // (gradients produce dozens of distinct quantized RGB buckets).
        for (ch, name) in [
            ('\u{1F600}', "grinning face"),
            ('\u{1F525}', "fire"),
            ('\u{2764}', "red heart"),
            ('\u{1F389}', "party popper"),
            ('\u{2B50}', "star"),
        ] {
            let gid = face
                .glyph_index(ch)
                .unwrap_or_else(|| panic!("fixture must contain {name} ({ch})"));
            let glyph = rasterize_colr_glyph(&sfnt, 0, gid.0, 64.0, false, [0, 0, 0, 255])
                .unwrap_or_else(|| panic!("{name} must rasterize"));

            let mut opaque_colors: HashSet<[u8; 3]> = HashSet::new();
            let mut opaque_count = 0usize;
            for px in glyph.data.as_chunks::<4>().0 {
                if px[3] > 200 {
                    opaque_count += 1;
                    // Quantize to 16-level buckets to count genuinely distinct colors/gradient steps.
                    opaque_colors.insert([px[0] >> 4, px[1] >> 4, px[2] >> 4]);
                }
            }
            assert!(
                opaque_count > 500,
                "{name}: expected substantial coverage at 64px, got {opaque_count} opaque px"
            );
            assert!(
                opaque_colors.len() >= 6,
                "{name}: expected rich multi-color/gradient output (>= 6 quantized colors), got {}",
                opaque_colors.len()
            );
        }
    }

    #[test]
    fn sweep_gradient_renders_distinct_angular_quadrants_and_handles_zero_start() {
        let stops = vec![
            ColorStop {
                stop_offset: 0.0,
                color: RgbaColor::new(255, 0, 0, 255), // red at start
            },
            ColorStop {
                stop_offset: 0.5,
                color: RgbaColor::new(0, 255, 0, 255), // green at midpoint
            },
            ColorStop {
                stop_offset: 1.0,
                color: RgbaColor::new(0, 0, 255, 255), // blue at end
            },
        ];

        // Sub-360° Pad sweep starting at 0° (raw = -1.0 -> 0°, raw = 0.0 -> 180°):
        // tests our workaround for tiny-skia's `bias == 0.0` bug.
        let mut pixmap = Pixmap::new(64, 64).expect("pixmap");
        let ts = SkTransform::from_row(1.0, 0.0, 0.0, -1.0, 32.0, 32.0);
        let shader = build_sweep_shader(
            Point::from_xy(0.0, 0.0),
            -1.0, // 0° (+X)
            0.0,  // 180° (-X, via +Y at 90°)
            stops.clone(),
            SpreadMode::Pad,
            ts,
        )
        .expect("sweep shader");
        let paint = SkPaint {
            shader,
            anti_alias: false,
            ..SkPaint::default()
        };
        pixmap.fill_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0).expect("rect"),
            &paint,
            SkTransform::identity(),
            None,
        );

        // In font Y-up space, +Y is pixmap top (y = 8, x = 32) -> angle 90° -> green!
        let top = pixmap.pixel(32, 8).expect("top");
        assert!(
            top.green() > 200 && top.red() < 60 && top.blue() < 60,
            "90° (top) should be green, got {top:?}"
        );
        // -Y is pixmap bottom (y = 56, x = 32) -> angle 270° -> clamped to end (blue)!
        let bottom = pixmap.pixel(32, 56).expect("bottom");
        assert!(
            bottom.blue() > 200 && bottom.red() < 60 && bottom.green() < 60,
            "270° (bottom, past 180° end) should pad to blue, got {bottom:?}"
        );
        // Slightly above +X (x = 56, y = 30) -> near 0° -> red!
        let right = pixmap.pixel(56, 30).expect("right");
        assert!(
            right.red() > 200 && right.green() < 80 && right.blue() < 60,
            "near 0° (+X) should be red, got {right:?}"
        );

        // Reversed angles (start > end) must swap and reverse stops cleanly.
        let rev_shader = build_sweep_shader(
            Point::from_xy(0.0, 0.0),
            0.0,  // 180°
            -1.0, // 0°
            stops,
            SpreadMode::Repeat,
            ts,
        );
        assert!(rev_shader.is_some(), "reversed Repeat sweep must build");
    }

    #[test]
    fn composite_layer_blending_executes_source_in_and_multiply() {
        // Exercise `SkiaColrPainter`'s layer stack directly with SourceIn:
        // backdrop = opaque red full square, source = opaque blue smaller square.
        // SourceIn keeps source (blue) only inside backdrop, transparent outside.
        let sfnt = decode_noto_colrv1();
        let face = Face::parse(&sfnt, 0).expect("face");
        let pixmap = Pixmap::new(32, 32).expect("pixmap");
        let mut painter = SkiaColrPainter::new(&face, pixmap, SkTransform::identity());

        painter.push_layer(CompositeMode::SourceOver);
        // Backdrop: red rect [4..28, 4..28]
        painter.push_clip_box(ClipBox {
            x_min: 4.0,
            y_min: 4.0,
            x_max: 28.0,
            y_max: 28.0,
        });
        painter.paint(ColrPaint::Solid(RgbaColor::new(255, 0, 0, 255)));
        painter.pop_clip();

        // Source: blue rect [12..30, 12..30] composited with SourceIn
        painter.push_layer(CompositeMode::SourceIn);
        painter.push_clip_box(ClipBox {
            x_min: 12.0,
            y_min: 12.0,
            x_max: 30.0,
            y_max: 30.0,
        });
        painter.paint(ColrPaint::Solid(RgbaColor::new(0, 0, 255, 255)));
        painter.pop_clip();

        painter.pop_layer(); // SourceIn onto backdrop
        painter.pop_layer(); // SourceOver onto root

        let out = painter.finish().expect("finish");
        // Inside intersection [12..28, 12..28]: blue!
        let inside = out.pixel(20, 20).expect("inside");
        assert!(inside.blue() > 240 && inside.red() == 0 && inside.alpha() > 240);
        // Inside backdrop only (6, 6): cleared by SourceIn (alpha == 0)!
        let backdrop_only = out.pixel(6, 6).expect("backdrop_only");
        assert_eq!(backdrop_only.alpha(), 0);
        // Inside source only (29, 29): cleared by SourceIn (alpha == 0)!
        let source_only = out.pixel(29, 29).expect("source_only");
        assert_eq!(source_only.alpha(), 0);
    }

    #[test]
    fn rasterize_colr_glyph_rejects_invalid_inputs_and_handles_fake_italic() {
        let sfnt = decode_noto_colrv1();
        let face = Face::parse(&sfnt, 0).expect("face");
        let gid = face.glyph_index('\u{1F600}').expect("grinning face").0;

        // Invalid px_per_em values return None.
        assert!(rasterize_colr_glyph(&sfnt, 0, gid, 0.0, false, [0, 0, 0, 255]).is_none());
        assert!(rasterize_colr_glyph(&sfnt, 0, gid, -16.0, false, [0, 0, 0, 255]).is_none());
        assert!(rasterize_colr_glyph(&sfnt, 0, gid, f32::NAN, false, [0, 0, 0, 255]).is_none());
        assert!(
            rasterize_colr_glyph(&sfnt, 0, gid, f32::INFINITY, false, [0, 0, 0, 255]).is_none()
        );

        // Corrupt font bytes, invalid face index, and non-COLR .notdef (gid 0) return None.
        assert!(rasterize_colr_glyph(&[0, 1, 2, 3], 0, gid, 32.0, false, [0, 0, 0, 255]).is_none());
        assert!(rasterize_colr_glyph(&sfnt, 99, gid, 32.0, false, [0, 0, 0, 255]).is_none());
        assert!(rasterize_colr_glyph(&sfnt, 0, 0, 32.0, false, [0, 0, 0, 255]).is_none());

        // Oversized pixel size exceeding ColorGlyphAtlas::DEFAULT_MAX_SIZE returns None.
        let huge = (ColorGlyphAtlas::DEFAULT_MAX_SIZE as f32) * 2.0;
        assert!(rasterize_colr_glyph(&sfnt, 0, gid, huge, false, [0, 0, 0, 255]).is_none());

        // Determinism and fake_italic widening.
        let upright_a =
            rasterize_colr_glyph(&sfnt, 0, gid, 48.0, false, [0, 0, 0, 255]).expect("upright");
        let upright_b =
            rasterize_colr_glyph(&sfnt, 0, gid, 48.0, false, [0, 0, 0, 255]).expect("upright b");
        assert_eq!(upright_a.width, upright_b.width);
        assert_eq!(upright_a.height, upright_b.height);
        assert_eq!(upright_a.left, upright_b.left);
        assert_eq!(upright_a.top, upright_b.top);
        assert_eq!(upright_a.data, upright_b.data);

        let italic =
            rasterize_colr_glyph(&sfnt, 0, gid, 48.0, true, [0, 0, 0, 255]).expect("fake italic");
        assert!(
            italic.width > upright_a.width,
            "fake italic slant should widen bounding box ({} vs {})",
            italic.width,
            upright_a.width
        );
    }

    #[test]
    fn normalize_stops_handles_empty_unsorted_single_and_coincident_stops() {
        let stop = |offset: f32, r: u8, g: u8, b: u8| ColorStop {
            stop_offset: offset,
            color: RgbaColor::new(r, g, b, 255),
        };

        assert!(normalize_stops(Vec::new(), SpreadMode::Pad).is_none());

        // Single stop normalizes to position 0.0 with start == end.
        let single = normalize_stops(vec![stop(0.4, 10, 20, 30)], SpreadMode::Repeat).expect("one");
        assert_eq!(single.start, 0.4);
        assert_eq!(single.end, 0.4);
        assert_eq!(single.stops.len(), 1);
        assert_eq!(single.stops[0].0, 0.0);

        // Unsorted stops with negative and >1 offsets sort and remap linearly to [0, 1].
        let norm = normalize_stops(
            vec![
                stop(1.5, 0, 0, 255),
                stop(-0.5, 255, 0, 0),
                stop(0.5, 0, 255, 0),
            ],
            SpreadMode::Pad,
        )
        .expect("sorted");
        assert!((norm.start - (-0.5)).abs() < 1e-6);
        assert!((norm.end - 1.5).abs() < 1e-6);
        assert_eq!(norm.stops.len(), 3);
        assert!((norm.stops[0].0 - 0.0).abs() < 1e-6);
        assert!((norm.stops[1].0 - 0.5).abs() < 1e-6);
        assert!((norm.stops[2].0 - 1.0).abs() < 1e-6);

        // Coincident multi-stop: Pad builds 3-stop hard step; Repeat/Reflect return None.
        let dup = vec![stop(0.5, 255, 0, 0), stop(0.5, 0, 0, 255)];
        let pad_step = normalize_stops(dup.clone(), SpreadMode::Pad).expect("pad step");
        assert_eq!(pad_step.start, 0.5);
        assert_eq!(pad_step.end, 1.5);
        assert_eq!(pad_step.stops.len(), 3);
        assert_eq!(pad_step.stops[0].0, 0.0);
        assert_eq!(pad_step.stops[1].0, 0.0);
        assert_eq!(pad_step.stops[2].0, 1.0);

        assert!(normalize_stops(dup.clone(), SpreadMode::Repeat).is_none());
        assert!(normalize_stops(dup, SpreadMode::Reflect).is_none());
    }

    #[test]
    fn build_linear_and_radial_and_sweep_shaders_handle_projection_and_degenerates() {
        let red = RgbaColor::new(255, 0, 0, 255);
        let blue = RgbaColor::new(0, 0, 255, 255);
        let two_stops = vec![
            ColorStop {
                stop_offset: 0.0,
                color: red,
            },
            ColorStop {
                stop_offset: 1.0,
                color: blue,
            },
        ];
        let one_stop = vec![ColorStop {
            stop_offset: 0.25,
            color: red,
        }];

        // Linear: single-stop collapses to SolidColor.
        assert!(matches!(
            build_linear_shader(
                Point::from_xy(0.0, 0.0),
                Point::from_xy(10.0, 0.0),
                Point::from_xy(0.0, 10.0),
                one_stop.clone(),
                SpreadMode::Pad,
                SkTransform::identity(),
            ),
            Some(Shader::SolidColor(_))
        ));

        // Linear: degenerate p2 == p0 returns None.
        assert!(
            build_linear_shader(
                Point::from_xy(5.0, 5.0),
                Point::from_xy(20.0, 5.0),
                Point::from_xy(5.0, 5.0),
                two_stops.clone(),
                SpreadMode::Pad,
                SkTransform::identity(),
            )
            .is_none()
        );

        // Linear: p1 collinear with p2 - p0 has zero orthogonal projection -> SolidColor on Pad, None on Repeat.
        assert!(matches!(
            build_linear_shader(
                Point::from_xy(0.0, 0.0),
                Point::from_xy(0.0, 20.0),
                Point::from_xy(0.0, 10.0),
                two_stops.clone(),
                SpreadMode::Pad,
                SkTransform::identity(),
            ),
            Some(Shader::SolidColor(_))
        ));
        assert!(
            build_linear_shader(
                Point::from_xy(0.0, 0.0),
                Point::from_xy(0.0, 20.0),
                Point::from_xy(0.0, 10.0),
                two_stops.clone(),
                SpreadMode::Repeat,
                SkTransform::identity(),
            )
            .is_none()
        );

        // Linear: 3-point projection from x=0 to x=32 with p2=(0,-10) -> normal is (+10, 0), red at left, blue at right.
        let mut lin_pm = Pixmap::new(32, 8).expect("lin pixmap");
        let lin_shader = build_linear_shader(
            Point::from_xy(0.0, 0.0),
            Point::from_xy(32.0, 15.0), // oblique y should project out along X normal
            Point::from_xy(0.0, -10.0),
            two_stops.clone(),
            SpreadMode::Pad,
            SkTransform::identity(),
        )
        .expect("linear shader");
        let paint = SkPaint {
            shader: lin_shader,
            anti_alias: false,
            ..SkPaint::default()
        };
        lin_pm.fill_rect(
            Rect::from_xywh(0.0, 0.0, 32.0, 8.0).expect("rect"),
            &paint,
            SkTransform::identity(),
            None,
        );
        let left_px = lin_pm.pixel(1, 4).expect("left");
        let right_px = lin_pm.pixel(30, 4).expect("right");
        assert!(left_px.red() > 200 && left_px.blue() < 50);
        assert!(right_px.blue() > 200 && right_px.red() < 50);

        // Radial: single-stop -> SolidColor; identical circles -> SolidColor on Pad, None on Repeat.
        assert!(matches!(
            build_radial_shader(
                Point::from_xy(0.0, 0.0),
                0.0,
                Point::from_xy(0.0, 0.0),
                10.0,
                one_stop.clone(),
                SpreadMode::Pad,
                SkTransform::identity(),
            ),
            Some(Shader::SolidColor(_))
        ));
        assert!(matches!(
            build_radial_shader(
                Point::from_xy(10.0, 10.0),
                5.0,
                Point::from_xy(10.0, 10.0),
                5.0,
                two_stops.clone(),
                SpreadMode::Pad,
                SkTransform::identity(),
            ),
            Some(Shader::SolidColor(_))
        ));
        assert!(
            build_radial_shader(
                Point::from_xy(10.0, 10.0),
                5.0,
                Point::from_xy(10.0, 10.0),
                5.0,
                two_stops.clone(),
                SpreadMode::Repeat,
                SkTransform::identity(),
            )
            .is_none()
        );

        // Radial: center is red, outer rim is blue.
        let mut rad_pm = Pixmap::new(32, 32).expect("rad pixmap");
        let rad_shader = build_radial_shader(
            Point::from_xy(16.0, 16.0),
            0.0,
            Point::from_xy(16.0, 16.0),
            14.0,
            two_stops.clone(),
            SpreadMode::Pad,
            SkTransform::identity(),
        )
        .expect("radial shader");
        let rad_paint = SkPaint {
            shader: rad_shader,
            anti_alias: false,
            ..SkPaint::default()
        };
        rad_pm.fill_rect(
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0).expect("rect"),
            &rad_paint,
            SkTransform::identity(),
            None,
        );
        let center_px = rad_pm.pixel(16, 16).expect("center");
        let edge_px = rad_pm.pixel(30, 16).expect("edge");
        assert!(center_px.red() > 220 && center_px.blue() < 40);
        assert!(edge_px.blue() > 220 && edge_px.red() < 40);

        // Sweep: single-stop -> SolidColor; zero-span Pad builds, zero-span Repeat returns None;
        // full 360 deg and >360 deg Reflect both build cleanly.
        assert!(matches!(
            build_sweep_shader(
                Point::from_xy(0.0, 0.0),
                -1.0,
                1.0,
                one_stop,
                SpreadMode::Pad,
                SkTransform::identity(),
            ),
            Some(Shader::SolidColor(_))
        ));
        assert!(
            build_sweep_shader(
                Point::from_xy(0.0, 0.0),
                0.0,
                0.0,
                two_stops.clone(),
                SpreadMode::Pad,
                SkTransform::identity(),
            )
            .is_some()
        );
        assert!(
            build_sweep_shader(
                Point::from_xy(0.0, 0.0),
                0.0,
                0.0,
                two_stops.clone(),
                SpreadMode::Repeat,
                SkTransform::identity(),
            )
            .is_none()
        );
        assert!(
            build_sweep_shader(
                Point::from_xy(0.0, 0.0),
                -1.0,
                1.0, // exact 360 deg
                two_stops.clone(),
                SpreadMode::Pad,
                SkTransform::identity(),
            )
            .is_some()
        );
        assert!(
            build_sweep_shader(
                Point::from_xy(0.0, 0.0),
                -1.0,
                1.5, // 450 deg (> 360 deg)
                two_stops,
                SpreadMode::Reflect,
                SkTransform::identity(),
            )
            .is_some()
        );
    }

    #[test]
    fn bounds_painter_nested_clips_and_enum_mappings() {
        // transform_rect_bounds: degenerate inputs return None, transform scales/translates corners.
        assert!(transform_rect_bounds(5.0, 0.0, 5.0, 10.0, SkTransform::identity()).is_none());
        assert!(
            transform_rect_bounds(f32::NAN, 0.0, 10.0, 10.0, SkTransform::identity()).is_none()
        );
        let scaled = transform_rect_bounds(
            10.0,
            20.0,
            30.0,
            40.0,
            SkTransform::from_row(2.0, 0.0, 0.0, 3.0, 5.0, -10.0),
        )
        .expect("scaled bounds");
        assert_eq!(scaled, (25.0, 50.0, 65.0, 110.0));

        // BoundsColrPainter unions transformed clip boxes and refuses to pop root transform.
        let sfnt = decode_noto_colrv1();
        let face = Face::parse(&sfnt, 0).expect("face");
        let mut bp = BoundsColrPainter::new(&face, SkTransform::identity());
        bp.push_clip_box(ClipBox {
            x_min: 0.0,
            y_min: 0.0,
            x_max: 10.0,
            y_max: 10.0,
        });
        bp.push_transform(TtfTransform::new(1.0, 0.0, 0.0, 1.0, 50.0, 20.0));
        bp.push_clip_box(ClipBox {
            x_min: 0.0,
            y_min: 0.0,
            x_max: 10.0,
            y_max: 10.0,
        });
        bp.pop_transform();
        bp.pop_transform(); // extra pop must be a safe no-op
        assert_eq!(bp.bounds, Some((0.0, 0.0, 60.0, 30.0)));

        // SkiaColrPainter nested clip boxes intersect masks, and finish() drains unpopped layers.
        let pixmap = Pixmap::new(32, 32).expect("pixmap");
        let mut painter = SkiaColrPainter::new(&face, pixmap, SkTransform::identity());
        painter.pop_layer(); // extra pop at root depth must be a safe no-op
        painter.push_layer(CompositeMode::SourceOver);
        painter.push_clip_box(ClipBox {
            x_min: 4.0,
            y_min: 4.0,
            x_max: 24.0,
            y_max: 24.0,
        });
        painter.push_clip_box(ClipBox {
            x_min: 12.0,
            y_min: 12.0,
            x_max: 28.0,
            y_max: 28.0,
        });
        painter.paint(ColrPaint::Solid(RgbaColor::new(0, 255, 0, 255)));
        painter.pop_clip();
        painter.pop_clip();
        // Deliberately omit pop_layer() to test finish()'s auto-drain.
        let out = painter.finish().expect("finish");
        assert!(out.pixel(16, 16).expect("inside both").green() > 240);
        assert_eq!(out.pixel(8, 8).expect("outer only").alpha(), 0);
        assert_eq!(out.pixel(26, 26).expect("inner only").alpha(), 0);

        // Spread mode & composite blend mode mappings.
        assert_eq!(to_spread_mode(GradientExtend::Pad), SpreadMode::Pad);
        assert_eq!(to_spread_mode(GradientExtend::Repeat), SpreadMode::Repeat);
        assert_eq!(to_spread_mode(GradientExtend::Reflect), SpreadMode::Reflect);

        let all_modes = [
            (CompositeMode::Clear, BlendMode::Clear),
            (CompositeMode::Source, BlendMode::Source),
            (CompositeMode::Destination, BlendMode::Destination),
            (CompositeMode::SourceOver, BlendMode::SourceOver),
            (CompositeMode::DestinationOver, BlendMode::DestinationOver),
            (CompositeMode::SourceIn, BlendMode::SourceIn),
            (CompositeMode::DestinationIn, BlendMode::DestinationIn),
            (CompositeMode::SourceOut, BlendMode::SourceOut),
            (CompositeMode::DestinationOut, BlendMode::DestinationOut),
            (CompositeMode::SourceAtop, BlendMode::SourceAtop),
            (CompositeMode::DestinationAtop, BlendMode::DestinationAtop),
            (CompositeMode::Xor, BlendMode::Xor),
            (CompositeMode::Plus, BlendMode::Plus),
            (CompositeMode::Screen, BlendMode::Screen),
            (CompositeMode::Overlay, BlendMode::Overlay),
            (CompositeMode::Darken, BlendMode::Darken),
            (CompositeMode::Lighten, BlendMode::Lighten),
            (CompositeMode::ColorDodge, BlendMode::ColorDodge),
            (CompositeMode::ColorBurn, BlendMode::ColorBurn),
            (CompositeMode::HardLight, BlendMode::HardLight),
            (CompositeMode::SoftLight, BlendMode::SoftLight),
            (CompositeMode::Difference, BlendMode::Difference),
            (CompositeMode::Exclusion, BlendMode::Exclusion),
            (CompositeMode::Multiply, BlendMode::Multiply),
            (CompositeMode::Hue, BlendMode::Hue),
            (CompositeMode::Saturation, BlendMode::Saturation),
            (CompositeMode::Color, BlendMode::Color),
            (CompositeMode::Luminosity, BlendMode::Luminosity),
        ];
        for (src, dst) in all_modes {
            assert_eq!(to_blend_mode(src), dst);
        }
    }
}
