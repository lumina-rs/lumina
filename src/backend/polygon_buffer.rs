//! Polygon and polyline storage buffers for shape primitives.
//!
//! This module provides GPU-side storage for arbitrary-length polygon vertices
//! (and per-vertex corner radii), GPU-evaluated polyline centerlines, line
//! segments, and arc parameters.
//!
//! # Architecture
//!
//! A [`PolygonBuffer`] keeps two GPU storage tables — mirroring
//! [`GradientBuffer`](crate::GradientBuffer):
//! - A 48-byte `PolygonRecord` table indexed by `QuadInstance::polygon_id`.
//! - A flat `vec4<f32>` vertex/radius table managed by `Runs`,
//!   indexed by `(first_vertex, vertex_count)` from each record.
//!
//! ```text
//! QuadInstance { polygon_id: 3, ... }
//!                      │
//!                      ▼
//! ┌──────────────────────────────────────────┐
//! │   polygons: array<PolygonRecord>         │
//! │  [0] DEFAULT  [1] ...  [3] { first: 6,   │
//! │                              count: 48 } │──┐
//! └──────────────────────────────────────────┘  │
//!                                               ▼
//! ┌───────────────────────────────────────────────────────┐
//! │  polygon_vertices: array<vec4<f32>>  [x, y, r, 0]     │
//! │  [0..6] hexagon  [6..54] 48-vertex custom shape ...   │
//! └───────────────────────────────────────────────────────┘
//! ```
//!
//! Lines and arcs store all parameters directly in `PolygonRecord` and use
//! zero entries in `polygon_vertices`, so animated progress rings and lines
//! never trigger vertex-table relayout.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};

use crate::{CapStyle, FillRule, JoinStyle, POLYLINE_MITER_LIMIT, PathMode, Shape, StrokePattern};

use super::runs::Runs;
use super::table_rows::{TableRow, TableRows};

/// Error type for polygon buffer operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PolygonError {
    /// Failed to create polygon buffer.
    #[error("Failed to create polygon buffer: {0}")]
    BufferCreation(String),

    /// Polygon buffer sync failed.
    #[error("Polygon buffer sync failed: {0}")]
    SyncFailed(String),

    /// The table was sized past what the device binds.
    #[error(transparent)]
    OverDeviceLimit(#[from] super::OverDeviceLimit),
}

/// GPU-side 48-byte shape record, indexed by `polygon_id`.
///
/// Mirrors `PolygonRecord` in `common.wgsl` byte-for-byte.
///
/// # Field Interpretation by Shape Type
/// - **Polygon (`shape_type == 2`):**
///   - `first_vertex`, `vertex_count`: range in `polygon_vertices` (`[x, y, radius, 0]`)
///   - `flags`: bit 0 = `1` if any vertex has a non-zero corner radius
/// - **Line (`shape_type == 3`):**
///   - `params0`: `[start.x, start.y, end.x, end.y]`
///   - `params1`: `[cap_style, dash, gap, offset]`
///   - `scalar`: line thickness in logical pixels
/// - **Arc (`shape_type == 4`):**
///   - `params0`: `[start_angle, sweep_angle, inner_radius, outer_radius]`
///   - `params1`: `[round_caps, 0, 0, 0]`
/// - **Polyline (`shape_type == 5`):**
///   - `params0`: `[width_px, miter_limit, 0, 0]`
///   - `first_vertex`, `vertex_count`: range in `polygon_vertices` (`[x, y, 0, 0]`)
///   - `flags`: join style (`0` = Miter, `1` = Round, `2` = Bevel)
/// - **Path (`shape_type == 6`):**
///   - `params0`: `[stroke_width_px, miter_limit, dash_px, gap_px]` (`0` for fills)
///   - `params1`: `[min_x, min_y, max_x, max_y]` (path-level normalized AABB)
///   - `first_vertex`: start offset in `polygon_vertices`; `vertex_count`: segment
///     count `N` (occupies `2 * N` consecutive `vec4<f32>` entries:
///     `[p0.x, p0.y, p1.x, p1.y]` and `[p2.x, p2.y, seg_flags, 0.0]`)
///   - `flags`: bit 0 = `is_stroke`; fill bit 1 = `even_odd`; stroke bits 1..3 =
///     `cap` (`0`=Round, `1`=Square, `2`=Flat), bits 3..5 = `join` (`0`=Miter,
///     `1`=Round, `2`=Bevel)
///   - `scalar`: `dash_offset_px`
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct PolygonRecord {
    pub(crate) params0: [f32; 4],
    pub(crate) params1: [f32; 4],
    pub(crate) first_vertex: u32,
    pub(crate) vertex_count: u32,
    pub(crate) flags: u32,
    pub(crate) scalar: f32,
}

