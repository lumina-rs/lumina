//! Pure-Rust PDF 1.7 binary serializer (`unsafe_code = "forbid"`).
//!
//! Produces spec-compliant PDF 1.7 files with indirect objects, a canonical
//! byte-offset `xref` table, UTF-16BE metadata strings, `/ExtGState` opacity
//! and blend-mode resources, Type 2 / Type 3 `/Shading` gradients, RGB +
//! `/SMask` `/Image` XObjects, built-in Type 1 Helvetica/Courier fonts, and
//! optional `FlateDecode` zlib stream compression via `miniz_oxide`.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::api::BlendMode;

use super::PdfMetadata;

/// Quantized key for deduplicating `/ExtGState` dictionaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ExtGStateKey {
    /// Fill opacity quantized to `0..=1000`.
    pub fill_alpha_milli: u16,
    /// Stroke opacity quantized to `0..=1000`.
    pub stroke_alpha_milli: u16,
    /// PDF blend mode name.
    pub blend_mode: &'static str,
}

impl ExtGStateKey {
    pub(crate) fn new(fill_alpha: f32, stroke_alpha: f32, blend: BlendMode) -> Self {
        Self {
            fill_alpha_milli: (fill_alpha.clamp(0.0, 1.0) * 1000.0).round() as u16,
            stroke_alpha_milli: (stroke_alpha.clamp(0.0, 1.0) * 1000.0).round() as u16,
            blend_mode: pdf_blend_mode_name(blend),
        }
    }
}

/// Maps Lumina's CSS [`BlendMode`] onto the PDF 1.7 `/BM` name.
pub(crate) const fn pdf_blend_mode_name(mode: BlendMode) -> &'static str {
    match mode {
        BlendMode::Normal => "Normal",
        BlendMode::Multiply => "Multiply",
        BlendMode::Screen => "Screen",
        BlendMode::Overlay => "Overlay",
        BlendMode::Darken => "Darken",
        BlendMode::Lighten => "Lighten",
        BlendMode::ColorDodge => "ColorDodge",
        BlendMode::ColorBurn => "ColorBurn",
        BlendMode::HardLight => "HardLight",
        BlendMode::SoftLight => "SoftLight",
        BlendMode::Difference => "Difference",
        BlendMode::Exclusion => "Exclusion",
        BlendMode::Hue => "Hue",
        BlendMode::Saturation => "Saturation",
        BlendMode::Color => "Color",
        BlendMode::Luminosity => "Luminosity",
        BlendMode::Additive => "Screen",
    }
}

/// One stop of a PDF gradient shading in sRGB `[0..1]` space.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PdfGradientStop {
    pub pos: f32,
    pub rgb: [f32; 3],
}

/// Geometry of a PDF `/Shading` resource in page user coordinates.
#[derive(Debug, Clone)]
pub(crate) enum PdfShadingSpec {
    /// Type 2 Axial (linear) shading from `(x0, y0)` to `(x1, y1)`.
    Axial {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        stops: Vec<PdfGradientStop>,
    },
    /// Type 3 Radial shading from circle `(x0, y0, r0)` to `(x1, y1, r1)`.
    Radial {
        x0: f32,
        y0: f32,
        r0: f32,
        x1: f32,
        y1: f32,
        r1: f32,
        stops: Vec<PdfGradientStop>,
    },
}

/// Decoded straight-alpha RGBA8 raster image to embed as a PDF `/Image` XObject.
#[derive(Debug, Clone)]
pub(crate) struct PdfRasterImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Accumulated content stream and resource references for one PDF page.
pub(crate) struct PageBuilder {
    pub width_pt: f32,
    pub height_pt: f32,
    pub content: String,
    pub gstates: HashMap<ExtGStateKey, String>,
    pub gstate_order: Vec<(String, ExtGStateKey)>,
    pub shadings: Vec<(String, PdfShadingSpec)>,
    pub images: Vec<(String, PdfRasterImage)>,
    pub uses_helvetica: bool,
    pub uses_courier: bool,
}

impl PageBuilder {
    pub(crate) fn new(width_pt: f32, height_pt: f32) -> Self {
        Self {
            width_pt,
            height_pt,
            content: String::with_capacity(4096),
            gstates: HashMap::new(),
            gstate_order: Vec::new(),
            shadings: Vec::new(),
            images: Vec::new(),
            uses_helvetica: false,
            uses_courier: false,
        }
    }

