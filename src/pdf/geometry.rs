//! Vector geometry, shape, gradient, border, clip, shadow, and inline image
//! emission for [`crate::pdf`].
//!
//! All coordinates in this module are emitted in Lumina's logical-pixel
//! Y-down space after the page-level transform matrix maps logical pixels onto
//! the PDF page's Y-up point coordinate space.

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::fmt::Write as _;

use crate::api::{
    BlendMode, CapStyle, Color, FillRule, ImageFit, JoinStyle, PathMode, PolygonShape, Quad,
    ResolvedDirection, Shape, StrokePattern, Style, View,
};
use crate::backend::gradients::{GradientDefinition, GradientType};
use crate::layout::ClipRegion;

use super::writer::{
    ExtGStateKey, PageBuilder, PdfGradientStop, PdfRasterImage, PdfShadingSpec, fmt_num,
};

/// Cubic Bézier magic constant for approximating a 90° circular arc: `4/3 * (sqrt(2) - 1)`.
const KAPPA: f32 = 0.552_284_8;

/// Decoded inline images collected directly from a `ViewTree` (no GPU required).
pub(crate) struct InlineImageStore {
    /// Decoded RGBA8 images keyed by their exact `[x, y, w, h]` layout box hash
    /// or view key / index — stored by logical layout bounds and view order.
    by_bounds: HashMap<[u32; 4], (PdfRasterImage, ImageFit, bool)>,
}

impl InlineImageStore {
    pub(crate) fn collect(tree: &crate::layout::ViewTree) -> Self {
        let mut store = Self {
            by_bounds: HashMap::new(),
        };
        store.walk(tree, tree.root());
        store
    }

    fn walk(&mut self, tree: &crate::layout::ViewTree, view: &View) {
        if let Some(bounds) = tree.get_bounds(view.id)
            && let Some(img) = decode_view_image(view, bounds.width, bounds.height)
        {
            let key = quantize_rect(bounds.x, bounds.y, bounds.width, bounds.height);
            let fit = view.style.effects().map_or(ImageFit::Fill, |e| e.image_fit);
            let is_template = view.is_svg_template();
            self.by_bounds.insert(key, (img, fit, is_template));
        }
        for child in view.child_views() {
            self.walk(tree, child);
        }
    }

    pub(crate) fn lookup(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    ) -> Option<&(PdfRasterImage, ImageFit, bool)> {
        self.by_bounds.get(&quantize_rect(x, y, w, h))
    }
}

fn quantize_rect(x: f32, y: f32, w: f32, h: f32) -> [u32; 4] {
    [
        (x * 10.0).round() as i32 as u32,
        (y * 10.0).round() as i32 as u32,
        (w * 10.0).round() as i32 as u32,
        (h * 10.0).round() as i32 as u32,
    ]
}

/// Maximum pixel edge length when rasterizing an inline SVG into a PDF
/// `/Image` XObject (`2048 × 2048 × 4` = 16 MiB uncompressed RGBA ceiling).
#[cfg_attr(not(feature = "svg"), allow(dead_code))]
pub(super) const MAX_PDF_SVG_RASTER_DIM: f32 = 2048.0;

#[cfg_attr(not(feature = "svg"), allow(dead_code))]
pub(super) fn clamp_pdf_svg_raster_dim(logical_extent: f32) -> u32 {
    (logical_extent.max(1.0) * 2.0)
        .round()
        .clamp(1.0, MAX_PDF_SVG_RASTER_DIM) as u32
}

#[allow(unused_variables)]
fn decode_view_image(view: &View, width: f32, height: f32) -> Option<PdfRasterImage> {
    #[cfg(feature = "raster-images")]
    if let Some(ref src) = view.raster_image
        && let Ok(dyn_img) = image::load_from_memory(&src.data)
    {
        let rgba = dyn_img.to_rgba8();
        let (w, h) = rgba.dimensions();
        if w > 0 && h > 0 {
            return Some(PdfRasterImage {
                width: w,
                height: h,
                rgba: rgba.into_raw(),
            });
        }
    }

    #[cfg(feature = "svg")]
    if let Some(ref svg) = view.svg_image {
        let opt = resvg::usvg::Options::default();
        if let Ok(tree) = resvg::usvg::Tree::from_data(&svg.data, &opt) {
            // Render SVGs at crisp 2× print density capped at `MAX_PDF_SVG_RASTER_DIM`.
            let target_w = clamp_pdf_svg_raster_dim(width);
            let target_h = clamp_pdf_svg_raster_dim(height);
            if let Some(mut pixmap) = resvg::tiny_skia::Pixmap::new(target_w, target_h) {
                let size = tree.size();
                if size.width() > 0.0 && size.height() > 0.0 {
                    let sx = target_w as f32 / size.width();
                    let sy = target_h as f32 / size.height();
                    resvg::render(
                        &tree,
                        resvg::tiny_skia::Transform::from_scale(sx, sy),
                        &mut pixmap.as_mut(),
                    );
                    // Un-premultiply tiny-skia's premultiplied RGBA into straight alpha.
                    let mut rgba = pixmap.take();
                    for px in rgba.as_chunks_mut::<4>().0 {
                        let a = px[3];
                        if a > 0 && a < 255 {
                            let inv = 255.0 / f32::from(a);
                            px[0] = (f32::from(px[0]) * inv).round() as u8;
                            px[1] = (f32::from(px[1]) * inv).round() as u8;
                            px[2] = (f32::from(px[2]) * inv).round() as u8;
                        }
                    }
                    return Some(PdfRasterImage {
                        width: target_w,
                        height: target_h,
                        rgba,
                    });
                }
            }
        }
    }

    None
}

