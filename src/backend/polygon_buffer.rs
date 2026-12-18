//! Polygon storage buffer for shape primitives.
//!
//! This module provides GPU-side storage for polygon vertex data used by
//! non-rectangular shapes (triangles, stars, callouts, etc.) and lines.
//!
//! # Architecture
//!
//! Polygons follow the same pattern as materials: data is stored in a GPU
//! storage buffer and referenced by ID from `QuadInstance::polygon_id`.
//!
//! ```text
//! QuadInstance { polygon_id: 3, ... }
//!                      │
//!                      ▼
//! ┌──────────────────────────────────────────┐
//! │             PolygonBuffer                │
//! │  [0] DEFAULT  [1] ...  [2] ...  [3] ◄───┼── triangle data
//! └──────────────────────────────────────────┘
//! ```
//!
//! # Usage
//!
//! ```ignore
//! // Polygons are typically created via Style/Shape, not directly
//! let shape = Shape::triangle(TriangleDirection::Down);
//!
//! // The compositor/renderer handles polygon buffer management internally
//! ```

use bytemuck::{Pod, Zeroable};

use crate::{CapStyle, Shape, StrokePattern};

use super::table_rows::{TableRow, TableRows};

/// Identical polygons are identical bytes, interned under their hash.
impl TableRow for PolygonData {
    fn key(&self) -> u64 {
        use std::hash::Hasher;
        let mut hasher = crate::hash::FastHasher::default();
        hasher.write(bytemuck::bytes_of(self));
        hasher.finish()
    }

    fn same(&self, other: &Self) -> bool {
        bytemuck::bytes_of(self) == bytemuck::bytes_of(other)
    }
}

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

/// GPU-side polygon data for SDF rendering.
///
/// Stores vertex positions and per-vertex corner radii for arbitrary polygons.
/// Also used to store line segment data and arc parameters.
///
/// # Layout (288 bytes)
///
/// ```text
/// Bytes   0-191: 24 vertices as 12 vec4s (x0,y0,x1,y1, x2,y2,x3,y3, ...)
/// Bytes 192-287: 24 corner radii as 6 vec4s
/// ```
///
/// ## Line Shape Layout
///
/// For lines, the data is reinterpreted:
/// - `verts_01`: `[start.x, start.y, end.x, end.y]` - endpoints
/// - `verts_23`: `[cap_style, dash, gap, offset]` - stroke parameters
/// - `verts_45`: `[thickness, 0, 0, 0]` - line thickness in logical pixels
///
/// ## Arc Shape Layout
///
/// For arcs, the data is reinterpreted:
/// - `verts_01`: `[start_angle, sweep_angle, inner_radius, outer_radius]`
///
/// # WGSL Alignment
///
/// This struct uses only `f32` and `vec4<f32>` to ensure identical layout
/// between Rust and WGSL. See AGENTS.md for alignment rules.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct PolygonData {
    // === Vertices (12 vec4s = 24 vertices) ===
    /// Vertices 0-1: [v0.x, v0.y, v1.x, v1.y]
    ///
    /// For lines: [start.x, start.y, end.x, end.y]
    pub verts_01: [f32; 4],
    /// Vertices 2-3: [v2.x, v2.y, v3.x, v3.y]
    ///
    /// For lines: [cap_style, dash, gap, offset]
    pub verts_23: [f32; 4],
    /// Vertices 4-5: [v4.x, v4.y, v5.x, v5.y]
    pub verts_45: [f32; 4],
    /// Vertices 6-7: [v6.x, v6.y, v7.x, v7.y]
    pub verts_67: [f32; 4],
    /// Vertices 8-9: [v8.x, v8.y, v9.x, v9.y]
    pub verts_89: [f32; 4],
    /// Vertices 10-11: [v10.x, v10.y, v11.x, v11.y]
    pub verts_ab: [f32; 4],
    /// Vertices 12-13: [v12.x, v12.y, v13.x, v13.y]
    pub verts_cd: [f32; 4],
    /// Vertices 14-15: [v14.x, v14.y, v15.x, v15.y]
    pub verts_ef: [f32; 4],
    /// Vertices 16-17: [v16.x, v16.y, v17.x, v17.y]
    pub verts_gh: [f32; 4],
    /// Vertices 18-19: [v18.x, v18.y, v19.x, v19.y]
    pub verts_ij: [f32; 4],
    /// Vertices 20-21: [v20.x, v20.y, v21.x, v21.y]
    pub verts_kl: [f32; 4],
    /// Vertices 22-23: [v22.x, v22.y, v23.x, v23.y]
    pub verts_mn: [f32; 4],

    // === Corner Radii (6 vec4s = 24 radii) ===
    /// Radii 0-3: [r0, r1, r2, r3]
    pub radii_0: [f32; 4],
    /// Radii 4-7: [r4, r5, r6, r7]
    pub radii_1: [f32; 4],
    /// Radii 8-11: [r8, r9, r10, r11]
    pub radii_2: [f32; 4],
    /// Radii 12-15: [r12, r13, r14, r15]
    pub radii_3: [f32; 4],
    /// Radii 16-19: [r16, r17, r18, r19]
    pub radii_4: [f32; 4],
    /// Radii 20-23: [r20, r21, r22, r23]
    pub radii_5: [f32; 4],
}

