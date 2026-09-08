//! Headless rendering context for testing and PNG output.
//!
//! This module provides GPU rendering without a window surface,
//! primarily for golden image tests and CI pipelines.
//!
//! # Example
//!
//! ```ignore
//! use lumina::{HeadlessConfig, HeadlessContext, Quad, Color};
//!
//! let config = HeadlessConfig::new(400, 300);
//! let mut ctx = pollster::block_on(HeadlessContext::new(config))?;
//!
//! // Create quads using the compositor (materials are auto-registered)
//! let instances = vec![
//!     Quad::new()
//!         .at(50.0, 50.0)
//!         .size(100.0, 100.0)
//!         .color(Color::RED)
//!         .shadow(8.0, Color::BLACK.with_alpha(0.3), [4.0, 4.0])
//!         .to_instance(ctx.compositor_mut()),
//! ];
//!
//! ctx.render(&instances, wgpu::Color::WHITE);
//! ctx.save_png("output.png")?;
//! ```

use std::path::{Path, PathBuf};

use crate::backend::buffers::QuadInstance;
use crate::backend::readback::TextureReadback;
use crate::backend::render_targets::RenderTarget;
use crate::backend::textures::TextureManager;
#[cfg(feature = "text")]
use crate::compositor::RttComposite;
use crate::compositor::{Compositor, CompositorBuilder};
use crate::layout::InteractionContext;
#[cfg(feature = "text")]
use crate::layout::{Rect, ViewTree};

/// Which GPU a [`HeadlessContext`] renders on.
///
/// Adapter choice is pinned so the same machine renders the same way on every
/// run: the candidates are enumerated and ranked, never taken as "whatever the
/// driver offered first". The choice is logged at `info` and available through
/// [`HeadlessContext::adapter_info`], so a golden mismatch can always be tied
/// to the GPU that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadlessAdapter {
    /// The adapter the windowed [`Renderer`](crate::backend::Renderer) would
    /// pick: a discrete GPU on a primary backend (Vulkan, Metal, DX12) first,
    /// then integrated, virtual, and CPU adapters, with OpenGL as the last
    /// resort. Ties break on the adapter name.
    Primary,
    /// A CPU/software adapter (lavapipe, SwiftShader) when one exists, else
    /// the same ranking as [`Primary`](Self::Primary). For CI runners without
    /// a GPU.
    Software,
    /// The adapter whose name contains this text, case-insensitively
    /// (`"RADV"`, `"NVIDIA"`, `"Apple M2"`). Construction fails, naming the
    /// adapters present, when nothing matches.
    Named(String),
}

impl HeadlessAdapter {
    /// Environment variable that overrides the default choice with a
    /// [`Named`](Self::Named) match, e.g. `LUMINA_ADAPTER=RADV`.
    pub const ENV: &'static str = "LUMINA_ADAPTER";

    /// [`Named`](Self::Named) from [`ENV`](Self::ENV) when it is set and
    /// non-empty, otherwise [`Primary`](Self::Primary).
    pub fn from_env() -> Self {
        Self::from_env_value(std::env::var(Self::ENV).ok().as_deref())
    }

    /// [`from_env`](Self::from_env) applied to an explicit value of
    /// [`ENV`](Self::ENV): a non-blank value names the adapter, anything
    /// else means [`Primary`](Self::Primary).
    pub fn from_env_value(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some(name) if !name.is_empty() => Self::Named(name.to_owned()),
            _ => Self::Primary,
        }
    }
}

/// Configuration for headless rendering.
#[derive(Debug, Clone)]
pub struct HeadlessConfig {
    /// Width in pixels
    pub width: u32,
    /// Height in pixels
    pub height: u32,
    /// Which GPU to render on. Defaults to [`HeadlessAdapter::from_env`].
    pub adapter: HeadlessAdapter,
    /// Texture format (default: Rgba8UnormSrgb)
    pub format: wgpu::TextureFormat,
    /// Enable high-level text API
    pub with_text: bool,
    /// Enable vibrant (backdrop-adaptive) text pipeline
    pub with_vibrant_text: bool,
    /// Compose into an `Rgba16Float` scene and resolve it (bloom, tone
    /// mapping) on readback for a display of this encoding, the way the
    /// windowed renderer presents.
    #[cfg(feature = "hdr")]
    pub hdr: Option<crate::api::DisplayEncoding>,
}

impl Default for HeadlessConfig {
    fn default() -> Self {
        Self {
            width: 800,
            height: 600,
            adapter: HeadlessAdapter::from_env(),
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            with_text: false,
            with_vibrant_text: false,
            #[cfg(feature = "hdr")]
            hdr: None,
        }
    }
}

impl HeadlessConfig {
    /// Creates a new configuration with the given dimensions.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            ..Default::default()
        }
    }

    /// Pins the GPU this context renders on.
    pub fn adapter(mut self, adapter: HeadlessAdapter) -> Self {
        self.adapter = adapter;
        self
    }

    /// Renders on a CPU/software adapter when one exists
    /// ([`HeadlessAdapter::Software`]).
    pub fn software(self) -> Self {
        self.adapter(HeadlessAdapter::Software)
    }

    /// Renders the way the windowed [`Renderer`](crate::Renderer) does under
    /// the `hdr` feature: the scene composes into an `Rgba16Float`
    /// intermediate, and [`read_pixels`](HeadlessContext::read_pixels)
    /// resolves it — bloom, then tone mapping — to an sRGB display target.
    /// Configure both through
    /// [`hdr_resolve_mut`](HeadlessContext::hdr_resolve_mut).
    #[cfg(feature = "hdr")]
    pub fn hdr(mut self) -> Self {
        self.hdr = Some(crate::api::DisplayEncoding::Srgb);
        self.format = wgpu::TextureFormat::Rgba16Float;
        self
    }

    /// Like [`hdr`](Self::hdr), but resolves for an HDR10 display: readback
    /// returns the PQ-encoded BT.2020 signal the tonemap pass writes, held at
    /// 8 bits per channel, so goldens picture the code values a `Rgb10a2Unorm`
    /// surface would carry.
    #[cfg(feature = "hdr")]
    pub fn hdr10(mut self) -> Self {
        self.hdr = Some(crate::api::DisplayEncoding::Bt2100Pq);
        self.format = wgpu::TextureFormat::Rgba16Float;
        self
    }

    /// Sets the texture format.
    pub fn format(mut self, format: wgpu::TextureFormat) -> Self {
        self.format = format;
        self
    }

    /// Enables the high-level text API.
    ///
    /// When enabled, you can use `ctx.compositor_mut().text("Hello").at(x, y).queue()`
    /// and text will be rendered automatically.
    ///
    /// Requires the `text` feature.
    pub fn with_text(mut self) -> Self {
        self.with_text = true;
        self
    }

    /// Enables vibrant (backdrop-adaptive) text rendering.
    ///
    /// This also enables the standard text API. Vibrant text adapts its color
    /// based on the background luminance, similar to Apple's vibrancy effects.
    pub fn with_vibrant_text(mut self) -> Self {
        self.with_text = true;
        self.with_vibrant_text = true;
        self
    }
}

