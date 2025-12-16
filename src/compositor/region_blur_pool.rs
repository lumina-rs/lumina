//! Per-region blur target pool for artifact-free multi-region backdrop rendering.
//!
//! When rendering multiple backdrop regions with different blur configurations,
//! each region needs its own blur texture pair to prevent bleeding artifacts at
//! region boundaries. This module provides a texture array-based pool that
//! efficiently manages these per-region blur targets.
//!
//! # Architecture
//!
//! Uses 2D texture arrays instead of individual textures for:
//! - Better memory locality and cache behavior
//! - Single allocation for all regions
//! - Efficient GPU memory management
//!
//! Each layer in the array corresponds to one region's blur workspace.

/// Default maximum number of backdrop regions.
/// Matches Apple's typical maximum (menu bar, dock, sidebar, windows, popovers, etc.)
pub const DEFAULT_MAX_REGIONS: usize = 8;

/// Absolute maximum regions supported (for validation).
pub const MAX_REGIONS_LIMIT: usize = 16;

/// A pool of blur texture pairs for per-region backdrop rendering.
///
/// Uses texture arrays for efficient memory management. Each region gets
/// a dedicated layer in two ping-pong texture arrays (blur_a and blur_b).
pub struct RegionBlurPool {
    /// Texture array for blur pass A (all regions)
    blur_a_array: wgpu::Texture,
    /// Texture array for blur pass B (all regions)
    blur_b_array: wgpu::Texture,
    /// Per-layer views for blur_a (one per region)
    blur_a_views: Vec<wgpu::TextureView>,
    /// Per-layer views for blur_b (one per region)
    blur_b_views: Vec<wgpu::TextureView>,
    /// Maximum number of regions (array layer count)
    capacity: usize,
    /// Width of each blur target (at downsample resolution)
    width: u32,
    /// Height of each blur target (at downsample resolution)
    height: u32,
    /// Texture format
    format: wgpu::TextureFormat,
}

impl RegionBlurPool {
    /// Creates a new region blur pool.
    ///
    /// # Arguments
    /// * `device` - The WGPU device
    /// * `max_regions` - Maximum number of simultaneous regions (default: 8, max: 16)
    /// * `width` - Width of each blur target in pixels (at downsample resolution)
    /// * `height` - Height of each blur target in pixels (at downsample resolution)
    /// * `format` - Texture format (should match other render targets)
    ///
    /// # Panics
    /// Panics if `max_regions` exceeds `MAX_REGIONS_LIMIT` (16).
    pub fn new(
        device: &wgpu::Device,
        max_regions: usize,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Self {
        assert!(
            max_regions <= MAX_REGIONS_LIMIT,
            "max_regions ({}) exceeds limit ({})",
            max_regions,
            MAX_REGIONS_LIMIT
        );

        let capacity = max_regions.max(1);

        let (blur_a_array, blur_a_views) =
            Self::create_texture_array(device, width, height, capacity, format, "Region Blur A");
        let (blur_b_array, blur_b_views) =
            Self::create_texture_array(device, width, height, capacity, format, "Region Blur B");

        Self {
            blur_a_array,
            blur_b_array,
            blur_a_views,
            blur_b_views,
            capacity,
            width,
            height,
            format,
        }
    }

    /// Creates a texture array with per-layer views.
    fn create_texture_array(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        layers: usize,
        format: wgpu::TextureFormat,
        label: &str,
    ) -> (wgpu::Texture, Vec<wgpu::TextureView>) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: layers as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        // Create per-layer views (each as a standard 2D view for compatibility with existing pipelines)
        let views: Vec<wgpu::TextureView> = (0..layers)
            .map(|i| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some(&format!("{} Layer {}", label, i)),
                    format: Some(format),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    usage: None,
                    aspect: wgpu::TextureAspect::All,
                    base_mip_level: 0,
                    mip_level_count: Some(1),
                    base_array_layer: i as u32,
                    array_layer_count: Some(1),
                })
            })
            .collect();

        (texture, views)
    }

    /// Resizes all blur targets.
    ///
    /// Call this when the window is resized. Recreates all texture arrays
    /// at the new dimensions.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if width == self.width && height == self.height {
            return;
        }

        if width == 0 || height == 0 {
            return;
        }

        self.width = width;
        self.height = height;

        let (blur_a_array, blur_a_views) = Self::create_texture_array(
            device,
            width,
            height,
            self.capacity,
            self.format,
            "Region Blur A",
        );
        let (blur_b_array, blur_b_views) = Self::create_texture_array(
            device,
            width,
            height,
            self.capacity,
            self.format,
            "Region Blur B",
        );

        self.blur_a_array = blur_a_array;
        self.blur_b_array = blur_b_array;
        self.blur_a_views = blur_a_views;
        self.blur_b_views = blur_b_views;
    }

    /// Returns the blur_a view for a specific region index.
    ///
    /// # Panics
    /// Panics if `index >= capacity`.
    #[inline]
    pub fn blur_a_view(&self, index: usize) -> &wgpu::TextureView {
        &self.blur_a_views[index]
    }

    /// Returns the blur_b view for a specific region index.
    ///
    /// # Panics
    /// Panics if `index >= capacity`.
    #[inline]
    pub fn blur_b_view(&self, index: usize) -> &wgpu::TextureView {
        &self.blur_b_views[index]
    }

    /// Returns the maximum number of regions this pool can handle.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns the dimensions of each blur target.
    #[inline]
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Returns the texture format.
    #[inline]
    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Checks if the pool has enough capacity for the given region count.
    #[inline]
    pub fn has_capacity_for(&self, region_count: usize) -> bool {
        region_count <= self.capacity
    }
}

