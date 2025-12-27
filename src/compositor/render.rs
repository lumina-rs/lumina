//! Unified render implementation.
//!
//! This module contains the new unified render API that replaces the multiple
//! legacy render methods (`render`, `render_overlay`, `render_with_backdrop`,
//! `render_with_backdrop_regions`).

use crate::api::Quad;
use crate::backend::buffers::QuadInstance;
use crate::backend::pipelines::{
    BlitCopyParams, BlurPassParams, FeedbackPassParams, KawasePipeline, MaterialCompositeParams,
    SdfPushConstants, TemporalCompositeParams, TextUniforms, VibrantTextUniforms,
};
use crate::compositor::config::BlurAlgorithm;
use crate::compositor::error::CompositorError;
use crate::compositor::region_blur_pool::{ExpandedRect, RegionBlurPool};
use crate::compositor::request::{AutoBackdropRequest, InstanceRenderRequest, RenderRequest};
use crate::compositor::Compositor;

impl Compositor {
    /// Converts a slice of Quads to QuadInstances, auto-registering materials.
    ///
    /// This is the batch conversion that makes the ergonomic Quad API work.
    /// Each Quad's effects (shadow, border, gradient, skew, distortion) are converted
    /// to a material and registered with the compositor's material cache.
    pub(crate) fn convert_quads(&mut self, quads: &[Quad]) -> Vec<QuadInstance> {
        quads.iter().map(|q| q.to_instance(self)).collect()
    }

    /// Internal render method that works with pre-converted QuadInstances.
    ///
    /// This is used by both `render()` (after converting Quads) and
    /// `render_with_auto_backdrop()` (which already works with QuadInstances).
    fn render_with_instances(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
        time: f32,
        damage: Option<&crate::engine::DamageRegion>,
        texture: Option<&wgpu::BindGroup>,
        backdrop: Option<(&[crate::compositor::backdrop::BackdropRegion], &[QuadInstance])>,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> Result<(), CompositorError> {
        use crate::compositor::request::{BackdropRequest, RenderRequest};

        // Sync materials and gradients to GPU
        if let Some(resources) = self.resources.as_mut() {
            resources.materials.sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
            resources.gradients.sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
            resources.polygons.sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;

            resources.materials_gradients_bind_group = resources.sdf_pipeline.create_materials_gradients_bind_group(
                device,
                resources.materials.gpu_buffer(),
                resources.gradients.gpu_buffer(),
                resources.polygons.gpu_buffer(),
            );
        }

        // Create a dummy slice for the request (we'll use the pre-converted instances)
        let empty_quads: &[Quad] = &[];
        let empty_foreground: &[Quad] = &[];

        if let Some((regions, foreground_instances)) = backdrop && !regions.is_empty() {
            let request = RenderRequest {
                encoder,
                output,
                quads: empty_quads,
                clear_color,
                time,
                damage,
                texture,
                backdrop: Some(BackdropRequest {
                    regions,
                    foreground: empty_foreground,
                }),
                cursor,
            };
            return self.render_with_backdrop_internal(device, queue, request, instances, foreground_instances);
        }

        // Simple path
        let request = RenderRequest {
            encoder,
            output,
            quads: empty_quads,
            clear_color,
            time,
            damage,
            texture,
            backdrop: None,
            cursor,
        };
        self.render_simple(device, queue, request, instances)
    }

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
    ///
    /// # See Also
    ///
    /// - [`render_with_auto_backdrop`](Self::render_with_auto_backdrop) for automatic
    ///   backdrop extraction from materials
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: RenderRequest,
    ) -> Result<(), CompositorError> {
        // NOTE: We do NOT clear materials here. MaterialCache has proper deduplication
        // via content hashing - identical materials return the same ID across frames.
        // Pre-registered materials (e.g., in resumed()) remain valid throughout the
        // application lifetime.

        // Convert Quads to QuadInstances, auto-registering materials
        // This is the key ergonomic improvement - users never have to think about materials
        let instances = self.convert_quads(request.quads);
        let foreground_instances = request
            .backdrop
            .as_ref()
            .map(|b| self.convert_quads(b.foreground))
            .unwrap_or_default();

        // Sync materials and gradients to GPU if any were added/modified
        // Then rebuild the combined bind group in case buffers were reallocated
        if let Some(resources) = self.resources.as_mut() {
            resources.materials.sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
            resources.gradients.sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
            resources.polygons.sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;

            // Rebuild combined bind group (cheap operation, ensures we use current buffers)
            resources.materials_gradients_bind_group = resources.sdf_pipeline.create_materials_gradients_bind_group(
                device,
                resources.materials.gpu_buffer(),
                resources.gradients.gpu_buffer(),
                resources.polygons.gpu_buffer(),
            );
        }

        // Fast path: no backdrop effects
        if request.is_simple() {
            return self.render_simple(device, queue, request, &instances);
        }

        // Backdrop path: multi-pass rendering with blur
        self.render_with_backdrop_internal(device, queue, request, &instances, &foreground_instances)
    }

    /// Renders pre-converted QuadInstances directly without Quad-to-instance conversion.
    ///
    /// This is an advanced API for performance-critical code paths that work with
    /// `QuadInstance` directly, such as the engine interpolation module. Most users
    /// should use [`render`](Self::render) with `&[Quad]` instead.
    ///
    /// # When to Use
    ///
    /// Use this method when:
    /// - Integrating with the engine's interpolation system (240Hz physics)
    /// - You've pre-converted quads and want to avoid redundant conversions
    /// - Zero-allocation rendering is required in a hot loop
    ///
    /// # Note on Materials
    ///
    /// Unlike `render()`, this method does NOT auto-register materials. The instances
    /// must have correct `material_id` values already set. For simple solid-color quads,
    /// use `material_id = 0`. For effects (shadows, borders, gradients), you must
    /// pre-register materials with the compositor.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // With engine interpolation
    /// let instances = interpolated_state.render(alpha);
    /// compositor.render_instances(&device, &queue, InstanceRenderRequest {
    ///     encoder: &mut encoder,
    ///     output: &view,
    ///     instances,
    ///     clear_color: wgpu::Color::BLACK,
    ///     time: elapsed,
    ///     damage: None,
    ///     texture: None,
    ///     backdrop: None,
    /// })?;
    /// ```
    pub fn render_instances(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: InstanceRenderRequest,
    ) -> Result<(), CompositorError> {
        let backdrop = request.backdrop.map(|b| (b.regions, b.foreground));
        self.render_with_instances(
            device,
            queue,
            request.encoder,
            request.output,
            request.instances,
            request.clear_color,
            request.time,
            request.damage,
            request.texture,
            backdrop,
            None, // InstanceRenderRequest doesn't support cursor yet
        )
    }

    /// Renders a frame with automatic backdrop extraction from materials.
    ///
    /// This is the most ergonomic render API for scenes with mixed backdrop and
    /// non-backdrop materials. Simply pass all quads and the compositor will
    /// automatically:
    ///
    /// 1. Scan quads for those with backdrop materials (materials with `backdrop_blur` enabled)
    /// 2. Extract `BackdropRegion`s from those quads using their material's blur settings
    /// 3. Split quads into background (non-backdrop) and foreground (backdrop)
    /// 4. Render with proper layering (background → blur → foreground)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create materials
    /// let glass_id = compositor.materials_mut()?.get_or_insert(
    ///     Material::new()
    ///         .backdrop_blur(BackdropConfig::frosted_glass())
    ///         .border(1.0, Color::WHITE.with_alpha(0.3))
    ///         .build()
    /// );
    /// let solid_id = compositor.materials_mut()?.get_or_insert(
    ///     Material::new()
    ///         .shadow(12.0, Color::BLACK.with_alpha(0.3), [0.0, 4.0])
    ///         .build()
    /// );
    ///
    /// // All quads in one list - compositor handles the rest
    /// let quads = vec![
    ///     QuadInstance::new().at(0.0, 0.0).size(800.0, 600.0).color(Color::BLUE), // background
    ///     QuadInstance::new().at(100.0, 100.0).size(200.0, 150.0).material(glass_id), // auto-extracted
    ///     QuadInstance::new().at(400.0, 100.0).size(200.0, 150.0).material(solid_id), // background
    /// ];
    ///
    /// compositor.render_with_auto_backdrop(&device, &queue, AutoBackdropRequest {
    ///     encoder: &mut encoder,
    ///     output: &view,
    ///     quads: &quads,
    ///     clear_color: wgpu::Color::BLACK,
    ///     time: elapsed,
    ///     texture: None,
    /// })?;
    /// ```
    ///
    /// # Layering Notes
    ///
    /// Quads with backdrop materials are rendered in the foreground pass (on top of
    /// the blur effect). If you need shadows from backdrop cards to appear behind
    /// the blur, use the manual `render()` API with explicit `BackdropRequest`.
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if the compositor hasn't been
    /// initialized with GPU resources.
    pub fn render_with_auto_backdrop(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: AutoBackdropRequest,
    ) -> Result<(), CompositorError> {
        use crate::compositor::backdrop::BackdropRegion;

        // NOTE: We do NOT clear materials here. MaterialCache has proper deduplication
        // via content hashing - identical materials return the same ID across frames.

        // Convert Quads to QuadInstances, auto-registering materials
        let instances = self.convert_quads(request.quads);

        // Get materials to scan for backdrop-enabled quads
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;

        // Partition quads into background and foreground based on backdrop material
        let mut background_quads: Vec<QuadInstance> = Vec::new();
        let mut foreground_quads: Vec<QuadInstance> = Vec::new();
        let mut backdrop_regions: Vec<BackdropRegion> = Vec::new();

        for quad in &instances {
            let material_id = quad.material_id;
            if let Some(material) = resources.materials.get(material_id) {
                if material.backdrop_blur_enabled != 0 {
                    // This quad has backdrop blur - extract region and add to foreground
                    let config = crate::compositor::BackdropConfig::from_material(material);
                    let region = BackdropRegion::new_rounded(
                        quad.position[0],
                        quad.position[1],
                        quad.size[0],
                        quad.size[1],
                        quad.radii,
                        config,
                    );
                    backdrop_regions.push(region);
                    foreground_quads.push(*quad);
                } else {
                    // Regular quad - goes to background
                    background_quads.push(*quad);
                }
            } else {
                // No material or material not found - goes to background
                background_quads.push(*quad);
            }
        }

        // If no backdrop regions were extracted, use fast path
        if backdrop_regions.is_empty() {
            return self.render_with_instances(
                device,
                queue,
                request.encoder,
                request.output,
                &background_quads,
                request.clear_color,
                request.time,
                None,
                request.texture,
                None,
                request.cursor,
            );
        }

        // Render with extracted backdrop
        self.render_with_instances(
            device,
            queue,
            request.encoder,
            request.output,
            &background_quads,
            request.clear_color,
            request.time,
            None,
            request.texture,
            Some((&backdrop_regions, &foreground_quads)),
            request.cursor,
        )
    }

    /// Fast-path rendering without backdrop effects.
    ///
    /// This is the internal implementation that works with pre-converted QuadInstances.
    /// Uses unified batching to interleave quads and text by z-index (painter's algorithm).
    fn render_simple(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: RenderRequest,
        instances: &[QuadInstance],
    ) -> Result<(), CompositorError> {
        // Check if feedback is enabled and route to feedback path
        if self.state.feedback_config.is_some() {
            return self.render_with_feedback(device, queue, request, instances);
        }

        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;

        // Prepare push constants for SDF pipeline (with optional cursor for late-latching)
        let push_constants = SdfPushConstants::new(
            [width as f32, height as f32],
            request.time,
            request.cursor,
        );

        // =========================================================================
        // Unified rendering: interleave quads and text by z-index (painter's algorithm)
        // =========================================================================
        #[cfg(feature = "text")]
        {
            use crate::compositor::state::{RenderBatch, SortedRenderData};

            // Include ALL text (vibrant and non-vibrant) in z-sorted batches
            let all_text = std::mem::take(&mut self.state.queued_text);

            // Sort all items by z-index and group into batches
            // Vibrant text will be separated into VibrantText batches by from_items()
            let render_data = SortedRenderData::from_items(instances, all_text);

            // Store global max_z for text rendering functions to use
            self.state.current_max_z = Some(render_data.max_z);

            // Upload ALL sorted quads to GPU buffer ONCE
            if !render_data.sorted_quads.is_empty() {
                let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                self.state.scale_and_upload_to_buffer_with_max_z(
                    queue,
                    &mut resources.background_buffer,
                    &render_data.sorted_quads,
                    Some(render_data.max_z),
                );
            }

            // =========================================================================
            // PRE-PASS: Accumulate ALL text glyph instances BEFORE any render passes
            // =========================================================================
            // Collect text batch ranges: (batch_index, plain_start, plain_count, styled_start, styled_count)
            let mut text_batch_ranges: Vec<(usize, u32, u32, u32, u32)> = Vec::new();
            // Collect vibrant text batch ranges: (batch_index, start, count, config)
            let mut vibrant_batch_ranges: Vec<(usize, u32, u32, crate::compositor::state::VibrantTextConfig)> = Vec::new();
            self.state.scaled_text_buffer.clear();
            self.state.scaled_styled_text_buffer.clear();
            self.state.scaled_vibrant_text_buffer.clear();

            for (batch_idx, batch) in render_data.batches.iter().enumerate() {
                if let RenderBatch::Text(text_items) = batch {
                    let plain_start = self.state.scaled_text_buffer.len() as u32;
                    let styled_start = self.state.scaled_styled_text_buffer.len() as u32;

                    for text in text_items {
                        let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                        let text_renderer = resources.text_renderer.as_mut().ok_or(CompositorError::TextNotEnabled)?;
                        let glyph_atlas = resources.glyph_atlas.as_mut().ok_or(CompositorError::TextNotEnabled)?;

                        let buffer = if let Some(max_width) = text.max_width {
                            text_renderer.create_buffer_with_width(
                                &text.content,
                                text.font_size,
                                text.line_height,
                                max_width,
                            )
                        } else {
                            text_renderer.create_buffer(
                                &text.content,
                                text.font_size,
                                text.line_height,
                            )
                        };

                        let z = text.z_index;

                        if let Some(style) = text.style {
                            let instances = text_renderer.prepare_buffer_styled(
                                &buffer,
                                glyph_atlas,
                                queue,
                                text.position,
                                style,
                            );

                            if (scale - 1.0).abs() >= 0.001 {
                                self.state.scaled_styled_text_buffer.extend(instances.iter().map(|i| {
                                    let mut scaled = i.scaled(scale);
                                    scaled.z_index[0] = z;
                                    scaled
                                }));
                            } else {
                                self.state.scaled_styled_text_buffer.extend(instances.into_iter().map(|mut i| {
                                    i.z_index[0] = z;
                                    i
                                }));
                            }
                        } else {
                            let instances = text_renderer.prepare_buffer(
                                &buffer,
                                glyph_atlas,
                                queue,
                                text.position,
                                text.color.into(),
                            );

                            if (scale - 1.0).abs() >= 0.001 {
                                self.state.scaled_text_buffer.extend(instances.iter().map(|i| {
                                    let mut scaled = i.scaled(scale);
                                    scaled.z_index[0] = z;
                                    scaled
                                }));
                            } else {
                                self.state.scaled_text_buffer.extend(instances.into_iter().map(|mut i| {
                                    i.z_index[0] = z;
                                    i
                                }));
                            }
                        }
                    }

                    let plain_count = self.state.scaled_text_buffer.len() as u32 - plain_start;
                    let styled_count = self.state.scaled_styled_text_buffer.len() as u32 - styled_start;
                    if plain_count > 0 || styled_count > 0 {
                        text_batch_ranges.push((batch_idx, plain_start, plain_count, styled_start, styled_count));
                    }
                } else if let RenderBatch::VibrantText(text_items) = batch {
                    let vibrant_start = self.state.scaled_vibrant_text_buffer.len() as u32;
                    // Use the first item's config for this batch (consecutive vibrant texts share config)
                    let config = text_items.first()
                        .and_then(|t| t.vibrant)
                        .unwrap_or_default();

                    for text in text_items {
                        let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                        let text_renderer = resources.text_renderer.as_mut().ok_or(CompositorError::TextNotEnabled)?;
                        let glyph_atlas = resources.glyph_atlas.as_mut().ok_or(CompositorError::TextNotEnabled)?;

                        let buffer = if let Some(max_width) = text.max_width {
                            text_renderer.create_buffer_with_width(
                                &text.content,
                                text.font_size,
                                text.line_height,
                                max_width,
                            )
                        } else {
                            text_renderer.create_buffer(
                                &text.content,
                                text.font_size,
                                text.line_height,
                            )
                        };

                        let instances = text_renderer.prepare_buffer(
                            &buffer,
                            glyph_atlas,
                            queue,
                            text.position,
                            text.color.into(),
                        );

                        let z = text.z_index;
                        if (scale - 1.0).abs() >= 0.001 {
                            self.state.scaled_vibrant_text_buffer.extend(instances.iter().map(|i| {
                                let mut scaled = i.scaled(scale);
                                scaled.z_index[0] = z;
                                scaled
                            }));
                        } else {
                            self.state.scaled_vibrant_text_buffer.extend(instances.into_iter().map(|mut i| {
                                i.z_index[0] = z;
                                i
                            }));
                        }
                    }

                    let vibrant_count = self.state.scaled_vibrant_text_buffer.len() as u32 - vibrant_start;
                    if vibrant_count > 0 {
                        vibrant_batch_ranges.push((batch_idx, vibrant_start, vibrant_count, config));
                    }
                }
            }

            // Normalize z_index values and upload ALL text instances ONCE
            let max_z = render_data.max_z;
            let z_scale = if max_z > 0.0 { 0.999 / max_z } else { 1.0 };

            if !self.state.scaled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_text_buffer {
                    inst.z_index[0] *= z_scale;
                }

                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let text_instance_buffer = resources.text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let buffer_capacity = self.state.buffer_capacity;
                let total_instances = self.state.scaled_text_buffer.len().min(buffer_capacity);

                queue.write_buffer(
                    text_instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_text_buffer[..total_instances]),
                );
            }

