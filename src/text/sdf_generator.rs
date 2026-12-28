//! SDF glyph generation from fonts.
//!
//! This module bridges Lumina's font blobs with `fontdf`'s MTSDF generation via
//! `skrifa`:
//! - Font data extraction from Lumina's font collection (`Blob<u8>`)
//! - Glyph outline extraction via `skrifa` (`fontdf::SkrifaFontSource`, with
//!   variable-font axis coordinates supported via `skrifa::instance::LocationRef`)
//! - MTSDF generation via `fontdf`
//!
//! # Architecture
//!
//! ```text
//! parley / fontique (FontContext)
//!       ↓ Blob<u8> (shared immutable bytes) + face index + normalized coords
//! skrifa::FontRef → fontdf::SkrifaFontSource
//!       ↓
//! fontdf::MsdfGenerator::generate_glyph() → MTSDF bitmap + plane_bounds
//!       ↓
//! SdfAtlas (GPU texture)
//! ```

#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
use std::sync::OnceLock;

use fontdf::{
    CubicSegment, DistanceFieldFormat, EdgeSegment, FontSource, LineSegment, MsdfGenerator,
    PlaneBounds, Point2, QuadraticSegment, Shape, SkrifaFontSource,
};
use skrifa::instance::{LocationRef, NormalizedCoord as SkrifaCoord, Size as SkrifaSize};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef as SkrifaFontRef, GlyphId as SkrifaGlyphId, MetadataProvider};

/// Upper bound on worker threads spawned for the dedicated SDF glyph pool.
///
/// MTSDF generation is ALU-bound (~1.2 ms/glyph Latin, ~2.4–3.2 ms/glyph CJK)
/// and scales cleanly across cores (`benches/sdf_glyph.rs`), unlike image
/// decoding which saturates memory bandwidth at 4 threads. Capping at 16
/// keeps high-core-count servers from spawning excessive idle pools while
/// capturing desktop/workstation speedups.
#[cfg_attr(
    not(all(feature = "parallel", not(target_arch = "wasm32"))),
    allow(dead_code)
)]
pub(crate) const MAX_SDF_WORKERS: usize = 16;

/// Smallest batch size dispatched to the parallel SDF worker pool.
///
/// Measured in `benches/sdf_glyph.rs`: even a 2-glyph batch is faster in
/// parallel (`0.46 ms` vs `0.58 ms` serial on M4) because MTSDF generation
/// dominates rayon's microsecond dispatch cost; single-glyph misses skip the
/// pool.
#[cfg_attr(
    not(all(feature = "parallel", not(target_arch = "wasm32"))),
    allow(dead_code)
)]
const MIN_PARALLEL_SDF_BATCH: usize = 2;

/// Worker count for `cores` logical CPUs: returns `None` on single-core hosts
/// (and cgroup-constrained 1-CPU containers) so no worker pool is created and
/// generation stays serial; otherwise reserves one core for the render thread
/// and caps at [`MAX_SDF_WORKERS`].
#[cfg_attr(
    not(all(feature = "parallel", not(target_arch = "wasm32"))),
    allow(dead_code)
)]
pub(crate) fn sdf_worker_count_for(cores: usize) -> Option<usize> {
    if cores <= 1 {
        None
    } else {
        Some(cores.saturating_sub(1).min(MAX_SDF_WORKERS))
    }
}

/// Shared, immutable raw font file bytes (`Arc` clone from `fontique` blobs).
pub(crate) type SharedFontBytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// One glyph queued for batched MTSDF generation.
pub(crate) struct SdfGlyphRequest {
    /// Shared raw font file bytes (zero-copy `Arc` clone from font blobs).
    pub font_data: SharedFontBytes,
    /// Face index within the font file or TrueType Collection (`.ttc`).
    pub font_index: u32,
    /// Glyph ID to generate from that face.
    pub glyph_id: u16,
    /// Normalized F2Dot14 variable-font coordinates (empty for static fonts).
    pub normalized_coords: Vec<i16>,
}

/// Configuration for SDF glyph generation.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct SdfGeneratorConfig {
    /// Size to render glyphs at in the atlas (pixels).
    /// Larger = higher quality but more atlas space.
    pub glyph_size: u32,
    /// Distance field range (spread) in pixels.
    /// Larger = more room for effects but less precision.
    pub range: f32,
}

impl Default for SdfGeneratorConfig {
    fn default() -> Self {
        Self {
            glyph_size: 48,
            range: 4.0,
        }
    }
}