/// Expanded rectangle with padding for blur sampling.
///
/// When blurring a region, we need to sample pixels beyond the region boundary
/// to avoid edge artifacts. This struct represents the expanded sampling area.
#[derive(Debug, Clone, Copy)]
pub struct ExpandedRect {
    /// Original region rect in logical pixels: (x, y, width, height)
    pub original: [f32; 4],
    /// Expanded rect with padding in logical pixels: (x, y, width, height)
    pub expanded: [f32; 4],
    /// Padding amount in logical pixels
    pub padding: f32,
    /// UV offset to map from expanded rect back to original region
    pub uv_offset: [f32; 2],
    /// UV scale to map from expanded rect back to original region
    pub uv_scale: [f32; 2],
}

impl ExpandedRect {
    /// Creates an expanded rect with the appropriate padding for blur sampling.
    ///
    /// # Arguments
    /// * `rect` - Original region rect in logical pixels: (x, y, width, height)
    /// * `blur_radius` - Blur radius in logical pixels
    /// * `viewport_size` - Full viewport size for clamping: (width, height)
    pub fn new(rect: [f32; 4], blur_radius: f32, viewport_size: (f32, f32)) -> Self {
        // Padding needs to be at least 3*sigma for Gaussian (99.7% of kernel)
        // Add a small margin for safety
        let padding = (blur_radius * 3.0).ceil() + 2.0;

        let (vw, vh) = viewport_size;

        // Expand rect, clamping to viewport bounds
        let expanded_x = (rect[0] - padding).max(0.0);
        let expanded_y = (rect[1] - padding).max(0.0);
        let expanded_right = (rect[0] + rect[2] + padding).min(vw);
        let expanded_bottom = (rect[1] + rect[3] + padding).min(vh);
        let expanded_w = expanded_right - expanded_x;
        let expanded_h = expanded_bottom - expanded_y;

        // Calculate actual padding that was applied (may be less at edges)
        let actual_padding_left = rect[0] - expanded_x;
        let actual_padding_top = rect[1] - expanded_y;

        // UV offset: where in the expanded texture does the original region start
        let uv_offset = [
            actual_padding_left / expanded_w,
            actual_padding_top / expanded_h,
        ];

        // UV scale: how much of the expanded texture is the original region
        let uv_scale = [rect[2] / expanded_w, rect[3] / expanded_h];

        Self {
            original: rect,
            expanded: [expanded_x, expanded_y, expanded_w, expanded_h],
            padding,
            uv_offset,
            uv_scale,
        }
    }

    /// Returns the source rect for blitting from the scene texture.
    ///
    /// This is in UV coordinates (0-1 range) relative to the full scene texture.
    pub fn source_uv_rect(&self, scene_size: (f32, f32)) -> [f32; 4] {
        let (sw, sh) = scene_size;
        [
            self.expanded[0] / sw,
            self.expanded[1] / sh,
            self.expanded[2] / sw,
            self.expanded[3] / sh,
        ]
    }

