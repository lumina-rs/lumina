//! Vector text emission for [`crate::pdf`].
//!
//! When the `text` feature is enabled, every [`PositionedText`] run is shaped
//! through [`TextRenderer`](crate::text::TextRenderer) (respecting variable
//! font axes, OpenType features, kerning, rich-text spans, wrapping, and
//! fallback fonts) and emitted as resolution-independent vector glyph outlines
//! via `swash`, paired with an optional aligned invisible (`3 Tr`) text layer
//! for Cmd+F search and copy-paste in PDF viewers.
//!
//! When built without the `text` feature (`--no-default-features --features pdf`),
//! text falls back cleanly to standard built-in PDF Type 1 fonts (`Helvetica`
//! and `Courier`).

use std::fmt::Write as _;

use crate::api::BlendMode;
#[cfg(feature = "text")]
use crate::api::text_content::UnderlineStyle;
use crate::layout::PositionedText;

use super::geometry::{apply_gstate, emit_clip_rect, set_fill_rgb};
#[cfg(feature = "text")]
use super::geometry::{
    emit_rounded_rect_path, op_curve_to, op_line_to, op_move_to, op_quad_to, set_stroke_rgb,
};
use super::writer::{PageBuilder, encode_winansi_literal, fmt_num};

#[cfg(feature = "text")]
use crate::text::TextRenderer;

/// Linear-to-sRGB transfer function matching [`crate::Color::to_srgba`].
fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Converts a linear `[r, g, b, a]` color (as stored on [`PositionedText::color`])
/// into sRGB `[r, g, b, a]`.
fn linear_rgba_to_srgba(rgba: [f32; 4]) -> [f32; 4] {
    [
        linear_to_srgb(rgba[0]),
        linear_to_srgb(rgba[1]),
        linear_to_srgb(rgba[2]),
        rgba[3].clamp(0.0, 1.0),
    ]
}