/// Appends a coordinate pair `x y` to the PDF content stream.
pub(crate) fn push_xy(buf: &mut String, x: f32, y: f32) {
    fmt_num(buf, x);
    buf.push(' ');
    fmt_num(buf, y);
}

/// Appends a PDF `m` (moveto) operator.
pub(crate) fn op_move_to(buf: &mut String, x: f32, y: f32) {
    push_xy(buf, x, y);
    buf.push_str(" m\n");
}

/// Appends a PDF `l` (lineto) operator.
pub(crate) fn op_line_to(buf: &mut String, x: f32, y: f32) {
    push_xy(buf, x, y);
    buf.push_str(" l\n");
}

/// Appends a PDF `c` (cubic Bézier curveto) operator.
pub(crate) fn op_curve_to(
    buf: &mut String,
    c1x: f32,
    c1y: f32,
    c2x: f32,
    c2y: f32,
    x: f32,
    y: f32,
) {
    push_xy(buf, c1x, c1y);
    buf.push(' ');
    push_xy(buf, c2x, c2y);
    buf.push(' ');
    push_xy(buf, x, y);
    buf.push_str(" c\n");
}

/// Degree-elevates a quadratic Bézier `(p0, p1, p2)` into an exact cubic Bézier.
pub(crate) fn op_quad_to(buf: &mut String, p0x: f32, p0y: f32, cx: f32, cy: f32, x: f32, y: f32) {
    let c1x = p0x + (2.0 / 3.0) * (cx - p0x);
    let c1y = p0y + (2.0 / 3.0) * (cy - p0y);
    let c2x = x + (2.0 / 3.0) * (cx - x);
    let c2y = y + (2.0 / 3.0) * (cy - y);
    op_curve_to(buf, c1x, c1y, c2x, c2y, x, y);
}

/// Sets non-stroking (fill) sRGB color.
pub(crate) fn set_fill_rgb(buf: &mut String, rgb: [f32; 3]) {
    fmt_num(buf, rgb[0].clamp(0.0, 1.0));
    buf.push(' ');
    fmt_num(buf, rgb[1].clamp(0.0, 1.0));
    buf.push(' ');
    fmt_num(buf, rgb[2].clamp(0.0, 1.0));
    buf.push_str(" rg\n");
}

/// Sets stroking sRGB color.
pub(crate) fn set_stroke_rgb(buf: &mut String, rgb: [f32; 3]) {
    fmt_num(buf, rgb[0].clamp(0.0, 1.0));
    buf.push(' ');
    fmt_num(buf, rgb[1].clamp(0.0, 1.0));
    buf.push(' ');
    fmt_num(buf, rgb[2].clamp(0.0, 1.0));
    buf.push_str(" RG\n");
}

/// Emits an `/ExtGState` activation if alpha < 1 or blend mode != Normal.
pub(crate) fn apply_gstate(
    page: &mut PageBuilder,
    fill_alpha: f32,
    stroke_alpha: f32,
    blend: BlendMode,
) {
    if (fill_alpha - 1.0).abs() < 1e-3
        && (stroke_alpha - 1.0).abs() < 1e-3
        && blend == BlendMode::Normal
    {
        return;
    }
    let name = page.register_gstate(ExtGStateKey::new(fill_alpha, stroke_alpha, blend));
    let _ = writeln!(page.content, "/{name} gs");
}

/// Applies CSS corner-radius scaling so adjacent radii never exceed box edges.
fn clamp_corner_radii(w: f32, h: f32, radii: [f32; 4]) -> [f32; 4] {
    let mut r = [
        radii[0].max(0.0),
        radii[1].max(0.0),
        radii[2].max(0.0),
        radii[3].max(0.0),
    ];
    let top = r[0] + r[1];
    let right = r[1] + r[2];
    let bottom = r[2] + r[3];
    let left = r[3] + r[0];
    let mut f = 1.0_f32;
    if top > 0.0 {
        f = f.min(w / top);
    }
    if bottom > 0.0 {
        f = f.min(w / bottom);
    }
    if left > 0.0 {
        f = f.min(h / left);
    }
    if right > 0.0 {
        f = f.min(h / right);
    }
    if f < 1.0 {
        for v in &mut r {
            *v *= f;
        }
    }
    r
}

