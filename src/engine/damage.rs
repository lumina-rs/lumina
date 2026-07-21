//! Damage tracking for efficient partial redraws.
//!
//! This module implements dirty rect optimization to minimize GPU work
//! by only redrawing regions that have changed.

/// A rectangular region that needs to be redrawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DamageRegion {
    /// Left edge in pixels
    pub x: u32,
    /// Top edge in pixels
    pub y: u32,
    /// Width in pixels
    pub width: u32,
    /// Height in pixels
    pub height: u32,
}

impl DamageRegion {
    /// Creates a new damage region.
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Creates a damage region covering the entire viewport.
    pub const fn full(width: u32, height: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    /// Returns the area of this region in pixels.
    #[inline]
    pub fn area(&self) -> u64 {
        self.width as u64 * self.height as u64
    }

    /// Returns true if this region is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Returns the union of two regions (smallest rect containing both).
    pub fn union(&self, other: &Self) -> Self {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }

        let x1 = self.x.min(other.x);
        let y1 = self.y.min(other.y);
        let x2 = (self.x + self.width).max(other.x + other.width);
        let y2 = (self.y + self.height).max(other.y + other.height);

        Self {
            x: x1,
            y: y1,
            width: x2 - x1,
            height: y2 - y1,
        }
    }

    /// Returns the intersection of two regions, or None if they don't overlap.
    pub fn intersection(&self, other: &Self) -> Option<Self> {
        let x1 = self.x.max(other.x);
        let y1 = self.y.max(other.y);
        let x2 = (self.x + self.width).min(other.x + other.width);
        let y2 = (self.y + self.height).min(other.y + other.height);

        if x2 > x1 && y2 > y1 {
            Some(Self {
                x: x1,
                y: y1,
                width: x2 - x1,
                height: y2 - y1,
            })
        } else {
            None
        }
    }

