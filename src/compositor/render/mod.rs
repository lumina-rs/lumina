//! Unified render implementation.
//!
//! This module contains the new unified render API that replaces the multiple
//! legacy render methods (`render`, `render_overlay`, `render_with_backdrop`,
//! `render_with_backdrop_regions`).

#[cfg(feature = "text")]
pub(crate) mod glyph_draw;
#[cfg(feature = "text")]
pub(crate) mod text_helpers;

pub(crate) mod backdrop_subpass;
mod composite;
mod damage_eval;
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
pub(crate) use params::{CompositeGeometry, Viewport};

#[cfg(feature = "text")]
pub(crate) use plan::{BatchRef, TextBatchRange};
pub(crate) use plan::{ContentSelector, Effect, LoadOp, RenderPlan, RenderStep, RenderTarget};

use crate::api::Quad;
use crate::backend::buffers::{QuadInstance, RenderLayer};
use crate::backend::pipelines::SdfFrameUniforms;
use crate::compositor::Compositor;
use crate::compositor::backdrop::BackdropRegion;
use crate::compositor::error::CompositorError;
use crate::compositor::region_blur_pool::ExpandedRect;
use crate::compositor::request::{AutoBackdropRequest, InstanceRenderRequest, RenderRequest};

/// Frame uniforms, bind groups, sorted items, and prepared text shared by
/// all four flat-frame render paths (`render_simple`, `render_with_feedback`,
/// `render_with_backdrop_internal`, `render_with_solid_backdrop`).
struct PreparedFlatFrame {
    frame_uniforms: SdfFrameUniforms,
    frame_bind_group: wgpu::BindGroup,
    scene_frame_bind_group: Option<wgpu::BindGroup>,
    render_data: crate::compositor::state::SortedRenderData,
    #[cfg(feature = "text")]
    text_ranges: std::collections::HashMap<usize, TextBatchRange>,
}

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
        time: f64,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> SdfFrameUniforms {
        let uniforms = match (self.state.cursor_smoothing.as_mut(), cursor) {
            (Some(smoother), Some(cursor)) if cursor.is_active() => {
                let (raw_x, raw_y, pressure) = cursor.read_with_pressure();
                let (x, y) = smoother.sample(raw_x, raw_y, time);
                let mut uniforms = SdfFrameUniforms::new(viewport_size, time, None);
                uniforms.cursor_x = x;
                uniforms.cursor_y = y;
                uniforms.cursor_pressure = pressure;
                uniforms.flags |= SdfFrameUniforms::FLAG_CURSOR_ACTIVE;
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
        quads.iter().map(|q| q.to_instance(self)).collect()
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
        time: f64,
        damage: Option<&crate::engine::DamageRegion>,
        texture: Option<&wgpu::BindGroup>,
        textures: Option<&crate::backend::textures::TextureManager>,
        backdrop: Option<(
            &[crate::compositor::backdrop::BackdropRegion],
            &[QuadInstance],
        )>,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> Result<(), CompositorError> {
        let clear_color = self.resolved_clear_color(clear_color);
        let (width, height) = self.state.physical_size;
        self.frame_number += 1;

        // Full-redraw high-instance frames without an output filter, backdrop,
        // or feedback never reuse the persistent offscreen scene target, so
        // render straight into the caller's target and mark the offscreen scene
        // stale for any later small partial-damage frame.
        let has_shader_blend = instances.iter().any(|q| {
            crate::compositor::blend_draw::uses_shader_blend(
                q.get_blend_mode(),
                clear_color.a >= 1.0
                    && self.state.surface_alpha_mode == wgpu::CompositeAlphaMode::Opaque,
            )
        });
        let direct_to_output = self.active_output_filter_matrix().is_none()
            && self.state.surface_alpha_mode != wgpu::CompositeAlphaMode::PostMultiplied
            && backdrop.is_none()
            && self.state.feedback_config.is_none()
            && damage.is_none()
            && !has_shader_blend
            && instances.len() > damage_eval::AUTO_DAMAGE_MAX_QUADS;
        if direct_to_output {
            let result = self.render_with_instances_inner(
                device,
                queue,
                encoder,
                output,
                instances,
                clear_color,
                time,
                None,
                texture,
                textures,
                None,
                cursor,
            );
            self.finish_staging(encoder);
            self.state.scene_damage.invalidate_persistent_targets();
            return result;
        }

        let persistent_scene_view = self.ensure_persistent_scene_target(device, width, height)?;
        let inner = self.render_with_instances_inner(
            device,
            queue,
            encoder,
            &persistent_scene_view,
            instances,
            clear_color,
            time,
            damage,
            texture,
            textures,
            backdrop,
            cursor,
        );
        self.finish_staging(encoder);
        inner?;
        self.finalize_scene_to_target(
            encoder,
            device,
            queue,
            &persistent_scene_view,
            output,
            width,
            height,
        )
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
        time: f64,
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

        if let Some(resources) = self.resources.as_mut() {
            resources.sync_tables(device, queue, false)?;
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
        let recorded = self.record_request(device, queue, request);
        self.end_render_call();
        recorded
    }

    /// [`render`](Self::render), short of ending the render call.
    fn record_request(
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
        let backdrop = request
            .backdrop
            .as_ref()
            .map(|b| (b.regions, foreground_instances.as_slice()));

        self.render_with_instances(
            device,
            queue,
            request.encoder,
            request.output,
            &instances,
            request.clear_color,
            request.time,
            request.damage,
            request.texture,
            request.textures,
            backdrop,
            request.cursor,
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
        let recorded = self.record_instances(device, queue, request);
        self.end_render_call();
        recorded
    }

    /// [`render_instances`](Self::render_instances), short of ending the render call.
    fn record_instances(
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
        let recorded = self.record_with_auto_backdrop(device, queue, request);
        self.end_render_call();
        recorded
    }

    /// Sets per-quad submission order parallel to the flat-path quad slice
    /// passed into the next [`render_with_auto_backdrop`](Self::render_with_auto_backdrop)
    /// call. Consumed by `sort_frame_items` and cleared at `end_render_call`.
    pub(crate) fn set_flat_quad_orders(&mut self, orders: Vec<u32>) {
        self.state.flat_quad_orders = orders;
    }

    /// [`render_with_auto_backdrop`](Self::render_with_auto_backdrop), short of ending the render call.
    fn record_with_auto_backdrop(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: AutoBackdropRequest,
    ) -> Result<(), CompositorError> {
        use crate::compositor::backdrop::BackdropRegion;

        // Start frame capture tracker (`render_with_instances` increments `self.frame_number`).
        self.frame_tracker = Some(crate::compositor::frame_capture::FrameCaptureTracker::new(
            self.frame_number + 1,
        ));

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
            if quad.needs_composite_pass(resources.materials.get(quad.material_id)) {
                min_backdrop_z = min_backdrop_z.min(quad.position[2]);
            }
        }

        // Pass 2: partition quads (and any parallel flat-path submission orders)
        let quad_orders = std::mem::take(&mut self.state.flat_quad_orders);
        let has_orders = !quad_orders.is_empty();
        let mut background_orders: Vec<u32> = Vec::new();
        let mut foreground_orders: Vec<u32> = Vec::new();
        for (i, quad) in instances.iter().enumerate() {
            let material = resources.materials.get(quad.material_id);
            let order = quad_orders.get(i).copied().unwrap_or(0);

            if quad.needs_composite_pass(material) {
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
                let region = BackdropRegion::new_rounded(
                    quad.position[0],
                    quad.position[1],
                    quad.size[0],
                    quad.size[1],
                    quad.radii,
                    config,
                )
                .with_shape(crate::compositor::backdrop::ClipShape::from_quad(quad))
                .with_rotation(rotation)
                .with_opacity(quad.opacity);
                backdrop_regions.push(region);
                foreground_quads.push(*quad);
                if has_orders {
                    foreground_orders.push(order);
                }
            } else if quad.position[2] > min_backdrop_z {
                // Above backdrop z - render sharp on top (overlay content)
                foreground_quads.push(*quad);
                if has_orders {
                    foreground_orders.push(order);
                }
            } else {
                // Below backdrop z - gets blurred (background content)
                background_quads.push(*quad);
                if has_orders {
                    background_orders.push(order);
                }
            }
        }
        if has_orders {
            if !backdrop_regions.is_empty() {
                background_orders.extend(foreground_orders);
            }
            self.state.flat_quad_orders = background_orders;
        }

        // Partition queued text by z relative to backdrop threshold.
        // Background-layer text above the backdrop renders sharp on top
        // (Foreground layer), while text below gets blurred with the
        // background. Overlay-layer text stays on Overlay so it is never
        // demoted behind Overlay-layer quads (such as the profiler overlay).
        if min_backdrop_z < f32::MAX {
            self.state.text.promote_queued_above(min_backdrop_z);
        }

        // Record quad and text counts into the frame tracker
        let total_quads = (background_quads.len() + foreground_quads.len()) as u32;
        if let Some(ref mut tracker) = self.frame_tracker {
            tracker.add_quads(total_quads);
            tracker.add_text_regions(self.state.text.queued_len() as u32);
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

        self.finalize_frame_tracker();

        result
    }

    /// Prepares frame uniforms, SDF bind groups, sorted render data, quad
    /// uploads, style sync, and text batches shared by the four flat-frame
    /// render paths.
    #[allow(clippy::too_many_arguments)]
    fn prepare_flat_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        time: f64,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
        instances: &[QuadInstance],
        foreground_instances: &[QuadInstance],
        solid_quads: Option<&[QuadInstance]>,
        with_scene_frame: bool,
    ) -> Result<PreparedFlatFrame, CompositorError> {
        let (width, height) = self.state.physical_size;
        #[cfg(feature = "text")]
        let scale = self.state.scale_factor;

        let frame_uniforms = self.frame_uniforms([width as f32, height as f32], time, cursor);
        let (frame_bind_group, scene_frame_bind_group) = {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let scene_view = if with_scene_frame {
                let render_targets = resources.ensure_render_targets(device)?;
                Some(render_targets.scene.view.clone())
            } else {
                None
            };
            let frame_bg = resources.sdf_pipeline.create_frame_bind_group_staged(
                device,
                encoder,
                &mut resources.staging_uploader,
                &frame_uniforms,
                None,
            );
            let scene_bg = scene_view.as_ref().map(|view| {
                resources
                    .sdf_pipeline
                    .create_frame_bind_group(device, &frame_uniforms, Some(view))
            });
            (frame_bg, scene_bg)
        };

        let render_data = if foreground_instances.is_empty() {
            self.sort_frame_items(instances, with_scene_frame)?
        } else {
            let mut combined = Vec::with_capacity(instances.len() + foreground_instances.len());
            combined.extend_from_slice(instances);
            combined.extend_from_slice(foreground_instances);
            self.sort_frame_items(&combined, with_scene_frame)?
        };

        if !render_data.sorted_quads.is_empty() {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            self.state.compact_and_upload_to_buffer_with_z_range_staged(
                device,
                queue,
                encoder,
                &mut resources.staging_uploader,
                &mut resources.background_buffer,
                &mut resources.styles,
                &render_data.sorted_quads,
                Some(render_data.min_z),
                Some(render_data.max_z),
            );
        }

        if let Some(solid_quads) = solid_quads {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            self.state.compact_and_upload_to_buffer_with_z_range_staged(
                device,
                queue,
                encoder,
                &mut resources.staging_uploader,
                &mut resources.solid_region_buffer,
                &mut resources.styles,
                solid_quads,
                None,
                None,
            );
        }

        {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            resources.sync_styles_staged(device, queue, encoder)?;
        }

        #[cfg(feature = "text")]
        let text_ranges = text_helpers::prepare_batch_text(
            &mut self.state,
            self.resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?,
            device,
            queue,
            encoder,
            &render_data,
            scale,
        )?;

        Ok(PreparedFlatFrame {
            frame_uniforms,
            frame_bind_group,
            scene_frame_bind_group,
            render_data,
            #[cfg(feature = "text")]
            text_ranges,
        })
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
        let drawn = self.note_and_apply_simple_backdrops(instances);
        let instances = drawn.as_ref();
        if self.state.feedback_config.is_some() {
            return self.render_with_feedback(device, queue, request, instances);
        }

        let (width, height) = self.state.physical_size;
        let PreparedFlatFrame {
            frame_uniforms,
            frame_bind_group,
            render_data,
            #[cfg(feature = "text")]
            text_ranges,
            ..
        } = self.prepare_flat_frame(
            device,
            queue,
            request.encoder,
            request.time,
            request.cursor,
            instances,
            &[],
            None,
            false,
        )?;

        // Build occlusion tracker from sorted quads
        let occlusion = if self.occlusion_culling_enabled() {
            let (w, h) = self.logical_size();
            let mut tracker = crate::compositor::occlusion::OcclusionTracker::new(w, h);
            tracker.populate_from_instances(&render_data.sorted_quads);
            Some(std::cell::RefCell::new(tracker))
        } else {
            None
        };

        let out_dmg = self.compute_simple_frame_damage(
            request.damage,
            request.clear_color,
            &frame_uniforms,
            request.texture.is_some(),
            request.textures,
            &render_data,
            #[cfg(feature = "text")]
            &text_ranges,
        )?;
        if out_dmg.is_empty() {
            self.state.scene_damage.mark_persistent_scene_valid();
            self.state.recycle_sorted_render_data(render_data);
            return Ok(());
        }
        let partial_output = (!out_dmg.is_full_viewport(width, height)).then_some(out_dmg);

        let ctx = ExecutionContext {
            sorted_data: &render_data,
            #[cfg(feature = "text")]
            text_ranges,
            frame_uniforms,
            frame_bind_group: frame_bind_group.clone(),
            scene_frame_bind_group: None,
            clear_color: request.clear_color,
            texture: request.texture,
            textures: request.textures,
            output_damage: partial_output,
            scene_damage: None,
            cached_blur_regions: None,
            occlusion,
        };

        let plan = self.plan_simple(request.clear_color, &render_data);
        let result = self.execute_plan(device, queue, request.encoder, request.output, &plan, &ctx);
        self.state.recycle_sorted_render_data(render_data);
        result?;
        self.state.scene_damage.mark_persistent_scene_valid();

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
    fn render_with_feedback(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: RenderRequest,
        instances: &[QuadInstance],
    ) -> Result<(), CompositorError> {
        let (width, height) = self.state.physical_size;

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

        let PreparedFlatFrame {
            frame_uniforms,
            frame_bind_group,
            scene_frame_bind_group,
            render_data,
            #[cfg(feature = "text")]
            text_ranges,
        } = self.prepare_flat_frame(
            device,
            queue,
            request.encoder,
            request.time,
            request.cursor,
            instances,
            &[],
            None,
            true,
        )?;

        let Some(plan) = self.plan_feedback(request.clear_color, &render_data) else {
            self.state.recycle_sorted_render_data(render_data);
            return Ok(());
        };

        let ctx = ExecutionContext {
            sorted_data: &render_data,
            #[cfg(feature = "text")]
            text_ranges,
            frame_uniforms,
            frame_bind_group,
            scene_frame_bind_group,
            clear_color: request.clear_color,
            texture: request.texture,
            textures: request.textures,
            output_damage: None,
            scene_damage: None,
            cached_blur_regions: None,
            occlusion: None, // Feedback path does not use occlusion culling
        };

        let result = self.execute_plan(device, queue, request.encoder, request.output, &plan, &ctx);
        self.state.recycle_sorted_render_data(render_data);
        result?;
        self.state.scene_damage.record_explicit_frame(
            crate::engine::PhysicalDamage::full(width, height),
            (width, height),
            0,
            0,
        );
        self.state.scene_damage.mark_persistent_scene_valid();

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
    /// Fits the blur pool to this frame's regions (slot size for the largest
    /// capture scale, a mip chain and the pyramid pipeline when any region is
    /// ramped). Swapping the pool's arrays discards every cached blur result,
    /// so the blur cache is cleared with it.
    fn prepare_backdrop_pool(&mut self, regions: &[BackdropRegion]) -> Result<(), CompositorError> {
        let device = self
            .state
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        let format = self
            .state
            .surface_format
            .ok_or(CompositorError::NotInitialized)?;
        let max_regions = self.state.max_backdrop_regions;
        let default_capture = self.state.backdrop_config.effective_capture_scale();
        let physical = self.state.physical_size;
        self.note_blur_pool_used();
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        if backdrop_subpass::prepare_pool_for_regions(
            resources,
            &device,
            regions,
            default_capture,
            physical,
            max_regions,
            format,
        )? {
            self.state.blur_cache.clear();
        }
        Ok(())
    }

    fn render_with_backdrop_internal(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: RenderRequest,
        instances: &[QuadInstance],
        foreground_instances: &[QuadInstance],
    ) -> Result<(), CompositorError> {
        // A request's foreground draws over the backdrop composite, whatever
        // layer its quads were built with; in the background layer they
        // would be captured and blurred under the frost.
        let foreground: Vec<QuadInstance> = foreground_instances
            .iter()
            .map(|quad| quad.layer(RenderLayer::Foreground))
            .collect();
        let foreground_instances = foreground.as_slice();

        let feedback_active = self.state.feedback_config.is_some();

        let backdrop = request
            .backdrop
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        // A region with reduced transparency draws its solid fallback colour
        // instead of a blur. The others in the frame still blur; a non-feedback
        // frame where every region falls back needs no blur machinery at all.
        let (blurred, fallbacks) = split_fallback_regions(backdrop.regions, self.state.preferences);
        if !feedback_active && blurred.is_empty() && !fallbacks.is_empty() {
            return self.render_with_solid_backdrop(
                device,
                queue,
                request,
                instances,
                foreground_instances,
            );
        }
        if !blurred.is_empty() {
            self.ensure_backdrop_pipelines(device, queue, &blurred)?;
            self.prepare_backdrop_pool(&blurred)?;
        }

        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let time = request.time;

        let logical_width = width as f32 / scale;
        let logical_height = height as f32 / scale;

        // Fit the region list to what this frame can blur. Regions past the
        // budget keep their quads — shape, border, surface lighting — and lose
        // only the blur behind them, so an over-budget scene degrades instead of
        // producing no frame at all.
        let mut regions: &[BackdropRegion] = if blurred.is_empty() {
            &[]
        } else {
            let region_capacity = {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                resources
                    .region_blur_pool
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                resources.backdrop_region_capacity()
            };
            let budget = self
                .state
                .budget_backdrop_regions(blurred.len(), region_capacity);
            &blurred[..budget]
        };

        // =========================================================================
        // UNIFIED EXECUTOR-BASED BACKDROP RENDERING
        // =========================================================================
        // This implementation uses the unified render plan/executor architecture.
        // All quads are combined into a single SortedRenderData and filtered by
        // z-threshold using ContentSelector during plan execution.
        let fallback_quads: Vec<QuadInstance> = fallbacks.iter().map(|(_, quad)| *quad).collect();
        let PreparedFlatFrame {
            frame_uniforms,
            frame_bind_group,
            scene_frame_bind_group,
            render_data,
            #[cfg(feature = "text")]
            text_ranges,
        } = self.prepare_flat_frame(
            device,
            queue,
            request.encoder,
            time,
            request.cursor,
            instances,
            foreground_instances,
            (!fallback_quads.is_empty()).then_some(fallback_quads.as_slice()),
            true,
        )?;

        // =========================================================================
        // Prepare material uniforms for all regions (must complete before execution)
        // =========================================================================
        // The pool must fit this frame's regions before their placement is
        // computed (the uniforms and the plan bake the slot size into it) and
        // before any cached blur result is trusted (a swapped pool holds none).
        let mut expanded_rects = Vec::new();
        let mut placed_rects = Vec::new();
        if regions.is_empty() {
            self.state.region_indices.clear();
        } else {
            self.prepare_backdrop_pool(regions)?;

            expanded_rects = regions
                .iter()
                .map(|region| {
                    let aabb = region.aabb();
                    ExpandedRect::for_backdrop(
                        [aabb.0, aabb.1, aabb.2, aabb.3],
                        &region.config,
                        (logical_width, logical_height),
                    )
                })
                .collect();

            // Each region is captured 1:1 into its slot at this frame's density.
            let placement = {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                backdrop_subpass::slot_placement(resources, scale)?
            };
            placed_rects = expanded_rects
                .iter()
                .zip(regions)
                .map(|(expanded, region)| {
                    placement.place(expanded, region.config.effective_capture_scale())
                })
                .collect();
            let blend_space = self.blend_space();

            {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                if let Some(ref material_pipeline) = resources.material_pipeline {
                    let uniforms: Vec<_> = regions
                        .iter()
                        .zip(&placed_rects)
                        .map(|(region, placed)| {
                            backdrop_subpass::build_material_uniforms_for_placed(
                                region,
                                scale,
                                (width, height),
                                time,
                                None,
                                placed,
                                blend_space,
                            )
                        })
                        .collect();

                    // Store the validated region indices for use by the executor.
                    // The budget above already fit `uniforms` to the pipeline's
                    // slots, so this cannot exceed capacity; a residual error drops
                    // every region rather than the whole frame.
                    match material_pipeline.prepare_region_uniforms(queue, &uniforms) {
                        Ok(indices) => {
                            self.state.region_indices = indices;
                        }
                        Err(e) => {
                            tracing::debug!(
                                requested = e.requested,
                                capacity = e.capacity,
                                "Backdrop region uniforms exceeded pipeline capacity after budgeting — \
                                 rendering this frame without backdrop blur"
                            );
                            self.state.fidelity.note_dropped(
                                crate::compositor::Dropped::BackdropBlur,
                                e.requested,
                            );
                            self.state.region_indices.clear();
                            regions = &[];
                        }
                    }
                }
            }
        }

        let fallback_positions: Vec<usize> =
            fallbacks.iter().map(|(position, _)| *position).collect();

        if feedback_active {
            let Some(plan) = self.plan_feedback_backdrop(
                request.clear_color,
                &render_data,
                regions,
                &fallback_positions,
                time,
            ) else {
                self.state.recycle_sorted_render_data(render_data);
                return Ok(());
            };

            let ctx = ExecutionContext {
                sorted_data: &render_data,
                #[cfg(feature = "text")]
                text_ranges,
                frame_uniforms,
                frame_bind_group,
                scene_frame_bind_group,
                clear_color: request.clear_color,
                texture: request.texture,
                textures: request.textures,
                output_damage: None,
                scene_damage: None,
                cached_blur_regions: Some(std::collections::HashSet::new()),
                occlusion: None,
            };

            let result =
                self.execute_plan(device, queue, request.encoder, request.output, &plan, &ctx);
            self.state.recycle_sorted_render_data(render_data);
            result?;
            self.state.blur_cache.clear();
            self.state.scene_damage.record_explicit_frame(
                crate::engine::PhysicalDamage::full(width, height),
                (width, height),
                0,
                0,
            );
            self.state.scene_damage.mark_persistent_scene_valid();
            self.state.feedback_needs_clear = false;
            self.state.feedback_buffer_index = 1 - self.state.feedback_buffer_index;
            return Ok(());
        }

        let plan = self.plan_backdrop(
            request.clear_color,
            &render_data,
            regions,
            &fallback_positions,
            time,
        );

        let has_caustic_shadows = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            foreground_instances.iter().any(|q| {
                resources
                    .materials
                    .get(q.material_id)
                    .is_some_and(|m| m.shadow_mode == 1 && m.shadow_count > 0)
            })
        };

        let (out_dmg, scn_dmg, cached_blur_regions) = self.compute_backdrop_frame_damage(
            request.damage,
            request.clear_color,
            &frame_uniforms,
            time,
            request.texture.is_some(),
            request.textures,
            &render_data,
            #[cfg(feature = "text")]
            &text_ranges,
            regions,
            &expanded_rects,
            &placed_rects,
            &fallbacks,
            has_caustic_shadows,
        )?;

        if out_dmg.is_empty() && scn_dmg.is_empty() && cached_blur_regions.len() == regions.len() {
            self.state.scene_damage.mark_persistent_scene_valid();
            self.state
                .scene_damage
                .mark_persistent_backdrop_scene_valid();
            self.state.recycle_sorted_render_data(render_data);
            return Ok(());
        }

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
            frame_uniforms,
            frame_bind_group,
            scene_frame_bind_group,
            clear_color: request.clear_color,
            texture: request.texture,
            textures: request.textures,
            output_damage: (!out_dmg.is_full_viewport(width, height)).then_some(out_dmg),
            scene_damage: (!scn_dmg.is_full_viewport(width, height)).then_some(scn_dmg),
            cached_blur_regions: Some(cached_blur_regions),
            occlusion,
        };

        let result = self.execute_plan(device, queue, request.encoder, request.output, &plan, &ctx);
        self.state.recycle_sorted_render_data(render_data);
        result?;
        self.state.scene_damage.mark_persistent_scene_valid();
        self.state
            .scene_damage
            .mark_persistent_backdrop_scene_valid();

        Ok(())
    }

    /// Renders a frame in which every backdrop region falls back
    /// ([`BackdropConfig::uses_solid_fallback`]): each draws its solid fallback quad,
    /// and nothing blurs.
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

        // Generate solid region quads for upload into solid_region_buffer
        let solid_quads: Vec<QuadInstance> = backdrop
            .regions
            .iter()
            .filter(|r| {
                r.config
                    .uses_solid_fallback(self.state.preferences.transparency)
            })
            .map(|r| r.solid_fallback_quad(self.state.preferences.color_scheme))
            .collect();

        let PreparedFlatFrame {
            frame_uniforms,
            frame_bind_group,
            scene_frame_bind_group,
            render_data,
            #[cfg(feature = "text")]
            text_ranges,
        } = self.prepare_flat_frame(
            device,
            queue,
            request.encoder,
            request.time,
            request.cursor,
            instances,
            foreground_instances,
            Some(&solid_quads),
            true,
        )?;

        // Count solid regions for the plan
        let solid_region_count = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources.solid_region_buffer.len() as u32
        };

        let plan = self.plan_solid_backdrop(request.clear_color, &render_data, solid_region_count);

        let out_dmg = self.compute_solid_backdrop_frame_damage(
            request.damage,
            request.clear_color,
            &frame_uniforms,
            request.texture.is_some(),
            request.textures,
            &render_data,
            #[cfg(feature = "text")]
            &text_ranges,
            &solid_quads,
        )?;
        if out_dmg.is_empty() {
            self.state.scene_damage.mark_persistent_scene_valid();
            self.state.recycle_sorted_render_data(render_data);
            return Ok(());
        }

        let ctx = ExecutionContext {
            sorted_data: &render_data,
            #[cfg(feature = "text")]
            text_ranges,
            frame_uniforms,
            frame_bind_group,
            scene_frame_bind_group,
            clear_color: request.clear_color,
            texture: request.texture,
            textures: request.textures,
            output_damage: (!out_dmg.is_full_viewport(width, height)).then_some(out_dmg),
            scene_damage: None,
            cached_blur_regions: None,
            occlusion: None, // Solid backdrop doesn't need occlusion culling
        };

        let result = self.execute_plan(device, queue, request.encoder, request.output, &plan, &ctx);
        self.state.recycle_sorted_render_data(render_data);
        result?;
        self.state.scene_damage.mark_persistent_scene_valid();

        Ok(())
    }
}

/// Splits a frame's backdrop regions into those that blur and those that
/// fall back to a solid colour under `preferences`. Each fallback comes with
/// its plain quad and how many blurring regions precede it in the list, so
/// it draws in the list's order: after their composites, before the rest.
fn split_fallback_regions(
    regions: &[BackdropRegion],
    preferences: crate::SystemPreferences,
) -> (Vec<BackdropRegion>, Vec<(usize, QuadInstance)>) {
    let mut blurred = Vec::with_capacity(regions.len());
    let mut fallbacks = Vec::new();
    for region in regions {
        if region.config.uses_solid_fallback(preferences.transparency) {
            fallbacks.push((
                blurred.len(),
                region.solid_fallback_quad(preferences.color_scheme),
            ));
        } else {
            blurred.push(*region);
        }
    }
    (blurred, fallbacks)
}
