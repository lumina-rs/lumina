//! The HDR resolve stage: bloom, then tone mapping, from the linear
//! `Rgba16Float` scene to the display target, encoded the way that target's
//! [`DisplayTarget`] expects.
//!
//! One type drives both the windowed [`Renderer`](crate::Renderer)'s present
//! and the headless context's HDR readback, so golden tests exercise exactly
//! the path a window sees. It owns the tonemap pipeline and the bloom
//! pipeline and mip chain; the scene intermediate stays with its host, which
//! also decides when it is resized — the chain simply rebuilds itself the
//! first time it sees a scene of a new size.

use crate::api::{BloomConfig, DisplayTarget, HdrConfig};
use crate::backend::pipelines::{
    BloomChain, BloomParams, BloomPipeline, TonemapParams, TonemapPipeline, TonemapUniforms,
    chain_depth,
};
use crate::backend::render_targets::RenderTarget;

/// Bloom and tone mapping from an HDR scene to a display target.
pub struct HdrResolve {
    tonemap: TonemapPipeline,
    target_format: wgpu::TextureFormat,
    display: DisplayTarget,
    config: HdrConfig,
    bloom_config: Option<BloomConfig>,
    /// Compiled on the first bloomed frame; kept across
    /// [`clear_bloom_config`](Self::clear_bloom_config) so toggling bloom
    /// never recompiles shaders.
    bloom_pipeline: Option<BloomPipeline>,
    /// Sized to the last scene encoded; dropped when bloom is cleared.
    bloom_chain: Option<BloomChain>,
    /// Target swapchain alpha compositing mode (default `Opaque`).
    alpha_mode: wgpu::CompositeAlphaMode,
}

impl HdrResolve {
    /// Creates the stage for display targets of `target_format` encoded for
    /// `display`, with no bloom.
    pub fn new(
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        display: DisplayTarget,
        config: HdrConfig,
    ) -> Self {
        Self {
            tonemap: TonemapPipeline::new(device, target_format),
            target_format,
            display,
            config,
            bloom_config: None,
            bloom_pipeline: None,
            bloom_chain: None,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
        }
    }

    /// Sets the target swapchain alpha compositing mode so transparent windows
    /// un-premultiply before non-linear tone mapping and re-premultiply when
    /// presenting to a `PreMultiplied` surface.
    pub fn set_alpha_mode(&mut self, alpha_mode: wgpu::CompositeAlphaMode) {
        self.alpha_mode = alpha_mode;
    }

    /// Returns the target swapchain alpha compositing mode.
    #[inline]
    pub fn alpha_mode(&self) -> wgpu::CompositeAlphaMode {
        self.alpha_mode
    }

    /// The display the tonemap pass encodes for.
    #[inline]
    pub fn display(&self) -> DisplayTarget {
        self.display
    }

    /// The tone mapping configuration.
    #[inline]
    pub fn config(&self) -> &HdrConfig {
        &self.config
    }

    /// Replaces the tone mapping configuration; takes effect on the next encode.
    pub fn set_config(&mut self, config: HdrConfig) {
        self.config = config;
    }

    /// Retargets the tonemap pass to a new surface format or display encoding
    /// (for example after resuming a surface on a different display),
    /// preserving tone-mapping configuration, bloom configuration, and any
    /// already-compiled bloom pipeline.
    pub fn retarget(
        &mut self,
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        display: DisplayTarget,
    ) {
        self.tonemap = TonemapPipeline::new(device, target_format);
        self.target_format = target_format;
        self.display = display;
    }

    /// The bloom configuration, if bloom is on.
    #[inline]
    pub fn bloom_config(&self) -> Option<&BloomConfig> {
        self.bloom_config.as_ref()
    }

    /// Turns bloom on (or retunes it); takes effect on the next encode.
    pub fn set_bloom_config(&mut self, config: BloomConfig) {
        self.bloom_config = Some(config);
    }

    /// Turns bloom off and releases its mip chain.
    pub fn clear_bloom_config(&mut self) {
        self.bloom_config = None;
        self.bloom_chain = None;
    }

    /// Depth of the mip chain the last encode bloomed through: zero when bloom
    /// is off or the scene was too small to bloom.
    pub fn bloom_chain_depth(&self) -> u32 {
        self.bloom_chain.as_ref().map_or(0, BloomChain::depth)
    }

