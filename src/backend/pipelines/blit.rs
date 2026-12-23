//! Blit (copy/composite) pipeline.
//!
//! Used for copying textures between render targets and final compositing.

use super::view_bind_group::ViewBindGroupPool;
use crate::backend::allocate;

use bytemuck::{Pod, Zeroable};

use crate::compositor::clamp_scissor_rect;

/// Uniform data for blit operations.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct BlitUniforms {
    /// Tint color multiplied with texture sample
    pub tint: [f32; 4],
    /// Source UV rect: (x, y, width, height)
    pub source_rect: [f32; 4],
    /// Clip rect in pixels: (x, y, width, height). Used for SDF corner masking.
    /// Set to (0, 0, 0, 0) to disable masking.
    pub clip_rect: [f32; 4],
    /// Corner radii in pixels: [top-left, top-right, bottom-right, bottom-left].
    /// Set to [0.0; 4] for sharp corners.
    pub corner_radii: [f32; 4],
    /// Destination rect in pixels: (x, y, width, height).
    /// Set width <= 0 for fullscreen mode (uses fullscreen triangle).
    /// Set width > 0 for positioned mode (uses 6-vertex quad).
    pub dest_rect: [f32; 4],
    /// Viewport size in pixels for positioned mode NDC conversion.
    pub viewport_size: [f32; 2],
    /// Output-alpha multiplier, independent of [`tint`](Self::tint). `tint.a` is
    /// the rgb tint-mix intensity (used for frosted-glass backdrops); `opacity`
    /// scales the final alpha so src-over blending dims the source toward the
    /// destination. 1.0 = fully opaque (no change).
    pub opacity: f32,
    /// `1.0` when the source texture holds premultiplied alpha — the natural
    /// state of an RTT rendered over a transparent clear — so the shader
    /// un-premultiplies before the straight-alpha blend math. Without this,
    /// translucent flattened content composites darker than its true color.
    /// `0.0` (default) treats the source as straight alpha.
    pub source_premultiplied: f32,
}

impl Default for BlitUniforms {
    fn default() -> Self {
        Self {
            tint: [1.0, 1.0, 1.0, 1.0],
            source_rect: [0.0, 0.0, 1.0, 1.0],
            clip_rect: [0.0, 0.0, 0.0, 0.0],
            corner_radii: [0.0; 4],
            dest_rect: [0.0, 0.0, 0.0, 0.0], // width=0 means fullscreen mode
            viewport_size: [0.0, 0.0],
            opacity: 1.0,
            source_premultiplied: 0.0,
        }
    }
}

/// Parameters for a blit copy operation.
pub struct BlitCopyParams<'a> {
    /// Source texture view to read from.
    pub source: &'a wgpu::TextureView,
    /// Target texture view to write to.
    pub target: &'a wgpu::TextureView,
    /// Viewport width in physical pixels (required for scissor rect validation).
    pub viewport_width: u32,
    /// Viewport height in physical pixels (required for scissor rect validation).
    pub viewport_height: u32,
    /// Tint color multiplied with source texture.
    pub tint: [f32; 4],
    /// Whether to clear the target before blitting.
    pub clear: bool,
    /// Optional scissor rect for region-specific blitting (x, y, width, height in physical pixels).
    /// If None, renders to full target.
    pub scissor_rect: Option<[u32; 4]>,
    /// Optional source UV rect for sampling a sub-region (x, y, width, height in 0-1 UV space).
    /// If None, samples the entire source texture [0, 0, 1, 1].
    pub source_rect: Option<[f32; 4]>,
    /// Corner radii for SDF masking in physical pixels: [top-left, top-right, bottom-right, bottom-left].
    /// Only used when scissor_rect or `sdf_clip_rect` is Some. Set to [0.0; 4] for sharp corners.
    pub corner_radii: [f32; 4],
    /// Optional explicit SDF rounded-corner clip bounds `[x, y, width, height]` in physical
    /// pixels. When `Some`, overrides `scissor_rect` for SDF corner masking so hardware
    /// `scissor_rect` can be narrowed to partial damage without shifting rounded corners.
    pub sdf_clip_rect: Option<[f32; 4]>,
    /// Destination rect in target pixels `[x, y, w, h]`; `None` fills the whole
    /// target. A placed copy lands the source at 1:1 instead of stretching it.
    pub dest_rect: Option<[f32; 4]>,
}

/// Parameters for a positioned blit operation.
///
/// Unlike `BlitCopyParams`, this renders the source texture to a specific
/// destination rectangle rather than fullscreen. Used for compositing
/// render-to-texture ViewTrees with transforms applied.
pub struct BlitPositionedParams<'a> {
    /// Source texture view to read from.
    pub source: &'a wgpu::TextureView,
    /// Target texture view to write to.
    pub target: &'a wgpu::TextureView,
    /// Source UV rect: (u_min, v_min, u_max, v_max) in 0.0-1.0 range.
    /// Use `[0.0, 0.0, 1.0, 1.0]` to sample the entire texture.
    /// For RTT textures that are larger than the content (power-of-2 sizes),
    /// set this to `[0.0, 0.0, content_w/texture_w, content_h/texture_h]`.
    pub source_rect: [f32; 4],
    /// Destination rect in physical pixels: (x, y, width, height).
    pub dest_rect: [f32; 4],
    /// Target viewport size in physical pixels for NDC conversion.
    pub viewport_size: [f32; 2],
    /// Opacity multiplied with source alpha.
    pub opacity: f32,
    /// Corner radii for SDF masking in physical pixels.
    /// Set to [0.0; 4] for sharp corners.
    pub corner_radii: [f32; 4],
    /// Optional explicit SDF rounded-corner clip bounds `[x, y, width, height]`
    /// in physical pixels. When `Some`, overrides `dest_rect` for SDF corner
    /// masking so a scroll container clipped by an ancestor viewport keeps its
    /// rounded corners anchored to the container/wrapper rather than shifting
    /// onto the cropped edge.
    pub sdf_clip_rect: Option<[f32; 4]>,
    /// Whether to clear the target before blitting.
    pub clear: bool,
    /// Whether the source texture holds premultiplied alpha (an RTT rendered
    /// over a transparent clear). Required for translucent content to blit at
    /// its true color; harmless for opaque content, where the two encodings
    /// coincide.
    pub source_premultiplied: bool,
    /// Optional hardware scissor rect `[x, y, width, height]` in physical pixels.
    pub scissor_rect: Option<[u32; 4]>,
}