impl SdfGeneratorConfig {
    /// Builds an SDF generator configuration by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this SDF generator configuration by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

/// Glyph plane bounds in em units relative to the typographic origin (pen
/// position on the baseline, Y-up).
///
/// To position a glyph quad at render time in Y-down screen coordinates:
/// ```ignore
/// let x = pen_x + plane_bounds.left * font_size;
/// let y = baseline_y - plane_bounds.top * font_size;
/// let w = plane_bounds.width() * font_size;
/// let h = plane_bounds.height() * font_size;
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GlyphPlaneBounds {
    /// Left edge in em units from the pen origin.
    pub left: f32,
    /// Bottom edge in em units from the baseline (Y-up; descenders are negative).
    pub bottom: f32,
    /// Right edge in em units from the pen origin.
    pub right: f32,
    /// Top edge in em units from the baseline (Y-up).
    pub top: f32,
}

impl GlyphPlaneBounds {
    /// Creates glyph plane bounds in em units.
    #[inline]
    pub const fn new(left: f32, bottom: f32, right: f32, top: f32) -> Self {
        Self {
            left,
            bottom,
            right,
            top,
        }
    }

    /// Width in em units (`right - left`).
    #[inline]
    pub const fn width(&self) -> f32 {
        self.right - self.left
    }

    /// Height in em units (`top - bottom`).
    #[inline]
    pub const fn height(&self) -> f32 {
        self.top - self.bottom
    }

    #[inline]
    pub(crate) const fn from_fontdf(bounds: PlaneBounds) -> Self {
        Self {
            left: bounds.left,
            bottom: bounds.bottom,
            right: bounds.right,
            top: bounds.top,
        }
    }
}

/// Result of generating an SDF glyph.
#[non_exhaustive]
pub struct GeneratedSdfGlyph {
    /// MTSDF pixel data (RGBA8, 4 bytes per pixel)
    pub data: Vec<u8>,
    /// Width in pixels
    pub width: u32,
    /// Height in pixels
    pub height: u32,
    /// Glyph bounds in em units relative to typographic origin (pen position on baseline).
    ///
    /// To position the glyph at render time (Y-down screen coordinates):
    /// ```ignore
    /// let x = pen_x + plane_bounds.left * font_size;
    /// let y = baseline_y - plane_bounds.top * font_size;
    /// let w = plane_bounds.width() * font_size;
    /// let h = plane_bounds.height() * font_size;
    /// ```
    pub plane_bounds: GlyphPlaneBounds,
}

/// SDF glyph generator.
///
/// Wraps fontdf's MSDF generation with configuration appropriate for UI text
/// rendering, plus a lazily constructed dedicated rayon pool (under the
/// `parallel` feature on non-WASM targets) for multi-glyph batch generation.
pub struct SdfGenerator {
    /// The fontdf generator
    generator: MsdfGenerator,
    /// Configuration
    config: SdfGeneratorConfig,
    /// Lazily initialized dedicated thread pool (`lumina-sdf-glyph-{i}`), so
    /// host-owned global rayon pools cannot stall text rendering and single-
    /// core hosts spawn zero threads. Wrapped in `AssertUnwindSafe` so adding
    /// the internal worker pool preserves `SdfGenerator: UnwindSafe + RefUnwindSafe`.
    #[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
    pool: AssertUnwindSafe<OnceLock<Option<rayon::ThreadPool>>>,
}

impl SdfGenerator {
    /// Creates a new SDF generator with default configuration.
    pub fn new() -> Self {
        Self::with_config(SdfGeneratorConfig::default())
    }

    /// Creates a new SDF generator with custom configuration.
    pub fn with_config(config: SdfGeneratorConfig) -> Self {
        Self {
            generator: MsdfGenerator::new(),
            config,
            #[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
            pool: AssertUnwindSafe(OnceLock::new()),
        }
    }

    /// Returns the configured glyph size.
    pub fn glyph_size(&self) -> u32 {
        self.config.glyph_size
    }

    /// Returns the configured distance field range.
    pub fn range(&self) -> f32 {
        self.config.range
    }

