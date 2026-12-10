//! Initialization helpers, runtime configuration setters, and feedback effect API on [`Compositor`](super::Compositor).

use super::*;

impl Compositor {
    // =========================================================================
    // Initialization & Configuration
    // =========================================================================

    /// Initializes GPU resources for the compositor.
    ///
    /// This must be called before rendering with backdrop blur effects. The `width` and
    /// `height` parameters should be the **physical** pixel dimensions of the
    /// render target (i.e., from `window.inner_size()`).
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::InitializationFailed`] if resource creation fails.
    pub fn initialize(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        surface_format: wgpu::TextureFormat,
    ) -> Result<(), CompositorError> {
        tracing::info!(width, height, ?surface_format, "Initializing compositor");
        self.state.surface_format = Some(surface_format);
        self.state.physical_size = (width, height);
        self.state.scene_damage.resize(width, height);

        // Build all resources
        let sdf_pipeline = SdfPipeline::new(device, queue, surface_format);
        let blit_pipeline = BlitPipeline::new(device, surface_format);

        // Separate instance buffers for each render stage
        let background_buffer =
            InstanceBuffer::new(device, self.state.buffer_capacity, "lumina_background");
        let foreground_buffer =
            InstanceBuffer::new(device, self.state.buffer_capacity, "lumina_foreground");
        let solid_region_buffer = InstanceBuffer::new(
            device,
            self.state.solid_region_capacity,
            "lumina_solid_regions",
        );
        let rtt_buffer = InstanceBuffer::new(device, self.state.buffer_capacity, "lumina_rtt");

        let render_targets = RenderTargetManager::new(device, width, height, surface_format)?;

        let materials = MaterialCache::new(device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let gradients = crate::backend::gradients::GradientBuffer::new(device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let polygons = crate::backend::polygon_buffer::PolygonBuffer::new(device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let styles = crate::backend::style_buffer::StyleBuffer::new(device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        // Create combined materials + gradients + polygons + styles bind group
        let materials_gradients_bind_group = sdf_pipeline.create_materials_gradients_bind_group(
            device,
            materials.gpu_buffer(),
            gradients.gpu_buffer(),
            gradients.stops_gpu_buffer(),
            polygons.gpu_buffer(),
            styles.gpu_buffer(),
            materials.shadow_gpu_buffer(),
        );

        // Material pipeline is always created here, so the region blur
        // pool must be too — they're paired.
        let region_blur_pool = {
            let (blur_w, blur_h) = crate::compositor::region_blur_pool::slot_size_for(
                (width, height),
                self.state.backdrop_config.capture_scale,
            );
            Some(RegionBlurPool::new(
                device,
                self.state.max_backdrop_regions,
                blur_w,
                blur_h,
                surface_format,
            )?)
        };

        self.resources = Some(CompositorResources {
            sdf_pipeline,
            blit_pipeline,
            render_targets,
            background_buffer,
            foreground_buffer,
            solid_region_buffer,
            rtt_buffer,
            materials,
            gradients,
            polygons,
            styles,
            materials_gradients_bind_group,
            sdf_stencil_write: None,
            sdf_stencil_test: None,
            clip_stencil_buffer: None,
            clipped_scene_target: None,
            #[cfg(feature = "text")]
            vibrant_backdrop: None,
            sdf_mask_write: None,
            masked_blit: None,
            alpha_mask_targets: AlphaMaskTargets::new(surface_format),
            layer_filter_pool: None,
            isolation_scratch: None,
            isolation_sums: None,
            isolation_add: None,
            layer_filter_composite: None,
            layer_filter_color: None,
            layer_filter_shadow: None,
            layer_filter_pyramid: None,
            backdrop_pyramid: None,
            blur_pipeline: Some(BlurPipeline::new(device, surface_format)),
            kawase_pipeline: Some(KawasePipeline::new(device, surface_format)),
            dual_filter_pipeline: Some(DualFilterPipeline::new(device, surface_format)),
            material_pipeline: Some(MaterialPipeline::new(
                device,
                queue,
                surface_format,
                self.state.max_backdrop_regions,
            )),
            text_pipeline: Some(TextPipeline::new(device, queue, surface_format)),
            color_text_pipeline: None,
            styled_text_pipeline: None,
            vibrant_text_pipeline: None,
            region_blur_pool,
            // High-level text API not enabled via initialize
            // Use CompositorBuilder::with_text() for the high-level text API
            #[cfg(feature = "text")]
            text_renderer: None,
            #[cfg(feature = "text")]
            glyph_contrast: self.state.glyph_contrast,
            #[cfg(feature = "text")]
            glyph_atlas: None,
            #[cfg(feature = "text")]
            color_glyph_atlas: None,
            #[cfg(feature = "text")]
            text_instance_buffer: None,
            #[cfg(feature = "text")]
            color_text_instance_buffer: None,
            #[cfg(feature = "text")]
            styled_text_instance_buffer: None,
            #[cfg(feature = "text")]
            glyph_styles: None,
            #[cfg(feature = "text")]
            vibrant_text_instance_buffer: None,
            #[cfg(feature = "text")]
            extra_text_instance_buffer: None,
            #[cfg(feature = "text")]
            rtt_text_instance_buffer: None,
            #[cfg(feature = "text")]
            rtt_styled_text_instance_buffer: None,
            // SDF text not enabled via initialize
            #[cfg(feature = "text-sdf")]
            sdf_text_pipeline: None,
            #[cfg(feature = "text-sdf")]
            sdf_atlas: None,
            #[cfg(feature = "text-sdf")]
            sdf_generator: None,
            #[cfg(feature = "text-sdf")]
            sdf_text_instance_buffer: None,
            #[cfg(feature = "text-sdf")]
            rtt_sdf_text_instance_buffer: None,
            // Feedback not enabled via initialize
            feedback_pipeline: None,
            feedback_texture_a: None,
            feedback_texture_b: None,
            feedback_view_a: None,
            feedback_view_b: None,
            color_matrix_pipeline: None,
            view_tree_targets: ViewTreeTargetPool::unbounded(surface_format),
        });

        Ok(())
    }

    /// Returns a reference to the text pipeline.
    pub fn text_pipeline(&self) -> Option<&TextPipeline> {
        self.resources
            .as_ref()
            .and_then(|r| r.text_pipeline.as_ref())
    }

    /// Returns whether the compositor has been initialized.
    pub fn is_initialized(&self) -> bool {
        self.resources.is_some()
    }

    /// Handles window resize by recreating render targets.
    ///
    /// The `width` and `height` should be **physical** pixel dimensions.
    /// This also clears all bind group caches since render targets change.
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`](crate::OverDeviceLimit) when a side is longer than
    /// the device's largest texture; the compositor is then unchanged. A
    /// window that large renders at a size fitted to the device, the way
    /// [`Renderer::resize`](crate::Renderer::resize) does.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<(), crate::backend::OverDeviceLimit> {
        // Every frame target is this size or derived from it, so a size the
        // device holds is held before anything changes.
        crate::backend::allocate::check_texture_side(
            device,
            Some("Compositor frame"),
            width,
            height,
        )?;
        tracing::debug!(width, height, "Compositor resized");
        self.state.physical_size = (width, height);
        if let Some(ref mut resources) = self.resources {
            resources.render_targets.resize(device, width, height)?;
            // Resize the region blur pool for the new scene; a frame with a
            // larger capture scale re-fits it before capturing.
            if let Some(ref mut pool) = resources.region_blur_pool {
                let (blur_w, blur_h) = crate::compositor::region_blur_pool::slot_size_for(
                    (width, height),
                    self.state.backdrop_config.capture_scale,
                );
                pool.resize(device, blur_w, blur_h)?;
            }
            // The feedback trails start over at the new size: their pixels
            // were laid out for the old one.
            if width > 0
                && height > 0
                && let Some(format) = resources.feedback_texture_a.as_ref().map(|a| a.format())
            {
                resources.create_feedback_textures(device, width, height, format)?;
            }
        }
        // Blur pool textures changed — cached results are invalid
        self.state.blur_cache.clear();
        self.state.scene_damage.resize(width, height);
        // Content layer RTT textures are allocated at the old viewport size.
        // Rendering with new viewport_size uniform into old-sized textures
        // causes stretching. Drop them so fresh textures are allocated.
        self.content_layer_cache.clear();
        // Cached filtered layers were rasterised at the old size/format; drop them.
        self.layer_filter_cache.clear();
        // Clear bind group caches since texture views have changed
        self.clear_bind_group_caches();
        Ok(())
    }

    /// Enables or disables backdrop blur effects.
    pub fn set_backdrop_enabled(&mut self, enabled: bool) {
        if self.state.backdrop_enabled != enabled {
            self.state.backdrop_enabled = enabled;
            self.state.blur_cache.clear();
            self.state.scene_damage.request_full_redraw();
        }
    }

    /// Returns whether backdrop blur effects are enabled.
    pub fn backdrop_enabled(&self) -> bool {
        self.state.backdrop_enabled
    }

    /// Sets a whole-frame output filter — a CSS `filter`-style colour grade
    /// (grayscale, sepia, brightness, hue-rotate, …) applied as a final
    /// post-process over the entire composited frame.
    ///
    /// The frame is composited to an offscreen target and a single colour-matrix
    /// pass writes the graded result to the output. Pre-warm
    /// [`Pipeline::ColorMatrix`](crate::backend::pipelines::Pipeline::ColorMatrix)
    /// to avoid a one-time shader compile on the first filtered frame. Accepts a
    /// single [`Filter`](crate::Filter) or a [`FilterChain`]; use
    /// [`clear_output_filter`](Self::clear_output_filter) to remove it.
    pub fn set_output_filter(&mut self, filter: impl Into<FilterChain>) {
        self.state.output_filter = Some(filter.into());
    }

    /// Removes the whole-frame output filter, if any.
    pub fn clear_output_filter(&mut self) {
        self.state.output_filter = None;
    }

    /// Returns the active whole-frame output filter, if set.
    pub fn output_filter(&self) -> Option<&FilterChain> {
        self.state.output_filter.as_ref()
    }

    /// The folded colour matrix for the active output filter, or `None` when no
    /// filter is set or it folds to a no-op. `None` means "render straight to the
    /// target"; `Some` means a colour-matrix finalize pass is required.
    pub(crate) fn active_output_filter_matrix(
        &self,
    ) -> Option<(ColorMatrix, crate::backend::BlendSpace)> {
        let chain = self.state.output_filter.as_ref()?;
        if chain.is_empty() {
            return None;
        }
        let matrix = chain.to_color_matrix();
        (!matrix.is_identity()).then_some((matrix, chain.filter_space))
    }

    /// Ensures the persistent full-resolution scene target exists at `(width, height)`
    /// and the surface format, recreating it (and invalidating persistent scene
    /// damage state) when dimensions or format change.
    pub(crate) fn ensure_persistent_scene_target(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<wgpu::TextureView, CompositorError> {
        let format = self
            .state
            .surface_format
            .ok_or(CompositorError::NotInitialized)?;
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        let needs_recreate = match &resources.clipped_scene_target {
            Some(rt) => rt.width != width || rt.height != height || rt.format != format,
            None => true,
        };
        if needs_recreate {
            resources.clipped_scene_target =
                Some(crate::backend::render_targets::RenderTarget::new(
                    device,
                    width,
                    height,
                    format,
                    Some("Persistent Scene Target"),
                )?);
            self.state.scene_damage.invalidate_persistent_targets();
        }
        Ok(resources
            .clipped_scene_target
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?
            .view
            .clone())
    }

    /// Writes a fully-composed offscreen scene to the real output `target`.
    ///
    /// When a whole-frame output filter is active this is the single
    /// colour-matrix pass that applies it; otherwise it is a verbatim opaque copy
    /// (identical to the clipped path's finalize). `source_view` must be a
    /// sampleable, exact-size copy of the frame — partially-transparent edges are
    /// preserved by the opaque (non-blending) copy.
    pub(crate) fn finalize_scene_to_target(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        source_view: &wgpu::TextureView,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<(), CompositorError> {
        let folded = self.active_output_filter_matrix();
        let format = self
            .state
            .surface_format
            .ok_or(CompositorError::NotInitialized)?;
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        match folded {
            Some((matrix, filter_space)) => {
                // Lazily compile the colour-matrix pipeline if it wasn't
                // pre-warmed, so setting a filter always takes effect (the cost
                // is a one-time shader compile on the first filtered frame).
                if resources.color_matrix_pipeline.is_none() {
                    resources.color_matrix_pipeline =
                        Some(ColorMatrixPipeline::new(device, format));
                }
                let pipeline = resources
                    .color_matrix_pipeline
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                pipeline.encode(
                    encoder,
                    device,
                    &ColorMatrixParams {
                        source: source_view,
                        target,
                        matrix: &matrix,
                        clear: false,
                        filter_space,
                    },
                );
            }
            None => {
                resources.blit_pipeline.encode_copy_opaque_isolated(
                    encoder,
                    queue,
                    device,
                    &crate::backend::pipelines::BlitCopyParams {
                        source: source_view,
                        target,
                        source_rect: None,
                        tint: [1.0, 1.0, 1.0, 1.0],
                        scissor_rect: None,
                        corner_radii: [0.0; 4],
                        sdf_clip_rect: None,
                        dest_rect: None,
                        clear: false,
                        viewport_width: width,
                        viewport_height: height,
                    },
                );
            }
        }
        Ok(())
    }

    /// Sets the backdrop blur effect configuration.
    pub fn set_backdrop_config(&mut self, config: BackdropConfig) {
        self.state.backdrop_config = config;
        self.state.blur_cache.clear();
        self.state.scene_damage.request_full_redraw();
    }

    /// Returns the current backdrop configuration.
    pub fn backdrop_config(&self) -> &BackdropConfig {
        &self.state.backdrop_config
    }

    /// Sets the user's display preferences the compositor draws under. Under
    /// [`Reduce`](crate::TransparencyPreference::Reduce) transparency every
    /// backdrop region draws its solid fallback instead of a blur, as a
    /// region whose config asks for
    /// [`reduced_transparency`](BackdropConfig::reduced_transparency) does,
    /// in the grey of the colour scheme when its config names no colour
    /// ([`BackdropConfig::solid_fallback`]). A [`Renderer`](crate::Renderer)
    /// sets them from its [`preferences`](crate::Renderer::preferences); an
    /// app driving the compositor itself reads them with
    /// [`SystemPreferences::detect`](crate::SystemPreferences::detect).
    pub fn set_preferences(&mut self, preferences: crate::SystemPreferences) {
        self.state.preferences = preferences;
    }

    /// The display preferences the compositor draws under.
    pub fn preferences(&self) -> crate::SystemPreferences {
        self.state.preferences
    }

    /// The blend space the render format implies — derived, never stored,
    /// so configuration can never disagree with what the hardware does
    /// (see [`BlendSpace::of_format`](crate::backend::BlendSpace::of_format)).
    /// `Linear` until the compositor is initialized with a format.
    pub fn blend_space(&self) -> crate::backend::BlendSpace {
        self.state
            .surface_format
            .map(crate::backend::BlendSpace::of_format)
            .unwrap_or_default()
    }

    /// Sets the maximum number of simultaneous backdrop regions.
    ///
    /// Raises (or lowers) the whole capacity chain in one call: the configured
    /// value used for lazy initialization, the per-region blur texture pool, and
    /// the material pipeline's region uniform buffer. All three must agree —
    /// a pool larger than the uniform buffer would blur regions the composite
    /// pass has no slot to draw.
    ///
    /// Frames that ask for more regions than this render the excess without
    /// blur rather than failing; see
    /// [`CompositorState::budget_backdrop_regions`](crate::compositor::CompositorState::budget_backdrop_regions).
    ///
    /// Call this between frames — it invalidates every [`RegionIndex`] and
    /// cached blur result held from the current one.
    ///
    /// # Arguments
    /// * `device` - The WGPU device
    /// * `max_regions` - Maximum number of simultaneous regions, clamped to
    ///   `1..=`[`MAX_REGIONS_LIMIT`](crate::compositor::MAX_REGIONS_LIMIT)
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if the compositor hasn't
    /// been initialized.
    ///
    /// [`RegionIndex`]: crate::backend::pipelines::RegionIndex
    pub fn set_max_backdrop_regions(
        &mut self,
        device: &wgpu::Device,
        max_regions: usize,
    ) -> Result<(), CompositorError> {
        let max_regions = crate::compositor::clamp_max_regions(max_regions);
        let format = self
            .state
            .surface_format
            .ok_or(CompositorError::NotInitialized)?;
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        let (blur_w, blur_h) = crate::compositor::region_blur_pool::slot_size_for(
            self.state.physical_size,
            self.state.backdrop_config.capture_scale,
        );

        resources.region_blur_pool = Some(RegionBlurPool::new(
            device,
            max_regions,
            blur_w,
            blur_h,
            format,
        )?);

        if let Some(ref mut material_pipeline) = resources.material_pipeline {
            material_pipeline.set_max_regions(max_regions);
        }

        self.state.set_max_backdrop_regions(max_regions);
        // Pool recreated — cached blur results are invalid
        self.state.blur_cache.clear();
        self.state.scene_damage.request_full_redraw();
        Ok(())
    }

    /// Returns the number of backdrop regions this compositor can blur in one
    /// frame: what its material pipeline and blur pool hold once a frame has
    /// built them, and the budget they will be built with until then. `None`
    /// before the compositor is initialized.
    ///
    /// Regions past this count still render — they just skip the blur. See
    /// [`set_max_backdrop_regions`](Self::set_max_backdrop_regions).
    pub fn max_backdrop_regions(&self) -> Option<usize> {
        let resources = self.resources.as_ref()?;
        Some(if resources.material_pipeline.is_some() {
            resources.backdrop_region_capacity()
        } else {
            self.state.max_backdrop_regions
        })
    }

    // ========================================================================
    // Feedback Effect API
    // ========================================================================

    /// Enables feedback effects with the specified configuration.
    ///
    /// Feedback creates render-to-texture effects:
    /// - **Trails**: Previous frames fade gradually, leaving ghost images
    /// - **Tunnels**: Zoom and rotation create infinite tunnel effects
    /// - **Warp**: Radial, swirl, and wave distortions
    ///
    /// Requires the compositor to be built with `.with_feedback()`.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::FeedbackConfig;
    ///
    /// // Classic tunnel effect
    /// compositor.enable_feedback(FeedbackConfig::tunnel());
    ///
    /// // Simple motion trails
    /// compositor.enable_feedback(FeedbackConfig::trails());
    ///
    /// // Custom configuration
    /// compositor.enable_feedback(FeedbackConfig {
    ///     decay: 0.95,
    ///     zoom: 1.02,
    ///     rotation: 0.5_f32.to_radians(),
    ///     ..Default::default()
    /// });
    /// ```
    ///
    /// The first call builds the feedback pipeline and its buffers unless the
    /// compositor was built with them
    /// ([`CompositorBuilder::with_feedback`](crate::compositor::CompositorBuilder::with_feedback)).
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] before the compositor is
    /// initialized with a device, and what building the feedback buffers
    /// returns when they do not fit the device.
    pub fn enable_feedback(&mut self, config: FeedbackConfig) -> Result<(), CompositorError> {
        tracing::info!(?config, "Enabling feedback effects");
        let device = self
            .state
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        let queue = self
            .state
            .stored_queue
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        self.ensure_pipeline(&device, &queue, Pipeline::Feedback)?;

        self.state.feedback_config = Some(config);
        self.state.feedback_needs_clear = true; // Clear on first frame
        self.state.scene_damage.request_full_redraw();
        Ok(())
    }

    /// Disables feedback effects.
    ///
    /// After calling this, no feedback pass will be rendered and the current
    /// frame will not be fed back to the next frame.
    pub fn disable_feedback(&mut self) {
        self.state.feedback_config = None;
        self.state.scene_damage.request_full_redraw();
    }

    /// Updates the feedback configuration without resetting the feedback buffer.
    ///
    /// Use this to animate feedback parameters smoothly (e.g., changing zoom
    /// or warp strength based on audio input).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // React to audio intensity
    /// let intensity = audio.bass_intensity();
    /// let mut config = FeedbackConfig::tunnel();
    /// config.zoom = 1.0 + 0.05 * intensity;
    /// config.rotation = 0.01 * intensity;
    /// compositor.update_feedback(config);
    /// ```
    pub fn update_feedback(&mut self, config: FeedbackConfig) {
        if self.state.feedback_config.is_some() {
            self.state.feedback_config = Some(config);
        }
    }

    /// Returns true if feedback effects are currently enabled.
    pub fn feedback_enabled(&self) -> bool {
        self.state.feedback_config.is_some()
    }

    /// Returns the current feedback configuration, or None if disabled.
    pub fn feedback_config(&self) -> Option<&FeedbackConfig> {
        self.state.feedback_config.as_ref()
    }

    /// Returns true if feedback support was enabled during creation.
    ///
    /// Even if this returns true, feedback effects won't render until
    /// [`enable_feedback`](Self::enable_feedback) is called.
    pub fn has_feedback_support(&self) -> bool {
        self.resources
            .as_ref()
            .map(|r| r.has_feedback_support())
            .unwrap_or(false)
    }

    /// Clears the feedback buffers.
    ///
    /// Call this to reset accumulated feedback effects (e.g., when starting
    /// a new visualization or changing scenes).
    pub fn clear_feedback(&mut self) {
        self.state.feedback_needs_clear = true;
    }

    /// Returns a reference to the render target manager.
    pub fn render_targets(&self) -> Option<&RenderTargetManager> {
        self.resources.as_ref().map(|r| &r.render_targets)
    }

    /// Returns a reference to the material cache.
    ///
    /// Use this to inspect materials. For adding or modifying materials,
    /// use [`materials_mut`](Self::materials_mut).
    pub fn materials(&self) -> Option<&MaterialCache> {
        self.resources.as_ref().map(|r| &r.materials)
    }

    /// Returns a mutable reference to the material cache.
    ///
    /// Use this to add materials with gradients, borders, shadows, and other effects.
    /// Materials are referenced by ID from [`QuadInstance::material()`](crate::QuadInstance::material).
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Material, Color};
    ///
    /// // Add a gradient material
    /// let gradient_id = compositor.materials_mut()
    ///     .expect("compositor initialized")
    ///     .get_or_insert(
    ///         Material::new()
    ///             .gradient(Color::linear(0.2, 0.2, 0.3, 1.0), Color::linear(0.1, 0.1, 0.15, 1.0), 90.0)
    ///             .build()
    ///     );
    ///
    /// // Use in a quad
    /// let background = QuadInstance::new()
    ///     .at(0.0, 0.0)
    ///     .size(width, height)
    ///     .material(gradient_id);
    /// ```
    pub fn materials_mut(&mut self) -> Option<&mut MaterialCache> {
        self.resources.as_mut().map(|r| &mut r.materials)
    }

    /// Returns a reference to the gradient buffer.
    ///
    /// Use this to inspect gradients. For adding gradients,
    /// use [`gradients_mut`](Self::gradients_mut).
    pub fn gradients(&self) -> Option<&crate::backend::gradients::GradientBuffer> {
        self.resources.as_ref().map(|r| &r.gradients)
    }

    /// Returns a mutable reference to the gradient buffer.
    ///
    /// Use this to add advanced multi-stop gradients. Gradients are referenced
    /// by ID from [`Material::advanced_gradient()`](crate::Material::advanced_gradient).
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Gradient, Material, Color};
    ///
    /// // Create a multi-stop sunset gradient
    /// let sunset = Gradient::linear(45.0)
    ///     .stop(Color::hex("#FF6B6B"), 0.0)
    ///     .stop(Color::hex("#FFE66D"), 0.5)
    ///     .stop(Color::hex("#845EC2"), 1.0)
    ///     .in_oklab()  // Perceptually smooth transitions
    ///     .build();
    ///
    /// // Add to gradient buffer and get ID
    /// let gradient_id = compositor.gradients_mut()
    ///     .expect("compositor initialized")
    ///     .add(sunset);
    ///
    /// // Use in a material
    /// let material_id = compositor.materials_mut()
    ///     .expect("compositor initialized")
    ///     .get_or_insert(Material::new().advanced_gradient(gradient_id).build());
    /// ```
    pub fn gradients_mut(&mut self) -> Option<&mut crate::backend::gradients::GradientBuffer> {
        self.resources.as_mut().map(|r| &mut r.gradients)
    }

    /// Returns a mutable reference to the polygon buffer.
    ///
    /// [`Quad::to_instance`](crate::Quad::to_instance) registers a quad's
    /// polygon itself, for as long as render calls draw it. Add one here to
    /// pin it: its ID stays valid in a hand-built [`QuadInstance::polygon_id`]
    /// until [`PolygonBuffer::unpin_all`](crate::PolygonBuffer::unpin_all).
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Shape, PolygonData};
    ///
    /// // Create a triangle shape
    /// let triangle = Shape::triangle(TriangleDirection::Down);
    ///
    /// // Add polygon data to buffer and get ID
    /// if let Some(polygons) = compositor.polygons_mut() {
    ///     if let Some(data) = PolygonData::from_shape(&triangle) {
    ///         let polygon_id = polygons.add(data);
    ///         // Use polygon_id in QuadInstance.polygon_id
    ///     }
    /// }
    /// ```
    pub fn polygons_mut(&mut self) -> Option<&mut crate::backend::polygon_buffer::PolygonBuffer> {
        self.resources.as_mut().map(|r| &mut r.polygons)
    }
}
