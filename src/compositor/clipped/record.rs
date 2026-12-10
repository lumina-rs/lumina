//! Top-level clipped-quad orchestration (`Compositor::render_clipped_quads`),
//! scroll-container blitting, and transition-screen compositing.

use crate::api::Color;
use crate::backend::buffers::RenderLayer;
use crate::backend::pipelines::SdfFrameUniforms;
use crate::compositor::Compositor;
use crate::compositor::backdrop::{BackdropNeed, with_fallbacks};
use crate::compositor::clip_planning::*;
use crate::compositor::compositor::IDLE_SCRATCH_SCREENS;
use crate::compositor::diagnostics::trace_quad_upload;
use crate::compositor::error::CompositorError;
#[cfg(feature = "text")]
use crate::compositor::layer_overlay::is_layer_overlay_text;
use crate::compositor::layer_overlay::{
    OverlayPhases, has_lifted_quads, kept_quads, releases_layer_overlay,
};
use crate::compositor::render::backdrop_subpass::intersect_scissor;
use crate::compositor::request::ScreenComposite;
use crate::engine::{DamageRegion, PhysicalDamage};

use super::damage_plan::ClippedBackdropCache;

impl Compositor {
    /// Blits one cached scroll container's texture into `scene_view` at its
    /// visible window. A key without a live target or `ScrollContainerInfo`
    /// this frame is skipped.
    #[allow(clippy::too_many_arguments)]
    fn blit_scroll_container(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        scene_view: &wgpu::TextureView,
        key: &str,
        scroll_containers: &[crate::layout::ScrollContainerInfo],
        scale: f32,
        width: u32,
        height: u32,
        scene_scissor: Option<PhysicalDamage>,
    ) {
        let Some(entry) = self.content_layer_cache.get(key) else {
            return;
        };
        let Some(ref rtt) = entry.target else {
            return;
        };
        let Some(resources) = self.resources.as_ref() else {
            return;
        };
        // The blit destination is the container's visible window — bounds
        // intersected with ancestor clips, carried on the ScrollContainerInfo
        // (emitted every frame, including when the subtree was skipped). Group
        // clip rects can't serve here: for cached containers they are the
        // overscan-expanded coverage window, not the visible one.
        let Some(info) = scroll_containers.iter().find(|sc| sc.key == key) else {
            return;
        };

        let [cx, cy, cw, ch] = info.clip;
        let px = cx * scale;
        let py = cy * scale;
        let pw = cw * scale;
        let ph = ch * scale;

        let scissor_rect = if let Some(dmg) = scene_scissor
            && !dmg.is_full_viewport(width, height)
        {
            let dest_bounds =
                DamageRegion::from_f32_bounds(px, py, px + pw, py + ph).clamp(width, height);
            let Some(clipped) = dest_bounds.intersection(&dmg.0) else {
                return;
            };
            Some(clipped.rect_array())
        } else {
            None
        };

        // The source window comes from the *entry's* recorded state —
        // canonical offset and coverage — not this frame's geometry: on
        // blit-served frames the current offset differs from the canonical
        // one, and the moving source rect is exactly how scrolling is served
        // without re-rendering. Freshly rendered frames have a zero delta and
        // reproduce the plain texture-space crop.
        let src = entry.blit_source_window(
            info.offset,
            [px, py, pw, ph],
            (info.bounds[0], info.bounds[1]),
            scale,
        );

        resources.blit_pipeline.encode_positioned(
            encoder,
            device,
            &crate::backend::pipelines::BlitPositionedParams {
                // The RTT rendered over a transparent clear, so its
                // antialiased fringes hold premultiplied color; blitting them
                // as straight alpha weights the fringe by alpha twice and
                // darkens it against the scene. Un-premultiply in the blit so
                // cached content composites exactly like a direct render.
                source_premultiplied: true,
                source: &rtt.view,
                target: scene_view,
                source_rect: [
                    src[0] / rtt.width as f32,
                    src[1] / rtt.height as f32,
                    src[2] / rtt.width as f32,
                    src[3] / rtt.height as f32,
                ],
                dest_rect: [px, py, pw, ph],
                viewport_size: [width as f32, height as f32],
                opacity: 1.0,
                corner_radii: [0.0; 4],
                clear: false,
                scissor_rect,
            },
        );
    }