impl Default for PolygonData {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl PolygonData {
    /// Default polygon data (empty/unused).
    ///
    /// This is the polygon at index 0 in any PolygonBuffer. Quads with
    /// `polygon_id = 0` and shape_type = RoundedRect/Ellipse don't use this.
    pub const DEFAULT: Self = Self {
        verts_01: [0.0; 4],
        verts_23: [0.0; 4],
        verts_45: [0.0; 4],
        verts_67: [0.0; 4],
        verts_89: [0.0; 4],
        verts_ab: [0.0; 4],
        verts_cd: [0.0; 4],
        verts_ef: [0.0; 4],
        verts_gh: [0.0; 4],
        verts_ij: [0.0; 4],
        verts_kl: [0.0; 4],
        verts_mn: [0.0; 4],
        radii_0: [0.0; 4],
        radii_1: [0.0; 4],
        radii_2: [0.0; 4],
        radii_3: [0.0; 4],
        radii_4: [0.0; 4],
        radii_5: [0.0; 4],
    };

    /// Creates polygon data from a Shape.
    ///
    /// Returns `None` for shapes that don't need polygon data (RoundedRect, Ellipse).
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
                    verts_01: [*start_angle, *sweep_angle, *inner_radius, *outer_radius],
                    verts_23: [cap_value, 0.0, 0.0, 0.0],
                    verts_45: [0.0; 4],
                    verts_67: [0.0; 4],
                    verts_89: [0.0; 4],
                    verts_ab: [0.0; 4],
                    verts_cd: [0.0; 4],
                    verts_ef: [0.0; 4],
                    verts_gh: [0.0; 4],
                    verts_ij: [0.0; 4],
                    verts_kl: [0.0; 4],
                    verts_mn: [0.0; 4],
                    radii_0: [0.0; 4],
                    radii_1: [0.0; 4],
                    radii_2: [0.0; 4],
                    radii_3: [0.0; 4],
                    radii_4: [0.0; 4],
                    radii_5: [0.0; 4],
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
                    verts_01: [start.0, start.1, end.0, end.1],
                    verts_23: [cap_value, 0.0, 0.0, 0.0], // cap, dash, gap, offset
                    verts_45: [*thickness, 0.0, 0.0, 0.0], // thickness in logical pixels
                    verts_67: [0.0; 4],
                    verts_89: [0.0; 4],
                    verts_ab: [0.0; 4],
                    verts_cd: [0.0; 4],
                    verts_ef: [0.0; 4],
                    verts_gh: [0.0; 4],
                    verts_ij: [0.0; 4],
                    verts_kl: [0.0; 4],
                    verts_mn: [0.0; 4],
                    radii_0: [0.0; 4],
                    radii_1: [0.0; 4],
                    radii_2: [0.0; 4],
                    radii_3: [0.0; 4],
                    radii_4: [0.0; 4],
                    radii_5: [0.0; 4],
                })
            }

            Shape::Polygon(poly) => {
                let vertices = &poly.vertices;
                let radii = &poly.radii;
                Some(Self {
                    verts_01: [
                        vertices.first().map_or(0.0, |v| v.0),
                        vertices.first().map_or(0.0, |v| v.1),
                        vertices.get(1).map_or(0.0, |v| v.0),
                        vertices.get(1).map_or(0.0, |v| v.1),
                    ],
                    verts_23: [
                        vertices.get(2).map_or(0.0, |v| v.0),
                        vertices.get(2).map_or(0.0, |v| v.1),
                        vertices.get(3).map_or(0.0, |v| v.0),
                        vertices.get(3).map_or(0.0, |v| v.1),
                    ],
                    verts_45: [
                        vertices.get(4).map_or(0.0, |v| v.0),
                        vertices.get(4).map_or(0.0, |v| v.1),
                        vertices.get(5).map_or(0.0, |v| v.0),
                        vertices.get(5).map_or(0.0, |v| v.1),
                    ],
                    verts_67: [
                        vertices.get(6).map_or(0.0, |v| v.0),
                        vertices.get(6).map_or(0.0, |v| v.1),
                        vertices.get(7).map_or(0.0, |v| v.0),
                        vertices.get(7).map_or(0.0, |v| v.1),
                    ],
                    verts_89: [
                        vertices.get(8).map_or(0.0, |v| v.0),
                        vertices.get(8).map_or(0.0, |v| v.1),
                        vertices.get(9).map_or(0.0, |v| v.0),
                        vertices.get(9).map_or(0.0, |v| v.1),
                    ],
                    verts_ab: [
                        vertices.get(10).map_or(0.0, |v| v.0),
                        vertices.get(10).map_or(0.0, |v| v.1),
                        vertices.get(11).map_or(0.0, |v| v.0),
                        vertices.get(11).map_or(0.0, |v| v.1),
                    ],
                    verts_cd: [
                        vertices.get(12).map_or(0.0, |v| v.0),
                        vertices.get(12).map_or(0.0, |v| v.1),
                        vertices.get(13).map_or(0.0, |v| v.0),
                        vertices.get(13).map_or(0.0, |v| v.1),
                    ],
                    verts_ef: [
                        vertices.get(14).map_or(0.0, |v| v.0),
                        vertices.get(14).map_or(0.0, |v| v.1),
                        vertices.get(15).map_or(0.0, |v| v.0),
                        vertices.get(15).map_or(0.0, |v| v.1),
                    ],
                    verts_gh: [
                        vertices.get(16).map_or(0.0, |v| v.0),
                        vertices.get(16).map_or(0.0, |v| v.1),
                        vertices.get(17).map_or(0.0, |v| v.0),
                        vertices.get(17).map_or(0.0, |v| v.1),
                    ],
                    verts_ij: [
                        vertices.get(18).map_or(0.0, |v| v.0),
                        vertices.get(18).map_or(0.0, |v| v.1),
                        vertices.get(19).map_or(0.0, |v| v.0),
                        vertices.get(19).map_or(0.0, |v| v.1),
                    ],
                    verts_kl: [
                        vertices.get(20).map_or(0.0, |v| v.0),
                        vertices.get(20).map_or(0.0, |v| v.1),
                        vertices.get(21).map_or(0.0, |v| v.0),
                        vertices.get(21).map_or(0.0, |v| v.1),
                    ],
                    verts_mn: [
                        vertices.get(22).map_or(0.0, |v| v.0),
                        vertices.get(22).map_or(0.0, |v| v.1),
                        vertices.get(23).map_or(0.0, |v| v.0),
                        vertices.get(23).map_or(0.0, |v| v.1),
                    ],
                    radii_0: [
                        radii.first().copied().unwrap_or(0.0),
                        radii.get(1).copied().unwrap_or(0.0),
                        radii.get(2).copied().unwrap_or(0.0),
                        radii.get(3).copied().unwrap_or(0.0),
                    ],
                    radii_1: [
                        radii.get(4).copied().unwrap_or(0.0),
                        radii.get(5).copied().unwrap_or(0.0),
                        radii.get(6).copied().unwrap_or(0.0),
                        radii.get(7).copied().unwrap_or(0.0),
                    ],
                    radii_2: [
                        radii.get(8).copied().unwrap_or(0.0),
                        radii.get(9).copied().unwrap_or(0.0),
                        radii.get(10).copied().unwrap_or(0.0),
                        radii.get(11).copied().unwrap_or(0.0),
                    ],
                    radii_3: [
                        radii.get(12).copied().unwrap_or(0.0),
                        radii.get(13).copied().unwrap_or(0.0),
                        radii.get(14).copied().unwrap_or(0.0),
                        radii.get(15).copied().unwrap_or(0.0),
                    ],
                    radii_4: [
                        radii.get(16).copied().unwrap_or(0.0),
                        radii.get(17).copied().unwrap_or(0.0),
                        radii.get(18).copied().unwrap_or(0.0),
                        radii.get(19).copied().unwrap_or(0.0),
                    ],
                    radii_5: [
                        radii.get(20).copied().unwrap_or(0.0),
                        radii.get(21).copied().unwrap_or(0.0),
                        radii.get(22).copied().unwrap_or(0.0),
                        radii.get(23).copied().unwrap_or(0.0),
                    ],
                })
            }
        }
    }

    /// Creates polygon data from a Shape with stroke pattern (for lines).
    pub fn from_shape_with_stroke(shape: &Shape, stroke: &StrokePattern) -> Option<Self> {
        let mut data = Self::from_shape(shape)?;

        // Apply stroke pattern to lines
        if let Shape::Line { .. } = shape {
            data.verts_23[1] = stroke.dash;
            data.verts_23[2] = stroke.gap;
            data.verts_23[3] = stroke.offset;
        }

        Some(data)
    }

    /// Sets the stroke pattern for a line.
    pub fn with_stroke_pattern(mut self, stroke: &StrokePattern) -> Self {
        self.verts_23[1] = stroke.dash;
        self.verts_23[2] = stroke.gap;
        self.verts_23[3] = stroke.offset;
        self
    }
}

