//! Unified render implementation.
//!
//! This module contains the new unified render API that replaces the multiple
//! legacy render methods (`render`, `render_overlay`, `render_with_backdrop`,
//! `render_with_backdrop_regions`).

#[cfg(feature = "text")]
pub(crate) mod text_helpers;

pub(crate) mod backdrop_subpass;
mod composite;
mod plan;

#[cfg(feature = "text")]
pub(crate) mod text;

mod executor;
// Feedback trails render quads (and, with the text feature, text) into the
// ping-pong targets; the text passes are gated inside.
mod feedback;
mod params;
mod plans;
mod simple;

pub(crate) use executor::ExecutionContext;
#[cfg(feature = "text")]
pub(crate) use params::InstanceRange;
pub(crate) use params::{CompositeGeometry, FeedbackTarget, Viewport};

#[cfg(feature = "text")]
pub(crate) use plan::{BatchRef, TextBatchRange};
pub(crate) use plan::{ContentSelector, Effect, LoadOp, RenderPlan, RenderStep, RenderTarget};

use crate::api::Quad;
use crate::backend::buffers::{QuadInstance, RenderLayer};
use crate::backend::pipelines::SdfFrameUniforms;
use crate::compositor::Compositor;
use crate::compositor::error::CompositorError;
use crate::compositor::region_blur_pool::ExpandedRect;
use crate::compositor::request::{AutoBackdropRequest, InstanceRenderRequest, RenderRequest};
use crate::compositor::state::CachedPlanType;
#[cfg(not(feature = "text"))]
use crate::compositor::state::SortedRenderData;