    /// Generates an MTSDF glyph from font data.
    ///
    /// # Arguments
    /// * `font_data` - Raw font file bytes (TTF/OTF)
    /// * `font_index` - Font index within the file (usually 0)
    /// * `glyph_id` - The glyph ID to generate
    ///
    /// # Returns
    /// The generated MTSDF bitmap with plane_bounds for positioning,
    /// or None if the glyph has no outline (e.g., space character).
    pub fn generate_glyph(
        &self,
        font_data: &[u8],
        font_index: u32,
        glyph_id: u16,
    ) -> Option<GeneratedSdfGlyph> {
        self.generate_glyph_with_coords(font_data, font_index, glyph_id, &[])
    }

    /// Generates an MTSDF glyph from font data with optional normalized
    /// F2Dot14 variable-font coordinates.
    pub(crate) fn generate_glyph_with_coords(
        &self,
        font_data: &[u8],
        font_index: u32,
        glyph_id: u16,
        normalized_coords: &[i16],
    ) -> Option<GeneratedSdfGlyph> {
        let font = SkrifaFontRef::from_index(font_data, font_index).ok()?;

        let (mut shape, bounds_em) = if normalized_coords.is_empty() {
            let font_source = SkrifaFontSource::new(&font);
            let bounds_em = font_source.bounds_em(glyph_id)?;
            let mut shape = font_source.outline(glyph_id)?;
            let units_per_em = font_source.units_per_em() as f32;
            if units_per_em <= 0.0 {
                return None;
            }
            scale_shape(&mut shape, 1.0 / units_per_em);
            (shape, bounds_em)
        } else {
            let coords: Vec<SkrifaCoord> = normalized_coords
                .iter()
                .map(|&bits| SkrifaCoord::from_bits(bits))
                .collect();
            let location = LocationRef::new(&coords);
            let metrics = font.metrics(SkrifaSize::unscaled(), location);
            let units_per_em = f32::from(metrics.units_per_em);
            if units_per_em <= 0.0 {
                return None;
            }
            let gid = SkrifaGlyphId::new(u32::from(glyph_id));
            let outline = font.outline_glyphs().get(gid)?;
            let mut pen = ShapePen::new();
            outline
                .draw(
                    DrawSettings::unhinted(SkrifaSize::unscaled(), location),
                    &mut pen,
                )
                .ok()?;
            let mut shape = pen.finish();
            if shape.contours.is_empty() {
                return None;
            }
            let scale = 1.0 / units_per_em;
            scale_shape(&mut shape, scale);
            let bounds_em = shape_bounds(&shape)?;
            (shape, bounds_em)
        };

        // Generate MTSDF with tight-fitting bitmap and plane_bounds
        let result = self.generator.generate_glyph(
            &mut shape,
            bounds_em,
            self.config.glyph_size as f32, // em_size (pixels per em)
            self.config.range,
            DistanceFieldFormat::Mtsdf,
        );

        let width = result.bitmap.width();
        let height = result.bitmap.height();
        if width == 0 || height == 0 {
            return None;
        }

        Some(GeneratedSdfGlyph {
            data: result.bitmap.into_data(),
            width,
            height,
            plane_bounds: GlyphPlaneBounds::from_fontdf(result.plane_bounds),
        })
    }

    /// Generates an MTSDF glyph for a character.
    ///
    /// Convenience method that maps character to glyph ID.
    pub fn generate_char(
        &self,
        font_data: &[u8],
        font_index: u32,
        c: char,
    ) -> Option<GeneratedSdfGlyph> {
        let font = SkrifaFontRef::from_index(font_data, font_index).ok()?;
        let gid = font.charmap().map(c)?;
        let glyph_id = u16::try_from(gid.to_u32()).ok()?;
        if glyph_id == 0 {
            return None;
        }
        self.generate_glyph(font_data, font_index, glyph_id)
    }

    /// Generates a batch of MTSDF glyphs, preserving exact input order.
    ///
    /// When the `parallel` feature is enabled on a multi-core non-WASM host
    /// and the batch has at least [`MIN_PARALLEL_SDF_BATCH`] requests, work is
    /// dispatched to a dedicated `lumina-sdf-glyph-{i}` rayon pool; indexed
    /// `par_iter().collect()` preserves the exact input order so downstream
    /// atlas packing is byte-identical to serial execution.
    pub(crate) fn generate_batch(
        &self,
        requests: &[SdfGlyphRequest],
    ) -> Vec<Option<GeneratedSdfGlyph>> {
        #[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
        if requests.len() >= MIN_PARALLEL_SDF_BATCH
            && let Some(pool) = self.worker_pool()
        {
            use rayon::prelude::*;
            return pool.install(|| {
                requests
                    .par_iter()
                    .map(|req| {
                        self.generate_glyph_with_coords(
                            req.font_data.as_ref().as_ref(),
                            req.font_index,
                            req.glyph_id,
                            &req.normalized_coords,
                        )
                    })
                    .collect()
            });
        }
        self.generate_batch_serial(requests)
    }

