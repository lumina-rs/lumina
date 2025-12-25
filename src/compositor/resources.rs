//! GPU resources for the compositor.
//!
//! This module contains immutable GPU resources that can be borrowed
//! independently from mutable per-frame state. This separation enables
//! clean borrowing patterns in the unified render API.

use crate::backend::buffers::QuadInstance;
use crate::backend::gradients::GradientBuffer;
use crate::backend::materials::MaterialCache;
use crate::backend::polygon_buffer::PolygonBuffer;
use crate::backend::pipelines::{
    BlitPipeline, BlurPipeline, DualFilterPipeline, FeedbackPipeline, KawasePipeline,
    MaterialPipeline, Pipeline, SdfPipeline, StyledTextPipeline, TextPipeline, VibrantTextPipeline,
};
use crate::backend::render_targets::{DepthStencilBuffer, RenderTargetManager};
use crate::compositor::region_blur_pool::RegionBlurPool;

#[cfg(feature = "text")]
use crate::text::{GlyphAtlas, TextRenderer};

#[cfg(feature = "text-sdf")]
use crate::backend::pipelines::SdfTextPipeline;
#[cfg(feature = "text-sdf")]
use crate::text::{SdfAtlas, SdfGenerator};

// ============================================================================
// Constants
// ============================================================================

/// Default capacity for the solid region buffer.
///
/// This buffer holds quads for the reduced-transparency fallback path
/// (accessibility setting). 64 is sufficient for most UI layouts with
/// multiple backdrop regions.
pub const DEFAULT_SOLID_REGION_CAPACITY: usize = 64;

// ============================================================================
// InstanceBuffer - Owned GPU buffer for quad instances
// ============================================================================

/// GPU instance buffer with capacity tracking and clear ownership semantics.
///
/// Each `InstanceBuffer` is owned by exactly one render stage, eliminating
/// timing-dependent buffer overwrites that occur when multiple passes share
/// a single buffer.
///
/// # Why Separate Buffers?
///
/// In wgpu, `queue.write_buffer()` is immediate - the CPU writes data to the
/// buffer before the command encoder is submitted. If multiple render passes
/// share a buffer and write to it at offset 0, later writes overwrite earlier
/// data before the GPU reads it.
///
/// With separate buffers, each pass owns its data exclusively:
/// - `background_buffer` - Pass 1a/1b (scene rendering)
/// - `foreground_buffer` - Pass 4 (overlay rendering)
///
/// # Example
///
/// ```rust,ignore
/// // Upload quads to the buffer
/// let count = buffer.upload(queue, &scaled_quads);
///
/// // In render pass - bind and draw
/// render_pass.set_vertex_buffer(1, buffer.slice());
/// render_pass.draw(0..6, 0..buffer.len() as u32);
/// ```
pub struct InstanceBuffer {
    buffer: wgpu::Buffer,
    capacity: usize,
    /// Number of instances currently in the buffer (set after upload)
    len: usize,
    label: &'static str,
}

