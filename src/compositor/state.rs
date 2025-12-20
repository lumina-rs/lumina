//! Mutable per-frame state for the compositor.
//!
//! This module contains state that changes during rendering, such as
//! instance buffers and configuration. By separating it from immutable
//! GPU resources, we enable clean borrowing patterns.

use std::sync::Arc;

#[cfg(feature = "text")]
use crate::api::Color;
use crate::backend::buffers::QuadInstance;
#[cfg(feature = "text")]
use crate::backend::buffers::TextInstance;
use crate::compositor::config::BackdropConfig;
use crate::compositor::occlusion::OcclusionTracker;
use crate::compositor::region_blur_pool::DEFAULT_MAX_REGIONS;
use crate::compositor::resources::{InstanceBuffer, DEFAULT_SOLID_REGION_CAPACITY};

/// Text queued for rendering via the high-level `text()` API.
///
/// Requires the `text` feature.
#[cfg(feature = "text")]
#[derive(Clone)]
pub struct QueuedText {
    /// The text content to render.
    pub content: String,
    /// Position [x, y] in logical pixels.
    pub position: [f32; 2],
    /// Font size in logical pixels.
    pub font_size: f32,
    /// Line height in logical pixels.
    pub line_height: f32,
    /// Text color.
    pub color: Color,
    /// Maximum width for text wrapping (None = no wrapping).
    pub max_width: Option<f32>,
    /// Whether to use SDF rendering for resolution-independent scaling.
    ///
    /// When true, text is rendered using MTSDF (Multi-channel Signed Distance Fields),
    /// which remains sharp at any size. Ideal for:
    /// - Animated text with size changes
    /// - Zoom features
    /// - Headlines and titles
    ///
    /// When false (default), text uses raster rendering which is more memory-efficient
    /// but requires caching each unique size.
    pub scalable: bool,
}

/// Default buffer capacity for quad instances
pub const DEFAULT_BUFFER_CAPACITY: usize = 1024;

/// Mutable per-frame state owned by the compositor.
///
/// This state can be mutated independently from GPU resources, enabling
/// clean borrowing patterns in the render path. For example, we can
/// mutate `scaled_quad_buffer` while holding an immutable reference to
/// pipeline resources.
///
/// # Buffer Pooling
///
/// The `scaled_quad_buffer` and `scaled_text_buffer` are reused across
/// frames to avoid per-frame allocations. This significantly reduces
/// allocation overhead at high refresh rates (120Hz+).
pub struct CompositorState {
    /// Physical viewport size in pixels
    pub physical_size: (u32, u32),

    /// Display scale factor (1.0 = standard, 2.0 = Retina)
    pub scale_factor: f32,

    /// Cached surface format
    pub surface_format: Option<wgpu::TextureFormat>,

    /// Backdrop blur effect configuration
    pub backdrop_config: BackdropConfig,

    /// Whether backdrop blur effects are enabled
    pub backdrop_enabled: bool,

    /// GPU instance buffer capacity for background/foreground (number of quads)
    pub buffer_capacity: usize,

    /// GPU instance buffer capacity for solid regions (accessibility fallback)
    pub solid_region_capacity: usize,

    /// Reusable buffer for scaled quad instances (avoids per-frame allocations)
    pub scaled_quad_buffer: Vec<QuadInstance>,

    /// Reusable buffer for scaled text instances (avoids per-frame allocations)
    #[cfg(feature = "text")]
    pub scaled_text_buffer: Vec<TextInstance>,

    /// Stored device reference (for game engine integration)
    pub stored_device: Option<Arc<wgpu::Device>>,

    /// Stored queue reference (for game engine integration)
    pub stored_queue: Option<Arc<wgpu::Queue>>,

    /// Occlusion tracker for render culling optimization
    pub occlusion_tracker: Option<OcclusionTracker>,

    /// Queued text for high-level text API.
    /// Text is added via `compositor.text().queue()` and rendered in `render()`.
    #[cfg(feature = "text")]
    pub queued_text: Vec<QueuedText>,

    /// Maximum number of backdrop regions for lazy pool initialization.
    /// This stores the configured value so lazy init uses the right capacity.
    pub max_backdrop_regions: usize,
}

impl CompositorState {
    /// Creates a new state with default values.
    pub fn new(width: u32, height: u32, scale: f32) -> Self {
        Self::with_capacity(width, height, scale, DEFAULT_BUFFER_CAPACITY)
    }

    /// Creates a new state with a specific buffer capacity.
    pub fn with_capacity(width: u32, height: u32, scale: f32, buffer_capacity: usize) -> Self {
        Self {
            physical_size: (width, height),
            scale_factor: scale.max(0.001), // Clamp to prevent division by zero
            surface_format: None,
            backdrop_config: BackdropConfig::default(),
            backdrop_enabled: true,
            buffer_capacity,
            solid_region_capacity: DEFAULT_SOLID_REGION_CAPACITY,
            scaled_quad_buffer: Vec::with_capacity(buffer_capacity.min(4096)),
            #[cfg(feature = "text")]
            scaled_text_buffer: Vec::with_capacity(256),
            stored_device: None,
            stored_queue: None,
            occlusion_tracker: None,
            #[cfg(feature = "text")]
            queued_text: Vec::new(),
            max_backdrop_regions: DEFAULT_MAX_REGIONS,
        }
    }

    /// Sets the maximum number of backdrop regions for lazy pool initialization.
    pub fn set_max_backdrop_regions(&mut self, max_regions: usize) {
        self.max_backdrop_regions = max_regions;
    }

    /// Scales quad instances for HiDPI and uploads to an InstanceBuffer.
    ///
    /// This is the preferred method for uploading quads - each render stage
    /// should use its own InstanceBuffer to prevent buffer overwrites.
    ///
    /// Returns the number of instances uploaded.
    pub fn scale_and_upload_to_buffer(
        &mut self,
        queue: &wgpu::Queue,
        buffer: &mut InstanceBuffer,
        quads: &[QuadInstance],
    ) -> usize {
        if quads.is_empty() {
            buffer.clear();
            return 0;
        }

        if self.needs_scaling() {
            self.scaled_quad_buffer.clear();
            self.scaled_quad_buffer
                .extend(quads.iter().map(|q| q.scaled(self.scale_factor)));
            buffer.upload(queue, &self.scaled_quad_buffer)
        } else {
            buffer.upload(queue, quads)
        }
    }

    /// Scales text instances for HiDPI and uploads to the GPU buffer.
    ///
    /// Returns the number of instances uploaded.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn scale_and_upload_text(
        &mut self,
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        text: &[TextInstance],
    ) -> usize {
        let count = text.len();
        if count == 0 {
            return 0;
        }

        if self.needs_scaling() {
            self.scaled_text_buffer.clear();
            self.scaled_text_buffer
                .extend(text.iter().map(|i| i.scaled(self.scale_factor)));
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(&self.scaled_text_buffer));
        } else {
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(text));
        }

        count
    }

    /// Returns true if HiDPI scaling is needed.
    #[inline]
    pub fn needs_scaling(&self) -> bool {
        (self.scale_factor - 1.0).abs() >= 0.001
    }

    /// Returns the physical width.
    #[inline]
    pub fn width(&self) -> u32 {
        self.physical_size.0
    }

    /// Returns the physical height.
    #[inline]
    pub fn height(&self) -> u32 {
        self.physical_size.1
    }
}

impl Default for CompositorState {
    fn default() -> Self {
        Self::new(800, 600, 1.0)
    }
}
