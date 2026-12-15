//! OpenType COLRv1 color-glyph rasterizer built on `skrifa` + `tiny-skia`.
//!
//! `swash` handles monochrome outlines, CBDT/sbix bitmap strikes, and COLRv0
//! layered glyphs, but has no COLRv1 support — and Google Fonts serves Noto
//! Color Emoji as pure COLRv1 (`baseGlyphRecords = 0`). This module fills that
//! gap by driving `skrifa::color::ColorPainter` over `tiny_skia::Pixmap` and
//! returning premultiplied sRGB RGBA bitmaps for upload into
//! [`ColorGlyphAtlas`](super::ColorGlyphAtlas).

use skrifa::color::{
    Brush, Color as CpalColor, ColorGlyph, ColorPainter, ColorStop, CompositeMode, Extend,
    Transform as ColrTransform,
};
use skrifa::instance::{LocationRef, Size};
use skrifa::metrics::{BoundingBox, GlyphMetrics};
use skrifa::outline::{DrawSettings, OutlineGlyphCollection, OutlinePen};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, GlyphId, MetadataProvider};
use tiny_skia::{
    BlendMode, Color, FillRule, GradientStop, LinearGradient, Mask, Paint as SkPaint, Path,
    PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode,
    SweepGradient, Transform as SkTransform,
};

use super::ColorGlyphAtlas;

/// Synthetic italic horizontal slant (matches `swash`'s ~14° faux-italic).
const FAKE_ITALIC_SKEW: f32 = 0.25;

/// Degenerate-geometry epsilon matching Skia's `SK_ScalarNearlyZero`.
const NEARLY_ZERO: f32 = 1.0 / 4096.0;

/// Small non-zero start-angle / span nudge (degrees) used to bypass a
/// `tiny-skia` 0.12 sweep-gradient bug where `scale != 1.0 && bias != 0.0`
/// skips `ApplyConcentricScaleBias` whenever `start_angle == 0.0` or
/// `end_angle - start_angle == 360.0`.
const SWEEP_NONZERO_BIAS_DEG: f32 = 1e-3;

/// OpenType COLR sentinel palette index selecting the caller's foreground color.
const FOREGROUND_PALETTE_INDEX: u16 = 0xFFFF;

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

/// Returns whether `glyph_id` in the SFNT face has a COLR (v0 or v1) definition.
#[cfg(any(feature = "text-sdf", test))]
pub(crate) fn is_color_glyph(font_data: &[u8], face_index: u32, glyph_id: u16) -> bool {
    FontRef::from_index(font_data, face_index)
        .ok()
        .is_some_and(|font| {
            font.color_glyphs()
                .get(GlyphId::new(u32::from(glyph_id)))
                .is_some()
        })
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

    let font = FontRef::from_index(font_data, face_index).ok()?;
    let gid = GlyphId::new(u32::from(glyph_id));
    let color_glyph = font.color_glyphs().get(gid)?;

    let upem = f32::from(font.head().ok()?.units_per_em());
    if upem <= 0.0 {
        return None;
    }
    let scale = px_per_em / upem;

    let base_font_ts = if fake_italic {
        SkTransform::from_row(1.0, 0.0, FAKE_ITALIC_SKEW, 1.0, 0.0, 0.0)
    } else {
        SkTransform::identity()
    };

    // Determine glyph bounds in transformed font space (Y-up).
    let glyph_metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
    let (x_min, y_min, x_max, y_max) =
        compute_glyph_bounds(&color_glyph, &glyph_metrics, gid, base_font_ts)?;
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

    let outlines = font.outline_glyphs();
    let palettes = font.color_palettes();
    let palette = palettes.get(0);
    let palette_colors = palette.as_ref().map_or(&[][..], |p| p.colors());

    let pixmap = Pixmap::new(width, height)?;
    let mut painter = SkiaColrPainter::new(
        &outlines,
        palette_colors,
        foreground,
        pixmap,
        font_to_pixmap,
    );
    color_glyph
        .paint(LocationRef::default(), &mut painter)
        .ok()?;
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
    color_glyph: &ColorGlyph<'_>,
    glyph_metrics: &GlyphMetrics<'_>,
    gid: GlyphId,
    base_ts: SkTransform,
) -> Option<(f32, f32, f32, f32)> {
    if let Some(clip) = color_glyph.bounding_box(LocationRef::default(), Size::unscaled()) {
        return transform_rect_bounds(clip.x_min, clip.y_min, clip.x_max, clip.y_max, base_ts);
    }

    let mut bounds_painter = BoundsColrPainter::new(glyph_metrics, base_ts);
    let _ = color_glyph.paint(LocationRef::default(), &mut bounds_painter);
    if let Some(bounds) = bounds_painter.bounds {
        return Some(bounds);
    }

    let bb = glyph_metrics.bounds(gid)?;
    transform_rect_bounds(bb.x_min, bb.y_min, bb.x_max, bb.y_max, base_ts)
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

/// Fast bounds-only painter used when a COLR glyph has no `ClipBox` entry.
struct BoundsColrPainter<'a> {
    glyph_metrics: &'a GlyphMetrics<'a>,
    transforms: Vec<SkTransform>,
    bounds: Option<(f32, f32, f32, f32)>,
}

impl<'a> BoundsColrPainter<'a> {
    fn new(glyph_metrics: &'a GlyphMetrics<'a>, base_ts: SkTransform) -> Self {
        Self {
            glyph_metrics,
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

    fn expand_glyph(&mut self, glyph_id: GlyphId) {
        if let Some(bb) = self.glyph_metrics.bounds(glyph_id)
            && let Some(rect) = transform_rect_bounds(
                bb.x_min,
                bb.y_min,
                bb.x_max,
                bb.y_max,
                self.current_transform(),
            )
        {
            self.expand(rect);
        }
    }
}

impl ColorPainter for BoundsColrPainter<'_> {
    fn push_transform(&mut self, transform: ColrTransform) {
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

    fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
        self.expand_glyph(glyph_id);
    }

    fn push_clip_box(&mut self, clip_box: BoundingBox) {
        if let Some(rect) = transform_rect_bounds(
            clip_box.x_min,
            clip_box.y_min,
            clip_box.x_max,
            clip_box.y_max,
            self.current_transform(),
        ) {
            self.expand(rect);
        }
    }

    fn pop_clip(&mut self) {}
    fn fill(&mut self, _brush: Brush<'_>) {}

    fn fill_glyph(
        &mut self,
        glyph_id: GlyphId,
        _brush_transform: Option<ColrTransform>,
        _brush: Brush<'_>,
    ) {
        self.expand_glyph(glyph_id);
    }

    fn push_layer(&mut self, _composite_mode: CompositeMode) {}
    fn pop_layer(&mut self) {}
}

/// Bridges `skrifa::outline::OutlinePen` to `tiny_skia::PathBuilder`.
struct SkiaOutlinePen(PathBuilder);

impl SkiaOutlinePen {
    fn new() -> Self {
        Self(PathBuilder::new())
    }

    fn finish(self) -> Option<Path> {
        self.0.finish()
    }
}

impl OutlinePen for SkiaOutlinePen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.quad_to(cx0, cy0, x, y);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }

