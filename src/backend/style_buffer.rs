//! Style buffer for deduplicated instance appearance data.
//!
//! Extracts shared appearance fields from
//! [`QuadInstance`] into a GPU storage
//! buffer, reducing per-instance vertex data from 168 bytes to 68 bytes for
//! repeated-style UIs.
//!
//! # Architecture
//!
//! ```text
//! QuadInstance (168 bytes)
//!   ├── geometry fields → CompactInstance (68 bytes, vertex buffer)
//!   └── appearance fields → InstanceStyle (128 bytes, storage buffer, deduplicated)
//! ```
//!
//! The `StyleBuffer` maintains a hash map for O(1) style deduplication.
//! Identical appearance properties across many quads share a single style entry.
//!
//! # Example
//!
//! ```ignore
//! let mut styles = StyleBuffer::new(&device);
//!
//! // Same style reused across 100 list items → only 1 entry
//! let style = InstanceStyle::from_quad(&quad);
//! let id = styles.add_or_get(style); // Returns cached ID on duplicates
//!
//! let compact = CompactInstance::from_quad(&quad, id);
//! ```

use crate::backend::buffers::{CompactInstance, InstanceStyle, QuadInstance};

/// Error type for style buffer operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StyleError {
    /// GPU buffer creation failed.
    #[error("Style buffer creation failed: {0}")]
    BufferCreation(String),

    /// GPU buffer sync failed.
    #[error("Style buffer sync failed: {0}")]
    SyncFailed(String),

    /// The table was sized past what the device binds.
    #[error(transparent)]
    OverDeviceLimit(#[from] super::OverDeviceLimit),
}

/// GPU storage buffer for deduplicated instance styles.
///
/// Stores [`InstanceStyle`] entries in a GPU storage buffer, indexed by
/// style ID from [`CompactInstance::style_id`]. Uses hash-based deduplication
/// so identical styles share a single buffer entry.
///
/// # Performance
///
/// - Style table is typically tiny (<100 entries, <10KB) — fits in GPU L1 cache
/// - Hash-based dedup is O(1) per quad
/// - Buffer grows dynamically (doubles capacity when full)
/// - Only uploads to GPU when dirty
///
/// # Lifecycle
///
/// Call [`clear()`](Self::clear) at the start of each frame, then
/// [`compact()`](Self::compact) for each quad, then [`sync()`](Self::sync)
/// before rendering.
///
/// # Limit
///
/// The table holds as many appearances as the device binds, a million in
/// the 128 MiB lumina asks for. A quad whose appearance is past them, or names
/// a polygon or material its table had no row for ([`NO_ROW`](super::NO_ROW)),
/// is not drawn, and is counted for the frame's fidelity report.
pub struct StyleBuffer {
    styles: Vec<InstanceStyle>,
    /// Mirror of the rows currently resident in `gpu_buffer` so frames with
    /// unchanged styles skip GPU uploads after `clear()`.
    uploaded: Vec<InstanceStyle>,
    dedup_map: crate::hash::FastHashMap<u64, u32>,
    gpu_buffer: wgpu::Buffer,
    capacity: usize,
    /// The most rows the device binds.
    max_rows: usize,
    /// Quads compacted without a row since the last
    /// [`take_dropped`](Self::take_dropped).
    dropped: usize,
    /// Styles requested in the current frame; drives the high-cardinality
    /// deduplication bypass check once [`DEDUP_SAMPLE_THRESHOLD`] is reached.
    compacted_count: usize,
    /// When true, `add_or_get` appends directly without hashing or probing
    /// `dedup_map` until the device row ceiling is reached.
    dedup_bypassed: bool,
    dirty: bool,
}

impl StyleBuffer {
    /// Initial capacity for the style buffer.
    ///
    /// Most UIs have fewer than 64 unique styles. Typical cases:
    /// - Simple list: 3-5 styles (header, row-even, row-odd, selected, hover)
    /// - Dashboard: 10-20 styles (cards, charts, labels, buttons)
    /// - Complex table: 20-40 styles (column variants × states)
    const INITIAL_CAPACITY: usize = 64;

    /// Sample size before testing whether style cardinality is too high for
    /// hash-table deduplication to pay off (unique ratio >= 75% with >= 2×
    /// headroom under `max_rows`).
    const DEDUP_SAMPLE_THRESHOLD: usize = 1024;