/// Appends a rounded rectangle path in Y-down logical coordinates.
pub(crate) fn emit_rounded_rect_path(
    buf: &mut String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radii: [f32; 4],
) {
    let [tl, tr, br, bl] = clamp_corner_radii(w, h, radii);
    if tl <= 0.0 && tr <= 0.0 && br <= 0.0 && bl <= 0.0 {
        push_xy(buf, x, y);
        buf.push(' ');
        push_xy(buf, w, h);
        buf.push_str(" re\n");
        return;
    }

    op_move_to(buf, x + tl, y);
    op_line_to(buf, x + w - tr, y);
    if tr > 0.0 {
        let k = tr * KAPPA;
        op_curve_to(buf, x + w - tr + k, y, x + w, y + tr - k, x + w, y + tr);
    }
    op_line_to(buf, x + w, y + h - br);
    if br > 0.0 {
        let k = br * KAPPA;
        op_curve_to(
            buf,
            x + w,
            y + h - br + k,
            x + w - br + k,
            y + h,
            x + w - br,
            y + h,
        );
    }
    op_line_to(buf, x + bl, y + h);
    if bl > 0.0 {
        let k = bl * KAPPA;
        op_curve_to(buf, x + bl - k, y + h, x, y + h - bl + k, x, y + h - bl);
    }
    op_line_to(buf, x, y + tl);
    if tl > 0.0 {
        let k = tl * KAPPA;
        op_curve_to(buf, x, y + tl - k, x + tl - k, y, x + tl, y);
    }
    buf.push_str("h\n");
}

/// Appends an ellipse inscribed in `(x, y, w, h)`.
pub(crate) fn emit_ellipse_path(buf: &mut String, x: f32, y: f32, w: f32, h: f32) {
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let rx = w * 0.5;
    let ry = h * 0.5;
    let kx = rx * KAPPA;
    let ky = ry * KAPPA;

    op_move_to(buf, cx, y);
    op_curve_to(buf, cx + kx, y, x + w, cy - ky, x + w, cy);
    op_curve_to(buf, x + w, cy + ky, cx + kx, y + h, cx, y + h);
    op_curve_to(buf, cx - kx, y + h, x, cy + ky, x, cy);
    op_curve_to(buf, x, cy - ky, cx - kx, y, cx, y);
    buf.push_str("h\n");
}

/// Appends a circular arc from `a0` to `a1` (radians, clockwise from 12 o'clock
/// in Y-down coordinates) centered at `(cx, cy)` with radius `r`.
fn append_circular_arc(
    buf: &mut String,
    cx: f32,
    cy: f32,
    r: f32,
    a0: f32,
    a1: f32,
    move_first: bool,
) {
    let delta = a1 - a0;
    let steps = ((delta.abs() / FRAC_PI_2).ceil() as usize).max(1);
    let step = delta / steps as f32;
    let alpha = (4.0 / 3.0) * (step * 0.25).tan();

    let pt = |ang: f32| -> (f32, f32) { (cx + r * ang.sin(), cy - r * ang.cos()) };
    let tan = |ang: f32| -> (f32, f32) { (r * ang.cos(), r * ang.sin()) };

    let (sx, sy) = pt(a0);
    if move_first {
        op_move_to(buf, sx, sy);
    } else {
        op_line_to(buf, sx, sy);
    }

    for i in 0..steps {
        let t0 = a0 + step * i as f32;
        let t1 = a0 + step * (i + 1) as f32;
        let (p0x, p0y) = pt(t0);
        let (p1x, p1y) = pt(t1);
        let (d0x, d0y) = tan(t0);
        let (d1x, d1y) = tan(t1);
        op_curve_to(
            buf,
            p0x + alpha * d0x,
            p0y + alpha * d0y,
            p1x - alpha * d1x,
            p1y - alpha * d1y,
            p1x,
            p1y,
        );
    }
}

/// Emits a `Shape::Arc` (pie slice or annular sector) path.
fn emit_arc_path(
    buf: &mut String,
    rect: [f32; 4],
    start_angle: f32,
    sweep_angle: f32,
    inner_radius: f32,
    outer_radius: f32,
) {
    let [x, y, w, h] = rect;
    let sweep = sweep_angle.clamp(0.0, TAU);
    if sweep <= 1e-4 {
        return;
    }
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let max_r = w.min(h) * 0.5;
    let r_out = (outer_radius.clamp(0.0, 1.0) * max_r).max(0.0);
    let r_in = (inner_radius.clamp(0.0, 1.0) * max_r).clamp(0.0, r_out);
    if r_out <= 1e-4 {
        return;
    }

    if sweep >= TAU - 1e-4 {
        // Full circle or full ring (even-odd / opposite winding)
        append_circular_arc(buf, cx, cy, r_out, 0.0, TAU, true);
        buf.push_str("h\n");
        if r_in > 1e-4 {
            append_circular_arc(buf, cx, cy, r_in, TAU, 0.0, true);
            buf.push_str("h\n");
        }
        return;
    }

    let end_angle = start_angle + sweep;
    append_circular_arc(buf, cx, cy, r_out, start_angle, end_angle, true);
    if r_in > 1e-4 {
        append_circular_arc(buf, cx, cy, r_in, end_angle, start_angle, false);
    } else {
        op_line_to(buf, cx, cy);
    }
    buf.push_str("h\n");
}

