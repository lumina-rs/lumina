//! Pure-Rust, zero-GPU vector PDF 1.7 exporter (`pdf` feature).
//!
//! Walks any laid-out [`ViewTree`] (or builds and lays out a [`View`] on the
//! fly) and emits resolution-independent PDF 1.7 vector geometry, gradients,
//! borders, clipping paths, inline images, and crisp vector glyph outlines with
//! an optional searchable/copyable text layer.
//!
//! Because export runs purely on the CPU with `unsafe_code = "forbid"` and zero
//! native libraries, it works identically across desktop, mobile, headless CI
//! pipelines, and `wasm32-unknown-unknown` web builds.
//!
//! # Quick Start
//!
//! ```ignore
//! use lumina::{Color, Style, View, pdf::{PdfExportOptions, export_view}};
//!
//! let view = View::new()
//!     .style(Style::new().size(400.0, 200.0).background(Color::WHITE))
//!     .child(View::new().text("Invoice #1042").text_color(Color::BLACK));
//!
//! let bytes = export_view(view, 400.0, 200.0, &PdfExportOptions::default())?;
//! std::fs::write("invoice.pdf", bytes)?;
//! ```

mod geometry;
mod text;
mod writer;

use std::fmt::Write as _;

use crate::api::{Color, View};
use crate::backend::buffers::RenderLayer;
use crate::layout::{ClippedQuadGroup, InteractionContext, LayoutError, PositionedText, ViewTree};

use self::geometry::{InlineImageStore, emit_clip_rect, emit_clip_region, emit_quad, set_fill_rgb};
use self::writer::{PageBuilder, fmt_num, serialize_document};

#[cfg(feature = "text")]
use crate::text::TextRenderer;

/// Standard CSS logical pixel to PDF point ratio (`72 pt/in ÷ 96 px/in`).
pub const DEFAULT_PDF_SCALE: f32 = 0.75;

/// Errors returned while generating or writing a vector PDF document.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PdfExportError {
    /// [`PdfDocument::finish`] was called before adding any pages.
    #[error("PDF document contains no pages")]
    EmptyDocument,
    /// Page width or height is non-positive or non-finite.
    #[error("invalid PDF page size: {width_pt} x {height_pt} pt")]
    InvalidPageSize {
        /// Page width in PDF points.
        width_pt: f32,
        /// Page height in PDF points.
        height_pt: f32,
    },
    /// Scale factor (`points per logical pixel`) is non-positive or non-finite.
    #[error("invalid PDF scale factor: {0} (must be finite and > 0)")]
    InvalidScale(f32),
    /// Laying out a [`View`] into a [`ViewTree`] failed.
    #[error("layout failed during PDF export: {0}")]
    Layout(#[from] LayoutError),
    /// Writing the serialized PDF bytes to disk failed.
    #[cfg(not(target_arch = "wasm32"))]
    #[error("failed to write PDF file: {0}")]
    Io(#[from] std::io::Error),
}

/// Physical PDF page dimensions (in PDF points, `72 pt = 1 inch`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum PdfPageSize {
    /// Sizes each page automatically to fit the exported [`ViewTree`]'s root
    /// bounds at [`PdfExportOptions::scale`] plus [`PdfExportOptions::margins`].
    #[default]
    Auto,
    /// US Letter (`8.5 × 11 in` = `612 × 792 pt`).
    Letter,
    /// ISO A4 (`210 × 297 mm` = `595.2756 × 841.8898 pt`).
    A4,
    /// US Legal (`8.5 × 14 in` = `612 × 1008 pt`).
    Legal,
    /// Custom dimensions in PDF points (`72 pt = 1 inch`).
    Custom {
        /// Page width in points.
        width_pt: f32,
        /// Page height in points.
        height_pt: f32,
    },
}

impl PdfPageSize {
    /// Returns the landscape orientation of this page size (`Auto` stays `Auto`).
    #[must_use]
    pub const fn landscape(self) -> Self {
        match self {
            Self::Auto => Self::Auto,
            Self::Letter => Self::Custom {
                width_pt: 792.0,
                height_pt: 612.0,
            },
            Self::A4 => Self::Custom {
                width_pt: 841.8898,
                height_pt: 595.2756,
            },
            Self::Legal => Self::Custom {
                width_pt: 1008.0,
                height_pt: 612.0,
            },
            Self::Custom {
                width_pt,
                height_pt,
            } => {
                if width_pt >= height_pt {
                    Self::Custom {
                        width_pt,
                        height_pt,
                    }
                } else {
                    Self::Custom {
                        width_pt: height_pt,
                        height_pt: width_pt,
                    }
                }
            }
        }
    }

