//! Compositor test harness for high-level GPU testing.
//!
//! This module provides a higher-level test harness specifically for testing
//! compositor features like backdrop blur, multi-pass rendering, and the
//! unified RenderRequest API.
//!
//! # Example
//!
//! ```ignore
//! use lumina::testing::CompositorTestHarness;
//! use lumina::compositor::{BackdropConfig, BackdropRegion};
//!
//! let mut harness = pollster::block_on(CompositorTestHarness::new(800, 600))?;
//!
//! // Render with backdrop blur
//! let background = harness.scene().solid_rect(0.0, 0.0, 800.0, 600.0, Color::BLACK);
//! let regions = [BackdropRegion::frosted_glass(100.0, 100.0, 200.0, 150.0)];
//! let foreground = harness.scene().solid_rect(100.0, 100.0, 200.0, 150.0, Color::WHITE.with_alpha(0.3));
//!
//! harness.render_with_backdrop(&background, &regions, &foreground)?;
//!
//! let result = harness.compare_golden("frosted_glass")?;
//! assert!(result.matches, "Visual regression: {:.2}% different", result.diff_percentage());
//! ```

use std::path::{Path, PathBuf};

use crate::backend::buffers::QuadInstance;
use crate::backend::headless::{HeadlessConfig, HeadlessContext, HeadlessError};
use crate::backend::pipelines::{Pipeline, PipelineSet};
use crate::compositor::{
    BackdropRegion, Compositor, CompositorError, DropPolicy, Dropped, FeedbackConfig,
    FidelityReport, InstanceBackdropRequest, InstanceRenderRequest,
};
use crate::testing::golden::{ComparisonResult, GoldenTest, GoldenTestError};

/// Backdrop-region budget the harness builds with by default: the maximum, so
/// multi-region visual tests are never limited by the cap.
const DEFAULT_HARNESS_REGIONS: usize = crate::compositor::MAX_REGIONS_LIMIT;

/// Error type for compositor test harness operations.
#[derive(Debug)]
pub enum CompositorHarnessError {
    /// Headless context creation failed
    Headless(HeadlessError),
    /// Compositor creation or rendering failed
    Compositor(CompositorError),
    /// Golden image comparison failed
    Golden(GoldenTestError),
    /// The frame drew less than its scene asked for; see
    /// [`CompositorTestHarness::allow_dropped`].
    ContentDropped(FidelityReport),
}

impl std::fmt::Display for CompositorHarnessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Headless(e) => write!(f, "headless error: {}", e),
            Self::Compositor(e) => write!(f, "compositor error: {}", e),
            Self::Golden(e) => write!(f, "golden test error: {}", e),
            Self::ContentDropped(report) => write!(
                f,
                "the frame dropped content: {report}. If the test drives this past its \
                 limit on purpose, allow it with CompositorTestHarness::allow_dropped(kind, reason)"
            ),
        }
    }
}

impl std::error::Error for CompositorHarnessError {}

impl From<HeadlessError> for CompositorHarnessError {
    fn from(e: HeadlessError) -> Self {
        Self::Headless(e)
    }
}

impl From<CompositorError> for CompositorHarnessError {
    fn from(e: CompositorError) -> Self {
        Self::Compositor(e)
    }
}

impl From<GoldenTestError> for CompositorHarnessError {
    fn from(e: GoldenTestError) -> Self {
        Self::Golden(e)
    }
}

/// High-level test harness for compositor testing.
///
/// Provides convenient methods for testing compositor features including
/// backdrop blur, multi-pass rendering, and the unified RenderRequest API.
///
/// This harness manages:
/// - Headless GPU context
/// - Compositor with standard pipeline set
/// - Golden image comparison
/// - Pixel readback for analysis
pub struct CompositorTestHarness {
    ctx: HeadlessContext,
    compositor: Compositor,
    golden: GoldenTest,
    width: u32,
    height: u32,
    /// Which drops a frame may have and still return its pixels.
    drop_policy: DropPolicy,
    /// What the last frame dropped or drew approximately.
    last_fidelity: FidelityReport,
}