/// GPU storage buffer for polygon vertex data, indexed by
/// [`QuadInstance::polygon_id`](crate::backend::buffers::QuadInstance::polygon_id).
///
/// Identical polygons share a row. A polygon a quad registers through
/// [`Quad::to_instance`](crate::Quad::to_instance) lives while render calls
/// draw it; one added here is pinned and lives until
/// [`unpin_all`](Self::unpin_all). The table therefore holds what one render
/// call draws plus the pinned rows, however long the compositor runs, and
/// uploads only the rows that changed.
pub struct PolygonBuffer {
    rows: TableRows<PolygonData>,
    gpu_buffer: wgpu::Buffer,
    capacity: usize,
    /// The most rows the device binds.
    max_rows: usize,
}

impl PolygonBuffer {
    /// Initial capacity for the polygon buffer.
    const INITIAL_CAPACITY: usize = 64;

    /// Creates a new polygon buffer with default polygon at index 0.
    ///
    /// # Arguments
    /// * `device` - The wgpu device for buffer creation
    ///
    /// # Errors
    /// Returns `PolygonError::BufferCreation` if GPU buffer allocation fails.
    pub fn new(device: &wgpu::Device) -> Result<Self, PolygonError> {
        let max_rows = super::allocate::table_rows::<PolygonData>(device);
        let capacity = Self::INITIAL_CAPACITY.min(max_rows);
        Ok(Self {
            rows: TableRows::new(PolygonData::DEFAULT, max_rows),
            gpu_buffer: Self::create_table(device, capacity)?,
            capacity,
            max_rows,
        })
    }