impl InstanceBuffer {
    /// Creates a new instance buffer with the given capacity.
    ///
    /// # Arguments
    ///
    /// * `device` - The wgpu device for buffer allocation
    /// * `capacity` - Maximum number of `QuadInstance` elements
    /// * `label` - Debug label for GPU debugging tools (e.g., RenderDoc)
    pub fn new(device: &wgpu::Device, capacity: usize, label: &'static str) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: (capacity * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            buffer,
            capacity,
            len: 0,
            label,
        }
    }

    /// Uploads quad instances to the buffer.
    ///
    /// # Returns
    ///
    /// The number of instances uploaded. If `quads.len() > capacity`,
    /// only `capacity` instances are uploaded and a warning is logged.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let quads = vec![QuadInstance::new().at(0.0, 0.0).size(100.0, 100.0)];
    /// let count = buffer.upload(queue, &quads);
    /// assert_eq!(count, 1);
    /// ```
    pub fn upload(&mut self, queue: &wgpu::Queue, quads: &[QuadInstance]) -> usize {
        let count = quads.len().min(self.capacity);

        if quads.len() > self.capacity {
            log::warn!(
                "[lumina::compositor] {} buffer overflow: {} instances requested but only {} capacity. \
                Use CompositorBuilder::buffer_capacity() to increase.",
                self.label,
                quads.len(),
                self.capacity
            );
        }

        if count > 0 {
            queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&quads[..count]));
        }

        self.len = count;
        count
    }

    /// Returns the buffer slice for binding to a render pass.
    ///
    /// Use this when setting vertex buffers:
    /// ```rust,ignore
    /// render_pass.set_vertex_buffer(1, buffer.slice());
    /// ```
    pub fn slice(&self) -> wgpu::BufferSlice<'_> {
        self.buffer.slice(..)
    }

    /// Returns the number of instances currently in the buffer.
    ///
    /// This is set after each `upload()` call and represents the number
    /// of valid instances to draw.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Clears the buffer's instance count without deallocating.
    ///
    /// Call this at the start of a frame to reset state.
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Returns a reference to the underlying wgpu buffer.
    ///
    /// This is useful for code that needs direct buffer access for legacy patterns
    /// (e.g., `queue.write_buffer`) or when combining with other wgpu operations.
    ///
    /// For new code, prefer using [`upload()`](Self::upload) and [`slice()`](Self::slice).
    pub fn raw_buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }
}

/// Immutable GPU resources owned by the compositor.
///
/// These resources are created during initialization and don't change during
/// rendering. By separating them from mutable state, we can borrow them
/// independently, avoiding borrow checker conflicts in the render path.
///
/// # Resource Lifecycle
///
/// - Created during `Compositor::initialize()` or `CompositorBuilder::build()`
/// - Used throughout the compositor's lifetime
/// - Dropped when the compositor is dropped
pub struct CompositorResources {
    /// SDF shape rendering pipeline (required)
    pub sdf_pipeline: SdfPipeline,

    /// Blit/composite pipeline (required)
    pub blit_pipeline: BlitPipeline,

    /// Render target manager for offscreen textures
    pub render_targets: RenderTargetManager,

    /// Instance buffer for background quads (Pass 1a/1b - scene rendering).
    ///
    /// Separate from foreground to prevent buffer overwrites between passes.
    pub background_buffer: InstanceBuffer,

    /// Instance buffer for foreground quads (Pass 4 - overlay rendering).
    ///
    /// Separate from background to prevent buffer overwrites between passes.
    pub foreground_buffer: InstanceBuffer,

    /// Instance buffer for solid backdrop regions (reduced transparency path).
    ///
    /// Used when accessibility settings request no blur effects.
    pub solid_region_buffer: InstanceBuffer,

    /// Material cache for shared visual properties (gradients, borders, shadows).
    ///
    /// Materials are stored in a GPU buffer and referenced by ID from quads.
    /// Use `compositor.materials_mut()` to add materials.
    pub materials: MaterialCache,

    /// Gradient buffer for advanced multi-stop gradients.
    ///
    /// Gradients are stored in a GPU buffer and referenced by ID from materials.
    /// Use `compositor.gradients_mut()` to add gradients.
    pub gradients: GradientBuffer,

    /// Polygon buffer for shape primitives (triangles, stars, callouts, lines).
    ///
    /// Polygons are stored in a GPU buffer and referenced by ID from quads.
    /// Use `compositor.polygons_mut()` to add polygons.
    pub polygons: PolygonBuffer,

    /// Combined materials + gradients + polygons bind group (group 1).
    ///
    /// This bind group contains materials, gradients, and polygons storage buffers,
    /// consolidated to stay within wgpu's default max_bind_groups limit of 4.
    /// Use `rebuild_materials_gradients_bind_group()` after syncing to update.
    pub materials_gradients_bind_group: wgpu::BindGroup,

    /// Gaussian blur pipeline
    pub blur_pipeline: Option<BlurPipeline>,

    /// Kawase blur pipeline (faster alternative)
    pub kawase_pipeline: Option<KawasePipeline>,