    /// Returns the UV rect for sampling from the blurred texture back to the original region.
    ///
    /// When compositing, we sample from the blurred expanded texture but only
    /// output to the original region bounds.
    pub fn composite_uv_rect(&self) -> [f32; 4] {
        [
            self.uv_offset[0],
            self.uv_offset[1],
            self.uv_scale[0],
            self.uv_scale[1],
        ]
    }

    /// Returns an adjusted source_rect for use with scissor rendering.
    ///
    /// When using a scissor rect to clip output to a specific region, the fullscreen
    /// triangle's UV coordinates don't align with the target UV region. This method
    /// calculates an adjusted source_rect that compensates for the scissor position.
    ///
    /// # Arguments
    /// * `scissor_rect` - The scissor rect in pixels: (x, y, width, height)
    /// * `viewport_size` - The full viewport size in pixels: (width, height)
    ///
    /// # Returns
    /// An adjusted source_rect [x, y, w, h] in UV space that, when combined with
    /// the scissor rect, will correctly map the scissor region to the composite UV rect.
    pub fn adjusted_source_rect_for_scissor(
        &self,
        scissor_rect: [f32; 4],
        viewport_size: (f32, f32),
    ) -> [f32; 4] {
        let (vw, vh) = viewport_size;

        // Scissor rect in normalized 0-1 coordinates
        let sx = scissor_rect[0] / vw;
        let sy = scissor_rect[1] / vh;
        let sw = scissor_rect[2] / vw;
        let sh = scissor_rect[3] / vh;

        // Target UV rect (what we want to sample from the blurred texture)
        let tx = self.uv_offset[0];
        let ty = self.uv_offset[1];
        let tw = self.uv_scale[0];
        let th = self.uv_scale[1];

        // Calculate adjusted source_rect
        // The shader does: out.uv = source_rect.xy + base_uv * source_rect.zw
        // We want: at scissor edges, UV = target UV edges
        //
        // At base_uv = (sx, sy): want out.uv = (tx, ty)
        // At base_uv = (sx+sw, sy+sh): want out.uv = (tx+tw, ty+th)
        //
        // Solving: rw = tw / sw, rh = th / sh
        //          rx = tx - sx * rw, ry = ty - sy * rh
        let rw = if sw > 0.0001 { tw / sw } else { tw };
        let rh = if sh > 0.0001 { th / sh } else { th };
        let rx = tx - sx * rw;
        let ry = ty - sy * rh;

        [rx, ry, rw, rh]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanded_rect_center() {
        // Region in center of viewport - full padding applied
        let rect = [100.0, 100.0, 200.0, 150.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));

        // Padding should be 3*20 + 2 = 62
        assert!((expanded.padding - 62.0).abs() < 0.01);

        // Expanded rect should be larger by padding on all sides
        assert!(expanded.expanded[0] < rect[0]);
        assert!(expanded.expanded[1] < rect[1]);
        assert!(expanded.expanded[2] > rect[2]);
        assert!(expanded.expanded[3] > rect[3]);
    }

    #[test]
    fn expanded_rect_corner() {
        // Region at top-left corner - padding clamped at edges
        let rect = [0.0, 0.0, 100.0, 100.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));

        // Should be clamped at 0,0
        assert_eq!(expanded.expanded[0], 0.0);
        assert_eq!(expanded.expanded[1], 0.0);