impl PolygonRecord {
    pub(crate) const DEFAULT: Self = Self {
        params0: [0.0; 4],
        params1: [0.0; 4],
        first_vertex: 0,
        vertex_count: 0,
        flags: 0,
        scalar: 0.0,
    };
}

/// CPU-side polygon/line/arc/polyline geometry ready for [`PolygonBuffer`].
///
/// Holds the 48-byte GPU record (with `first_vertex` assigned at sync time)
/// alongside an arbitrary-length slice of `[x, y, radius, 0]` vertices.
#[derive(Debug, Clone, PartialEq)]
pub struct PolygonData {
    record: PolygonRecord,
    vertices: Arc<[[f32; 4]]>,
}

impl Default for PolygonData {
    fn default() -> Self {
        Self::empty()
    }
}

impl PolygonData {
    /// Empty placeholder record (slot 0 in [`PolygonBuffer`]).
    pub(crate) fn empty() -> Self {
        Self {
            record: PolygonRecord::DEFAULT,
            vertices: Arc::from([]),
        }
    }

    /// Creates polygon data from a [`Shape`].
    ///
    /// Returns `None` for shapes that don't need polygon buffer storage
    /// (`RoundedRect`, `Ellipse`).
    pub fn from_shape(shape: &Shape) -> Option<Self> {
        match shape {
            Shape::RoundedRect | Shape::Ellipse => None,

            Shape::Arc {
                start_angle,
                sweep_angle,
                inner_radius,
                outer_radius,
                cap,
            } => {
                let cap_value = if matches!(cap, CapStyle::Round) {
                    1.0
                } else {
                    0.0
                };
                Some(Self {
                    record: PolygonRecord {
                        params0: [*start_angle, *sweep_angle, *inner_radius, *outer_radius],
                        params1: [cap_value, 0.0, 0.0, 0.0],
                        first_vertex: 0,
                        vertex_count: 0,
                        flags: 0,
                        scalar: 0.0,
                    },
                    vertices: Arc::from([]),
                })
            }

            Shape::Line {
                start,
                end,
                cap,
                thickness,
            } => {
                let cap_value = match cap {
                    CapStyle::Round => 0.0,
                    CapStyle::Square => 1.0,
                    CapStyle::Flat => 2.0,
                };
                Some(Self {
                    record: PolygonRecord {
                        params0: [start.0, start.1, end.0, end.1],
                        params1: [cap_value, 0.0, 0.0, 0.0],
                        first_vertex: 0,
                        vertex_count: 0,
                        flags: 0,
                        scalar: *thickness,
                    },
                    vertices: Arc::from([]),
                })
            }

            Shape::Polygon(poly) => {
                let mut has_radii = false;
                let verts: Vec<[f32; 4]> = poly
                    .vertices()
                    .iter()
                    .zip(poly.radii().iter())
                    .map(|(&(x, y), &r)| {
                        if r > 0.0 {
                            has_radii = true;
                        }
                        [x, y, r, 0.0]
                    })
                    .collect();
                let count = u32::try_from(verts.len()).unwrap_or(u32::MAX);
                Some(Self {
                    record: PolygonRecord {
                        params0: [0.0; 4],
                        params1: [0.0; 4],
                        first_vertex: 0,
                        vertex_count: count,
                        flags: u32::from(has_radii),
                        scalar: 0.0,
                    },
                    vertices: Arc::from(verts),
                })
            }

            Shape::Polyline(poly) => {
                let verts: Vec<[f32; 4]> = poly
                    .points()
                    .iter()
                    .map(|&(x, y)| [x, y, 0.0, 0.0])
                    .collect();
                let count = u32::try_from(verts.len()).unwrap_or(u32::MAX);
                let join_code = match poly.join() {
                    JoinStyle::Miter => 0u32,
                    JoinStyle::Round => 1u32,
                    JoinStyle::Bevel => 2u32,
                };
                Some(Self {
                    record: PolygonRecord {
                        params0: [poly.width(), POLYLINE_MITER_LIMIT, 0.0, 0.0],
                        params1: [0.0; 4],
                        first_vertex: 0,
                        vertex_count: count,
                        flags: join_code,
                        scalar: 0.0,
                    },
                    vertices: Arc::from(verts),
                })
            }

            Shape::Path(path) => {
                let segs = path.segments();
                let mut verts: Vec<[f32; 4]> = Vec::with_capacity(segs.len() * 2);
                for seg in segs {
                    verts.push([seg.p0[0], seg.p0[1], seg.p1[0], seg.p1[1]]);
                    verts.push([seg.p2[0], seg.p2[1], seg.flags as f32, 0.0]);
                }
                let seg_count = u32::try_from(segs.len()).unwrap_or(u32::MAX);
                let (params0, flags) = match path.mode() {
                    PathMode::Fill(rule) => {
                        let even_odd = u32::from(matches!(rule, FillRule::EvenOdd));
                        ([0.0; 4], even_odd << 1)
                    }
                    PathMode::Stroke(stroke) => {
                        let cap_code = match stroke.cap {
                            CapStyle::Round => 0u32,
                            CapStyle::Square => 1u32,
                            CapStyle::Flat => 2u32,
                        };
                        let join_code = match stroke.join {
                            JoinStyle::Miter => 0u32,
                            JoinStyle::Round => 1u32,
                            JoinStyle::Bevel => 2u32,
                        };
                        (
                            [stroke.width, stroke.miter_limit, 0.0, 0.0],
                            1u32 | (cap_code << 1) | (join_code << 3),
                        )
                    }
                };
                Some(Self {
                    record: PolygonRecord {
                        params0,
                        params1: path.bounds(),
                        first_vertex: 0,
                        vertex_count: seg_count,
                        flags,
                        scalar: 0.0,
                    },
                    vertices: Arc::from(verts),
                })
            }
        }
    }