impl CompositorTestHarness {
    /// Creates a new compositor test harness with the given dimensions.
    ///
    /// Uses the default golden directory (`tests/golden/`).
    pub async fn new(width: u32, height: u32) -> Result<Self, CompositorHarnessError> {
        Self::with_config(HeadlessConfig::new(width, height), "tests/golden").await
    }

    /// Creates a new compositor test harness with custom configuration.
    pub async fn with_config(
        config: HeadlessConfig,
        golden_dir: impl AsRef<Path>,
    ) -> Result<Self, CompositorHarnessError> {
        Self::with_config_impl(config, golden_dir, false, DEFAULT_HARNESS_REGIONS).await
    }

    /// Like [`new`](Self::new) but with an explicit backdrop-region budget.
    ///
    /// The default harness is built at the maximum so multi-region tests never
    /// trip the cap incidentally. Tests that are *about* the cap — what an
    /// over-budget scene renders, whether raising the budget takes effect —
    /// need to start below it.
    pub async fn with_backdrop_regions(
        width: u32,
        height: u32,
        max_regions: usize,
    ) -> Result<Self, CompositorHarnessError> {
        Self::with_config_impl(
            HeadlessConfig::new(width, height),
            "tests/golden",
            false,
            max_regions,
        )
        .await
    }

    /// Like [`new`](Self::new) but with text rendering enabled, for tests that
    /// queue glyphs through the clipped path — e.g. text inside a layer filter.
    /// Queue text with [`compositor_mut().queue_positioned_text`] before calling
    /// [`render_clipped_groups`](Self::render_clipped_groups).
    #[cfg(feature = "text")]
    pub async fn new_with_text(width: u32, height: u32) -> Result<Self, CompositorHarnessError> {
        Self::with_config_impl(
            HeadlessConfig::new(width, height),
            "tests/golden",
            true,
            DEFAULT_HARNESS_REGIONS,
        )
        .await
    }

    /// Like [`new_with_text`](Self::new_with_text) but with a custom
    /// [`HeadlessConfig`] — e.g. a raw (non-sRGB) format to exercise
    /// [`BlendSpace::Srgb`](crate::backend::BlendSpace::Srgb) compositing.
    #[cfg(feature = "text")]
    pub async fn with_config_and_text(
        config: HeadlessConfig,
        golden_dir: impl AsRef<Path>,
    ) -> Result<Self, CompositorHarnessError> {
        Self::with_config_impl(config, golden_dir, true, DEFAULT_HARNESS_REGIONS).await
    }

    async fn with_config_impl(
        config: HeadlessConfig,
        golden_dir: impl AsRef<Path>,
        enable_text: bool,
        max_backdrop_regions: usize,
    ) -> Result<Self, CompositorHarnessError> {
        let width = config.width;
        let height = config.height;
        let format = config.format;

        let ctx = HeadlessContext::new(config).await?;

        // The rich set carries the Material pipeline for backdrop blur; the
        // Gaussian pipeline joins it so a test naming an algorithm renders
        // with that algorithm rather than the Kawase fallback.
        let builder = Compositor::builder()
            .size(width, height)
            .scale(1.0) // Tests use scale factor 1.0 for predictable results
            .prewarm(PipelineSet::rich().with(Pipeline::Blur))
            .max_backdrop_regions(max_backdrop_regions);
        #[cfg(feature = "text")]
        let builder = if enable_text {
            builder.with_text()
        } else {
            builder
        };
        #[cfg(not(feature = "text"))]
        let _ = enable_text;
        let compositor = builder.build(ctx.device_arc(), ctx.queue_arc(), format)?;

        let golden = GoldenTest::from_env(golden_dir)
            .with_tolerance(2)
            .with_adapter(ctx.adapter_info());

        Ok(Self {
            ctx,
            compositor,
            golden,
            width,
            height,
            drop_policy: DropPolicy::default(),
            last_fidelity: FidelityReport::default(),
        })
    }