        // UV offset should be 0 since no padding on left/top
        assert_eq!(expanded.uv_offset[0], 0.0);
        assert_eq!(expanded.uv_offset[1], 0.0);
    }

    #[test]
    fn expanded_rect_edge() {
        // Region at right edge - padding clamped on right
        let rect = [700.0, 100.0, 100.0, 100.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));

        // Right edge should be clamped to viewport
        assert!((expanded.expanded[0] + expanded.expanded[2] - 800.0).abs() < 0.01);
    }

    #[test]
    fn expanded_rect_source_uv() {
        let rect = [100.0, 100.0, 200.0, 150.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));
        let source_uv = expanded.source_uv_rect((800.0, 600.0));

        // UV coords should be in 0-1 range
        assert!(source_uv[0] >= 0.0 && source_uv[0] <= 1.0);
        assert!(source_uv[1] >= 0.0 && source_uv[1] <= 1.0);
        assert!(source_uv[2] > 0.0 && source_uv[2] <= 1.0);
        assert!(source_uv[3] > 0.0 && source_uv[3] <= 1.0);
    }

    #[test]
    fn expanded_rect_zero_blur() {
        // Zero blur radius should still have minimal padding
        let rect = [100.0, 100.0, 200.0, 150.0];
        let expanded = ExpandedRect::new(rect, 0.0, (800.0, 600.0));

        // Should have minimal padding (just the +2 safety margin)
        assert!((expanded.padding - 2.0).abs() < 0.01);
    }

    #[test]
    fn capacity_limits() {
        assert_eq!(DEFAULT_MAX_REGIONS, 8);
        assert_eq!(MAX_REGIONS_LIMIT, 16);
    }

    #[test]
    fn expanded_rect_composite_uv_consistency() {
        // Verify that composite UV rect correctly maps back to original region
        let rect = [100.0, 100.0, 200.0, 150.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));
        let composite_uv = expanded.composite_uv_rect();

        // UV offset + UV scale should map the original region
        // within the expanded texture
        assert!(composite_uv[0] >= 0.0); // x offset
        assert!(composite_uv[1] >= 0.0); // y offset
        assert!(composite_uv[2] > 0.0 && composite_uv[2] <= 1.0); // width scale
        assert!(composite_uv[3] > 0.0 && composite_uv[3] <= 1.0); // height scale

        // The sum of offset + scale should not exceed 1.0
        assert!(composite_uv[0] + composite_uv[2] <= 1.001);
        assert!(composite_uv[1] + composite_uv[3] <= 1.001);
    }

    #[test]
    fn expanded_rect_adds_uniform_padding() {
        // The expanded region should add the same padding on all sides
        let rect = [100.0, 100.0, 200.0, 100.0]; // 2:1 aspect ratio
        let expanded = ExpandedRect::new(rect, 10.0, (800.0, 600.0));

        // Calculate actual padding added on each side
        let padding_left = rect[0] - expanded.expanded[0];
        let padding_top = rect[1] - expanded.expanded[1];
        let padding_right = (expanded.expanded[0] + expanded.expanded[2]) - (rect[0] + rect[2]);
        let padding_bottom = (expanded.expanded[1] + expanded.expanded[3]) - (rect[1] + rect[3]);

        // All paddings should be approximately equal
        let expected_padding = expanded.padding;
        assert!((padding_left - expected_padding).abs() < 0.01);
        assert!((padding_top - expected_padding).abs() < 0.01);
        assert!((padding_right - expected_padding).abs() < 0.01);
        assert!((padding_bottom - expected_padding).abs() < 0.01);
    }

    #[test]
    fn expanded_rect_large_blur_radius() {
        // Test with a very large blur radius
        let rect = [400.0, 300.0, 100.0, 100.0];
        let expanded = ExpandedRect::new(rect, 100.0, (800.0, 600.0));

        // With 100 blur radius, padding = 3*100 + 2 = 302
        assert!((expanded.padding - 302.0).abs() < 0.01);

        // The expanded rect should still be within viewport
        assert!(expanded.expanded[0] >= 0.0);
        assert!(expanded.expanded[1] >= 0.0);
        assert!(expanded.expanded[0] + expanded.expanded[2] <= 800.0);
        assert!(expanded.expanded[1] + expanded.expanded[3] <= 600.0);
    }

    #[test]
    fn expanded_rect_bottom_right_corner() {
        // Region at bottom-right corner
        let rect = [700.0, 500.0, 100.0, 100.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));

        // Should be clamped at viewport edges
        assert!((expanded.expanded[0] + expanded.expanded[2] - 800.0).abs() < 0.01);
        assert!((expanded.expanded[1] + expanded.expanded[3] - 600.0).abs() < 0.01);
    }

    #[test]
    fn expanded_rect_full_viewport() {
        // Region that spans the entire viewport
        let rect = [0.0, 0.0, 800.0, 600.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));

        // Expanded should equal viewport (no room for padding)
        assert_eq!(expanded.expanded[0], 0.0);
        assert_eq!(expanded.expanded[1], 0.0);
        assert!((expanded.expanded[2] - 800.0).abs() < 0.01);
        assert!((expanded.expanded[3] - 600.0).abs() < 0.01);

        // UV offset should be 0 and scale should be 1
        assert_eq!(expanded.uv_offset[0], 0.0);
        assert_eq!(expanded.uv_offset[1], 0.0);
        assert!((expanded.uv_scale[0] - 1.0).abs() < 0.01);
        assert!((expanded.uv_scale[1] - 1.0).abs() < 0.01);
    }

    #[test]
    fn adjusted_source_rect_correctness() {
        // Test that adjusted_source_rect_for_scissor correctly maps scissor edges to target UVs
        let rect = [100.0, 100.0, 200.0, 200.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));

        // Scissor rect in physical pixels (assuming 1:1 scale for simplicity)
        let scissor = [100.0, 100.0, 200.0, 200.0];
        let viewport = (800.0, 600.0);

        let adjusted = expanded.adjusted_source_rect_for_scissor(scissor, viewport);

        // The shader formula: out.uv = source_rect.xy + base_uv * source_rect.zw
        // Verify at scissor edges:

        // At scissor top-left (100, 100): base_uv = (100/800, 100/600) = (0.125, 0.167)
        let base_uv_tl = (100.0 / 800.0, 100.0 / 600.0);
        let out_uv_tl = (
            adjusted[0] + base_uv_tl.0 * adjusted[2],
            adjusted[1] + base_uv_tl.1 * adjusted[3],
        );

        // At scissor bottom-right (300, 300): base_uv = (300/800, 300/600) = (0.375, 0.5)
        let base_uv_br = (300.0 / 800.0, 300.0 / 600.0);
        let out_uv_br = (
            adjusted[0] + base_uv_br.0 * adjusted[2],
            adjusted[1] + base_uv_br.1 * adjusted[3],
        );

        // Should map to composite UV rect
        let composite = expanded.composite_uv_rect();

        // Top-left should map to composite origin
        assert!((out_uv_tl.0 - composite[0]).abs() < 0.001,
            "TL x: {} != {}", out_uv_tl.0, composite[0]);
        assert!((out_uv_tl.1 - composite[1]).abs() < 0.001,
            "TL y: {} != {}", out_uv_tl.1, composite[1]);

        // Bottom-right should map to composite origin + size
        assert!((out_uv_br.0 - (composite[0] + composite[2])).abs() < 0.001,
            "BR x: {} != {}", out_uv_br.0, composite[0] + composite[2]);
        assert!((out_uv_br.1 - (composite[1] + composite[3])).abs() < 0.001,
            "BR y: {} != {}", out_uv_br.1, composite[1] + composite[3]);
    }

    #[test]
    fn adjusted_source_rect_with_hidpi() {
        // Test with 2x scale factor (scissor in physical pixels, viewport in physical pixels)
        let rect = [100.0, 100.0, 200.0, 200.0]; // logical pixels
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0)); // logical viewport

        // Scissor in physical pixels (2x scale)
        let scissor = [200.0, 200.0, 400.0, 400.0];
        let viewport = (1600.0, 1200.0); // physical viewport

        let adjusted = expanded.adjusted_source_rect_for_scissor(scissor, viewport);

        // Verify at scissor edges (in physical coords)
        let base_uv_tl = (200.0 / 1600.0, 200.0 / 1200.0);
        let out_uv_tl = (
            adjusted[0] + base_uv_tl.0 * adjusted[2],
            adjusted[1] + base_uv_tl.1 * adjusted[3],
        );

        let base_uv_br = (600.0 / 1600.0, 600.0 / 1200.0);
        let out_uv_br = (
            adjusted[0] + base_uv_br.0 * adjusted[2],
            adjusted[1] + base_uv_br.1 * adjusted[3],
        );

        let composite = expanded.composite_uv_rect();

        assert!((out_uv_tl.0 - composite[0]).abs() < 0.001,
            "HiDPI TL x: {} != {}", out_uv_tl.0, composite[0]);
        assert!((out_uv_tl.1 - composite[1]).abs() < 0.001,
            "HiDPI TL y: {} != {}", out_uv_tl.1, composite[1]);
        assert!((out_uv_br.0 - (composite[0] + composite[2])).abs() < 0.001,
            "HiDPI BR x: {} != {}", out_uv_br.0, composite[0] + composite[2]);
        assert!((out_uv_br.1 - (composite[1] + composite[3])).abs() < 0.001,
            "HiDPI BR y: {} != {}", out_uv_br.1, composite[1] + composite[3]);
    }
}