/// Parameters for a masked blit operation.
///
/// Composites a source texture (children content) modulated by an alpha mask
/// texture (SDF shape rendered to R8). Used for gradient/alpha mask clipping.
pub struct MaskedBlitParams<'a> {
    /// Source texture view (children rendered to offscreen RTT target).
    pub source: &'a wgpu::TextureView,
    /// Alpha mask texture view (SDF shape rendered to R8Unorm).
    pub mask: &'a wgpu::TextureView,
    /// Target texture view to composite onto.
    pub target: &'a wgpu::TextureView,
    /// Source UV rect: (u_min, v_min, u_width, v_height) in 0.0-1.0 range.
    pub source_rect: [f32; 4],
    /// Destination rect in physical pixels: (x, y, width, height).
    pub dest_rect: [f32; 4],
    /// Target viewport size in physical pixels for NDC conversion.
    pub viewport_size: [f32; 2],
    /// Opacity multiplied with final alpha.
    pub opacity: f32,
    /// Corner radii for SDF masking in physical pixels.
    pub corner_radii: [f32; 4],
    /// Whether to clear the target before blitting.
    pub clear: bool,
    /// Optional hardware scissor rect `[x, y, width, height]` in physical pixels.
    pub scissor_rect: Option<[u32; 4]>,
}

/// Parameters for a premultiplied-alpha composite of a layer-filter RTT.
///
/// Composites a **premultiplied** source — a filtered layer's RTT after its blur /
/// colour chain (see the filter plan §5.8) — back into the parent scene with
/// `PREMULTIPLIED_ALPHA_BLENDING`, scaling all four channels by `opacity` and the
/// inherited ancestor clip.
///
/// Unlike [`BlitPositionedParams`], the clip is **independent of `dest_rect`**: the
/// filtered element's padded layer bounds (`dest_rect`) and the ancestor clip
/// (`scissor_rect` for a sharp rect, `clip_rect` + `clip_corner_radii` for a
/// rounded one) are separate inputs, so the clip masks the already-filtered result
/// — "filter first, ancestor clip second".
pub struct PremultCompositeParams<'a> {
    /// Premultiplied source texture view (the layer RTT after the filter chain).
    pub source: &'a wgpu::TextureView,
    /// Target texture view to composite onto (the parent scene).
    pub target: &'a wgpu::TextureView,
    /// Source UV rect (u_min, v_min, u_width, v_height): the content sub-region of a
    /// possibly-larger RTT. Use `[0.0, 0.0, 1.0, 1.0]` for the whole texture.
    pub source_rect: [f32; 4],
    /// Destination rect in physical pixels (x, y, width, height): the element's
    /// padded layer bounds in the parent.
    pub dest_rect: [f32; 4],
    /// Target viewport size in physical pixels for NDC conversion and scissor
    /// clamping.
    pub viewport_size: [f32; 2],
    /// Layer opacity, multiplied across all four premultiplied channels.
    pub opacity: f32,
    /// Inherited ancestor clip rect in physical pixels (x, y, width, height) for
    /// rounded-corner SDF masking. `[0.0; 4]` disables SDF masking.
    pub clip_rect: [f32; 4],
    /// Ancestor clip corner radii in physical pixels. `[0.0; 4]` = sharp corners.
    pub clip_corner_radii: [f32; 4],
    /// Optional inherited ancestor scissor rect in physical pixels (x, y, width,
    /// height) — the sharp rectangular clip. `None` renders the full `dest_rect`.
    pub scissor_rect: Option<[u32; 4]>,
    /// Whether to clear the target before compositing.
    pub clear: bool,
}

/// Pipeline for blitting textures.
///
/// # Performance: Bind Group Caching
///
/// This pipeline caches the source texture bind group keyed by
/// `wgpu::TextureView` identity (`==`).
pub struct BlitPipeline {
    /// Sample-and-blend pipeline. Uses alpha blending — composites the source
    /// texture over whatever is already in the destination. The name "copy"
    /// is historical; this is really an "over" operator. Use this for
    /// compositing translucent content into a scene.
    copy_pipeline: wgpu::RenderPipeline,
    /// Sample-and-replace pipeline. Writes the source texture's RGBA verbatim
    /// to the destination, ignoring whatever was there. Use this when you
    /// want a true copy (e.g., the final scene→swapchain blit), where the
    /// source already contains the fully-composed image and any blending
    /// would corrupt the alpha channel.
    opaque_copy_pipeline: wgpu::RenderPipeline,
    /// Non-sRGB counterparts of `copy_pipeline` and `opaque_copy_pipeline` when
    /// `target_format.has_srgb_suffix()`, for gamma-space backdrop capture downsampling.
    copy_pipeline_raw: Option<wgpu::RenderPipeline>,
    opaque_copy_pipeline_raw: Option<wgpu::RenderPipeline>,
    /// Solid-color replace pipeline for clearing scissored partial-damage rects
    /// on persistent render targets without wiping undamaged pixels.
    solid_clear_pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    last_uniform_bytes: std::cell::RefCell<Vec<u8>>,
    uniform_bind_group: wgpu::BindGroup,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Per-frame pool of `(Buffer, BindGroup)` uniform slots for isolated blits.
    isolated_uniform_pool: super::UniformSlotPool,
    /// Cached bind groups keyed by `TextureView` identity (holds multiple
    /// concurrent scroll/layer targets without thrashing on every blit).
    cached_bind_groups: ViewBindGroupPool,
}

#[derive(Clone, Copy)]
struct IsolatedCopyMode {
    opaque: bool,
    raw: bool,
    source_premultiplied: bool,
}