impl Compositor {
    /// Builds the per-frame SDF uniforms, applying cursor smoothing when enabled.
    ///
    /// This is the single point where the raw late-latched cursor becomes the
    /// cursor shaders see. With smoothing enabled the spring steps at most once
    /// per frame timestamp, so every pass built from the same `time` sees one
    /// consistent smoothed position.
    pub(crate) fn frame_uniforms(
        &mut self,
        viewport_size: [f32; 2],
        time: f32,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> SdfFrameUniforms {
        let uniforms = match (self.state.cursor_smoothing.as_mut(), cursor) {
            (Some(smoother), Some(cursor)) => {
                let (raw_x, raw_y, pressure) = cursor.read_with_pressure();
                let (x, y) = smoother.sample(raw_x, raw_y, time);
                let mut uniforms = SdfFrameUniforms::new(viewport_size, time, None);
                uniforms.cursor_x = x;
                uniforms.cursor_y = y;
                uniforms.cursor_pressure = pressure;
                uniforms
            }
            _ => SdfFrameUniforms::new(viewport_size, time, cursor),
        };
        uniforms
            .with_debug_mode(self.state.debug_mode)
            .with_blend_space(self.blend_space())
            .with_scale(self.state.scale_factor)
    }

    /// Converts a slice of Quads to QuadInstances, auto-registering materials.
    ///
    /// This is the batch conversion that makes the ergonomic Quad API work.
    /// Each Quad's effects (shadow, border, gradient, skew, distortion) are converted
    /// to a material and registered with the compositor's material cache.
    pub(crate) fn convert_quads(&mut self, quads: &[Quad]) -> Vec<QuadInstance> {
        // One shared buffer for the whole group: each quad appends its main
        // instance (plus any per-edge borders) rather than allocating a Vec
        // per quad and flattening. `>= quads.len()` because borderless quads
        // contribute exactly one instance each.
        let mut out = Vec::with_capacity(quads.len());
        for q in quads {
            q.to_instances_into(self, &mut out);
        }
        out
    }

    /// Renders instances to `output`, applying the whole-frame output filter
    /// when one is active.
    ///
    /// This is the choke point for the non-clipped render family: both
    /// [`render_instances`](Self::render_instances) and
    /// [`render_with_auto_backdrop`](Self::render_with_auto_backdrop) funnel
    /// through here. When
    /// [`set_output_filter`](crate::Compositor::set_output_filter) is set, the
    /// scene is composited to an offscreen target and a single colour-matrix
    /// pass writes the graded result to `output`; with no filter it is a thin
    /// pass-through. (The clipped path applies the filter in its own finalize;
    /// the low-level `render_to_view` does not yet.)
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
        textures: Option<&crate::backend::textures::TextureManager>,
        backdrop: Option<(
            &[crate::compositor::backdrop::BackdropRegion],
            &[QuadInstance],
        )>,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> Result<(), CompositorError> {
        let (width, height) = self.state.physical_size;
        let filter_target: Option<wgpu::TextureView> =
            if self.active_output_filter_matrix().is_some() {
                Some(self.ensure_output_filter_target(device, width, height)?)
            } else {
                None
            };
        let render_output = filter_target.as_ref().unwrap_or(output);
        let result = self.render_with_instances_inner(
            device,
            queue,
            encoder,
            render_output,
            instances,
            clear_color,
            time,
            damage,
            texture,
            textures,
            backdrop,
            cursor,
        );
        match result {
            Ok(()) => {
                if let Some(scene_view) = filter_target {
                    self.finalize_scene_to_target(
                        encoder,
                        device,
                        queue,
                        &scene_view,
                        output,
                        width,
                        height,
                    )
                } else {
                    Ok(())
                }
            }
            Err(e) => Err(e),
        }
    }

    /// Internal render method that works with pre-converted QuadInstances.
    ///
    /// This is used by both `render()` (after converting Quads) and
    /// `render_with_auto_backdrop()` (which already works with QuadInstances).
    #[allow(clippy::too_many_arguments)]
    fn render_with_instances_inner(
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
        textures: Option<&crate::backend::textures::TextureManager>,
        backdrop: Option<(
            &[crate::compositor::backdrop::BackdropRegion],
            &[QuadInstance],
        )>,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> Result<(), CompositorError> {
        use crate::compositor::request::{BackdropRequest, RenderRequest};

        // Sync materials and gradients to GPU
        if let Some(resources) = self.resources.as_mut() {
            let mat_sync = resources
                .materials
                .sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
            let grad_sync = resources
                .gradients
                .sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
            let poly_sync = resources
                .polygons
                .sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;

            // Only rebuild SDF bind group if any buffer was reallocated
            // Note: style sync is deferred until after quad upload populates the style buffer
            if mat_sync.needs_bind_group_rebuild()
                || grad_sync.needs_bind_group_rebuild()
                || poly_sync.needs_bind_group_rebuild()
            {
                resources.materials_gradients_bind_group = resources
                    .sdf_pipeline
                    .create_materials_gradients_bind_group(
                        device,
                        resources.materials.gpu_buffer(),
                        resources.gradients.gpu_buffer(),
                        resources.polygons.gpu_buffer(),
                        resources.styles.gpu_buffer(),
                        resources.materials.shadow_gpu_buffer(),
                    );
            }

            // Update material pipeline's polygon buffer when polygon data changes.
            // Must trigger on Updated (not just Reallocated) because the material
            // pipeline starts with a default empty buffer that must be replaced
            // with the real polygon buffer on the first sync.
            if !matches!(poly_sync, crate::backend::SyncResult::NoChanges)
                && let Some(ref mut material_pipeline) = resources.material_pipeline
            {
                material_pipeline.update_polygon_buffer(device, resources.polygons.gpu_buffer());
            }
        }

        // Create a dummy slice for the request (we'll use the pre-converted instances)
        let empty_quads: &[Quad] = &[];
        let empty_foreground: &[Quad] = &[];

        if let Some((regions, foreground_instances)) = backdrop
            && !regions.is_empty()
        {
            let request = RenderRequest {
                encoder,
                output,
                quads: empty_quads,
                clear_color,
                time,
                damage,
                texture,
                textures,
                backdrop: Some(BackdropRequest {
                    regions,
                    foreground: empty_foreground,
                }),
                cursor,
            };
            return self.render_with_backdrop_internal(
                device,
                queue,
                request,
                instances,
                foreground_instances,
            );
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
            textures,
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

        // Begin the frame's style epoch if no prep pass (render_to_view)
        // already did, then mark the frame consumed so the next one starts
        // afresh. The two statements stay adjacent: the flag must reset even
        // if rendering below errors out.
        self.prepare_frame_styles();
        self.state.frame_resources_prepared = false;

        // Prepare the owned instance buffers for this frame (reset append
        // cursors + clear the debug overlapping-write log). See
        // CompositorResources::begin_frame.
        if let Some(resources) = self.resources.as_mut() {
            resources.begin_frame();
        }

        // Convert Quads to QuadInstances, auto-registering materials
        // This is the key ergonomic improvement - users never have to think about materials
        let instances = self.convert_quads(request.quads);
        let foreground_instances = request
            .backdrop
            .as_ref()
            .map(|b| self.convert_quads(b.foreground))
            .unwrap_or_default();

        // Sync materials and gradients to GPU if any were added/modified
        if let Some(resources) = self.resources.as_mut() {
            let mat_sync = resources
                .materials
                .sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
            let grad_sync = resources
                .gradients
                .sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
            let poly_sync = resources
                .polygons
                .sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;

            // Only rebuild bind group if any buffer was reallocated
            // Note: style sync is deferred until after quad upload populates the style buffer
            if mat_sync.needs_bind_group_rebuild()
                || grad_sync.needs_bind_group_rebuild()
                || poly_sync.needs_bind_group_rebuild()
            {
                resources.materials_gradients_bind_group = resources
                    .sdf_pipeline
                    .create_materials_gradients_bind_group(
                        device,
                        resources.materials.gpu_buffer(),
                        resources.gradients.gpu_buffer(),
                        resources.polygons.gpu_buffer(),
                        resources.styles.gpu_buffer(),
                        resources.materials.shadow_gpu_buffer(),
                    );
            }
        }

        // Fast path: no backdrop effects
        if request.is_simple() {
            return self.render_simple(device, queue, request, &instances);
        }

        // Backdrop path: multi-pass rendering with blur
        self.render_with_backdrop_internal(
            device,
            queue,
            request,
            &instances,
            &foreground_instances,
        )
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
        // Begin the frame's style epoch if no prep pass already did, then
        // mark the frame consumed (see the identical pattern in `render`).
        self.prepare_frame_styles();
        self.state.frame_resources_prepared = false;

        // Prepare the owned instance buffers for this frame (reset append
        // cursors + clear the debug overlapping-write log). See
        // CompositorResources::begin_frame.
        if let Some(resources) = self.resources.as_mut() {
            resources.begin_frame();
        }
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
            request.textures,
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

        // Start frame capture tracker
        self.frame_tracker = Some(crate::compositor::frame_capture::FrameCaptureTracker::new(
            self.frame_number + 1,
        ));

        // Advance LRU clock and perform deferred atlas/buffer growth before any text work
        #[cfg(feature = "text")]
        if let Some(ref mut resources) = self.resources {
            let mut atlas_grew = false;
            if let Some(ref mut atlas) = resources.glyph_atlas {
                atlas_grew |= atlas.begin_frame(self.frame_number, device, queue);
            }
            #[cfg(feature = "text-sdf")]
            if let Some(ref mut sdf_atlas) = resources.sdf_atlas {
                atlas_grew |= sdf_atlas.begin_frame(self.frame_number, device, queue);
            }
            if atlas_grew {
                Self::clear_text_bind_group_caches(resources);
            }
            Self::grow_text_buffers_if_needed(&mut self.state, resources, device);
        }
        self.frame_number += 1;

        // Begin the frame's style epoch if no prep pass already did, then
        // mark the frame consumed (see the identical pattern in `render`).
        self.prepare_frame_styles();
        self.state.frame_resources_prepared = false;

        // Prepare the owned instance buffers for this frame (reset append
        // cursors + clear the debug overlapping-write log). RTT passes wrote
        // `rtt_buffer` before this terminal call, so an intra-frame double-write
        // would already have tripped during the RTT loop; clearing here only
        // readies the log for the next frame. See CompositorResources::begin_frame.
        if let Some(resources) = self.resources.as_mut() {
            resources.begin_frame();
        }

        // NOTE: We do NOT clear materials here. MaterialCache has proper deduplication
        // via content hashing - identical materials return the same ID across frames.

        // Store RTT composites for injection into SortedRenderData in render_simple
        self.state.pending_rtt_composites.clear();
        if let Some(composites) = request.rtt_composites {
            self.state
                .pending_rtt_composites
                .extend_from_slice(composites);
        }

        // Store foreign composites for injection into SortedRenderData
        self.state.pending_foreign_composites.clear();
        if let Some(composites) = request.foreign_composites {
            self.state
                .pending_foreign_composites
                .extend_from_slice(composites);
        }

        // Convert Quads to QuadInstances, auto-registering materials
        #[cfg(feature = "profiler")]
        let convert_start = web_time::Instant::now();

        let instances = self.convert_quads(request.quads);

        #[cfg(feature = "profiler")]
        self.profiler
            .record_phase("convert_quads", convert_start.elapsed());

        // Get materials to scan for backdrop-enabled quads
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        // Partition quads into background and foreground based on backdrop material.
        //
        // Two passes: first find the minimum z-index of any backdrop blur quad,
        // then partition all quads relative to that z. Quads ABOVE the backdrop
        // (e.g. overlay content) must go to foreground so they render sharp on top
        // of the blur, not get blurred themselves.
        let mut background_quads: Vec<QuadInstance> = Vec::new();
        let mut foreground_quads: Vec<QuadInstance> = Vec::new();
        let mut backdrop_regions: Vec<BackdropRegion> = Vec::new();

        // Pass 1: find minimum z of any backdrop blur quad
        let mut min_backdrop_z = f32::MAX;
        for quad in &instances {
            let material_id = quad.material_id;
            let material = resources.materials.get(material_id);
            let has_material_backdrop = material
                .map(|m| m.backdrop_blur_enabled != 0)
                .unwrap_or(false);
            let has_flag_backdrop = quad.has_backdrop();

            if has_material_backdrop || has_flag_backdrop {
                min_backdrop_z = min_backdrop_z.min(quad.position[2]);
            }
        }

        // Pass 2: partition quads
        for quad in &instances {
            let material_id = quad.material_id;
            let material = resources.materials.get(material_id);

            let has_material_backdrop = material
                .map(|m| m.backdrop_blur_enabled != 0)
                .unwrap_or(false);
            let has_flag_backdrop = quad.has_backdrop();

            if has_material_backdrop || has_flag_backdrop {
                // This quad needs the composite pass — extract region and add to foreground.
                // Always prefer material-derived config so displacement/vibrancy fields
                // are captured even when backdrop_blur_enabled is 0.
                let config = if let Some(mat) = material {
                    crate::compositor::BackdropConfig::from_material(mat)
                } else {
                    self.state.backdrop_config
                };
                // Extract Z rotation from quaternion [x, y, z, w]
                let rotation = 2.0 * quad.rotation[2].atan2(quad.rotation[3]);
                let region = BackdropRegion::new_rounded_shape(
                    quad.position[0],
                    quad.position[1],
                    quad.size[0],
                    quad.size[1],
                    quad.radii,
                    config,
                    quad.shape_type(),
                )
                .with_polygon(quad.polygon_id, quad.vertex_count())
                .with_rotation(rotation);
                backdrop_regions.push(region);
                foreground_quads.push(quad.layer(RenderLayer::Foreground));
            } else if quad.position[2] > min_backdrop_z {
                // Above backdrop z - render sharp on top (overlay content)
                foreground_quads.push(quad.layer(RenderLayer::Foreground));
            } else {
                // Below backdrop z - gets blurred (background content)
                background_quads.push(*quad);
            }
        }

        // Partition queued text by z relative to backdrop threshold.
        // Text above the backdrop must render sharp on top (Foreground layer),
        // while text below gets blurred with the background.
        #[cfg(feature = "text")]
        if min_backdrop_z < f32::MAX {
            for text in &mut self.state.queued_text {
                if text.z_index > min_backdrop_z {
                    text.render_layer = crate::backend::buffers::RenderLayer::Foreground;
                }
            }
        }

        // Record quad and text counts into the frame tracker
        let total_quads = (background_quads.len() + foreground_quads.len()) as u32;
        if let Some(ref mut tracker) = self.frame_tracker {
            tracker.add_quads(total_quads);
            #[cfg(feature = "text")]
            tracker.add_text_regions(self.state.queued_text.len() as u32);
        }

        // If no backdrop regions were extracted, use fast path
        let result = if backdrop_regions.is_empty() {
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
                request.textures,
                None,
                request.cursor,
            )
        } else {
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
                request.textures,
                Some((&backdrop_regions, &foreground_quads)),
                request.cursor,
            )
        };

        // Finalize frame capture tracker
        self.finalize_frame_tracker();

        result
    }

    /// Fast-path rendering without backdrop effects.
    ///
    /// This is the internal implementation that works with pre-converted QuadInstances.
    /// Uses unified batching to interleave quads and text by z-index (painter's algorithm).
    // `scale` feeds the text passes, gated inside.
    #[cfg_attr(not(feature = "text"), allow(unused_variables))]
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

        // Prepare frame uniforms for SDF pipeline
        let frame_uniforms =
            self.frame_uniforms([width as f32, height as f32], request.time, request.cursor);
        let frame_uniforms_offset = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources
                .sdf_pipeline
                .write_frame_uniforms(queue, &frame_uniforms)
        };