    /// Generates a batch of MTSDF glyphs serially in input order.
    pub(crate) fn generate_batch_serial(
        &self,
        requests: &[SdfGlyphRequest],
    ) -> Vec<Option<GeneratedSdfGlyph>> {
        requests
            .iter()
            .map(|req| {
                self.generate_glyph_with_coords(
                    req.font_data.as_ref().as_ref(),
                    req.font_index,
                    req.glyph_id,
                    &req.normalized_coords,
                )
            })
            .collect()
    }

    /// Lazily initializes and returns the dedicated SDF worker pool, or `None`
    /// on single-core hosts (or if thread creation fails).
    #[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
    fn worker_pool(&self) -> Option<&rayon::ThreadPool> {
        self.pool
            .0
            .get_or_init(|| {
                let cores = std::thread::available_parallelism()
                    .map(usize::from)
                    .unwrap_or(1);
                let workers = sdf_worker_count_for(cores)?;
                match rayon::ThreadPoolBuilder::new()
                    .num_threads(workers)
                    .thread_name(|i| format!("lumina-sdf-glyph-{i}"))
                    .build()
                {
                    Ok(pool) => Some(pool),
                    Err(err) => {
                        tracing::warn!(
                            %err,
                            workers,
                            "failed to spawn SDF glyph worker pool; falling back to serial generation"
                        );
                        None
                    }
                }
            })
            .as_ref()
    }
}

impl Default for SdfGenerator {
    fn default() -> Self {
        Self::new()
    }
}

/// Outline pen that builds a [`fontdf::Shape`] from a `skrifa` variable outline.
struct ShapePen {
    shape: Shape,
    current: Option<fontdf::Contour>,
    start: Point2,
    cursor: Point2,
}

impl ShapePen {
    fn new() -> Self {
        Self {
            shape: Shape::new(),
            current: None,
            start: Point2::new(0.0, 0.0),
            cursor: Point2::new(0.0, 0.0),
        }
    }

    fn flush_contour(&mut self) {
        if let Some(contour) = self.current.take()
            && !contour.edges.is_empty()
        {
            self.shape.add_contour(contour);
        }
    }

    fn finish(mut self) -> Shape {
        self.flush_contour();
        self.shape
    }
}

impl OutlinePen for ShapePen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.flush_contour();
        let p = Point2::new(x, y);
        self.start = p;
        self.cursor = p;
        self.current = Some(fontdf::Contour::new());
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let p = Point2::new(x, y);
        if let Some(contour) = self.current.as_mut()
            && (p.x - self.cursor.x).hypot(p.y - self.cursor.y) > 1e-6
        {
            contour.add_line(self.cursor, p);
        }
        self.cursor = p;
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let c = Point2::new(cx0, cy0);
        let p = Point2::new(x, y);
        if let Some(contour) = self.current.as_mut() {
            contour.add_quadratic(self.cursor, c, p);
        }
        self.cursor = p;
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let c0 = Point2::new(cx0, cy0);
        let c1 = Point2::new(cx1, cy1);
        let p = Point2::new(x, y);
        if let Some(contour) = self.current.as_mut() {
            contour.add_cubic(self.cursor, c0, c1, p);
        }
        self.cursor = p;
    }

    fn close(&mut self) {
        if let Some(contour) = self.current.as_mut()
            && (self.start.x - self.cursor.x).hypot(self.start.y - self.cursor.y) > 1e-6
        {
            contour.add_line(self.cursor, self.start);
        }
        self.cursor = self.start;
        self.flush_contour();
    }
}

/// Computes tight em-space bounding box of a scaled [`Shape`].
fn shape_bounds(shape: &Shape) -> Option<fontdf::Rect> {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut include = |p: Point2| {
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
        max_y = max_y.max(p.y);
    };
    for contour in &shape.contours {
        for edge in &contour.edges {
            match edge {
                EdgeSegment::Line(l) => {
                    include(l.p0);
                    include(l.p1);
                }
                EdgeSegment::Quadratic(q) => {
                    include(q.p0);
                    include(q.p1);
                    include(q.p2);
                }
                EdgeSegment::Cubic(c) => {
                    include(c.p0);
                    include(c.p1);
                    include(c.p2);
                    include(c.p3);
                }
            }
        }
    }
    if min_x.is_finite() && max_x > min_x && max_y > min_y {
        Some(fontdf::Rect::new(
            Point2::new(min_x, min_y),
            Point2::new(max_x, max_y),
        ))
    } else {
        None
    }
}

