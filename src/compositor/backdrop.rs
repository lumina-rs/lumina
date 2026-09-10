//! Backdrop region types for per-element blur effects.

use crate::backend::buffers::{QuadInstance, RenderLayer};
use crate::compositor::config::BackdropConfig;

/// Reference-level identity of the shape a backdrop region clips to.
///
/// This names *which* SDF the material composite shader evaluates as the
/// region's mask; the actual geometry (polygon vertices, line endpoints)
/// already lives in the GPU polygon storage buffer keyed by `id`. Making the
/// identity one value — rather than a `shape_type` / `polygon_id` /
/// `vertex_count` trio set by independent builders — means it cannot be set
/// halfway: a polygon can never carry an id while the discriminant still reads
/// rounded-rect, which silently masked nothing and filled the whole bounding
/// box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClipShape {
    /// Rounded rectangle (the default). Corner radii live on the region.
    #[default]
    RoundedRect,
    /// Ellipse inscribed in the region's rect.
    Ellipse,
    /// Polygon whose vertices are stored in the GPU polygon buffer at `id`.
    Polygon {
        /// Index into the polygon storage buffer.
        id: u32,
        /// Number of vertices, used by the polygon SDF.
        vertices: u8,
    },
    /// Line/capsule whose endpoints are stored in the GPU polygon buffer at `id`.
    Line {
        /// Index into the polygon storage buffer.
        id: u32,
    },
}

impl ClipShape {
    /// Recovers the reference-level shape identity from a quad.
    ///
    /// The quad's `shape_type` discriminant (see [`QuadInstance::shape_type`])
    /// selects the variant; polygon and line variants copy the quad's
    /// `polygon_id` (and vertex count) so the region masks to the same geometry
    /// the SDF quad draws. Arc (and any unknown discriminant) has no backdrop
    /// mask and falls back to [`ClipShape::RoundedRect`].
    pub(crate) fn from_quad(quad: &QuadInstance) -> Self {
        match quad.shape_type() {
            1 => Self::Ellipse,
            2 => Self::Polygon {
                id: quad.polygon_id,
                vertices: quad.vertex_count(),
            },
            3 => Self::Line {
                id: quad.polygon_id,
            },
            _ => Self::RoundedRect,
        }
    }

    /// Lowers to the GPU triple `(shape_type, polygon_id, vertex_count)` the
    /// material composite uniform expects. Discriminants match
    /// [`Shape::shape_type_id`](crate::api::shape::Shape::shape_type_id):
    /// 0=RoundedRect, 1=Ellipse, 2=Polygon, 3=Line.
    pub(in crate::compositor) fn lower(&self) -> (u8, u32, u8) {
        match *self {
            Self::RoundedRect => (0, 0, 0),
            Self::Ellipse => (1, 0, 0),
            Self::Polygon { id, vertices } => (2, id, vertices),
            Self::Line { id } => (3, id, 0),
        }
    }
}

/// A region with backdrop blur effect applied.
///
/// Use this to apply backdrop blur to specific UI elements rather than
/// the entire screen. Each region has its own configuration, allowing
/// for different blur strengths, vibrancy, etc. per element.
#[derive(Debug, Clone, Copy)]
pub struct BackdropRegion {
    /// Un-rotated bounding rectangle in logical pixels: (x, y, width, height).
    ///
    /// This is the quad's rect *before* rotation — it defines the SDF mask
    /// shape (half_size, corner radii) in the material composite shader.
    /// For the blit source area / scissor / hardware clipping, the
    /// axis-aligned bounding box of the rotated rect is used instead
    /// (see [`aabb`](Self::aabb)).
    pub rect: [f32; 4],
    /// Corner radii in logical pixels: [top-left, top-right, bottom-right, bottom-left].
    /// Set to [0.0; 4] for sharp corners.
    pub corner_radii: [f32; 4],
    /// Configuration for this region's backdrop effect.
    pub config: BackdropConfig,
    /// Rotation angle in radians (Z-axis rotation around the region center).
    ///
    /// Two things happen when this is non-zero:
    /// 1. The blit source area / scissor / physical rect all expand to the
    ///    axis-aligned bounding box of the rotated rect, so the blurred
    ///    backdrop fully covers the rotated geometry.
    /// 2. The material composite shader counter-rotates fragment positions
    ///    by `-rotation` before SDF evaluation (mask, gradient, lens dome),
    ///    so the distortion follows the rotated quad. Refraction offsets are
    ///    then rotated back to screen space before being applied.
    pub rotation: f32,
    /// The shape this region's backdrop is clipped to.
    ///
    /// One value carries the mask identity, which the material composite shader
    /// lowers to select the correct SDF. Defaults to
    /// [`ClipShape::RoundedRect`], which pairs with `corner_radii` above.
    pub shape: ClipShape,
}