    /// Resolves `(width_pt, height_pt)` for a content box of `(content_w_px, content_h_px)`.
    pub fn dimensions_pt(
        self,
        content_w_px: f32,
        content_h_px: f32,
        scale: f32,
        margins: PdfMargins,
    ) -> (f32, f32) {
        match self {
            Self::Auto => (
                (content_w_px * scale + margins.left + margins.right).max(1.0),
                (content_h_px * scale + margins.top + margins.bottom).max(1.0),
            ),
            Self::Letter => (612.0, 792.0),
            Self::A4 => (595.2756, 841.8898),
            Self::Legal => (612.0, 1008.0),
            Self::Custom {
                width_pt,
                height_pt,
            } => (width_pt, height_pt),
        }
    }
}

/// Page margins in PDF points (`72 pt = 1 inch`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct PdfMargins {
    /// Top margin in points.
    pub top: f32,
    /// Right margin in points.
    pub right: f32,
    /// Bottom margin in points.
    pub bottom: f32,
    /// Left margin in points.
    pub left: f32,
}

impl PdfMargins {
    /// Zero margins on all four sides.
    pub const fn none() -> Self {
        Self {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }
    }

    /// Uniform margins on all four sides (e.g. `36.0` for 0.5 inch).
    pub const fn uniform(pt: f32) -> Self {
        Self {
            top: pt,
            right: pt,
            bottom: pt,
            left: pt,
        }
    }

    /// Symmetric vertical (`top`/`bottom`) and horizontal (`left`/`right`) margins.
    pub const fn symmetric(vertical_pt: f32, horizontal_pt: f32) -> Self {
        Self {
            top: vertical_pt,
            right: horizontal_pt,
            bottom: vertical_pt,
            left: horizontal_pt,
        }
    }

    /// Builds margins by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of these margins by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

/// How exported content fits inside the printable area of a PDF page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum PdfFitMode {
    /// Renders at exact `scale` points per logical pixel anchored at the top-left margin.
    #[default]
    ActualSize,
    /// Uniformly scales content to fit inside the printable area, centered.
    FitToPage,
    /// Uniformly scales content to match the printable width, anchored at top-left.
    FillWidth,
}

/// Document-level PDF `/Info` metadata dictionary fields.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PdfMetadata {
    /// Document title shown in viewer titlebars.
    pub title: Option<String>,
    /// Document author.
    pub author: Option<String>,
    /// Document subject / description.
    pub subject: Option<String>,
    /// Creating application name (defaults to `"Lumina"`).
    pub creator: Option<String>,
}

impl Default for PdfMetadata {
    fn default() -> Self {
        Self {
            title: None,
            author: None,
            subject: None,
            creator: Some("Lumina".to_string()),
        }
    }
}

impl PdfMetadata {
    /// Creates default metadata with `creator = Some("Lumina")`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds metadata by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this metadata by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

/// Configuration for vector PDF export.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PdfExportOptions {
    /// Target page dimensions (default: [`PdfPageSize::Auto`]).
    pub page_size: PdfPageSize,
    /// Page margins in points (default: `0` on all sides).
    pub margins: PdfMargins,
    /// Content scaling mode within the printable area (default: [`PdfFitMode::ActualSize`]).
    pub fit_mode: PdfFitMode,
    /// Points per logical pixel when [`PdfFitMode::ActualSize`] is active
    /// (default: [`DEFAULT_PDF_SCALE`] = `0.75`, mapping CSS 96 DPI to 72 pt/in).
    pub scale: f32,
    /// Optional solid page background color painted behind the scene.
    pub background: Option<Color>,
    /// Compress PDF content and image streams with `FlateDecode` (default: `true`).
    pub compress: bool,
    /// Emit an aligned invisible (`3 Tr`) text layer alongside vector glyph
    /// outlines so Cmd+F search and text copy work in PDF viewers (default: `true`).
    pub searchable_text: bool,
    /// Document metadata embedded in the PDF `/Info` dictionary.
    pub metadata: PdfMetadata,
}