/// Errors that can occur during headless rendering.
#[derive(Debug, thiserror::Error)]
pub enum HeadlessError {
    /// No GPU adapter is available at all
    #[error("no GPU adapter is available")]
    AdapterRequest,
    /// No adapter name contains the requested text
    #[error("no GPU adapter named like {requested:?}; available: {available:?}")]
    AdapterNotFound {
        /// The [`HeadlessAdapter::Named`] text that matched nothing
        requested: String,
        /// Names of every adapter that was enumerated
        available: Vec<String>,
    },
    /// Failed to request a device
    #[error("failed to request device: {0}")]
    DeviceRequest(#[from] wgpu::RequestDeviceError),
    /// I/O error (e.g., saving PNG)
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Image encoding error
    #[error("image error: {0}")]
    ImageError(String),
    /// Compositor error
    #[error("compositor error: {0}")]
    Compositor(#[from] crate::compositor::CompositorError),
    /// GPU readback error
    #[error("GPU readback error: {0}")]
    GpuError(String),
}

/// Picks the adapter for `pin` from everything the instance can enumerate.
///
/// Enumeration is what makes the choice deterministic: `request_adapter`
/// answers a power-preference query with whichever adapter the driver lists
/// first, and on a machine with two GPUs that has swapped between runs. With
/// nothing enumerated (some browsers), the windowed renderer's own
/// high-performance request is the fallback.
async fn select_adapter(
    instance: &wgpu::Instance,
    pin: &HeadlessAdapter,
) -> Result<wgpu::Adapter, HeadlessError> {
    let mut adapters = instance.enumerate_adapters(wgpu::Backends::all()).await;
    if adapters.is_empty() {
        return instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|_| HeadlessError::AdapterRequest);
    }

    if let HeadlessAdapter::Named(wanted) = pin {
        let needle = wanted.to_lowercase();
        let available: Vec<String> = adapters.iter().map(|a| a.get_info().name).collect();
        adapters.retain(|a| a.get_info().name.to_lowercase().contains(&needle));
        if adapters.is_empty() {
            return Err(HeadlessError::AdapterNotFound {
                requested: wanted.clone(),
                available,
            });
        }
    }

    let prefer_software = *pin == HeadlessAdapter::Software;
    adapters.sort_by_cached_key(|a| adapter_rank(&a.get_info(), prefer_software));
    adapters
        .into_iter()
        .next()
        .ok_or(HeadlessError::AdapterRequest)
}

/// Sort key for adapter selection: lower is better. The backend comes first so
/// an OpenGL view of a GPU never outranks its Vulkan/Metal/DX12 one, then the
/// device class, then the name as a stable tie-break between equal GPUs.
fn adapter_rank(info: &wgpu::AdapterInfo, prefer_software: bool) -> (u8, u8, String) {
    use wgpu::{Backend, DeviceType};
    let backend = match info.backend {
        Backend::Vulkan | Backend::Metal | Backend::Dx12 | Backend::BrowserWebGpu => 0,
        Backend::Gl => 1,
        _ => 2,
    };
    let device = match (info.device_type, prefer_software) {
        (DeviceType::Cpu, true) => 0,
        (DeviceType::DiscreteGpu, _) => 1,
        (DeviceType::IntegratedGpu, _) => 2,
        (DeviceType::VirtualGpu, _) => 3,
        (DeviceType::Cpu, false) => 4,
        (DeviceType::Other, _) => 5,
    };
    (backend, device, info.name.clone())
}

/// Headless rendering context for GPU rendering without a window.
///
/// Uses [`Compositor`] internally for all rendering, ensuring consistent
/// behavior between headless tests and windowed applications.
///
/// # Example
///
/// ```ignore
/// let config = HeadlessConfig::new(400, 300);
/// let mut ctx = pollster::block_on(HeadlessContext::new(config))?;
///
/// // Use compositor_mut() for Quad::to_instance()
/// let quad = Quad::new()
///     .at(100.0, 75.0)
///     .size(200.0, 150.0)
///     .color(Color::RED)
///     .shadow(8.0, Color::BLACK.with_alpha(0.3), [4.0, 4.0])
///     .to_instance(ctx.compositor_mut());
///
/// ctx.render(&[quad], wgpu::Color::WHITE);
/// let pixels = ctx.read_pixels();
/// ```
pub struct HeadlessContext {
    adapter_info: wgpu::AdapterInfo,
    device: std::sync::Arc<wgpu::Device>,
    queue: std::sync::Arc<wgpu::Queue>,
    compositor: Compositor,
    textures: TextureManager,
    render_target: RenderTarget,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    /// Interaction state for ViewTree rendering
    interaction_state: InteractionContext,
    /// The display side of [`HeadlessConfig::hdr`]: where readback resolves
    /// the `Rgba16Float` scene to.
    #[cfg(feature = "hdr")]
    hdr: Option<HdrDisplay>,
}

/// A display target and the stage that resolves the HDR scene into it: an
/// sRGB texture for an SDR display, a raw UNORM texture holding the PQ signal
/// for HDR10.
#[cfg(feature = "hdr")]
struct HdrDisplay {
    target: RenderTarget,
    /// Readback borrows the context immutably (it is a query, not a render),
    /// while resolving lazily builds the bloom chain.
    resolve: std::cell::RefCell<crate::backend::HdrResolve>,
}

impl HeadlessContext {
    /// Creates a new headless rendering context.
    ///
    /// This is an async operation because wgpu device creation is async.
    /// Use `pollster::block_on` in tests.
    pub async fn new(config: HeadlessConfig) -> Result<Self, HeadlessError> {
        tracing::info!(
            width = config.width,
            height = config.height,
            "Creating headless context"
        );
        // Create instance - use all backends to maximize compatibility
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());

        let adapter = select_adapter(&instance, &config.adapter).await?;
        let adapter_info = adapter.get_info();
        tracing::info!(
            name = %adapter_info.name,
            backend = ?adapter_info.backend,
            device_type = ?adapter_info.device_type,
            driver = %adapter_info.driver,
            driver_info = %adapter_info.driver_info,
            pin = ?config.adapter,
            "Headless adapter"
        );