        // =========================================================================
        // Unified rendering: interleave quads and text by z-index (painter's algorithm)
        // =========================================================================
        #[cfg(feature = "text")]
        {
            use crate::compositor::state::{RenderBatch, SortedRenderData};

            // Include ALL text (vibrant and non-vibrant) in z-sorted batches
            let all_text = std::mem::take(&mut self.state.queued_text);

            // Generate edit decoration quads (caret, selection) before sorting
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let edit_quads =
                text_helpers::generate_edit_decoration_quads(&mut self.state, resources, &all_text);
            let all_quads: Vec<_> = if edit_quads.is_empty() {
                instances.to_vec()
            } else {
                let mut q = instances.to_vec();
                q.extend(edit_quads);
                q
            };

            // Sort all items by z-index and group into batches
            // Vibrant text will be separated into VibrantText batches by from_items()
            let mut render_data = SortedRenderData::from_items(&all_quads, all_text);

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

            // Inject foreign texture composites at their z-positions
            let pending_foreign = std::mem::take(&mut self.state.pending_foreign_composites);
            for composite in pending_foreign {
                render_data.insert_foreign_texture_quad(
                    composite.view,
                    composite.dest_rect,
                    composite.opacity,
                    composite.z_index,
                );
            }

            // Store global z range for text rendering functions to use
            self.state.current_min_z = Some(render_data.min_z);
            self.state.current_max_z = Some(render_data.max_z);

            // Upload ALL sorted quads to GPU buffer ONCE
            if !render_data.sorted_quads.is_empty() {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                // `background_buffer` is bound via `.slice()` fresh each frame — no
                // bind group holds a long-lived reference — so the reallocation
                // signal is dropped here.
                self.state.scale_and_upload_to_buffer_with_z_range(
                    device,
                    queue,
                    &mut resources.background_buffer,
                    &mut resources.styles,
                    &render_data.sorted_quads,
                    Some(render_data.min_z),
                    Some(render_data.max_z),
                );
            }

            // Sync styles to GPU after quad upload populated them
            {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                let style_sync = resources
                    .styles
                    .sync(device, queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                if style_sync.needs_bind_group_rebuild() {
                    resources.materials_gradients_bind_group = resources
                        .sdf_pipeline
                        .create_materials_gradients_bind_group(
                            device,
                            resources.materials.gpu_buffer(),
                            resources.gradients.gpu_buffer(),
                            resources.polygons.gpu_buffer(),
                            resources.styles.gpu_buffer(),
                            resources.materials.shadow_gpu_buffer(),
                        );
                }
            }

            // =========================================================================
            // PRE-PASS: Accumulate ALL text glyph instances using shared helpers
            // =========================================================================
            self.state.scaled_text_buffer.clear();
            self.state.scaled_styled_text_buffer.clear();
            self.state.scaled_vibrant_text_buffer.clear();
            self.state.text_instance_cache.advance_frame();
            self.state.text_upload_needed = false;

            let mut text_batch_ranges: Vec<(usize, u32, u32, u32, u32)> = Vec::new();
            let mut vibrant_batch_ranges: Vec<(
                usize,
                u32,
                u32,
                crate::compositor::state::VibrantTextConfig,
            )> = Vec::new();

            for (batch_idx, batch) in render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Text(texts) => {
                        let plain_start = self.state.scaled_text_buffer.len() as u32;
                        let styled_start = self.state.scaled_styled_text_buffer.len() as u32;
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        for text in texts {
                            text_helpers::accumulate_text_instances(
                                &mut self.state,
                                resources,
                                queue,
                                text,
                                scale,
                            )?;
                        }
                        let plain_count = self.state.scaled_text_buffer.len() as u32 - plain_start;
                        let styled_count =
                            self.state.scaled_styled_text_buffer.len() as u32 - styled_start;
                        if plain_count > 0 || styled_count > 0 {
                            text_batch_ranges.push((
                                batch_idx,
                                plain_start,
                                plain_count,
                                styled_start,
                                styled_count,
                            ));
                        }
                    }
                    RenderBatch::VibrantText(texts) => {
                        let start = self.state.scaled_vibrant_text_buffer.len() as u32;
                        let config = texts.first().and_then(|t| t.vibrant).unwrap_or_default();
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        for text in texts {
                            text_helpers::accumulate_vibrant_text_instances(
                                &mut self.state,
                                resources,
                                queue,
                                text,
                                scale,
                            )?;
                        }
                        let count = self.state.scaled_vibrant_text_buffer.len() as u32 - start;
                        if count > 0 {
                            vibrant_batch_ranges.push((batch_idx, start, count, config));
                        }
                    }
                    RenderBatch::Quads { .. }
                    | RenderBatch::TextureQuad { .. }
                    | RenderBatch::ForeignTextureQuad { .. } => {}
                }
            }

            // Normalize z_index values and upload text instances.
            // Skip upload entirely when all text instances are cache hits with zero delta
            // and buffer lengths are unchanged from the previous frame.
            let min_z = render_data.min_z;
            let max_z = render_data.max_z;
            let current_text_lens = (
                self.state.scaled_text_buffer.len(),
                self.state.scaled_styled_text_buffer.len(),
                self.state.scaled_vibrant_text_buffer.len(),
            );
            let text_upload_needed = self.state.text_upload_needed
                || current_text_lens != self.state.prev_text_buffer_lens;
            self.state.prev_text_buffer_lens = current_text_lens;

            if text_upload_needed {
                if !self.state.scaled_text_buffer.is_empty() {
                    for inst in &mut self.state.scaled_text_buffer {
                        inst.z_index[0] =
                            crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                    }

                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let text_instance_buffer = resources
                        .text_instance_buffer
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?;
                    let total_instances = self
                        .state
                        .clamp_text_instances(self.state.scaled_text_buffer.len(), "plain");

                    queue.write_buffer(
                        text_instance_buffer,
                        0,
                        bytemuck::cast_slice(&self.state.scaled_text_buffer[..total_instances]),
                    );
                }

                if !self.state.scaled_styled_text_buffer.is_empty() {
                    for inst in &mut self.state.scaled_styled_text_buffer {
                        inst.z_index[0] =
                            crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                    }

                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let styled_text_instance_buffer = resources
                        .styled_text_instance_buffer
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?;
                    let total_instances = self
                        .state
                        .clamp_text_instances(self.state.scaled_styled_text_buffer.len(), "styled");

                    queue.write_buffer(
                        styled_text_instance_buffer,
                        0,
                        bytemuck::cast_slice(
                            &self.state.scaled_styled_text_buffer[..total_instances],
                        ),
                    );
                }

                if !self.state.scaled_vibrant_text_buffer.is_empty() {
                    for inst in &mut self.state.scaled_vibrant_text_buffer {
                        inst.z_index[0] =
                            crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                    }

                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let vibrant_instance_buffer = resources
                        .vibrant_text_instance_buffer
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?;
                    let total_instances = self.state.clamp_text_instances(
                        self.state.scaled_vibrant_text_buffer.len(),
                        "vibrant",
                    );

                    queue.write_buffer(
                        vibrant_instance_buffer,
                        0,
                        bytemuck::cast_slice(
                            &self.state.scaled_vibrant_text_buffer[..total_instances],
                        ),
                    );
                }
            }

            // =========================================================================
            // EXECUTE PLAN: Use unified executor for rendering
            // =========================================================================

            // Convert batch ranges to executor format
            {
                let cache_stats = self.state.text_instance_cache.frame_stats();
                tracing::debug!(
                    hits = cache_stats.hits,
                    misses = cache_stats.misses,
                    stale = cache_stats.stale_misses,
                    new = cache_stats.misses - cache_stats.stale_misses,
                    entries = cache_stats.entries,
                    upload_skipped = !text_upload_needed,
                    "text cache"
                );
            }

            let text_ranges =
                text_helpers::convert_batch_ranges(&text_batch_ranges, &vibrant_batch_ranges);

            // Build occlusion tracker from sorted quads
            let occlusion = if self.occlusion_culling_enabled() {
                let (w, h) = self.logical_size();
                let mut tracker = crate::compositor::occlusion::OcclusionTracker::new(w, h);
                tracker.populate_from_instances(&render_data.sorted_quads);
                Some(std::cell::RefCell::new(tracker))
            } else {
                None
            };