impl BlitPipeline {
    /// Creates a new blit pipeline.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Blit Shader"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/blit.wgsl")).into(),
            ),
        });

        let uniform_bind_group_layout = super::uniform_layout(
            device,
            "Blit Uniform Bind Group Layout",
            wgpu::ShaderStages::VERTEX_FRAGMENT,
            None,
        );
        let texture_bind_group_layout = super::sampled_texture_layout(
            device,
            "Blit Texture Bind Group Layout",
            wgpu::ShaderStages::FRAGMENT,
        );

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Blit Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let copy_pipeline = super::fullscreen_pipeline(
            device,
            "Blit Copy Pipeline (Alpha Blend)",
            &pipeline_layout,
            &shader,
            "fs_copy",
            target_format,
            Some(wgpu::BlendState::ALPHA_BLENDING),
            None,
        );
        let opaque_copy_pipeline = super::fullscreen_pipeline(
            device,
            "Blit Copy Pipeline (Opaque Replace)",
            &pipeline_layout,
            &shader,
            "fs_copy",
            target_format,
            Some(wgpu::BlendState::REPLACE),
            None,
        );
        let (copy_pipeline_raw, opaque_copy_pipeline_raw) = if target_format.has_srgb_suffix() {
            let raw_format = target_format.remove_srgb_suffix();
            (
                Some(super::fullscreen_pipeline(
                    device,
                    "Blit Copy Pipeline (Alpha Blend, Raw sRGB)",
                    &pipeline_layout,
                    &shader,
                    "fs_copy",
                    raw_format,
                    Some(wgpu::BlendState::ALPHA_BLENDING),
                    None,
                )),
                Some(super::fullscreen_pipeline(
                    device,
                    "Blit Copy Pipeline (Opaque Replace, Raw sRGB)",
                    &pipeline_layout,
                    &shader,
                    "fs_copy",
                    raw_format,
                    Some(wgpu::BlendState::REPLACE),
                    None,
                )),
            )
        } else {
            (None, None)
        };

        let solid_clear_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Blit Solid Clear Pipeline Layout"),
            bind_group_layouts: &[Some(&uniform_bind_group_layout)],
            immediate_size: 0,
        });
        let solid_clear_pipeline = super::fullscreen_pipeline(
            device,
            "Blit Solid Clear Pipeline",
            &solid_clear_layout,
            &shader,
            "fs_solid_clear",
            target_format,
            Some(wgpu::BlendState::REPLACE),
            None,
        );

        let uniform_buffer = allocate::buffer_for::<BlitUniforms>(
            device,
            "Blit Uniform Buffer",
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );

        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blit Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let sampler = super::linear_clamp_sampler(device, "Blit Sampler");

        Self {
            copy_pipeline,
            opaque_copy_pipeline,
            copy_pipeline_raw,
            opaque_copy_pipeline_raw,
            solid_clear_pipeline,
            uniform_buffer,
            last_uniform_bytes: std::cell::RefCell::new(Vec::new()),
            uniform_bind_group,
            uniform_bind_group_layout,
            texture_bind_group_layout,
            sampler,
            isolated_uniform_pool: super::UniformSlotPool::default(),
            cached_bind_groups: ViewBindGroupPool::new(32),
        }
    }

    /// Creates a compositor-local handle that shares the compiled blit
    /// pipelines, layouts, and sampler while owning isolated per-compositor
    /// uniform buffers and bind-group caches.
    pub(crate) fn share(&self, device: &wgpu::Device) -> Self {
        let uniform_buffer = allocate::buffer_for::<BlitUniforms>(
            device,
            "Blit Uniform Buffer",
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blit Uniform Bind Group"),
            layout: &self.uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });
        Self {
            copy_pipeline: self.copy_pipeline.clone(),
            opaque_copy_pipeline: self.opaque_copy_pipeline.clone(),
            copy_pipeline_raw: self.copy_pipeline_raw.clone(),
            opaque_copy_pipeline_raw: self.opaque_copy_pipeline_raw.clone(),
            solid_clear_pipeline: self.solid_clear_pipeline.clone(),
            uniform_buffer,
            last_uniform_bytes: std::cell::RefCell::new(Vec::new()),
            uniform_bind_group,
            uniform_bind_group_layout: self.uniform_bind_group_layout.clone(),
            texture_bind_group_layout: self.texture_bind_group_layout.clone(),
            sampler: self.sampler.clone(),
            isolated_uniform_pool: super::UniformSlotPool::default(),
            cached_bind_groups: ViewBindGroupPool::new(32),
        }
    }

    /// Rewinds the per-frame isolated uniform slot pool at the start of a new submission epoch.
    pub(crate) fn reset_uniform_pool(&self) {
        self.isolated_uniform_pool.reset();
    }

    /// Creates a bind group for a source texture.
    pub fn create_texture_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        super::sampled_texture_bind_group(
            device,
            &self.texture_bind_group_layout,
            "Blit Source Texture Bind Group",
            texture_view,
            &self.sampler,
        )
    }

    /// Gets or creates a cached bind group keyed by `texture_view` identity.
    fn get_or_create_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.cached_bind_groups.get(texture_view, || {
            super::sampled_texture_bind_group(
                device,
                &self.texture_bind_group_layout,
                "Blit Source Texture Bind Group (Cached)",
                texture_view,
                &self.sampler,
            )
        })
    }

    /// Clears the bind group cache.
    ///
    /// Call this when render targets are resized or recreated to avoid
    /// holding references to stale texture views.
    pub fn clear_bind_group_cache(&self) {
        self.cached_bind_groups.clear();
    }

    /// Returns the number of cached bind groups.
    ///
    /// Useful for debugging and performance monitoring.
    pub fn cached_bind_group_count(&self) -> usize {
        self.cached_bind_groups.len()
    }

    /// Updates the uniform buffer when `uniforms` differs from the last write.
    pub fn update_uniforms(&self, queue: &wgpu::Queue, uniforms: &BlitUniforms) {
        let bytes = bytemuck::bytes_of(uniforms);
        let mut last = self.last_uniform_bytes.borrow_mut();
        if last.as_slice() != bytes {
            queue.write_buffer(&self.uniform_buffer, 0, bytes);
            last.clear();
            last.extend_from_slice(bytes);
        }
    }

    /// Returns a reference to the copy pipeline.
    #[inline]
    pub fn copy_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.copy_pipeline
    }

    /// Returns a reference to the uniform bind group.
    #[inline]
    pub fn uniform_bind_group(&self) -> &wgpu::BindGroup {
        &self.uniform_bind_group
    }

    fn copy_uniforms(params: &BlitCopyParams<'_>, allow_positioned: bool) -> BlitUniforms {
        let (clip_rect, corner_radii) = if let Some(clip) = params.sdf_clip_rect {
            (clip, params.corner_radii)
        } else if let Some(rect) = params.scissor_rect {
            (
                [
                    rect[0] as f32,
                    rect[1] as f32,
                    rect[2] as f32,
                    rect[3] as f32,
                ],
                params.corner_radii,
            )
        } else {
            ([0.0, 0.0, 0.0, 0.0], [0.0; 4])
        };

        let (dest_rect, viewport_size) = if allow_positioned {
            (
                params.dest_rect.unwrap_or([0.0; 4]),
                [params.viewport_width as f32, params.viewport_height as f32],
            )
        } else {
            ([0.0; 4], [0.0, 0.0])
        };

        BlitUniforms {
            tint: params.tint,
            source_rect: params.source_rect.unwrap_or([0.0, 0.0, 1.0, 1.0]),
            clip_rect,
            corner_radii,
            dest_rect,
            viewport_size,
            opacity: 1.0,
            source_premultiplied: 0.0,
        }
    }

    fn record_copy_pass(
        encoder: &mut wgpu::CommandEncoder,
        label: &'static str,
        pipeline: &wgpu::RenderPipeline,
        uniform_bind_group: &wgpu::BindGroup,
        source_bind_group: &wgpu::BindGroup,
        params: &BlitCopyParams<'_>,
        vertices: u32,
    ) {
        let load_op = if params.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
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
            multiview_mask: None,
        });

        if let Some(rect) = params.scissor_rect {
            if let Some((x, y, w, h)) = clamp_scissor_rect(
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                params.viewport_width,
                params.viewport_height,
            ) {
                render_pass.set_scissor_rect(x, y, w, h);
            } else {
                return;
            }
        }

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, uniform_bind_group, &[]);
        render_pass.set_bind_group(1, source_bind_group, &[]);
        render_pass.draw(0..vertices, 0..1);
    }

    /// Encodes a copy pass from source to target using the shared uniform buffer
    /// and identity-keyed source bind-group cache.
    pub fn encode_copy(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &BlitCopyParams<'_>,
    ) {
        let uniforms = Self::copy_uniforms(params, false);
        self.update_uniforms(queue, &uniforms);
        let bind_group = self.get_or_create_bind_group(device, params.source);
        Self::record_copy_pass(
            encoder,
            "Blit Copy Pass",
            &self.copy_pipeline,
            &self.uniform_bind_group,
            &bind_group,
            params,
            3,
        );
    }

    fn encode_copy_isolated_inner(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &BlitCopyParams<'_>,
        mode: IsolatedCopyMode,
    ) {
        let mut uniforms = Self::copy_uniforms(params, true);
        if mode.source_premultiplied {
            uniforms.source_premultiplied = 1.0;
        }
        let (pipeline, uniform_label, pass_label) = match (mode.opaque, mode.raw) {
            (true, true) => (
                self.opaque_copy_pipeline_raw
                    .as_ref()
                    .unwrap_or(&self.opaque_copy_pipeline),
                "Blit Opaque Uniform Slot",
                "Blit Copy Pass (Opaque, Raw sRGB)",
            ),
            (true, false) => (
                &self.opaque_copy_pipeline,
                "Blit Opaque Uniform Slot",
                "Blit Copy Pass (Opaque)",
            ),
            (false, true) => (
                self.copy_pipeline_raw
                    .as_ref()
                    .unwrap_or(&self.copy_pipeline),
                "Blit Uniform Slot",
                "Blit Copy Pass (Isolated, Raw sRGB)",
            ),
            (false, false) => (
                &self.copy_pipeline,
                "Blit Uniform Slot",
                "Blit Copy Pass (Isolated)",
            ),
        };
        let temp_uniform_bind_group =
            self.isolated_uniform_pool
                .acquire(device, queue, uniform_label, &uniforms, |buffer| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some(uniform_label),
                        layout: &self.uniform_bind_group_layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        }],
                    })
                });
        let source_bind_group = self.get_or_create_bind_group(device, params.source);
        // Positioned mode is a 6-vertex quad; fullscreen is the 3-vertex triangle.
        let vertices = if params.dest_rect.is_some() { 6 } else { 3 };
        Self::record_copy_pass(
            encoder,
            pass_label,
            pipeline,
            &temp_uniform_bind_group,
            &source_bind_group,
            params,
            vertices,
        );
    }

    /// Encodes a copy pass with isolated uniform data.
    ///
    /// Acquires a per-frame uniform slot and cached source texture bind group,
    /// avoiding the GPU race condition that occurs when multiple blits with different
    /// source_rect values are encoded into the same command encoder.
    ///
    /// Use this method when you need to call multiple blits with different source_rect
    /// values within the same command encoder submission.
    pub fn encode_copy_isolated(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &BlitCopyParams<'_>,
    ) {
        self.encode_copy_isolated_inner(
            encoder,
            queue,
            device,
            params,
            IsolatedCopyMode {
                opaque: false,
                raw: false,
                source_premultiplied: false,
            },
        );
    }

    /// Like [`encode_copy_isolated`](Self::encode_copy_isolated), targeting the
    /// non-sRGB alias view of an sRGB texture so hardware downsampling averages
    /// gamma-encoded bytes directly.
    pub(crate) fn encode_copy_isolated_raw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &BlitCopyParams<'_>,
    ) {
        self.encode_copy_isolated_inner(
            encoder,
            queue,
            device,
            params,
            IsolatedCopyMode {
                opaque: false,
                raw: true,
                source_premultiplied: false,
            },
        );
    }

    /// Encodes a fullscreen blit using the opaque (non-blending) pipeline.
    ///
    /// Identical to [`encode_copy_isolated`](Self::encode_copy_isolated) except
    /// the destination is overwritten verbatim with the source's RGBA — no
    /// alpha blending against existing content.
    ///
    /// Use this when the source already contains the fully-composed image and
    /// any blending against the (possibly uninitialized or stale) destination
    /// would corrupt the result. The canonical case is the final
    /// scene→swapchain blit at the end of the clipped render path: the scene
    /// texture holds the finished frame, and the swapchain just needs an exact
    /// copy of it. The alpha-blended path would re-blend pixels with
    /// `src.a < 1.0` (e.g. antialiased edges from a masked blit) against the
    /// destination, darkening edges.
    pub fn encode_copy_opaque_isolated(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &BlitCopyParams<'_>,
    ) {
        self.encode_copy_isolated_inner(
            encoder,
            queue,
            device,
            params,
            IsolatedCopyMode {
                opaque: true,
                raw: false,
                source_premultiplied: false,
            },
        );
    }

    /// Like [`encode_copy_opaque_isolated`](Self::encode_copy_opaque_isolated),
    /// un-premultiplying the source RGB before overwriting the destination.
    ///
    /// Used when presenting a premultiplied offscreen scene onto a
    /// `CompositeAlphaMode::PostMultiplied` swapchain so the OS compositor does
    /// not double-multiply translucent edges.
    pub(crate) fn encode_copy_opaque_unpremultiplied_isolated(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &BlitCopyParams<'_>,
    ) {
        self.encode_copy_isolated_inner(
            encoder,
            queue,
            device,
            params,
            IsolatedCopyMode {
                opaque: true,
                raw: false,
                source_premultiplied: true,
            },
        );
    }

    /// Like [`encode_copy_opaque_isolated`](Self::encode_copy_opaque_isolated),
    /// targeting the non-sRGB alias view of an sRGB texture.
    pub(crate) fn encode_copy_opaque_isolated_raw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &BlitCopyParams<'_>,
    ) {
        self.encode_copy_isolated_inner(
            encoder,
            queue,
            device,
            params,
            IsolatedCopyMode {
                opaque: true,
                raw: true,
                source_premultiplied: false,
            },
        );
    }

    /// Clears only `scissor_rect` (`[x, y, width, height]` in physical pixels) on
    /// `target` to `color` (`BlendState::REPLACE` over `LoadOp::Load`), leaving
    /// pixels outside `scissor_rect` untouched.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_scissored_clear(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        target: &wgpu::TextureView,
        color: wgpu::Color,
        scissor_rect: [u32; 4],
        viewport_width: u32,
        viewport_height: u32,
    ) {
        let Some((x, y, w, h)) = clamp_scissor_rect(
            scissor_rect[0],
            scissor_rect[1],
            scissor_rect[2],
            scissor_rect[3],
            viewport_width,
            viewport_height,
        ) else {
            return;
        };

        let uniforms = BlitUniforms {
            tint: [
                color.r as f32,
                color.g as f32,
                color.b as f32,
                color.a as f32,
            ],
            ..Default::default()
        };

        let uniform_layout = self.solid_clear_pipeline.get_bind_group_layout(0);
        let temp_uniform_bind_group = super::uniform_bind_group(
            device,
            &uniform_layout,
            "Blit Scissored Clear Uniform Bind Group",
            &uniforms,
        );

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Blit Scissored Clear Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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
            multiview_mask: None,
        });

        render_pass.set_scissor_rect(x, y, w, h);
        render_pass.set_pipeline(&self.solid_clear_pipeline);
        render_pass.set_bind_group(0, &temp_uniform_bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Like [`encode_scissored_clear`](Self::encode_scissored_clear), reusing a
    /// slot from the per-frame uniform pool so partial-damage clears make zero
    /// GPU buffer allocations in steady state.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_scissored_clear_pooled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        target: &wgpu::TextureView,
        color: wgpu::Color,
        scissor_rect: [u32; 4],
        viewport_width: u32,
        viewport_height: u32,
    ) {
        let Some((x, y, w, h)) = clamp_scissor_rect(
            scissor_rect[0],
            scissor_rect[1],
            scissor_rect[2],
            scissor_rect[3],
            viewport_width,
            viewport_height,
        ) else {
            return;
        };

        let uniforms = BlitUniforms {
            tint: [
                color.r as f32,
                color.g as f32,
                color.b as f32,
                color.a as f32,
            ],
            ..Default::default()
        };

        let uniform_bind_group = self.isolated_uniform_pool.acquire(
            device,
            queue,
            "Blit Scissored Clear Uniform Slot",
            &uniforms,
            |buffer| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Blit Scissored Clear Uniform Bind Group"),
                    layout: &self.solid_clear_pipeline.get_bind_group_layout(0),
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                })
            },
        );

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Blit Scissored Clear Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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
            multiview_mask: None,
        });

        render_pass.set_scissor_rect(x, y, w, h);
        render_pass.set_pipeline(&self.solid_clear_pipeline);
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Encodes a positioned blit pass.
    ///
    /// Renders the source texture to a specific destination rectangle on the target,
    /// rather than fullscreen. Used for compositing render-to-texture ViewTrees
    /// with scale/position transforms applied.
    ///
    /// This method uses isolated uniforms to avoid GPU race conditions when multiple
    /// positioned blits are encoded into the same command encoder.
    pub fn encode_positioned(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &BlitPositionedParams<'_>,
    ) {
        // Build clip rect from explicit SDF bounds (or dest_rect) for SDF corner masking
        let clip_rect = if params.corner_radii != [0.0; 4] {
            params.sdf_clip_rect.unwrap_or(params.dest_rect)
        } else {
            [0.0, 0.0, 0.0, 0.0]
        };

        let uniforms = BlitUniforms {
            // White tint (no rgb mix); opacity is applied to the output alpha.
            tint: [1.0, 1.0, 1.0, 1.0],
            source_rect: params.source_rect,
            clip_rect,
            corner_radii: params.corner_radii,
            dest_rect: params.dest_rect,
            viewport_size: params.viewport_size,
            opacity: params.opacity,
            source_premultiplied: if params.source_premultiplied {
                1.0
            } else {
                0.0
            },
        };

        let uniform_bind_group_layout = self.copy_pipeline.get_bind_group_layout(0);
        let temp_uniform_bind_group = super::uniform_bind_group(
            device,
            &uniform_bind_group_layout,
            "Blit Positioned Uniform Bind Group",
            &uniforms,
        );

        let bind_group = self.get_or_create_bind_group(device, params.source);

        let load_op = if params.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Blit Positioned Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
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
            multiview_mask: None,
        });

        if let Some(rect) = params.scissor_rect {
            match clamp_scissor_rect(
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                params.viewport_size[0] as u32,
                params.viewport_size[1] as u32,
            ) {
                Some((x, y, w, h)) => render_pass.set_scissor_rect(x, y, w, h),
                None => return,
            }
        }

        render_pass.set_pipeline(&self.copy_pipeline);
        render_pass.set_bind_group(0, &temp_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &bind_group, &[]);
        // 6 vertices for positioned quad (vs 3 for fullscreen triangle)
        render_pass.draw(0..6, 0..1);
    }

    /// Like [`encode_positioned`](Self::encode_positioned), using the per-frame
    /// isolated uniform slot pool (0 per-frame GPU buffer/bind-group allocations)
    /// and optional GPU timestamp instrumentation.
    pub(crate) fn encode_positioned_pooled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &BlitPositionedParams<'_>,
        gpu_timestamps: Option<&crate::compositor::gpu_timestamps::GpuTimestamps>,
        pass_name: &'static str,
    ) {
        let clip_rect = if params.corner_radii != [0.0; 4] {
            params.sdf_clip_rect.unwrap_or(params.dest_rect)
        } else {
            [0.0, 0.0, 0.0, 0.0]
        };

        let clamped_scissor = match params.scissor_rect {
            Some(rect) => {
                match clamp_scissor_rect(
                    rect[0],
                    rect[1],
                    rect[2],
                    rect[3],
                    params.viewport_size[0] as u32,
                    params.viewport_size[1] as u32,
                ) {
                    Some(sc) => Some(sc),
                    None => return,
                }
            }
            None => None,
        };

        let uniforms = BlitUniforms {
            tint: [1.0, 1.0, 1.0, 1.0],
            source_rect: params.source_rect,
            clip_rect,
            corner_radii: params.corner_radii,
            dest_rect: params.dest_rect,
            viewport_size: params.viewport_size,
            opacity: params.opacity,
            source_premultiplied: if params.source_premultiplied {
                1.0
            } else {
                0.0
            },
        };

        let uniform_bind_group = self.isolated_uniform_pool.acquire(
            device,
            queue,
            "Blit Positioned Uniform Slot",
            &uniforms,
            |buffer| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Blit Positioned Uniform Slot"),
                    layout: &self.uniform_bind_group_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                })
            },
        );
        let bind_group = self.get_or_create_bind_group(device, params.source);

        let load_op = if params.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        crate::compositor::gpu_timestamps::with_timestamped_pass(
            gpu_timestamps,
            pass_name,
            encoder,
            |encoder, timestamp_writes| {
                let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Blit Positioned Pass (Pooled)"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: params.target,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: load_op,
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });

                if let Some((x, y, w, h)) = clamped_scissor {
                    render_pass.set_scissor_rect(x, y, w, h);
                }

                render_pass.set_pipeline(&self.copy_pipeline);
                render_pass.set_bind_group(0, &uniform_bind_group, &[]);
                render_pass.set_bind_group(1, &bind_group, &[]);
                render_pass.draw(0..6, 0..1);
            },
        );
    }

    /// Creates a masked blit pipeline variant for alpha mask compositing.
    ///
    /// The masked pipeline has a third bind group (group 2) for the alpha mask
    /// texture, and uses the `fs_masked_blit` fragment entry point which
    /// multiplies the source content's alpha by the mask texture value.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let masked_blit = blit_pipeline.create_masked_variant(&device, surface_format);
    /// masked_blit.encode(&mut encoder, &device, &MaskedBlitParams { ... });
    /// ```
    /// Creates a masked blit pipeline variant that multiplies source by an R8 alpha mask.
    pub fn create_masked_variant(
        &self,
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
    ) -> MaskedBlitPipeline {
        build_masked_blit_pipeline(
            device,
            target_format,
            self.copy_pipeline.get_bind_group_layout(0),
            self.copy_pipeline.get_bind_group_layout(1),
        )
    }

    /// Extracts sendable bind-group layouts so [`MaskedBlitPipeline`] can be
    /// compiled off-thread during post-frame-1 warmup.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn masked_variant_context(&self) -> MaskedBlitContext {
        MaskedBlitContext {
            uniform_layout: self.copy_pipeline.get_bind_group_layout(0),
            texture_layout: self.copy_pipeline.get_bind_group_layout(1),
        }
    }

    /// Creates a premultiplied-alpha composite pipeline variant.
    ///
    /// Reuses the copy pipeline's group 0 (uniforms) and group 1 (source texture)
    /// layouts, but composites with `PREMULTIPLIED_ALPHA_BLENDING` via the
    /// `fs_premult_composite` entry point — the path for compositing a filtered
    /// layer's premultiplied RTT back into the parent (see the filter plan §5.8).
    ///
    /// `target_format` must be the format of the parent scene this composites into
    /// (the compositor's working format under HDR, otherwise the surface format).
    pub fn create_premult_composite_variant(
        &self,
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
    ) -> PremultCompositePipeline {
        // Premultiplied "over": src.rgb + dst.rgb·(1 - src.a). The source is
        // already premultiplied, so colour is added straight, not re-scaled by
        // src.a as plain ALPHA_BLENDING would.
        self.create_premult_variant(
            device,
            target_format,
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            "Premultiplied Composite",
        )
    }

    /// Creates a premultiplied-source variant that **adds** into its target
    /// instead of compositing over it — the `plus-lighter` operator.
    ///
    /// Both channels take `src + dst`, which for premultiplied sources is
    /// exactly weighted addition of the colours *and* their coverages. Use it
    /// to accumulate isolated layers over transparent black
    /// ([`IsolatedLayer`](crate::layout::IsolatedLayer)): layers whose weights
    /// sum to `1` then reproduce identical content exactly, where source-over
    /// would sag toward whatever lay beneath. Adding onto opaque scene content
    /// instead is the mistake this operator invites — the destination must be
    /// an isolated accumulation, or the backdrop is counted twice.
    pub fn create_premult_add_variant(
        &self,
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
    ) -> PremultCompositePipeline {
        self.create_premult_variant(
            device,
            target_format,
            wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            },
            "Premultiplied Add",
        )
    }

    fn create_premult_variant(
        &self,
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        blend: wgpu::BlendState,
        label: &str,
    ) -> PremultCompositePipeline {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Blit Shader (Premultiplied Composite Variant)"),
            source: wgpu::ShaderSource::Wgsl(
                crate::backend::shaders::compose(include_str!("../shaders/blit.wgsl")).into(),
            ),
        });

        // Reuse group 0 (uniforms) and group 1 (source texture) layouts.
        let uniform_layout = self.copy_pipeline.get_bind_group_layout(0);
        let texture_layout = self.copy_pipeline.get_bind_group_layout(1);

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(&format!("{label} Pipeline Layout")),
            bind_group_layouts: &[Some(&uniform_layout), Some(&texture_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(&format!("{label} Pipeline")),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_premult_composite"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        PremultCompositePipeline {
            pipeline,
            source_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(&format!("{label} Source Sampler")),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                ..Default::default()
            }),
            source_bind_group_layout: texture_layout,
            uniform_pool: super::UniformSlotPool::default(),
        }
    }
}