    /// Returns a reference to the WGPU device.
    #[inline]
    pub fn device(&self) -> &wgpu::Device {
        self.ctx.device()
    }

    /// Returns a reference to the WGPU queue.
    #[inline]
    pub fn queue(&self) -> &wgpu::Queue {
        self.ctx.queue()
    }

    /// Returns a reference to the compositor.
    #[inline]
    pub fn compositor(&self) -> &Compositor {
        &self.compositor
    }

    /// Returns a mutable reference to the compositor.
    #[inline]
    pub fn compositor_mut(&mut self) -> &mut Compositor {
        &mut self.compositor
    }

    /// Resizes the compositor to new dimensions.
    ///
    /// Calls `compositor.resize()` which clears all size-dependent caches
    /// (render targets, blur cache, content layer cache, bind groups).
    /// Does NOT resize the headless context's render target or readback
    /// buffer — use this for testing cache invalidation behavior, not
    /// for rendering at the new size.
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`](crate::OverDeviceLimit) when a side is longer than
    /// the device's largest texture; the harness is then unchanged.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), crate::OverDeviceLimit> {
        self.compositor.resize(self.ctx.device(), width, height)?;
        self.width = width;
        self.height = height;
        Ok(())
    }

    /// Returns the dimensions of the test render target.
    #[inline]
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Returns a mutable reference to the underlying headless context — for
    /// its HDR resolve stage ([`HeadlessContext::hdr_resolve_mut`]) or
    /// interaction state.
    #[inline]
    pub fn context_mut(&mut self) -> &mut HeadlessContext {
        &mut self.ctx
    }

    /// Returns a reference to the underlying headless context.
    #[inline]
    pub fn context(&self) -> &HeadlessContext {
        &self.ctx
    }

    /// Sets the golden image tolerance (per-channel, 0-255).
    pub fn with_tolerance(mut self, tolerance: u8) -> Self {
        self.golden = self.golden.clone().with_tolerance(tolerance);
        self
    }

    /// Marks this harness's goldens as blur-dominated: in cross-rasterizer
    /// mode they match on mean channel error
    /// ([`GoldenTest::BLUR_MEAN_ERROR`]) instead of the pixel budget.
    pub fn with_blur_criterion(mut self) -> Self {
        self.golden = self
            .golden
            .clone()
            .with_mean_error_budget(GoldenTest::BLUR_MEAN_ERROR);
        self
    }

    /// Renders quads without backdrop effects and returns the pixels.
    ///
    /// This is the simplest render path, useful for testing basic SDF shapes.
    pub fn render_simple(
        &mut self,
        quads: &[QuadInstance],
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, CompositorHarnessError> {
        let device = self.ctx.device();
        let queue = self.ctx.queue();
        let render_target = self.ctx.render_target();

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Compositor Test Encoder"),
        });

        self.compositor.render_instances(
            device,
            queue,
            InstanceRenderRequest {
                encoder: &mut encoder,
                output: &render_target.view,
                instances: quads,
                clear_color,
                time: 0.0,
                damage: None,
                texture: None,
                textures: None,
                backdrop: None,
            },
        )?;

        queue.submit(std::iter::once(encoder.finish()));
        self.settle_fidelity()?;

        Ok(self.read_pixels())
    }

    /// Renders with backdrop blur effects and returns the pixels.
    ///
    /// # Arguments
    /// * `background` - Background quads (rendered first, then blurred in regions)
    /// * `regions` - Backdrop blur regions
    /// * `foreground` - Foreground quads (rendered sharp on top of blur)
    /// * `clear_color` - Background clear color
    pub fn render_with_backdrop(
        &mut self,
        background: &[QuadInstance],
        regions: &[BackdropRegion],
        foreground: &[QuadInstance],
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, CompositorHarnessError> {
        let device = self.ctx.device();
        let queue = self.ctx.queue();
        let render_target = self.ctx.render_target();

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Compositor Backdrop Test Encoder"),
        });

        self.compositor.render_instances(
            device,
            queue,
            InstanceRenderRequest {
                encoder: &mut encoder,
                output: &render_target.view,
                instances: background,
                clear_color,
                time: 0.0,
                damage: None,
                texture: None,
                textures: None,
                backdrop: Some(InstanceBackdropRequest {
                    regions,
                    foreground,
                }),
            },
        )?;

        queue.submit(std::iter::once(encoder.finish()));
        self.settle_fidelity()?;

        Ok(self.read_pixels())
    }

    /// Lets frames that drop `kind` return their pixels; `reason` says why
    /// the test expects it. Any other kind still fails the frame with
    /// [`CompositorHarnessError::ContentDropped`].
    pub fn allow_dropped(&mut self, kind: Dropped, reason: &'static str) -> &mut Self {
        self.drop_policy.allow(kind, reason);
        self
    }

    /// What the last frame dropped or drew approximately.
    pub fn last_fidelity_report(&self) -> FidelityReport {
        self.last_fidelity
    }

    /// Takes the frame's report from the harness's compositor, keeps it, and
    /// holds it to the drop policy.
    fn settle_fidelity(&mut self) -> Result<(), CompositorHarnessError> {
        let report = self.compositor.take_fidelity_report();
        self.last_fidelity = report;
        self.drop_policy
            .check(&report)
            .map_err(CompositorHarnessError::ContentDropped)
    }

    /// Reads the presented pixels as sRGB bytes (an HDR context resolves its
    /// scene first — see [`HeadlessConfig::hdr`]).
    pub fn read_pixels(&self) -> Vec<u8> {
        self.ctx
            .read_pixels()
            .expect("Failed to read pixels from GPU")
    }

    /// Compares pixels against a golden image.
    pub fn compare_golden(
        &self,
        name: &str,
        pixels: &[u8],
    ) -> Result<ComparisonResult, CompositorHarnessError> {
        Ok(self.golden.compare(name, pixels, self.width, self.height)?)
    }

    /// Saves pixels as a new golden image.
    pub fn save_golden(&self, name: &str, pixels: &[u8]) -> Result<(), CompositorHarnessError> {
        Ok(self
            .golden
            .update_golden(name, pixels, self.width, self.height)?)
    }

    /// Saves pixels to an arbitrary path (useful for debugging).
    pub fn save_png(&self, path: &str, pixels: &[u8]) -> Result<(), CompositorHarnessError> {
        image::save_buffer(
            path,
            pixels,
            self.width,
            self.height,
            image::ColorType::Rgba8,
        )
        .map_err(|e| CompositorHarnessError::Golden(GoldenTestError::ImageError(e.to_string())))
    }

    /// Renders, compares to golden, and returns the comparison result.
    ///
    /// Convenience method that combines render_simple with golden comparison.
    pub fn render_and_compare(
        &mut self,
        name: &str,
        quads: &[QuadInstance],
        clear_color: wgpu::Color,
    ) -> Result<ComparisonResult, CompositorHarnessError> {
        let pixels = self.render_simple(quads, clear_color)?;
        self.compare_golden(name, &pixels)
    }

    /// Renders high-level Quads with automatic material registration.
    ///
    /// This method converts `Quad`s to `QuadInstance`s using `to_instance()`,
    /// which properly registers materials for effects like borders, shadows, and gradients.
    /// Use this when rendering quads from ViewTree or other sources that use the
    /// high-level Style API.
    ///
    /// # Example
    /// ```ignore
    /// let quads = tree.generate_animated_quads();
    /// let pixels = harness.render_quads(&quads, wgpu::Color::WHITE)?;
    /// ```
    pub fn render_quads(
        &mut self,
        quads: &[crate::api::Quad],
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, CompositorHarnessError> {
        // Convert Quads to QuadInstances with material registration
        let instances: Vec<QuadInstance> = quads
            .iter()
            .map(|q| q.to_instance(&mut self.compositor))
            .collect();

        self.render_simple(&instances, clear_color)
    }

    /// Renders high-level Quads and compares to golden.
    ///
    /// Convenience method that combines render_quads with golden comparison.
    /// Use this for testing ViewTree output or other high-level Quad sources.
    pub fn render_quads_and_compare(
        &mut self,
        name: &str,
        quads: &[crate::api::Quad],
        clear_color: wgpu::Color,
    ) -> Result<ComparisonResult, CompositorHarnessError> {
        let pixels = self.render_quads(quads, clear_color)?;
        self.compare_golden(name, &pixels)
    }

    /// Renders clipped quad groups (with scissor, stencil, and alpha mask support).
    ///
    /// This exercises the `render_clipped_quads` code path used by ViewTree rendering,
    /// including alpha mask RTT compositing.
    pub fn render_clipped_groups(
        &mut self,
        groups: &[crate::layout::ClippedQuadGroup],
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, CompositorHarnessError> {
        let device = self.ctx.device();
        let queue = self.ctx.queue();
        let render_target = self.ctx.render_target();

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Compositor Clipped Groups Test Encoder"),
        });

        let clear = crate::api::Color::linear(
            clear_color.r as f32,
            clear_color.g as f32,
            clear_color.b as f32,
            clear_color.a as f32,
        );

        self.compositor.render_clipped_quads(
            &mut encoder,
            &render_target.view,
            groups,
            Some(clear),
            0.0,
            None,
            0,     // test harness: no caching
            &[],   // test harness: no scroll container caching
            &[],   // test harness: no screen transition
            false, // test harness: no caching, nothing may validate
        )?;

        queue.submit(std::iter::once(encoder.finish()));
        self.settle_fidelity()?;

        Ok(self.read_pixels())
    }

