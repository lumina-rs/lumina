//! Occlusion tracking for render graph culling.
//!
//! This module provides efficient occlusion culling to skip rendering content
//! that is completely hidden behind opaque layers. Key benefits:
//!
//! - Skip wallpaper rendering when fullscreen window covers it
//! - Skip blur passes for regions that won't be visible
//! - Reduce pixel shader work by identifying occluded regions
//!
//! # Example
//!
//! ```ignore
//! use lumina::compositor::occlusion::{OcclusionTracker, OpaqueRegion};
//! use lumina::layout::Rect;
//!
//! let mut tracker = OcclusionTracker::new(1920.0, 1080.0);
//!
//! // Add a fullscreen opaque window at z=10
//! tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 1920.0, 1080.0, 10));
//!
//! // Check if wallpaper (z=0) is visible
//! let wallpaper_bounds = Rect::new(0.0, 0.0, 1920.0, 1080.0);
//! assert!(tracker.is_fully_occluded(&wallpaper_bounds, 0));
//! ```

use crate::backend::buffers::QuadInstance;
use crate::layout::Rect;

/// A rectangular region that is fully opaque (alpha = 1.0).
///
/// Opaque regions block visibility of everything behind them (lower z-index),
/// allowing the compositor to skip rendering occluded content.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpaqueRegion {
    /// Bounding box in logical pixels.
    pub bounds: Rect,
    /// Z-order (higher = closer to viewer, occludes lower z-index content).
    pub z_index: i32,
}

impl OpaqueRegion {
    /// Creates a new opaque region.
    ///
    /// # Arguments
    ///
    /// * `x`, `y` - Position in logical pixels (top-left corner)
    /// * `width`, `height` - Size in logical pixels
    /// * `z_index` - Z-order for depth sorting (higher = closer to viewer)
    pub fn new(x: f32, y: f32, width: f32, height: f32, z_index: i32) -> Self {
        Self {
            bounds: Rect::new(x, y, width, height),
            z_index,
        }
    }

    /// Creates an opaque region from a Rect and z-index.
    pub fn from_rect(bounds: Rect, z_index: i32) -> Self {
        Self { bounds, z_index }
    }

    /// Creates an opaque region from a quad's bounds.
    ///
    /// For quads with rounded corners, returns the inscribed rectangle that is
    /// guaranteed to be fully opaque. This is conservative - the actual opaque
    /// area may be larger, but we guarantee no false positives.
    ///
    /// # Arguments
    ///
    /// * `x`, `y` - Position in logical pixels
    /// * `width`, `height` - Size in logical pixels
    /// * `max_corner_radius` - Maximum corner radius (use 0 for sharp corners)
    /// * `z_index` - Z-order for depth sorting
    ///
    /// # Returns
    ///
    /// `None` if the inscribed rectangle would have zero or negative area
    /// (e.g., a quad that is too small relative to its corner radius).
    pub fn from_quad_bounds(
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        max_corner_radius: f32,
        z_index: i32,
    ) -> Option<Self> {
        if max_corner_radius > 0.0 {
            // Use inscribed rectangle for rounded quads
            let inset = max_corner_radius;
            let inner_width = width - inset * 2.0;
            let inner_height = height - inset * 2.0;

            // If the inner rect has no area, this quad can't occlude anything
            if inner_width <= 0.0 || inner_height <= 0.0 {
                return None;
            }

            Some(Self::new(
                x + inset,
                y + inset,
                inner_width,
                inner_height,
                z_index,
            ))
        } else {
            Some(Self::new(x, y, width, height, z_index))
        }
    }
}

/// Result of checking whether a region is occluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcclusionResult {
    /// Region is completely visible (no occlusion from layers above).
    Visible,
    /// Region is partially occluded by one or more layers above.
    PartiallyOccluded,
    /// Region is completely occluded and can be skipped entirely.
    FullyOccluded,
}