    /// Encodes the resolve of `scene` into `target`: bloom (when configured)
    /// and then the tonemap pass, which adds the bloom and writes every pixel
    /// of `target`.
    ///
    /// Bloom runs every frame it is on. It reads the whole scene, so it sits
    /// outside any damage tracking: if damage ever gates the final present,
    /// a bloomed frame must count as fully damaged.
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`](crate::OverDeviceLimit) when the bloom chain is
    /// refused, which a scene the device holds rules out: its mips are no
    /// larger than half the scene.
    pub fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        scene: &RenderTarget,
        target: &wgpu::TextureView,
    ) -> Result<(), crate::backend::OverDeviceLimit> {
        self.encode_inner(encoder, device, None, scene, target)
    }

    /// Like [`encode`](Self::encode), reusing pooled uniform buffers across
    /// frames for zero per-frame GPU buffer allocations in steady state.
    pub(crate) fn encode_pooled(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &RenderTarget,
        target: &wgpu::TextureView,
    ) -> Result<(), crate::backend::OverDeviceLimit> {
        self.tonemap.reset_uniform_pool();
        if let Some(ref bloom) = self.bloom_pipeline {
            bloom.reset_uniform_pool();
        }
        self.encode_inner(encoder, device, Some(queue), scene, target)
    }

    fn encode_inner(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        scene: &RenderTarget,
        target: &wgpu::TextureView,
    ) -> Result<(), crate::backend::OverDeviceLimit> {
        let bloom_intensity = self.encode_bloom(encoder, device, queue, scene)?;
        let bloom = bloom_intensity
            .and(self.bloom_chain.as_ref())
            .and_then(BloomChain::output);
        let bloom_intensity = bloom_intensity.unwrap_or(0.0);
        let params = TonemapParams {
            source: &scene.view,
            target,
            bloom,
            uniforms: TonemapUniforms {
                exposure: self.config.exposure_ev,
                tone_op: self.config.operator.to_u32(),
                max_nits: self.config.max_nits,
                display_encoding: self.display.encoding.to_u32_for_format(self.target_format),
                bloom_intensity,
                sdr_white_nits: self.display.sdr_white_nits,
                alpha_mode: tonemap_alpha_mode_u32(self.alpha_mode),
                _pad1: 0,
            },
        };
        match queue {
            Some(queue) => self.tonemap.encode_pooled(encoder, device, queue, &params),
            None => self.tonemap.encode(encoder, device, &params),
        }
        Ok(())
    }

    /// Runs the bloom chain over `scene`, leaving its output in the chain's
    /// mip 0, and returns the strength to add it with — or `None` when there
    /// is nothing to add.
    fn encode_bloom(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        scene: &RenderTarget,
    ) -> Result<Option<f32>, crate::backend::OverDeviceLimit> {
        let Some(config) = self.bloom_config else {
            return Ok(None);
        };
        let depth = chain_depth(scene.width, scene.height, config.max_mip_levels);
        if depth == 0 {
            self.bloom_chain = None;
            return Ok(None);
        }
        let chain_fits = self
            .bloom_chain
            .as_ref()
            .is_some_and(|chain| chain.fits(scene.width, scene.height, depth));
        if !chain_fits {
            self.bloom_chain = Some(BloomChain::new(device, scene.width, scene.height, depth)?);
        }
        let Some(chain) = self.bloom_chain.as_ref() else {
            return Ok(None);
        };
        let pipeline = self
            .bloom_pipeline
            .get_or_insert_with(|| BloomPipeline::new(device));

        let threshold = config.threshold.max(0.0);
        let params = BloomParams {
            scene: &scene.view,
            threshold,
            knee: config.knee.max(0.0) * threshold,
            exposure_ev: self.config.exposure_ev,
        };
        match queue {
            Some(queue) => pipeline.encode_pooled(encoder, device, queue, chain, &params),
            None => pipeline.encode(encoder, device, chain, &params),
        }
        Ok(Some(config.intensity))
    }
}

fn tonemap_alpha_mode_u32(mode: wgpu::CompositeAlphaMode) -> u32 {
    match mode {
        wgpu::CompositeAlphaMode::PreMultiplied => 1,
        wgpu::CompositeAlphaMode::PostMultiplied => 2,
        wgpu::CompositeAlphaMode::Opaque
        | wgpu::CompositeAlphaMode::Auto
        | wgpu::CompositeAlphaMode::Inherit => 0,
    }
}
