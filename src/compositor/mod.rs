//! Render graph and pass management.
//!
//! The compositor orchestrates the rendering process:
//! - Building the render graph from the view hierarchy
//! - Managing render passes (scene, blur, composite)
//! - Handling offscreen render targets
//! - Text rendering on top of effects
//! - Automatic HiDPI scaling from logical to physical coordinates
//!
//! # HiDPI Support
//!
//! The compositor supports HiDPI/Retina displays transparently. Set the scale
//! factor once via [`Compositor::set_scale_factor`], and all rendering methods
//! will automatically scale coordinates from logical to physical pixels.
//!
//! ## Important: Both Compositor and TextRenderer Need Scale Factor
//!
//! If you're rendering text, you must set the scale factor on **both** the
//! compositor and the text renderer to ensure consistent scaling:
//!
//! ```ignore
//! // Setup (once, when creating renderers)
//! let scale = window.scale_factor() as f32;
//!
//! // IMPORTANT: Set scale factor on BOTH compositor and text renderer
//! compositor.set_scale_factor(scale);
//! text_renderer.set_scale_factor(scale);
//!
//! // In render loop - work entirely in logical coordinates
//! let (w, h) = compositor.logical_size();
//! let quad = QuadInstance::new()
//!     .at(24.0, 24.0)           // logical pixels
//!     .size(w - 48.0, 100.0);   // logical pixels
//! compositor.render(...)?;  // returns Result, scaling handled automatically
//! ```
//!
//! If you forget to set the scale factor on the text renderer, text will
//! appear at the wrong size on HiDPI displays.

mod region_blur_pool;

pub use region_blur_pool::{ExpandedRect, RegionBlurPool, DEFAULT_MAX_REGIONS, MAX_REGIONS_LIMIT};

use std::sync::Arc;

use crate::api::Color;
use crate::backend::buffers::{QuadInstance, TextInstance};
use crate::backend::pipelines::{BlitCopyParams, BlitPipeline, BlurPassParams, BlurPipeline, DualFilterBlurParams, DualFilterPipeline, KawasePipeline, MaterialCompositeParams, MaterialPipeline, SdfPipeline, TextPipeline, TextUniforms, Uniforms};
use crate::backend::render_targets::RenderTargetManager;

/// Errors that can occur during compositor operations.
#[derive(Debug, thiserror::Error)]
pub enum CompositorError {
    /// The compositor has not been initialized.
    ///
    /// Call [`Compositor::initialize`] before attempting to render.
    #[error("Compositor not initialized - call initialize(device, queue, width, height, format) first")]
    NotInitialized,

    /// The compositor has zero physical size.
    ///
    /// This typically means [`Compositor::initialize`] was not called, or
    /// the window has been minimized to zero size.
    #[error("Compositor has zero size - call initialize() or check window is not minimized")]
    ZeroSize,

    /// The text pipeline is not available.
    ///
    /// Call [`Compositor::initialize`] to set up the text pipeline.
    #[error("Text pipeline not initialized - call initialize() first")]
    TextPipelineNotInitialized,

    /// Too many backdrop regions requested.
    ///
    /// Call [`Compositor::set_max_backdrop_regions`] to increase capacity,
    /// or reduce the number of regions in your render call.
    #[error("Too many backdrop regions: requested {requested}, capacity {capacity}. Call set_max_backdrop_regions() to increase capacity")]
    TooManyBackdropRegions {
        /// Number of regions requested
        requested: usize,
        /// Current pool capacity
        capacity: usize,
    },
}

/// Blur algorithm selection for backdrop effects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BlurAlgorithm {
    /// Classic Gaussian blur with separable passes.
    /// Highest quality, highest cost. Best for small radii (σ < 8).
    Gaussian,
    /// Kawase blur using iterative box filtering.
    /// ~7× faster than Gaussian with near-identical results.
    /// Best for most use cases.
    #[default]
    Kawase,
    /// Dual-filter blur (downsample then upsample chain).
    /// ~14× faster than Gaussian. Best for very large blur radii.
    DualFilter,
}

/// Material quality presets for performance scaling.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MaterialQuality {
    /// Fastest. Kawase 2 iterations, no linear space.
    /// Target: integrated GPU, mobile, battery-conscious.
    Performance,
    /// Good balance. Kawase 4 iterations.
    /// Target: most desktop hardware.
    #[default]
    Balanced,
    /// High quality. Kawase 6 iterations.
    /// Target: dedicated GPU, quality-focused apps.
    Quality,
    /// Maximum quality. Gaussian 2 passes.
    /// Target: professional/creative applications.
    Ultra,
}

/// Configuration for backdrop blur effects with Apple-style vibrancy.
///
/// This controls the multi-pass blur applied to content behind UI elements,
/// similar to CSS `backdrop-filter: blur()` but with additional material
/// properties for high-quality Apple-style visual effects.
#[derive(Debug, Clone, Copy)]
pub struct BackdropConfig {
    // === Blur Settings ===

    /// Blur strength. Interpretation depends on algorithm:
    /// - Gaussian: sigma value (0.0-50.0)
    /// - Kawase: iteration count derived from this (maps to visual equivalence)
    /// - DualFilter: number of levels derived from this
    ///
    /// Default: 20.0
    pub blur_radius: f32,

    /// Downsample factor for blur (0.5 = half size, 0.25 = quarter).
    /// Lower values improve performance but reduce quality.
    /// Range: 0.125-1.0. Default: 0.5
    pub downsample_factor: f32,

    /// Blur algorithm to use.
    /// Default: Kawase
    pub algorithm: BlurAlgorithm,

    // === Color Adjustments ===

    /// Vibrancy adjustment (selective saturation boost).
    /// Unlike simple saturation, vibrancy boosts muted colors more than
    /// already-saturated ones, preventing oversaturation.
    /// Range: 0.0-2.0. 1.0 = neutral. Default: 1.0 (no adjustment)
    pub vibrancy: f32,

    /// Brightness adjustment applied before blur.
    /// Range: -1.0 to 1.0. 0.0 = neutral. Default: 0.0
    pub brightness: f32,

    /// Tint color applied after blur (RGBA, premultiplied alpha).
    /// Default: [1.0, 1.0, 1.0, 0.78]
    pub tint: [f32; 4],

    // === Noise/Grain ===

    /// Noise grain intensity for anti-banding.
    /// Range: 0.0-0.15. Default: 0.0 (disabled)
    pub noise_intensity: f32,

    /// Use temporally stable noise (no flickering).
    /// Default: true
    pub noise_stable: bool,

    // === Layering ===

    /// Backdrop layer for stacking order.
    /// Layer 0: blur the scene directly (default)
    /// Layer 1+: blur the previous layer's composite result
    /// Use for modal-over-sidebar effects.
    /// Default: 0
    pub layer: u32,

    // === Advanced ===

    /// Process blur in linear color space.
    /// Prevents dark halos around bright objects.
    /// Default: true
    pub linear_space: bool,

    // === Accessibility ===

    /// Reduced transparency mode for accessibility.
    /// When enabled, uses a solid color instead of blur effects.
    /// Respects platform preferences (macOS "Reduce transparency").
    /// Default: false
    pub reduced_transparency: bool,

    /// Solid fallback color when reduced_transparency is enabled (RGBA).
    /// Default: [0.95, 0.95, 0.95, 1.0] (light gray)
    pub solid_fallback_color: [f32; 4],
}

impl Default for BackdropConfig {
    fn default() -> Self {
        Self {
            blur_radius: 20.0,
            downsample_factor: 0.5,
            algorithm: BlurAlgorithm::Kawase,
            vibrancy: 1.0,
            brightness: 0.0,
            tint: [1.0, 1.0, 1.0, 0.78],
            noise_intensity: 0.0,
            noise_stable: true,
            layer: 0,
            linear_space: true,
            reduced_transparency: false,
            solid_fallback_color: [0.95, 0.95, 0.95, 1.0],
        }
    }
}

impl BackdropConfig {
    /// Create configuration from a quality preset.
    ///
    /// Quality presets provide sensible defaults for different performance targets:
    /// - `Performance`: Fastest, for integrated GPUs and mobile
    /// - `Balanced`: Good balance for most desktop hardware (default)
    /// - `Quality`: High quality for dedicated GPUs
    /// - `Ultra`: Maximum quality using Gaussian blur
    pub fn with_quality(quality: MaterialQuality) -> Self {
        match quality {
            MaterialQuality::Performance => Self {
                algorithm: BlurAlgorithm::Kawase,
                blur_radius: 16.0,
                linear_space: false,
                noise_intensity: 0.0,
                ..Default::default()
            },
            MaterialQuality::Balanced => Self::default(),
            MaterialQuality::Quality => Self {
                blur_radius: 24.0,
                ..Default::default()
            },
            MaterialQuality::Ultra => Self {
                algorithm: BlurAlgorithm::Gaussian,
                blur_radius: 24.0,
                noise_intensity: 0.03,
                ..Default::default()
            },
        }
    }