    /// Composites the scroll containers in `keys` into `scene_view` in order
    /// (outer to inner): RTT-backed containers blit their cached texture, while
    /// backdrop-bearing containers (`direct_scroll_keys`) render their own
    /// z-bands directly into `scene_view` so their backdrops sample everything
    /// already drawn behind them — main scene, outer containers, and earlier
    /// strata inside the same container.
    #[allow(clippy::too_many_arguments)]
    fn render_or_blit_scroll_containers<'k>(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        scene_view: &wgpu::TextureView,
        keys: impl Iterator<Item = &'k String>,
        direct_scroll_keys: &std::collections::HashSet<String>,
        group_ranges: &[ClippedGroupRange],
        text_plan: &ClippedTextPlan,
        phase_cuts: &PhaseCuts,
        frame_bind_group: &wgpu::BindGroup,
        scroll_containers: &[crate::layout::ScrollContainerInfo],
        scale: f32,
        width: u32,
        height: u32,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&crate::backend::textures::TextureManager>,
        needs_stencil: bool,
        scene_backdrop_cache: ClippedBackdropCache<'_>,
        scene_scissor: Option<PhysicalDamage>,
        text_scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        for key in keys {
            if direct_scroll_keys.contains(key.as_str()) {
                let container_text_bands = text_plan
                    .scroll
                    .iter()
                    .find(|(k, _)| k == key)
                    .map(|(_, bands)| bands.as_slice())
                    .unwrap_or(&[]);
                let num_container_bands = container_text_bands
                    .len()
                    .max(phase_cuts.scroll.get(key).map(|c| c.len() + 1).unwrap_or(1));
                for band in 0..num_container_bands {
                    let band_marker = band as u32;
                    self.render_clipped_quad_groups(
                        encoder,
                        scene_view,
                        group_ranges,
                        wgpu::LoadOp::Load,
                        frame_bind_group,
                        width,
                        height,
                        scale,
                        frame_uniforms,
                        textures,
                        needs_stencil,
                        Some(scene_backdrop_cache),
                        |gr| {
                            gr.scroll_container_key.as_deref() == Some(key.as_str())
                                && gr.z_band == band_marker
                        },
                    )?;
                    if let Some(band_text) = container_text_bands.get(band) {
                        self.draw_clipped_text_phase(
                            device,
                            encoder,
                            scene_view,
                            band_text,
                            width,
                            height,
                            text_scissor_rect,
                        )?;
                    }
                }
            } else {
                self.blit_scroll_container(
                    encoder,
                    device,
                    scene_view,
                    key,
                    scroll_containers,
                    scale,
                    width,
                    height,
                    scene_scissor,
                );
            }
        }
        Ok(())
    }

    /// Renders clipped quad groups with scissor rect and stencil shape support.
    ///
    /// Each [`ClippedQuadGroup`](crate::ClippedQuadGroup) is rendered with its clip state:
    /// - Groups with only `clip_rect` use hardware scissor (fast path)
    /// - Groups with `clip_shapes` use stencil buffer clipping (arbitrary shapes)
    ///
    /// # Arguments
    ///
    /// * `encoder` - Command encoder for GPU commands
    /// * `target` - Target texture view to render to
    /// * `groups` - Clipped quad groups from [`ViewTree::generate_clipped_quads`](crate::ViewTree::generate_clipped_quads)
    /// * `clear_color` - Optional color to clear the target with
    /// * `time` - Animation time for shader effects
    /// * `quiescent` - True if no per-frame update (springs, state flips,
    ///   ripples, continuous/presence animations, scroll motion) was active
    ///   this frame — i.e. `!ViewTree::should_bypass_content_caches(..)`.
    ///   Content-layer RTTs rendered this frame are only eligible for reuse
    ///   when quiescent; in-motion renders are one-frame snapshots.
    /// * `cursor` - Optional late-latched cursor position for cursor-relative
    ///   material lighting (`LightingMode::Cursor`).
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if the compositor was not created
    /// with [`from_device`](Self::from_device).
    #[allow(clippy::too_many_arguments)]
    pub fn render_clipped_quads(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        groups: &[crate::layout::ClippedQuadGroup],
        clear_color: Option<Color>,
        time: f64,
        textures: Option<&crate::backend::textures::TextureManager>,
        rebuild_counter: u64,
        scroll_containers: &[crate::layout::ScrollContainerInfo],
        screen_composites: &[ScreenComposite],
        quiescent: bool,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> Result<(), CompositorError> {
        let recorded = self.record_clipped_quads(
            encoder,
            target,
            groups,
            clear_color,
            time,
            textures,
            rebuild_counter,
            scroll_containers,
            screen_composites,
            quiescent,
            cursor,
        );
        self.end_render_call();
        recorded
    }

    /// [`render_clipped_quads`](Self::render_clipped_quads), short of ending the render call.
    #[allow(clippy::too_many_arguments)]
    fn record_clipped_quads(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        groups: &[crate::layout::ClippedQuadGroup],
        clear_color: Option<Color>,
        time: f64,
        textures: Option<&crate::backend::textures::TextureManager>,
        rebuild_counter: u64,
        scroll_containers: &[crate::layout::ScrollContainerInfo],
        screen_composites: &[ScreenComposite],
        quiescent: bool,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> Result<(), CompositorError> {
        let _span = tracing::trace_span!("Compositor::render_clipped_quads", groups = groups.len())
            .entered();

        // Start frame capture tracker
        let total_quads: u32 = groups.iter().map(|g| g.quads.len() as u32).sum();
        let mut tracker =
            crate::compositor::frame_capture::FrameCaptureTracker::new(self.frame_number + 1);
        tracker.add_quads(total_quads);
        tracker.set_render_target_count(1);
        #[cfg(feature = "text")]
        tracker.add_text_regions(self.state.queued_text.len() as u32);
        self.frame_tracker = Some(tracker);
        use crate::api::{Quad, Style};
        use crate::backend::pipelines::StencilMode;
        use crate::backend::render_targets::DepthStencilMode;

        self.frame_number += 1;

        // Begin the frame's buffers, and its registry epoch if no RTT prep
        // pass (a transformed tree) already did, then mark the frame consumed
        // so the next one prepares afresh. The two statements stay adjacent:
        // the flag must reset even if rendering below errors out.
        self.prepare_frame_resources();
        self.state.frame_resources_prepared = false;

        // Check if any group uses shape clipping
        let needs_stencil = groups.iter().any(|g| !g.clip_shapes.is_empty());

        // Overlay and screen-transition phase counts, from group metadata.
        // Groups with no content produce no `ClippedGroupRange` (they are
        // skipped below), so count only groups that will actually render —
        // keeping these equal to what the range-building loop emits. A group
        // whose quads all leave for the layer-overlay phase renders nothing
        // of its own.
        #[cfg(feature = "text")]
        let has_layer_overlay_text = self.state.queued_text.iter().any(is_layer_overlay_text);
        #[cfg(not(feature = "text"))]
        let has_layer_overlay_text = false;
        let overlays = OverlayPhases {
            tree: groups
                .iter()
                .filter(|g| kept_quads(g).next().is_some() || g.filter.is_some())
                .filter_map(|g| g.overlay_index)
                .map(|i| i + 1)
                .max()
                .unwrap_or(0),
            layer: has_lifted_quads(groups) || has_layer_overlay_text,
        };
        let num_overlays = overlays.count();
        // Screen layers are the exception to counting from groups alone: a
        // screen composites whether or not it owns quads (a text-only screen,
        // or one whose only quads were lifted into the shared-element phase),
        // and the screen loop indexes the text plan by `composite.layer`. So
        // the count is the union — every layer that will composite, plus any
        // layer the groups name.
        let num_screen_layers = groups
            .iter()
            .filter(|g| !g.quads.is_empty() || g.filter.is_some())
            .filter_map(|g| g.screen_layer)
            .chain(screen_composites.iter().map(|c| c.layer))
            .map(|l| l as usize + 1)
            .max()
            .unwrap_or(0);
        // All shared-element morphs render in one dedicated phase between the
        // screen layers and the overlays; 0 or 1 phases total.
        let has_shared_phase = groups
            .iter()
            .filter(|g| kept_quads(g).next().is_some() || g.filter.is_some())
            .any(|g| g.shared_element);
        let num_shared_phases = usize::from(has_shared_phase);

        // Z-band cuts, per phase: the text z values some quad in the same
        // phase rises above. Each cut splits its phase so text renders at its
        // z position among the quads (quad band k → text band k → quad band
        // k + 1) — how a lifted quad or filter layer paints *over* lower-z
        // text. All empty in the common case of nothing lifted above text:
        // every phase keeps the exact structure this path always had.
        let container_z: Vec<f32> = scroll_containers.iter().map(|sc| sc.z).collect();
        #[cfg(feature = "text")]
        let phase_cuts = compute_phase_cuts(
            &self.state.queued_text,
            groups,
            &container_z,
            num_screen_layers,
            has_shared_phase,
            overlays,
        );
        #[cfg(not(feature = "text"))]
        let phase_cuts = PhaseCuts {
            main: crate::compositor::z_band::compute_cuts(
                container_z.iter().copied(),
                groups
                    .iter()
                    .filter(|g| is_main_phase_group(g))
                    .flat_map(|g| kept_quads(g).map(|q| q.position[2])),
            ),
            screen: Vec::new(),
            shared: Vec::new(),
            overlay: Vec::new(),
            scroll: std::collections::HashMap::new(),
        };

        // Pre-convert all Quads to QuadInstances (registers materials)
        #[allow(clippy::type_complexity)]
        let mut converted_groups: Vec<(
            Option<[f32; 4]>,
            Vec<crate::layout::ClipRegion>,
            Option<crate::layout::AlphaMaskRegion>,
            Option<usize>,
            Option<u8>,
            bool,
            Vec<crate::backend::buffers::QuadInstance>,
            Option<String>,
            Option<FilterLayer>,
            Option<crate::layout::IsolatedLayer>,
        )> = Vec::with_capacity(groups.len());
        let texture_stamp = |id| {
            textures.map_or(crate::backend::textures::TextureStamp::None, |t| {
                t.texture_stamp(id)
            })
        };
        let max_texture_dim = self
            .state
            .stored_device
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?
            .limits()
            .max_texture_dimension_2d;
        let layer_cache_budget = self.layer_cache_budget();
        for group in groups {
            let mut instances = self.convert_quads(&group.quads);

            // Set per-instance clip_rect for fragment-shader clipping.
            // This replaces hardware scissor rects which depend on knowing
            // the actual render target size (unreliable on macOS during resize).
            //
            // Alpha-mask, filter and isolated groups clip nothing (NO_CLIP):
            // the alpha-mask RTT path applies its own scissor rects, and the
            // filter arm renders the subtree unclipped and applies the
            // inherited ancestor clip at the composite ("filter first,
            // ancestor clip second"). Screen-space clips would otherwise work
            // in those RTTs too — the shader maps clip_position back to
            // content space via viewport_offset before testing.
            let scale = self.state.scale_factor;
            let phys_clip = if group.alpha_mask.is_some()
                || group.filter.is_some()
                || group.isolated_layer.is_some()
            {
                crate::backend::buffers::NO_CLIP
            } else {
                crate::backend::buffers::physical_clip(group.clip_rect, scale)
            };
            for inst in &mut instances {
                inst.clip_rect = phys_clip;
            }
            let filter = FilterLayer::plan(
                group,
                scale,
                self.state.physical_size,
                max_texture_dim,
                layer_cache_budget,
                texture_stamp,
            );

            // Overlay-layer quads leave a group that draws straight into the
            // scene, as a piece of their own in the layer-overlay phase that
            // keeps the group's clip.
            let lifted = if releases_layer_overlay(group) {
                let (lifted, kept): (Vec<_>, Vec<_>) = instances
                    .into_iter()
                    .partition(|inst| inst.render_layer() == RenderLayer::Overlay);
                instances = kept;
                lifted
            } else {
                Vec::new()
            };
            let lifted_piece =
                (!lifted.is_empty()).then(|| (lifted, overlays.layer_index(), false));
            let pieces = std::iter::once((instances, group.overlay_index, group.shared_element))
                .chain(lifted_piece);

            for (instances, overlay_index, shared_element) in pieces {
                // A group whose quads straddle one of its phase's z-band cuts
                // is split into one group per band so text can interleave
                // between the pieces. Isolation groups (filter / alpha-mask)
                // composite atomically at their stacking position and are
                // never split.
                let cuts = phase_cuts.for_group(
                    overlay_index,
                    group.screen_layer,
                    shared_element,
                    group.scroll_container_key.as_deref(),
                );
                let bandable = !cuts.is_empty()
                    && group.filter.is_none()
                    && group.alpha_mask.is_none()
                    && group.isolated_layer.is_none();
                let straddles_cut = bandable
                    && instances.windows(2).any(|w| {
                        crate::compositor::z_band::band_of(cuts, w[0].position[2])
                            != crate::compositor::z_band::band_of(cuts, w[1].position[2])
                    });

                if straddles_cut {
                    // Bucket by band, preserving relative order within each
                    // band (instances arrive z-ascending from the scene walk,
                    // so this is a split into contiguous runs; for unsorted
                    // callers it is a stable partition — band order *is* the
                    // fix's contract).
                    let mut buckets: std::collections::BTreeMap<
                        u32,
                        Vec<crate::backend::buffers::QuadInstance>,
                    > = std::collections::BTreeMap::new();
                    for inst in instances {
                        buckets
                            .entry(crate::compositor::z_band::band_of(cuts, inst.position[2]))
                            .or_default()
                            .push(inst);
                    }
                    for (_band, band_instances) in buckets {
                        converted_groups.push((
                            group.clip_rect,
                            group.clip_shapes.clone(),
                            group.alpha_mask.clone(),
                            overlay_index,
                            group.screen_layer,
                            shared_element,
                            band_instances,
                            group.scroll_container_key.clone(),
                            filter.clone(),
                            group.isolated_layer.clone(),
                        ));
                    }
                } else {
                    converted_groups.push((
                        group.clip_rect,
                        group.clip_shapes.clone(),
                        group.alpha_mask.clone(),
                        overlay_index,
                        group.screen_layer,
                        shared_element,
                        instances,
                        group.scroll_container_key.clone(),
                        filter.clone(),
                        group.isolated_layer.clone(),
                    ));
                }
            }
        }

        // Build clip shape quads and convert them too (so materials/polygons are
        // registered). Walk `converted_groups`, not `groups`: the range-building
        // loop below consumes these instances with a per-group cursor, and a
        // z-band split duplicates its group's clip shapes — one stencil write
        // per split piece — so the two walks must see the same group sequence.
        let mut clip_shape_instances: Vec<crate::backend::buffers::QuadInstance> = Vec::new();
        if needs_stencil {
            for (_, clip_shapes, ..) in &converted_groups {
                for region in clip_shapes {
                    let clip_quad = Quad {
                        position: [region.bounds[0], region.bounds[1], 0.5],
                        size: [region.bounds[2], region.bounds[3]],
                        style: Style::new()
                            .background(Color::WHITE)
                            .with_corner_radii_px(region.corner_radii)
                            .shape(region.shape.clone()),
                        render_layer: Default::default(),
                        camera: None,
                    };
                    let insts = self.convert_quads(&[clip_quad]);
                    clip_shape_instances.extend(insts);
                }
            }
        }

        // Sync materials, gradients, and polygons to GPU (registered during convert_quads)
        // Note: style sync is deferred until after quad upload populates the style buffer
        {
            let device = self
                .state
                .stored_device
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let queue = self
                .state
                .stored_queue
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            if let Some(resources) = self.resources.as_mut() {
                resources.sync_tables(device, queue, false)?;

                // Lazily create stencil pipeline variants
                if needs_stencil {
                    if resources.sdf_stencil_write.is_none() {
                        resources.sdf_stencil_write = Some(
                            resources
                                .sdf_pipeline
                                .create_stencil_variant(device, StencilMode::write(1)),
                        );
                    }
                    if resources.sdf_stencil_test.is_none() {
                        resources.sdf_stencil_test = Some(
                            resources
                                .sdf_pipeline
                                .create_stencil_variant(device, StencilMode::test_equal(1)),
                        );
                    }

                    // Ensure stencil buffer exists at exact physical size
                    // (render_targets.ensure_depth_stencil sizes it to the scene target)
                    let (phys_w, phys_h) = self.state.physical_size;
                    let needs_recreate = match &resources.clip_stencil_buffer {
                        Some(ds) => ds.width != phys_w || ds.height != phys_h,
                        None => true,
                    };
                    if needs_recreate
                        && let Ok(buf) = crate::backend::render_targets::DepthStencilBuffer::new(
                            device,
                            phys_w,
                            phys_h,
                            DepthStencilMode::StencilOnly,
                            Some("Clip Shape Stencil Buffer"),
                        )
                    {
                        resources.clip_stencil_buffer = Some(buf);
                    }
                }
            }
        }

        let queue_arc = self
            .state
            .stored_queue
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        let queue = &queue_arc;

        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Each transition screen fitted to the device: one longer than the
        // largest texture renders only what shows of it this frame.
        let mut screens_cut_short = 0;
        let fitted_screens: Vec<ScreenComposite> = screen_composites
            .iter()
            .filter_map(|composite| {
                let (fitted, cut_short) = composite.fitted_to_device(
                    scale,
                    max_texture_dim,
                    [width as f32 / scale, height as f32 / scale],
                )?;
                screens_cut_short += usize::from(cut_short);
                Some(fitted)
            })
            .collect();
        self.note_dropped(
            crate::compositor::Dropped::OverDeviceLimit,
            screens_cut_short,
        );
        let screen_composites = fitted_screens.as_slice();

        // Render the entire clipped path into a primary scene render target
        // instead of the caller's `target` parameter, then blit scene → target
        // as the final step (see the end of this function).
        //
        // Why a separate target instead of `render_targets.scene`: this one
        // takes the destination's size and format, where `render_targets`
        // follows `Compositor::resize`, so the final scene→target copy is a
        // verbatim pixel-for-pixel write.
        //
        // The clipped scene target is allocated lazily (first call) and
        // recreated when the physical size changes. Same lifecycle as
        // `clip_stencil_buffer` immediately above.
        let scene_view = {
            let device_arc = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            self.ensure_persistent_scene_target(&device_arc, width, height)?
        };

        // Compute global max_z across all groups for consistent normalization.
        // Queued glyphs participate in the same depth range as quads: text may
        // legitimately sit above every quad in the frame (a label over the top
        // panel), and normalizing against a quad-only max would push its depth
        // past the far plane and silently clip it. The auto-backdrop path folds
        // text into max_z the same way (`SortedRenderData::from_items`).
        let max_z = converted_groups
            .iter()
            .flat_map(|(_, _, _, _, _, _, instances, _, _, _)| {
                instances.iter().map(|q| q.position[2])
            })
            .fold(1.0_f32, |acc, z| acc.max(z));
        #[cfg(feature = "text")]
        let max_z = self
            .state
            .queued_text
            .iter()
            .map(|t| t.z_index)
            .fold(max_z, f32::max);

        // Store global max_z so text rendering normalizes z-values against the same
        // range as quads, preventing overlay text from using a disconnected z-scale.
        self.state.current_max_z = Some(max_z);

        // =========================================================================
        // Pre-accumulate ALL instances before any render passes
        // =========================================================================
        self.state.scaled_quad_buffer.clear();

        let mut group_ranges: Vec<ClippedGroupRange> = Vec::with_capacity(converted_groups.len());

        // First, accumulate clip shape instances (stencil write quads)
        let mut clip_shape_offset = 0usize;
        // Consume `converted_groups` by value (its last use): the group
        // metadata is moved into each `ClippedGroupRange` rather than cloned a
        // second time. The earlier stencil and max_z passes borrowed it above.
        for (
            clip_rect,
            clip_shapes,
            alpha_mask,
            overlay_index,
            screen_layer,
            shared_element,
            instances,
            scroll_key,
            filter,
            isolated_layer,
        ) in converted_groups
        {
            // Skip truly-empty groups — but a filtered group with no quads of its
            // own is not empty: it may carry text routed into its layer RTT (a
            // standalone blurred label), so it still needs a group range for the
            // filter arm to render and composite.
            // …and neither is an isolated layer holding only text (a hero
            // whose flying content is a bare label).
            if instances.is_empty() && filter.is_none() && isolated_layer.is_none() {
                // Its stencil writes were built all the same (that walk sees
                // every group); step past them so the next group's line up.
                clip_shape_offset += clip_shapes.len();
                continue;
            }

            let stencil_start = self.state.scaled_quad_buffer.len() as u32;
            let has_stencil = !clip_shapes.is_empty();

            let stencil_count = if has_stencil {
                // Add clip shape instances for stencil write
                for _ in clip_shapes {
                    if clip_shape_offset < clip_shape_instances.len() {
                        let q = &clip_shape_instances[clip_shape_offset];
                        let mut scaled = if needs_scaling { q.scaled(scale) } else { *q };
                        scaled.position[2] = 0.5;
                        self.state.scaled_quad_buffer.push(scaled);
                        clip_shape_offset += 1;
                    }
                }
                self.state.scaled_quad_buffer.len() as u32 - stencil_start
            } else {
                0
            };

            // Walk instances (already z-sorted by view_tree_scene.rs) and build
            // strata, splitting at backdrop-quad z-boundaries. Each backdrop
            // quad creates a boundary: the content before it closes into a
            // stratum (which gets the backdrop's region), and the backdrop
            // quad starts the next stratum (so its SDF draws on top of the
            // composite). Multiple backdrops at the same z merge into one
            // boundary. The boundary math lives in `compute_stratum_boundaries`;
            // here we classify each quad (pass 1), compute the boundaries, then
            // build the regions each stratum references (pass 2).
            let group_start = self.state.scaled_quad_buffer.len() as u32;

            let resources_ref = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let material = |id| resources_ref.materials.get(id);
            let drawn = with_fallbacks(
                &instances,
                material,
                self.state.backdrop_config,
                self.state.preferences,
            );

            // Pass 1: classify each quad, z-normalize, and push it to the
            // shared buffer. `infos` is index-parallel to `drawn`.
            let mut infos: Vec<QuadBackdropInfo> = Vec::with_capacity(drawn.len());
            for q in drawn.iter() {
                let mut scaled = if needs_scaling { q.scaled(scale) } else { *q };
                scaled.position[2] = if max_z > 0.0 {
                    (q.position[2] / max_z) * 0.999 + 0.0005
                } else {
                    0.5
                };

                let is_backdrop = BackdropNeed::of(
                    q,
                    material(q.material_id),
                    self.state.backdrop_config,
                    self.state.preferences,
                ) == BackdropNeed::Composite;

                infos.push(QuadBackdropInfo {
                    is_backdrop,
                    original_z: q.position[2],
                });
                self.state.scaled_quad_buffer.push(scaled);
            }

            // Pass 2: build each stratum's regions from its source quads and
            // lift the local boundary offsets into global buffer positions.
            // Regions are built from the un-scaled quads — see
            // `build_backdrop_region` for why.
            let raw_strata = compute_stratum_boundaries(&infos);
            let mut strata = Vec::<Stratum>::with_capacity(raw_strata.len());
            for raw in raw_strata {
                let backdrop_regions = raw
                    .region_sources
                    .iter()
                    .filter_map(|&idx| drawn.get(idx as usize))
                    .map(|q| {
                        build_backdrop_region(
                            q,
                            resources_ref.materials.get(q.material_id),
                            self.state.backdrop_config,
                        )
                    })
                    .collect();
                strata.push(Stratum {
                    start: group_start + raw.start,
                    count: raw.count,
                    backdrop_regions,
                    region_indices: Vec::new(),
                });
            }

            // The group's z-band within its phase. Split plain groups are
            // single-band by construction; isolation groups take their
            // minimum content z (they composite atomically at their stacking
            // position). A quad-less filter group (a standalone blurred
            // label) has no content z of its own and stays in band 0, where
            // the unbanded renderer drew it.
            let z_band = {
                let cuts = phase_cuts.for_group(
                    overlay_index,
                    screen_layer,
                    shared_element,
                    scroll_key.as_deref(),
                );
                let min_z = instances
                    .iter()
                    .map(|q| q.position[2])
                    .fold(f32::INFINITY, f32::min);
                if !cuts.is_empty() && min_z.is_finite() {
                    crate::compositor::z_band::band_of(cuts, min_z)
                } else {
                    0
                }
            };

            // A layer that blurs what lies behind it depends on the scene as
            // well as its own content, which the cache key fingerprints alone;
            // a hit would replay a stale backdrop. Such layers re-render every
            // frame, like every other backdrop surface.
            let has_backdrop = strata.iter().any(|s| !s.backdrop_regions.is_empty());
            let filter = filter.map(|layer| FilterLayer {
                cache_key: layer.cache_key.filter(|_| !has_backdrop),
                ..layer
            });

            group_ranges.push(ClippedGroupRange {
                clip_rect,
                has_stencil,
                has_alpha_mask: alpha_mask.is_some(),
                alpha_mask,
                filter,
                stencil_start,
                stencil_count,
                strata,
                overlay_index,
                screen_layer,
                shared_element,
                isolated_layer,
                scroll_container_key: scroll_key,
                z_band,
                // Filled by the filtered-text phase below (matched to this group
                // by filter identity); empty for non-filtered groups.
                #[cfg(feature = "text")]
                filter_text: Vec::new(),
                // Filled by the isolated-layer text phase below, matched to
                // this group by layer identity.
                #[cfg(feature = "text")]
                layer_text: Vec::new(),
            });
        }

        // Scroll containers whose groups carry a backdrop blur bypass the
        // scroll RTT and render directly into `scene_view` at their paint slot:
        // a scroll container is not a CSS backdrop root, and baking the scene
        // behind it into a cached RTT would smear as it scrolls or the scene
        // changes. Because direct-to-scene skips the Phase 0c blit that clips
        // overscanned content back to the viewport, intersect each group's clip
        // rect and its quad instances' clip_rect with `ScrollContainerInfo::clip`
        // before compact upload below.
        let direct_scroll_keys: std::collections::HashSet<String> = group_ranges
            .iter()
            .filter(|gr| gr.has_backdrop())
            .filter_map(|gr| gr.scroll_container_key.clone())
            .collect();
        if !direct_scroll_keys.is_empty() {
            for gr in &mut group_ranges {
                let Some(key) = gr.scroll_container_key.as_deref() else {
                    continue;
                };
                if !direct_scroll_keys.contains(key) {
                    continue;
                }
                let Some(sc) = scroll_containers.iter().find(|sc| sc.key == key) else {
                    continue;
                };
                let clipped = super::intersect_logical_clip(gr.clip_rect, sc.clip);
                gr.clip_rect = Some(clipped);
                if !gr.has_alpha_mask && gr.filter.is_none() && gr.isolated_layer.is_none() {
                    let phys_clip = crate::backend::buffers::physical_clip(Some(clipped), scale);
                    for stratum in &gr.strata {
                        let start = stratum.start as usize;
                        let end = (start + stratum.count as usize)
                            .min(self.state.scaled_quad_buffer.len());
                        for inst in &mut self.state.scaled_quad_buffer[start..end] {
                            inst.clip_rect = phys_clip;
                        }
                    }
                }
            }
        }

        // Every layer of one sum must render in the same band. The bands are
        // drawn in separate passes over `group_ranges`, and the accumulation
        // buffer a sum blends into lives inside one such pass — layers split
        // across bands would each composite alone, silently degrading the sum
        // back to source-over. Their z values genuinely differ (a morph
        // stacks `to` beneath `from`), so a text cut between them is possible;
        // the sum composites atomically anyway, so the whole of it belongs at
        // its lowest layer's band.
        {
            let mut band_of_sum: std::collections::HashMap<u64, u32> =
                std::collections::HashMap::new();
            for gr in &group_ranges {
                if let Some(layer) = gr.isolated_layer.as_ref() {
                    band_of_sum
                        .entry(layer.sum)
                        .and_modify(|b| *b = (*b).min(gr.z_band))
                        .or_insert(gr.z_band);
                }
            }
            for gr in &mut group_ranges {
                if let Some(band) = gr
                    .isolated_layer
                    .as_ref()
                    .and_then(|layer| band_of_sum.get(&layer.sum))
                {
                    gr.z_band = *band;
                }
            }
        }

        // Generate text decoration quads (span backgrounds under text;
        // underlines, strikethroughs, selections, and carets over text).
        let under_quad_start: u32;
        let under_quad_count: u32;
        let edit_quad_start: u32;
        let edit_quad_count: u32;
        #[cfg(feature = "text")]
        {
            let text_items = std::mem::take(&mut self.state.queued_text);
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let decos = crate::compositor::render::text_helpers::generate_text_decoration_quads(
                &mut self.state,
                resources,
                &text_items,
                scale,
                true,
            );
            self.state.queued_text = text_items;
            // Update max_z to include decoration z-values so normalization
            // keeps them within [0, 1] NDC range.
            let max_z = decos
                .under_text
                .iter()
                .chain(decos.over_text.iter())
                .map(|q| q.position[2])
                .fold(max_z, f32::max);
            self.state.current_max_z = Some(max_z);

            let push_decos =
                |quads: &[crate::backend::buffers::QuadInstance],
                 buf: &mut Vec<crate::backend::buffers::QuadInstance>| {
                    let start = buf.len() as u32;
                    for q in quads {
                        let mut scaled = if needs_scaling { q.scaled(scale) } else { *q };
                        scaled.position[2] = if max_z > 0.0 {
                            (q.position[2] / max_z).clamp(0.0, 1.0) * 0.999 + 0.0005
                        } else {
                            0.5
                        };
                        buf.push(scaled);
                    }
                    let count = buf.len() as u32 - start;
                    (start, count)
                };

            (under_quad_start, under_quad_count) =
                push_decos(&decos.under_text, &mut self.state.scaled_quad_buffer);
            (edit_quad_start, edit_quad_count) =
                push_decos(&decos.over_text, &mut self.state.scaled_quad_buffer);
        }
        #[cfg(not(feature = "text"))]
        {
            under_quad_start = 0;
            under_quad_count = 0;
            edit_quad_start = 0;
            edit_quad_count = 0;
        }

        // Convert QuadInstances to CompactInstances + populate style buffer
        {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            self.state.compact_instance_buffer.clear();
            self.state.compact_instance_buffer.extend(
                self.state
                    .scaled_quad_buffer
                    .iter()
                    .map(|q| resources.styles.compact(q)),
            );
        }

        // Upload compact instances and sync styles to GPU
        {
            let device = self
                .state
                .stored_device
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            if !self.state.compact_instance_buffer.is_empty() {
                trace_quad_upload(
                    &self.state.scaled_quad_buffer,
                    group_ranges.len() as u32,
                    "background",
                );
                // `upload` auto-grows to fit a high instance count (e.g. when an
                // overlay opens and the compact buffer briefly exceeds the
                // previous high-water mark). Reallocation is safe to ignore:
                // background_buffer is bound via `.slice()` fresh each frame.
                let (_count, stats, _sync) = resources.background_buffer.upload_delta(
                    device,
                    queue,
                    &self.state.compact_instance_buffer,
                );
                self.state.delta_tracker.stats = stats;
            }

            // Sync styles to GPU after quad upload populated them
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
                        resources.gradients.stops_gpu_buffer(),
                        resources.polygons.gpu_buffer(),
                        resources.styles.gpu_buffer(),
                        resources.materials.shadow_gpu_buffer(),
                    );
            }
        }

        // Prepare frame uniforms (steps cursor smoothing at most once per frame timestamp).
        let frame_uniforms = self.frame_uniforms([width as f32, height as f32], time, cursor);
        let device = self
            .state
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let frame_bind_group =
            resources
                .sdf_pipeline
                .create_frame_bind_group(&device, &frame_uniforms, None);

        // =========================================================================
        // Scroll content-layer RTT geometry
        // =========================================================================
        // Each cached scroll container renders into a texture sized to its
        // *clip rect* (not the window), positioned via the frame uniforms'
        // viewport_offset. The texture origin snaps to whole physical pixels
        // so RTT texels stay aligned with window texels — the Phase 0c blit
        // then resamples exactly as the old full-window texture did, keeping
        // fractional-DPI clip rects pixel-identical.
        //
        // Each texture is first fitted to the device (`fit_to_device`). The
        // geometry here, the coverage each render records and the blit all
        // read the fitted containers, so they agree on what a texture holds.
        // A container cut to what shows, or holding cursor/time-reactive
        // materials, is recorded as not reusable so subsequent cursor/time
        // frames re-render its RTT instead of serving a frozen snapshot.
        let unfitted_scroll_containers = scroll_containers;
        let fitted_scroll: Vec<crate::compositor::content_layer::FittedContainer> =
            scroll_containers
                .iter()
                .map(|sc| {
                    crate::compositor::content_layer::fit_to_device(
                        sc,
                        scale,
                        max_texture_dim,
                        [width as f32 / scale, height as f32 / scale],
                    )
                })
                .collect();
        let mut single_use_scroll: std::collections::HashSet<String> = fitted_scroll
            .iter()
            .filter(|fitted| !fitted.reusable)
            .map(|fitted| fitted.info.key.clone())
            .collect();
        for gr in &group_ranges {
            let Some(key) = gr.scroll_container_key.as_deref() else {
                continue;
            };
            if single_use_scroll.contains(key) {
                continue;
            }
            let start = gr.content_start() as usize;
            let end =
                (start + gr.content_count() as usize).min(self.state.scaled_quad_buffer.len());
            let has_dynamic_material =
                self.state.scaled_quad_buffer[start..end]
                    .iter()
                    .any(|inst| {
                        inst.material_id != 0
                            && resources
                                .materials
                                .get(inst.material_id)
                                .is_some_and(|m| m.is_cursor_reactive() || m.is_time_animated())
                    });
            if has_dynamic_material {
                single_use_scroll.insert(key.to_string());
            }
        }
        let fitted_scroll_infos: Vec<crate::layout::ScrollContainerInfo> = fitted_scroll
            .into_iter()
            .map(|fitted| fitted.info)
            .collect();
        let scroll_containers = fitted_scroll_infos.as_slice();

        // key → (texture origin in physical px, texture size in px).
        // Backdrop-bearing containers (`direct_scroll_keys`) are omitted so
        // their backdrop regions stay in window space and sample `scene_view`.
        let scroll_rtt_geometry: std::collections::HashMap<String, ([f32; 2], (u32, u32))> = {
            let mut geometry = std::collections::HashMap::new();
            for sc in scroll_containers {
                if direct_scroll_keys.contains(&sc.key) {
                    continue;
                }
                // The texture covers the *coverage window*: the clip rect
                // grown by the overscan margins on each side.
                let [cx, cy, cw, ch] = sc.bounds;
                let [ml, mt, mr, mb] = sc.overscan;
                let (ex, ey) = (cx - ml, cy - mt);
                let (ew, eh) = (cw + ml + mr, ch + mt + mb);
                let ox = (ex * scale).floor();
                let oy = (ey * scale).floor();
                let tw = (((ex + ew) * scale).ceil() - ox).max(1.0) as u32;
                let th = (((ey + eh) * scale).ceil() - oy).max(1.0) as u32;
                geometry.insert(sc.key.clone(), ([ox, oy], (tw, th)));
            }
            geometry
        };

        // Each screen of a transition renders into a target covering its
        // laid-out extent, in the screen's own coordinates. Physical-pixel
        // aligned like the scroll geometry above, so target texels stay
        // aligned with window texels through the composite.
        let screen_rtt_geometry: std::collections::HashMap<u8, ([f32; 2], (u32, u32))> =
            screen_composites
                .iter()
                .map(|sc| {
                    let ox = (sc.bounds[0] * scale).floor();
                    let oy = (sc.bounds[1] * scale).floor();
                    let tw = (((sc.bounds[0] + sc.bounds[2]) * scale).ceil() - ox).max(1.0) as u32;
                    let th = (((sc.bounds[1] + sc.bounds[3]) * scale).ceil() - oy).max(1.0) as u32;
                    (sc.layer, ([ox, oy], (tw, th)))
                })
                .collect();

        // Which screens already have a rendered image. Decided once, here,
        // because two things downstream must agree about it: the backdrop
        // region budget just below, and the render loop much further down. A
        // screen serving from cache runs no passes, so its backdrop regions
        // must not reserve capacity that a live region is then truncated for.
        let screen_snapshot_hits: std::collections::HashMap<
            u8,
            std::sync::Arc<crate::compositor::resources::ViewTreeTarget>,
        > = screen_composites
            .iter()
            .filter(|composite| composite.cacheable)
            .filter_map(|composite| {
                let (_, physical_size) = screen_rtt_geometry.get(&composite.layer).copied()?;
                let key = crate::compositor::screen_snapshot::SnapshotKey {
                    content: composite.content_key,
                    physical_size,
                };
                let target = self.screen_snapshots.get(composite.layer, key)?;
                Some((composite.layer, std::sync::Arc::clone(target)))
            })
            .collect();
        for gr in &mut group_ranges {
            if let Some(layer) = gr.screen_layer
                && screen_snapshot_hits.contains_key(&layer)
            {
                for stratum in &mut gr.strata {
                    stratum.backdrop_regions.clear();
                }
            }
        }

        // Backdrop regions inside a subtree that renders into its own target
        // blur and composite within that target, whose space is the subtree's
        // own — shift them from window space into it up front, so the uniform
        // prep below, the blur source UVs, and the composite geometry all
        // agree.
        for gr in &mut group_ranges {
            let origin = gr
                .scroll_container_key
                .as_deref()
                .and_then(|k| scroll_rtt_geometry.get(k))
                .or_else(|| {
                    gr.screen_layer
                        .and_then(|layer| screen_rtt_geometry.get(&layer))
                })
                .map(|(origin, _)| *origin);
            if let Some([ox, oy]) = origin {
                for stratum in &mut gr.strata {
                    for region in &mut stratum.backdrop_regions {
                        region.rect[0] -= ox / scale;
                        region.rect[1] -= oy / scale;
                    }
                }
            }
        }

        // =========================================================================
        // Upfront backdrop uniform preparation — one call per frame
        // =========================================================================
        // Collect all backdrop regions across all group_ranges / strata in
        // document order, build MaterialUniforms for each, and call
        // prepare_region_uniforms exactly once. The returned RegionIndex values
        // are distributed back to the strata in the same order.
        //
        // Why upfront: prepare_region_uniforms resets the dynamic uniform buffer
        // on every call (queue.write_buffer is immediate but render passes are
        // deferred). Calling it more than once per frame would invalidate earlier
        // sub-passes' indices.
        // Fit the blur pool to this frame's regions before their placement is
        // baked into the material uniforms below.
        {
            let frame_regions: Vec<_> = group_ranges
                .iter()
                .flat_map(|gr| gr.strata.iter())
                .flat_map(|s| s.backdrop_regions.iter().cloned())
                .collect();
            if !frame_regions.is_empty()
                && let Some(device) = self.state.stored_device.clone()
                && let Some(queue) = self.state.stored_queue.clone()
            {
                self.ensure_backdrop_pipelines(&device, &queue, &frame_regions)?;
                if let Some(resources) = self.resources.as_mut()
                    && crate::compositor::render::backdrop_subpass::prepare_pool_for_regions(
                        resources,
                        &device,
                        &frame_regions,
                        self.state.backdrop_config.capture_scale,
                        self.state.physical_size,
                    )?
                {
                    self.state.blur_cache.clear();
                }
            }
        }

        // Count total backdrop regions before borrowing resources.
        let requested_backdrop_regions: usize = group_ranges
            .iter()
            .flat_map(|gr| gr.strata.iter())
            .map(|s| s.backdrop_regions.len())
            .sum();

        // Trim the region list down to what this frame can blur. Dropping the
        // tail — rather than failing the frame — leaves those quads untouched:
        // `compute_stratum_boundaries` renders a backdrop quad's own SDF in the
        // stratum *after* its composite, so a dropped region keeps its shape,
        // border, and surface lighting and loses only the blur. The strata are
        // in document order, so the trim falls on the topmost regions.
        let region_capacity = self
            .resources
            .as_ref()
            .map_or(0, |r| r.backdrop_region_capacity());
        let total_backdrop_regions = self
            .state
            .budget_backdrop_regions(requested_backdrop_regions, region_capacity);

        if total_backdrop_regions < requested_backdrop_regions {
            let mut remaining = total_backdrop_regions;
            for stratum in group_ranges.iter_mut().flat_map(|gr| gr.strata.iter_mut()) {
                let keep = stratum.backdrop_regions.len().min(remaining);
                stratum.backdrop_regions.truncate(keep);
                remaining -= keep;
            }
        }

        {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            if let Some(ref material_pipeline) = resources.material_pipeline
                && let Ok(placement) =
                    crate::compositor::render::backdrop_subpass::slot_placement(resources, scale)
                && total_backdrop_regions > 0
            {
                let (source_w, source_h) = self.state.physical_size;

                let uniforms: Vec<_> = group_ranges.iter()
                        .flat_map(|gr| {
                            // Regions inside a scroll or screen subtree were
                            // shifted into that subtree's target space above;
                            // their source is that target, so UV/scissor math
                            // must use its dimensions, and anything compositing
                            // into a further offscreen layer must be placed
                            // relative to its origin.
                            let layer_geometry = gr
                                .scroll_container_key
                                .as_deref()
                                .and_then(|k| scroll_rtt_geometry.get(k))
                                .or_else(|| {
                                    gr.screen_layer
                                        .and_then(|layer| screen_rtt_geometry.get(&layer))
                                })
                                .copied();
                            let group_source_dims = layer_geometry
                                .map(|(_, dims)| dims)
                                .unwrap_or((source_w, source_h));
                            let blend_space = self.blend_space();
                            // Regions compositing into an offscreen layer take
                            // its pixel space — the transform that layer's
                            // sub-pass target carries. A filtered group's
                            // regions composite into its layer RTT even when an
                            // ancestor alpha mask is inherited: the filter arm
                            // applies that clip at the composite, after the
                            // chain. Inside a scroll or screen subtree the
                            // filter arm drops backdrops (it has no blur
                            // sub-pass yet), while an alpha mask's pool
                            // texture is placed in the subtree's space,
                            // exactly as its masked blit is.
                            let rtt_transform = match (&gr.filter, &gr.alpha_mask, layer_geometry) {
                                (Some(filter), _, None) => Some(filter.target),
                                (Some(_), _, Some(_)) => None,
                                (None, Some(mask), None) => {
                                    let window = crate::compositor::render::backdrop_subpass::MaskWindow::new(
                                        mask.bounds,
                                        scale,
                                        [0.0, 0.0, source_w as f32, source_h as f32],
                                    );
                                    Some(crate::compositor::render::backdrop_subpass::RttCoordinateTransform::alpha_mask_pool(&window, max_texture_dim))
                                }
                                (None, Some(mask), Some((layer_origin, (layer_w, layer_h)))) => {
                                    let window = crate::compositor::render::backdrop_subpass::MaskWindow::new(
                                        mask.bounds,
                                        scale,
                                        [
                                            layer_origin[0],
                                            layer_origin[1],
                                            layer_origin[0] + layer_w as f32,
                                            layer_origin[1] + layer_h as f32,
                                        ],
                                    );
                                    Some(
                                        crate::compositor::render::backdrop_subpass::RttCoordinateTransform::alpha_mask_pool(&window, max_texture_dim)
                                            .in_layer_space(layer_origin),
                                    )
                                }
                                (None, None, _) => None,
                            };
                            gr.strata.iter()
                                .flat_map(|s| s.backdrop_regions.iter())
                                .map(move |region| {
                                    crate::compositor::render::backdrop_subpass::build_material_uniforms(
                                        region, scale, group_source_dims, time,
                                        rtt_transform.as_ref(),
                                        placement,
                                        blend_space,
                                    )
                                })
                        })
                        .collect();

                // The trim above already fit `uniforms` to the pipeline's slots,
                // so this cannot exceed capacity; a residual error still yields
                // an unblurred frame rather than an aborted one.
                let indices = material_pipeline
                    .prepare_region_uniforms(queue, &uniforms)
                    .unwrap_or_else(|e| {
                        tracing::debug!(
                            requested = e.requested,
                            capacity = e.capacity,
                            "Backdrop region uniforms exceeded pipeline capacity after budgeting — \
                             rendering this frame without backdrop blur"
                        );
                        self.state
                            .fidelity
                            .note_dropped(crate::compositor::Dropped::BackdropBlur, e.requested);
                        Vec::new()
                    });

                // Distribute indices back to strata in the same order.
                let mut idx_iter = indices.into_iter();
                for stratum in group_ranges.iter_mut().flat_map(|gr| gr.strata.iter_mut()) {
                    let n = stratum.backdrop_regions.len();
                    stratum.region_indices = idx_iter.by_ref().take(n).collect();
                }
            }
        }

        // A region with no prepared uniform slot has no composite to run — the
        // budget trimmed it, or this compositor has no material pipeline at all.
        // Drop those regions so the backdrop sub-pass never sees a regions /
        // indices length mismatch (which it reports as a failed frame).
        for stratum in group_ranges.iter_mut().flat_map(|gr| gr.strata.iter_mut()) {
            stratum
                .backdrop_regions
                .truncate(stratum.region_indices.len());
        }

        // Clear values are linear-light at the API; the blend space decides
        // what the pass must write (a gamma target stores raw bytes, so dark
        // clears need encoding here).
        let wgpu_clear_color = clear_color.map(|color| {
            self.blend_space().clear_color(wgpu::Color {
                r: color.r as f64,
                g: color.g as f64,
                b: color.b as f64,
                a: color.a as f64,
            })
        });

        // =========================================================================
        // Phased rendering:
        //   main band 0 → text band 0 → main band 1 → text band 1 → … →
        //   screen layer 0 → its text → … → overlay 0 → its text → … →
        //   the layer-overlay phase (`RenderLayer::Overlay` content) → its text
        //
        // The non-clipped path interleaves quads and text by z-index via
        // SortedRenderData. The clipped path can't do that (needs per-group
        // scissor/stencil state), so we render in explicit phases to achieve
        // the same visual ordering. Within the main tree, z-band cuts (see
        // `z_band`) split the phase wherever a quad rises above a text z, so
        // lifted quads and filter layers paint over the text beneath them;
        // with no cuts the main tree is the classic single quads-then-text
        // pair. Each overlay's quads must occlude all previously-rendered
        // text, and each overlay's text renders on top of that overlay's
        // quads.
        //
        // Text instances are pre-accumulated into a single buffer and uploaded
        // once to avoid wgpu's staged write clobbering (multiple queue.write_buffer
        // calls to the same offset before submit would cause only the last write
        // to be visible to all render passes). Each phase draws its own sub-range.
        // =========================================================================

        let device = self
            .state
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;

        // Build the frame's text plan: partition queued text between phases,
        // accumulate glyph instances into the shared buffers, and upload them
        // once. Without the `text` feature the plan is empty and the phase
        // loops below run their quad passes unchanged.
        #[cfg(feature = "text")]
        let text_plan = self.accumulate_clipped_text(
            &queue_arc,
            scale,
            num_screen_layers,
            has_shared_phase,
            overlays,
            &phase_cuts,
            &direct_scroll_keys,
            unfitted_scroll_containers,
            &mut group_ranges,
        )?;
        #[cfg(not(feature = "text"))]
        let text_plan = ClippedTextPlan::empty(
            phase_cuts.main.len() + 1,
            num_screen_layers + num_shared_phases + num_overlays,
        );

        // =====================================================================
        // EXECUTE: Interleaved quad passes and text draw calls
        // =====================================================================

        // Collect scroll container keys from three sources:
        // 1. Quad groups with scroll_container_key (fresh content with background quads)
        // 2. scroll_containers from scene generation (always populated, even for
        //    text-only containers that have no background quads)
        // 3. Content layer cache (containers whose subtrees were skipped)
        //
        // Sorted by bounds area descending so outer (larger) containers are
        // rendered and blitted first. Inner containers blit on top, preventing
        // an outer container's opaque background from covering inner content.
        // Without deterministic ordering, HashSet iteration randomness causes
        // nested scroll containers to flicker.
        let scroll_keys: Vec<String> = {
            let mut keys: std::collections::HashSet<String> = group_ranges
                .iter()
                .filter_map(|gr| gr.scroll_container_key.clone())
                .collect();
            for sc in scroll_containers {
                keys.insert(sc.key.clone());
            }
            keys.extend(self.content_layer_cache.valid_keys(rebuild_counter));
            let mut sorted: Vec<String> = keys.into_iter().collect();
            sorted.sort_by(|a, b| {
                // The bounds as laid out: fitting can cut an outer container
                // below an inner one.
                let area = |key: &str| -> f32 {
                    unfitted_scroll_containers
                        .iter()
                        .find(|sc| sc.key == key)
                        .map(|sc| sc.bounds[2] * sc.bounds[3])
                        .unwrap_or(0.0)
                };
                area(b)
                    .partial_cmp(&area(a))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            sorted
        };

        // Allocate scroll container RTT targets up front. The actual rendering
        // happens AFTER the main tree (Phase 0b below) so that scroll-internal
        // backdrop quads can sample scene_tex with the main tree already drawn.
        // Allocation here is just texture acquisition — no GPU work yet.
        //
        // A scroll container has fresh content if it has fresh quad groups in
        // group_ranges OR fresh text in text_plan.scroll. Text-only containers
        // (e.g. label-heavy scroll views with no background quads) must also
        // trigger RTT rendering. If neither exists, the subtree was skipped and
        // the existing cached RTT is used as-is.
        let surface_format = self
            .state
            .surface_format
            .ok_or(CompositorError::NotInitialized)?;
        let mut scroll_rtt_targets: Vec<(
            String,
            std::sync::Arc<crate::compositor::resources::ViewTreeTarget>,
            [f32; 2],
        )> = Vec::new();
        for key in &scroll_keys {
            if direct_scroll_keys.contains(key) {
                continue;
            }
            let has_fresh_quads = group_ranges
                .iter()
                .any(|gr| gr.scroll_container_key.as_deref() == Some(key.as_str()));
            let has_fresh_text = text_plan.scroll.iter().any(|(k, _)| k == key);

            if has_fresh_quads || has_fresh_text {
                // Container-sized target: the texture covers exactly the
                // container's clip rect (see `scroll_rtt_geometry`); content
                // renders into it via viewport_offset. Fall back to the full
                // window when no geometry exists for the key this frame.
                let (origin, (tex_w, tex_h)) = scroll_rtt_geometry
                    .get(key.as_str())
                    .copied()
                    .unwrap_or(([0.0, 0.0], (width, height)));
                // Reuse the existing target texture when its size still
                // matches (avoids allocation churn during animations); a
                // resized container gets a fresh texture.
                let target = self
                    .content_layer_cache
                    .get(key)
                    .and_then(|entry| entry.target.clone())
                    .filter(|t| t.width == tex_w && t.height == tex_h);
                let target = match target {
                    Some(target) => target,
                    None => std::sync::Arc::new(
                        crate::compositor::resources::ViewTreeTarget::new(
                            &device,
                            surface_format,
                            tex_w,
                            tex_h,
                        )
                        .map_err(|e| CompositorError::RenderFailed(e.to_string()))?,
                    ),
                };
                scroll_rtt_targets.push((key.clone(), target, origin));
            }
            // No fresh content: subtree was skipped, cached RTT is still valid
        }

        // Log text cache stats for this frame (after all text accumulation, before rendering)
        #[cfg(feature = "text")]
        {
            let cache_stats = self.state.text_instance_cache.frame_stats();
            tracing::debug!(
                hits = cache_stats.hits,
                misses = cache_stats.misses,
                stale = cache_stats.stale_misses,
                new = cache_stats.misses - cache_stats.stale_misses,
                entries = cache_stats.entries,
                "text cache"
            );
        }

        // Resolve screen-transition RTT targets up front so damage planning and
        // rendering share the exact same screen target list, and all targets
        // stay alive until the last composite.
        if screen_composites.is_empty()
            && self.screen_snapshots.clear()
            && let Some(resources) = self.resources.as_ref()
        {
            resources.blit_pipeline.clear_bind_group_cache();
        }

        let mut allocated_any = false;
        let mut screen_targets = Vec::with_capacity(screen_composites.len());
        for composite in screen_composites {
            let Some((origin, (tex_w, tex_h))) = screen_rtt_geometry.get(&composite.layer).copied()
            else {
                continue;
            };
            let key = crate::compositor::screen_snapshot::SnapshotKey {
                content: composite.content_key,
                physical_size: (tex_w, tex_h),
            };
            let (target, rendered) = match screen_snapshot_hits.get(&composite.layer) {
                Some(target) => (std::sync::Arc::clone(target), true),
                None => {
                    allocated_any = true;
                    let target = crate::compositor::resources::ViewTreeTarget::new(
                        &device,
                        surface_format,
                        tex_w,
                        tex_h,
                    )
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                    (std::sync::Arc::new(target), false)
                }
            };
            screen_targets.push((composite, origin, (tex_w, tex_h), target, rendered, key));
        }
        if allocated_any && let Some(resources) = self.resources.as_ref() {
            resources.blit_pipeline.clear_bind_group_cache();
        }

        let damage_plan = self.plan_clipped_damage(
            wgpu_clear_color,
            &frame_uniforms,
            textures,
            &group_ranges,
            &text_plan,
            &phase_cuts,
            needs_stencil,
            under_quad_start,
            under_quad_count,
            edit_quad_start,
            edit_quad_count,
            &scroll_keys,
            scroll_containers,
            &scroll_rtt_targets,
            &direct_scroll_keys,
            &screen_targets,
            num_screen_layers,
            has_shared_phase,
            num_overlays,
        )?;

        let (draw_scene_passes, load_op, scene_scissor) = match wgpu_clear_color {
            Some(wgpu_clear) => {
                if damage_plan.scene_damage.is_empty() {
                    (false, wgpu::LoadOp::Load, None)
                } else if !damage_plan.scene_damage.is_full_viewport(width, height) {
                    if let Some(resources) = self.resources.as_ref() {
                        resources.blit_pipeline.encode_scissored_clear(
                            encoder,
                            &device,
                            &scene_view,
                            wgpu_clear,
                            damage_plan.scene_damage.rect_array(),
                            width,
                            height,
                        );
                    }
                    (true, wgpu::LoadOp::Load, Some(damage_plan.scene_damage))
                } else {
                    (true, wgpu::LoadOp::Clear(wgpu_clear), None)
                }
            }
            None => (true, wgpu::LoadOp::Load, None),
        };

        let text_scissor_rect = scene_scissor.and_then(|dmg| {
            if dmg.is_full_viewport(width, height) {
                None
            } else {
                Some(dmg.rect_array())
            }
        });
        let scene_backdrop_cache = ClippedBackdropCache {
            precomputed_hits: &damage_plan.cached_blur_slots,
            scene_item_cuts: &damage_plan.scene_item_cuts,
            scene_damage_scissor: scene_scissor,
        };
        let layer_backdrop_cache = ClippedBackdropCache {
            precomputed_hits: &damage_plan.cached_blur_slots,
            scene_item_cuts: &damage_plan.scene_item_cuts,
            scene_damage_scissor: None,
        };

        // A clean frame skips compositing scene groups, whose pixels already
        // sit in `clipped_scene_target`, so refresh live `LayerFilterCache`
        // slots for every visible filtered scene group to keep them pinned and
        // prevent `end_frame` from aging them out.
        if !draw_scene_passes {
            for gr in &group_ranges {
                if gr
                    .scroll_container_key
                    .as_deref()
                    .is_none_or(|k| direct_scroll_keys.contains(k))
                    && gr.screen_layer.is_none()
                    && gr.isolated_layer.is_none()
                    && let Some(fl) = gr.filter.as_ref()
                    && fl.region.opacity > crate::layout::FADE_OPACITY_MIN
                    && let Some(k) = fl.cache_key
                {
                    let (rtt_w, rtt_h) = fl.target.target_dims;
                    self.layer_filter_cache
                        .retain_if_cached(k, rtt_w, rtt_h, self.frame_number);
                }
            }
        }

        // Phase 0a: Render band-0 main tree quads into the scene texture.
        if draw_scene_passes {
            self.render_clipped_quad_groups(
                encoder,
                &scene_view,
                &group_ranges,
                load_op,
                &frame_bind_group,
                width,
                height,
                scale,
                &frame_uniforms,
                textures,
                needs_stencil,
                Some(scene_backdrop_cache),
                |gr| {
                    gr.overlay_index.is_none()
                        && gr.screen_layer.is_none()
                        && !gr.shared_element
                        && gr.scroll_container_key.is_none()
                        && gr.z_band == 0
                },
            )?;
        }

        // Phase 0b: Render each fresh scroll container into its own RTT.
        // Backdrop quads inside a scroll subtree sample scene_tex via
        // run_backdrop_sub_pass — that's why this happens after Phase 0a.
        for (key, target, origin) in &scroll_rtt_targets {
            let key_ref = key.clone();

            // Every pass into this RTT views content space through
            // (viewport_offset = texture origin, viewport_size = texture
            // size): instance data stays in window space, the vertex shader
            // translates, and the fragment clip test maps back.
            let rtt_frame_bind_group = {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let rtt_uniforms =
                    frame_uniforms.for_rtt([target.width as f32, target.height as f32], *origin);
                resources
                    .sdf_pipeline
                    .create_frame_bind_group(&device, &rtt_uniforms, None)
            };

            // The container's z-bands interleave its quads and text exactly
            // like the main phase: quad band k → text band k → quad band
            // k + 1. One band (the classic quads-then-text pair) when nothing
            // in the container is lifted above its text.
            let container_text_bands = text_plan
                .scroll
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, bands)| bands.as_slice())
                .unwrap_or(&[]);
            let num_container_bands = container_text_bands
                .len()
                .max(phase_cuts.scroll.get(key).map(|c| c.len() + 1).unwrap_or(1));

            // Tracks whether any pass has cleared the RTT yet: the first
            // content band clears, later bands load, and a band with no quads
            // (text-only container, or text-first band) clears explicitly so
            // text never lands on an uninitialized or stale texture.
            let mut rtt_cleared = false;
            for band in 0..num_container_bands {
                let band_marker = band as u32;
                let has_band_quads = group_ranges.iter().any(|gr| {
                    gr.scroll_container_key.as_deref() == Some(key_ref.as_str())
                        && gr.z_band == band_marker
                });

                if has_band_quads {
                    self.render_groups_to_layer_target(
                        encoder,
                        target,
                        |gr| {
                            gr.scroll_container_key.as_deref() == Some(key_ref.as_str())
                                && gr.z_band == band_marker
                        },
                        !rtt_cleared,
                        &group_ranges,
                        &rtt_frame_bind_group,
                        *origin,
                        needs_stencil,
                        textures,
                        &frame_uniforms,
                        scale,
                        Some(layer_backdrop_cache),
                    )?;
                    rtt_cleared = true;
                } else if !rtt_cleared {
                    let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Content Layer RTT Clear"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &target.view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    rtt_cleared = true;
                }

                // This band's text, into the same RTT. Vibrant text adapts to
                // the container's own content.
                #[cfg(feature = "text")]
                if let Some(band_text) = container_text_bands.get(band) {
                    self.draw_text_runs(
                        &device,
                        queue,
                        encoder,
                        &target.view,
                        band_text,
                        target.width,
                        target.height,
                        *origin,
                        None,
                    )?;
                }
            }

            let entry = self.content_layer_cache.get_or_create(key);
            entry.target = Some(std::sync::Arc::clone(target));
            // Record the offset this content was actually positioned with,
            // where the container sat, and the coverage margins rendered
            // around it — validity later compares them against the offset a
            // frame wants to show, and a served frame moves the texture's
            // edited text by them.
            let (rendered_offset, bounds_origin, coverage) = scroll_containers
                .iter()
                .find(|sc| sc.key == *key)
                .map(|sc| (sc.offset, (sc.bounds[0], sc.bounds[1]), sc.overscan))
                .unwrap_or(((0.0, 0.0), (0.0, 0.0), [0.0; 4]));
            entry.mark_rendered(
                rendered_offset,
                bounds_origin,
                coverage,
                rebuild_counter,
                quiescent && !single_use_scroll.contains(key.as_str()),
            );
            #[cfg(feature = "text")]
            {
                entry.edit_text = self
                    .state
                    .edit_text_in_containers
                    .remove(key.as_str())
                    .unwrap_or_default();
            }
        }

        // Keep a non-validating cache entry for every direct-to-scene scroll
        // container (target = None) so `valid_keys_for_frame`'s nesting rule
        // prevents any cached ancestor from skipping it on the next frame, and
        // drop any stale RTT texture if a backdrop just entered this container.
        let mut dropped_direct_targets = false;
        for key in &direct_scroll_keys {
            let entry = self.content_layer_cache.get_or_create(key);
            if entry.target.take().is_some() {
                dropped_direct_targets = true;
            }
            entry.quiescent = false;
            entry.rtt_items.clear();
            #[cfg(feature = "text")]
            {
                entry.edit_text.clear();
                self.state.edit_text_in_containers.remove(key.as_str());
            }
        }

        // A container served from its cached texture walked none of its text
        // this frame, so the edited text its render drew is filed again where
        // the blit puts it: click-to-position, the IME anchor and assistive
        // technology then see the text the frame shows.
        #[cfg(feature = "text")]
        for key in &scroll_keys {
            if scroll_rtt_targets
                .iter()
                .any(|(rendered, _, _)| rendered == key)
            {
                continue;
            }
            let (Some(entry), Some(info)) = (
                self.content_layer_cache.get(key),
                scroll_containers.iter().find(|sc| sc.key == *key),
            ) else {
                continue;
            };
            if entry.target.is_none() {
                continue;
            }
            let (dx, dy) = entry.served_shift(info.offset, (info.bounds[0], info.bounds[1]), scale);
            for record in &entry.edit_text {
                record.moved(dx, dy).file(&mut self.state);
            }
        }

        // Clear blit pipeline bind group cache after replacing RTT targets.
        // The cache keys are raw memory addresses of wgpu::TextureView values.
        // When a new Arc<ViewTreeTarget> is allocated at the same heap address
        // as a previously freed target, the cache returns a stale bind group
        // pointing to the old GPU texture, causing the blit to show old content.
        if (!scroll_rtt_targets.is_empty() || dropped_direct_targets)
            && let Some(resources) = self.resources.as_ref()
        {
            resources.blit_pipeline.clear_bind_group_cache();
        }

        // Phase 0c: Composite each scroll container into the scene in the
        // z-band its view falls in — band 0 here, the rest inside the
        // upper-band loop below — so main content lifted above a container
        // paints over it and content at or below its z stays beneath.
        let container_band = |key: &str| -> u32 {
            scroll_containers
                .iter()
                .find(|sc| sc.key == key)
                .map(|sc| crate::compositor::z_band::band_of(&phase_cuts.main, sc.z))
                .unwrap_or(0)
        };
        if draw_scene_passes {
            self.render_or_blit_scroll_containers(
                encoder,
                &device,
                &scene_view,
                scroll_keys.iter().filter(|key| container_band(key) == 0),
                &direct_scroll_keys,
                &group_ranges,
                &text_plan,
                &phase_cuts,
                &frame_bind_group,
                scroll_containers,
                scale,
                width,
                height,
                &frame_uniforms,
                textures,
                needs_stencil,
                scene_backdrop_cache,
                scene_scissor,
                text_scissor_rect,
            )?;
            // Span background highlights draw behind text glyphs.
            if under_quad_count > 0 {
                let under_scissor = text_scissor_rect.and_then(|[x, y, sw, sh]| {
                    crate::compositor::clamp_scissor_rect(x, y, sw, sh, width, height)
                });
                if text_scissor_rect.is_none() || under_scissor.is_some() {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Span Background Pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &scene_view,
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

                    if let Some((cx, cy, cw, ch)) = under_scissor {
                        render_pass.set_scissor_rect(cx, cy, cw, ch);
                    }
                    render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                    render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    render_pass.set_bind_group(2, &frame_bind_group, &[]);
                    render_pass
                        .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

                    let draws = crate::compositor::texture_batching::draw_textured_instances(
                        &mut render_pass,
                        &resources.background_buffer,
                        &self.state.scaled_quad_buffer,
                        under_quad_start,
                        under_quad_count,
                        &resources.materials,
                        textures,
                        None,
                        resources.sdf_pipeline.dummy_texture_bind_group(),
                    );
                    drop(render_pass);
                    self.record_capture_phase(
                        "span_background",
                        draws,
                        under_quad_count,
                        self.state.physical_size,
                    );
                }
            }
            self.draw_clipped_text_phase(
                &device,
                encoder,
                &scene_view,
                &text_plan.bands[0][0],
                width,
                height,
                text_scissor_rect,
            )?;

            // Main z-bands above 0: each holds content lifted above the text
            // band(s) beneath it — quads and atomic filter layers that paint over
            // that text (the gel button's top shine washing its label) — followed
            // by the band's own text. Absent with no cuts (the common case).
            for (band_marker, band_text) in (0u32..).zip(&text_plan.bands[0]).skip(1) {
                self.render_clipped_quad_groups(
                    encoder,
                    &scene_view,
                    &group_ranges,
                    wgpu::LoadOp::Load,
                    &frame_bind_group,
                    width,
                    height,
                    scale,
                    &frame_uniforms,
                    textures,
                    needs_stencil,
                    Some(scene_backdrop_cache),
                    |gr| {
                        gr.overlay_index.is_none()
                            && gr.screen_layer.is_none()
                            && !gr.shared_element
                            && gr.scroll_container_key.is_none()
                            && gr.z_band == band_marker
                    },
                )?;
                self.render_or_blit_scroll_containers(
                    encoder,
                    &device,
                    &scene_view,
                    scroll_keys
                        .iter()
                        .filter(|key| container_band(key) == band_marker),
                    &direct_scroll_keys,
                    &group_ranges,
                    &text_plan,
                    &phase_cuts,
                    &frame_bind_group,
                    scroll_containers,
                    scale,
                    width,
                    height,
                    &frame_uniforms,
                    textures,
                    needs_stencil,
                    scene_backdrop_cache,
                    scene_scissor,
                    text_scissor_rect,
                )?;
                self.draw_clipped_text_phase(
                    &device,
                    encoder,
                    &scene_view,
                    band_text,
                    width,
                    height,
                    text_scissor_rect,
                )?;
            }

            // Edit decoration quads (caret, selection) render AFTER text so the caret
            // appears on top of text glyphs.
            if edit_quad_count > 0 {
                let edit_scissor = text_scissor_rect.and_then(|[x, y, sw, sh]| {
                    crate::compositor::clamp_scissor_rect(x, y, sw, sh, width, height)
                });
                if text_scissor_rect.is_none() || edit_scissor.is_some() {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Edit Decoration Pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &scene_view,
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

                    if let Some((cx, cy, cw, ch)) = edit_scissor {
                        render_pass.set_scissor_rect(cx, cy, cw, ch);
                    }
                    render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                    render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    render_pass.set_bind_group(2, &frame_bind_group, &[]);
                    render_pass
                        .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

                    let draws = crate::compositor::texture_batching::draw_textured_instances(
                        &mut render_pass,
                        &resources.background_buffer,
                        &self.state.scaled_quad_buffer,
                        edit_quad_start,
                        edit_quad_count,
                        &resources.materials,
                        textures,
                        None,
                        resources.sdf_pipeline.dummy_texture_bind_group(),
                    );
                    drop(render_pass);
                    self.record_capture_phase(
                        "edit_decoration",
                        draws,
                        edit_quad_count,
                        self.state.physical_size,
                    );
                }
            }
        }

        // Screen-transition phases: each un-cached screen renders into its own
        // target, and when `draw_scene_passes` is true that target composites
        // into the scene back to front.
        for (composite, origin, (tex_w, tex_h), target, already_rendered, key) in &screen_targets {
            let (origin, tex_w, tex_h) = (*origin, *tex_w, *tex_h);

            // A screen already in the cache skips straight to its composite —
            // this is the whole point of the slice.
            if *already_rendered {
                if draw_scene_passes {
                    self.composite_screen(
                        &device,
                        encoder,
                        target,
                        composite,
                        &scene_view,
                        scale,
                        width,
                        height,
                        scene_scissor,
                    );
                }
                continue;
            }

            // Every pass into this target views the screen's space through
            // (viewport_offset = the screen's origin, viewport_size = texture
            // size): instance data stays in the screen's own coordinates, the
            // vertex shader translates, and the fragment clip test maps back.
            let screen_frame_bind_group = {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let uniforms = frame_uniforms.for_rtt([tex_w as f32, tex_h as f32], origin);
                resources
                    .sdf_pipeline
                    .create_frame_bind_group(&device, &uniforms, None)
            };

            let layer_marker = composite.layer;
            let phase = 1 + layer_marker as usize;
            // The first band into this target clears it; later bands compose
            // over the earlier ones (and over any text band between them).
            let mut cleared = false;
            // Without `text` no band's text is drawn, and `band_text` goes unread.
            #[cfg_attr(not(feature = "text"), allow(unused_variables))]
            for (band_marker, band_text) in (0u32..).zip(&text_plan.bands[phase]) {
                let has_band_quads = group_ranges
                    .iter()
                    .any(|gr| gr.screen_layer == Some(layer_marker) && gr.z_band == band_marker);

                if has_band_quads {
                    self.render_groups_to_layer_target(
                        encoder,
                        target,
                        |gr| gr.screen_layer == Some(layer_marker) && gr.z_band == band_marker,
                        !cleared,
                        &group_ranges,
                        &screen_frame_bind_group,
                        origin,
                        needs_stencil,
                        textures,
                        &frame_uniforms,
                        scale,
                        Some(layer_backdrop_cache),
                    )?;
                    cleared = true;
                } else if !cleared {
                    // A text-first band must not land on an uninitialized
                    // texture.
                    let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Screen Layer Clear"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &target.view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    cleared = true;
                }

                // This band's text, into the same target. Vibrant text adapts
                // to the screen's own content.
                #[cfg(feature = "text")]
                self.draw_text_runs(
                    &device,
                    queue,
                    encoder,
                    &target.view,
                    band_text,
                    tex_w,
                    tex_h,
                    origin,
                    None,
                )?;
            }

            if composite.cacheable {
                self.screen_snapshots
                    .insert(composite.layer, std::sync::Arc::clone(target), *key);
            } else {
                self.screen_snapshots.remove(composite.layer);
            }
            if draw_scene_passes {
                self.composite_screen(
                    &device,
                    encoder,
                    target,
                    composite,
                    &scene_view,
                    scale,
                    width,
                    height,
                    scene_scissor,
                );
            }
        }

        if draw_scene_passes {
            // Shared-element phase: every flying morph's quads, then the morphs'
            // text, interleaved per z-band.
            if has_shared_phase {
                let phase = 1 + num_screen_layers;
                for (band_marker, band_text) in (0u32..).zip(&text_plan.bands[phase]) {
                    self.render_clipped_quad_groups(
                        encoder,
                        &scene_view,
                        &group_ranges,
                        wgpu::LoadOp::Load,
                        &frame_bind_group,
                        width,
                        height,
                        scale,
                        &frame_uniforms,
                        textures,
                        needs_stencil,
                        Some(scene_backdrop_cache),
                        |gr| gr.shared_element && gr.z_band == band_marker,
                    )?;
                    self.draw_clipped_text_phase(
                        &device,
                        encoder,
                        &scene_view,
                        band_text,
                        width,
                        height,
                        text_scissor_rect,
                    )?;
                }
            }

            // Phases after screen layers: per-overlay quads, then overlay text,
            // interleaved per z-band.
            for overlay_idx in 0..num_overlays {
                let phase = 1 + num_screen_layers + num_shared_phases + overlay_idx;
                for (band_marker, band_text) in (0u32..).zip(&text_plan.bands[phase]) {
                    self.render_clipped_quad_groups(
                        encoder,
                        &scene_view,
                        &group_ranges,
                        wgpu::LoadOp::Load,
                        &frame_bind_group,
                        width,
                        height,
                        scale,
                        &frame_uniforms,
                        textures,
                        needs_stencil,
                        Some(scene_backdrop_cache),
                        |gr| gr.overlay_index == Some(overlay_idx) && gr.z_band == band_marker,
                    )?;
                    self.draw_clipped_text_phase(
                        &device,
                        encoder,
                        &scene_view,
                        band_text,
                        width,
                        height,
                        text_scissor_rect,
                    )?;
                }
            }
        }

        if wgpu_clear_color.is_some() {
            self.state.scene_damage.mark_persistent_scene_valid();
        }
        self.finalize_frame_tracker();

        // =========================================================================
        // Final blit: scene_tex → caller's target
        // =========================================================================
        // The clipped path renders into `scene_view` (an offscreen, sample-able
        // texture) so that subsequent passes — backdrop blur, vibrant text — can
        // read the in-progress framebuffer. The caller's `target` (swapchain or
        // HDR intermediate) only has `RENDER_ATTACHMENT` usage and cannot be
        // sampled. Copy the finished scene into it now.

        // Finalize the composed scene to the real output. The clipped path holds
        // the finished frame in `scene_view` (the swapchain / HDR intermediate is
        // not sampleable). When a whole-frame output filter is active this applies
        // it as a single colour-matrix pass; otherwise it is the same verbatim
        // opaque copy as before — partially-transparent edges from the masked-blit
        // and material-composite paths are preserved by the non-blending copy
        // (an alpha-blended copy would re-blend them against the stale destination
        // and darken antialiased edges).
        self.finalize_scene_to_target(
            encoder,
            &device,
            &queue_arc,
            &scene_view,
            target,
            width,
            height,
        )?;

        // Each filter layer, morph sum and alpha mask returned the previous
        // one's scratch as it began; the last one's goes back here. Every
        // frame, whatever it drew: idle targets age by frames, so a frame
        // without them still lets go of the scratch a finished animation left
        // behind.
        let idle_scratch = crate::compositor::resources::IdleLimit::Texels(
            IDLE_SCRATCH_SCREENS * self.screen_texels(),
        );
        if let Some(resources) = self.resources.as_mut() {
            for pool in [
                resources.layer_filter_pool.as_mut(),
                resources.isolation_scratch.as_mut(),
                resources.isolation_sums.as_mut(),
            ]
            .into_iter()
            .flatten()
            {
                pool.end_frame();
            }
            resources.alpha_mask_targets.end_frame(idle_scratch);
        }

        // Free filter layers not drawn for a few frames: a layer that left the
        // screen lets go of its texture without waiting for the budget to fill.
        self.layer_filter_cache.end_frame(self.frame_number, 4);

        // A container the frame did not draw lets go of its texture (the
        // entry's Arc<ViewTreeTarget>). Gated on cache contents, not on this
        // frame's scroll keys: removing the *last* cached container is exactly
        // the frame with no scroll keys.
        if !self.content_layer_cache.is_empty() {
            let dropped = self.content_layer_cache.retain_drawn(&scroll_keys);
            // The blit pipeline's bind-group cache is keyed on texture-view
            // addresses; a dropped entry's Arc frees its texture, and a later
            // allocation can land at the same address and be served a stale
            // bind group. Clear it whenever eviction actually dropped entries.
            if dropped > 0
                && let Some(resources) = self.resources.as_ref()
            {
                resources.blit_pipeline.clear_bind_group_cache();
            }
        }

        Ok(())
    }

    /// Blits one finished screen into the scene at where it has slid to.
    ///
    /// The target holds premultiplied alpha (it was cleared transparent), and
    /// the layer transform's scale shows up as `dest_rect` differing in size
    /// from the texture.
    ///
    /// The destination snaps to whole physical pixels. A slide offset is a
    /// spring value, so it is fractional on almost every frame, and a
    /// fractional destination resamples the texture — softening every glyph and
    /// edge the SDF pipeline had just rasterized sharply. Sub-pixel position
    /// error at slide speeds is imperceptible where that softening is not, and
    /// the transition hands off to the live tree at rest. Same tradeoff, and
    /// the same reason, as the scroll content-layer cache's snapped blits. An
    /// unscaled screen therefore composites as an exact 1:1 texel copy; a
    /// scaled one resamples, because scaling is resampling.
    ///
    /// Freshly rendered and cache-served screens both come through here, so a
    /// cached frame cannot drift from the frame that captured it.
    #[allow(clippy::too_many_arguments)]
    fn composite_screen(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &crate::compositor::resources::ViewTreeTarget,
        composite: &ScreenComposite,
        scene_view: &wgpu::TextureView,
        scale: f32,
        width: u32,
        height: u32,
        scene_scissor: Option<PhysicalDamage>,
    ) {
        let Some(resources) = self.resources.as_ref() else {
            return;
        };
        let dest_rect = [
            (composite.dest_rect[0] * scale).round(),
            (composite.dest_rect[1] * scale).round(),
            composite.dest_rect[2] * scale,
            composite.dest_rect[3] * scale,
        ];
        let dest_bounds = DamageRegion::from_f32_bounds(
            dest_rect[0],
            dest_rect[1],
            dest_rect[0] + dest_rect[2],
            dest_rect[1] + dest_rect[3],
        )
        .clamp(width, height);
        let mut scissor_rect = composite.clip_rect.map(|[cx, cy, cw, ch]| {
            let clip = DamageRegion::from_f32_bounds(
                cx * scale,
                cy * scale,
                (cx + cw) * scale,
                (cy + ch) * scale,
            )
            .clamp(width, height);
            intersect_scissor(dest_bounds.rect_array(), clip.rect_array())
        });
        if let Some(dmg) = scene_scissor
            && !dmg.is_full_viewport(width, height)
        {
            let base = scissor_rect.unwrap_or_else(|| dest_bounds.rect_array());
            scissor_rect = Some(intersect_scissor(base, dmg.rect_array()));
        }
        if let Some(sc) = scissor_rect
            && (sc[2] == 0 || sc[3] == 0)
        {
            return;
        }
        resources.blit_pipeline.encode_positioned(
            encoder,
            device,
            &crate::backend::pipelines::BlitPositionedParams {
                source_premultiplied: true,
                source: &target.view,
                target: scene_view,
                source_rect: [0.0, 0.0, 1.0, 1.0],
                dest_rect,
                viewport_size: [width as f32, height as f32],
                opacity: composite.opacity,
                corner_radii: [0.0; 4],
                clear: false,
                scissor_rect,
            },
        );
    }
}