    fn create_table(device: &wgpu::Device, rows: usize) -> Result<wgpu::Buffer, PolygonError> {
        Ok(super::allocate::table_buffer::<PolygonData>(
            device,
            "Polygon Storage Buffer",
            rows,
        )?)
    }

    /// Adds a polygon, pinned, and returns its ID.
    ///
    /// A pinned row stays until [`unpin_all`](Self::unpin_all), whether or not
    /// render calls draw it, so the ID can live in a hand-built
    /// `QuadInstance` across frames. Identical polygons share a row: adding
    /// one twice returns the same ID, and so does a quad of the same shape
    /// converted with [`Quad::to_instance`](crate::Quad::to_instance).
    ///
    /// A new polygon in a table as long as the device binds (half a million
    /// rows in the 128 MiB lumina asks for) has no row: the ID is
    /// [`NO_ROW`](super::NO_ROW), and a quad using it is not drawn.
    pub fn add(&mut self, polygon: PolygonData) -> u32 {
        self.rows.intern(polygon, true).unwrap_or(super::NO_ROW)
    }

    /// Adds polygon data from a Shape, pinned, and returns its ID.
    ///
    /// Returns 0 (default) if the shape doesn't need polygon data.
    pub fn add_shape(&mut self, shape: &Shape) -> u32 {
        if let Some(data) = PolygonData::from_shape(shape) {
            self.add(data)
        } else {
            0 // RoundedRect and Ellipse don't use polygon data
        }
    }