/// Tracks opaque regions for occlusion culling.
///
/// The tracker maintains a list of opaque regions and provides efficient queries
/// to determine what's visible. Regions are sorted by z-order (front-to-back)
/// for correct occlusion testing.
///
/// # Usage Pattern
///
/// 1. Create a tracker for your viewport size
/// 2. Add opaque regions (typically from front-to-back, but order doesn't matter)
/// 3. Query visibility for regions you want to render
/// 4. Skip rendering fully occluded content
/// 5. Clear the tracker for the next frame
///
/// # Example
///
/// ```ignore
/// let mut tracker = OcclusionTracker::new(1920.0, 1080.0);
///
/// // Desktop compositor scenario:
/// // - Wallpaper at z=0
/// // - Dock (glass panel) at z=5
/// // - Fullscreen window at z=10
///
/// tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 1920.0, 1080.0, 10)); // Window
/// // Note: dock is glass, so NOT added as opaque
///
/// // Query: is wallpaper visible?
/// let wallpaper = Rect::new(0.0, 0.0, 1920.0, 1080.0);
/// if tracker.is_fully_occluded(&wallpaper, 0) {
///     // Skip wallpaper rendering entirely!
/// }
///
/// // Next frame
/// tracker.clear();
/// ```
#[derive(Debug, Clone)]
pub struct OcclusionTracker {
    /// Opaque regions (sorted front-to-back when dirty flag is cleared).
    regions: Vec<OpaqueRegion>,
    /// Viewport dimensions in logical pixels.
    viewport: (f32, f32),
    /// Whether the tracker needs re-sorting.
    dirty: bool,
}