/// Emits a [`PositionedText`] run onto `page`.
#[cfg(feature = "text")]
pub(crate) fn emit_positioned_text(
    page: &mut PageBuilder,
    item: &PositionedText,
    renderer: &mut TextRenderer,
    searchable_text: bool,
) {
    use swash::scale::ScaleContext;
    use swash::scale::outline::Outline;
    use swash::zeno::PathData;

    if item.text.is_empty() || item.font_size <= 0.0 {
        return;
    }

    let base_srgba = linear_rgba_to_srgba(item.color);
    if base_srgba[3] <= 0.001 && item.spans.is_empty() {
        return;
    }

    let scale = item.text_scale.max(0.01);
    let max_width = if item.width > 0.0 && !matches!(item.overflow, crate::api::TextOverflow::Clip)
    {
        Some(item.width / scale)
    } else {
        None
    };

    let mut run_spec = crate::text::TextRun::new(&item.text, item.font_size, item.line_height)
        .letter_spacing(item.letter_spacing)
        .overflow(item.overflow);
    if let Some(mw) = max_width {
        run_spec = run_spec.max_width(mw);
    }
    if let Some(ref fam) = item.font_family {
        run_spec = run_spec.font_family(fam);
    }
    if let Some(w) = item.font_weight {
        run_spec = run_spec.font_weight(w);
    }
    if let Some(st) = item.font_style {
        run_spec = run_spec.font_style(st);
    }
    if let Some(ref feats) = item.font_features {
        run_spec = run_spec.font_features(feats);
    }
    if let Some(ref vars) = item.font_variations {
        run_spec = run_spec.font_variations(vars);
    }
    if !item.spans.is_empty() {
        run_spec = run_spec.spans(&item.spans);
    }
    if let Some(dir) = item.paragraph_direction {
        run_spec = run_spec.direction(dir);
    } else {
        run_spec = run_spec.direction(item.direction);
    }
    if item.align_in_buffer {
        run_spec = run_spec.align(item.align);
    }

    let buffer = renderer.shape_buffer(&run_spec);
    let inv_buf_scale = 1.0 / buffer.scale_factor().max(1e-4);

    page.content.push_str("q\n");
    if let Some(clip) = item.clip_bounds {
        emit_clip_rect(&mut page.content, clip);
    }

    // Apply local text origin, optional rotation, and subtree text_scale.
    let need_xform = item.rotation.abs() > 1e-4 || (scale - 1.0).abs() > 1e-4;
    if need_xform {
        let (sin_r, cos_r) = item.rotation.sin_cos();
        let a = cos_r * scale;
        let b = sin_r * scale;
        let c = -sin_r * scale;
        let d = cos_r * scale;
        let e = item.x;
        let f = item.y;
        for v in [a, b, c, d, e, f] {
            fmt_num(&mut page.content, v);
            page.content.push(' ');
        }
        page.content.push_str("cm\n");
    } else if item.x.abs() > 1e-4 || item.y.abs() > 1e-4 {
        page.content.push_str("1 0 0 1 ");
        fmt_num(&mut page.content, item.x);
        page.content.push(' ');
        fmt_num(&mut page.content, item.y);
        page.content.push_str(" cm\n");
    }

    let mut scale_ctx = ScaleContext::new();
    let mut outline = Outline::new();
    let mut cur_rgb: Option<[f32; 3]> = None;
    let mut cur_alpha: f32 = -1.0;

    struct ResolvedSpanStyle {
        color: [f32; 4],
        background: Option<[f32; 4]>,
        underline: bool,
        underline_style: UnderlineStyle,
        underline_color: Option<[f32; 4]>,
        strikethrough: bool,
    }

    let resolve_span_at = |byte_offset: usize| -> ResolvedSpanStyle {
        let mut color = base_srgba;
        let mut background: Option<[f32; 4]> = None;
        let mut underline = false;
        let mut underline_style = UnderlineStyle::Solid;
        let mut underline_color: Option<[f32; 4]> = None;
        let mut strikethrough = false;
        for span in &item.spans {
            if byte_offset >= span.range.start && byte_offset < span.range.end {
                if let Some(c) = span.style.color {
                    color = c.to_srgba();
                }
                if let Some(b) = span.style.background {
                    background = Some(b.to_srgba());
                }
                if span.style.underline {
                    underline = true;
                    underline_style = span.style.underline_style;
                    if let Some(uc) = span.style.underline_color {
                        underline_color = Some(uc.to_srgba());
                    }
                }
                if span.style.strikethrough {
                    strikethrough = true;
                }
            }
        }
        ResolvedSpanStyle {
            color,
            background,
            underline,
            underline_style,
            underline_color,
            strikethrough,
        }
    };

    // Pass 1: Span background highlights behind glyphs.
    if item.spans.iter().any(|s| s.style.background.is_some()) {
        for line in buffer.layout.lines() {
            let lm = line.metrics();
            let line_h = (lm.line_height * inv_buf_scale).max(item.line_height);
            let line_top = lm.baseline * inv_buf_scale - line_h * 0.8;
            let mut pen_x = (lm.inline_min_coord + lm.offset) * inv_buf_scale;
            for run in line.runs() {
                for cluster in run.visual_clusters() {
                    let adv = cluster.advance() * inv_buf_scale;
                    let byte_start = cluster.text_range().start;
                    let resolved = resolve_span_at(byte_start);
                    if let Some(bg_rgba) = resolved.background
                        && bg_rgba[3] > 0.001
                        && adv > 0.0
                    {
                        page.content.push_str("q\n");
                        apply_gstate(page, bg_rgba[3], bg_rgba[3], BlendMode::Normal);
                        set_fill_rgb(&mut page.content, [bg_rgba[0], bg_rgba[1], bg_rgba[2]]);
                        emit_rounded_rect_path(
                            &mut page.content,
                            pen_x,
                            line_top,
                            adv,
                            line_h,
                            [0.0; 4],
                        );
                        page.content.push_str("f\nQ\n");
                    }
                    pen_x += adv;
                }
            }
        }
    }

    // Pass 2: Crisp vector glyph outlines (plus optional text shadow / outline).
    let shadow = item.shadow;
    let text_outline = item.outline;

    for line in buffer.layout.lines() {
        let lm = line.metrics();
        let baseline = lm.baseline * inv_buf_scale;
        let line_start_x = (lm.inline_min_coord + lm.offset) * inv_buf_scale;
        let mut pen_x = line_start_x;

        // Track decorations along this line.
        let mut line_text_start = usize::MAX;
        let mut line_text_end = 0usize;

        for run in line.runs() {
            let font = run.font();
            let font_bytes: &[u8] = font.data.as_ref();
            let Some(face) = swash::FontRef::from_index(font_bytes, font.index as usize) else {
                for cluster in run.visual_clusters() {
                    pen_x += cluster.advance() * inv_buf_scale;
                }
                continue;
            };
            let run_font_size = run.font_size() * inv_buf_scale;
            let coords: Vec<i16> = run
                .normalized_coords()
                .iter()
                .map(|c| c.to_bits())
                .collect();
            let skew_tan = run
                .synthesis()
                .skew()
                .filter(|deg| deg.abs() > 0.01)
                .map(|deg| deg.to_radians().tan())
                .unwrap_or(0.0);

            let mut scaler_builder = scale_ctx.builder(face).size(run_font_size).hint(false);
            if !coords.is_empty() {
                scaler_builder = scaler_builder.normalized_coords(coords.as_slice());
            }
            let mut scaler = scaler_builder.build();

            for cluster in run.visual_clusters() {
                let range = cluster.text_range();
                if range.start < range.end {
                    line_text_start = line_text_start.min(range.start);
                    line_text_end = line_text_end.max(range.end);
                }
                let cluster_x = pen_x;
                let cluster_adv = cluster.advance() * inv_buf_scale;
                let ResolvedSpanStyle {
                    color: glyph_rgba,
                    underline,
                    underline_style,
                    underline_color,
                    strikethrough,
                    ..
                } = resolve_span_at(range.start);

                let mut gx = cluster_x;
                for glyph in cluster.glyphs() {
                    let Ok(glyph_id) = u16::try_from(glyph.id) else {
                        gx += glyph.advance * inv_buf_scale;
                        continue;
                    };
                    let ox = gx + glyph.x * inv_buf_scale;
                    let oy = baseline + glyph.y * inv_buf_scale;
                    gx += glyph.advance * inv_buf_scale;

                    outline.clear();
                    if !scaler.scale_outline_into(glyph_id, &mut outline) {
                        continue;
                    }
                    let path_data = outline.path();

                    // Optional text shadow behind glyph outline.
                    if let Some(sh) = shadow {
                        let sh_rgba = sh.color.to_srgba();
                        let sa = (sh_rgba[3] * glyph_rgba[3]).clamp(0.0, 1.0);
                        if sa > 0.001 {
                            page.content.push_str("q\n");
                            apply_gstate(page, sa, sa, BlendMode::Normal);
                            set_fill_rgb(&mut page.content, [sh_rgba[0], sh_rgba[1], sh_rgba[2]]);
                            if emit_swash_outline(
                                &mut page.content,
                                path_data.commands(),
                                ox + sh.offset[0],
                                oy + sh.offset[1],
                                skew_tan,
                            ) {
                                page.content.push_str("f\n");
                            }
                            page.content.push_str("Q\n");
                        }
                    }

                    // Main vector glyph fill (and optional stroke outline).
                    let rgb = [glyph_rgba[0], glyph_rgba[1], glyph_rgba[2]];
                    if glyph_rgba[3] > 0.001 {
                        if (glyph_rgba[3] - cur_alpha).abs() > 1e-3 {
                            let name = page.register_gstate(super::writer::ExtGStateKey::new(
                                glyph_rgba[3],
                                glyph_rgba[3],
                                BlendMode::Normal,
                            ));
                            let _ = writeln!(page.content, "/{name} gs");
                            cur_alpha = glyph_rgba[3];
                        }
                        if cur_rgb != Some(rgb) {
                            set_fill_rgb(&mut page.content, rgb);
                            cur_rgb = Some(rgb);
                        }
                        if emit_swash_outline(
                            &mut page.content,
                            path_data.commands(),
                            ox,
                            oy,
                            skew_tan,
                        ) {
                            if let Some(ol) = text_outline
                                && ol.width > 0.0
                            {
                                let oc = ol.color.to_srgba();
                                set_stroke_rgb(&mut page.content, [oc[0], oc[1], oc[2]]);
                                fmt_num(&mut page.content, ol.width);
                                page.content.push_str(" w 1 j B\n");
                            } else {
                                page.content.push_str("f\n");
                            }
                        }
                    }
                }

                // Span underline / strikethrough vector decorations.
                if underline && cluster_adv > 0.0 {
                    let uc = underline_color.unwrap_or(glyph_rgba);
                    if uc[3] > 0.001 {
                        let uy = baseline + (run_font_size * 0.14).max(1.5);
                        let thickness = (run_font_size * 0.075).max(0.8);
                        emit_underline_decoration(
                            page,
                            cluster_x,
                            uy,
                            cluster_adv,
                            thickness,
                            uc,
                            underline_style,
                        );
                    }
                }
                if strikethrough && cluster_adv > 0.0 && glyph_rgba[3] > 0.001 {
                    let sy = baseline - run_font_size * 0.32;
                    let thickness = (run_font_size * 0.075).max(0.8);
                    emit_underline_decoration(
                        page,
                        cluster_x,
                        sy,
                        cluster_adv,
                        thickness,
                        glyph_rgba,
                        UnderlineStyle::Solid,
                    );
                }

                pen_x += cluster_adv;
            }
        }

        // Pass 3: Aligned invisible (`3 Tr`) text layer for Cmd+F search & copy-paste.
        if searchable_text
            && line_text_start < line_text_end
            && line_text_end <= buffer.text().len()
            && buffer.text().is_char_boundary(line_text_start)
            && buffer.text().is_char_boundary(line_text_end)
        {
            let slice =
                buffer.text()[line_text_start..line_text_end].trim_end_matches(['\r', '\n']);
            if !slice.is_empty() {
                page.uses_helvetica = true;
                let encoded = encode_winansi_literal(slice);
                page.content.push_str("BT\n/F1 ");
                fmt_num(&mut page.content, item.font_size.max(1.0));
                page.content.push_str(" Tf\n3 Tr\n1 0 0 -1 ");
                fmt_num(&mut page.content, line_start_x);
                page.content.push(' ');
                fmt_num(&mut page.content, baseline);
                let _ = writeln!(page.content, " Tm\n{encoded} Tj\n0 Tr\nET");
            }
        }
    }

    page.content.push_str("Q\n");
}