/// Pipeline variant for alpha-masked blit compositing.
///
/// Composites a source texture (children content) multiplied by an alpha mask
/// texture (SDF shape rendered to R8Unorm). Created by
/// [`BlitPipeline::create_masked_variant`].
///
/// # Bind Groups
///
/// - Group 0: Uniforms (same layout as [`BlitPipeline`])
/// - Group 1: Source texture + sampler (children content)
/// - Group 2: Mask texture + sampler (R8 alpha mask)
pub struct MaskedBlitPipeline {
    pipeline: wgpu::RenderPipeline,
    mask_bind_group_layout: wgpu::BindGroupLayout,
    mask_sampler: wgpu::Sampler,
    source_sampler: wgpu::Sampler,
    source_bind_group_layout: wgpu::BindGroupLayout,
    uniform_pool: super::UniformSlotPool,
}

impl MaskedBlitPipeline {
    /// Rewinds the per-frame uniform slot pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
    }

    /// Encodes a masked blit pass.
    ///
    /// Renders the source texture to the destination rectangle, with alpha
    /// modulated by the mask texture. Both textures are sampled using the
    /// same UV coordinates (derived from the positioned quad).
    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &MaskedBlitParams<'_>,
    ) {
        self.encode_inner(encoder, device, None, params);
    }

    /// Like [`encode`](Self::encode), reusing a slot from the per-frame uniform
    /// pool so repeated masked blits make zero GPU buffer allocations in steady
    /// state.
    pub(crate) fn encode_pooled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &MaskedBlitParams<'_>,
    ) {
        self.encode_inner(encoder, device, Some(queue), params);
    }

    fn encode_inner(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        params: &MaskedBlitParams<'_>,
    ) {
        // Build clip rect from dest_rect for SDF corner masking
        let clip_rect = if params.corner_radii != [0.0; 4] {
            params.dest_rect
        } else {
            [0.0, 0.0, 0.0, 0.0]
        };

        let uniforms = BlitUniforms {
            // White tint (no rgb mix); opacity is applied to the output alpha.
            tint: [1.0, 1.0, 1.0, 1.0],
            source_rect: params.source_rect,
            clip_rect,
            corner_radii: params.corner_radii,
            dest_rect: params.dest_rect,
            viewport_size: params.viewport_size,
            opacity: params.opacity,
            // The masked-blit source is always an RTT rendered over a
            // transparent clear (alpha-mask content passes), so its fringes
            // hold premultiplied color; un-premultiply in the shader so the
            // straight-alpha blend doesn't weight them by alpha twice.
            source_premultiplied: 1.0,
        };

        let uniform_layout = self.pipeline.get_bind_group_layout(0);
        let uniform_bind_group = match queue {
            Some(queue) => self.uniform_pool.acquire(
                device,
                queue,
                "Masked Blit Uniform Slot",
                &uniforms,
                |buffer| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Masked Blit Uniform Bind Group"),
                        layout: &uniform_layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        }],
                    })
                },
            ),
            None => super::uniform_bind_group(
                device,
                &uniform_layout,
                "Masked Blit Uniform Bind Group",
                &uniforms,
            ),
        };

        // Source texture bind group (group 1)
        let source_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Masked Blit Source Bind Group"),
            layout: &self.source_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(params.source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.source_sampler),
                },
            ],
        });

        // Mask texture bind group (group 2)
        let mask_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Masked Blit Mask Bind Group"),
            layout: &self.mask_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(params.mask),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.mask_sampler),
                },
            ],
        });

        let load_op = if params.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Masked Blit Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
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
            multiview_mask: None,
        });

        if let Some(rect) = params.scissor_rect {
            match clamp_scissor_rect(
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                params.viewport_size[0] as u32,
                params.viewport_size[1] as u32,
            ) {
                Some((x, y, w, h)) => render_pass.set_scissor_rect(x, y, w, h),
                None => return,
            }
        }

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &source_bind_group, &[]);
        render_pass.set_bind_group(2, &mask_bind_group, &[]);
        // 6 vertices for positioned quad
        render_pass.draw(0..6, 0..1);
    }
}