    /// Creates polygon data from a [`Shape`] with stroke pattern (for lines and stroked paths).
    pub fn from_shape_with_stroke(shape: &Shape, stroke: &StrokePattern) -> Option<Self> {
        let mut data = Self::from_shape(shape)?;
        match shape {
            Shape::Line { .. } => {
                data.record.params1[1] = stroke.dash;
                data.record.params1[2] = stroke.gap;
                data.record.params1[3] = stroke.offset;
            }
            Shape::Path(path) if matches!(path.mode(), PathMode::Stroke(_)) => {
                data.record.params0[2] = stroke.dash;
                data.record.params0[3] = stroke.gap;
                data.record.scalar = stroke.offset;
            }
            _ => {}
        }
        Some(data)
    }

    /// Sets the stroke pattern for a line.
    pub fn with_stroke_pattern(mut self, stroke: &StrokePattern) -> Self {
        self.record.params1[1] = stroke.dash;
        self.record.params1[2] = stroke.gap;
        self.record.params1[3] = stroke.offset;
        self
    }

    /// Number of vertices (for polygons) or centerline points (for polylines),
    /// and `0` for lines and arcs.
    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    /// Key for this row's run in the flat GPU vertex table, or `None` when empty.
    fn vertices_key(&self) -> Option<u64> {
        (!self.vertices.is_empty()).then(|| Runs::key(&self.vertices))
    }
}

/// Identical polygon rows have identical record bytes and vertex bytes.
impl TableRow for PolygonData {
    fn key(&self) -> u64 {
        use std::hash::Hasher;
        let mut hasher = crate::hash::FastHasher::default();
        hasher.write(bytemuck::bytes_of(&self.record));
        hasher.write_u64(Runs::key(&self.vertices));
        hasher.finish()
    }