impl BackdropRegion {
    /// Creates a new backdrop region with sharp corners.
    pub fn new(x: f32, y: f32, width: f32, height: f32, config: BackdropConfig) -> Self {
        Self {
            rect: [x, y, width, height],
            corner_radii: [0.0; 4],
            config,
            rotation: 0.0,
            shape: ClipShape::RoundedRect,
        }
    }

    /// Creates a new backdrop region with rounded corners.
    ///
    /// # Arguments
    /// * `x`, `y` - Position in logical pixels
    /// * `width`, `height` - Size in logical pixels
    /// * `corner_radii` - Corner radii [top-left, top-right, bottom-right, bottom-left]
    /// * `config` - Backdrop configuration
    pub fn new_rounded(
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        corner_radii: [f32; 4],
        config: BackdropConfig,
    ) -> Self {
        Self {
            rect: [x, y, width, height],
            corner_radii,
            config,
            rotation: 0.0,
            shape: ClipShape::RoundedRect,
        }
    }

    /// Creates a backdrop region with default configuration.
    pub fn default_at(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self::new(x, y, width, height, BackdropConfig::default())
    }

    /// Creates a frosted glass region.
    pub fn frosted_glass(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self::new(x, y, width, height, BackdropConfig::frosted_glass())
    }

    /// Creates a vibrant dark region.
    pub fn vibrant_dark(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self::new(x, y, width, height, BackdropConfig::vibrant_dark())
    }

    /// Sets uniform corner radius, returning self for chaining.
    #[must_use]
    pub fn with_corner_radius(mut self, radius: f32) -> Self {
        self.corner_radii = [radius; 4];
        self
    }

    /// Sets per-corner radii, returning self for chaining.
    #[must_use]
    pub fn with_corner_radii(mut self, radii: [f32; 4]) -> Self {
        self.corner_radii = radii;
        self
    }

    /// Sets rotation in radians, returning self for chaining.
    #[must_use]
    pub fn with_rotation(mut self, radians: f32) -> Self {
        self.rotation = radians;
        self
    }

    /// Sets the clip shape, returning self for chaining.
    ///
    /// The shape and its geometry travel together in one [`ClipShape`] value,
    /// so a polygon region can never be left with its id set but its
    /// discriminant still reading rounded-rect — the failure mode that made a
    /// masked region silently fill its whole bounding box.
    #[must_use]
    pub fn with_shape(mut self, shape: ClipShape) -> Self {
        self.shape = shape;
        self
    }