    /// Registers or reuses an `/ExtGState` resource and returns its name (e.g. `GS1`).
    pub(crate) fn register_gstate(&mut self, key: ExtGStateKey) -> String {
        if let Some(name) = self.gstates.get(&key) {
            return name.clone();
        }
        let name = format!("GS{}", self.gstate_order.len() + 1);
        self.gstates.insert(key, name.clone());
        self.gstate_order.push((name.clone(), key));
        name
    }

    /// Registers a shading resource and returns its name (e.g. `SH1`).
    pub(crate) fn register_shading(&mut self, spec: PdfShadingSpec) -> String {
        let name = format!("SH{}", self.shadings.len() + 1);
        self.shadings.push((name.clone(), spec));
        name
    }

    /// Registers an image XObject and returns its name (e.g. `IM1`).
    pub(crate) fn register_image(&mut self, img: PdfRasterImage) -> String {
        let name = format!("IM{}", self.images.len() + 1);
        self.images.push((name.clone(), img));
        name
    }
}

/// Formats a finite `f32` cleanly without trailing zeroes or `-0`.
pub(crate) fn fmt_num(buf: &mut String, value: f32) {
    let v = if !value.is_finite() || value.abs() < 1e-5 {
        0.0
    } else {
        value
    };
    let s = format!("{v:.4}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        buf.push('0');
    } else {
        buf.push_str(trimmed);
    }
}

/// Appends a PDF literal or UTF-16BE hex string for `/Info` metadata values.
fn encode_pdf_text_string(s: &str) -> String {
    if s.is_ascii() {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('(');
        for ch in s.chars() {
            match ch {
                '\\' | '(' | ')' => {
                    out.push('\\');
                    out.push(ch);
                }
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c => out.push(c),
            }
        }
        out.push(')');
        out
    } else {
        // PDF UTF-16BE with BOM (FEFF)
        let mut out = String::with_capacity(s.len() * 4 + 6);
        out.push_str("<FEFF");
        for unit in s.encode_utf16() {
            let _ = write!(out, "{unit:04X}");
        }
        out.push('>');
        out
    }
}

/// Encodes text as a WinAnsi literal string for built-in Type 1 fonts.
pub(crate) fn encode_winansi_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('(');
    for ch in s.chars() {
        let byte = unicode_to_winansi(ch);
        match byte {
            b'\\' | b'(' | b')' => {
                out.push('\\');
                out.push(byte as char);
            }
            0x20..=0x7E => out.push(byte as char),
            b => {
                let _ = write!(out, "\\{b:03o}");
            }
        }
    }
    out.push(')');
    out
}

/// Maps a Unicode scalar to its Windows-1252 (WinAnsi) byte, using `' '` or
/// `'?'` for characters outside WinAnsi.
fn unicode_to_winansi(ch: char) -> u8 {
    let cp = ch as u32;
    if (0x20..=0x7E).contains(&cp) || (0xA0..=0xFF).contains(&cp) {
        return cp as u8;
    }
    match ch {
        '\t' | '\n' | '\r' => b' ',
        '\u{20AC}' => 0x80, // €
        '\u{201A}' => 0x82, // ‚
        '\u{0192}' => 0x83, // ƒ
        '\u{201E}' => 0x84, // „
        '\u{2026}' => 0x85, // …
        '\u{2020}' => 0x86, // †
        '\u{2021}' => 0x87, // ‡
        '\u{02C6}' => 0x88, // ˆ
        '\u{2030}' => 0x89, // ‰
        '\u{0160}' => 0x8A, // Š
        '\u{2039}' => 0x8B, // ‹
        '\u{0152}' => 0x8C, // Œ
        '\u{017D}' => 0x8E, // Ž
        '\u{2018}' => 0x91, // ‘
        '\u{2019}' => 0x92, // ’
        '\u{201C}' => 0x93, // “
        '\u{201D}' => 0x94, // ”
        '\u{2022}' => 0x95, // •
        '\u{2013}' => 0x96, // –
        '\u{2014}' => 0x97, // —
        '\u{02DC}' => 0x98, // ˜
        '\u{2122}' => 0x99, // ™
        '\u{0161}' => 0x9A, // š
        '\u{203A}' => 0x9B, // ›
        '\u{0153}' => 0x9C, // œ
        '\u{017E}' => 0x9E, // ž
        '\u{0178}' => 0x9F, // Ÿ
        _ => b'?',
    }
}