/// Scale all edges in a shape by a uniform factor.
fn scale_shape(shape: &mut Shape, scale: f32) {
    for contour in &mut shape.contours {
        for edge in &mut contour.edges {
            *edge = scale_edge(edge, scale);
        }
    }
}

/// Scale an edge segment by a uniform factor.
fn scale_edge(edge: &EdgeSegment, scale: f32) -> EdgeSegment {
    match edge {
        EdgeSegment::Line(l) => EdgeSegment::Line(LineSegment::with_color(
            Point2::new(l.p0.x * scale, l.p0.y * scale),
            Point2::new(l.p1.x * scale, l.p1.y * scale),
            l.color,
        )),
        EdgeSegment::Quadratic(q) => EdgeSegment::Quadratic(QuadraticSegment::with_color(
            Point2::new(q.p0.x * scale, q.p0.y * scale),
            Point2::new(q.p1.x * scale, q.p1.y * scale),
            Point2::new(q.p2.x * scale, q.p2.y * scale),
            q.color,
        )),
        EdgeSegment::Cubic(c) => EdgeSegment::Cubic(CubicSegment::with_color(
            Point2::new(c.p0.x * scale, c.p0.y * scale),
            Point2::new(c.p1.x * scale, c.p1.y * scale),
            Point2::new(c.p2.x * scale, c.p2.y * scale),
            Point2::new(c.p3.x * scale, c.p3.y * scale),
            c.color,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fontdf::EdgeColor;

    // =========================================================================
    // SdfGeneratorConfig Tests
    // =========================================================================

    #[test]
    fn config_default() {
        let config = SdfGeneratorConfig::default();
        assert_eq!(config.glyph_size, 48);
        assert!((config.range - 4.0).abs() < 0.001);
    }

    #[test]
    fn config_struct_fields() {
        let config = SdfGeneratorConfig {
            glyph_size: 64,
            range: 8.0,
        };
        assert_eq!(config.glyph_size, 64);
        assert!((config.range - 8.0).abs() < 0.001);
    }

    #[test]
    fn config_clone() {
        let config = SdfGeneratorConfig {
            glyph_size: 32,
            range: 2.0,
        };
        let cloned = config.clone();
        assert_eq!(cloned.glyph_size, config.glyph_size);
        assert!((cloned.range - config.range).abs() < 0.001);
    }

    // =========================================================================
    // SdfGenerator Tests
    // =========================================================================

    #[test]
    fn generator_new() {
        let generator = SdfGenerator::new();
        assert_eq!(generator.glyph_size(), 48);
        assert!((generator.range() - 4.0).abs() < 0.001);
    }

    #[test]
    fn generator_default_trait() {
        let generator = SdfGenerator::default();
        assert_eq!(generator.glyph_size(), 48);
        assert!((generator.range() - 4.0).abs() < 0.001);
    }

    #[test]
    fn generator_new_equals_default() {
        let new = SdfGenerator::new();
        let default = SdfGenerator::default();
        assert_eq!(new.glyph_size(), default.glyph_size());
        assert!((new.range() - default.range()).abs() < 0.001);
    }

    #[test]
    fn generator_with_config() {
        let config = SdfGeneratorConfig {
            glyph_size: 64,
            range: 8.0,
        };
        let generator = SdfGenerator::with_config(config);
        assert_eq!(generator.glyph_size(), 64);
        assert!((generator.range() - 8.0).abs() < 0.001);
    }

    #[test]
    fn generator_with_small_config() {
        let config = SdfGeneratorConfig {
            glyph_size: 16,
            range: 2.0,
        };
        let generator = SdfGenerator::with_config(config);
        assert_eq!(generator.glyph_size(), 16);
        assert!((generator.range() - 2.0).abs() < 0.001);
    }

    #[test]
    fn generator_with_large_config() {
        let config = SdfGeneratorConfig {
            glyph_size: 128,
            range: 16.0,
        };
        let generator = SdfGenerator::with_config(config);
        assert_eq!(generator.glyph_size(), 128);
        assert!((generator.range() - 16.0).abs() < 0.001);
    }

    // =========================================================================
    // Edge Scaling Tests
    // =========================================================================

    #[test]
    fn scale_edge_line() {
        let line = EdgeSegment::Line(LineSegment::with_color(
            Point2::new(0.0, 0.0),
            Point2::new(100.0, 100.0),
            EdgeColor::WHITE,
        ));

        let scaled = scale_edge(&line, 0.5);
        if let EdgeSegment::Line(l) = scaled {
            assert!((l.p0.x - 0.0).abs() < 0.001);
            assert!((l.p0.y - 0.0).abs() < 0.001);
            assert!((l.p1.x - 50.0).abs() < 0.001);
            assert!((l.p1.y - 50.0).abs() < 0.001);
        } else {
            panic!("Expected LineSegment");
        }
    }

    #[test]
    fn scale_edge_quadratic() {
        let quad = EdgeSegment::Quadratic(QuadraticSegment::with_color(
            Point2::new(0.0, 0.0),
            Point2::new(50.0, 100.0),
            Point2::new(100.0, 0.0),
            EdgeColor::WHITE,
        ));

        let scaled = scale_edge(&quad, 2.0);
        if let EdgeSegment::Quadratic(q) = scaled {
            assert!((q.p0.x - 0.0).abs() < 0.001);
            assert!((q.p0.y - 0.0).abs() < 0.001);
            assert!((q.p1.x - 100.0).abs() < 0.001);
            assert!((q.p1.y - 200.0).abs() < 0.001);
            assert!((q.p2.x - 200.0).abs() < 0.001);
            assert!((q.p2.y - 0.0).abs() < 0.001);
        } else {
            panic!("Expected QuadraticSegment");
        }
    }

    #[test]
    fn scale_edge_cubic() {
        let cubic = EdgeSegment::Cubic(CubicSegment::with_color(
            Point2::new(0.0, 0.0),
            Point2::new(33.0, 100.0),
            Point2::new(66.0, 100.0),
            Point2::new(100.0, 0.0),
            EdgeColor::WHITE,
        ));

        let scaled = scale_edge(&cubic, 0.5);
        if let EdgeSegment::Cubic(c) = scaled {
            assert!((c.p0.x - 0.0).abs() < 0.001);
            assert!((c.p0.y - 0.0).abs() < 0.001);
            assert!((c.p1.x - 16.5).abs() < 0.001);
            assert!((c.p1.y - 50.0).abs() < 0.001);
            assert!((c.p2.x - 33.0).abs() < 0.001);
            assert!((c.p2.y - 50.0).abs() < 0.001);
            assert!((c.p3.x - 50.0).abs() < 0.001);
            assert!((c.p3.y - 0.0).abs() < 0.001);
        } else {
            panic!("Expected CubicSegment");
        }
    }

    #[test]
    fn scale_edge_identity() {
        let line = EdgeSegment::Line(LineSegment::with_color(
            Point2::new(10.0, 20.0),
            Point2::new(30.0, 40.0),
            EdgeColor::WHITE,
        ));

        let scaled = scale_edge(&line, 1.0);
        if let EdgeSegment::Line(l) = scaled {
            assert!((l.p0.x - 10.0).abs() < 0.001);
            assert!((l.p0.y - 20.0).abs() < 0.001);
            assert!((l.p1.x - 30.0).abs() < 0.001);
            assert!((l.p1.y - 40.0).abs() < 0.001);
        } else {
            panic!("Expected LineSegment");
        }
    }

    // =========================================================================
    // Shape Scaling Tests
    // =========================================================================

    /// Helper to create a shape with a single contour containing one line
    fn make_shape_with_line(x0: f32, y0: f32, x1: f32, y1: f32) -> Shape {
        let mut shape = Shape::new();
        let mut contour = fontdf::Contour::new();
        contour.add_line(Point2::new(x0, y0), Point2::new(x1, y1));
        shape.contours.push(contour);
        shape
    }

    /// Helper to create a shape with a single contour containing two lines
    fn make_shape_with_two_lines() -> Shape {
        let mut shape = Shape::new();
        let mut contour = fontdf::Contour::new();
        contour.add_line(Point2::new(0.0, 0.0), Point2::new(100.0, 0.0));
        contour.add_line(Point2::new(100.0, 0.0), Point2::new(100.0, 100.0));
        shape.contours.push(contour);
        shape
    }

    #[test]
    fn scale_shape_empty() {
        let mut shape = Shape::new();
        scale_shape(&mut shape, 2.0);
        assert!(shape.contours.is_empty());
    }

    #[test]
    fn scale_shape_single_contour() {
        let mut shape = make_shape_with_line(0.0, 0.0, 100.0, 100.0);

        scale_shape(&mut shape, 0.1);

        if let EdgeSegment::Line(l) = &shape.contours[0].edges[0] {
            assert!((l.p1.x - 10.0).abs() < 0.001);
            assert!((l.p1.y - 10.0).abs() < 0.001);
        } else {
            panic!("Expected LineSegment");
        }
    }

    #[test]
    fn scale_shape_multiple_edges() {
        let mut shape = make_shape_with_two_lines();

        scale_shape(&mut shape, 0.5);

        if let EdgeSegment::Line(l) = &shape.contours[0].edges[0] {
            assert!((l.p1.x - 50.0).abs() < 0.001);
        } else {
            panic!("Expected LineSegment");
        }

        if let EdgeSegment::Line(l) = &shape.contours[0].edges[1] {
            assert!((l.p0.x - 50.0).abs() < 0.001);
            assert!((l.p1.x - 50.0).abs() < 0.001);
            assert!((l.p1.y - 50.0).abs() < 0.001);
        } else {
            panic!("Expected LineSegment");
        }
    }

    // =========================================================================
    // GeneratedSdfGlyph Tests
    // =========================================================================

    #[test]
    fn generated_sdf_glyph_struct_fields() {
        let glyph = GeneratedSdfGlyph {
            data: vec![0, 1, 2, 3],
            width: 32,
            height: 48,
            plane_bounds: GlyphPlaneBounds::new(0.1, 0.2, 0.9, 0.8),
        };

        assert_eq!(glyph.data.len(), 4);
        assert_eq!(glyph.width, 32);
        assert_eq!(glyph.height, 48);
    }

    #[test]
    fn generated_sdf_glyph_plane_bounds() {
        let bounds = GlyphPlaneBounds::new(0.1, 0.2, 0.9, 0.8);
        let glyph = GeneratedSdfGlyph {
            data: Vec::new(),
            width: 48,
            height: 64,
            plane_bounds: bounds,
        };

        assert!((glyph.plane_bounds.left - 0.1).abs() < 0.001);
        assert!((glyph.plane_bounds.bottom - 0.2).abs() < 0.001);
        assert!((glyph.plane_bounds.right - 0.9).abs() < 0.001);
        assert!((glyph.plane_bounds.top - 0.8).abs() < 0.001);
    }

    // =========================================================================
    // Batch & Parallel Equivalence Tests
    // =========================================================================

    #[test]
    fn sdf_generator_is_send_and_sync() {
        fn assert_auto_traits<
            T: Send + Sync + std::panic::UnwindSafe + std::panic::RefUnwindSafe,
        >() {
        }
        assert_auto_traits::<SdfGenerator>();
    }

    #[test]
    fn sdf_worker_count_clamps_to_max_and_disables_pool_on_single_core() {
        assert_eq!(sdf_worker_count_for(0), None);
        assert_eq!(sdf_worker_count_for(1), None);
        assert_eq!(sdf_worker_count_for(2), Some(1));
        assert_eq!(sdf_worker_count_for(4), Some(3));
        assert_eq!(
            sdf_worker_count_for(MAX_SDF_WORKERS + 1),
            Some(MAX_SDF_WORKERS)
        );
        assert_eq!(sdf_worker_count_for(64), Some(MAX_SDF_WORKERS));

        // Drive a batch larger than MAX_SDF_WORKERS and confirm every slot
        // matches serial generation byte-for-bit.
        let ttf = wuff::decompress_woff2(include_bytes!("../../fonts/Inter-Regular.woff2"))
            .expect("decompress bundled Inter");
        let data: SharedFontBytes = Arc::new(ttf);
        let font = SkrifaFontRef::from_index(data.as_ref().as_ref(), 0).expect("font");
        let charmap = font.charmap();
        let requests: Vec<SdfGlyphRequest> = ('!'..='~')
            .take(MAX_SDF_WORKERS + 8)
            .map(|c| SdfGlyphRequest {
                font_data: Arc::clone(&data),
                font_index: 0,
                glyph_id: charmap.map(c).map_or(0, |g| g.to_u32() as u16),
                normalized_coords: Vec::new(),
            })
            .collect();

        let generator = SdfGenerator::new();
        let batched = generator.generate_batch(&requests);
        let serial = generator.generate_batch_serial(&requests);
        assert_eq!(batched.len(), serial.len());
        for (i, (b, s)) in batched.iter().zip(serial.iter()).enumerate() {
            match (b, s) {
                (Some(b), Some(s)) => {
                    assert_eq!(b.width, s.width, "width mismatch at index {i}");
                    assert_eq!(b.height, s.height, "height mismatch at index {i}");
                    assert_eq!(
                        b.plane_bounds, s.plane_bounds,
                        "plane_bounds mismatch at index {i}"
                    );
                    assert_eq!(b.data, s.data, "bitmap mismatch at index {i}");
                }
                (None, None) => {}
                _ => panic!("Some/None mismatch at index {i}"),
            }
        }
    }

    #[test]
    fn generate_batch_matches_serial_bit_for_bit_across_full_ascii() {
        let ttf = wuff::decompress_woff2(include_bytes!("../../fonts/Inter-Regular.woff2"))
            .expect("decompress bundled Inter");
        let data: SharedFontBytes = Arc::new(ttf);
        let font = SkrifaFontRef::from_index(data.as_ref().as_ref(), 0).expect("font");
        let charmap = font.charmap();
        let requests: Vec<SdfGlyphRequest> = (' '..='~')
            .map(|c| SdfGlyphRequest {
                font_data: Arc::clone(&data),
                font_index: 0,
                glyph_id: charmap.map(c).map_or(0, |g| g.to_u32() as u16),
                normalized_coords: Vec::new(),
            })
            .collect();

        let generator = SdfGenerator::new();
        let batched = generator.generate_batch(&requests);
        let serial = generator.generate_batch_serial(&requests);
        assert_eq!(batched.len(), serial.len());
        // Space (' ') has no outline and must yield None in both paths.
        assert!(batched[0].is_none() && serial[0].is_none());
        let non_empty = batched.iter().filter(|g| g.is_some()).count();
        assert_eq!(non_empty, 94, "all 94 visible ASCII glyphs must generate");

        for (i, (b, s)) in batched.iter().zip(serial.iter()).enumerate() {
            match (b, s) {
                (Some(b), Some(s)) => {
                    assert_eq!(b.width, s.width, "width mismatch at {i}");
                    assert_eq!(b.height, s.height, "height mismatch at {i}");
                    assert_eq!(b.plane_bounds, s.plane_bounds, "bounds mismatch at {i}");
                    assert_eq!(b.data, s.data, "pixel mismatch at {i}");
                }
                (None, None) => {}
                _ => panic!("presence mismatch at {i}"),
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(12))]

        #[test]
        fn generate_batch_preserves_order_for_arbitrary_glyph_permutations(
            indices in proptest::collection::vec(0usize..32, 2..14)
        ) {
            let ttf = wuff::decompress_woff2(include_bytes!("../../fonts/Inter-Regular.woff2"))
                .expect("decompress bundled Inter");
            let font = SkrifaFontRef::from_index(&ttf, 0).expect("font");
            let charmap = font.charmap();
            let alphabet: Vec<u16> = ('A'..='Z')
                .chain('0'..='5')
                .map(|c| charmap.map(c).map_or(0, |g| g.to_u32() as u16))
                .collect();
            let data: SharedFontBytes = Arc::new(ttf);

            let requests: Vec<SdfGlyphRequest> = indices
                .iter()
                .map(|&idx| SdfGlyphRequest {
                    font_data: Arc::clone(&data),
                    font_index: 0,
                    glyph_id: alphabet[idx],
                    normalized_coords: Vec::new(),
                })
                .collect();

            let generator = SdfGenerator::new();
            let batched = generator.generate_batch(&requests);
            let serial = generator.generate_batch_serial(&requests);
            proptest::prop_assert_eq!(batched.len(), serial.len());
            for (b, s) in batched.iter().zip(serial.iter()) {
                match (b, s) {
                    (Some(b), Some(s)) => {
                        proptest::prop_assert_eq!(b.width, s.width);
                        proptest::prop_assert_eq!(b.height, s.height);
                        proptest::prop_assert_eq!(b.plane_bounds, s.plane_bounds);
                        proptest::prop_assert_eq!(&b.data, &s.data);
                    }
                    (None, None) => {}
                    _ => proptest::prop_assert!(false, "Some/None mismatch"),
                }
            }
        }
    }
}