    /// Creates a new style buffer.
    ///
    /// # Errors
    ///
    /// [`StyleError::OverDeviceLimit`] only for a table the device cannot
    /// bind; its rows are cut to what it binds first.
    pub fn new(device: &wgpu::Device) -> Result<Self, StyleError> {
        let max_rows = super::allocate::table_rows::<InstanceStyle>(device);
        let capacity = Self::INITIAL_CAPACITY.min(max_rows);
        Ok(Self {
            styles: Vec::with_capacity(capacity),
            uploaded: Vec::with_capacity(capacity),
            dedup_map: crate::hash::FastHashMap::with_capacity_and_hasher(
                capacity,
                Default::default(),
            ),
            gpu_buffer: Self::create_table(device, capacity)?,
            capacity,
            max_rows,
            dropped: 0,
            compacted_count: 0,
            dedup_bypassed: false,
            dirty: true,
        })
    }

    fn create_table(device: &wgpu::Device, rows: usize) -> Result<wgpu::Buffer, StyleError> {
        Ok(super::allocate::table_buffer::<InstanceStyle>(
            device,
            "Style Storage Buffer",
            rows,
        )?)
    }

    /// The polygon IDs the table's appearances read: the polygon rows the
    /// frame draws.
    pub(crate) fn polygon_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.styles.iter().map(|style| style.polygon_id)
    }

    /// The material IDs the table's appearances read: the material rows the
    /// frame draws.
    pub(crate) fn material_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.styles.iter().map(|style| style.material_id)
    }

    /// The vertex data that draws `quad`, its appearance interned in the
    /// table.
    ///
    /// A quad with no row, because the table is as long as the device binds or
    /// its polygon or material has [`NO_ROW`](super::NO_ROW), keeps its place among the
    /// instances, so the draw ranges counted over them hold, but draws
    /// nothing: an empty clip rect discards every fragment it covers. It is
    /// counted for [`take_dropped`](Self::take_dropped).
    pub fn compact(&mut self, quad: &QuadInstance) -> CompactInstance {
        self.compact_with_z(quad, quad.position[2])
    }

    /// Like [`compact`](Self::compact), replacing the output's Z coordinate
    /// with `normalized_z` so callers do not need to clone a 200-byte
    /// [`QuadInstance`] just to overwrite `position[2]`.
    #[inline]
    pub fn compact_with_z(&mut self, quad: &QuadInstance, normalized_z: f32) -> CompactInstance {
        let id = (quad.polygon_id != super::NO_ROW && quad.material_id != super::NO_ROW)
            .then(|| self.add_or_get(InstanceStyle::from_quad(quad)))
            .flatten();
        match id {
            Some(id) => {
                let mut compact = CompactInstance::from_quad(quad, id);
                compact.position[2] = normalized_z;
                compact
            }
            None => {
                self.dropped += 1;
                let mut compact = CompactInstance::from_quad(quad, 0);
                compact.position[2] = normalized_z;
                compact.clip_rect = [0.0; 4];
                compact
            }
        }
    }

    /// The quads [`compact`](Self::compact) gave no row since the last call.
    pub fn take_dropped(&mut self) -> usize {
        std::mem::take(&mut self.dropped)
    }

    /// Adds a style or returns the existing ID if an identical style exists.
    ///
    /// Uses byte-level hashing for exact deduplication. Two styles with
    /// identical field values will always share the same ID. `None` for a
    /// new style once the table is as long as the device binds.
    ///
    /// When a frame has high style cardinality (>= 75% unique over the first
    /// `DEDUP_SAMPLE_THRESHOLD` quads) and
    /// ample headroom under `max_rows`, deduplication is bypassed so unique
    /// animated quads do not pay per-quad 160-byte hashing and hash-table
    /// growth. If the table ever fills while bypassed, the dedup map is
    /// backfilled once before any style can be dropped.
    pub fn add_or_get(&mut self, style: InstanceStyle) -> Option<u32> {
        self.compacted_count += 1;

        if self.dedup_bypassed {
            if self.styles.len() < self.max_rows {
                let id = self.styles.len() as u32;
                self.styles.push(style);
                self.dirty = true;
                return Some(id);
            }
            self.backfill_dedup_map();
            self.dedup_bypassed = false;
        }

        let hash = style.dedup_hash();

        if let Some(&id) = self.dedup_map.get(&hash) {
            // Byte equality matches `dedup_hash` and compiles to SIMD `memcmp`
            // instead of 36 scalar IEEE-754 float comparisons.
            if self
                .styles
                .get(id as usize)
                .is_some_and(|existing| bytemuck::bytes_of(existing) == bytemuck::bytes_of(&style))
            {
                return Some(id);
            }
            // Hash collision — fall through to add a new entry
        }
        if self.styles.len() >= self.max_rows {
            return None;
        }

        let id = self.styles.len() as u32;
        self.styles.push(style);
        self.dedup_map.insert(hash, id);
        self.dirty = true;

        if self.compacted_count == Self::DEDUP_SAMPLE_THRESHOLD
            && self.styles.len() * 4 >= self.compacted_count * 3
            && self.styles.len() * 2 < self.max_rows
        {
            self.dedup_bypassed = true;
        }

        Some(id)
    }

    /// Populates `dedup_map` for rows appended while deduplication was bypassed.
    fn backfill_dedup_map(&mut self) {
        self.dedup_map.reserve(self.styles.len());
        for (idx, style) in self.styles.iter().enumerate() {
            self.dedup_map
                .entry(style.dedup_hash())
                .or_insert(idx as u32);
        }
    }

    /// Uploads changes to GPU if dirty.
    ///
    /// Compares the current table against the rows already resident in
    /// `gpu_buffer` so frames whose deduplicated style table is identical to
    /// the previous frame issue zero GPU writes.
    ///
    /// # Returns
    ///
    /// - `SyncResult::NoChanges` if buffer was already up-to-date
    /// - `SyncResult::Updated` if data was uploaded in place
    /// - `SyncResult::Reallocated` if the buffer was recreated (bind groups must be rebuilt)
    pub fn sync(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<super::SyncResult, StyleError> {
        self.sync_with(device, |gpu_buffer, offset, data| {
            queue.write_buffer(gpu_buffer, offset, data);
        })
    }

    /// Like [`sync`](Self::sync), routing changed rows through `uploader` onto
    /// `encoder`.
    pub(crate) fn sync_staged(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        uploader: &mut super::staging::StagingUploader,
    ) -> Result<super::SyncResult, StyleError> {
        self.sync_with(device, |gpu_buffer, offset, data| {
            uploader.write(encoder, queue, gpu_buffer, offset, data);
        })
    }

    fn sync_with(
        &mut self,
        device: &wgpu::Device,
        write_fn: impl FnOnce(&wgpu::Buffer, u64, &[u8]),
    ) -> Result<super::SyncResult, StyleError> {
        if !self.dirty {
            return Ok(super::SyncResult::NoChanges);
        }

        let reallocated = if self.styles.len() > self.capacity {
            self.grow_buffer(device)?;
            self.uploaded.clear();
            true
        } else {
            false
        };

        let first_diff = self.first_diff_index();
        self.dirty = false;

        if first_diff == self.styles.len() {
            return Ok(if reallocated {
                super::SyncResult::Reallocated
            } else {
                super::SyncResult::NoChanges
            });
        }

        let changed = &self.styles[first_diff..];
        let offset = (first_diff * std::mem::size_of::<InstanceStyle>()) as u64;
        write_fn(&self.gpu_buffer, offset, bytemuck::cast_slice(changed));

        self.uploaded.truncate(first_diff);
        self.uploaded.extend_from_slice(changed);

        Ok(if reallocated {
            super::SyncResult::Reallocated
        } else {
            super::SyncResult::Updated
        })
    }

    /// Index of the first row where `self.styles` differs byte-for-byte from
    /// what is currently resident in `self.gpu_buffer`.
    fn first_diff_index(&self) -> usize {
        let common = self.styles.len().min(self.uploaded.len());
        for i in 0..common {
            if bytemuck::bytes_of(&self.styles[i]) != bytemuck::bytes_of(&self.uploaded[i]) {
                return i;
            }
        }
        common
    }

    /// Grows the GPU buffer to accommodate more styles: twice the rows, no
    /// more than the device binds, which the styles never pass.
    fn grow_buffer(&mut self, device: &wgpu::Device) -> Result<(), StyleError> {
        let capacity = (self.capacity.max(self.styles.len()) * 2).min(self.max_rows);
        self.gpu_buffer = Self::create_table(device, capacity)?;
        self.capacity = capacity;
        Ok(())
    }

    /// Returns a reference to the underlying GPU buffer.
    pub fn gpu_buffer(&self) -> &wgpu::Buffer {
        &self.gpu_buffer
    }

    /// Returns the number of unique styles.
    pub fn len(&self) -> usize {
        self.styles.len()
    }

    /// Returns true if no styles have been added.
    pub fn is_empty(&self) -> bool {
        self.styles.is_empty()
    }

    /// Clears all styles and the dedup map.
    ///
    /// Call at the start of each frame before processing quads.
    pub fn clear(&mut self) {
        self.styles.clear();
        self.dedup_map.clear();
        self.compacted_count = 0;
        self.dedup_bypassed = false;
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use crate::api::Color;
    use crate::backend::buffers::InstanceStyle;

    fn make_style(color: Color) -> InstanceStyle {
        InstanceStyle::from_quad(&crate::backend::buffers::QuadInstance::DEFAULT.color(color))
    }

    fn make_style_with_radii(color: Color, radii: [f32; 4]) -> InstanceStyle {
        InstanceStyle {
            radii,
            ..make_style(color)
        }
    }

    // =========================================================================
    // InstanceStyle dedup_hash tests
    // =========================================================================

    #[test]
    fn identical_styles_produce_same_hash() {
        let a = make_style(Color::RED);
        let b = make_style(Color::RED);
        assert_eq!(a.dedup_hash(), b.dedup_hash());
    }

    #[test]
    fn different_color_produces_different_hash() {
        let a = make_style(Color::RED);
        let b = make_style(Color::BLUE);
        assert_ne!(a.dedup_hash(), b.dedup_hash());
    }

    #[test]
    fn different_radii_produces_different_hash() {
        let a = make_style_with_radii(Color::RED, [0.0; 4]);
        let b = make_style_with_radii(Color::RED, [8.0; 4]);
        assert_ne!(a.dedup_hash(), b.dedup_hash());
    }

    #[test]
    fn different_material_id_produces_different_hash() {
        let a = make_style(Color::RED);
        let b = InstanceStyle {
            material_id: 5,
            ..make_style(Color::RED)
        };
        assert_ne!(a.dedup_hash(), b.dedup_hash());
    }

    #[test]
    fn different_flags_produces_different_hash() {
        let a = make_style(Color::RED);
        let b = InstanceStyle {
            flags: 0xFF,
            ..make_style(Color::RED)
        };
        assert_ne!(a.dedup_hash(), b.dedup_hash());
    }

    #[test]
    fn different_texture_layer_produces_different_hash() {
        let a = make_style(Color::RED);
        let b = InstanceStyle {
            texture_layer: 3,
            ..make_style(Color::RED)
        };
        assert_ne!(a.dedup_hash(), b.dedup_hash());
    }

    #[test]
    fn different_polygon_id_produces_different_hash() {
        let a = make_style(Color::RED);
        let b = InstanceStyle {
            polygon_id: 7,
            ..make_style(Color::RED)
        };
        assert_ne!(a.dedup_hash(), b.dedup_hash());
    }

    #[test]
    fn different_transform_origin_produces_different_hash() {
        let a = make_style(Color::RED);
        let b = InstanceStyle {
            transform_origin: [0.0, 0.0, 0.0],
            ..make_style(Color::RED)
        };
        assert_ne!(a.dedup_hash(), b.dedup_hash());
    }

    #[test]
    fn different_exposure_produces_different_hash() {
        let a = make_style(Color::RED);
        let b = InstanceStyle {
            exposure: 2.0,
            ..make_style(Color::RED)
        };
        assert_ne!(a.dedup_hash(), b.dedup_hash());
    }

    #[test]
    fn different_perspective_distance_produces_different_hash() {
        let a = make_style(Color::RED);
        let b = InstanceStyle {
            perspective_distance: 800.0,
            ..make_style(Color::RED)
        };
        assert_ne!(a.dedup_hash(), b.dedup_hash());
    }

    #[test]
    fn different_vanishing_point_produces_different_hash() {
        let a = InstanceStyle {
            perspective_distance: 800.0,
            ..make_style(Color::RED)
        };
        let b = InstanceStyle {
            vanishing_point: [400.0, 300.0],
            ..a
        };
        assert_ne!(a.dedup_hash(), b.dedup_hash());
    }

    // =========================================================================
    // InstanceStyle::from_quad tests
    // =========================================================================

    #[test]
    fn from_quad_extracts_all_appearance_fields() {
        use crate::backend::buffers::QuadInstance;

        let quad = QuadInstance::new()
            .color(Color::GREEN)
            .corner_radius(12.0)
            .material(3)
            .with_texture_layer(2)
            .with_polygon(5)
            .with_exposure(1.5)
            .transform_origin(0.25, 0.75)
            .outline(2.0, Color::RED)
            .outline_offset(1.5);

        let style = InstanceStyle::from_quad(&quad);

        assert_eq!(style.color, Color::GREEN);
        assert_eq!(style.radii, [12.0, 12.0, 12.0, 12.0]);
        assert_eq!(style.material_id, 3);
        assert_eq!(style.texture_layer, 2);
        assert_eq!(style.polygon_id, 5);
        assert_eq!(style.exposure, 1.5);
        assert_eq!(style.transform_origin[0], 0.25);
        assert_eq!(style.transform_origin[1], 0.75);
        assert_eq!(style.outline_color, Color::RED);
        assert_eq!(style.outline_width, 2.0);
        assert_eq!(style.outline_offset, 1.5);
    }

    // =========================================================================
    // CompactInstance::from_quad tests
    // =========================================================================

    #[test]
    fn from_quad_extracts_geometry_fields() {
        use crate::backend::buffers::{CompactInstance, QuadInstance};

        let quad = QuadInstance::new()
            .at_3d(10.0, 20.0, 5.0)
            .size(100.0, 50.0)
            .rotation_quat([
                0.0,
                0.0,
                std::f32::consts::FRAC_1_SQRT_2,
                std::f32::consts::FRAC_1_SQRT_2,
            ])
            .scale_3d(2.0, 1.5, 1.0);

        let compact = CompactInstance::from_quad(&quad, 42);

        assert_eq!(compact.position, [10.0, 20.0, 5.0]);
        assert_eq!(compact.size, [100.0, 50.0]);
        assert_eq!(
            compact.rotation,
            [
                0.0,
                0.0,
                std::f32::consts::FRAC_1_SQRT_2,
                std::f32::consts::FRAC_1_SQRT_2
            ]
        );
        assert_eq!(compact.scale, [2.0, 1.5, 1.0]);
        assert_eq!(compact.style_id, 42);
    }

    // =========================================================================
    // Struct size verification
    // =========================================================================

    #[test]
    fn instance_style_is_160_bytes() {
        assert_eq!(std::mem::size_of::<InstanceStyle>(), 160);
    }

    #[test]
    fn compact_instance_is_68_bytes() {
        use crate::backend::buffers::CompactInstance;
        assert_eq!(std::mem::size_of::<CompactInstance>(), 68);
    }

    #[test]
    fn bandwidth_reduction_over_quad_instance() {
        use crate::backend::buffers::{CompactInstance, QuadInstance};
        let quad_size = std::mem::size_of::<QuadInstance>();
        let compact_size = std::mem::size_of::<CompactInstance>();
        // CompactInstance should be significantly smaller than QuadInstance
        assert!(
            compact_size < quad_size,
            "CompactInstance ({compact_size}) should be < QuadInstance ({quad_size})"
        );
    }

    // =========================================================================
    // StyleBuffer deduplication tests (require GPU — use logical dedup only)
    // =========================================================================

    #[test]
    fn dedup_identical_styles_share_id() {
        // Simulate StyleBuffer dedup logic without GPU
        let mut dedup_map = crate::hash::FastHashMap::<u64, u32>::default();
        let mut styles: Vec<InstanceStyle> = Vec::new();

        let style_a = make_style(Color::RED);
        let style_b = make_style(Color::RED); // identical

        // First add
        let hash_a = style_a.dedup_hash();
        let id_a = if let Some(&id) = dedup_map.get(&hash_a) {
            id
        } else {
            let id = styles.len() as u32;
            styles.push(style_a);
            dedup_map.insert(hash_a, id);
            id
        };

        // Second add — should return same ID
        let hash_b = style_b.dedup_hash();
        let id_b = if let Some(&id) = dedup_map.get(&hash_b) {
            if styles[id as usize] == style_b {
                id
            } else {
                styles.len() as u32
            }
        } else {
            let id = styles.len() as u32;
            styles.push(style_b);
            dedup_map.insert(hash_b, id);
            id
        };

        assert_eq!(id_a, id_b);
        assert_eq!(styles.len(), 1); // Only one entry
    }

    #[test]
    fn dedup_different_styles_get_unique_ids() {
        let mut dedup_map = crate::hash::FastHashMap::<u64, u32>::default();
        let mut styles: Vec<InstanceStyle> = Vec::new();

        let add = |styles: &mut Vec<InstanceStyle>,
                   dedup: &mut crate::hash::FastHashMap<u64, u32>,
                   s: InstanceStyle|
         -> u32 {
            let hash = s.dedup_hash();
            if let Some(&id) = dedup.get(&hash)
                && styles[id as usize] == s
            {
                return id;
            }
            let id = styles.len() as u32;
            styles.push(s);
            dedup.insert(hash, id);
            id
        };

        let id_red = add(&mut styles, &mut dedup_map, make_style(Color::RED));
        let id_blue = add(&mut styles, &mut dedup_map, make_style(Color::BLUE));
        let id_green = add(&mut styles, &mut dedup_map, make_style(Color::GREEN));
        let id_red2 = add(&mut styles, &mut dedup_map, make_style(Color::RED)); // duplicate

        assert_ne!(id_red, id_blue);
        assert_ne!(id_red, id_green);
        assert_ne!(id_blue, id_green);
        assert_eq!(id_red, id_red2); // Duplicate reuses same ID
        assert_eq!(styles.len(), 3); // Only 3 unique styles
    }

    // =========================================================================
    // Bandwidth simulation (the main Phase 15 value proposition)
    // =========================================================================

    #[test]
    fn bandwidth_simulation_100_item_list_5_styles() {
        use crate::backend::buffers::{CompactInstance, QuadInstance};

        let style_size = std::mem::size_of::<InstanceStyle>();
        let compact_size = std::mem::size_of::<CompactInstance>();
        let quad_size = std::mem::size_of::<QuadInstance>();

        let num_items = 100;
        let num_styles = 5;

        let before = num_items * quad_size;
        let after = num_items * compact_size + num_styles * style_size;

        let reduction = 1.0 - (after as f64 / before as f64);

        // Expected: ~44% bandwidth reduction (CompactInstance now carries clip_rect)
        assert!(
            reduction > 0.40,
            "Expected >40% reduction, got {:.1}%",
            reduction * 100.0
        );
    }

    #[test]
    fn bandwidth_simulation_1000_row_table_20_styles() {
        use crate::backend::buffers::{CompactInstance, QuadInstance};

        let style_size = std::mem::size_of::<InstanceStyle>();
        let compact_size = std::mem::size_of::<CompactInstance>();
        let quad_size = std::mem::size_of::<QuadInstance>();

        let num_items = 1000;
        let num_styles = 20;

        let before = num_items * quad_size;
        let after = num_items * compact_size + num_styles * style_size;

        let reduction = 1.0 - (after as f64 / before as f64);

        // Expected: ~47% bandwidth reduction (CompactInstance carries clip_rect too)
        assert!(
            reduction > 0.45,
            "Expected >45% reduction, got {:.1}%",
            reduction * 100.0
        );
    }

    #[test]
    fn no_regression_for_all_unique_styles() {
        use crate::backend::buffers::{CompactInstance, QuadInstance};

        let style_size = std::mem::size_of::<InstanceStyle>();
        let compact_size = std::mem::size_of::<CompactInstance>();
        let quad_size = std::mem::size_of::<QuadInstance>();

        // Worst case: every quad has a unique style (no dedup benefit)
        let num_items = 50;
        let num_styles = 50; // all unique

        let before = num_items * quad_size;
        let after = num_items * compact_size + num_styles * style_size;

        // Even with no dedup, the overhead should be modest
        // CompactInstance(68) + InstanceStyle(128) = 196 bytes vs QuadInstance(168)
        // A ~17% increase is acceptable — the style buffer fetch is cached
        let overhead_ratio = after as f64 / before as f64;
        assert!(
            overhead_ratio < 1.20,
            "Worst-case overhead {:.1}% should be <20%",
            (overhead_ratio - 1.0) * 100.0
        );
    }

    /// On a device whose buffers stop at 64 KiB the table holds `64 KiB / 160`
    /// (= 409) appearances: the next has no row, while one the table holds is
    /// still found, and a quad naming a polygon with no row is dropped too.
    /// Dropped quads keep their place and draw nothing.
    #[test]
    fn a_full_table_drops_new_appearances_and_keeps_their_place() {
        use crate::backend::buffers::QuadInstance;
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        use crate::backend::style_buffer::StyleBuffer;
        let ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(16, 16)
                .software()
                .max_buffer_size(64 * 1024),
        ))
        .expect("software GPU with 64 KiB buffers");
        let mut styles = StyleBuffer::new(ctx.device()).expect("style table");
        let cap = (64 * 1024) / std::mem::size_of::<InstanceStyle>();
        assert_eq!(cap, 409);
        let quad = |i: u32| {
            QuadInstance::DEFAULT
                .at(i as f32, 0.0)
                .color(Color::srgb(i as f32 / 1024.0, 0.0, 0.0))
        };

        let held: Vec<_> = (0..cap as u32).map(|i| styles.compact(&quad(i))).collect();
        assert_eq!(styles.take_dropped(), 0);
        let past = styles.compact(&quad(cap as u32));
        assert_eq!(past.clip_rect, [0.0; 4], "draws nothing");
        assert_eq!(past.position, quad(cap as u32).position, "keeps its place");
        assert_eq!(styles.compact(&quad(5)).style_id, held[5].style_id);
        let mut no_polygon = quad(5);
        no_polygon.polygon_id = crate::backend::NO_ROW;
        assert_eq!(styles.compact(&no_polygon).clip_rect, [0.0; 4]);
        assert_eq!(styles.take_dropped(), 2);
        assert_eq!(styles.len(), cap);

        styles
            .sync(ctx.device(), ctx.queue())
            .expect("a table the device binds");
    }

    #[test]
    fn high_cardinality_bypass_and_ceiling_backfill() {
        use crate::backend::buffers::QuadInstance;
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        use crate::backend::style_buffer::StyleBuffer;

        // 512 KiB / 160 B = 3,276 max rows — enough headroom (> 2 * 1024) for
        // the bypass to engage at sample 1,024 and still exercise the ceiling
        // backfill quickly in a unit test.
        let ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(16, 16)
                .software()
                .max_buffer_size(512 * 1024),
        ))
        .expect("software GPU with 512 KiB buffers");
        let mut styles = StyleBuffer::new(ctx.device()).expect("style table");
        let cap = (512 * 1024) / std::mem::size_of::<InstanceStyle>();
        assert_eq!(cap, 3276);

        let quad = |i: u32| {
            QuadInstance::DEFAULT
                .at(i as f32, 0.0)
                .color(Color::srgb(i as f32 / 8192.0, 0.25, 0.5))
        };

        // 1. Low-cardinality workload past sample threshold stays deduplicated.
        for i in 0..2000u32 {
            let compact = styles.compact_with_z(&quad(i % 4), 0.75);
            assert_eq!(compact.position[2], 0.75);
        }
        assert_eq!(styles.len(), 4);
        assert!(!styles.dedup_bypassed);

        // 2. High-cardinality workload engages bypass at 1,024 and fills cleanly.
        styles.clear();
        assert!(!styles.dedup_bypassed);
        let mut first_ids = Vec::with_capacity(cap);
        for i in 0..cap as u32 {
            let c = styles.compact(&quad(i));
            first_ids.push(c.style_id);
        }
        assert!(styles.dedup_bypassed);
        assert_eq!(styles.len(), cap);
        assert_eq!(styles.take_dropped(), 0);

        // 3. Re-requesting a style appended *during* bypass (index 2,000) when
        // the table is at ceiling backfills dedup_map and resolves without dropping.
        let reused = styles.compact(&quad(2000));
        assert!(!styles.dedup_bypassed);
        assert_eq!(reused.style_id, first_ids[2000]);
        assert_eq!(styles.take_dropped(), 0);

        // 4. A genuinely new style past ceiling still drops cleanly.
        let overflow = styles.compact(&quad(cap as u32 + 10));
        assert_eq!(overflow.clip_rect, [0.0; 4]);
        assert_eq!(styles.take_dropped(), 1);
    }
}