/// Low-level indirect object table that emits a complete PDF 1.7 byte stream.
struct ObjectWriter {
    objects: Vec<Vec<u8>>,
}

impl ObjectWriter {
    fn new() -> Self {
        Self {
            objects: Vec::new(),
        }
    }

    /// Reserves an object number (1-indexed) to be filled later.
    fn reserve(&mut self) -> u32 {
        self.objects.push(Vec::new());
        self.objects.len() as u32
    }

    /// Adds a completed indirect object and returns its 1-indexed object number.
    fn push(&mut self, body: Vec<u8>) -> u32 {
        self.objects.push(body);
        self.objects.len() as u32
    }

    /// Writes the body of a previously reserved object number.
    fn set(&mut self, id: u32, body: Vec<u8>) {
        if let Some(slot) = self.objects.get_mut((id - 1) as usize) {
            *slot = body;
        }
    }

    /// Serializes all objects, the `xref` table, `trailer`, and `%%EOF`.
    fn finish(self, catalog_id: u32, info_id: Option<u32>) -> Vec<u8> {
        let mut out = Vec::with_capacity(8192);
        // Header with 4 high-bit binary comment bytes per PDF 1.7 §7.5.2.
        out.extend_from_slice(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n");

        let mut offsets = Vec::with_capacity(self.objects.len() + 1);
        offsets.push(0usize);

        for (idx, body) in self.objects.iter().enumerate() {
            offsets.push(out.len());
            let obj_num = idx + 1;
            let header = format!("{obj_num} 0 obj\n");
            out.extend_from_slice(header.as_bytes());
            out.extend_from_slice(body);
            if !body.ends_with(b"\n") {
                out.push(b'\n');
            }
            out.extend_from_slice(b"endobj\n");
        }

        let xref_offset = out.len();
        let count = self.objects.len() + 1;
        let xref_header = format!("xref\n0 {count}\n0000000000 65535 f \n");
        out.extend_from_slice(xref_header.as_bytes());
        for &off in offsets.iter().skip(1) {
            let line = format!("{off:010} 00000 n \n");
            out.extend_from_slice(line.as_bytes());
        }

        let mut trailer = format!("trailer\n<< /Size {count} /Root {catalog_id} 0 R");
        if let Some(info) = info_id {
            let _ = write!(trailer, " /Info {info} 0 R");
        }
        let _ = write!(trailer, " >>\nstartxref\n{xref_offset}\n%%EOF\n");
        out.extend_from_slice(trailer.as_bytes());
        out
    }
}

/// Builds a PDF stream object (`<< dict >>\nstream\n...endstream`), optionally
/// compressing `raw` with zlib (`FlateDecode`).
fn make_stream_object(extra_dict: &str, raw: &[u8], compress: bool) -> Vec<u8> {
    let (payload, filter) = if compress && raw.len() > 32 {
        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(raw, 6);
        if compressed.len() < raw.len() {
            (std::borrow::Cow::Owned(compressed), " /Filter /FlateDecode")
        } else {
            (std::borrow::Cow::Borrowed(raw), "")
        }
    } else {
        (std::borrow::Cow::Borrowed(raw), "")
    };

    let header = format!(
        "<< {extra_dict}/Length {}{filter} >>\nstream\n",
        payload.len()
    );
    let mut out = Vec::with_capacity(header.len() + payload.len() + 16);
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(&payload);
    out.extend_from_slice(b"\nendstream");
    out
}

/// Builds a PDF shading function dictionary (Type 2 for 2 stops, Type 3
/// stitching function for 3+ stops) returning `/DeviceRGB` color for `t in [0, 1]`.
fn write_gradient_function(stops: &[PdfGradientStop]) -> String {
    let mut clean: Vec<PdfGradientStop> = stops.to_vec();
    clean.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    if clean.is_empty() {
        clean.push(PdfGradientStop {
            pos: 0.0,
            rgb: [0.0, 0.0, 0.0],
        });
    }
    if clean.len() == 1 {
        let c = clean[0].rgb;
        return format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [{:.4} {:.4} {:.4}] /C1 [{:.4} {:.4} {:.4}] /N 1 >>",
            c[0], c[1], c[2], c[0], c[1], c[2]
        );
    }

    // Clamp endpoints to cover [0, 1] cleanly so PDF viewers never reject
    // stitching bounds.
    if clean[0].pos > 0.0 {
        let first = clean[0];
        clean.insert(
            0,
            PdfGradientStop {
                pos: 0.0,
                rgb: first.rgb,
            },
        );
    }
    if let Some(&last) = clean.last()
        && last.pos < 1.0
    {
        clean.push(PdfGradientStop {
            pos: 1.0,
            rgb: last.rgb,
        });
    }