            // Build execution context
            let ctx = ExecutionContext {
                sorted_data: &render_data,
                text_ranges,
                frame_uniforms_offset,
                clear_color: request.clear_color,
                texture: request.texture,
                textures: request.textures,
                damage: request.damage.copied(),
                blit_source_rects: Vec::new(), // No backdrop regions in simple path
                composite_physical_rects: Vec::new(),
                composite_scissor_rects: Vec::new(),
                composite_source_rects: Vec::new(),
                composite_corner_radii: Vec::new(),
                occlusion,
            };

            // Build and execute the render plan (with caching)
            let plan = if let Some(cached) = self.state.get_cached_plan(CachedPlanType::Simple) {
                cached.clone()
            } else {
                let new_plan = self.plan_simple(request.clear_color, &render_data);
                self.state
                    .cache_plan(new_plan.clone(), CachedPlanType::Simple);
                new_plan
            };
            self.execute_plan(device, queue, request.encoder, request.output, &plan, &ctx)?;
        }

        // Non-text: the same sorted-batch executor path, minus the glyph
        // passes — RTT and foreign composites z-interleave with quads
        // identically in both configurations.
        #[cfg(not(feature = "text"))]
        {
            let mut render_data = SortedRenderData::from_quads(instances);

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

            // Inject foreign texture composites at their z-positions
            let pending_foreign = std::mem::take(&mut self.state.pending_foreign_composites);
            for composite in pending_foreign {
                render_data.insert_foreign_texture_quad(
                    composite.view,
                    composite.dest_rect,
                    composite.opacity,
                    composite.z_index,
                );
            }

            // Upload ALL sorted quads to GPU buffer ONCE
            if !render_data.sorted_quads.is_empty() {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                // `background_buffer` is bound via `.slice()` fresh each frame — no
                // stashed reference — so the reallocation signal is dropped here.
                self.state.scale_and_upload_to_buffer_with_z_range(
                    device,
                    queue,
                    &mut resources.background_buffer,
                    &mut resources.styles,
                    &render_data.sorted_quads,
                    Some(render_data.min_z),
                    Some(render_data.max_z),
                );
            }

            // Sync styles to GPU after quad upload populated them
            {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                let style_sync = resources
                    .styles
                    .sync(device, queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                if style_sync.needs_bind_group_rebuild() {
                    resources.materials_gradients_bind_group = resources
                        .sdf_pipeline
                        .create_materials_gradients_bind_group(
                            device,
                            resources.materials.gpu_buffer(),
                            resources.gradients.gpu_buffer(),
                            resources.polygons.gpu_buffer(),
                            resources.styles.gpu_buffer(),
                            resources.materials.shadow_gpu_buffer(),
                        );
                }
            }

            // Build occlusion tracker from sorted quads
            let occlusion = if self.occlusion_culling_enabled() {
                let (w, h) = self.logical_size();
                let mut tracker = crate::compositor::occlusion::OcclusionTracker::new(w, h);
                tracker.populate_from_instances(&render_data.sorted_quads);
                Some(std::cell::RefCell::new(tracker))
            } else {
                None
            };

            // Build execution context
            let ctx = ExecutionContext {
                sorted_data: &render_data,
                frame_uniforms_offset,
                clear_color: request.clear_color,
                texture: request.texture,
                textures: request.textures,
                damage: request.damage.copied(),
                blit_source_rects: Vec::new(), // No backdrop regions in simple path
                composite_physical_rects: Vec::new(),
                composite_scissor_rects: Vec::new(),
                composite_source_rects: Vec::new(),
                composite_corner_radii: Vec::new(),
                occlusion,
            };

            // Build and execute the render plan (with caching)
            let plan = if let Some(cached) = self.state.get_cached_plan(CachedPlanType::Simple) {
                cached.clone()
            } else {
                let new_plan = self.plan_simple(request.clear_color, &render_data);
                self.state
                    .cache_plan(new_plan.clone(), CachedPlanType::Simple);
                new_plan
            };
            self.execute_plan(device, queue, request.encoder, request.output, &plan, &ctx)?;
        }

        Ok(())
    }

    /// Renders a frame with feedback effects.
    ///
    /// This method handles the feedback rendering pipeline using the unified executor:
    /// 1. Transform the previous frame's feedback buffer (zoom, rotate, warp, fade)
    /// 2. Render current frame content on top of the transformed feedback
    /// 3. Blit the result to the output
    /// 4. Swap feedback buffers for next frame
    ///
    /// Uses unified batching to interleave quads and text by z-index (painter's algorithm).
    // `scale` feeds the text passes, gated inside.
    #[cfg_attr(not(feature = "text"), allow(unused_variables))]
    fn render_with_feedback(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: RenderRequest,
        instances: &[QuadInstance],
    ) -> Result<(), CompositorError> {
        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;

        tracing::debug!(
            width,
            height,
            instances = instances.len(),
            needs_clear = self.state.feedback_needs_clear,
            format = ?self.state.surface_format,
            "Feedback render pass"
        );

        // Validate feedback is enabled
        let _ = self
            .state
            .feedback_config
            .ok_or(CompositorError::RenderFailed(
                "Feedback not enabled".to_string(),
            ))?;

        // Prepare frame uniforms for SDF pipeline
        let frame_uniforms =
            self.frame_uniforms([width as f32, height as f32], request.time, request.cursor);
        let frame_uniforms_offset = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources
                .sdf_pipeline
                .write_frame_uniforms(queue, &frame_uniforms)
        };

        // =========================================================================
        // UNIFIED EXECUTOR-BASED FEEDBACK RENDERING
        // =========================================================================
        #[cfg(feature = "text")]
        let (render_data, text_ranges) = {
            use crate::compositor::state::{RenderBatch, SortedRenderData};

            // Include ALL text (vibrant and non-vibrant) in z-sorted batches
            let all_text = std::mem::take(&mut self.state.queued_text);

            // Generate edit decoration quads (caret, selection) before sorting
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let edit_quads =
                text_helpers::generate_edit_decoration_quads(&mut self.state, resources, &all_text);
            let all_quads: Vec<_> = if edit_quads.is_empty() {
                instances.to_vec()
            } else {
                let mut q = instances.to_vec();
                q.extend(edit_quads);
                q
            };

            // Sort all items by z-index and group into batches
            let mut render_data = SortedRenderData::from_items(&all_quads, all_text);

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

            // Inject foreign texture composites at their z-positions
            let pending_foreign = std::mem::take(&mut self.state.pending_foreign_composites);
            for composite in pending_foreign {
                render_data.insert_foreign_texture_quad(
                    composite.view,
                    composite.dest_rect,
                    composite.opacity,
                    composite.z_index,
                );
            }

            // Store global z range for text rendering functions to use
            self.state.current_min_z = Some(render_data.min_z);
            self.state.current_max_z = Some(render_data.max_z);

            // Upload ALL sorted quads to GPU buffer ONCE
            if !render_data.sorted_quads.is_empty() {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                // `background_buffer` is bound via `.slice()` fresh each frame — no
                // stashed reference — so the reallocation signal is dropped here.
                self.state.scale_and_upload_to_buffer_with_z_range(
                    device,
                    queue,
                    &mut resources.background_buffer,
                    &mut resources.styles,
                    &render_data.sorted_quads,
                    Some(render_data.min_z),
                    Some(render_data.max_z),
                );
            }

            // Sync styles to GPU after quad upload populated them
            {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                let style_sync = resources
                    .styles
                    .sync(device, queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                if style_sync.needs_bind_group_rebuild() {
                    resources.materials_gradients_bind_group = resources
                        .sdf_pipeline
                        .create_materials_gradients_bind_group(
                            device,
                            resources.materials.gpu_buffer(),
                            resources.gradients.gpu_buffer(),
                            resources.polygons.gpu_buffer(),
                            resources.styles.gpu_buffer(),
                            resources.materials.shadow_gpu_buffer(),
                        );
                }
            }

            // PRE-PASS: Accumulate ALL text glyph instances using shared helpers
            self.state.scaled_text_buffer.clear();
            self.state.scaled_styled_text_buffer.clear();
            self.state.scaled_vibrant_text_buffer.clear();
            self.state.text_instance_cache.advance_frame();
            self.state.text_upload_needed = false;

            let mut text_batch_ranges: Vec<(usize, u32, u32, u32, u32)> = Vec::new();
            let mut vibrant_batch_ranges: Vec<(
                usize,
                u32,
                u32,
                crate::compositor::state::VibrantTextConfig,
            )> = Vec::new();

            for (batch_idx, batch) in render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Text(texts) => {
                        let plain_start = self.state.scaled_text_buffer.len() as u32;
                        let styled_start = self.state.scaled_styled_text_buffer.len() as u32;
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        for text in texts {
                            text_helpers::accumulate_text_instances(
                                &mut self.state,
                                resources,
                                queue,
                                text,
                                scale,
                            )?;
                        }
                        let plain_count = self.state.scaled_text_buffer.len() as u32 - plain_start;
                        let styled_count =
                            self.state.scaled_styled_text_buffer.len() as u32 - styled_start;
                        if plain_count > 0 || styled_count > 0 {
                            text_batch_ranges.push((
                                batch_idx,
                                plain_start,
                                plain_count,
                                styled_start,
                                styled_count,
                            ));
                        }
                    }
                    RenderBatch::VibrantText(texts) => {
                        let start = self.state.scaled_vibrant_text_buffer.len() as u32;
                        let config = texts.first().and_then(|t| t.vibrant).unwrap_or_default();
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        for text in texts {
                            text_helpers::accumulate_vibrant_text_instances(
                                &mut self.state,
                                resources,
                                queue,
                                text,
                                scale,
                            )?;
                        }
                        let count = self.state.scaled_vibrant_text_buffer.len() as u32 - start;
                        if count > 0 {
                            vibrant_batch_ranges.push((batch_idx, start, count, config));
                        }
                    }
                    RenderBatch::Quads { .. }
                    | RenderBatch::TextureQuad { .. }
                    | RenderBatch::ForeignTextureQuad { .. } => {}
                }
            }

            // Normalize z_index values and upload text instances (skip if unchanged)
            let min_z = render_data.min_z;
            let max_z = render_data.max_z;
            let current_text_lens = (
                self.state.scaled_text_buffer.len(),
                self.state.scaled_styled_text_buffer.len(),
                self.state.scaled_vibrant_text_buffer.len(),
            );
            let text_upload_needed = self.state.text_upload_needed
                || current_text_lens != self.state.prev_text_buffer_lens;
            self.state.prev_text_buffer_lens = current_text_lens;

            if text_upload_needed {
                if !self.state.scaled_text_buffer.is_empty() {
                    for inst in &mut self.state.scaled_text_buffer {
                        inst.z_index[0] =
                            crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                    }
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let text_instance_buffer = resources
                        .text_instance_buffer
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?;
                    let total = self
                        .state
                        .clamp_text_instances(self.state.scaled_text_buffer.len(), "plain");
                    queue.write_buffer(
                        text_instance_buffer,
                        0,
                        bytemuck::cast_slice(&self.state.scaled_text_buffer[..total]),
                    );
                }

                if !self.state.scaled_styled_text_buffer.is_empty() {
                    for inst in &mut self.state.scaled_styled_text_buffer {
                        inst.z_index[0] =
                            crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                    }
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let styled_buffer = resources
                        .styled_text_instance_buffer
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?;
                    let total = self
                        .state
                        .clamp_text_instances(self.state.scaled_styled_text_buffer.len(), "styled");
                    queue.write_buffer(
                        styled_buffer,
                        0,
                        bytemuck::cast_slice(&self.state.scaled_styled_text_buffer[..total]),
                    );
                }

                if !self.state.scaled_vibrant_text_buffer.is_empty() {
                    for inst in &mut self.state.scaled_vibrant_text_buffer {
                        inst.z_index[0] =
                            crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                    }
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let vibrant_buffer = resources
                        .vibrant_text_instance_buffer
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?;
                    let total = self.state.clamp_text_instances(
                        self.state.scaled_vibrant_text_buffer.len(),
                        "vibrant",
                    );
                    queue.write_buffer(
                        vibrant_buffer,
                        0,
                        bytemuck::cast_slice(&self.state.scaled_vibrant_text_buffer[..total]),
                    );
                }
            }

            {
                let cache_stats = self.state.text_instance_cache.frame_stats();
                tracing::debug!(
                    hits = cache_stats.hits,
                    misses = cache_stats.misses,
                    stale = cache_stats.stale_misses,
                    new = cache_stats.misses - cache_stats.stale_misses,
                    entries = cache_stats.entries,
                    upload_skipped = !text_upload_needed,
                    "text cache"
                );
            }

            let text_ranges =
                text_helpers::convert_batch_ranges(&text_batch_ranges, &vibrant_batch_ranges);
            (render_data, text_ranges)
        };

        // Non-text feature path
        #[cfg(not(feature = "text"))]
        let render_data = {
            let mut render_data = SortedRenderData::from_quads(instances);

            // Inject pending RTT and foreign composites at their z-positions,
            // matching the text arm above.
            for composite in std::mem::take(&mut self.state.pending_rtt_composites) {
                render_data.insert_texture_quad(
                    composite.target_index,
                    composite.dest_rect,
                    composite.opacity,
                    composite.corner_radii,
                    composite.z_index,
                    composite.content_size,
                );
            }
            for composite in std::mem::take(&mut self.state.pending_foreign_composites) {
                render_data.insert_foreign_texture_quad(
                    composite.view,
                    composite.dest_rect,
                    composite.opacity,
                    composite.z_index,
                );
            }

            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            // `background_buffer` is bound via `.slice()` fresh each frame — no
            // stashed reference — so the reallocation signal is dropped here.
            self.state.scale_and_upload_to_buffer_with_z_range(
                device,
                queue,
                &mut resources.background_buffer,
                &mut resources.styles,
                &render_data.sorted_quads,
                Some(render_data.min_z),
                Some(render_data.max_z),
            );
            render_data
        };

        // Build and execute render plan (with caching)
        let plan = if let Some(cached) = self.state.get_cached_plan(CachedPlanType::Feedback) {
            cached.clone()
        } else if let Some(new_plan) = self.plan_feedback(request.clear_color, &render_data) {
            self.state
                .cache_plan(new_plan.clone(), CachedPlanType::Feedback);
            new_plan
        } else {
            return Ok(());
        };

        let ctx = ExecutionContext {
            sorted_data: &render_data,
            #[cfg(feature = "text")]
            text_ranges,
            frame_uniforms_offset,
            clear_color: request.clear_color,
            texture: request.texture,
            textures: request.textures,
            damage: request.damage.copied(),
            blit_source_rects: Vec::new(), // No backdrop regions in feedback path
            composite_physical_rects: Vec::new(),
            composite_scissor_rects: Vec::new(),
            composite_source_rects: Vec::new(),
            composite_corner_radii: Vec::new(),
            occlusion: None, // Feedback path does not use occlusion culling
        };

        self.execute_plan(device, queue, request.encoder, request.output, &plan, &ctx)?;

        // Update state for next frame
        self.state.feedback_needs_clear = false;
        self.state.feedback_buffer_index = 1 - self.state.feedback_buffer_index;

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

        let backdrop = request
            .backdrop
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        // Invalidate cached plan — backdrop regions carry per-material blur config
        // that changes when materials change (e.g., toggling glass_regular vs glass_clear).
        // The blur radius is baked into the plan steps, so we must rebuild each frame.
        self.state.invalidate_plan();

        // Accessibility: Check if any region has reduced_transparency enabled.
        // When enabled, we skip blur effects and use solid colors instead.
        // This respects platform preferences like macOS "Reduce transparency".
        let any_reduced_transparency = backdrop
            .regions
            .iter()
            .any(|r| r.config.reduced_transparency);

        if any_reduced_transparency {
            return self.render_with_solid_backdrop(
                device,
                queue,
                request,
                instances,
                foreground_instances,
            );
        }

        // Validate blur pipeline availability
        {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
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

        // Validate capacity
        {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let pool = resources
                .region_blur_pool
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            if !pool.has_capacity_for(backdrop.regions.len()) {
                return Err(CompositorError::TooManyBackdropRegions {
                    requested: backdrop.regions.len(),
                    capacity: pool.capacity(),
                });
            }
        }

        // =========================================================================
        // UNIFIED EXECUTOR-BASED BACKDROP RENDERING
        // =========================================================================
        // This implementation uses the unified render plan/executor architecture.
        // All quads are combined into a single SortedRenderData and filtered by
        // z-threshold using ContentSelector during plan execution.

        // Prepare frame uniforms for SDF pipeline
        let frame_uniforms =
            self.frame_uniforms([width as f32, height as f32], time, request.cursor);
        let frame_uniforms_offset = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources
                .sdf_pipeline
                .write_frame_uniforms(queue, &frame_uniforms)
        };

        // =========================================================================
        // Combine all quads into unified SortedRenderData
        // =========================================================================
        // NOTE: z-offset calculation is now handled automatically in
        // SortedRenderData::from_items() based on RenderLayer. Quads with
        // RenderLayer::Foreground (set by .needs_backdrop() or .layer()) are
        // automatically offset to ensure clean separation from Background.
        #[cfg(feature = "text")]
        let (render_data, text_ranges) = {
            use crate::compositor::state::{RenderBatch, SortedRenderData};

            // Combine all quads - layer-based z-adjustment happens in from_items()
            let mut all_quads = instances.to_vec();
            all_quads.extend_from_slice(foreground_instances);

            // Get all text
            let all_text = std::mem::take(&mut self.state.queued_text);

            // Generate edit decoration quads (caret, selection) before sorting
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let edit_quads =
                text_helpers::generate_edit_decoration_quads(&mut self.state, resources, &all_text);
            all_quads.extend(edit_quads);

            // Create unified sorted render data
            let render_data = SortedRenderData::from_items(&all_quads, all_text);

            // Clear text buffers and accumulate ALL text instances
            self.state.scaled_text_buffer.clear();
            self.state.scaled_styled_text_buffer.clear();
            self.state.scaled_vibrant_text_buffer.clear();
            self.state.text_instance_cache.advance_frame();
            self.state.text_upload_needed = false;

            let scale = self.state.scale_factor;
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;

            // Track text ranges per batch for executor
            let mut text_batch_ranges: Vec<(usize, u32, u32, u32, u32)> = Vec::new();
            let mut vibrant_batch_ranges: Vec<(
                usize,
                u32,
                u32,
                crate::compositor::state::VibrantTextConfig,
            )> = Vec::new();

            for (batch_idx, batch) in render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Text(texts) => {
                        let plain_start = self.state.scaled_text_buffer.len() as u32;
                        let styled_start = self.state.scaled_styled_text_buffer.len() as u32;
                        for text in texts {
                            text_helpers::accumulate_text_instances(
                                &mut self.state,
                                resources,
                                queue,
                                text,
                                scale,
                            )?;
                        }
                        let plain_count = self.state.scaled_text_buffer.len() as u32 - plain_start;
                        let styled_count =
                            self.state.scaled_styled_text_buffer.len() as u32 - styled_start;
                        text_batch_ranges.push((
                            batch_idx,
                            plain_start,
                            plain_count,
                            styled_start,
                            styled_count,
                        ));
                    }
                    RenderBatch::VibrantText(texts) => {
                        let start = self.state.scaled_vibrant_text_buffer.len() as u32;
                        let config = texts.first().and_then(|t| t.vibrant).unwrap_or_default();
                        for text in texts {
                            text_helpers::accumulate_vibrant_text_instances(
                                &mut self.state,
                                resources,
                                queue,
                                text,
                                scale,
                            )?;
                        }
                        let count = self.state.scaled_vibrant_text_buffer.len() as u32 - start;
                        if count > 0 {
                            vibrant_batch_ranges.push((batch_idx, start, count, config));
                        }
                    }
                    RenderBatch::Quads { .. }
                    | RenderBatch::TextureQuad { .. }
                    | RenderBatch::ForeignTextureQuad { .. } => {}
                }
            }

            // Normalize z_index values and upload text instances (skip if unchanged)
            let min_z = render_data.min_z;
            let max_z = render_data.max_z;
            let current_text_lens = (
                self.state.scaled_text_buffer.len(),
                self.state.scaled_styled_text_buffer.len(),
                self.state.scaled_vibrant_text_buffer.len(),
            );
            let text_upload_needed = self.state.text_upload_needed
                || current_text_lens != self.state.prev_text_buffer_lens;
            self.state.prev_text_buffer_lens = current_text_lens;

            if text_upload_needed {
                if !self.state.scaled_text_buffer.is_empty() {
                    for inst in &mut self.state.scaled_text_buffer {
                        inst.z_index[0] =
                            crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                    }
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let text_instance_buffer = resources
                        .text_instance_buffer
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?;
                    let total_instances = self
                        .state
                        .clamp_text_instances(self.state.scaled_text_buffer.len(), "plain");
                    queue.write_buffer(
                        text_instance_buffer,
                        0,
                        bytemuck::cast_slice(&self.state.scaled_text_buffer[..total_instances]),
                    );
                }

                if !self.state.scaled_styled_text_buffer.is_empty() {
                    for inst in &mut self.state.scaled_styled_text_buffer {
                        inst.z_index[0] =
                            crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                    }
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let styled_text_instance_buffer = resources
                        .styled_text_instance_buffer
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?;
                    let total_instances = self
                        .state
                        .clamp_text_instances(self.state.scaled_styled_text_buffer.len(), "styled");
                    queue.write_buffer(
                        styled_text_instance_buffer,
                        0,
                        bytemuck::cast_slice(
                            &self.state.scaled_styled_text_buffer[..total_instances],
                        ),
                    );
                }

                if !self.state.scaled_vibrant_text_buffer.is_empty() {
                    for inst in &mut self.state.scaled_vibrant_text_buffer {
                        inst.z_index[0] =
                            crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                    }
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let vibrant_buffer = resources
                        .vibrant_text_instance_buffer
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?;
                    let total_instances = self.state.clamp_text_instances(
                        self.state.scaled_vibrant_text_buffer.len(),
                        "vibrant",
                    );
                    queue.write_buffer(
                        vibrant_buffer,
                        0,
                        bytemuck::cast_slice(
                            &self.state.scaled_vibrant_text_buffer[..total_instances],
                        ),
                    );
                }
            }

            // Convert to executor text_ranges format
            {
                let cache_stats = self.state.text_instance_cache.frame_stats();
                tracing::debug!(
                    hits = cache_stats.hits,
                    misses = cache_stats.misses,
                    stale = cache_stats.stale_misses,
                    new = cache_stats.misses - cache_stats.stale_misses,
                    entries = cache_stats.entries,
                    upload_skipped = !text_upload_needed,
                    "text cache"
                );
            }

            let text_ranges =
                text_helpers::convert_batch_ranges(&text_batch_ranges, &vibrant_batch_ranges);

            (render_data, text_ranges)
        };

        #[cfg(not(feature = "text"))]
        let render_data = {
            let mut all_quads = instances.to_vec();
            all_quads.extend_from_slice(foreground_instances);
            SortedRenderData::from_quads(&all_quads)
        };

        // Upload unified quads to background_buffer (used by executor's render_content)
        {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            // `background_buffer` is bound via `.slice()` fresh each frame — no
            // stashed reference — so the reallocation signal is dropped here.
            self.state.scale_and_upload_to_buffer_with_z_range(
                device,
                queue,
                &mut resources.background_buffer,
                &mut resources.styles,
                &render_data.sorted_quads,
                Some(render_data.min_z),
                Some(render_data.max_z),
            );
        }

        // Sync styles to GPU after quad upload populated them
        {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let style_sync = resources
                .styles
                .sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
            if style_sync.needs_bind_group_rebuild() {
                resources.materials_gradients_bind_group = resources
                    .sdf_pipeline
                    .create_materials_gradients_bind_group(
                        device,
                        resources.materials.gpu_buffer(),
                        resources.gradients.gpu_buffer(),
                        resources.polygons.gpu_buffer(),
                        resources.styles.gpu_buffer(),
                        resources.materials.shadow_gpu_buffer(),
                    );
            }
        }

        // =========================================================================
        // Prepare material uniforms for all regions (must complete before execution)
        // =========================================================================
        let expanded_rects: Vec<_> = backdrop
            .regions
            .iter()
            .map(|region| {
                // Use the AABB of the rotated rect so the blit covers the full rotated shape
                let aabb = region.aabb();
                let aabb_rect = [aabb.0, aabb.1, aabb.2, aabb.3];
                ExpandedRect::new(
                    aabb_rect,
                    region.config.blur_radius,
                    (logical_width, logical_height),
                )
            })
            .collect();

        // Calculate position-dependent data for each region.
        // These are used both for uniforms AND for the ExecutionContext (to handle cached plans).
        let mut composite_physical_rects: Vec<[u32; 4]> =
            Vec::with_capacity(backdrop.regions.len());
        let mut composite_scissor_rects: Vec<[u32; 4]> = Vec::with_capacity(backdrop.regions.len());
        let mut composite_source_rects: Vec<[f32; 4]> = Vec::with_capacity(backdrop.regions.len());
        let mut composite_corner_radii: Vec<[f32; 4]> = Vec::with_capacity(backdrop.regions.len());

        {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            if let Some(ref material_pipeline) = resources.material_pipeline {
                use crate::backend::pipelines::MaterialUniforms;

                let uniforms: Vec<_> = backdrop
                    .regions
                    .iter()
                    .enumerate()
                    .map(|(i, region)| {
                        let config = &region.config;
                        let expanded = &expanded_rects[i];
                        // Use AABB for scissor/physical rect (must contain entire rotated shape)
                        let (rx, ry, rw, rh) = region.aabb();

                        let physical_rect_f = [rx * scale, ry * scale, rw * scale, rh * scale];
                        let physical_rect = [
                            physical_rect_f[0] as u32,
                            physical_rect_f[1] as u32,
                            physical_rect_f[2].ceil() as u32,
                            physical_rect_f[3].ceil() as u32,
                        ];

                        let scissor_rect = if config.displacement_strength > 0.001 {
                            let effective_strength = config
                                .displacement_strength
                                .max(config.displacement_edge_strength);
                            let max_uv_displacement =
                                effective_strength * config.displacement_ior.max(1.0);
                            let region_size = rw.max(rh);
                            let displacement_padding =
                                (region_size * max_uv_displacement).ceil() + 8.0;
                            let padding = displacement_padding * scale;
                            let sx = (physical_rect_f[0] - padding).max(0.0);
                            let sy = (physical_rect_f[1] - padding).max(0.0);
                            let sr = (physical_rect_f[0] + physical_rect_f[2] + padding)
                                .min(width as f32);
                            let sb = (physical_rect_f[1] + physical_rect_f[3] + padding)
                                .min(height as f32);
                            [
                                sx as u32,
                                sy as u32,
                                (sr - sx).ceil() as u32,
                                (sb - sy).ceil() as u32,
                            ]
                        } else {
                            physical_rect
                        };

                        let scissor_rect_f = [
                            scissor_rect[0] as f32,
                            scissor_rect[1] as f32,
                            scissor_rect[2] as f32,
                            scissor_rect[3] as f32,
                        ];
                        let adjusted_source_rect = expanded.adjusted_source_rect_for_scissor(
                            scissor_rect_f,
                            (width as f32, height as f32),
                        );
                        let physical_corner_radii = [
                            region.corner_radii[0] * scale,
                            region.corner_radii[1] * scale,
                            region.corner_radii[2] * scale,
                            region.corner_radii[3] * scale,
                        ];
                        let composite_uv = expanded.composite_uv_rect();

                        // Store position data for ExecutionContext
                        composite_physical_rects.push(physical_rect);
                        composite_scissor_rects.push(scissor_rect);
                        composite_source_rects.push(adjusted_source_rect);
                        composite_corner_radii.push(physical_corner_radii);

                        let mut uniform = MaterialUniforms::from_config(
                            config.tint.into(),
                            config.vibrancy,
                            config.brightness,
                            config.noise_intensity,
                            config.filter_space,
                            config.noise_stable,
                            config.blue_noise,
                            time,
                        );
                        uniform.source_rect = adjusted_source_rect;
                        // clip_rect uses the UN-ROTATED rect size for correct SDF half_size,
                        // centered at the region center (same for rotated and un-rotated).
                        let (urx, ury, urw, urh) = region.bounds();
                        let clip_rect_f = [urx * scale, ury * scale, urw * scale, urh * scale];
                        uniform.clip_rect = clip_rect_f;
                        uniform.corner_radii = physical_corner_radii;
                        uniform.corner_smoothing = [
                            config.corner_smoothing,
                            config.displacement_edge_strength,
                            0.0,
                            0.0,
                        ];
                        uniform.displacement = [
                            config.displacement_shape as f32,
                            config.displacement_strength,
                            config.displacement_ior,
                            time,
                        ];
                        uniform.composite_uv_scale = [
                            composite_uv[0],
                            composite_uv[1],
                            composite_uv[2],
                            composite_uv[3],
                        ];
                        uniform.shape_type = region.shape_type as f32;
                        uniform.polygon_id = region.polygon_id as f32;
                        uniform.rotation = region.rotation;
                        uniform.vertex_count = region.vertex_count as f32;
                        uniform.glass_fill_color = config.glass_fill_color.into();
                        uniform.glass_tint_color = config.glass_tint_color.into();
                        uniform
                    })
                    .collect();

                // Store the validated region indices for use by the executor
                match material_pipeline.prepare_region_uniforms(queue, &uniforms) {
                    Ok(indices) => {
                        self.state.region_indices = indices;
                    }
                    Err(e) => {
                        return Err(CompositorError::TooManyBackdropRegions {
                            requested: e.requested,
                            capacity: e.capacity,
                        });
                    }
                }
            }
        }

        // =========================================================================
        // Build and execute render plan (with caching)
        // =========================================================================
        // Note: The plan uses BelowContentBoundary/AtOrAboveContentBoundary selectors
        // which compute the z-threshold dynamically from sorted_data at selection time.
        // This means the cached plan works correctly even if content z-indices change.
        let plan = if let Some(cached) = self.state.get_cached_plan(CachedPlanType::Backdrop) {
            cached.clone()
        } else {
            let new_plan =
                self.plan_backdrop(request.clear_color, &render_data, backdrop.regions, time);
            self.state
                .cache_plan(new_plan.clone(), CachedPlanType::Backdrop);
            new_plan
        };

        // Calculate fresh blit source_rects for each region based on current positions.
        // The cached plan may have stale source_rect values if regions have moved.
        let blit_source_rects: Vec<[f32; 4]> = expanded_rects
            .iter()
            .map(|expanded| expanded.source_uv_rect((logical_width, logical_height)))
            .collect();

        // Build occlusion tracker for backdrop path — enables skipping blur passes
        // when foreground content fully covers a backdrop region.
        let occlusion = if self.occlusion_culling_enabled() {
            let (w, h) = self.logical_size();
            let mut tracker = crate::compositor::occlusion::OcclusionTracker::new(w, h);
            tracker.populate_from_instances(&render_data.sorted_quads);
            Some(std::cell::RefCell::new(tracker))
        } else {
            None
        };

        let ctx = ExecutionContext {
            sorted_data: &render_data,
            #[cfg(feature = "text")]
            text_ranges,
            frame_uniforms_offset,
            clear_color: request.clear_color,
            texture: request.texture,
            textures: request.textures,
            damage: request.damage.copied(),
            blit_source_rects,
            composite_physical_rects,
            composite_scissor_rects,
            composite_source_rects,
            composite_corner_radii,
            occlusion,
        };

        self.execute_plan(device, queue, request.encoder, request.output, &plan, &ctx)?;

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
    /// Uses unified executor with plan_solid_backdrop for consistent rendering.
    // `scale` feeds the text passes, gated inside.
    #[cfg_attr(not(feature = "text"), allow(unused_variables))]
    fn render_with_solid_backdrop(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: RenderRequest,
        instances: &[QuadInstance],
        foreground_instances: &[QuadInstance],
    ) -> Result<(), CompositorError> {
        let backdrop = request
            .backdrop
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;

        // Prepare frame uniforms for SDF pipeline
        let frame_uniforms =
            self.frame_uniforms([width as f32, height as f32], request.time, request.cursor);
        let frame_uniforms_offset = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources
                .sdf_pipeline
                .write_frame_uniforms(queue, &frame_uniforms)
        };

        // =========================================================================
        // UNIFIED EXECUTOR-BASED SOLID BACKDROP RENDERING
        // =========================================================================
        // NOTE: z-offset calculation is now handled automatically in
        // SortedRenderData::from_items() based on RenderLayer. Quads with
        // RenderLayer::Foreground (set by .needs_backdrop() or .layer()) are
        // automatically offset to ensure clean separation from Background.
        #[cfg(feature = "text")]
        let (render_data, text_ranges) = {
            use crate::compositor::state::{RenderBatch, SortedRenderData};

            // Combine all quads - layer-based z-adjustment happens in from_items()
            let mut all_quads = instances.to_vec();
            all_quads.extend_from_slice(foreground_instances);

            // Get all text
            let all_text = std::mem::take(&mut self.state.queued_text);

            // Generate edit decoration quads (caret, selection) before sorting
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let edit_quads =
                text_helpers::generate_edit_decoration_quads(&mut self.state, resources, &all_text);
            all_quads.extend(edit_quads);

            // Create unified sorted render data
            let render_data = SortedRenderData::from_items(&all_quads, all_text);

            // Store global z range
            self.state.current_min_z = Some(render_data.min_z);
            self.state.current_max_z = Some(render_data.max_z);

            // Upload ALL sorted quads to background buffer
            if !render_data.sorted_quads.is_empty() {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                // `background_buffer` is bound via `.slice()` fresh each frame — no
                // stashed reference — so the reallocation signal is dropped here.
                self.state.scale_and_upload_to_buffer_with_z_range(
                    device,
                    queue,
                    &mut resources.background_buffer,
                    &mut resources.styles,
                    &render_data.sorted_quads,
                    Some(render_data.min_z),
                    Some(render_data.max_z),
                );
            }

            // Generate and upload solid region quads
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

            {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                // `solid_region_buffer` is bound via `.slice()` fresh each frame.
                self.state.scale_and_upload_to_buffer(
                    device,
                    queue,
                    &mut resources.solid_region_buffer,
                    &mut resources.styles,
                    &solid_quads,
                );
            }

            // Sync styles to GPU after quad upload populated them
            {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                let style_sync = resources
                    .styles
                    .sync(device, queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                if style_sync.needs_bind_group_rebuild() {
                    resources.materials_gradients_bind_group = resources
                        .sdf_pipeline
                        .create_materials_gradients_bind_group(
                            device,
                            resources.materials.gpu_buffer(),
                            resources.gradients.gpu_buffer(),
                            resources.polygons.gpu_buffer(),
                            resources.styles.gpu_buffer(),
                            resources.materials.shadow_gpu_buffer(),
                        );
                }
            }

            // Accumulate text using shared helpers
            self.state.scaled_text_buffer.clear();
            self.state.scaled_styled_text_buffer.clear();
            self.state.scaled_vibrant_text_buffer.clear();
            self.state.text_instance_cache.advance_frame();
            self.state.text_upload_needed = false;

            let mut text_batch_ranges: Vec<(usize, u32, u32, u32, u32)> = Vec::new();
            let mut vibrant_batch_ranges: Vec<(
                usize,
                u32,
                u32,
                crate::compositor::state::VibrantTextConfig,
            )> = Vec::new();

            for (batch_idx, batch) in render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Text(texts) => {
                        let plain_start = self.state.scaled_text_buffer.len() as u32;
                        let styled_start = self.state.scaled_styled_text_buffer.len() as u32;
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        for text in texts {
                            text_helpers::accumulate_text_instances(
                                &mut self.state,
                                resources,
                                queue,
                                text,
                                scale,
                            )?;
                        }
                        let plain_count = self.state.scaled_text_buffer.len() as u32 - plain_start;
                        let styled_count =
                            self.state.scaled_styled_text_buffer.len() as u32 - styled_start;
                        if plain_count > 0 || styled_count > 0 {
                            text_batch_ranges.push((
                                batch_idx,
                                plain_start,
                                plain_count,
                                styled_start,
                                styled_count,
                            ));
                        }
                    }
                    RenderBatch::VibrantText(texts) => {
                        let start = self.state.scaled_vibrant_text_buffer.len() as u32;
                        let config = texts.first().and_then(|t| t.vibrant).unwrap_or_default();
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        for text in texts {
                            text_helpers::accumulate_vibrant_text_instances(
                                &mut self.state,
                                resources,
                                queue,
                                text,
                                scale,
                            )?;
                        }
                        let count = self.state.scaled_vibrant_text_buffer.len() as u32 - start;
                        if count > 0 {
                            vibrant_batch_ranges.push((batch_idx, start, count, config));
                        }
                    }
                    RenderBatch::Quads { .. }
                    | RenderBatch::TextureQuad { .. }
                    | RenderBatch::ForeignTextureQuad { .. } => {}
                }
            }

            // Normalize z_index values and upload text instances (skip if unchanged)
            let min_z = render_data.min_z;
            let max_z = render_data.max_z;
            let current_text_lens = (
                self.state.scaled_text_buffer.len(),
                self.state.scaled_styled_text_buffer.len(),
                self.state.scaled_vibrant_text_buffer.len(),
            );
            let text_upload_needed = self.state.text_upload_needed
                || current_text_lens != self.state.prev_text_buffer_lens;
            self.state.prev_text_buffer_lens = current_text_lens;

            if text_upload_needed {
                if !self.state.scaled_text_buffer.is_empty() {
                    for inst in &mut self.state.scaled_text_buffer {
                        inst.z_index[0] =
                            crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                    }
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let buffer = resources
                        .text_instance_buffer
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?;
                    let total = self
                        .state
                        .clamp_text_instances(self.state.scaled_text_buffer.len(), "plain");
                    queue.write_buffer(
                        buffer,
                        0,
                        bytemuck::cast_slice(&self.state.scaled_text_buffer[..total]),
                    );
                }

                if !self.state.scaled_styled_text_buffer.is_empty() {
                    for inst in &mut self.state.scaled_styled_text_buffer {
                        inst.z_index[0] =
                            crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                    }
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let buffer = resources
                        .styled_text_instance_buffer
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?;
                    let total = self
                        .state
                        .clamp_text_instances(self.state.scaled_styled_text_buffer.len(), "styled");
                    queue.write_buffer(
                        buffer,
                        0,
                        bytemuck::cast_slice(&self.state.scaled_styled_text_buffer[..total]),
                    );
                }

                if !self.state.scaled_vibrant_text_buffer.is_empty() {
                    for inst in &mut self.state.scaled_vibrant_text_buffer {
                        inst.z_index[0] =
                            crate::compositor::state::normalize_z(inst.z_index[0], min_z, max_z);
                    }
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let buffer = resources
                        .vibrant_text_instance_buffer
                        .as_ref()
                        .ok_or(CompositorError::TextNotEnabled)?;
                    let total = self.state.clamp_text_instances(
                        self.state.scaled_vibrant_text_buffer.len(),
                        "vibrant",
                    );
                    queue.write_buffer(
                        buffer,
                        0,
                        bytemuck::cast_slice(&self.state.scaled_vibrant_text_buffer[..total]),
                    );
                }
            }

            {
                let cache_stats = self.state.text_instance_cache.frame_stats();
                tracing::debug!(
                    hits = cache_stats.hits,
                    misses = cache_stats.misses,
                    stale = cache_stats.stale_misses,
                    new = cache_stats.misses - cache_stats.stale_misses,
                    entries = cache_stats.entries,
                    upload_skipped = !text_upload_needed,
                    "text cache"
                );
            }

            let text_ranges =
                text_helpers::convert_batch_ranges(&text_batch_ranges, &vibrant_batch_ranges);
            (render_data, text_ranges)
        };

        // Non-text feature path
        #[cfg(not(feature = "text"))]
        let render_data = {
            // Combine all quads
            let mut all_quads = instances.to_vec();
            all_quads.extend_from_slice(foreground_instances);

            let render_data = SortedRenderData::from_quads(&all_quads);
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            // `background_buffer` and `solid_region_buffer` are bound via `.slice()`
            // fresh each frame — no stashed reference — so the reallocation signal
            // is dropped here.
            self.state.scale_and_upload_to_buffer_with_z_range(
                device,
                queue,
                &mut resources.background_buffer,
                &mut resources.styles,
                &render_data.sorted_quads,
                Some(render_data.min_z),
                Some(render_data.max_z),
            );

            // Generate and upload solid region quads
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
            self.state.scale_and_upload_to_buffer(
                device,
                queue,
                &mut resources.solid_region_buffer,
                &mut resources.styles,
                &solid_quads,
            );

            render_data
        };

        // Count solid regions for the plan
        let solid_region_count = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources.solid_region_buffer.len() as u32
        };

        // Build and execute render plan (with caching)
        // Note: The plan uses dynamic content boundary selectors, so the cached plan
        // works correctly even if content z-indices change.
        let plan = if let Some(cached) = self.state.get_cached_plan(CachedPlanType::SolidBackdrop) {
            cached.clone()
        } else {
            let new_plan =
                self.plan_solid_backdrop(request.clear_color, &render_data, solid_region_count);
            self.state
                .cache_plan(new_plan.clone(), CachedPlanType::SolidBackdrop);
            new_plan
        };

        let ctx = ExecutionContext {
            sorted_data: &render_data,
            #[cfg(feature = "text")]
            text_ranges,
            frame_uniforms_offset,
            clear_color: request.clear_color,
            texture: request.texture,
            textures: request.textures,
            damage: request.damage.copied(),
            blit_source_rects: Vec::new(), // No blur operations in solid backdrop path
            composite_physical_rects: Vec::new(),
            composite_scissor_rects: Vec::new(),
            composite_source_rects: Vec::new(),
            composite_corner_radii: Vec::new(),
            occlusion: None, // Solid backdrop doesn't need occlusion culling
        };

        self.execute_plan(device, queue, request.encoder, request.output, &plan, &ctx)?;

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
    #[allow(dead_code)]
    pub(crate) fn render_queued_text(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
    ) -> Result<(), CompositorError> {
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        text::render_queued_text(&mut self.state, resources, device, queue, encoder, output)
    }
}
