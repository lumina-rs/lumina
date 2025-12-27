//! Blit (copy/composite) pipeline.
//!
//! Used for copying textures between render targets and final compositing.

use std::cell::{Ref, RefCell};
use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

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
    /// Padding for 16-byte alignment.
    pub _padding: [f32; 2],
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
            _padding: [0.0; 2],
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
    /// Only used when scissor_rect is Some. Set to [0.0; 4] for sharp corners.
    pub corner_radii: [f32; 4],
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
    /// Whether to clear the target before blitting.
    pub clear: bool,
}

/// Pipeline for blitting textures.
///
/// # Performance: Bind Group Caching
///
/// This pipeline caches bind groups keyed by texture view pointer address.
/// This eliminates per-frame bind group allocations during blit passes.
/// Call [`clear_bind_group_cache`](Self::clear_bind_group_cache) when
/// render targets are resized/recreated.
pub struct BlitPipeline {
    copy_pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Cached bind groups keyed by texture view pointer address.
    /// Uses RefCell for interior mutability to allow caching with &self.
    cached_bind_groups: RefCell<HashMap<usize, wgpu::BindGroup>>,
}

impl BlitPipeline {
    /// Creates a new blit pipeline.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Blit Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/blit.wgsl").into()),
        });

        // Create uniform bind group layout (group 0)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Blit Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        // Create texture bind group layout (group 1)
        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Blit Texture Bind Group Layout"),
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
            label: Some("Blit Pipeline Layout"),
            bind_group_layouts: &[&uniform_bind_group_layout, &texture_bind_group_layout],
            push_constant_ranges: &[],
        });

        // Copy pipeline (no blending)
        let copy_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Blit Copy Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_copy"),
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
            multiview: None,
            cache: None,
        });

        // Create uniform buffer
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Blit Uniform Buffer"),
            size: std::mem::size_of::<BlitUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create uniform bind group
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blit Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        // Create sampler
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Blit Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        Self {
            copy_pipeline,
            uniform_buffer,
            uniform_bind_group,
            texture_bind_group_layout,
            sampler,
            cached_bind_groups: RefCell::new(HashMap::new()),
        }
    }

    /// Creates a bind group for a source texture.
    ///
    /// Note: Prefer [`ensure_bind_group_cached`](Self::ensure_bind_group_cached)
    /// for cached access.
    pub fn create_texture_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blit Source Texture Bind Group"),
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    /// Gets or creates a cached bind group for the texture view.
    ///
    /// This avoids per-frame bind group allocations by caching based on the
    /// texture view pointer address. Uses interior mutability for ergonomic API.
    ///
    /// Returns a `Ref` to the bind group that must be held during the render pass.
    fn get_or_create_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
    ) -> Ref<'_, wgpu::BindGroup> {
        let key = texture_view as *const _ as usize;

        // Ensure the bind group exists (mutable borrow scope)
        {
            let mut cache = self.cached_bind_groups.borrow_mut();
            cache.entry(key).or_insert_with(|| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Blit Source Texture Bind Group (Cached)"),
                    layout: &self.texture_bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(texture_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                    ],
                })
            });
        }

        // Return a mapped Ref to the bind group
        Ref::map(self.cached_bind_groups.borrow(), |cache| {
            // Invariant: we just inserted this key above
            cache.get(&key).expect("bind group was just inserted")
        })
    }

    /// Clears the bind group cache.
    ///
    /// Call this when render targets are resized or recreated to avoid
    /// holding references to stale texture views.
    pub fn clear_bind_group_cache(&self) {
        self.cached_bind_groups.borrow_mut().clear();
    }

    /// Returns the number of cached bind groups.
    ///
    /// Useful for debugging and performance monitoring.
    pub fn cached_bind_group_count(&self) -> usize {
        self.cached_bind_groups.borrow().len()
    }

    /// Updates the uniform buffer.
    pub fn update_uniforms(&self, queue: &wgpu::Queue, uniforms: &BlitUniforms) {
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(uniforms));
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

    /// Encodes a copy pass from source to target.
    ///
    /// This method uses bind group caching for improved performance.
    /// The bind group is cached based on the source texture view pointer.
    pub fn encode_copy(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &BlitCopyParams<'_>,
    ) {
        let (clip_rect, corner_radii) = if let Some(rect) = params.scissor_rect {
            (
                [rect[0] as f32, rect[1] as f32, rect[2] as f32, rect[3] as f32],
                params.corner_radii,
            )
        } else {
            ([0.0, 0.0, 0.0, 0.0], [0.0; 4])
        };

        let uniforms = BlitUniforms {
            tint: params.tint,
            source_rect: params.source_rect.unwrap_or([0.0, 0.0, 1.0, 1.0]),
            clip_rect,
            corner_radii,
            dest_rect: [0.0, 0.0, 0.0, 0.0], // width=0 means fullscreen mode
            viewport_size: [0.0, 0.0],
            _padding: [0.0; 2],
        };
        self.update_uniforms(queue, &uniforms);

        // Get or create cached bind group
        let bind_group = self.get_or_create_bind_group(device, params.source);

        let load_op = if params.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Blit Copy Pass"),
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
        });

        // Set scissor rect if provided (for region-specific blitting)
        if let Some(rect) = params.scissor_rect {
            if let Some((x, y, w, h)) = clamp_scissor_rect(rect[0], rect[1], rect[2], rect[3], params.viewport_width, params.viewport_height) {
                render_pass.set_scissor_rect(x, y, w, h);
            } else {
                // Scissor rect fully outside viewport, skip rendering
                return;
            }
        }

        render_pass.set_pipeline(&self.copy_pipeline);
        render_pass.set_bind_group(0, &self.uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Encodes a copy pass with isolated uniform data.
    ///
    /// This method creates a temporary uniform buffer and bind group for each invocation,
    /// avoiding the GPU race condition that occurs when multiple blits with different
    /// source_rect values are encoded into the same command encoder.
    ///
    /// Use this method when you need to call multiple blits with different source_rect
    /// values within the same command encoder submission.
    pub fn encode_copy_isolated(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        _queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &BlitCopyParams<'_>,
    ) {
        let (clip_rect, corner_radii) = if let Some(rect) = params.scissor_rect {
            (
                [rect[0] as f32, rect[1] as f32, rect[2] as f32, rect[3] as f32],
                params.corner_radii,
            )
        } else {
            ([0.0, 0.0, 0.0, 0.0], [0.0; 4])
        };

        let uniforms = BlitUniforms {
            tint: params.tint,
            source_rect: params.source_rect.unwrap_or([0.0, 0.0, 1.0, 1.0]),
            clip_rect,
            corner_radii,
            dest_rect: [0.0, 0.0, 0.0, 0.0], // width=0 means fullscreen mode
            viewport_size: [0.0, 0.0],
            _padding: [0.0; 2],
        };

        // Create a temporary uniform buffer for this specific blit
        let temp_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Blit Temp Uniform Buffer"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        // Create a temporary bind group for the uniforms
        let uniform_bind_group_layout = self.copy_pipeline.get_bind_group_layout(0);
        let temp_uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blit Temp Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: temp_uniform_buffer.as_entire_binding(),
            }],
        });

        // Get or create cached bind group
        let bind_group = self.get_or_create_bind_group(device, params.source);

        let load_op = if params.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Blit Copy Pass (Isolated)"),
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
        });

        // Set scissor rect if provided
        if let Some(rect) = params.scissor_rect {
            if let Some((x, y, w, h)) = clamp_scissor_rect(rect[0], rect[1], rect[2], rect[3], params.viewport_width, params.viewport_height) {
                render_pass.set_scissor_rect(x, y, w, h);
            } else {
                // Scissor rect fully outside viewport, skip rendering
                return;
            }
        }

        render_pass.set_pipeline(&self.copy_pipeline);
        render_pass.set_bind_group(0, &temp_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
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
        // Build clip rect from dest_rect for SDF corner masking
        let clip_rect = if params.corner_radii != [0.0; 4] {
            params.dest_rect
        } else {
            [0.0, 0.0, 0.0, 0.0]
        };

        let uniforms = BlitUniforms {
            tint: [1.0, 1.0, 1.0, params.opacity],
            source_rect: params.source_rect,
            clip_rect,
            corner_radii: params.corner_radii,
            dest_rect: params.dest_rect,
            viewport_size: params.viewport_size,
            _padding: [0.0; 2],
        };

        // Create isolated uniform buffer for this blit
        let temp_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Blit Positioned Uniform Buffer"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let uniform_bind_group_layout = self.copy_pipeline.get_bind_group_layout(0);
        let temp_uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Blit Positioned Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: temp_uniform_buffer.as_entire_binding(),
            }],
        });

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
        });

        render_pass.set_pipeline(&self.copy_pipeline);
        render_pass.set_bind_group(0, &temp_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &*bind_group, &[]);
        // 6 vertices for positioned quad (vs 3 for fullscreen triangle)
        render_pass.draw(0..6, 0..1);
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
        // tint(4) + source_rect(4) + clip_rect(4) + corner_radii(4) + dest_rect(4) + viewport_size(2) + padding(2)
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