    /// Apple-style light frosted glass material.
    ///
    /// A bright, translucent material with enhanced vibrancy, similar to
    /// macOS window backgrounds and iOS control backgrounds.
    pub fn frosted_glass() -> Self {
        Self {
            blur_radius: 20.0,
            vibrancy: 1.8,
            brightness: 0.05,
            tint: [1.0, 1.0, 1.0, 0.72],
            noise_intensity: 0.025,
            ..Default::default()
        }
    }

    /// Apple-style dark vibrant material.
    ///
    /// A dark, translucent material that lets background colors show through
    /// while maintaining contrast, similar to macOS dark mode sidebars.
    pub fn vibrant_dark() -> Self {
        Self {
            blur_radius: 20.0,
            vibrancy: 1.6,
            brightness: -0.15,
            tint: [0.15, 0.15, 0.15, 0.85],
            noise_intensity: 0.03,
            ..Default::default()
        }
    }

    /// Ultra-thin material (like macOS menu bar).
    ///
    /// A very subtle material with high transparency, used for
    /// overlays that should be nearly invisible.
    pub fn ultra_thin() -> Self {
        Self {
            blur_radius: 30.0,
            vibrancy: 1.3,
            brightness: 0.0,
            tint: [1.0, 1.0, 1.0, 0.4],
            noise_intensity: 0.02,
            ..Default::default()
        }
    }

    /// Thick material (like macOS sidebar).
    ///
    /// A more opaque material with strong blur, providing
    /// better contrast for content displayed on top.
    pub fn thick() -> Self {
        Self {
            blur_radius: 40.0,
            vibrancy: 1.5,
            brightness: -0.05,
            tint: [0.9, 0.9, 0.92, 0.9],
            noise_intensity: 0.035,
            ..Default::default()
        }
    }

    /// Create a layered material configuration.
    ///
    /// Use this for stacked blur effects where an inner element (like a modal)
    /// should blur the already-blurred outer element (like a sidebar).
    ///
    /// # Arguments
    /// * `base` - The base configuration to modify
    /// * `layer` - The layer index (0 = blur scene, 1+ = blur previous layer's composite)
    pub fn layered(base: Self, layer: u32) -> Self {
        Self { layer, ..base }
    }

    /// Enable reduced transparency mode for accessibility.
    ///
    /// When enabled, the backdrop uses a solid color instead of blur effects.
    /// This improves readability for users who have reduced motion/transparency
    /// preferences enabled in their system settings.
    ///
    /// # Arguments
    /// * `solid_color` - The solid color to use (RGBA). If None, uses the default light gray.
    pub fn with_reduced_transparency(mut self, solid_color: Option<[f32; 4]>) -> Self {
        self.reduced_transparency = true;
        if let Some(color) = solid_color {
            self.solid_fallback_color = color;
        }
        self
    }

    /// Returns whether this configuration should use solid color fallback.
    ///
    /// This is true when `reduced_transparency` is enabled.
    #[inline]
    pub fn uses_solid_fallback(&self) -> bool {
        self.reduced_transparency
    }
}

/// A region with backdrop blur effect applied.
///
/// Use this to apply backdrop blur to specific UI elements rather than
/// the entire screen. Each region has its own configuration, allowing
/// for different blur strengths, vibrancy, etc. per element.
#[derive(Debug, Clone, Copy)]
pub struct BackdropRegion {
    /// Bounding rectangle in logical pixels: (x, y, width, height).
    pub rect: [f32; 4],
    /// Corner radii in logical pixels: [top-left, top-right, bottom-right, bottom-left].
    /// Set to [0.0; 4] for sharp corners.
    pub corner_radii: [f32; 4],
    /// Configuration for this region's backdrop effect.
    pub config: BackdropConfig,
}

impl BackdropRegion {
    /// Creates a new backdrop region with sharp corners.
    pub fn new(x: f32, y: f32, width: f32, height: f32, config: BackdropConfig) -> Self {
        Self {
            rect: [x, y, width, height],
            corner_radii: [0.0; 4],
            config,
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
}

/// Configuration for overlay/game UI mode.
///
/// Use this when integrating Lumina with a game engine to render UI
/// as an overlay texture that can be composited over the game scene.
#[derive(Debug, Clone)]
pub struct OverlayConfig {
    /// Texture format to use (must match game's format).
    pub format: wgpu::TextureFormat,
    /// Whether to use premultiplied alpha.
    pub premultiplied_alpha: bool,
    /// Enable backdrop blur effects (requires background texture access).
    pub backdrop_enabled: bool,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            premultiplied_alpha: true,
            backdrop_enabled: false,
        }
    }
}

impl OverlayConfig {
    /// Creates a new overlay configuration with the specified texture format.
    pub fn with_format(format: wgpu::TextureFormat) -> Self {
        Self {
            format,
            ..Default::default()
        }
    }
}

/// The compositor orchestrates rendering passes.
///
/// It manages the multi-pass rendering pipeline:
/// 1. Scene pass: Render opaque content to scene target
/// 2. Downsample: Copy scene to blur target (at reduced resolution)
/// 3. Blur horizontal: Apply horizontal Gaussian blur
/// 4. Blur vertical: Apply vertical Gaussian blur
/// 5. Composite: Blend blurred background with foreground elements
/// 6. Text pass: Render text on top of everything
///
/// # HiDPI Support
///
/// All coordinates passed to render methods are expected to be in **logical pixels**.
/// The compositor automatically scales them to physical pixels based on the configured
/// scale factor. This means you can write UI code once and it works correctly on
/// both standard and HiDPI displays.
///
/// # Performance: Buffer Pooling
///
/// The compositor maintains reusable buffers for HiDPI instance scaling to avoid
/// per-frame Vec allocations. This significantly reduces allocation overhead at
/// high refresh rates (120Hz+).
pub struct Compositor {
    /// Render target manager for offscreen textures
    render_targets: Option<RenderTargetManager>,
    /// Gaussian blur pipeline
    blur_pipeline: Option<BlurPipeline>,
    /// Kawase blur pipeline (faster alternative)
    kawase_pipeline: Option<KawasePipeline>,
    /// DualFilter blur pipeline (ultra-fast for large radii)
    dual_filter_pipeline: Option<DualFilterPipeline>,
    /// Blit/composite pipeline
    blit_pipeline: Option<BlitPipeline>,
    /// Material composite pipeline (vibrancy, brightness, noise)
    material_pipeline: Option<MaterialPipeline>,
    /// Text rendering pipeline
    text_pipeline: Option<TextPipeline>,
    /// Backdrop blur effect configuration
    backdrop_config: BackdropConfig,
    /// Whether backdrop blur effects are enabled
    backdrop_enabled: bool,
    /// Cached surface format
    surface_format: Option<wgpu::TextureFormat>,
    /// Physical viewport size in pixels
    physical_size: (u32, u32),
    /// Display scale factor (1.0 = standard, 2.0 = Retina)
    scale_factor: f32,
    /// Reusable buffer for scaled quad instances (avoids per-frame allocations)
    scaled_quad_buffer: Vec<QuadInstance>,
    /// Reusable buffer for scaled text instances (avoids per-frame allocations)
    scaled_text_buffer: Vec<TextInstance>,
    /// Stored device reference (for game engine integration)
    stored_device: Option<Arc<wgpu::Device>>,
    /// Stored queue reference (for game engine integration)
    stored_queue: Option<Arc<wgpu::Queue>>,
    /// SDF pipeline (for render_to_view)
    sdf_pipeline: Option<SdfPipeline>,
    /// Instance buffer (for render_to_view)
    instance_buffer: Option<wgpu::Buffer>,
    /// Per-region blur target pool for artifact-free multi-region rendering
    region_blur_pool: Option<RegionBlurPool>,
}

/// Initial instance buffer capacity for render_to_view
const INITIAL_INSTANCE_CAPACITY: usize = 1024;

impl Compositor {
    /// Creates a new compositor.
    pub fn new() -> Self {
        Self {
            render_targets: None,
            blur_pipeline: None,
            kawase_pipeline: None,
            dual_filter_pipeline: None,
            blit_pipeline: None,
            material_pipeline: None,
            text_pipeline: None,
            backdrop_config: BackdropConfig::default(),
            backdrop_enabled: true,
            surface_format: None,
            physical_size: (0, 0),
            scale_factor: 1.0,
            scaled_quad_buffer: Vec::new(),
            scaled_text_buffer: Vec::new(),
            stored_device: None,
            stored_queue: None,
            sdf_pipeline: None,
            instance_buffer: None,
            region_blur_pool: None,
        }
    }

