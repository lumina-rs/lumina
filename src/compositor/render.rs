//! Unified render implementation.
//!
//! This module contains the new unified render API that replaces the multiple
//! legacy render methods (`render`, `render_overlay`, `render_with_backdrop`,
//! `render_with_backdrop_regions`).

use crate::backend::buffers::QuadInstance;
use crate::backend::pipelines::{
    BlitCopyParams, BlurPassParams, KawasePipeline, MaterialCompositeParams,
    TemporalCompositeParams, Uniforms,
};
use crate::compositor::config::BlurAlgorithm;
use crate::compositor::error::CompositorError;
use crate::compositor::region_blur_pool::{ExpandedRect, RegionBlurPool, DEFAULT_MAX_REGIONS};
use crate::compositor::request::RenderRequest;
use crate::compositor::Compositor;

impl Compositor {
    /// Renders a frame using the unified render API.
    ///
    /// This is the primary render entry point that automatically selects the optimal
    /// render path based on the request configuration:
    ///
    /// - **No backdrop**: Fast single-pass rendering
    /// - **With backdrop**: Multi-pass rendering with blur effects
    ///
    /// All coordinates in the request should be in **logical pixels**. The compositor
    /// automatically scales them to physical pixels based on the configured scale factor.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Simple rendering
    /// compositor.render(&device, &queue, RenderRequest {
    ///     encoder: &mut encoder,
    ///     output: &view,
    ///     quads: &quads,
    ///     clear_color: wgpu::Color::BLACK,
    ///     time: elapsed,
    ///     damage: None,
    ///     texture: None,
    ///     backdrop: None,
    /// })?;
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if the compositor hasn't been
    /// initialized with GPU resources.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: RenderRequest,
    ) -> Result<(), CompositorError> {
        // Fast path: no backdrop effects
        if request.is_simple() {
            return self.render_simple(device, queue, request);
        }

        // Backdrop path: multi-pass rendering with blur
        self.render_with_backdrop_impl(device, queue, request)
    }

    /// Fast-path rendering without backdrop effects.
    fn render_simple(
        &mut self,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: RenderRequest,
    ) -> Result<(), CompositorError> {
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;

        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;

        // Update SDF uniforms
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time: request.time,
            _padding: 0.0,
        };
        resources.sdf_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload quad instances
        let count = request.quads.len();
        if count > 0 {
            self.state.scale_and_upload_quads(queue, &resources.instance_buffer, request.quads);
        }

        // Create render pass
        let mut render_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Simple Render Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: request.output,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(request.clear_color),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        // Apply damage-aware scissor if provided
        if let Some(damage) = request.damage {
            let physical_damage = damage.to_physical(scale);
            if !physical_damage.is_full_viewport(width, height) {
                let (x, y, w, h) = physical_damage.as_scissor_rect();
                let w = w.min(width.saturating_sub(x));
                let h = h.min(height.saturating_sub(y));
                if w > 0 && h > 0 {
                    render_pass.set_scissor_rect(x, y, w, h);
                }
            }
        }

        // Draw quads
        if count > 0 {
            let tex_bind_group = request
                .texture
                .unwrap_or_else(|| resources.sdf_pipeline.dummy_texture_bind_group());
            render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, resources.sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, tex_bind_group, &[]);
            render_pass.set_bind_group(2, resources.sdf_pipeline.late_uniform_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, resources.instance_buffer.slice(..));
            render_pass.draw(0..6, 0..count as u32);
        }

        // Also render foreground if present (even in "simple" mode)
        if let Some(ref backdrop) = request.backdrop
            && !backdrop.foreground.is_empty()
        {
            drop(render_pass);
            self.render_foreground(queue, request.encoder, request.output, backdrop.foreground, request.time)?;
        }

        Ok(())
    }

    /// Multi-pass rendering with backdrop blur effects.
    ///
    /// This implementation uses per-region blur targets from the RegionBlurPool
    /// to avoid artifacts when multiple regions have different blur configurations.
    fn render_with_backdrop_impl(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: RenderRequest,
    ) -> Result<(), CompositorError> {
        let backdrop = request.backdrop.as_ref().ok_or(CompositorError::NotInitialized)?;

        // Validate blur pipeline availability
        {
            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
            if !resources.has_any_blur_pipeline() {
                return Err(CompositorError::MissingPipeline {
                    pipeline: crate::backend::pipelines::Pipeline::Kawase,
                    effect: "backdrop blur".to_string(),
                    hint: "Use PipelineSet::standard() or add Pipeline::Kawase/Blur/DualFilter to your pipeline set".to_string(),
                });
            }
        }

        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let time = request.time;

        // Calculate logical viewport size
        let logical_width = width as f32 / scale;
        let logical_height = height as f32 / scale;

        // Get blur target dimensions
        let blur_size = {
            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
            resources.render_targets.blur_size()
        };
        let (blur_width, blur_height) = blur_size;

        // Lazy-initialize region blur pool if needed
        {
            let format = self.state.surface_format.ok_or(CompositorError::NotInitialized)?;
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
            if resources.region_blur_pool.is_none() {
                resources.region_blur_pool = Some(RegionBlurPool::new(
                    device,
                    DEFAULT_MAX_REGIONS,
                    blur_width,
                    blur_height,
                    format,
                ));
            }
        }

        // Validate capacity
        {
            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
            let pool = resources.region_blur_pool.as_ref().ok_or(CompositorError::NotInitialized)?;
            if !pool.has_capacity_for(backdrop.regions.len()) {
                return Err(CompositorError::TooManyBackdropRegions {
                    requested: backdrop.regions.len(),
                    capacity: pool.capacity(),
                });
            }
        }

        // =========================================================================
        // Pass 1: Render background to scene target
        // =========================================================================
        {
            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;

            // Update SDF uniforms
            let uniforms = Uniforms {
                viewport_size: [width as f32, height as f32],
                time,
                _padding: 0.0,
            };
            resources.sdf_pipeline.update_uniforms(queue, &uniforms);

            let scene_view = &resources.render_targets.scene.view;

            // Scale and upload background instances
            self.state.scale_and_upload_quads(queue, &resources.instance_buffer, request.quads);
            let count = request.quads.len();

            let mut render_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Lumina Background Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: scene_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(request.clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            if count > 0 {
                let tex_bind_group = request
                    .texture
                    .unwrap_or_else(|| resources.sdf_pipeline.dummy_texture_bind_group());
                render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                render_pass.set_bind_group(0, resources.sdf_pipeline.uniform_bind_group(), &[]);
                render_pass.set_bind_group(1, tex_bind_group, &[]);
                render_pass.set_bind_group(2, resources.sdf_pipeline.late_uniform_bind_group(), &[]);
                render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, resources.instance_buffer.slice(..));
                render_pass.draw(0..6, 0..count as u32);
            }
        }

        // =========================================================================
        // Blit the sharp background to the output
        // =========================================================================
        {
            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
            let scene_view = &resources.render_targets.scene.view;

            resources.blit_pipeline.encode_copy_isolated(
                request.encoder,
                queue,
                device,
                &BlitCopyParams {
                    source: scene_view,
                    target: request.output,
                    tint: [1.0, 1.0, 1.0, 1.0],
                    clear: true,
                    scissor_rect: None,
                    source_rect: None,
                    corner_radii: [0.0; 4],
                },
            );
        }

        // =========================================================================
        // Phase 1: Blit each region's expanded area to its dedicated blur target
        // =========================================================================
        let mut expanded_rects = Vec::with_capacity(backdrop.regions.len());
        for (i, region) in backdrop.regions.iter().enumerate() {
            let config = &region.config;

            // Calculate expanded rect with padding for clean blur edges
            let expanded = ExpandedRect::new(
                region.rect,
                config.blur_radius,
                (logical_width, logical_height),
            );
            expanded_rects.push(expanded);

            // Source UV rect: sample just this region from the scene texture
            let source_uv = expanded.source_uv_rect((logical_width, logical_height));

            // Blit scene[expanded_rect] → pool.blur_a[i]
            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
            let scene_view = &resources.render_targets.scene.view;
            let pool = resources.region_blur_pool.as_ref().ok_or(CompositorError::NotInitialized)?;

            resources.blit_pipeline.encode_copy_isolated(
                request.encoder,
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

        // =========================================================================
        // Phase 2: Blur each region's target
        // =========================================================================
        let mut blur_results_in_a = Vec::with_capacity(backdrop.regions.len());
        for (i, region) in backdrop.regions.iter().enumerate() {
            let config = &region.config;

            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
            let pool = resources.region_blur_pool.as_ref().ok_or(CompositorError::NotInitialized)?;
            let blur_a = pool.blur_a_view(i);
            let blur_b = pool.blur_b_view(i);

            let result_in_a = match config.algorithm {
                BlurAlgorithm::Gaussian => {
                    if let Some(ref blur_pipeline) = resources.blur_pipeline {
                        let sigma = config.blur_radius;

                        blur_pipeline.encode_horizontal_pass(
                            request.encoder,
                            queue,
                            device,
                            &BlurPassParams {
                                source: blur_a,
                                target: blur_b,
                                width: blur_width,
                                height: blur_height,
                                sigma,
                            },
                        );
                        blur_pipeline.encode_vertical_pass(
                            request.encoder,
                            queue,
                            device,
                            &BlurPassParams {
                                source: blur_b,
                                target: blur_a,
                                width: blur_width,
                                height: blur_height,
                                sigma,
                            },
                        );
                        true
                    } else {
                        true // No blur applied, result stays in A
                    }
                }
                BlurAlgorithm::Kawase | BlurAlgorithm::DualFilter => {
                    // Use Kawase for both (DualFilter falls back to Kawase in per-region mode)
                    if let Some(ref kawase_pipeline) = resources.kawase_pipeline {
                        let iterations = KawasePipeline::radius_to_iterations(config.blur_radius);

                        kawase_pipeline.encode_blur_isolated(
                            request.encoder,
                            device,
                            blur_a,
                            blur_b,
                            blur_width,
                            blur_height,
                            iterations,
                            config.linear_space,
                        )
                    } else {
                        true // No blur applied, result stays in A
                    }
                }
            };
            blur_results_in_a.push(result_in_a);
        }

        // =========================================================================
        // Phase 3: Composite each region to the output
        // =========================================================================
        for (i, region) in backdrop.regions.iter().enumerate() {
            let config = &region.config;
            let expanded = &expanded_rects[i];

            let (rx, ry, rw, rh) = region.bounds();

            // Scale original rect to physical pixels for scissor
            let physical_rect_f = [rx * scale, ry * scale, rw * scale, rh * scale];
            let physical_rect = [
                physical_rect_f[0] as u32,
                physical_rect_f[1] as u32,
                physical_rect_f[2].ceil() as u32,
                physical_rect_f[3].ceil() as u32,
            ];

            // Calculate adjusted source_rect that compensates for scissor position
            let adjusted_source_rect = expanded
                .adjusted_source_rect_for_scissor(physical_rect_f, (width as f32, height as f32));

            // Scale corner radii to physical pixels
            let physical_corner_radii = [
                region.corner_radii[0] * scale,
                region.corner_radii[1] * scale,
                region.corner_radii[2] * scale,
                region.corner_radii[3] * scale,
            ];

            // Check if this region uses adaptive vibrancy
            if let Some(ref adaptive_config) = config.adaptive {
                // Adaptive path: use temporal composite with history blending
                self.composite_region_adaptive(
                    device,
                    queue,
                    request.encoder,
                    request.output,
                    i,
                    blur_results_in_a[i],
                    config,
                    adaptive_config,
                    adjusted_source_rect,
                    physical_rect,
                    physical_corner_radii,
                    time,
                )?;
            } else {
                // Standard path: single-sample vibrancy
                self.composite_region_standard(
                    device,
                    queue,
                    request.encoder,
                    request.output,
                    i,
                    blur_results_in_a[i],
                    config,
                    adjusted_source_rect,
                    physical_rect,
                    physical_corner_radii,
                    time,
                )?;
            }
        }

        // =========================================================================
        // Pass 4: Render foreground on top
        // =========================================================================
        if !backdrop.foreground.is_empty() {
            self.render_foreground(queue, request.encoder, request.output, backdrop.foreground, time)?;
        }

        Ok(())
    }

    /// Renders foreground quads on top of existing content.
    fn render_foreground(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        foreground: &[QuadInstance],
        time: f32,
    ) -> Result<(), CompositorError> {
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let (width, height) = self.state.physical_size;

        // Update uniforms
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        resources.sdf_pipeline.update_uniforms(queue, &uniforms);

        // Upload foreground instances
        self.state.scale_and_upload_quads(queue, &resources.instance_buffer, foreground);
        let count = foreground.len();

        // Render pass (blend on top)
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Foreground Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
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

        render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
        render_pass.set_bind_group(0, resources.sdf_pipeline.uniform_bind_group(), &[]);
        render_pass.set_bind_group(1, resources.sdf_pipeline.dummy_texture_bind_group(), &[]);
        render_pass.set_bind_group(2, resources.sdf_pipeline.late_uniform_bind_group(), &[]);
        render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, resources.instance_buffer.slice(..));
        render_pass.draw(0..6, 0..count as u32);

        Ok(())
    }

    /// Composites a region using the standard (non-adaptive) path.
    #[allow(clippy::too_many_arguments)]
    fn composite_region_standard(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        region_index: usize,
        blur_result_in_a: bool,
        config: &crate::compositor::BackdropConfig,
        source_rect: [f32; 4],
        physical_rect: [u32; 4],
        physical_corner_radii: [f32; 4],
        time: f32,
    ) -> Result<(), CompositorError> {
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let pool = resources.region_blur_pool.as_ref().ok_or(CompositorError::NotInitialized)?;

        let blur_result_view = if blur_result_in_a {
            pool.blur_a_view(region_index)
        } else {
            pool.blur_b_view(region_index)
        };

        // Check if material effects are needed
        let has_material_effects = (config.vibrancy - 1.0).abs() > 0.001
            || config.brightness.abs() > 0.001
            || config.noise_intensity > 0.001;

        if has_material_effects {
            if let Some(ref material_pipeline) = resources.material_pipeline {
                material_pipeline.encode_composite_with_source_rect(
                    encoder,
                    queue,
                    device,
                    &MaterialCompositeParams {
                        source: blur_result_view,
                        target: output,
                        tint: config.tint.into(),
                        clear: false,
                        vibrancy: config.vibrancy,
                        brightness: config.brightness,
                        noise_intensity: config.noise_intensity,
                        linear_space: config.linear_space,
                        stable_noise: config.noise_stable,
                        blue_noise: config.blue_noise,
                        time,
                        scissor_rect: Some(physical_rect),
                        corner_radii: physical_corner_radii,
                    },
                    source_rect,
                );
            }
        } else {
            // Simple blit with scissor rect and adjusted source_rect UV mapping
            resources.blit_pipeline.encode_copy_isolated(
                encoder,
                queue,
                device,
                &BlitCopyParams {
                    source: blur_result_view,
                    target: output,
                    tint: config.tint.into(),
                    clear: false,
                    scissor_rect: Some(physical_rect),
                    source_rect: Some(source_rect),
                    corner_radii: physical_corner_radii,
                },
            );
        }

        Ok(())
    }

    /// Composites a region using the adaptive (temporal) path.
    ///
    /// This path uses multi-scale sampling and temporal blending for
    /// flicker-free vibrancy over dynamic backdrops.
    #[allow(clippy::too_many_arguments)]
    fn composite_region_adaptive(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        region_index: usize,
        blur_result_in_a: bool,
        config: &crate::compositor::BackdropConfig,
        adaptive_config: &crate::compositor::AdaptiveVibrancyConfig,
        source_rect: [f32; 4],
        physical_rect: [u32; 4],
        physical_corner_radii: [f32; 4],
        time: f32,
    ) -> Result<(), CompositorError> {
        // Ensure history texture exists for this region
        {
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
            let pool = resources.region_blur_pool.as_mut().ok_or(CompositorError::NotInitialized)?;
            pool.ensure_history_texture(device, region_index);
        }

        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let pool = resources.region_blur_pool.as_ref().ok_or(CompositorError::NotInitialized)?;

        let blur_result_view = if blur_result_in_a {
            pool.blur_a_view(region_index)
        } else {
            pool.blur_b_view(region_index)
        };

        // Get history view (may be invalid on first frame, that's ok)
        // Use history_view_unchecked so we always have a texture to bind,
        // even if the history isn't valid yet (temporal_blend will be 0 effect)
        let history_view = pool
            .history_view_unchecked(region_index)
            .ok_or(CompositorError::NotInitialized)?;

        // Determine effective temporal blend - use 0 if history not valid yet
        // (User provides AdaptiveVibrancyConfig pre-scaled via scaled_for_quality() if needed)
        let effective_temporal = if pool.is_history_valid(region_index) {
            adaptive_config.temporal_blend
        } else {
            0.0 // First frame, no history to blend with
        };

        let effective_adaptive = crate::compositor::AdaptiveVibrancyConfig {
            temporal_blend: effective_temporal,
            ..*adaptive_config
        };

        // Use temporal composite pipeline
        if let Some(ref material_pipeline) = resources.material_pipeline {
            material_pipeline.encode_composite_temporal_with_source_rect(
                encoder,
                queue,
                device,
                &TemporalCompositeParams {
                    base: MaterialCompositeParams {
                        source: blur_result_view,
                        target: output,
                        tint: config.tint.into(),
                        clear: false,
                        vibrancy: config.vibrancy,
                        brightness: config.brightness,
                        noise_intensity: config.noise_intensity,
                        linear_space: config.linear_space,
                        stable_noise: config.noise_stable,
                        blue_noise: config.blue_noise,
                        time,
                        scissor_rect: Some(physical_rect),
                        corner_radii: physical_corner_radii,
                    },
                    previous_frame: history_view,
                    adaptive_config: &effective_adaptive,
                },
                source_rect,
            );
        }

        // Copy the blur result to history for next frame's temporal blending
        // (separate scope to avoid borrow conflicts)
        {
            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
            let pool = resources.region_blur_pool.as_ref().ok_or(CompositorError::NotInitialized)?;

            // Re-acquire blur_result_view in this scope
            let blur_result_view = if blur_result_in_a {
                pool.blur_a_view(region_index)
            } else {
                pool.blur_b_view(region_index)
            };

            if let Some(history_view) = pool.history_view_unchecked(region_index) {
                resources.blit_pipeline.encode_copy_isolated(
                    encoder,
                    queue,
                    device,
                    &BlitCopyParams {
                        source: blur_result_view,
                        target: history_view,
                        tint: [1.0, 1.0, 1.0, 1.0],
                        clear: true,
                        scissor_rect: None,
                        source_rect: None,
                        corner_radii: [0.0; 4],
                    },
                );
            }
        }

        // Mark history as valid (separate mutable scope)
        {
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
            let pool = resources.region_blur_pool.as_mut().ok_or(CompositorError::NotInitialized)?;
            pool.mark_history_valid(region_index);
        }

        Ok(())
    }
}