    /// Returns true if this region contains the given point.
    #[inline]
    pub fn contains_point(&self, x: u32, y: u32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    /// Returns true if this region overlaps with another.
    #[inline]
    pub fn overlaps(&self, other: &Self) -> bool {
        self.intersection(other).is_some()
    }

    /// Expands the region by the given amount on all sides.
    pub fn expand(&self, amount: u32) -> Self {
        Self {
            x: self.x.saturating_sub(amount),
            y: self.y.saturating_sub(amount),
            width: self.width + amount * 2,
            height: self.height + amount * 2,
        }
    }

    /// Expands the region by a floating-point amount, rounding up.
    ///
    /// Used for blur damage propagation where radius is in logical pixels
    /// but damage is tracked in physical pixels.
    #[inline]
    pub fn expand_f32(&self, amount: f32) -> Self {
        self.expand(amount.ceil() as u32)
    }

    /// Intersects with a physical rect [x, y, width, height].
    ///
    /// Returns None if there's no overlap. This is a convenience method
    /// for intersecting with rect arrays used in render plans.
    #[inline]
    pub fn intersect_physical(&self, rect: [u32; 4]) -> Option<Self> {
        let other = DamageRegion::new(rect[0], rect[1], rect[2], rect[3]);
        self.intersection(&other)
    }

    /// Union with a physical rect [x, y, width, height].
    ///
    /// Returns the smallest region containing both. This is a convenience
    /// method for unioning with rect arrays used in render plans.
    #[inline]
    pub fn union_physical(&self, rect: [u32; 4]) -> Self {
        let other = DamageRegion::new(rect[0], rect[1], rect[2], rect[3]);
        self.union(&other)
    }

    /// Clamps this region to fit within the given viewport.
    pub fn clamp(&self, viewport_width: u32, viewport_height: u32) -> Self {
        let x = self.x.min(viewport_width);
        let y = self.y.min(viewport_height);
        let width = self.width.min(viewport_width.saturating_sub(x));
        let height = self.height.min(viewport_height.saturating_sub(y));

        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Converts to WGPU scissor rect format (x, y, width, height).
    #[inline]
    pub fn as_scissor_rect(&self) -> (u32, u32, u32, u32) {
        (self.x, self.y, self.width, self.height)
    }

    /// Converts from logical pixels to physical pixels.
    ///
    /// Use this when passing damage regions to the GPU, which operates
    /// in physical pixel coordinates.
    pub fn to_physical(&self, scale: f32) -> Self {
        Self {
            x: (self.x as f32 * scale) as u32,
            y: (self.y as f32 * scale) as u32,
            width: (self.width as f32 * scale).ceil() as u32,
            height: (self.height as f32 * scale).ceil() as u32,
        }
    }

    /// Converts from physical pixels to logical pixels.
    ///
    /// Use this when receiving damage regions from the windowing system,
    /// which may report in physical pixels.
    pub fn to_logical(&self, scale: f32) -> Self {
        Self {
            x: (self.x as f32 / scale) as u32,
            y: (self.y as f32 / scale) as u32,
            width: (self.width as f32 / scale).ceil() as u32,
            height: (self.height as f32 / scale).ceil() as u32,
        }
    }

    /// Returns true if this damage region overlaps with a UV-space rect.
    ///
    /// Converts the UV rect `[u, v, width, height]` (each in 0.0..1.0) to physical
    /// pixel coordinates using the viewport dimensions, then checks for overlap.
    /// Used by blur caching to determine if scene damage affects a blur region's source.
    #[inline]
    pub fn overlaps_uv_rect(
        &self,
        uv_rect: [f32; 4],
        viewport_width: u32,
        viewport_height: u32,
    ) -> bool {
        let phys_x = (uv_rect[0] * viewport_width as f32) as u32;
        let phys_y = (uv_rect[1] * viewport_height as f32) as u32;
        let phys_w = (uv_rect[2] * viewport_width as f32).ceil() as u32;
        let phys_h = (uv_rect[3] * viewport_height as f32).ceil() as u32;
        self.intersect_physical([phys_x, phys_y, phys_w, phys_h])
            .is_some()
    }

    /// Returns true if this region covers the entire viewport.
    ///
    /// When the damage region equals the full viewport, scissor testing
    /// can be skipped entirely for better performance.
    #[inline]
    pub fn is_full_viewport(&self, vp_width: u32, vp_height: u32) -> bool {
        self.x == 0 && self.y == 0 && self.width >= vp_width && self.height >= vp_height
    }
}

/// Tracks damaged (dirty) regions that need redrawing.
///
/// The tracker collects damage regions during a frame and provides
/// an optimized scissor rect for efficient partial redraws.
#[derive(Debug, Clone)]
pub struct DamageTracker {
    /// Accumulated damage regions
    regions: Vec<DamageRegion>,
    /// Current viewport size
    viewport_width: u32,
    viewport_height: u32,
    /// Whether a full redraw is needed
    full_redraw: bool,
    /// Threshold for merging to full redraw (percentage of viewport)
    merge_threshold: f32,
}

impl DamageTracker {
    /// Creates a new damage tracker for the given viewport size.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            regions: Vec::with_capacity(16),
            viewport_width: width,
            viewport_height: height,
            full_redraw: true,    // First frame is always full redraw
            merge_threshold: 0.5, // If damage > 50% of viewport, do full redraw
        }
    }