impl Default for PdfExportOptions {
    fn default() -> Self {
        Self {
            page_size: PdfPageSize::Auto,
            margins: PdfMargins::none(),
            fit_mode: PdfFitMode::ActualSize,
            scale: DEFAULT_PDF_SCALE,
            background: None,
            compress: true,
            searchable_text: true,
            metadata: PdfMetadata::default(),
        }
    }
}

impl PdfExportOptions {
    /// Creates default PDF export options.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds export options by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of these options by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

/// Multi-page pure-Rust vector PDF builder.
///
/// Construct with [`PdfDocument::new`], append one or more pages via
/// [`add_page_view_tree`](Self::add_page_view_tree),
/// [`add_page_view`](Self::add_page_view), or
/// [`add_paginated_view_tree`](Self::add_paginated_view_tree), and finalize
/// into PDF 1.7 bytes with [`finish`](Self::finish) or
/// [`write_to_file`](Self::write_to_file).
pub struct PdfDocument {
    options: PdfExportOptions,
    pages: Vec<PageBuilder>,
    #[cfg(feature = "text")]
    text_renderer: Option<TextRenderer>,
}

impl PdfDocument {
    /// Creates a new empty PDF document with `options`.
    pub fn new(options: PdfExportOptions) -> Self {
        Self {
            options,
            pages: Vec::new(),
            #[cfg(feature = "text")]
            text_renderer: None,
        }
    }

    /// Creates a new empty PDF document with [`PdfExportOptions::default`].
    pub fn with_default_options() -> Self {
        Self::new(PdfExportOptions::default())
    }

    /// Supplies a custom [`TextRenderer`] (for apps that loaded custom font
    /// bytes at runtime).
    #[cfg(feature = "text")]
    #[must_use]
    pub fn with_text_renderer(mut self, renderer: TextRenderer) -> Self {
        self.text_renderer = Some(renderer);
        self
    }

    /// Returns the number of pages currently added to this document.
    #[inline]
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    #[cfg(feature = "text")]
    fn text_renderer_mut(&mut self) -> &mut TextRenderer {
        self.text_renderer.get_or_insert_with(TextRenderer::new)
    }

    /// Appends one PDF page rendered from an already laid-out [`ViewTree`].
    pub fn add_page_view_tree(&mut self, tree: &ViewTree) -> Result<&mut Self, PdfExportError> {
        let scale = self.options.scale;
        if !scale.is_finite() || scale <= 0.0 {
            return Err(PdfExportError::InvalidScale(scale));
        }

        let root_bounds = tree.get_bounds(tree.root().id).unwrap_or_default();
        let content_w = root_bounds.width.max(1.0);
        let content_h = root_bounds.height.max(1.0);

        let margins = sanitize_margins(self.options.margins);
        let (page_w, page_h) = self
            .options
            .page_size
            .dimensions_pt(content_w, content_h, scale, margins);
        validate_page_size(page_w, page_h)?;

        let printable_w = (page_w - margins.left - margins.right).max(1.0);
        let printable_h = (page_h - margins.top - margins.bottom).max(1.0);

        let (eff_scale, offset_x_pt, offset_y_pt) = match self.options.fit_mode {
            PdfFitMode::ActualSize => (scale, margins.left, margins.top),
            PdfFitMode::FitToPage => {
                let s = (printable_w / content_w).min(printable_h / content_h);
                let ox = margins.left + (printable_w - content_w * s) * 0.5;
                let oy = margins.top + (printable_h - content_h * s) * 0.5;
                (s, ox, oy)
            }
            PdfFitMode::FillWidth => {
                let s = printable_w / content_w;
                (s, margins.left, margins.top)
            }
        };

        let idle = InteractionContext::new();
        let scene = tree.generate_clipped_scene_uncached(&idle, 1.0);
        let inline_images = InlineImageStore::collect(tree);

        let mut page = PageBuilder::new(page_w, page_h);
        paint_page_background(&mut page, self.options.background);

        // Map Lumina Y-down logical coordinates (origin = root_bounds top-left)
        // onto PDF Y-up page coordinates inside the margins.
        page.content.push_str("q\n");
        let tx = offset_x_pt - root_bounds.x * eff_scale;
        let ty = page_h - offset_y_pt + root_bounds.y * eff_scale;
        for v in [eff_scale, 0.0, 0.0, -eff_scale, tx, ty] {
            fmt_num(&mut page.content, v);
            page.content.push(' ');
        }
        page.content.push_str("cm\n");

        self.emit_scene_to_page(&mut page, &scene.quad_groups, &scene.text, &inline_images);
        page.content.push_str("Q\n");

        self.pages.push(page);
        Ok(self)
    }