    // Collapse coincident stops with identical positions only when interior.
    let mut segments: Vec<(f32, f32, [f32; 3], [f32; 3])> = Vec::new();
    for pair in clean.windows(2) {
        let a = pair[0];
        let b = pair[1];
        if (b.pos - a.pos).abs() < 1e-5 {
            continue;
        }
        segments.push((a.pos, b.pos, a.rgb, b.rgb));
    }

    if segments.is_empty() {
        let c = clean[0].rgb;
        return format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [{:.4} {:.4} {:.4}] /C1 [{:.4} {:.4} {:.4}] /N 1 >>",
            c[0], c[1], c[2], c[0], c[1], c[2]
        );
    }

    if segments.len() == 1 {
        let (_, _, c0, c1) = segments[0];
        return format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [{:.4} {:.4} {:.4}] /C1 [{:.4} {:.4} {:.4}] /N 1 >>",
            c0[0], c0[1], c0[2], c1[0], c1[1], c1[2]
        );
    }

    let mut funcs = String::from("[");
    let mut bounds = String::from("[");
    let mut encode = String::from("[");
    for (idx, &(_, end_pos, c0, c1)) in segments.iter().enumerate() {
        let _ = write!(
            funcs,
            " << /FunctionType 2 /Domain [0 1] /C0 [{:.4} {:.4} {:.4}] /C1 [{:.4} {:.4} {:.4}] /N 1 >>",
            c0[0], c0[1], c0[2], c1[0], c1[1], c1[2]
        );
        if idx + 1 < segments.len() {
            let _ = write!(bounds, " {end_pos:.4}");
        }
        encode.push_str(" 0 1");
    }
    funcs.push_str(" ]");
    bounds.push_str(" ]");
    encode.push_str(" ]");

    format!(
        "<< /FunctionType 3 /Domain [0 1] /Functions {funcs} /Bounds {bounds} /Encode {encode} >>"
    )
}