    /// Creates a compositor from an existing wgpu device and queue.
    ///
    /// Use this when integrating with a game engine that owns the GPU context.
    /// The compositor will use the provided device for all GPU operations,
    /// enabling zero-overhead integration.
    ///
    /// This constructor initializes all pipelines immediately, so the compositor
    /// is ready to render without calling [`initialize`](Self::initialize).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Get device/queue from your game engine
    /// let device: Arc<wgpu::Device> = game_engine.device();
    /// let queue: Arc<wgpu::Queue> = game_engine.queue();
    ///
    /// let compositor = Compositor::from_device(
    ///     device,
    ///     queue,
    ///     1920,
    ///     1080,
    ///     wgpu::TextureFormat::Rgba8UnormSrgb,
    /// );
    /// ```
    pub fn from_device(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Self {
        // Initialize SDF pipeline
        let sdf_pipeline = SdfPipeline::new(&device, &queue, format);

        // Initialize instance buffer
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lumina Overlay Instance Buffer"),
            size: (INITIAL_INSTANCE_CAPACITY * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Initialize other pipelines
        let blur_pipeline = BlurPipeline::new(&device, format);
        let kawase_pipeline = KawasePipeline::new(&device, format);
        let dual_filter_pipeline = DualFilterPipeline::new(&device, format);
        let blit_pipeline = BlitPipeline::new(&device, format);
        let material_pipeline = MaterialPipeline::new(&device, format);
        let text_pipeline = TextPipeline::new(&device, &queue, format);
        let backdrop_config = BackdropConfig::default();

        let render_targets = RenderTargetManager::new(
            &device,
            width,
            height,
            format,
            backdrop_config.downsample_factor,
        );

        Self {
            render_targets: Some(render_targets),
            blur_pipeline: Some(blur_pipeline),
            kawase_pipeline: Some(kawase_pipeline),
            dual_filter_pipeline: Some(dual_filter_pipeline),
            blit_pipeline: Some(blit_pipeline),
            material_pipeline: Some(material_pipeline),
            text_pipeline: Some(text_pipeline),
            backdrop_config,
            backdrop_enabled: false, // Overlay mode typically doesn't use backdrop
            surface_format: Some(format),
            physical_size: (width, height),
            scale_factor: 1.0,
            scaled_quad_buffer: Vec::new(),
            scaled_text_buffer: Vec::new(),
            stored_device: Some(device),
            stored_queue: Some(queue),
            sdf_pipeline: Some(sdf_pipeline),
            instance_buffer: Some(instance_buffer),
            region_blur_pool: None,
        }
    }

    /// Returns the stored device, if the compositor was created with [`from_device`](Self::from_device).
    ///
    /// Use this to access the GPU device for creating shared resources.
    pub fn device(&self) -> Option<&Arc<wgpu::Device>> {
        self.stored_device.as_ref()
    }

    /// Returns the stored queue, if the compositor was created with [`from_device`](Self::from_device).
    ///
    /// Use this to access the GPU queue for shared command submission.
    pub fn queue(&self) -> Option<&Arc<wgpu::Queue>> {
        self.stored_queue.as_ref()
    }

    /// Returns whether the SDF pipeline is initialized and ready.
    pub fn sdf_pipeline_ready(&self) -> bool {
        self.sdf_pipeline.is_some()
    }

    // =========================================================================
    // HiDPI / Display Configuration
    // =========================================================================

    /// Sets the display scale factor for HiDPI rendering.
    ///
    /// On HiDPI/Retina displays, this is typically 2.0. Get this value from
    /// `window.scale_factor()`.
    ///
    /// Once set, all render methods will automatically scale logical coordinates
    /// to physical pixels. This allows you to work entirely in logical coordinates
    /// (e.g., `padding = 24.0`) without manual scaling.
    ///
    /// # Example
    /// ```ignore
    /// let scale = window.scale_factor() as f32;
    /// compositor.set_scale_factor(scale);
    /// ```
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.scale_factor = scale.max(0.001); // Prevent division by zero
    }

    /// Returns the current display scale factor.
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Returns the logical viewport size.
    ///
    /// This is the physical size divided by the scale factor. Use this for
    /// all layout calculations to ensure your UI scales correctly on HiDPI
    /// displays.
    ///
    /// # Example
    /// ```ignore
    /// let (w, h) = compositor.logical_size();
    /// let padding = 24.0;
    /// let content_width = w - padding * 2.0;
    /// ```
    pub fn logical_size(&self) -> (f32, f32) {
        (
            self.physical_size.0 as f32 / self.scale_factor,
            self.physical_size.1 as f32 / self.scale_factor,
        )
    }

    /// Returns the physical viewport size in pixels.
    pub fn physical_size(&self) -> (u32, u32) {
        self.physical_size
    }

    /// Converts physical coordinates to logical coordinates.
    ///
    /// Use this for mouse/touch events, which are typically reported in
    /// physical pixels.
    ///
    /// # Example
    /// ```ignore
    /// // In mouse event handler:
    /// let (lx, ly) = compositor.to_logical(physical_x, physical_y);
    /// // Now use lx, ly for hit testing against logical UI coordinates
    /// ```
    #[inline]
    pub fn to_logical(&self, physical_x: f32, physical_y: f32) -> (f32, f32) {
        (
            physical_x / self.scale_factor,
            physical_y / self.scale_factor,
        )
    }

    // =========================================================================
    // Initialization & Configuration
    // =========================================================================

    /// Initializes GPU resources for the compositor.
    ///
    /// This must be called before rendering with backdrop blur effects. The `width` and
    /// `height` parameters should be the **physical** pixel dimensions of the
    /// render target (i.e., from `window.inner_size()`).
    pub fn initialize(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        surface_format: wgpu::TextureFormat,
    ) {
        self.surface_format = Some(surface_format);
        self.physical_size = (width, height);

        self.render_targets = Some(RenderTargetManager::new(
            device,
            width,
            height,
            surface_format,
            self.backdrop_config.downsample_factor,
        ));

        self.blur_pipeline = Some(BlurPipeline::new(device, surface_format));
        self.kawase_pipeline = Some(KawasePipeline::new(device, surface_format));
        self.dual_filter_pipeline = Some(DualFilterPipeline::new(device, surface_format));
        self.blit_pipeline = Some(BlitPipeline::new(device, surface_format));
        self.material_pipeline = Some(MaterialPipeline::new(device, surface_format));
        self.text_pipeline = Some(TextPipeline::new(device, queue, surface_format));
    }

    /// Returns a reference to the text pipeline.
    pub fn text_pipeline(&self) -> Option<&TextPipeline> {
        self.text_pipeline.as_ref()
    }

    /// Returns whether the compositor has been initialized.
    pub fn is_initialized(&self) -> bool {
        self.render_targets.is_some()
    }

    /// Handles window resize by recreating render targets.
    ///
    /// The `width` and `height` should be **physical** pixel dimensions.
    /// This also clears all bind group caches since render targets change.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.physical_size = (width, height);
        if let Some(ref mut targets) = self.render_targets {
            targets.resize(device, width, height);
            // Resize region blur pool to match new blur target dimensions
            if let Some(ref mut pool) = self.region_blur_pool {
                let (blur_w, blur_h) = targets.blur_size();
                pool.resize(device, blur_w, blur_h);
            }
        }
        // Clear bind group caches since texture views have changed
        self.clear_bind_group_caches();
    }

    /// Enables or disables backdrop blur effects.
    pub fn set_backdrop_enabled(&mut self, enabled: bool) {
        self.backdrop_enabled = enabled;
    }

    /// Returns whether backdrop blur effects are enabled.
    pub fn backdrop_enabled(&self) -> bool {
        self.backdrop_enabled
    }

    /// Sets the backdrop blur effect configuration.
    pub fn set_backdrop_config(&mut self, config: BackdropConfig) {
        self.backdrop_config = config;
    }

    /// Returns the current backdrop configuration.
    pub fn backdrop_config(&self) -> &BackdropConfig {
        &self.backdrop_config
    }

    /// Sets the maximum number of simultaneous backdrop regions.
    ///
    /// Call this before `render_with_backdrop_regions()` to pre-allocate
    /// the per-region blur texture pool. If not called, the pool is lazily
    /// initialized with `DEFAULT_MAX_REGIONS` (8) capacity.
    ///
    /// # Arguments
    /// * `device` - The WGPU device
    /// * `max_regions` - Maximum number of simultaneous regions (1-16)
    ///
    /// # Panics
    /// Panics if `max_regions` exceeds `MAX_REGIONS_LIMIT` (16) or if
    /// the compositor hasn't been initialized.
    pub fn set_max_backdrop_regions(&mut self, device: &wgpu::Device, max_regions: usize) {
        let targets = self.render_targets.as_ref()
            .expect("Compositor must be initialized before setting max backdrop regions");
        let format = self.surface_format
            .expect("Surface format must be set");
        let (blur_w, blur_h) = targets.blur_size();

        self.region_blur_pool = Some(RegionBlurPool::new(
            device,
            max_regions,
            blur_w,
            blur_h,
            format,
        ));
    }