    /// Builds a [`ViewTree`] from `view`, lays it out at `(width, height)`
    /// (shaping text automatically when the `text` feature is enabled), and
    /// appends it as a page.
    pub fn add_page_view(
        &mut self,
        view: View,
        width: f32,
        height: f32,
    ) -> Result<&mut Self, PdfExportError> {
        let mut tree = ViewTree::new(view)?;
        #[cfg(feature = "text")]
        {
            let renderer = self.text_renderer_mut();
            tree.compute_layout_with_text(width, height, renderer)?;
        }
        #[cfg(not(feature = "text"))]
        {
            tree.compute_layout(width, height)?;
        }
        self.add_page_view_tree(&tree)
    }

    /// Slices a tall laid-out [`ViewTree`] vertically across multiple pages of
    /// `page_size` with `margins`, scaling content to match the printable width
    /// and clipping each page cleanly to its vertical slice.
    pub fn add_paginated_view_tree(
        &mut self,
        tree: &ViewTree,
        page_size: PdfPageSize,
        margins: PdfMargins,
    ) -> Result<&mut Self, PdfExportError> {
        let margins = sanitize_margins(margins);
        let root_bounds = tree.get_bounds(tree.root().id).unwrap_or_default();
        let content_w = root_bounds.width.max(1.0);
        let content_h = root_bounds.height.max(1.0);

        let effective_size = match page_size {
            PdfPageSize::Auto => PdfPageSize::Letter,
            other => other,
        };
        let (page_w, page_h) =
            effective_size.dimensions_pt(content_w, content_h, self.options.scale, margins);
        validate_page_size(page_w, page_h)?;

        let printable_w = (page_w - margins.left - margins.right).max(1.0);
        let printable_h = (page_h - margins.top - margins.bottom).max(1.0);

        let eff_scale = printable_w / content_w;
        let slice_h_px = (printable_h / eff_scale).max(1.0);
        let page_count = ((content_h / slice_h_px).ceil() as usize).max(1);

        let idle = InteractionContext::new();
        let scene = tree.generate_clipped_scene_uncached(&idle, 1.0);
        let inline_images = InlineImageStore::collect(tree);

        for page_idx in 0..page_count {
            let slice_top_px = root_bounds.y + page_idx as f32 * slice_h_px;
            let mut page = PageBuilder::new(page_w, page_h);
            paint_page_background(&mut page, self.options.background);

            // Clip strictly to the printable area in PDF page coordinates.
            page.content.push_str("q\n");
            fmt_num(&mut page.content, margins.left);
            page.content.push(' ');
            fmt_num(&mut page.content, margins.bottom);
            page.content.push(' ');
            fmt_num(&mut page.content, printable_w);
            page.content.push(' ');
            fmt_num(&mut page.content, printable_h);
            page.content.push_str(" re W n\n");

            // Map slice_top_px -> top of printable area.
            let tx = margins.left - root_bounds.x * eff_scale;
            let ty = page_h - margins.top + slice_top_px * eff_scale;
            for v in [eff_scale, 0.0, 0.0, -eff_scale, tx, ty] {
                fmt_num(&mut page.content, v);
                page.content.push(' ');
            }
            page.content.push_str("cm\n");

            self.emit_scene_to_page(&mut page, &scene.quad_groups, &scene.text, &inline_images);
            page.content.push_str("Q\n");
            self.pages.push(page);
        }

        Ok(self)
    }

    /// Serializes all added pages into a valid PDF 1.7 byte buffer.
    pub fn finish(self) -> Result<Vec<u8>, PdfExportError> {
        if self.pages.is_empty() {
            return Err(PdfExportError::EmptyDocument);
        }
        Ok(serialize_document(
            &self.pages,
            &self.options.metadata,
            self.options.compress,
        ))
    }

    /// Serializes and writes the PDF document to `path`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn write_to_file(self, path: impl AsRef<std::path::Path>) -> Result<(), PdfExportError> {
        let bytes = self.finish()?;
        std::fs::write(path, bytes)?;
        Ok(())
    }