    /// Returns the region bounds as (x, y, width, height).
    #[inline]
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        (self.rect[0], self.rect[1], self.rect[2], self.rect[3])
    }

    /// Returns true if any corner has a non-zero radius.
    #[inline]
    pub fn has_rounded_corners(&self) -> bool {
        self.corner_radii.iter().any(|&r| r > 0.0)
    }

    /// Returns the axis-aligned bounding box of the rotated region as (x, y, width, height).
    ///
    /// When `rotation` is zero this returns the same values as [`bounds`](Self::bounds).
    /// For non-zero rotation, computes the AABB of the rect rotated around its center.
    ///
    /// Used for:
    /// - The blit source area (so the blur captures the full rotated shape).
    /// - The scissor/physical rect (hardware clipping bounds).
    /// - The domain of `composite_uv_rect` in the material composite shader.
    ///
    /// The AABB half-extents for rotation angle θ:
    ///   `aabb_hw = |hw·cos θ| + |hh·sin θ|`
    ///   `aabb_hh = |hw·sin θ| + |hh·cos θ|`
    ///
    /// Rotation preserves the center, so only the extents grow.
    #[inline]
    pub fn aabb(&self) -> (f32, f32, f32, f32) {
        let (x, y, w, h) = self.bounds();
        if self.rotation.abs() < 1e-6 {
            return (x, y, w, h);
        }
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let hw = w * 0.5;
        let hh = h * 0.5;
        let cos_r = self.rotation.cos().abs();
        let sin_r = self.rotation.sin().abs();
        let aabb_hw = hw * cos_r + hh * sin_r;
        let aabb_hh = hw * sin_r + hh * cos_r;
        (cx - aabb_hw, cy - aabb_hh, aabb_hw * 2.0, aabb_hh * 2.0)
    }

    /// Creates a BackdropRegion from a QuadInstance.
    ///
    /// Uses the quad's position, size, and corner radii.
    /// The config parameter specifies the blur configuration.
    ///
    /// # Example
    /// ```ignore
    /// let quad = QuadInstance::new()
    ///     .at(100.0, 100.0)
    ///     .size(200.0, 150.0)
    ///     .corner_radius(16.0)
    ///     .needs_backdrop();
    ///
    /// let region = BackdropRegion::from_quad(&quad, BackdropConfig::frosted_glass());
    /// ```
    ///
    /// # See Also
    /// - [`from_quad_material`](Self::from_quad_material) for creating a region
    ///   using the quad's material's embedded backdrop config
    pub fn from_quad(quad: &QuadInstance, config: BackdropConfig) -> Self {
        // Extract Z-axis rotation from quaternion [x, y, z, w].
        // For a pure Z rotation: quat = [0, 0, sin(θ/2), cos(θ/2)]
        let rotation = 2.0 * quad.rotation[2].atan2(quad.rotation[3]);
        Self {
            rect: [
                quad.position[0],
                quad.position[1],
                quad.size[0],
                quad.size[1],
            ],
            corner_radii: quad.radii,
            config,
            rotation,
            shape: ClipShape::from_quad(quad),
        }
    }

    /// Creates a BackdropRegion from a QuadInstance using the default config.
    pub fn from_quad_default(quad: &QuadInstance) -> Self {
        Self::from_quad(quad, BackdropConfig::default())
    }

    /// Creates a BackdropRegion from a QuadInstance using frosted glass config.
    pub fn from_quad_frosted(quad: &QuadInstance) -> Self {
        Self::from_quad(quad, BackdropConfig::frosted_glass())
    }

    /// Creates a BackdropRegion from a QuadInstance and its material.
    ///
    /// Uses the material's embedded backdrop configuration (blur radius, vibrancy,
    /// brightness, noise, tint) to create the region config.
    ///
    /// # Arguments
    /// * `quad` - The quad defining the region geometry
    /// * `material` - The material containing backdrop configuration
    ///
    /// # Example
    /// ```ignore
    /// let material = Material::new()
    ///     .backdrop_blur(BackdropConfig::frosted_glass())
    ///     .border(1.0, Color::WHITE)
    ///     .build();
    ///
    /// let quad = QuadInstance::new()
    ///     .at(100.0, 100.0)
    ///     .size(200.0, 150.0)
    ///     .corner_radius(16.0)
    ///     .material(material_id);
    ///
    /// let region = BackdropRegion::from_quad_material(&quad, &material);
    /// ```
    pub fn from_quad_material(
        quad: &QuadInstance,
        material: &crate::backend::materials::QuadMaterial,
    ) -> Self {
        Self::from_quad(quad, BackdropConfig::from_material(material))
    }
}