/// Pipeline variant for premultiplied-alpha layer-filter compositing.
///
/// Composites a **premultiplied** source (a filtered layer's RTT — see the filter
/// plan §5.8) into the parent scene with `PREMULTIPLIED_ALPHA_BLENDING`, scaling all
/// four channels by the layer opacity and the inherited ancestor clip. Created by
/// [`BlitPipeline::create_premult_composite_variant`].
///
/// # Bind Groups
///
/// - Group 0: Uniforms (same layout as [`BlitPipeline`])
/// - Group 1: Source texture + sampler (the premultiplied layer RTT)
pub struct PremultCompositePipeline {
    pipeline: wgpu::RenderPipeline,
    source_sampler: wgpu::Sampler,
    source_bind_group_layout: wgpu::BindGroupLayout,
    uniform_pool: super::UniformSlotPool,
}

impl PremultCompositePipeline {
    /// Rewinds the per-frame uniform slot pool at the start of a new frame.
    pub(crate) fn reset_uniform_pool(&self) {
        self.uniform_pool.reset();
    }

    /// Encodes a premultiplied-alpha composite pass.
    ///
    /// Renders the premultiplied source to `dest_rect`, scaling every channel by
    /// `opacity` and the inherited ancestor clip (SDF rounded clip and/or scissor),
    /// then blends it over the target with premultiplied "over". Uses an isolated
    /// uniform buffer so multiple composites can share one command encoder without
    /// the deferred-write clobber.
    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        params: &PremultCompositeParams<'_>,
    ) {
        self.encode_inner(encoder, device, None, params);
    }

    /// Like [`encode`](Self::encode), reusing a slot from the per-frame uniform
    /// pool so repeated composites make zero GPU buffer allocations in steady
    /// state.
    pub(crate) fn encode_pooled(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &PremultCompositeParams<'_>,
    ) {
        self.encode_inner(encoder, device, Some(queue), params);
    }

    fn encode_inner(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        params: &PremultCompositeParams<'_>,
    ) {
        let uniforms = BlitUniforms {
            tint: [1.0, 1.0, 1.0, params.opacity],
            source_rect: params.source_rect,
            clip_rect: params.clip_rect,
            corner_radii: params.clip_corner_radii,
            dest_rect: params.dest_rect,
            viewport_size: params.viewport_size,
            // fs_premult_composite carries the layer opacity in tint.a and its
            // source is premultiplied by construction; these two fields belong
            // to the straight-alpha entry points and are neutral here.
            opacity: 1.0,
            source_premultiplied: 1.0,
        };

        let uniform_layout = self.pipeline.get_bind_group_layout(0);
        let uniform_bind_group = match queue {
            Some(queue) => self.uniform_pool.acquire(
                device,
                queue,
                "Premultiplied Composite Uniform Slot",
                &uniforms,
                |buffer| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Premultiplied Composite Uniform Bind Group"),
                        layout: &uniform_layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        }],
                    })
                },
            ),
            None => super::uniform_bind_group(
                device,
                &uniform_layout,
                "Premultiplied Composite Uniform Bind Group",
                &uniforms,
            ),
        };

        let source_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Premultiplied Composite Source Bind Group"),
            layout: &self.source_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(params.source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.source_sampler),
                },
            ],
        });

        let load_op = if params.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Premultiplied Composite Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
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
            multiview_mask: None,
        });

        // Inherited sharp rectangular ancestor clip — the scissor.
        if let Some(rect) = params.scissor_rect {
            match clamp_scissor_rect(
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                params.viewport_size[0] as u32,
                params.viewport_size[1] as u32,
            ) {
                Some((x, y, w, h)) => render_pass.set_scissor_rect(x, y, w, h),
                // Clip fully outside the viewport — nothing to composite.
                None => return,
            }
        }

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &source_bind_group, &[]);
        // 6 vertices for the positioned quad.
        render_pass.draw(0..6, 0..1);
    }
}