    /// Adds polygon data from a Shape with stroke pattern, pinned, and returns its ID.
    ///
    /// Returns 0 (default) if the shape doesn't need polygon data.
    pub fn add_shape_with_stroke(&mut self, shape: &Shape, stroke: &StrokePattern) -> u32 {
        if let Some(data) = PolygonData::from_shape_with_stroke(shape, stroke) {
            self.add(data)
        } else {
            0
        }
    }

    /// Registers a polygon for the current render call and returns its ID.
    ///
    /// The row lives while render calls draw it: an instance converted once
    /// and drawn every frame keeps it. A render call that neither registers
    /// nor draws it frees it, and a later row may then take the ID. A new
    /// polygon in a full table gets [`NO_ROW`](super::NO_ROW), as in
    /// [`add`](Self::add).
    pub(crate) fn intern(&mut self, polygon: PolygonData) -> u32 {
        self.rows.intern(polygon, false).unwrap_or(super::NO_ROW)
    }

    /// Ends a render call once it has recorded its draws: keeps the rows
    /// `drawn` names, and frees every unpinned row the call neither
    /// registered nor drew.
    ///
    /// Callers submit a render call's encoder before the next compositor entry
    /// writes rows, so a freed ID taken by a later row is never written ahead
    /// of draws that read the row it held.
    pub(crate) fn end_render_call(&mut self, drawn: impl IntoIterator<Item = u32>) {
        self.rows.mark_drawn(drawn);
        self.rows.end_call(|_| {});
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

    /// Uploads the rows written since the last sync.
    ///
    /// # Arguments
    /// * `device` - The wgpu device (needed if buffer needs to grow)
    /// * `queue` - The wgpu queue for buffer writes
    ///
    /// # Returns
    /// - `SyncResult::NoChanges` if buffer was already up-to-date
    /// - `SyncResult::Updated` if data was uploaded in place
    /// - `SyncResult::Reallocated` if the buffer was recreated (bind groups must be rebuilt)
    ///
    /// # Errors
    /// Returns `PolygonError::SyncFailed` if buffer operations fail.
    pub fn sync(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<super::SyncResult, PolygonError> {
        let Some(written) = self.rows.take_written() else {
            return Ok(super::SyncResult::NoChanges);
        };

        if self.rows.rows().len() > self.capacity {
            self.grow_buffer(device)?;
            queue.write_buffer(&self.gpu_buffer, 0, bytemuck::cast_slice(self.rows.rows()));
            return Ok(super::SyncResult::Reallocated);
        }

        let offset = (written.start * std::mem::size_of::<PolygonData>()) as wgpu::BufferAddress;
        if let Some(rows) = self.rows.rows().get(written) {
            queue.write_buffer(&self.gpu_buffer, offset, bytemuck::cast_slice(rows));
        }
        Ok(super::SyncResult::Updated)
    }

    /// Grows the GPU buffer to accommodate more polygons: twice the rows,
    /// no more than the device binds, which the rows never pass.
    fn grow_buffer(&mut self, device: &wgpu::Device) -> Result<(), PolygonError> {
        let capacity = (self.capacity.max(self.rows.rows().len()) * 2).min(self.max_rows);
        self.gpu_buffer = Self::create_table(device, capacity)?;
        self.capacity = capacity;
        Ok(())
    }

    /// Returns a reference to the underlying GPU buffer.
    ///
    /// Use this to create bind groups for shader access.
    pub fn gpu_buffer(&self) -> &wgpu::Buffer {
        &self.gpu_buffer
    }

    /// Returns the number of live polygons, the default at index 0 included.
    pub fn len(&self) -> usize {
        self.rows.live()
    }

    /// Returns true if only the default polygon is live.
    pub fn is_empty(&self) -> bool {
        self.len() <= 1
    }

    /// Returns true if rows were written since the last sync.
    pub fn is_dirty(&self) -> bool {
        self.rows.has_written()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TriangleDirection;

    #[test]
    fn test_polygon_data_size() {
        // Verify the struct is exactly 288 bytes as documented
        assert_eq!(std::mem::size_of::<PolygonData>(), 288);
    }

    #[test]
    fn test_polygon_data_default() {
        let data = PolygonData::DEFAULT;
        assert_eq!(data.verts_01, [0.0; 4]);
        assert_eq!(data.radii_0, [0.0; 4]);
    }

    #[test]
    fn test_from_shape_rounded_rect() {
        let data = PolygonData::from_shape(&Shape::RoundedRect);
        assert!(data.is_none());
    }

    #[test]
    fn test_from_shape_ellipse() {
        let data = PolygonData::from_shape(&Shape::Ellipse);
        assert!(data.is_none());
    }

    #[test]
    fn test_from_shape_line() {
        let shape = Shape::line((0.1, 0.2), (0.9, 0.8), CapStyle::Round);
        let data = PolygonData::from_shape(&shape).unwrap();

        assert!((data.verts_01[0] - 0.1).abs() < 0.001);
        assert!((data.verts_01[1] - 0.2).abs() < 0.001);
        assert!((data.verts_01[2] - 0.9).abs() < 0.001);
        assert!((data.verts_01[3] - 0.8).abs() < 0.001);
        assert!((data.verts_23[0] - 0.0).abs() < 0.001); // Round cap = 0
        assert!((data.verts_45[0] - 1.0).abs() < 0.001); // Default thickness = 1.0
    }

    #[test]
    fn test_from_shape_line_thickness() {
        // Custom thickness via builder
        let shape = Shape::line_diagonal_down().thickness(4.0);
        let data = PolygonData::from_shape(&shape).unwrap();
        assert!((data.verts_45[0] - 4.0).abs() < 0.001);

        // Thick horizontal line
        let thick = Shape::line_horizontal().thickness(8.0);
        let data = PolygonData::from_shape(&thick).unwrap();
        assert!((data.verts_45[0] - 8.0).abs() < 0.001);
    }

    #[test]
    fn test_from_shape_line_cap_styles() {
        let round = Shape::line((0.0, 0.0), (1.0, 1.0), CapStyle::Round);
        let square = Shape::line((0.0, 0.0), (1.0, 1.0), CapStyle::Square);
        let flat = Shape::line((0.0, 0.0), (1.0, 1.0), CapStyle::Flat);

        assert!((PolygonData::from_shape(&round).unwrap().verts_23[0] - 0.0).abs() < 0.001);
        assert!((PolygonData::from_shape(&square).unwrap().verts_23[0] - 1.0).abs() < 0.001);
        assert!((PolygonData::from_shape(&flat).unwrap().verts_23[0] - 2.0).abs() < 0.001);
    }

    #[test]
    fn test_from_shape_triangle() {
        let shape = Shape::triangle(TriangleDirection::Up);
        let data = PolygonData::from_shape(&shape).unwrap();

        // Triangle pointing up: top vertex at (0.5, 0.0)
        assert!((data.verts_01[0] - 0.5).abs() < 0.001);
        assert!((data.verts_01[1] - 0.0).abs() < 0.001);
    }

    /// The `polygon_id` lowering in `Quad::to_instance` calls
    /// `from_shape_with_stroke(...).map(...).unwrap_or(0)`, but only for shapes
    /// where `needs_polygon_buffer()` is true. That `unwrap_or(0)` is safe only
    /// while `from_shape()` returns `Some` for exactly those variants — otherwise
    /// a shape that claims to need the buffer but lowers to `None` renders as
    /// polygon slot 0 (the first registered polygon) instead of failing. The two
    /// live in separate `match`es in separate files; this pins their agreement so
    /// a new `Shape` variant that reports one but not the other trips here rather
    /// than the shipping fallback.
    #[test]
    fn needs_polygon_buffer_agrees_with_from_shape() {
        // The exhaustive match forces this list to grow with any new variant:
        // adding one makes the match non-exhaustive and fails the build here.
        fn assert_covered(shape: &Shape) {
            match shape {
                Shape::RoundedRect
                | Shape::Ellipse
                | Shape::Line { .. }
                | Shape::Polygon(_)
                | Shape::Arc { .. } => {}
            }
        }

        let samples = [
            Shape::RoundedRect,
            Shape::Ellipse,
            Shape::line((0.0, 0.0), (1.0, 1.0), CapStyle::Round),
            Shape::triangle(TriangleDirection::Up),
            Shape::arc(0.0, 1.0, 0.5, 1.0),
        ];

        for shape in &samples {
            assert_covered(shape);
            assert_eq!(
                shape.needs_polygon_buffer(),
                PolygonData::from_shape(shape).is_some(),
                "needs_polygon_buffer() disagrees with from_shape() for {shape:?} — \
                 the unwrap_or(0) fallback in Quad::to_instance would silently mask \
                 this shape to polygon slot 0"
            );
        }
    }

    #[test]
    fn test_from_shape_with_stroke() {
        let shape = Shape::line_horizontal();
        let stroke = StrokePattern::dashed(8.0, 4.0).with_offset(2.0);

        let data = PolygonData::from_shape_with_stroke(&shape, &stroke).unwrap();

        assert!((data.verts_23[1] - 8.0).abs() < 0.001); // dash
        assert!((data.verts_23[2] - 4.0).abs() < 0.001); // gap
        assert!((data.verts_23[3] - 2.0).abs() < 0.001); // offset
    }

    #[test]
    fn test_with_stroke_pattern() {
        let data = PolygonData::DEFAULT.with_stroke_pattern(&StrokePattern::dotted(3.0));
        assert!((data.verts_23[1] - 3.0).abs() < 0.001);
        assert!((data.verts_23[2] - 3.0).abs() < 0.001);
    }

    #[test]
    fn test_from_shape_arc() {
        let shape = Shape::arc(0.5, 3.0, 0.75, 1.0);
        let data = PolygonData::from_shape(&shape).unwrap();

        assert!((data.verts_01[0] - 0.5).abs() < 0.001); // start_angle
        assert!((data.verts_01[1] - 3.0).abs() < 0.001); // sweep_angle
        assert!((data.verts_01[2] - 0.75).abs() < 0.001); // inner_radius
        assert!((data.verts_01[3] - 1.0).abs() < 0.001); // outer_radius

        // Remaining fields should be zero
        assert_eq!(data.verts_23, [0.0; 4]);
        assert_eq!(data.verts_45, [0.0; 4]);
        assert_eq!(data.radii_0, [0.0; 4]);
    }

    #[test]
    fn test_from_shape_arc_progress_ring() {
        use std::f32::consts::TAU;
        let shape = Shape::progress_ring(0.6);
        let data = PolygonData::from_shape(&shape).unwrap();

        assert!((data.verts_01[0] - 0.0).abs() < 0.001); // start at top
        assert!((data.verts_01[1] - TAU * 0.6).abs() < 0.001); // 60% sweep
        assert!((data.verts_01[2] - 0.75).abs() < 0.001); // inner
        assert!((data.verts_01[3] - 1.0).abs() < 0.001); // outer
    }
}