/// Result of partitioning quads by render layer.
///
/// Use this with [`partition_quads`] to split a quad list into background,
/// foreground, and overlay groups based on their [`RenderLayer`].
#[derive(Debug, Clone)]
pub struct PartitionedQuads<'a> {
    /// Background layer quads (render first, will be blurred).
    pub background: Vec<&'a QuadInstance>,
    /// Foreground layer quads (render after blur).
    pub foreground: Vec<&'a QuadInstance>,
    /// Overlay layer quads (always render last, on top of everything).
    pub overlay: Vec<&'a QuadInstance>,
}

/// Partitions quads based on their [`RenderLayer`].
///
/// Returns separate lists for background, foreground, and overlay quads.
/// Use this to prepare quads for [`RenderRequest`](super::RenderRequest)
/// with backdrop effects.
///
/// Layer assignment is explicit via `.layer()` or implicit via `.needs_backdrop()`:
/// - `RenderLayer::Background` (default): Rendered first, becomes part of blurred backdrop
/// - `RenderLayer::Foreground`: Rendered after backdrop blur is applied
/// - `RenderLayer::Overlay`: Rendered last, always on top (debug tools, tooltips)
///
/// # Example
/// ```ignore
/// let all_quads = vec![
///     QuadInstance::new().at(0.0, 0.0).size(800.0, 600.0),  // Background (default)
///     QuadInstance::new().at(100.0, 100.0).size(200.0, 150.0).needs_backdrop(),  // Foreground
///     QuadInstance::new().at(10.0, 10.0).size(50.0, 20.0).layer(RenderLayer::Overlay),  // Overlay
/// ];
///
/// let partitioned = partition_quads(&all_quads);
/// assert_eq!(partitioned.background.len(), 1);
/// assert_eq!(partitioned.foreground.len(), 1);
/// assert_eq!(partitioned.overlay.len(), 1);
/// A ramped backdrop blur, resolved against the region's blur target.
///
/// Built once per region per frame from the region's [`BackdropConfig::ramp`]
/// and its [`ExpandedRect`], so both render paths hand the pyramid resolve
/// the same geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProgressiveBackdrop {
    /// Where the blur ramps from sharp to soft, in fractions of the region.
    pub ramp: crate::api::BlurRamp,
    /// The region's box inside the blur target, `[u, v, w, h]` in `0..1`.
    pub element_uv: [f32; 4],
    /// Gaussian-equivalent σ at ramp value 1, in blur-target pixels.
    pub sigma_pool: f32,
}

impl ProgressiveBackdrop {
    /// The resolve geometry for a region whose padded box `expanded` is
    /// stretched over a `pool_size` blur target.
    ///
    /// The blit stretches the expanded rect over the whole target, so a σ
    /// given in logical pixels becomes `σ · sqrt(sx · sy)` target pixels —
    /// the geometric mean of the two axes' stretch, the same isotropic
    /// approximation the uniform blur passes make when they take the logical
    /// radius as their kernel width.
    pub fn for_region(
        ramp: crate::api::BlurRamp,
        radius_logical: f32,
        expanded: &crate::compositor::region_blur_pool::ExpandedRect,
        pool_size: (u32, u32),
    ) -> Self {
        let [_, _, ew, eh] = expanded.expanded;
        let sx = pool_size.0 as f32 / ew.max(1.0);
        let sy = pool_size.1 as f32 / eh.max(1.0);
        Self {
            ramp,
            element_uv: expanded.composite_uv_rect(),
            sigma_pool: radius_logical.max(0.0) * (sx * sy).sqrt(),
        }
    }
}

/// ```
pub fn partition_quads(quads: &[QuadInstance]) -> PartitionedQuads<'_> {
    let mut background = Vec::new();
    let mut foreground = Vec::new();
    let mut overlay = Vec::new();

    for quad in quads {
        match quad.render_layer() {
            RenderLayer::Background => background.push(quad),
            RenderLayer::Foreground => foreground.push(quad),
            RenderLayer::Overlay => overlay.push(quad),
        }
    }

    PartitionedQuads {
        background,
        foreground,
        overlay,
    }
}