/// Sendable bind-group layouts for compiling [`MaskedBlitPipeline`] off-thread.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(crate) struct MaskedBlitContext {
    uniform_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
}

#[cfg(not(target_arch = "wasm32"))]
impl MaskedBlitContext {
    pub(crate) fn build(
        self,
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
    ) -> MaskedBlitPipeline {
        build_masked_blit_pipeline(
            device,
            target_format,
            self.uniform_layout,
            self.texture_layout,
        )
    }
}

fn build_masked_blit_pipeline(
    device: &wgpu::Device,
    target_format: wgpu::TextureFormat,
    uniform_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
) -> MaskedBlitPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Blit Shader (Masked Variant)"),
        source: wgpu::ShaderSource::Wgsl(
            crate::backend::shaders::compose(include_str!("../shaders/blit.wgsl")).into(),
        ),
    });

    let mask_bind_group_layout =
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Masked Blit Mask Bind Group Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Masked Blit Pipeline Layout"),
        bind_group_layouts: &[
            Some(&uniform_layout),
            Some(&texture_layout),
            Some(&mask_bind_group_layout),
        ],
        immediate_size: 0,
    });

    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Masked Blit Pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_masked_blit"),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });

    let mask_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("Masked Blit Mask Sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    });

    MaskedBlitPipeline {
        pipeline,
        mask_bind_group_layout,
        mask_sampler,
        source_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Masked Blit Source Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        }),
        source_bind_group_layout: texture_layout,
        uniform_pool: super::UniformSlotPool::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blit_uniforms_default() {
        let uniforms = BlitUniforms::default();
        assert_eq!(uniforms.tint, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(uniforms.source_rect, [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn blit_uniforms_size() {
        // Verify uniform struct is 96 bytes (24 x f32)
        // tint(4) + source_rect(4) + clip_rect(4) + corner_radii(4) + dest_rect(4) + viewport_size(2) + opacity(1) + padding(1)
        assert_eq!(std::mem::size_of::<BlitUniforms>(), 96);
    }

    #[test]
    fn blit_uniforms_default_dest_rect_fullscreen() {
        let uniforms = BlitUniforms::default();
        // width=0 means fullscreen mode
        assert_eq!(uniforms.dest_rect[2], 0.0);
    }

    #[test]
    fn blit_uniforms_positioned_mode() {
        let uniforms = BlitUniforms {
            dest_rect: [100.0, 50.0, 400.0, 300.0],
            viewport_size: [1920.0, 1080.0],
            ..Default::default()
        };
        // width > 0 means positioned mode
        assert!(uniforms.dest_rect[2] > 0.0);
        assert_eq!(uniforms.viewport_size, [1920.0, 1080.0]);
    }

    #[test]
    fn blit_uniforms_default_clip_rect_disabled() {
        let uniforms = BlitUniforms::default();
        // (0, 0, 0, 0) means masking is disabled
        assert_eq!(uniforms.clip_rect, [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn blit_uniforms_default_corner_radii_sharp() {
        let uniforms = BlitUniforms::default();
        assert_eq!(uniforms.corner_radii, [0.0; 4]);
    }

    #[test]
    fn blit_uniforms_source_rect_full_texture() {
        let uniforms = BlitUniforms::default();
        // [0, 0, 1, 1] samples the entire texture in UV space
        assert_eq!(uniforms.source_rect[0], 0.0); // x
        assert_eq!(uniforms.source_rect[1], 0.0); // y
        assert_eq!(uniforms.source_rect[2], 1.0); // width
        assert_eq!(uniforms.source_rect[3], 1.0); // height
    }

    #[test]
    fn blit_uniforms_custom_source_rect() {
        let uniforms = BlitUniforms {
            source_rect: [0.25, 0.25, 0.5, 0.5], // Center quarter
            ..Default::default()
        };
        assert!((uniforms.source_rect[0] - 0.25).abs() < 0.001);
        assert!((uniforms.source_rect[2] - 0.5).abs() < 0.001);
    }

    #[test]
    fn blit_uniforms_custom_clip_rect() {
        let uniforms = BlitUniforms {
            clip_rect: [100.0, 50.0, 200.0, 150.0],
            ..Default::default()
        };
        assert!((uniforms.clip_rect[0] - 100.0).abs() < 0.001);
        assert!((uniforms.clip_rect[1] - 50.0).abs() < 0.001);
        assert!((uniforms.clip_rect[2] - 200.0).abs() < 0.001);
        assert!((uniforms.clip_rect[3] - 150.0).abs() < 0.001);
    }

    #[test]
    fn blit_uniforms_custom_corner_radii() {
        let uniforms = BlitUniforms {
            corner_radii: [5.0, 10.0, 15.0, 20.0],
            ..Default::default()
        };
        assert!((uniforms.corner_radii[0] - 5.0).abs() < 0.001); // top-left
        assert!((uniforms.corner_radii[1] - 10.0).abs() < 0.001); // top-right
        assert!((uniforms.corner_radii[2] - 15.0).abs() < 0.001); // bottom-right
        assert!((uniforms.corner_radii[3] - 20.0).abs() < 0.001); // bottom-left
    }

    #[test]
    fn blit_uniforms_tint_opaque_white() {
        let uniforms = BlitUniforms::default();
        assert_eq!(uniforms.tint[3], 1.0); // Alpha is 1.0
    }

    #[test]
    fn blit_uniforms_tint_semi_transparent() {
        let uniforms = BlitUniforms {
            tint: [1.0, 1.0, 1.0, 0.5],
            ..Default::default()
        };
        assert!((uniforms.tint[3] - 0.5).abs() < 0.001);
    }

    #[test]
    fn blit_uniforms_tint_colored() {
        let uniforms = BlitUniforms {
            tint: [1.0, 0.5, 0.0, 1.0], // Orange
            ..Default::default()
        };
        assert!((uniforms.tint[0] - 1.0).abs() < 0.001); // R
        assert!((uniforms.tint[1] - 0.5).abs() < 0.001); // G
        assert!((uniforms.tint[2] - 0.0).abs() < 0.001); // B
    }

    #[test]
    fn blit_uniforms_pod_zeroable() {
        // Verify the struct can be safely zeroed (for bytemuck)
        let zeroed: BlitUniforms = bytemuck::Zeroable::zeroed();
        assert_eq!(zeroed.tint, [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(zeroed.source_rect, [0.0, 0.0, 0.0, 0.0]);
    }

    // NDC conversion math tests (verifying shader logic)
    // Formula: ndc_x = (px / viewport_w) * 2.0 - 1.0
    //          ndc_y = 1.0 - (py / viewport_h) * 2.0

    fn pixel_to_ndc(px: f32, py: f32, viewport_w: f32, viewport_h: f32) -> (f32, f32) {
        let ndc_x = (px / viewport_w) * 2.0 - 1.0;
        let ndc_y = 1.0 - (py / viewport_h) * 2.0;
        (ndc_x, ndc_y)
    }

    #[test]
    fn ndc_conversion_top_left() {
        let (ndc_x, ndc_y) = pixel_to_ndc(0.0, 0.0, 1920.0, 1080.0);
        assert!((ndc_x - (-1.0)).abs() < 0.001);
        assert!((ndc_y - 1.0).abs() < 0.001);
    }

    #[test]
    fn ndc_conversion_top_right() {
        let (ndc_x, ndc_y) = pixel_to_ndc(1920.0, 0.0, 1920.0, 1080.0);
        assert!((ndc_x - 1.0).abs() < 0.001);
        assert!((ndc_y - 1.0).abs() < 0.001);
    }

    #[test]
    fn ndc_conversion_bottom_left() {
        let (ndc_x, ndc_y) = pixel_to_ndc(0.0, 1080.0, 1920.0, 1080.0);
        assert!((ndc_x - (-1.0)).abs() < 0.001);
        assert!((ndc_y - (-1.0)).abs() < 0.001);
    }

    #[test]
    fn ndc_conversion_bottom_right() {
        let (ndc_x, ndc_y) = pixel_to_ndc(1920.0, 1080.0, 1920.0, 1080.0);
        assert!((ndc_x - 1.0).abs() < 0.001);
        assert!((ndc_y - (-1.0)).abs() < 0.001);
    }

    #[test]
    fn ndc_conversion_center() {
        let (ndc_x, ndc_y) = pixel_to_ndc(960.0, 540.0, 1920.0, 1080.0);
        assert!((ndc_x - 0.0).abs() < 0.001);
        assert!((ndc_y - 0.0).abs() < 0.001);
    }

    #[test]
    fn ndc_conversion_quarter_rect() {
        // A 480x270 rect at (240, 135) should map to (-0.75, 0.75) to (-0.25, 0.5)
        let (x0, y0) = pixel_to_ndc(240.0, 135.0, 1920.0, 1080.0);
        let (x1, y1) = pixel_to_ndc(720.0, 405.0, 1920.0, 1080.0);
        assert!((x0 - (-0.75)).abs() < 0.001);
        assert!((y0 - 0.75).abs() < 0.001);
        assert!((x1 - (-0.25)).abs() < 0.001);
        assert!((y1 - 0.25).abs() < 0.001);
    }
}