impl OcclusionTracker {
    /// Creates a new occlusion tracker for the given viewport.
    ///
    /// # Arguments
    ///
    /// * `width`, `height` - Viewport dimensions in logical pixels
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            regions: Vec::with_capacity(64),
            viewport: (width, height),
            dirty: false,
        }
    }

    /// Resizes the viewport.
    ///
    /// Does not clear existing regions - call `clear()` if needed.
    pub fn resize(&mut self, width: f32, height: f32) {
        self.viewport = (width, height);
    }

    /// Returns the viewport dimensions as (width, height).
    #[inline]
    pub fn viewport(&self) -> (f32, f32) {
        self.viewport
    }

    /// Clears all tracked regions for a new frame.
    pub fn clear(&mut self) {
        self.regions.clear();
        self.dirty = false;
    }

    /// Adds an opaque region.
    ///
    /// Regions can be added in any order - they will be sorted by z-index
    /// when queries are performed.
    pub fn add_opaque(&mut self, region: OpaqueRegion) {
        self.regions.push(region);
        self.dirty = true;
    }

    /// Returns the number of tracked opaque regions.
    #[inline]
    pub fn region_count(&self) -> usize {
        self.regions.len()
    }

    /// Queries the visibility of a region at the given z-index.
    ///
    /// Returns whether the region is visible, partially occluded,
    /// or fully occluded by regions in front of it (higher z-index).
    ///
    /// # Arguments
    ///
    /// * `bounds` - The region to test
    /// * `z_index` - The z-index of the region being tested
    pub fn query_visibility(&mut self, bounds: &Rect, z_index: i32) -> OcclusionResult {
        self.ensure_sorted();

        let total_area = bounds.area();
        if total_area <= 0.0 {
            return OcclusionResult::FullyOccluded;
        }

        // Calculate total covered area (conservative - may overcount overlapping occluders)
        let mut covered_area = 0.0f32;

        for region in &self.regions {
            // Only regions in front (higher z) can occlude this region
            if region.z_index <= z_index {
                // Regions are sorted front-to-back, so we can stop here
                break;
            }

            // Calculate intersection area
            if let Some(intersection) = bounds.intersection(&region.bounds) {
                covered_area += intersection.area();
            }
        }

        // Conservative coverage ratio (may be > 1.0 due to overlapping occluders)
        let coverage_ratio = (covered_area / total_area).min(1.0);

        if coverage_ratio >= 0.999 {
            OcclusionResult::FullyOccluded
        } else if coverage_ratio > 0.0 {
            OcclusionResult::PartiallyOccluded
        } else {
            OcclusionResult::Visible
        }
    }

    /// Returns true if the region is completely occluded at the given z-index.
    ///
    /// This is a convenience method equivalent to:
    /// ```ignore
    /// tracker.query_visibility(bounds, z_index) == OcclusionResult::FullyOccluded
    /// ```
    #[inline]
    pub fn is_fully_occluded(&mut self, bounds: &Rect, z_index: i32) -> bool {
        self.query_visibility(bounds, z_index) == OcclusionResult::FullyOccluded
    }

    /// Returns true if the entire viewport is occluded at the given z-index.
    ///
    /// Useful for skipping background layer rendering when a fullscreen
    /// opaque window is active.
    ///
    /// # Example
    ///
    /// ```ignore
    /// if tracker.is_viewport_occluded(0) {
    ///     // Skip wallpaper rendering - fullscreen window covers everything
    /// }
    /// ```
    pub fn is_viewport_occluded(&mut self, z_index: i32) -> bool {
        let viewport_rect = Rect::new(0.0, 0.0, self.viewport.0, self.viewport.1);
        self.is_fully_occluded(&viewport_rect, z_index)
    }

    /// Batch query for multiple regions.
    ///
    /// More efficient than individual `query_visibility` calls when checking
    /// many regions, as it sorts once and queries many.
    ///
    /// # Arguments
    ///
    /// * `queries` - Pairs of (bounds, z_index) to check
    ///
    /// # Returns
    ///
    /// Vector of `OcclusionResult` in the same order as input queries.
    pub fn query_visibility_batch(&mut self, queries: &[(Rect, i32)]) -> Vec<OcclusionResult> {
        self.ensure_sorted();
        queries
            .iter()
            .map(|(bounds, z)| self.query_visibility_internal(bounds, *z))
            .collect()
    }

    /// Returns an iterator over regions that are at least partially visible.
    ///
    /// Filters out regions that are fully occluded by layers above.
    /// Useful for batch-processing only the visible subset of a layer.
    ///
    /// # Arguments
    ///
    /// * `rects` - The regions to filter
    /// * `z_index` - The z-index of all regions being tested
    pub fn filter_visible<'a>(
        &'a mut self,
        rects: &'a [Rect],
        z_index: i32,
    ) -> impl Iterator<Item = (usize, &'a Rect)> + 'a {
        self.ensure_sorted();

        rects.iter().enumerate().filter(move |(_, rect)| {
            self.query_visibility_internal(rect, z_index) != OcclusionResult::FullyOccluded
        })
    }

    /// Ensures regions are sorted front-to-back (highest z-index first).
    fn ensure_sorted(&mut self) {
        if self.dirty {
            // Sort front-to-back (higher z_index first) for early-exit optimization
            self.regions.sort_by_key(|r| std::cmp::Reverse(r.z_index));
            self.dirty = false;
        }
    }

    /// Internal visibility query that assumes regions are already sorted.
    fn query_visibility_internal(&self, bounds: &Rect, z_index: i32) -> OcclusionResult {
        let total_area = bounds.area();
        if total_area <= 0.0 {
            return OcclusionResult::FullyOccluded;
        }

        let mut covered_area = 0.0f32;

        for region in &self.regions {
            if region.z_index <= z_index {
                break; // Already sorted, no more occluders
            }

            if let Some(intersection) = bounds.intersection(&region.bounds) {
                covered_area += intersection.area();
            }
        }

        let coverage_ratio = (covered_area / total_area).min(1.0);

        if coverage_ratio >= 0.999 {
            OcclusionResult::FullyOccluded
        } else if coverage_ratio > 0.0 {
            OcclusionResult::PartiallyOccluded
        } else {
            OcclusionResult::Visible
        }
    }

    /// Populates the tracker from sorted quad instances.
    ///
    /// Scans all quads and adds opaque ones as occluder regions. Only
    /// RoundedRect shapes (shape_type == 0) with fully opaque color and no
    /// special material effects are considered opaque.
    ///
    /// The tracker is cleared before populating. Quads are processed
    /// in the order provided; the tracker sorts internally by z-index.
    ///
    /// # Arguments
    ///
    /// * `sorted_quads` - Quad instances (typically from `SortedRenderData.sorted_quads`)
    pub fn populate_from_instances(&mut self, sorted_quads: &[QuadInstance]) {
        self.clear();
        for quad in sorted_quads {
            if !quad.is_opaque_for_occlusion() {
                continue;
            }
            let max_radius = quad.radii.iter().copied().fold(0.0f32, f32::max);
            if let Some(region) = OpaqueRegion::from_quad_bounds(
                quad.position[0],
                quad.position[1],
                quad.size[0],
                quad.size[1],
                max_radius,
                quad.position[2] as i32,
            ) {
                self.add_opaque(region);
            }
        }
    }

    /// Checks if a backdrop blur region is fully occluded by foreground content.
    ///
    /// Used during render plan execution to skip expensive blur passes when
    /// opaque content above the region completely covers it.
    ///
    /// # Arguments
    ///
    /// * `region_rect` - The backdrop region bounds in logical pixels
    /// * `z_threshold` - The z-index threshold separating background from foreground.
    ///   Content above this threshold can occlude the region.
    pub fn is_region_occluded(&mut self, region_rect: &Rect, z_threshold: i32) -> bool {
        self.is_fully_occluded(region_rect, z_threshold)
    }
}