/// Creates BackdropRegions from quads that have the backdrop flag set.
///
/// Uses the specified config for all regions. For per-quad config, use
/// [`BackdropRegion::from_quad`] directly.
///
/// # Example
/// ```ignore
/// let quads = vec![
///     QuadInstance::new().at(100.0, 100.0).size(200.0, 150.0).corner_radius(16.0).needs_backdrop(),
///     QuadInstance::new().at(400.0, 100.0).size(200.0, 150.0).corner_radius(8.0).needs_backdrop(),
/// ];
///
/// let regions = regions_from_quads(&quads, BackdropConfig::frosted_glass());
/// assert_eq!(regions.len(), 2);
/// ```
pub fn regions_from_quads(quads: &[QuadInstance], config: BackdropConfig) -> Vec<BackdropRegion> {
    quads
        .iter()
        .filter(|q| q.has_backdrop())
        .map(|q| BackdropRegion::from_quad(q, config))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn progressive_backdrop_maps_the_region_into_the_stretched_target() {
        use crate::compositor::region_blur_pool::ExpandedRect;
        // A 100×50 region with σ 4 pads by ceil(12) + 2 = 14 per side inside a
        // roomy viewport, so the expanded rect is 128×78.
        let expanded = ExpandedRect::new([100.0, 100.0, 100.0, 50.0], 4.0, (1000.0, 1000.0));
        assert_eq!(expanded.expanded, [86.0, 86.0, 128.0, 78.0]);
        let p = super::ProgressiveBackdrop::for_region(
            crate::api::BlurRamp::vertical(),
            4.0,
            &expanded,
            (256, 156),
        );
        // The target is exactly twice the expanded rect on both axes.
        assert!((p.sigma_pool - 8.0).abs() < 1e-4, "{}", p.sigma_pool);
        assert_eq!(p.element_uv, expanded.composite_uv_rect());
        assert!((p.element_uv[0] - 14.0 / 128.0).abs() < 1e-6);
        assert!((p.element_uv[2] - 100.0 / 128.0).abs() < 1e-6);
    }
    use super::*;

    #[test]
    fn backdrop_region_new() {
        let region = BackdropRegion::new(10.0, 20.0, 100.0, 50.0, BackdropConfig::default());
        assert_eq!(region.rect, [10.0, 20.0, 100.0, 50.0]);
        assert_eq!(region.corner_radii, [0.0; 4]);
    }

    #[test]
    fn backdrop_region_new_rounded() {
        let radii = [5.0, 10.0, 15.0, 20.0];
        let region =
            BackdropRegion::new_rounded(0.0, 0.0, 200.0, 100.0, radii, BackdropConfig::default());
        assert_eq!(region.corner_radii, radii);
    }

    #[test]
    fn backdrop_region_bounds() {
        let region = BackdropRegion::new(15.0, 25.0, 300.0, 150.0, BackdropConfig::default());
        let (x, y, w, h) = region.bounds();
        assert!((x - 15.0).abs() < 0.001);
        assert!((y - 25.0).abs() < 0.001);
        assert!((w - 300.0).abs() < 0.001);
        assert!((h - 150.0).abs() < 0.001);
    }

    #[test]
    fn backdrop_region_has_rounded_corners_false() {
        let region = BackdropRegion::new(0.0, 0.0, 100.0, 100.0, BackdropConfig::default());
        assert!(!region.has_rounded_corners());
    }

    #[test]
    fn backdrop_region_has_rounded_corners_true() {
        let region = BackdropRegion::new(0.0, 0.0, 100.0, 100.0, BackdropConfig::default())
            .with_corner_radius(10.0);
        assert!(region.has_rounded_corners());
    }

    #[test]
    fn backdrop_region_has_rounded_corners_single_corner() {
        let region = BackdropRegion::new_rounded(
            0.0,
            0.0,
            100.0,
            100.0,
            [5.0, 0.0, 0.0, 0.0], // Only top-left
            BackdropConfig::default(),
        );
        assert!(region.has_rounded_corners());
    }

    #[test]
    fn backdrop_region_with_corner_radius() {
        let region = BackdropRegion::new(0.0, 0.0, 100.0, 100.0, BackdropConfig::default())
            .with_corner_radius(8.0);
        assert_eq!(region.corner_radii, [8.0, 8.0, 8.0, 8.0]);
    }

    #[test]
    fn backdrop_region_with_corner_radii() {
        let radii = [1.0, 2.0, 3.0, 4.0];
        let region = BackdropRegion::new(0.0, 0.0, 100.0, 100.0, BackdropConfig::default())
            .with_corner_radii(radii);
        assert_eq!(region.corner_radii, radii);
    }

    #[test]
    fn backdrop_region_default_at() {
        let region = BackdropRegion::default_at(50.0, 60.0, 200.0, 100.0);
        assert_eq!(region.rect, [50.0, 60.0, 200.0, 100.0]);
        assert_eq!(region.corner_radii, [0.0; 4]);
    }

    #[test]
    fn backdrop_region_frosted_glass() {
        let region = BackdropRegion::frosted_glass(0.0, 0.0, 100.0, 100.0);
        // frosted_glass config should have specific values
        assert!(region.config.blur_radius > 0.0);
    }

    #[test]
    fn backdrop_region_vibrant_dark() {
        let region = BackdropRegion::vibrant_dark(0.0, 0.0, 100.0, 100.0);
        // vibrant_dark should have vibrancy > 1.0
        assert!(region.config.vibrancy > 1.0);
    }

    #[test]
    fn backdrop_region_builder_chain() {
        let region = BackdropRegion::frosted_glass(10.0, 20.0, 300.0, 200.0)
            .with_corner_radius(12.0)
            .with_corner_radii([5.0, 10.0, 15.0, 20.0]);

        // Last call wins
        assert_eq!(region.corner_radii, [5.0, 10.0, 15.0, 20.0]);
        assert_eq!(region.rect, [10.0, 20.0, 300.0, 200.0]);
    }

    #[test]
    fn backdrop_region_from_quad() {
        let quad = QuadInstance::new()
            .at(100.0, 200.0)
            .size(300.0, 150.0)
            .corner_radius(16.0);

        let region = BackdropRegion::from_quad(&quad, BackdropConfig::frosted_glass());
        assert_eq!(region.rect, [100.0, 200.0, 300.0, 150.0]);
        assert_eq!(region.corner_radii, [16.0, 16.0, 16.0, 16.0]);
    }

    #[test]
    fn backdrop_region_from_quad_default() {
        let quad = QuadInstance::new().at(50.0, 60.0).size(200.0, 100.0);

        let region = BackdropRegion::from_quad_default(&quad);
        assert_eq!(region.rect, [50.0, 60.0, 200.0, 100.0]);
    }

    #[test]
    fn backdrop_region_from_quad_frosted() {
        let quad = QuadInstance::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .corner_radii([8.0, 12.0, 16.0, 20.0]);

        let region = BackdropRegion::from_quad_frosted(&quad);
        assert_eq!(region.corner_radii, [8.0, 12.0, 16.0, 20.0]);
        assert!(region.config.blur_radius > 0.0);
    }

    #[test]
    fn partition_quads_empty() {
        let quads: Vec<QuadInstance> = vec![];
        let partitioned = partition_quads(&quads);
        assert!(partitioned.background.is_empty());
        assert!(partitioned.foreground.is_empty());
        assert!(partitioned.overlay.is_empty());
    }

    #[test]
    fn partition_quads_all_background() {
        let quads = vec![
            QuadInstance::new().at(0.0, 0.0).size(100.0, 100.0),
            QuadInstance::new().at(200.0, 0.0).size(100.0, 100.0),
        ];
        let partitioned = partition_quads(&quads);
        assert_eq!(partitioned.background.len(), 2);
        assert!(partitioned.foreground.is_empty());
        assert!(partitioned.overlay.is_empty());
    }

    #[test]
    fn partition_quads_all_foreground() {
        let quads = vec![
            QuadInstance::new()
                .at(0.0, 0.0)
                .size(100.0, 100.0)
                .needs_backdrop(),
            QuadInstance::new()
                .at(200.0, 0.0)
                .size(100.0, 100.0)
                .needs_backdrop(),
        ];
        let partitioned = partition_quads(&quads);
        assert!(partitioned.background.is_empty());
        assert_eq!(partitioned.foreground.len(), 2);
        assert!(partitioned.overlay.is_empty());
    }

    #[test]
    fn partition_quads_mixed() {
        let quads = vec![
            QuadInstance::new().at(0.0, 0.0).size(800.0, 600.0), // background
            QuadInstance::new()
                .at(100.0, 100.0)
                .size(200.0, 150.0)
                .needs_backdrop(), // foreground
            QuadInstance::new().at(50.0, 50.0).size(50.0, 50.0), // background
            QuadInstance::new()
                .at(400.0, 100.0)
                .size(200.0, 150.0)
                .needs_backdrop(), // foreground
        ];
        let partitioned = partition_quads(&quads);
        assert_eq!(partitioned.background.len(), 2);
        assert_eq!(partitioned.foreground.len(), 2);
        assert!(partitioned.overlay.is_empty());
    }

    #[test]
    fn partition_quads_with_overlay() {
        let quads = vec![
            QuadInstance::new().at(0.0, 0.0).size(800.0, 600.0), // background
            QuadInstance::new()
                .at(100.0, 100.0)
                .size(200.0, 150.0)
                .needs_backdrop(), // foreground
            QuadInstance::new()
                .at(10.0, 10.0)
                .size(50.0, 20.0)
                .layer(RenderLayer::Overlay), // overlay
        ];
        let partitioned = partition_quads(&quads);
        assert_eq!(partitioned.background.len(), 1);
        assert_eq!(partitioned.foreground.len(), 1);
        assert_eq!(partitioned.overlay.len(), 1);
    }

    #[test]
    fn partition_quads_explicit_layers() {
        let quads = vec![
            QuadInstance::new()
                .at(0.0, 0.0)
                .layer(RenderLayer::Background),
            QuadInstance::new()
                .at(100.0, 100.0)
                .layer(RenderLayer::Foreground),
            QuadInstance::new()
                .at(200.0, 200.0)
                .layer(RenderLayer::Overlay),
        ];
        let partitioned = partition_quads(&quads);
        assert_eq!(partitioned.background.len(), 1);
        assert_eq!(partitioned.foreground.len(), 1);
        assert_eq!(partitioned.overlay.len(), 1);
    }

    #[test]
    fn regions_from_quads_empty() {
        let quads: Vec<QuadInstance> = vec![];
        let regions = regions_from_quads(&quads, BackdropConfig::default());
        assert!(regions.is_empty());
    }

    #[test]
    fn regions_from_quads_filters_non_backdrop() {
        let quads = vec![
            QuadInstance::new().at(0.0, 0.0).size(100.0, 100.0), // no backdrop
            QuadInstance::new()
                .at(200.0, 0.0)
                .size(100.0, 100.0)
                .needs_backdrop(), // backdrop
        ];
        let regions = regions_from_quads(&quads, BackdropConfig::frosted_glass());
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0].rect, [200.0, 0.0, 100.0, 100.0]);
    }

    #[test]
    fn regions_from_quads_preserves_radii() {
        let quads = vec![
            QuadInstance::new()
                .at(100.0, 100.0)
                .size(200.0, 150.0)
                .corner_radii([4.0, 8.0, 12.0, 16.0])
                .needs_backdrop(),
        ];
        let regions = regions_from_quads(&quads, BackdropConfig::default());
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0].corner_radii, [4.0, 8.0, 12.0, 16.0]);
    }

    #[test]
    fn quad_needs_backdrop_flag() {
        let quad_without = QuadInstance::new();
        assert!(!quad_without.has_backdrop());

        let quad_with = QuadInstance::new().needs_backdrop();
        assert!(quad_with.has_backdrop());
    }
}