    /// Returns the maximum number of backdrop regions, or None if not initialized.
    pub fn max_backdrop_regions(&self) -> Option<usize> {
        self.region_blur_pool.as_ref().map(|p| p.capacity())
    }

    /// Returns a reference to the render target manager.
    pub fn render_targets(&self) -> Option<&RenderTargetManager> {
        self.render_targets.as_ref()
    }

    // =========================================================================
    // Game Engine Integration (Render-to-Texture)
    // =========================================================================

    /// Renders quads to an external texture view.
    ///
    /// This method is designed for game engine integration where you want to
    /// render UI to a texture that can be composited over your game scene.
    ///
    /// The compositor must have been created with [`from_device`](Self::from_device)
    /// to use this method.
    ///
    /// # Arguments
    ///
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `target` - The texture view to render to (must have `RENDER_ATTACHMENT` usage)
    /// * `quads` - Quad instances to render (in logical pixels)
    /// * `clear_color` - Color to clear the target with, or `None` to preserve existing content
    /// * `time` - Current time for animated effects
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if the compositor was not created
    /// with [`from_device`](Self::from_device).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create a render target texture
    /// let ui_texture = device.create_texture(&wgpu::TextureDescriptor {
    ///     label: Some("lumina_ui"),
    ///     size: wgpu::Extent3d { width: 1920, height: 1080, depth_or_array_layers: 1 },
    ///     format: wgpu::TextureFormat::Rgba8UnormSrgb,
    ///     usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    ///     // ...
    /// });
    ///
    /// // Render UI to this texture
    /// compositor.render_to_view(
    ///     &mut encoder,
    ///     &ui_texture.create_view(&Default::default()),
    ///     &quads,
    ///     Some(Color::TRANSPARENT),
    ///     time,
    /// )?;
    /// ```
    pub fn render_to_view(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        quads: &[QuadInstance],
        clear_color: Option<Color>,
        time: f32,
    ) -> Result<(), CompositorError> {
        let sdf_pipeline = self.sdf_pipeline.as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let instance_buffer = self.instance_buffer.as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let queue = self.stored_queue.as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        let (width, height) = self.physical_size;
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload instance data
        let count = quads.len();
        if count > 0 {
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer.extend(quads.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_quad_buffer));
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(quads));
            }
        }

        // Create render pass with optional clear
        let load_op = match clear_color {
            Some(color) => wgpu::LoadOp::Clear(wgpu::Color {
                r: color.r as f64,
                g: color.g as f64,
                b: color.b as f64,
                a: color.a as f64,
            }),
            None => wgpu::LoadOp::Load,
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Overlay Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        if count > 0 {
            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
            render_pass.draw(0..6, 0..count as u32);
        }

        Ok(())
    }

    /// Renders clipped quad groups with scissor rect support.
    ///
    /// Each [`ClippedQuadGroup`](crate::ClippedQuadGroup) is rendered with its own scissor rect,
    /// enabling overflow clipping for views with `Overflow::Hidden`.
    ///
    /// # Arguments
    ///
    /// * `encoder` - Command encoder for GPU commands
    /// * `target` - Target texture view to render to
    /// * `groups` - Clipped quad groups from [`ViewTree::generate_clipped_quads`](crate::ViewTree::generate_clipped_quads)
    /// * `clear_color` - Optional color to clear the target with
    /// * `time` - Animation time for shader effects
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if the compositor was not created
    /// with [`from_device`](Self::from_device).
    pub fn render_clipped_quads(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        groups: &[crate::layout::ClippedQuadGroup],
        clear_color: Option<Color>,
        time: f32,
    ) -> Result<(), CompositorError> {
        let sdf_pipeline = self.sdf_pipeline.as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let instance_buffer = self.instance_buffer.as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let queue = self.stored_queue.as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        let (width, height) = self.physical_size;
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Create render pass with optional clear
        let load_op = match clear_color {
            Some(color) => wgpu::LoadOp::Clear(wgpu::Color {
                r: color.r as f64,
                g: color.g as f64,
                b: color.b as f64,
                a: color.a as f64,
            }),
            None => wgpu::LoadOp::Load,
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Clipped Overlay Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        // Render each group with its scissor rect
        for group in groups {
            let quads = &group.quads;
            let count = quads.len();

            if count == 0 {
                continue;
            }

            // Upload instance data
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer.extend(quads.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_quad_buffer));
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(quads));
            }

            // Set scissor rect if clipping is enabled
            if let Some([x, y, w, h]) = group.clip_rect {
                // Convert from logical to physical pixels
                let px = (x * scale) as u32;
                let py = (y * scale) as u32;
                let pw = (w * scale).ceil() as u32;
                let ph = (h * scale).ceil() as u32;

                // Clamp to viewport bounds
                let pw = pw.min(width.saturating_sub(px));
                let ph = ph.min(height.saturating_sub(py));

                render_pass.set_scissor_rect(px, py, pw, ph);
            } else {
                // Reset to full viewport
                render_pass.set_scissor_rect(0, 0, width, height);
            }

            // Draw this group
            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
            render_pass.draw(0..6, 0..count as u32);
        }

        Ok(())
    }

    /// Renders quads immediately without managing the command encoder.
    ///
    /// Creates an encoder internally and submits immediately. For batched
    /// submission with other GPU work, use [`render_to_view`](Self::render_to_view)
    /// instead.
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if the compositor was not created
    /// with [`from_device`](Self::from_device).
    pub fn render_to_view_immediate(
        &mut self,
        target: &wgpu::TextureView,
        quads: &[QuadInstance],
        clear_color: Option<Color>,
        time: f32,
    ) -> Result<(), CompositorError> {
        // Clone Arcs to avoid borrow conflict
        let device = self.stored_device.clone()
            .ok_or(CompositorError::NotInitialized)?;
        let queue = self.stored_queue.clone()
            .ok_or(CompositorError::NotInitialized)?;

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Lumina Overlay Encoder"),
        });

        self.render_to_view(&mut encoder, target, quads, clear_color, time)?;

        queue.submit(std::iter::once(encoder.finish()));
        Ok(())
    }

    /// Renders a frame with backdrop blur effects.
    ///
    /// This implements the full multi-pass pipeline:
    /// 1. Render background content to scene target
    /// 2. Downsample and blur
    /// 3. Composite blurred background with foreground elements
    /// 4. Render foreground content
    ///
    /// All instance coordinates should be in **logical pixels**. The compositor
    /// automatically scales them to physical pixels based on the configured
    /// scale factor.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `device` - WGPU device
    /// * `queue` - WGPU queue
    /// * `output_view` - The final render target (usually the surface texture)
    /// * `sdf_pipeline` - The SDF pipeline for rendering shapes
    /// * `instance_buffer` - Buffer containing quad instances
    /// * `background_instances` - Instances to render as background (will be blurred), in logical pixels
    /// * `foreground_instances` - Instances to render on top (won't be blurred), in logical pixels
    /// * `clear_color` - Background clear color
    /// * `time` - Current time for animated effects
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if [`initialize`](Self::initialize)
    /// has not been called.
    #[allow(clippy::too_many_arguments)]
    pub fn render_with_backdrop(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        sdf_pipeline: &SdfPipeline,
        instance_buffer: &wgpu::Buffer,
        background_instances: &[QuadInstance],
        foreground_instances: &[QuadInstance],
        clear_color: wgpu::Color,
        time: f32,
    ) -> Result<(), CompositorError> {
        // Accessibility: reduced transparency mode uses solid color instead of blur
        if self.backdrop_config.reduced_transparency {
            return self.render_with_solid_backdrop(
                encoder,
                queue,
                output_view,
                sdf_pipeline,
                instance_buffer,
                background_instances,
                foreground_instances,
                self.backdrop_config.solid_fallback_color,
                time,
            );
        }

        let targets = self.render_targets.as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let blit_pipeline = self.blit_pipeline.as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        let (width, height) = targets.size();
        let (blur_width, blur_height) = targets.blur_size();
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms (always use physical size)
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload background instance data using reusable buffer
        let bg_count = background_instances.len();
        if bg_count > 0 {
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer.extend(background_instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_quad_buffer));
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(background_instances));
            }
        }

        // Store view refs for use after borrow ends
        let scene_view = &targets.scene.view;
        let blur_a_view = &targets.blur_a.view;
        let blur_b_view = &targets.blur_b.view;

        // Pass 1: Render background to scene target
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Scene Pass (Background)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: scene_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            if bg_count > 0 {
                render_pass.set_pipeline(sdf_pipeline.pipeline());
                render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
                render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
                render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
                render_pass.draw(0..6, 0..bg_count as u32);
            }
        }

        // Pass 2: Downsample scene to blur_a
        blit_pipeline.encode_copy(
            encoder,
            queue,
            device,
            &BlitCopyParams {
                source: scene_view,
                target: blur_a_view,
                tint: [1.0, 1.0, 1.0, 1.0],
                clear: true,
                scissor_rect: None,
                source_rect: None,
                corner_radii: [0.0; 4],
            },
        );

        // Pass 3 & 4: Blur passes - algorithm selection
        let blur_result_in_a = match self.backdrop_config.algorithm {
            BlurAlgorithm::Gaussian => {
                // Classic Gaussian blur: horizontal + vertical passes
                let blur_pipeline = self.blur_pipeline.as_ref()
                    .ok_or(CompositorError::NotInitialized)?;

                // Use blur_radius as sigma for Gaussian
                let sigma = self.backdrop_config.blur_radius;

                // Horizontal blur (blur_a -> blur_b)
                blur_pipeline.encode_horizontal_pass(
                    encoder,
                    queue,
                    device,
                    &BlurPassParams {
                        source: blur_a_view,
                        target: blur_b_view,
                        width: blur_width,
                        height: blur_height,
                        sigma,
                    },
                );

                // Vertical blur (blur_b -> blur_a)
                blur_pipeline.encode_vertical_pass(
                    encoder,
                    queue,
                    device,
                    &BlurPassParams {
                        source: blur_b_view,
                        target: blur_a_view,
                        width: blur_width,
                        height: blur_height,
                        sigma,
                    },
                );

                true // Result is in blur_a
            }
            BlurAlgorithm::Kawase => {
                // Kawase blur: iterative box filtering (~7× faster)
                let kawase_pipeline = self.kawase_pipeline.as_ref()
                    .ok_or(CompositorError::NotInitialized)?;

                // Convert blur_radius to iteration count for visual equivalence
                let iterations = KawasePipeline::radius_to_iterations(self.backdrop_config.blur_radius);

                kawase_pipeline.encode_blur(
                    encoder,
                    queue,
                    device,
                    blur_a_view,
                    blur_b_view,
                    blur_width,
                    blur_height,
                    iterations,
                    self.backdrop_config.linear_space,
                )
            }
            BlurAlgorithm::DualFilter => {
                // DualFilter blur: pyramid downsample/upsample (~14× faster than Gaussian)
                let dual_filter_pipeline = self.dual_filter_pipeline.as_mut()
                    .ok_or(CompositorError::NotInitialized)?;

                // Convert blur_radius to mip level count for visual equivalence
                let levels = DualFilterPipeline::radius_to_levels(self.backdrop_config.blur_radius);

                dual_filter_pipeline.encode_blur(
                    encoder,
                    queue,
                    device,
                    &DualFilterBlurParams {
                        source: blur_a_view,
                        target: blur_b_view,
                        width: blur_width,
                        height: blur_height,
                        levels,
                        linear_space: self.backdrop_config.linear_space,
                    },
                );
                // DualFilter writes to target (blur_b), so result is NOT in blur_a
                false
            }
        };

        // Select the texture containing the blur result
        let blur_result_view = if blur_result_in_a { blur_a_view } else { blur_b_view };

        // Pass 5: Composite blurred result to output with material effects
        // Use material pipeline if vibrancy/brightness/noise are active, otherwise use simple blit
        let has_material_effects =
            (self.backdrop_config.vibrancy - 1.0).abs() > 0.001 ||
            self.backdrop_config.brightness.abs() > 0.001 ||
            self.backdrop_config.noise_intensity > 0.001;

        if has_material_effects {
            let material_pipeline = self.material_pipeline.as_ref()
                .ok_or(CompositorError::NotInitialized)?;

            material_pipeline.encode_composite(
                encoder,
                queue,
                device,
                &MaterialCompositeParams {
                    source: blur_result_view,
                    target: output_view,
                    tint: self.backdrop_config.tint,
                    clear: true,
                    vibrancy: self.backdrop_config.vibrancy,
                    brightness: self.backdrop_config.brightness,
                    noise_intensity: self.backdrop_config.noise_intensity,
                    linear_space: self.backdrop_config.linear_space,
                    stable_noise: self.backdrop_config.noise_stable,
                    time,
                    scissor_rect: None,
                    corner_radii: [0.0; 4],
                },
            );
        } else {
            // Simple copy with tint (no material effects)
            blit_pipeline.encode_copy(
                encoder,
                queue,
                device,
                &BlitCopyParams {
                    source: blur_result_view,
                    target: output_view,
                    tint: self.backdrop_config.tint,
                    clear: true,
                    scissor_rect: None,
                    source_rect: None,
                    corner_radii: [0.0; 4],
                },
            );
        }

        // Pass 6: Render foreground on top
        let fg_count = foreground_instances.len();
        if fg_count > 0 {
            // Scale and upload foreground instance data using reusable buffer
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer.extend(foreground_instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_quad_buffer));
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(foreground_instances));
            }

            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Scene Pass (Foreground)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: output_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load, // Don't clear, blend on top
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
            render_pass.draw(0..6, 0..fg_count as u32);
        }

        Ok(())
    }

    /// Renders with a solid color backdrop (reduced transparency fallback).
    ///
    /// This is used when `reduced_transparency` mode is enabled for accessibility.
    /// Instead of blur effects, renders the background content behind a solid
    /// color overlay.
    #[allow(clippy::too_many_arguments)]
    fn render_with_solid_backdrop(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        sdf_pipeline: &SdfPipeline,
        instance_buffer: &wgpu::Buffer,
        background_instances: &[QuadInstance],
        foreground_instances: &[QuadInstance],
        solid_color: [f32; 4],
        time: f32,
    ) -> Result<(), CompositorError> {
        let (width, height) = self.physical_size;
        if width == 0 || height == 0 {
            return Err(CompositorError::ZeroSize);
        }

        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Convert solid color to wgpu::Color
        let solid_wgpu_color = wgpu::Color {
            r: solid_color[0] as f64,
            g: solid_color[1] as f64,
            b: solid_color[2] as f64,
            a: solid_color[3] as f64,
        };

        // Pass 1: Clear to solid color (this replaces the blur effect)
        {
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Solid Backdrop Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: output_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(solid_wgpu_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
        }

        // Optionally render background instances with reduced alpha
        // This gives a subtle hint of the content behind without transparency effects
        let bg_count = background_instances.len();
        if bg_count > 0 {
            // Scale instances
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer.extend(background_instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_quad_buffer));
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(background_instances));
            }

            // Render background with very low opacity as a subtle hint
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Background Hint Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: output_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
            // Note: We render the background but it's already behind the solid color
            // In a full implementation, we might apply a very low alpha multiply
            render_pass.draw(0..6, 0..bg_count as u32);
        }

        // Pass 2: Render foreground on top
        let fg_count = foreground_instances.len();
        if fg_count > 0 {
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer.extend(foreground_instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_quad_buffer));
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(foreground_instances));
            }

            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Foreground Pass (Solid Backdrop)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: output_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
            render_pass.draw(0..6, 0..fg_count as u32);
        }

        Ok(())
    }

    /// Renders with per-element backdrop blur regions.
    ///
    /// This is the advanced rendering method that supports multiple backdrop regions,
    /// each with their own configuration. Use this for sidebars, cards, modals, etc.
    /// that each need their own backdrop blur effect.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `device` - WGPU device
    /// * `queue` - WGPU queue
    /// * `output_view` - The final render target
    /// * `sdf_pipeline` - The SDF pipeline for rendering shapes
    /// * `instance_buffer` - Buffer containing quad instances
    /// * `background_instances` - Instances to render as background (will be blurred)
    /// * `regions` - Per-element backdrop regions with their configurations
    /// * `foreground_instances` - Instances to render on top (won't be blurred)
    /// * `clear_color` - Background clear color
    /// * `time` - Current time for animated effects
    #[allow(clippy::too_many_arguments)]
    pub fn render_with_backdrop_regions(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        sdf_pipeline: &SdfPipeline,
        instance_buffer: &wgpu::Buffer,
        background_instances: &[QuadInstance],
        regions: &[BackdropRegion],
        foreground_instances: &[QuadInstance],
        clear_color: wgpu::Color,
        time: f32,
    ) -> Result<(), CompositorError> {
        if regions.is_empty() {
            // No regions, just render normally
            return self.render_with_backdrop(
                encoder,
                device,
                queue,
                output_view,
                sdf_pipeline,
                instance_buffer,
                background_instances,
                foreground_instances,
                clear_color,
                time,
            );
        }

        let targets = self.render_targets.as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let blit_pipeline = self.blit_pipeline.as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        let (width, height) = targets.size();
        let (blur_width, blur_height) = targets.blur_size();
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload background instance data
        let bg_count = background_instances.len();
        if bg_count > 0 {
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer.extend(background_instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_quad_buffer));
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(background_instances));
            }
        }

        let scene_view = &targets.scene.view;

        // Pass 1: Render background to scene target
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Scene Pass (Background)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: scene_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            if bg_count > 0 {
                render_pass.set_pipeline(sdf_pipeline.pipeline());
                render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
                render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
                render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
                render_pass.draw(0..6, 0..bg_count as u32);
            }
        }

        // Lazy-initialize region blur pool if needed
        let format = self.surface_format.ok_or(CompositorError::NotInitialized)?;
        if self.region_blur_pool.is_none() {
            self.region_blur_pool = Some(RegionBlurPool::new(
                device,
                DEFAULT_MAX_REGIONS,
                blur_width,
                blur_height,
                format,
            ));
        }

        // Get pool reference (we know it exists now)
        let pool = self.region_blur_pool.as_ref().unwrap();

        // Validate we have capacity
        if !pool.has_capacity_for(regions.len()) {
            return Err(CompositorError::TooManyBackdropRegions {
                requested: regions.len(),
                capacity: pool.capacity(),
            });
        }

        // Calculate viewport size in logical pixels for ExpandedRect calculations
        let logical_width = width as f32 / scale;
        let logical_height = height as f32 / scale;

        // Clear the output with the background color first
        {
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Clear Output"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: output_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
        }

        // Phase 1: Blit each region's expanded area to its dedicated blur target
        let mut expanded_rects = Vec::with_capacity(regions.len());
        for (i, region) in regions.iter().enumerate() {
            let config = &region.config;

            // Calculate expanded rect with padding for clean blur edges
            // Note: All values are in logical pixels - the blur_radius stays in logical
            // space to match the rect and viewport dimensions
            let expanded = ExpandedRect::new(
                region.rect,
                config.blur_radius,
                (logical_width, logical_height),
            );
            expanded_rects.push(expanded);

            // Source UV rect: sample just this region from the scene texture
            // Note: expanded is in logical pixels, so we divide by logical dimensions
            let source_uv = expanded.source_uv_rect((logical_width, logical_height));

            // Blit scene[expanded_rect] → pool.blur_a[i]
            // Use encode_copy_isolated to avoid uniform buffer race condition
            blit_pipeline.encode_copy_isolated(
                encoder,
                queue,
                device,
                &BlitCopyParams {
                    source: scene_view,
                    target: pool.blur_a_view(i),
                    tint: [1.0, 1.0, 1.0, 1.0],
                    clear: true,
                    scissor_rect: None,
                    source_rect: Some(source_uv),
                    corner_radii: [0.0; 4],
                },
            );
        }

        // Phase 2: Blur each region's target
        // Store which buffer contains the result for each region
        let mut blur_results_in_a = Vec::with_capacity(regions.len());
        for (i, region) in regions.iter().enumerate() {
            let config = &region.config;
            let blur_a = pool.blur_a_view(i);
            let blur_b = pool.blur_b_view(i);

            let result_in_a = match config.algorithm {
                BlurAlgorithm::Gaussian => {
                    let blur_pipeline = self.blur_pipeline.as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let sigma = config.blur_radius;

                    blur_pipeline.encode_horizontal_pass(
                        encoder, queue, device,
                        &BlurPassParams {
                            source: blur_a,
                            target: blur_b,
                            width: blur_width,
                            height: blur_height,
                            sigma,
                        },
                    );
                    blur_pipeline.encode_vertical_pass(
                        encoder, queue, device,
                        &BlurPassParams {
                            source: blur_b,
                            target: blur_a,
                            width: blur_width,
                            height: blur_height,
                            sigma,
                        },
                    );
                    true
                }
                BlurAlgorithm::Kawase | BlurAlgorithm::DualFilter => {
                    let kawase_pipeline = self.kawase_pipeline.as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let iterations = KawasePipeline::radius_to_iterations(config.blur_radius);

                    // Use encode_blur_isolated to avoid uniform buffer race condition
                    // when multiple regions are blurred in the same command encoder
                    kawase_pipeline.encode_blur_isolated(
                        encoder, device,
                        blur_a, blur_b,
                        blur_width, blur_height,
                        iterations, config.linear_space,
                    )
                }
            };
            blur_results_in_a.push(result_in_a);
        }

        // Phase 3: Composite each region to the output
        for (i, region) in regions.iter().enumerate() {
            let config = &region.config;
            let expanded = &expanded_rects[i];
            let blur_result_view = if blur_results_in_a[i] {
                pool.blur_a_view(i)
            } else {
                pool.blur_b_view(i)
            };

            let (rx, ry, rw, rh) = region.bounds();

            // Scale original rect to physical pixels for scissor
            let physical_rect_f = [
                rx * scale,
                ry * scale,
                rw * scale,
                rh * scale,
            ];
            let physical_rect = [
                physical_rect_f[0] as u32,
                physical_rect_f[1] as u32,
                physical_rect_f[2].ceil() as u32,
                physical_rect_f[3].ceil() as u32,
            ];

            // Calculate adjusted source_rect that compensates for scissor position
            // This ensures the scissor region maps correctly to the composite UV rect
            let adjusted_source_rect = expanded.adjusted_source_rect_for_scissor(
                physical_rect_f,
                (width as f32, height as f32),
            );

            // Scale corner radii to physical pixels
            let physical_corner_radii = [
                region.corner_radii[0] * scale,
                region.corner_radii[1] * scale,
                region.corner_radii[2] * scale,
                region.corner_radii[3] * scale,
            ];

            // Composite to output with scissor rect
            let has_material_effects =
                (config.vibrancy - 1.0).abs() > 0.001 ||
                config.brightness.abs() > 0.001 ||
                config.noise_intensity > 0.001;

            if has_material_effects {
                let material_pipeline = self.material_pipeline.as_ref()
                    .ok_or(CompositorError::NotInitialized)?;

                material_pipeline.encode_composite_with_source_rect(
                    encoder, queue, device,
                    &MaterialCompositeParams {
                        source: blur_result_view,
                        target: output_view,
                        tint: config.tint,
                        clear: false,
                        vibrancy: config.vibrancy,
                        brightness: config.brightness,
                        noise_intensity: config.noise_intensity,
                        linear_space: config.linear_space,
                        stable_noise: config.noise_stable,
                        time,
                        scissor_rect: Some(physical_rect),
                        corner_radii: physical_corner_radii,
                    },
                    adjusted_source_rect,
                );
            } else {
                // Simple blit with scissor rect and adjusted source_rect UV mapping
                // Use encode_copy_isolated to avoid uniform buffer race condition
                // when multiple regions are composited in the same command encoder
                blit_pipeline.encode_copy_isolated(
                    encoder,
                    queue,
                    device,
                    &BlitCopyParams {
                        source: blur_result_view,
                        target: output_view,
                        tint: config.tint,
                        clear: false,
                        scissor_rect: Some(physical_rect),
                        source_rect: Some(adjusted_source_rect),
                        corner_radii: physical_corner_radii,
                    },
                );
            }
        }

        // Pass N: Render foreground on top
        let fg_count = foreground_instances.len();
        if fg_count > 0 {
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer.extend(foreground_instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_quad_buffer));
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(foreground_instances));
            }

            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Scene Pass (Foreground)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: output_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
            render_pass.draw(0..6, 0..fg_count as u32);
        }

        Ok(())
    }

    /// Renders shapes to the output, clearing the framebuffer first.
    ///
    /// This is the primary render method for most use cases. It clears the
    /// framebuffer to `clear_color` and renders all instances on top.
    ///
    /// All instance coordinates should be in **logical pixels**. The compositor
    /// automatically scales them to physical pixels based on the configured
    /// scale factor.
    ///
    /// For rendering overlays on top of existing content (without clearing),
    /// use [`render_overlay`](Self::render_overlay) instead.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `queue` - WGPU queue
    /// * `output_view` - The render target (usually the surface texture)
    /// * `sdf_pipeline` - The SDF pipeline for rendering shapes
    /// * `instance_buffer` - Buffer containing quad instances
    /// * `instances` - Quad instances in logical pixels
    /// * `clear_color` - Background clear color
    /// * `time` - Current time for animated effects
    /// * `texture_bind_group` - Optional custom texture bind group from [`TextureManager`]
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::ZeroSize`] if the compositor has not been
    /// initialized or has zero dimensions.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        sdf_pipeline: &SdfPipeline,
        instance_buffer: &wgpu::Buffer,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
        time: f32,
        texture_bind_group: Option<&wgpu::BindGroup>,
    ) -> Result<(), CompositorError> {
        if self.physical_size == (0, 0) {
            return Err(CompositorError::ZeroSize);
        }

        let (width, height) = self.physical_size;
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms (always use physical size)
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload instance data using reusable buffer
        let count = instances.len();
        if count > 0 {
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer.extend(instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_quad_buffer));
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(instances));
            }
        }

        // Primary render pass - clears framebuffer
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Primary Render Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear_color),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        if count > 0 {
            let tex_bind_group = texture_bind_group
                .unwrap_or_else(|| sdf_pipeline.dummy_texture_bind_group());
            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, tex_bind_group, &[]);
            render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
            render_pass.draw(0..6, 0..count as u32);
        }

        Ok(())
    }

    /// Renders shapes on top of existing content without clearing.
    ///
    /// Use this for overlay elements like debug visualizations, inspector overlays,
    /// or any content that should blend on top of an already-rendered scene.
    /// Unlike [`render`](Self::render), this preserves existing framebuffer content.
    ///
    /// All instance coordinates should be in **logical pixels**. The compositor
    /// automatically scales them to physical pixels based on the configured
    /// scale factor.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `queue` - WGPU queue
    /// * `output_view` - The render target (usually the surface texture)
    /// * `sdf_pipeline` - The SDF pipeline for rendering shapes
    /// * `instance_buffer` - Buffer containing quad instances
    /// * `instances` - Quad instances in logical pixels
    /// * `time` - Current time for animated effects
    /// * `texture_bind_group` - Optional custom texture bind group
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::ZeroSize`] if the compositor has not been
    /// initialized or has zero dimensions.
    #[allow(clippy::too_many_arguments)]
    pub fn render_overlay(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        sdf_pipeline: &SdfPipeline,
        instance_buffer: &wgpu::Buffer,
        instances: &[QuadInstance],
        time: f32,
        texture_bind_group: Option<&wgpu::BindGroup>,
    ) -> Result<(), CompositorError> {
        if self.physical_size == (0, 0) {
            return Err(CompositorError::ZeroSize);
        }

        if instances.is_empty() {
            return Ok(());
        }

        let (width, height) = self.physical_size;
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms (always use physical size)
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload instance data using reusable buffer
        let count = instances.len();
        if needs_scaling {
            self.scaled_quad_buffer.clear();
            self.scaled_quad_buffer.extend(instances.iter().map(|i| i.scaled(scale)));
            queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_quad_buffer));
        } else {
            queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(instances));
        }

        // Overlay pass - Load existing content, don't clear
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Overlay Render Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load, // Preserve existing content
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        let tex_bind_group = texture_bind_group
            .unwrap_or_else(|| sdf_pipeline.dummy_texture_bind_group());
        render_pass.set_pipeline(sdf_pipeline.pipeline());
        render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
        render_pass.set_bind_group(1, tex_bind_group, &[]);
        render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
        render_pass.draw(0..6, 0..count as u32);

        Ok(())
    }

    /// Renders text on top of existing content.
    ///
    /// This should be called after other rendering passes to ensure text
    /// appears on top of all effects. All instance coordinates should be in
    /// **logical pixels**. The compositor automatically scales them to physical
    /// pixels based on the configured scale factor.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `device` - WGPU device
    /// * `queue` - WGPU queue
    /// * `output_view` - The render target
    /// * `atlas_view` - The glyph atlas texture view
    /// * `instance_buffer` - Buffer containing text instances
    /// * `instances` - Text instances in logical pixels
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::TextPipelineNotInitialized`] if
    /// [`initialize`](Self::initialize) has not been called.
    #[allow(clippy::too_many_arguments)]
    pub fn render_text(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        atlas_view: &wgpu::TextureView,
        instance_buffer: &wgpu::Buffer,
        instances: &[TextInstance],
    ) -> Result<(), CompositorError> {
        let text_pipeline = self.text_pipeline.as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;

        if instances.is_empty() {
            return Ok(());
        }

        let (width, height) = self.physical_size;
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update text uniforms (always use physical size)
        let uniforms = TextUniforms {
            viewport_size: [width as f32, height as f32],
            _padding: [0.0, 0.0],
        };
        text_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload instance data using reusable buffer
        let count = instances.len();
        if needs_scaling {
            self.scaled_text_buffer.clear();
            self.scaled_text_buffer.extend(instances.iter().map(|i| i.scaled(scale)));
            queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_text_buffer));
        } else {
            queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(instances));
        }

        // Ensure atlas bind group is cached (returns key for lookup)
        let cache_key = text_pipeline.ensure_atlas_bind_group_cached(device, atlas_view);

        // Render pass
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Text Render Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load, // Don't clear, blend on top
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        render_pass.set_pipeline(text_pipeline.pipeline());
        render_pass.set_bind_group(0, text_pipeline.uniform_bind_group(), &[]);
        // Borrow cache for reading during render pass
        let atlas_bind_group = text_pipeline.get_cached_atlas_bind_group(cache_key);
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
        render_pass.draw(0..6, 0..count as u32);

        Ok(())
    }

    /// Clears all pipeline bind group caches.
    ///
    /// Call this when render targets are resized or recreated to avoid
    /// holding references to stale texture views.
    pub fn clear_bind_group_caches(&mut self) {
        if let Some(blur) = &mut self.blur_pipeline {
            blur.clear_bind_group_cache();
        }
        if let Some(kawase) = &mut self.kawase_pipeline {
            kawase.clear_bind_group_cache();
        }
        if let Some(dual_filter) = &mut self.dual_filter_pipeline {
            dual_filter.clear_bind_group_cache();
        }
        if let Some(blit) = &mut self.blit_pipeline {
            blit.clear_bind_group_cache();
        }
        if let Some(material) = &mut self.material_pipeline {
            material.clear_bind_group_cache();
        }
        if let Some(text) = &mut self.text_pipeline {
            text.clear_bind_group_cache();
        }
    }
}

impl Default for Compositor {
    fn default() -> Self {
        Self::new()
    }
}

// === Inspector Integration (dev-tools feature) ===

#[cfg(feature = "dev-tools")]
impl Compositor {
    /// Renders the inspector overlay in a single call.
    ///
    /// This is a convenience method that combines all inspector rendering:
    /// 1. Element bounds/padding/margin visualization
    /// 2. Badge indicator (top-left)
    /// 3. Help panel background (bottom-left)
    ///
    /// For text rendering (badge text, help text), you'll need to call your
    /// text renderer separately using `inspector.badge_text()` and
    /// `inspector.help_text()`.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `queue` - WGPU queue
    /// * `output_view` - The render target
    /// * `sdf_pipeline` - The SDF pipeline for rendering shapes
    /// * `instance_buffer` - Buffer containing quad instances
    /// * `view_tree` - The ViewTree for hit-testing and bounds
    /// * `inspector` - The inspector instance
    /// * `time` - Current time for animated effects
    ///
    /// # Returns
    /// The number of quads rendered, or an error.
    ///
    /// # Example
    /// ```ignore
    /// // After rendering your main scene:
    /// if inspector.is_enabled() {
    ///     compositor.render_inspector_overlay(
    ///         &mut encoder, &queue, &view, &sdf_pipeline,
    ///         &instance_buffer, &view_tree, &inspector, time,
    ///     )?;
    ///
    ///     // Optionally render inspector text
    ///     // (badge_text, help_text - requires text renderer)
    /// }
    /// ```
    #[allow(clippy::too_many_arguments)]
    pub fn render_inspector_overlay(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        sdf_pipeline: &SdfPipeline,
        instance_buffer: &wgpu::Buffer,
        view_tree: &crate::layout::ViewTree,
        inspector: &crate::tools::Inspector,
        time: f32,
    ) -> Result<usize, CompositorError> {
        if !inspector.is_enabled() {
            return Ok(0);
        }

        let (_, viewport_height) = self.logical_size();
        let mut quads = Vec::new();

        // Add element visualization (bounds, padding, margin)
        quads.extend(inspector.render(view_tree));

        // Add badge
        if let Some(badge) = inspector.render_badge(10.0, 10.0) {
            quads.push(badge);
        }

        // Add help panel
        let (hx, hy, hw, hh) = inspector.help_panel_bounds(viewport_height);
        if let Some(panel) = inspector.render_help_panel(hx, hy, hw, hh) {
            quads.push(panel);
        }

        let count = quads.len();
        if count > 0 {
            self.render_overlay(
                encoder,
                queue,
                output_view,
                sdf_pipeline,
                instance_buffer,
                &quads,
                time,
                None,
            )?;
        }

        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compositor_error_not_initialized_display() {
        let error = CompositorError::NotInitialized;
        let msg = format!("{}", error);
        assert!(msg.contains("not initialized"));
        assert!(msg.contains("initialize"));
    }

    #[test]
    fn compositor_error_zero_size_display() {
        let error = CompositorError::ZeroSize;
        let msg = format!("{}", error);
        assert!(msg.contains("zero size"));
    }

    #[test]
    fn compositor_error_text_pipeline_display() {
        let error = CompositorError::TextPipelineNotInitialized;
        let msg = format!("{}", error);
        assert!(msg.contains("Text pipeline"));
    }

    #[test]
    fn compositor_new_is_not_initialized() {
        let compositor = Compositor::new();
        assert!(!compositor.is_initialized());
    }

    #[test]
    fn compositor_new_has_zero_size() {
        let compositor = Compositor::new();
        assert_eq!(compositor.physical_size(), (0, 0));
        assert_eq!(compositor.logical_size(), (0.0, 0.0));
    }

    #[test]
    fn compositor_default_scale_factor() {
        let compositor = Compositor::new();
        assert!((compositor.scale_factor() - 1.0).abs() < 0.001);
    }

    #[test]
    fn compositor_set_scale_factor() {
        let mut compositor = Compositor::new();
        compositor.set_scale_factor(2.0);
        assert!((compositor.scale_factor() - 2.0).abs() < 0.001);
    }

    #[test]
    fn compositor_scale_factor_clamps_to_positive() {
        let mut compositor = Compositor::new();
        compositor.set_scale_factor(0.0);
        assert!(compositor.scale_factor() > 0.0);
        compositor.set_scale_factor(-1.0);
        assert!(compositor.scale_factor() > 0.0);
    }

    #[test]
    fn compositor_backdrop_config_default() {
        let compositor = Compositor::new();
        assert!(compositor.backdrop_enabled());
        assert_eq!(compositor.backdrop_config().algorithm, BlurAlgorithm::Kawase);
        assert!((compositor.backdrop_config().blur_radius - 20.0).abs() < 0.001);
        assert!(compositor.backdrop_config().linear_space);
    }

    #[test]
    fn blur_algorithm_default_is_kawase() {
        assert_eq!(BlurAlgorithm::default(), BlurAlgorithm::Kawase);
    }

    #[test]
    fn backdrop_config_default_values() {
        let config = BackdropConfig::default();
        assert_eq!(config.algorithm, BlurAlgorithm::Kawase);
        assert!((config.blur_radius - 20.0).abs() < 0.001);
        assert!((config.downsample_factor - 0.5).abs() < 0.001);
        assert!((config.vibrancy - 1.0).abs() < 0.001);
        assert!((config.brightness - 0.0).abs() < 0.001);
        assert!((config.noise_intensity - 0.0).abs() < 0.001);
        assert!(config.noise_stable);
        assert_eq!(config.layer, 0);
        assert!(config.linear_space);
    }

    #[test]
    fn compositor_toggle_backdrop() {
        let mut compositor = Compositor::new();
        compositor.set_backdrop_enabled(false);
        assert!(!compositor.backdrop_enabled());
        compositor.set_backdrop_enabled(true);
        assert!(compositor.backdrop_enabled());
    }

    #[test]
    fn overlay_config_default_values() {
        let config = OverlayConfig::default();
        assert_eq!(config.format, wgpu::TextureFormat::Rgba8UnormSrgb);
        assert!(config.premultiplied_alpha);
        assert!(!config.backdrop_enabled);
    }

    #[test]
    fn overlay_config_with_format() {
        let config = OverlayConfig::with_format(wgpu::TextureFormat::Bgra8UnormSrgb);
        assert_eq!(config.format, wgpu::TextureFormat::Bgra8UnormSrgb);
        assert!(config.premultiplied_alpha); // Defaults preserved
    }

    #[test]
    fn compositor_device_queue_none_without_from_device() {
        let compositor = Compositor::new();
        assert!(compositor.device().is_none());
        assert!(compositor.queue().is_none());
        assert!(!compositor.sdf_pipeline_ready());
    }
}