        // Request device
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Headless Device"),
                required_features: wgpu::Features::empty(),
                required_limits: super::device_limits(&adapter),
                memory_hints: wgpu::MemoryHints::default(),
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            })
            .await?;

        // Wrap in Arc for shared ownership (compositor needs them for text rendering)
        let device = std::sync::Arc::new(device);
        let queue = std::sync::Arc::new(queue);

        // Create render target for readback
        let render_target = RenderTarget::new(
            &device,
            config.width,
            config.height,
            config.format,
            Some("Headless Render Target"),
        );

        // Create compositor - this handles all rendering
        let mut builder = CompositorBuilder::new().size(config.width, config.height);

        if config.with_text {
            builder = builder.with_text();
        }

        if config.with_vibrant_text {
            use crate::backend::pipelines::{Pipeline, PipelineSet};
            builder = builder.prewarm(PipelineSet::standard().with(Pipeline::VibrantText));
        }

        let compositor = builder.build(device.clone(), queue.clone(), config.format)?;
        let textures = TextureManager::new(&device);
        tracing::debug!(
            width = config.width,
            height = config.height,
            "Headless TextureManager created"
        );

        #[cfg(feature = "hdr")]
        let hdr = config.hdr.map(|encoding| {
            let display = crate::api::DisplayTarget::new(encoding);
            let display_format = match encoding {
                crate::api::DisplayEncoding::Bt2100Pq => wgpu::TextureFormat::Rgba8Unorm,
                _ => wgpu::TextureFormat::Rgba8UnormSrgb,
            };
            HdrDisplay {
                target: RenderTarget::new(
                    &device,
                    config.width,
                    config.height,
                    display_format,
                    Some("Headless HDR Display Target"),
                ),
                resolve: std::cell::RefCell::new(crate::backend::HdrResolve::new(
                    &device,
                    display_format,
                    display,
                    crate::api::HdrConfig::default(),
                )),
            }
        });

        Ok(Self {
            adapter_info,
            device,
            queue,
            compositor,
            textures,
            render_target,
            width: config.width,
            height: config.height,
            format: config.format,
            interaction_state: InteractionContext::new(),
            #[cfg(feature = "hdr")]
            hdr,
        })
    }

    /// The HDR resolve stage of an [`hdr`](HeadlessConfig::hdr) context, for
    /// setting its tone mapping and bloom; `None` for an SDR context.
    #[cfg(feature = "hdr")]
    pub fn hdr_resolve_mut(&mut self) -> Option<&mut crate::backend::HdrResolve> {
        self.hdr.as_mut().map(|hdr| hdr.resolve.get_mut())
    }

    /// The GPU this context renders on, as pinned by
    /// [`HeadlessConfig::adapter`].
    #[inline]
    pub fn adapter_info(&self) -> &wgpu::AdapterInfo {
        &self.adapter_info
    }

    /// Returns a mutable reference to the compositor.
    ///
    /// Use this for `Quad::to_instance()` which needs compositor access
    /// for material registration.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let quad = Quad::new()
    ///     .at(100.0, 100.0)
    ///     .size(200.0, 150.0)
    ///     .shadow(8.0, Color::BLACK.with_alpha(0.3), [4.0, 4.0])
    ///     .to_instance(ctx.compositor_mut());
    /// ```
    #[inline]
    pub fn compositor_mut(&mut self) -> &mut Compositor {
        &mut self.compositor
    }

    /// Returns a reference to the compositor.
    #[inline]
    pub fn compositor(&self) -> &Compositor {
        &self.compositor
    }

    /// Renders quad instances to the internal render target.
    ///
    /// Materials are handled automatically - just use `Quad::to_instance(ctx.compositor_mut())`
    /// when creating instances.
    pub fn render(&mut self, instances: &[QuadInstance], clear_color: wgpu::Color) {
        self.render_at_time(instances, clear_color, 0.0);
    }

    /// Renders quad instances with a specific time value for animations.
    pub fn render_at_time(
        &mut self,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
        time: f32,
    ) {
        use crate::Color;

        #[cfg(feature = "profiler")]
        {
            let frame_number = self.compositor.frame_number;
            self.compositor.profiler.begin_frame(frame_number);
        }

        let clear = Some(Color::linear(
            clear_color.r as f32,
            clear_color.g as f32,
            clear_color.b as f32,
            clear_color.a as f32,
        ));

        // Use compositor's render_to_view which handles everything
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Render Encoder"),
            });

        #[cfg(feature = "profiler")]
        let render_start = web_time::Instant::now();

        if let Err(e) = self.compositor.render_to_view(
            &mut encoder,
            &self.render_target.view,
            instances,
            clear,
            time,
            Some(&self.textures),
        ) {
            tracing::error!(error = %e, "Headless render failed");
        }

        #[cfg(feature = "profiler")]
        self.compositor
            .profiler
            .record_phase("render", render_start.elapsed());
        #[cfg(feature = "profiler")]
        let submit_start = web_time::Instant::now();

        self.queue.submit(std::iter::once(encoder.finish()));

        #[cfg(feature = "profiler")]
        {
            self.compositor
                .profiler
                .record_phase("submit", submit_start.elapsed());
            let stats = self.compositor.render_stats();
            let snapshot = crate::compositor::FrameSnapshot {
                #[cfg(feature = "gpu-profiler")]
                gpu_timing: self.compositor.gpu_frame_timing(),
                quad_count: stats.quad_count.max(instances.len() as u32),
                text_region_count: stats.text_region_count,
                draw_call_count: stats.draw_call_count.max(1),
                render_target_count: stats.render_target_count.max(1),
                delta_upload: self.compositor.delta_upload_stats(),
                #[cfg(feature = "text")]
                text_cache: Some(self.compositor.text_cache_stats()),
                damage_region_count: 0,
                damage_area_fraction: 1.0,
            };
            self.compositor.profiler.end_frame(snapshot);
        }
    }

    /// Reads back pixels from the render target as RGBA bytes.
    ///
    /// Returns a Vec with `width * height * 4` bytes (RGBA).
    pub fn read_pixels(&self) -> Result<Vec<u8>, HeadlessError> {
        let readback = TextureReadback::new(&self.device, self.width, self.height);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Readback Encoder"),
            });

        #[cfg(feature = "hdr")]
        let presented = match &self.hdr {
            Some(hdr) => {
                hdr.resolve.borrow_mut().encode(
                    &mut encoder,
                    &self.device,
                    &self.render_target,
                    &hdr.target.view,
                );
                &hdr.target.texture
            }
            None => &self.render_target.texture,
        };
        #[cfg(not(feature = "hdr"))]
        let presented = &self.render_target.texture;

        readback.copy_texture_to_buffer(&mut encoder, presented);
        self.queue.submit(std::iter::once(encoder.finish()));

        readback
            .read_pixels_blocking(&self.device)
            .map_err(|e| HeadlessError::GpuError(e.to_string()))
    }

    /// Saves the current render target to a PNG file.
    pub fn save_png(&self, path: &str) -> Result<(), HeadlessError> {
        let pixels = self.read_pixels()?;
        image::save_buffer(
            path,
            &pixels,
            self.width,
            self.height,
            image::ColorType::Rgba8,
        )
        .map_err(|e| HeadlessError::ImageError(e.to_string()))
    }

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
    /// ctx.save_animation(
    ///     "/tmp/spring_anim",
    ///     "spring",
    ///     60,
    ///     30.0,
    ///     wgpu::Color::WHITE,
    ///     |frame, time| {
    ///         let x = 100.0 + spring_position(time) * 200.0;
    ///         vec![Quad::new().at(x, 100.0).size(50.0, 50.0).color(Color::RED)
    ///             .to_raw_instance()]
    ///     },
    /// )?;
    /// ```
    pub fn save_animation<F>(
        &mut self,
        output_dir: impl AsRef<Path>,
        name: &str,
        frame_count: usize,
        fps: f32,
        clear_color: wgpu::Color,
        mut frame_fn: F,
    ) -> Result<Vec<PathBuf>, HeadlessError>
    where
        F: FnMut(usize, f32) -> Vec<QuadInstance>,
    {
        let dir = output_dir.as_ref();
        std::fs::create_dir_all(dir)?;

        let dt = 1.0 / fps;
        let mut paths = Vec::with_capacity(frame_count);

        for frame in 0..frame_count {
            let time = frame as f32 * dt;
            let instances = frame_fn(frame, time);

            self.render_at_time(&instances, clear_color, time);

            let path = dir.join(format!("{name}_{frame:03}.png"));
            image::save_buffer(
                &path,
                &self.read_pixels()?,
                self.width,
                self.height,
                image::ColorType::Rgba8,
            )
            .map_err(|e| HeadlessError::ImageError(e.to_string()))?;

            paths.push(path);
        }

        Ok(paths)
    }

    /// Renders a ViewTree animation sequence, advancing interaction state each frame.
    ///
    /// Each frame advances the internal `InteractionContext` by `1/fps` seconds,
    /// which ticks spring animations, hover transitions, etc. The ViewTree is rendered
    /// using the Frame API path for full fidelity.
    ///
    /// # Arguments
    /// * `output_dir` - Directory to save frames in (created if it doesn't exist)
    /// * `name` - Base name for frame files
    /// * `tree` - The ViewTree to render (should have animations in progress)
    /// * `frame_count` - Number of frames to render
    /// * `fps` - Frames per second (determines animation time step)
    /// * `clear_color` - Background clear color
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Set up a hover state to trigger spring animation
    /// ctx.interaction_state_mut().set_hovered(some_node_id);
    ///
    /// // Dump 60 frames at 30fps (2 seconds of animation)
    /// let frames = ctx.save_view_tree_animation(
    ///     "/tmp/hover_anim",
    ///     "hover",
    ///     &tree,
    ///     60,
    ///     30.0,
    ///     wgpu::Color::WHITE,
    /// )?;
    /// ```
    #[cfg(feature = "text")]
    pub fn save_view_tree_animation(
        &mut self,
        output_dir: impl AsRef<Path>,
        name: &str,
        tree: &ViewTree,
        frame_count: usize,
        fps: f32,
        clear_color: wgpu::Color,
    ) -> Result<Vec<PathBuf>, HeadlessError> {
        let dir = output_dir.as_ref();
        std::fs::create_dir_all(dir)?;

        let dt = 1.0 / fps;
        let mut paths = Vec::with_capacity(frame_count);

        for frame in 0..frame_count {
            // Advance animation state
            self.interaction_state.update_animations(dt);

            // Render using the Frame API path for full fidelity
            let pixels = self.render_frame_api_path(&[tree], &[], clear_color)?;

            let path = dir.join(format!("{name}_{frame:03}.png"));
            image::save_buffer(
                &path,
                &pixels,
                self.width,
                self.height,
                image::ColorType::Rgba8,
            )
            .map_err(|e| HeadlessError::ImageError(e.to_string()))?;

            paths.push(path);
        }

        Ok(paths)
    }

    /// Returns a mutable reference to the interaction state.
    ///
    /// Use this to set hover/press/focus states before calling
    /// [`save_view_tree_animation`](Self::save_view_tree_animation).
    pub fn interaction_state_mut(&mut self) -> &mut InteractionContext {
        &mut self.interaction_state
    }

    /// Returns a reference to the interaction state.
    pub fn interaction_state(&self) -> &InteractionContext {
        &self.interaction_state
    }

    /// Returns a reference to the device.
    #[inline]
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Returns the device as an Arc for sharing.
    #[inline]
    pub fn device_arc(&self) -> std::sync::Arc<wgpu::Device> {
        self.device.clone()
    }

    /// Returns a reference to the queue.
    #[inline]
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Returns the queue as an Arc for sharing.
    #[inline]
    pub fn queue_arc(&self) -> std::sync::Arc<wgpu::Queue> {
        self.queue.clone()
    }

    /// Returns the render target dimensions.
    #[inline]
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Returns a reference to the render target.
    #[inline]
    pub fn render_target(&self) -> &RenderTarget {
        &self.render_target
    }

    /// Returns the texture format.
    #[inline]
    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Returns the texture bind group layout for creating texture bind groups.
    ///
    /// Use this when loading textures via [`TextureManager`](crate::TextureManager).
    #[inline]
    pub fn texture_bind_group_layout(&self) -> Option<&wgpu::BindGroupLayout> {
        self.compositor.texture_bind_group_layout()
    }

    /// Returns a reference to the texture manager.
    ///
    /// Use this for passing textures to rendering methods or inspecting
    /// loaded textures.
    pub fn textures(&self) -> &TextureManager {
        &self.textures
    }

    /// Loads an SVG image as a GPU texture.
    ///
    /// Rasterizes the SVG at the given `width` × `height` (logical pixels),
    /// scaled by `scale_factor` for HiDPI. Returns a [`TextureId`] for use
    /// in materials and template rendering.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let icon_id = ctx.load_svg_texture(svg_bytes, 16, 16, 2.0, Some("icon"))?
    ///     .expect("SVG rasterization failed");
    /// ```
    #[cfg(feature = "svg")]
    pub fn load_svg_texture(
        &mut self,
        svg_data: &[u8],
        width: u32,
        height: u32,
        scale_factor: f32,
        label: Option<&str>,
    ) -> Option<Result<crate::api::TextureId, crate::backend::textures::TextureError>> {
        tracing::debug!(
            width,
            height,
            scale_factor,
            label,
            "HeadlessContext loading SVG texture"
        );
        let layout = self.compositor.texture_bind_group_layout()?;
        Some(self.textures.load_svg(
            &self.device,
            &self.queue,
            layout,
            svg_data,
            width,
            height,
            scale_factor,
            label,
        ))
    }

    /// Rasterizes every [`View::svg_image`](crate::View::svg_image) in the
    /// tree at its laid-out physical size (`laid-out size × scale`) and
    /// writes the textures into the views' styles.
    ///
    /// Call after the tree is laid out, before rendering it. The headless
    /// counterpart of `Renderer::resolve_svg_images`, so golden tests render
    /// the same crisp images as the live app. Views whose SVG fails to parse
    /// are skipped with a warning and render no image.
    #[cfg(feature = "svg")]
    pub fn resolve_svg_images(&mut self, tree: &mut crate::layout::ViewTree, scale: f32) {
        let requests = tree.collect_svg_image_requests(scale);
        if !requests.is_empty()
            && let Some(layout) = self.compositor.texture_bind_group_layout()
        {
            let mut resolved = std::collections::HashMap::new();
            for request in requests {
                match self.textures.load_svg_cached(
                    &self.device,
                    &self.queue,
                    layout,
                    &request.source.data,
                    request.source.hash,
                    request.width,
                    request.height,
                ) {
                    Ok(id) => {
                        resolved.insert(request.view_id, id);
                    }
                    Err(e) => tracing::warn!("SVG image rasterization failed: {e}"),
                }
            }
            tree.apply_svg_textures(&resolved);
        }
        self.textures.finish_svg_resolve();
    }

    /// Clears the render target to a solid color.
    pub fn clear(&mut self, color: wgpu::Color) {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Clear Encoder"),
            });

        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Headless Clear Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.render_target.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }

        self.queue.submit(std::iter::once(encoder.finish()));
    }

    // =========================================================================
    // ViewTree rendering methods (for RTT testing)
    // =========================================================================

    /// Renders a single ViewTree with automatic RTT handling.
    ///
    /// If the tree has a RenderTransform with non-identity scale or opacity,
    /// it will be rendered to an offscreen texture first, then composited.
    ///
    /// Returns the rendered pixels as RGBA bytes.
    #[cfg(feature = "text")]
    pub fn render_view_tree(
        &mut self,
        tree: &ViewTree,
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, HeadlessError> {
        self.render_view_trees(&[tree], clear_color)
    }

    /// Renders multiple ViewTrees with automatic RTT handling.
    ///
    /// Trees are rendered in order, with RTT applied to any tree that has
    /// a non-identity RenderTransform.
    ///
    /// Returns the rendered pixels as RGBA bytes.
    #[cfg(feature = "text")]
    pub fn render_view_trees(
        &mut self,
        trees: &[&ViewTree],
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, HeadlessError> {
        self.render_mixed(trees, &[], &[], clear_color)
    }

    /// Renders ViewTrees and Quads with proper z-ordering.
    ///
    /// - `bg_trees`: ViewTrees to render first (background)
    /// - `quads`: Individual quads (e.g., scrims)
    /// - `fg_trees`: ViewTrees to render last (foreground, e.g., modals)
    ///
    /// RTT is automatically applied to trees with non-identity transforms.
    ///
    /// Returns the rendered pixels as RGBA bytes.
    #[cfg(feature = "text")]
    pub fn render_mixed(
        &mut self,
        bg_trees: &[&ViewTree],
        quads: &[crate::api::Quad],
        fg_trees: &[&ViewTree],
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, HeadlessError> {
        use crate::Color;

        let clear = Some(Color::linear(
            clear_color.r as f32,
            clear_color.g as f32,
            clear_color.b as f32,
            clear_color.a as f32,
        ));

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless ViewTree Render Encoder"),
            });

        // Collect all quads and RTT composites
        let mut all_quads: Vec<QuadInstance> = Vec::new();
        let mut rtt_composites: Vec<RttComposite> = Vec::new();

        // Process background trees
        for tree in bg_trees {
            self.process_tree_for_render(tree, &mut encoder, &mut all_quads, &mut rtt_composites);
        }

        // Add explicit quads
        for quad in quads {
            all_quads.push(quad.to_instance(&mut self.compositor));
        }

        // Process foreground trees
        for tree in fg_trees {
            self.process_tree_for_render(tree, &mut encoder, &mut all_quads, &mut rtt_composites);
        }

        // Render everything
        if let Err(e) = self.compositor.render_to_view_with_rtt(
            &mut encoder,
            &self.render_target.view,
            &all_quads,
            &rtt_composites,
            clear,
            0.0,
            Some(&self.textures),
        ) {
            tracing::error!(error = %e, "Headless ViewTree render failed");
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        self.read_pixels()
    }

    /// Internal helper to process a ViewTree for rendering.
    ///
    /// If the tree needs RTT, renders to texture and adds a composite.
    /// Otherwise, extracts quads directly.
    #[cfg(feature = "text")]
    fn process_tree_for_render(
        &mut self,
        tree: &ViewTree,
        encoder: &mut wgpu::CommandEncoder,
        quads: &mut Vec<QuadInstance>,
        rtt_composites: &mut Vec<RttComposite>,
    ) {
        // Get bounds - use cached bounds or default to viewport size
        let bounds = tree
            .cached_bounds()
            .unwrap_or_else(|| Rect::new(0.0, 0.0, self.width as f32, self.height as f32));

        if tree.needs_rtt() {
            // Get transform (guaranteed to exist since needs_rtt() is true)
            let Some(transform) = tree.transform() else {
                // Fallback to direct rendering if transform is missing
                let (direct_quads, text) = tree.generate_render_data();
                for quad in direct_quads {
                    quads.push(quad.to_instance(&mut self.compositor));
                }
                self.compositor.queue_positioned_text(text);
                return;
            };

            // Render to texture, then composite
            let (ut_quads, ut_text) = tree.generate_render_data_untransformed();

            // Render to offscreen texture
            match self.compositor.render_quads_and_text_to_texture(
                &self.device,
                &self.queue,
                encoder,
                &ut_quads,
                &ut_text,
                bounds,
            ) {
                Ok(target_index) => {
                    // Calculate destination rect with transform applied
                    let dest = transform.apply_to_bounds(bounds);

                    // Get max z from the quads for proper layering
                    let base_z = ut_quads
                        .iter()
                        .map(|q| q.position[2])
                        .fold(0.0_f32, |a, b| a.max(b));

                    rtt_composites.push(RttComposite {
                        target_index,
                        dest_rect: [dest.x, dest.y, dest.width, dest.height],
                        opacity: transform.opacity,
                        corner_radii: [0.0; 4], // No corner rounding for RTT
                        z_index: base_z,
                        content_size: [bounds.width, bounds.height],
                    });
                }
                Err(e) => {
                    tracing::error!(error = %e, "Failed to render ViewTree to texture");
                    // Fallback: render directly
                    let (direct_quads, _) = tree.generate_render_data();
                    for quad in direct_quads {
                        quads.push(quad.to_instance(&mut self.compositor));
                    }
                }
            }
        } else {
            // Direct rendering - convert Quads to QuadInstances
            let (tree_quads, text) = tree.generate_render_data();
            self.compositor.queue_positioned_text(text);
            for quad in tree_quads {
                quads.push(quad.to_instance(&mut self.compositor));
            }
        }
    }

    /// Renders multiple ViewTrees using the same code path as Frame API.
    ///
    /// This method mimics the accumulating `frame().animated_view_tree().present()`
    /// path from the Renderer, which uses:
    /// - `generate_animated_render_data_untransformed()` for RTT trees
    /// - `render_with_auto_backdrop()` for final compositing
    ///
    /// Use this for testing the Frame API rendering path in a headless context.
    ///
    /// # Arguments
    /// * `trees` - ViewTrees to render in order (z-order determined by tree order for equal z)
    /// * `extra_quads` - Additional quads to render (e.g., scrim overlays)
    /// * `clear_color` - Background color
    ///
    /// # Returns
    /// Rendered pixels as RGBA bytes.
    #[cfg(feature = "text")]
    pub fn render_frame_api_path(
        &mut self,
        trees: &[&ViewTree],
        extra_quads: &[crate::api::Quad],
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, HeadlessError> {
        use crate::compositor::AutoBackdropRequest;

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Frame API Path Encoder"),
            });

        // Collect quads and RTT composites like Frame API does
        let mut all_quads: Vec<crate::api::Quad> = Vec::new();
        let mut rtt_composites: Vec<RttComposite> = Vec::new();

        // Process each tree like the accumulating animated_view_tree does
        for tree in trees.iter() {
            if tree.needs_rtt() {
                // RTT path - matches Frame::animated_view_tree
                let bounds = tree
                    .cached_bounds()
                    .unwrap_or_else(|| Rect::new(0.0, 0.0, self.width as f32, self.height as f32));
                let transform = tree.transform().cloned().unwrap_or_default();

                // Use animated version like Frame API with external interaction state
                let (quads, text) =
                    tree.generate_animated_render_data_untransformed(&self.interaction_state);

                // Calculate base z-index
                let base_z = quads
                    .iter()
                    .map(|q| q.position[2])
                    .min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
                    .unwrap_or(0.0);

                // Render to offscreen texture
                match self.compositor.render_quads_and_text_to_texture(
                    &self.device,
                    &self.queue,
                    &mut encoder,
                    &quads,
                    &text,
                    bounds,
                ) {
                    Ok(target_index) => {
                        let dest = transform.apply_to_bounds(bounds);
                        rtt_composites.push(RttComposite {
                            target_index,
                            dest_rect: [dest.x, dest.y, dest.width, dest.height],
                            opacity: transform.opacity,
                            corner_radii: [0.0; 4],
                            z_index: base_z,
                            content_size: [bounds.width, bounds.height],
                        });
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "Failed to render ViewTree to texture");
                        // Fallback: add quads directly
                        let (direct_quads, text) =
                            tree.generate_animated_render_data(&self.interaction_state);
                        all_quads.extend(direct_quads);
                        self.compositor.queue_positioned_text(text);
                    }
                }
            } else {
                // Direct rendering path - matches Frame API non-RTT path
                let (quads, text) = tree.generate_animated_render_data(&self.interaction_state);
                self.compositor.queue_positioned_text(text);
                all_quads.extend(quads);
            }
        }

        // Add extra quads (like scrim overlays)
        all_quads.extend_from_slice(extra_quads);

        // Render using auto_backdrop like Frame::present does
        let rtt_refs = if rtt_composites.is_empty() {
            None
        } else {
            Some(rtt_composites.as_slice())
        };

        if let Err(e) = self.compositor.render_with_auto_backdrop(
            &self.device,
            &self.queue,
            AutoBackdropRequest {
                encoder: &mut encoder,
                output: &self.render_target.view,
                quads: &all_quads,
                clear_color,
                time: 0.0,
                texture: None,
                textures: Some(&self.textures),
                cursor: None,
                rtt_composites: rtt_refs,
                foreign_composites: None,
            },
        ) {
            tracing::error!(error = %e, "Headless Frame API path render failed");
        }

        // Reset RTT targets for next frame (like Frame::present does)
        self.compositor.reset_view_tree_targets();

        self.queue.submit(std::iter::once(encoder.finish()));
        self.read_pixels()
    }

    /// Renders a ViewTree using the clipped rendering path.
    ///
    /// Unlike [`render_view_tree`](Self::render_view_tree) which uses the flat
    /// `render_to_view_with_rtt` / `render_with_auto_backdrop` path, this method
    /// uses [`Compositor::render_clipped_quads`] which processes
    /// Renders pre-built [`ClippedQuadGroup`](crate::layout::ClippedQuadGroup)s
    /// through the clipped rendering pipeline.
    ///
    /// Unlike [`render`](Self::render) which uses the simple z-sorted path,
    /// this exercises the phased quad → text → edit-decoration pipeline used
    /// by lumina-ui. Text must be queued via `compositor_mut().queue_positioned_text()`
    /// before calling this.
    ///
    /// Returns rendered pixels as RGBA bytes.
    pub fn render_clipped_groups(
        &mut self,
        groups: &[crate::layout::ClippedQuadGroup],
        clear_color: wgpu::Color,
    ) -> Vec<u8> {
        let clear = crate::api::Color::linear(
            clear_color.r as f32,
            clear_color.g as f32,
            clear_color.b as f32,
            clear_color.a as f32,
        );

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Clipped Groups Render Encoder"),
            });

        if let Err(e) = self.compositor.render_clipped_quads(
            &mut encoder,
            &self.render_target.view,
            groups,
            Some(clear),
            0.0,
            None,
            0,
            &[],
            &[],
            &[],   // this entry point takes raw groups, never a screen transition
            false, // headless: no content-layer caching, nothing may validate
        ) {
            tracing::error!(error = %e, "Headless clipped groups render failed");
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        self.read_pixels().unwrap_or_default()
    }

    /// Renders a [`ViewTree`](crate::layout::ViewTree) through the clipped
    /// rendering pipeline, generating
    /// [`ClippedQuadGroup`](crate::layout::ClippedQuadGroup)s with per-group
    /// scissor rects and stencil clipping.
    ///
    /// Overlay layers are handled by generating a separate `ClippedQuadGroup` per
    /// overlay (with `overlay_index` set), matching the pattern used by
    /// `Renderer::Frame::render_overlay_groups`. This ensures overlay backgrounds
    /// occlude main-tree text in the phased rendering pipeline.
    ///
    /// Use this method in golden tests that need to verify overlay z-ordering
    /// through the clipped code path.
    ///
    /// # Arguments
    /// * `tree` - The ViewTree to render (may contain overlay layers)
    /// * `clear_color` - Background clear color
    ///
    /// # Returns
    /// Rendered pixels as RGBA bytes.
    #[cfg(feature = "text")]
    pub fn render_clipped_view_tree(
        &mut self,
        tree: &ViewTree,
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, HeadlessError> {
        use crate::Color;
        use crate::api::{Quad, Style};
        use crate::layout::{ClippedQuadGroup, LayerTransform};

        const OVERLAY_Z_OFFSET: f32 = 1000.0;

        let clear = Some(Color::linear(
            clear_color.r as f32,
            clear_color.g as f32,
            clear_color.b as f32,
            clear_color.a as f32,
        ));

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Clipped ViewTree Render Encoder"),
            });

        // 1. Generate the main tree's clipped quad groups + text in one walk.
        //    Headless has no scroll content-layer cache, so a
        //    `cache_scroll_content` container's quads render inline like any
        //    other clipped group rather than waiting for a blit that never
        //    comes — the same routing overlay trees get.
        let mut scene = tree.generate_clipped_scene_uncached(&self.interaction_state, 0.0);
        crate::layout::strip_all_scroll_keys(&mut scene);
        let mut groups = scene.quad_groups;
        self.compositor.queue_positioned_text(scene.text);
        let mut fade_layers: Vec<(crate::layout::FadeLayer, Option<usize>)> =
            scene.fade_layers.into_iter().map(|l| (l, None)).collect();

        // 3. Handle overlay layers with clipped scene generation
        //    (same approach as render_overlay_groups in renderer.rs)
        let viewport_w = self.width as f32;
        let viewport_h = self.height as f32;

        // Screen transition (clipped path): untransformed groups tagged with
        // `screen_layer`, plus where each screen's rendered image lands —
        // mirrors render_overlay_groups in renderer.rs, so goldens composite
        // transitions exactly as the windowed renderer does.
        let mut screen_composites: Vec<crate::compositor::ScreenComposite> = Vec::new();
        if let Some(st) = tree.screen_transition() {
            for layer in crate::layout::collect_screen_transition_layers(
                st,
                &self.interaction_state,
                (viewport_w, viewport_h),
            ) {
                let bounds = [
                    layer.bounds.x,
                    layer.bounds.y,
                    layer.bounds.width,
                    layer.bounds.height,
                ];
                screen_composites.push(crate::compositor::ScreenComposite {
                    layer: layer.layer,
                    content_key: (st.id(), st.content_generation()),
                    cacheable: layer.content_is_static,
                    bounds,
                    dest_rect: layer.transform.apply_rect(bounds),
                    opacity: layer.transform.opacity,
                });
                groups.extend(layer.groups);
                self.compositor.queue_positioned_text(layer.text);
            }
        }

        // Shared-element morphs (clipped path) — mirrors render_overlay_groups
        // in renderer.rs.
        if let Some(se) = tree.shared_transition() {
            let (se_groups, se_text) = crate::layout::collect_shared_element_clipped(se);
            groups.extend(se_groups);
            self.compositor.queue_positioned_text(se_text);
        }

        for (i, overlay) in tree.overlays().enumerate() {
            let base_z = OVERLAY_Z_OFFSET * (i + 1) as f32;

            let transition = overlay.current_transition();
            let (opacity, scale, offset_x, offset_y) =
                transition.interpolate(overlay.animation_progress);
            let scale_anchor = transition.scale_anchor;

            if opacity < 0.001 {
                continue;
            }

            // 3a. Backdrop quad (dim/blur) — own unclipped group
            if let Some(backdrop) = &overlay.backdrop {
                let mut backdrop_style = Style::new();

                if let Some(mut color) = backdrop.color {
                    color.a *= opacity;
                    backdrop_style = backdrop_style.background(color);
                }

                if backdrop.blur_radius > 0.0 {
                    let blur = backdrop.blur_radius * opacity;
                    backdrop_style = backdrop_style.backdrop(blur);
                }

                if backdrop.color.is_some() || backdrop.blur_radius > 0.0 {
                    let backdrop_quad = Quad::new()
                        .at(0.0, 0.0)
                        .z(base_z)
                        .size(viewport_w, viewport_h)
                        .with_style(backdrop_style);
                    groups.push(ClippedQuadGroup {
                        clip_rect: None,
                        clip_shapes: Vec::new(),
                        alpha_mask: None,
                        filter: None,
                        quads: vec![backdrop_quad],
                        overlay_index: Some(i),
                        screen_layer: None,
                        shared_element: false,
                        isolated_layer: None,
                        scroll_container_key: None,
                    });
                }
            }

            // 3b. Generate the overlay tree's clipped quads + text in one walk.
            let mut scene = overlay
                .tree
                .generate_clipped_scene_uncached(&self.interaction_state, 1.0);
            crate::layout::strip_all_scroll_keys(&mut scene);
            let content_groups = scene.quad_groups;
            let content_text = scene.text;

            let overlay_bounds = overlay
                .tree
                .cached_bounds()
                .unwrap_or(Rect::new(0.0, 0.0, viewport_w, viewport_h));
            let anchor_x = overlay_bounds.x + overlay_bounds.width * scale_anchor[0];
            let anchor_y = overlay_bounds.y + overlay_bounds.height * scale_anchor[1];

            let z_offset = base_z + 1.0;
            let xform = LayerTransform {
                scale: LayerTransform::uniform_scale(scale),
                anchor: [anchor_x, anchor_y],
                offset: [offset_x, offset_y],
                opacity,
                z_offset,
            };

            // 3c. Push each clipped group with overlay transforms applied
            for mut group in content_groups {
                for quad in &mut group.quads {
                    xform.apply_quad(quad);
                }
                xform.apply_clip(&mut group);
                group.overlay_index = Some(i);
                groups.push(group);
            }

            // 3d. Queue overlay text with transforms applied
            let offset_text: Vec<_> = content_text
                .into_iter()
                .map(|mut t| {
                    xform.apply_text(&mut t);
                    t
                })
                .collect();
            self.compositor.queue_positioned_text(offset_text);

            // 3e. Fade layers from the overlay's scene: the overlay transform
            // applies to the flattened content, except its opacity, which
            // multiplies into the layer's group fade (mirrors the renderer).
            for layer in scene.fade_layers {
                let content_xform = LayerTransform {
                    opacity: 1.0,
                    ..xform
                };
                let mut layer_quads = layer.quads;
                for quad in &mut layer_quads {
                    content_xform.apply_quad(quad);
                }
                let mut layer_text = layer.text;
                for text in &mut layer_text {
                    content_xform.apply_text(text);
                }
                if let Some(layer) = crate::layout::FadeLayer::from_content(
                    layer.key,
                    layer.opacity * opacity,
                    layer_quads,
                    layer_text,
                ) {
                    fade_layers.push((layer, Some(i)));
                }
            }
        }

        // 4. Flatten fading subtrees to pooled textures (blitted with group
        // opacity inside render_clipped_quads; overflow falls back into
        // `groups` premultiplied), then render all clipped groups.
        let fade_composites = self.compositor.prepare_fade_composites(
            &self.device,
            &self.queue,
            &mut encoder,
            fade_layers,
            &mut groups,
        );
        self.compositor.render_clipped_quads(
            &mut encoder,
            &self.render_target.view,
            &groups,
            clear,
            0.0,
            Some(&self.textures),
            0,   // headless: no caching (rebuild_counter always 0 = always miss)
            &[], // headless: no scroll container caching
            &fade_composites,
            &screen_composites,
            false, // headless: no content-layer caching, nothing may validate
        )?;

        self.queue.submit(std::iter::once(encoder.finish()));
        self.read_pixels()
    }

    /// Renders a [`ViewTree`](crate::layout::ViewTree) plus its in-flight screen
    /// transition through the non-clipped, z-interleaving pipeline.
    ///
    /// Mirrors the renderer's flat path
    /// ([`Frame::animated_view_tree`](crate::backend::Renderer)): the main tree
    /// renders directly, then both screens of the transition are composited via
    /// the shared
    /// [`collect_screen_transition_render_data`](crate::layout::collect_screen_transition_render_data)
    /// — the same function the live renderer uses, so the two stay in lockstep.
    /// The per-screen z-banding makes the non-clipped path occlude the screens
    /// correctly without explicit phasing.
    ///
    /// Use this in golden tests that verify a mid-transition frame.
    #[cfg(feature = "text")]
    pub fn render_view_tree_with_screen_transition(
        &mut self,
        tree: &ViewTree,
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, HeadlessError> {
        use crate::Color;

        let clear = Some(Color::linear(
            clear_color.r as f32,
            clear_color.g as f32,
            clear_color.b as f32,
            clear_color.a as f32,
        ));

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless ScreenTransition Render Encoder"),
            });

        let mut all_quads: Vec<QuadInstance> = Vec::new();
        let mut rtt_composites: Vec<RttComposite> = Vec::new();

        // Main tree (handles RTT + direct, queues main text).
        self.process_tree_for_render(tree, &mut encoder, &mut all_quads, &mut rtt_composites);

        // Screen transition: append both screens' composited render data.
        if let Some(st) = tree.screen_transition() {
            let (st_quads, st_text) = crate::layout::collect_screen_transition_render_data(
                st,
                &self.interaction_state,
                (self.width as f32, self.height as f32),
                true,
            );
            self.compositor.queue_positioned_text(st_text);
            for quad in &st_quads {
                all_quads.push(quad.to_instance(&mut self.compositor));
            }
        }

        // Shared-element morphs: flying heroes above both screens (flat path
        // z-sorts them into place).
        if let Some(se) = tree.shared_transition() {
            let (se_quads, se_text) = crate::layout::collect_shared_element_render_data(se);
            self.compositor.queue_positioned_text(se_text);
            for quad in &se_quads {
                all_quads.push(quad.to_instance(&mut self.compositor));
            }
        }

        if let Err(e) = self.compositor.render_to_view_with_rtt(
            &mut encoder,
            &self.render_target.view,
            &all_quads,
            &rtt_composites,
            clear,
            0.0,
            Some(&self.textures),
        ) {
            tracing::error!(error = %e, "Headless screen-transition render failed");
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        self.read_pixels()
    }
}