    /// DualFilter blur pipeline (ultra-fast for large radii)
    pub dual_filter_pipeline: Option<DualFilterPipeline>,

    /// Material composite pipeline (vibrancy, brightness, noise)
    pub material_pipeline: Option<MaterialPipeline>,

    /// Text rendering pipeline
    pub text_pipeline: Option<TextPipeline>,

    /// Styled text pipeline (outlines and shadows)
    pub styled_text_pipeline: Option<StyledTextPipeline>,

    /// Vibrant text pipeline (backdrop-aware text)
    pub vibrant_text_pipeline: Option<VibrantTextPipeline>,

    /// Per-region blur target pool for artifact-free multi-region rendering
    pub region_blur_pool: Option<RegionBlurPool>,

    // === High-level text API resources ===
    // These are initialized when CompositorBuilder::with_text() is used.
    // Requires the `text` feature.

    /// Text renderer for shaping and glyph rasterization (high-level text API)
    #[cfg(feature = "text")]
    pub text_renderer: Option<TextRenderer>,

    /// Glyph atlas for texture caching (high-level text API)
    #[cfg(feature = "text")]
    pub glyph_atlas: Option<GlyphAtlas>,

    /// Instance buffer for text rendering (high-level text API)
    #[cfg(feature = "text")]
    pub text_instance_buffer: Option<wgpu::Buffer>,

    /// Instance buffer for styled text rendering (shadow/outline effects)
    /// StyledTextInstance is 208 bytes vs TextInstance's 80 bytes.
    #[cfg(feature = "text")]
    pub styled_text_instance_buffer: Option<wgpu::Buffer>,

    /// Instance buffer for vibrant text rendering (backdrop-aware text).
    /// Uses TextInstance (same as plain text) but needs separate buffer
    /// since vibrant text is rendered in a separate pass.
    #[cfg(feature = "text")]
    pub vibrant_text_instance_buffer: Option<wgpu::Buffer>,

    // === SDF text resources (feature: text-sdf) ===
    // These are initialized when CompositorBuilder::with_text() is used AND text-sdf feature is enabled.

    /// SDF text rendering pipeline for resolution-independent text
    #[cfg(feature = "text-sdf")]
    pub sdf_text_pipeline: Option<SdfTextPipeline>,

    /// SDF glyph atlas for size-independent caching
    #[cfg(feature = "text-sdf")]
    pub sdf_atlas: Option<SdfAtlas>,

    /// SDF glyph generator for creating MTSDF glyphs
    #[cfg(feature = "text-sdf")]
    pub sdf_generator: Option<SdfGenerator>,

    /// Instance buffer for SDF text rendering (separate from raster text buffer).
    ///
    /// SdfTextInstance is 160 bytes vs TextInstance's 80 bytes, so they need
    /// separate buffers to avoid overflow when both are used in the same frame.
    #[cfg(feature = "text-sdf")]
    pub sdf_text_instance_buffer: Option<wgpu::Buffer>,

    // === Feedback effect resources ===

    /// Feedback pipeline for render-to-texture effects (trails, tunnels, warp).
    pub feedback_pipeline: Option<FeedbackPipeline>,

    /// Feedback texture A (ping-pong buffer).
    /// Contains the result of previous frame's feedback transform.
    pub feedback_texture_a: Option<wgpu::Texture>,

    /// Feedback texture B (ping-pong buffer).
    /// Alternates with A to avoid read-write conflicts.
    pub feedback_texture_b: Option<wgpu::Texture>,

    /// View for feedback texture A.
    pub feedback_view_a: Option<wgpu::TextureView>,

    /// View for feedback texture B.
    pub feedback_view_b: Option<wgpu::TextureView>,

    // === Depth buffer for z-index ordering ===

    /// Depth buffer for z-index ordering across quads and text.
    ///
    /// When present, enables proper z-index ordering where higher z-index
    /// elements appear on top. Without this, text renders after all quads
    /// regardless of z-index.
    ///
    /// Created by `CompositorBuilder::with_depth_buffer()` or when using
    /// multi-ViewTree features.
    pub depth_buffer: Option<DepthStencilBuffer>,
}