    fn emit_scene_to_page(
        &mut self,
        page: &mut PageBuilder,
        quad_groups: &[ClippedQuadGroup],
        text_items: &[PositionedText],
        inline_images: &InlineImageStore,
    ) {
        enum DrawItem<'a> {
            QuadGroup(&'a ClippedQuadGroup),
            Text(&'a PositionedText),
        }

        let layer_rank = |layer: RenderLayer| -> u8 {
            match layer {
                RenderLayer::Background => 0,
                RenderLayer::Foreground => 1,
                RenderLayer::Overlay => 2,
            }
        };

        type DrawSortKey = (u8, u32, i32, u8, usize);
        let mut items: Vec<(DrawSortKey, DrawItem<'_>)> =
            Vec::with_capacity(quad_groups.len() + text_items.len());

        for (idx, group) in quad_groups.iter().enumerate() {
            if group.quads.is_empty() {
                continue;
            }
            let phase = match group.overlay_index {
                None => 0u32,
                Some(i) => (i as u32).saturating_add(1),
            };
            let min_layer = group
                .quads
                .iter()
                .map(|q| layer_rank(q.render_layer))
                .min()
                .unwrap_or(0);
            let min_z = group
                .quads
                .iter()
                .map(|q| (q.position[2] * 100.0).round() as i32)
                .min()
                .unwrap_or(0);
            items.push((
                (min_layer, phase, min_z, 0, idx),
                DrawItem::QuadGroup(group),
            ));
        }

        for (idx, t) in text_items.iter().enumerate() {
            let lr = layer_rank(t.render_layer);
            let z = (t.z_index * 100.0).round() as i32;
            // Text at the same z paints above its container quad (`kind = 1`).
            items.push(((lr, 0, z, 1, idx), DrawItem::Text(t)));
        }

        items.sort_by_key(|(k, _)| *k);

        let searchable = self.options.searchable_text;
        for (_, item) in items {
            match item {
                DrawItem::QuadGroup(group) => {
                    let has_clip = group.clip_rect.is_some() || !group.clip_shapes.is_empty();
                    if has_clip {
                        page.content.push_str("q\n");
                        if let Some(rect) = group.clip_rect {
                            emit_clip_rect(&mut page.content, rect);
                        }
                        for clip_shape in &group.clip_shapes {
                            emit_clip_region(&mut page.content, clip_shape);
                        }
                    }

                    let mut sorted_quads: Vec<usize> = (0..group.quads.len()).collect();
                    sorted_quads.sort_by(|&a, &b| {
                        group.quads[a].position[2].total_cmp(&group.quads[b].position[2])
                    });
                    for qi in sorted_quads {
                        emit_quad(page, &group.quads[qi], inline_images);
                    }

                    if has_clip {
                        page.content.push_str("Q\n");
                    }
                }
                DrawItem::Text(t) => {
                    #[cfg(feature = "text")]
                    {
                        let renderer = self.text_renderer_mut();
                        self::text::emit_positioned_text(page, t, renderer, searchable);
                    }
                    #[cfg(not(feature = "text"))]
                    {
                        let _ = searchable;
                        self::text::emit_positioned_text_fallback(page, t);
                    }
                }
            }
        }
    }
}

fn sanitize_margins(m: PdfMargins) -> PdfMargins {
    PdfMargins {
        top: if m.top.is_finite() {
            m.top.max(0.0)
        } else {
            0.0
        },
        right: if m.right.is_finite() {
            m.right.max(0.0)
        } else {
            0.0
        },
        bottom: if m.bottom.is_finite() {
            m.bottom.max(0.0)
        } else {
            0.0
        },
        left: if m.left.is_finite() {
            m.left.max(0.0)
        } else {
            0.0
        },
    }
}

fn validate_page_size(width_pt: f32, height_pt: f32) -> Result<(), PdfExportError> {
    if !width_pt.is_finite() || !height_pt.is_finite() || width_pt <= 0.0 || height_pt <= 0.0 {
        return Err(PdfExportError::InvalidPageSize {
            width_pt,
            height_pt,
        });
    }
    Ok(())
}

fn paint_page_background(page: &mut PageBuilder, background: Option<Color>) {
    if let Some(bg) = background {
        let srgba = bg.to_srgba();
        if srgba[3] > 0.001 {
            page.content.push_str("q\n");
            set_fill_rgb(&mut page.content, [srgba[0], srgba[1], srgba[2]]);
            let _ = write!(page.content, "0 0 ");
            fmt_num(&mut page.content, page.width_pt);
            page.content.push(' ');
            fmt_num(&mut page.content, page.height_pt);
            page.content.push_str(" re f\nQ\n");
        }
    }
}

/// Exports a laid-out [`ViewTree`] to a single-page PDF 1.7 byte buffer.
pub fn export_view_tree(
    tree: &ViewTree,
    options: &PdfExportOptions,
) -> Result<Vec<u8>, PdfExportError> {
    let mut doc = PdfDocument::new(options.clone());
    doc.add_page_view_tree(tree)?;
    doc.finish()
}

/// Lays out `view` at `(width, height)` and exports it to a single-page PDF 1.7
/// byte buffer.
pub fn export_view(
    view: View,
    width: f32,
    height: f32,
    options: &PdfExportOptions,
) -> Result<Vec<u8>, PdfExportError> {
    let mut doc = PdfDocument::new(options.clone());
    doc.add_page_view(view, width, height)?;
    doc.finish()
}

/// Exports a laid-out [`ViewTree`] and writes the resulting PDF 1.7 file to `path`.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_view_tree_to_pdf(
    tree: &ViewTree,
    path: impl AsRef<std::path::Path>,
    options: &PdfExportOptions,
) -> Result<(), PdfExportError> {
    let mut doc = PdfDocument::new(options.clone());
    doc.add_page_view_tree(tree)?;
    doc.write_to_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::design::{Radius, Space};
    use crate::api::{
        BlendMode, CapStyle, FillRule, FontFeatures, FontVariations, Overflow, PathStroke, Shape,
        StrokePattern, Style, VectorPath, View,
    };
    use crate::backend::gradients::Gradient;
    use std::f32::consts::TAU;

    fn assert_valid_pdf_structure(bytes: &[u8]) {
        assert!(bytes.starts_with(b"%PDF-1.7\n"), "missing PDF 1.7 header");
        let text = String::from_utf8_lossy(bytes);
        assert!(text.contains("xref\n"), "missing xref table");
        assert!(text.contains("trailer\n"), "missing trailer");
        assert!(text.contains("startxref\n"), "missing startxref");
        assert!(text.ends_with("%%EOF\n"), "missing %%EOF terminator");

        // Verify startxref actually points to `xref\n`.
        let startxref_pos = text.rfind("startxref\n").expect("startxref");
        let after = &text[startxref_pos + "startxref\n".len()..];
        let offset_str = after.lines().next().expect("xref offset line").trim();
        let offset: usize = offset_str.parse().expect("numeric xref offset");
        assert_eq!(
            &bytes[offset..offset + 5],
            b"xref\n",
            "startxref offset does not point to xref table"
        );
    }

    #[test]
    fn empty_document_returns_error() {
        let doc = PdfDocument::with_default_options();
        assert!(matches!(doc.finish(), Err(PdfExportError::EmptyDocument)));
    }

    #[test]
    fn invalid_scale_and_page_size_return_errors() {
        let make_root = || View::new().style(Style::new().size(100.0, 100.0));
        let bad_scale = PdfExportOptions::build(|o| o.scale = 0.0);
        assert!(matches!(
            export_view(make_root(), 100.0, 100.0, &bad_scale),
            Err(PdfExportError::InvalidScale(_))
        ));

        let bad_size = PdfExportOptions::build(|o| {
            o.page_size = PdfPageSize::Custom {
                width_pt: -10.0,
                height_pt: 100.0,
            };
        });
        assert!(matches!(
            export_view(make_root(), 100.0, 100.0, &bad_size),
            Err(PdfExportError::InvalidPageSize { .. })
        ));
    }

    #[test]
    fn exports_all_vector_shapes_gradients_borders_and_text() {
        let make_root = || {
            let vpath = VectorPath::from_svg_d("M 0.1 0.8 Q 0.5 0.1 0.9 0.8 Z")
                .expect("svg d")
                .build_fill(FillRule::NonZero)
                .expect("path fill");
            let stroked_path = VectorPath::from_svg_d("M 0.1 0.5 Q 0.5 0.1 0.9 0.5")
                .expect("svg stroke")
                .build_stroke(PathStroke::new(2.0).cap(CapStyle::Round))
                .expect("path stroke");

            let linear_grad = Gradient::linear(45.0)
                .stop(Color::rgb(30, 64, 175), 0.0)
                .stop(Color::rgb(124, 58, 237), 0.5)
                .stop(Color::rgb(236, 72, 153), 1.0)
                .build();
            let radial_grad = Gradient::radial()
                .center(0.5, 0.5)
                .radius(0.5, 0.5)
                .stop(Color::rgb(255, 255, 255), 0.0)
                .stop(Color::rgb(14, 165, 233), 1.0)
                .build();

            View::new()
                .style(
                    Style::new()
                        .column()
                        .size(640.0, 480.0)
                        .padding(Space::Lg)
                        .gap(Space::Md)
                        .background(Color::rgb(248, 250, 252)),
                )
                .child(
                    View::new()
                        .text("Lumina Vector PDF Report — $1,234.56")
                        .font_size(22.0)
                        .font_features(FontFeatures::new().tabular_figures())
                        .font_variations(FontVariations::new().weight(600.0))
                        .text_color(Color::rgb(15, 23, 42)),
                )
                .child(
                    View::new().style(
                        Style::new()
                            .size(200.0, 60.0)
                            .corner_radius(Radius::Lg)
                            .inline_gradient(linear_grad)
                            .border(2.0, Color::rgb(15, 23, 42))
                            .shadow(8.0, Color::rgba(0, 0, 0, 60), [0.0, 4.0]),
                    ),
                )
                .child(
                    View::new()
                        .style(Style::new().row().gap(Space::Md).overflow(Overflow::Hidden))
                        .child(
                            View::new().style(
                                Style::new()
                                    .size(64.0, 64.0)
                                    .shape(Shape::Ellipse)
                                    .inline_gradient(radial_grad)
                                    .blend_mode(BlendMode::Multiply),
                            ),
                        )
                        .child(
                            View::new().style(
                                Style::new()
                                    .size(64.0, 64.0)
                                    .shape(Shape::hexagon())
                                    .background(Color::rgb(16, 185, 129))
                                    .border_top(2.0, Color::rgb(6, 95, 70))
                                    .border_bottom(3.0, Color::rgb(4, 120, 87)),
                            ),
                        )
                        .child(
                            View::new().style(
                                Style::new()
                                    .size(64.0, 64.0)
                                    .shape(Shape::arc(0.0, 0.75 * TAU, 0.65, 1.0))
                                    .background(Color::rgb(245, 158, 11)),
                            ),
                        )
                        .child(
                            View::new().style(
                                Style::new()
                                    .size(64.0, 64.0)
                                    .shape(Shape::path(vpath))
                                    .background(Color::rgb(99, 102, 241)),
                            ),
                        )
                        .child(
                            View::new().style(
                                Style::new()
                                    .size(64.0, 64.0)
                                    .shape(Shape::path(stroked_path))
                                    .background(Color::rgb(239, 68, 68)),
                            ),
                        )
                        .child(
                            View::new().style(
                                Style::new()
                                    .size(64.0, 24.0)
                                    .shape(
                                        Shape::line((0.0, 0.5), (1.0, 0.5), CapStyle::Round)
                                            .thickness(2.0),
                                    )
                                    .stroke_pattern(StrokePattern::dashed(4.0, 2.0))
                                    .background(Color::rgb(51, 65, 85)),
                            ),
                        ),
                )
        };

        // Uncompressed so we can inspect PDF operators directly.
        let opts_raw = PdfExportOptions::build(|o| {
            o.page_size = PdfPageSize::Letter;
            o.margins = PdfMargins::uniform(36.0);
            o.fit_mode = PdfFitMode::FitToPage;
            o.background = Some(Color::WHITE);
            o.compress = false;
            o.metadata = PdfMetadata::build(|m| {
                m.title = Some("Lumina Test Report — Café".to_string());
                m.author = Some("Lumina QA".to_string());
            });
        });

        let raw_bytes = export_view(make_root(), 640.0, 480.0, &opts_raw).expect("export raw PDF");
        assert_valid_pdf_structure(&raw_bytes);
        let raw_str = String::from_utf8_lossy(&raw_bytes);
        assert!(raw_str.contains("/MediaBox [0 0 612 792]"));
        assert!(raw_str.contains("/ShadingType 2"));
        assert!(raw_str.contains("/ShadingType 3"));
        assert!(raw_str.contains("/BM /Multiply"));
        #[cfg(feature = "text")]
        assert!(raw_str.contains("3 Tr"), "searchable text layer expected");
        #[cfg(not(feature = "text"))]
        assert!(
            raw_str.contains("Tj"),
            "fallback PDF text operator expected"
        );
        assert!(
            raw_str.contains("/Title <FEFF"),
            "Unicode title must use UTF-16BE BOM"
        );

        // Compressed must be valid and strictly smaller than uncompressed.
        let opts_compressed = opts_raw.with(|o| o.compress = true);
        let comp_bytes =
            export_view(make_root(), 640.0, 480.0, &opts_compressed).expect("export compressed");
        assert_valid_pdf_structure(&comp_bytes);
        assert!(
            comp_bytes.len() < raw_bytes.len(),
            "FlateDecode compressed PDF ({}) should be smaller than raw ({})",
            comp_bytes.len(),
            raw_bytes.len()
        );
    }

    #[test]
    fn pagination_splits_tall_view_tree_into_multiple_pages() {
        let mut root = View::new().style(
            Style::new()
                .column()
                .width(600.0)
                .height(2200.0)
                .background(Color::WHITE),
        );
        for i in 0..10 {
            root = root.child(
                View::new()
                    .style(
                        Style::new()
                            .width(560.0)
                            .height(200.0)
                            .background(Color::rgb(226, 232, 240)),
                    )
                    .child(
                        View::new()
                            .text(format!("Section {}", i + 1))
                            .text_color(Color::BLACK),
                    ),
            );
        }

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(600.0, 2200.0).expect("layout");

        let mut doc = PdfDocument::new(PdfExportOptions::build(|o| o.compress = false));
        doc.add_paginated_view_tree(&tree, PdfPageSize::A4, PdfMargins::uniform(36.0))
            .expect("paginate");
        assert!(
            doc.page_count() >= 3,
            "2200px tall view at A4 printable width must produce >= 3 pages, got {}",
            doc.page_count()
        );
        let bytes = doc.finish().expect("finish");
        assert_valid_pdf_structure(&bytes);
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains(&format!("/Count {}", 3)) || text.contains("/Count 3"));
    }