    /// Updates the viewport size, forcing a full redraw.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.viewport_width = width;
        self.viewport_height = height;
        self.request_full_redraw();
    }

    /// Requests a full redraw next frame.
    pub fn request_full_redraw(&mut self) {
        self.full_redraw = true;
        self.regions.clear();
    }

    /// Returns true if a full redraw is needed.
    #[inline]
    pub fn needs_full_redraw(&self) -> bool {
        self.full_redraw
    }

    /// Marks a region as damaged (needs redrawing).
    ///
    /// The region will be clamped to the viewport bounds.
    pub fn mark_damaged(&mut self, region: DamageRegion) {
        tracing::trace!(?region, "Damage region marked");
        if self.full_redraw {
            return; // Already doing full redraw, no need to track
        }

        let clamped = region.clamp(self.viewport_width, self.viewport_height);
        if clamped.is_empty() {
            return;
        }

        self.regions.push(clamped);

        // Check if total damage exceeds threshold
        let total_damage = self.calculate_damage_area();
        let viewport_area = self.viewport_width as u64 * self.viewport_height as u64;

        if total_damage as f32 / viewport_area as f32 > self.merge_threshold {
            self.request_full_redraw();
        }
    }

    /// Marks a quad as damaged based on its position and size.
    ///
    /// Includes extra padding for shadows and effects.
    pub fn mark_quad_damaged(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        shadow_padding: f32,
    ) {
        let padding = (shadow_padding + 1.0) as u32;
        let region = DamageRegion::new(
            (x - padding as f32).max(0.0) as u32,
            (y - padding as f32).max(0.0) as u32,
            (width + padding as f32 * 2.0) as u32,
            (height + padding as f32 * 2.0) as u32,
        );
        self.mark_damaged(region);
    }

    /// Calculates the total damaged area (union of all regions).
    fn calculate_damage_area(&self) -> u64 {
        if self.regions.is_empty() {
            return 0;
        }

        // Simple approach: compute bounding box area
        // A more sophisticated approach would use proper region union
        let merged = self.compute_scissor_region();
        merged.area()
    }

    /// Computes the scissor region that covers all damage.
    ///
    /// Returns the union of all damaged regions, clamped to viewport.
    pub fn compute_scissor_region(&self) -> DamageRegion {
        if self.full_redraw || self.regions.is_empty() {
            return DamageRegion::full(self.viewport_width, self.viewport_height);
        }

        let mut result = self.regions[0];
        for region in &self.regions[1..] {
            result = result.union(region);
        }

        result.clamp(self.viewport_width, self.viewport_height)
    }

    /// Clears damage tracking for the next frame.
    ///
    /// Call this after rendering is complete.
    pub fn clear(&mut self) {
        self.regions.clear();
        self.full_redraw = false;
    }

    /// Returns the number of damaged regions.
    #[inline]
    pub fn region_count(&self) -> usize {
        self.regions.len()
    }

    /// Returns the viewport dimensions.
    #[inline]
    pub fn viewport_size(&self) -> (u32, u32) {
        (self.viewport_width, self.viewport_height)
    }

    /// Sets the merge threshold (0.0 - 1.0).
    ///
    /// When total damage exceeds this percentage of the viewport,
    /// the tracker switches to a full redraw.
    pub fn set_merge_threshold(&mut self, threshold: f32) {
        self.merge_threshold = threshold.clamp(0.0, 1.0);
    }

    /// Returns the merge threshold — the fraction of viewport damage above
    /// which the tracker switches to a full redraw. Always in `0.0..=1.0`.
    #[inline]
    pub fn merge_threshold(&self) -> f32 {
        self.merge_threshold
    }

    /// Returns an iterator over the damaged regions.
    pub fn regions(&self) -> impl Iterator<Item = &DamageRegion> {
        self.regions.iter()
    }
}