/// Emits a `swash` glyph outline's `Command`s onto `buf` in Y-down page space.
/// Returns `true` if any drawing commands were emitted.
#[cfg(feature = "text")]
fn emit_swash_outline(
    buf: &mut String,
    commands: impl Iterator<Item = swash::zeno::Command>,
    ox: f32,
    oy: f32,
    skew_tan: f32,
) -> bool {
    use swash::zeno::Command;

    let mut cur_x = ox;
    let mut cur_y = oy;
    let mut any = false;
    let map = |x: f32, y: f32| -> (f32, f32) { (ox + x + y * skew_tan, oy - y) };

    for cmd in commands {
        match cmd {
            Command::MoveTo(p) => {
                let (x, y) = map(p.x, p.y);
                op_move_to(buf, x, y);
                cur_x = x;
                cur_y = y;
                any = true;
            }
            Command::LineTo(p) => {
                let (x, y) = map(p.x, p.y);
                op_line_to(buf, x, y);
                cur_x = x;
                cur_y = y;
                any = true;
            }
            Command::QuadTo(c, p) => {
                let (cx, cy) = map(c.x, c.y);
                let (x, y) = map(p.x, p.y);
                op_quad_to(buf, cur_x, cur_y, cx, cy, x, y);
                cur_x = x;
                cur_y = y;
                any = true;
            }
            Command::CurveTo(c1, c2, p) => {
                let (c1x, c1y) = map(c1.x, c1.y);
                let (c2x, c2y) = map(c2.x, c2.y);
                let (x, y) = map(p.x, p.y);
                op_curve_to(buf, c1x, c1y, c2x, c2y, x, y);
                cur_x = x;
                cur_y = y;
                any = true;
            }
            Command::Close => {
                buf.push_str("h\n");
            }
        }
    }
    any
}