    #[test]
    fn landscape_and_multi_page_document_work() {
        let a4_land = PdfPageSize::A4.landscape();
        let (w, h) = a4_land.dimensions_pt(100.0, 100.0, 0.75, PdfMargins::none());
        assert!(w > h);

        let mut doc = PdfDocument::new(PdfExportOptions::build(|o| {
            o.page_size = a4_land;
            o.compress = false;
        }));
        let p1 = View::new().style(
            Style::new()
                .size(200.0, 100.0)
                .background(Color::rgb(240, 240, 240)),
        );
        let p2 = View::new().style(
            Style::new()
                .size(200.0, 100.0)
                .background(Color::rgb(220, 230, 240)),
        );
        doc.add_page_view(p1, 200.0, 100.0).expect("page 1");
        doc.add_page_view(p2, 200.0, 100.0).expect("page 2");
        assert_eq!(doc.page_count(), 2);

        let bytes = doc.finish().expect("finish");
        assert_valid_pdf_structure(&bytes);
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Count 2"));
    }

    #[test]
    fn svg_raster_dim_clamps_to_max_pdf_svg_raster_dim() {
        assert_eq!(geometry::clamp_pdf_svg_raster_dim(0.0), 2);
        assert_eq!(geometry::clamp_pdf_svg_raster_dim(100.0), 200);
        assert_eq!(
            geometry::clamp_pdf_svg_raster_dim(50_000.0),
            geometry::MAX_PDF_SVG_RASTER_DIM as u32
        );
    }

    #[cfg(feature = "serde")]
    #[test]
    fn font_variations_serde_roundtrip() {
        let vars = FontVariations::new().weight(560.0).width(92.5).slant(-8.0);
        let json = serde_json::to_string(&vars).expect("serialize");
        let back: FontVariations = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.as_slice().len(), 3);
        assert!(back.contains_tag(b"wght"));
        assert!(back.contains_tag(b"wdth"));
        assert!(back.contains_tag(b"slnt"));
    }
}