impl Default for OcclusionTracker {
    fn default() -> Self {
        Self::new(0.0, 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_region_new() {
        let region = OpaqueRegion::new(10.0, 20.0, 100.0, 50.0, 5);
        assert_eq!(region.bounds.x, 10.0);
        assert_eq!(region.bounds.y, 20.0);
        assert_eq!(region.bounds.width, 100.0);
        assert_eq!(region.bounds.height, 50.0);
        assert_eq!(region.z_index, 5);
    }

    #[test]
    fn opaque_region_from_rect() {
        let rect = Rect::new(10.0, 20.0, 100.0, 50.0);
        let region = OpaqueRegion::from_rect(rect, 3);
        assert_eq!(region.bounds, rect);
        assert_eq!(region.z_index, 3);
    }

    #[test]
    fn opaque_region_from_quad_bounds_no_radius() {
        let region = OpaqueRegion::from_quad_bounds(0.0, 0.0, 100.0, 100.0, 0.0, 1);
        let region = region.unwrap();
        assert_eq!(region.bounds.x, 0.0);
        assert_eq!(region.bounds.y, 0.0);
        assert_eq!(region.bounds.width, 100.0);
        assert_eq!(region.bounds.height, 100.0);
    }

    #[test]
    fn opaque_region_from_quad_bounds_with_radius() {
        // 100x100 quad with 10px corner radius -> inscribed 80x80 rect
        let region = OpaqueRegion::from_quad_bounds(0.0, 0.0, 100.0, 100.0, 10.0, 1);
        let region = region.unwrap();
        assert_eq!(region.bounds.x, 10.0);
        assert_eq!(region.bounds.y, 10.0);
        assert_eq!(region.bounds.width, 80.0);
        assert_eq!(region.bounds.height, 80.0);
    }

    #[test]
    fn opaque_region_from_quad_bounds_too_rounded() {
        // 100x100 quad with 60px radius -> inscribed rect would be negative
        let region = OpaqueRegion::from_quad_bounds(0.0, 0.0, 100.0, 100.0, 60.0, 1);
        assert!(region.is_none());
    }

    #[test]
    fn tracker_new() {
        let tracker = OcclusionTracker::new(1920.0, 1080.0);
        assert_eq!(tracker.viewport(), (1920.0, 1080.0));
        assert_eq!(tracker.region_count(), 0);
    }

    #[test]
    fn tracker_resize() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);
        tracker.resize(3840.0, 2160.0);
        assert_eq!(tracker.viewport(), (3840.0, 2160.0));
    }