    /// Renders clipped quad groups with content layer caching enabled.
    ///
    /// Unlike [`render_clipped_groups`](Self::render_clipped_groups), this passes
    /// a real `rebuild_counter` and `scroll_containers` so the compositor's
    /// content layer cache is exercised. Use this for multi-frame tests that
    /// verify cache-hit and cache-miss behavior.
    ///
    /// `quiescent` mirrors the renderer's `!should_bypass_content_caches`
    /// signal: only quiescent renders make content-layer entries eligible
    /// for reuse. Pass `true` to simulate settled frames, `false` for
    /// in-motion frames.
    pub fn render_clipped_groups_cached(
        &mut self,
        groups: &[crate::layout::ClippedQuadGroup],
        clear_color: wgpu::Color,
        rebuild_counter: u64,
        scroll_containers: &[crate::layout::ScrollContainerInfo],
        quiescent: bool,
    ) -> Result<Vec<u8>, CompositorHarnessError> {
        let device = self.ctx.device();
        let queue = self.ctx.queue();
        let render_target = self.ctx.render_target();

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Compositor Cached Clipped Groups Test Encoder"),
        });

        let clear = crate::api::Color::linear(
            clear_color.r as f32,
            clear_color.g as f32,
            clear_color.b as f32,
            clear_color.a as f32,
        );

        self.compositor.render_clipped_quads(
            &mut encoder,
            &render_target.view,
            groups,
            Some(clear),
            0.0,
            None,
            rebuild_counter,
            scroll_containers,
            &[], // test harness: no screen transition
            quiescent,
        )?;

        queue.submit(std::iter::once(encoder.finish()));
        self.settle_fidelity()?;

        Ok(self.read_pixels())
    }

    /// Renders clipped quad groups and compares to golden.
    pub fn render_clipped_groups_and_compare(
        &mut self,
        name: &str,
        groups: &[crate::layout::ClippedQuadGroup],
        clear_color: wgpu::Color,
    ) -> Result<ComparisonResult, CompositorHarnessError> {
        let pixels = self.render_clipped_groups(groups, clear_color)?;
        self.compare_golden(name, &pixels)
    }

    /// Renders with backdrop, compares to golden, and returns the comparison result.
    pub fn render_backdrop_and_compare(
        &mut self,
        name: &str,
        background: &[QuadInstance],
        regions: &[BackdropRegion],
        foreground: &[QuadInstance],
        clear_color: wgpu::Color,
    ) -> Result<ComparisonResult, CompositorHarnessError> {
        let pixels = self.render_with_backdrop(background, regions, foreground, clear_color)?;
        self.compare_golden(name, &pixels)
    }

    /// Renders using auto-backdrop detection (like the Renderer API).
    ///
    /// This method uses `render_with_auto_backdrop` which automatically detects
    /// materials with backdrop blur enabled and partitions quads into background
    /// and foreground. This is the same code path used by `Renderer::frame().quads()`.
    ///
    /// # Arguments
    /// * `quads` - All quads to render (will be partitioned by material)
    /// * `clear_color` - Background clear color
    /// * `time` - Animation time for animated effects
    pub fn render_auto_backdrop(
        &mut self,
        quads: &[crate::Quad],
        clear_color: wgpu::Color,
        time: f64,
    ) -> Result<Vec<u8>, CompositorHarnessError> {
        use crate::compositor::AutoBackdropRequest;

        let device = self.ctx.device();
        let queue = self.ctx.queue();
        let render_target = self.ctx.render_target();

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Compositor Auto-Backdrop Test Encoder"),
        });

        self.compositor.render_with_auto_backdrop(
            device,
            queue,
            AutoBackdropRequest {
                encoder: &mut encoder,
                output: &render_target.view,
                quads,
                clear_color,
                time,
                texture: None,
                textures: None,
                cursor: None,
            },
        )?;

        queue.submit(std::iter::once(encoder.finish()));
        self.settle_fidelity()?;

        Ok(self.read_pixels())
    }

    /// Renders with auto-backdrop, compares to golden, and returns the comparison result.
    pub fn render_auto_backdrop_and_compare(
        &mut self,
        name: &str,
        quads: &[crate::Quad],
        clear_color: wgpu::Color,
        time: f64,
    ) -> Result<ComparisonResult, CompositorHarnessError> {
        let pixels = self.render_auto_backdrop(quads, clear_color, time)?;
        self.compare_golden(name, &pixels)
    }

    /// Returns a mutable reference to the compositor's material cache.
    ///
    /// Use this to register custom materials for testing auto-backdrop functionality.
    /// Materials are synced to GPU automatically during render calls.
    pub fn materials_mut(&mut self) -> Option<&mut crate::backend::materials::MaterialCache> {
        self.compositor.materials_mut()
    }

    /// Enables feedback effects on the compositor.
    ///
    /// The compositor must be built with feedback support (use `new_with_feedback()`).
    pub fn enable_feedback(
        &mut self,
        config: FeedbackConfig,
    ) -> Result<(), CompositorHarnessError> {
        self.compositor.enable_feedback(config)?;
        Ok(())
    }

    /// Disables feedback effects.
    pub fn disable_feedback(&mut self) {
        self.compositor.disable_feedback();
    }

    /// Renders a single frame with feedback effects.
    ///
    /// Feedback accumulates across frames, so call this multiple times to build up
    /// the feedback effect. Returns the pixels after this frame.
    ///
    /// # Arguments
    /// * `quads` - Content to render this frame
    /// * `clear_color` - Background clear color
    pub fn render_feedback_frame(
        &mut self,
        quads: &[QuadInstance],
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, CompositorHarnessError> {
        let device = self.ctx.device();
        let queue = self.ctx.queue();
        let render_target = self.ctx.render_target();

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Compositor Feedback Test Encoder"),
        });

        self.compositor.render_instances(
            device,
            queue,
            InstanceRenderRequest {
                encoder: &mut encoder,
                output: &render_target.view,
                instances: quads,
                clear_color,
                time: 0.0,
                damage: None,
                texture: None,
                textures: None,
                backdrop: None,
            },
        )?;

        queue.submit(std::iter::once(encoder.finish()));
        self.settle_fidelity()?;

        Ok(self.read_pixels())
    }

    /// Renders multiple frames with feedback and returns the final frame's pixels.
    ///
    /// This is useful for testing feedback accumulation effects like tunnels
    /// and trails where multiple frames are needed to see the full effect.
    ///
    /// # Arguments
    /// * `frame_count` - Number of frames to render
    /// * `quads_per_frame` - Callback that returns quads for each frame
    /// * `clear_color` - Background clear color
    pub fn render_feedback_frames<F>(
        &mut self,
        frame_count: usize,
        mut quads_per_frame: F,
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, CompositorHarnessError>
    where
        F: FnMut(usize) -> Vec<QuadInstance>,
    {
        let mut pixels = Vec::new();
        for frame in 0..frame_count {
            let quads = quads_per_frame(frame);
            pixels = self.render_feedback_frame(&quads, clear_color)?;
        }
        Ok(pixels)
    }

    /// Renders with feedback, compares to golden, and returns the result.
    ///
    /// This renders the specified number of frames with feedback enabled,
    /// then compares the final frame against the golden image.
    pub fn render_feedback_and_compare<F>(
        &mut self,
        name: &str,
        frame_count: usize,
        quads_per_frame: F,
        clear_color: wgpu::Color,
    ) -> Result<ComparisonResult, CompositorHarnessError>
    where
        F: FnMut(usize) -> Vec<QuadInstance>,
    {
        let pixels = self.render_feedback_frames(frame_count, quads_per_frame, clear_color)?;
        self.compare_golden(name, &pixels)
    }
}