#[cfg(test)]
mod adapter_pin_tests {
    use super::*;
    use wgpu::{Backend, DeviceType};

    fn info(name: &str, backend: Backend, device_type: DeviceType) -> wgpu::AdapterInfo {
        wgpu::AdapterInfo {
            name: name.to_owned(),
            vendor: 0,
            device: 0,
            device_type,
            device_pci_bus_id: String::new(),
            driver: String::new(),
            driver_info: String::new(),
            backend,
            subgroup_min_size: 0,
            subgroup_max_size: 0,
            transient_saves_memory: Some(false),
            limit_bucket: None,
        }
    }

    fn best<'a>(infos: &'a [wgpu::AdapterInfo], prefer_software: bool) -> &'a str {
        infos
            .iter()
            .min_by_key(|i| adapter_rank(i, prefer_software))
            .map(|i| i.name.as_str())
            .expect("non-empty")
    }

    #[test]
    fn primary_prefers_discrete_over_integrated_and_gl() {
        let infos = [
            info(
                "NVIDIA GeForce RTX 5090/PCIe/SSE2",
                Backend::Gl,
                DeviceType::Other,
            ),
            info(
                "AMD Ryzen 9 (RADV)",
                Backend::Vulkan,
                DeviceType::IntegratedGpu,
            ),
            info(
                "NVIDIA GeForce RTX 5090",
                Backend::Vulkan,
                DeviceType::DiscreteGpu,
            ),
            info("llvmpipe", Backend::Vulkan, DeviceType::Cpu),
        ];
        assert_eq!(best(&infos, false), "NVIDIA GeForce RTX 5090");
    }

    #[test]
    fn gl_only_wins_when_it_is_all_there_is() {
        let infos = [info("Mesa Intel", Backend::Gl, DeviceType::Other)];
        assert_eq!(best(&infos, false), "Mesa Intel");
    }

    #[test]
    fn software_prefers_cpu_then_falls_back_to_primary_order() {
        let with_cpu = [
            info(
                "NVIDIA GeForce RTX 5090",
                Backend::Vulkan,
                DeviceType::DiscreteGpu,
            ),
            info("llvmpipe", Backend::Vulkan, DeviceType::Cpu),
        ];
        assert_eq!(best(&with_cpu, true), "llvmpipe");

        let without_cpu = [
            info(
                "AMD Ryzen 9 (RADV)",
                Backend::Vulkan,
                DeviceType::IntegratedGpu,
            ),
            info(
                "NVIDIA GeForce RTX 5090",
                Backend::Vulkan,
                DeviceType::DiscreteGpu,
            ),
        ];
        assert_eq!(best(&without_cpu, true), "NVIDIA GeForce RTX 5090");
    }

    #[test]
    fn equal_gpus_tie_break_on_name_so_the_pick_is_stable() {
        let a = info("GPU A", Backend::Vulkan, DeviceType::DiscreteGpu);
        let b = info("GPU B", Backend::Vulkan, DeviceType::DiscreteGpu);
        assert!(adapter_rank(&a, false) < adapter_rank(&b, false));
    }

    #[test]
    fn env_value_names_the_adapter_after_trimming_and_ignores_blank() {
        assert_eq!(
            HeadlessAdapter::from_env_value(Some("  RADV ")),
            HeadlessAdapter::Named("RADV".into())
        );
        assert_eq!(
            HeadlessAdapter::from_env_value(Some("   ")),
            HeadlessAdapter::Primary
        );
        assert_eq!(
            HeadlessAdapter::from_env_value(None),
            HeadlessAdapter::Primary
        );
    }

    #[test]
    fn config_defaults_to_the_environment_pin_and_software_overrides_it() {
        assert_eq!(
            HeadlessConfig::new(8, 8).adapter,
            HeadlessAdapter::from_env()
        );
        assert_eq!(
            HeadlessConfig::new(8, 8).software().adapter,
            HeadlessAdapter::Software
        );
        assert_eq!(
            HeadlessConfig::new(8, 8)
                .adapter(HeadlessAdapter::Named("x".into()))
                .adapter,
            HeadlessAdapter::Named("x".into())
        );
    }
}