/// Overlay compositor for game engine integration.
///
/// This is a convenience wrapper around [`Compositor`] that manages an internal
/// render target texture, providing a simpler API for rendering UI as an
/// overlay texture that can be composited over a game scene.
///
/// # Example
///
/// ```ignore
/// use lumina::compositor::{OverlayCompositor, OverlayConfig};
/// use std::sync::Arc;
///
/// // Get device/queue from your game engine
/// let device: Arc<wgpu::Device> = game_engine.device();
/// let queue: Arc<wgpu::Queue> = game_engine.queue();
///
/// // Create overlay compositor
/// let mut overlay = OverlayCompositor::new(
///     device,
///     queue,
///     1920,
///     1080,
///     OverlayConfig::default(),
/// );
///
/// // In render loop
/// let mut encoder = device.create_command_encoder(&Default::default());
/// let ui_view = overlay.render(&mut encoder, &quads, 0.0)?;
///
/// // Composite ui_view over your game scene
/// ```
pub struct OverlayCompositor {
    inner: Compositor,
    config: OverlayConfig,
    ui_texture: wgpu::Texture,
    ui_view: wgpu::TextureView,
    width: u32,
    height: u32,
}

impl OverlayCompositor {
    /// Creates a new overlay compositor.
    ///
    /// The overlay will render to an internal texture that can be sampled
    /// in your game's final composite pass.
    pub fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        width: u32,
        height: u32,
        config: OverlayConfig,
    ) -> Self {
        let inner = Compositor::from_device(
            device.clone(),
            queue,
            width,
            height,
            config.format,
        );

        let (ui_texture, ui_view) = Self::create_texture(&device, width, height, &config);

        Self {
            inner,
            config,
            ui_texture,
            ui_view,
            width,
            height,
        }
    }

    fn create_texture(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        config: &OverlayConfig,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lumina_overlay_target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        (texture, view)
    }

    /// Renders UI to the internal texture and returns its view.
    ///
    /// The returned view can be sampled in your game's final composite pass.
    ///
    /// # Arguments
    ///
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `quads` - Quad instances to render (in logical pixels)
    /// * `time` - Current time for animated effects
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError`] if rendering fails.
    pub fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        quads: &[QuadInstance],
        time: f32,
    ) -> Result<&wgpu::TextureView, CompositorError> {
        self.inner.render_to_view(
            encoder,
            &self.ui_view,
            quads,
            Some(Color::TRANSPARENT),
            time,
        )?;
        Ok(&self.ui_view)
    }

    /// Renders UI immediately without managing the command encoder.
    ///
    /// Creates an encoder internally and submits immediately.
    /// Use [`render`](Self::render) for batched submission with other GPU work.
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError`] if rendering fails.
    pub fn render_immediate(
        &mut self,
        quads: &[QuadInstance],
        time: f32,
    ) -> Result<&wgpu::TextureView, CompositorError> {
        self.inner.render_to_view_immediate(
            &self.ui_view,
            quads,
            Some(Color::TRANSPARENT),
            time,
        )?;
        Ok(&self.ui_view)
    }

    /// Returns the UI texture view for compositing.
    ///
    /// This can be bound as a texture in your game's shader to composite
    /// the UI over the game scene.
    pub fn texture_view(&self) -> &wgpu::TextureView {
        &self.ui_view
    }

    /// Returns the raw UI texture.
    ///
    /// Useful for advanced use cases where you need direct texture access.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.ui_texture
    }

    /// Resizes the overlay render target.
    ///
    /// Call this when the game window is resized.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == self.width && height == self.height {
            return;
        }

        self.width = width;
        self.height = height;

        // Clone device Arc to avoid borrow conflict
        if let Some(device) = self.inner.device().cloned() {
            let (texture, view) = Self::create_texture(&device, width, height, &self.config);
            self.ui_texture = texture;
            self.ui_view = view;
            self.inner.resize(&device, width, height);
        }
    }

    /// Returns the current overlay size.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Returns the underlying compositor for advanced configuration.
    pub fn compositor(&self) -> &Compositor {
        &self.inner
    }

    /// Returns a mutable reference to the underlying compositor.
    pub fn compositor_mut(&mut self) -> &mut Compositor {
        &mut self.inner
    }

    /// Sets the display scale factor for HiDPI rendering.
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.inner.set_scale_factor(scale);
    }

    /// Returns the current display scale factor.
    pub fn scale_factor(&self) -> f32 {
        self.inner.scale_factor()
    }
}