impl CompositorTestHarness {
    /// Renders an animation sequence and saves each frame as a PNG.
    ///
    /// Calls `frame_fn` for each frame with `(frame_index, elapsed_seconds)`,
    /// renders the returned instances, and saves to `{output_dir}/{name}_{frame:03}.png`.
    ///
    /// # Arguments
    /// * `output_dir` - Directory to save frames in (created if it doesn't exist)
    /// * `name` - Base name for frame files
    /// * `frame_count` - Number of frames to render
    /// * `fps` - Frames per second (determines time step between frames)
    /// * `clear_color` - Background clear color
    /// * `frame_fn` - Returns quad instances for each frame: `(frame_index, elapsed_seconds)`
    ///
    /// # Example
    ///
    /// ```ignore
    /// harness.dump_animation_frames(
    ///     "/tmp/anim_debug",
    ///     "bounce",
    ///     60,
    ///     30.0,
    ///     wgpu::Color::WHITE,
    ///     |frame, time| {
    ///         let y = 100.0 + (time * 3.0).sin().abs() * 200.0;
    ///         vec![QuadInstance { /* ... */ }]
    ///     },
    /// )?;
    /// ```
    pub fn dump_animation_frames<F>(
        &mut self,
        output_dir: impl AsRef<Path>,
        name: &str,
        frame_count: usize,
        fps: f32,
        clear_color: wgpu::Color,
        mut frame_fn: F,
    ) -> Result<Vec<PathBuf>, CompositorHarnessError>
    where
        F: FnMut(usize, f32) -> Vec<QuadInstance>,
    {
        let dir = output_dir.as_ref();
        std::fs::create_dir_all(dir).map_err(GoldenTestError::from)?;

        let dt = 1.0 / fps;
        let mut paths = Vec::with_capacity(frame_count);

        for frame in 0..frame_count {
            let time = frame as f32 * dt;
            let instances = frame_fn(frame, time);

            self.render_simple(&instances, clear_color)?;

            let path = dir.join(format!("{name}_{frame:03}.png"));
            self.save_png(path.to_str().unwrap_or("frame.png"), &self.read_pixels())?;

            paths.push(path);
        }

        Ok(paths)
    }