/// Serializes completed pages and metadata into a complete PDF 1.7 document.
pub(crate) fn serialize_document(
    pages: &[PageBuilder],
    metadata: &PdfMetadata,
    compress: bool,
) -> Vec<u8> {
    let mut writer = ObjectWriter::new();
    let catalog_id = writer.reserve();
    let pages_id = writer.reserve();

    let any_helvetica = pages.iter().any(|p| p.uses_helvetica);
    let any_courier = pages.iter().any(|p| p.uses_courier);
    let helvetica_id = any_helvetica.then(|| {
        writer.push(
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
                .to_vec(),
        )
    });
    let courier_id = any_courier.then(|| {
        writer.push(
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>"
                .to_vec(),
        )
    });

    let mut page_ids = Vec::with_capacity(pages.len());

    for page in pages {
        // 1. ExtGState objects
        let mut gs_entries = String::new();
        for (name, key) in &page.gstate_order {
            let ca = f32::from(key.fill_alpha_milli) / 1000.0;
            let big_ca = f32::from(key.stroke_alpha_milli) / 1000.0;
            let gs_dict = format!(
                "<< /Type /ExtGState /ca {ca:.3} /CA {big_ca:.3} /BM /{} >>",
                key.blend_mode
            );
            let gs_id = writer.push(gs_dict.into_bytes());
            let _ = write!(gs_entries, " /{name} {gs_id} 0 R");
        }

        // 2. Shading objects
        let mut sh_entries = String::new();
        for (name, spec) in &page.shadings {
            let sh_dict = match spec {
                PdfShadingSpec::Axial {
                    x0,
                    y0,
                    x1,
                    y1,
                    stops,
                } => {
                    let func = write_gradient_function(stops);
                    format!(
                        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [{x0:.4} {y0:.4} {x1:.4} {y1:.4}] /Extend [true true] /Function {func} >>"
                    )
                }
                PdfShadingSpec::Radial {
                    x0,
                    y0,
                    r0,
                    x1,
                    y1,
                    r1,
                    stops,
                } => {
                    let func = write_gradient_function(stops);
                    format!(
                        "<< /ShadingType 3 /ColorSpace /DeviceRGB /Coords [{x0:.4} {y0:.4} {r0:.4} {x1:.4} {y1:.4} {r1:.4}] /Extend [true true] /Function {func} >>"
                    )
                }
            };
            let sh_id = writer.push(sh_dict.into_bytes());
            let _ = write!(sh_entries, " /{name} {sh_id} 0 R");
        }

        // 3. Image XObjects (RGB + optional SMask)
        let mut im_entries = String::new();
        for (name, img) in &page.images {
            let px_count = (img.width as usize).saturating_mul(img.height as usize);
            let mut rgb = Vec::with_capacity(px_count * 3);
            let mut alpha = Vec::with_capacity(px_count);
            let mut has_transparency = false;
            for chunk in img.rgba.as_chunks::<4>().0 {
                rgb.push(chunk[0]);
                rgb.push(chunk[1]);
                rgb.push(chunk[2]);
                alpha.push(chunk[3]);
                if chunk[3] < 255 {
                    has_transparency = true;
                }
            }

            let smask_ref = if has_transparency {
                let smask_dict = format!(
                    "/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceGray /BitsPerComponent 8 ",
                    img.width, img.height
                );
                let smask_id = writer.push(make_stream_object(&smask_dict, &alpha, compress));
                format!("/SMask {smask_id} 0 R ")
            } else {
                String::new()
            };

            let img_dict = format!(
                "/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 {smask_ref}",
                img.width, img.height
            );
            let im_id = writer.push(make_stream_object(&img_dict, &rgb, compress));
            let _ = write!(im_entries, " /{name} {im_id} 0 R");
        }

        // 4. Page content stream
        let content_id = writer.push(make_stream_object("", page.content.as_bytes(), compress));

        // 5. Resources dictionary
        let mut resources = String::from("<<");
        if page.uses_helvetica || page.uses_courier {
            resources.push_str(" /Font <<");
            if let Some(fid) = helvetica_id
                && page.uses_helvetica
            {
                let _ = write!(resources, " /F1 {fid} 0 R");
            }
            if let Some(fid) = courier_id
                && page.uses_courier
            {
                let _ = write!(resources, " /F2 {fid} 0 R");
            }
            resources.push_str(" >>");
        }
        if !gs_entries.is_empty() {
            let _ = write!(resources, " /ExtGState <<{gs_entries} >>");
        }
        if !sh_entries.is_empty() {
            let _ = write!(resources, " /Shading <<{sh_entries} >>");
        }
        if !im_entries.is_empty() {
            let _ = write!(resources, " /XObject <<{im_entries} >>");
        }
        resources.push_str(" >>");

        let mut page_dict = String::new();
        let _ = write!(
            page_dict,
            "<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 "
        );
        fmt_num(&mut page_dict, page.width_pt);
        page_dict.push(' ');
        fmt_num(&mut page_dict, page.height_pt);
        let _ = write!(
            page_dict,
            "] /Resources {resources} /Contents {content_id} 0 R >>"
        );
        let page_id = writer.push(page_dict.into_bytes());
        page_ids.push(page_id);
    }

    // Pages tree
    let mut kids = String::from("[");
    for pid in &page_ids {
        let _ = write!(kids, " {pid} 0 R");
    }
    kids.push_str(" ]");
    let pages_dict = format!("<< /Type /Pages /Kids {kids} /Count {} >>", page_ids.len());
    writer.set(pages_id, pages_dict.into_bytes());

    // Catalog
    let catalog_dict = format!("<< /Type /Catalog /Pages {pages_id} 0 R >>");
    writer.set(catalog_id, catalog_dict.into_bytes());

    // Optional Info dictionary
    let mut info_fields = String::new();
    if let Some(ref title) = metadata.title {
        let _ = write!(info_fields, " /Title {}", encode_pdf_text_string(title));
    }
    if let Some(ref author) = metadata.author {
        let _ = write!(info_fields, " /Author {}", encode_pdf_text_string(author));
    }
    if let Some(ref subject) = metadata.subject {
        let _ = write!(info_fields, " /Subject {}", encode_pdf_text_string(subject));
    }
    if let Some(ref creator) = metadata.creator {
        let _ = write!(info_fields, " /Creator {}", encode_pdf_text_string(creator));
    }
    let _ = write!(
        info_fields,
        " /Producer {}",
        encode_pdf_text_string("Lumina Engine Vector PDF Exporter")
    );
    let info_id = Some(writer.push(format!("<<{info_fields} >>").into_bytes()));

    writer.finish(catalog_id, info_id)
}