    fn same(&self, other: &Self) -> bool {
        bytemuck::bytes_of(&self.record) == bytemuck::bytes_of(&other.record)
            && bytemuck::cast_slice::<[f32; 4], u8>(&self.vertices)
                == bytemuck::cast_slice::<[f32; 4], u8>(&other.vertices)
    }
}

/// GPU storage tables for polygon/polyline/line/arc geometry, indexed by
/// [`QuadInstance::polygon_id`](crate::backend::buffers::QuadInstance::polygon_id).
///
/// Identical shapes share a row and vertex run. A shape registered through
/// [`Quad::to_instance`](crate::Quad::to_instance) lives while render calls
/// draw it; one added with [`add`](Self::add) / [`add_shape`](Self::add_shape)
/// is pinned until [`unpin_all`](Self::unpin_all).
pub struct PolygonBuffer {
    rows: TableRows<PolygonData>,
    gpu_buffer: wgpu::Buffer,
    capacity: usize,
    vertices: Runs<[f32; 4]>,
}

impl PolygonBuffer {
    /// Initial capacity for the polygon record table.
    const INITIAL_CAPACITY: usize = 64;

    /// Initial capacity for the flat vertex table (8 vertices per initial record).
    const INITIAL_VERTEX_CAPACITY: usize = 8 * Self::INITIAL_CAPACITY;

    /// Creates a new polygon buffer with default placeholder at index 0.
    ///
    /// # Errors
    /// Returns `PolygonError::OverDeviceLimit` if the device cannot bind the
    /// initial table size.
    pub fn new(device: &wgpu::Device) -> Result<Self, PolygonError> {
        let max_rows = super::allocate::table_rows::<PolygonRecord>(device);
        let capacity = Self::INITIAL_CAPACITY.min(max_rows);
        Ok(Self {
            rows: TableRows::new(PolygonData::empty(), max_rows),
            gpu_buffer: Self::create_table(device, capacity)?,
            capacity,
            vertices: Runs::new(
                device,
                "Polygon Vertex Storage Buffer",
                Self::INITIAL_VERTEX_CAPACITY,
            )?,
        })
    }

    fn create_table(device: &wgpu::Device, rows: usize) -> Result<wgpu::Buffer, PolygonError> {
        Ok(super::allocate::table_buffer::<PolygonRecord>(
            device,
            "Polygon Storage Buffer",
            rows,
        )?)
    }

    fn insert(&mut self, polygon: PolygonData, pin: bool) -> u32 {
        let new = self.rows.find(&polygon).is_none();
        if new
            && let Some(key) = polygon.vertices_key()
            && !self.vertices.has_room(key, polygon.vertices.len())
        {
            return super::NO_ROW;
        }
        let key_and_len = polygon
            .vertices_key()
            .map(|key| (key, polygon.vertices.len()));
        let Some(id) = self.rows.intern(polygon, pin) else {
            return super::NO_ROW;
        };
        if new && let Some((key, len)) = key_and_len {
            self.vertices.add_user(key, len);
        }
        id
    }

    /// Adds a polygon, pinned, and returns its ID.
    ///
    /// A pinned row stays until [`unpin_all`](Self::unpin_all), whether or not
    /// render calls draw it. Identical shapes share a row. Returns
    /// [`NO_ROW`](super::NO_ROW) if either table hits the device binding limit.
    pub fn add(&mut self, polygon: PolygonData) -> u32 {
        self.insert(polygon, true)
    }

    /// Adds polygon data from a [`Shape`], pinned, and returns its ID.
    ///
    /// Returns 0 (default) if the shape doesn't need polygon buffer storage.
    pub fn add_shape(&mut self, shape: &Shape) -> u32 {
        if let Some(data) = PolygonData::from_shape(shape) {
            self.add(data)
        } else {
            0
        }
    }

