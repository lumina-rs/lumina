//! Style buffer for deduplicated instance appearance data.
//!
//! Extracts shared appearance fields from
//! [`QuadInstance`](crate::backend::buffers::QuadInstance) into a GPU storage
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

use crate::backend::buffers::InstanceStyle;

/// Error type for style buffer operations.
#[derive(Debug, thiserror::Error)]
pub enum StyleError {
    /// GPU buffer creation failed.
    #[error("Style buffer creation failed: {0}")]
    BufferCreation(String),

    /// GPU buffer sync failed.
    #[error("Style buffer sync failed: {0}")]
    SyncFailed(String),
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
/// [`add_or_get()`](Self::add_or_get) for each quad's appearance,
/// then [`sync()`](Self::sync) before rendering.
pub struct StyleBuffer {
    styles: Vec<InstanceStyle>,
    dedup_map: crate::hash::FastHashMap<u64, u32>,
    gpu_buffer: wgpu::Buffer,
    capacity: usize,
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

    /// Creates a new style buffer.
    pub fn new(device: &wgpu::Device) -> Self {
        let capacity = Self::INITIAL_CAPACITY;
        let buffer_size = (capacity * std::mem::size_of::<InstanceStyle>()) as wgpu::BufferAddress;

        let gpu_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Style Storage Buffer"),
            size: buffer_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            styles: Vec::with_capacity(capacity),
            dedup_map: crate::hash::FastHashMap::with_capacity_and_hasher(
                capacity,
                Default::default(),
            ),
            gpu_buffer,
            capacity,
            dirty: true,
        }
    }

    /// The polygon IDs the table's appearances read: the polygon rows the
    /// frame draws.
    pub(crate) fn polygon_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.styles.iter().map(|style| style.polygon_id)
    }

    /// Adds a style or returns the existing ID if an identical style exists.
    ///
    /// Uses byte-level hashing for exact deduplication. Two styles with
    /// identical field values will always share the same ID.
    pub fn add_or_get(&mut self, style: InstanceStyle) -> u32 {
        let hash = style.dedup_hash();

        if let Some(&id) = self.dedup_map.get(&hash) {
            // Verify it's a true match (not just a hash collision)
            if self.styles[id as usize] == style {
                return id;
            }
            // Hash collision — fall through to add a new entry
        }

        let id = self.styles.len() as u32;
        self.styles.push(style);
        self.dedup_map.insert(hash, id);
        self.dirty = true;
        id
    }

    /// Uploads changes to GPU if dirty.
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
        if !self.dirty {
            return Ok(super::SyncResult::NoChanges);
        }

        let reallocated = if self.styles.len() > self.capacity {
            self.grow_buffer(device);
            true
        } else {
            false
        };

        if !self.styles.is_empty() {
            let data = bytemuck::cast_slice(&self.styles);
            queue.write_buffer(&self.gpu_buffer, 0, data);
        }

        self.dirty = false;

        Ok(if reallocated {
            super::SyncResult::Reallocated
        } else {
            super::SyncResult::Updated
        })
    }

    /// Grows the GPU buffer to accommodate more styles.
    fn grow_buffer(&mut self, device: &wgpu::Device) {
        self.capacity = self.capacity.max(self.styles.len()) * 2;
        let buffer_size =
            (self.capacity * std::mem::size_of::<InstanceStyle>()) as wgpu::BufferAddress;

        self.gpu_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Style Storage Buffer"),
            size: buffer_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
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
    fn instance_style_is_128_bytes() {
        assert_eq!(std::mem::size_of::<InstanceStyle>(), 128);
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
}