#[cfg(feature = "text")]
fn emit_underline_decoration(
    page: &mut PageBuilder,
    x: f32,
    y: f32,
    width: f32,
    thickness: f32,
    rgba: [f32; 4],
    style: UnderlineStyle,
) {
    page.content.push_str("q\n");
    apply_gstate(page, rgba[3], rgba[3], BlendMode::Normal);
    set_stroke_rgb(&mut page.content, [rgba[0], rgba[1], rgba[2]]);
    fmt_num(&mut page.content, thickness);
    page.content.push_str(" w\n");
    match style {
        UnderlineStyle::Solid => {
            op_move_to(&mut page.content, x, y);
            op_line_to(&mut page.content, x + width, y);
            page.content.push_str("S\n");
        }
        UnderlineStyle::Dotted => {
            let dot = thickness.max(1.0);
            page.content.push_str("1 J [0 ");
            fmt_num(&mut page.content, dot * 2.2);
            page.content.push_str("] 0 d\n");
            op_move_to(&mut page.content, x, y);
            op_line_to(&mut page.content, x + width, y);
            page.content.push_str("S\n");
        }
        UnderlineStyle::Wavy => {
            let amp = (thickness * 1.1).max(1.0);
            let period = (amp * 3.2).max(3.0);
            let half = period * 0.5;
            let mut px = x;
            let mut up = true;
            op_move_to(&mut page.content, px, y);
            while px < x + width {
                let next_x = (px + half).min(x + width);
                let mid_x = (px + next_x) * 0.5;
                let cy = if up { y - amp } else { y + amp };
                op_quad_to(&mut page.content, px, y, mid_x, cy, next_x, y);
                px = next_x;
                up = !up;
            }
            page.content.push_str("S\n");
        }
    }
    page.content.push_str("Q\n");
}