/// Emits a `Shape::Polygon` path in box `(x, y, w, h)` with optional per-vertex corner radii.
fn emit_polygon_path(buf: &mut String, x: f32, y: f32, w: f32, h: f32, poly: &PolygonShape) {
    let verts = poly.vertices();
    let radii = poly.radii();
    if verts.len() < 3 {
        return;
    }
    let min_dim = w.min(h);
    let pts: Vec<(f32, f32)> = verts
        .iter()
        .map(|&(vx, vy)| (x + vx * w, y + vy * h))
        .collect();
    let n = pts.len();
    let has_radii = radii.iter().any(|&r| r > 1e-4);

    if !has_radii {
        op_move_to(buf, pts[0].0, pts[0].1);
        for &(px, py) in &pts[1..] {
            op_line_to(buf, px, py);
        }
        buf.push_str("h\n");
        return;
    }

    for i in 0..n {
        let prev = pts[(i + n - 1) % n];
        let curr = pts[i];
        let next = pts[(i + 1) % n];
        let r_px = radii.get(i).copied().unwrap_or(0.0).max(0.0) * min_dim;

        let d1x = prev.0 - curr.0;
        let d1y = prev.1 - curr.1;
        let l1 = (d1x * d1x + d1y * d1y).sqrt();
        let d2x = next.0 - curr.0;
        let d2y = next.1 - curr.1;
        let l2 = (d2x * d2x + d2y * d2y).sqrt();

        if r_px > 1e-3 && l1 > 1e-4 && l2 > 1e-4 {
            let cut = r_px.min(l1 * 0.45).min(l2 * 0.45);
            let p_in = (curr.0 + d1x / l1 * cut, curr.1 + d1y / l1 * cut);
            let p_out = (curr.0 + d2x / l2 * cut, curr.1 + d2y / l2 * cut);
            if i == 0 {
                op_move_to(buf, p_in.0, p_in.1);
            } else {
                op_line_to(buf, p_in.0, p_in.1);
            }
            op_quad_to(buf, p_in.0, p_in.1, curr.0, curr.1, p_out.0, p_out.1);
        } else if i == 0 {
            op_move_to(buf, curr.0, curr.1);
        } else {
            op_line_to(buf, curr.0, curr.1);
        }
    }
    buf.push_str("h\n");
}

/// Emits a `Shape::Path` (`VectorPath`) in box `(x, y, w, h)`.
fn emit_vector_path(
    buf: &mut String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    path: &crate::api::VectorPath,
) {
    for seg in path.segments() {
        let p0x = x + seg.p0[0] * w;
        let p0y = y + seg.p0[1] * h;
        let p2x = x + seg.p2[0] * w;
        let p2y = y + seg.p2[1] * h;

        if seg.is_contour_start() {
            op_move_to(buf, p0x, p0y);
        }
        if seg.is_quad() {
            let p1x = x + seg.p1[0] * w;
            let p1y = y + seg.p1[1] * h;
            op_quad_to(buf, p0x, p0y, p1x, p1y, p2x, p2y);
        } else {
            op_line_to(buf, p2x, p2y);
        }
        if seg.is_contour_end() && seg.is_contour_closed() {
            buf.push_str("h\n");
        }
    }
}

/// Emits PDF line-cap, line-join, and dash pattern operators.
fn emit_stroke_style(
    buf: &mut String,
    width: f32,
    cap: CapStyle,
    join: JoinStyle,
    pattern: StrokePattern,
) {
    fmt_num(buf, width.max(0.0));
    buf.push_str(" w\n");
    let cap_id = match cap {
        CapStyle::Flat => 0,
        CapStyle::Round => 1,
        CapStyle::Square => 2,
    };
    let join_id = match join {
        JoinStyle::Miter => 0,
        JoinStyle::Round => 1,
        JoinStyle::Bevel => 2,
    };
    let _ = writeln!(buf, "{cap_id} J {join_id} j");
    if !pattern.is_solid() {
        buf.push('[');
        fmt_num(buf, pattern.dash);
        buf.push(' ');
        fmt_num(buf, pattern.gap);
        buf.push_str("] ");
        fmt_num(buf, pattern.offset.max(0.0));
        buf.push_str(" d\n");
    }
}

/// Emits the clip path for a [`ClipRegion`] (`W n`).
pub(crate) fn emit_clip_region(buf: &mut String, clip: &ClipRegion) {
    let [x, y, w, h] = clip.bounds;
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    match &clip.shape {
        Shape::RoundedRect => emit_rounded_rect_path(buf, x, y, w, h, clip.corner_radii),
        Shape::Ellipse => emit_ellipse_path(buf, x, y, w, h),
        Shape::Polygon(poly) => emit_polygon_path(buf, x, y, w, h, poly),
        Shape::Path(path) => emit_vector_path(buf, x, y, w, h, path),
        Shape::Arc {
            start_angle,
            sweep_angle,
            inner_radius,
            outer_radius,
            ..
        } => emit_arc_path(
            buf,
            [x, y, w, h],
            *start_angle,
            *sweep_angle,
            *inner_radius,
            *outer_radius,
        ),
        Shape::Line { .. } | Shape::Polyline(_) => {
            emit_rounded_rect_path(buf, x, y, w, h, [0.0; 4]);
        }
    }
    buf.push_str("W n\n");
}