    /// Renders an animation using high-level Quads and saves each frame as a PNG.
    ///
    /// Like [`dump_animation_frames`](Self::dump_animation_frames) but works with
    /// [`Quad`](crate::api::Quad) instead of `QuadInstance`, handling material
    /// registration automatically.
    pub fn dump_quad_animation<F>(
        &mut self,
        output_dir: impl AsRef<Path>,
        name: &str,
        frame_count: usize,
        fps: f32,
        clear_color: wgpu::Color,
        mut frame_fn: F,
    ) -> Result<Vec<PathBuf>, CompositorHarnessError>
    where
        F: FnMut(usize, f32) -> Vec<crate::api::Quad>,
    {
        let dir = output_dir.as_ref();
        std::fs::create_dir_all(dir).map_err(GoldenTestError::from)?;

        let dt = 1.0 / fps;
        let mut paths = Vec::with_capacity(frame_count);

        for frame in 0..frame_count {
            let time = frame as f32 * dt;
            let quads = frame_fn(frame, time);

            let pixels = self.render_quads(&quads, clear_color)?;

            let path = dir.join(format!("{name}_{frame:03}.png"));
            self.save_png(path.to_str().unwrap_or("frame.png"), &pixels)?;

            paths.push(path);
        }

        Ok(paths)
    }
}