/// Fallback text emission when compiled without the `text` feature
/// (`--no-default-features --features pdf`).
#[cfg(not(feature = "text"))]
pub(crate) fn emit_positioned_text_fallback(page: &mut PageBuilder, item: &PositionedText) {
    if item.text.is_empty() || item.font_size <= 0.0 {
        return;
    }
    let srgba = linear_rgba_to_srgba(item.color);
    if srgba[3] <= 0.001 {
        return;
    }

    let is_mono = item.font_family.as_deref().is_some_and(|f| {
        f.to_ascii_lowercase().contains("mono") || f.to_ascii_lowercase().contains("courier")
    });
    let font_res = if is_mono {
        page.uses_courier = true;
        "F2"
    } else {
        page.uses_helvetica = true;
        "F1"
    };

    page.content.push_str("q\n");
    if let Some(clip) = item.clip_bounds {
        emit_clip_rect(&mut page.content, clip);
    }
    apply_gstate(page, srgba[3], srgba[3], BlendMode::Normal);
    set_fill_rgb(&mut page.content, [srgba[0], srgba[1], srgba[2]]);

    let scale = item.text_scale.max(0.01);
    let font_size = item.font_size * scale;
    let line_height = item.line_height.max(item.font_size) * scale;
    let ascent = font_size * 0.8;

    for (line_idx, line) in item.text.split('\n').enumerate() {
        if line.is_empty() {
            continue;
        }
        let baseline_y = item.y + ascent + line_idx as f32 * line_height;
        let encoded = encode_winansi_literal(line);
        let _ = write!(page.content, "BT\n/{font_res} ");
        fmt_num(&mut page.content, font_size);
        page.content.push_str(" Tf\n1 0 0 -1 ");
        fmt_num(&mut page.content, item.x);
        page.content.push(' ');
        fmt_num(&mut page.content, baseline_y);
        let _ = writeln!(page.content, " Tm\n{encoded} Tj\nET");
    }

    page.content.push_str("Q\n");
}