impl CompositorResources {
    /// Checks if a specific pipeline is available.
    #[allow(dead_code)] // Useful for downstream API consumers
    pub fn has_pipeline(&self, pipeline: Pipeline) -> bool {
        match pipeline {
            Pipeline::Sdf => true, // Always present (required)
            Pipeline::Blit => true, // Always present (required)
            Pipeline::Blur => self.blur_pipeline.is_some(),
            Pipeline::Kawase => self.kawase_pipeline.is_some(),
            Pipeline::DualFilter => self.dual_filter_pipeline.is_some(),
            Pipeline::Material => self.material_pipeline.is_some(),
            Pipeline::Text => self.text_pipeline.is_some(),
            Pipeline::StyledText => self.styled_text_pipeline.is_some(),
            Pipeline::VibrantText => self.vibrant_text_pipeline.is_some(),
            Pipeline::Feedback => self.feedback_pipeline.is_some(),
            #[cfg(feature = "text-sdf")]
            Pipeline::SdfText => self.sdf_text_pipeline.is_some(),
        }
    }

    /// Returns true if SDF text support is enabled.
    ///
    /// When enabled, text with `.scalable()` will be rendered using the SDF pipeline
    /// for resolution-independent scaling.
    #[cfg(feature = "text-sdf")]
    pub fn has_sdf_text_support(&self) -> bool {
        self.sdf_text_pipeline.is_some()
            && self.sdf_atlas.is_some()
            && self.sdf_generator.is_some()
            && self.sdf_text_instance_buffer.is_some()
    }

    /// Returns true if SDF text support is enabled (stub for non-sdf builds).
    #[cfg(not(feature = "text-sdf"))]
    #[allow(dead_code)] // Used only when text-sdf feature is enabled
    pub fn has_sdf_text_support(&self) -> bool {
        false
    }

    /// Returns true if any blur pipeline is available.
    pub fn has_any_blur_pipeline(&self) -> bool {
        self.blur_pipeline.is_some()
            || self.kawase_pipeline.is_some()
            || self.dual_filter_pipeline.is_some()
    }

    /// Returns true if high-level text support is enabled.
    ///
    /// When enabled, you can use `compositor.text("Hello").at(x, y).queue()`
    /// and text will be automatically rendered in `render()`.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn has_text_support(&self) -> bool {
        self.text_renderer.is_some() && self.glyph_atlas.is_some() && self.text_instance_buffer.is_some()
    }

    /// Returns false when the `text` feature is not enabled.
    #[cfg(not(feature = "text"))]
    pub fn has_text_support(&self) -> bool {
        false
    }

    /// Returns true if feedback effect support is enabled.
    ///
    /// When enabled, you can use `compositor.enable_feedback(config)` to
    /// enable feedback effects (trails, tunnels, warps).
    pub fn has_feedback_support(&self) -> bool {
        self.feedback_pipeline.is_some()
            && self.feedback_texture_a.is_some()
            && self.feedback_texture_b.is_some()
    }

    /// Returns the depth attachment for a render pass, if depth buffer exists.
    ///
    /// # Arguments
    ///
    /// * `clear` - If true, clears the depth buffer to 0.0 (for first pass).
    ///             If false, loads existing depth values (for subsequent passes).
    ///
    /// Note: We clear to 0.0 and use `CompareFunction::GreaterEqual` because our
    /// z-index convention is "higher z = on top". This is inverted from typical
    /// depth buffer usage where "smaller z = closer".
    pub fn depth_attachment(&self, clear: bool) -> Option<wgpu::RenderPassDepthStencilAttachment<'_>> {
        self.depth_buffer.as_ref().map(|db| {
            wgpu::RenderPassDepthStencilAttachment {
                view: &db.view,
                depth_ops: Some(wgpu::Operations {
                    load: if clear {
                        wgpu::LoadOp::Clear(0.0) // Clear to 0.0 for Greater comparison
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }
        })
    }
}