    #[test]
    fn tracker_add_and_clear() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 100.0, 100.0, 1));
        tracker.add_opaque(OpaqueRegion::new(200.0, 200.0, 100.0, 100.0, 2));
        assert_eq!(tracker.region_count(), 2);

        tracker.clear();
        assert_eq!(tracker.region_count(), 0);
    }

    #[test]
    fn visibility_no_occluders() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);
        let rect = Rect::new(100.0, 100.0, 200.0, 200.0);

        assert_eq!(tracker.query_visibility(&rect, 0), OcclusionResult::Visible);
    }

    #[test]
    fn visibility_fully_occluded() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);

        // Add fullscreen window at z=10
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 1920.0, 1080.0, 10));

        // Wallpaper at z=0 should be fully occluded
        let wallpaper = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        assert_eq!(
            tracker.query_visibility(&wallpaper, 0),
            OcclusionResult::FullyOccluded
        );
    }

    #[test]
    fn visibility_partially_occluded() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);

        // Add a window covering half the screen at z=10
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 960.0, 1080.0, 10));

        // Wallpaper at z=0 should be partially occluded
        let wallpaper = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        assert_eq!(
            tracker.query_visibility(&wallpaper, 0),
            OcclusionResult::PartiallyOccluded
        );
    }

    #[test]
    fn visibility_occluder_behind() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);

        // Add a region at z=5
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 1920.0, 1080.0, 5));

        // Query for z=10 (in front) should be visible - the occluder is behind
        let front_rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        assert_eq!(
            tracker.query_visibility(&front_rect, 10),
            OcclusionResult::Visible
        );
    }

    #[test]
    fn visibility_same_z_index() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);

        // Add a region at z=5
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 1920.0, 1080.0, 5));

        // Query for same z=5 should be visible - same z doesn't occlude
        let same_z_rect = Rect::new(100.0, 100.0, 100.0, 100.0);
        assert_eq!(
            tracker.query_visibility(&same_z_rect, 5),
            OcclusionResult::Visible
        );
    }

    #[test]
    fn is_viewport_occluded() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);

        // No occluders - viewport is visible
        assert!(!tracker.is_viewport_occluded(0));

        // Add fullscreen window
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 1920.0, 1080.0, 10));

        // Viewport at z=0 is now occluded
        assert!(tracker.is_viewport_occluded(0));

        // Viewport at z=10 is NOT occluded (same z doesn't occlude)
        assert!(!tracker.is_viewport_occluded(10));
    }

    #[test]
    fn filter_visible_all_visible() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);

        let rects = vec![
            Rect::new(0.0, 0.0, 100.0, 100.0),
            Rect::new(200.0, 200.0, 100.0, 100.0),
            Rect::new(400.0, 400.0, 100.0, 100.0),
        ];

        let visible: Vec<_> = tracker.filter_visible(&rects, 5).collect();
        assert_eq!(visible.len(), 3);
    }

    #[test]
    fn filter_visible_some_occluded() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);

        // Add occluder covering left half at z=10
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 500.0, 1080.0, 10));

        let rects = vec![
            Rect::new(0.0, 0.0, 100.0, 100.0),     // Fully occluded
            Rect::new(200.0, 200.0, 100.0, 100.0), // Fully occluded
            Rect::new(600.0, 400.0, 100.0, 100.0), // Visible
        ];

        let visible: Vec<_> = tracker.filter_visible(&rects, 5).collect();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].0, 2); // Index 2 (the visible one)
    }

    #[test]
    fn multiple_occluders_sorting() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);

        // Add occluders in non-sorted order
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 200.0, 200.0, 5));
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 400.0, 400.0, 10));
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 100.0, 100.0, 3));

        // Query should still work correctly
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        assert_eq!(
            tracker.query_visibility(&rect, 0),
            OcclusionResult::FullyOccluded
        );
    }

    #[test]
    fn zero_area_rect() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);
        let zero_rect = Rect::new(0.0, 0.0, 0.0, 0.0);

        // Zero-area rects are considered fully occluded (nothing to render)
        assert_eq!(
            tracker.query_visibility(&zero_rect, 0),
            OcclusionResult::FullyOccluded
        );
    }

    #[test]
    fn is_fully_occluded_convenience() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 1920.0, 1080.0, 10));

        let rect = Rect::new(100.0, 100.0, 200.0, 200.0);
        assert!(tracker.is_fully_occluded(&rect, 0));
        assert!(!tracker.is_fully_occluded(&rect, 10));
    }

    #[test]
    fn query_visibility_batch_empty() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);
        let results = tracker.query_visibility_batch(&[]);
        assert!(results.is_empty());
    }

    #[test]
    fn query_visibility_batch_mixed_results() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);

        // Add occluder covering left half at z=10
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 500.0, 1080.0, 10));

        let queries = vec![
            (Rect::new(0.0, 0.0, 100.0, 100.0), 5), // Fully occluded (under left occluder)
            (Rect::new(600.0, 0.0, 100.0, 100.0), 5), // Visible (right side)
            (Rect::new(400.0, 0.0, 200.0, 100.0), 5), // Partially occluded (crosses boundary)
            (Rect::new(0.0, 0.0, 100.0, 100.0), 15), // Visible (in front of occluder)
        ];

        let results = tracker.query_visibility_batch(&queries);
        assert_eq!(results.len(), 4);
        assert_eq!(results[0], OcclusionResult::FullyOccluded);
        assert_eq!(results[1], OcclusionResult::Visible);
        assert_eq!(results[2], OcclusionResult::PartiallyOccluded);
        assert_eq!(results[3], OcclusionResult::Visible);
    }

    #[test]
    fn query_visibility_batch_sorts_once() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);

        // Add occluders in reverse order (should be sorted internally)
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 100.0, 100.0, 1));
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 100.0, 100.0, 5));
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 100.0, 100.0, 10));

        // Batch query should sort once and still give correct results
        let queries = vec![
            (Rect::new(0.0, 0.0, 50.0, 50.0), 0),  // Occluded by all
            (Rect::new(0.0, 0.0, 50.0, 50.0), 3),  // Occluded by z=5 and z=10
            (Rect::new(0.0, 0.0, 50.0, 50.0), 7),  // Occluded only by z=10
            (Rect::new(0.0, 0.0, 50.0, 50.0), 10), // Not occluded (same z)
        ];

        let results = tracker.query_visibility_batch(&queries);
        assert_eq!(results[0], OcclusionResult::FullyOccluded);
        assert_eq!(results[1], OcclusionResult::FullyOccluded);
        assert_eq!(results[2], OcclusionResult::FullyOccluded);
        assert_eq!(results[3], OcclusionResult::Visible);
    }

    #[test]
    fn ensure_sorted_called_on_every_public_query() {
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);

        // Add regions in unsorted order
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 50.0, 50.0, 1));
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 1920.0, 1080.0, 10));
        tracker.add_opaque(OpaqueRegion::new(0.0, 0.0, 100.0, 100.0, 5));

        // First query should trigger sort and work correctly
        let rect = Rect::new(0.0, 0.0, 50.0, 50.0);
        assert_eq!(
            tracker.query_visibility(&rect, 0),
            OcclusionResult::FullyOccluded
        );

        // Add another region (makes dirty again)
        tracker.add_opaque(OpaqueRegion::new(500.0, 500.0, 100.0, 100.0, 20));

        // Next query should re-sort and work correctly
        let rect2 = Rect::new(500.0, 500.0, 50.0, 50.0);
        assert_eq!(
            tracker.query_visibility(&rect2, 15),
            OcclusionResult::FullyOccluded
        );
    }

    // =========================================================================
    // populate_from_instances tests
    // =========================================================================

    fn opaque_quad(x: f32, y: f32, w: f32, h: f32, z: f32) -> QuadInstance {
        QuadInstance {
            position: [x, y, z],
            size: [w, h],
            color: crate::api::Color {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            },
            material_id: 0,
            flags: 0, // shape_type 0 = RoundedRect
            ..QuadInstance::new()
        }
    }

    fn transparent_quad(x: f32, y: f32, w: f32, h: f32, z: f32) -> QuadInstance {
        QuadInstance {
            position: [x, y, z],
            size: [w, h],
            color: crate::api::Color {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 0.5,
            },
            material_id: 0,
            flags: 0,
            ..QuadInstance::new()
        }
    }

    #[test]
    fn populate_from_instances_empty() {
        let mut tracker = OcclusionTracker::new(800.0, 600.0);
        tracker.populate_from_instances(&[]);
        assert_eq!(tracker.region_count(), 0);
    }

    #[test]
    fn populate_from_instances_opaque_quads() {
        let quads = vec![
            opaque_quad(0.0, 0.0, 800.0, 600.0, 10.0),
            opaque_quad(100.0, 100.0, 200.0, 200.0, 5.0),
        ];
        let mut tracker = OcclusionTracker::new(800.0, 600.0);
        tracker.populate_from_instances(&quads);
        assert_eq!(tracker.region_count(), 2);

        // Background quad at z=0 should be occluded by the fullscreen z=10 quad
        let bg = Rect::new(0.0, 0.0, 800.0, 600.0);
        assert!(tracker.is_fully_occluded(&bg, 0));
    }

    #[test]
    fn populate_from_instances_skips_transparent() {
        let quads = vec![
            transparent_quad(0.0, 0.0, 800.0, 600.0, 10.0),
            opaque_quad(100.0, 100.0, 200.0, 200.0, 5.0),
        ];
        let mut tracker = OcclusionTracker::new(800.0, 600.0);
        tracker.populate_from_instances(&quads);
        // Only the opaque quad should be an occluder
        assert_eq!(tracker.region_count(), 1);
    }

    #[test]
    fn populate_from_instances_skips_material_quads() {
        let mut quad = opaque_quad(0.0, 0.0, 800.0, 600.0, 10.0);
        quad.material_id = 1; // Has material effects — not safe to treat as opaque
        let quads = vec![quad];
        let mut tracker = OcclusionTracker::new(800.0, 600.0);
        tracker.populate_from_instances(&quads);
        assert_eq!(tracker.region_count(), 0);
    }

    #[test]
    fn populate_from_instances_skips_non_rect_shapes() {
        let mut quad = opaque_quad(0.0, 0.0, 800.0, 600.0, 10.0);
        quad = quad.with_shape_type(1); // Ellipse
        let quads = vec![quad];
        let mut tracker = OcclusionTracker::new(800.0, 600.0);
        tracker.populate_from_instances(&quads);
        assert_eq!(tracker.region_count(), 0);
    }

    #[test]
    fn populate_from_instances_rounded_corners_inscribe() {
        let mut quad = opaque_quad(0.0, 0.0, 100.0, 100.0, 10.0);
        quad.radii = [20.0, 20.0, 20.0, 20.0]; // 20px corner radius
        let quads = vec![quad];
        let mut tracker = OcclusionTracker::new(800.0, 600.0);
        tracker.populate_from_instances(&quads);
        assert_eq!(tracker.region_count(), 1);

        // The inscribed rect should be [20, 20, 60, 60]
        // A rect at [25, 25, 50, 50] should be occluded
        let inner = Rect::new(25.0, 25.0, 50.0, 50.0);
        assert!(tracker.is_fully_occluded(&inner, 0));

        // A rect at [0, 0, 100, 100] should NOT be fully occluded
        // (corners are outside inscribed rect)
        let outer = Rect::new(0.0, 0.0, 100.0, 100.0);
        assert!(!tracker.is_fully_occluded(&outer, 0));
    }

    #[test]
    fn is_region_occluded_fullscreen_dialog() {
        // Simulate: fullscreen opaque dialog covers a small blur region
        let quads = vec![
            opaque_quad(0.0, 0.0, 1920.0, 1080.0, 50.0), // Fullscreen dialog
        ];
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);
        tracker.populate_from_instances(&quads);

        // The blur region at z_threshold=25 should be occluded
        let blur_rect = Rect::new(100.0, 100.0, 400.0, 300.0);
        assert!(tracker.is_region_occluded(&blur_rect, 25));
    }

    #[test]
    fn is_region_occluded_partial_coverage() {
        // Dialog covers only part of the blur region
        let quads = vec![
            opaque_quad(0.0, 0.0, 200.0, 200.0, 50.0), // Small dialog
        ];
        let mut tracker = OcclusionTracker::new(1920.0, 1080.0);
        tracker.populate_from_instances(&quads);

        // Blur region is larger than the dialog — NOT fully occluded
        let blur_rect = Rect::new(0.0, 0.0, 400.0, 300.0);
        assert!(!tracker.is_region_occluded(&blur_rect, 25));
    }

    #[test]
    fn populate_clears_previous_state() {
        let quads1 = vec![opaque_quad(0.0, 0.0, 800.0, 600.0, 10.0)];
        let quads2 = vec![opaque_quad(100.0, 100.0, 50.0, 50.0, 5.0)];

        let mut tracker = OcclusionTracker::new(800.0, 600.0);
        tracker.populate_from_instances(&quads1);
        assert_eq!(tracker.region_count(), 1);

        // Re-populate should clear and start fresh
        tracker.populate_from_instances(&quads2);
        assert_eq!(tracker.region_count(), 1);

        // Fullscreen should NOT be occluded anymore (old occluder was cleared)
        let fullscreen = Rect::new(0.0, 0.0, 800.0, 600.0);
        assert!(!tracker.is_fully_occluded(&fullscreen, 0));
    }
}
