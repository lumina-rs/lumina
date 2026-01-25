//! Unified render implementation.
//!
//! This module contains the new unified render API that replaces the multiple
//! legacy render methods (`render`, `render_overlay`, `render_with_backdrop`,
//! `render_with_backdrop_regions`).

#[cfg(feature = "text")]
mod text_helpers;

mod composite;
mod plan;

#[cfg(feature = "text")]
mod text;

mod simple;
mod feedback;

pub(crate) use plan::{ContentSelector, Effect, LoadOp, RenderPlan, RenderStep, RenderTarget};
#[cfg(feature = "text")]
pub(crate) use plan::{BatchRef, TextBatchRange};

use crate::api::Quad;
use crate::backend::buffers::QuadInstance;
use crate::backend::pipelines::{
    BlitCopyParams, BlitPositionedParams, BlurPassParams, FeedbackPassParams, KawasePipeline,
    SdfPushConstants,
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
    #[allow(clippy::too_many_arguments)]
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

        // Store RTT composites for injection into SortedRenderData in render_simple
        self.state.pending_rtt_composites.clear();
        if let Some(composites) = request.rtt_composites {
            self.state.pending_rtt_composites.extend_from_slice(composites);
        }

        // Convert Quads to QuadInstances, auto-registering materials
        let instances = self.convert_quads(request.quads);

        // Get materials to scan for backdrop-enabled quads
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;

        // Partition quads into background and foreground based on backdrop material
        let mut background_quads: Vec<QuadInstance> = Vec::new();
        let mut foreground_quads: Vec<QuadInstance> = Vec::new();
        let mut backdrop_regions: Vec<BackdropRegion> = Vec::new();

        for quad in &instances {
            // Check for backdrop in two ways:
            // 1. Material-based: material.backdrop_blur_enabled (from inline_material or Material API)
            // 2. Flag-based: quad.has_backdrop() (from style.backdrop = true)
            let material_id = quad.material_id;
            let material = resources.materials.get(material_id);

            let has_material_backdrop = material
                .map(|m| m.backdrop_blur_enabled != 0)
                .unwrap_or(false);
            let has_flag_backdrop = quad.has_backdrop();

            if has_material_backdrop || has_flag_backdrop {
                // This quad has backdrop blur - extract region and add to foreground
                // Use material config if available, otherwise fall back to global config
                let config = if has_material_backdrop {
                    crate::compositor::BackdropConfig::from_material(material.unwrap())
                } else {
                    // Use global backdrop config (set via set_backdrop_config)
                    self.state.backdrop_config
                };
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
            let mut render_data = SortedRenderData::from_items(instances, all_text);

            // Inject pending RTT composites as TextureQuad batches (from Frame API)
            let pending_composites = std::mem::take(&mut self.state.pending_rtt_composites);
            for composite in pending_composites {
                render_data.insert_texture_quad(
                    composite.target_index,
                    composite.dest_rect,
                    composite.opacity,
                    composite.corner_radii,
                    composite.z_index,
                    composite.content_size,
                );
            }

            // Store global z range for text rendering functions to use
            self.state.current_min_z = Some(render_data.min_z);
            self.state.current_max_z = Some(render_data.max_z);

            // Upload ALL sorted quads to GPU buffer ONCE
            if !render_data.sorted_quads.is_empty() {
                let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                self.state.scale_and_upload_to_buffer_with_z_range(
                    queue,
                    &mut resources.background_buffer,
                    &render_data.sorted_quads,
                    Some(render_data.min_z),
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
            // Use full z range to support negative z-indices
            let min_z = render_data.min_z;
            let max_z = render_data.max_z;

            if !self.state.scaled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_text_buffer {
                    inst.z_index[0] = crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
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
                    inst.z_index[0] = crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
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
                    inst.z_index[0] = crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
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
                        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                        simple::render_quad_batch(
                            resources,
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
                    RenderBatch::TextureQuad { target_index, dest_rect, opacity, corner_radii, content_size, .. } => {
                        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                        let target = resources.view_tree_targets.get(*target_index);
                        // Compute source UV rect based on content size vs actual texture size
                        // Both are in logical pixels (RTT textures are rendered at 1x)
                        let source_rect = [
                            0.0,
                            0.0,
                            content_size[0] / target.width as f32,
                            content_size[1] / target.height as f32,
                        ];
                        resources.blit_pipeline.encode_positioned(
                            request.encoder,
                            device,
                            &BlitPositionedParams {
                                source: &target.view,
                                target: request.output,
                                source_rect,
                                dest_rect: [
                                    dest_rect[0] * scale,
                                    dest_rect[1] * scale,
                                    dest_rect[2] * scale,
                                    dest_rect[3] * scale,
                                ],
                                viewport_size: [width as f32, height as f32],
                                opacity: *opacity,
                                corner_radii: [
                                    corner_radii[0] * scale,
                                    corner_radii[1] * scale,
                                    corner_radii[2] * scale,
                                    corner_radii[3] * scale,
                                ],
                                clear: first_batch,
                            },
                        );
                        first_batch = false;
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
            let mut render_data = SortedRenderData::from_items(instances, all_text);

            // Inject pending RTT composites as TextureQuad batches (from Frame API)
            let pending_composites = std::mem::take(&mut self.state.pending_rtt_composites);
            for composite in pending_composites {
                render_data.insert_texture_quad(
                    composite.target_index,
                    composite.dest_rect,
                    composite.opacity,
                    composite.corner_radii,
                    composite.z_index,
                    composite.content_size,
                );
            }

            // Store global z range for text rendering functions to use
            self.state.current_min_z = Some(render_data.min_z);
            self.state.current_max_z = Some(render_data.max_z);

            // Upload ALL sorted quads to GPU buffer ONCE
            if !render_data.sorted_quads.is_empty() {
                let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                self.state.scale_and_upload_to_buffer_with_z_range(
                    queue,
                    &mut resources.background_buffer,
                    &render_data.sorted_quads,
                    Some(render_data.min_z),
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
            let min_z = render_data.min_z;
            let max_z = render_data.max_z;

            if !self.state.scaled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_text_buffer {
                    inst.z_index[0] = crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                }
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let text_instance_buffer = resources.text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let total = self.state.scaled_text_buffer.len().min(self.state.buffer_capacity);
                queue.write_buffer(text_instance_buffer, 0, bytemuck::cast_slice(&self.state.scaled_text_buffer[..total]));
            }

            if !self.state.scaled_styled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_styled_text_buffer {
                    inst.z_index[0] = crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                }
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let styled_buffer = resources.styled_text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let total = self.state.scaled_styled_text_buffer.len().min(self.state.buffer_capacity);
                queue.write_buffer(styled_buffer, 0, bytemuck::cast_slice(&self.state.scaled_styled_text_buffer[..total]));
            }

            if !self.state.scaled_vibrant_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_vibrant_text_buffer {
                    inst.z_index[0] = crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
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
            let stored_queue = self.state.stored_queue.clone().ok_or(CompositorError::NotInitialized)?;
            for (batch_idx, batch) in render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Quads { start, count } => {
                        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                        feedback::render_quad_batch_to_feedback_target(
                            resources,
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
                                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                                if plain_count > 0 {
                                    feedback::render_text_instance_range_to_feedback_target(resources, &stored_queue, device, request.encoder, current_buffer, plain_start, plain_count, width, height)?;
                                }
                                if styled_count > 0 {
                                    feedback::render_styled_text_instance_range_to_feedback_target(resources, &stored_queue, device, request.encoder, current_buffer, styled_start, styled_count, width, height)?;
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
                                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                                feedback::render_vibrant_text_instance_range_to_feedback_target(
                                    resources,
                                    &stored_queue,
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
                    RenderBatch::TextureQuad { .. } => {
                        // TextureQuad in feedback path not yet implemented
                        log::debug!("TextureQuad batch skipped in feedback render path");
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

            // Get mutable resources reference for text accumulation
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;

            // Accumulate background text, track ranges per batch (including vibrant)
            let mut bg_text_ranges: Vec<(u32, u32, u32, u32)> = Vec::new(); // (plain_start, plain_count, styled_start, styled_count)
            let mut bg_vibrant_ranges: Vec<(u32, u32, crate::compositor::state::VibrantTextConfig)> = Vec::new();
            for batch in &bg_render_data.batches {
                match batch {
                    RenderBatch::Text(texts) => {
                        let plain_start = self.state.scaled_text_buffer.len() as u32;
                        let styled_start = self.state.scaled_styled_text_buffer.len() as u32;
                        for text in texts {
                            text_helpers::accumulate_text_instances(&mut self.state, resources, queue, text, scale)?;
                        }
                        let plain_count = self.state.scaled_text_buffer.len() as u32 - plain_start;
                        let styled_count = self.state.scaled_styled_text_buffer.len() as u32 - styled_start;
                        bg_text_ranges.push((plain_start, plain_count, styled_start, styled_count));
                    }
                    RenderBatch::VibrantText(texts) => {
                        let start = self.state.scaled_vibrant_text_buffer.len() as u32;
                        let config = texts.first().and_then(|t| t.vibrant).unwrap_or_default();
                        for text in texts {
                            text_helpers::accumulate_vibrant_text_instances(&mut self.state, resources, queue, text, scale)?;
                        }
                        let count = self.state.scaled_vibrant_text_buffer.len() as u32 - start;
                        if count > 0 {
                            bg_vibrant_ranges.push((start, count, config));
                        }
                    }
                    RenderBatch::Quads { .. } => {}
                    RenderBatch::TextureQuad { .. } => {} // No text accumulation needed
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
                            text_helpers::accumulate_text_instances(&mut self.state, resources, queue, text, scale)?;
                        }
                        let plain_count = self.state.scaled_text_buffer.len() as u32 - plain_start;
                        let styled_count = self.state.scaled_styled_text_buffer.len() as u32 - styled_start;
                        fg_text_ranges.push((plain_start, plain_count, styled_start, styled_count));
                    }
                    RenderBatch::VibrantText(texts) => {
                        let start = self.state.scaled_vibrant_text_buffer.len() as u32;
                        let config = texts.first().and_then(|t| t.vibrant).unwrap_or_default();
                        for text in texts {
                            text_helpers::accumulate_vibrant_text_instances(&mut self.state, resources, queue, text, scale)?;
                        }
                        let count = self.state.scaled_vibrant_text_buffer.len() as u32 - start;
                        if count > 0 {
                            fg_vibrant_ranges.push((start, count, config));
                        }
                    }
                    RenderBatch::Quads { .. } => {}
                    RenderBatch::TextureQuad { .. } => {} // No text accumulation needed
                }
            }

            // Normalize z_index values for both background and foreground
            // Use combined z range for consistent normalization across all text
            let min_z = bg_render_data.min_z.min(fg_render_data.min_z);
            let max_z = bg_render_data.max_z.max(fg_render_data.max_z);

            // Normalize and upload plain text instances
            if !self.state.scaled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_text_buffer {
                    inst.z_index[0] = crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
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
                    inst.z_index[0] = crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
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
                    inst.z_index[0] = crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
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

        // Upload background quads to dedicated buffer (must use sorted data to match batch indices)
        {
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
            self.state.scale_and_upload_to_buffer(queue, &mut resources.background_buffer, &bg_render_data.sorted_quads);
        }

        // Upload foreground quads to dedicated buffer (must use sorted data to match batch indices)
        {
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
            self.state.scale_and_upload_to_buffer(queue, &mut resources.foreground_buffer, &fg_render_data.sorted_quads);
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
                    RenderBatch::TextureQuad { .. } => {
                        // TextureQuad in backdrop bg pass not yet implemented
                        log::debug!("TextureQuad batch skipped in render_with_backdrop_internal bg pass");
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
                    RenderBatch::TextureQuad { .. } => {
                        // TextureQuad in backdrop scene pass not yet implemented
                        log::debug!("TextureQuad batch skipped in render_with_backdrop_internal scene pass");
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

            // Helper closure to apply Kawase blur (used as fallback for Gaussian/DualFilter)
            let apply_kawase = |encoder: &mut wgpu::CommandEncoder| -> bool {
                if let Some(ref kawase_pipeline) = resources.kawase_pipeline {
                    let iterations = KawasePipeline::radius_to_iterations(config.blur_radius);
                    kawase_pipeline.encode_blur_isolated(
                        encoder,
                        device,
                        blur_a,
                        blur_b,
                        blur_width,
                        blur_height,
                        iterations,
                        config.linear_space,
                    )
                } else {
                    log::warn!("No blur pipeline available - backdrop blur disabled");
                    true // No blur applied, result stays in A
                }
            };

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
                        // Fall back to Kawase when Gaussian pipeline not available
                        log::debug!("Gaussian blur pipeline not available, falling back to Kawase");
                        apply_kawase(request.encoder)
                    }
                }
                BlurAlgorithm::Kawase | BlurAlgorithm::DualFilter => {
                    // Use Kawase for both (DualFilter falls back to Kawase in per-region mode)
                    apply_kawase(request.encoder)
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
        let physical_size = self.state.physical_size;
        for (i, _region) in backdrop.regions.iter().enumerate() {
            // scissor_rect is expanded for displacement; physical_rect is the original for SDF masking
            let (config, _physical_rect, scissor_rect, adjusted_source_rect, physical_corner_radii, _composite_uv_scale) = region_data[i];

            // Check if this region uses adaptive vibrancy
            if let Some(ref adaptive_config) = config.adaptive {
                // Adaptive path: use temporal composite with history blending
                let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                composite::composite_region_adaptive(
                    resources,
                    physical_size,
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
                )?;
            } else {
                // Standard path: single-sample vibrancy
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                composite::composite_region_standard(
                    resources,
                    physical_size,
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
                    RenderBatch::TextureQuad { .. } => {
                        // TextureQuad in backdrop fg pass not yet implemented
                        log::debug!("TextureQuad batch skipped in render_with_backdrop_internal fg pass");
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

            // Sort foreground quads + text together
            let fg_render_data = SortedRenderData::from_items(foreground_instances, foreground_text);

            // Compute combined z range for consistent normalization
            self.state.current_min_z = Some(bg_render_data.min_z.min(fg_render_data.min_z));
            self.state.current_max_z = Some(bg_render_data.max_z.max(fg_render_data.max_z));
            let min_z = self.state.current_min_z.unwrap();
            let max_z = self.state.current_max_z.unwrap();

            // Upload background quads with consistent z normalization
            if !bg_render_data.sorted_quads.is_empty() {
                let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                self.state.scale_and_upload_to_buffer_with_z_range(queue, &mut resources.background_buffer, &bg_render_data.sorted_quads, Some(min_z), Some(max_z));
            }

            // Upload foreground quads with consistent z normalization
            if !fg_render_data.sorted_quads.is_empty() {
                let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
                self.state.scale_and_upload_to_buffer_with_z_range(queue, &mut resources.foreground_buffer, &fg_render_data.sorted_quads, Some(min_z), Some(max_z));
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

            // Get mutable resources reference for text accumulation
            let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;

            // Accumulate background text (including vibrant)
            for (batch_idx, batch) in bg_render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Text(text_items) => {
                        let plain_start = self.state.scaled_text_buffer.len() as u32;
                        let styled_start = self.state.scaled_styled_text_buffer.len() as u32;

                        for text in text_items {
                            text_helpers::accumulate_text_instances(&mut self.state, resources, queue, text, scale)?;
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
                            text_helpers::accumulate_vibrant_text_instances(&mut self.state, resources, queue, text, scale)?;
                        }
                        let count = self.state.scaled_vibrant_text_buffer.len() as u32 - start;
                        if count > 0 {
                            bg_vibrant_ranges.push((batch_idx, start, count, config));
                        }
                    }
                    RenderBatch::Quads { .. } => {}
                    RenderBatch::TextureQuad { .. } => {}
                }
            }

            // Accumulate foreground text (including vibrant)
            for (batch_idx, batch) in fg_render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Text(text_items) => {
                        let plain_start = self.state.scaled_text_buffer.len() as u32;
                        let styled_start = self.state.scaled_styled_text_buffer.len() as u32;

                        for text in text_items {
                            text_helpers::accumulate_text_instances(&mut self.state, resources, queue, text, scale)?;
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
                            text_helpers::accumulate_vibrant_text_instances(&mut self.state, resources, queue, text, scale)?;
                        }
                        let count = self.state.scaled_vibrant_text_buffer.len() as u32 - start;
                        if count > 0 {
                            fg_vibrant_ranges.push((batch_idx, start, count, config));
                        }
                    }
                    RenderBatch::Quads { .. } => {}
                    RenderBatch::TextureQuad { .. } => {}
                }
            }

            // Normalize and upload all text instances ONCE
            let min_z = self.state.current_min_z.unwrap_or(0.0);
            let max_z = self.state.current_max_z.unwrap_or(1.0);

            if !self.state.scaled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_text_buffer {
                    inst.z_index[0] = crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                }
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let buffer = resources.text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let total = self.state.scaled_text_buffer.len().min(self.state.buffer_capacity);
                queue.write_buffer(buffer, 0, bytemuck::cast_slice(&self.state.scaled_text_buffer[..total]));
            }

            if !self.state.scaled_styled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_styled_text_buffer {
                    inst.z_index[0] = crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                }
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let buffer = resources.styled_text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;
                let total = self.state.scaled_styled_text_buffer.len().min(self.state.buffer_capacity);
                queue.write_buffer(buffer, 0, bytemuck::cast_slice(&self.state.scaled_styled_text_buffer[..total]));
            }

            if !self.state.scaled_vibrant_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_vibrant_text_buffer {
                    inst.z_index[0] = crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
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
                        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                        simple::render_quad_batch(
                            resources,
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
                    RenderBatch::TextureQuad { .. } => {
                        // TextureQuad in solid backdrop bg pass not yet implemented
                        log::debug!("TextureQuad batch skipped in render_with_solid_backdrop bg pass");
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
                    RenderBatch::TextureQuad { .. } => {
                        // TextureQuad in solid backdrop fg pass not yet implemented
                        log::debug!("TextureQuad batch skipped in render_with_solid_backdrop fg pass");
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
        let resources = self.resources.as_mut().ok_or(CompositorError::NotInitialized)?;
        text::render_queued_text(&mut self.state, resources, device, queue, encoder, output)
    }

}