/// Emits a rectangular clip `[x, y, w, h]`.
pub(crate) fn emit_clip_rect(buf: &mut String, rect: [f32; 4]) {
    let [x, y, w, h] = rect;
    push_xy(buf, x, y);
    buf.push(' ');
    push_xy(buf, w.max(0.0), h.max(0.0));
    buf.push_str(" re W n\n");
}

/// Resolves a style's gradient (either `inline_gradient` or simple 2-stop) into
/// a PDF `/Shading` spec plus overall alpha factor.
fn resolve_gradient_shading(
    style: &Style,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) -> Option<(PdfShadingSpec, f32)> {
    if let Some(def) = style.inline_gradient_ref() {
        return gradient_def_to_shading(def, x, y, w, h);
    }
    if style.gradient_enabled_val() && !style.gradient_conic_val() {
        let start = style.gradient_start_val().to_srgba();
        let end = style.gradient_end_val().to_srgba();
        let alpha = ((start[3] + end[3]) * 0.5).clamp(0.0, 1.0);
        let angle = style.gradient_angle_val();
        let (x0, y0, x1, y1) = linear_gradient_endpoints(x, y, w, h, angle);
        return Some((
            PdfShadingSpec::Axial {
                x0,
                y0,
                x1,
                y1,
                stops: vec![
                    PdfGradientStop {
                        pos: 0.0,
                        rgb: [start[0], start[1], start[2]],
                    },
                    PdfGradientStop {
                        pos: 1.0,
                        rgb: [end[0], end[1], end[2]],
                    },
                ],
            },
            alpha,
        ));
    }
    None
}

fn linear_gradient_endpoints(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    angle_rad: f32,
) -> (f32, f32, f32, f32) {
    // Matches Lumina's gradient angle convention (0 = left-to-right, +angle clockwise in Y-down).
    let dx = angle_rad.cos();
    let dy = angle_rad.sin();
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let half_len = (w * 0.5 * dx.abs()) + (h * 0.5 * dy.abs());
    (
        cx - dx * half_len,
        cy - dy * half_len,
        cx + dx * half_len,
        cy + dy * half_len,
    )
}

fn gradient_def_to_shading(
    def: &GradientDefinition,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) -> Option<(PdfShadingSpec, f32)> {
    if def.stops.is_empty() {
        return None;
    }
    let mut alpha_sum = 0.0_f32;
    let stops: Vec<PdfGradientStop> = def
        .stops
        .iter()
        .map(|s| {
            let rgba = s.color.to_srgba();
            alpha_sum += rgba[3];
            PdfGradientStop {
                pos: s.position.clamp(0.0, 1.0),
                rgb: [rgba[0], rgba[1], rgba[2]],
            }
        })
        .collect();
    let avg_alpha = (alpha_sum / stops.len() as f32).clamp(0.0, 1.0);

    match def.gradient_type {
        GradientType::Linear => {
            let (x0, y0, x1, y1) = linear_gradient_endpoints(x, y, w, h, def.params0[0]);
            Some((
                PdfShadingSpec::Axial {
                    x0,
                    y0,
                    x1,
                    y1,
                    stops,
                },
                avg_alpha,
            ))
        }
        GradientType::Radial => {
            let cx = x + def.params0[0] * w;
            let cy = y + def.params0[1] * h;
            let rx = (def.params0[2].abs() * w).max(0.001);
            let ry = (def.params0[3].abs() * h).max(0.001);
            let r = rx.max(ry);
            let fx = if def.params1[0] != 0.0 || def.params1[1] != 0.0 {
                x + def.params1[0] * w
            } else {
                cx
            };
            let fy = if def.params1[0] != 0.0 || def.params1[1] != 0.0 {
                y + def.params1[1] * h
            } else {
                cy
            };
            Some((
                PdfShadingSpec::Radial {
                    x0: fx,
                    y0: fy,
                    r0: 0.0,
                    x1: cx,
                    y1: cy,
                    r1: r,
                    stops,
                },
                avg_alpha,
            ))
        }
        GradientType::Conic => {
            // PDF 1.7 has no native conic shading; approximate cleanly as a
            // diagonal linear ramp using the first and last stops so gradients
            // never vanish silently.
            let (x0, y0, x1, y1) = linear_gradient_endpoints(x, y, w, h, def.params0[2]);
            Some((
                PdfShadingSpec::Axial {
                    x0,
                    y0,
                    x1,
                    y1,
                    stops,
                },
                avg_alpha,
            ))
        }
    }
}