impl Default for DamageTracker {
    fn default() -> Self {
        Self::new(800, 600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_damage_region_union() {
        let a = DamageRegion::new(10, 10, 50, 50);
        let b = DamageRegion::new(40, 40, 50, 50);

        let union = a.union(&b);
        assert_eq!(union.x, 10);
        assert_eq!(union.y, 10);
        assert_eq!(union.width, 80);
        assert_eq!(union.height, 80);
    }

    #[test]
    fn test_damage_region_intersection() {
        let a = DamageRegion::new(10, 10, 50, 50);
        let b = DamageRegion::new(40, 40, 50, 50);

        let intersection = a.intersection(&b).unwrap();
        assert_eq!(intersection.x, 40);
        assert_eq!(intersection.y, 40);
        assert_eq!(intersection.width, 20);
        assert_eq!(intersection.height, 20);
    }

    #[test]
    fn test_damage_region_no_intersection() {
        let a = DamageRegion::new(0, 0, 10, 10);
        let b = DamageRegion::new(20, 20, 10, 10);

        assert!(a.intersection(&b).is_none());
    }

    #[test]
    fn test_damage_tracker_basic() {
        let mut tracker = DamageTracker::new(800, 600);
        tracker.clear(); // Clear initial full redraw

        tracker.mark_damaged(DamageRegion::new(100, 100, 50, 50));
        tracker.mark_damaged(DamageRegion::new(200, 200, 30, 30));

        let scissor = tracker.compute_scissor_region();
        assert_eq!(scissor.x, 100);
        assert_eq!(scissor.y, 100);
        assert_eq!(scissor.width, 130);
        assert_eq!(scissor.height, 130);
    }

    #[test]
    fn test_damage_tracker_full_redraw_threshold() {
        let mut tracker = DamageTracker::new(100, 100);
        tracker.clear();

        // Mark more than 50% of viewport as damaged
        tracker.mark_damaged(DamageRegion::new(0, 0, 80, 80));

        assert!(tracker.needs_full_redraw());
    }

    #[test]
    fn test_damage_region_clamp() {
        let region = DamageRegion::new(750, 550, 100, 100);
        let clamped = region.clamp(800, 600);

        assert_eq!(clamped.x, 750);
        assert_eq!(clamped.y, 550);
        assert_eq!(clamped.width, 50);
        assert_eq!(clamped.height, 50);
    }

    #[test]
    fn test_damage_region_expand() {
        let region = DamageRegion::new(10, 10, 20, 20);
        let expanded = region.expand(5);

        assert_eq!(expanded.x, 5);
        assert_eq!(expanded.y, 5);
        assert_eq!(expanded.width, 30);
        assert_eq!(expanded.height, 30);
    }

    #[test]
    fn test_damage_region_to_physical() {
        let region = DamageRegion::new(10, 20, 100, 50);
        let physical = region.to_physical(2.0);

        assert_eq!(physical.x, 20);
        assert_eq!(physical.y, 40);
        assert_eq!(physical.width, 200);
        assert_eq!(physical.height, 100);
    }

    #[test]
    fn test_damage_region_to_logical() {
        let region = DamageRegion::new(20, 40, 200, 100);
        let logical = region.to_logical(2.0);

        assert_eq!(logical.x, 10);
        assert_eq!(logical.y, 20);
        assert_eq!(logical.width, 100);
        assert_eq!(logical.height, 50);
    }

    #[test]
    fn test_damage_region_is_full_viewport() {
        // Exact match
        let region = DamageRegion::new(0, 0, 800, 600);
        assert!(region.is_full_viewport(800, 600));

        // Larger than viewport (still considered full)
        let larger = DamageRegion::new(0, 0, 1000, 800);
        assert!(larger.is_full_viewport(800, 600));

        // Not at origin
        let offset = DamageRegion::new(10, 0, 800, 600);
        assert!(!offset.is_full_viewport(800, 600));

        // Smaller than viewport
        let smaller = DamageRegion::new(0, 0, 400, 300);
        assert!(!smaller.is_full_viewport(800, 600));
    }

    #[test]
    fn test_damage_region_expand_f32() {
        let region = DamageRegion::new(20, 20, 100, 100);

        // Should round up 5.1 to 6
        let expanded = region.expand_f32(5.1);
        assert_eq!(expanded.x, 14);
        assert_eq!(expanded.y, 14);
        assert_eq!(expanded.width, 112);
        assert_eq!(expanded.height, 112);

        // Exact value should not add extra
        let expanded_exact = region.expand_f32(5.0);
        assert_eq!(expanded_exact.x, 15);
        assert_eq!(expanded_exact.y, 15);
        assert_eq!(expanded_exact.width, 110);
        assert_eq!(expanded_exact.height, 110);
    }

    #[test]
    fn test_damage_region_intersect_physical() {
        let region = DamageRegion::new(10, 10, 50, 50);

        // Overlapping rect
        let intersection = region.intersect_physical([30, 30, 50, 50]);
        assert!(intersection.is_some());
        let i = intersection.unwrap();
        assert_eq!(i.x, 30);
        assert_eq!(i.y, 30);
        assert_eq!(i.width, 30);
        assert_eq!(i.height, 30);

        // Non-overlapping rect
        let no_overlap = region.intersect_physical([100, 100, 50, 50]);
        assert!(no_overlap.is_none());
    }

    #[test]
    fn test_damage_region_overlaps_uv_rect() {
        // Viewport: 800x600
        // UV rect at center: (0.25, 0.25, 0.5, 0.5) = physical (200, 150, 400, 300)
        let uv_rect = [0.25, 0.25, 0.5, 0.5];

        // Damage overlapping the center
        let damage = DamageRegion::new(300, 200, 100, 100);
        assert!(damage.overlaps_uv_rect(uv_rect, 800, 600));

        // Damage outside the rect (top-left corner)
        let damage_outside = DamageRegion::new(0, 0, 50, 50);
        assert!(!damage_outside.overlaps_uv_rect(uv_rect, 800, 600));

        // Damage touching the edge
        let damage_edge = DamageRegion::new(190, 140, 20, 20);
        assert!(damage_edge.overlaps_uv_rect(uv_rect, 800, 600));

        // Full viewport damage always overlaps
        let damage_full = DamageRegion::new(0, 0, 800, 600);
        assert!(damage_full.overlaps_uv_rect(uv_rect, 800, 600));

        // Damage past the right edge of the UV rect
        let damage_right = DamageRegion::new(610, 300, 100, 100);
        assert!(!damage_right.overlaps_uv_rect(uv_rect, 800, 600));
    }

    #[test]
    fn test_damage_region_union_physical() {
        let region = DamageRegion::new(10, 10, 50, 50);

        let union = region.union_physical([40, 40, 50, 50]);
        assert_eq!(union.x, 10);
        assert_eq!(union.y, 10);
        assert_eq!(union.width, 80);
        assert_eq!(union.height, 80);
    }

    #[test]
    fn set_merge_threshold_stores_and_clamps() {
        let mut t = DamageTracker::new(100, 100);
        t.set_merge_threshold(0.3);
        assert_eq!(t.merge_threshold(), 0.3);
        t.set_merge_threshold(1.5);
        assert_eq!(t.merge_threshold(), 1.0, "above 1.0 clamps to 1.0");
        t.set_merge_threshold(-0.5);
        assert_eq!(t.merge_threshold(), 0.0, "below 0.0 clamps to 0.0");
    }

    #[test]
    fn merge_threshold_governs_the_full_redraw_switch() {
        // A 60x60 region covers 36% of a 100x100 viewport. `clear()` leaves the
        // mandatory first-frame full redraw so the threshold actually decides.
        let mut low = DamageTracker::new(100, 100);
        low.clear();
        low.set_merge_threshold(0.1);
        low.mark_damaged(DamageRegion::new(0, 0, 60, 60));
        assert!(
            low.needs_full_redraw(),
            "36% damage crosses a 10% threshold"
        );

        let mut high = DamageTracker::new(100, 100);
        high.clear();
        high.set_merge_threshold(0.9);
        high.mark_damaged(DamageRegion::new(0, 0, 60, 60));
        assert!(
            !high.needs_full_redraw(),
            "36% damage is under a 90% threshold"
        );
    }
}