            if !self.state.scaled_styled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_styled_text_buffer {
                    inst.z_index[0] *= z_scale;
                }

                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let styled_text_instance_buffer = resources.styled_text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let buffer_capacity = self.state.buffer_capacity;
                let total_instances = self.state.scaled_styled_text_buffer.len().min(buffer_capacity);

                queue.write_buffer(
                    styled_text_instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_styled_text_buffer[..total_instances]),
                );
            }

            // Upload vibrant text instances
            if !self.state.scaled_vibrant_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_vibrant_text_buffer {
                    inst.z_index[0] *= z_scale;
                }

                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let vibrant_instance_buffer = resources.vibrant_text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let buffer_capacity = self.state.buffer_capacity;
                let total_instances = self.state.scaled_vibrant_text_buffer.len().min(buffer_capacity);

                queue.write_buffer(
                    vibrant_instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_vibrant_text_buffer[..total_instances]),
                );
            }

            // =========================================================================
            // RENDER PASS: Interleave quad and text batches in z-order
            // =========================================================================
            let mut first_batch = true;
            let mut text_range_idx = 0;
            let mut vibrant_range_idx = 0;

            for (batch_idx, batch) in render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Quads { start, count } => {
                        self.render_quad_batch_simple(
                            request.encoder,
                            request.output,
                            *start,
                            *count,
                            request.clear_color,
                            &push_constants,
                            first_batch,
                            request.texture,
                            request.damage.copied(),
                            scale,
                            width,
                            height,
                        )?;
                        first_batch = false;
                    }
                    RenderBatch::Text(_) => {
                        if text_range_idx < text_batch_ranges.len() {
                            let (range_batch_idx, plain_start, plain_count, styled_start, styled_count) = text_batch_ranges[text_range_idx];
                            if range_batch_idx == batch_idx {
                                if plain_count > 0 {
                                    self.render_text_instance_range(
                                        device,
                                        request.encoder,
                                        request.output,
                                        plain_start,
                                        plain_count,
                                        request.clear_color,
                                        first_batch,
                                        width,
                                        height,
                                    )?;
                                    first_batch = false;
                                }
                                if styled_count > 0 {
                                    self.render_styled_text_instance_range(
                                        device,
                                        request.encoder,
                                        request.output,
                                        styled_start,
                                        styled_count,
                                        request.clear_color,
                                        first_batch,
                                        width,
                                        height,
                                    )?;
                                    first_batch = false;
                                }
                            }
                            text_range_idx += 1;
                        }
                    }
                    RenderBatch::VibrantText(_) => {
                        // Find the pre-computed ranges for this vibrant text batch
                        if vibrant_range_idx < vibrant_batch_ranges.len() {
                            let (range_batch_idx, start, count, ref config) = vibrant_batch_ranges[vibrant_range_idx];
                            if range_batch_idx == batch_idx && count > 0 {
                                // Blit current output to scene texture for backdrop sampling
                                self.blit_output_to_scene(device, queue, request.encoder, request.output, width, height)?;

                                // Render vibrant text instances from pre-accumulated buffer
                                self.render_vibrant_text_instance_range(
                                    device,
                                    request.encoder,
                                    request.output,
                                    start,
                                    count,
                                    config,
                                    first_batch,
                                    width,
                                    height,
                                )?;
                                first_batch = false;
                            }
                            vibrant_range_idx += 1;
                        }
                    }
                }
            }

            // If no batches were rendered, clear the screen
            if first_batch {
                let _render_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Lumina Clear Pass"),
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
            }
        }

        // Non-text feature: just render quads
        #[cfg(not(feature = "text"))]
        {
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
            self.state.scale_and_upload_to_buffer(queue, &mut resources.background_buffer, instances);

            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
            let count = resources.background_buffer.len();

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

            if let Some(damage) = request.damage {
                let physical_damage = damage.to_physical(scale);
                if !physical_damage.is_full_viewport(width, height) {
                    let (x, y, w, h) = physical_damage.as_scissor_rect();
                    if let Some((cx, cy, cw, ch)) = super::clamp_scissor_rect(x, y, w, h, width, height) {
                        render_pass.set_scissor_rect(cx, cy, cw, ch);
                    }
                }
            }

            if count > 0 {
                let tex_bind_group = request
                    .texture
                    .unwrap_or_else(|| resources.sdf_pipeline.dummy_texture_bind_group());
                render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                render_pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
                render_pass.set_bind_group(0, tex_bind_group, &[]);
                render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, resources.background_buffer.slice());
                render_pass.draw(0..6, 0..count as u32);
            }
        }

        Ok(())
    }

    /// Renders a batch of quads for the simple render path.
    #[allow(clippy::too_many_arguments)]
    fn render_quad_batch_simple(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        start: u32,
        count: u32,
        clear_color: wgpu::Color,
        push_constants: &SdfPushConstants,
        is_first_batch: bool,
        texture: Option<&wgpu::BindGroup>,
        damage: Option<crate::engine::DamageRegion>,
        scale: f32,
        width: u32,
        height: u32,
    ) -> Result<(), CompositorError> {
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;

        let load_op = if is_first_batch {
            wgpu::LoadOp::Clear(clear_color)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Quad Batch Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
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

        // Apply damage-aware scissor if provided (only on first batch)
        if is_first_batch {
            if let Some(damage) = damage {
                let physical_damage = damage.to_physical(scale);
                if !physical_damage.is_full_viewport(width, height) {
                    let (x, y, w, h) = physical_damage.as_scissor_rect();
                    if let Some((cx, cy, cw, ch)) = super::clamp_scissor_rect(x, y, w, h, width, height) {
                        render_pass.set_scissor_rect(cx, cy, cw, ch);
                    }
                }
            }
        }

        let tex_bind_group = texture
            .unwrap_or_else(|| resources.sdf_pipeline.dummy_texture_bind_group());
        render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
        render_pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
        render_pass.set_bind_group(0, tex_bind_group, &[]);
        render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
        render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, resources.background_buffer.slice());
        render_pass.draw(0..6, start..start + count);

        Ok(())
    }

    /// Renders a frame with feedback effects.
    ///
    /// This method handles the feedback rendering pipeline:
    /// 1. Clear scene target
    /// 2. Blit transformed previous feedback to scene (as base layer)
    /// 3. Render current frame content (quads + text interleaved by z-index) on top
    /// 4. Copy scene to output
    /// 5. Swap feedback buffers for next frame
    ///
    /// Uses unified batching to interleave quads and text by z-index.
    fn render_with_feedback(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: RenderRequest,
        instances: &[QuadInstance],
    ) -> Result<(), CompositorError> {
        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;

        // Debug: Log that feedback path is being taken
        log::debug!(
            "[lumina::feedback] render_with_feedback called: {}x{}, {} instances, needs_clear={}, format={:?}",
            width, height, instances.len(), self.state.feedback_needs_clear,
            self.state.surface_format
        );

        // Get feedback configuration
        let feedback_config = self.state.feedback_config
            .ok_or(CompositorError::RenderFailed("Feedback not enabled".to_string()))?;
        let needs_clear = self.state.feedback_needs_clear;
        let current_buffer = self.state.feedback_buffer_index;

        // Prepare push constants for SDF pipeline
        let push_constants = SdfPushConstants::new(
            [width as f32, height as f32],
            request.time,
            request.cursor,
        );

        // =========================================================================
        // Unified rendering: interleave quads and text by z-index (painter's algorithm)
        // =========================================================================
        #[cfg(feature = "text")]
        {
            use crate::compositor::state::{RenderBatch, SortedRenderData};

            // Include ALL text (vibrant and non-vibrant) in z-sorted batches
            let all_text = std::mem::take(&mut self.state.queued_text);

            // Sort all items by z-index and group into batches
            // Vibrant text will be separated into VibrantText batches by from_items()
            let render_data = SortedRenderData::from_items(instances, all_text);

            // Store global max_z for text rendering functions to use
            self.state.current_max_z = Some(render_data.max_z);

            // Upload ALL sorted quads to GPU buffer ONCE
            if !render_data.sorted_quads.is_empty() {
                let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                self.state.scale_and_upload_to_buffer_with_max_z(
                    queue,
                    &mut resources.background_buffer,
                    &render_data.sorted_quads,
                    Some(render_data.max_z),
                );
            }

            // PRE-PASS: Accumulate ALL text glyph instances BEFORE any render passes
            let mut text_batch_ranges: Vec<(usize, u32, u32, u32, u32)> = Vec::new();
            let mut vibrant_batch_ranges: Vec<(usize, u32, u32, crate::compositor::state::VibrantTextConfig)> = Vec::new();
            self.state.scaled_text_buffer.clear();
            self.state.scaled_styled_text_buffer.clear();
            self.state.scaled_vibrant_text_buffer.clear();

            for (batch_idx, batch) in render_data.batches.iter().enumerate() {
                if let RenderBatch::Text(text_items) = batch {
                    let plain_start = self.state.scaled_text_buffer.len() as u32;
                    let styled_start = self.state.scaled_styled_text_buffer.len() as u32;

                    for text in text_items {
                        let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                        let text_renderer = resources.text_renderer.as_mut().ok_or(CompositorError::TextNotEnabled)?;
                        let glyph_atlas = resources.glyph_atlas.as_mut().ok_or(CompositorError::TextNotEnabled)?;

                        let buffer = if let Some(max_width) = text.max_width {
                            text_renderer.create_buffer_with_width(&text.content, text.font_size, text.line_height, max_width)
                        } else {
                            text_renderer.create_buffer(&text.content, text.font_size, text.line_height)
                        };

                        let z = text.z_index;

                        if let Some(style) = text.style {
                            let instances = text_renderer.prepare_buffer_styled(&buffer, glyph_atlas, queue, text.position, style);
                            if (scale - 1.0).abs() >= 0.001 {
                                self.state.scaled_styled_text_buffer.extend(instances.iter().map(|i| {
                                    let mut scaled = i.scaled(scale);
                                    scaled.z_index[0] = z;
                                    scaled
                                }));
                            } else {
                                self.state.scaled_styled_text_buffer.extend(instances.into_iter().map(|mut i| {
                                    i.z_index[0] = z;
                                    i
                                }));
                            }
                        } else {
                            let instances = text_renderer.prepare_buffer(&buffer, glyph_atlas, queue, text.position, text.color.into());
                            if (scale - 1.0).abs() >= 0.001 {
                                self.state.scaled_text_buffer.extend(instances.iter().map(|i| {
                                    let mut scaled = i.scaled(scale);
                                    scaled.z_index[0] = z;
                                    scaled
                                }));
                            } else {
                                self.state.scaled_text_buffer.extend(instances.into_iter().map(|mut i| {
                                    i.z_index[0] = z;
                                    i
                                }));
                            }
                        }
                    }

                    let plain_count = self.state.scaled_text_buffer.len() as u32 - plain_start;
                    let styled_count = self.state.scaled_styled_text_buffer.len() as u32 - styled_start;
                    if plain_count > 0 || styled_count > 0 {
                        text_batch_ranges.push((batch_idx, plain_start, plain_count, styled_start, styled_count));
                    }
                } else if let RenderBatch::VibrantText(text_items) = batch {
                    let vibrant_start = self.state.scaled_vibrant_text_buffer.len() as u32;
                    let config = text_items.first()
                        .and_then(|t| t.vibrant)
                        .unwrap_or_default();

                    for text in text_items {
                        let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                        let text_renderer = resources.text_renderer.as_mut().ok_or(CompositorError::TextNotEnabled)?;
                        let glyph_atlas = resources.glyph_atlas.as_mut().ok_or(CompositorError::TextNotEnabled)?;

                        let buffer = if let Some(max_width) = text.max_width {
                            text_renderer.create_buffer_with_width(&text.content, text.font_size, text.line_height, max_width)
                        } else {
                            text_renderer.create_buffer(&text.content, text.font_size, text.line_height)
                        };

                        let instances = text_renderer.prepare_buffer(&buffer, glyph_atlas, queue, text.position, text.color.into());

                        let z = text.z_index;
                        if (scale - 1.0).abs() >= 0.001 {
                            self.state.scaled_vibrant_text_buffer.extend(instances.iter().map(|i| {
                                let mut scaled = i.scaled(scale);
                                scaled.z_index[0] = z;
                                scaled
                            }));
                        } else {
                            self.state.scaled_vibrant_text_buffer.extend(instances.into_iter().map(|mut i| {
                                i.z_index[0] = z;
                                i
                            }));
                        }
                    }

                    let vibrant_count = self.state.scaled_vibrant_text_buffer.len() as u32 - vibrant_start;
                    if vibrant_count > 0 {
                        vibrant_batch_ranges.push((batch_idx, vibrant_start, vibrant_count, config));
                    }
                }
            }

            // Normalize z_index values and upload ALL text instances ONCE
            let max_z = render_data.max_z;
            let z_scale = if max_z > 0.0 { 0.999 / max_z } else { 1.0 };

            if !self.state.scaled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_text_buffer {
                    inst.z_index[0] *= z_scale;
                }
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let text_instance_buffer = resources.text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let total = self.state.scaled_text_buffer.len().min(self.state.buffer_capacity);
                queue.write_buffer(text_instance_buffer, 0, bytemuck::cast_slice(&self.state.scaled_text_buffer[..total]));
            }

            if !self.state.scaled_styled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_styled_text_buffer {
                    inst.z_index[0] *= z_scale;
                }
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let styled_buffer = resources.styled_text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let total = self.state.scaled_styled_text_buffer.len().min(self.state.buffer_capacity);
                queue.write_buffer(styled_buffer, 0, bytemuck::cast_slice(&self.state.scaled_styled_text_buffer[..total]));
            }

            if !self.state.scaled_vibrant_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_vibrant_text_buffer {
                    inst.z_index[0] *= z_scale;
                }
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let vibrant_buffer = resources.vibrant_text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let total = self.state.scaled_vibrant_text_buffer.len().min(self.state.buffer_capacity);
                queue.write_buffer(vibrant_buffer, 0, bytemuck::cast_slice(&self.state.scaled_vibrant_text_buffer[..total]));
            }

            // Step 1: Apply feedback transform to target buffer
            {
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let feedback_pipeline = resources.feedback_pipeline.as_ref()
                    .ok_or(CompositorError::RenderFailed("Feedback pipeline not initialized".to_string()))?;

                let (source_view, target_view) = if current_buffer == 0 {
                    (
                        resources.feedback_view_a.as_ref().ok_or(CompositorError::RenderFailed("Feedback texture A not initialized".to_string()))?,
                        resources.feedback_view_b.as_ref().ok_or(CompositorError::RenderFailed("Feedback texture B not initialized".to_string()))?,
                    )
                } else {
                    (
                        resources.feedback_view_b.as_ref().ok_or(CompositorError::RenderFailed("Feedback texture B not initialized".to_string()))?,
                        resources.feedback_view_a.as_ref().ok_or(CompositorError::RenderFailed("Feedback texture A not initialized".to_string()))?,
                    )
                };

                if needs_clear {
                    let _clear_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Feedback Initial Clear"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: target_view,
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
                } else {
                    {
                        let _clear_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("Feedback Clear Pass"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: target_view,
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
                    }
                    feedback_pipeline.encode_feedback(
                        request.encoder,
                        queue,
                        device,
                        &FeedbackPassParams {
                            source: source_view,
                            target: target_view,
                            config: &feedback_config,
                        },
                    );
                }
            }

            // Step 2: Render batches interleaved by z-order (to target buffer)
            let mut text_range_idx = 0;
            let mut vibrant_range_idx = 0;
            for (batch_idx, batch) in render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Quads { start, count } => {
                        self.render_quad_batch_to_feedback_target(
                            request.encoder,
                            current_buffer,
                            *start,
                            *count,
                            &push_constants,
                            request.texture,
                        )?;
                    }
                    RenderBatch::Text(_) => {
                        if text_range_idx < text_batch_ranges.len() {
                            let (range_batch_idx, plain_start, plain_count, styled_start, styled_count) = text_batch_ranges[text_range_idx];
                            if range_batch_idx == batch_idx {
                                if plain_count > 0 {
                                    self.render_text_instance_range_to_feedback_target(device, request.encoder, current_buffer, plain_start, plain_count, width, height)?;
                                }
                                if styled_count > 0 {
                                    self.render_styled_text_instance_range_to_feedback_target(device, request.encoder, current_buffer, styled_start, styled_count, width, height)?;
                                }
                            }
                            text_range_idx += 1;
                        }
                    }
                    RenderBatch::VibrantText(_) => {
                        if vibrant_range_idx < vibrant_batch_ranges.len() {
                            let (range_batch_idx, start, count, ref config) = vibrant_batch_ranges[vibrant_range_idx];
                            if range_batch_idx == batch_idx && count > 0 {
                                // Blit current feedback target to scene texture for backdrop sampling
                                let target_view = {
                                    let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                                    if current_buffer == 0 {
                                        resources.feedback_view_b.as_ref().ok_or(CompositorError::RenderFailed("Feedback B".to_string()))?.clone()
                                    } else {
                                        resources.feedback_view_a.as_ref().ok_or(CompositorError::RenderFailed("Feedback A".to_string()))?.clone()
                                    }
                                };
                                self.blit_output_to_scene(device, queue, request.encoder, &target_view, width, height)?;

                                // Render vibrant text to feedback target
                                self.render_vibrant_text_instance_range_to_feedback_target(
                                    device,
                                    request.encoder,
                                    current_buffer,
                                    start,
                                    count,
                                    config,
                                    width,
                                    height,
                                )?;
                            }
                            vibrant_range_idx += 1;
                        }
                    }
                }
            }

            // Step 3: Copy target buffer to output
            {
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let target_view = if current_buffer == 0 {
                    resources.feedback_view_b.as_ref().ok_or(CompositorError::RenderFailed("Feedback texture B not initialized".to_string()))?
                } else {
                    resources.feedback_view_a.as_ref().ok_or(CompositorError::RenderFailed("Feedback texture A not initialized".to_string()))?
                };
                resources.blit_pipeline.encode_copy(
                    request.encoder,
                    queue,
                    device,
                    &BlitCopyParams {
                        source: target_view,
                        target: request.output,
                        viewport_width: width,
                        viewport_height: height,
                        tint: [1.0, 1.0, 1.0, 1.0],
                        clear: true,
                        scissor_rect: None,
                        source_rect: None,
                        corner_radii: [0.0; 4],
                    },
                );
            }

            // Update state for next frame
            self.state.feedback_needs_clear = false;
            self.state.feedback_buffer_index = 1 - current_buffer;
        }

        // Non-text feature path
        #[cfg(not(feature = "text"))]
        {
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
            self.state.scale_and_upload_to_buffer(queue, &mut resources.background_buffer, instances);

            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
            let feedback_pipeline = resources.feedback_pipeline.as_ref()
                .ok_or(CompositorError::RenderFailed("Feedback pipeline not initialized".to_string()))?;

            let (source_view, target_view) = if current_buffer == 0 {
                (resources.feedback_view_a.as_ref().ok_or(CompositorError::RenderFailed("Feedback A".to_string()))?,
                 resources.feedback_view_b.as_ref().ok_or(CompositorError::RenderFailed("Feedback B".to_string()))?)
            } else {
                (resources.feedback_view_b.as_ref().ok_or(CompositorError::RenderFailed("Feedback B".to_string()))?,
                 resources.feedback_view_a.as_ref().ok_or(CompositorError::RenderFailed("Feedback A".to_string()))?)
            };

            if needs_clear {
                let _clear_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Feedback Initial Clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target_view,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(request.clear_color), store: wgpu::StoreOp::Store },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
            } else {
                {
                    let _clear_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Feedback Clear Pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: target_view,
                            resolve_target: None,
                            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(request.clear_color), store: wgpu::StoreOp::Store },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    });
                }
                feedback_pipeline.encode_feedback(request.encoder, queue, device, &FeedbackPassParams {
                    source: source_view,
                    target: target_view,
                    config: &feedback_config,
                });
            }

            let count = resources.background_buffer.len();
            if count > 0 {
                let mut render_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Feedback Content Pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target_view,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                let tex_bind_group = request.texture.unwrap_or_else(|| resources.sdf_pipeline.dummy_texture_bind_group());
                render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                render_pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
                render_pass.set_bind_group(0, tex_bind_group, &[]);
                render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, resources.background_buffer.slice());
                render_pass.draw(0..6, 0..count as u32);
            }

            resources.blit_pipeline.encode_copy(request.encoder, queue, device, &BlitCopyParams {
                source: target_view,
                target: request.output,
                viewport_width: width,
                viewport_height: height,
                tint: [1.0, 1.0, 1.0, 1.0],
                clear: true,
                scissor_rect: None,
                source_rect: None,
                corner_radii: [0.0; 4],
            });

            self.state.feedback_needs_clear = false;
            self.state.feedback_buffer_index = 1 - current_buffer;
        }

        Ok(())
    }

    /// Renders a batch of quads to feedback target buffer.
    #[allow(clippy::too_many_arguments)]
    fn render_quad_batch_to_feedback_target(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        current_buffer: usize,
        start: u32,
        count: u32,
        push_constants: &SdfPushConstants,
        texture: Option<&wgpu::BindGroup>,
    ) -> Result<(), CompositorError> {
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;

        // Target is the opposite of current (we write to B when reading from A)
        let target = if current_buffer == 0 {
            resources.feedback_view_b.as_ref().ok_or(CompositorError::RenderFailed("Feedback B".to_string()))?
        } else {
            resources.feedback_view_a.as_ref().ok_or(CompositorError::RenderFailed("Feedback A".to_string()))?
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Feedback Quad Batch"),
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
        });

        let tex_bind_group = texture.unwrap_or_else(|| resources.sdf_pipeline.dummy_texture_bind_group());
        render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
        render_pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
        render_pass.set_bind_group(0, tex_bind_group, &[]);
        render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
        render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, resources.background_buffer.slice());
        render_pass.draw(0..6, start..start + count);

        Ok(())
    }

    /// Renders plain text instances to feedback target buffer.
    #[cfg(feature = "text")]
    fn render_text_instance_range_to_feedback_target(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        current_buffer: usize,
        start: u32,
        count: u32,
        width: u32,
        height: u32,
    ) -> Result<(), CompositorError> {
        use crate::TextUniforms;

        if count == 0 {
            return Ok(());
        }

        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let text_pipeline = resources.text_pipeline.as_ref().ok_or(CompositorError::TextPipelineNotInitialized)?;
        let glyph_atlas = resources.glyph_atlas.as_ref().ok_or(CompositorError::TextNotEnabled)?;
        let text_instance_buffer = resources.text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
        let queue = self.state.stored_queue.clone().ok_or(CompositorError::NotInitialized)?;

        // Target is the opposite of current
        let target = if current_buffer == 0 {
            resources.feedback_view_b.as_ref().ok_or(CompositorError::RenderFailed("Feedback B".to_string()))?
        } else {
            resources.feedback_view_a.as_ref().ok_or(CompositorError::RenderFailed("Feedback A".to_string()))?
        };

        let text_uniforms = TextUniforms {
            viewport_size: [width as f32, height as f32],
            _padding: [0.0, 0.0],
        };
        text_pipeline.update_uniforms(&queue, &text_uniforms);

        let atlas_bind_group_key = text_pipeline.ensure_atlas_bind_group_cached(device, glyph_atlas.texture_view());
        let atlas_bind_group = text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key);

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Feedback Text Batch"),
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
        });

        render_pass.set_pipeline(text_pipeline.pipeline());
        render_pass.set_bind_group(0, text_pipeline.uniform_bind_group(), &[]);
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, text_instance_buffer.slice(..));
        render_pass.draw(0..6, start..start + count);

        Ok(())
    }

    /// Renders styled text instances to feedback target buffer.
    #[cfg(feature = "text")]
    fn render_styled_text_instance_range_to_feedback_target(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        current_buffer: usize,
        start: u32,
        count: u32,
        width: u32,
        height: u32,
    ) -> Result<(), CompositorError> {
        use crate::TextUniforms;

        if count == 0 {
            return Ok(());
        }

        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let styled_pipeline = resources.styled_text_pipeline.as_ref().ok_or(CompositorError::TextPipelineNotInitialized)?;
        let glyph_atlas = resources.glyph_atlas.as_ref().ok_or(CompositorError::TextNotEnabled)?;
        let styled_buffer = resources.styled_text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
        let queue = self.state.stored_queue.clone().ok_or(CompositorError::NotInitialized)?;

        // Target is the opposite of current
        let target = if current_buffer == 0 {
            resources.feedback_view_b.as_ref().ok_or(CompositorError::RenderFailed("Feedback B".to_string()))?
        } else {
            resources.feedback_view_a.as_ref().ok_or(CompositorError::RenderFailed("Feedback A".to_string()))?
        };

        let text_uniforms = TextUniforms {
            viewport_size: [width as f32, height as f32],
            _padding: [0.0, 0.0],
        };
        styled_pipeline.update_uniforms(&queue, &text_uniforms);

        let atlas_bind_group_key = styled_pipeline.ensure_atlas_bind_group_cached(device, glyph_atlas.texture_view());
        let atlas_bind_group = styled_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key);

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Feedback Styled Text Batch"),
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
        });

        render_pass.set_pipeline(styled_pipeline.pipeline());
        render_pass.set_bind_group(0, styled_pipeline.uniform_bind_group(), &[]);
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, styled_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, styled_buffer.slice(..));
        render_pass.draw(0..6, start..start + count);

        Ok(())
    }

    /// Renders vibrant text instances to feedback target buffer.
    ///
    /// Vibrant text samples from the scene texture (must be populated before calling).
    #[cfg(feature = "text")]
    fn render_vibrant_text_instance_range_to_feedback_target(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        current_buffer: usize,
        start: u32,
        count: u32,
        config: &crate::compositor::state::VibrantTextConfig,
        width: u32,
        height: u32,
    ) -> Result<(), CompositorError> {
        use crate::backend::pipelines::VibrantTextUniforms;

        if count == 0 {
            return Ok(());
        }

        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let vibrant_pipeline = resources.vibrant_text_pipeline.as_ref()
            .ok_or(CompositorError::VibrantTextPipelineNotInitialized)?;
        let glyph_atlas = resources.glyph_atlas.as_ref().ok_or(CompositorError::TextNotEnabled)?;
        let vibrant_instance_buffer = resources.vibrant_text_instance_buffer.as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let scene_view = &resources.render_targets.scene.view;
        let queue = self.state.stored_queue.clone().ok_or(CompositorError::NotInitialized)?;

        // Target is the opposite of current (same as other feedback methods)
        let target = if current_buffer == 0 {
            resources.feedback_view_b.as_ref().ok_or(CompositorError::RenderFailed("Feedback B".to_string()))?
        } else {
            resources.feedback_view_a.as_ref().ok_or(CompositorError::RenderFailed("Feedback A".to_string()))?
        };

        // Compute backdrop scale for texture bucketing
        let scene_width = resources.render_targets.scene.width as f32;
        let scene_height = resources.render_targets.scene.height as f32;
        let backdrop_scale = [
            width as f32 / scene_width,
            height as f32 / scene_height,
        ];

        // Update uniforms
        let uniforms = VibrantTextUniforms {
            viewport_size: [width as f32, height as f32],
            backdrop_scale,
            primary_color: config.primary_color,
            secondary_color: config.secondary_color,
            vibrancy_params: [
                config.lum_min,
                config.lum_max,
                config.contrast_boost,
                0.0,
            ],
        };
        vibrant_pipeline.update_uniforms(&queue, &uniforms);

        // Create bind groups
        let atlas_key = vibrant_pipeline.get_atlas_bind_group(device, glyph_atlas.texture_view());
        let atlas_bind_group = vibrant_pipeline.get_cached_atlas_bind_group(atlas_key)
            .ok_or(CompositorError::NotInitialized)?;

        let backdrop_key = vibrant_pipeline.get_backdrop_bind_group(device, scene_view);
        let backdrop_bind_group = vibrant_pipeline.get_cached_backdrop_bind_group(backdrop_key)
            .ok_or(CompositorError::NotInitialized)?;

        // Create render pass to feedback target
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Feedback Vibrant Text Batch"),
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
        });

        render_pass.set_pipeline(vibrant_pipeline.pipeline());
        render_pass.set_bind_group(0, vibrant_pipeline.uniform_bind_group(), &[]);
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_bind_group(2, &*backdrop_bind_group, &[]);
        render_pass.set_vertex_buffer(0, vibrant_pipeline.vertex_buffer_slice());
        render_pass.set_vertex_buffer(1, vibrant_instance_buffer.slice(..));
        render_pass.draw(0..6, start..start + count);

        Ok(())
    }

    /// Multi-pass rendering with backdrop blur effects.
    ///
    /// This implementation uses per-region blur targets from the RegionBlurPool
    /// to avoid artifacts when multiple regions have different blur configurations.
    ///
    /// This is the internal implementation that works with pre-converted QuadInstances.
    fn render_with_backdrop_internal(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: RenderRequest,
        instances: &[QuadInstance],
        foreground_instances: &[QuadInstance],
    ) -> Result<(), CompositorError> {
        // TODO: Full feedback + backdrop integration
        // For now, feedback is only supported with simple path.
        // Users can still use feedback for visualizers, just not combined with backdrop blur.
        if self.state.feedback_config.is_some() {
            // Combine foreground and background for feedback path
            let mut all_instances = instances.to_vec();
            all_instances.extend_from_slice(foreground_instances);
            return self.render_with_feedback(device, queue, request, &all_instances);
        }

        let backdrop = request.backdrop.as_ref().ok_or(CompositorError::NotInitialized)?;

        // Accessibility: Check if any region has reduced_transparency enabled.
        // When enabled, we skip blur effects and use solid colors instead.
        // This respects platform preferences like macOS "Reduce transparency".
        let any_reduced_transparency = backdrop
            .regions
            .iter()
            .any(|r| r.config.reduced_transparency);

        if any_reduced_transparency {
            return self.render_with_solid_backdrop(device, queue, request, instances, foreground_instances);
        }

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
            let max_regions = self.state.max_backdrop_regions;
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
            if resources.region_blur_pool.is_none() {
                resources.region_blur_pool = Some(RegionBlurPool::new(
                    device,
                    max_regions,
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
        // BUFFER UPLOAD: Each render stage uses its own buffer
        // =========================================================================
        // Using separate buffers eliminates the timing-dependent overwrite bug
        // that occurred when background and foreground shared a single buffer.

        // Prepare push constants for SDF pipeline (with optional cursor for late-latching)
        let push_constants = SdfPushConstants::new(
            [width as f32, height as f32],
            time,
            request.cursor,
        );

        // =========================================================================
        // Unified batching: partition text by z relative to backdrop regions
        // =========================================================================
        #[cfg(feature = "text")]
        let (bg_text_ranges, fg_text_ranges, bg_vibrant_ranges, fg_vibrant_ranges, bg_render_data, fg_render_data) = {
            use crate::compositor::state::{RenderBatch, SortedRenderData};

            // Get min z-index of foreground (backdrop) quads to partition text
            let min_backdrop_z = foreground_instances
                .iter()
                .map(|q| q.position[2])
                .fold(f32::INFINITY, f32::min);

            // Partition ALL text by z relative to backdrop (including vibrant)
            // from_items() will separate vibrant text into VibrantText batches internally
            let all_text = std::mem::take(&mut self.state.queued_text);
            let (background_text, foreground_text): (Vec<_>, Vec<_>) = all_text
                .into_iter()
                .partition(|t| t.z_index < min_backdrop_z);

            // Create sorted render data for background and foreground
            let bg_render_data = SortedRenderData::from_items(instances, background_text);
            let fg_render_data = SortedRenderData::from_items(foreground_instances, foreground_text);

            // Clear text buffers and pre-accumulate ALL text instances before any render passes
            self.state.scaled_text_buffer.clear();
            self.state.scaled_styled_text_buffer.clear();
            self.state.scaled_vibrant_text_buffer.clear();

            let scale = self.state.scale_factor;

            // Accumulate background text, track ranges per batch (including vibrant)
            let mut bg_text_ranges: Vec<(u32, u32, u32, u32)> = Vec::new(); // (plain_start, plain_count, styled_start, styled_count)
            let mut bg_vibrant_ranges: Vec<(u32, u32, crate::compositor::state::VibrantTextConfig)> = Vec::new();
            for batch in &bg_render_data.batches {
                match batch {
                    RenderBatch::Text(texts) => {
                        let plain_start = self.state.scaled_text_buffer.len() as u32;
                        let styled_start = self.state.scaled_styled_text_buffer.len() as u32;
                        for text in texts {
                            self.accumulate_text_instances(queue, text, scale)?;
                        }
                        let plain_count = self.state.scaled_text_buffer.len() as u32 - plain_start;
                        let styled_count = self.state.scaled_styled_text_buffer.len() as u32 - styled_start;
                        bg_text_ranges.push((plain_start, plain_count, styled_start, styled_count));
                    }
                    RenderBatch::VibrantText(texts) => {
                        let start = self.state.scaled_vibrant_text_buffer.len() as u32;
                        let config = texts.first().and_then(|t| t.vibrant).unwrap_or_default();
                        for text in texts {
                            self.accumulate_vibrant_text_instances(queue, text, scale)?;
                        }
                        let count = self.state.scaled_vibrant_text_buffer.len() as u32 - start;
                        if count > 0 {
                            bg_vibrant_ranges.push((start, count, config));
                        }
                    }
                    RenderBatch::Quads { .. } => {}
                }
            }

            // Accumulate foreground text, track ranges per batch (including vibrant)
            let mut fg_text_ranges: Vec<(u32, u32, u32, u32)> = Vec::new();
            let mut fg_vibrant_ranges: Vec<(u32, u32, crate::compositor::state::VibrantTextConfig)> = Vec::new();
            for batch in &fg_render_data.batches {
                match batch {
                    RenderBatch::Text(texts) => {
                        let plain_start = self.state.scaled_text_buffer.len() as u32;
                        let styled_start = self.state.scaled_styled_text_buffer.len() as u32;
                        for text in texts {
                            self.accumulate_text_instances(queue, text, scale)?;
                        }
                        let plain_count = self.state.scaled_text_buffer.len() as u32 - plain_start;
                        let styled_count = self.state.scaled_styled_text_buffer.len() as u32 - styled_start;
                        fg_text_ranges.push((plain_start, plain_count, styled_start, styled_count));
                    }
                    RenderBatch::VibrantText(texts) => {
                        let start = self.state.scaled_vibrant_text_buffer.len() as u32;
                        let config = texts.first().and_then(|t| t.vibrant).unwrap_or_default();
                        for text in texts {
                            self.accumulate_vibrant_text_instances(queue, text, scale)?;
                        }
                        let count = self.state.scaled_vibrant_text_buffer.len() as u32 - start;
                        if count > 0 {
                            fg_vibrant_ranges.push((start, count, config));
                        }
                    }
                    RenderBatch::Quads { .. } => {}
                }
            }

            // Normalize z_index values for both background and foreground
            // Use combined max_z for consistent normalization across all text
            let max_z = bg_render_data.max_z.max(fg_render_data.max_z);
            let z_scale = if max_z > 0.0 { 0.999 / max_z } else { 1.0 };

            // Normalize and upload plain text instances
            if !self.state.scaled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_text_buffer {
                    inst.z_index[0] *= z_scale;
                }

                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let text_instance_buffer = resources.text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let buffer_capacity = self.state.buffer_capacity;
                let total_instances = self.state.scaled_text_buffer.len().min(buffer_capacity);

                queue.write_buffer(
                    text_instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_text_buffer[..total_instances]),
                );
            }

            // Normalize and upload styled text instances
            if !self.state.scaled_styled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_styled_text_buffer {
                    inst.z_index[0] *= z_scale;
                }

                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let styled_text_instance_buffer = resources.styled_text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let buffer_capacity = self.state.buffer_capacity;
                let total_instances = self.state.scaled_styled_text_buffer.len().min(buffer_capacity);

                queue.write_buffer(
                    styled_text_instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_styled_text_buffer[..total_instances]),
                );
            }

            // Normalize and upload vibrant text instances
            if !self.state.scaled_vibrant_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_vibrant_text_buffer {
                    inst.z_index[0] *= z_scale;
                }

                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let vibrant_buffer = resources.vibrant_text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let buffer_capacity = self.state.buffer_capacity;
                let total_instances = self.state.scaled_vibrant_text_buffer.len().min(buffer_capacity);

                queue.write_buffer(
                    vibrant_buffer,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_vibrant_text_buffer[..total_instances]),
                );
            }

            (bg_text_ranges, fg_text_ranges, bg_vibrant_ranges, fg_vibrant_ranges, bg_render_data, fg_render_data)
        };

        #[cfg(not(feature = "text"))]
        let (bg_text_ranges, fg_text_ranges, bg_vibrant_ranges, fg_vibrant_ranges, bg_render_data, fg_render_data) = {
            use crate::compositor::state::SortedRenderData;
            (
                Vec::<(u32, u32, u32, u32)>::new(),
                Vec::<(u32, u32, u32, u32)>::new(),
                Vec::<(u32, u32, crate::compositor::state::VibrantTextConfig)>::new(),
                Vec::<(u32, u32, crate::compositor::state::VibrantTextConfig)>::new(),
                SortedRenderData::from_items(instances, Vec::new()),
                SortedRenderData::from_items(foreground_instances, Vec::new()),
            )
        };

        // Upload background quads to dedicated buffer
        {
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
            self.state.scale_and_upload_to_buffer(queue, &mut resources.background_buffer, instances);
        }

        // Upload foreground quads to dedicated buffer
        {
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
            self.state.scale_and_upload_to_buffer(queue, &mut resources.foreground_buffer, foreground_instances);
        }

        // =========================================================================
        // Pass 1a: Render background with unified batching to OUTPUT
        // =========================================================================
        // NOTE: We render to output first because blitting scene→swapchain doesn't
        // work reliably on all platforms. This ensures the background is visible.
        {
            use crate::compositor::state::RenderBatch;
            let mut first_batch = true;
            let mut text_batch_idx = 0;

            for batch in &bg_render_data.batches {
                match batch {
                    RenderBatch::Quads { start, count } => {
                        if *count > 0 {
                            // Render quad batch
                            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                            let tex_bind_group = request.texture.unwrap_or_else(|| resources.sdf_pipeline.dummy_texture_bind_group());

                            let load_op = if first_batch {
                                wgpu::LoadOp::Clear(request.clear_color)
                            } else {
                                wgpu::LoadOp::Load
                            };

                            let mut render_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                label: Some("Lumina Background Quads to Output"),
                                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                    view: request.output,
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

                            render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                            render_pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
                            render_pass.set_bind_group(0, tex_bind_group, &[]);
                            render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                            render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                            render_pass.set_vertex_buffer(1, resources.background_buffer.slice());
                            render_pass.draw(0..6, *start..(*start + *count));

                            first_batch = false;
                        }
                    }
                    RenderBatch::Text(_) => {
                        #[cfg(feature = "text")]
                        if text_batch_idx < bg_text_ranges.len() {
                            let (plain_start, plain_count, styled_start, styled_count) = bg_text_ranges[text_batch_idx];

                            if plain_count > 0 {
                                self.render_text_instance_range(
                                    device, request.encoder, request.output,
                                    plain_start, plain_count,
                                    request.clear_color, first_batch, width, height,
                                )?;
                                first_batch = false;
                            }

                            if styled_count > 0 {
                                self.render_styled_text_instance_range(
                                    device, request.encoder, request.output,
                                    styled_start, styled_count,
                                    request.clear_color, first_batch, width, height,
                                )?;
                                first_batch = false;
                            }

                            text_batch_idx += 1;
                        }
                    }
                    RenderBatch::VibrantText(_) => {
                        // Vibrant text z-interleaving in backdrop path not yet implemented
                        log::debug!("VibrantText batch skipped in render_with_backdrop_internal bg pass");
                    }
                }
            }

            // Clear if no batches were rendered
            if first_batch {
                let _render_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Lumina Background Clear"),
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
            }
        }

        // =========================================================================
        // Pass 1b: Render background with unified batching to scene texture
        // =========================================================================
        // We need scene texture for blur regions to sample from
        {
            use crate::compositor::state::RenderBatch;
            let mut first_batch = true;
            let mut text_batch_idx = 0;

            // Get scene view for rendering
            let scene_view = {
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                // Clone the view reference - we can't hold it across the loop
                resources.render_targets.scene.view.clone()
            };

            for batch in &bg_render_data.batches {
                match batch {
                    RenderBatch::Quads { start, count } => {
                        if *count > 0 {
                            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                            let tex_bind_group = request.texture.unwrap_or_else(|| resources.sdf_pipeline.dummy_texture_bind_group());

                            let load_op = if first_batch {
                                wgpu::LoadOp::Clear(request.clear_color)
                            } else {
                                wgpu::LoadOp::Load
                            };

                            let mut render_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                label: Some("Lumina Background Quads to Scene"),
                                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                    view: &scene_view,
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

                            render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                            render_pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
                            render_pass.set_bind_group(0, tex_bind_group, &[]);
                            render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                            render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                            render_pass.set_vertex_buffer(1, resources.background_buffer.slice());
                            render_pass.draw(0..6, *start..(*start + *count));

                            first_batch = false;
                        }
                    }
                    RenderBatch::Text(_) => {
                        #[cfg(feature = "text")]
                        if text_batch_idx < bg_text_ranges.len() {
                            let (plain_start, plain_count, styled_start, styled_count) = bg_text_ranges[text_batch_idx];

                            if plain_count > 0 {
                                self.render_text_instance_range(
                                    device, request.encoder, &scene_view,
                                    plain_start, plain_count,
                                    request.clear_color, first_batch, width, height,
                                )?;
                                first_batch = false;
                            }

                            if styled_count > 0 {
                                self.render_styled_text_instance_range(
                                    device, request.encoder, &scene_view,
                                    styled_start, styled_count,
                                    request.clear_color, first_batch, width, height,
                                )?;
                                first_batch = false;
                            }

                            text_batch_idx += 1;
                        }
                    }
                    RenderBatch::VibrantText(_) => {
                        // Vibrant text z-interleaving in backdrop scene pass not yet implemented
                        log::debug!("VibrantText batch skipped in render_with_backdrop_internal scene pass");
                    }
                }
            }

            // Clear scene if no batches were rendered
            if first_batch {
                let _render_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Lumina Scene Clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &scene_view,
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
            }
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
            let (pool_w, pool_h) = pool.size();

            resources.blit_pipeline.encode_copy_isolated(
                request.encoder,
                queue,
                device,
                &BlitCopyParams {
                    source: scene_view,
                    target: pool.blur_a_view(i),
                    viewport_width: pool_w,
                    viewport_height: pool_h,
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

        // Pre-compute all region data for uniform preparation
        let region_data: Vec<_> = backdrop.regions.iter().enumerate().map(|(i, region)| {
            let config = &region.config;
            let expanded = &expanded_rects[i];

            let (rx, ry, rw, rh) = region.bounds();

            // Scale original rect to physical pixels for SDF clip masking
            let physical_rect_f = [rx * scale, ry * scale, rw * scale, rh * scale];
            let physical_rect = [
                physical_rect_f[0] as u32,
                physical_rect_f[1] as u32,
                physical_rect_f[2].ceil() as u32,
                physical_rect_f[3].ceil() as u32,
            ];

            // Calculate scissor rect - expanded when displacement is enabled
            // The scissor rect allows pixels to be rendered; the SDF mask clips to rounded corners
            let scissor_rect = if config.displacement_strength > 0.001 {
                // Calculate displacement padding in pixels (same formula as ExpandedRect)
                let max_uv_displacement = config.displacement_strength
                    * config.displacement_ior.max(1.0);
                let region_size = rw.max(rh);
                let displacement_padding = (region_size * max_uv_displacement).ceil() + 8.0;
                let padding = displacement_padding * scale;

                // Expand scissor rect by displacement padding, clamped to viewport
                let sx = (physical_rect_f[0] - padding).max(0.0);
                let sy = (physical_rect_f[1] - padding).max(0.0);
                let sr = (physical_rect_f[0] + physical_rect_f[2] + padding).min(width as f32);
                let sb = (physical_rect_f[1] + physical_rect_f[3] + padding).min(height as f32);
                [sx as u32, sy as u32, (sr - sx).ceil() as u32, (sb - sy).ceil() as u32]
            } else {
                physical_rect
            };

            // Calculate adjusted source_rect that compensates for scissor position
            // Use the expanded scissor rect for proper UV mapping
            let scissor_rect_f = [
                scissor_rect[0] as f32,
                scissor_rect[1] as f32,
                scissor_rect[2] as f32,
                scissor_rect[3] as f32,
            ];
            let adjusted_source_rect = expanded
                .adjusted_source_rect_for_scissor(scissor_rect_f, (width as f32, height as f32));

            // Scale corner radii to physical pixels
            let physical_corner_radii = [
                region.corner_radii[0] * scale,
                region.corner_radii[1] * scale,
                region.corner_radii[2] * scale,
                region.corner_radii[3] * scale,
            ];

            // Get composite UV rect for displacement calculations
            // This maps local (0-1) coordinates to blur texture UV coordinates
            // xy = offset (where original region starts in blur texture)
            // zw = scale (size of original region / expanded region)
            let composite_uv = expanded.composite_uv_rect();
            let composite_uv_scale = [composite_uv[0], composite_uv[1], composite_uv[2], composite_uv[3]];

            (config, physical_rect, scissor_rect, adjusted_source_rect, physical_corner_radii, composite_uv_scale)
        }).collect();

        // Prepare all region uniforms upfront to avoid race condition
        // (All uniform writes must complete before any render passes execute)
        {
            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
            if let Some(ref material_pipeline) = resources.material_pipeline {
                use crate::backend::pipelines::MaterialUniforms;

                let uniforms: Vec<_> = region_data.iter().map(|(config, physical_rect, _scissor_rect, adjusted_source_rect, physical_corner_radii, composite_uv_scale)| {
                    let mut uniform = MaterialUniforms::from_config(
                        config.tint.into(),
                        config.vibrancy,
                        config.brightness,
                        config.noise_intensity,
                        config.linear_space,
                        config.noise_stable,
                        config.blue_noise,
                        time,
                    );
                    uniform.source_rect = *adjusted_source_rect;
                    uniform.clip_rect = [
                        physical_rect[0] as f32,
                        physical_rect[1] as f32,
                        physical_rect[2] as f32,
                        physical_rect[3] as f32,
                    ];
                    uniform.corner_radii = *physical_corner_radii;
                    // Add corner smoothing for squircle SDF mask (Liquid Glass)
                    uniform.corner_smoothing = [config.corner_smoothing, 0.0, 0.0, 0.0];
                    // Add displacement parameters for Liquid Glass lens effect
                    // w = raw time for animated effects (Ripple, HeatHaze, Swirl)
                    uniform.displacement = [
                        config.displacement_shape as f32,
                        config.displacement_strength,
                        config.displacement_ior,
                        time, // raw time for animated displacement effects
                    ];
                    // Add composite UV scale for correct displacement mapping
                    uniform.composite_uv_scale = *composite_uv_scale;
                    uniform
                }).collect();

                // This writes all uniforms to the dynamic buffer with proper offsets
                if let Err(e) = material_pipeline.prepare_region_uniforms(queue, &uniforms) {
                    return Err(CompositorError::TooManyBackdropRegions {
                        requested: e.requested,
                        capacity: e.capacity,
                    });
                }
            }
        }

        // Now composite each region using the pre-prepared uniforms
        for (i, _region) in backdrop.regions.iter().enumerate() {
            // scissor_rect is expanded for displacement; physical_rect is the original for SDF masking
            let (config, _physical_rect, scissor_rect, adjusted_source_rect, physical_corner_radii, _composite_uv_scale) = region_data[i];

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
                    scissor_rect,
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
                    scissor_rect,
                    physical_corner_radii,
                    time,
                )?;
            }
        }

        // =========================================================================
        // Pass 4: Render foreground with unified batching (interleaved quads + text)
        // =========================================================================
        {
            use crate::compositor::state::RenderBatch;
            let mut text_batch_idx = 0;
            let mut vibrant_batch_idx = 0;

            for batch in &fg_render_data.batches {
                match batch {
                    RenderBatch::Quads { start, count } => {
                        if *count > 0 {
                            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;

                            let mut render_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                label: Some("Lumina Foreground Quads"),
                                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                    view: request.output,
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
                            render_pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
                            render_pass.set_bind_group(0, resources.sdf_pipeline.dummy_texture_bind_group(), &[]);
                            render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                            render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                            render_pass.set_vertex_buffer(1, resources.foreground_buffer.slice());
                            render_pass.draw(0..6, *start..(*start + *count));
                        }
                    }
                    RenderBatch::Text(_) => {
                        #[cfg(feature = "text")]
                        if text_batch_idx < fg_text_ranges.len() {
                            let (plain_start, plain_count, styled_start, styled_count) = fg_text_ranges[text_batch_idx];

                            if plain_count > 0 {
                                self.render_text_instance_range(
                                    device, request.encoder, request.output,
                                    plain_start, plain_count,
                                    request.clear_color, false, width, height,
                                )?;
                            }

                            if styled_count > 0 {
                                self.render_styled_text_instance_range(
                                    device, request.encoder, request.output,
                                    styled_start, styled_count,
                                    request.clear_color, false, width, height,
                                )?;
                            }

                            text_batch_idx += 1;
                        }
                    }
                    RenderBatch::VibrantText(_) => {
                        #[cfg(feature = "text")]
                        if vibrant_batch_idx < fg_vibrant_ranges.len() {
                            let (start, count, ref config) = fg_vibrant_ranges[vibrant_batch_idx];
                            if count > 0 {
                                // Blit output→scene for backdrop sampling
                                self.blit_output_to_scene(device, queue, request.encoder, request.output, width, height)?;

                                // Render vibrant text
                                self.render_vibrant_text_instance_range(
                                    device,
                                    request.encoder,
                                    request.output,
                                    start,
                                    count,
                                    config,
                                    false,
                                    width,
                                    height,
                                )?;
                            }
                            vibrant_batch_idx += 1;
                        }
                    }
                }
            }
        }

        // bg_vibrant_ranges not used - bg VibrantText skipped (can't sample from scene during bg render)
        let _ = &bg_vibrant_ranges;

        Ok(())
    }

    /// Accessibility: Renders backdrop regions as solid colors instead of blur effects.
    ///
    /// This method is used when `reduced_transparency` is enabled on any backdrop region.
    /// It provides an accessible alternative for users who have motion sensitivity or
    /// prefer reduced visual effects (e.g., macOS "Reduce transparency" setting).
    ///
    /// Instead of blur effects, each region is rendered as a solid color quad using
    /// the region's `solid_fallback_color`.
    ///
    /// Uses unified batching to interleave text with quads by z-index:
    /// - Text with z < min_backdrop_z renders with background
    /// - Text with z >= min_backdrop_z renders after backdrop regions
    fn render_with_solid_backdrop(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: RenderRequest,
        instances: &[QuadInstance],
        foreground_instances: &[QuadInstance],
    ) -> Result<(), CompositorError> {
        let backdrop = request.backdrop.as_ref().ok_or(CompositorError::NotInitialized)?;

        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let time = request.time;

        // Prepare push constants for SDF pipeline
        let push_constants = SdfPushConstants::new(
            [width as f32, height as f32],
            time,
            request.cursor,
        );

        // =========================================================================
        // Unified batching: partition text by z relative to backdrop regions
        // =========================================================================
        #[cfg(feature = "text")]
        {
            use crate::compositor::state::{RenderBatch, SortedRenderData};

            // Get min z-index of foreground (backdrop) quads to partition text
            let min_backdrop_z = foreground_instances
                .iter()
                .map(|q| q.position[2])
                .fold(f32::INFINITY, f32::min);

            // Partition ALL text by z relative to backdrop (including vibrant)
            // from_items() will separate vibrant text into VibrantText batches internally
            let all_text = std::mem::take(&mut self.state.queued_text);
            let (background_text, foreground_text): (Vec<_>, Vec<_>) = all_text
                .into_iter()
                .partition(|t| t.z_index < min_backdrop_z);

            // Create solid color quads for regions
            let solid_quads: Vec<QuadInstance> = backdrop
                .regions
                .iter()
                .filter(|r| r.config.reduced_transparency)
                .map(|region| {
                    let (x, y, w, h) = region.bounds();
                    QuadInstance::new()
                        .at(x, y)
                        .size(w, h)
                        .color(region.config.solid_fallback_color)
                        .corner_radii(region.corner_radii)
                })
                .collect();

            // Sort background quads + text together
            let bg_render_data = SortedRenderData::from_items(instances, background_text);
            self.state.current_max_z = Some(bg_render_data.max_z.max(
                foreground_instances.iter().map(|q| q.position[2]).fold(0.0f32, f32::max)
            ).max(
                foreground_text.iter().map(|t| t.z_index).fold(0.0f32, f32::max)
            ));

            // Upload background quads
            if !bg_render_data.sorted_quads.is_empty() {
                let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                self.state.scale_and_upload_to_buffer(queue, &mut resources.background_buffer, &bg_render_data.sorted_quads);
            }

            // Sort foreground quads + text together
            let fg_render_data = SortedRenderData::from_items(foreground_instances, foreground_text);

            // Upload foreground quads
            if !fg_render_data.sorted_quads.is_empty() {
                let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                self.state.scale_and_upload_to_buffer(queue, &mut resources.foreground_buffer, &fg_render_data.sorted_quads);
            }

            // Upload solid regions
            {
                let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                self.state.scale_and_upload_to_buffer(queue, &mut resources.solid_region_buffer, &solid_quads);
            }

            // Pre-accumulate ALL text for both phases (including vibrant)
            let mut bg_text_ranges: Vec<(usize, u32, u32, u32, u32)> = Vec::new();
            let mut fg_text_ranges: Vec<(usize, u32, u32, u32, u32)> = Vec::new();
            let mut bg_vibrant_ranges: Vec<(usize, u32, u32, crate::compositor::state::VibrantTextConfig)> = Vec::new();
            let mut fg_vibrant_ranges: Vec<(usize, u32, u32, crate::compositor::state::VibrantTextConfig)> = Vec::new();
            self.state.scaled_text_buffer.clear();
            self.state.scaled_styled_text_buffer.clear();
            self.state.scaled_vibrant_text_buffer.clear();

            // Accumulate background text (including vibrant)
            for (batch_idx, batch) in bg_render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Text(text_items) => {
                        let plain_start = self.state.scaled_text_buffer.len() as u32;
                        let styled_start = self.state.scaled_styled_text_buffer.len() as u32;

                        for text in text_items {
                            self.accumulate_text_instances(queue, text, scale)?;
                        }

                        let plain_count = self.state.scaled_text_buffer.len() as u32 - plain_start;
                        let styled_count = self.state.scaled_styled_text_buffer.len() as u32 - styled_start;
                        if plain_count > 0 || styled_count > 0 {
                            bg_text_ranges.push((batch_idx, plain_start, plain_count, styled_start, styled_count));
                        }
                    }
                    RenderBatch::VibrantText(texts) => {
                        let start = self.state.scaled_vibrant_text_buffer.len() as u32;
                        let config = texts.first().and_then(|t| t.vibrant).unwrap_or_default();
                        for text in texts {
                            self.accumulate_vibrant_text_instances(queue, text, scale)?;
                        }
                        let count = self.state.scaled_vibrant_text_buffer.len() as u32 - start;
                        if count > 0 {
                            bg_vibrant_ranges.push((batch_idx, start, count, config));
                        }
                    }
                    RenderBatch::Quads { .. } => {}
                }
            }

            // Accumulate foreground text (including vibrant)
            for (batch_idx, batch) in fg_render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Text(text_items) => {
                        let plain_start = self.state.scaled_text_buffer.len() as u32;
                        let styled_start = self.state.scaled_styled_text_buffer.len() as u32;

                        for text in text_items {
                            self.accumulate_text_instances(queue, text, scale)?;
                        }

                        let plain_count = self.state.scaled_text_buffer.len() as u32 - plain_start;
                        let styled_count = self.state.scaled_styled_text_buffer.len() as u32 - styled_start;
                        if plain_count > 0 || styled_count > 0 {
                            fg_text_ranges.push((batch_idx, plain_start, plain_count, styled_start, styled_count));
                        }
                    }
                    RenderBatch::VibrantText(texts) => {
                        let start = self.state.scaled_vibrant_text_buffer.len() as u32;
                        let config = texts.first().and_then(|t| t.vibrant).unwrap_or_default();
                        for text in texts {
                            self.accumulate_vibrant_text_instances(queue, text, scale)?;
                        }
                        let count = self.state.scaled_vibrant_text_buffer.len() as u32 - start;
                        if count > 0 {
                            fg_vibrant_ranges.push((batch_idx, start, count, config));
                        }
                    }
                    RenderBatch::Quads { .. } => {}
                }
            }

            // Normalize and upload all text instances ONCE
            let max_z = self.state.current_max_z.unwrap_or(1.0);
            let z_scale = if max_z > 0.0 { 0.999 / max_z } else { 1.0 };

            if !self.state.scaled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_text_buffer {
                    inst.z_index[0] *= z_scale;
                }
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let buffer = resources.text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let total = self.state.scaled_text_buffer.len().min(self.state.buffer_capacity);
                queue.write_buffer(buffer, 0, bytemuck::cast_slice(&self.state.scaled_text_buffer[..total]));
            }

            if !self.state.scaled_styled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_styled_text_buffer {
                    inst.z_index[0] *= z_scale;
                }
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let buffer = resources.styled_text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let total = self.state.scaled_styled_text_buffer.len().min(self.state.buffer_capacity);
                queue.write_buffer(buffer, 0, bytemuck::cast_slice(&self.state.scaled_styled_text_buffer[..total]));
            }

            if !self.state.scaled_vibrant_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_vibrant_text_buffer {
                    inst.z_index[0] *= z_scale;
                }
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let buffer = resources.vibrant_text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let total = self.state.scaled_vibrant_text_buffer.len().min(self.state.buffer_capacity);
                queue.write_buffer(buffer, 0, bytemuck::cast_slice(&self.state.scaled_vibrant_text_buffer[..total]));
            }

            // =========================================================================
            // Pass 1: Render background (quads + text interleaved)
            // =========================================================================
            let mut first_batch = true;
            let mut bg_text_idx = 0;

            for (batch_idx, batch) in bg_render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Quads { start, count } => {
                        self.render_quad_batch_simple(
                            request.encoder, request.output, *start, *count,
                            request.clear_color, &push_constants, first_batch,
                            request.texture, None, scale, width, height,
                        )?;
                        first_batch = false;
                    }
                    RenderBatch::Text(_) => {
                        if bg_text_idx < bg_text_ranges.len() && bg_text_ranges[bg_text_idx].0 == batch_idx {
                            let (_, plain_start, plain_count, styled_start, styled_count) = bg_text_ranges[bg_text_idx];
                            if plain_count > 0 {
                                self.render_text_instance_range(device, request.encoder, request.output, plain_start, plain_count, request.clear_color, first_batch, width, height)?;
                                first_batch = false;
                            }
                            if styled_count > 0 {
                                self.render_styled_text_instance_range(device, request.encoder, request.output, styled_start, styled_count, request.clear_color, first_batch, width, height)?;
                                first_batch = false;
                            }
                            bg_text_idx += 1;
                        }
                    }
                    RenderBatch::VibrantText(_) => {
                        // Vibrant text z-interleaving in solid backdrop path not yet implemented
                        log::debug!("VibrantText batch skipped in render_with_solid_backdrop bg pass");
                    }
                }
            }

            // Clear if nothing rendered yet
            if first_batch {
                let _pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Lumina Clear Pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: request.output,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(request.clear_color), store: wgpu::StoreOp::Store },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
            }

            // =========================================================================
            // Pass 2: Render solid color quads for backdrop regions
            // =========================================================================
            {
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let count = resources.solid_region_buffer.len();
                if count > 0 {
                    let mut render_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Solid Backdrop Regions"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: request.output,
                            resolve_target: None,
                            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    });
                    render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                    render_pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
                    render_pass.set_bind_group(0, resources.sdf_pipeline.dummy_texture_bind_group(), &[]);
                    render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                    render_pass.set_vertex_buffer(1, resources.solid_region_buffer.slice());
                    render_pass.draw(0..6, 0..count as u32);
                }
            }

            // =========================================================================
            // Pass 3: Render foreground (quads + text interleaved)
            // =========================================================================
            let mut fg_text_idx = 0;
            let mut fg_vibrant_idx = 0;
            for (batch_idx, batch) in fg_render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Quads { start, count } => {
                        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                        let mut render_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("Lumina Foreground Quad Batch"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: request.output,
                                resolve_target: None,
                                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                                depth_slice: None,
                            })],
                            depth_stencil_attachment: None,
                            timestamp_writes: None,
                            occlusion_query_set: None,
                        });
                        render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                        render_pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
                        render_pass.set_bind_group(0, resources.sdf_pipeline.dummy_texture_bind_group(), &[]);
                        render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                        render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                        render_pass.set_vertex_buffer(1, resources.foreground_buffer.slice());
                        render_pass.draw(0..6, *start..*start + *count);
                    }
                    RenderBatch::Text(_) => {
                        if fg_text_idx < fg_text_ranges.len() && fg_text_ranges[fg_text_idx].0 == batch_idx {
                            let (_, plain_start, plain_count, styled_start, styled_count) = fg_text_ranges[fg_text_idx];
                            if plain_count > 0 {
                                self.render_text_instance_range(device, request.encoder, request.output, plain_start, plain_count, request.clear_color, false, width, height)?;
                            }
                            if styled_count > 0 {
                                self.render_styled_text_instance_range(device, request.encoder, request.output, styled_start, styled_count, request.clear_color, false, width, height)?;
                            }
                            fg_text_idx += 1;
                        }
                    }
                    RenderBatch::VibrantText(_) => {
                        if fg_vibrant_idx < fg_vibrant_ranges.len() && fg_vibrant_ranges[fg_vibrant_idx].0 == batch_idx {
                            let (_, start, count, ref config) = fg_vibrant_ranges[fg_vibrant_idx];
                            if count > 0 {
                                // Blit output→scene for backdrop sampling
                                self.blit_output_to_scene(device, queue, request.encoder, request.output, width, height)?;

                                // Render vibrant text
                                self.render_vibrant_text_instance_range(
                                    device,
                                    request.encoder,
                                    request.output,
                                    start,
                                    count,
                                    config,
                                    false,
                                    width,
                                    height,
                                )?;
                            }
                            fg_vibrant_idx += 1;
                        }
                    }
                }
            }

            // bg_vibrant_ranges not used - bg VibrantText skipped (solid fallback doesn't need vibrant sampling)
            let _ = &bg_vibrant_ranges;
        }

        // Non-text path
        #[cfg(not(feature = "text"))]
        {
            let solid_quads: Vec<QuadInstance> = backdrop.regions.iter()
                .filter(|r| r.config.reduced_transparency)
                .map(|region| {
                    let (x, y, w, h) = region.bounds();
                    QuadInstance::new().at(x, y).size(w, h).color(region.config.solid_fallback_color).corner_radii(region.corner_radii)
                }).collect();

            {
                let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                self.state.scale_and_upload_to_buffer(queue, &mut resources.background_buffer, instances);
                self.state.scale_and_upload_to_buffer(queue, &mut resources.solid_region_buffer, &solid_quads);
                self.state.scale_and_upload_to_buffer(queue, &mut resources.foreground_buffer, foreground_instances);
            }

            // Pass 1: Background
            {
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let count = resources.background_buffer.len();
                let mut render_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Lumina Background Pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: request.output, resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(request.clear_color), store: wgpu::StoreOp::Store },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None,
                });
                if count > 0 {
                    let tex = request.texture.unwrap_or_else(|| resources.sdf_pipeline.dummy_texture_bind_group());
                    render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                    render_pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
                    render_pass.set_bind_group(0, tex, &[]); render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                    render_pass.set_vertex_buffer(1, resources.background_buffer.slice());
                    render_pass.draw(0..6, 0..count as u32);
                }
            }
            // Pass 2: Solid regions
            {
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let count = resources.solid_region_buffer.len();
                if count > 0 {
                    let mut render_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Solid Regions"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: request.output, resolve_target: None,
                            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None,
                    });
                    render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                    render_pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
                    render_pass.set_bind_group(0, resources.sdf_pipeline.dummy_texture_bind_group(), &[]);
                    render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                    render_pass.set_vertex_buffer(1, resources.solid_region_buffer.slice());
                    render_pass.draw(0..6, 0..count as u32);
                }
            }
            // Pass 3: Foreground
            {
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let count = resources.foreground_buffer.len();
                if count > 0 {
                    let mut render_pass = request.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Foreground Pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: request.output, resolve_target: None,
                            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None,
                    });
                    render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                    render_pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
                    render_pass.set_bind_group(0, resources.sdf_pipeline.dummy_texture_bind_group(), &[]);
                    render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                    render_pass.set_vertex_buffer(1, resources.foreground_buffer.slice());
                    render_pass.draw(0..6, 0..count as u32);
                }
            }
        }

        Ok(())
    }

    /// Helper to accumulate text instances into scaled buffers.
    #[cfg(feature = "text")]
    fn accumulate_text_instances(
        &mut self,
        queue: &wgpu::Queue,
        text: &crate::compositor::state::QueuedText,
        scale: f32,
    ) -> Result<(), CompositorError> {
        let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
        let text_renderer = resources.text_renderer.as_mut().ok_or(CompositorError::TextNotEnabled)?;
        let glyph_atlas = resources.glyph_atlas.as_mut().ok_or(CompositorError::TextNotEnabled)?;

        let buffer = if let Some(max_width) = text.max_width {
            text_renderer.create_buffer_with_width(&text.content, text.font_size, text.line_height, max_width)
        } else {
            text_renderer.create_buffer(&text.content, text.font_size, text.line_height)
        };

        let z = text.z_index;

        if let Some(style) = text.style {
            let instances = text_renderer.prepare_buffer_styled(&buffer, glyph_atlas, queue, text.position, style);
            if (scale - 1.0).abs() >= 0.001 {
                self.state.scaled_styled_text_buffer.extend(instances.iter().map(|i| {
                    let mut scaled = i.scaled(scale);
                    scaled.z_index[0] = z;
                    scaled
                }));
            } else {
                self.state.scaled_styled_text_buffer.extend(instances.into_iter().map(|mut i| {
                    i.z_index[0] = z;
                    i
                }));
            }
        } else {
            let instances = text_renderer.prepare_buffer(&buffer, glyph_atlas, queue, text.position, text.color.into());
            if (scale - 1.0).abs() >= 0.001 {
                self.state.scaled_text_buffer.extend(instances.iter().map(|i| {
                    let mut scaled = i.scaled(scale);
                    scaled.z_index[0] = z;
                    scaled
                }));
            } else {
                self.state.scaled_text_buffer.extend(instances.into_iter().map(|mut i| {
                    i.z_index[0] = z;
                    i
                }));
            }
        }

        Ok(())
    }

    /// Helper to accumulate vibrant text instances into the vibrant buffer.
    #[cfg(feature = "text")]
    fn accumulate_vibrant_text_instances(
        &mut self,
        queue: &wgpu::Queue,
        text: &crate::compositor::state::QueuedText,
        scale: f32,
    ) -> Result<(), CompositorError> {
        let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
        let text_renderer = resources.text_renderer.as_mut().ok_or(CompositorError::TextNotEnabled)?;
        let glyph_atlas = resources.glyph_atlas.as_mut().ok_or(CompositorError::TextNotEnabled)?;

        let buffer = if let Some(max_width) = text.max_width {
            text_renderer.create_buffer_with_width(&text.content, text.font_size, text.line_height, max_width)
        } else {
            text_renderer.create_buffer(&text.content, text.font_size, text.line_height)
        };

        let instances = text_renderer.prepare_buffer(&buffer, glyph_atlas, queue, text.position, text.color.into());

        let z = text.z_index;
        if (scale - 1.0).abs() >= 0.001 {
            self.state.scaled_vibrant_text_buffer.extend(instances.iter().map(|i| {
                let mut scaled = i.scaled(scale);
                scaled.z_index[0] = z;
                scaled
            }));
        } else {
            self.state.scaled_vibrant_text_buffer.extend(instances.into_iter().map(|mut i| {
                i.z_index[0] = z;
                i
            }));
        }

        Ok(())
    }

    /// Composites a region using the standard (non-adaptive) path.
    ///
    /// Note: Uniforms must be prepared via `prepare_region_uniforms()` before calling this.
    #[allow(clippy::too_many_arguments)]
    fn composite_region_standard(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        region_index: usize,
        blur_result_in_a: bool,
        config: &crate::compositor::BackdropConfig,
        source_rect: [f32; 4],
        physical_rect: [u32; 4],
        physical_corner_radii: [f32; 4],
        _time: f32,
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
            || config.noise_intensity > 0.001
            || config.displacement_shape > 0;

        let (width, height) = self.state.physical_size;

        if has_material_effects {
            if let Some(ref material_pipeline) = resources.material_pipeline {
                // Use dynamic uniform method to avoid race condition
                // Uniforms were prepared via prepare_region_uniforms() before this loop
                material_pipeline.encode_composite_with_region_index(
                    encoder,
                    device,
                    region_index,
                    &MaterialCompositeParams {
                        source: blur_result_view,
                        target: output,
                        viewport_width: width,
                        viewport_height: height,
                        tint: config.tint.into(),
                        clear: false,
                        vibrancy: config.vibrancy,
                        brightness: config.brightness,
                        noise_intensity: config.noise_intensity,
                        linear_space: config.linear_space,
                        stable_noise: config.noise_stable,
                        blue_noise: config.blue_noise,
                        time: 0.0, // Not used - already baked into uniforms
                        scissor_rect: Some(physical_rect),
                        corner_radii: physical_corner_radii,
                        displacement_shape: config.displacement_shape,
                    },
                    source_rect, // Not used - already baked into uniforms
                );
            }
        } else {
            // Simple blit with scissor rect and adjusted source_rect UV mapping
            resources.blit_pipeline.encode_copy_isolated(
                encoder,
                _queue,
                device,
                &BlitCopyParams {
                    source: blur_result_view,
                    target: output,
                    viewport_width: width,
                    viewport_height: height,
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
    ///
    /// Note: Uniforms must be prepared via `prepare_region_uniforms()` before calling this.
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
        _time: f32,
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

        // Use temporal composite pipeline with dynamic uniform method
        // Uniforms were prepared via prepare_region_uniforms() before this loop
        let (width, height) = self.state.physical_size;
        if let Some(ref material_pipeline) = resources.material_pipeline {
            material_pipeline.encode_composite_temporal_with_region_index(
                encoder,
                queue,
                device,
                region_index,
                &TemporalCompositeParams {
                    base: MaterialCompositeParams {
                        source: blur_result_view,
                        target: output,
                        viewport_width: width,
                        viewport_height: height,
                        tint: config.tint.into(),
                        clear: false,
                        vibrancy: config.vibrancy,
                        brightness: config.brightness,
                        noise_intensity: config.noise_intensity,
                        linear_space: config.linear_space,
                        stable_noise: config.noise_stable,
                        blue_noise: config.blue_noise,
                        time: 0.0, // Not used - already baked into uniforms
                        scissor_rect: Some(physical_rect),
                        corner_radii: physical_corner_radii,
                        displacement_shape: config.displacement_shape,
                    },
                    previous_frame: history_view,
                    adaptive_config: &effective_adaptive,
                },
                source_rect, // Not used - already baked into uniforms
            );
        }

        // Copy the blur result to history for next frame's temporal blending
        // (separate scope to avoid borrow conflicts)
        {
            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
            let pool = resources.region_blur_pool.as_ref().ok_or(CompositorError::NotInitialized)?;
            let (pool_w, pool_h) = pool.size();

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
                        viewport_width: pool_w,
                        viewport_height: pool_h,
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

    /// Renders text queued via the high-level `text()` API.
    ///
    /// This processes all text queued with `compositor.text().queue()` and renders
    /// it on top of the current frame. The queue is automatically cleared after rendering.
    ///
    /// Text marked with `.scalable()` is rendered using the SDF pipeline for resolution-
    /// independent scaling. Regular text uses the raster pipeline which is more memory-efficient
    /// for fixed-size text.
    ///
    /// If high-level text support is not enabled (via `CompositorBuilder::with_text()`),
    /// this method returns Ok(()) immediately without doing anything.
    ///
    /// Requires the `text` feature. When disabled, this is a no-op.
    #[cfg(feature = "text")]
    pub(crate) fn render_queued_text(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
    ) -> Result<(), CompositorError> {
        // Early exit if no queued text
        if self.state.queued_text.is_empty() {
            return Ok(());
        }

        // Check if high-level text support is enabled
        let has_text_support = self.resources.as_ref()
            .is_some_and(|r| r.has_text_support());
        if !has_text_support {
            // Text was queued but support not enabled - clear queue and return
            self.state.queued_text.clear();
            return Ok(());
        }

        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;

        // Take queued text to process (clears the queue)
        let queued = std::mem::take(&mut self.state.queued_text);

        // First partition: vibrant vs non-vibrant
        let (vibrant_text, non_vibrant_text): (Vec<_>, Vec<_>) =
            queued.into_iter().partition(|t| t.vibrant.is_some());

        // Second partition: raster (non-scalable) and SDF (scalable) for non-vibrant
        let (raster_text, sdf_text): (Vec<_>, Vec<_>) =
            non_vibrant_text.into_iter().partition(|t| !t.scalable);

        // =========================================================================
        // Render raster text (non-scalable, non-vibrant)
        // =========================================================================
        if !raster_text.is_empty() {
            self.render_raster_text(device, queue, encoder, output, &raster_text, width, height, scale)?;
        }

        // =========================================================================
        // Render SDF text (scalable, non-vibrant)
        // =========================================================================
        #[cfg(feature = "text-sdf")]
        if !sdf_text.is_empty() {
            self.render_sdf_text(device, queue, encoder, output, &sdf_text, width, height, scale)?;
        }

        // If text-sdf feature is not enabled, scalable text falls back to raster
        #[cfg(not(feature = "text-sdf"))]
        if !sdf_text.is_empty() {
            self.render_raster_text(device, queue, encoder, output, &sdf_text, width, height, scale)?;
        }

        // =========================================================================
        // Render vibrant text (backdrop-adaptive)
        // =========================================================================
        if !vibrant_text.is_empty() {
            self.render_vibrant_text(device, queue, encoder, output, &vibrant_text, width, height, scale)?;
        }

        Ok(())
    }

    /// Renders raster (non-SDF) text using TextPipeline and StyledTextPipeline.
    ///
    /// Text with style effects (shadow, outline) uses StyledTextPipeline.
    /// Plain text uses the standard TextPipeline.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    fn render_raster_text(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        text_items: &[crate::compositor::state::QueuedText],
        width: u32,
        height: u32,
        scale: f32,
    ) -> Result<(), CompositorError> {
        // Separate plain text from styled text
        let (plain_items, styled_items): (Vec<_>, Vec<_>) = text_items
            .iter()
            .partition(|t| t.style.is_none());

        // Render plain text with TextPipeline
        if !plain_items.is_empty() {
            self.render_plain_text(device, queue, encoder, output, &plain_items, width, height, scale)?;
        }

        // Render styled text with StyledTextPipeline
        if !styled_items.is_empty() {
            self.render_styled_text(device, queue, encoder, output, &styled_items, width, height, scale)?;
        }

        Ok(())
    }

    /// Renders plain text (no style effects) using TextPipeline.
    ///
    /// Text items are grouped by clip_bounds and rendered with per-draw scissor rects
    /// within a single render pass. All glyph instances are prepared into one buffer,
    /// then each clip_bounds group is drawn with its appropriate scissor rect.
    #[cfg(feature = "text")]
    fn render_plain_text(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        text_items: &[&crate::compositor::state::QueuedText],
        width: u32,
        height: u32,
        scale: f32,
    ) -> Result<(), CompositorError> {
        if text_items.is_empty() {
            return Ok(());
        }

        self.state.scaled_text_buffer.clear();

        // Group text items by clip_bounds, tracking instance ranges for each group
        // Each group entry: (clip_bounds, start_instance, instance_count)
        let mut groups: Vec<(Option<[f32; 4]>, u32, u32)> = Vec::new();
        let mut current_clip_bounds: Option<Option<[f32; 4]>> = None;
        let mut group_start: u32 = 0;

        for &text in text_items {
            let instance_start = self.state.scaled_text_buffer.len() as u32;

            // Prepare glyph instances for this text item
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
            let text_renderer = resources.text_renderer.as_mut().ok_or(CompositorError::TextNotEnabled)?;
            let glyph_atlas = resources.glyph_atlas.as_mut().ok_or(CompositorError::TextNotEnabled)?;

            let buffer = if let Some(max_width) = text.max_width {
                text_renderer.create_buffer_with_width(
                    &text.content,
                    text.font_size,
                    text.line_height,
                    max_width,
                )
            } else {
                text_renderer.create_buffer(
                    &text.content,
                    text.font_size,
                    text.line_height,
                )
            };

            let instances = text_renderer.prepare_buffer(
                &buffer,
                glyph_atlas,
                queue,
                text.position,
                text.color.into(),
            );

            // Apply z_index to each glyph instance (normalized later before GPU upload)
            let z = text.z_index;
            if (scale - 1.0).abs() >= 0.001 {
                self.state.scaled_text_buffer.extend(instances.iter().map(|i| {
                    let mut scaled = i.scaled(scale);
                    scaled.z_index[0] = z;
                    scaled
                }));
            } else {
                self.state.scaled_text_buffer.extend(instances.into_iter().map(|mut i| {
                    i.z_index[0] = z;
                    i
                }));
            }

            // Track groups by clip_bounds
            if current_clip_bounds != Some(text.clip_bounds) {
                // Finalize previous group if it had instances
                if let Some(prev_bounds) = current_clip_bounds {
                    let count = instance_start - group_start;
                    if count > 0 {
                        groups.push((prev_bounds, group_start, count));
                    }
                }
                // Start new group
                current_clip_bounds = Some(text.clip_bounds);
                group_start = instance_start;
            }
        }

        // Finalize last group
        if let Some(bounds) = current_clip_bounds {
            let count = self.state.scaled_text_buffer.len() as u32 - group_start;
            if count > 0 {
                groups.push((bounds, group_start, count));
            }
        }

        if self.state.scaled_text_buffer.is_empty() {
            return Ok(());
        }

        // Normalize z_index values to [0, 1] range for NDC depth
        // Use global max_z if available (for consistent quad/text interleaving)
        let max_z = self.state.current_max_z.unwrap_or_else(|| {
            self.state.scaled_text_buffer.iter()
                .map(|i| i.z_index[0])
                .fold(1.0_f32, |a, b| a.max(b))
        });

        if max_z > 0.0 {
            // Normalize: map [0, max_z] -> [0, 1]
            // Using 0.999 as max to avoid z-fighting at far plane
            let scale = 0.999 / max_z;
            for inst in &mut self.state.scaled_text_buffer {
                inst.z_index[0] *= scale;
            }
        }

        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let text_pipeline = resources.text_pipeline.as_ref().ok_or(CompositorError::TextPipelineNotInitialized)?;
        let glyph_atlas = resources.glyph_atlas.as_ref().ok_or(CompositorError::TextNotEnabled)?;
        let text_instance_buffer = resources.text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;

        let text_uniforms = TextUniforms {
            viewport_size: [width as f32, height as f32],
            _padding: [0.0, 0.0],
        };
        text_pipeline.update_uniforms(queue, &text_uniforms);

        let buffer_capacity = self.state.buffer_capacity;
        let total_instances = self.state.scaled_text_buffer.len().min(buffer_capacity);

        if self.state.scaled_text_buffer.len() > buffer_capacity {
            log::warn!(
                "[lumina::compositor] Text instance buffer overflow: {} instances but only {} capacity.",
                self.state.scaled_text_buffer.len(),
                buffer_capacity
            );
        }

        // Write ALL instances to GPU buffer
        queue.write_buffer(
            text_instance_buffer,
            0,
            bytemuck::cast_slice(&self.state.scaled_text_buffer[..total_instances]),
        );

        let atlas_bind_group_key = text_pipeline.ensure_atlas_bind_group_cached(
            device,
            glyph_atlas.texture_view(),
        );
        let atlas_bind_group = text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key);

        // Single render pass for all text
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Plain Text Pass"),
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

        render_pass.set_pipeline(text_pipeline.pipeline());
        render_pass.set_bind_group(0, text_pipeline.uniform_bind_group(), &[]);
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, text_instance_buffer.slice(..));

        // Draw each group with its scissor rect
        for (clip_bounds, start, count) in groups {
            // Clamp to buffer capacity
            let clamped_start = start.min(total_instances as u32);
            let clamped_count = count.min(total_instances as u32 - clamped_start);
            if clamped_count == 0 {
                continue;
            }

            // Set scissor rect for this group
            if let Some([x, y, w, h]) = clip_bounds {
                // Convert logical to physical pixels and clamp to viewport
                let phys_x = (x * scale).round() as u32;
                let phys_y = (y * scale).round() as u32;
                let phys_w = (w * scale).round() as u32;
                let phys_h = (h * scale).round() as u32;
                if let Some((cx, cy, cw, ch)) = super::clamp_scissor_rect(phys_x, phys_y, phys_w, phys_h, width, height) {
                    render_pass.set_scissor_rect(cx, cy, cw, ch);
                } else {
                    // Scissor rect fully outside viewport, skip this draw
                    continue;
                }
            } else {
                // Reset to full viewport for unclipped text
                render_pass.set_scissor_rect(0, 0, width, height);
            }

            // Draw this group's instances
            render_pass.draw(0..6, clamped_start..clamped_start + clamped_count);
        }

        Ok(())
    }

    /// Renders styled text (shadow, outline effects) using StyledTextPipeline.
    ///
    /// Like `render_plain_text`, styled text items are grouped by clip_bounds and
    /// rendered with per-draw scissor rects within a single render pass.
    #[cfg(feature = "text")]
    fn render_styled_text(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        text_items: &[&crate::compositor::state::QueuedText],
        width: u32,
        height: u32,
        scale: f32,
    ) -> Result<(), CompositorError> {
        if text_items.is_empty() {
            return Ok(());
        }

        self.state.scaled_styled_text_buffer.clear();

        // Group text items by clip_bounds, tracking instance ranges for each group
        // Each group entry: (clip_bounds, start_instance, instance_count)
        let mut groups: Vec<(Option<[f32; 4]>, u32, u32)> = Vec::new();
        let mut current_clip_bounds: Option<Option<[f32; 4]>> = None;
        let mut group_start: u32 = 0;

        for &text in text_items {
            let instance_start = self.state.scaled_styled_text_buffer.len() as u32;
            let style = text.style.expect("styled text must have style");

            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
            let text_renderer = resources.text_renderer.as_mut().ok_or(CompositorError::TextNotEnabled)?;
            let glyph_atlas = resources.glyph_atlas.as_mut().ok_or(CompositorError::TextNotEnabled)?;

            let buffer = if let Some(max_width) = text.max_width {
                text_renderer.create_buffer_with_width(
                    &text.content,
                    text.font_size,
                    text.line_height,
                    max_width,
                )
            } else {
                text_renderer.create_buffer(
                    &text.content,
                    text.font_size,
                    text.line_height,
                )
            };

            let instances = text_renderer.prepare_buffer_styled(
                &buffer,
                glyph_atlas,
                queue,
                text.position,
                style,
            );

            // Apply z_index to each glyph instance (normalized later before GPU upload)
            let z = text.z_index;
            if (scale - 1.0).abs() >= 0.001 {
                self.state.scaled_styled_text_buffer.extend(instances.iter().map(|i| {
                    let mut scaled = i.scaled(scale);
                    scaled.z_index[0] = z;
                    scaled
                }));
            } else {
                self.state.scaled_styled_text_buffer.extend(instances.into_iter().map(|mut i| {
                    i.z_index[0] = z;
                    i
                }));
            }

            // Track groups by clip_bounds
            if current_clip_bounds != Some(text.clip_bounds) {
                // Finalize previous group if it had instances
                if let Some(prev_bounds) = current_clip_bounds {
                    let count = instance_start - group_start;
                    if count > 0 {
                        groups.push((prev_bounds, group_start, count));
                    }
                }
                // Start new group
                current_clip_bounds = Some(text.clip_bounds);
                group_start = instance_start;
            }
        }

        // Finalize last group
        if let Some(bounds) = current_clip_bounds {
            let count = self.state.scaled_styled_text_buffer.len() as u32 - group_start;
            if count > 0 {
                groups.push((bounds, group_start, count));
            }
        }

        if self.state.scaled_styled_text_buffer.is_empty() {
            return Ok(());
        }

        // Normalize z_index values to [0, 1] range for NDC depth
        // Use global max_z if available (for consistent quad/text interleaving)
        let max_z = self.state.current_max_z.unwrap_or_else(|| {
            self.state.scaled_styled_text_buffer.iter()
                .map(|i| i.z_index[0])
                .fold(1.0_f32, |a, b| a.max(b))
        });

        if max_z > 0.0 {
            let scale = 0.999 / max_z;
            for inst in &mut self.state.scaled_styled_text_buffer {
                inst.z_index[0] *= scale;
            }
        }

        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let styled_pipeline = resources.styled_text_pipeline.as_ref()
            .ok_or(CompositorError::RenderFailed("StyledTextPipeline not initialized".to_string()))?;
        let glyph_atlas = resources.glyph_atlas.as_ref().ok_or(CompositorError::TextNotEnabled)?;
        let styled_instance_buffer = resources.styled_text_instance_buffer.as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        let text_uniforms = TextUniforms {
            viewport_size: [width as f32, height as f32],
            _padding: [0.0, 0.0],
        };
        styled_pipeline.update_uniforms(queue, &text_uniforms);

        let buffer_capacity = self.state.buffer_capacity;
        let total_instances = self.state.scaled_styled_text_buffer.len().min(buffer_capacity);

        if self.state.scaled_styled_text_buffer.len() > buffer_capacity {
            log::warn!(
                "[lumina::compositor] Styled text instance buffer overflow: {} instances but only {} capacity.",
                self.state.scaled_styled_text_buffer.len(),
                buffer_capacity
            );
        }

        // Write ALL instances to GPU buffer
        queue.write_buffer(
            styled_instance_buffer,
            0,
            bytemuck::cast_slice(&self.state.scaled_styled_text_buffer[..total_instances]),
        );

        let atlas_bind_group_key = styled_pipeline.ensure_atlas_bind_group_cached(
            device,
            glyph_atlas.texture_view(),
        );
        let atlas_bind_group = styled_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key);

        // Single render pass for all styled text
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Styled Text Pass"),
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

        render_pass.set_pipeline(styled_pipeline.pipeline());
        render_pass.set_bind_group(0, styled_pipeline.uniform_bind_group(), &[]);
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, styled_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, styled_instance_buffer.slice(..));

        // Draw each group with its scissor rect
        for (clip_bounds, start, count) in groups {
            // Clamp to buffer capacity
            let clamped_start = start.min(total_instances as u32);
            let clamped_count = count.min(total_instances as u32 - clamped_start);
            if clamped_count == 0 {
                continue;
            }

            // Set scissor rect for this group
            if let Some([x, y, w, h]) = clip_bounds {
                // Convert logical to physical pixels and clamp to viewport
                let phys_x = (x * scale).round() as u32;
                let phys_y = (y * scale).round() as u32;
                let phys_w = (w * scale).round() as u32;
                let phys_h = (h * scale).round() as u32;
                if let Some((cx, cy, cw, ch)) = super::clamp_scissor_rect(phys_x, phys_y, phys_w, phys_h, width, height) {
                    render_pass.set_scissor_rect(cx, cy, cw, ch);
                } else {
                    // Scissor rect fully outside viewport, skip this draw
                    continue;
                }
            } else {
                // Reset to full viewport for unclipped text
                render_pass.set_scissor_rect(0, 0, width, height);
            }

            // Draw this group's instances
            render_pass.draw(0..6, clamped_start..clamped_start + clamped_count);
        }

        Ok(())
    }

    /// No-op version of render_queued_text when text feature is disabled.
    #[cfg(not(feature = "text"))]
    #[allow(unused_variables)]
    pub(crate) fn render_queued_text(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
    ) -> Result<(), CompositorError> {
        Ok(())
    }

    /// Renders SDF (scalable) text using the SdfTextPipeline.
    ///
    /// SDF text is resolution-independent and can scale to any size without
    /// exhausting the glyph atlas. Each glyph is cached only once regardless
    /// of the render size.
    #[cfg(feature = "text-sdf")]
    fn render_sdf_text(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        text_items: &[crate::compositor::state::QueuedText],
        width: u32,
        height: u32,
        scale: f32,
    ) -> Result<(), CompositorError> {
        use crate::backend::buffers::SdfTextInstance;
        use crate::backend::pipelines::SdfTextUniforms;

        // Check if SDF text support is available
        let has_sdf_support = self.resources.as_ref()
            .is_some_and(|r| r.has_sdf_text_support());
        if !has_sdf_support {
            // Fall back to raster rendering if SDF not available
            return self.render_raster_text(device, queue, encoder, output, text_items, width, height, scale);
        }

        // Collect SDF instances
        let mut sdf_instances: Vec<SdfTextInstance> = Vec::new();

        for text in text_items {
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
            let text_renderer = resources.text_renderer.as_mut().ok_or(CompositorError::TextNotEnabled)?;
            let sdf_atlas = resources.sdf_atlas.as_mut().ok_or(CompositorError::TextNotEnabled)?;
            let sdf_generator = resources.sdf_generator.as_ref().ok_or(CompositorError::TextNotEnabled)?;

            // Create buffer with a base font size (layout size)
            // The actual render size is passed to prepare_buffer_sdf
            let base_size = 24.0; // Fixed layout size for metric calculation
            let buffer = if let Some(max_width) = text.max_width {
                // Scale max_width to match the layout size ratio
                let layout_max_width = max_width * (base_size / text.font_size);
                text_renderer.create_buffer_with_width(
                    &text.content,
                    base_size,
                    base_size * 1.25,
                    layout_max_width,
                )
            } else {
                text_renderer.create_buffer(
                    &text.content,
                    base_size,
                    base_size * 1.25,
                )
            };

            // Prepare SDF instances at the target font size
            let instances = text_renderer.prepare_buffer_sdf(
                &buffer,
                sdf_atlas,
                sdf_generator,
                queue,
                text.position,
                text.color.into(),
                text.font_size, // Target render size
            );

            // Apply z_index to each glyph instance (normalized later before GPU upload)
            let z = text.z_index;
            if (scale - 1.0).abs() >= 0.001 {
                sdf_instances.extend(instances.iter().map(|i| {
                    let mut scaled = i.scaled(scale);
                    scaled.z_index[0] = z;
                    scaled
                }));
            } else {
                sdf_instances.extend(instances.into_iter().map(|mut i| {
                    i.z_index[0] = z;
                    i
                }));
            }
        }

        // Early exit if no instances
        if sdf_instances.is_empty() {
            return Ok(());
        }

        // Normalize z_index values to [0, 1] range for NDC depth
        // Use global max_z if available (for consistent quad/text interleaving)
        let max_z = self.state.current_max_z.unwrap_or_else(|| {
            sdf_instances.iter()
                .map(|i| i.z_index[0])
                .fold(1.0_f32, |a, b| a.max(b))
        });

        if max_z > 0.0 {
            let scale = 0.999 / max_z;
            for inst in &mut sdf_instances {
                inst.z_index[0] *= scale;
            }
        }

        // Get resources for rendering
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let sdf_text_pipeline = resources.sdf_text_pipeline.as_ref().ok_or(CompositorError::TextPipelineNotInitialized)?;
        let sdf_atlas = resources.sdf_atlas.as_ref().ok_or(CompositorError::TextNotEnabled)?;
        // Use dedicated SDF instance buffer (SdfTextInstance is 160 bytes vs TextInstance's 80)
        let sdf_instance_buffer = resources.sdf_text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;

        // Update SDF text uniforms
        let sdf_uniforms = SdfTextUniforms::new(
            [width as f32, height as f32],
            [sdf_atlas.size() as f32, sdf_atlas.size() as f32],
            4.0, // SDF range - should match generator config
        );
        sdf_text_pipeline.update_uniforms(queue, &sdf_uniforms);

        // Check buffer capacity
        let buffer_capacity = self.state.buffer_capacity;
        let instance_count = sdf_instances.len().min(buffer_capacity);

        if sdf_instances.len() > buffer_capacity {
            log::warn!(
                "[lumina::compositor] SDF text instance buffer overflow: {} instances but only {} capacity.",
                sdf_instances.len(),
                buffer_capacity
            );
        }

        // Upload instances to dedicated SDF GPU buffer
        queue.write_buffer(
            sdf_instance_buffer,
            0,
            bytemuck::cast_slice(&sdf_instances[..instance_count]),
        );

        // Get or create atlas bind group
        let atlas_bind_group_key = sdf_text_pipeline.ensure_atlas_bind_group_cached(
            device,
            sdf_atlas.texture_view(),
        );
        let atlas_bind_group = sdf_text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key);

        // Render pass for SDF text
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina SDF Text Pass"),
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

        render_pass.set_pipeline(sdf_text_pipeline.pipeline());
        render_pass.set_bind_group(0, sdf_text_pipeline.uniform_bind_group(), &[]);
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, sdf_text_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, sdf_instance_buffer.slice(..));
        render_pass.draw(0..6, 0..instance_count as u32);

        Ok(())
    }

    /// Renders vibrant (backdrop-adaptive) text using the VibrantTextPipeline.
    ///
    /// Vibrant text automatically adapts its color based on the luminance of the
    /// backdrop behind it, similar to Apple's vibrancy effects. Each text item's
    /// VibrantTextConfig specifies primary/secondary colors and luminance thresholds.
    ///
    /// The scene texture is used as the backdrop for luminance sampling.
    #[cfg(feature = "text")]
    fn render_vibrant_text(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        text_items: &[crate::compositor::state::QueuedText],
        width: u32,
        height: u32,
        scale: f32,
    ) -> Result<(), CompositorError> {
        use crate::backend::buffers::TextInstance;

        if text_items.is_empty() {
            return Ok(());
        }

        // Check if vibrant text pipeline is available
        let has_vibrant_pipeline = self.resources.as_ref()
            .is_some_and(|r| r.vibrant_text_pipeline.is_some());
        if !has_vibrant_pipeline {
            log::warn!(
                "Vibrant text requested but VibrantText pipeline not enabled. \
                 Text will render without backdrop adaptation. \
                 Call renderer.enable_vibrant_text() or add Pipeline::VibrantText to your pipeline set."
            );
            return self.render_raster_text(device, queue, encoder, output, text_items, width, height, scale);
        }

        // Scene texture is already populated by render_simple when vibrant text is queued.
        // This avoids trying to blit from the swap chain which may not be readable.

        // Prepare glyph instances (requires mutable access)
        let mut instances: Vec<TextInstance> = Vec::new();

        for text in text_items {
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
            let text_renderer = resources.text_renderer.as_mut().ok_or(CompositorError::TextNotEnabled)?;
            let glyph_atlas = resources.glyph_atlas.as_mut().ok_or(CompositorError::TextNotEnabled)?;

            let buffer = if let Some(max_width) = text.max_width {
                text_renderer.create_buffer_with_width(
                    &text.content,
                    text.font_size,
                    text.line_height,
                    max_width,
                )
            } else {
                text_renderer.create_buffer(
                    &text.content,
                    text.font_size,
                    text.line_height,
                )
            };

            let text_instances = text_renderer.prepare_buffer(
                &buffer,
                glyph_atlas,
                queue,
                text.position,
                text.color.into(),
            );

            // Apply z_index and scaling to each glyph instance
            let z = text.z_index;
            if (scale - 1.0).abs() >= 0.001 {
                instances.extend(text_instances.iter().map(|i| {
                    let mut scaled = i.scaled(scale);
                    scaled.z_index[0] = z;
                    scaled
                }));
            } else {
                instances.extend(text_instances.into_iter().map(|mut i| {
                    i.z_index[0] = z;
                    i
                }));
            }
        }

        if instances.is_empty() {
            return Ok(());
        }

        // Normalize z_index values to [0, 1] range for NDC depth
        // Use global max_z if available (for consistent quad/text interleaving)
        let max_z = self.state.current_max_z.unwrap_or_else(|| {
            instances.iter()
                .map(|i| i.z_index[0])
                .fold(1.0_f32, |a, b| a.max(b))
        });

        if max_z > 0.0 {
            let scale_z = 0.999 / max_z;
            for inst in &mut instances {
                inst.z_index[0] *= scale_z;
            }
        }

        // Get the first vibrant config (all items should have one since we partitioned by vibrant)
        // For now, use the first item's config for all text in this batch
        // TODO: Group by config for mixed vibrant configurations
        let config = text_items[0].vibrant.as_ref()
            .expect("vibrant text must have vibrant config");

        // Check buffer capacity
        let buffer_capacity = self.state.buffer_capacity;
        let total_instances = instances.len().min(buffer_capacity);

        if instances.len() > buffer_capacity {
            log::warn!(
                "[lumina::compositor] Vibrant text instance buffer overflow: {} instances but only {} capacity.",
                instances.len(),
                buffer_capacity
            );
        }

        // Now get immutable resources for rendering
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let vibrant_pipeline = resources.vibrant_text_pipeline.as_ref()
            .ok_or(CompositorError::VibrantTextPipelineNotInitialized)?;
        let glyph_atlas = resources.glyph_atlas.as_ref().ok_or(CompositorError::TextNotEnabled)?;
        let vibrant_instance_buffer = resources.vibrant_text_instance_buffer.as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let scene_view = &resources.render_targets.scene.view;

        // Compute backdrop scale for texture bucketing
        // Scene texture is bucketed (rounded up to 64px), so we need to scale UVs
        let scene_width = resources.render_targets.scene.width as f32;
        let scene_height = resources.render_targets.scene.height as f32;
        let backdrop_scale = [
            width as f32 / scene_width,
            height as f32 / scene_height,
        ];

        // Update uniforms with this config
        let uniforms = VibrantTextUniforms {
            viewport_size: [width as f32, height as f32],
            backdrop_scale,
            primary_color: config.primary_color,
            secondary_color: config.secondary_color,
            vibrancy_params: [
                config.lum_min,
                config.lum_max,
                config.contrast_boost,
                0.0, // reserved
            ],
        };
        vibrant_pipeline.update_uniforms(queue, &uniforms);

        // Write instances to GPU buffer
        queue.write_buffer(
            vibrant_instance_buffer,
            0,
            bytemuck::cast_slice(&instances[..total_instances]),
        );

        // Create bind groups for atlas and backdrop
        let atlas_key = vibrant_pipeline.get_atlas_bind_group(device, glyph_atlas.texture_view());
        let atlas_bind_group = vibrant_pipeline.get_cached_atlas_bind_group(atlas_key)
            .ok_or(CompositorError::NotInitialized)?;

        let backdrop_key = vibrant_pipeline.get_backdrop_bind_group(device, scene_view);
        let backdrop_bind_group = vibrant_pipeline.get_cached_backdrop_bind_group(backdrop_key)
            .ok_or(CompositorError::NotInitialized)?;

        // Render pass
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Vibrant Text Pass"),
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

        render_pass.set_pipeline(vibrant_pipeline.pipeline());
        render_pass.set_bind_group(0, vibrant_pipeline.uniform_bind_group(), &[]);
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_bind_group(2, &*backdrop_bind_group, &[]);
        render_pass.set_vertex_buffer(0, vibrant_pipeline.vertex_buffer_slice());
        render_pass.set_vertex_buffer(1, vibrant_instance_buffer.slice(..));
        render_pass.draw(0..6, 0..total_instances as u32);

        Ok(())
    }
}