    fn close(&mut self) {
        self.0.close();
    }
}

struct LayerEntry {
    pixmap: Pixmap,
    mode: BlendMode,
}

/// `skrifa::color::ColorPainter` implementation rendering into a `tiny_skia::Pixmap`.
struct SkiaColrPainter<'a> {
    outlines: &'a OutlineGlyphCollection<'a>,
    palette: &'a [CpalColor],
    foreground: [u8; 4],
    width: u32,
    height: u32,
    /// Active render-target stack. Bottom entry is the root glyph pixmap.
    layers: Vec<LayerEntry>,
    /// Cumulative font-to-pixmap transform stack.
    transforms: Vec<SkTransform>,
    /// Cumulative alpha clip mask stack. Each entry already intersects its
    /// parent mask, so drawing only needs to reference `clips.last()`.
    clips: Vec<Mask>,
}

impl<'a> SkiaColrPainter<'a> {
    fn new(
        outlines: &'a OutlineGlyphCollection<'a>,
        palette: &'a [CpalColor],
        foreground: [u8; 4],
        root: Pixmap,
        font_to_pixmap: SkTransform,
    ) -> Self {
        let width = root.width();
        let height = root.height();
        Self {
            outlines,
            palette,
            foreground,
            width,
            height,
            layers: vec![LayerEntry {
                pixmap: root,
                mode: BlendMode::SourceOver,
            }],
            transforms: vec![font_to_pixmap],
            clips: Vec::new(),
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

    fn outline_path(&self, glyph_id: GlyphId) -> Option<Path> {
        let outline = self.outlines.get(glyph_id)?;
        let mut pen = SkiaOutlinePen::new();
        let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
        outline.draw(settings, &mut pen).ok()?;
        pen.finish()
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

    fn resolve_color(&self, palette_index: u16, alpha: f32) -> Color {
        if !alpha.is_finite() {
            return Color::TRANSPARENT;
        }
        let alpha_scale = alpha.clamp(0.0, 1.0);
        let (r, g, b, a) = if palette_index == FOREGROUND_PALETTE_INDEX {
            (
                self.foreground[0],
                self.foreground[1],
                self.foreground[2],
                self.foreground[3],
            )
        } else if let Some(c) = self.palette.get(usize::from(palette_index)) {
            (c.red, c.green, c.blue, c.alpha)
        } else {
            return Color::TRANSPARENT;
        };
        Color::from_rgba(
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
            (f32::from(a) / 255.0) * alpha_scale,
        )
        .unwrap_or(Color::TRANSPARENT)
    }

    fn resolve_stops(&self, stops: &[ColorStop]) -> Vec<(f32, Color)> {
        stops
            .iter()
            .map(|s| {
                (
                    s.offset.clamp(0.0, 1.0),
                    self.resolve_color(s.palette_index, s.alpha),
                )
            })
            .collect()
    }

    fn build_shader(&self, brush: Brush<'_>, ts: SkTransform) -> Option<Shader<'static>> {
        match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => Some(Shader::SolidColor(self.resolve_color(palette_index, alpha))),
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => build_linear_shader(
                Point::from_xy(p0.x, p0.y),
                Point::from_xy(p1.x, p1.y),
                self.resolve_stops(color_stops),
                to_spread_mode(extend),
                ts,
            ),
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => build_radial_shader(
                Point::from_xy(c0.x, c0.y),
                r0,
                Point::from_xy(c1.x, c1.y),
                r1,
                self.resolve_stops(color_stops),
                to_spread_mode(extend),
                ts,
            ),
            Brush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => build_sweep_shader(
                Point::from_xy(c0.x, c0.y),
                start_angle,
                end_angle,
                self.resolve_stops(color_stops),
                to_spread_mode(extend),
                ts,
            ),
        }
    }
}

impl ColorPainter for SkiaColrPainter<'_> {
    fn push_transform(&mut self, transform: ColrTransform) {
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

    fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
        let path = self.outline_path(glyph_id);
        self.push_clip_path(path.as_ref());
    }

    fn push_clip_box(&mut self, clip_box: BoundingBox) {
        let path = Rect::from_ltrb(
            clip_box.x_min,
            clip_box.y_min,
            clip_box.x_max,
            clip_box.y_max,
        )
        .map(PathBuilder::from_rect);
        self.push_clip_path(path.as_ref());
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let current_ts = self.current_transform();
        let Some(shader) = self.build_shader(brush, current_ts) else {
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

    fn fill_glyph(
        &mut self,
        glyph_id: GlyphId,
        brush_transform: Option<ColrTransform>,
        brush: Brush<'_>,
    ) {
        let Some(path) = self.outline_path(glyph_id) else {
            return;
        };
        let current_ts = self.current_transform();
        // `fill_path` post-concats `current_ts` onto the shader's transform, so
        // passing only `brush_transform` here yields `current_ts * brush_ts`.
        let brush_ts = brush_transform.map_or_else(SkTransform::identity, to_skia_transform);
        let Some(shader) = self.build_shader(brush, brush_ts) else {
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
    }

    fn push_layer(&mut self, composite_mode: CompositeMode) {
        if let Some(pixmap) = Pixmap::new(self.width, self.height) {
            self.layers.push(LayerEntry {
                pixmap,
                mode: to_blend_mode(composite_mode),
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
}

#[inline]
fn to_skia_transform(t: ColrTransform) -> SkTransform {
    SkTransform::from_row(t.xx, t.yx, t.xy, t.yy, t.dx, t.dy)
}

#[inline]
fn to_spread_mode(extend: Extend) -> SpreadMode {
    match extend {
        Extend::Pad | Extend::Unknown => SpreadMode::Pad,
        Extend::Repeat => SpreadMode::Repeat,
        Extend::Reflect => SpreadMode::Reflect,
    }
}

#[inline]
fn to_blend_mode(mode: CompositeMode) -> BlendMode {
    match mode {
        CompositeMode::Clear => BlendMode::Clear,
        CompositeMode::Src => BlendMode::Source,
        CompositeMode::Dest => BlendMode::Destination,
        CompositeMode::SrcOver | CompositeMode::Unknown => BlendMode::SourceOver,
        CompositeMode::DestOver => BlendMode::DestinationOver,
        CompositeMode::SrcIn => BlendMode::SourceIn,
        CompositeMode::DestIn => BlendMode::DestinationIn,
        CompositeMode::SrcOut => BlendMode::SourceOut,
        CompositeMode::DestOut => BlendMode::DestinationOut,
        CompositeMode::SrcAtop => BlendMode::SourceAtop,
        CompositeMode::DestAtop => BlendMode::DestinationAtop,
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
        CompositeMode::HslHue => BlendMode::Hue,
        CompositeMode::HslSaturation => BlendMode::Saturation,
        CompositeMode::HslColor => BlendMode::Color,
        CompositeMode::HslLuminosity => BlendMode::Luminosity,
    }
}

fn to_gradient_stops(stops: &[(f32, Color)]) -> Vec<GradientStop> {
    stops
        .iter()
        .map(|&(pos, color)| GradientStop::new(pos, color))
        .collect()
}

/// Evaluates a sorted `[0, 1]` stop list at `t`. When stops coincide at `t`,
/// `take_right` selects the right-hand color (for left-truncation) or the
/// left-hand color (for right-truncation).
fn sample_color_stops(stops: &[(f32, Color)], t: f32, take_right: bool) -> Color {
    let Some(&first) = stops.first() else {
        return Color::TRANSPARENT;
    };
    let Some(&last) = stops.last() else {
        return Color::TRANSPARENT;
    };
    if t <= first.0 {
        return if take_right {
            stops
                .iter()
                .rev()
                .find(|&&(pos, _)| pos <= t)
                .map_or(first.1, |&(_, c)| c)
        } else {
            first.1
        };
    }
    if t >= last.0 {
        return if take_right {
            last.1
        } else {
            stops
                .iter()
                .find(|&&(pos, _)| pos >= t)
                .map_or(last.1, |&(_, c)| c)
        };
    }
    for pair in stops.windows(2) {
        let (p0, c0) = pair[0];
        let (p1, c1) = pair[1];
        if (t - p0).abs() <= f32::EPSILON && !take_right {
            return c0;
        }
        if t < p1 || (!take_right && (t - p1).abs() <= f32::EPSILON) {
            let span = p1 - p0;
            if span <= f32::EPSILON {
                return if take_right { c1 } else { c0 };
            }
            let f = ((t - p0) / span).clamp(0.0, 1.0);
            return Color::from_rgba(
                c0.red() + (c1.red() - c0.red()) * f,
                c0.green() + (c1.green() - c0.green()) * f,
                c0.blue() + (c1.blue() - c0.blue()) * f,
                c0.alpha() + (c1.alpha() - c0.alpha()) * f,
            )
            .unwrap_or(c0);
        }
    }
    last.1
}

/// Builds a linear gradient shader from `skrifa`'s already-projected `[p0, p1]`
/// and `[0, 1]`-normalized stops.
fn build_linear_shader(
    p0: Point,
    p1: Point,
    stops: Vec<(f32, Color)>,
    mode: SpreadMode,
    ts: SkTransform,
) -> Option<Shader<'static>> {
    if stops.is_empty() {
        return None;
    }
    if stops.len() == 1 {
        return Some(Shader::SolidColor(stops[0].1));
    }

    if (p1.x - p0.x).hypot(p1.y - p0.y) <= NEARLY_ZERO {
        return (mode == SpreadMode::Pad)
            .then(|| stops.last().map(|&(_, c)| Shader::SolidColor(c)))
            .flatten();
    }

    LinearGradient::new(p0, p1, to_gradient_stops(&stops), mode, ts)
}

/// Builds a 2-point conical radial gradient shader from `skrifa`'s
/// `[0, 1]`-normalized stops, truncating negative radii at `r = 0` per the
/// COLRv1 specification.
fn build_radial_shader(
    mut c0: Point,
    mut r0: f32,
    mut c1: Point,
    mut r1: f32,
    mut stops: Vec<(f32, Color)>,
    mode: SpreadMode,
    ts: SkTransform,
) -> Option<Shader<'static>> {
    if stops.is_empty() || !r0.is_finite() || !r1.is_finite() {
        return None;
    }
    if stops.len() == 1 {
        return Some(Shader::SolidColor(stops[0].1));
    }

    if r0 < 0.0 && r1 < 0.0 {
        return None;
    }
    if r0 < 0.0 {
        let t_zero = -r0 / (r1 - r0);
        if t_zero >= 1.0 - NEARLY_ZERO {
            return (mode == SpreadMode::Pad)
                .then(|| stops.last().map(|&(_, c)| Shader::SolidColor(c)))
                .flatten();
        }
        c0 = Point::from_xy(c0.x + t_zero * (c1.x - c0.x), c0.y + t_zero * (c1.y - c0.y));
        r0 = 0.0;
        let c_zero = sample_color_stops(&stops, t_zero, true);
        let inv = 1.0 / (1.0 - t_zero);
        let mut truncated = Vec::with_capacity(stops.len() + 1);
        truncated.push((0.0, c_zero));
        for (pos, color) in stops {
            if pos > t_zero {
                truncated.push((((pos - t_zero) * inv).clamp(0.0, 1.0), color));
            }
        }
        stops = truncated;
    } else if r1 < 0.0 {
        let t_zero = r0 / (r0 - r1);
        if t_zero <= NEARLY_ZERO {
            return (mode == SpreadMode::Pad)
                .then(|| stops.first().map(|&(_, c)| Shader::SolidColor(c)))
                .flatten();
        }
        c1 = Point::from_xy(c0.x + t_zero * (c1.x - c0.x), c0.y + t_zero * (c1.y - c0.y));
        r1 = 0.0;
        let c_zero = sample_color_stops(&stops, t_zero, false);
        let inv = 1.0 / t_zero;
        let mut truncated = Vec::with_capacity(stops.len() + 1);
        for (pos, color) in stops {
            if pos < t_zero {
                truncated.push(((pos * inv).clamp(0.0, 1.0), color));
            }
        }
        truncated.push((1.0, c_zero));
        stops = truncated;
    }

    if stops.len() == 1 {
        return Some(Shader::SolidColor(stops[0].1));
    }

    if let Some(shader) = RadialGradient::new(c0, r0, c1, r1, to_gradient_stops(&stops), mode, ts) {
        return Some(shader);
    }

    // `tiny-skia` returns `None` for zero-radius identical circles; in Pad mode
    // every point lies past the outer stop, so fill with the final color.
    if mode == SpreadMode::Pad
        && (c1.x - c0.x).hypot(c1.y - c0.y) <= NEARLY_ZERO
        && (r1 - r0).abs() <= NEARLY_ZERO
    {
        return stops.last().map(|&(_, c)| Shader::SolidColor(c));
    }
    None
}

/// Builds a COLRv1 sweep gradient shader from `skrifa`'s `[0, 1]`-normalized
/// stops and clockwise-in-font-space degrees.
///
/// `skrifa` converts OpenType's counter-clockwise font-space angles to
/// clockwise (`360° - angle`) and sorts `start_angle <= end_angle`. Because
/// `tiny-skia`'s `XYToUnitAngle` progresses counter-clockwise in local font
/// space (Y-up), we reflect Y across `center.y` before evaluating the sweep.
fn build_sweep_shader(
    center: Point,
    mut start: f32,
    mut end: f32,
    mut stops: Vec<(f32, Color)>,
    mode: SpreadMode,
    ts: SkTransform,
) -> Option<Shader<'static>> {
    if stops.is_empty() || !start.is_finite() || !end.is_finite() {
        return None;
    }
    if stops.len() == 1 {
        return Some(Shader::SolidColor(stops[0].1));
    }

    if start > end {
        std::mem::swap(&mut start, &mut end);
        stops.reverse();
        for (pos, _) in &mut stops {
            *pos = (1.0 - *pos).clamp(0.0, 1.0);
        }
    }

    // Mirror Y around `center.y` so `XYToUnitAngle` matches `skrifa`'s
    // clockwise degree convention in font Y-up coordinates.
    let sweep_ts = ts.pre_concat(SkTransform::from_row(
        1.0,
        0.0,
        0.0,
        -1.0,
        0.0,
        2.0 * center.y,
    ));

    let span = end - start;
    if span <= NEARLY_ZERO {
        if mode != SpreadMode::Pad {
            return None;
        }
        let first_color = stops.first()?.1;
        let last_color = stops.last()?.1;
        if first_color == last_color || start <= 0.0 {
            return Some(Shader::SolidColor(last_color));
        }
        if start >= 360.0 {
            return Some(Shader::SolidColor(first_color));
        }
        let pos = (start / 360.0).clamp(0.0, 1.0);
        return SweepGradient::new(
            center,
            0.0,
            360.0,
            vec![
                GradientStop::new(0.0, first_color),
                GradientStop::new(pos, first_color),
                GradientStop::new(pos, last_color),
                GradientStop::new(1.0, last_color),
            ],
            SpreadMode::Pad,
            sweep_ts,
        );
    }

    // `tiny-skia` 0.12 skips `ApplyConcentricScaleBias` whenever `scale == 1.0`
    // (`span == 360°`) OR `bias == 0.0` (`start == 0°`).
    if (span - 360.0).abs() <= NEARLY_ZERO {
        if start.abs() <= NEARLY_ZERO {
            return SweepGradient::new(
                center,
                0.0,
                360.0,
                to_gradient_stops(&stops),
                mode,
                sweep_ts,
            );
        }
        if mode == SpreadMode::Repeat {
            let rot_ts =
                sweep_ts.pre_concat(SkTransform::from_rotate_at(start, center.x, center.y));
            return SweepGradient::new(
                center,
                0.0,
                360.0,
                to_gradient_stops(&stops),
                SpreadMode::Repeat,
                rot_ts,
            );
        }
        if mode == SpreadMode::Pad {
            if start <= -360.0 {
                return stops.last().map(|&(_, c)| Shader::SolidColor(c));
            }
            if start >= 360.0 {
                return stops.first().map(|&(_, c)| Shader::SolidColor(c));
            }
        }
        // Preserve the 0°/360° branch cut while making `scale != 1.0`.
        return SweepGradient::new(
            center,
            start,
            start + 360.0 + SWEEP_NONZERO_BIAS_DEG,
            to_gradient_stops(&stops),
            mode,
            sweep_ts,
        );
    }

    if start.abs() <= NEARLY_ZERO {
        if span < 360.0 && mode == SpreadMode::Pad {
            let frac = (span / 360.0).clamp(0.0, 1.0);
            for (pos, _) in &mut stops {
                *pos = (*pos * frac).clamp(0.0, 1.0);
            }
            return SweepGradient::new(
                center,
                0.0,
                360.0,
                to_gradient_stops(&stops),
                SpreadMode::Pad,
                sweep_ts,
            );
        }
        let rot_ts = sweep_ts.pre_concat(SkTransform::from_rotate_at(
            -SWEEP_NONZERO_BIAS_DEG,
            center.x,
            center.y,
        ));
        return SweepGradient::new(
            center,
            SWEEP_NONZERO_BIAS_DEG,
            SWEEP_NONZERO_BIAS_DEG + span,
            to_gradient_stops(&stops),
            mode,
            rot_ts,
        );
    }

    SweepGradient::new(
        center,
        start,
        end,
        to_gradient_stops(&stops),
        mode,
        sweep_ts,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use skrifa::color::ColorGlyphFormat;
    use std::collections::HashSet;

    const NOTO_COLOR_EMOJI_WOFF2: &[u8] =
        include_bytes!("../../tests/fixtures/fonts/noto-color-emoji-subset.woff2");

    fn decode_noto_colrv1() -> Vec<u8> {
        wuff::decompress_woff2(NOTO_COLOR_EMOJI_WOFF2).expect("Noto Color Emoji WOFF2 must decode")
    }

    /// B.0 Validation Gate: proves `skrifa` 0.44 + `tiny-skia` 0.12
    /// traverses and rasterizes real Google Fonts Noto Color Emoji COLRv1
    /// glyphs cleanly with multi-color gradients and composites.
    #[test]
    fn b0_gate_noto_color_emoji_colrv1_rasterizes_all_glyphs() {
        let sfnt = decode_noto_colrv1();
        let font = FontRef::from_index(&sfnt, 0).expect("decoded SFNT must parse");
        let color_glyphs = font.color_glyphs();
        let num_glyphs = font.maxp().expect("fixture must have maxp").num_glyphs();

        struct FeatureAudit {
            solid: usize,
            linear: usize,
            radial: usize,
            sweep: usize,
            composites: usize,
            clip_boxes: usize,
        }
        impl ColorPainter for FeatureAudit {
            fn push_transform(&mut self, _: ColrTransform) {}
            fn pop_transform(&mut self) {}
            fn push_clip_glyph(&mut self, _: GlyphId) {}
            fn push_clip_box(&mut self, _: BoundingBox) {
                self.clip_boxes += 1;
            }
            fn pop_clip(&mut self) {}
            fn fill(&mut self, brush: Brush<'_>) {
                match brush {
                    Brush::Solid { .. } => self.solid += 1,
                    Brush::LinearGradient { .. } => self.linear += 1,
                    Brush::RadialGradient { .. } => self.radial += 1,
                    Brush::SweepGradient { .. } => self.sweep += 1,
                }
            }
            fn push_layer(&mut self, mode: CompositeMode) {
                if mode != CompositeMode::SrcOver {
                    self.composites += 1;
                }
            }
            fn pop_layer(&mut self) {}
        }

        let mut audit = FeatureAudit {
            solid: 0,
            linear: 0,
            radial: 0,
            sweep: 0,
            composites: 0,
            clip_boxes: 0,
        };
        let mut colr_count = 0usize;
        let mut rasterized = 0usize;

        for raw_gid in 0..num_glyphs {
            let gid = GlyphId::new(u32::from(raw_gid));
            let Some(color_glyph) = color_glyphs.get(gid) else {
                assert!(!is_color_glyph(&sfnt, 0, raw_gid));
                continue;
            };
            assert!(is_color_glyph(&sfnt, 0, raw_gid));
            assert!(
                matches!(color_glyph.format(), ColorGlyphFormat::ColrV1),
                "fixture must be COLRv1 (pure v1 paint graphs)"
            );
            colr_count += 1;
            let _ = color_glyph.paint(LocationRef::default(), &mut audit);
            if let Some(glyph) =
                rasterize_colr_glyph(&sfnt, 0, raw_gid, 48.0, false, [0, 0, 0, 255])
            {
                assert!(glyph.width > 0 && glyph.height > 0);
                assert_eq!(glyph.data.len(), (glyph.width * glyph.height * 4) as usize);
                rasterized += 1;
            }
        }

        assert!(
            colr_count >= 100,
            "expected >= 100 COLRv1 glyphs in Noto slice, found {colr_count}"
        );
        assert_eq!(
            rasterized, colr_count,
            "every COLRv1 glyph in Noto slice must rasterize cleanly ({rasterized}/{colr_count})"
        );
        assert!(audit.solid > 0, "expected Solid paints");
        assert!(audit.linear > 0, "expected LinearGradient paints");
        assert!(audit.radial > 0, "expected RadialGradient paints");
        assert!(audit.clip_boxes > 0, "expected ClipBox entries");

        for (ch, name) in [
            ('\u{1F600}', "grinning face"),
            ('\u{1F525}', "fire"),
            ('\u{2764}', "red heart"),
            ('\u{1F389}', "party popper"),
            ('\u{2B50}', "star"),
        ] {
            let gid = font
                .charmap()
                .map(ch)
                .unwrap_or_else(|| panic!("fixture must contain {name} ({ch})"));
            let raw_gid = u16::try_from(gid.to_u32()).expect("gid fits in u16");
            let glyph = rasterize_colr_glyph(&sfnt, 0, raw_gid, 64.0, false, [0, 0, 0, 255])
                .unwrap_or_else(|| panic!("{name} must rasterize"));

            let mut opaque_colors: HashSet<[u8; 3]> = HashSet::new();
            let mut opaque_count = 0usize;
            for px in glyph.data.as_chunks::<4>().0 {
                if px[3] > 200 {
                    opaque_count += 1;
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
        // OpenType COLRv1 [0°, 180°] CCW with [0: red, 0.5: green, 1: blue] is
        // passed by `skrifa` as clockwise [180°, 360°] with reversed stops
        // [0: blue, 0.5: green, 1: red].
        let cw_stops_0_180 = vec![
            (0.0, Color::from_rgba8(0, 0, 255, 255)),
            (0.5, Color::from_rgba8(0, 255, 0, 255)),
            (1.0, Color::from_rgba8(255, 0, 0, 255)),
        ];

        let mut pixmap = Pixmap::new(64, 64).expect("pixmap");
        let ts = SkTransform::from_row(1.0, 0.0, 0.0, -1.0, 32.0, 32.0);
        let shader = build_sweep_shader(
            Point::from_xy(0.0, 0.0),
            180.0,
            360.0,
            cw_stops_0_180.clone(),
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

        // Font +Y (pixmap top, 90° CCW = 270° CW) -> green.
        let top = pixmap.pixel(32, 8).expect("top");
        assert!(
            top.green() > 200 && top.red() < 60 && top.blue() < 60,
            "90° CCW (top) should be green, got {top:?}"
        );
        // Font -Y (pixmap bottom, 270° CCW = 90° CW < 180°) -> pads to blue.
        let bottom = pixmap.pixel(32, 56).expect("bottom");
        assert!(
            bottom.blue() > 200 && bottom.red() < 60 && bottom.green() < 60,
            "270° CCW (bottom) should pad to blue, got {bottom:?}"
        );
        // Slightly above +X (near 0° CCW = 360° CW) -> red.
        let right = pixmap.pixel(56, 30).expect("right");
        assert!(
            right.red() > 200 && right.green() < 80 && right.blue() < 60,
            "near 0° CCW (+X) should be red, got {right:?}"
        );

        // Zero-start clockwise [0°, 180°] Pad (OpenType [180°, 360°] CCW):
        // tests our workaround for tiny-skia's `bias == 0.0` bug.
        let mut pm_zero = Pixmap::new(64, 64).expect("pixmap");
        let zero_shader = build_sweep_shader(
            Point::from_xy(0.0, 0.0),
            0.0,
            180.0,
            cw_stops_0_180.clone(),
            SpreadMode::Pad,
            ts,
        )
        .expect("zero-start sweep");
        pm_zero.fill_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0).expect("rect"),
            &SkPaint {
                shader: zero_shader,
                anti_alias: false,
                ..SkPaint::default()
            },
            SkTransform::identity(),
            None,
        );
        // Bottom (90° CW) -> midpoint green; top (270° CW > 180°) -> pads to red.
        let zero_bottom = pm_zero.pixel(32, 56).expect("zero bottom");
        assert!(
            zero_bottom.green() > 200 && zero_bottom.red() < 60 && zero_bottom.blue() < 60,
            "90° CW (bottom) should be green, got {zero_bottom:?}"
        );
        let zero_top = pm_zero.pixel(32, 8).expect("zero top");
        assert!(
            zero_top.red() > 200 && zero_top.green() < 60 && zero_top.blue() < 60,
            "270° CW (top) should pad to red, got {zero_top:?}"
        );

        // Reversed angles (start > end) must swap and reverse stops cleanly.
        let rev_shader = build_sweep_shader(
            Point::from_xy(0.0, 0.0),
            180.0,
            0.0,
            cw_stops_0_180,
            SpreadMode::Repeat,
            ts,
        );
        assert!(rev_shader.is_some(), "reversed Repeat sweep must build");
    }

    #[test]
    fn composite_layer_blending_executes_source_in_and_foreground_palette() {
        let sfnt = decode_noto_colrv1();
        let font = FontRef::from_index(&sfnt, 0).expect("font");
        let outlines = font.outline_glyphs();
        let palette = [
            CpalColor {
                red: 255,
                green: 0,
                blue: 0,
                alpha: 255,
            },
            CpalColor {
                red: 0,
                green: 0,
                blue: 255,
                alpha: 255,
            },
        ];
        let pixmap = Pixmap::new(32, 32).expect("pixmap");
        let mut painter = SkiaColrPainter::new(
            &outlines,
            &palette,
            [0, 255, 0, 255],
            pixmap,
            SkTransform::identity(),
        );

        // Foreground sentinel 0xFFFF resolves to caller foreground with alpha scaling.
        let fg = painter.resolve_color(FOREGROUND_PALETTE_INDEX, 0.5);
        assert!(fg.green() > 0.99 && (fg.alpha() - 0.5).abs() < 0.01);
        assert_eq!(painter.resolve_color(999, 1.0), Color::TRANSPARENT);

        painter.push_layer(CompositeMode::SrcOver);
        // Backdrop: red rect [4..28, 4..28]
        painter.push_clip_box(BoundingBox {
            x_min: 4.0,
            y_min: 4.0,
            x_max: 28.0,
            y_max: 28.0,
        });
        painter.fill(Brush::Solid {
            palette_index: 0,
            alpha: 1.0,
        });
        painter.pop_clip();

        // Source: blue rect [12..30, 12..30] composited with SrcIn
        painter.push_layer(CompositeMode::SrcIn);
        painter.push_clip_box(BoundingBox {
            x_min: 12.0,
            y_min: 12.0,
            x_max: 30.0,
            y_max: 30.0,
        });
        painter.fill(Brush::Solid {
            palette_index: 1,
            alpha: 1.0,
        });
        painter.pop_clip();

        painter.pop_layer();
        painter.pop_layer();

        let out = painter.finish().expect("finish");
        let inside = out.pixel(20, 20).expect("inside");
        assert!(inside.blue() > 240 && inside.red() == 0 && inside.alpha() > 240);
        let backdrop_only = out.pixel(6, 6).expect("backdrop_only");
        assert_eq!(backdrop_only.alpha(), 0);
        let source_only = out.pixel(29, 29).expect("source_only");
        assert_eq!(source_only.alpha(), 0);
    }

    #[test]
    fn rasterize_colr_glyph_rejects_invalid_inputs_and_handles_fake_italic() {
        let sfnt = decode_noto_colrv1();
        let font = FontRef::from_index(&sfnt, 0).expect("font");
        let gid = u16::try_from(font.charmap().map('\u{1F600}').expect("grinning").to_u32())
            .expect("u16 gid");

        assert!(rasterize_colr_glyph(&sfnt, 0, gid, 0.0, false, [0, 0, 0, 255]).is_none());
        assert!(rasterize_colr_glyph(&sfnt, 0, gid, -16.0, false, [0, 0, 0, 255]).is_none());
        assert!(rasterize_colr_glyph(&sfnt, 0, gid, f32::NAN, false, [0, 0, 0, 255]).is_none());
        assert!(
            rasterize_colr_glyph(&sfnt, 0, gid, f32::INFINITY, false, [0, 0, 0, 255]).is_none()
        );

        assert!(rasterize_colr_glyph(&[0, 1, 2, 3], 0, gid, 32.0, false, [0, 0, 0, 255]).is_none());
        assert!(rasterize_colr_glyph(&sfnt, 99, gid, 32.0, false, [0, 0, 0, 255]).is_none());
        assert!(rasterize_colr_glyph(&sfnt, 0, 0, 32.0, false, [0, 0, 0, 255]).is_none());

        let huge = (ColorGlyphAtlas::DEFAULT_MAX_SIZE as f32) * 2.0;
        assert!(rasterize_colr_glyph(&sfnt, 0, gid, huge, false, [0, 0, 0, 255]).is_none());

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
    fn build_linear_radial_and_sweep_shaders_handle_degenerates_and_negative_radii() {
        let red = Color::from_rgba8(255, 0, 0, 255);
        let blue = Color::from_rgba8(0, 0, 255, 255);
        let two_stops = vec![(0.0, red), (1.0, blue)];
        let one_stop = vec![(0.0, red)];

        // Linear: empty -> None, single-stop -> SolidColor, zero-length -> Pad solid / Repeat None.
        assert!(
            build_linear_shader(
                Point::from_xy(0.0, 0.0),
                Point::from_xy(10.0, 0.0),
                Vec::new(),
                SpreadMode::Pad,
                SkTransform::identity(),
            )
            .is_none()
        );
        assert!(matches!(
            build_linear_shader(
                Point::from_xy(0.0, 0.0),
                Point::from_xy(10.0, 0.0),
                one_stop.clone(),
                SpreadMode::Pad,
                SkTransform::identity(),
            ),
            Some(Shader::SolidColor(_))
        ));
        assert!(matches!(
            build_linear_shader(
                Point::from_xy(5.0, 5.0),
                Point::from_xy(5.0, 5.0),
                two_stops.clone(),
                SpreadMode::Pad,
                SkTransform::identity(),
            ),
            Some(Shader::SolidColor(_))
        ));
        assert!(
            build_linear_shader(
                Point::from_xy(5.0, 5.0),
                Point::from_xy(5.0, 5.0),
                two_stops.clone(),
                SpreadMode::Repeat,
                SkTransform::identity(),
            )
            .is_none()
        );

        // Linear: red at left, blue at right.
        let mut lin_pm = Pixmap::new(32, 8).expect("lin pixmap");
        let lin_shader = build_linear_shader(
            Point::from_xy(0.0, 0.0),
            Point::from_xy(32.0, 0.0),
            two_stops.clone(),
            SpreadMode::Pad,
            SkTransform::identity(),
        )
        .expect("linear shader");
        lin_pm.fill_rect(
            Rect::from_xywh(0.0, 0.0, 32.0, 8.0).expect("rect"),
            &SkPaint {
                shader: lin_shader,
                anti_alias: false,
                ..SkPaint::default()
            },
            SkTransform::identity(),
            None,
        );
        let left_px = lin_pm.pixel(1, 4).expect("left");
        let right_px = lin_pm.pixel(30, 4).expect("right");
        assert!(left_px.red() > 200 && left_px.blue() < 50);
        assert!(right_px.blue() > 200 && right_px.red() < 50);

        // Radial: single-stop -> SolidColor; zero-radius identical -> SolidColor on Pad, None on Repeat;
        // positive-radius identical -> Pad hard ring; both radii negative -> None.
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
                0.0,
                Point::from_xy(10.0, 10.0),
                0.0,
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
        assert!(
            build_radial_shader(
                Point::from_xy(10.0, 10.0),
                -5.0,
                Point::from_xy(10.0, 10.0),
                -2.0,
                two_stops.clone(),
                SpreadMode::Pad,
                SkTransform::identity(),
            )
            .is_none()
        );

        // Radial negative-radius truncation: r0 = -10, r1 = +10 -> t_zero = 0.5,
        // so the truncated center at r = 0 starts at midpoint purple (128, 0, 128),
        // and the outer rim at r = 10 ends at blue.
        let mut neg_rad_pm = Pixmap::new(32, 32).expect("neg rad pixmap");
        let neg_rad_shader = build_radial_shader(
            Point::from_xy(16.0, 16.0),
            -10.0,
            Point::from_xy(16.0, 16.0),
            10.0,
            two_stops.clone(),
            SpreadMode::Pad,
            SkTransform::identity(),
        )
        .expect("truncated radial shader");
        neg_rad_pm.fill_rect(
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0).expect("rect"),
            &SkPaint {
                shader: neg_rad_shader,
                anti_alias: false,
                ..SkPaint::default()
            },
            SkTransform::identity(),
            None,
        );
        let center_px = neg_rad_pm.pixel(16, 16).expect("center");
        let edge_px = neg_rad_pm.pixel(30, 16).expect("edge");
        assert!(
            center_px.red() > 90 && center_px.blue() > 90,
            "truncated r0=-10..10 center should be ~purple, got {center_px:?}"
        );
        assert!(edge_px.blue() > 220 && edge_px.red() < 40);

        // Radial negative r1 truncation builds cleanly as well.
        assert!(
            build_radial_shader(
                Point::from_xy(16.0, 16.0),
                10.0,
                Point::from_xy(16.0, 16.0),
                -10.0,
                two_stops.clone(),
                SpreadMode::Pad,
                SkTransform::identity(),
            )
            .is_some()
        );

        // Sweep: single-stop -> SolidColor; zero-span Pad builds, zero-span Repeat returns None;
        // full 360° (0..360 and 90..450) and >360° Reflect all build cleanly.
        assert!(matches!(
            build_sweep_shader(
                Point::from_xy(0.0, 0.0),
                0.0,
                360.0,
                one_stop,
                SpreadMode::Pad,
                SkTransform::identity(),
            ),
            Some(Shader::SolidColor(_))
        ));
        assert!(
            build_sweep_shader(
                Point::from_xy(0.0, 0.0),
                180.0,
                180.0,
                two_stops.clone(),
                SpreadMode::Pad,
                SkTransform::identity(),
            )
            .is_some()
        );
        assert!(
            build_sweep_shader(
                Point::from_xy(0.0, 0.0),
                180.0,
                180.0,
                two_stops.clone(),
                SpreadMode::Repeat,
                SkTransform::identity(),
            )
            .is_none()
        );
        assert!(
            build_sweep_shader(
                Point::from_xy(0.0, 0.0),
                0.0,
                360.0,
                two_stops.clone(),
                SpreadMode::Pad,
                SkTransform::identity(),
            )
            .is_some()
        );
        assert!(
            build_sweep_shader(
                Point::from_xy(0.0, 0.0),
                90.0,
                450.0,
                two_stops.clone(),
                SpreadMode::Pad,
                SkTransform::identity(),
            )
            .is_some()
        );
        assert!(
            build_sweep_shader(
                Point::from_xy(0.0, 0.0),
                90.0,
                450.0,
                two_stops.clone(),
                SpreadMode::Repeat,
                SkTransform::identity(),
            )
            .is_some()
        );
        assert!(
            build_sweep_shader(
                Point::from_xy(0.0, 0.0),
                0.0,
                450.0,
                two_stops,
                SpreadMode::Reflect,
                SkTransform::identity(),
            )
            .is_some()
        );
    }

    #[test]
    fn bounds_painter_nested_clips_and_enum_mappings() {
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

        let sfnt = decode_noto_colrv1();
        let font = FontRef::from_index(&sfnt, 0).expect("font");
        let glyph_metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
        let mut bp = BoundsColrPainter::new(&glyph_metrics, SkTransform::identity());
        bp.push_clip_box(BoundingBox {
            x_min: 0.0,
            y_min: 0.0,
            x_max: 10.0,
            y_max: 10.0,
        });
        bp.push_transform(ColrTransform {
            xx: 1.0,
            yx: 0.0,
            xy: 0.0,
            yy: 1.0,
            dx: 50.0,
            dy: 20.0,
        });
        bp.push_clip_box(BoundingBox {
            x_min: 0.0,
            y_min: 0.0,
            x_max: 10.0,
            y_max: 10.0,
        });
        bp.pop_transform();
        bp.pop_transform(); // extra pop must be a safe no-op
        assert_eq!(bp.bounds, Some((0.0, 0.0, 60.0, 30.0)));

        let outlines = font.outline_glyphs();
        let palette = [CpalColor {
            red: 0,
            green: 255,
            blue: 0,
            alpha: 255,
        }];
        let pixmap = Pixmap::new(32, 32).expect("pixmap");
        let mut painter = SkiaColrPainter::new(
            &outlines,
            &palette,
            [0, 0, 0, 255],
            pixmap,
            SkTransform::identity(),
        );
        painter.pop_layer(); // extra pop at root depth must be a safe no-op
        painter.push_layer(CompositeMode::SrcOver);
        painter.push_clip_box(BoundingBox {
            x_min: 4.0,
            y_min: 4.0,
            x_max: 24.0,
            y_max: 24.0,
        });
        painter.push_clip_box(BoundingBox {
            x_min: 12.0,
            y_min: 12.0,
            x_max: 28.0,
            y_max: 28.0,
        });
        painter.fill(Brush::Solid {
            palette_index: 0,
            alpha: 1.0,
        });
        painter.pop_clip();
        painter.pop_clip();
        // Deliberately omit pop_layer() to test finish()'s auto-drain.
        let out = painter.finish().expect("finish");
        assert!(out.pixel(16, 16).expect("inside both").green() > 240);
        assert_eq!(out.pixel(8, 8).expect("outer only").alpha(), 0);
        assert_eq!(out.pixel(26, 26).expect("inner only").alpha(), 0);

        assert_eq!(to_spread_mode(Extend::Pad), SpreadMode::Pad);
        assert_eq!(to_spread_mode(Extend::Repeat), SpreadMode::Repeat);
        assert_eq!(to_spread_mode(Extend::Reflect), SpreadMode::Reflect);
        assert_eq!(to_spread_mode(Extend::Unknown), SpreadMode::Pad);

        let all_modes = [
            (CompositeMode::Clear, BlendMode::Clear),
            (CompositeMode::Src, BlendMode::Source),
            (CompositeMode::Dest, BlendMode::Destination),
            (CompositeMode::SrcOver, BlendMode::SourceOver),
            (CompositeMode::DestOver, BlendMode::DestinationOver),
            (CompositeMode::SrcIn, BlendMode::SourceIn),
            (CompositeMode::DestIn, BlendMode::DestinationIn),
            (CompositeMode::SrcOut, BlendMode::SourceOut),
            (CompositeMode::DestOut, BlendMode::DestinationOut),
            (CompositeMode::SrcAtop, BlendMode::SourceAtop),
            (CompositeMode::DestAtop, BlendMode::DestinationAtop),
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
            (CompositeMode::HslHue, BlendMode::Hue),
            (CompositeMode::HslSaturation, BlendMode::Saturation),
            (CompositeMode::HslColor, BlendMode::Color),
            (CompositeMode::HslLuminosity, BlendMode::Luminosity),
            (CompositeMode::Unknown, BlendMode::SourceOver),
        ];
        for (src, dst) in all_modes {
            assert_eq!(to_blend_mode(src), dst);
        }
    }

    #[test]
    fn fill_glyph_with_brush_transform_matches_clip_and_fill_path() {
        let sfnt = decode_noto_colrv1();
        let font = FontRef::from_index(&sfnt, 0).expect("font");
        let outlines = font.outline_glyphs();
        let glyph_metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());

        // Find the first glyph with a non-empty outline in the fixture.
        let num_glyphs = font.maxp().expect("maxp").num_glyphs();
        let gid = (1..num_glyphs)
            .map(|id| GlyphId::new(u32::from(id)))
            .find(|&id| {
                glyph_metrics
                    .bounds(id)
                    .is_some_and(|b| b.x_max > b.x_min && b.y_max > b.y_min)
            })
            .expect("fixture must contain an outlined glyph");

        let palette = [
            CpalColor {
                red: 255,
                green: 64,
                blue: 0,
                alpha: 255,
            },
            CpalColor {
                red: 0,
                green: 128,
                blue: 255,
                alpha: 255,
            },
        ];
        let stops = [
            ColorStop {
                offset: 0.0,
                palette_index: 0,
                alpha: 1.0,
            },
            ColorStop {
                offset: 1.0,
                palette_index: 1,
                alpha: 1.0,
            },
        ];
        let brush = Brush::LinearGradient {
            p0: skrifa::raw::types::Point::new(0.0, 0.0),
            p1: skrifa::raw::types::Point::new(500.0, 0.0),
            color_stops: &stops,
            extend: Extend::Pad,
        };
        let brush_ts = ColrTransform {
            xx: 0.0,
            yx: 1.0,
            xy: -1.0,
            yy: 0.0,
            dx: 200.0,
            dy: 100.0,
        };

        let scale = 64.0 / f32::from(font.head().expect("head").units_per_em());
        let font_to_pixmap = SkTransform::from_row(scale, 0.0, 0.0, -scale, 4.0, 56.0);

        // Fast path: `fill_glyph`.
        let mut fast = SkiaColrPainter::new(
            &outlines,
            &palette,
            [0, 0, 0, 255],
            Pixmap::new(72, 72).expect("pixmap"),
            font_to_pixmap,
        );
        fast.fill_glyph(gid, Some(brush_ts), brush.clone());
        let fast_pm = fast.finish().expect("fast finish");

        // Reference path: `push_clip_glyph` + `push_transform` + `fill` + `pop_transform` + `pop_clip`.
        let mut slow = SkiaColrPainter::new(
            &outlines,
            &palette,
            [0, 0, 0, 255],
            Pixmap::new(72, 72).expect("pixmap"),
            font_to_pixmap,
        );
        slow.push_clip_glyph(gid);
        slow.push_transform(brush_ts);
        slow.fill(brush.clone());
        slow.pop_transform();
        slow.pop_clip();
        let slow_pm = slow.finish().expect("slow finish");

        let mut non_empty = 0usize;
        for (a, b) in fast_pm.data().iter().zip(slow_pm.data().iter()) {
            if *a > 0 {
                non_empty += 1;
            }
            assert!(
                a.abs_diff(*b) <= 1,
                "fill_glyph diverged from clip+fill: {a} vs {b}"
            );
        }
        assert!(non_empty > 100, "glyph fill should paint visible pixels");

        // `BoundsColrPainter::fill_glyph` matches `push_clip_glyph`.
        let mut bp_fast = BoundsColrPainter::new(&glyph_metrics, SkTransform::identity());
        bp_fast.fill_glyph(gid, Some(brush_ts), brush);
        let mut bp_clip = BoundsColrPainter::new(&glyph_metrics, SkTransform::identity());
        bp_clip.push_clip_glyph(gid);
        assert!(bp_fast.bounds.is_some());
        assert_eq!(bp_fast.bounds, bp_clip.bounds);
    }
}