impl CompositorTestHarness {
    /// Creates a new compositor test harness with feedback support enabled.
    ///
    /// Use this when testing feedback effects like tunnels, trails, etc.
    pub async fn new_with_feedback(
        width: u32,
        height: u32,
    ) -> Result<Self, CompositorHarnessError> {
        Self::feedback_impl(width, height, false).await
    }

    /// Like [`new_with_feedback`](Self::new_with_feedback) but with text
    /// rendering enabled, for feedback frames that draw text.
    #[cfg(feature = "text")]
    pub async fn new_with_feedback_and_text(
        width: u32,
        height: u32,
    ) -> Result<Self, CompositorHarnessError> {
        Self::feedback_impl(width, height, true).await
    }

    async fn feedback_impl(
        width: u32,
        height: u32,
        enable_text: bool,
    ) -> Result<Self, CompositorHarnessError> {
        let config = HeadlessConfig::new(width, height);
        let format = config.format;

        let ctx = HeadlessContext::new(config).await?;

        let builder = Compositor::builder()
            .size(width, height)
            .scale(1.0)
            .prewarm(PipelineSet::rich().with(Pipeline::Blur))
            .max_backdrop_regions(16)
            .with_feedback();
        #[cfg(feature = "text")]
        let builder = if enable_text {
            builder.with_text()
        } else {
            builder
        };
        #[cfg(not(feature = "text"))]
        let _ = enable_text;
        let compositor = builder.build(ctx.device_arc(), ctx.queue_arc(), format)?;

        let golden = GoldenTest::from_env("tests/golden")
            .with_tolerance(2)
            .with_adapter(ctx.adapter_info());

        Ok(Self {
            ctx,
            compositor,
            golden,
            width,
            height,
            drop_policy: DropPolicy::default(),
            last_fidelity: FidelityReport::default(),
        })
    }
}

#[cfg(test)]
mod tests {
    // Integration tests that require GPU are in tests/
    // Unit tests for the harness logic go here

    #[test]
    fn error_display() {
        use super::*;
        use crate::compositor::CompositorError;

        let err = CompositorHarnessError::Compositor(CompositorError::NotInitialized);
        let msg = format!("{}", err);
        assert!(msg.contains("compositor error"));
    }
}