    /// Adds polygon data from a [`Shape`] with stroke pattern, pinned, and returns its ID.
    ///
    /// Returns 0 (default) if the shape doesn't need polygon buffer storage.
    pub fn add_shape_with_stroke(&mut self, shape: &Shape, stroke: &StrokePattern) -> u32 {
        if let Some(data) = PolygonData::from_shape_with_stroke(shape, stroke) {
            self.add(data)
        } else {
            0
        }
    }

    /// Registers a polygon for the current render call and returns its ID.
    pub(crate) fn intern(&mut self, polygon: PolygonData) -> u32 {
        self.insert(polygon, false)
    }

    /// Ends a render call once it has recorded its draws: keeps the rows
    /// `drawn` names, and frees every unpinned row (and its vertex run users)
    /// that the call neither registered nor drew.
    pub(crate) fn end_render_call(&mut self, drawn: impl IntoIterator<Item = u32>) {
        self.rows.mark_drawn(drawn);
        let vertices = &mut self.vertices;
        self.rows.end_call(|row| {
            if let Some(key) = row.vertices_key() {
                vertices.remove_user(key);
            }
        });
    }

    /// Unpins every polygon added with [`add`](Self::add); each is then kept
    /// only while render calls draw it.
    pub fn unpin_all(&mut self) {
        self.rows.unpin_all();
    }

    /// Gets a live polygon by ID.
    pub fn get(&self, id: u32) -> Option<&PolygonData> {
        self.rows.get(id)
    }

    /// Content hash of the live polygon at `id`.
    pub(crate) fn content_key(&self, id: u32) -> Option<u64> {
        self.rows.content_key(id)
    }