/// Emits a single [`Quad`] (shadows, fill/gradient/image, borders, outline) onto `page`.
pub(crate) fn emit_quad(page: &mut PageBuilder, quad: &Quad, inline_images: &InlineImageStore) {
    let x = quad.position[0];
    let y = quad.position[1];
    let w = quad.size[0];
    let h = quad.size[1];
    if w <= 0.0 || h <= 0.0 {
        return;
    }

    let style = &quad.style;
    let opacity = style.opacity.clamp(0.0, 1.0);
    if opacity <= 0.001 {
        return;
    }
    let blend = style.effects().map_or(BlendMode::Normal, |e| e.blend_mode);
    let radii = style.corner_radii_px();
    let shape = style.shape_ref();

    let needs_transform = style.rotation.abs() > 1e-4 || style.skew_x.abs() > 1e-4;
    page.content.push_str("q\n");

    if needs_transform {
        let ox = x + w * style.transform_origin[0];
        let oy = y + h * style.transform_origin[1];
        let (sin_r, cos_r) = style.rotation.sin_cos();
        // Translate to pivot, apply rotation + horizontal skew, translate back.
        let skew = style.skew_x;
        let a = cos_r;
        let b = sin_r;
        let c = -sin_r + cos_r * skew;
        let d = cos_r + sin_r * skew;
        let e = ox - (a * ox + c * oy);
        let f = oy - (b * ox + d * oy);
        for val in [a, b, c, d, e, f] {
            fmt_num(&mut page.content, val);
            page.content.push(' ');
        }
        page.content.push_str("cm\n");
    }

    // 1. Box shadows (soft layered vector approximation for non-inset shadows)
    if !style.is_outline_only() {
        for shadow in style.box_shadows() {
            if shadow.inset {
                continue;
            }
            let srgba = shadow.color.to_srgba();
            let base_alpha = (srgba[3] * opacity).clamp(0.0, 1.0);
            if base_alpha <= 0.002 {
                continue;
            }
            let spread = shadow.spread;
            let blur = shadow.blur.max(0.0);
            let layers: usize = if blur > 0.5 { 3 } else { 1 };
            for i in 0..layers {
                let frac = (i + 1) as f32 / layers as f32;
                let expand = spread + blur * frac * 0.65;
                let layer_alpha = base_alpha / (layers as f32 * 1.15);
                page.content.push_str("q\n");
                apply_gstate(page, layer_alpha, layer_alpha, BlendMode::Normal);
                set_fill_rgb(&mut page.content, [srgba[0], srgba[1], srgba[2]]);
                let sx = x + shadow.offset[0] - expand;
                let sy = y + shadow.offset[1] - expand;
                let sw = (w + expand * 2.0).max(0.0);
                let sh = (h + expand * 2.0).max(0.0);
                let sr = radii.map(|r| (r + expand).max(0.0));
                emit_shape_fill_path(&mut page.content, shape, sx, sy, sw, sh, sr);
                page.content.push_str("f\nQ\n");
            }
        }
    }

    // 2. Fill / Gradient / Stroked-only shapes (`Line`, `Polyline`, stroked `Path`)
    if !style.is_outline_only() {
        let bg = style.background.to_srgba();
        match shape {
            Shape::Line {
                start,
                end,
                cap,
                thickness,
            } => {
                let alpha = (bg[3] * opacity).clamp(0.0, 1.0);
                if alpha > 0.001 && *thickness > 0.0 {
                    page.content.push_str("q\n");
                    apply_gstate(page, alpha, alpha, blend);
                    set_stroke_rgb(&mut page.content, [bg[0], bg[1], bg[2]]);
                    emit_stroke_style(
                        &mut page.content,
                        *thickness,
                        *cap,
                        JoinStyle::Miter,
                        style.stroke_pattern_val(),
                    );
                    op_move_to(&mut page.content, x + start.0 * w, y + start.1 * h);
                    op_line_to(&mut page.content, x + end.0 * w, y + end.1 * h);
                    page.content.push_str("S\nQ\n");
                }
            }
            Shape::Polyline(poly) => {
                let alpha = (bg[3] * opacity).clamp(0.0, 1.0);
                let pts = poly.points();
                if alpha > 0.001 && poly.width() > 0.0 && pts.len() >= 2 {
                    page.content.push_str("q\n");
                    emit_clip_rect(&mut page.content, [x, y, w, h]);
                    apply_gstate(page, alpha, alpha, blend);
                    set_stroke_rgb(&mut page.content, [bg[0], bg[1], bg[2]]);
                    emit_stroke_style(
                        &mut page.content,
                        poly.width(),
                        CapStyle::Round,
                        poly.join(),
                        style.stroke_pattern_val(),
                    );
                    op_move_to(&mut page.content, x + pts[0].0 * w, y + pts[0].1 * h);
                    for &(px, py) in &pts[1..] {
                        op_line_to(&mut page.content, x + px * w, y + py * h);
                    }
                    page.content.push_str("S\nQ\n");
                }
            }
            Shape::Path(vpath) if matches!(vpath.mode(), PathMode::Stroke(_)) => {
                if let PathMode::Stroke(stroke) = vpath.mode() {
                    let alpha = (bg[3] * opacity).clamp(0.0, 1.0);
                    if alpha > 0.001 && stroke.width > 0.0 {
                        page.content.push_str("q\n");
                        emit_clip_rect(&mut page.content, [x, y, w, h]);
                        apply_gstate(page, alpha, alpha, blend);
                        set_stroke_rgb(&mut page.content, [bg[0], bg[1], bg[2]]);
                        emit_stroke_style(
                            &mut page.content,
                            stroke.width,
                            stroke.cap,
                            stroke.join,
                            style.stroke_pattern_val(),
                        );
                        fmt_num(&mut page.content, stroke.miter_limit.max(1.0));
                        page.content.push_str(" M\n");
                        emit_vector_path(&mut page.content, x, y, w, h, vpath);
                        page.content.push_str("S\nQ\n");
                    }
                }
            }
            _ => {
                let fill_op = match shape {
                    Shape::Path(vpath)
                        if matches!(vpath.mode(), PathMode::Fill(FillRule::EvenOdd)) =>
                    {
                        "f*"
                    }
                    Shape::Arc {
                        sweep_angle,
                        inner_radius,
                        ..
                    } if *sweep_angle >= TAU - 1e-4 && *inner_radius > 1e-4 => "f*",
                    _ => "f",
                };

                if let Some((shading_spec, grad_alpha)) =
                    resolve_gradient_shading(style, x, y, w, h)
                {
                    let alpha = (grad_alpha * opacity).clamp(0.0, 1.0);
                    if alpha > 0.001 {
                        let sh_name = page.register_shading(shading_spec);
                        page.content.push_str("q\n");
                        apply_gstate(page, alpha, alpha, blend);
                        emit_shape_fill_path(&mut page.content, shape, x, y, w, h, radii);
                        let clip_op = if fill_op == "f*" { "W* n\n" } else { "W n\n" };
                        page.content.push_str(clip_op);
                        let _ = writeln!(page.content, "/{sh_name} sh");
                        page.content.push_str("Q\n");
                    }
                } else {
                    let alpha = (bg[3] * opacity).clamp(0.0, 1.0);
                    if alpha > 0.001 {
                        page.content.push_str("q\n");
                        apply_gstate(page, alpha, alpha, blend);
                        set_fill_rgb(&mut page.content, [bg[0], bg[1], bg[2]]);
                        emit_shape_fill_path(&mut page.content, shape, x, y, w, h, radii);
                        let _ = writeln!(page.content, "{fill_op}");
                        page.content.push_str("Q\n");
                    }
                }
            }
        }

        // 3. Inline raster / SVG image attached to this view box
        if let Some((img, fit, is_template)) = inline_images.lookup(x, y, w, h) {
            let mut img_to_embed = img.clone();
            if *is_template {
                // Template SVGs tint their alpha silhouette by the foreground/background color.
                let tint = style.background.to_srgba();
                let tr = (tint[0].clamp(0.0, 1.0) * 255.0).round() as u8;
                let tg = (tint[1].clamp(0.0, 1.0) * 255.0).round() as u8;
                let tb = (tint[2].clamp(0.0, 1.0) * 255.0).round() as u8;
                for px in img_to_embed.rgba.as_chunks_mut::<4>().0 {
                    px[0] = tr;
                    px[1] = tg;
                    px[2] = tb;
                }
            }
            let (dx, dy, dw, dh) = compute_image_fit_rect(
                x,
                y,
                w,
                h,
                img_to_embed.width as f32,
                img_to_embed.height as f32,
                *fit,
            );
            let im_name = page.register_image(img_to_embed);
            page.content.push_str("q\n");
            apply_gstate(page, opacity, opacity, blend);
            emit_shape_fill_path(&mut page.content, shape, x, y, w, h, radii);
            page.content.push_str("W n\n");
            // PDF images occupy [0..1]×[0..1] with Y-up; flip vertically inside our Y-down CTM.
            for val in [dw, 0.0, 0.0, -dh, dx, dy + dh] {
                fmt_num(&mut page.content, val);
                page.content.push(' ');
            }
            let _ = writeln!(page.content, "cm\n/{im_name} Do\nQ");
        }

        // 4. Borders (uniform or per-edge)
        emit_borders(page, style, shape, x, y, w, h, radii, opacity, blend);
    }

    // 5. Focus-ring / selection outline
    let outline_w = style.outline_width_val();
    let outline_c = style.outline_color_val().to_srgba();
    let outline_alpha = (outline_c[3] * opacity).clamp(0.0, 1.0);
    if outline_w > 0.0 && outline_alpha > 0.001 {
        let offset = style.outline_offset_val() + outline_w * 0.5;
        let ox = x - offset;
        let oy = y - offset;
        let ow = w + offset * 2.0;
        let oh = h + offset * 2.0;
        let or = radii.map(|r| if r > 0.0 { r + offset } else { 0.0 });
        page.content.push_str("q\n");
        apply_gstate(page, outline_alpha, outline_alpha, blend);
        set_stroke_rgb(
            &mut page.content,
            [outline_c[0], outline_c[1], outline_c[2]],
        );
        emit_stroke_style(
            &mut page.content,
            outline_w,
            CapStyle::Round,
            JoinStyle::Round,
            StrokePattern::SOLID,
        );
        emit_shape_fill_path(&mut page.content, shape, ox, oy, ow, oh, or);
        page.content.push_str("S\nQ\n");
    }

    page.content.push_str("Q\n");
}