    /// Uploads changed records and (when needed) relaid vertex runs to the GPU.
    ///
    /// # Returns
    /// - `SyncResult::NoChanges` if buffers were already up-to-date
    /// - `SyncResult::Updated` if data was uploaded in place
    /// - `SyncResult::Reallocated` if either buffer was recreated (bind groups must be rebuilt)
    ///
    /// # Errors
    /// Returns `PolygonError::OverDeviceLimit` only if a table grew past what
    /// the device binds.
    pub fn sync(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<super::SyncResult, PolygonError> {
        let relaid = self.vertices.is_stale();
        let mut reallocated = relaid
            && self.vertices.lay_out(
                device,
                queue,
                self.rows
                    .live_rows()
                    .filter_map(|(_, row)| Some((row.vertices_key()?, &row.vertices[..]))),
            )?;
        let written = self.rows.take_written();
        let len = self.rows.rows().len();
        // A vertex relayout moves runs: every record's first_vertex is uploaded again.
        let mut range = if relaid { Some(0..len) } else { written };
        if len > self.capacity {
            let capacity = (self.capacity.max(len) * 2).min(self.rows.max_rows());
            self.gpu_buffer = Self::create_table(device, capacity)?;
            self.capacity = capacity;
            reallocated = true;
            range = Some(0..len);
        }
        let Some(range) = range else {
            return Ok(super::SyncResult::NoChanges);
        };
        let vertices = &self.vertices;
        let staged: Vec<PolygonRecord> = self.rows.rows()[range.clone()]
            .iter()
            .map(|row| PolygonRecord {
                first_vertex: row.vertices_key().map_or(0, |key| vertices.offset(key)),
                ..row.record
            })
            .collect();
        let at = (range.start * std::mem::size_of::<PolygonRecord>()) as wgpu::BufferAddress;
        queue.write_buffer(&self.gpu_buffer, at, bytemuck::cast_slice(&staged));
        Ok(if reallocated {
            super::SyncResult::Reallocated
        } else {
            super::SyncResult::Updated
        })
    }

    /// Returns a reference to the underlying GPU record buffer.
    pub fn gpu_buffer(&self) -> &wgpu::Buffer {
        &self.gpu_buffer
    }

    /// Returns a reference to the flat GPU vertex/radius storage buffer.
    pub fn vertices_gpu_buffer(&self) -> &wgpu::Buffer {
        self.vertices.gpu_buffer()
    }

    /// Returns the number of live polygons, the default at index 0 included.
    pub fn len(&self) -> usize {
        self.rows.live()
    }

    /// Returns true if only the default polygon is live.
    pub fn is_empty(&self) -> bool {
        self.len() <= 1
    }

    /// Returns true if rows or vertex runs need syncing to the GPU.
    pub fn is_dirty(&self) -> bool {
        self.rows.has_written() || self.vertices.is_stale()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TriangleDirection;

    #[test]
    fn test_polygon_record_size() {
        assert_eq!(std::mem::size_of::<PolygonRecord>(), 48);
    }

    #[test]
    fn test_polygon_data_default() {
        let data = PolygonData::default();
        assert_eq!(data.record, PolygonRecord::DEFAULT);
        assert_eq!(data.vertex_count(), 0);
    }

    #[test]
    fn test_from_shape_rounded_rect() {
        assert!(PolygonData::from_shape(&Shape::RoundedRect).is_none());
    }

    #[test]
    fn test_from_shape_ellipse() {
        assert!(PolygonData::from_shape(&Shape::Ellipse).is_none());
    }

    #[test]
    fn test_from_shape_line() {
        let shape = Shape::line((0.1, 0.2), (0.9, 0.8), CapStyle::Round);
        let data = PolygonData::from_shape(&shape).unwrap();

        assert!((data.record.params0[0] - 0.1).abs() < 0.001);
        assert!((data.record.params0[1] - 0.2).abs() < 0.001);
        assert!((data.record.params0[2] - 0.9).abs() < 0.001);
        assert!((data.record.params0[3] - 0.8).abs() < 0.001);
        assert!((data.record.params1[0] - 0.0).abs() < 0.001); // Round cap = 0
        assert!((data.record.scalar - 1.0).abs() < 0.001); // Default thickness = 1.0
        assert_eq!(data.vertex_count(), 0);
    }

    #[test]
    fn test_from_shape_line_thickness() {
        let shape = Shape::line_diagonal_down().thickness(4.0);
        let data = PolygonData::from_shape(&shape).unwrap();
        assert!((data.record.scalar - 4.0).abs() < 0.001);

        let thick = Shape::line_horizontal().thickness(8.0);
        let data = PolygonData::from_shape(&thick).unwrap();
        assert!((data.record.scalar - 8.0).abs() < 0.001);
    }

    #[test]
    fn test_from_shape_line_cap_styles() {
        let round = Shape::line((0.0, 0.0), (1.0, 1.0), CapStyle::Round);
        let square = Shape::line((0.0, 0.0), (1.0, 1.0), CapStyle::Square);
        let flat = Shape::line((0.0, 0.0), (1.0, 1.0), CapStyle::Flat);

        assert!((PolygonData::from_shape(&round).unwrap().record.params1[0] - 0.0).abs() < 0.001);
        assert!((PolygonData::from_shape(&square).unwrap().record.params1[0] - 1.0).abs() < 0.001);
        assert!((PolygonData::from_shape(&flat).unwrap().record.params1[0] - 2.0).abs() < 0.001);
    }

    #[test]
    fn test_from_shape_triangle_and_high_vertex_polygon() {
        let shape = Shape::triangle(TriangleDirection::Up);
        let data = PolygonData::from_shape(&shape).unwrap();
        assert_eq!(data.vertex_count(), 3);
        assert_eq!(data.record.vertex_count, 3);
        assert_eq!(data.record.flags, 0); // sharp polygon
        assert!((data.vertices[0][0] - 0.5).abs() < 0.001);
        assert!((data.vertices[0][1] - 0.0).abs() < 0.001);

        let poly64 = Shape::regular_polygon(64);
        let data64 = PolygonData::from_shape(&poly64).unwrap();
        assert_eq!(data64.vertex_count(), 64);
        assert_eq!(data64.record.vertex_count, 64);
    }

    #[test]
    fn test_from_shape_polyline() {
        let pts = &[(0.05, 0.5), (0.5, 0.2), (0.95, 0.8)];
        let shape = Shape::polyline(pts, 6.0, JoinStyle::Round).unwrap();
        let data = PolygonData::from_shape(&shape).unwrap();
        assert_eq!(data.vertex_count(), 3);
        assert_eq!(data.record.vertex_count, 3);
        assert_eq!(data.record.flags, 1); // Round
        assert!((data.record.params0[0] - 6.0).abs() < 0.001);
        assert!((data.record.params0[1] - POLYLINE_MITER_LIMIT).abs() < 0.001);
        assert!((data.vertices[1][0] - 0.5).abs() < 0.001);
        assert!((data.vertices[1][1] - 0.2).abs() < 0.001);
    }

    /// Pins agreement between `Shape::needs_polygon_buffer()` and
    /// `PolygonData::from_shape().is_some()`.
    #[test]
    fn needs_polygon_buffer_agrees_with_from_shape() {
        fn assert_covered(shape: &Shape) {
            match shape {
                Shape::RoundedRect
                | Shape::Ellipse
                | Shape::Line { .. }
                | Shape::Polygon(_)
                | Shape::Polyline(_)
                | Shape::Arc { .. }
                | Shape::Path(_) => {}
            }
        }

        let path_sample = crate::VectorPath::from_svg_d("M 0.1 0.1 L 0.9 0.5 L 0.1 0.9 Z")
            .unwrap()
            .build_fill(FillRule::NonZero)
            .unwrap();
        let samples = [
            Shape::RoundedRect,
            Shape::Ellipse,
            Shape::line((0.0, 0.0), (1.0, 1.0), CapStyle::Round),
            Shape::triangle(TriangleDirection::Up),
            Shape::polyline(&[(0.0, 0.5), (1.0, 0.5)], 4.0, JoinStyle::Miter).unwrap(),
            Shape::arc(0.0, 1.0, 0.5, 1.0),
            Shape::path(path_sample),
        ];

        for shape in &samples {
            assert_covered(shape);
            assert_eq!(
                shape.needs_polygon_buffer(),
                PolygonData::from_shape(shape).is_some(),
                "needs_polygon_buffer() disagrees with from_shape() for {shape:?}"
            );
        }
    }

    #[test]
    fn test_from_shape_with_stroke() {
        let shape = Shape::line_horizontal();
        let stroke = StrokePattern::dashed(8.0, 4.0).with_offset(2.0);

        let data = PolygonData::from_shape_with_stroke(&shape, &stroke).unwrap();

        assert!((data.record.params1[1] - 8.0).abs() < 0.001); // dash
        assert!((data.record.params1[2] - 4.0).abs() < 0.001); // gap
        assert!((data.record.params1[3] - 2.0).abs() < 0.001); // offset
    }

    #[test]
    fn test_with_stroke_pattern() {
        let data = PolygonData::default().with_stroke_pattern(&StrokePattern::dotted(3.0));
        assert!((data.record.params1[1] - 3.0).abs() < 0.001);
        assert!((data.record.params1[2] - 3.0).abs() < 0.001);
    }

    #[test]
    fn test_from_shape_arc() {
        let shape = Shape::arc(0.5, 3.0, 0.75, 1.0);
        let data = PolygonData::from_shape(&shape).unwrap();

        assert!((data.record.params0[0] - 0.5).abs() < 0.001);
        assert!((data.record.params0[1] - 3.0).abs() < 0.001);
        assert!((data.record.params0[2] - 0.75).abs() < 0.001);
        assert!((data.record.params0[3] - 1.0).abs() < 0.001);
        assert_eq!(data.record.params1, [0.0; 4]);
        assert_eq!(data.vertex_count(), 0);
    }

    #[test]
    fn test_from_shape_arc_progress_ring() {
        use std::f32::consts::TAU;
        let shape = Shape::progress_ring(0.6);
        let data = PolygonData::from_shape(&shape).unwrap();

        assert!((data.record.params0[0] - 0.0).abs() < 0.001);
        assert!((data.record.params0[1] - TAU * 0.6).abs() < 0.001);
        assert!((data.record.params0[2] - 0.75).abs() < 0.001);
        assert!((data.record.params0[3] - 1.0).abs() < 0.001);
    }
}