fn emit_shape_fill_path(
    buf: &mut String,
    shape: &Shape,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radii: [f32; 4],
) {
    match shape {
        Shape::RoundedRect => emit_rounded_rect_path(buf, x, y, w, h, radii),
        Shape::Ellipse => emit_ellipse_path(buf, x, y, w, h),
        Shape::Polygon(poly) => emit_polygon_path(buf, x, y, w, h, poly),
        Shape::Path(vpath) => emit_vector_path(buf, x, y, w, h, vpath),
        Shape::Arc {
            start_angle,
            sweep_angle,
            inner_radius,
            outer_radius,
            ..
        } => emit_arc_path(
            buf,
            [x, y, w, h],
            *start_angle,
            *sweep_angle,
            *inner_radius,
            *outer_radius,
        ),
        Shape::Line { .. } | Shape::Polyline(_) => emit_rounded_rect_path(buf, x, y, w, h, radii),
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_borders(
    page: &mut PageBuilder,
    style: &Style,
    shape: &Shape,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radii: [f32; 4],
    opacity: f32,
    blend: BlendMode,
) {
    let Some(borders) = style.borders() else {
        return;
    };
    let resolved = borders.resolve(ResolvedDirection::Ltr);
    let edges: [(f32, Color); 4] = resolved.map(|e| e.unwrap_or((0.0, Color::TRANSPARENT)));
    let any_visible = edges.iter().any(|(bw, c)| *bw > 0.0 && c.alpha() > 0.0);
    if !any_visible {
        return;
    }

    let uniform = edges
        .iter()
        .all(|&(bw, c)| (bw - edges[0].0).abs() < 1e-3 && c == edges[0].1);

    if uniform {
        let (bw, col) = edges[0];
        let rgba = col.to_srgba();
        let alpha = (rgba[3] * opacity).clamp(0.0, 1.0);
        if bw > 0.0 && alpha > 0.001 {
            let inset = bw * 0.5;
            let bx = x + inset;
            let by = y + inset;
            let bw_box = (w - bw).max(0.0);
            let bh_box = (h - bw).max(0.0);
            let br = radii.map(|r| (r - inset).max(0.0));
            page.content.push_str("q\n");
            apply_gstate(page, alpha, alpha, blend);
            set_stroke_rgb(&mut page.content, [rgba[0], rgba[1], rgba[2]]);
            emit_stroke_style(
                &mut page.content,
                bw,
                CapStyle::Flat,
                JoinStyle::Miter,
                style.stroke_pattern_val(),
            );
            emit_shape_fill_path(&mut page.content, shape, bx, by, bw_box, bh_box, br);
            page.content.push_str("S\nQ\n");
        }
        return;
    }

    // Per-edge borders: clip to the rounded box so edges cleanly respect corners.
    page.content.push_str("q\n");
    emit_shape_fill_path(&mut page.content, shape, x, y, w, h, radii);
    page.content.push_str("W n\n");
    let pattern = style.stroke_pattern_val();
    let segments = [
        (
            edges[0],
            x,
            y + edges[0].0 * 0.5,
            x + w,
            y + edges[0].0 * 0.5,
        ), // Top
        (
            edges[1],
            x + w - edges[1].0 * 0.5,
            y,
            x + w - edges[1].0 * 0.5,
            y + h,
        ), // Right
        (
            edges[2],
            x,
            y + h - edges[2].0 * 0.5,
            x + w,
            y + h - edges[2].0 * 0.5,
        ), // Bottom
        (
            edges[3],
            x + edges[3].0 * 0.5,
            y,
            x + edges[3].0 * 0.5,
            y + h,
        ), // Left
    ];
    for ((bw, col), x0, y0, x1, y1) in segments {
        let rgba = col.to_srgba();
        let alpha = (rgba[3] * opacity).clamp(0.0, 1.0);
        if bw > 0.0 && alpha > 0.001 {
            page.content.push_str("q\n");
            apply_gstate(page, alpha, alpha, blend);
            set_stroke_rgb(&mut page.content, [rgba[0], rgba[1], rgba[2]]);
            emit_stroke_style(
                &mut page.content,
                bw,
                CapStyle::Flat,
                JoinStyle::Miter,
                pattern,
            );
            op_move_to(&mut page.content, x0, y0);
            op_line_to(&mut page.content, x1, y1);
            page.content.push_str("S\nQ\n");
        }
    }
    page.content.push_str("Q\n");
}

fn compute_image_fit_rect(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    img_w: f32,
    img_h: f32,
    fit: ImageFit,
) -> (f32, f32, f32, f32) {
    if img_w <= 0.0 || img_h <= 0.0 || w <= 0.0 || h <= 0.0 {
        return (x, y, w, h);
    }
    match fit {
        ImageFit::Fill => (x, y, w, h),
        ImageFit::Contain => {
            let s = (w / img_w).min(h / img_h);
            let dw = img_w * s;
            let dh = img_h * s;
            (x + (w - dw) * 0.5, y + (h - dh) * 0.5, dw, dh)
        }
        ImageFit::Cover => {
            let s = (w / img_w).max(h / img_h);
            let dw = img_w * s;
            let dh = img_h * s;
            (x + (w - dw) * 0.5, y + (h - dh) * 0.5, dw, dh)
        }
        ImageFit::ScaleDown => {
            let s = (w / img_w).min(h / img_h).min(1.0);
            let dw = img_w * s;
            let dh = img_h * s;
            (x + (w - dw) * 0.5, y + (h - dh) * 0.5, dw, dh)
        }
    }
}
